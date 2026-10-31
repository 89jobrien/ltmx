//! Reader for local git commit history.
//!
//! One [`ActivityChunk`] per commit, per
//! `docs/adrs/ADR-015-git-and-notes-sourcing.md`: splitting into one chunk
//! per file changed would reproduce the action-chunk imbalance that
//! ROADMAP.md 1.2 already measured and paid down for transcripts -- a commit
//! touching 40 files would otherwise produce 40 near-identical "file X
//! changed" chunks and exactly one commit message, drowning the one artifact
//! that actually states the decision.
//!
//! # Commit-to-chunk mapping
//!
//! [`GitHistoryReader::read_all`] walks every commit reachable from `HEAD`
//! (`gix`'s `ancestors().all()`) and, for each one, builds a chunk whose
//! `text` is the commit message (subject + body) verbatim, with a trailing
//! diffstat section appended for non-merge commits (see below). The
//! `ChunkId` is the full 40-character commit SHA -- stable and idempotent
//! across re-ingestion, since a re-run over unchanged history produces
//! identical ids, while `git commit --amend` or a rebase produces a new SHA
//! and therefore a new chunk, which is correct: the content changed.
//!
//! A repository that cannot be opened, or that has no commits reachable
//! from `HEAD`, is a fatal [`LtmxError::Index`]. A single malformed commit
//! (non-UTF-8 message, unparseable author timestamp) is not fatal -- it is
//! recorded as a [`SkippedCommit`] in [`GitHistoryReport::skipped`] instead
//! of aborting the whole read, mirroring `claude.rs`'s skip-not-abort
//! handling of malformed transcript lines.
//!
//! # Author-date rationale
//!
//! `occurred_at` is the commit's **author date**, not its commit date. They
//! diverge on rebase, cherry-pick, and `commit --amend --date`, and "when
//! was this decided" is a question about the author's timeline, not the
//! commit graph's -- a rebase that moves a commit forward in history must
//! not make ltmx believe the decision was made later than it actually was,
//! which would corrupt any time-windowed query for every rebased commit.
//! This must be documented wherever `occurred_at` is surfaced for git
//! chunks, since it is not the field's usual meaning for other origins.
//!
//! # Merge-commit skip rule
//!
//! The diffstat trailing section is appended only for commits with at most
//! one parent. A merge commit's combined diff against either parent isn't a
//! faithful "what changed here" summary the way it is for an ordinary
//! commit -- `diffstat_section` is simply never called for merge commits,
//! so their chunk text is message-only.
//!
//! # Why `gix`, not `git2` or CLI-shelling
//!
//! `git2` links C libgit2, which ADR-004 (dependency minimization) forbids.
//! Shelling out to the `git` binary at *read* time -- the precedent in
//! `pieces.rs` for reading a SQLite archive -- was rejected here because
//! `gix`'s typed commit and tree-diff API (`Tree::changes()`,
//! `for_each_to_obtain_tree`, `Platform::stats`) was judged worth the
//! dependency weight for this adapter, avoiding fragile text-parsing of
//! porcelain output for both the commit walk and the diffstat. (Shelling
//! out to `git` is still used for *test fixture setup* in this module's own
//! tests -- building a throwaway repo to read back -- which is not the
//! read-time path this decision is about.)

use gix::bstr::ByteSlice;
use ltmx_domain::{ActivityChunk, ChunkId, LtmxError, Origin, SourceRef};
use std::path::{Path, PathBuf};

/// Why a commit produced no chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The commit message was not valid UTF-8.
    MalformedMessage,
    /// The author timestamp did not convert to a `DateTime<Utc>`.
    MalformedTimestamp,
}

/// A commit that produced no chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedCommit {
    /// Full 40-char commit SHA.
    pub sha: String,
    /// Why it produced nothing.
    pub reason: SkipReason,
}

/// Chunks and skip diagnostics from reading a repository's history.
#[derive(Debug, Clone, Default)]
pub struct GitHistoryReport {
    /// Every chunk extracted.
    pub chunks: Vec<ActivityChunk>,
    /// Commits that produced nothing, with reasons.
    pub skipped: Vec<SkippedCommit>,
}

impl GitHistoryReport {
    /// Merges another report into this one.
    pub fn absorb(&mut self, other: GitHistoryReport) {
        self.chunks.extend(other.chunks);
        self.skipped.extend(other.skipped);
    }

    /// Reports whether nothing was skipped.
    pub fn is_clean(&self) -> bool {
        self.skipped.is_empty()
    }
}

/// Reads commit history from a single local repository.
#[derive(Debug, Clone)]
pub struct GitHistoryReader {
    repo_path: PathBuf,
}

impl GitHistoryReader {
    /// Builds a reader rooted at a repository checkout.
    pub fn new(repo_path: impl Into<PathBuf>) -> Self {
        Self {
            repo_path: repo_path.into(),
        }
    }

    /// Returns the repository root this reader reads.
    pub fn repo_path(&self) -> &Path {
        &self.repo_path
    }

    /// Reads every commit reachable from `HEAD`.
    ///
    /// A repository that cannot be opened, or that has no commits
    /// reachable from `HEAD`, is a fatal error -- distinct from a single
    /// malformed commit, which is skip-worthy, not fatal (see
    /// `commit_to_chunk`).
    pub fn read_all(&self) -> Result<GitHistoryReport, LtmxError> {
        let repo = gix::open(&self.repo_path).map_err(|e| {
            LtmxError::Index(format!(
                "could not open git repository at {}: {e}",
                self.repo_path.display()
            ))
        })?;

        let head = repo.head_id().map_err(|e| {
            LtmxError::Index(format!(
                "could not resolve HEAD in {}: {e}",
                self.repo_path.display()
            ))
        })?;

        let mut report = GitHistoryReport::default();
        let mut any_commit = false;
        for info in head.ancestors().all().map_err(|e| {
            LtmxError::Index(format!(
                "could not walk commit history in {}: {e}",
                self.repo_path.display()
            ))
        })? {
            let info =
                info.map_err(|e| LtmxError::Index(format!("error walking commit history: {e}")))?;
            any_commit = true;
            let commit = info
                .object()
                .map_err(|e| LtmxError::Index(format!("could not load commit object: {e}")))?;
            match commit_to_chunk(&commit, &self.repo_path) {
                Ok(mut chunk) => {
                    if commit.parent_ids().count() <= 1 {
                        if let Ok(tree) = commit.tree() {
                            let parent_tree = commit
                                .parent_ids()
                                .next()
                                .and_then(|p| p.object().ok())
                                .and_then(|o| o.peel_to_tree().ok());
                            if let Some(section) = diffstat_section(parent_tree.as_ref(), &tree) {
                                chunk.text = format!("{}\n\n{}", chunk.text, section);
                            }
                        }
                    }
                    report.chunks.push(chunk);
                }
                Err(skipped) => report.skipped.push(skipped),
            }
        }

        if !any_commit {
            return Err(LtmxError::Index(format!(
                "no commits reachable from HEAD in {}",
                self.repo_path.display()
            )));
        }

        Ok(report)
    }
}

/// Builds the diffstat trailing section for a non-merge commit.
///
/// `parent_tree` is `None` for the root commit, diffed against an implicit
/// empty tree. Returns `None` when there are no changes (should not occur
/// for a real commit, but guards against an empty diff producing an empty,
/// misleading "---" section).
///
/// Built on `gix`'s `Tree::changes()` platform (requires the `blob-diff`
/// feature, confirmed against the `gix` 0.90 docs.rs source, not guessed --
/// see docs/plans/2026-10-30-git-history-source.md Task 5): per-file
/// Addition/Deletion/Modification/Rewrite changes come from
/// `for_each_to_obtain_tree`, and aggregate insertion/deletion counts come
/// from `Platform::stats`.
fn diffstat_section(parent_tree: Option<&gix::Tree<'_>>, tree: &gix::Tree<'_>) -> Option<String> {
    let repo = &tree.repo;
    let empty = repo.empty_tree();
    let base = parent_tree.unwrap_or(&empty);

    let mut files: Vec<(char, String)> = Vec::new();
    let mut changes = base.changes().ok()?;
    changes
        .for_each_to_obtain_tree(tree, |change| {
            use gix::object::tree::diff::Change;
            let (kind, location) = match &change {
                Change::Addition { location, .. } => ('A', location.to_str_lossy().into_owned()),
                Change::Deletion { location, .. } => ('D', location.to_str_lossy().into_owned()),
                Change::Modification { location, .. } => {
                    ('M', location.to_str_lossy().into_owned())
                }
                Change::Rewrite { location, .. } => ('M', location.to_str_lossy().into_owned()),
            };
            files.push((kind, location));
            Ok(std::ops::ControlFlow::Continue(()))
        })
        .ok()?;

    if files.is_empty() {
        return None;
    }

    let mut stats_platform = base.changes().ok()?;
    let stats = stats_platform.stats(tree).ok()?;

    let mut out = format!(
        "---\n{} files changed, {} insertions(+), {} deletions(-)",
        files.len(),
        stats.lines_added,
        stats.lines_removed
    );
    for (kind, path) in &files {
        out.push_str(&format!("\n  {kind}  {path}"));
    }
    Some(out)
}

/// Maps one commit to a chunk, or records why it was skipped.
///
/// Message and timestamp extraction only -- the diffstat trailing section
/// for non-merge commits is appended by `read_all` after this call, kept
/// separate so a diff failure never masks a perfectly good message/timestamp
/// extraction.
fn commit_to_chunk(
    commit: &gix::Commit<'_>,
    repo_path: &Path,
) -> Result<ActivityChunk, SkippedCommit> {
    let sha = commit.id().to_string();

    let message = commit.message().map_err(|_| SkippedCommit {
        sha: sha.clone(),
        reason: SkipReason::MalformedMessage,
    })?;
    let subject = message.title.to_str_lossy();
    let body = message
        .body
        .map(|b| b.to_str_lossy().into_owned())
        .unwrap_or_default();
    let text = if body.trim().is_empty() {
        subject.trim().to_string()
    } else {
        format!("{}\n\n{}", subject.trim(), body.trim())
    };

    let author = commit.author().map_err(|_| SkippedCommit {
        sha: sha.clone(),
        reason: SkipReason::MalformedTimestamp,
    })?;
    let time = author.time().map_err(|_| SkippedCommit {
        sha: sha.clone(),
        reason: SkipReason::MalformedTimestamp,
    })?;
    let occurred_at =
        chrono::DateTime::from_timestamp(time.seconds, 0).ok_or_else(|| SkippedCommit {
            sha: sha.clone(),
            reason: SkipReason::MalformedTimestamp,
        })?;

    Ok(ActivityChunk::new(
        ChunkId::new(sha),
        text,
        Origin::Git,
        SourceRef::file(repo_path.to_string_lossy().into_owned()),
        occurred_at,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_chunk(id: &str) -> ltmx_domain::ActivityChunk {
        ltmx_domain::ActivityChunk::new(
            ltmx_domain::ChunkId::new(id),
            "text",
            ltmx_domain::Origin::Git,
            ltmx_domain::SourceRef::file("/x"),
            chrono::DateTime::from_timestamp(0, 0).expect("valid timestamp"),
        )
    }

    #[test]
    fn reports_absorb_into_one_summary() {
        let mut a = GitHistoryReport {
            chunks: vec![sample_chunk("one")],
            skipped: vec![],
        };
        let b = GitHistoryReport {
            chunks: vec![sample_chunk("two")],
            skipped: vec![SkippedCommit {
                sha: "deadbeef".into(),
                reason: SkipReason::MalformedMessage,
            }],
        };
        a.absorb(b);
        assert_eq!(a.chunks.len(), 2);
        assert_eq!(a.skipped.len(), 1);
    }

    #[test]
    fn missing_repo_is_an_error() {
        let reader = GitHistoryReader::new("/nonexistent/not-a-repo");
        let err = reader.read_all().expect_err("missing repo must fail");
        assert!(matches!(err, LtmxError::Index(_)));
    }

    fn fixture_repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().to_path_buf();
        let run = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&path)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .status()
                .expect("git command");
        };
        run(&["init", "-q"]);
        std::fs::write(path.join("a.txt"), "one\n").expect("write fixture");
        run(&["add", "a.txt"]);
        run(&["commit", "-q", "-m", "First commit\n\nBody text here."]);
        (dir, path)
    }

    #[test]
    fn reads_single_commit_as_one_chunk() {
        let (_d, path) = fixture_repo();
        let reader = GitHistoryReader::new(&path);
        let report = reader.read_all().expect("read");
        assert_eq!(report.chunks.len(), 1);
        assert!(report.chunks[0].text.starts_with("First commit"));
        assert!(report.chunks[0].text.contains("Body text here."));
        assert_eq!(report.chunks[0].origin, Origin::Git);
        assert_eq!(report.chunks[0].source.path, path.to_string_lossy());
        assert_eq!(report.chunks[0].id.as_str().len(), 40);
    }

    #[test]
    fn non_merge_commit_gets_diffstat_section() {
        let (_d, path) = fixture_repo();
        // fixture_repo's single commit has no parent -- the root-commit case,
        // diffed against an implicit empty tree.
        let reader = GitHistoryReader::new(&path);
        let report = reader.read_all().expect("read");
        assert!(report.chunks[0].text.contains("---"));
        assert!(report.chunks[0].text.contains("a.txt"));
    }

    #[test]
    fn merge_commit_skips_diffstat() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().to_path_buf();
        let run = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&path)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .status()
                .expect("git command");
        };
        run(&["init", "-q"]);
        std::fs::write(path.join("a.txt"), "one\n").expect("write");
        run(&["add", "a.txt"]);
        run(&["commit", "-q", "-m", "base"]);
        run(&["checkout", "-qb", "feature"]);
        std::fs::write(path.join("b.txt"), "two\n").expect("write");
        run(&["add", "b.txt"]);
        run(&["commit", "-q", "-m", "feature work"]);
        run(&["checkout", "-q", "main"]);
        std::fs::write(path.join("c.txt"), "three\n").expect("write");
        run(&["add", "c.txt"]);
        run(&["commit", "-q", "-m", "mainline work"]);
        run(&[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge branch 'feature'",
            "feature",
        ]);

        let reader = GitHistoryReader::new(&path);
        let report = reader.read_all().expect("read");
        let merge_chunk = report
            .chunks
            .iter()
            .find(|c| c.text.starts_with("Merge branch"))
            .expect("merge commit present");
        assert!(
            !merge_chunk.text.contains("---"),
            "merge commits get no diffstat section"
        );
    }

    #[test]
    fn a_clean_repo_reports_no_skips() {
        let (_d, path) = fixture_repo();
        let report = GitHistoryReader::new(&path).read_all().expect("read");
        assert!(report.is_clean());
    }

    #[test]
    fn chunk_ids_are_full_sha_and_stable_across_reread() {
        let (_d, path) = fixture_repo();
        let reader = GitHistoryReader::new(&path);
        let first = reader.read_all().expect("read");
        let second = reader.read_all().expect("read");
        assert_eq!(first.chunks[0].id, second.chunks[0].id);
        assert_eq!(first.chunks[0].id.as_str().len(), 40);
    }

    #[test]
    fn occurred_at_uses_author_date_not_commit_date() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().to_path_buf();
        let run = |args: &[&str], envs: &[(&str, &str)]| {
            let mut cmd = std::process::Command::new("git");
            cmd.args(args).current_dir(&path);
            for (k, v) in envs {
                cmd.env(k, v);
            }
            cmd.status().expect("git command");
        };
        run(&["init", "-q"], &[]);
        std::fs::write(path.join("a.txt"), "one\n").expect("write");
        run(&["add", "a.txt"], &[]);
        // Author date is deliberately earlier than commit date, simulating a
        // rebase that moved the commit forward in the graph without the
        // author's original timeline changing.
        run(
            &["commit", "-q", "-m", "backdated commit"],
            &[
                ("GIT_AUTHOR_NAME", "Test"),
                ("GIT_AUTHOR_EMAIL", "test@example.com"),
                ("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z"),
                ("GIT_COMMITTER_NAME", "Test"),
                ("GIT_COMMITTER_EMAIL", "test@example.com"),
                ("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z"),
            ],
        );
        let report = GitHistoryReader::new(&path).read_all().expect("read");
        assert_eq!(
            report.chunks[0].occurred_at.format("%Y").to_string(),
            "2020"
        );
    }
}

# Plan: Git History Source Adapter (`GitHistoryReader`)

## Goal

Implement `crates/ltmx-sources/src/git.rs`, a tier-0 source adapter that reads
a local git repository's commit history via `gix` and emits one
`ActivityChunk` per commit (`Origin::Git`), per ADR-015. This unblocks
`BriefKind::Professional` in `crates/ltmx-brief/src/lib.rs`, which already
filters for `Origin::Git` chunks that nothing currently produces.

## Architecture

- **Crate affected**: `ltmx-sources` only. No changes to `ltmx-domain`,
  `ltmx-brief`, `ltmx-store`, or `ltmx-retrieve` — all required types
  (`ActivityChunk`, `ChunkId`, `Origin::Git`, `SourceRef::file`, `LtmxError::Index`)
  already exist.
- **New module**: `crates/ltmx-sources/src/git.rs`, gated behind a new
  `git-history` feature, mirroring the `claude-transcripts` /
  `pieces-archive` feature-gating convention in `lib.rs`.
- **New type**: `GitHistoryReader` (single-repo reader, mirrors
  `ClaudeTranscriptReader`'s single-root convention).
- **Data flow**: `GitHistoryReader::new(repo_path).read_all()` → opens repo
  with `gix::open` → walks `repo.head_id()?.ancestors().all()?` → maps each
  commit to either an `ActivityChunk` or a `SkippedCommit` → returns
  `GitHistoryReport { chunks, skipped }`.
- **Multi-repo composition is caller-side**, not part of this crate change:
  a caller constructs N `GitHistoryReader`s and merges reports via
  `GitHistoryReport::absorb`. No task here wires multiple repos together.

## Tech Stack

- Rust edition 2024 (workspace default).
- New dependency: `gix` (gitoxide), pure-Rust, chosen over `git2` (links C
  libgit2, forbidden by ADR-004) and over CLI-shelling (precedent in
  `pieces.rs`, rejected here per the brainstorm — gix's typed commit/diff API
  was judged worth the dependency weight).
  - `default-features = false, features = ["revision"]` to start.
  - **Flag for implementation time**: the exact `gix::diff` API (walking tree
    changes, extracting insertion/deletion counts for the diffstat trailing
    section) is NOT pinned in this plan — ADR-015 explicitly leaves the
    diffstat format as "illustrative, not specified." Task 5 below includes an
    explicit sub-step to check `gix`'s actual resolved version in
    `Cargo.lock` against its real `diff` module docs and add whatever
    feature (likely `"tree-diff"` or similar — verify, don't guess) is needed
    before writing the diffstat code. Do not assume `["revision"]` alone is
    sufficient; it almost certainly is not for diffing, and this task is the
    one place in the plan allowed to deviate from the exact feature list
    given here once the real API is checked.

## Explicitly Out of Scope

- Notes ingestion (separate ADR-015 section).
- `WorkScope` / `work_prefix` generalization in `ltmx-brief`.
- Any change to `ltmx-brief` itself.
- Wiring `git-history` into `ltmx-probe`'s CLI — tracked as a separate,
  clearly isolated task (Task 8) only because the brief said to flag it
  separately if judged necessary for testability; the adapter itself is
  fully testable via its own unit tests without CLI wiring, so Task 8 is
  optional polish, not a hard dependency for the rest of the plan.

## Tasks

### Task 1: Feature wiring and empty module skeleton

**Crate**: `ltmx-sources`
**File(s)**: `Cargo.toml` (root), `crates/ltmx-sources/Cargo.toml`,
`crates/ltmx-sources/src/lib.rs`, `crates/ltmx-sources/src/git.rs` (new)
**Run**: `cargo check -p ltmx-sources --features git-history`

1. Add to root `/Users/joe/dev/ltmx/Cargo.toml` `[workspace.dependencies]`
   (after the `ignore = "0.4"` line):

   ```toml
   gix = { version = "0.68", default-features = false, features = ["revision"] }
   ```

   Check `cargo info gix` or crates.io for the current major version before
   pinning `0.68` literally — use whatever the latest stable `gix` is at
   implementation time; the exact version number here is illustrative.

2. Add to `crates/ltmx-sources/Cargo.toml` `[features]`:

   ```toml
   # Reads local git history via `gix`. Separate from `claude-transcripts`
   # because it is a distinct tier-0 source with its own dependency and its
   # own commit-to-chunk mapping -- see docs/adrs/ADR-015.
   git-history = ["dep:gix"]
   ```

   And in `[dependencies]`:

   ```toml
   gix = { workspace = true, optional = true }
   ```

3. Create `crates/ltmx-sources/src/git.rs` with just a module doc comment
   (one paragraph, citing ADR-015) and nothing else yet.

4. In `crates/ltmx-sources/src/lib.rs`, add, mirroring the `pieces-archive`
   block:

   ```rust
   #[cfg(feature = "git-history")]
   pub mod git;

   #[cfg(feature = "git-history")]
   pub use git::{GitHistoryReader, GitHistoryReport, SkippedCommit};
   ```

   This will fail to compile until Task 2 defines those types — that's
   expected; this task's own verification step only checks
   `cargo check -p ltmx-sources` (no `--features git-history`) passes, since
   the feature-gated re-export isn't exercised without the flag.

5. Verify: `cargo check -p ltmx-sources` (no feature flag) → GREEN. Do not
   yet run with `--features git-history` — that's Task 2's job.
6. Run: `git branch --show-current` → confirm `develop`. Stop if not.
   Commit: `git commit -m "feat(ltmx-sources): wire git-history feature flag"`

### Task 2: `GitHistoryReport` / `SkippedCommit` / `SkipReason` types

**Crate**: `ltmx-sources`
**File(s)**: `crates/ltmx-sources/src/git.rs`
**Run**: `cargo check -p ltmx-sources --features git-history`

1. Write failing test (this compiles against types that don't exist yet, so
   "failing" here means "does not compile" — acceptable for a types-first
   task; there is no behavior to assert yet beyond construction and
   `absorb`):

   ```rust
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
   }
   ```

   Run: `cargo test -p ltmx-sources --features git-history -- reports_absorb`
   Expected: FAIL (compile error — types don't exist)

2. Implement, above the test module in `git.rs`:

   ```rust
   //! Reader for local git commit history.
   //!
   //! One `ActivityChunk` per commit, per ADR-015: splitting into one chunk
   //! per file changed would reproduce the action-chunk imbalance that
   //! ROADMAP.md 1.2 already measured and paid down for transcripts.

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
   ```

3. Verify:

   ```text
   cargo test -p ltmx-sources --features git-history -- reports_absorb  → PASS
   cargo clippy -p ltmx-sources --features git-history --all-targets -- -D warnings → zero warnings
   ```

4. Run: `git branch --show-current` → confirm `develop`.
   Commit: `git commit -m "feat(ltmx-sources): add GitHistoryReport types"`

### Task 3: `GitHistoryReader` construction and fatal-open-error handling

**Crate**: `ltmx-sources`
**File(s)**: `crates/ltmx-sources/src/git.rs`
**Run**: `cargo test -p ltmx-sources --features git-history`

1. Write failing test:

   ```rust
   #[test]
   fn missing_repo_is_an_error() {
       let reader = GitHistoryReader::new("/nonexistent/not-a-repo");
       let err = reader.read_all().expect_err("missing repo must fail");
       assert!(matches!(err, LtmxError::Index(_)));
   }
   ```

   Run: `cargo test -p ltmx-sources --features git-history -- missing_repo_is_an_error`
   Expected: FAIL (`GitHistoryReader` doesn't exist)

2. Implement, appended to `git.rs` above the tests module:

   ```rust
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
       /// `read_commit`).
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
               let info = info.map_err(|e| {
                   LtmxError::Index(format!("error walking commit history: {e}"))
               })?;
               any_commit = true;
               // Task 4/5 fill in the mapping; placeholder keeps this task
               // compiling and scoped to open/walk error handling only.
               let _ = info;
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
   ```

   Note: this intentionally does not yet produce chunks — Task 4 fills in
   the per-commit mapping inside this loop. This task's scope is open/walk
   error handling only, matching the "2-5 minutes" sizing rule.

3. Verify:

   ```text
   cargo test -p ltmx-sources --features git-history -- missing_repo_is_an_error → PASS
   cargo clippy -p ltmx-sources --features git-history --all-targets -- -D warnings → zero warnings
   ```

4. Run: `git branch --show-current` → confirm `develop`.
   Commit: `git commit -m "feat(ltmx-sources): add GitHistoryReader open/walk error handling"`

### Task 4: Commit message/timestamp extraction and skip handling (non-diffstat path)

**Crate**: `ltmx-sources`
**File(s)**: `crates/ltmx-sources/src/git.rs`
**Run**: `cargo test -p ltmx-sources --features git-history`

This task builds a `commit_to_chunk` helper and wires it into the loop from
Task 3, but defers the diffstat trailing section to Task 5 — every chunk
produced here is message-only. This keeps the task bounded: message/
timestamp extraction and skip-reason collection is its own unit of work,
separable from diff computation.

1. Write failing tests, using a real throwaway repo built with `gix` or shell
   `git` inside a `tempfile::tempdir()` (follow the `claude.rs` fixture
   pattern: a real temp dir, not a mock). Use `std::process::Command::new("git")`
   to build the fixture repo — shelling to `git` for _test fixture setup_ is
   fine and is not the CLI-shelling alternative rejected for the adapter
   itself (which must not shell out at _read_ time):

   ```rust
   #[cfg(test)]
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
   ```

   Run: `cargo test -p ltmx-sources --features git-history -- reads_single_commit_as_one_chunk`
   Expected: FAIL (loop in Task 3 produces no chunks yet)

2. Implement. Add above `GitHistoryReader`:

   ```rust
   /// Maps one commit to a chunk, or records why it was skipped.
   ///
   /// Message and timestamp extraction only -- the diffstat trailing section
   /// for non-merge commits is added by `append_diffstat` (see
   /// `read_all`), kept separate so a diff failure never masks a perfectly
   /// good message/timestamp extraction.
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
       let seconds = author.time.seconds;
       let occurred_at = chrono::DateTime::from_timestamp(seconds, 0).ok_or_else(|| {
           SkippedCommit {
               sha: sha.clone(),
               reason: SkipReason::MalformedTimestamp,
           }
       })?;

       Ok(ActivityChunk::new(
           ChunkId::new(sha),
           text,
           Origin::Git,
           SourceRef::file(repo_path.to_string_lossy().into_owned()),
           occurred_at,
       ))
   }
   ```

   The exact `gix::Commit`/`gix::actor` field names above (`message()`,
   `.title`, `.body`, `author()`, `.time.seconds`) must be checked against
   whatever `gix` version resolves in `Cargo.lock` — treat these as the
   intended shape, not a guaranteed-compiling API; adjust to match the real
   `gix` docs if method names differ (e.g. `time.seconds_since_unix_epoch`
   in some versions).

   Update the `read_all` loop body from Task 3's placeholder:

   ```rust
   for info in head.ancestors().all().map_err(...)? {
       let info = info.map_err(...)?;
       any_commit = true;
       let commit = info.object().map_err(|e| {
           LtmxError::Index(format!("could not load commit object: {e}"))
       })?;
       match commit_to_chunk(&commit, &self.repo_path) {
           Ok(chunk) => report.chunks.push(chunk),
           Err(skipped) => report.skipped.push(skipped),
       }
   }
   ```

   (Exact `info.object()` call name again depends on the resolved `gix`
   version's `ancestors()` iterator item type — verify against the crate
   docs at implementation time.)

3. Verify:

   ```text
   cargo test -p ltmx-sources --features git-history -- reads_single_commit_as_one_chunk → PASS
   cargo clippy -p ltmx-sources --features git-history --all-targets -- -D warnings → zero warnings
   ```

4. Run: `git branch --show-current` → confirm `develop`.
   Commit: `git commit -m "feat(ltmx-sources): map commits to chunks via author date and message"`

### Task 5: Diffstat trailing section, merge-commit skip, and `gix` diff feature check

**Crate**: `ltmx-sources`
**File(s)**: `crates/ltmx-sources/src/git.rs`, `crates/ltmx-sources/Cargo.toml`,
root `Cargo.toml`
**Run**: `cargo test -p ltmx-sources --features git-history`

This is the one task flagged in the design as needing a live API check
before coding (see "Tech Stack" above). Before writing any diff code:

0. Run `cargo tree -p ltmx-sources --features git-history -i gix` (or check
   `Cargo.lock` directly) to find the exact resolved `gix` version. Open that
   version's docs.rs page for the `diff` module and confirm which feature
   flag gates tree-diffing (commonly `"tree-diff"` in recent `gix`, but
   verify — do not assume). Add that feature to both the root
   `[workspace.dependencies]` `gix` entry and `crates/ltmx-sources/Cargo.toml`'s
   `gix = { workspace = true, optional = true }` line. Commit this feature
   addition as part of this task, not separately.

1. Write failing tests:

   ```rust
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
       run(&["merge", "-q", "--no-ff", "-m", "Merge branch 'feature'", "feature"]);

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
   ```

   Run both with `cargo test -p ltmx-sources --features git-history -- diffstat`
   Expected: FAIL (no diffstat logic yet; `merge_commit_skips_diffstat` may
   even pass accidentally since nothing emits "---" yet — check the first
   test fails for the right reason)

2. Implement a `diffstat_section` helper and call it from `commit_to_chunk`'s
   caller (the `read_all` loop) only when `commit.parent_ids().count() <= 1`:

   ```rust
   /// Builds the diffstat trailing section for a non-merge commit.
   ///
   /// `parent_tree` is `None` for the root commit, diffed against an
   /// implicit empty tree. Returns `None` when there are no changes (should
   /// not occur for a real commit, but guards against an empty diff
   /// producing an empty, misleading "---" section).
   fn diffstat_section(
       repo: &gix::Repository,
       parent_tree: Option<&gix::Tree<'_>>,
       tree: &gix::Tree<'_>,
   ) -> Option<String> {
       // Exact gix::diff API call -- verify against the version checked in
       // step 0 above before finalizing this body. Shape: walk the tree
       // diff between `parent_tree` (or an empty tree) and `tree`, collect
       // per-path change kind (added/modified/deleted) plus insertion/
       // deletion counts, render as:
       //
       //   "{n} files changed, {ins} insertions(+), {del} deletions(-)\n{per-file lines}"
       //
       // where a per-file line is "  {A|M|D}  {path}".
       todo!("fill in against the real gix::diff API checked in step 0")
   }
   ```

   Replace the `todo!()` with the real implementation once the API is
   confirmed — this is the one spot in the whole plan intentionally left as
   a documented stub rather than guessed-at code, per the design note that
   this needs a live API check. Wire it into `commit_to_chunk`'s caller:

   ```rust
   if commit.parent_ids().count() <= 1 {
       let tree = commit.tree().map_err(...)?;
       let parent_tree = commit
           .parent_ids()
           .next()
           .and_then(|p| p.object().ok())
           .and_then(|o| o.peel_to_tree().ok());
       if let Some(section) = diffstat_section(&repo, parent_tree.as_ref(), &tree) {
           chunk.text = format!("{}\n\n{}", chunk.text, section);
       }
   }
   ```

   (Exact wiring point/borrow shape depends on whether `commit_to_chunk` is
   restructured to take `&gix::Repository` — adjust signatures as needed;
   the behavioral contract — merge commits skip this whole block — is what
   must hold, not the exact function boundary.)

3. Verify:

   ```text
   cargo test -p ltmx-sources --features git-history → all green, including both diffstat tests
   cargo clippy -p ltmx-sources --features git-history --all-targets -- -D warnings → zero warnings
   ```

4. Run: `git branch --show-current` → confirm `develop`.
   Commit: `git commit -m "feat(ltmx-sources): append diffstat section, skip for merge commits"`

### Task 6: Per-commit skip-reason test coverage

**Crate**: `ltmx-sources`
**File(s)**: `crates/ltmx-sources/src/git.rs`
**Run**: `cargo test -p ltmx-sources --features git-history`

Follows the `claude.rs` pattern (`malformed_lines_are_reported_not_swallowed`,
`a_clean_transcript_reports_no_skips`) of asserting skips are collected, not
silently dropped, and that a clean run reports none.

1. Write failing tests:

   ```rust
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
       assert_eq!(report.chunks[0].occurred_at.format("%Y").to_string(), "2020");
   }
   ```

   Run: `cargo test -p ltmx-sources --features git-history -- occurred_at_uses_author_date`
   Expected: this should already PASS if Task 4's `commit.author().time`
   extraction is correct (it reads author time, not committer time) — if it
   fails, that indicates Task 4's implementation accidentally used committer
   date and must be fixed before proceeding. Treat this test as a regression
   guard on that decision, consistent with "verify before claiming done."

2. No new implementation expected if Task 4 was done correctly; if the test
   fails, fix `commit_to_chunk` to read `commit.author()` rather than
   `commit.committer()`.

3. Verify:

   ```text
   cargo test -p ltmx-sources --features git-history → all green
   cargo clippy -p ltmx-sources --features git-history --all-targets -- -D warnings → zero warnings
   ```

4. Run: `git branch --show-current` → confirm `develop`.
   Commit: `git commit -m "test(ltmx-sources): pin author-date semantics and chunk-id stability"`

### Task 7: Module docs and `lib.rs` export cleanup

**Crate**: `ltmx-sources`
**File(s)**: `crates/ltmx-sources/src/git.rs`, `crates/ltmx-sources/src/lib.rs`
**Run**: `cargo doc -p ltmx-sources --features git-history --no-deps`

1. No new test — this is documentation-only, matching the module-doc style
   already present atop `pieces.rs` and `lib.rs`. Expand the one-paragraph
   module doc from Task 1 into a fuller doc comment at the top of `git.rs`
   covering: commit→chunk mapping, author-date rationale, merge-commit
   skip rule, and a pointer to ADR-015 — mirroring the depth of `pieces.rs`'s
   module docs (its "Why this shells out to sqlite3" section is the model
   for "why gix, not git2 or CLI-shelling" here).
2. Confirm `lib.rs`'s `pub use git::{...}` list matches every public type
   actually defined (`GitHistoryReader`, `GitHistoryReport`, `SkippedCommit`,
   `SkipReason`) — add any missing re-export.
3. Verify: `cargo doc -p ltmx-sources --features git-history --no-deps` →
   builds with no warnings; skim the rendered docs for the `git` module.
4. Run: `git branch --show-current` → confirm `develop`.
   Commit: `git commit -m "docs(ltmx-sources): document git history commit-to-chunk mapping"`

### Task 8 (optional, separate from the adapter): Minimal `ltmx-probe` wiring

**Crate**: `ltmx-probe`
**File(s)**: `crates/ltmx-probe/src/main.rs` (or wherever `Command::Brief`
and its sibling command definitions live — locate via
`grep -rn "enum Command" crates/ltmx-probe/src`)
**Run**: `cargo check -p ltmx-probe --features ltmx-sources/git-history`

Only undertake this task if, after Task 7, the adapter is judged unreachable
for any manual/integration verification without CLI wiring. It is
deliberately kept separate from Tasks 1–7 per the brief's instruction not to
bundle CLI wiring into the adapter work. Do not write this task's content in
detail until Tasks 1–7 are complete and the need is confirmed — at that
point, inspect `ltmx-probe`'s existing `Command::Brief` wiring as the
pattern to follow (how it constructs a `ClaudeTranscriptReader` or
`PiecesArchiveReader` today) and add an equivalent path for a single
`--repo <path>` argument constructing one `GitHistoryReader`. This task is
intentionally left as a pointer rather than fully specified code, because
its necessity is conditional and its exact shape depends on `ltmx-probe`'s
current `Command` enum, which was not inspected as part of this plan (out of
scope per the brief).

## Verifying the `gix` Feature Set

`default-features = false, features = ["revision"]` covers `head_id()` and
`.ancestors().all()` (repository opening and history walking). It is very
unlikely to cover tree diffing — Task 5, step 0, is the explicit checkpoint
to add whatever feature gix needs for `diff`-related tree comparison
(`tree-diff` in recent versions, but confirm against the resolved
`Cargo.lock` version's actual docs.rs page, not this plan). Do not add a
speculative diff feature in Task 1; add it exactly when Task 5 needs it, so
the feature list in `Cargo.toml` stays minimal and traceable to the task
that required it.

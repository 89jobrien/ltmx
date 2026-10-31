# ADR-015: Git and Notes Are Chunked at Commit and Note Granularity, With a Generalized Path-Scope Filter

**Status:** Accepted
**Date:** 2026-10-29
**Deciders:** Joseph O'Brien

## Context

[ADR-001](ADR-001-tiered-activity-sourcing.md) put git and notes in tier 0
alongside agent transcripts, on the theory that both are "read state already
on disk" — no capture daemon, no OS permission, just a parser. Tier 0 shipped
for transcripts first (`crates/ltmx-sources/src/claude.rs`); git and notes are
the two sources that remain unbuilt from that tier.

Both need a chunking granularity decided before either adapter is written,
and [ADR-005](ADR-005-spike-first-retrieval-decisions.md)'s discipline —
measure before building — applies here too: the project already has a
measured failure mode to avoid repeating, not just a theory.

### The failure mode this avoids: chunk imbalance, again

The open question logged against **Chunk balance** (`docs/adrs/README.md`,
and `ROADMAP.md` 1.2) is that **action chunks are 72% of the transcript
corpus** and crowd out the prompt chunks that carry intent — the chunks that
actually answer "why did we do X?" are a small minority buried under a large
number of low-signal tool-call renderings. That imbalance was diagnosed, not
assumed: the fix landed as scoring-time weighting rather than re-chunking,
because the material was present and retrievable once ranking stopped
penalizing it (ROADMAP.md 1.2, "measured 2026-10-14").

Splitting git history into **one `ActivityChunk` per file changed per
commit** would reproduce exactly that imbalance by construction. A commit
that touches 40 files generates 40 near-identical "file X changed in commit
Y" chunks and exactly one commit message — the one artifact that actually
states the decision. Multiply across a repo's history and the corpus
drowns the intent-bearing content in file-touch noise, the same shape of
problem 1.2 already paid down for transcripts. Re-introducing it from a new
source would be building the mistake back in deliberately.

## Decision

### Git: one `ActivityChunk` per commit

`text` is the commit message (subject + body) verbatim. The changed-file
list and diffstat summary are appended to that _same_ chunk's text as a
short trailing section — not split into their own chunks — so a query like
"what files changed when we switched to colima" still has lexical surface to
match against, without multiplying chunk count:

```
Switch Docker runtime to colima

Removes the Docker Desktop dependency; colima is scriptable and doesn't
fight the sandbox's network namespace assumptions.

---
3 files changed, 42 insertions(+), 11 deletions(-)
  M  scripts/dev-up.sh
  M  docs/setup.md
  A  .colima/colima.yaml
```

This mirrors `claude.rs`'s own precedent: tool-use blocks in one assistant
turn are joined into a single action chunk (`actions.join("\n")`) rather than
split per tool call, for the same reason — one logical unit of activity,
one chunk.

- **`ChunkId`**: the commit SHA, full 40-char form. Stable and idempotent
  across re-ingestion, matching the `{file}#{uuid}#prompt` scheme the
  transcript parser uses — both key off an identifier the source already
  guarantees is unique and stable, not a derived hash the parser would have
  to maintain itself. A re-run over the same history produces identical ids;
  `git commit --amend` or a rebase produces a new SHA and therefore a new
  chunk, which is correct — the content changed.
- **`SourceRef`**: `SourceRef::file(repo_path)` — the repository root, not a
  line range. Line ranges are for syntactic position in a text file; a
  commit's natural citation is "which repo, which commit," so the SHA (in
  `ChunkId`) carries that half of the reference and `SourceRef.path` carries
  the other. A future citation renderer can special-case `Origin::Git` to
  print `repo@sha` instead of `path:line-line`.
- **`occurred_at`**: **author date**, not commit date. They diverge on
  rebase, cherry-pick, and `commit --amend --date`, and "when was this
  decided" is a question about the author's timeline, not the commit
  graph's. A rebase that moves a commit forward in history should not make
  ltmx believe the decision was made later than it was — that would corrupt
  any time-windowed query (`SearchParams`'s time window, the brief tools)
  for every rebased commit. Commit date is recorded nowhere currently; if a
  "when did this land in the branch" query turns out to matter later, it can
  be added as a second field without revisiting this decision, since nothing
  here depends on commit date being absent.
- **`Origin`**: `Origin::Git` — already a variant, unused until now.
- **`session`**: `None`. A commit has no transcript session to join to by
  construction; the brief/query layer joins git chunks to session chunks by
  time proximity (same mechanism ADR-001 describes for notes — "joining
  notes to the transcript and git activity around the same time" — applies
  identically to git).

### Notes: one `ActivityChunk` per note

ADR-001 frames the value of indexing notes as _joining_, not search — "the
Obsidian vault is already indexed by Obsidian's own search; what ltmx adds is
joining notes to the transcript and git activity around the same time." That
framing settles granularity the same way it did for git: a note's entire
body is one unit of decision-bearing text, parallel to a commit message, and
splitting it defeats the join by fragmenting the very thing a transcript
chunk needs to land next to.

- **`ChunkId`**: file path plus a content hash of the body (not mtime —
  mtime changes on touch without content changing, and a hash keeps
  re-ingestion idempotent against spurious re-saves the way the SHA does for
  git and the `uuid` does for transcripts). Frontmatter changes are part of
  the content for hashing purposes; distinguishing "the note's tags changed"
  from "the note's content changed" is not a distinction retrieval needs to
  make.
- **`text`**: the note body with YAML frontmatter stripped from the indexed
  text but not discarded — frontmatter fields worth surfacing (title, tags)
  are folded into a short leading line, the same trailing-section pattern
  git uses for diffstat, so frontmatter doesn't masquerade as prose but
  isn't lost either.
- **`occurred_at`**: the note's **frontmatter date if present, else file
  mtime**. Obsidian notes commonly carry a `date:` or `created:` frontmatter
  field for daily notes and permanent notes alike; where absent, mtime is
  the best available signal, with the same caveat as any filesystem
  timestamp — editing an old note for a typo nudges its apparent occurrence
  time forward. This is a known, accepted imprecision rather than an
  unexamined one: notes are lower-frequency than commits or transcript
  turns, so the failure mode (a note's time drifting a bit on edit) matters
  less than it would for a high-volume source.
- **`Origin`**: `Origin::Note` — already a variant, unused until now.
- **`SourceRef`**: `SourceRef::file(vault_relative_path)`.
- **Headings are not sub-chunks.** A note with five `##` sections stays one
  chunk. If evidence later shows long notes losing to shorter chunks on
  cosine similarity (the generic "big chunk, diluted embedding" problem),
  that is a scoring-time or embedding-strategy fix — chunking by heading
  reproduces the same per-commit/per-file fragmentation problem notes would
  otherwise avoid, and ADR-001's framing (notes exist for joining, not
  within-note search, since Obsidian's own search already covers that)
  makes within-note splitting the wrong tool even if the symptom shows up.

### `work_prefix`: generalize from a `&str` parameter to a domain-level path-scope concept

Today `filter_by_path` (`crates/ltmx-brief/src/lib.rs`) takes a bare
`work_prefix: &str` and does `chunk.source.path.starts_with(work_prefix)`,
threaded in from `ltmx-probe`'s CLI handler. This works only because every
chunk today comes from one source family (`ClaudeTranscriptReader`, rooted
under `~/.claude/projects`) whose `SourceRef.path` happens to be a filesystem
path that a prefix string can meaningfully partition into "work" and
"personal."

Git and notes both break that assumption in a new way each:

- **Git** `SourceRef.path` is a _repository_ root, not a file within it —
  `/Users/joe/dev/minibox`, not `/Users/joe/dev/minibox/src/main.rs`. A
  prefix check still works (`/Users/joe/dev/` vs `~/personal-notes/`), but
  the semantics shift from "is this file under my work tree" to "is this
  repo one of my work repos" — a repo-identity question, not a path-prefix
  one. A repo renamed or moved (worktree checkout to a different directory)
  silently falls out of scope with no signal that it happened.
- **Notes** `SourceRef.path` is vault-relative (`daily/2026-10-29.md`), which
  has no relationship at all to the filesystem-absolute prefixes
  `work_prefix` currently compares against — `work_prefix` as written would
  simply never match any note path, scoping every note out of
  `BriefKind::Professional` and into `BriefKind::Personal` regardless of
  actual content, by accident of representation rather than by decision.

**Recommendation:** promote path scoping from a caller-supplied `&str` to a
small domain type — e.g. `WorkScope` — that classifies by `Origin` first and
only falls back to path-prefix comparison for origins where a prefix is the
right question (today: `AgentTranscript`). Sketch:

```rust
/// Classifies a chunk's provenance as work, personal, or unscoped.
pub struct WorkScope {
    /// Filesystem prefix under which an `AgentTranscript` chunk counts as work.
    transcript_prefix: String,
    /// Repository roots that count as work, for `Origin::Git` chunks.
    work_repos: Vec<PathBuf>,
    // Origin::Note has no scoping rule yet — see open question below.
}

impl WorkScope {
    pub fn classify(&self, chunk: &ActivityChunk) -> Scope {
        match chunk.origin {
            Origin::AgentTranscript => {
                if chunk.source.path.starts_with(&self.transcript_prefix) {
                    Scope::Work
                } else {
                    Scope::Personal
                }
            }
            Origin::Git => {
                if self.work_repos.iter().any(|r| chunk.source.path.starts_with(r.to_string_lossy().as_ref())) {
                    Scope::Work
                } else {
                    Scope::Personal
                }
            }
            _ => Scope::Unscoped,
        }
    }
}
```

This is a recommendation, not a decision made today — `ltmx-brief` is not
being touched by this ADR, and changing its signature is a separate,
reviewable unit of work. What _is_ decided here is that `work_prefix` as a
bare string must not be the thing git and notes chunks get filtered through
unmodified — doing so would silently misclassify every note and
mischaracterize what a repo-root prefix match even means for git.

## Consequences

- **Chunk count stays proportionate to decisions, not file touches or diff
  size.** A 40-file commit is one chunk, same as a 1-file commit; a
  20-paragraph note is one chunk, same as a 2-line one. This is the same
  trade transcripts already make (prompt vs. per-tool-call action chunks)
  and keeps the three tier-0 sources comparable in shape.
- **Diffstat and file lists are searchable but non-dominant.** Appending
  them as a trailing section means a path-based query still has lexical
  surface (`"docs/setup.md"` appears in the chunk text) without that surface
  consuming a chunk slot of its own.
- **Author-date semantics must be documented wherever `occurred_at` is
  surfaced for git chunks**, so a future reader doesn't assume it tracks
  commit-graph order.
- **`work_prefix` is now known to be insufficient** for two of the three
  tier-0 sources, which is new information `ltmx-brief` did not have when it
  was written against transcripts alone. The fix is scoped out of this ADR
  deliberately — see Open Questions.

## Alternatives Considered

- **One chunk per file-changed-in-commit (git).** Rejected — reproduces the
  72%-action-chunk imbalance from ROADMAP.md 1.2 by construction, this time
  with file-touch chunks instead of tool-call chunks. See Context.
- **One chunk per heading/section (notes).** Rejected for the same reason,
  and because ADR-001 frames notes as a join target, not a within-note
  search target — Obsidian's own search already covers within-note
  retrieval, so fragmenting a note buys nothing ltmx needs and loses the
  single coherent unit the join wants to land next to a transcript chunk.
- **Commit date instead of author date.** Rejected — diverges from author
  date under rebase/cherry-pick/amend, and "when was this decided" is an
  author-timeline question. Noted as addable later without revisiting this
  decision if a commit-graph-order query turns out to need it.
- **Leave `work_prefix` as a bare `&str` and let git/notes adapters produce
  paths shaped to match it.** Rejected — would mean choosing git's
  `SourceRef.path` and notes' `SourceRef.path` representations around a
  filter that lives two crates away in `ltmx-brief`, coupling the source
  adapters' most natural representation (repo root; vault-relative path) to
  an incidental caller instead of the other way around.

## Open Questions

Recorded so they are not mistaken for settled:

- **`WorkScope` is a recommendation, not an implementation.** `ltmx-brief`
  still has the bare-`&str` `filter_by_path`. Whether the replacement is the
  `WorkScope` sketch above, a `SearchParams` field, or something shaped
  differently is undecided — this ADR commits only to "a prefix string is
  not sufficient," not to the replacement's exact shape.
- **`Origin::Note` has no work/personal scoping rule at all** in the
  sketch above, because vault-relative paths carry no inherent work/personal
  signal the way a transcript's filesystem path or a repo's identity does.
  Folder structure within the vault (`work/` vs `personal/`?) or frontmatter
  tags are both plausible and neither is chosen here.
- **Note frontmatter parsing** (YAML date fields, tag extraction) has no
  chosen library yet; [ADR-004](ADR-004-minimize-dependencies.md)'s
  dependency-minimization stance means this should be checked against what
  the workspace already pulls in before adding a YAML crate.
- **Merge commits.** Untouched by this ADR. A merge commit's message is
  often auto-generated ("Merge branch 'develop' into main") and may be low
  signal by a different mechanism than the file-count problem this ADR
  solves — worth measuring, not assuming, per ADR-005's discipline, before
  deciding whether to filter them.
- **Diffstat section format is illustrative, not specified.** The example
  in the Decision section shows a plausible rendering; the exact text
  format (porcelain `--stat` output vs. a hand-rolled summary) is an
  implementation detail for whoever writes `crates/ltmx-sources/src/git.rs`.

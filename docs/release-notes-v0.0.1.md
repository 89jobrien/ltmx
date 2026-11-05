# Release v0.0.1

ltmx is a local-first activity retrieval tool: it reconstructs what you
were doing from durable traces (Claude transcripts, the archived Pieces
database, and now your git history) and serves it back over a local
index. This is the first tagged-shaped release of the project.

## What's New

- **Git history as a source.** You can now index your repositories'
  commit history alongside transcripts and the Pieces archive. Each
  commit becomes a searchable entry with its author date, message and a
  diffstat summary, so questions like "when did I touch the retrieval
  code" return commits, not just chat turns. Enable it with the
  `git-history` feature of `ltmx-sources`.
- **Morning and project briefs.** A new `brief` command in the probe
  tool produces short, evidence-backed summaries of recent activity in
  three flavours — morning, professional and personal — using a local
  Ollama model. Every claim in a brief cites the activity chunks it came
  from.
- **Full retrieval stack.** Local BM25 search, dense vector search via
  Ollama, and a hybrid mode that fuses the two with reciprocal-rank
  fusion. An on-disk embedding cache makes repeat runs near-instant
  (measured ~556x faster on a warm cache).
- **Archive recovery.** The Pieces LTM archive is read directly from the
  on-disk Couchbase/SQLite store (~364k chunks in seconds, opened
  read-only), so years of past activity are searchable without any
  export step.

## Improvements

- Embedding cache survives crashes and resumes long runs; a model swap
  invalidates stale vectors instead of mixing vector spaces.
- Retrieval quality is measured against four fixed query categories via
  `ltmx-probe eval`; see the README for current results.
- Documentation: 15 ADRs record the significant design decisions, and
  the corpus-duplication measurements have been corrected with direct
  counts (transcripts ~34% duplicated; the archive ~0.7%).

## Bug Fixes

- Fixed a deadlock in the local record store caused by an unclosed
  sqlite3 stdin pipe.
- Removed unused dependencies flagged by cargo-machete.
- Fixed the `git-history` build by resolving the correct gix feature set.

## Breaking Changes

None — this is the first release.

## Notes

This project is experimental: retrieval coverage is reported as "results
returned", not "results relevant". Read the hits before drawing
conclusions.

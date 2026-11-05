# Changelog

All notable changes to ltmx are documented here. The project has no git
tags yet, so this initial entry covers the full history from the first
commit to `develop`. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
commits follow Conventional Commits.

## [0.0.1] — Unreleased (2026-11-05)

### Features

#### ltmx-sources

- `GitHistoryReader` — new git-history source adapter behind the
  `git-history` feature flag. Opens a repository via gix, walks HEAD
  ancestors, and maps each commit (author date, message, per-commit
  diffstat for non-merge commits) to one `ActivityChunk`. A malformed
  commit is recorded as a skip, not an abort; merge commits are skipped
  entirely. Chunk IDs are stable across re-reads. (`881494a`, `0d526eb`,
  `f12b239`)

#### ltmx-brief

- New `ltmx-brief` crate: evidence-backed morning, professional, and
  personal briefs over retrieval results, with an Ollama-backed adapter.
  Wired into `ltmx-probe` as a `brief` feature/subcommand (default-on).
  (`1e4a9dc`)

#### ltmx-store

- New `ltmx-store` crate and uniform record types. (`acfe7c4`)

#### workspace

- `ltmx` — local-first activity retrieval over Claude transcripts.
  Hexagonal core in `ltmx-domain` (types, ports, conformance suites);
  adapters in `ltmx-sources` (transcript parser, Pieces archive reader),
  `ltmx-lexical` (in-house BM25), `ltmx-retrieve` (exact cosine + RRF
  hybrid), `ltmx-embed` (Ollama adapter + on-disk embedding cache), and
  `ltmx-probe` (composition root and spike harness). (`6164dd3`)

### Fixes

- ltmx-sources: close the sqlite3 stdin pipe to prevent a deadlock; add
  runnable examples. (`c925238`)
- workspace: remove 5 unused dependencies flagged by cargo-machete —
  thiserror (ltmx-retrieve), serde (ltmx-sources, ltmx-store), tracing
  (ltmx-probe), serde_json (fuzz). (`6586f2d`)
- ltmx-sources: resolve the gix feature set for the history walk and tree
  diff (`sha1`, `blob-diff`); fixes the git-history build. (`881494a`)

### Documentation

- Add ADR-015 and the git-history-source implementation plan. (`0be27f9`)
- List ADR-015 in the ADR index. (`b366031`)
- Fix broken rustdoc intra-doc links across crates. (`e14fb57`)
- Record the full-scale embedding cache measurements (cold 4557.7s vs warm
  8.2s; ~556x). (`d2f9467`)
- Correct the corpus duplication measurement: transcripts are 34%
  duplicated; the Pieces archive is ~0.7%. (`93e9ad5`)

### Chores

- Ignore local mcpmem and taskit artifact files. (`c051d46`, `084f262`)
- Add `memory.mcpmem.code/` (local code-index database) to `.gitignore`.
- Add `taskit-protocol.lock`, required for the taskit flow auto CI gate.
  (`ca2603e`)

### Non-conventional commits

These commits use a `flow:` prefix (the taskit release-flow tooling) and
carry no changelog-relevant content of their own; they promote the develop
→ staging → release → main chain.

- `01247b8` flow: promote develop into staging
- `b4c3369` flow: stage staging into release
- `14a77c0` flow: finish release into main
- `a24b693` flow: finish release into main
- `24148dc` flow: sync main into develop
- `abf3088` flow: sync main into develop
- `*` — `6164dd3` is `feat:` without a crate scope (initial commit)

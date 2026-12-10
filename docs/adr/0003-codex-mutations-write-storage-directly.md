# Codex mutations write Codex's storage directly

Rename, archive/unarchive, duplicate and repath for Codex Sessions are implemented by writing Codex's own storage (rollout `session_meta`, `session_index.jsonl`, `archived_sessions/*.jsonl.zst`, and the `threads` table in `state_5.sqlite`) rather than through `codex app-server` JSON-RPC. This keeps every operation available without the `codex` binary, and keeps repath in place with the Session id unchanged (the API can only repath by forking into a new id).

## Considered Options

- **`codex app-server` (`thread/name/set`, `thread/archive`, `thread/unarchive`, `thread/fork`)** — rejected: requires the binary or daemon, and repath would have to be fork + archive, changing the Session id.
- **Hybrid (API where available, direct write for repath)** — rejected: two mechanisms for one harness.

## Consequences

- We depend on an unversioned, migrating private schema (sqlx migrations, ongoing move toward `thread_history_1.sqlite`). Writes must detect schema drift and refuse rather than guess, and must coexist with a running Codex daemon (WAL mode, per-thread `thread-writer-locks/<id>.lock`).
- Safeguards, all required: verify the `threads` columns we touch via `PRAGMA table_info` and refuse on mismatch (no pinned migration number); refuse when the Session's writer lock is held (Codex has it open); SQLite changes in one transaction with `busy_timeout`, file changes via temp-file + rename, rolled back together; back up the original rollout to agent-history's own data dir before mutating; an ignored integration test runs every mutation against a copied real `~/.codex`.

## Codex read model

Session metadata (name, archived, Working directory, parent edges, timestamps) is read from `state_5.sqlite`, the same store we write; Transcripts are parsed from rollout files (`.jsonl`, or `.jsonl.zst` when archived). The Session list is the union of `threads` rows and rollout files the database does not reference. We do not read `thread_history_1.sqlite`'s `thread_items`, even though it is richer: measured on a real install, every thread with content also has a rollout, while ~2% of real sessions (pre-database history and failed `legacy_to_paginated` migrations) exist only as rollouts; reading items would also oblige our duplicate/repath/transfer writes to maintain that projection, and it lags live Sessions.

## Copies into Codex

A Session copied from another Harness is written as a rollout with both the `response_item`s the model reads and the turn events (`task_started`, `user_message`, `agent_message`, `task_complete`) Codex's apps draw history from, and is added to `threads` with a `preview` (Codex's lists skip threads without one), `has_user_event` and the latest thread's sandbox and approval settings. Codex itself only adds a thread when it resumes it. Without a state database (Codex never run) only the rollout is written.

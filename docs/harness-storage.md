# Harness storage

Where each Harness keeps its history, what agent-history reads and writes, and how the undocumented parts were worked out. None of these formats is a public API: they were learned by reading real installs (read-only) and the tools' own binaries. When a Harness updates and something breaks, start here.

All paths are below `$HOME` by default. Discovery uses `CLAUDE_CONFIG_DIR` and `CODEX_HOME` when set. Explicit `HistoryRoots` such as the fixture home in `fixtures.rs` stay independent of these variables.

## Claude Code

| What | Where |
|---|---|
| Sessions | `.claude/projects/<encoded cwd>/<session id>.jsonl`, with characters outside ASCII letters and digits replaced by `-` |
| Sub-agents | `.claude/projects/<encoded cwd>/<session id>/subagents/agent-<id>.jsonl`; also recognised by a `sessionId` starting with `agent-` |
| Archive (ours) | `.claude/projects-archive/…`, mirroring `projects/` (Claude Code has no archive of its own) |

- One JSON object per line: `user`, `assistant`, `system`, `summary` records with `uuid`, `parentUuid`, `timestamp`, `cwd`, `gitBranch` and `message.content` blocks (`text`, `thinking`, `tool_use`, `tool_result`). `claude_parse.rs` turns them into a Transcript.
- Many `user` records weren't typed by the person: slash-command wrappers, `<bash-input>`, command output, background-task notices and injected context. `injected.rs` turns each into the prompt the person actually typed, a Notice, or nothing.
- Listing reads only the head of each file, cached per file in `head_cache.rs`. Live sessions are followed from the last complete line in `tail.rs`.
- Mutations (`writer.rs`), each written to a temp file and renamed into place:
  - rename puts a single `{"type":"summary"}` record first and drops older ones;
  - archive moves the file to the archive folder;
  - duplicate copies it with a new id;
  - repath moves it to the new encoded-cwd folder and adds a metadata record with the new `cwd`.
- Resume: `claude --resume <id>`, run in the session's directory.

The desktop sidebar reads `sessions/<pid>.json` beside the projects directory. It verifies the PID and available process start time before trusting the Session id and status. Codex uses held writer locks and the last recognized event in the final 128 KiB of a rollout. These observations only affect display. Each mutation makes its own safety checks.

### The Claude desktop app

The app lives in `Library/Application Support/Claude/`. It keeps its own list of sessions, separate from the terminal's (`claude_desktop.rs`):

- **Code tab** (`claude-code-sessions/<account>/<org>/local_<id>.json`): one record per session, pointing at an ordinary `.claude/projects` transcript and carrying the app's title. Sessions the app lists show "Claude desktop" and take that title unless renamed.
- **Cowork** (`local-agent-mode-sessions/<account>/<org>/local_<id>.json`): sessions run in the app's VM. The transcript stays inside the app's folder, at `local_<id>/.claude/projects/<encoded cwd>/<cli session id>.jsonl`, and the cwd exists only in the VM, so the record's user-selected folder stands in as the Working directory. Read-only: no resume, rename, archive or move.
- `config.json` names the account and org the app last used.
- **Copying into the app.** The app reads its session list only at startup, so writing a record directly needs an app restart. Instead, a copy is written as a normal Claude Code transcript and then `claude://resume?session=<id>` is opened. The app (launched if needed) takes the session into its Code tab under the signed-in account and opens it.
  - The link was found by unpacking the app: `npx @electron/asar extract /Applications/Claude.app/Contents/Resources/app.asar <dir>`, then searching `.vite/build/*.js` for `claude-code-sessions` and the URL handler.
  - Demo mode never opens the link.

## Codex

| What | Where |
|---|---|
| Live rollouts | `.codex/sessions/YYYY/MM/DD/rollout-<timestamp>-<thread id>.jsonl` |
| Archived rollouts | `.codex/archived_sessions/<same name>.jsonl`, or `.jsonl.zst` when Codex compressed them |
| Thread metadata | `.codex/state_5.sqlite`: `threads` and `thread_spawn_edges` (parent → child) |
| Names | `.codex/session_index.jsonl` (append-only `{id, thread_name}`) plus `threads.title` |
| Open sessions | `.codex/thread-writer-locks/<thread id>.lock`, held with `flock` by every running Codex that has the thread open, even when idle |
| Newer item store | `.codex/thread_history_1.sqlite` (`thread_items`); deliberately **not** read, see ADR 0003 |

- **Rollouts.** A rollout starts with a `session_meta` line (id, cwd, cli_version, source). After that come `response_item` lines (what the model sees: messages, function calls and outputs, reasoning) and `event_msg` lines (what Codex's own UIs draw: `task_started`, `user_message`, `agent_message`, `task_complete`, `item_completed`). Recent rollouts carry structured `item_completed` items with Codex's own command classification; `codex_parse.rs` prefers those when present.
- Transcript-only reads use the listed rollout and verify its Session id. A missing or replaced file triggers a lookup by id. Reads that need current metadata query the thread by primary key.
- **The `threads` table** includes `id`, `title`, `rollout_path`, `cwd`, `archived`, `archived_at`, `has_user_event`, `preview`/`first_user_message`, `source`, `model_provider`, `cli_version`, `history_mode`, sandbox and approval settings, `is_pinned` and `agent_role`. Columns come and go between Codex versions (sqlx migrations), so writes check `PRAGMA table_info` and refuse on drift.
- **Codex's lists only show a thread when both of these hold:**
  - It has a `threads` row with a `preview`. Codex itself adds the row only when a thread is resumed.
  - Its rollout has `event_msg` turn events. Without them, Codex can resume the thread (the model sees the history) but shows an empty transcript.
  Copies into Codex therefore write both (`transfer.rs`).
- **Mutations** (`codex_write.rs`, ADR 0003): rename, archive/unarchive (move the rollout plus `threads.archived`), duplicate and repath, each with the five safeguards. A thread whose writer lock is held is refused, with "Open in Codex: close it there to archive"; that is the common case for anyone who leaves Codex terminals open. Backups go to `~/.local/share/agent-history/backups/codex/<id>/<timestamp>.jsonl`.
- Resume: `codex resume <id>`.

### Copies between Claude Code and Codex

`AgentHistory::copy_session` reads native records for these copies. It follows Claude's parent chain and the inherited prefix of a Codex fork, including compressed archives. Display events can appear on either side of a Codex response item. The converter prefers the response and uses the events for messages or activity missing from the rollout.

The new JSONL records carry `agent_history` metadata for the trip back. A Claude message split across several response items travels on the first item, with continuation markers on the rest. A Codex response item travels with its Claude entry. The destination gets fresh session and parent-chain IDs. A client that rewrites the file and drops unknown metadata can limit what a later copy restores.

Copies into Codex use the active profile's `model_provider`, then the top-level setting, then `openai`. The rollout header and thread row agree. A failed conversion discards the temporary file, and a failed database registration removes the new rollout.

## Factory Droid

| What | Where |
|---|---|
| Sessions | `.factory/sessions/<encoded cwd>/<id>.jsonl` (Claude Code's JSONL schema) and `<id>.settings.json` |
| Missions | `.factory/missions/<uuid>/` (brief and progress log, shown as a synthetic transcript) |
| Indexes | `.factory/sessions-index.json`, `.factory/task-invocations.json` (not needed for reading) |

- **Sub-agents and mission workers are sessions too.** Their first line has `callingSessionId` naming the session that started them; on one real install that was 4,989 of 5,369 files.
  - They're listed only as Child Sessions of that parent. A child whose parent no longer exists stays top-level, so it isn't lost.
  - In the parent, a `Task` tool result starts with `session_id: <child id>`, which links the call to its child. The line is hidden in the transcript.
- `settings.json` can carry `archivedAt` (Droid's own archive marker). It isn't read or written yet; archiving Droid sessions the Antigravity way is an open option.
- Resume: `droid --resume <id>`.

## OpenCode

- `.local/share/opencode/opencode.db` (SQLite: sessions, messages, parts). Read-only.
- There's no file per session to watch, so live updates poll the `updated` column.
- Resume: `opencode --session <id>`.

## Google Antigravity

Three apps share `.gemini/`: `antigravity` (the IDE's agent), `antigravity-cli` (`agy`) and `antigravity-ide`.

| What | Where |
|---|---|
| Conversations | `.gemini/<app>/conversations/<id>.db`: one SQLite file per conversation, with steps stored as protobuf blobs |
| Titles and state | `.gemini/antigravity-cli/conversation_summaries.db` (covers both apps; `not_fully_idle` marks a running conversation) |
| User annotations | `.gemini/<app>/annotations/<id>.pbtxt` (`ConversationAnnotations` in protobuf **text** format: `title`, `archived`, `archival_status_timestamp`, `starred`, `pinned`, `tags`, `last_user_view_time`, …) |
| Old IDE format | `.gemini/antigravity/conversations/*.pb`, encrypted; skipped (17 on the original install) |

- **Decoding the steps.** The protobuf field numbers come from the `exa.cortex_pb` and `exa.jetski_cortex_pb` descriptors embedded in the `agy` binary.
  - They were recovered by extracting the serialized `FileDescriptorProto`s from the binary and printing the messages and fields; the result is the subset in `antigravity_pb.rs` (decoded with prost).
  - A conversation not in the summaries database is described from its own `trajectory_metadata_blob`.
  - Model names are internal codes, so the footer shows no model.
- **Sub-agents.** `invoke_subagent` starts a separate conversation whose metadata names `parent_conversation_id`; it shows as a Child Session.
- **Rename and archive** (`antigravity_write.rs`, ADR 0005) edit only `title`, or `archived` + `archival_status_timestamp`, in the annotation file, which is created when missing. The rest of the file is kept byte for byte.
  - Archiving covers the whole sub-agent family.
  - Refused while any member is busy: `not_fully_idle`, or its `.db` written in the last 30 s.
  - Refused on syntax the editor doesn't know.
  - Backed up to `backups/antigravity/<id>/`.
  - Re-read afterwards, because a running Antigravity can write its cached copy back over the file.
- `agy` itself has no archive or rename command (only `conversations list / clean / compact`); the IDE's list honours `archived` via `include_archived`.
- Resume: `agy --conversation <id>`.

## agent-history's own data

| File | What |
|---|---|
| `~/.config/agent-history/config.json` | Settings shared by every frontend (Harness commands, terminal); TUI view state at top level, desktop view state under `"desktop"` |
| `~/.local/share/agent-history/search.sqlite` | FTS5 trigram index (ADR 0004). Large on a big history: about 1 GB for ~10k sessions |
| `~/.local/share/agent-history/semantic.sqlite`, `models/` | Semantic search (ADR 0006), present only once turned on |
| `~/.local/share/agent-history/stars.json`, `labels.json` | Stars and Labels, keyed by Harness + Session id |
| `~/.local/share/agent-history/backups/{codex,antigravity}/` | Copies taken before every write into those Harnesses |

## When a Harness changes

1. Reproduce read-only against the real install. Copy the store into a temp dir if a tool needs write access.
2. Add the new shape to `fixtures.rs`, so `--demo` and the tests cover it.
3. For writers, keep refusing on anything unrecognised. A clear "can't do this yet" beats a corrupted history.

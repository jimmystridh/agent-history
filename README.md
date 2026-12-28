<p align="center">
  <img src="docs/images/icon.png" width="128" height="128" alt="Agent History icon">
</p>

<h1 align="center">Agent History</h1>

<p align="center">
  Every coding-agent session on your machine, in one place.<br>
  Claude Code · Codex · Factory Droid · OpenCode · Antigravity
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/screenshot-dark.png">
    <img src="docs/images/screenshot-light.png" alt="Agent History showing a Codex session with its labels, next to the session list grouped by project" width="100%">
  </picture>
</p>

Agent History reads the session history your coding agents already keep on
disk and shows it as one list you can search, read, label and act on. You
don't have to remember which tool you used or where it stores its history.

It comes in three forms, all sharing the same stars, labels and search index:

- **Agent History.app**, a native macOS app styled after the Claude Code and
  Codex apps.
- **`agent-history`**, a keyboard-driven terminal UI.
- **`ah`**, a scriptable CLI with Markdown, JSON and TOON output, plus an
  [agent skill](skills/agent-history/SKILL.md) so your agents can use it too.

Everything stays local: no account, no server, no telemetry.

## Supported sources

| Harness | Source |
| --- | --- |
| Claude Code | `~/.claude/projects/**/<sessionId>.jsonl`; also the Claude desktop app's Cowork sessions and Code-tab titles from `~/Library/Application Support/Claude` (read-only) |
| OpenAI Codex | `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`, plus its state database for titles and archive state |
| Factory Droid | `~/.factory/sessions/<encoded-path>/*.jsonl` and `~/.factory/missions/<uuid>/` |
| OpenCode | `~/.local/share/opencode/opencode.db` |
| Google Antigravity (IDE and `agy` CLI) | `~/.gemini/antigravity*/conversations/<id>.db`, titled by `~/.gemini/antigravity-cli/conversation_summaries.db` |

## Features

**Find anything**

- One list across every harness, grouped by project or sorted by date
  (created or last updated), filterable by harness
- Full-text search over messages, thinking and tool calls (⌘K in the app),
  with tool output on request
- Search for a project by name or path, pin it and filter both the sidebar
  and ⌘K results to that project
- Paste a session id, or any piece of one, to jump straight to it
- Optional semantic search that finds sessions by meaning, in English and
  Swedish, with a local model (a one-time 135 MB download, off until you turn
  it on; macOS on Apple silicon and Linux on glibc)
- "Similar sessions" for any session

**Read comfortably**

- Transcripts rendered like the agents' own apps: Markdown, highlighted code,
  diffs for file edits, collapsible thinking and tool steps
- Sub-agent and child sessions nested under their parent
- Compare sessions in tabs (⌘T) or two resizable panes (⌘\\ for side by
  side, ⇧⌘\\ for stacked). Each pane follows its own session.
- See recorded times, model names, command exit codes and Codex answers.
  The desktop app renders local Markdown images, simple Mermaid flowcharts
  and bar charts in fenced `visual` blocks.
- Sidebar activity shows working, waiting, idle or open sessions where
  the harness provides that information.
- Live tail of running sessions without flicker
- Token usage and model in the footer

**Organise**

- Stars and coloured labels on sessions of any harness; filter the list by
  label, or type `label:` in search
- Rename, archive and restore sessions for Claude Code, Codex and Antigravity,
  with undo
- Move a session to another directory (Claude Code and Codex)

**Act**

- Resume a session in its own agent, in a new Ghostty, iTerm or Terminal
  window, or copy the resume command
- Copy a session between Claude Code, the Claude desktop app's Code tab,
  Codex and Droid
- Export a session as a standalone HTML page
- Keyboard shortcuts for every common action, using the TUI's letters (A
  archive, U undo, S star, L labels, R resume…) plus Mac chords such as ⌘⌫ to
  archive; press ? in the app for the full list

## Install from source

You need stable Rust.

**Desktop app (macOS)**

```bash
crates/agent-history-gui/bundle.sh
cp -R "target/release/bundle/Agent History.app" /Applications/
```

**Terminal UI and CLI**

```bash
cargo install --path .                          # agent-history
cargo install --path crates/agent-history-cli   # ah
```

## Quick start

Open **Agent History** from Applications, or in a terminal:

```bash
agent-history          # the terminal UI
ah list                # recent sessions as Markdown
ah search "flaky test" # search everything
```

Try either app with generated demo data instead of your own history:

```bash
cargo run --release -p agent-history-gui -- --demo
cargo run --bin agent-history -- --demo
```

Both apps find each harness's history under your home directory on their own.
`agent-history --projects-dir <dir>` points the TUI at another Claude Code
projects directory.

## TUI Keybindings

General:

| Key | Action |
| --- | --- |
| `?` | Help |
| `i` | Session info |
| `,` | Settings |
| `Ctrl-C` | Quit |

List view:

| Key | Action |
| --- | --- |
| `Up` / `Down` | Move selection |
| `PgUp` / `PgDn` | Page through sessions |
| `g` / `G` | Jump to first / last row |
| `Enter` | Open selected session or expand group |
| `/` | Search all sessions |
| `n` | Rename selected session (Claude Code, Codex, Antigravity) |
| `p` | Change selected Claude Code session path |
| `a` | Archive or restore selected session (Claude Code, Codex, Antigravity) |
| `A` | Toggle archive view |
| `*` | Star or unstar selected session |
| `#` | Add or remove labels on selected session (comma-separate several) |
| `u` | Undo last archive or restore |
| `d` | Duplicate selected Claude Code session |
| `t` | Transfer selected session to another harness format |
| `r` | Resume selected session |
| `e` | Export selected session to HTML |
| `f` | Filter by selected path |
| `x` | Clear filter and search |
| `s` | Pick sort key |
| `o` | Toggle sort order |
| `H` | Pick harness filter |
| `Tab` | Toggle grouped mode |
| `w` | Toggle filesystem watcher |
| `q` | Quit |

Conversation view:

| Key | Action |
| --- | --- |
| `Up` / `Down` | Scroll |
| `PgUp` / `PgDn` | Page |
| `g` / `G` | Jump to top / bottom |
| `/` | Search within the conversation |
| `n` / `N` | Next / previous search match |
| `t` | Show or hide tool calls |
| `T` | Expand or collapse tool calls |
| `r` | Resume session |
| `e` | Export to HTML |
| `Esc` / `q` | Return to list |

Settings (`,`), on the semantic search line:

| Key | Action |
| --- | --- |
| `Space` | Turn semantic search on (downloads the model), or off after a second press (deletes the model and its index) |
| `r` | Rebuild the semantic index |

## CLI Usage

The `ah` command is useful for scripts, shell pipelines, and quick inspection.

```bash
# List sessions, most recently active first (--sort created for start time)
ah list

# Group them by project, or keep one project (a name, or a path inside it)
ah list --by-project
ah list --project agent-history
ah list --project .

# Include archived sessions (Claude Code, Codex, Antigravity)
ah list --archived

# List one harness
ah list --harness codex

# Star a session (any harness), list starred ones, remove a star
ah star <session-id>
ah list --starred
ah unstar <session-id>

# Label a session (any harness; new labels are created), list by label
ah label <session-id> bug follow-up
ah list --label bug --label follow-up        # both labels
ah list --label bug --label follow-up --any  # either label
ah unlabel <session-id> follow-up

# List labels; rename (onto an existing label to merge), recolour, delete
ah labels
ah labels rename bug regression
ah labels color regression teal
ah labels delete follow-up

# Show one session
ah show <session-id>

# Search with the index the desktop app and TUI share: sessions containing
# every word, in messages, thinking and tool calls. The first search on a
# large history builds the index, with progress on stderr.
ah search "database migration"
ah search "migration" --project agent-history --label bug --limit 10
ah search 0a7d2f6b          # a session id, or any piece of one

# Also look in tool output (command results, file contents); slower
ah search "connection refused" --tool-output

# Semantic search: turn it on (downloads the model, then embeds every session
# in the background of later commands), check it, rebuild it or remove it
ah semantic on
ah semantic
ah semantic rebuild
ah semantic off

# When it's on, search merges sessions with the words and sessions close in
# meaning; quotes, --exact or --meaning pick one side
ah search "flaky watcher test"
ah search "hur stjärnmärker jag en session" --meaning
ah search '"connection refused"'

# Sessions close in meaning to one session
ah similar <session-id>

# Resume a session in its own agent: in this terminal, in a new Ghostty,
# iTerm or Terminal window (the one chosen in the desktop app by default),
# or print the command
ah resume <session-id>
ah resume <session-id> --terminal
ah resume <session-id> --terminal iterm
ah resume <session-id> --print

# Export a session as a standalone HTML page (and open it)
ah export <session-id> --open
ah export <session-id> --out ~/Desktop

# Copy between Claude Code and Codex, with a new session ID
ah transfer <session-id> --to codex
ah transfer <session-id> --to claude

# Copy from archived Codex history without restoring the source
ah -H codex convert <session-id> --archived --to claude

# Copy a session into the Claude desktop app's Code tab, which opens it there
# (or --to claude for Claude Code's terminal history; the two keep separate lists)
ah transfer <session-id> --to claude-desktop

# Emit JSON or TOON instead of Markdown
ah search "panic" --format json
ah list --format toon
```

Mutation commands (Claude Code and Codex; `rename`, `archive` and
`unarchive` also work for Antigravity, using its own title and archived flag):

```bash
ah rename <session-id> "New title"
ah archive <session-id>
ah unarchive <session-id>
ah duplicate <session-id>
ah repath <session-id> /path/to/project
```

`ah transfer` (alias `ah convert`), the TUI's `t` picker and the desktop app's
**Copy to** menu leave the original in place. Resume the new ID from its
working directory with `claude --resume <new-id>` or `codex resume <new-id>`.

Copies between Claude Code and Codex follow the active conversation branch
and preserve timestamps, text, inline images, tool arguments, call IDs and
results. The copy keeps provider-specific data such as signed thinking blocks,
opaque reasoning and compaction checkpoints in local metadata for a return
trip. Codex developer messages become historical notes in Claude Code.
The destination uses its own tools, permissions and model settings.

The default history locations respect `CLAUDE_CONFIG_DIR` and `CODEX_HOME`.
When a session has no recorded working directory, the copy uses the current
directory. The Claude desktop app requires an existing session folder.

The available destinations are `claude`, `claude-desktop`, `codex` and `droid`.
Other transfers use a text transcript. OpenCode and Antigravity are sources only.

Use `ah --help` or `ah <command> --help` for the full command surface.

## Architecture

The workspace has four Rust crates:

```text
.
├── src/                         # agent-history TUI binary
├── crates/agent-history-lib/    # readers, unified session model, mutations, search
├── crates/agent-history-cli/    # ah CLI binary
└── crates/agent-history-gui/    # Agent History desktop app (Rune)
```

The library crate owns the durable model:

- `Harness` identifies the producer: Claude, Codex, Droid, OpenCode, or Antigravity.
- `SessionKind` distinguishes file-backed sessions, Factory missions, and OpenCode rows.
- `SessionLocator` is a typed locator used to fetch transcripts without leaking storage details into UI or CLI code.
- `AgentHistory` aggregates all harness readers and exposes live/archive listing and transcript lookup.

The TUI keeps rendering and interaction state in small modules, while expensive work
such as sorting, searching, and refreshes runs in background workers.

## Configuration

Preferences are stored under:

```text
~/.config/agent-history/config.json
```

Persisted settings include watcher state, sort key/order, path filter, harness
filter, grouped mode, resume commands, and quit-after-launch behavior.

## Privacy

`agent-history` reads local files and local SQLite databases only. It does not
send session content anywhere. Semantic search runs its model on your machine;
turning it on downloads the model from Hugging Face once, and nothing else. HTML exports are written under `./exports/` from
the current working directory.

## Development

```bash
cargo fmt
cargo test --workspace
cargo clippy --all-targets --all-features -- -D warnings
```

Run ignored tests when you want checks that may require real local data:

```bash
cargo test --workspace -- --ignored
```

## License

MIT

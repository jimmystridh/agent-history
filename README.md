# agent-history

Browse local coding-agent session history from one terminal UI.

`agent-history` gives you a unified, fast, keyboard-driven view over conversations
created by Claude Code, OpenAI Codex CLI, Factory Droid, OpenCode and Google
Antigravity. It reads
your existing local session files and databases, normalizes them into one list,
and lets you search, inspect, resume, archive, and export sessions without
remembering where each harness stores its history.

The repository also includes `ah`, a scriptable CLI for listing, showing,
searching, and mutating supported sessions.

## Supported Sources

| Harness | Source |
| --- | --- |
| Claude Code | `~/.claude/projects/**/<sessionId>.jsonl`; also the Claude desktop app's Cowork sessions and Code-tab titles from `~/Library/Application Support/Claude` (read-only) |
| OpenAI Codex CLI | `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl` |
| Factory Droid | `~/.factory/sessions/<encoded-path>/*.jsonl` and `~/.factory/missions/<uuid>/` |
| OpenCode | `~/.local/share/opencode/opencode.db` |
| Google Antigravity (IDE and `agy` CLI) | `~/.gemini/antigravity*/conversations/<id>.db`, titled by `~/.gemini/antigravity-cli/conversation_summaries.db` |

## Features

- Unified session list across Claude Code, Codex, Droid, OpenCode and Antigravity
- Per-harness badges and filtering
- Stars on sessions of any harness, shared by the TUI, the CLI and the desktop app
- Labels on sessions of any harness, shared the same way; the desktop app filters the list by them and `label:` narrows its search
- Keyboard shortcuts in the desktop app for every common action, using the TUI's letters (A archive, U undo, S star, L labels, R resume, N rename…) plus Mac chords such as ⌘⌫ archive; press ? for the full list
- Group sessions by working directory
- Sort by created time, path, or last message time
- Lazy first-message previews for quick startup on large histories
- Background global search across transcripts
- Optional semantic search: finds sessions by meaning, in Swedish and English, with a local model (a one-time 135 MB download, off until you turn it on; macOS on Apple silicon and Linux on glibc)
- Conversation reader with Markdown-ish formatting and syntax-highlighted code fences
- Tool-call display with collapsed/expanded modes
- Session info, settings, and picker modals
- HTML export with readable styling and collapsed tool results
- Session mutations: duplicate and repath for Claude Code and Codex; rename, archive and restore for Claude Code, Codex and Antigravity
- Transfer sessions into another file-backed harness format
- Resume sessions in the original working directory
- `ah` CLI with Markdown, JSON, and TOON output

## Install From Source

Requirements:

- Rust stable
- A terminal with good Unicode and color support

Build everything:

```bash
cargo build --release --workspace
```

Run the TUI from source:

```bash
cargo run --bin agent-history
```

Install the TUI binary:

```bash
cargo install --path .
agent-history
```

Install the CLI:

```bash
cargo install --path crates/agent-history-cli
ah list
```

## Quick Start

Launch the browser:

```bash
agent-history
```

Use a custom Claude Code projects directory:

```bash
agent-history --projects-dir ~/.claude/projects
```

Try the included demo data:

```bash
cargo run --bin agent-history -- --demo
```

The app auto-discovers the supported harness locations under your home
directory. If no sessions exist yet, the list will simply be empty.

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

# Copy a Claude Code session into Codex history format
ah transfer <session-id> --to codex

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

Transfer targets currently supported by `ah transfer` are `claude`, `codex`,
and `droid`. OpenCode and Antigravity can be used as sources, but writing into
them is not supported because their history is stored in SQLite.

Use `ah --help` or `ah <command> --help` for the full command surface.

## Architecture

The project has three Rust crates:

```text
.
├── src/                         # agent-history TUI binary
├── crates/agent-history-lib/    # readers, unified session model, mutations
└── crates/agent-history-cli/    # ah CLI binary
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

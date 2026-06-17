# agent-history — Unified Agent Session History TUI

A fast, keyboard‑driven terminal UI for exploring your local agent coding session history across multiple harnesses in one place.

It unifies sessions from:

| Harness | Source |
|---------|--------|
| **Claude Code** | `~/.claude/projects/**/<sessionId>.jsonl` |
| **OpenAI Codex CLI** | `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl` |
| **Factory Droid** | `~/.factory/sessions/<encoded-path>/*.jsonl` + `~/.factory/missions/<uuid>/` |
| **OpenCode** | `~/.local/share/opencode/opencode.db` (SQLite) |

The TUI presents a sortable conversation list (Harness | Time | CWD | First Message) and lets you open a chat to read with search and code‑aware formatting. You can export any conversation to a clean HTML file. Filter the list to a single harness with `H`.

A companion CLI (`ah`) provides `list`, `show`, and `search` with `--harness` filtering and Markdown/JSON/TOON output.

---

## Features

- Unified conversation list across all harnesses
  - Each row shows a colored harness badge: `CC` Claude, `CX` Codex, `DR` Droid, `OC` OpenCode
  - Droid missions are marked with 🚀 and rendered as a synthetic transcript (brief + progress log)
  - Harness filter (`H`): cycle All → Claude → Codex → Droid → OpenCode → All (persists)
  - Columns: Time, CWD (home shortened to `~`), First Message (first non‑empty User message)
  - Lazy previews: first message is populated only for rows on screen (keeps startup snappy)
  - Global search across all conversations (`/`)
    - Filters the list to conversations with at least one match
    - Runs in the background; title shows a spinner while running
  - Live updates (watch mode):
    - The list auto‑refreshes when files in `~/.claude/projects` change
    - Toggle on/off with `w`; preference persists to `~/.config/agent-history/config.json`
  - Preferences that persist in `~/.config/agent-history/config.json`:
    - Watcher on/off, sort key/order, CWD filter, harness filter, Claude command
  - Filter by CWD (`f`), clear filter/search (`x`)
  - Sorting (async, non‑blocking):
    - Default sort: newest session first (created desc)
    - Cycle sort key (`s`): created → path → last‑message → created
    - Toggle order (`o`): asc/desc

- Chat view
  - Simple Markdown‑ish rendering, inline code styling
  - Code fences preserved; tool invocation/output rendered clearly
  - Search with `/` (type → Enter), navigate results with `n` (next) / `N` (prev)
  - Current match line highlighted (yellow background + black text)

- Tool result handling
  - Empty tool results omitted (no stray headers)
  - Edit tool (name `Edit`) parsed specially: shows unified diff between `old_string` and `new_string` with `diff` code fence

- Session info modal
  - Press `i` to view detailed information about the selected conversation
  - Modal appears as an overlay and can be closed with `Esc`

- Settings modal
  - Press `,` (comma) to open settings configuration
  - Configure Claude command (defaults to "claude")
  - Configure quit-after-launch behavior (defaults to "Yes")
  - Use ↑/↓ to navigate between fields, type directly to edit
  - Press `Enter` to save all changes, `Esc` to cancel and restore original values
  - Settings persist to `~/.config/agent-history/config.json`

- Session resumption
  - Press `r` to resume the selected session in Claude Code
  - Executes the configured Claude command with `--resume <session_id>` in the session's project directory
  - Supports command switches (e.g., `claude --verbose` becomes `claude --verbose --resume <session_id>`)
  - Behavior after Claude exits depends on "Quit after launch" setting:
    - "Yes": Application exits (does not return to browser)
    - "No": Returns to agent-history TUI for continued browsing (terminal state fully restored)
  - Terminal state is properly restored for the launched session
  - Displays informational message showing the command executed and directory used

- Export
  - Export current conversation to `exports/conversation-<id>.html` (`e`) and open in default browser
  - Tool results are collapsed in `<details>` sections to keep pages readable

---

## Download

Pre-built binaries are available on the [Releases page](https://github.com/jimmystridh/agent-history/releases).

**Note for macOS users**: The macOS builds are currently not notarized. You may need to right-click the binary and select "Open" the first time, or run `xattr -d com.apple.quarantine agent-history` to remove the quarantine flag.

---

## Quick start

Requirements:
- Rust (stable) with `cargo`
- macOS or Linux terminal (TrueColor/TMUX compatible works best)

Build and run:
```
cd agent-history
cargo build
cargo run
```

The app auto-discovers sessions from all supported harnesses (`~/.claude`, `~/.codex`, `~/.factory`, `~/.local/share/opencode`). If none are found you'll see an empty list.

Using a custom Claude projects directory:
- Run with `--projects-dir <path>` to point at a different Claude Code projects folder.
- Example with included demo data: `cargo run -- --projects-dir agent-history/demo_data/projects`
- Demo data uses `cwd` under `/Users/js/...` so `~` abbreviation appears on that system.

---

## Key bindings

List view:
- Up/Down: move selection
- PgUp/PgDn: page
- Home / g: go to top
- End / G: go to bottom
- Enter: open selected conversation
- H: cycle harness filter (All / Claude / Codex / Droid / OpenCode)
- f: filter to selected CWD
- x: clear filter and search
- /: global search across all conversations (type → Enter to run; Esc cancels input)
- w: toggle file watcher (live updates)
- s: cycle sort key (created → path → last‑message)
- o: toggle sort order (asc/desc)
- i: show session info modal
- , (comma): open settings modal
- r: resume session in Claude Code
- e: export to HTML and open
- q: quit (only when not typing a search)

Chat view:
- Up/Down: scroll one line
- PgUp/PgDn: page scroll
- Home / g: go to top
- End / G: go to bottom
- `/`: start a search (type → Enter to confirm; Esc cancels input)
- n / N: next / previous match
- e: export to HTML and open
- Esc / q: back to list (when not typing a search)

---

## Data model

- Sources (auto-discovered):
  - Claude Code — `~/.claude/projects/**/<sessionId>.jsonl`
  - Codex — `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`
  - Droid — `~/.factory/sessions/<encoded-path>/*.jsonl` + `~/.factory/missions/<uuid>/`
  - OpenCode — `~/.local/share/opencode/opencode.db` (SQLite)
- `AgentHistory` aggregates per-harness readers (`ChatReader`, `CodexReader`, `FactoryReader`, `OpenCodeReader`) and provides:
  - `list_sessions(filter)` → unified list of `ConversationMeta` (id, harness, cwd, created/updated, summary)
  - `get_messages_for(harness, is_mission, id, file)` → flattened `{role, content}` messages
  - `latest_message_time_ms(meta)` for last-message sorting
- First message preview logic prefers the first non-empty User message; falls back to first non-empty of any role.

---

## Rendering

- List header is aligned to column widths calculated for the current terminal size.
- CWD column is truncated/padded safely and replaces your home directory with `~`.
- Chat messages are rendered with minimal styling that preserves content and line breaks.
- Tool events:
  - `Edit` tool shows a unified diff with a `diff` code fence
  - Tool results with no content are omitted

---

## Export to HTML

`e` in list or chat view writes `exports/conversation-<id>.html` and opens it in your default browser.

- Markdown is rendered to HTML (headings/lists/inline code/quotes/code blocks)
- Tool results are collapsed using `<details><summary>Tool Result (N lines)</summary>…</details>`
- Uses simple, readable CSS that works in light/dark mode

---

## CLI usage

The `ah` CLI (built from `crates/agent-history-cli`) offers scripted access with Markdown/JSON/TOON output:

```
# List all sessions across every harness
ah list

# List only Droid sessions (sessions + missions)
ah -H droid list

# Show a specific session as Markdown
ah -H opencode show ses_12aa11418ffe4aIvjTJeOHHQkv

# Search across all harnesses, JSON output
ah --format json search "database migration"

# Harness filter values: claude, codex, droid, opencode
```

Mutation commands (`rename`, `archive`, `unarchive`, `duplicate`, `repath`) are Claude Code-only.

---

## Performance & UX

- Listing reads only the first ~50 lines of each JSONL file for metadata; full previews load lazily for on-screen rows
- OpenCode sessions are read from SQLite (sub-millisecond listing)
- Sorting runs asynchronously; the UI remains responsive and shows a "sorting…" badge in the title while results compute
- Chat search works on a plain-text mirror of the view to avoid ANSI/style complexity

---

## Troubleshooting

- "No conversations found": ensure at least one of `~/.claude/projects`, `~/.codex/sessions`, `~/.factory`, or `~/.local/share/opencode/opencode.db` exists with session data
- Slow resorting on large histories: sorting is done in the background; a temporary "sorting…" indicator will be shown until complete
- Terminal issues (colors/borders): try a 24-bit color-capable terminal, or check tmux config for truecolor support

---

## Project layout

```
agent-history/
├─ src/
│  └─ main.rs                       # TUI, keybindings, search, sorting, export, layout
├─ crates/
│  ├─ agent-history-lib/src/        # Per-harness readers + AgentHistory aggregator
│  │  ├─ reader.rs   # Claude Code JSONL reader + shared ConversationMeta/Message
│  │  ├─ codex.rs    # Codex CLI reader
│  │  ├─ factory.rs  # Droid sessions + missions
│  │  ├─ opencode.rs # OpenCode SQLite reader
│  │  ├─ unified.rs  # AgentHistory aggregator
│  │  └─ harness.rs  # Harness enum
│  └─ agent-history-cli/src/        # `ah` CLI (list/show/search + Claude-only mutations)
├─ Cargo.toml          # Dependencies: ratatui, crossterm, chrono, rusqlite, similar, open, etc.
└─ README.md           # This file
```

---

## Roadmap / Ideas

- Inline substring highlighting (not just full-line) for search matches
- Configurable column widths and visible columns
- Write operations (archive/rename) for non-Claude harnesses
- Richer syntax highlighting via `syntect` (optional feature)

---

## A note on privacy

This tool reads your local agent session logs under `~/.claude`, `~/.codex`, `~/.factory`, and `~/.local/share/opencode`. No data is sent anywhere. Exported HTML files are written under `./exports/` in your current working directory.

---

## License

MIT License

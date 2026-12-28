# Desktop session browser — spec

Decisions from the design interview that are not recorded as ADRs. Terms are defined in [`CONTEXT.md`](../CONTEXT.md); architectural decisions live in [`docs/adr/`](adr/).

## Scope

- A native desktop browser for Sessions from every Harness, built on Rune + `rune-kit` (ADR 0002), styled with `rune-theme-opencode` (OpenCode desktop look), light and dark following the system.
- Full action parity with the TUI. Claude Code and Codex support every mutation (rename, archive/unarchive, duplicate, repath); Antigravity supports rename and archive/unarchive; Droid and OpenCode support what they support today. Actions a Session does not support are **hidden**, driven by a capability query in the library shared by TUI, `ah` and GUI.
- macOS first. The TUI and `ah` stay cross-platform, first-class, and are migrated onto the shared library services rather than replaced.

## Packaging

- Crate `crates/agent-history-gui`, binary `agent-history-desktop`, macOS bundle `Agent History.app` (ad-hoc signed; no notarisation in v1).
- Rune is pinned to one `dev` rev; its `[patch.crates-io]` block lives in the root `Cargo.toml`. The root package (TUI) is not moved.
- CI builds the GUI and checks goldens on macOS only.

## Library services (shared by all frontends)

- **Transcript model** (ADR 0001): Turns of typed Parts (text, thinking, Tool call); Tool calls paired with results and carrying a Tool kind; sub-agent Tool calls link to their Child Session. Shell commands are classified into read/search where recognisable.
- **Projects**: Working directory → git repository root (linked worktrees resolve to their main repository via `.git` → `commondir`); fall back to the Working directory; Sessions with none go to an "Unknown" Project. Four background workers look up each distinct directory once. The sidebar waits up to 40 ms per batch, groups unresolved Sessions by Working directory, then regroups them on refresh when Git responds.
- **Startup** uses a private, disposable `catalog-v1.json` in the agent-history data directory. It stores Claude Code and Droid file metadata, skipping entries with titles or summaries longer than 240 characters. JSONL previews keep the activity time and up to 120 characters of a title or first prompt, plus an ellipsis for longer text. Each launch rediscovers files and checks their size and modification time before reuse. An unreadable cache triggers a fresh scan. The search index reuses the first listing and adds the other scope independently.
- **Child Sessions**: listed only through their parent; search hits inside a child surface on the parent; mutations of a parent carry its children; children are never mutated alone.
- **Codex** (ADR 0003): metadata from `state_5.sqlite`, Transcripts from rollouts, list = union; direct writes with the five safeguards.
- **Antigravity archive**: Antigravity's own flag. Archive and restore set or clear `archived` and `archival_status_timestamp` in `<app>/annotations/<id>.pbtxt` (protobuf text format, created when missing) for the conversation and its Child Sessions, leaving every other field byte-for-byte; the reader sorts conversations into live or archived by that flag and prefers an annotation `title`. Refused for the whole family while a member is busy (summaries `not_fully_idle`, or its `.db` written in the last 30 s) and for annotation syntax the editor does not know; the original is backed up to `backups/antigravity/<id>/`, written atomically, and re-read afterwards to catch Antigravity writing its cached copy over it.
- **Search** (ADR 0004): FTS5 trigram index over text, thinking and Tool call inputs; tool output only on explicit opt-in. A query that looks like a Session id (one word of six or more letters, digits, `-` or `_`, with a digit) also matches Session ids, in any case and any part, and those Sessions lead the results, in ⌘K, the TUI and `ah search`; such a query skips meaning search.
- **Semantic search** (ADR 0006): off until turned on, because it downloads a ~135 MB model. The desktop app offers it once on first start in a card ("Turn on" / "Not now"; dismissing is remembered as `desktop.semantic_prompt_dismissed`); Settings › Semantic search always has Turn on, Rebuild and Remove (asks once), with download and embedding progress. The TUI has it in its settings modal (Space turns on, or off after a second press; `r` rebuilds), the CLI has `ah semantic [on|off|rebuild]`. When on, ⌘K merges word and meaning hits and tags meaning-only ones "Similar"; a session's menu has "Find similar sessions"; `ah search` merges by default (`--exact` / `--meaning` pick one) and `ah similar <id>` lists neighbours.
- **Resume**: per-Harness resume command built in the library; the GUI launches it in an external terminal (Ghostty first, then iTerm2, Terminal.app; others later) or copies `cd '<dir>' && <command>` to the clipboard.
- **HTML export** moves from the TUI into the library.

## Settings and data

- Settings: `~/.config/agent-history/config.json`. Shared keys (Harness commands, preferred terminal) are read by every frontend; TUI view state keeps its existing top-level keys; GUI view state lives under `"desktop": { … }`. Writes re-read, merge only changed keys, and replace the file atomically (temp file + rename).
- Claude desktop app (read-only): Cowork sessions are listed from the app's `local-agent-mode-sessions` records and the transcripts its VM kept, with the app's title, archive state and the user-picked folder as Working directory; they show "Cowork" instead of the Harness name and offer no Resume, rename, archive, duplicate or move. Code-tab sessions are ordinary Claude Code transcripts that the app also lists; they show "Claude desktop" instead of the Harness name and take the app's title unless renamed. Copying to "Claude Code (desktop app)" writes the Claude Code transcript and opens `claude://resume?session=<id>`, the app's own link for taking a terminal session into its Code tab: the app, launched if needed, writes its record under the account it is signed in to and opens the copy, with no restart (it reads its session list only at start). It needs the Session's folder to exist. Demo mode never opens the link; if opening fails, the copy stays in Claude Code's history and the app lists it after a restart. The app's session folders are watched.
- Transcript links: web links open in the browser; links to local files and folders (absolute, `~/`, `file://`, or relative to the Working directory, with any `:line`, `:line:col` or `#L12` suffix dropped) open in their default app; files that would run are revealed in Finder instead; a file that is gone says so.
- Data: `~/.local/share/agent-history/` — `labels.json` (Labels and which Sessions have them, written and watched like Stars), `stars.json` (Stars; the TUI marks them `★` and toggles with `*`, `ah star` / `ah unstar` / `ah list --starred` in the CLI; written like settings: re-read, merge, atomic replace; watched so other frontends' changes show live), `catalog-v1.json` (disposable startup cache), `search.sqlite`, `semantic.sqlite` and `models/` (Semantic search, removed by turning it off), and `backups/codex/<id>/<timestamp>.jsonl` before every Codex mutation.
- Settings window (⌘,): Harness commands, terminal, theme (system/light/dark), search-tool-output default, index status + rebuild, Semantic search (turn on, rebuild, remove).

## Window layout

- **Sidebar**: search field (⌘K), Harness filter (All · Claude · Codex · Droid · OpenCode · Antigravity), mode toggle:
  - The folder button filters by Project in both sidebar views and ⌘K search. Search by name or path, pin Projects to put them first, and press Return to select. Click the Project in the Session header to narrow to it. Clear with × or All projects. The choice and pins persist independently of Session Stars.
  - *By Project*: collapsible Projects ordered by most recent Session, Top-level Sessions beneath.
  - *By Date* ("Recent"): flat list with Today / Yesterday / This week / Earlier headers, Project name as a muted second line. A "Sort by" picker switches between last activity (Updated) and start time (Created); the choice applies to ordering, date headers and row times, and is remembered.
  - Row: name, Harness glyph, relative time, Live Session status (Working, Waiting for input, Idle or Open). A background worker checks Claude Code process records, Codex writer locks and recent events, and Antigravity activity every three seconds. Droid and OpenCode use a 30-second activity estimate. A filled star before the time on Starred rows. An **Archived** entry at the bottom switches to the archive scope.
  - On hover (the selected row too), a star toggle and an archive box take the time's place without reflowing the row. Harnesses without archiving show only the star; a Session open in Codex shows the box dimmed with "Open in Codex: close it there to archive", and a running Antigravity conversation with "Still running in Antigravity: wait until it is idle to archive". In the archive scope the box is a restore button.
  - *Labels*: rows show up to three dots in their Labels' colours before the time. A collapsible **Labels** section above Archived lists every Label with how many listed Sessions have it; clicking one filters the list by it, clicking more adds them. Active filters show as removable chips under the view controls, with an **Any of / All of** switch and Clear; the filter combines with the Harness filter, applies in both modes and is remembered. ⌘K narrows by `label:name` words, suggests Label names while one is typed (Tab or Enter completes) and shows the narrowing Labels as chips.
  - *Starred*: in both modes, live Starred Sessions leave their usual place for a collapsible "Starred" group at the top, newest first; it is absent when nothing live is starred. Archiving keeps the Star and restoring brings the Session back to Starred.
  - Order is last activity, re-sorted only when the sidebar has been idle (no hover/scroll/focus) for ~2 s, with an animated reorder; the selected row keeps its screen position.
- **Header**: Session name, Harness badge, Project · git branch · model · started · duration, `⋯` actions menu (also the sidebar row context menu): Star/Remove star, Resume ▸ (terminal / copy command), Rename, Archive/Unarchive, Duplicate, Repath, Copy to ▸ (Claude Code (terminal), Claude Code (desktop app), Codex, Droid; never where the Session already is), Export HTML, Reveal in Finder, Copy id. A filled star by the title of a Starred Session unstars it. The Session's Labels follow as chips (× removes one) and a tag button (`L`) opens the label picker: type to narrow or name a new Label, Enter ticks or creates. The actions menu has Labels ▸ with a tick per Label and New label…. Settings › Labels renames (merging into an existing name), recolours and deletes Labels everywhere, deleting only after a second click. A details popover shows file path, id and other metadata.
- **Archive and restore** happen at once from the hover button, the menu or ⌘⌫, and end in a toast with **Undo** (also ⌘Z while it shows) that reverses them.
- **Transcript**: centred column (~760 px max). Replies can show local Markdown images (PNG, JPEG, GIF, WebP) within the Session directory. Decoding runs in the background, limited to 12 images per open Session and 12 MiB per file. Remote images are never fetched. Simple Mermaid flowcharts with `-->` chains and fenced `visual` bar charts such as `{"title":"Tests","bars":[["Passed",42]]}` render inline. Unsupported forms remain Markdown.
  - Turns show the recorded model and local time when available. Right-click a message to copy it. Codex question replies show the question with the answer. Expanded commands include recorded exit codes. Each Tool call is one compact row (icon, verb, target), collapsed by default. A run of consecutive non-edit Tool calls between text Parts folds into a Step group summary ("Read 6 files · searched 3 times · ran 2 commands"). Edits are never folded and show diff stats, expanding into `DiffView`. Thinking collapses to a "Thought for …" row. Child Sessions render as their own row, expandable. A view setting toggles prose-only.
- **Footer**: model and token usage when the Harness records it (`128.4k in · 12.1k out · 98k cached`).
- **Keyboard**: one table (`shortcuts.rs`) drives the key handler, the hints beside menu items, tooltips and the `?` sheet.
  - Mac chords: ⌘K search, ⌘F find in Transcript, ⌘, Settings, ⌘R resume, ⇧⌘C copy resume command, ⇧⌘R show in Finder, ⌘⌫ archive (restore while the archive shows), ⌘D star, ⌘Z undo archive or restore.
  - Single letters, matching the TUI: A archive or restore, U undo, S or * star, L or # labels, R resume, C copy resume command, N rename, P move to directory, T copy to, E export, . all actions, / search, ⇧A archived or live, ? the sheet. ↑/↓ and j/k move in the sidebar.
  - Only search, find and Settings work while typing in a field or with a dialog open; every other key leaves text fields alone, so ⌘⌫ in the rename field edits text.

## Tabs and split views

Press ⌘T to pick a Session for a new tab or use Open in tab from a Session menu. Drag tabs to reorder them. Ctrl-Tab and Ctrl-Shift-Tab cycle, ⌘1 through ⌘9 select by position, and ⇧⌘W closes the current tab. The strip appears when there are two or more tabs. Switching between live history and the archive clears tabs and panes.

Use Open in split view on a second Session to compare it with the current one. The toolbar split button and ⌘\\ choose a neighbouring Session. ⇧⌘\\ stacks the panes. Drag the divider to resize. Each pane scrolls and follows its own transcript. Click a pane or press ⇧⌘J to focus it for Find and Session actions. Toggle the current split direction again to keep only the focused Session.

## Live tail (no flicker)

1. Turns and Parts are keyed by the Harness's own ids (byte offset as fallback), never list position.
2. File changes parse only appended bytes; a full re-parse happens only on shrink/replace and is diffed by key.
3. Watcher events are coalesced per Session and applied at most ~4×/s.
4. State changes (running → done, Step group counts) update in place inside fixed-height rows.
5. Scroll anchoring: when not at the bottom, the viewport stays fixed; when at the bottom, it follows with a spring. Otherwise a "↓ N new" pill appears.
6. Search index updates are debounced (~5 s idle per Session) and off the UI thread.
7. A headless test asserts unchanged node identity and scroll offset across appends.

OpenCode is polled on its `updated` column instead of watched.

## Verification

1. Four-Harness fixture home in the library (feature `fixtures`), used by `--demo` in both TUI and GUI and by tests.
2. Golden screenshots via Rune headless at 1440×900, light and dark, for the key scenes; `RUNE_BLESS=1` updates.
3. Element-tree tests for live tail, capability-hidden actions, keyboard navigation.
4. Manual side-by-side against Rune's `demo/opencode/session-top.png`.
5. Ignored integration tests run Codex mutations against a copied real `~/.codex`.

## Milestones

Each leaves `cargo fmt`, `cargo clippy --all-targets --all-features -- -D warnings` and `cargo test --all` green.

1. Library Transcript model; TUI, `ah` and HTML export migrated; glyph-sniffing removed.
2. Codex read model + mutations; Projects; capability query; resume/settings/HTML export into the library; fixtures.
3. FTS5 search index; incremental live-tail parsing; TUI switched over.
4. GUI shell: crate, Rune pin, theme, sidebar (both modes), Transcript rendering, header, footer, goldens.
5. GUI behaviour: actions and dialogs, resume launchers, ⌘K/⌘F, live tail, Settings.
6. `.app` bundle and macOS CI job.

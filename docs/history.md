# How agent-history got here

Background for anyone picking this up later: what was built, in what order, what the user decided along the way, and what is still open. Formal decisions are in [`adr/`](adr/), behaviour is in [`desktop-spec.md`](desktop-spec.md), and terms are in [`../CONTEXT.md`](../CONTEXT.md). This file is the story that connects them.

## Before December 2026

`agent-history` started as `cc-history-rs`, a ratatui TUI (binary `cch`, later `ah` for the CLI) for browsing Claude Code's `~/.claude/projects`. It grew into a multi-Harness viewer: Codex, Droid (sessions and missions) and OpenCode were added behind a `Harness` enum and one `AgentHistory` aggregator. Mutations (archive, rename, duplicate, repath) worked for Claude Code only. `main` at `7b405e6` ("copy sessions across harness formats") is that state.

## The desktop app (December 2026)

On 9 December the user asked for "a beautiful graphical UI to browse agent sessions … a close clone of Claude Code and Codex", first with GPUI. During the design interview they switched to **Rune** (`github.com/anomalyco/rune`), which ships an OpenCode-desktop theme and headless screenshot tooling (ADR 0002).

**Two implementations exist on purpose.** Another agent built a competing version in a separate checkout, and the user wants to compare the two. This one lives in its own worktree on branch `feat/desktop-session-browser`, branched from `7b405e6`. Never copy from or build on the other one.

### Decisions from the design interview (9 December)

The answers that shaped the code, in the user's terms:

- **Transcript model**: replace flattened messages and glyph-sniffing with typed Turns, Parts and Tool calls in the library, shared by TUI, CLI and app (ADR 0001).
- **Codex gets everything Claude Code has**: "Implement everything for Codex as well, don't require parity for the other harnesses." This led to writing Codex's storage directly, with five safeguards (ADR 0003). The user approved all five.
- **Child Sessions** (sub-agents) are reached only through their parent and move with it.
- **Resume** opens the user's terminal (Ghostty, iTerm, Terminal); copying the resume command is also offered: "so I can start it manually from my terminal".
- **Search**: an FTS5 trigram index that leaves out tool output by default (ADR 0004).
- **Live sessions**: "Live tail, but important to not get constant reloads or flicker because of an active session". That produced the spec's anti-flicker rules. The sidebar re-sorts only when idle, with an animated reorder (option B).
- **Sidebar**: by Project, *and* "be able to just list by date, ungrouped". Token usage goes in a footer.
- **Data**: XDG paths (`~/.config`, `~/.local/share`) rather than `~/Library`.
- **Verification**: a fixture home covering every Harness, golden screenshots, headless behaviour tests, and ignored tests against real data. "all five".
- **Working agreement**: atomic conventional commits on the branch, no pushing without asking, and a spec file to compare against the other implementation.

### After the first launch (9–15 December)

Roughly in order, each driven by something the user hit while using the app:

| Request | Result |
|---|---|
| "antigravity supported needed" | New Harness. The step format was decoded from protobuf descriptors embedded in the `agy` binary ([harness-storage.md](harness-storage.md)). |
| Created vs updated sort in Recent | A sort picker; the choice is remembered. |
| "cool icon needed" | `assets/icon.svg` → `AppIcon.icns` (see `assets/README.md`). |
| Projects/Recent toggle "looks a bit broken" | Redrawn segmented control. Also fixed a search-index lock race between TUI and app. |
| "archive didn't work for codex sessions" | Root cause: Codex holds `thread-writer-locks` while any terminal has the thread open. The app now explains the refusal. |
| Star and archive on hover (interview) | Stars are agent-history's own and work for every Harness. A Starred section sits at the top. Archive happens at once, with Undo. Archived sessions keep their Star. |
| "archive needs to work for antigravity also" (interview) | Uses Antigravity's own `archived` flag in its annotation files; busy conversations are refused; the sub-agent family moves together (ADR 0005). |
| Hover lag on Antigravity rows | The "is it open elsewhere?" check moved off the UI thread. It runs only for the row the pointer settles on. |
| "droid displays sub agents top level" | `callingSessionId` links them to their parent. |
| Can't rename Antigravity sessions | Rename through the same annotation files. |
| Labels, "in a great UX way. Mock it up." | An HTML mockup was published as a claude.ai artifact, then built: label picker, sidebar Labels section with any-of/all-of filtering, `label:` in search, Settings › Labels, plus TUI and CLI support. |
| Claude desktop app history missing; links not clickable | Cowork and Code-tab sessions are read from the app's records; transcript links open files and URLs. |
| Claude terminal vs desktop app as copy targets | "Copy to" offers both. The desktop copy is handed over with `claude://resume?session=<id>`, found by unpacking the app; this avoids a restart, which the user had needed before. |
| Copies into Codex not shown in Codex | Codex's lists need a `threads` row with a preview and `event_msg` turn events; copies now write both. |
| "is the cli feature complete?" | Added `ah resume`, `export`, index-backed `search`, label management and list sorting and grouping. |
| Embeddings for search | Opt-in local semantic search (ADR 0006): offered once on first start and reachable from Settings, the TUI and `ah semantic`. It can be removed again. Local only, Swedish and English. Prompts *and* replies are embedded. |
| Keyboard shortcuts, "archive should definitely have one" | One table drives the keys, menu hints, tooltips and a `?` sheet. Letters match the TUI. Session keys no longer fire while typing in a field. |

The apps are installed in `/Applications/Agent History.app`, and `ah` and `agent-history` in `~/.local/bin`. The branch was pushed on 14 December; no PR has been opened.

### What the user cares about

- **Large histories**: thousands of sessions across all five Harnesses, with agent terminals often left open for days.
- **It must stay calm**: no flicker, no rows jumping under the cursor, nothing slow on the UI thread.
- **It must stay safe with their data**: refuse rather than guess when writing into another tool's storage, and always back up.
- **The TUI and CLI stay first-class**: features land in the library first and reach all three frontends where they make sense. Keys should match across TUI and app.
- **Look**: they like the app's look enough to reuse it for `chat-archive`. Mockups go into artifacts before larger UI work.

## Spin-off: chat-archive

On 10 December the same UI and concepts (Stars, Labels, word and meaning search) were reused for a separate, private repo, `chat-archive`: an archive of web-chat conversations. It is kept separate because web chats aren't coding-agent sessions (its ADR 0001). It has its own `AGENTS.md` and `docs/history.md`.

## Open items

Things offered or noticed but not done, roughly by value:

- **Archiving open Codex sessions**: optionally offer "Quit that Codex session and archive", with confirmation, since it stops a running Codex.
- **Droid archive**: Droid's own `archivedAt` in `<id>.settings.json` could back archive and restore, the way Antigravity's flag does.
- **CLI gaps**: `ah show --follow` (live view), listing or entering Child Sessions from `ah show`, and settings and index commands.
- **TUI**: no label filter (the app and CLI have one).
- **Old Codex copies**: the 3 made before the event-record fix keep the old format. Re-copying fixes them; in-place repair was offered.
- **Packaging**: the macOS CI job has never run on GitHub; goldens may differ on its runners. The app is ad-hoc signed, not notarised.
- **Antigravity**: model names are internal codes (no model in the footer); 17 old encrypted IDE conversations are skipped.
- **Performance**: a cold listing of a large history takes 3–9 s, mostly in the Droid reader.
- **The comparison** with the other implementation hasn't happened yet, and no PR is open for this branch.

# AGENTS.md

Guidance for AI agents (and people) working on `agent-history`: one place to find, read and act on the local session history of several coding-agent tools.

Read these first:

| File | What it holds |
|---|---|
| [`CONTEXT.md`](CONTEXT.md) | The glossary. Use its terms (Harness, Session, Child Session, Star, Label…) in code, docs and commits. |
| [`docs/history.md`](docs/history.md) | How the project got here, what the user decided and why, and what is still open. |
| [`docs/harness-storage.md`](docs/harness-storage.md) | Where and how each Harness stores its history, including the reverse-engineered parts. |
| [`docs/desktop-spec.md`](docs/desktop-spec.md) | The desktop app's behaviour, decided in design interviews with the user. |
| [`docs/adr/`](docs/adr/) | Decisions that are hard to reverse, with the alternatives that were rejected. |
| [`skills/agent-history/SKILL.md`](skills/agent-history/SKILL.md) | How an agent should use the `ah` CLI on the user's behalf. |

## What it is

Three frontends over one library, all reading the same Harness storage and agent-history's own data:

| Frontend | Binary | Crate / path |
|---|---|---|
| Terminal UI | `agent-history` | root package, `src/` (ratatui) |
| CLI | `ah` | `crates/agent-history-cli` |
| Desktop app (macOS) | `agent-history-desktop`, bundled as `Agent History.app` | `crates/agent-history-gui` (Rune) |

Harnesses read: **Claude Code** (plus the Claude desktop app's Code-tab and Cowork sessions), **Codex**, **Factory Droid**, **OpenCode** and **Google Antigravity**. What each supports (resume, rename, archive, duplicate, repath, transfer, export) comes from one capability query, `AgentHistory::supports(meta, SessionOperation)`, and every frontend hides what a Session doesn't support.

## Layout

```
crates/agent-history-lib/src/
  transcript.rs            Turns of typed Parts; Tool calls with kinds and results (ADR 0001)
  unified.rs               AgentHistory: every reader behind one API, HistoryRoots
  operations.rs            SessionOperation, the capability query, shared mutations
  reader.rs claude_parse.rs injected.rs   Claude Code (Droid shares the JSONL schema)
  claude_desktop.rs        The Claude desktop app's session records and claude:// link
  codex.rs codex_parse.rs codex_store.rs codex_write.rs   Codex (ADR 0003)
  factory.rs               Droid sessions, sub-agents and missions
  opencode.rs              OpenCode SQLite
  antigravity*.rs          Antigravity reader, protobuf decoding, annotations, writes (ADR 0005)
  writer.rs paths.rs       Claude Code mutations and archive paths
  replace.rs               Replacing a history file whole, with its permissions kept
  transfer.rs              Copying a Session into another Harness's format
  search.rs                FTS5 trigram index (ADR 0004)
  semantic/                Opt-in local embeddings (ADR 0006)
  stars.rs labels.rs json_store.rs   Stars and Labels, shared by every frontend
  settings.rs resume.rs terminal.rs export.rs project.rs tail.rs head_cache.rs
  fixtures.rs fixtures/    A fake $HOME with every Harness, for --demo and tests
crates/agent-history-cli/src/commands/   one file per `ah` command
crates/agent-history-gui/src/
  main.rs       AppSpec, key handling, live-tail and scroll tests
  state.rs      App state, Dialog, toasts, selection
  workers.rs    Background threads and the Message channel back to the UI
  catalog.rs    Sidebar ordering and grouping (Projects / Recent / Starred)
  blocks.rs     Transcript → rendered blocks with Step groups
  actions.rs    The Session actions menu and what each item does
  shortcuts.rs  The one keyboard-shortcut table (keys, menu hints, tooltips, ? sheet)
  labeling.rs semantic.rs links.rs scenes.rs view/
src/            the TUI: app.rs, list_keys.rs, view_keys.rs, session_actions.rs, …
skills/agent-history/   the agent skill, symlinked into ~/.claude/skills and ~/.agents/skills
```

## Commands

```bash
cargo build                                    # everything, debug
cargo run -- --demo                            # TUI on fixture data
cargo run -p agent-history-gui -- --demo       # desktop app on fixture data
cargo run -p agent-history-cli -- list         # ah

cargo test --all                               # full suite, including all golden screenshots on macOS
cargo test -p agent-history-gui shortcut       # by name
cargo test -- --ignored                        # tests against real data on this machine
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --all
```

Before every commit, all three must be clean: `cargo fmt --all`, clippy with `-D warnings`, and `cargo test --all`. The only accepted warning is cargo's note about the unused `edition` in `[workspace.package]`.

### Golden screenshots (desktop app)

`crates/agent-history-gui/tests/goldens.rs` renders every scene in `scenes.rs`, light and dark, at 1280×820, and compares them with `tests/golden/*.png`. It runs on macOS only, because fonts render differently elsewhere.

```bash
cargo test -p agent-history-gui --test goldens -- scenes_match_their_goldens::settings --exact
RUNE_BLESS=1 cargo test -p agent-history-gui --test goldens   # write new goldens
target/debug/agent-history-desktop --snap /tmp/x.png --scene settings --settle \
  --size 1280x820 --scale 1 --theme dark --demo                # one scene
```

- Use a **debug** build for `--snap`: release builds of Rune ignore the snapshot flags and open a real window.
- Adding a scene means adding it to both `scenes.rs` and the `scene!` list in `goldens.rs`.
- After re-blessing, look at the changed PNGs. A re-bless is a visual review, not a formality.

### Building and installing the apps

```bash
crates/agent-history-gui/bundle.sh             # → target/release/bundle/Agent History.app (ad-hoc signed)
ditto "target/release/bundle/Agent History.app" "/Applications/Agent History.app"
install -m 755 target/release/ah target/release/agent-history ~/.local/bin/
```

Quit the running app first (`pkill -f "Agent History.app/Contents/MacOS"`). The bundled binary won't match `target/release/agent-history-desktop` byte for byte, because signing changes it. That's expected.

## Rules that matter here

- **Never write to real Harness data from tests or experiments.** Tests use `--demo` and the fixture home, which lives in a temp dir. When inspecting a real install, open SQLite with `?mode=ro` and only read. Writes to `~/.codex`, `~/.gemini` and `~/.claude` happen only through the guarded operations, and only at the user's request.
- **Writes into another tool's private storage need safeguards** (ADR 0003, ADR 0005):
  - check the schema or syntax, and refuse on anything unknown;
  - refuse while the tool has the Session open;
  - back up first;
  - replace files atomically;
  - re-read afterwards wherever the tool may overwrite the change.
- **Demo mode must never reach outside its temp home**: no `claude://` links, no terminals, no real settings.
- **One source of truth per concept**:
  - shortcuts live only in `shortcuts.rs`;
  - capabilities only in the library's capability query;
  - Stars and Labels only in agent-history's data dir, never written into a Harness.
- **The UI thread never does I/O that can take long.** Listing, blocker checks (is the Session open elsewhere?), search, embedding and actions run in `workers.rs` threads and report back as `Message`s.
- **Live tail must not flicker** (see the spec's "Live tail" rules): keep Part keys stable, and append rather than rebuild.
- **agent-history's own files:**
  - Data lives in `~/.local/share/agent-history/`: `catalog-v1.json` (disposable desktop cache), `search.sqlite`, `semantic.sqlite`, `models/`, `stars.json`, `labels.json` and `backups/`.
  - Settings live in `~/.config/agent-history/config.json`, with the desktop app's view state under `"desktop"`.
  - Write both by re-reading, merging and replacing atomically: the TUI, `ah` and the app may run at once.

## Code style

- Rust 2021. Binaries use `anyhow`; `agent-history-lib` uses its own `HistoryError`.
- Prefer self-documenting names over comments. Doc comments say what something is for or why it exists, not what the code does.
- Module order: `mod` lines, external `use`s, `std`, then local imports; constants, types, impls, helpers; `#[cfg(test)] mod tests` last.
- Tests sit in each file's `tests` module. GUI tests drive a headless `rune::Runtime`; see `actions.rs` and `main.rs`. Name tests after the behaviour they check.
- Conventional commits: subject of 50 characters or fewer, in the imperative, e.g. `feat(gui): …`, `fix(codex): …`, `docs(adr): …`. One logical change per commit.

## Git

- `main` tracks `github.com/jimmystridh/agent-history` (public). Desktop work happens on `feat/desktop-session-browser`, branched from `7b405e6`.
- Commit only when the user asks. Never push or open PRs unless asked. The repository is public, so before pushing, check diffs for personal paths, emails and employer names.

---
name: agent-history
description: Find, read, resume, tag and manage the user's coding-agent sessions (Claude Code, Codex, Factory Droid, OpenCode, Antigravity) with the `ah` CLI. Use when the user asks about past agent sessions ("the session where we fixed…", "what did Codex do in project X", "resume that conversation"), wants sessions starred, labelled, renamed, archived, exported to HTML or copied to another harness, or wants their coding sessions searched or reviewed. Not for Claude.ai or ChatGPT web chats: those are the chat-archive skill.
---

# Agent history (`ah`)

`ah` reads every local coding-agent session from all five harnesses in one
place. The Agent History desktop app and the `agent-history` TUI share its
stars, labels and search index.

## Ground rules

- **Sessions are private and contain secrets.** Tool output often holds
  tokens, `.env` contents and internal URLs. Keep what you read on this
  machine; don't paste it into external services unless the user asks.
- **Use `-f json` when you will process output**; the default Markdown is for
  showing the user. `-H <harness>` (claude, codex, droid, opencode,
  antigravity) narrows any command.
- Commands name sessions by **full session id**, as printed by `ah list` and
  `ah search`; prefixes are not accepted. To find the full id from a piece
  of one (from a log, a branch name, a terminal title), `ah search <piece>`.
- **Changes are real.** `rename`, `archive`, `duplicate`, `repath` and
  `transfer` change the harness's own storage. Confirm with the user first,
  and never act on a session that is running (the commands refuse sessions
  open in Codex; don't work around that).

## Finding and reading

```bash
ah list                                  # most recently active first; --sort created
ah list -H codex --project .             # sessions in the current project
ah list -g                               # grouped by project
ah list --starred --label bug --any      # filters; --archived includes archived ones
ah search "flaky test retry"             # words, plus meaning when semantic search is on
ah search -m "speed up the build"        # by meaning only
ah search -o "ECONNREFUSED"              # also tool output (slower)
ah search 0a7d2f6b                       # a session id, or any piece of one
ah similar <id>                          # sessions about the same thing
ah show <id>                             # the transcript as Markdown
ah -f json show <id>                     # structured, for processing
```

Transcripts can be very long. Search first, then show only the sessions you
need; for a long one, read the JSON and pick the messages that matter.

## Acting on a session

```bash
ah resume <id> --print                   # the command to continue it, to show the user
ah resume <id> --terminal                # open it in a new terminal window
ah export <id> --out <dir> --open        # standalone HTML page
ah star <id>        / ah unstar <id>
ah label <id> bug ci / ah unlabel <id> ci
ah labels                                # list; also rename, recolour, delete
ah rename <id> "Better title"            # Claude Code, Codex, Antigravity
ah archive <id>     / ah unarchive <id>  # Claude Code, Codex, Antigravity
ah transfer <id> --to codex              # copy into another harness (claude, claude-desktop, codex, droid)
```

Prefer `ah resume <id> --print` and let the user run it, unless they asked
you to open it.

## Reviewing many sessions

For "what have I worked on" or "find patterns in my sessions": start with
`ah -f json list` (titles, projects, dates) and group by project and month;
use `ah search -m` for topics; read transcripts only for the sessions the
question needs, one subagent per batch of sessions, each returning short
notes that cite session ids. Report the session ids so the user can open
them with `ah show` or resume them.

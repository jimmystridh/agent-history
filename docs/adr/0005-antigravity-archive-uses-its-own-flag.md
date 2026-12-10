# Antigravity archiving sets Antigravity's own flag

Archiving an Antigravity conversation writes `archived` and `archival_status_timestamp` into Antigravity's own `<app>/annotations/<id>.pbtxt` (a `ConversationAnnotations` message in protobuf text format, schema taken from the `agy` binary), for the conversation and every sub-agent conversation below it, so Antigravity and agent-history agree on what is archived. `agy` has no archive command to call instead.

## Considered options

- **An agent-history-only archive list** (like Stars) — rejected: Antigravity would keep showing archived conversations as active, and an archive done in Antigravity would not show here.
- **Moving the conversation file aside** (as Claude Code archiving does) — rejected: Antigravity would lose the conversation.

## Consequences

- We write a private format. The editor understands the text format's full syntax but refuses anything else (extensions, `Any` expansions, malformed text) rather than guess, changes only the fields it sets (the two archive fields, or `title` when renaming) and keeps every other byte, backs the original up to `backups/antigravity/<id>/`, and writes atomically.
- Antigravity keeps annotations in memory and may write its copy back. A family with a member still running (`not_fully_idle` in the summaries database, or its file written in the last 30 s) is refused, and the files are re-read after writing: if Antigravity wrote over the change, the rest of the family is put back and the user is told to quit Antigravity and retry.
- Renaming uses the same file and the same guards: it rewrites `title` for that one conversation (its sub-agent conversations keep their own titles), and a blank name removes the title.

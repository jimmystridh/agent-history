# Structured transcript model in the library

The library used to flatten each Harness's records into `{ role, content: String }` messages, pre-rendering tool calls as glyph-prefixed markdown (`▶ Edit: …`, `◀ Tool Result`) that the TUI and HTML export then re-parsed. To support a graphical UI that groups and summarises tool activity, every reader now emits a structured Transcript of Turns made of typed Parts, with each Tool call paired with its own result (via `tool_use_id` / `call_id`). All frontends (TUI, `ah`, HTML export, GUI) render Parts themselves.

## Considered Options

- **Parallel structured API alongside `Message`** — rejected: two parsers per Harness that would drift.
- **GUI re-parses the flattened strings** — rejected: lossy (exact edit inputs are gone once rendered to diff text) and it would cement the existing glyph-sniffing.

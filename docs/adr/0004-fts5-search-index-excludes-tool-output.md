# Global search uses a SQLite FTS5 index that excludes tool output

Local history is ~15 GB across ~4,800 files, too large to rescan per query. Global search therefore queries a persistent SQLite FTS5 index (trigram tokenizer, so substring matches keep working) stored in agent-history's own data directory and updated incrementally from the file watcher. The index covers text, thinking, and Tool call inputs, but deliberately not Tool call outputs: outputs are most of the volume (file dumps, test logs) and would bury real hits. Searching outputs is an explicit opt-in that falls back to scanning only the Sessions that match the other filters.

## Considered Options

- **Brute-force scan (status quo in the TUI)** — rejected: tens of seconds per query at this size.
- **Tantivy** — rejected: a large new dependency and index format, when FTS5 ships inside the already-bundled `rusqlite`.

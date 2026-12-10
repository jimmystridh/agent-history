# Semantic search runs a small local model, off until the user installs it

Keyword search (ADR 0004) misses Sessions that are about what you're looking for but don't use your words, and it can't cross languages ("hur stjärnmärker jag en session" vs. a Session about starring). Semantic search embeds every Session's prompts and replies with `multilingual-e5-small` (int8 ONNX, pinned to one Hugging Face revision, every file checked by SHA-256) and runs it on the user's machine through ONNX Runtime. Nothing leaves the machine; the only network use is the one-time ~135 MB model download, which is why semantic search is off until the user turns it on. "On" means "the model is installed": every frontend (desktop, TUI, `ah semantic`) reads the same files, so they agree without a setting, and removing it deletes the model and the index.

Vectors live in their own `semantic.sqlite` beside the keyword index, as int8 with one f32 scale per vector (~400 bytes each), and are searched by brute force in memory; a Session is represented by its best Passage. Results from both indexes are merged by reciprocal rank fusion (k = 60), so a Session with the query's words and its meaning ranks above one with either. A quoted query means exact words only.

## Considered Options

- **A cloud embedding API** — rejected: it sends Session content off the machine, which the project promises not to do.
- **fastembed** — rejected after measuring: memory grew to 7–11 GB on long Passages and it used under two cores; a direct ONNX Runtime session with the arena allocator off stays under 1 GB at ~33 Passages/s on an M4 Pro (the desktop app as a whole sits at 2.5–3 GB while it builds the index, parsing several large Transcripts at once).
- **sqlite-vec / an ANN index** — rejected for now: ~85,000 Passages fit in ~35 MB and a brute-force scan takes milliseconds; a native SQLite extension would add a build and distribution problem on every platform.
- **English-only e5** — rejected: the user searches in Swedish as well.
- **fp32 model** — rejected: one third slower to build the index, with no difference in which Sessions came first on real queries.
- **Embedding thinking and tool calls** — rejected: they dwarf the conversation and drown what the Session was about.

## Consequences

- ONNX Runtime ships prebuilt only for macOS on Apple silicon and glibc Linux on x86-64 and arm64, so only those builds enable the `semantic` feature; elsewhere semantic search reports itself as unavailable and keyword search is unchanged.
- The first index build takes roughly 45–60 minutes of background CPU on a large history (~4,900 Sessions); it is incremental afterwards, keeps finished work when cancelled, and only one frontend embeds at a time (a lock file next to the index).
- Changing the model changes `MODEL_ID`, which clears every vector and rebuilds.

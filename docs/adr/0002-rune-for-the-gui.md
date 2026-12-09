# Rune for the graphical UI

The graphical session browser is built on Rune (github.com/anomalyco/rune) with `rune-kit`, not GPUI + `gpui-component`. Rune's kit already ships the pieces this app is made of (virtualized `Sidebar` rows, streaming Markdown with syntax highlighting, a virtualized `DiffView`, `Combobox`/`PopupList` for search) and every Rune app can run headless to PNG and element-tree dumps, so the UI can be checked in tests and by agents without a display.

## Consequences

- Rune is pre-release and consumed as a pinned git rev of its `dev` branch, not from crates.io. Its `[patch.crates-io]` block (winit, wgpu-hal, naga, parley_engine, accesskit_*) must live in this workspace's root `Cargo.toml` at the same rev, and every bump must update all of them together.
- Rune pins its own Rust toolchain; the GUI crate must build on whatever toolchain that rev requires.

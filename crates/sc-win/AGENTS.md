# sc-win

Builds both desktop binaries (`smart-coder`, `smart-coder-crafter`) from one shared `app/`; see the repo's `run-windows-client` skill for how to launch/screenshot it. This file covers internals for editing `app/`.

- `src/app/` is a directory module, not one file: `mod.rs` declares submodules and re-exports shared items as `pub(crate)` (`styles::*`, `types::*`, `view_layout::{Drag, DragSubject}`, etc). `logic_*.rs` / `update.rs` / `view_*.rs` are each their own `impl App` block written with `use super::*`.
- Files under `view_*.rs` that use the `column!`/`row!` macros need an explicit `use iced::widget::{column, row};` — without it, the glob re-export from `mod.rs` can shadow the macro with the (unrelated) function of the same name and fail to compile.
- `Message::Tick` fires every 50ms (`logic_a.rs`) and drives `pump_plugins()` (`view_plugin.rs`), which drains plugin stdout/pushes panel updates. A screenshot or state check taken without letting at least one Tick elapse after a plugin action can show stale UI — this is not a race in your test, it's inherent to the pump model.
- `sc-win`'s own dependency tree is intentionally small (~6 crates, none model-reaching) — see the repo root AGENTS.md's "Crafter's Guarantee". Don't add a dependency here without checking `cargo tree -p sc-win`.

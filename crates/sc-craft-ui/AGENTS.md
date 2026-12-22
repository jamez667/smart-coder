# sc-craft-ui

Shared editor-only logic/views used by both desktop binaries (see repo root AGENTS.md's "Crafter's Guarantee" — this crate must never gain a model-reaching dependency).

- Diagnostics are keyed by source (`DiagnosticSource` → `Vec<Diagnostic>` in `diagnostics.rs`), because more than one producer can report on the same file (compiler, linter, a plugin). Don't assume one diagnostic list per file; use `flattened()` to get a flat view across sources when you need one.
- `Plugin`'s `Drop` impl (`plugin/host.rs`) kills the child's whole process tree (`proc::kill_tree`, Windows: `taskkill /T /F`; else: process-group signal) before killing the child itself — a dropped plugin must not outlive the editor, or a crash/early-return orphans a process holding a workspace lock or port. If you spawn a child process anywhere in the plugin host, route its teardown through the same pattern rather than relying on the OS to clean it up.
- All process spawns in this crate go through `proc::git()`/`proc::command()` (sets `CREATE_NO_WINDOW` on Windows). Calling `std::process::Command::new` directly from here will flash a console window per spawn — route through `proc` instead. (`sc-plugin-agent` keeps its own copy of this helper rather than depending on this crate.)

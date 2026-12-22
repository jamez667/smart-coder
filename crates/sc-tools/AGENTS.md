# sc-tools

Built-in agent tools and their registries (`src/builtin/`).

- `read_only_registry()` (`builtin/registry.rs`) is NOT simply "every tool with `SideEffect::ReadOnly`" — it filters `default_registry()` by that predicate, then excludes a fixed list (`update_plan`, `ask_user`, `cargo_info`, `profile_hotspots`) for reasons other than safety (e.g. `cargo_info`/`profile_hotspots` are read-only but excluded on relevance grounds). If you add a new read-only tool, decide explicitly whether it belongs in this registry rather than assuming the filter alone is sufficient.
- Filesystem tools resolve relative paths through `safe_join()` (`builtin/util.rs`), which rejects escapes above the workspace root — any new tool that takes a path argument should route it through this helper rather than joining paths directly.
- Also see the repo root AGENTS.md's note on `task_registry()`/`swebench_registry()` (in `sc-eval`) being the smaller "measured" registry used for scored runs, as distinct from this crate's `default_registry()`/`minimal_worker_registry()`.

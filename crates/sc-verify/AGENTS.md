# sc-verify

Runs agent-authored shell commands (build/test/verify gates) against the workspace.

- Every command runs through `host_shell()` (`src/run.rs`), which prefers a POSIX shell even on Windows (`sh` on PATH, else Git for Windows' launcher) and only falls back to `cmd /C` if neither is found. `shell_is_posix()` exposes which one was chosen. This repo requires a POSIX `sh` to be reachable on Windows — the agent harness (`sc-core`) and `sc-eval`'s test/verify runs depend on this too, not just this crate's own tests.
- If you add anything that needs to kill a spawned command's whole process tree, use the same `kill_tree` pattern already used here and in `sc-craft-ui`/`sc-eval` (OS-level process-group kill, not a spawned `kill` binary) — see the repo root AGENTS.md Gotchas.

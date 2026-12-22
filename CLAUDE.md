# smart-coder

Read [README.md](README.md) for what smart-coder is and [docs/specs](docs/specs) for how it works.

## Working here

- **Commit only when the user asks.** Don't commit on your own initiative, and don't offer a commit after each step: keep iterating on speed and quality and report the state as uncommitted. When the user asks for a checkpoint commit of a known-good state (before a risky experiment), first revert anything a smart-coder agent run broke, build and test, and note pre-existing failures in the message.
- **What it's for (the user's goals, 2026-12-13):** "the best harness ever": smarter, faster, takes guidance, no waste, built for one small fast MoE on a dedicated card serving one codebase. Measure every change (prefilled tokens, calls, wall time, cache hits) on the release build.
- **Keep the Matrix-style output.** Every token goes on screen the moment it arrives, never batched, with visible activity during waits. `chat` streams each tool result through an 8-line scrolling reel that is erased when the answer starts; keep that rather than one-line `· read_file` records. The user judges the harness by how it feels as much as by benchmarks.
- **Never signal a process group with `kill -SIG -<pid>`.** procps-ng 4.0.4 (Ubuntu 24.04) parses `kill -9 -<pid>` as `kill(-1, SIGKILL)`, which kills every process the user owns, their login session included (verified with strace; it killed sessions twice on 2026-12-19). To stop a tree, call the syscall with a negated pid greater than 1, as `sc-craft-ui/src/proc.rs` `kill_tree` does, or use `kill -s TERM -- -<pid>`.
- **Run smart-coder's tests and agents on the LLM box only inside a jail.** A run that escaped its worktree once applied another task's fix. Use the PID and mount namespace jail kept with the eval harness in memosy.ai-brain (`bench/`).
- **Give the agent a scoped verify command in this workspace.** Inside this 30-crate workspace, smart-coder auto-detects `cargo test` as its verify command. Each run takes minutes and fails for unrelated reasons, and the model then wanders into unrelated edits. Pass `--verify "cargo check -p <crate>"` instead.

# smart-coder

A local-first coding agent harness: a desktop IDE (`smart-coder` / `smart-coder-crafter`, built on `iced`) whose agent, Claude, and compliance features load as subprocess+JSON-RPC plugins, plus a small public web surface (`sc-server`) for filing tasks from a phone. Model inference is served by the sibling `../smart-coder-ops` repo — nothing in this repo starts a model.

## Working here

- **Commit only when the user asks.** Don't commit on your own initiative, and don't offer a commit after each step: keep iterating on speed and quality and report the state as uncommitted. When the user asks for a checkpoint commit of a known-good state (before a risky experiment), first revert anything a smart-coder agent run broke, build and test, and note pre-existing failures in the message.
- **What it's for (the user's goals, 2026-12-13):** "the best harness ever": smarter, faster, takes guidance, no waste, built for one small fast MoE on a dedicated card serving one codebase. Measure every change (prefilled tokens, calls, wall time, cache hits) on the release build.
- **Keep the Matrix-style output.** Every token goes on screen the moment it arrives, never batched, with visible activity during waits. `chat` streams each tool result through an 8-line scrolling reel that is erased when the answer starts; keep that rather than one-line `· read_file` records. The user judges the harness by how it feels as much as by benchmarks.
- **Never signal a process group with `kill -SIG -<pid>`.** procps-ng 4.0.4 (Ubuntu 24.04) parses `kill -9 -<pid>` as `kill(-1, SIGKILL)`, which kills every process the user owns, their login session included (verified with strace; it killed sessions twice on 2026-12-19). To stop a tree, call the syscall with a negated pid greater than 1, as `sc-craft-ui/src/proc.rs` `kill_tree` does, or use `kill -s TERM -- -<pid>`.
- **Run smart-coder's tests and agents on the LLM box only inside a jail.** A run that escaped its worktree once applied another task's fix. Use the PID and mount namespace jail kept with the eval harness in memosy.ai-brain (`bench/`).
- **Give the agent a scoped verify command in this workspace.** Inside this 30-crate workspace, smart-coder auto-detects `cargo test` as its verify command. Each run takes minutes and fails for unrelated reasons, and the model then wanders into unrelated edits. Pass `--verify "cargo check -p <crate>"` instead.

## Commands

- Build/check everything: `./scripts/check.sh` (bash) or `./scripts/check.ps1` (PowerShell, Windows-native). Run one of these before every PR — CI runs the same gates.
  - Gates, in order: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo check --workspace`, `cargo test --workspace` (check.sh excludes `sc-eval`, `sc-trace`, `sc-comply-author`, `sc-cli` — CI covers those one-crate-at-a-time instead), then a `cargo tree -p sc-craft-ui` / `cargo tree -p sc-win` check that no model-reaching crate leaked into the crafter binary (see Architecture below). `check.ps1` additionally runs `cargo run -p sc-cli -- trace --check` (spec-anchor traceability).
  - `check.ps1` needs POSIX `sh` on PATH; it auto-prepends `C:\Program Files\Git\usr\bin` if missing.
- Single crate: `cargo test -p <crate>` (this is how CI runs tests — one job per workspace crate, not one `cargo test --workspace`).
- Desktop app: `cargo run -p sc-win --bin smart-coder` (full app) or `--bin smart-coder-crafter` (editor-only, no agent/model code linked). After changing a plugin crate, rebuild it and restart the app — plugins are discovered and spawned at startup, not hot-reloaded.
- Release: push a `v*` tag; GitHub Actions builds 5 binaries (Linux .tar.gz / Windows .zip) and publishes a GH Release, keeping only the 3 newest. `sc-server`'s Docker image publishes to `ghcr.io/jamez667/sc-server` on the same tag (or on push to `main` when `crates/sc-server/**`, `web/**`, `crates/sc-proto/**`, `Dockerfile`, etc. changed).

## Conventions

- TDD-first (spec 11): write the failing test before the fix.
- Keep changes focused and matching surrounding code style; discuss large changes via an issue first.
- `cargo fmt` can mangle adjacent string-literal continuations (it may join/misindent them in a way that still compiles but reads wrong) — review fmt's diff on multi-line string literals, don't blind-trust it.
- Debugging an agent run that looks stuck or capability-limited: dump the actual last prompt/tool-result content for that turn before concluding it's a model limitation — harness bugs (e.g. a stall directive that both recommends and forbids the same tool) can look identical to a capability wall. Likewise, if a model re-reads the same files repeatedly, check whether `prompt_tokens` is shrinking across turns (harness context eviction) before calling it "thrashing".
- Before committing, check your diff against the relevant spec(s) for drift (a violated principle, stale prose, a gap) — `cargo run -p sc-cli -- trace --check` only catches broken anchor links, not prose drift. (See Specs below for format and what belongs in `docs/specs/`.)

## Architecture

- **The Crafter's Guarantee** (spec 21): `smart-coder-crafter` (and the shared `sc-craft-ui` / `sc-win` editor code it's built from) must never link a model-reaching crate (`sc-core`, `sc-model`, `sc-swarm`, `sc-workflow`, `sc-iterate`, `sc-verify`, `sc-web`, `sc-proto`, `sc-comply`, `sc-tools`). Enforced by `cargo tree` checks in both check scripts — don't add a dependency to `sc-craft-ui`/`sc-win` without checking which binary it ends up in.
- Agent/Claude/compliance functionality is NOT compiled into the base IDE; it loads as subprocess+JSON-RPC plugins (`sc-plugin-agent`, `sc-plugin-claude`, `sc-plugin-comply`, protocol in `sc-plugin-proto`). `sc-craft-ui` holds editor-only logic/views shared by both binaries; `sc-win/src/app/` holds the full-app wiring (plugin process management, `Message`/`App`).
- `sc_tools::six_tool_registry()` is a deliberately small "measured" registry (six tools), distinct from `sc_tools::default_registry()` (~16 tools). It's used wherever a run needs to be reproducible/comparable: `sc-eval`'s task solver, the TDD-iterate loop (`sc-plugin-agent::session::agent::run_iterate`), as opposed to the open-ended chat path (`run_agent`) which uses the full `default_registry()`. A large tool menu measurably increases deliberation/wrong-tool-choice in evals; don't widen the measured registry without re-running the eval suite, and don't let the eval and iterate call sites drift apart silently (they intentionally call the same shared function rather than keeping independent copies).
- The public web surface (`sc-server`) only ever intakes/drafts task specs and lets a phone approve a gate (spec 18, 20) — it never gains an execution path or reaches a model. The daemon on the dev machine (`sc-daemon`) dials OUT to it (long-poll over HTTPS) and does all real work locally. Don't add anything to `sc-server` that lets it execute code, read repo contents beyond what's posted to it, or call a model directly.
- The agent harness self-reports structured `HarnessFault`/`FaultKind` events (`sc-core`). A fault detector that's never been observed firing in a test is not a trustworthy detector — when you add one, write a test that forces it and asserts the event.

## Gotchas

- **Windows file lock**: a running `smart-coder`/`smart-coder-crafter` holds its own binary open. If a build fails with a "cannot access the file... being used by another process" link error, close the running app first.
- Killing a child process tree: use `libc::kill` on the process group, not a spawned `/usr/bin/kill` — the latter doesn't reliably propagate through git-bash/MSYS process wrapping on Windows. This pattern is shared by `sc-verify`, `sc-eval`, and `sc-craft-ui`'s plugin host.
- Two independent command timeouts exist and are easy to confuse: `sc-eval`'s own run timeout (`SC_EVAL_VERIFY_TIMEOUT_SECS`, default 300s) and `sc_verify::run_command`'s shell-level timeout (`SC_COMMAND_TIMEOUT_SECS`, default 240s). Raising one doesn't change the other; CI sets both explicitly.
- CI (`.github/workflows/ci.yml`) runs on `ubuntu-latest` — tests exercising Windows-only paths (MSYS/git-bash quirks, Windows file-lock behavior) only get real coverage when you also run `scripts/check.ps1` locally.
- Docker on Windows + git-bash: Compose/Docker CLI invocations that pass POSIX-looking paths need `MSYS_NO_PATHCONV=1`, or git-bash will mangle them into Windows paths before Docker sees them.
- `scripts/install-plugins.ps1` only copies/discovers plugin binaries — it does not build or launch the GUI. Run a build first, then launch the app separately.
- Local model inference is served by the sibling `../smart-coder-ops` Docker Compose stack (see its README for current profiles/ports) — this repo has no knowledge of it. `%APPDATA%\smart-coder\config.json`'s default backend URL is just a fallback and may not point at anything currently running.

## Workflow

- Commits go straight to `main` (no long-lived feature branches); CI gates every push.
- No enforced commit message format beyond being descriptive; match the style of recent `git log` entries.
- Secrets (`.env` with `GEMINI_API_KEY`, Tailscale `*.ts.net.crt`/`.key`) are gitignored — never `git add -f` them. If one is ever committed, report it privately rather than filing a public issue (see `CONTRIBUTING.md`'s Secrets section).

## Specs

- `docs/specs/` describes how the system is meant to work, and why — principle-first prose, not acceptance criteria. It is not a ticket list: a reader who has never seen the code should be able to predict the code from the spec.
- One file per subsystem, `NN-slug.md` (next free `NN`). Shape: `# NN — Title`, the status lines, `## Principle` (the one commitment the spec protects), then structure, then consequences. Name the paths/modules it governs.
- Every spec starts, under its title, with:
  ```
  Status: Planned | Partial | Done — what's built; what isn't yet
  Updated: YYYY-MM-DD
  ```
  For `Partial`, name the sections or items not built yet (e.g. `Partial — §1–3 built; §4 sync and §5 export not started`).
- Change the spec in the same commit as the code it governs, and update `Status` and `Updated`. A new subsystem needs a spec. When code and spec disagree, fix one of them; don't leave them apart.
- A spec over 40,000 characters splits into `docs/specs/<name>/NN-<slug>.md`, one file per `##` section, with `<name>.md` kept as an index linking each section. Move the text; don't rewrite it.

## File size

- Source files over 500 lines: consider splitting. Over 1000 lines: split before adding more. Lockfiles, generated and vendored code are exempt.

## Duplication

- Before writing a new function or type, search this repo (and sibling crates/packages) for one that already does the job; reuse or extend it.
- Before committing 40+ added lines, take a distinctive 3-word phrase from each new function/type, search the workspace for it, and merge any duplicate you find instead of shipping both.

## Keeping this file current

- When you're corrected about how this repo works, or hit a non-obvious gotcha, add a terse bullet here (or to the nearest nested AGENTS.md) in the same change.

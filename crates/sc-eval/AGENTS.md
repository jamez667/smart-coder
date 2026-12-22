# sc-eval

Runs the agent harness against fixed suites under `evals/*/suite.toml` (`evals/suite.toml`, `evals/gateway/suite.toml`, `evals/ladder/suite.toml`, `evals/retrieval/suite.toml`) and scores the result. See repo root AGENTS.md for the `six_tool_registry()` note and the two-timeouts gotcha (`SC_EVAL_VERIFY_TIMEOUT_SECS` here, `SC_COMMAND_TIMEOUT_SECS` in `sc-verify`).

## Reading eval results

- `evals/ladder` is a capability ladder of local-model backends; at last check it was saturated for the strongest local model on this rig (some rungs always solved, some never, regardless of harness tuning) — it currently measures cost/steps at a fixed ceiling better than it ranks harness variants by solve rate. Don't trust a ladder solve-rate delta between two harness variants without checking whether the rungs involved are actually non-saturated for the model under test.
- Always read medians across repeated runs, never totals or sums — a single outlier run (e.g. one retry storm) can double a total while every median stays flat, making a harness change look like it mattered when it didn't.
- A `HarnessFault`/`FaultKind` detector (`sc-core`) that's never fired in a test run isn't trustworthy — if you add one, force it in a test.

## Debugging a run that looks stuck or capability-limited

- Dump the actual last prompt/tool-result content for the turn in question before concluding it's a model limitation. Two apparent "capability walls" turned out to be harness bugs (e.g. a stall directive recommending and forbidding the same tool in the same prompt) that looked identical to the model simply failing.
- If a model appears to re-read the same files repeatedly ("thrashing"), check whether `prompt_tokens` is shrinking turn over turn before blaming the model — harness context eviction can cause this directly.
- Launch any detached verification process (e.g. `evals/ladder`'s A/B runner) with POSIX `sh` reachable on PATH; a bare PowerShell `Start-Process` can silently drop it, making every run fail as if the harness were broken.

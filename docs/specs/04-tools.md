# 04 — Tools
Status: Partial — Read/edit/exec/meta tools, registries, schema validation, permission gate, frozen-test deny built; git_status/git_diff/git_commit never implemented.
Updated: 2026-09-08

## Principle

Tools are how the model affects the world. For a small model, the tool design
*is* the safety and reliability story. Two rules drive everything here:

1. **Narrow & explicit beats broad & flexible.** A few sharply-scoped tools with
   strict schemas outperform a handful of powerful, open-ended ones. Small
   models pick the wrong tool and fill args poorly when the surface is large or
   ambiguous. This is SWE-agent's **Agent-Computer Interface** principle — design
   the tool surface *for* the model ([10](10-prior-art.md)).
2. **Structure is enforced, not requested.** Wherever the backend allows
   ([02](02-model-backends.md)), tool-call output is constrained by grammar/JSON
   schema so it's valid by construction. Otherwise, parse-and-repair.

## Tool contract

Every tool declares:

```rust
// Illustrative.
pub struct ToolSpec {
    pub name: &'static str,            // short, unambiguous
    pub description: &'static str,     // one line, action-oriented
    pub params_schema: JsonSchema,     // strict; no free-form blobs
    pub side_effect: SideEffect,       // ReadOnly | Mutating | Destructive
    pub permission: Permission,        // Auto | Confirm | Deny-by-default
}
```

- **Strict schemas.** Required fields, enums over free strings where possible,
  no "kitchen-sink" object params. Bad args fail validation *before* execution
  and feed a precise error back to the model.
- **Side-effect class** drives the permission layer (below).
- **Structured results.** Tools return typed results (status, payload,
  truncation flag), not raw blobs, so the Context Manager can budget and
  summarize them.

## Built-in tool set (v1)

Kept deliberately small. Each does one thing.

Two registries are built from this set. `default_registry()` carries every
tool; `six_tool_registry()` — `read_file`, `edit_file`, `write_file`,
`run_command`, `run_verification`, `finish` — is what a scored eval task run and
the desktop iterate run offer ([23](23-repo-intelligence.md): six tools got
`run_command` 12/12, sixteen got 3/12). Harness directives name a tool only
through `mention(registry, ..)`, so a trimmed run is never steered toward a tool
it cannot call; a directive that would be is a `ToolNotOffered` harness fault at
injection time.

### Read / navigate (ReadOnly)
- `read_file` — read a file (or a line range). Returns bytes + line numbers.
- `list_dir` — list a directory (non-recursive by default).
- `search_code` — one name, two paths ([23](23-repo-intelligence.md)): a
  pattern-shaped query gets ripgrep-style regex/literal search returning
  file:line hits; a question-shaped one gets indexed lexical search returning
  ranked functions. The one-parameter schema is unchanged.
- `find_symbol` — locate a definition/usages via the retrieval index
  ([05](05-context-management.md), [01](01-architecture.md)). Lets a small model
  jump to the right place instead of scanning.
- `cargo_info` — the crate graph ([23](23-repo-intelligence.md)): what a crate is
  for, what it depends on, and what depends on it, read from the manifests. One
  optional `crate` parameter; omitted, it lists the workspace. **Not in the
  read-only investigate menu** — see 23 for why that menu did not grow.

### Edit (Mutating)
- `edit_file` — apply a **precise, anchored edit** (old → new string; the anchor
  must occur exactly once, and is matched tolerant of indentation and internal
  whitespace). A missed anchor returns the closest-matching block (at most 30
  numbered lines), never the whole file. Every editor preserves the file's
  CRLF/LF endings. No "rewrite the whole file" mode by default — anchored edits
  are easier for a small model to get right and easier to verify/revert.
- `create_file` — write a new file (fails if it exists).

> All edits go through a single apply-and-record path so every change can be
> diffed, shown to the user, and rolled back.

### Execute (Mutating / Destructive)
- `run_command` — run a shell command in the workspace. **Confirm-gated by
  default.** Returns exit code + captured stdout/stderr (truncated).
- `run_verification` — run the project's configured build/test/lint command.
  This is the verify gate from [03](03-agent-loop.md); separated from
  `run_command` so the harness can call it on its own and parse results
  predictably. Returns **structured per-test pass/fail + failure messages**, not
  a raw log — the spine of the TDD loop ([11](11-testing-and-tdd.md)). Each
  result also states what changed since the previous run of the same command —
  `same N failures as last run`, `newly failing: a; now passing: b` — so a
  red-after-red run reads as news, not repetition. The suite's output is parsed
  uncapped; only `run_command` output is byte-capped (16 KB, head and tail kept,
  one marker line), with stdout and stderr merged in write order through a
  single pipe.

Both execute through a POSIX `sh -c` on **every** platform, falling back to
`cmd /C` only when no `sh` is on PATH. Models write POSIX: measured on the
`rust-two-stage` eval rung, the first command of every run used `2>/dev/null`,
which `cmd` cannot parse, and the model then spent its budget probing the shell
instead of the bug — 12 stalls and 83 turns across four runs, against 0 and 15
once the shell matched. `cmd` also has no `.` on PATH, so both `./binary` and
bare `binary` fail there, breaking the compile-then-run shape of self-verification.
The choice is made in exactly one place (`sc_verify::host_shell`); duplicating it
is what let this regress twice.

### Version control (Mutating)
- `git_status` / `git_diff` (ReadOnly) — ground the model in actual repo state.
- `git_commit` — Confirm-gated; never auto-pushes in v1.

### Meta (ReadOnly, harness-facing)
- `update_plan` — let the model revise the step list (the harness validates and
  owns the result; see [03](03-agent-loop.md)).
- `ask_user` — escalate a genuine ambiguity to the advisor ([02](02-model-backends.md)),
  on the same per-run advisor budget the stall ladder spends. With no advisor,
  or the budget spent, the model is told no one is available and to decide for
  itself and continue; the run does not stop.
- `finish` — declare the task complete (triggers final verification + summary).

## Permission layer

Every Mutating/Destructive call passes through a permission gate before
execution:

| Class | Default policy |
| --- | --- |
| ReadOnly | Auto-allow |
| Mutating (edits, commits) | Auto-allow within the workspace; **never** writes outside it |
| Destructive / arbitrary shell | **Confirm** each call (interactive prompt) |

- Policies are configurable (e.g. `--yolo` to pre-approve, or an allowlist of
  safe commands). Defaults are conservative.
- Headless harnesses (`sc-eval`) run with `allow_shell`
  pre-approved — the same posture as `--yolo`, since there is no human to
  confirm. This reverses an earlier decision to deny shell there: denying it also
  removes the one thing that turns a *symptom* into a *diagnosis*. Measured on
  one instance, a model offered read+edit only picks read 15/16 and edits 1/16;
  offered read+edit+shell it picks shell 14/16 with targeted greps, and the edit
  lands the turn after a command's output makes the bug concrete. The
  contract-test freeze is **not** relaxed alongside it, and the harness
  re-verifies after the run in a container the agent cannot reach, so shell
  access cannot buy a false pass.
- The gate is enforced by the harness, **outside** the model's control — the
  model can't grant itself permission.
- All actions are **sandboxed to the workspace root**; path traversal outside it
  is rejected.
- **Approved contract tests are frozen.** `edit_file`/`delete` on a human-approved
  test path is **denied** for worker models and flagged to the orchestrator/human
  — a worker must make tests pass, never weaken them ([11](11-testing-and-tdd.md)).

## Tool results & the model

- Results are **truncated/summarized to a budget** by the Context Manager before
  re-entering the prompt (a 5k-line test log can't go back verbatim to an 8k
  window). Truncation is flagged so the model knows output was cut.
- Errors are returned as **structured, actionable messages** ("file X not found;
  did you mean Y?") so the model can self-correct in one turn.

## Extensibility (post-v1)

The registry is designed so tools can be added without touching the loop. Future
directions ([07](07-roadmap.md)): user-defined tools via config. Out of scope for
v1.

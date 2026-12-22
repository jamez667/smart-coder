# 00 — Overview, goals & non-goals
Status: Done — Vision, goals and non-goals all realized — swarm, Claude peer surface, craft mode, queue/runner, compliance boundary all exist in code.
Updated: 2026-08-09

## Vision

`smart-coder` is a terminal-based agentic coding assistant whose defining
constraint is that it runs on **small** language models — never larger than 12B
parameters, and ideally on a model as small as **Gemma 4 E4B**.

The thesis is that a well-engineered harness can extract competent,
*reliable* coding behavior from a model that, on its own, is a poor agent. We
treat the model as a narrow, fallible reasoning unit and surround it with
structure: constrained tools, decomposed tasks, aggressive context discipline,
schema-enforced outputs, and verification loops.

## Why this is hard (and the design follows from it)

Small models differ from frontier models in specific, predictable ways. Every
major design decision in `smart-coder` is a direct response to one of these:

| Small-model weakness | Consequence | Design response |
| --- | --- | --- |
| Shallow multi-step reasoning | Loses the plot on long tasks | Explicit planner that decomposes work into small, single-purpose steps (see [03](03-agent-loop.md)) |
| Small context window (often 4k–32k) | Can't hold a large repo or long history | Retrieval + summarization + strict context budget (see [05](05-context-management.md)) |
| Unreliable free-form tool/JSON output | Malformed tool calls, hallucinated args | Constrained decoding / grammar-enforced tool schemas, with a repair loop (see [04](04-tools.md)) |
| Weak instruction-following under load | Ignores parts of long prompts | Short, single-responsibility prompts; one decision per turn |
| Poor self-correction | Repeats the same failed action | Harness-side loop detection, verification gates, and budgets |
| Limited world knowledge | Wrong API usage, stale assumptions | Ground every step in actual file contents and command output, never memory |

## Goals (v1)

1. **Run a real coding task end-to-end** on Gemma 4 E4B class models: read a
   repo, make a focused change across a few files, run tests, iterate.
2. **Backend-agnostic.** The same agent runs against Ollama, a llama.cpp
   server, vLLM, or any OpenAI-compatible endpoint with only config changes.
3. **Deterministic, auditable loop.** Every model turn, tool call, and context
   decision is logged and replayable. The user can always see *why* the agent
   did something.
4. **Graceful degradation.** When the model produces garbage, the harness
   detects it and recovers (repair, retry, re-plan, or ask the user) rather
   than charging ahead.
5. **Fast inner loop.** Interactive on commodity hardware; sub-second to
   first token where the backend allows.

## Non-goals (v1)

- **No large/frontier-model support path.** The constraints are the product. We
  will not add "just use GPT-4 for the hard parts." (A backend *could* point at
  a big model, but the harness is tuned for and tested against small ones.) A
  user may run **Claude Code** as a separate run kind ([22](22-claude-code.md)),
  which is a peer surface rather than a tier — nothing escalates into it and no
  phase delegates to it, so the harness thesis is still tested by the harness
  running its own models. What stays forbidden is the escalation path: a failing
  small-model run must never become a succeeding large-model one.
- **No plugin for third-party IDEs.** No VS Code / JetBrains extension for v1;
  the shipped surfaces are the CLI ([06](06-cli-ux.md)), the `sc-win` GUI and the
  Android phone client (both [12](12-platform-clients.md)), and the local web
  surface ([18](18-task-intake.md)). This bounds where we ship, not what `sc-win`
  may become: it has its own editor ([21](21-craft-mode.md)), because a client
  that can run without a model has to be usable without one.
- **No unattended *approval*.** v1 is human-in-the-loop at the gates
  ([09](09-workflow-and-checkpoints.md)): the harness enforces them, and no model
  may pass one. Unattended *execution between* gates is permitted and bounded —
  a background runner works up to the next gate and parks
  ([19](19-queue-and-runner.md)). What this non-goal protects is the judgement,
  not the uptime.
- **No multi-repo / monorepo-scale indexing.** v1 targets a single repository
  that fits a modest retrieval index.
- **No fine-tuning or training.** We adapt to off-the-shelf models via prompting
  and harness design, not weight changes. (Adapters/LoRA are future work.)

## Target users

- Developers who want a private, local coding assistant with no API dependency.
- People on constrained or offline hardware (laptops, homelabs, phones).
- Researchers probing how far small models can be pushed on agentic tasks.
- **Developers who want no assistant at all.** `sc-win` ships a mode that
  contacts no model — editor, files, git, terminal, compile-and-check, nothing
  else ([21](21-craft-mode.md)). Serving them is not a hedge against the thesis
  above: a harness whose model can be removed entirely is one whose seams are
  real, and the same editor and panels serve both audiences.

## Guiding principles

1. **The harness is the product, not the model.** Assume the model is dumb;
   make the surrounding system smart.
2. **Ground everything.** Decisions reference real file bytes and real command
   output, never the model's recollection.
3. **Small steps, verified.** Prefer many tiny, checkable actions over one big
   speculative one.
4. **Fail loud and recover.** Detect bad model output early; never silently act
   on it.
5. **Everything is inspectable.** Plans, prompts, tool calls, and context
   windows are all visible and logged.
6. **Scale out, not up — and tier by difficulty.** When one tiny model isn't
   enough, add more of them. Prefer a *swarm* of narrowly-scoped small workers
   under a single larger orchestrator over reaching for a bigger model — and
   **match model size to cognitive load**: the biggest allowed model defines
   intent (architecture, tests), the tiny fast ones fill it in. See
   [08 — Orchestration & the worker swarm](08-orchestration-and-swarm.md) and
   [02 — Tiered model assignment](02-model-backends.md).
7. **Plan in phases, gate with humans.** Move through specs → architecture →
   layout → test-first stages → work decomposition, with a
   human checkpoint between each. Catch mistakes where they're cheap, before code
   is written. See [09 — Workflow & human checkpoints](09-workflow-and-checkpoints.md).
8. **Tests are the control system.** Full TDD, mandatory at the unit level: a
   failing test defines every unit of work, and "done" is green. The test is the
   objective oracle a small model lacks — trust the test runner, not the model.
   See [11 — Testing & TDD](11-testing-and-tdd.md).
9. **Don't use a model where determinism will do.** A model is the right tool
   for judgment, not for questions a scanner can settle. Where an output must be
   reproducible and citable — a compliance evidence pack, a lint — the model is
   *removed from the path* rather than merely constrained, and the code is
   structured so it cannot creep back in. See
   [13 — Compliance evidence](13-compliance-evidence.md) and
   [14 — Pack authoring](14-pack-authoring.md).

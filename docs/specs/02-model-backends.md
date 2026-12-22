# 02 — Model backends & abstraction
Status: Partial — ModelBackend/Capabilities/GBNF/tokenizer caching built; tiered [profile]/[tiers] config and separate Ollama/llama.cpp adapters not built.
Updated: 2026-12-22

## Goal

One agent, many runtimes. The same `smart-coder` session must run against
**Ollama, llama.cpp's server, vLLM, or any OpenAI-compatible endpoint** with
nothing but a config change. The harness is
tuned for small models (≤ 12B, ideally Gemma 4 E4B), but it must not be
coupled to *how* those models are served.

## The `ModelBackend` trait

All inference goes through one trait in `sc-model`. Concrete adapters implement
it; `sc-core` only ever sees the trait.

```rust
// Illustrative — not final signatures.
#[async_trait]
pub trait ModelBackend: Send + Sync {
    /// Static description of what this backend can do (see Capabilities).
    fn capabilities(&self) -> Capabilities;

    /// One non-streaming generation. Returns the full assistant message.
    async fn generate(&self, req: GenerateRequest) -> Result<GenerateResponse, ModelError>;

    /// Streaming variant; yields tokens/deltas for live rendering.
    async fn stream(&self, req: GenerateRequest)
        -> Result<BoxStream<'_, Result<Delta, ModelError>>, ModelError>;

    /// Optional: token count for budgeting. Falls back to an estimator if None.
    async fn count_tokens(&self, text: &str) -> Option<usize>;
}
```

`GenerateRequest` carries: messages, sampling params (temp, top_p, seed, max
tokens), an optional **output constraint** (JSON schema or GBNF grammar for
tool calls), and stop sequences.

## Capabilities negotiation

Backends differ in what they support. The harness adapts at runtime based on a
declared capability set rather than assuming a feature exists.

```rust
pub struct Capabilities {
    pub max_context_tokens: usize,        // e.g. 8192, 32768
    pub streaming: bool,
    pub native_tool_calling: ToolCalling, // None | OpenAiStyle | Custom
    pub constrained_decoding: Constrained,// None | JsonSchema | Gbnf
    pub supports_seed: bool,
    pub tokenizer: TokenizerInfo,         // for accurate budgeting
}
```

The harness uses capabilities to choose its strategy for the hardest small-model
problem — **getting a valid tool call out of the model**:

| If backend supports… | Tool-call strategy |
| --- | --- |
| GBNF grammar (llama.cpp) | Constrain decoding to the exact tool-call grammar. Strongest guarantee. |
| JSON-schema mode (vLLM, some Ollama models) | Constrain to the tool's JSON schema. |
| OpenAI-style function calling | Use native `tools`/`tool_choice`. |
| Nothing (plain completion) | Prompt for a fenced JSON block + a parser + a **repair loop** (re-prompt with the parse error). |

This is central: small models emit malformed tool calls far more often than
large ones, so wherever the backend can *enforce* structure, we use it.
Constrained decoding turns the typical 1–5% parse-error rate into 0 and lets a
small model perform like a much larger one on structured output — well-evidenced
prior art ([10](10-prior-art.md)). Our **primary target, Gemma 4 E4B, has native
function-calling**, so it can use the OpenAI-style path directly; the grammar/
schema paths matter most for models that lack it.

> **Caveat — the alignment tax.** Over-constraining can *degrade* a small model's
> reasoning ("structure snowballing", [10](10-prior-art.md)). So constrain only
> the **tool-call envelope** — let the model reason freely in an unconstrained
> scratchpad first, then emit the structured call. Don't grammar-constrain the
> thinking, only the action.

## Planned adapters (v1)

1. **OpenAI-compatible HTTP** — covers vLLM, LM Studio, llama.cpp's
   `--api`, text-generation-webui, and Ollama's OpenAI-compat endpoint. One
   adapter, broad coverage. *Primary path.* It builds one request body for
   both `generate` and `stream` (so a streamed call carries the same
   `tools`/`grammar`, `seed` and `stop` as a blocking one), and sends
   llama.cpp's `cache_prompt: true` by default so the stable prompt prefix
   ([05](05-context-management.md)) is served from the KV cache. The flag is
   off for hosts that reject unknown fields (Gemini's compat endpoint,
   `api.openai.com`) and can be forced either way with
   `OpenAiBackend::with_prompt_cache`.
2. **Ollama native** — `/api/chat` + `/api/generate`, model pull/list, and
   Ollama-specific options. First-class because it's the easiest local setup.
3. **llama.cpp (direct/server)** — to expose **GBNF grammar** constrained
   decoding, which gives the most reliable tool calls on tiny models.

> A backend can technically point at a large model, but `smart-coder` is
> developed and benchmarked against small ones — that's the whole premise.

## Model configuration

Backends and models are selected by config (file + CLI flags + env), not code.

```json
// %APPDATA%\smart-coder\config.json  (illustrative — every field is optional;
// a missing one keeps the compiled default rather than failing the launch)
{
  "base_url": "http://localhost:8000/v1",
  "model": "gemma4:e4b",
  "key": null,
  "orchestrator_url": "http://localhost:8000/v1",
  "orchestrator_model": "qwen3-coder-30b-a3b",
  "orchestrator_key": null
}
```

Multiple named profiles are allowed (e.g. a fast `planner` model and a separate
`coder` model), so the harness can route different loop phases to different small
models if desired. This is the mechanism behind the **orchestrator vs. worker**
split in the swarm — the orchestrator is just a larger profile (up to the 12B
ceiling) and workers are tiny profiles ([08](08-orchestration-and-swarm.md)).

## Where the models actually run

This spec defines the *abstraction*; it deliberately says nothing about how any
given model is served. On this rig, they are served by
**[`smart-coder-ops`](../../../smart-coder-ops)** — a sibling repo holding the
llama.cpp backends as a Docker Compose stack, kept out of this tree so swapping
models or tuning the rig never churns the source.

| Service (profile) | Backend | Endpoint |
|---|---|---|
| `sc-coder30b` (`coder30b`) | `qwen3-coder-30b-a3b` MoE across both GPUs — the daily driver | `:11435` |
| `sc-qwen8b-pool` / `-pool2` (`pool8b`) | Two Qwen3-8B pools, one per GPU — the parallel MCP swarm | `:11439`, `:11440` |

```powershell
cd ../smart-coder-ops
docker compose --profile coder30b up --build --wait   # blocks until serving
```

Nothing starts without a profile, and the profiles compete for the same VRAM —
run one or the other, never both. See that repo's `README.md` for the GPU split,
VRAM budgets and the autoheal watchdog.

**smart-coder itself has no knowledge of any of this.** It sees an
OpenAI-compatible URL from `%APPDATA%\smart-coder\config.json` (or
`SC_BASE_URL`/`SC_MODEL`) and nothing more — which is the point of the trait
above. Note that config may name a *stale* port; the ops compose file is the
authority on what is actually listening.

## Tiered model assignment

Named profiles enable the most important routing decision in `smart-coder`:
**match model capability to the cognitive difficulty of the work.** The hard,
judgment-heavy work goes to the biggest model we allow; the narrow, verifiable
work goes to the smallest, fastest ones. Crucially, **writing a good test or
architecture is harder than writing code against it** — defining intent precisely
needs reasoning; making an approved failing test go green is constrained and
checkable ([11](11-testing-and-tdd.md)).

| Tier | Model (default) | Does | Why this tier |
| --- | --- | --- | --- |
| **T1 — architect** | biggest allowed (≤12B, e.g. a 12B / Gemma 4 31B) | architecture, layout, **test authoring**, work decomposition, conflict arbitration & integration | defining *what correct means* — highest reasoning load, lowest volume |
| **T2 — coder** | tiny & fast (Gemma 4 E4B) | implement code to make approved tests pass; scoped edits | narrow, verifiable, high volume — perfect for cheap parallel workers |
| **T0 — scout** *(optional)* | tiniest / specialized | read-only search & navigation, mechanical lookups | trivial, ultra-cheap, runs constantly |

This maps directly onto the workflow ([09](09-workflow-and-checkpoints.md)) and
the swarm ([08](08-orchestration-and-swarm.md)): planning Phases 2–5 run on T1
(the orchestrator), execution runs on a swarm of T2 workers, and T1 also does
integration/arbitration.

```toml
# Profiles wire the tiers to concrete models/backends.
[profile.architect]   # T1
backend = "ollama"
model   = "gemma4:31b"        # the "bigger model" for architecture + tests

[profile.coder]       # T2
backend = "ollama"
model   = "gemma4:e4b"        # small + fast, runs many in parallel

[profile.scout]       # T0 (optional)
model   = "gemma4:e2b"

[tiers]
architect = "architect"
coder     = "coder"
scout     = "scout"           # falls back to coder if unset
```

Degenerate cases are first-class: point every tier at the **same** model on
constrained hardware (the tiering becomes role prompts only), or keep all tiers
≤12B to preserve the no-frontier thesis, or — explicitly opting out of that
thesis — set T1 to something larger. The split is config, not code.

## Tokenizer & budgeting

Accurate token counts matter more on small models because the window is tiny.
The counter prefers a backend-provided `count_tokens` — the OpenAI-compatible
adapter POSTs llama.cpp's `/tokenize` at the server root (beside `/v1`, not
under it), memoised by content hash, probed once and disabled for the run after
its first failure, off for hosts without the endpoint (Gemini, `api.openai.com`)
and forced either way with `OpenAiBackend::with_tokenizer` — and otherwise a
heuristic estimator with a safety margin. `GenerateResponse.prompt_tokens`
carries the server's own `usage.prompt_tokens` from both the streaming and
blocking paths, so the builder's count can be checked against the tokenizer that
actually ran. The Context Manager ([05](05-context-management.md)) always
budgets against this count. Beside it the adapter reads back the server's split
of that prompt — `cached_prompt_tokens`, `prefilled_prompt_tokens` and
`prompt_ms`, from llama.cpp's `timings.cache_n`/`prompt_n`/`prompt_ms` or, as a
fallback, OpenAI's `usage.prompt_tokens_details.cached_tokens` with the prefilled
half derived — each `None` on a server that reports neither, which is not the
same as zero.

## Backend behavior the harness must tolerate

- **No streaming** → fall back to blocking `generate`, render on completion.
- **No seed** → mark the session non-replayable; warn but continue.
- **Smaller real context than advertised** → respect the configured cap; the
  Context Manager treats the budget as hard.
- **Transient errors / timeouts** → bounded retry with backoff at the adapter
  layer, surfaced as a typed `ModelError` if exhausted.

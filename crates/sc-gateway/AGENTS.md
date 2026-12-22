# sc-gateway

Experimental: one tool surface over many capabilities, to test whether a single free-text tool reduces a small model's wrong-tool-choice rate versus a menu of many tools. Read-only by design (mutation stays with the normal tool registry) — not currently wired into the live agent path (`sc-core`/`sc-plugin-agent`), only consumed by `sc-eval`'s benchmarking.

- Three stages: `classify` (routes a need to one capability, deterministic-first, model only for a genuine tie over a shortlist), `execute` (runs the chosen capability against the real tool registry/retrieval index/model/web), `simplify` (reduces output to what the model needs).
- Two invariants: a refusal beats a guess (`classify` returns `Unknown` rather than misrouting — a wrong capability answering confidently is undetectable downstream), and nothing is dropped silently (every reduction `simplify` makes is named in the `Trace`).
- `tests/coverage.rs`/`tests/parity.rs`/`tests/router.rs` and `tests/bench.rs` (`cargo test --quiet -p sc-gateway --test bench -- --nocapture`, run non-blocking in CI's `reports` job) are the primary way to check whether this is winning over the plain registry — it is not yet proven to move the solve rate, only measured.

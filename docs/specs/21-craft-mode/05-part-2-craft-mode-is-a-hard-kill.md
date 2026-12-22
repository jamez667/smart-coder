## Part 2 — Craft mode is a hard kill

This is the part that earns the feature's trust, and it is a *structural*
requirement rather than a UI one.

### What must be true

In Craft mode, for the entire lifetime of the process:

- `UiConfig::backend()`, `backend_cancellable()`, `orchestrator()`, `advisor()`
  and `swarm_advisor()` are **never called**.
- No health probe is scheduled. The `HealthTick` subscription is not merely
  ignored — it is not subscribed.
- No `ChatSession` or `Session` worker thread is spawned.
- The remote mirror (`SC_REMOTE`) does not start: it lives in the agent plugin
  now (spec 25), so a desktop without that plugin has no mirror to start. A phone
  attaching to a Craft-mode desktop would be a model surface arriving through a
  side door.
- The compliance engine runs with `ComplyModel::None`, and the picker offers no
  other value. The deterministic control scan is unaffected — it never used a
  model ([13](13-compliance-evidence.md)).
- **Net effect: the process makes no outbound network request attributable to a
  model backend.**

### How it is enforced

Not by discipline at ~15 call sites. By making the wrong thing hard to write:

**The backend builders return `Option`.** `UiConfig::backend()` and its siblings
consult mode and return `None` in Craft mode. Every existing caller already sits
on a worker thread that can fail, and every one of them already has an error
path for an unreachable endpoint — so they degrade into that path rather than
needing new handling. A future contributor who adds another call site gets the
right behaviour without knowing this spec exists. That is the property worth
paying for. (`advisor()` already returns `Option`, so this is a change for four
of the five, not all of them.)

**The `Option` return does not cover the health probe**, and that gap is the one
this spec's Principle names by name. `tick_health_probe`
([`app/logic_c.rs`](../../crates/sc-win/src/app/logic_c.rs)) calls
`sc_model::OpenAiBackend::new` **directly** on a spawned thread — it never goes
through a builder. So the single caller that dials out on a timer is precisely
the one the builder seam would miss. Mode must therefore also be consulted where
the subscription is wired: in Craft mode the health tick is *not registered*, not
merely ignored. Any other direct `OpenAiBackend::new` outside
[`config/build.rs`](../../crates/sc-win/src/config/build.rs) is the same hole.

**The test is the real contract**, and it must assert on *construction*, not on
builder calls — otherwise it reproduces the same blind spot. A test asserts that
with `Mode::Craft` set, driving the app through chat-send, run-start, health-tick
and remote-attach produces zero `OpenAiBackend` constructions. Structure it the
way [11](11-testing-and-tdd.md) asks: the assertion is the specification, and it
fails loudly if someone reintroduces a path.

This mirrors principle 9 in [00](00-overview.md) — *don't use a model where
determinism will do*, and where it must not be used, **remove it from the path
rather than constrain it, and structure the code so it cannot creep back**. That
is exactly the move [13](13-compliance-evidence.md) makes for evidence packs.
Craft mode applies it to the whole application.

### What is *not* claimed

Be precise, because overclaiming here is worse than underclaiming:

- Craft mode is **not** a general network kill switch. `git push`, `git fetch`
  and anything the user runs in the integrated terminal still reach the network,
  obviously and by design.
- Craft mode makes **no claim about telemetry** beyond model calls, because
  `sc-win` has none to disable.
- The claim is exactly: *no language model is contacted*. The UI should say that
  sentence and not a grander one.


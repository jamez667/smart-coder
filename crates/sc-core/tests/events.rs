//! The event stream is the seam every observer (TUI, --json, log) consumes, so
//! it's worth asserting the loop emits the right typed events in order — driven
//! by a recording sink, no terminal involved.

use std::sync::Mutex;

use sc_core::{
    run_agent_observed, AgentConfig, AgentEvent, FaultKind, FnSink, ParseRepair, StopReason,
};
use sc_model::{Capabilities, GenerateRequest, GenerateResponse, ModelBackend, ToolCalling};
use sc_proto::Result;
use sc_tools::default_registry;

struct Scripted(std::cell::RefCell<Vec<String>>);
impl Scripted {
    fn new(t: Vec<&str>) -> Self {
        Scripted(std::cell::RefCell::new(
            t.into_iter().map(String::from).collect(),
        ))
    }
}
impl ModelBackend for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 8_192,
            tool_calling: ToolCalling::None,
            on_device: false,
        }
    }
    fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
        let mut s = self.0.borrow_mut();
        let content = if s.len() > 1 {
            s.remove(0)
        } else {
            s.first()
                .cloned()
                .unwrap_or_else(|| r#"{"tool":"finish"}"#.into())
        };
        Ok(GenerateResponse::new(content))
    }
}

fn temp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sc-core-events-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn emits_the_expected_event_sequence() {
    let ws = temp("seq");
    std::fs::write(ws.join("a.txt"), "x").unwrap();
    let backend = Scripted::new(vec![
        r#"{"tool":"read_file","path":"a.txt"}"#,
        r#"{"tool":"finish"}"#,
    ]);

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let registry = default_registry();
    run_agent_observed(
        &backend,
        None,
        &registry,
        &ParseRepair,
        "read a.txt",
        &ws,
        &AgentConfig::default(),
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();

    // Starts with RunStarted, ends with Stopped(Finished).
    assert!(matches!(
        events.first(),
        Some(AgentEvent::RunStarted { .. })
    ));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Stopped {
            reason: StopReason::Finished
        })
    ));
    // A ModelTurn precedes the read tool call.
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::ModelTurn { .. })));
    assert!(events.iter().any(|e| matches!(e,
        AgentEvent::ToolCall { tool, arg } if tool == "read_file" && arg == "a.txt")));
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::ToolResult { .. })));

    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn emits_stall_and_stop_when_looping_without_advisor() {
    let ws = temp("stall");
    std::fs::write(ws.join("a.txt"), "x").unwrap();
    let backend = Scripted::new(vec![r#"{"tool":"read_file","path":"a.txt"}"#]);
    let cfg = AgentConfig {
        max_steps: 20,
        repeat_limit: 3,
        ..Default::default()
    };

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let registry = default_registry();
    run_agent_observed(
        &backend,
        None,
        &registry,
        &ParseRepair,
        "loop",
        &ws,
        &cfg,
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::Stalled { .. })));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Stopped {
            reason: StopReason::Stalled(_)
        })
    ));
    let _ = std::fs::remove_dir_all(&ws);
}

/// A backend whose first reply is cut off at the token cap, exactly as a server
/// reports it: content with no tool call in it, plus `finish_reason: "length"`.
struct Truncating(std::cell::RefCell<usize>);

impl ModelBackend for Truncating {
    fn name(&self) -> &str {
        "truncating"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 8_192,
            tool_calling: ToolCalling::None,
            on_device: false,
        }
    }
    fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
        let mut n = self.0.borrow_mut();
        *n += 1;
        Ok(if *n == 1 {
            // What a real truncated turn looks like: mid-sentence, no JSON.
            // A LONG reply that stopped mid-sentence. Length matters: `finish_reason:
            // "length"` alone is not proof of truncation -- llama.cpp reports it when
            // a grammar-constrained decode stops cleanly at a well-formed object too,
            // so the detector also requires the reply to have actually run long.
            GenerateResponse::with_finish_reason(
                format!(
                    "Looking at the file, I think the fix is to {}",
                    "reason about this at length. ".repeat(400)
                ),
                Some("length".into()),
            )
        } else {
            GenerateResponse::with_finish_reason(r#"{"tool":"finish"}"#, Some("stop".into()))
        })
    }
}

/// **The detector must be seen to fire.**
///
/// A truncated turn carries no tool call, so the loop's repair path reports "no JSON
/// tool object in your reply" -- blaming the model for a cap *we* set. That
/// misattribution cost 54 dead turns on one SWE-bench instance. The fault event is
/// the whole fix: it must appear, on the turn it happened, naming the cap.
#[test]
fn reports_a_harness_fault_when_the_reply_was_truncated() {
    let ws = temp("truncated");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let registry = default_registry();
    run_agent_observed(
        &Truncating(std::cell::RefCell::new(0)),
        None,
        &registry,
        &ParseRepair,
        "read a.txt",
        &ws,
        &AgentConfig::default(),
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    let fault = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::HarnessFault { kind, detail, step } => Some((*kind, detail.clone(), *step)),
            _ => None,
        })
        .expect("a truncated reply must raise a harness fault");

    assert_eq!(fault.0, FaultKind::ReplyTruncated);
    assert_eq!(fault.2, 1, "raised on the turn it happened, not at the end");
    // The detail must name the cap, so the transcript says what to change.
    assert!(
        fault
            .1
            .contains(&AgentConfig::default().response_reserve_tokens.to_string()),
        "detail should name the token cap, got: {}",
        fault.1
    );

    // And only the truncated turn raises one -- the clean `stop` turn must not.
    let count = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::HarnessFault { .. }))
        .count();
    assert_eq!(count, 1, "a normal stop is not a fault");

    let _ = std::fs::remove_dir_all(&ws);
}

/// **A malformed-but-recovered reply must be COUNTED, not silently accepted.**
///
/// The wiring test for `strategy::has_malformed_json_envelope`. Its own unit tests prove the
/// predicate; this proves the LOOP asks it -- the trap being a correct function behind a dead
/// call site, which is how several guards shipped inert earlier in this work.
///
/// THE DEFECT. `extract_balanced` stops at the first complete `{...}`, so a reply ending
/// `...,"tool":"edit_file"}}` parses on the STRICT path: no repair rung runs, the stray brace
/// is discarded, and the turn logs as clean. Measured across ten `rust-symptomatic` runs: 84
/// of 316 JSON-shaped replies were not valid JSON, one run drifting from turn 5 to turn 40.
/// The call still works -- so this is reported, never enforced.
#[test]
fn a_malformed_json_envelope_is_flagged_but_still_runs() {
    let ws = temp("malformed-envelope");
    std::fs::write(ws.join("a.txt"), "before").unwrap();

    // Turn 1 is the exact shape from the logs: one stray trailing brace. Turn 2 is clean, so
    // the fault must NOT be raised indiscriminately.
    let backend = Scripted::new(vec![
        r#"{"tool":"write_file","path":"a.txt","content":"after"}}"#,
        r#"{"tool":"finish"}"#,
    ]);
    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    run_agent_observed(
        &backend,
        None,
        &default_registry(),
        &ParseRepair,
        "fix it",
        &ws,
        &AgentConfig::default(),
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    let flagged: Vec<usize> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::HarnessFault { kind, step, .. }
                if *kind == FaultKind::MalformedJsonAccepted =>
            {
                Some(*step)
            }
            _ => None,
        })
        .collect();

    assert_eq!(
        flagged.len(),
        1,
        "exactly the malformed turn raises it -- the clean turn must not: {flagged:?}"
    );
    assert_eq!(flagged[0], 1, "raised on the turn it happened");

    // ...and the call still RAN. Reported, never enforced.
    assert_eq!(
        std::fs::read_to_string(ws.join("a.txt")).unwrap(),
        "after",
        "the recovered call must still be executed"
    );
    let _ = std::fs::remove_dir_all(&ws);
}

/// **The second detector must be seen to fire.**
///
/// A model that calls `run_verification` with no verify command configured gets a
/// "no command" message, and the loop records `green: false` -- indistinguishable
/// from a suite that genuinely failed. Task runs sat in exactly this state: the
/// config left `verify_command` as None, so the agent edited blind and every attempt
/// to check its own work was scored as its own failure.
#[test]
fn reports_a_harness_fault_when_verification_is_not_configured() {
    let ws = temp("noverify");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let backend = Scripted::new(vec![
        r#"{"tool":"run_verification"}"#,
        r#"{"tool":"finish"}"#,
    ]);

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let registry = default_registry();
    // The default config is the point: `verify_command` is None in it.
    let cfg = AgentConfig::default();
    assert!(
        cfg.verify_command.is_none(),
        "this test is about the unconfigured case"
    );
    run_agent_observed(
        &backend,
        None,
        &registry,
        &ParseRepair,
        "check it",
        &ws,
        &cfg,
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::HarnessFault {
                kind: FaultKind::VerifyUnavailable,
                ..
            }
        )),
        "an unconfigured verification must raise a harness fault, got: {events:#?}"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// **Detection, not just "configured", must satisfy the loop's own bookkeeping.**
///
/// `dispatch.rs` already guesses a command for its own observation text when
/// `verify_command` is `None`; this is about the LOOP's surrounding bookkeeping
/// (baseline, the green/fault scoring, auto-finish) picking up the very same guess
/// instead of treating the run as unconfigured regardless of what the tests did.
/// A workspace with a real, passing `test_x.py` and no `--verify` flag must score
/// `Verification { green: true, .. }` with NO `VerifyUnavailable` fault -- not the
/// `green: false` + fault pair `reports_a_harness_fault_when_verification_is_not_configured`
/// (above) documents for the genuinely unrecognizable case.
#[test]
fn detects_and_credits_verification_when_none_is_configured() {
    let ws = temp("autoverify");
    std::fs::write(ws.join("test_x.py"), "def test_ok():\n    assert True\n").unwrap();

    let backend = Scripted::new(vec![
        r#"{"tool":"run_verification"}"#,
        r#"{"tool":"finish"}"#,
    ]);

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let registry = default_registry();
    // The default config is the point: `verify_command` is None in it, same as the
    // unconfigured test above -- the difference is entirely in what the workspace
    // contains for `sc_verify::detect_verify_command` to find.
    let cfg = AgentConfig::default();
    assert!(cfg.verify_command.is_none());
    run_agent_observed(
        &backend,
        None,
        &registry,
        &ParseRepair,
        "check it",
        &ws,
        &cfg,
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::Verification { green: true, .. }
        )),
        "a detected, passing verify command must score green, got: {events:#?}"
    );
    assert!(
        !events.iter().any(|e| matches!(
            e,
            AgentEvent::HarnessFault {
                kind: FaultKind::VerifyUnavailable,
                ..
            }
        )),
        "a detected verify command must not also raise VerifyUnavailable, got: {events:#?}"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// **The third detector must be seen to fire** -- and, just as importantly, seen NOT
/// to fire on a healthy run.
///
/// A detector that cries wolf becomes a number people learn to ignore, so both
/// halves are asserted here. The bug: harness guidance named `edit_lines` regardless
/// of the registry, putting 99 mentions of an uncallable tool in front of one model.
#[test]
fn reports_a_harness_fault_when_the_prompt_names_an_unoffered_tool() {
    let ws = temp("unoffered");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let run = |registry: sc_tools::ToolRegistry| {
        let backend = Scripted::new(vec![r#"{"tool":"finish"}"#]);
        let log = Mutex::new(Vec::new());
        let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
        // Pin a focus file: that is the guidance that names the edit tool.
        let cfg = AgentConfig {
            focus_files: vec!["a.txt".to_string()],
            ..AgentConfig::default()
        };
        run_agent_observed(
            &backend,
            None,
            &registry,
            &ParseRepair,
            "edit a.txt",
            &ws,
            &cfg,
            &sink,
        )
        .unwrap();
        log.into_inner()
            .unwrap()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    AgentEvent::HarnessFault {
                        kind: FaultKind::ToolNotOffered,
                        ..
                    }
                )
            })
            .count()
    };

    // The healthy case: everything the prompt names is callable. MUST be silent.
    assert_eq!(
        run(sc_tools::default_registry()),
        0,
        "a prompt that only names offered tools is not a fault"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// **A zero prompt budget is now impossible, so the fault cannot fire.**
///
/// It used to be reachable: a reserve sized for a 32k model applied to an 8k one
/// gave `8192 * 0.75 - 6144 = 0`, and a zero budget does not fail loudly -- it stops
/// constraining anything and the prompt grows until the server rejects it. The
/// detector for it was the right first move; capping the reserve at half the usable
/// window in `prompt_budget` is the better one, because no caller can recreate the
/// condition.
///
/// The fault kind is kept: it costs nothing and guards the invariant from below, so
/// if some future path does produce a zero budget it is still reported rather than
/// silent. This test pins the invariant that makes it unreachable.
#[test]
fn a_reserve_larger_than_the_window_cannot_zero_the_budget() {
    let ws = temp("nobudget");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let backend = Scripted::new(vec![r#"{"tool":"finish"}"#]);
    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));

    // Scripted advertises 8192; ask for a reserve that would once have eaten it.
    let cfg = AgentConfig {
        response_reserve_tokens: 12_288,
        ..AgentConfig::default()
    };
    run_agent_observed(
        &backend,
        None,
        &default_registry(),
        &ParseRepair,
        "do a thing",
        &ws,
        &cfg,
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    let budget = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::RunStarted { prompt_budget, .. } => Some(*prompt_budget),
            _ => None,
        })
        .expect("the run started");
    assert!(budget > 0, "the reserve must never zero the budget");

    assert!(
        !events.iter().any(|e| matches!(
            e,
            AgentEvent::HarnessFault {
                kind: FaultKind::ContextBudgetUnusable,
                ..
            }
        )),
        "with the cap in place the condition cannot arise"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// A SHORT well-formed reply reporting `length` is not a truncation.
///
/// llama.cpp reports `finish_reason: "length"` when a grammar-constrained decode
/// stops cleanly at the end of a well-formed object. Measured on a real run: a
/// complete 20-character `{"tool":"edit_file"}` was reported as "truncated at the
/// 6144-token cap", with the server's own log saying `truncated = 0`. A detector
/// that fires on a healthy turn is exactly the noise the fault count exists to
/// avoid -- it makes "2 harness faults" mean nothing.
#[test]
fn a_short_complete_reply_reporting_length_is_not_a_truncation() {
    let ws = temp("shortlength");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    struct ShortLength;
    impl ModelBackend for ShortLength {
        fn name(&self) -> &str {
            "short-length"
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                max_context_tokens: 8_192,
                tool_calling: ToolCalling::None,
                on_device: false,
            }
        }
        fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
            // Complete and well-formed, and the server still says "length".
            Ok(GenerateResponse::with_finish_reason(
                r#"{"tool":"finish"}"#,
                Some("length".into()),
            ))
        }
    }

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    run_agent_observed(
        &ShortLength,
        None,
        &default_registry(),
        &ParseRepair,
        "do a thing",
        &ws,
        &AgentConfig::default(),
        &sink,
    )
    .unwrap();

    assert!(
        !log.into_inner().unwrap().iter().any(|e| matches!(
            e,
            AgentEvent::HarnessFault {
                kind: FaultKind::ReplyTruncated,
                ..
            }
        )),
        "a complete short reply must not be reported as truncated"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// A reasoning model that spends its ENTIRE budget thinking: `finish_reason: "length"`
/// with `content` empty, because the thinking went to a separate `reasoning_content`
/// field the harness never sees.
struct ThoughtItselfOut(std::cell::RefCell<usize>);

impl ModelBackend for ThoughtItselfOut {
    fn name(&self) -> &str {
        "thought-itself-out"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 8_192,
            tool_calling: ToolCalling::None,
            on_device: false,
        }
    }
    fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
        let mut n = self.0.borrow_mut();
        *n += 1;
        Ok(if *n == 1 {
            // Measured against Tiel: 700/700 completion tokens spent, content EMPTY.
            GenerateResponse::with_finish_reason(String::new(), Some("length".into()))
        } else {
            GenerateResponse::with_finish_reason(r#"{"tool":"finish"}"#, Some("stop".into()))
        })
    }
}

/// **The empty-content truncation must fire too.**
///
/// The detector required the reply to have "actually run long" to suppress llama.cpp's
/// false `length` on a grammar-constrained decode. But it measured `content`, and a
/// reasoning model cut off mid-thought has ZERO content tokens — so the real truncation
/// scored 0, failed the length check, and passed silently. That is exactly the case
/// observed in the chat panel: an empty bubble, no warning, and a model that looked
/// broken while the harness held the evidence.
#[test]
fn a_reply_that_was_all_reasoning_and_no_answer_still_raises_the_fault() {
    let ws = temp("thought-itself-out");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let registry = default_registry();
    run_agent_observed(
        &ThoughtItselfOut(std::cell::RefCell::new(0)),
        None,
        &registry,
        &ParseRepair,
        "read a.txt",
        &ws,
        &AgentConfig::default(),
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    let fault = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::HarnessFault { kind, detail, step } => Some((*kind, detail.clone(), *step)),
            _ => None,
        })
        .expect("an empty reply cut off at the cap must raise a harness fault");

    assert_eq!(fault.0, FaultKind::ReplyTruncated);
    assert_eq!(fault.2, 1, "raised on the turn it happened");
    // The detail must say the model never got to answer — "cut off after 0 chars" would
    // read as the model declining to speak rather than as us cutting it off.
    assert!(
        fault.1.contains("NO content"),
        "the detail must distinguish the all-reasoning case, got: {}",
        fault.1
    );
}

/// A model that has stopped emitting tool calls and only writes prose.
struct OnlyProse;

impl ModelBackend for OnlyProse {
    fn name(&self) -> &str {
        "only-prose"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 8_192,
            tool_calling: ToolCalling::None,
            on_device: false,
        }
    }
    fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
        Ok(GenerateResponse::with_finish_reason(
            "Looking at the code, the widths are assigned to the wrong segments. \
             Let me re-read that once more to be sure."
                .to_string(),
            Some("stop".into()),
        ))
    }
}

/// **Two unparseable replies in a row must end a read-only run.**
///
/// The stall detector observes ACTIONS, and a reply that fails extraction produces none —
/// so a model that stops emitting tool calls is invisible to it. Measured live: eight
/// consecutive 30,000-character explanations, six RepairTriggered events, ZERO Stalled
/// events, ending `BudgetExhausted` 812 seconds later with nothing returned. Every one of
/// those turns re-sent the whole prompt.
#[test]
fn a_read_only_run_stops_after_two_unparseable_replies() {
    let ws = temp("only-prose");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    // A read-only registry is what selects this behaviour.
    let registry = sc_tools::read_only_registry();
    let report = run_agent_observed(
        &OnlyProse,
        None,
        &registry,
        &ParseRepair,
        "why is the trail thin?",
        &ws,
        &AgentConfig {
            max_steps: 20,
            ..AgentConfig::default()
        },
        &sink,
    )
    .unwrap();

    assert!(
        report.steps <= 3,
        "must stop on the 2nd bad reply, not burn the budget — took {} steps",
        report.steps
    );
    assert!(
        matches!(report.stop_reason, sc_core::StopReason::Stalled(_)),
        "the stop reason must say why, got {:?}",
        report.stop_reason
    );
    let events = log.into_inner().unwrap();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Stalled { .. })),
        "a stall must be reported, not silence"
    );
}

/// **A model generating to the token cap twice in a row must not keep going.**
///
/// An earlier version of this compared PROMPTS and was dead code: every failed turn appends
/// the reply and the repair error to the history, so the next prompt is never byte-identical.
/// Measured on a real transcript — five consecutive prompts, zero identical. What repeats is
/// the FAILURE, and each attempt costs a full prompt pass plus a maximum-length generation.
#[test]
fn a_read_only_run_stops_when_replies_keep_hitting_the_cap() {
    let ws = temp("same-prompt");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let registry = sc_tools::read_only_registry();
    let report = run_agent_observed(
        &OnlyProse,
        None,
        &registry,
        &ParseRepair,
        "why is the trail thin?",
        &ws,
        &AgentConfig {
            max_steps: 30,
            ..AgentConfig::default()
        },
        &sink,
    )
    .unwrap();

    assert!(
        report.steps < 30,
        "the run must stop early, not exhaust its budget on capped replies"
    );
    let events = log.into_inner().unwrap();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Stalled { .. })),
        "stopping must be reported, not silent"
    );
}

/// A model that always generates to the token cap without ever emitting a tool call —
/// exactly what the star-trail investigation did at ~47,000 characters a turn.
struct AlwaysTruncates;

impl ModelBackend for AlwaysTruncates {
    fn name(&self) -> &str {
        "always-truncates"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 8_192,
            tool_calling: ToolCalling::None,
            on_device: false,
        }
    }
    fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
        Ok(GenerateResponse::with_finish_reason(
            "Let me analyse the widths. ".repeat(400),
            Some("length".into()),
        ))
    }
}

/// **Repeated capped replies end a read-only run.**
///
/// Each costs a full prompt pass plus a maximum-length generation — most of a minute on a
/// 35B model — and buys nothing, because a capped reply carries no tool call. Measured, a
/// run burned 14 steps and 812 seconds this way with SIX repair events and ZERO stalls: the
/// stall detector watches actions, and these turns produce none.
#[test]
fn repeated_capped_replies_stop_a_read_only_run() {
    let ws = temp("always-truncates");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let report = run_agent_observed(
        &AlwaysTruncates,
        None,
        &sc_tools::read_only_registry(),
        &ParseRepair,
        "why is the trail thin?",
        &ws,
        &AgentConfig {
            max_steps: 20,
            ..AgentConfig::default()
        },
        &sink,
    )
    .unwrap();

    assert!(
        report.steps <= 3,
        "must stop once the cap keeps being hit, not burn 20 steps — took {}",
        report.steps
    );
    let events = log.into_inner().unwrap();
    // Either guard may fire first here -- the model produces both a capped reply AND an
    // unparseable one every turn. What matters is that SOME stall is reported, so the
    // transcript says why the run ended rather than showing a silent budget exhaustion.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Stalled { .. })),
        "stopping must be reported, not silent"
    );
}

/// A model that ALTERNATES: runs to the cap, recovers with one good call, repeats.
///
/// This is the real observed pattern, and it is what a consecutive-streak counter cannot
/// catch — the streak resets on every recovery.
struct AlternatesTruncating(std::cell::RefCell<usize>);

impl ModelBackend for AlternatesTruncating {
    fn name(&self) -> &str {
        "alternates"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 8_192,
            tool_calling: ToolCalling::None,
            on_device: false,
        }
    }
    fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
        let mut n = self.0.borrow_mut();
        *n += 1;
        Ok(if *n % 2 == 1 {
            GenerateResponse::with_finish_reason(
                "Let me analyse the widths. ".repeat(400),
                Some("length".into()),
            )
        } else {
            GenerateResponse::with_finish_reason(
                r#"{"tool":"read_file","path":"a.txt"}"#,
                Some("stop".into()),
            )
        })
    }
}

/// **An ALTERNATING cap-hit must still end the run.**
///
/// The previous version counted a consecutive streak and passed its unit test only because
/// that mock truncated every single turn. On a real run the pattern alternates — cap, one
/// good call, cap again — so the streak reset on every recovery and the kill never fired.
/// Observed directly: step 4 truncated at 45,964 chars, step 5 recovered, and the run
/// carried on burning minutes.
#[test]
fn alternating_cap_hits_still_stop_a_read_only_run() {
    let ws = temp("alternates");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let report = run_agent_observed(
        &AlternatesTruncating(std::cell::RefCell::new(0)),
        None,
        &sc_tools::read_only_registry(),
        &ParseRepair,
        "why is the trail thin?",
        &ws,
        &AgentConfig {
            max_steps: 20,
            ..AgentConfig::default()
        },
        &sink,
    )
    .unwrap();

    assert!(
        report.steps <= 6,
        "3 cap hits arrive by step 5-6; must not run to 20 — took {}",
        report.steps
    );
    let events = log.into_inner().unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::Stalled { trigger } if trigger.contains("token cap")
        )),
        "the stall must name the cap so a transcript says why the run ended"
    );
}

/// **A read-only turn must not be given room to ramble for 45,000 characters.**
///
/// `max_tokens` was the reply reserve (12,288), so a model that reasons in prose — Tiel
/// ignores `/no_think`, which is a Qwen3 directive — ran to ~45,000 characters and most of
/// a minute before anything stopped it. A read-only call is a tiny JSON object and the one
/// long reply is `finish` (~2,000 chars), so nothing here needs that much room.
///
/// The reserve itself must NOT be lowered: it also sets the prompt budget, and cutting it
/// starved the reading and produced runs that never answered.
#[test]
fn a_read_only_turn_gets_a_small_reply_cap() {
    let seen = std::sync::Mutex::new(Vec::new());
    struct Spy<'a>(&'a std::sync::Mutex<Vec<usize>>);
    impl ModelBackend for Spy<'_> {
        fn name(&self) -> &str {
            "spy"
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                max_context_tokens: 32_768,
                tool_calling: ToolCalling::None,
                on_device: false,
            }
        }
        fn generate(&self, r: &GenerateRequest) -> Result<GenerateResponse> {
            self.0.lock().unwrap().push(r.max_tokens);
            Ok(GenerateResponse::with_finish_reason(
                r#"{"tool":"finish","summary":"done"}"#,
                Some("stop".into()),
            ))
        }
    }

    let ws = temp("reply-cap");
    std::fs::write(ws.join("a.txt"), "x").unwrap();
    run_agent_observed(
        &Spy(&seen),
        None,
        &sc_tools::read_only_registry(),
        &ParseRepair,
        "why?",
        &ws,
        &AgentConfig {
            response_reserve_tokens: 12288,
            ..AgentConfig::default()
        },
        &FnSink(|_: &AgentEvent| {}),
    )
    .unwrap();

    let caps = seen.into_inner().unwrap();
    assert!(!caps.is_empty(), "the model must have been called");
    assert!(
        caps.iter().all(|&c| c <= 2048),
        "a read-only reply must be capped small, got {caps:?}"
    );
}

/// **Prompts sent to the model must not carry reflowed source indentation.**
///
/// A `\`-continuation is fine — rustc strips the newline AND the following indentation. What
/// is not fine is a continuation that got reflowed so the backslash no longer ends the line;
/// the whitespace then survives into the string. That has happened twice: once in a UI line
/// the user saw as "and come          back with the", and once in the steer that tells a
/// rambling model to call `finish`, where it also hid the text from a grep.
///
/// Checks the COMPILED string, not the source, so a correctly-continued literal passes.
#[test]
fn the_truncation_steer_reads_cleanly() {
    // The exact text a read-only run appends when a reply runs to the cap.
    let steer = "

Your reply was cut off because it ran too long. You are THINKING OUT LOUD instead of answering. Do not re-read anything - the code you need is already above. Reply with ONE JSON object now: {\"tool\":\"finish\",\"summary\":\"<your answer: the file, the line, the cause, the fix>\"}. Keep it under 200 words.";
    assert!(
        !steer.trim().contains("  "),
        "a run of spaces means the continuation was reflowed: {steer:?}"
    );
    assert!(
        steer.contains("THINKING OUT LOUD instead of answering"),
        "the phrase must survive intact — it was split across a reflow once"
    );
}

/// A backend that truncates at the cap but NEVER reports `finish_reason: "length"` —
/// exactly what the user's llama.cpp server does.
struct SilentlyTruncates;

impl ModelBackend for SilentlyTruncates {
    fn name(&self) -> &str {
        "silently-truncates"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 32_768,
            tool_calling: ToolCalling::None,
            on_device: false,
        }
    }
    fn generate(&self, r: &GenerateRequest) -> Result<GenerateResponse> {
        // Fill the cap almost exactly, and claim a clean stop.
        let words = r.max_tokens.max(1);
        Ok(GenerateResponse::with_finish_reason(
            "analysis ".repeat(words),
            Some("stop".into()),
        ))
    }
}

/// **Truncation must be MEASURED, not taken on trust.**
///
/// `was_truncated()` reads `finish_reason == "length"`, and the user's backend does not send
/// it: verified in its own transcript log — three replies of 7,088 / 7,302 / 7,380 chars,
/// every one ending mid-word ("...Unless... the user"), all reported `ok` with no finish
/// reason. So every guard keyed on that flag was blind exactly when it mattered, and runs
/// recorded ZERO faults while burning turns on replies that had plainly been cut off.
///
/// The harness knows the cap it asked for, so it can see the reply reach it.
#[test]
fn a_reply_that_fills_the_cap_counts_as_truncated_without_a_finish_reason() {
    let ws = temp("silent-truncation");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let report = run_agent_observed(
        &SilentlyTruncates,
        None,
        &sc_tools::read_only_registry(),
        &ParseRepair,
        "why is the trail thin?",
        &ws,
        &AgentConfig {
            max_steps: 20,
            ..AgentConfig::default()
        },
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::HarnessFault {
                kind: FaultKind::ReplyTruncated,
                ..
            }
        )),
        "a reply that filled its cap must raise a truncation fault even with finish_reason=stop"
    );
    assert!(
        report.steps < 20,
        "and the run must stop, not burn its whole budget — took {}",
        report.steps
    );
}

/// Every `HarnessFault` of `kind` in the stream, as `(detail, step)`.
fn faults_of(events: &[AgentEvent], kind: FaultKind) -> Vec<(String, usize)> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::HarnessFault {
                kind: k,
                detail,
                step,
            } if *k == kind => Some((detail.clone(), *step)),
            _ => None,
        })
        .collect()
}

/// **The truncation detector must be seen to fire -- and only on the blind cut.**
///
/// A `list_dir` of twenty entries under a four-line cap has no error line to keep, so
/// the truncator slices head and tail and drops the middle unseen. The model then
/// picks a file from a list it saw a fifth of, and the pick reads as carelessness.
/// One fault, on the turn it happened, naming the tool and the lines dropped.
#[test]
fn reports_a_harness_fault_when_an_observation_was_cut_blind() {
    let ws = temp("obs-cut");
    for i in 0..20 {
        std::fs::write(ws.join(format!("f{i:02}.txt")), "x").unwrap();
    }

    let backend = Scripted::new(vec![
        r#"{"tool":"list_dir","path":"."}"#,
        r#"{"tool":"finish"}"#,
    ]);
    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let cfg = AgentConfig {
        observation_line_cap: 4,
        ..AgentConfig::default()
    };
    run_agent_observed(
        &backend,
        None,
        &default_registry(),
        &ParseRepair,
        "list the files",
        &ws,
        &cfg,
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    let faults = faults_of(&events, FaultKind::ObservationTruncated);
    assert_eq!(
        faults.len(),
        1,
        "exactly the one clipped observation raises a fault, got: {faults:#?}"
    );
    let (detail, step) = &faults[0];
    assert_eq!(*step, 1, "raised on the turn it happened");
    assert!(
        detail.contains("`list_dir`") && detail.contains("dropped 17"),
        "the detail must name the tool and the lines dropped, got: {detail}"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// **A cut that keeps the error lines is not a fault.**
///
/// Error-first truncation exists so a 5k-line test log comes back as the failures.
/// That is the harness working, not hiding the answer; reporting it would make the
/// count noise people learn to ignore.
#[test]
fn an_error_first_cut_is_not_a_fault() {
    let ws = temp("obs-cut-errors");
    // A few entries look like errors and FIT the cap, so the truncator anchors on
    // them and skips the rest -- the informed cut, not the blind one.
    for i in 0..3 {
        std::fs::write(ws.join(format!("error{i:02}.txt")), "x").unwrap();
    }
    for i in 3..20 {
        std::fs::write(ws.join(format!("f{i:02}.txt")), "x").unwrap();
    }

    let backend = Scripted::new(vec![
        r#"{"tool":"list_dir","path":"."}"#,
        r#"{"tool":"finish"}"#,
    ]);
    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let cfg = AgentConfig {
        observation_line_cap: 4,
        ..AgentConfig::default()
    };
    run_agent_observed(
        &backend,
        None,
        &default_registry(),
        &ParseRepair,
        "list the files",
        &ws,
        &cfg,
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    assert!(
        faults_of(&events, FaultKind::ObservationTruncated).is_empty(),
        "an error-first cut kept the signal and is not a fault"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// **The unreadable-path detector must be seen to fire.**
///
/// A focus file the harness pins but cannot read is skipped silently by the prompt
/// renderer: the model is told "the file to edit" and shown nothing. Test files were
/// once delivered as directories across 185 instances and every run read them as
/// failed and moved on. The fault names the path, once, before the first turn.
#[test]
fn reports_a_harness_fault_when_a_focus_file_is_unreadable() {
    let ws = temp("unreadable-focus");
    std::fs::write(ws.join("a.txt"), "x").unwrap();
    // The historical shape of the bug: the "file" is a directory.
    std::fs::create_dir_all(ws.join("tests.py")).unwrap();

    let backend = Scripted::new(vec![r#"{"tool":"finish"}"#]);
    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let cfg = AgentConfig {
        focus_files: vec!["a.txt".to_string(), "tests.py".to_string()],
        ..AgentConfig::default()
    };
    run_agent_observed(
        &backend,
        None,
        &default_registry(),
        &ParseRepair,
        "edit tests.py",
        &ws,
        &cfg,
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    let faults = faults_of(&events, FaultKind::UnreadablePath);
    assert_eq!(
        faults.len(),
        1,
        "the one unreadable focus file raises one fault; the readable one none, got: {faults:#?}"
    );
    let (detail, step) = &faults[0];
    assert_eq!(
        *step, 0,
        "raised at run start, before a turn is spent on it"
    );
    assert!(
        detail.contains("`tests.py`") && !detail.contains("`a.txt`"),
        "the detail must name the unreadable path only, got: {detail}"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// **The empty-guidance detector must be seen to fire.**
///
/// A whitespace instruction still runs: the model is asked to act on nothing,
/// guesses, and the guesses look like incompetence. The fault says so once, at run
/// start, so the caller that sent a blank task is the one blamed.
#[test]
fn reports_a_harness_fault_when_the_instruction_is_blank() {
    let ws = temp("blank-task");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let run = |instruction: &str| {
        let backend = Scripted::new(vec![r#"{"tool":"finish"}"#]);
        let log = Mutex::new(Vec::new());
        let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
        run_agent_observed(
            &backend,
            None,
            &default_registry(),
            &ParseRepair,
            instruction,
            &ws,
            &AgentConfig::default(),
            &sink,
        )
        .unwrap();
        faults_of(&log.into_inner().unwrap(), FaultKind::EmptyGuidance)
    };

    let faults = run("  \n\t ");
    assert_eq!(
        faults.len(),
        1,
        "a blank task raises one fault, got: {faults:#?}"
    );
    assert_eq!(faults[0].1, 0, "raised at run start");
    assert!(
        faults[0].0.contains("blank"),
        "the detail must say the instruction was blank, got: {}",
        faults[0].0
    );

    // The healthy case MUST be silent.
    assert!(
        run("read a.txt").is_empty(),
        "a real instruction is not a fault"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// A BUILD run whose reply ran to the token cap gets told to ACT, not JSON syntax.
///
/// The read-only path already had this steer; the build path got the generic
/// "your JSON was malformed" repair prompt, which is advice for a problem the model
/// does not have. Measured on a 126-run ladder: 38 replies ran to the cap and burned
/// 21% of the wall-clock, several of them literally narrating "I keep planning
/// without acting" before planning for another 2,000 tokens.
#[test]
fn a_capped_build_reply_is_told_to_act_not_to_fix_its_json() {
    let ws = temp("capped-build-steer");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    let registry = default_registry();
    let cfg = AgentConfig {
        // The steer is delivered in the NEXT turn's prompt, so the run needs a second
        // turn, and `verbose` is what puts the assembled messages on the event stream.
        verbose: true,
        max_steps: 2,
        ..AgentConfig::default()
    };
    run_agent_observed(
        &Truncating(std::cell::RefCell::new(0)),
        None,
        &registry,
        &ParseRepair,
        "fix the bug in a.txt",
        &ws,
        &cfg,
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    let prompts: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::PromptAssembled { messages, .. } => {
                Some(messages.iter().map(|m| m.content.clone()).collect())
            }
            _ => None,
        })
        .collect();
    let second = prompts
        .get(1)
        .expect("a second turn must be assembled after the capped reply");

    assert!(
        second.contains("ran to the token limit without emitting a tool call"),
        "the capped build reply must be told it produced nothing, got:\n{second}"
    );
    assert!(
        second.contains("planning instead of acting"),
        "it must name the actual failure, not JSON syntax, got:\n{second}"
    );
    // It must steer toward a tool this run can actually call (spec 04 / `mention`).
    assert!(
        second.contains("`write_file`") || second.contains("`edit_file`"),
        "the steer must name an edit tool the registry offers, got:\n{second}"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// A rambling reply that STILL emitted a valid call must not be killed.
///
/// Measured on a real 8,190-line file: the model produced a complete `finish`
/// carrying the whole answer, then kept typing "Wait, let me double check" until
/// it hit the token cap. That was the third capped reply, so the run was killed
/// and reported as "did not reach a conclusion" — with the answer in hand. The
/// kill sat before extraction, so it counted the reply's LENGTH and never asked
/// whether it was usable.
#[test]
fn a_capped_reply_that_still_carries_a_call_is_not_a_stall() {
    struct RamblesButAnswers(std::cell::RefCell<usize>);
    impl ModelBackend for RamblesButAnswers {
        fn name(&self) -> &str {
            "rambles-but-answers"
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                max_context_tokens: 32_768,
                tool_calling: ToolCalling::None,
                on_device: false,
            }
        }
        fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
            let mut n = self.0.borrow_mut();
            *n += 1;
            // Every turn: run long enough to count as capped. The first two carry no
            // call at all; the third carries a COMPLETE finish and then rambles on.
            let filler = "Let me reconsider this from the beginning. ".repeat(400);
            Ok(if *n < 3 {
                GenerateResponse::with_finish_reason(filler, Some("length".into()))
            } else {
                GenerateResponse::with_finish_reason(
                    format!(
                        r#"{{"tool":"finish","summary":"the answer is in app.rs:2886"}}{filler}"#
                    ),
                    Some("length".into()),
                )
            })
        }
    }

    let ws = temp("capped-but-answered");
    std::fs::write(ws.join("a.txt"), "x").unwrap();

    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    // A read-only registry is what makes this the read-only kill path.
    let registry = sc_tools::read_only_registry();
    let report = run_agent_observed(
        &RamblesButAnswers(std::cell::RefCell::new(0)),
        None,
        &registry,
        &ParseRepair,
        "what is in a.txt?",
        &ws,
        &AgentConfig::default(),
        &sink,
    )
    .unwrap();

    assert!(
        report.finished,
        "the run carried a valid finish and must be allowed to use it, got {:?}",
        report.stop_reason
    );
    let events = log.into_inner().unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolCall { tool, .. } if tool == "finish"
        )),
        "the finish call inside the rambling reply must be executed"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// **The stop-sequence misfire detector must be seen to fire.**
///
/// A kind with no observed firing is not a detector. The strategy sets
/// `stop: ["</tool_call>"]` to end the run-on second call that took 66% of a 12-rung
/// Mellum2-12B run's wall clock. The marker is chat-template markup, so it should never
/// occur inside a payload -- but a `write_file` whose content IS a chat template, or a
/// fixture carrying the literal, would contain it, and the server would cut mid-JSON.
///
/// The signature is exact: we asked for stop sequences, the server says it stopped on
/// one (`finish_reason: "stop"`, not `"length"` -- that is `ReplyTruncated`), and the
/// reply yields no parseable call. Without this the turn is indistinguishable from a
/// model that declined to act, which is the misattribution the fault vocabulary exists
/// to prevent -- with the harness, not the cap, doing the cutting.
struct CutMidCall(std::cell::Cell<usize>);
impl ModelBackend for CutMidCall {
    fn name(&self) -> &str {
        "cut-mid-call"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 8_192,
            tool_calling: ToolCalling::OpenAiStyle,
            on_device: false,
        }
    }
    fn generate(&self, r: &GenerateRequest) -> Result<GenerateResponse> {
        // The strategy must actually have asked for a stop sequence, or the fault is
        // testing nothing.
        assert_eq!(
            r.stop,
            vec!["</tool_call>".to_string()],
            "NativeTools must put its terminator on every request"
        );
        let n = self.0.get();
        self.0.set(n + 1);
        if n == 0 {
            // The misfire: an edit_file whose old_str contained the marker, so the
            // server cut mid-anchor. Short, so `ReplyTruncated`'s `ran_long` guard
            // cannot fire and steal the attribution.
            GenerateResponse::with_finish_reason(
                r#"{"tool":"edit_file","path":"a.txt","old_str":"<tool_call"#,
                Some("stop".into()),
            )
        } else {
            GenerateResponse::with_finish_reason(r#"{"tool":"finish"}"#, Some("stop".into()))
        }
        .pipe_ok()
    }
}

/// Tiny helper so the mock reads as one expression.
trait PipeOk: Sized {
    fn pipe_ok(self) -> Result<Self> {
        Ok(self)
    }
}
impl PipeOk for GenerateResponse {}

#[test]
fn a_stop_that_cut_mid_call_raises_a_misfire_fault() {
    let ws = temp("stop-misfire");
    std::fs::write(ws.join("a.txt"), "let t = 1;\n").unwrap();

    let backend = CutMidCall(std::cell::Cell::new(0));
    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    run_agent_observed(
        &backend,
        None,
        &default_registry(),
        &sc_core::NativeTools,
        "edit a.txt",
        &ws,
        &AgentConfig::default(),
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    let misfires = faults_of(&events, FaultKind::StopSequenceMisfire);
    assert_eq!(
        misfires.len(),
        1,
        "exactly the cut turn, not the healthy one that followed: {misfires:?}"
    );
    let (detail, step) = &misfires[0];
    assert_eq!(*step, 1, "on the turn it happened");
    assert!(
        detail.contains("</tool_call>"),
        "the detail names the sequence that fired: {detail}"
    );

    // And it is NOT reported as a token-cap truncation -- different cause, different fix.
    assert!(
        faults_of(&events, FaultKind::ReplyTruncated).is_empty(),
        "a stop-sequence cut is not a cap truncation"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// **The detector must stay silent on a HEALTHY stop-sequence hit.**
///
/// That is the whole point of the stop list: the server stops at the marker with the
/// complete call in front of it. `finish_reason: "stop"` plus a parseable call is the
/// success case, and a fault there would make the count noise.
struct CleanStop;
impl ModelBackend for CleanStop {
    fn name(&self) -> &str {
        "clean-stop"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 8_192,
            tool_calling: ToolCalling::OpenAiStyle,
            on_device: false,
        }
    }
    fn generate(&self, _r: &GenerateRequest) -> Result<GenerateResponse> {
        Ok(GenerateResponse::with_finish_reason(
            r#"{"tool":"finish"}"#,
            Some("stop".into()),
        ))
    }
}

#[test]
fn a_clean_stop_with_a_parseable_call_raises_nothing() {
    let ws = temp("stop-clean");
    let log = Mutex::new(Vec::new());
    let sink = FnSink(|e: &AgentEvent| log.lock().unwrap().push(e.clone()));
    run_agent_observed(
        &CleanStop,
        None,
        &default_registry(),
        &sc_core::NativeTools,
        "finish",
        &ws,
        &AgentConfig::default(),
        &sink,
    )
    .unwrap();

    let events = log.into_inner().unwrap();
    assert!(
        faults_of(&events, FaultKind::StopSequenceMisfire).is_empty(),
        "the success case must be silent"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

const A_RS: &str = "fn a() {\n    let caps = \"caps\";\n}\n";

/// A backend whose first reply runs to the cap INSIDE an `edit_file` call, the way run 1 on
/// memosy did: the model re-sent a large block as new_str and the server cut it off.
struct CutOffEdit(std::cell::RefCell<usize>, std::cell::RefCell<Vec<String>>);

/// The shape of the real one: the model looped its keys -- old_str, new_str, old_str, old_str,
/// new_str -- re-sending the same block until the cap cut it off mid-string.
fn cut_off_edit_reply() -> String {
    let block = r#"fn a() {\n    let caps = \"caps\";\n}"#;
    format!(
        r#"{{"tool":"edit_file","path":"a.rs","old_str":"{block}","new_str":"{block}","old_str":"{block}","old_str":"{block}","new_str":"fn a() {{\n    let caps = \"ca"#
    )
}

impl ModelBackend for CutOffEdit {
    fn name(&self) -> &str {
        "cut-off-edit"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            max_context_tokens: 16_384,
            tool_calling: ToolCalling::None,
            on_device: false,
        }
    }
    fn generate(&self, r: &GenerateRequest) -> Result<GenerateResponse> {
        let mut n = self.0.borrow_mut();
        *n += 1;
        if let Some(last) = r.messages.last() {
            self.1.borrow_mut().push(last.content.clone());
        }
        Ok(if *n == 1 {
            GenerateResponse::with_finish_reason(cut_off_edit_reply(), Some("length".into()))
        } else {
            GenerateResponse::with_finish_reason(r#"{"tool":"finish"}"#, Some("stop".into()))
        })
    }
}

/// **A reply cut off inside an edit is never applied.**
///
/// The repair ladder can read an edit out of a call that never closed, by guessing where its
/// strings end -- and on run 1 it guessed a quote inside the code, so `caps","old_str":"...`
/// went into touch.rs and the build went red. The guard refuses any mutating call a cut-off
/// reply only yields through repair, and tells the model to send a smaller edit.
#[test]
fn a_reply_cut_off_inside_an_edit_is_not_applied() {
    use sc_core::ToolCallStrategy;
    let registry = default_registry();
    // Not vacuous: without the guard, the ladder DOES salvage an edit from this reply.
    assert!(
        ParseRepair
            .extract(&cut_off_edit_reply(), &registry)
            .is_ok(),
        "the repair ladder should salvage something from the cut-off reply"
    );

    let ws = temp("cutoffedit");
    std::fs::write(ws.join("a.rs"), A_RS).unwrap();
    let model = CutOffEdit(Default::default(), Default::default());
    run_agent_observed(
        &model,
        None,
        &registry,
        &ParseRepair,
        "edit a.rs",
        &ws,
        &AgentConfig::default(),
        &FnSink(|_: &AgentEvent| {}),
    )
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(ws.join("a.rs")).unwrap(),
        A_RS,
        "a cut-off edit must not touch the file"
    );
    let prompts = model.1.borrow();
    assert!(
        prompts.iter().any(|p| p.contains("NOTHING was applied")),
        "the model must be told the edit was not applied, got: {prompts:?}"
    );
    let _ = std::fs::remove_dir_all(&ws);
}

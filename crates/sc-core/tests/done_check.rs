//! The done-check at `finish` (spec 11 — "Green must be EARNED").
//!
//! A run that started green learns nothing about the task from a green suite. An edit run
//! asked for motion renamed a string, saw green, called `finish`, and was reported done. With
//! `check_done` on, `finish` there asks a judge — here the advisor slot, scripted — whether
//! the change does what was asked, and a NOT DONE sends the model back to work.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use sc_core::{run_agent_recovering, AgentConfig, AgentReport, ParseRepair};
use sc_model::{
    Capabilities, GenerateRequest, GenerateResponse, MockBackend, ModelBackend, ToolCalling,
};
use sc_proto::Result;
use sc_tools::{default_registry, PermissionPolicy};

/// Replays one tool call per turn; `finish` once the script runs out. Records every prompt,
/// so a test can read what the harness told the model.
struct Scripted {
    turns: RefCell<Vec<String>>,
    seen: RefCell<Vec<String>>,
}
impl Scripted {
    fn new(turns: Vec<&str>) -> Self {
        Scripted {
            turns: RefCell::new(turns.into_iter().map(String::from).collect()),
            seen: RefCell::new(Vec::new()),
        }
    }
    fn saw(&self, needle: &str) -> bool {
        self.seen.borrow().iter().any(|p| p.contains(needle))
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
    fn generate(&self, r: &GenerateRequest) -> Result<GenerateResponse> {
        let prompt: String = r.messages.iter().map(|m| m.content.as_str()).collect();
        self.seen.borrow_mut().push(prompt);
        let mut s = self.turns.borrow_mut();
        let content = if s.is_empty() {
            r#"{"tool":"finish"}"#.to_string()
        } else {
            s.remove(0)
        };
        Ok(GenerateResponse::new(content))
    }
}

fn green_repo() -> PathBuf {
    // A counter, not the clock: two tests starting together read the same nanos on Windows,
    // shared one directory, and the first to finish deleted it from under the other.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let ws = std::env::temp_dir().join(format!(
        "sc-core-done-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("impl.sh"),
        "is_even() { [ $(( $1 % 2 )) -eq 0 ]; }\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("test.sh"),
        ". ./impl.sh\nis_even 4 || exit 1\nexit 0\n",
    )
    .unwrap();
    ws
}

fn checked() -> AgentConfig {
    AgentConfig {
        verify_command: Some("sh test.sh".to_string()),
        permission: PermissionPolicy::with_frozen(vec!["test.sh".to_string()]),
        check_done: true,
        max_steps: 8,
        ..Default::default()
    }
}

fn run(model: &Scripted, judge: &dyn ModelBackend, ws: &Path, cfg: &AgentConfig) -> AgentReport {
    run_agent_recovering(
        model,
        Some(judge),
        &default_registry(),
        &ParseRepair,
        "Add an is_odd function.",
        ws,
        cfg,
    )
    .unwrap()
}

const READ_IMPL: &str = r#"{"tool":"read_file","path":"impl.sh"}"#;
const READ_TEST: &str = r#"{"tool":"read_file","path":"test.sh"}"#;
const ODD: &str =
    r#"{"tool":"create_file","path":"odd.sh","content":"is_odd() { ! is_even \"$1\"; }\n"}"#;
const FINISH: &str = r#"{"tool":"finish"}"#;

#[test]
fn a_judged_not_done_sends_the_model_back_and_a_done_lets_it_finish() {
    let ws = green_repo();
    let model = Scripted::new(vec![ODD, FINISH, ODD, FINISH]);
    let judge = MockBackend::new([
        "It adds a file.\nNOT DONE: is_odd is never sourced.",
        "DONE",
    ]);

    let report = run(&model, &judge, &ws, &checked());

    assert!(report.finished, "stopped {:?}", report.stop_reason);
    assert_eq!(judge.remaining(), 0, "the judge was asked at both finishes");
    assert!(
        model.saw("is_odd is never sourced"),
        "the model is told what the judge found missing"
    );
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn a_finish_with_nothing_changed_is_refused_without_asking_the_judge() {
    let ws = green_repo();
    let model = Scripted::new(vec![FINISH, ODD, FINISH]);
    let judge = MockBackend::new(["DONE"]);

    let report = run(&model, &judge, &ws, &checked());

    assert!(report.finished, "stopped {:?}", report.stop_reason);
    assert!(model.saw("you have not changed anything"));
    assert_eq!(
        judge.remaining(),
        0,
        "asked once: at the finish after the edit"
    );
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn a_judge_that_always_says_no_cannot_hold_the_run_hostage() {
    let ws = green_repo();
    let model = Scripted::new(vec![ODD, FINISH, READ_IMPL, FINISH, READ_TEST, FINISH]);
    let judge = MockBackend::new(["NOT DONE: a", "NOT DONE: b", "NOT DONE: c"]);

    let report = run(&model, &judge, &ws, &checked());

    assert!(
        report.finished,
        "the third finish is honoured: {:?}",
        report.stop_reason
    );
    assert_eq!(
        judge.remaining(),
        1,
        "the judge is not asked past the limit"
    );
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn a_judge_that_errors_lets_the_finish_through() {
    let ws = green_repo();
    let model = Scripted::new(vec![ODD, FINISH]);
    let judge = MockBackend::new(Vec::<String>::new());

    let report = run(&model, &judge, &ws, &checked());

    assert!(report.finished, "stopped {:?}", report.stop_reason);
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn without_check_done_a_finish_is_never_judged() {
    let ws = green_repo();
    let model = Scripted::new(vec![ODD, FINISH]);
    let judge = MockBackend::new(["NOT DONE: would refuse"]);
    let cfg = AgentConfig {
        check_done: false,
        ..checked()
    };

    let report = run(&model, &judge, &ws, &cfg);

    assert!(report.finished);
    assert_eq!(judge.remaining(), 1, "no judge without check_done");
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn a_let_through_finish_still_says_what_the_judge_said() {
    // A judge that passed a fake jiggle left no trace in the feed, and one that errored would
    // look the same. Both now raise a "finish check" advice.
    let ws = green_repo();
    let model = Scripted::new(vec![ODD, FINISH]);
    let judge = MockBackend::new(Vec::<String>::new());
    let log = std::sync::Mutex::new(Vec::new());
    let sink = sc_core::FnSink(|e: &sc_core::AgentEvent| log.lock().unwrap().push(e.clone()));

    let report = sc_core::run_agent_observed(
        &model,
        Some(&judge),
        &default_registry(),
        &ParseRepair,
        "Add an is_odd function.",
        &ws,
        &checked(),
        &sink,
    )
    .unwrap();

    assert!(report.finished, "stopped {:?}", report.stop_reason);
    let checks: Vec<String> = log
        .into_inner()
        .unwrap()
        .into_iter()
        .filter_map(|e| match e {
            sc_core::AgentEvent::Advice { trigger, advice } if trigger == "finish check" => {
                Some(advice)
            }
            _ => None,
        })
        .collect();
    assert_eq!(checks.len(), 1, "one visible verdict: {checks:?}");
    assert!(checks[0].contains("no verdict"), "got {checks:?}");
    let _ = std::fs::remove_dir_all(&ws);
}

//! `smart-coder agent --json` — the headless, multi-turn, scriptable twin of
//! [`super::agent::run_agent_cmd`]: same resumable session (same log, same
//! folded-summary resume), but driven over stdin/stdout NDJSON instead of the
//! TUI, so another process can hold the conversation open and push one task
//! after another without re-spawning the binary.
//!
//! **In:** one JSON object per stdin line —
//! `{"type":"prompt","message":"<text>"}` (the next task; queued, latest wins,
//! if one arrives while a turn is running) or `{"type":"abort"}` (cancel the
//! in-flight turn at its next turn boundary, and drop anything queued). EOF
//! closes the loop after the current turn (if any) finishes. Anything else —
//! invalid JSON, an unrecognized shape — is silently ignored.
//!
//! **Out:** the same [`sc_core::AgentEvent`] NDJSON stream `run --json` emits
//! (`sc_core::run_agent_observed`, teed to stdout + the session log), plus this
//! loop's own `ChatMessage{role:"you"}` before a turn and `ChatMessage{role:
//! "agent"}` after — the latter is the per-turn "settled" signal a consumer
//! waits for, and is emitted exactly once per turn even when preflight or the
//! run itself fails.
//!
//! No Memosy hook posts here (unlike [`super::agent`]'s TUI loop): the consumer
//! reading stdout owns all state, so there is nothing else to notify.

use std::io::{self, BufRead};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use sc_cli::Cli;
use sc_core::{AgentEvent, EventSink, StopReason};
use sc_model::ModelBackend;

use super::agent_common::{evict_oldest_lines, parse_chat_turns, push_turn};
use super::common::workspace;

/// Same cap `agent.rs` uses for the resumed-conversation summary folded into
/// every turn's prompt.
const SUMMARY_CAP: usize = 4000;

/// One decoded stdin line, or `None` for anything this protocol doesn't
/// recognize (blank, invalid JSON, an unknown/malformed shape) — all of which
/// are silently ignored rather than crashing the loop.
#[derive(Debug, PartialEq, Eq)]
enum StdinMsg {
    Prompt(String),
    Abort,
}

/// Decode one stdin line per the `agent --json` protocol. Pure — no I/O — so
/// it's unit-testable on its own; the stdin-reading thread is just this
/// function called in a loop over real lines.
fn parse_stdin_line(line: &str) -> Option<StdinMsg> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    match v.get("type").and_then(|t| t.as_str()) {
        Some("prompt") => v
            .get("message")
            .and_then(|m| m.as_str())
            .map(|m| StdinMsg::Prompt(m.to_string())),
        Some("abort") => Some(StdinMsg::Abort),
        // An unrecognized (or missing) "type" — ignore rather than error, per
        // spec: a line that doesn't match either shape is silently dropped.
        _ => None,
    }
}

/// `smart-coder agent --json [task]`.
pub fn run_agent_rpc_cmd(cli: &Cli, task: Option<String>) -> ExitCode {
    let Some(ws) = workspace() else {
        return ExitCode::FAILURE;
    };

    let (log_path, session_id) = super::agent_common::resolve_session(&ws, cli);

    // Resume, exactly like the TUI loop — except the note goes to STDERR: stdout
    // must stay pure NDJSON for a consumer parsing the event stream.
    let mut summary = String::new();
    if let Ok(text) = std::fs::read_to_string(&log_path) {
        let turns = parse_chat_turns(&text);
        if !turns.is_empty() {
            for t in &turns {
                push_turn(&mut summary, t);
            }
            summary = evict_oldest_lines(summary, SUMMARY_CAP);
            eprintln!(
                "Resumed session {session_id}: {} earlier task(s).",
                turns.len()
            );
        }
    }

    // stdout: the machine-readable NDJSON stream, reused across every turn.
    let stdout_sink = sc_core::JsonLinesSink::new(io::stdout().lock());

    // log file: the SAME stream, persisted for `replay` — opened once in APPEND
    // mode (not `open_log`'s truncating `File::create`) so turn N+1 doesn't wipe
    // turn N, and so resuming an existing session's log keeps its earlier turns.
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok();
    let log_sink = log_file.map(sc_core::JsonLinesSink::new);

    let mut sinks: Vec<&dyn EventSink> = vec![&stdout_sink];
    if let Some(ref s) = log_sink {
        sinks.push(s);
    }
    let tee = sc_core::TeeSink::new(sinks);

    // Protocol in. A single-slot mailbox (not a backlog): a prompt that arrives
    // while a turn is running overwrites whatever was queued before it — "a
    // human sending several follow-ups in a row only means the last one".
    let queued: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    // The ACTIVE turn's cancel flag, while one is running; `None` when idle. A
    // fresh `AtomicBool` is swapped in at the start of every turn (see below), so
    // this is an indirection the stdin thread can reach regardless of which
    // turn's flag is current.
    let current_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
    let eof = Arc::new(AtomicBool::new(false));
    // Wakes the main loop's idle wait the moment any of the above changes —
    // the loop re-reads the shared state itself rather than trusting the
    // wake-up's payload, so a spurious or doubled wake is harmless.
    let (wake_tx, wake_rx) = mpsc::channel::<()>();

    {
        let queued = queued.clone();
        let current_cancel = current_cancel.clone();
        let eof = eof.clone();
        let wake_tx = wake_tx.clone();
        thread::spawn(move || {
            let stdin = io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                match parse_stdin_line(&line) {
                    Some(StdinMsg::Prompt(message)) => {
                        *queued.lock().unwrap() = Some(message);
                    }
                    Some(StdinMsg::Abort) => {
                        // Drop anything queued, and cancel the in-flight turn, if any.
                        *queued.lock().unwrap() = None;
                        if let Some(flag) = current_cancel.lock().unwrap().as_ref() {
                            flag.store(true, Ordering::SeqCst);
                        }
                    }
                    None => {}
                }
                let _ = wake_tx.send(());
            }
            // EOF: no more input is coming, but stdout may still be read —
            // "send a prompt, close stdin, read the reply" is a normal
            // one-shot script, not an abandoned consumer. Leave `queued`
            // alone: the main loop already dequeues before checking `eof`
            // (see below), so a prompt that arrived just before EOF still
            // gets its turn; only an empty queue ends the loop.
            eof.store(true, Ordering::SeqCst);
            let _ = wake_tx.send(());
        });
    }

    let mut next_task = task;

    loop {
        let instruction = match next_task.take().filter(|t| !t.trim().is_empty()) {
            Some(t) => t,
            None => {
                // IMPORTANT: dequeue into an owned local *before* matching on it.
                // `match queued.lock().unwrap().take() { ... }` would keep the
                // `MutexGuard` temporary alive for the whole match expression (a
                // classic Rust footgun) -- including the `None` arm's blocking
                // `wake_rx.recv()` below, which would hold the `queued` lock
                // while waiting to be woken. The stdin thread can only wake us
                // by locking `queued` first, so that held lock deadlocks the
                // whole loop before the first prompt is ever dequeued.
                let dequeued = queued.lock().unwrap().take();
                match dequeued {
                    Some(t) => t,
                    None => {
                        if eof.load(Ordering::SeqCst) {
                            return ExitCode::SUCCESS;
                        }
                        // Block for the next state change, then loop back around
                        // to re-derive `instruction` from the (now current)
                        // shared state.
                        let _ = wake_rx.recv();
                        continue;
                    }
                }
            }
        };

        // Recorded before anything else runs, same as the TUI loop — a crash
        // mid-turn still leaves the log an honest record of what was asked, and
        // it's also the "you" half of the per-turn framing a stdout-only
        // consumer sees.
        tee.record(&AgentEvent::ChatMessage {
            role: "you".to_string(),
            text: instruction.clone(),
        });

        let cancel_flag = Arc::new(AtomicBool::new(false));
        *current_cancel.lock().unwrap() = Some(cancel_flag.clone());

        let backend = cli.backend();
        let agent_text = if let Err(e) = sc_cli::preflight(&[("model", &backend)]) {
            // Unlike the TUI loop (which just `eprintln!`s and loops back), a
            // headless consumer is waiting on the end-of-turn signal — it must
            // get exactly one even when the turn never actually ran.
            format!("error: {e}")
        } else {
            let advisor = cli.advisor();
            let registry = sc_tools::default_registry();
            let strategy = sc_core::select_strategy(&backend.capabilities());
            let config = sc_core::AgentConfig {
                prior_conversation: if summary.is_empty() {
                    None
                } else {
                    Some(summary.clone())
                },
                cancel: Some(cancel_flag.clone()),
                ..cli.agent_config()
            };

            let result = sc_core::run_agent_observed(
                &backend,
                advisor.as_ref().map(|a| a as &dyn ModelBackend),
                &registry,
                strategy.as_ref(),
                &instruction,
                &ws,
                &config,
                &tee,
            );

            match result {
                Ok(report) => {
                    let text = match &report.stop_reason {
                        StopReason::Escalated(q) => q.clone(),
                        _ => report.change_summary.clone(),
                    };
                    push_turn(&mut summary, &(instruction.clone(), report.change_summary));
                    summary = evict_oldest_lines(summary, SUMMARY_CAP);
                    text
                }
                Err(e) => format!("error: {e}"),
            }
        };

        *current_cancel.lock().unwrap() = None;

        tee.record(&AgentEvent::ChatMessage {
            role: "agent".to_string(),
            text: agent_text,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_prompt_line() {
        assert_eq!(
            parse_stdin_line(r#"{"type":"prompt","message":"fix the lint"}"#),
            Some(StdinMsg::Prompt("fix the lint".to_string()))
        );
    }

    #[test]
    fn parses_an_abort_line() {
        assert_eq!(parse_stdin_line(r#"{"type":"abort"}"#), Some(StdinMsg::Abort));
    }

    #[test]
    fn ignores_a_prompt_missing_its_message() {
        assert_eq!(parse_stdin_line(r#"{"type":"prompt"}"#), None);
    }

    #[test]
    fn ignores_an_unknown_type() {
        assert_eq!(parse_stdin_line(r#"{"type":"ping"}"#), None);
    }

    #[test]
    fn ignores_invalid_json() {
        assert_eq!(parse_stdin_line("not json at all"), None);
    }

    #[test]
    fn ignores_blank_lines() {
        assert_eq!(parse_stdin_line(""), None);
        assert_eq!(parse_stdin_line("   "), None);
    }

    #[test]
    fn ignores_valid_json_that_is_not_an_object_shape() {
        assert_eq!(parse_stdin_line("42"), None);
        assert_eq!(parse_stdin_line("[1,2,3]"), None);
    }
}

//! `smart-coder agent [task]` — agentic, multi-turn, resumable session with the
//! live TUI (spec 06, extended): like `run`, but drops back to a `you ▸` prompt
//! after each task instead of exiting, reusing the same process and the same
//! session log, and reports idle/done state to a separate desktop host app
//! ("Memosy") via HTTP hook POSTs — the same way Claude Code and `pi` integrate
//! with it.
//!
//! Modeled on [`super::run::run_task`]'s one-task `TuiRun` plumbing, plus
//! [`super::chat::run_chat`]'s read-a-line loop shape.

use std::io::{self, Write};
use std::process::ExitCode;

use sc_cli::Cli;
use sc_core::AgentEvent;
use sc_model::ModelBackend;

use super::common::workspace;
use super::memosy_hook::post_hook;

/// Cap on the in-memory "resumed conversation" summary folded into every turn's
/// prompt (`AgentConfig::prior_conversation`). It rides in the prompt of every
/// turn of a long-lived session, so it must stay small — oldest turns are
/// dropped first once it grows past this.
const SUMMARY_CAP: usize = 4000;

/// `smart-coder agent [task]`.
pub fn run_agent_cmd(cli: &Cli, task: Option<String>) -> ExitCode {
    let Some(ws) = workspace() else {
        return ExitCode::FAILURE;
    };

    let (log_path, session_id) = resolve_session(&ws, cli);

    // Resume: replay the existing log (if any) into a short plain-text summary,
    // so a reopened session picks up with the same orientation a human would get
    // scrolling back through the transcript.
    let mut summary = String::new();
    if let Ok(text) = std::fs::read_to_string(&log_path) {
        let turns = parse_chat_turns(&text);
        if !turns.is_empty() {
            for t in &turns {
                push_turn(&mut summary, t);
            }
            summary = evict_oldest_lines(summary, SUMMARY_CAP);
            println!(
                "Resumed session {session_id}: {} earlier task(s).",
                turns.len()
            );
        }
    }

    let mut next_task = task;
    let stdin = io::stdin();

    loop {
        // The command-line task feeds the first iteration only; every later turn
        // reads a fresh line, same shape as `chat`'s REPL.
        let instruction = match next_task.take() {
            Some(t) if !t.trim().is_empty() => t,
            _ => {
                print!("you ▸ ");
                if io::stdout().flush().is_err() {
                    return ExitCode::FAILURE;
                }
                let mut line = String::new();
                match stdin.read_line(&mut line) {
                    Ok(0) => {
                        // EOF (Ctrl-D): a blank line first, then a clean exit — same as `chat`.
                        println!();
                        return ExitCode::SUCCESS;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("input error: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                if matches!(line.as_str(), "exit" | "quit") {
                    println!();
                    return ExitCode::SUCCESS;
                }
                line
            }
        };

        // Record what was asked before the run, so a crash mid-turn still leaves the
        // log an honest record of the question (and so replay/resume sees it even if
        // this turn never completes).
        append_event(
            &log_path,
            &AgentEvent::ChatMessage {
                role: "you".to_string(),
                text: instruction.clone(),
            },
        );

        let backend = cli.backend();
        if let Err(e) = sc_cli::preflight(&[("model", &backend)]) {
            eprintln!("error: {e}");
            continue;
        }

        post_hook(
            "UserPromptSubmit",
            serde_json::json!({ "session_id": session_id, "prompt": instruction }),
        );

        // Fresh backend/advisor/registry/strategy every turn: `TuiRun` takes them by
        // value (the worker thread owns them for the run), so a REPL that drives
        // several runs in a row must rebuild them each time.
        let registry = sc_tools::default_registry();
        let strategy = sc_core::select_strategy(&backend.capabilities());

        let spec = sc_tui::TuiRun {
            backend,
            advisor: cli.advisor(),
            registry,
            strategy,
            instruction: instruction.clone(),
            workspace: ws.clone(),
            config: sc_core::AgentConfig {
                prior_conversation: if summary.is_empty() {
                    None
                } else {
                    Some(summary.clone())
                },
                ..cli.agent_config()
            },
            log: Some(log_path.clone()),
            // Reopen the same log across turns without wiping earlier ones, and
            // return to this loop (the `you ▸` prompt) the moment the run ends
            // instead of waiting on a `q`/`Esc` keypress.
            append_log: true,
            exit_when_done: true,
        };

        match sc_tui::run(spec) {
            Ok(Some(report)) => {
                println!("{:?} — {}", report.stop_reason, report.change_summary);
                append_event(
                    &log_path,
                    &AgentEvent::ChatMessage {
                        role: "agent".to_string(),
                        text: report.change_summary.clone(),
                    },
                );
                post_hook(
                    "Stop",
                    serde_json::json!({
                        "session_id": session_id,
                        "last_assistant_message": report.change_summary,
                    }),
                );
                push_turn(&mut summary, &(instruction, report.change_summary));
                summary = evict_oldest_lines(summary, SUMMARY_CAP);
            }
            Ok(None) => {
                // The TUI exited without a worker report (e.g. a terminal error). Never
                // take the whole session down over one bad turn — loop back to the prompt.
                eprintln!("notice: that turn ended without a result; try again.");
            }
            Err(e) => {
                eprintln!("error: {e}");
            }
        }
    }
}

/// Resolve the session log path + id for `agent`: an explicit `--log` path wins
/// (as it does for `run`/`serve`/`swarm`/`plan`/`staged`); otherwise `--session-id`
/// resolves under `.smart-coder/sessions/`, so re-running with the same id reopens
/// the same log (resume); otherwise a fresh timestamp id, same default as `run`.
fn resolve_session(workspace: &std::path::Path, cli: &Cli) -> (std::path::PathBuf, String) {
    if let Some(explicit) = cli.log.as_deref() {
        return sc_cli::session_log_path(workspace, Some(explicit));
    }
    if let Some(id) = cli.session_id.as_deref() {
        let path = sc_cli::sessions_dir(workspace).join(format!("{id}.jsonl"));
        return (path, id.to_string());
    }
    sc_cli::session_log_path(workspace, None)
}

/// Append one event to the session log as a JSON line, opening it in append mode
/// (creating the parent dir / file if needed). This is for the `you`/`agent`
/// [`AgentEvent::ChatMessage`]s the loop itself records around each `TuiRun` — the
/// run's own log sink only covers what happens *inside* `sc_tui::run`, not the
/// REPL's bookkeeping around it. Best-effort: a write failure here must never take
/// the session down.
fn append_event(path: &std::path::Path, event: &AgentEvent) {
    let Ok(line) = serde_json::to_string(event) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Replay a session log's `ChatMessage` (and `RunStarted`/`Stopped` as a fallback)
/// events into a list of completed turns, oldest first, each as `(you-text,
/// result-text)`. Pure: takes the log's text directly rather than a path, so it's
/// unit-testable without touching disk.
fn parse_chat_turns(log_text: &str) -> Vec<(String, String)> {
    let mut turns = Vec::new();
    let mut pending_you: Option<String> = None;
    // Fallback for a turn whose "you" `ChatMessage` predates this feature (or was
    // otherwise never appended): the task named in `RunStarted` still orients a
    // resumed session, even without the REPL's own record of the question.
    let mut pending_task: Option<String> = None;

    for line in log_text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<AgentEvent>(line) else {
            continue;
        };
        match ev {
            AgentEvent::ChatMessage { role, text } if role == "you" => {
                pending_you = Some(text);
            }
            AgentEvent::ChatMessage { role, text } if role == "agent" => {
                if let Some(you) = pending_you.take() {
                    turns.push((you, text));
                } else if let Some(task) = pending_task.take() {
                    turns.push((task, text));
                }
            }
            AgentEvent::RunStarted { task, .. } => {
                if pending_you.is_none() {
                    pending_task = Some(task);
                }
            }
            // A turn that ended without an "agent" `ChatMessage` ever being appended
            // (a crash, or a `--json`/headless run sharing this log) — record it with
            // the stop reason so it isn't silently dropped from the resumed summary.
            AgentEvent::Stopped { reason } => {
                if let Some(you) = pending_you.take() {
                    turns.push((you, format!("{reason:?}")));
                } else if let Some(task) = pending_task.take() {
                    turns.push((task, format!("{reason:?}")));
                }
            }
            _ => {}
        }
    }
    turns
}

/// Fold one more turn into the running plain-text summary: `"you asked: … →
/// result: …"`, one line per turn.
fn push_turn(summary: &mut String, turn: &(String, String)) {
    if !summary.is_empty() {
        summary.push('\n');
    }
    summary.push_str(&format!("you asked: {} → result: {}", turn.0, turn.1));
}

/// Cap `summary` to at most `cap` bytes, dropping the OLDEST lines first (the
/// summary is newline-separated, oldest-first) so the most recent turns survive.
/// A single line still over `cap` on its own (one very long turn) is hard-cut from
/// the front, keeping the most recent part of it.
fn evict_oldest_lines(summary: String, cap: usize) -> String {
    if summary.len() <= cap {
        return summary;
    }
    let mut lines: Vec<&str> = summary.split('\n').collect();
    while lines.len() > 1 && lines.join("\n").len() > cap {
        lines.remove(0);
    }
    let joined = lines.join("\n");
    if joined.len() > cap {
        let start = joined.len() - cap;
        // Don't split a multi-byte UTF-8 char at the boundary.
        let start = (start..joined.len())
            .find(|&i| joined.is_char_boundary(i))
            .unwrap_or(joined.len());
        joined[start..].to_string()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat_line(role: &str, text: &str) -> String {
        serde_json::to_string(&AgentEvent::ChatMessage {
            role: role.to_string(),
            text: text.to_string(),
        })
        .unwrap()
    }

    #[test]
    fn parses_matched_you_agent_pairs_into_turns() {
        let log = format!(
            "{}\n{}\n{}\n{}\n",
            chat_line("you", "add a test"),
            chat_line("agent", "added tests/test_x.py"),
            chat_line("you", "fix the lint"),
            chat_line("agent", "fixed 2 warnings"),
        );
        let turns = parse_chat_turns(&log);
        assert_eq!(
            turns,
            vec![
                ("add a test".to_string(), "added tests/test_x.py".to_string()),
                ("fix the lint".to_string(), "fixed 2 warnings".to_string()),
            ]
        );
    }

    #[test]
    fn ignores_blank_lines_and_unparseable_lines() {
        let log = format!(
            "\n{}\nnot json at all\n{}\n   \n",
            chat_line("you", "do x"),
            chat_line("agent", "did x"),
        );
        let turns = parse_chat_turns(&log);
        assert_eq!(turns, vec![("do x".to_string(), "did x".to_string())]);
    }

    #[test]
    fn a_you_with_no_agent_reply_falls_back_to_the_stop_reason() {
        let you = chat_line("you", "do something risky");
        let stopped = serde_json::to_string(&AgentEvent::Stopped {
            reason: sc_core::StopReason::Cancelled,
        })
        .unwrap();
        let log = format!("{you}\n{stopped}\n");
        let turns = parse_chat_turns(&log);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].0, "do something risky");
        assert!(turns[0].1.contains("Cancelled"));
    }

    #[test]
    fn push_turn_renders_the_expected_plain_text_line() {
        let mut summary = String::new();
        push_turn(
            &mut summary,
            &("add a test".to_string(), "added it".to_string()),
        );
        assert_eq!(summary, "you asked: add a test → result: added it");
        push_turn(
            &mut summary,
            &("fix lint".to_string(), "fixed".to_string()),
        );
        assert_eq!(
            summary,
            "you asked: add a test → result: added it\nyou asked: fix lint → result: fixed"
        );
    }

    #[test]
    fn evict_oldest_lines_drops_the_oldest_turn_first_once_over_cap() {
        let mut summary = String::new();
        for i in 0..50 {
            push_turn(
                &mut summary,
                &(format!("task {i}"), format!("result {i}")),
            );
        }
        assert!(summary.len() > 200);
        let capped = evict_oldest_lines(summary.clone(), 200);
        assert!(capped.len() <= 200);
        // The newest turn must have survived; the oldest must be gone.
        assert!(capped.contains("task 49"));
        assert!(!capped.contains("task 0 "));
    }

    #[test]
    fn evict_oldest_lines_is_a_no_op_under_the_cap() {
        let summary = "you asked: x → result: y".to_string();
        assert_eq!(evict_oldest_lines(summary.clone(), 4000), summary);
    }
}

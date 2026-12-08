//! `smart-coder agent [task]` — agentic, multi-turn, resumable session with the
//! live TUI (spec 06, extended): like `run`, but drops back to a `you ▸` prompt
//! after each task instead of exiting, reusing the same process and the same
//! session log, and reports idle/done state to a separate desktop host app
//! ("Memosy") via HTTP hook POSTs — the same way Claude Code and `pi` integrate
//! with it.
//!
//! Modeled on [`super::run::run_task`]'s one-task `TuiRun` plumbing, plus
//! [`super::chat::run_chat`]'s read-a-line loop shape.
//!
//! The headless twin, `agent --json`, lives in [`super::agent_rpc`] — it drives
//! stdin/stdout NDJSON instead of the TUI, but shares this module's session
//! resume/log/summary plumbing via [`super::agent_common`].

use std::io::{self, Write};
use std::process::ExitCode;

use sc_cli::Cli;
use sc_core::AgentEvent;
use sc_model::ModelBackend;

use super::agent_common::{append_event, evict_oldest_lines, parse_chat_turns, push_turn};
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

    let (log_path, session_id) = super::agent_common::resolve_session(&ws, cli);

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

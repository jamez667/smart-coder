//! Shared plumbing for the two `agent` front ends: the interactive TUI loop
//! (`agent.rs`) and the headless `agent --json` RPC loop (`agent_rpc.rs`). Both
//! resume the same on-disk session log and fold its history into the same
//! running plain-text summary, so the only thing that differs between them is
//! how a turn is driven (`sc_tui::run` vs `sc_core::run_agent_observed`
//! directly) and how input/output reach the caller (terminal vs stdin/stdout
//! NDJSON).

use std::io::Write;

use sc_cli::Cli;
use sc_core::AgentEvent;

/// Resolve the session log path + id for `agent`: an explicit `--log` path wins
/// (as it does for `run`/`serve`/`swarm`/`plan`/`staged`); otherwise `--session-id`
/// resolves under `.smart-coder/sessions/`, so re-running with the same id reopens
/// the same log (resume); otherwise a fresh timestamp id, same default as `run`.
pub fn resolve_session(workspace: &std::path::Path, cli: &Cli) -> (std::path::PathBuf, String) {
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
/// [`AgentEvent::ChatMessage`]s the loop itself records around each turn — the
/// run's own log sink only covers what happens *inside* the run, not the REPL's
/// bookkeeping around it. Best-effort: a write failure here must never take the
/// session down.
pub fn append_event(path: &std::path::Path, event: &AgentEvent) {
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
pub fn parse_chat_turns(log_text: &str) -> Vec<(String, String)> {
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
pub fn push_turn(summary: &mut String, turn: &(String, String)) {
    if !summary.is_empty() {
        summary.push('\n');
    }
    summary.push_str(&format!("you asked: {} → result: {}", turn.0, turn.1));
}

/// Cap `summary` to at most `cap` bytes, dropping the OLDEST lines first (the
/// summary is newline-separated, oldest-first) so the most recent turns survive.
/// A single line still over `cap` on its own (one very long turn) is hard-cut from
/// the front, keeping the most recent part of it.
pub fn evict_oldest_lines(summary: String, cap: usize) -> String {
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

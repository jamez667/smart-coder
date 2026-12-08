//! The TUI run harness: set up the terminal, run the agent on a background
//! thread that streams events over a channel, and draw the live view on the main
//! thread until the run ends or the user quits.
//!
//! The agent loop is synchronous and blocking, so we move it off the render
//! thread. The agent's [`sc_core::EventSink`] is a channel sender; the UI drains
//! the channel each frame and folds events into [`TuiState`].

use std::io;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::ExecutableCommand;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use sc_core::{run_agent_observed, AgentConfig, AgentEvent, AgentReport, FnSink, ToolCallStrategy};
use sc_model::ModelBackend;
use sc_tools::ToolRegistry;

use crate::render::draw;
use crate::state::TuiState;

/// Everything the harness needs to drive a run. Backends are owned (moved onto
/// the worker thread), so this takes them by value. The strategy is boxed (the
/// usual product of [`sc_core::select_strategy`]).
pub struct TuiRun<B, A>
where
    B: ModelBackend + Send + 'static,
    A: ModelBackend + Send + 'static,
{
    pub backend: B,
    pub advisor: Option<A>,
    pub registry: ToolRegistry,
    pub strategy: Box<dyn ToolCallStrategy + Send + Sync>,
    pub instruction: String,
    pub workspace: std::path::PathBuf,
    pub config: AgentConfig,
    /// Optional session log: when set, the worker tees every event into this file
    /// as JSON lines (alongside the live channel) so the run is replayable (spec
    /// 06). `None` disables logging.
    pub log: Option<std::path::PathBuf>,
    /// Open `log` in append mode (don't truncate) instead of create/truncate.
    /// `smart-coder agent`'s multi-turn loop drives several `TuiRun`s over the same
    /// session log in a row and must not wipe earlier turns when the next one opens
    /// it. `false` (the one-shot `run` behavior: start the log fresh) by default.
    pub append_log: bool,
    /// Return from [`run`] as soon as the agent's run finishes, instead of waiting
    /// for the user to press `q`/`Esc` on the final frame. `agent`'s loop wants the
    /// stop line printed to normal scrollback and control back at the `you ▸`
    /// prompt right away; `run`'s one-shot TUI (the default, `false`) still holds
    /// the final frame up so a human can read it before the alt-screen closes.
    pub exit_when_done: bool,
}

/// Run a task with the live TUI. Returns the agent's report once the run ends and
/// the user dismisses the view (or immediately on a finished run if they quit).
pub fn run<B, A>(spec: TuiRun<B, A>) -> io::Result<Option<AgentReport>>
where
    B: ModelBackend + Send + 'static,
    A: ModelBackend + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<AgentEvent>();
    // Read before `spec` moves into the worker closure below.
    let exit_when_done = spec.exit_when_done;

    // Drive the agent on a worker thread; it streams events through the channel.
    let worker = thread::spawn(move || {
        let channel_sink = FnSink(move |e: &AgentEvent| {
            // If the UI is gone, the send fails — that's fine, the run can finish.
            let _ = tx.send(e.clone());
        });
        // Optionally tee the same stream into a JSON-lines session log for replay
        // (spec 06). Opening it here keeps the non-Send file on the worker thread.
        let log_sink = spec
            .log
            .as_ref()
            .and_then(|path| open_log(path, spec.append_log).map(sc_core::JsonLinesSink::new));
        let mut sinks: Vec<&dyn sc_core::EventSink> = vec![&channel_sink];
        if let Some(ref s) = log_sink {
            sinks.push(s);
        }
        let sink = sc_core::TeeSink::new(sinks);
        run_agent_observed(
            &spec.backend,
            spec.advisor.as_ref().map(|a| a as &dyn ModelBackend),
            &spec.registry,
            spec.strategy.as_ref(),
            &spec.instruction,
            &spec.workspace,
            &spec.config,
            &sink,
        )
    });

    let report = render_loop(rx, exit_when_done)?;
    // Worker has finished emitting by the time we see `Stopped`; join for the
    // report. (If the user quit early, this still returns the final result.)
    let agent_result = worker.join().ok().and_then(|r| r.ok());
    Ok(report.or(agent_result))
}

/// The main-thread render loop: drain events, redraw, handle input.
///
/// When `exit_when_done` is set (the `agent` subcommand's multi-turn loop),
/// the loop returns as soon as the run finishes instead of waiting for a
/// `q`/`Esc` keypress — the caller immediately prompts for the next task, so
/// there is no "read the result" pause to hold the alt-screen open for.
fn render_loop(rx: Receiver<AgentEvent>, exit_when_done: bool) -> io::Result<Option<AgentReport>> {
    let mut terminal = setup_terminal()?;
    let mut state = TuiState::new();
    let mut result = None;

    let outcome = (|| -> io::Result<()> {
        loop {
            // Drain all pending events into the state.
            while let Ok(ev) = rx.try_recv() {
                state.apply(&ev);
            }

            terminal.draw(|f| draw(f, &state))?;

            // When the run is done, drain any stragglers and either exit right
            // away (`exit_when_done`) or keep the final frame up until the
            // user quits (so they can read the result).
            if state.is_done() && rx.try_recv().is_err() {
                // Stop spinning the agent either way.
                result = state.stop.clone();
                if exit_when_done {
                    break;
                }
            }

            // Poll for quit; keep the frame rate modest.
            if event::poll(Duration::from_millis(80))? {
                if let Event::Key(k) = event::read()? {
                    if k.kind == KeyEventKind::Press
                        && matches!(k.code, KeyCode::Char('q') | KeyCode::Esc)
                    {
                        break;
                    }
                }
            }
        }
        Ok(())
    })();

    restore_terminal(&mut terminal)?;
    outcome?;
    // `result` here is only the StopReason; the real AgentReport comes from the
    // worker join in `run`. Signal "we saw a stop" by returning None — `run`
    // prefers the worker's report.
    let _ = result;
    Ok(None)
}

/// Open the session log, creating its parent dir. Best-effort: returns `None`
/// on failure (and stays silent — the TUI owns the alt-screen, so printing
/// here would corrupt the display; a failed log must never break a run).
///
/// `append`: truncate-create (one-shot `run`) vs. open-or-create in append
/// mode (the `agent` subcommand, which reopens the same log across turns and
/// must never clobber earlier turns' events).
fn open_log(path: &std::path::Path, append: bool) -> Option<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    if append {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
    } else {
        std::fs::File::create(path).ok()
    }
}

type Term = Terminal<CrosstermBackend<io::Stdout>>;

fn setup_terminal() -> io::Result<Term> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    stdout.execute(EnterAlternateScreen)?;
    Terminal::new(CrosstermBackend::new(stdout))
}

fn restore_terminal(terminal: &mut Term) -> io::Result<()> {
    disable_raw_mode()?;
    terminal.backend_mut().execute(LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::open_log;
    use std::io::{Read, Write};

    fn temp_path(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sc-tui-app-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        d
    }

    /// The whole point of `append_log: true`: `smart-coder agent` reopens the SAME
    /// session log across several `TuiRun`s in a row (one per turn), and the second
    /// (and third, ...) open must not wipe what the first turn wrote.
    #[test]
    fn append_mode_does_not_truncate_a_log_across_two_opens() {
        let path = temp_path("append");

        {
            let mut f = open_log(&path, true).expect("first open (append, file absent)");
            writeln!(f, "turn one").unwrap();
        }
        {
            let mut f = open_log(&path, true).expect("second open (append, file present)");
            writeln!(f, "turn two").unwrap();
        }

        let mut text = String::new();
        std::fs::File::open(&path)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "turn one\nturn two\n");

        let _ = std::fs::remove_file(&path);
    }

    /// The one-shot `run` behavior (`append_log: false`) is unchanged: a fresh
    /// `TuiRun` always starts its log over, truncating whatever was there before.
    #[test]
    fn non_append_mode_truncates_an_existing_log() {
        let path = temp_path("truncate");
        std::fs::write(&path, "stale content from a previous run\n").unwrap();

        {
            let mut f = open_log(&path, false).expect("create/truncate open");
            writeln!(f, "fresh run").unwrap();
        }

        let mut text = String::new();
        std::fs::File::open(&path)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "fresh run\n");

        let _ = std::fs::remove_file(&path);
    }
}

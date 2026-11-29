//! **The agent, as a plugin** (spec 25).
//!
//! The protocol loop. Chat, the runs, the swarm and the review gates, in their own
//! process, speaking line-delimited JSON to an editor that can no longer compile any of
//! it.
//!
//! # The one thing this loop must never get wrong
//!
//! A [`Pending`] carries a `Sender` the **worker thread is blocked on**. `ChannelGate`
//! sits in `reply_rx.recv()` until someone answers, and falls back to `Abort` only if the
//! channel drops. So a pending request that is received and then forgotten does not fail
//! the run — it hangs it, which is the worst shape a bug can take here.
//!
//! Hence: every `Pending` drained goes into [`State::asks`] and stays there until it is
//! answered. The approvals panel renders them, the answer command resolves one by index,
//! and shutdown drops them all deliberately so the workers unblock and abort rather than
//! leaking threads.
//!
//! # What it needs from the host
//!
//! Nothing but the workspace path, which arrives in the handshake. The agent reads and
//! writes files through its own tools — it always did, as a separate concern from the
//! editor's buffers — so it requests no capabilities. Buffer edits through the protocol
//! are a later step, once the run kinds that want them exist.
//!
//! # Why the host loop cannot just block on stdin
//!
//! A run's events and pending asks live on `Session`'s channels, drained by [`drain`] — and
//! `drain` only ever ran right after handling one host line. That is fine while the host is
//! chattering (every keystroke's `BufferChanged`), but this plugin only subscribes to
//! [`Subscription::WorkspaceChanged`]: once a run starts from the composer, the host has no
//! further reason to write anything until the user acts again. A worker thread blocked on
//! [`Pending::Confirm`] or [`Pending::Gate`] — the approval the user is meant to click — then
//! sits drained-but-unseen: the panel never shows the question, so it never gets an answer,
//! so the run never moves. That is `run` saying "Working…" forever, which is
//! indistinguishable from "it never does anything".
//!
//! The fix is to stop making the drain conditional on host traffic: a second thread turns
//! blocking stdin reads into a channel, and the main loop polls it with a short timeout,
//! draining on every wake whether or not a line arrived.

use std::io::BufRead;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::Duration;

use sc_plugin_proto::manifest::{CommandDecl, Subscription};
use sc_plugin_proto::{
    to_line, HostMessage, Manifest, NotifyLevel, Outgoing, PanelDecl, PluginMessage,
    PROTOCOL_VERSION,
};

use sc_core::Confirmation;
use sc_plugin_agent::board::SwarmBoard;
use sc_plugin_agent::chat::Conversation;
use sc_plugin_agent::chat_session::{ChatEvent, ChatSession};
use sc_plugin_agent::plan::Plan;
use sc_plugin_agent::remote::Remote;
use sc_plugin_agent::view::{agent_rows, swarm_rows, Row};
use sc_plugin_agent::{ui, Pending, RunKind, Session, UiConfig, UiEvent};
use sc_web::InboundCmd;
use sc_workflow::Decision;

const RUN: &str = "run";
const APPROVALS: &str = "approvals";
const PLAN: &str = "plan";
const BOARD: &str = "board";

/// One decision a blocked worker is waiting on.
struct Ask {
    kind: AskKind,
    /// The id the phone mirror knows this ask by, when one is serving. Either side may
    /// answer; whichever does first settles it on the other (see [`pump_remote`]).
    remote: Option<u64>,
}

enum AskKind {
    Confirm {
        command: String,
        reason: String,
        reply: Sender<Confirmation>,
    },
    Gate {
        phase: sc_workflow::Phase,
        content: String,
        reply: Sender<Decision>,
    },
}

/// What the plugin is doing right now.
struct State {
    workspace: Option<std::path::PathBuf>,
    /// The run in flight. `Some` is what "running" means.
    session: Option<Session>,
    /// The activity stream, oldest first.
    rows: Vec<Row>,
    /// Which run kind the composer launches.
    kind: RunKind,
    /// Blocked workers, by index. **Never dropped except deliberately** — see the module
    /// header.
    asks: Vec<Option<Ask>>,
    /// The staged workflow's artifacts, when a run produces them.
    plan: Plan,
    /// The swarm's per-subtask board. A swarm's workers interleave in the feed; this
    /// is the same events folded by subtask id so each one has a current status.
    board: SwarmBoard,
    /// The phone mirror, when `SC_REMOTE` or config.json asks for one.
    remote: Option<Remote>,
    /// What the run panel says about the mirror: its URL, or why it did not start.
    remote_line: Option<String>,
    /// The phone's conversation. A phone message is classified before anything acts on it.
    phone: PhoneChat,
}

/// A phone message never edits on its own: it is classified first, chat and questions are
/// answered, and a change arrives back on the phone as an offer to approve. Typing "hi" once
/// started an edit run that wrote `//! hi` into a source file.
#[derive(Default)]
struct PhoneChat {
    /// History, seeded from the project's README and TODO on the first message.
    convo: Option<Conversation>,
    /// The turn being classified or answered.
    turn: Option<ChatSession>,
    /// The streamed reply so far, for the phone's live-typing line.
    typed: String,
    /// An edit run waiting for the phone's yes: the task, and the confirm's answer.
    offer: Option<(String, Receiver<Confirmation>)>,
}

/// How often the main loop wakes to drain the live session when the host has sent nothing.
///
/// Matches the host's own UI tick (`iced::time::every(50ms)` in `sc-win`), so a run's
/// progress — and, critically, a pending approval — appears on no worse a cadence than the
/// editor's own repaint.
const POLL: Duration = Duration::from_millis(50);

fn main() {
    // Blocking stdin reads happen on their own thread and land on `rx`; the main loop never
    // blocks on stdin directly, so it can also wake on a timeout with no line at all. Without
    // this, `drain` only ran in response to a host message, and the agent plugin subscribes to
    // nothing but `WorkspaceChanged` — so once a run started, nothing the user did would ever
    // cause the next host message that would have revealed a pending approval or the run's own
    // completion. See the module header.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break; // the main loop has already stopped
            }
        }
        // EOF (the host dropped our stdin) with no explicit Shutdown still has to be
        // noticed, or a plugin whose host crashed runs forever with nobody reading its
        // output. Dropping `tx` here does that: the next `recv_timeout` returns
        // `Disconnected`.
    });

    let mut state = State {
        workspace: None,
        session: None,
        rows: Vec::new(),
        kind: RunKind::Iterate,
        asks: Vec::new(),
        plan: Plan::default(),
        board: SwarmBoard::default(),
        remote: None,
        remote_line: None,
        phone: PhoneChat::default(),
    };

    while tick(&rx, &mut state) {}
}

/// One cycle of the main loop: wait up to [`POLL`] for a host line, handle it if one
/// arrived, then **always** drain. Returns `false` when the plugin should stop.
///
/// The drain must happen on the timeout arm too, not only the `Ok` arm — that is the whole
/// fix. Split out so this property has somewhere to be pinned by a test with no real stdin
/// or child process involved.
fn tick(rx: &std::sync::mpsc::Receiver<String>, state: &mut State) -> bool {
    match rx.recv_timeout(POLL) {
        Ok(line) => {
            if let Outgoing::Message(msg) = sc_plugin_proto::parse_host_line(&line) {
                if handle(state, *msg) {
                    return false;
                }
            }
        }
        Err(RecvTimeoutError::Timeout) => {}
        Err(RecvTimeoutError::Disconnected) => return false, // stdin closed; the host is gone
    }
    // Before `drain`, which returns early with no run in flight — and a phone has to be able
    // to start one.
    pump_remote(state);
    pump_phone(state);
    drain(state);
    true
}

/// Handle one host message. Returns true to stop.
fn handle(state: &mut State, msg: HostMessage) -> bool {
    match msg {
        HostMessage::Initialize { workspace, .. } => {
            state.workspace = workspace.map(std::path::PathBuf::from);
            publish_projects(state);
            send(&PluginMessage::Initialized {
                manifest: manifest(),
            });
            // After the handshake: binding can wait out a restart race, and the host is
            // waiting for `Initialized`, not for this.
            if let Some(port) = sc_plugin_agent::config::remote_port() {
                start_remote(state, port);
            }
            push_all(state);
        }

        HostMessage::Shutdown => {
            // Cancel first, then drop the asks: dropping a reply sender makes the blocked
            // worker take its own fallback (Deny / Abort) and unwind, rather than sitting
            // on a channel nobody will ever write to.
            if let Some(s) = state.session.take() {
                s.cancel();
            }
            clear_asks(state, "the editor closed");
            return true;
        }

        HostMessage::WorkspaceChanged { workspace } => {
            state.workspace = workspace.map(std::path::PathBuf::from);
            publish_projects(state);
            // A run belongs to the project it started in. Carrying one across a switch
            // would have it editing files nobody is looking at.
            if let Some(s) = state.session.take() {
                s.cancel();
                state
                    .rows
                    .push(Row::err("⚠", "cancelled — the project changed"));
            }
            clear_asks(state, "the project changed");
            // The history was about the old project; the next message re-seeds it.
            state.phone.convo = None;
            state.plan = Plan::default();
            state.board = SwarmBoard::default();
            push_all(state);
        }

        HostMessage::PanelEvent { panel, value } if panel == RUN => {
            // Submitting while a run is live means Stop — the button says so.
            if state.session.is_some() {
                stop(state);
                return false;
            }
            let task = value
                .strip_prefix("task=")
                .unwrap_or(&value)
                .trim()
                .to_string();
            start(state, task);
        }

        HostMessage::CommandInvoked { command, args } => command_invoked(state, &command, &args),

        _ => {}
    }
    false
}

fn command_invoked(state: &mut State, command: &str, args: &[String]) {
    match command {
        "agent.run" => {
            let task = args.join(" ");
            start(state, task);
        }
        "agent.stop" => stop(state),
        "agent.clear" => {
            state.rows.clear();
            push_run(state);
        }
        "agent.set-kind" => {
            if state.session.is_some() {
                return; // Changing mid-run would not affect the run in flight.
            }
            if let Some(k) = args.first().and_then(|s| kind_from_label(s)) {
                state.kind = k;
                push_run(state);
            }
        }
        "agent.answer" => answer(state, args),
        _ => {}
    }
}

/// Answer one blocked worker: `[id, verdict]`.
fn answer(state: &mut State, args: &[String]) {
    let Some(id) = args.first().and_then(|s| s.parse::<usize>().ok()) else {
        return;
    };
    let Some(slot) = state.asks.get_mut(id) else {
        return;
    };
    // Taken, not borrowed: an ask is answered exactly once, and the send consumes the
    // sender. A second click on a stale panel finds `None` and does nothing.
    let Some(ask) = slot.take() else { return };
    let verdict = args.get(1).map(String::as_str).unwrap_or("");

    match ask.kind {
        AskKind::Confirm { command, reply, .. } => {
            let c = match verdict {
                "allow-once" => Confirmation::AllowOnce,
                "allow-remember" => Confirmation::AllowRemember {
                    prefix: prefix_of(&command),
                },
                // Anything unrecognised denies. A misread verdict must not run a command
                // the user did not approve.
                _ => Confirmation::Deny("denied from the approvals panel".to_string()),
            };
            let allowed = !matches!(c, Confirmation::Deny(_));
            let _ = reply.send(c);
            if let (Some(r), Some(id)) = (&state.remote, ask.remote) {
                r.mirror.confirmer().forget(id, allowed);
            }
            state.rows.push(if allowed {
                Row::ok("✓", format!("approved  {command}"))
            } else {
                Row::err("✕", format!("denied  {command}"))
            });
        }
        AskKind::Gate { phase, reply, .. } => {
            let d = match verdict {
                "approve" => Decision::Approve,
                "revise" => Decision::Revise,
                _ => Decision::Abort,
            };
            state
                .rows
                .push(Row::ok("⏸", format!("{phase:?}: {verdict}")));
            let _ = reply.send(d);
        }
    }
    push_all(state);
}

/// Start a run, if there is something to run and somewhere to run it.
fn start(state: &mut State, task: String) {
    if task.is_empty() || state.session.is_some() {
        return;
    }
    let Some(ws) = state.workspace.clone() else {
        state.rows.push(Row::err(
            "⚠",
            "open a project first — the agent works in it",
        ));
        push_run(state);
        return;
    };

    // Loaded per run, not at startup: a user who fixes an endpoint or a key should not
    // have to restart the editor for the plugin to notice. `resolve_stages` flattens the
    // connection routing into the scalars the backend builders read.
    let mut cfg = UiConfig::load();
    cfg.resolve_stages();

    state.rows.push(Row::ok("❯", task.clone()));
    if let Some(r) = &state.remote {
        r.push_chat("you", task.clone());
    }
    state.plan = Plan::default();
    state.board = SwarmBoard::default();
    state.session = Some(Session::spawn(state.kind, cfg, task, ws));

    // Clear the composer FIRST, or the task stays in the box and the next Enter sends it
    // again.
    send(&PluginMessage::ClearFields {
        panel: RUN.to_string(),
    });
    push_all(state);
}

fn stop(state: &mut State) {
    let had_run = state.session.take().map(|s| s.cancel()).is_some();
    if had_run {
        state.rows.push(Row::err("■", "cancelled"));
    }
    // The session is gone, so its own end never reaches the phone: settle it here, or the
    // phone keeps showing Stop on a run that no longer exists.
    if let Some(r) = &state.remote {
        r.note(if had_run {
            "run cancelled"
        } else {
            "nothing running"
        });
        r.mirror.settle();
    }
    // Whatever was blocked is moot now; dropping unblocks those workers.
    clear_asks(state, "run cancelled");
    push_all(state);
}

/// Drop every pending ask — on both sides. The phone holds a clone of each confirm's reply
/// sender, so dropping only ours would leave the worker blocked on the phone's copy.
fn clear_asks(state: &mut State, why: &str) {
    state.asks.clear();
    // The phone's turn and offer too. The offer goes BEFORE `deny_all`, so the deny that
    // settles its card lands on a dropped receiver rather than reading as the user's no.
    if let Some(turn) = state.phone.turn.take() {
        turn.cancel();
    }
    state.phone.offer = None;
    if let Some(r) = &state.remote {
        r.mirror.confirmer().deny_all(why);
    }
}

/// Tell the phone which project is open, and the recent ones (read from the editor's own
/// state file — the only record of them). Display only: switching from the phone needs a
/// host request no plugin has yet.
fn publish_projects(state: &State) {
    let Some(r) = &state.remote else { return };
    let show = |p: &std::path::Path| p.display().to_string();
    let recents = sc_craft_ui::persist::load()
        .recents
        .iter()
        .map(|p| show(p))
        .collect();
    r.mirror
        .set_projects(state.workspace.as_deref().map(show), recents);
}

fn start_remote(state: &mut State, port: u16) {
    match Remote::start(port) {
        Ok(r) => {
            let line = format!("Remote: {}", r.url);
            send(&PluginMessage::Log {
                message: line.clone(),
            });
            state.remote_line = Some(line);
            state.remote = Some(r);
            publish_projects(state);
        }
        // Loud on purpose: the desktop version dropped this error, so a phone that could
        // not connect had nothing on the PC to say why.
        Err(why) => {
            send(&PluginMessage::Log {
                message: why.clone(),
            });
            send(&PluginMessage::Notify {
                level: NotifyLevel::Warning,
                message: why.clone(),
            });
            state.remote_line = Some(why);
        }
    }
}

/// Apply what the phone sent, and drop local asks the phone has already answered.
fn pump_remote(state: &mut State) {
    let Some(r) = &state.remote else { return };
    let cmds = r.mirror.drain_inbound();

    let mut changed = false;
    for slot in &mut state.asks {
        let settled = matches!(slot, Some(Ask { remote: Some(id), .. }) if !r.mirror.confirmer().is_pending(*id));
        if !settled {
            continue;
        }
        if let Some(ask) = slot.take() {
            if let AskKind::Confirm { command, .. } = ask.kind {
                state
                    .rows
                    .push(Row::ok("📱", format!("answered from phone  {command}")));
            }
            changed = true;
        }
    }

    for cmd in cmds {
        match cmd {
            InboundCmd::Chat(text) => phone_message(state, text.trim()),
            InboundCmd::Cancel => stop(state),
            InboundCmd::Open(_) => {
                if let Some(r) = &state.remote {
                    r.note("switching projects from the phone isn't supported yet");
                }
            }
        }
    }
    if changed {
        push_all(state);
    }
}

/// A message typed on the phone: classify it (one model call) and answer, or offer an edit
/// run. Never starts one — see [`PhoneChat`].
fn phone_message(state: &mut State, text: &str) {
    let Some(r) = &state.remote else { return };
    if text.is_empty() {
        return;
    }
    r.push_chat("you", text);
    // The POST already said ok; a note is the only way the phone hears no.
    if state.session.is_some() {
        r.note("busy — a run is in progress; stop it first");
        return;
    }
    if state.phone.turn.is_some() {
        r.note("still answering the last message");
        return;
    }
    if state.phone.offer.is_some() {
        r.note("approve or deny the edit run first");
        return;
    }
    let ws = state.workspace.clone();
    let convo = state
        .phone
        .convo
        .get_or_insert_with(|| seed_conversation(ws.as_deref()));
    convo.user_turn(text);
    let mut cfg = UiConfig::load();
    cfg.resolve_stages();
    state.phone.typed.clear();
    state.phone.turn = Some(ChatSession::spawn_planning(
        cfg,
        convo.clone(),
        false,
        ws,
        true,
    ));
}

/// The project's own README and TODO, which the classifier and the answer both read. Absent
/// files are empty: a project without them is still one you can talk about.
fn seed_conversation(ws: Option<&std::path::Path>) -> Conversation {
    let read = |name: &str| {
        ws.and_then(|w| std::fs::read_to_string(w.join(name)).ok())
            .unwrap_or_default()
    };
    Conversation::open(&read("README.md"), &read("TODO.md"))
}

/// Stream the phone's chat turn back to it, and act on its answer to an edit offer.
fn pump_phone(state: &mut State) {
    if let Some((task, rx)) = &state.phone.offer {
        let answer = match rx.try_recv() {
            Err(TryRecvError::Empty) => None,
            Ok(Confirmation::Deny(_)) | Err(TryRecvError::Disconnected) => Some(None),
            Ok(_) => Some(Some(task.clone())),
        };
        if let Some(answer) = answer {
            state.phone.offer = None;
            match answer {
                Some(task) if state.session.is_none() => {
                    state
                        .rows
                        .push(Row::ok("📱", "edit run approved from phone"));
                    start(state, task);
                }
                Some(_) => phone_note(state, "busy — a run is in progress; stop it first"),
                None => phone_note(state, "ok — not doing it"),
            }
        }
    }

    let Some(turn) = &state.phone.turn else {
        return;
    };
    // Before draining: a worker that has finished sent everything it will, so this drain
    // is its last.
    let finished = turn.is_finished();
    for ev in turn.drain() {
        let Some(r) = &state.remote else { break };
        match ev {
            ChatEvent::Token(delta) => {
                state.phone.typed.push_str(&delta);
                r.mirror.push(sc_core::AgentEvent::ChatDelta {
                    cumulative: sc_plugin_agent::chat::visible_so_far(&state.phone.typed),
                });
            }
            ChatEvent::Reply { text, .. } => {
                if let Some(c) = &mut state.phone.convo {
                    c.record_reply(&text);
                }
                let (shown, _) = sc_plugin_agent::chat::parse_reply(&text);
                r.push_chat("agent", shown);
            }
            ChatEvent::ProposedFix(task) => {
                let (tx, rx) = std::sync::mpsc::channel();
                r.mirror
                    .register_confirm(&task, "start an edit run for this?", tx);
                state
                    .rows
                    .push(Row::ok("📱", format!("phone offered  {task}")));
                state.phone.offer = Some((task, rx));
            }
            ChatEvent::SuggestedCommand(cmd) => r.note(format!("suggested command: {cmd}")),
            ChatEvent::Failed(why) => r.note(why),
        }
    }
    if finished {
        state.phone.turn = None;
    }
}

fn phone_note(state: &State, text: &str) {
    if let Some(r) = &state.remote {
        r.note(text);
    }
}

/// Take whatever the run has produced, and whatever it is blocked on.
fn drain(state: &mut State) {
    let Some(session) = &state.session else {
        return;
    };
    let events = session.drain_events();
    let pendings = session.drain_pending();
    if events.is_empty() && pendings.is_empty() {
        return;
    }

    let mut ended = false;
    for ev in events {
        if let Some(r) = &state.remote {
            r.tee(&ev);
        }
        match ev {
            UiEvent::Agent(e) => state.rows.extend(agent_rows(&e)),
            UiEvent::Swarm(e) => {
                // Both, deliberately: the feed narrates what happened in order, the
                // board answers "where is each subtask now". Neither replaces the
                // other, and the fold is cheap.
                state.board.apply(&e);
                state.rows.extend(swarm_rows(&e));
            }
            UiEvent::Phase {
                phase,
                content,
                tests_written,
                dir,
            } => {
                state
                    .plan
                    .apply(phase, &content, &tests_written, dir.as_deref());
                state.rows.push(Row::ok("◆", format!("{phase:?} written")));
            }
            UiEvent::Done { ok, summary } => {
                state.rows.push(if ok {
                    Row::ok("✓", summary)
                } else {
                    Row::err("✗", summary)
                });
                ended = true;
            }
            UiEvent::Failed(why) => {
                state.rows.push(Row::err("✗", why));
                ended = true;
            }
        }
    }

    for p in pendings {
        let kind = match p {
            Pending::Confirm {
                command,
                default_reason,
                reply,
            } => {
                let remote = state.remote.as_ref().map(|r| {
                    r.mirror
                        .register_confirm(&command, &default_reason, reply.clone())
                });
                state.asks.push(Some(Ask {
                    kind: AskKind::Confirm {
                        command,
                        reason: default_reason,
                        reply,
                    },
                    remote,
                }));
                continue;
            }
            Pending::Gate {
                phase,
                content,
                reply,
            } => AskKind::Gate {
                phase,
                content,
                reply,
            },
        };
        state.asks.push(Some(Ask { kind, remote: None }));
    }

    if ended {
        state.session = None;
    }
    push_all(state);
}

fn push_all(state: &State) {
    push_run(state);
    push_approvals(state);
    push_plan(state);
    push_board(state);
}

fn push_run(state: &State) {
    send(&PluginMessage::PanelContent {
        panel: RUN.to_string(),
        content: ui::run_panel(
            &state.rows,
            state.session.is_some(),
            state.workspace.is_some(),
            kind_label(state.kind),
            state.remote_line.as_deref(),
        ),
        // A streaming feed that does not follow its own tail is unusable.
        scroll: Some(sc_plugin_proto::Scroll::Bottom),
    });
}

fn push_approvals(state: &State) {
    let asks: Vec<ui::Ask> = state
        .asks
        .iter()
        .enumerate()
        .filter_map(|(id, slot)| {
            let ask = slot.as_ref()?;
            Some(ui::Ask {
                id,
                kind: match &ask.kind {
                    AskKind::Confirm {
                        command, reason, ..
                    } => ui::AskKind::Confirm {
                        command: command.clone(),
                        reason: reason.clone(),
                    },
                    AskKind::Gate { phase, content, .. } => ui::AskKind::Gate {
                        phase: format!("{phase:?}"),
                        excerpt: excerpt(content),
                    },
                },
            })
        })
        .collect();
    send(&PluginMessage::PanelContent {
        panel: APPROVALS.to_string(),
        content: ui::approvals_panel(&asks),
        scroll: None,
    });
}

fn push_plan(state: &State) {
    let steps: Vec<(String, bool)> = state
        .plan
        .steps()
        .iter()
        .map(|s| (format!("{:?}", s.phase), s.done))
        .collect();
    send(&PluginMessage::PanelContent {
        panel: PLAN.to_string(),
        content: ui::plan_panel(&steps),
        scroll: None,
    });
}

fn push_board(state: &State) {
    send(&PluginMessage::PanelContent {
        panel: BOARD.to_string(),
        content: ui::board_panel(state.board.rows(), state.session.is_some()),
        scroll: None,
    });
}

/// The first slice of an artifact, for the gate card.
///
/// A phase artifact runs to thousands of words; the whole of it in an approval panel
/// buries the buttons. The file itself is already on disk — `Revise` exists precisely
/// because reading and editing it there is the real review.
fn excerpt(content: &str) -> String {
    const MAX: usize = 1200;
    let trimmed = content.trim();
    match trimmed.char_indices().nth(MAX) {
        None => trimmed.to_string(),
        Some((i, _)) => format!(
            "{}…\n\n*(truncated — the full artifact is on disk)*",
            &trimmed[..i]
        ),
    }
}

fn prefix_of(command: &str) -> String {
    match command.find(' ') {
        Some(i) => command[..=i].to_string(),
        None => command.to_string(),
    }
}

fn kind_label(k: RunKind) -> &'static str {
    match k {
        RunKind::Agent => "Agent",
        RunKind::Swarm => "Swarm",
        RunKind::Tdd => "TDD",
        RunKind::SequentialBuild => "Sequential build",
        RunKind::Iterate => "Iterate",
        RunKind::Plan => "Plan",
        RunKind::StagedBuild => "Staged build",
    }
}

fn kind_from_label(s: &str) -> Option<RunKind> {
    Some(match s {
        "Agent" => RunKind::Agent,
        "Swarm" => RunKind::Swarm,
        "TDD" => RunKind::Tdd,
        "Sequential build" => RunKind::SequentialBuild,
        "Iterate" => RunKind::Iterate,
        "Plan" => RunKind::Plan,
        "Staged build" => RunKind::StagedBuild,
        _ => return None,
    })
}

/// What this plugin contributes.
fn manifest() -> Manifest {
    Manifest {
        id: "agent".to_string(),
        name: "Agent".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocol_version: PROTOCOL_VERSION,
        panels: vec![
            PanelDecl {
                id: RUN.to_string(),
                title: "Agent".to_string(),
            },
            PanelDecl {
                id: APPROVALS.to_string(),
                title: "Approvals".to_string(),
            },
            PanelDecl {
                id: PLAN.to_string(),
                title: "Plan".to_string(),
            },
            PanelDecl {
                id: BOARD.to_string(),
                title: "Swarm board".to_string(),
            },
        ],
        commands: vec![
            cmd("agent.run", "Agent: run"),
            cmd("agent.stop", "Agent: stop"),
            cmd("agent.clear", "Agent: clear the feed"),
            cmd("agent.set-kind", "Agent: choose run kind"),
            cmd("agent.answer", "Agent: answer a pending decision"),
        ],
        // NONE, and deliberately: the agent reads and writes files through its own tools,
        // which is how it always worked. Spec 25's commitment is that the agent gets no
        // privileged channel — it waits for the same capabilities as any other plugin.
        capabilities: Vec::new(),
        subscriptions: vec![Subscription::WorkspaceChanged],
    }
}

fn cmd(id: &str, title: &str) -> CommandDecl {
    CommandDecl {
        id: id.to_string(),
        title: title.to_string(),
    }
}

/// Write one message to the host.
fn send(msg: &PluginMessage) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(to_line(msg).as_bytes());
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;

    fn empty_state(session: Session) -> State {
        State {
            workspace: Some(std::env::temp_dir()),
            session: Some(session),
            rows: Vec::new(),
            kind: RunKind::Iterate,
            asks: Vec::new(),
            plan: Plan::default(),
            board: SwarmBoard::default(),
            remote: None,
            remote_line: None,
            phone: PhoneChat::default(),
        }
    }

    /// **The bug this file fixed.** A run blocked on an approval must surface it even when
    /// the host writes nothing — the agent plugin subscribes to no buffer/selection stream,
    /// so once a run starts from the composer there may be no further host message, ever,
    /// until the user answers a question they were never shown. Previously `drain` only ran
    /// after a host line, so a `Pending` sitting in the channel was invisible: `state.asks`
    /// stayed empty and the approvals panel kept saying "Nothing waiting" forever.
    ///
    /// No child process and no model backend: the worker side of the `Pending` channel is
    /// fed directly, standing in for a run that is really blocked on `ChannelConfirmer`.
    #[test]
    fn a_pending_ask_surfaces_on_a_timeout_with_no_host_message() {
        let (_ev_tx, ev_rx) = mpsc::channel();
        let (pending_tx, pending_rx) = mpsc::channel();
        let mut state = empty_state(Session::from_channels(ev_rx, pending_rx));

        let (reply_tx, _reply_rx) = mpsc::channel();
        pending_tx
            .send(Pending::Confirm {
                command: "rm -rf build".to_string(),
                default_reason: "shell blocked".to_string(),
                reply: reply_tx,
            })
            .expect("pending channel is open");

        // The host side: kept open but never written to, exactly like a user who submitted
        // a task and is only watching, not typing or clicking elsewhere.
        let (_host_tx, host_rx) = mpsc::channel::<String>();

        let start = Instant::now();
        assert!(tick(&host_rx, &mut state), "no Shutdown; must keep running");
        assert!(
            start.elapsed() >= POLL,
            "tick must actually wait out the poll interval on an idle host, not spin"
        );

        assert_eq!(
            state.asks.len(),
            1,
            "the pending confirm must reach State.asks from a bare timeout tick, \
             with no host message ever sent"
        );
    }

    /// The companion case: a run that finished while the host was silent must be noticed
    /// the same way — `state.session` drops to `None` without waiting for a host line.
    #[test]
    fn a_finished_run_is_noticed_on_a_timeout_with_no_host_message() {
        let (ev_tx, ev_rx) = mpsc::channel();
        let (_pending_tx, pending_rx) = mpsc::channel();
        let mut state = empty_state(Session::from_channels(ev_rx, pending_rx));

        ev_tx
            .send(UiEvent::Done {
                ok: true,
                summary: "done".to_string(),
            })
            .expect("event channel is open");

        let (_host_tx, host_rx) = mpsc::channel::<String>();
        assert!(tick(&host_rx, &mut state));
        assert!(
            state.session.is_none(),
            "a terminal UiEvent drained on a timeout must end the session"
        );
    }

    /// A mirror with no socket and no Tailscale lookup: the tests drive it through
    /// `inject` and the confirmer, the same seams the HTTP routes use.
    fn with_remote(mut state: State) -> State {
        state.remote = Some(Remote {
            mirror: sc_web::RemoteMirror::new(),
            url: String::new(),
        });
        state
    }

    fn running_with_a_confirm() -> (
        State,
        mpsc::Receiver<Confirmation>,
        Sender<Pending>,
        Sender<UiEvent>,
    ) {
        let (ev_tx, ev_rx) = mpsc::channel();
        let (pending_tx, pending_rx) = mpsc::channel();
        let mut state = with_remote(empty_state(Session::from_channels(ev_rx, pending_rx)));
        let (reply_tx, reply_rx) = mpsc::channel();
        pending_tx
            .send(Pending::Confirm {
                command: "cargo test".to_string(),
                default_reason: "shell blocked".to_string(),
                reply: reply_tx,
            })
            .unwrap();
        drain(&mut state);
        (state, reply_rx, pending_tx, ev_tx)
    }

    fn remote_id(state: &State) -> u64 {
        state.asks[0]
            .as_ref()
            .and_then(|a| a.remote)
            .expect("the confirm was registered with the mirror")
    }

    /// A phone approval reaches the blocked worker, and the desktop's copy of the prompt goes
    /// away on the next tick instead of staying clickable.
    #[test]
    fn a_phone_approval_unblocks_the_worker_and_clears_the_local_ask() {
        let (mut state, reply_rx, _p, _e) = running_with_a_confirm();
        let id = remote_id(&state);

        let confirmer = state.remote.as_ref().unwrap().mirror.confirmer().clone();
        assert!(confirmer.resolve(id, Confirmation::AllowOnce));
        assert_eq!(reply_rx.try_recv().unwrap(), Confirmation::AllowOnce);

        pump_remote(&mut state);
        assert!(
            state.asks.iter().all(Option::is_none),
            "the answered ask must leave the panel"
        );
    }

    /// The other direction: answering on the desktop settles the phone's copy, so a late
    /// phone tap cannot answer the same command again.
    #[test]
    fn a_local_answer_settles_the_phone_copy() {
        let (mut state, reply_rx, _p, _e) = running_with_a_confirm();
        let id = remote_id(&state);

        answer(&mut state, &["0".to_string(), "allow-once".to_string()]);
        assert_eq!(reply_rx.try_recv().unwrap(), Confirmation::AllowOnce);
        let confirmer = state.remote.as_ref().unwrap().mirror.confirmer();
        assert!(!confirmer.is_pending(id));
        assert!(!confirmer.resolve(id, Confirmation::Deny("late".into())));
    }

    /// A phone message while a run is live must not start a second one.
    #[test]
    fn a_phone_message_while_busy_starts_nothing() {
        let (mut state, _reply_rx, _p, _e) = running_with_a_confirm();
        let rows_before = state.rows.len();
        state
            .remote
            .as_ref()
            .unwrap()
            .mirror
            .inject(InboundCmd::Chat("another task".into()));
        pump_remote(&mut state);
        assert!(
            state.session.is_some(),
            "the original run is still the one in flight"
        );
        assert_eq!(state.rows.len(), rows_before, "no new task row");
        assert!(state.asks[0].is_some(), "the pending ask is untouched");
    }

    /// Phone stop cancels the run and unblocks the worker — through the phone's copy of the
    /// reply sender too, which dropping our own would not reach.
    #[test]
    fn a_phone_cancel_stops_the_run_and_denies_the_worker() {
        let (mut state, reply_rx, _p, _e) = running_with_a_confirm();
        state
            .remote
            .as_ref()
            .unwrap()
            .mirror
            .inject(InboundCmd::Cancel);
        pump_remote(&mut state);
        assert!(state.session.is_none());
        assert!(state.asks.is_empty());
        assert!(matches!(reply_rx.try_recv(), Ok(Confirmation::Deny(_))));
    }

    // ── The phone's classified chat ─────────────────────────────────────────────

    /// A mirror-serving state with no run and NO project: an approved offer that reaches
    /// `start` stops at "open a project first" instead of spawning a real agent run.
    fn idle_phone() -> State {
        let (_e, ev_rx) = mpsc::channel();
        let (_p, pending_rx) = mpsc::channel();
        let mut state = with_remote(empty_state(Session::from_channels(ev_rx, pending_rx)));
        state.session = None;
        state.workspace = None;
        state
    }

    /// Hand the phone a finished chat turn that produced `events`, and pump it.
    fn feed(state: &mut State, events: Vec<ChatEvent>) {
        let (tx, rx) = mpsc::channel();
        for e in events {
            tx.send(e).unwrap();
        }
        drop(tx);
        let turn = ChatSession::from_events(rx);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !turn.is_finished() {
            assert!(Instant::now() < deadline, "the stub worker never finished");
            std::thread::yield_now();
        }
        state.phone.turn = Some(turn);
        pump_phone(state);
    }

    /// What the phone shows: (role, text) for every chat line.
    fn phone_lines(state: &State) -> Vec<(String, String)> {
        let (events, _, _) = state.remote.as_ref().unwrap().mirror.since(0);
        events
            .into_iter()
            .filter_map(|e| match e {
                sc_core::AgentEvent::ChatMessage { role, text } => Some((role, text)),
                _ => None,
            })
            .collect()
    }

    /// The id of the confirm card the phone is showing, if one is still open.
    fn open_card(state: &State) -> Option<u64> {
        let mirror = &state.remote.as_ref().unwrap().mirror;
        let (events, _, _) = mirror.since(0);
        events.into_iter().rev().find_map(|e| match e {
            sc_core::AgentEvent::ConfirmPending { id, .. } if mirror.confirmer().is_pending(id) => {
                Some(id)
            }
            _ => None,
        })
    }

    fn reply(text: &str) -> ChatEvent {
        ChatEvent::Reply {
            text: text.to_string(),
            intent: None,
            truncated: false,
        }
    }

    /// **The bug this replaced.** "hi" from the phone started an edit run that wrote
    /// `//! hi` into a source file. Classified as chat, it is answered and nothing runs.
    #[test]
    fn a_phone_chat_is_answered_and_starts_nothing() {
        let mut state = idle_phone();
        feed(
            &mut state,
            vec![
                ChatEvent::Token("hel".into()),
                ChatEvent::Token("lo".into()),
                reply("hello"),
            ],
        );
        assert!(state.session.is_none(), "a chat must never start a run");
        assert!(state.phone.turn.is_none(), "the finished turn is cleared");
        assert!(state.phone.offer.is_none());
        assert!(phone_lines(&state).contains(&("agent".into(), "hello".into())));
    }

    /// A change request arrives as a card, and only the phone's yes reaches `start`.
    #[test]
    fn an_edit_offer_waits_for_the_phone_to_approve() {
        let mut state = idle_phone();
        feed(
            &mut state,
            vec![
                reply("approve it"),
                ChatEvent::ProposedFix("add a comment".into()),
            ],
        );
        assert!(state.session.is_none(), "an offer is not a run");
        let id = open_card(&state).expect("the phone shows a card");

        pump_phone(&mut state);
        assert!(state.phone.offer.is_some(), "still waiting for an answer");

        let confirmer = state.remote.as_ref().unwrap().mirror.confirmer();
        assert!(confirmer.resolve(id, Confirmation::AllowOnce));
        pump_phone(&mut state);
        assert!(state.phone.offer.is_none());
        let texts: Vec<_> = state.rows.iter().map(|r| format!("{r:?}")).collect();
        assert!(
            texts.iter().any(|t| t.contains("approved from phone")),
            "{texts:?}"
        );
        // `start` ran — and, with no project in this test, refused to spawn.
        assert!(texts.iter().any(|t| t.contains("open a project first")));
    }

    #[test]
    fn a_denied_offer_starts_nothing() {
        let mut state = idle_phone();
        feed(
            &mut state,
            vec![ChatEvent::ProposedFix("add a comment".into())],
        );
        let id = open_card(&state).unwrap();
        let confirmer = state.remote.as_ref().unwrap().mirror.confirmer();
        assert!(confirmer.resolve(id, Confirmation::Deny("no".into())));
        pump_phone(&mut state);
        assert!(state.phone.offer.is_none());
        assert!(state
            .rows
            .iter()
            .all(|r| !format!("{r:?}").contains("approved")));
        assert!(phone_lines(&state).contains(&("system".into(), "ok — not doing it".into())));
    }

    /// Stop from the phone withdraws the card, and the withdrawal is not read as a no.
    #[test]
    fn a_phone_stop_withdraws_an_open_offer() {
        let mut state = idle_phone();
        feed(
            &mut state,
            vec![ChatEvent::ProposedFix("add a comment".into())],
        );
        assert!(open_card(&state).is_some());
        state
            .remote
            .as_ref()
            .unwrap()
            .mirror
            .inject(InboundCmd::Cancel);
        pump_remote(&mut state);
        pump_phone(&mut state);
        assert!(state.phone.offer.is_none());
        assert!(open_card(&state).is_none(), "the card is settled");
        assert!(!phone_lines(&state).contains(&("system".into(), "ok — not doing it".into())));
    }

    /// The phone shows Stop while the mirror is not done. Chat is not a run, and a Stop with
    /// nothing running must still settle it — the phone sat on Stop with no way out.
    #[test]
    fn a_phone_with_nothing_running_is_never_stuck_on_stop() {
        let mut state = idle_phone();
        let done = |state: &State| state.remote.as_ref().unwrap().mirror.since(0).2;
        feed(&mut state, vec![reply("hello")]);
        assert!(done(&state), "a chat turn is not a run");

        state
            .remote
            .as_ref()
            .unwrap()
            .mirror
            .push(sc_core::AgentEvent::RunStarted {
                task: "t".into(),
                prompt_budget: 100,
            });
        assert!(!done(&state));
        state
            .remote
            .as_ref()
            .unwrap()
            .mirror
            .inject(InboundCmd::Cancel);
        pump_remote(&mut state);
        assert!(
            done(&state),
            "Stop settles the phone even with no session to cancel"
        );
        assert!(phone_lines(&state).contains(&("system".into(), "nothing running".into())));
    }
}

//! **The phone mirror** (spec 18): the agent's live session, served to a phone over the
//! Tailscale tunnel.
//!
//! This lived in `sc-win` until the agent moved out of the editor; it lives here now
//! because the run it mirrors does. The server and its wire shape are `sc-web`'s
//! [`RemoteMirror`] unchanged, so the Android app needs nothing new.
//!
//! # stdout is the protocol
//!
//! The desktop version announced its URL with `println!`. In a plugin that line would land
//! in the host's JSON stream and kill the plugin. Nothing here writes to stdout: the URL is
//! returned, and the caller shows it through the protocol (log, notification, panel).

use std::time::{Duration, Instant};

use sc_core::AgentEvent;
use sc_web::RemoteMirror;

use crate::UiEvent;

/// A started mirror: the shared handle, and the URL (token included) a phone opens.
pub struct Remote {
    pub mirror: RemoteMirror,
    pub url: String,
}

impl Remote {
    /// Bind the mirror on loopback `port` and work out the URL the phone uses.
    ///
    /// A port in use is retried for two seconds first: a restarted plugin can come up before
    /// the process it replaced has let go. After that it is an error to show, never a silent
    /// move to another port — `tailscale serve` forwards to this one, so a mirror anywhere
    /// else is unreachable from the phone.
    pub fn start(port: u16) -> Result<Self, String> {
        let mirror = RemoteMirror::new();
        let token = sc_web::mint_token();
        let deadline = Instant::now() + Duration::from_secs(2);
        let local = loop {
            match sc_web::start_mirror(mirror.clone(), port, &token) {
                Ok(url) => break url,
                Err(e)
                    if e.kind() == std::io::ErrorKind::AddrInUse && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                    return Err(format!(
                        "remote mirror not started: 127.0.0.1:{port} is in use \
                         (another Smart Coder?) — set SC_REMOTE_PORT to use another"
                    ))
                }
                Err(e) => return Err(format!("remote mirror not started: {e}")),
            }
        };
        // The Tailscale HTTPS name is what the phone actually opens; loopback is the fallback
        // for a machine without Tailscale, useful only on the box itself.
        let base = match tailnet_host() {
            Some(host) => format!("https://{host}:{port}"),
            None => local,
        };
        let url = format!("{base}/?k={token}");
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // The token changes every launch; the record is how the user finds today's URL.
        sc_craft_ui::persist::record_session(&url, port, std::process::id(), started);
        Ok(Self { mirror, url })
    }

    /// Copy one run event to the phone. Agent events go as they are; the end of a run
    /// becomes a note so the phone's log still shows where each run stopped. Swarm and
    /// phase events are not mirrored — the Android app has no view for them.
    pub fn tee(&self, ev: &UiEvent) {
        match ev {
            UiEvent::Agent(e) => self.mirror.push(e.clone()),
            UiEvent::Done { summary, .. } => {
                self.note(format!("run finished: {summary}"));
                self.mirror.settle();
            }
            UiEvent::Failed(why) => {
                self.note(format!("run failed: {why}"));
                self.mirror.settle();
            }
            UiEvent::Swarm(_) | UiEvent::Phase { .. } => {}
        }
    }

    /// A line in the phone's log from the desktop side.
    pub fn note(&self, text: impl Into<String>) {
        self.push_chat("system", text);
    }

    /// A chat line with an explicit role (`"you"` for a task the user started).
    pub fn push_chat(&self, role: &str, text: impl Into<String>) {
        self.mirror.push(AgentEvent::ChatMessage {
            role: role.to_string(),
            text: text.into(),
        });
    }
}

/// This machine's Tailscale MagicDNS name (`my-pc.tailXXXX.ts.net`), or `None` without
/// Tailscale.
fn tailnet_host() -> Option<String> {
    let out = crate::proc::command("tailscale")
        .args(["status", "--json"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let name = v.get("Self")?.get("DNSName")?.as_str()?;
    Some(name.trim_end_matches('.').to_string()).filter(|s| !s.is_empty())
}

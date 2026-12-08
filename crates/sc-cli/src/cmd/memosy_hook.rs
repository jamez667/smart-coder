//! Notifies the Memosy desktop host app of `smart-coder agent`'s idle/done state,
//! the same way Claude Code's and `pi`'s hooks integrate with it: a flat JSON POST
//! per lifecycle event (`UserPromptSubmit` right before a turn starts running,
//! `Stop` right after it ends) so the host can show the session as busy or idle.
//!
//! No-op unless the host is actually there: `MEMOSY_HOOK_URL` unset/empty disables
//! this outright (the common case — running `agent` standalone, with no Memosy
//! process around to listen). Any failure (host down, timeout, non-2xx) is logged
//! to stderr and swallowed — a notification hook must never crash or block the
//! agent loop over a POST.

use std::time::Duration;

/// POST one hook event to the Memosy host, if configured. `extra` is folded into the
/// JSON body alongside `hook_event_name`, e.g. `{"last_assistant_message": "..."}` for
/// `Stop`.
pub fn post_hook(event_name: &str, extra: serde_json::Value) {
    let Ok(url) = std::env::var("MEMOSY_HOOK_URL") else {
        return;
    };
    if url.trim().is_empty() {
        return;
    }
    let token = std::env::var("MEMOSY_AGENT_TOKEN").unwrap_or_default();

    let mut body = serde_json::json!({ "hook_event_name": event_name });
    if let (Some(body_map), Some(extra_map)) = (body.as_object_mut(), extra.as_object()) {
        for (k, v) in extra_map {
            body_map.insert(k.clone(), v.clone());
        }
    }

    let event_name = event_name.to_string();
    // Fire-and-forget on its own thread: a slow/dead host must never stall the turn
    // that is about to run (or just finished running).
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(2)))
            .build()
            .into();
        let result = agent
            .post(&url)
            .header("Content-Type", "application/json")
            .header("X-Memosy-Token", &token)
            .send_json(&body);
        if let Err(e) = result {
            eprintln!("memosy hook {event_name}: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_op_without_a_configured_url() {
        // Safety: these tests run with `cargo test`'s per-process env, not shared
        // with the suite's other threads' assumptions about this var.
        std::env::remove_var("MEMOSY_HOOK_URL");
        // Must not panic, spawn a hung thread, or otherwise misbehave with nothing configured.
        post_hook("UserPromptSubmit", serde_json::json!({}));
    }
}

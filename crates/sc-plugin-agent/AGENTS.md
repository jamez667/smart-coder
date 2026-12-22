# sc-plugin-agent

The agent plugin: subprocess, talks JSON-RPC to the editor host over stdio (`sc-plugin-proto`). Owns its own model/connection config, the planner/coder/advisor stage routing, and the optional remote-mirror feature.

## Connection & stage routing (`src/config/`)

- `UiConfig` has two layers: `local_conn`/`gemini_conn` (`Connection { base_url, key }`) plus per-stage `Provider` routing (`coder_provider`, `planner_provider`, `advisor_provider`) is the *authoring* surface the settings panel edits; `UiConfig::resolve_stages` flattens that into the legacy scalar fields (`base_url`, `key`, `orchestrator_*`, `advisor_url`) that `backend()`/`orchestrator()`/`advisor()` and the CLI actually consume. This is deliberately additive — add a new connection/provider by extending the authoring layer, don't touch the resolved scalars or their downstream readers.
- `GEMINI_OPENAI_BASE_URL` (`config/file.rs`) is Gemini's OpenAI-compatible endpoint default for `gemini_conn`.
- The settings UI itself lives in a different crate (`sc-win`'s `view_settings_body` in `app/view_menus.rs` / `app/view_panels.rs`) — if you add a config field here, you also need to wire its editor there; the two crates don't share a type, only serialized config.

## Remote mirror (Android/Tailscale)

- The server must bind `127.0.0.1` only; `tailscale serve --bg --https=<port> http://127.0.0.1:<port>` is what exposes it to the Tailscale network — Tailscale is used only for this one Android remote-mirror connection, nothing else in the repo depends on it.
- Treat remote-originated messages as lower-trust than local ones (classify/validate before acting), per the feature's phone-input safety rule.

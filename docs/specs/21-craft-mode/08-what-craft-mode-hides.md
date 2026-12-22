## What Craft mode hides

Precise, because "hide the AI bits" is not implementable as written. The
surfaces below are absent in Craft mode, all of them Assistant-only today:

| Surface | Where |
| --- | --- |
| Chat panel, turns, streaming bubble, composer | `app/view_menus.rs` |
| Proposed-file Apply / Breakdown / Build cards | `app/view_menus.rs` |
| Proposed-command Run card | `app/view_menus.rs` |
| Gate controls (Approve / Send back / Abort), both placements | `app/view_menus.rs`, `app/view_code.rs` |
| Shell-confirm approval gatebar | `app/view_menus.rs`, `bridge.rs` (crate root) |
| Backend health badge | `app/view_panels.rs` |
| Settings → Connections and Routing tabs | `app/view_menus.rs` |
| Step-flow phase strip | `app/view_panels.rs` |
| Swarm topology canvas and coder I/O | `app/view_menus.rs`, `canvas.rs` (crate root) |
| Build and Verification bottom tabs | `app/view_panels.rs` |
| Line-comment → triage → auto-fix | `app/view_panels.rs`, `app/logic_a.rs` |
| Compliance model picker (forced to `None`) | `app/view_comply.rs` |
| Remote mirror | the agent plugin (`sc-plugin-agent/src/remote.rs`) |

Everything else — file tree, git panel and diff engine, terminal and its sandbox,
code review view, minimap, tabs, menu bar, recents, settings shell, splits — is
already model-independent and stays.

Two subtleties worth stating, since both are places where a naive
hide-the-widget implementation would leave something broken:

- **Line comments are not purely an AI feature.** They are also how *Send back*
  harvests revision notes. Removing the auto-fix path in Craft mode must not
  break the review view's comment display in Assistant mode.
- **The Settings modal shell is generic; only its contents are model config.**
  Craft mode keeps Settings and shows the mode toggle, editor preferences and
  layout — not an empty dialogue.


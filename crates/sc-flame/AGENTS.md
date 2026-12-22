# sc-flame

Pure, dependency-light folded-stack profile parser (`parse_folded` in `src/lib.rs`) shared by two very different consumers — keep it free of GUI and agent-tool dependencies.

- `sc-tools/src/builtin/flame.rs` wraps it as the `profile_hotspots` agent tool (`parse_folded` + `hot_frames`) — text in, ranked hotspots out.
- `sc-craft-ui`'s `flame.rs`/`flamecanvas.rs`/`flame/` render the same data as an interactive panel; `sc-win/app/logic_flame.rs` + `app/view_flame.rs` wire that panel into the desktop app's `Message`/`App`.
- If you change `Profile`'s shape, update both consumers — there's no shared "view model" layer between them.

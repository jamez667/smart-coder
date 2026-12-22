## Part 4 — Modular panels

The requested behaviour: **panels arrange like VS Code — one column, two, three,
the user's choice.**

### Why the current layout can't express that

`view()` hardcodes three children in a row — explorer, centre, code — with the
explorer pinned at 20% and `chat_frac` splitting the remaining 800 portions
([`app/view_core.rs`](../../crates/sc-win/src/app/view_core.rs)). Drag handling
in [`app/update.rs`](../../crates/sc-win/src/app/update.rs) carries literal
geometry (`0.20 * window_w`) and a hand-summed stack of chrome constants to
guess the explorer's height. Panel identity is *positional*: each
`view_*` method has a different signature and applies its own sizing internally.

So "hide the chat column and give the space to the editor" is a special case in
a layout that has only special cases. The user asked for the general thing
instead, which is the right instinct — it makes Craft mode fall out as data
rather than as a branch.

### The shape

A recursive layout tree, persisted:

```
Layout := Leaf(PanelKind)
        | Split { id: String, axis: Horizontal | Vertical, a: Layout, b: Layout }

PanelKind := Files | Git | Editor(EditorId) | Bottom | Chat | Claude | Flame
```

`Editor` is the one kind that may appear **more than once** in a tree, and its
`EditorId` keys the pane holding that strip's tabs. Every other panel renders one
piece of app state, so a second copy would be the same view twice. `EditorId::FIRST`
serialises as the bare `editor` the app already persisted, so existing layouts —
and the split ids in `splits.json` that are built from slugs — load unchanged.
See "Several editor panes" below.

Two details settled during implementation, both load-bearing:

**The fraction is not in the tree.** A node carries a stable `id`, and the
fraction lives in the existing `SplitStore` (`id → f32`, with its NaN/range
rejection). That keeps `Layout` a pure `Eq` structure — whole trees can be
compared in tests — and it is what makes the migration free: reusing the ids the
app already persisted means an upgrading user's divider positions load straight
into the new tree with no migration code.

**Terminal is not a panel.** It is a tab inside `Bottom`, alongside Problems, so
the bottom strip is one leaf. Making every bottom tab its own panel would have
put four near-empty panels in the tree to no benefit.

Requirements this imposes:

- **Uniform panel signature.** `fn view_panel(&self, kind: PanelKind) -> Element`.
  Sizing is applied by the tree walker, never by the panel itself.
- **Per-node drag state.** Replace the two bespoke fields and two bespoke
  messages with `dragging: Option<(NodeId, Axis, f32)>` for divider drags.
  Picking a panel *up* is a second, separate state — `drag: Option<DragSubject>`,
  one field covering both a panel carried by its header and a tab carried out of
  its strip, so the shared drop machinery can never be handed two things in
  flight at once.
- **Real bounds, not guessed ones.** The hardcoded `0.20 * window_w` and the
  chrome-constant arithmetic must go; each split node needs its actual rect.
  This is the one genuinely fiddly part, since iced does not hand bounds back
  from a `mouse_area` — it needs a bounds-reporting mechanism per pane.
- **`splits.rs` needs essentially no change.** It is already an arbitrary
  `id → fraction` map with NaN/out-of-range rejection, which is exactly a tree's
  persistence layer. Keyed by node id, it just works.

### Several editor panes

One editor was a limit of the model, not a decision. The gesture users expect is
VS Code's: **drag a tab out to open a second editor, drag it back to close that
one.** That requires editor panes to have identity, which the rest of the tree
does not need.

**Panes are keyed by `EditorId`, and ids are never reused.** A monotonic
allocator means a stale id — one left in a queued `Task`, or in a `PanelSlot`
persisted before a pane closed — resolves to nothing, rather than silently
addressing a *different* pane that inherited the number. `EditorPane` owns what
is genuinely per-pane: its tabs, selected file, scroll position, viewport, diff
and comment state. `App` keeps what is per-*file* — the save-conflict slot, the
git status map — because those are path-keyed, which the next rule is what makes
sound.

**A file may be open in exactly one pane.** Asking for one already open elsewhere
focuses that pane. This is a data-loss rule, not a preference: a `Tab` owns its
live buffer, so two tabs on one path means two buffers, two disk stamps, and one
path-keyed conflict slot between them. Edit and save in A, then edit and save in
B, and B reports a conflict caused by you ten seconds earlier — and its Overwrite
destroys A's work. The proper fix is one document with N views, but the editor
widget owns its own cursor, scroll and undo stack; that is a larger project and
must not be smuggled inside this one. Because a tab drag is a **move**, the
natural gesture for "put this over there" still does the right thing.

**A tab drag resolves to a pane, never to a tree edit of its own.**

| Released on | Result |
|---|---|
| Another pane's tab strip | A pure move. No layout change. |
| A pane edge, or a window dock band | A **new pane** opens there (`Layout::with_at_edge` for a full-span edge, `insert_at` beside a panel) and the tab moves into it. |
| Its own pane, or nothing | Nothing. |

**A `Tab` is relocated whole, never reopened.** It carries its live buffer, dirty
flag and disk stamp, so re-opening it at the destination would discard unsaved
edits and re-read from disk — silent data loss dressed up as a layout gesture.

**Emptied panes close; the last pane never does.** A pane that empties without
closing is a dead rectangle you cannot get rid of: there is no tab in it to drag,
and its only remaining affordance is the View menu. Pruning lives in one function
called after anything that removes a tab, because a *drag* empties a pane without
any close path running. The last pane survives however empty — the same rule as
"never hide the last editor", since an IDE with nowhere to open a file is a broken
window rather than a layout choice. Focus is retargeted **only** when the pane it
pointed at is actually gone.

Because these invariants are the kind a "remember to call X afterwards"
convention lets rot, a debug-only assertion checks them at the end of every
update: every editor leaf has a pane, focus points at a live pane, no pane is
empty unless it is the only one, and no path is open twice.

**Splitting a single-tab pane makes an empty second pane** rather than moving the
tab. Moving a pane's only tab would empty it, and pruning would then close it —
collapsing straight back to one pane.

### How mode uses it

Craft mode ships a **default layout without an Assistant panel in it** — explorer
plus editor, terminal below. Assistant mode's default is today's three-column
arrangement. Both are just trees; neither is privileged.

Switching mode does not destroy the other mode's arrangement. Persist a layout
*per mode*, so a user who toggles back and forth finds each as they left it.

If a Craft-mode layout somehow contains an Assistant panel — a config edited by
hand, a layout carried across a mode switch — the tree walker **omits it and
rebalances**, rather than rendering an empty frame or refusing to start. Same
rule as a corrupt split fraction: fall back, never wedge.


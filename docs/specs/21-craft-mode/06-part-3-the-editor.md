## Part 3 — The editor

**Before this spec, `sc-win` had no editor.** The CODE pane was
`container(text(...))` rows with a mouse-drag line selection used for
*commenting* ([`view_code.rs`](../../crates/sc-win/src/app/view_code.rs)): no
caret, no keyboard path into the buffer, no dirty state, no save.
[`lib.rs`](../../crates/sc-win/src/lib.rs) said "no code editor" outright. The
only `text_editor` in the crate rendered chat bubbles and deliberately discarded
edits.

So this was new construction, and it was the majority of the work.

### The pane splits in two

The existing read-only pane is not a failed editor — it is a **review surface**,
and a good one. It interleaves widgets *between* code lines: red removed-line
rows, revert-block bars, stored inline comments, the open comment box, and
per-line background washes for diff state and the pulsing agent-working range.
An `iced::text_editor` is a single leaf widget and can do none of that.

Trying to make one widget serve both purposes is where this design would fail.
Instead:

| | **Review view** (exists) | **Edit view** (new) |
| --- | --- | --- |
| Widget | per-line `container(text)` rows | `iced::widget::text_editor` |
| Purpose | reading a diff, line comments, gates | typing |
| Caret | none | yes |
| Inline widgets | yes — comments, revert bars | no |
| Per-line wash | yes — diff/working colour | no (see below) |
| Available in Craft mode | yes (git diffs still matter) | yes |

A tab is in one view or the other, switchable, and the choice is remembered per
tab. Defaults that match intent: opening a file from the **file tree** opens the
edit view; opening one from the **git panel** or via `follow_agent` opens the
review view. In Craft mode the review view is still reachable — reading a diff
has nothing to do with models — but the default everywhere is edit.

This preserves every existing Assistant-mode behaviour untouched, which is the
main risk this spec has to manage. Line comments, send-back harvesting, the
minimap viewport box, `scroll_code_to_line`, gate buttons on the tab strip: all
continue to work in the review view exactly as they do now.

### Tabs become real

`open_tabs: Vec<String>` — bare paths, with all editor state global to the pane —
cannot survive an editor. Switching tabs currently resets scroll to top; with
unsaved buffers it would lose work.

Promote to a per-tab struct owning:

- `path`
- `content: text_editor::Content` — the buffer
- `dirty: bool`
- `view: TabView` — edit or review
- cursor position and scroll offset
- `disk_mtime` and the bytes-on-open hash, for conflict detection (below)
- undo/redo — whatever `text_editor::Content` provides natively, not a bespoke
  stack

Tab strip shows a dirty marker. Closing a dirty tab prompts; closing the window
with dirty tabs prompts once, listing them.

**The window-close prompt needs two halves and is useless with one.**
`exit_on_close_request(false)` makes iced hand over the request instead of
obeying it, and a `CloseRequested` subscription arm turns it into a message; with
the flag alone the window becomes unclosable, and with the arm alone the close
still happens. The title-bar ● is a *warning*, not a guard — it was for a while
mistaken for one, on the belief that an OS close could not be intercepted.

The prompt **names the files**, in full relative paths rather than basenames. "You
have unsaved changes" alone makes the user guess what they are about to lose, and
with several panes open the dirty buffer is frequently not the one on screen —
which is also when two same-named files from different directories need telling
apart. Save-all writes every dirty buffer in every pane, and **a refused save
cancels the quit**: a save-conflict must not be steamrolled by the quit it was
blocking.

This is also why `save_tab` addresses the pane that *holds* the path rather than
the focused one. Saving a background pane's buffer was previously a silent no-op,
which the save-all path made reachable.

**A tab is also the handle you drag it by, so neither its label nor its ✕ may be
a `button`.** A button calls `shell.capture_event()` on press, and `mouse_area`
skips its own handler once a child has captured — so a button anywhere inside a
tab swallows the drag before it begins. The label is a plain container; the ✕ is
an inner `mouse_area`, which fires without capturing and so lets the outer one
see the press too.

Selection therefore happens on **a release that never moved**, not on press.
Selecting on press would switch you to the tab you were about to drag away, which
reads as a flicker at the start of every drag. Movement is measured against a 4px
threshold: a tab has two jobs where a panel header has one, and without a
threshold every click is a one-pixel drag.

The threshold is measured against the app's window-space cursor position, **never
against a position reported by the tab's own `mouse_area`**. A `mouse_area` inside
a `scrollable` receives *content-space* coordinates — iced translates the cursor
by the scroll offset before handing it down — so the two are different frames of
reference. For the same reason, dropping a tab on another pane's strip **appends**
it; choosing a position within the strip is deferred, since resolving an index
needs that same untracked offset.

### Data-loss hazards that must be fixed first

`CodeView` was written for a viewer, and three of its properties become
**silent data corruption** the moment a save path exists. These are not polish;
they are correctness blockers and the editor must not ship without them
resolved.

1. **`MAX_LINES = 4000` truncation.** Files past 4000 lines are *not fully in
   memory*. Saving such a buffer destroys everything after line 4000. The edit
   view must load the whole file, or refuse to open the file for editing at all
   and say so. Truncation is acceptable in the review view (it only reads);
   it is never acceptable in the edit view.
2. **Lossy UTF-8.** `String::from_utf8_lossy` replaces invalid sequences with
   U+FFFD. Saving round-trips that corruption onto disk. The edit view must
   detect non-UTF-8 and open read-only with an explanation rather than
   pretending.
3. **Line endings normalised away.** `.lines()` discards `\r`; the existing
   splice rejoins with `\n`. A CRLF file silently becomes LF on save — on
   Windows, in a git repo, this presents as every line changed. **Detect the
   file's dominant ending on load, store it per tab, and restore it on save.**
   This is a Windows-first client operating in a git repo; shipping an editor
   that silently rewrites every line ending is not defensible.

A fourth, from the same family: **there is no file watching anywhere in the
workspace** (`notify` is not a dependency). Today that is safe because nothing
can be dirty. With an editor, the agent writing a file you have open and
modified is a data-loss race with no guard.

The policy should follow the precedent already set by `locate_range` in
[`linecomment.rs`](../../crates/sc-win/src/linecomment.rs), which re-anchors by
content and **refuses when ambiguous rather than guessing**:

- On save, compare `disk_mtime` against the value recorded at open.
- Unchanged → write.
- Changed and the buffer is clean → reload silently.
- Changed and the buffer is dirty → **refuse, and surface the conflict.** Never
  silently clobber, in either direction.
- `follow_agent` must not steal a tab with unsaved changes.

Whether this uses polling or a `notify` watcher is an implementation choice; the
mtime check on save is the non-negotiable floor.

### Editing capability

The bar is the user's phrase — "super fast easy to use IDE" — with **fast** read
as the load-bearing word. This is an editor that opens instantly and never
stutters, not one that accumulates features.

Core, required for the mode to be worth shipping:

- Type, with caret, selection, and the standard keyboard conventions.
- Save (`Ctrl+S`); dirty state visible. (Save-all and `Ctrl+G` go-to-line were
  in this list and are deferred — see "What shipped, and what did not".)
- Multi-tab editing with per-tab cursor and scroll retained across switches.
- Undo/redo per buffer.
- Find and replace within the file (`Ctrl+F` / `Ctrl+H`), with match count.
- Go to line (`Ctrl+G`).
- New file, and save-as, from the file tree.

Deliberately deferred, and worth naming so they are decisions rather than
oversights: multi-file search-and-replace, LSP/completion/diagnostics, format-on-save,
multi-cursor, code folding, bracket matching. Each is a real feature; none is
required for "just code" to be true, and every one of them threatens *fast*.

**Syntax highlighting** came from the editor widget, not from a feature flag.
The plan was to enable `iced 0.14`'s syntect-backed highlighter; in the event
`iced-code-editor` (pinned `=0.3.11`) was adopted for the edit view and brings
highlighting, folding, undo and search with it, so no iced feature was taken.
Note that highlighting produces font and colour only — it cannot paint the
per-line background washes the review view depends on, which is a further reason
the two views stay separate.

**What shipped, and what did not.** Typing, `Ctrl+S`, per-tab cursor and scroll,
dirty markers, the close/quit prompts and the conflict refusal are all in, as are
undo/redo and find/replace — the latter two from the widget rather than from
`sc-win`. Save-all exists only as the quit prompt's *Save all and quit*; there is
no `Ctrl+Shift+S`. **Deferred rather than required:** a save-all binding,
go-to-line, and new-file/save-as from the tree. Files reach the editor through the file tree, the
git panel, or a click on a compile diagnostic.


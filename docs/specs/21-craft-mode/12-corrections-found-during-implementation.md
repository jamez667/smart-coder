## Corrections found during implementation

Two claims made earlier in this spec turned out to be wrong once the editor was
built. Both are recorded because the reasoning that produced them was sound and
would otherwise be repeated:

1. **Line endings are not a data-loss hazard in the way described above.**
   `core::text::editor::Line` carries a per-line `LineEnding` and `Content::text()`
   writes each line's own ending back, so CRLF round-trips without help. Detecting
   the dominant ending is still worth doing — a buffer that goes *mixed* mid-edit
   needs a decision — but it is an assertion, not machinery.
2. **"Use whatever undo the widget provides natively" was not possible.** iced
   0.14 provides no undo at all. This became moot when the editor widget was
   adopted (it brings its own), but the instruction as written was unfollowable.

A third hazard appeared that this spec did not anticipate, and it is the one that
actually bit: **the editor widget's `content()` rejoins its lines and drops a
trailing newline.** Nearly every source file has one, so every save would have
rewritten the last line of every file touched. Whether the file ended with a
newline is now recorded on open and restored on save. The general lesson is the
one this spec already argues — *round-trip fidelity is the property to test*,
and the test is what caught it.

Two more of the same family, both handled in
[`editbuf.rs`](../../crates/sc-win/src/editbuf.rs): a **UTF-8 BOM** is stripped
on load and restored on save (Windows tooling writes them; dropping one is a
spurious whole-file diff), and the edit ceiling is **two limits, not one** —
20 000 lines *and* 2 MiB, because a file can be short and enormous.

**The `Option`-returning builders were nearly not built.** The first
implementation used `if craft { return; }` guards at the call sites instead —
precisely the "discipline at ~15 call sites" this spec rejects. It passed its
tests, because those tests asserted on proxy state (`session.is_none()`) rather
than on construction. A spec audit caught it: five callers in `session/` and
`chat_session.rs` reached the builders unguarded, protected only by whatever
happened to sit upstream. The builders now return `Option`, the compiler found
every one of those callers, and the test asserts on construction as this spec
said it must. Recorded because the failure mode is instructive: **a guard that
works today, tested through a proxy, looks exactly like a seam that works
forever.**

Two constraints from the codebase that will bite during implementation:
[`app/logic_c.rs`](../../crates/sc-win/src/app/logic_c.rs) (806 lines) and
[`app/types.rs`](../../crates/sc-win/src/app/types.rs) (752) are the two largest
files in the `app/` module, so per-tab state and mode logic need new modules
rather than growth. And `App` is a ~90-field flat struct with no screen
enum; mode should be one field consulted by the view layer and the model seam,
not a new axis threaded through everything.


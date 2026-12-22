## Delivery

Three parts, and the ordering is not arbitrary — **the editor gates the mode**.
Shipping the toggle first produces a mode whose entire promise is "you can just
code" over an app that cannot edit a file. That is worse than not shipping it.

1. **Editor.** Per-tab state; the three data-loss fixes (truncation, encoding,
   line endings), the save-conflict guard and the close/quit prompts;
   edit/review split; typing, save, find/replace, undo. Lands in Assistant mode,
   useful immediately, independent of any mode work. (Go-to-line was in this
   list and is **deferred** — see "What shipped, and what did not" above, which
   is the later decision.)
2. **Panels.** The layout tree, uniform panel signatures, per-node drag, real
   bounds. Also useful on its own; also mode-independent.
3. **Mode.** The enum, persistence with the tri-state, the first-run modal, the
   `Option`-returning backend builders, the zero-backend-construction test, the
   per-mode default layouts.
4. **Compile & check.** Project-type detection, the Problems panel, the compile
   button, parsed clickable diagnostics; Unity first, then the toolchains that
   fall out of the same seam. Last only because it needs the editor to click
   *into* — but it is what makes Craft mode a place you can actually work, and
   it improves Assistant mode too by replacing the Verification tab's wall of
   text with a navigable list.

Each part stands alone and improves the product without the other two. Part 3 is
small once 1 and 2 exist, which is the strongest evidence the decomposition is
right.


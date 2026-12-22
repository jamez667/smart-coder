## Switching modes

Craft → Assistant and Assistant → Craft, both live, no restart:

- Craft → Assistant: subscribe the health probe, restore the Assistant layout,
  render the chat column. No model call happens until the user makes one.
- Assistant → Craft: cancel any in-flight session first, then drop the
  Assistant surfaces. A run must never survive the switch into a mode that
  claims no model is contacted.
- Unsaved editor buffers survive a mode switch in both directions. The mode
  changes what surrounds the editor, never its contents.


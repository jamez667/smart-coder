## Principle

`smart-coder` assumes you want an agent. Craft mode is the setting where you
don't — and where that answer is **honoured structurally, not cosmetically**.

The user this spec serves is not undecided. They have an opinion about language
models and it is *no*. Serving them means two things, and the second is the one
that is easy to get wrong:

1. **The model is genuinely gone.** Not hidden behind a flag while the health
   probe keeps dialling out. In Craft mode no `ModelBackend` is ever constructed,
   no HTTP request leaves the process, and that claim is enforced by a test — not
   by a promise in a settings panel.
2. **What remains is a real editor.** A mode that disables the agent and leaves
   behind a read-only file viewer is not a product, it is a broken product. Craft
   mode is only worth shipping if `sc-win` can *edit and save files* — which,
   today, it cannot.

That second point is the bulk of this spec. The toggle is a day's work. The
editor is the feature.

The framing that makes this coherent: **Craft mode is not "the app with the AI
switched off" — it is the app's other half, which happens to have been built
second.** Assistant mode is Craft mode plus an agent. Everything Craft mode has,
Assistant mode also has; a user who never touches the toggle still gains a real
editor, working panels, and find-in-file. Nothing here is a degraded path.


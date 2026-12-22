## Relationship to other specs

- The model seam this switches off is `ModelBackend` ([02](02-model-backends.md)),
  reached through `UiConfig`'s builders. Craft mode is a new consumer of that
  seam — one that declines to use it.
- The client is [12](12-platform-clients.md), which describes `sc-win` as a thin
  shell over a portable core. Craft mode is that claim tested: if the shell can
  run with the core's model path entirely unused, the seam was real.
- Removing the model from the path rather than constraining it is principle 9 of
  [00](00-overview.md) and the design of [13](13-compliance-evidence.md), applied
  at application scope instead of feature scope.
- The gates and review surfaces Craft mode hides are
  [09](09-workflow-and-checkpoints.md); the review *view* survives because
  reading a diff was never a model feature.
- The remote surface ([20](20-remote-review.md)) is refused in Craft mode: it
  exists to bring model output to a phone. The trust boundary that makes it a
  side door is [18](18-task-intake.md)'s — a surface running *away from* the
  workspace — and Craft mode declines it.
- [00](00-overview.md) needs two edits if this ships — narrowing the
  editor/IDE non-goal to third-party plugins, and admitting a target user who
  does not want an assistant. [17](17-spec-traceability.md) should catch it if
  they are missed.

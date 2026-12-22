## Relationship to the stated non-goals

This spec knowingly contradicts [00](00-overview.md), and says so rather than
quietly reinterpreting it.

- **"No editor/IDE extension"** ([00](00-overview.md), non-goals) rules out
  shipping an *IDE plugin* — a smart-coder extension living inside someone
  else's editor. That non-goal stands and this spec does not touch it. But
  `sc-win` growing a text editor of its own is a different thing, and the
  non-goal as written does read against it. **The non-goal should be narrowed**
  to "no plugin for third-party IDEs", which is what it was defending.
- **Target users** ([00](00-overview.md)) are described entirely as people who
  want an assistant. Craft mode adds one who does not. That is a real expansion
  of the product's audience and should be an explicit decision, not a side
  effect of this spec landing.

Neither is a blocker. Both are edits [00](00-overview.md) needs if this ships,
and the spec-traceability gate ([17](17-spec-traceability.md)) should be the
thing that notices if they are forgotten.


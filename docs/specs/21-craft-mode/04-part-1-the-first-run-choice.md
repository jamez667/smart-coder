## Part 1 — The first-run choice

### Behaviour

On a launch where no mode has ever been chosen, `sc-win` presents a modal before
the main window is usable. It is not dismissable by clicking away; there is no
default selection and no pre-checked radio. The user picks.

```
        How do you want to work?

  ┌─────────────────────┐   ┌─────────────────────┐
  │     Just code       │   │    Code with AI     │
  │                     │   │                     │
  │  Editor, files,     │   │  Everything in      │
  │  git, terminal.     │   │  Just code, plus    │
  │  No model is ever   │   │  the agent, chat    │
  │  contacted.         │   │  and review gates.  │
  └─────────────────────┘   └─────────────────────┘

        You can change this any time in Settings.
```

### Rules

- **No persuasion.** Neither option is recommended, defaulted, pre-selected,
  visually favoured, or listed with the other greyed. The two cards are the same
  size and weight. A user who came here because they distrust AI products will
  read a nudge as confirmation, and they will be right.
- **No dark pattern on the way back.** Switching Craft → Assistant is exactly as
  easy as the reverse: one control, same place, no confirmation dialogue, no
  "are you sure you want to lose these features".
- **Escape / window-close on the first-run modal quits** rather than picking for
  them. Choosing is cheap; being chosen for is the thing being avoided.
- The modal is **per install, not per project.** The answer is a statement about
  the user, not about a repository.

### Persistence

Mode lives in `config.json` (`%APPDATA%\smart-coder\config.json`) as a new
`ConfigFields` entry, so it flows through the existing hand-written serde in
[`config/file.rs`](../../crates/sc-win/src/config/file.rs) and the
env > file > default precedence in
[`config/load.rs`](../../crates/sc-win/src/config/load.rs).

The tri-state matters:

| Stored value | Meaning | Startup |
| --- | --- | --- |
| absent | never chosen | show the first-run modal (an ordinary build only — a `craft-only` build has one honest answer, so it never asks) |
| `"craft"` | chosen | Craft mode, no modal |
| `"assistant"` | chosen | Assistant mode, no modal |
| garbage | corrupt | treat as absent — ask again, never guess |

**`save_config` was extended.** It previously wrote only connection/routing
fields ([`config/load.rs`](../../crates/sc-win/src/config/load.rs)), which is why
`yolo`, `dry_run` and `verify_command` silently reset on restart. Mode joining
that set of unpersisted flags would have been a bug the user experiences as the
app ignoring them — the worst possible first impression for this feature. All
four now persist, along with the Unity editor path.

Two rules govern the flags, because `yolo` disables permission prompts:

- **Absent means the compiled default, never `true`.** A config file that lost
  the key must not come back with permissions loosened, and a non-boolean value
  (a hand-edited `"yolo": "yes"`) falls back rather than being read generously.
- **An unset flag is not written at all**, so "unset" never silently becomes
  "explicitly off" in a file people hand-edit.

The commit point is `commit_settings`, which runs on settings-*close* as well as
before a run. That distinction is load-bearing: the pre-run path never fires in
Craft mode, so anything committed only there would never persist for exactly the
users who have no model — including the Unity path, which is a Craft-mode
setting.

Unlike `mode` and the connection fields, these four are read from the **file
only**. None has ever had an env override and this change does not invent one, so
their precedence is file > compiled default. (`SC_UNITY_EDITOR` is a separate
`sc-iterate` fallback consulted when no path is configured there — not an
override of the path saved here.)

`SC_MODE=craft|assistant` overrides for testing and locked-down deployments,
following the existing env-var precedence — **except in a `craft-only` build**,
where `mode` is forced to `Craft` and neither the env var nor a `config.json`
carried over from an ordinary build is consulted. An org that wants Craft mode
mandatory sets the env var; the setting then displays as enforced rather than
silently refusing to change. An org that wants it *unavailable* ships the
craft-only build instead.

**A `craft-only` build never writes `mode`.** The filter sits in `save_config`
rather than only at the two mode-writing messages, because that function also
runs on ordinary connection edits — so saving a Gemini key would otherwise stamp
a mode into `config.json` that a later ordinary build would silently honour,
pinning a user into Craft with no record of their ever having chosen it.

### The craft-only build

A `craft-only` cargo feature on `sc-win` ships the editor with **no mode at
all** — for someone who doesn't want the choice, only the tool.

It is a flag on the ordinary binary, **not a separate crate graph**. The agent
crates still compile in, because Craft mode was always a *runtime* kill enforced
at the `Option`-returning builders (Part 2); a compile-time split would create a
second enforcement path that could drift from the runtime one, and the whole
argument for trusting this feature is that there is exactly one.

The feature pins three predicates, and that is the entire mechanism:

| Predicate | craft-only | Meaning |
| --- | --- | --- |
| `craft()` | always `true` | every guard that already consults it fires at once |
| `mode_chosen()` | always `true` | nothing to ask, so no first-run modal |
| `mode_switchable()` | always `false` | no toggle, and `mode` is never written |

Settings shows a **statement** — "This is a Craft-only build" — in place of the
toggle, and the detail copy drops the word "On". A disabled checkbox would be
worse than none: it implies a setting that exists and is merely unavailable, when
in this build there is nothing to switch to.

Both gates run in `scripts/check.ps1` and `check.sh`. A cargo feature is only
compiled when something asks for it, so without them the flag rots silently —
nothing in the default build would notice a `cfg(feature = ...)` block that
stopped compiling, or a test whose assumptions the pinned mode invalidates.


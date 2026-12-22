## Part 5 — Compile and check: the Unity case

An editor that can't tell you whether the code compiles is a text editor. In
Assistant mode the agent runs verification and reports back; **in Craft mode
there is nobody to ask**, so the loop the model was closing has to close some
other way — a button, and a list of errors you can click.

This is the part of Craft mode most at risk of being under-built, because in
Assistant mode it looks redundant.

### Detection, not configuration

The client already detects a verify command by looking at the workspace
(`detect_verify_command` picks pytest / vitest / cargo test from what it finds).
Project *type* follows the same rule: recognised from the tree, never asked for.

A **Unity** project is one with an `Assets/` directory and a
`ProjectSettings/ProjectVersion.txt` — the latter also states the exact editor
version, which is what makes a headless build reproducible rather than a guess.

Unity is the named case here because it is the one that motivates this section,
but it must not be special-cased into a corner: the seam is *project type →
compile command → parsed diagnostics*, and Unity is the first implementation of
it. Cargo, dotnet and npm fall out of the same shape.

### What the button does

- **Compile** runs the toolchain's headless build. For Unity that is the editor
  binary with `-batchmode -quit -projectPath . -logFile -`, which compiles the
  assemblies and exits non-zero on failure. It does **not** enter play mode and
  does not need the GUI editor open.
- **Diagnostics are parsed, not dumped.** A wall of log output is what the
  terminal already does. The value here is a list: file, line, column, message,
  each one clickable straight into the editor at that position. Unity's compiler
  errors come through in the standard C# form
  (`Assets/Foo.cs(12,7): error CS0103: ...`), which is a stable parse.
- **Errors and warnings are counted and separated**, so "did it build?" is
  answerable at a glance rather than by reading.
- Running is **cancellable** and never blocks the UI thread — a cold Unity build
  is minutes, not seconds.

### Where it lives

A **Problems** panel, beside Terminal in the bottom strip, present in both modes.
In Assistant mode it is also where the agent's verification output belongs, which
means this is not Craft-only work — it replaces the Verification tab's wall of
text with something navigable, and both modes gain from it.

The compile button sits in the panel and is enabled when a project type is
recognised. When none is, the panel says which toolchains it looked for rather
than showing a dead button — the same rule as everywhere else here: state the
reason, never fail silently.

### Constraints worth stating

- **Unity must be located, not assumed.** The editor version comes from
  `ProjectVersion.txt`; the install path is machine-local (Hub installs sit under
  a well-known root, but not reliably). Look it up, allow an override in
  Settings, and if it can't be found say so with the version that was wanted.
  The override **persists** (see Part 1 → Persistence) — a path the user retypes
  every launch is not really an override. A compile reads the path currently
  *typed*, so a correction takes effect without closing the panel; committing is
  what makes it survive a restart.
- **The build is a real subprocess** and must go through `proc::command` so it
  doesn't flash a console window on Windows — the existing rule for every spawn
  in this client.
- **Unity holds a project lock.** A headless build while the GUI editor has the
  project open will fail. Detect that case and say so, rather than surfacing
  Unity's own less obvious error.
- This is **not** a Unity integration. No play mode, no asset pipeline, no editor
  extension. Compile and report — nothing that requires understanding Unity
  beyond invoking it.

### The second consumer of the seam: the profiler

"Does it compile" is the first question Craft mode has to answer without an
agent. "Why is it slow" is the second, and it reuses the same seam — *project
type → command → parsed output* — rather than inventing a parallel one.

The Profiler panel ([24](24-profiler.md)) records with `samply record` or
`cargo flamegraph` through `proc::command`, off the UI thread and cancellable,
and parses folded stacks into a flame graph. It is **not** `needs_model()`, so
Craft mode keeps it: reading a profile contacts nothing, and this is exactly the
mode in which there is nobody to ask why the code is slow.

Two differences from Compile worth stating, because they are what the seam had
to stretch to cover. Recording is **Cargo-only**, and every other project kind
still gets the whole viewer by opening a folded file — so a missing recorder
never disables the section. And cancelling must kill the **process tree**
(`proc::kill_tree`), not the child: a recording is a sampler wrapping cargo
wrapping the profiled binary, and killing the middle one strands the rest.


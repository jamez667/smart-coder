## Principle

A task can be filed from anywhere. **The work only ever happens on the machine
that owns the code.**

This is the spec for a surface that is reachable when the developer is not at
their desk — file a request from a phone on the train, come back to a drafted
spec. It is a **hosted server**, deployed separately from the IDE and the local
agent, and it holds nothing but text: requests in, drafted specs out. No
workspace, no model, no filesystem.

The commitment this spec protects:

> **The public surface never gains an execution path.** It accepts requests and
> displays specs. Every byte of code and every model call stays on the
> developer's own machine.

Once there is a web UI, "just let it run the task server-side" is a small diff
away, and it would convert a private local assistant ([00](00-overview.md)) into
someone else's cloud. The separation is architectural — the server has no
`sc-workflow` dependency at all, and no path to a repository — precisely so that
diff is never small.

**Scope of this first pass: specs only.** The public surface drafts Phase 1 and
nothing else. The spec is written into the repository when it is *drafted*, by
the daemon on the developer's own machine; accepting marks it `Accepted` and
settles it, so it leaves the review list. **Accepting builds nothing** — the
developer opens their IDE and runs the pipeline when they choose. A *private*
surface with the full agent is a separate, later thing, and it does not get
built by widening this one.


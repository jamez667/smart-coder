# 18 — Task intake & the public surface
Status: Partial — Core queue/intake/ceilings/CSP/i18n/SPA built; admin-auth narrative now matches code (username/password, GitHub removed); agent profiles unbuilt.
Updated: 2026-12-22

> **One repository.** The server, the daemon and the protocol they share all live
> here <!--@ crates/sc-proto/src/wire.rs -->, so every claim in this spec is
> checkable in one pass.
>
> The server briefly shipped from its own repo. The split was reverted because
> the thing that made it attractive — a tiny dependency surface on the public
> server — came from `sc-server` depending on `sc-proto` alone, not from the
> repository boundary. `cargo build -p sc-server` compiles that tree and no
> other, so the separation that matters is the one in the dependency graph.
> Splitting bought a shorter clone and cost twenty-one verifiable anchors.

This spec is split by section (it was over the 40,000-character limit) — each
link below is the full, unabridged text of that section, moved verbatim:

1. [Principle](18-task-intake/01-principle.md)
2. [The trust boundary](18-task-intake/02-the-trust-boundary.md)
3. [Authentication](18-task-intake/03-authentication.md)
4. [Filing a request](18-task-intake/04-filing-a-request.md)
5. [Agent profiles](18-task-intake/05-agent-profiles.md)
6. [The page itself](18-task-intake/06-the-page-itself.md)
7. [Deployment](18-task-intake/07-deployment.md)
8. [Anti-goals](18-task-intake/08-anti-goals.md)
9. [Relationship to other specs](18-task-intake/09-relationship-to-other-specs.md)

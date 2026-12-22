## Anti-goals

- **No execution.** The server files requests and displays specs. There is no
  route that builds, and no parameter that could reach one — the daemon
  constructs a spec-only pipeline, so the later phases are *unreachable* rather
  than declined ([19](19-queue-and-runner.md)).

  ✅ **Held** <!--@ crates/sc-server/src/routes.rs -->. The server holds text: it
  has no repository, no path to one, no model, and no way to reach the daemon —
  the daemon dials *out*. The record has no path field, so traversal is
  unreachable rather than mitigated, and a test asserts the build-ish routes 404.
- **No widening for the private surface.** A private surface with the full agent
  is a separate, later thing. It may share the queue and the credential
  primitives, but it gets its own routes and its own trust boundary. Adding
  capability *here* on the grounds that the private one will need it is exactly
  how the boundary erodes.
- ~~**No multi-user, for now.**~~ **Revisited, deliberately.** This paragraph said
  the claim was "a scope decision to revisit deliberately rather than a property
  the architecture enforces" — and that revisit has happened: the public surface
  is self-serve, so anyone with a mailbox can hold an account.

  What it bought is worth naming, because "multi-user" sounds like a widening and
  the useful part is a *narrowing*: filing is now attributable and **revocable**.
  Before, the only lever against abuse was a rate limit that punished everyone.

  The boundary that did *not* move: **there is still one developer.** Roles do not
  exist, sharing does not exist, and an account holder can file and read their own
  requests and nothing else — every review verb is 401 for them, asserted against
  a shared constant so a verb added later is covered without anyone remembering.
- **No workspace browsing.** The surface shows *specs from requests it took*, not
  the repository. It is not a code host, and a read-any-file route is exactly how
  it would become one. The server has no filesystem access to a repository at all,
  so this one is structural.
- **No secrets in transit.** Model keys stay in `config.json` on the developer's
  machine. The surface never displays one, even masked — a masked key still
  confirms which key is set.
- **No cross-repo work.** One request, one repository ([00](00-overview.md)
  refuses monorepo-scale indexing). Filing against several is sequential, not a
  fan-out.


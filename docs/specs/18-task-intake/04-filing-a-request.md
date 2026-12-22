## Filing a request

A request is a small, deliberately boring record:

| Field | Notes |
| --- | --- |
| **Text** | The request, free-form. The same string an interactive user would type. |
| **Kind** | `bug` / `feature` / `improvement` / `feedback` (below). |
| **Repository** | A name the daemon resolves against its configured set — never a free path. Picked from the enabled set on the public form, typed on the device form; a name either way, and the daemon still resolves it. |
| **Agent profile** | Chosen from a named list (below). |

Three of these are closed sets, and that is the security-relevant part.

A filed request can also be **discarded** from the surface
<!--@ crates/sc-server/src/routes.rs -->, which drops it before it is accepted. That is
a queue operation on the request, not a fifth gate decision — [19](19-queue-and-runner.md)
already separates the two — so [20](20-remote-review.md)'s four review decisions
are unchanged by it.

### Four kinds, and only three become specs

✅ **Built** <!--@ crates/sc-proto/src/intake.rs -->. A bug and a feature are not
the same request wearing different labels, so each shapes the drafting prompt:

- **bug** — what happens now, what should happen, how to reproduce, what else the
  same root cause might affect. A report with no reproduction must *say so* rather
  than have steps invented for it; a spec that guesses sends someone hunting the
  wrong bug.
- **feature** — goals, explicit **non**-goals, constraints. The non-goals matter
  as much as the goals, or a feature spec sprawls into everything adjacent.
- **improvement** — specified against the *current* behaviour: what it does today,
  what is wrong with that, what better looks like. Respecifying from scratch loses
  the baseline that makes an improvement reviewable.

This is [16](16-post-integration-review.md)'s lens reasoning applied to intake: a
model asked one question answers it far better than one asked four.

**Feedback is the fourth kind and never becomes a spec.** It is a note — "this
annoys me", "that flow feels wrong" — not a request. Drafting a spec for it would
manufacture a work item nobody asked for and push phone-typed text into a
repository through a gate whose job is to decide whether a *spec* is right. It
costs no model call and writes to no repository: it is kept under
`~/.smart-coder/feedback/<repo>/` <!--@ crates/sc-daemon/src/feedback.rs -->,
outside every working tree — so a repository the daemon later stops serving is
left with no litter in it — and acknowledging
it keeps the note rather than deleting it — a list that silently shrinks cannot
show what has already been considered, so the same point gets raised again.

### A repository is named, never pathed

✅ **Built** <!--@ crates/sc-daemon/src/config.rs -->, *on the daemon side*. An
arbitrary path in a request body is rejected outright rather than
canonicalised-and-checked. That is the difference between a path-traversal bug
being *mitigated* and being *unreachable* — there is no path-handling code on the
request path at all, because a request carries no path.

**The heading said "chosen, never typed", the hosted architecture broke the
first half of that, and the interface has since restored it.** The server held no
copy of the repository set — that was the property that made it safe to expose —
so it could not render a picker.

It can now, without holding anything new: `/me` carries the repositories this
surface offers <!--@ crates/sc-server/src/api.rs -->, and the filing form renders
a picker from that or no field at all when there is only one
<!--@ web/src/App.tsx -->. A name the server does not serve is still refused
rather than defaulted, and the closed set is still enforced one hop later, when
the daemon resolves it.

The security claim never rested on the picker, which is why it survived the
period without one: a name is not a path, whether it was chosen or typed.

**The picker is back**, and on the surface that lost it. ✅ **Built**: the public
form offers exactly the enabled set and a submitted name is checked against the
same set <!--@ sc_server::config::Repos -->.

The property this protects was always a **closed set**, never a
*set of size one* — the scalar was how the closed set happened to be
implemented, not what made it safe. So one server can collect for several
projects, which is what a second deployment per repository was previously the
only way to do: another stack, volume, hostname, certificate and daemon, none of
which paid for itself by the third repository.

A name outside the set is **refused**, not filed against a default. A fallback
would put work somewhere the filer did not choose with nothing on the page
saying so; a refusal is the honest failure. One repository renders no field at
all — a select with one option is a question with one answer.

This makes the public surface the first place this server holds a closed set of
repository *names*. Still names, never paths, and the daemon still resolves each
against its own configured set one hop later — which is where the closed set is
really enforced.

#### The set is administered here, and a daemon has to be serving one

✅ **Built** <!--@ sc_server::routes::private_route::REPOS -->. Repositories are
enabled and disabled at `/repos`, beside the owners and on the same volume.

**The on/off switch moved too, and the old argument did not survive.** This spec
used to say it stayed in configuration deliberately, because a server that could
open its own public surface from a UI is a different security posture. That was
written when the UI was reachable by any enrolled browser and nothing in the
system proved who had deployed it.

The claim changed the premise. The only caller who can flip it is the
administrator, who proved they can read this container's log — the same proof a
stack editor stood in for, and better evidence than holding a cookie. The
posture is preserved by *who* rather than by *where*.

`SC_SERVER_PUBLIC_REPOS` is a seed, on/off half included. **A freshly claimed
server has no public surface**, which is a safer default than the one it
replaces: naming a repository in a stack used to turn the surface on as a side
effect.

**Enabling asks whether a daemon is actually serving that name**
<!--@ sc_server::routes::api_add_repo -->, and this is a **typo-catcher, not a
security gate** — built as one, because confusing the two makes it worse at
both. Enabling `smrt-coder` writes a name nothing will ever claim: filings pile
up against a repository that does not exist, and the surface looks broken rather
than misconfigured. Asking a machine that is polling right now catches that when
it is cheapest to fix.

It needs a **narrower question than the one the review surface asks**
<!--@ crates/sc-server/src/daemons.rs -->. A daemon that declared nothing is
treated as covering everything, which is right for *"is this request stuck?"* —
it is serving something and the server cannot say it is not this — and wrong
here, where the same generosity would rubber-stamp a misspelling into a
permanent record.

And it **cannot be a refusal**, because nobody having said the name is not proof
of a typo: the register is empty for the first half-minute after a restart, and
a daemon on an older build declares nothing at all. So an unconfirmed name is
*questioned* — a 409 that names the case and the `anyway` override rather than a
400 that just says no. Taking that override records that nobody confirmed it, so
"a machine vouched for this" and "I asserted it" stay distinguishable. An answer
that showed them alike could not explain why nothing is being drafted.

**One diagnostic is currently missing here, and it was load-bearing.** The
rendered page listed the repositories machines are *actually* offering beside
the name that matched nothing — which is what turns "refused" into "you typed
`smrt-coder` and the machine said `smart-coder`". `Seen::offered` is read to make
the decision and never returned, and no endpoint carries it, so the interface
cannot show it. The fix is a field on the machines endpoint rather than prose in
the 409: the same list answers "why is nothing drafting?" and belongs where the
machines already are.

**Disabling closes the door and keeps what came through it.** Deleting the
filings would make the button destructive in a way its name does not say, and
the developer's own review surface still shows them.

**A surface with nothing enabled serves, and says why it cannot take anything.**
That state is reachable the moment somebody disables the last repository, so it
had to mean something. Refusing to boot would put the page that fixes it out of
reach exactly when it is needed — the failure the enrolment bootstrap exists to
prevent, at another layer — and a 404 teaches a filer at a working address
nothing.

Which cost the repository set its **non-empty invariant**, and that was the right
trade. The invariant was load-bearing while parsing the developer's
configuration was the only
constructor: the empty set could not arise, so no reader had to handle it. Once
a developer can disable the last repository it is real, and a type that declares
it unrepresentable does not prevent it — it moves the failure from a value a
reader must handle into a panic. So the accessor returns an `Option` and the two
call sites that wanted "the only one" say so.

**The daemon also publishes its names on poll**, which this spec previously
called the right way to get the picker back, and it is — but it was built first
for a sharper reason. See below.

### Which daemon gets which work

✅ **Built** <!--@ crates/sc-server/src/query.rs -->. A daemon names the
repositories it serves when it polls, and the server hands it only those.

This exists because the alternative actively destroyed work. Several daemons can
poll one server — a machine holding one repository, a machine holding another —
and the claim used to be first-come-first-served regardless of what the asker
could reach. A daemon handed a repository it does not have reported a *failure*,
which is terminal, so the wrong machine claiming a request burned it. Not a
degraded outcome: the request was gone, and the daemon that could have drafted it
never saw it.

The declaration rides in the **query string**, and that is what makes it safe to
deploy either half first: a server predating it splits the path on `?` before
matching, so it ignores the declaration and answers exactly as before. A daemon
that declares nothing gets everything, which is what it always got. A new route
would have 404'd and a header would have vanished silently — neither degrades,
and both would force the two halves to move together.

`PROTOCOL_VERSION` is deliberately **not** bumped. The check is exact equality,
so a bump breaks every deployed peer — for a change that breaks none of them.

- **The screening gate is unaffected**, and structurally so: `is_claimable` stays
  a named method and the *first* predicate, with the served-repo filter beside
  it. Declaring a repository widens which *queued* work a daemon is offered; it
  can never make unqueued work claimable <!--@ crates/sc-server/src/store.rs -->.
- **A claim records which daemon holds it.** Guarding a late report on state
  alone left a real window: a daemon whose claim expired, whose work a second
  daemon has since claimed but not yet finished, found the request still
  `Claimed` and its stale draft was accepted over one in progress.
- **Work can be handed back.** `POST /api/v1/work/:id/released` requeues rather
  than failing. A failure is a statement about the *request*; a release is a
  statement about the *daemon*. Rare now that routing exists, but reachable: a
  daemon's configuration can change between the poll and the draft, and a path
  that is not a git repository is only discovered when drafting is attempted.
- **A request nothing serves is visible, not silent.** The server keeps an
  in-memory register of who polled for what
  <!--@ crates/sc-server/src/daemons.rs -->, so the review page distinguishes
  "no daemon has connected" from "one has, but not for this repository" and names
  the command that fixes each. *Waiting for a daemon to pick it up* is true of
  both and useless for either.

  Deliberately **not** a `RequestState`: it is a fact about who happens to be
  polling this minute, so it would flap — and in memory, because persisting it
  would survive a restart as a confident claim about daemons that are gone.

*Not built:* the picker **on the device form**, which still takes free text.
The public form has one, and `/repos` gave the server a set to render it from —
which is the thing this paragraph used to say would be the wrong way to get
there. It was, while the set would have been *invented*: a list the server made
up and the daemon had never confirmed. The set it holds now is one a daemon
declared or the developer knowingly asserted, and it is per-surface rather than
global. The device form is the developer's own, so a free-text name there costs
nobody else anything.

Canonicalisation happens at *configuration* time, by the developer at their own
keyboard. By the time a network request is handled there is only a name to look up.

The mirror is **not** precedent for this, despite appearances. Its `/open` route
performs no validation at all — it queues the path, and the allow-list check
happens in the desktop consumer against the GUI's recents list
<!--@ crates/sc-win/src/app/logic_c.rs -->. A hosted server has no such consumer to
defer to, and `UiState`'s recents list is a convenience, not a security boundary,
and must not be pressed into service as one.

The daemon serves **any repository the developer configures**, which is the point:
it is not tied to the workspace it was built in.

**Agent profile is chosen, never configured.** See below.


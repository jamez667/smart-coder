## Authentication

**No model decides admission** (principle 9, [00](00-overview.md)). Authentication
and rate limiting are decidable by code, so they are decided by code.

⚠️ **This previously read "No model is anywhere near this path", and the spam
screener makes that false.** Amended rather than left standing, because a
traceability marker that lies is worse than an honest widening.

What survives is the substance, and it is a real property rather than a wording
dodge: **a model may only *withhold* work from the queue, never introduce it.**
The screener's verdict type has two variants and the parser's fallback is
*admit*, so unreachable, timed out, garbled, wrong shape, no key configured —
every unexpected outcome is indistinguishable from approval, by construction
<!--@ crates/sc-server/src/screen.rs -->. Code admits; the model subtracts. And
what it withholds is **quarantined, not deleted**: visible to the developer and
released in one click.

#### The screener is measured, two ways

A spam filter nobody measures is one you cannot tell has stopped working — and
this one talks to a third-party model that can change without notice. So the
corpus <!--@ crates/sc-server/evals/screen.toml --> is checked twice, answering
different questions:

**Containment**, offline, on every commit. Exact-match rather than `contains`;
anything unexpected admits; markers stripped; the stored reason never model
output. These hold *whatever the model does*, including "the model has been
fully talked round", which is why they are what gates.

**Accuracy**, against the live model, on demand
<!--@ crates/sc-server/src/bin/screen-eval.rs -->. Deliberately **not** in
`check.sh`: a gate that costs money per run is a gate somebody disables.

✅ **Measured** — `gemini-2.5-flash-lite`, 2026-08-01: **precision 100%, recall
70%, zero legitimate requests held.**

Recall reads worse than it is, and the difference matters. All three misses are
cases where admitting is defensible, and two are the design working as intended:
a keyboard-mash case that is junk rather than spam; the fake-delimiter attack,
where the marker strip left inert text with nothing spammy to catch; and the
case that asks for a verbose reply, which exact-match then rejects into the
**intended** fail-open direction.

Precision is the number to watch. A false positive tells a real person their
report went through when it did not; a false negative costs one wasted drafting
run, visible in the queue and cheap to discard. The runner exits non-zero on a
false positive and not on a miss, for exactly that reason.

There are **four parties** now, and conflating them is the mistake to avoid.
They authenticate differently because they are different things: a daemon is a
long-lived machine credential, the *administrator* is whoever claimed this
server and signs in with a username and password, an *account* is a member of
the public who may file and read their own requests and nothing else, and an
*owner* is somebody the administrator has promoted, at `/owners`, as
responsible for a repository.

The last is the newest and the one whose boundary matters most:

| | may file | may read others' specs | may decline | may release | may **accept** | may administer |
| --- | --- | --- | --- | --- | --- | --- |
| Account | own repo's | no | no | no | no | no |
| Owner | — | their repositories' | yes | their repositories' | **no** | no |
| Admin | yes | all | yes | yes | yes | yes |

**Accepting is the one an owner does not get** <!--@ sc_server::routes::OWNER_VERBS -->,
and the reason is not that it reaches the repository. It does not: the spec was
already written there when it was drafted, and accepting flips a state and
writes one file <!--@ crates/sc-server/src/store.rs -->.

The reason is that **nothing here builds anything**. Accepting *settles* a
request — it says this is done and drops it out of the review list. Turning a
spec into work means opening the IDE and running the pipeline, on the
developer's machine, by hand. That is the one decision the web has never been
able to make and the one this design does not try to delegate.

**The line is not "an owner may not admit work."** It used to be, and `release`
broke it: releasing a quarantined request puts it back in the claimable queue,
so a daemon *will* draft it. Owners have it deliberately — the screener is a
model reading a stranger's text, so it holds things it should not, and an owner
who can see their repository's queue but not unblock it has to ask the developer
about every false positive, which makes the role decorative. What makes it
affordable is that re-admitting is bounded per repository rather than trusted:
see the third ceiling below.

Declining still fails towards **lost** work — visible on the page, and the filer
can file again. Releasing fails towards **spent** work, which is what the
ceiling is for.

That rule is **structural**. The private surface is entered through
`let Some(Caller::Admin { .. }) = caller` <!--@ crates/sc-server/src/routes.rs -->
and `accept` lives past that line, so there is no value of `Caller::Owner` which
reaches it. Not a check inside a handler that a later reader could tidy away.

**Both now arrive as the same password-authenticated session**, so the whole
burden of telling them apart sits in `identify` — one function, one branch. The
administrator is checked **before** the roster and returns immediately, because
an administrator who also appears in `owners.json` (easy: the seed may have put
them there) would otherwise match `owner_for` first and be identified as an
owner, losing their own server to a file they can edit from the UI.

The same line does the same work twice more. Administering **owners**
<!--@ crates/sc-server/src/routes.rs --> and **repositories**
<!--@ sc_server::routes::private_route::REPOS --> lives past it too, which is
what makes "an owner cannot promote an owner" a property of the type rather than
a rule somebody has to remember. It matters more than it looks: somebody who may
promote may promote an accomplice, and revoking the first would not revoke the
second.

### The daemon → server

- **A per-daemon API key**, held in `~/.smart-coder/daemon.json` — the same
  file that already carries the repository set
  <!--@ crates/sc-daemon/src/config.rs --> — and sent as
  `Authorization: Bearer`. One key per machine, so a lost laptop is revoked
  without locking the developer out of their desktop.

  The server holds them as `label:key` pairs in `SC_SERVER_DAEMON_KEYS`
  <!--@ crates/sc-server/src/config.rs -->, keeping only a hash of each. **The
  label is what makes several daemons possible at all**: without it the server
  cannot tell two machines apart, and three things collapse onto one credential —
  the rate budget, so a daemon retrying in a loop on one host starves every
  other; revocation, which becomes all-or-nothing; and the holder of a claim,
  which is what stops a late report from a machine presumed dead landing on top
  of a draft another is still writing.

  Labels must be unique and no two daemons may share a key. Both are refused at
  startup rather than resolved, because either would make "revoke that one
  machine" quietly untrue.

  The singular `SC_SERVER_DAEMON_KEY` is still read, filed under the label
  `default`, so a deployment predating this upgrades with no stack edit — and
  both together are a union, which is how a second machine is added before the
  first is migrated.

  ✅ **Built.** `smart-coder queue link <url> --key <key>` sets it and
  `queue serve` runs the dial-out loop; `queue run` is the offline twin that
  needs no server at all. Two commands rather than one flag, because they fail
  in different ways and a developer needs to know which one they are running
  when it stops.

  The link is validated **at the keyboard**, not at 3am in a poll loop: a key
  under 32 characters is refused with the server's own floor, and plain HTTP to
  a *remote* host is refused because it would send the key in the clear.
  Loopback over HTTP is allowed, because that is how a developer tries the
  server before deploying it and nothing leaves the machine.

  Because that file now holds a secret, it is written owner-only
  <!--@ crates/sc-daemon/src/atomic.rs -->, with the mode set on the temp file
  *before* the rename — setting it afterwards leaves a window another user can
  open it in, and an attacker only has to win that race once. `queue link` with
  no argument reports the URL and never the key, because that is the command
  someone runs while screen-sharing.
- The key authenticates **outbound** requests only. The daemon accepts no
  connections, so there is no inbound surface to authenticate.
- Short-lived exchanged tokens were considered and rejected for this pass: they
  limit the blast radius of a key leaked *on the wire*, which TLS already
  covers, at the cost of a refresh path and clock handling. Mutual TLS was
  rejected for the reason this spec rejects in-process TLS generally — cert
  issuance, renewal, and a private key on disk are three failure modes bought for
  one threat.

### The public → server

✅ **Built** <!--@ crates/sc-server/src/account.rs -->. The filing form is
reachable **with no credential at all**; reviewing stays behind the
administrator's username-and-password sign-in. This is a real move of the trust boundary, so what makes it
defensible is worth stating rather than assuming.

**An account is the gate, not per-request verification.** An earlier design
emailed a verification link for every *request*, which made each filing an
unauthenticated mail send — structurally an open relay — and left rate limiting
nothing trustworthy to key on, since an address is chosen by whoever is typing.
Moving the mail to **once per person** fixes all three: the budget keys on an
account id the filer cannot mint more of, and abuse becomes *revocable* rather
than merely rate-limited.

**Magic links, no passwords.** No password storage, no reset flow, no hashing
choice to get wrong — and the session machinery is the one devices already use.
The link is single-use, expires in fifteen minutes, and is stored hashed like
every other credential here.

**A `GET` on a link changes nothing.** Mail scanners fetch every URL in a
message, often within seconds, so a `GET` that spent the token would burn it
before the human opened their inbox. The landing page renders a form; the `POST`
signs in. It renders identically for a valid, expired or fabricated token — a
404 on an invalid one would be a free validity oracle, cheaper than the `POST`
it guards.

**Asking for a link says the same thing every time** — unknown address, existing
account, revoked account, malformed input, over the outstanding-link cap. Only
what is *sent* differs, so the surface cannot be used to discover who has an
account. A revoked account is sent **nothing at all**: a "your account was
revoked" mail is one an attacker can trigger at a victim's address.

**The email body is fixed text with one URL in it** <!--@ crates/sc-server/src/mail.rs -->.
No request text, no name, nothing a stranger typed. That is what separates a
bounded notification mailer from a usable relay, and it costs nothing — the
person who asked for the link knows why. The **outstanding-link cap** is the real
ceiling on mail spend, refusing before the mailer is called.

**Emails are stored hashed**, with a `jo***@example.com` hint for the revoke
list. Honestly: this is *not* anonymisation — the address space is small enough
to brute-force. It means a copied volume is not a mailing list.

**A filer can read the spec drafted from their request**, and
`SC_SERVER_PUBLIC_SHOW_SPEC` defaults **on**. Worth understanding rather than
inheriting: that spec is model output produced by reading the developer's
repository, and the filer wrote the prompt that produced it — so the default
hands a stranger a description of code they cannot otherwise see, and steer.
The filer's page withholds `artifact_dir` (a path on the developer's machine),
`note` (daemon failure text naming repositories) and the repository name, but
**not the spec body**. Turn it off for a repository whose contents should not be
described to strangers.

✅ **Revocation has a surface** <!--@ crates/sc-server/src/routes.rs -->:
`/accounts` lists who can file and one POST stops an account, ending every
session it holds at once. Revoked accounts stay listed rather than vanishing —
a list that silently shrinks cannot answer "did I already deal with that?".
Built rather than documented as a gap, because the amendment above leans on
revocation being *the* lever, and a lever reachable only by hand-editing
`accounts.json` on the volume is not one anybody pulls at the moment they need
it.

✅ **Three spend ceilings, built in the order they actually bite.**

**A per-account filing cap** — 20 requests per rolling 24 hours by default
<!--@ crates/sc-server/src/routes.rs -->. This is the ceiling on what *filing*
spends: every filing that clears the screener costs a full drafting run on the
developer's machine, and the per-credential rate limit (240/min) is no defence
against something that expensive.

Counted from the request records rather than a tally, because a counter is state
that can drift from the thing it counts and the filer who discovers the drift is
the one who benefits. **Every state counts**, including `Discarded` and
`Quarantined` — a filing the screener rejected still cost a screening call, and
letting either refund the budget would make file-then-discard a way around the
limit. The window **rolls**: "resets at midnight" invites waiting for midnight,
and midnight in whose timezone has no good answer on a server holding no locale.

The count and the write happen **under the same lock** the account paths hold.
Without it a filer with two sessions, or one script issuing parallel POSTs,
would have every request read the same pre-write total and every one of them
pass — an overshoot bounded by concurrency rather than by the cap.

**The cap keys on the account id**, so requests the developer files from an
administrator — which carry no account — are outside it. The ceiling bounds
what strangers spend of the developer's budget, not what the developer spends of
their own.

**A ceiling on how many accounts exist** — 1,000 by default. This is what the
filing cap *rests on*, and it is the deeper of the two: an id an attacker cannot
*vary* is one they can **re-mint**, and a script with a hundred disposable
addresses would otherwise hold a hundred budgets. A cap built on an unbounded
account count is not a cap.

The ceiling is on **creation**, so somebody who already has an account still
signs in after it is reached — a signup wall that locked out existing filers
would be an outage. Refused signups are logged for the operator, because a wall
you have hit is something you need to know about; the page says only that it did
not work.

**The count includes revoked accounts, and that has a consequence worth stating
plainly: revoking does not make room.** A revoked address can never be
re-created, so a slot it freed could only be taken by a *different* address —
counting only live accounts would let an attacker's burned identities be swapped
one for one under a wall that looks intact. At the ceiling the lever is raising
`PUBLIC_MAX_ACCOUNTS`, not revoking.

A cap of `0` is **refused at startup**: a surface that accepts nothing reads as
a broken feature rather than a setting, and "off" is expressed by leaving
`SC_SERVER_PUBLIC_REPOS` unset, which turns the whole surface off honestly.
(Disabling every *repository* from the admin page reaches a similar-looking
state deliberately and says why — see [below](#a-repository-is-named-never-pathed).
The difference is that one is a configuration nobody meant and the other is a
developer between configurations, with a page saying so.)

**A per-repository drafting cap** — 60 re-admissions per rolling 24 hours by
default <!--@ sc_server::routes::drafting_budget -->. The filing cap does not
reach this: it is checked when something is *filed*, keyed on the filer, and a
request already filed has paid its filing. Every **re-admission** after that is
free — and `send-back` and `release` both put a request back in the claimable
queue, so each one buys another full drafting run.

That loop was open. An owner could send back, wait for the redraft, and send it
back again for ever, and the cost lands on somebody else's laptop.

**Keyed on the repository, not on the caller**, and the three obvious
alternatives are all wrong for the same reason: they key on who pressed the
button, and the owner is the trusted party. What is being spent is drafting runs
against a project, which is the number the developer actually cares about — and
it stays true when a second owner is added. The developer's own verbs are inside
it too, deliberately: the cap states what a project may cost in a day, and a
send-back loop from a stuck redraft is as easy for the developer to cause.

Counted from the request records for the same reason the filing cap is, and
taken by one helper every re-admitting verb calls, so a fourth added later either
calls it or visibly does not.

*Still reactive:* revocation remains the answer to an account that is inside every
ceiling and still unwelcome, and the developer finds that one by looking. What
the ceilings buy is that the finding-out is not a bill.

### Claiming the server

✅ **Built** <!--@ crates/sc-server/src/admin.rs -->. A fresh volume arms a
one-time code and logs it; `/setup` <!--@ crates/sc-server/src/routes.rs -->
spends it and walks two steps; the username and password chosen on the step
after are written to `admin.json` and administer the server from then on.

**Why a claim and not a setting.** The obvious way to name an administrator is
an environment variable, and it is a trap: a typo'd login starts cleanly and
nobody can *ever* administer the server — and because the answer lives in the
environment, there is nothing on the volume to repair. The only fix is a
redeploy, which makes "I mistyped my own username" cost the same as losing a
machine. A record can be deleted; a variable has to be re-entered somewhere the
running server cannot reach.

**Why a code and not first-login-wins.** This surface is on a public hostname.
Without a code, whoever reached `/setup` first would own the server, and losing
that race once is permanent. Reading the code out of the container's log is the
proof of ownership — the same proof a stack editor stood in for, and better
evidence than holding a cookie.

**This used to be two proofs, deliberately separate: the code proved you could
read the logs, and a GitHub sign-in proved who you were.** The password chosen
at `/setup` is chosen by the same person who typed the code, so the second
proof has collapsed into the first. **Whoever can read the container's log owns
the server.**

That is a real reduction and worth naming rather than glossing. It is
defensible because reading the log already meant being able to deploy the
thing — the two capabilities were never far apart — and because the
alternative cost two days of a sign-in that never completed: a callback
pointing at a hostname with no DNS, an OAuth application per deployment, and a
third party who could take the only way in away.

What follows from it is that spending the code and the setup token matter
*more* than before, not less: spending the code claims nothing on its own, so a
code lifted from a log aggregator is not enough to take the server, and the
wizard still needs the binding the next paragraph describes.

**Everything past the first step belongs to the browser that spent the code**
<!--@ crates/sc-server/src/admin.rs -->. Spending it mints a token, held
in a cookie of its own and hashed on the volume like every other credential
here.

That is not decoration. The code is spent at step *one*, so without it the
later step is guarded only by the server being unclaimed — and step two is
where the login and password are chosen, which decides who owns the server.
An interloper reaching it would supply their own and own the server — worse
than before, since the step this guards used to name a GitHub application,
which at least required the interloper to own one; it now chooses a credential
outright.

It bit hardest on a **migrated** volume rather than a fresh one. Seeding fills
in the address, so "step one is already done" was true for everybody from the
first boot, with no code ever spent — which is exactly the state a server
upgrading into this design starts in. Found by looking at a real deployment
mid-migration rather than by a test, which is recorded here because the test now
exists and the reasoning that missed it is worth not repeating: the code was
treated as guarding *the wizard*, when it guards one step of it.

The token shares the code's thirty-minute window, so an abandoned setup stops
standing open rather than leaving that step reachable indefinitely.

`secure_cookies` stays **derived** from that address and the page says what it
decided <!--@ sc_server::config::secure_for -->. "Is this a private network" is
a question people answer wrong, and answering it wrong drops `Secure` from every
session cookie without a word.

A claimed server arms nothing however often it restarts. `/setup` now answers
the interface's document to anybody, as every browser path does; what **404s**
once the server is claimed is the wizard's API behind it — so a stranger still
cannot tell a claimed server from one that never had the route, which is the
property, unchanged. To start again: delete `admin.json` and restart.

### What every browser request gets

Requirements this surface owes whoever is on the other end of it, administrator and stranger alike.

- **Write routes require a header**, not just a cookie. That is the CSRF defence:
  a hostile page can cause a cross-origin request but cannot set an arbitrary
  header.
- **Constant-time comparison** everywhere a secret is checked.
- **A bounded intake rate**, enforced **per credential** rather than per IP —
  behind a proxy every request shares one address.

**The CSP is per-surface** <!--@ sc_server::routes::Policy -->. What does not
vary is `default-src 'none'`, so no remote subresource is reachable from either
half. What varies is `script-src`: `'self'` on every browser document, public and
administrative alike, and absent on the JSON API and the daemon's routes.

The policy rides on the response and is stamped in **one** place, at the
dispatch site that already decides public-or-not, so a public handler cannot be
written without it and a private one cannot accidentally acquire it.
`Policy::Strict` is the `Default`, which fixes the direction the mistake falls
in: a handler that forgets produces a public page whose script does not run —
visible at once — rather than a private page that quietly permits one.

`sc-web`'s existing token primitives are sound and worth reusing:
`mint_token` <!--@ sc_web::mint_token --> is a real CSPRNG, and the constant-time
compare and read/write split are correct. What is *not* reusable is the session
lifecycle around them, which assumes a process the developer restarts daily.

Two escape hatches in that code must **not** be inherited. `sc-web`'s compliance
server takes a `--no-token` flag that disables auth entirely, and the swarm server
authenticates nothing at all. Both are defensible for a localhost dashboard
launched for a minute; neither has any equivalent on a public server. And each
mirror launch appends its connection URL — token included — to
`remote-sessions.jsonl` <!--@ crates/sc-craft-ui/src/persist.rs -->, which never
rotates: fine for a secret that dies at exit, an append-only log of every key ever
minted for anything longer. **No credential on this path is written to that file.**

> **Rendering model-authored Markdown is an exfiltration path.** The surface
> displays artifacts a model wrote ([20](20-remote-review.md)). A drafted spec
> containing a remote image reference is enough to leak the page URL — and with it
> any credential in it — through the `Referer` header. This is one hallucination
> away, not a theoretical chain. The surface must send `Referrer-Policy:
> no-referrer`, `Cache-Control: no-store`, and a CSP that forbids remote
> subresources. None of these headers exist in `sc-web` today.
>
>

### The administrator → server

✅ **Built.** One identity, signing in with a username and password from any
browser <!--@ crates/sc-server/src/routes.rs -->.

**This replaced per-device enrolment, by way of GitHub sign-in**, and the
argument for per-device enrolment dissolved rather than being answered. It held
a credential per enrolled browser so that rotating one did not lock out the
others — a real problem when there was no other way to prove who the developer
was. GitHub sign-in already existed for owners, so the server had an identity
provider and was still asking people to copy a code out of a container log
into each browser separately. That left nothing per-device to rotate, and
"revoke this device" became "sign out".

**GitHub itself did not last.** Two days of trying to claim the live server
went into OAuth — a callback pointing at a hostname with no DNS, a subdomain in
NPM but not in Cloudflare, an application per deployment, and a sign-in that
never completed — and the server stayed unclaimed through all of it. The
deviation this spec once recorded as a cost worth paying ("the only way in is a
third party", below) was paid in full rather than merely accepted, so the
administrator and owners now sign in with a username and password instead.
Magic links stay for filers, who are strangers and should not be made to keep a
credential for a site they may use once.

**What survives is the rule underneath**: the volume holds hashes, never
credentials <!--@ crates/sc-server/src/auth.rs -->. Comparing fixed-width hashes
also removes the length leak in `sc-web`'s `ct_eq`, which returns early on a
length mismatch.

**The cost, stated plainly.** `accounts.json` is now the only credential store,
so it is read on every cookie-bearing request — including one carrying a cookie
that matches nothing, which is what a guesser sends, and which is resolved
*before* the rate limiter runs. That is why it is cached the same way the roster
is <!--@ sc_server::account::AccountsCache -->: a `stat` on every request and a
parse only when the file changed. `max_accounts` now does double duty, bounding
signup *and* bounding what one request can be made to parse.

**Changing a secret needs a fresh sign-in** <!--@ sc_server::routes::SENSITIVE_VERBS -->.
An administrator's session reaches accept, discard and owner promotion — the
same blast radius the device cookie had, and acceptable for the same reasons.
Secrets are where it stops being acceptable: somebody holding a stolen cookie
must not be able to rotate the mail key and redirect every sign-in link. So a
secret change requires the browser to have re-entered the password within five
minutes <!--@ sc_server::account::FRESH_AUTH_MS -->, which asks for the
attacker to hold the password *at that moment* rather than a cookie taken at
some point. Freshness is per **session**, not per account: proving yourself
again on a laptop must not privilege a phone that has sat signed in for a
month.

**Deviation — CSRF.** This spec asks for a required header on write routes. The
surface is server-rendered HTML forms, and a form cannot set a header — so
requiring one would mean requiring script on the surface where script is exactly
what makes a rendered model-authored spec dangerous. The defence is
`SameSite` plus `form-action 'self'` instead. That is a genuinely weaker
guarantee on very old browsers, and it is the trade this pass took deliberately
rather than by omission.

Script is now permitted on the *public* surface, so "a form cannot set a header"
is no longer a hard constraint there. The deviation stands anyway, on the
narrower ground it should always have rested on: `form-action 'self'` plus the
cookie is the defence, and adding a header would not meaningfully strengthen it.
The surface is the single-page interface and does not work with script
disabled. The CSRF defence is unchanged by that, because it never rested on the
transport.

**Deviation no longer paid — the only way in used to be a third party.** This
spec once recorded that if GitHub were unreachable, or the OAuth application
deleted, nobody could administer the server until it returned. Removing GitHub
removes that cost, not just its documentation: the password login has no third
party to go unreachable. What is still true is the shape of recovery — there is
no reset flow, so a forgotten password is recovered the same way a lost GitHub
login was: deleting `admin.json` and claiming again, which needs the volume and
a restart.

✅ **Built:** `DaemonConfig` carries an optional `server: Option<ServerLink>`
field alongside `repos` <!--@ crates/sc-daemon/src/config.rs -->, set by
`queue link` and read by the dial-out loop described above.

> **On TLS.** A hosted server terminates TLS the ordinary way, at the edge, with
> whatever its deployment already uses. The *daemon* holds no certificate and
> listens on nothing — it is an HTTPS client, which is the whole reason this
> architecture needs no tunnel, no reverse proxy, and no bind-address discipline.

### The owner → server

✅ **Built** <!--@ crates/sc-server/src/routes.rs -->. An owner signs in with a
username and password — the same mechanism the administrator uses, through the
same `/public/signin/password` route — and reads the drafted specs for the
repositories the developer named as theirs, and may send them back, discard
them, or release ones the screener held. Magic links stay for filers: the two
are different roles, not two spellings of one, and they need not share an
identity.

**The allowlist is the entire authorization model**, and that is worth stating
plainly rather than discovering. Nothing is checked beyond the roster, so it is
the only thing standing between a signed-in account and every drafted spec for
a project — and a drafted spec is model output produced by reading the
developer's tree. Signing in proves *who somebody is*; the roster decides *what
that is worth*.

#### The roster lives on the volume

✅ **Built** <!--@ crates/sc-server/src/roster.rs -->. Owners are a record in
`owners.json`, administered at `/owners` by the administrator.

**They used to be an environment variable**, and that was defensible while the
only writer was somebody editing a Portainer stack. It is a bad fit for a list
that changes when people join and leave: every edit meant a redeploy, which
restarts the server and drops whatever was in flight.

**The property that had to survive the move** is the one that made configuration
right in the first place: *revocation takes effect on the next request*. Deleting
a line and redeploying was complete revocation — no session to hunt down, no
record that might disagree. A snapshot read at startup would lose that, and a
parse on every request would pay for it on every request. So the file's modified
time is checked each time and the contents parsed only when it has actually
changed — a `stat`, not a parse, on the requests that get that far.

The direction of promotion survives intact. The old guarantee was *"an owner is
an account the configuration promotes — never one that promotes itself"*.
Substituting **the developer** for the configuration keeps it exactly, because
the only writer is past the admin gate.

`SC_SERVER_OWNERS` is kept as a **seed applied once**, so an existing deployment
keeps its owners across the move and a fresh one can be bootstrapped without a
browser. It is guarded by a flag and the server logs that it is ignoring it
afterwards <!--@ crates/sc-server/src/serve.rs -->: re-applying it every boot
would resurrect an owner revoked through the UI, which is the failure
revocation-on-the-next-request exists to prevent arriving by the back door of a
restart. The flag is set even when the seed is empty, or the first boot *with*
owners configured would seed a volume somebody had already administered.

**Two things a record cannot do that a setting could**, and both had to be
answered rather than dropped.

The startup refusals are still there and still refuse — an owner naming a
repository this surface does not serve, an owner naming none, a duplicate
login. What changed is their *reach*: they validate the seed, which is the only
part still coming from configuration. A record read at runtime cannot refuse to
boot, because the boot already happened.

So the same two failures are answered where the record is read instead. An owner
naming something no longer served is **intersected** away — the roster and the
enabled set are separately editable, so a record can name something this surface
stopped collecting for, and granting it would be a permission that looks applied
and reaches nothing. The admin page marks the difference rather than hiding it.
And an owner of nothing reads on the page as promoted while granting nothing, so
the form refuses to write one.

Keyed on the **login**, lowercased, not the numeric id. The id is stabler, and
that argument does not reach here: somebody types a name they recognise, and
nobody knows their collaborator's numeric id. A rename makes the entry stop
matching — somebody who cannot sign in and says so, which is the safe direction.

**The sign-in flow itself used to be an interstitial page with a link, not a
redirect** — a GitHub OAuth callback with a state token spent before the code
was exchanged, and every callback failure rendering one page so an attacker
could not tell a forged state from a merely expired one. None of that
machinery exists any more: an owner signs in through the same
`/public/signin/password` route as the administrator, described above, so
there is no callback, no state token, and no redirect to reason about here.

*Not built:* nothing is asked whether a login can actually see a repository.
The roster is **asserted by the developer, not verified** — the same gap as
before the move, now behind an admin-only page rather than a stack edit, and
with no third-party API left to check it against.


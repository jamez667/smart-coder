## The page itself

**One self-contained HTML file, served via `include_str!`.** No build step, no
bundler, no `node_modules`, no npm audit surface.

This is unwritten convention today, enforced only by the fact that every existing
page follows it — `dashboard.html`, `swarm_dashboard.html`, `comply_dashboard.html`
are each a single file. Writing it down here makes it a decision rather than a
habit, because this is the surface most likely to attract a "we should really use
React for this one" argument.

The cost of that argument being won is not aesthetic. It is a JS toolchain, a
dependency tree, and a supply chain, added to the one component that faces the
network, in a project whose entire premise is a self-contained local binary.

A request carries a `coverage` field — `served`, `no-daemon-seen` or `unserved`
<!--@ crates/sc-server/src/api.rs -->, read from the poll register. **The two
unserved cases name different fixes on purpose.** Nothing polling at all means
start a daemon; daemons polling that do not offer this repository means the name
does not match what `queue add-repo` was given, which is the way this system most
often wedges. One message for both would send half the operators to the wrong
place.

It nearly did not survive the move to JSON: the reasoning was built in the
rendered page, the DTO had no field for it, and the test covering it briefly had
no subject. Giving it one was the answer rather than losing the diagnostic.

### Reversed: that argument was won

**This surface is now a JSON API and a single-page application.** The paragraph
above is kept rather than deleted, because it states the cost correctly and the
cost is being paid rather than avoided. What follows is what was bought and what
it is being bought with.

**What did not justify it.** The reversal was first argued for on rebuild speed.
That turned out to be false: a debug rebuild after editing a page is **2.2
seconds**, and the ~26s figure that prompted the complaint was a *release* build
being run to produce container images. Recording this because a reason that does
not survive measurement should not survive into a spec either.

**What did.** Component reuse, a real design system, and interactions that a form
round-trip cannot express. The rendered surface shared its palette and type with
a sibling product by *copying* values into a stylesheet compiled into the binary,
and the copy was accepted only because importing them meant a toolchain. Once the
toolchain exists that trade changes.

**What it costs, itemised:**

- **A dependency tree on the network-facing component.** Unchanged from the
  argument above. Mitigated only by keeping the tree small and lockfiled, which
  is a mitigation, not an answer.
- **The no-script floor.** The section below on progressive enhancement is
  **withdrawn**: the pages no longer work with script disabled.
- **`script-src 'self'` on the private surface**, which the CSP section below
  amends and argues.
- **In-process tests that assert on markup.** Roughly thirty of them encode
  policy in HTML — button parity on the review gate, decision-after-artifact
  order, the leak check that a signed-out stranger is never shown an
  administrative route. These move to a browser harness, which is a weaker gate
  because it needs a browser: `scripts/layout-check.js` already states the
  objection, that *"a gate that cannot run everywhere is a gate somebody
  disables."*

**The staging is the risk control.** The public half moves first, where script is
already permitted and each reader sees only their own content — so no CSP
argument breaks and no cross-tenant test is lost. The private half moves only
after the browser harness is green, because that is where the posture actually
changes.

**Browser transport is polling with a cursor**, as the existing pages do
<!--@ crates/sc-web/src/dashboard.html --> — note this is despite `sc-web`
describing itself as SSE; the SSE frame helper is dead relative to the pages that
ship. A phone on a train loses its connection constantly, and polling reconnects by
asking again, which is the failure mode that needs no code.

✅ **Built** <!--@ crates/sc-server/src/api.rs -->, **and the transport
deviation has reversed.** It was server-rendered HTML with no script and no
polling at all — forms and links, refreshed by the developer pulling down. The
surface is now a single-page interface over a JSON API
<!--@ web/src/api.ts -->, so script is back and the argument that removed it is
recorded where it was overturned rather than deleted.

Still no polling. Pulling down to refresh remains the reconnect that needs no
code, and nothing here has ever needed to learn about a change it did not ask
for.

That went further than this section asked, and the reason is the section above
it. Forbidding remote subresources is only half the exfiltration defence; the
other half is forbidding *script*, and a CSP can only say `default-src 'none'` if
nothing on the page needs script. Polling with a cursor needs script. So the
choice was between a live-updating page with a weaker CSP and a static page with
the strongest one, and on the surface that renders model-authored text the static
page wins.

**Amended: the public surface now permits `script-src 'self'`**
<!--@ sc_server::routes::Policy -->. The paragraph above treated "renders
model-authored text" as one property of one surface. It is two, and separating
them is what changed the answer:

| | whose text it renders | script |
|---|---|---|
| private | **every** filer's, on one page | never |
| public | only the reader's own | `'self'` |

A script that misbehaves on the public surface reaches the data of the person who
filed it — who wrote the prompt that produced it in the first place. The same
script on the private surface reaches every filer's specs at once, which is a
cross-tenant leak with no equivalent on the other side. The blanket ban was
buying nothing on the public half that the reader could not already do to
themselves, and it was the reason a filer could not have a theme toggle or a
language they can read — both of which the section below now builds.

**Same-origin subresources are permitted; remote ones are not.** The policy also
carries `font-src 'self'` and, on the public half, `connect-src 'self'` — added
when the blanket ban turned out to be costing things it was never protecting.

The distinction is the whole argument. What makes a rendered spec an
exfiltration channel is a fetch that **leaves this server**: it tells a third
party the page was viewed, and hands them the URL — which identifies the request
— through `Referer`. A font served from `/public/`, or a `fetch()` back to this
same origin, tells nobody anything. Refusing those bought no security and cost
real typography and any live status on a filed request.

So the rule is now stated exactly: **every source in every directive is `'self'`
or `'none'`**, with `'unsafe-inline'` tolerated for styles alone because the
stylesheet ships inside the page. A test asserts that as an allowlist rather than
by grepping for `https:` — a bare domain like `fonts.gstatic.com` carries no
scheme and would have passed the old check.

The two faces are `include_bytes!`-ed into the binary
<!--@ crates/sc-server/assets -->, so the container has no asset directory to
mount and no file that can go missing. Both are SIL Open Font License 1.1, whose
text travels beside them as the licence requires.

Three things this does **not** relax, and they are what keep the deviation
narrow:

- `default-src 'none'` is unchanged on both, so no remote subresource is
  reachable from either. The exfiltration argument the section above makes is
  untouched — it is about *remotes*, not about script.
- `'self'` and not `'unsafe-inline'`. An inline-script allowance is also what a
  successful injection needs, and this is the surface rendering model-authored
  text. Script here must be a served file.
- ~~The transport is still forms and links. The pages work with script disabled;
  what script is permitted *for* is presentation.~~ **Withdrawn.** See below.

### Amended again: `script-src 'self'` on both surfaces

The table above gave the private surface `never`. That is no longer true, and the
argument it rested on has not stopped being true — so this records a **cost
accepted**, not a mistake corrected.

The argument was that a script on the private surface reaches every filer's specs
at once, *"a cross-tenant leak with no equivalent on the other side"*, and spec
[20](20-remote-review.md) adds that escaping and no-script are **multiplicative**:
with no script, an escaper bug renders some angle brackets wrong; with script, it
becomes model-authored text influencing a live script context.

Both remain accurate. After this change **a bug in the client-side renderer is a
cross-tenant XSS on the administrator's surface, where today it would be a
rendering glitch.** That is the price, stated in the strongest form available
rather than the most comfortable one.

What bounds it, none of which is as strong as "no script runs":

- **Text nodes only, never `innerHTML`.** Enforced by lint in CI rather than by
  review. The fields that rely on escaping today are a known, closed list —
  request text, drafted spec, summary, daemon note, artifact path, email hint,
  login, repository name.
- **`default-src 'none'` and `connect-src 'self'` still hold.** A renderer bug
  can corrupt the page; it cannot reach a third party, so the exfiltration
  channel this spec's CSP section exists to close stays closed. The damage is
  bounded to the browser it happens in.
- **The browser harness** asserts the review-integrity properties that in-process
  tests used to assert against markup.

**The no-script floor is withdrawn.** The `<noscript>` language button, the
`<details>` account and password menus, the CSS-only theme control and the
`<dialog open>` fallback were built so this surface works with script disabled.
It no longer does. Deleting the sentence rather than leaving it to be quietly
falsified is the point of writing it here.

What is lost is live updates: a spec that finishes drafting while the developer
is looking at the list does not appear until they reload. On a phone on a train
that is a pull-to-refresh, which is the gesture people already make. It also
means the page renders on one round trip with nothing else to fetch, which is the
better behaviour on the connection this feature was designed for.

The single-file rule is honoured in spirit rather than by `include_str!`: the
markup is generated in Rust because it renders per-request state, and the CSS is
one inlined constant. No build step, no bundler, no `node_modules`.

**The staging is over.** `SC_SERVER_UI` selected between the two surfaces while
both were built; it is deleted from the config, the dispatch site and both
deployment files, and the interface is the only browser surface. Every browser
path answers its document with 200 to anybody, and the authorization gate sits on
the JSON API behind them <!--@ crates/sc-server/src/routes.rs -->, which still
404s a caller who may not see the data. So what a guesser learns is that an
address is served, never whether it holds anything.

**One address for the requests a caller may see.** `/requests`
<!--@ sc_server::routes::public_route::REQUESTS --> serves its document to
anybody and resolves in the client to the reviewer's queue, the filer's own
list, or a prompt to sign in, chosen from what `/me` returned. `/public` and
`/review` still answer directly and no bookmark to either is broken; this exists
so the masthead can carry one link whose address does not change with the
reader's role. An address that did change would mean a link shared between two
colleagues lands one of them somewhere they cannot go.

It is a `public_route` rather than a private one for the same reason the landing
page is: a stranger follows it from the navigation bar on every page, so a 404
there would read as the site's own bar being broken. Serving the document grants
nothing — the data behind both surfaces still comes from endpoints that check
the caller, which is the rule stated directly above.

The tests that pinned this moved with it. They asserted a private *path* 404s;
they now assert the *endpoint* behind it refuses. This section previously
predicted they would move to a browser harness instead — retargeting them in
process is the stronger gate, and it keeps the property provable without a
container.

### The public surface is designed, themed and translated

<!--@ crates/sc-server/assets/ui/app.css -->

What the relaxed CSP was *for*. Three things the filer gets, and the reasoning
that decided each:

**A shared look with the GitHub Pages site**
<!--@ crates/sc-comply/src/report/site.rs -->. The same token names and values,
so a reader arriving from the docs meets one product rather than two. Copied
rather than factored into a shared crate: the alternative couples the compliance
reporter to the intake server, which have nothing else to do with each other, and
the drift it risks is cosmetic and visible.

**A theme control that is three radios and CSS, with no script.** Script is
permitted here now, but a theme that *needs* script flashes the wrong colours
before it runs, and the CSS-only form has no flash by construction. Three options
rather than two, because a radio cannot be un-checked: light/dark alone is a
one-way door out of following the system. The choice does not survive a page
load, which is the honest limit of doing this without a cookie, and the right
trade on a surface a reader passes through two or three pages at a time.

**`/` describes the product, and every caller gets it** <!--@ web/src/App.tsx -->.
It used to be the fall-through for a caller with no capabilities — a reviewer or
a filer who typed `/` got their own surface instead — which made it a page for
strangers by accident rather than by design. The cost was that the person best
placed to send a colleague a link to the product had never seen the page they
were linking to, and nothing on it acknowledged a reader who was already signed
in. The surfaces it used to stand in for moved to `/requests`, described above.

**Only the call to action differs when signed in.** One argument, two next
steps: a stranger is offered the sign-in dialog, a known caller the door to
their own requests. Two versions of the argument would be two things to keep
true, and the argument does not depend on who is reading it.

**It argues for the product, not for this queue.** The first version of the page
read "ask *us* for a change" — which described this deployment rather than the
thing being deployed, and left a reader thinking Smart Coder was a suggestion
box for somebody else's project. What it is for is a company running their own:
their repositories, their stakeholders, their machine drafting the specs. So the
page speaks to both halves of that deployment in turn — the people filing, who
want to be heard without learning a tracker, and the team receiving, who want
the noise to arrive as something they can act on.

**The page leads with what it does not do.** Accepting a spec writes one
Markdown file and settles the request; a developer then does the work. That
boundary is what the daemon is built to be unable to cross, so it is the first
of the three points rather than something a reader discovers on first use. No
claim on this page implies a branch, a patch, a build or a merge.

Two further sections follow from what the deployment actually is. **Where it
runs** is the strongest honest claim the product has — the intake server links
no repository, no filesystem and no model, and the machine that drafts dials out
rather than listening — and it is the first thing a buyer checks. **What it
costs** is the objection that stops a reader being asked to run a container on
their own infrastructure, so the licence is named in the hero beside the eyebrow
rather than after the call to action, where it would arrive too late to remove
it.

**Two ways to run it, and the split is open core.** The code is MIT in both, and
what a subscription would buy is not a feature but the not-running-it: a hosted
inbox for somebody who does not want to deploy a container, apply upgrades and
back up a volume. Presenting these as "free tier" and "pro tier" would be
selling the software back to somebody who already has all of it, so the heading
says *run* and the lede says so outright. No feature is ever held back for a
paid edition; that promise is what makes the open half worth anything.

**The hosted service does not exist, and the page says so in the same glance as
its name.** Its tag reads "planned — not yet available" beside the heading, and
its card is outlined rather than filled, because a reader who takes in the
description first and the availability second has been misled for the length of
a paragraph. The call to action registers interest and signs nobody up. **No
price appears anywhere** — a number published before the thing exists is one
that has to be walked back.

**Hosting the inbox does not move the trust boundary**, which is what makes the
offer possible without retracting the section above it. The daemon runs on the
customer's hardware in either case, so the inbox holds request text, drafted
specs, repository *names* and email addresses — never a repository, a path or a
credential. That is a property of [the trust boundary](#the-trust-boundary)
rather than a promise about how a service would be operated, which is why the
page can state it plainly. The claim above it was reworded to match: "your code
and your model stay with you" is true of both tiers, where "your code never
leaves your infrastructure" was true only of one.

**Registering interest is a link off-site, not a form.** A form here would need
an endpoint, somewhere to keep what it collected and a way to mail about it —
none of which this server has, and adding all three for a service that does not
exist yet is building the wrong thing first. A button that silently drops what
somebody typed is worse than one that hands them somewhere real.

**This deployment is a demonstration, and says so.** It collects for the
product's own repository, which makes it a working example and not how anybody
else's requests would be handled. A reader who files here expecting support for
their own project has been misled by the page, so the band naming it carries
that distinction before its button invites anybody in.

The page is a hero, the two audiences, a numbered sequence of what happens after
a request is filed, the three points as cards, the hosting section, the licence,
the demonstration and a close. The sequence is an ordered list because the order
is the content — a screen reader gets the position from the element, and the
numerals are drawn in CSS and hidden from it. The hero widens the column to the
60rem the masthead and footer already use: `main` is capped at 45rem, a measure
chosen for reading a specification, and a first screen whose job is the whole
argument is not that. The wider cap is taken by raising `main`'s own on this
page rather than by letting a section escape it with negative margins, so the
two widths stay declared once each.

**The repository link is a constant, not a catalogue string**
<!--@ web/src/App.tsx -->. A URL is identical in every language, and the
catalogue forbids markup and is tested for it — a translated link is an
injection point maintained by whoever last edited the translation. The same
reasoning already keeps repository names and email addresses out of it.

**A navigation bar, drawn only for a caller with a session**
<!--@ web/src/Masthead.tsx -->. A stranger gets an empty bar, because both
entries would lead somewhere that asks them to sign in first — `/requests`
shows them the door and `/` is the page they are already on — so drawing them
offers a choice between two ways of being told the same thing. The sign-in
button beside them is the real next step, and an empty bar is what leaves it
unambiguous.

For everybody else the entries are the same two whatever they can do: which
surface `/requests` resolves to is the server's business, and a bar that also
changed shape by role would be one a reader re-learns on every account. The
variation is binary and about having a session at all, never about
capabilities — that distinction is the account menu's job.

The bar is centred on the masthead rather than on the space between the wordmark
and the controls. Those two are different widths, so a nav centred in the gap
between them sits visibly off-centre against the page; it is taken out of the
flex row and centred on the bar itself, and returned to the flow on a phone,
where it wraps to a row of its own. The current entry is marked with
`aria-current="page"` and styled from that attribute rather than from a class,
so a page cannot be underlined as current while being announced as ordinary.

**A language switcher, and the catalogue behind it**
<!--@ sc_server::i18n::Strings -->.
The catalogue is a `struct` with one field per string, not a map keyed on a name.
That is the design and not a style choice: a map's missing key is a runtime
`None`, and the fallback renders English into the middle of a French page, which
nobody notices until a user says so. A missing *field* is a compile error naming
the language and the string.

Three properties the compiler cannot see, so three tests hold them instead: no
empty string, no string still identical to its English outside a named exception
list, and no markup or format placeholder anywhere in a catalogue. Strings that
need a value in the middle are split into two fields — a translator reordering
`{0}` and `{1}` is a runtime panic, and it is a mistake translation invites.

**Everything is translated, and that reverses what this section used to say.**
It read "only the public half": the private review pages had one reader, and a
catalogue for them was weight paid for nobody. The landing page, the sign-in
dialog, the review pages, the administrative lists and the setup wizard are all
translated now.

The argument that overturned it was already in the catalogue, on the
administrative *menu* entries — those were translated because the one
administrator per server may not read English, and the masthead around them
already was. That argument was never about the menu. A French menu whose every
entry opens an English page is worse than an English menu: it promises a
translated surface and withdraws it one click later, and the reader who needed
the translation is the one who finds out. The wizard is included for a sharper
reason still — it is the first screen on a fresh server, before any cookie or
account exists, so `Accept-Language` is the only signal there will ever be, and
it is the one screen where the wrong language means the server cannot be claimed
at all.

What stays untranslated is narrow and mechanical: repository names, email
addresses, machine labels, minted keys, the `SC` monogram, decorative glyphs,
URLs and filenames. The intake *kinds* stay untranslated as **wire values** —
the slug is what the form submits and what the server matches on, so translating
it would have a filer and a reviewer naming the same kind differently. Only the
field's label translates, and `kind_feature`/`kind_bug` are where that label
lives.

**The client fetches the catalogue; the server sends it**
<!--@ sc_server::routes::api_ui_strings -->. `GET /api/v1/ui/strings` answers the
negotiated catalogue as a flat object of field to text, with the locale code
beside it so the client can set `<html lang>` — a served document is one static
file for every language, so the attribute can only be corrected once the
negotiation is known. It is reachable by anybody and rate-limited like `/me`
rather than like a probe: a stranger sees the landing page before holding any
credential, and neither it nor the sign-in dialog can be drawn without these.

The catalogue is `&'static str` compiled into the binary, so it **cannot change
while the process runs** — only a redeploy alters a string, and a redeploy
replaces the process. That makes a client-side copy in `localStorage` safe to
render from before any request lands, which removes the blank first paint. It
also makes a validator necessary rather than merely nice: a cache only a deploy
can invalidate has no natural expiry, so without one a reader keeps the strings
they first saw for ever, including past the deploy that fixed a mistranslation.
The response carries an `ETag` over its exact bytes and honours `If-None-Match`
with a 304; the client stores the tag beside the strings and revalidates on
every load. A TTL was considered and rejected — any value is either too short
(re-fetching something that changes on deploys) or too long (a fix still on the
reader's screen until it lapses). The tag covers the locale code as well, so
switching language cannot be answered from the catalogue just switched away
from.

`POST /public/language` is reachable **signed out**, since somebody who cannot
read the sign-in page is precisely who needs it. It carries no `next=` parameter
and performs no redirect — a "return to where you were" field on a route anyone
can reach is an open redirect waiting to be found, and this surface is small
enough that landing on the sign-in page in the chosen language costs nothing.

The interface has its own switcher in the masthead now, on every page and
reachable signed out for the same reason. It posts to `POST /api/v1/ui/language`
— **a twin of the form route, not a replacement.** That one is a `<form>` target
and must answer a document, because a form POST is a navigation; this one answers
the catalogue it has just switched to, so the interface redraws in one round trip
rather than posting and then re-fetching and drawing the page twice in the
language the reader has just rejected. Both write the cookie through one builder,
so they cannot come to disagree about what a language selection means. The
options are listed by endonym — "Français", never "French" — because naming them
in a language the reader cannot read defeats the control.

The `sc_lang` cookie is **not** `HttpOnly` and is `SameSite=Lax`, both departing
from the session cookie: it holds a preference rather than a credential, nothing
authenticates on it, and arriving from an external link should still show the
language the reader chose. Its value is parsed against the catalogues that exist,
so nothing a caller writes there reaches a page except by selecting among them.

Looking at any of this without standing up a mail provider used to be
`cargo run -p sc-server --example render-public -- <dir>`, which wrote every
public page in every language through the real renderers. **That example is
gone with the renderers.** There are no server-rendered pages left to dump: the
interface is a client, and the way to look at it is to run it — the dev server
against a local container, or the container alone
<!--@ deploy/sc-server.stack.yml -->. The one document this server still renders
is the magic-link landing, and it is covered by tests rather than by eye.

#### Two concessions to running it locally, both derived rather than configured

Standing the container up to *use* the surface — rather than look at rendered
files — hit two things that behave correctly in production and make the feature
appear broken on `http://localhost`. Both are now decided from the base URL,
which already has to be `https://` before a deployed server will start.

**`Secure` comes off on loopback** <!--@ sc_server::config::PublicConfig -->. A
browser silently *discards* a `Secure` cookie that arrives over plain HTTP, so
locally the sign-in and the language switcher both appeared to do nothing: the
request succeeded, the cookie vanished, and the next page had forgotten. The
symptom reads as a bug in the feature rather than a property of the cookie.
Nothing else relaxes with it — `HttpOnly` and `SameSite` are unchanged, and a
test asserts that, since "drop `Secure` locally" is an easy edit to over-apply.

**Console mail is gone, and its concession with it.** A switch used to print
sign-in links to the container log so that trying the surface did not need an
API key for a third party. A sign-in link is a credential, so it was refused
unless the base URL was loopback — the containment being the *address*, not the
audience: the link pointed at `127.0.0.1`, which a reader of the log cannot
reach.

That was a sound guard and it is still the wrong shape of thing to keep. It made
"anyone who can read this log can sign in as anyone" one mistaken base URL away,
and the mistake was a stack edit rather than a code change. What replaced it
costs nothing: **a surface with no mail provider serves and says it cannot send
sign-in links**, the same way one with no repositories enabled says it cannot
take a filing. Configure mail at `/settings` afterwards, which is reachable
because the administrator signs in with a username and password rather than by
email.

The POST refuses too, with a `503`
<!--@ crates/sc-server/src/routes.rs -->. Every other failure on that route is
deliberately indistinguishable — the page looks the same whether or not mail
went out, so it cannot be used to test whether an address has an account — and
that argument does not reach this one. "This server has no mail provider" is not
a fact about any person, and accepting an address nobody will act on is the
worse answer. It has to be refused there rather than merely hidden, because the
masthead's sign-in dialog is rendered by the shell on every page and knows
nothing about what is configured.

**Amended: a private network address counts too**
<!--@ sc_server::config::PublicConfig -->.
Both guards originally accepted only `localhost`, which refused a real case
found the first time this was deployed to Portainer on a LAN: `http://192.168.
0.100:8420` is neither localhost nor the internet, and the server would not start
the public surface there at all. The choice it forced — put a certificate in
front of a machine on your own network, or do not try the feature — is not one
worth imposing.

The rule being relaxed is *"a sign-in link is a credential in a URL, so plain
HTTP puts it in the clear"*. That is true on the internet and **not** true of a
link that cannot be routed off the network it was issued on. So the ranges are
RFC 1918 and RFC 4193 plus link-local, and nothing else: `10/8`, `172.16/12`,
`192.168/16`, `169.254/16`, `fc00::/7`, `fe80::/10`.

The boundary is exact rather than approximate, because an address one digit
outside a private range is the public internet and treating it as private would
leak credentials. Addresses are **parsed, not prefix-matched** —
`starts_with("10.")` calls `100.0.0.1` private, and `172.15` and `172.32` sit
just outside `172.16/12` on either side. A **name** is never private however it
resolves, since this sees a string and a hostname is not a promise about where it
points; `10.0.0.1.attacker.test` is a public host.

**Daemon transport is long-polling.** The daemon asks "is there work for me?" and
the server holds the request open until there is, or until a timeout of about
thirty seconds. That gives near-instant pickup with almost no idle traffic, and it
is one ordinary HTTP call in each direction — no persistent connection to keep
alive, no reconnect logic, and no async runtime, which this workspace has nowhere
outside the GUI.

Fixed-interval polling was rejected because it forces a choice between latency and
wasted requests: a request filed on the train would wait an interval for no reason.
WebSockets and SSE were rejected for the machinery they add to solve a problem
long-polling already solves at this scale.

✅ **Built** <!--@ crates/sc-server/src/serve.rs -->. The server holds an idle
poll open for `POLL_TIMEOUT`, re-checking every 250ms so a request filed
mid-poll is picked up in well under a second rather than waiting out the window.
The protocol constants are shared with the daemon <!--@ crates/sc-proto/src/wire.rs -->
rather than restated, so the two ends cannot drift.

### A claim expires

<!--@ sc_server::store::CLAIM_TIMEOUT_MS -->

**Found by running it, not by reading it.** Claiming is serialised per
repository: `claim_next` skips any repo that already has something `Claimed`, so
two daemons never work the same tree. The consequence nobody had stated is that
an *abandoned* claim holds its repository **for ever** — nothing else for that
repo can ever be claimed again, no error is raised anywhere, and the only symptom
is a queue that quietly stops moving. A daemon killed mid-draft is enough; so is
an operator curling the work endpoint to see what it returns, which is exactly
how this was found.

A claim now carries `claimed_ms` and is returned to the queue after twenty
minutes, with a note saying why so the developer's page can answer "why is this
queued again".

Three decisions inside that, each the less obvious option:

**Reclaimed in `claim_next`, not on a background thread.** A stale claim has no
consequence until somebody asks for work, so checking at that moment costs one
scan on a request that already scans — no second thread, and no window in which a
sweep and a claim disagree about who holds a repository.

**Twenty minutes, not two.** The two failures are not symmetric: too short
reclaims a *live* draft and puts two daemons on one tree, too long delays a repo
whose daemon is already dead. Only the first corrupts anything, so the timeout
sits well clear of a plausible drafting run rather than close to it. It is not
configurable — an operator tuning it down for snappiness is choosing duplicate
work without the trade being visible — and a `const` assertion fails the **build**
if it is ever shortened past ten minutes.

**A late report is refused** <!--@ sc_server::store::Store -->.
This is the hazard the timeout *introduces*: a daemon that comes back after its
claim expired would otherwise overwrite whatever happened since — a spec another
daemon has drafted, a decision a reviewer has made. Reclaiming stale work is only
safe if the work it reclaimed can no longer write, so both daemon-facing verbs
require the request to still be `Claimed`.

**State alone was not enough**, and the gap only became reachable once several
daemons could poll one server. If the first daemon's claim expires, a *second*
claims the work and is still drafting, the request is `Claimed` — so a state-only
check passes and the first daemon's stale spec lands on top of one being written
right now. The original test missed it because its second daemon had already
finished, which moved the state past `Claimed` and made the check sufficient by
accident. A claim now records **which daemon holds it**, and a report is refused
unless it comes from that machine. A record written before the field existed has
no holder and matches any daemon, so upgrading does not reject a draft that is
legitimately in flight; the window is one claim timeout.

That guard also revealed two existing tests were exercising a transition the
state machine already forbade — a daemon redrafting straight over a spec sitting
in `AwaitingReview`. They now drive the real path (send back, requeue, reclaim),
which is the only way a redraft actually happens.

`claimed_ms` is dropped by `Store::put` on anything not `Claimed`, rather than
cleared at each of the ten transitions out of that state — a rule that holds
until the eleventh is added. A record written before the field existed is treated
as claimed *now* rather than as infinitely stale, so upgrading does not reclaim
every in-flight draft at once.

### The protocol lives in `sc-proto`

✅ **Built.** `wire` and `IntakeKind` sit in `sc-proto` — a crate whose only
dependency is `serde` — and `sc-daemon` re-exports them, so nothing in this
workspace changed at its call sites.

**`sc-server` depends on `sc-proto` and nothing else**
<!--@ crates/sc-server/Cargo.toml -->: no `sc-daemon`, and through it no
`sc-model`, no `sc-workflow`, no `sc-core`. The claim that no model is anywhere
near the public server becomes *literally* true rather than true in spirit, and
the image stops compiling the entire local agent to obtain two type definitions.

**That dependency line is the whole of the separation that matters.** The server
and the desktop agent share a workspace and are still strangers in the build
graph, because `cargo build -p sc-server` compiles that tree and no other — which
is why the brief experiment of splitting the server into its own repository
bought nothing and was reverted. One definition of the protocol, one workspace,
no drift — the failure [17](17-spec-traceability.md) exists to catch, prevented
rather than detected.

The server cannot reuse the existing `Hub`. It is an in-memory, monotonically
growing event vector scoped to **one run** — the wrong shape for a durable queue of
many requests that outlives any process, and an unbounded allocation in something
meant to run for weeks.


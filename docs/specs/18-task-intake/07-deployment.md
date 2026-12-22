## Deployment

**A separate Docker image, installed in Portainer on its own.**
<!--@ deploy/sc-server.stack.yml --> It shares a repository with the rest of this
workspace and nothing else: no dependency on the desktop client, the daemon, or a
model, and — because the image pipeline is **path-filtered**
<!--@ .github/workflows/image.yml --> — no reason for a change to any of them to
redeploy it.

The filter must list every input the server's build actually reads: its crate
tree, `sc-proto`, `Cargo.toml`, **`Cargo.lock`**, `rust-toolchain.toml`, the
`Dockerfile` and `deploy/`. A filter narrower than the build's real inputs ships
a **stale image**, which is silent and worse than an extra rebuild — a bare
`cargo update` changes what the server links without touching a line of its
source.

- **One port, one volume.** All state — requests, drafted specs, credentials —
  lives under a single directory <!--@ crates/sc-server/src/store.rs -->. State
  split across paths is a footgun, because the backup that misses one looks like
  it worked.

#### Deploying without a gap

A single container restarting shows a 502 for the second or two in between, and
closing that needs two things.

**The image checks itself** <!--@ ./Dockerfile -->. `sc-server --health` opens a
TCP connection to its own configured port. Without a healthcheck Docker reports
a container *running* the instant its process is spawned — before the port is
listening — so a proxy in front forwards to a socket nobody is on yet.

The check is a **TCP connect, not an HTTP request**, and that is deliberate:
every route here needs a credential or a configured public surface, so any URL
worth probing returns 401 or 404 on a perfectly healthy server. A check that has
to enumerate which non-200 responses are acceptable is one that eventually calls
a broken server healthy. It is also the binary rather than `curl`, because the
runtime layer is Alpine plus one static binary and adding an HTTP client to the
one component facing the internet buys nothing.

**A Swarm stack rolls forward rather than restarting**
<!--@ deploy/sc-server.swarm.yml -->. `order: start-first` starts the
replacement, waits for its healthcheck, and only then stops the old task.

> **One replica, and raising it corrupts data.** The state is one directory and
> the write lock is a `Mutex` *inside the process*, so two tasks on the same
> volume would both read-modify-write `accounts.json` and silently lose signups —
> and the per-repository claim serialisation would break the same way. This is
> zero-downtime *deployment*, not horizontal scaling; scaling needs the state
> moved somewhere that can arbitrate between processes.
>
> A start-first rollout does overlap the two tasks for a few seconds, which is
> survivable where two steady-state replicas are not: one is draining, the other
> starting, and the window is seconds rather than permanent. It is still a
> window, and a signup landing in it can lose its write.

Both deployment files are checked against the config's environment module in
both directions <!--@ crates/sc-server/src/config.rs -->, so a setting cannot be added to one
and forgotten in the other — which would leave an operator on the Swarm stack
with no box for a cap that exists.
- **Nine environment variables, and the rest is administered from the server's
  own pages** <!--@ crates/sc-server/src/settings.rs -->. Where to listen, which
  volume, the key the rest is sealed with — and the address, the site name and
  the three mail settings.

  **Those last five moved back**, and the reason is worth recording because it
  was not the argument below being wrong. They were *both*: seeded from the
  environment on a first boot and editable from the settings page afterwards.
  On any volume that had been claimed, the variable in the stack was present,
  correct, and ignored. That reads as a broken feature, and it is a worse
  failure than either source alone would be.

  So they have one home. Changing them is a stack edit and a redeploy, which is
  the price of a stack edit either way. The cost, stated rather than glossed: a
  mail key in the environment is readable by `docker inspect` and by anything
  that can see the process, which sealing it in the settings file avoided.

  **This spec used to argue the opposite**, and the reversal is worth recording
  rather than quietly overwriting. It said configuration belonged in the stack
  because a Portainer editor is where a user configures a container, with the
  roster as "the deliberate exception". The exception ate the rule, and the
  reason it did is the one the exception was granted for: editing a stack means
  a redeploy, which restarts the process and drops what was in flight. That is a
  fair price for a bind address and a bad one for raising a ceiling that is
  refusing filings right now, or fixing a mail key at the moment sign-in is
  broken.

  What is left in the stack is what a running server cannot change about itself:
  the socket it listens on, the directory it opens, and the key it would need in
  order to read its own settings. Everything else is read per request from the
  volume, so an edit lands on the next request rather than the next restart
  <!--@ sc_server::settings::SettingsCache -->.

  **The remaining variables survive as seeds** — the public switch, the spec
  flag and the four ceilings — applied once on a volume that has never been
  administered, so an existing deployment upgrades without re-entering anything.

  The address, the site name, the mail settings and the screener are **not**
  among them: they are read from the environment on every boot. Seeding them was
  the mistake this section above records, because a seeded value that the UI can
  also change is one the stack appears to set and does not.

- ~~**The three reversible secrets are sealed on the volume.**~~ **Withdrawn,
  and the module with it.** Sealing existed because a mail key is *replayed*
  rather than compared, so unlike every credential in `auth` it could not be
  hashed — and a volume holding one in the clear would have leaked live
  credentials, which is the property `auth`'s module doc claims for the whole
  system. ChaCha20-Poly1305 with its tag answered that, and the argument was
  sound.

  It stopped having a subject. The mail key moved to the environment, the
  screening key followed it, and nothing reversible was left on the volume. A
  sealing key that seals nothing is worse than none: it is a required variable, a
  boot check that always passes, and four hundred lines that the next reader has
  to understand before discovering they protect nothing. So `seal.rs`, the
  `Sealed` type, the boot canary and `SC_SERVER_SECRET_KEY` are all gone.

  **What was traded away is real and is not recovered elsewhere.** A key in the
  environment is readable by `docker inspect`, by `/proc/<pid>/environ`, and by
  anything that can see the process; sealed on the volume it was not. Rotating
  one is now a redeploy rather than a form. That was accepted for a single source
  of truth, after a variable set correctly in the stack was silently ignored by a
  volume that had already been claimed — which is the failure that started this.

  If a secret ever needs *storing* again rather than *reading*, this section is
  the argument for how, and the git history holds the implementation.
- **A daemon key is minted here, shown once, and stored hashed**
  <!--@ sc_server::routes::private_route::DAEMONS -->. A freshly claimed server
  has none, so nothing can claim work until one exists — the right resting
  state, and better than an environment variable that sits in a stack editor in
  plaintext for the life of the deployment. The seed still refuses one shorter
  than 32 characters, because a short key looks configured while being
  guessable. `sc-web`'s `--no-token` has no equivalent here.
- **Non-root, fixed uid.** The uid is pinned so a volume written by one image tag
  stays readable by the next — an image that changes it on upgrade greets the
  developer with permission errors on data that was fine yesterday.
- **A fresh install is usable but never open.** An unclaimed volume mints a
  claim code at startup and writes it to the container log. It is stored hashed,
  so that log line is the only place it ever appears — and that is a liability
  as much as a safeguard. **The container log's audience is whatever scrapes
  it.** On a host shipping logs to an aggregator, the code's exposure is the
  aggregator's exposure, and a code that never expired would be a standing
  credential published to everyone who can run a query.

  So it **expires** <!--@ sc_server::admin::CLAIM_TTL_MS -->. A minted code is
  good for thirty minutes, and an unclaimed server arms a fresh one on any
  start, so a lapsed code costs a restart rather than a lockout. The bound is
  time, because the audience cannot be bounded.

  **A claimed server arms nothing**, however often it restarts. Re-arming would
  leave a standing way to take the server from its administrator, refreshed on
  every deploy — and the code alone cannot claim anyway: it opens the door to
  the password choice that decides who owns this.

### Logs

**One JSON object per line, on stdout** <!--@ crates/sc-server/src/log.rs -->.
The destination is a log aggregator, and that is what those parse — which turns
"grep the container log and hope" into a query over named fields rather than a
match against a sentence somebody may reword.

- **Every line carries `svc`.** A scraper labels lines with the Docker container
  name, and under Swarm that name carries a task id that changes on every
  redeploy — so anything pinned to it silently stops matching. `svc` does not
  move, and is what dashboards should key on.
- **Messages are fixed strings; the variable part goes in fields.** A message
  built by interpolation is one nobody can query for.
- **One access line per request** <!--@ crates/sc-server/src/serve.rs -->,
  emitted once per *request* rather than per dispatch — the long poll re-runs
  dispatch every 250ms, and logging there would mean four lines a second per idle
  daemon: a log of nothing happening, drowning the log of something happening.
- **The route is classified, not sanitised.** Each request maps onto one of a
  fixed set of labels, and anything unrecognised becomes `other`. A sign-in
  token is a path segment and a bearer credential; a query string is free-form
  caller input. A redactor decides what to remove and is wrong the first time it
  misses something, so this decides what to *keep* — enforced by the return
  type, which cannot borrow from the path.
- **Deliberately not logged:** query strings, bearer tokens, cookies, email
  addresses, and the client IP. Behind the reverse proxy this design assumes,
  the peer address is the proxy's own; reading `X-Forwarded-For` instead would
  put an attacker-controlled header carrying personal data into a log built to be
  shipped elsewhere.
- **No level setting.** Three levels, all of them emitted. A filter would need an
  environment variable, an entry in the stack file, a row in the drift test, and
  a paragraph here — to suppress lines from a server whose whole output is a
  startup banner and one line per request.

*Not built:* nothing authenticates the log itself. Anything that can write to the
aggregator can forge a line under any label, so the log is an operational record
and not evidence.


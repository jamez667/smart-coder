# sc-server

The hosted public web surface (task intake + remote approval, spec 18/20). See repo root AGENTS.md's Architecture section for the hard invariant: this surface never gains an execution path or reaches a model — `sc-daemon` on the dev machine dials out to it instead.

## Web assets ship inside the Rust binary

- The frontend (`web/`, React+Vite+TS) is built separately and embedded via `include_str!` (`src/api.rs`, reading `assets/ui/{index.html,app.js,app.css}`) — not served from a directory on disk. `scripts/check.sh` builds `web/` with `npm ci && npm run lint && npm run build` before the Rust gates (skipped if `assets/ui/app.js` already exists, unless `SC_BUILD_WEB=1`); `scripts/check.ps1` does not build it at all, so a Windows-only check can miss a stale/missing `app.js`.
- A `Content-Security-Policy` header (`src/routes.rs`) deliberately forbids remote subresources — this is what prevents exfiltration if the page is ever compromised. Don't add a `<script src="https://...">` or similar remote reference to the frontend; it will be blocked, by design.

## Verifying for real

- `vite preview` serves only the static frontend — it does not replicate the Rust side (CSP headers, daemon long-poll API, auth). The Playwright e2e suite (`web/e2e/`) always runs Rust-rendered output against the real containerized binary (`web/e2e/fixture.ts`, host port 8799 → container 8420), never against a local `vite preview` process. Don't assume a `vite preview` smoke test proves the same thing as the e2e suite.
- Ports: the e2e fixture binds the container to host `8799`; if you add another local server on that port you'll get a collision, not a clear error.

## Deployment

- Ships as a single static binary in one Docker image (`Dockerfile`), published to `ghcr.io/jamez667/sc-server` by `.github/workflows/image.yml` on push to `main` (path-filtered to `crates/sc-server/**`, `web/**`, `crates/sc-proto/**`, `Dockerfile`, `deploy/**`, etc.) or on a `v*` tag (tag pushes bypass the path filter). Configuration is environment variables, not files — notably `SC_SERVER_DAEMON_KEY(S)`, `SC_SERVER_PUBLIC_REPO(S)`, `SC_SERVER_PUBLIC_BASE_URL` (see `src/config.rs`). `SC_SERVER_PORTAINER_WEBHOOK` is a CI-only secret (optional redeploy trigger), not something the server itself reads.

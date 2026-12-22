# sc-cargo

Reads `Cargo.toml` manifests directly (no `cargo metadata` shell-out) to answer crate-graph questions fast and without a build. Because of that, it only knows declared dependencies — not transitive external crate versions or feature unification; don't use it where you need the resolved dependency graph (use real `cargo tree` for that, as the Crafter's Guarantee check does).

- Surfaces: the `sc-cli` subcommands (`cmd/cargo.rs`) for `list`/`deps <crate>`/`rdeps <crate>` (each with `--json`), and the agent tool `cargo_info` (`sc-tools/src/builtin/cargo.rs`). `rdeps` (reverse deps) is CLI-only, not exposed as an agent tool.
- Its test suite asserts architectural invariants like spec 18's "`sc-server`'s only workspace dep is `sc-proto`" — previously checkable only by eye. If you add a similar crate-graph invariant, prefer a test here over a comment.

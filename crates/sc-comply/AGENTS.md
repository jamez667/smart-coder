# sc-comply

Compliance evidence engine. One engine, not one engine per framework — frameworks are data (TOML packs under `packs/`, currently 10: CIS Controls v8, EU NIS2/DORA/AI Act, GDPR, HIPAA Security Rule, ISO 27001 Annex A, NIST 800-53 Moderate, NIST SSDF, PCI DSS v4, SLSA, SOC 2 TSC). Add a new framework as a pack, not as new Rust code.

- `ControlStatus::Unknown` is a first-class status, not an error case — a control resolves to `Unknown` (never silently `Pass` or `Gap`) when evidence is only partial or the signal-to-noise ratio is too low to trust (`aggregate.rs`). When adding a new collector, make sure it can report `Unknown` rather than guessing.
- Collectors (`src/collectors/`) must not use look-around regex (variable-width lookbehind/lookahead) — keep patterns compatible with the `regex` crate, which doesn't support it.
- Reports render to SARIF (`src/report/sarif.rs`) in addition to the native aggregate report — if you add a new finding type, make sure it maps to a SARIF rule too.

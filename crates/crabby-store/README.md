# Crabby Store / Updater (P1)

Catalog + install/update state machine + Ed25519-signed update
manifest for the Crabby suite, on the Crabby UI engine. No
remote store service, no purchases, no telemetry; the GUI
download is a clearly labeled simulation and no production
signing key is pinned yet (see `src/lib.rs` header for the
honest scope).

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern):
default read-only catalog/installed/update-offers. Install,
update, uninstall, and manifest loading are control actions
requiring confirmation and are audited. There is no way to
inject bare state-machine events (`VerificationPassed`,
`set_installed`, ...): an install must present artifact bytes
that verify (size + SHA-256) against an entry in a manifest
whose signature verified against the host-pinned key, on the
expected channel, no older than the last accepted manifest
(anti-rollback). Downgrades/reinstalls are refused; with no
pinned key, installs are refused outright. Library facade
only, not a network endpoint/MCP server, until a suite agent
bus with caller authentication exists.

## Tests

```sh
cargo test --manifest-path crates/crabby-store/Cargo.toml
```

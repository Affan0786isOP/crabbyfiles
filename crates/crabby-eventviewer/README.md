# Crabby Event Viewer

Standalone system log viewer on the Crabby UI engine. See
[`docs/EVENT_VIEWER.md`](../../docs/EVENT_VIEWER.md) for sources,
the gated-clear policy, the semantic agent API, honest platform
stubs, and workspace integration steps.

Exports (GUI and CLI `--out` alike) are create-new and
owner-only (`0600` on Unix): an existing output path,
including a symlink, is refused rather than overwritten,
since log exports can hold secrets. CSV export neutralises
spreadsheet formulas, including whitespace-prefixed ones.

```
cargo test --manifest-path crates/crabby-eventviewer/Cargo.toml
cargo run  --manifest-path crates/crabby-eventviewer/Cargo.toml -- --sample
```

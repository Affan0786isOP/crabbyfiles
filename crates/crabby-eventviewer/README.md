# Crabby Event Viewer

Standalone system log viewer on the Crabby UI engine. See
[`docs/EVENT_VIEWER.md`](../../docs/EVENT_VIEWER.md) for sources,
the gated-clear policy, the semantic agent API, honest platform
stubs, and workspace integration steps.

```
cargo test --manifest-path crates/crabby-eventviewer/Cargo.toml
cargo run  --manifest-path crates/crabby-eventviewer/Cargo.toml -- --sample
```

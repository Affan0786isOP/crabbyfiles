# Unify Explorer

A cross-platform file explorer for **Windows and Linux** that looks and
behaves the same on both — built entirely in Rust on our own UI engine,
with **no dependencies above the operating system**.

- Own platform layer (Win32/COM, Wayland/X11/D-Bus) — no windowing crates
- Own CPU renderer with optional GPU backends — no GPU driver required
- Own text engine (font parsing, shaping, rasterization)
- Full widget set, theming, animation, accessibility
- Nearby sharing, instant search, dual pane + tabs, queued verified copies,
  batch rename, duplicate finder, folder sync, tags, Quick Look, archives,
  network locations — see `docs/spec/FEATURES.md`

Budgets: ≤30 MiB idle, ≤300 ms cold start, 100k-file folders without freeze,
single self-contained executable.

## Docs
- `docs/spec/BLUEPRINT.md` — full product blueprint
- `docs/spec/FEATURES.md` — researched feature catalogue
- `docs/PLAN.md` — phased implementation plan (all phases in scope)
- `docs/TRACKER.md` — live work tracker
- `docs/adr/` — architecture decision records

## Build
```bash
cargo build --release
cargo test
```

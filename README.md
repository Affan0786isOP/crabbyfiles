# Unify Explorer

A cross-platform file explorer for **Windows and Linux** that looks and
behaves the same on both — so moving between systems feels familiar. Built
entirely in Rust on our own UI engine, with **no dependencies above the
operating system**: no frameworks, no third-party crates, just Rust `std`
and OS APIs. Single self-contained executable.

![Unify Explorer shell](docs/screenshot-shell.png)

## Status

Pre-release **0.1.0**, developed spec-first in tracked phases
(`docs/TRACKER.md`). ~27.6k lines of Rust, **207 tests green**, zero external
crates. The Linux (X11) build is working and screenshot-verified; the
Windows Win32 backend compiles and is awaiting runtime verification on real
hardware; Wayland integration and GPU backends are in progress. Honest
status table: `docs/ARCHITECTURE.md`.

Budgets: ≤30 MiB idle (measured ~11 MiB RSS for the first shell), ≤300 ms
cold start, 100k-file folders without freeze, one small binary
(413 KiB → ~888 KiB as features landed).

## Features

- Own platform layer (Win32, X11/Wayland) — no windowing crates
- Own CPU renderer with optional GPU backends — no GPU driver required
- Own text engine (font parsing, shaping, bidi, rasterization)
- Full widget set, light/dark theming, animation, accessibility tree
- Tabs (pin/reopen/session restore), dual pane, breadcrumbs, command palette
- Queued verified file operations with progress, conflicts, and undo
- Instant search with operators (`ext:`, `size:`, `dm:`, exclusions, OR)
- Batch rename with live preview, duplicate finder, folder compare/sync,
  disk-usage treemap, tags/ratings/collections, saved searches
- Preview pane + Spacebar Quick Look (images, text, EXIF/ID3/FLAC, PDF, hex)
- ZIP archives (own inflate/deflate), FTP/WebDAV/HTTP locations
- **Nearby sharing**: discover nearby devices, PIN-verified accept,
  encrypted full-speed local transfer between Windows and Linux installs

Full catalogue: `docs/spec/FEATURES.md`. User guide: `docs/USER_GUIDE.md`.

## Screenshots

| | |
|---|---|
| ![Shell](docs/screenshot-shell.png) | ![Selected](docs/screenshot-selected.png) |
| ![Context menu](docs/screenshot-menu.png) | ![Preview](docs/screenshot-preview.png) |
| ![Dark mode](docs/screenshot-dark.png) | ![Command palette](docs/screenshot-palette.png) |

(`docs/screenshot-app2.png` — app integration build.)

## Build & run

```bash
cargo build --release
cargo test --workspace
./target/release/unify-explorer
```

Linux needs a running X11 session (or XWayland) and a system font
(DejaVu/Noto). `EXPLORER_START_DIR=/path` chooses the starting folder.

## Install / packaging

- **Linux:** `packaging/linux/install.sh` — per-user install to `~/.local`
  (binary, desktop entry, icons); `--uninstall` to remove.
- **Windows:** `packaging/windows/unify-explorer.iss` (Inno Setup) — see
  `packaging/windows/installer-notes.md`.
- **macOS:** not supported yet — see `packaging/macos-notes.md`.
- Icon: `assets/icon.svg`; PNG sizes via `python3 tools/make-icon.py`
  (standard library only).

## Docs

- `docs/spec/BLUEPRINT.md` — full product blueprint
- `docs/spec/FEATURES.md` — researched feature catalogue
- `docs/PLAN.md` — phased implementation plan (all phases in scope)
- `docs/TRACKER.md` — live work tracker
- `docs/ARCHITECTURE.md` — crate map, dependency policy, budgets, status
- `docs/USER_GUIDE.md` — features and keyboard shortcuts
- `docs/RELEASE_CHECKLIST.md` — release gates
- `CHANGELOG.md` — history by phase
- `docs/adr/` — architecture decision records

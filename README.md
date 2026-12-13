# CrabbyFiles 🦀

**[crabbyfiles.com](https://crabbyfiles.com)**

**One file explorer, identical on Windows, Linux, and Mac.**
Switch operating systems — keep your muscle memory.

Built entirely in Rust on our own UI engine, with **no dependencies above
the operating system**: no frameworks, no third-party crates, just Rust
`std` and OS APIs. Single self-contained executable, no telemetry, no ads,
no account.

![CrabbyFiles shell](docs/screenshot-shell.png)

## Status

Pre-release **0.1.0**, developed spec-first in tracked phases
(`docs/TRACKER.md`, `docs/PLAN.md`). ~100k lines of Rust across 7 crates,
**488 tests green**, zero external crates. The Linux (X11) build is working
and screenshot-verified, including GPU presentation (Vulkan swapchain where
available, Auto/On/Off in Settings, CPU fallback), a parallel copy engine
(10,000 small files ~4x faster than sequential in our VM benchmark), and
async folder listing that streams huge directories without freezing. The
Windows Win32 and macOS Cocoa backends compile and type-check (a real
Windows `.exe` cross-compiles cleanly) but await runtime verification on
real hardware, as does the native Wayland client on a real compositor.
Honest status table: `docs/ARCHITECTURE.md`. Launch plan and pre-launch
blockers: `docs/LAUNCH_PLAN.md`.

Budgets: ≤30 MiB idle (measured ~14 MiB RSS small folder, Xvfb VM),
≤300 ms cold start (window ~6 ms; settle ~27 ms small folder), 100k-file
folders without freeze (~351 ms startup, 36.5 MiB RSS after the
performance pass — see `docs/PERFORMANCE.md`), one binary (~3.7 MiB).

## Features

- Own platform layer (Win32, Cocoa, X11, native Wayland) — no windowing
  crates; clipboard, drag-out to other apps, shell integration
- Own CPU renderer (damage-tracked present) + Vulkan GPU presentation
  where available with CPU fallback — no GPU driver required; own
  PNG/JPEG/GIF/WebP/PDF decoders
- Own text engine (font parsing, fallback, variable fonts, shaping, bidi,
  Arabic/Indic, rasterization)
- Full widget set, light/dark/system theming, accents, density, animation,
  AT-SPI accessibility runtime, 7 languages + RTL mirroring
- Tabs (pin/session restore), dual pane, list/grid/column/gallery views,
  breadcrumbs, command palette, settings, portable mode, migration wizard
- Queued verified file operations with progress, pause, conflicts, undo;
  parallel copy engine for small files, async streaming folder listing;
  embedded terminal, drag shelf, Git badges, paste-clipboard-as-file
- Persistent search index + content search with operators
  (`ext:`, `size:`, `dm:`, `content:"phrase"`, exclusions, OR), saved searches
- Batch rename, duplicate finder, folder compare/sync, auto-organize,
  disk-usage treemap, tags/labels/ratings/collections, properties/permissions/hashes
- Preview pane + Spacebar Quick Look (images, text, EXIF/ID3/FLAC, PDF, hex)
- Archives as folders: ZIP/TAR/gzip/xz/bzip2/zstd/7z/RAR5-stored,
  compress/extract; SMB/WebDAV/FTP/SFTP/HTTP(S) locations (own TLS 1.3 + SSH)
- **Nearby sharing**: mDNS discovery, PIN/QR pairing, trusted devices,
  Noise-encrypted full-speed local transfer, progress/pause/resume
- Sandboxed WASM plugins (own interpreter), signed auto-update mechanism,
  crash handler + session restore; no telemetry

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
./target/release/crabbyfiles
```

Linux needs a running X11 session (or XWayland) and a system font
(DejaVu/Noto). `EXPLORER_START_DIR=/path` chooses the starting folder.
CI (`.github/workflows/ci.yml`) runs fmt + the full test suite on Linux
and builds a downloadable release binary natively on Linux, Windows, and
macOS for every push to `main`.

## Install / packaging

- **Linux:** `packaging/linux/install.sh` — per-user install to `~/.local`
  (binary, desktop entry, icons); `--uninstall` to remove.
- **Windows:** `packaging/windows/crabbyfiles.iss` (Inno Setup) — see
  `packaging/windows/installer-notes.md`.
- **macOS:** `.app` bundle via `packaging/macos/make-app.sh` (unsigned —
  Gatekeeper will warn until notarization is sorted).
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
- `docs/LAUNCH_PLAN.md` — positioning, demo script, pre-launch blockers
- `CHANGELOG.md` — history by phase
- `docs/adr/` — architecture decision records

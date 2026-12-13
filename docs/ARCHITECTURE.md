# Architecture

Unify Explorer is a complete file explorer **and** the UI engine it runs on,
written entirely in Rust with **no dependencies above the operating system**:
no UI framework, no windowing crate, no rendering or text crate, no
third-party crates at all in the shipped product — Rust `std` plus OS APIs
and protocols only (Win32/COM on Windows; X11/Wayland, D-Bus, POSIX on
Linux). See `docs/adr/0001-no-dependencies.md` for the decision record.

## Crate map

| Crate | Role | Depends on |
|---|---|---|
| `crates/foundation` | Geometry, color, config (TOML subset), crypto (X25519, ChaCha20-Poly1305, HKDF), TLS 1.3 core + X.509, i18n | — |
| `crates/platform` | OS layer: window/events/present, clipboard, drag-and-drop, cursor. X11 backend (libX11 FFI), Wayland wire codec, Win32 backend | — |
| `crates/render` | CPU renderer: framebuffer, anti-aliased SDF painter, image codecs (PNG/JPEG/GIF/WebP/BMP/PPM), PDF page renderer + thumbnails | foundation, unify-text |
| `crates/text` (`unify-text`) | Text engine: TrueType parsing, glyph rasterization, segmentation, shaping (GSUB/GPOS), bidi, line breaking | — |
| `crates/ui` | UI engine: layout, widgets, theme, menus, tabs, dialogs, animation, focus, virtualized lists, accessibility tree, plugin API | foundation, render, unify-text |
| `crates/core` (`unify-core`) | Explorer engine: enumeration, ops (progress/cancel/conflicts/undo), trash, watch, batch rename, duplicates, search index, archives (own inflate/deflate), preview/metadata, network clients, nearby sharing, library (tags/collections/session/sync) | — (dev: foundation) |
| `crates/app` (`unify-explorer`) | The application shell composing all of the above | all |

Data flows one way: `platform` produces events → `app` updates state using
`core` for filesystem truth → `ui`/`render`/`text` paint into a framebuffer →
`platform` presents it. The CPU renderer is the baseline everywhere; GPU
backends (Direct3D/Vulkan) are optional acceleration, never a requirement.

## Dependency policy

- **Zero third-party crates** in shipped code. Every parser (fonts, images,
  ZIP, TLS, X.509, DNS-SD) is ours, written from the spec and fuzzed
  (`crates/core/tests/fuzz_parsers.rs`).
- OS libraries via FFI (libX11, Win32) are platform, not dependencies.
- Dev-dependencies are allowed only inside the workspace.
- Rationale: reliability across machines (no driver/framework lottery),
  a single self-contained executable, and full control of memory/startup.

## Budgets

| Budget | Target | Measured (Linux VM, 2026-12-13) |
|---|---|---|
| Idle memory | ≤ 30 MiB | ~11 MiB RSS (first shell); re-measure per release |
| Cold start | ≤ 300 ms | window appears immediately in VM; formal timing pending |
| Binary size | single file, small | 413 KiB first shell → ~888 KiB with full feature set |
| 100k-file folder | no freeze, 60 fps scroll target | virtualized lists; verified rendering in VM |
| External crates | 0 | 0 |

VM numbers are indicative, not real-hardware guarantees.

## Current status (honest)

Workspace: ~27.6k lines of Rust, **207 tests green** as of 2026-12-13.

| Area | Status |
|---|---|
| Linux X11 app (window, input, clipboard, XDND) | Working, screenshot + simulated-input verified |
| Explorer features (tabs, dual pane, ops, rename, search, preview, archives, duplicates, treemap, palette, dark mode) | Implemented in app/core, VM-verified |
| Nearby sharing (mDNS, PIN, encrypted TCP transfer) | Protocol + localhost E2E tested; real two-device test pending |
| Network (FTP/WebDAV/HTTP), TLS 1.3, X.509 | Implemented; TLS chain/signature verification pending |
| Windows Win32 backend | Compiles against windows-gnu target; **not yet runtime-verified on Windows** |
| Wayland | Wire codec implemented; full compositor integration pending |
| Text shaping/bidi/IME | Shaping + bidi implemented; real-IME testing pending |
| GPU backends, accessibility platform bridges (UIA/AT-SPI) | Planned; a11y tree exists in `ui` |
| macOS | Not supported (see `packaging/macos-notes.md`) |
| Code signing, store packaging, license | Undecided / pending |

Live status: `docs/TRACKER.md`. Plan: `docs/PLAN.md`.
Spec: `docs/spec/BLUEPRINT.md`, `docs/spec/FEATURES.md`.

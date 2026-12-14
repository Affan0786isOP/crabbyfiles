# Architecture

CrabbyFiles is a complete file explorer **and** the UI engine it runs on,
written entirely in Rust with **no dependencies above the operating system**:
no UI framework, no windowing crate, no rendering or text crate, no
third-party crates at all in the shipped product — Rust `std` plus OS APIs
and protocols only (Win32/COM on Windows; X11/Wayland, D-Bus, POSIX on
Linux). See `docs/adr/0001-no-dependencies.md` for the decision record.

## Crate map

| Crate | Role | Depends on |
|---|---|---|
| `crates/foundation` | Geometry, color, config (TOML subset), crypto (X25519, ChaCha20-Poly1305, AES-GCM, P-256, RSA/ECDSA/Ed25519 verify), TLS 1.3 client + X.509 chain verification, i18n | — |
| `crates/platform` | OS layer: window/events/present, clipboard (INCR/primary), drag-and-drop source+target, D-Bus client, shell integration. X11 (libX11 FFI), native Wayland client, Win32 + COM shell handlers | — |
| `crates/render` | CPU renderer: framebuffer, anti-aliased SDF painter, damage present, Vulkan SDF/glyph pipeline, image codecs (PNG/JPEG/GIF/WebP/BMP/PPM), PDF page renderer + thumbnails | foundation, crabby-text |
| `crates/text` (`crabby-text`) | Text engine: TrueType parsing, glyph rasterization, segmentation, shaping (GSUB/GPOS), bidi, line breaking, font fallback, variable fonts, Arabic/Indic | — |
| `crates/ui` | UI engine: layout, widgets, theme, menus, tabs, dialogs, animation, focus, virtualized lists, accessibility tree + AT-SPI server, WASM plugin runtime | foundation, platform, render, crabby-text |
| `crates/core` (`crabby-core`) | Explorer engine: enumeration, ops queue (progress/pause/conflicts/verified/undo), trash, watch, batch rename, duplicates, search index + content search, archives (ZIP/TAR/gzip/xz/bzip2/zstd/7z/RAR5), preview/metadata, network clients (SMB/WebDAV/FTP/HTTPS), nearby sharing, library (tags/collections/session/sync), signed updates | foundation |
| `crates/app` (`crabbyfiles`) | The application shell composing all of the above | all |
| `crates/shell-dll` (`crabby-shell-dll`) | Windows Explorer shell extension: `crabby_shell.dll` cdylib re-exporting the COM entry points from `platform::windows_com`, wiring the `render` decoder into `GetThumbnail` | platform, render |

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
| Idle memory | ≤ 30 MiB | ~14 MiB RSS small folder; 36.5 MiB with 100k folder open |
| Cold start | ≤ 300 ms | window ~6 ms, settle ~27 ms (small folder, Xvfb VM) |
| Binary size | single file, small | ~3.7 MiB release with full feature set |
| 100k-file folder | no freeze, 60 fps scroll target | virtualized lists; startup ~351 ms, scroll CPU halved in perf pass |
| External crates | 0 | 0 |

VM numbers are indicative, not real-hardware guarantees.
Details: `docs/PERFORMANCE.md`.

## Current status (honest)

Workspace: ~100.4k lines of Rust, **478 tests green** (1 ignored) as of
2026-12-13 overnight QA. Windows target type-checks clean (all targets).

| Area | Status |
|---|---|
| Linux X11 app (window, input, clipboard, XDND drag-out) | Working, screenshot + simulated-input verified |
| Explorer features (4 views, dual pane, ops queue, terminal, settings, wizard, tags/shelf/Git badges, properties) | Implemented in app/core, VM-verified |
| Search (persistent index, content search, collections) | Working; home-root only, no OCR, no live watching |
| Archives (ZIP/TAR/gzip/xz/bzip2/zstd/7z/RAR5-stored) | Browse/compress/extract in app; RAR compressed entries unsupported |
| Nearby sharing (mDNS, PIN/QR, Noise-encrypted, trusted devices) | Localhost E2E + unit tested; real two-device/LAN test pending (UDP blocked in VM) |
| Network (SMB2/3, WebDAV, FTP, SFTP/SSH, HTTP/S), TLS 1.3 + X.509 chains | Implemented; SFTP verified vs real OpenSSH sshd, SMB signing (CMAC/GMAC/HMAC, 3.1.1 preauth) + SMB3 encryption (CCM/GCM) mock E2E + MS vectors, HTTPS openssl E2E; SMB Kerberos/AES-256, NFS pending |
| Windows Win32 backend + shell integration | Type-checks; **never runtime-verified on Windows**; thumbnail + preview COM DLL (`crabby_shell.dll`) ships with installer/zip; preview handler implemented (IPreviewHandler/IInitializeWithStream/File/IObjectWithSite/IOleWindow/Visuals), unit-tested off Windows; embedded terminal uses ConPTY on Windows (dynamically loaded, 10 1809+), also never runtime-verified |
| Wayland client (shm, input, data-device) | Mock-compositor verified; real compositor untested; no fractional scaling/IME |
| Text shaping/bidi/fallback/variable fonts | Implemented; Indic/Arabic typographic completeness + IME pending |
| GPU (Vulkan SDF/glyph) | Offscreen pipeline matches CPU painter on lavapipe; no presentation/Direct3D yet |
| Accessibility | AT-SPI runtime server; Orca verification + Windows UIA pending |
| i18n/RTL, WASM plugins | 7 languages main chrome + RTL mirroring; sandboxed plugin runtime live-verified |
| Updates/crash/session | Signed-update mechanism (no server yet), crash log, session restore |
| Android companion | Kotlin skeleton, source only, never compiled |
| macOS | Not supported (see `packaging/macos-notes.md`) |
| Code signing, store packaging, license | Undecided / pending |

Live status: `docs/TRACKER.md`. Plan: `docs/PLAN.md`.
Spec: `docs/spec/BLUEPRINT.md`, `docs/spec/FEATURES.md`.

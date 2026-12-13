# Work Tracker

Updated: 2026-12-13

| Phase | Status | Notes |
|---|---|---|
| Spec & blueprint | Done | BLUEPRINT.md, FEATURES.md |
| GitHub repo | Done | github.com/roshan1595/unify-explorer (private), access verified |
| 1 Foundation + Platform | Done (Linux) | X11 window/events/present via libX11 FFI; Windows stub structured |
| 2 Render + Text | Done (core) | CPU painter AA; TTF parse/raster/measure/segment |
| 3 UI Engine | In progress | layout/widgets/theme/focus/virtual list + app shell window |
| 4 Explorer Core | In progress | ops/undo/batch rename/duplicates/search index/loader |
| 5 Native Integration | Pending | |
| 6 Search/Preview/Archives/Network/Nearby | Pending | |
| 7 GPU/A11y/i18n/Plugins | Pending | |
| 8 Release | Pending | |

## Log
- 2026-12-13: Project founded. Spec, feature catalogue, plan, tracker written.
  Monorepo scaffolded. Phase 1–4 crate work started in parallel.
- 2026-12-13: All crates built std-only; 84 workspace tests green. App shell window renders sample folder (screenshot verified), 413 KiB binary, ~11 MiB RSS idle in VM — inside budgets.

- 2026-12-13: ZIP archive (own inflate/deflate/CRC32, zip-slip safe, Python zipfile interop verified) + nearby-sharing protocol (mDNS discovery, PIN pairing, TCP transfer with SHA-256 verify, localhost E2E tested). UI: context menus, tabs, dialogs, animation, accessibility tree. Platform: X11 clipboard + XDND drag-and-drop + cursor shapes. 111 workspace tests green.

- 2026-12-13: App integration landed: context menus, live search, address editing, multi-select, copy/cut/paste, trash, F2 rename, grid view, sortable headers, history, tabs (Xvfb+xdotool verified, real FS effects). Image codecs PNG/BMP/PPM+thumbnails, crypto X25519/ChaCha20-Poly1305/HKDF (RFC vectors), TOML-subset config. 126 workspace tests green, 588 KiB binary.

- 2026-12-13: Windows Win32 backend (workspace checks against windows-gnu target), Wayland wire codec. Preview/metadata (EXIF/ID3/FLAC/PDF/text/hex), freedesktop trash, inotify watcher, text shaping (GSUB ligatures, GPOS/kern), bidi, line breaking. 163 workspace tests green.

- 2026-12-13: App: preview pane, quick look, dark mode persisted, dual pane, breadcrumbs, command palette, batch rename dialog, duplicates view, treemap, nearby dialog. Net FTP/WebDAV/HTTP, i18n, plugin API. 185 tests green. Local only per Roshan email; zip + push at completion.

- 2026-12-13: TLS 1.3 core (RFC 8448 vectors) + X.509 parser/hostname verify (chain/signature verify pending). Library: tags/ratings/comments, collections, session, recents/favorites, folder compare/sync, auto-organize. Parser fuzzing no panics. 207 tests green. Local only.

- 2026-12-13: Signature verification RSA PKCS1/PSS, ECDSA P-256, Ed25519, SHA-512 (OpenSSL fixtures), cert signature verify. Packaging Linux/Windows, icon, user guide, architecture, release checklist, changelog. 214 tests green. Local only.

- 2026-12-13: Native Wayland client (registry/xdg/shm/input, mock-compositor E2E; real compositor untested in VM) + Vulkan GPU exploration (lavapipe clear+readback verified, CPU fallback). 224 tests green.

- 2026-12-13 (offline): SMB2 client + NTLMv2 (MS-NLMP vector, mock E2E), D-Bus codec (real dbus-daemon verified) + AT-SPI mapping, Wayland event/opcode fixes, JPEG baseline+progressive decoder. Local only.

- 2026-12-13 (offline): GIF + lossless WebP decoders; app a11y tree + Tab focus traversal + focus ring; nearby mDNS browsing + receiver mode with PIN accept (UDP blocked in VM, unit-tested). Local only.

- 2026-12-13 (offline): TLS1.3 socket driver + chain verification + HTTPS in net (openssl s_server E2E); TAR/gzip full + 7z reader (stored/deflate/delta; LZMA pending). Local only.

- 2026-12-13 (offline): LZMA/LZMA2 decoder + xz container; default .7z works. Nearby sharing v2 Noise XXpsk0 encrypted, persistent identity. Local only.

- 2026-12-13 (offline): TLS all suites/groups + HRR (AES-GCM, P-256); persistent search index + global search Ctrl+Shift+F. Local only.

- 2026-12-13 (offline): AT-SPI runtime server + D-Bus client; Vulkan SDF/glyph pipeline matching CPU painter (diff<=1). Local only.

- 2026-12-13 (offline): bzip2 + zstd decoders; column/gallery views; embedded PTY terminal. Local only.

- 2026-12-13 (offline): settings window, accents/density/font, portable mode; font fallback, variable fonts, Arabic/Indic shaping. Local only.

- 2026-12-13 (offline): trusted devices TOFU, QR pairing, transfer progress/pause; network browsing SMB/WebDAV/FTP/HTTP in app. Local only.

- 2026-12-13 (offline): tags/labels/ratings UI, Git badges, drag shelf, paste-as-file; ops queue with progress/conflicts/verified copy/undo. Local only.

- 2026-12-13 (offline): XDND drag source + INCR + Wayland data-device; content search + saved searches/collections. Local only.

- 2026-12-13 (offline): archive browsing/compress/extract in app; full Properties dialog. Local only.

- 2026-12-13 (offline): i18n 7 languages + RTL mirroring; signed updates, crash handler, session restore. Local only.

- 2026-12-13 (offline): shell integration — argv paths/--select/--register-shell CLI; Linux .desktop actions + mimeapps default + Nautilus/Dolphin/Nemo menus; Windows HKCU context menus/default handler/thumbnail-preview registration (COM skeleton, DLL not shipped), known folders, Recycle Bin via SHFileOperation; Settings → System toggles. Windows runtime untested. Local only.

- 2026-12-13 (offline): WASM plugin runtime + host ABI; shell integration Linux/Windows registry plan. Local only.

- 2026-12-13 (offline): migration wizard (Nautilus/Dolphin/.reg import, path equivalents, appearance, default manager) + PINNED sidebar; compare/sync UI; auto-organize UI. Local only.

- 2026-12-13 (offline): PDF renderer; migration wizard, compare/sync + auto-organize UI. Local only.

- 2026-12-13 (offline): lossy+animated WebP; performance pass (100k startup 554->351ms, RSS 43->36.5MiB). Local only.

- 2026-12-13 (offline): RAR5 stored reader; Android companion skeleton. Local only.

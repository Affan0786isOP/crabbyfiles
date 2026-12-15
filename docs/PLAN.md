# Implementation Plan — All Phases In Scope

Spec-driven development: every phase has a spec section in
`docs/spec/BLUEPRINT.md`, acceptance criteria, tests, and a tracker entry.
Phases are sequencing, not scope cuts. Work continues phase to phase
without stopping until the full product is done.

Status key: `[x]` done and verified in the VM · `[~]` implemented but
partial or awaiting real-hardware/real-service verification · `[ ]` not yet.

Last audited: 2026-12-13 (overnight QA; 478 tests green, ~100.4k lines Rust).
Status since then: v0.1.3 pre-release (2026-12-14), 620 tests;
see `docs/TRACKER.md` for live status — this plan is the phase map,
not the current-state record.

## Phase 1 — Foundation + Platform
- [x] foundation crate: geometry, color, config, crypto, TLS 1.3, i18n
- [x] platform crate: unified events; Linux X11 window + present
- [~] Windows Win32 backend: implemented, type-checks against
      `x86_64-pc-windows-gnu`; **never run on real Windows yet**
- [~] Wayland client: native wire protocol, mock-compositor verified;
      real compositor untested
- Accept: window opens on Linux, events flow, framebuffer presents,
  tests green — **met on Linux/X11**

## Phase 2 — Render + Text
- [x] render crate: framebuffer, SDF painter, shadows, clip, damage present
- [x] image codecs: PNG/JPEG/GIF/WebP (lossless + lossy + animated)/BMP/PPM,
      PDF page renderer
- [x] text crate: TTF parse, glyph raster, measurement, segmentation,
      GSUB/GPOS shaping, bidi, line breaking, font fallback, variable
      fonts, Arabic joining, Indic reordering basics
- [~] complex-script completeness (Indic conjuncts/mark positioning,
      Arabic calt), CBDT color-emoji rasterization, CFF outlines
- Accept: polished static shell renders with real text; screenshot
  verified — **met, and far beyond static**

## Phase 3 — UI Engine
- [x] layout (flex/grid/scroll/virtualized list), widgets, theme
      (light/dark/system, accents, density), focus traversal, menus,
      text field, tabs, dialogs, animation, accessibility tree
- [x] app shell: list/grid/column/gallery views, dual pane, breadcrumbs,
      command palette, settings window, migration wizard
- Accept: explorer shell at full polish on our engine — **met in VM**

## Phase 4 — Explorer Core
- [x] operations queue (copy/move/trash, progress, pause/cancel,
      conflicts, verified copy, undo/redo), multi-select,
      rename/batch rename, duplicates, folder compare/sync, folder sizes,
      tags/labels/ratings, collections, drag shelf, Git badges,
      embedded terminal, properties/permissions/hashes
- [~] async enumeration: loader + background index/thumbnails exist;
      some listings and archive/network ops still run on the UI thread
- Accept: real file management end-to-end, verified on sample + 100k
  folders — **met in VM** (100k startup ~351 ms after performance pass)

## Phase 5 — Native Integration
- [x] drag-and-drop with other apps (XDND source + target, Wayland
      data-device), clipboard formats incl. INCR + primary selection,
      paste-as-file, shell context menus + default-handler registration
      (Linux verified; Windows registry plan implemented)
- [~] thumbnails: own decoders, async; OS thumbnail providers not used;
      Windows thumbnail + preview COM handlers ship as `crabby_shell.dll` (IPreviewHandler & friends implemented, unit-tested off Windows); never run on real Windows
- [ ] IME composition in our engine; HiDPI/fractional scaling
- [~] Wayland: clipboard/drag/drop implemented, mock-verified only
- Accept: behaves as a native citizen on Windows and Linux desktops —
  **partial: Linux/X11 yes; Windows + real Wayland unverified**

## Phase 6 — Search, Preview, Archives, Network, Nearby Share
- [x] persistent search index + content search + saved searches;
      Quick Look previews + metadata (EXIF/ID3/FLAC/PDF/text/hex)
- [x] archives as folders: ZIP/TAR/gzip/xz/bzip2/zstd/7z (incl. LZMA),
      RAR5 stored entries; compress/extract in app
- [x] network: SMB2/3 + NTLMv2 (signing incl. 3.1.1 preauth integrity,
      SMB3 AES-128-CCM/GCM encryption), WebDAV, FTP, SFTP (own SSH
      transport), HTTP(S) browsing in app;
      TLS 1.3 all suites/groups + HRR, chain verification, HTTPS
- [x] nearby sharing: mDNS discovery, Noise XXpsk0 encrypted transfer,
      trusted devices (TOFU), QR pairing, progress/pause/resume;
      Android companion skeleton (source only, uncompiled)
- [ ] OCR/semantic search; NFS; RAR compressed entries (unpublished
      algorithm); SMB Kerberos + AES-256 ciphers
- Accept: feature catalogue parity checks pass — **mostly met;
  exceptions listed above**

## Phase 7 — GPU Backends, A11y, Localization, Plugins
- [~] Vulkan SDF/glyph pipeline offscreen, matches CPU painter (diff ≤1
      on lavapipe); no swapchain/presentation yet; no Direct3D backend;
      CPU renderer remains the shipped path with fallback by design
- [~] accessibility: AT-SPI runtime server + D-Bus client, focus events;
      not yet verified with Orca; no Windows UIA bridge
- [x] i18n: 7 languages for main chrome, CLDR plurals, localized
      numbers/dates, RTL mirroring (deeper dialogs still English)
- [x] sandboxed plugins: own WASM interpreter + capability-checked host
      ABI, palette commands, example plugin verified live
- Accept: — **partial; GPU presentation, UIA, Orca verification remain**

## Phase 8 — Release
- [x] packaging: Linux installer verified end-to-end, Windows Inno Setup
      script, icon, user guide, architecture/privacy/update docs
- [x] signed auto-update mechanism (no server configured yet),
      crash handler + session restore, parser fuzzing, performance pass
      vs budgets (see `docs/PERFORMANCE.md`)
- [ ] real-hardware validation (Windows + Linux desktops, real GPU,
      real Wayland compositor, two-device nearby share)
- [ ] code signing, license decision, store packaging
- Accept: — **not yet; blocked on hardware + product decisions**

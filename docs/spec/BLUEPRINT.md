# Full Product Blueprint — Explorer + Our Own UI Engine

Date: 2026-12-13
Status: Firm direction. This supersedes the narrow-engine spec.
Development model: agent-driven. Code volume is not a constraint.
Correctness, polish, and performance are the constraints.

## 1. The product

A complete file explorer for Windows and Linux — same polished interface,
same behavior, same shortcuts on both — built entirely in Rust on a UI
engine we build ourselves, from the platform layer up.

Not an MVP. The target is a finished product that can replace Windows File
Explorer and the Linux file managers (Nautilus/Dolphin/Thunar) for daily
use, and feel better than all of them: faster, lighter, consistent.

## 2. Dependency policy — pure Rust, own engine, audited crypto

We own the entire stack above the operating system:

- **No UI framework** (no Slint/GPUI/Qt/Electron/Tauri/webview).
- **No windowing crate** (no winit) — we talk to Win32, X11, and Wayland
  ourselves.
- **No rendering crate** — our own 2D renderer: CPU software rendering as
  the always-works baseline, our own GPU backends (Direct3D on Windows,
  Vulkan on Linux) as acceleration.
- **No text crate** — our own font parsing, shaping, layout, and rasterizer
  (see §4.3; this is the hardest subsystem and gets real investment).
- **No third-party crates by default** in the shipped product, beyond
  the Rust standard library — with one audited exception class:
  exact-pinned pure-Rust cryptography (RustCrypto/dalek) under
  ADR 0002, allowlisted and `cargo audit`-checked in CI. Pure Rust,
  own UI engine, audited pure-Rust crypto — no C, no frameworks.
  Image codecs, archive formats, search index, config format: ours,
  or OS-provided where the OS is the right owner (e.g. shell
  thumbnail providers, OS clipboard formats).

The only things below us are the OS itself: Win32/COM on Windows;
X11/Wayland protocols, D-Bus, and POSIX on Linux. Those are not
dependencies we can or should replace — they are the platform.

Honest consequence: Unicode data tables, font format specs (TrueType/
OpenType), image formats (PNG/JPEG/WebP), and archive formats (ZIP/7z/tar)
must be implemented by us from their public specifications. That is a lot
of code, and agent-driven development is exactly why it is feasible. Each
such subsystem gets fuzzing and conformance tests, because parsers are
where security bugs live.

## 3. Design language — polished, not cloned

- One design system, identical on both platforms: typography scale,
  spacing, color tokens, elevation/shadows, corner radii, icon set drawn
  by us (vector, resolution-independent).
- Light and dark themes, follows OS setting, user-overridable; accent color
  from OS where available.
- Motion: subtle, physics-based (spring) animations for menus, navigation,
  drag, progress; respects reduced-motion settings; never blocks input.
- Density options (comfortable/compact), HiDPI-correct at every scale
  factor, fractional scaling on Wayland.
- Familiar where it matters: layout and shortcuts a Windows Explorer user
  already knows, refined — not a pixel clone, and not foreign on Linux.

## 4. The UI engine (entire, ours)

### 4.1 Platform layer
- Windows: Win32 windows, message loop, DPI awareness, IME (TSF), clipboard,
  drag-and-drop (OLE), accessibility (UI Automation provider), shell
  integration (icons, thumbnails, context-menu extensions, Recycle Bin,
  known folders, search index, file associations).
- Linux: Wayland (xdg-shell, fractional scale, text-input/IME, clipboard,
  drag-and-drop, portals) and X11 fallback; D-Bus (trash, notifications,
  file manager interface), desktop entries, thumbnailers, GVfs/network
  mounts, inotify watching.
- Unified internal event model so everything above is platform-blind.

### 4.2 Rendering
- Retained scene graph with damage tracking; repaint only what changed.
- CPU renderer: anti-aliased shapes, gradients, shadows, rounded rects,
  image scaling, text glyphs — fast enough alone for the full UI.
- GPU backends (Direct3D 11/12, Vulkan): same scene graph, accelerated;
  automatic fallback to CPU on any driver failure. GPU is never required.
- Vector icon rendering at exact size; thumbnail pipeline with bounded
  cache, async decode, cancellation.

### 4.3 Text engine
- Font discovery (system fonts), TrueType/OpenType parsing, variable fonts.
- Shaping: OpenType layout (GSUB/GPOS), complex scripts (Indic, Arabic,
  Thai…), bidirectional text, grapheme/word segmentation, line breaking.
- Rasterization: hinted + grayscale/ subpixel AA glyphs, glyph cache.
- Editing model: cursor/selection by grapheme/word, IME composition,
  undo/redo, clipboard — the GPUI text-field work is the behavioral spec.

### 4.4 Layout & widgets (complete set)
- Layout: flex, grid, stack, scroll containers, virtualized list/grid/tree
  (100k+ items), split panes, tabs with tear-off/merge, overlays/popups,
  menus, tooltips, dialogs.
- Controls: buttons, toggles, checkboxes, radios, sliders, text fields,
  combo boxes, list/tree views, data grid with sortable/resizable columns,
  progress bars/rings, breadcrumbs, address/search fields, command bar,
  status bar, navigation sidebar, preview/details panes.
- Input system: focus management, tab order, keyboard navigation everywhere,
  shortcuts with user remapping, mouse/touch/pen, drag-and-drop with
  previews and auto-scroll.
- Accessibility: full tree with roles/names/states, screen-reader tested
  (NVDA/JAWS on Windows, Orca on Linux), high-contrast support.
- Theming/animation systems as in §3; localization framework with RTL.

## 5. The explorer (complete feature set)

- Navigation: tabs, dual-pane option, breadcrumbs + editable address,
  back/forward/up/history, pinned/quick access, recent, favorites,
  session restore, multiple windows.
- Views: details (sortable/groupable columns), icons (all sizes), tiles,
  content, gallery; grouping, filtering, saved view settings per folder.
- File operations: copy/move/delete/rename (batch rename), with progress,
  speed/ETA, pause/cancel, conflict resolution, undo/redo, trash/Recycle
  Bin, permanent delete, secure handling of permission errors.
- Selection: multi-select, keyboard selection, select-all/invert, checkboxes
  mode, range selection, type-to-select.
- Search: instant current-folder filter; full indexed search (name +
  content) using OS index where available, our own index otherwise;
  filters by type/date/size; search in archives optionally.
- Preview/details: image/video/audio/document previews, metadata editing
  (EXIF, tags, ratings), properties dialog (permissions/ACLs, hashes,
  versions), checksum tools.
- Archives: browse ZIP/7z/tar as folders; compress/extract with progress.
- Network & devices: SMB/NFS/FTP/SFTP locations, removable drives, phones/
  MTP where OS supports, cloud placeholder awareness (OneDrive etc.).
- **Nearby sharing (like Android Quick Share / Nearby Share):** right-click
  any file/folder → Share nearby → nearby devices appear with names/avatars;
  receiver gets an accept prompt with a matching PIN/emoji verification;
  transfer runs over the local network (Wi-Fi/LAN) at full speed with
  progress, pause/resume, and folder support. Discovery via mDNS/DNS-SD on
  LAN plus Bluetooth LE advertisement where available; pairing by PIN/QR
  for first contact, trusted-device list after; end-to-end encrypted
  transfer (our own Noise-style handshake over audited pure-Rust
  crypto primitives, ADR 0002); visibility controls (everyone / contacts /
  trusted only / hidden), receive folder setting, auto-accept for trusted
  devices optional. Works Windows↔Linux↔Windows between our explorer
  installs; companion Android app later so phone↔PC sharing is first-class.
  Interop note: Google Quick Share and Apple AirDrop are proprietary
  protocols — we ship our own open protocol first, and evaluate Quick Share
  interop separately rather than depending on it.
- Integration: shell context-menu extensions, "open with", default-app
  handling, send-to, share, print, set-as-wallpaper, terminal here,
  run-as-admin/elevated operations, file watching with live updates.
- Power features: command palette, keyboard-first everything, saved
  searches, folder comparison, duplicate finder, disk-usage view,
  batch operations, scripting/plugin API (sandboxed) — after core parity.
- Settings: everything configurable, portable mode, import bookmarks/
  settings from Explorer/Nautilus/Dolphin, migration assistant for
  Windows→Linux switchers (explains drives→mounts, Recycle Bin→Trash,
  `C:\Users\…`→`/home/…`).

Researched feature catalogue (Reddit sentiment, competitor sets, Everything,
Finder): see FEATURE_CATALOGUE.md. Headline loved features: speed, dual
pane + tab groups, queued/resumable verified copies, instant Everything-
style search with folder sizes, batch rename, duplicate finder, folder
sync, tags/color labels, Spacebar Quick Look, column/branch views,
collections/smart folders, scripting/customization, portable mode.

## 6. Architecture

```
explorer-app        Screens, commands, settings, migration assistant
explorer-core       File engine: enumeration, operations, search, watch
platform-win        Win32/COM adapters      platform-linux  Wayland/X11/D-Bus
ui-engine           Scene graph, layout, widgets, theming, animation, a11y
text-engine         Fonts, shaping, layout, rasterization, editing
render-engine       CPU renderer + Direct3D/Vulkan backends, image codecs
foundation          Unicode data, math, collections, async runtime, config
```

Rules: strict layering; UI knows nothing about files; core knows nothing
about pixels; every layer testable headlessly; file operations always in
workers with progress/cancel/undo; UI thread never blocks on disk or
network.

## 7. Performance budgets (hard)

- Idle memory ≤ 30 MiB; cold start ≤ 300 ms to usable window.
- 100k-file folder: instant open, 60fps scroll on CPU rendering.
- Copy operations saturate disk, not CPU; hashing/indexing yield to UI.
- Binary: single self-contained executable per platform; no installer
  required (portable), installer optional.

## 8. Build order (full product, sequenced — not MVP-scoped)

1. Foundation + platform layer (window, input, events on Win/Linux).
2. Render engine (CPU) + text engine core; polished static shell rendering.
3. Layout + widget set + theming/animation; explorer shell at full polish.
4. Explorer core: async enumeration, operations with progress/undo, trash.
5. Native integration: icons/thumbnails, DnD with other apps, shell menus.
6. Search/index, previews/metadata, archives, network locations, nearby sharing.
7. GPU backends, accessibility hardening, IME/localization, plugin API.
8. Real-hardware validation (Windows + multiple Linux desktops), fuzzing,
   performance passes, release packaging + auto-update.

Each phase ends verified: tests, screenshots, interaction simulation,
measurements against the budgets. Sequencing is about order, not scope —
everything above is in the product.

## 9. Risks, stated plainly

- Text shaping and Wayland/Win32 edge cases are the long tail; budget real
  time and conformance tests.
- Zero third-party crates means we own parser security (fonts, images,
  archives) — fuzz everything that parses untrusted files.
- Windows shell integration (COM extensions, UIA, TSF) is deep; verify on
  real Windows early and often, not only in a Linux VM.
- This is a multi-year-scale product for a human team; agent-driven
  development compresses implementation, not the need for verification.

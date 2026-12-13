# Implementation Plan — All Phases In Scope

Spec-driven development: every phase has a spec section in
`docs/spec/BLUEPRINT.md`, acceptance criteria, tests, and a tracker entry.
Phases are sequencing, not scope cuts. Work continues phase to phase
without stopping until the full product is done.

## Phase 1 — Foundation + Platform
- [ ] foundation crate: geometry, color, unicode basics
- [ ] platform crate: unified events; Linux X11 window + present; Windows stub
- Accept: window opens on Linux, events flow, framebuffer presents, tests green

## Phase 2 — Render + Text
- [ ] render crate: framebuffer, painter, rounded rects, shadows, clip
- [ ] text crate: TTF parse, glyph raster, measurement, segmentation
- Accept: polished static shell renders with real text; screenshot verified

## Phase 3 — UI Engine
- [ ] layout (flex/grid/scroll/virtualized list), widgets, theme, focus,
      menus, text field, tabs, dialogs, animation, accessibility tree
- Accept: explorer shell at full polish on our engine

## Phase 4 — Explorer Core
- [ ] async enumeration, operations (copy/move/delete, progress, conflicts,
      undo, trash), multi-select, rename/batch rename, search index,
      duplicates, folder sync, folder sizes
- Accept: real file management end-to-end, verified on sample + 100k folders

## Phase 5 — Native Integration
- [ ] OS icons/thumbnails, drag-and-drop with other apps, shell context
      menus, clipboard formats, IME, HiDPI/fractional scaling, Wayland
- Accept: behaves as a native citizen on Windows and Linux desktops

## Phase 6 — Search, Preview, Archives, Network, Nearby Share
- [ ] instant index + content/OCR search, Quick Look previews, metadata,
      archives as folders, SMB/NFS/FTP/SFTP/WebDAV, nearby sharing protocol
- Accept: feature catalogue parity checks pass

## Phase 7 — GPU Backends, A11y, Localization, Plugins
- [ ] Direct3D/Vulkan backends with CPU fallback, screen-reader hardening,
      i18n/RTL, sandboxed plugin/scripting API

## Phase 8 — Release
- [ ] real-hardware validation (Windows + Linux desktops), fuzzing parsers,
      performance passes vs budgets, packaging + auto-update

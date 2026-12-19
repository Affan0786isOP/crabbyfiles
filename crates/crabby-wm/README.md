# Crabby Window Management

Tiling layouts, snap zones, workspaces (virtual desktops),
Alt-Tab MRU switcher, multi-monitor placement, focus policies
and a guarded semantic agent API for the Crabby suite — on the
shared Crabby UI engine (own platform/render/text/theme crates,
pure Rust, no frameworks, no webview, no new dependencies, no
emojis; icons are drawn vector shapes).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching the
root workspace. Suite integration only needs to add
`crates/crabby-wm` to the root members list (and drop that
table and this crate's `Cargo.lock`).

## Run

```sh
cargo run --manifest-path crates/crabby-wm/Cargo.toml
cargo run --manifest-path crates/crabby-wm/Cargo.toml -- --theme glass --view alttab
cargo run --manifest-path crates/crabby-wm/Cargo.toml -- --view overview --render out.png
```

## What's real, what's model

- **Real:** the geometry/state engine (integer layouts, state
  machine, MRU, focus policies, shortcut registry with conflict
  detection) and the Linux host probe (session environment,
  `/sys/class/drm` outputs, compositor process scan).
- **Model:** the windows. No compositor control channel is
  wired yet, so nothing here moves real windows. The sidebar
  probe and `docs/WINDOW_MANAGEMENT.md` document the control
  paths (X11/EWMH, Wayland `wlr-foreign-toplevel` /
  `ext-foreign-toplevel-list` + `ext-workspace`, Win32,
  macOS Accessibility) and why Wayland
  has no generic window list.
- **Safety:** closing a window always requires confirmation —
  in the UI dialog and in the agent API (deny-by-default
  permissions, separate `can_close`, per-call confirmation,
  audit either way). There is no kill/force-close anywhere.

## Layout of the crate

- `src/model.rs` — geometry, BSP/grid/master-stack/floating
  layouts, snap zones + named snap layouts, drag-to-edge
  detection, workspaces, monitors, state machine, focus
  policies, directional focus, Alt-Tab session, demo desktop.
- `src/shortcuts.rs` — chord parse/format, registry, defaults.
- `src/probe.rs` — honest host readout + control-path notes.
- `src/shell.rs` — shell-depth layer: accessibility/focus-order
  tree (workspaces, monitors, windows in MRU order, task
  switcher), display-text sanitisation for app/persisted names,
  and identifier-free validation diagnostics. Hostile geometry
  and restored session state are clamped/repaired, never
  panicked on; titles are announced sanitised and capped, and
  window contents are never exposed.
- `src/agent.rs` — deny-by-default semantic agent API + bounded
  audit; read-gated accessibility tree/diagnostics, and a
  generic `attempt_action` dispatch that refuses every
  mutating/unknown verb (typed permission-gated methods only).
- `src/rules.rs` — window rules: app/title patterns (exact/
  contains/prefix/suffix/glob), per-field priority merge with
  provenance trace, once-rules, validation, apply-to-model.
- `src/placement.rs` — struts/work-area, placement strategies
  (centre/cascade/smart least-overlap/under-pointer), stacking
  layers + stable restack/raise/lower, focus-stealing
  prevention and focus fallback.
- `src/drag.rs` — interactive move/resize geometry: resize
  handles, size constraints (min/max/aspect/increments), drag
  threshold, edge resistance, magnetic snapping with guides,
  snap preview, titlebar reachability, off-screen rescue,
  keyboard move/resize.
- `src/main.rs` — GUI demo: tiling canvas, workspace overview,
  Alt-Tab overlay, opaque close-confirmation dialog.
- `src/chrome.rs`, `src/png.rs` — suite chrome/palette and PNG
  writer copies (same pattern as the other suite crates).

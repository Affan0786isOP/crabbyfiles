# Crabby WM

Window-management **model and preview** for the Crabby suite:
workspaces, MRU Alt-Tab, tiling/snap geometry and focus policy
— on the shared Crabby UI engine (own platform/render/text/
theme crates, pure Rust, no frameworks, no webview, no new
dependencies, no emojis).

> **This does not manage real windows.** The GUI renders the
> model with sample windows on a preview desktop. Wiring it to
> a Wayland compositor, X11, Win32 or macOS window management
> is integration work; the model is the part that can be built
> and tested honestly today.

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching the
root workspace. Suite integration only needs to add
`crates/crabby-wm` to the root members list (and drop that
table and this crate's `Cargo.lock`).

## Run

```sh
cargo run --manifest-path crates/crabby-wm/Cargo.toml
cargo run --manifest-path crates/crabby-wm/Cargo.toml -- --theme glass --state alttab --render out.png
```

States for QA: `desktop`, `alttab`, `tiled`. Keys: Tab
starts/steps Alt-Tab, Enter commits, Escape cancels, 1-4
switch workspaces.

## Window

Light, Dark and Glass themes (sample windows and the control
panel stay opaque in Glass; only chrome is translucent). Left:
preview desktop with workspace strip (per-workspace counts),
sample windows in stacking order (focused = navy title bar +
crab border), taskbar strip including minimized windows, and
the Alt-Tab overlay in MRU order. Right: focused-window
controls (minimize/maximize/close/restore/pin-to-all-
workspaces/move-to-next-workspace), a 3x3 snap grid, tile
(master-stack) and cascade, Alt-Tab and new-window buttons,
and the focus-policy cycle (click-to-focus, focus-follows-
mouse, sloppy).

## Honest limits

- Model/preview only: no compositor or OS window-server
  integration, no real window contents, no drag/resize input,
  no multi-monitor or HiDPI placement logic yet.
- Sample windows are seeded demo data, labelled as a preview
  in the title bar and status bar.
- The agent API is a library facade, not a network endpoint:
  read by default, workspace switching only with an explicit
  control grant, closing windows and reading titles never
  offered.

## Core (`src/lib.rs`)

- `model` — integer geometry, snap zones (halves/quarters/
  maximize/center, gap-aware, non-overlapping), master-stack
  tiling, cascade placement, workspaces, pinning, minimize/
  restore with remembered floating rect, MRU focus with
  refocus-on-loss, Alt-Tab session (preview/commit/cancel),
  three focus policies. Invariants are pinned by tests.
- `agent` — deny-by-default semantic facade with action
  catalogue and audit trail; titles withheld.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-wm/Cargo.toml
```

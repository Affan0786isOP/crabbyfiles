# Crabby Window Management / Workspaces / Alt-Tab

Status: standalone crate `crates/crabby-wm` (own empty
`[workspace]`, not yet in the root members list). Pure Rust on
the shared Crabby UI engine; no new external dependencies; no
emojis; Light/Dark/Glass with opaque dialogs and content
surfaces.

## What it is

A window-management **model + geometry engine** with a GUI demo
surface, built so the same core can later drive a real
compositor channel — or become the window manager of a Crabby
compositor/shell.

- **Tiling layouts** (`model::layout_rects`): BSP (balanced
  recursive split of the longer axis), grid (aspect-aware
  columns, last row stretches), master-stack (configurable
  master count and per-mille ratio), floating (cascade
  placement). Inner/outer gaps; integer logical pixels
  everywhere, so layouts are exact and unit-tested for
  non-overlap at 1–9 windows.
- **Snap**: 15 zones (halves, quarters, thirds, two-thirds,
  centre, maximize), drag-to-edge detection (corners beat
  edges, top edge maximizes — the Windows convention), and
  named multi-window snap layouts (Two columns, Three columns,
  Main + side, Quad, Main + stack).
- **Workspaces / virtual desktops**: create (cap 12), rename,
  delete (empty-only, never the last — a delete can never
  strand a window), switch per monitor with swap semantics (a
  workspace is never shown on two monitors at once), move
  window to workspace, sticky windows, per-workspace layout.
- **Alt-Tab**: MRU order maintained on every focus; a session
  freezes the order, starts on the previous window (quick
  toggle), cycles both ways with wrap, commits by focusing
  (switching the target monitor's workspace first if needed)
  or cancels with no change. The overlay renders the MRU row
  with app glyph, title, workspace and minimized state.
- **Focus policies**: click-to-focus, focus-follows-mouse,
  sloppy, and delayed (dwell timer, testable via injected
  clock). Directional focus (Super+H/J/K/L) picks the nearest
  aligned window centre. Always-on-top windows stay above a
  newly focused normal window.
- **State machine**: Normal/Minimized/Maximized/Fullscreen
  with restore rects and previous-state return. Fullscreen
  must be exited before minimize; maximizing toggles;
  focusing a minimized window restores it; minimizing or
  closing the focused window moves focus to the MRU survivor.
- **Multi-monitor**: per-monitor work area and scale, window
  migration with proportional rect remapping, monitor removal
  migrates windows to the primary (never destroys), last
  monitor cannot be removed.
- **Shortcut registry**: chord parse/format (`Super+Shift+1`,
  Win/Meta/Cmd aliases), conflict detection that names the
  existing binding, rebind/unregister, and a default keymap
  (Alt-Tab, Super+1..9 / Super+Shift+1..9, Super+H/J/K/L,
  Super+arrows snap/maximize/minimize, Super+F fullscreen,
  Super+Space float, Super+Q close-asks-first, Super+Tab
  overview, Super+Ctrl+1..4 layouts).
- **Semantic agent API**: list windows/workspaces/monitors,
  focus, switch/move workspace, move to monitor, tile, snap,
  set state, close. **Deny by default** — every permission
  starts false. Close is triple-gated (separate `can_close`
  permission, explicit per-call confirmation, audit entry
  either way). There is no kill/force-close action at all.
  Every control attempt, allowed or denied, is audited with an
  undo note. Library facade only, not a network service.

## What is real on the host, and what is not

Real readout (Linux, `probe` module): session environment
(`DISPLAY`, `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE`,
`XDG_CURRENT_DESKTOP` — XWayland's `DISPLAY` does not mask a
Wayland session), connected DRM outputs with first mode from
`/sys/class/drm`, and a `/proc/*/comm` scan for known
compositor/WM processes. The demo sidebar shows this probe.

Not wired: any compositor **control** channel. The windows on
the canvas are model windows and are labelled MODEL. Control
paths, shortest first:

1. **X11/EWMH** — `_NET_CLIENT_LIST`, `_NET_ACTIVE_WINDOW`,
   `_NET_WM_DESKTOP`, `_NET_NUMBER_OF_DESKTOPS`,
   `_NET_DESKTOP_NAMES`, `_NET_WORKAREA`,
   `_NET_MOVERESIZE_WINDOW`, `_NET_CLOSE_WINDOW` (a polite
   request to the WM, never a kill). Any X client may read
   these; the platform crate already has an X11 client for its
   own window.
2. **Wayland** — no generic window list exists by design.
   `wlr-foreign-toplevel-management-unstable-v1` (wlroots:
   sway, Hyprland, labwc) lists/activates/closes toplevels;
   `ext-workspace-v1` lists/activates workspaces. GNOME/Mutter
   exposes neither to arbitrary clients (needs a shell
   extension); KWin has D-Bus/scripting. A Crabby compositor
   would implement this model natively — that is the long-term
   suite direction.
3. **Windows** — `EnumWindows`, `GetWindowPlacement`,
   `SetWindowPos`; virtual desktops via `IVirtualDesktopManager`
   (documented surface is small); Alt-Tab belongs to the shell.
4. **macOS** — Accessibility API (`AXUIElement`) for other
   apps' windows; Spaces are not publicly enumerable.

Global hotkey registration likewise waits for the control
channel (X11 `XGrabKey`, Wayland compositor bindings, Win32
`RegisterHotKey`); the registry already guarantees an
internally conflict-free keymap.

## GUI demo

`crabby-wm [--theme light|dark|glass] [--view
tiling|overview|alttab|dialog] [--render out.png]`

- Tiling view: monitor bezel canvas with the active workspace
  tiled live (layout buttons reflow), floating always-on-top
  window, minimized strip (click restores), snap/float/state
  controls, focus-policy cycler, workspace list, host probe.
- Overview: every workspace as a card with a live mini tiling
  preview; click switches the primary display.
- Alt-Tab: dimmed desktop + opaque MRU overlay; Tab/Shift+Tab
  cycle, Enter commits, Esc cancels, click commits.
- Close always opens an opaque confirmation dialog (Glass
  included); Esc cancels.

## Tests

Geometry non-overlap/fill for BSP/grid/master-stack, snap
zones/layouts/edge detection, state-machine transitions and
restore, workspace switch-swap/move/delete rules, MRU Alt-Tab
cycle/commit/cancel, all four focus policies, multi-monitor
remap and removal migration, directional focus, close focus
repair, chord parse/format, registry conflicts, session
classification, DRM mode parsing, and agent deny-by-default /
read-only / close-gating with audit.

## Integration notes for the coordinator

- Add `crates/crabby-wm` to root workspace members and drop
  its empty `[workspace]` table + `Cargo.lock`.
- `chrome.rs`/`png.rs` are the usual per-crate suite copies;
  fold into a shared suite-ui crate when that extraction
  happens.
- Natural next step: X11/EWMH readout behind the same model
  (list real windows read-only first), then
  `wlr-foreign-toplevel` for wlroots compositors.

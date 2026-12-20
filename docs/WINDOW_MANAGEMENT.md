# Crabby Window Management / Workspaces / Alt-Tab

Status: workspace crate `crates/crabby-wm`, integrated into
the shell, launcher catalog and distro packaging
(`packaging/suite-apps.tsv`). Pure Rust on the shared
Crabby UI engine; no new external dependencies (direct
libX11 FFI like the platform crate); no emojis;
Light/Dark/Glass with opaque dialogs and content surfaces.

Single source of truth: `crabby_wm::Wm` is the only
window/workspace/MRU model in the suite. Crabby Shell's
`workspaces` module is a thin index-based adapter over it
(workspace chips, launched-this-session ids, Alt-Tab
sessions are `crabby_wm::AltTabSession` values); its former
shell-local MRU/sticky/urgency copy is gone, so shell and WM
semantics cannot drift.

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

Real window listing (Linux/X11, `ewmh` module,
`crabby-wm --list-windows [--display :0]`): read-only EWMH.
Reads `_NET_CLIENT_LIST_STACKING`/`_NET_CLIENT_LIST`,
`_NET_ACTIVE_WINDOW`, `_NET_CURRENT_DESKTOP`,
`_NET_NUMBER_OF_DESKTOPS`, `_NET_DESKTOP_NAMES`,
`_NET_WORKAREA`, `_NET_SUPPORTED`,
`_NET_SUPPORTING_WM_CHECK`, and per window `_NET_WM_NAME`
(fallback `WM_NAME`), `WM_CLASS`, `_NET_WM_DESKTOP`
(0xFFFFFFFF = sticky), `_NET_WM_STATE` (hidden/maximized/
fullscreen/above/demands-attention), `_NET_WM_PID`, ICCCM
`WM_STATE` iconic, and root-relative geometry. A temporary
X error handler makes windows vanishing mid-read survivable
instead of fatal. `ewmh::sync_into` imports the snapshot
into the model keeping X ids as model ids (sticky, urgent,
minimized/maximized/fullscreen, stacking, MRU with the
active window first); the shell adapter exposes the same
path as `WorkspaceManager::sync_ewmh`. On a bare X server
with no EWMH WM (Xvfb) the snapshot honestly reports
`supported: false` and the CLI exits non-zero; it never
invents windows. This is the channel the distro's Openbox
session answers.

Foreground-app producer (`foreground` module,
`crabby-wm --publish-foreground-app FILE [--watch-secs N]
[--display :0]`): on X11 publishes the EWMH active window's
`WM_CLASS` class; on Wayland (`WAYLAND_DISPLAY` set or
`XDG_SESSION_TYPE=wayland`, unless `--display` pins X11)
publishes a toplevel's `app_id` via
`zwlr_foreign_toplevel_manager_v1` (the activated
toplevel), falling back to `ext_foreign_toplevel_list_v1`
where only that is offered (`foreground_wayland` module,
pure-std; compositors offering neither, e.g. GNOME/Mutter
today, publish `none` and exit 1 one-shot). The ext list
carries no activated/minimized state, so there an identity
is established only by a sole mapped toplevel: zero
toplevels or two or more (ambiguous — which one holds
focus is unknowable from the protocol) publish `none`, and
zwlr is always preferred when both are offered. Never the
window title (or the ext handle's stable identifier),
which arbitrary content
can spoof — to the shell's foreground-app seam
(`crabby-foreground-app 1` format; see
`crates/crabby-shell/src/foreground_app.rs`, whose identity
rules this module duplicates because the shell depends on
this crate, not the reverse). Unsupported snapshot, no
active window, an active id outside the client list, a
minimized active window, or an invalid class (empty,
over 96 bytes, control characters, reserved `none`) all
publish the explicit `none`; a snapshot error still
publishes `none` first (fail closed for the family gate)
and exits 1. The write is guarded atomic 0600 — symlinked
parent/target and `..` components refused — and the parent
directory must already exist; nothing is created silently.
`--watch-secs` (5..=120) re-checks on that cadence on X11
(event-driven on Wayland, reconnecting after errors) and
republishes on identity change or at a 60s stamp age,
inside the seam's refresh-at-least-every-120s /
readers-fail-closed-past-600s contract; a snapshot error
publishes `none` and keeps watching, a publish error
exits 1. Auto-start is packaged but opt-in, mirroring
`crabby-session-services.service`:
`packaging/linux/systemd/crabby-foreground-app.service` is a
systemd user unit (`WantedBy=graphical-session.target`,
`Restart=on-failure`, tight sandbox) running
`crabby-wm --publish-foreground-app
%h/.config/crabby/applets/foreground-app.txt --watch-secs 15`
— the exact seam the session-services loop reads by default,
with an `ExecStartPre` creating the applets directory the
producer requires. Packaging/installing enables nothing: an
operator copies the unit to `~/.config/systemd/user/` and runs
`systemctl --user daemon-reload && systemctl --user enable
--now crabby-foreground-app.service`, an explicit choice
because publishing an identity turns the family gate from
unchecked-unknown into a per-app verdict. `DISPLAY` is
inherited from the user manager environment (a drop-in may
append `--display :0`; a `CRABBY_SETTINGS_FILE` tree needs a
drop-in seam path), and `PrivateTmp` is deliberately unset so
the X11 socket in `/tmp/.X11-unix` stays reachable.
Supervision surface (`foreground_producer` module, strict
rc2 args): `crabby-shell foreground-producer [--plan]
[--file PATH] [--watch-secs N] [--display NAME]
[--unit-file PATH]` is the dry-run default — it prints the
exact planned argv, seam parent/target state (symlinked or
non-regular state blocks), whether a given unit file's
`ExecStart` still matches the plan, and the enable step,
while writing/enabling/starting nothing and claiming no
systemd state; `crabby-shell foreground-producer --status
[--file PATH] [--max-age-secs N]` prints one metadata-only
line (freshness verdict, app present/none — never the
identity — writer pid, stamp age) and exits 0 only when
live: a stamp within the judged age (default 240s, capped at
the readers' 600s) whose writer pid exists under `/proc`.
File presence alone, a fresh stamp with a gone writer, a
stale stamp, and a clock-skewed stamp all exit 1. Honest
limits: `WM_CLASS`/`app_id` are app-asserted, so the identity is only
as trustworthy as the session/account boundary; the Wayland
path is proven against fixture streams/socket servers only,
not a live compositor; `live` proves only that a
process with the writer pid exists (pid reuse and pid
namespaces weaken it, as with the session-services status
seam); and no live X/systemd session run is claimed. Unit
tests cover the identity/snapshot/render/refresh matrices,
guarded publish (including symlink refusal with the victim
intact), strict CLI parsing, the plan/unit-match/status
judgements against fixture seams and proc roots, and the
packaged unit's pins (including that the Linux installer
does not install or enable it); no live-X behaviour is
claimed from them.

Update (branch `feat/shell-wm-control-ewmh-layer-notify-portal`, see
`docs/SHELL_WM_CONTROL.md`): gated X11/EWMH control writes and a
Wayland layer-shell codec subset landed there; the text below
predates them. Not wired in the GUI: any compositor **control** channel. The windows on
the canvas are model windows and are labelled MODEL; listing
real windows does not move them. Control paths, shortest
first:

1. **X11/EWMH control** — `_NET_ACTIVE_WINDOW` and
   `_NET_CURRENT_DESKTOP` client messages to focus/switch,
   `_NET_WM_DESKTOP` to move between desktops,
   `_NET_MOVERESIZE_WINDOW` for tile/snap placement,
   `_NET_WM_STATE` add/remove for maximize/fullscreen/above,
   `_NET_CLOSE_WINDOW` (a polite request to the WM, never a
   kill). Each write must stay behind the agent API's
   deny-by-default permissions and the UI's confirm-first
   close; that gating design is why control is a separate
   step from the read-only listing above.
2. **Wayland** — no generic window list exists by design;
   a client cannot enumerate other clients' toplevels
   unless the compositor offers a protocol for it:
   - `wlr-foreign-toplevel-management-unstable-v1`
     (wlroots compositors: sway, Hyprland, labwc, wayfire,
     river) publishes a handle per toplevel with title,
     app_id, state (activated/maximized/fullscreen/
     minimized) and output enter/leave, and accepts
     activate/close/maximize/fullscreen/minimize requests.
     It has no geometry and no workspace assignment.
   - `ext-workspace-v1` (newer wlroots, some others) lists
     workspace groups/workspaces and accepts activate;
     combined with foreign-toplevel it covers the shell's
     chips + Alt-Tab, still without tiling geometry.
   - `ext-foreign-toplevel-list-v1` is the standardized
     read-only successor for listing (title/app_id/
     identifier only, no state and no requests). The
     foreground-app producer above already binds it as a
     fallback where zwlr is absent, under the
     sole-mapped-toplevel rule; it cannot drive control or
     an Alt-Tab list with focus state.
   - GNOME/Mutter exposes none of these to arbitrary
     clients (needs a shell extension running inside
     gnome-shell, D-Bus to the extension); KWin offers
     D-Bus (`org.kde.KWin`) plus its JavaScript scripting
     API. Both are per-compositor adapters behind the same
     snapshot type, not a generic channel.
   - Implementation shape when wired: a pure-Rust Wayland
     wire client (the platform crate already speaks the
     protocol for its own windows) binding the globals,
     translating handles into the same snapshot/`sync_into`
     path EWMH uses, requests gated exactly like X11
     control. A Crabby compositor would implement this
     model natively — that is the long-term suite direction,
     and the model is deliberately compositor-shaped so it
     can become that compositor's core unchanged.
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
tiling|overview|alttab|snap|dialog] [--render out.png]
[--list-windows [--display :0]]`

- Tiling view: monitor bezel canvas with the active workspace
  tiled live (layout buttons reflow), floating always-on-top
  window, minimized strip (click restores), snap/float/state
  controls, focus-policy cycler, workspace list, host probe.
- Overview: every workspace as a card with a live mini tiling
  preview; click switches the primary display.
- Alt-Tab: dimmed desktop + opaque MRU overlay; Tab/Shift+Tab
  cycle, Enter commits, Esc cancels, click commits.
- Snap: applies the Main + stack snap layout to the active
  workspace so zones are visible states, not just buttons.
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

## Integration state

- Root workspace member; shell depends on it (adapter, see
  top); launcher catalog entry `suite:window-management`
  (argv `crabby-wm`, honest model/EWMH note); distro
  `suite-apps.tsv` row ships the binary + desktop file.
- `chrome.rs`/`png.rs` are the usual per-crate suite copies;
  fold into a shared suite-ui crate when that extraction
  happens.
- Next steps, in order: gated X11/EWMH control requests
  behind the agent permissions; `wlr-foreign-toplevel` +
  `ext-workspace` listing for wlroots compositors; global
  hotkey registration per channel (X11 `XGrabKey`, Wayland
  compositor bindings, Win32 `RegisterHotKey`).

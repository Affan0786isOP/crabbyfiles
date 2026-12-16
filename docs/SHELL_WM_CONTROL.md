# Shell WM control: EWMH writes, Wayland layer-shell, notification actions, screenshot portal

Status: isolated branch `feat/shell-wm-control-ewmh-layer-notify-portal`;
layer-shell live bind added on `feat/shell-login-lock-greetd-layer-live`;
buffer presentation + input routing added on
`morning3/wayland-presentation`; shell-binary taskbar driving
(opt-in) added on `morning5/wayland-presentation`.
Pure Rust, no new dependencies. Everything below is labelled
**wired**, **subset**, or **research**; nothing here claims a
live compositor surface that does not exist.

| Piece | State | Where |
|---|---|---|
| X11/EWMH control writes, gated | **wired** (library + CLI; GUI not driving it yet) | `crates/crabby-wm/src/ewmh_control.rs` |
| Wayland layer-shell | **subset, live-bound** (codec/lifecycle + global bind capped v5, create/configure/ack/destroy a real layer surface, `wl_shm` buffer presentation with per-surface fractional scaling, pointer/keyboard input routing to a separate layer queue, input regions, in-place reconfigure, per-output creation; shell taskbar driving opt-in/default-off with toplevel fallback; layer IME/popups not wired) + research below | `crates/platform/src/layer_shell.rs`, `crates/platform/src/wayland_client.rs`, `crates/crabby-shell/src/layer_taskbar.rs` |
| Notifications D-Bus server + actions | **wired** headless (`--serve-dbus`); GUI/server centers not merged | `crates/crabby-notifications/src/dbus_server.rs` |
| Screenshot portal | **wired earlier**, hardened here (response parser + image gate) | `crates/crabby-shell/src/capture.rs` |

## 1. X11/EWMH writes, gated

`ewmh` listing stays read-only. `ewmh_control` is the write side:
client messages to the root window (`SubstructureRedirect |
SubstructureNotify`, format 32, source indication 2 = pager)
asking the host WM to act. Crabby never moves windows itself.

Requests: `_NET_ACTIVE_WINDOW` (activate), `WM_CHANGE_STATE`
IconicState (minimize), `_NET_MOVERESIZE_WINDOW` (gravity +
x/y/w/h-present flags + source), `_NET_WM_STATE`
add/remove/toggle (maximized expands to vert+horz atoms in one
message; fullscreen/above/below/sticky/demands-attention),
`_NET_WM_DESKTOP` (incl. `0xFFFFFFFF` sticky), `_NET_CURRENT_DESKTOP`
(switch), `_NET_CLOSE_WINDOW` (polite request, never a kill —
there is no kill verb in the CLI parser or the API).

Three gates, all required before a byte is sent:

1. `ControlGate` — deny by default, one flag per capability
   (`focus`, `move`, `state`, `workspace`, `close`). The CLI
   reads `CRABBY_WM_EWMH_CONTROL=focus,move,...`; `all`
   deliberately excludes `close`; unknown tokens are errors.
2. Close needs per-call confirmation (CLI `--yes`, future UI
   dialog), mirroring the agent API's triple-gated close.
3. `execute()` re-reads a fresh EWMH snapshot and plans against
   it: bare X server (no EWMH WM), stale window id, or
   out-of-range desktop are refused, not messaged. Geometry is
   sanity-checked (1..=16384, origin within ±32768).

`plan()` is pure (request + gate + optional snapshot →
`PlannedMessage` with audit description), so encodings and every
denial path are unit-tested without an X server.

CLI (dry-run by default, plans against the live snapshot when
reachable):

```sh
crabby-wm --list-windows
CRABBY_WM_EWMH_CONTROL=focus,state crabby-wm --control activate:0x200
CRABBY_WM_EWMH_CONTROL=focus,state crabby-wm --control state:0x200:toggle:fullscreen --yes
CRABBY_WM_EWMH_CONTROL=close crabby-wm --control close:0x200 --yes
```

The WM may adjust or ignore any request (focus-stealing
prevention, tiling WMs ignoring moveresize); verify by
re-listing, never by assuming. Timestamps are 0 (CurrentTime):
honest "no user-time known", at the cost of some WMs treating
activation as less urgent.

Not done: GUI wiring (taskbar click → activate, Alt-Tab commit →
activate, snap → moveresize) behind the same gate + a settings
toggle; `_NET_RESTACK_WINDOW`; `_NET_WM_MOVERESIZE` interactive
drag; global hotkeys (`XGrabKey`).

## 2. Wayland layer-shell: research + subset

### Why

On Wayland the shell cannot be an `xdg_toplevel`: the compositor
may tile/stack/focus it like an app, it cannot reserve screen
edge space, and it cannot reliably stay above fullscreen apps.
`zwlr_layer_shell_v1` (wlr-layer-shell-unstable-v1, interface
version 5) is the de-facto shell protocol: a `wl_surface` gets a
layer role — background 0, bottom 1, top 2, overlay 3 (ordinary
windows between bottom/top) — anchored to output edges
(top 1, bottom 2, left 4, right 8), with an exclusive zone
(positive = reserve px from the anchored edge, panels; 0 = move
me to avoid others' zones, notifications; −1 = extend to the
edges, wallpaper/lock), margins, and keyboard interactivity
(none 0, exclusive 1, on_demand 2 since v4). State is
double-buffered and applies on `wl_surface.commit`; no buffer
before the first `configure` event; `ack_configure(serial)`
before the answering commit. `set_layer` since v2, shell
`destroy` since v3, `set_exclusive_edge` since v5.

There is no permission prompt in the protocol: any connected
client can ask for overlay + exclusive keyboard. Compositors
decide whether to expose the global at all.

### Compositor reality (treat missing global as fallback, never fatal)

- wlroots compositors (sway, Hyprland, labwc, wayfire, river):
  layer-shell is the native shell mechanism; also offer
  `wlr-foreign-toplevel-management` + `ext-workspace` for the
  window list (see `docs/WINDOW_MANAGEMENT.md`).
- KWin (KDE Plasma): implements layer-shell (Plasma panels use
  it); window control additionally via D-Bus/scripting.
- GNOME/Mutter: does **not** expose layer-shell to arbitrary
  clients; shell components need a gnome-shell extension. On
  GNOME, Crabby shell surfaces must fall back to `xdg_toplevel`
  (or XWayland + EWMH) and say so in the UI.
- A future Crabby compositor implements this model natively;
  the model crate is already compositor-shaped.

### Subset implemented (`platform::layer_shell`)

- `Layer`, `Anchor` bitfield, `KeyboardInteractivity`, `Margin`,
  `LayerSurfaceConfig` with presets: `taskbar(h)` (top layer,
  bottom+left+right, zone = height), `notifications(w,h)`
  (overlay, top-right, zone 0, no keyboard), `launcher(w,h)`
  (overlay, centred, exclusive keyboard), `wallpaper()`
  (background, all-edge stretch, zone −1).
- `validate(version)` rejects what compositors protocol-error
  on (disconnecting the client) or silently ignore: size 0
  without opposite anchors, positive exclusive zone without a
  meaningful anchor (one edge, or edge + both perpendicular),
  `on_demand` below v4, bad namespace, implausible sizes.
- Encoders: `get_layer_surface`, the ordered configure requests
  (`set_size`, `set_anchor`, `set_exclusive_zone`, optional
  `set_margin`, `set_keyboard_interactivity`), `ack_configure`,
  `destroy`, version-gated `set_layer`. Event decoder for
  `configure`/`closed` (truncation-safe).
- `LayerLifecycle`: AwaitingConfigure → Configured → Closed,
  enforcing no-buffer-before-configure and ack-before-commit,
  acking only the last serial.

### Live bind (landed on `feat/shell-login-lock-greetd-layer-live`)

`platform::wayland_client` binds `zwlr_layer_shell_v1` during
the registry handshake when advertised (capped at v5; absence
recorded, `layer_shell_version()`/`layer_shell_status()` expose
it for honest fallback labelling, e.g. GNOME).
`WaylandWindow::create_layer_surface(config)` allocates a second
`wl_surface`, sends `get_layer_surface` + the ordered configure
requests + the initial commit, and dispatch drives
configure/ack/closed through `LayerLifecycle` (ack sent on
configure, before any answering commit).
`destroy_layer_surface` tears both objects down; Drop destroys
remaining layer surfaces and the shell object (v3+). Verified
against the in-tree mock compositor (advertises v99, bound v5;
taskbar surface configured 1920×48, ack serial observed,
destroy observed; absence case errors instead of faking).

### Buffer presentation + input routing (landed on `morning3/wayland-presentation`)

`WaylandWindow::present_layer_surface(id, frame, w, h)`
presents device-pixel frames to a layer surface: its own
`wl_shm` pool (never shared with the toplevel), attach +
full damage (`damage_buffer` on compositor v4+) + commit.
Scale is per-surface: a `wp_fractional_scale_v1` +
`wp_viewport` pair is created for the layer `wl_surface`
when advertised (viewport destination = configured logical
size, buffer at device pixels — e.g. a 1920x48 taskbar at
125% takes a 2400x60 frame even when the toplevel is at
150%); without a viewporter only integer buffer scales are
accepted. `layer_shell::plan_presentation` (pure, unit
tested) enforces the expected device size and names it on
mismatch instead of silently stretching. Frames offered
before configure or while all pool buffers are busy are
deferred and presented on configure-ack / buffer release.
`set_layer_input_region` supports click-through / card-only
hit areas. Pointer and keyboard enter targets are tracked
and motion/button/axis/key/text/focus route by entered
surface into a separate layer queue
(`poll_layer_event`/`next_layer_event`), so panel input
cannot land in the explorer toplevel; input for unknown
surfaces is dropped. Text-input enter for a layer surface
does not activate toplevel IME (layer IME not wired).

Verified against the in-tree mock compositor: deferred
pre-configure frame auto-presented at 125% with viewport
destination 1920x48, damage 2400x60 and pool pixels
observed; busy-pool deferral presented on release;
wrong-size frame rejected naming 2400x60; layer
pointer/keyboard events on the layer queue with none leaked
to the toplevel queue; input region rects and
viewport/fractional destroy observed.

### Shell-binary taskbar driving (landed on `morning5/wayland-presentation`)

Layer operations are exposed on the generic
`platform::Window` trait (default: unsupported/`None`, so
X11/Windows/macOS and layer-less compositors fall back
honestly) and implemented by the Wayland backend, including
in-place `reconfigure_layer_surface` (size/anchor/zone/
margin/keyboard + version-gated `set_layer`; namespace
change refused) and `create_layer_surface_on_output`
(unknown output id errors instead of silently landing on
another monitor). `crabby-shell` drives its taskbar as the
`crabby-taskbar` layer surface only when explicitly opted
in (`CRABBY_SHELL_LAYER_TASKBAR=1` or `--layer-taskbar`,
plus `CRABBY_BACKEND=wayland`; default off): it presents
the rendered taskbar strip at the surface's own scale,
routes layer pointer input into the shell's click/hover
handling with coordinates translated into shell space,
reconfigures when the bar height changes, and drops back
to toplevel-only (logged + status line) if the compositor
closes the surface or a present/reconfigure fails.
Desktop/panels still live in the ordinary shell window, so
the strip is mirrored there until panels get their own
surfaces; keyboard interactivity stays `none`.

### Next slice (not done)

Notification banners/launcher/greeter as layer surfaces,
panels off the toplevel, surfacing `layer_shell_status()`
in shell settings, shell-side output choice, layer-surface
text-input/IME, and `get_popup`.
No real compositor was available in the dev VM (no
sway/weston), so all of the above is mock-verified, not
live-compositor-verified — that check is still owed.

## 3. Notifications D-Bus actions

`dbus_server::NotificationServer` serves
`org.freedesktop.Notifications` over Crabby's own D-Bus codec:

- `Notify(susssasa{sv}i) -> u`: flat action key/label pairs,
  `replaces_id` in-place update, urgency/category/`desktop-entry`
  (stable app id)/transient/resident hints, expire_timeout
  (−1 default, 0 never, ms→s ceiling). Suppressed by per-app
  permission returns id 0.
- `CloseNotification(u)`: closes with reason 3
  (`CloseReason::ClosedByCall`, persisted distinctly from user
  dismissal), emits `NotificationClosed(id, 3)`.
- `GetCapabilities` → `body`, `actions`, `persistence` (no
  `body-markup`/`icon-static`/sound over-advertising; markup is
  stripped, icons accepted and ignored).
- `GetServerInformation`, `Introspectable.Introspect` (full XML
  incl. signals), `Properties.GetAll` (empty), D-Bus errors for
  unknown method/object/args instead of panics or drops.
- Signals, in order: `ActionInvoked(id, action_key)` then
  `NotificationClosed(id, reason)` — 1 expired, 2 dismissed,
  3 closed-by-call/action. Resident notifications emit
  `ActionInvoked` only for non-default actions and stay live.

Name ownership is opt-in and polite: `connect_and_own()` uses
`DO_NOT_QUEUE` and never `REPLACE_EXISTING`, so a running
GNOME/KDE/mako daemon keeps the name and we exit naming the
conflict instead of stealing the user's notifications.

```sh
crabby-notifications --serve-dbus   # headless; stdin: action <id> <key> | dismiss <id>
gdbus call --session --dest org.freedesktop.Notifications \
  --object-path /org/freedesktop/Notifications \
  --method org.freedesktop.Notifications.Notify \
  Crabby 0 "" "Hi" "Body" "['default','Open']" "{}" -1
```

Not done: merging GUI center + server center (banners drawn
from server state, action buttons in the GUI emitting
`ActionInvoked`), image-data/icon decoding, `action-icons`,
per-sender rate limiting.

## 4. Screenshot portal

Already wired (`capture.rs`): Wayland → xdg-desktop-portal
`org.freedesktop.portal.Screenshot` (subscribe to Request
`Response` before calling, interactive picker for window mode),
X11 → `XGetImage`, `CRABBY_SCREENSHOT_BACKEND=portal|x11|auto`.

Hardened here: the `Response` body parser is a pure function
(cancelled/failed/no-uri shapes unit-tested), and the returned
file is gated before copying — regular file, image extension
(png/jpg/jpeg/webp), 1..=64 MiB — so a buggy/hostile portal
cannot turn a screenshot into copying an arbitrary file into
Pictures under a `.png` name. The portal's own extension is
kept, never relabelled.

Known limits: portal consent/picker is the compositor's UI (by
design); no `PickColor`/screencast; window mode on X11 needs an
EWMH WM for `_NET_ACTIVE_WINDOW`.

## Verification

Unit: layer-shell wire bytes + validation + lifecycle; EWMH
gate/encodings/snapshot refusal/CLI parsing; D-Bus dispatch,
replace/close/expire/dismiss/resident signals, introspection;
portal response shapes + image gate. Live: private `dbus-daemon`
session (Notify → ActionInvoked → NotificationClosed via
`gdbus`), Xvfb bare-X refusal + a fake EWMH WM receiving the
client message, and the ignored fake-portal bus test. GUI
screenshots rendered headlessly for the WM and the notifications
Platform tab. No live Wayland compositor check (none in VM).

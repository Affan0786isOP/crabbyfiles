# Crabby Shell services

Shell-surface depth for Crabby Shell: real desktop services
behind the taskbar/Start surface, pure Rust on the own engine
(no new crates; D-Bus and X11 are OS protocols per ADR 0002).

## Notifications: org.freedesktop.Notifications server

`crates/crabby-shell/src/services.rs` implements the Desktop
Notifications Specification 1.2 on the session bus using the
platform D-Bus codec/client:

- `GetCapabilities` -> `actions, body, body-markup, persistence`
- `Notify` with replaces_id (atomic replace, same id), actions,
  hints (urgency, category, desktop-entry, image-path, resident,
  transient), expire_timeout (-1 = server default: low 4 s,
  normal 8 s, critical never; 0 = never)
- `CloseNotification`, `GetServerInformation`
  ("Crabby Shell" / "CrabbyFiles" / version / "1.2")
- Signals `NotificationClosed` (1 expired, 2 dismissed,
  3 CloseNotification) and `ActionInvoked`
- Introspectable XML; unknown method/interface/object and bad
  args get the standard D-Bus errors
- Body markup is stripped to text (entities decoded)

Ownership: the name is requested with DO_NOT_QUEUE, so an
existing daemon (GNOME/KDE/dunst) is never stolen from; the
shell status line says which mode it is in.
`CRABBY_NOTIFICATIONS_REPLACE=1` opts into REPLACE_EXISTING for
Crabby-as-the-desktop sessions; `CRABBY_NOTIFICATIONS_SERVER=0`
disables the server. `crabby-shell --serve-notifications` runs
the same service headless (exit 2 if another server owns the
name).

UI: toast top-right with action buttons (default action on body
click), Alerts badge, Notifications panel with action chips.
Do Not Disturb (Quick Settings) suppresses toasts/badges for
non-critical alerts; they still land in the center, marked read.

Not implemented: `image-data` hint rendering (icon names/paths
are stored), sound hints, ActivationToken.

## Screenshot

`crates/crabby-shell/src/capture.rs`, full-screen and
active-window:

- Wayland: xdg-desktop-portal `org.freedesktop.portal.Screenshot`
  (subscribe to the Request Response signal before calling,
  handle_token, interactive picker for window mode, copy the
  returned file URI into the screenshot dir).
- X11: direct libX11 `XGetImage` on the root window or
  `_NET_ACTIVE_WINDOW`, channel-mask pixel conversion, own PNG
  encoder.
- `CRABBY_SCREENSHOT_BACKEND=portal|x11|auto` (auto: Wayland
  portal first, then X11). `crabby-shell --screenshot [full|window]`
  is the CLI. In the shell, capture runs on a thread; if the
  real capture fails, the shell saves its own framebuffer and
  labels it "shell only" in the status/notification.

## Persistence

Clipboard history and the notification center persist under
`$XDG_DATA_HOME/crabby-shell/` (override `CRABBY_SHELL_DATA_DIR`,
`CRABBY_CLIPBOARD_FILE`, `CRABBY_NOTIFICATIONS_FILE`): atomic
replace, 0600 on Unix. Sensitive-looking clipboard entries
(token prefixes, key blocks, long mixed-class tokens) are never
written; transient notifications are never written.

## Alt-Tab and workspaces

`crates/crabby-shell/src/workspaces.rs`: MRU window model,
Alt+Tab / Alt+Shift+Tab cycling (Enter/click commits, Esc
cancels; modifier-release commit needs platform key-release
events), Ctrl+Alt+Left/Right and Ctrl+Alt+1..9 workspace
switching, taskbar workspace chips with urgency dots, sticky
windows, move-window semantics, EWMH `_NET_CLIENT_LIST` /
`_NET_WM_DESKTOP` mapping helpers. The window list is
launched-this-session until a WM feeds EWMH lists in; the shell
is not the window manager.

## Quick Settings

`crates/crabby-shell/src/quick.rs` + clock-click / Utilities
entry: Wi-Fi, Bluetooth, airplane mode, night light, Do Not
Disturb, mute tiles plus volume/brightness steppers. Backends:
`nmcli radio` (rfkill fallback), `wpctl` then `pactl`,
`/sys/class/backlight`. When a backend is missing the
preference is stored and the status line says so. Preferences
persist in settings.toml (`notifications.do_not_disturb`,
`network.bluetooth` added).

## Themes

The shell panel/taskbar/toast/Alt-Tab now actually follow the
Light/Dark/Glass theme (previously hardcoded dark glass);
`CRABBY_SHELL_THEME=light|dark|glass` overrides for QA renders
(`CRABBY_SHELL_VIEW=quick|alttab|notifications|...`).

## Tests

- Unit: protocol handler (notify/replace/expire/close/action/
  DND/errors), markup stripping, pixel conversion/crop, URI and
  portal handle paths, workspaces/Alt-Tab, quick tiles, and
  persistence round-trips with secret withholding.
- Ignored integration (spawn a private dbus-daemon):
  `cargo test -p crabby-shell --lib -- --ignored --test-threads=1`
  covers Notify -> ActionInvoked/NotificationClosed over a real
  bus and a fake xdg-desktop-portal Screenshot round-trip.
- Manual: gdbus against `--serve-notifications`; X11 full-screen
  capture under Xvfb; GUI shell receiving a gdbus notification
  (toast + persistence) captured via its own screenshot path.

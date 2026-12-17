# Crabby Notifications

Standalone notification center on the Crabby UI engine (own
platform/render/text/theme crates, no frameworks, no new
external dependencies; the library is pure `std`). Crate:
`crates/crabby-notifications`, binary `crabby-notifications`.
It is a member of the root workspace.

This is the full center that supersedes the notification
basics inside Crabby Shell (tray badge + simple list): the
shell should eventually read unread counts and open this
center instead of owning its own list.

## What works

- **Inbox grouped by app**, newest group first, with unread
  dots, urgency stripe + chip (Low / Normal / Critical),
  relative times, thread (`group_key`) labels, per-group
  clear, and a details dialog (opaque in every theme,
  including Glass).
- **Actions** per notification (up to 5, deduplicated),
  snooze (15m from the card, 15m/1h from details), dismiss,
  mark read / mark all read, clear all behind a confirmation
  dialog that can spare critical items.
- **Focus modes**: Off, Do Not Disturb (only critical
  banners), Focus (critical + per-app allow-list). Quiet
  hours (default 22:00-07:00, off by default, wraps midnight)
  raise Off to Do Not Disturb on schedule; a manual mode
  always wins.
- **Delivery decision at post time**: banner, silent inbox,
  or suppressed. Blocked apps are suppressed but still
  recorded in history, so suppression is auditable, never
  silent data loss.
- **History** of closed items with reason: dismissed,
  expired, cleared, action invoked, suppressed, replaced.
  Per-app "keep history" can opt an app out.
- **Per-app permissions**: allowed, banners, banners in
  Focus, keep history. Unknown apps get a default-allow row
  on first post (OS convention) and show up in the Apps tab.
- **Expiry**: critical never auto-expires; others expire at
  their deadline or a 7-day default TTL. `replaces_id`
  updates a live item in place (freedesktop semantics).
- **Persistence** with `--store PATH`: inbox, history,
  permissions and focus settings in one escaped text file,
  atomic write-temp-then-rename, malformed lines skipped.
- **Themes** Light / Dark / Glass, same tokens as the
  explorer and suite apps. Glass is chrome-only; dialogs and
  the banner toast are opaque. No emojis; icons are
  vector-drawn (crab mark, bell, avatar initials, switches).
- **`--demo`** seeds clearly labelled sample data for visual
  QA; never the default, never mixed with a real store.
  `--render out.png` renders one frame headlessly;
  `--tab`, `--focus` and `--dialog` select the QA state.

## Semantic agent API

`crabby_notifications::AgentApi` is the non-pixel interface an
agent drives: `list`, `search`, `history`, `summary`,
`dismiss`, `snooze`, `invoke_action`, `clear_all`,
`set_focus`, `set_app_permission`, and an `actions()` catalog
with per-action allowed/reason.

Permissions are **deny-by-default** — every capability,
including read, starts off, because notification bodies can
contain message previews and sign-in alerts. Destructive
calls (`clear_all`, `invoke_action`, `set_app_permission`)
require explicit confirmation by default. Every attempt,
allowed or refused, is appended to the audit log with an
undo note. The API is a library facade, not a network
service.

Note the deliberate asymmetry: app posting is default-allow
(OS convention, tightened per app in the Apps tab), agent
access is deny-by-default.

## Platform bridges

Update (branch `feat/shell-wm-control-ewmh-layer-notify-portal`,
see `docs/SHELL_WM_CONTROL.md`): the Linux D-Bus server is wired
(`src/dbus_server.rs`, `--serve-dbus`, polite opt-in name
ownership, `ActionInvoked`/`NotificationClosed`); Windows/macOS
remain stubs. The GUI and server centers are not merged yet.
The text below predates the transport landing.

### Linux: freedesktop D-Bus server (wired, opt-in)

Target: own `org.freedesktop.Notifications` at
`/org/freedesktop/Notifications` on the session bus,
implementing `Notify`, `GetCapabilities`,
`GetServerInformation`, `CloseNotification`, and emitting
`NotificationClosed` / `ActionInvoked` signals (spec 1.2).

Already real in `src/platform_bridge.rs`:

- `DBusNotifyParams` -> `NewNotification` conversion: flat
  action pairs, urgency hint byte (0/1/2), category hint,
  `replaces_id`, `expire_timeout` semantics (-1 default,
  0 never, ms otherwise), body-markup stripping.
- Close-reason to freedesktop code mapping (1 expired,
  2 dismissed, 3 closed by call, 4 undefined).
- Conservative capability list (`body`, `actions`,
  `persistence`) and server identity constants.
- `DBUS_SESSION_BUS_ADDRESS` parsing (path and abstract).

Wire transport: Crabby's own pure-Rust D-Bus codec
(`platform::dbus`/`dbus_client`, no external crate) now carries
auth, marshalling, name ownership and signal emission;
`dbus_server` dispatches Notify into `Center::post` and emits
signals on close/action/expire. Remaining: icons/image-data,
merging the GUI center with the server center.

### Windows: WinRT toast (stub)

Toast XML payload generation (`windows_toast_xml`, with
escaping and action arguments) is real and tested. Not
wired: submission needs an AppUserModel ID registered via a
Start-menu shortcut, `ToastNotificationManager` COM calls,
and a COM activator for button callbacks. Mirroring Action
Center state back into history is also future work.
`windows_submit_toast` returns an error.

### macOS: UNUserNotificationCenter (stub)

Payload construction (`mac_payload`: identifier, category,
interruption level from urgency) is real. Not wired:
scheduling needs a signed `.app` bundle with a bundle
identifier, user authorization, category registration and a
delegate for action responses. `mac_schedule` returns an
error.

## Other honest limits

- Banners are drawn by this window, not the OS; there is no
  always-on-top overlay or shell integration yet.
- Action buttons record the invocation in history; app
  callbacks are not wired (they arrive with the bridges).
- No sound engine, so no per-app sound settings yet.
- Quiet-hours clock uses UTC minutes until the suite shares
  a local-offset helper (crabby-clock has one to extract).
- The shell's built-in notification list still exists; this
  crate does not yet replace it (integration step below).

## Integration steps for the coordinator

1. Add `crates/crabby-notifications` to root workspace
   members; drop the crate's `[workspace]` table and
   `Cargo.lock`.
2. Point Crabby Shell's tray badge at this center's unread
   count and open this app (or an embedded panel) from the
   tray, retiring the shell-local list.
3. Decide the D-Bus transport route (audited crate vs
   in-tree protocol) — the model and conversion layer are
   ready either way.
4. Extract the shared local-offset helper from crabby-clock
   for quiet hours, and the shared suite `chrome` module
   (this crate carries its own copy, like the other suite
   apps).

## Notifications bundle (2026-12-17)

- Posting API for suite apps: `Poster` (in-process),
  `post_to_store` (cross-process shared store), CLI `--post`;
  60s same app+group+title coalescing; delivery obeys per-app
  prefs and focus/DND. Other lanes: call `post_to_store(
  &default_store_path(), NewNotification::new(...), now)` or
  shell out to `--post`; do not keep a private toast list.
- GUI, `--serve-dbus` and `--post` share one store file; GUI
  reloads on mtime change, server saves after each call.
  Last-writer-wins, no lock file yet.
- Agent bus gains `notifications.post` (can_post, deny-by-
  default, confirmation required, 10/minute rate cap,
  attribution forced to Crabby Agent, never critical) and
  `notifications.health` (read-gated counts); `--summary`
  prints counts only. Store load is 4 MiB-capped, saves are
  atomic 0600 unique-temp; corrupt stores are never clobbered.
- Chrome i18n En/Fr/De/Es (`--locale`), content untranslated;
  semantic a11y tree (`--dump-a11y`, `inbox_tree`).
- Still owed: store locking, app action callbacks, sound,
  Windows/macOS transport, real AT bridge, shell tray reading
  unread from this center instead of its own list.

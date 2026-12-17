# Crabby Notifications

Standalone notification center for the Crabby suite: grouped
inbox, urgency, actions, snooze, expiry, history, per-app
permissions and focus / do-not-disturb modes — on the shared
Crabby UI engine (own platform/render/text/theme crates, pure
Rust, no frameworks, no webview, no new dependencies, no
emojis).

It is a member of the root workspace and wired into the agent
bus (`notifications.*`, including `post` and `health`).

## Run

```sh
cargo run --manifest-path crates/crabby-notifications/Cargo.toml
cargo run --manifest-path crates/crabby-notifications/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-notifications/Cargo.toml -- --store ~/notifications.crabby
cargo run --manifest-path crates/crabby-notifications/Cargo.toml -- --theme glass --dialog details --render out.png
CRABBY_NOTIFICATIONS_RENDER_STATE=history cargo run --manifest-path crates/crabby-notifications/Cargo.toml -- --theme dark --render out.png
```

Render states (`history`, `apps`, `dnd`) drive the frozen
demo through the real tab/toggle/focus paths for the
screenshot gallery; unknown names leave the demo untouched.

Inbox, history, permissions and focus settings persist to the
shared store (atomic write-temp-then-rename): `--store PATH`,
`$CRABBY_NOTIFICATIONS_STORE`, or the default
`~/.local/share/crabby/notifications.crabby`. The GUI,
`--serve-dbus` and `--post` all use that one file (GUI reloads
on change; last writer wins, no lock yet). `--demo` seeds
clearly labelled sample notifications and never touches a store.

## Posting from apps

Suite apps post through `crabby_notifications::Poster`
(in-process) or `post_to_store` (cross-process), or the CLI:

```sh
crabby-notifications --post --app-id crabby-backup \
  --app-name "Crabby Backup" --title "Snapshot verified" \
  --body "Integrity check passed" --urgency low --group job-1
crabby-notifications --summary   # counts only, no bodies
crabby-notifications --dump-a11y # semantic accessibility tree
```

Same app+group+title reposts within 60s coalesce in place.
Delivery still obeys per-app prefs and focus/DND. Chrome
localizes with `--locale en|fr|de|es` (content untranslated).

## Window

Light, Dark and Glass themes (glass chrome only; dialogs and
the banner toast are opaque in every theme). Tabs:

- **Inbox** — notifications grouped by app, urgency stripe
  and chip, action buttons, snooze 15m, dismiss, details
  dialog; left column has the focus mode switch
  (Off / Do not disturb / Focus), quiet-hours toggle,
  summary counts, send-test, mark-all-read and clear-all
  (with a confirmation dialog that can keep critical items).
- **History** — closed items with close reason (dismissed,
  expired, cleared, action, suppressed), clearable behind a
  confirmation.
- **Apps** — per-app toggles: allowed, banners, banners in
  Focus, keep history.
- **Platform** — honest bridge status (see below).

Keyboard: Tab cycles tabs, Up/Down move selection, Enter
opens details, Delete dismisses, Esc closes dialog/toast.
Mouse wheel scrolls lists.

## Model rules

- Delivery is decided at post time from per-app permission,
  urgency, focus mode and quiet hours: banner, silent inbox,
  or suppressed (blocked apps; still recorded in history).
- Do Not Disturb banners only critical; Focus also banners
  allow-listed apps. Quiet hours (default 22:00-07:00, off)
  act as Do Not Disturb on schedule.
- Critical notifications never auto-expire. Others expire at
  their deadline or a 7-day default TTL; `expires_in_secs = 0`
  means never.
- `replaces_id` updates a live notification in place
  (freedesktop semantics). Actions are capped at 5, title at
  120 chars, body at 1000.
- Snoozed items leave the unread count and wake unread.
- Unknown apps are allowed on first post (OS convention) and
  appear in Apps to be tightened. This is separate from the
  agent API, which is deny-by-default.

## Semantic agent API

`crabby_notifications::AgentApi` is the non-pixel interface an
agent drives: `list`, `search`, `history`, `summary`,
`dismiss`, `snooze`, `invoke_action`, `clear_all`,
`set_focus`, `set_app_permission`, plus an `actions()`
catalog. Every capability starts **off** (deny-by-default,
including read, since bodies can hold message previews).
Destructive calls (clear all, invoke action, permission
changes) require explicit confirmation by default. Every
attempt, allowed or refused, lands in the audit log. It is a
library facade, not a network endpoint.

## Honest limits

- Linux D-Bus (`org.freedesktop.Notifications`) is wired
  opt-in (`--serve-dbus`, polite name ownership,
  ActionInvoked/NotificationClosed) and shares the store with
  the GUI. Windows toast (WinRT) and macOS
  (`UNUserNotificationCenter`) remain designed stubs:
  payload conversion is real and tested, transport is not,
  and stub entry points return errors. The Platform tab
  shows this in-product.
- Banners are drawn by this window, not the OS. Action
  buttons record the invocation; app callbacks are not wired.
- No sound engine yet, so there are no per-app sound settings.
- Quiet-hours/schedule clock uses UTC (offset 0) until the
  suite shares a local-offset helper; the model already
  accepts a caller-supplied offset (`set_clock_from_unix`),
  and DST rules are the caller's job.

See `docs/NOTIFICATIONS.md` for the full design.

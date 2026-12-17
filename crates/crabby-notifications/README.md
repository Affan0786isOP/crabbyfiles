# Crabby Notifications

Standalone notification center for the Crabby suite: grouped
inbox, urgency, actions, snooze, expiry, history, per-app
permissions and focus / do-not-disturb modes — on the shared
Crabby UI engine (own platform/render/text/theme crates, pure
Rust, no frameworks, no webview, no new dependencies, no
emojis).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching
the root workspace. Suite integration only needs to add
`crates/crabby-notifications` to the root members list (and
drop that table and this crate's `Cargo.lock`).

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

Inbox, history, permissions and focus settings persist only
with `--store PATH` (atomic write-temp-then-rename). `--demo`
seeds clearly labelled sample notifications and never touches
a store.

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

- **No OS notification system is wired.** Linux D-Bus
  (`org.freedesktop.Notifications`), Windows toast (WinRT)
  and macOS (`UNUserNotificationCenter`) bridges are
  designed stubs: parameter/payload conversion is real and
  unit-tested (`src/platform_bridge.rs`), transport is not,
  and the stub entry points return errors rather than
  pretending. The Platform tab shows this in-product.
- Banners are drawn by this window, not the OS. Action
  buttons record the invocation; app callbacks are not wired.
- No sound engine yet, so there are no per-app sound settings.
- Quiet-hours/schedule clock uses UTC (offset 0) until the
  suite shares a local-offset helper; the model already
  accepts a caller-supplied offset (`set_clock_from_unix`),
  and DST rules are the caller's job.

See `docs/NOTIFICATIONS.md` for the full design.

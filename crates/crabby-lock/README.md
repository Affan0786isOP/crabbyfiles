# Crabby Lock

Lock-screen **preview** for the Crabby suite: clock/date, user
switching, masked PIN/password entry with lockout/backoff,
notification preview with privacy filtering, media controls,
battery/network status, auto-lock policy and accessibility
settings — on the shared Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no frameworks, no
webview, no new dependencies, no emojis).

> **This does not lock your session.** It is a normal window. It
> does not grab input, cover other outputs, or verify any real
> credential. Typed characters are discarded at the input
> boundary; only the entry length is tracked so masked dots can
> be drawn. Without `--demo`, unlock always fails closed (no
> authentication backend is wired). With `--demo`, a labelled
> demo stub accepts any entry so the flow can be previewed, and
> its "Simulate reject" toggle previews lockout. Real locking
> and authentication belong to the compositor / OS — see
> [`docs/LOCK_SCREEN.md`](../../docs/LOCK_SCREEN.md) for the
> Wayland `ext-session-lock`, X11, Windows and macOS paths and
> the gaps that remain.

Integrated into the suite: workspace member, shared model in
`crates/crabby-auth`, chrome/PNG from `crates/crabby-suite-ui`,
registered in the shell/launcher registries and packaging as an
honest preview. See `docs/LOGIN_LOCK_INTEGRATION.md`.

## Run

```sh
cargo run --manifest-path crates/crabby-lock/Cargo.toml
cargo run --manifest-path crates/crabby-lock/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-lock/Cargo.toml -- --theme glass --state pin --render out.png
```

States for QA: `locked`, `pin`, `password`, `lockout`,
`unlocked` (implies `--demo`). Notifications, media and
battery/network are sample data, labelled in the window; no OS
status source is wired yet.

## Window

Light, Dark and Glass themes (dialogs stay opaque in Glass).
Left: clock/date, avatar and user switching, PIN pad or
password field, announcement line, unlock button with lockout
countdown. Right: notifications with a privacy cycle (hide
message text by default, hide all, or show content — sensitive
items never show a body), media session controls, system
status, auto-lock policy (idle timeout, suspend/lid, grace
period, media/user-switch toggles) and accessibility toggles
(large text, high contrast, reduce motion, announcements).
Tab switches user, Enter submits, Escape clears/relocks.

Local offset discovery follows the Crabby Shell precedent:
`--offset-min`, else `CRABBY_TZ_OFFSET_SECS`, else
`date +%z` on Unix, else UTC — and the window labels which
source was used.

## Honest limits

- **Not a secure lock screen.** No session lock, no input grab,
  no multi-output coverage, no credential verification or
  storage. The default authenticator is an
  unavailable-backend stub; the demo authenticator verifies
  nothing. Both are labelled in the window.
- Lockout counters are in-memory and per user; production
  counters must live in the OS stack (PAM `faillock`, Windows
  account lockout) so they survive restart and user switching.
- Notifications/media/battery/network are sample model data,
  not live OS feeds (MPRIS/UPower/NetworkManager, SMTC, Now
  Playing are integration work).
- The agent API is read-only by construction: locked-state
  snapshot only, no unlock/switch/credential/policy action,
  notification count only. It is a library facade, not a
  network endpoint.
- No timezone database: fixed offsets, DST not applied.

## Core (`src/lib.rs`)

- `model` — users, notification privacy filter, media session,
  battery/network status, length-only credential entry,
  lockout/backoff policy and per-user controller,
  authenticator trait with unavailable + demo stubs,
  auto-lock policy decisions, accessibility settings. All
  state machines take `now` for deterministic tests.
- `agent` — read-only semantic facade with action catalogue
  and bounded, audited refusals; there is no unlock action.
  Read verbs: snapshot, accessibility tree, diagnostics.
  Mutating verbs are refused deny-by-default, confirmed or not.
- `shell` — accessibility/focus-order tree (notification
  count only, media state only, network kind only, credential
  node never reveals entry length), display-text sanitisation
  and validation diagnostics. Prefs parsing is fail-safe:
  corrupt values keep safe defaults instead of disabling
  auto-lock, and idle inhibitors are capped and expiring.
- `time` — civil date/time conversion, fixed-offset
  formatting, offset discovery, countdown formatting.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-lock/Cargo.toml
```

Includes lockout timing (free attempts, exponential backoff,
cap, no extension during lockout, reset on success, per-user
isolation across switching), entry masking rules, privacy
filtering, and the agent API's no-unlock guarantee.

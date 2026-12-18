# Crabby Login

Greeter / login-screen **preview** for the Crabby suite: user
list, desktop-session picker, masked password/PIN entry with
lockout/backoff, power menu (plan + confirm), language/keyboard
picker model and accessibility options — on the shared Crabby UI
engine (own platform/render/text/theme crates, pure Rust, no
frameworks, no webview, no new dependencies, no emojis).

> **Preview only: does not log you in.** It is a normal window.
> It does not start a session, verify any real credential, or
> execute power actions. Typed characters are discarded at the
> input boundary; only the entry length is tracked so masked
> dots can be drawn. Without `--demo`, sign-in always fails
> closed (no authentication backend is wired). With `--demo`, a
> labelled demo stub accepts any entry so the flow can be
> previewed, and its "Simulate reject" toggle previews lockout.
> Real login belongs to greetd/PAM, Winlogon credential
> providers and loginwindow — see
> [`docs/LOGIN_SCREEN.md`](../../docs/LOGIN_SCREEN.md).

Integrated into the suite: workspace member, shared model in
`crates/crabby-auth`, chrome/PNG from `crates/crabby-suite-ui`,
registered in the shell/launcher registries and packaging as an
honest preview. See `docs/LOGIN_LOCK_INTEGRATION.md`.

## Real readout, honest fallback

Outside `--demo`, the user list is a real read-only readout of
`/etc/passwd`, filtered like a display manager (uid 1000–59999,
real login shell; `/etc/shadow` is never read, home paths are
not retained). Sessions are discovered from
`/usr/local/share/{wayland-sessions,xsessions}` and
`/usr/share/{wayland-sessions,xsessions}` (`Name`/`Exec`/
`NoDisplay`/`Hidden` parsed; `Exec` is model text, never run).
When a readout finds nothing — or in `--demo` — labelled sample
data is shown and the window's source line says so. `--real`
forces the real readout even for screenshots.

## Run

```sh
cargo run --manifest-path crates/crabby-login/Cargo.toml
cargo run --manifest-path crates/crabby-login/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-login/Cargo.toml -- --theme glass --state power --render out.png
```

States for QA: `greeter`, `password`, `pin`, `lockout`,
`power`, `signed-in` (implies `--demo`).

## Window

Light, Dark and Glass themes (credential field and dialogs stay
opaque in Glass). Left: clock/date, avatar initials, masked
entry, PIN pad or keyboard hint, announcement line, Sign in
button with lockout countdown. Right: user list, session
picker, language/keyboard steppers (model only, not applied),
accessibility toggles (large text and high contrast affect the
preview; screen reader / on-screen keyboard / magnifier are
labelled model toggles), and the power menu — Sleep / Restart /
Shut down open an opaque confirmation that records a plan and
executes nothing. Tab switches user, Enter signs in, Escape
clears or cancels.

Local offset discovery follows the suite precedent:
`--offset-min`, else `CRABBY_TZ_OFFSET_SECS`, else `date +%z`
on Unix, else UTC — and the window labels which source was used.

## Honest limits

- **Does not log you in.** No PAM conversation, no session
  start, no credential verification or storage. The default
  authenticator is an unavailable-backend stub; the demo
  authenticator verifies nothing. Both are labelled in the
  window.
- Lockout counters are in-memory and per user; production
  counters must live in the OS stack (PAM `faillock`, Windows
  account lockout) so they survive restart and user switching.
- Power actions are planned and confirmed only; there is no
  execution path in the crate.
- Language/keyboard selection changes the model and labels
  only; applying them is compositor/OS work.
- The agent API is read-only by construction: privacy-filtered
  snapshot only, no login/unlock/credential/switch/power
  action. It is a library facade, not a network endpoint.
- No timezone database: fixed offsets, DST not applied.

## Core (`src/lib.rs`)

- `model` — users, sessions, length-only credential entry,
  lockout/backoff, authenticator trait with unavailable + demo
  stubs, greeter controller, power plan/confirm state machine,
  locale/keyboard picker, accessibility settings. All state
  machines take `now` for deterministic tests.
- `discover` — `/etc/passwd` parsing/filtering and XDG
  session-directory discovery (pure parsers, unit-tested).
- `agent` — read-only semantic facade with action catalogue
  and bounded, audited refusals; there is no login action.
  Read verbs: snapshot, accessibility tree, diagnostics.
  Mutating verbs are refused deny-by-default, confirmed or not.
- `shell` — accessibility/focus-order tree (credential node
  never reveals entry length), display-text sanitisation for
  hostile readout labels (control/bidi/zero-width stripped,
  length capped) and validation diagnostics. Discovery and
  prefs parsing are bounded and fail-safe: symlinked/huge
  session files are skipped, duplicate keys are first-wins,
  and power confirmations expire after 30 s.
- `time` — civil date/time conversion, fixed-offset
  formatting, offset discovery, countdown formatting.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-login/Cargo.toml
```

Includes passwd filtering, desktop-session parsing/discovery,
lockout timing and per-user isolation, entry masking rules,
power plan/confirm, locale cycling, and the agent API's
no-login guarantee.

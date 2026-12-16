# Crabby Login + Lock: integration state and production design

Status: **previews integrated into the suite; still not a login
screen and not a session lock.** Nothing shipped logs anyone in,
locks a session, or handles a real credential. This document is
the design record for the production path. The one credential-
adjacent code that now exists is the default-off greetd IPC
subset below (no binary enables it); enabling it in a greeter
still requires the dedicated security design review.

## What exists after the integration slice (2026-12-15)

- `crates/crabby-auth` — the single shared login/lock model,
  extracted from the duplicated copies in `crabby-lock` and
  `crabby-login`: length-only masked `CredentialEntry`
  (characters validated for class, then discarded; only length is
  tracked), `LockoutPolicy`/`LockoutState` (free attempts, then
  saturating exponential backoff, capped), `AuthOutcome`, the
  `Authenticator` trait with an `AuthContext` (user id, optional
  session id, kind, entry length — never the credential),
  `UnavailableAuthenticator` (fail-closed default) and
  `DemoAuthenticator` (labelled, verifies nothing; surface label
  is a constructor argument so the greeter says "does not log you
  in" and the lock screen says it does not lock), notification
  privacy levels, avatar initials, and the shared clock/date
  helpers (`crabby_auth::time`). Zero dependencies.
- `crates/crabby-lock` / `crates/crabby-login` keep only their
  surface-specific models (lock: notifications/media/battery/
  auto-lock/controller; login: `/etc/passwd` + XDG session
  discovery, power plan+confirm, locale/keyboard, greeter
  controller) and re-export the shared types, so their public
  APIs (including the `LoginAuthenticator` alias) are unchanged.
  Both migrated to `crabby-suite-ui` for chrome/PNG per
  `docs/SUITE_UI_MIGRATION.md` Recipe A; the per-crate
  `chrome.rs`/`png.rs`/`time.rs` copies are deleted.
- Agent APIs stay read-only with no unlock/login action.
- Shell: both previews are in the suite registry
  (`crates/crabby-shell/src/suite.rs`, Security category, drawn
  padlock/person vector glyphs, honest "(Preview)" names), so
  they appear in Start search and the Suite view. Quick Settings
  has a "Lock screen (preview)" button wired to
  `suite::lock_preview_action()`, which opens the preview and
  notifies "Your session is NOT locked." It never invokes a
  platform lock command.
- Launcher: both are in `crates/crabby-launcher`'s registry with
  `IconGlyph::Lock`/`Login` glyphs and "Preview only" notes.
- Packaging: rows in `packaging/suite-apps.tsv` under the opt-in
  `shell` group (unchecked by default, never a shell
  replacement), generated `.desktop` entries in
  `packaging/linux/suite/`, Windows installer file/icon entries
  bound to the `shell` component in `crabbyfiles.iss`
  (`packaging/check-suite-catalog.py` passes), and the distro ISO
  manifest already carried both with `NoDisplay=true`.
- QA seeds: `--state error` added to both binaries (one rejected
  demo attempt, below the lockout threshold) alongside the
  existing pin/password/lockout states, for screenshot QA in
  Light/Dark/Glass.

## Design-implementation subset (branch `feat/shell-login-lock-greetd-layer-live`)

- `crabby_auth::greetd` behind the **default-off** `greetd-ipc`
  cargo feature (no shipped binary enables it): greetd-ipc(7)
  framing (native-u32 length + JSON), request encoder, flat-
  object response decoder (escapes/surrogates, duplicate/
  trailing/oversize rejection), the PAM conversation state
  machine (create → visible/secret/info/error prompts → success
  → start; answer-kind must match prompt kind, `start_session`
  only after PAM success, auth_error vs general error, cancel,
  out-of-sequence fails closed), a zeroizing non-printable
  `SecretAnswer`, and a blocking transport over any stream plus
  `connect_env()` (`$GREETD_SOCK` must be absolute). Frames
  carrying a secret are wiped after writing. Scripted-peer and
  Unix-socketpair tested. **Not wired into `crabby-login`**: the
  preview entry is length-only, so there is no secure buffer to
  feed it yet, and the entry-buffer/`mlock`/greeter-session/
  recovery gates below still stand.
- `crabby_auth::session_lock`: the fail-closed ext-session-lock
  policy machine — never claim locked before compositor
  confirmation, unlock only after fresh verification with the
  current generation token and every output covered, hotplug
  invalidates verification, request-only/unavailable backends
  can never claim locked. No protocol or credential code; the
  ext-session-lock wire client + PAM helper are still to build.
- Wayland layer-shell is now live-bound in
  `platform::wayland_client` (see `docs/SHELL_WM_CONTROL.md`),
  including a `greeter()` overlay preset. Layer-shell alone is
  not a lock and not login security; it is only the surface a
  greetd greeter (under cage/a minimal compositor) would draw.

## Security boundary (unchanged, load-bearing)

- No password/PIN buffer, hash, file or log exists anywhere in
  these crates. Typed characters are discarded at the input
  boundary; only entry length crosses the authenticator trait.
- The default authenticator fails closed
  (`BackendUnavailable`, no lockout penalty, never success). The
  demo stub must be feature-gated off in any production build.
- The windows are ordinary windows: closable, no input grab, no
  multi-output coverage, no VT-switch blocking. Anyone with
  physical access can ignore them. They must always be labelled
  as previews until a real backend replaces the surface.

## Production path (design only)

### Linux login: greetd + PAM

Run the greeter as a greetd greeter (the `greetd` daemon owns the
VT, runs the greeter as a dedicated unprivileged user, and speaks
its IPC protocol: create session, post auth response, start
session). Authentication itself is PAM inside greetd/the session
worker — the greeter only relays prompts and responses. Design
requirements before any code:

- The credential buffer lives in a zeroizing, `mlock`ed
  allocation, is wiped on submit/cancel/timeout, never logged,
  never sent to the agent API, and crosses to greetd over its
  socket only. This replaces (does not widen) the current
  length-only `Authenticator` trait.
- PAM conversation must support multi-step prompts (password,
  OTP, smartcard PIN, expired-password change) and PAM messages
  (info/error) rendered without leaking which factor failed
  beyond what PAM itself discloses.
- Lockout counters belong to PAM (`pam_faillock`) so they survive
  greeter restart and user switching; the preview's
  `LockoutPolicy` is only a UI mirror of that shape.
- User/session lists come from AccountsService + XDG session
  dirs (honouring `TryExec`, `DesktopNames`, per-user last
  session/language/keyboard), replacing the `/etc/passwd`-only
  readout.
- Power actions go through logind + polkit with inhibitor
  handling; the current plan+confirm model stays as the UI seam.
- Greeter-session accessibility (screen reader, on-screen
  keyboard, magnifier) must work before login, not after.
- A tested recovery path (TTY login, greetd fallback greeter)
  is a release blocker, not a nice-to-have.

### Linux lock: Wayland ext-session-lock

Real locking is a compositor function. On wlroots/KWin
compositors, implement the `ext-session-lock-v1` protocol: the
compositor blanks/hides all outputs, routes input only to the
lock surface, and only unlocks when the client tells it to after
successful PAM verification (via a small privileged helper or
`pam` conversation in a separate process — the lock client itself
should hold as little privilege as possible). Requirements:
cover every output including hotplugged ones, survive client
crash without unlocking (compositor keeps the session locked),
handle VT switching per compositor policy, and keep notification
privacy/media exceptions at the modelled levels. On compositors
without ext-session-lock (e.g. GNOME), request-only lock via
`org.freedesktop.ScreenSaver`/logind `Lock()` and label it as
such — never fake a lock surface over an unlocked session.

### X11

X11 has no secure lock primitive: any client can read input and
draw over the lock window. The honest options are (a) refuse to
offer locking on X11 and say why, or (b) an `xsecurelock`-style
best-effort grab with the caveats documented in-product. Do not
ship a surface that looks like a lock but is not one.

### Windows

The lock/login surfaces belong to Winlogon on the secure desktop;
third parties plug in via credential providers (COM, in-process
with LogonUI). A Crabby credential provider could add a tile/
mechanism (e.g. smartcard, companion-device approval) but cannot
replace the greeter, user list or power menu. Session lock
itself is `LockWorkStation()` — the shell lock action may call
that only as an explicit, reviewed backend, never silently.
Until then the preview + "NOT locked" notice is the behaviour.

### macOS

loginwindow owns the login and lock surfaces; authorization
plug-ins can add mechanisms inside that process but do not
replace the greeter. Realistically Crabby on macOS ships the
preview/model and in-session shell surfaces; the lock screen
stays Apple's (`CGSession -suspend` / `loginwindow` lock via
AppleScript is a request to the OS, to be labelled as such if
ever wired).

## Order of work when this stops being a preview

1. Security design review of the credential path (buffer
   handling, PAM/greetd conversation, helper privilege split,
   failure modes) — before any credential code.
2. greetd greeter behind a default-off feature (IPC/conversation
   subset landed, default-off, unwired); demo stub compiled out
   of production builds; secure entry buffer + greeter session
   wiring after review.
3. ext-session-lock wire client + PAM helper on one compositor
   (wlroots) driving `crabby_auth::session_lock`,
   crash/hotplug/VT tests on real hardware.
4. AccountsService/logind integration (users, sessions, power).
5. Windows credential-provider spike and macOS plug-in spike,
   each with its own review; X11 decision documented in-product.
6. Accessibility audit of the real surfaces (reader, OSK,
   magnifier, high contrast) before any "secure" claim.

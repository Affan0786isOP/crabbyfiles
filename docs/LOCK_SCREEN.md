# Crabby Lock Screen

Status: **preview and model only. This is not a secure lock
screen, and nothing in this document should be read as claiming
otherwise.**

`crates/crabby-lock` is a Crabby-suite workspace crate that
prototypes the lock-screen surface — clock/date, user switching,
masked PIN/password entry with lockout/backoff, notification
preview with privacy filtering, media controls, battery/network
status, auto-lock policy, accessibility settings — on the shared
Crabby UI engine (pure Rust, own platform/render/text/theme
crates, no C, no frameworks, no webview, Light/Dark/Glass,
opaque dialogs, no emojis).

## Security boundary of what exists today

- The binary is an ordinary window. It does **not** lock the
  session, grab the keyboard/pointer, cover other outputs,
  block VT switching, or stop anyone from closing it. Anyone
  with physical access can simply ignore it.
- It does **not** handle, store or verify real credentials.
  `CredentialEntry` tracks only the *length* of what was typed
  (for masked dots); characters are validated for class
  (digits for PIN, non-control for password) and discarded at
  the input boundary. There is no password buffer, hash, file
  or log anywhere in the crate.
- Authentication sits behind the `Authenticator` trait with two
  stubs, both labelled in the window:
  - `UnavailableAuthenticator` (default): always
    `BackendUnavailable`, fails closed, and does not count
    toward lockout (the user did nothing wrong).
  - `DemoAuthenticator` (`--demo` only): accepts any
    submittable entry, or rejects everything with the
    "Simulate reject" toggle so lockout can be previewed. It
    verifies nothing and must never ship as a real backend.
- Lockout/backoff is a timing *model*: 3 free failures, then
  5 s doubling to a 300 s cap; attempts during lockout are
  refused without extending it; success resets; counters are
  per user and survive user switching within the process.
  Production counters must live in the OS authentication stack
  so they survive process restart, reboot and user switching.
- Notifications, media, battery and network are sample model
  data, labelled in the window. No OS feed is wired yet.
- The semantic agent API is read-only by construction: a
  privacy-filtered locked-state snapshot (notification count
  only, no SSID, no track metadata), an action catalogue in
  which unlock/submit/switch/policy actions are explicitly
  never allowed, and audited refusals. There is no unlock
  action for an agent to call.

## What a real lock screen requires, per platform

A secure lock screen is an OS/compositor feature, not an app
feature. The Crabby UI can be the *surface*; the guarantees
below must come from the platform. Until they do, Crabby Lock
must be described as a preview.

### Wayland (Linux): `ext-session-lock-v1`

The correct path. The client binds `ext_session_lock_manager_v1`
and requests a lock; the compositor creates a lock surface per
output, routes all input to it, and keeps the session locked
even if the lock client crashes (fail closed — the compositor
shows a solid lock screen until a new lock client authenticates
or the session is killed from a TTY). Requirements and gaps:

- Implement the protocol in the Crabby Wayland client: lock
  object lifecycle, per-output surfaces, `locked`/`finished`
  events, configure/ack on every output including hotplug while
  locked, and rendering the clock/auth UI on each output (or a
  blank surface on secondary outputs).
- Authentication is **not** part of the protocol. Verify via
  PAM (`pam_unix`, plus `pam_faillock` for real throttling,
  `pam_fprintd` for fingerprint, PKCS#11 for smartcards) in a
  small helper that owns the credential buffer: zeroizing,
  `mlock`ed where possible, never logged, conversation prompts
  mapped onto the Crabby field. Note the privilege question:
  reading `/etc/shadow` needs root/shadow-group, so production
  lockers either run a setuid helper (swaylock's approach) or
  delegate to a system service. Crabby must pick one and get it
  reviewed; the preview's length-only entry is replaced by that
  helper's buffer.
- Integrate with logind: `Lock`/`Unlock` signals,
  `PrepareForSleep` for lock-on-suspend, idle hints/inhibitors
  for the auto-lock policy, and session switching for user
  switching (a second user gets their own session via the
  display manager, not a window in this one).
- Status feeds: UPower (battery), NetworkManager (network),
  MPRIS (media), and the notification daemon's lock-screen
  policy (privacy filter already modelled here).
- Compositor support varies (wlroots/KWin support
  ext-session-lock; GNOME uses its own shell lock and does not
  expose it to third-party clients). On GNOME, Crabby can only
  request a lock via logind/screensaver D-Bus and let GNOME
  Shell draw it.

### X11 (Linux): grabs, with known weaknesses

The legacy path (xscreensaver/xlock style): fullscreen
override-redirect window on every monitor plus
`XGrabKeyboard`/`XGrabPointer`, PAM verification as above.
Known gaps that must be documented to users if this ever ships:
any client can draw over or read the screen if grabs fail or
are released, VT switching bypasses it, killing the locker
process unlocks the session, and there is no compositor
guarantee. Prefer ext-session-lock; treat X11 as best-effort
with a warning, never as equivalent security.

### Windows: Winlogon owns the lock screen

A normal application cannot replace the Windows lock screen or
draw on the secure desktop. The supported options are:

- Request the OS lock: `LockWorkStation()` (or the
  `WTS`/session APIs) and let Winlogon draw its lock screen.
  Crabby's policy model (idle, suspend, lid) can decide *when*
  to ask; Windows decides how authentication happens, including
  Windows Hello PIN/biometrics and account-lockout policy.
- Custom authentication means a **credential provider**: a COM
  DLL loaded by LogonUI running as SYSTEM, with strict signing,
  servicing and security-review requirements. That is a
  separate, high-assurance project, not a suite app, and it
  cannot be pure-Rust/no-C in the same way (COM interop). Not
  planned; listed so nobody assumes the preview UI can simply
  be "put on the lock screen".
- Status feeds if a pre-lock surface is ever shown: SMTC for
  media, `GetSystemPowerStatus` for battery, WinRT network
  APIs. Notifications on the real lock screen are controlled
  by Windows settings, not by Crabby.

### macOS: loginwindow owns the lock screen

There is no public API to replace the macOS lock screen or
provide a custom authentication UI. Supported options:

- Request the OS lock / display sleep with "require password
  after sleep" enforced by system settings (e.g. via
  `pmset displaysleepnow` from a helper, or the private
  `SACLockScreenImmediate` — private API, App Store and
  stability risk, do not depend on it). Touch ID / Apple Watch
  unlock are provided by loginwindow only.
- A Crabby surface can at most be a pre-lock or screensaver
  experience; a screensaver (`.saver` bundle) is not a lock
  and must not be presented as one.
- Status feeds: IOKit power sources, CoreWLAN, Now Playing —
  only relevant to a preview/screensaver surface.

## Threat model notes for integration

- Fail closed everywhere: backend error, crash, missing output
  or unknown state must leave the session locked, never
  unlocked. The preview models this (`BackendUnavailable`
  never unlocks and never penalises the user).
- Throttling must be enforced by the OS stack (PAM faillock /
  Windows lockout / loginwindow), not by the UI process, so
  killing or restarting the UI cannot reset it. The model's
  backoff curve is a UX preview of that policy.
- Notification privacy defaults to hiding bodies; sensitive
  items (one-time codes) never show a body even if the user
  opts into showing content. Agents get counts only.
- Media controls on a lock screen are a deliberate, limited
  exception (play/pause/next/volume); they must not expose
  library browsing, seeking into private content, or track
  metadata to agents.
- Accessibility is part of the lock surface, not an add-on:
  large text, high contrast, reduce motion, screen-reader
  announcements for attempts/lockout, and focus starting on
  the credential field are modelled here and must survive into
  any real surface (AccessKit/Orca on Linux, UIA on Windows,
  VoiceOver on macOS are integration work).
- No telemetry from the lock screen, ever; no credential
  material in logs, crash reports or agent snapshots.

## Integration checklist (coordinator)

1. ~~Add `crates/crabby-lock` to the root workspace members~~
   done; shared model extracted to `crates/crabby-auth`, chrome/
   PNG migrated to `crabby-suite-ui`, registered in shell/
   launcher/packaging as an honest preview. See
   `docs/LOGIN_LOCK_INTEGRATION.md`.
2. Decide the first real platform target (recommendation:
   Wayland ext-session-lock on wlroots/KWin, request-only lock
   elsewhere) and get the PAM helper design reviewed before
   writing any credential-handling code.
3. Wire real status feeds behind the existing model types
   (UPower/NetworkManager/MPRIS first), keeping sample data
   behind `--demo`.
4. ~~Extract the shared suite chrome~~ done (`crabby-suite-ui`).
5. Keep the agent API read-only; any future agent bus must
   authenticate callers and still expose no unlock action.

## Screenshots

Preview renders (Light/Dark/Glass, PIN entry, lockout,
unlocked dialog) live with the marketing batch:
`~/workspace/crabbyfiles-marketing/batchc-lock/`.

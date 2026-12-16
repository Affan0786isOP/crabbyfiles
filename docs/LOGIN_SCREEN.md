# Crabby Login Screen

Status: **preview and model only. Preview only: does not log
you in.** Nothing in this document should be read as claiming
otherwise. This is a design document for the real paths; it
contains no credential-handling code, and none should be added
to `crates/crabby-login` without the platform work below.

`crates/crabby-login` is a standalone Crabby-suite crate that
prototypes the greeter surface — user list, desktop-session
picker, masked password/PIN entry with lockout/backoff, power
menu, language/keyboard picker, accessibility options — on the
shared Crabby UI engine (pure Rust, own platform/render/text/
theme crates, no C, no frameworks, no webview, Light/Dark/
Glass, glass chrome only with opaque credential field and
dialogs, no emojis).

## Security boundary of what exists today

- The binary is an ordinary window. It does **not** log anyone
  in, start a session, grab input, cover other outputs, block
  VT switching, or stop anyone from closing it.
- It does **not** handle, store or verify real credentials.
  `CredentialEntry` tracks only the *length* of what was typed
  (for masked dots); characters are validated for class
  (digits for PIN, non-control for password) and discarded at
  the input boundary. There is no password buffer, hash, file
  or log anywhere in the crate, and `/etc/shadow` is never read.
- Authentication sits behind the `LoginAuthenticator` trait,
  whose signature deliberately passes only the entry length.
  Its two implementations are labelled stubs:
  - `UnavailableAuthenticator` (default): always
    `BackendUnavailable`, fails closed, no lockout penalty.
  - `DemoAuthenticator` (`--demo` only): accepts any
    submittable entry, or rejects everything with the
    "Simulate reject" toggle so lockout can be previewed.
    Verifies nothing; must never ship as a real backend.
- Users come from a real read-only `/etc/passwd` readout
  filtered like a display manager (uid 1000–59999, real login
  shell; GECOS display name; home paths not retained).
  Sessions come from real XDG session directories
  (`wayland-sessions` / `xsessions` under `/usr/local/share`
  and `/usr/share`); `Exec` lines are kept as model text and
  **never executed**. Empty readouts (and `--demo`) fall back
  to sample data that is labelled as sample in the window,
  with the readout source shown.
- Power actions (Sleep / Restart / Shut down) are a
  plan-and-confirm state machine. Confirming records the plan
  a production greeter would hand to logind / Winlogon /
  loginwindow, including a warning when other sessions are
  signed in. **There is no execution path in the crate.**
- Language/keyboard selection is a model: it changes labels
  only. Nothing is applied to the compositor or OS.
- Lockout/backoff is a timing *model*: 3 free failures, then
  5 s doubling to a 300 s cap; attempts during lockout are
  refused without extending it; success resets; counters are
  per user and survive user switching within the process.
- The semantic agent API is read-only by construction:
  privacy-filtered snapshot (counts, selected display/session
  names, locale/keyboard codes, lockout state; no usernames,
  uids, shells or exec lines), an action catalogue in which
  login/unlock/submit/switch/session/power/settings actions
  are explicitly never allowed, and audited refusals. There is
  no login action for an agent to call.

## What a real greeter requires, per platform

A login screen is a privileged OS component, not an app. The
Crabby UI can be the *surface*; authentication, session
creation and the security guarantees must come from the
platform. Until they do, Crabby Login must be described as a
preview.

### Linux: greetd + PAM + Wayland (recommended path)

[greetd](https://git.sr.ht/~kennylevinsen/greetd) is the
natural host: a small privileged daemon that owns the VT/seat,
runs PAM authentication, and launches the chosen session,
while the greeter itself runs unprivileged as a dedicated
user (the model used by gtkgreet/regreet/tuigreet).

Design sketch (not implemented):

1. **Greeter process** runs under greetd on a minimal Wayland
   compositor (e.g. cage) or as a layer-shell client, as the
   unprivileged `greeter` user, with no access to user homes.
2. **Authentication** goes over greetd's IPC socket
   (`GREETD_SOCK`): `create_session` → PAM conversation
   messages (`auth_message` prompts: password, OTP, info/error)
   → `post_auth_message_response` → `start_session` with the
   selected session command and environment. The greeter never
   verifies anything itself; PAM modules (unix, faillock,
   fprintd, smartcard, …) decide. The password buffer must
   live in zeroizing, `mlock`ed memory, be wiped on every exit
   path, and never be logged — this replaces, not widens, the
   preview's length-only trait.
3. **Session choice** maps the picker to the discovered
   desktop files: Wayland sessions from
   `/usr/share/wayland-sessions`, X11 from
   `/usr/share/xsessions` (via an X server wrapper), honouring
   `DesktopNames`, per-user last-session memory
   (AccountsService `XSession`), and `TryExec`.
4. **User list** should come from AccountsService (D-Bus)
   rather than raw `/etc/passwd` in production — it knows
   system-account flags, icons, language, session and lock
   state — with the passwd readout kept as a fallback.
5. **Power actions** go through logind
   (`org.freedesktop.login1.Manager`: `Suspend`, `Reboot`,
   `PowerOff`, `Can*`/`Inhibit` checks) with polkit
   authorization; other-session warnings use logind's session
   list. This is where the preview's plan text becomes real.
6. **Language/keyboard**: per-user AccountsService `Language`
   and `X11Layout`/`X11Variant`, applied to the greeter
   compositor's xkb keymap before password entry (a wrong
   layout at the password prompt is a classic lockout cause —
   the chosen layout must be visible next to the field).
7. **Accessibility**: screen reader (Orca via AT-SPI), on-screen
   keyboard, magnifier and high-contrast/large-text must work
   pre-login, launched by the greeter session, not the user
   session.
8. **Lockout** is PAM's (`faillock`, `pam_unix` delays), which
   persists across restarts; the preview model only mirrors
   its shape for UX purposes.
9. Fallbacks: X11 greeters under LightDM/SDDM-style display
   managers are possible but not recommended for new work;
   the Wayland + greetd path keeps the privileged surface
   smallest.

### Windows: credential provider (design only)

Windows sign-in is owned by Winlogon/LogonUI. A third-party
surface is a **credential provider** COM DLL
(`ICredentialProvider` / `ICredentialProviderCredential`)
registered under
`HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\Credential Providers`,
running in the LogonUI process on the secure desktop:

- It enumerates tiles (users), collects the credential, and
  serializes it (`GetSerialization`) for the LSA to verify
  against the local SAM / domain / Microsoft account. It never
  verifies or stores the password itself; buffers must be
  wiped (`SecureZeroMemory`) and the DLL must be signed.
- PIN/Windows Hello, smartcard and FIDO2 are separate
  providers; a Crabby tile would sit alongside them, not
  replace them.
- Session choice does not exist in the Linux sense; language/
  keyboard come from the system/pre-logon user profile, and
  power actions are LogonUI's.
- This is a large, security-reviewed undertaking (secure
  desktop, no network, strict COM lifetime rules). The
  preview's role on Windows is UX/model only until such a
  provider is explicitly scoped and audited.

### macOS: loginwindow (design only)

The macOS login window is `loginwindow`, part of the OS and
not replaceable. The supported extension point is an
**authorization plug-in** (`AuthorizationPlugin` mechanism)
inserted into the `system.login.console` right, plus
FileVault pre-boot authentication owned by the firmware/OS:

- A plug-in can add UI/mechanisms (e.g. smartcard, custom
  checks) inside the loginwindow process; it does not replace
  the greeter, user list, session handling or power menu.
- Fast user switching, language/keyboard and accessibility at
  the login window are system-provided.
- Realistically, Crabby on macOS ships the preview/model and
  shell surfaces inside the user session; the login screen
  itself stays Apple's.

## Integration checklist (when this stops being a preview)

1. ~~Add `crates/crabby-login` to the root workspace members~~
   done; shared model extracted to `crates/crabby-auth`, chrome/
   PNG migrated to `crabby-suite-ui`, registered in shell/
   launcher/packaging as an honest preview. See
   `docs/LOGIN_LOCK_INTEGRATION.md`.
2. Replace `LoginAuthenticator` with a platform backend trait
   that owns the secure credential buffer and the PAM/greetd
   conversation; delete the demo stub from production builds
   (feature-gate it, default off).
3. AccountsService user/session source; per-user last session,
   language and keyboard layout persistence.
4. logind power actions with polkit + inhibitor handling.
5. Greeter-session accessibility (reader, OSK, magnifier).
6. Security review of the whole path before any "logs you in"
   claim: buffer wiping, no logging of secrets, fail-closed
   behaviour when greetd/PAM is unreachable, VT/output
   coverage, and a recovery path (TTY login) that is tested,
   not assumed.

## Gaps that remain today

- No authentication backend, no session start, no power
  execution, no locale/keyboard application — by design.
- User list is `/etc/passwd`-only (no AccountsService, no
  avatars beyond initials, no locked/expired account state,
  no manual "other user" entry for hidden accounts).
- Session discovery does not honour `TryExec`, `DesktopNames`
  filtering, localized `Name[xx]`, or per-user defaults.
- Accessibility reader/OSK/magnifier are labelled model
  toggles; only large text, high contrast and announcements
  affect the preview.
- Single window, no multi-output, no input grab — anyone can
  close it. It is a preview of the surface, not a greeter.

# Crabby Auth (shared login/lock model)

Shared model for `crabby-login` and `crabby-lock`: length-only
masked credential entry, lockout/backoff, the fail-closed
authenticator boundary (unavailable + labelled demo stubs),
notification privacy, avatar initials and clock/date helpers.

Security boundary: in the default build no real passwords or
PINs are handled, stored or verified; typed characters are
discarded at the input boundary and only entry length is tracked.

Design-implementation subsets, neither wired into the preview
binaries:

- `session_lock`: fail-closed ext-session-lock policy machine
  (claim locked only after compositor confirmation; unlock only
  after fresh verification, all outputs covered). No protocol
  or credential code.
- `greetd` (default-off `greetd-ipc` feature; no shipped binary
  enables it): greetd IPC framing/codec, PAM conversation state
  machine, zeroizing secret answer, Unix-socket transport.
  PAM inside greetd does the verifying; this only relays.

Production authentication (greetd greeter session, Wayland
ext-session-lock wire client, X11, Windows, macOS) remains
gated on the design review in `docs/LOGIN_LOCK_INTEGRATION.md`.

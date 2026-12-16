# Crabby Auth (shared login/lock model)

Shared model for `crabby-login` and `crabby-lock`: length-only
masked credential entry, lockout/backoff, the fail-closed
authenticator boundary (unavailable + labelled demo stubs),
notification privacy, avatar initials and clock/date helpers.

Security boundary: no real passwords or PINs are handled, stored
or verified anywhere in this crate; typed characters are
discarded at the input boundary and only entry length is tracked.
Production authentication (greetd/PAM, Wayland ext-session-lock,
X11, Windows, macOS) is design-only in
`docs/LOGIN_LOCK_INTEGRATION.md` and needs design review before
any credential code exists.

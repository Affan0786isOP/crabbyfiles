# Crabby Mail OAuth2 design

Status: **flow implemented end to end; waiting on registered
client IDs.** `crates/crabby-mail/src/oauth.rs` implements
provider presets (Google, Microsoft, Yahoo), PKCE S256,
authorization-URL construction, the one-shot loopback redirect
listener, the HTTPS token exchange / refresh / revocation over
the foundation TLS client, expiry decisions, and the SASL
XOAUTH2 initial response. `wiring::complete_oauth_sign_in` ties
listener + system-browser launch + exchange together;
`SessionVault` holds the access token in memory, refreshes it
proactively before each sync cycle, and persists the refresh
token only in the OS keychain (`src/keychain.rs`).
Token authentication negotiates per connection
(`authenticate_token` in `protocol.rs`, mechanism planning in
`src/sasl.rs`): OAUTHBEARER (RFC 7628) when the server
advertises it, XOAUTH2 otherwise; SASL initial responses ride
the AUTHENTICATE line only with SASL-IR (RFC 4959). Password
sign-in prefers SCRAM-SHA-256 (RFC 7677; SCRAM-SHA-1 RFC 5802
below PLAIN-over-TLS) whenever offered — password never sent,
server signature always verified, no channel binding (`-PLUS`
only servers refused honestly, never silently downgraded), no
SASLprep normalization — and falls back to AUTHENTICATE PLAIN /
CRAM-MD5 (RFC 2195) on LOGINDISABLED IMAP servers and
CRAM-MD5-only SMTP servers. All of it is wired into sync, send,
APPEND, draft upload, and the IDLE watcher, and mock-tested
(including RFC 7677/5802 vectors, forged server signatures,
error-challenge round trips and token scrubbing from errors).

Shared vault (Leap-20): scope sets (`oauth::ScopeSet` mail /
calendar / mail+calendar) let one grant serve both apps.
`SessionVault::mint_calendar_token` mints Crabby Calendar
CalDAV Bearer tokens from the same refresh token (cached
separately in memory, rotation written back to the keychain);
a mail-only grant surfaces `invalid_scope` as a re-sign-in
request granting calendar access and keeps mail working.
Crabby Calendar's own `oauth_vault` mirrors the mint/refresh
for the standalone binary with the same keychain addressing
(service `crabby-mail`, `<email>:oauth-refresh:<provider>`)
and client-id env names (`CRABBY_OAUTH_CLIENT_ID_<PROVIDER>`
shared, then `CRABBY_MAIL_OAUTH_CLIENT_ID_<PROVIDER>`); its
standalone refresh-token source is
`CRABBY_CALENDAR_OAUTH_REFRESH_TOKEN` (session-only) until a
suite-level keychain backend is shared. Google CalDAV scope
is `https://www.googleapis.com/auth/calendar`; Microsoft
calendar scopes mint but Microsoft 365 has no CalDAV endpoint;
Yahoo calendar minting refuses (no documented scope shipped).

The account dialog shows the provider sign-in button with an
honest label: it completes only when a client id is configured
via `CRABBY_MAIL_OAUTH_CLIENT_ID_<PROVIDER>` (e.g. a client the
user registered themselves); without one, clicking explains
exactly what is missing instead of faking a flow. Crabby ships
no embedded client id or secret.

## Flow (RFC 8252 installed-app + PKCE)

1. User picks a provider (guessed from the email domain where
   possible, otherwise explicit) in the Account dialog.
2. Crabby generates a PKCE verifier/challenge and a random
   `state`, binds a one-shot loopback listener on
   `127.0.0.1:<ephemeral>/oauth/callback`, and opens the system
   browser at the provider authorization URL
   (`oauth::authorization_url`). Google requests
   `access_type=offline&prompt=consent` so a refresh token is
   issued; Microsoft requests `offline_access`.
3. The listener accepts exactly one callback, validates `state`
   exactly (`oauth::parse_callback`), shows a plain "you can
   close this tab" page, and shuts down. A timeout (5 min) and
   user cancellation close it without side effects.
4. Crabby exchanges the code at the token endpoint over the
   foundation TLS client (`oauth::token_exchange_body`; PKCE
   verifier instead of a client secret) and parses the response
   (`oauth::parse_token_response`).
5. The account identity is verified by an IMAP token login (OAUTHBEARER/XOAUTH2)
   before anything is saved; a mismatch between the authorized
   account and the entered email is surfaced, not silently
   accepted.
6. Sync/send then authenticate with the negotiated token mechanism. Access tokens live
   in memory only and are refreshed proactively
   (`TokenSet::needs_refresh`, 2-minute margin). An
   `invalid_grant` refresh failure marks the account
   "sign-in expired - reconnect" instead of retrying forever.

## Remaining blockers

- **Registered OAuth client IDs.** Crabby must register an
  installed-app client with Google, Microsoft, and Yahoo. No
  client ID/secret is embedded in source; Google additionally
  requires app verification for the restricted
  `https://mail.google.com/` scope before non-test users can
  consent. This is an account/registration task for the project
  owner, not code. Until it lands, a user-supplied client id
  via `CRABBY_MAIL_OAUTH_CLIENT_ID_<PROVIDER>` enables the flow.
- **Real-desktop verification.** The keychain backends (Secret
  Service / Credential Manager / macOS Keychain), the system
  browser launch, and a live provider sign-in still need
  verification on real desktops/accounts; tests are mock-only
  (loopback sockets, fake tokens, no real account contacted).
- **Disconnect UX.** Revocation (`oauth::revoke_token`, Google
  endpoint; Microsoft/Yahoo expose none) and keychain-entry
  deletion (`SessionVault::forget_in_keychain`) are implemented
  in the library; an Account-dialog Disconnect button is not
  wired yet.

## Security notes

- PKCE S256 always; `state` validated exactly; redirect is
  loopback-only (no custom URL scheme to hijack).
- Default scopes are mail-only (IMAP + SMTP submission); the
  combined grant adds calendar scope only. No profile,
  contacts, or drive scopes either way.
- Tokens are redacted in `Debug`, scrubbed from protocol errors,
  and never written to the local JSON store (tested).
- Token mechanisms are refused on plaintext transports, same as passwords.

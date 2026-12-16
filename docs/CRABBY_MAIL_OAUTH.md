# Crabby Mail OAuth2 design

Status: **building blocks implemented, provider sign-in not yet
offered.** `crates/crabby-mail/src/oauth.rs` implements provider
presets (Google, Microsoft, Yahoo), PKCE S256, authorization-URL
construction, loopback-callback parsing with state validation,
token-exchange/refresh bodies, token-response parsing, expiry
decisions, and the SASL XOAUTH2 initial response.
`protocol::ImapClient::authenticate_xoauth2` and
`protocol::SmtpClient::authenticate_xoauth2` are implemented and
mock-tested (including the error-challenge round trip and token
scrubbing from errors).

The account dialog deliberately does **not** show an OAuth button
yet: a button that cannot complete would be a fake capability.
Password / app-password auth remains the offered path.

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
5. The account identity is verified by an IMAP XOAUTH2 login
   before anything is saved; a mismatch between the authorized
   account and the entered email is surfaced, not silently
   accepted.
6. Sync/send then authenticate with XOAUTH2. Access tokens live
   in memory only and are refreshed proactively
   (`TokenSet::needs_refresh`, 2-minute margin). An
   `invalid_grant` refresh failure marks the account
   "sign-in expired - reconnect" instead of retrying forever.

## Blockers before this can ship in the UI

- **Registered OAuth client IDs.** Crabby must register an
  installed-app client with Google, Microsoft, and Yahoo. No
  client ID/secret is embedded in source; Google additionally
  requires app verification for the restricted
  `https://mail.google.com/` scope before non-test users can
  consent. This is an account/registration task for the project
  owner, not code.
- **OS keychain storage.** Refresh tokens are long-lived
  credentials and must go to the OS keychain (Windows Credential
  Manager / macOS Keychain / Secret Service), never to
  `mailbox.json`, logs, or the session vault file. There is no
  keychain backend in the suite yet; until it exists, refresh
  tokens must not be persisted at all.
- **GUI wiring.** Loopback listener lifecycle, system-browser
  launch, provider picker, and reconnect UX in the Account
  dialog.
- **Revocation.** Disconnecting an account should revoke the
  refresh token at the provider and delete the keychain entry.

## Security notes

- PKCE S256 always; `state` validated exactly; redirect is
  loopback-only (no custom URL scheme to hijack).
- Scopes are mail-only (IMAP + SMTP submission); no profile,
  contacts, or drive scopes.
- Tokens are redacted in `Debug`, scrubbed from protocol errors,
  and never written to the local JSON store (tested).
- XOAUTH2 is refused on plaintext transports, same as passwords.

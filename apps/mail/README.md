# Crabby Mail

The Crabby suite mail client — local-first three-pane reading
with IMAP/SMTP over TLS and an offline Outbox. Tier 1
standalone app; manifest: `apps/mail/app.toml` (schema:
`docs/APP_MANIFEST.md`), crate: `crates/crabby-mail`,
binary/package id: `crabby-mail`.

## What it does

- Folders, message list and reading pane on the suite's own
  UI engine (pure Rust, no frameworks, no webview, no
  telemetry), Light/Dark/Glass with opaque reading/compose
  surfaces.
- IMAP/SMTP over TLS only (STARTTLS or implicit TLS):
  incremental multi-folder sync, IDLE resync, offline Outbox
  with undo-send window, sent-mail APPEND, draft upload.
  OAuth (XOAUTH2) when a provider client id is configured.
  Credentials stay in the session vault or, on opt-in, the OS
  keychain — never in the local mailbox file; mail is never
  shown as sent before the server accepts it.
- Threading, search/filters, rules, smart folders and snooze,
  calendar-invite RSVP drafts, list-unsubscribe handling,
  .eml/mbox import and export; HTML-only mail renders as safe
  text.
- Chrome localized en/es/fr/de (`--locale` strict,
  `CRABBY_LOCALE`, `LC_ALL`/`LANG`); sync-engine status detail
  stays English for now.
- Agent verbs (`mail.list_folders`, `mail.list_messages`,
  `mail.search_messages`, `mail.read_message`, mark/flag/
  move/trash, draft create/queue, accounts, .eml/mbox
  export/import, unsubscribe, calendar invite/RSVP):
  metadata and body reads are sensitive-classified (body
  behind its own grant, audited), mutations are
  confirmation-gated, queueing always needs confirmation and
  its own grant, and there is deliberately no
  permanent-delete, direct-send or sync verb in the facade
  (those catalog entries are unavailable, never grantable).

## Honest limits

- Real-account IMAP/SMTP interop and OAuth sign-in against a
  real provider are still owed; no embedded OAuth client id
  yet (see `docs/CRABBY_MAIL_OAUTH.md` and
  `docs/TESTING_BACKLOG.md`, Mail section).
- Not yet released as a standalone download.
- .eml/mbox associations are proposed, not registered with
  any OS; `default_for` is empty pending the owner's
  decision. The Linux desktop file lists the proposed MIME
  types for packaging alignment only.

Generated listing/website data lives in
`apps/mail/generated/` and is regenerated with
`python3 tools/app-manifest/app_manifest.py generate mail` —
never hand-edited.

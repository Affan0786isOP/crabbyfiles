# Crabby Mail backend

Local-first mail client core (`crates/crabby-mail`) on the Crabby
UI engine: pure Rust, own UI, no frameworks or webview, no
telemetry. Credentials are held only in memory for the session
(session vault or the `CRABBY_MAIL_PASSWORD` environment variable),
are refused on plaintext transports, and are never written to the
local JSON store or logged. There is no OS keychain backend yet,
and the UI labels the credential source honestly.

## Implemented

- **Local model**: accounts, folders (Inbox/Outbox/Sent/Drafts/
  Trash/Spam/Archive/custom), flags, labels, threading
  (References/In-Reply-To with subject fallback), search, rules,
  compose drafts with autosave state, JSON store on disk.
- **MIME**: header unfolding, RFC 2047 encoded-words, address
  lists, multipart walking with text extraction and attachment
  metadata, base64/quoted-printable, HTML-only mail shown as safe
  extracted text (no scripts, images, or link following).
- **IMAP** (RFC 3501 subset over the foundation TLS 1.3 client):
  STARTTLS with downgrade refusal, LOGIN, LIST, SELECT/EXAMINE,
  UID SEARCH, header/body FETCH (`BODY.PEEK`, so sync never marks
  mail read), UID STORE flags, multi-folder sync de-duplicated by
  UIDVALIDITY+UID label and Message-ID.
- **IMAP push and filing** (`protocol.rs`, mock-server tested):
  - IDLE (RFC 2177): blocking wait in the selected folder with a
    per-event handler, `DONE` termination, events that race with
    `DONE` kept, read timeout raised to the 29-minute re-issue
    point and restored afterwards; a timeout is a clean re-issue
    point, a server `* BYE` is an honest disconnect error.
  - APPEND (RFC 3501) with synchronizing literal (the body is
    sent only after the server continuation, so a `[TRYCREATE]`
    or quota refusal never receives it), flags and INTERNALDATE,
    UIDPLUS `[APPENDUID]` parsing, plus `append_outgoing` (Sent
    copy) and `append_draft` (`\Draft`) helpers and CREATE for
    TRYCREATE recovery.
  - EXPUNGE and UID EXPUNGE (UIDPLUS), and untagged mailbox
    events (EXISTS/RECENT/EXPUNGE/flag FETCH/VANISHED) collected
    during any command (`take_events`) and applicable to the
    local store by UID (`apply_mailbox_events`). Sequence-number
    EXPUNGEs are never mapped to local messages; they set a
    re-sync hint instead.
  - CONDSTORE read side (RFC 4551): `SELECT (CONDSTORE)`,
    HIGHESTMODSEQ, and `CHANGEDSINCE` flag fetch.
- **SMTP submission**: EHLO, STARTTLS, AUTH PLAIN/LOGIN
  (encrypted only), MAIL/RCPT with partial-rejection reporting,
  DATA with dot-stuffing, Bcc envelope-only, persistent offline
  outbox queue with retry/backoff that drains into Sent locally.

## Honest gaps

- The IDLE/APPEND/EXPUNGE/CONDSTORE APIs are protocol-layer only:
  the sync cycle does not yet run a background IDLE loop or upload
  Sent/Drafts via APPEND, so sent mail is still filed locally and
  sync is on demand.
- Password/app-password auth only: no OAuth2/XOAUTH2, no SASL-IR,
  no CRAM-MD5. No OS keychain.
- No QRESYNC (VANISHED is parsed/applied if sent, never
  requested), no LITERAL+ (APPEND always synchronizes), no
  IMAP MOVE/COPY, no Sieve (rules run locally), no PGP/S/MIME.
- TLS is the foundation TLS 1.3-only client; servers requiring
  TLS 1.2 fail the handshake. All protocol tests run against
  in-process loopback mock servers; no real-server interop has
  been verified yet.

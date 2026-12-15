# Crabby Mail (P1)

Local-first mail client for the Crabby suite, built on the Crabby UI
engine (own platform/render/text/theme crates, pure Rust, no
frameworks, no webview, no new dependencies). Windows-familiar
three-pane layout with the Crabby navy / crab-orange / paper
identity, Light / Dark / Glass themes (glass on chrome only;
reading pane and compose dialog stay opaque), drawn vector icons
(no emojis).

## Run

```sh
cargo run --manifest-path crates/crabby-mail/Cargo.toml
cargo run --manifest-path crates/crabby-mail/Cargo.toml -- --theme glass
cargo run --manifest-path crates/crabby-mail/Cargo.toml -- --view compose
cargo run --manifest-path crates/crabby-mail/Cargo.toml -- --render out.png
cargo run --manifest-path crates/crabby-mail/Cargo.toml -- --once
cargo test --manifest-path crates/crabby-mail/Cargo.toml
```


## What works

- Account / folder model: Inbox, Outbox, Sent, Drafts, Archive,
  Spam, Trash, plus custom folders (with duplicate-name checks).
- Message model with flags (read/unread, flagged, answered, draft,
  deleted), labels, attachment metadata, snippets.
- MIME basics: header unfolding, RFC 2047 encoded-words (B/Q),
  address-list parsing, RFC 2822 dates, `multipart/*` walking with
  `text/plain` extraction, attachment metadata, base64 and
  quoted-printable bodies.
- Thread grouping via References / In-Reply-To, with a
  normalized-subject fallback for reply chains.
- Search / filter: free-text tokens plus folder, unread, flagged,
  attachment, sender and date-range filters. In the UI: search box
  plus All / Unread / Flagged chips.
- Compose drafts with autosave state (dirty flag, revision counter,
  idle-based autosave, "Autosaved locally" label), validation, and
  queue-to-Outbox. Reply / Forward prefill with quoted original.
- Rules / filters: conditions (from/to/subject/body contains, has
  attachment, is unread; all/any) to actions (move to folder/trash,
  mark read, flag, add label), with stop-processing.
- Local JSON store (`mailbox.json`) under the app data dir
  (`CRABBY_MAIL_DATA_DIR` override; `%APPDATA%\CrabbyMail` on
  Windows, `~/Library/Application Support/CrabbyMail` on macOS,
  `$XDG_DATA_HOME/crabby-mail` or `~/.local/share/crabby-mail` on
  Linux), saved atomically via temp-file rename. Passwords are
  never stored in it.
- Three-pane GUI: folder pane with unread pills and honest
  connection state, message list with avatars / unread dots / flag
  and attachment markers / thread badges, reading pane with
  actions, thread strip and attachment cards, compose dialog,
  keyboard navigation (Up/Down, Delete, Tab in compose, Ctrl+N,
  Ctrl+S).

## What is stubbed (honestly)

- **IMAP sync and SMTP sending are not implemented.**
  `sync_account` / `send_message` in the core always return
  `SyncError::NotImplemented`. The UI shows "Not connected" /
  "Demo data - local only", and composed mail queues in the Outbox
  labeled as queued — never as sent. No real account login exists.
- The seeded mailbox is labeled demo data (example/local
  addresses), persisted on first launch so local edits survive.
- HTML bodies are stored but not rendered; the reading pane shows
  plain text only (no remote content).
- Charset handling is UTF-8 lossy (plus Latin-1 encoded-words);
  full transcoding, IMAP folder mapping, OAuth, and credential
  vault integration are future work.
- Date labels in the core are UTC; local-timezone rendering is a
  platform-layer follow-up.

## Agent API

`src/agent.rs` is a semantic facade for agents/automation,
following the suite pattern: explicit permissions, confirmation
for control actions, and an audit entry for every control attempt
and sensitive read. Message bodies need their own `can_read_body`
grant (default off; snippets withheld and bodies unsearched
without it, reads always audited). Queueing a draft needs the
separate `can_send` grant and always explicit confirmation, and
still only queues to the Outbox labelled not-sent; `send_message`
always refuses until SMTP exists. There is no permanent-delete
verb (trash only), no move into Sent/Outbox (that would fake a
sent state), and no rules/account/sync verbs. Library facade
only, not a network service or MCP endpoint, until a suite agent
bus with caller authentication exists.

# Crabby Clipboard

Clipboard history with search, pins, kind detection and
sensitive-entry masking, on the Crabby suite's own UI
engine in pure Rust. Tier 3 companion app; manifest:
`apps/clipboard/app.toml` (schema: `docs/APP_MANIFEST.md`),
crate: `crates/crabby-clipboard`, binary/package id:
`crabby-clipboard`.

## What it does

- Explicit capture ("Capture now") or poll-while-open
  ("Watch"). There is no background watcher service, so
  copies made while the app is closed are not recorded.
- Kind detection (URL, email, path, colour, number, code,
  text), ranked search (`kind:url`, `#pin`, `"phrase"`,
  `-exclude`), pins kept past retention, and a
  preview-before-apply transform strip.
- Sensitive-looking entries are masked in the list, detail
  pane, insights and semantics tree, revealed only on
  demand (auto-hide after 30 s), never written to the
  store, and expired after 1 hour. Ordinary entries expire
  after 30 days unless pinned.
- Optional plain-text store (`--store PATH`), written
  atomically owner-only (0600 on Unix) with a last-good
  backup; load recovery itemises anything dropped.
- Insights overlay: kind breakdown, most copied, storage
  and retention, prune and confirmed clear-all.
- Chrome localized en/fr/de/es (`--locale` >
  `CRABBY_CLIPBOARD_LOCALE` > `CRABBY_LOCALE` > `LC_ALL` >
  `LANG`; an invalid or missing `--locale` value exits 2).
- Agent verbs behind permission/confirmation gates
  (`clipboard.list/get/add/delete/clear_unpinned/pin/
  clear_sensitive/stats/health`): sensitive content is
  masked in list/search, revealed only via an audited
  `get` with a separate host grant, refused on `add`, and
  never retained in undo tokens. Library facade only, not
  a network endpoint.

## Honest limits

- Secret detection is heuristic; it can miss a secret or
  mask an innocent entry. Masking is re-detected from the
  text, never trusted from a stored flag alone.
- The store and its backup are plain text. Sensitive
  entries are excluded, but the rest of the history is
  readable by anyone who can read the file.
- Real-OS clipboard interop and real screen-reader proof
  are still owed (see `docs/TESTING_BACKLOG.md`).
- Status messages, transform names and relative times
  stay English; native-speaker review of fr/de/es chrome
  is owed.
- Not yet released as a standalone download; no signing,
  store submission, file association or default-handler
  claim. No outreach or distribution work of any kind.

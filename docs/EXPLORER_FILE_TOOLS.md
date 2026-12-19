# Explorer file tools: split/join, secure erase, extended attributes, saved-search interop

Chief lane 1/5, branch `chief/explorer-next4` (off main `1c6aed50`).

## What landed

### Core: `crates/core/src/xattr.rs`
Native extended attributes, previously absent (tags lived only in
the sidecar library):

- Backend trait with a real OS backend — Linux `l*xattr`, macOS
  `*xattr` + `XATTR_NOFOLLOW`, direct FFI, symlinks never followed.
  Windows reports honest `Unsupported`: NTFS alternate data streams
  are not name/value xattrs.
- Snapshots with namespace classification, human decoding
  (text / bplist outline / hex), diffing, and copy/apply with
  per-attribute outcomes (metadata preservation on copy).
- Interop codecs: Finder tags (`_kMDItemUserTags` bplist with
  colors), FinderInfo color label, `kMDItemWhereFroms` provenance,
  Gatekeeper quarantine, freedesktop `user.xdg.tags`/`comment`,
  Samba `user.DOSATTRIB`, `user.checksum.sha256` stamp/verify.
- Minimal hostile-bounded bplist00 reader/writer.
- Policy: `security.*`/`system.*`/`trusted.*` read-only;
  quarantine removal needs explicit opt-in; name/value caps.
- Batch tag edits mirror Finder + xdg, tolerating a platform that
  refuses the foreign namespace (Linux kernel rejects
  `com.apple.*`; the xdg mirror still lands).

### Core: `crates/core/src/file_tools.rs`
- Split by size/count (`.001` numbering) with a
  `.crabby-split` hash manifest; cancelled splits clean up parts.
- Join discovers the set from any part/manifest, preflights
  gaps/mixed/truncated sets before writing, verifies part and
  whole-file hashes, writes via temp + rename, never overwrites
  silently.
- Secure erase: 1-pass random / DoD 3-pass / 7-pass presets,
  fsync per pass, read-back verification, truncate + random-rename
  + unlink + directory fsync. Refuses symlinks, multi-hardlink
  files (opt-in), non-recursive folders, and system paths. Every
  report carries the SSD/CoW honesty caveat.

### Core: `crates/core/src/saved_search.rs`
- Windows `.search-ms` (persistedQuery conditions + scope,
  UTF-16 aware) and `.library-ms` (locations, known-folder GUIDs,
  pinned/default-save) parse + write.
- macOS `.savedSearch` (XML plist and bplist) parse + write;
  `RawQuery` Spotlight predicates and `FXScopeArrayOfPaths`.
- AQS text (`kind:picture size:large datemodified:this week`)
  ⇄ core query translation. Untranslatable clauses are named in
  `unsupported`, never silently dropped.
- Bounded mini-XML/plist parsers (no DTD/entity expansion).

### App wiring
- Context menu → **File tools…** opens a tabbed dialog
  (Split / Join / Secure Erase / Attributes), keyboard
  Tab/1–4/Enter/Esc, two-step erase confirmation, theme-driven
  Light/Dark/Glass. Part/manifest selections open on Join.
- Double-clicking `.search-ms` / `.savedSearch` / `.library-ms`
  imports it as a collection and opens the search view, with an
  unsupported-clause count in the status bar when applicable.
- 24 new i18n keys × 7 languages; render scenes `file-tools` and
  `file-tools-attrs`; gallery shots in
  `screenshots/file-explorer/explorer-depth/file-tools-*.png`.

### Dialog worker wiring (chief/explorer-next5, off main `8381ff82`)
The named honest limit below is closed: no File Tools action runs
on the UI thread anymore.

- Every action — split, join, secure erase, SHA-256 stamp,
  verify, and write-tags — is an owned `FileToolsJob` executed on
  a named worker thread (`crabby-file-tools`), spawned from the
  dialog and polled beside `poll_properties` in the main loop.
- Progress flows through the core callbacks, throttled to 1%
  steps / 100 ms so fast jobs cannot flood the UI channel; the
  dialog draws a progress bar (accent, red for erase) with
  bytes-or-files, percent, elapsed and ETA, and an indeterminate
  sweeping segment when the total is unknown. The action button
  shows the percent; Close becomes Cancel.
- Cancellation is cooperative and honest per operation: Esc or
  Cancel sets the flag the core callback checks between chunks.
  Cancelled split/join clean up partial output; a cancelled erase
  leaves the current file present (partially overwritten) and the
  remaining files untouched, and says so; a cancelled stamp
  writes no stamp; cancelled tag batches report the remaining
  files as cancelled/untouched. Cancelled is never reported as
  success, and the listing reloads to match disk.
- While a job runs the dialog is modal to itself: tabs, chips,
  actions and outside clicks are inert and it cannot be closed or
  replaced out from under its worker. A panicking or dead worker
  still reports a typed failure instead of spinning forever.
- Core gained the missing progress/cancel surfaces:
  `sha256::hash_file_progress`, `xattr::stamp_checksum_progress`,
  `xattr::verify_checksum_progress` (typed `XattrError::Cancelled`,
  no verdict/stamp from a partial read) and
  `xattr::batch_edit_tags_progress` (one report per input path,
  remaining files reported cancelled). The original synchronous
  APIs delegate to them unchanged.
- 6 new i18n keys × 7 languages (progress time, cancelling,
  cancelled, worker failure); render scene `file-tools-running`;
  gallery shots `file-tools-running-*.png`.

## Honest limits
- Archive compress/extract still run synchronously (separate
  surface, `archive_ui.rs`); the File Tools dialog does not.
- Secure erase cannot guarantee block erasure on SSD/CoW —
  stated in the dialog and every report.
- Windows xattrs unsupported (see above); Finder-tag colors
  cannot be stored on Linux (kernel namespace), names mirror via
  `user.xdg.tags`.
- Saved-search scope folders are recorded on the collection;
  the global-search view evaluates over the whole index.

## Tests
- `cargo test -p crabby-core -j2 --lib -- xattr file_tools saved_search`
  — 32 tests (round-trips, hostile inputs, refusals, real Linux
  xattr round-trip), plus worker-wiring additions: hash progress/
  cancel, stamp/verify cancel writes nothing, batch-tag cancel
  reports remaining files untouched.
- `cargo test -p crabbyfiles -j2 -- i18n explorer_depth` — 14 tests,
  plus progress math, job cancel semantics, and an end-to-end
  worker split through the dialog (running-state input gating,
  poll-to-done, parts on disk).
- Headless renders verified visually in Light/Dark/Glass,
  including the `file-tools-running` progress state.

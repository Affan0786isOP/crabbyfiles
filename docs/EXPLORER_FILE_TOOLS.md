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

### Archive compress/extract worker wiring + details columns (chief/explorer-next6)
The last synchronous Explorer surface is closed, and the list
header gained real details columns.

- Compress (ZIP/TAR.GZ/7Z) and every extract path (session
  selected/all, extract-file, password retry) are owned
  `ArchiveJob`s on a named worker thread (`crabby-archive`)
  behind a modal progress dialog: bytes, percent, elapsed+ETA,
  indeterminate sweeping segment while finalizing/unknown,
  Esc/Cancel, input gating (keys/clicks/text/paste swallowed,
  second operation refused), typed panic/dead-worker failure,
  listing reload + selection on completion. The worker
  machinery is shared with File Tools (`JobWorker`/`spawn_job`/
  `draw_job_progress` in `explorer_depth.rs`); File Tools was
  refactored onto it.
- Core gained `ExtractProgress` + `ArchiveError::Cancelled
  { written }` and progress variants for every extractor
  (ZIP, TAR, TAR.GZ, 7z, RAR single/volume-set, ar/cpio/ISO
  containers, single-file wrappers). Cancellation is checked
  between entries; verify/decode and write passes each
  contribute half the reported bytes. Cancelled compress
  writes nothing (temp sibling + rename on success only, no
  partial temp left); cancelled extract leaves written files
  in place and reports the count — never success.
- Password flow is typed end to end: the job reports
  password-required before writing anything, the prompt is
  shown with the destination fixed, submitting starts a fresh
  job carrying the prompt, and a wrong password restores the
  prompt with its attempt count. The password is scrubbed in
  the worker after its one use.
- Details columns (core `detail_columns`): Name/Type/Size/
  Modified/Extension/Rating/Tags, right-click header
  choose-columns menu (checked items, Name locked on),
  separator drag-resize, size-to-fit, reset, per-folder
  persistence in the folder-view sidecar (`columns = ...`,
  old sidecars parse with defaults). Name flexes; header
  labels, row cells, sort zones, separators, and a11y focus
  rects/`sort:` action ids all read the one core span
  geometry, RTL mirrored. Extension is a real sort key
  (`SortKey::Extension`, serialized in sort specs);
  Rating/Tags are display-only (sidecar data the entry sorter
  cannot order by) and say so by having no sort affordance.
- 18 new i18n keys × 7 full languages + 5 partial; render
  scenes `archive-job` and `details-columns`; gallery shots
  in `screenshots/file-explorer/explorer-depth/`.

## Honest limits
- Opening an archive and opening one entry inside it still
  decode synchronously; compress/extract do not. A single
  huge entry, a solid 7z folder decode, and the final
  compression pass cannot be interrupted mid-entry —
  cancellation lands at the next entry boundary (the dialog
  says so).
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
- Archive/columns additions: core extract-progress cancel
  (ZIP/TAR/7z/single-file), detail-columns model/geometry,
  folder-view columns round-trip; app compress-cancel writes
  nothing, extract-selected cancel counts, worker
  compress/extract end-to-end with modal gating, password
  prompt retry flow through the worker, columns
  menu/drag/persist.
- Headless renders verified visually in Light/Dark/Glass,
  including the `file-tools-running` progress state.

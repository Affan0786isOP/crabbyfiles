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

## Honest limits
- Dialog actions run synchronously (like archive compress);
  very large split/erase will pause the window. Core APIs already
  take progress/cancel callbacks for a future worker wiring.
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
  xattr round-trip).
- `cargo test -p crabbyfiles -j2 -- i18n explorer_depth` — 14 tests.
- Headless renders verified visually in Light/Dark/Glass.

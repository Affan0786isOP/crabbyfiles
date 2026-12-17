# Crabby Archive

Standalone archive manager for the Crabby suite, on the Crabby UI
engine (own platform/render/text/theme crates, no frameworks, no
new dependencies). Container/codec work is reused read-only from
`crabby-core` by path dependency.

![Crabby Archive, light](../../../crabbyfiles-marketing/p1-archive/crabby-archive-light.png)

## What works (P1)

- Open/list: ZIP, TAR, TAR.GZ, gzip/xz/bzip2/zstd (single-file or
  tar-wrapping), 7z (copy/LZMA/LZMA2/deflate/bzip2/delta,
  AES-256-encrypted folders and headers via the password APIs), RAR5
  stored/compressed and RAR4 stored/LZSS-compressed entries (solid,
  PPMd and VM-filter RAR entries list only, named by
  `RarEntry::unsupported_reason` in the listing detail). Contents
  table with size, packed size, ratio, method, protection state.
  ZIP entries carry their central-directory DOS timestamp as
  `modified_unix` (UTC-naive, like other tools display) and the
  model can sort newest-first (`SortKey::ModifiedDesc`).
- Extract all / extract selected, with preflight path-slip
  protection: `..`, absolute paths, drive letters, and link entries
  abort the whole extraction before anything is written.
- Integrity test: fully decodes every entry (CRC checks inside
  core) and reports OK / FAILED / password-protected per archive.
- Create ZIP / TAR / TAR.GZ / 7Z from a drag-and-drop queue (folders
  walk recursively, symlinks skipped with a warning), with format
  and compression-level selection. Store really stores; Fast /
  Normal / Maximum currently map onto core's single deflate encoder
  (documented in `src/lib.rs`, not faked).
- Listing depth: 7z entries show the real coder chain (Copy /
  LZMA / LZMA2 / Delta+LZMA / Deflate+AES-256), exact packed size for
  non-solid folders, solid-folder marking with folder packed total
  (per-entry packed size is not stored in solid 7z and is never
  invented), CRC-32 and anti-item flags. RAR entries show method
  level (stored/fastest/.../best), RAR 5.0/7.0, host OS, solid and
  split-across-volumes state, link targets and CRC-32. The status
  bar summarises the listing (`listing_summary`).
- Structural probe (`src/probe.rs`, `probe_archive` / `ArchiveDoc::probe`,
  agent `probe` action): ZIP64 end-of-directory records (real entry
  counts/sizes past classic limits), multi-disk ZIP detection,
  split-volume naming (`.zip.001`, `.partN.rar`, legacy `.r00`,
  spanned `.z01`), TAR variant (v7/ustar/GNU/pax) with header
  checksums verified and truncation/sparse entries flagged, gzip
  member header (original name/comment/OS), and bounded
  central-directory encryption/AES/strong-encryption counts
  (unknown reported as unknown). Extraction refuses later split
  volumes and multi-disk members before writing anything.
- Listing health (`src/analysis.rs`): duplicate destinations,
  case-insensitive collisions, unsafe names, link/split/encrypted
  counts, largest entries, real packed savings (unknown packed
  sizes counted, never estimated) in a sidebar panel. Create
  preflight (same module, run by the writer too) refuses unsafe,
  duplicate, case-colliding, Windows-hostile (reserved device
  names, trailing dot/space) and file-is-parent entry names.
- Password-protected entries are detected (ZIP central-directory
  flag bit 0 / AES method, RAR5 encryption record, 7z AES coder in
  the folder chain) and flagged in the table. ZIP decryption is
  supported in the model (`*_with_password` APIs): traditional
  ZipCrypto, WinZip AES (AE-1/AE-2, AES-128/192/256,
  stored/deflate), and 7z AES-256 (chained coders, solid
  folders, encrypted headers via `open_*_with_password`), with
  wrong-password and tamper failures reported honestly. ZIP
  strong encryption and solid/malformed/pre-AES encrypted RAR
  entries are refused with the precise reason; RAR5 AES-256 /
  RAR4 AES-128 encrypted entries (stored or non-solid
  compressed, split volumes included) and encrypted headers
  decrypt through the `*_with_password` APIs. No
  encrypted-archive writer is offered, and the GUI has no
  password prompt yet.
- Listing controls: filter box (Ctrl+F), sort cycle (archive
  order / name / size / newest), bounded entry Preview (text
  with truncation note, binary as hex head, encrypted/link
  refusals surfaced), explicit extract overwrite mode
  (skip / replace / fail), Ctrl+click multi-select with
  extract-selected, arrow-key selection, per-row create-queue
  remove (removing the first of two same-name items promotes
  the duplicate back to Ready; queued symlinks are marked and
  never followed).
- Light / Dark / Glass themes, Windows-familiar toolbar + table +
  sidebar layout, drop an archive to open it, drop files to queue.
- Containment: open is size-capped (512 MiB) with a listed-entry
  cap; read/preview/test enforce the decompression-bomb budget
  before inflating; extraction decode-verifies every entry
  (CRC + decoded size vs listing) before writing anything, so a
  corrupt or size-lying entry leaves no partial tree (I/O errors
  mid-write are reported, not hidden); create-queue expansion is
  depth/item/byte capped with no-follow reads; a failed create
  write removes the truncated archive.

## Use

```sh
cargo run --manifest-path crates/crabby-archive/Cargo.toml -- [--theme light|dark|glass] [ARCHIVE]
```

Keys: `E` extract all, `T` test, `I` inspect, `P` preview,
Ctrl+F filter, arrows move selection, Esc closes dialogs/filter.
With no archive argument a clearly labeled sample archive is
shown. QA hooks: `CRABBY_ARCHIVE_DIALOG=preview|inspect`,
`CRABBY_ARCHIVE_FILTER=text`, `CRABBY_ARCHIVE_SORT=name|size|modified`.

## Honest caveats

- Workspace member (`crates/crabby-archive`); no dependencies
  beyond the Crabby engine crates.
- RAR writing, encrypted-archive writing, RAR decryption,
  assembling/extracting split archives (volumes are detected and
  refused honestly, not joined), ZIP64 listing/extraction in core
  (probed and reported here, still refused by the lister), and
  streaming create/extract for very large files are not
  implemented. Entries are held in memory.
- Verified: unit tests (ZIP/TAR/TAR.GZ round-trips, path-slip
  rejection with nothing written, encrypted-flag detection,
  corruption detection, drop-queue behavior) and headless
  screenshot QA (`CRABBY_ARCHIVE_DEMO=1
  CRABBY_ARCHIVE_RENDER=out.ppm`, light + dark). Not yet run on
  real Windows or a real Mac.

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern):
default read-only list/integrity; entry contents need a
separate `can_read_content` grant (size-capped, audited);
extract/create only inside a host-granted `allowed_root`,
with confirmation, and `Overwrite::Replace` needs a separate
`can_overwrite` grant. Extraction preflights path-slip,
link entries, duplicates, planted symlinks/junctions, and
the decompression-bomb budget before writing anything, and
writes through core's contained extraction; creating an
archive never overwrites an existing file. Library facade
only, not a network endpoint/MCP server, until a suite agent
bus with caller authentication exists.

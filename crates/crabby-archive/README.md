# Crabby Archive

Standalone archive manager for the Crabby suite, on the Crabby UI
engine (own platform/render/text/theme crates, no frameworks, no
new dependencies). Container/codec work is reused read-only from
`crabby-core` by path dependency.

![Crabby Archive, light](../../../crabbyfiles-marketing/p1-archive/crabby-archive-light.png)

## What works (P1)

- Open/list: ZIP, TAR, TAR.GZ, ar (.a; GNU/BSD names, thin
  archives refused by name), DEB (payload tree listed;
  control metadata and maintainer scripts shown in Inspect,
  scripts never executed, `_gpg*` signatures reported
  unverified), RPM (cpio payload listed; header SHA-1/SHA-256/
  size digests verified when present, OpenPGP/RSA/etc.
  signatures reported unverified), CAB (stored/MSZIP folders
  read, backslash names normalized; Quantum/LZX and
  continued-across-cabinets entries list only with the named
  refusal), LZ4 (single-file or tar-wrapping, like
  gzip/xz/bzip2/zstd), cpio (newc/070702-checksum/odc;
  hardlink/special entries named, links listed with target and
  refused on read/extract), ISO 9660 (Joliet preferred, Rock
  Ridge NM/PX, multi-extent merged; UDF-only refused),
  gzip/xz/bzip2/zstd (single-file or
  tar-wrapping), 7z (copy/LZMA/LZMA2/deflate/bzip2/delta,
  AES-256-encrypted folders and headers via the password APIs), RAR5
  stored/compressed and RAR4 stored/LZSS-compressed entries,
  solid chains, PPMd blocks and VM filters included (older
  pre-AES unpack versions and RAR 7.0 algorithm-1 entries list
  only, named by `RarEntry::unsupported_reason`). ZIP64
  archives list/read/extract, and split ZIP/7z volume sets
  (`.001` numeric, spanned `.z01`..`.zip`) opened from any
  volume join beside it, missing volumes named. Contents
  table with size, packed size, ratio, method, protection state.
  ZIP entries carry their central-directory DOS timestamp as
  `modified_unix` (UTC-naive, like other tools display) and the
  model can sort newest-first (`SortKey::ModifiedDesc`).
- Extract all / extract selected, with preflight path-slip
  protection: `..`, absolute paths, drive letters, and link entries
  abort the whole extraction before anything is written. Every
  link entry refuses — absolute, `..`-escaping, and internal
  targets alike (an internal link can chain out through another
  link or a planted symlink) — and the refusal names the kind
  (symlink/hardlink where the format stores it), the stored
  target, and its escape class; ZIP/7z symlink targets are entry
  contents and are honestly reported as not stored in the
  listing. A pre-existing symlink anywhere in a destination
  chain (chains and internal targets included), a hardlinked or
  non-regular (fifo/device/socket) destination file, and a
  non-directory existing parent likewise abort in preflight,
  before any earlier entry is written.
- Integrity test: fully decodes every entry (CRC checks inside
  core) and reports OK / FAILED / password-protected per archive.
- Create ZIP / TAR / TAR.GZ / TAR.XZ / TAR.BZ2 / 7Z from a drag-and-drop
  queue (TAR.XZ via core's own LZMA2/xz writer; Store emits
  uncompressed LZMA2 chunks inside a valid xz stream) (folders
  walk recursively, symlinks skipped with a warning), with format
  and compression-level selection. Store really stores; Fast /
  Normal / Maximum are real effort tiers (DEFLATE greedy /
  lazy+chain / lazy+deep-chain for ZIP/TAR.GZ, LZMA dictionary
  cap for 7z). ZIP writing emits ZIP64 when entry count, sizes
  or offsets saturate classic fields.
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
  counts, largest entries, nested-archive entries,
  extreme-ratio (>100x to >=10 MiB) and Windows-hostile names,
  real packed savings (unknown packed sizes counted, never
  estimated) in a sidebar panel. Create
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
  decrypt through the `*_with_password` APIs, and the GUI
  prompts (masked, retry/cancel, never persisted) when an
  operation needs one. Password paths are mutation/truncation
  swept in tests (`password_sweep`: every offset for the
  cheap-KDF formats, KDF-cost-strided for RAR; hostile KDF
  counts above the 7z/RAR5 caps refuse before hashing).
  No encrypted-archive writer is offered
  by policy: the legacy password schemes are
  decrypt-for-compatibility only.
- Convert / repack (Leap 3): the Convert button (key `C`,
  Alt+C) opens a modal dialog that repacks all entries or the
  current selection into ZIP / TAR / TAR.GZ / TAR.XZ /
  TAR.BZ2 / 7Z at
  the chosen level, written beside the source as
  `<stem>-converted.<ext>` (collision-suffixed, never
  overwriting anything, least of all the source). A
  listing-only preflight (`convert_plan`) names every refusal
  before anything is decoded: link entries, undecryptable or
  unknown encryption, unsafe/duplicate/case-colliding/
  Windows-hostile names, empty selection, and the in-memory
  caps. Entries are decode-verified (CRC + listed size),
  names/directories/mtimes carry over (permissions, ownership
  and comments do not), and the finished bytes are reopened
  and integrity-tested before success is reported.
  Password-protected entries prompt (masked, retry/cancel,
  never persisted) with an explicit warning, in the dialog and
  again in the prompt, that the new archive will NOT be
  encrypted; TAR.GZ at Store level is refused rather than
  mislabeled plain TAR. The agent facade exposes the same
  conversion as a confirmation-gated `convert` verb inside
  `allowed_root`, except encrypted entries refuse outright
  there — an agent never strips protection.
- Listing controls: filter box (Ctrl+F; plain substring, glob
  `*.txt`, `ext:txt`, `type:dir|file|link`, `size:>1mb` tokens,
  AND-combined), sort cycle (archive
  order / name / size / newest), bounded entry Preview (text
  with truncation note, binary as hex head, encrypted/link
  refusals surfaced), explicit extract overwrite mode
  (skip / replace / fail), Ctrl+click multi-select with
  extract-selected, arrow-key selection, per-row create-queue
  remove (removing the first of two same-name items promotes
  the duplicate back to Ready; queued symlinks are marked and
  never followed).
- En/Fr/De/Es chrome i18n (`--locale`/`CRABBY_ARCHIVE_LOCALE`/
  `LANG`; entry names/model errors verbatim). Standalone
  identity: `apps/archive/app.toml` (tier 1) with generated
  website/listing JSON; packaging prep only — unsigned, no
  default-handler claim, no distribution yet.
- Light / Dark / Glass themes, Windows-familiar toolbar + table +
  sidebar layout, drop an archive to open it, drop files to queue.
- Containment: open is size-capped (512 MiB) with a listed-entry
  cap; preview refuses entries declaring over 64 MiB (named
  limit, extract instead) rather than decoding them into RAM;
  listing health, read, preview, integrity test, extraction,
  and convert all enforce the same decompression-bomb budget
  before inflating (100,000 entries, 10 GiB unpacked, 100:1
  ratio with entries at/below 16 MiB exempt — so an entry the
  listing flags extreme-ratio is exactly one extraction
  refuses, and a previewable 64 MiB entry can still be
  ratio-refused and says so; agent content reads cap at
  1 MiB, create/convert in-memory totals at 512 MiB, each
  named where it applies); extraction decode-verifies every entry
  (CRC + decoded size vs listing) before writing anything, so a
  corrupt or size-lying entry leaves no partial tree (I/O errors
  mid-write are reported, not hidden); create-queue expansion is
  depth/item/byte capped with no-follow reads; a failed create
  write removes the truncated archive.

## Use

```sh
cargo run --manifest-path crates/crabby-archive/Cargo.toml -- [--theme light|dark|glass] [--locale en|fr|de|es] [ARCHIVE]
```

Keys: `E` extract all, `T` test, `I` inspect, `P` preview,
`C` convert, `D` edit (rename/delete/add),
Ctrl+F filter (text / `*.txt` / `ext:` / `type:` / `size:`),
arrows move selection, Esc closes dialogs/filter.
Create format/level, sort, overwrite mode and recent archives
persist in `~/.config/crabby/archive.conf`
(`CRABBY_ARCHIVE_PREFS` overrides, empty disables).
With no archive argument a clearly labeled sample archive is
shown. QA hooks: `CRABBY_ARCHIVE_DIALOG=preview|inspect|convert|edit`,
`CRABBY_ARCHIVE_FILTER=text`, `CRABBY_ARCHIVE_SORT=name|size|modified`.

## Honest caveats

- Workspace member (`crates/crabby-archive`); no dependencies
  beyond the Crabby engine crates.
- Convert/edit carry names, directory entries and mtimes
  only: permissions/ownership/comments/encryption do not
  survive a repack, and duplicate-named or link entries
  refuse the whole operation (named, never dropped/renamed).
  Editing (Swoop-D) is rename/delete/add/replace into a new
  verified `<stem>-edited.<ext>` archive (directory
  rename/delete take their subtree; listing-only plan names
  every refusal first; kept entries decode-verified; output
  reopened and integrity-tested) — never an in-place
  rewrite, so the original stays intact as the undo. GUI:
  Edit button / key `D` dialog (rename field, delete
  selected, add queued files, password prompt with the
  not-encrypted warning). Agent: confirmation-gated `edit`
  verb inside `allowed_root` with path-confined add/replace
  sources; encrypted kept entries refuse there.
- RAR writing and encrypted-archive writing are not offered
  (proprietary format / legacy-cipher policy). ar/cpio/ISO,
  DEB/RPM/CAB packages and LZ4 streams are read-only (no
  TAR.ZST/TAR.LZ4 writer either — core has no zstd/LZ4
  encoder, and a stored-blocks-only stream under a
  compression level would mislabel the effort); CAB
  Quantum/LZX folders list only. Package signatures are
  never verified (no keyring) and maintainer scripts are
  never executed; the xz writer is a greedy LZMA2 encoder (correct,
  ratios trail liblzma/7-Zip). Pre-AES RAR4
  unpack versions 15/20/26 and RAR 7.0 algorithm-version-1
  entries list only. Streaming create/extract for very large
  files is not implemented; entries are held in memory under
  the documented caps. Real WinRAR/7-Zip-binary interop is
  still unproven (py7zr/libarchive/Info-ZIP/python proven).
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
extract/create/convert only inside a host-granted `allowed_root`
(package metadata via the read-only `package_info` verb),
with confirmation, and `Overwrite::Replace` needs a separate
`can_overwrite` grant. Extraction preflights path-slip,
link entries, duplicates, planted symlinks/junctions, and
the decompression-bomb budget before writing anything, and
writes through core's contained extraction; creating or
converting an archive never overwrites an existing file, and
agent convert refuses password-protected entries instead of
stripping their encryption. Library facade
only, not a network endpoint/MCP server, until a suite agent
bus with caller authentication exists.

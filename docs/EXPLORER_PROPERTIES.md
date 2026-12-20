# Explorer Properties service (`crates/core/src/properties.rs`)

The writable half of Explorer's Properties dialog. Read-only
metadata extraction already lived in `preview.rs`; this module
adds everything the General/Details tabs need to *change* things,
plus the snapshots those tabs render. Pure `std`, no new
dependencies, no telemetry.

## Snapshots (General tab)

- `properties_for` / `properties_for_with_options`: name, kind,
  location, extension, size (bounded recursive folder totals with
  file/folder/link counts and an honest `truncated` flag),
  size-on-disk, created/modified/accessed, read-only/hidden,
  symlink target + broken flag, and on Unix mode (numeric +
  symbolic), owner uid/gid, hard-link count, inode/device.
  Platform fields are `None` where the OS does not expose them.
- `selection_properties`: multi-selection aggregate — counts,
  total bytes/on-disk, deepest common parent, read-only/hidden
  counts, tri-state mode aggregate (from `permissions`), modified
  range, extension histogram.
- `format_properties_text` / `format_selection_text`: plain-text
  rendering for the details pane and "copy properties".

## Attributes editor

`apply_attribute_edits(paths, AttributeEdit)` applies read-only,
modified/accessed timestamps, and Unix mode to a batch with a
per-item report; before-values are captured for
`undo_attribute_edits`. Symlink targets are refused (editing
through a link would silently change another file), invalid mode
bits are rejected, and nothing is chmodded behind the user's back
to force a write.

## Embedded-metadata editors (Details tab)

`read_tags` / `edit_tags` / `batch_edit_tags` over eight fields
(Title, Artist, Album, Year, Track, Genre, Composer, Comment),
dispatched by magic bytes:

| Format | Native keys | Preservation |
| --- | --- | --- |
| ID3v2.3 / v2.4 (+ bare MP3) | TIT2/TPE1/TALB/TYER+TDRC/TRCK/TCON/TCOM/COMM | Unknown frames byte-exact; v2.3 stays v2.3 (UTF-16 text), v2.4 UTF-8; tag created for bare frame streams |
| FLAC | Vorbis TITLE/ARTIST/ALBUM/DATE/TRACKNUMBER/GENRE/COMPOSER/COMMENT | Unknown keys, vendor, all other blocks and audio frames preserved; padding rebuilt to keep file size stable when it fits |
| PNG | iTXt Title/Author/Album/Creation Time/Track/Genre/Composer/Comment (reads tEXt/zTXt too) | CRC-validated chunk walk; IDAT untouched; bad CRC refuses the rewrite |
| JPEG | COM comment only | Scan data verbatim; other fields refused honestly |

Rewrites are atomic (temp file in the same folder, same
permissions, fsync, rename), can preserve the modification time
(`TagEditOptions::preserve_modified`), refuse read-only files and
files over `MAX_TAG_EDIT_BYTES` (1 GiB), and validate values
(non-empty, bounded, no control characters, year/track shapes).

`strip_metadata` is the "remove properties and personal
information" action: EXIF/XMP (`APP1`, PNG `eXIf`), comments, or
all embedded tags (whole ID3 tag, whole Vorbis comment block
including unknown keys, PNG text chunks, JPEG APP1/APP2/APP13/COM),
reporting exactly what was removed.

## Honest gaps

- PDF info-dictionary editing is not implemented (needs an
  incremental-update writer to avoid corrupting xrefs); PDF
  metadata stays read-only via `preview`.
- JPEG fields beyond Comment are read-only (EXIF writing is a
  separate surface); stripping is supported.
- ID3v2.2 and tags using unsynchronisation/extended
  header/footer are refused rather than rewritten.
- GUI wiring (Properties dialog tabs calling these APIs) is owed
  in the app crate; this bundle is the core service + tests.

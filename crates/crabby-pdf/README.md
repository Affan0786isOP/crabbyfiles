# Crabby PDF

PDF reader / editor-lite for the Crabby suite, on the CrabbyFiles
engine: own platform/render/text/ui crates, pure Rust, no C, no
frameworks, no webview. Page rendering reuses `render::PdfDocument`
read-only (xref streams, object streams, filters, fonts).

Crabby PDF opens, searches, annotates, fills forms in, signs,
organizes pages and prints PDFs with Crabby's own pure-Rust engine. It handles
encrypted and linearized files, optional-content layers,
embedded attachments (including inline filespecs) and
AcroForms, with keyboard/screen-reader semantics and
en/fr/de/es chrome. Editor-lite by design.

Workspace member (`crates/crabby-pdf`); no dependencies beyond
the Crabby engine crates.

## Run

```sh
cargo run -- [file.pdf] [--theme light|dark|glass] [--locale en|fr|de|es]
```

No file opens a generated 3-page sample document (real PDF bytes
through the same open/render/search path). Drag and drop a PDF onto
the window to open it; **Open** lists recent files with last-read
page.

Keys: PageUp/PageDown/arrows navigate, Ctrl+F search (Aa case /
W whole-word toggles in the search bar), Ctrl+plus / minus / 0
zoom, Ctrl+P print setup, Ctrl+S save annotations, Ctrl+B bake,
Ctrl+E organize pages,
Ctrl+Z / Ctrl+Y annotation undo/redo, R rotate view, Esc close
dialog/search. The sidebar **Document tools** card wires Forms,
Files (embedded attachments), Export text, Notes .md, Rotate,
Undo and Redo.

QA hooks: `CRABBY_PDF_RENDER=/path/out.ppm` renders headless and
exits, `CRABBY_PDF_DEMO=1` seeds annotations, fills the sample
form and opens search, `CRABBY_PDF_DIALOG=forms|print|open`,
`CRABBY_PDF_THEME=light|dark|glass`, `CRABBY_PDF_PAGE=n`,
`CRABBY_PDF_SAMPLE=objstm|hybrid|encrypted|linearized|layers|
context|attachments|links` opens the object-stream/xref-stream,
hybrid-reference, owner-restricted encrypted, linearized,
layered, context-managed-layers, embedded-attachments, or
navigation (page labels/links/properties) sample instead
of the plain one; `CRABBY_PDF_RENDER_STATE=links|properties`
shows those states;
`CRABBY_PDF_RENDER_STATE=attachments` opens the Files dialog;
`CRABBY_PDF_RENDER_STATE=organize` opens the page organizer
with a demo plan (last page first, blank inserted, page 1
rotated in-file).

## What works (P1)

- Open model: file / bytes / sample, Info title+author, page count,
  sizes, thumbnails, summary. Encrypted PDFs (Standard handler
  R2-R6, RC4/AES-128/AES-256) decrypt in memory on open —
  empty/user/owner password, status line shows the cipher —
  hybrid-reference files (classic table + `/XRefStm` stream,
  stream entries winning inside the revision) and linearized
  files merge their sections — the linearization dictionary
  (`/L`/`/H`/`/O`/`/E`/`/N`/`/T`) is validated with honest
  warnings for stale dictionaries, the hint stream is decoded
  (page offset + shared object tables, overflow stream
  appended) and cross-validated against the xref with named
  warnings for placeholder/corrupt tables, and a section the
  xref chain never reaches is recovered through it;
  corrupt files surface honest errors.
- Navigation: prev/next/first/last, typed page numbers, outline
  jumps, thumbnail sidebar, recent files reopen at last page.
- Zoom: fit page, fit width, actual size, Acrobat-style ladder,
  Ctrl+wheel, scroll clamping, view rotation (image + annotation
  rects rotate together).
- Outline/bookmarks sidebar: page numbers, depth indent,
  collapse/expand tree (chevron click, Left/Right), keyboard
  traversal (Up/Down, Enter jumps to destination) and
  TreeItem semantics naming level/state/page.
- Layers (optional content, ISO 32000 §8.11): `/Order` display
  tree with collapsible headings, session toggles (locked and
  intent-exempt groups refuse honestly), alternate `/Configs`
  selection with `/Creator` disambiguation, and `/AS` usage
  applications for View/Print/Export plus Zoom, Language and
  User categories. The Language/User context rows accept
  free-text entry (any locale tag such as `fr-CA`, any
  `Ind:`/`Title:`/`Org:` identity; Tab cycles the document's
  own choices as suggestions, invalid input is rejected with
  the reason shown), not only the values the document names.
  The Language context defaults to the detected OS locale
  (POSIX `LC_ALL`/`LANGUAGE`/`LC_MESSAGES`/`LANG`, shown as
  e.g. `fr-CA (OS)` in the panel) until the reader enters a
  locale by hand; a hand-entered locale (including clearing
  to document default) wins over detection and carries
  across documents in the session.
- Text search: find all, next/prev with wrap, case/whole-word
  options in the model, snippets, status count, and on-page
  match rectangles (all matches pale, current match strong;
  positions are proportional within the extraction run, so a
  rectangle can be off by a glyph or two, and a match split
  across runs gets no rectangle). Extraction
  applies each font's `/ToUnicode` CMap (bfchar/bfrange,
  codespaces, ligature/surrogate destinations), so CID-keyed
  subset fonts search as real Unicode; simple fonts without
  `/ToUnicode` extract through their `/Encoding` (WinAnsi
  base plus `/Differences` glyph names, incl. `uniXXXX`/
  `uXXXXX` and `.suffix` variants); font resources resolve
  inline/referenced and inherit from page-tree parents.
  Content, Form XObject, xref/object and embedded-file
  streams decode Flate/LZW/ASCIIHex/ASCII85/RunLength
  filter chains with per-stage `/DecodeParms` (predictors
  after Flate/LZW).
- Embedded files: catalog `/Names /EmbeddedFiles` name tree
  (nested `/Kids` included) lists attachments with description,
  MIME type and size in the Files dialog; saving writes a copy
  next to the PDF under a filesystem-safe name and never
  overwrites (numeric suffix instead). EF streams decode
  Flate/LZW/ASCIIHex/ASCII85/RunLength filter chains;
  image-only filters (DCT/JPX/CCITT/JBIG2) and oversize files
  are named per-file, not faked. Poppler
  `pdfdetach` agrees on the committed fixture.
- Annotations: highlight/underline/strikeout/free-text by
  dragging (Notes-tab tool row or Ctrl+H/U/K/T; free text opens
  the editor dialog), sticky notes with editor dialog, sidebar
  list, page+rect in PDF points, persisted to a human-readable
  sidecar (`report.pdf.crabby.json`) next to the PDF. Author
  and resolved review state and markdown export in the model;
  bake/import round-trips all kinds as real /Annots.
- Print setup model: paper, orientation, copies, page ranges
  (`1-3,5`, reversed ranges), odd/even subsets, reverse order,
  collated/grouped copies, booklet imposition, N-up, fit/actual
  scale, color, duplex, full sheet-side job plan, validation.
- Forms (`src/forms.rs` + Document tools > Forms dialog):
  AcroForm parsing (text/button/choice/signature, flags, options,
  widgets+pages, hierarchy), validated filling in the GUI (type
  to edit, click toggles checkboxes and cycles choices, Tab
  moves between fields, password fields masked, required-empty
  warning), XFDF export from the dialog, FDF export and XFDF
  import in the model, and **Save filled**: values written
  back into `<name>.filled.pdf` as an incremental update with
  regenerated `/AP` appearances (text/choice drawn, checkbox
  on/off states + `/AS`, `/NeedAppearances false`, original
  untouched; poppler-verified fixture
  `tests/fixtures/crabby-filled.pdf`). The generated sample
  carries a 3-field form so this works on first run. XFA
  detected, not filled; push buttons and signatures are
  shown, never executed/signed or written.
- Exports: plain text with page markers (unextractable pages
  marked, not silently blank) and annotation markdown, written
  atomically next to the PDF (a planted symlink at the export
  path is replaced, never followed). Annotation undo/redo
  (Ctrl+Z / Ctrl+Y) covers highlight/note add, edit and delete.
- Containment: opening is size-capped (256 MiB, regular-file
  bounded read; FIFO/device paths refused) so a planted
  multi-GB file cannot OOM or hang the app before parsing —
  the same bounded read guards merge/split inputs (GUI and
  `--merge`/`--split` CLI, whose outputs are atomic
  no-clobber writes, preflighted so a split never lands
  partially); CLI arguments are strict (unknown flags,
  missing/invalid values and extra files are usage errors,
  `--` opens a dash-named file); trailer entries
  (`/Encrypt`/`/Root`/`/Size`/`/Info`/`/ID`) and the
  incremental `/Prev` target are read from the actual xref
  chain, never from same-named tokens in page content, and
  `/Encrypt null` means unencrypted while a hex-escaped
  `/Encry#70t` still counts as encrypted, and a planted
  duplicate `/Encrypt null` never masks a real entry;
  sidecar/recent reads and JSON nesting are capped;
  bake/export temp files are `create_new` under unpredictable
  names, and attachment save-out is no-clobber by construction
  (hard-link into place, suffix retry — no check-then-write
  race). Leap-4 (shared/security) added aggregate budgets on
  top of the per-stream caps — object-stream expansion,
  extracted text, xref entries, form fields, annotation
  text, agent audit entries — checked arithmetic on every
  producer-controlled count/offset, cycle guards on the
  AcroForm field tree, and a deterministic truncation/
  mutation sweep (`tests/hostile_input.rs`) over every sample
  PDF and parser entry point. A seeded corpus suite
  (`tests/corpus_depth.rs`) adds semantic invariants over
  generated/mutated documents: page-tree `/Count` and leaf
  `/Type` must agree before a scan calls itself complete,
  `#xx`-escaped dictionary keys and type names are the same
  names everywhere (including signature detection, so an
  escaped `/Byte#52ange` cannot slip a signed file past
  merge/organize), present-but-invalid xref-stream
  `/Index`/`/Size` and indirect stream `/Filter` are errors
  rather than silent defaults, and content/CMap operand,
  token, run, and decoded-text floods are capped. Depth
  round 3 adds XFDF spelling/entity/CDATA handling (a
  value-less or commented-out field never applies, overlong
  names cannot truncate onto a prefix field), embedded-file
  name-tree truncation reported instead of claimed complete
  (pairs capped during the walk, metadata strings capped),
  object-stream `/N` refused past the contained-object
  budget before allocation, overlapping xref subsections
  refused as corrupt, form array/ref/string materialisation
  capped during parsing, linear multiline appearance
  wrapping, and a signature-scan work budget so planted
  `/ByteRange` tokens cannot force quadratic window scans
  (the remainder is reported unverified). The password prompt localizes
  fully (en/fr/de/es, accessible name included).
- Layout extraction (`src/extract.rs`): positioned text runs
  (Tm/Td/Tf/Tc/Tw/Tz/TJ) grouped into lines/words in reading
  order, paragraph gaps, dehyphenation.
- Navigation depth (Leap-2): `/PageLabels` ranges
  (decimal/roman/alpha/prefix, e.g. front matter i, ii then
  1, 2) drive the toolbar, outline, thumbnails, export
  markers and semantics; named destinations resolve from
  the `/Names /Dests` name tree and legacy `/Dests` dict
  (outline items and links written as names work); link
  annotations are drawn on the page, are Link-role Tab
  stops, internal targets navigate, and URI/remote/script
  targets are reported in the status line — never opened
  or executed automatically.
- Document properties (Document tools > Properties or
  Ctrl+I): every Info field, catalog `/Lang`/`/PageMode`,
  page-label range, link/destination counts, encryption,
  and the XMP packet shown under its own heading so
  producer claims keep their provenance.
- Page organization (Leap-3, Document tools > Organize or
  Ctrl+E): reorder, delete, duplicate, rotate-in-file
  (`/Rotate`, not just the view), insert blank pages and
  extract a subset, saved as `<name>.organized.pdf` via an
  incremental update (original bytes are a strict prefix,
  never modified) with a flattened page tree; inherited
  `/MediaBox`/`/CropBox`/`/Resources`/`/Rotate` are
  materialized onto each page first. Annotations are
  remapped into the copy's sidecar (dropped count reported).
  Encrypted and signed documents are refused loudly.
- Reading state persistence: recent files restore page,
  zoom, view rotation and sidebar tab per document
  (backward-compatible JSON).
- Light / Dark / Glass themes (navy/crab/paper brand), opaque
  dialogs in every theme.

## Honest limits

- Hardening caps: embedded files 64 MiB each / 128 MiB
  aggregate retained, content-stream decode 64 MiB,
  object-stream expansion 128 MiB decoded / 1M contained
  objects aggregate, extracted text 128 MiB aggregate,
  xref entries 4M per chain, search hits/rects 10,000
  (truncation signalled), scanned pages 100,000 (honest
  `scan.error`, as are page-tree cycles/missing nodes/depth
  past 32), ToUnicode codespaces 1,024, sidecar JSON 2M
  values with strict grammar (duplicate keys, raw control
  characters and lone surrogates refused), XFDF values past
  the caps skipped rather than truncated-and-applied,
  signature verification past 64 signatures reported
  unverified rather than dropped, annotations 10,000 items / 1,000 rects /
  16,384 text chars each with finite geometry, form fields
  10,000 (depth 32, cycles refused), signatures verified
  64 per document, agent audit 4,096 entries (drops counted
  and reported). Past a cap the reader degrades honestly
  (scan error / refusal), never silently. A corrupt
  annotations sidecar is backed up byte-identical
  (`.corrupt-<unix>`) before overwrite; atomic writes are
  0600 on Unix. The mutation sweep is deterministic and
  sample-based, not a coverage-guided fuzz run — that, an
  Acrobat corpus, and a real screen-reader pass remain owed.

- Outline/metadata/text/form scanning resolves xref tables and
  xref streams (`/W`, entry types 0/1/2, `/Index`, `/Prev`,
  hybrid `/XRefStm`) plus object streams (PNG/TIFF
  predictors), so compressed catalog/outline/page/form objects
  are visible to search, forms, bake and signing. Corrupt
  xref/object streams surface an honest scan error
  instead of a fake empty outline/form. Stream filters
  decoded everywhere: Flate/LZW/ASCIIHex/ASCII85/RunLength
  chains; image-only filters (DCT/JPX/CCITT/JBIG2) in
  text/object streams are an error, not a silent skip.
- Fonts without a ToUnicode CMap extract via `/Encoding`
  (WinAnsi base + `/Differences`); a non-WinAnsi named base
  without Differences still falls back to WinAnsi-ish byte
  decoding (approximate), since exact MacRoman/Standard/
  PDFDoc tables are not carried.
  Text inside Form XObjects (`Do`) is extracted recursively
  (depth/byte capped, resource shadowing honoured).
- Annotations live in the sidecar while editing; Bake writes a
  new annotated copy, the original PDF is never rewritten in place
  yet (model is shaped for baking real `/Annots` later).
- Print is a validated setup model; OS spooler output (GDI/CUPS/
  macOS) is a later platform slice.
- Layer visibility is cross-checked against Poppler 24.02
  on committed fixtures (`tests/fixtures/crabby-layers*.pdf`):
  BaseState/ON/OFF agrees; Poppler ignores `/Intent` and
  does not evaluate Zoom/Language/User `/AS` in `pdftotext`,
  where Crabby follows ISO 32000. Acrobat is not available
  on the QA VM, so no Acrobat layers result is claimed.
- Page organization drops `/PageLabels` (index-keyed ranges
  would lie after a reorder; warned), and outline entries,
  named destinations, links and form widgets that pointed at
  removed pages stay in the file but no longer resolve.
  Duplicated pages share annotation objects with their
  source. Merging pages from another document is not
  implemented. The plan itself is session state; only the
  saved copy persists.
- No text editing. Form write-back appearances honour the
  document `/DA` font size and colour (inherited AcroForm →
  field → widget), `/Q` alignment and comb-field cells, and
  clear `/NeedAppearances` for both referenced and inline
  AcroForm dicts; the DA font name itself is still
  substituted with Helvetica.
  Signatures are Ed25519 detached CMS (RFC 8419): real and
  independently verifiable, but readers without RFC 8419
  support (poppler/NSS and OpenSSL 3.0 on the QA VM) parse
  the field/ranges yet cannot validate the CMS. An
  ECDSA/RSA path needs a new audited dependency (`p256` is
  in-tree for ECDH only). See `tests/fixtures/README.md`.

## Layout

- `src/document.rs` — open model over `render::PdfDocument`
- `src/scan.rs` — outline/metadata/text scan (scope above)
- `src/cmap.rs` — ToUnicode CMap parser/decoder (entry-capped)
- `src/view.rs` — navigation, zoom/fit, rotation
- `src/pages.rs` — page plan + incremental-update writer
- `src/search.rs`, `src/annotations.rs`, `src/recent.rs`,
  `src/print.rs` — feature models, all unit-tested
- `src/sample.rs` — generated sample PDFs (plain + object-stream)
- `src/outline_nav.rs` — outline breadcrumb/section spans/progress,
  next/prev section, outline search, collapse visibility, search-hit
  grouping by page and snippet highlight segments (results list
  only; on-page glyph rects still need render-crate positions)
- `src/json.rs` — own minimal JSON for sidecars (no new deps)
- `src/main.rs` — GUI on platform/render/text/ui

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern):
default read-only metadata; extracted text/search needs a
separate `can_read_text` grant and is audited (never logging
the query, text, or note contents); annotation control with
confirmation for delete/clear/save; attachment metadata is
read-only, attachment bytes need `can_read_text` and are
audited by index/size only. Leap-2 verbs: `properties`,
`list_links`, `follow_link` (internal only; external
refused + audited), `goto_label`; Leap-3 verbs:
`list_pages` (labels/sizes) and `organize_pages`
(confirmation-gated; writes only to the host-configured
output path from host-supplied source bytes, audited by
counts, remapped annotation sidecar included); the bus
adapter in
`crates/crabby-agent` mirrors them. A host-reported
unreadable sidecar is backed up before
`save_annotations` writes, never clobbered. The PDF itself is never
written — the only write is the host-configured annotation
sidecar, saved atomically. Library facade only, not a network
endpoint/MCP server, until a suite agent bus with caller
authentication exists.

## Annotation editing + bake-in

Annotations support move, recolor, quote edit, duplicate and
snapshot undo/redo (`EditHistory`). **Bake** (toolbar / Ctrl+B)
writes annotations into `<name>.annotated.pdf` as real
`/Highlight` + `/Underline` + `/StrikeOut` + `/FreeText` + `/Text`
/Annots via a PDF incremental update
(original bytes preserved as a prefix, never overwritten).
Existing /Annots from other tools import back into the editable
model; `BakeMode::ReplaceExisting` makes that a true edit
round-trip. Baking/signing into an encrypted original is
refused loudly (decryption is read-only, in memory). See
`src/bake.rs` and `src/decrypt.rs`.

Crabby-written updates are checked against third-party
readers (poppler/Ghostscript/LibreOffice) and third-party
producer files against Crabby; fixtures, provenance,
passwords and the repeatable external check script live in
`tests/fixtures/` (`README.md` + `check-third-party.sh`).
That check (2026-12-17) fixed the bake trailer dropping
`/Info`/`/ID`, missing annotation `/AP` appearance
streams, and a malformed signature `/M` date. An
Acrobat/qpdf producer corpus (AES-256 R6, linearized,
hybrid) is still owed: no tool on the QA VM can produce
those (Ghostscript pdfwrite encryption is R2/R3 only,
LibreOffice writes R3).

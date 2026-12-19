# crabby-pdf test fixtures: provenance

Every fixture here is either produced by a third-party tool
(producer corpus: Crabby must read what others write) or
written by Crabby itself and checked by third-party readers
(Crabby-written updates: others must read what Crabby
writes). `check-third-party.sh` in this directory re-runs
the external checks where poppler/Ghostscript exist and
skips honestly where they do not; it is not part of
`cargo test` (CI images are not required to carry those
tools). In-repo assertions over the same files live in
`../third_party_fixtures.rs` and the `decrypt`/`document`
unit tests.

Passwords below are fixture-only test values, not secrets.

## Third-party producer corpus (inbound)

- `gs-r3-128-empty-user.pdf`, `gs-r2-40-user.pdf` —
  Ghostscript 10.02.1 `pdfwrite`, Standard handler R3
  RC4-128 (empty user password) and R2 RC4-40 (user
  `userpw`, owner `ownerpw` for both). Indirect stream
  `/Length` objects, plaintext XMP metadata.
- `libreoffice-producer.pdf` — LibreOffice 24.2.7.2 Writer
  export (PDF 1.7, tagged, subset TrueType + ToUnicode,
  outline, link annotation, structure tree), from an ODT
  via `soffice --headless --convert-to pdf:writer_pdf_Export`.
- `libreoffice-encrypted-r3.pdf` — LibreOffice 24.2.7.2
  Writer/Web export of a one-page HTML document with
  `EncryptFile`, user password `crabby-user`, owner
  password `crabby-owner`, restricted permissions (print /
  copy / change / addNotes all denied). Standard handler
  R3 RC4-128 (`/V 2 /Length 128 /R 3`); poppler 24.02
  `pdfinfo -upw crabby-user` reports exactly that, and a
  wrong password is refused. Added 2026-12-17: the first
  encrypted fixture from a producer other than Ghostscript.

- `qpdf-linearized.pdf`, `qpdf-aes256-r6.pdf`,
  `qpdf-objstm.pdf`, `qpdf-linearized-aes256.pdf` — the
  LibreOffice producer fixture rewritten by pikepdf 10.18.4 /
  libqpdf 12.4.2 (fixture tool only, venv outside the repo;
  landed PR #41): `save(linearize=True,
  deterministic_id=True)`, AES-256 R6 encryption (user
  `crabby-user`, owner `crabby-owner`),
  `ObjectStreamMode.generate`, and linearized+R6. None of
  them is a hybrid-reference file (no `/XRefStm` in any
  committed fixture — verified by grep).

Still owed: an Acrobat-produced corpus and a true
hybrid-reference producer file. There is no Acrobat on the
QA VM, and no producer available here writes hybrid
`/XRefStm` files (Ghostscript/LibreOffice write classic
tables, qpdf writes xref streams or tables, not hybrid
companions), so neither can be generated honestly here;
faking producer provenance is not an option. Hybrid
handling is validated against the in-tree synthetic
fixtures instead (`sample::hybrid_sample_pdf` — canonical
disjoint table/stream split, catalog/pages/Info in an
object stream — and `hybrid_conflicting_sample_pdf` —
stream-wins precedence conflicts), generated in code by
`build_hybrid` in `crates/crabby-pdf/src/sample.rs`.
Poppler (`pdfinfo`/`pdftotext`, re-checked 2026-12-17)
reads the canonical synthetic hybrid cleanly (title, 2
pages, text) but refuses the conflicting and
corrupt-`/XRefStm` variants; Crabby resolves the
conflicting variant by the ISO 32000 §7.5.8.4 stream-wins
rule and recovers the corrupt-pointer variants with the
defect reported in the scan error (see the
`hybrid_corrupt_*` tests in `scan`/`decrypt`/`document`
and `render`). That recovery is Crabby behaviour pinned
by tests, not producer interop proof.

## Optional-content (layers) cross-check fixtures

- `crabby-attachments.pdf` — `sample::attachments_sample_pdf()`
  output: two embedded files (`notes.txt` FlateDecode,
  `data.csv` raw, one nested in a name-tree `/Kids` subtree).
  Poppler `pdfdetach -list` agrees (2 files) and
  `pdfdetach -saveall` extracts byte-identical contents.
- `crabby-layers.pdf`, `crabby-layers-context.pdf` — the
  generated layered and context-managed-layers samples
  (`sample::layered_sample_pdf` /
  `sample::context_sample_pdf`), committed byte-for-byte; an
  in-repo test asserts the fixture bytes still equal the
  generators, so the external results below cannot drift
  away from the files. Checked 2026-12-17 with poppler
  24.02 (`pdfinfo` / `pdftotext` / `pdftoppm`, re-runnable
  via `check-third-party.sh`):

  | Group | Crabby (default context) | Poppler 24.02 `pdftotext` |
  | --- | --- | --- |
  | Base artwork, Annotations, Locked frame (`/ON`) | visible | visible |
  | Draft watermark (`/OFF`) | hidden | hidden |
  | Print marks (`/OFF`, `/Intent /Design`) | visible on screen (intent-exempt) | hidden (intent ignored) |
  | Zoom detail (`/AS` Zoom 150%-400%) | hidden at 100%, visible in range | visible (Zoom `/AS` not evaluated) |
  | French text (`/AS` Language `fr`, not preferred) | hidden by default, visible for `fr`/`fr-CA` | visible (Language `/AS` not evaluated) |
  | Reviewer notes (`/AS` User `Ind` Ada/Grace) | hidden with no identity, visible for a named individual | visible (User `/AS` not evaluated) |

  So the core BaseState/ON/OFF behaviour agrees with
  Poppler, and the divergences are exactly the two already
  documented in `src/optional_content.rs`: Poppler ignores
  `/Intent`, and `pdftotext` does not evaluate Zoom /
  Language / User `/AS` usage applications (BaseState `/ON`
  therefore leaves every context group visible). Crabby
  follows the ISO 32000 intent and usage-application rules
  (the Acrobat/PDFium behaviour for intent). Acrobat
  itself is **not** available on the QA VM, so no Acrobat
  result is claimed here: an Acrobat-produced/checked
  layers corpus remains owed, and these fixtures are the
  files to run through it when one exists. The script pins
  Poppler's current output (including the divergences) so a
  future Poppler change fails loudly instead of silently
  changing the cross-check baseline.

## Crabby-written updates (outbound)

Generated 2026-12-17 from the built-in sample document
(`sample::sample_pdf`) with the deterministic inputs in
`../third_party_fixtures.rs` (five annotations:
highlight/note/underline/strikeout/free-text; signing seed
`[7; 32]`, signer "Crabby Test Signer", signing time
2025-12-17T19:33:20Z):

- `crabby-baked.pdf` — `bake_annotations` incremental
  update. Verified with poppler 24.02 (`pdfinfo` Title /
  Author / 3 pages / AcroForm, `pdftotext` annotation
  contents, `pdftoppm` renders highlight + note icon +
  free-text box from the `/AP` appearance streams),
  Ghostscript 10.02.1 (renders, no errors) and LibreOffice
  24.2 (Draw import + PDF re-export, 3 pages). The same
  checks over bakes of the object-stream, hybrid,
  linearized and LibreOffice-producer documents also pass;
  only the sample bake is committed to keep fixtures small.
- `crabby-filled.pdf` — `write_form_values` incremental
  update (full_name=Ada Lovelace, agree=Yes, color=blue;
  byte-equal to the generator pinned in
  `../third_party_fixtures.rs`). Verified with poppler
  on 2026-12-19 (regenerated after `/DA` size/colour, `/Q`
  alignment and comb appearances landed): `pdfinfo`
  Title, `Form: AcroForm`, 3 pages; `pdftotext` extracts
  the regenerated appearance text "Ada Lovelace" on page 1;
  `pdftoppm` renders cleanly. Appearance text honours the
  document `/DA` size/colour and `/Q` alignment; the DA
  font name is substituted with Helvetica (recorded limit).
- `crabby-signed.pdf` — `sign_pdf` incremental update
  (Ed25519 detached CMS, RFC 8419). Poppler `pdfsig`
  parses the signature field, signer CN, signing time,
  byte ranges and whole-document coverage, but reports
  "Document isn't signed or corrupted data" for CMS
  validation: Ed25519 CMS is not implemented by the
  NSS/OpenSSL 3.0.13 builds on the QA VM (OpenSSL 3.0
  cannot even create an Ed25519 CMS signature). The CMS
  itself was verified independently: SHA-512 of the byte
  ranges equals the `messageDigest` signed attribute, and
  `openssl pkeyutl -verify -rawin` accepts the Ed25519
  signature over the signed attributes against the
  certificate key. Until signing gains an ECDSA/RSA path
  (needs a new audited dependency; `p256` is in-tree for
  ECDH only, without its `ecdsa` feature), third-party
  validation of Crabby signatures is limited to readers
  with RFC 8419 support — an honest limit, recorded here
  and in the crate README, not a corruption bug.

The 2026-12-17 external check found and fixed three real
defects in Crabby-written updates: the bake incremental
trailer dropped `/Info`/`/ID` (poppler showed no
Title/Author for baked files), baked annotations had no
`/AP` appearance streams (rendering depended on each
reader generating its own), and the signature `/M` date
was malformed (`D:...Z00'00'` instead of `D:...Z`).

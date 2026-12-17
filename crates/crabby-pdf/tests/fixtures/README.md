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

Still owed (no producer for them exists on the QA VM —
Ghostscript 10.02 pdfwrite supports only encryption
revisions 2 and 3, LibreOffice 24.2 writes R3 RC4, and
there is no qpdf/pikepdf/Acrobat): an Acrobat/qpdf corpus
with AES-256 R6, a producer-linearized file, and a
producer hybrid-reference file. R5/R6, linearized and
hybrid handling remain validated against synthetic
fixtures only until such a corpus can be generated.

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

//! Producer-corpus and Crabby-written-update fixtures.
//!
//! Provenance for every file in `tests/fixtures/` (producer,
//! exact generation command, passwords, and the third-party
//! checks run against them) is in `tests/fixtures/README.md`;
//! `tests/fixtures/check-third-party.sh` re-runs the external
//! reader checks (poppler/Ghostscript) where those tools
//! exist and skips honestly where they do not. These tests
//! are the in-repo half: the same fixtures must open, decrypt,
//! import and verify through Crabby's own paths.

use crabby_pdf::annotations::AnnotationKind;
use crabby_pdf::bake::import_pdf_annotations;
use crabby_pdf::decrypt::decrypt_pdf;
use crabby_pdf::document::Document;
use crabby_pdf::sign::verify_pdf_signatures;

/// LibreOffice 24.2 encrypted export (Standard handler R3,
/// RC4-128, user password `crabby-user`, owner password
/// `crabby-owner`, print/copy/change/addNotes all denied).
/// The first non-Ghostscript encrypted producer fixture:
/// LibreOffice writes a different object layout, subset-font
/// text and UTF-16BE metadata behind the encryption.
#[test]
fn libreoffice_encrypted_r3_fixture_opens() {
    let bytes = include_bytes!("fixtures/libreoffice-encrypted-r3.pdf");

    // Wrong and empty passwords are refused, not half-opened.
    assert!(Document::open_bytes(bytes).is_err());
    assert!(Document::open_bytes_with_password(bytes, b"wrong").is_err());

    for password in [&b"crabby-user"[..], &b"crabby-owner"[..]] {
        let doc = Document::open_bytes_with_password(bytes, password)
            .expect("user and owner passwords both open");
        assert_eq!(doc.title, "CrabbyFiles Encrypted Producer Corpus");
        assert_eq!(doc.author.as_deref(), Some("Crabby suite"));
        assert_eq!(doc.page_count(), 1);
        let info = doc
            .encryption
            .clone()
            .expect("encryption provenance reported");
        assert_eq!(info.revision, 3);
        assert_eq!(info.key_bits, 128);
        assert_eq!(info.stream_cipher, "RC4");
        assert!(
            doc.page_text(0).contains("Encrypted producer corpus"),
            "decrypted text extracts: {:?}",
            doc.page_text(0)
        );
    }

    // Permission bits are reported as stored (denied print /
    // copy / modify / annotate), not silently normalised.
    let decrypted = decrypt_pdf(bytes, b"crabby-user")
        .expect("decrypts")
        .expect("is encrypted");
    // Bits 3-6 (print/modify/copy/annotate) all denied.
    assert_eq!(decrypted.info.permissions & 0x3c, 0);
}

/// Crabby-written incremental update (annotation bake over
/// the generated sample), verified externally with poppler
/// and Ghostscript on 2026-12-17 (see fixtures README).
/// Regression anchor for the defects that check found: the
/// newest trailer must carry `/Info` (poppler showed no
/// Title/Author before) and every annotation must carry an
/// `/AP` appearance stream.
#[test]
fn crabby_baked_fixture_reopens_with_metadata_and_appearances() {
    let bytes = include_bytes!("fixtures/crabby-baked.pdf");
    let text = String::from_utf8_lossy(bytes);
    let trailer = &text[text.rfind("trailer").expect("trailer present")..];
    assert!(
        trailer.contains("/Info"),
        "trailer carries /Info: {trailer}"
    );
    assert_eq!(
        text.matches("/AP << /N ").count(),
        5,
        "all five baked annotations carry appearance streams"
    );

    let doc = Document::open_bytes(bytes).expect("baked fixture opens");
    assert_eq!(doc.title, "Crabby PDF Sample");
    assert_eq!(doc.author.as_deref(), Some("Crabby suite"));
    assert_eq!(doc.page_count(), 3);

    let imported = import_pdf_annotations(bytes).expect("annotations import");
    assert_eq!(imported.items.len(), 5);
    for kind in ["Highlight", "Underline", "Strikeout", "FreeText", "Note"] {
        assert!(
            imported.items.iter().any(|a| match (&a.kind, kind) {
                (AnnotationKind::Highlight { .. }, "Highlight") => true,
                (AnnotationKind::Underline { .. }, "Underline") => true,
                (AnnotationKind::Strikeout { .. }, "Strikeout") => true,
                (AnnotationKind::FreeText { .. }, "FreeText") => true,
                (AnnotationKind::Note { .. }, "Note") => true,
                _ => false,
            }),
            "{kind} round-trips"
        );
    }
}

/// Crabby-written signed update (Ed25519 detached CMS over
/// the generated sample, seed `[7; 32]`, fixed signing time).
/// Externally, poppler's `pdfsig` parses the field, signer,
/// ranges and whole-document coverage but cannot validate
/// the CMS: Ed25519 in CMS (RFC 8419) is not implemented by
/// the NSS/OpenSSL 3.0 builds on the QA VM (OpenSSL cannot
/// even create one). The CMS math itself was verified with
/// `openssl pkeyutl` (signature over signedAttrs) plus a
/// SHA-512 messageDigest check; see fixtures README. This
/// test pins the in-repo verification and the `/M` date
/// format (`...Z`, not the malformed `...Z00'00'`).
#[test]
fn crabby_signed_fixture_verifies() {
    let bytes = include_bytes!("fixtures/crabby-signed.pdf");
    let text = String::from_utf8_lossy(bytes);
    assert!(
        text.contains("/M (D:20251217193320Z)"),
        "well-formed /M date"
    );
    assert!(!text.contains("Z00'00'"), "no malformed date offset");

    let reports = verify_pdf_signatures(bytes).expect("signature parses");
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert!(report.covers_whole_file);
    assert!(report.digest_matches);
    assert!(report.signature_valid);
    assert!(report.certificate_self_signed);
    assert_eq!(report.signer_name.as_deref(), Some("Crabby Test Signer"));
    assert!(report.valid(), "{report:?}");
}

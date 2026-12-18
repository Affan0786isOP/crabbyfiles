//! Hostile-input sweep (PDF Leap-4, shared/security): every
//! generated sample PDF is truncated at a stride and mutated
//! byte-by-byte at a stride, and each variant is fed to every
//! public parser/writer entry point. The contract is simply
//! "returns (Ok or Err), never panics, never hangs": a panic
//! here is a denial of service from a crafted document.
//!
//! Deterministic (fixed strides, no RNG) so failures reproduce
//! exactly. This complements the targeted cap/overflow unit
//! tests; it is not a substitute for a real fuzzer run, which
//! remains owed (see PR notes).

use crabby_pdf::annotations::AnnotationStore;
use crabby_pdf::json::Json;
use crabby_pdf::recent::RecentFiles;
use crabby_pdf::sample;
use crabby_pdf::{
    bake_annotations, decrypt_pdf, import_pdf_annotations, organize_pages, parse_form,
    validate_linearized, verify_pdf_signatures, AnnotationStore as Store, BakeMode, Document, Form,
    PagePlan,
};

fn samples() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("plain", sample::sample_pdf()),
        ("outline", sample::outline_sample_pdf()),
        ("compressed", sample::compressed_sample_pdf()),
        ("hybrid", sample::hybrid_sample_pdf()),
        (
            "hybrid-conflicting",
            sample::hybrid_conflicting_sample_pdf(),
        ),
        ("layered", sample::layered_sample_pdf()),
        ("context", sample::context_sample_pdf()),
        ("encrypted", sample::encrypted_sample_pdf()),
        ("linearized", sample::linearized_sample_pdf()),
        ("links", sample::links_sample_pdf()),
        ("attachments", sample::attachments_sample_pdf()),
    ]
}

/// Feed one variant to every entry point; results are ignored,
/// panics/hangs are the failure.
fn exercise(bytes: &[u8]) {
    let _ = Document::open_bytes(bytes);
    let _ = decrypt_pdf(bytes, b"");
    let _ = parse_form(bytes);
    let _ = import_pdf_annotations(bytes);
    let _ = verify_pdf_signatures(bytes);
    let _ = validate_linearized(bytes);
    let store = Store::new();
    let _ = bake_annotations(bytes, &store, BakeMode::Append);
    let plan = PagePlan::extract(&[0]);
    let _ = organize_pages(bytes, &plan);
}

#[test]
fn truncation_sweep_never_panics() {
    for (name, pdf) in samples() {
        // ~48 truncation points per sample, including empty
        // and header-only prefixes.
        let stride = (pdf.len() / 48).max(1);
        let mut at = 0;
        while at < pdf.len() {
            exercise(&pdf[..at]);
            at += stride;
        }
        exercise(&pdf);
        let _ = name;
    }
}

#[test]
fn mutation_sweep_never_panics() {
    for (_name, pdf) in samples() {
        // Single-byte corruption at a fixed stride, plus a
        // zeroing pass: hits headers, xref offsets, counts,
        // stream bodies and trailer values across the file.
        let stride = (pdf.len() / 32).max(1);
        let mut at = 0;
        while at < pdf.len() {
            let mut mutated = pdf.clone();
            mutated[at] ^= 0xff;
            exercise(&mutated);
            let mut zeroed = pdf.clone();
            zeroed[at] = 0;
            exercise(&zeroed);
            at += stride;
        }
    }
}

#[test]
fn password_sample_truncations_never_panic() {
    // Kept separate: authentication attempts are deliberately
    // expensive (R6 hashing), so this sample gets truncations
    // with the empty password only, not the full mutation grid.
    let pdf = sample::password_sample_pdf();
    let stride = (pdf.len() / 32).max(1);
    let mut at = 0;
    while at < pdf.len() {
        let _ = Document::open_bytes(&pdf[..at]);
        let _ = decrypt_pdf(&pdf[..at], b"");
        at += stride;
    }
}

#[test]
fn sidecar_and_xfdf_mutations_never_panic() {
    let mut store = AnnotationStore::new();
    store.add_note(0, (10.0, 10.0), "note".into(), 1);
    let sidecar = store.to_json("doc.pdf").to_pretty();
    let stride = (sidecar.len() / 48).max(1);
    let mut at = 0;
    while at < sidecar.len() {
        let mut mutated = sidecar.clone().into_bytes();
        mutated[at] ^= 0xff;
        if let Ok(text) = String::from_utf8(mutated) {
            if let Ok(json) = Json::parse(&text) {
                let _ = AnnotationStore::from_json(&json);
                let _ = RecentFiles::from_json(&json);
            }
        }
        at += stride;
    }
    // Deeply nested JSON is refused by depth, not stack overflow.
    let nested = "[".repeat(100_000);
    assert!(Json::parse(&nested).is_err());

    let xfdf = "<?xml version=\"1.0\"?><xfdf><fields>\
                <field name=\"a\"><value>1</value><value>2</value></field>\
                </fields></xfdf>";
    let mut form = Form::default();
    let stride = (xfdf.len() / 32).max(1);
    let mut at = 0;
    while at < xfdf.len() {
        let mut mutated = xfdf.as_bytes().to_vec();
        mutated[at] ^= 0xff;
        if let Ok(text) = String::from_utf8(mutated) {
            let _ = form.import_xfdf(&text);
        }
        at += stride;
    }
}

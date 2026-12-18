//! Crabby PDF — PDF reader / editor-lite for the Crabby suite.
//!
//! Built on the CrabbyFiles engine (own platform/render/text/ui
//! crates, pure Rust, no C, no frameworks, no webview). Page
//! rendering reuses `render::PdfDocument` read-only; this crate
//! adds the reader layer around it:
//!
//! - [`document`] — open model (file/bytes/sample), metadata,
//!   thumbnails, page rendering delegation
//! - [`scan`] — xref tables/streams + object streams,
//!   outline/bookmarks, Info metadata and page-text extraction
//!   including recursive Form XObject (`Do`) entry (honest
//!   scope in the module docs)
//! - [`decrypt`] — Standard security handler decryption
//!   (R2-R6, RC4/AES-128/AES-256): encrypted PDFs are
//!   authenticated (empty/user/owner password) and rewritten
//!   in memory for the render/scan layers
//! - [`linearized`] — linearized ("Fast Web View") dictionary
//!   validation (Annex F `/L`/`/H`/`/O`/`/E`/`/N`/`/T`) plus
//!   hint-stream decoding (page offset + shared object tables,
//!   overflow stream appended) cross-validated against the
//!   xref, with honest warnings for stale dictionaries and
//!   placeholder/corrupt hint tables
//! - [`cmap`] — ToUnicode CMap parsing so CID-keyed subset
//!   fonts extract/search as real Unicode
//! - [`view`] — page navigation, zoom/fit ladder, rotation
//! - [`search`] — find-all / next / prev over extracted text
//! - [`annotations`] — highlights, underlines, strikeouts,
//!   free-text boxes + notes (page + rect in points) persisted
//!   to a sidecar JSON next to the PDF, with author/resolved
//!   review state, move/recolor/duplicate/undo editing and
//!   markdown export
//! - [`forms`] — AcroForm field parsing, validated filling,
//!   XFDF/FDF export and XFDF import
//! - [`optional_content`] — layer visibility evaluation
//!   (catalog `/OCProperties`, default and alternate
//!   `/Configs` configurations, OCMD policies and `/VE`
//!   expressions) shared by flat
//!   and layout extraction; rendering applies the same
//!   rules in the render crate
//! - [`extract`] — layout-aware text extraction: positioned
//!   runs (CTM/form-matrix aware, Form XObjects entered via a
//!   resolver the scan layer supplies per page) grouped into
//!   lines/words in reading order
//! - [`bake`] — write annotations into the PDF as real /Annots
//!   (incremental update) and import existing /Annots for editing
//! - [`sign`] — create/verify PDF digital signatures: visible
//!   signature field + appearance, detached CMS (Ed25519 via
//!   foundation's audited dalek, SHA-256 via RustCrypto),
//!   self-signed certificate, byte-range verification
//! - [`recent`] — recent files with last-read page
//! - [`password_prompt`] — modal password-prompt state machine
//!   for encrypted PDFs (masked input, wrong-password retry
//!   with attempt count, cancel; password used once, scrubbed,
//!   never retained/logged/persisted)
//! - [`pages`] — page organization (reorder/delete/duplicate/
//!   rotate-in-file/insert blank/extract) as an incremental
//!   update with a flattened page tree, inherited-attribute
//!   materialization and annotation-sidecar remapping
//! - [`print`] — print settings + page-range parsing + full
//!   job planning (odd/even, reverse, collation, booklet
//!   imposition, N-up; spooler is a later platform slice)
//! - [`sample`] — generated sample PDFs (plain 3-page,
//!   object-stream/xref-stream, hybrid-reference, linearized
//!   and encrypted) for first run, tests and screenshot QA
//! - [`locale`] — OS locale detection (POSIX environment)
//!   for Language `/AS` layer context
//! - [`json`] — own minimal JSON for the sidecar files

pub mod agent;
pub mod annotations;
pub mod bake;
pub mod cmap;
pub mod decrypt;
pub mod document;
pub mod extract;
pub mod forms;
pub mod i18n;
pub mod json;
pub mod linearized;
pub mod locale;
pub mod optional_content;
pub mod outline_nav;
pub mod pages;
pub mod password_prompt;
pub mod print;
pub mod recent;
pub mod sample;
pub mod scan;
pub mod search;
pub mod sign;
pub mod view;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, LinkInfo, PageInfo};
pub use annotations::{
    backup_corrupt_sidecar, Annotation, AnnotationKind, AnnotationStore, EditHistory,
    HighlightColor, PageRect, MAX_ANNOTATIONS, MAX_RECTS_PER_ANNOTATION,
};
pub use bake::{bake_annotations, import_pdf_annotations, BakeError, BakeMode};
pub use decrypt::{decrypt_pdf, DecryptError, DecryptedPdf, EncryptionInfo};
pub use document::{Document, OpenError, MAX_PDF_BYTES};
pub use extract::{
    extract_runs, extract_runs_with_forms, extract_runs_with_optional_content, layout_lines,
    layout_text, FormResolver, PropertyDictResolver, ResolvedForm, TextLine, TextRun, TextWord,
};
pub use forms::{parse_form, write_form_values, FieldKind, FieldValue, Form, FormField};
pub use i18n::{tr as tr_chrome, Locale as UiLocale};
pub use linearized::{
    validate_linearized, HintTables, Linearization, PageHint, PageOffsetHintTable, SharedGroupHint,
    SharedObjectHintTable, SharedReference,
};
pub use locale::{detect_os_locale, detect_os_locale_from, parse_posix_locale};
pub use optional_content::{
    parse_layer_identity_input, parse_layer_language_input, LayerConfiguration, LayerDisplayRow,
    LayerEvent, LayerUsageContext, LayerUser, LayerUserType, OptionalContent, OptionalContentGroup,
};
pub use outline_nav::{
    active_row, breadcrumb, collapse_key, group_hits_by_page, highlight_segments,
    next_section_page, outline_rows, prev_section_page, search_outline, section_progress,
    visible_rows, HitGroup, OutlineRow,
};
pub use pages::{
    normalize_rotation, organize_pages, OrganizeOutcome, PageEntry, PageError, PagePlan,
    PlanSummary, MAX_PLAN_PAGES,
};
pub use password_prompt::{password_rejected, password_required, scrub_password, PasswordPrompt};
pub use print::{booklet_sides, PageRange, PageSubset, PrintLayout, PrintSettings, SheetSide};
pub use recent::{RecentEntry, RecentFiles};
pub use scan::{
    format_pdf_date, page_for_label, page_labels, DocumentProperties, EmbeddedFile, LinkAnnotation,
    LinkTarget, OutlineItem, PageLabelRange, PageLabelStyle, XmpMetadata, MAX_EMBEDDED_FILE_BYTES,
    MAX_EMBEDDED_TOTAL_BYTES, MAX_SCANNED_PAGES,
};
pub use search::{
    find_all, find_all_capped, match_rects, match_rects_capped, MatchRect, SearchHit,
    SearchOptions, SearchSession, MAX_MATCH_RECTS, MAX_SEARCH_HITS,
};
pub use sign::{sign_pdf, verify_pdf_signatures, SignError, SignRequest, SignatureReport};
pub use view::{ViewState, ZoomMode};

/// Write `bytes` to `path` atomically: write a sibling temp
/// file, then rename over the destination. Rename replaces a
/// symlinked destination itself instead of following it (a
/// planted sidecar/export symlink cannot redirect the write),
/// and a crash mid-write leaves the previous file intact
/// instead of a truncated one.
///
/// On Unix the file is created mode `0600` (sidecars, exports
/// and extracted attachments can carry private notes/data, so
/// they do not inherit a permissive umask), and after the
/// rename the parent directory is synced so the rename itself
/// is durable across a crash, not just the file contents.
///
/// The temp file itself is created with `create_new` under an
/// unpredictable name (pid + monotonic counter + wall-clock
/// nanos, retried on collision): a predictable temp name opened
/// with truncate would follow a planted temp symlink and write
/// through it before the rename ever happens.
pub fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut last_err = None;
    for _ in 0..16 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = path.as_os_str().to_os_string();
        tmp_name.push(format!(".tmp-{}-{nanos}-{seq}", std::process::id()));
        let tmp = std::path::PathBuf::from(tmp_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = match options.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
                continue;
            }
            Err(e) => return Err(e),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)?;
            sync_parent_dir(path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        return result;
    }
    Err(last_err.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::AlreadyExists, "temp name collision")
    }))
}

/// Sync the directory containing `path` so a rename into it
/// survives a crash. Unix only: opening a directory as a file
/// is not portable, and other platforms' rename durability is
/// left to the OS (the rename itself is still atomic there).
fn sync_parent_dir(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        std::fs::File::open(parent)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Read a text file with a hard size cap (sidecars/recent lists
/// are small; an unbounded read is a memory DoS from a planted
/// or corrupt file). `Ok(None)` = missing.
pub(crate) fn read_text_capped(
    path: &std::path::Path,
    max_bytes: u64,
) -> std::io::Result<Option<String>> {
    use std::io::Read as _;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut buf = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} exceeds {max_bytes} byte cap", path.display()),
        ));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod atomic_write_tests {
    use super::atomic_write;

    #[test]
    fn atomic_write_replaces_symlink_not_target() {
        let dir = std::env::temp_dir().join(format!("crabby-pdf-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, b"original").unwrap();
        let dest = dir.join("export.txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&victim, &dest).unwrap();
        #[cfg(not(unix))]
        std::fs::write(&dest, b"placeholder").unwrap();
        atomic_write(&dest, b"exported").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"original");
        assert_eq!(std::fs::read(&dest).unwrap(), b"exported");
        #[cfg(unix)]
        assert!(!std::fs::symlink_metadata(&dest)
            .unwrap()
            .file_type()
            .is_symlink());
        // Private by default on Unix, whatever the umask.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&dest).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "mode {mode:o}");
        }
        // No temp litter left behind.
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Crabby PDF — PDF reader / editor-lite for the Crabby suite.
//!
//! Built on the CrabbyFiles engine (own platform/render/text/ui
//! crates, pure Rust, no C, no frameworks, no webview). Page
//! rendering reuses `render::PdfDocument` read-only; this crate
//! adds the reader layer around it:
//!
//! - [`document`] — open model (file/bytes/sample), metadata,
//!   thumbnails, page rendering delegation
//! - [`scan`] — outline/bookmarks, Info metadata and page-text
//!   extraction for uncompressed-object PDFs (honest scope in
//!   the module docs; rendering itself handles far more)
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
//! - [`extract`] — layout-aware text extraction: positioned
//!   runs grouped into lines/words in reading order
//! - [`bake`] — write annotations into the PDF as real /Annots
//!   (incremental update) and import existing /Annots for editing
//! - [`recent`] — recent files with last-read page
//! - [`print`] — print settings + page-range parsing + full
//!   job planning (odd/even, reverse, collation, booklet
//!   imposition, N-up; spooler is a later platform slice)
//! - [`sample`] — generated 3-page sample PDF for first run,
//!   tests and screenshot QA
//! - [`json`] — own minimal JSON for the sidecar files

pub mod agent;
pub mod annotations;
pub mod bake;
pub mod cmap;
pub mod document;
pub mod extract;
pub mod forms;
pub mod json;
pub mod outline_nav;
pub mod print;
pub mod recent;
pub mod sample;
pub mod scan;
pub mod search;
pub mod view;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry};
pub use annotations::{
    Annotation, AnnotationKind, AnnotationStore, EditHistory, HighlightColor, PageRect,
};
pub use bake::{bake_annotations, import_pdf_annotations, BakeError, BakeMode};
pub use document::{Document, OpenError};
pub use extract::{extract_runs, layout_lines, layout_text, TextLine, TextRun, TextWord};
pub use forms::{parse_form, FieldKind, FieldValue, Form, FormField};
pub use outline_nav::{
    active_row, breadcrumb, group_hits_by_page, highlight_segments, next_section_page,
    outline_rows, prev_section_page, search_outline, section_progress, visible_rows, HitGroup,
    OutlineRow,
};
pub use print::{booklet_sides, PageRange, PageSubset, PrintLayout, PrintSettings, SheetSide};
pub use recent::{RecentEntry, RecentFiles};
pub use scan::OutlineItem;
pub use search::{SearchHit, SearchOptions, SearchSession};
pub use view::{ViewState, ZoomMode};

/// Write `bytes` to `path` atomically: write a sibling temp
/// file, then rename over the destination. Rename replaces a
/// symlinked destination itself instead of following it (a
/// planted sidecar symlink cannot redirect the write), and a
/// crash mid-write leaves the previous file intact instead of
/// a truncated one.
pub(crate) fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(format!(".tmp-{}", std::process::id()));
    let tmp = std::path::PathBuf::from(tmp_name);
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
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

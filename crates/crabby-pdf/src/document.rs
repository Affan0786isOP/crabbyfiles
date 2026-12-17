//! Document open model. Rendering is delegated to the existing
//! CrabbyFiles engine (`render::PdfDocument`, read-only path
//! dependency): xref streams, object streams, filters, fonts
//! and page rasterization are already solved there. This layer
//! adds what a reader app needs around it: file identity,
//! metadata, outline, searchable text and thumbnails.

use std::path::{Path, PathBuf};

use render::{Image, PdfDocument};

use crate::forms::{parse_form, Form};
use crate::scan::{self, OutlineItem, Scan};

/// Hard cap on a PDF opened from disk or bytes. The document is
/// held in memory by the render engine and scanned for text, so
/// an unbounded read of a planted multi-GB "PDF" is a memory
/// DoS before any parser validation runs. 256 MiB is far above
/// real-world reader documents; larger files are refused with a
/// clear message instead of OOM-killing the app.
pub const MAX_PDF_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug)]
pub enum OpenError {
    Io(std::io::Error),
    /// The render engine rejected the bytes (message from it).
    Parse(String),
    NotPdf,
    /// File exceeds [`MAX_PDF_BYTES`]; refused before reading it
    /// all into memory.
    TooLarge(u64),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Io(e) => write!(f, "{e}"),
            OpenError::Parse(m) => write!(f, "could not open PDF: {m}"),
            OpenError::NotPdf => write!(f, "not a PDF file"),
            OpenError::TooLarge(n) => write!(
                f,
                "PDF is {} - larger than the {} in-memory limit",
                human_size(*n),
                human_size(MAX_PDF_BYTES)
            ),
        }
    }
}
impl std::error::Error for OpenError {}

pub struct Document {
    inner: PdfDocument,
    scan: Scan,
    pub path: Option<PathBuf>,
    /// Display title: Info /Title, else file name, else "Untitled".
    pub title: String,
    pub author: Option<String>,
    pub version: String,
    pub file_size: u64,
    /// AcroForm model parsed at open (empty when the document
    /// has no form). The GUI edits this model and exports
    /// XFDF/FDF; writing values back into PDF bytes is a later
    /// slice (see `forms` module docs).
    pub form: Form,
}

impl Document {
    pub fn open_path(path: &Path) -> Result<Document, OpenError> {
        // Bounded read: check metadata first, then read through
        // a `take` cap so a file that grows (or lies about its
        // size, e.g. a FIFO/device) still cannot exhaust memory.
        use std::io::Read as _;
        let meta = std::fs::metadata(path).map_err(OpenError::Io)?;
        if meta.is_file() && meta.len() > MAX_PDF_BYTES {
            return Err(OpenError::TooLarge(meta.len()));
        }
        let file = std::fs::File::open(path).map_err(OpenError::Io)?;
        let mut bytes = Vec::new();
        file.take(MAX_PDF_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(OpenError::Io)?;
        if bytes.len() as u64 > MAX_PDF_BYTES {
            return Err(OpenError::TooLarge(bytes.len() as u64));
        }
        let mut doc = Self::open_bytes(&bytes)?;
        doc.path = Some(path.to_path_buf());
        if doc.scan.title.is_none() {
            if let Some(name) = path.file_name() {
                doc.title = name.to_string_lossy().into_owned();
            }
        }
        Ok(doc)
    }

    pub fn open_bytes(bytes: &[u8]) -> Result<Document, OpenError> {
        if bytes.len() as u64 > MAX_PDF_BYTES {
            return Err(OpenError::TooLarge(bytes.len() as u64));
        }
        if !render::is_pdf(bytes) {
            return Err(OpenError::NotPdf);
        }
        let inner = PdfDocument::open(bytes).map_err(|e| OpenError::Parse(format!("{e:?}")))?;
        let scan = scan::scan(bytes);
        // Form parsing is best-effort at open: a malformed
        // AcroForm must not block reading the document. The
        // empty model + has_xfa flag keep the UI honest.
        let form = parse_form(bytes).unwrap_or_default();
        let title = scan
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Untitled".into());
        Ok(Document {
            version: inner.version().to_string(),
            author: scan.author.clone(),
            inner,
            scan,
            path: None,
            title,
            file_size: bytes.len() as u64,
            form,
        })
    }

    /// The generated first-run / QA sample document.
    pub fn sample() -> Document {
        Self::open_bytes(&crate::sample::sample_pdf()).expect("generated sample PDF must open")
    }

    pub fn page_count(&self) -> usize {
        self.inner.page_count()
    }

    /// Page size in points (crop box, page rotation applied).
    pub fn page_size(&self, index: usize) -> Option<(f32, f32)> {
        self.inner.page_size(index)
    }

    /// Render a page at `scale` px per point onto white.
    pub fn render_page(&self, index: usize, scale: f32) -> Result<Image, String> {
        self.inner
            .render_page(index, scale)
            .map_err(|e| format!("{e:?}"))
    }

    /// Render a page fit inside a box (thumbnails, previews).
    pub fn render_page_fit(&self, index: usize, max_w: u32, max_h: u32) -> Result<Image, String> {
        self.inner
            .render_page_fit(index, max_w, max_h)
            .map_err(|e| format!("{e:?}"))
    }

    pub fn outline(&self) -> &[OutlineItem] {
        &self.scan.outline
    }

    pub fn has_outline(&self) -> bool {
        !self.scan.outline.is_empty()
    }

    /// Extracted text for a page (empty when the page has no
    /// extractable text or the scan hit a structural error).
    pub fn page_text(&self, index: usize) -> &str {
        self.scan
            .page_texts
            .get(index)
            .map(|s| s.as_str())
            .unwrap_or("")
    }

    pub fn page_texts(&self) -> &[String] {
        &self.scan.page_texts
    }

    /// True when outline/text scanning reached the page tree
    /// without a structural error. Rendering works either way;
    /// the UI uses this (with [`Document::scan_error`]) to
    /// explain an empty outline/search honestly.
    pub fn scan_complete(&self) -> bool {
        self.scan.complete
    }

    /// Structural scan problem (encrypted/corrupt xref or
    /// object stream), when one limited outline/search/forms.
    pub fn scan_error(&self) -> Option<&str> {
        self.scan.error.as_deref()
    }

    /// Objects recovered from object streams (0 for plain PDFs).
    pub fn compressed_objects(&self) -> usize {
        self.scan.compressed_objects
    }

    pub fn searchable_pages(&self) -> usize {
        self.scan
            .page_texts
            .iter()
            .filter(|t| !t.trim().is_empty())
            .count()
    }

    pub fn has_form(&self) -> bool {
        !self.form.fields.is_empty() || self.form.has_xfa
    }

    /// Plain-text export of the extracted page text, with page
    /// markers. Pages with no extractable text are marked as
    /// such instead of silently blank, so the export never
    /// pretends to be complete when it is not.
    pub fn export_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.title);
        out.push_str("\n");
        if let Some(author) = &self.author {
            out.push_str(&format!("by {author}\n"));
        }
        for (i, text) in self.scan.page_texts.iter().enumerate() {
            out.push_str(&format!(
                "\n----- Page {} of {} -----\n",
                i + 1,
                self.page_count()
            ));
            if text.trim().is_empty() {
                out.push_str("[no extractable text on this page]\n");
            } else {
                out.push_str(text.trim_end());
                out.push('\n');
            }
        }
        out
    }

    /// "3 pages - PDF 1.4 - 12 KB" style summary.
    pub fn summary(&self) -> String {
        format!(
            "{} page{} - PDF {} - {}",
            self.page_count(),
            if self.page_count() == 1 { "" } else { "s" },
            self.version,
            human_size(self.file_size),
        )
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_sample_end_to_end() {
        let doc = Document::sample();
        assert_eq!(doc.page_count(), 3);
        assert_eq!(doc.title, "Crabby PDF Sample");
        assert_eq!(doc.author.as_deref(), Some("Crabby suite"));
        assert_eq!(doc.page_size(0), Some((612.0, 792.0)));
        assert!(doc.has_outline());
        assert!(doc.scan_complete());
        assert_eq!(doc.searchable_pages(), 3);
        let img = doc.render_page(0, 0.5).unwrap();
        assert_eq!((img.width, img.height), (306, 396));
        // Navy header band is really rendered, not blank.
        let px = img.pixel(10, 10);
        assert_ne!(px & 0x00ff_ffff, 0x00ff_ffff);
        let thumb = doc.render_page_fit(1, 120, 160).unwrap();
        assert!(thumb.width <= 120 && thumb.height <= 160);
        assert!(doc.summary().contains("3 pages"));
    }

    #[test]
    fn opens_object_stream_document_end_to_end() {
        // Catalog/pages/outline/form/Info inside an ObjStm
        // behind an xref stream: render, outline, search text
        // and form all see through the compression.
        let doc = Document::open_bytes(&crate::sample::compressed_sample_pdf()).unwrap();
        assert_eq!(doc.page_count(), 2);
        assert_eq!(doc.title, "Compressed Crabby PDF");
        assert_eq!(doc.author.as_deref(), Some("Crabby suite"));
        assert!(doc.has_outline());
        assert_eq!(doc.outline()[0].title, "Compressed chapter");
        assert!(doc.scan_complete(), "{:?}", doc.scan_error());
        assert_eq!(doc.scan_error(), None);
        assert_eq!(doc.compressed_objects(), 12);
        assert_eq!(doc.searchable_pages(), 2);
        assert!(doc.page_text(0).contains("quokka"));
        assert!(doc.has_form());
        assert!(doc.form.field("full_name").is_some());
        let img = doc.render_page(0, 0.5).unwrap();
        assert_eq!((img.width, img.height), (306, 396));
        let px = img.pixel(10, 10);
        assert_ne!(px & 0x00ff_ffff, 0x00ff_ffff, "header band rendered");
        assert!(doc.export_text().contains("quokka"));
    }

    #[test]
    fn rejects_non_pdf() {
        assert!(matches!(
            Document::open_bytes(b"hello world, not a pdf"),
            Err(OpenError::NotPdf)
        ));
    }

    #[test]
    fn sample_form_and_text_export() {
        let doc = Document::sample();
        assert!(doc.has_form(), "sample carries an AcroForm");
        assert!(doc.form.field("full_name").is_some());
        assert!(doc.form.field("agree").is_some());
        assert!(doc.form.field("color").is_some());
        let text = doc.export_text();
        assert!(text.contains("Page 1 of 3"), "{text}");
        assert!(text.contains("Welcome"), "{text}");
    }

    #[test]
    fn rejects_oversized_bytes_before_parsing() {
        // Length check runs before is_pdf, so a sparse-looking
        // oversized buffer is refused without a parse attempt.
        let big = vec![0u8; (MAX_PDF_BYTES + 1) as usize];
        assert!(matches!(
            Document::open_bytes(&big),
            Err(OpenError::TooLarge(_))
        ));
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }
}

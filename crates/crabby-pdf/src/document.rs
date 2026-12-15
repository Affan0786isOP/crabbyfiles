//! Document open model. Rendering is delegated to the existing
//! CrabbyFiles engine (`render::PdfDocument`, read-only path
//! dependency): xref streams, object streams, filters, fonts
//! and page rasterization are already solved there. This layer
//! adds what a reader app needs around it: file identity,
//! metadata, outline, searchable text and thumbnails.

use std::path::{Path, PathBuf};

use render::{Image, PdfDocument};

use crate::scan::{self, OutlineItem, Scan};

#[derive(Debug)]
pub enum OpenError {
    Io(std::io::Error),
    /// The render engine rejected the bytes (message from it).
    Parse(String),
    NotPdf,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Io(e) => write!(f, "{e}"),
            OpenError::Parse(m) => write!(f, "could not open PDF: {m}"),
            OpenError::NotPdf => write!(f, "not a PDF file"),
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
}

impl Document {
    pub fn open_path(path: &Path) -> Result<Document, OpenError> {
        let bytes = std::fs::read(path).map_err(OpenError::Io)?;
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
        if !render::is_pdf(bytes) {
            return Err(OpenError::NotPdf);
        }
        let inner = PdfDocument::open(bytes).map_err(|e| OpenError::Parse(format!("{e:?}")))?;
        let scan = scan::scan(bytes);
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

    /// Extracted text for a page (empty when the scan could not
    /// reach the content stream, e.g. object-stream PDFs).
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

    /// True when outline/text scanning reached the page tree.
    /// Rendering works either way; the UI uses this to explain
    /// an empty outline/search honestly instead of faking it.
    pub fn scan_complete(&self) -> bool {
        self.scan.complete
    }

    pub fn searchable_pages(&self) -> usize {
        self.scan
            .page_texts
            .iter()
            .filter(|t| !t.trim().is_empty())
            .count()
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
    fn rejects_non_pdf() {
        assert!(matches!(
            Document::open_bytes(b"hello world, not a pdf"),
            Err(OpenError::NotPdf)
        ));
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }
}

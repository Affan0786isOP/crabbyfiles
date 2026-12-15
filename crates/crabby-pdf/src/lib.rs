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
//! - [`view`] — page navigation, zoom/fit ladder, rotation
//! - [`search`] — find-all / next / prev over extracted text
//! - [`annotations`] — highlights + notes (page + rect in
//!   points) persisted to a sidecar JSON next to the PDF
//! - [`recent`] — recent files with last-read page
//! - [`print`] — print settings model + page-range parsing
//!   (spooler integration is a later platform slice)
//! - [`sample`] — generated 3-page sample PDF for first run,
//!   tests and screenshot QA
//! - [`json`] — own minimal JSON for the sidecar files

pub mod annotations;
pub mod document;
pub mod json;
pub mod print;
pub mod recent;
pub mod sample;
pub mod scan;
pub mod search;
pub mod view;

pub use annotations::{Annotation, AnnotationKind, AnnotationStore, HighlightColor, PageRect};
pub use document::{Document, OpenError};
pub use print::PrintSettings;
pub use recent::{RecentEntry, RecentFiles};
pub use scan::OutlineItem;
pub use search::{SearchHit, SearchOptions, SearchSession};
pub use view::{ViewState, ZoomMode};

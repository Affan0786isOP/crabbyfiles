//! Software renderer for Unify Explorer.
//!
//! A CPU framebuffer (`Vec<u32>` ARGB) plus an anti-aliased [`Painter`].
//! This is the always-works baseline renderer: no GPU, no drivers, identical
//! output on Windows and Linux. GPU backends will implement the same
//! painting model later. No external dependencies.

pub mod framebuffer;
pub mod gif;
pub mod gpu;
pub mod image;
pub mod jpeg;
pub mod painter;
pub mod pdf;
pub mod webp;

pub use framebuffer::Framebuffer;
pub use image::{decode_image, Image, ImageError};
pub use painter::Painter;
pub use pdf::{is_pdf, render_pdf_first_page, PdfDocument};

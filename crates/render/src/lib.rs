//! Software renderer for Unify Explorer.
//!
//! A CPU framebuffer (`Vec<u32>` ARGB) plus an anti-aliased [`Painter`].
//! This is the always-works baseline renderer: no GPU, no drivers, identical
//! output on Windows and Linux. GPU backends will implement the same
//! painting model later. No external dependencies.

pub mod framebuffer;
pub mod painter;

pub use framebuffer::Framebuffer;
pub use painter::Painter;

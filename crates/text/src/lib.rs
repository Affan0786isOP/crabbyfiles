//! Dependency-free text engine foundations for Unify Explorer.
//!
//! Implemented from the TrueType/OpenType specifications using only `std`:
//! - TrueType font parsing: offset table, `cmap` formats 4 and 12, `head`,
//!   `hhea`, `maxp`, `hmtx`, `loca`, and `glyf` (simple + composite outlines).
//! - Glyph rasterization to an alpha-coverage bitmap by flattening quadratic
//!   Bézier outlines and scanline-filling with supersampling.
//! - Text measurement (advance-width based; kerning/shaping is a later layer).
//! - Grapheme-cluster and word-boundary segmentation (basic UAX #29 subset:
//!   combining marks, ZWJ sequences, regional-indicator pairs, CRLF, emoji
//!   modifiers, variation selectors, Hangul Jamo sequences).

mod font;
mod raster;
mod segment;

pub use font::{Contour, Font, FontError, GlyphId, Outline, Point};
pub use raster::AlphaBitmap;
pub use segment::{grapheme_boundaries, graphemes, word_boundaries, words};

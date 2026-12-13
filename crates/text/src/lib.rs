//! Dependency-free text engine foundations for Unify Explorer.
//!
//! Implemented from the TrueType/OpenType specifications using only `std`:
//! - TrueType font parsing: offset table, `cmap` formats 4 and 12, `head`,
//!   `hhea`, `maxp`, `hmtx`, `loca`, and `glyf` (simple + composite outlines).
//! - Glyph rasterization to an alpha-coverage bitmap by flattening quadratic
//!   Bézier outlines and scanline-filling with supersampling.
//! - Text measurement (advance-width based).
//! - OpenType shaping basics: GSUB ligatures, kern + GPOS pair kerning.
//! - Bidirectional algorithm subset (UAX #9) and greedy line breaking.
//! - Grapheme-cluster and word-boundary segmentation (basic UAX #29 subset:
//!   combining marks, ZWJ sequences, regional-indicator pairs, CRLF, emoji
//!   modifiers, variation selectors, Hangul Jamo sequences).

pub mod bidi;
mod font;
pub mod linebreak;
mod raster;
mod segment;
pub mod shaping;

pub use font::{Contour, Font, FontError, GlyphId, Outline, Point};
pub use raster::AlphaBitmap;
pub use segment::{grapheme_boundaries, graphemes, word_boundaries, words};

pub use bidi::{
    bidi_class, bidi_levels, contains_rtl, reorder_visual, visual_order, BaseDirection, BidiClass,
};
pub use linebreak::{break_lines, hyphenation_points};
pub use shaping::{ShapedGlyph, Shaper};

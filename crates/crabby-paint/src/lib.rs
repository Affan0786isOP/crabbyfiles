//! Crabby Paint core: single-layer raster canvas with brush,
//! shapes, flood fill, transforms, bounded undo history,
//! PNG/BMP export, engine-decoder image import, and a
//! semantic agent API with permissions and audit.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a drawing window on the shared Crabby UI engine.
//!
//! Honest limits: one layer, no text or selection tool, the
//! eraser paints the background colour, PNG export uses the shared
//! suite-ui encoder (filtered, compressed), and the agent API is a
//! library facade, not a network endpoint.

pub mod agent;
pub mod canvas;
pub use crabby_suite_ui::png;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, CanvasInfo};
pub use canvas::{blend_over, decode_to_canvas, demo_artwork, encode_bmp, Canvas, History};
pub use png::{encode_png_argb, encode_png_rgba};

/// Wall-clock Unix seconds for audit entries.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

//! Crabby Calculator core: expression engine, keypad state
//! machine with history tape and memory register, unit
//! conversion, programmer-mode integer math, and a semantic
//! agent API with permissions and audit.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a tabbed calculator window on the shared Crabby UI engine
//! (foundation/platform/render/text/ui path crates).
//!
//! Honest limits: factorial is integer-only (no gamma), there
//! is no currency conversion (no live rates without a network
//! service), and the agent API is a library facade, not a
//! network endpoint.

pub mod agent;
pub mod calc;
pub mod convert;
pub mod engine;
pub use crabby_suite_ui::png;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry};
pub use calc::{Calculator, HistoryEntry, Key};
pub use convert::{
    convert_named, format_int, parse_int, Base, BitOp, Category, Unit, WordSize, CATEGORIES,
};
pub use engine::{evaluate, format_number, AngleMode, CalcError};
pub use png::{encode_png_argb, encode_png_rgba};

/// Wall-clock Unix seconds for audit entries.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

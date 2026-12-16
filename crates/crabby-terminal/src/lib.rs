//! Crabby Terminal core: shell profiles, tab model, PTY sessions.
//!
//! The VT grid/parser is the CrabbyFiles embedded-terminal model,
//! included by path so there is exactly one implementation while
//! this crate is isolated from the (concurrently edited) app crate.
//! Follow-up when the tree is clean: extract `terminal.rs` into a
//! shared `crates/terminal-core` and depend on it from both.
//! The PTY layer here is profile-aware (program + args), which the
//! embedded pane's fixed-shell spawn is not.

pub mod agent;
pub mod links;
pub mod panes;
pub mod persistence;
pub mod profile_import;
pub mod profiles;
pub mod search;
pub mod selection;
pub mod session;
pub mod shell_integration;
pub mod tabs;

pub use agent::{
    ActionInfo as AgentActionInfo, AgentApi, AgentPermissions, AuditEntry as AgentAuditEntry,
    ProfileInfo, TabSummary,
};

/// Shim for the two strings the included grid module asks the app
/// crate's i18n for. English-only standalone utility for now.
pub mod i18n {
    pub fn t(key: &str) -> String {
        match key {
            "term.needs_pty" => {
                "This platform has no PTY backend (needs Linux, macOS, or Windows 10 1809+)"
                    .to_string()
            }
            "term.shell_exited" => "Shell exited".to_string(),
            "term.title" => "Terminal".to_string(),
            other => other.to_string(),
        }
    }
    pub fn tf(key: &str, args: &[(&str, &str)]) -> String {
        let mut out = match key {
            "term.unavailable" => "Terminal unavailable: {error}".to_string(),
            "term.title_named" => "Terminal — {title}".to_string(),
            other => other.to_string(),
        };
        for (name, value) in args {
            out = out.replace(&format!("{{{name}}}"), value);
        }
        out
    }
    pub fn fmt_int(n: i64) -> String {
        n.to_string()
    }
}

#[allow(dead_code)] // embedded-pane surface we do not all use
#[path = "../../app/src/terminal.rs"]
pub mod core;

/// Cell metrics, re-exported (the grid module's are `pub(crate)`).
pub const CELL_H: f32 = core::CELL_H;
pub const FONT_SIZE: f32 = core::FONT_SIZE;

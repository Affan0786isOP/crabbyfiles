//! Crabby WM core: window-management model — workspaces, MRU
//! Alt-Tab, tiling/snap geometry, focus policy — plus a
//! deny-by-default semantic agent API.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a preview that renders this model on the shared Crabby UI
//! engine; it does not manage real OS windows. Compositor /
//! window-server integration (Wayland, X11, Win32, macOS) is
//! future work — see the README for the honest limits.

pub mod agent;
pub mod model;
pub mod png;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, WmSnapshot};
pub use model::{
    cascade_rect, snap_rect, tile_layout, AltTabSession, FocusPolicy, ManagedWindow, RectI,
    SnapZone, WindowManager, WindowState, Workspace,
};
pub use png::{encode_png_argb, encode_png_rgba};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

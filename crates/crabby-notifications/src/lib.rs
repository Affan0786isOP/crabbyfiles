//! Crabby Notifications core: notification model with grouping,
//! urgency, actions, expiry, snooze, history, per-app
//! permissions and focus / do-not-disturb modes; a semantic
//! agent API (deny-by-default, confirmation-gated, audited);
//! honest platform bridge stubs (Linux D-Bus, Windows toast,
//! macOS) with real, tested payload conversion; and text-file
//! persistence.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a tabbed notification center on the shared Crabby UI
//! engine.
//!
//! Honest limits: no OS notification system is wired yet (see
//! `platform_bridge`), banners are drawn by this window rather
//! than the OS, and there is no sound engine, so per-app sound
//! preferences do not exist yet.

pub mod agent;
pub mod model;
pub mod persist;
pub mod platform_bridge;
pub use crabby_suite_ui::png;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, Summary};
pub use model::{
    future_label, relative_label, seed_demo, AppPermission, Center, CloseReason, Delivery,
    FocusMode, Group, HistoryEntry, NewNotification, Notification, NotificationAction, PostOutcome,
    QuietHours, Source, Urgency,
};
pub use persist::{deserialize, load, save, serialize};
pub use platform_bridge::{all_bridges, BridgeInfo, BridgeStatus};
pub use png::{encode_png_argb, encode_png_rgba};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

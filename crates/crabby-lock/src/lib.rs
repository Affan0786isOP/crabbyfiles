//! Crabby Lock core: lock-screen model (clock/date, notification
//! preview with privacy filtering, media session, battery/network
//! status, user switching, masked PIN/password entry with
//! lockout/backoff, auto-lock policy, accessibility settings) and
//! a read-only semantic agent API.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`) is
//! a lock-screen preview window on the shared Crabby UI engine.
//!
//! SECURITY: this crate does not lock any real session and does
//! not handle, store or verify real credentials. The entry model
//! tracks only typed length; the default authenticator is an
//! unavailable-backend stub that fails closed; the demo
//! authenticator verifies nothing and is labelled as such
//! everywhere it appears. Real locking and authentication belong
//! to the compositor / OS — see `docs/LOCK_SCREEN.md` for the
//! Wayland ext-session-lock, X11, Windows and macOS paths and
//! the gaps between this preview and a secure lock screen.

pub mod agent;
pub mod model;
pub mod persist;
pub mod presence;
pub mod shell;
pub use crabby_auth::time;
pub use crabby_suite_ui::png;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, LockSnapshot};
pub use model::{
    caps_lock_hint, format_media_time, preview_notification, relative_age, shake_offset_ms,
    should_lock, AccessibilitySettings, AuthOutcome, Authenticator, AutoLockPolicy, BatteryState,
    BatteryStatus, CredentialEntry, CredentialKind, DemoAuthenticator, EntryFeedback,
    LockController, LockNotification, LockPhase, LockTrigger, LockoutPolicy, LockoutState,
    MediaSession, NetworkKind, NetworkStatus, NotificationPreview, NotificationPrivacy,
    PlaybackState, SubmitResult, UnavailableAuthenticator, UserAccount,
};
pub use persist::{
    IdleDecision, IdleTracker, LockInhibitor, LockPrefs, MAX_INHIBITORS, MAX_INHIBITOR_SECS,
    WARN_BEFORE_LOCK_SECS,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use shell::{
    accessibility_tree, diagnose, initial_focus, is_clean_label, is_healthy, next_focus,
    sanitize_display_text, AccessNode, AccessRole, Diagnostic, DiagnosticSeverity, MAX_LABEL_CHARS,
};
pub use time::{
    civil_from_unix, discover_offset_min, format_countdown, format_date_long, format_time, Civil,
    OffsetSource,
};

pub use presence::{
    evaluate_presence, plan_notifications, redact_lock_text, sanitize_lock_text, IdlePolicy,
    NotificationInput, NotificationPlan, PlannedNotification, PresenceDecision, PresencePlan,
    PresenceSignal, PresenceSignalKind, PrivacyConfig, PrivacyMode, Sensitivity, SignalState,
    MAX_ALLOWLIST_APPS, MAX_DISPLAY_CHARS, MAX_IDLE_SECS, MAX_PLANNED_NOTIFICATIONS,
    MAX_PRESENCE_SIGNALS, MAX_SIGNAL_AGE_SECS,
};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

//! Crabby Login core: greeter model (real `/etc/passwd` user
//! readout with display-manager filtering, XDG desktop-session
//! discovery, masked password/PIN entry with lockout/backoff,
//! power-menu plan+confirm, language/keyboard picker model,
//! accessibility settings) and a read-only semantic agent API.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`) is
//! a greeter preview window on the shared Crabby UI engine.
//!
//! SECURITY: **Preview only: does not log you in.** This crate
//! does not handle, store or verify real credentials (entry is
//! length-only; characters are discarded at the input boundary),
//! does not start any session, and never executes a power action
//! or a session `Exec` line. The default authenticator fails
//! closed; the demo authenticator verifies nothing and is
//! labelled everywhere it appears. Real login belongs to
//! greetd/PAM, Winlogon credential providers and loginwindow —
//! see `docs/LOGIN_SCREEN.md`.

pub mod agent;
pub mod discover;
pub mod model;
pub mod persist;
pub mod recovery;
pub mod shell;
pub use crabby_auth::time;
pub use crabby_suite_ui::png;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, LoginSnapshot};
pub use discover::{
    discover_sessions, discover_sessions_in, discover_users, parse_desktop_session, parse_passwd,
    session_dirs,
};
pub use model::{
    caps_lock_hint, sample_sessions, sample_users, shake_offset_ms, AccessibilitySettings,
    AuthOutcome, CredentialEntry, CredentialKind, DemoAuthenticator, DesktopSession, EntryFeedback,
    GreeterController, GreeterPhase, KeyboardLayout, LocaleOption, LocalePicker, LockoutPolicy,
    LockoutState, LoginAuthenticator, LoginUser, PowerAction, PowerMenu, PowerPhase, SessionKind,
    SubmitResult, UnavailableAuthenticator, KEYBOARDS, LOCALES, POWER_CONFIRM_TIMEOUT_SECS,
};
pub use persist::GreeterPrefs;
pub use png::{encode_png_argb, encode_png_rgba};
pub use shell::{
    accessibility_tree, diagnose, initial_focus, is_clean_label, is_healthy, next_focus,
    sanitize_display_text, AccessNode, AccessRole, Diagnostic, DiagnosticSeverity, MAX_LABEL_CHARS,
};
pub use time::{
    civil_from_unix, discover_offset_min, format_countdown, format_date_long, format_time, Civil,
    OffsetSource,
};

pub use recovery::{
    candidates_from_users, normalize_id, order_candidates, plan_account_switch, plan_desktop_known,
    plan_recovery, sanitize_greeter_text, summarize_sessions, AccountCandidate, PlanStep,
    RecoveryAction, RecoveryConfig, RecoveryPlan, SessionRecord, SessionState, SessionSummary,
    DEFAULT_STALE_AFTER_SECS, MAX_ACCOUNT_CANDIDATES, MAX_ID_CHARS, MAX_SESSION_RECORDS,
};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

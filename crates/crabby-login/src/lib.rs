//! Crabby Login core: login-screen preview model (user list,
//! session picker, length-only entry, fail-closed auth stub,
//! power-action stubs, accessibility toggles) and a read-only
//! semantic agent API.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a login-screen preview window on the shared Crabby UI
//! engine.
//!
//! SECURITY: this crate does not authenticate anyone, start a
//! session, or handle real credentials. Typed characters are
//! discarded at the input boundary; only the entry length is
//! tracked so masked dots can be drawn. The default
//! authenticator is an unavailable-backend stub that fails
//! closed; the demo authenticator verifies nothing and is
//! labelled as such everywhere it appears. Real sign-in belongs
//! to the OS (PAM, Winlogon, loginwindow) and the display
//! manager — see the README for the gaps.

pub mod agent;
pub mod model;
pub mod png;
pub mod time;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, LoginSnapshot};
pub use model::{
    default_sessions, lockout_secs_for, AccessibilitySettings, AccountKind, AuthOutcome,
    Authenticator, CredentialEntry, DemoAuthenticator, LoginController, LoginPhase, LoginUser,
    PowerAction, SessionOption, SubmitResult, UnavailableAuthenticator, ENTRY_MAX, ENTRY_MIN,
    KEYBOARD_LAYOUTS,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use time::{
    civil_from_unix, discover_offset_min, format_date_long, format_time, Civil, OffsetSource,
};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

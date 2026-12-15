//! Login-screen preview model: user list, session picker,
//! length-only credential entry, fail-closed authentication stub,
//! power-action stubs and accessibility toggles.
//!
//! SECURITY: this crate is a preview. It does not authenticate
//! anyone, start a session, or handle real credentials. Typed
//! characters are discarded at the input boundary — only the
//! entry length is tracked so masked dots can be drawn. The
//! default authenticator always fails closed because no auth
//! backend (PAM / Winlogon / loginwindow) is wired; the demo
//! authenticator verifies nothing and is labelled as such
//! everywhere it appears. Power actions are refused stubs: a
//! preview window must never sleep, restart or shut down the
//! machine.

/// Who an account is, for the user list. Sample data in the GUI;
/// a real greeter would read this from AccountsService / the OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountKind {
    Administrator,
    Standard,
    Guest,
}

impl AccountKind {
    pub fn label(self) -> &'static str {
        match self {
            AccountKind::Administrator => "Administrator",
            AccountKind::Standard => "Standard account",
            AccountKind::Guest => "Guest account",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginUser {
    pub id: String,
    pub display_name: String,
    pub kind: AccountKind,
    /// e.g. "Last signed in yesterday" or "Session still running".
    pub hint: String,
    pub default_session: usize,
    pub session_running: bool,
}

impl LoginUser {
    pub fn new(id: &str, display_name: &str, kind: AccountKind, hint: &str) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            kind,
            hint: hint.into(),
            default_session: 0,
            session_running: false,
        }
    }
    /// Avatar initials drawn in a circle (no photo handling here).
    pub fn initials(&self) -> String {
        self.display_name
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(2)
            .collect::<String>()
            .to_ascii_uppercase()
    }
}

/// A desktop session the greeter could start. Unavailable entries
/// stay listed with their reason instead of silently vanishing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionOption {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub available: bool,
    pub unavailable_reason: Option<&'static str>,
}

pub fn default_sessions() -> Vec<SessionOption> {
    vec![
        SessionOption {
            id: "crabby",
            label: "Crabby Shell",
            description: "Crabby desktop session (preview)",
            available: true,
            unavailable_reason: None,
        },
        SessionOption {
            id: "crabby-glass",
            label: "Crabby Shell (Glass)",
            description: "Crabby desktop with glass chrome",
            available: true,
            unavailable_reason: None,
        },
        SessionOption {
            id: "wayland",
            label: "Wayland compositor",
            description: "System Wayland session",
            available: false,
            unavailable_reason: Some("no compositor wired"),
        },
        SessionOption {
            id: "x11",
            label: "X11 session",
            description: "Legacy X11 session",
            available: false,
            unavailable_reason: Some("launch not wired"),
        },
    ]
}

/// Length-only credential entry. Characters are counted and
/// discarded; there is deliberately no way to read them back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CredentialEntry {
    len: usize,
}

pub const ENTRY_MAX: usize = 64;
pub const ENTRY_MIN: usize = 1;

impl CredentialEntry {
    pub fn push(&mut self, c: char) {
        if !c.is_control() && self.len < ENTRY_MAX {
            self.len += 1;
        }
    }
    pub fn backspace(&mut self) {
        self.len = self.len.saturating_sub(1);
    }
    pub fn clear(&mut self) {
        self.len = 0;
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn masked(&self) -> String {
        "•".repeat(self.len)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthOutcome {
    /// Demo stub only: accepted without verifying anything.
    AcceptedDemo,
    Rejected,
    /// No backend wired: fail closed, never guess.
    BackendUnavailable,
}

pub trait Authenticator {
    fn authenticate(&mut self, user_id: &str, entry_len: usize) -> AuthOutcome;
    fn label(&self) -> &'static str;
}

/// The default: no PAM/Winlogon/loginwindow backend is wired, so
/// every attempt fails closed with an honest reason.
pub struct UnavailableAuthenticator;

impl Authenticator for UnavailableAuthenticator {
    fn authenticate(&mut self, _user_id: &str, _entry_len: usize) -> AuthOutcome {
        AuthOutcome::BackendUnavailable
    }
    fn label(&self) -> &'static str {
        "No authentication backend wired (stub, fails closed)"
    }
}

/// Preview-only stub behind `--demo`. Verifies nothing; the
/// `reject_all` toggle exists so failure/lockout can be previewed.
pub struct DemoAuthenticator {
    pub reject_all: bool,
}

impl Authenticator for DemoAuthenticator {
    fn authenticate(&mut self, _user_id: &str, _entry_len: usize) -> AuthOutcome {
        if self.reject_all {
            AuthOutcome::Rejected
        } else {
            AuthOutcome::AcceptedDemo
        }
    }
    fn label(&self) -> &'static str {
        "Demo stub: accepts any entry, verifies nothing"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginPhase {
    /// Picking a user / typing an entry.
    SigningIn,
    /// Demo stub accepted; no session was started.
    SignedInDemo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitResult {
    AcceptedDemo,
    Rejected { failures: u32, lockout_secs: i64 },
    BackendUnavailable,
    LockedOut { remaining_secs: i64 },
    EntryTooShort,
    SessionUnavailable,
}

/// Failed attempts before throttling starts, then exponential
/// backoff. In-memory preview counters only — production lockout
/// belongs to the OS stack (PAM faillock, account lockout policy).
pub fn lockout_secs_for(failures: u32) -> i64 {
    match failures {
        0..=2 => 0,
        n => (5i64 << (n - 3).min(6)).min(300),
    }
}

#[derive(Clone, Debug)]
pub struct LoginController {
    pub users: Vec<LoginUser>,
    pub selected: usize,
    pub sessions: Vec<SessionOption>,
    pub selected_session: usize,
    pub entry: CredentialEntry,
    pub phase: LoginPhase,
    pub failures: u32,
    pub lockout_until_unix: i64,
    pub caps_lock_warning: bool,
    pub announcement: String,
}

impl LoginController {
    pub fn new(users: Vec<LoginUser>, sessions: Vec<SessionOption>) -> Self {
        let selected_session = users
            .first()
            .map(|u| u.default_session.min(sessions.len().saturating_sub(1)))
            .unwrap_or(0);
        Self {
            users,
            selected: 0,
            sessions,
            selected_session,
            entry: CredentialEntry::default(),
            phase: LoginPhase::SigningIn,
            failures: 0,
            lockout_until_unix: 0,
            caps_lock_warning: false,
            announcement: "Choose a user and enter a password. Preview only.".into(),
        }
    }

    pub fn current_user(&self) -> Option<&LoginUser> {
        self.users.get(self.selected)
    }
    pub fn current_session(&self) -> Option<&SessionOption> {
        self.sessions.get(self.selected_session)
    }

    pub fn select_user(&mut self, index: usize) -> bool {
        if index >= self.users.len() || self.phase != LoginPhase::SigningIn {
            return false;
        }
        self.selected = index;
        self.entry.clear();
        self.caps_lock_warning = false;
        // Each user remembers their own default session.
        self.selected_session = self.users[index]
            .default_session
            .min(self.sessions.len().saturating_sub(1));
        self.announcement = format!(
            "Signing in as {}. Preview only; nothing is verified.",
            self.users[index].display_name
        );
        true
    }

    pub fn select_session(&mut self, index: usize) -> Result<(), String> {
        let session = self
            .sessions
            .get(index)
            .ok_or_else(|| "no such session".to_string())?;
        if !session.available {
            return Err(format!(
                "{} is unavailable: {}",
                session.label,
                session.unavailable_reason.unwrap_or("not wired")
            ));
        }
        self.selected_session = index;
        if let Some(user) = self.users.get_mut(self.selected) {
            user.default_session = index;
        }
        self.announcement = format!("Session: {}.", session.label);
        Ok(())
    }

    pub fn lockout_remaining(&self, now_unix: i64) -> i64 {
        (self.lockout_until_unix - now_unix).max(0)
    }

    pub fn submit(&mut self, auth: &mut dyn Authenticator, now_unix: i64) -> SubmitResult {
        if self.phase != LoginPhase::SigningIn {
            return SubmitResult::EntryTooShort;
        }
        let remaining = self.lockout_remaining(now_unix);
        if remaining > 0 {
            self.announcement = format!("Too many attempts. Try again in {remaining} seconds.");
            return SubmitResult::LockedOut {
                remaining_secs: remaining,
            };
        }
        if self.entry.len() < ENTRY_MIN {
            self.announcement = "Enter a password first.".into();
            return SubmitResult::EntryTooShort;
        }
        match self.current_session() {
            Some(s) if s.available => {}
            _ => {
                self.announcement = "That session is unavailable in this preview.".into();
                return SubmitResult::SessionUnavailable;
            }
        }
        let user_id = self
            .current_user()
            .map(|u| u.id.clone())
            .unwrap_or_default();
        let outcome = auth.authenticate(&user_id, self.entry.len());
        self.entry.clear();
        match outcome {
            AuthOutcome::AcceptedDemo => {
                self.phase = LoginPhase::SignedInDemo;
                self.failures = 0;
                self.announcement =
                    "Demo sign-in accepted. Nothing was verified and no session was started."
                        .into();
                SubmitResult::AcceptedDemo
            }
            AuthOutcome::Rejected => {
                self.failures += 1;
                let lockout = lockout_secs_for(self.failures);
                if lockout > 0 {
                    self.lockout_until_unix = now_unix + lockout;
                }
                self.announcement = if lockout > 0 {
                    format!("Incorrect entry. Locked out for {lockout} seconds (preview).")
                } else {
                    "Incorrect entry. Try again.".into()
                };
                SubmitResult::Rejected {
                    failures: self.failures,
                    lockout_secs: lockout,
                }
            }
            AuthOutcome::BackendUnavailable => {
                // Fail closed without counting a "failure" against
                // the user: the backend, not the entry, is missing.
                self.announcement =
                    "Sign-in unavailable: no authentication backend is wired (stub).".into();
                SubmitResult::BackendUnavailable
            }
        }
    }

    pub fn sign_out_demo(&mut self) {
        self.phase = LoginPhase::SigningIn;
        self.entry.clear();
        self.announcement = "Signed out of the preview. No session was running.".into();
    }
}

// ---------- power + accessibility stubs ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Restart,
    ShutDown,
}

impl PowerAction {
    pub const ALL: [PowerAction; 3] = [
        PowerAction::Sleep,
        PowerAction::Restart,
        PowerAction::ShutDown,
    ];
    pub fn label(self) -> &'static str {
        match self {
            PowerAction::Sleep => "Sleep",
            PowerAction::Restart => "Restart",
            PowerAction::ShutDown => "Shut down",
        }
    }
    /// A preview window never powers the machine. Every action is
    /// refused with the reason, so the GUI can show honest copy
    /// instead of a dead button.
    pub fn perform_stub(self) -> Result<(), String> {
        Err(format!(
            "{} is disabled in this preview: power actions belong to the OS session manager, not a preview window",
            self.label()
        ))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibilitySettings {
    pub large_text: bool,
    pub high_contrast: bool,
    pub reduce_motion: bool,
    pub screen_reader: bool,
}

pub const KEYBOARD_LAYOUTS: [&str; 4] = ["English (US)", "English (UK)", "Deutsch", "Français"];

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> LoginController {
        let mut users = vec![
            LoginUser::new(
                "roshan",
                "Roshan Kumar Singh",
                AccountKind::Administrator,
                "Last signed in today",
            ),
            LoginUser::new(
                "guest",
                "Guest",
                AccountKind::Guest,
                "No password in this preview",
            ),
        ];
        users[1].default_session = 1;
        LoginController::new(users, default_sessions())
    }

    fn type_entry(c: &mut LoginController, s: &str) {
        for ch in s.chars() {
            c.entry.push(ch);
        }
    }

    #[test]
    fn entry_is_length_only_and_capped() {
        let mut e = CredentialEntry::default();
        for c in "hunter2".chars() {
            e.push(c);
        }
        assert_eq!(e.len(), 7);
        assert_eq!(e.masked(), "•••••••");
        e.backspace();
        assert_eq!(e.len(), 6);
        for _ in 0..200 {
            e.push('x');
        }
        assert_eq!(e.len(), ENTRY_MAX);
        e.clear();
        assert!(e.is_empty());
    }

    #[test]
    fn default_backend_fails_closed_without_blaming_user() {
        let mut c = fixture();
        type_entry(&mut c, "whatever");
        let mut auth = UnavailableAuthenticator;
        assert_eq!(c.submit(&mut auth, 1_000), SubmitResult::BackendUnavailable);
        assert_eq!(c.phase, LoginPhase::SigningIn);
        assert_eq!(c.failures, 0, "missing backend is not a user failure");
        assert!(c.entry.is_empty(), "entry cleared after submit");
        assert!(auth.label().contains("fails closed"));
    }

    #[test]
    fn demo_accepts_and_reject_lockout_backs_off() {
        let mut c = fixture();
        type_entry(&mut c, "x");
        let mut demo = DemoAuthenticator { reject_all: false };
        assert_eq!(c.submit(&mut demo, 1_000), SubmitResult::AcceptedDemo);
        assert_eq!(c.phase, LoginPhase::SignedInDemo);
        c.sign_out_demo();

        let mut reject = DemoAuthenticator { reject_all: true };
        for i in 0..3 {
            type_entry(&mut c, "x");
            let r = c.submit(&mut reject, 2_000 + i);
            assert!(matches!(r, SubmitResult::Rejected { .. }));
        }
        assert_eq!(c.lockout_remaining(2_002), 5);
        type_entry(&mut c, "x");
        assert_eq!(
            c.submit(&mut reject, 2_003),
            SubmitResult::LockedOut { remaining_secs: 4 }
        );
        assert_eq!(lockout_secs_for(3), 5);
        assert_eq!(lockout_secs_for(4), 10);
        assert_eq!(lockout_secs_for(30), 300, "capped");
    }

    #[test]
    fn user_and_session_selection_rules() {
        let mut c = fixture();
        type_entry(&mut c, "secret");
        assert!(c.select_user(1));
        assert!(c.entry.is_empty(), "switching user clears the entry");
        assert_eq!(c.selected_session, 1, "guest default session applied");
        assert!(!c.select_user(99));
        assert!(c.select_session(0).is_ok());
        let err = c.select_session(2).unwrap_err();
        assert!(err.contains("unavailable"), "{err}");
        assert_eq!(c.selected_session, 0, "unavailable session not selected");
        assert_eq!(c.users[0].initials(), "RK");
    }

    #[test]
    fn power_actions_are_refused_stubs() {
        for action in PowerAction::ALL {
            let err = action.perform_stub().unwrap_err();
            assert!(err.contains("disabled in this preview"), "{err}");
        }
    }

    #[test]
    fn empty_entry_never_reaches_authenticator() {
        struct PanicAuth;
        impl Authenticator for PanicAuth {
            fn authenticate(&mut self, _u: &str, _l: usize) -> AuthOutcome {
                panic!("must not be called for an empty entry");
            }
            fn label(&self) -> &'static str {
                "panic"
            }
        }
        let mut c = fixture();
        assert_eq!(c.submit(&mut PanicAuth, 0), SubmitResult::EntryTooShort);
    }
}

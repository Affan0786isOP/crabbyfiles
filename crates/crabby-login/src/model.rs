//! Login / greeter model: users, desktop sessions, masked
//! password/PIN entry, lockout/backoff, power-action planning,
//! language/keyboard selection and accessibility settings.
//!
//! SECURITY BOUNDARY (read before integrating): this module does
//! NOT handle, store or verify real passwords or PINs, and it does
//! not log anyone in. [`CredentialEntry`] deliberately tracks only
//! the *length* of what was typed so the preview can draw masked
//! dots; characters are validated for class and discarded at the
//! input boundary. There is no password buffer, hash, file or log
//! anywhere in this crate. Authentication sits behind the
//! [`LoginAuthenticator`] trait whose only implementations are a
//! fail-closed unavailable stub and a labelled demo stub
//! ("Preview only: does not log you in"). Power actions are
//! *planned and confirmed* here, never executed. Real login
//! belongs to greetd/PAM on Linux, Winlogon credential providers
//! on Windows and loginwindow on macOS — see
//! `docs/LOGIN_SCREEN.md`.
//!
//! All state machines take `now` (Unix seconds) so lockout timing
//! is deterministic in tests.

// ---------- users ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginUser {
    pub username: String,
    pub display_name: String,
    pub uid: u32,
    pub shell: String,
    /// e.g. "Last session: Crabby Shell". Never a credential hint.
    pub hint: String,
    /// True for the labelled sample fallback, false for a real
    /// `/etc/passwd` readout.
    pub sample: bool,
}

impl LoginUser {
    pub fn new(
        username: impl Into<String>,
        display_name: impl Into<String>,
        uid: u32,
        shell: impl Into<String>,
        hint: impl Into<String>,
        sample: bool,
    ) -> Self {
        Self {
            username: username.into(),
            display_name: display_name.into(),
            uid,
            shell: shell.into(),
            hint: hint.into(),
            sample,
        }
    }

    /// Up-to-two-letter avatar initials drawn in a circle.
    pub fn initials(&self) -> String {
        let mut out = String::new();
        for word in self.display_name.split_whitespace().take(2) {
            if let Some(c) = word.chars().next() {
                out.extend(c.to_uppercase());
            }
        }
        if out.is_empty() {
            if let Some(c) = self.username.chars().next() {
                out.extend(c.to_uppercase());
            }
        }
        if out.is_empty() {
            out.push('?');
        }
        out
    }
}

/// Labelled sample users, used only when the real readout finds no
/// login users (or in `--demo` / screenshot QA). Always labelled
/// as sample in the window; never presented as real accounts.
pub fn sample_users() -> Vec<LoginUser> {
    vec![
        LoginUser::new(
            "roshan",
            "Roshan Kumar Singh",
            1000,
            "/bin/bash",
            "Last session: Crabby Shell",
            true,
        ),
        LoginUser::new(
            "family",
            "Family",
            1001,
            "/bin/bash",
            "Last session: Crabby Shell",
            true,
        ),
        LoginUser::new(
            "guest",
            "Guest",
            1002,
            "/bin/bash",
            "Temporary session",
            true,
        ),
    ]
}

// ---------- desktop sessions ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKind {
    Wayland,
    X11,
    /// Sample/fallback entry with no real desktop file behind it.
    Sample,
}

impl SessionKind {
    pub fn label(self) -> &'static str {
        match self {
            SessionKind::Wayland => "Wayland",
            SessionKind::X11 => "X11",
            SessionKind::Sample => "Sample",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopSession {
    /// Desktop-file id (file stem), e.g. `crabby-shell`.
    pub id: String,
    pub name: String,
    pub kind: SessionKind,
    /// `Exec=` line from the desktop file. Model data only: this
    /// crate never executes it.
    pub exec: String,
    /// Source path of the desktop file, or "sample" for fallback.
    pub source: String,
}

impl DesktopSession {
    pub fn sample(id: &str, name: &str, kind: SessionKind) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind,
            exec: String::new(),
            source: "sample".into(),
        }
    }
    pub fn is_sample(&self) -> bool {
        self.source == "sample"
    }
}

/// Labelled sample sessions for when no XDG session files exist
/// on the machine (or in `--demo`).
pub fn sample_sessions() -> Vec<DesktopSession> {
    vec![
        DesktopSession::sample("crabby-shell", "Crabby Shell", SessionKind::Wayland),
        DesktopSession::sample("crabby-shell-x11", "Crabby Shell (X11)", SessionKind::X11),
        DesktopSession::sample("recovery", "Recovery Console", SessionKind::Sample),
    ]
}

// ---------- credential entry (length only, by design) ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialKind {
    Password,
    Pin,
}

impl CredentialKind {
    pub fn label(self) -> &'static str {
        match self {
            CredentialKind::Password => "Password",
            CredentialKind::Pin => "PIN",
        }
    }
    pub fn min_len(self) -> usize {
        match self {
            CredentialKind::Pin => 4,
            CredentialKind::Password => 1,
        }
    }
    pub fn max_len(self) -> usize {
        match self {
            CredentialKind::Pin => 12,
            CredentialKind::Password => 128,
        }
    }
    pub fn other(self) -> Self {
        match self {
            CredentialKind::Pin => CredentialKind::Password,
            CredentialKind::Password => CredentialKind::Pin,
        }
    }
}

/// Masked credential field model. The typed characters are
/// intentionally NOT retained: `push` validates the character
/// class (digits for a PIN, non-control for a password) and
/// increments a counter, then discards the character. A production
/// greeter must hand the real buffer to PAM / the OS stack over a
/// zeroizing, locked-memory path this preview does not implement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialEntry {
    pub kind: CredentialKind,
    len: usize,
}

impl CredentialEntry {
    pub fn new(kind: CredentialKind) -> Self {
        Self { kind, len: 0 }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn push(&mut self, c: char) -> bool {
        let ok = match self.kind {
            CredentialKind::Pin => c.is_ascii_digit(),
            CredentialKind::Password => !c.is_control(),
        };
        if !ok || self.len >= self.kind.max_len() {
            return false;
        }
        self.len += 1;
        true
    }
    pub fn backspace(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.len -= 1;
        true
    }
    pub fn clear(&mut self) {
        self.len = 0;
    }
    /// Switching kind always clears: a PIN must never be silently
    /// reinterpreted as a password or vice versa.
    pub fn set_kind(&mut self, kind: CredentialKind) {
        self.kind = kind;
        self.len = 0;
    }
    pub fn is_submittable(&self) -> bool {
        self.len >= self.kind.min_len()
    }
}

// ---------- lockout / backoff ----------

/// Failed-attempt throttling: first `free_attempts` failures are
/// unthrottled, then `base_secs * 2^n` capped at `max_secs`.
/// Mirrors the shape of PAM `faillock` / Windows account lockout;
/// in production the OS stack owns the real counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockoutPolicy {
    pub free_attempts: u32,
    pub base_secs: i64,
    pub max_secs: i64,
}

impl Default for LockoutPolicy {
    fn default() -> Self {
        Self {
            free_attempts: 3,
            base_secs: 5,
            max_secs: 300,
        }
    }
}

impl LockoutPolicy {
    pub fn delay_after(&self, failures: u32) -> i64 {
        if failures <= self.free_attempts {
            return 0;
        }
        let n = failures - self.free_attempts - 1;
        let mut delay = self.base_secs.max(1);
        for _ in 0..n.min(30) {
            delay = delay.saturating_mul(2);
            if delay >= self.max_secs {
                return self.max_secs;
            }
        }
        delay.min(self.max_secs)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockoutState {
    pub consecutive_failures: u32,
    pub locked_until_unix: Option<i64>,
}

impl LockoutState {
    pub fn remaining_secs(&self, now_unix: i64) -> i64 {
        self.locked_until_unix
            .map(|u| (u - now_unix).max(0))
            .unwrap_or(0)
    }
    pub fn is_locked_out(&self, now_unix: i64) -> bool {
        self.remaining_secs(now_unix) > 0
    }
    pub fn record_failure(&mut self, policy: &LockoutPolicy, now_unix: i64) -> i64 {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let delay = policy.delay_after(self.consecutive_failures);
        self.locked_until_unix = if delay > 0 {
            Some(now_unix + delay)
        } else {
            None
        };
        delay
    }
    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.locked_until_unix = None;
    }
}

// ---------- authenticator boundary ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthOutcome {
    Accepted,
    Rejected,
    /// No backend wired. Never a wrong credential (no lockout
    /// penalty) and never success (fail closed).
    BackendUnavailable,
}

/// The seam where greetd/PAM (Linux), a Winlogon credential
/// provider (Windows) or loginwindow (macOS) plugs in. Note the
/// signature: only the entry *length* crosses it, because this
/// preview never retains the credential. A production backend
/// replaces this trait with one that owns the secure buffer and
/// the PAM conversation; it does not widen this one.
pub trait LoginAuthenticator {
    fn verify(
        &mut self,
        username: &str,
        session_id: &str,
        kind: CredentialKind,
        entry_len: usize,
    ) -> AuthOutcome;
    fn backend_label(&self) -> &'static str;
}

/// Default: no backend, always unavailable, fail closed.
pub struct UnavailableAuthenticator;

impl LoginAuthenticator for UnavailableAuthenticator {
    fn verify(&mut self, _u: &str, _s: &str, _k: CredentialKind, _l: usize) -> AuthOutcome {
        AuthOutcome::BackendUnavailable
    }
    fn backend_label(&self) -> &'static str {
        "Preview only: does not log you in (no auth backend wired)"
    }
}

/// Demo-only stub for previewing the flow. Accepts any submittable
/// entry, or rejects everything when `reject_all` is set (lockout
/// preview). Verifies nothing; must never ship as a real backend.
pub struct DemoAuthenticator {
    pub reject_all: bool,
}

impl LoginAuthenticator for DemoAuthenticator {
    fn verify(&mut self, _u: &str, _s: &str, _k: CredentialKind, _l: usize) -> AuthOutcome {
        if self.reject_all {
            AuthOutcome::Rejected
        } else {
            AuthOutcome::Accepted
        }
    }
    fn backend_label(&self) -> &'static str {
        "Preview only: does not log you in (demo stub, verifies nothing)"
    }
}

// ---------- power menu: plan + confirm, never execute ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Restart,
    ShutDown,
}

impl PowerAction {
    pub fn label(self) -> &'static str {
        match self {
            PowerAction::Sleep => "Sleep",
            PowerAction::Restart => "Restart",
            PowerAction::ShutDown => "Shut down",
        }
    }
    pub fn confirm_label(self) -> &'static str {
        match self {
            PowerAction::Sleep => "Sleep now",
            PowerAction::Restart => "Restart now",
            PowerAction::ShutDown => "Shut down now",
        }
    }
    /// What a production greeter would ask the OS to do (logind /
    /// Winlogon / loginwindow). Shown as a plan; never run here.
    pub fn plan(self) -> &'static str {
        match self {
            PowerAction::Sleep => {
                "Ask logind to suspend (org.freedesktop.login1.Manager.Suspend); \
                 on Windows/macOS the equivalent OS power call. Not executed in this preview."
            }
            PowerAction::Restart => {
                "Ask logind to reboot (org.freedesktop.login1.Manager.Reboot), \
                 honouring inhibitor locks. Not executed in this preview."
            }
            PowerAction::ShutDown => {
                "Ask logind to power off (org.freedesktop.login1.Manager.PowerOff), \
                 honouring inhibitor locks. Not executed in this preview."
            }
        }
    }
    pub fn destructive(self) -> bool {
        matches!(self, PowerAction::Restart | PowerAction::ShutDown)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerPhase {
    Idle,
    /// Awaiting explicit confirmation in an opaque dialog.
    Confirming(PowerAction),
    /// Confirmed, but deliberately not executed (preview).
    PlannedNotExecuted(PowerAction),
}

/// Power menu state machine. Confirmation produces a *plan*, not
/// an action: there is no execution path in this crate at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PowerMenu {
    pub phase: PowerPhase,
    /// Other users with live sessions; a real greeter warns (or
    /// requires auth) before restart/shutdown in that case.
    pub other_sessions: u32,
}

impl Default for PowerMenu {
    fn default() -> Self {
        Self {
            phase: PowerPhase::Idle,
            other_sessions: 0,
        }
    }
}

impl PowerMenu {
    pub fn request(&mut self, action: PowerAction) {
        self.phase = PowerPhase::Confirming(action);
    }
    pub fn cancel(&mut self) {
        self.phase = PowerPhase::Idle;
    }
    /// Confirm the pending action. Returns the plan text. This is
    /// the terminal state — nothing is executed, ever.
    pub fn confirm(&mut self) -> Option<&'static str> {
        match self.phase {
            PowerPhase::Confirming(action) => {
                self.phase = PowerPhase::PlannedNotExecuted(action);
                Some(action.plan())
            }
            _ => None,
        }
    }
    pub fn warning(&self) -> Option<String> {
        match self.phase {
            PowerPhase::Confirming(a) if a.destructive() && self.other_sessions > 0 => {
                Some(format!(
                    "{} other user session(s) are signed in. A real greeter would warn \
                     and may require authentication first.",
                    self.other_sessions
                ))
            }
            _ => None,
        }
    }
}

// ---------- language / keyboard picker (model only) ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocaleOption {
    pub code: &'static str,
    pub name: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyboardLayout {
    pub code: &'static str,
    pub name: &'static str,
}

pub const LOCALES: &[LocaleOption] = &[
    LocaleOption {
        code: "en_US.UTF-8",
        name: "English (US)",
    },
    LocaleOption {
        code: "en_GB.UTF-8",
        name: "English (UK)",
    },
    LocaleOption {
        code: "es_ES.UTF-8",
        name: "Espanol",
    },
    LocaleOption {
        code: "fr_FR.UTF-8",
        name: "Francais",
    },
    LocaleOption {
        code: "de_DE.UTF-8",
        name: "Deutsch",
    },
    LocaleOption {
        code: "hi_IN.UTF-8",
        name: "Hindi",
    },
];

pub const KEYBOARDS: &[KeyboardLayout] = &[
    KeyboardLayout {
        code: "us",
        name: "English (US)",
    },
    KeyboardLayout {
        code: "us-intl",
        name: "English (US, intl.)",
    },
    KeyboardLayout {
        code: "gb",
        name: "English (UK)",
    },
    KeyboardLayout {
        code: "de",
        name: "German",
    },
    KeyboardLayout {
        code: "fr",
        name: "French",
    },
    KeyboardLayout {
        code: "es",
        name: "Spanish",
    },
];

/// Language + keyboard selection model. Selecting here changes
/// only the model (and the labels on screen); applying a layout
/// to the greeter session is compositor/OS work (xkbcommon
/// keymap, `localectl`, per-user AccountsService `Language` /
/// `X11Layout`) and is not done in this preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalePicker {
    pub locale: usize,
    pub keyboard: usize,
}

impl Default for LocalePicker {
    fn default() -> Self {
        Self {
            locale: 0,
            keyboard: 0,
        }
    }
}

impl LocalePicker {
    pub fn cycle_locale(&mut self, forward: bool) {
        self.locale = cycle(self.locale, LOCALES.len(), forward);
    }
    pub fn cycle_keyboard(&mut self, forward: bool) {
        self.keyboard = cycle(self.keyboard, KEYBOARDS.len(), forward);
    }
    pub fn locale(&self) -> &'static LocaleOption {
        &LOCALES[self.locale.min(LOCALES.len() - 1)]
    }
    pub fn keyboard(&self) -> &'static KeyboardLayout {
        &KEYBOARDS[self.keyboard.min(KEYBOARDS.len() - 1)]
    }
    /// Match a `LANG`-style value to a known locale, if present.
    pub fn from_lang(lang: &str) -> Self {
        let mut p = Self::default();
        if let Some(i) = LOCALES.iter().position(|l| l.code == lang) {
            p.locale = i;
        } else if let Some(prefix) = lang.split('.').next() {
            if let Some(i) = LOCALES.iter().position(|l| l.code.starts_with(prefix)) {
                p.locale = i;
            }
        }
        p
    }
}

fn cycle(i: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (i + 1) % len
    } else {
        (i + len - 1) % len
    }
}

// ---------- accessibility ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessibilitySettings {
    pub large_text: bool,
    pub high_contrast: bool,
    pub reduce_motion: bool,
    pub announcements: bool,
    pub screen_reader: bool,
    pub on_screen_keyboard: bool,
    pub magnifier: bool,
}

impl Default for AccessibilitySettings {
    fn default() -> Self {
        Self {
            large_text: false,
            high_contrast: false,
            reduce_motion: false,
            announcements: true,
            screen_reader: false,
            on_screen_keyboard: false,
            magnifier: false,
        }
    }
}

impl AccessibilitySettings {
    pub fn text_scale(&self) -> f32 {
        if self.large_text {
            1.25
        } else {
            1.0
        }
    }
    /// Count of active options, for the agent snapshot (no detail).
    pub fn active_count(&self) -> u32 {
        [
            self.large_text,
            self.high_contrast,
            self.reduce_motion,
            self.announcements,
            self.screen_reader,
            self.on_screen_keyboard,
            self.magnifier,
        ]
        .iter()
        .filter(|b| **b)
        .count() as u32
    }
}

// ---------- greeter controller ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GreeterPhase {
    /// Waiting for a credential.
    Greeter,
    /// Only reachable through the demo stub. No session started.
    SignedInDemo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitResult {
    AcceptedDemo,
    Rejected { failures: u32, lockout_secs: i64 },
    BackendUnavailable,
    LockedOut { remaining_secs: i64 },
    EntryTooShort,
    NoUserSelected,
}

/// Owns users, sessions, selection, masked entry and per-user
/// lockout counters. Switching user or session clears the entry;
/// per-user lockout survives switching within the process.
pub struct GreeterController {
    pub users: Vec<LoginUser>,
    pub sessions: Vec<DesktopSession>,
    pub selected_user: usize,
    pub selected_session: usize,
    pub entry: CredentialEntry,
    pub policy: LockoutPolicy,
    pub phase: GreeterPhase,
    lockouts: Vec<(String, LockoutState)>,
    pub announcement: String,
    /// Where the user list came from, shown honestly in the UI.
    pub users_source: String,
    pub sessions_source: String,
}

impl GreeterController {
    pub fn new(
        users: Vec<LoginUser>,
        sessions: Vec<DesktopSession>,
        users_source: String,
        sessions_source: String,
    ) -> Self {
        Self {
            users,
            sessions,
            selected_user: 0,
            selected_session: 0,
            entry: CredentialEntry::new(CredentialKind::Password),
            policy: LockoutPolicy::default(),
            phase: GreeterPhase::Greeter,
            lockouts: Vec::new(),
            announcement: "Sign in. Choose a user and enter your password.".into(),
            users_source,
            sessions_source,
        }
    }

    pub fn current_user(&self) -> Option<&LoginUser> {
        self.users.get(self.selected_user)
    }
    pub fn current_session(&self) -> Option<&DesktopSession> {
        self.sessions.get(self.selected_session)
    }

    pub fn select_user(&mut self, index: usize) -> bool {
        if index >= self.users.len() || index == self.selected_user {
            return false;
        }
        self.selected_user = index;
        self.entry.clear();
        self.phase = GreeterPhase::Greeter;
        if let Some(u) = self.current_user() {
            self.announcement = format!("Signing in as {}. Enter your password.", u.display_name);
        }
        true
    }

    pub fn select_session(&mut self, index: usize) -> bool {
        if index >= self.sessions.len() || index == self.selected_session {
            return false;
        }
        self.selected_session = index;
        // A session change must not carry a typed entry across.
        self.entry.clear();
        if let Some(s) = self.current_session() {
            self.announcement = format!("Session: {} ({}).", s.name, s.kind.label());
        }
        true
    }

    fn lockout_mut(&mut self, username: &str) -> &mut LockoutState {
        if let Some(pos) = self.lockouts.iter().position(|(id, _)| id == username) {
            &mut self.lockouts[pos].1
        } else {
            self.lockouts
                .push((username.to_string(), LockoutState::default()));
            &mut self.lockouts.last_mut().expect("just pushed").1
        }
    }

    pub fn lockout_state(&self, username: &str) -> LockoutState {
        self.lockouts
            .iter()
            .find(|(id, _)| id == username)
            .map(|(_, s)| *s)
            .unwrap_or_default()
    }

    pub fn current_lockout(&self) -> LockoutState {
        match self.current_user() {
            Some(u) => self.lockout_state(&u.username.clone()),
            None => LockoutState::default(),
        }
    }

    pub fn submit(&mut self, auth: &mut dyn LoginAuthenticator, now_unix: i64) -> SubmitResult {
        let Some(username) = self.current_user().map(|u| u.username.clone()) else {
            return SubmitResult::NoUserSelected;
        };
        let session_id = self
            .current_session()
            .map(|s| s.id.clone())
            .unwrap_or_default();
        let remaining = self.lockout_state(&username).remaining_secs(now_unix);
        if remaining > 0 {
            self.announcement = format!(
                "Too many attempts. Try again in {}.",
                crate::time::format_countdown(remaining)
            );
            return SubmitResult::LockedOut {
                remaining_secs: remaining,
            };
        }
        if !self.entry.is_submittable() {
            self.announcement = format!("Enter at least {} characters.", self.entry.kind.min_len());
            return SubmitResult::EntryTooShort;
        }
        let outcome = auth.verify(&username, &session_id, self.entry.kind, self.entry.len());
        self.entry.clear(); // cleared on every submit path
        match outcome {
            AuthOutcome::Accepted => {
                self.lockout_mut(&username).record_success();
                self.phase = GreeterPhase::SignedInDemo;
                self.announcement =
                    "Preview only: does not log you in. Demo stub accepted the entry.".into();
                SubmitResult::AcceptedDemo
            }
            AuthOutcome::Rejected => {
                let policy = self.policy;
                let state = self.lockout_mut(&username);
                let lockout_secs = state.record_failure(&policy, now_unix);
                let failures = state.consecutive_failures;
                self.announcement = if lockout_secs > 0 {
                    format!(
                        "Incorrect {}. Try again in {}.",
                        self.entry.kind.label(),
                        crate::time::format_countdown(lockout_secs)
                    )
                } else {
                    format!("Incorrect {}. Try again.", self.entry.kind.label())
                };
                SubmitResult::Rejected {
                    failures,
                    lockout_secs,
                }
            }
            AuthOutcome::BackendUnavailable => {
                self.announcement =
                    "Preview only: does not log you in. No authentication backend is wired up."
                        .into();
                SubmitResult::BackendUnavailable
            }
        }
    }

    /// Back to the greeter (demo flow only).
    pub fn sign_out_demo(&mut self) {
        self.phase = GreeterPhase::Greeter;
        self.entry.clear();
        self.announcement = "Sign in. Choose a user and enter your password.".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller() -> GreeterController {
        GreeterController::new(
            sample_users(),
            sample_sessions(),
            "sample".into(),
            "sample".into(),
        )
    }

    struct RejectAuth;
    impl LoginAuthenticator for RejectAuth {
        fn verify(&mut self, _u: &str, _s: &str, _k: CredentialKind, _l: usize) -> AuthOutcome {
            AuthOutcome::Rejected
        }
        fn backend_label(&self) -> &'static str {
            "test reject"
        }
    }

    fn type_pw(c: &mut GreeterController, s: &str) {
        for ch in s.chars() {
            assert!(c.entry.push(ch));
        }
    }

    #[test]
    fn entry_is_length_only_and_kind_rules_apply() {
        let mut e = CredentialEntry::new(CredentialKind::Pin);
        assert!(!e.push('a'));
        for c in "123".chars() {
            assert!(e.push(c));
        }
        assert!(!e.is_submittable());
        assert!(e.push('4') && e.is_submittable());
        e.set_kind(CredentialKind::Password);
        assert_eq!(e.len(), 0, "kind switch clears");
        assert!(e.push('x') && e.push(' '));
        assert!(!e.push('\n'));
        let mut pin = CredentialEntry::new(CredentialKind::Pin);
        for _ in 0..20 {
            pin.push('9');
        }
        assert_eq!(pin.len(), CredentialKind::Pin.max_len());
    }

    #[test]
    fn lockout_backoff_and_per_user_isolation() {
        let policy = LockoutPolicy::default();
        assert_eq!(policy.delay_after(3), 0);
        assert_eq!(policy.delay_after(4), 5);
        assert_eq!(policy.delay_after(5), 10);
        assert_eq!(policy.delay_after(10), 300);
        assert_eq!(policy.delay_after(50), 300);

        let mut c = controller();
        let mut auth = RejectAuth;
        let t0 = 1_000_000;
        for i in 0..4 {
            type_pw(&mut c, "secret");
            let r = c.submit(&mut auth, t0 + i);
            if i < 3 {
                assert_eq!(
                    r,
                    SubmitResult::Rejected {
                        failures: (i + 1) as u32,
                        lockout_secs: 0
                    }
                );
            } else {
                assert_eq!(
                    r,
                    SubmitResult::Rejected {
                        failures: 4,
                        lockout_secs: 5
                    }
                );
            }
            assert_eq!(c.entry.len(), 0);
        }
        // During lockout: refused, no attempt consumed, no extension.
        type_pw(&mut c, "secret");
        assert_eq!(
            c.submit(&mut auth, t0 + 5),
            SubmitResult::LockedOut { remaining_secs: 3 }
        );
        assert_eq!(c.current_lockout().consecutive_failures, 4);
        // Switching user: clean counter there, preserved back here.
        assert!(c.select_user(1));
        assert_eq!(c.current_lockout().consecutive_failures, 0);
        assert!(c.select_user(0));
        assert_eq!(c.current_lockout().consecutive_failures, 4);
        // Demo success resets.
        let mut demo = DemoAuthenticator { reject_all: false };
        type_pw(&mut c, "secret");
        assert_eq!(c.submit(&mut demo, t0 + 100), SubmitResult::AcceptedDemo);
        assert_eq!(c.current_lockout(), LockoutState::default());
        assert_eq!(c.phase, GreeterPhase::SignedInDemo);
    }

    #[test]
    fn unavailable_backend_fails_closed_without_penalty() {
        let mut c = controller();
        let mut auth = UnavailableAuthenticator;
        assert!(auth.backend_label().contains("does not log you in"));
        for i in 0..6 {
            type_pw(&mut c, "secret");
            assert_eq!(
                c.submit(&mut auth, 2_000_000 + i),
                SubmitResult::BackendUnavailable
            );
        }
        assert_eq!(c.phase, GreeterPhase::Greeter);
        assert_eq!(c.current_lockout().consecutive_failures, 0);
    }

    #[test]
    fn session_switch_clears_entry() {
        let mut c = controller();
        type_pw(&mut c, "secret");
        assert!(c.select_session(1));
        assert_eq!(c.entry.len(), 0);
        assert!(!c.select_session(1));
        assert!(!c.select_session(99));
        assert_eq!(c.current_session().unwrap().kind, SessionKind::X11);
    }

    #[test]
    fn power_plan_confirm_never_executes() {
        let mut p = PowerMenu {
            phase: PowerPhase::Idle,
            other_sessions: 2,
        };
        assert_eq!(p.confirm(), None, "nothing pending");
        p.request(PowerAction::ShutDown);
        assert!(p.warning().unwrap().contains("2 other"));
        let plan = p.confirm().unwrap();
        assert!(plan.contains("Not executed"));
        assert_eq!(
            p.phase,
            PowerPhase::PlannedNotExecuted(PowerAction::ShutDown)
        );
        p.request(PowerAction::Sleep);
        assert!(p.warning().is_none(), "sleep is not destructive");
        p.cancel();
        assert_eq!(p.phase, PowerPhase::Idle);
    }

    #[test]
    fn locale_picker_cycles_and_matches_lang() {
        let mut p = LocalePicker::default();
        assert_eq!(p.locale().code, "en_US.UTF-8");
        p.cycle_locale(true);
        assert_eq!(p.locale().code, "en_GB.UTF-8");
        p.cycle_locale(false);
        p.cycle_locale(false);
        assert_eq!(p.locale().code, "hi_IN.UTF-8", "wraps backwards");
        p.cycle_keyboard(true);
        assert_eq!(p.keyboard().code, "us-intl");
        assert_eq!(
            LocalePicker::from_lang("de_DE.UTF-8").locale().code,
            "de_DE.UTF-8"
        );
        assert_eq!(
            LocalePicker::from_lang("de_DE").locale().code,
            "de_DE.UTF-8"
        );
        assert_eq!(
            LocalePicker::from_lang("xx_YY.UTF-8").locale().code,
            "en_US.UTF-8"
        );
    }

    #[test]
    fn initials_and_accessibility() {
        let u = &sample_users()[0];
        assert_eq!(u.initials(), "RK");
        assert_eq!(sample_users()[1].initials(), "F");
        let mut a = AccessibilitySettings::default();
        assert_eq!(a.text_scale(), 1.0);
        a.large_text = true;
        assert_eq!(a.text_scale(), 1.25);
        assert!(a.active_count() >= 2);
    }
}

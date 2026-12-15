//! Lock-screen model: users, notification preview with privacy
//! filtering, media session, battery/network status, credential
//! entry, lockout/backoff, auto-lock policy and accessibility
//! settings.
//!
//! SECURITY BOUNDARY (read before integrating): this module does
//! NOT handle, store or verify real passwords or PINs, and it does
//! not lock any real session. [`CredentialEntry`] deliberately
//! tracks only the *length* of what was typed so the preview can
//! draw masked dots; the characters themselves are discarded at
//! the input boundary. Real verification belongs to the operating
//! system's authentication stack (PAM on Linux, Winlogon
//! credential providers on Windows, loginwindow on macOS) behind
//! the [`Authenticator`] trait, and real session locking belongs
//! to the compositor / OS. See `docs/LOCK_SCREEN.md`.
//!
//! All state machines take `now` (Unix seconds) as a parameter so
//! lockout timing is deterministic in tests.

// ---------- users ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserAccount {
    pub id: String,
    pub display_name: String,
    /// Short hint shown under the name, e.g. "Signed in" /
    /// "2 apps running". Never a credential hint.
    pub session_hint: String,
    pub signed_in: bool,
}

impl UserAccount {
    pub fn new(
        id: impl Into<String>,
        display_name: impl Into<String>,
        session_hint: impl Into<String>,
        signed_in: bool,
    ) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            session_hint: session_hint.into(),
            signed_in,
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
            out.push('?');
        }
        out
    }
}

// ---------- notifications preview ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPrivacy {
    /// App, title and body all shown (opt-in only).
    ShowAll,
    /// App and title shown, body replaced. The safe default for a
    /// lock screen that other people can see.
    HideBody,
    /// Only a count is shown; no app, title or body.
    HideAll,
}

impl NotificationPrivacy {
    pub fn label(self) -> &'static str {
        match self {
            NotificationPrivacy::ShowAll => "Show content",
            NotificationPrivacy::HideBody => "Hide message text",
            NotificationPrivacy::HideAll => "Hide all notifications",
        }
    }
    pub fn next(self) -> Self {
        match self {
            NotificationPrivacy::ShowAll => NotificationPrivacy::HideBody,
            NotificationPrivacy::HideBody => NotificationPrivacy::HideAll,
            NotificationPrivacy::HideAll => NotificationPrivacy::ShowAll,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockNotification {
    pub id: u64,
    pub app: String,
    pub title: String,
    pub body: String,
    pub at_unix: i64,
    /// Sensitive notifications never show a body, even under
    /// [`NotificationPrivacy::ShowAll`] (e.g. one-time codes).
    pub sensitive: bool,
}

/// What the lock screen may render for one notification after the
/// privacy filter. `None` fields must not be drawn or announced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationPreview {
    pub id: u64,
    pub app: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub at_unix: i64,
}

pub fn preview_notification(
    n: &LockNotification,
    privacy: NotificationPrivacy,
) -> NotificationPreview {
    match privacy {
        NotificationPrivacy::HideAll => NotificationPreview {
            id: n.id,
            app: None,
            title: None,
            body: None,
            at_unix: n.at_unix,
        },
        NotificationPrivacy::HideBody => NotificationPreview {
            id: n.id,
            app: Some(n.app.clone()),
            title: Some(n.title.clone()),
            body: None,
            at_unix: n.at_unix,
        },
        NotificationPrivacy::ShowAll => NotificationPreview {
            id: n.id,
            app: Some(n.app.clone()),
            title: Some(n.title.clone()),
            body: if n.sensitive {
                None
            } else {
                Some(n.body.clone())
            },
            at_unix: n.at_unix,
        },
    }
}

/// `now`, `5 min ago`, `2 h ago`, `3 d ago`.
pub fn relative_age(at_unix: i64, now_unix: i64) -> String {
    let secs = (now_unix - at_unix).max(0);
    if secs < 60 {
        "now".into()
    } else if secs < 3600 {
        format!("{} min ago", secs / 60)
    } else if secs < 86_400 {
        format!("{} h ago", secs / 3600)
    } else {
        format!("{} d ago", secs / 86_400)
    }
}

// ---------- media session ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

/// Model of an OS media session (MPRIS on Linux, SMTC on Windows,
/// Now Playing on macOS). Controls here only mutate the model;
/// no real player is driven yet.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSession {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub state: PlaybackState,
    pub position_secs: i64,
    pub duration_secs: i64,
    /// 0..=100.
    pub volume: u8,
    pub can_next: bool,
    pub can_previous: bool,
}

impl MediaSession {
    pub fn toggle(&mut self) {
        self.state = match self.state {
            PlaybackState::Playing => PlaybackState::Paused,
            _ => PlaybackState::Playing,
        };
    }
    pub fn next(&mut self) -> bool {
        if !self.can_next {
            return false;
        }
        self.position_secs = 0;
        true
    }
    pub fn previous(&mut self) -> bool {
        if !self.can_previous {
            return false;
        }
        // Convention: restart the track if well into it.
        self.position_secs = 0;
        true
    }
    pub fn seek(&mut self, position_secs: i64) {
        self.position_secs = position_secs.clamp(0, self.duration_secs.max(0));
    }
    /// Advance while playing; clamps at the end and pauses there.
    pub fn tick(&mut self, elapsed_secs: i64) {
        if self.state != PlaybackState::Playing || elapsed_secs <= 0 {
            return;
        }
        self.position_secs += elapsed_secs;
        if self.position_secs >= self.duration_secs {
            self.position_secs = self.duration_secs.max(0);
            self.state = PlaybackState::Paused;
        }
    }
    pub fn progress(&self) -> f32 {
        if self.duration_secs <= 0 {
            0.0
        } else {
            (self.position_secs as f32 / self.duration_secs as f32).clamp(0.0, 1.0)
        }
    }
    pub fn set_volume(&mut self, volume: i32) {
        self.volume = volume.clamp(0, 100) as u8;
    }
}

/// `3:24` / `1:02:03`.
pub fn format_media_time(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

// ---------- battery / network status ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryState {
    Charging,
    Discharging,
    Full,
    /// Desktop / no battery reported by the OS.
    NoBattery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryStatus {
    /// 0..=100; ignored when `state == NoBattery`.
    pub percent: u8,
    pub state: BatteryState,
    /// Minutes to full (charging) or empty (discharging), if known.
    pub minutes_remaining: Option<i64>,
}

impl BatteryStatus {
    pub fn new(percent: i32, state: BatteryState, minutes_remaining: Option<i64>) -> Self {
        Self {
            percent: percent.clamp(0, 100) as u8,
            state,
            minutes_remaining,
        }
    }
    pub fn is_low(&self) -> bool {
        self.state == BatteryState::Discharging && self.percent <= 20
    }
    pub fn label(&self) -> String {
        match self.state {
            BatteryState::NoBattery => "AC power".into(),
            BatteryState::Full => format!("Battery {}% · full", self.percent),
            BatteryState::Charging => match self.minutes_remaining {
                Some(m) => format!(
                    "Battery {}% · charging, {} to full",
                    self.percent,
                    fmt_mins(m)
                ),
                None => format!("Battery {}% · charging", self.percent),
            },
            BatteryState::Discharging => match self.minutes_remaining {
                Some(m) => format!("Battery {}% · {} left", self.percent, fmt_mins(m)),
                None => format!("Battery {}%", self.percent),
            },
        }
    }
}

fn fmt_mins(m: i64) -> String {
    if m >= 60 {
        format!("{} h {:02} min", m / 60, m % 60)
    } else {
        format!("{m} min")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkKind {
    Wifi,
    Ethernet,
    Offline,
    AirplaneMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkStatus {
    pub kind: NetworkKind,
    /// SSID for Wi-Fi. Shown on the lock screen only because the
    /// user is physically present; never exposed to the agent API.
    pub ssid: Option<String>,
    /// 0..=4 bars for Wi-Fi.
    pub signal_bars: u8,
    pub vpn_active: bool,
}

impl NetworkStatus {
    pub fn label(&self) -> String {
        let base = match self.kind {
            NetworkKind::Wifi => match &self.ssid {
                Some(ssid) => format!("Wi-Fi · {ssid}"),
                None => "Wi-Fi".into(),
            },
            NetworkKind::Ethernet => "Ethernet".into(),
            NetworkKind::Offline => "Offline".into(),
            NetworkKind::AirplaneMode => "Airplane mode".into(),
        };
        if self.vpn_active {
            format!("{base} · VPN on")
        } else {
            base
        }
    }
}

// ---------- credential entry (length only, by design) ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialKind {
    Pin,
    Password,
}

impl CredentialKind {
    pub fn label(self) -> &'static str {
        match self {
            CredentialKind::Pin => "PIN",
            CredentialKind::Password => "Password",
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

/// Masked credential field model.
///
/// The typed characters are intentionally NOT retained: `push`
/// validates the character class (digits for a PIN, non-control
/// for a password) and increments a counter, then discards the
/// character. A production build must hand the real buffer to the
/// OS authentication stack over a zeroizing, locked-memory path
/// that this preview does not implement; see
/// `docs/LOCK_SCREEN.md`.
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
    /// Accept one typed character into the masked field. Returns
    /// false when the character class is wrong or the field is
    /// full. The character itself is never stored.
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
    /// Switching kind always clears the entry: a PIN must never be
    /// silently reinterpreted as a password or vice versa.
    pub fn set_kind(&mut self, kind: CredentialKind) {
        self.kind = kind;
        self.len = 0;
    }
    pub fn is_submittable(&self) -> bool {
        self.len >= self.kind.min_len()
    }
    /// Masked rendering: one dot per character, capped for layout.
    pub fn masked(&self) -> String {
        "●".repeat(self.len.min(24))
    }
}

// ---------- lockout / backoff ----------

/// Failed-attempt throttling. The first `free_attempts` failures
/// are unthrottled; each further failure locks entry for
/// `base_secs * 2^n`, capped at `max_secs`. This mirrors the
/// shape of PAM `faillock` / Windows account-lockout policy; in
/// production the OS stack owns the real counters (they must
/// survive process restart and user switching).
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
    /// Lockout duration after `failures` consecutive failures
    /// (0 while within the free allowance).
    pub fn delay_after(&self, failures: u32) -> i64 {
        if failures <= self.free_attempts {
            return 0;
        }
        let n = failures - self.free_attempts - 1;
        // Saturating exponential backoff, capped.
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
            .map(|until| (until - now_unix).max(0))
            .unwrap_or(0)
    }
    pub fn is_locked_out(&self, now_unix: i64) -> bool {
        self.remaining_secs(now_unix) > 0
    }
    /// Record a rejected attempt. Attempts made while already
    /// locked out are refused by the controller before reaching
    /// here, so they never extend the lockout.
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
    /// No OS authentication backend is wired up. This must never
    /// be treated as a wrong credential (no lockout penalty) and
    /// never as success (fail closed).
    BackendUnavailable,
}

/// The seam where a real OS authentication stack plugs in
/// (PAM conversation, Winlogon credential provider, loginwindow).
/// Note the signature: this preview passes only the entry length,
/// because it never retains the credential. A production backend
/// replaces this trait with one that owns the secure buffer.
pub trait Authenticator {
    fn verify(&mut self, user_id: &str, kind: CredentialKind, entry_len: usize) -> AuthOutcome;
    fn backend_label(&self) -> &'static str;
}

/// Default authenticator: no backend, always unavailable, fail
/// closed. This is what ships until a platform backend exists.
pub struct UnavailableAuthenticator;

impl Authenticator for UnavailableAuthenticator {
    fn verify(&mut self, _user_id: &str, _kind: CredentialKind, _entry_len: usize) -> AuthOutcome {
        AuthOutcome::BackendUnavailable
    }
    fn backend_label(&self) -> &'static str {
        "No authentication backend wired (stub)"
    }
}

/// Demo-only authenticator for previewing the unlock flow. It
/// accepts any submittable entry, or rejects everything when
/// `reject_all` is set (to preview lockout). It verifies nothing
/// and must never be presented as security.
pub struct DemoAuthenticator {
    pub reject_all: bool,
}

impl Authenticator for DemoAuthenticator {
    fn verify(&mut self, _user_id: &str, _kind: CredentialKind, _entry_len: usize) -> AuthOutcome {
        if self.reject_all {
            AuthOutcome::Rejected
        } else {
            AuthOutcome::Accepted
        }
    }
    fn backend_label(&self) -> &'static str {
        "Demo stub: accepts any entry, verifies nothing"
    }
}

// ---------- lock controller ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockPhase {
    Locked,
    /// Only reachable through the demo stub in this preview; a
    /// real unlock hands the session back to the OS.
    UnlockedDemo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitResult {
    AcceptedDemo,
    Rejected { failures: u32, lockout_secs: i64 },
    BackendUnavailable,
    LockedOut { remaining_secs: i64 },
    EntryTooShort,
}

/// Owns the selected user, the masked entry and per-user lockout
/// counters. Switching users clears the entry but preserves each
/// user's lockout state, so switching away and back cannot reset
/// throttling.
pub struct LockController {
    pub users: Vec<UserAccount>,
    pub selected: usize,
    pub entry: CredentialEntry,
    pub policy: LockoutPolicy,
    pub phase: LockPhase,
    lockouts: Vec<(String, LockoutState)>,
    /// Screen-reader style announcement of the last state change.
    pub announcement: String,
}

impl LockController {
    pub fn new(users: Vec<UserAccount>, kind: CredentialKind) -> Self {
        Self {
            users,
            selected: 0,
            entry: CredentialEntry::new(kind),
            policy: LockoutPolicy::default(),
            phase: LockPhase::Locked,
            lockouts: Vec::new(),
            announcement: "Locked. Enter your PIN or password.".into(),
        }
    }

    pub fn current_user(&self) -> Option<&UserAccount> {
        self.users.get(self.selected)
    }

    pub fn select_user(&mut self, index: usize) -> bool {
        if index >= self.users.len() || index == self.selected {
            return false;
        }
        self.selected = index;
        self.entry.clear();
        self.phase = LockPhase::Locked;
        if let Some(u) = self.current_user() {
            self.announcement = format!("Locked. Signing in as {}.", u.display_name);
        }
        true
    }

    fn lockout_mut(&mut self, user_id: &str) -> &mut LockoutState {
        if let Some(pos) = self.lockouts.iter().position(|(id, _)| id == user_id) {
            &mut self.lockouts[pos].1
        } else {
            self.lockouts
                .push((user_id.to_string(), LockoutState::default()));
            &mut self.lockouts.last_mut().expect("just pushed").1
        }
    }

    pub fn lockout_state(&self, user_id: &str) -> LockoutState {
        self.lockouts
            .iter()
            .find(|(id, _)| id == user_id)
            .map(|(_, s)| *s)
            .unwrap_or_default()
    }

    pub fn current_lockout(&self) -> LockoutState {
        match self.current_user() {
            Some(u) => self.lockout_state(&u.id.clone()),
            None => LockoutState::default(),
        }
    }

    pub fn submit(&mut self, auth: &mut dyn Authenticator, now_unix: i64) -> SubmitResult {
        let Some(user_id) = self.current_user().map(|u| u.id.clone()) else {
            return SubmitResult::BackendUnavailable;
        };
        let remaining = self.lockout_state(&user_id).remaining_secs(now_unix);
        if remaining > 0 {
            // Refused before verification: does not extend lockout
            // and does not consume an attempt.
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
        let outcome = auth.verify(&user_id, self.entry.kind, self.entry.len());
        // The entry is cleared on every submit path.
        self.entry.clear();
        match outcome {
            AuthOutcome::Accepted => {
                self.lockout_mut(&user_id).record_success();
                self.phase = LockPhase::UnlockedDemo;
                self.announcement =
                    "Demo unlock accepted. This preview does not lock your session.".into();
                SubmitResult::AcceptedDemo
            }
            AuthOutcome::Rejected => {
                let policy = self.policy;
                let state = self.lockout_mut(&user_id);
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
                // Fail closed, no lockout penalty: the user did
                // nothing wrong, the backend simply is not there.
                self.announcement =
                    "Unlock unavailable: no authentication backend is wired up.".into();
                SubmitResult::BackendUnavailable
            }
        }
    }

    /// Return to the locked preview (demo flow only).
    pub fn relock(&mut self) {
        self.phase = LockPhase::Locked;
        self.entry.clear();
        self.announcement = "Locked. Enter your PIN or password.".into();
    }
}

// ---------- auto-lock policy ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoLockPolicy {
    /// Idle minutes before locking; `None` = never auto-lock.
    pub idle_minutes: Option<u32>,
    pub lock_on_suspend: bool,
    pub lock_on_lid_close: bool,
    /// Seconds after waking/idle during which re-entry needs no
    /// credential. 0 = require authentication immediately.
    pub grace_secs: i64,
    pub privacy: NotificationPrivacy,
    pub show_media_controls: bool,
    pub allow_user_switching: bool,
}

impl Default for AutoLockPolicy {
    fn default() -> Self {
        Self {
            idle_minutes: Some(5),
            lock_on_suspend: true,
            lock_on_lid_close: true,
            grace_secs: 0,
            privacy: NotificationPrivacy::HideBody,
            show_media_controls: true,
            allow_user_switching: true,
        }
    }
}

impl AutoLockPolicy {
    pub fn idle_label(&self) -> String {
        match self.idle_minutes {
            None => "Never".into(),
            Some(1) => "1 minute".into(),
            Some(m) if m % 60 == 0 => format!("{} hour{}", m / 60, if m == 60 { "" } else { "s" }),
            Some(m) => format!("{m} minutes"),
        }
    }
    /// Step through the preset idle timeouts (settings UI).
    pub fn cycle_idle(&mut self, forward: bool) {
        const PRESETS: [Option<u32>; 8] = [
            Some(1),
            Some(2),
            Some(5),
            Some(10),
            Some(15),
            Some(30),
            Some(60),
            None,
        ];
        let pos = PRESETS
            .iter()
            .position(|p| *p == self.idle_minutes)
            .unwrap_or(2);
        let next = if forward {
            (pos + 1) % PRESETS.len()
        } else {
            (pos + PRESETS.len() - 1) % PRESETS.len()
        };
        self.idle_minutes = PRESETS[next];
    }
    pub fn cycle_grace(&mut self) {
        const PRESETS: [i64; 4] = [0, 5, 30, 60];
        let pos = PRESETS
            .iter()
            .position(|p| *p == self.grace_secs)
            .unwrap_or(0);
        self.grace_secs = PRESETS[(pos + 1) % PRESETS.len()];
    }
    pub fn grace_label(&self) -> String {
        if self.grace_secs == 0 {
            "Immediately".into()
        } else {
            format!("After {} s grace", self.grace_secs)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockTrigger {
    IdleTimeout,
    Suspend,
    LidClose,
    Manual,
    /// logind / OS "lock now" signal.
    SystemRequest,
}

/// Decide whether an event should lock the session under `policy`.
/// `idle_secs` is time since last input; `since_lock_secs` is how
/// long ago the session last locked/woke (for the grace window).
pub fn should_lock(
    policy: &AutoLockPolicy,
    trigger: LockTrigger,
    idle_secs: i64,
    since_wake_secs: i64,
) -> bool {
    match trigger {
        LockTrigger::Manual | LockTrigger::SystemRequest => true,
        LockTrigger::Suspend => policy.lock_on_suspend,
        LockTrigger::LidClose => policy.lock_on_lid_close,
        LockTrigger::IdleTimeout => match policy.idle_minutes {
            None => false,
            Some(mins) => idle_secs >= mins as i64 * 60 && since_wake_secs > policy.grace_secs,
        },
    }
}

// ---------- accessibility ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessibilitySettings {
    pub large_text: bool,
    pub high_contrast: bool,
    pub reduce_motion: bool,
    /// Announce state changes (attempts, lockout) to assistive
    /// tech. The preview shows the announcement line on screen.
    pub announcements: bool,
    /// Spoken/keyboard focus order starts on the credential field.
    pub focus_credential_first: bool,
}

impl Default for AccessibilitySettings {
    fn default() -> Self {
        Self {
            large_text: false,
            high_contrast: false,
            reduce_motion: false,
            announcements: true,
            focus_credential_first: true,
        }
    }
}

impl AccessibilitySettings {
    /// Type scale multiplier applied by the GUI.
    pub fn text_scale(&self) -> f32 {
        if self.large_text {
            1.25
        } else {
            1.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn users() -> Vec<UserAccount> {
        vec![
            UserAccount::new("roshan", "Roshan Kumar Singh", "Signed in", true),
            UserAccount::new("guest", "Guest", "Not signed in", false),
        ]
    }

    struct RejectAuth;
    impl Authenticator for RejectAuth {
        fn verify(&mut self, _u: &str, _k: CredentialKind, _l: usize) -> AuthOutcome {
            AuthOutcome::Rejected
        }
        fn backend_label(&self) -> &'static str {
            "test reject"
        }
    }

    fn type_pin(c: &mut LockController, digits: &str) {
        for ch in digits.chars() {
            assert!(c.entry.push(ch));
        }
    }

    #[test]
    fn entry_masking_kind_rules_and_clearing() {
        let mut e = CredentialEntry::new(CredentialKind::Pin);
        assert!(!e.push('a'), "PIN rejects letters");
        assert!(e.push('1') && e.push('2') && e.push('3'));
        assert!(!e.is_submittable(), "3-digit PIN below minimum");
        assert!(e.push('4'));
        assert!(e.is_submittable());
        assert_eq!(e.masked(), "●●●●");
        assert!(e.backspace());
        assert_eq!(e.len(), 3);
        e.set_kind(CredentialKind::Password);
        assert_eq!(e.len(), 0, "kind switch clears entry");
        assert!(e.push('x') && e.push(' '));
        assert!(!e.push('\n'), "password rejects control chars");
        e.clear();
        assert!(e.is_empty() && !e.backspace());
        // Max length is enforced.
        let mut pin = CredentialEntry::new(CredentialKind::Pin);
        for _ in 0..20 {
            pin.push('9');
        }
        assert_eq!(pin.len(), CredentialKind::Pin.max_len());
    }

    #[test]
    fn lockout_backoff_timing_model() {
        let policy = LockoutPolicy::default(); // 3 free, 5s base, 300s cap
        assert_eq!(policy.delay_after(1), 0);
        assert_eq!(policy.delay_after(3), 0);
        assert_eq!(policy.delay_after(4), 5);
        assert_eq!(policy.delay_after(5), 10);
        assert_eq!(policy.delay_after(6), 20);
        assert_eq!(policy.delay_after(7), 40);
        assert_eq!(policy.delay_after(8), 80);
        assert_eq!(policy.delay_after(9), 160);
        assert_eq!(policy.delay_after(10), 300, "capped");
        assert_eq!(policy.delay_after(50), 300, "cap holds, no overflow");

        let mut c = LockController::new(users(), CredentialKind::Pin);
        let mut auth = RejectAuth;
        let t0 = 1_000_000;
        // Three free failures: no lockout.
        for i in 0..3 {
            type_pin(&mut c, "1234");
            assert_eq!(
                c.submit(&mut auth, t0 + i),
                SubmitResult::Rejected {
                    failures: (i + 1) as u32,
                    lockout_secs: 0
                }
            );
            assert_eq!(c.entry.len(), 0, "entry cleared on submit");
        }
        // Fourth failure: 5 s lockout.
        type_pin(&mut c, "1234");
        assert_eq!(
            c.submit(&mut auth, t0 + 10),
            SubmitResult::Rejected {
                failures: 4,
                lockout_secs: 5
            }
        );
        // Submitting during lockout is refused, consumes no
        // attempt and does not extend the deadline.
        type_pin(&mut c, "1234");
        assert_eq!(
            c.submit(&mut auth, t0 + 12),
            SubmitResult::LockedOut { remaining_secs: 3 }
        );
        assert_eq!(c.current_lockout().consecutive_failures, 4);
        assert_eq!(c.current_lockout().locked_until_unix, Some(t0 + 15));
        // After the deadline the next failure doubles to 10 s.
        c.entry.clear();
        type_pin(&mut c, "1234");
        assert_eq!(
            c.submit(&mut auth, t0 + 15),
            SubmitResult::Rejected {
                failures: 5,
                lockout_secs: 10
            }
        );
        // Success resets the counter entirely.
        let mut demo = DemoAuthenticator { reject_all: false };
        type_pin(&mut c, "1234");
        assert_eq!(c.submit(&mut demo, t0 + 100), SubmitResult::AcceptedDemo);
        assert_eq!(c.current_lockout(), LockoutState::default());
        assert_eq!(c.phase, LockPhase::UnlockedDemo);
    }

    #[test]
    fn unavailable_backend_fails_closed_without_penalty() {
        let mut c = LockController::new(users(), CredentialKind::Pin);
        let mut auth = UnavailableAuthenticator;
        for i in 0..6 {
            type_pin(&mut c, "1234");
            assert_eq!(
                c.submit(&mut auth, 2_000_000 + i),
                SubmitResult::BackendUnavailable
            );
        }
        assert_eq!(c.phase, LockPhase::Locked, "never unlocks");
        assert_eq!(
            c.current_lockout().consecutive_failures,
            0,
            "unavailable backend is not the user's fault"
        );
        // Too-short entry never reaches the authenticator.
        type_pin(&mut c, "12");
        assert_eq!(c.submit(&mut auth, 2_000_100), SubmitResult::EntryTooShort);
    }

    #[test]
    fn user_switch_preserves_per_user_lockout() {
        let mut c = LockController::new(users(), CredentialKind::Pin);
        let mut auth = RejectAuth;
        for i in 0..4 {
            type_pin(&mut c, "1234");
            c.submit(&mut auth, 3_000_000 + i);
        }
        assert!(c.current_lockout().is_locked_out(3_000_004));
        type_pin(&mut c, "99");
        assert!(c.select_user(1));
        assert_eq!(c.entry.len(), 0, "switch clears entry");
        assert_eq!(
            c.current_lockout().consecutive_failures,
            0,
            "guest has a clean counter"
        );
        assert!(c.select_user(0));
        assert_eq!(
            c.current_lockout().consecutive_failures,
            4,
            "switching back does not reset throttling"
        );
        assert!(!c.select_user(0), "reselect is a no-op");
        assert!(!c.select_user(99));
    }

    #[test]
    fn notification_privacy_filter() {
        let n = LockNotification {
            id: 1,
            app: "Mail".into(),
            title: "Invoice".into(),
            body: "Your balance is due".into(),
            at_unix: 100,
            sensitive: false,
        };
        let p = preview_notification(&n, NotificationPrivacy::HideBody);
        assert_eq!(p.app.as_deref(), Some("Mail"));
        assert_eq!(p.title.as_deref(), Some("Invoice"));
        assert_eq!(p.body, None, "body hidden by default policy");
        let p = preview_notification(&n, NotificationPrivacy::HideAll);
        assert!(p.app.is_none() && p.title.is_none() && p.body.is_none());
        let p = preview_notification(&n, NotificationPrivacy::ShowAll);
        assert_eq!(p.body.as_deref(), Some("Your balance is due"));
        // Sensitive items never show a body, even in ShowAll.
        let code = LockNotification {
            sensitive: true,
            body: "123456".into(),
            ..n.clone()
        };
        assert_eq!(
            preview_notification(&code, NotificationPrivacy::ShowAll).body,
            None
        );
        assert_eq!(relative_age(100, 130), "now");
        assert_eq!(relative_age(100, 100 + 300), "5 min ago");
        assert_eq!(relative_age(100, 100 + 7200), "2 h ago");
    }

    #[test]
    fn media_controls_model() {
        let mut m = MediaSession {
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            state: PlaybackState::Playing,
            position_secs: 80,
            duration_secs: 214,
            volume: 60,
            can_next: true,
            can_previous: true,
        };
        m.tick(10);
        assert_eq!(m.position_secs, 90);
        m.toggle();
        m.tick(10);
        assert_eq!(m.position_secs, 90, "paused does not advance");
        m.seek(9999);
        assert_eq!(m.position_secs, 214, "seek clamps");
        assert_eq!(m.progress(), 1.0);
        m.toggle();
        m.tick(5);
        assert_eq!(m.state, PlaybackState::Paused, "pauses at end");
        assert!(m.next());
        assert_eq!(m.position_secs, 0);
        m.can_next = false;
        assert!(!m.next());
        m.set_volume(250);
        assert_eq!(m.volume, 100);
        m.set_volume(-5);
        assert_eq!(m.volume, 0);
        assert_eq!(format_media_time(204), "3:24");
        assert_eq!(format_media_time(3723), "1:02:03");
    }

    #[test]
    fn battery_and_network_labels() {
        let b = BatteryStatus::new(82, BatteryState::Discharging, Some(215));
        assert_eq!(b.label(), "Battery 82% · 3 h 35 min left");
        assert!(!b.is_low());
        assert!(BatteryStatus::new(15, BatteryState::Discharging, None).is_low());
        assert!(!BatteryStatus::new(15, BatteryState::Charging, None).is_low());
        assert_eq!(
            BatteryStatus::new(150, BatteryState::Full, None).percent,
            100,
            "percent clamps"
        );
        assert_eq!(
            BatteryStatus::new(0, BatteryState::NoBattery, None).label(),
            "AC power"
        );
        let net = NetworkStatus {
            kind: NetworkKind::Wifi,
            ssid: Some("HomeNet".into()),
            signal_bars: 3,
            vpn_active: true,
        };
        assert_eq!(net.label(), "Wi-Fi · HomeNet · VPN on");
    }

    #[test]
    fn auto_lock_policy_decisions() {
        let mut policy = AutoLockPolicy::default(); // 5 min, suspend+lid on
        assert!(should_lock(&policy, LockTrigger::Manual, 0, 0));
        assert!(should_lock(&policy, LockTrigger::SystemRequest, 0, 0));
        assert!(should_lock(&policy, LockTrigger::Suspend, 0, 0));
        assert!(!should_lock(&policy, LockTrigger::IdleTimeout, 299, 9999));
        assert!(should_lock(&policy, LockTrigger::IdleTimeout, 300, 9999));
        policy.idle_minutes = None;
        assert!(!should_lock(
            &policy,
            LockTrigger::IdleTimeout,
            999_999,
            9999
        ));
        policy.lock_on_suspend = false;
        assert!(!should_lock(&policy, LockTrigger::Suspend, 0, 0));
        // Grace window suppresses idle re-lock right after waking.
        policy.idle_minutes = Some(1);
        policy.grace_secs = 30;
        assert!(!should_lock(&policy, LockTrigger::IdleTimeout, 120, 10));
        assert!(should_lock(&policy, LockTrigger::IdleTimeout, 120, 31));
        // Preset cycling wraps and labels read well.
        let mut p = AutoLockPolicy::default();
        assert_eq!(p.idle_label(), "5 minutes");
        p.cycle_idle(true);
        assert_eq!(p.idle_label(), "10 minutes");
        p.cycle_idle(false);
        assert_eq!(p.idle_label(), "5 minutes");
        assert_eq!(p.grace_label(), "Immediately");
        p.cycle_grace();
        assert_eq!(p.grace_label(), "After 5 s grace");
    }

    #[test]
    fn accessibility_defaults_and_scale() {
        let mut a = AccessibilitySettings::default();
        assert!(a.announcements && a.focus_credential_first);
        assert_eq!(a.text_scale(), 1.0);
        a.large_text = true;
        assert_eq!(a.text_scale(), 1.25);
        assert_eq!(users()[0].initials(), "RK");
        assert_eq!(users()[1].initials(), "G");
    }
}

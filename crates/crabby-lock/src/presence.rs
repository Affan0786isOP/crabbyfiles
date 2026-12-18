//! Idle/presence policy and lock-screen notification privacy
//! planning.
//!
//! This module is a pure planner: it consumes already-collected,
//! bounded observations and returns a decision plus reason codes.
//! It never locks a session, never reads input devices, never
//! handles credentials, and never invents a presence signal. A
//! signal whose state is unknown or unavailable is reported as
//! such and, crucially, does **not** inhibit locking: presence
//! must be positively observed, recently, to defer a lock. That
//! fail-secure default is the whole point of the planner.
//!
//! Notification planning is similarly conservative. Secret
//! notifications never expose title or body on the lock screen
//! under any mode, private notifications expose at most a
//! redacted title (never a body), and overflow/stale summaries
//! carry counts only, never titles, bodies, or sender names.

/// Hard cap on presence signals considered in one evaluation.
pub const MAX_PRESENCE_SIGNALS: usize = 64;
/// Hard cap on notifications considered in one plan.
pub const MAX_PLANNED_NOTIFICATIONS: usize = 256;
/// Hard cap on allowlisted app names retained.
pub const MAX_ALLOWLIST_APPS: usize = 64;
/// Display strings are truncated to this many characters.
pub const MAX_DISPLAY_CHARS: usize = 96;
/// Idle readings above this (7 days) are clamped as hostile or
/// clock-damaged input rather than trusted literally.
pub const MAX_IDLE_SECS: u64 = 7 * 24 * 60 * 60;
/// A presence signal older than this cannot inhibit locking,
/// however it was classified when sampled.
pub const MAX_SIGNAL_AGE_SECS: u64 = 15 * 60;

/// Strip control characters (including bidi overrides and other
/// format characters that can spoof lock-screen text), collapse
/// whitespace, and truncate on a character boundary.
pub fn sanitize_lock_text(raw: &str) -> String {
    let mut out = String::new();
    let mut last_space = true; // also trims leading whitespace
                               // Bounded scan: a hostile megabyte of control characters
                               // must not make sanitizing linear in attacker input.
    for ch in raw.chars().take(8192) {
        if out.chars().count() >= MAX_DISPLAY_CHARS {
            break;
        }
        let spoofy = matches!(ch,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}' | '\u{feff}');
        if ch.is_control() || spoofy {
            continue;
        }
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        out.push(ch);
        last_space = false;
    }
    out.trim_end().to_string()
}

/// Redact obvious contact/secret shapes from text that is about
/// to be shown: e-mail-like tokens and long digit runs (codes,
/// phone numbers, account numbers) become `[redacted]`. This is a
/// second line of defence behind sensitivity classification, not
/// a substitute for it.
pub fn redact_lock_text(raw: &str) -> String {
    let clean = sanitize_lock_text(raw);
    let mut out: Vec<String> = Vec::new();
    for token in clean.split(' ') {
        if token.is_empty() {
            continue;
        }
        let digits = token.chars().filter(|c| c.is_ascii_digit()).count();
        // Any token with alphanumeric text on both sides of '@'
        // is treated as an address, dot or no dot.
        let email_like = token.split_once('@').is_some_and(|(a, b)| {
            a.chars().any(|c| c.is_alphanumeric()) && b.chars().any(|c| c.is_alphanumeric())
        });
        let digit_heavy = digits >= 6 && digits * 2 >= token.chars().count();
        if email_like || digit_heavy {
            out.push("[redacted]".to_string());
        } else {
            out.push(token.to_string());
        }
    }
    out.join(" ")
}

// ------------------------------------------------------------------
// Presence / idle policy
// ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresenceSignalKind {
    KeyboardOrPointer,
    MediaPlayback,
    VoiceOrVideoCall,
    PresentationOrFullscreen,
    ScreenSharing,
    /// Lid closed. A locking trigger, not an inhibitor.
    LidClosed,
    /// System is about to suspend. A locking trigger.
    SuspendImminent,
    /// Proximity/Bluetooth presence. Weak evidence: it may warn
    /// later but never, on its own, blocks a lock indefinitely.
    NearbyDevice,
}

impl PresenceSignalKind {
    pub fn id(self) -> &'static str {
        match self {
            PresenceSignalKind::KeyboardOrPointer => "input",
            PresenceSignalKind::MediaPlayback => "media",
            PresenceSignalKind::VoiceOrVideoCall => "call",
            PresenceSignalKind::PresentationOrFullscreen => "presentation",
            PresenceSignalKind::ScreenSharing => "screen-sharing",
            PresenceSignalKind::LidClosed => "lid-closed",
            PresenceSignalKind::SuspendImminent => "suspend",
            PresenceSignalKind::NearbyDevice => "nearby-device",
        }
    }
    /// Strong inhibitors prove a human is actively using the
    /// session. Nearby-device is deliberately excluded.
    pub fn is_strong_inhibitor(self) -> bool {
        matches!(
            self,
            PresenceSignalKind::KeyboardOrPointer
                | PresenceSignalKind::MediaPlayback
                | PresenceSignalKind::VoiceOrVideoCall
                | PresenceSignalKind::PresentationOrFullscreen
                | PresenceSignalKind::ScreenSharing
        )
    }
    pub fn is_lock_trigger(self) -> bool {
        matches!(
            self,
            PresenceSignalKind::LidClosed | PresenceSignalKind::SuspendImminent
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalState {
    Active,
    Inactive,
    /// The source answered but could not tell. Never inhibits.
    Unknown,
    /// No source exists on this machine/session. Never inhibits,
    /// and is surfaced so the UI can say so honestly.
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceSignal {
    pub kind: PresenceSignalKind,
    pub state: SignalState,
    /// Seconds since this observation was sampled.
    pub age_secs: u64,
    /// Short source label, sanitized on construction.
    pub source: String,
}

impl PresenceSignal {
    pub fn new(kind: PresenceSignalKind, state: SignalState, age_secs: u64, source: &str) -> Self {
        PresenceSignal {
            kind,
            state,
            age_secs,
            source: sanitize_lock_text(source),
        }
    }
    pub fn is_fresh(&self) -> bool {
        self.age_secs <= MAX_SIGNAL_AGE_SECS
    }
    pub fn inhibits(&self) -> bool {
        self.state == SignalState::Active && self.is_fresh() && self.kind.is_strong_inhibitor()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdlePolicy {
    /// Idle seconds after which locking is due. `0` disables
    /// idle locking entirely (triggers still apply).
    pub idle_lock_secs: u64,
    /// Warn this many seconds before the idle deadline.
    pub warn_before_secs: u64,
    /// Extra seconds after the deadline granted only while a
    /// weak signal (nearby device) is freshly active. Strong
    /// inhibitors defer without consuming grace; nothing extends
    /// past `idle_lock_secs + grace_secs` on weak evidence.
    pub weak_grace_secs: u64,
    pub lock_on_lid_close: bool,
    pub lock_on_suspend: bool,
}

impl Default for IdlePolicy {
    fn default() -> Self {
        IdlePolicy {
            idle_lock_secs: 5 * 60,
            warn_before_secs: 30,
            weak_grace_secs: 60,
            lock_on_lid_close: true,
            lock_on_suspend: true,
        }
    }
}

impl IdlePolicy {
    /// Clamp hostile/absurd policy values into a sane envelope.
    /// Warn is capped at half the idle window so a warning can
    /// never be permanently on screen.
    pub fn normalized(self) -> Self {
        let idle = self.idle_lock_secs.min(MAX_IDLE_SECS);
        IdlePolicy {
            idle_lock_secs: idle,
            warn_before_secs: self.warn_before_secs.min(idle / 2),
            weak_grace_secs: self.weak_grace_secs.min(30 * 60),
            lock_on_lid_close: self.lock_on_lid_close,
            lock_on_suspend: self.lock_on_suspend,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceDecision {
    /// Nothing to do; deadline comfortably in the future (or
    /// idle locking disabled and no trigger present).
    StayUnlocked,
    /// Deadline approaching; show the countdown warning.
    Warn,
    /// A strong, fresh inhibitor defers the lock.
    DeferredByPresence,
    /// Weak evidence bought bounded grace past the deadline.
    GracePeriod,
    /// Lock now (deadline reached, or a trigger fired).
    LockNow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresencePlan {
    pub decision: PresenceDecision,
    /// Stable machine-readable reason codes, most important first.
    pub reasons: Vec<&'static str>,
    pub effective_idle_secs: u64,
    pub secs_until_warn: Option<u64>,
    pub secs_until_lock: Option<u64>,
    /// Kinds of fresh strong inhibitors currently deferring.
    pub active_inhibitors: Vec<PresenceSignalKind>,
    /// Signals that could not be determined (unknown/unavailable
    /// or stale). Reported, never treated as presence.
    pub indeterminate: Vec<PresenceSignalKind>,
    /// Signals dropped because the input list exceeded the cap.
    pub dropped_signals: usize,
}

/// Evaluate the idle/presence policy. `idle_secs` is seconds
/// since last input as reported by the compositor/OS; negative
/// or absurd values from a damaged source are clamped by the
/// caller-facing `i64` conversion here.
pub fn evaluate_presence(
    policy: IdlePolicy,
    idle_secs: i64,
    signals: &[PresenceSignal],
) -> PresencePlan {
    let policy = policy.normalized();
    let idle = idle_secs.clamp(0, MAX_IDLE_SECS as i64) as u64;
    let considered = signals.len().min(MAX_PRESENCE_SIGNALS);
    let dropped = signals.len() - considered;
    let signals = &signals[..considered];

    let mut reasons: Vec<&'static str> = Vec::new();
    let mut inhibitors: Vec<PresenceSignalKind> = Vec::new();
    let mut indeterminate: Vec<PresenceSignalKind> = Vec::new();
    let mut weak_fresh = false;
    let mut trigger: Option<&'static str> = None;

    for sig in signals {
        match sig.state {
            SignalState::Unknown | SignalState::Unavailable => {
                if !indeterminate.contains(&sig.kind) {
                    indeterminate.push(sig.kind);
                }
            }
            SignalState::Active if !sig.is_fresh() => {
                // Stale "active" is not presence; say so.
                if !indeterminate.contains(&sig.kind) {
                    indeterminate.push(sig.kind);
                }
            }
            SignalState::Active => {
                if sig.kind == PresenceSignalKind::LidClosed && policy.lock_on_lid_close {
                    trigger = Some("lid-closed");
                } else if sig.kind == PresenceSignalKind::SuspendImminent && policy.lock_on_suspend
                {
                    trigger = Some("suspend-imminent");
                } else if sig.inhibits() && !inhibitors.contains(&sig.kind) {
                    inhibitors.push(sig.kind);
                } else if sig.kind == PresenceSignalKind::NearbyDevice {
                    weak_fresh = true;
                }
            }
            SignalState::Inactive => {}
        }
    }

    if let Some(t) = trigger {
        reasons.push(t);
        // A trigger wins over inhibitors: closing the lid during
        // a call still locks. The inhibitor is still reported.
        if !inhibitors.is_empty() {
            reasons.push("inhibitor-overridden-by-trigger");
        }
        return PresencePlan {
            decision: PresenceDecision::LockNow,
            reasons,
            effective_idle_secs: idle,
            secs_until_warn: None,
            secs_until_lock: Some(0),
            active_inhibitors: inhibitors,
            indeterminate,
            dropped_signals: dropped,
        };
    }

    if policy.idle_lock_secs == 0 {
        reasons.push("idle-lock-disabled");
        return PresencePlan {
            decision: PresenceDecision::StayUnlocked,
            reasons,
            effective_idle_secs: idle,
            secs_until_warn: None,
            secs_until_lock: None,
            active_inhibitors: inhibitors,
            indeterminate,
            dropped_signals: dropped,
        };
    }

    let deadline = policy.idle_lock_secs;
    let warn_at = deadline.saturating_sub(policy.warn_before_secs);

    if !inhibitors.is_empty() && idle >= warn_at {
        reasons.push("presence-inhibitor-active");
        return PresencePlan {
            decision: PresenceDecision::DeferredByPresence,
            reasons,
            effective_idle_secs: idle,
            secs_until_warn: None,
            // Unknown while inhibited; do not promise a time.
            secs_until_lock: None,
            active_inhibitors: inhibitors,
            indeterminate,
            dropped_signals: dropped,
        };
    }

    if idle >= deadline {
        if weak_fresh && idle < deadline.saturating_add(policy.weak_grace_secs) {
            reasons.push("weak-presence-grace");
            let until = deadline + policy.weak_grace_secs - idle;
            return PresencePlan {
                decision: PresenceDecision::GracePeriod,
                reasons,
                effective_idle_secs: idle,
                secs_until_warn: Some(0),
                secs_until_lock: Some(until),
                active_inhibitors: inhibitors,
                indeterminate,
                dropped_signals: dropped,
            };
        }
        reasons.push(if weak_fresh {
            "weak-grace-exhausted"
        } else {
            "idle-deadline-reached"
        });
        return PresencePlan {
            decision: PresenceDecision::LockNow,
            reasons,
            effective_idle_secs: idle,
            secs_until_warn: Some(0),
            secs_until_lock: Some(0),
            active_inhibitors: inhibitors,
            indeterminate,
            dropped_signals: dropped,
        };
    }

    if idle >= warn_at && policy.warn_before_secs > 0 {
        reasons.push("idle-deadline-approaching");
        return PresencePlan {
            decision: PresenceDecision::Warn,
            reasons,
            effective_idle_secs: idle,
            secs_until_warn: Some(0),
            secs_until_lock: Some(deadline - idle),
            active_inhibitors: inhibitors,
            indeterminate,
            dropped_signals: dropped,
        };
    }

    reasons.push("within-idle-window");
    PresencePlan {
        decision: PresenceDecision::StayUnlocked,
        reasons,
        effective_idle_secs: idle,
        secs_until_warn: Some(warn_at.saturating_sub(idle)),
        secs_until_lock: Some(deadline - idle),
        active_inhibitors: inhibitors,
        indeterminate,
        dropped_signals: dropped,
    }
}

// ------------------------------------------------------------------
// Notification privacy planner
// ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sensitivity {
    Public,
    Private,
    /// One-time codes, banking, health: body never shown locked.
    Secret,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivacyMode {
    /// Public title+body and private title shown (still
    /// redacted); private bodies and secret title/body never.
    ShowAll,
    /// App and redacted title shown, body never (the model's
    /// `NotificationPrivacy::HideBody`). Secret titles withheld.
    HideBody,
    /// App name and count only, no titles or bodies.
    ShowAppOnly,
    /// Nothing per-notification; a single count summary.
    HideAll,
    /// Only urgent notifications, app-only unless public.
    UrgentOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationInput {
    pub id: u64,
    pub app: String,
    pub title: String,
    pub body: String,
    pub sensitivity: Sensitivity,
    pub urgent: bool,
    pub age_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivacyConfig {
    pub mode: PrivacyMode,
    pub max_shown: usize,
    pub max_per_app: usize,
    pub stale_after_secs: u64,
    /// Urgent items may appear (app-only) even in HideAll.
    pub urgent_bypasses_hide_all: bool,
    /// Apps allowed one sensitivity step more visibility
    /// (private treated as public). Secret is never upgraded.
    pub allowlisted_apps: Vec<String>,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        PrivacyConfig {
            mode: PrivacyMode::ShowAppOnly,
            max_shown: 5,
            max_per_app: 2,
            stale_after_secs: 24 * 60 * 60,
            urgent_bypasses_hide_all: true,
            allowlisted_apps: Vec::new(),
        }
    }
}

impl PrivacyConfig {
    pub fn normalized(mut self) -> Self {
        self.max_shown = self.max_shown.clamp(1, 20);
        self.max_per_app = self.max_per_app.clamp(1, self.max_shown);
        self.stale_after_secs = self.stale_after_secs.min(30 * 24 * 60 * 60);
        self.allowlisted_apps.truncate(MAX_ALLOWLIST_APPS);
        self.allowlisted_apps = self
            .allowlisted_apps
            .iter()
            .map(|a| sanitize_lock_text(a).to_lowercase())
            .filter(|a| !a.is_empty())
            .collect();
        self.allowlisted_apps.sort();
        self.allowlisted_apps.dedup();
        self
    }
    fn allowlisted(&self, app: &str) -> bool {
        let needle = sanitize_lock_text(app).to_lowercase();
        self.allowlisted_apps.iter().any(|a| *a == needle)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedNotification {
    pub id: u64,
    pub app: String,
    pub title: Option<String>,
    pub body: Option<String>,
    /// True when any content was withheld or redacted.
    pub redacted: bool,
    pub urgent: bool,
    /// Identical app+title items folded into this row (>= 1).
    pub grouped_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationPlan {
    pub shown: Vec<PlannedNotification>,
    pub hidden_count: usize,
    pub stale_count: usize,
    pub overflow_count: usize,
    pub dropped_inputs: usize,
    /// Count-only summary, safe under every mode. `None` when
    /// there is nothing hidden to summarize.
    pub summary: Option<String>,
}

fn effective_sensitivity(cfg: &PrivacyConfig, n: &NotificationInput) -> Sensitivity {
    if n.sensitivity == Sensitivity::Private && cfg.allowlisted(&n.app) {
        Sensitivity::Public
    } else {
        n.sensitivity
    }
}

/// Plan what the lock screen may show. Deterministic ordering:
/// urgent first, then newest, then id, so the same input always
/// renders the same lock screen (no flicker between frames).
pub fn plan_notifications(config: PrivacyConfig, inputs: &[NotificationInput]) -> NotificationPlan {
    let cfg = config.normalized();
    let considered = inputs.len().min(MAX_PLANNED_NOTIFICATIONS);
    let dropped = inputs.len() - considered;
    let inputs = &inputs[..considered];

    let mut stale = 0usize;
    let mut fresh: Vec<&NotificationInput> = Vec::new();
    for n in inputs {
        if cfg.stale_after_secs > 0 && n.age_secs > cfg.stale_after_secs {
            stale += 1;
        } else {
            fresh.push(n);
        }
    }
    fresh.sort_by(|a, b| {
        b.urgent
            .cmp(&a.urgent)
            .then(a.age_secs.cmp(&b.age_secs))
            .then(a.id.cmp(&b.id))
    });

    // Fold exact duplicates (same app, title, sensitivity) into
    // one row with a count, before caps are applied.
    let mut folded: Vec<(&NotificationInput, usize)> = Vec::new();
    for n in fresh {
        let key_app = sanitize_lock_text(&n.app).to_lowercase();
        let key_title = sanitize_lock_text(&n.title).to_lowercase();
        if let Some(slot) = folded.iter_mut().find(|(m, _)| {
            sanitize_lock_text(&m.app).to_lowercase() == key_app
                && sanitize_lock_text(&m.title).to_lowercase() == key_title
                && m.sensitivity == n.sensitivity
                && m.urgent == n.urgent
        }) {
            slot.1 = slot.1.saturating_add(1).min(999);
        } else {
            folded.push((n, 1));
        }
    }

    let mut shown: Vec<PlannedNotification> = Vec::new();
    let mut hidden = 0usize;
    let mut overflow = 0usize;
    let mut per_app: Vec<(String, usize)> = Vec::new();

    for (n, count) in folded {
        let app = sanitize_lock_text(&n.app);
        let app_label = if app.is_empty() {
            "Unknown app".to_string()
        } else {
            app.clone()
        };
        let sens = effective_sensitivity(&cfg, n);
        let visible = match cfg.mode {
            PrivacyMode::ShowAll | PrivacyMode::HideBody | PrivacyMode::ShowAppOnly => true,
            PrivacyMode::HideAll => n.urgent && cfg.urgent_bypasses_hide_all,
            PrivacyMode::UrgentOnly => n.urgent,
        };
        if !visible {
            hidden += count;
            continue;
        }
        let app_key = app_label.to_lowercase();
        let used = per_app
            .iter()
            .find(|(a, _)| *a == app_key)
            .map(|(_, c)| *c)
            .unwrap_or(0);
        if shown.len() >= cfg.max_shown || used >= cfg.max_per_app {
            overflow += count;
            continue;
        }
        if let Some(slot) = per_app.iter_mut().find(|(a, _)| *a == app_key) {
            slot.1 += 1;
        } else {
            per_app.push((app_key, 1));
        }

        let (title, body, redacted) = match cfg.mode {
            PrivacyMode::ShowAll => match sens {
                Sensitivity::Public => (
                    Some(redact_lock_text(&n.title)),
                    Some(redact_lock_text(&n.body)),
                    redact_lock_text(&n.title) != sanitize_lock_text(&n.title)
                        || redact_lock_text(&n.body) != sanitize_lock_text(&n.body),
                ),
                Sensitivity::Private => (Some(redact_lock_text(&n.title)), None, true),
                Sensitivity::Secret => (None, None, true),
            },
            PrivacyMode::HideBody => match sens {
                Sensitivity::Secret => (None, None, true),
                _ => (Some(redact_lock_text(&n.title)), None, true),
            },
            // App-only, urgent-only and hide-all bypass rows never
            // carry titles/bodies except a public urgent title.
            PrivacyMode::UrgentOnly if sens == Sensitivity::Public => {
                (Some(redact_lock_text(&n.title)), None, true)
            }
            _ => (None, None, true),
        };
        // Empty strings render as nothing; normalize to None.
        let title = title.filter(|t| !t.is_empty());
        let body = body.filter(|b| !b.is_empty());
        shown.push(PlannedNotification {
            id: n.id,
            app: app_label,
            title,
            body,
            redacted,
            urgent: n.urgent,
            grouped_count: count,
        });
    }

    let hidden_total = hidden + overflow;
    let summary = if hidden_total > 0 {
        Some(format!(
            "{} more notification{} hidden while locked",
            hidden_total,
            if hidden_total == 1 { "" } else { "s" }
        ))
    } else {
        None
    };
    NotificationPlan {
        shown,
        hidden_count: hidden,
        stale_count: stale,
        overflow_count: overflow,
        dropped_inputs: dropped,
        summary,
    }
}

// ------------------------------------------------------------------
// Bridges to the existing lock model (no new behaviour invented:
// these only translate types the crate already has).
// ------------------------------------------------------------------

use crate::model::{AutoLockPolicy, LockNotification, NotificationPrivacy};
use crate::persist::{IdleDecision, LockInhibitor, WARN_BEFORE_LOCK_SECS};

impl IdlePolicy {
    /// Translate the persisted auto-lock policy. `idle_minutes:
    /// None` disables idle locking (triggers still apply). The
    /// model's `grace_secs` is a re-entry grace, a different
    /// concept from weak-presence grace, so it is deliberately
    /// not mapped onto `weak_grace_secs`.
    pub fn from_auto_lock(policy: &AutoLockPolicy) -> Self {
        IdlePolicy {
            idle_lock_secs: policy.idle_minutes.map(|m| u64::from(m) * 60).unwrap_or(0),
            warn_before_secs: WARN_BEFORE_LOCK_SECS.max(0) as u64,
            ..IdlePolicy::default()
        }
        .normalized()
        .with_triggers(policy)
    }
    fn with_triggers(mut self, policy: &AutoLockPolicy) -> Self {
        self.lock_on_lid_close = policy.lock_on_lid_close;
        self.lock_on_suspend = policy.lock_on_suspend;
        self
    }
}

impl PrivacyConfig {
    /// Translate the model's three-level privacy setting.
    /// `HideBody` maps to the equally named mode; nothing is
    /// upgraded in translation.
    pub fn from_privacy(privacy: NotificationPrivacy) -> Self {
        let mode = match privacy {
            NotificationPrivacy::ShowAll => PrivacyMode::ShowAll,
            NotificationPrivacy::HideBody => PrivacyMode::HideBody,
            NotificationPrivacy::HideAll => PrivacyMode::HideAll,
        };
        PrivacyConfig {
            mode,
            ..PrivacyConfig::default()
        }
    }
}

impl NotificationInput {
    /// Translate a model notification. Sensitivity is
    /// fail-closed: `sensitive` becomes [`Sensitivity::Secret`]
    /// and everything else [`Sensitivity::Private`] — the model
    /// has no "known public" flag, so none is invented. A
    /// timestamp in the future (clock damage) ages as 0, never
    /// as a negative that could bypass staleness.
    pub fn from_lock_notification(n: &LockNotification, now_unix: i64, urgent: bool) -> Self {
        NotificationInput {
            id: n.id,
            app: n.app.clone(),
            title: n.title.clone(),
            body: n.body.clone(),
            sensitivity: if n.sensitive {
                Sensitivity::Secret
            } else {
                Sensitivity::Private
            },
            urgent,
            age_secs: now_unix.saturating_sub(n.at_unix).max(0) as u64,
        }
    }
}

impl PresenceSignal {
    /// Translate a persisted inhibitor. An expired inhibitor is
    /// reported inactive, not dropped, so the UI can show it
    /// lapsed. Trigger kinds (lid/suspend) are rejected: an
    /// inhibitor must never masquerade as a lock trigger.
    pub fn from_inhibitor(
        inhibitor: &LockInhibitor,
        kind: PresenceSignalKind,
        now_unix: i64,
    ) -> Option<Self> {
        if kind.is_lock_trigger() {
            return None;
        }
        let state = if inhibitor.expires_at > now_unix {
            SignalState::Active
        } else {
            SignalState::Inactive
        };
        Some(PresenceSignal::new(kind, state, 0, &inhibitor.holder))
    }
}

impl PresencePlan {
    /// Map onto the tracker's existing decision type for
    /// callers that already consume it. Deferred/grace detail
    /// is lost in translation; prefer the plan itself.
    pub fn to_idle_decision(&self) -> IdleDecision {
        match self.decision {
            PresenceDecision::LockNow => IdleDecision::LockNow,
            PresenceDecision::Warn | PresenceDecision::GracePeriod => IdleDecision::Warn {
                in_secs: self.secs_until_lock.unwrap_or(0).min(i64::MAX as u64) as i64,
            },
            PresenceDecision::StayUnlocked | PresenceDecision::DeferredByPresence => {
                IdleDecision::KeepUnlocked
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(kind: PresenceSignalKind, state: SignalState, age: u64) -> PresenceSignal {
        PresenceSignal::new(kind, state, age, "test")
    }
    fn policy() -> IdlePolicy {
        IdlePolicy::default() // 300s idle, 30s warn, 60s grace
    }
    fn notif(id: u64, app: &str, sens: Sensitivity, urgent: bool, age: u64) -> NotificationInput {
        NotificationInput {
            id,
            app: app.into(),
            title: format!("Title {id}"),
            body: "Body text".into(),
            sensitivity: sens,
            urgent,
            age_secs: age,
        }
    }

    #[test]
    fn within_window_stays_unlocked_with_countdowns() {
        let p = evaluate_presence(policy(), 100, &[]);
        assert_eq!(p.decision, PresenceDecision::StayUnlocked);
        assert_eq!(p.secs_until_warn, Some(170));
        assert_eq!(p.secs_until_lock, Some(200));
    }

    #[test]
    fn warn_window_then_lock_at_deadline() {
        assert_eq!(
            evaluate_presence(policy(), 280, &[]).decision,
            PresenceDecision::Warn
        );
        let p = evaluate_presence(policy(), 300, &[]);
        assert_eq!(p.decision, PresenceDecision::LockNow);
        assert_eq!(p.reasons, vec!["idle-deadline-reached"]);
    }

    #[test]
    fn fresh_call_inhibits_past_deadline() {
        let s = [sig(
            PresenceSignalKind::VoiceOrVideoCall,
            SignalState::Active,
            5,
        )];
        let p = evaluate_presence(policy(), 9999, &s);
        assert_eq!(p.decision, PresenceDecision::DeferredByPresence);
        assert_eq!(p.secs_until_lock, None);
        assert_eq!(p.active_inhibitors.len(), 1);
    }

    #[test]
    fn unknown_and_unavailable_never_inhibit() {
        for state in [SignalState::Unknown, SignalState::Unavailable] {
            let s = [sig(PresenceSignalKind::MediaPlayback, state, 0)];
            let p = evaluate_presence(policy(), 400, &s);
            assert_eq!(p.decision, PresenceDecision::LockNow, "{state:?}");
            assert_eq!(p.indeterminate, vec![PresenceSignalKind::MediaPlayback]);
        }
    }

    #[test]
    fn stale_active_signal_does_not_inhibit() {
        let s = [sig(
            PresenceSignalKind::PresentationOrFullscreen,
            SignalState::Active,
            MAX_SIGNAL_AGE_SECS + 1,
        )];
        let p = evaluate_presence(policy(), 400, &s);
        assert_eq!(p.decision, PresenceDecision::LockNow);
        assert_eq!(p.indeterminate.len(), 1);
    }

    #[test]
    fn lid_close_locks_even_during_call() {
        let s = [
            sig(PresenceSignalKind::VoiceOrVideoCall, SignalState::Active, 0),
            sig(PresenceSignalKind::LidClosed, SignalState::Active, 0),
        ];
        let p = evaluate_presence(policy(), 0, &s);
        assert_eq!(p.decision, PresenceDecision::LockNow);
        assert_eq!(p.reasons[0], "lid-closed");
        assert!(p.reasons.contains(&"inhibitor-overridden-by-trigger"));
    }

    #[test]
    fn lid_close_ignored_when_policy_disables_it() {
        let mut pol = policy();
        pol.lock_on_lid_close = false;
        let s = [sig(PresenceSignalKind::LidClosed, SignalState::Active, 0)];
        assert_eq!(
            evaluate_presence(pol, 0, &s).decision,
            PresenceDecision::StayUnlocked
        );
    }

    #[test]
    fn suspend_trigger_and_disabled_idle() {
        let mut pol = policy();
        pol.idle_lock_secs = 0;
        let s = [sig(
            PresenceSignalKind::SuspendImminent,
            SignalState::Active,
            0,
        )];
        assert_eq!(
            evaluate_presence(pol, 99999, &s).decision,
            PresenceDecision::LockNow
        );
        assert_eq!(
            evaluate_presence(pol, 99999, &[]).decision,
            PresenceDecision::StayUnlocked
        );
    }

    #[test]
    fn weak_presence_buys_bounded_grace_only() {
        let s = [sig(
            PresenceSignalKind::NearbyDevice,
            SignalState::Active,
            0,
        )];
        let p = evaluate_presence(policy(), 330, &s);
        assert_eq!(p.decision, PresenceDecision::GracePeriod);
        assert_eq!(p.secs_until_lock, Some(30));
        let p = evaluate_presence(policy(), 360, &s);
        assert_eq!(p.decision, PresenceDecision::LockNow);
        assert_eq!(p.reasons, vec!["weak-grace-exhausted"]);
    }

    #[test]
    fn hostile_idle_and_policy_values_are_clamped() {
        let p = evaluate_presence(policy(), -50, &[]);
        assert_eq!(p.effective_idle_secs, 0);
        let p = evaluate_presence(policy(), i64::MAX, &[]);
        assert_eq!(p.effective_idle_secs, MAX_IDLE_SECS);
        let pol = IdlePolicy {
            idle_lock_secs: u64::MAX,
            warn_before_secs: u64::MAX,
            weak_grace_secs: u64::MAX,
            ..policy()
        }
        .normalized();
        assert_eq!(pol.idle_lock_secs, MAX_IDLE_SECS);
        assert!(pol.warn_before_secs <= pol.idle_lock_secs / 2);
        assert_eq!(pol.weak_grace_secs, 1800);
    }

    #[test]
    fn signal_flood_is_capped_and_reported() {
        let many: Vec<_> = (0..500)
            .map(|_| sig(PresenceSignalKind::MediaPlayback, SignalState::Inactive, 0))
            .collect();
        let p = evaluate_presence(policy(), 0, &many);
        assert_eq!(p.dropped_signals, 500 - MAX_PRESENCE_SIGNALS);
    }

    #[test]
    fn sanitize_strips_spoofing_and_bounds_length() {
        let s = sanitize_lock_text("  hello\u{202e}world\n\t again  ");
        assert_eq!(s, "helloworld again");
        let long = "x".repeat(5000);
        assert_eq!(sanitize_lock_text(&long).chars().count(), MAX_DISPLAY_CHARS);
    }

    #[test]
    fn redact_hides_emails_and_digit_runs() {
        let r = redact_lock_text("code 123456 for a@b.example call 5551234567");
        assert!(!r.contains("123456"), "{r}");
        assert!(!r.contains("a@b.example"), "{r}");
        assert!(r.contains("[redacted]"));
        assert_eq!(redact_lock_text("meeting at 5"), "meeting at 5");
    }

    #[test]
    fn secret_body_never_shown_even_in_show_all() {
        let cfg = PrivacyConfig {
            mode: PrivacyMode::ShowAll,
            ..Default::default()
        };
        let plan = plan_notifications(cfg, &[notif(1, "Bank", Sensitivity::Secret, false, 0)]);
        assert_eq!(plan.shown.len(), 1);
        assert_eq!(plan.shown[0].title, None);
        assert_eq!(plan.shown[0].body, None);
        assert!(plan.shown[0].redacted);
    }

    #[test]
    fn private_shows_title_only_in_show_all() {
        let cfg = PrivacyConfig {
            mode: PrivacyMode::ShowAll,
            ..Default::default()
        };
        let plan = plan_notifications(cfg, &[notif(1, "Mail", Sensitivity::Private, false, 0)]);
        assert!(plan.shown[0].title.is_some());
        assert_eq!(plan.shown[0].body, None);
    }

    #[test]
    fn app_only_mode_hides_all_content() {
        let plan = plan_notifications(
            PrivacyConfig::default(),
            &[notif(1, "Mail", Sensitivity::Public, false, 0)],
        );
        assert_eq!(plan.shown[0].app, "Mail");
        assert_eq!(plan.shown[0].title, None);
        assert_eq!(plan.shown[0].body, None);
    }

    #[test]
    fn hide_all_keeps_only_urgent_bypass() {
        let cfg = PrivacyConfig {
            mode: PrivacyMode::HideAll,
            ..Default::default()
        };
        let inputs = [
            notif(1, "Mail", Sensitivity::Public, false, 0),
            notif(2, "Alarm", Sensitivity::Private, true, 0),
        ];
        let plan = plan_notifications(cfg.clone(), &inputs);
        assert_eq!(plan.shown.len(), 1);
        assert_eq!(plan.shown[0].app, "Alarm");
        assert_eq!(plan.hidden_count, 1);
        assert!(plan.summary.unwrap().contains("1 more"));
        let cfg2 = PrivacyConfig {
            urgent_bypasses_hide_all: false,
            ..cfg
        };
        assert!(plan_notifications(cfg2, &inputs).shown.is_empty());
    }

    #[test]
    fn urgent_only_orders_urgent_first_then_newest() {
        let cfg = PrivacyConfig {
            mode: PrivacyMode::ShowAll,
            max_per_app: 5,
            ..Default::default()
        };
        let inputs = [
            notif(1, "A", Sensitivity::Public, false, 10),
            notif(2, "B", Sensitivity::Public, true, 500),
            notif(3, "C", Sensitivity::Public, false, 5),
        ];
        let plan = plan_notifications(cfg, &inputs);
        let ids: Vec<u64> = plan.shown.iter().map(|n| n.id).collect();
        assert_eq!(ids, vec![2, 3, 1]);
    }

    #[test]
    fn duplicates_fold_and_caps_overflow_without_content() {
        let cfg = PrivacyConfig {
            mode: PrivacyMode::ShowAppOnly,
            max_shown: 2,
            max_per_app: 1,
            ..Default::default()
        };
        let mut dup = notif(1, "Mail", Sensitivity::Private, false, 0);
        dup.title = "Same".into();
        let mut dup2 = dup.clone();
        dup2.id = 2;
        let inputs = [
            dup,
            dup2,
            notif(3, "Mail", Sensitivity::Private, false, 1),
            notif(4, "Chat", Sensitivity::Private, false, 2),
            notif(5, "News", Sensitivity::Public, false, 3),
        ];
        let plan = plan_notifications(cfg, &inputs);
        assert_eq!(plan.shown.len(), 2);
        assert_eq!(plan.shown[0].grouped_count, 2);
        assert!(plan.overflow_count >= 1);
        let summary = plan.summary.unwrap();
        assert!(!summary.contains("Mail") && !summary.contains("Same"));
    }

    #[test]
    fn stale_notifications_are_excluded_and_counted() {
        let cfg = PrivacyConfig {
            stale_after_secs: 60,
            ..Default::default()
        };
        let plan = plan_notifications(
            cfg,
            &[
                notif(1, "Mail", Sensitivity::Public, false, 61),
                notif(2, "Mail", Sensitivity::Public, false, 60),
            ],
        );
        assert_eq!(plan.stale_count, 1);
        assert_eq!(plan.shown.len(), 1);
    }

    #[test]
    fn allowlist_upgrades_private_but_never_secret() {
        let cfg = PrivacyConfig {
            mode: PrivacyMode::ShowAll,
            allowlisted_apps: vec!["Calendar".into()],
            ..Default::default()
        };
        let plan = plan_notifications(
            cfg.clone(),
            &[notif(1, "calendar", Sensitivity::Private, false, 0)],
        );
        assert!(plan.shown[0].body.is_some());
        let plan = plan_notifications(cfg, &[notif(1, "Calendar", Sensitivity::Secret, false, 0)]);
        assert_eq!(plan.shown[0].body, None);
    }

    #[test]
    fn notification_flood_is_capped() {
        let inputs: Vec<_> = (0..1000)
            .map(|i| notif(i, "App", Sensitivity::Public, false, i))
            .collect();
        let plan = plan_notifications(PrivacyConfig::default(), &inputs);
        assert_eq!(plan.dropped_inputs, 1000 - MAX_PLANNED_NOTIFICATIONS);
        assert!(plan.shown.len() <= 5);
    }

    #[test]
    fn empty_and_hostile_app_names_are_labelled() {
        let mut n = notif(1, "\u{202e}\n", Sensitivity::Public, false, 0);
        n.title = "x".repeat(5000);
        let cfg = PrivacyConfig {
            mode: PrivacyMode::ShowAll,
            ..Default::default()
        };
        let plan = plan_notifications(cfg, &[n]);
        assert_eq!(plan.shown[0].app, "Unknown app");
        assert!(plan.shown[0].title.as_ref().unwrap().chars().count() <= MAX_DISPLAY_CHARS);
    }

    #[test]
    fn hide_body_mode_shows_title_never_body_or_secret_title() {
        let cfg = PrivacyConfig {
            mode: PrivacyMode::HideBody,
            ..Default::default()
        };
        let plan = plan_notifications(
            cfg.clone(),
            &[notif(1, "Mail", Sensitivity::Private, false, 0)],
        );
        assert!(plan.shown[0].title.is_some());
        assert_eq!(plan.shown[0].body, None);
        let plan = plan_notifications(cfg, &[notif(1, "Bank", Sensitivity::Secret, false, 0)]);
        assert_eq!(plan.shown[0].title, None);
        assert_eq!(plan.shown[0].body, None);
    }

    #[test]
    fn redact_catches_dotless_addresses_but_not_bare_at() {
        assert!(!redact_lock_text("write to bob@localhost please").contains("bob@"));
        assert_eq!(redact_lock_text("meet @ noon"), "meet @ noon");
    }

    #[test]
    fn sanitize_scan_is_bounded() {
        let hostile = "\u{202e}".repeat(1_000_000);
        assert_eq!(sanitize_lock_text(&hostile), "");
    }

    #[test]
    fn bridges_translate_model_types_fail_closed() {
        let mut policy = AutoLockPolicy::default();
        let idle = IdlePolicy::from_auto_lock(&policy);
        assert_eq!(idle.idle_lock_secs, 300);
        assert!(idle.lock_on_lid_close && idle.lock_on_suspend);
        policy.idle_minutes = None;
        policy.lock_on_lid_close = false;
        let idle = IdlePolicy::from_auto_lock(&policy);
        assert_eq!(idle.idle_lock_secs, 0);
        assert!(!idle.lock_on_lid_close);

        assert_eq!(
            PrivacyConfig::from_privacy(NotificationPrivacy::HideBody).mode,
            PrivacyMode::HideBody
        );
        assert_eq!(
            PrivacyConfig::from_privacy(NotificationPrivacy::HideAll).mode,
            PrivacyMode::HideAll
        );

        let n = LockNotification {
            id: 7,
            app: "Mail".into(),
            title: "Hi".into(),
            body: "secret-ish".into(),
            at_unix: 1_000,
            sensitive: false,
        };
        let input = NotificationInput::from_lock_notification(&n, 900, false);
        assert_eq!(input.sensitivity, Sensitivity::Private); // never invented Public
        assert_eq!(input.age_secs, 0); // future timestamp clamped
        let sensitive = LockNotification {
            sensitive: true,
            ..n.clone()
        };
        assert_eq!(
            NotificationInput::from_lock_notification(&sensitive, 2_000, true).sensitivity,
            Sensitivity::Secret
        );
    }

    #[test]
    fn inhibitor_bridge_expires_and_rejects_triggers() {
        let live = LockInhibitor {
            holder: "video-player".into(),
            reason: "fullscreen".into(),
            expires_at: 2_000,
        };
        let s = PresenceSignal::from_inhibitor(
            &live,
            PresenceSignalKind::PresentationOrFullscreen,
            1_000,
        )
        .unwrap();
        assert!(s.inhibits());
        let expired = PresenceSignal::from_inhibitor(
            &live,
            PresenceSignalKind::PresentationOrFullscreen,
            2_000,
        )
        .unwrap();
        assert_eq!(expired.state, SignalState::Inactive);
        assert!(!expired.inhibits());
        assert!(PresenceSignal::from_inhibitor(&live, PresenceSignalKind::LidClosed, 0).is_none());
    }

    #[test]
    fn plan_maps_to_idle_decision() {
        assert_eq!(
            evaluate_presence(policy(), 400, &[]).to_idle_decision(),
            IdleDecision::LockNow
        );
        assert_eq!(
            evaluate_presence(policy(), 280, &[]).to_idle_decision(),
            IdleDecision::Warn { in_secs: 20 }
        );
        assert_eq!(
            evaluate_presence(policy(), 0, &[]).to_idle_decision(),
            IdleDecision::KeepUnlocked
        );
    }
}

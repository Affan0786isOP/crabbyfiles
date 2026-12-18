//! Session-recovery and account-switch planning for the greeter.
//!
//! Pure planner over bounded, already-collected records. It does
//! not log anyone in, start or kill a session, talk to
//! greetd/PAM/logind, or handle credentials: a plan step that
//! says "authenticate" means the real greeter must run its normal
//! authentication for that account, and this crate neither sees
//! nor checks the secret. Records that are stale, duplicated,
//! malformed, or from an unknown seat are normalized or dropped
//! with the loss reported, never silently trusted.
//!
//! Recovery priorities, in order: resume a healthy existing
//! session for the selected account; switch to an existing
//! session for another account when asked; start fresh; and, when
//! the last session crash-looped, fall back to a labelled safe
//! session instead of retrying the same crashing configuration.

/// Hard cap on session records considered.
pub const MAX_SESSION_RECORDS: usize = 128;
/// Hard cap on account candidates considered.
pub const MAX_ACCOUNT_CANDIDATES: usize = 64;
/// Identifiers/display strings are truncated to this length.
pub const MAX_ID_CHARS: usize = 64;
/// Records older than this are stale history, not live sessions.
pub const DEFAULT_STALE_AFTER_SECS: u64 = 7 * 24 * 60 * 60;

/// Sanitize a display string: strip control/format characters
/// that can spoof a greeter, collapse whitespace, bound length.
pub fn sanitize_greeter_text(raw: &str) -> String {
    let mut out = String::new();
    let mut last_space = true;
    // Bounded scan against hostile megabyte inputs.
    for ch in raw.chars().take(8192) {
        if out.chars().count() >= MAX_ID_CHARS {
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

/// Normalize an account/session identifier. Only a conservative
/// charset survives (`[A-Za-z0-9._-]`); anything else makes the
/// identifier invalid rather than being quietly rewritten into a
/// different account's name.
pub fn normalize_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_ID_CHARS {
        return None;
    }
    if trimmed.starts_with(['-', '.']) {
        return None;
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionState {
    Running,
    /// Running but locked; resuming requires authentication.
    Locked,
    /// Ended cleanly (logout). History only.
    Ended,
    /// Ended abnormally. Counts toward crash-loop detection.
    Crashed,
    /// The source could not determine the state. Never resumed
    /// blind; surfaced as unavailable.
    Unknown,
}

impl SessionState {
    pub fn is_live(self) -> bool {
        matches!(self, SessionState::Running | SessionState::Locked)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRecord {
    pub session_id: String,
    pub account_id: String,
    /// Desktop/session name, e.g. "Crabby Shell". Display only;
    /// never executed by this crate.
    pub desktop: String,
    pub state: SessionState,
    pub seat: String,
    /// Seconds since the record was last confirmed.
    pub age_secs: u64,
    /// Consecutive abnormal exits for this account+desktop.
    pub consecutive_crashes: u32,
    /// The session reported unsaved work when last seen. A hint
    /// for warnings, never proof of data loss.
    pub unsaved_hint: bool,
}

impl SessionRecord {
    /// Validate and normalize a raw record; `None` when the
    /// identifiers are unusable.
    pub fn normalized(mut self) -> Option<Self> {
        self.session_id = normalize_id(&self.session_id)?;
        self.account_id = normalize_id(&self.account_id)?;
        self.desktop = sanitize_greeter_text(&self.desktop);
        if self.desktop.is_empty() {
            self.desktop = "Unknown session".to_string();
        }
        self.seat = normalize_id(&self.seat).unwrap_or_else(|| "seat0".to_string());
        self.consecutive_crashes = self.consecutive_crashes.min(10_000);
        Some(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountCandidate {
    pub account_id: String,
    pub display_name: String,
    pub enabled: bool,
    /// Seconds since this account last signed in, if known.
    pub last_signin_age_secs: Option<u64>,
}

impl AccountCandidate {
    pub fn normalized(mut self) -> Option<Self> {
        self.account_id = normalize_id(&self.account_id)?;
        self.display_name = sanitize_greeter_text(&self.display_name);
        if self.display_name.is_empty() {
            self.display_name = self.account_id.clone();
        }
        Some(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryConfig {
    /// Consecutive crashes at/above which safe fallback is used.
    pub crash_loop_threshold: u32,
    pub stale_after_secs: u64,
    /// Prefer resuming an existing live session over a new one.
    pub prefer_resume: bool,
    /// Allow planning a switch to another account's locked
    /// session (still requires that account's authentication).
    pub allow_switch_to_locked: bool,
    /// Allow a second concurrent session for an account that
    /// already has a live one on this seat.
    pub allow_second_session: bool,
}

impl Default for RecoveryConfig {
    fn default() -> Self {
        RecoveryConfig {
            crash_loop_threshold: 3,
            stale_after_secs: DEFAULT_STALE_AFTER_SECS,
            prefer_resume: true,
            allow_switch_to_locked: true,
            allow_second_session: false,
        }
    }
}

impl RecoveryConfig {
    pub fn normalized(self) -> Self {
        RecoveryConfig {
            crash_loop_threshold: self.crash_loop_threshold.clamp(1, 100),
            stale_after_secs: self.stale_after_secs.min(365 * 24 * 60 * 60),
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryAction {
    /// Resume the target account's existing live session.
    ResumeExisting,
    /// Start a fresh session for the target account.
    StartNew,
    /// Switch the seat to another account's existing session.
    SwitchAccount,
    /// Crash loop: offer the labelled safe/fallback session.
    SafeFallback,
    /// No usable account/session; greeter must say so honestly.
    Unavailable,
    /// Already on the requested account/session; nothing to do.
    NoAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanStep {
    /// Run normal authentication for the target account. This
    /// crate never sees the credential.
    AuthenticateTarget,
    /// Warn that the current session reported unsaved work.
    WarnUnsavedWork,
    /// Lock (do not kill) the current session before switching.
    LockCurrentSession,
    /// Activate the existing session on the seat.
    ActivateExistingSession,
    /// Start a new session with the chosen desktop.
    StartSession,
    /// Start the safe fallback session instead of the crashing one.
    StartSafeSession,
    /// Show the crash-loop explanation before proceeding.
    ExplainCrashLoop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryPlan {
    pub action: RecoveryAction,
    pub target_account: Option<String>,
    pub target_session: Option<String>,
    pub desktop: Option<String>,
    pub steps: Vec<PlanStep>,
    /// Stable machine-readable reason codes.
    pub reasons: Vec<&'static str>,
    /// Human-facing warnings (sanitized, no identifiers beyond
    /// the display names already shown on the greeter).
    pub warnings: Vec<String>,
    pub dropped_records: usize,
    pub stale_records: usize,
    pub duplicate_records: usize,
}

struct Normalized {
    records: Vec<SessionRecord>,
    dropped: usize,
    stale: usize,
    duplicates: usize,
}

/// Validate, cap, de-duplicate (freshest record per session id
/// wins), and drop stale history. Ended sessions are kept only
/// as crash history within the stale window.
fn normalize_records(cfg: &RecoveryConfig, raw: &[SessionRecord]) -> Normalized {
    let considered = raw.len().min(MAX_SESSION_RECORDS);
    let mut dropped = raw.len() - considered;
    let mut stale = 0usize;
    let mut duplicates = 0usize;
    let mut out: Vec<SessionRecord> = Vec::new();
    for rec in &raw[..considered] {
        let Some(rec) = rec.clone().normalized() else {
            dropped += 1;
            continue;
        };
        if rec.age_secs > cfg.stale_after_secs {
            if rec.state.is_live() {
                // A "live" record nobody has confirmed within
                // the stale window is not proof of a resumable
                // session. Downgrade to unknown (fail-closed:
                // never resumed blind, sign-in not blocked).
                stale += 1;
                let mut rec = rec;
                rec.state = SessionState::Unknown;
                if let Some(slot) = out.iter_mut().find(|r| r.session_id == rec.session_id) {
                    duplicates += 1;
                    if rec.age_secs < slot.age_secs {
                        *slot = rec;
                    }
                } else {
                    out.push(rec);
                }
                continue;
            }
            stale += 1;
            continue;
        }
        if let Some(slot) = out.iter_mut().find(|r| r.session_id == rec.session_id) {
            duplicates += 1;
            if rec.age_secs < slot.age_secs {
                *slot = rec;
            }
            continue;
        }
        out.push(rec);
    }
    Normalized {
        records: out,
        dropped,
        stale,
        duplicates,
    }
}

fn normalize_candidates(raw: &[AccountCandidate]) -> Vec<AccountCandidate> {
    let mut out: Vec<AccountCandidate> = Vec::new();
    for cand in raw.iter().take(MAX_ACCOUNT_CANDIDATES) {
        if let Some(cand) = cand.clone().normalized() {
            if !out.iter().any(|c| c.account_id == cand.account_id) {
                out.push(cand);
            }
        }
    }
    out
}

/// Order candidates for display/default selection: enabled
/// first, then most recent sign-in, then account id (stable).
pub fn order_candidates(candidates: &[AccountCandidate]) -> Vec<AccountCandidate> {
    let mut out = normalize_candidates(candidates);
    out.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then(
                a.last_signin_age_secs
                    .unwrap_or(u64::MAX)
                    .cmp(&b.last_signin_age_secs.unwrap_or(u64::MAX)),
            )
            .then(a.account_id.cmp(&b.account_id))
    });
    out
}

fn crash_looped(cfg: &RecoveryConfig, records: &[SessionRecord], account: &str) -> Option<u32> {
    records
        .iter()
        .filter(|r| r.account_id == account)
        .map(|r| r.consecutive_crashes)
        .max()
        .filter(|&c| c >= cfg.crash_loop_threshold)
}

fn live_session<'a>(
    records: &'a [SessionRecord],
    account: &str,
    seat: &str,
) -> Option<&'a SessionRecord> {
    records
        .iter()
        .filter(|r| r.account_id == account && r.seat == seat && r.state.is_live())
        .min_by_key(|r| r.age_secs)
}

/// Plan sign-in/recovery for `selected_account` (or the best
/// candidate when `None`) on `seat`.
pub fn plan_recovery(
    config: RecoveryConfig,
    records: &[SessionRecord],
    candidates: &[AccountCandidate],
    selected_account: Option<&str>,
    seat: &str,
) -> RecoveryPlan {
    let cfg = config.normalized();
    let seat = normalize_id(seat).unwrap_or_else(|| "seat0".to_string());
    let norm = normalize_records(&cfg, records);
    let ordered = order_candidates(candidates);

    let mut plan = RecoveryPlan {
        action: RecoveryAction::Unavailable,
        target_account: None,
        target_session: None,
        desktop: None,
        steps: Vec::new(),
        reasons: Vec::new(),
        warnings: Vec::new(),
        dropped_records: norm.dropped,
        stale_records: norm.stale,
        duplicate_records: norm.duplicates,
    };

    let target = match selected_account {
        Some(raw) => match normalize_id(raw) {
            Some(id) => ordered.iter().find(|c| c.account_id == id).cloned(),
            None => {
                plan.reasons.push("invalid-account-id");
                return plan;
            }
        },
        None => ordered.iter().find(|c| c.enabled).cloned(),
    };
    let Some(target) = target else {
        plan.reasons.push(if ordered.is_empty() {
            "no-accounts-available"
        } else {
            "selected-account-not-found"
        });
        return plan;
    };
    if !target.enabled {
        plan.reasons.push("account-disabled");
        plan.target_account = Some(target.account_id);
        return plan;
    }
    plan.target_account = Some(target.account_id.clone());

    let live = live_session(&norm.records, &target.account_id, &seat);
    if let Some(session) = live {
        if cfg.prefer_resume {
            plan.action = RecoveryAction::ResumeExisting;
            plan.target_session = Some(session.session_id.clone());
            plan.desktop = Some(session.desktop.clone());
            plan.reasons.push("existing-live-session");
            if session.state == SessionState::Locked {
                plan.steps.push(PlanStep::AuthenticateTarget);
                plan.reasons.push("session-locked");
            }
            plan.steps.push(PlanStep::ActivateExistingSession);
            if session.unsaved_hint {
                plan.warnings.push(format!(
                    "{} reported unsaved work when last seen.",
                    target.display_name
                ));
            }
            return plan;
        }
        if !cfg.allow_second_session {
            plan.reasons.push("second-session-not-allowed");
            plan.target_session = Some(session.session_id.clone());
            plan.desktop = Some(session.desktop.clone());
            plan.action = RecoveryAction::ResumeExisting;
            if session.state == SessionState::Locked {
                plan.steps.push(PlanStep::AuthenticateTarget);
            }
            plan.steps.push(PlanStep::ActivateExistingSession);
            return plan;
        }
    }

    if let Some(crashes) = crash_looped(&cfg, &norm.records, &target.account_id) {
        plan.action = RecoveryAction::SafeFallback;
        plan.reasons.push("crash-loop-detected");
        plan.steps = vec![
            PlanStep::ExplainCrashLoop,
            PlanStep::AuthenticateTarget,
            PlanStep::StartSafeSession,
        ];
        plan.warnings.push(format!(
            "The last session for {} ended abnormally {} times in a row; \
             a safe session is offered instead of retrying it.",
            target.display_name, crashes
        ));
        // Offer the last desktop name for context, labelled in UI.
        plan.desktop = norm
            .records
            .iter()
            .filter(|r| r.account_id == target.account_id)
            .min_by_key(|r| r.age_secs)
            .map(|r| r.desktop.clone());
        return plan;
    }

    // Unknown-state records for the target are honest uncertainty,
    // not a session we may resume or a reason to block sign-in.
    if norm
        .records
        .iter()
        .any(|r| r.account_id == target.account_id && r.state == SessionState::Unknown)
    {
        plan.reasons.push("prior-session-state-unknown");
        plan.warnings
            .push("A previous session could not be checked; starting fresh.".to_string());
    }
    plan.action = RecoveryAction::StartNew;
    plan.reasons.push("no-live-session");
    plan.steps = vec![PlanStep::AuthenticateTarget, PlanStep::StartSession];
    plan.desktop = norm
        .records
        .iter()
        .filter(|r| r.account_id == target.account_id)
        .min_by_key(|r| r.age_secs)
        .map(|r| r.desktop.clone());
    plan
}

/// Plan switching from `current_account` to `target_account` on a
/// seat. Switching never kills the current session; it locks it.
/// Switching to a locked session requires that account's normal
/// authentication and can be disallowed by policy.
pub fn plan_account_switch(
    config: RecoveryConfig,
    records: &[SessionRecord],
    candidates: &[AccountCandidate],
    current_account: Option<&str>,
    target_account: &str,
    seat: &str,
) -> RecoveryPlan {
    let cfg = config.normalized();
    let seat = normalize_id(seat).unwrap_or_else(|| "seat0".to_string());
    let norm = normalize_records(&cfg, records);
    let ordered = order_candidates(candidates);
    let mut plan = RecoveryPlan {
        action: RecoveryAction::Unavailable,
        target_account: None,
        target_session: None,
        desktop: None,
        steps: Vec::new(),
        reasons: Vec::new(),
        warnings: Vec::new(),
        dropped_records: norm.dropped,
        stale_records: norm.stale,
        duplicate_records: norm.duplicates,
    };

    let Some(target_id) = normalize_id(target_account) else {
        plan.reasons.push("invalid-account-id");
        return plan;
    };
    if let Some(current) = current_account {
        if normalize_id(current).as_deref() == Some(target_id.as_str()) {
            plan.action = RecoveryAction::NoAction;
            plan.target_account = Some(target_id);
            plan.reasons.push("already-current-account");
            return plan;
        }
    }
    let Some(target) = ordered.iter().find(|c| c.account_id == target_id) else {
        plan.reasons.push("selected-account-not-found");
        return plan;
    };
    if !target.enabled {
        plan.reasons.push("account-disabled");
        plan.target_account = Some(target_id);
        return plan;
    }
    plan.target_account = Some(target_id.clone());

    // Current session protections come first in the step list.
    let current_live = current_account
        .and_then(normalize_id)
        .and_then(|id| live_session(&norm.records, &id, &seat).cloned());
    if let Some(current) = &current_live {
        if current.unsaved_hint {
            plan.steps.push(PlanStep::WarnUnsavedWork);
            plan.warnings.push(
                "The current session reported unsaved work; it will be locked, not closed."
                    .to_string(),
            );
        }
        plan.steps.push(PlanStep::LockCurrentSession);
    }

    if let Some(session) = live_session(&norm.records, &target_id, &seat) {
        if session.state == SessionState::Locked && !cfg.allow_switch_to_locked {
            plan.reasons.push("switch-to-locked-not-allowed");
            plan.steps.clear();
            return plan;
        }
        plan.action = RecoveryAction::SwitchAccount;
        plan.target_session = Some(session.session_id.clone());
        plan.desktop = Some(session.desktop.clone());
        plan.reasons.push("target-has-live-session");
        if session.state == SessionState::Locked {
            plan.steps.push(PlanStep::AuthenticateTarget);
            plan.reasons.push("session-locked");
        }
        plan.steps.push(PlanStep::ActivateExistingSession);
        return plan;
    }

    if crash_looped(&cfg, &norm.records, &target_id).is_some() {
        plan.action = RecoveryAction::SafeFallback;
        plan.reasons.push("crash-loop-detected");
        plan.steps.push(PlanStep::ExplainCrashLoop);
        plan.steps.push(PlanStep::AuthenticateTarget);
        plan.steps.push(PlanStep::StartSafeSession);
        return plan;
    }

    plan.action = RecoveryAction::StartNew;
    plan.reasons.push("target-has-no-live-session");
    plan.steps.push(PlanStep::AuthenticateTarget);
    plan.steps.push(PlanStep::StartSession);
    plan
}

/// Summary counts for a greeter status line. Counts only; no
/// account names leak into a summary meant for a locked screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionSummary {
    pub live: usize,
    pub locked: usize,
    pub crashed_recently: usize,
    pub unknown: usize,
}

pub fn summarize_sessions(
    config: RecoveryConfig,
    records: &[SessionRecord],
    seat: &str,
) -> SessionSummary {
    let cfg = config.normalized();
    let seat = normalize_id(seat).unwrap_or_else(|| "seat0".to_string());
    let norm = normalize_records(&cfg, records);
    let mut s = SessionSummary::default();
    for r in norm.records.iter().filter(|r| r.seat == seat) {
        match r.state {
            SessionState::Running => s.live += 1,
            SessionState::Locked => {
                s.live += 1;
                s.locked += 1;
            }
            SessionState::Crashed => s.crashed_recently += 1,
            SessionState::Unknown => s.unknown += 1,
            SessionState::Ended => {}
        }
    }
    s
}

// ------------------------------------------------------------------
// Bridges to the existing greeter model.
// ------------------------------------------------------------------

use crate::model::{DesktopSession, LoginUser};

impl AccountCandidate {
    /// Translate a discovered user. Sample/fallback users are
    /// never enabled candidates: they are labelled placeholders,
    /// and planning a real sign-in for one would be a lie.
    pub fn from_login_user(user: &LoginUser, last_signin_age_secs: Option<u64>) -> Self {
        AccountCandidate {
            account_id: user.username.clone(),
            display_name: user.display_name.clone(),
            enabled: !user.sample,
            last_signin_age_secs,
        }
    }
}

/// Translate discovered users, asking `last_signin` for each
/// username's last-sign-in age (`None` when unknown).
pub fn candidates_from_users(
    users: &[LoginUser],
    last_signin: &dyn Fn(&str) -> Option<u64>,
) -> Vec<AccountCandidate> {
    users
        .iter()
        .take(MAX_ACCOUNT_CANDIDATES)
        .map(|u| AccountCandidate::from_login_user(u, last_signin(&u.username)))
        .collect()
}

impl RecoveryPlan {
    /// True when executing this plan requires the target
    /// account's normal authentication first.
    pub fn requires_authentication(&self) -> bool {
        self.steps.contains(&PlanStep::AuthenticateTarget)
    }
    /// True when there is something for the greeter to do
    /// (not unavailable, not already-there).
    pub fn is_actionable(&self) -> bool {
        !matches!(
            self.action,
            RecoveryAction::Unavailable | RecoveryAction::NoAction
        )
    }
}

/// Whether the plan's desktop is among the discovered sessions
/// (matched by sanitized name or desktop-file id). `None` when
/// the plan names no desktop. A plan naming a desktop that no
/// longer exists must be re-planned, not executed blind.
pub fn plan_desktop_known(plan: &RecoveryPlan, sessions: &[DesktopSession]) -> Option<bool> {
    let desktop = plan.desktop.as_ref()?;
    let needle = sanitize_greeter_text(desktop).to_lowercase();
    Some(sessions.iter().any(|s| {
        sanitize_greeter_text(&s.name).to_lowercase() == needle
            || sanitize_greeter_text(&s.id).to_lowercase() == needle
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str, account: &str, state: SessionState, age: u64) -> SessionRecord {
        SessionRecord {
            session_id: id.into(),
            account_id: account.into(),
            desktop: "Crabby Shell".into(),
            state,
            seat: "seat0".into(),
            age_secs: age,
            consecutive_crashes: 0,
            unsaved_hint: false,
        }
    }
    fn cand(id: &str, enabled: bool, last: Option<u64>) -> AccountCandidate {
        AccountCandidate {
            account_id: id.into(),
            display_name: format!("Name {id}"),
            enabled,
            last_signin_age_secs: last,
        }
    }

    #[test]
    fn normalize_id_rejects_spoofing_and_paths() {
        assert_eq!(normalize_id("alice"), Some("alice".into()));
        assert_eq!(normalize_id("alice.smith-2"), Some("alice.smith-2".into()));
        for bad in [
            "",
            " alice/bob",
            "../root",
            "-root",
            ".hidden",
            "a b",
            "a@b",
            "éve",
        ] {
            // Note: leading space trims, then '/' still rejects.
            assert_eq!(normalize_id(bad), None, "{bad:?}");
        }
        assert_eq!(normalize_id(&"a".repeat(65)), None);
    }

    #[test]
    fn sanitize_strips_bidi_and_bounds() {
        assert_eq!(sanitize_greeter_text("Al\u{202e}ice\n"), "Alice");
        assert_eq!(
            sanitize_greeter_text(&"x".repeat(500)).chars().count(),
            MAX_ID_CHARS
        );
    }

    #[test]
    fn resume_locked_session_requires_authentication_step() {
        let records = [rec("s1", "alice", SessionState::Locked, 10)];
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, Some(10))],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::ResumeExisting);
        assert_eq!(
            plan.steps,
            vec![
                PlanStep::AuthenticateTarget,
                PlanStep::ActivateExistingSession
            ]
        );
    }

    #[test]
    fn resume_running_session_needs_no_auth_step() {
        let records = [rec("s1", "alice", SessionState::Running, 10)];
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None)],
            None,
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::ResumeExisting);
        assert_eq!(plan.steps, vec![PlanStep::ActivateExistingSession]);
    }

    #[test]
    fn no_live_session_starts_new_with_last_desktop() {
        let records = [rec("s1", "alice", SessionState::Ended, 100)];
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::StartNew);
        assert_eq!(plan.desktop.as_deref(), Some("Crabby Shell"));
    }

    #[test]
    fn crash_loop_offers_safe_fallback() {
        let mut r = rec("s1", "alice", SessionState::Crashed, 10);
        r.consecutive_crashes = 3;
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &[r],
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::SafeFallback);
        assert!(plan.steps.contains(&PlanStep::StartSafeSession));
        assert!(plan.warnings[0].contains("3 times"));
    }

    #[test]
    fn below_crash_threshold_starts_normally() {
        let mut r = rec("s1", "alice", SessionState::Crashed, 10);
        r.consecutive_crashes = 2;
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &[r],
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::StartNew);
    }

    #[test]
    fn disabled_and_missing_accounts_are_unavailable() {
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &[],
            &[cand("alice", false, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::Unavailable);
        assert_eq!(plan.reasons, vec!["account-disabled"]);
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &[],
            &[cand("alice", true, None)],
            Some("mallory"),
            "seat0",
        );
        assert_eq!(plan.reasons, vec!["selected-account-not-found"]);
        let plan = plan_recovery(RecoveryConfig::default(), &[], &[], None, "seat0");
        assert_eq!(plan.reasons, vec!["no-accounts-available"]);
    }

    #[test]
    fn invalid_selected_id_is_rejected_not_rewritten() {
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &[],
            &[cand("alice", true, None)],
            Some("../alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::Unavailable);
        assert_eq!(plan.reasons, vec!["invalid-account-id"]);
        assert_eq!(plan.target_account, None);
    }

    #[test]
    fn duplicates_keep_freshest_and_stale_history_drops() {
        let records = [
            rec("s1", "alice", SessionState::Ended, 500),
            rec("s1", "alice", SessionState::Locked, 5),
            rec(
                "s2",
                "alice",
                SessionState::Ended,
                DEFAULT_STALE_AFTER_SECS + 1,
            ),
        ];
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::ResumeExisting);
        assert_eq!(plan.duplicate_records, 1);
        assert_eq!(plan.stale_records, 1);
    }

    #[test]
    fn other_seat_session_is_not_resumed_here() {
        let mut r = rec("s1", "alice", SessionState::Running, 5);
        r.seat = "seat1".into();
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &[r],
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::StartNew);
    }

    #[test]
    fn second_session_policy_falls_back_to_resume() {
        let cfg = RecoveryConfig {
            prefer_resume: false,
            allow_second_session: false,
            ..Default::default()
        };
        let records = [rec("s1", "alice", SessionState::Running, 5)];
        let plan = plan_recovery(
            cfg,
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::ResumeExisting);
        assert!(plan.reasons.contains(&"second-session-not-allowed"));
        let cfg2 = RecoveryConfig {
            allow_second_session: true,
            ..cfg
        };
        let plan = plan_recovery(
            cfg2,
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::StartNew);
    }

    #[test]
    fn unknown_prior_state_warns_but_does_not_block() {
        let records = [rec("s1", "alice", SessionState::Unknown, 5)];
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::StartNew);
        assert!(plan.reasons.contains(&"prior-session-state-unknown"));
    }

    #[test]
    fn switch_locks_current_and_authenticates_locked_target() {
        let mut current = rec("s1", "alice", SessionState::Running, 5);
        current.unsaved_hint = true;
        let records = [current, rec("s2", "bob", SessionState::Locked, 5)];
        let plan = plan_account_switch(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None), cand("bob", true, None)],
            Some("alice"),
            "bob",
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::SwitchAccount);
        assert_eq!(
            plan.steps,
            vec![
                PlanStep::WarnUnsavedWork,
                PlanStep::LockCurrentSession,
                PlanStep::AuthenticateTarget,
                PlanStep::ActivateExistingSession,
            ]
        );
    }

    #[test]
    fn switch_to_locked_can_be_disallowed() {
        let cfg = RecoveryConfig {
            allow_switch_to_locked: false,
            ..Default::default()
        };
        let records = [rec("s2", "bob", SessionState::Locked, 5)];
        let plan = plan_account_switch(
            cfg,
            &records,
            &[cand("bob", true, None)],
            Some("alice"),
            "bob",
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::Unavailable);
        assert!(plan.steps.is_empty());
    }

    #[test]
    fn switch_to_self_is_no_action() {
        let plan = plan_account_switch(
            RecoveryConfig::default(),
            &[],
            &[cand("alice", true, None)],
            Some("alice"),
            "alice",
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::NoAction);
    }

    #[test]
    fn switch_to_fresh_account_starts_new() {
        let records = [rec("s1", "alice", SessionState::Running, 5)];
        let plan = plan_account_switch(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None), cand("bob", true, None)],
            Some("alice"),
            "bob",
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::StartNew);
        assert_eq!(plan.steps[0], PlanStep::LockCurrentSession);
    }

    #[test]
    fn candidate_ordering_enabled_then_recent_then_id() {
        let ordered = order_candidates(&[
            cand("carol", true, Some(100)),
            cand("alice", true, Some(100)),
            cand("bob", true, Some(5)),
            cand("dave", false, Some(1)),
            cand("alice", true, Some(1)), // duplicate id dropped
        ]);
        let ids: Vec<&str> = ordered.iter().map(|c| c.account_id.as_str()).collect();
        assert_eq!(ids, vec!["bob", "alice", "carol", "dave"]);
    }

    #[test]
    fn record_flood_is_capped_and_counted() {
        let records: Vec<_> = (0..500)
            .map(|i| rec(&format!("s{i}"), "alice", SessionState::Ended, i))
            .collect();
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.dropped_records, 500 - MAX_SESSION_RECORDS);
    }

    #[test]
    fn malformed_records_drop_without_panic() {
        let records = [
            rec("../evil", "alice", SessionState::Running, 0),
            rec("s1", "al ice", SessionState::Running, 0),
        ];
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.dropped_records, 2);
        assert_eq!(plan.action, RecoveryAction::StartNew);
    }

    #[test]
    fn summary_counts_by_state_and_seat() {
        let mut other = rec("s9", "bob", SessionState::Locked, 0);
        other.seat = "seat1".into();
        let records = [
            rec("s1", "alice", SessionState::Running, 0),
            rec("s2", "bob", SessionState::Locked, 0),
            rec("s3", "carol", SessionState::Crashed, 0),
            rec("s4", "dave", SessionState::Unknown, 0),
            other,
        ];
        let s = summarize_sessions(RecoveryConfig::default(), &records, "seat0");
        assert_eq!(
            s,
            SessionSummary {
                live: 2,
                locked: 1,
                crashed_recently: 1,
                unknown: 1
            }
        );
    }

    #[test]
    fn stale_live_record_is_downgraded_not_resumed() {
        let records = [rec(
            "s1",
            "alice",
            SessionState::Locked,
            DEFAULT_STALE_AFTER_SECS + 1,
        )];
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        assert_eq!(plan.action, RecoveryAction::StartNew);
        assert_eq!(plan.stale_records, 1);
        assert!(plan.reasons.contains(&"prior-session-state-unknown"));
        let s = summarize_sessions(RecoveryConfig::default(), &records, "seat0");
        assert_eq!(s.live, 0);
        assert_eq!(s.unknown, 1);
    }

    #[test]
    fn bridges_sample_users_never_enabled() {
        let users = crate::model::sample_users();
        let cands = candidates_from_users(&users, &|_| Some(10));
        assert!(!cands.is_empty());
        assert!(cands.iter().all(|c| !c.enabled));
        let plan = plan_recovery(RecoveryConfig::default(), &[], &cands, None, "seat0");
        assert_eq!(plan.action, RecoveryAction::Unavailable);
        assert!(!plan.is_actionable());

        let real = LoginUser::new("alice", "Alice A", 1000, "/bin/bash", "", false);
        let cand = AccountCandidate::from_login_user(&real, None);
        assert!(cand.enabled);
        let plan = plan_recovery(RecoveryConfig::default(), &[], &[cand], None, "seat0");
        assert_eq!(plan.action, RecoveryAction::StartNew);
        assert!(plan.is_actionable());
        assert!(plan.requires_authentication());
    }

    #[test]
    fn plan_desktop_known_matches_name_or_id() {
        let records = [rec("s1", "alice", SessionState::Ended, 10)];
        let plan = plan_recovery(
            RecoveryConfig::default(),
            &records,
            &[cand("alice", true, None)],
            Some("alice"),
            "seat0",
        );
        let sessions = crate::model::sample_sessions();
        // Record desktop is "Crabby Shell"; sample set may or may
        // not contain it, so assert consistency both ways.
        let known = plan_desktop_known(&plan, &sessions);
        assert!(known.is_some());
        let empty: Vec<DesktopSession> = Vec::new();
        assert_eq!(plan_desktop_known(&plan, &empty), Some(false));
        let mut no_desktop = plan.clone();
        no_desktop.desktop = None;
        assert_eq!(plan_desktop_known(&no_desktop, &sessions), None);
    }
}

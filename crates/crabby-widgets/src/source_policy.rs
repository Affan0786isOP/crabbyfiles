//! Data-source policy: what a widget card may honestly
//! show, and when its provider may be retried.
//!
//! [`crate::scheduler`] decides *when* a widget is due.
//! This module decides the policy around that: whether a
//! kind has a live source at all, whether last-good data
//! may stay on the card (labelled with its age) or must be
//! replaced by an unavailable notice, how failures are
//! classified, and a circuit breaker plus hourly budget so
//! a broken provider is not hammered by every board
//! surface at once.
//!
//! Honesty rules enforced here:
//! - A kind with no connected provider (weather, media
//!   today) is `NotConnected` forever until a provider
//!   exists; no policy state can promote it to "fresh".
//! - Last-good data is only ever shown with its age, and
//!   only for a bounded grace period; after that the card
//!   must say the data is unavailable, not keep presenting
//!   old numbers as current.
//! - Error text from providers is classified and capped
//!   before it can reach a card or a log; classification
//!   never echoes the raw message back as a label.
//!
//! All time is injected (`now` unix seconds) and all
//! arithmetic saturates, so a hostile or skewed clock
//! cannot wrap a cooldown into the past.

use crate::model::WidgetKind;

/// Where a widget kind's data really comes from today.
/// This mirrors `WidgetKind::data_source` as data instead
/// of prose, so policy can branch on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceClass {
    /// Read live from the operating system / local clock.
    LiveLocal,
    /// Stored on the board itself (notes): always
    /// available, never stale, never retried.
    StoredLocal,
    /// No provider connected yet. The card must say so.
    NotConnected,
}

pub fn source_class(kind: WidgetKind) -> SourceClass {
    match kind {
        WidgetKind::Clock
        | WidgetKind::Calendar
        | WidgetKind::System
        | WidgetKind::Battery
        | WidgetKind::Network => SourceClass::LiveLocal,
        WidgetKind::Notes => SourceClass::StoredLocal,
        WidgetKind::Weather | WidgetKind::Media => SourceClass::NotConnected,
    }
}

/// Classification of a provider failure. Drives retry
/// policy: permanent and permission failures should not be
/// retried on a timer at all (they need a user or a
/// configuration change), transient ones back off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureClass {
    /// Timeout, temporary I/O, provider busy: retry with
    /// backoff.
    Transient,
    /// The thing asked for does not exist / is not
    /// supported on this machine (no battery, no such
    /// interface): retrying on a timer is pointless.
    Permanent,
    /// Permission denied: needs the user to grant access.
    Permission,
    /// Provider not configured (no API key, no location):
    /// needs setup, not retries.
    NotConfigured,
    /// Anything unrecognised. Treated as transient for
    /// retry, but counted separately in health reports so
    /// new failure modes are visible.
    Unknown,
}

impl FailureClass {
    pub fn label(self) -> &'static str {
        match self {
            FailureClass::Transient => "Temporary problem",
            FailureClass::Permanent => "Not available on this device",
            FailureClass::Permission => "Permission needed",
            FailureClass::NotConfigured => "Setup needed",
            FailureClass::Unknown => "Update failed",
        }
    }

    /// Whether a timer-driven retry can ever succeed
    /// without the user changing something first.
    pub fn retryable(self) -> bool {
        matches!(self, FailureClass::Transient | FailureClass::Unknown)
    }
}

/// Longest provider message inspected for classification.
/// Longer messages are truncated before scanning so a
/// hostile provider cannot make classification expensive
/// or smuggle keywords past the cap into a label.
pub const MAX_CLASSIFY_CHARS: usize = 512;

/// Classify a provider error message by bounded,
/// case-insensitive keyword matching. Order matters:
/// permission and configuration are checked before generic
/// transient words, because "permission denied, try again
/// later" must not be retried on a timer.
pub fn classify_failure(message: &str) -> FailureClass {
    let head: String = message
        .chars()
        .take(MAX_CLASSIFY_CHARS)
        .collect::<String>()
        .to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| head.contains(n));
    if has(&[
        "permission denied",
        "access denied",
        "not authorized",
        "unauthorized",
        "forbidden",
        "eacces",
        "eperm",
    ]) {
        return FailureClass::Permission;
    }
    if has(&[
        "not configured",
        "no api key",
        "missing api key",
        "no provider",
        "not connected",
        "no location",
        "setup required",
        "sign in",
    ]) {
        return FailureClass::NotConfigured;
    }
    if has(&[
        "no such",
        "not found",
        "not supported",
        "unsupported",
        "no battery",
        "no such device",
        "does not exist",
        "enodev",
        "enoent",
    ]) {
        return FailureClass::Permanent;
    }
    if has(&[
        "timed out",
        "timeout",
        "temporarily",
        "try again",
        "busy",
        "connection reset",
        "connection refused",
        "network unreachable",
        "eagain",
        "etimedout",
        "interrupted",
    ]) {
        return FailureClass::Transient;
    }
    FailureClass::Unknown
}

/// What a card is allowed to display right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayPolicy {
    /// Show current data, no caveat needed.
    ShowFresh,
    /// Show last-good data, but only together with its age
    /// label (see [`age_label`]).
    ShowLastGoodWithAge,
    /// Show an unavailable notice with this reason; do not
    /// show old numbers.
    ShowUnavailable(FailureClass),
    /// No provider exists: show the honest stub notice.
    ShowNotConnected,
    /// Nothing has loaded yet and nothing has failed:
    /// show a loading state, not zeroes.
    ShowLoading,
}

/// Grace multiplier: last-good data may be shown (with age)
/// for this many refresh intervals after the last success.
/// Beyond it, old numbers are more misleading than an
/// unavailable notice.
pub const LAST_GOOD_GRACE_INTERVALS: u64 = 10;
/// Absolute cap on the grace period, seconds (1 hour),
/// so a slow-interval widget cannot show day-old data.
pub const LAST_GOOD_GRACE_CAP_SECS: i64 = 3600;

/// Decide display policy from source class, last success,
/// last failure and the kind's refresh interval.
///
/// `last_failure` is `(unix_secs, class)`. A failure after
/// the last success degrades display; a success after a
/// failure restores it. Clock skew (timestamps in the
/// future) is clamped to age 0 rather than producing
/// negative ages or eternal freshness: a success stamped
/// far in the future is only fresh until `now` catches up
/// plus one interval, which the age computation below
/// enforces by treating future stamps as `now`.
pub fn display_policy(
    kind: WidgetKind,
    now: i64,
    last_success: Option<i64>,
    last_failure: Option<(i64, FailureClass)>,
) -> DisplayPolicy {
    match source_class(kind) {
        SourceClass::NotConnected => return DisplayPolicy::ShowNotConnected,
        SourceClass::StoredLocal => return DisplayPolicy::ShowFresh,
        SourceClass::LiveLocal => {}
    }
    let interval = kind.refresh_interval_secs().unwrap_or(60) as i64;
    let failure_after_success = match (last_success, last_failure) {
        (Some(ok), Some((failed_at, _))) => failed_at >= ok,
        (None, Some(_)) => true,
        _ => false,
    };
    match last_success {
        None => {
            if let Some((_, class)) = last_failure {
                DisplayPolicy::ShowUnavailable(class)
            } else {
                DisplayPolicy::ShowLoading
            }
        }
        Some(ok) => {
            let age = now.saturating_sub(ok.min(now)).max(0);
            if !failure_after_success && age <= interval.saturating_mul(2) {
                DisplayPolicy::ShowFresh
            } else if age <= grace_secs(interval) {
                DisplayPolicy::ShowLastGoodWithAge
            } else if let Some((_, class)) = last_failure {
                DisplayPolicy::ShowUnavailable(class)
            } else {
                // No failure recorded, just very old: the
                // honest label is a generic update failure,
                // not silently ancient numbers.
                DisplayPolicy::ShowUnavailable(FailureClass::Unknown)
            }
        }
    }
}

fn grace_secs(interval: i64) -> i64 {
    interval
        .saturating_mul(LAST_GOOD_GRACE_INTERVALS as i64)
        .min(LAST_GOOD_GRACE_CAP_SECS)
        .max(interval)
}

/// Human age label for last-good data: "just now",
/// "5 min old", "2 h old". Future timestamps read "just
/// now" (skew is clamped, never negative).
pub fn age_label(now: i64, since: i64) -> String {
    let age = now.saturating_sub(since).max(0);
    if age < 45 {
        "just now".to_string()
    } else if age < 90 {
        "1 min old".to_string()
    } else if age < 3600 {
        format!("{} min old", (age + 30) / 60)
    } else if age < 86_400 {
        let hours = age / 3600;
        if hours == 1 {
            "1 h old".to_string()
        } else {
            format!("{hours} h old")
        }
    } else {
        let days = age / 86_400;
        if days == 1 {
            "1 day old".to_string()
        } else {
            format!("{days} days old")
        }
    }
}

/// Circuit breaker state for one provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakerState {
    /// Requests flow.
    Closed,
    /// Requests are refused until the cooldown elapses.
    Open { until: i64 },
    /// Cooldown elapsed: exactly one trial request is
    /// allowed; its outcome closes or re-opens the breaker.
    HalfOpen,
}

/// Consecutive retryable failures that open the breaker.
pub const BREAKER_FAILURE_THRESHOLD: u32 = 5;
/// First cooldown, seconds; doubles per re-open, capped.
pub const BREAKER_BASE_COOLDOWN_SECS: i64 = 60;
pub const BREAKER_MAX_COOLDOWN_SECS: i64 = 1800;

/// Per-provider circuit breaker. Non-retryable failures
/// (permission / not-configured / permanent) open the
/// breaker immediately for the maximum cooldown: a timer
/// cannot fix them, and only an explicit user action
/// ([`SourceGuard::reset`], e.g. after granting permission
/// or finishing setup) should re-arm the provider sooner.
#[derive(Clone, Debug)]
pub struct SourceGuard {
    kind: WidgetKind,
    consecutive_failures: u32,
    open_until: Option<i64>,
    cooldown_secs: i64,
    trial_in_flight: bool,
    /// Timestamps of attempts inside the budget window.
    attempts: Vec<i64>,
    last_failure_class: Option<FailureClass>,
}

/// Maximum provider attempts per rolling hour, per widget
/// kind, across all surfaces sharing this guard. Bounds
/// the damage of a refresh loop even if every caller
/// ignores the scheduler.
pub const MAX_ATTEMPTS_PER_HOUR: usize = 240;
pub const BUDGET_WINDOW_SECS: i64 = 3600;

impl SourceGuard {
    pub fn new(kind: WidgetKind) -> Self {
        SourceGuard {
            kind,
            consecutive_failures: 0,
            open_until: None,
            cooldown_secs: BREAKER_BASE_COOLDOWN_SECS,
            trial_in_flight: false,
            attempts: Vec::new(),
            last_failure_class: None,
        }
    }

    pub fn kind(&self) -> WidgetKind {
        self.kind
    }
    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }
    pub fn last_failure_class(&self) -> Option<FailureClass> {
        self.last_failure_class
    }

    pub fn state(&self, now: i64) -> BreakerState {
        match self.open_until {
            None => BreakerState::Closed,
            Some(until) if now < until => BreakerState::Open { until },
            Some(_) => BreakerState::HalfOpen,
        }
    }

    fn prune_attempts(&mut self, now: i64) {
        let cutoff = now.saturating_sub(BUDGET_WINDOW_SECS);
        // Future-stamped attempts (clock skew) still count
        // against the budget; skew must not erase it.
        self.attempts.retain(|at| *at > cutoff);
        // Hard bound even under clock weirdness: a flood of
        // future-stamped attempts cannot grow this without
        // limit.
        if self.attempts.len() > MAX_ATTEMPTS_PER_HOUR * 2 {
            let excess = self.attempts.len() - MAX_ATTEMPTS_PER_HOUR * 2;
            self.attempts.drain(..excess);
        }
    }

    /// Attempts left in the current budget window.
    pub fn budget_remaining(&mut self, now: i64) -> usize {
        self.prune_attempts(now);
        MAX_ATTEMPTS_PER_HOUR.saturating_sub(self.attempts.len())
    }

    /// Ask permission for one provider attempt. On `true`
    /// the attempt is recorded against the budget (and, in
    /// half-open state, consumes the single trial slot);
    /// the caller must report the outcome via
    /// [`Self::record_success`] / [`Self::record_failure`].
    /// Not-connected and stored-local kinds never attempt.
    pub fn try_acquire(&mut self, now: i64) -> bool {
        if source_class(self.kind) != SourceClass::LiveLocal {
            return false;
        }
        match self.state(now) {
            BreakerState::Open { .. } => return false,
            BreakerState::HalfOpen => {
                if self.trial_in_flight {
                    return false;
                }
            }
            BreakerState::Closed => {}
        }
        if self.budget_remaining(now) == 0 {
            return false;
        }
        self.attempts.push(now);
        if matches!(self.state(now), BreakerState::HalfOpen) {
            self.trial_in_flight = true;
        }
        true
    }

    /// Seconds until an attempt may be made again, for an
    /// honest "retry in …" label. `None` means an attempt
    /// is allowed now (budget permitting); budget
    /// exhaustion reports the time until the oldest attempt
    /// leaves the window.
    pub fn retry_after_secs(&mut self, now: i64) -> Option<i64> {
        if source_class(self.kind) != SourceClass::LiveLocal {
            return None;
        }
        if let BreakerState::Open { until } = self.state(now) {
            return Some(until.saturating_sub(now).max(0));
        }
        self.prune_attempts(now);
        if self.attempts.len() >= MAX_ATTEMPTS_PER_HOUR {
            if let Some(oldest) = self.attempts.iter().min() {
                let free_at = oldest.saturating_add(BUDGET_WINDOW_SECS);
                return Some(free_at.saturating_sub(now).max(0));
            }
        }
        None
    }

    pub fn record_success(&mut self, _now: i64) {
        self.consecutive_failures = 0;
        self.open_until = None;
        self.cooldown_secs = BREAKER_BASE_COOLDOWN_SECS;
        self.trial_in_flight = false;
        self.last_failure_class = None;
    }

    /// Record a failure and return the resulting breaker
    /// state. Retryable failures open the breaker at the
    /// threshold (or immediately when a half-open trial
    /// fails, with a doubled cooldown); non-retryable
    /// failures open it at once for the maximum cooldown.
    pub fn record_failure(&mut self, now: i64, class: FailureClass) -> BreakerState {
        self.last_failure_class = Some(class);
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let was_trial = self.trial_in_flight;
        self.trial_in_flight = false;
        if !class.retryable() {
            self.open_until = Some(now.saturating_add(BREAKER_MAX_COOLDOWN_SECS));
            self.cooldown_secs = BREAKER_MAX_COOLDOWN_SECS;
        } else if was_trial {
            self.cooldown_secs = self
                .cooldown_secs
                .saturating_mul(2)
                .min(BREAKER_MAX_COOLDOWN_SECS);
            self.open_until = Some(now.saturating_add(self.cooldown_secs));
        } else if self.consecutive_failures >= BREAKER_FAILURE_THRESHOLD {
            self.open_until = Some(now.saturating_add(self.cooldown_secs));
        }
        self.state(now)
    }

    /// Explicit re-arm after the user fixes the cause
    /// (grants permission, finishes setup, plugs the device
    /// back in). This is the only way a non-retryable
    /// failure retries before its cooldown; timers never
    /// call this.
    pub fn reset(&mut self) {
        self.consecutive_failures = 0;
        self.open_until = None;
        self.cooldown_secs = BREAKER_BASE_COOLDOWN_SECS;
        self.trial_in_flight = false;
        self.last_failure_class = None;
    }
}

/// Board-wide source health, for a status line that tells
/// the truth in one glance: how many widgets are fresh,
/// degraded (last-good), unavailable, not connected, or
/// still loading. Counts only; no widget data is copied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceHealth {
    pub fresh: usize,
    pub last_good: usize,
    pub unavailable: usize,
    pub not_connected: usize,
    pub loading: usize,
}

impl SourceHealth {
    pub fn total(&self) -> usize {
        self.fresh + self.last_good + self.unavailable + self.not_connected + self.loading
    }

    /// One-line honest summary. Never claims "all live"
    /// while a stub or a failure is on the board.
    pub fn summary(&self) -> String {
        if self.total() == 0 {
            return "No widgets".to_string();
        }
        let mut parts: Vec<String> = Vec::new();
        if self.fresh > 0 {
            parts.push(format!("{} live", self.fresh));
        }
        if self.last_good > 0 {
            parts.push(format!("{} showing last update", self.last_good));
        }
        if self.unavailable > 0 {
            parts.push(format!("{} unavailable", self.unavailable));
        }
        if self.not_connected > 0 {
            parts.push(format!("{} not connected", self.not_connected));
        }
        if self.loading > 0 {
            parts.push(format!("{} loading", self.loading));
        }
        parts.join(", ")
    }
}

/// Aggregate health from per-widget display policies.
pub fn source_health(policies: &[DisplayPolicy]) -> SourceHealth {
    let mut health = SourceHealth::default();
    for policy in policies {
        match policy {
            DisplayPolicy::ShowFresh => health.fresh += 1,
            DisplayPolicy::ShowLastGoodWithAge => health.last_good += 1,
            DisplayPolicy::ShowUnavailable(_) => health.unavailable += 1,
            DisplayPolicy::ShowNotConnected => health.not_connected += 1,
            DisplayPolicy::ShowLoading => health.loading += 1,
        }
    }
    health
}

/// Guards for every kind, so surfaces share one breaker and
/// budget per provider instead of each inventing its own.
/// Indexed by kind; construction is fixed-size.
#[derive(Clone, Debug)]
pub struct SourceGuards {
    guards: Vec<SourceGuard>,
}

impl Default for SourceGuards {
    fn default() -> Self {
        Self::new()
    }
}

impl SourceGuards {
    pub fn new() -> Self {
        SourceGuards {
            guards: WidgetKind::ALL
                .iter()
                .map(|k| SourceGuard::new(*k))
                .collect(),
        }
    }

    pub fn get_mut(&mut self, kind: WidgetKind) -> &mut SourceGuard {
        // Kinds are a closed enum and the vec is built from
        // ALL, so the position always exists.
        let idx = WidgetKind::ALL
            .iter()
            .position(|k| *k == kind)
            .expect("closed kind enum");
        &mut self.guards[idx]
    }

    pub fn get(&self, kind: WidgetKind) -> &SourceGuard {
        let idx = WidgetKind::ALL
            .iter()
            .position(|k| *k == kind)
            .expect("closed kind enum");
        &self.guards[idx]
    }

    /// Kinds whose breaker is currently open, for a health
    /// line naming what is paused and why.
    pub fn open_breakers(&self, now: i64) -> Vec<(WidgetKind, Option<FailureClass>)> {
        self.guards
            .iter()
            .filter(|g| matches!(g.state(now), BreakerState::Open { .. }))
            .map(|g| (g.kind(), g.last_failure_class()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_classes_are_honest() {
        assert_eq!(source_class(WidgetKind::Weather), SourceClass::NotConnected);
        assert_eq!(source_class(WidgetKind::Media), SourceClass::NotConnected);
        assert_eq!(source_class(WidgetKind::Notes), SourceClass::StoredLocal);
        assert_eq!(source_class(WidgetKind::System), SourceClass::LiveLocal);
    }

    #[test]
    fn classify_orders_permission_before_transient() {
        assert_eq!(
            classify_failure("Permission denied, try again later"),
            FailureClass::Permission
        );
        assert_eq!(
            classify_failure("request timed out"),
            FailureClass::Transient
        );
        assert_eq!(
            classify_failure("No battery present"),
            FailureClass::Permanent
        );
        assert_eq!(
            classify_failure("no api key configured"),
            FailureClass::NotConfigured
        );
        assert_eq!(classify_failure("???"), FailureClass::Unknown);
        // Keywords beyond the cap are not scanned.
        let long = format!("{} permission denied", "x".repeat(600));
        assert_eq!(classify_failure(&long), FailureClass::Unknown);
    }

    #[test]
    fn not_connected_can_never_be_fresh() {
        let policy = display_policy(WidgetKind::Weather, 1000, Some(1000), None);
        assert_eq!(policy, DisplayPolicy::ShowNotConnected);
        let mut guard = SourceGuard::new(WidgetKind::Weather);
        assert!(!guard.try_acquire(1000));
    }

    #[test]
    fn stored_local_is_always_fresh() {
        assert_eq!(
            display_policy(WidgetKind::Notes, 0, None, None),
            DisplayPolicy::ShowFresh
        );
    }

    #[test]
    fn display_policy_fresh_degraded_unavailable() {
        // System interval is 1s; grace is 10s.
        let kind = WidgetKind::System;
        assert_eq!(
            display_policy(kind, 100, Some(100), None),
            DisplayPolicy::ShowFresh
        );
        // Failed after success, still inside grace.
        assert_eq!(
            display_policy(kind, 105, Some(100), Some((101, FailureClass::Transient))),
            DisplayPolicy::ShowLastGoodWithAge
        );
        // Past grace: unavailable with the failure class.
        assert_eq!(
            display_policy(kind, 200, Some(100), Some((101, FailureClass::Transient))),
            DisplayPolicy::ShowUnavailable(FailureClass::Transient)
        );
        // Never loaded, never failed: loading, not zeroes.
        assert_eq!(
            display_policy(kind, 100, None, None),
            DisplayPolicy::ShowLoading
        );
        // Never loaded, failed: unavailable.
        assert_eq!(
            display_policy(kind, 100, None, Some((99, FailureClass::Permission))),
            DisplayPolicy::ShowUnavailable(FailureClass::Permission)
        );
        // Success after failure restores fresh.
        assert_eq!(
            display_policy(kind, 110, Some(110), Some((101, FailureClass::Transient))),
            DisplayPolicy::ShowFresh
        );
    }

    #[test]
    fn display_policy_caps_grace_for_slow_kinds() {
        // Calendar interval 30s: 10 intervals = 300s, under
        // the 1h cap. Two hours old is unavailable.
        let policy = display_policy(WidgetKind::Calendar, 100_000, Some(100_000 - 7200), None);
        assert_eq!(
            policy,
            DisplayPolicy::ShowUnavailable(FailureClass::Unknown)
        );
    }

    #[test]
    fn age_labels_are_honest_and_clamped() {
        assert_eq!(age_label(100, 100), "just now");
        assert_eq!(age_label(100, 200), "just now");
        assert_eq!(age_label(100 + 60, 100), "1 min old");
        assert_eq!(age_label(100 + 600, 100), "10 min old");
        assert_eq!(age_label(100 + 3600, 100), "1 h old");
        assert_eq!(age_label(100 + 7200, 100), "2 h old");
        assert_eq!(age_label(100 + 86_400, 100), "1 day old");
        assert_eq!(age_label(100 + 3 * 86_400, 100), "3 days old");
    }

    #[test]
    fn breaker_opens_at_threshold_and_half_opens() {
        let mut guard = SourceGuard::new(WidgetKind::System);
        for i in 0..BREAKER_FAILURE_THRESHOLD {
            assert!(guard.try_acquire(1000 + i as i64));
            guard.record_failure(1000 + i as i64, FailureClass::Transient);
        }
        assert!(matches!(guard.state(1010), BreakerState::Open { .. }));
        assert!(!guard.try_acquire(1010));
        assert!(guard.retry_after_secs(1010).unwrap() > 0);
        // After cooldown: one trial only.
        let later = 1000 + BREAKER_BASE_COOLDOWN_SECS + 100;
        assert_eq!(guard.state(later), BreakerState::HalfOpen);
        assert!(guard.try_acquire(later));
        assert!(!guard.try_acquire(later));
        // Trial failure re-opens with doubled cooldown.
        let state = guard.record_failure(later, FailureClass::Transient);
        match state {
            BreakerState::Open { until } => {
                assert_eq!(until - later, BREAKER_BASE_COOLDOWN_SECS * 2);
            }
            other => panic!("expected open, got {other:?}"),
        }
    }

    #[test]
    fn breaker_success_closes_and_resets_cooldown() {
        let mut guard = SourceGuard::new(WidgetKind::Battery);
        for _ in 0..BREAKER_FAILURE_THRESHOLD {
            guard.record_failure(0, FailureClass::Transient);
        }
        assert!(matches!(guard.state(1), BreakerState::Open { .. }));
        let later = BREAKER_BASE_COOLDOWN_SECS + 1;
        assert!(guard.try_acquire(later));
        guard.record_success(later);
        assert_eq!(guard.state(later), BreakerState::Closed);
        assert_eq!(guard.consecutive_failures(), 0);
        assert!(guard.try_acquire(later));
    }

    #[test]
    fn non_retryable_opens_immediately_until_reset() {
        let mut guard = SourceGuard::new(WidgetKind::Network);
        let state = guard.record_failure(500, FailureClass::Permission);
        assert!(matches!(state, BreakerState::Open { .. }));
        assert!(!guard.try_acquire(500 + BREAKER_BASE_COOLDOWN_SECS + 1));
        guard.reset();
        assert!(guard.try_acquire(501));
    }

    #[test]
    fn hourly_budget_bounds_attempts() {
        let mut guard = SourceGuard::new(WidgetKind::Clock);
        for i in 0..MAX_ATTEMPTS_PER_HOUR {
            assert!(guard.try_acquire(10_000 + (i % 60) as i64), "attempt {i}");
            guard.record_success(10_000);
        }
        assert!(!guard.try_acquire(10_030));
        assert!(guard.retry_after_secs(10_030).unwrap() > 0);
        // Window slides: an hour later attempts flow again.
        assert!(guard.try_acquire(10_000 + BUDGET_WINDOW_SECS + 61));
    }

    #[test]
    fn health_summary_never_overclaims() {
        let health = source_health(&[
            DisplayPolicy::ShowFresh,
            DisplayPolicy::ShowNotConnected,
            DisplayPolicy::ShowUnavailable(FailureClass::Transient),
            DisplayPolicy::ShowLastGoodWithAge,
            DisplayPolicy::ShowLoading,
        ]);
        assert_eq!(health.total(), 5);
        let summary = health.summary();
        assert!(summary.contains("1 live"));
        assert!(summary.contains("1 not connected"));
        assert!(summary.contains("1 unavailable"));
        assert_eq!(SourceHealth::default().summary(), "No widgets");
    }

    #[test]
    fn guards_cover_every_kind() {
        let mut guards = SourceGuards::new();
        for kind in WidgetKind::ALL {
            assert_eq!(guards.get(kind).kind(), kind);
            assert_eq!(guards.get_mut(kind).kind(), kind);
        }
        guards
            .get_mut(WidgetKind::System)
            .record_failure(0, FailureClass::Permanent);
        let open = guards.open_breakers(1);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].0, WidgetKind::System);
        assert_eq!(open[0].1, Some(FailureClass::Permanent));
    }

    #[test]
    fn hostile_clock_does_not_wrap_cooldown() {
        let mut guard = SourceGuard::new(WidgetKind::System);
        guard.record_failure(i64::MAX - 10, FailureClass::Permission);
        // Saturating add: still open at that instant, no wrap
        // into the distant past.
        assert!(matches!(
            guard.state(i64::MAX - 10),
            BreakerState::Open { .. }
        ));
    }
}

//! Restore-point verification scoring and recovery-drill planning.
//!
//! This module is pure analysis over the already-scanned
//! [`RecoveryState`] model. It never runs a provider command, never
//! mounts a snapshot, and never restores anything: a drill plan is a
//! reviewed checklist whose execution steps are explicitly marked
//! unavailable until a privileged, confirmed helper exists. That
//! honesty matters — a backup that has never been verified is a hope,
//! not a recovery strategy, and this module's job is to say exactly
//! how much evidence backs each restore point.
//!
//! Hostile-input posture: point/provider lists are capped, labels are
//! truncated and stripped of control characters before they reach any
//! rendered report, timestamps in the future are treated as clock
//! skew (never as freshness), and every arithmetic path saturates.

use crate::{Provider, ProviderStatus, RecoveryState, RestorePoint};

/// Hard cap on points assessed in one report. Extra points are
/// counted in `truncated`, never silently dropped.
pub const MAX_POINTS: usize = 4096;
/// Hard cap on providers considered when resolving a point's owner.
pub const MAX_PROVIDERS: usize = 256;
/// Labels longer than this are truncated in assessments/reports.
pub const MAX_LABEL_CHARS: usize = 160;
/// Throughput ceiling for restore estimates (100 GiB/s): anything
/// faster is a caller bug, and estimates must not promise it.
pub const MAX_THROUGHPUT_BPS: u64 = 100 * 1024 * 1024 * 1024;

const DAY: i64 = 86_400;

/// Tunable verification policy. [`VerificationPolicy::sanitized`]
/// clamps every field into a sane range so a hostile or corrupted
/// config cannot disable staleness checks entirely.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerificationPolicy {
    /// Age after which a point counts as stale (warning).
    pub warn_age_secs: i64,
    /// Age after which a point counts as expired (blocking issue).
    pub max_age_secs: i64,
    /// Largest acceptable gap between consecutive points.
    pub max_gap_secs: i64,
    /// Minimum number of usable points for a "ready" verdict.
    pub min_usable_points: usize,
    /// When true, an unverified point can never be "usable".
    pub require_verified: bool,
}

impl Default for VerificationPolicy {
    fn default() -> Self {
        VerificationPolicy {
            warn_age_secs: 7 * DAY,
            max_age_secs: 30 * DAY,
            max_gap_secs: 7 * DAY,
            min_usable_points: 2,
            require_verified: false,
        }
    }
}

impl VerificationPolicy {
    pub fn sanitized(self) -> Self {
        let warn = self.warn_age_secs.clamp(3600, 365 * DAY);
        let max = self.max_age_secs.clamp(warn, 5 * 365 * DAY);
        VerificationPolicy {
            warn_age_secs: warn,
            max_age_secs: max,
            max_gap_secs: self.max_gap_secs.clamp(3600, 365 * DAY),
            min_usable_points: self.min_usable_points.clamp(1, 64),
            require_verified: self.require_verified,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Blocking,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Blocking => "blocking",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueKind {
    MissingId,
    MissingLabel,
    UnknownCreationTime,
    FutureTimestamp,
    Stale,
    Expired,
    Unverified,
    ProviderMissing,
    ProviderUnavailable,
    UnknownSize,
    ZeroSize,
    DuplicateId,
    OversizedField,
    ControlCharacters,
}

impl IssueKind {
    pub fn label(self) -> &'static str {
        match self {
            IssueKind::MissingId => "missing id",
            IssueKind::MissingLabel => "missing label",
            IssueKind::UnknownCreationTime => "unknown creation time",
            IssueKind::FutureTimestamp => "timestamp in the future (clock skew?)",
            IssueKind::Stale => "stale",
            IssueKind::Expired => "expired",
            IssueKind::Unverified => "never verified",
            IssueKind::ProviderMissing => "provider not in scan",
            IssueKind::ProviderUnavailable => "provider unavailable",
            IssueKind::UnknownSize => "size unknown",
            IssueKind::ZeroSize => "reported size is zero",
            IssueKind::DuplicateId => "duplicate id",
            IssueKind::OversizedField => "oversized field truncated",
            IssueKind::ControlCharacters => "control characters stripped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub kind: IssueKind,
    pub severity: Severity,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Grade {
    F,
    D,
    C,
    B,
    A,
}

impl Grade {
    pub fn from_score(score: u8) -> Grade {
        match score {
            90..=100 => Grade::A,
            75..=89 => Grade::B,
            55..=74 => Grade::C,
            35..=54 => Grade::D,
            _ => Grade::F,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Grade::A => "A",
            Grade::B => "B",
            Grade::C => "C",
            Grade::D => "D",
            Grade::F => "F",
        }
    }
}

/// Per-point verification result. `usable` means: no blocking issue,
/// provider present and available, and (if the policy requires it)
/// the point is verified. It does NOT mean a restore was tested.
#[derive(Clone, Debug, PartialEq)]
pub struct PointAssessment {
    pub id: String,
    pub label: String,
    pub provider_id: String,
    pub score: u8,
    pub grade: Grade,
    pub age_secs: Option<i64>,
    pub usable: bool,
    pub issues: Vec<Issue>,
}

impl PointAssessment {
    pub fn has_blocking(&self) -> bool {
        self.issues.iter().any(|i| i.severity == Severity::Blocking)
    }
}

/// A hole in restore coverage: no point exists inside the window, so
/// a failure there means rolling back across the whole gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoverageGap {
    pub from_unix: i64,
    pub to_unix: i64,
    pub gap_secs: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Enough usable, fresh points; a drill is still recommended.
    Ready,
    /// Some usable points, but gaps/staleness weaken confidence.
    Degraded,
    /// Points exist but none is usable, or too few are.
    NotReady,
    /// No provider is available at all: recovery is unavailable,
    /// which is different from "checked and found wanting".
    Unavailable,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Ready => "ready",
            Verdict::Degraded => "degraded",
            Verdict::NotReady => "not ready",
            Verdict::Unavailable => "unavailable",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerificationReport {
    pub verdict: Verdict,
    /// Assessments sorted worst-first so problems surface at the top.
    pub assessments: Vec<PointAssessment>,
    pub usable_points: usize,
    pub total_points: usize,
    /// Points beyond [`MAX_POINTS`] that were not assessed.
    pub truncated: usize,
    pub duplicate_ids: Vec<String>,
    pub gaps: Vec<CoverageGap>,
    pub newest_usable_unix: Option<i64>,
    /// Recovery-point objective actually achieved: seconds of work
    /// lost if the machine dies now (`now - newest usable point`).
    pub achieved_rpo_secs: Option<i64>,
    pub sample_data: bool,
    pub summary: String,
}

/// Strip control characters and cap length for display. Returns the
/// cleaned string plus whether anything was changed.
pub fn clean_label(raw: &str) -> (String, bool, bool) {
    let mut changed_control = false;
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_control() {
            changed_control = true;
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().to_string();
    let oversized = trimmed.chars().count() > MAX_LABEL_CHARS;
    let capped: String = trimmed.chars().take(MAX_LABEL_CHARS).collect();
    (capped, changed_control, oversized)
}

fn issue(kind: IssueKind, severity: Severity, detail: impl Into<String>) -> Issue {
    Issue {
        kind,
        severity,
        detail: detail.into(),
    }
}

/// Assess one restore point against its provider and the policy.
pub fn assess_point(
    point: &RestorePoint,
    provider: Option<&Provider>,
    now_unix: i64,
    policy: &VerificationPolicy,
) -> PointAssessment {
    let policy = policy.sanitized();
    let mut score: i32 = 100;
    let mut issues: Vec<Issue> = Vec::new();

    let (label, had_control, oversized) = clean_label(&point.label);
    if point.id.trim().is_empty() {
        score -= 40;
        issues.push(issue(
            IssueKind::MissingId,
            Severity::Blocking,
            "point has no id; it cannot be selected for a drill",
        ));
    }
    if label.is_empty() {
        score -= 10;
        issues.push(issue(
            IssueKind::MissingLabel,
            Severity::Warning,
            "point has no human-readable label",
        ));
    }
    if had_control {
        score -= 5;
        issues.push(issue(
            IssueKind::ControlCharacters,
            Severity::Info,
            "label contained control characters; stripped for display",
        ));
    }
    if oversized {
        score -= 5;
        issues.push(issue(
            IssueKind::OversizedField,
            Severity::Info,
            format!("label truncated to {MAX_LABEL_CHARS} characters"),
        ));
    }

    let age_secs = match point.created_unix {
        None => {
            score -= 25;
            issues.push(issue(
                IssueKind::UnknownCreationTime,
                Severity::Blocking,
                "creation time unknown; freshness cannot be proven",
            ));
            None
        }
        Some(created) if created > now_unix.saturating_add(300) => {
            // Small skew (5 min) is tolerated; beyond that the clock
            // or the provider data is wrong and age is unknowable.
            score -= 25;
            issues.push(issue(
                IssueKind::FutureTimestamp,
                Severity::Blocking,
                format!(
                    "created {}s in the future; treating age as unknown",
                    created.saturating_sub(now_unix)
                ),
            ));
            None
        }
        Some(created) => {
            let age = now_unix.saturating_sub(created).max(0);
            if age > policy.max_age_secs {
                score -= 35;
                issues.push(issue(
                    IssueKind::Expired,
                    Severity::Blocking,
                    format!("age {age}s exceeds policy maximum {}s", policy.max_age_secs),
                ));
            } else if age > policy.warn_age_secs {
                score -= 15;
                issues.push(issue(
                    IssueKind::Stale,
                    Severity::Warning,
                    format!(
                        "age {age}s exceeds warning threshold {}s",
                        policy.warn_age_secs
                    ),
                ));
            }
            Some(age)
        }
    };

    if !point.verified {
        let (deduct, sev) = if policy.require_verified {
            (30, Severity::Blocking)
        } else {
            (15, Severity::Warning)
        };
        score -= deduct;
        issues.push(issue(
            IssueKind::Unverified,
            sev,
            "no verification evidence recorded for this point",
        ));
    }

    match provider {
        None => {
            score -= 35;
            issues.push(issue(
                IssueKind::ProviderMissing,
                Severity::Blocking,
                format!(
                    "provider '{}' was not present in the scan",
                    point.provider_id
                ),
            ));
        }
        Some(p) if p.status != ProviderStatus::Available => {
            score -= 35;
            issues.push(issue(
                IssueKind::ProviderUnavailable,
                Severity::Blocking,
                format!(
                    "provider '{}' status is {}: {}",
                    p.name(),
                    p.status.label(),
                    clean_label(&p.detail).0
                ),
            ));
        }
        Some(_) => {}
    }

    match point.size_bytes {
        None => {
            score -= 5;
            issues.push(issue(
                IssueKind::UnknownSize,
                Severity::Info,
                "size unknown; restore-time estimate unavailable",
            ));
        }
        Some(0) => {
            score -= 20;
            issues.push(issue(
                IssueKind::ZeroSize,
                Severity::Warning,
                "reported size is zero; the point may be empty or corrupt",
            ));
        }
        Some(_) => {}
    }

    let score = score.clamp(0, 100) as u8;
    let usable = !issues.iter().any(|i| i.severity == Severity::Blocking);
    PointAssessment {
        id: clean_label(&point.id).0,
        label,
        provider_id: clean_label(&point.provider_id).0,
        score,
        grade: Grade::from_score(score),
        age_secs,
        usable,
        issues,
    }
}

/// Gaps between consecutive known creation times larger than the
/// policy maximum. Input need not be sorted; duplicates collapse.
pub fn coverage_gaps(created: &[i64], policy: &VerificationPolicy) -> Vec<CoverageGap> {
    let policy = policy.sanitized();
    let mut times: Vec<i64> = created.iter().copied().take(MAX_POINTS).collect();
    times.sort_unstable();
    times.dedup();
    let mut gaps = Vec::new();
    for pair in times.windows(2) {
        let gap = pair[1].saturating_sub(pair[0]);
        if gap > policy.max_gap_secs {
            gaps.push(CoverageGap {
                from_unix: pair[0],
                to_unix: pair[1],
                gap_secs: gap,
            });
        }
    }
    gaps
}

/// Verify every point in a scanned state and produce a verdict.
pub fn verify_state(
    state: &RecoveryState,
    now_unix: i64,
    policy: &VerificationPolicy,
) -> VerificationReport {
    let policy = policy.sanitized();
    let providers: Vec<&Provider> = state.providers.iter().take(MAX_PROVIDERS).collect();
    let total_points = state.points.len();
    let truncated = total_points.saturating_sub(MAX_POINTS);

    let mut seen: Vec<String> = Vec::new();
    let mut duplicate_ids: Vec<String> = Vec::new();
    let mut assessments: Vec<PointAssessment> = Vec::new();
    for point in state.points.iter().take(MAX_POINTS) {
        let provider = providers
            .iter()
            .copied()
            .find(|p| p.id() == point.provider_id);
        let mut a = assess_point(point, provider, now_unix, &policy);
        if !a.id.is_empty() {
            if seen.contains(&a.id) {
                if !duplicate_ids.contains(&a.id) && duplicate_ids.len() < 64 {
                    duplicate_ids.push(a.id.clone());
                }
                a.score = a.score.saturating_sub(20);
                a.grade = Grade::from_score(a.score);
                a.usable = false;
                a.issues.push(issue(
                    IssueKind::DuplicateId,
                    Severity::Blocking,
                    "another point shares this id; selection would be ambiguous",
                ));
            } else {
                seen.push(a.id.clone());
            }
        }
        assessments.push(a);
    }

    let usable_points = assessments.iter().filter(|a| a.usable).count();
    let created: Vec<i64> = state
        .points
        .iter()
        .take(MAX_POINTS)
        .filter_map(|p| p.created_unix)
        .filter(|t| *t <= now_unix.saturating_add(300))
        .collect();
    let gaps = coverage_gaps(&created, &policy);

    let newest_usable_unix = state
        .points
        .iter()
        .take(MAX_POINTS)
        .zip(assessments.iter())
        .filter(|(_, a)| a.usable)
        .filter_map(|(p, _)| p.created_unix)
        .max();
    let achieved_rpo_secs = newest_usable_unix.map(|t| now_unix.saturating_sub(t).max(0));

    let any_provider_available = providers
        .iter()
        .any(|p| p.status == ProviderStatus::Available);
    let verdict = if !any_provider_available && usable_points == 0 {
        Verdict::Unavailable
    } else if usable_points >= policy.min_usable_points
        && gaps.is_empty()
        && achieved_rpo_secs
            .map(|r| r <= policy.warn_age_secs)
            .unwrap_or(false)
    {
        Verdict::Ready
    } else if usable_points >= 1 {
        Verdict::Degraded
    } else {
        Verdict::NotReady
    };

    // Worst first: blocking, then lowest score, then id for stability.
    assessments.sort_by(|a, b| {
        b.has_blocking()
            .cmp(&a.has_blocking())
            .then(a.score.cmp(&b.score))
            .then(a.id.cmp(&b.id))
    });

    let summary = format!(
        "{}: {}/{} point(s) usable{}{}{}",
        verdict.label(),
        usable_points,
        total_points,
        if gaps.is_empty() {
            String::new()
        } else {
            format!(", {} coverage gap(s)", gaps.len())
        },
        match achieved_rpo_secs {
            Some(r) => format!(", achieved RPO {r}s"),
            None => ", achieved RPO unknown".to_string(),
        },
        if state.sample_data {
            " (sample data: not evidence about this machine)"
        } else {
            ""
        },
    );

    VerificationReport {
        verdict,
        assessments,
        usable_points,
        total_points,
        truncated,
        duplicate_ids,
        gaps,
        newest_usable_unix,
        achieved_rpo_secs,
        sample_data: state.sample_data,
        summary,
    }
}

/// Estimated seconds to restore `size_bytes` at `throughput_bps`.
/// `None` when size is unknown or throughput is zero/implausible —
/// an honest unknown beats a fabricated ETA.
pub fn estimate_restore_secs(size_bytes: Option<u64>, throughput_bps: u64) -> Option<u64> {
    let size = size_bytes?;
    if throughput_bps == 0 || throughput_bps > MAX_THROUGHPUT_BPS {
        return None;
    }
    // Ceiling division without overflow.
    Some(size / throughput_bps + u64::from(size % throughput_bps != 0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrillPhase {
    Preflight,
    Verify,
    SampleRestore,
    BootCheck,
    Rollback,
    Record,
}

impl DrillPhase {
    pub fn label(self) -> &'static str {
        match self {
            DrillPhase::Preflight => "preflight",
            DrillPhase::Verify => "verify",
            DrillPhase::SampleRestore => "sample restore",
            DrillPhase::BootCheck => "boot check",
            DrillPhase::Rollback => "rollback",
            DrillPhase::Record => "record",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrillStep {
    pub phase: DrillPhase,
    pub title: String,
    pub detail: String,
    /// True only for steps that would change system state if run.
    /// Planning them is safe; running them is not implemented here.
    pub mutating: bool,
    pub requires_admin: bool,
    /// Always false in this build: no privileged helper exists yet,
    /// and claiming otherwise would be dishonest.
    pub execution_available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrillStatus {
    /// Checklist is sound; execution still needs the future helper.
    Planned,
    /// The chosen point/provider cannot support a drill.
    Blocked,
    /// No such point, or recovery is unavailable on this machine.
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrillPlan {
    pub status: DrillStatus,
    pub point_id: String,
    pub steps: Vec<DrillStep>,
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
    pub estimated_restore_secs: Option<u64>,
    /// Always false: this module plans, it does not execute.
    pub execution_available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrillOptions {
    /// Assumed restore throughput for the ETA; 0 = unknown.
    pub throughput_bps: u64,
    /// Include a boot-path check step (needs reboot in real life).
    pub include_boot_check: bool,
}

impl Default for DrillOptions {
    fn default() -> Self {
        DrillOptions {
            throughput_bps: 0,
            include_boot_check: true,
        }
    }
}

fn step(
    phase: DrillPhase,
    title: &str,
    detail: String,
    mutating: bool,
    requires_admin: bool,
) -> DrillStep {
    DrillStep {
        phase,
        title: title.to_string(),
        detail,
        mutating,
        requires_admin,
        execution_available: false,
    }
}

/// Build a non-destructive recovery-drill checklist for one point.
/// A drill proves a point can be read and sampled; it is not a
/// restore, and every step says so.
pub fn plan_drill(
    state: &RecoveryState,
    point_id: &str,
    now_unix: i64,
    policy: &VerificationPolicy,
    options: &DrillOptions,
) -> DrillPlan {
    let wanted = clean_label(point_id).0;
    let Some(point) = state
        .points
        .iter()
        .take(MAX_POINTS)
        .find(|p| clean_label(&p.id).0 == wanted)
    else {
        return DrillPlan {
            status: DrillStatus::Unavailable,
            point_id: wanted,
            steps: Vec::new(),
            blockers: vec!["no restore point with that id in the current scan".into()],
            warnings: Vec::new(),
            estimated_restore_secs: None,
            execution_available: false,
        };
    };

    let provider = state
        .providers
        .iter()
        .take(MAX_PROVIDERS)
        .find(|p| p.id() == point.provider_id);
    let assessment = assess_point(point, provider, now_unix, policy);
    let mut blockers: Vec<String> = assessment
        .issues
        .iter()
        .filter(|i| i.severity == Severity::Blocking)
        .map(|i| format!("{}: {}", i.kind.label(), i.detail))
        .collect();
    let mut warnings: Vec<String> = assessment
        .issues
        .iter()
        .filter(|i| i.severity == Severity::Warning)
        .map(|i| format!("{}: {}", i.kind.label(), i.detail))
        .collect();
    if state.sample_data {
        blockers.push(
            "scan is sample data; a drill against it proves nothing about this machine".into(),
        );
    }
    if !point.verified {
        warnings.push(
            "drill is exactly how this point earns verified status; do not skip the sample step"
                .into(),
        );
    }

    let label = if assessment.label.is_empty() {
        assessment.id.clone()
    } else {
        assessment.label.clone()
    };
    let mut steps = vec![
        step(
            DrillPhase::Preflight,
            "Confirm provider and free space",
            format!(
                "Re-scan and confirm provider '{}' is still available and the scratch \
                 target has room for a sample restore. Read-only.",
                assessment.provider_id
            ),
            false,
            false,
        ),
        step(
            DrillPhase::Verify,
            "Verify point metadata and checksums",
            format!(
                "Check point '{label}' metadata against the provider index and verify \
                 stored checksums where the provider exposes them. Read-only."
            ),
            false,
            false,
        ),
        step(
            DrillPhase::SampleRestore,
            "Sample-restore to a scratch location",
            "Restore a bounded sample (never over the live system) into an empty \
             scratch directory and open representative files. This is the step that \
             turns an unverified point into evidence."
                .into(),
            true,
            true,
        ),
    ];
    if options.include_boot_check {
        steps.push(step(
            DrillPhase::BootCheck,
            "Confirm boot path reaches recovery",
            "Confirm the boot menu / recovery environment lists this provider. \
             A real boot test needs a reboot and is not performed by planning."
                .into(),
            false,
            true,
        ));
    }
    steps.push(step(
        DrillPhase::Rollback,
        "Remove scratch data",
        "Delete only the scratch sample created by this drill; the restore point \
         itself is never modified by a drill."
            .into(),
        true,
        true,
    ));
    steps.push(step(
        DrillPhase::Record,
        "Record drill outcome",
        "Record date, point id, sample result and duration so verification \
         status reflects evidence, not optimism."
            .into(),
        false,
        false,
    ));

    DrillPlan {
        status: if blockers.is_empty() {
            DrillStatus::Planned
        } else {
            DrillStatus::Blocked
        },
        point_id: assessment.id,
        steps,
        blockers,
        warnings,
        estimated_restore_secs: estimate_restore_secs(point.size_bytes, options.throughput_bps),
        execution_available: false,
    }
}

/// When the next drill is due. `None` last drill means due now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrillSchedule {
    pub due_unix: i64,
    pub overdue_secs: i64,
    pub never_drilled: bool,
}

pub fn drill_schedule(
    last_drill_unix: Option<i64>,
    interval_secs: i64,
    now_unix: i64,
) -> DrillSchedule {
    let interval = interval_secs.clamp(DAY, 365 * DAY);
    match last_drill_unix {
        None => DrillSchedule {
            due_unix: now_unix,
            overdue_secs: 0,
            never_drilled: true,
        },
        Some(last) => {
            // A future "last drill" is clock skew; clamp to now so it
            // cannot defer drills indefinitely.
            let last = last.min(now_unix);
            let due = last.saturating_add(interval);
            DrillSchedule {
                due_unix: due,
                overdue_secs: now_unix.saturating_sub(due).max(0),
                never_drilled: false,
            }
        }
    }
}

/// Bounded plain-text rendering for logs/agent replies.
pub fn render_report(report: &VerificationReport, max_lines: usize) -> String {
    let cap = max_lines.clamp(1, 512);
    let mut lines: Vec<String> = vec![report.summary.clone()];
    for a in &report.assessments {
        if lines.len() >= cap {
            lines.push(format!(
                "... {} more point(s) not shown",
                report.assessments.len() + 1 - lines.len()
            ));
            break;
        }
        let issues = if a.issues.is_empty() {
            "no issues".to_string()
        } else {
            a.issues
                .iter()
                .map(|i| format!("[{}] {}", i.severity.label(), i.kind.label()))
                .collect::<Vec<_>>()
                .join("; ")
        };
        lines.push(format!(
            "{} {} score={} usable={} {}",
            a.id,
            a.grade.label(),
            a.score,
            a.usable,
            issues
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackupStatus, PlatformKind, ProviderKind, SnapshotKind};

    const NOW: i64 = 1_800_000_000;

    fn provider(status: ProviderStatus) -> Provider {
        Provider {
            kind: ProviderKind::Timeshift,
            status,
            detail: "ok".into(),
            executable: None,
            store_path: None,
        }
    }

    fn point(id: &str, created: Option<i64>, verified: bool) -> RestorePoint {
        RestorePoint {
            id: id.into(),
            provider_id: "timeshift".into(),
            label: format!("point {id}"),
            created_unix: created,
            created_label: String::new(),
            kind: SnapshotKind::Manual,
            size_bytes: Some(1_000_000),
            description: String::new(),
            verified,
            tags: Vec::new(),
        }
    }

    fn state(points: Vec<RestorePoint>) -> RecoveryState {
        RecoveryState {
            platform: PlatformKind::Linux,
            providers: vec![provider(ProviderStatus::Available)],
            points,
            backups: Vec::<BackupStatus>::new(),
            boot_options: Vec::new(),
            reset_options: Vec::new(),
            scanned_unix: NOW,
            sample_data: false,
            notes: Vec::new(),
        }
    }

    #[test]
    fn fresh_verified_point_scores_a_and_usable() {
        let p = point("a", Some(NOW - 3600), true);
        let a = assess_point(
            &p,
            Some(&provider(ProviderStatus::Available)),
            NOW,
            &VerificationPolicy::default(),
        );
        assert_eq!(a.score, 100);
        assert_eq!(a.grade, Grade::A);
        assert!(a.usable);
    }

    #[test]
    fn future_timestamp_is_blocking_not_fresh() {
        let p = point("a", Some(NOW + DAY), true);
        let a = assess_point(
            &p,
            Some(&provider(ProviderStatus::Available)),
            NOW,
            &VerificationPolicy::default(),
        );
        assert!(!a.usable);
        assert!(a
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::FutureTimestamp));
        assert_eq!(a.age_secs, None);
    }

    #[test]
    fn small_clock_skew_tolerated() {
        let p = point("a", Some(NOW + 60), true);
        let a = assess_point(
            &p,
            Some(&provider(ProviderStatus::Available)),
            NOW,
            &VerificationPolicy::default(),
        );
        assert!(a.usable);
        assert_eq!(a.age_secs, Some(0));
    }

    #[test]
    fn expired_and_unverified_policy() {
        let p = point("a", Some(NOW - 60 * DAY), false);
        let strict = VerificationPolicy {
            require_verified: true,
            ..Default::default()
        };
        let a = assess_point(&p, Some(&provider(ProviderStatus::Available)), NOW, &strict);
        assert!(!a.usable);
        assert!(a.issues.iter().any(|i| i.kind == IssueKind::Expired));
        assert!(a
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::Unverified && i.severity == Severity::Blocking));
    }

    #[test]
    fn missing_provider_blocks() {
        let p = point("a", Some(NOW - 10), true);
        let a = assess_point(&p, None, NOW, &VerificationPolicy::default());
        assert!(!a.usable);
    }

    #[test]
    fn hostile_label_cleaned_and_capped() {
        let mut p = point("a", Some(NOW - 10), true);
        p.label = format!("bad\u{7}label{}", "x".repeat(10_000));
        let a = assess_point(
            &p,
            Some(&provider(ProviderStatus::Available)),
            NOW,
            &VerificationPolicy::default(),
        );
        assert!(a.label.chars().count() <= MAX_LABEL_CHARS);
        assert!(!a.label.contains('\u{7}'));
    }

    #[test]
    fn verify_state_ready_and_rpo() {
        let s = state(vec![
            point("a", Some(NOW - DAY), true),
            point("b", Some(NOW - 2 * DAY), true),
        ]);
        let r = verify_state(&s, NOW, &VerificationPolicy::default());
        assert_eq!(r.verdict, Verdict::Ready);
        assert_eq!(r.achieved_rpo_secs, Some(DAY));
        assert_eq!(r.usable_points, 2);
    }

    #[test]
    fn verify_state_gap_degrades() {
        let s = state(vec![
            point("a", Some(NOW - DAY), true),
            point("b", Some(NOW - 20 * DAY), true),
        ]);
        let r = verify_state(&s, NOW, &VerificationPolicy::default());
        assert_eq!(r.gaps.len(), 1);
        assert_eq!(r.verdict, Verdict::Degraded);
    }

    #[test]
    fn duplicate_ids_block_second() {
        let s = state(vec![
            point("a", Some(NOW - DAY), true),
            point("a", Some(NOW - DAY), true),
        ]);
        let r = verify_state(&s, NOW, &VerificationPolicy::default());
        assert_eq!(r.duplicate_ids, vec!["a".to_string()]);
        assert_eq!(r.usable_points, 1);
    }

    #[test]
    fn no_provider_is_unavailable_not_ready() {
        let mut s = state(vec![point("a", Some(NOW - DAY), true)]);
        s.providers = vec![provider(ProviderStatus::NotInstalled)];
        let r = verify_state(&s, NOW, &VerificationPolicy::default());
        assert_eq!(r.verdict, Verdict::Unavailable);
    }

    #[test]
    fn empty_state_not_ready() {
        let s = state(Vec::new());
        let r = verify_state(&s, NOW, &VerificationPolicy::default());
        assert_eq!(r.verdict, Verdict::NotReady);
        assert_eq!(r.achieved_rpo_secs, None);
    }

    #[test]
    fn truncation_counted() {
        let pts: Vec<_> = (0..MAX_POINTS + 5)
            .map(|i| point(&format!("p{i}"), Some(NOW - DAY), true))
            .collect();
        let r = verify_state(&state(pts), NOW, &VerificationPolicy::default());
        assert_eq!(r.truncated, 5);
        assert_eq!(r.assessments.len(), MAX_POINTS);
    }

    #[test]
    fn estimate_bounds() {
        assert_eq!(estimate_restore_secs(Some(100), 30), Some(4));
        assert_eq!(estimate_restore_secs(None, 30), None);
        assert_eq!(estimate_restore_secs(Some(100), 0), None);
        assert_eq!(
            estimate_restore_secs(Some(100), MAX_THROUGHPUT_BPS + 1),
            None
        );
        assert_eq!(estimate_restore_secs(Some(u64::MAX), 1), Some(u64::MAX));
    }

    #[test]
    fn drill_plan_planned_but_not_executable() {
        let s = state(vec![point("a", Some(NOW - DAY), false)]);
        let plan = plan_drill(
            &s,
            "a",
            NOW,
            &VerificationPolicy::default(),
            &DrillOptions {
                throughput_bps: 1000,
                include_boot_check: true,
            },
        );
        assert_eq!(plan.status, DrillStatus::Planned);
        assert!(!plan.execution_available);
        assert!(plan.steps.iter().all(|s| !s.execution_available));
        assert_eq!(plan.estimated_restore_secs, Some(1000));
        assert!(plan
            .steps
            .iter()
            .any(|s| s.phase == DrillPhase::SampleRestore));
    }

    #[test]
    fn drill_unknown_point_unavailable() {
        let s = state(Vec::new());
        let plan = plan_drill(
            &s,
            "nope",
            NOW,
            &VerificationPolicy::default(),
            &DrillOptions::default(),
        );
        assert_eq!(plan.status, DrillStatus::Unavailable);
        assert!(plan.steps.is_empty());
    }

    #[test]
    fn drill_sample_data_blocked() {
        let mut s = state(vec![point("a", Some(NOW - DAY), true)]);
        s.sample_data = true;
        let plan = plan_drill(
            &s,
            "a",
            NOW,
            &VerificationPolicy::default(),
            &DrillOptions::default(),
        );
        assert_eq!(plan.status, DrillStatus::Blocked);
    }

    #[test]
    fn schedule_never_and_overdue_and_skew() {
        assert!(drill_schedule(None, 30 * DAY, NOW).never_drilled);
        let s = drill_schedule(Some(NOW - 40 * DAY), 30 * DAY, NOW);
        assert_eq!(s.overdue_secs, 10 * DAY);
        let skew = drill_schedule(Some(NOW + 365 * DAY), 30 * DAY, NOW);
        assert_eq!(skew.due_unix, NOW + 30 * DAY);
    }

    #[test]
    fn policy_sanitized_cannot_disable_staleness() {
        let p = VerificationPolicy {
            warn_age_secs: -5,
            max_age_secs: 1,
            max_gap_secs: i64::MAX,
            min_usable_points: 0,
            require_verified: false,
        }
        .sanitized();
        assert!(p.warn_age_secs >= 3600);
        assert!(p.max_age_secs >= p.warn_age_secs);
        assert_eq!(p.min_usable_points, 1);
    }

    #[test]
    fn render_bounded() {
        let pts: Vec<_> = (0..100)
            .map(|i| point(&format!("p{i}"), Some(NOW - DAY), true))
            .collect();
        let r = verify_state(&state(pts), NOW, &VerificationPolicy::default());
        assert!(render_report(&r, 5).lines().count() <= 6);
    }
}

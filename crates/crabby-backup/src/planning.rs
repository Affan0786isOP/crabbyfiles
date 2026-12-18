//! Scheduling decisions and grandfather-father-son (GFS) retention
//! planning: the pure "what should run / what may be pruned, and
//! why" layer above [`Schedule::next_after`] and
//! [`Retention::prune_candidates`].
//!
//! This module is the decision logic; [`crate::daemon`] runs
//! the due jobs. What it adds is the decision logic a
//! daemon or the UI needs — is this job due, how many runs were
//! missed while the machine was off, and what catch-up means —
//! computed from the job's schedule and its last *successful* run
//! (from the history log), never from wall-clock guesses.
//!
//! GFS retention keeps one snapshot per day / week / month bucket
//! for a bounded window instead of only "last N": a daily job with
//! keep-last-7 loses everything older than a week, while GFS keeps
//! a thinning tail. Every decision carries its reasons so the UI
//! can explain a prune before it happens. The newest snapshot and
//! future-dated snapshots (clock skew) are never pruned.

use crate::{civil_from_unix, BackupJob, HistoryEntry, HistoryEvent, Schedule};

/// What to do about runs missed while the machine was off / the app
/// was closed. `RunEachMissed` is deliberately absent: snapshots
/// capture current state, so replaying yesterday's missed runs
/// would only snapshot today's files several times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatchUpPolicy {
    /// Run once now, however many occurrences were missed.
    RunOnceNow,
    /// Skip missed occurrences; wait for the next scheduled one.
    SkipMissed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DueState {
    Disabled,
    Manual,
    /// Scheduled, nothing pending.
    NotDue,
    /// Never completed a run; first backup is due immediately.
    NeverRun,
    /// An occurrence is pending within the grace window.
    Due,
    /// Pending past the grace window (machine was off, etc.).
    Overdue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueAssessment {
    pub job_id: String,
    pub state: DueState,
    /// Scheduled occurrences in `(last_success, now]`, counted
    /// exactly up to [`MAX_COUNTED_MISSED`].
    pub missed_occurrences: u32,
    /// True when counting hit the cap (missed count is a floor).
    pub missed_count_capped: bool,
    pub first_missed_unix: Option<u64>,
    pub latest_missed_unix: Option<u64>,
    pub next_run_unix: Option<u64>,
    /// Seconds since the latest missed occurrence (0 when none).
    pub overdue_secs: u64,
}

impl DueAssessment {
    /// Should a scheduler start this job now under `policy`?
    pub fn should_run_now(&self, policy: CatchUpPolicy) -> bool {
        match self.state {
            DueState::NeverRun | DueState::Due => true,
            DueState::Overdue => policy == CatchUpPolicy::RunOnceNow,
            DueState::Disabled | DueState::Manual | DueState::NotDue => false,
        }
    }

    pub fn label(&self) -> String {
        match self.state {
            DueState::Disabled => "Disabled".into(),
            DueState::Manual => "Manual only".into(),
            DueState::NotDue => "Up to date".into(),
            DueState::NeverRun => "Never run — first backup due".into(),
            DueState::Due => "Due now".into(),
            DueState::Overdue => format!(
                "Overdue: {} missed run{}",
                self.missed_occurrences,
                if self.missed_occurrences == 1 {
                    ""
                } else {
                    "s"
                }
            ),
        }
    }
}

/// Bound on occurrence counting: an hourly job untouched for a year
/// has ~8.7k misses; counting further adds no decision value.
pub const MAX_COUNTED_MISSED: u32 = 10_000;

/// Last successful backup time for `job_id` from history entries
/// (any order). Failed/verified/restored events do not count: a
/// job whose last three runs failed is still overdue.
pub fn last_success_from_history(entries: &[HistoryEntry], job_id: &str) -> Option<u64> {
    entries
        .iter()
        .filter(|e| e.job_id == job_id && e.event == HistoryEvent::BackupCompleted)
        .map(|e| e.unix)
        .max()
}

/// Assess one job. `grace_secs` separates Due from Overdue (e.g.
/// 3600: an occurrence up to an hour old is just "due").
pub fn assess_job(
    job: &BackupJob,
    last_success_unix: Option<u64>,
    now_unix: u64,
    grace_secs: u64,
) -> DueAssessment {
    let base = DueAssessment {
        job_id: job.id.clone(),
        state: DueState::NotDue,
        missed_occurrences: 0,
        missed_count_capped: false,
        first_missed_unix: None,
        latest_missed_unix: None,
        next_run_unix: job.schedule.next_after(now_unix),
        overdue_secs: 0,
    };
    if !job.enabled {
        return DueAssessment {
            state: DueState::Disabled,
            next_run_unix: None,
            ..base
        };
    }
    if job.schedule == Schedule::Manual {
        return DueAssessment {
            state: DueState::Manual,
            ..base
        };
    }
    let Some(last) = last_success_unix else {
        return DueAssessment {
            state: DueState::NeverRun,
            ..base
        };
    };
    // Count occurrences in (last, now]. A last_success in the
    // future (clock moved backwards) yields none, not a panic.
    let mut missed = 0u32;
    let mut first = None;
    let mut latest = None;
    let mut capped = false;
    let mut cursor = last;
    while let Some(next) = job.schedule.next_after(cursor) {
        if next > now_unix {
            break;
        }
        if missed >= MAX_COUNTED_MISSED {
            capped = true;
            break;
        }
        missed += 1;
        first.get_or_insert(next);
        latest = Some(next);
        cursor = next;
    }
    if missed == 0 {
        return base;
    }
    let overdue_secs = now_unix.saturating_sub(latest.unwrap_or(now_unix));
    DueAssessment {
        state: if overdue_secs <= grace_secs {
            DueState::Due
        } else {
            DueState::Overdue
        },
        missed_occurrences: missed,
        missed_count_capped: capped,
        first_missed_unix: first,
        latest_missed_unix: latest,
        overdue_secs,
        ..base
    }
}

/// Assess many jobs, most overdue first (NeverRun ahead of Overdue,
/// then by overdue seconds, then job id for stability) — the order
/// a scheduler should drain a backlog in.
pub fn assess_jobs(
    jobs: &[(BackupJob, Option<u64>)],
    now_unix: u64,
    grace_secs: u64,
) -> Vec<DueAssessment> {
    let mut out: Vec<DueAssessment> = jobs
        .iter()
        .map(|(job, last)| assess_job(job, *last, now_unix, grace_secs))
        .collect();
    fn rank(s: DueState) -> u8 {
        match s {
            DueState::NeverRun => 0,
            DueState::Overdue => 1,
            DueState::Due => 2,
            DueState::NotDue => 3,
            DueState::Manual => 4,
            DueState::Disabled => 5,
        }
    }
    out.sort_by(|a, b| {
        rank(a.state)
            .cmp(&rank(b.state))
            .then_with(|| b.overdue_secs.cmp(&a.overdue_secs))
            .then_with(|| a.job_id.cmp(&b.job_id))
    });
    out
}

// ---------------------------------------------------------------- GFS retention

/// Grandfather-father-son retention: keep the newest snapshot of
/// each day for `keep_daily` days, of each week for `keep_weekly`
/// weeks, of each month for `keep_monthly` months, plus always the
/// `keep_last` newest. Zero disables a tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GfsPolicy {
    pub keep_last: usize,
    pub keep_daily: u64,
    pub keep_weekly: u64,
    pub keep_monthly: u64,
}

impl Default for GfsPolicy {
    fn default() -> Self {
        Self {
            keep_last: 3,
            keep_daily: 7,
            keep_weekly: 4,
            keep_monthly: 6,
        }
    }
}

impl GfsPolicy {
    pub fn label(&self) -> String {
        format!(
            "Keep last {}, daily {}d, weekly {}w, monthly {}mo",
            self.keep_last.max(1),
            self.keep_daily,
            self.keep_weekly,
            self.keep_monthly
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GfsDecision {
    pub snapshot_id: String,
    pub created_unix: u64,
    pub keep: bool,
    /// Why it is kept (empty when prunable).
    pub reasons: Vec<&'static str>,
}

const DAY: u64 = 86_400;

fn month_index(unix: u64) -> i64 {
    let (y, m, ..) = civil_from_unix(unix);
    y * 12 + m as i64
}

/// Plan GFS retention over `(snapshot_id, created_unix)` pairs in
/// any order. Pure: decides and explains, deletes nothing. The
/// newest snapshot overall is always kept (it is the restore point
/// of last resort), as is any future-dated snapshot.
pub fn plan_gfs_retention(
    snapshots: &[(String, u64)],
    policy: &GfsPolicy,
    now_unix: u64,
) -> Vec<GfsDecision> {
    let mut sorted: Vec<(String, u64)> = snapshots.to_vec();
    sorted.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    let n = sorted.len();
    let keep_last = policy.keep_last.max(1);
    let now_month = month_index(now_unix);

    // Newest snapshot index per bucket, per tier.
    let newest_in_bucket = |key: &dyn Fn(u64) -> i64| -> std::collections::BTreeMap<i64, usize> {
        let mut map = std::collections::BTreeMap::new();
        for (i, (_, created)) in sorted.iter().enumerate() {
            map.insert(key(*created), i); // later = newer wins
        }
        map
    };
    let daily_winners = newest_in_bucket(&|t| (t / DAY) as i64);
    // Week buckets aligned to the epoch (Thu-Wed); the alignment is
    // arbitrary but stable, which is all thinning needs.
    let weekly_winners = newest_in_bucket(&|t| (t / (7 * DAY)) as i64);
    let monthly_winners = newest_in_bucket(&month_index);

    sorted
        .iter()
        .enumerate()
        .map(|(i, (id, created))| {
            let mut reasons: Vec<&'static str> = Vec::new();
            if i + 1 == n {
                reasons.push("newest snapshot");
            }
            if n - i <= keep_last {
                reasons.push("within keep-last");
            }
            if *created > now_unix {
                reasons.push("future-dated (clock skew)");
            }
            let age = now_unix.saturating_sub(*created);
            if policy.keep_daily > 0
                && age < policy.keep_daily.saturating_mul(DAY)
                && daily_winners.get(&((*created / DAY) as i64)) == Some(&i)
            {
                reasons.push("daily tier");
            }
            if policy.keep_weekly > 0
                && age < policy.keep_weekly.saturating_mul(7 * DAY)
                && weekly_winners.get(&((*created / (7 * DAY)) as i64)) == Some(&i)
            {
                reasons.push("weekly tier");
            }
            if policy.keep_monthly > 0
                && now_month - month_index(*created)
                    < policy.keep_monthly.min(i64::MAX as u64) as i64
                && now_month >= month_index(*created)
                && monthly_winners.get(&month_index(*created)) == Some(&i)
            {
                reasons.push("monthly tier");
            }
            GfsDecision {
                snapshot_id: id.clone(),
                created_unix: *created,
                keep: !reasons.is_empty(),
                reasons,
            }
        })
        .collect()
}

/// Snapshot ids a GFS plan would prune, oldest first.
pub fn gfs_prune_candidates(plan: &[GfsDecision]) -> Vec<String> {
    plan.iter()
        .filter(|d| !d.keep)
        .map(|d| d.snapshot_id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn job(schedule: Schedule) -> BackupJob {
        let mut j = BackupJob::new("Docs", vec![PathBuf::from("/src")], PathBuf::from("/dst"));
        j.schedule = schedule;
        j
    }

    // 2026-12-15 12:00:00 UTC.
    const NOW: u64 = 1_797_336_000;

    #[test]
    fn due_overdue_and_missed_counting() {
        let daily = job(Schedule::Daily { hour: 2, minute: 0 });
        // Ran yesterday 02:00; today's 02:00 is 10h old.
        let a = assess_job(&daily, Some(NOW - DAY - 10 * 3600), NOW, 3600);
        assert_eq!(a.state, DueState::Overdue);
        assert_eq!(a.missed_occurrences, 1);
        assert!(a.should_run_now(CatchUpPolicy::RunOnceNow));
        assert!(!a.should_run_now(CatchUpPolicy::SkipMissed));

        // Machine off for 5 days: 5 missed daily runs, run once.
        let a = assess_job(&daily, Some(NOW - 5 * DAY - 10 * 3600), NOW, 3600);
        assert_eq!(a.missed_occurrences, 5);
        assert_eq!(a.latest_missed_unix, Some(NOW - 10 * 3600));

        // Ran an hour ago, next is tomorrow: not due.
        let a = assess_job(&daily, Some(NOW - 3600), NOW, 3600);
        assert_eq!(a.state, DueState::NotDue);
        assert_eq!(a.next_run_unix, Some(NOW + 14 * 3600));

        // Occurrence 30 min ago within 1h grace: Due, runs under
        // either catch-up policy.
        let j = job(Schedule::Daily {
            hour: 11,
            minute: 30,
        });
        let a = assess_job(&j, Some(NOW - DAY), NOW, 3600);
        assert_eq!(a.state, DueState::Due);
        assert!(a.should_run_now(CatchUpPolicy::SkipMissed));
    }

    #[test]
    fn never_run_disabled_manual_and_clock_skew() {
        let daily = job(Schedule::Daily { hour: 2, minute: 0 });
        let a = assess_job(&daily, None, NOW, 3600);
        assert_eq!(a.state, DueState::NeverRun);
        assert!(a.should_run_now(CatchUpPolicy::SkipMissed));

        let mut off = daily.clone();
        off.enabled = false;
        assert_eq!(assess_job(&off, None, NOW, 0).state, DueState::Disabled);

        let manual = job(Schedule::Manual);
        assert_eq!(assess_job(&manual, None, NOW, 0).state, DueState::Manual);

        // Last success in the future: not due, no panic, no misses.
        let a = assess_job(&daily, Some(NOW + DAY), NOW, 0);
        assert_eq!((a.state, a.missed_occurrences), (DueState::NotDue, 0));

        // Hourly untouched for two years: counting is capped.
        let hourly = job(Schedule::Hourly);
        let a = assess_job(&hourly, Some(NOW - 2 * 365 * DAY), NOW, 0);
        assert_eq!(a.missed_occurrences, MAX_COUNTED_MISSED);
        assert!(a.missed_count_capped);
    }

    #[test]
    fn history_last_success_ignores_failures() {
        let mk = |unix, event| HistoryEntry {
            unix,
            job_id: "docs".into(),
            event,
            snapshot_id: "s".into(),
            files: 0,
            bytes: 0,
            message: String::new(),
        };
        let entries = vec![
            mk(100, HistoryEvent::BackupCompleted),
            mk(300, HistoryEvent::BackupFailed),
            mk(200, HistoryEvent::BackupCompleted),
            mk(400, HistoryEvent::Verified),
        ];
        assert_eq!(last_success_from_history(&entries, "docs"), Some(200));
        assert_eq!(last_success_from_history(&entries, "other"), None);
    }

    #[test]
    fn assess_jobs_orders_backlog() {
        let mut a = job(Schedule::Daily { hour: 2, minute: 0 });
        a.id = "a-never".into();
        let mut b = job(Schedule::Daily { hour: 2, minute: 0 });
        b.id = "b-overdue".into();
        let mut c = job(Schedule::Daily { hour: 2, minute: 0 });
        c.id = "c-ok".into();
        let out = assess_jobs(
            &[(c, Some(NOW - 3600)), (b, Some(NOW - 3 * DAY)), (a, None)],
            NOW,
            3600,
        );
        let ids: Vec<&str> = out.iter().map(|d| d.job_id.as_str()).collect();
        assert_eq!(ids, ["a-never", "b-overdue", "c-ok"]);
    }

    #[test]
    fn gfs_thins_but_keeps_tail() {
        // Daily snapshots for 90 days ending now, plus a second
        // snapshot on the most recent day.
        let mut snaps: Vec<(String, u64)> = (0..90)
            .map(|d| (format!("day-{d}"), NOW - (89 - d) * DAY))
            .collect();
        snaps.push(("extra-today".into(), NOW - 3600));
        let plan = plan_gfs_retention(&snaps, &GfsPolicy::default(), NOW);
        let kept: Vec<&str> = plan
            .iter()
            .filter(|d| d.keep)
            .map(|d| d.snapshot_id.as_str())
            .collect();
        // Newest + keep-last always survive; the 90-day-old tail is
        // thinned to monthly winners, not kept whole.
        assert!(kept.contains(&"day-89"));
        assert!(plan.len() == 91 && kept.len() < 25, "kept {kept:?}");
        // Something older than the weekly window survives via the
        // monthly tier (that is the point of GFS).
        assert!(plan.iter().any(|d| d.keep
            && d.reasons.contains(&"monthly tier")
            && NOW - d.created_unix > 28 * DAY));
        // Every prune candidate has no keep reason; newest never prunes.
        let pruned = gfs_prune_candidates(&plan);
        assert!(!pruned.contains(&"day-89".to_string()));
        assert_eq!(pruned.len() + kept.len(), plan.len());
    }

    #[test]
    fn gfs_never_prunes_newest_or_future() {
        let snaps = vec![
            ("old".to_string(), NOW - 400 * DAY),
            ("future".to_string(), NOW + DAY),
        ];
        let policy = GfsPolicy {
            keep_last: 0,
            keep_daily: 0,
            keep_weekly: 0,
            keep_monthly: 0,
        };
        let plan = plan_gfs_retention(&snaps, &policy, NOW);
        assert!(
            plan.iter()
                .find(|d| d.snapshot_id == "future")
                .unwrap()
                .keep
        );
        assert!(!plan.iter().find(|d| d.snapshot_id == "old").unwrap().keep);
        // Single snapshot is always kept.
        let plan = plan_gfs_retention(&snaps[..1], &policy, NOW);
        assert!(plan[0].keep);
    }
}

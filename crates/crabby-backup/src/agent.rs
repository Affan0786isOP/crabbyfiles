//! Semantic agent API: a UI-free facade over backup jobs for
//! agents and automation, following the suite pattern
//! (crabby-paint / crabby-clipboard): explicit permissions,
//! confirmation for destructive control actions, and an audit
//! entry for every control attempt.
//!
//! Safety shape (restore + retention are the destructive
//! surfaces here):
//! - Default is read-only: jobs, snapshots, history, verify,
//!   and restore *planning* (which writes nothing).
//! - Restore is two-step through this facade: `plan_restore`
//!   stores the plan internally and returns only its summary;
//!   `execute_restore` runs exactly that stored plan (once,
//!   then clears it). An agent cannot hand the facade a
//!   fabricated plan, and `execute_restore` underneath
//!   re-validates destinations/symlinks/staleness before
//!   writing. `ConflictPolicy::Overwrite` additionally needs
//!   the separate `can_overwrite` grant.
//! - Retention pruning deletes snapshot directories, so it
//!   needs the separate `can_prune` grant on top of control +
//!   confirmation. It is never run implicitly by a backup.
//! - Removing a job from the facade's list deletes nothing on
//!   disk (snapshots stay); there is no delete-snapshot verb
//!   other than retention.
//!
//! Library facade only, not a network service / MCP endpoint;
//! see README. A future MCP transport must authenticate the
//! caller and map tools onto these methods, not bypass them.

use std::path::{Path, PathBuf};

use crate::integrity::verify_chain;
use crate::planning::{assess_job, last_success_from_history, plan_gfs_retention, GfsPolicy};
use crate::{
    apply_retention, compare_snapshots, execute_restore, list_snapshots, load_history, plan_gc,
    plan_restore, run_backup, verify_snapshot, BackupJob, ConflictPolicy, DeletedFile, FileEntry,
    FileVersion, GcPlan, GfsDecision, HistoryEntry, JobDraft, QuotaForecast, RestorePlan,
    RestoreReport, RunReport, SnapshotDiff, SnapshotGrowth, Timeline, VerifyReport,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    /// Allow restore with `ConflictPolicy::Overwrite`.
    pub can_overwrite: bool,
    /// Allow retention pruning (deletes snapshot directories).
    pub can_prune: bool,
    /// Allow creating/editing/enabling/deleting jobs in the
    /// facade's list. Deleting a job removes no snapshot data.
    pub can_manage_jobs: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_control: false,
            can_overwrite: false,
            can_prune: false,
            can_manage_jobs: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JobView {
    pub id: String,
    pub name: String,
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub enabled: bool,
    pub snapshot_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotView {
    pub id: String,
    pub created_unix: u64,
    pub files: usize,
    pub empty_dirs: usize,
    pub symlinks: usize,
    /// Directories with recorded mode/mtime metadata.
    pub dirs: usize,
    pub bytes: u64,
}

/// Summary of a stored restore plan (the plan itself never
/// leaves the facade).
#[derive(Clone, Debug, PartialEq)]
pub struct RestorePlanSummary {
    pub snapshot_id: String,
    pub target_root: PathBuf,
    pub policy: ConflictPolicy,
    pub summary: String,
    pub conflicts: usize,
    pub writable_bytes: u64,
}

/// Most rows any single agent list verb returns.
pub const MAX_AGENT_LIST: usize = 1_000;

/// Read-only health summary for one job: schedule due state,
/// snapshot count/latest, and parent-chain soundness. No paths.
#[derive(Clone, Debug, PartialEq)]
pub struct HealthView {
    pub job_id: String,
    pub enabled: bool,
    pub due_state: String,
    pub due_label: String,
    pub missed_occurrences: u32,
    pub next_run_unix: Option<u64>,
    pub last_success_unix: Option<u64>,
    pub snapshots: usize,
    pub latest_snapshot_id: Option<String>,
    pub latest_files: usize,
    pub latest_bytes: u64,
    pub chain_sound: bool,
    pub chain_issues: usize,
    pub chain_warnings: usize,
}

/// Storage growth series plus quota forecast for one job
/// (Leap-5 timeline wiring). Growth rows are the newest
/// [`MAX_AGENT_LIST`] snapshots, oldest-first within the window.
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineStorageView {
    pub job_id: String,
    pub snapshots_total: usize,
    pub growth: Vec<SnapshotGrowth>,
    pub forecast: QuotaForecast,
}

pub struct AgentApi {
    pub jobs: Vec<BackupJob>,
    pending_restore: Option<RestorePlan>,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(jobs: Vec<BackupJob>, permissions: AgentPermissions) -> Self {
        Self {
            jobs,
            pending_restore: None,
            permissions,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        // Bounded audit (suite pattern, matches crabby-store):
        // keep the newest 512 entries, and cap each detail so a
        // hostile job name / path cannot bloat the log. Truncation
        // is marked, never silent.
        if self.audit.len() >= 512 {
            self.audit.drain(..self.audit.len() - 511);
        }
        let detail = if detail.chars().count() > 512 {
            let kept: String = detail.chars().take(512).collect();
            format!("{kept}... [truncated]")
        } else {
            detail
        };
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    fn job(&self, id: &str) -> Result<&BackupJob, String> {
        self.jobs
            .iter()
            .find(|j| j.id == id)
            .ok_or_else(|| format!("no backup job with id {id:?}"))
    }

    pub fn list_jobs(&self) -> Result<Vec<JobView>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read backup jobs".into());
        }
        Ok(self
            .jobs
            .iter()
            .take(MAX_AGENT_LIST)
            .map(|j| JobView {
                id: j.id.clone(),
                name: j.name.clone(),
                sources: j.sources.clone(),
                destination: j.destination.clone(),
                enabled: j.enabled,
                snapshot_count: list_snapshots(j).len(),
            })
            .collect())
    }

    pub fn list_snapshots(&self, job_id: &str) -> Result<Vec<SnapshotView>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read backup jobs".into());
        }
        let snapshots = list_snapshots(self.job(job_id)?);
        // Newest MAX_AGENT_LIST, still oldest-first within the
        // window: an agent listing a decade of hourly snapshots
        // gets the recent restore points, not an unbounded vec.
        let skip = snapshots.len().saturating_sub(MAX_AGENT_LIST);
        Ok(snapshots
            .iter()
            .skip(skip)
            .map(|s| SnapshotView {
                id: s.id.clone(),
                created_unix: s.manifest.created_unix,
                files: s.manifest.files.len(),
                empty_dirs: s.manifest.empty_dirs.len(),
                symlinks: s.manifest.symlinks.len(),
                dirs: s.manifest.dirs.len(),
                bytes: s.manifest.total_bytes(),
            })
            .collect())
    }

    pub fn history(&self, job_id: &str) -> Result<Vec<HistoryEntry>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read backup jobs".into());
        }
        let mut entries = load_history(&self.job(job_id)?.job_dir());
        // Newest 500: truncating the front kept the oldest
        // entries and hid every recent failure.
        if entries.len() > 500 {
            entries.drain(..entries.len() - 500);
        }
        Ok(entries)
    }

    fn read_gate(&mut self, action: &str, now: i64) -> Result<(), String> {
        if !self.permissions.can_read {
            self.log(
                now,
                action,
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read backup jobs".into());
        }
        Ok(())
    }

    /// Schedule/chain/latest-snapshot health for one job.
    /// Read-only; audited like verify.
    pub fn health(&mut self, job_id: &str, now: i64) -> Result<HealthView, String> {
        self.read_gate("health", now)?;
        let job = self.job(job_id)?.clone();
        let snapshots = list_snapshots(&job);
        let history = load_history(&job.job_dir());
        let last_success = last_success_from_history(&history, &job.id);
        let due = assess_job(&job, last_success, now.max(0) as u64, 3600);
        let chain = verify_chain(&job);
        let latest = snapshots.last();
        let view = HealthView {
            job_id: job.id.clone(),
            enabled: job.enabled,
            due_state: format!("{:?}", due.state),
            due_label: due.label(),
            missed_occurrences: due.missed_occurrences,
            next_run_unix: due.next_run_unix,
            last_success_unix: last_success,
            snapshots: snapshots.len(),
            latest_snapshot_id: latest.map(|s| s.id.clone()),
            latest_files: latest.map(|s| s.manifest.files.len()).unwrap_or(0),
            latest_bytes: latest.map(|s| s.manifest.total_bytes()).unwrap_or(0),
            chain_sound: chain.is_sound(),
            chain_issues: chain.issues.len(),
            chain_warnings: chain.warnings.len(),
        };
        self.log(
            now,
            "health",
            format!(
                "{job_id}: {} snapshot(s), due {}, chain {} issue(s)",
                view.snapshots, view.due_state, view.chain_issues
            ),
            true,
            "no state changed",
        );
        Ok(view)
    }

    /// Health for every job (bounded to [`MAX_AGENT_LIST`]
    /// jobs), for a host dashboard / overnight check that would
    /// otherwise call `health` per job and guess at the rest.
    /// Read-only; each job is audited like `health`.
    pub fn health_all(&mut self, now: i64) -> Result<Vec<HealthView>, String> {
        self.read_gate("health_all", now)?;
        let ids: Vec<String> = self
            .jobs
            .iter()
            .take(MAX_AGENT_LIST)
            .map(|j| j.id.clone())
            .collect();
        let mut out = Vec::with_capacity(ids.len());
        for id in &ids {
            out.push(self.health(id, now)?);
        }
        Ok(out)
    }

    /// Manifest-deep diff of two snapshots of one job (Verify is
    /// the re-hash check). Read-only; audited.
    pub fn compare(
        &mut self,
        job_id: &str,
        from_snapshot_id: &str,
        to_snapshot_id: &str,
        now: i64,
    ) -> Result<SnapshotDiff, String> {
        self.read_gate("compare", now)?;
        let from = self.snapshot_dir(job_id, from_snapshot_id)?;
        let to = self.snapshot_dir(job_id, to_snapshot_id)?;
        match compare_snapshots(&from, &to) {
            Ok(diff) => {
                self.log(
                    now,
                    "compare",
                    format!("{job_id}: {}", diff.summary()),
                    true,
                    "no state changed",
                );
                Ok(diff)
            }
            Err(e) => {
                self.log(
                    now,
                    "compare",
                    format!("{job_id}: {e}"),
                    false,
                    "no state changed",
                );
                Err(e.to_string())
            }
        }
    }

    /// Chunk garbage-collection plan. Plan only: executing GC
    /// stays a local CLI/GUI action, never an agent verb.
    pub fn gc_plan(&mut self, job_id: &str, now: i64) -> Result<GcPlan, String> {
        self.read_gate("gc_plan", now)?;
        let job = self.job(job_id)?.clone();
        match plan_gc(&job) {
            Ok(plan) => {
                self.log(
                    now,
                    "gc_plan",
                    format!("{job_id}: {}", plan.summary()),
                    true,
                    "plan only; nothing deleted",
                );
                Ok(plan)
            }
            Err(e) => {
                self.log(
                    now,
                    "gc_plan",
                    format!("{job_id}: {e}"),
                    false,
                    "no state changed",
                );
                Err(e.to_string())
            }
        }
    }

    /// GFS retention plan (default policy) with a reason per kept
    /// snapshot. Plan only; pruning is `apply_retention` behind
    /// its separate grant + confirmation.
    pub fn retention_plan(&mut self, job_id: &str, now: i64) -> Result<Vec<GfsDecision>, String> {
        self.read_gate("retention_plan", now)?;
        let job = self.job(job_id)?.clone();
        let stamps: Vec<(String, u64)> = list_snapshots(&job)
            .iter()
            .map(|s| (s.id.clone(), s.manifest.created_unix))
            .collect();
        let decisions = plan_gfs_retention(&stamps, &GfsPolicy::default(), now.max(0) as u64);
        let prune = decisions.iter().filter(|d| !d.keep).count();
        self.log(
            now,
            "retention_plan",
            format!(
                "{job_id}: {} snapshot(s), {prune} prunable under GFS default",
                decisions.len()
            ),
            true,
            "plan only; nothing deleted",
        );
        Ok(decisions)
    }

    /// Build the cross-snapshot timeline for a job from its
    /// on-disk manifests (Leap-5: the Leap-4 timeline was
    /// library-only; these verbs are its agent surface).
    /// Read-only; a job with no snapshots is an honest error,
    /// not an empty timeline.
    fn timeline(&self, job_id: &str) -> Result<Timeline, String> {
        let job = self.job(job_id)?;
        let manifests: Vec<_> = list_snapshots(job)
            .into_iter()
            .map(|s| s.manifest)
            .collect();
        if manifests.is_empty() {
            return Err(format!("job {job_id:?} has no snapshots yet"));
        }
        Timeline::new(manifests).map_err(|e| e.to_string())
    }

    fn bounded_limit(limit: usize) -> usize {
        limit.clamp(1, MAX_AGENT_LIST)
    }

    /// Every distinct version of one path across the job's
    /// snapshots (newest [`MAX_AGENT_LIST`] versions).
    /// Read-only; audited.
    pub fn file_history(
        &mut self,
        job_id: &str,
        rel_path: &str,
        now: i64,
    ) -> Result<Vec<FileVersion>, String> {
        self.read_gate("file_history", now)?;
        if rel_path.is_empty() {
            self.log(
                now,
                "file_history",
                format!("{job_id}: empty path refused"),
                false,
                "no state changed",
            );
            return Err("rel_path must not be empty".into());
        }
        let timeline = self.timeline(job_id)?;
        let mut versions = timeline.file_history(rel_path);
        let total = versions.len();
        if versions.len() > MAX_AGENT_LIST {
            versions.drain(..versions.len() - MAX_AGENT_LIST);
        }
        self.log(
            now,
            "file_history",
            format!(
                "{job_id}: {rel_path:?} has {total} version(s), {} returned",
                versions.len()
            ),
            true,
            "no state changed",
        );
        Ok(versions)
    }

    /// Deleted-file recovery candidates: paths absent from the
    /// snapshot in effect at `at_unix` (default latest), each
    /// with its last recoverable version. Read-only; audited.
    pub fn deleted_files(
        &mut self,
        job_id: &str,
        at_unix: Option<u64>,
        limit: usize,
        now: i64,
    ) -> Result<Vec<DeletedFile>, String> {
        self.read_gate("deleted_files", now)?;
        let timeline = self.timeline(job_id)?;
        let out = timeline.deleted_files(at_unix, Self::bounded_limit(limit));
        self.log(
            now,
            "deleted_files",
            format!("{job_id}: {} deleted-file candidate(s) returned", out.len()),
            true,
            "no state changed",
        );
        Ok(out)
    }

    /// Case-insensitive path search in the snapshot in effect
    /// at `at_unix` (default latest). An empty query matches
    /// nothing. Read-only; audited.
    pub fn timeline_search(
        &mut self,
        job_id: &str,
        query: &str,
        at_unix: Option<u64>,
        limit: usize,
        now: i64,
    ) -> Result<Vec<FileEntry>, String> {
        self.read_gate("timeline_search", now)?;
        let timeline = self.timeline(job_id)?;
        let out = timeline.search(query, at_unix, Self::bounded_limit(limit));
        self.log(
            now,
            "timeline_search",
            format!("{job_id}: search {query:?} returned {} file(s)", out.len()),
            true,
            "no state changed",
        );
        Ok(out)
    }

    /// Paths with the most distinct versions, for spotting
    /// churn hotspots. Read-only; audited.
    pub fn most_changed(
        &mut self,
        job_id: &str,
        min_versions: usize,
        limit: usize,
        now: i64,
    ) -> Result<Vec<(String, usize)>, String> {
        self.read_gate("most_changed", now)?;
        let timeline = self.timeline(job_id)?;
        let out = timeline.most_changed_paths(min_versions.max(1), Self::bounded_limit(limit));
        self.log(
            now,
            "most_changed",
            format!("{job_id}: {} churn hotspot(s) returned", out.len()),
            true,
            "no state changed",
        );
        Ok(out)
    }

    /// Unique-chunk storage growth per snapshot plus a linear
    /// quota forecast. The forecast is a least-squares fit over
    /// history, not a promise; retention/GC are not modelled.
    /// Read-only; audited.
    pub fn storage_forecast(
        &mut self,
        job_id: &str,
        quota_bytes: u64,
        now: i64,
    ) -> Result<TimelineStorageView, String> {
        self.read_gate("storage_forecast", now)?;
        let timeline = self.timeline(job_id)?;
        let mut growth = timeline.growth();
        let snapshots_total = growth.len();
        if growth.len() > MAX_AGENT_LIST {
            growth.drain(..growth.len() - MAX_AGENT_LIST);
        }
        let forecast = timeline.forecast_quota(quota_bytes);
        self.log(
            now,
            "storage_forecast",
            format!(
                "{job_id}: {snapshots_total} snapshot(s), store {} byte(s), quota {quota_bytes}",
                forecast.current_store_bytes
            ),
            true,
            "no state changed",
        );
        Ok(TimelineStorageView {
            job_id: job_id.to_string(),
            snapshots_total,
            growth,
            forecast,
        })
    }

    /// Re-hash a snapshot. Read-only, but touches every backed-up
    /// file, so it is audited.
    pub fn verify(
        &mut self,
        job_id: &str,
        snapshot_id: &str,
        now: i64,
    ) -> Result<VerifyReport, String> {
        if !self.permissions.can_read {
            self.log(
                now,
                "verify",
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read backup jobs".into());
        }
        let dir = self.snapshot_dir(job_id, snapshot_id).map_err(|e| {
            self.log(now, "verify", e.clone(), false, "no state changed");
            e
        })?;
        match verify_snapshot(&dir) {
            Ok(report) => {
                self.log(
                    now,
                    "verify",
                    format!("{job_id}/{snapshot_id}: {}", report.summary()),
                    report.is_healthy(),
                    "no state changed",
                );
                Ok(report)
            }
            Err(e) => {
                self.log(
                    now,
                    "verify",
                    format!("{job_id}/{snapshot_id}: {e}"),
                    false,
                    "no state changed",
                );
                Err(e.to_string())
            }
        }
    }

    fn snapshot_dir(&self, job_id: &str, snapshot_id: &str) -> Result<PathBuf, String> {
        let job = self.job(job_id)?;
        list_snapshots(job)
            .into_iter()
            .find(|s| s.id == snapshot_id)
            .map(|s| s.dir)
            .ok_or_else(|| format!("no snapshot {snapshot_id:?} for job {job_id:?}"))
    }

    /// Plan a restore (writes nothing) and store the plan for a
    /// later confirmed `execute_restore`. Planning again
    /// replaces any pending plan.
    pub fn plan_restore(
        &mut self,
        job_id: &str,
        snapshot_id: &str,
        target_root: &Path,
        policy: ConflictPolicy,
        now: i64,
    ) -> Result<RestorePlanSummary, String> {
        if !self.permissions.can_read {
            self.log(
                now,
                "plan_restore",
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read backup jobs".into());
        }
        let dir = self.snapshot_dir(job_id, snapshot_id).map_err(|e| {
            self.log(now, "plan_restore", e.clone(), false, "no state changed");
            e
        })?;
        match plan_restore(&dir, target_root, policy) {
            Ok(plan) => {
                let summary = RestorePlanSummary {
                    snapshot_id: plan.snapshot_id.clone(),
                    target_root: plan.target_root.clone(),
                    policy: plan.policy,
                    summary: plan.summary(),
                    conflicts: plan.conflicts(),
                    writable_bytes: plan.writable_bytes(),
                };
                self.log(
                    now,
                    "plan_restore",
                    format!(
                        "{job_id}/{snapshot_id} -> {} ({policy:?}): {}",
                        target_root.display(),
                        summary.summary
                    ),
                    true,
                    "planning writes nothing; execute_restore is the destructive step",
                );
                self.pending_restore = Some(plan);
                Ok(summary)
            }
            Err(e) => {
                self.log(
                    now,
                    "plan_restore",
                    format!("{job_id}/{snapshot_id}: {e}"),
                    false,
                    "no state changed",
                );
                Err(e.to_string())
            }
        }
    }

    /// Summary of the pending restore plan, if any. The bus
    /// adapter uses this to (a) show the approver exactly what
    /// `execute_restore` will run — that verb takes no
    /// arguments, so without this the approval would be for an
    /// empty argument object — and (b) refuse an Overwrite
    /// plan presented through the non-overwrite verb.
    pub fn pending_restore_summary(&self) -> Option<RestorePlanSummary> {
        self.pending_restore
            .as_ref()
            .map(|plan| RestorePlanSummary {
                snapshot_id: plan.snapshot_id.clone(),
                target_root: plan.target_root.clone(),
                policy: plan.policy,
                summary: plan.summary(),
                conflicts: plan.conflicts(),
                writable_bytes: plan.writable_bytes(),
            })
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let read_reason = if self.permissions.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let control_reason = if !self.permissions.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if self.permissions.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        let mk = |name, description, allowed, confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation: confirmation,
            reason,
        };
        vec![
            mk(
                "list_jobs",
                "Jobs and snapshot counts",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "verify",
                "Re-hash a snapshot (audited)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "plan_restore",
                "Plan a restore, writes nothing",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "health",
                "Schedule due state, latest snapshot, chain soundness",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "health_all",
                "Health summary for every job (bounded)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "compare",
                "Manifest diff of two snapshots (audited)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "gc_plan",
                "Chunk GC plan only; deletes nothing",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "retention_plan",
                "GFS retention plan only; deletes nothing",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "file_history",
                "Every version of one path across snapshots (bounded)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "deleted_files",
                "Deleted-file recovery candidates with last version",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "timeline_search",
                "Path search in the snapshot in effect at a time",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "most_changed",
                "Paths with the most distinct versions (churn hotspots)",
                self.permissions.can_read,
                false,
                read_reason.clone(),
            ),
            mk(
                "storage_forecast",
                "Unique-chunk growth series + linear quota forecast",
                self.permissions.can_read,
                false,
                read_reason,
            ),
            mk(
                "run_backup",
                "Run a backup job now",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "execute_restore",
                "Execute the pending restore plan",
                self.permissions.can_control,
                self.permissions.require_confirmation,
                control_reason.clone(),
            ),
            mk(
                "execute_restore_overwrite",
                "Execute a pending Overwrite-policy restore",
                self.permissions.can_control && self.permissions.can_overwrite,
                self.permissions.require_confirmation,
                if !self.permissions.can_overwrite {
                    "permission denied: overwriting needs can_overwrite".into()
                } else {
                    control_reason.clone()
                },
            ),
            mk(
                "create_job",
                "Create a backup job (validated draft)",
                self.permissions.can_control && self.permissions.can_manage_jobs,
                self.permissions.require_confirmation,
                if !self.permissions.can_manage_jobs {
                    "permission denied: job management needs can_manage_jobs".into()
                } else {
                    control_reason.clone()
                },
            ),
            mk(
                "update_job",
                "Edit a backup job (id preserved)",
                self.permissions.can_control && self.permissions.can_manage_jobs,
                self.permissions.require_confirmation,
                if !self.permissions.can_manage_jobs {
                    "permission denied: job management needs can_manage_jobs".into()
                } else {
                    control_reason.clone()
                },
            ),
            mk(
                "set_job_enabled",
                "Enable or disable a backup job",
                self.permissions.can_control && self.permissions.can_manage_jobs,
                self.permissions.require_confirmation,
                if !self.permissions.can_manage_jobs {
                    "permission denied: job management needs can_manage_jobs".into()
                } else {
                    control_reason.clone()
                },
            ),
            mk(
                "delete_job",
                "Remove a job from the list (snapshots stay on disk)",
                self.permissions.can_control && self.permissions.can_manage_jobs,
                self.permissions.require_confirmation,
                if !self.permissions.can_manage_jobs {
                    "permission denied: job management needs can_manage_jobs".into()
                } else {
                    control_reason.clone()
                },
            ),
            mk(
                "apply_retention",
                "Prune old snapshots (deletes directories)",
                self.permissions.can_control && self.permissions.can_prune,
                self.permissions.require_confirmation,
                if !self.permissions.can_prune {
                    "permission denied: pruning needs can_prune".into()
                } else {
                    control_reason
                },
            ),
        ]
    }

    fn gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    pub fn run_backup(
        &mut self,
        job_id: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<RunReport, String> {
        self.gate("run_backup", confirmed, now)?;
        let job = match self.job(job_id) {
            Ok(j) => j.clone(),
            Err(e) => {
                self.log(now, "run_backup", e.clone(), false, "no state changed");
                return Err(e);
            }
        };
        match run_backup(&job, now.max(0) as u64) {
            Ok(report) => {
                self.log(
                    now,
                    "run_backup",
                    format!(
                        "{job_id}: snapshot {} ({} files)",
                        report.snapshot_id,
                        report.manifest.files.len()
                    ),
                    true,
                    "the new snapshot can be pruned by retention; sources were not modified",
                );
                Ok(report)
            }
            Err(e) => {
                self.log(
                    now,
                    "run_backup",
                    format!("{job_id}: {e}"),
                    false,
                    "partial snapshot was cleaned up",
                );
                Err(e.to_string())
            }
        }
    }

    /// Execute the plan stored by `plan_restore`, exactly once.
    /// An Overwrite-policy plan needs `can_overwrite`.
    pub fn execute_restore(&mut self, confirmed: bool, now: i64) -> Result<RestoreReport, String> {
        self.gate("execute_restore", confirmed, now)?;
        let Some(plan) = self.pending_restore.take() else {
            self.log(
                now,
                "execute_restore",
                "refused: no pending plan".into(),
                false,
                "no state changed",
            );
            return Err("no pending restore plan; call plan_restore first".into());
        };
        if plan.policy == ConflictPolicy::Overwrite && !self.permissions.can_overwrite {
            // Keep the plan so the host can grant + retry, or re-plan.
            let detail = format!(
                "refused: Overwrite policy needs can_overwrite ({} -> {})",
                plan.snapshot_id,
                plan.target_root.display()
            );
            self.pending_restore = Some(plan);
            self.log(now, "execute_restore", detail, false, "no state changed");
            return Err("permission denied: overwriting restore needs can_overwrite".into());
        }
        match execute_restore(&plan) {
            Ok(report) => {
                self.log(now, "execute_restore", format!("{} -> {}: {} copied, {} overwritten, {} renamed, {} skipped, {} metadata-only, {} hard-linked", plan.snapshot_id, plan.target_root.display(), report.copied, report.overwritten, report.renamed, report.skipped, report.metadata_updated, report.hardlinks_created), true, "overwritten files cannot be restored from the target; the snapshot itself is unchanged");
                Ok(report)
            }
            Err(e) => {
                self.log(now, "execute_restore", format!("{}: {e}", plan.snapshot_id), false, "preflight refusals write nothing; a mid-restore I/O error may leave earlier files restored");
                Err(e.to_string())
            }
        }
    }

    /// Prune snapshots per the job's retention policy. Deletes
    /// directories: needs `can_prune` + control + confirmation.
    pub fn apply_retention(
        &mut self,
        job_id: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<Vec<String>, String> {
        self.gate("apply_retention", confirmed, now)?;
        if !self.permissions.can_prune {
            self.log(
                now,
                "apply_retention",
                "refused: can_prune not granted".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: pruning needs can_prune".into());
        }
        let job = match self.job(job_id) {
            Ok(j) => j.clone(),
            Err(e) => {
                self.log(now, "apply_retention", e.clone(), false, "no state changed");
                return Err(e);
            }
        };
        match apply_retention(&job, now.max(0) as u64) {
            Ok(removed) => {
                self.log(
                    now,
                    "apply_retention",
                    format!("{job_id}: pruned {removed:?}"),
                    true,
                    "pruned snapshots cannot be restored",
                );
                Ok(removed)
            }
            Err(e) => {
                self.log(
                    now,
                    "apply_retention",
                    format!("{job_id}: {e}"),
                    false,
                    "some snapshots may already have been pruned",
                );
                Err(e.to_string())
            }
        }
    }

    fn gate_manage(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate(action, confirmed, now)?;
        if !self.permissions.can_manage_jobs {
            self.log(
                now,
                action,
                "refused: can_manage_jobs not granted".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: job management needs can_manage_jobs".into());
        }
        Ok(())
    }

    /// Create a job from a validated draft. In-memory list
    /// only: persisting to a jobs file is the host's job (see
    /// `editor::create_job_in_file` for the file path).
    pub fn create_job(
        &mut self,
        draft: &JobDraft,
        confirmed: bool,
        now: i64,
    ) -> Result<BackupJob, String> {
        self.gate_manage("create_job", confirmed, now)?;
        if draft.editing_id.is_some() {
            self.log(
                now,
                "create_job",
                "refused: draft carries editing id".into(),
                false,
                "no state changed",
            );
            return Err("create draft must not carry an editing id".into());
        }
        match draft.to_job(&self.jobs) {
            Ok(job) => {
                self.log(
                    now,
                    "create_job",
                    format!("created {} ({})", job.name, job.id),
                    true,
                    "delete_job removes it; no snapshot data exists yet",
                );
                self.jobs.push(job.clone());
                Ok(job)
            }
            Err(e) => {
                self.log(now, "create_job", e.to_string(), false, "no state changed");
                Err(e.to_string())
            }
        }
    }

    /// Edit a job; the id is preserved so snapshots stay
    /// attached. Destination changes move no data.
    pub fn update_job(
        &mut self,
        job_id: &str,
        draft: &JobDraft,
        confirmed: bool,
        now: i64,
    ) -> Result<BackupJob, String> {
        self.gate_manage("update_job", confirmed, now)?;
        let Some(pos) = self.jobs.iter().position(|j| j.id == job_id) else {
            let e = format!("no backup job with id {job_id:?}");
            self.log(now, "update_job", e.clone(), false, "no state changed");
            return Err(e);
        };
        let mut draft = draft.clone();
        draft.editing_id = Some(job_id.to_string());
        match draft.to_job(&self.jobs) {
            Ok(job) => {
                self.log(
                    now,
                    "update_job",
                    format!("updated {} ({})", job.name, job.id),
                    true,
                    "edit again to revert; snapshot data was not moved",
                );
                self.jobs[pos] = job.clone();
                Ok(job)
            }
            Err(e) => {
                self.log(now, "update_job", e.to_string(), false, "no state changed");
                Err(e.to_string())
            }
        }
    }

    pub fn set_job_enabled(
        &mut self,
        job_id: &str,
        enabled: bool,
        confirmed: bool,
        now: i64,
    ) -> Result<BackupJob, String> {
        self.gate_manage("set_job_enabled", confirmed, now)?;
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == job_id) else {
            let e = format!("no backup job with id {job_id:?}");
            self.log(now, "set_job_enabled", e.clone(), false, "no state changed");
            return Err(e);
        };
        job.enabled = enabled;
        let out = job.clone();
        self.log(
            now,
            "set_job_enabled",
            format!("{job_id} enabled={enabled}"),
            true,
            "toggle back to revert",
        );
        Ok(out)
    }

    /// Remove a job from the list. Snapshot data under its
    /// destination is never deleted here.
    pub fn delete_job(
        &mut self,
        job_id: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<BackupJob, String> {
        self.gate_manage("delete_job", confirmed, now)?;
        let Some(pos) = self.jobs.iter().position(|j| j.id == job_id) else {
            let e = format!("no backup job with id {job_id:?}");
            self.log(now, "delete_job", e.clone(), false, "no state changed");
            return Err(e);
        };
        let removed = self.jobs.remove(pos);
        self.log(
            now,
            "delete_job",
            format!(
                "removed {} ({}); snapshots under {} stay on disk",
                removed.name,
                removed.id,
                removed.job_dir().display()
            ),
            true,
            "re-create the job to reattach its snapshots",
        );
        Ok(removed)
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Retention;

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-backup-agent-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn setup(tag: &str) -> (PathBuf, BackupJob) {
        let root = tempdir(tag);
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"alpha").unwrap();
        let mut job = BackupJob::new("Docs", vec![src], root.join("dest"));
        job.retention = Retention {
            keep_last: 1,
            keep_days: None,
        };
        (root, job)
    }

    #[test]
    fn read_only_default() {
        let (root, job) = setup("ro");
        let id = job.id.clone();
        let mut api = AgentApi::new(vec![job], AgentPermissions::default());
        assert_eq!(api.list_jobs().unwrap().len(), 1);
        assert!(api.run_backup(&id, true, 1_700_000_000).is_err());
        assert!(api.execute_restore(true, 1_700_000_001).is_err());
        assert!(api.apply_retention(&id, true, 1_700_000_002).is_err());
        assert_eq!(api.audit().len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn leap1_health_compare_gc_and_retention_plans_are_read_only() {
        let (root, job) = setup("leap1-read");
        let id = job.id.clone();
        let mut api = AgentApi::new(
            vec![job],
            AgentPermissions {
                can_control: true,
                ..AgentPermissions::default()
            },
        );
        let first = api.run_backup(&id, true, 1_700_000_000).unwrap();
        std::fs::write(root.join("src/a.txt"), b"alpha changed").unwrap();
        let second = api.run_backup(&id, true, 1_700_086_400).unwrap();
        let health = api.health(&id, 1_700_086_500).unwrap();
        assert_eq!(health.snapshots, 2);
        assert_eq!(
            health.latest_snapshot_id.as_deref(),
            Some(second.snapshot_id.as_str())
        );
        assert!(health.chain_sound);
        let diff = api
            .compare(&id, &first.snapshot_id, &second.snapshot_id, 1_700_086_501)
            .unwrap();
        assert_eq!(diff.changed.len(), 1);
        let gc = api.gc_plan(&id, 1_700_086_502).unwrap();
        assert_eq!(gc.snapshots_scanned, 2);
        assert!(gc.missing_referenced.is_empty());
        let plan = api.retention_plan(&id, 1_700_086_503).unwrap();
        assert_eq!(plan.len(), 2);
        assert!(plan.iter().all(|d| d.keep), "newest + keep-last: {plan:?}");
        // Plans deleted nothing; unknown ids refused.
        assert_eq!(api.list_snapshots(&id).unwrap().len(), 2);
        assert!(api.health("nope", 1).is_err());
        assert!(api.compare(&id, "nope", &second.snapshot_id, 1).is_err());
        // Read gate: no can_read, no health/compare/plans.
        let mut blind = AgentApi::new(
            api.jobs.clone(),
            AgentPermissions {
                can_read: false,
                ..AgentPermissions::default()
            },
        );
        assert!(blind.health(&id, 1).is_err());
        assert!(blind.gc_plan(&id, 1).is_err());
        assert!(blind.retention_plan(&id, 1).is_err());
        assert!(api
            .actions()
            .iter()
            .any(|a| a.name == "health" && a.allowed));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn job_management_needs_its_own_grant_and_confirmation() {
        let (root, job) = setup("manage");
        let draft = JobDraft {
            name: "Photos".into(),
            sources: vec![root.join("src")],
            destination: root.join("dest2"),
            ..JobDraft::default()
        };
        // Control without can_manage_jobs: refused + audited.
        let mut api = AgentApi::new(
            vec![job.clone()],
            AgentPermissions {
                can_control: true,
                ..AgentPermissions::default()
            },
        );
        assert!(api.create_job(&draft, true, 1).is_err());
        assert!(api.delete_job(&job.id, true, 2).is_err());
        // With the grant, confirmation is still required.
        let mut api = AgentApi::new(
            vec![job.clone()],
            AgentPermissions {
                can_control: true,
                can_manage_jobs: true,
                ..AgentPermissions::default()
            },
        );
        assert!(api.create_job(&draft, false, 3).is_err());
        let created = api.create_job(&draft, true, 4).unwrap();
        assert_eq!(created.id, "photos");
        let renamed = JobDraft {
            name: "Pictures".into(),
            ..draft.clone()
        };
        let updated = api.update_job("photos", &renamed, true, 5).unwrap();
        assert_eq!(updated.id, "photos");
        assert!(
            !api.set_job_enabled("photos", false, true, 6)
                .unwrap()
                .enabled
        );
        let removed = api.delete_job("photos", true, 7).unwrap();
        assert_eq!(removed.id, "photos");
        assert_eq!(api.list_jobs().unwrap().len(), 1);
        assert!(api
            .actions()
            .iter()
            .any(|a| a.name == "create_job" && a.allowed));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backup_plan_execute_and_prune_gates() {
        let (root, job) = setup("flow");
        let id = job.id.clone();
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            can_overwrite: false,
            can_prune: false,
            can_manage_jobs: false,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(vec![job], perms);
        assert!(api.run_backup(&id, false, 1_700_000_000).is_err());
        let report = api.run_backup(&id, true, 1_700_000_000).unwrap();
        let target = root.join("restore");
        // Overwrite plan executes only with can_overwrite.
        api.plan_restore(
            &id,
            &report.snapshot_id,
            &target,
            ConflictPolicy::Overwrite,
            1_700_000_010,
        )
        .unwrap();
        assert!(api.execute_restore(true, 1_700_000_011).is_err());
        // Re-plan with a safe policy and execute once.
        api.plan_restore(
            &id,
            &report.snapshot_id,
            &target,
            ConflictPolicy::FailOnConflict,
            1_700_000_012,
        )
        .unwrap();
        let restored = api.execute_restore(true, 1_700_000_013).unwrap();
        assert_eq!(restored.copied, 1);
        assert_eq!(std::fs::read(target.join("0-src/a.txt")).unwrap(), b"alpha");
        // Plan was consumed.
        assert!(api.execute_restore(true, 1_700_000_014).is_err());
        // Prune needs its own grant.
        assert!(api.apply_retention(&id, true, 1_700_000_020).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn leap2_health_all_and_bounded_audit() {
        let (root, job) = setup("health-all");
        let mut api = AgentApi::new(vec![job], AgentPermissions::default());
        let all = api.health_all(1_700_000_000).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].snapshots, 0);
        assert!(api
            .actions()
            .iter()
            .any(|a| a.name == "health_all" && a.allowed));
        // Audit stays bounded under repeated refused calls.
        for i in 0..600 {
            let _ = api.health("nope", i);
        }
        assert!(api.audit().len() <= 512);
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn leap5_timeline_verbs_are_read_only_bounded_and_audited() {
        let (root, job) = setup("leap5-timeline");
        let id = job.id.clone();
        std::fs::write(root.join("src/b.txt"), b"beta").unwrap();
        let mut api = AgentApi::new(
            vec![job],
            AgentPermissions {
                can_control: true,
                ..AgentPermissions::default()
            },
        );
        // No snapshots yet: honest error, not an empty timeline.
        assert!(api.file_history(&id, "a.txt", 1).is_err());
        api.run_backup(&id, true, 1_700_000_000).unwrap();
        std::fs::write(root.join("src/a.txt"), b"alpha changed").unwrap();
        std::fs::remove_file(root.join("src/b.txt")).unwrap();
        api.run_backup(&id, true, 1_700_086_400).unwrap();

        let hits = api
            .timeline_search(&id, "A.TXT", None, 10, 1_700_086_500)
            .unwrap();
        assert_eq!(hits.len(), 1);
        let rel = hits[0].rel_path.clone();
        let versions = api.file_history(&id, &rel, 1_700_086_501).unwrap();
        assert_eq!(versions.len(), 2);
        assert!(versions[1].present_in_latest);
        assert!(!versions[0].present_in_latest);
        assert!(api.file_history(&id, "", 1_700_086_502).is_err());

        let deleted = api.deleted_files(&id, None, 10, 1_700_086_503).unwrap();
        assert_eq!(deleted.len(), 1);
        assert!(deleted[0].rel_path.ends_with("b.txt"));
        assert_eq!(deleted[0].deletion_observed_unix, Some(1_700_086_400));

        let hot = api.most_changed(&id, 2, 10, 1_700_086_504).unwrap();
        assert_eq!(hot, vec![(rel.clone(), 2)]);

        let storage = api.storage_forecast(&id, 1_000_000, 1_700_086_505).unwrap();
        assert_eq!(storage.snapshots_total, 2);
        assert_eq!(storage.growth.len(), 2);
        assert!(storage.forecast.current_store_bytes > 0);
        assert_eq!(storage.forecast.quota_bytes, 1_000_000);

        // Limit clamps instead of erroring or dumping unbounded.
        assert_eq!(
            api.deleted_files(&id, None, 0, 1_700_086_506)
                .unwrap()
                .len(),
            1
        );
        // Every timeline verb is in actions() and audited.
        for name in [
            "file_history",
            "deleted_files",
            "timeline_search",
            "most_changed",
            "storage_forecast",
        ] {
            assert!(
                api.actions().iter().any(|a| a.name == name && a.allowed),
                "{name}"
            );
            assert!(api.audit().iter().any(|e| e.action == name), "{name}");
        }
        // Read gate applies to the new verbs too.
        let mut blind = AgentApi::new(
            api.jobs.clone(),
            AgentPermissions {
                can_read: false,
                ..AgentPermissions::default()
            },
        );
        assert!(blind.deleted_files(&id, None, 10, 1).is_err());
        assert!(blind.storage_forecast(&id, 1, 2).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}

//! Backup daemon tick: persistent jobs file + run-due-once.
//!
//! This is the runner the scheduling model was missing, kept
//! deliberately small and honest: it is **not** an installed OS
//! service. A host (Crabby Shell service, OS scheduler, or a
//! user running `crabby-backup --daemon-once <jobs-file>`) calls
//! [`run_due_jobs`] periodically; each tick assesses every job
//! against its last successful run (from its history log) and
//! runs the ones that are due under the catch-up policy.
//!
//! Safety rules:
//! - The jobs file is parsed strictly and fails closed: any
//!   malformed line, unknown key, duplicate job id, or invalid
//!   job refuses the whole tick. A backup daemon that guesses
//!   at a corrupt config backs up the wrong thing.
//! - Disabled and Manual jobs never run; Overdue jobs run only
//!   under [`CatchUpPolicy::RunOnceNow`].
//! - Overlapping runs of the same job (two ticks/hosts, or a
//!   tick racing a manual backup/GC/restore/retention) are
//!   prevented by the shared per-job inter-process lock
//!   ([`crate::lock`]) that `run_backup` itself takes; a tick
//!   that finds it held reports `Locked` and deletes nothing.
//!   A crash-leftover lock is never stolen automatically — a
//!   human breaks it via the lock plan/confirm flow.
//! - One job's failure does not stop the others; every outcome
//!   is reported per job.
//! - Retention is never run implicitly, here or anywhere.
//!
//! Leap-18 adds the in-process loop ([`run_daemon_loop`]:
//! reload the jobs file every tick, bounded ticks and/or a
//! stop file, sleep sliced so the stop file is honoured
//! promptly) and persisted per-job failure backoff
//! (`daemon-state.txt` in the job dir): a job that keeps
//! failing is retried after 5 min, 10 min, 20 min, ... capped
//! at 6 h (plus a small deterministic per-job jitter), instead
//! of hammering every tick. Success clears the state; a lock
//! held by another run is not a failure and does not back
//! off; a malformed state file fails that job closed rather
//! than guessing. Manual `--run-job` ignores backoff. The
//! loop is still not an installed OS service: a host starts
//! it, and there is no signal handling beyond the stop file.

use crate::planning::{assess_job, last_success_from_history, CatchUpPolicy, DueState};
use crate::{load_history, run_backup, BackupError, BackupJob, Result, Retention, Schedule};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Grace window separating Due from Overdue for daemon ticks.
pub const DAEMON_GRACE_SECS: u64 = 3600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobOutcome {
    Ran {
        snapshot_id: String,
    },
    Skipped {
        state: DueState,
    },
    /// Due, but inside the persisted failure-backoff window
    /// (Leap-18); `until_unix` is the earliest retry.
    BackedOff {
        until_unix: u64,
        failures: u32,
    },
    Locked,
    Failed {
        error: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobTickReport {
    pub job_id: String,
    pub outcome: JobOutcome,
}

impl JobTickReport {
    pub fn label(&self) -> String {
        match &self.outcome {
            JobOutcome::Ran { snapshot_id } => {
                format!("{}: ran, snapshot {snapshot_id}", self.job_id)
            }
            JobOutcome::Skipped { state } => format!("{}: skipped ({state:?})", self.job_id),
            JobOutcome::BackedOff {
                until_unix,
                failures,
            } => format!(
                "{}: backed off after {failures} failure(s), retry at {}",
                self.job_id,
                crate::format_unix(*until_unix)
            ),
            JobOutcome::Locked => {
                format!(
                    "{}: skipped (lock held; another run in progress?)",
                    self.job_id
                )
            }
            JobOutcome::Failed { error } => format!("{}: FAILED: {error}", self.job_id),
        }
    }
}

// ------------------------------------------------------- failure backoff

/// First retry delay after a failure; doubles per
/// consecutive failure up to [`MAX_BACKOFF_SECS`].
pub const BASE_BACKOFF_SECS: u64 = 300;
pub const MAX_BACKOFF_SECS: u64 = 6 * 3600;
pub const DAEMON_STATE_NAME: &str = "daemon-state.txt";

/// Persisted per-job daemon failure state (Leap-18).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DaemonJobState {
    pub consecutive_failures: u32,
    pub last_failure_unix: Option<u64>,
    pub next_retry_unix: Option<u64>,
    /// Last error, one line, bounded.
    pub last_error: String,
}

/// Retry delay after `failures` consecutive failures of
/// `job_id`: 300s doubling to a 6h cap, plus a deterministic
/// 0..59s jitter from the job id so many jobs failing
/// together do not retry in lockstep.
pub fn backoff_secs(job_id: &str, failures: u32) -> u64 {
    if failures == 0 {
        return 0;
    }
    let shift = (failures - 1).min(20);
    let base = BASE_BACKOFF_SECS
        .saturating_mul(1u64 << shift)
        .min(MAX_BACKOFF_SECS);
    // FNV-1a over the id: stable across runs/processes.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in job_id.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    base + hash % 60
}

pub fn daemon_state_path(job: &BackupJob) -> PathBuf {
    job.job_dir().join(DAEMON_STATE_NAME)
}

/// Load a job's daemon state. Missing file = clean state.
/// A malformed file is an error (fail closed: the daemon
/// must not guess whether a failing job may run).
pub fn load_daemon_state(job: &BackupJob) -> Result<DaemonJobState> {
    let path = daemon_state_path(job);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DaemonJobState::default()),
        Err(e) => return Err(e.into()),
    };
    if text.len() > 64 * 1024 {
        return crate::invalid(format!("{} is implausibly large", path.display()));
    }
    let mut state = DaemonJobState::default();
    let mut seen_header = false;
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if !seen_header {
            if line != "crabby-backup-daemon-state v1" {
                return crate::invalid(format!("{}: bad header {line:?}", path.display()));
            }
            seen_header = true;
            continue;
        }
        let Some((key, value)) = line.split_once(' ') else {
            return crate::invalid(format!("{}: bad line {line:?}", path.display()));
        };
        match key {
            "failures" => {
                state.consecutive_failures = value.parse().map_err(|_| {
                    BackupError::Invalid(format!("{}: bad failures", path.display()))
                })?
            }
            "last-failure" => {
                state.last_failure_unix = Some(value.parse().map_err(|_| {
                    BackupError::Invalid(format!("{}: bad last-failure", path.display()))
                })?)
            }
            "next-retry" => {
                state.next_retry_unix = Some(value.parse().map_err(|_| {
                    BackupError::Invalid(format!("{}: bad next-retry", path.display()))
                })?)
            }
            "error" => state.last_error = value.chars().take(512).collect(),
            other => return crate::invalid(format!("{}: unknown key {other:?}", path.display())),
        }
    }
    if !seen_header {
        return crate::invalid(format!("{}: empty state file", path.display()));
    }
    Ok(state)
}

fn save_daemon_state(job: &BackupJob, state: &DaemonJobState) -> Result<()> {
    let path = daemon_state_path(job);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let error: String = state
        .last_error
        .chars()
        .filter(|c| !c.is_control())
        .take(512)
        .collect();
    let mut text = format!(
        "crabby-backup-daemon-state v1\nfailures {}\n",
        state.consecutive_failures
    );
    if let Some(t) = state.last_failure_unix {
        text.push_str(&format!("last-failure {t}\n"));
    }
    if let Some(t) = state.next_retry_unix {
        text.push_str(&format!("next-retry {t}\n"));
    }
    if !error.is_empty() {
        text.push_str(&format!("error {error}\n"));
    }
    // Atomic replace via a unique sibling temp (same shape
    // as save_jobs_file: create_new, never follow a planted
    // symlink at a predictable path).
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    for _ in 0..16 {
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(mut f) => {
                let written = f.write_all(text.as_bytes()).and_then(|()| f.sync_all());
                drop(f);
                if let Err(e) = written {
                    let _ = fs::remove_file(&tmp);
                    return Err(e.into());
                }
                match fs::rename(&tmp, &path) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        if path.is_file() {
                            let _ = fs::remove_file(&path);
                            if fs::rename(&tmp, &path).is_ok() {
                                return Ok(());
                            }
                        }
                        let _ = fs::remove_file(&tmp);
                        return Err(e.into());
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    crate::invalid(format!(
        "could not create a temp file next to {}",
        path.display()
    ))
}

fn clear_daemon_state(job: &BackupJob) {
    let _ = fs::remove_file(daemon_state_path(job));
}

/// One daemon tick over `jobs`. Pure decision + `run_backup`;
/// no sleeping, no service installation, no network.
pub fn run_due_jobs(
    jobs: &[BackupJob],
    now_unix: u64,
    policy: CatchUpPolicy,
) -> Vec<JobTickReport> {
    jobs.iter()
        .map(|job| {
            let history = load_history(&job.job_dir());
            let last = last_success_from_history(&history, &job.id);
            let assessment = assess_job(job, last, now_unix, DAEMON_GRACE_SECS);
            if !assessment.should_run_now(policy) {
                return JobTickReport {
                    job_id: job.id.clone(),
                    outcome: JobOutcome::Skipped {
                        state: assessment.state,
                    },
                };
            }
            // Failure backoff (Leap-18): a due job inside its
            // retry window waits, however overdue it is. A
            // malformed state file fails closed.
            let state = match load_daemon_state(job) {
                Ok(state) => state,
                Err(e) => {
                    return JobTickReport {
                        job_id: job.id.clone(),
                        outcome: JobOutcome::Failed {
                            error: format!("daemon state: {e}"),
                        },
                    }
                }
            };
            if let Some(until) = state.next_retry_unix {
                if now_unix < until && state.consecutive_failures > 0 {
                    return JobTickReport {
                        job_id: job.id.clone(),
                        outcome: JobOutcome::BackedOff {
                            until_unix: until,
                            failures: state.consecutive_failures,
                        },
                    };
                }
            }
            // run_backup takes the shared per-job lock itself;
            // contention (another tick/host, or GC/restore/
            // retention of this job) is reported, not queued.
            let outcome = match run_backup(job, now_unix) {
                Ok(report) => {
                    clear_daemon_state(job);
                    JobOutcome::Ran {
                        snapshot_id: report.snapshot_id,
                    }
                }
                // Another run in progress is not a failure:
                // no backoff is recorded.
                Err(BackupError::Locked(_)) => JobOutcome::Locked,
                Err(e) => {
                    let failures = state.consecutive_failures.saturating_add(1);
                    let next = DaemonJobState {
                        consecutive_failures: failures,
                        last_failure_unix: Some(now_unix),
                        next_retry_unix: Some(
                            now_unix.saturating_add(backoff_secs(&job.id, failures)),
                        ),
                        last_error: e.to_string(),
                    };
                    // Persisting backoff must not mask the
                    // original failure; note it in the error.
                    let error = match save_daemon_state(job, &next) {
                        Ok(()) => e.to_string(),
                        Err(save_err) => {
                            format!("{e} (also could not save daemon backoff state: {save_err})")
                        }
                    };
                    JobOutcome::Failed { error }
                }
            };
            JobTickReport {
                job_id: job.id.clone(),
                outcome,
            }
        })
        .collect()
}

// ------------------------------------------------------------ daemon loop

#[derive(Clone, Debug)]
pub struct DaemonLoopConfig {
    pub interval_secs: u64,
    /// Graceful stop flag (Leap-19): set by the Unix signal
    /// handler (`service::install_stop_signals`) or any host.
    /// Checked exactly like the stop file.
    pub stop_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// `None` = until the stop file appears (the CLI
    /// requires one bound or the other).
    pub max_ticks: Option<u64>,
    pub stop_file: Option<PathBuf>,
}

impl Default for DaemonLoopConfig {
    fn default() -> Self {
        Self {
            interval_secs: 60,
            stop_flag: None,
            max_ticks: None,
            stop_file: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DaemonLoopReport {
    pub ticks: u64,
    /// Ticks whose jobs file failed to load (the loop keeps
    /// going: the operator may fix the file; no job ran on
    /// those ticks, fail-closed per tick).
    pub load_errors: u64,
    pub jobs_ran: u64,
    pub jobs_failed: u64,
    pub jobs_backed_off: u64,
    pub stopped_by_file: bool,
    /// Stopped via the shared stop flag / signal (Leap-19).
    pub stopped_by_signal: bool,
}

impl DaemonLoopReport {
    pub fn label(&self) -> String {
        format!(
            "daemon loop: {} tick(s), {} ran, {} failed, {} backed off, {} load error(s){}",
            self.ticks,
            self.jobs_ran,
            self.jobs_failed,
            self.jobs_backed_off,
            self.load_errors,
            if self.stopped_by_signal {
                ", stopped by signal"
            } else if self.stopped_by_file {
                ", stopped by stop file"
            } else {
                ""
            }
        )
    }
}

/// In-process daemon loop (Leap-18). Each tick reloads the
/// jobs file (edits take effect without a restart; a
/// malformed file runs nothing that tick), runs due jobs
/// under the catch-up + backoff rules, then sleeps in
/// 1-second slices so a stop file is honoured promptly.
/// Clock and sleep are injected so tests run instantly with
/// a fake clock; the CLI passes the real ones. This is
/// still not an installed OS service and installs no signal
/// handlers: a host starts it and stops it via the stop
/// file (or by killing the process, which the per-job lock
/// + backoff state already tolerate).
pub fn run_daemon_loop(
    jobs_path: &Path,
    policy: CatchUpPolicy,
    config: &DaemonLoopConfig,
    clock: &mut dyn FnMut() -> u64,
    sleep: &mut dyn FnMut(std::time::Duration),
    on_tick: &mut dyn FnMut(u64, &std::result::Result<Vec<JobTickReport>, String>),
) -> DaemonLoopReport {
    let mut report = DaemonLoopReport::default();
    let stop_present =
        |config: &DaemonLoopConfig| config.stop_file.as_ref().is_some_and(|p| p.exists());
    let signal_present = |config: &DaemonLoopConfig| {
        config
            .stop_flag
            .as_ref()
            .is_some_and(|f| f.load(std::sync::atomic::Ordering::SeqCst))
    };
    loop {
        if signal_present(config) {
            report.stopped_by_signal = true;
            break;
        }
        if stop_present(config) {
            report.stopped_by_file = true;
            break;
        }
        if config.max_ticks.is_some_and(|max| report.ticks >= max) {
            break;
        }
        let now = clock();
        let tick_result = match load_jobs_file(jobs_path) {
            Ok(jobs) => Ok(run_due_jobs(&jobs, now, policy)),
            Err(e) => Err(e.to_string()),
        };
        report.ticks += 1;
        match &tick_result {
            Ok(reports) => {
                for r in reports {
                    match r.outcome {
                        JobOutcome::Ran { .. } => report.jobs_ran += 1,
                        JobOutcome::Failed { .. } => report.jobs_failed += 1,
                        JobOutcome::BackedOff { .. } => report.jobs_backed_off += 1,
                        _ => {}
                    }
                }
            }
            Err(_) => report.load_errors += 1,
        }
        on_tick(report.ticks, &tick_result);
        if config.max_ticks.is_some_and(|max| report.ticks >= max) {
            break;
        }
        // Sleep until the next tick, sliced for the stop file.
        let mut remaining = config.interval_secs.max(1);
        while remaining > 0 {
            if signal_present(config) {
                report.stopped_by_signal = true;
                return report;
            }
            if stop_present(config) {
                report.stopped_by_file = true;
                return report;
            }
            sleep(std::time::Duration::from_secs(1));
            remaining -= 1;
        }
    }
    report
}

// ------------------------------------------------------------ jobs file
//
// Format (one job per block, `#` comments, blank lines ignored):
//
//   job <id>
//   name <free text>
//   source <path>          (repeatable, at least one)
//   destination <path>
//   schedule manual|hourly|daily HH:MM|weekly <0-6> HH:MM|
//            monthly <1-31> HH:MM (clamped to month end)
//   enabled true|false
//   retention <keep_last> [keep_days]
//   exclude <pattern>      (repeatable; path-aware glob, see
//                           crate::excludes — bare name prunes at
//                           any depth, / anchors, trailing / is
//                           directories-only, ! re-includes)
//
// Paths are taken verbatim to end of line (spaces allowed).
// Unknown keys, missing required fields, duplicate ids and
// invalid jobs are hard errors.

pub fn parse_jobs_file(text: &str) -> Result<Vec<BackupJob>> {
    let mut jobs: Vec<BackupJob> = Vec::new();
    let mut current: Option<BackupJob> = None;
    let mut seen_destination = false;
    let finish = |jobs: &mut Vec<BackupJob>,
                  current: &mut Option<BackupJob>,
                  seen_destination: bool|
     -> Result<()> {
        if let Some(job) = current.take() {
            if !seen_destination {
                return crate::invalid(format!("job {:?} has no destination", job.id));
            }
            job.validate()?;
            if jobs.iter().any(|j: &BackupJob| j.id == job.id) {
                return crate::invalid(format!("duplicate job id {:?}", job.id));
            }
            jobs.push(job);
        }
        Ok(())
    };
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once(char::is_whitespace)
            .map(|(k, v)| (k, v.trim()))
            .unwrap_or((line, ""));
        let err = |msg: &str| -> crate::BackupError {
            crate::BackupError::Invalid(format!("jobs file line {}: {msg}", lineno + 1))
        };
        if key == "job" {
            finish(&mut jobs, &mut current, seen_destination)?;
            seen_destination = false;
            if value.is_empty() || value.contains(char::is_whitespace) {
                return Err(err("job id must be one slug"));
            }
            current = Some(BackupJob {
                id: value.to_string(),
                name: value.to_string(),
                sources: Vec::new(),
                destination: PathBuf::new(),
                schedule: Schedule::Manual,
                retention: Retention::default(),
                enabled: true,
                excludes: Vec::new(),
            });
            continue;
        }
        let Some(job) = current.as_mut() else {
            return Err(err("entry before first `job` line"));
        };
        match key {
            "name" => job.name = value.to_string(),
            "source" => {
                if value.is_empty() {
                    return Err(err("source needs a path"));
                }
                job.sources.push(PathBuf::from(value));
            }
            "destination" => {
                if value.is_empty() || seen_destination {
                    return Err(err("destination needs exactly one path"));
                }
                seen_destination = true;
                job.destination = PathBuf::from(value);
            }
            "schedule" => job.schedule = parse_schedule(value).map_err(|_| err("bad schedule"))?,
            "enabled" => {
                job.enabled = match value {
                    "true" => true,
                    "false" => false,
                    _ => return Err(err("enabled must be true|false")),
                }
            }
            "retention" => {
                let mut parts = value.split_whitespace();
                let keep_last: usize = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| err("retention needs keep_last"))?;
                let keep_days = match parts.next() {
                    Some(s) => Some(s.parse().map_err(|_| err("bad keep_days"))?),
                    None => None,
                };
                if parts.next().is_some() {
                    return Err(err("retention takes keep_last [keep_days]"));
                }
                job.retention = Retention {
                    keep_last,
                    keep_days,
                };
            }
            "exclude" => {
                if value.is_empty() {
                    return Err(err("exclude needs a pattern"));
                }
                job.excludes.push(value.to_string());
            }
            other => return Err(err(&format!("unknown key {other:?}"))),
        }
    }
    finish(&mut jobs, &mut current, seen_destination)?;
    Ok(jobs)
}

fn parse_schedule(value: &str) -> std::result::Result<Schedule, ()> {
    let hm = |s: &str| -> std::result::Result<(u8, u8), ()> {
        let (h, m) = s.split_once(':').ok_or(())?;
        Ok((h.parse().map_err(|_| ())?, m.parse().map_err(|_| ())?))
    };
    let parts: Vec<&str> = value.split_whitespace().collect();
    let schedule = match parts.as_slice() {
        ["manual"] => Schedule::Manual,
        ["hourly"] => Schedule::Hourly,
        ["daily", t] => {
            let (hour, minute) = hm(t)?;
            Schedule::Daily { hour, minute }
        }
        ["weekly", d, t] => {
            let (hour, minute) = hm(t)?;
            Schedule::Weekly {
                weekday: d.parse().map_err(|_| ())?,
                hour,
                minute,
            }
        }
        ["monthly", d, t] => {
            let (hour, minute) = hm(t)?;
            Schedule::Monthly {
                day: d.parse().map_err(|_| ())?,
                hour,
                minute,
            }
        }
        _ => return Err(()),
    };
    schedule.validate().map_err(|_| ())?;
    Ok(schedule)
}

/// Largest jobs file [`load_jobs_file`] will read. The editor,
/// CLI and agent surfaces all load through here, so a hostile
/// or runaway file is refused by size instead of being read
/// into memory whole.
pub const MAX_JOBS_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Load + parse a jobs file. A missing file is an error here
/// (callers that treat it as optional check existence first);
/// a malformed file never yields a partial job list.
pub fn load_jobs_file(path: &Path) -> Result<Vec<BackupJob>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_JOBS_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_JOBS_FILE_BYTES {
        return crate::invalid(format!(
            "jobs file {} is larger than {MAX_JOBS_FILE_BYTES} bytes; refusing to load it",
            path.display()
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        BackupError::Invalid(format!("jobs file {} is not valid UTF-8", path.display()))
    })?;
    parse_jobs_file(&text)
}

/// Serialize jobs back to the jobs-file format. Strict inverse of
/// [`parse_jobs_file`]: every job is validated, duplicate ids are
/// refused, and any field containing a newline/control character
/// (which the line format cannot represent) is an error rather
/// than a silently corrupted config.
pub fn serialize_jobs_file(jobs: &[BackupJob]) -> Result<String> {
    fn clean(what: &str, value: &str) -> Result<()> {
        if value.chars().any(|c| c.is_control()) {
            return crate::invalid(format!("{what} contains a control character"));
        }
        Ok(())
    }
    let mut out = String::from("# Crabby Backup jobs (see crates/crabby-backup/README.md)\n");
    for (i, job) in jobs.iter().enumerate() {
        job.validate()?;
        if jobs[..i].iter().any(|j| j.id == job.id) {
            return crate::invalid(format!("duplicate job id {:?}", job.id));
        }
        clean("job name", &job.name)?;
        out.push_str(&format!("\njob {}\nname {}\n", job.id, job.name));
        for src in &job.sources {
            let src = src.display().to_string();
            clean("source path", &src)?;
            out.push_str(&format!("source {src}\n"));
        }
        let dest = job.destination.display().to_string();
        clean("destination path", &dest)?;
        out.push_str(&format!("destination {dest}\n"));
        let schedule = match job.schedule {
            Schedule::Manual => "manual".to_string(),
            Schedule::Hourly => "hourly".to_string(),
            Schedule::Daily { hour, minute } => format!("daily {hour:02}:{minute:02}"),
            Schedule::Weekly {
                weekday,
                hour,
                minute,
            } => {
                format!("weekly {weekday} {hour:02}:{minute:02}")
            }
            Schedule::Monthly { day, hour, minute } => {
                format!("monthly {day} {hour:02}:{minute:02}")
            }
        };
        out.push_str(&format!("schedule {schedule}\n"));
        out.push_str(&format!("enabled {}\n", job.enabled));
        match job.retention.keep_days {
            Some(days) => out.push_str(&format!("retention {} {days}\n", job.retention.keep_last)),
            None => out.push_str(&format!("retention {}\n", job.retention.keep_last)),
        }
        for pat in &job.excludes {
            clean("exclude pattern", pat)?;
            out.push_str(&format!("exclude {pat}\n"));
        }
    }
    Ok(out)
}

/// Atomically replace the jobs file (write a sibling temp file,
/// fsync, rename). A crash mid-save leaves either the old or the
/// new complete file, never a truncated one the daemon would
/// refuse (or worse, half-read).
pub fn save_jobs_file(path: &Path, jobs: &[BackupJob]) -> Result<()> {
    let text = serialize_jobs_file(jobs)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    // create_new with a unique suffix: never follow a planted
    // symlink at a predictable temp path, and never collide
    // with a concurrent save from another thread/process.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut tmp = PathBuf::new();
    let mut file = None;
    for _ in 0..16 {
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            // Jobs file names the user's source/destination
            // paths: owner-only from creation, not umask-default.
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(f) => {
                file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    let Some(mut f) = file else {
        return crate::invalid(format!(
            "could not create a temp file next to {}",
            path.display()
        ));
    };
    if let Err(e) = f.write_all(text.as_bytes()).and_then(|()| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    drop(f);
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Windows rename does not replace an existing file.
            if path.is_file() {
                let _ = fs::remove_file(path);
                match fs::rename(&tmp, path) {
                    Ok(()) => Ok(()),
                    Err(_) => {
                        let _ = fs::remove_file(&tmp);
                        Err(e.into())
                    }
                }
            } else {
                let _ = fs::remove_file(&tmp);
                Err(e.into())
            }
        }
    }
}

/// Where the GUI/daemon look for the persisted job list:
/// `$CRABBY_BACKUP_JOBS`, else `$XDG_CONFIG_HOME/crabby/backup-jobs.txt`,
/// else `%APPDATA%\\Crabby\\backup-jobs.txt`, else
/// `~/.config/crabby/backup-jobs.txt`. `None` when no home/config
/// location is known (the GUI then stays in labeled demo mode).
pub fn default_jobs_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CRABBY_BACKUP_JOBS") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("crabby").join("backup-jobs.txt"));
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        if !appdata.is_empty() {
            return Some(
                PathBuf::from(appdata)
                    .join("Crabby")
                    .join("backup-jobs.txt"),
            );
        }
    }
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| {
        PathBuf::from(h)
            .join(".config")
            .join("crabby")
            .join("backup-jobs.txt")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-backup-daemon-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn jobs_file_round_trip_and_strictness() {
        let text = "\
# comment
job docs
name My Documents
source /home/user/Documents
source /home/user/notes.txt
destination /mnt/backup
schedule daily 02:30
enabled true
retention 7 30
exclude *.tmp

job photos
source /home/user/Pictures
destination /mnt/backup2
schedule weekly 0 03:00
enabled false
";
        let jobs = parse_jobs_file(text).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].name, "My Documents");
        assert_eq!(jobs[0].sources.len(), 2);
        assert_eq!(
            jobs[0].schedule,
            Schedule::Daily {
                hour: 2,
                minute: 30
            }
        );
        assert!(!jobs[1].enabled);
        // Strict: unknown key, duplicate id, missing destination,
        // dest-inside-source all refuse the whole file.
        assert!(parse_jobs_file("job a\nsource /x\ndestination /y\nbogus 1\n").is_err());
        assert!(parse_jobs_file(
            "job a\nsource /x\ndestination /y\njob a\nsource /x\ndestination /z\n"
        )
        .is_err());
        assert!(parse_jobs_file("job a\nsource /x\n").is_err());
        assert!(parse_jobs_file("job a\nsource /data\ndestination /data/backup\n").is_err());
        assert!(parse_jobs_file("source /x\n").is_err());
        assert!(
            parse_jobs_file("job a\nsource /x\ndestination /y\nschedule daily 25:00\n").is_err()
        );
        // Path-aware exclude patterns ride the same lines and
        // round-trip; a malformed pattern refuses the whole file
        // (validation), it does not silently match nothing.
        let jobs = parse_jobs_file(
            "job a\nsource /x\ndestination /y\nexclude target\nexclude /build/**\nexclude !/build/keep.txt\n",
        )
        .unwrap();
        assert_eq!(
            jobs[0].excludes,
            vec!["target", "/build/**", "!/build/keep.txt"]
        );
        assert_eq!(
            parse_jobs_file(&serialize_jobs_file(&jobs).unwrap()).unwrap(),
            jobs
        );
        assert!(parse_jobs_file("job a\nsource /x\ndestination /y\nexclude a**\n").is_err());
    }

    #[test]
    fn daemon_tick_runs_due_skips_rest_and_respects_lock() {
        let dir = temp_dir("tick");
        let src = dir.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"hello").unwrap();
        let dest = dir.join("dest");
        let now = 1_797_379_200u64; // 2026-12-16T00:00Z
        let mk = |id: &str, schedule: Schedule, enabled: bool| BackupJob {
            id: id.into(),
            name: id.into(),
            sources: vec![src.clone()],
            destination: dest.clone(),
            schedule,
            retention: Retention::default(),
            enabled,
            excludes: Vec::new(),
        };
        let jobs = vec![
            mk("due", Schedule::Hourly, true),
            mk("manual", Schedule::Manual, true),
            mk("off", Schedule::Hourly, false),
        ];
        let reports = run_due_jobs(&jobs, now, CatchUpPolicy::RunOnceNow);
        assert!(
            matches!(reports[0].outcome, JobOutcome::Ran { .. }),
            "{reports:?}"
        );
        assert!(matches!(
            reports[1].outcome,
            JobOutcome::Skipped {
                state: DueState::Manual
            }
        ));
        assert!(matches!(
            reports[2].outcome,
            JobOutcome::Skipped {
                state: DueState::Disabled
            }
        ));
        // Immediate second tick: not due (history recorded).
        let reports = run_due_jobs(&jobs, now + 60, CatchUpPolicy::RunOnceNow);
        assert!(matches!(
            reports[0].outcome,
            JobOutcome::Skipped {
                state: DueState::NotDue
            }
        ));
        // Lock held: reported, not deleted, no run.
        let lock = jobs[0].job_dir().join(".daemon.lock");
        fs::write(&lock, "held").unwrap();
        let reports = run_due_jobs(&jobs, now + 7200, CatchUpPolicy::RunOnceNow);
        assert_eq!(reports[0].outcome, JobOutcome::Locked);
        assert!(lock.exists());
        fs::remove_file(&lock).unwrap();
        // SkipMissed: an overdue daily job waits; RunOnceNow
        // catches up exactly once.
        let daily = vec![mk("daily", Schedule::Daily { hour: 0, minute: 0 }, true)];
        let reports = run_due_jobs(&daily, now, CatchUpPolicy::RunOnceNow);
        assert!(matches!(reports[0].outcome, JobOutcome::Ran { .. }));
        let reports = run_due_jobs(&daily, now + 50 * 3600, CatchUpPolicy::SkipMissed);
        assert!(matches!(
            reports[0].outcome,
            JobOutcome::Skipped {
                state: DueState::Overdue
            }
        ));
        let reports = run_due_jobs(&daily, now + 50 * 3600, CatchUpPolicy::RunOnceNow);
        assert!(matches!(reports[0].outcome, JobOutcome::Ran { .. }));
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn serialize_save_load_round_trip_and_refusals() {
        let dir = temp_dir("save");
        let jobs = parse_jobs_file(
            "job docs\nname My Documents\nsource /home/user/My Documents\ndestination /mnt/backup drive\nschedule weekly 0 03:00\nenabled false\nretention 12\nexclude *.tmp\n",
        )
        .unwrap();
        let text = serialize_jobs_file(&jobs).unwrap();
        assert_eq!(parse_jobs_file(&text).unwrap(), jobs);
        let path = dir.join("nested/jobs.txt");
        save_jobs_file(&path, &jobs).unwrap();
        assert_eq!(load_jobs_file(&path).unwrap(), jobs);
        // Overwrite in place (atomic replace) with a changed job.
        let mut changed = jobs.clone();
        changed[0].enabled = true;
        save_jobs_file(&path, &changed).unwrap();
        assert!(load_jobs_file(&path).unwrap()[0].enabled);
        // Newlines cannot be represented: refuse, never corrupt.
        let mut bad = jobs.clone();
        bad[0].name = "evil\njob injected".into();
        assert!(serialize_jobs_file(&bad).is_err());
        let mut dup = jobs.clone();
        dup.push(jobs[0].clone());
        assert!(serialize_jobs_file(&dup).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_refuses_oversized_and_non_utf8_jobs_files() {
        let dir = temp_dir("loadcaps");
        let path = dir.join("jobs.txt");
        fs::write(&path, vec![b'#'; (MAX_JOBS_FILE_BYTES + 1) as usize]).unwrap();
        let err = load_jobs_file(&path).unwrap_err();
        assert!(err.to_string().contains("larger than"), "{err}");
        fs::write(&path, [0xff, 0xfe, b'\n']).unwrap();
        assert!(load_jobs_file(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn save_does_not_follow_planted_temp_symlink() {
        let dir = temp_dir("tmplink");
        let victim = dir.join("victim.txt");
        fs::write(&victim, "keep me").unwrap();
        let path = dir.join("jobs.txt");
        // The old predictable temp name, planted as a symlink.
        let planted = path.with_extension(format!("tmp-{}", std::process::id()));
        std::os::unix::fs::symlink(&victim, &planted).unwrap();
        let jobs = parse_jobs_file(
            "job docs\nname Docs\nsource /home/user/Documents\ndestination /mnt/backup\n",
        )
        .unwrap();
        save_jobs_file(&path, &jobs).unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep me");
        assert_eq!(load_jobs_file(&path).unwrap(), jobs);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn monthly_schedule_jobs_file_round_trip() {
        let jobs = parse_jobs_file("job m\nsource /x\ndestination /y\nschedule monthly 31 02:30\n")
            .unwrap();
        assert_eq!(
            jobs[0].schedule,
            Schedule::Monthly {
                day: 31,
                hour: 2,
                minute: 30
            }
        );
        assert_eq!(
            parse_jobs_file(&serialize_jobs_file(&jobs).unwrap()).unwrap(),
            jobs
        );
        assert!(
            parse_jobs_file("job m\nsource /x\ndestination /y\nschedule monthly 32 02:30\n")
                .is_err()
        );
    }

    #[test]
    fn failure_backoff_persists_and_clears_on_success() {
        let dir = temp_dir("backoff");
        let missing = dir.join("no-such-source");
        let dest = dir.join("dest");
        let now = 1_797_379_200u64;
        let job = BackupJob {
            id: "flaky".into(),
            name: "flaky".into(),
            sources: vec![missing.clone()],
            destination: dest.clone(),
            schedule: Schedule::Hourly,
            retention: Retention::default(),
            enabled: true,
            excludes: Vec::new(),
        };
        // Backoff shape: 5m doubling, capped, jitter < 60s.
        assert_eq!(backoff_secs("flaky", 0), 0);
        let b1 = backoff_secs("flaky", 1);
        assert!((300..360).contains(&b1), "{b1}");
        assert!(backoff_secs("flaky", 2) >= 600);
        assert!(backoff_secs("flaky", 30) <= MAX_BACKOFF_SECS + 59);
        assert_eq!(b1, backoff_secs("flaky", 1), "deterministic");
        // First tick fails and persists state.
        let reports = run_due_jobs(std::slice::from_ref(&job), now, CatchUpPolicy::RunOnceNow);
        assert!(
            matches!(reports[0].outcome, JobOutcome::Failed { .. }),
            "{reports:?}"
        );
        let state = load_daemon_state(&job).unwrap();
        assert_eq!(state.consecutive_failures, 1);
        assert_eq!(state.next_retry_unix, Some(now + b1));
        assert!(!state.last_error.is_empty());
        // Inside the window: backed off, no run attempted
        // even though the source now exists.
        fs::create_dir_all(&missing).unwrap();
        fs::write(missing.join("a.txt"), b"hello").unwrap();
        let reports = run_due_jobs(
            std::slice::from_ref(&job),
            now + 60,
            CatchUpPolicy::RunOnceNow,
        );
        assert_eq!(
            reports[0].outcome,
            JobOutcome::BackedOff {
                until_unix: now + b1,
                failures: 1
            }
        );
        // After the window the job runs and state clears.
        let reports = run_due_jobs(
            std::slice::from_ref(&job),
            now + b1 + 1,
            CatchUpPolicy::RunOnceNow,
        );
        assert!(
            matches!(reports[0].outcome, JobOutcome::Ran { .. }),
            "{reports:?}"
        );
        assert_eq!(load_daemon_state(&job).unwrap(), DaemonJobState::default());
        assert!(!daemon_state_path(&job).exists());
        // Malformed state fails closed when due.
        let job2 = BackupJob {
            id: "other".into(),
            schedule: Schedule::Hourly,
            ..job.clone()
        };
        fs::create_dir_all(job2.job_dir()).unwrap();
        fs::write(daemon_state_path(&job2), "garbage\n").unwrap();
        let reports = run_due_jobs(
            std::slice::from_ref(&job2),
            now + 7200,
            CatchUpPolicy::RunOnceNow,
        );
        assert!(
            matches!(reports[0].outcome, JobOutcome::Failed { .. }),
            "{reports:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn daemon_loop_reloads_bounds_and_stop_file() {
        let dir = temp_dir("loop");
        let src = dir.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"hello").unwrap();
        let jobs_path = dir.join("jobs.txt");
        let write_jobs = |enabled: bool| {
            fs::write(
                &jobs_path,
                format!(
                    "job docs\nsource {}\ndestination {}\nschedule hourly\nenabled {enabled}\n",
                    src.display(),
                    dir.join("dest").display()
                ),
            )
            .unwrap();
        };
        write_jobs(true);
        // Fake clock: sleep advances it.
        let start = 1_797_379_200u64;
        let now = std::cell::Cell::new(start);
        let mut clock = || now.get();
        let slept = std::cell::Cell::new(0u64);
        let mut sleep = |d: std::time::Duration| {
            now.set(now.get() + d.as_secs());
            slept.set(slept.get() + d.as_secs());
        };
        let mut ticks_seen = Vec::new();
        let mut on_tick = |tick: u64, result: &std::result::Result<Vec<JobTickReport>, String>| {
            ticks_seen.push((tick, result.as_ref().ok().map(|r| r.len())));
            if tick == 1 {
                // Operator edits the jobs file mid-loop:
                // disabling takes effect next tick.
                write_jobs(false);
            }
        };
        let config = DaemonLoopConfig {
            interval_secs: 3600,
            stop_flag: None,
            max_ticks: Some(3),
            stop_file: None,
        };
        let report = run_daemon_loop(
            &jobs_path,
            CatchUpPolicy::RunOnceNow,
            &config,
            &mut clock,
            &mut sleep,
            &mut on_tick,
        );
        assert_eq!(report.ticks, 3);
        assert_eq!(report.jobs_ran, 1, "ran once, then disabled by reload");
        assert_eq!(report.load_errors, 0);
        assert_eq!(slept.get(), 7200, "slept between ticks, not after last");
        assert_eq!(ticks_seen.len(), 3);
        // Malformed jobs file: tick runs nothing, loop goes on.
        fs::write(&jobs_path, "job docs\nbogus 1\n").unwrap();
        let mut clock2 = || start;
        let mut sleep2 = |_: std::time::Duration| {};
        let mut on_tick2 = |_: u64, _: &std::result::Result<Vec<JobTickReport>, String>| {};
        let report = run_daemon_loop(
            &jobs_path,
            CatchUpPolicy::RunOnceNow,
            &DaemonLoopConfig {
                interval_secs: 1,
                stop_flag: None,
                max_ticks: Some(2),
                stop_file: None,
            },
            &mut clock2,
            &mut sleep2,
            &mut on_tick2,
        );
        assert_eq!(
            (report.ticks, report.load_errors, report.jobs_ran),
            (2, 2, 0)
        );
        // Stop file present from the start: zero ticks.
        let stop = dir.join("stop");
        fs::write(&stop, "").unwrap();
        let report = run_daemon_loop(
            &jobs_path,
            CatchUpPolicy::RunOnceNow,
            &DaemonLoopConfig {
                interval_secs: 1,
                stop_flag: None,
                max_ticks: None,
                stop_file: Some(stop.clone()),
            },
            &mut clock2,
            &mut sleep2,
            &mut on_tick2,
        );
        assert_eq!(report.ticks, 0);
        assert!(report.stopped_by_file);
        // Stop file appearing during sleep ends the loop
        // before the next tick.
        fs::remove_file(&stop).unwrap();
        write_jobs(false);
        let stop2 = stop.clone();
        let mut sleep3 = move |_: std::time::Duration| {
            let _ = fs::write(&stop2, "");
        };
        let report = run_daemon_loop(
            &jobs_path,
            CatchUpPolicy::RunOnceNow,
            &DaemonLoopConfig {
                interval_secs: 3600,
                stop_flag: None,
                max_ticks: None,
                stop_file: Some(stop),
            },
            &mut clock2,
            &mut sleep3,
            &mut on_tick2,
        );
        assert_eq!(report.ticks, 1);
        assert!(report.stopped_by_file);
        // Stop flag (Leap-19 signal path) set during sleep.
        let flag = crate::service::new_stop_flag();
        let flag2 = std::sync::Arc::clone(&flag);
        let mut sleep4 = move |_: std::time::Duration| {
            flag2.store(true, std::sync::atomic::Ordering::SeqCst);
        };
        let report = run_daemon_loop(
            &jobs_path,
            CatchUpPolicy::RunOnceNow,
            &DaemonLoopConfig {
                interval_secs: 3600,
                stop_flag: Some(flag),
                max_ticks: None,
                stop_file: None,
            },
            &mut clock2,
            &mut sleep4,
            &mut on_tick2,
        );
        assert_eq!(report.ticks, 1);
        assert!(report.stopped_by_signal);
        assert!(report.label().contains("stopped by signal"));
        let _ = fs::remove_dir_all(&dir);
    }
}

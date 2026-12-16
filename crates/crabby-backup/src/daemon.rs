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
//! - A per-job lock file (`<job-dir>/.daemon.lock`, created with
//!   `create_new`) prevents overlapping runs of the same job
//!   from two ticks/hosts. A lock that already exists is
//!   reported, never blindly deleted: it may be a live run, and
//!   only a human (or a host that knows the owner died) removes
//!   a stale one.
//! - One job's failure does not stop the others; every outcome
//!   is reported per job.
//! - Retention is never run implicitly, here or anywhere.

use crate::planning::{assess_job, last_success_from_history, CatchUpPolicy, DueState};
use crate::{load_history, run_backup, BackupJob, Result, Retention, Schedule};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Grace window separating Due from Overdue for daemon ticks.
pub const DAEMON_GRACE_SECS: u64 = 3600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobOutcome {
    Ran { snapshot_id: String },
    Skipped { state: DueState },
    Locked,
    Failed { error: String },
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
            // Per-job lock: create_new or report Locked. The
            // job dir may not exist yet (first run).
            if let Err(e) = fs::create_dir_all(job.job_dir()) {
                return JobTickReport {
                    job_id: job.id.clone(),
                    outcome: JobOutcome::Failed {
                        error: e.to_string(),
                    },
                };
            }
            let lock_path = job.job_dir().join(".daemon.lock");
            let mut lock = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    return JobTickReport {
                        job_id: job.id.clone(),
                        outcome: JobOutcome::Locked,
                    };
                }
                Err(e) => {
                    return JobTickReport {
                        job_id: job.id.clone(),
                        outcome: JobOutcome::Failed {
                            error: e.to_string(),
                        },
                    };
                }
            };
            let _ = writeln!(lock, "pid {} started {now_unix}", std::process::id());
            let outcome = match run_backup(job, now_unix) {
                Ok(report) => JobOutcome::Ran {
                    snapshot_id: report.snapshot_id,
                },
                Err(e) => JobOutcome::Failed {
                    error: e.to_string(),
                },
            };
            drop(lock);
            let _ = fs::remove_file(&lock_path);
            JobTickReport {
                job_id: job.id.clone(),
                outcome,
            }
        })
        .collect()
}

// ------------------------------------------------------------ jobs file
//
// Format (one job per block, `#` comments, blank lines ignored):
//
//   job <id>
//   name <free text>
//   source <path>          (repeatable, at least one)
//   destination <path>
//   schedule manual|hourly|daily HH:MM|weekly <0-6> HH:MM
//   enabled true|false
//   retention <keep_last> [keep_days]
//   exclude <pattern>      (repeatable)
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
        _ => return Err(()),
    };
    schedule.validate().map_err(|_| ())?;
    Ok(schedule)
}

/// Load + parse a jobs file. A missing file is an error here
/// (callers that treat it as optional check existence first);
/// a malformed file never yields a partial job list.
pub fn load_jobs_file(path: &Path) -> Result<Vec<BackupJob>> {
    let text = fs::read_to_string(path)?;
    parse_jobs_file(&text)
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
}

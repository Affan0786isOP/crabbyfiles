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

use crate::planning::{assess_job, last_success_from_history, CatchUpPolicy, DueState};
use crate::{load_history, run_backup, BackupError, BackupJob, Result, Retention, Schedule};
use std::fs;
use std::io::{Read, Write};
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
            // run_backup takes the shared per-job lock itself;
            // contention (another tick/host, or GC/restore/
            // retention of this job) is reported, not queued.
            let outcome = match run_backup(job, now_unix) {
                Ok(report) => JobOutcome::Ran {
                    snapshot_id: report.snapshot_id,
                },
                Err(BackupError::Locked(_)) => JobOutcome::Locked,
                Err(e) => JobOutcome::Failed {
                    error: e.to_string(),
                },
            };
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
}

//! Interrupted-backup recovery: leftover `.partial-` snapshots
//! (Leap-17).
//!
//! A backup builds its snapshot in `snapshots/.partial-<id>/`
//! and renames it into place only after the manifest lands, so
//! a crash, kill, or power loss mid-run leaves a `.partial-`
//! directory behind. Before this module the only handling was
//! a refusal on the next run with the same id ("remove it to
//! retry") — a human deleting a folder by hand, with no way
//! to tell whether it was a finished snapshot that merely
//! missed its rename or a half-ingested husk.
//!
//! [`plan_partial_recovery`] classifies every leftover:
//!
//! - `Promotable`: manifest parses, belongs to this job, its
//!   snapshot id matches the directory, no complete snapshot
//!   already owns the id, a present parent's digest matches
//!   the recorded chain link, and [`verify_snapshot`] over
//!   the partial directory is fully healthy (every chunk and
//!   legacy file re-hashed, no unlisted content). This is a
//!   finished backup whose rename never happened; executing
//!   recovery promotes it by rename and re-verifies.
//! - `Incomplete`: no manifest (crash during ingest), or a
//!   manifest whose content does not verify (missing/corrupt
//!   chunks or files, unlisted extras). The snapshot can
//!   never be completed from what is on disk — the source
//!   state it captured is gone — so the only recovery is
//!   discarding it and letting the next backup re-scan.
//! - `CorruptManifest`: a manifest file exists but does not
//!   parse (crash during the manifest write, bit-rot,
//!   tampering). Same discard-only recovery as `Incomplete`,
//!   reported separately because it means the run got
//!   further than ingest.
//! - `Blocked`: never touched by recovery, even with a
//!   confirmation token — a symlinked or non-directory
//!   `.partial-` entry (never followed, never deleted through
//!   a link), an id a complete snapshot already owns, a
//!   manifest belonging to another job or naming another
//!   snapshot id, or a parent digest that disagrees with the
//!   parent on disk. A human inspects these; guessing could
//!   destroy the only copy of something.
//!
//! [`execute_partial_recovery`] is plan-first and lock-held
//! (the per-job [`JobLock`], like backup/GC/retention): it
//! re-plans fresh under the lock and acts only on the
//! intersection with the plan the caller saw (same id, same
//! class), so a partial that changed since planning is
//! refused, not acted on. Promotion needs no token (it only
//! renames verified bytes into the place the backup itself
//! would have put them, then re-verifies and records
//! history). Discarding `Incomplete`/`CorruptManifest`
//! partials is destructive, so it additionally requires the
//! exact confirmation token from the plan; a wrong token
//! aborts before anything is mutated. Chunks an interrupted
//! run wrote into the store are never deleted here — they
//! stay unreferenced for plan-first GC, as everywhere else.
//!
//! Honest limits: promotion proves the partial matches its
//! own manifest, not that the manifest captured a consistent
//! source state (a file changed mid-ingest is caught by the
//! scan/ingest hash cross-check during the run, before the
//! manifest exists, so a promotable partial passed it).
//! Manifests are unsigned, so a writer who fabricates a
//! whole partial plus matching chunks can get it promoted —
//! the same local-writer limit as the rest of the crate.

use std::fs;
use std::path::{Path, PathBuf};

use crate::lock::JobLock;
use crate::{
    append_history, hex, invalid, list_snapshots, read_manifest_text, verify_snapshot, BackupJob,
    HistoryEntry, HistoryEvent, Result, SnapshotManifest, MANIFEST_NAME,
};

/// Directory prefix of an in-progress (or interrupted)
/// snapshot under `snapshots/`.
pub const PARTIAL_PREFIX: &str = ".partial-";

/// Cap on entries counted when sizing a partial for the plan.
/// A hostile or runaway tree cannot make planning walk
/// forever; counts past the cap are reported as capped.
pub const MAX_PARTIAL_ENTRIES_COUNTED: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartialClass {
    /// Finished snapshot that missed its rename; promote.
    Promotable,
    /// No manifest, or content does not verify; discard-only.
    Incomplete,
    /// Manifest present but unparseable; discard-only.
    CorruptManifest,
    /// Never touched by recovery; human inspection only.
    Blocked,
}

impl PartialClass {
    pub fn label(self) -> &'static str {
        match self {
            PartialClass::Promotable => "promotable",
            PartialClass::Incomplete => "incomplete",
            PartialClass::CorruptManifest => "corrupt-manifest",
            PartialClass::Blocked => "blocked",
        }
    }
    /// Whether executing recovery may delete this partial
    /// (with the confirmation token).
    pub fn is_discardable(self) -> bool {
        matches!(
            self,
            PartialClass::Incomplete | PartialClass::CorruptManifest
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialInfo {
    /// Snapshot id from the directory name (`.partial-<id>`).
    pub snapshot_id: String,
    pub dir: PathBuf,
    pub class: PartialClass,
    /// Human-readable evidence for the classification.
    pub reason: String,
    /// Files (and links) found under the partial, capped at
    /// [`MAX_PARTIAL_ENTRIES_COUNTED`]; links never followed.
    pub entries_on_disk: usize,
    /// Sum of regular-file sizes under the partial (saturating).
    pub bytes_on_disk: u64,
    /// True when counting stopped at the cap.
    pub count_capped: bool,
    /// Manifest file count when a manifest parsed.
    pub manifest_files: Option<usize>,
    /// Verify summary when verification ran.
    pub verify_summary: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialRecoveryPlan {
    pub job_id: String,
    pub partials: Vec<PartialInfo>,
}

impl PartialRecoveryPlan {
    pub fn is_clean(&self) -> bool {
        self.partials.is_empty()
    }
    pub fn promotable(&self) -> usize {
        self.partials
            .iter()
            .filter(|p| p.class == PartialClass::Promotable)
            .count()
    }
    pub fn discardable(&self) -> usize {
        self.partials
            .iter()
            .filter(|p| p.class.is_discardable())
            .count()
    }
    pub fn blocked(&self) -> usize {
        self.partials
            .iter()
            .filter(|p| p.class == PartialClass::Blocked)
            .count()
    }
    pub fn summary(&self) -> String {
        if self.partials.is_empty() {
            return format!("job {}: no leftover partial snapshots", self.job_id);
        }
        format!(
            "job {}: {} leftover partial snapshot(s): {} promotable, {} discardable, {} blocked",
            self.job_id,
            self.partials.len(),
            self.promotable(),
            self.discardable(),
            self.blocked()
        )
    }
    /// Token a human copies from the plan to authorize
    /// discarding. Covers the job and every partial's id,
    /// class and on-disk size, so a partial that changed
    /// since planning invalidates it.
    pub fn confirmation_token(&self) -> String {
        let mut material = format!("crabby-backup-partial-recovery\t{}\n", self.job_id);
        for p in &self.partials {
            material.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                p.snapshot_id,
                p.class.label(),
                p.entries_on_disk,
                p.bytes_on_disk
            ));
        }
        hex(&foundation::crypto::sha256(material.as_bytes()))[..16].to_string()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartialRecoveryReport {
    /// Snapshot ids promoted into `snapshots/` and re-verified.
    pub promoted: Vec<String>,
    /// Snapshot ids whose partial directory was discarded.
    pub discarded: Vec<String>,
    /// (snapshot id, why) for partials left untouched:
    /// blocked, changed since planning, discardable but no
    /// token presented, or a failed rename/verify/delete.
    pub refused: Vec<(String, String)>,
}

impl PartialRecoveryReport {
    pub fn summary(&self) -> String {
        format!(
            "partial recovery: {} promoted, {} discarded, {} refused/left",
            self.promoted.len(),
            self.discarded.len(),
            self.refused.len()
        )
    }
    /// True when nothing is left behind: every partial in the
    /// plan was promoted or discarded.
    pub fn is_fully_recovered(&self) -> bool {
        self.refused.is_empty()
    }
}

/// Snapshot ids are `YYYYMMDD-HHMMSS` with an optional `-N`
/// suffix; accept that shape plus the conservative slug
/// charset, refuse anything that could escape `snapshots/`.
fn valid_snapshot_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !id.contains("..")
}

/// Bounded, link-never-followed sizing of a partial tree.
fn size_partial(dir: &Path) -> (usize, u64, bool) {
    fn walk(dir: &Path, entries: &mut usize, bytes: &mut u64, capped: &mut bool) {
        if *capped {
            return;
        }
        let Ok(read) = fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            if *entries >= MAX_PARTIAL_ENTRIES_COUNTED {
                *capped = true;
                return;
            }
            *entries += 1;
            match fs::symlink_metadata(entry.path()) {
                Ok(md) if md.is_dir() && !md.file_type().is_symlink() => {
                    walk(&entry.path(), entries, bytes, capped)
                }
                Ok(md) if md.is_file() => {
                    *bytes = bytes.saturating_add(md.len());
                }
                _ => {}
            }
        }
    }
    let (mut entries, mut bytes, mut capped) = (0usize, 0u64, false);
    walk(dir, &mut entries, &mut bytes, &mut capped);
    (entries, bytes, capped)
}

/// Classify every leftover `.partial-` entry for `job`.
/// Read-only: writes nothing, takes no lock (a concurrent
/// backup's in-progress partial will classify as incomplete;
/// execute re-plans under the job lock, where no backup of
/// this job can be running).
pub fn plan_partial_recovery(job: &BackupJob) -> Result<PartialRecoveryPlan> {
    job.validate()?;
    let snapshots_dir = job.snapshots_dir();
    let complete = list_snapshots(job);
    let mut partials = Vec::new();
    let entries = match fs::read_dir(&snapshots_dir) {
        Ok(e) => e,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PartialRecoveryPlan {
                job_id: job.id.clone(),
                partials,
            });
        }
        Err(err) => return Err(err.into()),
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(PARTIAL_PREFIX))
        .collect();
    names.sort();
    for name in names {
        let snapshot_id = name[PARTIAL_PREFIX.len()..].to_string();
        let dir = snapshots_dir.join(&name);
        let mut info = PartialInfo {
            snapshot_id: snapshot_id.clone(),
            dir: dir.clone(),
            class: PartialClass::Blocked,
            reason: String::new(),
            entries_on_disk: 0,
            bytes_on_disk: 0,
            count_capped: false,
            manifest_files: None,
            verify_summary: None,
        };
        if !valid_snapshot_id(&snapshot_id) {
            info.reason = "directory name is not a valid snapshot id".into();
            partials.push(info);
            continue;
        }
        match fs::symlink_metadata(&dir) {
            Ok(md) if md.file_type().is_symlink() || !md.is_dir() => {
                info.reason =
                    "partial entry is a symlink or not a directory; never followed or deleted"
                        .into();
                partials.push(info);
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                info.reason = format!("cannot inspect partial directory: {e}");
                partials.push(info);
                continue;
            }
        }
        let (entries_on_disk, bytes_on_disk, capped) = size_partial(&dir);
        info.entries_on_disk = entries_on_disk;
        info.bytes_on_disk = bytes_on_disk;
        info.count_capped = capped;

        if snapshots_dir.join(&snapshot_id).exists() {
            info.reason = format!(
                "a complete snapshot already owns id {snapshot_id}; refusing to guess which is real"
            );
            partials.push(info);
            continue;
        }
        let manifest_path = dir.join(MANIFEST_NAME);
        if !manifest_path.exists() {
            info.class = PartialClass::Incomplete;
            let tmp_note = if dir.join("manifest.txt.tmp").exists() {
                " (manifest write was interrupted)"
            } else {
                ""
            };
            info.reason = format!(
                "no manifest: the run was interrupted before the snapshot was complete{tmp_note}"
            );
            partials.push(info);
            continue;
        }
        let manifest =
            match read_manifest_text(&dir).and_then(|text| SnapshotManifest::from_text(&text)) {
                Ok(m) => m,
                Err(e) => {
                    info.class = PartialClass::CorruptManifest;
                    info.reason = format!("manifest does not parse: {e}");
                    partials.push(info);
                    continue;
                }
            };
        info.manifest_files = Some(manifest.files.len());
        if manifest.job_id != job.id {
            info.reason = format!(
                "manifest belongs to job {:?}, not {:?}; left for a human",
                manifest.job_id, job.id
            );
            partials.push(info);
            continue;
        }
        if manifest.snapshot_id != snapshot_id {
            info.reason = format!(
                "manifest names snapshot {:?} but the directory is .partial-{snapshot_id}",
                manifest.snapshot_id
            );
            partials.push(info);
            continue;
        }
        if let (Some(parent_id), Some(parent_digest)) =
            (&manifest.parent_id, &manifest.parent_manifest_sha256)
        {
            if let Some(parent) = complete.iter().find(|s| &s.id == parent_id) {
                if parent.manifest.digest() != *parent_digest {
                    info.reason = format!(
                        "parent {parent_id} on disk does not match the recorded chain digest"
                    );
                    partials.push(info);
                    continue;
                }
            }
            // A missing parent is not blocking: retention
            // legitimately prunes a prefix of the chain.
        }
        match verify_snapshot(&dir) {
            Ok(report) => {
                info.verify_summary = Some(report.summary());
                if report.is_healthy() {
                    info.class = PartialClass::Promotable;
                    info.reason =
                        "manifest complete and every file/chunk re-hashes clean; only the rename into place is missing"
                            .into();
                } else {
                    info.class = PartialClass::Incomplete;
                    info.reason = format!(
                        "manifest complete but content does not verify: {}",
                        report.summary()
                    );
                }
            }
            Err(e) => {
                info.class = PartialClass::Incomplete;
                info.reason = format!("verification could not run: {e}");
            }
        }
        partials.push(info);
    }
    Ok(PartialRecoveryPlan {
        job_id: job.id.clone(),
        partials,
    })
}

/// Execute a partial-recovery plan: lock-held, fresh-plan
/// intersection only. Promotable partials are renamed into
/// place and re-verified (a failed post-verify renames the
/// directory back to `.partial-` and reports the refusal).
/// Discardable partials are deleted only when
/// `discard_token` equals the fresh plan's confirmation
/// token; a presented-but-wrong token aborts before any
/// mutation. Blocked partials are never touched.
pub fn execute_partial_recovery(
    job: &BackupJob,
    plan: &PartialRecoveryPlan,
    discard_token: Option<&str>,
    now_unix: u64,
) -> Result<PartialRecoveryReport> {
    job.validate()?;
    if plan.job_id != job.id {
        return invalid(format!(
            "recovery plan is for job {:?}, not {:?}",
            plan.job_id, job.id
        ));
    }
    let _lock = JobLock::acquire_for_job(job, "partial-recovery")?;
    let fresh = plan_partial_recovery(job)?;
    if let Some(token) = discard_token {
        if token != fresh.confirmation_token() {
            return invalid(
                "confirmation token does not match the current partials; re-run the recovery plan",
            );
        }
    }
    let mut report = PartialRecoveryReport::default();
    for planned in &plan.partials {
        let Some(current) = fresh
            .partials
            .iter()
            .find(|p| p.snapshot_id == planned.snapshot_id)
        else {
            report.refused.push((
                planned.snapshot_id.clone(),
                "partial disappeared since planning; nothing done".into(),
            ));
            continue;
        };
        if current.class != planned.class {
            report.refused.push((
                planned.snapshot_id.clone(),
                format!(
                    "partial changed since planning (was {}, now {}); re-plan before acting",
                    planned.class.label(),
                    current.class.label()
                ),
            ));
            continue;
        }
        match current.class {
            PartialClass::Blocked => {
                report
                    .refused
                    .push((current.snapshot_id.clone(), current.reason.clone()));
            }
            PartialClass::Promotable => {
                let target = job.snapshots_dir().join(&current.snapshot_id);
                if target.exists() {
                    report.refused.push((
                        current.snapshot_id.clone(),
                        "a complete snapshot appeared with this id; not promoted".into(),
                    ));
                    continue;
                }
                if let Err(e) = fs::rename(&current.dir, &target) {
                    report.refused.push((
                        current.snapshot_id.clone(),
                        format!("promotion rename failed: {e}"),
                    ));
                    continue;
                }
                match verify_snapshot(&target) {
                    Ok(v) if v.is_healthy() => {
                        let _ = append_history(
                            &job.job_dir(),
                            &HistoryEntry {
                                unix: now_unix,
                                job_id: job.id.clone(),
                                event: HistoryEvent::BackupCompleted,
                                snapshot_id: current.snapshot_id.clone(),
                                files: current.manifest_files.unwrap_or(0),
                                bytes: current.bytes_on_disk,
                                message: "recovered interrupted backup: verified partial promoted"
                                    .into(),
                            },
                        );
                        report.promoted.push(current.snapshot_id.clone());
                    }
                    Ok(v) => {
                        let _ = fs::rename(&target, &current.dir);
                        report.refused.push((
                            current.snapshot_id.clone(),
                            format!(
                                "post-promotion verify failed ({}); renamed back to partial",
                                v.summary()
                            ),
                        ));
                    }
                    Err(e) => {
                        let _ = fs::rename(&target, &current.dir);
                        report.refused.push((
                            current.snapshot_id.clone(),
                            format!("post-promotion verify errored ({e}); renamed back to partial"),
                        ));
                    }
                }
            }
            PartialClass::Incomplete | PartialClass::CorruptManifest => {
                if discard_token.is_none() {
                    report.refused.push((
                        current.snapshot_id.clone(),
                        format!(
                            "{} partial left in place; discarding needs the plan confirmation token",
                            current.class.label()
                        ),
                    ));
                    continue;
                }
                // Re-check the entry is still a real directory
                // directly under snapshots/ before deleting:
                // never delete through a link swapped in since
                // planning.
                let still_real = fs::symlink_metadata(&current.dir)
                    .map(|md| md.is_dir() && !md.file_type().is_symlink())
                    .unwrap_or(false);
                if !still_real || current.dir.parent() != Some(job.snapshots_dir().as_path()) {
                    report.refused.push((
                        current.snapshot_id.clone(),
                        "partial is no longer a real directory under snapshots/; not deleted"
                            .into(),
                    ));
                    continue;
                }
                match fs::remove_dir_all(&current.dir) {
                    Ok(()) => report.discarded.push(current.snapshot_id.clone()),
                    Err(e) => report
                        .refused
                        .push((current.snapshot_id.clone(), format!("discard failed: {e}"))),
                }
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{list_snapshots, run_backup};
    use std::path::PathBuf;

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "crabby-backup-recovery-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn job_with_backup(tag: &str) -> (PathBuf, BackupJob, String) {
        let root = temp_root(tag);
        let src = root.join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), b"alpha").unwrap();
        fs::write(src.join("sub/b.txt"), b"beta beta beta").unwrap();
        let job = BackupJob::new("Docs", vec![src], root.join("dest"));
        let report = run_backup(&job, 1_766_000_000).unwrap();
        (root, job, report.snapshot_id)
    }

    #[test]
    fn clean_job_plans_empty() {
        let (root, job, _id) = job_with_backup("clean");
        let plan = plan_partial_recovery(&job).unwrap();
        assert!(plan.is_clean(), "{}", plan.summary());
        let report = execute_partial_recovery(&job, &plan, None, 1_766_000_100).unwrap();
        assert!(report.is_fully_recovered());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn promotable_partial_is_promoted_and_verified() {
        let (root, job, first_id) = job_with_backup("promote");
        // Second backup, then simulate a crash after the
        // manifest landed but before the rename: move the
        // complete snapshot back to its .partial- name.
        fs::write(root.join("src/a.txt"), b"alpha v2").unwrap();
        let second = run_backup(&job, 1_766_003_600).unwrap();
        let partial = job
            .snapshots_dir()
            .join(format!(".partial-{}", second.snapshot_id));
        fs::rename(&second.snapshot_dir, &partial).unwrap();
        assert_eq!(list_snapshots(&job).len(), 1);

        let plan = plan_partial_recovery(&job).unwrap();
        assert_eq!(plan.partials.len(), 1);
        assert_eq!(plan.partials[0].class, PartialClass::Promotable);
        assert_eq!(plan.partials[0].manifest_files, Some(2));
        // Promotion needs no token.
        let report = execute_partial_recovery(&job, &plan, None, 1_766_004_000).unwrap();
        assert_eq!(report.promoted, vec![second.snapshot_id.clone()]);
        assert!(report.is_fully_recovered(), "{}", report.summary());
        let snaps = list_snapshots(&job);
        assert_eq!(snaps.len(), 2);
        assert_eq!(snaps[0].id, first_id);
        assert!(verify_snapshot(&snaps[1].dir).unwrap().is_healthy());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn incomplete_and_corrupt_need_the_token_to_discard() {
        let (root, job, _id) = job_with_backup("discard");
        let incomplete = job.snapshots_dir().join(".partial-20261218-010000");
        fs::create_dir_all(incomplete.join("files/0-src")).unwrap();
        fs::write(incomplete.join("files/0-src/a.txt"), b"half").unwrap();
        let corrupt = job.snapshots_dir().join(".partial-20261218-020000");
        fs::create_dir_all(&corrupt).unwrap();
        fs::write(corrupt.join("manifest.txt"), b"not a manifest\n").unwrap();

        let plan = plan_partial_recovery(&job).unwrap();
        assert_eq!(plan.discardable(), 2);
        let classes: Vec<_> = plan.partials.iter().map(|p| p.class).collect();
        assert!(classes.contains(&PartialClass::Incomplete));
        assert!(classes.contains(&PartialClass::CorruptManifest));

        // No token: nothing deleted.
        let report = execute_partial_recovery(&job, &plan, None, 1_766_004_000).unwrap();
        assert!(report.discarded.is_empty());
        assert_eq!(report.refused.len(), 2);
        assert!(incomplete.exists() && corrupt.exists());

        // Wrong token: error before any mutation.
        assert!(
            execute_partial_recovery(&job, &plan, Some("deadbeefdeadbeef"), 1_766_004_000).is_err()
        );
        assert!(incomplete.exists() && corrupt.exists());

        // Exact token: both discarded, complete snapshot intact.
        let token = plan.confirmation_token();
        let report = execute_partial_recovery(&job, &plan, Some(&token), 1_766_004_000).unwrap();
        assert_eq!(report.discarded.len(), 2);
        assert!(report.is_fully_recovered());
        assert!(!incomplete.exists() && !corrupt.exists());
        assert_eq!(list_snapshots(&job).len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unverifiable_manifest_is_incomplete_not_promotable() {
        let (root, job, _id) = job_with_backup("unverifiable");
        let second = run_backup(&job, 1_766_003_600).unwrap();
        let partial = job
            .snapshots_dir()
            .join(format!(".partial-{}", second.snapshot_id));
        fs::rename(&second.snapshot_dir, &partial).unwrap();
        // Unlisted content under files/ breaks verification.
        fs::write(partial.join("files/stowaway.txt"), b"extra").unwrap();
        let plan = plan_partial_recovery(&job).unwrap();
        assert_eq!(plan.partials[0].class, PartialClass::Incomplete);
        assert!(plan.partials[0].reason.contains("does not verify"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn blocked_partials_are_never_touched() {
        let (root, job, first_id) = job_with_backup("blocked");
        // Id collision with the complete snapshot.
        let collision = job.snapshots_dir().join(format!(".partial-{first_id}"));
        fs::create_dir_all(&collision).unwrap();
        // Manifest of another job.
        let other = job.snapshots_dir().join(".partial-20261218-030000");
        fs::create_dir_all(&other).unwrap();
        let snap = list_snapshots(&job).into_iter().next().unwrap();
        let mut manifest = snap.manifest.clone();
        manifest.job_id = "someone-else".into();
        manifest.snapshot_id = "20261218-030000".into();
        fs::write(other.join("manifest.txt"), manifest.to_text()).unwrap();

        let plan = plan_partial_recovery(&job).unwrap();
        assert_eq!(plan.blocked(), 2, "{}", plan.summary());
        let token = plan.confirmation_token();
        let report = execute_partial_recovery(&job, &plan, Some(&token), 1_766_004_000).unwrap();
        assert!(report.promoted.is_empty() && report.discarded.is_empty());
        assert_eq!(report.refused.len(), 2);
        assert!(collision.exists() && other.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_partial_is_blocked_and_not_followed() {
        let (root, job, _id) = job_with_backup("symlink");
        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        std::os::unix::fs::symlink(
            &outside,
            job.snapshots_dir().join(".partial-20261218-040000"),
        )
        .unwrap();
        let plan = plan_partial_recovery(&job).unwrap();
        assert_eq!(plan.partials[0].class, PartialClass::Blocked);
        let token = plan.confirmation_token();
        let report = execute_partial_recovery(&job, &plan, Some(&token), 1_766_004_000).unwrap();
        assert!(report.discarded.is_empty());
        assert!(outside.join("keep.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_plan_intersection_refuses_changed_partial() {
        let (root, job, _id) = job_with_backup("stale");
        let partial = job.snapshots_dir().join(".partial-20261218-050000");
        fs::create_dir_all(&partial).unwrap();
        let plan = plan_partial_recovery(&job).unwrap();
        assert_eq!(plan.partials[0].class, PartialClass::Incomplete);
        // The partial gains a corrupt manifest after planning:
        // class changes, so even the fresh token must not
        // discard it under the stale plan.
        fs::write(partial.join("manifest.txt"), b"junk\n").unwrap();
        let fresh = plan_partial_recovery(&job).unwrap();
        let token = fresh.confirmation_token();
        let report = execute_partial_recovery(&job, &plan, Some(&token), 1_766_004_000).unwrap();
        assert!(report.discarded.is_empty());
        assert!(report.refused[0].1.contains("changed since planning"));
        assert!(partial.exists());
        let _ = fs::remove_dir_all(&root);
    }
}

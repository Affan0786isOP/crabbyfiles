//! User-facing recovery surface over the install journal.
//!
//! [`crate::install_journal::classify`] decides what recovery
//! may do with a journal; this module turns that verdict into
//! an honest notice a GUI or CLI can show, plus the plumbing
//! pieces around it: finding the journal path the caller
//! named ([`recovery_journal_path`]) and probing that path
//! without ever silently ignoring a journal that is present
//! but unreadable ([`probe_recovery_path`]).
//!
//! Identity can now be re-probed for real: a caller that has
//! probed the disks currently present and verified a
//! presented manifest (e.g. via
//! `crate::manifest::rendered_digest`) passes those facts
//! through [`reprobe_facts`] / [`probe_recovery_path_reprobed`],
//! and only a genuine match against the identity sealed in
//! the journal sets `identity_verified` and enables resume
//! in the notice. The plain [`probe_recovery_path`] remains
//! the unverified probe: it never enables resume.
//!
//! Nothing here executes, resumes or discards an install,
//! and enabling resume in a notice does not lift the
//! execution gates elsewhere: actually running (or resuming)
//! an install is still gate-refused in this build. This
//! module only reports what the journal records and whether
//! the re-probed world still matches it.
//! A notice only reports the recorded journal state, and its
//! action flags are conservative:
//!
//! * `resume_enabled` is set only when the verdict is
//!   [`RecoveryVerdict::Resume`] *and* the disk/manifest
//!   identity has been re-probed and matches the sealed
//!   journal (`identity_verified`). A structurally resumable
//!   journal whose identity was not re-probed is reported as
//!   resume-available with resume still disabled.
//! * `start_over_enabled` is set only for
//!   [`RecoveryVerdict::NotStarted`], the one verdict where
//!   classification proved starting again cannot run into a
//!   partial install.
//! * A present-but-corrupt journal is a
//!   [`RecoveryKind::CorruptRefused`] notice with both
//!   actions disabled, never `None`: "no journal" and
//!   "unreadable journal" must not look the same, or a
//!   damaged record of a half-finished install could be
//!   silently treated as a fresh start.

use std::path::{Path, PathBuf};

use crate::install_journal::{classify, InstallJournal, JobPhase, RecoveryFacts, RecoveryVerdict};

/// The recovery situation a [`RecoveryNotice`] describes,
/// mirroring [`RecoveryVerdict`] plus the corrupt-journal
/// refusal that never reaches classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKind {
    /// Classification allows resuming; whether the resume
    /// action is actually enabled depends on identity
    /// verification (see [`RecoveryNotice::resume_enabled`]).
    ResumeAvailable,
    /// A human must look before anything runs.
    ManualIntervention,
    /// The presented manifest/disk does not match the
    /// identity sealed in the journal.
    IdentityMismatch,
    /// Nothing destructive is recorded as having happened;
    /// the install may start over from the beginning.
    NotStarted,
    /// The journal records the install as completed.
    Completed,
    /// A journal file is present but could not be loaded;
    /// recovery is refused rather than guessed.
    CorruptRefused,
}

impl RecoveryKind {
    /// Stable kebab-case slug for CLI/status output.
    pub fn as_str(self) -> &'static str {
        match self {
            RecoveryKind::ResumeAvailable => "resume-available",
            RecoveryKind::ManualIntervention => "manual-intervention",
            RecoveryKind::IdentityMismatch => "identity-mismatch",
            RecoveryKind::NotStarted => "not-started",
            RecoveryKind::Completed => "completed",
            RecoveryKind::CorruptRefused => "corrupt-refused",
        }
    }
}

/// One recovery notice: a headline, honest detail lines and
/// the action flags a surface may offer. The flags are the
/// contract — a surface must not enable resume or start-over
/// beyond what they say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryNotice {
    pub kind: RecoveryKind,
    pub headline: String,
    pub lines: Vec<String>,
    /// True only for a resume verdict whose disk/manifest
    /// identity was re-probed and matches the sealed journal.
    pub resume_enabled: bool,
    /// True only when classification proved the install
    /// never started, so starting over is safe.
    pub start_over_enabled: bool,
    /// Jobs the journal records as done.
    pub jobs_done: usize,
    /// Jobs in the sealed plan (0 for a corrupt journal,
    /// whose contents could not be read at all).
    pub jobs_total: usize,
    /// Module resume would continue at, when the verdict is
    /// a resume; `None` otherwise.
    pub resume_module: Option<String>,
    /// Whether `facts` re-probed the target and matched the
    /// sealed manifest digest and (when one was sealed)
    /// disk serial.
    pub identity_verified: bool,
}

/// Whether `facts` prove the world still matches the
/// identity sealed in `journal`: target present, presented
/// manifest digest equal to the sealed digest, and the
/// sealed disk serial (when one was sealed — an empty serial
/// means the original probe exposed none) reported by the
/// target. Anything unprobed is unverified, never assumed.
fn identity_verified(journal: &InstallJournal, facts: &RecoveryFacts) -> bool {
    facts.target_present
        && !facts.target_ambiguous
        && facts.manifest_digest.as_deref() == Some(journal.manifest_digest.as_str())
        && (journal.disk_serial.is_empty()
            || facts.disk_serial.as_deref() == Some(journal.disk_serial.as_str()))
}

/// Build the notice for a loaded `journal` classified
/// against `facts`.
///
/// Copy is deliberately recorded-state language ("the
/// journal records...", "resume would continue at..."):
/// this check ran nothing, so it never claims anything was
/// executed. When identity is not verified the lines say so
/// and state that resume stays disabled until the
/// disk/manifest identity is verified, even when the
/// structural verdict would allow a resume.
pub fn notice_for_journal(journal: &InstallJournal, facts: &RecoveryFacts) -> RecoveryNotice {
    let verdict = classify(journal, facts);
    let verified = identity_verified(journal, facts);
    let jobs_done = journal
        .jobs
        .iter()
        .filter(|job| job.phase == JobPhase::Done)
        .count();
    let jobs_total = journal.jobs.len();

    let (kind, headline, resume_module, verdict_line) = match &verdict {
        RecoveryVerdict::Resume { from_job } => {
            let module = journal
                .jobs
                .get(*from_job)
                .map(|job| job.module.clone())
                .unwrap_or_default();
            let headline = if verified {
                "Interrupted install can be resumed".to_string()
            } else {
                "Interrupted install found; resume is pending identity verification".to_string()
            };
            let line = format!(
                "Resume would continue at job {from_job} ({module}); jobs recorded \
                 done would be skipped."
            );
            (RecoveryKind::ResumeAvailable, headline, Some(module), line)
        }
        RecoveryVerdict::ManualIntervention { reason } => (
            RecoveryKind::ManualIntervention,
            "Interrupted install needs manual intervention".to_string(),
            None,
            format!("Reason: {reason}"),
        ),
        RecoveryVerdict::IdentityMismatch { reason } => (
            RecoveryKind::IdentityMismatch,
            "Install identity does not match the journal".to_string(),
            None,
            format!("Reason: {reason}"),
        ),
        RecoveryVerdict::NotStarted => (
            RecoveryKind::NotStarted,
            "Recorded install had not started".to_string(),
            None,
            "The journal classification allows starting over from the beginning; \
             no partial install is recorded."
                .to_string(),
        ),
        RecoveryVerdict::Completed => (
            RecoveryKind::Completed,
            "Recorded install already completed".to_string(),
            None,
            "The journal records the install as completed; there is nothing to resume.".to_string(),
        ),
    };

    let mut lines = vec![
        format!("Jobs recorded done: {jobs_done} of {jobs_total}."),
        format!(
            "Target device recorded in the journal: {}.",
            journal.disk_device
        ),
        format!("Install mode recorded in the journal: {}.", journal.mode),
        format!("Journal phase: {}.", journal.phase.as_str()),
        verdict_line,
    ];
    if !verified {
        lines.push(
            "Identity has not been re-probed to a verified match; resume stays \
             disabled until the disk/manifest identity is verified."
                .to_string(),
        );
    }
    lines.push(
        "This notice only reports the recorded journal state; nothing has been run.".to_string(),
    );

    RecoveryNotice {
        kind,
        headline,
        lines,
        resume_enabled: matches!(verdict, RecoveryVerdict::Resume { .. }) && verified,
        start_over_enabled: matches!(verdict, RecoveryVerdict::NotStarted),
        jobs_done,
        jobs_total,
        resume_module,
        identity_verified: verified,
    }
}

/// Build [`RecoveryFacts`] from a real re-probe: the disks
/// currently present (`disks`, as probed by the caller) and
/// the digest of the manifest now presented
/// (`manifest_digest`, e.g. from
/// `crate::manifest::rendered_digest`; `None` when no
/// manifest was presented or it did not verify).
///
/// Matching is serial-first when the journal sealed a
/// serial: device nodes renumber across reboots (sdX
/// ordering is not stable), so the disk reporting the
/// sealed serial *is* the target even at a different node.
/// Exactly one serial match is present with that serial;
/// more than one is `target_ambiguous` (manual
/// intervention, never a guessed first match); no serial
/// match falls back only to reporting the disk at the
/// sealed path, if any, so classification sees the serial
/// mismatch — a path match never overrides a sealed
/// serial. With no sealed serial (unprobed/virtual disk),
/// matching is exact device path, and duplicate path
/// entries are ambiguous rather than first-wins. A serial
/// is never invented or echoed back from the journal;
/// `disk_serial` is always the matched disk's own reported
/// serial. `manifest_digest` is passed through unchanged.
pub fn reprobe_facts(
    journal: &InstallJournal,
    disks: &[crate::model::Disk],
    manifest_digest: Option<String>,
) -> RecoveryFacts {
    let (target_present, disk_serial, target_ambiguous) = if journal.disk_serial.is_empty() {
        let mut path_matches = disks
            .iter()
            .filter(|disk| disk.device == journal.disk_device);
        match (path_matches.next(), path_matches.next()) {
            (Some(disk), None) => (true, disk.serial.clone(), false),
            (Some(_), Some(_)) => (true, None, true),
            _ => (false, None, false),
        }
    } else {
        let mut serial_matches = disks
            .iter()
            .filter(|disk| disk.serial.as_deref() == Some(journal.disk_serial.as_str()));
        match (serial_matches.next(), serial_matches.next()) {
            (Some(disk), None) => (true, disk.serial.clone(), false),
            (Some(_), Some(_)) => (true, None, true),
            _ => match disks.iter().find(|disk| disk.device == journal.disk_device) {
                // No disk reports the sealed serial; report
                // the disk now at the sealed path (if any) so
                // classification refuses on serial mismatch
                // instead of treating the path as identity.
                Some(disk) => (true, disk.serial.clone(), false),
                None => (false, None, false),
            },
        }
    };
    RecoveryFacts {
        manifest_digest,
        disk_serial,
        target_present,
        target_ambiguous,
    }
}

/// Shared probe plumbing: missing path is `None`, a
/// present-but-unloadable journal is a
/// [`RecoveryKind::CorruptRefused`] notice, and a loaded
/// journal is classified via [`notice_for_journal`] with
/// the facts `facts_for` builds from it.
fn probe_recovery_path_with(
    path: &Path,
    facts_for: impl FnOnce(&InstallJournal) -> RecoveryFacts,
) -> Option<RecoveryNotice> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            return Some(corrupt_notice(format!(
                "journal-load: {}: {e}",
                path.display()
            )));
        }
        Ok(_) => {}
    }
    match InstallJournal::load(path) {
        Ok(journal) => Some(notice_for_journal(&journal, &facts_for(&journal))),
        Err(error) => Some(corrupt_notice(error)),
    }
}

/// Probe `path` for a recovery journal.
///
/// * No file there (`symlink_metadata` reports `NotFound`):
///   `None` — there is no recorded install to recover.
/// * A file is present but [`InstallJournal::load`] refuses
///   it (corrupt, symlinked, non-regular, unreadable): a
///   [`RecoveryKind::CorruptRefused`] notice carrying the
///   load error, with resume and start-over disabled. A
///   present-but-corrupt journal is never silently ignored:
///   it may be the only record of a half-finished install.
/// * The journal loads: [`notice_for_journal`] with
///   deliberately *unverified* facts. The manifest digest
///   is left unprobed (`None`) and the disk serial is fed
///   back from the journal itself only so [`classify`] can
///   reach its structural verdict (a sealed serial with no
///   reported serial would otherwise classify every journal
///   as an identity mismatch). That echo is not a re-probe:
///   `identity_verified` is false, resume stays disabled,
///   and the notice carries the not-re-probed line. A caller
///   that actually re-probes the disk and manifest should
///   use [`probe_recovery_path_reprobed`] (or
///   [`notice_for_journal`] with [`reprobe_facts`]) to
///   verify identity and enable resume.
pub fn probe_recovery_path(path: &Path) -> Option<RecoveryNotice> {
    probe_recovery_path_with(path, |journal| RecoveryFacts {
        manifest_digest: None,
        disk_serial: if journal.disk_serial.is_empty() {
            None
        } else {
            Some(journal.disk_serial.clone())
        },
        target_present: true,
        target_ambiguous: false,
    })
}

/// Probe `path` for a recovery journal, re-probing identity
/// against the disks currently present and the presented
/// manifest digest.
///
/// Missing/corrupt semantics are exactly
/// [`probe_recovery_path`]'s: no file there is `None`, and
/// a present-but-unloadable journal is a
/// [`RecoveryKind::CorruptRefused`] notice, never silently
/// ignored. A loaded journal is classified via
/// [`notice_for_journal`] with [`reprobe_facts`], so resume
/// is enabled only when the disk at the sealed device path
/// is present, reports the sealed serial (when one was
/// sealed), and `manifest_digest` matches the sealed
/// digest. A swapped disk, a missing target or a different
/// manifest classifies as the corresponding refusal with
/// resume disabled. Nothing here executes: even a verified,
/// resume-enabled notice only reports that resuming would
/// be identity-consistent; execution remains gate-refused
/// elsewhere.
pub fn probe_recovery_path_reprobed(
    path: &Path,
    disks: &[crate::model::Disk],
    manifest_digest: Option<String>,
) -> Option<RecoveryNotice> {
    probe_recovery_path_with(path, |journal| {
        reprobe_facts(journal, disks, manifest_digest)
    })
}

/// The refusal notice for a present-but-unreadable journal.
fn corrupt_notice(error: String) -> RecoveryNotice {
    RecoveryNotice {
        kind: RecoveryKind::CorruptRefused,
        headline: "Install journal is unreadable; recovery refused".to_string(),
        lines: vec![
            format!("The journal could not be loaded: {error}"),
            "A present-but-unreadable journal is never silently ignored; it may \
             record a half-finished install."
                .to_string(),
            "Resume and start-over stay disabled until a human inspects the journal.".to_string(),
            "This notice only reports the recorded journal state; nothing has been run."
                .to_string(),
        ],
        resume_enabled: false,
        start_over_enabled: false,
        jobs_done: 0,
        jobs_total: 0,
        resume_module: None,
        identity_verified: false,
    }
}

/// Resolve which journal path the caller named: an explicit
/// value (e.g. a CLI flag) wins over an environment value.
/// There is no default path guessing — `None`/`None` is
/// `Ok(None)`, meaning recovery probing is simply not
/// configured. A selected value that is empty or
/// whitespace-only is an error rather than a silent fallback
/// to the other source or to no journal: the caller named a
/// journal, and treating that as "no journal" could hide a
/// recorded install.
pub fn recovery_journal_path(
    explicit: Option<&str>,
    env: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let (source, selected) = match (explicit, env) {
        (Some(value), _) => ("explicit", value),
        (None, Some(value)) => ("environment", value),
        (None, None) => return Ok(None),
    };
    if selected.trim().is_empty() {
        return Err(format!(
            "recovery journal path from {source} value is empty; refusing to guess a default"
        ));
    }
    Ok(Some(PathBuf::from(selected)))
}

/// Render a notice as plain lines for CLI printing: the
/// headline first, then the detail lines, then one actions
/// line stating whether resume and start-over are enabled.
pub fn notice_lines(notice: &RecoveryNotice) -> Vec<String> {
    let mut out = Vec::with_capacity(notice.lines.len() + 2);
    out.push(notice.headline.clone());
    out.extend(notice.lines.iter().cloned());
    out.push(format!(
        "Actions: resume {}; start-over {}.",
        if notice.resume_enabled {
            "enabled"
        } else {
            "disabled"
        },
        if notice.start_over_enabled {
            "enabled"
        } else {
            "disabled"
        },
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install_journal::{JournalJob, JournalPhase};

    fn fixture() -> InstallJournal {
        InstallJournal {
            manifest_digest: "a".repeat(64),
            disk_device: "/dev/sda".into(),
            disk_serial: "SERIAL123".into(),
            mode: "erase-disk".into(),
            phase: JournalPhase::Planned,
            jobs: vec![
                JournalJob {
                    module: "partition".into(),
                    destructive: true,
                    phase: JobPhase::Pending,
                },
                JournalJob {
                    module: "mount".into(),
                    destructive: false,
                    phase: JobPhase::Pending,
                },
                JournalJob {
                    module: "unpackfs".into(),
                    destructive: false,
                    phase: JobPhase::Pending,
                },
                JournalJob {
                    module: "grub".into(),
                    destructive: true,
                    phase: JobPhase::Pending,
                },
            ],
            failure_code: None,
        }
    }

    fn verified_facts(journal: &InstallJournal) -> RecoveryFacts {
        RecoveryFacts {
            manifest_digest: Some(journal.manifest_digest.clone()),
            disk_serial: Some(journal.disk_serial.clone()),
            target_present: true,
            target_ambiguous: false,
        }
    }

    /// A journal interrupted inside the restartable unpackfs
    /// job, with partition and mount recorded done.
    fn resumable() -> InstallJournal {
        let mut journal = fixture();
        journal.phase = JournalPhase::Running;
        journal.jobs[0].phase = JobPhase::Done;
        journal.jobs[1].phase = JobPhase::Done;
        journal.jobs[2].phase = JobPhase::Started;
        journal
    }

    fn temp_path(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "crabby-recovery-surface-{tag}-{}-{n}.journal",
            std::process::id()
        ))
    }

    #[test]
    fn kind_slugs_are_kebab_case() {
        assert_eq!(RecoveryKind::ResumeAvailable.as_str(), "resume-available");
        assert_eq!(
            RecoveryKind::ManualIntervention.as_str(),
            "manual-intervention"
        );
        assert_eq!(RecoveryKind::IdentityMismatch.as_str(), "identity-mismatch");
        assert_eq!(RecoveryKind::NotStarted.as_str(), "not-started");
        assert_eq!(RecoveryKind::Completed.as_str(), "completed");
        assert_eq!(RecoveryKind::CorruptRefused.as_str(), "corrupt-refused");
    }

    #[test]
    fn not_started_enables_start_over_only() {
        let journal = fixture();
        let notice = notice_for_journal(&journal, &verified_facts(&journal));
        assert_eq!(notice.kind, RecoveryKind::NotStarted);
        assert!(notice.start_over_enabled);
        assert!(!notice.resume_enabled);
        assert!(notice.identity_verified);
        assert_eq!(notice.resume_module, None);
        assert_eq!((notice.jobs_done, notice.jobs_total), (0, 4));
        let text = notice.lines.join("\n");
        assert!(text.contains("0 of 4"), "{text}");
        assert!(text.contains("/dev/sda"), "{text}");
        assert!(text.contains("erase-disk"), "{text}");
        assert!(!text.contains("has not been re-probed"), "{text}");
    }

    #[test]
    fn resume_verified_enables_resume_and_names_module() {
        let journal = resumable();
        let notice = notice_for_journal(&journal, &verified_facts(&journal));
        assert_eq!(notice.kind, RecoveryKind::ResumeAvailable);
        assert!(notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        assert!(notice.identity_verified);
        assert_eq!(notice.resume_module.as_deref(), Some("unpackfs"));
        assert_eq!((notice.jobs_done, notice.jobs_total), (2, 4));
        let text = notice.lines.join("\n");
        assert!(text.contains("2 of 4"), "{text}");
        assert!(text.contains("unpackfs"), "{text}");
        assert!(!text.contains("has not been re-probed"), "{text}");
    }

    #[test]
    fn resume_unverified_stays_disabled_with_not_reprobed_line() {
        let journal = resumable();
        // Structural verdict is still Resume (serial echoes
        // the sealed one), but the manifest was not re-probed.
        let facts = RecoveryFacts {
            manifest_digest: None,
            disk_serial: Some(journal.disk_serial.clone()),
            target_present: true,
            target_ambiguous: false,
        };
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::ResumeAvailable);
        assert!(!notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        assert!(!notice.identity_verified);
        assert_eq!(notice.resume_module.as_deref(), Some("unpackfs"));
        let text = notice.lines.join("\n");
        assert!(text.contains("has not been re-probed"), "{text}");
        assert!(text.contains("resume stays disabled"), "{text}");
        assert!(text.contains("identity is verified"), "{text}");
    }

    #[test]
    fn resume_with_unsealed_serial_verifies_on_digest_alone() {
        let mut journal = resumable();
        journal.disk_serial.clear();
        let facts = RecoveryFacts {
            manifest_digest: Some(journal.manifest_digest.clone()),
            disk_serial: None,
            target_present: true,
            target_ambiguous: false,
        };
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::ResumeAvailable);
        assert!(notice.identity_verified);
        assert!(notice.resume_enabled);
    }

    #[test]
    fn completed_notice_offers_no_actions() {
        let mut journal = fixture();
        journal.phase = JournalPhase::Completed;
        for job in &mut journal.jobs {
            job.phase = JobPhase::Done;
        }
        let notice = notice_for_journal(&journal, &verified_facts(&journal));
        assert_eq!(notice.kind, RecoveryKind::Completed);
        assert!(!notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        assert_eq!(notice.resume_module, None);
        assert_eq!((notice.jobs_done, notice.jobs_total), (4, 4));
    }

    #[test]
    fn manual_intervention_carries_reason() {
        let mut journal = fixture();
        journal.phase = JournalPhase::Running;
        journal.jobs[0].phase = JobPhase::Started; // partition interrupted
        let notice = notice_for_journal(&journal, &verified_facts(&journal));
        assert_eq!(notice.kind, RecoveryKind::ManualIntervention);
        assert!(!notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        assert_eq!(notice.resume_module, None);
        let text = notice.lines.join("\n");
        assert!(text.contains("destructive-job-interrupted"), "{text}");
        assert!(text.contains("partition"), "{text}");
    }

    #[test]
    fn identity_mismatch_carries_reason_and_disables_actions() {
        let journal = resumable();
        let facts = RecoveryFacts {
            manifest_digest: Some("b".repeat(64)),
            disk_serial: Some(journal.disk_serial.clone()),
            target_present: true,
            target_ambiguous: false,
        };
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::IdentityMismatch);
        assert!(!notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        assert!(!notice.identity_verified);
        let text = notice.lines.join("\n");
        assert!(text.contains("manifest-digest-mismatch"), "{text}");
        assert!(text.contains("has not been re-probed"), "{text}");
    }

    #[test]
    fn reprobe_serial_match_survives_node_renumbering() {
        let journal = resumable();
        // Sealed /dev/sda SERIAL123 now enumerates as /dev/sdb.
        let disks = vec![
            disk("/dev/sda", Some("OTHER999")),
            disk("/dev/sdb", Some("SERIAL123")),
        ];
        let facts = reprobe_facts(&journal, &disks, Some(journal.manifest_digest.clone()));
        assert!(facts.target_present && !facts.target_ambiguous);
        let notice = notice_for_journal(&journal, &facts);
        assert!(notice.identity_verified);
        assert!(notice.resume_enabled);
    }

    #[test]
    fn reprobe_duplicate_serial_is_ambiguous_never_first_wins() {
        let journal = resumable();
        let disks = vec![
            disk("/dev/sda", Some("SERIAL123")),
            disk("/dev/sdb", Some("SERIAL123")),
        ];
        let facts = reprobe_facts(&journal, &disks, Some(journal.manifest_digest.clone()));
        assert!(facts.target_ambiguous);
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::ManualIntervention);
        assert!(!notice.resume_enabled && !notice.identity_verified);
        assert!(notice.lines.join("\n").contains("target-ambiguous"));
    }

    #[test]
    fn reprobe_sealed_serial_never_falls_back_to_path_match() {
        let journal = resumable();
        // A different disk now sits at the sealed path.
        let disks = vec![disk("/dev/sda", Some("OTHER999"))];
        let facts = reprobe_facts(&journal, &disks, Some(journal.manifest_digest.clone()));
        assert!(facts.target_present && !facts.target_ambiguous);
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::IdentityMismatch);
        assert!(!notice.resume_enabled);
        // And with nothing at the path either: target-absent.
        let facts = reprobe_facts(&journal, &[], Some(journal.manifest_digest.clone()));
        assert!(!facts.target_present);
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::ManualIntervention);
        assert!(notice.lines.join("\n").contains("target-absent"));
    }

    #[test]
    fn reprobe_unsealed_serial_duplicate_path_is_ambiguous() {
        let mut journal = resumable();
        journal.disk_serial.clear();
        let disks = vec![disk("/dev/sda", None), disk("/dev/sda", None)];
        let facts = reprobe_facts(&journal, &disks, Some(journal.manifest_digest.clone()));
        assert!(facts.target_ambiguous);
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::ManualIntervention);
        assert!(!notice.resume_enabled && !notice.identity_verified);
    }

    #[test]
    fn corrupt_journal_file_is_refused_not_ignored() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "this is not a journal\n").unwrap();
        let notice = probe_recovery_path(&path).expect("corrupt journal must not be None");
        let _ = std::fs::remove_file(&path);
        assert_eq!(notice.kind, RecoveryKind::CorruptRefused);
        assert!(
            notice.headline.contains("unreadable"),
            "{}",
            notice.headline
        );
        assert!(!notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        assert!(!notice.identity_verified);
        assert_eq!((notice.jobs_done, notice.jobs_total), (0, 0));
        assert_eq!(notice.resume_module, None);
        // The load error is carried in the lines.
        let text = notice.lines.join("\n");
        assert!(text.contains("could not be loaded"), "{text}");
        assert!(text.contains("journal"), "{text}");
    }

    #[test]
    fn missing_journal_path_probes_to_none() {
        let path = temp_path("missing");
        let _ = std::fs::remove_file(&path);
        assert_eq!(probe_recovery_path(&path), None);
    }

    #[test]
    fn probed_valid_journal_is_unverified_and_resume_disabled() {
        let journal = resumable();
        let path = temp_path("valid");
        std::fs::write(&path, journal.render()).unwrap();
        let notice = probe_recovery_path(&path).expect("valid journal probes to a notice");
        let _ = std::fs::remove_file(&path);
        assert_eq!(notice.kind, RecoveryKind::ResumeAvailable);
        assert!(!notice.identity_verified);
        assert!(!notice.resume_enabled);
        assert_eq!(notice.resume_module.as_deref(), Some("unpackfs"));
        assert_eq!((notice.jobs_done, notice.jobs_total), (2, 4));
        let text = notice.lines.join("\n");
        assert!(text.contains("has not been re-probed"), "{text}");
    }

    fn disk(device: &str, serial: Option<&str>) -> crate::model::Disk {
        crate::model::Disk {
            device: device.into(),
            model: "Test SSD".into(),
            serial: serial.map(str::to_string),
            size_gib: 512,
            removable: false,
            is_boot_medium: false,
            refusal: None,
            partitions: Vec::new(),
        }
    }

    #[test]
    fn reprobe_matched_disk_serial_and_digest_enables_resume() {
        let journal = resumable();
        let disks = vec![
            disk("/dev/sdb", Some("OTHER999")),
            disk("/dev/sda", Some("SERIAL123")),
        ];
        let facts = reprobe_facts(&journal, &disks, Some(journal.manifest_digest.clone()));
        assert!(facts.target_present);
        assert_eq!(facts.disk_serial.as_deref(), Some("SERIAL123"));
        assert_eq!(
            facts.manifest_digest.as_deref(),
            Some(journal.manifest_digest.as_str())
        );
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::ResumeAvailable);
        assert!(notice.identity_verified);
        assert!(notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        assert_eq!(notice.resume_module.as_deref(), Some("unpackfs"));
    }

    #[test]
    fn reprobe_swapped_serial_is_identity_mismatch() {
        let journal = resumable();
        // Same device path, different physical disk.
        let disks = vec![disk("/dev/sda", Some("SWAPPED456"))];
        let facts = reprobe_facts(&journal, &disks, Some(journal.manifest_digest.clone()));
        assert!(facts.target_present);
        assert_eq!(facts.disk_serial.as_deref(), Some("SWAPPED456"));
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::IdentityMismatch);
        assert!(!notice.identity_verified);
        assert!(!notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        let text = notice.lines.join("\n");
        assert!(text.contains("disk-serial-mismatch"), "{text}");
    }

    #[test]
    fn reprobe_target_absent_is_manual_intervention() {
        let journal = resumable();
        // Serial-first matching: two disks reporting the
        // sealed serial (one at a basename-lookalike node)
        // are ambiguous, never a guessed match.
        let disks = vec![
            disk("sda", Some("SERIAL123")),
            disk("/dev/sdb", Some("SERIAL123")),
        ];
        let facts = reprobe_facts(&journal, &disks, Some(journal.manifest_digest.clone()));
        assert!(facts.target_present);
        assert!(facts.target_ambiguous);
        assert_eq!(facts.disk_serial, None);
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::ManualIntervention);
        assert!(!notice.identity_verified);
        assert!(!notice.resume_enabled);
        assert!(!notice.start_over_enabled);
        let text = notice.lines.join("\n");
        assert!(text.contains("target-ambiguous"), "{text}");
    }

    #[test]
    fn reprobe_matched_disk_without_serial_is_identity_mismatch() {
        let journal = resumable(); // sealed serial SERIAL123
        let disks = vec![disk("/dev/sda", None)];
        let facts = reprobe_facts(&journal, &disks, Some(journal.manifest_digest.clone()));
        assert!(facts.target_present);
        // Never invented or echoed from the journal.
        assert_eq!(facts.disk_serial, None);
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::IdentityMismatch);
        assert!(!notice.identity_verified);
        assert!(!notice.resume_enabled);
    }

    #[test]
    fn reprobe_manifest_digest_mismatch_is_identity_mismatch() {
        let journal = resumable();
        let disks = vec![disk("/dev/sda", Some("SERIAL123"))];
        let facts = reprobe_facts(&journal, &disks, Some("b".repeat(64)));
        assert_eq!(facts.manifest_digest, Some("b".repeat(64)));
        let notice = notice_for_journal(&journal, &facts);
        assert_eq!(notice.kind, RecoveryKind::IdentityMismatch);
        assert!(!notice.identity_verified);
        assert!(!notice.resume_enabled);
        let text = notice.lines.join("\n");
        assert!(text.contains("manifest-digest-mismatch"), "{text}");
    }

    #[test]
    fn reprobe_without_manifest_digest_stays_unverified_and_disabled() {
        let journal = resumable();
        let disks = vec![disk("/dev/sda", Some("SERIAL123"))];
        let facts = reprobe_facts(&journal, &disks, None);
        assert_eq!(facts.manifest_digest, None);
        let notice = notice_for_journal(&journal, &facts);
        // Serial matches, so the structural verdict is a
        // resume, but identity is not verified without the
        // manifest digest and resume stays disabled.
        assert_eq!(notice.kind, RecoveryKind::ResumeAvailable);
        assert!(!notice.identity_verified);
        assert!(!notice.resume_enabled);
        assert_eq!(notice.resume_module.as_deref(), Some("unpackfs"));
    }

    #[test]
    fn reprobed_probe_missing_corrupt_and_matched() {
        let journal = resumable();
        let disks = vec![disk("/dev/sda", Some("SERIAL123"))];
        let digest = Some(journal.manifest_digest.clone());

        let missing = temp_path("reprobed-missing");
        let _ = std::fs::remove_file(&missing);
        assert_eq!(
            probe_recovery_path_reprobed(&missing, &disks, digest.clone()),
            None
        );

        let corrupt = temp_path("reprobed-corrupt");
        std::fs::write(&corrupt, "this is not a journal\n").unwrap();
        let notice = probe_recovery_path_reprobed(&corrupt, &disks, digest.clone())
            .expect("corrupt journal must not be None");
        let _ = std::fs::remove_file(&corrupt);
        assert_eq!(notice.kind, RecoveryKind::CorruptRefused);
        assert!(!notice.identity_verified);
        assert!(!notice.resume_enabled);
        assert!(!notice.start_over_enabled);

        let valid = temp_path("reprobed-valid");
        std::fs::write(&valid, journal.render()).unwrap();
        let notice = probe_recovery_path_reprobed(&valid, &disks, digest)
            .expect("valid journal probes to a notice");
        let _ = std::fs::remove_file(&valid);
        assert_eq!(notice.kind, RecoveryKind::ResumeAvailable);
        assert!(notice.identity_verified);
        assert!(notice.resume_enabled);
        assert_eq!(notice.resume_module.as_deref(), Some("unpackfs"));
        assert_eq!((notice.jobs_done, notice.jobs_total), (2, 4));
    }

    #[test]
    fn journal_path_explicit_wins_over_env() {
        assert_eq!(
            recovery_journal_path(Some("/tmp/explicit.journal"), Some("/tmp/env.journal")),
            Ok(Some(PathBuf::from("/tmp/explicit.journal")))
        );
        assert_eq!(
            recovery_journal_path(None, Some("/tmp/env.journal")),
            Ok(Some(PathBuf::from("/tmp/env.journal")))
        );
        assert_eq!(recovery_journal_path(None, None), Ok(None));
    }

    #[test]
    fn journal_path_empty_selected_value_is_refused() {
        // An empty explicit value does not fall back to env.
        assert!(recovery_journal_path(Some(""), Some("/tmp/env.journal")).is_err());
        assert!(recovery_journal_path(Some("   "), None).is_err());
        assert!(recovery_journal_path(None, Some("")).is_err());
        assert!(recovery_journal_path(None, Some(" \t ")).is_err());
    }

    #[test]
    fn notice_lines_headline_then_lines_then_actions() {
        let journal = resumable();
        let notice = notice_for_journal(&journal, &verified_facts(&journal));
        let lines = notice_lines(&notice);
        assert_eq!(lines.len(), notice.lines.len() + 2);
        assert_eq!(lines[0], notice.headline);
        assert_eq!(&lines[1..lines.len() - 1], notice.lines.as_slice());
        assert_eq!(
            lines[lines.len() - 1],
            "Actions: resume enabled; start-over disabled."
        );

        let journal = fixture();
        let notice = notice_for_journal(&journal, &verified_facts(&journal));
        let lines = notice_lines(&notice);
        assert_eq!(
            lines[lines.len() - 1],
            "Actions: resume disabled; start-over enabled."
        );
    }
}

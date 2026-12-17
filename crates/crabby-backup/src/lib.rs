//! Crabby Backup core: local snapshot backup jobs.
//!
//! A job copies one or more source folders/files into a destination
//! folder as immutable, timestamped snapshots:
//!
//! ```text
//! <destination>/<job-id>/snapshots/<snapshot-id>/manifest.txt
//! <destination>/<job-id>/snapshots/<snapshot-id>/files/<rel-path>...
//! <destination>/<job-id>/history.log
//! ```
//!
//! Every file in a snapshot is recorded in the manifest with its size,
//! modification time and SHA-256 (foundation's audited pure-Rust
//! `crypto::Sha256`, ADR 0002). A run first scans and hashes the
//! sources, diffs them against the previous snapshot
//! (added / changed / deleted / unchanged), then copies only the
//! added+changed files; unchanged files are hard-linked from the
//! previous snapshot when the filesystem allows it (falling back to a
//! copy, which is then reported as copied, never hidden). The new
//! snapshot is built in a `.partial-` directory and renamed into
//! place, so an interrupted run never leaves a half snapshot that
//! looks complete.
//!
//! Safety rules, by design:
//! - Nothing outside `destination/<job-id>/` is ever written by a
//!   backup, and restore never deletes anything.
//! - A destination inside a source (or a source inside the
//!   destination) is rejected, so a job cannot back itself up.
//! - Symlinks in sources are skipped and counted, never followed.
//! - Retention pruning only removes snapshot directories that live
//!   directly under this job's `snapshots/` folder and contain a
//!   parseable manifest; it is never run implicitly by a backup.
//! - Restore is plan-first: [`plan_restore`] classifies every file
//!   against the target (copy / overwrite / skip / keep-both / fail)
//!   before [`execute_restore`] touches anything. Directories that
//!   hold no backed-up file (empty, or only excluded/skipped
//!   content) are recorded in the manifest as `empty-dir` records
//!   and recreated by restore; manifests written before that record
//!   existed simply have none and parse unchanged.
//! - Integrity is deep, not manifest-deep: [`verify_snapshot`] also
//!   flags files present on disk but absent from the manifest, and
//!   [`integrity`] checks the parent chain across snapshots and
//!   plans repairs from hash-verified donor snapshots. Note the
//!   honest limit: a manifest has no signature, so someone who can
//!   rewrite both a file and its manifest entry defeats local
//!   verification; this catches corruption and partial tampering,
//!   not a fully privileged attacker. Each manifest does record
//!   the SHA-256 of its parent manifest's canonical text, so
//!   rewriting or splicing an older snapshot breaks the chain
//!   link its child recorded (tamper-evident, not tamper-proof).
//!
//! Scheduling decisions live in [`planning`]; [`daemon`] is the
//! run-due-once tick a host scheduler (Crabby Shell service, OS
//! scheduler, or `crabby-backup --daemon-once <jobs-file>`)
//! invokes periodically. It is not an installed OS service by
//! itself, and retention is never run implicitly.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use foundation::crypto::Sha256;

pub mod agent;
pub mod encryption;
pub use encryption::{
    decrypt_file as decrypt_backup_file, encrypt_file as encrypt_backup_file, inspect_encrypted,
    is_encrypted_file, EncryptedHeader,
};
pub mod compare;
pub mod daemon;
pub use compare::{
    compare_manifests, compare_snapshots, estimate_plan, plan_selective_restore, RestoreEstimate,
    RestoreSelection, SnapshotDiff,
};
pub use daemon::{
    default_jobs_path, load_jobs_file, parse_jobs_file, run_due_jobs, save_jobs_file,
    serialize_jobs_file, JobOutcome, JobTickReport,
};
pub mod integrity;
pub mod planning;
pub use planning::{
    assess_job, assess_jobs, gfs_prune_candidates, last_success_from_history, plan_gfs_retention,
    CatchUpPolicy, DueAssessment, DueState, GfsDecision, GfsPolicy,
};

pub const MANIFEST_VERSION: u32 = 1;
pub const MANIFEST_NAME: &str = "manifest.txt";
pub const HISTORY_NAME: &str = "history.log";

// ---------------------------------------------------------------- errors

#[derive(Debug)]
pub enum BackupError {
    Io(io::Error),
    Invalid(String),
    NotFound(String),
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackupError::Io(e) => write!(f, "{e}"),
            BackupError::Invalid(m) => write!(f, "invalid: {m}"),
            BackupError::NotFound(m) => write!(f, "not found: {m}"),
        }
    }
}
impl std::error::Error for BackupError {}
impl From<io::Error> for BackupError {
    fn from(e: io::Error) -> Self {
        BackupError::Io(e)
    }
}
pub type Result<T> = std::result::Result<T, BackupError>;

fn invalid<T>(msg: impl Into<String>) -> Result<T> {
    Err(BackupError::Invalid(msg.into()))
}

// ---------------------------------------------------------------- schedule

/// When a job should run. Times are UTC in the model (the UI labels
/// them as such); converting a user's local wall-clock choice to UTC
/// is the caller's job until the platform layer exposes timezones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schedule {
    Manual,
    Hourly,
    Daily {
        hour: u8,
        minute: u8,
    },
    /// `weekday`: 0 = Sunday .. 6 = Saturday.
    Weekly {
        weekday: u8,
        hour: u8,
        minute: u8,
    },
}

impl Schedule {
    pub fn validate(&self) -> Result<()> {
        let hm = |h: u8, m: u8| -> Result<()> {
            if h > 23 || m > 59 {
                return invalid(format!("time {h:02}:{m:02} is not a clock time"));
            }
            Ok(())
        };
        match *self {
            Schedule::Manual | Schedule::Hourly => Ok(()),
            Schedule::Daily { hour, minute } => hm(hour, minute),
            Schedule::Weekly {
                weekday,
                hour,
                minute,
            } => {
                if weekday > 6 {
                    return invalid("weekday must be 0 (Sun) .. 6 (Sat)");
                }
                hm(hour, minute)
            }
        }
    }

    pub fn label(&self) -> String {
        match *self {
            Schedule::Manual => "Manual only".into(),
            Schedule::Hourly => "Every hour".into(),
            Schedule::Daily { hour, minute } => format!("Daily at {hour:02}:{minute:02} UTC"),
            Schedule::Weekly {
                weekday,
                hour,
                minute,
            } => format!(
                "Weekly on {} at {hour:02}:{minute:02} UTC",
                WEEKDAYS[(weekday % 7) as usize]
            ),
        }
    }

    /// Next run strictly after `now_unix` (UTC), or `None` for manual.
    pub fn next_after(&self, now_unix: u64) -> Option<u64> {
        const DAY: u64 = 86_400;
        match *self {
            Schedule::Manual => None,
            Schedule::Hourly => Some((now_unix / 3600 + 1) * 3600),
            Schedule::Daily { hour, minute } => {
                let day_start = now_unix - now_unix % DAY;
                let at = day_start + hour as u64 * 3600 + minute as u64 * 60;
                Some(if at > now_unix { at } else { at + DAY })
            }
            Schedule::Weekly {
                weekday,
                hour,
                minute,
            } => {
                // 1970-01-01 was a Thursday (weekday 4 with Sun = 0).
                let today = ((now_unix / DAY + 4) % 7) as u8;
                let mut delta = (weekday + 7 - today) % 7;
                let day_start = now_unix - now_unix % DAY;
                let mut at =
                    day_start + delta as u64 * DAY + hour as u64 * 3600 + minute as u64 * 60;
                if at <= now_unix {
                    delta += 7;
                    at += 7 * DAY;
                    let _ = delta;
                }
                Some(at)
            }
        }
    }
}

pub const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

// ---------------------------------------------------------------- retention

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    /// Always keep at least this many newest snapshots (>= 1).
    pub keep_last: usize,
    /// Also keep snapshots younger than this many days, if set.
    pub keep_days: Option<u64>,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            keep_last: 7,
            keep_days: Some(30),
        }
    }
}

impl Retention {
    pub fn label(&self) -> String {
        match self.keep_days {
            Some(d) => format!("Keep last {} / {} days", self.keep_last, d),
            None => format!("Keep last {}", self.keep_last),
        }
    }

    /// Snapshot ids (oldest-first input) that may be pruned at `now`.
    /// Pure: decides, deletes nothing. The newest snapshot is never
    /// pruned, whatever the numbers say.
    pub fn prune_candidates(&self, snapshots: &[(String, u64)], now_unix: u64) -> Vec<String> {
        let keep_last = self.keep_last.max(1);
        let n = snapshots.len();
        let mut out = Vec::new();
        for (i, (id, created)) in snapshots.iter().enumerate() {
            let among_newest = n - i <= keep_last;
            let young = self
                .keep_days
                .map(|d| now_unix.saturating_sub(*created) <= d * 86_400)
                .unwrap_or(false);
            if !among_newest && !young {
                out.push(id.clone());
            }
        }
        out
    }
}

// ---------------------------------------------------------------- job model

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupJob {
    /// Stable slug used as the folder name under the destination.
    pub id: String,
    pub name: String,
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub schedule: Schedule,
    pub retention: Retention,
    pub enabled: bool,
    /// File-name patterns to skip: exact names or `*.ext` suffixes.
    pub excludes: Vec<String>,
}

impl BackupJob {
    pub fn new(name: impl Into<String>, sources: Vec<PathBuf>, destination: PathBuf) -> Self {
        let name = name.into();
        Self {
            id: slugify(&name),
            name,
            sources,
            destination,
            schedule: Schedule::Daily { hour: 2, minute: 0 },
            retention: Retention::default(),
            enabled: true,
            excludes: vec!["*.tmp".into(), ".DS_Store".into()],
        }
    }

    pub fn job_dir(&self) -> PathBuf {
        self.destination.join(&self.id)
    }
    pub fn snapshots_dir(&self) -> PathBuf {
        self.job_dir().join("snapshots")
    }

    /// Shape checks that do not touch the filesystem, plus the
    /// source/destination containment rule. Source existence is
    /// checked at scan time so a job can be edited while a drive is
    /// unplugged.
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return invalid("job name is empty");
        }
        if self.id.is_empty() || self.id != slugify(&self.id) {
            return invalid(format!("job id {:?} is not a safe slug", self.id));
        }
        if self.sources.is_empty() {
            return invalid("job has no sources");
        }
        if self.destination.as_os_str().is_empty() {
            return invalid("job has no destination");
        }
        self.schedule.validate()?;
        if self.retention.keep_last == 0 {
            return invalid("retention must keep at least 1 snapshot");
        }
        let dest = absolute_lexical(&self.destination);
        for src in &self.sources {
            let src_abs = absolute_lexical(src);
            if dest.starts_with(&src_abs) {
                return invalid(format!(
                    "destination {} is inside source {}",
                    dest.display(),
                    src_abs.display()
                ));
            }
            if src_abs.starts_with(&dest) {
                return invalid(format!(
                    "source {} is inside destination {}",
                    src_abs.display(),
                    dest.display()
                ));
            }
        }
        Ok(())
    }

    fn excluded(&self, file_name: &str) -> bool {
        self.excludes.iter().any(|pat| {
            if let Some(suffix) = pat.strip_prefix('*') {
                file_name.ends_with(suffix)
            } else {
                file_name == pat
            }
        })
    }
}

pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true; // also trims leading dashes
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Absolute path without touching the filesystem (no symlink
/// resolution): joins the cwd if needed and folds `.` / `..`
/// lexically. Good enough for the containment guard; the scan itself
/// never follows symlinks.
fn absolute_lexical(p: &Path) -> PathBuf {
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(p)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

// ---------------------------------------------------------------- manifest

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// POSIX-style path inside the snapshot, e.g.
    /// `0-documents/reports/q1.pdf`. The `N-` prefix is the source
    /// index, so two sources with the same folder name cannot clash.
    pub rel_path: String,
    pub size: u64,
    pub modified_unix: u64,
    pub sha256_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotManifest {
    pub version: u32,
    pub snapshot_id: String,
    pub job_id: String,
    pub job_name: String,
    pub created_unix: u64,
    pub parent_id: Option<String>,
    /// SHA-256 of the parent manifest's canonical text. This is a
    /// tamper-evident chain link, not a signature: rewriting a
    /// parent manifest (e.g. to bless tampered bytes, or splicing
    /// in an older snapshot) breaks the child's recorded digest.
    /// `None` on the first snapshot and on legacy manifests.
    pub parent_manifest_sha256: Option<String>,
    /// Display labels of the sources, in job order.
    pub sources: Vec<String>,
    /// Snapshot-relative paths of directories holding no backed-up
    /// file in their subtree (truly empty, or only excluded /
    /// skipped-symlink content), sorted. Nested empty directories
    /// are each listed, as is a source root that backed up no
    /// files. Directories implied by a file path are not listed.
    /// Empty for manifests written before `empty-dir` records
    /// existed: those parse exactly as before.
    pub empty_dirs: Vec<String>,
    pub files: Vec<FileEntry>,
}

impl SnapshotManifest {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
    /// SHA-256 of this manifest's canonical text form.
    pub fn digest(&self) -> String {
        hex(&foundation::crypto::sha256(self.to_text().as_bytes()))
    }
    pub fn get(&self, rel_path: &str) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.rel_path == rel_path)
    }

    /// Tab-separated text with percent-escaping: readable in any
    /// editor, diffable, and no serialization dependency.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!("crabby-backup-manifest\t{}\n", self.version));
        s.push_str(&format!("snapshot\t{}\n", escape(&self.snapshot_id)));
        s.push_str(&format!(
            "job\t{}\t{}\n",
            escape(&self.job_id),
            escape(&self.job_name)
        ));
        s.push_str(&format!("created\t{}\n", self.created_unix));
        s.push_str(&format!(
            "parent\t{}\n",
            escape(self.parent_id.as_deref().unwrap_or("-"))
        ));
        if let Some(digest) = &self.parent_manifest_sha256 {
            s.push_str(&format!("parent-manifest-sha256\t{digest}\n"));
        }
        for src in &self.sources {
            s.push_str(&format!("source\t{}\n", escape(src)));
        }
        for dir in &self.empty_dirs {
            s.push_str(&format!("empty-dir\t{}\n", escape(dir)));
        }
        for f in &self.files {
            s.push_str(&format!(
                "file\t{}\t{}\t{}\t{}\n",
                escape(&f.rel_path),
                f.size,
                f.modified_unix,
                f.sha256_hex
            ));
        }
        s
    }

    pub fn from_text(text: &str) -> Result<Self> {
        // Singleton records seen so far; a second header/snapshot/job/
        // created/parent line means a hand-edited or spliced manifest,
        // and silently taking the last one would hide that.
        let mut seen_singletons: Vec<&str> = Vec::new();
        let mut m = SnapshotManifest {
            version: 0,
            snapshot_id: String::new(),
            job_id: String::new(),
            job_name: String::new(),
            created_unix: 0,
            parent_id: None,
            parent_manifest_sha256: None,
            sources: Vec::new(),
            empty_dirs: Vec::new(),
            files: Vec::new(),
        };
        for (lineno, line) in text.lines().enumerate() {
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            let bad =
                |what: &str| BackupError::Invalid(format!("manifest line {}: {what}", lineno + 1));
            if matches!(
                parts[0],
                "crabby-backup-manifest"
                    | "snapshot"
                    | "job"
                    | "created"
                    | "parent"
                    | "parent-manifest-sha256"
            ) {
                if seen_singletons.contains(&parts[0]) {
                    return Err(bad(&format!("duplicate {} record", parts[0])));
                }
                seen_singletons.push(parts[0]);
            }
            match parts[0] {
                "crabby-backup-manifest" => {
                    m.version = parts
                        .get(1)
                        .and_then(|v| v.parse().ok())
                        .ok_or_else(|| bad("bad version"))?;
                    if m.version != MANIFEST_VERSION {
                        return Err(bad(&format!("unsupported version {}", m.version)));
                    }
                }
                "snapshot" => {
                    m.snapshot_id = unescape(parts.get(1).ok_or_else(|| bad("snapshot"))?)
                }
                "job" => {
                    m.job_id = unescape(parts.get(1).ok_or_else(|| bad("job id"))?);
                    m.job_name = unescape(parts.get(2).copied().unwrap_or(""));
                }
                "created" => {
                    m.created_unix = parts
                        .get(1)
                        .and_then(|v| v.parse().ok())
                        .ok_or_else(|| bad("bad created"))?
                }
                "parent" => {
                    let v = unescape(parts.get(1).copied().unwrap_or("-"));
                    m.parent_id = if v == "-" { None } else { Some(v) };
                }
                "parent-manifest-sha256" => {
                    let v = parts.get(1).copied().unwrap_or("");
                    if !is_sha256_hex(v) {
                        return Err(bad("parent-manifest-sha256 is not 64 hex digits"));
                    }
                    m.parent_manifest_sha256 = Some(v.to_ascii_lowercase());
                }
                "source" => m
                    .sources
                    .push(unescape(parts.get(1).ok_or_else(|| bad("source"))?)),
                "empty-dir" => {
                    if parts.len() != 2 {
                        return Err(bad("empty-dir needs exactly one rel path"));
                    }
                    let rel_path = unescape(parts[1]);
                    check_rel_path(&rel_path)?;
                    if m.empty_dirs.contains(&rel_path) {
                        return Err(bad(&format!("duplicate empty-dir record {rel_path:?}")));
                    }
                    m.empty_dirs.push(rel_path);
                }
                "file" => {
                    if parts.len() != 5 {
                        return Err(bad("file needs rel, size, mtime, sha256"));
                    }
                    let rel_path = unescape(parts[1]);
                    check_rel_path(&rel_path)?;
                    if !is_sha256_hex(parts[4]) {
                        return Err(bad("sha256 is not 64 hex digits"));
                    }
                    if m.files.iter().any(|f| f.rel_path == rel_path) {
                        return Err(bad(&format!("duplicate file record {rel_path:?}")));
                    }
                    m.files.push(FileEntry {
                        rel_path,
                        size: parts[2].parse().map_err(|_| bad("bad size"))?,
                        modified_unix: parts[3].parse().map_err(|_| bad("bad mtime"))?,
                        sha256_hex: parts[4].to_ascii_lowercase(),
                    });
                }
                other => return Err(bad(&format!("unknown record {other:?}"))),
            }
        }
        if m.version == 0 || m.snapshot_id.is_empty() || m.job_id.is_empty() {
            return invalid("manifest is missing its header");
        }
        // An empty-dir record must not contradict the file list: the
        // same path cannot be both, a directory claimed empty cannot
        // hold a recorded file, and nothing can live under a file.
        for dir in &m.empty_dirs {
            for f in &m.files {
                if f.rel_path == *dir
                    || f.rel_path.starts_with(&format!("{dir}/"))
                    || dir.starts_with(&format!("{}/", f.rel_path))
                {
                    return invalid(format!(
                        "manifest empty-dir {dir:?} contradicts file record {:?}",
                        f.rel_path
                    ));
                }
            }
        }
        m.empty_dirs.sort();
        m.files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        Ok(m)
    }
}

/// A snapshot-relative path must stay inside the snapshot: no
/// absolute paths, no `..`, no backslashes, no empty components.
pub fn check_rel_path(rel: &str) -> Result<()> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.contains(':') {
        return invalid(format!("unsafe relative path {rel:?}"));
    }
    if rel
        .split('/')
        .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return invalid(format!("unsafe relative path {rel:?}"));
    }
    Ok(())
}

/// Exactly 64 hex digits (either case; writers emit lowercase and
/// the parser normalizes). Anything else in a manifest or a
/// quarantine record is corruption or hand-editing, not a hash.
pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '\t' => out.push_str("%09"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------- hashing / scan

pub fn hash_file(path: &Path) -> Result<(u64, String)> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, hex(&hasher.finalize())))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanResult {
    /// (entry, absolute source path), sorted by rel_path.
    pub files: Vec<(FileEntry, PathBuf)>,
    /// Directories (snapshot-relative, sorted) with no backed-up
    /// file anywhere under them. A directory containing only
    /// excluded files or skipped symlinks counts: nothing of its
    /// content is in the snapshot, so restore recreates it empty
    /// rather than dropping the structure.
    pub empty_dirs: Vec<String>,
    pub skipped_symlinks: usize,
    pub skipped_excluded: usize,
}

fn modified_unix(md: &fs::Metadata) -> u64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Walk every source, hashing each regular file. Directories are
/// traversed in sorted order so scans (and manifests) are stable.
pub fn scan_sources(job: &BackupJob) -> Result<ScanResult> {
    job.validate()?;
    let mut scan = ScanResult::default();
    let mut dirs: Vec<String> = Vec::new();
    for (index, source) in job.sources.iter().enumerate() {
        let md = fs::symlink_metadata(source)
            .map_err(|e| BackupError::NotFound(format!("source {}: {e}", source.display())))?;
        let base = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "root".into());
        let prefix = format!("{index}-{base}");
        if md.file_type().is_symlink() {
            scan.skipped_symlinks += 1;
        } else if md.is_file() {
            if job.excluded(&base) {
                scan.skipped_excluded += 1;
            } else {
                push_file(&mut scan, prefix, source.clone())?;
            }
        } else if md.is_dir() {
            check_rel_path(&prefix)?;
            dirs.push(prefix.clone());
            walk_dir(job, source, &prefix, &mut scan, &mut dirs)?;
        }
    }
    scan.files.sort_by(|a, b| a.0.rel_path.cmp(&b.0.rel_path));
    dirs.sort();
    dirs.dedup();
    scan.empty_dirs = dirs
        .into_iter()
        .filter(|dir| {
            !scan
                .files
                .iter()
                .any(|(f, _)| f.rel_path.starts_with(&format!("{dir}/")))
        })
        .collect();
    Ok(scan)
}

fn walk_dir(
    job: &BackupJob,
    dir: &Path,
    prefix: &str,
    scan: &mut ScanResult,
    dirs: &mut Vec<String>,
) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            scan.skipped_symlinks += 1;
        } else if ft.is_dir() {
            let rel = format!("{prefix}/{name}");
            check_rel_path(&rel)?;
            dirs.push(rel.clone());
            walk_dir(job, &path, &rel, scan, dirs)?;
        } else if ft.is_file() {
            if job.excluded(&name) {
                scan.skipped_excluded += 1;
            } else {
                push_file(scan, format!("{prefix}/{name}"), path)?;
            }
        }
    }
    Ok(())
}

fn push_file(scan: &mut ScanResult, rel_path: String, path: PathBuf) -> Result<()> {
    check_rel_path(&rel_path)?;
    let md = fs::metadata(&path)?;
    let (size, sha256_hex) = hash_file(&path)?;
    scan.files.push((
        FileEntry {
            rel_path,
            size,
            modified_unix: modified_unix(&md),
            sha256_hex,
        },
        path,
    ));
    Ok(())
}

// ---------------------------------------------------------------- diff

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
    pub unchanged: Vec<String>,
    /// Empty directories present now that the previous snapshot
    /// did not record (a directory that lost its last file counts
    /// here, as does a newly created empty directory).
    pub added_empty_dirs: Vec<String>,
    /// Empty directories the previous snapshot recorded that are
    /// gone now — including one that gained files, which stops
    /// being empty and is implied by its file paths instead.
    pub deleted_empty_dirs: Vec<String>,
}

impl Diff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.changed.is_empty()
            && self.deleted.is_empty()
            && self.added_empty_dirs.is_empty()
            && self.deleted_empty_dirs.is_empty()
    }
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{} added, {} changed, {} deleted, {} unchanged",
            self.added.len(),
            self.changed.len(),
            self.deleted.len(),
            self.unchanged.len()
        );
        if !self.added_empty_dirs.is_empty() || !self.deleted_empty_dirs.is_empty() {
            s += &format!(
                "; empty dirs +{} -{}",
                self.added_empty_dirs.len(),
                self.deleted_empty_dirs.len()
            );
        }
        s
    }
}

/// Incremental diff of a fresh scan against the previous manifest
/// (`None` = first run, everything is "added"). Content identity is
/// the SHA-256; a touched-but-identical file is unchanged.
pub fn diff_against(previous: Option<&SnapshotManifest>, current: &[FileEntry]) -> Diff {
    // File-only view for older callers: empty directories are
    // assumed unchanged, so no directory diff is invented from
    // data the caller did not supply.
    let current_empty: Vec<String> = previous.map(|m| m.empty_dirs.clone()).unwrap_or_default();
    diff_against_with_empty_dirs(previous, current, &current_empty)
}

/// [`diff_against`] plus the empty-directory diff between the
/// previous manifest and the current scan/manifest.
pub fn diff_against_with_empty_dirs(
    previous: Option<&SnapshotManifest>,
    current: &[FileEntry],
    current_empty_dirs: &[String],
) -> Diff {
    let prev: BTreeMap<&str, &FileEntry> = previous
        .map(|m| m.files.iter().map(|f| (f.rel_path.as_str(), f)).collect())
        .unwrap_or_default();
    let mut diff = Diff::default();
    let mut seen: Vec<&str> = Vec::new();
    for f in current {
        seen.push(&f.rel_path);
        match prev.get(f.rel_path.as_str()) {
            None => diff.added.push(f.rel_path.clone()),
            Some(old) if old.sha256_hex != f.sha256_hex || old.size != f.size => {
                diff.changed.push(f.rel_path.clone())
            }
            Some(_) => diff.unchanged.push(f.rel_path.clone()),
        }
    }
    for rel in prev.keys() {
        if !seen.contains(rel) {
            diff.deleted.push((*rel).to_string());
        }
    }
    let prev_empty: Vec<&str> = previous
        .map(|m| m.empty_dirs.iter().map(|s| s.as_str()).collect())
        .unwrap_or_default();
    for dir in current_empty_dirs {
        if !prev_empty.contains(&dir.as_str()) {
            diff.added_empty_dirs.push(dir.clone());
        }
    }
    for dir in prev_empty {
        if !current_empty_dirs.iter().any(|d| d == dir) {
            diff.deleted_empty_dirs.push(dir.to_string());
        }
    }
    diff.added_empty_dirs.sort();
    diff.deleted_empty_dirs.sort();
    diff
}

// ---------------------------------------------------------------- history

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryEvent {
    BackupCompleted,
    BackupFailed,
    Verified,
    Restored,
    Pruned,
}

impl HistoryEvent {
    pub fn label(&self) -> &'static str {
        match self {
            HistoryEvent::BackupCompleted => "Backup completed",
            HistoryEvent::BackupFailed => "Backup failed",
            HistoryEvent::Verified => "Verified",
            HistoryEvent::Restored => "Restored",
            HistoryEvent::Pruned => "Pruned",
        }
    }
    fn code(&self) -> &'static str {
        match self {
            HistoryEvent::BackupCompleted => "backup",
            HistoryEvent::BackupFailed => "failed",
            HistoryEvent::Verified => "verified",
            HistoryEvent::Restored => "restored",
            HistoryEvent::Pruned => "pruned",
        }
    }
    fn from_code(s: &str) -> Option<Self> {
        Some(match s {
            "backup" => HistoryEvent::BackupCompleted,
            "failed" => HistoryEvent::BackupFailed,
            "verified" => HistoryEvent::Verified,
            "restored" => HistoryEvent::Restored,
            "pruned" => HistoryEvent::Pruned,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub unix: u64,
    pub job_id: String,
    pub event: HistoryEvent,
    pub snapshot_id: String,
    pub files: usize,
    pub bytes: u64,
    pub message: String,
}

impl HistoryEntry {
    fn to_line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            self.unix,
            escape(&self.job_id),
            self.event.code(),
            escape(&self.snapshot_id),
            self.files,
            self.bytes,
            escape(&self.message)
        )
    }
    fn from_line(line: &str) -> Option<Self> {
        let p: Vec<&str> = line.split('\t').collect();
        if p.len() != 7 {
            return None;
        }
        Some(Self {
            unix: p[0].parse().ok()?,
            job_id: unescape(p[1]),
            event: HistoryEvent::from_code(p[2])?,
            snapshot_id: unescape(p[3]),
            files: p[4].parse().ok()?,
            bytes: p[5].parse().ok()?,
            message: unescape(p[6]),
        })
    }
}

pub fn append_history(job_dir: &Path, entry: &HistoryEntry) -> Result<()> {
    fs::create_dir_all(job_dir)?;
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(job_dir.join(HISTORY_NAME))?;
    f.write_all(entry.to_line().as_bytes())?;
    Ok(())
}

/// Oldest first. Malformed lines are skipped, never fatal: a history
/// log must not be able to brick the app.
pub fn load_history(job_dir: &Path) -> Vec<HistoryEntry> {
    let Ok(text) = fs::read_to_string(job_dir.join(HISTORY_NAME)) else {
        return Vec::new();
    };
    text.lines().filter_map(HistoryEntry::from_line).collect()
}

// ---------------------------------------------------------------- snapshots on disk

#[derive(Clone, Debug)]
pub struct SnapshotInfo {
    pub id: String,
    pub dir: PathBuf,
    pub manifest: SnapshotManifest,
}

/// All complete snapshots for a job, oldest first. `.partial-`
/// directories and folders without a parseable manifest are ignored.
pub fn list_snapshots(job: &BackupJob) -> Vec<SnapshotInfo> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(job.snapshots_dir()) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let dir = entry.path();
        // A symlinked "snapshot" is never listed (and so never
        // pruned or hard-linked from): retention must only ever
        // remove real directories inside snapshots/.
        if fs::symlink_metadata(&dir)
            .map(|m| m.file_type().is_symlink() || !m.is_dir())
            .unwrap_or(true)
        {
            continue;
        }
        if let Ok(text) = fs::read_to_string(dir.join(MANIFEST_NAME)) {
            if let Ok(manifest) = SnapshotManifest::from_text(&text) {
                out.push(SnapshotInfo {
                    id: manifest.snapshot_id.clone(),
                    dir,
                    manifest,
                });
            }
        }
    }
    out.sort_by_key(|s| (s.manifest.created_unix, s.id.clone()));
    out
}

pub fn snapshot_id_for(created_unix: u64) -> String {
    // Sortable, human-readable, UTC: 20261215-143000
    let (y, mo, d, h, mi, s) = civil_from_unix(created_unix);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

#[derive(Clone, Debug)]
pub struct RunReport {
    pub snapshot_id: String,
    pub snapshot_dir: PathBuf,
    pub manifest: SnapshotManifest,
    pub diff: Diff,
    /// Files actually copied (added + changed, plus any unchanged
    /// file whose hard-link failed and had to be copied).
    pub copied_files: usize,
    pub copied_bytes: u64,
    pub hardlinked_files: usize,
    /// Empty directories recorded in the manifest (and created
    /// under `files/`), nested ones included.
    pub empty_dirs: usize,
    pub skipped_symlinks: usize,
    pub skipped_excluded: usize,
}

/// Run one backup now. Creates a new snapshot even if nothing
/// changed (the manifest is the record that the sources were checked
/// and matched), hard-linking every unchanged file.
pub fn run_backup(job: &BackupJob, now_unix: u64) -> Result<RunReport> {
    job.validate()?;
    if !job.enabled {
        return invalid(format!("job {:?} is disabled", job.name));
    }
    let scan = scan_sources(job)?;
    let previous = list_snapshots(job).into_iter().last();
    let current: Vec<FileEntry> = scan.files.iter().map(|(f, _)| f.clone()).collect();
    let diff = diff_against_with_empty_dirs(
        previous.as_ref().map(|p| &p.manifest),
        &current,
        &scan.empty_dirs,
    );

    // Unique snapshot id even for two runs in the same second.
    let base_id = snapshot_id_for(now_unix);
    let snapshots_dir = job.snapshots_dir();
    fs::create_dir_all(&snapshots_dir)?;
    let mut snapshot_id = base_id.clone();
    let mut n = 2;
    while snapshots_dir.join(&snapshot_id).exists() {
        snapshot_id = format!("{base_id}-{n}");
        n += 1;
    }
    let partial = snapshots_dir.join(format!(".partial-{snapshot_id}"));
    if partial.exists() {
        return invalid(format!(
            "leftover partial snapshot {} - remove it to retry",
            partial.display()
        ));
    }
    let files_root = partial.join("files");
    fs::create_dir_all(&files_root)?;

    let unchanged: Vec<&str> = diff.unchanged.iter().map(|s| s.as_str()).collect();
    let (mut copied_files, mut copied_bytes, mut hardlinked_files) = (0usize, 0u64, 0usize);
    let build = |copied_files: &mut usize,
                 copied_bytes: &mut u64,
                 hardlinked_files: &mut usize|
     -> Result<()> {
        for dir in &scan.empty_dirs {
            fs::create_dir_all(files_root.join(dir))?;
        }
        for (entry, src) in &scan.files {
            let dest = files_root.join(&entry.rel_path);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let linked = if unchanged.contains(&entry.rel_path.as_str()) {
                previous
                    .as_ref()
                    .map(|p| {
                        fs::hard_link(p.dir.join("files").join(&entry.rel_path), &dest).is_ok()
                    })
                    .unwrap_or(false)
            } else {
                false
            };
            if linked {
                *hardlinked_files += 1;
            } else {
                fs::copy(src, &dest)?;
                *copied_files += 1;
                *copied_bytes += entry.size;
            }
        }
        Ok(())
    };
    if let Err(e) = build(&mut copied_files, &mut copied_bytes, &mut hardlinked_files) {
        // Best-effort cleanup of the partial we just created.
        let _ = fs::remove_dir_all(&partial);
        let _ = append_history(
            &job.job_dir(),
            &HistoryEntry {
                unix: now_unix,
                job_id: job.id.clone(),
                event: HistoryEvent::BackupFailed,
                snapshot_id: snapshot_id.clone(),
                files: 0,
                bytes: 0,
                message: e.to_string(),
            },
        );
        return Err(e);
    }

    let manifest = SnapshotManifest {
        version: MANIFEST_VERSION,
        snapshot_id: snapshot_id.clone(),
        job_id: job.id.clone(),
        job_name: job.name.clone(),
        created_unix: now_unix,
        parent_id: previous.as_ref().map(|p| p.id.clone()),
        parent_manifest_sha256: previous.as_ref().map(|p| p.manifest.digest()),
        sources: job
            .sources
            .iter()
            .map(|s| s.display().to_string())
            .collect(),
        empty_dirs: scan.empty_dirs.clone(),
        files: current,
    };
    fs::write(partial.join(MANIFEST_NAME), manifest.to_text())?;
    let snapshot_dir = snapshots_dir.join(&snapshot_id);
    fs::rename(&partial, &snapshot_dir)?;

    append_history(
        &job.job_dir(),
        &HistoryEntry {
            unix: now_unix,
            job_id: job.id.clone(),
            event: HistoryEvent::BackupCompleted,
            snapshot_id: snapshot_id.clone(),
            files: manifest.files.len(),
            bytes: manifest.total_bytes(),
            message: diff.summary(),
        },
    )?;

    Ok(RunReport {
        snapshot_id,
        snapshot_dir,
        manifest,
        diff,
        copied_files,
        copied_bytes,
        hardlinked_files,
        empty_dirs: scan.empty_dirs.len(),
        skipped_symlinks: scan.skipped_symlinks,
        skipped_excluded: scan.skipped_excluded,
    })
}

// ---------------------------------------------------------------- verify

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyReport {
    pub snapshot_id: String,
    pub checked: usize,
    pub ok: usize,
    pub missing: Vec<String>,
    pub corrupt: Vec<String>,
    /// Files (or symlinks) present under `files/` that the manifest
    /// does not list. A snapshot is supposed to be immutable and
    /// exactly its manifest, so unlisted content is tampering, a
    /// half-finished manual edit, or disk-level confusion — never
    /// silently ignored, and never auto-deleted by verification.
    pub extra: Vec<String>,
    /// Manifest `empty-dir` records checked / found present as
    /// real directories under `files/`.
    pub empty_dirs_checked: usize,
    pub empty_dirs_ok: usize,
    /// Recorded empty directories absent from `files/`.
    pub missing_empty_dirs: Vec<String>,
    /// Directories under `files/` that are neither recorded
    /// empty directories nor ancestors of a recorded file or
    /// empty directory. Same tamper signal as `extra` files;
    /// never auto-deleted by verification.
    pub extra_empty_dirs: Vec<String>,
}

impl VerifyReport {
    pub fn is_healthy(&self) -> bool {
        self.missing.is_empty()
            && self.corrupt.is_empty()
            && self.extra.is_empty()
            && self.missing_empty_dirs.is_empty()
            && self.extra_empty_dirs.is_empty()
    }
    pub fn summary(&self) -> String {
        if self.is_healthy() {
            if self.empty_dirs_checked > 0 {
                format!(
                    "{} files verified OK, {} empty directories OK",
                    self.ok, self.empty_dirs_ok
                )
            } else {
                format!("{} files verified OK", self.ok)
            }
        } else {
            format!(
                "{} ok, {} missing, {} corrupt, {} unlisted, {} empty dirs missing, {} empty dirs unlisted",
                self.ok,
                self.missing.len(),
                self.corrupt.len(),
                self.extra.len(),
                self.missing_empty_dirs.len(),
                self.extra_empty_dirs.len()
            )
        }
    }
}

/// Re-hash every file in a snapshot and compare with its manifest,
/// and walk `files/` for content the manifest does not list.
pub fn verify_snapshot(snapshot_dir: &Path) -> Result<VerifyReport> {
    let text = fs::read_to_string(snapshot_dir.join(MANIFEST_NAME)).map_err(|e| {
        BackupError::NotFound(format!("manifest in {}: {e}", snapshot_dir.display()))
    })?;
    let manifest = SnapshotManifest::from_text(&text)?;
    let mut report = VerifyReport {
        snapshot_id: manifest.snapshot_id.clone(),
        ..Default::default()
    };
    for f in &manifest.files {
        report.checked += 1;
        let path = snapshot_dir.join("files").join(&f.rel_path);
        if fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            report.corrupt.push(f.rel_path.clone());
            continue;
        }
        match hash_file(&path) {
            Ok((size, hash)) if size == f.size && hash == f.sha256_hex => report.ok += 1,
            Ok(_) => report.corrupt.push(f.rel_path.clone()),
            Err(BackupError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
                report.missing.push(f.rel_path.clone())
            }
            Err(_) => report.corrupt.push(f.rel_path.clone()),
        }
    }
    for dir in &manifest.empty_dirs {
        report.empty_dirs_checked += 1;
        let path = snapshot_dir.join("files").join(dir);
        match fs::symlink_metadata(&path) {
            Ok(md) if md.is_dir() && !md.file_type().is_symlink() => report.empty_dirs_ok += 1,
            // Present but a file/symlink where a directory belongs:
            // corrupt, like a symlinked file record.
            Ok(_) => report.corrupt.push(dir.clone()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                report.missing_empty_dirs.push(dir.clone())
            }
            Err(_) => report.corrupt.push(dir.clone()),
        }
    }
    let listed: std::collections::BTreeSet<&str> =
        manifest.files.iter().map(|f| f.rel_path.as_str()).collect();
    let mut on_disk = Vec::new();
    let mut dirs_on_disk = Vec::new();
    collect_snapshot_files(
        &snapshot_dir.join("files"),
        "",
        &mut on_disk,
        &mut dirs_on_disk,
        &mut report,
    );
    on_disk.sort();
    report.extra = on_disk
        .into_iter()
        .filter(|rel| !listed.contains(rel.as_str()))
        .collect();
    // A directory on disk is expected when it is a recorded empty
    // directory or an ancestor of a recorded file / empty dir.
    // Anything else (an unrecorded empty folder, or the husk of a
    // deleted file's folder) is unlisted content. For a legacy
    // manifest with no empty-dir records this reduces to exactly
    // the file ancestors an old snapshot would contain.
    let expected_dir = |dir: &str| {
        manifest.empty_dirs.iter().any(|d| d == dir)
            || manifest
                .files
                .iter()
                .any(|f| f.rel_path.starts_with(&format!("{dir}/")))
            || manifest
                .empty_dirs
                .iter()
                .any(|d| d.starts_with(&format!("{dir}/")))
    };
    dirs_on_disk.sort();
    report.extra_empty_dirs = dirs_on_disk
        .into_iter()
        .filter(|dir| !expected_dir(dir))
        .collect();
    Ok(report)
}

/// Recursive listing of `files/` as POSIX rel-paths. Symlinks are
/// reported as entries and never followed; an unreadable directory
/// is recorded as corrupt (its contents cannot be vouched for)
/// rather than silently skipped.
fn collect_snapshot_files(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<String>,
    dirs_out: &mut Vec<String>,
    report: &mut VerifyReport,
) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound && prefix.is_empty() => return,
        Err(_) => {
            if !prefix.is_empty() {
                report.corrupt.push(prefix.to_string());
            }
            return;
        }
    };
    let mut names: Vec<_> = entries.flatten().collect();
    names.sort_by_key(|e| e.file_name());
    for entry in names {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        match fs::symlink_metadata(entry.path()) {
            Ok(md) if md.is_dir() && !md.file_type().is_symlink() => {
                dirs_out.push(rel.clone());
                collect_snapshot_files(&entry.path(), &rel, out, dirs_out, report)
            }
            Ok(_) => out.push(rel),
            Err(_) => report.corrupt.push(rel),
        }
    }
}

// ---------------------------------------------------------------- restore

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictPolicy {
    /// Replace existing target files.
    Overwrite,
    /// Leave existing target files alone.
    SkipExisting,
    /// Write beside the existing file as `name.restored`, then
    /// `name.restored-2`, ...
    KeepBoth,
    /// Refuse the whole restore if anything would be overwritten.
    FailOnConflict,
}

impl ConflictPolicy {
    pub fn label(&self) -> &'static str {
        match self {
            ConflictPolicy::Overwrite => "Overwrite existing",
            ConflictPolicy::SkipExisting => "Skip existing",
            ConflictPolicy::KeepBoth => "Keep both (rename)",
            ConflictPolicy::FailOnConflict => "Fail on conflict",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreActionKind {
    Copy,
    Overwrite,
    Skip,
    Rename,
    Fail,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreAction {
    pub rel_path: String,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub kind: RestoreActionKind,
    pub size: u64,
}

/// What restore does about one recorded empty directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreDirActionKind {
    /// Nothing there yet: create the directory.
    Create,
    /// A real directory already sits there: nothing to do (its
    /// contents, if any, are left alone; restore never deletes).
    Skip,
    /// A file or symlink blocks the path (or an ancestor is a
    /// file/symlink). Creating the directory would mean deleting
    /// or following that, which restore never does, so this is a
    /// hard conflict under every policy, Overwrite included.
    Fail,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreDirAction {
    pub rel_path: String,
    pub destination: PathBuf,
    pub kind: RestoreDirActionKind,
}

#[derive(Clone, Debug)]
pub struct RestorePlan {
    pub snapshot_id: String,
    pub target_root: PathBuf,
    pub policy: ConflictPolicy,
    pub actions: Vec<RestoreAction>,
    /// Recorded empty directories, parents before children.
    /// Empty for legacy snapshots without `empty-dir` records.
    pub empty_dirs: Vec<RestoreDirAction>,
}

impl RestorePlan {
    pub fn conflicts(&self) -> usize {
        self.actions
            .iter()
            .filter(|a| a.kind != RestoreActionKind::Copy)
            .count()
            + self
                .empty_dirs
                .iter()
                .filter(|d| d.kind == RestoreDirActionKind::Fail)
                .count()
    }
    pub fn writable_bytes(&self) -> u64 {
        self.actions
            .iter()
            .filter(|a| {
                matches!(
                    a.kind,
                    RestoreActionKind::Copy
                        | RestoreActionKind::Overwrite
                        | RestoreActionKind::Rename
                )
            })
            .map(|a| a.size)
            .sum()
    }
    pub fn summary(&self) -> String {
        let count = |k: RestoreActionKind| self.actions.iter().filter(|a| a.kind == k).count();
        let mut s = format!(
            "{} to copy, {} to overwrite, {} renamed, {} skipped, {} conflicts",
            count(RestoreActionKind::Copy),
            count(RestoreActionKind::Overwrite),
            count(RestoreActionKind::Rename),
            count(RestoreActionKind::Skip),
            count(RestoreActionKind::Fail)
        );
        if !self.empty_dirs.is_empty() {
            let dirs =
                |k: RestoreDirActionKind| self.empty_dirs.iter().filter(|d| d.kind == k).count();
            s += &format!(
                "; empty directories: {} to create, {} already present, {} blocked",
                dirs(RestoreDirActionKind::Create),
                dirs(RestoreDirActionKind::Skip),
                dirs(RestoreDirActionKind::Fail)
            );
        }
        s
    }
}

/// Classify every snapshot file against `target_root` without
/// writing anything. An existing target file with identical content
/// (same hash) is a `Skip` under every policy - there is nothing to
/// restore.
pub fn plan_restore(
    snapshot_dir: &Path,
    target_root: &Path,
    policy: ConflictPolicy,
) -> Result<RestorePlan> {
    let text = fs::read_to_string(snapshot_dir.join(MANIFEST_NAME)).map_err(|e| {
        BackupError::NotFound(format!("manifest in {}: {e}", snapshot_dir.display()))
    })?;
    let manifest = SnapshotManifest::from_text(&text)?;
    let mut actions = Vec::new();
    for f in &manifest.files {
        check_rel_path(&f.rel_path)?;
        let source = snapshot_dir.join("files").join(&f.rel_path);
        let mut destination = target_root.join(&f.rel_path);
        // A symlink at (or above) the destination would redirect
        // the restore write outside target_root. That is a hard
        // conflict under every policy, including Overwrite.
        let kind = if restore_path_has_symlink(target_root, &destination) {
            RestoreActionKind::Fail
        } else if !destination.exists() {
            RestoreActionKind::Copy
        } else if hash_file(&destination)
            .map(|(size, hash)| size == f.size && hash == f.sha256_hex)
            .unwrap_or(false)
        {
            RestoreActionKind::Skip
        } else {
            match policy {
                ConflictPolicy::Overwrite => RestoreActionKind::Overwrite,
                ConflictPolicy::SkipExisting => RestoreActionKind::Skip,
                ConflictPolicy::FailOnConflict => RestoreActionKind::Fail,
                ConflictPolicy::KeepBoth => {
                    destination = keep_both_name(&destination);
                    RestoreActionKind::Rename
                }
            }
        };
        actions.push(RestoreAction {
            rel_path: f.rel_path.clone(),
            source,
            destination,
            kind,
            size: f.size,
        });
    }
    // Empty directories: create what is missing, skip a directory
    // that is already there, and fail (every policy) when a file
    // or symlink blocks the path or an ancestor — restore never
    // deletes and never follows a symlink to make room.
    let mut empty_dirs = Vec::new();
    for dir in &manifest.empty_dirs {
        check_rel_path(dir)?;
        let destination = target_root.join(dir);
        let kind = if restore_path_has_symlink(target_root, &destination)
            || restore_ancestor_is_file(target_root, &destination)
        {
            RestoreDirActionKind::Fail
        } else {
            match fs::symlink_metadata(&destination) {
                Err(_) => RestoreDirActionKind::Create,
                Ok(md) if md.is_dir() => RestoreDirActionKind::Skip,
                Ok(_) => RestoreDirActionKind::Fail,
            }
        };
        empty_dirs.push(RestoreDirAction {
            rel_path: dir.clone(),
            destination,
            kind,
        });
    }
    Ok(RestorePlan {
        snapshot_id: manifest.snapshot_id,
        target_root: target_root.to_path_buf(),
        policy,
        actions,
        empty_dirs,
    })
}

/// True if an existing ancestor of `destination` below
/// `target_root` (not the final component) is a regular file, so
/// nothing can be created under it without deleting that file.
fn restore_ancestor_is_file(target_root: &Path, destination: &Path) -> bool {
    let Ok(rel) = destination.strip_prefix(target_root) else {
        return true;
    };
    let comps: Vec<_> = rel.components().collect();
    let mut cur = target_root.to_path_buf();
    for comp in comps.iter().take(comps.len().saturating_sub(1)) {
        cur.push(comp);
        match fs::symlink_metadata(&cur) {
            Ok(md) if !md.is_dir() => return true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    false
}

fn keep_both_name(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let first = parent.join(format!("{name}.restored"));
    if !first.exists() {
        return first;
    }
    for n in 2.. {
        let cand = parent.join(format!("{name}.restored-{n}"));
        if !cand.exists() {
            return cand;
        }
    }
    unreachable!()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub copied: usize,
    pub overwritten: usize,
    pub renamed: usize,
    pub skipped: usize,
    pub bytes: u64,
    /// Recorded empty directories created / already present.
    pub empty_dirs_created: usize,
    pub empty_dirs_skipped: usize,
}

/// True if any existing component of `destination` below
/// `target_root` (including the final component) is a symlink.
/// The root itself may be a user-chosen symlink; links *inside*
/// it are what would redirect a write elsewhere.
fn restore_path_has_symlink(target_root: &Path, destination: &Path) -> bool {
    let Ok(rel) = destination.strip_prefix(target_root) else {
        return true; // outside the root counts as unsafe
    };
    let mut cur = target_root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return true;
                }
            }
            Err(_) => break,
        }
    }
    false
}

/// Execute a plan. Refuses (writing nothing) if the plan contains a
/// `Fail` file or empty-directory action, if any action's destination is not the one
/// `plan_restore` would have produced under `plan.target_root`
/// (plans are plain data and must not become an arbitrary
/// copy-anywhere primitive), if a destination chain contains a
/// symlink, if a source is missing/not a regular file/is a
/// symlink, or if the target changed since planning (a `Copy` /
/// `Rename` destination that now exists, an `Overwrite` target
/// that vanished). All checks run before the first write.
/// Never deletes; overwriting is a plain file copy.
pub fn execute_restore(plan: &RestorePlan) -> Result<RestoreReport> {
    let failed_files = plan
        .actions
        .iter()
        .filter(|a| a.kind == RestoreActionKind::Fail)
        .count();
    let failed_dirs = plan
        .empty_dirs
        .iter()
        .filter(|d| d.kind == RestoreDirActionKind::Fail)
        .count();
    if failed_files + failed_dirs > 0 {
        return invalid(format!(
            "restore refused: {} file(s) and {} empty director{} would conflict under {:?}",
            failed_files,
            failed_dirs,
            if failed_dirs == 1 { "y" } else { "ies" },
            plan.policy
        ));
    }
    // Preflight every action before writing anything.
    for a in &plan.actions {
        if a.kind == RestoreActionKind::Skip {
            continue;
        }
        check_rel_path(&a.rel_path)?;
        let expected = plan.target_root.join(&a.rel_path);
        let dest_ok = if a.kind == RestoreActionKind::Rename {
            // Keep-both: same directory, `name.restored[-n]` name.
            let orig = expected
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            a.destination.parent() == expected.parent()
                && a.destination
                    .file_name()
                    .map(|n| {
                        let n = n.to_string_lossy();
                        n == format!("{orig}.restored")
                            || n.strip_prefix(&format!("{orig}.restored-"))
                                .map(|rest| {
                                    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
                                })
                                .unwrap_or(false)
                    })
                    .unwrap_or(false)
        } else {
            a.destination == expected
        };
        if !dest_ok {
            return invalid(format!(
                "restore refused: destination {} is not under target {} for {:?}",
                a.destination.display(),
                plan.target_root.display(),
                a.rel_path
            ));
        }
        if restore_path_has_symlink(&plan.target_root, &a.destination) {
            return invalid(format!(
                "restore refused: {} is or passes through a symlink",
                a.destination.display()
            ));
        }
        match fs::symlink_metadata(&a.source) {
            Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {}
            _ => {
                return invalid(format!(
                    "restore refused: source {} is missing or not a regular file",
                    a.source.display()
                ))
            }
        }
        let dest_exists = fs::symlink_metadata(&a.destination).is_ok();
        match a.kind {
            RestoreActionKind::Copy | RestoreActionKind::Rename if dest_exists => {
                return invalid(format!(
                    "restore refused: {} appeared since planning; re-plan",
                    a.destination.display()
                ))
            }
            RestoreActionKind::Overwrite if !dest_exists => {
                return invalid(format!(
                    "restore refused: {} vanished since planning; re-plan",
                    a.destination.display()
                ))
            }
            _ => {}
        }
    }
    // Preflight empty directories the same way: destinations must
    // be exactly target_root/<rel>, no symlink/file may block the
    // path, and the target must not have changed since planning.
    for (i, d) in plan.empty_dirs.iter().enumerate() {
        check_rel_path(&d.rel_path)?;
        if d.destination != plan.target_root.join(&d.rel_path) {
            return invalid(format!(
                "restore refused: empty-directory destination {} is not under target {} for {:?}",
                d.destination.display(),
                plan.target_root.display(),
                d.rel_path
            ));
        }
        if plan.empty_dirs[..i]
            .iter()
            .any(|o| o.rel_path == d.rel_path)
            || plan.actions.iter().any(|a| a.rel_path == d.rel_path)
        {
            return invalid(format!(
                "restore refused: duplicate or file-conflicting empty directory {:?}",
                d.rel_path
            ));
        }
        if restore_path_has_symlink(&plan.target_root, &d.destination)
            || restore_ancestor_is_file(&plan.target_root, &d.destination)
        {
            return invalid(format!(
                "restore refused: {} is or passes through a symlink or file",
                d.destination.display()
            ));
        }
        match (d.kind, fs::symlink_metadata(&d.destination)) {
            (RestoreDirActionKind::Create, Ok(_)) => {
                return invalid(format!(
                    "restore refused: {} appeared since planning; re-plan",
                    d.destination.display()
                ))
            }
            (RestoreDirActionKind::Skip, Ok(md)) if md.is_dir() => {}
            (RestoreDirActionKind::Skip, _) => {
                return invalid(format!(
                    "restore refused: {} changed since planning; re-plan",
                    d.destination.display()
                ))
            }
            _ => {}
        }
    }
    let mut report = RestoreReport::default();
    // Directories first (parents sort before children), then files.
    for d in &plan.empty_dirs {
        match d.kind {
            RestoreDirActionKind::Create => {
                fs::create_dir_all(&d.destination)?;
                report.empty_dirs_created += 1;
            }
            RestoreDirActionKind::Skip => report.empty_dirs_skipped += 1,
            RestoreDirActionKind::Fail => unreachable!("checked above"),
        }
    }
    for a in &plan.actions {
        match a.kind {
            RestoreActionKind::Skip => report.skipped += 1,
            RestoreActionKind::Fail => unreachable!("checked above"),
            kind => {
                if let Some(parent) = a.destination.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&a.source, &a.destination)?;
                report.bytes += a.size;
                match kind {
                    RestoreActionKind::Copy => report.copied += 1,
                    RestoreActionKind::Overwrite => report.overwritten += 1,
                    RestoreActionKind::Rename => report.renamed += 1,
                    _ => unreachable!(),
                }
            }
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------- retention apply

/// Remove prune candidates for a job. Only directories directly
/// under this job's `snapshots/` folder with a parseable manifest
/// are ever removed, and the newest snapshot is always kept.
/// Returns the removed snapshot ids.
pub fn apply_retention(job: &BackupJob, now_unix: u64) -> Result<Vec<String>> {
    let snapshots = list_snapshots(job);
    let pairs: Vec<(String, u64)> = snapshots
        .iter()
        .map(|s| (s.id.clone(), s.manifest.created_unix))
        .collect();
    let candidates = job.retention.prune_candidates(&pairs, now_unix);
    let mut removed = Vec::new();
    for snap in &snapshots {
        if !candidates.contains(&snap.id) {
            continue;
        }
        // Paranoia: the dir must be a direct child of snapshots_dir.
        if snap.dir.parent() != Some(job.snapshots_dir().as_path()) {
            continue;
        }
        if fs::symlink_metadata(&snap.dir)
            .map(|m| m.file_type().is_symlink() || !m.is_dir())
            .unwrap_or(true)
        {
            continue;
        }
        fs::remove_dir_all(&snap.dir)?;
        removed.push(snap.id.clone());
    }
    if !removed.is_empty() {
        append_history(
            &job.job_dir(),
            &HistoryEntry {
                unix: now_unix,
                job_id: job.id.clone(),
                event: HistoryEvent::Pruned,
                snapshot_id: removed.join(","),
                files: removed.len(),
                bytes: 0,
                message: format!("retention: {}", job.retention.label()),
            },
        )?;
    }
    Ok(removed)
}

// ---------------------------------------------------------------- formatting / demo

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

/// (year, month, day, hour, minute, second) in UTC. Howard Hinnant's
/// civil-from-days algorithm; no date dependency.
pub fn civil_from_unix(unix: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (
        if m <= 2 { y + 1 } else { y },
        m,
        d,
        (secs / 3600) as u32,
        ((secs % 3600) / 60) as u32,
        (secs % 60) as u32,
    )
}

pub fn format_unix(unix: u64) -> String {
    let (y, mo, d, h, mi, _) = civil_from_unix(unix);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02} UTC")
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Sample jobs/history for the GUI and screenshots. Clearly demo
/// data: the paths are illustrative and nothing here is read from or
/// written to disk until the user runs the demo backup, which works
/// in a temp folder (see `main.rs`).
pub struct DemoJob {
    pub job: BackupJob,
    pub last_snapshot: &'static str,
    pub last_run: &'static str,
    pub files: usize,
    pub size_bytes: u64,
    pub status: &'static str,
    pub diff: Diff,
}

pub fn demo_jobs() -> Vec<DemoJob> {
    let mut documents = BackupJob::new(
        "Documents",
        vec![
            PathBuf::from("~/Documents"),
            PathBuf::from("~/Desktop/notes"),
        ],
        PathBuf::from("/media/backup-drive/crabby"),
    );
    documents.schedule = Schedule::Daily { hour: 2, minute: 0 };
    let mut photos = BackupJob::new(
        "Photos",
        vec![PathBuf::from("~/Pictures")],
        PathBuf::from("/media/backup-drive/crabby"),
    );
    photos.schedule = Schedule::Weekly {
        weekday: 0,
        hour: 3,
        minute: 30,
    };
    photos.retention = Retention {
        keep_last: 12,
        keep_days: Some(90),
    };
    let mut projects = BackupJob::new(
        "Projects",
        vec![PathBuf::from("~/workspace")],
        PathBuf::from("~/backups/crabby"),
    );
    projects.schedule = Schedule::Hourly;
    projects.excludes = vec!["*.tmp".into(), "target".into()];
    vec![
        DemoJob {
            job: documents,
            last_snapshot: "20261215-020000",
            last_run: "Today 02:00 UTC",
            files: 1_284,
            size_bytes: 842 * 1024 * 1024,
            status: "Verified OK",
            diff: Diff {
                added: vec!["a".into(); 12],
                changed: vec!["c".into(); 5],
                deleted: vec!["d".into(); 2],
                unchanged: vec!["u".into(); 1_265],
                ..Default::default()
            },
        },
        DemoJob {
            job: photos,
            last_snapshot: "20261213-033000",
            last_run: "Sun 03:30 UTC",
            files: 8_431,
            size_bytes: 24 * 1024 * 1024 * 1024,
            status: "Verified OK",
            diff: Diff {
                added: vec!["a".into(); 96],
                changed: vec!["c".into(); 3],
                deleted: vec![],
                unchanged: vec!["u".into(); 8_332],
                ..Default::default()
            },
        },
        DemoJob {
            job: projects,
            last_snapshot: "20261215-160000",
            last_run: "16:00 UTC",
            files: 3_902,
            size_bytes: 1_150 * 1024 * 1024,
            status: "Due soon",
            diff: Diff {
                added: vec!["a".into(); 41],
                changed: vec!["c".into(); 118],
                deleted: vec!["d".into(); 9],
                unchanged: vec!["u".into(); 3_734],
                ..Default::default()
            },
        },
    ]
}

pub fn demo_history() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "2026-12-15 16:00",
            "Projects",
            "Backup completed - 41 added, 118 changed",
        ),
        (
            "2026-12-15 02:00",
            "Documents",
            "Backup completed - 12 added, 5 changed, 2 deleted",
        ),
        ("2026-12-15 02:01", "Documents", "Verified - 1,284 files OK"),
        (
            "2026-12-13 03:30",
            "Photos",
            "Backup completed - 96 added, 3 changed",
        ),
        (
            "2026-12-12 02:00",
            "Documents",
            "Pruned 1 snapshot (keep last 7 / 30 days)",
        ),
        (
            "2026-12-11 02:00",
            "Documents",
            "Backup completed - 8 added, 21 changed, 0 deleted",
        ),
    ]
}

// ---------------------------------------------------------------- CLI + PNG

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    Light,
    Dark,
    Glass,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub theme: Option<ThemeChoice>,
    pub render: Option<String>,
    pub once: bool,
    pub help: bool,
    /// `--daemon-once <jobs-file>`: run due jobs once, exit.
    pub daemon_once: Option<String>,
    /// `--skip-missed`: overdue jobs wait for next occurrence.
    pub skip_missed: bool,
    /// `--jobs <path>`: jobs file for the GUI / `--once`
    /// (default: [`default_jobs_path`]).
    pub jobs: Option<String>,
    /// `--add-job <name>`: create a job in the jobs file and exit.
    pub add_job: Option<String>,
    /// `--source <path>` (repeatable, with `--add-job`).
    pub sources: Vec<String>,
    /// `--destination <path>` (with `--add-job`).
    pub destination: Option<String>,
    /// `--run-job <id>`: back up one job from the jobs file now.
    pub run_job: Option<String>,
}

pub fn parse_theme(s: &str) -> Option<ThemeChoice> {
    match s.to_ascii_lowercase().as_str() {
        "light" => Some(ThemeChoice::Light),
        "dark" => Some(ThemeChoice::Dark),
        "glass" => Some(ThemeChoice::Glass),
        _ => None,
    }
}

pub fn parse_args<I: Iterator<Item = String>>(mut it: I) -> Result<Args> {
    let mut a = Args::default();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--help" | "-h" => a.help = true,
            "--once" => a.once = true,
            "--skip-missed" => a.skip_missed = true,
            "--jobs" => {
                a.jobs =
                    Some(it.next().ok_or_else(|| {
                        BackupError::Invalid("--jobs needs a jobs file path".into())
                    })?);
            }
            "--add-job" => {
                a.add_job =
                    Some(it.next().ok_or_else(|| {
                        BackupError::Invalid("--add-job needs a job name".into())
                    })?);
            }
            "--source" => {
                a.sources.push(
                    it.next()
                        .ok_or_else(|| BackupError::Invalid("--source needs a path".into()))?,
                );
            }
            "--run-job" => {
                a.run_job = Some(
                    it.next()
                        .ok_or_else(|| BackupError::Invalid("--run-job needs a job id".into()))?,
                );
            }
            "--destination" => {
                a.destination =
                    Some(it.next().ok_or_else(|| {
                        BackupError::Invalid("--destination needs a path".into())
                    })?);
            }
            "--daemon-once" => {
                a.daemon_once = Some(it.next().ok_or_else(|| {
                    BackupError::Invalid("--daemon-once needs a jobs file path".into())
                })?);
            }
            "--theme" => {
                let v = it
                    .next()
                    .ok_or_else(|| BackupError::Invalid("--theme needs light|dark|glass".into()))?;
                a.theme = Some(
                    parse_theme(&v)
                        .ok_or_else(|| BackupError::Invalid(format!("unknown theme {v:?}")))?,
                );
            }
            "--render" => {
                a.render =
                    Some(it.next().ok_or_else(|| {
                        BackupError::Invalid("--render needs a .png path".into())
                    })?);
            }
            other if other.starts_with("--theme=") => {
                let v = &other["--theme=".len()..];
                a.theme = Some(
                    parse_theme(v)
                        .ok_or_else(|| BackupError::Invalid(format!("unknown theme {v:?}")))?,
                );
            }
            other if other.starts_with("--render=") => {
                a.render = Some(other["--render=".len()..].to_string());
            }
            other => {
                return invalid(format!("unknown argument {other:?} (try --help)"));
            }
        }
    }
    Ok(a)
}

pub const HELP: &str = "\
Crabby Backup - local snapshot backup on the Crabby UI engine

Usage: crabby-backup [--theme light|dark|glass] [--render out.png] [--once]

  --theme <name>   Start in Light, Dark or Glass (default: light;
                   env CRABBY_BACKUP_THEME works too)
  --render <path>  Render one frame headlessly to a PNG and exit
                   (env CRABBY_BACKUP_RENDER works too)
  --once           Print the demo job list to stdout and exit
  --daemon-once <jobs-file>
                   Run every due job from the jobs file once and
                   exit (for OS scheduler / shell service ticks;
                   retention is never run implicitly)
  --skip-missed    With --daemon-once: overdue jobs wait for
                   their next occurrence instead of catching up
  --jobs <path>    Jobs file for the window / --once
                   (default: $CRABBY_BACKUP_JOBS or
                   ~/.config/crabby/backup-jobs.txt)
  --add-job <name> --source <path> [--source <path>...]
                   --destination <path>
                   Create a job in the jobs file and exit;
                   the window then shows and runs real jobs
  --run-job <id>   Back up one job from the jobs file now
  --help           This text

With a jobs file present the window shows your real jobs and
Back up / Verify / Restore / Health act on them. Without one it
shows clearly-labeled demo jobs; 'Run demo backup' performs a
real incremental backup of sample files in your temp folder, so
the copy/verify/restore-plan paths are exercised for real
without touching your documents.
";

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65_521;
        b %= 65_521;
    }
    (b << 16) | a
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

/// Encode an ARGB framebuffer (`0xAARRGGBB`) as an RGB PNG using
/// stored (uncompressed) zlib blocks. Larger than a compressed PNG,
/// but dependency-free and readable by every decoder; screenshot
/// size is not a concern for a QA artifact.
pub fn encode_png_argb(pixels: &[u32], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut raw = Vec::with_capacity(h * (1 + w * 3));
    for y in 0..h {
        raw.push(0); // filter: none
        for x in 0..w {
            let px = pixels.get(y * w + x).copied().unwrap_or(0xff00_0000);
            raw.push(((px >> 16) & 0xff) as u8);
            raw.push(((px >> 8) & 0xff) as u8);
            raw.push((px & 0xff) as u8);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    for (i, chunk) in raw.chunks(65_535).enumerate() {
        let last = (i + 1) * 65_535 >= raw.len();
        zlib.push(if last { 1 } else { 0 });
        zlib.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(chunk.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    if raw.is_empty() {
        zlib.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &ihdr);
    png_chunk(&mut png, b"IDAT", &zlib);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "crabby-backup-test-{}-{tag}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn fixture() -> (TempDir, BackupJob) {
        let tmp = TempDir::new("fixture");
        let src = tmp.path().join("documents");
        write(&src.join("a.txt"), "alpha");
        write(&src.join("sub/b.txt"), "bravo bravo");
        write(&src.join("sub/c.tmp"), "excluded");
        let job = BackupJob::new("Documents", vec![src], tmp.path().join("backups"));
        (tmp, job)
    }

    #[test]
    fn slug_and_validation() {
        assert_eq!(slugify("My Documents!"), "my-documents");
        assert_eq!(slugify("  --Photos-- "), "photos");
        let (_tmp, mut job) = fixture();
        assert!(job.validate().is_ok());
        job.destination = job.sources[0].join("inside");
        assert!(job.validate().is_err(), "destination inside source");
        job.destination = PathBuf::from("/tmp/x");
        job.sources = vec![PathBuf::from("/tmp/x/inner")];
        assert!(job.validate().is_err(), "source inside destination");
        job.sources = vec![];
        assert!(job.validate().is_err());
    }

    #[test]
    fn schedule_next_after() {
        // 2026-12-15 16:34:00 UTC
        let now = 1_767_000_000; // sanity-checked below via civil
        let (y, mo, d, ..) = civil_from_unix(now);
        assert_eq!((y, mo, d), (2025, 12, 29));
        assert_eq!(Schedule::Manual.next_after(now), None);
        let hourly = Schedule::Hourly.next_after(now).unwrap();
        assert!(hourly > now && hourly % 3600 == 0 && hourly - now <= 3600);
        let daily = Schedule::Daily { hour: 2, minute: 0 };
        let next = daily.next_after(now).unwrap();
        assert!(next > now && next - now < 86_400);
        assert_eq!(civil_from_unix(next).3, 2);
        let weekly = Schedule::Weekly {
            weekday: 0,
            hour: 3,
            minute: 30,
        };
        let next = weekly.next_after(now).unwrap();
        assert!(next > now && next - now <= 7 * 86_400);
        // next must be a Sunday: days since epoch, Thu offset 4.
        assert_eq!((next / 86_400 + 4) % 7, 0);
        assert!(Schedule::Daily {
            hour: 24,
            minute: 0
        }
        .validate()
        .is_err());
        assert!(Schedule::Weekly {
            weekday: 7,
            hour: 0,
            minute: 0
        }
        .validate()
        .is_err());
    }

    #[test]
    fn manifest_round_trip_and_safety() {
        let m = SnapshotManifest {
            version: 1,
            snapshot_id: "20261215-020000".into(),
            job_id: "documents".into(),
            job_name: "My\tDocuments %100".into(),
            created_unix: 1_765_000_000,
            parent_id: Some("20261214-020000".into()),
            parent_manifest_sha256: None,
            sources: vec!["/home/x/Documents".into()],
            empty_dirs: vec!["0-documents/empty".into()],
            files: vec![FileEntry {
                rel_path: "0-documents/a b.txt".into(),
                size: 5,
                modified_unix: 42,
                sha256_hex: "ab".repeat(32),
            }],
        };
        let parsed = SnapshotManifest::from_text(&m.to_text()).unwrap();
        assert_eq!(parsed, m);
        assert!(check_rel_path("../escape").is_err());
        assert!(check_rel_path("/abs").is_err());
        assert!(check_rel_path("a//b").is_err());
        assert!(check_rel_path("a/b.txt").is_ok());
        let evil = m.to_text().replace("0-documents/a b.txt", "../escape");
        assert!(SnapshotManifest::from_text(&evil).is_err());
    }

    #[test]
    fn first_backup_copies_everything_and_verifies() {
        let (_tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        assert_eq!(report.diff.added.len(), 2, "{}", report.diff.summary());
        assert_eq!(report.copied_files, 2);
        assert_eq!(report.hardlinked_files, 0);
        assert_eq!(report.skipped_excluded, 1, "*.tmp excluded");
        assert_eq!(report.manifest.files.len(), 2);
        assert!(report
            .manifest
            .files
            .iter()
            .all(|f| f.sha256_hex.len() == 64));
        let verify = verify_snapshot(&report.snapshot_dir).unwrap();
        assert!(verify.is_healthy(), "{}", verify.summary());
        assert_eq!(verify.ok, 2);
        let history = load_history(&job.job_dir());
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].event, HistoryEvent::BackupCompleted);
    }

    #[test]
    fn incremental_second_run_copies_only_changed() {
        let (_tmp, job) = fixture();
        let src = job.sources[0].clone();
        let first = run_backup(&job, 1_765_000_000).unwrap();
        // Change one, add one, delete one, leave none untouched except via a.txt.
        write(&src.join("sub/b.txt"), "bravo changed");
        write(&src.join("d.txt"), "delta");
        // a.txt stays identical.
        let second = run_backup(&job, 1_765_086_400).unwrap();
        assert_eq!(second.diff.added, vec!["0-documents/d.txt".to_string()]);
        assert_eq!(
            second.diff.changed,
            vec!["0-documents/sub/b.txt".to_string()]
        );
        assert_eq!(second.diff.unchanged, vec!["0-documents/a.txt".to_string()]);
        assert!(second.diff.deleted.is_empty());
        assert_eq!(second.copied_files, 2, "only added+changed copied");
        assert_eq!(second.hardlinked_files, 1, "unchanged hard-linked");
        assert_eq!(
            second.manifest.parent_id.as_deref(),
            Some(first.snapshot_id.as_str())
        );
        assert!(verify_snapshot(&second.snapshot_dir).unwrap().is_healthy());

        // Third run: delete d.txt, change nothing else.
        fs::remove_file(src.join("d.txt")).unwrap();
        let third = run_backup(&job, 1_765_172_800).unwrap();
        assert_eq!(third.diff.deleted, vec!["0-documents/d.txt".to_string()]);
        assert_eq!(third.copied_files, 0, "deletion copies nothing");
        assert_eq!(third.manifest.files.len(), 2);
        assert!(!third.snapshot_dir.join("files/0-documents/d.txt").exists());
        // The older snapshot still has it: snapshots are immutable.
        assert!(second.snapshot_dir.join("files/0-documents/d.txt").exists());
        assert_eq!(list_snapshots(&job).len(), 3);
        assert_eq!(load_history(&job.job_dir()).len(), 3);
    }

    #[test]
    fn verify_detects_corruption_and_missing() {
        let (_tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        let victim = report.snapshot_dir.join("files/0-documents/a.txt");
        // Break the hard-link story: replace contents in place.
        fs::write(&victim, "tampered!").unwrap();
        fs::remove_file(report.snapshot_dir.join("files/0-documents/sub/b.txt")).unwrap();
        let verify = verify_snapshot(&report.snapshot_dir).unwrap();
        assert!(!verify.is_healthy());
        assert_eq!(verify.corrupt, vec!["0-documents/a.txt".to_string()]);
        assert_eq!(verify.missing, vec!["0-documents/sub/b.txt".to_string()]);
    }

    #[test]
    fn restore_plan_policies_and_execute() {
        let (tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        let target = tmp.path().join("restore-here");
        // Pre-existing: identical a.txt, different b.txt.
        write(&target.join("0-documents/a.txt"), "alpha");
        write(&target.join("0-documents/sub/b.txt"), "local edits");

        let plan = plan_restore(&report.snapshot_dir, &target, ConflictPolicy::KeepBoth).unwrap();
        let kind_of = |rel: &str| {
            plan.actions
                .iter()
                .find(|a| a.rel_path == rel)
                .unwrap()
                .kind
        };
        assert_eq!(
            kind_of("0-documents/a.txt"),
            RestoreActionKind::Skip,
            "identical"
        );
        assert_eq!(kind_of("0-documents/sub/b.txt"), RestoreActionKind::Rename);
        let done = execute_restore(&plan).unwrap();
        assert_eq!((done.renamed, done.skipped), (1, 1));
        assert_eq!(
            fs::read_to_string(target.join("0-documents/sub/b.txt")).unwrap(),
            "local edits",
            "original untouched under KeepBoth"
        );
        assert_eq!(
            fs::read_to_string(target.join("0-documents/sub/b.txt.restored")).unwrap(),
            "bravo bravo"
        );

        let fail_plan = plan_restore(
            &report.snapshot_dir,
            &target,
            ConflictPolicy::FailOnConflict,
        )
        .unwrap();
        assert!(execute_restore(&fail_plan).is_err(), "fail policy refuses");

        let over_plan =
            plan_restore(&report.snapshot_dir, &target, ConflictPolicy::Overwrite).unwrap();
        let done = execute_restore(&over_plan).unwrap();
        assert_eq!(done.overwritten, 1);
        assert_eq!(
            fs::read_to_string(target.join("0-documents/sub/b.txt")).unwrap(),
            "bravo bravo"
        );

        // Fresh target: everything is a plain copy.
        let fresh = tmp.path().join("fresh");
        let plan =
            plan_restore(&report.snapshot_dir, &fresh, ConflictPolicy::SkipExisting).unwrap();
        assert!(plan
            .actions
            .iter()
            .all(|a| a.kind == RestoreActionKind::Copy));
        assert_eq!(execute_restore(&plan).unwrap().copied, 2);
    }

    #[test]
    fn retention_prunes_old_but_never_newest() {
        let (_tmp, mut job) = fixture();
        job.retention = Retention {
            keep_last: 2,
            keep_days: None,
        };
        for i in 0..4u64 {
            run_backup(&job, 1_765_000_000 + i * 86_400).unwrap();
        }
        assert_eq!(list_snapshots(&job).len(), 4);
        let removed = apply_retention(&job, 1_765_000_000 + 10 * 86_400).unwrap();
        assert_eq!(removed.len(), 2);
        let left = list_snapshots(&job);
        assert_eq!(left.len(), 2);
        assert_eq!(left[1].manifest.created_unix, 1_765_000_000 + 3 * 86_400);
        assert!(load_history(&job.job_dir())
            .iter()
            .any(|h| h.event == HistoryEvent::Pruned));
        // Pure decision check: keep_days protects young snapshots.
        let r = Retention {
            keep_last: 1,
            keep_days: Some(30),
        };
        let snaps = vec![("a".to_string(), 100), ("b".to_string(), 200)];
        assert!(r.prune_candidates(&snaps, 200).is_empty());
        assert_eq!(
            r.prune_candidates(&snaps, 200 + 31 * 86_400),
            vec!["a".to_string()]
        );
    }

    #[test]
    fn disabled_and_missing_source_fail_cleanly() {
        let (_tmp, mut job) = fixture();
        job.enabled = false;
        assert!(run_backup(&job, 1).is_err());
        job.enabled = true;
        job.sources = vec![PathBuf::from("/nonexistent-crabby-backup-source")];
        assert!(matches!(run_backup(&job, 1), Err(BackupError::NotFound(_))));
    }

    #[test]
    fn diff_and_formatting_helpers() {
        let entry = |rel: &str, hash: &str| FileEntry {
            rel_path: rel.into(),
            size: 1,
            modified_unix: 0,
            sha256_hex: hash.into(),
        };
        let prev = SnapshotManifest {
            version: 1,
            snapshot_id: "s1".into(),
            job_id: "j".into(),
            job_name: "J".into(),
            created_unix: 0,
            parent_id: None,
            parent_manifest_sha256: None,
            sources: vec![],
            empty_dirs: vec![],
            files: vec![entry("a", "1"), entry("b", "2"), entry("c", "3")],
        };
        let cur = vec![entry("a", "1"), entry("b", "changed"), entry("d", "4")];
        let d = diff_against(Some(&prev), &cur);
        assert_eq!(d.added, vec!["d"]);
        assert_eq!(d.changed, vec!["b"]);
        assert_eq!(d.deleted, vec!["c"]);
        assert_eq!(d.unchanged, vec!["a"]);
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(format_unix(0), "1970-01-01 00:00 UTC");
        assert_eq!(snapshot_id_for(0), "19700101-000000");
    }

    #[test]
    fn args_and_png() {
        let a = parse_args(["--theme", "dark", "--once"].into_iter().map(String::from)).unwrap();
        assert_eq!(a.theme, Some(ThemeChoice::Dark));
        assert!(a.once);
        assert!(parse_args(["--nope"].into_iter().map(String::from)).is_err());
        let png = encode_png_argb(&[0xffff_0000, 0xff00_ff00], 2, 1);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert!(png.windows(4).any(|w| w == b"IEND"));
    }
}

#[cfg(test)]
mod agent_audit_tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-backup-audit-test-{}-{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn backed_up(tag: &str) -> (PathBuf, BackupJob, RunReport) {
        let root = tempdir(tag);
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"alpha").unwrap();
        let job = BackupJob::new("Docs", vec![src], root.join("dest"));
        let report = run_backup(&job, 1_700_000_000).unwrap();
        (root, job, report)
    }

    #[cfg(unix)]
    #[test]
    fn restore_refuses_symlink_destination() {
        let (root, _job, report) = backed_up("symlink-restore");
        let outside = root.join("outside.txt");
        fs::write(&outside, b"original").unwrap();
        let target = root.join("target");
        fs::create_dir_all(target.join("0-src")).unwrap();
        std::os::unix::fs::symlink(&outside, target.join("0-src/a.txt")).unwrap();
        // Every policy, including Overwrite, plans this as Fail...
        for policy in [
            ConflictPolicy::Overwrite,
            ConflictPolicy::SkipExisting,
            ConflictPolicy::KeepBoth,
            ConflictPolicy::FailOnConflict,
        ] {
            let plan = plan_restore(&report.snapshot_dir, &target, policy).unwrap();
            assert_eq!(plan.actions[0].kind, RestoreActionKind::Fail, "{policy:?}");
            assert!(execute_restore(&plan).is_err(), "{policy:?}");
            assert_eq!(fs::read(&outside).unwrap(), b"original");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn execute_restore_refuses_fabricated_plan() {
        let (root, _job, report) = backed_up("fabricated");
        let target = root.join("target");
        // A hand-built plan pointing outside target_root must not
        // become an arbitrary-copy primitive.
        let evil = RestorePlan {
            snapshot_id: report.snapshot_id.clone(),
            target_root: target.clone(),
            policy: ConflictPolicy::Overwrite,
            actions: vec![RestoreAction {
                rel_path: "0-src/a.txt".into(),
                source: report.snapshot_dir.join("files/0-src/a.txt"),
                destination: root.join("escaped.txt"),
                kind: RestoreActionKind::Copy,
                size: 5,
            }],
            empty_dirs: vec![],
        };
        assert!(execute_restore(&evil).is_err());
        assert!(!root.join("escaped.txt").exists());
        // Stale plan: destination appeared after planning.
        let plan = plan_restore(
            &report.snapshot_dir,
            &target,
            ConflictPolicy::FailOnConflict,
        )
        .unwrap();
        fs::create_dir_all(target.join("0-src")).unwrap();
        fs::write(target.join("0-src/a.txt"), b"newer").unwrap();
        assert!(execute_restore(&plan).is_err());
        assert_eq!(fs::read(target.join("0-src/a.txt")).unwrap(), b"newer");
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod empty_dir_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "crabby-backup-empty-test-{}-{tag}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// Source with nested empties, an excluded-only directory and
    /// a second, entirely empty source root.
    fn fixture() -> (TempDir, BackupJob) {
        let tmp = TempDir::new("fixture");
        let src = tmp.path().join("documents");
        write(&src.join("a.txt"), "alpha");
        write(&src.join("sub/b.txt"), "bravo");
        fs::create_dir_all(src.join("empty/nested/deep")).unwrap();
        write(&src.join("only-tmp/x.tmp"), "excluded");
        let empty_root = tmp.path().join("emptyroot");
        fs::create_dir_all(&empty_root).unwrap();
        let job = BackupJob::new(
            "Documents",
            vec![src, empty_root],
            tmp.path().join("backups"),
        );
        (tmp, job)
    }

    #[test]
    fn empty_dirs_recorded_created_verified_and_restored() {
        let (tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        assert_eq!(
            report.manifest.empty_dirs,
            vec![
                "0-documents/empty",
                "0-documents/empty/nested",
                "0-documents/empty/nested/deep",
                "0-documents/only-tmp",
                "1-emptyroot",
            ]
        );
        assert_eq!(report.empty_dirs, 5);
        assert_eq!(report.diff.added_empty_dirs.len(), 5);
        for dir in &report.manifest.empty_dirs {
            assert!(
                report.snapshot_dir.join("files").join(dir).is_dir(),
                "{dir} created in snapshot"
            );
        }
        // Manifest text carries the records and round-trips.
        let text = fs::read_to_string(report.snapshot_dir.join(MANIFEST_NAME)).unwrap();
        assert!(text.contains("empty-dir\t0-documents/empty/nested/deep\n"));
        assert_eq!(SnapshotManifest::from_text(&text).unwrap(), report.manifest);

        let verify = verify_snapshot(&report.snapshot_dir).unwrap();
        assert!(verify.is_healthy(), "{}", verify.summary());
        assert_eq!((verify.empty_dirs_checked, verify.empty_dirs_ok), (5, 5));
        assert!(verify.summary().contains("5 empty directories OK"));

        let target = tmp.path().join("restore-here");
        let plan = plan_restore(
            &report.snapshot_dir,
            &target,
            ConflictPolicy::FailOnConflict,
        )
        .unwrap();
        assert_eq!(plan.empty_dirs.len(), 5);
        assert!(plan
            .empty_dirs
            .iter()
            .all(|d| d.kind == RestoreDirActionKind::Create));
        assert!(plan.summary().contains("5 to create"));
        let done = execute_restore(&plan).unwrap();
        assert_eq!((done.copied, done.empty_dirs_created), (2, 5));
        assert!(target.join("0-documents/empty/nested/deep").is_dir());
        assert!(target.join("1-emptyroot").is_dir());
        assert_eq!(
            fs::read_to_string(target.join("0-documents/a.txt")).unwrap(),
            "alpha"
        );
        // Restoring again: directories already present skip, files
        // identical skip, nothing is refused.
        let plan = plan_restore(
            &report.snapshot_dir,
            &target,
            ConflictPolicy::FailOnConflict,
        )
        .unwrap();
        assert!(plan
            .empty_dirs
            .iter()
            .all(|d| d.kind == RestoreDirActionKind::Skip));
        let done = execute_restore(&plan).unwrap();
        assert_eq!((done.empty_dirs_created, done.empty_dirs_skipped), (0, 5));
    }

    #[test]
    fn dir_that_gains_then_loses_files_moves_in_and_out_of_empty_set() {
        let tmp = TempDir::new("gains");
        let src = tmp.path().join("docs");
        write(&src.join("a.txt"), "alpha");
        fs::create_dir_all(src.join("later")).unwrap();
        let job = BackupJob::new("Docs", vec![src.clone()], tmp.path().join("backups"));

        let first = run_backup(&job, 1_765_000_000).unwrap();
        assert_eq!(first.manifest.empty_dirs, vec!["0-docs/later"]);

        write(&src.join("later/new.txt"), "now with content");
        let second = run_backup(&job, 1_765_086_400).unwrap();
        assert!(second.manifest.empty_dirs.is_empty());
        assert_eq!(second.diff.deleted_empty_dirs, vec!["0-docs/later"]);
        assert_eq!(second.diff.added, vec!["0-docs/later/new.txt"]);
        assert!(verify_snapshot(&second.snapshot_dir).unwrap().is_healthy());
        // The first snapshot still restores the empty directory.
        let target = tmp.path().join("restore-first");
        let plan =
            plan_restore(&first.snapshot_dir, &target, ConflictPolicy::FailOnConflict).unwrap();
        execute_restore(&plan).unwrap();
        assert!(target.join("0-docs/later").is_dir());

        fs::remove_file(src.join("later/new.txt")).unwrap();
        let third = run_backup(&job, 1_765_172_800).unwrap();
        assert_eq!(third.manifest.empty_dirs, vec!["0-docs/later"]);
        assert_eq!(third.diff.added_empty_dirs, vec!["0-docs/later"]);
        assert_eq!(third.diff.deleted, vec!["0-docs/later/new.txt"]);
        assert!(verify_snapshot(&third.snapshot_dir).unwrap().is_healthy());

        // Compare agrees with the run diffs.
        let cmp = compare_manifests(&first.manifest, &second.manifest);
        assert_eq!(cmp.deleted_empty_dirs, vec!["0-docs/later"]);
        assert!(!cmp.is_identical());
        assert!(compare_manifests(&first.manifest, &first.manifest).is_identical());
    }

    #[test]
    fn old_manifest_without_empty_dir_records_still_works() {
        let tmp = TempDir::new("legacy");
        let src = tmp.path().join("docs");
        write(&src.join("a.txt"), "alpha");
        fs::create_dir_all(src.join("empty")).unwrap();
        let job = BackupJob::new("Docs", vec![src], tmp.path().join("backups"));

        // Hand-build a pre-empty-dir snapshot exactly as the old
        // writer did: no empty-dir lines, no empty folder on disk.
        let (size, hash) = hash_file(&job.sources[0].join("a.txt")).unwrap();
        let legacy_id = snapshot_id_for(1_700_000_000);
        let legacy_dir = job.snapshots_dir().join(&legacy_id);
        write(&legacy_dir.join("files/0-docs/a.txt"), "alpha");
        let legacy_text = format!(
            "crabby-backup-manifest\t1\nsnapshot\t{legacy_id}\njob\tdocs\tDocs\ncreated\t1700000000\nparent\t-\nsource\t{}\nfile\t0-docs/a.txt\t{size}\t0\t{hash}\n",
            job.sources[0].display()
        );
        fs::write(legacy_dir.join(MANIFEST_NAME), &legacy_text).unwrap();
        let parsed = SnapshotManifest::from_text(&legacy_text).unwrap();
        assert!(parsed.empty_dirs.is_empty());
        // Canonical text is byte-identical, so the parent-digest
        // chain over legacy manifests is undisturbed.
        assert_eq!(parsed.to_text(), legacy_text);

        let verify = verify_snapshot(&legacy_dir).unwrap();
        assert!(verify.is_healthy(), "{}", verify.summary());
        assert_eq!(verify.empty_dirs_checked, 0);
        let target = tmp.path().join("restore-legacy");
        let plan = plan_restore(&legacy_dir, &target, ConflictPolicy::FailOnConflict).unwrap();
        assert!(plan.empty_dirs.is_empty());
        assert_eq!(execute_restore(&plan).unwrap().copied, 1);

        // The next backup chains onto the legacy snapshot and now
        // records the empty directory the old writer dropped.
        let next = run_backup(&job, 1_700_086_400).unwrap();
        assert_eq!(next.manifest.parent_id.as_deref(), Some(legacy_id.as_str()));
        assert_eq!(
            next.manifest.parent_manifest_sha256.as_deref(),
            Some(parsed.digest().as_str())
        );
        assert_eq!(next.manifest.empty_dirs, vec!["0-docs/empty"]);
        assert_eq!(next.diff.added_empty_dirs, vec!["0-docs/empty"]);
        assert!(integrity::verify_chain(&job).is_sound());
    }

    #[test]
    fn manifest_rejects_bad_empty_dir_records() {
        let base = "crabby-backup-manifest\t1\nsnapshot\ts1\njob\tj\tJ\ncreated\t1\nparent\t-\n";
        for bad in [
            format!("{base}empty-dir\t../escape\n"),
            format!("{base}empty-dir\t/abs\n"),
            format!("{base}empty-dir\ta//b\n"),
            format!("{base}empty-dir\ta\nempty-dir\ta\n"),
            format!("{base}empty-dir\ta\textra\n"),
            // Contradicts a file under the claimed-empty directory.
            format!(
                "{base}empty-dir\ta\nfile\ta/b.txt\t1\t0\t{}\n",
                "ab".repeat(32)
            ),
            // Same path as a file.
            format!(
                "{base}empty-dir\ta.txt\nfile\ta.txt\t1\t0\t{}\n",
                "ab".repeat(32)
            ),
        ] {
            assert!(SnapshotManifest::from_text(&bad).is_err(), "{bad:?}");
        }
        // Nested empty dirs are fine.
        let ok = format!("{base}empty-dir\ta\nempty-dir\ta/b\n");
        assert_eq!(
            SnapshotManifest::from_text(&ok).unwrap().empty_dirs,
            vec!["a", "a/b"]
        );
    }

    #[test]
    fn verify_flags_missing_and_unlisted_empty_dirs() {
        let (_tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        fs::remove_dir(
            report
                .snapshot_dir
                .join("files/0-documents/empty/nested/deep"),
        )
        .unwrap();
        fs::create_dir_all(report.snapshot_dir.join("files/0-documents/surprise")).unwrap();
        let verify = verify_snapshot(&report.snapshot_dir).unwrap();
        assert!(!verify.is_healthy());
        assert_eq!(
            verify.missing_empty_dirs,
            vec!["0-documents/empty/nested/deep"]
        );
        assert_eq!(verify.extra_empty_dirs, vec!["0-documents/surprise"]);
        // Repair planning: missing empty dirs need no donor.
        let plan = integrity::plan_repair(&job, &report.snapshot_id).unwrap();
        assert_eq!(
            plan.empty_dirs_to_recreate,
            vec!["0-documents/empty/nested/deep"]
        );
        assert_eq!(plan.extra_empty_dirs, vec!["0-documents/surprise"]);
    }

    #[test]
    fn restore_refuses_when_file_blocks_empty_dir_under_every_policy() {
        let (tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        let target = tmp.path().join("blocked");
        // A regular file sits where the empty directory belongs.
        write(&target.join("0-documents/empty"), "i am a file");
        for policy in [
            ConflictPolicy::Overwrite,
            ConflictPolicy::SkipExisting,
            ConflictPolicy::KeepBoth,
            ConflictPolicy::FailOnConflict,
        ] {
            let plan = plan_restore(&report.snapshot_dir, &target, policy).unwrap();
            let blocked = plan
                .empty_dirs
                .iter()
                .find(|d| d.rel_path == "0-documents/empty")
                .unwrap();
            assert_eq!(blocked.kind, RestoreDirActionKind::Fail, "{policy:?}");
            assert!(execute_restore(&plan).is_err(), "{policy:?}");
            // Refusal is whole-plan: no file was copied either.
            assert!(!target.join("0-documents/a.txt").exists(), "{policy:?}");
            assert_eq!(
                fs::read_to_string(target.join("0-documents/empty")).unwrap(),
                "i am a file"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn restore_refuses_symlink_blocking_empty_dir() {
        let (tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let target = tmp.path().join("linked");
        fs::create_dir_all(target.join("0-documents")).unwrap();
        std::os::unix::fs::symlink(&outside, target.join("0-documents/empty")).unwrap();
        let plan = plan_restore(&report.snapshot_dir, &target, ConflictPolicy::Overwrite).unwrap();
        assert!(plan
            .empty_dirs
            .iter()
            .filter(|d| d.rel_path.starts_with("0-documents/empty"))
            .all(|d| d.kind == RestoreDirActionKind::Fail));
        assert!(execute_restore(&plan).is_err());
        assert!(!outside.join("nested").exists(), "never followed");
    }

    #[test]
    fn execute_restore_refuses_fabricated_or_stale_empty_dir_plan() {
        let (tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        let target = tmp.path().join("target");
        let mut plan =
            plan_restore(&report.snapshot_dir, &target, ConflictPolicy::Overwrite).unwrap();
        plan.empty_dirs[0].destination = tmp.path().join("escaped");
        assert!(execute_restore(&plan).is_err());
        assert!(!tmp.path().join("escaped").exists());

        // Stale: a Create destination appeared after planning.
        let plan = plan_restore(&report.snapshot_dir, &target, ConflictPolicy::Overwrite).unwrap();
        fs::create_dir_all(target.join("0-documents/empty")).unwrap();
        assert!(execute_restore(&plan).is_err());
        assert!(
            !target.join("0-documents/a.txt").exists(),
            "nothing written"
        );
    }

    #[test]
    fn selective_restore_can_pick_empty_dirs_alone() {
        let (tmp, job) = fixture();
        let report = run_backup(&job, 1_765_000_000).unwrap();
        let target = tmp.path().join("selective");
        let selection = RestoreSelection {
            paths: vec!["0-documents/empty/nested".into()],
            prefixes: vec!["1-emptyroot".into()],
        };
        let (plan, estimate) = plan_selective_restore(
            &report.snapshot_dir,
            &target,
            ConflictPolicy::FailOnConflict,
            &selection,
        )
        .unwrap();
        assert!(estimate.unmatched.is_empty(), "{:?}", estimate.unmatched);
        assert_eq!(estimate.files_to_write, 0);
        assert_eq!(estimate.empty_dirs_to_create, 2);
        assert!(estimate.summary().contains("empty directories to create"));
        let done = execute_restore(&plan).unwrap();
        assert_eq!((done.copied, done.empty_dirs_created), (0, 2));
        assert!(target.join("0-documents/empty/nested").is_dir());
        assert!(target.join("1-emptyroot").is_dir());
        assert!(!target.join("0-documents/a.txt").exists());
    }

    #[test]
    fn retention_prune_removes_snapshots_with_empty_dirs() {
        let (_tmp, mut job) = fixture();
        job.retention = Retention {
            keep_last: 1,
            keep_days: None,
        };
        let mut dirs = Vec::new();
        for i in 0..3u64 {
            let r = run_backup(&job, 1_765_000_000 + i * 86_400).unwrap();
            assert_eq!(r.empty_dirs, 5);
            dirs.push(r.snapshot_dir);
        }
        let removed = apply_retention(&job, 1_765_000_000 + 10 * 86_400).unwrap();
        assert_eq!(removed.len(), 2);
        assert!(!dirs[0].exists() && !dirs[1].exists());
        assert!(dirs[2].join("files/0-documents/empty/nested/deep").is_dir());
        assert!(verify_snapshot(&dirs[2]).unwrap().is_healthy());
        assert_eq!(list_snapshots(&job).len(), 1);
    }
}

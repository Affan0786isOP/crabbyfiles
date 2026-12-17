//! Snapshot-to-snapshot comparison and selective restore
//! planning: diff any two manifests (not just consecutive runs),
//! and plan a restore of a chosen subset (files or whole source
//! prefixes) with an honest byte/conflict estimate before
//! anything is written.
//!
//! Comparison is manifest-deep by design: it compares recorded
//! SHA-256/size, which is exactly what the manifests vouch for.
//! It does not re-hash snapshot files — [`crate::verify_snapshot`]
//! is the deep check, and the summary says so. Selective restore
//! reuses [`crate::plan_restore`] for classification (symlink,
//! identical-skip, conflict policy) and then filters, so subset
//! plans can never classify differently from full plans. The
//! filtered plan executes through the same checked
//! [`crate::execute_restore`] path.

use crate::{
    plan_restore, BackupError, ConflictPolicy, RestoreActionKind, RestoreDirActionKind,
    RestorePlan, Result, SnapshotManifest, MANIFEST_NAME,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    pub from_id: String,
    pub to_id: String,
    /// Present in `to`, absent in `from`.
    pub added: Vec<String>,
    /// Present in both, different hash or size.
    pub changed: Vec<String>,
    /// Present in `from`, absent in `to`.
    pub deleted: Vec<String>,
    pub unchanged: usize,
    /// Empty directories recorded only in `to` / only in `from`.
    /// A directory that gained files leaves the empty set, so it
    /// appears in `deleted_empty_dirs` alongside its added files.
    pub added_empty_dirs: Vec<String>,
    pub deleted_empty_dirs: Vec<String>,
    pub added_bytes: u64,
    pub changed_bytes: u64,
    pub deleted_bytes: u64,
    /// Net size change (`to` total - `from` total).
    pub net_bytes: i64,
}

impl SnapshotDiff {
    pub fn is_identical(&self) -> bool {
        self.added.is_empty()
            && self.changed.is_empty()
            && self.deleted.is_empty()
            && self.added_empty_dirs.is_empty()
            && self.deleted_empty_dirs.is_empty()
    }

    pub fn summary(&self) -> String {
        if self.is_identical() {
            return format!(
                "{} and {} record identical file sets (manifest compare; run Verify to re-hash)",
                self.from_id, self.to_id
            );
        }
        let mut s = format!(
            "{} -> {}: +{} added, ~{} changed, -{} deleted, {} unchanged (net {:+} bytes; manifest compare, Verify re-hashes)",
            self.from_id,
            self.to_id,
            self.added.len(),
            self.changed.len(),
            self.deleted.len(),
            self.unchanged,
            self.net_bytes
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

    /// Changed/added/deleted grouped by top-level source prefix
    /// (`0-documents/...` -> `0-documents`), for a per-source
    /// breakdown in the detail pane.
    pub fn by_source(&self) -> Vec<(String, usize, usize, usize)> {
        let mut map: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
        let top = |p: &str| p.split('/').next().unwrap_or(p).to_string();
        for p in &self.added {
            map.entry(top(p)).or_default().0 += 1;
        }
        for p in &self.changed {
            map.entry(top(p)).or_default().1 += 1;
        }
        for p in &self.deleted {
            map.entry(top(p)).or_default().2 += 1;
        }
        map.into_iter().map(|(k, (a, c, d))| (k, a, c, d)).collect()
    }
}

pub fn compare_manifests(from: &SnapshotManifest, to: &SnapshotManifest) -> SnapshotDiff {
    let mut diff = SnapshotDiff {
        from_id: from.snapshot_id.clone(),
        to_id: to.snapshot_id.clone(),
        ..Default::default()
    };
    for f in &to.files {
        match from.get(&f.rel_path) {
            None => {
                diff.added.push(f.rel_path.clone());
                diff.added_bytes += f.size;
            }
            // Mode-only changes count too (both sides known);
            // legacy manifests without modes invent no diff.
            Some(old)
                if old.sha256_hex != f.sha256_hex
                    || old.size != f.size
                    || (old.mode.is_some() && f.mode.is_some() && old.mode != f.mode) =>
            {
                diff.changed.push(f.rel_path.clone());
                diff.changed_bytes += f.size;
            }
            Some(_) => diff.unchanged += 1,
        }
    }
    for f in &from.files {
        if to.get(&f.rel_path).is_none() {
            diff.deleted.push(f.rel_path.clone());
            diff.deleted_bytes += f.size;
        }
    }
    for dir in &to.empty_dirs {
        if !from.empty_dirs.contains(dir) {
            diff.added_empty_dirs.push(dir.clone());
        }
    }
    for dir in &from.empty_dirs {
        if !to.empty_dirs.contains(dir) {
            diff.deleted_empty_dirs.push(dir.clone());
        }
    }
    diff.added.sort();
    diff.changed.sort();
    diff.deleted.sort();
    diff.added_empty_dirs.sort();
    diff.deleted_empty_dirs.sort();
    diff.net_bytes = to.total_bytes() as i64 - from.total_bytes() as i64;
    diff
}

fn load_manifest(snapshot_dir: &Path) -> Result<SnapshotManifest> {
    let text = fs::read_to_string(snapshot_dir.join(MANIFEST_NAME)).map_err(|e| {
        BackupError::NotFound(format!("manifest in {}: {e}", snapshot_dir.display()))
    })?;
    SnapshotManifest::from_text(&text)
}

pub fn compare_snapshots(from_dir: &Path, to_dir: &Path) -> Result<SnapshotDiff> {
    Ok(compare_manifests(
        &load_manifest(from_dir)?,
        &load_manifest(to_dir)?,
    ))
}

/// What to restore: exact rel-paths and/or directory prefixes
/// (a prefix matches the folder itself and everything under it,
/// on a `/` boundary — `0-docs` never matches `0-docs-old`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreSelection {
    pub paths: Vec<String>,
    pub prefixes: Vec<String>,
}

impl RestoreSelection {
    pub fn all() -> Self {
        Self::default()
    }
    pub fn is_all(&self) -> bool {
        self.paths.is_empty() && self.prefixes.is_empty()
    }
    pub fn includes(&self, rel_path: &str) -> bool {
        if self.is_all() {
            return true;
        }
        if self.paths.iter().any(|p| p == rel_path) {
            return true;
        }
        self.prefixes.iter().any(|prefix| {
            let prefix = prefix.trim_end_matches('/');
            rel_path == prefix
                || rel_path
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }
}

/// Honest pre-write estimate for a (possibly selective) plan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreEstimate {
    pub files_to_write: usize,
    pub bytes_to_write: u64,
    pub overwrites: usize,
    pub renamed: usize,
    pub skipped_identical_or_existing: usize,
    /// Identical-byte files needing only mode/mtime re-applied.
    pub metadata_only: usize,
    pub conflicts: usize,
    /// Recorded empty directories the plan would create.
    pub empty_dirs_to_create: usize,
    /// Selected paths that matched nothing in the snapshot —
    /// surfaced instead of silently restoring less than asked.
    pub unmatched: Vec<String>,
}

impl RestoreEstimate {
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{} file(s), {} to write",
            self.files_to_write,
            crate::human_bytes(self.bytes_to_write)
        );
        if self.overwrites > 0 {
            s += &format!(", {} overwrite(s)", self.overwrites);
        }
        if self.renamed > 0 {
            s += &format!(", {} kept-both rename(s)", self.renamed);
        }
        if self.metadata_only > 0 {
            s += &format!(", {} metadata-only", self.metadata_only);
        }
        if self.skipped_identical_or_existing > 0 {
            s += &format!(", {} skipped", self.skipped_identical_or_existing);
        }
        if self.conflicts > 0 {
            s += &format!(", {} conflict(s) block restore", self.conflicts);
        }
        if self.empty_dirs_to_create > 0 {
            s += &format!(
                ", {} empty director{} to create",
                self.empty_dirs_to_create,
                if self.empty_dirs_to_create == 1 {
                    "y"
                } else {
                    "ies"
                }
            );
        }
        if !self.unmatched.is_empty() {
            s += &format!(", {} selection(s) matched nothing", self.unmatched.len());
        }
        s
    }
}

pub fn estimate_plan(plan: &RestorePlan, unmatched: Vec<String>) -> RestoreEstimate {
    let mut est = RestoreEstimate {
        unmatched,
        ..Default::default()
    };
    for a in &plan.actions {
        match a.kind {
            RestoreActionKind::Copy => {
                est.files_to_write += 1;
                est.bytes_to_write += a.size;
            }
            RestoreActionKind::Overwrite => {
                est.files_to_write += 1;
                est.bytes_to_write += a.size;
                est.overwrites += 1;
            }
            RestoreActionKind::Rename => {
                est.files_to_write += 1;
                est.bytes_to_write += a.size;
                est.renamed += 1;
            }
            RestoreActionKind::Skip => est.skipped_identical_or_existing += 1,
            RestoreActionKind::Metadata => est.metadata_only += 1,
            RestoreActionKind::Fail => est.conflicts += 1,
        }
    }
    for d in &plan.empty_dirs {
        match d.kind {
            RestoreDirActionKind::Create => est.empty_dirs_to_create += 1,
            RestoreDirActionKind::Fail => est.conflicts += 1,
            RestoreDirActionKind::Skip => {}
        }
    }
    est
}

/// Plan a selective restore. Classification is delegated to
/// [`plan_restore`] over the whole snapshot, then filtered to the
/// selection, so safety rules are identical to a full restore.
pub fn plan_selective_restore(
    snapshot_dir: &Path,
    target_root: &Path,
    policy: ConflictPolicy,
    selection: &RestoreSelection,
) -> Result<(RestorePlan, RestoreEstimate)> {
    let manifest = load_manifest(snapshot_dir)?;
    let mut unmatched: Vec<String> = Vec::new();
    for p in &selection.paths {
        if manifest.get(p).is_none() && !manifest.empty_dirs.contains(p) {
            unmatched.push(p.clone());
        }
    }
    for prefix in &selection.prefixes {
        let probe = RestoreSelection {
            paths: Vec::new(),
            prefixes: vec![prefix.clone()],
        };
        if !manifest.files.iter().any(|f| probe.includes(&f.rel_path))
            && !manifest.empty_dirs.iter().any(|d| probe.includes(d))
        {
            unmatched.push(prefix.clone());
        }
    }
    let mut plan = plan_restore(snapshot_dir, target_root, policy)?;
    plan.actions.retain(|a| selection.includes(&a.rel_path));
    plan.empty_dirs.retain(|d| selection.includes(&d.rel_path));
    let estimate = estimate_plan(&plan, unmatched);
    Ok((plan, estimate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{execute_restore, FileEntry};

    fn manifest(id: &str, files: &[(&str, u64, &str)]) -> SnapshotManifest {
        SnapshotManifest {
            version: 1,
            snapshot_id: id.into(),
            job_id: "docs".into(),
            job_name: "Documents".into(),
            created_unix: 0,
            parent_id: None,
            parent_manifest_sha256: None,
            sources: vec![],
            empty_dirs: vec![],
            files: files
                .iter()
                .map(|(rel, size, hash)| FileEntry {
                    rel_path: rel.to_string(),
                    size: *size,
                    modified_unix: 0,
                    sha256_hex: hash.to_string(),
                    chunks: Vec::new(),
                    mode: None,
                })
                .collect(),
        }
    }

    #[test]
    fn compare_classifies_and_groups_by_source() {
        let from = manifest(
            "20261214-020000",
            &[
                ("0-docs/a.txt", 10, "aa"),
                ("0-docs/b.txt", 20, "bb"),
                ("1-notes/c.txt", 30, "cc"),
            ],
        );
        let to = manifest(
            "20261215-020000",
            &[
                ("0-docs/a.txt", 10, "aa"),
                ("0-docs/b.txt", 25, "b2"),
                ("0-docs/d.txt", 5, "dd"),
            ],
        );
        let diff = compare_manifests(&from, &to);
        assert_eq!(diff.added, vec!["0-docs/d.txt"]);
        assert_eq!(diff.changed, vec!["0-docs/b.txt"]);
        assert_eq!(diff.deleted, vec!["1-notes/c.txt"]);
        assert_eq!(diff.unchanged, 1);
        assert_eq!(diff.net_bytes, 40 - 60);
        assert!(!diff.is_identical());
        assert!(diff.summary().contains("Verify re-hashes"));
        assert_eq!(
            diff.by_source(),
            vec![
                ("0-docs".to_string(), 1, 1, 0),
                ("1-notes".to_string(), 0, 0, 1),
            ]
        );
        assert!(compare_manifests(&from, &from).is_identical());
    }

    #[test]
    fn selection_prefix_respects_boundaries() {
        let sel = RestoreSelection {
            paths: vec!["0-docs/a.txt".into()],
            prefixes: vec!["1-notes/".into()],
        };
        assert!(sel.includes("0-docs/a.txt"));
        assert!(sel.includes("1-notes/deep/c.txt"));
        assert!(!sel.includes("1-notes-old/c.txt"));
        assert!(!sel.includes("0-docs/b.txt"));
        assert!(RestoreSelection::all().includes("anything"));
    }

    #[test]
    fn selective_restore_writes_only_selection_and_reports_unmatched() {
        let root =
            std::env::temp_dir().join(format!("crabby-backup-compare-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let snap = root.join("snapshot");
        let target = root.join("restore");
        // Build a real snapshot through the backup path.
        let src = root.join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("keep.txt"), b"keep me").unwrap();
        fs::write(src.join("sub/skip.txt"), b"skip me").unwrap();
        let job = crate::BackupJob {
            id: "docs".into(),
            name: "Documents".into(),
            sources: vec![src.clone()],
            destination: root.join("dest"),
            schedule: crate::Schedule::Manual,
            retention: crate::Retention::default(),
            excludes: vec![],
            enabled: true,
        };
        let report = crate::run_backup(&job, 1_700_000_000).unwrap();
        let _ = snap;
        let selection = RestoreSelection {
            paths: vec!["0-src/keep.txt".into(), "0-src/nope.txt".into()],
            prefixes: vec![],
        };
        let (plan, estimate) = plan_selective_restore(
            &report.snapshot_dir,
            &target,
            ConflictPolicy::FailOnConflict,
            &selection,
        )
        .unwrap();
        assert_eq!(plan.actions.len(), 1);
        assert_eq!(estimate.files_to_write, 1);
        assert_eq!(estimate.unmatched, vec!["0-src/nope.txt"]);
        assert!(estimate.summary().contains("matched nothing"));
        let done = execute_restore(&plan).unwrap();
        assert_eq!(done.copied, 1);
        assert_eq!(
            fs::read_to_string(target.join("0-src/keep.txt")).unwrap(),
            "keep me"
        );
        assert!(!target.join("0-src/sub/skip.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }
}

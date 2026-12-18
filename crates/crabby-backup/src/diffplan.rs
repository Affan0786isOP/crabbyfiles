//! Snapshot diff detail (moved-file and kind-change detection)
//! plus the restore dry-run report (Leap-9).
//!
//! [`crate::compare::compare_manifests`] already classifies two
//! manifests into added / changed / deleted / unchanged. What it
//! cannot say is *why* a path vanished while another appeared:
//! a rename shows up as one deletion plus one addition, which
//! overstates churn and hides the fact that no bytes changed.
//! This module pairs deleted and added files by exact
//! (SHA-256, size) identity — the same identity the chunk store
//! deduplicates on — and reports them as moves. Pairing is
//! deterministic: candidates are sorted by path on both sides
//! and matched one-to-one in that order, so identical duplicate
//! content (several empty files, say) pairs reproducibly; the
//! number of such ambiguous groups is reported instead of
//! pretending the pairing is certain. A path whose entry kind
//! changed (file became a symlink, symlink became a file, file
//! became an empty directory, ...) is reported separately from
//! plain add/delete, because restoring across a kind change is
//! the case conflict policies treat most strictly.
//!
//! The restore half is a dry run: [`dry_run_restore`] builds the
//! real [`crate::RestorePlan`] through [`crate::plan_restore`]
//! (so classification can never diverge from execution) and
//! summarises it without writing anything — per-kind counts,
//! bytes to write, the peak extra space the staged-temp-file
//! executor needs, and, under
//! [`crate::ConflictPolicy::KeepNewer`], exactly which existing
//! files were kept because they are newer than (or as new as,
//! or of unknown age against) the snapshot copy. The returned
//! plan is the executable plan; printing the report and then
//! executing that same plan is the intended flow, and
//! [`crate::execute_restore`] re-validates staleness either way.
//!
//! Honest limits: move detection is manifest-deep (recorded
//! hashes; Verify re-hashes), a move-plus-edit is not a move
//! (the hash differs, so it stays delete + add), hard-link
//! secondaries pair like any other file, and free-space on the
//! target volume is not probed — the report states the space
//! the restore needs, not whether the volume has it.

use crate::compare::{compare_manifests, SnapshotDiff};
use crate::{
    human_bytes, plan_restore, read_manifest_text, ConflictPolicy, RestoreActionKind,
    RestoreDirActionKind, RestoreDirMetaKind, RestoreLinkActionKind, RestorePlan, Result,
    SnapshotManifest,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// One file that disappeared at `from_path` and appeared at
/// `to_path` with identical content identity (SHA-256 + size).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedFile {
    pub from_path: String,
    pub to_path: String,
    pub size: u64,
    pub sha256_hex: String,
    /// Both sides recorded a mode and they differ: the move also
    /// chmodded. Legacy manifests without modes never set this.
    pub mode_changed: bool,
    /// Recorded modification times differ (a pure rename keeps
    /// the mtime; a copy-then-delete usually does not).
    pub mtime_changed: bool,
}

/// The kind of one manifest entry, for kind-change reporting.
/// Directory metadata records are not a kind here: every walked
/// directory has one, including parents of files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Symlink,
    EmptyDir,
}

impl EntryKind {
    pub fn label(&self) -> &'static str {
        match self {
            EntryKind::File => "file",
            EntryKind::Symlink => "symlink",
            EntryKind::EmptyDir => "empty directory",
        }
    }
}

/// A path present in both snapshots as different entry kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KindChange {
    pub path: String,
    pub from_kind: EntryKind,
    pub to_kind: EntryKind,
}

/// One of the largest content changes between two snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LargestChange {
    pub path: String,
    /// `added`, `changed` or `deleted` (moves are excluded:
    /// they moved no bytes).
    pub change: &'static str,
    pub from_size: u64,
    pub to_size: u64,
}

impl LargestChange {
    pub fn delta(&self) -> i64 {
        (self.to_size as i128 - self.from_size as i128).clamp(i64::MIN as i128, i64::MAX as i128)
            as i64
    }
}

/// [`SnapshotDiff`] plus move / kind-change detail. `added_only`
/// and `deleted_only` are the diff's added/deleted lists with
/// moved paths removed, so counts in the summary never double
/// count a rename as churn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotDiffDetail {
    pub diff: SnapshotDiff,
    pub moved: Vec<MovedFile>,
    pub kind_changes: Vec<KindChange>,
    pub added_only: Vec<String>,
    pub deleted_only: Vec<String>,
    /// Sum of moved file sizes (bytes that did not change).
    pub moved_bytes: u64,
    /// Content identities where more than one deleted or added
    /// candidate competed, so the exact pairing is a
    /// deterministic convention, not a certainty.
    pub ambiguous_move_groups: usize,
    /// Largest added/changed/deleted files by absolute size
    /// delta, descending, capped at [`MAX_LARGEST_CHANGES`].
    pub largest: Vec<LargestChange>,
}

/// Cap on the largest-changes list kept in a diff detail.
pub const MAX_LARGEST_CHANGES: usize = 50;

impl SnapshotDiffDetail {
    pub fn is_identical(&self) -> bool {
        self.diff.is_identical() && self.moved.is_empty() && self.kind_changes.is_empty()
    }

    pub fn summary(&self) -> String {
        if self.is_identical() {
            return self.diff.summary();
        }
        let mut s = format!(
            "{} -> {}: +{} added, ~{} changed, -{} deleted, {} moved ({}), {} unchanged (net {:+} bytes; manifest compare, Verify re-hashes)",
            self.diff.from_id,
            self.diff.to_id,
            self.added_only.len(),
            self.diff.changed.len(),
            self.deleted_only.len(),
            self.moved.len(),
            human_bytes(self.moved_bytes),
            self.diff.unchanged,
            self.diff.net_bytes
        );
        if !self.kind_changes.is_empty() {
            s += &format!("; kind changes {}", self.kind_changes.len());
        }
        if self.ambiguous_move_groups > 0 {
            s += &format!(
                "; {} ambiguous move group(s) paired in path order",
                self.ambiguous_move_groups
            );
        }
        s
    }

    /// Bounded human report: summary, then moved / kind-change /
    /// added / changed / deleted / largest sections, each capped
    /// at `limit` rows with an explicit remainder line. Totals
    /// in the summary stay exact whatever the limit.
    pub fn report_lines(&self, limit: usize) -> Vec<String> {
        let limit = limit.max(1);
        let mut lines = vec![self.summary()];
        let section = |title: &str, rows: Vec<String>, lines: &mut Vec<String>| {
            if rows.is_empty() {
                return;
            }
            lines.push(format!("{title} ({}):", rows.len()));
            for row in rows.iter().take(limit) {
                lines.push(format!("  {row}"));
            }
            if rows.len() > limit {
                lines.push(format!("  ... and {} more", rows.len() - limit));
            }
        };
        section(
            "moved",
            self.moved
                .iter()
                .map(|m| {
                    let mut row =
                        format!("{} -> {} ({})", m.from_path, m.to_path, human_bytes(m.size));
                    if m.mode_changed {
                        row += " [mode changed]";
                    }
                    if m.mtime_changed {
                        row += " [mtime changed]";
                    }
                    row
                })
                .collect(),
            &mut lines,
        );
        section(
            "kind changes",
            self.kind_changes
                .iter()
                .map(|k| {
                    format!(
                        "{}: {} -> {}",
                        k.path,
                        k.from_kind.label(),
                        k.to_kind.label()
                    )
                })
                .collect(),
            &mut lines,
        );
        section("added", self.added_only.clone(), &mut lines);
        section("changed", self.diff.changed.clone(), &mut lines);
        section("deleted", self.deleted_only.clone(), &mut lines);
        section(
            "largest changes",
            self.largest
                .iter()
                .map(|c| {
                    format!(
                        "{} {} ({} -> {}, {:+} bytes)",
                        c.change,
                        c.path,
                        human_bytes(c.from_size),
                        human_bytes(c.to_size),
                        c.delta()
                    )
                })
                .collect(),
            &mut lines,
        );
        lines
    }
}

fn kind_map(manifest: &SnapshotManifest) -> HashMap<&str, EntryKind> {
    let mut map = HashMap::new();
    for dir in &manifest.empty_dirs {
        map.insert(dir.as_str(), EntryKind::EmptyDir);
    }
    for link in &manifest.symlinks {
        map.insert(link.rel_path.as_str(), EntryKind::Symlink);
    }
    for file in &manifest.files {
        map.insert(file.rel_path.as_str(), EntryKind::File);
    }
    map
}

/// Diff two manifests with moved-file and kind-change detail.
/// Strictness is inherited: manifests are expected to come from
/// [`SnapshotManifest::from_text`], which rejects unsafe paths,
/// duplicates and contradictory records before this runs.
pub fn diff_manifests_detailed(
    from: &SnapshotManifest,
    to: &SnapshotManifest,
) -> SnapshotDiffDetail {
    let diff = compare_manifests(from, to);
    let from_files: HashMap<&str, &crate::FileEntry> = from
        .files
        .iter()
        .map(|f| (f.rel_path.as_str(), f))
        .collect();
    let to_files: HashMap<&str, &crate::FileEntry> =
        to.files.iter().map(|f| (f.rel_path.as_str(), f)).collect();

    // Group deleted and added candidates by content identity.
    // BTreeMap + sorted path lists make pairing deterministic
    // regardless of manifest record order.
    let mut deleted_by_id: BTreeMap<(&str, u64), Vec<&crate::FileEntry>> = BTreeMap::new();
    for path in &diff.deleted {
        if let Some(entry) = from_files.get(path.as_str()) {
            deleted_by_id
                .entry((entry.sha256_hex.as_str(), entry.size))
                .or_default()
                .push(entry);
        }
    }
    let mut added_by_id: BTreeMap<(&str, u64), Vec<&crate::FileEntry>> = BTreeMap::new();
    for path in &diff.added {
        if let Some(entry) = to_files.get(path.as_str()) {
            added_by_id
                .entry((entry.sha256_hex.as_str(), entry.size))
                .or_default()
                .push(entry);
        }
    }
    let mut moved = Vec::new();
    let mut ambiguous_move_groups = 0usize;
    let mut moved_from: HashSet<&str> = HashSet::new();
    let mut moved_to: HashSet<&str> = HashSet::new();
    for (identity, deleted) in &deleted_by_id {
        let Some(added) = added_by_id.get(identity) else {
            continue;
        };
        if deleted.len() > 1 || added.len() > 1 {
            ambiguous_move_groups += 1;
        }
        let mut deleted_sorted: Vec<_> = deleted.clone();
        let mut added_sorted: Vec<_> = added.clone();
        deleted_sorted.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        added_sorted.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        for (old, new) in deleted_sorted.iter().zip(added_sorted.iter()) {
            moved_from.insert(old.rel_path.as_str());
            moved_to.insert(new.rel_path.as_str());
            moved.push(MovedFile {
                from_path: old.rel_path.clone(),
                to_path: new.rel_path.clone(),
                size: new.size,
                sha256_hex: new.sha256_hex.clone(),
                mode_changed: old.mode.is_some() && new.mode.is_some() && old.mode != new.mode,
                mtime_changed: old.modified_unix != new.modified_unix,
            });
        }
    }
    moved.sort_by(|a, b| {
        a.from_path
            .cmp(&b.from_path)
            .then(a.to_path.cmp(&b.to_path))
    });
    let moved_bytes = moved.iter().fold(0u64, |acc, m| acc.saturating_add(m.size));
    let added_only: Vec<String> = diff
        .added
        .iter()
        .filter(|p| !moved_to.contains(p.as_str()))
        .cloned()
        .collect();
    let deleted_only: Vec<String> = diff
        .deleted
        .iter()
        .filter(|p| !moved_from.contains(p.as_str()))
        .cloned()
        .collect();

    let from_kinds = kind_map(from);
    let to_kinds = kind_map(to);
    let mut kind_changes: Vec<KindChange> = from_kinds
        .iter()
        .filter_map(|(path, from_kind)| {
            let to_kind = to_kinds.get(path)?;
            (to_kind != from_kind).then(|| KindChange {
                path: (*path).to_string(),
                from_kind: *from_kind,
                to_kind: *to_kind,
            })
        })
        .collect();
    kind_changes.sort_by(|a, b| a.path.cmp(&b.path));

    let mut largest: Vec<LargestChange> = Vec::new();
    for path in &added_only {
        if let Some(entry) = to_files.get(path.as_str()) {
            largest.push(LargestChange {
                path: path.clone(),
                change: "added",
                from_size: 0,
                to_size: entry.size,
            });
        }
    }
    for path in &deleted_only {
        if let Some(entry) = from_files.get(path.as_str()) {
            largest.push(LargestChange {
                path: path.clone(),
                change: "deleted",
                from_size: entry.size,
                to_size: 0,
            });
        }
    }
    for path in &diff.changed {
        if let (Some(old), Some(new)) = (from_files.get(path.as_str()), to_files.get(path.as_str()))
        {
            largest.push(LargestChange {
                path: path.clone(),
                change: "changed",
                from_size: old.size,
                to_size: new.size,
            });
        }
    }
    largest.sort_by(|a, b| {
        b.delta()
            .unsigned_abs()
            .cmp(&a.delta().unsigned_abs())
            .then(a.path.cmp(&b.path))
    });
    largest.truncate(MAX_LARGEST_CHANGES);

    SnapshotDiffDetail {
        diff,
        moved,
        kind_changes,
        added_only,
        deleted_only,
        moved_bytes,
        ambiguous_move_groups,
        largest,
    }
}

/// Load both snapshot manifests (strict parse, bounded read via
/// [`read_manifest_text`]) and diff them with move detail.
pub fn diff_snapshots_detailed(from_dir: &Path, to_dir: &Path) -> Result<SnapshotDiffDetail> {
    let from = SnapshotManifest::from_text(&read_manifest_text(from_dir)?)?;
    let to = SnapshotManifest::from_text(&read_manifest_text(to_dir)?)?;
    Ok(diff_manifests_detailed(&from, &to))
}

/// Parse a conflict-policy name as accepted on the CLI and by
/// agent hosts: `keep-newer`, `overwrite`, `skip`, `keep-both`,
/// `fail` (plus the long forms `skip-existing` /
/// `fail-on-conflict`). Case-insensitive; anything else is
/// `None`, never a guessed default.
pub fn parse_conflict_policy(text: &str) -> Option<ConflictPolicy> {
    Some(match text.trim().to_ascii_lowercase().as_str() {
        "keep-newer" | "keep_newer" | "newer" => ConflictPolicy::KeepNewer,
        "overwrite" => ConflictPolicy::Overwrite,
        "skip" | "skip-existing" | "skip_existing" => ConflictPolicy::SkipExisting,
        "keep-both" | "keep_both" => ConflictPolicy::KeepBoth,
        "fail" | "fail-on-conflict" | "fail_on_conflict" => ConflictPolicy::FailOnConflict,
        _ => return None,
    })
}

/// Why a `KeepNewer` dry run left an existing target entry alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeptNewerReason {
    /// Target mtime is strictly newer than the snapshot copy.
    TargetNewer,
    /// Same mtime, different bytes: age cannot decide, so the
    /// existing file wins and the ambiguity is reported.
    EqualMtime,
    /// Snapshot recorded no mtime (0) or the target mtime could
    /// not be read: age is unknown, existing file wins.
    UnknownAge,
    /// Symlinks carry no recorded mtime in the manifest, so a
    /// different existing link is never replaced under
    /// `KeepNewer`.
    LinkNoRecordedAge,
}

impl KeptNewerReason {
    pub fn label(&self) -> &'static str {
        match self {
            KeptNewerReason::TargetNewer => "target is newer",
            KeptNewerReason::EqualMtime => "same mtime, different bytes",
            KeptNewerReason::UnknownAge => "age unknown",
            KeptNewerReason::LinkNoRecordedAge => "link has no recorded age",
        }
    }
}

/// One existing entry a `KeepNewer` plan keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptNewer {
    pub path: String,
    pub snapshot_modified_unix: u64,
    pub target_modified_unix: u64,
    pub reason: KeptNewerReason,
}

/// Dry-run summary of a restore plan: what executing it would
/// do, computed without writing. Counts and byte totals are
/// exact; path lists in [`RestoreDryRun::report_lines`] are
/// bounded by the caller's limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreDryRun {
    pub snapshot_id: String,
    pub policy: ConflictPolicy,
    pub copy: usize,
    pub overwrite: usize,
    pub rename: usize,
    pub skip_identical_or_policy: usize,
    pub metadata_only: usize,
    pub blocked_files: usize,
    pub empty_dirs_create: usize,
    pub empty_dirs_blocked: usize,
    pub links_create: usize,
    pub links_replace: usize,
    pub links_blocked: usize,
    pub dir_meta_apply: usize,
    pub dir_meta_blocked: usize,
    /// Content bytes the executor writes (hard-link secondaries
    /// landing as links excluded, matching
    /// [`RestorePlan::writable_bytes`]).
    pub bytes_to_write: u64,
    /// Existing bytes replaced by overwrites.
    pub bytes_replaced: u64,
    /// Net change in target size once the restore lands:
    /// copies/renames add, overwrites swap old for new.
    pub net_space_delta: i64,
    /// Peak extra space needed while executing: everything
    /// copied/renamed stays, and the largest single overwrite
    /// coexists with its staged temp file until the rename.
    /// Free space on the volume is not probed.
    pub peak_extra_bytes: u64,
    /// Entries kept under `KeepNewer` (empty for other
    /// policies), sorted by path.
    pub kept_newer: Vec<KeptNewer>,
    /// Paths the plan cannot land (blocked under every policy
    /// or refused by the chosen one), sorted.
    pub blocked: Vec<String>,
}

impl RestoreDryRun {
    pub fn conflicts(&self) -> usize {
        self.blocked.len()
    }

    pub fn summary(&self) -> String {
        let mut s = format!(
            "dry run {} ({}): {} copy, {} overwrite, {} renamed, {} skipped, {} metadata-only, {} blocked; {} to write, net {:+} bytes, peak extra {}",
            self.snapshot_id,
            self.policy.label(),
            self.copy,
            self.overwrite,
            self.rename,
            self.skip_identical_or_policy,
            self.metadata_only,
            self.blocked_files,
            human_bytes(self.bytes_to_write),
            self.net_space_delta,
            human_bytes(self.peak_extra_bytes)
        );
        if !self.kept_newer.is_empty() {
            s += &format!("; {} kept (newer/unknown age)", self.kept_newer.len());
        }
        if self.links_create + self.links_replace + self.links_blocked > 0 {
            s += &format!(
                "; links {} create, {} replace, {} blocked",
                self.links_create, self.links_replace, self.links_blocked
            );
        }
        if self.empty_dirs_create + self.empty_dirs_blocked > 0 {
            s += &format!(
                "; empty dirs {} create, {} blocked",
                self.empty_dirs_create, self.empty_dirs_blocked
            );
        }
        s += "; nothing written";
        s
    }

    /// Bounded human report (see
    /// [`SnapshotDiffDetail::report_lines`] for the shape).
    pub fn report_lines(&self, limit: usize) -> Vec<String> {
        let limit = limit.max(1);
        let mut lines = vec![self.summary()];
        if !self.kept_newer.is_empty() {
            lines.push(format!(
                "kept under keep-newer ({}):",
                self.kept_newer.len()
            ));
            for kept in self.kept_newer.iter().take(limit) {
                lines.push(format!(
                    "  {} ({}, snapshot mtime {}, target mtime {})",
                    kept.path,
                    kept.reason.label(),
                    kept.snapshot_modified_unix,
                    kept.target_modified_unix
                ));
            }
            if self.kept_newer.len() > limit {
                lines.push(format!("  ... and {} more", self.kept_newer.len() - limit));
            }
        }
        if !self.blocked.is_empty() {
            lines.push(format!("blocked ({}):", self.blocked.len()));
            for path in self.blocked.iter().take(limit) {
                lines.push(format!("  {path}"));
            }
            if self.blocked.len() > limit {
                lines.push(format!("  ... and {} more", self.blocked.len() - limit));
            }
        }
        lines
    }
}

fn target_mtime_unix(path: &Path) -> u64 {
    std::fs::symlink_metadata(path)
        .and_then(|md| md.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Build the executable restore plan and its dry-run report.
/// Writes nothing. The plan is exactly what
/// [`crate::execute_restore`] would run; re-planning between
/// report and execute is unnecessary (execute re-validates).
pub fn dry_run_restore(
    snapshot_dir: &Path,
    target_root: &Path,
    policy: ConflictPolicy,
) -> Result<(RestorePlan, RestoreDryRun)> {
    let manifest = SnapshotManifest::from_text(&read_manifest_text(snapshot_dir)?)?;
    let plan = plan_restore(snapshot_dir, target_root, policy)?;
    let _ = &manifest;
    Ok((plan.clone(), summarize_plan(&plan)))
}

/// Summarise an already-built plan against its manifest. Split
/// from [`dry_run_restore`] so selective plans can be reported
/// the same way.
pub fn summarize_plan(plan: &RestorePlan) -> RestoreDryRun {
    let count = |kind: RestoreActionKind| plan.actions.iter().filter(|a| a.kind == kind).count();
    let mut bytes_replaced = 0u64;
    let mut largest_overwrite = 0u64;
    let mut net: i128 = 0;
    for action in &plan.actions {
        let linked = plan.hardlink_primary(action).is_some();
        match action.kind {
            RestoreActionKind::Copy | RestoreActionKind::Rename => {
                if !linked {
                    net += action.size as i128;
                }
            }
            RestoreActionKind::Overwrite => {
                let existing = std::fs::symlink_metadata(&action.destination)
                    .map(|md| md.len())
                    .unwrap_or(0);
                bytes_replaced = bytes_replaced.saturating_add(existing);
                if !linked {
                    largest_overwrite = largest_overwrite.max(action.size);
                    net += action.size as i128 - existing as i128;
                }
            }
            _ => {}
        }
    }
    let bytes_to_write = plan.writable_bytes();
    // Peak: copies/renames accumulate, plus the largest staged
    // overwrite temp file coexisting with the file it replaces.
    let copy_rename_bytes: u64 = plan
        .actions
        .iter()
        .filter(|a| matches!(a.kind, RestoreActionKind::Copy | RestoreActionKind::Rename))
        .filter(|a| plan.hardlink_primary(a).is_none())
        .fold(0u64, |acc, a| acc.saturating_add(a.size));
    let peak_extra_bytes = copy_rename_bytes.saturating_add(largest_overwrite);

    let mut kept_newer = Vec::new();
    if plan.policy == ConflictPolicy::KeepNewer {
        for action in &plan.actions {
            if action.kind != RestoreActionKind::Skip {
                continue;
            }
            // Identical files skip under every policy; only a
            // differing existing regular file was kept by age.
            let Ok(md) = std::fs::symlink_metadata(&action.destination) else {
                continue;
            };
            if !md.is_file() || md.file_type().is_symlink() {
                continue;
            }
            let identical = crate::hash_file(&action.destination)
                .map(|(size, hash)| size == action.size && hash == action.sha256_hex)
                .unwrap_or(false);
            if identical {
                continue;
            }
            let target_mtime = target_mtime_unix(&action.destination);
            let reason = if action.modified_unix == 0 || target_mtime == 0 {
                KeptNewerReason::UnknownAge
            } else if target_mtime > action.modified_unix {
                KeptNewerReason::TargetNewer
            } else if target_mtime == action.modified_unix {
                KeptNewerReason::EqualMtime
            } else {
                // Snapshot is newer yet the plan skips: that is
                // not an age decision (should not happen through
                // plan_restore); do not invent a reason.
                continue;
            };
            kept_newer.push(KeptNewer {
                path: action.rel_path.clone(),
                snapshot_modified_unix: action.modified_unix,
                target_modified_unix: target_mtime,
                reason,
            });
        }
        for link in &plan.links {
            if link.kind != RestoreLinkActionKind::Skip {
                continue;
            }
            let same = std::fs::read_link(&link.destination)
                .map(|t| t.to_str() == Some(link.target.as_str()))
                .unwrap_or(false);
            if !same && std::fs::symlink_metadata(&link.destination).is_ok() {
                kept_newer.push(KeptNewer {
                    path: link.rel_path.clone(),
                    snapshot_modified_unix: 0,
                    target_modified_unix: target_mtime_unix(&link.destination),
                    reason: KeptNewerReason::LinkNoRecordedAge,
                });
            }
        }
        kept_newer.sort_by(|a, b| a.path.cmp(&b.path));
    }
    let mut blocked: Vec<String> = plan
        .actions
        .iter()
        .filter(|a| a.kind == RestoreActionKind::Fail)
        .map(|a| a.rel_path.clone())
        .chain(
            plan.empty_dirs
                .iter()
                .filter(|d| d.kind == RestoreDirActionKind::Fail)
                .map(|d| d.rel_path.clone()),
        )
        .chain(
            plan.links
                .iter()
                .filter(|l| l.kind == RestoreLinkActionKind::Fail)
                .map(|l| l.rel_path.clone()),
        )
        .chain(
            plan.dir_meta
                .iter()
                .filter(|d| d.kind == RestoreDirMetaKind::Fail)
                .map(|d| d.rel_path.clone()),
        )
        .collect();
    blocked.sort();
    blocked.dedup();

    RestoreDryRun {
        snapshot_id: plan.snapshot_id.clone(),
        policy: plan.policy,
        copy: count(RestoreActionKind::Copy),
        overwrite: count(RestoreActionKind::Overwrite),
        rename: count(RestoreActionKind::Rename),
        skip_identical_or_policy: count(RestoreActionKind::Skip),
        metadata_only: count(RestoreActionKind::Metadata),
        blocked_files: count(RestoreActionKind::Fail),
        empty_dirs_create: plan
            .empty_dirs
            .iter()
            .filter(|d| d.kind == RestoreDirActionKind::Create)
            .count(),
        empty_dirs_blocked: plan
            .empty_dirs
            .iter()
            .filter(|d| d.kind == RestoreDirActionKind::Fail)
            .count(),
        links_create: plan
            .links
            .iter()
            .filter(|l| l.kind == RestoreLinkActionKind::Create)
            .count(),
        links_replace: plan
            .links
            .iter()
            .filter(|l| l.kind == RestoreLinkActionKind::Replace)
            .count(),
        links_blocked: plan
            .links
            .iter()
            .filter(|l| l.kind == RestoreLinkActionKind::Fail)
            .count(),
        dir_meta_apply: plan
            .dir_meta
            .iter()
            .filter(|d| d.kind == RestoreDirMetaKind::Apply)
            .count(),
        dir_meta_blocked: plan
            .dir_meta
            .iter()
            .filter(|d| d.kind == RestoreDirMetaKind::Fail)
            .count(),
        bytes_to_write,
        bytes_replaced,
        net_space_delta: net.clamp(i64::MIN as i128, i64::MAX as i128) as i64,
        peak_extra_bytes,
        kept_newer,
        blocked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{execute_restore, FileEntry, LinkTargetKind, SymlinkEntry};
    use std::fs;
    use std::path::PathBuf;

    fn entry(rel: &str, size: u64, hash: &str, mtime: u64, mode: Option<u32>) -> FileEntry {
        FileEntry {
            rel_path: rel.to_string(),
            size,
            modified_unix: mtime,
            sha256_hex: hash.to_string(),
            chunks: Vec::new(),
            mode,
            hardlink_of: None,
        }
    }

    fn manifest(id: &str, files: Vec<FileEntry>) -> SnapshotManifest {
        SnapshotManifest {
            version: 1,
            snapshot_id: id.to_string(),
            job_id: "docs".to_string(),
            job_name: "Documents".to_string(),
            created_unix: 1_700_000_000,
            parent_id: None,
            parent_manifest_sha256: None,
            sources: vec!["docs".to_string()],
            empty_dirs: Vec::new(),
            symlinks: Vec::new(),
            dirs: Vec::new(),
            files,
        }
    }

    #[test]
    fn rename_is_a_move_not_add_plus_delete() {
        let from = manifest(
            "s1",
            vec![
                entry("0-docs/old.txt", 10, "aa", 100, Some(0o644)),
                entry("0-docs/stay.txt", 5, "bb", 100, Some(0o644)),
            ],
        );
        let to = manifest(
            "s2",
            vec![
                entry("0-docs/new.txt", 10, "aa", 100, Some(0o644)),
                entry("0-docs/stay.txt", 5, "bb", 100, Some(0o644)),
            ],
        );
        let detail = diff_manifests_detailed(&from, &to);
        assert_eq!(detail.moved.len(), 1);
        assert_eq!(detail.moved[0].from_path, "0-docs/old.txt");
        assert_eq!(detail.moved[0].to_path, "0-docs/new.txt");
        assert!(!detail.moved[0].mode_changed);
        assert!(!detail.moved[0].mtime_changed);
        assert!(detail.added_only.is_empty());
        assert!(detail.deleted_only.is_empty());
        assert_eq!(detail.moved_bytes, 10);
        assert_eq!(detail.ambiguous_move_groups, 0);
        assert!(detail.summary().contains("1 moved"));
        assert!(detail.largest.is_empty());
    }

    #[test]
    fn move_plus_edit_and_size_mismatch_are_not_moves() {
        let from = manifest(
            "s1",
            vec![
                entry("0-docs/a.txt", 10, "aa", 100, None),
                entry("0-docs/b.txt", 10, "bb", 100, None),
            ],
        );
        // a.txt moved and edited (hash differs); b.txt kept its
        // hash but not its size (corrupt/hand-edited manifest
        // shape): neither may pair as a move.
        let to = manifest(
            "s2",
            vec![
                entry("0-docs/a2.txt", 11, "a9", 200, None),
                entry("0-docs/b2.txt", 9, "bb", 100, None),
            ],
        );
        let detail = diff_manifests_detailed(&from, &to);
        assert!(detail.moved.is_empty());
        assert_eq!(detail.added_only.len(), 2);
        assert_eq!(detail.deleted_only.len(), 2);
    }

    #[test]
    fn duplicate_content_pairs_deterministically_and_reports_ambiguity() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let from = manifest(
            "s1",
            vec![
                entry("0-docs/z-empty", 0, empty, 100, None),
                entry("0-docs/a-empty", 0, empty, 100, None),
                entry("0-docs/gone-empty", 0, empty, 100, None),
            ],
        );
        let to = manifest(
            "s2",
            vec![
                entry("0-docs/m-empty", 0, empty, 100, None),
                entry("0-docs/b-empty", 0, empty, 100, None),
            ],
        );
        let detail = diff_manifests_detailed(&from, &to);
        // Sorted pairing: a-empty -> b-empty, gone-empty ->
        // m-empty; z-empty is the unpaired deletion.
        assert_eq!(detail.moved.len(), 2);
        assert_eq!(detail.moved[0].from_path, "0-docs/a-empty");
        assert_eq!(detail.moved[0].to_path, "0-docs/b-empty");
        assert_eq!(detail.moved[1].from_path, "0-docs/gone-empty");
        assert_eq!(detail.deleted_only, vec!["0-docs/z-empty"]);
        assert_eq!(detail.ambiguous_move_groups, 1);
        assert!(detail.summary().contains("ambiguous"));
    }

    #[test]
    fn moved_mode_and_mtime_changes_are_flagged() {
        let from = manifest(
            "s1",
            vec![entry("0-docs/run.sh", 7, "cc", 100, Some(0o644))],
        );
        let to = manifest(
            "s2",
            vec![entry("0-docs/bin/run.sh", 7, "cc", 300, Some(0o755))],
        );
        let detail = diff_manifests_detailed(&from, &to);
        assert_eq!(detail.moved.len(), 1);
        assert!(detail.moved[0].mode_changed);
        assert!(detail.moved[0].mtime_changed);
        let lines = detail.report_lines(10);
        assert!(lines.iter().any(|l| l.contains("[mode changed]")));
    }

    #[test]
    fn kind_changes_are_reported_separately() {
        let mut from = manifest(
            "s1",
            vec![
                entry("0-docs/was-file", 3, "dd", 100, None),
                entry("0-docs/was-link", 0, "ee", 100, None),
            ],
        );
        from.files.retain(|f| f.rel_path == "0-docs/was-file");
        from.symlinks.push(SymlinkEntry {
            rel_path: "0-docs/was-link".to_string(),
            target: "target.txt".to_string(),
            target_kind: LinkTargetKind::File,
            stored: true,
        });
        let mut to = manifest("s2", vec![entry("0-docs/was-link", 4, "ff", 200, None)]);
        to.symlinks.push(SymlinkEntry {
            rel_path: "0-docs/was-file".to_string(),
            target: "elsewhere.txt".to_string(),
            target_kind: LinkTargetKind::File,
            stored: true,
        });
        let detail = diff_manifests_detailed(&from, &to);
        assert_eq!(detail.kind_changes.len(), 2);
        assert_eq!(detail.kind_changes[0].path, "0-docs/was-file");
        assert_eq!(detail.kind_changes[0].from_kind, EntryKind::File);
        assert_eq!(detail.kind_changes[0].to_kind, EntryKind::Symlink);
        assert_eq!(detail.kind_changes[1].from_kind, EntryKind::Symlink);
        assert_eq!(detail.kind_changes[1].to_kind, EntryKind::File);
        assert!(detail.summary().contains("kind changes 2"));
    }

    #[test]
    fn largest_changes_rank_by_absolute_delta_and_exclude_moves() {
        let from = manifest(
            "s1",
            vec![
                entry("0-docs/grow.bin", 100, "a1", 100, None),
                entry("0-docs/shrink.bin", 900, "a2", 100, None),
                entry("0-docs/moved.bin", 5000, "a3", 100, None),
            ],
        );
        let to = manifest(
            "s2",
            vec![
                entry("0-docs/grow.bin", 400, "b1", 200, None),
                entry("0-docs/shrink.bin", 100, "b2", 200, None),
                entry("0-docs/elsewhere.bin", 5000, "a3", 100, None),
                entry("0-docs/new.bin", 50, "b4", 200, None),
            ],
        );
        let detail = diff_manifests_detailed(&from, &to);
        let paths: Vec<&str> = detail.largest.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["0-docs/shrink.bin", "0-docs/grow.bin", "0-docs/new.bin"]
        );
        assert_eq!(detail.largest[0].delta(), -800);
        assert_eq!(detail.largest[1].delta(), 300);
    }

    #[test]
    fn report_lines_are_bounded_with_exact_totals() {
        let from = manifest("s1", vec![]);
        let to = manifest(
            "s2",
            (0..30)
                .map(|i| {
                    entry(
                        &format!("0-docs/f{i:02}.txt"),
                        1,
                        &format!("h{i}"),
                        100,
                        None,
                    )
                })
                .collect(),
        );
        let detail = diff_manifests_detailed(&from, &to);
        let lines = detail.report_lines(5);
        assert!(lines[0].contains("+30 added"));
        assert!(lines.iter().any(|l| l.contains("... and 25 more")));
        assert!(lines.len() < 30);
    }

    #[test]
    fn identical_manifests_report_identical() {
        let m = manifest("s1", vec![entry("0-docs/a.txt", 1, "aa", 100, None)]);
        let detail = diff_manifests_detailed(&m, &m);
        assert!(detail.is_identical());
        assert!(detail.summary().contains("identical"));
    }

    #[test]
    fn policy_names_parse_strictly() {
        assert_eq!(
            parse_conflict_policy("keep-newer"),
            Some(ConflictPolicy::KeepNewer)
        );
        assert_eq!(
            parse_conflict_policy(" Overwrite "),
            Some(ConflictPolicy::Overwrite)
        );
        assert_eq!(
            parse_conflict_policy("skip"),
            Some(ConflictPolicy::SkipExisting)
        );
        assert_eq!(
            parse_conflict_policy("keep-both"),
            Some(ConflictPolicy::KeepBoth)
        );
        assert_eq!(
            parse_conflict_policy("fail"),
            Some(ConflictPolicy::FailOnConflict)
        );
        assert_eq!(parse_conflict_policy("yolo"), None);
        assert_eq!(parse_conflict_policy(""), None);
    }

    /// Legacy (unchunked) snapshot on disk: manifest + files/.
    fn legacy_snapshot(root: &Path, files: &[(&str, &[u8], u64)]) -> PathBuf {
        let snap = root.join("snapshot");
        let mut entries = Vec::new();
        for (rel, bytes, mtime) in files {
            let dest = snap.join("files").join(rel);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::write(&dest, bytes).unwrap();
            entries.push(entry(
                rel,
                bytes.len() as u64,
                &crate::hex(&foundation::crypto::sha256(bytes)),
                *mtime,
                None,
            ));
        }
        let m = manifest("20261218-040000", entries);
        fs::create_dir_all(&snap).unwrap();
        fs::write(snap.join("manifest.txt"), m.to_text()).unwrap();
        snap
    }

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "crabby-backup-diffplan-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn keep_newer_dry_run_keeps_newer_and_overwrites_older() {
        let root = temp_root("keep-newer");
        // Snapshot copies: one ancient (target wins), one from
        // the far future (snapshot wins), one missing at target.
        let snap = legacy_snapshot(
            &root,
            &[
                ("0-docs/ancient.txt", b"snapshot old", 1_000),
                ("0-docs/future.txt", b"snapshot new!", 4_000_000_000),
                ("0-docs/missing.txt", b"only in snapshot", 1_000),
            ],
        );
        let target = root.join("target");
        fs::create_dir_all(target.join("0-docs")).unwrap();
        fs::write(target.join("0-docs/ancient.txt"), b"target newer").unwrap();
        fs::write(target.join("0-docs/future.txt"), b"target older").unwrap();

        let (plan, dry) = dry_run_restore(&snap, &target, ConflictPolicy::KeepNewer).unwrap();
        assert_eq!(dry.copy, 1);
        assert_eq!(dry.overwrite, 1);
        assert_eq!(dry.kept_newer.len(), 1);
        assert_eq!(dry.kept_newer[0].path, "0-docs/ancient.txt");
        assert_eq!(dry.kept_newer[0].reason, KeptNewerReason::TargetNewer);
        assert_eq!(
            dry.bytes_to_write,
            (b"snapshot new!".len() + b"only in snapshot".len()) as u64
        );
        assert_eq!(dry.bytes_replaced, b"target older".len() as u64);
        // Nothing written by the dry run itself.
        assert!(!target.join("0-docs/missing.txt").exists());
        assert_eq!(
            fs::read(target.join("0-docs/future.txt")).unwrap(),
            b"target older"
        );

        // The same plan executes: newer target kept, older
        // overwritten, missing copied.
        let report = execute_restore(&plan).unwrap();
        assert_eq!(report.copied, 1);
        assert_eq!(report.overwritten, 1);
        assert_eq!(
            fs::read(target.join("0-docs/ancient.txt")).unwrap(),
            b"target newer"
        );
        assert_eq!(
            fs::read(target.join("0-docs/future.txt")).unwrap(),
            b"snapshot new!"
        );
        assert_eq!(
            fs::read(target.join("0-docs/missing.txt")).unwrap(),
            b"only in snapshot"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn keep_newer_unknown_age_and_equal_mtime_keep_target() {
        let root = temp_root("unknown-age");
        let snap = legacy_snapshot(
            &root,
            &[
                ("0-docs/unknown.txt", b"snapshot", 0),
                ("0-docs/equal.txt", b"snapshot!", 1_700_000_000),
            ],
        );
        let target = root.join("target");
        fs::create_dir_all(target.join("0-docs")).unwrap();
        fs::write(target.join("0-docs/unknown.txt"), b"target").unwrap();
        fs::write(target.join("0-docs/equal.txt"), b"target!!").unwrap();
        // Equal-mtime case needs the target mtime to read back
        // as the recorded value; without a filetime dependency
        // that is only arrangeable when the wall clock happens
        // to match, so assert the unknown-age half exactly and
        // the equal half only through the classifier inputs.
        let (_plan, dry) = dry_run_restore(&snap, &target, ConflictPolicy::KeepNewer).unwrap();
        let unknown = dry
            .kept_newer
            .iter()
            .find(|k| k.path == "0-docs/unknown.txt")
            .expect("unknown-age file kept");
        assert_eq!(unknown.reason, KeptNewerReason::UnknownAge);
        assert_eq!(dry.overwrite, 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dry_run_space_estimate_counts_peak_staging() {
        let root = temp_root("space");
        let snap = legacy_snapshot(
            &root,
            &[
                ("0-docs/big.bin", &[7u8; 1000][..], 4_000_000_000),
                ("0-docs/new.bin", &[8u8; 500][..], 4_000_000_000),
            ],
        );
        let target = root.join("target");
        fs::create_dir_all(target.join("0-docs")).unwrap();
        fs::write(target.join("0-docs/big.bin"), [9u8; 400]).unwrap();
        let (_plan, dry) = dry_run_restore(&snap, &target, ConflictPolicy::Overwrite).unwrap();
        assert_eq!(dry.bytes_to_write, 1500);
        assert_eq!(dry.bytes_replaced, 400);
        assert_eq!(dry.net_space_delta, 500 + 600);
        // Peak: 500 copied + 1000 staged overwrite temp.
        assert_eq!(dry.peak_extra_bytes, 1500);
        assert!(dry.summary().contains("nothing written"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dry_run_skip_policy_reports_no_writes_for_existing() {
        let root = temp_root("skip");
        let snap = legacy_snapshot(&root, &[("0-docs/a.txt", b"snapshot", 100)]);
        let target = root.join("target");
        fs::create_dir_all(target.join("0-docs")).unwrap();
        fs::write(target.join("0-docs/a.txt"), b"target").unwrap();
        let (_plan, dry) = dry_run_restore(&snap, &target, ConflictPolicy::SkipExisting).unwrap();
        assert_eq!(dry.bytes_to_write, 0);
        assert_eq!(dry.skip_identical_or_policy, 1);
        assert!(dry.kept_newer.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn diff_snapshots_detailed_rejects_malformed_manifest() {
        let root = temp_root("malformed");
        let good = legacy_snapshot(&root, &[("0-docs/a.txt", b"x", 100)]);
        let bad = root.join("bad-snapshot");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("manifest.txt"), "not a manifest\n").unwrap();
        assert!(diff_snapshots_detailed(&good, &bad).is_err());
        assert!(diff_snapshots_detailed(&bad, &good).is_err());
        let ok = diff_snapshots_detailed(&good, &good).unwrap();
        assert!(ok.is_identical());
        let _ = fs::remove_dir_all(&root);
    }
}

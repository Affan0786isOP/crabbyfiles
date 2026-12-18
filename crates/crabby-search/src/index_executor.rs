//! Real executor for the index-maintenance planner.
//!
//! `index_maintenance` (Leap-13) decides purely: which roots
//! are fresh, stale, need rebuild, or must purge excluded
//! entries. This module is the half that touches the disk:
//!
//! - **Bounded root scan**: walks a root with entry/depth
//!   caps, never follows symlinks, records (relative path,
//!   size, mtime) per file, counts unreadable entries as
//!   errors instead of aborting, and reports truncation
//!   honestly when a cap hits.
//! - **Manifest**: the per-root index segment as plain text
//!   (`size\tmtime\trelpath` lines under a versioned header),
//!   saved atomically (write temp + rename) where the caller
//!   asks, loaded tolerantly (bad lines skipped and counted).
//! - **Diff**: added / changed (size or mtime) / removed /
//!   now-excluded, computed against the manifest; this feeds
//!   real `RootState` statistics back into the planner so
//!   plan -> execute -> re-plan converges.
//! - **Execute**: runs a `MaintenancePlan` root by root —
//!   Incremental merges the diff, FullRebuild replaces the
//!   manifest from a fresh scan, PurgeExcluded drops excluded
//!   entries without rescanning, Skip/Defer/Unavailable touch
//!   nothing and say why. Exclusion patterns are enforced at
//!   scan time too, so excluded files never enter a manifest
//!   in the first place (privacy at index time, per Leap-13).
//! - **Query**: term + `ext:` search over manifests with
//!   name-quality ranking, so an executed index is immediately
//!   answerable without the overlay. Content search stays in
//!   `file_search` (crabby-core index); this segment stores
//!   metadata only and labels itself as such.
//!
//! Honest limits: mtime+size change detection misses in-place
//! edits that preserve both (same blind spot `file_search`
//! documents; a full rebuild covers it). No watcher: the host
//! arms the planner's `next_run_at` timer. No telemetry; the
//! manifest contains only paths the user chose to index.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::index_maintenance::{
    exclusion_for, plan_index_maintenance, MaintenanceConditions, MaintenancePlan,
    MaintenancePolicy, RootAction, RootKind, RootState,
};

pub const MANIFEST_VERSION: u32 = 1;
pub const MAX_SCAN_ENTRIES: usize = 200_000;
pub const MAX_SCAN_DEPTH: usize = 24;
pub const MAX_REL_PATH_CHARS: usize = 1024;
pub const MAX_QUERY_RESULTS: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    /// Root-relative path, `/`-separated on every OS.
    pub rel_path: String,
    pub size: u64,
    pub mtime_unix: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub root_label: String,
    pub built_at_unix: i64,
    pub schema_version: u32,
    pub entries: BTreeMap<String, ManifestEntry>,
    /// Lines skipped as malformed on load (honesty counter).
    pub skipped_lines: usize,
}

impl Manifest {
    pub fn new(root_label: &str) -> Self {
        Self {
            root_label: root_label.to_string(),
            built_at_unix: 0,
            schema_version: MANIFEST_VERSION,
            entries: BTreeMap::new(),
            skipped_lines: 0,
        }
    }
    pub fn to_text(&self) -> String {
        let mut s = format!(
            "crabby-index-manifest\t{}\t{}\t{}\n",
            self.schema_version, self.built_at_unix, self.root_label
        );
        for e in self.entries.values() {
            s.push_str(&format!("{}\t{}\t{}\n", e.size, e.mtime_unix, e.rel_path));
        }
        s
    }
    pub fn from_text(text: &str) -> Manifest {
        let mut m = Manifest::default();
        let mut lines = text.lines();
        match lines.next() {
            Some(header) => {
                let parts: Vec<&str> = header.split('\t').collect();
                if parts.first() == Some(&"crabby-index-manifest") && parts.len() >= 4 {
                    m.schema_version = parts[1].parse().unwrap_or(0);
                    m.built_at_unix = parts[2].parse().unwrap_or(0);
                    m.root_label = parts[3].to_string();
                } else {
                    m.skipped_lines += 1;
                }
            }
            None => return m,
        }
        for line in lines {
            let mut parts = line.splitn(3, '\t');
            let parsed = (|| {
                let size: u64 = parts.next()?.parse().ok()?;
                let mtime: i64 = parts.next()?.parse().ok()?;
                let rel = parts.next()?;
                if rel.is_empty() || rel.chars().count() > MAX_REL_PATH_CHARS {
                    return None;
                }
                Some(ManifestEntry {
                    rel_path: rel.to_string(),
                    size,
                    mtime_unix: mtime,
                })
            })();
            match parsed {
                Some(e) => {
                    m.entries.insert(e.rel_path.clone(), e);
                }
                None => m.skipped_lines += 1,
            }
        }
        m
    }
    /// Atomic save: temp file in the same directory + rename,
    /// so a crash mid-write keeps the previous manifest.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("manifest.tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, path)
    }
    pub fn load(path: &Path) -> std::io::Result<Manifest> {
        Ok(Manifest::from_text(&std::fs::read_to_string(path)?))
    }
    pub fn total_bytes(&self) -> u64 {
        self.entries.values().map(|e| e.size).sum()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub entries: Vec<ManifestEntry>,
    pub dirs_visited: u64,
    pub error_entries: u64,
    /// Files skipped because an exclusion pattern matched.
    pub excluded_skipped: u64,
    pub symlinks_skipped: u64,
    /// True when a cap stopped the walk early.
    pub truncated: bool,
}

/// Bounded recursive scan. Excluded paths are pruned at
/// directory level when the pattern matches the directory
/// label, so `node_modules` costs one match, not a subtree.
pub fn scan_root(root: &Path, exclusion_patterns: &[String]) -> ScanReport {
    let mut report = ScanReport::default();
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, rel, depth)) = stack.pop() {
        report.dirs_visited += 1;
        let read = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => {
                report.error_entries += 1;
                continue;
            }
        };
        let mut children: Vec<_> = read.collect();
        // Deterministic order regardless of FS enumeration.
        children.sort_by_key(|c| c.as_ref().map(|e| e.file_name()).unwrap_or_default());
        for child in children {
            if report.entries.len() >= MAX_SCAN_ENTRIES {
                report.truncated = true;
                return report;
            }
            let Ok(entry) = child else {
                report.error_entries += 1;
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let child_rel = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let Ok(ft) = entry.file_type() else {
                report.error_entries += 1;
                continue;
            };
            if ft.is_symlink() {
                report.symlinks_skipped += 1;
                continue;
            }
            if exclusion_for(exclusion_patterns, &child_rel).is_some() {
                report.excluded_skipped += 1;
                continue;
            }
            if ft.is_dir() {
                if depth + 1 > MAX_SCAN_DEPTH {
                    report.truncated = true;
                    continue;
                }
                stack.push((entry.path(), child_rel, depth + 1));
            } else if ft.is_file() {
                if child_rel.chars().count() > MAX_REL_PATH_CHARS {
                    report.error_entries += 1;
                    continue;
                }
                match entry.metadata() {
                    Ok(md) => {
                        let mtime = md
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs() as i64)
                            .unwrap_or(0);
                        report.entries.push(ManifestEntry {
                            rel_path: child_rel,
                            size: md.len(),
                            mtime_unix: mtime,
                        });
                    }
                    Err(_) => report.error_entries += 1,
                }
            }
        }
    }
    report.entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    report
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestDiff {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    /// In the manifest but now covered by exclusion patterns.
    pub now_excluded: Vec<String>,
}

impl ManifestDiff {
    pub fn changed_total(&self) -> u64 {
        (self.added.len() + self.changed.len() + self.removed.len()) as u64
    }
    pub fn is_clean(&self) -> bool {
        self.changed_total() == 0 && self.now_excluded.is_empty()
    }
}

pub fn diff_manifest(
    manifest: &Manifest,
    scan: &ScanReport,
    exclusion_patterns: &[String],
) -> ManifestDiff {
    let mut diff = ManifestDiff::default();
    let scanned: BTreeMap<&str, &ManifestEntry> = scan
        .entries
        .iter()
        .map(|e| (e.rel_path.as_str(), e))
        .collect();
    for e in &scan.entries {
        match manifest.entries.get(&e.rel_path) {
            None => diff.added.push(e.rel_path.clone()),
            Some(old) if old.size != e.size || old.mtime_unix != e.mtime_unix => {
                diff.changed.push(e.rel_path.clone())
            }
            Some(_) => {}
        }
    }
    for rel in manifest.entries.keys() {
        if exclusion_for(exclusion_patterns, rel).is_some() {
            diff.now_excluded.push(rel.clone());
        } else if !scanned.contains_key(rel.as_str()) && !scan.truncated {
            // A truncated scan cannot prove absence; only a
            // complete scan may declare removals.
            diff.removed.push(rel.clone());
        }
    }
    diff
}

/// Real planner input for one root: scan + diff against the
/// stored manifest. This is what makes the planner's numbers
/// measured instead of caller-guessed.
pub fn root_state_from_disk(
    label: &str,
    kind: RootKind,
    root: &Path,
    manifest: &Manifest,
    exclusion_patterns: &[String],
) -> (RootState, ScanReport, ManifestDiff) {
    let available = root.is_dir();
    let scan = if available {
        scan_root(root, exclusion_patterns)
    } else {
        ScanReport::default()
    };
    let diff = diff_manifest(manifest, &scan, exclusion_patterns);
    let state = RootState {
        label: label.to_string(),
        kind,
        indexed_files: manifest.entries.len() as u64,
        changed_files: diff.changed_total(),
        error_files: scan.error_entries,
        excluded_indexed_files: diff.now_excluded.len() as u64,
        last_indexed_at: if manifest.built_at_unix > 0 {
            Some(manifest.built_at_unix)
        } else {
            None
        },
        schema_version: manifest.schema_version,
        recent_query_hits: 0,
        available,
    };
    (state, scan, diff)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootExecution {
    pub label: String,
    pub action: RootAction,
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub purged: usize,
    pub indexed_after: usize,
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecutionReport {
    pub roots: Vec<RootExecution>,
}

impl ExecutionReport {
    pub fn summary(&self) -> String {
        let acted = self
            .roots
            .iter()
            .filter(|r| {
                matches!(
                    r.action,
                    RootAction::Incremental | RootAction::FullRebuild | RootAction::PurgeExcluded
                )
            })
            .count();
        let total: usize = self.roots.iter().map(|r| r.indexed_after).sum();
        format!(
            "index execution: {} root(s), {} acted, {} entries indexed",
            self.roots.len(),
            acted,
            total
        )
    }
}

/// One root the executor manages: where it lives, where its
/// manifest persists, and the in-memory manifest itself.
pub struct ManagedRoot {
    pub label: String,
    pub kind: RootKind,
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    pub manifest: Manifest,
}

impl ManagedRoot {
    pub fn open(label: &str, kind: RootKind, root: PathBuf, manifest_path: PathBuf) -> Self {
        let manifest = Manifest::load(&manifest_path).unwrap_or_else(|_| Manifest::new(label));
        Self {
            label: label.to_string(),
            kind,
            root,
            manifest_path,
            manifest,
        }
    }
}

/// Plan + execute one maintenance run over managed roots.
/// Returns the plan that was executed (for display) and the
/// per-root results. Manifests persist only for roots that
/// acted; a save failure is reported in the root note and
/// the in-memory manifest still advances (next run re-diffs
/// against disk truth either way).
pub fn run_maintenance(
    roots: &mut [ManagedRoot],
    policy: &MaintenancePolicy,
    conditions: MaintenanceConditions,
) -> (MaintenancePlan, ExecutionReport) {
    // Measure every root first so the planner sees real stats.
    let mut measured = Vec::with_capacity(roots.len());
    for r in roots.iter() {
        measured.push(root_state_from_disk(
            &r.label,
            r.kind,
            &r.root,
            &r.manifest,
            &policy.exclusion_patterns,
        ));
    }
    let states: Vec<RootState> = measured.iter().map(|(s, _, _)| s.clone()).collect();
    let plan = plan_index_maintenance(&states, &conditions, policy);
    let mut report = ExecutionReport::default();

    for root_plan in &plan.roots {
        let Some(idx) = roots.iter().position(|r| r.label == root_plan.label) else {
            continue;
        };
        let (_, scan, diff) = &measured[idx];
        let root = &mut roots[idx];
        let mut exec = RootExecution {
            label: root.label.clone(),
            action: root_plan.action,
            added: 0,
            changed: 0,
            removed: 0,
            purged: 0,
            indexed_after: root.manifest.entries.len(),
            note: root_plan.reason.clone(),
        };
        let acted = match root_plan.action {
            RootAction::Incremental => {
                for e in &scan.entries {
                    root.manifest.entries.insert(e.rel_path.clone(), e.clone());
                }
                for rel in diff.removed.iter().chain(diff.now_excluded.iter()) {
                    root.manifest.entries.remove(rel);
                }
                exec.added = diff.added.len();
                exec.changed = diff.changed.len();
                exec.removed = diff.removed.len();
                exec.purged = diff.now_excluded.len();
                true
            }
            RootAction::FullRebuild => {
                root.manifest.entries = scan
                    .entries
                    .iter()
                    .map(|e| (e.rel_path.clone(), e.clone()))
                    .collect();
                exec.added = scan.entries.len();
                exec.purged = diff.now_excluded.len();
                if scan.truncated {
                    exec.note = format!(
                        "{} (scan truncated at {} entries; index is partial)",
                        root_plan.reason, MAX_SCAN_ENTRIES
                    );
                }
                true
            }
            RootAction::PurgeExcluded => {
                for rel in &diff.now_excluded {
                    root.manifest.entries.remove(rel);
                }
                exec.purged = diff.now_excluded.len();
                true
            }
            RootAction::SkipFresh | RootAction::Defer | RootAction::Unavailable => false,
        };
        if acted {
            root.manifest.built_at_unix = conditions.now;
            root.manifest.schema_version = MANIFEST_VERSION;
            root.manifest.root_label = root.label.clone();
            if let Err(e) = root.manifest.save(&root.manifest_path) {
                exec.note = format!("{} (manifest save failed: {e})", exec.note);
            }
        }
        exec.indexed_after = root.manifest.entries.len();
        report.roots.push(exec);
    }
    (plan, report)
}

// ---------- query over manifests ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexHit {
    pub root_label: String,
    pub rel_path: String,
    pub size: u64,
    pub mtime_unix: i64,
    pub score: i64,
}

/// Metadata query: whitespace terms must all match the path
/// (case-insensitive substring), `ext:pdf` filters extension.
/// Ranking: exact file-name match > name prefix > name
/// substring > path substring, then newest first.
pub fn query_manifests(roots: &[ManagedRoot], query: &str, limit: usize) -> Vec<IndexHit> {
    let limit = limit.clamp(1, MAX_QUERY_RESULTS);
    let mut terms: Vec<String> = Vec::new();
    let mut ext: Option<String> = None;
    for tok in query.split_whitespace().take(16) {
        if let Some(e) = tok.strip_prefix("ext:") {
            ext = Some(e.trim_start_matches('.').to_lowercase());
        } else {
            terms.push(tok.to_lowercase());
        }
    }
    let mut hits = Vec::new();
    for root in roots {
        for e in root.manifest.entries.values() {
            let path_l = e.rel_path.to_lowercase();
            let name_l = path_l.rsplit('/').next().unwrap_or(&path_l).to_string();
            if let Some(ext) = &ext {
                if !name_l.ends_with(&format!(".{ext}")) {
                    continue;
                }
            }
            if !terms.iter().all(|t| path_l.contains(t.as_str())) {
                continue;
            }
            let mut score: i64 = 0;
            for t in &terms {
                if name_l == *t {
                    score += 100;
                } else if name_l.starts_with(t.as_str()) {
                    score += 60;
                } else if name_l.contains(t.as_str()) {
                    score += 40;
                } else {
                    score += 10;
                }
            }
            hits.push(IndexHit {
                root_label: root.label.clone(),
                rel_path: e.rel_path.clone(),
                size: e.size,
                mtime_unix: e.mtime_unix,
                score,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(b.mtime_unix.cmp(&a.mtime_unix))
            .then(a.rel_path.cmp(&b.rel_path))
    });
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-index-executor-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn write(root: &Path, rel: &str, contents: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, contents).unwrap();
    }
    fn policy() -> MaintenancePolicy {
        MaintenancePolicy {
            stale_after_secs: 0, // everything is due
            ..Default::default()
        }
    }
    fn conditions(now: i64) -> MaintenanceConditions {
        MaintenanceConditions {
            now,
            ..Default::default()
        }
    }

    #[test]
    fn scan_diff_and_incremental_cycle() {
        let dir = temp_root("cycle");
        write(&dir, "docs/report.pdf", "hello");
        write(&dir, "docs/notes.txt", "notes");
        write(&dir, "src/main.rs", "fn main() {}");
        for i in 0..10 {
            write(&dir, &format!("filler/f{i}.txt"), "filler");
        }
        let manifest_path = dir.with_extension("index.manifest");
        let mut roots = vec![ManagedRoot::open(
            "home",
            RootKind::Documents,
            dir.clone(),
            manifest_path.clone(),
        )];
        let (_plan, report) = run_maintenance(&mut roots, &policy(), conditions(1_000));
        assert_eq!(report.roots[0].indexed_after, 13);
        assert!(manifest_path.exists());
        // Clean re-run: planner sees no changes.
        let (state, _scan, diff) =
            root_state_from_disk("home", RootKind::Documents, &dir, &roots[0].manifest, &[]);
        assert!(diff.is_clean(), "{diff:?}");
        assert_eq!(state.changed_files, 0);
        // Add + change + remove, then incremental.
        write(&dir, "docs/new.txt", "new");
        write(&dir, "docs/notes.txt", "notes, longer now");
        std::fs::remove_file(dir.join("src/main.rs")).unwrap();
        let (_plan, report) = run_maintenance(&mut roots, &policy(), conditions(2_000));
        let r = &report.roots[0];
        assert_eq!(r.action, RootAction::Incremental);
        assert_eq!((r.added, r.removed), (1, 1));
        assert_eq!(r.indexed_after, 13);
        assert!(roots[0].manifest.entries.contains_key("docs/new.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exclusions_never_enter_and_purge_works() {
        let dir = temp_root("excl");
        write(&dir, "keep.txt", "k");
        write(&dir, "node_modules/pkg/index.js", "x");
        write(&dir, "secret.key", "x");
        let mut pol = policy();
        pol.exclusion_patterns = vec!["node_modules".into(), "*.key".into()];
        let mut roots = vec![ManagedRoot::open(
            "home",
            RootKind::Documents,
            dir.clone(),
            dir.with_extension("m.manifest"),
        )];
        let (_p, report) = run_maintenance(&mut roots, &pol, conditions(1_000));
        assert_eq!(report.roots[0].indexed_after, 1);
        // Now index without exclusions, then re-add them: the
        // planner must purge, and purge must not need a rescan
        // of file contents.
        let mut roots = vec![ManagedRoot::open(
            "home",
            RootKind::Documents,
            dir.clone(),
            dir.with_extension("m2.manifest"),
        )];
        run_maintenance(&mut roots, &policy(), conditions(1_000));
        assert_eq!(roots[0].manifest.entries.len(), 3);
        let (_p, report) = run_maintenance(&mut roots, &pol, conditions(2_000));
        assert_eq!(report.roots[0].action, RootAction::PurgeExcluded);
        assert_eq!(report.roots[0].purged, 2);
        assert_eq!(roots[0].manifest.entries.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_round_trip_and_tolerance() {
        let mut m = Manifest::new("home");
        m.built_at_unix = 42;
        m.entries.insert(
            "a/b.txt".into(),
            ManifestEntry {
                rel_path: "a/b.txt".into(),
                size: 5,
                mtime_unix: 7,
            },
        );
        let back = Manifest::from_text(&m.to_text());
        assert_eq!(back.entries, m.entries);
        assert_eq!(back.built_at_unix, 42);
        let bad = Manifest::from_text("crabby-index-manifest\t1\t9\thome\ngarbage\n1\t2\tok.txt\n");
        assert_eq!(bad.entries.len(), 1);
        assert_eq!(bad.skipped_lines, 1);
    }

    #[test]
    fn query_ranks_and_filters() {
        let dir = temp_root("query");
        write(&dir, "docs/report.pdf", "x");
        write(&dir, "docs/report-final.pdf", "x");
        write(&dir, "other/report.txt", "x");
        let mut roots = vec![ManagedRoot::open(
            "home",
            RootKind::Documents,
            dir.clone(),
            dir.with_extension("m.manifest"),
        )];
        run_maintenance(&mut roots, &policy(), conditions(1_000));
        let hits = query_manifests(&roots, "report ext:pdf", 10);
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|h| h.rel_path.ends_with(".pdf")));
        let hits = query_manifests(&roots, "docs report", 10);
        assert_eq!(hits.len(), 2);
        assert!(query_manifests(&roots, "nonexistent", 10).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unavailable_root_keeps_manifest() {
        let dir = temp_root("gone");
        write(&dir, "a.txt", "x");
        let mut roots = vec![ManagedRoot::open(
            "home",
            RootKind::Documents,
            dir.clone(),
            dir.with_extension("m.manifest"),
        )];
        run_maintenance(&mut roots, &policy(), conditions(1_000));
        assert_eq!(roots[0].manifest.entries.len(), 1);
        roots[0].root = dir.join("does-not-exist");
        let (_p, report) = run_maintenance(&mut roots, &policy(), conditions(2_000));
        assert_eq!(report.roots[0].action, RootAction::Unavailable);
        assert_eq!(roots[0].manifest.entries.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

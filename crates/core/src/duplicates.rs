//! Duplicate finder: group by size first (cheap), then SHA-256 only
//! same-size candidates.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::sha256::{hash_file_capped, sha256, to_hex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub size: u64,
    pub sha256_hex: String,
    pub paths: Vec<PathBuf>,
}

impl DuplicateGroup {
    /// Bytes reclaimable by keeping one copy.
    pub fn wasted_bytes(&self) -> u64 {
        self.size
            .saturating_mul(self.paths.len().saturating_sub(1) as u64)
    }
}

/// Collect files under `roots` (recursively for folders). Symlinks are
/// not followed. Empty files are included only if `include_empty`.
fn collect_files(
    roots: &[PathBuf],
    include_empty: bool,
    max_files: usize,
    cancel: &AtomicBool,
    report: &mut DuplicateReport,
) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    // Overlapping roots (a folder and its subfolder, or the same
    // root twice) must not list a file twice: a file is not a
    // duplicate of itself, and wasted-bytes would double-count.
    // Hard links to one inode are likewise one stored copy, so
    // they are kept once (deleting a second link reclaims
    // nothing). Identity is (device, inode) on Unix; elsewhere
    // the canonical path is the dedupe key.
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    #[cfg(unix)]
    let mut seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    while let Some(path) = stack.pop() {
        if cancel.load(Ordering::SeqCst) {
            report.cancelled = true;
            break;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                report.skipped += 1;
                continue;
            }
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            if let Ok(read) = fs::read_dir(&path) {
                for item in read.flatten() {
                    stack.push(item.path());
                }
            }
        } else if meta.is_file() && (include_empty || meta.len() > 0) {
            if out.len() >= max_files {
                report.truncated = true;
                break;
            }
            let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen_paths.insert(key) {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if !seen_inodes.insert((meta.dev(), meta.ino())) {
                    continue;
                }
            }
            out.push((path, meta.len()));
        }
    }
    out
}

/// Bounds and reporting for a duplicate scan.
#[derive(Debug, Clone)]
pub struct DuplicateOptions {
    pub include_empty: bool,
    /// Cap on files collected; hitting it sets `truncated`.
    pub max_files: usize,
}

impl Default for DuplicateOptions {
    fn default() -> Self {
        DuplicateOptions {
            include_empty: false,
            max_files: 200_000,
        }
    }
}

/// What a duplicate scan did, beyond the groups themselves:
/// a partial scan must never read as a complete one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DuplicateReport {
    pub groups: Vec<DuplicateGroup>,
    pub files_scanned: usize,
    /// Files hashed (partial or full) as same-size candidates.
    pub candidates_hashed: usize,
    /// Entries skipped (unreadable, vanished, changed mid-hash).
    pub skipped: usize,
    pub truncated: bool,
    pub cancelled: bool,
}

impl DuplicateReport {
    pub fn total_wasted_bytes(&self) -> u64 {
        self.groups.iter().map(|g| g.wasted_bytes()).sum()
    }
}

/// Cheap pre-hash: first and last 64 KiB (whole file when
/// smaller). Same-size files that differ at either end never pay
/// a full read; only pre-hash collisions get the full SHA-256.
fn partial_hash(path: &Path, size: u64) -> Option<[u8; 32]> {
    const EDGE: u64 = 64 * 1024;
    let mut file = fs::File::open(path).ok()?;
    let mut data = Vec::new();
    file.by_ref().take(EDGE).read_to_end(&mut data).ok()?;
    if size > EDGE {
        file.seek(SeekFrom::End(-(EDGE as i64))).ok()?;
        file.by_ref().take(EDGE).read_to_end(&mut data).ok()?;
    }
    // Bind the size in, so a truncated read cannot collide with
    // a genuinely smaller file of the same edge bytes.
    data.extend_from_slice(&size.to_le_bytes());
    Some(sha256(&data))
}

/// Full hash that refuses a file which changed while hashing:
/// the byte count hashed must equal the collected size and the
/// size/mtime must be unchanged afterwards, otherwise the group
/// could claim duplicates that no longer (or never did) match.
fn stable_hash(path: &Path, size: u64) -> Option<[u8; 32]> {
    let before = fs::metadata(path).ok()?;
    if before.len() != size {
        return None;
    }
    let (digest, hashed) = hash_file_capped(path, size).ok()??;
    if hashed != size {
        return None;
    }
    let after = fs::metadata(path).ok()?;
    if after.len() != size || after.modified().ok() != before.modified().ok() {
        return None;
    }
    Some(digest)
}

/// Find duplicate files under the given roots. Groups are sorted by
/// wasted bytes descending; paths within a group are sorted.
pub fn find_duplicates(roots: &[PathBuf], include_empty: bool) -> Vec<DuplicateGroup> {
    let options = DuplicateOptions {
        include_empty,
        ..DuplicateOptions::default()
    };
    find_duplicates_with(roots, &options, &AtomicBool::new(false), &mut |_, _| {}).groups
}

/// [`find_duplicates`] with bounds, cancellation, progress
/// (`files_collected`, `candidates_hashed`), and a report that
/// says when the scan was partial.
pub fn find_duplicates_with(
    roots: &[PathBuf],
    options: &DuplicateOptions,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> DuplicateReport {
    let mut report = DuplicateReport::default();
    let files = collect_files(
        roots,
        options.include_empty,
        options.max_files,
        cancel,
        &mut report,
    );
    report.files_scanned = files.len();
    progress(report.files_scanned, 0);
    if report.cancelled {
        return report;
    }

    // Stage 1: group by size.
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    for (path, size) in files {
        by_size.entry(size).or_default().push(path);
    }

    // Stage 2: partial-hash same-size candidates; stage 3:
    // full stable hash only for partial collisions.
    let mut groups = Vec::new();
    for (size, paths) in by_size {
        if paths.len() < 2 {
            continue;
        }
        if cancel.load(Ordering::SeqCst) {
            report.cancelled = true;
            break;
        }
        let mut by_partial: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
        for path in paths {
            if cancel.load(Ordering::SeqCst) {
                report.cancelled = true;
                break;
            }
            report.candidates_hashed += 1;
            match partial_hash(&path, size) {
                Some(hash) => by_partial.entry(hash).or_default().push(path),
                None => report.skipped += 1,
            }
        }
        progress(report.files_scanned, report.candidates_hashed);
        if report.cancelled {
            break;
        }
        for (_, candidates) in by_partial {
            if candidates.len() < 2 {
                continue;
            }
            // Small files were already fully covered by the
            // partial hash, but the reported digest must be the
            // real full SHA-256 either way.
            let mut by_hash: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
            for path in candidates {
                if cancel.load(Ordering::SeqCst) {
                    report.cancelled = true;
                    break;
                }
                match stable_hash(&path, size) {
                    Some(hash) => by_hash.entry(hash).or_default().push(path),
                    None => report.skipped += 1,
                }
            }
            for (hash, mut dup_paths) in by_hash {
                if dup_paths.len() >= 2 {
                    dup_paths.sort();
                    groups.push(DuplicateGroup {
                        size,
                        sha256_hex: to_hex(&hash),
                        paths: dup_paths,
                    });
                }
            }
        }
    }
    groups.sort_by(|a, b| b.wasted_bytes().cmp(&a.wasted_bytes()));
    report.groups = groups;
    report
}

/// Convenience: scan a single folder recursively.
pub fn find_duplicates_in(dir: &Path) -> Vec<DuplicateGroup> {
    find_duplicates(&[dir.to_path_buf()], false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    #[test]
    fn finds_duplicates_by_content_not_name() {
        let dir = TempDir::new("dupes");
        dir.write("a/report.txt", b"same content here");
        dir.write("b/copy-of-report.txt", b"same content here");
        dir.write("c/unique.txt", b"different content!");
        // Same size, different content: must not group.
        dir.write("d/samesize1.bin", b"1234567890abcdefg");
        dir.write("e/samesize2.bin", b"ABCDEFGH123456789");

        let groups = find_duplicates_in(dir.path());
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert_eq!(group.paths.len(), 2);
        assert_eq!(group.size, 17);
        assert_eq!(group.wasted_bytes(), 17);
        assert_eq!(group.sha256_hex.len(), 64);
    }

    #[test]
    fn empty_files_excluded_by_default() {
        let dir = TempDir::new("dupempty");
        dir.write("x.empty", b"");
        dir.write("y.empty", b"");
        assert!(find_duplicates_in(dir.path()).is_empty());
        let groups = find_duplicates(&[dir.path().to_path_buf()], true);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].paths.len(), 2);
    }

    #[test]
    fn groups_sorted_by_wasted_bytes() {
        let dir = TempDir::new("dupsort");
        dir.write("small1.bin", &[1u8; 10]);
        dir.write("small2.bin", &[1u8; 10]);
        dir.write("big1.bin", &[2u8; 1000]);
        dir.write("big2.bin", &[2u8; 1000]);
        dir.write("big3.bin", &[2u8; 1000]);
        let groups = find_duplicates_in(dir.path());
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].size, 1000);
        assert_eq!(groups[0].wasted_bytes(), 2000);
        assert_eq!(groups[1].size, 10);
    }

    #[test]
    fn overlapping_roots_do_not_self_duplicate() {
        let dir = TempDir::new("dupoverlap");
        dir.write("a/report.txt", b"same content here");
        let roots = vec![
            dir.path().to_path_buf(),
            dir.path().join("a"),
            dir.path().to_path_buf(),
        ];
        assert!(find_duplicates(&roots, false).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn hard_links_are_one_stored_copy() {
        let dir = TempDir::new("duphardlink");
        let a = dir.write("a.txt", b"linked content");
        fs::hard_link(&a, dir.path().join("b.txt")).unwrap();
        assert!(find_duplicates_in(dir.path()).is_empty());
        // A real second copy still groups with the linked pair once.
        dir.write("c.txt", b"linked content");
        let groups = find_duplicates_in(dir.path());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].paths.len(), 2);
    }

    #[test]
    fn bounded_scan_reports_truncation_and_cancellation() {
        let dir = TempDir::new("dupbounded");
        for n in 0..6 {
            dir.write(&format!("f{n}.bin"), b"same same same");
        }
        let options = DuplicateOptions {
            include_empty: false,
            max_files: 3,
        };
        let report = find_duplicates_with(
            &[dir.path().to_path_buf()],
            &options,
            &AtomicBool::new(false),
            &mut |_, _| {},
        );
        assert!(report.truncated);
        assert_eq!(report.files_scanned, 3);
        let cancelled = find_duplicates_with(
            &[dir.path().to_path_buf()],
            &DuplicateOptions::default(),
            &AtomicBool::new(true),
            &mut |_, _| {},
        );
        assert!(cancelled.cancelled);
        assert!(cancelled.groups.is_empty());
        let full = find_duplicates_with(
            &[dir.path().to_path_buf()],
            &DuplicateOptions::default(),
            &AtomicBool::new(false),
            &mut |_, _| {},
        );
        assert!(!full.truncated && !full.cancelled);
        assert_eq!(full.groups.len(), 1);
        assert_eq!(full.total_wasted_bytes(), 14 * 5);
    }

    #[test]
    fn large_same_size_differing_at_tail_not_grouped() {
        let dir = TempDir::new("duptail");
        let mut a = vec![7u8; 300_000];
        let b = a.clone();
        a[299_999] = 9;
        dir.write("a.bin", &a);
        dir.write("b.bin", &b);
        dir.write("c.bin", &b);
        let groups = find_duplicates_in(dir.path());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].paths.len(), 2);
        assert!(groups[0].paths.iter().all(|p| !p.ends_with("a.bin")));
    }
}

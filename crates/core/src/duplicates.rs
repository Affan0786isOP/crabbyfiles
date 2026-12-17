//! Duplicate finder: group by size first (cheap), then SHA-256 only
//! same-size candidates.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::sha256::{hash_file, to_hex};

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
fn collect_files(roots: &[PathBuf], include_empty: bool) -> Vec<(PathBuf, u64)> {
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
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            if let Ok(read) = fs::read_dir(&path) {
                for item in read.flatten() {
                    stack.push(item.path());
                }
            }
        } else if meta.is_file() && (include_empty || meta.len() > 0) {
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

/// Find duplicate files under the given roots. Groups are sorted by
/// wasted bytes descending; paths within a group are sorted.
pub fn find_duplicates(roots: &[PathBuf], include_empty: bool) -> Vec<DuplicateGroup> {
    let files = collect_files(roots, include_empty);

    // Stage 1: group by size.
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    for (path, size) in files {
        by_size.entry(size).or_default().push(path);
    }

    // Stage 2: hash only same-size candidates.
    let mut groups = Vec::new();
    for (size, paths) in by_size {
        if paths.len() < 2 {
            continue;
        }
        let mut by_hash: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
        for path in paths {
            if let Ok(hash) = hash_file(&path) {
                by_hash.entry(hash).or_default().push(path);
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
    groups.sort_by(|a, b| b.wasted_bytes().cmp(&a.wasted_bytes()));
    groups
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
}

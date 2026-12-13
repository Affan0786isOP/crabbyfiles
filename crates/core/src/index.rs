//! Persistent search index: crawl roots once, store every entry
//! (path, size, mtime, kind) in our own binary format, then answer
//! Everything-style queries (see [`crate::search`]) instantly.
//!
//! Folder sizes are computed during the crawl: a folder entry's
//! `size` is the recursive total of the files under it, so `size:`
//! and `empty:` operators work on folders too.
//!
//! Two ways to bring a loaded index up to date:
//! - [`FileIndex::update`] — incremental: a directory whose mtime is
//!   unchanged since the crawl is not re-read; its stored subtree is
//!   reused. Adding/removing/renaming a child bumps the parent
//!   directory's mtime, so structural changes are always seen. The
//!   one blind spot is editing a file's contents in place (no
//!   directory mtime changes), which only a refresh notices.
//!   Directories modified within a couple of seconds of the crawl
//!   are never pruned: filesystem timestamp granularity (coarse
//!   kernel ticks, FAT's 2 s) could otherwise hide a change made
//!   in the same tick as the crawl.
//! - [`FileIndex::refresh`] — full re-crawl, diffed against the
//!   stored entries (added/removed/changed/unchanged counts).
//!
//! On-disk format v1 (all integers little-endian):
//! `UNIFYIDX` magic, version u32, built_unix i64, roots, entries
//! (path, size u64, modified i64 + nanos u32, kind u8, flags u8),
//! CRC-32 trailer over everything before it. Saves are atomic
//! (write temp sibling, rename). Paths are stored as lossy UTF-8.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::archive::crc32;
use crate::entry::{natural_cmp, now_unix, Kind};
use crate::search::{parse_query, MatchFields};

const MAGIC: &[u8; 8] = b"UNIFYIDX";
const VERSION: u32 = 1;
const FLAG_DIR: u8 = 1;
const FLAG_HIDDEN: u8 = 2;
const FLAG_SYMLINK: u8 = 4;

/// One indexed file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_symlink: bool,
    /// File size; for folders, the recursive total under them.
    pub size: u64,
    pub modified_unix: i64,
    /// Sub-second part of the mtime, for change detection.
    pub modified_nanos: u32,
    pub kind: Kind,
    /// Lowercase extension without the dot; empty when none.
    pub extension: String,
}

impl IndexedEntry {
    fn new(path: PathBuf, meta: &fs::Metadata) -> IndexedEntry {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let is_symlink = meta.file_type().is_symlink();
        let is_dir = if is_symlink {
            fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false)
        } else {
            meta.is_dir()
        };
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let kind = if is_dir {
            Kind::Folder
        } else if is_symlink && extension.is_empty() {
            Kind::Link
        } else {
            Kind::from_extension(&extension)
        };
        let (modified_unix, modified_nanos) = match meta.modified() {
            Ok(t) => match t.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
                Err(e) => {
                    let d = e.duration();
                    (-(d.as_secs() as i64) - 1, 1_000_000_000 - d.subsec_nanos())
                }
            },
            Err(_) => (0, 0),
        };
        IndexedEntry {
            is_hidden: name.starts_with('.') && name.len() > 1,
            // Symlinked dirs are not descended, so their size stays 0.
            size: if is_dir { 0 } else { meta.len() },
            path,
            name,
            is_dir,
            is_symlink,
            modified_unix,
            modified_nanos,
            kind,
            extension,
        }
    }

    fn same_state(&self, other: &IndexedEntry) -> bool {
        self.is_dir == other.is_dir
            && self.size == other.size
            && self.modified_unix == other.modified_unix
            && self.modified_nanos == other.modified_nanos
            && self.kind == other.kind
    }
}

/// What a crawl saw.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CrawlStats {
    pub entries: usize,
    pub dirs: usize,
    pub files: usize,
    /// Entries/roots that could not be read or stat'ed.
    pub skipped: usize,
    /// Sum of all file sizes under the roots.
    pub total_bytes: u64,
}

/// What an incremental update / refresh changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UpdateStats {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub unchanged: usize,
    /// Directories reused without re-reading (mtime unchanged).
    pub pruned_dirs: usize,
    /// Directories actually re-read.
    pub rescanned_dirs: usize,
    pub skipped: usize,
}

#[derive(Debug)]
pub enum IndexError {
    Io(io::Error),
    Corrupt(String),
    UnsupportedVersion(u32),
    Cancelled,
}

impl std::fmt::Display for IndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IndexError::Io(e) => write!(f, "index io error: {e}"),
            IndexError::Corrupt(m) => write!(f, "corrupt index: {m}"),
            IndexError::UnsupportedVersion(v) => write!(f, "unsupported index version {v}"),
            IndexError::Cancelled => write!(f, "index crawl cancelled"),
        }
    }
}
impl std::error::Error for IndexError {}
impl From<io::Error> for IndexError {
    fn from(e: io::Error) -> Self {
        IndexError::Io(e)
    }
}

/// Crawl options.
#[derive(Debug, Default, Clone)]
pub struct IndexOptions {
    /// Paths never indexed (e.g. the index file itself when it lives
    /// under a root).
    pub skip_paths: Vec<PathBuf>,
}

/// A persistent, queryable index over one or more roots.
/// Entries are kept sorted by path.
#[derive(Debug, Clone, Default)]
pub struct FileIndex {
    roots: Vec<PathBuf>,
    entries: Vec<IndexedEntry>,
    built_unix: i64,
}

impl FileIndex {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }
    pub fn entries(&self) -> &[IndexedEntry] {
        &self.entries
    }
    /// When the stored data was crawled (Unix seconds).
    pub fn built_unix(&self) -> i64 {
        self.built_unix
    }
    pub fn entry(&self, path: &Path) -> Option<&IndexedEntry> {
        self.entries
            .binary_search_by(|e| e.path.as_path().cmp(path))
            .ok()
            .map(|i| &self.entries[i])
    }
    /// Recursive size of an indexed folder (its stored `size`).
    pub fn folder_size(&self, path: &Path) -> Option<u64> {
        self.entry(path).filter(|e| e.is_dir).map(|e| e.size)
    }
    pub fn total_bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.size)
            .sum()
    }

    /// Crawl `roots` from scratch.
    pub fn build(roots: &[PathBuf]) -> (FileIndex, CrawlStats) {
        Self::build_with(
            roots,
            &IndexOptions::default(),
            &|_| {},
            &AtomicBool::new(false),
        )
        .expect("uncancellable crawl")
    }

    /// Crawl with progress (entries seen so far, called periodically)
    /// and cooperative cancellation. Symlinked dirs are recorded but
    /// not descended; hidden entries are indexed.
    pub fn build_with(
        roots: &[PathBuf],
        options: &IndexOptions,
        progress: &dyn Fn(usize),
        cancel: &AtomicBool,
    ) -> Result<(FileIndex, CrawlStats), IndexError> {
        let (entries, stats, _) = crawl(roots, options, None, progress, cancel)?;
        Ok((
            FileIndex {
                roots: roots.to_vec(),
                entries,
                built_unix: now_unix(),
            },
            stats,
        ))
    }

    /// Incremental update: reuse subtrees of directories whose mtime
    /// is unchanged. See the module docs for the in-place-edit
    /// blind spot.
    pub fn update(
        &mut self,
        roots: &[PathBuf],
        options: &IndexOptions,
        progress: &dyn Fn(usize),
        cancel: &AtomicBool,
    ) -> Result<UpdateStats, IndexError> {
        self.rebuild(roots, options, true, progress, cancel)
    }

    /// Full re-crawl diffed against the stored entries; also notices
    /// in-place file edits.
    pub fn refresh(
        &mut self,
        roots: &[PathBuf],
        options: &IndexOptions,
        progress: &dyn Fn(usize),
        cancel: &AtomicBool,
    ) -> Result<UpdateStats, IndexError> {
        self.rebuild(roots, options, false, progress, cancel)
    }

    fn rebuild(
        &mut self,
        roots: &[PathBuf],
        options: &IndexOptions,
        prune: bool,
        progress: &dyn Fn(usize),
        cancel: &AtomicBool,
    ) -> Result<UpdateStats, IndexError> {
        let old = std::mem::take(&mut self.entries);
        let crawled = crawl(
            roots,
            options,
            if prune {
                Some((&old, self.built_unix))
            } else {
                None
            },
            progress,
            cancel,
        );
        let (entries, crawl_stats, pruned) = match crawled {
            Ok(v) => v,
            Err(e) => {
                self.entries = old; // stay usable on failure/cancel
                return Err(e);
            }
        };
        let old_by_path: HashMap<&Path, &IndexedEntry> =
            old.iter().map(|e| (e.path.as_path(), e)).collect();
        let mut stats = UpdateStats {
            pruned_dirs: pruned,
            rescanned_dirs: crawl_stats.dirs.saturating_sub(pruned),
            skipped: crawl_stats.skipped,
            ..Default::default()
        };
        let new_paths: HashSet<&Path> = entries.iter().map(|e| e.path.as_path()).collect();
        for entry in &entries {
            match old_by_path.get(entry.path.as_path()) {
                None => stats.added += 1,
                Some(prev) if prev.same_state(entry) => stats.unchanged += 1,
                Some(_) => stats.changed += 1,
            }
        }
        stats.removed = old
            .iter()
            .filter(|e| !new_paths.contains(e.path.as_path()))
            .count();
        self.entries = entries;
        self.roots = roots.to_vec();
        self.built_unix = now_unix();
        Ok(stats)
    }

    /// Run an Everything-style query (see [`crate::search`]).
    /// Results are sorted by name (natural order), then path.
    pub fn search(&self, query_text: &str) -> Vec<&IndexedEntry> {
        self.search_limit(query_text, usize::MAX).0
    }

    /// Like [`FileIndex::search`] but caps returned results;
    /// also returns the total match count.
    pub fn search_limit(&self, query_text: &str, limit: usize) -> (Vec<&IndexedEntry>, usize) {
        let query = parse_query(query_text);
        let mut results: Vec<&IndexedEntry> = self
            .entries
            .iter()
            .filter(|e| {
                query.matches_fields(&MatchFields {
                    name: &e.name,
                    path: &e.path,
                    is_dir: e.is_dir,
                    size: e.size,
                    modified_unix: e.modified_unix,
                    extension: &e.extension,
                })
            })
            .collect();
        let total = results.len();
        results.sort_by(|a, b| natural_cmp(&a.name, &b.name).then_with(|| a.path.cmp(&b.path)));
        results.truncate(limit);
        (results, total)
    }

    /// Serialize to the binary format.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.entries.len() * 48);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.built_unix.to_le_bytes());
        out.extend_from_slice(&(self.roots.len() as u32).to_le_bytes());
        for root in &self.roots {
            write_str(&mut out, &root.to_string_lossy());
        }
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for e in &self.entries {
            write_str(&mut out, &e.path.to_string_lossy());
            out.extend_from_slice(&e.size.to_le_bytes());
            out.extend_from_slice(&e.modified_unix.to_le_bytes());
            out.extend_from_slice(&e.modified_nanos.to_le_bytes());
            out.push(kind_to_u8(e.kind));
            let mut flags = 0u8;
            if e.is_dir {
                flags |= FLAG_DIR;
            }
            if e.is_hidden {
                flags |= FLAG_HIDDEN;
            }
            if e.is_symlink {
                flags |= FLAG_SYMLINK;
            }
            out.push(flags);
        }
        let crc = crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    /// Parse the binary format; validates magic, version, CRC and
    /// every length before allocating.
    pub fn from_bytes(bytes: &[u8]) -> Result<FileIndex, IndexError> {
        if bytes.len() < MAGIC.len() + 4 {
            return Err(IndexError::Corrupt("too short".into()));
        }
        let (body, crc_bytes) = bytes.split_at(bytes.len() - 4);
        let stored_crc = u32::from_le_bytes(crc_bytes.try_into().unwrap());
        if crc32(body) != stored_crc {
            return Err(IndexError::Corrupt("crc mismatch".into()));
        }
        let mut r = Reader {
            bytes: body,
            pos: 0,
        };
        if r.take(MAGIC.len())? != MAGIC {
            return Err(IndexError::Corrupt("bad magic".into()));
        }
        let version = r.u32()?;
        if version != VERSION {
            return Err(IndexError::UnsupportedVersion(version));
        }
        let built_unix = r.i64()?;
        let root_count = r.count(1024)?;
        let mut roots = Vec::with_capacity(root_count);
        for _ in 0..root_count {
            roots.push(PathBuf::from(r.string()?));
        }
        let entry_count = r.count(50_000_000)?;
        let mut entries = Vec::with_capacity(entry_count.min(1_000_000));
        for _ in 0..entry_count {
            let path = PathBuf::from(r.string()?);
            let size = r.u64()?;
            let modified_unix = r.i64()?;
            let modified_nanos = r.u32()?;
            let kind = kind_from_u8(r.u8()?);
            let flags = r.u8()?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let extension = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            entries.push(IndexedEntry {
                path,
                name,
                is_dir: flags & FLAG_DIR != 0,
                is_hidden: flags & FLAG_HIDDEN != 0,
                is_symlink: flags & FLAG_SYMLINK != 0,
                size,
                modified_unix,
                modified_nanos,
                kind,
                extension,
            });
        }
        if r.pos != body.len() {
            return Err(IndexError::Corrupt("trailing bytes".into()));
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(FileIndex {
            roots,
            entries,
            built_unix,
        })
    }

    /// Save atomically (temp sibling + rename), creating parent dirs.
    pub fn save(&self, path: &Path) -> Result<(), IndexError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("bin.tmp");
        fs::write(&tmp, self.to_bytes())?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<FileIndex, IndexError> {
        let bytes = fs::read(path)?;
        Self::from_bytes(&bytes)
    }
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], IndexError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.bytes.len())
            .ok_or_else(|| IndexError::Corrupt("unexpected end".into()))?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8, IndexError> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, IndexError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, IndexError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64, IndexError> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn count(&mut self, max: u32) -> Result<usize, IndexError> {
        let n = self.u32()?;
        if n > max {
            return Err(IndexError::Corrupt(format!("count {n} too large")));
        }
        Ok(n as usize)
    }
    fn string(&mut self) -> Result<String, IndexError> {
        let len = self.count(1_048_576)?;
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| IndexError::Corrupt("path is not utf-8".into()))
    }
}

fn kind_to_u8(kind: Kind) -> u8 {
    match kind {
        Kind::Folder => 0,
        Kind::Image => 1,
        Kind::Video => 2,
        Kind::Audio => 3,
        Kind::Document => 4,
        Kind::Spreadsheet => 5,
        Kind::Presentation => 6,
        Kind::Archive => 7,
        Kind::Code => 8,
        Kind::Text => 9,
        Kind::Executable => 10,
        Kind::Link => 11,
        Kind::Other => 12,
    }
}
fn kind_from_u8(v: u8) -> Kind {
    match v {
        0 => Kind::Folder,
        1 => Kind::Image,
        2 => Kind::Video,
        3 => Kind::Audio,
        4 => Kind::Document,
        5 => Kind::Spreadsheet,
        6 => Kind::Presentation,
        7 => Kind::Archive,
        8 => Kind::Code,
        9 => Kind::Text,
        10 => Kind::Executable,
        11 => Kind::Link,
        _ => Kind::Other,
    }
}

/// Core crawl. When `old` is given (sorted by path), directories
/// whose mtime matches the stored entry reuse their stored subtree
/// without being re-read; returns how many dirs were pruned.
fn crawl(
    roots: &[PathBuf],
    options: &IndexOptions,
    old: Option<(&[IndexedEntry], i64)>,
    progress: &dyn Fn(usize),
    cancel: &AtomicBool,
) -> Result<(Vec<IndexedEntry>, CrawlStats, usize), IndexError> {
    // Exclusions prune whole subtrees: a path is skipped when it is
    // an excluded path or lives under one.
    let skip_paths: &[PathBuf] = &options.skip_paths;
    let skipped = |path: &Path| skip_paths.iter().any(|root| path.starts_with(root));
    let mut entries: Vec<IndexedEntry> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut stats = CrawlStats::default();
    let mut pruned = 0usize;
    // Dirs still to read (their own entries are already recorded).
    let mut stack: Vec<PathBuf> = Vec::new();
    // Fresh mtime per recorded dir, for the pruning comparison.
    let mut dir_mtimes: HashMap<PathBuf, (i64, u32)> = HashMap::new();

    fn record(
        entry: IndexedEntry,
        seen: &mut HashSet<PathBuf>,
        entries: &mut Vec<IndexedEntry>,
        stack: &mut Vec<PathBuf>,
        dir_mtimes: &mut HashMap<PathBuf, (i64, u32)>,
    ) {
        if !seen.insert(entry.path.clone()) {
            return;
        }
        if entry.is_dir && !entry.is_symlink {
            dir_mtimes.insert(
                entry.path.clone(),
                (entry.modified_unix, entry.modified_nanos),
            );
            stack.push(entry.path.clone());
        }
        entries.push(entry);
    }

    for root in roots {
        if skipped(root) {
            continue;
        }
        match fs::symlink_metadata(root) {
            Ok(meta) => {
                let entry = IndexedEntry::new(root.clone(), &meta);
                record(entry, &mut seen, &mut entries, &mut stack, &mut dir_mtimes);
            }
            Err(_) => stats.skipped += 1,
        }
    }

    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(IndexError::Cancelled);
        }
        // Incremental pruning: unchanged dir mtime => same children.
        if let Some((old, built_unix)) = old {
            if let Ok(i) = old.binary_search_by(|e| e.path.cmp(&dir)) {
                let prev = &old[i];
                let current = dir_mtimes.get(&dir);
                if prev.is_dir
                    && prev.modified_unix < built_unix - 1
                    && current.is_some_and(|&(secs, nanos)| {
                        secs == prev.modified_unix && nanos == prev.modified_nanos
                    })
                {
                    // Stored subtree is a contiguous sorted range.
                    let start = old.partition_point(|e| e.path.as_path() < dir.as_path());
                    for e in &old[start..] {
                        if !e.path.starts_with(&dir) {
                            break;
                        }
                        if e.path == dir || skipped(&e.path) {
                            continue;
                        }
                        if seen.insert(e.path.clone()) {
                            entries.push(e.clone());
                        }
                    }
                    pruned += 1;
                    continue;
                }
            }
        }
        let read = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => {
                stats.skipped += 1;
                continue;
            }
        };
        for item in read {
            let item = match item {
                Ok(i) => i,
                Err(_) => {
                    stats.skipped += 1;
                    continue;
                }
            };
            let path = item.path();
            if skipped(&path) || seen.contains(&path) {
                continue;
            }
            match item.metadata() {
                // DirEntry::metadata does not traverse symlinks.
                Ok(meta) => {
                    let entry = IndexedEntry::new(path, &meta);
                    record(entry, &mut seen, &mut entries, &mut stack, &mut dir_mtimes);
                    if entries.len() % 2048 == 0 {
                        progress(entries.len());
                        if cancel.load(Ordering::Relaxed) {
                            return Err(IndexError::Cancelled);
                        }
                    }
                }
                Err(_) => stats.skipped += 1,
            }
        }
    }
    progress(entries.len());

    // Folder sizes: add every file to each indexed ancestor dir.
    let mut dir_sizes: HashMap<PathBuf, u64> = entries
        .iter()
        .filter(|e| e.is_dir && !e.is_symlink)
        .map(|e| (e.path.clone(), 0))
        .collect();
    for e in &entries {
        if e.is_dir {
            continue;
        }
        stats.files += 1;
        stats.total_bytes += e.size;
        let mut ancestor = e.path.parent();
        while let Some(dir) = ancestor {
            match dir_sizes.get_mut(dir) {
                Some(total) => *total += e.size,
                None => break,
            }
            ancestor = dir.parent();
        }
    }
    for e in &mut entries {
        if e.is_dir {
            stats.dirs += 1;
            if let Some(&total) = dir_sizes.get(&e.path) {
                e.size = total;
            }
        }
    }
    stats.entries = entries.len();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((entries, stats, pruned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    fn sample() -> TempDir {
        let dir = TempDir::new("index");
        dir.write("downloads/report-2026.pdf", &[0u8; 2048]);
        dir.write("downloads/report-draft.pdf", &[0u8; 100]);
        dir.write("photos/cat.jpg", &[0u8; 5000]);
        dir.write("photos/nested/dog.png", &[0u8; 10]);
        dir.write("notes.txt", b"hello");
        dir.write(".hidden-file", b"x");
        dir.mkdir("empty-folder");
        dir
    }

    fn names(results: Vec<&IndexedEntry>) -> Vec<String> {
        results.iter().map(|e| e.name.clone()).collect()
    }

    #[test]
    fn crawl_counts_kinds_and_folder_sizes() {
        let dir = sample();
        let (index, stats) = FileIndex::build(&[dir.path().to_path_buf()]);
        // root + downloads, photos, nested, empty-folder (5 dirs)
        // + 6 files
        assert_eq!(stats.entries, 11);
        assert_eq!(stats.dirs, 5);
        assert_eq!(stats.files, 6);
        assert_eq!(stats.total_bytes, 2048 + 100 + 5000 + 10 + 5 + 1);
        assert_eq!(index.folder_size(&dir.path().join("photos")), Some(5010));
        assert_eq!(index.folder_size(&dir.path().join("downloads")), Some(2148));
        assert_eq!(index.folder_size(dir.path()), Some(stats.total_bytes));
        let cat = index.entry(&dir.path().join("photos/cat.jpg")).unwrap();
        assert_eq!(cat.kind, Kind::Image);
        assert_eq!(cat.extension, "jpg");
        assert!(
            index
                .entry(&dir.path().join(".hidden-file"))
                .unwrap()
                .is_hidden
        );
    }

    #[test]
    fn query_operators_over_index() {
        let dir = sample();
        let (index, _) = FileIndex::build(&[dir.path().to_path_buf()]);
        assert_eq!(
            names(index.search("report")),
            ["report-2026.pdf", "report-draft.pdf"]
        );
        assert_eq!(names(index.search("ext:jpg;png")), ["cat.jpg", "dog.png"]);
        assert_eq!(
            names(index.search("size:>1kb file:")),
            ["cat.jpg", "report-2026.pdf"]
        );
        // Folder sizes participate: photos (5010) and root, not downloads.
        let mut big_folders = names(index.search("size:>4kb folder:"));
        big_folders.sort();
        let mut expected = vec![
            dir.path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            "photos".to_string(),
        ];
        expected.sort();
        assert_eq!(big_folders, expected);
        assert!(names(index.search("empty: folder:")).contains(&"empty-folder".to_string()));
        assert_eq!(
            names(index.search("/photos/ file:")),
            ["cat.jpg", "dog.png"]
        );
        let (limited, total) = index.search_limit("ext:pdf;jpg;png;txt", 2);
        assert_eq!(limited.len(), 2);
        assert_eq!(total, 5);
    }

    #[test]
    fn binary_round_trip_and_corruption() {
        let dir = sample();
        let (index, _) = FileIndex::build(&[dir.path().to_path_buf()]);
        let bytes = index.to_bytes();
        let loaded = FileIndex::from_bytes(&bytes).unwrap();
        assert_eq!(loaded.len(), index.len());
        assert_eq!(loaded.roots(), index.roots());
        assert_eq!(loaded.entries(), index.entries());
        assert_eq!(loaded.built_unix(), index.built_unix());

        let file = dir.path().join("idx/search-index.bin");
        index.save(&file).unwrap();
        assert_eq!(FileIndex::load(&file).unwrap().len(), index.len());
        assert!(!file.with_extension("bin.tmp").exists());

        let mut bad = bytes.clone();
        bad[20] ^= 0xFF;
        assert!(matches!(
            FileIndex::from_bytes(&bad),
            Err(IndexError::Corrupt(_))
        ));
        assert!(FileIndex::from_bytes(&bytes[..bytes.len() / 2]).is_err());
        assert!(FileIndex::from_bytes(b"nope").is_err());
        assert!(FileIndex::from_bytes(&[]).is_err());
    }

    #[test]
    fn incremental_update_sees_structural_changes() {
        let dir = sample();
        let roots = vec![dir.path().to_path_buf()];
        let (mut index, _) = FileIndex::build(&roots);
        // Simulate an index crawled a while ago, so directory
        // mtimes are safely older than the crawl (prune margin).
        index.built_unix += 10;
        let opts = IndexOptions::default();
        let cancel = AtomicBool::new(false);

        // No changes: everything pruned/reused, nothing added/removed.
        let stats = index.update(&roots, &opts, &|_| {}, &cancel).unwrap();
        assert_eq!(stats.added, 0);
        assert_eq!(stats.removed, 0);
        assert!(stats.pruned_dirs >= 1, "root should prune: {stats:?}");

        // Add + delete files: parent dir mtimes change. Sleep past
        // a filesystem timestamp tick first so the new mtimes are
        // distinguishable from the crawled ones.
        std::thread::sleep(std::time::Duration::from_millis(30));
        dir.write("photos/bird.gif", &[0u8; 42]);
        fs::remove_file(dir.path().join("notes.txt")).unwrap();
        let stats = index.update(&roots, &opts, &|_| {}, &cancel).unwrap();
        assert_eq!(stats.added, 1, "{stats:?}");
        assert_eq!(stats.removed, 1, "{stats:?}");
        assert!(index.entry(&dir.path().join("photos/bird.gif")).is_some());
        assert!(index.entry(&dir.path().join("notes.txt")).is_none());
        assert_eq!(index.folder_size(&dir.path().join("photos")), Some(5052));
    }

    #[test]
    fn refresh_sees_in_place_edits() {
        let dir = sample();
        let roots = vec![dir.path().to_path_buf()];
        let (mut index, _) = FileIndex::build(&roots);
        let opts = IndexOptions::default();
        let cancel = AtomicBool::new(false);

        // In-place edit: no directory mtime changes, update() may
        // miss it (documented), refresh() must not.
        fs::write(dir.path().join("notes.txt"), &[0u8; 999]).unwrap();
        let stats = index.refresh(&roots, &opts, &|_| {}, &cancel).unwrap();
        assert!(stats.changed >= 1, "{stats:?}");
        assert_eq!(
            index.entry(&dir.path().join("notes.txt")).unwrap().size,
            999
        );
        assert_eq!(stats.added, 0);
        assert_eq!(stats.removed, 0);
    }

    #[test]
    fn skip_paths_and_missing_roots() {
        let dir = sample();
        let index_file = dir.path().join("search-index.bin");
        fs::write(&index_file, b"placeholder").unwrap();
        let opts = IndexOptions {
            skip_paths: vec![index_file.clone()],
        };
        let (index, stats) = FileIndex::build_with(
            &[dir.path().to_path_buf(), dir.path().join("does-not-exist")],
            &opts,
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(index.entry(&index_file).is_none());
        assert_eq!(stats.skipped, 1);

        // Excluding a directory prunes its whole subtree.
        let sub = dir.path().join("photos");
        let opts = IndexOptions {
            skip_paths: vec![sub.clone()],
        };
        let (index, _) = FileIndex::build_with(
            &[dir.path().to_path_buf()],
            &opts,
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(index.entry(&sub).is_none());
        assert!(index.entry(&sub.join("nested/dog.png")).is_none());
    }

    #[test]
    fn cancellation() {
        let dir = sample();
        let cancel = AtomicBool::new(true);
        let result = FileIndex::build_with(
            &[dir.path().to_path_buf()],
            &IndexOptions::default(),
            &|_| {},
            &cancel,
        );
        assert!(matches!(result, Err(IndexError::Cancelled)));
    }
}

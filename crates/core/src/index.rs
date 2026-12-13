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
//! Content search: small text/code/markdown files (see
//! [`IndexOptions`]) are tokenized into an inverted index
//! (term -> documents + token positions), so `content:word` and
//! `content:"exact phrase"` queries answer from the index with a
//! snippet around the match. Unchanged files reuse their stored
//! tokens on update/refresh instead of being re-read.
//!
//! On-disk format v2 (all integers little-endian):
//! `CRABIDX1` magic, version u32, built_unix i64, roots, entries
//! (path, size u64, modified i64 + nanos u32, kind u8, flags u8),
//! then content documents (entry index, text excerpt, per-term
//! position lists), CRC-32 trailer over everything before it.
//! Version 1 files (no content section) still load. Saves are
//! atomic (write temp sibling, rename). Paths are stored as
//! lossy UTF-8.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::archive::crc32;
use crate::entry::{natural_cmp, now_unix, Kind};
use crate::search::{
    is_indexable_text, make_snippet, parse_query, read_text_file, tokenize_content, MatchFields,
    Snippet, MAX_CONTENT_BYTES,
};

const MAGIC: &[u8; 8] = b"CRABIDX1";
const VERSION: u32 = 2;
/// Text excerpt kept per content document for snippet generation
/// (matches deeper in the file fall back to reading it).
const EXCERPT_CHARS: usize = 2048;
/// Positions stored per term per document (phrase matching beyond
/// this many occurrences of one word is not attempted).
const MAX_POSITIONS_PER_TERM: usize = 128;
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
    /// Files whose contents were tokenized into the content index.
    pub content_docs: usize,
    /// Bytes of text tokenized (stored excerpts).
    pub content_bytes: u64,
    /// True when a cap stopped the crawl/content phase early; the
    /// index is usable but incomplete (status must say so).
    pub truncated: bool,
    /// Directories pruned by the skip-list (caches, VCS, build
    /// output, AppData, ...).
    pub skipped_dirs: usize,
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
    pub truncated: bool,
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
#[derive(Debug, Clone)]
pub struct IndexOptions {
    /// Paths never indexed (e.g. the index file itself when it lives
    /// under a root).
    pub skip_paths: Vec<PathBuf>,
    /// Tokenize small text/code/markdown files for `content:` search.
    pub index_content: bool,
    /// Largest file whose contents are indexed.
    pub max_content_bytes: u64,
    /// Hard cap on indexed entries. Bounds RAM regardless of how
    /// huge the roots are (a 2M-file profile previously used
    /// gigabytes). 0 = default cap.
    pub max_entries: usize,
    /// Hard cap on content documents.
    pub max_content_docs: usize,
    /// Hard cap on total stored excerpt bytes.
    pub max_content_excerpt_bytes: usize,
    /// Prune well-known cache/build/VCS/AppData directories.
    pub skip_junk_dirs: bool,
}

/// Default entry cap: ~400k entries keeps the in-RAM index in the
/// tens of MiB even with long paths.
pub const DEFAULT_MAX_ENTRIES: usize = 400_000;
pub const DEFAULT_MAX_CONTENT_DOCS: usize = 20_000;
pub const DEFAULT_MAX_CONTENT_EXCERPT_BYTES: usize = 24 * 1024 * 1024;

/// Directory names never descended into (unless a root itself):
/// caches, build output, VCS internals, package stores and the
/// Windows per-user AppData tree, which alone can hold millions
/// of files nobody searches by name.
const JUNK_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".hg",
    ".svn",
    "target",
    ".cache",
    ".cargo",
    ".rustup",
    ".nuget",
    ".gradle",
    ".m2",
    "AppData",
    "__pycache__",
    ".venv",
    ".next",
    ".nuxt",
    ".turbo",
    "$Recycle.Bin",
    "System Volume Information",
    ".Trash",
    "CacheStorage",
    "Code Cache",
    "GPUCache",
];

impl Default for IndexOptions {
    fn default() -> Self {
        IndexOptions {
            skip_paths: Vec::new(),
            index_content: true,
            max_content_bytes: MAX_CONTENT_BYTES,
            max_entries: DEFAULT_MAX_ENTRIES,
            max_content_docs: DEFAULT_MAX_CONTENT_DOCS,
            max_content_excerpt_bytes: DEFAULT_MAX_CONTENT_EXCERPT_BYTES,
            skip_junk_dirs: true,
        }
    }
}

/// One document in the content index.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ContentDoc {
    path: PathBuf,
    /// First [`EXCERPT_CHARS`] chars of the text, for snippets.
    excerpt: String,
    /// Term -> token positions, sorted by term.
    terms: Vec<(String, Vec<u32>)>,
}

/// A search result: the entry plus a content snippet when the
/// query had `content:` terms.
#[derive(Debug, Clone)]
pub struct SearchHit<'a> {
    pub entry: &'a IndexedEntry,
    pub snippet: Option<Snippet>,
}

/// A persistent, queryable index over one or more roots.
/// Entries are kept sorted by path.
#[derive(Debug, Clone, Default)]
pub struct FileIndex {
    roots: Vec<PathBuf>,
    entries: Vec<IndexedEntry>,
    built_unix: i64,
    /// Content documents, sorted by path.
    content: Vec<ContentDoc>,
    /// Inverted index: term -> (content doc index, positions).
    /// Derived from `content`; rebuilt after build/load/update.
    inverted: HashMap<String, Vec<usize>>,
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
    /// Files with indexed contents (searchable via `content:`).
    pub fn content_doc_count(&self) -> usize {
        self.content.len()
    }
    /// Distinct terms in the content index.
    pub fn content_term_count(&self) -> usize {
        self.inverted.len()
    }

    fn rebuild_inverted(&mut self) {
        self.inverted.clear();
        // Doc indices only: positions live once, in the docs.
        // Cloning them here doubled content-index RAM.
        for (doc_idx, doc) in self.content.iter().enumerate() {
            for (term, _) in &doc.terms {
                self.inverted.entry(term.clone()).or_default().push(doc_idx);
            }
        }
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
        let (entries, mut stats, _) = crawl(roots, options, None, progress, cancel)?;
        let (content, content_truncated) =
            build_content(&entries, options, None, progress, cancel)?;
        stats.truncated |= content_truncated;
        stats.content_docs = content.len();
        stats.content_bytes = content.iter().map(|d| d.excerpt.len() as u64).sum();
        let mut index = FileIndex {
            roots: roots.to_vec(),
            entries,
            built_unix: now_unix(),
            content,
            inverted: HashMap::new(),
        };
        index.rebuild_inverted();
        Ok((index, stats))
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
        let old_content = std::mem::take(&mut self.content);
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
        )
        .and_then(|(entries, crawl_stats, pruned)| {
            // Unchanged files reuse their stored tokens; only new or
            // edited text files are re-read.
            let (content, _) = build_content(
                &entries,
                options,
                Some((&old, &old_content)),
                progress,
                cancel,
            )?;
            Ok((entries, crawl_stats, pruned, content))
        });
        let (entries, crawl_stats, pruned, content) = match crawled {
            Ok(v) => v,
            Err(e) => {
                self.entries = old; // stay usable on failure/cancel
                self.content = old_content;
                return Err(e);
            }
        };
        let old_by_path: HashMap<&Path, &IndexedEntry> =
            old.iter().map(|e| (e.path.as_path(), e)).collect();
        let mut stats = UpdateStats {
            pruned_dirs: pruned,
            rescanned_dirs: crawl_stats.dirs.saturating_sub(pruned),
            skipped: crawl_stats.skipped,
            truncated: crawl_stats.truncated,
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
        self.content = content;
        self.rebuild_inverted();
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
        let (hits, total) = self.search_hits_limit(query_text, limit);
        (hits.into_iter().map(|h| h.entry).collect(), total)
    }

    /// Search with content snippets. `content:` phrases are answered
    /// from the inverted index (all phrases must match); results
    /// are ranked by match count, then name. Without content terms
    /// this is the plain name/operator search, sorted by name.
    pub fn search_hits_limit(&self, query_text: &str, limit: usize) -> (Vec<SearchHit<'_>>, usize) {
        let query = parse_query(query_text);
        let phrases = query.content_phrases();
        // path -> occurrence score, for content queries.
        let content_scores: Option<HashMap<&Path, usize>> = if phrases.is_empty() {
            None
        } else {
            Some(self.content_match_scores(&phrases))
        };
        let mut scored: Vec<(&IndexedEntry, usize)> = self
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
            .filter_map(|e| match &content_scores {
                None => Some((e, 0)),
                Some(scores) => scores.get(e.path.as_path()).map(|&s| (e, s)),
            })
            .collect();
        let total = scored.len();
        if content_scores.is_some() {
            scored.sort_by(|(a, sa), (b, sb)| {
                sb.cmp(sa)
                    .then_with(|| natural_cmp(&a.name, &b.name))
                    .then_with(|| a.path.cmp(&b.path))
            });
        } else {
            scored.sort_by(|(a, _), (b, _)| {
                natural_cmp(&a.name, &b.name).then_with(|| a.path.cmp(&b.path))
            });
        }
        scored.truncate(limit);
        let hits = scored
            .into_iter()
            .enumerate()
            .map(|(i, (entry, _))| SearchHit {
                entry,
                snippet: if phrases.is_empty() {
                    None
                } else {
                    self.snippet_for(&entry.path, &phrases, i < 60)
                },
            })
            .collect();
        (hits, total)
    }

    /// Documents matching every phrase, with total occurrence count.
    fn content_match_scores(&self, phrases: &[&[String]]) -> HashMap<&Path, usize> {
        let mut scores: Option<HashMap<usize, usize>> = None;
        for phrase in phrases {
            let phrase_scores = self.phrase_scores(phrase);
            scores = Some(match scores {
                None => phrase_scores,
                Some(mut acc) => {
                    acc.retain(|doc, _| phrase_scores.contains_key(doc));
                    for (doc, score) in &mut acc {
                        *score += phrase_scores[doc];
                    }
                    acc
                }
            });
            if scores.as_ref().is_some_and(|s| s.is_empty()) {
                break;
            }
        }
        scores
            .unwrap_or_default()
            .into_iter()
            .map(|(doc, score)| (self.content[doc].path.as_path(), score))
            .collect()
    }

    /// Occurrences of one phrase per document (doc index -> count).
    fn phrase_scores(&self, phrase: &[String]) -> HashMap<usize, usize> {
        let mut out: HashMap<usize, usize> = HashMap::new();
        if phrase.is_empty() {
            return out;
        }
        let Some(first) = self.inverted.get(&phrase[0]) else {
            return out;
        };
        // Positions live in each doc's sorted term list.
        let positions_of = |doc: usize, term: &str| -> Option<&Vec<u32>> {
            let terms = &self.content[doc].terms;
            terms
                .binary_search_by(|(t, _)| t.as_str().cmp(term))
                .ok()
                .map(|i| &terms[i].1)
        };
        for &doc in first {
            let Some(positions) = positions_of(doc, &phrase[0]) else {
                continue;
            };
            if phrase.len() == 1 {
                out.insert(doc, positions.len());
                continue;
            }
            let Some(others) = phrase[1..]
                .iter()
                .map(|term| positions_of(doc, term))
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let count = positions
                .iter()
                .filter(|&&start| {
                    others
                        .iter()
                        .enumerate()
                        .all(|(i, pos)| pos.binary_search(&(start + 1 + i as u32)).is_ok())
                })
                .count();
            if count > 0 {
                out.insert(doc, count);
            }
        }
        out
    }

    fn snippet_for(
        &self,
        path: &Path,
        phrases: &[&[String]],
        allow_file_read: bool,
    ) -> Option<Snippet> {
        if let Ok(i) = self
            .content
            .binary_search_by(|d| d.path.as_path().cmp(path))
        {
            if let Some(snippet) = make_snippet(&self.content[i].excerpt, phrases) {
                return Some(snippet);
            }
        }
        // Match is past the stored excerpt: read the file (bounded
        // to the first hits so a keystroke never reads hundreds).
        if allow_file_read {
            if let Some(text) = read_text_file(path, MAX_CONTENT_BYTES) {
                return make_snippet(&text, phrases);
            }
        }
        None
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
        // Content documents (v2): entry index, excerpt, term positions.
        let docs: Vec<(u32, &ContentDoc)> = self
            .content
            .iter()
            .filter_map(|doc| {
                self.entries
                    .binary_search_by(|e| e.path.cmp(&doc.path))
                    .ok()
                    .map(|i| (i as u32, doc))
            })
            .collect();
        out.extend_from_slice(&(docs.len() as u32).to_le_bytes());
        for (entry_idx, doc) in docs {
            out.extend_from_slice(&entry_idx.to_le_bytes());
            write_str(&mut out, &doc.excerpt);
            out.extend_from_slice(&(doc.terms.len() as u32).to_le_bytes());
            for (term, positions) in &doc.terms {
                write_str(&mut out, term);
                out.extend_from_slice(&(positions.len() as u32).to_le_bytes());
                for pos in positions {
                    out.extend_from_slice(&pos.to_le_bytes());
                }
            }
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
        if version != 1 && version != VERSION {
            return Err(IndexError::UnsupportedVersion(version));
        }
        let built_unix = r.i64()?;
        let root_count = r.count(1024)?;
        let mut roots = Vec::with_capacity(root_count);
        for _ in 0..root_count {
            roots.push(PathBuf::from(r.string()?));
        }
        let entry_count = r.count(1_000_000)?;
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
        // Content documents (v2 only; v1 indexes load without them
        // and gain content on the next update/refresh).
        let mut content: Vec<ContentDoc> = Vec::new();
        if version >= 2 {
            let doc_count = r.count(100_000)?;
            for _ in 0..doc_count {
                let entry_idx = r.u32()? as usize;
                let path = entries
                    .get(entry_idx)
                    .map(|e| e.path.clone())
                    .ok_or_else(|| IndexError::Corrupt("content doc entry index".into()))?;
                let excerpt = r.string()?;
                let term_count = r.count(1_000_000)?;
                let mut terms = Vec::with_capacity(term_count.min(100_000));
                for _ in 0..term_count {
                    let term = r.string()?;
                    let pos_count = r.count(1_000_000)?;
                    let mut positions = Vec::with_capacity(pos_count.min(100_000));
                    for _ in 0..pos_count {
                        positions.push(r.u32()?);
                    }
                    terms.push((term, positions));
                }
                content.push(ContentDoc {
                    path,
                    excerpt,
                    terms,
                });
            }
        }
        if r.pos != body.len() {
            return Err(IndexError::Corrupt("trailing bytes".into()));
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        content.sort_by(|a, b| a.path.cmp(&b.path));
        let mut index = FileIndex {
            roots,
            entries,
            built_unix,
            content,
            inverted: HashMap::new(),
        };
        index.rebuild_inverted();
        Ok(index)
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

/// Tokenize eligible text files into content documents. When `old`
/// is given, files whose size/mtime/kind are unchanged reuse their
/// stored document instead of being re-read.
fn build_content(
    entries: &[IndexedEntry],
    options: &IndexOptions,
    old: Option<(&[IndexedEntry], &[ContentDoc])>,
    progress: &dyn Fn(usize),
    cancel: &AtomicBool,
) -> Result<(Vec<ContentDoc>, bool), IndexError> {
    if !options.index_content {
        return Ok((Vec::new(), false));
    }
    let max_docs = if options.max_content_docs == 0 {
        DEFAULT_MAX_CONTENT_DOCS
    } else {
        options.max_content_docs
    };
    let max_excerpt = if options.max_content_excerpt_bytes == 0 {
        DEFAULT_MAX_CONTENT_EXCERPT_BYTES
    } else {
        options.max_content_excerpt_bytes
    };
    let mut excerpt_bytes = 0usize;
    let mut truncated = false;
    let old_docs: HashMap<&Path, &ContentDoc> = old
        .map(|(_, docs)| docs.iter().map(|d| (d.path.as_path(), d)).collect())
        .unwrap_or_default();
    let old_entries: HashMap<&Path, &IndexedEntry> = old
        .map(|(entries, _)| entries.iter().map(|e| (e.path.as_path(), e)).collect())
        .unwrap_or_default();
    let mut docs = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        if i % 512 == 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(IndexError::Cancelled);
            }
            // Honest progress during the content phase too (this
            // phase previously ran silent for tens of minutes),
            // and yield so background indexing stays polite.
            progress(entries.len());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        if docs.len() >= max_docs || excerpt_bytes >= max_excerpt {
            truncated = true;
            break;
        }
        if entry.is_dir
            || entry.is_symlink
            || !is_indexable_text(&entry.path, entry.size, options.max_content_bytes)
        {
            continue;
        }
        if let (Some(prev), Some(doc)) = (
            old_entries.get(entry.path.as_path()),
            old_docs.get(entry.path.as_path()),
        ) {
            if prev.same_state(entry) {
                excerpt_bytes += doc.excerpt.len();
                docs.push((*doc).clone());
                continue;
            }
        }
        let Some(text) = read_text_file(&entry.path, options.max_content_bytes) else {
            continue;
        };
        let mut terms: HashMap<String, Vec<u32>> = HashMap::new();
        for token in tokenize_content(&text) {
            let positions = terms.entry(token.term).or_default();
            if positions.len() < MAX_POSITIONS_PER_TERM && positions.last() != Some(&token.position)
            {
                positions.push(token.position);
            }
        }
        let mut terms: Vec<(String, Vec<u32>)> = terms.into_iter().collect();
        terms.sort_by(|a, b| a.0.cmp(&b.0));
        let excerpt: String = text.chars().take(EXCERPT_CHARS).collect();
        excerpt_bytes += excerpt.len();
        docs.push(ContentDoc {
            path: entry.path.clone(),
            excerpt,
            terms,
        });
    }
    docs.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((docs, truncated))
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
    let max_entries = if options.max_entries == 0 {
        DEFAULT_MAX_ENTRIES
    } else {
        options.max_entries
    };
    let junk = |path: &Path| {
        options.skip_junk_dirs
            && path
                .file_name()
                .map(|n| JUNK_DIRS.iter().any(|j| n == *j))
                .unwrap_or(false)
    };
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
                        if entries.len() >= max_entries {
                            stats.truncated = true;
                            break;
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
            if junk(&path) {
                stats.skipped_dirs += 1;
                continue;
            }
            if entries.len() >= max_entries {
                stats.truncated = true;
                break;
            }
            match item.metadata() {
                // DirEntry::metadata does not traverse symlinks.
                Ok(meta) => {
                    let entry = IndexedEntry::new(path, &meta);
                    record(entry, &mut seen, &mut entries, &mut stack, &mut dir_mtimes);
                    if entries.len() % 2048 == 0 {
                        progress(entries.len());
                        // Polite background crawl: brief yield so
                        // indexing never saturates a core.
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        if cancel.load(Ordering::Relaxed) {
                            return Err(IndexError::Cancelled);
                        }
                    }
                }
                Err(_) => stats.skipped += 1,
            }
        }
        if stats.truncated {
            break;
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
            ..Default::default()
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
            ..Default::default()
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

    fn content_sample() -> TempDir {
        let dir = TempDir::new("index-content");
        dir.write(
            "notes/meeting.md",
            b"# Meeting\nThe quarterly budget review moved to Friday. Budget budget.\n",
        );
        dir.write("notes/todo.txt", b"buy milk, review the budget once\n");
        dir.write(
            "src/main.rs",
            b"fn quarterlyReport() { let budget_total = compute(); }\n",
        );
        dir.write("src/blob.bin", b"budget\0binary budget");
        dir.write("photo.jpg", b"budget");
        dir
    }

    #[test]
    fn content_search_word_phrase_and_ranking() {
        let dir = content_sample();
        let (index, stats) = FileIndex::build(&[dir.path().to_path_buf()]);
        // md + txt + rs indexed; .bin and .jpg are not text.
        assert_eq!(stats.content_docs, 3);
        assert_eq!(index.content_doc_count(), 3);
        assert!(index.content_term_count() > 10);

        // Word search ranks by occurrences: meeting.md (3) first.
        let hits = names(index.search("content:budget"));
        assert_eq!(hits, ["meeting.md", "main.rs", "todo.txt"]);
        // Phrase must be consecutive tokens.
        assert_eq!(
            names(index.search("content:\"quarterly budget review\"")),
            ["meeting.md"]
        );
        assert!(index.search("content:\"budget quarterly\"").is_empty());
        // Camel-case sub-word + snake-case parts.
        assert_eq!(
            names(index.search("content:quarterly")),
            ["main.rs", "meeting.md"]
        );
        assert_eq!(names(index.search("content:total")), ["main.rs"]);
        // Combined with name operators.
        assert_eq!(names(index.search("ext:md content:budget")), ["meeting.md"]);
        assert!(index.search("content:budget folder:").is_empty());
        assert!(index.search("content:nosuchword").is_empty());
    }

    #[test]
    fn content_snippets_and_round_trip() {
        let dir = content_sample();
        let (index, _) = FileIndex::build(&[dir.path().to_path_buf()]);
        let (hits, total) = index.search_hits_limit("content:\"budget review\"", 10);
        assert_eq!(total, 1);
        let snippet = hits[0].snippet.as_ref().expect("snippet");
        assert_eq!(
            &snippet.text[snippet.match_start..snippet.match_start + snippet.match_len],
            "budget review"
        );
        // Name-only queries carry no snippet.
        let (hits, _) = index.search_hits_limit("meeting", 10);
        assert!(hits[0].snippet.is_none());

        // v2 round-trip preserves content search.
        let loaded = FileIndex::from_bytes(&index.to_bytes()).unwrap();
        assert_eq!(loaded.content_doc_count(), 3);
        assert_eq!(
            names(loaded.search("content:\"quarterly budget\"")),
            ["meeting.md"]
        );

        // A v1 file (entries only) still loads, without content.
        let mut v1 = Vec::new();
        v1.extend_from_slice(MAGIC);
        v1.extend_from_slice(&1u32.to_le_bytes());
        v1.extend_from_slice(&index.built_unix.to_le_bytes());
        v1.extend_from_slice(&(index.roots.len() as u32).to_le_bytes());
        for root in &index.roots {
            write_str(&mut v1, &root.to_string_lossy());
        }
        v1.extend_from_slice(&(index.entries.len() as u32).to_le_bytes());
        for e in &index.entries {
            write_str(&mut v1, &e.path.to_string_lossy());
            v1.extend_from_slice(&e.size.to_le_bytes());
            v1.extend_from_slice(&e.modified_unix.to_le_bytes());
            v1.extend_from_slice(&e.modified_nanos.to_le_bytes());
            v1.push(kind_to_u8(e.kind));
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
            v1.push(flags);
        }
        let crc = crc32(&v1);
        v1.extend_from_slice(&crc.to_le_bytes());
        let loaded_v1 = FileIndex::from_bytes(&v1).unwrap();
        assert_eq!(loaded_v1.len(), index.len());
        assert_eq!(loaded_v1.content_doc_count(), 0);
        assert!(loaded_v1.search("content:budget").is_empty());
        assert_eq!(names(loaded_v1.search("meeting")), ["meeting.md"]);
    }

    #[test]
    fn content_refresh_and_options() {
        let dir = content_sample();
        let roots = vec![dir.path().to_path_buf()];
        let (mut index, _) = FileIndex::build(&roots);
        let cancel = AtomicBool::new(false);

        // Edit contents in place; refresh re-tokenizes the file.
        fs::write(
            dir.path().join("notes/todo.txt"),
            b"the zebra migration plan\n",
        )
        .unwrap();
        index
            .refresh(&roots, &IndexOptions::default(), &|_| {}, &cancel)
            .unwrap();
        assert_eq!(names(index.search("content:zebra")), ["todo.txt"]);
        assert!(!names(index.search("content:milk")).contains(&"todo.txt".to_string()));

        // index_content off: no documents, content search empty.
        let opts = IndexOptions {
            index_content: false,
            ..Default::default()
        };
        let (index, stats) = FileIndex::build_with(&roots, &opts, &|_| {}, &cancel).unwrap();
        assert_eq!(stats.content_docs, 0);
        assert!(index.search("content:budget").is_empty());

        // Size cap excludes larger text files.
        let opts = IndexOptions {
            max_content_bytes: 10,
            ..Default::default()
        };
        let (index, _) = FileIndex::build_with(&roots, &opts, &|_| {}, &cancel).unwrap();
        assert_eq!(index.content_doc_count(), 0);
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
    #[test]
    fn bounded_on_huge_tree_and_junk_dirs_skipped() {
        // Regression: a 2.18M-file Windows profile drove RAM to
        // 3.9 GB and never finished. Caps + junk pruning must
        // bound entries, content docs and excerpt bytes.
        let dir = TempDir::new("index-bounded");
        for d in 0..40 {
            for f in 0..50 {
                dir.write(
                    &format!("docs/d{d}/file-{f}.txt"),
                    b"alpha beta gamma delta epsilon zeta eta theta",
                );
            }
        }
        for f in 0..500 {
            dir.write(&format!("node_modules/pkg/f{f}.js"), b"junk");
            dir.write(&format!("AppData/Local/f{f}.txt"), b"junk");
        }
        let opts = IndexOptions {
            max_entries: 600,
            max_content_docs: 25,
            max_content_excerpt_bytes: 4096,
            ..Default::default()
        };
        let (index, stats) = FileIndex::build_with(
            &[dir.path().to_path_buf()],
            &opts,
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(stats.truncated, "cap must report truncated: {stats:?}");
        assert!(index.len() <= 601, "entries bounded: {}", index.len());
        assert!(index.content_doc_count() <= 25);
        assert!(stats.content_bytes <= 4096 + 2048);
        assert!(stats.skipped_dirs >= 1);
        assert!(index.search("content:alpha").len() <= 25);
        // Serialized size is bounded too (persisted, not rebuilt).
        assert!(index.to_bytes().len() < 512 * 1024);
        // Junk contents are not indexed even without caps.
        let opts = IndexOptions::default();
        let (index, stats) = FileIndex::build_with(
            &[dir.path().to_path_buf()],
            &opts,
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(stats.skipped_dirs, 2);
        assert!(index.search("f499").is_empty());
        assert!(!index.search("file-49").is_empty());
    }
}

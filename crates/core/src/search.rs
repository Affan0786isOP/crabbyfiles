//! Instant search: an in-memory name index with Everything-style operators.
//!
//! Query syntax (space-separated, AND semantics):
//! - `report` substring match on name (case-insensitive)
//! - `*.pdf` wildcard match (`*` any run, `?` single char)
//! - `ext:pdf` / `ext:pdf;docx` extension filter
//! - `size:>1mb`, `size:10kb..50mb`, `size:<=500` size filter
//! - `dm:today`, `dm:yesterday`, `dm:>2026-01-01`, `dm:2026-01-01..2026-02-01`
//! - `folder:` / `file:` kind filter, `empty:` empty files/folders marker
//! - `!draft` exclude term, `a|b` OR within one term
//! - `\downloads` (contains a path separator) matches against full path

use std::fs;
use std::path::{Path, PathBuf};

use crate::entry::{format_date_utc, now_unix};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified_unix: i64,
    pub extension: String,
}

#[derive(Debug, Default)]
pub struct SearchIndex {
    entries: Vec<IndexEntry>,
}

impl SearchIndex {
    pub fn new() -> SearchIndex {
        SearchIndex::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn add(&mut self, entry: IndexEntry) {
        self.entries.push(entry);
    }

    /// Index a folder tree recursively. Symlinked dirs are not followed.
    /// Returns the number of entries added.
    pub fn add_tree(&mut self, root: &Path) -> usize {
        let before = self.entries.len();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let read = match fs::read_dir(&dir) {
                Ok(r) => r,
                Err(_) => continue,
            };
            for item in read.flatten() {
                let meta = match item.metadata() {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let path = item.path();
                let is_dir = meta.is_dir() && !meta.file_type().is_symlink();
                self.entries.push(IndexEntry {
                    name: item.file_name().to_string_lossy().into_owned(),
                    extension: path
                        .extension()
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default(),
                    size: if is_dir { 0 } else { meta.len() },
                    modified_unix: meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0),
                    is_dir,
                    path: path.clone(),
                });
                if is_dir {
                    stack.push(path);
                }
            }
        }
        self.entries.len() - before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Run a query; results sorted by name (natural order).
    pub fn search(&self, query_text: &str) -> Vec<&IndexEntry> {
        let query = parse_query(query_text);
        let mut results: Vec<&IndexEntry> =
            self.entries.iter().filter(|e| query.matches(e)).collect();
        results.sort_by(|a, b| crate::entry::natural_cmp(&a.name, &b.name));
        results
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Term {
    Substring(String),
    Wildcard(String),
    PathSubstring(String),
    Exclude(String),
    Or(Vec<Term>),
    Ext(Vec<String>),
    Size(SizeFilter),
    Modified(DateFilter),
    FoldersOnly,
    FilesOnly,
    EmptyOnly,
}

#[derive(Debug, Clone, PartialEq)]
enum SizeFilter {
    GreaterThan(u64),
    LessThan(u64),
    AtLeast(u64),
    AtMost(u64),
    Equal(u64),
    Range(u64, u64),
}

#[derive(Debug, Clone, PartialEq)]
enum DateFilter {
    /// Inclusive day range as YYYY-MM-DD strings (lexicographic = chrono).
    Range(String, String),
    After(String),
    Before(String),
    On(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    terms: Vec<Term>,
}

fn parse_size_value(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    let (digits, mult): (&str, u64) = if let Some(d) = s.strip_suffix("tb") {
        (d, 1024u64.pow(4))
    } else if let Some(d) = s.strip_suffix("gb") {
        (d, 1024u64.pow(3))
    } else if let Some(d) = s.strip_suffix("mb") {
        (d, 1024u64.pow(2))
    } else if let Some(d) = s.strip_suffix("kb") {
        (d, 1024)
    } else if let Some(d) = s.strip_suffix('b') {
        (d, 1)
    } else {
        (s.as_str(), 1)
    };
    let value: f64 = digits.parse().ok()?;
    if value < 0.0 {
        return None;
    }
    Some((value * mult as f64) as u64)
}

fn parse_size_filter(s: &str) -> Option<SizeFilter> {
    if let Some((lo, hi)) = s.split_once("..") {
        return Some(SizeFilter::Range(
            parse_size_value(lo)?,
            parse_size_value(hi)?,
        ));
    }
    if let Some(v) = s.strip_prefix(">=") {
        Some(SizeFilter::AtLeast(parse_size_value(v)?))
    } else if let Some(v) = s.strip_prefix("<=") {
        Some(SizeFilter::AtMost(parse_size_value(v)?))
    } else if let Some(v) = s.strip_prefix('>') {
        Some(SizeFilter::GreaterThan(parse_size_value(v)?))
    } else if let Some(v) = s.strip_prefix('<') {
        Some(SizeFilter::LessThan(parse_size_value(v)?))
    } else if let Some(v) = s.strip_prefix('=') {
        Some(SizeFilter::Equal(parse_size_value(v)?))
    } else {
        Some(SizeFilter::Equal(parse_size_value(s)?))
    }
}

fn is_date(s: &str) -> bool {
    s.len() == 10
        && s.as_bytes().get(4) == Some(&b'-')
        && s.as_bytes().get(7) == Some(&b'-')
        && s.chars().all(|c| c.is_ascii_digit() || c == '-')
}

fn parse_date_filter(s: &str) -> Option<DateFilter> {
    let today = format_date_utc(now_unix());
    let yesterday = format_date_utc(now_unix() - 86_400);
    match s {
        "today" => return Some(DateFilter::On(today)),
        "yesterday" => return Some(DateFilter::On(yesterday)),
        _ => {}
    }
    if let Some((lo, hi)) = s.split_once("..") {
        if is_date(lo) && is_date(hi) {
            return Some(DateFilter::Range(lo.into(), hi.into()));
        }
        return None;
    }
    if let Some(v) = s.strip_prefix('>') {
        if is_date(v) {
            return Some(DateFilter::After(v.into()));
        }
    } else if let Some(v) = s.strip_prefix('<') {
        if is_date(v) {
            return Some(DateFilter::Before(v.into()));
        }
    } else if is_date(s) {
        return Some(DateFilter::On(s.into()));
    }
    None
}

fn parse_term(raw: &str) -> Option<Term> {
    if raw.is_empty() {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('!') {
        if !rest.is_empty() {
            return Some(Term::Exclude(rest.to_ascii_lowercase()));
        }
        return None;
    }
    if raw.contains('|') {
        let parts: Vec<Term> = raw.split('|').filter_map(parse_term).collect();
        if parts.len() > 1 {
            return Some(Term::Or(parts));
        }
        return parts.into_iter().next();
    }
    let lower = raw.to_ascii_lowercase();
    if let Some(exts) = lower.strip_prefix("ext:") {
        return Some(Term::Ext(
            exts.split(';')
                .map(|e| e.trim_start_matches('.').to_string())
                .filter(|e| !e.is_empty())
                .collect(),
        ));
    }
    if let Some(size) = lower.strip_prefix("size:") {
        if let Some(filter) = parse_size_filter(size) {
            return Some(Term::Size(filter));
        }
    }
    if let Some(dm) = lower.strip_prefix("dm:") {
        if let Some(filter) = parse_date_filter(dm) {
            return Some(Term::Modified(filter));
        }
    }
    match lower.as_str() {
        "folder:" | "folders:" => return Some(Term::FoldersOnly),
        "file:" | "files:" => return Some(Term::FilesOnly),
        "empty:" => return Some(Term::EmptyOnly),
        _ => {}
    }
    if raw.contains('/') || raw.contains('\\') {
        return Some(Term::PathSubstring(lower.replace('\\', "/")));
    }
    if raw.contains('*') || raw.contains('?') {
        return Some(Term::Wildcard(lower));
    }
    Some(Term::Substring(lower))
}

pub fn parse_query(text: &str) -> Query {
    Query {
        terms: text.split_whitespace().filter_map(parse_term).collect(),
    }
}

/// Wildcard match: `*` = any run, `?` = single char. Case-insensitive
/// (inputs are lowercased by the caller).
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    wildcard_match_inner(&p, &t)
}

fn wildcard_match_inner(p: &[char], t: &[char]) -> bool {
    if p.is_empty() {
        return t.is_empty();
    }
    match p[0] {
        '*' => {
            for skip in 0..=t.len() {
                if wildcard_match_inner(&p[1..], &t[skip..]) {
                    return true;
                }
            }
            false
        }
        '?' => !t.is_empty() && wildcard_match_inner(&p[1..], &t[1..]),
        c => !t.is_empty() && t[0] == c && wildcard_match_inner(&p[1..], &t[1..]),
    }
}

/// Borrowed fields a query matches against, so other index types
/// (e.g. the persistent file index) can reuse the operators.
pub(crate) struct MatchFields<'a> {
    pub name: &'a str,
    pub path: &'a Path,
    pub is_dir: bool,
    pub size: u64,
    pub modified_unix: i64,
    pub extension: &'a str,
}

impl Term {
    fn matches(&self, entry: &IndexEntry) -> bool {
        self.matches_fields(&MatchFields {
            name: &entry.name,
            path: &entry.path,
            is_dir: entry.is_dir,
            size: entry.size,
            modified_unix: entry.modified_unix,
            extension: &entry.extension,
        })
    }

    pub(crate) fn matches_fields(&self, entry: &MatchFields) -> bool {
        let name_lower = entry.name.to_ascii_lowercase();
        match self {
            Term::Substring(s) => name_lower.contains(s),
            Term::Wildcard(p) => wildcard_match(p, &name_lower),
            Term::PathSubstring(s) => entry
                .path
                .to_string_lossy()
                .to_ascii_lowercase()
                .replace('\\', "/")
                .contains(s),
            Term::Exclude(s) => !name_lower.contains(s),
            Term::Or(parts) => parts.iter().any(|t| t.matches_fields(entry)),
            Term::Ext(exts) => exts.iter().any(|e| e == entry.extension),
            Term::Size(filter) => match filter {
                SizeFilter::GreaterThan(v) => entry.size > *v,
                SizeFilter::LessThan(v) => entry.size < *v,
                SizeFilter::AtLeast(v) => entry.size >= *v,
                SizeFilter::AtMost(v) => entry.size <= *v,
                SizeFilter::Equal(v) => entry.size == *v,
                SizeFilter::Range(lo, hi) => entry.size >= *lo && entry.size <= *hi,
            },
            Term::Modified(filter) => {
                let day = format_date_utc(entry.modified_unix);
                match filter {
                    DateFilter::On(d) => &day == d,
                    DateFilter::After(d) => &day > d,
                    DateFilter::Before(d) => &day < d,
                    DateFilter::Range(lo, hi) => &day >= lo && &day <= hi,
                }
            }
            Term::FoldersOnly => entry.is_dir,
            Term::FilesOnly => !entry.is_dir,
            Term::EmptyOnly => entry.size == 0,
        }
    }
}

impl Query {
    pub fn matches(&self, entry: &IndexEntry) -> bool {
        self.terms.iter().all(|t| t.matches(entry))
    }

    pub(crate) fn matches_fields(&self, fields: &MatchFields) -> bool {
        self.terms.iter().all(|t| t.matches_fields(fields))
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    fn sample_index() -> (TempDir, SearchIndex) {
        let dir = TempDir::new("search");
        dir.write("downloads/report-2026.pdf", &[0u8; 2048]);
        dir.write("downloads/report-draft.pdf", &[0u8; 100]);
        dir.write("photos/cat.jpg", &[0u8; 5000]);
        dir.write("photos/dog.png", &[0u8; 10]);
        dir.write("notes.txt", b"");
        dir.mkdir("empty-folder");
        let mut index = SearchIndex::new();
        index.add_tree(dir.path());
        (dir, index)
    }

    fn names(results: Vec<&IndexEntry>) -> Vec<String> {
        results.iter().map(|e| e.name.clone()).collect()
    }

    #[test]
    fn substring_and_exclude() {
        let (_dir, index) = sample_index();
        assert_eq!(
            names(index.search("report")),
            ["report-2026.pdf", "report-draft.pdf"]
        );
        assert_eq!(names(index.search("report !draft")), ["report-2026.pdf"]);
        assert_eq!(
            names(index.search("REPORT")),
            ["report-2026.pdf", "report-draft.pdf"]
        );
    }

    #[test]
    fn operators_ext_size_kind() {
        let (_dir, index) = sample_index();
        assert_eq!(
            names(index.search("ext:pdf")),
            ["report-2026.pdf", "report-draft.pdf"]
        );
        assert_eq!(names(index.search("ext:jpg;png")), ["cat.jpg", "dog.png"]);
        assert_eq!(
            names(index.search("size:>1kb file:")),
            ["cat.jpg", "report-2026.pdf"]
        );
        assert_eq!(
            names(index.search("size:100..3kb file:")),
            ["report-2026.pdf", "report-draft.pdf"]
        );
        assert!(names(index.search("folder:")).contains(&"empty-folder".to_string()));
        assert!(names(index.search("empty: file:")).contains(&"notes.txt".to_string()));
    }

    #[test]
    fn wildcard_or_and_path() {
        let (_dir, index) = sample_index();
        assert_eq!(
            names(index.search("*.pdf")),
            ["report-2026.pdf", "report-draft.pdf"]
        );
        assert_eq!(names(index.search("cat.*")), ["cat.jpg"]);
        assert_eq!(names(index.search("jpg|png")), ["cat.jpg", "dog.png"]);
        let in_downloads = names(index.search("/downloads/ file:"));
        assert_eq!(in_downloads, ["report-2026.pdf", "report-draft.pdf"]);
    }

    #[test]
    fn date_operators() {
        let (_dir, index) = sample_index();
        // Files were just created: dm:today matches, dm:<2000-01-01 doesn't.
        assert!(!index.search("dm:today file:").is_empty());
        assert!(index.search("dm:<2000-01-01").is_empty());
        assert!(!index.search("dm:>2000-01-01 file:").is_empty());
        assert!(!index.search("dm:2000-01-01..2999-01-01 file:").is_empty());
    }

    #[test]
    fn parse_size_units() {
        assert_eq!(parse_size_value("500"), Some(500));
        assert_eq!(parse_size_value("1kb"), Some(1024));
        assert_eq!(parse_size_value("1.5mb"), Some(1_572_864));
        assert_eq!(parse_size_value("2gb"), Some(2 * 1024 * 1024 * 1024));
        assert_eq!(parse_size_value("bogus"), None);
    }
}

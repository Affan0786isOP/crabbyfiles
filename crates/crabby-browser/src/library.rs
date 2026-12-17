//! History, bookmarks and downloads models.
//!
//! All three are plain data with search/prune/transition rules —
//! the shell renders them as internal pages. Timestamps are Unix
//! seconds supplied by the caller so the models stay testable.

use std::collections::BTreeSet;

// ---------------- history ----------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub last_visited: u64,
    pub visit_count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct History {
    entries: Vec<HistoryEntry>, // most recent first
    pub max_entries: usize,
}

impl History {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            max_entries: 5_000,
        }
    }

    /// Record a visit. Internal pages are not history. Re-visiting
    /// a URL bumps its count and moves it to the front.
    pub fn record(&mut self, url: &str, title: &str, now: u64) {
        if url.starts_with("crabby://") || url.is_empty() {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|e| e.url == url) {
            let mut e = self.entries.remove(pos);
            e.visit_count += 1;
            e.last_visited = now;
            if !title.is_empty() {
                e.title = title.to_string();
            }
            self.entries.insert(0, e);
            return;
        }
        self.entries.insert(
            0,
            HistoryEntry {
                url: url.to_string(),
                title: if title.is_empty() {
                    url.to_string()
                } else {
                    title.to_string()
                },
                last_visited: now,
                visit_count: 1,
            },
        );
        self.entries.truncate(self.max_entries);
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn search(&self, query: &str) -> Vec<&HistoryEntry> {
        let q = query.to_lowercase();
        self.entries
            .iter()
            .filter(|e| {
                q.is_empty()
                    || e.url.to_lowercase().contains(&q)
                    || e.title.to_lowercase().contains(&q)
            })
            .collect()
    }

    /// Most-visited first (ties broken by recency) — start-page tiles.
    pub fn top_sites(&self, n: usize) -> Vec<&HistoryEntry> {
        let mut sorted: Vec<&HistoryEntry> = self.entries.iter().collect();
        sorted.sort_by(|a, b| {
            b.visit_count
                .cmp(&a.visit_count)
                .then(b.last_visited.cmp(&a.last_visited))
        });
        sorted.truncate(n);
        sorted
    }

    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.url != url);
        self.entries.len() != before
    }

    /// Drop entries last visited before `cutoff`. Returns count.
    pub fn prune_before(&mut self, cutoff: u64) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| e.last_visited >= cutoff);
        before - self.entries.len()
    }

    pub fn clear(&mut self) -> usize {
        let n = self.entries.len();
        self.entries.clear();
        n
    }

    /// Replace contents from a loaded profile (most-recent-first).
    pub fn restore(&mut self, entries: Vec<HistoryEntry>) {
        if self.max_entries == 0 {
            self.max_entries = 5_000;
        }
        self.entries = entries;
        self.entries.truncate(self.max_entries);
    }
}

// ---------------- bookmarks ----------------

/// Day bucket label for the history manager ("Today",
/// "Yesterday", "Earlier"). UTC days; the shell has no local
/// timezone source yet, and the label says so nowhere false --
/// buckets are by UTC calendar day.
pub fn history_day_label(last_visited: u64, now: u64) -> &'static str {
    let day = |t: u64| t / 86_400;
    if day(last_visited) >= day(now) {
        "Today"
    } else if day(last_visited) + 1 == day(now) {
        "Yesterday"
    } else {
        "Earlier"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub folder: String,
    pub added: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Bookmarks {
    items: Vec<Bookmark>,
    next_id: u64,
}

impl Bookmarks {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
        }
    }

    /// Add, or update the title/folder if the URL is already saved.
    /// Returns true when a new bookmark was created.
    pub fn add(&mut self, title: &str, url: &str, folder: &str, now: u64) -> bool {
        if let Some(existing) = self.items.iter_mut().find(|b| b.url == url) {
            if !title.is_empty() {
                existing.title = title.to_string();
            }
            existing.folder = folder.to_string();
            return false;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Bookmark {
            id,
            title: if title.is_empty() {
                url.to_string()
            } else {
                title.to_string()
            },
            url: url.to_string(),
            folder: folder.to_string(),
            added: now,
        });
        true
    }

    pub fn contains(&self, url: &str) -> bool {
        self.items.iter().any(|b| b.url == url)
    }

    /// Star-button behavior. Returns true if now bookmarked.
    pub fn toggle(&mut self, title: &str, url: &str, now: u64) -> bool {
        if self.contains(url) {
            self.items.retain(|b| b.url != url);
            false
        } else {
            self.add(title, url, "", now);
            true
        }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|b| b.id != id);
        self.items.len() != before
    }

    pub fn rename(&mut self, id: u64, title: &str) -> bool {
        match self.items.iter_mut().find(|b| b.id == id) {
            Some(b) if !title.trim().is_empty() => {
                b.title = title.trim().to_string();
                true
            }
            _ => false,
        }
    }
    pub fn set_folder(&mut self, id: u64, folder: &str) -> bool {
        match self.items.iter_mut().find(|b| b.id == id) {
            Some(b) => {
                b.folder = folder.trim().to_string();
                true
            }
            _ => false,
        }
    }
    pub fn items(&self) -> &[Bookmark] {
        &self.items
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn folders(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|b| b.folder.clone())
            .filter(|f| !f.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn in_folder<'a>(&'a self, folder: &'a str) -> Vec<&'a Bookmark> {
        self.items.iter().filter(|b| b.folder == folder).collect()
    }

    pub fn search(&self, query: &str) -> Vec<&Bookmark> {
        let q = query.to_lowercase();
        self.items
            .iter()
            .filter(|b| {
                q.is_empty()
                    || b.url.to_lowercase().contains(&q)
                    || b.title.to_lowercase().contains(&q)
                    || b.folder.to_lowercase().contains(&q)
            })
            .collect()
    }

    /// Replace contents from a loaded profile.
    pub fn restore(&mut self, items: Vec<Bookmark>) {
        self.next_id = items.iter().map(|b| b.id).max().unwrap_or(0) + 1;
        self.items = items;
    }

    /// Netscape bookmark-file export (the format every browser
    /// imports). Folder becomes a flat `FOLDER` attribute grouping
    /// is intentionally simple at P1: one level, in add order.
    pub fn export_html(&self) -> String {
        let mut out = String::from(
            "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" \
             CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n\
             <H1>Bookmarks</H1>\n<DL><p>\n",
        );
        for b in &self.items {
            out.push_str(&format!(
                "    <DT><A HREF=\"{}\" ADD_DATE=\"{}\">{}</A>\n",
                html_escape(&b.url),
                b.added,
                html_escape(&b.title),
            ));
        }
        out.push_str("</DL><p>\n");
        out
    }

    /// Import the same format (also reads Chrome/Firefox exports):
    /// every `HREF="..."` anchor becomes a bookmark. Returns count
    /// of newly added bookmarks.
    pub fn import_html(&mut self, html: &str, now: u64) -> usize {
        let mut added = 0;
        let lower = html.to_lowercase();
        let mut cursor = 0;
        while let Some(rel) = lower[cursor..].find("href=\"") {
            let start = cursor + rel + 6;
            let Some(end_rel) = html[start..].find('"') else {
                break;
            };
            let url = html_unescape(&html[start..start + end_rel]);
            let after = start + end_rel;
            // Title is the text between the next '>' and '</a>'.
            let title = match (html[after..].find('>'), lower[after..].find("</a>")) {
                (Some(gt), Some(close)) if gt < close => {
                    html_unescape(html[after + gt + 1..after + close].trim())
                }
                _ => String::new(),
            };
            if (url.starts_with("http://") || url.starts_with("https://"))
                && self.add(&title, &url, "", now)
            {
                added += 1;
            }
            cursor = after + 1;
        }
        added
    }
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn html_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

// ---------------- downloads ----------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Queued,
    Active,
    Paused,
    Complete,
    Failed,
    Cancelled,
}

impl DownloadState {
    pub fn label(self) -> &'static str {
        match self {
            DownloadState::Queued => "Queued",
            DownloadState::Active => "Downloading",
            DownloadState::Paused => "Paused",
            DownloadState::Complete => "Complete",
            DownloadState::Failed => "Failed",
            DownloadState::Cancelled => "Cancelled",
        }
    }
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            DownloadState::Complete | DownloadState::Failed | DownloadState::Cancelled
        )
    }
}

#[derive(Clone, Debug)]
pub struct Download {
    pub id: u64,
    pub filename: String,
    pub source_url: String,
    pub total_bytes: Option<u64>,
    pub received_bytes: u64,
    pub state: DownloadState,
    pub started: u64,
    pub error: Option<String>,
    /// Where the completed file was saved (real downloads);
    /// None for list-only/legacy entries.
    pub saved_path: Option<String>,
}

impl Download {
    pub fn progress(&self) -> Option<f32> {
        match self.total_bytes {
            Some(total) if total > 0 => {
                Some((self.received_bytes as f32 / total as f32).clamp(0.0, 1.0))
            }
            _ => None,
        }
    }
    pub fn eta_seconds(&self, bytes_per_sec: u64) -> Option<u64> {
        let total = self.total_bytes?;
        if bytes_per_sec == 0 || self.state != DownloadState::Active {
            return None;
        }
        Some(total.saturating_sub(self.received_bytes) / bytes_per_sec)
    }
    pub fn size_label(&self) -> String {
        match self.total_bytes {
            Some(total) => format!(
                "{} of {}",
                human_bytes(self.received_bytes),
                human_bytes(total)
            ),
            None => human_bytes(self.received_bytes),
        }
    }
}

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Last path segment of a URL as a safe local filename: query and
/// fragment dropped, percent-escapes decoded for common cases,
/// path separators and Windows-illegal characters replaced, and
/// `..`/empty results fall back to `download`.
pub fn filename_from_url(url: &str) -> String {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim_end_matches('/');
    let last = path.rsplit('/').next().unwrap_or("");
    sanitize_filename(&percent_decode(last))
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            // Bidi/format controls can spoof the displayed name
            // (e.g. U+202E reversing the extension).
            '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}' => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        return "download".to_string();
    }
    // Windows reserved device stems cannot be created there.
    let stem = trimmed.split('.').next().unwrap_or("").to_ascii_uppercase();
    let mut name = if matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    };
    // Cap well under the 255-byte filesystem limit, keeping a
    // short extension, on a char boundary.
    const MAX_NAME_BYTES: usize = 200;
    if name.len() > MAX_NAME_BYTES {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e)
            .filter(|e| !e.is_empty() && e.len() <= 10)
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let mut cut = MAX_NAME_BYTES - ext.len();
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name.truncate(cut);
        name.push_str(&ext);
    }
    name
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // Byte-based: slicing the &str here panics when the
        // two bytes after '%' split a multi-byte char.
        let decoded = if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
            match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(hi), Some(lo)) => Some(hi * 16 + lo),
                _ => None,
            }
        } else {
            None
        };
        if let Some(v) = decoded {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Clone, Debug, Default)]
pub struct Downloads {
    items: Vec<Download>, // newest first
    next_id: u64,
}

impl Downloads {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
        }
    }

    pub fn start(&mut self, url: &str, total_bytes: Option<u64>, now: u64) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.items.insert(
            0,
            Download {
                id,
                filename: filename_from_url(url),
                source_url: url.to_string(),
                total_bytes,
                received_bytes: 0,
                state: DownloadState::Active,
                started: now,
                error: None,
                saved_path: None,
            },
        );
        id
    }

    /// Start with a server/link-suggested filename (already
    /// sanitized by the caller; sanitized again here).
    pub fn start_named(
        &mut self,
        url: &str,
        filename: &str,
        total_bytes: Option<u64>,
        now: u64,
    ) -> u64 {
        let id = self.start(url, total_bytes, now);
        if let Some(d) = self.get_mut(id) {
            d.filename = sanitize_filename(filename);
        }
        id
    }

    /// Mark complete with the path the bytes were saved to.
    pub fn complete(&mut self, id: u64, received: u64, saved_path: &str) -> bool {
        match self.get_mut(id) {
            Some(d) if !d.state.is_finished() => {
                d.received_bytes = received;
                d.total_bytes = Some(received);
                d.state = DownloadState::Complete;
                d.saved_path = Some(saved_path.to_string());
                d.error = None;
                // The saved name may differ (collision suffix).
                if let Some(name) = std::path::Path::new(saved_path).file_name() {
                    d.filename = name.to_string_lossy().into_owned();
                }
                true
            }
            _ => false,
        }
    }

    pub fn items(&self) -> &[Download] {
        &self.items
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn active_count(&self) -> usize {
        self.items
            .iter()
            .filter(|d| d.state == DownloadState::Active)
            .count()
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut Download> {
        self.items.iter_mut().find(|d| d.id == id)
    }

    /// Advance progress; reaching the total completes the download.
    pub fn advance(&mut self, id: u64, received: u64) {
        if let Some(d) = self.get_mut(id) {
            if d.state == DownloadState::Active {
                d.received_bytes = received;
                if let Some(total) = d.total_bytes {
                    if received >= total {
                        d.received_bytes = total;
                        d.state = DownloadState::Complete;
                    }
                }
            }
        }
    }

    pub fn pause(&mut self, id: u64) -> bool {
        match self.get_mut(id) {
            Some(d) if d.state == DownloadState::Active => {
                d.state = DownloadState::Paused;
                true
            }
            _ => false,
        }
    }
    pub fn resume(&mut self, id: u64) -> bool {
        match self.get_mut(id) {
            Some(d) if d.state == DownloadState::Paused => {
                d.state = DownloadState::Active;
                true
            }
            _ => false,
        }
    }
    pub fn cancel(&mut self, id: u64) -> bool {
        match self.get_mut(id) {
            Some(d) if !d.state.is_finished() => {
                d.state = DownloadState::Cancelled;
                true
            }
            _ => false,
        }
    }
    pub fn fail(&mut self, id: u64, error: impl Into<String>) -> bool {
        match self.get_mut(id) {
            Some(d) if !d.state.is_finished() => {
                d.state = DownloadState::Failed;
                d.error = Some(error.into());
                true
            }
            _ => false,
        }
    }

    /// Remove finished entries from the list (files untouched).
    pub fn search(&self, query: &str) -> Vec<&Download> {
        let q = query.trim().to_lowercase();
        self.items
            .iter()
            .filter(|d| {
                q.is_empty()
                    || d.filename.to_lowercase().contains(&q)
                    || d.source_url.to_lowercase().contains(&q)
            })
            .collect()
    }
    pub fn clear_finished(&mut self) -> usize {
        let before = self.items.len();
        self.items.retain(|d| !d.state.is_finished());
        before - self.items.len()
    }

    pub fn clear_all(&mut self) -> usize {
        let n = self.items.len();
        self.items.clear();
        n
    }

    /// Replace contents from a loaded profile.
    pub fn restore(&mut self, items: Vec<Download>) {
        self.next_id = items.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        self.items = items;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_dedupes_counts_and_skips_internal() {
        let mut h = History::new();
        h.record("crabby://history", "History", 10);
        assert!(h.is_empty());
        h.record("https://example.com/", "Example", 10);
        h.record("https://example.org/", "Org", 20);
        h.record("https://example.com/", "Example Domain", 30);
        assert_eq!(h.len(), 2);
        assert_eq!(h.entries()[0].url, "https://example.com/");
        assert_eq!(h.entries()[0].visit_count, 2);
        assert_eq!(h.entries()[0].title, "Example Domain");
        assert_eq!(h.search("ORG").len(), 1);
        assert_eq!(h.top_sites(1)[0].url, "https://example.com/");
        assert_eq!(h.prune_before(25), 1);
        assert!(h.remove("https://example.com/"));
        assert!(h.is_empty());
    }

    #[test]
    fn bookmark_toggle_and_folders() {
        let mut b = Bookmarks::new();
        assert!(b.toggle("CrabbyFiles", "https://crabbyfiles.com/", 1));
        assert!(b.contains("https://crabbyfiles.com/"));
        assert!(!b.toggle("CrabbyFiles", "https://crabbyfiles.com/", 2));
        b.add("Docs", "https://example.com/docs", "Reading", 3);
        b.add("Docs v2", "https://example.com/docs", "Reading", 4);
        assert_eq!(b.len(), 1);
        assert_eq!(b.items()[0].title, "Docs v2");
        assert_eq!(b.folders(), vec!["Reading".to_string()]);
        assert_eq!(b.in_folder("Reading").len(), 1);
    }

    #[test]
    fn bookmark_export_import_roundtrip() {
        let mut b = Bookmarks::new();
        b.add("A & B", "https://example.com/?a=1&b=2", "", 100);
        b.add("Plain", "https://example.org/", "", 101);
        let html = b.export_html();
        assert!(html.contains("NETSCAPE-Bookmark-file-1"));
        let mut imported = Bookmarks::new();
        assert_eq!(imported.import_html(&html, 200), 2);
        assert_eq!(imported.items()[0].title, "A & B");
        assert_eq!(imported.items()[0].url, "https://example.com/?a=1&b=2");
        // Re-import adds nothing new.
        assert_eq!(imported.import_html(&html, 201), 0);
    }

    #[test]
    fn download_lifecycle_and_progress() {
        let mut d = Downloads::new();
        let id = d.start(
            "https://example.com/files/report%20final.pdf?dl=1",
            Some(1000),
            5,
        );
        assert_eq!(d.items()[0].filename, "report final.pdf");
        d.advance(id, 250);
        assert_eq!(d.items()[0].progress(), Some(0.25));
        assert_eq!(d.items()[0].eta_seconds(250), Some(3));
        assert!(d.pause(id));
        d.advance(id, 900); // paused: no progress
        assert_eq!(d.items()[0].received_bytes, 250);
        assert!(d.resume(id));
        d.advance(id, 5000); // overshoot clamps and completes
        assert_eq!(d.items()[0].state, DownloadState::Complete);
        assert_eq!(d.items()[0].received_bytes, 1000);
        assert!(!d.cancel(id)); // finished downloads cannot cancel
        assert_eq!(d.clear_finished(), 1);
        assert!(d.is_empty());
    }

    #[test]
    fn filename_safety() {
        assert_eq!(
            filename_from_url("https://x.example/../../etc/passwd"),
            "passwd"
        );
        assert_eq!(filename_from_url("https://x.example/"), "x.example");
        assert_eq!(sanitize_filename(".."), "download");
        assert_eq!(sanitize_filename("a/b:c*.txt"), "a_b_c_.txt");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn manager_search_rename_and_day_labels() {
        let mut d = Downloads::new();
        d.start("https://example.com/files/Field-Guide.pdf", Some(10), 1);
        d.start("https://example.com/app.zip", Some(10), 2);
        assert_eq!(d.search("field").len(), 1);
        assert_eq!(d.search("EXAMPLE").len(), 2);
        assert_eq!(d.search("").len(), 2);
        let mut b = Bookmarks::new();
        b.add("Old", "https://example.com/", "", 1);
        let id = b.items()[0].id;
        assert!(b.rename(id, "New name"));
        assert!(b.set_folder(id, "Reading"));
        assert_eq!(b.items()[0].title, "New name");
        assert_eq!(b.folders(), vec!["Reading".to_string()]);
        assert!(!b.rename(999, "x"));
        let now = 86_400 * 100 + 3600;
        assert_eq!(history_day_label(now, now), "Today");
        assert_eq!(history_day_label(now - 86_400, now), "Yesterday");
        assert_eq!(history_day_label(now - 86_400 * 9, now), "Earlier");
    }
}

//! History, bookmarks and downloads models.
//!
//! All three are plain data with search/prune/transition rules —
//! the shell renders them as internal pages. Timestamps are Unix
//! seconds supplied by the caller so the models stay testable.

use std::collections::BTreeSet;

/// Bounds so a hostile page, import file, agent call or corrupt
/// profile cannot grow the library (and the profile file on
/// disk) without limit. Titles/folders are display text, URLs
/// are capped well above any real address.
pub const MAX_URL_BYTES: usize = 8192;
pub const MAX_TITLE_CHARS: usize = 512;
pub const MAX_BOOKMARKS: usize = 10_000;
pub const MAX_DOWNLOADS: usize = 1_000;

/// Strip control/bidi-format characters (title spoofing, profile
/// line injection) and cap length on a char boundary.
pub fn clean_display_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

/// A URL safe to store in history/bookmarks/downloads: http,
/// https or file (plus crabby:// for bookmarks), normalized
/// through the URL parser so userinfo credentials never persist
/// and hostile spellings canonicalize. `data:`/`javascript:`
/// and friends are refused: a stored script/data URL is a
/// click-to-run payload and leaks its whole body into history.
pub fn storable_url(url: &str, allow_internal: bool) -> Option<String> {
    let cleaned = crate::url::preprocess_url_input(url);
    if cleaned.is_empty() || cleaned.len() > MAX_URL_BYTES {
        return None;
    }
    if allow_internal && cleaned.to_ascii_lowercase().starts_with("crabby://") {
        let name = cleaned[9..].split(['/', '?', '#']).next().unwrap_or("");
        return crate::url::InternalPage::from_name(&name.to_ascii_lowercase())
            .map(|page| page.url().to_string());
    }
    let parsed = crate::url::parse_absolute(&cleaned)?;
    if matches!(parsed.scheme.as_str(), "http" | "https" | "file") {
        Some(parsed.display())
    } else {
        None
    }
}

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

    /// Record a visit. Internal/data/script pages are not
    /// history. Re-visiting a URL bumps its count and moves it
    /// to the front. Credentials in the URL never persist.
    pub fn record(&mut self, url: &str, title: &str, now: u64) {
        let Some(url) = storable_url(url, false) else {
            return;
        };
        let title = clean_display_text(title, MAX_TITLE_CHARS);
        if let Some(pos) = self.entries.iter().position(|e| e.url == url) {
            let mut e = self.entries.remove(pos);
            e.visit_count = e.visit_count.saturating_add(1);
            e.last_visited = now;
            if !title.is_empty() {
                e.title = title;
            }
            self.entries.insert(0, e);
            return;
        }
        self.entries.insert(
            0,
            HistoryEntry {
                title: if title.is_empty() { url.clone() } else { title },
                url,
                last_visited: now,
                visit_count: 1,
            },
        );
        let cap = if self.max_entries == 0 {
            5_000
        } else {
            self.max_entries
        };
        self.entries.truncate(cap);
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
        // A corrupt/hostile profile gets the same rules as live
        // recording: storable URLs only, deduped, capped.
        let mut seen = std::collections::HashSet::new();
        self.entries = entries
            .into_iter()
            .filter_map(|mut e| {
                e.url = storable_url(&e.url, false)?;
                e.title = clean_display_text(&e.title, MAX_TITLE_CHARS);
                if e.title.is_empty() {
                    e.title = e.url.clone();
                }
                e.visit_count = e.visit_count.max(1);
                seen.insert(e.url.clone()).then_some(e)
            })
            .take(self.max_entries)
            .collect();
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

    /// Add, or update the title/folder if the URL is already
    /// saved. Returns true when a new bookmark was created.
    /// Non-storable schemes (javascript:/data:/...) are refused
    /// outright, so an import or agent call cannot plant a
    /// click-to-run bookmark; credentials never persist.
    pub fn add(&mut self, title: &str, url: &str, folder: &str, now: u64) -> bool {
        let Some(url) = storable_url(url, true) else {
            return false;
        };
        let title = clean_display_text(title, MAX_TITLE_CHARS);
        let folder = clean_display_text(folder, 128);
        if let Some(existing) = self.items.iter_mut().find(|b| b.url == url) {
            if !title.is_empty() {
                existing.title = title;
            }
            existing.folder = folder;
            return false;
        }
        if self.items.len() >= MAX_BOOKMARKS {
            return false;
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.items.push(Bookmark {
            id,
            title: if title.is_empty() { url.clone() } else { title },
            url,
            folder,
            added: now,
        });
        true
    }

    pub fn contains(&self, url: &str) -> bool {
        match storable_url(url, true) {
            Some(normalized) => self.items.iter().any(|b| b.url == normalized),
            None => false,
        }
    }

    /// Star-button behavior. Returns true if now bookmarked.
    pub fn toggle(&mut self, title: &str, url: &str, now: u64) -> bool {
        if self.contains(url) {
            let normalized = storable_url(url, true).unwrap_or_default();
            self.items.retain(|b| b.url != normalized);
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
                b.title = clean_display_text(title, MAX_TITLE_CHARS);
                true
            }
            _ => false,
        }
    }
    pub fn set_folder(&mut self, id: u64, folder: &str) -> bool {
        match self.items.iter_mut().find(|b| b.id == id) {
            Some(b) => {
                b.folder = clean_display_text(folder, 128);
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
        let mut seen = std::collections::HashSet::new();
        self.items = items
            .into_iter()
            .filter_map(|mut b| {
                b.url = storable_url(&b.url, true)?;
                b.title = clean_display_text(&b.title, MAX_TITLE_CHARS);
                if b.title.is_empty() {
                    b.title = b.url.clone();
                }
                b.folder = clean_display_text(&b.folder, 128);
                seen.insert(b.url.clone()).then_some(b)
            })
            .take(MAX_BOOKMARKS)
            .collect();
        // Renumber: profile ids may collide after filtering.
        for (i, b) in self.items.iter_mut().enumerate() {
            b.id = (i + 1) as u64;
        }
        self.next_id = self.items.len() as u64 + 1;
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
        // Bound the scan: a multi-GB "bookmark file" is not one.
        let html = &html[..html.len().min(16 * 1024 * 1024)];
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
    /// HTTP validators from the response that produced the
    /// bytes held so far. Resume is only safe with one of
    /// these (`If-Range`); without, a retry must restart.
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// Fetch attempts so far (1 = first try). Bounded by
    /// [`MAX_DOWNLOAD_ATTEMPTS`] so retry cannot loop forever.
    pub attempts: u32,
    /// SHA-256 (lowercase hex) of the saved bytes, recorded
    /// only after verification at completion.
    pub sha256: Option<String>,
    /// Optional caller-pinned SHA-256 the saved bytes must
    /// match; a mismatch fails the download before saving.
    pub expected_sha256: Option<String>,
}

/// Retry bound: a download that keeps failing stays failed
/// instead of hammering the server on every resume click.
pub const MAX_DOWNLOAD_ATTEMPTS: u32 = 5;
/// Validator strings are server-controlled; cap them.
pub const MAX_VALIDATOR_CHARS: usize = 256;

/// Clean an HTTP validator (ETag / Last-Modified) for storage
/// and later `If-Range` use: control/bidi chars stripped,
/// length capped, empty becomes None. Weak ETags (`W/"..."`)
/// are kept verbatim -- If-Range must send the exact value,
/// and the resume planner refuses weak validators (RFC 9110:
/// If-Range requires a strong validator).
pub fn clean_validator(value: Option<&str>) -> Option<String> {
    let cleaned = clean_display_text(value?, MAX_VALIDATOR_CHARS);
    (!cleaned.is_empty()).then_some(cleaned)
}

/// A validated SHA-256 pin: exactly 64 hex chars, normalized
/// to lowercase. Anything else is refused, never stored.
pub fn clean_sha256(value: &str) -> Option<String> {
    let v = value.trim();
    (v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())).then(|| v.to_ascii_lowercase())
}

/// How a paused/failed download may continue. The fetch layer
/// is whole-body today, so this is the contract a streaming
/// resume must obey; it is also what `retry` uses to decide
/// whether held bytes may be kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumePlan {
    /// Nothing held (or nothing trustworthy): fetch from byte 0.
    Fresh { reason: &'static str },
    /// Send `Range: bytes=<from>-` with `If-Range: <validator>`.
    /// A 200 (not 206) answer means the resource changed:
    /// discard held bytes, never append.
    Range { from: u64, if_range: String },
    /// All bytes already held; only verification remains.
    VerifyOnly,
    /// Complete/cancelled/attempts exhausted: no resume.
    NotResumable { reason: &'static str },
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
    /// Strong validator usable for If-Range: a strong ETag
    /// first, else Last-Modified. Weak ETags never qualify.
    pub fn strong_validator(&self) -> Option<&str> {
        if let Some(etag) = &self.etag {
            if !etag.starts_with("W/") {
                return Some(etag);
            }
        }
        self.last_modified.as_deref()
    }

    pub fn resume_plan(&self) -> ResumePlan {
        match self.state {
            DownloadState::Complete => {
                return ResumePlan::NotResumable {
                    reason: "already complete",
                }
            }
            DownloadState::Cancelled => {
                return ResumePlan::NotResumable {
                    reason: "cancelled downloads restart as a new download",
                }
            }
            DownloadState::Active | DownloadState::Queued => {
                return ResumePlan::NotResumable {
                    reason: "already in progress",
                }
            }
            DownloadState::Paused | DownloadState::Failed => {}
        }
        if self.attempts >= MAX_DOWNLOAD_ATTEMPTS {
            return ResumePlan::NotResumable {
                reason: "retry limit reached",
            };
        }
        if self.received_bytes == 0 {
            return ResumePlan::Fresh {
                reason: "no bytes held",
            };
        }
        if let Some(total) = self.total_bytes {
            if self.received_bytes >= total {
                return ResumePlan::VerifyOnly;
            }
        }
        match self.strong_validator() {
            Some(v) => ResumePlan::Range {
                from: self.received_bytes,
                if_range: v.to_string(),
            },
            None => ResumePlan::Fresh {
                reason: "no strong validator; appending could splice two versions",
            },
        }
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
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
            | '\u{00ad}' => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches(['.', ' ']).trim();
    // A leading dash reads as a flag to tools that open the file.
    let trimmed = trimmed.strip_prefix('-').unwrap_or(trimmed).trim_start();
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
            | "COM0"
            | "LPT0"
            | "CONIN$"
            | "CONOUT$"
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
        self.next_id = self.next_id.saturating_add(1);
        // Cap the list: prune oldest finished first, then oldest.
        while self.items.len() >= MAX_DOWNLOADS {
            let victim = self
                .items
                .iter()
                .rposition(|d| d.state.is_finished())
                .unwrap_or(self.items.len() - 1);
            self.items.remove(victim);
        }
        // A data: source URL is the file body itself; never
        // persist it into the profile/download list.
        let source_url =
            storable_url(url, false).unwrap_or_else(|| "data: (embedded download)".to_string());
        self.items.insert(
            0,
            Download {
                id,
                filename: filename_from_url(url),
                source_url,
                total_bytes,
                received_bytes: 0,
                state: DownloadState::Active,
                started: now,
                error: None,
                saved_path: None,
                etag: None,
                last_modified: None,
                attempts: 1,
                sha256: None,
                expected_sha256: None,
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

    /// Record response metadata (total + validators) for a
    /// download in flight. Validators are cleaned/capped;
    /// a later response replaces them (the bytes held then
    /// belong to that response).
    pub fn note_response(
        &mut self,
        id: u64,
        total_bytes: Option<u64>,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> bool {
        match self.get_mut(id) {
            Some(d) if !d.state.is_finished() => {
                if total_bytes.is_some() {
                    d.total_bytes = total_bytes;
                }
                if let Some(v) = clean_validator(etag) {
                    d.etag = Some(v);
                }
                if let Some(v) = clean_validator(last_modified) {
                    d.last_modified = Some(v);
                }
                true
            }
            _ => false,
        }
    }

    /// Pin the SHA-256 the finished bytes must match.
    /// Refused (false) for malformed pins or finished rows.
    pub fn set_expected_sha256(&mut self, id: u64, hex: &str) -> bool {
        let Some(pin) = clean_sha256(hex) else {
            return false;
        };
        match self.get_mut(id) {
            Some(d) if !d.state.is_finished() => {
                d.expected_sha256 = Some(pin);
                true
            }
            _ => false,
        }
    }

    /// Verify candidate bytes against the recorded total and
    /// the optional SHA-256 pin BEFORE they are saved.
    /// Returns the bytes' SHA-256 hex on success; on failure
    /// the download is marked Failed with the reason and
    /// nothing may be saved. This is what stops a truncated
    /// or substituted body from being recorded Complete.
    pub fn verify_bytes(&mut self, id: u64, bytes: &[u8]) -> Result<String, String> {
        let Some(d) = self.get_mut(id) else {
            return Err(format!("no download with id {id}"));
        };
        if d.state.is_finished() {
            return Err(format!("download {id} is already finished"));
        }
        let digest = crate::downloads::sha256_hex(bytes);
        let problem = if let Some(total) = d.total_bytes {
            (bytes.len() as u64 != total).then(|| {
                format!(
                    "size mismatch: server promised {} but {} arrived; nothing was saved",
                    human_bytes(total),
                    human_bytes(bytes.len() as u64)
                )
            })
        } else {
            None
        }
        .or_else(|| {
            d.expected_sha256
                .as_ref()
                .filter(|pin| *pin != &digest)
                .map(|pin| {
                    format!("SHA-256 mismatch: expected {pin}, got {digest}; nothing was saved")
                })
        });
        match problem {
            Some(msg) => {
                d.state = DownloadState::Failed;
                d.error = Some(clean_display_text(&msg, MAX_TITLE_CHARS));
                Err(msg)
            }
            None => Ok(digest),
        }
    }

    /// Mark complete with the path the bytes were saved to.
    /// A known total that disagrees with `received` is a
    /// truncation, not a completion: the row fails instead
    /// of silently rewriting the total to whatever arrived.
    pub fn complete(&mut self, id: u64, received: u64, saved_path: &str) -> bool {
        self.complete_verified(id, received, saved_path, None)
    }

    /// [`complete`](Self::complete) plus the verified SHA-256
    /// of the saved bytes (from [`verify_bytes`](Self::verify_bytes)).
    /// A digest that contradicts a pinned expectation fails
    /// the row even if the caller skipped verification.
    pub fn complete_verified(
        &mut self,
        id: u64,
        received: u64,
        saved_path: &str,
        sha256: Option<&str>,
    ) -> bool {
        let Some(d) = self.get_mut(id) else {
            return false;
        };
        if d.state.is_finished() {
            return false;
        }
        let digest = sha256.and_then(clean_sha256);
        let problem = if let Some(total) = d.total_bytes {
            (received != total).then(|| {
                format!(
                    "size mismatch: expected {} but {} was saved",
                    human_bytes(total),
                    human_bytes(received)
                )
            })
        } else {
            None
        }
        .or_else(|| match (&d.expected_sha256, &digest) {
            (Some(pin), Some(got)) if pin != got => {
                Some(format!("SHA-256 mismatch: expected {pin}, got {got}"))
            }
            (Some(_), None) => {
                Some("a SHA-256 was pinned but completion carried no verified digest".into())
            }
            _ => None,
        });
        if let Some(msg) = problem {
            d.state = DownloadState::Failed;
            d.error = Some(clean_display_text(&msg, MAX_TITLE_CHARS));
            return false;
        }
        d.received_bytes = received;
        d.total_bytes = Some(received);
        d.state = DownloadState::Complete;
        d.saved_path = Some(saved_path.to_string());
        d.error = None;
        if digest.is_some() {
            d.sha256 = digest;
        }
        // The saved name may differ (collision suffix).
        if let Some(name) = std::path::Path::new(saved_path).file_name() {
            d.filename = name.to_string_lossy().into_owned();
        }
        true
    }

    /// Retry a paused/failed download within the attempt
    /// bound. Held bytes are kept only when the resume plan
    /// can range-request them safely; otherwise the retry
    /// restarts from byte 0 (validators dropped with them).
    /// Returns the plan the fetch layer must follow.
    pub fn retry(&mut self, id: u64) -> Option<ResumePlan> {
        let plan = self.items.iter().find(|d| d.id == id)?.resume_plan();
        if matches!(plan, ResumePlan::NotResumable { .. }) {
            return None;
        }
        let d = self.get_mut(id)?;
        d.attempts = d.attempts.saturating_add(1);
        d.error = None;
        d.state = DownloadState::Queued;
        if matches!(plan, ResumePlan::Fresh { .. }) {
            d.received_bytes = 0;
            d.etag = None;
            d.last_modified = None;
        }
        Some(plan)
    }

    pub fn resume_plan(&self, id: u64) -> Option<ResumePlan> {
        self.items
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.resume_plan())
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
                // Progress never regresses: a stale/duplicate
                // report must not rewind held bytes (resume
                // planning trusts this number).
                d.received_bytes = d.received_bytes.max(received);
                if let Some(total) = d.total_bytes {
                    if d.received_bytes >= total {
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
                d.error = Some(clean_display_text(&error.into(), MAX_TITLE_CHARS));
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
        self.items = items
            .into_iter()
            .map(|mut d| {
                d.filename = sanitize_filename(&d.filename);
                d.source_url = storable_url(&d.source_url, false)
                    .unwrap_or_else(|| "data: (embedded download)".to_string());
                d.error = d.error.map(|e| clean_display_text(&e, MAX_TITLE_CHARS));
                d.etag = clean_validator(d.etag.as_deref());
                d.last_modified = clean_validator(d.last_modified.as_deref());
                d.sha256 = d.sha256.as_deref().and_then(clean_sha256);
                d.expected_sha256 = d.expected_sha256.as_deref().and_then(clean_sha256);
                d.attempts = d.attempts.clamp(1, MAX_DOWNLOAD_ATTEMPTS);
                if d.state == DownloadState::Active {
                    d.state = DownloadState::Paused;
                }
                // Held bytes cannot exceed the promised total,
                // and a Complete row whose sizes disagree is a
                // truncated save, not a completion.
                if let Some(total) = d.total_bytes {
                    if d.state == DownloadState::Complete && d.received_bytes != total {
                        d.state = DownloadState::Failed;
                        d.error = Some(
                            "restored as failed: saved size disagrees with the recorded total"
                                .into(),
                        );
                    }
                    d.received_bytes = d.received_bytes.min(total);
                }
                d
            })
            .take(MAX_DOWNLOADS)
            .collect();
        for (i, d) in self.items.iter_mut().enumerate() {
            d.id = (i + 1) as u64;
        }
        self.next_id = self.items.len() as u64 + 1;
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

    #[test]
    fn leap2_library_privacy_and_bounds() {
        let mut h = History::new();
        h.record("data:text/html,<h1>secret</h1>", "Data", 1);
        h.record("javascript:alert(1)", "JS", 2);
        h.record(
            "https://user:pass@example.com/a?x=1",
            "Ex\nample\u{202e}",
            3,
        );
        assert_eq!(h.len(), 1);
        assert_eq!(h.entries()[0].url, "https://example.com/a?x=1");
        assert!(!h.entries()[0].title.contains('\n'));
        let mut b = Bookmarks::new();
        assert!(!b.add("Evil", "javascript:alert(1)", "", 1));
        assert!(!b.add("Evil", "data:text/html,hi", "", 1));
        assert!(b.add("Ok", "https://user:pass@example.com/", "", 1));
        assert_eq!(b.items()[0].url, "https://example.com/");
        // Import cannot plant script bookmarks either.
        let html =
            "<DT><A HREF=\"javascript:alert(1)\">x</A><DT><A HREF=\"https://ok.example/\">ok</A>";
        assert_eq!(b.import_html(html, 2), 1);
        // Restore filters hostile profile rows.
        let mut b2 = Bookmarks::new();
        b2.restore(vec![Bookmark {
            id: 9,
            title: "x".into(),
            url: "javascript:alert(1)".into(),
            folder: "".into(),
            added: 0,
        }]);
        assert!(b2.is_empty());
        // Filename spoofing / reserved / flag names.
        assert_eq!(sanitize_filename("-rf.txt"), "rf.txt");
        assert_eq!(sanitize_filename("CONIN$.txt"), "_CONIN$.txt");
        assert!(!sanitize_filename("report\u{202e}fdp.exe").contains('\u{202e}'));
        assert_eq!(sanitize_filename("name.txt. ."), "name.txt");
    }

    #[test]
    fn leap3_resume_plan_and_retry_bounds() {
        let mut d = Downloads::new();
        let id = d.start("https://example.com/big.zip", Some(1000), 1);
        d.advance(id, 400);
        d.advance(id, 100); // regression ignored
        assert_eq!(d.items()[0].received_bytes, 400);
        assert!(d.pause(id));
        // No validator: appending could splice versions.
        assert!(matches!(d.resume_plan(id), Some(ResumePlan::Fresh { .. })));
        // Weak ETag does not qualify for If-Range.
        assert!(d.note_response(id, None, Some("W/\"abc\""), None));
        assert!(matches!(d.resume_plan(id), Some(ResumePlan::Fresh { .. })));
        // Strong ETag: range resume from held offset.
        assert!(d.note_response(id, None, Some("\"abc\""), None));
        assert_eq!(
            d.resume_plan(id),
            Some(ResumePlan::Range {
                from: 400,
                if_range: "\"abc\"".into()
            })
        );
        let plan = d.retry(id).unwrap();
        assert!(matches!(plan, ResumePlan::Range { from: 400, .. }));
        assert_eq!(d.items()[0].state, DownloadState::Queued);
        assert_eq!(d.items()[0].received_bytes, 400);
        assert_eq!(d.items()[0].attempts, 2);
        // Exhaust attempts: no further retry.
        for _ in 0..MAX_DOWNLOAD_ATTEMPTS {
            d.fail(id, "boom");
            let _ = d.retry(id);
        }
        d.fail(id, "boom");
        assert!(d.retry(id).is_none());
        assert!(matches!(
            d.resume_plan(id),
            Some(ResumePlan::NotResumable { .. })
        ));
        // Fresh retry drops held bytes and validators.
        let mut d2 = Downloads::new();
        let id2 = d2.start("https://example.com/a.bin", Some(10), 1);
        d2.advance(id2, 5);
        d2.fail(id2, "net");
        assert!(matches!(d2.retry(id2), Some(ResumePlan::Fresh { .. })));
        assert_eq!(d2.items()[0].received_bytes, 0);
        assert!(d2.items()[0].error.is_none());
    }

    #[test]
    fn leap3_verification_gates_completion() {
        let mut d = Downloads::new();
        let id = d.start("https://example.com/f.bin", Some(5), 1);
        // Truncated body: verification fails, row Failed.
        assert!(d.verify_bytes(id, b"abc").is_err());
        assert_eq!(d.items()[0].state, DownloadState::Failed);
        // complete() no longer rewrites the total to hide it.
        let id2 = d.start("https://example.com/g.bin", Some(5), 2);
        assert!(!d.complete(id2, 3, "/tmp/g.bin"));
        assert_eq!(d.items()[0].state, DownloadState::Failed);
        assert_eq!(d.items()[0].total_bytes, Some(5));
        // Pinned digest: wrong bytes refused, right bytes pass
        // and the digest is recorded.
        let id3 = d.start("https://example.com/h.bin", Some(3), 3);
        let good = crate::downloads::sha256_hex(b"abc");
        assert!(!d.set_expected_sha256(id3, "not-hex"));
        assert!(d.set_expected_sha256(id3, &good.to_uppercase()));
        assert!(d.verify_bytes(id3, b"xyz").is_err());
        let id4 = d.start("https://example.com/h.bin", Some(3), 4);
        assert!(d.set_expected_sha256(id4, &good));
        let digest = d.verify_bytes(id4, b"abc").unwrap();
        assert_eq!(digest, good);
        assert!(d.complete_verified(id4, 3, "/tmp/h.bin", Some(&digest)));
        assert_eq!(d.items()[0].sha256.as_deref(), Some(good.as_str()));
        // Pinned but no digest at completion: refused.
        let id5 = d.start("https://example.com/i.bin", Some(3), 5);
        assert!(d.set_expected_sha256(id5, &good));
        assert!(!d.complete(id5, 3, "/tmp/i.bin"));
    }

    #[test]
    fn leap3_restore_sanitizes_resume_state() {
        let mut d = Downloads::new();
        d.restore(vec![Download {
            id: 9,
            filename: "x.zip".into(),
            source_url: "https://example.com/x.zip".into(),
            total_bytes: Some(100),
            received_bytes: 500,
            state: DownloadState::Complete,
            started: 1,
            error: None,
            saved_path: Some("/tmp/x.zip".into()),
            etag: Some("bad\u{202e}etag".into()),
            last_modified: None,
            attempts: 99,
            sha256: Some("zz".into()),
            expected_sha256: None,
        }]);
        let item = &d.items()[0];
        // Complete-but-size-disagreeing restores as Failed,
        // held bytes clamp, attempts clamp, bad digest drops.
        assert_eq!(item.state, DownloadState::Failed);
        assert_eq!(item.received_bytes, 100);
        assert_eq!(item.attempts, MAX_DOWNLOAD_ATTEMPTS);
        assert!(item.sha256.is_none());
        assert!(!item.etag.as_deref().unwrap_or("").contains('\u{202e}'));
    }
}

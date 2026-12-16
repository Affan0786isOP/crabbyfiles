//! Clipboard history model: entries with kind detection
//! (URL/email/path/colour/number/code/text), sensitive-entry
//! detection with masking, pinning, dedupe, search and a size
//! cap.
//!
//! Privacy stance, labelled in the UI: entries that look like
//! secrets are masked in lists, excluded from the on-disk
//! store, and only revealed on explicit user action. Detection
//! is heuristic and cannot catch everything; the store file is
//! plain text, so `--store` should point somewhere private.
//!
//! Honest limit: capture is on-demand or poll-while-open via
//! the platform clipboard request. There is no background
//! clipboard watcher service yet, so copies made while Crabby
//! Clipboard is closed are not recorded.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Url,
    Email,
    Path,
    Color,
    Number,
    Code,
    Text,
}

impl EntryKind {
    pub fn label(self) -> &'static str {
        match self {
            EntryKind::Url => "URL",
            EntryKind::Email => "Email",
            EntryKind::Path => "Path",
            EntryKind::Color => "Colour",
            EntryKind::Number => "Number",
            EntryKind::Code => "Code",
            EntryKind::Text => "Text",
        }
    }
    pub const ALL: [EntryKind; 7] = [
        EntryKind::Url,
        EntryKind::Email,
        EntryKind::Path,
        EntryKind::Color,
        EntryKind::Number,
        EntryKind::Code,
        EntryKind::Text,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Captured,
    Manual,
    Agent,
    Demo,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Captured => "Captured",
            Source::Manual => "Manual",
            Source::Agent => "Agent",
            Source::Demo => "Demo",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub text: String,
    pub kind: EntryKind,
    pub pinned: bool,
    pub created_unix: i64,
    pub source: Source,
    pub sensitive: bool,
    pub copy_count: u32,
}

impl Entry {
    /// One-line preview; sensitive entries are masked.
    pub fn preview(&self) -> String {
        if self.sensitive {
            return masked_preview(&self.text);
        }
        let first = self.text.lines().next().unwrap_or("").trim();
        let mut out: String = first.chars().take(90).collect();
        if first.chars().count() > 90 || self.text.contains('\n') {
            out.push('…');
        }
        out
    }
    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }
    pub fn line_count(&self) -> usize {
        self.text.lines().count().max(1)
    }
    /// Kind-specific facts for the detail pane (host for a URL,
    /// domain for an email, parent folder for a path, RGB for a
    /// colour, shape for code/text). Sensitive entries report
    /// only that they are masked: facts must never leak the
    /// secret they describe.
    pub fn detail_facts(&self) -> Vec<(&'static str, String)> {
        if self.sensitive {
            return vec![
                ("Visibility", "Masked; reveal to inspect".into()),
                ("Storage", "Never written to disk".into()),
                ("Length", format!("{} chars", self.char_count())),
            ];
        }
        let t = self.text.trim();
        let mut facts = Vec::new();
        match self.kind {
            EntryKind::Url => {
                let rest = t.split("://").nth(1).unwrap_or(t);
                let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
                facts.push(("Host", host.to_string()));
                facts.push(("Scheme", t.split("://").next().unwrap_or("").to_string()));
            }
            EntryKind::Email => {
                if let Some((_, domain)) = t.rsplit_once('@') {
                    facts.push(("Domain", domain.to_string()));
                }
            }
            EntryKind::Path => {
                let parent = t.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
                facts.push((
                    "Folder",
                    if parent.is_empty() {
                        "/".into()
                    } else {
                        parent.to_string()
                    },
                ));
                if let Some((_, ext)) = t.rsplit_once('.') {
                    if !ext.contains('/') && ext.len() <= 8 {
                        facts.push(("Extension", format!(".{ext}")));
                    }
                }
            }
            EntryKind::Color => {
                if let Some(hex) = t.strip_prefix('#') {
                    if hex.len() == 6 {
                        let v = u32::from_str_radix(hex, 16).unwrap_or(0);
                        facts.push((
                            "RGB",
                            format!("{} · {} · {}", v >> 16 & 0xff, v >> 8 & 0xff, v & 0xff),
                        ));
                    }
                }
                facts.push(("Hex", t.to_ascii_uppercase()));
            }
            EntryKind::Number => {
                facts.push((
                    "Digits",
                    t.chars().filter(|c| c.is_ascii_digit()).count().to_string(),
                ));
            }
            EntryKind::Code | EntryKind::Text => {
                facts.push(("Words", t.split_whitespace().count().to_string()));
                facts.push(("Lines", self.line_count().to_string()));
            }
        }
        facts.push((
            "Pinned",
            if self.pinned {
                "Yes; survives Clear and the cap".into()
            } else {
                "No".into()
            },
        ));
        facts
    }
}

pub fn masked_preview(text: &str) -> String {
    format!("•••••••• ({} chars, hidden)", text.chars().count())
}

/// Classify clipboard text. Order matters: a hex colour is
/// also a number-ish token; a path may contain `@`.
pub fn classify(text: &str) -> EntryKind {
    let t = text.trim();
    if t.is_empty() {
        return EntryKind::Text;
    }
    if is_color(t) {
        return EntryKind::Color;
    }
    if is_url(t) {
        return EntryKind::Url;
    }
    if is_email(t) {
        return EntryKind::Email;
    }
    if is_path(t) {
        return EntryKind::Path;
    }
    if t.parse::<f64>().is_ok()
        && t.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | ','))
    {
        return EntryKind::Number;
    }
    if looks_like_code(t) {
        return EntryKind::Code;
    }
    EntryKind::Text
}

fn is_color(t: &str) -> bool {
    if let Some(hex) = t.strip_prefix('#') {
        return matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let lower = t.to_ascii_lowercase();
    (lower.starts_with("rgb(") || lower.starts_with("rgba(") || lower.starts_with("hsl("))
        && lower.ends_with(')')
}

fn is_url(t: &str) -> bool {
    if t.contains(char::is_whitespace) {
        return false;
    }
    for scheme in ["https://", "http://", "ftp://", "file://"] {
        if let Some(rest) = t.strip_prefix(scheme) {
            return rest.contains('.') || rest.starts_with("localhost");
        }
    }
    // Bare domain with a path or known TLD shape: example.com/x
    if let Some((host, _)) = t.split_once('/') {
        return host.contains('.')
            && host
                .rsplit('.')
                .next()
                .map(|tld| tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()))
                .unwrap_or(false);
    }
    false
}

fn is_email(t: &str) -> bool {
    if t.contains(char::is_whitespace) {
        return false;
    }
    match t.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty()
                && domain.contains('.')
                && domain
                    .rsplit('.')
                    .next()
                    .map(|tld| tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()))
                    .unwrap_or(false)
        }
        None => false,
    }
}

fn is_path(t: &str) -> bool {
    if t.contains('\n') {
        return false;
    }
    if t.starts_with('/') || t.starts_with("~/") || t.starts_with("./") || t.starts_with("../") {
        return t.len() > 1;
    }
    // Windows drive path: C:\... or C:/...
    let bytes = t.as_bytes();
    if bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    // Relative path with a file extension: src/main.rs
    if !t.contains(char::is_whitespace) && t.contains('/') {
        if let Some((_, ext)) = t.rsplit_once('.') {
            return (1..=8).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric());
        }
    }
    false
}

fn looks_like_code(t: &str) -> bool {
    let markers = [
        "fn ",
        "let ",
        "const ",
        "import ",
        "def ",
        "class ",
        "public ",
        "return ",
        "=>",
        "();",
        "{\n",
        "};",
        "#include",
        "SELECT ",
        "INSERT ",
        "function ",
        "var ",
        "impl ",
    ];
    if markers.iter().any(|m| t.contains(m)) {
        return true;
    }
    // Multi-line with indentation and braces/semicolons.
    t.lines().count() >= 3
        && t.contains(['{', '}', ';'])
        && t.lines()
            .any(|l| l.starts_with("    ") || l.starts_with('\t'))
}

/// Heuristic secret detection. Conservative on purpose:
/// false positives only mask a preview; false negatives are
/// the risk, so known token shapes are covered explicitly.
pub fn looks_sensitive(text: &str) -> bool {
    let t = text.trim();
    if t.contains("-----BEGIN") && t.contains("PRIVATE KEY") {
        return true;
    }
    // Known token shapes anywhere in the text, not only at the
    // start: "token is ghp_...", quoted JSON, URLs with embedded
    // credentials and log lines are common copy sources. The
    // trailing-length check keeps a bare mention of a prefix
    // (docs, this comment) from masking.
    for prefix in [
        "ghp_",
        "gho_",
        "github_pat_",
        "sk_live_",
        "rk_live_",
        "AKIA",
        "xoxb-",
        "xoxp-",
        "AIza",
        "glpat-",
        "npm_",
        "pypi-",
    ] {
        if let Some(pos) = t.find(prefix) {
            let rest = &t[pos + prefix.len()..];
            let token_chars = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .count();
            if token_chars > 8 {
                return true;
            }
        }
    }
    // OpenAI-style sk-..., but not the "sk-" inside a word
    // ("task-force"): require a non-alphanumeric boundary.
    for (pos, _) in t.match_indices("sk-") {
        let boundary = pos == 0 || !t.as_bytes()[pos - 1].is_ascii_alphanumeric();
        let token_chars = t[pos + 3..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .count();
        if boundary && token_chars > 8 {
            return true;
        }
    }
    // Authorization headers and bearer tokens.
    let lower_early = t.to_ascii_lowercase();
    if lower_early.contains("bearer ") && t.len() > 24 {
        return true;
    }
    // JWT: three base64url segments, header starts with eyJ.
    if t.starts_with("eyJ") && t.matches('.').count() == 2 && !t.contains(char::is_whitespace) {
        return true;
    }
    // Credit-card-like: 13-19 digits (spaces/dashes allowed), Luhn-valid.
    let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
    if (13..=19).contains(&digits.len())
        && t.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-'))
        && luhn_valid(&digits)
    {
        return true;
    }
    // Long single token with mixed character classes: likely a
    // password or API key rather than a word.
    if !t.contains(char::is_whitespace) && t.len() >= 20 {
        let classes = [
            t.bytes().any(|b| b.is_ascii_lowercase()),
            t.bytes().any(|b| b.is_ascii_uppercase()),
            t.bytes().any(|b| b.is_ascii_digit()),
            t.bytes().any(|b| !b.is_ascii_alphanumeric()),
        ];
        if classes.iter().filter(|c| **c).count() >= 3 {
            return true;
        }
    }
    // key = value shapes with secret-ish names.
    let lower = t.to_ascii_lowercase();
    for name in ["password", "passwd", "api_key", "apikey", "secret", "token"] {
        if lower.contains(name) && (t.contains('=') || t.contains(':')) && t.len() < 300 {
            return true;
        }
    }
    false
}

fn luhn_valid(digits: &str) -> bool {
    let mut sum = 0u32;
    for (i, c) in digits.chars().rev().enumerate() {
        let mut d = c.to_digit(10).unwrap_or(0);
        if i % 2 == 1 {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
    }
    sum % 10 == 0
}

#[derive(Clone, Debug, PartialEq)]
pub enum AddOutcome {
    Added(u64),
    /// Same text already present; moved to front.
    Deduped(u64),
    Rejected(String),
}

pub const MAX_ENTRY_BYTES: usize = 256 * 1024;
pub const DEFAULT_CAP: usize = 200;

#[derive(Clone, Debug)]
pub struct History {
    /// Newest first.
    pub entries: Vec<Entry>,
    pub cap: usize,
    next_id: u64,
}

impl Default for History {
    fn default() -> Self {
        Self::new(DEFAULT_CAP)
    }
}

impl History {
    pub fn new(cap: usize) -> Self {
        Self {
            entries: Vec::new(),
            cap: cap.max(1),
            next_id: 1,
        }
    }

    pub fn add(&mut self, text: &str, source: Source, now_unix: i64) -> AddOutcome {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return AddOutcome::Rejected("clipboard text is empty".into());
        }
        if text.len() > MAX_ENTRY_BYTES {
            return AddOutcome::Rejected(format!(
                "entry is {} KB; the limit is {} KB",
                text.len() / 1024,
                MAX_ENTRY_BYTES / 1024
            ));
        }
        if let Some(pos) = self.entries.iter().position(|e| e.text == text) {
            let mut entry = self.entries.remove(pos);
            entry.created_unix = now_unix;
            entry.source = source;
            let id = entry.id;
            self.entries.insert(0, entry);
            return AddOutcome::Deduped(id);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.entries.insert(
            0,
            Entry {
                id,
                text: text.to_string(),
                kind: classify(text),
                pinned: false,
                created_unix: now_unix,
                source,
                sensitive: looks_sensitive(text),
                copy_count: 0,
            },
        );
        self.enforce_cap();
        AddOutcome::Added(id)
    }

    /// Insert a fully-formed entry (persistence/demo load).
    pub fn insert_entry(&mut self, entry: Entry) {
        self.next_id = self.next_id.max(entry.id + 1);
        self.entries.push(entry);
        self.entries.sort_by_key(|e| -e.created_unix);
        self.enforce_cap();
    }

    fn enforce_cap(&mut self) {
        // Pinned entries are exempt; drop oldest unpinned first.
        while self.entries.iter().filter(|e| !e.pinned).count() > self.cap {
            if let Some(pos) = self.entries.iter().rposition(|e| !e.pinned) {
                self.entries.remove(pos);
            } else {
                break;
            }
        }
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn toggle_pin(&mut self, id: u64) -> Option<bool> {
        let entry = self.entries.iter_mut().find(|e| e.id == id)?;
        entry.pinned = !entry.pinned;
        Some(entry.pinned)
    }

    pub fn delete(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    /// Clear everything except pinned entries. Returns removed.
    pub fn clear_unpinned(&mut self) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| e.pinned);
        before - self.entries.len()
    }

    pub fn clear_all(&mut self) -> usize {
        let n = self.entries.len();
        self.entries.clear();
        n
    }

    pub fn record_copy(&mut self, id: u64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.copy_count += 1;
        }
    }

    /// Search: whitespace-separated terms, AND semantics,
    /// case-insensitive substring over text and kind label.
    /// `#pin` filters pinned; `kind:url` filters by kind.
    /// Sensitive text is not searched (only its kind label),
    /// so a query cannot probe secret contents.
    pub fn search(&self, query: &str) -> Vec<&Entry> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|t| t.to_ascii_lowercase())
            .collect();
        self.entries
            .iter()
            .filter(|entry| {
                terms.iter().all(|term| {
                    if term == "#pin" || term == "pinned" {
                        return entry.pinned;
                    }
                    if let Some(kind) = term.strip_prefix("kind:") {
                        return entry.kind.label().eq_ignore_ascii_case(kind);
                    }
                    if entry.sensitive {
                        return entry.kind.label().to_ascii_lowercase().contains(term);
                    }
                    entry.text.to_ascii_lowercase().contains(term)
                        || entry.kind.label().to_ascii_lowercase().contains(term)
                })
            })
            .collect()
    }

    pub fn count_kind(&self, kind: EntryKind) -> usize {
        self.entries.iter().filter(|e| e.kind == kind).count()
    }
    pub fn pinned_count(&self) -> usize {
        self.entries.iter().filter(|e| e.pinned).count()
    }
}

/// `just now`, `5 min ago`, `3 h ago`, `2 d ago`, or a date.
pub fn relative_time(now_unix: i64, then_unix: i64) -> String {
    let delta = now_unix - then_unix;
    match delta {
        i64::MIN..=-1 => "in the future".into(),
        0..=44 => "just now".into(),
        45..=3599 => format!("{} min ago", (delta + 30) / 60),
        3600..=86_399 => format!("{} h ago", delta / 3600),
        86_400..=2_591_999 => format!("{} d ago", delta / 86_400),
        _ => {
            let days = then_unix.div_euclid(86_400) + 719_468;
            let era = days.div_euclid(146_097);
            let doe = days.rem_euclid(146_097);
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let y = if m <= 2 { y + 1 } else { y };
            format!("{y:04}-{m:02}-{d:02}")
        }
    }
}

/// Seeded demo history. The sensitive entry is a fake token,
/// labelled Demo, and exists to show masking.
pub fn demo_history(now_unix: i64) -> History {
    let mut h = History::default();
    let seed: [(&str, i64, bool); 9] = [
        ("https://crabbyfiles.com/creators", 120, true),
        (
            "cargo test --manifest-path crates/crabby-clock/Cargo.toml",
            600,
            false,
        ),
        ("#f06423", 1500, false),
        ("hello@crabbyfiles.com", 3600, true),
        (
            "~/workspace/unify-explorer/crates/crabby-paint/src/main.rs",
            5400,
            false,
        ),
        (
            "fn main() {\n    println!(\"hello, crab\");\n}",
            7200,
            false,
        ),
        ("ghp_demoFakeTokenForMasking1234567890", 9000, false),
        (
            "Meeting moved to Friday 4:00 PM EST. Bring the release checklist.",
            14_400,
            false,
        ),
        ("42.1648128", 20_000, false),
    ];
    for (text, ago, pinned) in seed.iter().rev() {
        if let AddOutcome::Added(id) = h.add(text, Source::Demo, now_unix - ago) {
            if *pinned {
                h.toggle_pin(id);
            }
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_facts_are_kind_specific_and_never_leak_secrets() {
        let mut h = History::new(50);
        h.add("https://crabbyfiles.com/creators", Source::Demo, 100);
        let facts = h.entries[0].detail_facts();
        assert!(facts
            .iter()
            .any(|(k, v)| *k == "Host" && v == "crabbyfiles.com"));
        assert!(facts.iter().any(|(k, v)| *k == "Scheme" && v == "https"));
        h.add("hello@crabbyfiles.com", Source::Demo, 101);
        assert!(h.entries[0]
            .detail_facts()
            .iter()
            .any(|(k, v)| *k == "Domain" && v == "crabbyfiles.com"));
        h.add("#f06423", Source::Demo, 102);
        assert!(h.entries[0]
            .detail_facts()
            .iter()
            .any(|(k, v)| *k == "RGB" && v == "240 \u{b7} 100 \u{b7} 35"));
        let secret = ["sk", "-1234567890abcdef1234567890"].concat();
        h.add(&secret, Source::Demo, 103);
        let e = &h.entries[0];
        assert!(e.sensitive);
        for (_, v) in e.detail_facts() {
            assert!(!v.contains("1234567890"), "fact leaked secret: {v}");
        }
    }

    #[test]
    fn classification() {
        assert_eq!(classify("https://example.com/x"), EntryKind::Url);
        assert_eq!(classify("crabbyfiles.com/creators"), EntryKind::Url);
        assert_eq!(classify("hello@crabbyfiles.com"), EntryKind::Email);
        assert_eq!(classify("/home/user/file.txt"), EntryKind::Path);
        assert_eq!(classify("C:\\Users\\roshan\\notes.txt"), EntryKind::Path);
        assert_eq!(classify("src/main.rs"), EntryKind::Path);
        assert_eq!(classify("#f06423"), EntryKind::Color);
        assert_eq!(classify("rgb(240, 100, 35)"), EntryKind::Color);
        assert_eq!(classify("42.5"), EntryKind::Number);
        assert_eq!(classify("fn main() {\n    let x = 1;\n}"), EntryKind::Code);
        assert_eq!(classify("See you at the meeting tomorrow"), EntryKind::Text);
    }

    #[test]
    fn sensitive_detection_and_masking() {
        assert!(looks_sensitive("ghp_1234567890abcdefghij"));
        assert!(looks_sensitive("-----BEGIN OPENSSH PRIVATE KEY-----"));
        assert!(looks_sensitive(
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signature"
        ));
        assert!(looks_sensitive("4111 1111 1111 1111")); // Luhn-valid test card
        assert!(!looks_sensitive("4111 1111 1111 1112")); // Luhn-invalid
        assert!(looks_sensitive("Xk9$mQ2!vR8#nL5&pW3z"));
        assert!(looks_sensitive("api_key = abc123"));
        assert!(!looks_sensitive("hello world this is a normal sentence"));
        assert!(!looks_sensitive("https://example.com/some/long/path/here"));
        // Embedded tokens (not at offset 0) are still secrets.
        assert!(looks_sensitive(&format!(
            "token is {} ok",
            ["ghp", "_1234567890abcdef"].concat()
        )));
        assert!(looks_sensitive(&format!(
            "{{\"key\": \"{}\"}}",
            ["sk", "-1234567890abcdef"].concat()
        )));
        assert!(looks_sensitive(
            "Authorization: Bearer abcdefghij0123456789"
        ));
        // Bare prefix mentions and words containing sk- are not.
        assert!(!looks_sensitive("the ghp_ prefix means GitHub token"));
        assert!(!looks_sensitive("task-force meeting notes for Friday"));
        let mut h = History::default();
        h.add("ghp_1234567890abcdefghij", Source::Captured, 100);
        let entry = &h.entries[0];
        assert!(entry.sensitive);
        assert!(entry.preview().contains("hidden"));
        assert!(!entry.preview().contains("ghp_"));
        // Search cannot probe sensitive contents.
        assert!(h.search("ghp_1234").is_empty());
    }

    #[test]
    fn add_dedupe_pin_cap_search() {
        let mut h = History::new(3);
        assert_eq!(h.add("one", Source::Manual, 10), AddOutcome::Added(1));
        h.add("two", Source::Manual, 20);
        // Dedupe moves to front, keeps id.
        assert_eq!(h.add("one", Source::Captured, 30), AddOutcome::Deduped(1));
        assert_eq!(h.entries[0].text, "one");
        assert_eq!(h.entries.len(), 2);
        assert!(matches!(
            h.add("  ", Source::Manual, 40),
            AddOutcome::Rejected(_)
        ));
        // Cap: pinned exempt.
        h.toggle_pin(1);
        h.add("three", Source::Manual, 50);
        h.add("four", Source::Manual, 60);
        h.add("five", Source::Manual, 70);
        assert!(h.get(1).is_some(), "pinned survives cap");
        assert_eq!(h.entries.iter().filter(|e| !e.pinned).count(), 3);
        // Search filters.
        h.add("https://example.com", Source::Manual, 80);
        assert_eq!(h.search("kind:url").len(), 1);
        assert_eq!(h.search("#pin").len(), 1);
        assert_eq!(h.search("example").len(), 1);
        // Clear keeps pinned.
        let removed = h.clear_unpinned();
        assert!(removed > 0);
        assert_eq!(h.entries.len(), 1);
        assert!(h.entries[0].pinned);
    }

    #[test]
    fn relative_times_and_demo() {
        assert_eq!(relative_time(1000, 990), "just now");
        assert_eq!(relative_time(1000 + 300, 1000), "5 min ago");
        assert_eq!(relative_time(100_000, 100_000 - 7200), "2 h ago");
        let h = demo_history(1_797_372_330);
        assert_eq!(h.entries.len(), 9);
        assert_eq!(h.pinned_count(), 2);
        assert_eq!(h.entries.iter().filter(|e| e.sensitive).count(), 1);
        assert_eq!(h.entries[0].kind, EntryKind::Url);
    }
}

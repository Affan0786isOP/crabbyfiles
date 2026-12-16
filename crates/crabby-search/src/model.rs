//! Unified search model: one item type across apps, files,
//! settings, actions, calculator and clipboard; a provider
//! trait; fuzzy ranking with frecency (frequency + recency);
//! and a small persistent history. UI-free and dependency-free
//! so the GUI and the agent API share exactly one ranking.

use std::collections::HashMap;

// ---------- categories ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    App,
    File,
    Setting,
    Action,
    Calculator,
    Clipboard,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::App,
        Category::File,
        Category::Setting,
        Category::Action,
        Category::Calculator,
        Category::Clipboard,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Category::App => "Apps",
            Category::File => "Files",
            Category::Setting => "Settings",
            Category::Action => "Actions",
            Category::Calculator => "Calculator",
            Category::Clipboard => "Clipboard",
        }
    }
    pub fn singular(self) -> &'static str {
        match self {
            Category::App => "App",
            Category::File => "File",
            Category::Setting => "Setting",
            Category::Action => "Action",
            Category::Calculator => "Calculator",
            Category::Clipboard => "Clipboard",
        }
    }
    /// Query prefix that scopes search to this category.
    pub fn prefix(self) -> &'static str {
        match self {
            Category::App => "app:",
            Category::File => "file:",
            Category::Setting => "set:",
            Category::Action => "act:",
            Category::Calculator => "=",
            Category::Clipboard => "clip:",
        }
    }
    /// Ranking prior so a strong match in the category people
    /// usually mean beats a slightly stronger literal match
    /// elsewhere (e.g. query "terminal" prefers the Terminal
    /// app over a file named "terminal-notes.txt", whose
    /// title prefix would otherwise win).
    fn weight(self) -> i32 {
        match self {
            Category::Calculator => 300,
            Category::App => 260,
            Category::Action => 210,
            Category::Setting => 160,
            Category::File => 60,
            Category::Clipboard => 20,
        }
    }
}

// ---------- honest provider status ----------

/// How real a provider's data is. Shown in the UI next to
/// every result and in the provider strip, so demo/stub data
/// is never mistaken for live OS data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceStatus {
    /// Real data read from this machine at startup.
    Live,
    /// Seeded fixture data (demo mode / tests).
    Demo,
    /// Built-in catalog; the underlying OS/shell hookup does
    /// not exist yet, so executing explains instead of acting.
    Catalog,
    /// Provider exists but is not wired to its data source.
    NotWired,
}

impl SourceStatus {
    pub fn label(self) -> &'static str {
        match self {
            SourceStatus::Live => "Live",
            SourceStatus::Demo => "Demo data",
            SourceStatus::Catalog => "Catalog only",
            SourceStatus::NotWired => "Not wired yet",
        }
    }
    pub fn is_real(self) -> bool {
        matches!(self, SourceStatus::Live)
    }
}

// ---------- items & actions ----------

#[derive(Clone, Debug, PartialEq)]
pub enum ItemAction {
    /// Launch an app by catalog id (shell hookup pending).
    LaunchApp(String),
    /// Open a file/folder path (shell hookup pending).
    OpenPath(String),
    /// Open a settings page by id (shell hookup pending).
    OpenSetting(String),
    /// Run a named action; some are real inside the overlay
    /// (theme, clear recents), the rest explain themselves.
    RunAction(String),
    /// Copy text to the clipboard (real, via the platform).
    CopyText(String),
    /// Informational row; Enter only explains.
    Info,
}

impl ItemAction {
    pub fn verb(&self) -> &'static str {
        match self {
            ItemAction::LaunchApp(_) => "Launch",
            ItemAction::OpenPath(_) => "Open",
            ItemAction::OpenSetting(_) => "Open setting",
            ItemAction::RunAction(_) => "Run",
            ItemAction::CopyText(_) => "Copy",
            ItemAction::Info => "Details",
        }
    }
    /// Actions that destroy state need confirmation in the
    /// agent API and a confirm step in the GUI.
    pub fn is_destructive(&self) -> bool {
        matches!(self, ItemAction::RunAction(id)
            if matches!(id.as_str(), "empty-trash" | "clear-recents" | "restart" | "shut-down"))
    }
    /// Whether executing actually does the thing today, versus
    /// honestly reporting the missing shell/OS hookup.
    pub fn is_wired(&self) -> bool {
        match self {
            ItemAction::CopyText(_) => true,
            ItemAction::RunAction(id) => matches!(
                id.as_str(),
                "theme-light" | "theme-dark" | "theme-glass" | "clear-recents"
            ),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub heading: String,
    pub body: Vec<String>,
    pub meta: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchItem {
    /// Stable id, `provider:local-id`; history keys on this.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub category: Category,
    pub keywords: Vec<String>,
    pub provider: String,
    pub status: SourceStatus,
    pub action: ItemAction,
    pub preview: Preview,
    /// Clipboard items can be sensitive; agent reads mask them
    /// without the clipboard permission.
    pub sensitive: bool,
    /// Provider-computed relevance for queries the generic
    /// fuzzy scorer cannot judge (file operators like
    /// `ext:pdf modified:week`, `content:fox`). When set, the
    /// engine trusts it instead of requiring every query token
    /// to fuzzy-match the title/keywords/subtitle.
    pub rank_hint: Option<i32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScoredItem {
    pub item: SearchItem,
    pub score: i32,
    /// Char indices into `item.title` matched by the query,
    /// for highlight rendering.
    pub matched: Vec<usize>,
    pub uses: u32,
    pub last_used_unix: i64,
}

// ---------- provider trait ----------

pub trait Provider: Send {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn category(&self) -> Category;
    fn status(&self) -> SourceStatus;
    /// One-line honest description for the provider strip.
    fn note(&self) -> String;
    /// Candidate items for a query. Static providers ignore
    /// the query; the calculator answers only math queries.
    fn items(&self, query: &str) -> Vec<SearchItem>;
}

// ---------- fuzzy matching ----------

/// Score `query` against `text` (case-insensitive). `None` =
/// no match. Exact > prefix > word-prefix > substring >
/// subsequence; consecutive and word-boundary hits pay extra,
/// gaps and length cost a little. Returns score + matched
/// char indices into `text`.
pub fn fuzzy_score(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let q: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    let t: Vec<char> = text.chars().collect();
    let tl: Vec<char> = text.chars().flat_map(|c| c.to_lowercase()).collect();
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    if q.len() > tl.len() {
        return None;
    }
    // Exact / prefix / substring fast paths (contiguous).
    if let Some(start) = find_subslice(&tl, &q) {
        let matched: Vec<usize> = (start..start + q.len()).collect();
        let mut score = 600;
        if start == 0 {
            score += 400;
            if q.len() == tl.len() {
                score += 400;
            }
        } else if is_boundary(&t, start) {
            score += 200;
        }
        score -= (tl.len() - q.len()) as i32 * 2;
        return Some((score, matched));
    }
    // Subsequence with bonuses.
    let mut score = 0i32;
    let mut matched = Vec::with_capacity(q.len());
    let mut ti = 0usize;
    let mut prev_matched = false;
    for qc in &q {
        let mut found = None;
        while ti < tl.len() {
            if tl[ti] == *qc {
                found = Some(ti);
                ti += 1;
                break;
            }
            ti += 1;
        }
        let idx = found?;
        score += 40;
        if prev_matched && matched.last() == Some(&(idx - 1)) {
            score += 35; // consecutive run
        }
        if is_boundary(&t, idx) {
            score += 30;
        }
        if idx == 0 {
            score += 30;
        }
        matched.push(idx);
        prev_matched = true;
    }
    // Penalize spread: tight matches beat scattered ones.
    let span = matched.last().unwrap() - matched.first().unwrap() + 1;
    score -= (span - q.len()) as i32 * 6;
    score -= matched.first().copied().unwrap_or(0) as i32 * 4;
    Some((score, matched))
}

fn is_boundary(t: &[char], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = t[i - 1];
    if !prev.is_alphanumeric() {
        return true;
    }
    // camelCase boundary
    prev.is_lowercase() && t[i].is_uppercase()
}

fn find_subslice(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

/// Score one item against a multi-token query. Every token
/// must match title, a keyword, or subtitle (AND semantics);
/// title matches count most.
pub fn score_item(query: &str, item: &SearchItem) -> Option<(i32, Vec<usize>)> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    if tokens.is_empty() {
        return Some((0, Vec::new()));
    }
    let mut total = item.category.weight();
    let mut matched: Vec<usize> = Vec::new();
    for token in tokens {
        let title = fuzzy_score(token, &item.title);
        let keyword = item
            .keywords
            .iter()
            .filter_map(|k| fuzzy_score(token, k))
            .map(|(s, _)| s)
            .max();
        let subtitle = fuzzy_score(token, &item.subtitle).map(|(s, _)| s);
        let best = [
            title.as_ref().map(|(s, _)| *s),
            keyword.map(|s| s * 3 / 4),
            subtitle.map(|s| s / 2),
        ]
        .into_iter()
        .flatten()
        .max()?;
        total += best;
        if let Some((_, idx)) = title {
            for i in idx {
                if !matched.contains(&i) {
                    matched.push(i);
                }
            }
        }
    }
    matched.sort_unstable();
    Some((total, matched))
}

// ---------- history: recents + frequents ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HistoryEntry {
    pub uses: u32,
    pub last_used_unix: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub entries: HashMap<String, HistoryEntry>,
}

impl History {
    pub fn record(&mut self, id: &str, now: i64) {
        let e = self.entries.entry(id.to_string()).or_default();
        e.uses += 1;
        e.last_used_unix = now;
    }
    pub fn get(&self, id: &str) -> Option<&HistoryEntry> {
        self.entries.get(id)
    }
    /// Frecency boost: frequent + recent wins, decays over
    /// ~30 days, capped so it reorders near-ties rather than
    /// burying an exact title match.
    pub fn boost(&self, id: &str, now: i64) -> i32 {
        let Some(e) = self.entries.get(id) else {
            return 0;
        };
        let age_days = ((now - e.last_used_unix).max(0) as f64) / 86_400.0;
        let recency = (1.0 / (1.0 + age_days / 7.0)) * 120.0;
        let frequency = ((e.uses as f64).ln_1p() * 60.0).min(180.0);
        (recency + frequency) as i32
    }
    /// Ids ordered most-recent first.
    pub fn recents(&self) -> Vec<String> {
        let mut v: Vec<(&String, &HistoryEntry)> = self.entries.iter().collect();
        v.sort_by(|a, b| {
            b.1.last_used_unix
                .cmp(&a.1.last_used_unix)
                .then(b.1.uses.cmp(&a.1.uses))
                .then(a.0.cmp(b.0))
        });
        v.into_iter().map(|(id, _)| id.clone()).collect()
    }
    pub fn clear(&mut self) -> usize {
        let n = self.entries.len();
        self.entries.clear();
        n
    }
    /// Line format: `id<TAB>uses<TAB>last_used_unix`.
    pub fn serialize(&self) -> String {
        let mut ids: Vec<&String> = self.entries.keys().collect();
        ids.sort();
        let mut out = String::from("# crabby-search history v1\n");
        for id in ids {
            let e = &self.entries[id];
            out.push_str(&format!("{id}\t{}\t{}\n", e.uses, e.last_used_unix));
        }
        out
    }
    pub fn deserialize(text: &str) -> History {
        let mut h = History::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split('\t');
            if let (Some(id), Some(uses), Some(last)) = (parts.next(), parts.next(), parts.next()) {
                if let (Ok(uses), Ok(last)) = (uses.parse(), last.parse()) {
                    h.entries.insert(
                        id.to_string(),
                        HistoryEntry {
                            uses,
                            last_used_unix: last,
                        },
                    );
                }
            }
        }
        h
    }
}

// ---------- engine ----------

pub struct Engine {
    pub providers: Vec<Box<dyn Provider>>,
    pub history: History,
}

pub struct ParsedQuery {
    pub text: String,
    pub scope: Option<Category>,
}

pub fn parse_query(raw: &str) -> ParsedQuery {
    let q = raw.trim();
    if let Some(rest) = q.strip_prefix('>') {
        return ParsedQuery {
            text: rest.trim().to_string(),
            scope: Some(Category::Action),
        };
    }
    if q.starts_with('=') {
        return ParsedQuery {
            text: q.to_string(),
            scope: Some(Category::Calculator),
        };
    }
    for cat in Category::ALL {
        if let Some(rest) = q.to_ascii_lowercase().strip_prefix(cat.prefix()) {
            // `rest` indexes the lowercased copy; prefixes are
            // ASCII so the same byte offset works on `q`.
            let text = q[q.len() - rest.len()..].trim().to_string();
            return ParsedQuery {
                text,
                scope: Some(cat),
            };
        }
    }
    ParsedQuery {
        text: q.to_string(),
        scope: None,
    }
}

impl Engine {
    pub fn new(providers: Vec<Box<dyn Provider>>) -> Self {
        Self {
            providers,
            history: History::default(),
        }
    }

    pub fn provider_notes(&self) -> Vec<(String, SourceStatus, String)> {
        self.providers
            .iter()
            .map(|p| (p.label().to_string(), p.status(), p.note()))
            .collect()
    }

    fn candidates(&self, query: &str, scope: Option<Category>) -> Vec<SearchItem> {
        let mut out = Vec::new();
        for p in &self.providers {
            if scope.is_some_and(|s| s != p.category()) {
                continue;
            }
            out.extend(p.items(query));
        }
        out
    }

    /// Ranked search. Empty query = recents/frequents first,
    /// then suggested catalog items. `filter` is the UI chip
    /// selection and combines with any query prefix scope.
    pub fn search(
        &self,
        raw_query: &str,
        filter: Option<Category>,
        limit: usize,
        now: i64,
    ) -> Vec<ScoredItem> {
        let parsed = parse_query(raw_query);
        let scope = parsed.scope.or(filter);
        let items = self.candidates(&parsed.text, scope);
        let mut scored: Vec<ScoredItem> = Vec::new();
        if parsed.text.is_empty() {
            // Recents first (in recency order), then the rest
            // by frecency + category weight.
            let recent_rank: HashMap<String, usize> = self
                .history
                .recents()
                .into_iter()
                .enumerate()
                .map(|(i, id)| (id, i))
                .collect();
            for item in items {
                if item.category == Category::Calculator {
                    continue;
                }
                let (uses, last) = self
                    .history
                    .get(&item.id)
                    .map(|e| (e.uses, e.last_used_unix))
                    .unwrap_or((0, 0));
                let score = match recent_rank.get(&item.id) {
                    Some(rank) => 10_000 - *rank as i32 * 10,
                    None => item.category.weight() + self.history.boost(&item.id, now),
                };
                scored.push(ScoredItem {
                    item,
                    score,
                    matched: Vec::new(),
                    uses,
                    last_used_unix: last,
                });
            }
        } else {
            for item in items {
                let judged = match item.rank_hint {
                    Some(hint) => {
                        // Highlight plain title words when they
                        // happen to match; operator tokens won't.
                        let matched = parsed
                            .text
                            .split_whitespace()
                            .filter(|t| !t.contains(':'))
                            .filter_map(|t| fuzzy_score(t, &item.title))
                            .flat_map(|(_, idx)| idx)
                            .collect::<Vec<_>>();
                        Some((item.category.weight() + hint, matched))
                    }
                    None => score_item(&parsed.text, &item),
                };
                if let Some((mut score, matched)) = judged {
                    score += self.history.boost(&item.id, now);
                    let (uses, last) = self
                        .history
                        .get(&item.id)
                        .map(|e| (e.uses, e.last_used_unix))
                        .unwrap_or((0, 0));
                    scored.push(ScoredItem {
                        item,
                        score,
                        matched,
                        uses,
                        last_used_unix: last,
                    });
                }
            }
        }
        scored.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then(
                    a.item
                        .title
                        .to_lowercase()
                        .cmp(&b.item.title.to_lowercase()),
                )
                .then(a.item.id.cmp(&b.item.id))
        });
        scored.truncate(limit);
        scored
    }

    pub fn find(&self, id: &str) -> Option<SearchItem> {
        self.candidates("", None)
            .into_iter()
            .find(|i| i.id == id)
            // Calculator items are query-shaped; their id encodes
            // the expression so execute can rebuild them.
            .or_else(|| crate::providers::calculator_item_from_id(id))
    }
}

pub fn relative_time(now: i64, then: i64) -> String {
    let secs = (now - then).max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        86_400..=2_591_999 => format!("{} d ago", secs / 86_400),
        _ => format!("{} mo ago", secs / 2_592_000),
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_ordering() {
        let exact = fuzzy_score("terminal", "Terminal").unwrap().0;
        let prefix = fuzzy_score("term", "Terminal").unwrap().0;
        let substr = fuzzy_score("term", "Crabby Terminal").unwrap().0;
        let subseq = fuzzy_score("trmnl", "Terminal").unwrap().0;
        assert!(exact > prefix && prefix > substr && substr > subseq);
        assert!(fuzzy_score("xyz", "Terminal").is_none());
        assert!(fuzzy_score("terminalx", "Terminal").is_none());
        // Word-boundary subsequence beats scattered.
        let boundary = fuzzy_score("cf", "Crabby Files").unwrap().0;
        let scattered = fuzzy_score("cf", "Scruffy").unwrap().0;
        assert!(boundary > scattered);
        // Matched indices point at the query letters.
        let (_, idx) = fuzzy_score("cf", "Crabby Files").unwrap();
        assert_eq!(idx, vec![0, 7]);
    }

    #[test]
    fn query_prefixes() {
        assert_eq!(parse_query("app:term").scope, Some(Category::App));
        assert_eq!(parse_query("app:term").text, "term");
        assert_eq!(parse_query("> lock").scope, Some(Category::Action));
        assert_eq!(parse_query("=2+2").scope, Some(Category::Calculator));
        assert_eq!(parse_query("file:report").scope, Some(Category::File));
        assert_eq!(parse_query("clip:hello").scope, Some(Category::Clipboard));
        assert_eq!(parse_query("plain").scope, None);
    }

    #[test]
    fn history_frecency_and_roundtrip() {
        let mut h = History::default();
        let now = 1_797_372_330;
        h.record("apps:terminal", now - 3600);
        h.record("apps:terminal", now - 1800);
        h.record("apps:files", now - 40 * 86_400);
        assert!(h.boost("apps:terminal", now) > h.boost("apps:files", now));
        assert_eq!(h.recents()[0], "apps:terminal");
        let back = History::deserialize(&h.serialize());
        assert_eq!(back, h);
        assert_eq!(h.clear(), 2);
    }
}

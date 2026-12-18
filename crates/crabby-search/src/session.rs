//! Search session state machine shared by the overlay and the
//! shell search box: query generations with stale-result
//! rejection, a debounce planner, selection that survives
//! re-ranking by item id, full keyboard navigation, highlight
//! spans, word-wise query editing, and screen-reader
//! announcements.
//!
//! Why a generation counter: providers answer at different
//! speeds (catalog instantly, indexed files slower). Without
//! one, a slow answer to `ter` can land after the fast answer
//! to `terminal` and repaint stale results under the new
//! query. Every keystroke that changes the query bumps the
//! generation; a result batch is applied only if its
//! generation is still current. Pure Rust, zero dependencies,
//! no clock access (callers pass `now_ms`), so every rule is
//! unit-testable offline.

use crate::model::{Category, ScoredItem};

pub const MAX_SESSION_QUERY_CHARS: usize = 1_024;
pub const MAX_SESSION_RESULTS: usize = 500;
/// Default page size for PageUp/PageDown when the caller does
/// not know its viewport height yet.
pub const DEFAULT_PAGE_SIZE: usize = 10;
const MAX_ANNOUNCE_CHARS: usize = 240;

/// How long to wait before running a query, by shape. Instant
/// shapes (empty, scope prefix, calculator) never wait: the
/// answer is local and the user typed a complete intent.
/// Short prefixes wait longest because they match the most
/// and are most likely to be extended by the next keystroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Debounce {
    Immediate,
    AfterMs(u32),
}

pub fn debounce_for(query: &str) -> Debounce {
    let q = query.trim();
    if q.is_empty()
        || q.starts_with('=')
        || q.starts_with('>')
        || q.contains(':')
        || q.chars().count() >= 4
    {
        return Debounce::Immediate;
    }
    match q.chars().count() {
        1 => Debounce::AfterMs(120),
        2 => Debounce::AfterMs(80),
        _ => Debounce::AfterMs(40),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// One search session: current query, its generation, the
/// applied results, and the selection (tracked by item id so
/// re-ranking does not yank the highlight to a different row).
#[derive(Clone, Debug, Default)]
pub struct SearchSession {
    query: String,
    generation: u64,
    /// Generation of the results currently applied.
    applied_generation: u64,
    result_ids: Vec<String>,
    selected_id: Option<String>,
    selected_index: usize,
    /// True between a query change and its results landing.
    pending: bool,
    last_change_ms: i64,
}

impl SearchSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn result_count(&self) -> usize {
        self.result_ids.len()
    }

    pub fn selected_index(&self) -> Option<usize> {
        (!self.result_ids.is_empty()).then_some(self.selected_index)
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected_id.as_deref()
    }

    /// Record a query edit. Returns the generation the caller
    /// must tag its search with, and the debounce decision.
    /// An unchanged query is not a new generation (re-render
    /// must not invalidate in-flight results).
    pub fn set_query(&mut self, query: &str, now_ms: i64) -> (u64, Debounce) {
        let bounded: String = query.chars().take(MAX_SESSION_QUERY_CHARS).collect();
        if bounded == self.query && self.generation > 0 {
            return (self.generation, Debounce::Immediate);
        }
        self.query = bounded;
        self.generation = self.generation.wrapping_add(1).max(1);
        self.pending = true;
        self.last_change_ms = now_ms;
        (self.generation, debounce_for(&self.query))
    }

    /// Whether a debounced search for the current generation
    /// may run at `now_ms`. Immediate shapes always may.
    pub fn due(&self, now_ms: i64) -> bool {
        if !self.pending {
            return false;
        }
        match debounce_for(&self.query) {
            Debounce::Immediate => true,
            Debounce::AfterMs(ms) => now_ms.saturating_sub(self.last_change_ms) >= ms as i64,
        }
    }

    /// Apply a result batch. Returns false (and changes
    /// nothing) when the batch is stale: its generation is not
    /// the current query generation, or a newer batch was
    /// already applied. Selection is preserved by item id when
    /// the previously selected item is still present;
    /// otherwise it falls back to the clamped old index, and a
    /// fresh query with no prior selection selects the top.
    pub fn apply_results(&mut self, generation: u64, results: &[ScoredItem]) -> bool {
        if generation != self.generation || generation < self.applied_generation {
            return false;
        }
        self.applied_generation = generation;
        self.pending = false;
        let old_index = self.selected_index;
        let old_id = self.selected_id.clone();
        self.result_ids = results
            .iter()
            .take(MAX_SESSION_RESULTS)
            .map(|r| r.item.id.clone())
            .collect();
        if self.result_ids.is_empty() {
            self.selected_index = 0;
            self.selected_id = None;
            return true;
        }
        if let Some(pos) = old_id
            .as_ref()
            .and_then(|id| self.result_ids.iter().position(|r| r == id))
        {
            self.selected_index = pos;
        } else if old_id.is_some() {
            // Selected item vanished (deleted file, provider
            // dropped it): keep the visual row, not the top.
            self.selected_index = old_index.min(self.result_ids.len() - 1);
        } else {
            self.selected_index = 0;
        }
        self.selected_id = self.result_ids.get(self.selected_index).cloned();
        true
    }

    /// Move the selection. Up/Down wrap only when `wrap` is
    /// set (overlay default: clamp, so holding Down rests on
    /// the last row instead of cycling). Returns the new index.
    pub fn navigate(&mut self, key: NavKey, page_size: usize, wrap: bool) -> Option<usize> {
        let n = self.result_ids.len();
        if n == 0 {
            return None;
        }
        let page = page_size.clamp(1, MAX_SESSION_RESULTS);
        let cur = self.selected_index.min(n - 1);
        let next = match key {
            NavKey::Down if wrap => (cur + 1) % n,
            NavKey::Up if wrap => (cur + n - 1) % n,
            NavKey::Down => (cur + 1).min(n - 1),
            NavKey::Up => cur.saturating_sub(1),
            NavKey::PageDown => (cur + page).min(n - 1),
            NavKey::PageUp => cur.saturating_sub(page),
            NavKey::Home => 0,
            NavKey::End => n - 1,
        };
        self.selected_index = next;
        self.selected_id = self.result_ids.get(next).cloned();
        Some(next)
    }

    /// Select by index (mouse hover/click). Out of range is a
    /// no-op returning false, never a panic or a clamp that
    /// would activate a different row than the one clicked.
    pub fn select_index(&mut self, index: usize) -> bool {
        if index >= self.result_ids.len() {
            return false;
        }
        self.selected_index = index;
        self.selected_id = self.result_ids.get(index).cloned();
        true
    }

    /// Reset for the next open: query and results cleared, but
    /// the generation keeps increasing so a batch still in
    /// flight from the previous open can never apply.
    pub fn reset(&mut self) {
        self.query.clear();
        self.generation = self.generation.wrapping_add(1).max(1);
        self.applied_generation = self.generation;
        self.result_ids.clear();
        self.selected_id = None;
        self.selected_index = 0;
        self.pending = false;
    }
}

// ---------- highlight spans ----------

/// A run of title text, flagged when the query matched it.
/// Renderers draw matched runs emphasised; concatenating all
/// runs reproduces the title exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub text: String,
    pub matched: bool,
}

/// Merge matched char indices (as `ScoredItem::matched`
/// carries) into spans. Indices are char indices, may be
/// unsorted/duplicated/out of range; all are normalised.
pub fn highlight_spans(title: &str, matched: &[usize]) -> Vec<HighlightSpan> {
    let chars: Vec<char> = title.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let mut flags = vec![false; chars.len()];
    for &i in matched {
        if i < chars.len() {
            flags[i] = true;
        }
    }
    let mut spans: Vec<HighlightSpan> = Vec::new();
    for (c, &m) in chars.iter().zip(&flags) {
        match spans.last_mut() {
            Some(last) if last.matched == m => last.text.push(*c),
            _ => spans.push(HighlightSpan {
                text: c.to_string(),
                matched: m,
            }),
        }
    }
    spans
}

// ---------- query editing ----------

/// Delete the word before the caret (Ctrl+Backspace): trailing
/// spaces first, then the word. Caret is a char index.
/// Returns the new query and caret.
pub fn delete_word_before(query: &str, caret: usize) -> (String, usize) {
    let chars: Vec<char> = query.chars().collect();
    let caret = caret.min(chars.len());
    let mut start = caret;
    while start > 0 && chars[start - 1].is_whitespace() {
        start -= 1;
    }
    while start > 0 && !chars[start - 1].is_whitespace() {
        start -= 1;
    }
    let out: String = chars[..start].iter().chain(&chars[caret..]).collect();
    (out, start)
}

/// Delete the word after the caret (Ctrl+Delete).
pub fn delete_word_after(query: &str, caret: usize) -> (String, usize) {
    let chars: Vec<char> = query.chars().collect();
    let caret = caret.min(chars.len());
    let mut end = caret;
    while end < chars.len() && chars[end].is_whitespace() {
        end += 1;
    }
    while end < chars.len() && !chars[end].is_whitespace() {
        end += 1;
    }
    let out: String = chars[..caret].iter().chain(&chars[end..]).collect();
    (out, caret)
}

/// Caret position one word left/right (Ctrl+arrows), char index.
pub fn word_caret(query: &str, caret: usize, forward: bool) -> usize {
    let chars: Vec<char> = query.chars().collect();
    let mut i = caret.min(chars.len());
    if forward {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
    } else {
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !chars[i - 1].is_whitespace() {
            i -= 1;
        }
    }
    i
}

// ---------- announcements ----------

/// Screen-reader announcement for a result batch: count, top
/// result, and scope, bounded and control-char free. Empty
/// results announce the query so silence is never ambiguous
/// with a hang; pending state is announced separately by the
/// caller only if it outlasts the debounce (avoid chatter).
pub fn announce_results(query: &str, scope: Option<Category>, results: &[ScoredItem]) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_control())
            .take(MAX_ANNOUNCE_CHARS)
            .collect()
    };
    let scope_text = scope
        .map(|c| format!(" in {}", c.label()))
        .unwrap_or_default();
    if results.is_empty() {
        if query.trim().is_empty() {
            return "No recent items".into();
        }
        return clean(&format!("No results for {}{scope_text}", query.trim()));
    }
    let top = &results[0].item;
    let count = results.len();
    let noun = if count == 1 { "result" } else { "results" };
    clean(&format!(
        "{count} {noun}{scope_text}. Top result: {} ({})",
        top.title,
        top.category.singular()
    ))
}

/// Announcement for a selection move: position within the list
/// plus the row identity, the minimum a screen reader needs
/// to track arrow-key navigation.
pub fn announce_selection(results: &[ScoredItem], index: usize) -> Option<String> {
    let item = results.get(index)?;
    Some(
        format!(
            "{} of {}: {} ({})",
            index + 1,
            results.len(),
            item.item.title,
            item.item.category.singular()
        )
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_ANNOUNCE_CHARS)
        .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemAction, Preview, SearchItem, SourceStatus};

    fn scored(id: &str, title: &str) -> ScoredItem {
        ScoredItem {
            item: SearchItem {
                id: id.into(),
                title: title.into(),
                subtitle: String::new(),
                category: Category::App,
                keywords: Vec::new(),
                provider: "test".into(),
                status: SourceStatus::Live,
                action: ItemAction::LaunchApp(id.into()),
                preview: Preview {
                    heading: title.into(),
                    body: Vec::new(),
                    meta: Vec::new(),
                },
                sensitive: false,
                rank_hint: None,
            },
            score: 0,
            matched: Vec::new(),
            uses: 0,
            last_used_unix: 0,
        }
    }

    fn batch(ids: &[&str]) -> Vec<ScoredItem> {
        ids.iter().map(|id| scored(id, id)).collect()
    }

    #[test]
    fn debounce_by_query_shape() {
        assert_eq!(debounce_for(""), Debounce::Immediate);
        assert_eq!(debounce_for("=2+2"), Debounce::Immediate);
        assert_eq!(debounce_for("app:te"), Debounce::Immediate);
        assert_eq!(debounce_for("term"), Debounce::Immediate);
        assert_eq!(debounce_for("t"), Debounce::AfterMs(120));
        assert_eq!(debounce_for("te"), Debounce::AfterMs(80));
        assert_eq!(debounce_for("ter"), Debounce::AfterMs(40));
    }

    #[test]
    fn stale_batches_are_rejected() {
        let mut s = SearchSession::new();
        let (g1, _) = s.set_query("ter", 0);
        let (g2, _) = s.set_query("terminal", 10);
        assert!(g2 > g1);
        // Slow answer to the old query lands late: rejected.
        assert!(!s.apply_results(g1, &batch(&["a"])));
        assert_eq!(s.result_count(), 0);
        assert!(s.is_pending());
        assert!(s.apply_results(g2, &batch(&["b", "c"])));
        assert!(!s.is_pending());
        assert_eq!(s.selected_id(), Some("b"));
    }

    #[test]
    fn unchanged_query_keeps_generation() {
        let mut s = SearchSession::new();
        let (g1, _) = s.set_query("term", 0);
        let (g2, _) = s.set_query("term", 100);
        assert_eq!(g1, g2);
    }

    #[test]
    fn selection_survives_reranking_by_id() {
        let mut s = SearchSession::new();
        let (g, _) = s.set_query("term", 0);
        assert!(s.apply_results(g, &batch(&["a", "b", "c"])));
        assert!(s.select_index(2));
        let (g, _) = s.set_query("termi", 10);
        // Re-ranked: c moved to the top; highlight follows it.
        assert!(s.apply_results(g, &batch(&["c", "a"])));
        assert_eq!(s.selected_index(), Some(0));
        assert_eq!(s.selected_id(), Some("c"));
        // Selected item vanishes: keep the visual row clamped.
        let (g, _) = s.set_query("termin", 20);
        assert!(s.apply_results(g, &batch(&["a", "b", "d"])));
        assert_eq!(s.selected_index(), Some(0));
        assert!(s.select_index(2));
        let (g, _) = s.set_query("termina", 30);
        assert!(s.apply_results(g, &batch(&["a"])));
        assert_eq!(s.selected_index(), Some(0));
        assert_eq!(s.selected_id(), Some("a"));
    }

    #[test]
    fn navigation_clamp_wrap_page_home_end() {
        let mut s = SearchSession::new();
        let (g, _) = s.set_query("x", 0);
        let ids: Vec<String> = (0..25).map(|i| format!("id{i}")).collect();
        let results: Vec<ScoredItem> = ids.iter().map(|id| scored(id, id)).collect();
        assert!(s.apply_results(g, &results));
        assert_eq!(s.navigate(NavKey::Up, 10, false), Some(0));
        assert_eq!(s.navigate(NavKey::Up, 10, true), Some(24));
        assert_eq!(s.navigate(NavKey::Down, 10, true), Some(0));
        assert_eq!(s.navigate(NavKey::PageDown, 10, false), Some(10));
        assert_eq!(s.navigate(NavKey::PageDown, 10, false), Some(20));
        assert_eq!(s.navigate(NavKey::PageDown, 10, false), Some(24));
        assert_eq!(s.navigate(NavKey::Down, 10, false), Some(24));
        assert_eq!(s.navigate(NavKey::PageUp, 10, false), Some(14));
        assert_eq!(s.navigate(NavKey::Home, 10, false), Some(0));
        assert_eq!(s.navigate(NavKey::End, 10, false), Some(24));
        assert!(!s.select_index(25));
    }

    #[test]
    fn empty_results_and_reset_invalidate_in_flight() {
        let mut s = SearchSession::new();
        let (g, _) = s.set_query("zzz", 0);
        assert!(s.apply_results(g, &[]));
        assert_eq!(s.selected_index(), None);
        assert_eq!(s.navigate(NavKey::Down, 10, true), None);
        let (g, _) = s.set_query("term", 10);
        s.reset();
        assert!(!s.apply_results(g, &batch(&["a"])));
        assert_eq!(s.query(), "");
    }

    #[test]
    fn due_respects_debounce_and_clock_skew() {
        let mut s = SearchSession::new();
        s.set_query("t", 1_000);
        assert!(!s.due(1_050));
        assert!(s.due(1_120));
        assert!(!s.due(500)); // clock went backwards: not due
        let (g, _) = s.set_query("terminal", 2_000);
        assert!(s.due(2_000));
        assert!(s.apply_results(g, &batch(&["a"])));
        assert!(!s.due(9_999)); // nothing pending
    }

    #[test]
    fn highlight_spans_merge_and_reproduce_title() {
        let spans = highlight_spans("Terminal", &[3, 0, 1, 1, 99]);
        assert_eq!(
            spans,
            vec![
                HighlightSpan {
                    text: "Te".into(),
                    matched: true
                },
                HighlightSpan {
                    text: "r".into(),
                    matched: false
                },
                HighlightSpan {
                    text: "m".into(),
                    matched: true
                },
                HighlightSpan {
                    text: "inal".into(),
                    matched: false
                },
            ]
        );
        let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(joined, "Terminal");
        assert!(highlight_spans("", &[0]).is_empty());
        // Unicode char indices, not bytes.
        let spans = highlight_spans("café", &[3]);
        assert_eq!(spans[1].text, "é");
        assert!(spans[1].matched);
    }

    #[test]
    fn word_editing_and_caret() {
        assert_eq!(
            delete_word_before("app: terminal x", 15),
            ("app: x".into(), 5)
        );
        assert_eq!(delete_word_before("term", 4), ("".into(), 0));
        assert_eq!(delete_word_before("term  ", 6), ("".into(), 0));
        assert_eq!(delete_word_after("term inal", 4), ("term".into(), 4));
        assert_eq!(word_caret("one two three", 0, true), 3);
        assert_eq!(word_caret("one two three", 13, false), 8);
        assert_eq!(word_caret("café au lait", 12, false), 8);
    }

    #[test]
    fn announcements_are_bounded_and_informative() {
        let results = batch(&["a", "b"]);
        assert_eq!(
            announce_results("term", None, &results),
            "2 results. Top result: a (App)"
        );
        assert_eq!(
            announce_results("zzz", Some(Category::File), &[]),
            "No results for zzz in Files"
        );
        assert_eq!(announce_results("", None, &[]), "No recent items");
        assert_eq!(
            announce_selection(&results, 1).as_deref(),
            Some("2 of 2: b (App)")
        );
        assert_eq!(announce_selection(&results, 5), None);
        let hostile = vec![scored("x", &format!("a\u{7}{}", "b".repeat(500)))];
        assert!(announce_results("q", None, &hostile).chars().count() <= MAX_ANNOUNCE_CHARS);
    }
}

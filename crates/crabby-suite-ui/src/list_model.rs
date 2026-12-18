//! Shared list/tree selection and virtualisation model.
//!
//! Suite apps are full of lists (files, mail, notes, tracks,
//! settings rows) and each re-derived selection semantics:
//! does Shift+click extend from an anchor, does Ctrl+click
//! toggle, what happens to the selection when items are
//! filtered out or the list shrinks, which rows are visible
//! in a scrolled viewport. Inconsistent answers are exactly
//! the kind of thing that makes an OS feel wrong. This model
//! is the one implementation, pure data in/out:
//!
//! - [`Selection`]: single/multi selection over stable item
//!   ids (not indices, so sorting/filtering cannot silently
//!   re-point the selection at different items), with anchor
//!   range extension, toggle, select-all over the *visible*
//!   set, and repair when items disappear.
//! - [`ListNav`]: keyboard model (arrows, PageUp/Down,
//!   Home/End, type-ahead with timeout) over a visible id
//!   order, with wrap/clamp policy.
//! - [`visible_window`]: virtualisation math -- which rows to
//!   draw for a scroll offset, with overscan, clamped hostile
//!   inputs, and scroll-to-reveal computation.
//! - Stable sort/filter helpers that keep the original order
//!   for equal keys (deterministic, no hash iteration).
//!
//! Bounds: id sets are capped, type-ahead buffers are capped,
//! and no function allocates in proportion to an unclamped
//! caller value.

use std::collections::BTreeSet;

/// Maximum selectable items tracked at once.
pub const MAX_SELECTION: usize = 100_000;
/// Maximum type-ahead buffer, chars.
pub const MAX_TYPEAHEAD_CHARS: usize = 32;
/// Type-ahead resets after this idle gap, milliseconds
/// (caller-injected clock).
pub const TYPEAHEAD_TIMEOUT_MS: i64 = 800;

/// Selection over stable string ids. `BTreeSet` keeps
/// iteration deterministic (sorted), which status lines and
/// tests rely on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    selected: BTreeSet<String>,
    /// Range-extension anchor (the last plain-clicked id).
    anchor: Option<String>,
    /// Focused id (keyboard cursor), may differ from the
    /// selection during Ctrl+arrow movement.
    focus: Option<String>,
    multi: bool,
}

impl Selection {
    pub fn new(multi: bool) -> Self {
        Selection {
            multi,
            ..Selection::default()
        }
    }

    pub fn is_multi(&self) -> bool {
        self.multi
    }
    pub fn len(&self) -> usize {
        self.selected.len()
    }
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }
    pub fn contains(&self, id: &str) -> bool {
        self.selected.contains(id)
    }
    pub fn focus(&self) -> Option<&str> {
        self.focus.as_deref()
    }
    pub fn anchor(&self) -> Option<&str> {
        self.anchor.as_deref()
    }
    /// Selected ids in deterministic (sorted) order.
    pub fn ids(&self) -> Vec<&str> {
        self.selected.iter().map(String::as_str).collect()
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.focus = None;
    }

    /// Plain click / keyboard activation: select exactly this
    /// id, anchor and focus move to it.
    pub fn select_only(&mut self, id: &str) {
        self.selected.clear();
        self.selected.insert(id.to_string());
        self.anchor = Some(id.to_string());
        self.focus = Some(id.to_string());
    }

    /// Ctrl+click: toggle one id without disturbing the rest
    /// (single-select lists behave as select-only). Anchor
    /// moves to the toggled id either way.
    pub fn toggle(&mut self, id: &str) {
        if !self.multi {
            self.select_only(id);
            return;
        }
        if !self.selected.remove(id) && self.selected.len() < MAX_SELECTION {
            self.selected.insert(id.to_string());
        }
        self.anchor = Some(id.to_string());
        self.focus = Some(id.to_string());
    }

    /// Shift+click: select the contiguous range in `visible`
    /// order between the anchor and `id`, replacing the
    /// current selection. Without a usable anchor this is a
    /// plain select. In single-select lists, plain select.
    /// Returns the resulting selection size.
    pub fn extend_to(&mut self, visible: &[String], id: &str) -> usize {
        if !self.multi {
            self.select_only(id);
            return 1;
        }
        let target = visible.iter().position(|v| v == id);
        let anchor_pos = self
            .anchor
            .as_ref()
            .and_then(|a| visible.iter().position(|v| v == a));
        match (anchor_pos, target) {
            (Some(a), Some(t)) => {
                let (lo, hi) = (a.min(t), a.max(t));
                self.selected = visible[lo..=hi]
                    .iter()
                    .take(MAX_SELECTION)
                    .cloned()
                    .collect();
                self.focus = Some(id.to_string());
                // Anchor stays: repeated Shift+clicks re-extend
                // from the same origin.
            }
            _ => self.select_only(id),
        }
        self.selected.len()
    }

    /// Ctrl+Shift+click: add the anchor..id range to the
    /// existing selection instead of replacing it.
    pub fn add_range_to(&mut self, visible: &[String], id: &str) -> usize {
        if !self.multi {
            self.select_only(id);
            return 1;
        }
        let target = visible.iter().position(|v| v == id);
        let anchor_pos = self
            .anchor
            .as_ref()
            .and_then(|a| visible.iter().position(|v| v == a));
        match (anchor_pos, target) {
            (Some(a), Some(t)) => {
                let (lo, hi) = (a.min(t), a.max(t));
                for item in &visible[lo..=hi] {
                    if self.selected.len() >= MAX_SELECTION {
                        break;
                    }
                    self.selected.insert(item.clone());
                }
                self.focus = Some(id.to_string());
            }
            _ => self.toggle(id),
        }
        self.selected.len()
    }

    /// Select every visible id (Ctrl+A selects what the user
    /// sees under the current filter, not hidden items).
    pub fn select_all_visible(&mut self, visible: &[String]) {
        if !self.multi {
            if let Some(first) = visible.first() {
                self.select_only(first);
            }
            return;
        }
        self.selected = visible.iter().take(MAX_SELECTION).cloned().collect();
        if self.anchor.is_none() {
            self.anchor = visible.first().cloned();
        }
        if self.focus.is_none() {
            self.focus = visible.first().cloned();
        }
    }

    /// Invert the selection within the visible set.
    pub fn invert_visible(&mut self, visible: &[String]) {
        if !self.multi {
            return;
        }
        let mut next = BTreeSet::new();
        for id in visible.iter().take(MAX_SELECTION) {
            if !self.selected.contains(id) {
                next.insert(id.clone());
            }
        }
        self.selected = next;
    }

    /// Drop selected/anchor/focus ids that no longer exist
    /// (deleted, or filtered away when the surface treats
    /// filtering as removal). Returns how many selected ids
    /// were dropped, so the UI can say so honestly.
    pub fn retain_existing(&mut self, existing: &BTreeSet<String>) -> usize {
        let before = self.selected.len();
        self.selected.retain(|id| existing.contains(id));
        if let Some(anchor) = &self.anchor {
            if !existing.contains(anchor) {
                self.anchor = self.selected.iter().next().cloned();
            }
        }
        if let Some(focus) = &self.focus {
            if !existing.contains(focus) {
                self.focus = self.selected.iter().next().cloned();
            }
        }
        before - self.selected.len()
    }

    /// Move only the keyboard focus (Ctrl+arrows), leaving
    /// the selection untouched.
    pub fn set_focus(&mut self, id: Option<&str>) {
        self.focus = id.map(str::to_string);
    }

    /// Honest status fragment: "3 selected", "1 selected",
    /// or empty when nothing is selected.
    pub fn summary(&self) -> String {
        match self.selected.len() {
            0 => String::new(),
            1 => "1 selected".to_string(),
            n => format!("{n} selected"),
        }
    }
}

/// Keyboard navigation over a visible id order.
#[derive(Clone, Debug, Default)]
pub struct ListNav {
    /// Index into the visible order, if any.
    pub index: Option<usize>,
    typeahead: String,
    typeahead_at_ms: i64,
}

/// Navigation keys the model understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

impl ListNav {
    pub fn new() -> Self {
        ListNav::default()
    }

    /// Repair the index after the visible list changed size:
    /// clamp into range, `None` when empty.
    pub fn repair(&mut self, visible_len: usize) {
        self.index = match (self.index, visible_len) {
            (_, 0) => None,
            (None, _) => None,
            (Some(i), n) => Some(i.min(n - 1)),
        };
    }

    /// Apply a navigation key. Arrows clamp at the ends when
    /// `wrap` is false (file lists) and wrap when true
    /// (menus/palettes). Page keys jump by `page_size`
    /// (clamped to at least 1) without wrapping. Returns the
    /// new index.
    pub fn key(
        &mut self,
        key: NavKey,
        visible_len: usize,
        page_size: usize,
        wrap: bool,
    ) -> Option<usize> {
        if visible_len == 0 {
            self.index = None;
            return None;
        }
        let last = visible_len - 1;
        let page = page_size.max(1);
        let current = self.index.map(|i| i.min(last));
        self.index = Some(match (key, current) {
            (NavKey::Home, _) => 0,
            (NavKey::End, _) => last,
            (NavKey::Down, None) => 0,
            (NavKey::Up, None) => last,
            (NavKey::Down, Some(i)) => {
                if i >= last {
                    if wrap {
                        0
                    } else {
                        last
                    }
                } else {
                    i + 1
                }
            }
            (NavKey::Up, Some(i)) => {
                if i == 0 {
                    if wrap {
                        last
                    } else {
                        0
                    }
                } else {
                    i - 1
                }
            }
            (NavKey::PageDown, None) => page.min(last),
            (NavKey::PageDown, Some(i)) => (i + page).min(last),
            (NavKey::PageUp, None) => 0,
            (NavKey::PageUp, Some(i)) => i.saturating_sub(page),
        });
        self.index
    }

    /// Type-ahead: feed one typed character; searches labels
    /// (case-insensitive prefix) starting after the current
    /// index, wrapping once. Repeated same-char typing cycles
    /// through matches for that char (standard list
    /// behaviour). The buffer resets after
    /// [`TYPEAHEAD_TIMEOUT_MS`] idle. Returns the new index
    /// when a match was found.
    pub fn typeahead(&mut self, ch: char, labels: &[String], now_ms: i64) -> Option<usize> {
        if labels.is_empty() || ch.is_control() {
            return None;
        }
        if now_ms.saturating_sub(self.typeahead_at_ms) > TYPEAHEAD_TIMEOUT_MS {
            self.typeahead.clear();
        }
        self.typeahead_at_ms = now_ms;
        // Same char again with a one-char buffer: cycle.
        let cycling =
            self.typeahead.chars().count() == 1 && self.typeahead.chars().next() == Some(ch);
        if !cycling {
            if self.typeahead.chars().count() < MAX_TYPEAHEAD_CHARS {
                self.typeahead.push(ch);
            }
        }
        let needle = self.typeahead.to_lowercase();
        let start = self.index.map(|i| i + 1).unwrap_or(0);
        for offset in 0..labels.len() {
            let i = (start + offset) % labels.len();
            if labels[i].to_lowercase().starts_with(&needle) {
                self.index = Some(i);
                return Some(i);
            }
        }
        // No match for the extended buffer: if it is longer
        // than one char, retry with just this char (the user
        // started a new word without pausing).
        if needle.chars().count() > 1 {
            self.typeahead = ch.to_string();
            return self.typeahead_retry(labels);
        }
        None
    }

    fn typeahead_retry(&mut self, labels: &[String]) -> Option<usize> {
        let needle = self.typeahead.to_lowercase();
        let start = self.index.map(|i| i + 1).unwrap_or(0);
        for offset in 0..labels.len() {
            let i = (start + offset) % labels.len();
            if labels[i].to_lowercase().starts_with(&needle) {
                self.index = Some(i);
                return Some(i);
            }
        }
        None
    }

    pub fn typeahead_buffer(&self) -> &str {
        &self.typeahead
    }

    pub fn clear_typeahead(&mut self) {
        self.typeahead.clear();
    }
}

/// Which rows to draw for a virtualised list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibleWindow {
    /// First row index to draw (includes overscan).
    pub start: usize,
    /// One past the last row to draw.
    pub end: usize,
    /// Pixel offset of row `start` from the content top.
    pub offset_px: i64,
    /// Total content height, px.
    pub total_px: i64,
    /// Maximum legal scroll offset, px.
    pub max_scroll_px: i64,
}

fn sane_px_i64(v: i64) -> i64 {
    v.clamp(0, 1_000_000_000)
}

/// Compute the draw window for uniform row height. All
/// inputs are clamped: a hostile row count or scroll offset
/// cannot produce an absurd window or overflow.
pub fn visible_window(
    row_count: usize,
    row_h_px: i64,
    viewport_h_px: i64,
    scroll_px: i64,
    overscan_rows: usize,
) -> VisibleWindow {
    let rows = row_count.min(MAX_SELECTION);
    let row_h = sane_px_i64(row_h_px).max(1);
    let viewport = sane_px_i64(viewport_h_px);
    let total = rows as i64 * row_h;
    let max_scroll = (total - viewport).max(0);
    let scroll = sane_px_i64(scroll_px).min(max_scroll);
    if rows == 0 {
        return VisibleWindow {
            start: 0,
            end: 0,
            offset_px: 0,
            total_px: 0,
            max_scroll_px: 0,
        };
    }
    let first_visible = (scroll / row_h) as usize;
    let visible_rows = ((viewport + row_h - 1) / row_h) as usize + 1;
    let overscan = overscan_rows.min(64);
    let start = first_visible.saturating_sub(overscan).min(rows);
    let end = (first_visible + visible_rows + overscan).min(rows);
    VisibleWindow {
        start,
        end: end.max(start),
        offset_px: start as i64 * row_h,
        total_px: total,
        max_scroll_px: max_scroll,
    }
}

/// Scroll offset that reveals `index`: unchanged when the row
/// is already fully visible, otherwise the minimal scroll in
/// the needed direction. Clamped to the legal range.
pub fn scroll_to_reveal(
    index: usize,
    row_count: usize,
    row_h_px: i64,
    viewport_h_px: i64,
    scroll_px: i64,
) -> i64 {
    let rows = row_count.min(MAX_SELECTION);
    if rows == 0 {
        return 0;
    }
    let row_h = sane_px_i64(row_h_px).max(1);
    let viewport = sane_px_i64(viewport_h_px);
    let total = rows as i64 * row_h;
    let max_scroll = (total - viewport).max(0);
    let scroll = sane_px_i64(scroll_px).min(max_scroll);
    let index = index.min(rows - 1) as i64;
    let row_top = index * row_h;
    let row_bottom = row_top + row_h;
    let next = if row_top < scroll {
        row_top
    } else if row_bottom > scroll + viewport {
        row_bottom - viewport
    } else {
        scroll
    };
    next.clamp(0, max_scroll)
}

/// Stable sort by a string key: equal keys keep their
/// original relative order, and the comparison is
/// case-insensitive with a deterministic case-sensitive
/// tiebreak, so "Apple" / "apple" order never depends on
/// input shuffling.
pub fn stable_sort_by_label<T, F: Fn(&T) -> &str>(items: &mut [T], key: F, ascending: bool) {
    items.sort_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        let ord = ka
            .to_lowercase()
            .cmp(&kb.to_lowercase())
            .then_with(|| ka.cmp(kb));
        if ascending {
            ord
        } else {
            ord.reverse()
        }
    });
}

/// Filter ids whose label contains `query`
/// (case-insensitive substring). Empty query keeps
/// everything. Original order is preserved.
pub fn filter_ids<'a, F: Fn(&str) -> &'a str>(
    visible: &[String],
    label_of: F,
    query: &str,
) -> Vec<String> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return visible.to_vec();
    }
    visible
        .iter()
        .filter(|id| label_of(id).to_lowercase().contains(&query))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn plain_toggle_and_summary() {
        let mut s = Selection::new(true);
        s.select_only("b");
        assert_eq!(s.ids(), vec!["b"]);
        s.toggle("a");
        s.toggle("c");
        assert_eq!(s.ids(), vec!["a", "b", "c"]);
        assert_eq!(s.summary(), "3 selected");
        s.toggle("b");
        assert_eq!(s.ids(), vec!["a", "c"]);
        assert_eq!(s.focus(), Some("b"));
        s.clear();
        assert!(s.is_empty());
        assert_eq!(s.summary(), "");
    }

    #[test]
    fn single_select_never_holds_two() {
        let mut s = Selection::new(false);
        s.select_only("a");
        s.toggle("b");
        assert_eq!(s.ids(), vec!["b"]);
        let visible = ids(&["a", "b", "c"]);
        s.extend_to(&visible, "c");
        assert_eq!(s.ids(), vec!["c"]);
        s.select_all_visible(&visible);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn shift_extend_uses_anchor_and_replaces() {
        let visible = ids(&["a", "b", "c", "d", "e"]);
        let mut s = Selection::new(true);
        s.select_only("b");
        assert_eq!(s.extend_to(&visible, "d"), 3);
        assert_eq!(s.ids(), vec!["b", "c", "d"]);
        // Anchor unchanged: extending the other way re-ranges.
        s.extend_to(&visible, "a");
        assert_eq!(s.ids(), vec!["a", "b"]);
        // Ctrl+Shift adds instead of replacing.
        s.select_only("a");
        s.toggle("e");
        s.add_range_to(&visible, "c");
        assert_eq!(s.ids(), vec!["a", "c", "d", "e"]);
        // No anchor: falls back to plain select.
        let mut fresh = Selection::new(true);
        fresh.extend_to(&visible, "c");
        assert_eq!(fresh.ids(), vec!["c"]);
    }

    #[test]
    fn select_all_invert_and_retain() {
        let visible = ids(&["a", "b", "c"]);
        let mut s = Selection::new(true);
        s.select_only("a");
        s.invert_visible(&visible);
        assert_eq!(s.ids(), vec!["b", "c"]);
        s.select_all_visible(&visible);
        assert_eq!(s.len(), 3);
        let existing: BTreeSet<String> = ids(&["b"]).into_iter().collect();
        assert_eq!(s.retain_existing(&existing), 2);
        assert_eq!(s.ids(), vec!["b"]);
        assert_eq!(s.focus(), Some("b"));
    }

    #[test]
    fn nav_clamp_wrap_page_and_repair() {
        let mut nav = ListNav::new();
        assert_eq!(nav.key(NavKey::Down, 10, 5, false), Some(0));
        assert_eq!(nav.key(NavKey::PageDown, 10, 5, false), Some(5));
        assert_eq!(nav.key(NavKey::PageDown, 10, 5, false), Some(9));
        assert_eq!(nav.key(NavKey::Down, 10, 5, false), Some(9));
        assert_eq!(nav.key(NavKey::Down, 10, 5, true), Some(0));
        assert_eq!(nav.key(NavKey::Up, 10, 5, true), Some(9));
        assert_eq!(nav.key(NavKey::Home, 10, 5, false), Some(0));
        assert_eq!(nav.key(NavKey::End, 10, 5, false), Some(9));
        nav.repair(3);
        assert_eq!(nav.index, Some(2));
        nav.repair(0);
        assert_eq!(nav.index, None);
        assert_eq!(nav.key(NavKey::Down, 0, 5, true), None);
    }

    #[test]
    fn typeahead_cycles_and_times_out() {
        let labels = ids(&["Apple", "Apricot", "Banana", "Avocado"]);
        let mut nav = ListNav::new();
        assert_eq!(nav.typeahead('a', &labels, 0), Some(0));
        // Same char again: cycle to the next A.
        assert_eq!(nav.typeahead('a', &labels, 100), Some(1));
        assert_eq!(nav.typeahead('a', &labels, 200), Some(3));
        assert_eq!(nav.typeahead('a', &labels, 300), Some(0));
        // After a pause the buffer resets; "ba" finds Banana.
        assert_eq!(nav.typeahead('b', &labels, 5000), Some(2));
        nav.clear_typeahead();
        assert_eq!(nav.typeahead('a', &labels, 5100), Some(3));
        assert_eq!(nav.typeahead('p', &labels, 5200), Some(0));
        // Control chars and empty lists are inert.
        assert_eq!(nav.typeahead('\u{7}', &labels, 5300), None);
        assert_eq!(nav.typeahead('a', &[], 5400), None);
    }

    #[test]
    fn visible_window_math_and_clamps() {
        // 100 rows x 20px, 200px viewport, scrolled 400px.
        let w = visible_window(100, 20, 200, 400, 2);
        assert_eq!(w.total_px, 2000);
        assert_eq!(w.max_scroll_px, 1800);
        assert_eq!(w.start, 18);
        assert!(w.end > 30 && w.end <= 100);
        assert_eq!(w.offset_px, 360);
        // Scroll past the end clamps.
        let w = visible_window(100, 20, 200, 999_999, 0);
        assert_eq!(w.start, 90);
        assert_eq!(w.end, 100);
        // Empty and hostile inputs stay defined.
        let w = visible_window(0, 20, 200, 100, 2);
        assert_eq!((w.start, w.end, w.total_px), (0, 0, 0));
        let w = visible_window(usize::MAX, -5, -1, -50, usize::MAX);
        assert!(w.end <= MAX_SELECTION);
        assert!(w.max_scroll_px >= 0);
    }

    #[test]
    fn scroll_to_reveal_minimal_movement() {
        // Row 5 (100..120) already visible at scroll 0/200.
        assert_eq!(scroll_to_reveal(5, 100, 20, 200, 0), 0);
        // Row 50 below: scroll so its bottom meets viewport.
        assert_eq!(scroll_to_reveal(50, 100, 20, 200, 0), 820);
        // Row 2 above current scroll: scroll up to its top.
        assert_eq!(scroll_to_reveal(2, 100, 20, 200, 400), 40);
        // Last row clamps to max scroll.
        assert_eq!(scroll_to_reveal(99, 100, 20, 200, 0), 1800);
        assert_eq!(scroll_to_reveal(0, 0, 20, 200, 0), 0);
    }

    #[test]
    fn stable_sort_and_filter() {
        let mut items = ids(&["banana", "Apple", "apple", "Cherry"]);
        stable_sort_by_label(&mut items, |s| s.as_str(), true);
        assert_eq!(items, ids(&["Apple", "apple", "banana", "Cherry"]));
        stable_sort_by_label(&mut items, |s| s.as_str(), false);
        assert_eq!(items[0], "Cherry");

        let visible = ids(&["a", "b", "c"]);
        let label = |id: &str| match id {
            "a" => "Alpha",
            "b" => "beta",
            _ => "Alphabet",
        };
        assert_eq!(filter_ids(&visible, label, "alpha"), ids(&["a", "c"]));
        assert_eq!(filter_ids(&visible, label, "  "), visible);
        assert!(filter_ids(&visible, label, "zzz").is_empty());
    }
}

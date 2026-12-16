//! Multi-cursor editing model (VS Code-style).
//!
//! The primary selection stays in [`Document::cursor`] /
//! [`Document::anchor`] so every existing single-cursor path keeps
//! working; [`MultiCursor`] holds the full selection set (primary
//! included) and syncs the primary back into the document after
//! each operation. Invariants, re-established by `normalize` after
//! every mutation:
//! - selections are sorted by start offset, non-overlapping
//!   (overlapping or touching-empty selections merge),
//! - every offset sits on a char boundary inside the text,
//! - `primary` indexes a live selection.
//!
//! A multi-cursor edit is ONE undo step: the document snapshot is
//! taken once, before any of the per-cursor edits.

use crate::{Document, EditKind};

/// One cursor + its selection anchor (byte offsets, char boundaries).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Selection {
        Selection {
            anchor: at,
            head: at,
        }
    }
    pub fn range(&self) -> (usize, usize) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Debug)]
pub struct MultiCursor {
    sels: Vec<Selection>,
    primary: usize,
}

impl MultiCursor {
    pub fn single(anchor: usize, head: usize) -> MultiCursor {
        MultiCursor {
            sels: vec![Selection { anchor, head }],
            primary: 0,
        }
    }

    /// Seed from the document's current single selection.
    pub fn from_doc(doc: &Document) -> MultiCursor {
        MultiCursor {
            sels: vec![Selection {
                anchor: doc.anchor,
                head: doc.cursor,
            }],
            primary: 0,
        }
    }

    pub fn count(&self) -> usize {
        self.sels.len()
    }

    pub fn is_multi(&self) -> bool {
        self.sels.len() > 1
    }

    pub fn selections(&self) -> &[Selection] {
        &self.sels
    }

    pub fn primary(&self) -> Selection {
        self.sels[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    /// Drop every cursor except the primary (Esc).
    pub fn collapse(&mut self, doc: &mut Document) {
        let p = self.primary();
        self.sels = vec![p];
        self.primary = 0;
        self.sync(doc);
    }

    /// Re-seed from the document after an outside action (click,
    /// find jump, undo) moved the single cursor.
    pub fn reseed(&mut self, doc: &Document) {
        *self = MultiCursor::from_doc(doc);
    }

    fn sync(&self, doc: &mut Document) {
        let p = self.primary();
        doc.cursor = p.head.min(doc.text.len());
        doc.anchor = p.anchor.min(doc.text.len());
    }

    /// Sort, clamp to char boundaries, merge overlaps. Keeps the
    /// primary selection identifiable by its head offset.
    fn normalize(&mut self, doc: &Document) {
        let primary_head = self.primary().head;
        let mut sels: Vec<Selection> = self
            .sels
            .iter()
            .map(|s| Selection {
                anchor: clamp_boundary(&doc.text, s.anchor),
                head: clamp_boundary(&doc.text, s.head),
            })
            .collect();
        sels.sort_by_key(|s| (s.range().0, s.range().1));
        let mut merged: Vec<Selection> = Vec::with_capacity(sels.len());
        for sel in sels {
            match merged.last_mut() {
                Some(last) if sel.range().0 < last.range().1 => {
                    // Overlap: extend to cover both, head at the end.
                    let end = last.range().1.max(sel.range().1);
                    let start = last.range().0;
                    *last = Selection {
                        anchor: start,
                        head: end,
                    };
                }
                Some(last) if sel.is_empty() && last.is_empty() && sel.head == last.head => {
                    // Duplicate caret: drop.
                }
                _ => merged.push(sel),
            }
        }
        if merged.is_empty() {
            merged.push(Selection::caret(doc.cursor.min(doc.text.len())));
        }
        self.primary = merged
            .iter()
            .position(|s| s.range().0 <= primary_head && primary_head <= s.range().1)
            .unwrap_or(merged.len() - 1);
        self.sels = merged;
    }

    /// Add a caret at `offset` (Alt+click). Returns the new count.
    pub fn add_caret(&mut self, doc: &mut Document, offset: usize) -> usize {
        self.sels
            .push(Selection::caret(clamp_boundary(&doc.text, offset)));
        self.primary = self.sels.len() - 1;
        self.normalize(doc);
        self.sync(doc);
        self.count()
    }

    /// Add a cursor one line above (`delta = -1`) or below (`+1`)
    /// the extreme cursor in that direction, same column (clamped
    /// to the target line). This is Ctrl+Alt+Up/Down. Returns false
    /// at the first/last line.
    pub fn add_cursor_vertical(&mut self, doc: &mut Document, delta: isize) -> bool {
        let base = if delta < 0 {
            *self.sels.first().unwrap()
        } else {
            *self.sels.last().unwrap()
        };
        let (line, col) = doc.line_col(base.head);
        let target = line as isize + delta;
        if target < 0 || target as usize >= doc.line_count() {
            return false;
        }
        let offset = doc.offset_of(target as usize, col);
        // Preserve selection width when the base selection is
        // single-line (columnar-ish behaviour).
        let (s, e) = base.range();
        let (sl, _) = doc.line_col(s);
        let (el, _) = doc.line_col(e);
        let sel = if !base.is_empty() && sl == el {
            let width = e - s;
            let end = clamp_boundary(&doc.text, offset + width);
            // Do not spill past the target line end.
            let (_, line_end) = doc.line_range(target as usize);
            Selection {
                anchor: offset,
                head: end.min(line_end),
            }
        } else {
            Selection::caret(offset)
        };
        self.sels.push(sel);
        self.primary = self.sels.len() - 1;
        self.normalize(doc);
        self.sync(doc);
        true
    }

    /// Ctrl+D: select the word under the primary cursor if nothing
    /// is selected, else add the next occurrence of the selected
    /// text (wrapping) as a new selection. Returns false when every
    /// occurrence is already selected.
    pub fn add_next_occurrence(&mut self, doc: &mut Document) -> bool {
        let p = self.primary();
        if p.is_empty() {
            doc.select_word_at(p.head);
            if doc.has_selection() {
                self.sels[self.primary] = Selection {
                    anchor: doc.anchor,
                    head: doc.cursor,
                };
                self.normalize(doc);
                self.sync(doc);
                return true;
            }
            return false;
        }
        let (s, e) = p.range();
        let needle = doc.text[s..e].to_string();
        if needle.is_empty() || needle.contains('\n') {
            return false;
        }
        let taken: Vec<(usize, usize)> = self.sels.iter().map(|s| s.range()).collect();
        // Search after the last selection first, then wrap.
        let last_end = taken.iter().map(|&(_, e)| e).max().unwrap_or(e);
        for start in [last_end, 0] {
            let mut from = start;
            while let Some(rel) = doc.text[from..].find(&needle) {
                let a = from + rel;
                let b = a + needle.len();
                if !taken.contains(&(a, b)) {
                    self.sels.push(Selection { anchor: a, head: b });
                    self.primary = self.sels.len() - 1;
                    self.normalize(doc);
                    self.sync(doc);
                    return true;
                }
                from = a + 1;
                if start != 0 && from >= doc.text.len() {
                    break;
                }
                if start == 0 && a >= s {
                    break;
                }
            }
        }
        false
    }

    /// Ctrl+Shift+L: select every occurrence of the primary
    /// selection (or word under cursor). Returns the total count.
    pub fn select_all_occurrences(&mut self, doc: &mut Document) -> usize {
        let p = self.primary();
        if p.is_empty() {
            doc.select_word_at(p.head);
            if !doc.has_selection() {
                return self.count();
            }
            self.sels[self.primary] = Selection {
                anchor: doc.anchor,
                head: doc.cursor,
            };
        }
        let (s, e) = self.primary().range();
        let needle = doc.text[s..e].to_string();
        if needle.is_empty() || needle.contains('\n') {
            return self.count();
        }
        let mut sels = Vec::new();
        let mut from = 0;
        while let Some(rel) = doc.text[from..].find(&needle) {
            let a = from + rel;
            sels.push(Selection {
                anchor: a,
                head: a + needle.len(),
            });
            from = a + needle.len().max(1);
        }
        if !sels.is_empty() {
            self.primary = sels.iter().position(|x| x.range() == (s, e)).unwrap_or(0);
            self.sels = sels;
            self.normalize(doc);
            self.sync(doc);
        }
        self.count()
    }

    /// Insert `text` at every cursor, replacing selections. One
    /// undo step. Cursors land after the inserted text.
    pub fn insert(&mut self, doc: &mut Document, text: &str) {
        if text.is_empty() {
            return;
        }
        self.edit_all(doc, |_, _| text.to_string());
    }

    /// Backspace at every cursor: delete the selection, or the char
    /// before an empty caret. One undo step.
    pub fn backspace(&mut self, doc: &mut Document) {
        // Expand empty carets to cover the preceding char first so
        // the shared edit path (and its overlap merge) applies.
        for sel in &mut self.sels {
            if sel.is_empty() && sel.head > 0 {
                let prev = prev_boundary(&doc.text, sel.head);
                sel.anchor = prev;
            }
        }
        self.normalize(doc);
        self.edit_all(doc, |_, _| String::new());
    }

    /// Delete-forward at every cursor. One undo step.
    pub fn delete_forward(&mut self, doc: &mut Document) {
        for sel in &mut self.sels {
            if sel.is_empty() && sel.head < doc.text.len() {
                sel.head = next_boundary(&doc.text, sel.head);
            }
        }
        self.normalize(doc);
        self.edit_all(doc, |_, _| String::new());
    }

    /// Shared multi-edit: `replacement(index, selected_text)` per
    /// selection, applied in one rebuild so offsets never drift.
    fn edit_all<F: FnMut(usize, &str) -> String>(
        &mut self,
        doc: &mut Document,
        mut replacement: F,
    ) {
        self.normalize(doc);
        // Nothing to do if every selection is empty and the
        // replacement is empty (backspace at offset 0 everywhere).
        let any_range = self.sels.iter().any(|s| !s.is_empty());
        let mut out = String::with_capacity(doc.text.len());
        let mut new_sels = Vec::with_capacity(self.sels.len());
        let mut pos = 0usize;
        for (i, sel) in self.sels.iter().enumerate() {
            let (s, e) = sel.range();
            out.push_str(&doc.text[pos..s]);
            let rep = replacement(i, &doc.text[s..e]);
            let head = out.len() + rep.len();
            out.push_str(&rep);
            new_sels.push(Selection::caret(head));
            pos = e;
        }
        out.push_str(&doc.text[pos..]);
        if out == doc.text && !any_range {
            self.sync(doc);
            return;
        }
        doc.snapshot(EditKind::Other);
        doc.text = out;
        doc.dirty = true;
        doc.goal_col = None;
        self.sels = new_sels;
        self.normalize(doc);
        self.sync(doc);
    }

    /// Move every cursor left/right by one char, collapsing
    /// selections to their edge first (like single-cursor arrows).
    pub fn move_horizontal(&mut self, doc: &mut Document, delta: isize, extend: bool) {
        for sel in &mut self.sels {
            if extend {
                sel.head = step_boundary(&doc.text, sel.head, delta);
            } else if !sel.is_empty() {
                let (s, e) = sel.range();
                *sel = Selection::caret(if delta < 0 { s } else { e });
            } else {
                *sel = Selection::caret(step_boundary(&doc.text, sel.head, delta));
            }
        }
        self.normalize(doc);
        self.sync(doc);
    }
}

fn clamp_boundary(text: &str, offset: usize) -> usize {
    let mut o = offset.min(text.len());
    while o > 0 && !text.is_char_boundary(o) {
        o -= 1;
    }
    o
}

fn prev_boundary(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())]
        .char_indices()
        .next_back()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    let o = offset.min(text.len());
    text[o..]
        .chars()
        .next()
        .map(|c| o + c.len_utf8())
        .unwrap_or(o)
}

fn step_boundary(text: &str, offset: usize, delta: isize) -> usize {
    if delta < 0 {
        prev_boundary(text, offset)
    } else {
        next_boundary(text, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn doc(text: &str) -> Document {
        Document::from_path(PathBuf::from("t.rs"), text.to_string())
    }

    #[test]
    fn add_cursor_below_and_type_at_all() {
        let mut d = doc("alpha\nbeta\ngamma\n");
        d.move_to(0, false);
        let mut mc = MultiCursor::from_doc(&d);
        assert!(mc.add_cursor_vertical(&mut d, 1));
        assert!(mc.add_cursor_vertical(&mut d, 1));
        assert_eq!(mc.count(), 3);
        mc.insert(&mut d, "// ");
        assert_eq!(d.text, "// alpha\n// beta\n// gamma\n");
        assert_eq!(mc.count(), 3);
        // One undo restores everything.
        assert!(d.undo());
        assert_eq!(d.text, "alpha\nbeta\ngamma\n");
    }

    #[test]
    fn add_cursor_vertical_clamps_and_stops_at_edges() {
        let mut d = doc("long line here\nx\n");
        d.move_to(9, false); // col 9
        let mut mc = MultiCursor::from_doc(&d);
        assert!(mc.add_cursor_vertical(&mut d, 1));
        // Clamped to end of "x".
        assert_eq!(mc.primary().head, 16);
        // Trailing newline means a third (empty) line exists; adding
        // below again lands there, and only then stops.
        assert!(mc.add_cursor_vertical(&mut d, 1));
        assert!(!mc.add_cursor_vertical(&mut d, 1));
        let mut d2 = doc("only\n");
        let mut mc2 = MultiCursor::from_doc(&d2);
        assert!(!mc2.add_cursor_vertical(&mut d2, -1));
    }

    #[test]
    fn ctrl_d_selects_word_then_next_occurrences() {
        let mut d = doc("crab crab crab\n");
        d.move_to(1, false);
        let mut mc = MultiCursor::from_doc(&d);
        assert!(mc.add_next_occurrence(&mut d)); // selects first "crab"
        assert_eq!(mc.count(), 1);
        assert!(mc.add_next_occurrence(&mut d));
        assert!(mc.add_next_occurrence(&mut d));
        assert_eq!(mc.count(), 3);
        assert!(!mc.add_next_occurrence(&mut d)); // all taken
        mc.insert(&mut d, "🦀");
        assert_eq!(d.text, "🦀 🦀 🦀\n");
    }

    #[test]
    fn select_all_occurrences_and_backspace() {
        let mut d = doc("foo bar foo baz foo");
        d.move_to(0, false);
        let mut mc = MultiCursor::from_doc(&d);
        assert_eq!(mc.select_all_occurrences(&mut d), 3);
        mc.backspace(&mut d); // deletes the selections
        assert_eq!(d.text, " bar  baz ");
        assert_eq!(mc.count(), 3);
        mc.backspace(&mut d); // deletes char before each caret
        assert_eq!(d.text, " bar baz");
    }

    #[test]
    fn overlapping_selections_merge() {
        let mut d = doc("abcdefghij");
        d.move_to(2, false);
        d.move_to(6, true);
        let mut mc = MultiCursor::from_doc(&d);
        mc.sels.push(Selection { anchor: 4, head: 8 });
        mc.normalize(&d);
        assert_eq!(mc.count(), 1);
        assert_eq!(mc.primary().range(), (2, 8));
    }

    #[test]
    fn move_horizontal_collapses_and_extends() {
        let mut d = doc("abcd\nefgh\n");
        d.move_to(1, false);
        let mut mc = MultiCursor::from_doc(&d);
        mc.add_cursor_vertical(&mut d, 1);
        mc.move_horizontal(&mut d, 1, true);
        assert!(mc
            .selections()
            .iter()
            .all(|s| s.range().1 - s.range().0 == 1));
        mc.move_horizontal(&mut d, -1, false); // collapse to start
        assert!(mc.selections().iter().all(|s| s.is_empty()));
        mc.collapse(&mut d);
        assert_eq!(mc.count(), 1);
    }

    #[test]
    fn unicode_boundaries_respected() {
        let mut d = doc("é🦀x\né🦀x\n");
        d.move_to(0, false);
        let mut mc = MultiCursor::from_doc(&d);
        assert!(mc.add_cursor_vertical(&mut d, 1));
        assert_eq!(mc.count(), 2);
        mc.delete_forward(&mut d);
        assert_eq!(d.text, "🦀x\n🦀x\n");
        // Caret 1 is at offset 0 (no-op); caret 2 sits at a line
        // start, so backspace joins the lines — VS Code behaviour.
        mc.backspace(&mut d);
        assert_eq!(d.text, "🦀x🦀x\n");
    }
}

impl Document {
    /// Run `f` with the document's multi-cursor set taken out
    /// (borrow-safe) and put back afterwards. When the set is not
    /// multi it is first re-seeded from the single cursor, so
    /// stale state from earlier single-cursor edits never leaks in.
    fn with_multi<R>(&mut self, f: impl FnOnce(&mut MultiCursor, &mut Document) -> R) -> R {
        let mut mc = std::mem::replace(&mut self.multi, MultiCursor::single(0, 0));
        if !mc.is_multi() {
            mc.reseed(self);
        }
        let r = f(&mut mc, self);
        self.multi = mc;
        r
    }

    pub fn multi_insert(&mut self, text: &str) {
        if self.multi.is_multi() {
            self.with_multi(|mc, doc| mc.insert(doc, text));
        } else {
            self.insert(text);
        }
    }

    pub fn multi_backspace(&mut self) {
        if self.multi.is_multi() {
            self.with_multi(|mc, doc| mc.backspace(doc));
        } else {
            self.backspace();
        }
    }

    pub fn multi_delete_forward(&mut self) {
        if self.multi.is_multi() {
            self.with_multi(|mc, doc| mc.delete_forward(doc));
        } else {
            self.delete_forward();
        }
    }

    pub fn add_cursor_vertical(&mut self, delta: isize) -> bool {
        self.with_multi(|mc, doc| mc.add_cursor_vertical(doc, delta))
    }

    pub fn add_next_occurrence(&mut self) -> bool {
        self.with_multi(|mc, doc| mc.add_next_occurrence(doc))
    }

    pub fn select_all_occurrences(&mut self) -> usize {
        self.with_multi(|mc, doc| mc.select_all_occurrences(doc))
    }

    pub fn add_caret_at(&mut self, offset: usize) -> usize {
        self.with_multi(|mc, doc| mc.add_caret(doc, offset))
    }

    pub fn collapse_multi(&mut self) {
        if self.multi.is_multi() {
            self.with_multi(|mc, doc| mc.collapse(doc));
        }
    }

    /// Forget extra cursors after a click / jump / undo moved the
    /// primary selection outside the multi-cursor model.
    pub fn reseed_multi(&mut self) {
        self.multi = MultiCursor::from_doc(self);
    }
}

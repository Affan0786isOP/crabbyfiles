//! Shared text-field editing model for suite apps.
//!
//! Every suite app with a form field (configure dialogs,
//! rename boxes, search bars, settings) re-implemented
//! cursor movement, selection, word deletion and undo --
//! usually as append/backspace only, so Home, Ctrl+arrows,
//! selection replacement and undo behaved differently (or
//! not at all) per app. This is the one model:
//!
//! - [`TextEdit`]: bounded text with a char-index cursor and
//!   an optional selection anchor, insertion (with control /
//!   bidi sanitising), deletion by char and by word, cursor
//!   movement by char/word/line ends, select-all, and its own
//!   bounded undo/redo with typing coalescing.
//! - Validation helpers ([`validate`]) returning honest,
//!   user-readable problems instead of silently refusing
//!   input: required, length bounds, numeric range, and a
//!   conservative address shape check that never claims an
//!   address is deliverable.
//! - Bounded find/replace over the field text.
//!
//! All positions are char indices, never byte indices, so
//! multibyte text cannot be split mid-character. Text length,
//! undo depth and replace counts are capped; hostile paste
//! content is sanitised on the way in (newlines only when the
//! field allows them).

/// Maximum chars in one field.
pub const MAX_TEXT_CHARS: usize = 4096;
/// Maximum undo snapshots per field.
pub const MAX_UNDO_DEPTH: usize = 64;
/// Consecutive single-char insertions coalesce into one undo
/// step up to this many chars, so undo removes a word-ish
/// burst instead of one letter at a time.
pub const COALESCE_CHARS: usize = 24;

/// Characters that must never enter a field: C0/C1 controls
/// (except tab/newline where allowed), DEL, zero-width and
/// bidi controls.
fn is_forbidden(c: char, multiline: bool) -> bool {
    if multiline && (c == '\n' || c == '\t') {
        return false;
    }
    if c == '\t' {
        return false;
    }
    matches!(c,
        '\u{0000}'..='\u{001f}' | '\u{007f}'..='\u{009f}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}' | '\u{feff}')
}

/// Sanitise incoming text for a field: strip forbidden
/// characters, normalise CRLF/CR to LF in multiline fields
/// (to a space in single-line fields), cap by chars.
pub fn sanitise_input(raw: &str, multiline: bool, max_chars: usize) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if out.chars().count() >= max_chars.min(MAX_TEXT_CHARS) {
            break;
        }
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(if multiline { '\n' } else { ' ' });
            }
            '\n' if !multiline => out.push(' '),
            c if is_forbidden(c, multiline) => {}
            c => out.push(c),
        }
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
}

/// One editable text field.
#[derive(Clone, Debug)]
pub struct TextEdit {
    text: String,
    /// Cursor position, char index in `0..=len`.
    cursor: usize,
    /// Selection anchor, char index; selection is the range
    /// between anchor and cursor when they differ.
    anchor: Option<usize>,
    multiline: bool,
    max_chars: usize,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Chars inserted since the last undo snapshot, for
    /// typing coalescing. Reset by any non-insert operation.
    coalesced: usize,
}

impl Default for TextEdit {
    fn default() -> Self {
        TextEdit::new(false, MAX_TEXT_CHARS)
    }
}

impl TextEdit {
    pub fn new(multiline: bool, max_chars: usize) -> Self {
        TextEdit {
            text: String::new(),
            cursor: 0,
            anchor: None,
            multiline,
            max_chars: max_chars.clamp(1, MAX_TEXT_CHARS),
            undo: Vec::new(),
            redo: Vec::new(),
            coalesced: 0,
        }
    }

    /// Field pre-filled with `initial` (sanitised/capped),
    /// cursor at the end, no undo history: undoing into the
    /// pre-edit value is the dialog's Cancel, not Ctrl+Z.
    pub fn with_text(initial: &str, multiline: bool, max_chars: usize) -> Self {
        let mut edit = TextEdit::new(multiline, max_chars);
        edit.text = sanitise_input(initial, multiline, edit.max_chars);
        edit.cursor = edit.len_chars();
        edit
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn len_chars(&self) -> usize {
        self.text.chars().count()
    }
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn cursor(&self) -> usize {
        self.cursor
    }
    pub fn multiline(&self) -> bool {
        self.multiline
    }
    pub fn max_chars(&self) -> usize {
        self.max_chars
    }
    /// Chars of headroom before the cap.
    pub fn remaining(&self) -> usize {
        self.max_chars.saturating_sub(self.len_chars())
    }

    /// Selected range `(start, end)` char indices, if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            None
        } else {
            Some((anchor.min(self.cursor), anchor.max(self.cursor)))
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        Some(self.text.chars().skip(start).take(end - start).collect())
    }

    fn byte_index(&self, char_index: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_index)
            .map(|(b, _)| b)
            .unwrap_or(self.text.len())
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        }
    }

    fn push_undo(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > MAX_UNDO_DEPTH {
            let excess = self.undo.len() - MAX_UNDO_DEPTH;
            self.undo.drain(..excess);
        }
        self.redo.clear();
    }

    /// Replace the whole value programmatically (e.g. loading
    /// a different record into the same field). Clears
    /// selection and history: this is a new editing session.
    pub fn set_text(&mut self, value: &str) {
        self.text = sanitise_input(value, self.multiline, self.max_chars);
        self.cursor = self.len_chars();
        self.anchor = None;
        self.undo.clear();
        self.redo.clear();
        self.coalesced = 0;
    }

    /// Insert text at the cursor, replacing any selection.
    /// Returns chars actually inserted (0 when the field is
    /// full or the input sanitised to nothing). Single-char
    /// typing coalesces for undo; a paste is its own step.
    pub fn insert(&mut self, raw: &str) -> usize {
        let selected_len = self.selection().map(|(s, e)| e - s).unwrap_or(0);
        let room = self.max_chars - (self.len_chars() - selected_len);
        let clean = sanitise_input(raw, self.multiline, room);
        let inserted = clean.chars().count();
        if inserted == 0 && selected_len == 0 {
            return 0;
        }
        // Any new edit invalidates the redo future, coalesced
        // typing included.
        self.redo.clear();
        let coalesce = inserted == 1 && selected_len == 0 && self.coalesced < COALESCE_CHARS;
        if !coalesce {
            self.push_undo();
            self.coalesced = 0;
        } else if self.undo.is_empty() {
            self.push_undo();
        }
        if let Some((start, end)) = self.selection() {
            let (bs, be) = (self.byte_index(start), self.byte_index(end));
            self.text.replace_range(bs..be, "");
            self.cursor = start;
        }
        let at = self.byte_index(self.cursor);
        self.text.insert_str(at, &clean);
        self.cursor += inserted;
        self.anchor = None;
        if inserted == 1 && selected_len == 0 {
            self.coalesced += 1;
        }
        inserted
    }

    /// Delete the selection, if any. Returns whether it did.
    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            return false;
        };
        self.push_undo();
        self.coalesced = 0;
        let (bs, be) = (self.byte_index(start), self.byte_index(end));
        self.text.replace_range(bs..be, "");
        self.cursor = start;
        self.anchor = None;
        true
    }

    /// Backspace: selection first, else the char before the
    /// cursor. False at the start of the field.
    pub fn backspace(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        self.push_undo();
        self.coalesced = 0;
        let end = self.byte_index(self.cursor);
        self.cursor -= 1;
        let start = self.byte_index(self.cursor);
        self.text.replace_range(start..end, "");
        true
    }

    /// Forward delete: selection first, else the char after
    /// the cursor.
    pub fn delete(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.cursor >= self.len_chars() {
            return false;
        }
        self.push_undo();
        self.coalesced = 0;
        let start = self.byte_index(self.cursor);
        let end = self.byte_index(self.cursor + 1);
        self.text.replace_range(start..end, "");
        true
    }

    fn word_start_before(&self, from: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = from.min(chars.len());
        while i > 0 && !is_word_char(chars[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_word_char(chars[i - 1]) {
            i -= 1;
        }
        i
    }

    fn word_end_after(&self, from: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = from.min(chars.len());
        while i < chars.len() && !is_word_char(chars[i]) {
            i += 1;
        }
        while i < chars.len() && is_word_char(chars[i]) {
            i += 1;
        }
        i
    }

    /// Ctrl+Backspace: delete back to the previous word start
    /// (including intervening separators).
    pub fn delete_word_before(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let target = self.word_start_before(self.cursor);
        if target == self.cursor {
            return false;
        }
        self.push_undo();
        self.coalesced = 0;
        let (bs, be) = (self.byte_index(target), self.byte_index(self.cursor));
        self.text.replace_range(bs..be, "");
        self.cursor = target;
        true
    }

    /// Ctrl+Delete: delete to the next word end.
    pub fn delete_word_after(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let target = self.word_end_after(self.cursor);
        if target == self.cursor {
            return false;
        }
        self.push_undo();
        self.coalesced = 0;
        let (bs, be) = (self.byte_index(self.cursor), self.byte_index(target));
        self.text.replace_range(bs..be, "");
        true
    }

    /// Move the cursor to a char index (clamped). With
    /// `extend`, the selection anchor is kept (or set at the
    /// old cursor) so Shift+arrows grow a selection; without,
    /// any selection collapses.
    pub fn move_to(&mut self, index: usize, extend: bool) {
        let index = index.min(self.len_chars());
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = index;
        self.coalesced = 0;
    }

    pub fn move_left(&mut self, extend: bool) {
        // Plain Left with a selection collapses to its start
        // (standard behaviour), it does not also step.
        if !extend {
            if let Some((start, _)) = self.selection() {
                self.move_to(start, false);
                return;
            }
        }
        self.move_to(self.cursor.saturating_sub(1), extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend {
            if let Some((_, end)) = self.selection() {
                self.move_to(end, false);
                return;
            }
        }
        self.move_to(self.cursor + 1, extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let target = self.word_start_before(self.cursor);
        self.move_to(target, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let target = self.word_end_after(self.cursor);
        self.move_to(target, extend);
    }

    /// Home: start of the current line (multiline) or field.
    pub fn move_home(&mut self, extend: bool) {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor.min(chars.len());
        while i > 0 && chars[i - 1] != '\n' {
            i -= 1;
        }
        self.move_to(i, extend);
    }

    /// End: end of the current line (multiline) or field.
    pub fn move_end(&mut self, extend: bool) {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor.min(chars.len());
        while i < chars.len() && chars[i] != '\n' {
            i += 1;
        }
        self.move_to(i, extend);
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.len_chars();
        self.coalesced = 0;
    }

    /// Select the word at a char index (double-click). On a
    /// separator, selects the separator run. Returns whether
    /// a non-empty selection resulted.
    pub fn select_word_at(&mut self, index: usize) -> bool {
        let chars: Vec<char> = self.text.chars().collect();
        if chars.is_empty() {
            return false;
        }
        let i = index.min(chars.len() - 1);
        let word = is_word_char(chars[i]);
        let mut start = i;
        while start > 0 && is_word_char(chars[start - 1]) == word && chars[start - 1] != '\n' {
            start -= 1;
        }
        let mut end = i + 1;
        while end < chars.len() && is_word_char(chars[end]) == word && chars[end] != '\n' {
            end += 1;
        }
        self.anchor = Some(start);
        self.cursor = end;
        self.coalesced = 0;
        end > start
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.text = snap.text;
        self.cursor = snap.cursor.min(self.len_chars());
        self.anchor = snap.anchor.map(|a| a.min(self.len_chars()));
        self.coalesced = 0;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snap) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.text = snap.text;
        self.cursor = snap.cursor.min(self.len_chars());
        self.anchor = snap.anchor.map(|a| a.min(self.len_chars()));
        self.coalesced = 0;
        true
    }

    /// Count non-overlapping occurrences of `needle`
    /// (case-insensitive when asked). Empty needle: 0.
    pub fn find_count(&self, needle: &str, case_insensitive: bool) -> usize {
        let needle = sanitise_input(needle, self.multiline, MAX_TEXT_CHARS);
        if needle.is_empty() {
            return 0;
        }
        let hay = if case_insensitive {
            self.text.to_lowercase()
        } else {
            self.text.clone()
        };
        let needle = if case_insensitive {
            needle.to_lowercase()
        } else {
            needle
        };
        hay.matches(&needle).count()
    }

    /// Replace every occurrence, bounded by the field cap:
    /// if the result would overflow, nothing is changed and
    /// `None` is returned rather than silently truncating the
    /// user's text. Returns the replacement count.
    pub fn replace_all(&mut self, needle: &str, replacement: &str) -> Option<usize> {
        let needle = sanitise_input(needle, self.multiline, MAX_TEXT_CHARS);
        if needle.is_empty() {
            return Some(0);
        }
        let count = self.text.matches(&needle).count();
        if count == 0 {
            return Some(0);
        }
        let clean_replacement = sanitise_input(replacement, self.multiline, MAX_TEXT_CHARS);
        let new_text = self.text.replace(&needle, &clean_replacement);
        if new_text.chars().count() > self.max_chars {
            return None;
        }
        self.push_undo();
        self.coalesced = 0;
        self.text = new_text;
        self.cursor = self.cursor.min(self.len_chars());
        self.anchor = None;
        Some(count)
    }
}

/// One validation problem, phrased for display under a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldProblem {
    pub message: String,
}

/// Rules a field value must satisfy. All checks run and all
/// problems are reported (not just the first), so the user
/// fixes everything in one pass.
#[derive(Clone, Debug, Default)]
pub struct FieldRules {
    pub required: bool,
    pub min_chars: usize,
    pub max_chars: Option<usize>,
    /// Inclusive numeric range; value must parse as a number.
    pub numeric_range: Option<(f64, f64)>,
    /// Conservative `local@domain.tld` shape check. This
    /// never claims deliverability, only shape.
    pub email_shape: bool,
}

/// Validate a value against rules. Whitespace-only counts as
/// empty for `required`. Lengths count chars, not bytes.
pub fn validate(value: &str, rules: &FieldRules) -> Vec<FieldProblem> {
    let mut problems = Vec::new();
    let trimmed = value.trim();
    if rules.required && trimmed.is_empty() {
        problems.push(FieldProblem {
            message: "This field is required".to_string(),
        });
        return problems;
    }
    if trimmed.is_empty() {
        return problems;
    }
    let chars = value.chars().count();
    if chars < rules.min_chars {
        problems.push(FieldProblem {
            message: format!("Use at least {} characters", rules.min_chars),
        });
    }
    if let Some(max) = rules.max_chars {
        if chars > max {
            problems.push(FieldProblem {
                message: format!("Use at most {max} characters"),
            });
        }
    }
    if let Some((lo, hi)) = rules.numeric_range {
        match trimmed.parse::<f64>() {
            Ok(n) if n.is_finite() => {
                if n < lo || n > hi {
                    problems.push(FieldProblem {
                        message: format!("Enter a number from {lo} to {hi}"),
                    });
                }
            }
            _ => problems.push(FieldProblem {
                message: "Enter a number".to_string(),
            }),
        }
    }
    if rules.email_shape && !has_email_shape(trimmed) {
        problems.push(FieldProblem {
            message: "Enter an address like name@example.com".to_string(),
        });
    }
    problems
}

fn has_email_shape(s: &str) -> bool {
    let mut parts = s.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if local.is_empty()
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
        || local.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        && labels
            .last()
            .map(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_cursor_and_selection_replacement() {
        let mut e = TextEdit::with_text("hello world", false, 100);
        assert_eq!(e.cursor(), 11);
        e.move_to(5, false);
        e.insert(",");
        assert_eq!(e.text(), "hello, world");
        e.select_all();
        assert_eq!(e.selected_text().as_deref(), Some("hello, world"));
        e.insert("hi");
        assert_eq!(e.text(), "hi");
        assert_eq!(e.cursor(), 2);
        assert_eq!(e.selection(), None);
    }

    #[test]
    fn sanitising_strips_controls_and_bidi() {
        let mut e = TextEdit::new(false, 100);
        e.insert("a\u{202e}b\u{7}c\r\nd");
        assert_eq!(e.text(), "abc d");
        let mut m = TextEdit::new(true, 100);
        m.insert("a\r\nb\rc");
        assert_eq!(m.text(), "a\nb\nc");
        assert_eq!(sanitise_input("x".repeat(10).as_str(), false, 3), "xxx");
    }

    #[test]
    fn cap_is_respected_with_selection_room() {
        let mut e = TextEdit::with_text("abcde", false, 5);
        assert_eq!(e.remaining(), 0);
        assert_eq!(e.insert("x"), 0);
        assert_eq!(e.text(), "abcde");
        e.select_all();
        assert_eq!(e.insert("xyzwv"), 5);
        assert_eq!(e.text(), "xyzwv");
        // Oversized paste truncates to the cap, by chars.
        let mut e = TextEdit::new(false, 4);
        assert_eq!(e.insert("héllo"), 4);
        assert_eq!(e.text(), "héll");
    }

    #[test]
    fn backspace_delete_and_word_ops() {
        let mut e = TextEdit::with_text("foo bar baz", false, 100);
        e.backspace();
        assert_eq!(e.text(), "foo bar ba");
        e.delete_word_before();
        assert_eq!(e.text(), "foo bar ");
        e.delete_word_before();
        assert_eq!(e.text(), "foo ");
        e.move_home(false);
        assert!(!e.backspace());
        e.delete();
        assert_eq!(e.text(), "oo ");
        e.delete_word_after();
        assert_eq!(e.text(), " ");
        assert!(!TextEdit::new(false, 10).delete());
    }

    #[test]
    fn movement_words_home_end_and_collapse() {
        let mut e = TextEdit::with_text("foo bar\nbaz qux", true, 100);
        e.move_to(0, false);
        e.move_word_right(false);
        assert_eq!(e.cursor(), 3);
        e.move_word_right(false);
        assert_eq!(e.cursor(), 7);
        e.move_word_left(false);
        assert_eq!(e.cursor(), 4);
        e.move_end(false);
        assert_eq!(e.cursor(), 7);
        e.move_right(false);
        e.move_home(false);
        assert_eq!(e.cursor(), 8);
        // Shift+Right selects; plain Left collapses to start.
        e.move_right(true);
        e.move_right(true);
        assert_eq!(e.selection(), Some((8, 10)));
        e.move_left(false);
        assert_eq!(e.cursor(), 8);
        assert_eq!(e.selection(), None);
    }

    #[test]
    fn select_word_at_double_click() {
        let mut e = TextEdit::with_text("foo bar_baz qux", false, 100);
        assert!(e.select_word_at(5));
        assert_eq!(e.selected_text().as_deref(), Some("bar_baz"));
        assert!(e.select_word_at(3));
        assert_eq!(e.selected_text().as_deref(), Some(" "));
        assert!(!TextEdit::new(false, 10).select_word_at(0));
    }

    #[test]
    fn undo_coalesces_typing_but_not_pastes() {
        let mut e = TextEdit::new(false, 100);
        for c in "hello".chars() {
            e.insert(&c.to_string());
        }
        assert_eq!(e.text(), "hello");
        assert!(e.undo());
        assert_eq!(e.text(), "");
        assert!(e.redo());
        assert_eq!(e.text(), "hello");
        // Paste is its own step; new edit clears redo.
        e.insert(" world");
        assert_eq!(e.text(), "hello world");
        assert!(e.undo());
        assert_eq!(e.text(), "hello");
        e.insert("!");
        assert!(!e.can_redo());
        // Backspace steps are separate.
        e.backspace();
        assert_eq!(e.text(), "hello");
        assert!(e.undo());
        assert_eq!(e.text(), "hello!");
    }

    #[test]
    fn undo_depth_bounded_and_set_text_resets() {
        let mut e = TextEdit::new(false, MAX_TEXT_CHARS);
        for i in 0..(MAX_UNDO_DEPTH + 10) {
            e.insert(&format!(" paste{i}"));
        }
        let mut steps = 0;
        while e.undo() {
            steps += 1;
        }
        assert_eq!(steps, MAX_UNDO_DEPTH);
        e.set_text("fresh");
        assert!(!e.can_undo());
        assert_eq!(e.cursor(), 5);
    }

    #[test]
    fn find_and_replace_bounded() {
        let mut e = TextEdit::with_text("Cat cat CAT", false, 100);
        assert_eq!(e.find_count("cat", false), 1);
        assert_eq!(e.find_count("cat", true), 3);
        assert_eq!(e.find_count("", true), 0);
        assert_eq!(e.replace_all("cat", "dog"), Some(1));
        assert_eq!(e.text(), "Cat dog CAT");
        assert!(e.undo());
        assert_eq!(e.text(), "Cat cat CAT");
        // Overflow refuses instead of truncating.
        let mut small = TextEdit::with_text("aa", false, 3);
        assert_eq!(small.replace_all("a", "bbb"), None);
        assert_eq!(small.text(), "aa");
        assert_eq!(small.replace_all("", "x"), Some(0));
    }

    #[test]
    fn validation_reports_all_problems_honestly() {
        let rules = FieldRules {
            required: true,
            min_chars: 3,
            max_chars: Some(5),
            numeric_range: None,
            email_shape: false,
        };
        assert_eq!(validate("   ", &rules).len(), 1);
        assert_eq!(validate("ab", &rules).len(), 1);
        assert_eq!(validate("abcdef", &rules).len(), 1);
        assert!(validate("abcd", &rules).is_empty());
        // Optional empty field passes other rules.
        let optional = FieldRules {
            min_chars: 3,
            ..FieldRules::default()
        };
        assert!(validate("", &optional).is_empty());

        let numeric = FieldRules {
            numeric_range: Some((0.0, 100.0)),
            ..FieldRules::default()
        };
        assert!(validate("42.5", &numeric).is_empty());
        assert_eq!(validate("101", &numeric).len(), 1);
        assert_eq!(validate("abc", &numeric).len(), 1);
        assert_eq!(validate("NaN", &numeric).len(), 1);

        let email = FieldRules {
            email_shape: true,
            ..FieldRules::default()
        };
        assert!(validate("name@example.com", &email).is_empty());
        assert_eq!(validate("name@example", &email).len(), 1);
        assert_eq!(validate("a@b@c.com", &email).len(), 1);
        assert_eq!(validate(".name@example.com", &email).len(), 1);
        assert_eq!(validate("name@-example.com", &email).len(), 1);
    }

    #[test]
    fn multibyte_cursor_never_splits_characters() {
        let mut e = TextEdit::with_text("héllo", false, 100);
        e.move_to(2, false);
        e.backspace();
        assert_eq!(e.text(), "hllo");
        e.insert("é");
        assert_eq!(e.text(), "héllo");
        e.select_all();
        assert_eq!(e.selected_text().as_deref(), Some("héllo"));
    }
}

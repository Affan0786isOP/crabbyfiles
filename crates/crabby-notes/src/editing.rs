//! Cursor text editing for the Notes GUI: a small, dependency-free
//! buffer with char-boundary-safe cursor movement, line motions and
//! undo/redo. The GUI keeps one buffer per field (title, body) and
//! writes the result back into the [`crate::Store`] on every edit,
//! so the rendered markdown preview, search index and persistence
//! always see the same text the cursor is editing.
//!
//! Undo snapshots are whole-buffer (notes are small) and coalesce
//! consecutive single-character inserts/deletes into one step, so
//! Ctrl+Z undoes a typed word/run rather than one keystroke.

/// Maximum undo snapshots kept per buffer.
pub const MAX_UNDO: usize = 100;

/// Maximum total bytes of undo+redo snapshots per buffer.
/// Snapshots are whole-buffer, so the count cap alone lets a
/// near-cap (16 MiB) note body pin ~1.6 GiB across 100
/// snapshots; the byte budget drops the oldest steps first.
/// One snapshot is always kept, however large the buffer.
pub const MAX_UNDO_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorBuffer {
    text: String,
    /// Cursor as a byte index, always on a char boundary.
    cursor: usize,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// True while a run of single-char inserts (or deletes) is in
    /// progress and may share the previous undo snapshot.
    coalescing: bool,
}

impl EditorBuffer {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.len();
        Self {
            text,
            cursor,
            undo: Vec::new(),
            redo: Vec::new(),
            coalescing: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Replace the whole buffer (note switch / external change).
    /// Resets history; `cursor_at_end` picks the initial cursor.
    pub fn reset(&mut self, text: impl Into<String>, cursor_at_end: bool) {
        self.text = text.into();
        self.cursor = if cursor_at_end { self.text.len() } else { 0 };
        self.undo.clear();
        self.redo.clear();
        self.coalescing = false;
    }

    /// Move the cursor to a byte index, clamped to a char boundary.
    pub fn set_cursor(&mut self, byte: usize) {
        let mut at = byte.min(self.text.len());
        while at > 0 && !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.cursor = at;
        self.coalescing = false;
    }

    fn snapshot(&mut self, coalesce: bool) {
        if !(coalesce && self.coalescing) {
            self.undo.push((self.text.clone(), self.cursor));
            trim_history(&mut self.undo);
        }
        self.redo.clear();
        self.coalescing = coalesce;
    }

    /// Insert text at the cursor. Single characters (and newlines
    /// typed one at a time are *not* coalesced, so Ctrl+Z stops at
    /// line breaks) advance the cursor past the inserted text.
    pub fn insert(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let single = s.chars().count() == 1 && s != "\n";
        self.snapshot(single);
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    /// Delete the char before the cursor. Returns false at start.
    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let prev = prev_boundary(&self.text, self.cursor);
        // Do not coalesce across a newline deletion.
        let coalesce = &self.text[prev..self.cursor] != "\n";
        self.snapshot(coalesce);
        self.text.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        true
    }

    /// Delete the char after the cursor. Returns false at end.
    pub fn delete_forward(&mut self) -> bool {
        if self.cursor >= self.text.len() {
            return false;
        }
        let next = next_boundary(&self.text, self.cursor);
        self.snapshot(false);
        self.text.replace_range(self.cursor..next, "");
        true
    }

    /// Delete the word (and trailing spaces) before the cursor.
    pub fn delete_word_back(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let mut at = self.cursor;
        // Skip spaces/tabs, then the word itself; stop at newlines.
        while at > 0 {
            let prev = prev_boundary(&self.text, at);
            let ch = self.text[prev..at].chars().next().unwrap_or(' ');
            if ch == ' ' || ch == '\t' {
                at = prev;
            } else {
                break;
            }
        }
        while at > 0 {
            let prev = prev_boundary(&self.text, at);
            let ch = self.text[prev..at].chars().next().unwrap_or(' ');
            if ch.is_alphanumeric() || ch == '_' {
                at = prev;
            } else {
                break;
            }
        }
        if at == self.cursor {
            return self.backspace();
        }
        self.snapshot(false);
        self.text.replace_range(at..self.cursor, "");
        self.cursor = at;
        true
    }

    pub fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor = prev_boundary(&self.text, self.cursor);
        }
        self.coalescing = false;
    }

    pub fn move_right(&mut self) {
        if self.cursor < self.text.len() {
            self.cursor = next_boundary(&self.text, self.cursor);
        }
        self.coalescing = false;
    }

    /// Start of the cursor's line.
    pub fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0)
    }

    /// End of the cursor's line (index of its `\n`, or text end).
    pub fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map(|i| self.cursor + i)
            .unwrap_or(self.text.len())
    }

    pub fn move_home(&mut self) {
        self.cursor = self.line_start();
        self.coalescing = false;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.line_end();
        self.coalescing = false;
    }

    /// 0-based line index of the cursor.
    pub fn cursor_line(&self) -> usize {
        self.text[..self.cursor].matches('\n').count()
    }

    /// Char column of the cursor within its line.
    pub fn cursor_column(&self) -> usize {
        self.text[self.line_start()..self.cursor].chars().count()
    }

    /// Move up/down one line, keeping the char column where the
    /// target line is long enough.
    pub fn move_vertical(&mut self, delta: i32) {
        let col = self.cursor_column();
        let lines: Vec<&str> = self.text.split('\n').collect();
        let cur = self.cursor_line() as i32;
        let target = (cur + delta).clamp(0, lines.len() as i32 - 1) as usize;
        if target == cur as usize {
            return;
        }
        let mut byte = 0usize;
        for line in &lines[..target] {
            byte += line.len() + 1;
        }
        let take: usize = lines[target].chars().take(col).map(|c| c.len_utf8()).sum();
        self.cursor = byte + take;
        self.coalescing = false;
    }

    pub fn undo(&mut self) -> bool {
        let Some((text, cursor)) = self.undo.pop() else {
            return false;
        };
        self.redo
            .push((std::mem::replace(&mut self.text, text), self.cursor));
        trim_history(&mut self.redo);
        self.cursor = cursor.min(self.text.len());
        self.coalescing = false;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((text, cursor)) = self.redo.pop() else {
            return false;
        };
        self.undo
            .push((std::mem::replace(&mut self.text, text), self.cursor));
        trim_history(&mut self.undo);
        self.cursor = cursor.min(self.text.len());
        self.coalescing = false;
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// Drop oldest snapshots until the count and byte budgets
/// hold; always keep the newest snapshot.
fn trim_history(history: &mut Vec<(String, usize)>) {
    let mut bytes: usize = history.iter().map(|(t, _)| t.len()).sum();
    while history.len() > 1 && (history.len() > MAX_UNDO || bytes > MAX_UNDO_BYTES) {
        bytes -= history[0].0.len();
        history.remove(0);
    }
}

fn prev_boundary(text: &str, at: usize) -> usize {
    let mut i = at.saturating_sub(1);
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_boundary(text: &str, at: usize) -> usize {
    let mut i = (at + 1).min(text.len());
    while i < text.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_at_cursor_and_move() {
        let mut b = EditorBuffer::new("hello world");
        b.set_cursor(5);
        b.insert(",");
        assert_eq!(b.text(), "hello, world");
        assert_eq!(b.cursor(), 6);
        b.move_left();
        b.backspace();
        assert_eq!(b.text(), "hell, world");
        b.delete_forward();
        assert_eq!(b.text(), "hell world");
    }

    #[test]
    fn unicode_boundaries() {
        let mut b = EditorBuffer::new("aé🦀b");
        b.set_cursor(3); // inside the crab: clamps to its start
        assert_eq!(b.cursor(), 3.min(b.text().len()));
        assert!(b.text().is_char_boundary(b.cursor()));
        b.move_right();
        assert!(b.text().is_char_boundary(b.cursor()));
        b.backspace();
        assert_eq!(b.text(), "aéb");
    }

    #[test]
    fn undo_coalesces_typed_run_but_not_newlines() {
        let mut b = EditorBuffer::new("");
        for ch in "abc".chars() {
            b.insert(&ch.to_string());
        }
        assert!(b.undo());
        assert_eq!(b.text(), "");
        assert!(b.redo());
        assert_eq!(b.text(), "abc");
        b.insert("\n");
        b.insert("d");
        assert!(b.undo()); // undoes "d" only
        assert_eq!(b.text(), "abc\n");
        assert!(b.undo()); // undoes the newline
        assert_eq!(b.text(), "abc");
    }

    #[test]
    fn line_motions() {
        let mut b = EditorBuffer::new("one\nlonger line\nx");
        b.set_cursor(5); // line 2, column 1
        assert_eq!(b.cursor_line(), 1);
        assert_eq!(b.cursor_column(), 1);
        b.move_home();
        assert_eq!(b.cursor(), 4);
        b.move_end();
        assert_eq!(b.cursor(), 15);
        b.move_vertical(1); // column 11 clamps to "x" end
        assert_eq!(b.cursor(), b.text().len());
        b.move_vertical(-1);
        assert_eq!(b.cursor_line(), 1);
        b.move_vertical(-5); // clamps to first line
        assert_eq!(b.cursor_line(), 0);
    }

    #[test]
    fn delete_word_back() {
        let mut b = EditorBuffer::new("hello brave  ");
        assert!(b.delete_word_back());
        assert_eq!(b.text(), "hello ");
        assert!(b.delete_word_back());
        assert_eq!(b.text(), "");
        assert!(!b.delete_word_back());
    }

    #[test]
    fn reset_clears_history() {
        let mut b = EditorBuffer::new("old");
        b.insert("!");
        b.reset("new note", false);
        assert_eq!(b.cursor(), 0);
        assert!(!b.can_undo());
        assert!(!b.undo());
    }

    #[test]
    fn undo_history_is_byte_budgeted_for_large_buffers() {
        // 1 MiB buffer, many non-coalescing edits: retained
        // snapshots must stay within the byte budget instead
        // of 100 whole-buffer copies.
        let mut buf = EditorBuffer::new("x".repeat(1024 * 1024));
        for _ in 0..40 {
            buf.insert("\n");
        }
        let retained: usize = buf.undo.iter().map(|(t, _)| t.len()).sum();
        assert!(retained <= MAX_UNDO_BYTES, "retained {retained}");
        assert!(buf.can_undo());
        assert!(buf.undo());
        assert!(buf.redo());
        // A single snapshot larger than the budget is kept.
        let mut big = EditorBuffer::new("y".repeat(MAX_UNDO_BYTES + 1));
        big.insert("\n");
        assert!(big.can_undo());
        assert!(big.undo());
    }
}

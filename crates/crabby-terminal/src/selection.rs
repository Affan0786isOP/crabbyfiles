//! Mouse text selection over the terminal grid + scrollback.
//!
//! Pure model (no PTY, no window): a selection is an anchor and a
//! head in *absolute* line coordinates — the same indexing
//! `search::SearchMatch::line` and `TabSession::search_lines` use
//! (oldest scrollback line first, live screen last) — so a
//! selection stays put while the view scrolls. Columns are cell
//! columns. Extraction trims trailing blanks per line (terminals
//! pad rows with spaces; copying that padding is never wanted)
//! and joins lines with `\n`.
//!
//! Two modes, like Windows Terminal: linear (stream) selection
//! by default, and block (rectangular) selection with Alt+drag,
//! which selects the same column span on every line in the
//! rectangle — the way to lift one column out of tabular output.
//! Block extraction treats cells past a short line's end as
//! spaces, then trims trailing blanks per line like the linear
//! form, so every extracted row starts at the same column.
//!
//! When scrollback trims at its cap,
//! [`Selection::shift_for_trim`] re-anchors the selection to
//! the same text (clamping to the first retained line on a
//! partial trim, clearing when the whole selection was
//! trimmed away), so the highlight and a later copy never
//! silently point at newer text. Typing, pasting, or
//! switching tabs still clears the selection in the GUI.

/// One cell position: absolute line + cell column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CellPos {
    pub line: usize,
    pub col: usize,
}

impl CellPos {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// Which pane a selection belongs to (the split pane is a second
/// session; a selection never spans both).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneId {
    Primary,
    Secondary,
}

/// How a drag selection covers cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionMode {
    /// Stream selection: from the start cell to the end cell,
    /// whole lines in between (the plain-drag default).
    #[default]
    Linear,
    /// Rectangular selection: the same column span on every
    /// line between the anchor and head lines (Alt+drag).
    Block,
}

/// An in-progress or finished drag selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub pane: PaneId,
    pub anchor: CellPos,
    pub head: CellPos,
    pub mode: SelectionMode,
    /// True while the mouse button is still down (dragging).
    pub dragging: bool,
}

impl Selection {
    pub fn start(pane: PaneId, at: CellPos) -> Self {
        Self::start_mode(pane, at, SelectionMode::Linear)
    }

    /// Start a block (rectangular) selection, Alt+drag.
    pub fn start_block(pane: PaneId, at: CellPos) -> Self {
        Self::start_mode(pane, at, SelectionMode::Block)
    }

    pub fn start_mode(pane: PaneId, at: CellPos, mode: SelectionMode) -> Self {
        Self {
            pane,
            anchor: at,
            head: at,
            mode,
            dragging: true,
        }
    }

    pub fn is_block(&self) -> bool {
        self.mode == SelectionMode::Block
    }

    /// Normalised rectangle for a block selection:
    /// `(first_line, last_line, first_col, last_col)`, all
    /// inclusive, regardless of drag direction. For a linear
    /// selection this is still the bounding box of its range,
    /// which is not the set of selected cells — check
    /// [`Selection::is_block`] before treating it as one.
    pub fn block_rect(&self) -> (usize, usize, usize, usize) {
        (
            self.anchor.line.min(self.head.line),
            self.anchor.line.max(self.head.line),
            self.anchor.col.min(self.head.col),
            self.anchor.col.max(self.head.col),
        )
    }

    /// `(lines, columns)` the selection spans: for a block, the
    /// rectangle's size; for linear, the line count and the
    /// widest line's selected width is not tracked, so columns
    /// is the bounding-box width.
    pub fn dimensions(&self) -> (usize, usize) {
        let (first_line, last_line, first_col, last_col) = self.block_rect();
        (last_line - first_line + 1, last_col - first_col + 1)
    }

    pub fn extend_to(&mut self, at: CellPos) {
        self.head = at;
    }

    pub fn finish(&mut self) {
        self.dragging = false;
    }

    /// Re-anchor after the grid dropped `trimmed` oldest
    /// scrollback lines: every retained line's absolute index
    /// decreases by `trimmed`, so the endpoints must too or the
    /// highlight (and a later copy) points at newer text than
    /// the user selected.
    ///
    /// Returns `false` when nothing of the selection survives —
    /// both endpoints were trimmed away, or clamping collapsed
    /// a finished selection to a single cell (a plain click
    /// selects nothing) — and the caller clears it. A partial
    /// trim clamps the lost endpoint to the first retained
    /// line: column 0 for a linear selection, so the retained
    /// suffix stays selected and a copy returns that suffix;
    /// its own column for a block selection, so the
    /// rectangle's column span is preserved. A selection still
    /// being dragged is kept even if it collapses: the head
    /// will move in the new coordinates as the drag continues.
    pub fn shift_for_trim(&mut self, trimmed: usize) -> bool {
        if trimmed == 0 {
            return true;
        }
        if self.range().1.line < trimmed {
            return false;
        }
        let block = self.is_block();
        let shift = |pos: CellPos| {
            if pos.line >= trimmed {
                CellPos::new(pos.line - trimmed, pos.col)
            } else if block {
                CellPos::new(0, pos.col)
            } else {
                CellPos::new(0, 0)
            }
        };
        self.anchor = shift(self.anchor);
        self.head = shift(self.head);
        self.dragging || !self.is_empty()
    }

    /// Ordered (start, end) regardless of drag direction. `end`
    /// is inclusive: the cell under the mouse is selected.
    pub fn range(&self) -> (CellPos, CellPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// A click with no drag selects nothing (single cell counts
    /// only once the user actually dragged onto it — anchor ==
    /// head after mouse-up means "just a click", clear it).
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Inclusive column span selected on absolute `line`, if any.
    /// `line_len` bounds the span for middle lines (whole line).
    /// A block selection yields its rectangle's column span on
    /// every line in the rectangle, clipped to the line; a line
    /// shorter than the rectangle's left edge selects nothing.
    pub fn cols_on_line(&self, line: usize, line_len: usize) -> Option<(usize, usize)> {
        if self.is_block() {
            let (first_line, last_line, first_col, last_col) = self.block_rect();
            if line < first_line || line > last_line || first_col >= line_len {
                return None;
            }
            return Some((first_col, last_col.min(line_len - 1)));
        }
        let (start, end) = self.range();
        if line < start.line || line > end.line {
            return None;
        }
        let last = line_len.saturating_sub(1);
        let from = if line == start.line { start.col } else { 0 };
        let to = if line == end.line {
            end.col.min(last.max(end.col.min(line_len)))
        } else {
            last
        };
        if line_len == 0 {
            return None;
        }
        Some((from.min(last), to.min(last).max(from.min(last))))
    }

    /// Extract the selected text from absolute lines (as produced
    /// by `TabSession::search_lines`, trailing blanks already
    /// trimmed there; trimmed again here so any caller is safe).
    /// A block selection extracts the rectangle's column span
    /// from every line in it: cells past a short line's end read
    /// as spaces, and trailing blanks are trimmed per line, so
    /// every extracted row starts at the rectangle's left edge.
    /// Lines past the end of `lines` contribute an empty row, so
    /// the rectangle's line count is preserved.
    pub fn extract(&self, lines: &[String]) -> String {
        if self.is_block() {
            let (first_line, last_line, first_col, last_col) = self.block_rect();
            let mut out = String::new();
            for line_idx in first_line..=last_line {
                if line_idx > first_line {
                    out.push('\n');
                }
                let Some(line) = lines.get(line_idx) else {
                    continue;
                };
                let chars: Vec<char> = line.chars().collect();
                let mut row = String::new();
                for col in first_col..=last_col {
                    row.push(chars.get(col).copied().unwrap_or(' '));
                }
                out.push_str(row.trim_end());
            }
            return out;
        }
        let (start, end) = self.range();
        let mut out = String::new();
        for line_idx in start.line..=end.line {
            let Some(line) = lines.get(line_idx) else {
                continue;
            };
            let chars: Vec<char> = line.chars().collect();
            if chars.is_empty() {
                if line_idx < end.line {
                    out.push('\n');
                }
                continue;
            }
            let from = if line_idx == start.line {
                start.col.min(chars.len())
            } else {
                0
            };
            let to = if line_idx == end.line {
                (end.col + 1).min(chars.len())
            } else {
                chars.len()
            };
            let slice: String = chars[from..to.max(from)].iter().collect();
            out.push_str(slice.trim_end());
            if line_idx < end.line {
                out.push('\n');
            }
        }
        out
    }
}

/// Expand a click position to the word around it (double-click).
/// Word characters are alphanumerics plus `_-.` and `/`/`~` so
/// file paths and flags select as one token, matching what users
/// copy out of terminals. Returns `None` on whitespace.
pub fn word_range(line: &str, col: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let ch = *chars.get(col)?;
    if !is_word_char(ch) {
        return None;
    }
    let mut start = col;
    while start > 0 && is_word_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < chars.len() && is_word_char(chars[end + 1]) {
        end += 1;
    }
    Some((start, end))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '~' | ':')
}

/// Prepare clipboard text for pasting into the PTY, plain form:
/// control characters other than tab/newline are stripped (a
/// pasted ESC sequence must never reach the shell), CRLF/CR
/// become the `\r` a terminal sends for Enter, and a trailing
/// newline is kept — the caller warns in the status bar when a
/// paste contains newlines, since each one executes a command
/// line. Implementation is shared with the CrabbyFiles embedded
/// terminal via the included VT model (`crate::core`).
pub fn sanitize_paste(text: &str) -> String {
    crate::core::sanitize_paste_text(text)
}

/// Prepare clipboard text for the focused pane. When the
/// foreground program enabled bracketed paste (DECSET 2004,
/// tracked by the VT grid), the sanitized text is wrapped in
/// `ESC[200~` .. `ESC[201~` so it is inserted literally —
/// multi-line pastes do not run — and any embedded paste
/// terminator in the clipboard is stripped so it cannot close
/// the bracket early. With the mode off this is exactly
/// [`sanitize_paste`]'s safe plain paste.
pub fn prepare_paste(text: &str, bracketed: bool) -> String {
    crate::core::prepare_paste(text, bracketed)
}

/// True when pasting this text would submit at least one command
/// line (contains a newline that is not only trailing).
pub fn paste_submits(text: &str) -> bool {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    trimmed.contains('\n') || trimmed.contains('\r')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines() -> Vec<String> {
        vec![
            "hello world   ".into(),
            "second line here".into(),
            "".into(),
            "last".into(),
        ]
    }

    #[test]
    fn extract_single_line_trims_padding() {
        let mut sel = Selection::start(PaneId::Primary, CellPos::new(0, 6));
        sel.extend_to(CellPos::new(0, 12));
        assert_eq!(sel.extract(&lines()), "world");
    }

    #[test]
    fn extract_multi_line_and_reverse_drag() {
        let mut sel = Selection::start(PaneId::Primary, CellPos::new(1, 7));
        sel.extend_to(CellPos::new(0, 6));
        // Each line's trailing blanks are trimmed on extract.
        assert_eq!(sel.extract(&lines()), "world\nsecond l");
    }

    #[test]
    fn extract_spans_blank_line() {
        let mut sel = Selection::start(PaneId::Primary, CellPos::new(1, 0));
        sel.extend_to(CellPos::new(3, 3));
        assert_eq!(sel.extract(&lines()), "second line here\n\nlast");
    }

    #[test]
    fn click_without_drag_is_empty() {
        let sel = Selection::start(PaneId::Secondary, CellPos::new(2, 2));
        assert!(sel.is_empty());
    }

    #[test]
    fn cols_on_line_bounds() {
        let mut sel = Selection::start(PaneId::Primary, CellPos::new(0, 3));
        sel.extend_to(CellPos::new(2, 5));
        assert_eq!(sel.cols_on_line(0, 10), Some((3, 9)));
        assert_eq!(sel.cols_on_line(1, 10), Some((0, 9)));
        assert_eq!(sel.cols_on_line(2, 10), Some((0, 5)));
        assert_eq!(sel.cols_on_line(3, 10), None);
        assert_eq!(sel.cols_on_line(1, 0), None);
    }

    fn table() -> Vec<String> {
        vec![
            "name     size  mode".into(),
            "alpha    4096  0644".into(),
            "beta       12  0755".into(),
            "g".into(),
            "delta   65536  0600".into(),
        ]
    }

    #[test]
    fn block_extract_lifts_one_column() {
        // Alt+drag over the size column (cols 8..=12).
        let mut sel = Selection::start_block(PaneId::Primary, CellPos::new(1, 8));
        sel.extend_to(CellPos::new(4, 12));
        sel.finish();
        assert!(sel.is_block());
        assert_eq!(sel.dimensions(), (4, 5));
        // Short line "g" contributes an empty row, keeping the
        // rectangle's line count and column alignment.
        assert_eq!(sel.extract(&table()), " 4096\n   12\n\n65536");
    }

    #[test]
    fn block_reverse_drag_and_single_column() {
        // Dragged up-left: same rectangle as down-right.
        let mut sel = Selection::start_block(PaneId::Secondary, CellPos::new(4, 12));
        sel.extend_to(CellPos::new(1, 8));
        assert_eq!(sel.block_rect(), (1, 4, 8, 12));
        assert_eq!(sel.extract(&table()), " 4096\n   12\n\n65536");
        // One column wide over several lines is not empty, and a
        // one-line block is not empty either; only a click is.
        let mut col = Selection::start_block(PaneId::Primary, CellPos::new(0, 0));
        col.extend_to(CellPos::new(2, 0));
        assert!(!col.is_empty());
        assert_eq!(col.extract(&table()), "n\na\nb");
        let click = Selection::start_block(PaneId::Primary, CellPos::new(2, 2));
        assert!(click.is_empty());
    }

    #[test]
    fn block_cols_on_line_clips_to_line() {
        let mut sel = Selection::start_block(PaneId::Primary, CellPos::new(1, 8));
        sel.extend_to(CellPos::new(4, 12));
        assert_eq!(sel.cols_on_line(0, 20), None); // above rectangle
        assert_eq!(sel.cols_on_line(1, 20), Some((8, 12)));
        assert_eq!(sel.cols_on_line(2, 20), Some((8, 12))); // same span
        assert_eq!(sel.cols_on_line(3, 1), None); // line ends before block
        assert_eq!(sel.cols_on_line(4, 10), Some((8, 9))); // clipped
        assert_eq!(sel.cols_on_line(5, 20), None); // below rectangle
                                                   // Linear mode is unaffected by the block path.
        let mut lin = Selection::start(PaneId::Primary, CellPos::new(1, 8));
        lin.extend_to(CellPos::new(2, 12));
        assert!(!lin.is_block());
        assert_eq!(lin.cols_on_line(1, 20), Some((8, 19)));
        assert_eq!(lin.cols_on_line(2, 20), Some((0, 12)));
    }

    #[test]
    fn block_extract_past_last_line_keeps_rows() {
        let mut sel = Selection::start_block(PaneId::Primary, CellPos::new(3, 0));
        sel.extend_to(CellPos::new(6, 3));
        // Lines 5 and 6 do not exist: empty rows, not a panic or
        // a silently shortened rectangle.
        assert_eq!(sel.extract(&table()), "g\ndelt\n\n");
    }

    #[test]
    fn word_range_paths_and_flags() {
        let line = "run cargo test --release in ~/dev/crabby-files now";
        // click inside ~/dev/crabby-files
        let (a, b) = word_range(line, 35).unwrap();
        assert_eq!(&line[a..=b], "~/dev/crabby-files");
        let (a, b) = word_range(line, 18).unwrap();
        assert_eq!(&line[a..=b], "--release");
        assert_eq!(word_range(line, 3), None); // space
        assert_eq!(word_range(line, 999), None);
    }

    fn finished(anchor: (usize, usize), head: (usize, usize)) -> Selection {
        let mut sel = Selection::start(PaneId::Primary, CellPos::new(anchor.0, anchor.1));
        sel.extend_to(CellPos::new(head.0, head.1));
        sel.finish();
        sel
    }

    #[test]
    fn trim_above_selection_shifts_both_endpoints() {
        let mut sel = finished((10, 3), (12, 5));
        assert!(sel.shift_for_trim(4));
        assert_eq!(sel.range(), (CellPos::new(6, 3), CellPos::new(8, 5)));
        assert_eq!(sel.cols_on_line(6, 20), Some((3, 19)));
        assert_eq!(sel.cols_on_line(8, 20), Some((0, 5)));
        assert_eq!(sel.cols_on_line(10, 20), None);
    }

    #[test]
    fn trim_exactly_to_selection_start_preserves_column() {
        let mut sel = finished((10, 3), (12, 5));
        assert!(sel.shift_for_trim(10));
        assert_eq!(sel.range(), (CellPos::new(0, 3), CellPos::new(2, 5)));
    }

    #[test]
    fn trim_into_selection_clamps_start_to_first_retained_line() {
        let mut sel = finished((10, 3), (12, 5));
        assert!(sel.shift_for_trim(11));
        assert_eq!(sel.range(), (CellPos::new(0, 0), CellPos::new(1, 5)));
        // Copy after a partial trim returns the retained suffix
        // from the start of the oldest retained line.
        let retained: Vec<String> = vec!["retained line".into(), "second line here".into()];
        assert_eq!(sel.extract(&retained), "retained line\nsecond");
    }

    #[test]
    fn trim_past_selection_clears_it() {
        let mut sel = finished((2, 0), (4, 5));
        assert!(!sel.shift_for_trim(5));
        // Boundary: trimming exactly end.line + 1 also clears.
        let mut sel = finished((2, 0), (4, 5));
        assert!(!sel.shift_for_trim(4 + 1));
    }

    #[test]
    fn trim_reverse_drag_partial_overlap_clamps_head() {
        // Dragged upward: anchor below, head above.
        let mut sel = finished((12, 5), (10, 3));
        assert!(sel.shift_for_trim(11));
        assert_eq!(sel.head, CellPos::new(0, 0));
        assert_eq!(sel.anchor, CellPos::new(1, 5));
        assert_eq!(sel.range(), (CellPos::new(0, 0), CellPos::new(1, 5)));
    }

    #[test]
    fn trim_zero_is_noop_and_preserves_dragging() {
        let mut sel = Selection::start(PaneId::Primary, CellPos::new(3, 1));
        sel.extend_to(CellPos::new(3, 1));
        assert!(sel.shift_for_trim(0));
        assert!(sel.dragging);
        assert_eq!(sel.anchor, CellPos::new(3, 1));
        assert_eq!(sel.head, CellPos::new(3, 1));
    }

    #[test]
    fn extract_after_trim_returns_same_text() {
        let all: Vec<String> = (0..8).map(|i| format!("line {i} text")).collect();
        let mut sel = finished((5, 5), (7, 6));
        let before = sel.extract(&all);
        let retained: Vec<String> = all[4..].to_vec();
        assert!(sel.shift_for_trim(4));
        assert_eq!(sel.extract(&retained), before);
        assert_eq!(before, "5 text\nline 6 text\nline 7");
    }

    #[test]
    fn trim_collapsing_to_single_cell_clears_when_finished() {
        // Start clamps to (0,0), end shifts to (0,0): a finished
        // single-cell selection is just a click, so it clears.
        let mut sel = finished((10, 3), (11, 0));
        assert!(!sel.shift_for_trim(11));
        // Mid-drag the same collapse is kept; the head will move
        // in the new coordinates.
        let mut sel = Selection::start(PaneId::Primary, CellPos::new(10, 3));
        sel.extend_to(CellPos::new(11, 0));
        assert!(sel.shift_for_trim(11));
        assert!(sel.dragging);
    }

    #[test]
    fn block_trim_partial_preserves_column_span() {
        // Block over cols 8..=12, lines 10..=12; trimming 11
        // drops the top two rows. The lost endpoint clamps to
        // line 0 keeping its column, so the rectangle's span
        // survives on the retained row.
        let mut sel = Selection::start_block(PaneId::Primary, CellPos::new(10, 8));
        sel.extend_to(CellPos::new(12, 12));
        sel.finish();
        assert!(sel.shift_for_trim(11));
        assert_eq!(sel.block_rect(), (0, 1, 8, 12));
        assert_eq!(sel.cols_on_line(0, 20), Some((8, 12)));
        assert_eq!(sel.cols_on_line(1, 20), Some((8, 12)));
        // Fully trimmed block clears.
        let mut sel = Selection::start_block(PaneId::Primary, CellPos::new(1, 8));
        sel.extend_to(CellPos::new(3, 12));
        sel.finish();
        assert!(!sel.shift_for_trim(4));
    }

    #[test]
    fn paste_sanitizes_controls_and_newlines() {
        assert_eq!(sanitize_paste("ls -la\r\npwd\n"), "ls -la\rpwd\r");
        assert_eq!(sanitize_paste("a\x1b[31mb\x07c"), "a[31mbc");
        assert_eq!(sanitize_paste("tab\there"), "tab\there");
        // Bracketed form wraps; plain form is the safe fallback.
        assert_eq!(
            prepare_paste("one\ntwo", true),
            "\x1b[200~one\rtwo\x1b[201~"
        );
        assert_eq!(prepare_paste("one\ntwo", false), "one\rtwo");
        // Embedded terminator cannot close the bracket early.
        let out = prepare_paste("x\x1b[201~evil\r", true);
        assert_eq!(out, "\x1b[200~xevil\r\x1b[201~");
        assert_eq!(out.matches("\x1b[201~").count(), 1);
        assert!(paste_submits("one\ntwo"));
        assert!(!paste_submits("one\n"));
        assert!(!paste_submits("one"));
    }
}

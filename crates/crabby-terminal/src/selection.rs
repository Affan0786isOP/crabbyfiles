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
//! Honest scope: linear (stream) selection only, like Windows
//! Terminal's default. No block/rectangular selection, and a
//! selection does not track output that scrolls new lines in
//! above it (absolute lines shift when scrollback trims); the
//! GUI clears the selection when new output arrives in that pane
//! rather than highlighting the wrong text.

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

/// An in-progress or finished drag selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub pane: PaneId,
    pub anchor: CellPos,
    pub head: CellPos,
    /// True while the mouse button is still down (dragging).
    pub dragging: bool,
}

impl Selection {
    pub fn start(pane: PaneId, at: CellPos) -> Self {
        Self {
            pane,
            anchor: at,
            head: at,
            dragging: true,
        }
    }

    pub fn extend_to(&mut self, at: CellPos) {
        self.head = at;
    }

    pub fn finish(&mut self) {
        self.dragging = false;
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
    pub fn cols_on_line(&self, line: usize, line_len: usize) -> Option<(usize, usize)> {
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
    pub fn extract(&self, lines: &[String]) -> String {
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

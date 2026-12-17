//! Layout-aware text extraction: positioned text runs grouped
//! into lines and words, for copy-as-text, reading order and
//! search highlighting.
//!
//! [`crate::scan::extract_text`] flattens a content stream in
//! drawing order. This module tracks the text matrix (`Tm`,
//! `Td`/`TD`, `T*`, `TL` leading, `Tf` size, `Tc`/`Tw` spacing,
//! `Tz` horizontal scale) and the current transformation
//! matrix (`q`/`Q`/`cm`) so each shown string becomes a
//! [`TextRun`] at its page-space position; runs are then
//! grouped into lines (same baseline within tolerance), sorted
//! left-to-right, split into words by gap width, and
//! dehyphenated across line breaks.
//!
//! Form XObjects (`Do`) are entered recursively when the
//! caller supplies a resolver ([`extract_runs_with_forms`]):
//! the form's `/Matrix` is concatenated with the CTM at the
//! `Do`, its own font resources shadow the caller's by name,
//! and the caller's graphics/text state is restored afterwards
//! exactly as `Do` saves/restores it. The scan layer supplies
//! that resolver for real pages (`Scan::page_runs`), so layout
//! extraction sees the same repeated headers / imported pages
//! the flat page text does. Recursion is depth-, cycle- and
//! total-size-capped like the scan layer; a form past a cap is
//! skipped, never half-faked. The bare [`extract_runs`] entry
//! point has no object map, so `Do` is inert there.
//!
//! Honest scope: run positions are page-space points (CTM and
//! form matrices applied, including rotation of the origin),
//! but line grouping is baseline-y based, so rotated or
//! vertical text groups by its transformed baseline only;
//! `Tm` rotation/scale beyond translation is not modelled
//! (font size/width come from `Tf`/`Tz` and the CTM scale).
//! Optional-content (layer) visibility is not evaluated: text
//! in a hidden layer extracts like visible text. That is
//! enough for the overwhelmingly common single-column and
//! simple two-column documents; complex magazine layout will
//! still interleave.

use std::collections::HashMap;

use crate::cmap::ToUnicode;
use crate::scan::{decode_hex_bytes, decode_pdf_string, read_literal, unescape_name};

/// One shown string at a position (page-space points, PDF
/// y-up coordinates: origin bottom-left).
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: String,
    pub x: f32,
    /// Baseline y in PDF coordinates (origin bottom-left).
    pub y: f32,
    pub font_size: f32,
    /// Estimated advance width in points.
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    pub words: Vec<TextWord>,
    /// Baseline y (PDF coordinates).
    pub y: f32,
    pub font_size: f32,
}

impl TextLine {
    pub fn text(&self) -> String {
        self.words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Average glyph advance as a fraction of font size, used when
/// real font metrics are unavailable (they are, in scan scope).
/// 0.5 em is the classic Helvetica average; word-gap decisions
/// only need the right order of magnitude.
const AVG_GLYPH_EM: f32 = 0.5;

/// Deepest Form XObject nesting entered (mirrors the scan
/// layer's cap; real producers nest a handful deep).
const MAX_FORM_DEPTH: usize = 16;
/// Total decoded Form XObject bytes entered per page (mirrors
/// the scan layer; bounds fan-out bombs).
const MAX_FORM_EXPANSION_BYTES: usize = 16 * 1024 * 1024;
/// Cap on saved graphics states (`q` without matching `Q` in a
/// pathological stream must not grow without bound).
const MAX_GSTATE_STACK: usize = 1024;

fn estimate_width(
    text: &str,
    font_size: f32,
    char_spacing: f32,
    word_spacing: f32,
    h_scale: f32,
) -> f32 {
    let glyphs = text.chars().count() as f32;
    let spaces = text.matches(' ').count() as f32;
    (glyphs * AVG_GLYPH_EM * font_size + glyphs * char_spacing + spaces * word_spacing) * h_scale
        / 100.0
}

/// A Form XObject resolved for layout extraction: its decoded
/// content stream, the font resources visible inside it (its
/// own shadowing the page's, per ISO 32000 §8.10.1), and its
/// `/Matrix` (`[a b c d e f]`, identity when absent).
#[derive(Clone, Debug, Default)]
pub struct ResolvedForm {
    /// Object number, used for cycle detection: a form that
    /// invokes itself (directly or through a cycle) is entered
    /// once and the recursive invocation skipped, while a
    /// repeated invocation from outside the cycle still
    /// extracts each time.
    pub id: u32,
    pub content: Vec<u8>,
    pub fonts: HashMap<String, ToUnicode>,
    pub matrix: [f32; 6],
}

/// Resolves a `Do` name to a Form XObject. The first argument
/// is the object number of the form whose content stream is
/// executing (`None` for the page stream), because resource
/// names are scoped to the stream that uses them: a nested
/// form's names resolve against its own resources plus the
/// page's, never an enclosing form's. Returning `None` (image/
/// PS XObject, unknown name, unreadable stream) skips the
/// `Do` silently.
pub type FormResolver<'a> = dyn FnMut(Option<u32>, &str) -> Option<ResolvedForm> + 'a;

/// PDF affine matrix `[a b c d e f]`:
/// `x' = a*x + c*y + e`, `y' = b*x + d*y + f`.
type Matrix = [f32; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `first` applied to user coordinates, then `second`
/// (PDF concatenation order for `cm` and form `/Matrix`).
fn compose(first: Matrix, second: Matrix) -> Matrix {
    let [a1, b1, c1, d1, e1, f1] = first;
    let [a2, b2, c2, d2, e2, f2] = second;
    [
        a2 * a1 + c2 * b1,
        b2 * a1 + d2 * b1,
        a2 * c1 + c2 * d1,
        b2 * c1 + d2 * d1,
        a2 * e1 + c2 * f1 + e2,
        b2 * e1 + d2 * f1 + f2,
    ]
}

fn apply(m: Matrix, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// Graphics + text state relevant to positioned extraction.
/// `q`/`Q` save/restore the whole state (text state is part
/// of the graphics state); `Do` does the same around a form.
#[derive(Clone)]
struct State {
    ctm: Matrix,
    x: f32,
    y: f32,
    line_x: f32,
    line_y: f32,
    font_size: f32,
    leading: f32,
    char_spacing: f32,
    word_spacing: f32,
    h_scale: f32,
    current_font: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        State {
            ctm: IDENTITY,
            x: 0.0,
            y: 0.0,
            line_x: 0.0,
            line_y: 0.0,
            font_size: 12.0,
            leading: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            h_scale: 100.0,
            current_font: None,
        }
    }
}

#[derive(Clone)]
enum Tok {
    Str(Vec<u8>),
    Num(f32),
    Name(String),
    Word(String),
    Open,
    Close,
}

fn tokenize(content: &[u8]) -> Vec<Tok> {
    let mut toks: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < content.len() {
        let b = content[i];
        match b {
            b'(' => {
                let (bytes, used) = read_literal(content, i + 1);
                toks.push(Tok::Str(bytes));
                i += 1 + used;
            }
            b'<' if content.get(i + 1) != Some(&b'<') => {
                let end = content[i..]
                    .iter()
                    .position(|&c| c == b'>')
                    .map(|e| i + e)
                    .unwrap_or(content.len());
                toks.push(Tok::Str(decode_hex_bytes(&content[i + 1..end])));
                i = end + 1;
            }
            b'[' => {
                toks.push(Tok::Open);
                i += 1;
            }
            b']' => {
                toks.push(Tok::Close);
                i += 1;
            }
            b'%' => {
                while i < content.len() && content[i] != b'\n' {
                    i += 1;
                }
            }
            b if b.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < content.len()
                    && !content[i].is_ascii_whitespace()
                    && !matches!(content[i], b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'%')
                {
                    i += 1;
                }
                if start == i {
                    i += 1; // stray delimiter; never spin
                    continue;
                }
                let word = String::from_utf8_lossy(&content[start..i]).into_owned();
                if let Some(name) = word.strip_prefix('/') {
                    toks.push(Tok::Name(unescape_name(name)));
                } else if let Ok(n) = word.parse::<f32>() {
                    toks.push(Tok::Num(n));
                } else if !word.is_empty() {
                    toks.push(Tok::Word(word));
                }
            }
        }
    }
    toks
}

/// Extract positioned runs from a content stream. `Do` is
/// inert here (no object map); use
/// [`extract_runs_with_forms`] for page extraction.
pub fn extract_runs(content: &[u8], fonts: &HashMap<String, ToUnicode>) -> Vec<TextRun> {
    extract_runs_with_forms(content, fonts, &mut |_, _| None)
}

/// Extract positioned runs from a page content stream,
/// entering Form XObjects at `Do` via `resolve` (see
/// [`FormResolver`]). Form text lands at its true page-space
/// position (form `/Matrix` and the CTM at the `Do` applied),
/// so a header form drawn at the top of the page groups with
/// the top line in [`layout_lines`], not wherever its internal
/// coordinates happen to sit.
pub fn extract_runs_with_forms(
    content: &[u8],
    fonts: &HashMap<String, ToUnicode>,
    resolve: &mut FormResolver<'_>,
) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let mut budget = MAX_FORM_EXPANSION_BYTES;
    extract_into(
        content,
        fonts,
        State::default(),
        None,
        0,
        &mut Vec::new(),
        &mut budget,
        resolve,
        &mut runs,
    );
    runs
}

#[allow(clippy::too_many_arguments)]
fn extract_into(
    content: &[u8],
    fonts: &HashMap<String, ToUnicode>,
    mut state: State,
    enclosing: Option<u32>,
    depth: usize,
    stack: &mut Vec<u32>,
    budget: &mut usize,
    resolve: &mut FormResolver<'_>,
    runs: &mut Vec<TextRun>,
) {
    let decode = |bytes: &[u8], font: &Option<String>| -> String {
        match font.as_ref().and_then(|name| fonts.get(name)) {
            Some(cmap) => cmap.decode(bytes),
            None => decode_pdf_string(bytes),
        }
    };
    let show = |runs: &mut Vec<TextRun>, text: String, state: &mut State| {
        if text.is_empty() {
            return;
        }
        let width = estimate_width(
            &text,
            state.font_size,
            state.char_spacing,
            state.word_spacing,
            state.h_scale,
        );
        let (px, py) = apply(state.ctm, state.x, state.y);
        // CTM scale: x-axis magnitude for width, y-axis for the
        // effective font size (a form scaled 2x draws 24pt text
        // from a 12pt Tf).
        let x_scale = (state.ctm[0] * state.ctm[0] + state.ctm[1] * state.ctm[1]).sqrt();
        let y_scale = (state.ctm[2] * state.ctm[2] + state.ctm[3] * state.ctm[3]).sqrt();
        runs.push(TextRun {
            text,
            x: px,
            y: py,
            font_size: state.font_size * y_scale,
            width: width * x_scale,
        });
        state.x += width;
    };

    let mut saved: Vec<State> = Vec::new();
    let mut nums: Vec<f32> = Vec::new();
    let mut last_str: Option<Vec<u8>> = None;
    let mut last_name: Option<String> = None;
    let mut array: Vec<Tok> = Vec::new();
    let mut in_array = false;

    for tok in tokenize(content) {
        match tok {
            Tok::Open => {
                in_array = true;
                array.clear();
            }
            Tok::Close => in_array = false,
            Tok::Str(s) if in_array => array.push(Tok::Str(s)),
            Tok::Num(n) if in_array => array.push(Tok::Num(n)),
            Tok::Str(s) => last_str = Some(s),
            Tok::Name(n) => last_name = Some(n),
            Tok::Num(n) => nums.push(n),
            Tok::Word(w) => {
                match w.as_str() {
                    "q" => {
                        if saved.len() < MAX_GSTATE_STACK {
                            saved.push(state.clone());
                        }
                    }
                    "Q" => {
                        if let Some(prev) = saved.pop() {
                            state = prev;
                        }
                    }
                    "cm" => {
                        if nums.len() >= 6 {
                            let n = &nums[nums.len() - 6..];
                            let m = [n[0], n[1], n[2], n[3], n[4], n[5]];
                            if m.iter().all(|v| v.is_finite()) {
                                state.ctm = compose(m, state.ctm);
                            }
                        }
                    }
                    "Do" => {
                        if let Some(name) = last_name.take() {
                            enter_form(
                                &name, &state, enclosing, depth, stack, budget, resolve, runs,
                            );
                        }
                    }
                    "BT" => {
                        state.x = 0.0;
                        state.y = 0.0;
                        state.line_x = 0.0;
                        state.line_y = 0.0;
                    }
                    "Tf" => {
                        state.current_font = last_name.take();
                        if let Some(size) = nums.last() {
                            state.font_size = *size;
                        }
                    }
                    "TL" => state.leading = nums.last().copied().unwrap_or(0.0),
                    "Tc" => state.char_spacing = nums.last().copied().unwrap_or(0.0),
                    "Tw" => state.word_spacing = nums.last().copied().unwrap_or(0.0),
                    "Tz" => state.h_scale = nums.last().copied().unwrap_or(100.0),
                    "Td" | "TD" => {
                        if nums.len() >= 2 {
                            let (tx, ty) = (nums[nums.len() - 2], nums[nums.len() - 1]);
                            state.line_x += tx;
                            state.line_y += ty;
                            state.x = state.line_x;
                            state.y = state.line_y;
                            if w == "TD" {
                                state.leading = -ty;
                            }
                        }
                    }
                    "Tm" => {
                        if nums.len() >= 6 {
                            // a b c d e f: e/f are translation.
                            state.line_x = nums[nums.len() - 2];
                            state.line_y = nums[nums.len() - 1];
                            state.x = state.line_x;
                            state.y = state.line_y;
                        }
                    }
                    "T*" => {
                        state.line_y -= if state.leading > 0.0 {
                            state.leading
                        } else {
                            state.font_size * 1.2
                        };
                        state.x = state.line_x;
                        state.y = state.line_y;
                    }
                    "Tj" => {
                        if let Some(s) = last_str.take() {
                            let text = decode(&s, &state.current_font);
                            show(runs, text, &mut state);
                        }
                    }
                    "TJ" => {
                        for item in array.drain(..) {
                            match item {
                                Tok::Str(s) => {
                                    let text = decode(&s, &state.current_font);
                                    show(runs, text, &mut state);
                                }
                                // Kern adjustment in thousandths of em;
                                // negative moves right.
                                Tok::Num(n) => {
                                    state.x += -n / 1000.0 * state.font_size;
                                }
                                _ => {}
                            }
                        }
                    }
                    "'" | "\"" => {
                        state.line_y -= if state.leading > 0.0 {
                            state.leading
                        } else {
                            state.font_size * 1.2
                        };
                        state.x = state.line_x;
                        state.y = state.line_y;
                        if let Some(s) = last_str.take() {
                            let text = decode(&s, &state.current_font);
                            show(runs, text, &mut state);
                        }
                    }
                    _ => {}
                }
                nums.clear();
                last_name = None;
            }
        }
    }
}

/// Enter the Form XObject named `name` at a `Do`. The form
/// executes with the caller's state cloned (font selection
/// inherited, decoded through the form's own resources) and
/// its `/Matrix` concatenated onto the CTM; the caller's
/// state is untouched, which is exactly the save/restore
/// `Do` specifies — an unbalanced `q`/`Q` or a `Tf` inside
/// the form cannot leak out. Depth/cycle/size caps mirror
/// the scan layer.
#[allow(clippy::too_many_arguments)]
fn enter_form(
    name: &str,
    caller: &State,
    enclosing: Option<u32>,
    depth: usize,
    stack: &mut Vec<u32>,
    budget: &mut usize,
    resolve: &mut FormResolver<'_>,
    runs: &mut Vec<TextRun>,
) {
    if depth >= MAX_FORM_DEPTH || *budget == 0 {
        return;
    }
    let Some(form) = resolve(enclosing, name) else {
        return;
    };
    if stack.contains(&form.id) || form.content.len() > *budget {
        return;
    }
    if !form.matrix.iter().all(|v| v.is_finite()) {
        return;
    }
    *budget -= form.content.len();
    let mut state = caller.clone();
    state.ctm = compose(form.matrix, caller.ctm);
    stack.push(form.id);
    extract_into(
        &form.content,
        &form.fonts,
        state,
        Some(form.id),
        depth + 1,
        stack,
        budget,
        resolve,
        runs,
    );
    stack.pop();
}

/// Group runs into lines in reading order (top line first —
/// PDF y grows upward, so descending y), words split on gaps
/// wider than ~0.25 em or explicit spaces.
pub fn layout_lines(runs: &[TextRun]) -> Vec<TextLine> {
    let mut sorted: Vec<&TextRun> = runs.iter().filter(|r| !r.text.trim().is_empty()).collect();
    // Sort by baseline descending, then x ascending; grouping
    // tolerance is relative to font size so superscripts stay
    // with their line but the next line does not merge.
    sorted.sort_by(|a, b| {
        b.y.partial_cmp(&a.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut lines: Vec<TextLine> = Vec::new();
    for run in sorted {
        let tolerance = (run.font_size * 0.4).max(2.0);
        let line = match lines.last_mut() {
            Some(line) if (line.y - run.y).abs() <= tolerance => line,
            _ => {
                lines.push(TextLine {
                    words: Vec::new(),
                    y: run.y,
                    font_size: run.font_size,
                });
                lines.last_mut().unwrap()
            }
        };
        line.font_size = line.font_size.max(run.font_size);
        // Split the run into words, tracking approximate x.
        let mut cursor = run.x;
        for part in run.text.split(' ') {
            if part.is_empty() {
                cursor += estimate_width(" ", run.font_size, 0.0, 0.0, 100.0);
                continue;
            }
            let width = estimate_width(part, run.font_size, 0.0, 0.0, 100.0);
            // Merge with the previous word when the gap is tiny
            // (kerning-split fragments of one word).
            let merge = match line.words.last() {
                Some(prev) => {
                    let gap = cursor - (prev.x + prev.width);
                    gap < run.font_size * 0.18 && prev.y == run.y
                }
                None => false,
            };
            if merge {
                let prev = line.words.last_mut().unwrap();
                prev.text.push_str(part);
                prev.width = cursor + width - prev.x;
            } else {
                line.words.push(TextWord {
                    text: part.to_string(),
                    x: cursor,
                    y: run.y,
                    width,
                });
            }
            cursor += width + estimate_width(" ", run.font_size, 0.0, 0.0, 100.0);
        }
    }
    for line in &mut lines {
        line.words
            .sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
    }
    lines
}

/// Plain text in reading order: lines joined with `\n`,
/// paragraph breaks (baseline gap > 1.8x font size) as blank
/// lines, and end-of-line hyphenation rejoined
/// (`exam-\nple` -> `example`) when the next line starts
/// lowercase.
pub fn layout_text(runs: &[TextRun]) -> String {
    let lines = layout_lines(runs);
    let mut out = String::new();
    let mut prev: Option<&TextLine> = None;
    for line in &lines {
        let text = line.text();
        if let Some(prev_line) = prev {
            let gap = prev_line.y - line.y;
            let hyphenated =
                out.ends_with('-') && text.chars().next().is_some_and(|c| c.is_lowercase());
            if hyphenated {
                out.pop();
            } else if gap > prev_line.font_size * 1.8 {
                out.push_str("\n\n");
            } else {
                out.push('\n');
            }
        }
        out.push_str(&text);
        prev = Some(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positioned_runs_and_reading_order() {
        // Two lines drawn out of order (footer first), a TJ kern
        // split word, and a second column fragment on line 1.
        let content = b"BT /F1 12 Tf 72 72 Td (Footer note) Tj ET \
                        BT /F1 12 Tf 72 700 Td [(Hel) 20 (lo)] TJ ( world) Tj ET \
                        BT /F1 12 Tf 400 700 Td (Right) Tj ET \
                        BT /F1 12 Tf 72 684 Td (Second line here) Tj ET";
        let runs = extract_runs(content, &HashMap::new());
        let lines = layout_lines(&runs);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text(), "Hello world Right");
        assert_eq!(lines[1].text(), "Second line here");
        assert_eq!(lines[2].text(), "Footer note");
        let text = layout_text(&runs);
        assert!(text.starts_with("Hello world Right\nSecond line here"));
        assert!(text.contains("\n\nFooter note"), "paragraph gap: {text:?}");
    }

    #[test]
    fn dehyphenation_and_tm_positioning() {
        let content = b"BT /F1 11 Tf 1 0 0 1 72 720 Tm (The exam-) Tj \
                        0 -14 Td (ple continues) Tj ET";
        let runs = extract_runs(content, &HashMap::new());
        assert_eq!(layout_text(&runs), "The example continues");
        assert_eq!(runs[0].x, 72.0);
        assert_eq!(runs[0].y, 720.0);
    }

    #[test]
    fn word_gap_splits_columns() {
        // Same baseline, far-apart fragments are separate words
        // even without spaces in the strings.
        let content = b"BT /F1 12 Tf 72 700 Td (Left) Tj 200 0 Td (Right) Tj ET";
        let runs = extract_runs(content, &HashMap::new());
        let lines = layout_lines(&runs);
        assert_eq!(lines[0].words.len(), 2);
        assert_eq!(lines[0].text(), "Left Right");
    }

    #[test]
    fn ctm_translate_scale_and_restore() {
        // q/cm moves and scales; Q restores. The scaled run's
        // font size and width scale with the CTM, its origin is
        // transformed, and the run after Q is back at identity.
        let content = b"BT /F1 12 Tf 72 700 Td (plain) Tj ET \
                        q 2 0 0 2 100 600 cm BT /F1 12 Tf 10 10 Td (scaled) Tj ET Q \
                        BT /F1 12 Tf 72 684 Td (back) Tj ET";
        let runs = extract_runs(content, &HashMap::new());
        assert_eq!(runs.len(), 3);
        assert_eq!(
            (runs[0].x, runs[0].y, runs[0].font_size),
            (72.0, 700.0, 12.0)
        );
        assert_eq!(
            (runs[1].x, runs[1].y, runs[1].font_size),
            (120.0, 620.0, 24.0)
        );
        assert!(runs[1].width > runs[0].width, "scaled width: {runs:?}");
        assert_eq!(
            (runs[2].x, runs[2].y, runs[2].font_size),
            (72.0, 684.0, 12.0)
        );
        // Reading order follows transformed baselines.
        assert_eq!(layout_text(&runs), "plain\nback\n\nscaled");
    }

    #[test]
    fn form_xobject_runs_at_page_position_with_shadowing() {
        // Header form whose internal origin is (0,0), placed at
        // the top of the page by its /Matrix; drawn last but
        // must read first. Its /F1 is a CID font (ToUnicode)
        // shadowing the page /F1, and its Tf/q must not leak
        // into the caller. The nested form resolves against
        // the enclosing form id.
        let mut form_fonts = HashMap::new();
        form_fonts.insert(
            "F1".to_string(),
            crate::cmap::parse_cmap(
                b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
                  1 beginbfchar <0001> <03A9> endbfchar",
            ),
        );
        let mut resolve = |enclosing: Option<u32>, name: &str| match (enclosing, name) {
            (None, "Head") => Some(ResolvedForm {
                id: 5,
                content: b"q BT /F1 12 Tf 72 0 Td <0001> Tj ET /Inner Do".to_vec(),
                fonts: form_fonts.clone(),
                matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 720.0],
            }),
            (Some(5), "Inner") => Some(ResolvedForm {
                id: 9,
                content: b"BT /F1 12 Tf 200 0 Td (inner) Tj ET".to_vec(),
                fonts: HashMap::new(),
                matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            }),
            _ => None,
        };
        let content = b"BT /F1 12 Tf 72 700 Td (body) Tj ET /Head Do \
                        BT /F1 12 Tf 72 684 Td (after) Tj ET";
        let runs = extract_runs_with_forms(content, &HashMap::new(), &mut resolve);
        let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["body", "\u{3a9}", "inner", "after"], "{runs:?}");
        assert_eq!((runs[1].x, runs[1].y), (72.0, 720.0));
        assert_eq!((runs[2].x, runs[2].y), (200.0, 720.0));
        // Caller font size/position restored after the form.
        assert_eq!(
            (runs[3].x, runs[3].y, runs[3].font_size),
            (72.0, 684.0, 12.0)
        );
        assert_eq!(layout_text(&runs), "\u{3a9} inner\nbody\nafter");
    }

    #[test]
    fn form_cycles_terminate_and_repeats_extract() {
        let mut resolve = |_enclosing: Option<u32>, name: &str| match name {
            "A" => Some(ResolvedForm {
                id: 5,
                content: b"BT (alpha) Tj ET /A Do /B Do".to_vec(),
                fonts: HashMap::new(),
                matrix: IDENTITY,
            }),
            "B" => Some(ResolvedForm {
                id: 6,
                content: b"BT (beta) Tj ET /A Do".to_vec(),
                fonts: HashMap::new(),
                matrix: IDENTITY,
            }),
            _ => None,
        };
        let runs = extract_runs_with_forms(b"/A Do /A Do", &HashMap::new(), &mut resolve);
        let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["alpha", "beta", "alpha", "beta"]);
    }
}

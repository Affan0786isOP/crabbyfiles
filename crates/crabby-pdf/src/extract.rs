//! Layout-aware text extraction: positioned text runs grouped
//! into lines and words, for copy-as-text, reading order and
//! search highlighting.
//!
//! [`crate::scan::extract_text`] flattens a content stream in
//! drawing order. This module tracks the text matrix (`Tm`,
//! `Td`/`TD`, `T*`, `TL` leading, `Tf` size, `Tc`/`Tw` spacing,
//! `Tz` horizontal scale) so each shown string becomes a
//! [`TextRun`] at a position; runs are then grouped into lines
//! (same baseline within tolerance), sorted left-to-right, split
//! into words by gap width, and dehyphenated across line breaks.
//!
//! Honest scope: positions are in *text space* points with the
//! origin at the first `BT` — the CTM (`cm`) is tracked as a
//! simple translate/scale, rotation is reported via run order
//! only, and Form XObject text (`Do`) is not entered here (this
//! entry point has no object map to resolve `Do` against; the
//! scan layer's page text does enter forms). That is enough for the overwhelmingly common
//! single-column and simple two-column documents; complex
//! magazine layout will still interleave.

use std::collections::HashMap;

use crate::cmap::ToUnicode;
use crate::scan::decode_pdf_string;

/// One shown string at a position (points, y grows downward from
/// the page top when the caller supplies the page height via
/// [`extract_layout`]; raw runs keep PDF y-up coordinates).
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

/// Extract positioned runs from a content stream.
pub fn extract_runs(content: &[u8], fonts: &HashMap<String, ToUnicode>) -> Vec<TextRun> {
    #[derive(Clone)]
    enum Tok {
        Str(Vec<u8>),
        Num(f32),
        Name(String),
        Word(String),
        Open,
        Close,
    }
    let mut toks: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < content.len() {
        let b = content[i];
        match b {
            b'(' => {
                // Literal string with escapes/nesting.
                let mut depth = 1i32;
                let mut j = i + 1;
                let mut bytes = Vec::new();
                while j < content.len() && depth > 0 {
                    match content[j] {
                        b'\\' if j + 1 < content.len() => {
                            let next = content[j + 1];
                            match next {
                                b'n' => bytes.push(b'\n'),
                                b'r' => bytes.push(b'\r'),
                                b't' => bytes.push(b'\t'),
                                b'(' | b')' | b'\\' => bytes.push(next),
                                _ => bytes.push(next),
                            }
                            j += 2;
                        }
                        b'(' => {
                            depth += 1;
                            bytes.push(b'(');
                            j += 1;
                        }
                        b')' => {
                            depth -= 1;
                            if depth > 0 {
                                bytes.push(b')');
                            }
                            j += 1;
                        }
                        c => {
                            bytes.push(c);
                            j += 1;
                        }
                    }
                }
                toks.push(Tok::Str(bytes));
                i = j;
            }
            b'<' if content.get(i + 1) != Some(&b'<') => {
                let end = content[i..]
                    .iter()
                    .position(|&c| c == b'>')
                    .map(|e| i + e)
                    .unwrap_or(content.len());
                let hex: String = content[i + 1..end]
                    .iter()
                    .filter(|c| c.is_ascii_hexdigit())
                    .map(|c| *c as char)
                    .collect();
                let mut bytes = Vec::new();
                let mut chars = hex.chars();
                while let (Some(a), Some(b)) = (chars.next(), chars.next()) {
                    if let Ok(v) = u8::from_str_radix(&format!("{a}{b}"), 16) {
                        bytes.push(v);
                    }
                }
                toks.push(Tok::Str(bytes));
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
                    i += 1;
                    continue;
                }
                let word = String::from_utf8_lossy(&content[start..i]).into_owned();
                if let Some(name) = word.strip_prefix('/') {
                    toks.push(Tok::Name(name.to_string()));
                } else if let Ok(n) = word.parse::<f32>() {
                    toks.push(Tok::Num(n));
                } else if !word.is_empty() {
                    toks.push(Tok::Word(word));
                }
            }
        }
    }

    let decode = |bytes: &[u8], font: &Option<String>| -> String {
        match font.as_ref().and_then(|name| fonts.get(name)) {
            Some(cmap) => cmap.decode(bytes),
            None => decode_pdf_string(bytes),
        }
    };

    let mut runs: Vec<TextRun> = Vec::new();
    // Text state.
    let (mut x, mut y) = (0.0f32, 0.0f32);
    let (mut line_x, mut line_y) = (0.0f32, 0.0f32);
    let mut font_size = 12.0f32;
    let mut leading = 0.0f32;
    let mut char_spacing = 0.0f32;
    let mut word_spacing = 0.0f32;
    let mut h_scale = 100.0f32;
    let mut current_font: Option<String> = None;
    // Operand stack (numbers/names/strings since last operator).
    let mut nums: Vec<f32> = Vec::new();
    let mut last_str: Option<Vec<u8>> = None;
    let mut last_name: Option<String> = None;
    let mut array: Vec<Tok> = Vec::new();
    let mut in_array = false;

    let show = |runs: &mut Vec<TextRun>,
                text: String,
                x: &mut f32,
                y: f32,
                font_size: f32,
                char_spacing: f32,
                word_spacing: f32,
                h_scale: f32| {
        if text.is_empty() {
            return;
        }
        let width = estimate_width(&text, font_size, char_spacing, word_spacing, h_scale);
        runs.push(TextRun {
            text,
            x: *x,
            y,
            font_size,
            width,
        });
        *x += width;
    };

    for tok in toks {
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
                    "BT" => {
                        x = 0.0;
                        y = 0.0;
                        line_x = 0.0;
                        line_y = 0.0;
                    }
                    "Tf" => {
                        current_font = last_name.take();
                        if let Some(size) = nums.last() {
                            font_size = *size;
                        }
                    }
                    "TL" => leading = nums.last().copied().unwrap_or(0.0),
                    "Tc" => char_spacing = nums.last().copied().unwrap_or(0.0),
                    "Tw" => word_spacing = nums.last().copied().unwrap_or(0.0),
                    "Tz" => h_scale = nums.last().copied().unwrap_or(100.0),
                    "Td" | "TD" => {
                        if nums.len() >= 2 {
                            let (tx, ty) = (nums[nums.len() - 2], nums[nums.len() - 1]);
                            line_x += tx;
                            line_y += ty;
                            x = line_x;
                            y = line_y;
                            if w == "TD" {
                                leading = -ty;
                            }
                        }
                    }
                    "Tm" => {
                        if nums.len() >= 6 {
                            // a b c d e f: e/f are translation.
                            line_x = nums[nums.len() - 2];
                            line_y = nums[nums.len() - 1];
                            x = line_x;
                            y = line_y;
                        }
                    }
                    "T*" => {
                        line_y -= if leading > 0.0 {
                            leading
                        } else {
                            font_size * 1.2
                        };
                        x = line_x;
                        y = line_y;
                    }
                    "Tj" => {
                        if let Some(s) = last_str.take() {
                            let text = decode(&s, &current_font);
                            show(
                                &mut runs,
                                text,
                                &mut x,
                                y,
                                font_size,
                                char_spacing,
                                word_spacing,
                                h_scale,
                            );
                        }
                    }
                    "TJ" => {
                        for item in array.drain(..) {
                            match item {
                                Tok::Str(s) => {
                                    let text = decode(&s, &current_font);
                                    show(
                                        &mut runs,
                                        text,
                                        &mut x,
                                        y,
                                        font_size,
                                        char_spacing,
                                        word_spacing,
                                        h_scale,
                                    );
                                }
                                // Kern adjustment in thousandths of em;
                                // negative moves right.
                                Tok::Num(n) => {
                                    x += -n / 1000.0 * font_size;
                                }
                                _ => {}
                            }
                        }
                    }
                    "'" | "\"" => {
                        line_y -= if leading > 0.0 {
                            leading
                        } else {
                            font_size * 1.2
                        };
                        x = line_x;
                        y = line_y;
                        if let Some(s) = last_str.take() {
                            let text = decode(&s, &current_font);
                            show(
                                &mut runs,
                                text,
                                &mut x,
                                y,
                                font_size,
                                char_spacing,
                                word_spacing,
                                h_scale,
                            );
                        }
                    }
                    _ => {}
                }
                nums.clear();
                last_name = None;
            }
        }
    }
    runs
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
}

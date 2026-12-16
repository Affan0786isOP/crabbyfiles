//! Code folding model + minimap viewport mapping.
//!
//! Fold ranges are computed lexically (honest scope, same spirit as
//! the outline): brace blocks with strings/comments skipped,
//! indentation blocks for Python/YAML-style text, Markdown heading
//! sections, and explicit `#region` / `// region` markers. This is
//! not a parser — a brace inside a raw string or a macro can still
//! fool it — but ranges are always well-nested after normalisation,
//! which is the invariant the view depends on.

use std::collections::BTreeSet;

use crate::{Document, Language};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldKind {
    Brace,
    Indent,
    Heading,
    Region,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldRange {
    /// First line of the block (stays visible when folded).
    pub start_line: usize,
    /// Last line hidden when folded (inclusive).
    pub end_line: usize,
    /// Nesting depth, 0 = outermost.
    pub level: usize,
    pub kind: FoldKind,
}

impl FoldRange {
    pub fn hidden_lines(&self) -> usize {
        self.end_line.saturating_sub(self.start_line)
    }
    pub fn contains(&self, line: usize) -> bool {
        line > self.start_line && line <= self.end_line
    }
}

/// Compute all fold ranges for a document, sorted by start line
/// (outer before inner on ties), levels assigned by nesting.
pub fn compute_folds(doc: &Document) -> Vec<FoldRange> {
    let lines: Vec<&str> = doc.text.lines().collect();
    let lang = doc.language();
    let mut raw: Vec<(usize, usize, FoldKind)> = Vec::new();
    raw.extend(brace_folds(&lines, lang));
    raw.extend(region_folds(&lines));
    if matches!(lang, Language::Python | Language::Yaml) {
        raw.extend(indent_folds(&lines));
    }
    if lang == Language::Markdown {
        raw.extend(heading_folds(&lines));
    }
    normalize(raw)
}

/// Brace blocks: a line whose net brace depth increases opens a
/// fold that closes on the line where depth returns. Strings,
/// char literals and comments are skipped (line + block comments,
/// with block state carried across lines).
fn brace_folds(lines: &[&str], lang: Language) -> Vec<(usize, usize, FoldKind)> {
    if matches!(
        lang,
        Language::Python | Language::Yaml | Language::Markdown | Language::Plain
    ) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut stack: Vec<usize> = Vec::new(); // line where depth rose
    let mut in_block_comment = false;
    for (idx, line) in lines.iter().enumerate() {
        let (opens, closes) = brace_delta(line, &mut in_block_comment);
        for _ in 0..opens {
            stack.push(idx);
        }
        for _ in 0..closes {
            if let Some(start) = stack.pop() {
                if idx > start {
                    out.push((start, idx - 1, FoldKind::Brace));
                }
            }
        }
    }
    out
}

/// (opens, closes) on one line outside strings/comments.
fn brace_delta(line: &str, in_block_comment: &mut bool) -> (usize, usize) {
    let b = line.as_bytes();
    let (mut opens, mut closes) = (0, 0);
    let mut i = 0;
    while i < b.len() {
        if *in_block_comment {
            if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                *in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => break,
            b'/' if b.get(i + 1) == Some(&b'*') => {
                *in_block_comment = true;
                i += 2;
            }
            b'#' => break, // shell/toml/python-style comment in brace langs is rare; safe
            b'"' | b'\'' | b'`' => {
                let quote = b[i];
                i += 1;
                while i < b.len() && b[i] != quote {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1; // closing quote (or past EOL)
            }
            b'{' => {
                opens += 1;
                i += 1;
            }
            b'}' => {
                closes += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    (opens, closes)
}

/// Indentation blocks: a non-blank line followed by a more-indented
/// non-blank line folds until indentation returns to its level.
fn indent_folds(lines: &[&str]) -> Vec<(usize, usize, FoldKind)> {
    let indent = |l: &str| -> Option<usize> {
        if l.trim().is_empty() {
            None
        } else {
            Some(l.len() - l.trim_start().len())
        }
    };
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(base) = indent(line) else { continue };
        // Next non-blank line must be deeper.
        let mut j = i + 1;
        while j < lines.len() && indent(lines[j]).is_none() {
            j += 1;
        }
        if j >= lines.len() || indent(lines[j]).unwrap() <= base {
            continue;
        }
        // Extend while deeper or blank; end at last deeper line.
        let mut end = j;
        let mut k = j + 1;
        while k < lines.len() {
            match indent(lines[k]) {
                Some(ind) if ind > base => end = k,
                Some(_) => break,
                None => {}
            }
            k += 1;
        }
        if end > i {
            out.push((i, end, FoldKind::Indent));
        }
    }
    out
}

/// Markdown: a heading folds until the next heading of the same or
/// higher level (or EOF).
fn heading_folds(lines: &[&str]) -> Vec<(usize, usize, FoldKind)> {
    let level = |l: &str| -> Option<usize> {
        let t = l.trim_start();
        let n = t.bytes().take_while(|&c| c == b'#').count();
        if (1..=6).contains(&n) && t[n..].starts_with(' ') {
            Some(n)
        } else {
            None
        }
    };
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(lv) = level(line) else { continue };
        let mut end = lines.len().saturating_sub(1);
        for (j, other) in lines.iter().enumerate().skip(i + 1) {
            if level(other).is_some_and(|o| o <= lv) {
                end = j - 1;
                break;
            }
        }
        // Trim trailing blank lines out of the fold body.
        while end > i && lines[end].trim().is_empty() {
            end -= 1;
        }
        if end > i {
            out.push((i, end, FoldKind::Heading));
        }
    }
    out
}

/// Explicit regions: `#region`/`// region`/`/* region */` …
/// `#endregion`/`// endregion` (VS Code spellings).
fn region_folds(lines: &[&str]) -> Vec<(usize, usize, FoldKind)> {
    let mut out = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        let body = t
            .trim_start_matches("//")
            .trim_start_matches('#')
            .trim_start_matches("/*")
            .trim();
        if body.starts_with("endregion") {
            if let Some(start) = stack.pop() {
                if i > start + 1 {
                    out.push((start, i - 1, FoldKind::Region));
                }
            }
        } else if body.starts_with("region") {
            stack.push(i);
        }
    }
    out
}

/// Dedupe same-start ranges (keep the widest), drop ranges that
/// cross (partially overlap) an earlier wider one, assign levels.
fn normalize(mut raw: Vec<(usize, usize, FoldKind)>) -> Vec<FoldRange> {
    raw.retain(|(s, e, _)| e > s);
    raw.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let mut kept: Vec<(usize, usize, FoldKind)> = Vec::new();
    for cand in raw {
        if kept.iter().any(|k| k.0 == cand.0) {
            continue; // widest for this start already kept
        }
        // Crossing (not nested, not disjoint) ranges break the
        // view's hidden-line math; the earlier/wider one wins.
        let crosses = kept.iter().any(|k| {
            (k.0 < cand.0 && cand.0 <= k.1 && cand.1 > k.1)
                || (cand.0 < k.0 && k.0 <= cand.1 && k.1 > cand.1)
        });
        if !crosses {
            kept.push(cand);
        }
    }
    kept.iter()
        .map(|&(start_line, end_line, kind)| {
            let level = kept
                .iter()
                .filter(|k| k.0 < start_line && end_line <= k.1)
                .count();
            FoldRange {
                start_line,
                end_line,
                level,
                kind,
            }
        })
        .collect()
}

/// Which folds are currently collapsed (by start line).
#[derive(Clone, Debug, Default)]
pub struct FoldState {
    collapsed: BTreeSet<usize>,
}

impl FoldState {
    pub fn new() -> FoldState {
        FoldState::default()
    }

    pub fn is_collapsed(&self, start_line: usize) -> bool {
        self.collapsed.contains(&start_line)
    }

    pub fn collapsed_count(&self) -> usize {
        self.collapsed.len()
    }

    /// Toggle the fold starting at `line` (or the innermost fold
    /// containing it). Returns the new collapsed state, if any fold
    /// was affected.
    pub fn toggle_at(&mut self, folds: &[FoldRange], line: usize) -> Option<bool> {
        let target = folds
            .iter()
            .filter(|f| f.start_line == line || f.contains(line))
            .max_by_key(|f| f.level)?;
        Some(self.toggle(target.start_line))
    }

    pub fn toggle(&mut self, start_line: usize) -> bool {
        if self.collapsed.remove(&start_line) {
            false
        } else {
            self.collapsed.insert(start_line);
            true
        }
    }

    pub fn fold_all(&mut self, folds: &[FoldRange]) {
        self.collapsed = folds.iter().map(|f| f.start_line).collect();
    }

    pub fn unfold_all(&mut self) {
        self.collapsed.clear();
    }

    /// Fold every range at `level` or deeper (Ctrl+K Ctrl+1..).
    pub fn fold_level(&mut self, folds: &[FoldRange], level: usize) {
        for f in folds.iter().filter(|f| f.level >= level) {
            self.collapsed.insert(f.start_line);
        }
    }

    /// Unfold ancestors so `line` becomes visible (go-to-line,
    /// find jump into a folded block). Returns folds opened.
    pub fn reveal(&mut self, folds: &[FoldRange], line: usize) -> usize {
        let before = self.collapsed.len();
        for f in folds.iter().filter(|f| f.contains(line)) {
            self.collapsed.remove(&f.start_line);
        }
        before - self.collapsed.len()
    }

    pub fn is_hidden(&self, folds: &[FoldRange], line: usize) -> bool {
        folds
            .iter()
            .any(|f| self.collapsed.contains(&f.start_line) && f.contains(line))
    }

    /// Lines the view should paint, in order.
    pub fn visible_lines(&self, folds: &[FoldRange], total_lines: usize) -> Vec<usize> {
        (0..total_lines)
            .filter(|&l| !self.is_hidden(folds, l))
            .collect()
    }

    /// Hidden-line count to show as the `⋯ N lines` placeholder on
    /// a collapsed fold's start line.
    pub fn placeholder(&self, folds: &[FoldRange], line: usize) -> Option<usize> {
        if !self.collapsed.contains(&line) {
            return None;
        }
        folds
            .iter()
            .find(|f| f.start_line == line)
            .map(|f| f.hidden_lines())
    }

    /// Drop collapsed entries whose fold no longer exists (after
    /// edits shifted lines). Honest limitation: folds are keyed by
    /// line number, so an edit above a fold can move the collapse
    /// to a neighbouring block; pruning keeps it from hiding lines
    /// that have no fold at all.
    pub fn prune(&mut self, folds: &[FoldRange]) {
        let starts: BTreeSet<usize> = folds.iter().map(|f| f.start_line).collect();
        self.collapsed.retain(|s| starts.contains(s));
    }
}

// ------------------------------------------------------------------
// Minimap viewport mapping (pure fractions; the view scales them)
// ------------------------------------------------------------------

/// (top, height) of the minimap viewport box as fractions of the
/// strip height, for `visible` lines starting at `first` of
/// `total`. Height is floored so the box stays grabbable.
pub fn minimap_viewport(total: usize, first: usize, visible: usize) -> (f32, f32) {
    if total == 0 {
        return (0.0, 1.0);
    }
    let h = (visible as f32 / total as f32).clamp(0.02, 1.0);
    let max_first = total.saturating_sub(visible).max(1) as f32;
    let top = (1.0 - h) * (first as f32 / max_first).min(1.0);
    (top, h)
}

/// Line a minimap click/drag at vertical fraction `frac` (0..=1)
/// should centre on.
pub fn minimap_line_at(frac: f32, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    ((frac.clamp(0.0, 1.0) * total as f32) as usize).min(total - 1)
}

/// First scroll line so `line` sits centred in a `visible`-row view.
pub fn scroll_to_centre(line: usize, total: usize, visible: usize) -> usize {
    let half = visible / 2;
    line.saturating_sub(half)
        .min(total.saturating_sub(visible.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn doc(path: &str, text: &str) -> Document {
        Document::from_path(PathBuf::from(path), text.to_string())
    }

    #[test]
    fn brace_folds_nest_and_skip_strings_comments() {
        let d = doc(
            "a.rs",
            "fn main() {\n    let s = \"}\";\n    if x { // {\n        go();\n    }\n}\n",
        );
        let folds = compute_folds(&d);
        assert_eq!(folds.len(), 2);
        assert_eq!(
            (folds[0].start_line, folds[0].end_line, folds[0].level),
            (0, 4, 0)
        );
        assert_eq!(
            (folds[1].start_line, folds[1].end_line, folds[1].level),
            (2, 3, 1)
        );
    }

    #[test]
    fn block_comment_braces_ignored() {
        let d = doc("a.rs", "fn f() {\n/* } \n } */\n    x();\n}\n");
        let folds = compute_folds(&d);
        assert_eq!(folds.len(), 1);
        assert_eq!(folds[0].end_line, 3);
    }

    #[test]
    fn python_indent_folds() {
        let d = doc(
            "a.py",
            "def f():\n    if x:\n        return 1\n    return 0\n\ndef g():\n    pass\n",
        );
        let folds = compute_folds(&d);
        assert!(folds.iter().any(|f| f.start_line == 0 && f.end_line == 3));
        assert!(folds.iter().any(|f| f.start_line == 1 && f.end_line == 2));
        assert!(folds.iter().any(|f| f.start_line == 5 && f.end_line == 6));
    }

    #[test]
    fn markdown_heading_folds() {
        let d = doc(
            "a.md",
            "# Title\nintro\n## Part\nbody\nmore\n## Next\ntail\n",
        );
        let folds = compute_folds(&d);
        let title = folds.iter().find(|f| f.start_line == 0).unwrap();
        assert_eq!(title.end_line, 6);
        let part = folds.iter().find(|f| f.start_line == 2).unwrap();
        assert_eq!(part.end_line, 4);
        assert_eq!(part.level, 1);
    }

    #[test]
    fn region_folds() {
        let d = doc(
            "a.rs",
            "// region setup\nlet a = 1;\nlet b = 2;\n// endregion\n",
        );
        let folds = compute_folds(&d);
        assert!(folds
            .iter()
            .any(|f| f.kind == FoldKind::Region && f.start_line == 0 && f.end_line == 2));
    }

    #[test]
    fn fold_state_visibility_and_reveal() {
        let d = doc("a.rs", "fn f() {\n    a();\n    b();\n}\nfn g() {}\n");
        let folds = compute_folds(&d);
        let mut st = FoldState::new();
        assert_eq!(st.toggle_at(&folds, 0), Some(true));
        assert_eq!(st.visible_lines(&folds, 5), vec![0, 3, 4]);
        assert_eq!(st.placeholder(&folds, 0), Some(2));
        assert!(st.is_hidden(&folds, 2));
        // Reveal opens ancestors of a hidden line.
        assert_eq!(st.reveal(&folds, 2), 1);
        assert_eq!(st.visible_lines(&folds, 5), vec![0, 1, 2, 3, 4]);
        st.fold_all(&folds);
        assert_eq!(st.collapsed_count(), folds.len());
        st.unfold_all();
        assert_eq!(st.collapsed_count(), 0);
        // Prune drops stale starts.
        st.toggle(99);
        st.prune(&folds);
        assert_eq!(st.collapsed_count(), 0);
    }

    #[test]
    fn minimap_mapping() {
        let (top, h) = minimap_viewport(1000, 0, 50);
        assert_eq!(top, 0.0);
        assert!((h - 0.05).abs() < 0.001);
        let (top, _) = minimap_viewport(1000, 950, 50);
        assert!((top - 0.95).abs() < 0.001);
        assert_eq!(minimap_line_at(0.0, 100), 0);
        assert_eq!(minimap_line_at(0.5, 100), 50);
        assert_eq!(minimap_line_at(1.0, 100), 99);
        assert_eq!(scroll_to_centre(500, 1000, 50), 475);
        assert_eq!(scroll_to_centre(999, 1000, 50), 950);
        assert_eq!(scroll_to_centre(0, 10, 50), 0);
    }
}

//! Text search over extracted page text: find all, next/prev
//! with wrap-around, case and whole-word options, snippets for
//! the results list, and on-page match rectangles derived
//! from the positioned extraction runs (`match_rects`).
//! Rectangles use glyph-weighted spans scaled to each run's
//! measured width (approximate to a glyph on proportional
//! fonts); phrases split across adjacent same-line runs get
//! one rectangle per run portion.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            case_sensitive: false,
            whole_word: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub page: usize,
    /// Char offset of the match within the page text.
    pub offset: usize,
    /// Match length in chars.
    pub len: usize,
    /// Context snippet with the match kept verbatim.
    pub snippet: String,
}

#[derive(Clone, Debug, Default)]
pub struct SearchSession {
    pub query: String,
    pub options: SearchOptions,
    pub hits: Vec<SearchHit>,
    /// Index into `hits` of the current match.
    pub current: Option<usize>,
}

impl SearchSession {
    pub fn run(&mut self, page_texts: &[String], query: &str, options: SearchOptions) {
        self.query = query.to_string();
        self.options = options;
        self.hits = find_all(page_texts, query, options);
        self.current = if self.hits.is_empty() { None } else { Some(0) };
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.hits.clear();
        self.current = None;
    }

    pub fn current_hit(&self) -> Option<&SearchHit> {
        self.current.and_then(|i| self.hits.get(i))
    }

    /// Advance to the next hit (wraps). Returns the hit.
    pub fn next(&mut self) -> Option<&SearchHit> {
        if self.hits.is_empty() {
            return None;
        }
        let i = match self.current {
            Some(i) => (i + 1) % self.hits.len(),
            None => 0,
        };
        self.current = Some(i);
        self.hits.get(i)
    }

    pub fn prev(&mut self) -> Option<&SearchHit> {
        if self.hits.is_empty() {
            return None;
        }
        let i = match self.current {
            Some(0) | None => self.hits.len() - 1,
            Some(i) => i - 1,
        };
        self.current = Some(i);
        self.hits.get(i)
    }

    /// "3 of 17" / "No results" status text.
    pub fn status_label(&self) -> String {
        if self.query.trim().is_empty() {
            String::new()
        } else if self.hits.is_empty() {
            "No results".into()
        } else {
            format!(
                "{} of {}",
                self.current.map(|i| i + 1).unwrap_or(0),
                self.hits.len()
            )
        }
    }
}

pub fn find_all(page_texts: &[String], query: &str, options: SearchOptions) -> Vec<SearchHit> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = normalize(query, options).chars().collect();
    let mut hits = Vec::new();
    for (page, text) in page_texts.iter().enumerate() {
        let hay: Vec<char> = normalize(text, options).chars().collect();
        let orig: Vec<char> = text.chars().collect();
        if needle.len() > hay.len() {
            continue;
        }
        let mut i = 0;
        while i + needle.len() <= hay.len() {
            if hay[i..i + needle.len()] == needle[..] {
                if !options.whole_word || is_whole_word(&hay, i, needle.len()) {
                    hits.push(SearchHit {
                        page,
                        offset: i,
                        len: needle.len(),
                        snippet: snippet(&orig, i, needle.len()),
                    });
                    i += needle.len().max(1);
                    continue;
                }
            }
            i += 1;
        }
    }
    hits
}

/// On-page rectangle for one search match, in page points
/// with a top-left origin (the annotation-rect convention).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MatchRect {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Match rectangles for `query` over positioned extraction
/// runs. `page_heights[i]` flips run baselines (PDF
/// bottom-left origin) to top-left page coordinates; pages
/// without a height are skipped. Matching mirrors
/// `find_all` (trimmed query, case/whole-word options) but
/// is per-run: a phrase split across runs is a hit in
/// `find_all` yet has no rectangle here.

fn char_weight(c: char) -> f32 {
    match c {
        ' ' => 0.55,
        'i' | 'l' | 'j' | '|' | '.' | ',' | ':' | ';' | '\'' | '!' => 0.45,
        'm' | 'w' | 'M' | 'W' | '@' | '%' => 1.45,
        c if c.is_uppercase() => 1.15,
        c if (c as u32) > 0x2e7f => 1.6,
        _ => 1.0,
    }
}
/// Weighted x offset/width of chars [start,start+len) in a run,
/// scaled so weights sum to the run's measured width. Closer
/// than uniform char width on proportional fonts.
fn weighted_span(text: &[char], run_w: f32, start: usize, len: usize) -> (f32, f32) {
    let total: f32 = text.iter().map(|&c| char_weight(c)).sum();
    if total <= 0.0 {
        return (0.0, 0.0);
    }
    let unit = run_w / total;
    let x: f32 = text[..start].iter().map(|&c| char_weight(c)).sum::<f32>() * unit;
    let w: f32 = text[start..start + len]
        .iter()
        .map(|&c| char_weight(c))
        .sum::<f32>()
        * unit;
    (x, w)
}

pub fn match_rects(
    page_runs: &[Vec<crate::extract::TextRun>],
    page_heights: &[f32],
    query: &str,
    options: SearchOptions,
) -> Vec<MatchRect> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = normalize(query, options).chars().collect();
    let mut out = Vec::new();
    for (page, runs) in page_runs.iter().enumerate() {
        let Some(&page_h) = page_heights.get(page) else {
            continue;
        };
        if !page_h.is_finite() {
            continue;
        }
        // Group adjacent same-line runs so phrases split across
        // runs still get rectangles (one per run portion).
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (idx, run) in runs.iter().enumerate() {
            let join = groups
                .last()
                .and_then(|g: &Vec<usize>| g.last())
                .map(|&prev| {
                    let p = &runs[prev];
                    (p.y - run.y).abs() < 1.0
                        && run.x >= p.x + p.width - 1.0
                        && run.x - (p.x + p.width) < run.font_size.max(1.0) * 2.0
                })
                .unwrap_or(false);
            if join {
                groups.last_mut().unwrap().push(idx);
            } else {
                groups.push(vec![idx]);
            }
        }
        for group in groups {
            // Concatenated text + per-char (run, local index) map.
            let mut text: Vec<char> = Vec::new();
            let mut map: Vec<(usize, usize)> = Vec::new();
            for (gi, &ri) in group.iter().enumerate() {
                let run = &runs[ri];
                if gi > 0 {
                    let prev = &runs[group[gi - 1]];
                    let gap = run.x - (prev.x + prev.width);
                    if gap > run.font_size * 0.2
                        && text.last().map(|c| !c.is_whitespace()).unwrap_or(false)
                        && !run.text.starts_with(char::is_whitespace)
                    {
                        text.push(' ');
                        map.push((group[gi - 1], prev.text.chars().count()));
                    }
                }
                for (li, c) in run.text.chars().enumerate() {
                    text.push(c);
                    map.push((ri, li));
                }
            }
            let hay: Vec<char> = normalize(&text.iter().collect::<String>(), options)
                .chars()
                .collect();
            if needle.len() > hay.len() || hay.len() != text.len() {
                continue;
            }
            let mut i = 0;
            while i + needle.len() <= hay.len() {
                if hay[i..i + needle.len()] == needle[..]
                    && (!options.whole_word || is_whole_word(&hay, i, needle.len()))
                {
                    // Emit one rect per contiguous run portion.
                    let mut j = i;
                    while j < i + needle.len() {
                        let (ri, li) = map[j];
                        let mut k = j;
                        while k < i + needle.len() && map[k].0 == ri {
                            k += 1;
                        }
                        let run = &runs[ri];
                        if ![run.x, run.y, run.width, run.font_size]
                            .iter()
                            .all(|v| v.is_finite())
                        {
                            j = k;
                            continue;
                        }
                        let run_chars: Vec<char> = run.text.chars().collect();
                        let run_w = if run.width > 0.0 {
                            run.width
                        } else {
                            run.font_size * 0.5 * run_chars.len() as f32
                        };
                        let local_len = (k - j).min(run_chars.len().saturating_sub(li));
                        if local_len > 0 {
                            let (dx, w) = weighted_span(&run_chars, run_w, li, local_len);
                            out.push(MatchRect {
                                page,
                                x: run.x + dx,
                                y: page_h - run.y - run.font_size * 0.85,
                                w,
                                h: run.font_size * 1.15,
                            });
                        }
                        j = k;
                    }
                    i += needle.len().max(1);
                    continue;
                }
                i += 1;
            }
        }
    }
    out
}

fn normalize(s: &str, options: SearchOptions) -> String {
    // Collapse whitespace runs to one space so phrases match
    // across extracted line breaks; keep length changes in mind:
    // offsets are into the normalized text, snippets are built
    // from the same-length approximation of the original. To
    // keep offsets exact we only lowercase here and let callers
    // search single-line queries; newline in haystack simply
    // will not match a space in the needle.
    if options.case_sensitive {
        s.to_string()
    } else {
        s.to_lowercase()
    }
}

fn is_whole_word(hay: &[char], start: usize, len: usize) -> bool {
    let before_ok = start == 0 || !hay[start - 1].is_alphanumeric();
    let after = start + len;
    let after_ok = after >= hay.len() || !hay[after].is_alphanumeric();
    before_ok && after_ok
}

fn snippet(orig: &[char], start: usize, len: usize) -> String {
    const CONTEXT: usize = 28;
    let from = start.saturating_sub(CONTEXT).min(orig.len());
    let to = (start + len + CONTEXT).min(orig.len());
    let mut s = String::new();
    if from > 0 {
        s.push_str("...");
    }
    for ch in &orig[from..to] {
        s.push(if *ch == '\n' { ' ' } else { *ch });
    }
    if to < orig.len() {
        s.push_str("...");
    }
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages() -> Vec<String> {
        vec![
            "Crabby PDF reader. Crabby suite.".into(),
            "Search the crabby way, crabbyfiles included.".into(),
        ]
    }

    #[test]
    fn find_all_case_insensitive() {
        let hits = find_all(&pages(), "crabby", SearchOptions::default());
        // Page 1: 2, page 2: "crabby" + inside "crabbyfiles" = 2.
        assert_eq!(hits.len(), 4);
        assert_eq!(hits[0].page, 0);
        assert_eq!(hits[2].page, 1);
        assert!(hits[0].snippet.contains("Crabby PDF"));
    }

    #[test]
    fn whole_word_and_case() {
        let hits = find_all(
            &pages(),
            "crabby",
            SearchOptions {
                case_sensitive: false,
                whole_word: true,
            },
        );
        assert_eq!(hits.len(), 3);
        let hits = find_all(
            &pages(),
            "Crabby",
            SearchOptions {
                case_sensitive: true,
                whole_word: false,
            },
        );
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn session_wraps() {
        let mut s = SearchSession::default();
        s.run(&pages(), "crabby", SearchOptions::default());
        assert_eq!(s.status_label(), "1 of 4");
        assert_eq!(s.next().unwrap().page, 0);
        s.next();
        s.next();
        assert_eq!(s.status_label(), "4 of 4");
        s.next(); // wraps
        assert_eq!(s.status_label(), "1 of 4");
        s.prev(); // wraps back
        assert_eq!(s.status_label(), "4 of 4");
        s.run(&pages(), "zebra", SearchOptions::default());
        assert_eq!(s.status_label(), "No results");
        assert!(s.next().is_none());
    }

    #[test]
    fn match_rects_from_runs() {
        use crate::extract::TextRun;
        let runs = vec![vec![
            TextRun {
                text: "Crabby PDF crabby".into(),
                x: 72.0,
                y: 700.0,
                font_size: 12.0,
                width: 170.0,
            },
            TextRun {
                text: "nothing here".into(),
                x: 72.0,
                y: 680.0,
                font_size: 12.0,
                width: 120.0,
            },
        ]];
        let rects = match_rects(&runs, &[792.0], "crabby", SearchOptions::default());
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].page, 0);
        assert!((rects[0].x - 72.0).abs() < 0.01);
        assert!((rects[0].y - (792.0 - 700.0 - 10.2)).abs() < 0.01);
        assert!(rects[1].x > rects[0].x + rects[0].w);
        // Whole-word drops the crabbyfiles-style partial.
        let runs2 = vec![vec![TextRun {
            text: "crabbyfiles".into(),
            x: 0.0,
            y: 700.0,
            font_size: 10.0,
            width: 110.0,
        }]];
        assert!(match_rects(
            &runs2,
            &[792.0],
            "crabby",
            SearchOptions {
                case_sensitive: false,
                whole_word: true
            }
        )
        .is_empty());
        // No page height: skipped, never guessed.
        assert!(match_rects(&runs, &[], "crabby", SearchOptions::default()).is_empty());
    }

    #[test]
    fn empty_query_no_hits() {
        assert!(find_all(&pages(), "  ", SearchOptions::default()).is_empty());
    }

    #[test]
    fn match_rects_across_runs_weighted() {
        let runs = vec![vec![
            crate::extract::TextRun {
                text: "hello ".into(),
                x: 10.0,
                y: 700.0,
                width: 30.0,
                font_size: 10.0,
            },
            crate::extract::TextRun {
                text: "world".into(),
                x: 42.0,
                y: 700.0,
                width: 28.0,
                font_size: 10.0,
            },
        ]];
        let rects = match_rects(&runs, &[792.0], "hello world", SearchOptions::default());
        assert_eq!(rects.len(), 2, "{rects:?}");
        assert!((rects[1].x - 42.0).abs() < 0.01);
        // Weighted: 'i' narrower than 'm' at same run width.
        let runs2 = vec![vec![crate::extract::TextRun {
            text: "im".into(),
            x: 0.0,
            y: 700.0,
            width: 20.0,
            font_size: 10.0,
        }]];
        let r = match_rects(&runs2, &[792.0], "i", SearchOptions::default());
        assert!(r[0].w < 10.0, "{r:?}");
    }

    #[test]
    fn match_rects_skip_non_finite_geometry() {
        let runs = vec![vec![crate::extract::TextRun {
            text: "hello".into(),
            x: f32::NAN,
            y: 700.0,
            width: 30.0,
            font_size: 10.0,
        }]];
        assert!(match_rects(&runs, &[792.0], "hello", SearchOptions::default()).is_empty());
        let runs = vec![vec![crate::extract::TextRun {
            text: "hello".into(),
            x: 10.0,
            y: 700.0,
            width: f32::INFINITY,
            font_size: 10.0,
        }]];
        assert!(match_rects(&runs, &[f32::NAN], "hello", SearchOptions::default()).is_empty());
    }
}

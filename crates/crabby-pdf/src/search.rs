//! Text search over extracted page text: find all, next/prev
//! with wrap-around, case and whole-word options, snippets for
//! the results list. Positions are char offsets within the
//! extracted page text (the render crate does not expose glyph
//! positions, so on-page match rectangles are honestly out of
//! scope for P1; navigation jumps to the match's page).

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
    fn empty_query_no_hits() {
        assert!(find_all(&pages(), "  ", SearchOptions::default()).is_empty());
    }
}

//! Find-in-scrollback: pure matching over the tab's text lines
//! (oldest scrollback line first, live screen last), so it is
//! unit-tested without a PTY or a window.
//!
//! Matching is *smart-case* (like Windows Terminal / VS Code):
//! an all-lowercase query matches case-insensitively, any
//! uppercase letter makes it case-sensitive. Columns are cell
//! (char) indices, matching the grid the UI paints. Matches do
//! not overlap: `aa` in `aaa` is one match, then scanning
//! resumes after it.

/// One match: absolute line (0 = oldest scrollback line),
/// starting cell column, and length in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub line: usize,
    pub col: usize,
    pub len: usize,
}

fn fold(c: char, sensitive: bool) -> Vec<char> {
    if sensitive {
        vec![c]
    } else {
        c.to_lowercase().collect()
    }
}

/// All non-overlapping matches of `query` in `lines`.
/// Empty / whitespace-only queries match nothing (a find bar
/// full of spaces would otherwise highlight the whole grid).
pub fn find_matches(lines: &[String], query: &str) -> Vec<SearchMatch> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let sensitive = query.chars().any(|c| c.is_uppercase());
    let needle: Vec<char> = query.chars().flat_map(|c| fold(c, sensitive)).collect();
    let qlen = query.chars().count();
    let mut out = Vec::new();
    for (line_idx, line) in lines.iter().enumerate() {
        // Folded char stream plus, for each folded char, the cell
        // column it came from (lowercasing can expand a char).
        let mut hay: Vec<char> = Vec::new();
        let mut cols: Vec<usize> = Vec::new();
        for (col, c) in line.chars().enumerate() {
            for f in fold(c, sensitive) {
                hay.push(f);
                cols.push(col);
            }
        }
        let mut i = 0usize;
        while i + needle.len() <= hay.len() {
            if hay[i..i + needle.len()] == needle[..] {
                out.push(SearchMatch {
                    line: line_idx,
                    col: cols[i],
                    len: qlen,
                });
                // Resume after this match's cells, not after the
                // folded needle, so expansions cannot re-match
                // inside the same cells.
                let end_col = cols[i] + qlen;
                while i < hay.len() && cols[i] < end_col {
                    i += 1;
                }
            } else {
                i += 1;
            }
        }
    }
    out
}

/// Index of the next/previous match from `current`, wrapping.
/// With no current match, forward starts at the first match and
/// backward at the last.
pub fn step(matches: &[SearchMatch], current: Option<usize>, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => matches.len() - 1,
        (Some(i), true) => (i + 1) % matches.len(),
        (Some(i), false) => (i + matches.len() - 1) % matches.len(),
    })
}

/// First match at or after absolute line `line` (used to land on
/// the match nearest the live screen when find opens), wrapping
/// to the first match when none is at/after it.
pub fn first_at_or_after(matches: &[SearchMatch], line: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.iter().position(|m| m.line >= line).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn smart_case() {
        let l = lines(&["Crabby crab CRABBY", "nothing here"]);
        // Lowercase query: case-insensitive, all three.
        let m = find_matches(&l, "crabby");
        assert_eq!(m.len(), 2);
        assert_eq!(
            m[0],
            SearchMatch {
                line: 0,
                col: 0,
                len: 6
            }
        );
        assert_eq!(m[1].col, 12);
        // Uppercase in query: sensitive.
        assert_eq!(find_matches(&l, "Crabby").len(), 1);
        assert_eq!(find_matches(&l, "CRABBY").len(), 1);
        assert!(find_matches(&l, "Crab").iter().all(|m| m.col == 0));
    }

    #[test]
    fn non_overlapping_and_empty() {
        let l = lines(&["aaaa", "  "]);
        assert_eq!(find_matches(&l, "aa").len(), 2);
        assert!(find_matches(&l, "").is_empty());
        assert!(find_matches(&l, "   ").is_empty());
        assert!(find_matches(&l, "zz").is_empty());
        assert!(find_matches(&[], "aa").is_empty());
    }

    #[test]
    fn unicode_columns_are_cells() {
        let l = lines(&["aé🦀 crabby"]);
        let m = find_matches(&l, "crabby");
        assert_eq!(
            m,
            vec![SearchMatch {
                line: 0,
                col: 4,
                len: 6
            }]
        );
        // Case folding that expands (İ -> i̇) must not panic or
        // misplace the following match.
        let l2 = lines(&["İstanbul crabby"]);
        assert_eq!(find_matches(&l2, "crabby")[0].col, 9);
    }

    #[test]
    fn stepping_wraps() {
        let m = find_matches(&lines(&["x x x"]), "x");
        assert_eq!(m.len(), 3);
        assert_eq!(step(&m, None, true), Some(0));
        assert_eq!(step(&m, None, false), Some(2));
        assert_eq!(step(&m, Some(2), true), Some(0));
        assert_eq!(step(&m, Some(0), false), Some(2));
        assert_eq!(step(&[], None, true), None);
        assert_eq!(first_at_or_after(&m, 0), Some(0));
        assert_eq!(first_at_or_after(&m, 99), Some(0));
    }
}

//! Line breaking: greedy word wrap with hyphenation fallback.
//!
//! Measurement is injected (`Fn(&str) -> f32`) so this works with any font
//! metrics. Explicit newlines are honored; runs of spaces collapse at line
//! starts. Words longer than a line are split at hyphenation points when
//! possible, else hard-split at grapheme boundaries.

use crate::segment::grapheme_boundaries;

fn is_vowel(c: char) -> bool {
    matches!(
        c.to_ascii_lowercase(),
        'a' | 'e'
            | 'i'
            | 'o'
            | 'u'
            | 'y'
            | 'à'
            | 'á'
            | 'â'
            | 'ä'
            | 'è'
            | 'é'
            | 'ê'
            | 'ë'
            | 'ì'
            | 'í'
            | 'î'
            | 'ï'
            | 'ò'
            | 'ó'
            | 'ô'
            | 'ö'
            | 'ù'
            | 'ú'
            | 'û'
            | 'ü'
    )
}

/// Candidate hyphenation points (byte indices) inside a word, using a
/// simple syllable heuristic: break before a consonant that follows a
/// vowel (V-CV), keeping at least 2 chars on each side, and never inside
/// common digraphs (ch, sh, th, ph, ck, ng, qu).
pub fn hyphenation_points(word: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = word.char_indices().collect();
    let mut points = Vec::new();
    if chars.len() < 5 {
        return points;
    }
    let digraph = |a: char, b: char| {
        matches!(
            (a.to_ascii_lowercase(), b.to_ascii_lowercase()),
            ('c', 'h')
                | ('s', 'h')
                | ('t', 'h')
                | ('p', 'h')
                | ('c', 'k')
                | ('n', 'g')
                | ('q', 'u')
        )
    };
    for i in 2..chars.len() - 2 {
        let (byte, c) = chars[i];
        let prev = chars[i - 1].1;
        let next = chars[i + 1].1;
        // V-CV pattern: prev is vowel, c consonant, next vowel.
        if is_vowel(prev)
            && c.is_alphabetic()
            && !is_vowel(c)
            && is_vowel(next)
            && !digraph(c, next)
        {
            points.push(byte);
        }
    }
    points
}

/// Split `text` into lines fitting `max_width` under `measure`.
/// Returns lines without trailing spaces; empty input yields one empty line.
pub fn break_lines<F: Fn(&str) -> f32>(text: &str, max_width: f32, measure: F) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        break_paragraph(paragraph, max_width, &measure, &mut lines);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn break_paragraph<F: Fn(&str) -> f32>(
    paragraph: &str,
    max_width: f32,
    measure: &F,
    lines: &mut Vec<String>,
) {
    let words: Vec<&str> = paragraph.split_whitespace().collect();
    if words.is_empty() {
        lines.push(String::new());
        return;
    }
    let mut current = String::new();
    for word in words {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if measure(&candidate) <= max_width {
            current = candidate;
            continue;
        }
        // Word doesn't fit on the current line. Try hyphenating it into
        // the remaining space first.
        if !current.is_empty() {
            if let Some((head, tail)) = split_word_to_fit(word, &current, max_width, measure) {
                lines.push(format!("{current} {head}-"));
                current = tail;
                // Tail may still be too long for a fresh line.
                current = push_oversized(current, max_width, measure, lines);
                continue;
            }
            lines.push(std::mem::take(&mut current));
        }
        // Fresh line: word alone may still overflow.
        current = push_oversized(word.to_string(), max_width, measure, lines);
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
}

/// While `word` alone exceeds the line width, emit hyphenated/hard-split
/// chunks; return the remainder that fits.
fn push_oversized<F: Fn(&str) -> f32>(
    mut word: String,
    max_width: f32,
    measure: &F,
    lines: &mut Vec<String>,
) -> String {
    while measure(&word) > max_width {
        match split_word_to_fit(&word, "", max_width, measure) {
            Some((head, tail)) => {
                lines.push(format!("{head}-"));
                word = tail;
            }
            None => {
                // Hard split at the last grapheme boundary that fits.
                let bounds = grapheme_boundaries(&word);
                let mut cut = 0;
                for &b in bounds.iter().skip(1) {
                    if measure(&word[..b]) <= max_width {
                        cut = b;
                    } else {
                        break;
                    }
                }
                if cut == 0 {
                    // Even one grapheme overflows; emit it to make progress.
                    cut = bounds.get(1).copied().unwrap_or(word.len());
                }
                let tail = word.split_off(cut);
                lines.push(word);
                word = tail;
            }
        }
    }
    word
}

/// Find the longest hyphenation split of `word` such that
/// `prefix + " " + head + "-"` fits. Returns (head, tail).
fn split_word_to_fit<F: Fn(&str) -> f32>(
    word: &str,
    prefix: &str,
    max_width: f32,
    measure: &F,
) -> Option<(String, String)> {
    let mut best = None;
    for point in hyphenation_points(word) {
        let (head, tail) = word.split_at(point);
        let line = if prefix.is_empty() {
            format!("{head}-")
        } else {
            format!("{prefix} {head}-")
        };
        if measure(&line) <= max_width {
            best = Some((head.to_string(), tail.to_string()));
        } else {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(s: &str) -> f32 {
        s.chars().count() as f32
    }

    #[test]
    fn greedy_wrap() {
        let lines = break_lines("the quick brown fox jumps over", 10.0, mono);
        assert_eq!(lines, vec!["the quick", "brown fox", "jumps over"]);
        for line in &lines {
            assert!(mono(line) <= 10.0);
        }
    }

    #[test]
    fn explicit_newlines_and_empty() {
        assert_eq!(break_lines("a b\nc", 10.0, mono), vec!["a b", "c"]);
        assert_eq!(break_lines("", 10.0, mono), vec![""]);
        assert_eq!(break_lines("one", 10.0, mono), vec!["one"]);
    }

    #[test]
    fn hyphenation_points_found() {
        let points = hyphenation_points("hyphenation");
        assert!(!points.is_empty(), "expected points in 'hyphenation'");
        for p in &points {
            assert!(*p >= 2 && *p <= "hyphenation".len() - 2);
        }
        assert!(hyphenation_points("cat").is_empty());
        // No break inside "th".
        let word = "other";
        for p in hyphenation_points(word) {
            assert_ne!(&word[p..p + 1], "h");
        }
    }

    #[test]
    fn long_word_hyphenates() {
        let lines = break_lines("a hyphenation example", 9.0, mono);
        assert!(lines.iter().any(|l| l.ends_with('-')), "lines: {lines:?}");
        for line in &lines {
            assert!(mono(line) <= 9.0, "line too wide: {line:?}");
        }
        // Reassembling (dropping hyphen+newline) recovers the words.
        let joined = lines.join(" ").replace("- ", "");
        assert_eq!(joined, "a hyphenation example");
    }

    #[test]
    fn oversized_word_hard_splits() {
        let lines = break_lines("abcdefghijklmnop", 5.0, mono);
        assert_eq!(lines.concat(), "abcdefghijklmnop");
        for line in &lines {
            assert!(mono(line) <= 5.0);
        }
    }
}

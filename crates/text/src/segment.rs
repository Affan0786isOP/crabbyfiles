//! Grapheme-cluster and word-boundary segmentation (std only).
//!
//! A basic subset of UAX #29 covering the cases that matter for editing
//! file names and UI text: combining marks, variation selectors, emoji
//! skin-tone modifiers, ZWJ sequences, regional-indicator flag pairs,
//! keycap sequences, tag characters, CRLF, and Hangul Jamo sequences.
//! Full Indic conjunct / extended-pictographic rules belong to the later
//! shaping layer.

/// True for combining marks (general categories Mn, Me, and spacing marks
/// Mc in the ranges below), variation selectors, and similar extenders.
pub fn is_combining_mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F   // Combining Diacritical Marks
        | 0x0483..=0x0489
        | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C7
        | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E // Thai marks
        | 0x1AB0..=0x1AFF // Combining Diacritical Marks Extended
        | 0x1DC0..=0x1DFF // Combining Diacritical Marks Supplement
        | 0x20D0..=0x20F0 // Combining Marks for Symbols (incl. keycap 20E3)
        | 0x3099..=0x309A // combining kana
        | 0xFE00..=0xFE0F // Variation Selectors
        | 0xFE20..=0xFE2F // Combining Half Marks
        | 0x1F3FB..=0x1F3FF // Emoji skin-tone modifiers
        | 0xE0020..=0xE007F // Tag characters
        | 0xE0100..=0xE01EF // Variation Selectors Supplement
    ) || is_indic_mark(c)
}

/// Common Indic vowel signs / virama etc. (spacing and non-spacing marks in
/// the main Indic blocks). Approximation: the mark subranges of Devanagari
/// through Malayalam.
fn is_indic_mark(c: char) -> bool {
    matches!(c as u32,
        0x0900..=0x0902 | 0x093A | 0x093C | 0x0941..=0x0948 | 0x094D
        | 0x0951..=0x0957 | 0x0962..=0x0963
        | 0x0981 | 0x09BC | 0x09C1..=0x09C4 | 0x09CD | 0x09E2..=0x09E3
        | 0x0A01..=0x0A02 | 0x0A3C | 0x0A41..=0x0A42 | 0x0A47..=0x0A48
        | 0x0A4B..=0x0A4D | 0x0A51 | 0x0A70..=0x0A71 | 0x0A75
        | 0x0A81..=0x0A82 | 0x0ABC | 0x0AC1..=0x0AC5 | 0x0AC7..=0x0AC8
        | 0x0ACD | 0x0AE2..=0x0AE3
        | 0x0B01 | 0x0B3C | 0x0B3F | 0x0B41..=0x0B44 | 0x0B4D | 0x0B56
        | 0x0B62..=0x0B63 | 0x0B82 | 0x0BC0 | 0x0BCD
        | 0x0C3E..=0x0C40 | 0x0C46..=0x0C48 | 0x0C4A..=0x0C4D
        | 0x0C55..=0x0C56 | 0x0C62..=0x0C63
        | 0x0C81 | 0x0CBC | 0x0CBF | 0x0CC6 | 0x0CCC..=0x0CCD
        | 0x0CE2..=0x0CE3
        | 0x0D01 | 0x0D41..=0x0D44 | 0x0D4D | 0x0D62..=0x0D63
    )
}

fn is_regional_indicator(c: char) -> bool {
    matches!(c as u32, 0x1F1E6..=0x1F1FF)
}

fn is_zwj(c: char) -> bool {
    c == '\u{200D}'
}

/// Hangul Jamo classes for GB6–GB8 (L, V, T, LV, LVT).
#[derive(PartialEq, Clone, Copy)]
enum Jamo {
    L,
    V,
    T,
    Lv,
    Lvt,
    Other,
}

fn jamo_class(c: char) -> Jamo {
    match c as u32 {
        0x1100..=0x115F | 0xA960..=0xA97C => Jamo::L,
        0x1160..=0x11FF if (c as u32) <= 0x11A7 => Jamo::V,
        0x11A8..=0x11FF | 0xD7FB..=0xD7FF => Jamo::T,
        0xD7B0..=0xD7C6 => Jamo::V,
        0xAC00..=0xD7A3 => {
            if (c as u32 - 0xAC00) % 28 == 0 {
                Jamo::Lv
            } else {
                Jamo::Lvt
            }
        }
        _ => Jamo::Other,
    }
}

/// Byte offsets of grapheme-cluster boundaries in `s`, including 0 and
/// `s.len()`.
pub fn grapheme_boundaries(s: &str) -> Vec<usize> {
    let mut bounds = vec![0];
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut ri_run = 0usize; // consecutive regional indicators ending at prev
    for i in 1..chars.len() {
        let (byte, c) = chars[i];
        let prev = chars[i - 1].1;
        if is_regional_indicator(prev) {
            ri_run += 1;
        } else {
            ri_run = 0;
        }
        let break_here = if prev == '\r' && c == '\n' {
            false // GB3: CRLF stays together
        } else if is_combining_mark(c) || is_zwj(c) {
            false // GB9: never break before extenders or ZWJ
        } else if is_zwj(prev) {
            false // GB11 (basic): ZWJ joins the following character
        } else if is_regional_indicator(prev) && is_regional_indicator(c) {
            ri_run % 2 == 0 // GB12/13: flags are RI pairs
        } else {
            // GB6–GB8: Hangul Jamo sequences.
            !matches!(
                (jamo_class(prev), jamo_class(c)),
                (Jamo::L, Jamo::L | Jamo::V | Jamo::Lv | Jamo::Lvt)
                    | (Jamo::Lv | Jamo::V, Jamo::V | Jamo::T)
                    | (Jamo::Lvt | Jamo::T, Jamo::T)
            )
        };
        if break_here {
            bounds.push(byte);
        }
    }
    if !s.is_empty() {
        bounds.push(s.len());
    }
    bounds
}

/// Split `s` into grapheme clusters (user-perceived characters).
pub fn graphemes(s: &str) -> Vec<&str> {
    grapheme_boundaries(s)
        .windows(2)
        .map(|w| &s[w[0]..w[1]])
        .collect()
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte offsets of word boundaries: transitions between word characters
/// (alphanumeric + `_`, including attached combining marks) and everything
/// else. Includes 0 and `s.len()` for non-empty input. An apostrophe
/// between word characters does not split (`don't` is one word).
pub fn word_boundaries(s: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut bounds = Vec::new();
    if s.is_empty() {
        return bounds;
    }
    bounds.push(0);
    let word_at = |i: usize| -> bool {
        let c = chars[i].1;
        if is_word_char(c) || is_combining_mark(c) {
            return true;
        }
        // Internal apostrophe: don't / l'homme.
        if (c == '\'' || c == '\u{2019}') && i > 0 && i + 1 < chars.len() {
            return is_word_char(chars[i - 1].1) && is_word_char(chars[i + 1].1);
        }
        false
    };
    for i in 1..chars.len() {
        if word_at(i) != word_at(i - 1) {
            bounds.push(chars[i].0);
        }
    }
    bounds.push(s.len());
    bounds
}

/// The words in `s` (maximal runs of word characters), in order.
pub fn words(s: &str) -> Vec<&str> {
    word_boundaries(s)
        .windows(2)
        .map(|w| &s[w[0]..w[1]])
        .filter(|w| w.chars().next().map_or(false, is_word_char))
        .collect()
}

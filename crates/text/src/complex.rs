//! Complex-script shaping basics (std only).
//!
//! Two script families get real treatment here; everything else shapes
//! left-to-right with ligatures/kerning (see `shaping`):
//!
//! **Arabic joining.** Each Arabic letter has a joining type (dual-joining,
//! right-joining, non-joining, transparent). From the neighbours we derive
//! the positional form — isolated / initial / medial / final — and the
//! shaper applies the font's GSUB `isol`/`init`/`medi`/`fina` single
//! substitutions, then ligatures (`rlig`, e.g. lam-alef). ZWJ forces a
//! join, ZWNJ breaks one, combining marks are transparent. This covers
//! Arabic, Persian, Urdu and related blocks at the level a file explorer
//! needs; full OpenType Arabic (contextual `calt`, mark positioning
//! `mark`/`mkmk`, cursive attachment) is not implemented.
//!
//! **Indic reordering (basics).** Devanagari-family scripts need logical
//! order turned into visual order before glyphs are drawn:
//! - the pre-base vowel sign ि (i-matra) and its kin in other Indic
//!   blocks render *before* the consonant cluster they follow;
//! - reph (र् at the start of a syllable) renders *after* the cluster.
//! [`indic_reorder`] performs those two moves at the character level,
//! preserving source indices for clusters. It is deliberately not a full
//! Indic shaper: conjunct formation (`akhn`, `half`, `blwf`, `cjct`),
//! below/above-base mark positioning and split matras still need the
//! font's GSUB/GPOS contextual lookups, which are future work. Text will
//! be readable and correctly ordered for common cases, not typographically
//! perfect.

/// Arabic joining behaviour of a character (Unicode ArabicShaping.txt,
/// condensed to ranges).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoiningType {
    /// Joins on both sides (most Arabic letters).
    Dual,
    /// Joins to the preceding letter only (alef, dal, reh, waw, …).
    Right,
    /// Never joins (hamza, digits, punctuation, spaces).
    NonJoining,
    /// Combining marks: joining passes through them.
    Transparent,
    /// ZWJ: forces joining.
    JoinCausing,
}

pub fn joining_type(c: char) -> JoiningType {
    use JoiningType::*;
    match c as u32 {
        0x200D => JoinCausing, // ZWJ
        0x200C => NonJoining,  // ZWNJ breaks joining
        // Transparent: Arabic vowel marks and Quranic annotation marks.
        0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x06DF..=0x06E4
        | 0x06E7
        | 0x06E8
        | 0x06EA..=0x06ED
        | 0x0711
        | 0x0730..=0x074A
        | 0x07A6..=0x07B0
        | 0x08D3..=0x08E1
        | 0x08E3..=0x08FF => Transparent,
        // Right-joining: alefs, dal/thal, reh/zain, waw, teh marbuta,
        // alef maksura, and their presentation/extended kin.
        0x0622..=0x0625
        | 0x0627
        | 0x0629
        | 0x062F
        | 0x0630
        | 0x0631
        | 0x0632
        | 0x0648
        | 0x0649
        | 0x0671..=0x0673
        | 0x0675..=0x0677
        | 0x0688..=0x0699
        | 0x06C0..=0x06CB
        | 0x06CD
        | 0x06CF
        | 0x06D2..=0x06D5
        | 0x06EE
        | 0x06EF
        | 0x06FA
        | 0x06FC
        | 0x06FF
        | 0x075C..=0x076D
        | 0x0777..=0x0779
        | 0x08A2
        | 0x08A4
        | 0x08A9
        | 0x08AC
        | 0x08AE
        | 0x08AF
        | 0x08B0
        | 0x08B1
        | 0x08E2 => Right,
        // Dual-joining: the bulk of the Arabic blocks.
        0x0626
        | 0x0628
        | 0x062A..=0x062E
        | 0x0633..=0x063A
        | 0x0640..=0x0647
        | 0x064A
        | 0x066E
        | 0x066F
        | 0x0678..=0x0687
        | 0x069A..=0x06BF
        | 0x06CC
        | 0x06CE
        | 0x06D0
        | 0x06FA..=0x06FB
        | 0x06FD
        | 0x06FE
        | 0x0750..=0x075B
        | 0x076E..=0x0776
        | 0x077A..=0x077F
        | 0x08A0
        | 0x08A1
        | 0x08A3
        | 0x08A5..=0x08A8
        | 0x08AA
        | 0x08AB
        | 0x08AD
        | 0x08B2..=0x08B4
        | 0xFB50..=0xFBC1
        | 0xFBD3..=0xFD3D
        | 0xFD50..=0xFD8F
        | 0xFD92..=0xFDC7
        | 0xFDF0..=0xFDFC
        | 0xFE70..=0xFE74
        | 0xFE76..=0xFEFC => Dual,
        _ => NonJoining,
    }
}

/// True for characters in Arabic-script blocks (for script detection).
pub fn is_arabic(c: char) -> bool {
    matches!(c as u32,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF
        | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Positional form of an Arabic letter in context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArabicForm {
    Isolated,
    Initial,
    Medial,
    Final,
}

impl ArabicForm {
    /// GSUB feature tag implementing this form.
    pub fn feature(self) -> [u8; 4] {
        match self {
            ArabicForm::Isolated => *b"isol",
            ArabicForm::Initial => *b"init",
            ArabicForm::Medial => *b"medi",
            ArabicForm::Final => *b"fina",
        }
    }
}

/// Positional form for every character of `chars` (`None` for
/// non-Arabic / transparent / non-joining characters, which keep their
/// default glyph).
pub fn arabic_forms(chars: &[char]) -> Vec<Option<ArabicForm>> {
    let types: Vec<JoiningType> = chars.iter().map(|&c| joining_type(c)).collect();
    // Does the character at i join to its predecessor (in logical order)?
    // Arabic is RTL: "preceding" in the string is visually to the right,
    // which is the side initial/medial forms connect from.
    let joins_prev = |i: usize| -> bool {
        if !matches!(types[i], JoiningType::Dual | JoiningType::Right) {
            return false;
        }
        let mut j = i;
        while j > 0 {
            j -= 1;
            match types[j] {
                JoiningType::Transparent => continue,
                JoiningType::Dual | JoiningType::JoinCausing => return true,
                _ => return false,
            }
        }
        false
    };
    let joins_next = |i: usize| -> bool {
        if types[i] != JoiningType::Dual {
            return false;
        }
        let mut j = i + 1;
        while j < chars.len() {
            match types[j] {
                JoiningType::Transparent => j += 1,
                JoiningType::Dual | JoiningType::Right | JoiningType::JoinCausing => return true,
                _ => return false,
            }
        }
        false
    };
    (0..chars.len())
        .map(|i| {
            if !is_arabic(chars[i]) || !matches!(types[i], JoiningType::Dual | JoiningType::Right) {
                return None;
            }
            Some(match (joins_prev(i), joins_next(i)) {
                (true, true) => ArabicForm::Medial,
                (true, false) => ArabicForm::Final,
                (false, true) => ArabicForm::Initial,
                (false, false) => ArabicForm::Isolated,
            })
        })
        .collect()
}

// ---------- Indic basics ----------

/// Indic blocks we reorder: Devanagari through Malayalam.
pub fn is_indic(c: char) -> bool {
    matches!(c as u32, 0x0900..=0x0D7F)
}

fn is_virama(c: char) -> bool {
    // Virama/halant/pulliam in the main Indic blocks (offset 0x4D family).
    matches!(
        c as u32,
        0x094D | 0x09CD | 0x0A4D | 0x0ACD | 0x0B4D | 0x0BCD | 0x0C4D | 0x0CCD | 0x0D4D
    )
}

fn is_pre_base_matra(c: char) -> bool {
    // I-matra and kin: render before the consonant cluster.
    matches!(
        c as u32,
        0x093F           // Devanagari ि
        | 0x09BF         // Bengali ি
        | 0x0A3F         // Gurmukhi ਿ
        | 0x0ABF         // Gujarati િ
        | 0x0B3F         // Oriya ି
        | 0x0BBF         // Tamil ி
        | 0x0C3F         // Telugu ి (also 0C46 e-matra is pre-base in Telugu)
        | 0x0C46 | 0x0C47 | 0x0C48
        | 0x0CBF         // Kannada ಿ
        | 0x0D3F
    ) // Malayalam ി
}

fn is_ra(c: char) -> bool {
    matches!(
        c as u32,
        0x0930 | 0x09B0 | 0x0A30 | 0x0AB0 | 0x0B30 | 0x0BB0 | 0x0C30 | 0x0CB0 | 0x0D30
    )
}

fn is_indic_consonant(c: char) -> bool {
    // Approximation: the consonant span of each block (ka..ha + nukta forms).
    let cp = c as u32;
    is_indic(c) && matches!(cp & 0x7F, 0x15..=0x39 | 0x58..=0x5F) && !is_virama(c)
}

/// Reorder Indic text from logical to visual order for the two moves that
/// matter most: pre-base matras move before their consonant cluster, and
/// initial reph (ra + virama) moves after its cluster. Input and output
/// are `(char, source_index)` pairs; non-Indic runs pass through.
///
/// Example: कि (ka + i-matra) becomes ि + क visually; र्क (ra+virama+ka)
/// becomes क + र्.
pub fn indic_reorder(chars: &[(char, usize)]) -> Vec<(char, usize)> {
    let mut out: Vec<(char, usize)> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if !is_indic(chars[i].0) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // One orthographic syllable: [reph] consonant (virama consonant)*
        // marks* [pre-base matra among marks].
        let start = i;
        let mut reph: Option<[(char, usize); 2]> = None;
        if is_ra(chars[i].0)
            && i + 2 < chars.len()
            && is_virama(chars[i + 1].0)
            && is_indic_consonant(chars[i + 2].0)
        {
            reph = Some([chars[i], chars[i + 1]]);
            i += 2;
        }
        let cluster_start = i;
        if i < chars.len() && is_indic_consonant(chars[i].0) {
            i += 1;
            // Conjuncts: virama + consonant (but not a trailing reph).
            while i + 1 < chars.len() && is_virama(chars[i].0) && is_indic_consonant(chars[i + 1].0)
            {
                i += 2;
            }
        }
        // Trailing marks (vowel signs, anusvara, nukta, …).
        let marks_start = i;
        while i < chars.len()
            && is_indic(chars[i].0)
            && !is_indic_consonant(chars[i].0)
            && !is_virama(chars[i].0)
        {
            i += 1;
        }
        if i == start {
            // Lone mark/virama: pass through.
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let cluster = &chars[cluster_start..marks_start];
        let marks = &chars[marks_start..i];
        // Pre-base matra first, then cluster, then reph, then other marks.
        for &m in marks.iter().filter(|m| is_pre_base_matra(m.0)) {
            out.push(m);
        }
        out.extend_from_slice(cluster);
        if let Some(r) = reph {
            out.extend_from_slice(&r);
        }
        for &m in marks.iter().filter(|m| !is_pre_base_matra(m.0)) {
            out.push(m);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_joining_forms() {
        // ببب beh beh beh: initial, medial, final.
        let forms = arabic_forms(&['\u{0628}', '\u{0628}', '\u{0628}']);
        assert_eq!(
            forms,
            vec![
                Some(ArabicForm::Initial),
                Some(ArabicForm::Medial),
                Some(ArabicForm::Final)
            ]
        );
        // با beh + alef: initial + final (alef is right-joining).
        let forms = arabic_forms(&['\u{0628}', '\u{0627}']);
        assert_eq!(
            forms,
            vec![Some(ArabicForm::Initial), Some(ArabicForm::Final)]
        );
        // اب alef + beh: both isolated (alef does not join forward).
        let forms = arabic_forms(&['\u{0627}', '\u{0628}']);
        assert_eq!(
            forms,
            vec![Some(ArabicForm::Isolated), Some(ArabicForm::Isolated)]
        );
        // ZWNJ breaks, ZWJ joins, marks are transparent.
        let forms = arabic_forms(&['\u{0628}', '\u{200C}', '\u{0628}']);
        assert_eq!(forms[0], Some(ArabicForm::Isolated));
        assert_eq!(forms[2], Some(ArabicForm::Isolated));
        let forms = arabic_forms(&['\u{0628}', '\u{064E}', '\u{0628}']); // beh fatha beh
        assert_eq!(forms[0], Some(ArabicForm::Initial));
        assert_eq!(forms[1], None);
        assert_eq!(forms[2], Some(ArabicForm::Final));
        // Latin untouched.
        assert_eq!(arabic_forms(&['a', 'b']), vec![None, None]);
    }

    #[test]
    fn indic_i_matra_and_reph() {
        let pair = |s: &str| -> Vec<(char, usize)> {
            s.chars().enumerate().map(|(i, c)| (c, i)).collect()
        };
        let chars_of = |v: &[(char, usize)]| -> String { v.iter().map(|c| c.0).collect() };
        // कि -> िक
        assert_eq!(
            chars_of(&indic_reorder(&pair("\u{0915}\u{093F}"))),
            "\u{093F}\u{0915}"
        );
        // क्षि cluster + i-matra: matra before whole conjunct.
        let s = "\u{0915}\u{094D}\u{0937}\u{093F}";
        assert_eq!(
            chars_of(&indic_reorder(&pair(s))),
            "\u{093F}\u{0915}\u{094D}\u{0937}"
        );
        // र्क -> कर् (reph after cluster)
        assert_eq!(
            chars_of(&indic_reorder(&pair("\u{0930}\u{094D}\u{0915}"))),
            "\u{0915}\u{0930}\u{094D}"
        );
        // Plain consonant + aa-matra unchanged; Latin unchanged.
        assert_eq!(
            chars_of(&indic_reorder(&pair("\u{0915}\u{093E}"))),
            "\u{0915}\u{093E}"
        );
        assert_eq!(chars_of(&indic_reorder(&pair("abc"))), "abc");
        // Source indices travel with reordered chars (clusters).
        let out = indic_reorder(&pair("\u{0915}\u{093F}"));
        assert_eq!(out[0].1, 1);
        assert_eq!(out[1].1, 0);
    }
}

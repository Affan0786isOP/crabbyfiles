//! Unicode Bidirectional Algorithm subset (UAX #9).
//!
//! Covers the classes that matter for Latin / Hebrew / Arabic mixed text:
//! L, R, AL, EN, AN, ES, ET, CS, NSM, WS, ON, B, S. Implements rules
//! P2/P3 (paragraph level), W1-W7 (weak), N1/N2 (neutral), I1/I2
//! (implicit levels) and L2 (visual reordering). Explicit embeddings /
//! overrides / isolates (X1-X10) are out of scope: their control chars are
//! treated as neutrals.
//!
//! Levels are per `char` (not per grapheme); callers shaping runs should
//! group by level.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BidiClass {
    L,
    R,
    AL,
    EN,
    AN,
    ES,
    ET,
    CS,
    NSM,
    WS,
    ON,
    B,
    S,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseDirection {
    Ltr,
    Rtl,
    /// First strong character decides (rule P2/P3); default LTR.
    Auto,
}

/// Classify a character. Ranges are the practical subset of Bidi_Class.
pub fn bidi_class(ch: char) -> BidiClass {
    let cp = ch as u32;
    match cp {
        0x0009 => BidiClass::S,
        0x000A | 0x000D | 0x2029 => BidiClass::B,
        0x0020 => BidiClass::WS,
        0x0030..=0x0039 => BidiClass::EN,
        0x002B | 0x002D => BidiClass::ES,
        0x0023 | 0x0024 | 0x0025 | 0x00A2..=0x00A5 | 0x20A0..=0x20BF => BidiClass::ET,
        0x002C | 0x002E | 0x002F | 0x003A => BidiClass::CS,
        // Hebrew block: letters R, points NSM.
        0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C7 => BidiClass::NSM,
        0x0590..=0x05FF => BidiClass::R,
        // Arabic presentation forms + main block.
        0xFB50..=0xFDFF | 0xFE70..=0xFEFF => BidiClass::AL,
        0x0660..=0x0669 => BidiClass::AN, // Arabic-Indic digits
        0x06F0..=0x06F9 => BidiClass::EN, // Extended Arabic-Indic (EN per UCD)
        0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x06DF..=0x06E4
        | 0x06E7..=0x06E8
        | 0x06EA..=0x06ED => BidiClass::NSM,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF => BidiClass::AL,
        // Combining marks (common blocks).
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F => {
            BidiClass::NSM
        }
        _ if ch.is_alphabetic() => BidiClass::L,
        _ => BidiClass::ON,
    }
}

fn is_strong(c: BidiClass) -> bool {
    matches!(c, BidiClass::L | BidiClass::R | BidiClass::AL)
}

fn paragraph_level(classes: &[BidiClass], base: BaseDirection) -> u8 {
    match base {
        BaseDirection::Ltr => 0,
        BaseDirection::Rtl => 1,
        BaseDirection::Auto => {
            for &c in classes {
                match c {
                    BidiClass::L => return 0,
                    BidiClass::R | BidiClass::AL => return 1,
                    _ => {}
                }
            }
            0
        }
    }
}

/// Resolve embedding levels for one paragraph (no B separators inside;
/// if present they reset to the paragraph level).
pub fn bidi_levels(text: &str, base: BaseDirection) -> Vec<u8> {
    let chars: Vec<char> = text.chars().collect();
    let mut classes: Vec<BidiClass> = chars.iter().map(|&c| bidi_class(c)).collect();
    let para = paragraph_level(&classes, base);
    let embedding = if para % 2 == 0 {
        BidiClass::L
    } else {
        BidiClass::R
    };

    // W1: NSM takes the type of the previous character (embedding at start).
    let mut prev = embedding;
    for c in classes.iter_mut() {
        if *c == BidiClass::NSM {
            *c = prev;
        } else {
            prev = *c;
        }
    }
    // W2: EN -> AN when the last strong type seen is AL.
    let mut last_strong = embedding;
    for c in classes.iter_mut() {
        if is_strong(*c) {
            last_strong = *c;
        } else if *c == BidiClass::EN && last_strong == BidiClass::AL {
            *c = BidiClass::AN;
        }
    }
    // W3: AL -> R.
    for c in classes.iter_mut() {
        if *c == BidiClass::AL {
            *c = BidiClass::R;
        }
    }
    // W4: single ES between ENs -> EN; single CS between same-type numbers.
    for i in 1..classes.len().saturating_sub(1) {
        let (a, b, c) = (classes[i - 1], classes[i], classes[i + 1]);
        if b == BidiClass::ES && a == BidiClass::EN && c == BidiClass::EN {
            classes[i] = BidiClass::EN;
        } else if b == BidiClass::CS
            && ((a == BidiClass::EN && c == BidiClass::EN)
                || (a == BidiClass::AN && c == BidiClass::AN))
        {
            classes[i] = a;
        }
    }
    // W5: run of ET adjacent to EN -> EN.
    let mut i = 0;
    while i < classes.len() {
        if classes[i] == BidiClass::ET {
            let start = i;
            while i < classes.len() && classes[i] == BidiClass::ET {
                i += 1;
            }
            let before = if start > 0 {
                classes[start - 1]
            } else {
                embedding
            };
            let after = classes.get(i).copied().unwrap_or(embedding);
            if before == BidiClass::EN || after == BidiClass::EN {
                for c in &mut classes[start..i] {
                    *c = BidiClass::EN;
                }
            }
        } else {
            i += 1;
        }
    }
    // W6: remaining separators/terminators -> ON.
    for c in classes.iter_mut() {
        if matches!(c, BidiClass::ES | BidiClass::ET | BidiClass::CS) {
            *c = BidiClass::ON;
        }
    }
    // W7: EN -> L when the last strong type seen is L.
    let mut last_strong = embedding;
    for c in classes.iter_mut() {
        if is_strong(*c) {
            last_strong = *c;
        } else if *c == BidiClass::EN && last_strong == BidiClass::L {
            *c = BidiClass::L;
        }
    }
    // N1/N2: neutral runs take surrounding direction if both sides agree
    // (EN/AN count as R), else the embedding direction.
    let dir_of = |c: BidiClass| match c {
        BidiClass::L => Some(BidiClass::L),
        BidiClass::R | BidiClass::EN | BidiClass::AN => Some(BidiClass::R),
        _ => None,
    };
    let mut i = 0;
    while i < classes.len() {
        if dir_of(classes[i]).is_none() && classes[i] != BidiClass::B {
            let start = i;
            while i < classes.len() && dir_of(classes[i]).is_none() && classes[i] != BidiClass::B {
                i += 1;
            }
            let before = if start > 0 {
                dir_of(classes[start - 1]).unwrap_or(embedding)
            } else {
                embedding
            };
            let after = classes.get(i).and_then(|&c| dir_of(c)).unwrap_or(embedding);
            let resolved = if before == after { before } else { embedding };
            for c in &mut classes[start..i] {
                *c = resolved;
            }
        } else {
            i += 1;
        }
    }
    // I1/I2: implicit levels.
    classes
        .iter()
        .map(|&c| {
            if c == BidiClass::B {
                return para;
            }
            if para % 2 == 0 {
                match c {
                    BidiClass::L => para,
                    BidiClass::R => para + 1,
                    _ => para + 2, // EN/AN in LTR paragraph
                }
            } else {
                match c {
                    BidiClass::R => para,
                    _ => para + 1, // L/EN/AN in RTL paragraph
                }
            }
        })
        .collect()
}

/// Visual order: indices into the char sequence in display order (rule L2).
/// Trailing whitespace handling (L1) is left to line layout.
pub fn visual_order(text: &str, base: BaseDirection) -> Vec<usize> {
    let levels = bidi_levels(text, base);
    let mut order: Vec<usize> = (0..levels.len()).collect();
    if levels.is_empty() {
        return order;
    }
    let max_level = *levels.iter().max().unwrap();
    let min_odd = levels.iter().filter(|l| *l % 2 == 1).min().copied();
    if let Some(min_odd) = min_odd {
        for level in (min_odd..=max_level).rev() {
            let mut i = 0;
            while i < order.len() {
                if levels[order[i]] >= level {
                    let start = i;
                    while i < order.len() && levels[order[i]] >= level {
                        i += 1;
                    }
                    order[start..i].reverse();
                } else {
                    i += 1;
                }
            }
        }
    }
    order
}

/// The string in visual (display) order.
pub fn reorder_visual(text: &str, base: BaseDirection) -> String {
    let chars: Vec<char> = text.chars().collect();
    visual_order(text, base)
        .into_iter()
        .map(|i| chars[i])
        .collect()
}

/// True when the text contains any strong RTL character.
pub fn contains_rtl(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(bidi_class(c), BidiClass::R | BidiClass::AL))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert_eq!(bidi_class('a'), BidiClass::L);
        assert_eq!(bidi_class('א'), BidiClass::R); // Hebrew alef
        assert_eq!(bidi_class('ع'), BidiClass::AL); // Arabic ain
        assert_eq!(bidi_class('5'), BidiClass::EN);
        assert_eq!(bidi_class('٥'), BidiClass::AN); // Arabic-Indic five
        assert_eq!(bidi_class(' '), BidiClass::WS);
        assert_eq!(bidi_class('\u{0301}'), BidiClass::NSM);
    }

    #[test]
    fn ltr_with_hebrew_run() {
        // "abc אבג def": Hebrew at level 1, rest level 0.
        let text = "abc אבג def";
        let levels = bidi_levels(text, BaseDirection::Auto);
        assert_eq!(levels, vec![0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0]);
        // Visual: Hebrew run reversed in place.
        assert_eq!(reorder_visual(text, BaseDirection::Auto), "abc גבא def");
    }

    #[test]
    fn rtl_paragraph_with_latin_and_number() {
        // Hebrew paragraph containing Latin word and a number:
        // "אבג abc 123 אבג" -> para level 1; Latin/number level 2.
        let text = "אבג abc 123 אבג";
        let levels = bidi_levels(text, BaseDirection::Auto);
        assert_eq!(levels[0], 1);
        assert_eq!(levels[4], 2); // 'a'
        assert_eq!(levels[8], 2); // '1'
        let visual = reorder_visual(text, BaseDirection::Auto);
        // Whole line flips; embedded LTR runs keep internal order.
        assert!(visual.starts_with("גבא"), "visual: {visual}");
        assert!(visual.contains("abc"), "visual: {visual}");
        assert!(visual.contains("123"), "visual: {visual}");
    }

    #[test]
    fn arabic_number_becomes_an() {
        // European digits after Arabic strong -> AN (level 2 in RTL para).
        let text = "عدد 123";
        let levels = bidi_levels(text, BaseDirection::Auto);
        assert_eq!(levels[0], 1);
        assert_eq!(*levels.last().unwrap(), 2);
        // Digits keep LTR visual order inside the RTL line.
        assert!(reorder_visual(text, BaseDirection::Auto).contains("123"));
    }

    #[test]
    fn neutrals_between_same_direction() {
        // "abc - def": hyphen between L runs resolves L, all level 0.
        assert_eq!(bidi_levels("abc - def", BaseDirection::Auto), vec![0; 9]);
        // Pure LTR unchanged.
        assert_eq!(
            reorder_visual("hello world", BaseDirection::Auto),
            "hello world"
        );
        assert!(!contains_rtl("hello"));
        assert!(contains_rtl("hello אבג"));
    }

    #[test]
    fn explicit_base_direction() {
        // Forced RTL base: Latin at level 2... para=1, L -> 2.
        assert_eq!(bidi_levels("abc", BaseDirection::Rtl), vec![2, 2, 2]);
        assert_eq!(bidi_levels("אבג", BaseDirection::Ltr), vec![1, 1, 1]);
    }
}

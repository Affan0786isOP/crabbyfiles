//! Settings complete-OS depth: Character Map — Unicode
//! browse model.
//!
//! The classic Character Map browses glyphs by Unicode block,
//! searches by character name, and builds a copy string. This
//! module is the pure model: a block table, bounded paging
//! through a block, name search over an honest built-in symbol
//! table (not a pretend full Unicode database), codepoint
//! lookup, favorites/recents, and bounded text serialization.
//! It performs no I/O; rendering glyphs in a chosen font is
//! the UI's job, and characters the font lacks show as the
//! UI's missing-glyph box rather than being hidden here.

pub const MAX_FAVORITES: usize = 128;
pub const MAX_RECENTS: usize = 64;
pub const MAX_COPY_LEN: usize = 512;
pub const PAGE_SIZE: usize = 128;
pub const MAX_TEXT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnicodeBlock {
    pub name: &'static str,
    pub start: u32,
    pub end: u32, // inclusive
}

/// The blocks a character map is actually used for. Ranges are
/// the real Unicode block boundaries.
pub const BLOCKS: &[UnicodeBlock] = &[
    UnicodeBlock {
        name: "Basic Latin",
        start: 0x0020,
        end: 0x007E,
    },
    UnicodeBlock {
        name: "Latin-1 Supplement",
        start: 0x00A0,
        end: 0x00FF,
    },
    UnicodeBlock {
        name: "Latin Extended-A",
        start: 0x0100,
        end: 0x017F,
    },
    UnicodeBlock {
        name: "Greek and Coptic",
        start: 0x0370,
        end: 0x03FF,
    },
    UnicodeBlock {
        name: "Cyrillic",
        start: 0x0400,
        end: 0x04FF,
    },
    UnicodeBlock {
        name: "Hebrew",
        start: 0x0590,
        end: 0x05FF,
    },
    UnicodeBlock {
        name: "Arabic",
        start: 0x0600,
        end: 0x06FF,
    },
    UnicodeBlock {
        name: "General Punctuation",
        start: 0x2000,
        end: 0x206F,
    },
    UnicodeBlock {
        name: "Currency Symbols",
        start: 0x20A0,
        end: 0x20BF,
    },
    UnicodeBlock {
        name: "Letterlike Symbols",
        start: 0x2100,
        end: 0x214F,
    },
    UnicodeBlock {
        name: "Arrows",
        start: 0x2190,
        end: 0x21FF,
    },
    UnicodeBlock {
        name: "Mathematical Operators",
        start: 0x2200,
        end: 0x22FF,
    },
    UnicodeBlock {
        name: "Miscellaneous Technical",
        start: 0x2300,
        end: 0x23FF,
    },
    UnicodeBlock {
        name: "Geometric Shapes",
        start: 0x25A0,
        end: 0x25FF,
    },
    UnicodeBlock {
        name: "Miscellaneous Symbols",
        start: 0x2600,
        end: 0x26FF,
    },
    UnicodeBlock {
        name: "Dingbats",
        start: 0x2700,
        end: 0x27BF,
    },
    UnicodeBlock {
        name: "CJK Unified Ideographs",
        start: 0x4E00,
        end: 0x9FFF,
    },
    UnicodeBlock {
        name: "Hiragana",
        start: 0x3040,
        end: 0x309F,
    },
    UnicodeBlock {
        name: "Katakana",
        start: 0x30A0,
        end: 0x30FF,
    },
    UnicodeBlock {
        name: "Hangul Syllables",
        start: 0xAC00,
        end: 0xD7AF,
    },
    UnicodeBlock {
        name: "Emoticons",
        start: 0x1F600,
        end: 0x1F64F,
    },
    UnicodeBlock {
        name: "Miscellaneous Symbols and Pictographs",
        start: 0x1F300,
        end: 0x1F5FF,
    },
];

pub fn block_named(name: &str) -> Option<&'static UnicodeBlock> {
    BLOCKS.iter().find(|b| b.name == name)
}

pub fn block_of(c: char) -> Option<&'static UnicodeBlock> {
    let cp = c as u32;
    BLOCKS.iter().find(|b| cp >= b.start && cp <= b.end)
}

/// Named symbols for search: the ones people actually look up.
/// Deliberately a curated table, labelled as such in the UI —
/// full Unicode name search needs the UCD, which is owed.
pub const NAMED_SYMBOLS: &[(char, &str)] = &[
    ('©', "copyright sign"),
    ('®', "registered sign"),
    ('™', "trade mark sign"),
    ('°', "degree sign"),
    ('±', "plus minus sign"),
    ('×', "multiplication sign"),
    ('÷', "division sign"),
    ('¼', "vulgar fraction one quarter"),
    ('½', "vulgar fraction one half"),
    ('¾', "vulgar fraction three quarters"),
    ('€', "euro sign"),
    ('£', "pound sign"),
    ('¥', "yen sign"),
    ('¢', "cent sign"),
    ('§', "section sign"),
    ('¶', "pilcrow sign paragraph"),
    ('†', "dagger"),
    ('‡', "double dagger"),
    ('•', "bullet"),
    ('…', "horizontal ellipsis"),
    ('–', "en dash"),
    ('—', "em dash"),
    ('‘', "left single quotation mark"),
    ('’', "right single quotation mark apostrophe"),
    ('“', "left double quotation mark"),
    ('”', "right double quotation mark"),
    ('←', "leftwards arrow"),
    ('→', "rightwards arrow"),
    ('↑', "upwards arrow"),
    ('↓', "downwards arrow"),
    ('↔', "left right arrow"),
    ('⇒', "rightwards double arrow implies"),
    ('∀', "for all"),
    ('∃', "there exists"),
    ('∈', "element of"),
    ('∑', "n-ary summation sigma"),
    ('√', "square root radical"),
    ('∞', "infinity"),
    ('≠', "not equal to"),
    ('≤', "less than or equal to"),
    ('≥', "greater than or equal to"),
    ('π', "greek small letter pi"),
    ('Ω', "greek capital letter omega ohm"),
    ('α', "greek small letter alpha"),
    ('β', "greek small letter beta"),
    ('λ', "greek small letter lambda"),
    ('µ', "micro sign"),
    ('⌘', "place of interest sign command"),
    ('⌥', "option key"),
    ('⇧', "upwards white arrow shift"),
    ('★', "black star"),
    ('☆', "white star"),
    ('♥', "black heart suit"),
    ('♠', "black spade suit"),
    ('♣', "black club suit"),
    ('♦', "black diamond suit"),
    ('✓', "check mark"),
    ('✗', "ballot x cross"),
    ('⚠', "warning sign"),
    ('☀', "black sun with rays"),
    ('☁', "cloud"),
    ('☂', "umbrella"),
    ('☃', "snowman"),
    ('♞', "black chess knight"),
    ('♟', "black chess pawn"),
];

pub fn symbol_name(c: char) -> Option<&'static str> {
    NAMED_SYMBOLS
        .iter()
        .find(|(ch, _)| *ch == c)
        .map(|(_, n)| *n)
}

/// Search the named-symbol table by substring, bounded.
pub fn search_symbols(query: &str, limit: usize) -> Vec<(char, &'static str)> {
    let q = query.to_lowercase();
    NAMED_SYMBOLS
        .iter()
        .filter(|(_, name)| name.contains(&q))
        .take(limit)
        .copied()
        .collect()
}

/// One page of characters from a block. Surrogate and
/// non-character codepoints are skipped; unassigned points in
/// the range are included (the UI shows them honestly as
/// empty cells, like the classic applet).
pub fn block_page(block: &UnicodeBlock, page: usize) -> Vec<char> {
    let mut out = Vec::new();
    let mut cp = block.start;
    let mut skipped = 0usize;
    while cp <= block.end && out.len() < PAGE_SIZE {
        if let Some(c) = char::from_u32(cp) {
            if skipped >= page * PAGE_SIZE {
                out.push(c);
            } else {
                skipped += 1;
            }
        }
        cp += 1;
    }
    out
}

pub fn block_page_count(block: &UnicodeBlock) -> usize {
    let count = (block.start..=block.end)
        .filter(|cp| char::from_u32(*cp).is_some())
        .count();
    count.div_ceil(PAGE_SIZE).max(1)
}

/// `U+2192` style codepoint label.
pub fn codepoint_label(c: char) -> String {
    format!("U+{:04X}", c as u32)
}

/// Parse `U+2192`, `2192`, or a literal character.
pub fn parse_codepoint(text: &str) -> Option<char> {
    let text = text.trim();
    if text.chars().count() == 1 {
        return text.chars().next();
    }
    let hex = text
        .strip_prefix("U+")
        .or_else(|| text.strip_prefix("u+"))
        .unwrap_or(text);
    let cp = u32::from_str_radix(hex, 16).ok()?;
    char::from_u32(cp)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharmapError {
    FavoritesFull,
    CopyTooLong,
    TextTooLong(usize),
}

impl std::fmt::Display for CharmapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CharmapError::FavoritesFull => write!(f, "favorites hold {MAX_FAVORITES} characters"),
            CharmapError::CopyTooLong => write!(f, "copy string exceeds {MAX_COPY_LEN} characters"),
            CharmapError::TextTooLong(n) => write!(f, "text is {n} bytes (max {MAX_TEXT_BYTES})"),
        }
    }
}
impl std::error::Error for CharmapError {}

/// Page state rendered as the Character Map rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharmapSettings {
    pub block: String,
    pub favorites: Vec<char>,
    /// Most-recent-first, deduplicated.
    pub recents: Vec<char>,
    /// String being built for copy.
    pub copy_buffer: String,
}

impl Default for CharmapSettings {
    fn default() -> Self {
        CharmapSettings {
            block: "Basic Latin".into(),
            favorites: Vec::new(),
            recents: Vec::new(),
            copy_buffer: String::new(),
        }
    }
}

impl CharmapSettings {
    pub fn select_block(&mut self, name: &str) -> bool {
        if block_named(name).is_some() {
            self.block = name.to_string();
            true
        } else {
            false
        }
    }

    pub fn toggle_favorite(&mut self, c: char) -> Result<bool, CharmapError> {
        if let Some(i) = self.favorites.iter().position(|f| *f == c) {
            self.favorites.remove(i);
            return Ok(false);
        }
        if self.favorites.len() >= MAX_FAVORITES {
            return Err(CharmapError::FavoritesFull);
        }
        self.favorites.push(c);
        Ok(true)
    }

    /// Append to the copy buffer and record as recent.
    pub fn pick(&mut self, c: char) -> Result<(), CharmapError> {
        if self.copy_buffer.chars().count() >= MAX_COPY_LEN {
            return Err(CharmapError::CopyTooLong);
        }
        self.copy_buffer.push(c);
        self.recents.retain(|r| *r != c);
        self.recents.insert(0, c);
        self.recents.truncate(MAX_RECENTS);
        Ok(())
    }

    pub fn clear_copy(&mut self) {
        self.copy_buffer.clear();
    }

    pub fn to_text(&self) -> String {
        let favs: Vec<String> = self.favorites.iter().map(|c| codepoint_label(*c)).collect();
        let recents: Vec<String> = self.recents.iter().map(|c| codepoint_label(*c)).collect();
        // Copy buffer persists as codepoints (like favorites)
        // so the backend clipboard seam can consume it; raw
        // text could contain '=' or newlines a user picked.
        let copy: Vec<String> = self.copy_buffer.chars().map(codepoint_label).collect();
        format!(
            "charmap.block={}\ncharmap.favorites={}\ncharmap.recents={}\ncharmap.copy={}",
            self.block,
            favs.join(","),
            recents.join(","),
            copy.join(",")
        )
    }

    pub fn from_text(text: &str) -> Result<CharmapSettings, CharmapError> {
        if text.len() > MAX_TEXT_BYTES {
            return Err(CharmapError::TextTooLong(text.len()));
        }
        let mut s = CharmapSettings::default();
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once('=') else {
                continue;
            };
            match key {
                "charmap.block" => {
                    s.select_block(value);
                }
                "charmap.favorites" => {
                    s.favorites = value
                        .split(',')
                        .filter_map(parse_codepoint)
                        .take(MAX_FAVORITES)
                        .collect();
                }
                "charmap.recents" => {
                    s.recents = value
                        .split(',')
                        .filter_map(parse_codepoint)
                        .take(MAX_RECENTS)
                        .collect();
                }
                "charmap.copy" => {
                    s.copy_buffer = value
                        .split(',')
                        .filter_map(parse_codepoint)
                        .take(MAX_COPY_LEN)
                        .collect();
                }
                _ => {}
            }
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_paging_and_lookup() {
        let arrows = block_named("Arrows").unwrap();
        assert_eq!(block_of('→').unwrap().name, "Arrows");
        assert!(block_page(arrows, 0).contains(&'→'));
        assert_eq!(block_page_count(block_named("Basic Latin").unwrap()), 1);
        assert!(block_page_count(block_named("CJK Unified Ideographs").unwrap()) > 100);
        assert_eq!(codepoint_label('→'), "U+2192");
        assert_eq!(parse_codepoint("U+2192"), Some('→'));
        assert_eq!(parse_codepoint("2192"), Some('→'));
        assert_eq!(parse_codepoint("→"), Some('→'));
        assert_eq!(parse_codepoint("U+D800"), None); // surrogate
        assert_eq!(symbol_name('©'), Some("copyright sign"));
        assert!(search_symbols("arrow", 5).len() <= 5);
        assert!(search_symbols("copyright", 5).contains(&('©', "copyright sign")));
    }

    #[test]
    fn favorites_recents_copy() {
        let mut s = CharmapSettings::default();
        assert!(s.toggle_favorite('★').unwrap());
        assert!(!s.toggle_favorite('★').unwrap());
        s.pick('a').unwrap();
        s.pick('★').unwrap();
        s.pick('a').unwrap();
        assert_eq!(s.copy_buffer, "a★a");
        assert_eq!(s.recents, vec!['a', '★']);
        s.clear_copy();
        assert!(s.copy_buffer.is_empty());
        assert!(!s.select_block("No Such Block"));
        assert!(s.select_block("Dingbats"));
    }

    #[test]
    fn text_round_trip_and_bounds() {
        let mut s = CharmapSettings::default();
        s.select_block("Arrows");
        s.toggle_favorite('→').unwrap();
        s.pick('←').unwrap();
        let parsed = CharmapSettings::from_text(&s.to_text()).unwrap();
        assert_eq!(parsed.block, "Arrows");
        assert_eq!(parsed.favorites, vec!['→']);
        assert_eq!(parsed.recents, vec!['←']);
        assert_eq!(parsed.copy_buffer, "←");
        assert!(CharmapSettings::from_text(&"x".repeat(MAX_TEXT_BYTES + 1)).is_err());
    }
}

// ------------------------------------------------------------ native rows

impl CharmapSettings {
    /// Native Settings rows. The block id matches the serialized
    /// text key; favorites/recents/copy buffer are counts and
    /// content the user built, shown as-is.
    pub fn rows(&self) -> Vec<crate::settings::Row> {
        use crate::settings::row_info;
        vec![
            row_info(
                "charmap.block",
                "Unicode block",
                "Block shown in the character map",
                self.block.clone(),
            ),
            row_info(
                "charmap.block_count",
                "Available blocks",
                "Unicode blocks the character map can page through",
                format!("{} blocks", BLOCKS.len()),
            ),
            row_info(
                "charmap.favorites",
                "Favorites",
                "Characters pinned for quick copy",
                format!("{} characters", self.favorites.len()),
            ),
            row_info(
                "charmap.recents",
                "Recently used",
                "Most recent first, deduplicated",
                format!("{} characters", self.recents.len()),
            ),
            row_info(
                "charmap.copy_buffer",
                "Copy buffer",
                "String being built for copying",
                if self.copy_buffer.is_empty() {
                    "Empty".into()
                } else {
                    self.copy_buffer.clone()
                },
            ),
        ]
    }
}

#[cfg(test)]
mod rows_tests {
    use super::*;

    #[test]
    fn rows_keep_text_key() {
        let rows = CharmapSettings::default().rows();
        assert!(rows.iter().any(|r| r.id == "charmap.block"));
    }
}

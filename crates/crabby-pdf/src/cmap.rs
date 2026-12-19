//! ToUnicode CMap parsing (PDF 32000-1 §9.10.3): the mapping
//! from a font's character codes to Unicode, embedded by the
//! producer as a `/ToUnicode` stream on the font dictionary.
//!
//! This is what makes text extraction/search work for CID-keyed
//! fonts (Type0/CIDFont, the common case for subset embedded
//! fonts): their content-stream strings hold 2-byte (sometimes
//! 1- or 4-byte) character codes that are meaningless as bytes
//! and only become text through this map. Simple fonts may carry
//! one too.
//!
//! Supported, per spec:
//! - `begincodespacerange` — code lengths and valid ranges
//!   (mixed 1-/2-byte codespaces disambiguate by range).
//! - `beginbfchar` — one code to a UTF-16BE destination string
//!   (multi-codepoint destinations such as the "fi" ligature
//!   and surrogate pairs included).
//! - `beginbfrange` — sequential destinations (`<lo> <hi>
//!   <dst>` increments the destination) and array destinations
//!   (`<lo> <hi> [<d1> <d2> ...]`).
//!
//! Hostile-input caps: a CMap is producer-supplied data, so total
//! expanded entries and destination lengths are bounded; a
//! `<0000> <FFFFFFFF>` range cannot exhaust memory. Entries past
//! the cap are dropped (extraction then shows U+FFFD for those
//! codes rather than inventing text).

use std::collections::HashMap;

/// Hard cap on expanded mappings (a 2-byte CID space is 65536;
/// this leaves room for several codespaces, nothing unbounded).
const MAX_ENTRIES: usize = 262_144;
/// Longest destination we accept, in UTF-16 code units.
const MAX_DST_UNITS: usize = 32;
/// Codespace ranges retained. `decode` scans them per glyph,
/// so an unbounded list (millions of planted ranges in a
/// 64 MiB stream) makes extraction quadratic.
const MAX_CODESPACES: usize = 1024;
/// Bytes retained per hex/literal token. Sources are at most
/// 4 bytes and destinations at most `MAX_DST_UNITS` UTF-16
/// units (64 bytes); retaining a megabyte-long planted token
/// whole only to reject it in `insert` is the allocation the
/// cap exists to prevent. Oversize tokens keep a marker
/// length past every legal use, so they are dropped, never
/// truncated into a valid-looking mapping.
const MAX_TOKEN_BYTES: usize = 128;
/// Tokens retained from one CMap stream. The entry cap alone
/// does not bound tokenisation: a 64 MiB stream of `<00>`
/// fragments is millions of heap tokens before the parser
/// drops a single entry. A full legitimate map needs at most
/// ~2 tokens per entry plus codespaces, so this is generous;
/// mappings past the cap are dropped like entries past
/// `MAX_ENTRIES`.
const MAX_TOKENS: usize = 1_200_000;
/// Decoded-text cap for one `decode` call: a destination can
/// expand one source byte to `MAX_DST_UNITS` UTF-16 units, so
/// output is not bounded by input size.
const MAX_DECODED_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct ToUnicode {
    /// (code byte length, code value) -> Unicode text.
    map: HashMap<(u8, u32), String>,
    /// (byte length, low, high) from begincodespacerange.
    codespaces: Vec<(u8, u32, u32)>,
    /// Distinct code lengths seen, longest first.
    code_lengths: Vec<u8>,
}

impl ToUnicode {
    /// Build a single-byte map (simple-font `/Encoding`
    /// fallback): every code is one byte, codespace 0..=255.
    pub fn from_single_byte(entries: &[(u8, String)]) -> Self {
        let mut map = ToUnicode::default();
        map.codespaces.push((1, 0, 255));
        for (code, text) in entries {
            if !text.is_empty() && text.chars().count() <= MAX_DST_UNITS {
                map.insert(&[*code], &text.encode_utf16().collect::<Vec<_>>());
            }
        }
        map
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Decode a content-stream string's raw bytes through this
    /// map. Unmapped codes become U+FFFD (honest "unknown
    /// glyph") instead of the raw-code gibberish extraction
    /// produced before CMaps were applied.
    pub fn decode(&self, bytes: &[u8]) -> String {
        let mut out = String::new();
        let mut i = 0;
        while i < bytes.len() && out.len() < MAX_DECODED_BYTES {
            let mut chosen: Option<(u8, &String)> = None;
            for &len in &self.code_lengths {
                let len = len as usize;
                if len == 0 || i + len > bytes.len() {
                    continue;
                }
                let code = code_value(&bytes[i..i + len]);
                if !self.in_codespace(len as u8, code) {
                    continue;
                }
                if let Some(text) = self.map.get(&(len as u8, code)) {
                    chosen = Some((len as u8, text));
                    break;
                }
            }
            match chosen {
                Some((len, text)) => {
                    out.push_str(text);
                    i += len as usize;
                }
                None => {
                    // Advance by the longest plausible code so one
                    // unknown glyph yields one replacement char,
                    // not one per byte.
                    let step = self
                        .code_lengths
                        .iter()
                        .copied()
                        .find(|&len| {
                            let len = len as usize;
                            len > 0
                                && i + len <= bytes.len()
                                && self.in_codespace(len as u8, code_value(&bytes[i..i + len]))
                        })
                        .unwrap_or(1);
                    out.push('\u{fffd}');
                    i += step as usize;
                }
            }
        }
        out
    }

    fn in_codespace(&self, len: u8, code: u32) -> bool {
        // No declared codespace: any code of a mapped length is
        // plausible (some producers omit the section).
        self.codespaces.is_empty()
            || self
                .codespaces
                .iter()
                .any(|&(l, lo, hi)| l == len && (lo..=hi).contains(&code))
    }

    fn insert(&mut self, src: &[u8], dst_units: &[u16]) {
        if src.is_empty() || src.len() > 4 || dst_units.is_empty() {
            return;
        }
        if dst_units.len() > MAX_DST_UNITS || self.map.len() >= MAX_ENTRIES {
            return;
        }
        let len = src.len() as u8;
        if !self.code_lengths.contains(&len) {
            self.code_lengths.push(len);
            self.code_lengths.sort_unstable_by(|a, b| b.cmp(a));
        }
        self.map
            .insert((len, code_value(src)), String::from_utf16_lossy(dst_units));
    }
}

fn code_value(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |v, &b| (v << 8) | b as u32)
}

fn code_bytes(len: usize, value: u32) -> Vec<u8> {
    (0..len)
        .rev()
        .map(|shift| (value >> (shift * 8)) as u8)
        .collect()
}

/// UTF-16BE bytes -> code units (odd trailing byte dropped).
fn utf16_units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect()
}

/// Destination for `offset` into a sequential bfrange: the base
/// destination treated as a big-endian number over its UTF-16
/// code units, plus the offset (spec §9.10.3). Carry propagates
/// left, so <00FF> + 1 is <0100>; a surrogate-pair base advances
/// its low surrogate, which is how producers enumerate e.g.
/// emoji ranges.
fn dst_plus(base: &[u16], offset: u32) -> Vec<u16> {
    let mut units = base.to_vec();
    let mut carry = offset;
    for unit in units.iter_mut().rev() {
        let sum = *unit as u32 + (carry & 0xffff);
        *unit = (sum & 0xffff) as u16;
        carry = (carry >> 16) + (sum >> 16);
        if carry == 0 {
            break;
        }
    }
    units
}

// ------------------------------------------------------------ parsing

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Hex(Vec<u8>),
    Word(String),
    OpenArray,
    CloseArray,
}

fn tokenize(data: &[u8]) -> Vec<Tok> {
    let mut toks = Vec::new();
    let mut i = 0;
    while i < data.len() && toks.len() < MAX_TOKENS {
        match data[i] {
            b'%' => {
                while i < data.len() && data[i] != b'\n' {
                    i += 1;
                }
            }
            b'<' if data.get(i + 1) == Some(&b'<') => {
                // Dictionary brackets inside a CMap stream header
                // region; not part of the mapping grammar.
                toks.push(Tok::Word("<<".into()));
                i += 2;
            }
            b'>' if data.get(i + 1) == Some(&b'>') => {
                toks.push(Tok::Word(">>".into()));
                i += 2;
            }
            b'<' => {
                let end = data[i..]
                    .iter()
                    .position(|&c| c == b'>')
                    .map(|e| i + e)
                    .unwrap_or(data.len());
                let raw = &data[i + 1..end];
                let decoded = crate::scan::decode_hex_bytes(raw);
                toks.push(Tok::Hex(if decoded.len() > MAX_TOKEN_BYTES {
                    vec![0; MAX_TOKEN_BYTES + 1]
                } else {
                    decoded
                }));
                i = (end + 1).min(data.len());
            }
            b'(' => {
                // Literal-string destination (rare; spec says hex,
                // but a few producers emit UTF-16BE literals).
                let (bytes, used) = crate::scan::read_literal(data, i + 1);
                toks.push(Tok::Hex(if bytes.len() > MAX_TOKEN_BYTES {
                    vec![0; MAX_TOKEN_BYTES + 1]
                } else {
                    bytes
                }));
                i += 1 + used;
            }
            b'[' => {
                toks.push(Tok::OpenArray);
                i += 1;
            }
            b']' => {
                toks.push(Tok::CloseArray);
                i += 1;
            }
            b if b.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < data.len()
                    && !data[i].is_ascii_whitespace()
                    && !matches!(data[i], b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'%')
                {
                    i += 1;
                }
                if start == i {
                    i += 1; // stray delimiter byte; never spin
                } else {
                    toks.push(Tok::Word(
                        String::from_utf8_lossy(&data[start..i.min(start + 64)]).into_owned(),
                    ));
                }
            }
        }
    }
    toks
}

/// Parse a (already filter-decoded) ToUnicode CMap stream.
/// Malformed sections are skipped, never fatal: a partial map
/// still extracts the glyphs it does describe.
pub fn parse_cmap(data: &[u8]) -> ToUnicode {
    let toks = tokenize(data);
    let mut cmap = ToUnicode::default();
    let mut i = 0;
    while i < toks.len() {
        let section = match &toks[i] {
            Tok::Word(w) => w.as_str(),
            _ => {
                i += 1;
                continue;
            }
        };
        let end_word = match section {
            "begincodespacerange" => "endcodespacerange",
            "beginbfchar" => "endbfchar",
            "beginbfrange" => "endbfrange",
            _ => {
                i += 1;
                continue;
            }
        };
        i += 1;
        while i < toks.len() {
            if matches!(&toks[i], Tok::Word(w) if w == end_word) {
                i += 1;
                break;
            }
            match section {
                "begincodespacerange" => {
                    if let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi))) = (toks.get(i), toks.get(i + 1))
                    {
                        if !lo.is_empty()
                            && lo.len() <= 4
                            && lo.len() == hi.len()
                            && code_value(lo) <= code_value(hi)
                            && cmap.codespaces.len() < MAX_CODESPACES
                        {
                            let len = lo.len() as u8;
                            cmap.codespaces.push((len, code_value(lo), code_value(hi)));
                            if !cmap.code_lengths.contains(&len) {
                                cmap.code_lengths.push(len);
                                cmap.code_lengths.sort_unstable_by(|a, b| b.cmp(a));
                            }
                        }
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                "beginbfchar" => {
                    if let (Some(Tok::Hex(src)), Some(Tok::Hex(dst))) =
                        (toks.get(i), toks.get(i + 1))
                    {
                        let (src, dst) = (src.clone(), utf16_units(dst));
                        cmap.insert(&src, &dst);
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                _ => {
                    // beginbfrange: <lo> <hi> (<dst> | [<dst> ...])
                    let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi))) = (toks.get(i), toks.get(i + 1))
                    else {
                        i += 1;
                        continue;
                    };
                    let (lo, hi) = (lo.clone(), hi.clone());
                    i += 2;
                    if lo.is_empty() || lo.len() > 4 || lo.len() != hi.len() {
                        // Still consume the destination token(s).
                        i = skip_destination(&toks, i);
                        continue;
                    }
                    let (lo_v, hi_v) = (code_value(&lo), code_value(&hi));
                    match toks.get(i) {
                        Some(Tok::Hex(dst)) => {
                            let base = utf16_units(dst);
                            i += 1;
                            if hi_v < lo_v {
                                continue;
                            }
                            // Expand, bounded by the entry cap: a
                            // hostile range stops at the cap instead
                            // of looping billions of times.
                            let count = (hi_v - lo_v) as u64 + 1;
                            let room = MAX_ENTRIES.saturating_sub(cmap.map.len()) as u64;
                            for offset in 0..count.min(room) {
                                let src = code_bytes(lo.len(), lo_v + offset as u32);
                                cmap.insert(&src, &dst_plus(&base, offset as u32));
                            }
                        }
                        Some(Tok::OpenArray) => {
                            i += 1;
                            let mut code = lo_v;
                            while i < toks.len() {
                                match &toks[i] {
                                    Tok::Hex(dst) => {
                                        if code <= hi_v {
                                            let src = code_bytes(lo.len(), code);
                                            cmap.insert(&src, &utf16_units(dst));
                                        }
                                        code = code.saturating_add(1);
                                        i += 1;
                                    }
                                    Tok::CloseArray => {
                                        i += 1;
                                        break;
                                    }
                                    _ => break,
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    cmap
}

fn skip_destination(toks: &[Tok], mut i: usize) -> usize {
    match toks.get(i) {
        Some(Tok::Hex(_)) => i + 1,
        Some(Tok::OpenArray) => {
            i += 1;
            while i < toks.len() && toks[i] != Tok::CloseArray {
                i += 1;
            }
            (i + 1).min(toks.len())
        }
        _ => i,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = b"/CIDInit /ProcSet findresource begin\n\
        12 dict begin\nbegincmap\n\
        1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
        3 beginbfchar\n<0001> <0043>\n<0002> <0072>\n<0003> <00660069>\nendbfchar\n\
        2 beginbfrange\n<0010> <0012> <0061>\n<0020> <0022> [<03B1> <03B2> <03B3>]\nendbfrange\n\
        endcmap\nend\nend";

    #[test]
    fn bfchar_bfrange_and_ligature() {
        let cmap = parse_cmap(SAMPLE);
        assert_eq!(cmap.len(), 3 + 3 + 3);
        // "Cr" + fi ligature, then abc, then alpha beta gamma.
        assert_eq!(
            cmap.decode(&[0, 1, 0, 2, 0, 3]),
            "Crfi",
            "bfchar incl. multi-codepoint destination"
        );
        assert_eq!(cmap.decode(&[0, 0x10, 0, 0x11, 0, 0x12]), "abc");
        assert_eq!(
            cmap.decode(&[0, 0x20, 0, 0x21, 0, 0x22]),
            "\u{3b1}\u{3b2}\u{3b3}"
        );
    }

    #[test]
    fn unmapped_code_is_replacement_not_gibberish() {
        let cmap = parse_cmap(SAMPLE);
        assert_eq!(cmap.decode(&[0, 1, 0, 0x7f, 0, 2]), "C\u{fffd}r");
        // Odd trailing byte: one replacement, no panic/loop.
        assert_eq!(cmap.decode(&[0, 1, 0]), "C\u{fffd}");
    }

    #[test]
    fn surrogate_pair_destination() {
        let cmap = parse_cmap(
            b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
              1 beginbfchar <0001> <D83DDE00> endbfchar",
        );
        assert_eq!(cmap.decode(&[0, 1]), "\u{1f600}");
    }

    #[test]
    fn mixed_one_and_two_byte_codespace() {
        // Shift-JIS-flavoured: <00>-<80> single byte, <8100>-<FFFF> pair.
        let cmap = parse_cmap(
            b"2 begincodespacerange <00> <80> <8100> <FFFF> endcodespacerange \
              3 beginbfchar <41> <0061> <8141> <3042> <8142> <3044> endbfchar",
        );
        assert_eq!(
            cmap.decode(&[0x41, 0x81, 0x41, 0x41, 0x81, 0x42]),
            "a\u{3042}a\u{3044}"
        );
    }

    #[test]
    fn sequential_range_carry_and_cap() {
        let cmap = parse_cmap(
            b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
              1 beginbfrange <0001> <0003> <00FE> endbfrange",
        );
        assert_eq!(
            cmap.decode(&[0, 1, 0, 2, 0, 3]),
            "\u{fe}\u{ff}\u{100}",
            "destination increments with carry"
        );
        // Hostile range: capped, terminates, still usable.
        let cmap = parse_cmap(
            b"1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange \
              1 beginbfrange <00000000> <FFFFFFFF> <0041> endbfrange",
        );
        assert!(cmap.len() <= MAX_ENTRIES, "len {}", cmap.len());
        assert_eq!(cmap.decode(&[0, 0, 0, 0]), "A");
    }

    #[test]
    fn garbage_and_missing_codespace() {
        assert!(parse_cmap(b"not a cmap at all").is_empty());
        assert!(parse_cmap(b"").is_empty());
        // No codespace section: lengths inferred from bfchar srcs.
        let cmap = parse_cmap(b"1 beginbfchar <0001> <0058> endbfchar");
        assert_eq!(cmap.decode(&[0, 1]), "X");
    }

    #[test]
    fn token_flood_is_capped() {
        let mut data = Vec::new();
        for _ in 0..(MAX_TOKENS + 100_000) {
            data.extend_from_slice(b"<00> ");
        }
        assert_eq!(tokenize(&data).len(), MAX_TOKENS);
    }

    #[test]
    fn codespace_flood_is_capped() {
        let mut cmap_text = String::from("begincodespacerange\n");
        for i in 0..5000u32 {
            cmap_text.push_str(&format!("<{:04X}> <{:04X}>\n", i % 65536, i % 65536));
        }
        cmap_text.push_str("endcodespacerange\n1 beginbfchar <0001> <0041> endbfchar");
        let cmap = parse_cmap(cmap_text.as_bytes());
        assert!(cmap.codespaces.len() <= MAX_CODESPACES);
        assert_eq!(cmap.decode(&[0, 1]), "A");
    }
}

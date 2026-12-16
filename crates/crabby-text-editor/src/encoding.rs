//! Encoding + line-ending detection, decode and re-encode.
//!
//! Pure Rust, no dependencies. Honest scope:
//! - BOM-driven UTF-8 / UTF-16LE/BE / UTF-32LE/BE (the encodings
//!   Windows Notepad and PowerShell actually produce).
//! - Without a BOM: strict UTF-8 first; if that fails, a NUL-pattern
//!   heuristic for BOM-less UTF-16 (ASCII-heavy text), else
//!   Windows-1252 (a superset of Latin-1 for 0x80..=0x9F) — the
//!   fallback legacy Windows files need. We never guess CJK
//!   encodings (Shift-JIS/GBK/EUC): a wrong guess corrupts silently,
//!   so those bytes land in Windows-1252 visibly and the status bar
//!   says which encoding was chosen.
//! - Re-encoding preserves the detected encoding (and BOM) so a
//!   UTF-16LE PowerShell script stays UTF-16LE after save instead of
//!   being silently rewritten as UTF-8. Characters unrepresentable
//!   in Windows-1252 become `?` and are counted for the caller.

/// Text encoding a document was decoded from / will be saved as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Encoding {
    Utf8,
    /// UTF-8 with a byte-order mark (kept on save).
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Utf32Be,
    /// Legacy single-byte fallback (superset of Latin-1).
    Windows1252,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Utf32Le => "UTF-32 LE",
            Encoding::Utf32Be => "UTF-32 BE",
            Encoding::Windows1252 => "Windows-1252",
        }
    }

    fn bom(self) -> &'static [u8] {
        match self {
            Encoding::Utf8Bom => &[0xEF, 0xBB, 0xBF],
            Encoding::Utf16Le => &[0xFF, 0xFE],
            Encoding::Utf16Be => &[0xFE, 0xFF],
            Encoding::Utf32Le => &[0xFF, 0xFE, 0x00, 0x00],
            Encoding::Utf32Be => &[0x00, 0x00, 0xFE, 0xFF],
            Encoding::Utf8 | Encoding::Windows1252 => &[],
        }
    }
}

/// Dominant line ending found in a file. The editor normalises to
/// LF in memory and writes the detected ending back on save.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineEnding {
    Lf,
    CrLf,
    /// Old Mac OS classic; detected, preserved on save.
    Cr,
    /// More than one kind present; saves as the majority kind.
    Mixed,
}

impl LineEnding {
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
            LineEnding::Mixed => "Mixed EOL",
        }
    }

    /// The byte sequence written for each `\n` on save. `Mixed`
    /// resolves to the majority ending recorded at detection time
    /// via [`detect_line_ending`]'s companion counts; callers that
    /// only have the enum get LF (documented, deterministic).
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
            LineEnding::Lf | LineEnding::Mixed => "\n",
        }
    }
}

/// Count (CRLF, lone LF, lone CR) in decoded text.
pub fn line_ending_counts(text: &str) -> (usize, usize, usize) {
    let b = text.as_bytes();
    let (mut crlf, mut lf, mut cr) = (0, 0, 0);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\r' if b.get(i + 1) == Some(&b'\n') => {
                crlf += 1;
                i += 2;
            }
            b'\r' => {
                cr += 1;
                i += 1;
            }
            b'\n' => {
                lf += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    (crlf, lf, cr)
}

/// Classify line endings. No newline at all defaults to LF (the
/// editor's in-memory form; nothing to preserve).
pub fn detect_line_ending(text: &str) -> LineEnding {
    let (crlf, lf, cr) = line_ending_counts(text);
    let kinds = [crlf > 0, lf > 0, cr > 0].iter().filter(|&&k| k).count();
    if kinds > 1 {
        return LineEnding::Mixed;
    }
    if crlf > 0 {
        LineEnding::CrLf
    } else if cr > 0 {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    }
}

/// Majority ending, for saving a `Mixed` file in its dominant form.
pub fn majority_line_ending(text: &str) -> LineEnding {
    let (crlf, lf, cr) = line_ending_counts(text);
    if crlf >= lf && crlf >= cr && crlf > 0 {
        LineEnding::CrLf
    } else if cr > lf {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    }
}

/// Result of decoding raw file bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
    /// True when bytes had to be repaired (invalid sequences,
    /// unpaired surrogates, truncated units) — surfaced so the UI
    /// can warn instead of pretending the open was clean.
    pub had_errors: bool,
}

/// Detect + decode. Never fails: worst case is Windows-1252, which
/// maps every byte.
pub fn decode(bytes: &[u8]) -> Decoded {
    let (bom_encoding, body) = sniff_bom(bytes);
    // BOM-less UTF-16 ASCII is technically valid UTF-8 (full of
    // NULs), so the NUL-pattern heuristic must run before the
    // UTF-8 acceptance test.
    let encoding = match bom_encoding {
        Some(enc) => enc,
        None => match sniff_bomless_utf16(bytes) {
            Some(enc) => enc,
            None if std::str::from_utf8(bytes).is_ok() => Encoding::Utf8,
            None => Encoding::Windows1252,
        },
    };
    let raw = decode_as(body, encoding);
    let had_errors = decode_had_errors(body, encoding);
    let line_ending = detect_line_ending(&raw);
    Decoded {
        text: raw,
        encoding,
        line_ending,
        had_errors,
    }
}

fn sniff_bom(bytes: &[u8]) -> (Option<Encoding>, &[u8]) {
    // UTF-32 BOMs must be checked before UTF-16LE (FF FE prefix).
    if bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
        (Some(Encoding::Utf32Le), &bytes[4..])
    } else if bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        (Some(Encoding::Utf32Be), &bytes[4..])
    } else if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (Some(Encoding::Utf8Bom), &bytes[3..])
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        (Some(Encoding::Utf16Le), &bytes[2..])
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        (Some(Encoding::Utf16Be), &bytes[2..])
    } else {
        (None, bytes)
    }
}

/// BOM-less UTF-16 heuristic: in ASCII-heavy UTF-16LE every odd byte
/// is NUL and even bytes are not; BE is the mirror. Require a clear
/// majority over a sample so binary data is not misclaimed.
fn sniff_bomless_utf16(bytes: &[u8]) -> Option<Encoding> {
    if bytes.len() < 8 || bytes.len() % 2 != 0 {
        return None;
    }
    let sample = &bytes[..bytes.len().min(1024)];
    let pairs = sample.len() / 2;
    let le = (0..pairs)
        .filter(|&i| sample[2 * i] != 0 && sample[2 * i + 1] == 0)
        .count();
    let be = (0..pairs)
        .filter(|&i| sample[2 * i] == 0 && sample[2 * i + 1] != 0)
        .count();
    // At least 60% of pairs must look like ASCII UTF-16 units.
    if le * 5 >= pairs * 3 && le > be * 4 {
        Some(Encoding::Utf16Le)
    } else if be * 5 >= pairs * 3 && be > le * 4 {
        Some(Encoding::Utf16Be)
    } else {
        None
    }
}

fn decode_as(bytes: &[u8], enc: Encoding) -> String {
    match enc {
        Encoding::Utf8 | Encoding::Utf8Bom => String::from_utf8_lossy(bytes).into_owned(),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| {
                    if enc == Encoding::Utf16Le {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                })
                .collect();
            // decode_utf16 yields Err on unpaired surrogates;
            // substitute U+FFFD per bad unit (had_errors reports it).
            char::decode_utf16(units)
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        Encoding::Utf32Le | Encoding::Utf32Be => bytes
            .chunks_exact(4)
            .map(|c| {
                let v = if enc == Encoding::Utf32Le {
                    u32::from_le_bytes([c[0], c[1], c[2], c[3]])
                } else {
                    u32::from_be_bytes([c[0], c[1], c[2], c[3]])
                };
                char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER)
            })
            .collect(),
        Encoding::Windows1252 => bytes.iter().map(|&b| cp1252_char(b)).collect(),
    }
}

fn decode_had_errors(bytes: &[u8], enc: Encoding) -> bool {
    match enc {
        Encoding::Utf8 | Encoding::Utf8Bom => std::str::from_utf8(bytes).is_err(),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            if bytes.len() % 2 != 0 {
                return true;
            }
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| {
                    if enc == Encoding::Utf16Le {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                })
                .collect();
            char::decode_utf16(units).any(|r| r.is_err())
        }
        Encoding::Utf32Le | Encoding::Utf32Be => {
            bytes.len() % 4 != 0
                || bytes.chunks_exact(4).any(|c| {
                    let v = if enc == Encoding::Utf32Le {
                        u32::from_le_bytes([c[0], c[1], c[2], c[3]])
                    } else {
                        u32::from_be_bytes([c[0], c[1], c[2], c[3]])
                    };
                    char::from_u32(v).is_none()
                })
        }
        Encoding::Windows1252 => false,
    }
}

/// Windows-1252 byte -> char. 0x80..=0x9F use the CP1252 printable
/// mappings; the five undefined slots map to the C1 control itself
/// (WHATWG behaviour), so round-tripping is lossless.
fn cp1252_char(b: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}',
        '\u{017D}', '\u{008F}', '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}',
        '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
    ];
    match b {
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

fn cp1252_byte(c: char) -> Option<u8> {
    if (c as u32) < 0x80 || (0xA0..=0xFF).contains(&(c as u32)) {
        return Some(c as u8);
    }
    (0x80u8..=0x9F).find(|&b| cp1252_char(b) == c)
}

/// Encode `text` (LF line endings, in-memory form) back to bytes in
/// `enc` with `eol` line endings. Returns (bytes, lossy_count) where
/// lossy_count is characters replaced by `?` (Windows-1252 only).
pub fn encode(text: &str, enc: Encoding, eol: LineEnding) -> (Vec<u8>, usize) {
    let mut out = enc.bom().to_vec();
    let mut lossy = 0usize;
    let eol = eol.as_str();
    // Expand LF to the target ending first (text is LF-normalised;
    // a stray CR is content and passes through untouched).
    let expanded: String = if eol == "\n" {
        text.to_string()
    } else {
        text.replace('\n', eol)
    };
    match enc {
        Encoding::Utf8 | Encoding::Utf8Bom => out.extend_from_slice(expanded.as_bytes()),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let mut buf = [0u16; 2];
            for c in expanded.chars() {
                for unit in c.encode_utf16(&mut buf) {
                    let bytes = if enc == Encoding::Utf16Le {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    };
                    out.extend_from_slice(&bytes);
                }
            }
        }
        Encoding::Utf32Le | Encoding::Utf32Be => {
            for c in expanded.chars() {
                let bytes = if enc == Encoding::Utf32Le {
                    (c as u32).to_le_bytes()
                } else {
                    (c as u32).to_be_bytes()
                };
                out.extend_from_slice(&bytes);
            }
        }
        Encoding::Windows1252 => {
            for c in expanded.chars() {
                match cp1252_byte(c) {
                    Some(b) => out.push(b),
                    None => {
                        out.push(b'?');
                        lossy += 1;
                    }
                }
            }
        }
    }
    (out, lossy)
}

/// Heuristic binary check on *decoded* text: NUL or a high share of
/// C0 controls (tab/newline/CR/FF excepted) means "not text",
/// regardless of which encoding claimed it.
pub fn looks_binary(text: &str) -> bool {
    if text.contains('\0') {
        return true;
    }
    let total = text.chars().count();
    if total == 0 {
        return false;
    }
    let controls = text
        .chars()
        .filter(|&c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\u{000C}'))
        .count();
    controls * 10 > total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_and_bom() {
        let d = decode("héllo\n".as_bytes());
        assert_eq!(d.encoding, Encoding::Utf8);
        assert_eq!(d.text, "héllo\n");
        assert!(!d.had_errors);
        let d = decode(&[0xEF, 0xBB, 0xBF, b'a', b'\n']);
        assert_eq!(d.encoding, Encoding::Utf8Bom);
        assert_eq!(d.text, "a\n");
        // Round-trip keeps the BOM.
        let (bytes, lossy) = encode("a\n", Encoding::Utf8Bom, LineEnding::Lf);
        assert_eq!(bytes, [0xEF, 0xBB, 0xBF, b'a', b'\n']);
        assert_eq!(lossy, 0);
    }

    #[test]
    fn utf16le_powershell_style_round_trip() {
        // What PowerShell 5.1 `Out-File` writes: UTF-16LE + BOM + CRLF.
        let (bytes, lossy) = encode("Get-ChildItem\n🦀\n", Encoding::Utf16Le, LineEnding::CrLf);
        assert_eq!(lossy, 0);
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        let d = decode(&bytes);
        assert_eq!(d.encoding, Encoding::Utf16Le);
        assert_eq!(d.text, "Get-ChildItem\r\n🦀\r\n");
        assert_eq!(d.line_ending, LineEnding::CrLf);
        assert!(!d.had_errors);
    }

    #[test]
    fn utf16be_and_utf32_boms_not_confused() {
        let (bytes, _) = encode("ab\n", Encoding::Utf16Be, LineEnding::Lf);
        assert_eq!(decode(&bytes).encoding, Encoding::Utf16Be);
        assert_eq!(decode(&bytes).text, "ab\n");
        // FF FE 00 00 is UTF-32LE, not UTF-16LE + NUL.
        let (bytes, _) = encode("ab\n", Encoding::Utf32Le, LineEnding::Lf);
        let d = decode(&bytes);
        assert_eq!(d.encoding, Encoding::Utf32Le);
        assert_eq!(d.text, "ab\n");
        let (bytes, _) = encode("ab\n", Encoding::Utf32Be, LineEnding::Lf);
        assert_eq!(decode(&bytes).encoding, Encoding::Utf32Be);
    }

    #[test]
    fn bomless_utf16_heuristic_and_windows1252_fallback() {
        // BOM-less UTF-16LE ASCII.
        let mut bytes = Vec::new();
        for c in "hello world\nsecond line\n".chars() {
            bytes.extend_from_slice(&(c as u16).to_le_bytes());
        }
        let d = decode(&bytes);
        assert_eq!(d.encoding, Encoding::Utf16Le);
        assert_eq!(d.text, "hello world\nsecond line\n");
        // Legacy Windows text: smart quotes + é in CP1252, invalid UTF-8.
        let d = decode(&[0x93, b'c', b'a', b'f', 0xE9, 0x94, b'\n']);
        assert_eq!(d.encoding, Encoding::Windows1252);
        assert_eq!(d.text, "\u{201C}café\u{201D}\n");
        // Round-trip is byte-identical.
        let (back, lossy) = encode(&d.text, Encoding::Windows1252, LineEnding::Lf);
        assert_eq!(back, [0x93, b'c', b'a', b'f', 0xE9, 0x94, b'\n']);
        assert_eq!(lossy, 0);
        // Unrepresentable char is counted, not silently dropped.
        let (back, lossy) = encode("🦀", Encoding::Windows1252, LineEnding::Lf);
        assert_eq!(back, b"?");
        assert_eq!(lossy, 1);
    }

    #[test]
    fn damaged_input_reports_errors() {
        // Unpaired high surrogate in UTF-16LE.
        let d = decode(&[0xFF, 0xFE, 0x00, 0xD8, 0x61, 0x00]);
        assert_eq!(d.encoding, Encoding::Utf16Le);
        assert!(d.had_errors);
        assert!(d.text.contains(char::REPLACEMENT_CHARACTER));
        // Invalid UTF-8 behind a UTF-8 BOM.
        let d = decode(&[0xEF, 0xBB, 0xBF, 0xFF, 0x41]);
        assert!(d.had_errors);
        // Odd trailing byte in UTF-16.
        let d = decode(&[0xFF, 0xFE, 0x61, 0x00, 0x62]);
        assert!(d.had_errors);
    }

    #[test]
    fn line_endings_classified() {
        assert_eq!(detect_line_ending("a\nb\n"), LineEnding::Lf);
        assert_eq!(detect_line_ending("a\r\nb\r\n"), LineEnding::CrLf);
        assert_eq!(detect_line_ending("a\rb\r"), LineEnding::Cr);
        assert_eq!(detect_line_ending("a\r\nb\n"), LineEnding::Mixed);
        assert_eq!(detect_line_ending("no newline"), LineEnding::Lf);
        assert_eq!(majority_line_ending("a\r\nb\r\nc\n"), LineEnding::CrLf);
        assert_eq!(line_ending_counts("a\r\nb\nc\rd"), (1, 1, 1));
    }

    #[test]
    fn binary_detection_on_decoded_text() {
        assert!(looks_binary("a\0b"));
        assert!(looks_binary("\u{1}\u{2}\u{3}\u{4}text"));
        assert!(!looks_binary("plain\ttext\nwith lines\r\n"));
        assert!(!looks_binary(""));
    }
}

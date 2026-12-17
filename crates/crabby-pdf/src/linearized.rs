//! Linearized ("Fast Web View") dictionary validation
//! (ISO 32000 Annex F).
//!
//! A linearized file puts a linearization parameter dictionary
//! in its first indirect object (entirely within the first
//! 1024 bytes), followed immediately by the first-page
//! cross-reference section — a single subsection with no free
//! entries — the hint stream and the first page's objects;
//! the main cross-reference section (single subsection from
//! object 0, remaining objects only) sits at the end.
//! `startxref` points at the *first-page* section, its
//! trailer `/Prev` points at the main section, and `/T` is
//! the offset of the main table's first entry. Nothing in the
//! dictionary is needed to *read* the document — the xref
//! chain already merges both sections — but a stale or wrong
//! dictionary is exactly what breaks byte-range ("fast web
//! view") readers, and an incrementally updated linearized
//! file keeps the old dictionary while `/L` and `/T` no longer
//! describe the file. So the dictionary is validated and every
//! inconsistency is reported as an honest warning; warnings
//! never block opening, because the document itself may be
//! perfectly readable through the normal xref chain.
//!
//! Checked here: the dictionary really is the first object,
//! `/Linearized` version, `/L` against the actual file length,
//! `/H` hint-stream bounds and that it points at a stream
//! object carrying `/S`, `/O`/`/E`/`/N`/`/T` presence and
//! bounds, `/T` locating the main section's first entry,
//! `startxref` pointing at the first-page section, that
//! section immediately following the dictionary with the
//! Annex F single-subsection/no-free-entries shape, and its
//! trailer `/Prev` pointing at the main section. The scan
//! layer additionally cross-checks `/O` and `/N` against the
//! resolved page tree (see
//! [`Linearization::cross_check_pages`]) and reads either
//! section directly when the xref chain never reaches it.
//!
//! Honest scope: hint-stream *contents* (page/shared/outline
//! hint tables) are not decoded or validated, and `/H`'s
//! length is bounds-checked only — producers differ on whether
//! it counts the stream data alone, so an equality check
//! against the hint dictionary's `/Length` would false-warn.

/// A linearization parameter dictionary and everything found
/// wrong with it. `None` from [`validate_linearized`] means
/// the file does not claim to be linearized at all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Linearization {
    /// Object number of the linearization dictionary.
    pub dict_object: u32,
    /// `/Linearized` version token (spec defines `1.0`).
    pub version: Option<String>,
    /// `/L`: declared file length in bytes.
    pub file_length: Option<usize>,
    /// `/H[0]`: byte offset of the primary hint stream object.
    pub hint_offset: Option<usize>,
    /// `/H[1]`: declared hint stream length in bytes.
    pub hint_length: Option<usize>,
    /// `/O`: object number of the first page's page dictionary.
    pub first_page_object: Option<u32>,
    /// `/E`: byte offset of the end of the first-page section.
    pub first_page_end: Option<usize>,
    /// `/N`: declared number of pages.
    pub page_count: Option<usize>,
    /// `/T`: byte offset of the first entry of the main
    /// cross-reference table (or of the main cross-reference
    /// stream object), as declared.
    pub main_xref_offset: Option<usize>,
    /// Byte offset of the main cross-reference section itself
    /// (its `xref` keyword or stream object), derived from
    /// `/T`, when `/T` actually locates one.
    pub main_section_offset: Option<usize>,
    /// Byte offset of the first-page cross-reference section
    /// (immediately after the linearization dictionary), when
    /// one is actually there.
    pub first_xref_offset: Option<usize>,
    /// Every inconsistency found, in check order. Empty means
    /// the dictionary accurately describes this file.
    pub warnings: Vec<String>,
}

impl Linearization {
    pub fn is_clean(&self) -> bool {
        self.warnings.is_empty()
    }

    /// Cross-check `/O` and `/N` against the resolved page
    /// tree (page object numbers in display order). Called by
    /// the scan/document layers once pages are known; a no-op
    /// when no pages resolved, since the scan error already
    /// covers that failure.
    pub(crate) fn cross_check_pages(&mut self, page_objects: &[u32]) {
        if page_objects.is_empty() {
            return;
        }
        if let Some(o) = self.first_page_object {
            if o != page_objects[0] {
                self.warnings.push(format!(
                    "linearization /O names object {o} as the first page, \
                     but the page tree's first page is object {}",
                    page_objects[0]
                ));
            }
        }
        if let Some(n) = self.page_count {
            if n != page_objects.len() {
                self.warnings.push(format!(
                    "linearization /N declares {n} page(s), \
                     but the page tree has {}",
                    page_objects.len()
                ));
            }
        }
    }
}

/// Validate the linearization dictionary of `data`, when the
/// file claims to be linearized (its first indirect object
/// carries `/Linearized`). A `/Linearized` key in any later
/// object is not a linearization claim and returns `None`.
pub fn validate_linearized(data: &[u8]) -> Option<Linearization> {
    let (dict_object, dict, dict_end) = first_object_dict(data)?;
    find_key(&dict, "/Linearized")?;
    let mut lin = Linearization {
        dict_object,
        ..Linearization::default()
    };
    let mut warn = |msg: String| lin.warnings.push(msg);

    // /Linearized version.
    lin.version = dict_value_token(&dict, "Linearized");
    match lin.version.as_deref() {
        Some("1.0") => {}
        Some(other) => warn(format!(
            "linearization version is {other}, the spec defines 1.0"
        )),
        None => warn("linearization dictionary has no /Linearized version".into()),
    }

    // /L against the actual length. A mismatch is the classic
    // stale-after-incremental-update (or truncated) signature.
    lin.file_length = dict_number(&dict, "L");
    match lin.file_length {
        Some(l) if l == data.len() => {}
        Some(l) => warn(format!(
            "linearization /L declares {l} bytes but the file is {} bytes \
             (stale after an incremental update, or truncated)",
            data.len()
        )),
        None => warn("linearization dictionary is missing /L (file length)".into()),
    }

    // /H [offset length] of the primary hint stream.
    match dict_int_pair(&dict, "H") {
        Some((offset, length)) => {
            lin.hint_offset = Some(offset);
            lin.hint_length = Some(length);
            if offset >= data.len() || offset.saturating_add(length) > data.len() {
                warn(format!(
                    "linearization /H hint stream [{offset} {length}] \
                     is outside the {}-byte file",
                    data.len()
                ));
            } else {
                match object_dict_at(data, offset) {
                    Some(hint_dict) if find_key(&hint_dict, "/S").is_some() => {}
                    Some(_) => warn(format!(
                        "linearization /H points at byte {offset}, whose \
                         dictionary has no /S hint-stream entry"
                    )),
                    None => warn(format!(
                        "linearization /H points at byte {offset}, \
                         which is not an indirect object"
                    )),
                }
            }
        }
        None => warn("linearization dictionary is missing /H (hint stream)".into()),
    }

    // /O first page object, /E end of first-page section,
    // /N page count, /T main cross-reference offset.
    lin.first_page_object = dict_number(&dict, "O").and_then(|n| u32::try_from(n).ok());
    match lin.first_page_object {
        Some(0) | None => {
            warn("linearization dictionary is missing a usable /O (first page object)".into());
            lin.first_page_object = None;
        }
        Some(_) => {}
    }
    lin.first_page_end = dict_number(&dict, "E");
    match lin.first_page_end {
        Some(e) if e == 0 || e > data.len() => warn(format!(
            "linearization /E {e} is outside the {}-byte file",
            data.len()
        )),
        Some(e) => {
            if let Some(h) = lin.hint_offset {
                if e <= h {
                    warn(format!(
                        "linearization /E {e} ends the first-page section \
                         at or before the hint stream at {h}"
                    ));
                }
            }
        }
        None => warn("linearization dictionary is missing /E (end of first-page section)".into()),
    }
    lin.page_count = dict_number(&dict, "N");
    match lin.page_count {
        Some(0) | None => {
            warn("linearization dictionary is missing a usable /N (page count)".into());
            lin.page_count = None;
        }
        Some(_) => {}
    }
    // Annex F: the dictionary lies entirely within the first
    // 1024 bytes, so a byte-range reader finds it in the
    // first fetch.
    if dict_end > 1024 {
        warn(format!(
            "linearization dictionary ends at byte {dict_end},              past the first 1024 bytes Annex F allows"
        ));
    }
    lin.main_xref_offset = dict_number(&dict, "T");
    match lin.main_xref_offset {
        Some(t) if t >= data.len() => warn(format!(
            "linearization /T {t} is outside the {}-byte file",
            data.len()
        )),
        Some(t) => {
            // /T is the offset of the main table's first entry
            // (or of the main xref stream object); derive the
            // section offset from it.
            lin.main_section_offset = main_section_offset(data, t);
            if lin.main_section_offset.is_none() {
                warn(format!(
                    "linearization /T {t} does not locate the first entry \
                     of a main cross-reference table or stream"
                ));
            } else if let Some(main) = lin.main_section_offset {
                if let Some((subsections, first_start, _)) = table_shape(data, main) {
                    if subsections != 1 || first_start != 0 {
                        warn(format!(
                            "main cross-reference table has {subsections} \
                             subsection(s) starting at object {first_start}; \
                             Annex F requires a single subsection from object 0"
                        ));
                    }
                }
            }
            if let Some(e) = lin.first_page_end {
                if e > t {
                    warn(format!(
                        "linearization /E {e} is past the main \
                         cross-reference section at /T {t}"
                    ));
                }
            }
        }
        None => warn("linearization dictionary is missing /T (main cross-reference offset)".into()),
    }

    // The first-page cross-reference section immediately
    // follows the linearization dictionary (Annex F.3): a
    // single subsection with no free entries, its trailer
    // /Prev pointing at the main section, and startxref
    // pointing at it.
    let mut pos = dict_end;
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos < data.len() && points_at_xref(data, pos) {
        lin.first_xref_offset = Some(pos);
        if let Some((subsections, _, free)) = table_shape(data, pos) {
            if subsections != 1 || free > 0 {
                warn(format!(
                    "first-page cross-reference table has {subsections} \
                     subsection(s) and {free} free entr{}; Annex F \
                     requires a single subsection with no free entries",
                    if free == 1 { "y" } else { "ies" }
                ));
            }
        }
        if let (Some(prev), Some(main)) = (section_prev(data, pos), lin.main_section_offset) {
            if prev != main {
                warn(format!(
                    "first-page cross-reference trailer /Prev is {prev}, \
                     but the main section located by /T is at {main}"
                ));
            }
        }
        if let Some(startxref) = last_startxref(data) {
            if startxref != pos {
                warn(format!(
                    "startxref is {startxref} but the first-page \
                     cross-reference section is at {pos} (the file was \
                     incrementally updated after linearization, or \
                     startxref does not follow Annex F)"
                ));
            }
        }
    } else {
        warn(
            "no first-page cross-reference section immediately after \
             the linearization dictionary"
                .into(),
        );
    }
    Some(lin)
}

// ---------------------------------------------------------- parsing helpers

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The file's first indirect object: (number, dictionary text,
/// offset just past `endobj`). Only the head of the file is
/// searched — a linearization dictionary must be the first
/// object, right after the header.
fn first_object_dict(data: &[u8]) -> Option<(u32, String, usize)> {
    let window = data.len().min(4096);
    let mut i = 0;
    while i < window {
        if data[i].is_ascii_digit() && (i == 0 || matches!(data[i - 1], b'\n' | b'\r')) {
            if let Some((num, body_start)) = parse_obj_header(&data[i..]) {
                let body = &data[i + body_start..];
                let end = find_bytes(body, b"endobj")?;
                let dict = latin1(&body[..end]);
                return Some((num, dict, i + body_start + end + "endobj".len()));
            }
        }
        i += 1;
    }
    None
}

/// Dictionary text of the indirect object at an exact offset.
fn object_dict_at(data: &[u8], offset: usize) -> Option<String> {
    let (_, body_start) = parse_obj_header(data.get(offset..)?)?;
    let body = &data[offset + body_start..];
    let end = find_bytes(body, b"endobj")?;
    Some(latin1(&body[..end]))
}

fn parse_obj_header(s: &[u8]) -> Option<(u32, usize)> {
    let text = latin1(&s[..s.len().min(64)]);
    let mut parts = text.split_whitespace();
    let num: u32 = parts.next()?.parse().ok()?;
    let _gen: u32 = parts.next()?.parse().ok()?;
    if parts.next()? != "obj" {
        return None;
    }
    let pos = find_bytes(s, b"obj")? + 3;
    let mut idx = pos;
    while idx < s.len() && matches!(s[idx], b' ' | b'\t' | b'\r' | b'\n') {
        idx += 1;
    }
    Some((num, idx))
}

/// True when `offset` starts a cross-reference table (`xref`)
/// or an indirect cross-reference stream object (`/Type /XRef`
/// or a `/W` entry array in its dictionary).
fn points_at_xref(data: &[u8], offset: usize) -> bool {
    if offset >= data.len() {
        return false;
    }
    let mut pos = offset;
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if data[pos..].starts_with(b"xref") {
        return true;
    }
    match object_dict_at(data, pos) {
        Some(dict) => dict.contains("/XRef") || find_key(&dict, "/W").is_some(),
        None => false,
    }
}

/// Section offset (`xref` keyword or stream object) for a
/// `/T` value: `/T` itself when it points at a section, or
/// the `xref` keyword just before it when `/T` points at the
/// main table's first entry (the Annex F definition), with
/// only a subsection header between keyword and entry.
fn main_section_offset(data: &[u8], t: usize) -> Option<usize> {
    if points_at_xref(data, t) {
        let mut pos = t;
        while pos < data.len() && data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        return Some(pos);
    }
    let window_start = t.saturating_sub(64);
    let window = &data[window_start..t];
    let rel = window.windows(4).rposition(|w| w == b"xref")?;
    let between = &window[rel + 4..];
    // Between keyword and first entry: whitespace and the
    // subsection header's two integers, nothing else.
    if between
        .iter()
        .all(|b| b.is_ascii_whitespace() || b.is_ascii_digit())
        && between.iter().filter(|b| b.is_ascii_digit()).count() >= 2
    {
        Some(window_start + rel)
    } else {
        None
    }
}

/// Shape of a classic cross-reference table at `offset`:
/// (subsection count, first subsection's start object, free
/// entry count). `None` for an xref stream or an unparseable
/// table — shape checks only apply to tables.
fn table_shape(data: &[u8], offset: usize) -> Option<(usize, usize, usize)> {
    let mut pos = offset;
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if !data[pos..].starts_with(b"xref") {
        return None;
    }
    pos += 4;
    let mut subsections = 0usize;
    let mut first_start = 0usize;
    let mut free = 0usize;
    loop {
        let (tok, next) = next_token(data, pos)?;
        pos = next;
        if tok == "trailer" {
            return Some((subsections, first_start, free));
        }
        let start: usize = tok.parse().ok()?;
        let (count_tok, next) = next_token(data, pos)?;
        pos = next;
        let count: usize = count_tok.parse().ok()?;
        if count > 4_000_000 {
            return None;
        }
        if subsections == 0 {
            first_start = start;
        }
        subsections += 1;
        for _ in 0..count {
            let (_off, n1) = next_token(data, pos)?;
            let (_gen, n2) = next_token(data, n1)?;
            let (kind, n3) = next_token(data, n2)?;
            pos = n3;
            if kind == "f" {
                free += 1;
            }
        }
    }
}

/// Whitespace-delimited token at/after `pos`.
fn next_token(data: &[u8], mut pos: usize) -> Option<(String, usize)> {
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos >= data.len() {
        return None;
    }
    let start = pos;
    while pos < data.len() && !data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    Some((latin1(&data[start..pos]), pos))
}

/// `/Prev` of the cross-reference section at `offset`: the
/// trailer dictionary of a table, or the stream dictionary of
/// an xref stream. Bounded search so a missing trailer cannot
/// scan the whole file.
fn section_prev(data: &[u8], offset: usize) -> Option<usize> {
    if offset >= data.len() {
        return None;
    }
    let mut pos = offset;
    while pos < data.len() && data[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if data[pos..].starts_with(b"xref") {
        let window = &data[pos..data.len().min(pos + 1_048_576)];
        let trailer_at = find_bytes(window, b"trailer")?;
        let text = latin1(&window[trailer_at..]);
        let dict_at = text.find("<<")?;
        let (dict, _) = extract_balanced_dict(&text[dict_at..])?;
        dict_number(dict, "Prev")
    } else {
        let dict = object_dict_at(data, pos)?;
        dict_number(&dict, "Prev")
    }
}

fn last_startxref(data: &[u8]) -> Option<usize> {
    let mut from = 0;
    let mut last = None;
    while let Some(rel) = find_bytes(&data[from..], b"startxref") {
        let at = from + rel + "startxref".len();
        let text = latin1(&data[at..data.len().min(at + 32)]);
        if let Some(tok) = text.split_whitespace().next() {
            if let Ok(offset) = tok.parse::<usize>() {
                last = Some(offset);
            }
        }
        from = at;
    }
    last
}

/// Byte offset of `/Key` as a whole name token.
fn find_key(dict: &str, key: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(rel) = dict[from..].find(key) {
        let pos = from + rel;
        let after = dict[pos + key.len()..].chars().next();
        match after {
            None => return Some(pos),
            Some(c) if c.is_whitespace() || matches!(c, '[' | '<' | '(' | '/' | '>') => {
                return Some(pos)
            }
            _ => from = pos + key.len(),
        }
    }
    None
}

fn dict_number(dict: &str, key: &str) -> Option<usize> {
    let pos = find_key(dict, &format!("/{key}"))?;
    let rest = dict[pos + key.len() + 1..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn dict_value_token(dict: &str, key: &str) -> Option<String> {
    let pos = find_key(dict, &format!("/{key}"))?;
    dict[pos + key.len() + 1..]
        .split_whitespace()
        .next()
        .map(|t| t.trim_end_matches(['>', '/']).to_string())
}

/// `/Key [a b]` as a pair of integers.
fn dict_int_pair(dict: &str, key: &str) -> Option<(usize, usize)> {
    let pos = find_key(dict, &format!("/{key}"))?;
    let rest = dict[pos + key.len() + 1..].trim_start();
    let arr = rest.strip_prefix('[')?;
    let end = arr.find(']')?;
    let nums: Vec<usize> = arr[..end]
        .split_whitespace()
        .map(|t| t.parse::<usize>().ok())
        .collect::<Option<Vec<_>>>()?;
    match nums.as_slice() {
        [a, b] => Some((*a, *b)),
        _ => None,
    }
}

/// Balanced `<< ... >>` at the start of `s` (literal strings
/// skipped as units). Same contract as the scan layer's.
fn extract_balanced_dict(s: &str) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    if !s.starts_with("<<") {
        return None;
    }
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => {
                i += 1;
                let mut string_depth = 1usize;
                while i < bytes.len() && string_depth > 0 {
                    match bytes[i] {
                        b'\\' => i += 1,
                        b'(' => string_depth += 1,
                        b')' => string_depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') => {
                depth += 1;
                i += 2;
            }
            b'>' if bytes.get(i + 1) == Some(&b'>') => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return Some((&s[..i], i));
                }
            }
            b'<' => {
                while i < bytes.len() && bytes[i] != b'>' {
                    i += 1;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replace the fixed-width digits after `key` in the
    /// linearization dictionary with `value` (same width, so
    /// no offset in the file shifts).
    fn patch_lin_number(pdf: &mut [u8], key: &str, value: usize) {
        // Byte offsets, not string indices: the binary header
        // comment makes latin-1/lossy string indices drift.
        let at = find_bytes(pdf, key.as_bytes()).unwrap() + key.len();
        let digits_start = at
            + pdf[at..]
                .iter()
                .take_while(|b| b.is_ascii_whitespace())
                .count();
        let width = pdf[digits_start..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let patched = format!("{value:0width$}");
        assert_eq!(patched.len(), width, "value must fit the field");
        pdf[digits_start..digits_start + width].copy_from_slice(patched.as_bytes());
    }

    #[test]
    fn sample_linearization_is_clean() {
        let pdf = crate::sample::linearized_sample_pdf();
        let lin = validate_linearized(&pdf).expect("linearized sample");
        assert!(lin.is_clean(), "{:?}", lin.warnings);
        assert_eq!(lin.dict_object, 6);
        assert_eq!(lin.version.as_deref(), Some("1.0"));
        assert_eq!(lin.file_length, Some(pdf.len()));
        assert_eq!(lin.first_page_object, Some(9));
        assert_eq!(lin.page_count, Some(2));
        assert!(lin.hint_offset.is_some() && lin.hint_length == Some(64));
        assert!(lin.first_xref_offset.is_some());
        assert!(lin.main_xref_offset.unwrap() > lin.first_xref_offset.unwrap());
        assert!(lin.first_page_end.unwrap() < lin.main_xref_offset.unwrap());
    }

    #[test]
    fn non_linearized_files_claim_nothing() {
        assert!(validate_linearized(&crate::sample::sample_pdf()).is_none());
        assert!(validate_linearized(&crate::sample::compressed_sample_pdf()).is_none());
        assert!(validate_linearized(&crate::sample::hybrid_sample_pdf()).is_none());
        assert!(validate_linearized(b"not a pdf").is_none());
    }

    #[test]
    fn stale_length_and_main_xref_are_warnings() {
        // Incremental update appended after linearization: /L
        // and startxref no longer describe the linearized
        // layout.
        let mut pdf = crate::sample::linearized_sample_pdf();
        let first_xref = validate_linearized(&pdf)
            .unwrap()
            .first_xref_offset
            .unwrap();
        let update_at = pdf.len();
        pdf.extend_from_slice(b"5 0 obj\n<< /Title (Updated title) >>\nendobj\n");
        let xref_at = pdf.len();
        pdf.extend_from_slice(
            format!(
                "xref\n5 1\n{update_at:010} 00000 n \n\
                 trailer\n<< /Size 13 /Root 7 0 R /Info 5 0 R /Prev {first_xref} >>\n\
                 startxref\n{xref_at}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let lin = validate_linearized(&pdf).unwrap();
        assert!(
            lin.warnings.iter().any(|w| w.contains("/L declares")),
            "{:?}",
            lin.warnings
        );
        assert!(
            lin.warnings.iter().any(|w| w.contains("startxref")),
            "{:?}",
            lin.warnings
        );
    }

    #[test]
    fn wrong_hint_first_page_and_page_count_are_warnings() {
        let mut pdf = crate::sample::linearized_sample_pdf();
        patch_lin_number(&mut pdf, "/H [", 999_999);
        let lin = validate_linearized(&pdf).unwrap();
        assert!(
            lin.warnings.iter().any(|w| w.contains("/H")),
            "{:?}",
            lin.warnings
        );

        let mut pdf = crate::sample::linearized_sample_pdf();
        patch_lin_number(&mut pdf, "/T ", 20);
        let lin = validate_linearized(&pdf).unwrap();
        assert!(
            lin.warnings.iter().any(|w| w.contains("/T")),
            "{:?}",
            lin.warnings
        );

        // /O and /N are cross-checked against the page tree.
        let mut lin = validate_linearized(&crate::sample::linearized_sample_pdf()).unwrap();
        lin.cross_check_pages(&[9, 1]);
        assert!(lin.is_clean(), "{:?}", lin.warnings);
        let mut pdf = crate::sample::linearized_sample_pdf();
        patch_lin_number(&mut pdf, "/O ", 8);
        patch_lin_number(&mut pdf, "/N ", 7);
        let mut lin = validate_linearized(&pdf).unwrap();
        lin.cross_check_pages(&[9, 1]);
        assert!(
            lin.warnings.iter().any(|w| w.contains("/O names object 8")),
            "{:?}",
            lin.warnings
        );
        assert!(
            lin.warnings.iter().any(|w| w.contains("/N declares 7")),
            "{:?}",
            lin.warnings
        );
    }
}

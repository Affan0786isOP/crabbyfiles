//! Lightweight PDF structure scan for the parts the render
//! crate's `PdfDocument` does not expose: outline/bookmarks,
//! Info metadata and extractable page text for search.
//!
//! Honest scope: this scans *uncompressed* indirect objects
//! (`N G obj ... endobj`). Page rendering itself is delegated
//! to `render::PdfDocument`, which handles xref streams, object
//! streams, filters and fonts properly. Consequences:
//! - PDFs that hide catalog/outline/page objects inside object
//!   streams still render, but may show no outline and no
//!   searchable text here (reported via `Scan::complete`).
//! - Text extraction reads literal/hex strings in content
//!   streams (FlateDecode via the render crate's own inflate).
//!   It does not apply ToUnicode CMaps, so CID-keyed fonts can
//!   extract as gibberish; standard Type1/TrueType WinAnsi text
//!   (the common case) extracts cleanly.

use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutlineItem {
    pub title: String,
    /// Zero-based page index, when the destination resolves.
    pub page: Option<usize>,
    pub depth: usize,
    pub children: Vec<OutlineItem>,
}

impl OutlineItem {
    /// Flatten depth-first (sidebar display order).
    pub fn flatten<'a>(items: &'a [OutlineItem], out: &mut Vec<&'a OutlineItem>) {
        for item in items {
            out.push(item);
            Self::flatten(&item.children, out);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub title: Option<String>,
    pub author: Option<String>,
    pub outline: Vec<OutlineItem>,
    /// Extracted text per page, in page order (may be shorter
    /// than the rendered page count when objects are compressed).
    pub page_texts: Vec<String>,
    /// Page object numbers in display order.
    pub page_objects: Vec<u32>,
    /// True when the scan found a catalog and a page tree.
    pub complete: bool,
}

struct Object {
    dict: String,
    stream: Option<Vec<u8>>,
}

pub fn scan(data: &[u8]) -> Scan {
    let objects = parse_objects(data);
    let mut out = Scan::default();

    // Info metadata from the trailer (last trailer wins).
    if let Some(info_ref) = trailer_ref(data, "Info") {
        if let Some(obj) = objects.get(&info_ref) {
            out.title = dict_string(&obj.dict, "Title");
            out.author = dict_string(&obj.dict, "Author");
        }
    }

    let catalog = trailer_ref(data, "Root")
        .and_then(|r| objects.get(&r).map(|o| (r, o)))
        .or_else(|| {
            objects
                .iter()
                .find(|(_, o)| has_type(&o.dict, "Catalog"))
                .map(|(n, o)| (*n, o))
        });
    let Some((_, catalog)) = catalog else {
        return out;
    };
    if out.title.is_none() {
        // Some producers put Title on the catalog-adjacent Info
        // only; nothing else sensible to fall back to here.
    }

    if let Some(pages_ref) = dict_ref(&catalog.dict, "Pages") {
        let mut visited = HashSet::new();
        collect_pages(pages_ref, &objects, &mut visited, &mut out.page_objects, 0);
    }
    out.complete = !out.page_objects.is_empty();

    let page_index: HashMap<u32, usize> = out
        .page_objects
        .iter()
        .enumerate()
        .map(|(i, n)| (*n, i))
        .collect();

    if let Some(outlines_ref) = dict_ref(&catalog.dict, "Outlines") {
        if let Some(root) = objects.get(&outlines_ref) {
            if let Some(first) = dict_ref(&root.dict, "First") {
                let mut visited = HashSet::new();
                out.outline = walk_outline(first, 0, &objects, &page_index, &mut visited);
            }
        }
    }

    for page_obj in &out.page_objects {
        let text = objects
            .get(page_obj)
            .map(|o| page_text(o, &objects))
            .unwrap_or_default();
        out.page_texts.push(text);
    }
    out
}

fn collect_pages(
    node: u32,
    objects: &HashMap<u32, Object>,
    visited: &mut HashSet<u32>,
    pages: &mut Vec<u32>,
    depth: usize,
) {
    if depth > 32 || !visited.insert(node) {
        return;
    }
    let Some(obj) = objects.get(&node) else {
        return;
    };
    let kids = dict_ref_list(&obj.dict, "Kids");
    if kids.is_empty() {
        pages.push(node);
        return;
    }
    for kid in kids {
        collect_pages(kid, objects, visited, pages, depth + 1);
    }
}

fn walk_outline(
    first: u32,
    depth: usize,
    objects: &HashMap<u32, Object>,
    page_index: &HashMap<u32, usize>,
    visited: &mut HashSet<u32>,
) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut current = Some(first);
    while let Some(num) = current {
        if depth > 16 || items.len() > 4096 || !visited.insert(num) {
            break;
        }
        let Some(obj) = objects.get(&num) else { break };
        let title = dict_string(&obj.dict, "Title").unwrap_or_default();
        let page = dest_page(&obj.dict).and_then(|p| page_index.get(&p).copied());
        let children = match dict_ref(&obj.dict, "First") {
            Some(child) => walk_outline(child, depth + 1, objects, page_index, visited),
            None => Vec::new(),
        };
        items.push(OutlineItem {
            title,
            page,
            depth,
            children,
        });
        current = dict_ref(&obj.dict, "Next");
    }
    items
}

/// Destination page object: `/Dest [N G R ...]` or an action
/// `/A << /S /GoTo /D [N G R ...] >>`. Named destinations are
/// not resolved (returns None, item still listed).
fn dest_page(dict: &str) -> Option<u32> {
    for key in ["/Dest", "/D"] {
        if let Some(pos) = find_key(dict, key) {
            let rest = &dict[pos + key.len()..];
            let rest = rest.trim_start();
            if let Some(arr) = rest.strip_prefix('[') {
                if let Some(n) = parse_ref(arr.trim_start()) {
                    return Some(n);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------- objects

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_objects(data: &[u8]) -> HashMap<u32, Object> {
    let mut objects = HashMap::new();
    let mut i = 0;
    while i < data.len() {
        // Look for "<num> <gen> obj" at a line boundary. Working
        // on raw bytes keeps binary (FlateDecode) streams intact.
        if data[i].is_ascii_digit() && (i == 0 || matches!(data[i - 1], b'\n' | b'\r')) {
            if let Some((num, body_start)) = parse_obj_header(&data[i..]) {
                let body = &data[i + body_start..];
                if let Some(end) = find_bytes(body, b"endobj") {
                    objects.insert(num, split_stream(&body[..end]));
                    i += body_start + end + "endobj".len();
                    continue;
                }
            }
        }
        i += 1;
    }
    objects
}

fn parse_obj_header(s: &[u8]) -> Option<(u32, usize)> {
    let text = latin1(&s[..s.len().min(64)]);
    let mut parts = text.split_whitespace();
    let num: u32 = parts.next()?.parse().ok()?;
    let _gen: u32 = parts.next()?.parse().ok()?;
    if parts.next()? != "obj" {
        return None;
    }
    // Byte offset just past "obj" and following whitespace.
    let pos = find_bytes(s, b"obj")? + 3;
    let mut idx = pos;
    while idx < s.len() && matches!(s[idx], b' ' | b'\t' | b'\r' | b'\n') {
        idx += 1;
    }
    Some((num, idx))
}

fn split_stream(raw: &[u8]) -> Object {
    if let Some(spos) = find_bytes(raw, b"stream") {
        // "endstream" contains "stream"; the opener comes first
        // in any well-formed object, and dict text before it must
        // not contain the word, which holds for real producers.
        let dict = latin1(&raw[..spos]);
        let mut start = spos + "stream".len();
        if raw.get(start) == Some(&b'\r') {
            start += 1;
        }
        if raw.get(start) == Some(&b'\n') {
            start += 1;
        }
        // Prefer /Length for an exact slice; fall back to the
        // endstream marker.
        let data = match dict_number(&dict, "Length") {
            Some(len) if start + len <= raw.len() => raw[start..start + len].to_vec(),
            _ => {
                let end = find_bytes(&raw[start..], b"endstream")
                    .map(|e| start + e)
                    .unwrap_or(raw.len());
                let mut slice = raw[start..end].to_vec();
                while matches!(slice.last(), Some(b'\n' | b'\r')) {
                    slice.pop();
                }
                slice
            }
        };
        Object {
            dict,
            stream: Some(data),
        }
    } else {
        Object {
            dict: latin1(raw),
            stream: None,
        }
    }
}

// ---------------------------------------------------------- dict access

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

fn has_type(dict: &str, name: &str) -> bool {
    match find_key(dict, "/Type") {
        Some(pos) => dict[pos + 5..]
            .trim_start()
            .starts_with(&format!("/{name}")),
        None => false,
    }
}

/// `N G R` at the start of `s` -> N.
fn parse_ref(s: &str) -> Option<u32> {
    let mut it = s.split_whitespace();
    let num: u32 = it.next()?.parse().ok()?;
    let _gen: u32 = it.next()?.parse().ok()?;
    if it.next()? == "R" {
        Some(num)
    } else {
        None
    }
}

fn dict_ref(dict: &str, key: &str) -> Option<u32> {
    let pos = find_key(dict, &format!("/{key}"))?;
    parse_ref(dict[pos + key.len() + 1..].trim_start())
}

/// All refs inside `/Key [N G R M G R ...]`.
fn dict_ref_list(dict: &str, key: &str) -> Vec<u32> {
    let Some(pos) = find_key(dict, &format!("/{key}")) else {
        return Vec::new();
    };
    let rest = dict[pos + key.len() + 1..].trim_start();
    let Some(arr) = rest.strip_prefix('[') else {
        return Vec::new();
    };
    let end = arr.find(']').unwrap_or(arr.len());
    let tokens: Vec<&str> = arr[..end].split_whitespace().collect();
    let mut refs = Vec::new();
    let mut i = 0;
    while i + 2 < tokens.len() {
        if tokens[i + 2] == "R" {
            if let Ok(n) = tokens[i].parse::<u32>() {
                refs.push(n);
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    refs
}

fn dict_number(dict: &str, key: &str) -> Option<usize> {
    let pos = find_key(dict, &format!("/{key}"))?;
    let rest = dict[pos + key.len() + 1..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// String value for `/Key (literal)` or `/Key <hex>`.
fn dict_string(dict: &str, key: &str) -> Option<String> {
    let pos = find_key(dict, &format!("/{key}"))?;
    let rest = dict[pos + key.len() + 1..].trim_start();
    if let Some(stripped) = rest.strip_prefix('(') {
        // Dict text is a latin-1 view; map chars back to bytes.
        let raw: Vec<u8> = stripped.chars().map(|c| c as u32 as u8).collect();
        let (bytes, _) = read_literal(&raw, 0);
        Some(decode_pdf_string(&bytes))
    } else if rest.starts_with('<') && !rest.starts_with("<<") {
        let end = rest.find('>')?;
        Some(decode_pdf_string(&decode_hex(&rest[1..end])))
    } else {
        None
    }
}

fn trailer_ref(data: &[u8], key: &str) -> Option<u32> {
    let text = latin1(data);
    // Search from the last "trailer" backwards-friendly: simply
    // take the last occurrence of /Key N G R after a trailer.
    let mut found = None;
    let mut from = 0;
    while let Some(rel) = text[from..].find("trailer") {
        let start = from + rel;
        let window: String = text[start..].chars().take(2048).collect();
        if let Some(r) = dict_ref(&window, key) {
            found = Some(r);
        }
        from = start + "trailer".len();
    }
    // Xref-stream PDFs put Root/Info in the xref stream dict;
    // a whole-file fallback keeps those working when the objects
    // themselves are uncompressed.
    found.or_else(|| dict_ref(&text, key))
}

// ---------------------------------------------------------- strings

/// Read a PDF literal string body (after the opening paren).
/// Returns decoded bytes and bytes consumed including ')'.
fn read_literal(bytes: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut depth = 1usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                match bytes[i] {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'(' => out.push(b'('),
                    b')' => out.push(b')'),
                    b'\\' => out.push(b'\\'),
                    b'\n' => {}
                    b'\r' => {
                        if bytes.get(i + 1) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    d @ b'0'..=b'7' => {
                        let mut val = (d - b'0') as u32;
                        for _ in 0..2 {
                            match bytes.get(i + 1) {
                                Some(n @ b'0'..=b'7') => {
                                    val = val * 8 + (n - b'0') as u32;
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push(val as u8);
                    }
                    other => out.push(other),
                }
                i += 1;
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    break;
                }
                out.push(b')');
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    (out, i - start)
}

fn decode_hex(hex: &str) -> Vec<u8> {
    let digits: Vec<u8> = hex.bytes().filter(|b| b.is_ascii_hexdigit()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < digits.len() {
        let hi = (digits[i] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = if i + 1 < digits.len() {
            (digits[i + 1] as char).to_digit(16).unwrap_or(0) as u8
        } else {
            0
        };
        out.push(hi * 16 + lo);
        i += 2;
    }
    out
}

/// PDFDocEncoding/WinAnsi approximation: UTF-16BE when BOM'd,
/// otherwise byte-per-char with the common WinAnsi punctuation
/// range mapped. Good enough for titles and search text.
pub fn decode_pdf_string(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xfe && bytes[1] == 0xff {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    bytes
        .iter()
        .map(|&b| match b {
            0x91 => '\u{2018}',
            0x92 => '\u{2019}',
            0x93 => '\u{201c}',
            0x94 => '\u{201d}',
            0x96 => '\u{2013}',
            0x97 => '\u{2014}',
            _ => b as char,
        })
        .collect()
}

// ---------------------------------------------------------- page text

fn page_text(page: &Object, objects: &HashMap<u32, Object>) -> String {
    let mut refs = dict_ref_list(&page.dict, "Contents");
    if refs.is_empty() {
        if let Some(r) = dict_ref(&page.dict, "Contents") {
            refs.push(r);
        }
    }
    let mut text = String::new();
    for r in refs {
        if let Some(obj) = objects.get(&r) {
            if let Some(stream) = &obj.stream {
                let decoded = if obj.dict.contains("FlateDecode") {
                    render::image::inflate_zlib(stream).unwrap_or_else(|_| stream.clone())
                } else {
                    stream.clone()
                };
                text.push_str(&extract_text(&decoded));
            }
        }
    }
    text.trim().to_string()
}

/// Extract shown text from a content stream: Tj, TJ, ' and "
/// operators; line breaks on Td/TD/T*/ET. Positioning is not
/// reconstructed (search + snippets only, honestly scoped).
pub fn extract_text(content: &[u8]) -> String {
    #[derive(Clone)]
    enum Tok {
        Str(String),
        Num(f32),
        Word(String),
        Open,
        Close,
    }
    let mut toks: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < content.len() {
        let b = content[i];
        match b {
            b'(' => {
                let (bytes, used) = read_literal(content, i + 1);
                toks.push(Tok::Str(decode_pdf_string(&bytes)));
                i += 1 + used;
            }
            b'<' if content.get(i + 1) != Some(&b'<') => {
                let end = content[i..]
                    .iter()
                    .position(|&c| c == b'>')
                    .map(|e| i + e)
                    .unwrap_or(content.len());
                let hex = String::from_utf8_lossy(&content[i + 1..end]);
                toks.push(Tok::Str(decode_pdf_string(&decode_hex(&hex))));
                i = end + 1;
            }
            b'[' => {
                toks.push(Tok::Open);
                i += 1;
            }
            b']' => {
                toks.push(Tok::Close);
                i += 1;
            }
            b'%' => {
                while i < content.len() && content[i] != b'\n' {
                    i += 1;
                }
            }
            b if b.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < content.len()
                    && !content[i].is_ascii_whitespace()
                    && !matches!(content[i], b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'%')
                {
                    i += 1;
                }
                let word = String::from_utf8_lossy(&content[start..i]).into_owned();
                if let Ok(n) = word.parse::<f32>() {
                    toks.push(Tok::Num(n));
                } else if !word.is_empty() {
                    toks.push(Tok::Word(word));
                }
            }
        }
    }

    let mut out = String::new();
    let mut last_str: Option<String> = None;
    let mut array: Vec<Tok> = Vec::new();
    let mut in_array = false;
    for tok in toks {
        match tok {
            Tok::Open => {
                in_array = true;
                array.clear();
            }
            Tok::Close => in_array = false,
            Tok::Str(s) if in_array => array.push(Tok::Str(s)),
            Tok::Num(n) if in_array => array.push(Tok::Num(n)),
            Tok::Str(s) => last_str = Some(s),
            Tok::Num(_) => {}
            Tok::Word(w) => match w.as_str() {
                "Tj" => {
                    if let Some(s) = last_str.take() {
                        out.push_str(&s);
                    }
                }
                "TJ" => {
                    for item in array.drain(..) {
                        match item {
                            Tok::Str(s) => out.push_str(&s),
                            // Large negative kern = word gap.
                            Tok::Num(n) if n < -250.0 => out.push(' '),
                            _ => {}
                        }
                    }
                }
                "'" | "\"" => {
                    out.push('\n');
                    if let Some(s) = last_str.take() {
                        out.push_str(&s);
                    }
                }
                "Td" | "TD" | "T*" | "ET" => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                _ => {}
            },
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::sample_pdf;

    #[test]
    fn scans_sample_outline_metadata_text() {
        let s = scan(&sample_pdf());
        assert!(s.complete);
        assert_eq!(s.title.as_deref(), Some("Crabby PDF Sample"));
        assert_eq!(s.author.as_deref(), Some("Crabby suite"));
        assert_eq!(s.page_objects.len(), 3);
        let mut flat = Vec::new();
        OutlineItem::flatten(&s.outline, &mut flat);
        assert_eq!(flat.len(), 3);
        assert_eq!(flat[0].title, "Welcome");
        assert_eq!(flat[0].page, Some(0));
        assert_eq!(flat[1].page, Some(1));
        assert_eq!(flat[2].page, Some(2));
        assert_eq!(s.page_texts.len(), 3);
        assert!(s.page_texts[0].contains("Crabby PDF"));
        assert!(s.page_texts[0].contains("Welcome"));
        assert!(s.page_texts[1].contains("crabby"));
        assert!(s.page_texts[2].contains("Print setup"));
    }

    #[test]
    fn extract_text_operators() {
        let content = b"BT (Hello) Tj [(wor) -300 (ld)] TJ (again) ' ET";
        let text = extract_text(content);
        assert!(text.contains("Hello"));
        assert!(text.contains("wor ld"));
        assert!(text.contains("again"));
    }

    #[test]
    fn literal_escapes_and_utf16() {
        assert_eq!(decode_pdf_string(b"a\\(b"), "a\\(b"); // raw bytes
        let (bytes, _) = read_literal(b"a\\(b\\051c)", 0);
        assert_eq!(decode_pdf_string(&bytes), "a(b)c");
        assert_eq!(decode_pdf_string(&[0xfe, 0xff, 0, b'H', 0, b'i']), "Hi");
    }

    #[test]
    fn garbage_scans_empty() {
        let s = scan(b"not a pdf at all");
        assert!(!s.complete);
        assert!(s.outline.is_empty());
    }
}

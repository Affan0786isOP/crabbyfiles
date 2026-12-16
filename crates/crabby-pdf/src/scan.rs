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
//!   streams (FlateDecode via the render crate's own inflate)
//!   and applies each font's `/ToUnicode` CMap (see
//!   [`crate::cmap`]), so CID-keyed subset fonts extract as real
//!   Unicode; fonts without a CMap fall back to WinAnsi-ish
//!   byte decoding. Font resources are resolved through the
//!   page's `/Resources` (inline or referenced, inherited from
//!   page-tree parents). Text drawn inside Form XObjects
//!   (`Do`) is not extracted yet.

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
            .map(|o| page_text(*page_obj, o, &objects))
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
pub(crate) fn read_literal(bytes: &[u8], start: usize) -> (Vec<u8>, usize) {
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
    decode_hex_bytes(hex.as_bytes())
}

pub(crate) fn decode_hex_bytes(hex: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = hex
        .iter()
        .copied()
        .filter(|b| b.is_ascii_hexdigit())
        .collect();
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

fn page_text(page_num: u32, page: &Object, objects: &HashMap<u32, Object>) -> String {
    let mut refs = dict_ref_list(&page.dict, "Contents");
    if refs.is_empty() {
        if let Some(r) = dict_ref(&page.dict, "Contents") {
            refs.push(r);
        }
    }
    // A Contents array is one logical stream: concatenate before
    // extracting so font state (Tf) carries across the pieces.
    let mut content = Vec::new();
    for r in refs {
        if let Some(obj) = objects.get(&r) {
            if let Some(stream) = &obj.stream {
                content.extend_from_slice(&decode_stream(obj, stream));
                content.push(b'\n');
            }
        }
    }
    let fonts = page_fonts(page_num, page, objects);
    extract_text_with_fonts(&content, &fonts).trim().to_string()
}

/// Filter-decode an object stream (FlateDecode via the render
/// crate's inflate; anything else is passed through raw, which
/// keeps uncompressed streams working and never fakes a decode).
fn decode_stream(obj: &Object, stream: &[u8]) -> Vec<u8> {
    if obj.dict.contains("FlateDecode") {
        render::image::inflate_zlib(stream).unwrap_or_else(|_| stream.to_vec())
    } else {
        stream.to_vec()
    }
}

// ---------------------------------------------------------- font / ToUnicode resolution

/// Resource name -> ToUnicode map for every font on this page
/// that carries one. Resolution walks the page dict then its
/// `/Parent` chain (Resources are inheritable); a name defined
/// closer to the page shadows the same name on an ancestor,
/// even when the closer font has no CMap. `/Resources` and
/// `/Font` may each be an indirect reference or an inline dict,
/// and a font entry may itself be inline. Fonts hidden in
/// object streams are invisible here (same honest scope as the
/// rest of the scan) and simply get no map.
fn page_fonts(
    page_num: u32,
    page: &Object,
    objects: &HashMap<u32, Object>,
) -> HashMap<String, crate::cmap::ToUnicode> {
    let mut fonts = HashMap::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut visited: HashSet<u32> = HashSet::new();
    visited.insert(page_num);
    let mut dict = page.dict.clone();
    for _ in 0..32 {
        if let Some(font_dict) = resources_font_dict(&dict, objects) {
            for (name, font_dict_text) in font_entries(&font_dict, objects) {
                if !seen_names.insert(name.clone()) {
                    continue;
                }
                if let Some(cmap) = font_tounicode(&font_dict_text, objects) {
                    fonts.insert(name, cmap);
                }
            }
        }
        match dict_ref(&dict, "Parent") {
            Some(parent) if visited.insert(parent) => match objects.get(&parent) {
                Some(obj) => dict = obj.dict.clone(),
                None => break,
            },
            _ => break,
        }
    }
    fonts
}

/// The `/Font` dictionary text inside a page/page-tree dict's
/// `/Resources`, resolving references and inline dicts.
fn resources_font_dict(dict: &str, objects: &HashMap<u32, Object>) -> Option<String> {
    let resources = dict_value_dict(dict, "Resources", objects)?;
    dict_value_dict(&resources, "Font", objects)
}

/// Value of `/Key` as dictionary text: `N G R` resolves through
/// `objects`, `<< ... >>` is returned balanced-verbatim.
fn dict_value_dict(dict: &str, key: &str, objects: &HashMap<u32, Object>) -> Option<String> {
    let pos = find_key(dict, &format!("/{key}"))?;
    let rest = dict[pos + key.len() + 1..].trim_start();
    if rest.starts_with("<<") {
        extract_balanced_dict(rest).map(|(text, _)| text.to_string())
    } else {
        let num = parse_ref(rest)?;
        objects.get(&num).map(|o| o.dict.clone())
    }
}

/// Balanced `<< ... >>` at the start of `s`: returns the dict
/// text and bytes consumed. Literal strings inside are skipped
/// as units so a `>>` inside a string cannot close the dict.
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
                // Dict text is a latin-1 view; parens/escapes are
                // ASCII, so byte scanning is exact.
                let (_, used) = read_literal(bytes, i + 1);
                i += 1 + used;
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
                // Hex string: skip to its closing '>'.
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

/// PDF name unescaping: `#XX` hex escapes (e.g. `/F#31` is `F1`).
/// Applied to resource names and content-stream `Tf` names alike
/// so the two sides always meet.
pub(crate) fn unescape_name(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            let hi = (bytes[i + 1] as char).to_digit(16).unwrap_or(0) as u8;
            let lo = (bytes[i + 2] as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Entries of a `/Font` dict: (resource name, font dict text).
/// Values may be references or inline font dicts (skipped over
/// as a unit so their inner names are not mistaken for fonts).
fn font_entries(font_dict: &str, objects: &HashMap<u32, Object>) -> Vec<(String, String)> {
    let bytes = font_dict.as_bytes();
    let mut entries = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'/' {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut end = start;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(
                bytes[end],
                b'/' | b'<' | b'>' | b'(' | b')' | b'[' | b']' | b'%'
            )
        {
            end += 1;
        }
        if end == start {
            i += 1;
            continue;
        }
        let name = unescape_name(&font_dict[start..end]);
        let rest = font_dict[end..].trim_start();
        if rest.starts_with("<<") {
            match extract_balanced_dict(rest) {
                Some((text, used)) => {
                    entries.push((name, text.to_string()));
                    i = font_dict.len() - rest.len() + used;
                }
                None => break,
            }
        } else if let Some(num) = parse_ref(rest) {
            if let Some(obj) = objects.get(&num) {
                entries.push((name, obj.dict.clone()));
            }
            i = end;
        } else {
            i = end;
        }
    }
    entries
}

/// A font dict's `/ToUnicode` CMap, if it has a usable one.
/// Type0 fonts carry it on the parent dict; a few producers put
/// it on the descendant CIDFont, so that is checked too.
fn font_tounicode(
    font_dict: &str,
    objects: &HashMap<u32, Object>,
) -> Option<crate::cmap::ToUnicode> {
    let mut dicts = vec![font_dict.to_string()];
    for descendant in dict_ref_list(font_dict, "DescendantFonts") {
        if let Some(obj) = objects.get(&descendant) {
            dicts.push(obj.dict.clone());
        }
    }
    for dict in &dicts {
        if let Some(num) = dict_ref(dict, "ToUnicode") {
            if let Some(obj) = objects.get(&num) {
                if let Some(stream) = &obj.stream {
                    let cmap = crate::cmap::parse_cmap(&decode_stream(obj, stream));
                    if !cmap.is_empty() {
                        return Some(cmap);
                    }
                }
            }
        }
    }
    None
}

/// Extract shown text from a content stream: Tj, TJ, ' and "
/// operators; line breaks on Td/TD/T*/ET. Positioning is not
/// reconstructed (search + snippets only, honestly scoped).
pub fn extract_text(content: &[u8]) -> String {
    extract_text_with_fonts(content, &HashMap::new())
}

/// As [`extract_text`], decoding each string through the
/// ToUnicode CMap of the font selected by the most recent `Tf`
/// operator (resource name -> map, from [`page_fonts`]). Fonts
/// without a map — and text shown before any `Tf` — fall back
/// to WinAnsi-ish byte decoding, as before.
pub fn extract_text_with_fonts(
    content: &[u8],
    fonts: &HashMap<String, crate::cmap::ToUnicode>,
) -> String {
    #[derive(Clone)]
    enum Tok {
        /// Raw string bytes; decoded at show time, when the
        /// active font is known.
        Str(Vec<u8>),
        Num(f32),
        Name(String),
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
                toks.push(Tok::Str(bytes));
                i += 1 + used;
            }
            b'<' if content.get(i + 1) != Some(&b'<') => {
                let end = content[i..]
                    .iter()
                    .position(|&c| c == b'>')
                    .map(|e| i + e)
                    .unwrap_or(content.len());
                toks.push(Tok::Str(decode_hex_bytes(&content[i + 1..end])));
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
                if start == i {
                    i += 1; // stray delimiter; never spin
                    continue;
                }
                let word = String::from_utf8_lossy(&content[start..i]).into_owned();
                if let Some(name) = word.strip_prefix('/') {
                    toks.push(Tok::Name(unescape_name(name)));
                } else if let Ok(n) = word.parse::<f32>() {
                    toks.push(Tok::Num(n));
                } else if !word.is_empty() {
                    toks.push(Tok::Word(word));
                }
            }
        }
    }

    let decode = |bytes: &[u8], font: &Option<String>| -> String {
        match font.as_ref().and_then(|name| fonts.get(name)) {
            Some(cmap) => cmap.decode(bytes),
            None => decode_pdf_string(bytes),
        }
    };

    let mut out = String::new();
    let mut last_str: Option<Vec<u8>> = None;
    let mut last_name: Option<String> = None;
    let mut current_font: Option<String> = None;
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
            Tok::Name(n) => last_name = Some(n),
            Tok::Num(_) => {}
            Tok::Word(w) => match w.as_str() {
                "Tf" => current_font = last_name.take(),
                "Tj" => {
                    if let Some(s) = last_str.take() {
                        out.push_str(&decode(&s, &current_font));
                    }
                }
                "TJ" => {
                    for item in array.drain(..) {
                        match item {
                            Tok::Str(s) => out.push_str(&decode(&s, &current_font)),
                            // Large negative kern = word gap.
                            Tok::Num(n) if n < -250.0 => out.push(' '),
                            _ => {}
                        }
                    }
                }
                "'" | "\"" => {
                    out.push('\n');
                    if let Some(s) = last_str.take() {
                        out.push_str(&decode(&s, &current_font));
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

    /// zlib stream using stored (uncompressed) DEFLATE blocks —
    /// enough to exercise the FlateDecode path without a
    /// compressor dependency.
    fn zlib_stored(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        for (idx, chunk) in data.chunks(65535).enumerate() {
            let last = (idx + 1) * 65535 >= data.len();
            out.push(u8::from(last));
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        out.extend_from_slice(&((b << 16) | a).to_be_bytes());
        out
    }

    fn make_pdf(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut pdf = b"%PDF-1.5\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for off in &offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    fn stream_obj(dict_extra: &str, data: &[u8]) -> Vec<u8> {
        let mut out = format!("<< /Length {} {dict_extra} >>\nstream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    }

    #[test]
    fn cid_font_text_extracts_via_tounicode() {
        // F2: Type0 CID font, FlateDecode ToUnicode, resources
        // inherited from the Pages node; content selects it via
        // the escaped name /F#32. F1: plain WinAnsi, no CMap.
        // F3: inline font dict inside a referenced Resources
        // dict, selected in the first Contents stream and used
        // in the second (font state carries across the array).
        let cmap_f2 = b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
            6 beginbfchar <0001> <0043> <0002> <0072> <0003> <0061> \
            <0004> <0062> <0005> <0078> <0006> <0079> endbfchar";
        let cmap_f3 = b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
            2 beginbfchar <0001> <005A> <0002> <0071> endbfchar";
        let content1 = b"BT /F#32 12 Tf <0001000200030004> Tj \
            [<0005> -300 <0006>] TJ ET BT /F1 12 Tf ( plain) Tj ET";
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 \
               /Resources << /Font << /F2 7 0 R /F1 8 0 R >> >> >>"
                .to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 5 0 R >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
               /Resources 9 0 R /Contents [6 0 R 10 0 R] >>"
                .to_vec(),
            stream_obj("", content1),
            stream_obj("", b"BT /F3 12 Tf"),
            b"<< /Type /Font /Subtype /Type0 /BaseFont /ABCDEE+Subset \
               /DescendantFonts [12 0 R] /ToUnicode 13 0 R >>"
                .to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
               /Encoding /WinAnsiEncoding >>"
                .to_vec(),
            b"<< /Font << /F3 << /Type /Font /Subtype /Type0 /ToUnicode 11 0 R >> >> >>".to_vec(),
            stream_obj("", b"<00010002> Tj ET"),
            stream_obj("", cmap_f3),
            b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEE+Subset >>".to_vec(),
            stream_obj("/Filter /FlateDecode", &zlib_stored(cmap_f2)),
        ];
        let s = scan(&make_pdf(&objects));
        assert!(s.complete);
        assert_eq!(s.page_texts.len(), 2);
        assert!(
            s.page_texts[0].contains("Crab"),
            "CID codes via inherited-resource ToUnicode: {:?}",
            s.page_texts[0]
        );
        assert!(
            s.page_texts[0].contains("x y"),
            "TJ array: {:?}",
            s.page_texts[0]
        );
        assert!(
            s.page_texts[0].contains("plain"),
            "WinAnsi fallback font: {:?}",
            s.page_texts[0]
        );
        assert!(
            !s.page_texts[0].contains('\u{fffd}'),
            "no unknown glyphs: {:?}",
            s.page_texts[0]
        );
        assert_eq!(s.page_texts[1], "Zq", "inline font + contents-array carry");
    }

    #[test]
    fn extract_switches_fonts_mid_stream() {
        let mut fonts = HashMap::new();
        fonts.insert(
            "F2".to_string(),
            crate::cmap::parse_cmap(
                b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
                  1 beginbfchar <0001> <03A9> endbfchar",
            ),
        );
        let text = extract_text_with_fonts(
            b"BT /F2 12 Tf <0001> Tj /F9 12 Tf (raw) Tj /F2 12 Tf <0001> Tj ET",
            &fonts,
        );
        assert_eq!(text.trim(), "\u{3a9}raw\u{3a9}");
    }
}

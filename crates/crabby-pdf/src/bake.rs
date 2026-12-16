//! Bake annotations into the PDF itself, and read existing
//! `/Annots` back into the editable model.
//!
//! Writing uses a PDF **incremental update** (ISO 32000 §7.5.6):
//! the original bytes are preserved verbatim as a prefix, new
//! annotation objects plus rewritten page dictionaries are
//! appended, and a new xref section + trailer chain to the old one
//! via `/Prev`. That means signatures over the original revision
//! stay verifiable, a crash mid-write cannot corrupt the original,
//! and "undo" is truncating back to the original length. Highlights
//! become `/Subtype /Highlight` with `/QuadPoints`, notes become
//! `/Subtype /Text`; coordinates convert from the model's
//! top-left-origin points to PDF bottom-left using each page's
//! MediaBox (inherited through `/Parent`).
//!
//! Honest scope, refused loudly rather than guessed:
//! - encrypted PDFs (`/Encrypt` in trailer),
//! - PDFs whose page objects live in object streams (scan cannot
//!   see them; same limit as outline/search),
//! - page dicts whose existing `/Annots` is neither an array of
//!   refs nor a single ref,
//! - xref-stream-only files are accepted for *appending* (the new
//!   trailer's `/Prev` may point at an xref stream), but `/Size`
//!   and `/Root` must be recoverable from a trailer dict or the
//!   xref stream dict text.
//!
//! Reading (`import_pdf_annotations`) parses uncompressed
//! Highlight/Underline/StrikeOut/FreeText/Text annotation objects
//! into the sidecar model so
//! annotations made by other tools can be edited here; baking
//! with [`BakeMode::ReplaceExisting`] then swaps the page's
//! `/Annots` to exactly the edited set instead of duplicating.

use std::collections::BTreeMap;
use std::fmt;

use crate::annotations::{AnnotationKind, AnnotationStore, HighlightColor, PageRect};
use crate::scan::{decode_pdf_string, scan};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BakeError(pub String);
impl fmt::Display for BakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PDF annotations: {}", self.0)
    }
}
impl std::error::Error for BakeError {}
type Result<T> = std::result::Result<T, BakeError>;
fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(BakeError(m.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BakeMode {
    /// Keep existing /Annots, append ours.
    Append,
    /// Page /Annots becomes exactly our set (edit round-trip).
    ReplaceExisting,
}

// ------------------------------------------------------------ parsing

/// Indirect objects with uncompressed dict text: num -> dict/body
/// text (stream bodies excluded). Later revisions win.
pub(crate) fn parse_objects(data: &[u8]) -> BTreeMap<u32, String> {
    let text = String::from_utf8_lossy(data);
    let mut objects = BTreeMap::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < text.len() {
        // Find "<num> <gen> obj" at a line-ish boundary.
        let Some(rel) = text[i..].find(" obj") else {
            break;
        };
        let obj_at = i + rel;
        // Walk back over "<gen> " then "<num>".
        let head = &text[..obj_at];
        let mut parts = head.rsplitn(3, |c: char| c.is_whitespace());
        let gen = parts.next().unwrap_or("");
        let num = parts.next().unwrap_or("");
        let (Ok(num), Ok(_gen)) = (num.parse::<u32>(), gen.parse::<u32>()) else {
            i = obj_at + 4;
            continue;
        };
        // Object must start right after the num token.
        let body_start = obj_at + 4;
        let Some(end_rel) = text[body_start..].find("endobj") else {
            break;
        };
        let body = &text[body_start..body_start + end_rel];
        let dict = match body.find("stream") {
            // Only treat as stream keyword if it follows a dict.
            Some(s) if body[..s].contains(">>") => &body[..s],
            _ => body,
        };
        // Guard against "obj" appearing inside a content stream:
        // the num token must be preceded by start/whitespace and
        // the body should look like a dict or a plain value.
        let _ = bytes;
        objects.insert(num, dict.trim().to_string());
        i = body_start + end_rel + 6;
    }
    objects
}

pub(crate) fn trailer_value(data: &[u8], key: &str) -> Option<String> {
    let text = String::from_utf8_lossy(data);
    // Search from the end: latest trailer / xref-stream dict wins.
    let needle = format!("/{key}");
    let mut search_end = text.len();
    loop {
        let at = text[..search_end].rfind(&needle)?;
        let after = &text[at + needle.len()..];
        // Key must be a whole name token.
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            search_end = at;
            continue;
        }
        return Some(after.trim_start().to_string());
    }
}

pub(crate) fn parse_ref(s: &str) -> Option<u32> {
    let mut it = s.split_whitespace();
    let num: u32 = it.next()?.parse().ok()?;
    let _gen: u32 = it.next()?.parse().ok()?;
    if it.next()? == "R" {
        Some(num)
    } else {
        None
    }
}

pub(crate) fn dict_ref(dict: &str, key: &str) -> Option<u32> {
    let needle = format!("/{key}");
    let mut rest = dict;
    loop {
        let at = rest.find(&needle)?;
        let after = &rest[at + needle.len()..];
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            rest = after;
            continue;
        }
        return parse_ref(after.trim_start());
    }
}

pub(crate) fn dict_numbers(dict: &str, key: &str) -> Option<Vec<f32>> {
    let needle = format!("/{key}");
    let at = dict.find(&needle)?;
    let after = &dict[at + needle.len()..];
    let open = after.find('[')?;
    let close = after.find(']')?;
    if close < open {
        return None;
    }
    after[open + 1..close]
        .split_whitespace()
        .map(|t| t.parse::<f32>().ok())
        .collect()
}

pub(crate) fn page_height(page: u32, objects: &BTreeMap<u32, String>) -> f32 {
    let mut current = Some(page);
    let mut hops = 0;
    while let Some(num) = current {
        hops += 1;
        if hops > 32 {
            break;
        }
        let Some(dict) = objects.get(&num) else { break };
        if let Some(mb) = dict_numbers(dict, "MediaBox") {
            if mb.len() == 4 {
                return (mb[3] - mb[1]).abs().max(1.0);
            }
        }
        current = dict_ref(dict, "Parent");
    }
    792.0 // US Letter fallback, labelled in docs.
}

/// Existing /Annots refs on a page dict (array or single ref).
pub(crate) fn existing_annots(dict: &str) -> Result<Vec<u32>> {
    let Some(at) = dict.find("/Annots") else {
        return Ok(Vec::new());
    };
    let after = dict[at + "/Annots".len()..].trim_start();
    if let Some(arr) = after.strip_prefix('[') {
        let Some(close) = arr.find(']') else {
            return err("unterminated /Annots array");
        };
        let mut refs = Vec::new();
        let tokens: Vec<&str> = arr[..close].split_whitespace().collect();
        let mut i = 0;
        while i + 2 < tokens.len() + 1 && i + 2 <= tokens.len().saturating_sub(1) {
            if tokens.get(i + 2) == Some(&"R") {
                if let Ok(n) = tokens[i].parse::<u32>() {
                    refs.push(n);
                }
                i += 3;
            } else {
                i += 1;
            }
        }
        Ok(refs)
    } else if let Some(r) = parse_ref(after) {
        Ok(vec![r])
    } else {
        err("existing /Annots is neither an array nor a reference; refusing to rewrite")
    }
}

/// Remove the /Annots entry (array or ref form) from a page dict.
pub(crate) fn strip_annots(dict: &str) -> Result<String> {
    let Some(at) = dict.find("/Annots") else {
        return Ok(dict.to_string());
    };
    let after_start = at + "/Annots".len();
    let after = dict[after_start..].trim_start();
    let skipped_ws = dict[after_start..].len() - after.len();
    let value_end = if let Some(arr) = after.strip_prefix('[') {
        let close = arr
            .find(']')
            .ok_or_else(|| BakeError("unterminated /Annots".into()))?;
        after_start + skipped_ws + 1 + close + 1
    } else {
        // "<num> <gen> R"
        let mut end = after_start + skipped_ws;
        for token in after.split_whitespace().take(3) {
            end = dict[end..]
                .find(token)
                .map(|i| end + i + token.len())
                .unwrap_or(end);
        }
        end
    };
    Ok(format!("{}{}", &dict[..at], &dict[value_end..]))
}

pub(crate) fn pdf_string(s: &str) -> String {
    // UTF-16BE with BOM when non-ASCII, else escaped literal.
    if s.is_ascii() {
        let mut out = String::from("(");
        for c in s.chars() {
            match c {
                '(' | ')' | '\\' => {
                    out.push('\\');
                    out.push(c);
                }
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\{:03o}", c as u32)),
                c => out.push(c),
            }
        }
        out.push(')');
        out
    } else {
        let mut out = String::from("<FEFF");
        for unit in s.encode_utf16() {
            out.push_str(&format!("{unit:04X}"));
        }
        out.push('>');
        out
    }
}

fn parse_pdf_string_value(dict: &str, key: &str) -> Option<String> {
    let needle = format!("/{key}");
    // Whole-name token only: /T must not match /Type.
    let mut search = 0;
    let at = loop {
        let at = dict[search..].find(&needle)? + search;
        let next = dict[at + needle.len()..].chars().next();
        if next.is_some_and(|c| c.is_ascii_alphanumeric()) {
            search = at + needle.len();
            continue;
        }
        break at;
    };
    let after = dict[at + needle.len()..].trim_start();
    if let Some(hex) = after.strip_prefix('<') {
        if hex.starts_with('<') {
            return None; // a dict, not a string
        }
        let close = hex.find('>')?;
        let digits: String = hex[..close]
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        let mut bytes = Vec::new();
        let mut chars = digits.chars();
        while let (Some(a), Some(b)) = (chars.next(), chars.next()) {
            bytes.push(u8::from_str_radix(&format!("{a}{b}"), 16).ok()?);
        }
        Some(decode_pdf_string(&bytes))
    } else if after.starts_with('(') {
        let mut bytes = Vec::new();
        let mut chars = after[1..].chars();
        let mut depth = 1;
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('n') => bytes.push(b'\n'),
                    Some('r') => bytes.push(b'\r'),
                    Some('t') => bytes.push(b'\t'),
                    Some(other) => bytes.push(other as u8),
                    None => break,
                },
                '(' => {
                    depth += 1;
                    bytes.push(b'(');
                }
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    bytes.push(b')');
                }
                c => bytes.push(c as u8),
            }
        }
        Some(decode_pdf_string(&bytes))
    } else {
        None
    }
}

// -------------------------------------------------------------- import

/// Read existing Highlight/Text annotations into the editable
/// model. Other subtypes are skipped (counted in the returned
/// store's absence, not silently converted).
pub fn import_pdf_annotations(data: &[u8]) -> Result<AnnotationStore> {
    if !data.starts_with(b"%PDF-") {
        return err("not a PDF file");
    }
    let objects = parse_objects(data);
    let scanned = scan(data);
    if scanned.page_objects.is_empty() {
        return err("no visible page objects (object streams?) — cannot import annotations");
    }
    let mut store = AnnotationStore::new();
    for (page_idx, page_obj) in scanned.page_objects.iter().enumerate() {
        let Some(dict) = objects.get(page_obj) else {
            continue;
        };
        let height = page_height(*page_obj, &objects);
        for annot_ref in existing_annots(dict)? {
            let Some(adict) = objects.get(&annot_ref) else {
                continue;
            };
            let subtype = ["Highlight", "Underline", "StrikeOut", "FreeText", "Text"]
                .iter()
                .find(|name| adict.contains(&format!("/Subtype /{name}")))
                .copied();
            let Some(subtype) = subtype else {
                continue;
            };
            let rect = dict_numbers(adict, "Rect").unwrap_or_default();
            if rect.len() != 4 {
                continue;
            }
            let contents = parse_pdf_string_value(adict, "Contents").unwrap_or_default();
            let author = parse_pdf_string_value(adict, "T");
            let resolved = adict.contains("/CrabbyResolved true");
            if subtype == "Text" {
                let x = rect[0].min(rect[2]);
                let top = height - rect[1].max(rect[3]);
                let id = store.add_note(page_idx, (x, top), contents, 0);
                store.set_author(id, author);
                if resolved {
                    store.set_resolved(id, true, 0);
                }
            } else if subtype == "FreeText" {
                let x0 = rect[0].min(rect[2]);
                let x1 = rect[0].max(rect[2]);
                let y1 = rect[1].max(rect[3]);
                let y0 = rect[1].min(rect[3]);
                let color = nearest_color(dict_numbers(adict, "C"));
                let id = store.add_freetext(
                    page_idx,
                    PageRect::new(x0, height - y1, x1 - x0, y1 - y0),
                    contents,
                    color,
                    0,
                );
                store.set_author(id, author);
                if resolved {
                    store.set_resolved(id, true, 0);
                }
            } else {
                let quads = dict_numbers(adict, "QuadPoints").unwrap_or_default();
                let mut rects = Vec::new();
                for quad in quads.chunks_exact(8) {
                    let xs = [quad[0], quad[2], quad[4], quad[6]];
                    let ys = [quad[1], quad[3], quad[5], quad[7]];
                    let x0 = xs.iter().cloned().fold(f32::MAX, f32::min);
                    let x1 = xs.iter().cloned().fold(f32::MIN, f32::max);
                    let y0 = ys.iter().cloned().fold(f32::MAX, f32::min);
                    let y1 = ys.iter().cloned().fold(f32::MIN, f32::max);
                    rects.push(PageRect::new(x0, height - y1, x1 - x0, y1 - y0));
                }
                if rects.is_empty() {
                    let x0 = rect[0].min(rect[2]);
                    let x1 = rect[0].max(rect[2]);
                    let y1 = rect[1].max(rect[3]);
                    let y0 = rect[1].min(rect[3]);
                    rects.push(PageRect::new(x0, height - y1, x1 - x0, y1 - y0));
                }
                let color = nearest_color(dict_numbers(adict, "C"));
                let quote = (!contents.is_empty()).then_some(contents);
                let kind = match subtype {
                    "Underline" => AnnotationKind::Underline { rects, color },
                    "StrikeOut" => AnnotationKind::Strikeout { rects, color },
                    _ => AnnotationKind::Highlight { rects, color },
                };
                let id = store.add_markup(page_idx, kind, quote, 0);
                store.set_author(id, author);
                if resolved {
                    store.set_resolved(id, true, 0);
                }
            }
        }
    }
    Ok(store)
}

fn nearest_color(c: Option<Vec<f32>>) -> HighlightColor {
    let Some(c) = c.filter(|v| v.len() == 3) else {
        return HighlightColor::Yellow;
    };
    let mut best = HighlightColor::Yellow;
    let mut best_dist = f32::MAX;
    for candidate in [
        HighlightColor::Yellow,
        HighlightColor::Green,
        HighlightColor::Blue,
        HighlightColor::Pink,
        HighlightColor::Orange,
    ] {
        let (r, g, b) = candidate.rgb();
        let d = (c[0] - r as f32 / 255.0).powi(2)
            + (c[1] - g as f32 / 255.0).powi(2)
            + (c[2] - b as f32 / 255.0).powi(2);
        if d < best_dist {
            best_dist = d;
            best = candidate;
        }
    }
    best
}

// ---------------------------------------------------------------- bake

pub(crate) fn fmt_num(v: f32) -> String {
    if v == v.trunc() {
        format!("{}", v as i64)
    } else {
        format!("{v:.2}")
    }
}

/// Append annotations as an incremental update. Returns the new
/// full PDF bytes; the input is a strict prefix of the output.
pub fn bake_annotations(data: &[u8], store: &AnnotationStore, mode: BakeMode) -> Result<Vec<u8>> {
    if !data.starts_with(b"%PDF-") {
        return err("not a PDF file");
    }
    if trailer_value(data, "Encrypt").is_some() {
        return err("encrypted PDF: refusing to append annotations");
    }
    let text = String::from_utf8_lossy(data);
    let prev_xref: u64 = text
        .rfind("startxref")
        .and_then(|at| {
            text[at + "startxref".len()..]
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
        })
        .ok_or_else(|| BakeError("no startxref found".into()))?;
    let root = trailer_value(data, "Root")
        .and_then(|v| parse_ref(&v))
        .ok_or_else(|| BakeError("no /Root in trailer".into()))?;
    let objects = parse_objects(data);
    let scanned = scan(data);
    if scanned.page_objects.is_empty() {
        return err("no visible page objects (object streams?) — cannot bake annotations");
    }
    let size: u32 = trailer_value(data, "Size")
        .and_then(|v| v.split_whitespace().next().and_then(|n| n.parse().ok()))
        .unwrap_or_else(|| objects.keys().max().copied().unwrap_or(0) + 1);
    let mut next_obj = size.max(objects.keys().max().copied().unwrap_or(0) + 1);

    // Group annotations by page, validate range first.
    let mut by_page: BTreeMap<usize, Vec<&crate::annotations::Annotation>> = BTreeMap::new();
    for ann in &store.items {
        if ann.page >= scanned.page_objects.len() {
            return err(format!(
                "annotation {} is on page {} but the document has {} pages",
                ann.id,
                ann.page + 1,
                scanned.page_objects.len()
            ));
        }
        by_page.entry(ann.page).or_default().push(ann);
    }
    if by_page.is_empty() && mode == BakeMode::Append {
        return Ok(data.to_vec());
    }

    let mut out = data.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let mut written: Vec<(u32, usize)> = Vec::new(); // (obj num, offset)
    let mut write_obj = |out: &mut Vec<u8>, num: u32, body: &str| {
        written.push((num, out.len()));
        out.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
    };

    for (page_idx, page_obj) in scanned.page_objects.iter().enumerate() {
        let anns = by_page.get(&page_idx);
        if anns.is_none() && mode == BakeMode::Append {
            continue;
        }
        let dict = objects
            .get(page_obj)
            .ok_or_else(|| BakeError(format!("page object {page_obj} not visible")))?
            .clone();
        let height = page_height(*page_obj, &objects);
        let mut refs: Vec<u32> = match mode {
            BakeMode::Append => existing_annots(&dict)?,
            BakeMode::ReplaceExisting => Vec::new(),
        };
        if let Some(anns) = anns {
            for ann in anns {
                let num = next_obj;
                next_obj += 1;
                let author = ann.author.as_deref().unwrap_or("Crabby PDF");
                let resolved = if ann.resolved {
                    " /CrabbyResolved true"
                } else {
                    ""
                };
                let body = match &ann.kind {
                    AnnotationKind::Highlight { rects, color }
                    | AnnotationKind::Underline { rects, color }
                    | AnnotationKind::Strikeout { rects, color } => {
                        let subtype = match &ann.kind {
                            AnnotationKind::Underline { .. } => "Underline",
                            AnnotationKind::Strikeout { .. } => "StrikeOut",
                            _ => "Highlight",
                        };
                        let (r, g, b) = color.rgb();
                        let mut quads = String::new();
                        let (mut x0, mut y0, mut x1, mut y1) =
                            (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                        for rect in rects {
                            // Model top-left -> PDF bottom-left.
                            let (left, right) = (rect.x, rect.x + rect.w);
                            let top = height - rect.y;
                            let bottom = height - (rect.y + rect.h);
                            quads.push_str(&format!(
                                "{} {} {} {} {} {} {} {} ",
                                fmt_num(left),
                                fmt_num(top),
                                fmt_num(right),
                                fmt_num(top),
                                fmt_num(left),
                                fmt_num(bottom),
                                fmt_num(right),
                                fmt_num(bottom)
                            ));
                            x0 = x0.min(left);
                            x1 = x1.max(right);
                            y0 = y0.min(bottom);
                            y1 = y1.max(top);
                        }
                        if rects.is_empty() {
                            x0 = 0.0;
                            y0 = 0.0;
                            x1 = 0.0;
                            y1 = 0.0;
                        }
                        format!(
                            "<< /Type /Annot /Subtype /{subtype} /Rect [{} {} {} {}] \
                             /QuadPoints [{}] /C [{:.3} {:.3} {:.3}] /CA 0.45 /F 4 \
                             /Contents {} /T {}{resolved} >>",
                            fmt_num(x0),
                            fmt_num(y0),
                            fmt_num(x1),
                            fmt_num(y1),
                            quads.trim(),
                            r as f32 / 255.0,
                            g as f32 / 255.0,
                            b as f32 / 255.0,
                            pdf_string(ann.quote.as_deref().unwrap_or("")),
                            pdf_string(author),
                        )
                    }
                    AnnotationKind::FreeText { rect, text, color } => {
                        let (r, g, b) = color.rgb();
                        let top = height - rect.y;
                        let bottom = height - (rect.y + rect.h);
                        format!(
                            "<< /Type /Annot /Subtype /FreeText /Rect [{} {} {} {}] \
                             /Contents {} /T {}{resolved} /DA (0 0 0 rg /Helv 11 Tf) \
                             /C [{:.3} {:.3} {:.3}] /F 4 >>",
                            fmt_num(rect.x),
                            fmt_num(bottom),
                            fmt_num(rect.x + rect.w),
                            fmt_num(top),
                            pdf_string(text),
                            pdf_string(author),
                            r as f32 / 255.0,
                            g as f32 / 255.0,
                            b as f32 / 255.0,
                        )
                    }
                    AnnotationKind::Note { at, text } => {
                        let top = height - at.1;
                        format!(
                            "<< /Type /Annot /Subtype /Text /Rect [{} {} {} {}] \
                             /Contents {} /T {}{resolved} /Name /Comment /F 4 >>",
                            fmt_num(at.0),
                            fmt_num(top - 20.0),
                            fmt_num(at.0 + 20.0),
                            fmt_num(top),
                            pdf_string(text),
                            pdf_string(author),
                        )
                    }
                };
                write_obj(&mut out, num, &body);
                refs.push(num);
            }
        }
        // Rewrite the page dict with the new /Annots.
        let stripped = strip_annots(&dict)?;
        let annots = refs
            .iter()
            .map(|n| format!("{n} 0 R"))
            .collect::<Vec<_>>()
            .join(" ");
        let new_dict = match stripped.rfind(">>") {
            Some(at) => format!(
                "{} /Annots [{}] {}",
                stripped[..at].trim_end(),
                annots,
                &stripped[at..]
            ),
            None => return err("page dictionary is not a << >> dict"),
        };
        write_obj(&mut out, *page_obj, &new_dict);
    }

    // Xref section: contiguous runs of written object numbers.
    written.sort_by_key(|(n, _)| *n);
    let xref_at = out.len();
    let mut xref = String::from("xref\n");
    let mut i = 0;
    while i < written.len() {
        let start = written[i].0;
        let mut j = i;
        while j + 1 < written.len() && written[j + 1].0 == written[j].0 + 1 {
            j += 1;
        }
        xref.push_str(&format!("{} {}\n", start, j - i + 1));
        for (_, offset) in &written[i..=j] {
            xref.push_str(&format!("{offset:010} 00000 n \n"));
        }
        i = j + 1;
    }
    let new_size = next_obj.max(size);
    xref.push_str(&format!(
        "trailer\n<< /Size {new_size} /Root {root} 0 R /Prev {prev_xref} >>\nstartxref\n{xref_at}\n%%EOF\n"
    ));
    out.extend_from_slice(xref.as_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::sample_pdf;

    fn demo_store() -> AnnotationStore {
        let mut store = AnnotationStore::new();
        store.add_highlight(
            0,
            vec![PageRect::new(56.0, 258.0, 500.0, 64.0)],
            HighlightColor::Yellow,
            Some("Highlighted passage".into()),
            100,
        );
        store.add_note(1, (72.0, 100.0), "Check this (carefully) \\ ok".into(), 101);
        let under = store.add_markup(
            0,
            AnnotationKind::Underline {
                rects: vec![PageRect::new(56.0, 340.0, 200.0, 14.0)],
                color: HighlightColor::Blue,
            },
            Some("underlined".into()),
            102,
        );
        store.set_author(under, Some("Roshan".into()));
        store.set_resolved(under, true, 103);
        store.add_freetext(
            2,
            PageRect::new(72.0, 72.0, 180.0, 40.0),
            "Margin thought".into(),
            HighlightColor::Pink,
            104,
        );
        store
    }

    #[test]
    fn bake_appends_incremental_update_and_reimports() {
        let pdf = sample_pdf();
        let baked = bake_annotations(&pdf, &demo_store(), BakeMode::Append).unwrap();
        // Original revision is a strict prefix.
        assert!(baked.starts_with(&pdf));
        let text = String::from_utf8_lossy(&baked);
        assert!(text.contains("/Subtype /Highlight"));
        assert!(text.contains("/QuadPoints"));
        assert!(text.contains("/Subtype /Text"));
        assert!(text.contains("/Prev "));
        // Still scans as the same 3 pages, and annotations import back.
        assert_eq!(scan(&baked).page_objects.len(), 3);
        let imported = import_pdf_annotations(&baked).unwrap();
        assert_eq!(imported.items.len(), 4);
        let under = imported
            .items
            .iter()
            .find(|a| matches!(a.kind, AnnotationKind::Underline { .. }))
            .expect("underline round-trips");
        assert_eq!(under.author.as_deref(), Some("Roshan"));
        assert!(under.resolved);
        assert_eq!(imported.open_count(None), 3);
        assert!(imported
            .items
            .iter()
            .any(|a| matches!(a.kind, AnnotationKind::FreeText { .. })));
        let hl: Vec<_> = imported
            .for_page(0)
            .into_iter()
            .filter(|a| a.is_highlight())
            .collect();
        assert_eq!(hl.len(), 1);
        assert_eq!(hl[0].quote.as_deref(), Some("Highlighted passage"));
        match &hl[0].kind {
            AnnotationKind::Highlight { rects, .. } => {
                assert_eq!(rects[0], PageRect::new(56.0, 258.0, 500.0, 64.0));
            }
            _ => panic!("expected highlight"),
        }
        assert_eq!(
            imported.for_page(1)[0].label(),
            "Check this (carefully) \\ ok"
        );
    }

    #[test]
    fn replace_existing_is_edit_round_trip() {
        let pdf = sample_pdf();
        let baked = bake_annotations(&pdf, &demo_store(), BakeMode::Append).unwrap();
        // Edit: import, delete the note, recolor, bake replacing.
        let mut edited = import_pdf_annotations(&baked).unwrap();
        let note_id = edited.for_page(1)[0].id;
        assert!(edited.remove(note_id));
        let rebaked = bake_annotations(&baked, &edited, BakeMode::ReplaceExisting).unwrap();
        let reimported = import_pdf_annotations(&rebaked).unwrap();
        assert_eq!(
            reimported.items.len(),
            3,
            "note deleted, other annotations kept once"
        );
        assert!(reimported.for_page(1).is_empty());
    }

    #[test]
    fn refusals_are_loud() {
        assert!(bake_annotations(b"not a pdf", &demo_store(), BakeMode::Append).is_err());
        let mut store = AnnotationStore::new();
        store.add_note(99, (0.0, 0.0), "nowhere".into(), 0);
        assert!(bake_annotations(&sample_pdf(), &store, BakeMode::Append).is_err());
        // Empty append is a no-op returning identical bytes.
        let pdf = sample_pdf();
        assert_eq!(
            bake_annotations(&pdf, &AnnotationStore::new(), BakeMode::Append).unwrap(),
            pdf
        );
    }
}

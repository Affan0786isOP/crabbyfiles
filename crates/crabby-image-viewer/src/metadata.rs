//! XMP metadata (title / description / keywords / rating /
//! label / creator) embedded in JPEG APP1, PNG `iTXt`, WebP
//! `XMP ` chunks, or a raw `.xmp` packet. EXIF (see
//! [`crate::exif`]) says how the photo was taken; XMP says what
//! the photographer called it — Lightroom/Bridge/DigiKam write
//! it, and the Info panel + library search should honour it.
//!
//! This is a bounded, tolerant extractor, not an XML parser:
//! input is capped, fields are length-capped, entities are
//! decoded, and malformed packets yield whatever parsed (or
//! nothing), never a panic. GPS is deliberately not read here —
//! location stays behind the EXIF location grant.

use crate::exif::Fields;

/// Cap on the XMP packet examined.
pub const MAX_XMP_BYTES: usize = 1024 * 1024;
const MAX_FIELD_CHARS: usize = 512;
const MAX_KEYWORDS: usize = 64;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct XmpMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
    pub creator: Option<String>,
    pub rights: Option<String>,
    pub keywords: Vec<String>,
    /// xmp:Rating, -1 (rejected) or 0..=5.
    pub rating: Option<i8>,
    pub label: Option<String>,
    pub create_date: Option<String>,
}

impl XmpMetadata {
    pub fn is_empty(&self) -> bool {
        *self == XmpMetadata::default()
    }

    /// Info-panel rows, in display order.
    pub fn fields(&self) -> Fields {
        let mut out = Vec::new();
        for (label, value) in [("Title", &self.title), ("Description", &self.description)] {
            if let Some(v) = value {
                if !v.is_empty() {
                    out.push((label.to_string(), v.clone()));
                }
            }
        }
        if !self.keywords.is_empty() {
            out.push(("Keywords".into(), self.keywords.join(", ")));
        }
        if let Some(v) = &self.creator {
            out.push(("Creator".into(), v.clone()));
        }
        if let Some(rating) = self.rating {
            out.push((
                "XMP rating".into(),
                if rating < 0 {
                    "Rejected".to_string()
                } else {
                    format!("{rating} / 5")
                },
            ));
        }
        for (label, value) in [
            ("Label", &self.label),
            ("Created", &self.create_date),
            ("Rights", &self.rights),
        ] {
            if let Some(v) = value {
                if !v.is_empty() {
                    out.push((label.to_string(), v.clone()));
                }
            }
        }
        out
    }
}

/// Locate the embedded XMP packet, if any.
pub fn extract_xmp(data: &[u8]) -> Option<String> {
    let packet: &[u8] = if data.starts_with(&[0xFF, 0xD8]) {
        jpeg_xmp(data)?
    } else if data.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        png_xmp(data)?
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        webp_xmp(data)?
    } else if data.starts_with(b"<?xpacket") || data.starts_with(b"<x:xmpmeta") {
        data
    } else {
        return None;
    };
    let capped = &packet[..packet.len().min(MAX_XMP_BYTES)];
    Some(String::from_utf8_lossy(capped).into_owned())
}

fn jpeg_xmp(data: &[u8]) -> Option<&[u8]> {
    const NS: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    let mut pos = 2usize;
    loop {
        if data.get(pos) != Some(&0xFF) {
            return None;
        }
        let marker = *data.get(pos + 1)?;
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let len = u16::from_be_bytes([*data.get(pos + 2)?, *data.get(pos + 3)?]) as usize;
        if len < 2 {
            return None;
        }
        let seg = data.get(pos + 4..pos + 2 + len)?;
        if marker == 0xE1 && seg.starts_with(NS) {
            return Some(&seg[NS.len()..]);
        }
        pos += 2 + len;
    }
}

fn png_xmp(data: &[u8]) -> Option<&[u8]> {
    // iTXt: keyword\0 compression-flag compression-method
    // language\0 translated\0 text. Only uncompressed XMP is
    // read; compressed iTXt would need inflate (honest limit).
    let mut pos = 8usize;
    loop {
        let len = u32::from_be_bytes(data.get(pos..pos + 4)?.try_into().ok()?) as usize;
        let kind = data.get(pos + 4..pos + 8)?;
        let chunk = data.get(pos + 8..pos + 8 + len)?;
        if kind == b"iTXt" && chunk.starts_with(b"XML:com.adobe.xmp\0") {
            let rest = &chunk[b"XML:com.adobe.xmp\0".len()..];
            if rest.len() < 2 || rest[0] != 0 {
                return None; // compressed: not read
            }
            let rest = &rest[2..];
            let lang_end = rest.iter().position(|&b| b == 0)?;
            let rest = &rest[lang_end + 1..];
            let translated_end = rest.iter().position(|&b| b == 0)?;
            return Some(&rest[translated_end + 1..]);
        }
        if kind == b"IEND" {
            return None;
        }
        pos += 12 + len;
    }
}

fn webp_xmp(data: &[u8]) -> Option<&[u8]> {
    let mut pos = 12usize;
    loop {
        let kind = data.get(pos..pos + 4)?;
        let len = u32::from_le_bytes(data.get(pos + 4..pos + 8)?.try_into().ok()?) as usize;
        let chunk = data.get(pos + 8..pos + 8 + len)?;
        if kind == b"XMP " {
            return Some(chunk);
        }
        pos += 8 + len + (len % 2);
    }
}

/// Parse the fields the viewer surfaces from an XMP packet.
/// Handles both attribute form (`xmp:Rating="4"`) and element
/// form (`<xmp:Rating>4</xmp:Rating>`), and rdf:Alt/Bag/Seq
/// `rdf:li` lists for dc:title/description/subject/creator.
pub fn parse_xmp(xml: &str) -> XmpMetadata {
    // Cap on a char boundary: slicing at exactly
    // MAX_XMP_BYTES panics when a multibyte character
    // straddles the cap (Leap-2 review).
    let mut cap = xml.len().min(MAX_XMP_BYTES);
    while cap > 0 && !xml.is_char_boundary(cap) {
        cap -= 1;
    }
    let xml = &xml[..cap];
    XmpMetadata {
        title: first_li(xml, "dc:title").or_else(|| element_text(xml, "dc:title")),
        description: first_li(xml, "dc:description")
            .or_else(|| element_text(xml, "dc:description")),
        creator: first_li(xml, "dc:creator").or_else(|| element_text(xml, "dc:creator")),
        rights: first_li(xml, "dc:rights").or_else(|| element_text(xml, "dc:rights")),
        keywords: all_li(xml, "dc:subject"),
        rating: attr_value(xml, "xmp:Rating")
            .or_else(|| element_text(xml, "xmp:Rating"))
            .and_then(|v| v.trim().parse::<i8>().ok())
            .filter(|r| (-1..=5).contains(r)),
        label: attr_value(xml, "xmp:Label").or_else(|| element_text(xml, "xmp:Label")),
        create_date: attr_value(xml, "xmp:CreateDate")
            .or_else(|| element_text(xml, "xmp:CreateDate")),
    }
}

/// Convenience: extract + parse in one call.
pub fn xmp_metadata(data: &[u8]) -> XmpMetadata {
    extract_xmp(data)
        .map(|xml| parse_xmp(&xml))
        .unwrap_or_default()
}

fn clean(raw: &str) -> Option<String> {
    // Bound the work: fields cap at MAX_FIELD_CHARS, so only a
    // bounded prefix (entities are <=10 bytes/char) can matter.
    let raw = raw.trim_start();
    let mut cap = raw.len().min(MAX_FIELD_CHARS * 16);
    while cap > 0 && !raw.is_char_boundary(cap) {
        cap -= 1;
    }
    let decoded = decode_entities(&raw[..cap]);
    let text = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().take(MAX_FIELD_CHARS).collect();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        // Search only the entity window: find(';') over the whole
        // tail is quadratic on '&'-dense hostile packets with no
        // semicolons.
        let window = &tail[..tail.len().min(11)];
        let Some(semi) = window.find(';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=semi]),
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// Inner XML of `<tag ...>...</tag>`, first occurrence.
fn element_inner<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let start = xml.find(&open)? + open.len();
    let after = &xml[start..];
    // Next char must end the tag name (space, '>' or '/').
    match after.chars().next() {
        Some(c) if c.is_whitespace() || c == '>' || c == '/' => {}
        _ => return None,
    }
    let gt = after.find('>')?;
    if after[..gt].ends_with('/') {
        return None; // self-closing
    }
    let body = &after[gt + 1..];
    let close = format!("</{tag}>");
    let end = body.find(&close)?;
    Some(&body[..end])
}

/// Text of `<tag>text</tag>` with nested markup stripped.
fn element_text(xml: &str, tag: &str) -> Option<String> {
    let inner = element_inner(xml, tag)?;
    clean(&strip_tags(inner))
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// All `rdf:li` texts inside `<tag>...</tag>`, capped.
fn all_li(xml: &str, tag: &str) -> Vec<String> {
    let Some(inner) = element_inner(xml, tag) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut rest = inner;
    while out.len() < MAX_KEYWORDS {
        let Some(at) = rest.find("<rdf:li") else {
            break;
        };
        let after = &rest[at + 7..];
        let Some(gt) = after.find('>') else { break };
        if after[..gt].ends_with('/') {
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find("</rdf:li>") else {
            break;
        };
        if let Some(text) = clean(&strip_tags(&body[..end])) {
            if !out.contains(&text) {
                out.push(text);
            }
        }
        rest = &body[end + 9..];
    }
    out
}

fn first_li(xml: &str, tag: &str) -> Option<String> {
    all_li(xml, tag).into_iter().next()
}

/// Attribute value `name="..."` or `name='...'`, first match.
fn attr_value(xml: &str, name: &str) -> Option<String> {
    let at = xml.find(name)?;
    let rest = xml[at + name.len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let body = &rest[quote.len_utf8()..];
    let end = body.find(quote)?;
    clean(&body[..end])
}

// ------------------------------------------------------------ IPTC-IIM

/// IPTC-IIM (legacy Photoshop/press metadata): headline,
/// caption, keywords, byline, credit, copyright, city/country
/// and date created, from a JPEG APP13 Photoshop IRB
/// (resource 0x0404), a raw IIM stream, or a TIFF Photoshop
/// tag payload passed through as bytes. Bounded and tolerant
/// like the XMP extractor: malformed records stop the parse,
/// fields are capped, never a panic.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IptcMetadata {
    pub headline: Option<String>,
    pub caption: Option<String>,
    pub keywords: Vec<String>,
    pub byline: Option<String>,
    pub credit: Option<String>,
    pub copyright: Option<String>,
    pub city: Option<String>,
    pub country: Option<String>,
    pub date_created: Option<String>,
}

impl IptcMetadata {
    pub fn is_empty(&self) -> bool {
        *self == IptcMetadata::default()
    }

    /// Info-panel rows, in display order.
    pub fn fields(&self) -> Fields {
        let mut out = Vec::new();
        for (label, value) in [("Headline", &self.headline), ("Caption", &self.caption)] {
            if let Some(v) = value {
                if !v.is_empty() {
                    out.push((label.to_string(), v.clone()));
                }
            }
        }
        if !self.keywords.is_empty() {
            out.push(("IPTC keywords".into(), self.keywords.join(", ")));
        }
        for (label, value) in [
            ("Byline", &self.byline),
            ("Credit", &self.credit),
            ("City", &self.city),
            ("Country", &self.country),
            ("Date created", &self.date_created),
            ("Copyright", &self.copyright),
        ] {
            if let Some(v) = value {
                if !v.is_empty() {
                    out.push((label.to_string(), v.clone()));
                }
            }
        }
        out
    }
}

/// Extract IPTC from a whole file's bytes (JPEG APP13 or a
/// raw IIM stream starting with the 0x1C record tag).
pub fn iptc_metadata(data: &[u8]) -> IptcMetadata {
    if data.starts_with(&[0xFF, 0xD8]) {
        if let Some(iim) = jpeg_iptc(data) {
            return parse_iim(iim);
        }
        return IptcMetadata::default();
    }
    if data.first() == Some(&0x1C) {
        return parse_iim(data);
    }
    IptcMetadata::default()
}

fn jpeg_iptc(data: &[u8]) -> Option<&[u8]> {
    const NS: &[u8] = b"Photoshop 3.0\0";
    let mut pos = 2usize;
    loop {
        if data.get(pos) != Some(&0xFF) {
            return None;
        }
        let marker = *data.get(pos + 1)?;
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let len = u16::from_be_bytes([*data.get(pos + 2)?, *data.get(pos + 3)?]) as usize;
        if len < 2 {
            return None;
        }
        let seg = data.get(pos + 4..pos + 2 + len)?;
        if marker == 0xED && seg.starts_with(NS) {
            return photoshop_irb_iptc(&seg[NS.len()..]);
        }
        pos += 2 + len;
    }
}

/// Walk Photoshop Image Resource Blocks to resource 0x0404
/// (IPTC-NAA record). Blocks: "8BIM", u16 id, Pascal name
/// padded to even, u32 size, data padded to even.
fn photoshop_irb_iptc(mut data: &[u8]) -> Option<&[u8]> {
    while data.len() >= 7 {
        if &data[0..4] != b"8BIM" {
            return None;
        }
        let id = u16::from_be_bytes([data[4], data[5]]);
        let name_len = data[6] as usize;
        // Name field is padded to make its total size even
        // (a zero length still occupies one pad byte).
        let name_field = if name_len == 0 {
            2
        } else {
            (1 + name_len + 1) & !1
        };
        let size_at = 6 + name_field;
        if data.len() < size_at + 4 {
            return None;
        }
        let size = u32::from_be_bytes(data[size_at..size_at + 4].try_into().ok()?) as usize;
        let start = size_at + 4;
        let block = data.get(start..start.checked_add(size)?)?;
        if id == 0x0404 {
            return Some(block);
        }
        let advance = start + size + (size & 1);
        data = data.get(advance..)?;
    }
    None
}

/// Parse an IIM dataset stream: 0x1C, record, dataset,
/// u16 length (high bit = extended length form).
pub fn parse_iim(data: &[u8]) -> IptcMetadata {
    let mut out = IptcMetadata::default();
    let mut pos = 0usize;
    let capped = &data[..data.len().min(MAX_XMP_BYTES)];
    while pos + 5 <= capped.len() {
        if capped[pos] != 0x1C {
            break;
        }
        let record = capped[pos + 1];
        let dataset = capped[pos + 2];
        let raw_len = u16::from_be_bytes([capped[pos + 3], capped[pos + 4]]) as usize;
        pos += 5;
        let len = if raw_len & 0x8000 != 0 {
            let len_bytes = raw_len & 0x7fff;
            if len_bytes == 0 || len_bytes > 4 || pos + len_bytes > capped.len() {
                break;
            }
            let mut value = 0usize;
            for &b in &capped[pos..pos + len_bytes] {
                value = (value << 8) | b as usize;
            }
            pos += len_bytes;
            value
        } else {
            raw_len
        };
        let Some(value) = capped.get(pos..pos.saturating_add(len)) else {
            break;
        };
        pos += len;
        if record != 2 {
            continue;
        }
        let text = String::from_utf8_lossy(value)
            .trim()
            .chars()
            .take(MAX_FIELD_CHARS)
            .collect::<String>();
        if text.is_empty() {
            continue;
        }
        match dataset {
            5 => out.headline = Some(text),
            25 => {
                if out.keywords.len() < MAX_KEYWORDS {
                    out.keywords.push(text);
                }
            }
            55 => out.date_created = Some(format_iim_date(&text)),
            80 => out.byline = Some(text),
            90 => out.city = Some(text),
            101 => out.country = Some(text),
            110 => out.credit = Some(text),
            116 => out.copyright = Some(text),
            120 => out.caption = Some(text),
            _ => {}
        }
    }
    out
}

fn format_iim_date(text: &str) -> String {
    // CCYYMMDD -> CCYY-MM-DD when it really looks like one.
    if text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &text[0..4], &text[4..6], &text[6..8])
    } else {
        text.to_string()
    }
}

// ------------------------------------------------------ metadata strip

/// What a strip removed, for honest UI/agent reporting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StripReport {
    pub format: &'static str,
    pub removed: Vec<String>,
    pub bytes_before: usize,
    pub bytes_after: usize,
}

/// Remove embedded metadata (EXIF/XMP/IPTC/comments/text and
/// ancillary descriptive chunks) from JPEG, PNG or WebP
/// bytes without touching the image data, for privacy-safe
/// sharing. ICC profiles are kept (they describe colour, not
/// the photographer) unless `strip_icc` is set. Returns the
/// cleaned bytes plus a report; unknown formats are a named
/// error, never a silent copy.
pub fn strip_metadata(data: &[u8], strip_icc: bool) -> Result<(Vec<u8>, StripReport), String> {
    if data.starts_with(&[0xFF, 0xD8]) {
        strip_jpeg(data, strip_icc)
    } else if data.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        strip_png(data, strip_icc)
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        strip_webp(data, strip_icc)
    } else {
        Err("strip metadata: only JPEG, PNG and WebP containers are supported".into())
    }
}

fn strip_jpeg(data: &[u8], strip_icc: bool) -> Result<(Vec<u8>, StripReport), String> {
    let mut out = vec![0xFF, 0xD8];
    let mut removed = Vec::new();
    let mut pos = 2usize;
    loop {
        // Find the next marker (skip fill 0xFF bytes).
        if data.get(pos) != Some(&0xFF) {
            return Err("strip metadata: malformed JPEG (expected marker)".into());
        }
        let mut marker_at = pos + 1;
        while data.get(marker_at) == Some(&0xFF) {
            marker_at += 1;
        }
        let marker = *data
            .get(marker_at)
            .ok_or("strip metadata: truncated JPEG")?;
        if marker == 0xDA {
            // Start of scan: entropy data to EOF is image data.
            out.extend_from_slice(&data[pos..]);
            break;
        }
        if marker == 0xD9 {
            out.extend_from_slice(&[0xFF, 0xD9]);
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            out.extend_from_slice(&[0xFF, marker]);
            pos = marker_at + 1;
            continue;
        }
        let len_at = marker_at + 1;
        let len = u16::from_be_bytes([
            *data.get(len_at).ok_or("strip metadata: truncated JPEG")?,
            *data
                .get(len_at + 1)
                .ok_or("strip metadata: truncated JPEG")?,
        ]) as usize;
        if len < 2 {
            return Err("strip metadata: malformed JPEG segment length".into());
        }
        let seg_end = len_at + len;
        let seg = data
            .get(len_at + 2..seg_end)
            .ok_or("strip metadata: truncated JPEG segment")?;
        let label = match marker {
            0xE0 => None, // JFIF header: keep
            0xE1 if seg.starts_with(b"Exif\0\0") => Some("EXIF"),
            0xE1 if seg.starts_with(b"http://ns.adobe.com/xap/1.0/") => Some("XMP"),
            0xE1 => Some("APP1"),
            0xE2 if seg.starts_with(b"ICC_PROFILE\0") => {
                if strip_icc {
                    Some("ICC profile")
                } else {
                    None
                }
            }
            0xED => Some("Photoshop/IPTC"),
            0xEE => Some("Adobe APP14"),
            0xFE => Some("comment"),
            0xE3..=0xEF => Some("APPn metadata"),
            _ => None,
        };
        match label {
            Some(name) => {
                if !removed.iter().any(|r| r == name) {
                    removed.push(name.to_string());
                }
            }
            None => out.extend_from_slice(&data[pos..seg_end]),
        }
        pos = seg_end;
    }
    Ok((
        out.clone(),
        StripReport {
            format: "JPEG",
            removed,
            bytes_before: data.len(),
            bytes_after: out.len(),
        },
    ))
}

fn strip_png(data: &[u8], strip_icc: bool) -> Result<(Vec<u8>, StripReport), String> {
    let mut out = data[..8].to_vec();
    let mut removed = Vec::new();
    let mut pos = 8usize;
    loop {
        if pos + 8 > data.len() {
            return Err("strip metadata: truncated PNG".into());
        }
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &data[pos + 4..pos + 8];
        let end = pos
            .checked_add(12)
            .and_then(|v| v.checked_add(len))
            .filter(|&e| e <= data.len())
            .ok_or("strip metadata: truncated PNG chunk")?;
        let label = match kind {
            b"eXIf" => Some("EXIF"),
            b"tEXt" | b"iTXt" | b"zTXt" => Some("text/XMP"),
            b"tIME" => Some("timestamp"),
            b"iCCP" if strip_icc => Some("ICC profile"),
            _ => None,
        };
        match label {
            Some(name) => {
                if !removed.iter().any(|r| r == name) {
                    removed.push(name.to_string());
                }
            }
            None => out.extend_from_slice(&data[pos..end]),
        }
        pos = end;
        if kind == b"IEND" {
            break;
        }
    }
    Ok((
        out.clone(),
        StripReport {
            format: "PNG",
            removed,
            bytes_before: data.len(),
            bytes_after: out.len(),
        },
    ))
}

fn strip_webp(data: &[u8], strip_icc: bool) -> Result<(Vec<u8>, StripReport), String> {
    let mut chunks: Vec<u8> = Vec::new();
    let mut removed = Vec::new();
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let kind = &data[pos..pos + 4];
        let len = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let padded = len + (len & 1);
        let end = pos
            .checked_add(8)
            .and_then(|v| v.checked_add(padded))
            .filter(|&e| e <= data.len())
            .ok_or("strip metadata: truncated WebP chunk")?;
        let label = match kind {
            b"EXIF" => Some("EXIF"),
            b"XMP " => Some("XMP"),
            b"ICCP" if strip_icc => Some("ICC profile"),
            _ => None,
        };
        match label {
            Some(name) => {
                if !removed.iter().any(|r| r == name) {
                    removed.push(name.to_string());
                }
            }
            None => {
                if kind == b"VP8X" && len >= 1 {
                    // Clear EXIF/XMP/ICC feature flags we removed.
                    let mut chunk = data[pos..end].to_vec();
                    if !strip_icc {
                        chunk[8] &= !0b0000_1100; // EXIF | XMP bits
                    } else {
                        chunk[8] &= !0b0010_1100; // + ICC bit
                    }
                    chunks.extend_from_slice(&chunk);
                } else {
                    chunks.extend_from_slice(&data[pos..end]);
                }
            }
        }
        pos = end;
    }
    let mut out = Vec::with_capacity(12 + chunks.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((4 + chunks.len()) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&chunks);
    Ok((
        out.clone(),
        StripReport {
            format: "WebP",
            removed,
            bytes_before: data.len(),
            bytes_after: out.len(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKET: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4" xmp:Label="Green">
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Dusk &amp; Coast</rdf:li></rdf:Alt></dc:title>
   <dc:description><rdf:Alt><rdf:li xml:lang="x-default">Shot on the pier &#8212; evening</rdf:li></rdf:Alt></dc:description>
   <dc:subject><rdf:Bag><rdf:li>coast</rdf:li><rdf:li>dusk</rdf:li><rdf:li>coast</rdf:li></rdf:Bag></dc:subject>
   <dc:creator><rdf:Seq><rdf:li>Tejaswi</rdf:li></rdf:Seq></dc:creator>
   <xmp:CreateDate>2026-12-15T16:29:22</xmp:CreateDate>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    #[test]
    fn parses_lightroom_style_packet() {
        let m = parse_xmp(PACKET);
        assert_eq!(m.title.as_deref(), Some("Dusk & Coast"));
        assert_eq!(
            m.description.as_deref(),
            Some("Shot on the pier \u{2014} evening")
        );
        assert_eq!(m.keywords, vec!["coast", "dusk"]);
        assert_eq!(m.creator.as_deref(), Some("Tejaswi"));
        assert_eq!(m.rating, Some(4));
        assert_eq!(m.label.as_deref(), Some("Green"));
        assert_eq!(m.create_date.as_deref(), Some("2026-12-15T16:29:22"));
        let fields = m.fields();
        assert!(fields
            .iter()
            .any(|(l, v)| l == "Title" && v == "Dusk & Coast"));
        assert!(fields
            .iter()
            .any(|(l, v)| l == "XMP rating" && v == "4 / 5"));
    }

    #[test]
    fn element_form_and_rejected_rating() {
        let m = parse_xmp("<xmp:Rating>-1</xmp:Rating><dc:title>Plain</dc:title>");
        assert_eq!(m.rating, Some(-1));
        assert_eq!(m.title.as_deref(), Some("Plain"));
        assert!(m.fields().iter().any(|(_, v)| v == "Rejected"));
        // Out-of-range rating is dropped, not clamped into a lie.
        assert_eq!(parse_xmp(r#"xmp:Rating="9""#).rating, None);
        assert!(parse_xmp("not xml at all").is_empty());
        assert!(parse_xmp("").is_empty());
    }

    #[test]
    fn extracts_from_jpeg_png_webp() {
        // JPEG APP1.
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let payload = [
            b"http://ns.adobe.com/xap/1.0/\0".as_slice(),
            PACKET.as_bytes(),
        ]
        .concat();
        jpeg.extend(((payload.len() + 2) as u16).to_be_bytes());
        jpeg.extend(&payload);
        jpeg.extend([0xFF, 0xD9]);
        assert_eq!(xmp_metadata(&jpeg).title.as_deref(), Some("Dusk & Coast"));

        // PNG iTXt (uncompressed).
        let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
        let mut chunk = b"XML:com.adobe.xmp\0".to_vec();
        chunk.extend([0, 0]); // compression flag/method
        chunk.push(0); // language
        chunk.push(0); // translated
        chunk.extend(PACKET.as_bytes());
        png.extend((chunk.len() as u32).to_be_bytes());
        png.extend(b"iTXt");
        png.extend(&chunk);
        png.extend([0; 4]); // CRC (not verified)
        assert_eq!(xmp_metadata(&png).rating, Some(4));

        // WebP XMP chunk (odd length exercises padding).
        let mut webp = b"RIFF".to_vec();
        webp.extend([0; 4]);
        webp.extend(b"WEBP");
        webp.extend(b"XMP ");
        webp.extend((PACKET.len() as u32).to_le_bytes());
        webp.extend(PACKET.as_bytes());
        if PACKET.len() % 2 == 1 {
            webp.push(0);
        }
        assert_eq!(xmp_metadata(&webp).keywords.len(), 2);

        assert!(xmp_metadata(b"plain bytes").is_empty());
        assert!(xmp_metadata(&[0xFF, 0xD8, 0xFF, 0xD9]).is_empty());
    }

    #[test]
    fn cap_straddling_multibyte_char_does_not_panic() {
        // A 3-byte char straddling the 1 MiB cap (Leap-2 review).
        let mut xml = "x".repeat(MAX_XMP_BYTES - 1);
        xml.push('\u{20ac}');
        xml.push_str("<xmp:Rating>5</xmp:Rating>");
        let _ = parse_xmp(&xml); // must not panic
    }

    #[test]
    fn hostile_packets_are_bounded() {
        let long_title = format!("<dc:title>{}</dc:title>", "x".repeat(10_000));
        let m = parse_xmp(&long_title);
        assert_eq!(m.title.unwrap().chars().count(), MAX_FIELD_CHARS);
        let many = format!(
            "<dc:subject>{}</dc:subject>",
            (0..500)
                .map(|i| format!("<rdf:li>k{i}</rdf:li>"))
                .collect::<String>()
        );
        assert_eq!(parse_xmp(&many).keywords.len(), MAX_KEYWORDS);
        // Unterminated markup yields nothing, never panics.
        assert!(parse_xmp("<dc:title><rdf:li>oops").title.is_none());
    }
    fn iim_record(dataset: u8, value: &str) -> Vec<u8> {
        let mut out = vec![0x1C, 2, dataset];
        out.extend_from_slice(&(value.len() as u16).to_be_bytes());
        out.extend_from_slice(value.as_bytes());
        out
    }

    #[test]
    fn iptc_from_photoshop_irb_and_raw_iim() {
        let mut iim = Vec::new();
        iim.extend(iim_record(5, "Harbour at dawn"));
        iim.extend(iim_record(25, "harbour"));
        iim.extend(iim_record(25, "dawn"));
        iim.extend(iim_record(80, "A. Photographer"));
        iim.extend(iim_record(55, "20261218"));
        iim.extend(iim_record(120, "Boats in the harbour."));
        let raw = iptc_metadata(&iim);
        assert_eq!(raw.headline.as_deref(), Some("Harbour at dawn"));
        assert_eq!(raw.keywords, vec!["harbour", "dawn"]);
        assert_eq!(raw.date_created.as_deref(), Some("2026-12-18"));
        // Wrap in JPEG APP13 Photoshop IRB resource 0x0404.
        let mut irb = b"8BIM".to_vec();
        irb.extend_from_slice(&0x0404u16.to_be_bytes());
        irb.extend_from_slice(&[0, 0]); // empty Pascal name + pad
        irb.extend_from_slice(&(iim.len() as u32).to_be_bytes());
        irb.extend_from_slice(&iim);
        if iim.len() % 2 == 1 {
            irb.push(0);
        }
        let mut seg = b"Photoshop 3.0\0".to_vec();
        seg.extend_from_slice(&irb);
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xED];
        jpeg.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(&seg);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        assert_eq!(iptc_metadata(&jpeg), raw);
        assert!(iptc_metadata(b"not an image").is_empty());
    }

    #[test]
    fn strip_metadata_jpeg_png_webp() {
        // JPEG: EXIF APP1 + comment removed, JFIF + scan kept.
        let mut jpeg = vec![0xFF, 0xD8];
        let seg = |marker: u8, body: &[u8]| {
            let mut v = vec![0xFF, marker];
            v.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
            v.extend_from_slice(body);
            v
        };
        jpeg.extend(seg(0xE0, b"JFIF\0\x01\x01"));
        jpeg.extend(seg(0xE1, b"Exif\0\0gps-data-here"));
        jpeg.extend(seg(0xFE, b"a comment"));
        jpeg.extend(seg(0xDA, &[1, 1, 0, 0, 63, 0]));
        jpeg.extend_from_slice(&[0x11, 0x22, 0xFF, 0xD9]);
        let (clean, report) = strip_metadata(&jpeg, false).unwrap();
        assert_eq!(report.removed, vec!["EXIF", "comment"]);
        assert!(!clean.windows(3).any(|w| w == b"gps"));
        assert!(clean.windows(4).any(|w| w == b"JFIF"));
        assert!(clean.ends_with(&[0x11, 0x22, 0xFF, 0xD9]));
        // PNG: tEXt/eXIf removed, IHDR/IDAT/IEND kept.
        let chunk = |kind: &[u8; 4], body: &[u8]| {
            let mut v = (body.len() as u32).to_be_bytes().to_vec();
            v.extend_from_slice(kind);
            v.extend_from_slice(body);
            v.extend_from_slice(&[0, 0, 0, 0]);
            v
        };
        let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
        png.extend(chunk(b"IHDR", &[0; 13]));
        png.extend(chunk(b"tEXt", b"Author\0Someone"));
        png.extend(chunk(b"eXIf", b"II*\0"));
        png.extend(chunk(b"IDAT", &[1, 2, 3]));
        png.extend(chunk(b"IEND", &[]));
        let (clean, report) = strip_metadata(&png, false).unwrap();
        assert_eq!(report.removed, vec!["text/XMP", "EXIF"]);
        assert!(!clean.windows(6).any(|w| w == b"Someone"));
        // WebP: EXIF/XMP removed, RIFF size fixed, VP8X flags cleared.
        let wchunk = |kind: &[u8; 4], body: &[u8]| {
            let mut v = kind.to_vec();
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(body);
            if body.len() % 2 == 1 {
                v.push(0);
            }
            v
        };
        let mut body = b"WEBP".to_vec();
        body.extend(wchunk(b"VP8X", &[0x2C, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        body.extend(wchunk(b"EXIF", b"II*\0gps"));
        body.extend(wchunk(b"XMP ", b"<x/>"));
        body.extend(wchunk(b"VP8 ", &[1, 2, 3, 4]));
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
        webp.extend_from_slice(&body);
        let (clean, report) = strip_metadata(&webp, false).unwrap();
        assert_eq!(report.removed, vec!["EXIF", "XMP"]);
        assert_eq!(clean[20] & 0x0C, 0, "EXIF/XMP flags cleared");
        let riff_len = u32::from_le_bytes(clean[4..8].try_into().unwrap()) as usize;
        assert_eq!(riff_len + 8, clean.len());
        assert!(strip_metadata(b"GIF89a....", false).is_err());
    }
}

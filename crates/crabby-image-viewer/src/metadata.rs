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
}

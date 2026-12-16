//! Preview + metadata extraction (std only, parsers written from spec).
//!
//! - EXIF in JPEG APP1/TIFF: make, model, datetime, GPS coordinates.
//! - ID3v2 (2.3/2.4) and FLAC/Vorbis-comment audio tags.
//! - PDF info dictionary basics (title/author/producer/dates, page count).
//! - Text preview with UTF-8 / UTF-16 encoding detection.
//! - Hex preview.
//! - Preview-handler dispatch ([`preview_document`]): image/PDF/audio/
//!   video metadata, archive + Office/EPUB container listings, CSV/TSV
//!   tables, JSON/XML structure, Markdown, text, and binary hex.
//!
//! All parsers are defensive: truncated or hostile input yields `None` /
//! partial fields, never a panic.

use std::fs;
use std::path::Path;

/// Extracted metadata as ordered label/value pairs for a details pane.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metadata {
    pub kind: &'static str,
    pub fields: Vec<(String, String)>,
}

impl Metadata {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            fields: Vec::new(),
        }
    }
    fn push(&mut self, label: &str, value: impl Into<String>) {
        let value = value.into();
        let value = value.trim().trim_matches('\0').trim().to_string();
        if !value.is_empty() {
            self.fields.push((label.to_string(), value));
        }
    }
    pub fn get(&self, label: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, v)| v.as_str())
    }
}

/// Read up to `max` bytes from the start of a file.
fn read_head(path: &Path, max: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = fs::File::open(path).ok()?;
    let mut buf = vec![0u8; max];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

/// Best-effort metadata for a file, dispatched on magic bytes.
pub fn metadata_for(path: &Path) -> Option<Metadata> {
    let head = read_head(path, 4 * 1024 * 1024)?;
    metadata_from_bytes(&head)
}

/// Best-effort metadata from the leading bytes of a file.
pub fn metadata_from_bytes(data: &[u8]) -> Option<Metadata> {
    if data.starts_with(&[0xFF, 0xD8]) {
        return Some(parse_exif(data).unwrap_or_else(|| Metadata::new("JPEG image")));
    }
    if data.starts_with(b"ID3") || data.get(0..2) == Some(&[0xFF, 0xFB][..]) {
        if let Some(m) = parse_id3v2(data) {
            return Some(m);
        }
    }
    if data.starts_with(b"fLaC") {
        return parse_flac(data);
    }
    if data.starts_with(b"%PDF-") {
        return Some(parse_pdf(data));
    }
    if let Some(m) = image_metadata(data) {
        // JPEG already returned above with EXIF; this covers PNG/GIF/
        // BMP/WebP/Netpbm dimensions for the details pane.
        return Some(m);
    }
    if let Some(m) = wav_metadata(data) {
        return Some(m);
    }
    if let Some(m) = mp4_metadata(data) {
        return Some(m);
    }
    None
}

// ---------------------------------------------------------------------------
// EXIF (JPEG APP1 -> TIFF)
// ---------------------------------------------------------------------------

struct Tiff<'a> {
    data: &'a [u8],
    le: bool,
}

impl<'a> Tiff<'a> {
    fn u16(&self, off: usize) -> Option<u16> {
        let b = self.data.get(off..off + 2)?;
        Some(if self.le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    }
    fn u32(&self, off: usize) -> Option<u32> {
        let b = self.data.get(off..off + 4)?;
        Some(if self.le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    }
    fn i32(&self, off: usize) -> Option<i32> {
        self.u32(off).map(|v| v as i32)
    }
    /// Raw value bytes for an IFD entry (inline when <= 4 bytes).
    fn value_bytes(&self, entry: usize, ty: u16, count: u32) -> Option<&'a [u8]> {
        let unit: usize = match ty {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        let total = unit.checked_mul(count as usize)?;
        if total <= 4 {
            self.data.get(entry + 8..entry + 8 + total)
        } else {
            let off = self.u32(entry + 8)? as usize;
            self.data.get(off..off + total)
        }
    }
    fn ascii(&self, entry: usize, ty: u16, count: u32) -> Option<String> {
        if ty != 2 {
            return None;
        }
        let bytes = self.value_bytes(entry, ty, count)?;
        Some(
            String::from_utf8_lossy(bytes)
                .trim_matches('\0')
                .trim()
                .to_string(),
        )
    }
    fn long(&self, entry: usize, ty: u16, count: u32) -> Option<u32> {
        if count < 1 {
            return None;
        }
        match ty {
            3 => self.u16(entry + 8).map(|v| v as u32),
            4 => self.u32(entry + 8),
            _ => None,
        }
    }
    fn rationals(&self, entry: usize, ty: u16, count: u32) -> Option<Vec<f64>> {
        let bytes = self.value_bytes(entry, ty, count)?;
        let sub = Tiff {
            data: bytes,
            le: self.le,
        };
        let mut out = Vec::new();
        for i in 0..count as usize {
            let v = match ty {
                5 => {
                    let (n, d) = (sub.u32(i * 8)?, sub.u32(i * 8 + 4)?);
                    if d == 0 {
                        0.0
                    } else {
                        n as f64 / d as f64
                    }
                }
                10 => {
                    let (n, d) = (sub.i32(i * 8)?, sub.i32(i * 8 + 4)?);
                    if d == 0 {
                        0.0
                    } else {
                        n as f64 / d as f64
                    }
                }
                _ => return None,
            };
            out.push(v);
        }
        Some(out)
    }
    /// Iterate `(tag, type, count, entry_offset)` in an IFD.
    fn ifd_entries(&self, ifd: usize) -> Vec<(u16, u16, u32, usize)> {
        let mut out = Vec::new();
        if let Some(n) = self.u16(ifd) {
            for i in 0..n as usize {
                let e = ifd + 2 + i * 12;
                if let (Some(tag), Some(ty), Some(count)) =
                    (self.u16(e), self.u16(e + 2), self.u32(e + 4))
                {
                    out.push((tag, ty, count, e));
                }
            }
        }
        out
    }
}

fn dms_to_decimal(parts: &[f64], reference: &str) -> Option<f64> {
    if parts.len() < 3 {
        return None;
    }
    let mut v = parts[0] + parts[1] / 60.0 + parts[2] / 3600.0;
    if reference.starts_with('S') || reference.starts_with('W') {
        v = -v;
    }
    Some(v)
}

/// Parse EXIF from JPEG bytes. `None` when no EXIF segment exists.
pub fn parse_exif(jpeg: &[u8]) -> Option<Metadata> {
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut pos = 2usize;
    let tiff_data: &[u8] = loop {
        // Find next marker.
        if jpeg.get(pos) != Some(&0xFF) {
            return None;
        }
        let marker = *jpeg.get(pos + 1)?;
        if marker == 0xDA || marker == 0xD9 {
            return None; // start of scan / end of image
        }
        let len = u16::from_be_bytes([*jpeg.get(pos + 2)?, *jpeg.get(pos + 3)?]) as usize;
        if len < 2 {
            return None;
        }
        let segment = jpeg.get(pos + 4..pos + 2 + len)?;
        if marker == 0xE1 && segment.starts_with(b"Exif\0\0") {
            break &segment[6..];
        }
        pos += 2 + len;
    };
    let le = match tiff_data.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let t = Tiff {
        data: tiff_data,
        le,
    };
    if t.u16(2)? != 42 {
        return None;
    }
    let ifd0 = t.u32(4)? as usize;
    let mut meta = Metadata::new("JPEG image");
    let mut exif_ifd = None;
    let mut gps_ifd = None;
    for (tag, ty, count, e) in t.ifd_entries(ifd0) {
        match tag {
            0x010F => {
                if let Some(v) = t.ascii(e, ty, count) {
                    meta.push("Camera make", v)
                }
            }
            0x0110 => {
                if let Some(v) = t.ascii(e, ty, count) {
                    meta.push("Camera model", v)
                }
            }
            0x0132 => {
                if let Some(v) = t.ascii(e, ty, count) {
                    meta.push("Modified", v)
                }
            }
            0x8769 => exif_ifd = t.long(e, ty, count).map(|v| v as usize),
            0x8825 => gps_ifd = t.long(e, ty, count).map(|v| v as usize),
            _ => {}
        }
    }
    if let Some(ifd) = exif_ifd {
        for (tag, ty, count, e) in t.ifd_entries(ifd) {
            match tag {
                0x9003 => {
                    if let Some(v) = t.ascii(e, ty, count) {
                        meta.push("Taken", v)
                    }
                }
                0xA002 => {
                    if let Some(v) = t.long(e, ty, count) {
                        meta.push("Width", v.to_string())
                    }
                }
                0xA003 => {
                    if let Some(v) = t.long(e, ty, count) {
                        meta.push("Height", v.to_string())
                    }
                }
                0x8827 => {
                    if let Some(v) = t.long(e, ty, count) {
                        meta.push("ISO", v.to_string())
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(ifd) = gps_ifd {
        let (mut lat_ref, mut lon_ref) = (String::new(), String::new());
        let (mut lat, mut lon) = (None, None);
        for (tag, ty, count, e) in t.ifd_entries(ifd) {
            match tag {
                1 => lat_ref = t.ascii(e, ty, count).unwrap_or_default(),
                2 => lat = t.rationals(e, ty, count),
                3 => lon_ref = t.ascii(e, ty, count).unwrap_or_default(),
                4 => lon = t.rationals(e, ty, count),
                _ => {}
            }
        }
        if let (Some(lat), Some(lon)) = (lat, lon) {
            if let (Some(la), Some(lo)) = (
                dms_to_decimal(&lat, &lat_ref),
                dms_to_decimal(&lon, &lon_ref),
            ) {
                meta.push("GPS", format!("{la:.6}, {lo:.6}"));
            }
        }
    }
    Some(meta)
}

// ---------------------------------------------------------------------------
// ID3v2 + FLAC/Vorbis
// ---------------------------------------------------------------------------

fn decode_id3_text(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let (enc, body) = (bytes[0], &bytes[1..]);
    let text = match enc {
        1 => {
            // UTF-16 with BOM.
            let le = body.starts_with(&[0xFF, 0xFE]);
            let body = if body.len() >= 2 { &body[2..] } else { body };
            decode_utf16(body, le)
        }
        2 => decode_utf16(body, false),
        3 => String::from_utf8_lossy(body).into_owned(),
        _ => body.iter().map(|&b| b as char).collect(),
    };
    text.split('\0').next().unwrap_or("").trim().to_string()
}

fn decode_utf16(bytes: &[u8], le: bool) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| {
            if le {
                u16::from_le_bytes([c[0], c[1]])
            } else {
                u16::from_be_bytes([c[0], c[1]])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

/// Parse ID3v2.3 / ID3v2.4 tags.
pub fn parse_id3v2(data: &[u8]) -> Option<Metadata> {
    if !data.starts_with(b"ID3") || data.len() < 10 {
        return None;
    }
    let major = data[3];
    if major != 3 && major != 4 {
        return None;
    }
    let tag_size = ((data[6] as usize & 0x7F) << 21)
        | ((data[7] as usize & 0x7F) << 14)
        | ((data[8] as usize & 0x7F) << 7)
        | (data[9] as usize & 0x7F);
    let end = (10 + tag_size).min(data.len());
    let mut meta = Metadata::new("Audio");
    let mut pos = 10usize;
    while pos + 10 <= end {
        let id = &data[pos..pos + 4];
        if id[0] == 0 {
            break; // padding
        }
        let size = if major == 4 {
            ((data[pos + 4] as usize & 0x7F) << 21)
                | ((data[pos + 5] as usize & 0x7F) << 14)
                | ((data[pos + 6] as usize & 0x7F) << 7)
                | (data[pos + 7] as usize & 0x7F)
        } else {
            u32::from_be_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                as usize
        };
        let body = match data.get(pos + 10..pos + 10 + size) {
            Some(b) => b,
            None => break,
        };
        let label = match id {
            b"TIT2" => Some("Title"),
            b"TPE1" => Some("Artist"),
            b"TALB" => Some("Album"),
            b"TYER" | b"TDRC" => Some("Year"),
            b"TRCK" => Some("Track"),
            b"TCON" => Some("Genre"),
            b"TCOM" => Some("Composer"),
            _ => None,
        };
        if let Some(label) = label {
            meta.push(label, decode_id3_text(body));
        }
        pos += 10 + size;
    }
    Some(meta)
}

/// Parse FLAC metadata blocks, returning Vorbis-comment fields.
pub fn parse_flac(data: &[u8]) -> Option<Metadata> {
    if !data.starts_with(b"fLaC") {
        return None;
    }
    let mut meta = Metadata::new("FLAC audio");
    let mut pos = 4usize;
    loop {
        let header = *data.get(pos)?;
        let last = header & 0x80 != 0;
        let block_type = header & 0x7F;
        let len = ((data.get(pos + 1).copied()? as usize) << 16)
            | ((data.get(pos + 2).copied()? as usize) << 8)
            | (data.get(pos + 3).copied()? as usize);
        let body = data.get(pos + 4..pos + 4 + len)?;
        if block_type == 0 && body.len() >= 18 {
            // STREAMINFO: sample rate 20 bits, channels 3, bps 5, total 36.
            let rate =
                ((body[10] as u32) << 12) | ((body[11] as u32) << 4) | ((body[12] as u32) >> 4);
            let channels = ((body[12] >> 1) & 0x7) + 1;
            if rate > 0 {
                meta.push("Sample rate", format!("{rate} Hz"));
                meta.push("Channels", channels.to_string());
            }
        }
        if block_type == 4 {
            parse_vorbis_comment(body, &mut meta);
        }
        pos += 4 + len;
        if last {
            break;
        }
    }
    Some(meta)
}

fn parse_vorbis_comment(body: &[u8], meta: &mut Metadata) {
    let le32 = |b: &[u8], off: usize| -> Option<usize> {
        let s = b.get(off..off + 4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
    };
    let Some(vendor_len) = le32(body, 0) else {
        return;
    };
    let mut pos = 4 + vendor_len;
    let Some(count) = le32(body, pos) else { return };
    pos += 4;
    for _ in 0..count {
        let Some(len) = le32(body, pos) else { return };
        pos += 4;
        let Some(entry) = body.get(pos..pos + len) else {
            return;
        };
        pos += len;
        let entry = String::from_utf8_lossy(entry);
        if let Some((key, value)) = entry.split_once('=') {
            let label = match key.to_ascii_uppercase().as_str() {
                "TITLE" => "Title",
                "ARTIST" => "Artist",
                "ALBUM" => "Album",
                "DATE" => "Year",
                "TRACKNUMBER" => "Track",
                "GENRE" => "Genre",
                "COMPOSER" => "Composer",
                _ => continue,
            };
            meta.push(label, value.to_string());
        }
    }
}

// ---------------------------------------------------------------------------
// PDF info dictionary
// ---------------------------------------------------------------------------

/// Parse PDF basics: version, info-dict strings, approximate page count.
/// Works on the leading bytes; the info dict usually sits in the trailer at
/// the end, so callers may pass the whole file for small PDFs.
pub fn parse_pdf(data: &[u8]) -> Metadata {
    let mut meta = Metadata::new("PDF document");
    if let Some(line_end) = data.iter().position(|&b| b == b'\n') {
        let header = String::from_utf8_lossy(&data[..line_end.min(32)]);
        if let Some(v) = header.trim().strip_prefix("%PDF-") {
            meta.push("PDF version", v.to_string());
        }
    }
    for (key, label) in [
        ("/Title", "Title"),
        ("/Author", "Author"),
        ("/Creator", "Creator"),
        ("/Producer", "Producer"),
        ("/CreationDate", "Created"),
        ("/ModDate", "Modified"),
    ] {
        if let Some(v) = pdf_string_value(data, key) {
            meta.push(label, v);
        }
    }
    let pages = count_occurrences(data, b"/Type /Page") + count_occurrences(data, b"/Type/Page")
        - count_occurrences(data, b"/Type /Pages")
        - count_occurrences(data, b"/Type/Pages");
    if pages > 0 {
        meta.push("Pages", pages.to_string());
    }
    meta
}

fn count_occurrences(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

fn pdf_string_value(data: &[u8], key: &str) -> Option<String> {
    let key = key.as_bytes();
    let mut from = 0;
    while let Some(rel) = find_subslice(&data[from..], key) {
        let mut i = from + rel + key.len();
        // Key must not continue as a longer name (e.g. /TitleX).
        if data
            .get(i)
            .map(|b| b.is_ascii_alphanumeric())
            .unwrap_or(false)
        {
            from = i;
            continue;
        }
        while data
            .get(i)
            .map(|b| b.is_ascii_whitespace())
            .unwrap_or(false)
        {
            i += 1;
        }
        match data.get(i) {
            Some(b'(') => {
                // Literal string with escapes and balanced parens.
                let mut depth = 1i32;
                let mut out = Vec::new();
                i += 1;
                while i < data.len() && depth > 0 {
                    match data[i] {
                        b'\\' => {
                            i += 1;
                            match data.get(i) {
                                Some(b'n') => out.push(b'\n'),
                                Some(b'r') => out.push(b'\r'),
                                Some(b't') => out.push(b'\t'),
                                Some(&c) => out.push(c),
                                None => break,
                            }
                        }
                        b'(' => {
                            depth += 1;
                            out.push(b'(');
                        }
                        b')' => {
                            depth -= 1;
                            if depth > 0 {
                                out.push(b')');
                            }
                        }
                        c => out.push(c),
                    }
                    i += 1;
                }
                return Some(decode_pdf_text(&out));
            }
            Some(b'<') if data.get(i + 1) != Some(&b'<') => {
                let start = i + 1;
                let end = data[start..].iter().position(|&b| b == b'>')? + start;
                let hex: Vec<u8> = data[start..end]
                    .iter()
                    .copied()
                    .filter(|b| !b.is_ascii_whitespace())
                    .collect();
                let mut bytes = Vec::new();
                for pair in hex.chunks(2) {
                    let s = std::str::from_utf8(pair).ok()?;
                    let padded;
                    let s = if s.len() == 1 {
                        padded = format!("{s}0");
                        &padded
                    } else {
                        s
                    };
                    bytes.push(u8::from_str_radix(s, 16).ok()?);
                }
                return Some(decode_pdf_text(&bytes));
            }
            _ => {
                from = i;
                continue;
            }
        }
    }
    None
}

fn decode_pdf_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        decode_utf16(&bytes[2..], false)
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        decode_utf16(&bytes[2..], true)
    } else {
        // PDFDocEncoding ≈ Latin-1 for the common range.
        bytes.iter().map(|&b| b as char).collect()
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ---------------------------------------------------------------------------
// Text + hex preview
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Latin1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextPreview {
    pub encoding: TextEncoding,
    pub lines: Vec<String>,
    /// True when the file has more lines than returned.
    pub truncated: bool,
}

/// Detect encoding: BOM first, then NUL-byte pattern, then UTF-8 validity.
pub fn detect_encoding(data: &[u8]) -> TextEncoding {
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return TextEncoding::Utf8;
    }
    if data.starts_with(&[0xFF, 0xFE]) {
        return TextEncoding::Utf16Le;
    }
    if data.starts_with(&[0xFE, 0xFF]) {
        return TextEncoding::Utf16Be;
    }
    let sample = &data[..data.len().min(1024)];
    let even_nuls = sample.iter().step_by(2).filter(|&&b| b == 0).count();
    let odd_nuls = sample
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|&&b| b == 0)
        .count();
    let pairs = (sample.len() / 2).max(1);
    if odd_nuls * 4 > pairs && even_nuls == 0 {
        return TextEncoding::Utf16Le;
    }
    if even_nuls * 4 > pairs && odd_nuls == 0 {
        return TextEncoding::Utf16Be;
    }
    if std::str::from_utf8(sample).is_ok() || data.len() > sample.len() && is_mostly_utf8(sample) {
        TextEncoding::Utf8
    } else {
        TextEncoding::Latin1
    }
}

fn is_mostly_utf8(sample: &[u8]) -> bool {
    // A truncated multi-byte sequence at the sample edge shouldn't flip us.
    match std::str::from_utf8(sample) {
        Ok(_) => true,
        Err(e) => e.valid_up_to() + 4 >= sample.len(),
    }
}

pub fn decode_text(data: &[u8], encoding: TextEncoding) -> String {
    match encoding {
        TextEncoding::Utf8 => {
            let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
            String::from_utf8_lossy(data).into_owned()
        }
        TextEncoding::Utf16Le => {
            decode_utf16(data.strip_prefix(&[0xFF, 0xFE]).unwrap_or(data), true)
        }
        TextEncoding::Utf16Be => {
            decode_utf16(data.strip_prefix(&[0xFE, 0xFF]).unwrap_or(data), false)
        }
        TextEncoding::Latin1 => data.iter().map(|&b| b as char).collect(),
    }
}

/// First `max_lines` lines of a text file's leading bytes.
pub fn preview_text(data: &[u8], max_lines: usize) -> TextPreview {
    let encoding = detect_encoding(data);
    let text = decode_text(data, encoding);
    let mut lines: Vec<String> = text
        .lines()
        .take(max_lines)
        .map(|l| l.to_string())
        .collect();
    let truncated = text.lines().count() > max_lines;
    if lines.is_empty() && !text.is_empty() {
        lines.push(text);
    }
    TextPreview {
        encoding,
        lines,
        truncated,
    }
}

pub fn preview_text_file(path: &Path, max_lines: usize) -> Option<TextPreview> {
    let data = read_head(path, 256 * 1024)?;
    Some(preview_text(&data, max_lines))
}

/// Classic hex dump: offset, 16 hex bytes, ASCII gutter. `max_bytes` caps output.
pub fn preview_hex(data: &[u8], max_bytes: usize) -> String {
    let data = &data[..data.len().min(max_bytes)];
    let mut out = String::new();
    for (i, chunk) in data.chunks(16).enumerate() {
        out.push_str(&format!("{:08x}  ", i * 16));
        for j in 0..16 {
            if j == 8 {
                out.push(' ');
            }
            match chunk.get(j) {
                Some(b) => out.push_str(&format!("{b:02x} ")),
                None => out.push_str("   "),
            }
        }
        out.push_str(" |");
        for &b in chunk {
            out.push(if (0x20..0x7F).contains(&b) {
                b as char
            } else {
                '.'
            });
        }
        out.push_str("|\n");
    }
    out
}

// ---------------------------------------------------------------------------
// Preview handlers: one dispatch table for the preview pane, quick look,
// properties details, and any future shell preview surface.
//
// Dispatch is magic-first, extension-second: a renamed file still gets the
// handler its bytes deserve, and an unknown binary never falls into the
// text handler just because it is called `.txt`. Every handler is bounded
// (input caps in `preview_document_file`, line caps here) and defensive:
// hostile/truncated input yields partial fields, never a panic, and never
// executes, decompresses beyond the archive listers' own caps, or follows
// external references (Office/EPUB XML is read as inert text).
// ---------------------------------------------------------------------------

/// Which preview handler claimed a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewHandlerKind {
    Image,
    Pdf,
    Audio,
    Video,
    Archive,
    /// ZIP-container documents: OOXML (docx/xlsx/pptx) and EPUB.
    Office,
    /// CSV/TSV tabular text.
    Table,
    /// JSON / XML / HTML structured text.
    Structured,
    Markdown,
    Text,
    Binary,
}

impl PreviewHandlerKind {
    pub fn id(self) -> &'static str {
        match self {
            PreviewHandlerKind::Image => "image",
            PreviewHandlerKind::Pdf => "pdf",
            PreviewHandlerKind::Audio => "audio",
            PreviewHandlerKind::Video => "video",
            PreviewHandlerKind::Archive => "archive",
            PreviewHandlerKind::Office => "office",
            PreviewHandlerKind::Table => "table",
            PreviewHandlerKind::Structured => "structured",
            PreviewHandlerKind::Markdown => "markdown",
            PreviewHandlerKind::Text => "text",
            PreviewHandlerKind::Binary => "binary",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            PreviewHandlerKind::Image => "Image",
            PreviewHandlerKind::Pdf => "PDF document",
            PreviewHandlerKind::Audio => "Audio",
            PreviewHandlerKind::Video => "Video",
            PreviewHandlerKind::Archive => "Archive",
            PreviewHandlerKind::Office => "Office document",
            PreviewHandlerKind::Table => "Table",
            PreviewHandlerKind::Structured => "Structured text",
            PreviewHandlerKind::Markdown => "Markdown",
            PreviewHandlerKind::Text => "Text",
            PreviewHandlerKind::Binary => "Binary data",
        }
    }
}

/// A handler's output: display lines plus ordered metadata fields.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewDocument {
    pub handler: PreviewHandlerKind,
    pub lines: Vec<String>,
    pub fields: Vec<(String, String)>,
    /// True when more content exists than `lines` shows.
    pub truncated: bool,
}

impl PreviewDocument {
    fn new(handler: PreviewHandlerKind) -> Self {
        Self {
            handler,
            lines: Vec::new(),
            fields: Vec::new(),
            truncated: false,
        }
    }
    fn field(&mut self, label: &str, value: impl Into<String>) {
        let value = value.into();
        let value = value.trim().trim_matches('\0').trim().to_string();
        if !value.is_empty() && !self.fields.iter().any(|(l, _)| l == label) {
            self.fields.push((label.to_string(), value));
        }
    }
    fn absorb(&mut self, meta: Metadata) {
        for (label, value) in meta.fields {
            self.field(&label, value);
        }
    }
    fn set_lines(&mut self, lines: Vec<String>, max_lines: usize) {
        self.truncated = lines.len() > max_lines;
        self.lines = lines.into_iter().take(max_lines).collect();
    }
}

fn extension_of(name: &str) -> String {
    name.rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_zip(data: &[u8]) -> bool {
    data.starts_with(b"PK\x03\x04")
        || data.starts_with(b"PK\x05\x06")
        || data.starts_with(b"PK\x07\x08")
}

fn looks_like_text(data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    let sample = &data[..data.len().min(4096)];
    if sample.contains(&0) {
        // UTF-16 text is full of NULs; let the encoding detector judge,
        // then verify the decoded text is plausible (a binary blob can
        // trip the NUL-pattern heuristic, e.g. [0,1,2,3,0,9]).
        let encoding = detect_encoding(sample);
        if !matches!(encoding, TextEncoding::Utf16Le | TextEncoding::Utf16Be) {
            return false;
        }
        let decoded = decode_text(sample, encoding);
        let total = decoded.chars().count().max(1);
        let control = decoded
            .chars()
            .filter(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            .count();
        return control * 32 <= total;
    }
    let control = sample
        .iter()
        .filter(|&&b| b < 0x09 || (0x0E..0x20).contains(&b) && b != 0x1B)
        .count();
    control * 32 <= sample.len()
}

/// Pick the preview handler for `name` + leading `data` (magic first).
pub fn preview_handler_for(name: &str, data: &[u8]) -> PreviewHandlerKind {
    use PreviewHandlerKind as H;
    let ext = extension_of(name);
    // Magic bytes win over the name.
    if data.starts_with(&[0xFF, 0xD8])
        || data.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10])
        || data.starts_with(b"GIF87a")
        || data.starts_with(b"GIF89a")
        || data.starts_with(b"BM")
        || (data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP")
        || (data.len() >= 2 && data[0] == b'P' && (b'1'..=b'6').contains(&data[1]))
    {
        return H::Image;
    }
    if data.starts_with(b"%PDF-") {
        return H::Pdf;
    }
    if data.starts_with(b"ID3")
        || data.starts_with(b"fLaC")
        || (data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WAVE")
        || data.starts_with(b"OggS")
    {
        return H::Audio;
    }
    if data.len() >= 12 && &data[4..8] == b"ftyp" {
        return H::Video;
    }
    if is_zip(data) {
        return match ext.as_str() {
            "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "epub" => H::Office,
            _ => H::Archive,
        };
    }
    if crate::archive::detect_format(data).is_some() {
        return H::Archive;
    }
    // Extension dispatch, but only when the bytes do not contradict it:
    // a binary blob named .csv is binary, not a table.
    let textual = looks_like_text(data);
    match ext.as_str() {
        "csv" | "tsv" if textual => return H::Table,
        "json" | "jsonl" | "xml" | "html" | "htm" | "svg" if textual => return H::Structured,
        "md" | "markdown" if textual => return H::Markdown,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => return H::Audio,
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "m4v" => return H::Video,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ppm" | "pgm" | "pnm" | "tif"
        | "tiff" | "avif" | "heic" | "ico" => return H::Image,
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" => return H::Archive,
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "epub" => return H::Office,
        _ => {}
    }
    if textual {
        H::Text
    } else {
        H::Binary
    }
}

/// Run the handler for `name` over `data` (already size-capped by the
/// caller for archives; see `preview_document_file`).
pub fn preview_document(name: &str, data: &[u8], max_lines: usize) -> PreviewDocument {
    use PreviewHandlerKind as H;
    let max_lines = max_lines.max(1);
    let handler = preview_handler_for(name, data);
    let mut doc = PreviewDocument::new(handler);
    match handler {
        H::Image => {
            if let Some(meta) = image_metadata(data) {
                doc.absorb(meta);
            }
            if let Some(meta) = metadata_from_bytes(data) {
                doc.absorb(meta);
            }
        }
        H::Pdf => doc.absorb(parse_pdf(data)),
        H::Audio => {
            if let Some(meta) = metadata_from_bytes(data).or_else(|| wav_metadata(data)) {
                doc.absorb(meta);
            }
        }
        H::Video => {
            if let Some(meta) = mp4_metadata(data) {
                doc.absorb(meta);
            }
        }
        H::Archive => archive_preview(data, max_lines, &mut doc),
        H::Office => office_preview(name, data, max_lines, &mut doc),
        H::Table => table_preview(name, data, max_lines, &mut doc),
        H::Structured => structured_preview(name, data, max_lines, &mut doc),
        H::Markdown => {
            let tp = preview_text(data, max_lines.saturating_mul(4));
            let headings: Vec<String> = tp
                .lines
                .iter()
                .filter(|l| l.trim_start().starts_with('#'))
                .cloned()
                .collect();
            if !headings.is_empty() {
                doc.field("Headings", headings.len().to_string());
            }
            doc.set_lines(tp.lines, max_lines);
            doc.truncated |= tp.truncated;
        }
        H::Text => {
            let tp = preview_text(data, max_lines);
            doc.field(
                "Encoding",
                match tp.encoding {
                    TextEncoding::Utf8 => "UTF-8",
                    TextEncoding::Utf16Le => "UTF-16 LE",
                    TextEncoding::Utf16Be => "UTF-16 BE",
                    TextEncoding::Latin1 => "Latin-1",
                },
            );
            doc.set_lines(
                tp.lines
                    .into_iter()
                    .map(|l| l.replace('\t', "    "))
                    .collect(),
                max_lines,
            );
            doc.truncated = tp.truncated;
        }
        H::Binary => {
            let dump = preview_hex(data, max_lines.saturating_mul(16));
            doc.truncated = data.len() > max_lines.saturating_mul(16);
            doc.lines = dump.lines().map(str::to_string).collect();
        }
    }
    doc
}

/// Preview a file from disk with per-handler read caps: text/structured
/// 256 KiB, metadata 4 MiB, archives/office 64 MiB (their listers need
/// the container; anything larger gets an honest size note, not a
/// whole-file read into the UI worker).
pub fn preview_document_file(path: &Path, max_lines: usize) -> Option<PreviewDocument> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let head = read_head(path, 8192)?;
    let handler = preview_handler_for(&name, &head);
    let cap: usize = match handler {
        PreviewHandlerKind::Archive | PreviewHandlerKind::Office => 64 * 1024 * 1024,
        PreviewHandlerKind::Table
        | PreviewHandlerKind::Structured
        | PreviewHandlerKind::Markdown
        | PreviewHandlerKind::Text
        | PreviewHandlerKind::Binary => 256 * 1024,
        _ => 4 * 1024 * 1024,
    };
    if matches!(
        handler,
        PreviewHandlerKind::Archive | PreviewHandlerKind::Office
    ) && size > cap as u64
    {
        let mut doc = PreviewDocument::new(handler);
        doc.lines = vec![format!(
            "Archive is {} bytes; listing is capped at {} bytes.",
            size, cap
        )];
        doc.truncated = true;
        return Some(doc);
    }
    let data = read_head(path, cap)?;
    let mut doc = preview_document(&name, &data, max_lines);
    if size > data.len() as u64
        && matches!(
            handler,
            PreviewHandlerKind::Table
                | PreviewHandlerKind::Structured
                | PreviewHandlerKind::Markdown
                | PreviewHandlerKind::Text
                | PreviewHandlerKind::Binary
        )
    {
        doc.truncated = true;
    }
    Some(doc)
}

fn archive_preview(data: &[u8], max_lines: usize, doc: &mut PreviewDocument) {
    match crate::archive::list_archive(data) {
        Ok(entries) => {
            let total: u64 = entries.iter().map(|e| e.size).sum();
            doc.field("Entries", entries.len().to_string());
            doc.field("Uncompressed size", format!("{total} bytes"));
            let lines = entries
                .iter()
                .map(|e| {
                    if e.is_dir {
                        format!("{}/", e.name.trim_end_matches('/'))
                    } else {
                        format!("{}  ({} bytes)", e.name, e.size)
                    }
                })
                .collect();
            doc.set_lines(lines, max_lines);
        }
        Err(e) => {
            doc.lines = vec![format!("Cannot list archive: {e}")];
        }
    }
}

/// Extract inert text between `<prefix:tag ...>` and `</prefix:tag>`
/// (namespace-agnostic local-name match), XML-unescaped.
fn xml_tag_text(xml: &str, local: &str) -> Option<String> {
    let bytes = xml.as_bytes();
    let mut search = 0usize;
    while let Some(rel) = xml[search..].find('<') {
        let lt = search + rel;
        let rest = &xml[lt + 1..];
        if rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('!') {
            search = lt + 1;
            continue;
        }
        let name_end = rest
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        let tag = &rest[..name_end];
        if tag.rsplit(':').next().unwrap_or(tag) != local {
            search = lt + 1;
            continue;
        }
        let gt = rest.find('>')?;
        if rest[..gt].trim_end().ends_with('/') {
            return None; // self-closing: present but empty
        }
        let inner_start = lt + 1 + gt + 1;
        // Find the matching close tag by local name.
        let mut pos = inner_start;
        while let Some(rel) = xml[pos..].find("</") {
            let close = pos + rel;
            let crest = &xml[close + 2..];
            let cend = crest
                .find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(crest.len());
            let ctag = &crest[..cend];
            if ctag.rsplit(':').next().unwrap_or(ctag) == local {
                let inner = &xml[inner_start..close];
                // Strip any nested markup, keep text.
                let mut text = String::new();
                let mut in_tag = false;
                for ch in inner.chars() {
                    match ch {
                        '<' => in_tag = true,
                        '>' => in_tag = false,
                        _ if !in_tag => text.push(ch),
                        _ => {}
                    }
                }
                let _ = bytes;
                return Some(crate::net::xml_unescape(text.trim()));
            }
            pos = close + 2;
        }
        return None;
    }
    None
}

fn office_preview(name: &str, data: &[u8], max_lines: usize, doc: &mut PreviewDocument) {
    let ext = extension_of(name);
    doc.field(
        "Doc type",
        match ext.as_str() {
            "docx" => "Word document",
            "xlsx" => "Excel workbook",
            "pptx" => "PowerPoint presentation",
            "odt" => "OpenDocument text",
            "ods" => "OpenDocument spreadsheet",
            "odp" => "OpenDocument presentation",
            "epub" => "EPUB book",
            _ => "Office document",
        },
    );
    let Ok(entries) = crate::archive::list_zip(data) else {
        doc.lines = vec!["Cannot list document container.".to_string()];
        return;
    };
    doc.field("Entries", entries.len().to_string());
    // Core properties (OOXML docProps, ODF meta.xml, EPUB OPF) are inert
    // XML: read title/creator/etc. as text, never resolve references.
    let read_entry = |want: &dyn Fn(&str) -> bool| -> Option<String> {
        let entry = entries.iter().find(|e| want(&e.name))?;
        if entry.uncompressed_size > 1024 * 1024 {
            return None;
        }
        let bytes = crate::archive::read_zip_entry(data, entry).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    if let Some(core) = read_entry(&|n| n == "docProps/core.xml" || n == "meta.xml") {
        for (tag, label) in [
            ("title", "Title"),
            ("creator", "Author"),
            ("lastModifiedBy", "Last modified by"),
            ("subject", "Subject"),
            ("keywords", "Keywords"),
            ("created", "Created"),
            ("modified", "Modified"),
            ("date", "Date"),
            ("language", "Language"),
        ] {
            if let Some(v) = xml_tag_text(&core, tag) {
                doc.field(label, v);
            }
        }
    }
    if let Some(app) = read_entry(&|n| n == "docProps/app.xml") {
        for (tag, label) in [
            ("Pages", "Pages"),
            ("Words", "Words"),
            ("Paragraphs", "Paragraphs"),
            ("Slides", "Slides"),
            ("Company", "Company"),
            ("Application", "Application"),
        ] {
            if let Some(v) = xml_tag_text(&app, tag) {
                doc.field(label, v);
            }
        }
    }
    if ext == "epub" {
        if let Some(opf) = read_entry(&|n| n.to_ascii_lowercase().ends_with(".opf")) {
            for (tag, label) in [
                ("title", "Title"),
                ("creator", "Author"),
                ("language", "Language"),
                ("publisher", "Publisher"),
                ("date", "Date"),
                ("description", "Description"),
            ] {
                if let Some(v) = xml_tag_text(&opf, tag) {
                    doc.field(label, v);
                }
            }
        }
    }
    // Sheet / slide / chapter inventory as the visible lines.
    let inventory: Vec<String> = entries
        .iter()
        .filter(|e| {
            let n = e.name.to_ascii_lowercase();
            (n.starts_with("xl/worksheets/sheet")
                || n.starts_with("ppt/slides/slide")
                || n.ends_with(".xhtml")
                || n.ends_with(".html"))
                && !e.is_dir
        })
        .map(|e| e.name.clone())
        .collect();
    if inventory.is_empty() {
        let lines = entries
            .iter()
            .map(|e| format!("{}  ({} bytes)", e.name, e.uncompressed_size))
            .collect();
        doc.set_lines(lines, max_lines);
    } else {
        doc.set_lines(inventory, max_lines);
    }
}

/// Split one CSV/TSV record honoring double-quoted fields (`""` = quote).
fn split_delimited(line: &str, delim: char) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            quoted = true;
        } else if c == delim {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    fields.push(cur);
    fields
}

fn table_preview(name: &str, data: &[u8], max_lines: usize, doc: &mut PreviewDocument) {
    let delim = if extension_of(name) == "tsv" {
        '\t'
    } else {
        ','
    };
    let tp = preview_text(data, max_lines.saturating_add(1));
    let rows: Vec<Vec<String>> = tp
        .lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| split_delimited(l, delim))
        .collect();
    if let Some(header) = rows.first() {
        doc.field("Columns", header.len().to_string());
        doc.field("Header", header.join(", "));
    }
    doc.field("Rows shown", rows.len().saturating_sub(1).to_string());
    let lines = rows.iter().map(|r| r.join("  |  ")).collect();
    doc.set_lines(lines, max_lines);
    doc.truncated |= tp.truncated;
}

fn structured_preview(name: &str, data: &[u8], max_lines: usize, doc: &mut PreviewDocument) {
    let ext = extension_of(name);
    let text = decode_text(data, detect_encoding(data));
    let lines: Vec<String> = if ext == "json" || ext == "jsonl" {
        pretty_json(&text)
    } else {
        pretty_xml(&text)
    };
    doc.field(
        "Format",
        match ext.as_str() {
            "json" => "JSON",
            "jsonl" => "JSON Lines",
            "xml" => "XML",
            "svg" => "SVG",
            _ => "HTML",
        },
    );
    doc.set_lines(lines, max_lines);
}

/// Indent JSON by structure (string-aware); invalid JSON degrades to
/// plain lines rather than an error — this is a preview, not a parser.
fn pretty_json(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut indent = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let push = |lines: &mut Vec<String>, cur: &mut String, indent: usize| {
        let trimmed = cur.trim();
        if !trimmed.is_empty() {
            lines.push(format!("{}{}", "  ".repeat(indent), trimmed));
        }
        cur.clear();
    };
    for c in text.chars() {
        if in_string {
            cur.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                cur.push(c);
            }
            '{' | '[' => {
                cur.push(c);
                push(&mut lines, &mut cur, indent);
                indent += 1;
            }
            '}' | ']' => {
                push(&mut lines, &mut cur, indent);
                indent = indent.saturating_sub(1);
                cur.push(c);
            }
            ',' => {
                cur.push(c);
                push(&mut lines, &mut cur, indent);
            }
            ':' => {
                cur.push_str(": ");
            }
            ' ' | '\t' if cur.ends_with(": ") => {}
            '\n' => push(&mut lines, &mut cur, indent),
            _ => cur.push(c),
        }
        if lines.len() > 4096 {
            break;
        }
    }
    push(&mut lines, &mut cur, indent);
    if lines.is_empty() {
        text.lines().map(str::to_string).collect()
    } else {
        lines
    }
}

/// One tag per line, indented by nesting depth (best-effort).
fn pretty_xml(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut depth = 0usize;
    let mut rest = text;
    while !rest.is_empty() && lines.len() <= 4096 {
        if let Some(stripped) = rest.strip_prefix('<') {
            let Some(gt) = stripped.find('>') else { break };
            let tag = &stripped[..gt + 1];
            let closing = tag.starts_with('/');
            let self_closing = tag.trim_end().ends_with("/>");
            if closing {
                depth = depth.saturating_sub(1);
            }
            lines.push(format!("{}<{}", "  ".repeat(depth), tag));
            if !closing && !self_closing && !tag.starts_with('!') && !tag.starts_with('?') {
                depth += 1;
            }
            rest = &stripped[gt + 1..];
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let chunk = rest[..end].trim();
            if !chunk.is_empty() {
                lines.push(format!("{}{}", "  ".repeat(depth), chunk));
            }
            rest = &rest[end..];
        }
    }
    if lines.is_empty() {
        text.lines().map(str::to_string).collect()
    } else {
        lines
    }
}

/// Dimensions/format for raster images without decoding pixels.
pub fn image_metadata(data: &[u8]) -> Option<Metadata> {
    let mut meta = Metadata::new("Image");
    let (format, width, height) = if data.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10])
        && data.len() >= 24
        && &data[12..16] == b"IHDR"
    {
        (
            "PNG image",
            u32::from_be_bytes(data[16..20].try_into().ok()?),
            u32::from_be_bytes(data[20..24].try_into().ok()?),
        )
    } else if (data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) && data.len() >= 10 {
        (
            "GIF image",
            u16::from_le_bytes(data[6..8].try_into().ok()?) as u32,
            u16::from_le_bytes(data[8..10].try_into().ok()?) as u32,
        )
    } else if data.starts_with(b"BM") && data.len() >= 26 {
        let w = i32::from_le_bytes(data[18..22].try_into().ok()?);
        let h = i32::from_le_bytes(data[22..26].try_into().ok()?);
        ("BMP image", w.unsigned_abs(), h.unsigned_abs())
    } else if data.len() >= 30 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        // VP8X carries canvas size-1 as 24-bit LE at offsets 24/27.
        if &data[12..16] == b"VP8X" {
            let w = 1 + (data[24] as u32 | (data[25] as u32) << 8 | (data[26] as u32) << 16);
            let h = 1 + (data[27] as u32 | (data[28] as u32) << 8 | (data[29] as u32) << 16);
            ("WebP image", w, h)
        } else {
            ("WebP image", 0, 0)
        }
    } else if data.starts_with(&[0xFF, 0xD8]) {
        let (w, h) = jpeg_dimensions(data)?;
        ("JPEG image", w, h)
    } else if data.len() >= 2 && data[0] == b'P' && (b'1'..=b'6').contains(&data[1]) {
        let text = String::from_utf8_lossy(&data[..data.len().min(256)]);
        let mut nums = text
            .split_whitespace()
            .skip(1)
            .filter_map(|t| t.parse::<u32>().ok());
        ("Netpbm image", nums.next()?, nums.next()?)
    } else {
        return None;
    };
    meta.kind = format;
    if width > 0 && height > 0 {
        meta.push("Dimensions", format!("{width} × {height} px"));
    }
    Some(meta)
}

fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 2usize;
    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            return None;
        }
        let marker = data[pos + 1];
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        if len < 2 || pos + 2 + len > data.len() {
            return None;
        }
        // SOF0/SOF1/SOF2 carry height/width after precision byte.
        if matches!(marker, 0xC0 | 0xC1 | 0xC2) && len >= 7 {
            let h = u16::from_be_bytes([data[pos + 5], data[pos + 6]]) as u32;
            let w = u16::from_be_bytes([data[pos + 7], data[pos + 8]]) as u32;
            return Some((w, h));
        }
        pos += 2 + len;
    }
    None
}

/// WAV (RIFF) fmt/data chunk summary.
pub fn wav_metadata(data: &[u8]) -> Option<Metadata> {
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }
    let mut meta = Metadata::new("WAV audio");
    let mut pos = 12usize;
    let mut byte_rate = 0u32;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let len = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = data.get(pos + 8..pos + 8 + len.min(data.len().saturating_sub(pos + 8)))?;
        if id == b"fmt " && body.len() >= 16 {
            let channels = u16::from_le_bytes(body[2..4].try_into().ok()?);
            let rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
            byte_rate = u32::from_le_bytes(body[8..12].try_into().ok()?);
            let bits = u16::from_le_bytes(body[14..16].try_into().ok()?);
            meta.push("Channels", channels.to_string());
            meta.push("Sample rate", format!("{rate} Hz"));
            if bits > 0 {
                meta.push("Bit depth", format!("{bits} bit"));
            }
        }
        if id == b"data" && byte_rate > 0 {
            let secs = len as f64 / byte_rate as f64;
            meta.push("Duration", format!("{secs:.1} s"));
        }
        pos += 8 + len + (len % 2);
    }
    Some(meta)
}

/// MP4/MOV (ISO-BMFF) brand, duration, and track dimensions from boxes.
pub fn mp4_metadata(data: &[u8]) -> Option<Metadata> {
    if data.len() < 12 || &data[4..8] != b"ftyp" {
        return None;
    }
    let mut meta = Metadata::new("Video");
    let brand = String::from_utf8_lossy(&data[8..12]).trim().to_string();
    meta.push("Brand", brand);
    fn boxes(data: &[u8], start: usize, end: usize, depth: usize, meta: &mut Metadata) {
        if depth > 4 {
            return;
        }
        let mut pos = start;
        while pos + 8 <= end.min(data.len()) {
            let size32 = u32::from_be_bytes(match data[pos..pos + 4].try_into() {
                Ok(b) => b,
                Err(_) => return,
            }) as usize;
            let kind = &data[pos + 4..pos + 8];
            let (header, size) = if size32 == 1 && pos + 16 <= data.len() {
                let large = u64::from_be_bytes(match data[pos + 8..pos + 16].try_into() {
                    Ok(b) => b,
                    Err(_) => return,
                });
                (16usize, large as usize)
            } else if size32 == 0 {
                (8usize, end - pos)
            } else {
                (8usize, size32)
            };
            if size < header || pos + size > data.len() && kind != b"mdat" {
                // Truncated final box (common in a head-only read): stop.
                if pos + header > data.len() {
                    return;
                }
            }
            let body_start = pos + header;
            let body_end = (pos + size).min(data.len());
            match kind {
                b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                    boxes(data, body_start, body_end, depth + 1, meta)
                }
                b"mvhd" if body_end - body_start >= 20 => {
                    let version = data[body_start];
                    let (timescale, duration) = if version == 1 && body_end - body_start >= 32 {
                        (
                            u32::from_be_bytes(
                                data[body_start + 20..body_start + 24].try_into().unwrap(),
                            ),
                            u64::from_be_bytes(
                                data[body_start + 24..body_start + 32].try_into().unwrap(),
                            ),
                        )
                    } else {
                        (
                            u32::from_be_bytes(
                                data[body_start + 12..body_start + 16].try_into().unwrap(),
                            ),
                            u32::from_be_bytes(
                                data[body_start + 16..body_start + 20].try_into().unwrap(),
                            ) as u64,
                        )
                    };
                    if timescale > 0 {
                        meta.push(
                            "Duration",
                            format!("{:.1} s", duration as f64 / timescale as f64),
                        );
                    }
                }
                b"tkhd" if body_end - body_start >= 8 => {
                    // Width/height are the last 8 bytes, 16.16 fixed point.
                    let w =
                        u32::from_be_bytes(data[body_end - 8..body_end - 4].try_into().unwrap())
                            >> 16;
                    let h =
                        u32::from_be_bytes(data[body_end - 4..body_end].try_into().unwrap()) >> 16;
                    if w > 0 && h > 0 {
                        meta.push("Dimensions", format!("{w} × {h} px"));
                    }
                }
                _ => {}
            }
            if size == 0 {
                return;
            }
            pos += size;
        }
    }
    boxes(data, 0, data.len(), 0, &mut meta);
    Some(meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal JPEG with an EXIF APP1 segment (little-endian TIFF).
    fn exif_jpeg() -> Vec<u8> {
        // TIFF layout: header(8) IFD0, then strings, ExifIFD, GPS IFD, rationals.
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
                                                     // IFD0: 5 entries -> 2 + 5*12 + 4 = 66 bytes; ends at 74.
        let strings_at = 74usize;
        let make = b"Canon\0";
        let model = b"EOS R5\0";
        let dt = b"2026:12:13 00:30:00\0";
        let exif_ifd_at = strings_at + make.len() + model.len() + dt.len();
        // ExifIFD: 2 entries -> 30 bytes.
        let gps_ifd_at = exif_ifd_at + 30;
        // GPS IFD: 4 entries -> 54 bytes; rationals after.
        let lat_at = gps_ifd_at + 54;
        let lon_at = lat_at + 24;
        let entry = |t: &mut Vec<u8>, tag: u16, ty: u16, count: u32, value: [u8; 4]| {
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&ty.to_le_bytes());
            t.extend_from_slice(&count.to_le_bytes());
            t.extend_from_slice(&value);
        };
        tiff.extend_from_slice(&5u16.to_le_bytes());
        entry(
            &mut tiff,
            0x010F,
            2,
            make.len() as u32,
            (strings_at as u32).to_le_bytes(),
        );
        entry(
            &mut tiff,
            0x0110,
            2,
            model.len() as u32,
            ((strings_at + make.len()) as u32).to_le_bytes(),
        );
        entry(
            &mut tiff,
            0x0132,
            2,
            dt.len() as u32,
            ((strings_at + make.len() + model.len()) as u32).to_le_bytes(),
        );
        entry(&mut tiff, 0x8769, 4, 1, (exif_ifd_at as u32).to_le_bytes());
        entry(&mut tiff, 0x8825, 4, 1, (gps_ifd_at as u32).to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), strings_at);
        tiff.extend_from_slice(make);
        tiff.extend_from_slice(model);
        tiff.extend_from_slice(dt);
        assert_eq!(tiff.len(), exif_ifd_at);
        tiff.extend_from_slice(&2u16.to_le_bytes());
        let mut v = [0u8; 4];
        v[..2].copy_from_slice(&6000u16.to_le_bytes());
        entry(&mut tiff, 0xA002, 3, 1, v);
        v[..2].copy_from_slice(&4000u16.to_le_bytes());
        entry(&mut tiff, 0xA003, 3, 1, v);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), gps_ifd_at);
        tiff.extend_from_slice(&4u16.to_le_bytes());
        entry(&mut tiff, 1, 2, 2, [b'N', 0, 0, 0]);
        entry(&mut tiff, 2, 5, 3, (lat_at as u32).to_le_bytes());
        entry(&mut tiff, 3, 2, 2, [b'W', 0, 0, 0]);
        entry(&mut tiff, 4, 5, 3, (lon_at as u32).to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), lat_at);
        for (n, d) in [(41u32, 1u32), (24, 1), (3600, 100)] {
            tiff.extend_from_slice(&n.to_le_bytes());
            tiff.extend_from_slice(&d.to_le_bytes());
        }
        for (n, d) in [(75u32, 1u32), (39, 1), (0, 1)] {
            tiff.extend_from_slice(&n.to_le_bytes());
            tiff.extend_from_slice(&d.to_le_bytes());
        }
        let mut jpeg = vec![0xFF, 0xD8];
        let seg_len = (2 + 6 + tiff.len()) as u16;
        jpeg.extend_from_slice(&[0xFF, 0xE1]);
        jpeg.extend_from_slice(&seg_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn exif_make_model_gps() {
        let meta = parse_exif(&exif_jpeg()).expect("exif");
        assert_eq!(meta.get("Camera make"), Some("Canon"));
        assert_eq!(meta.get("Camera model"), Some("EOS R5"));
        assert_eq!(meta.get("Width"), Some("6000"));
        // 41 + 24/60 + 36/3600 = 41.41 ; -(75 + 39/60) = -75.65
        assert_eq!(meta.get("GPS"), Some("41.410000, -75.650000"));
        assert!(parse_exif(b"not a jpeg").is_none());
        assert!(parse_exif(&[0xFF, 0xD8, 0xFF, 0xD9]).is_none());
    }

    #[test]
    fn id3v24_tags() {
        let frame = |id: &[u8; 4], text: &str| {
            let mut f = Vec::new();
            f.extend_from_slice(id);
            let size = text.len() + 1;
            f.extend_from_slice(&[0, 0, 0, size as u8]); // synchsafe (small)
            f.extend_from_slice(&[0, 0]);
            f.push(3); // UTF-8
            f.extend_from_slice(text.as_bytes());
            f
        };
        let mut frames = frame(b"TIT2", "Blue in Green");
        frames.extend(frame(b"TPE1", "Miles Davis"));
        frames.extend(frame(b"TDRC", "1959"));
        let mut data = b"ID3".to_vec();
        data.extend_from_slice(&[4, 0, 0]);
        let n = frames.len();
        data.extend_from_slice(&[0, 0, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]);
        data.extend_from_slice(&frames);
        let meta = parse_id3v2(&data).expect("id3");
        assert_eq!(meta.get("Title"), Some("Blue in Green"));
        assert_eq!(meta.get("Artist"), Some("Miles Davis"));
        assert_eq!(meta.get("Year"), Some("1959"));
    }

    #[test]
    fn flac_vorbis_comment() {
        let mut comment = Vec::new();
        comment.extend_from_slice(&6u32.to_le_bytes());
        comment.extend_from_slice(b"vendor");
        let entries = ["TITLE=So What", "ARTIST=Miles Davis", "TRACKNUMBER=1"];
        comment.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for e in entries {
            comment.extend_from_slice(&(e.len() as u32).to_le_bytes());
            comment.extend_from_slice(e.as_bytes());
        }
        let mut data = b"fLaC".to_vec();
        // STREAMINFO block (not last), 34 bytes: 44100 Hz stereo.
        data.push(0x00);
        data.extend_from_slice(&[0, 0, 34]);
        let mut si = [0u8; 34];
        si[10] = (44100u32 >> 12) as u8;
        si[11] = (44100u32 >> 4) as u8;
        si[12] = (((44100u32 & 0xF) << 4) | (1 << 1)) as u8;
        data.extend_from_slice(&si);
        // Vorbis comment block (last).
        data.push(0x84);
        let len = comment.len();
        data.extend_from_slice(&[(len >> 16) as u8, (len >> 8) as u8, len as u8]);
        data.extend_from_slice(&comment);
        let meta = parse_flac(&data).expect("flac");
        assert_eq!(meta.get("Title"), Some("So What"));
        assert_eq!(meta.get("Artist"), Some("Miles Davis"));
        assert_eq!(meta.get("Sample rate"), Some("44100 Hz"));
        assert_eq!(meta.get("Channels"), Some("2"));
    }

    #[test]
    fn pdf_info_dict() {
        let pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog >> endobj\n\
            2 0 obj << /Type /Page >> endobj\n3 0 obj << /Type /Page >> endobj\n\
            << /Title (Annual \\(Report\\)) /Author <FEFF0042006F0062> /Producer (Crabby) >>\n%%EOF";
        let meta = parse_pdf(pdf);
        assert_eq!(meta.get("PDF version"), Some("1.7"));
        assert_eq!(meta.get("Title"), Some("Annual (Report)"));
        assert_eq!(meta.get("Author"), Some("Bob"));
        assert_eq!(meta.get("Producer"), Some("Crabby"));
        assert_eq!(meta.get("Pages"), Some("2"));
    }

    #[test]
    fn text_preview_encodings() {
        let p = preview_text("one\ntwo\nthree\n".as_bytes(), 2);
        assert_eq!(p.encoding, TextEncoding::Utf8);
        assert_eq!(p.lines, vec!["one", "two"]);
        assert!(p.truncated);

        let mut utf16 = vec![0xFF, 0xFE];
        for u in "héllo\nworld".encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        let p = preview_text(&utf16, 10);
        assert_eq!(p.encoding, TextEncoding::Utf16Le);
        assert_eq!(p.lines, vec!["héllo", "world"]);

        // BOM-less UTF-16BE detected by NUL pattern.
        let mut be = Vec::new();
        for u in "hello there".encode_utf16() {
            be.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(detect_encoding(&be), TextEncoding::Utf16Be);
        assert_eq!(
            detect_encoding(&[0xE9, 0xE8, 0x20, 0xFF]),
            TextEncoding::Latin1
        );
    }

    #[test]
    fn hex_preview_format() {
        let dump = preview_hex(b"Hello, world!\x00\x01\x02\x03extra", 16);
        assert!(dump.starts_with(
            "00000000  48 65 6c 6c 6f 2c 20 77  6f 72 6c 64 21 00 01 02  |Hello, world!...|"
        ));
        assert_eq!(dump.lines().count(), 1);
    }
    #[test]
    fn handler_dispatch_magic_beats_extension() {
        assert_eq!(
            preview_handler_for("photo.txt", &[0xFF, 0xD8, 0xFF, 0xD9]),
            PreviewHandlerKind::Image
        );
        assert_eq!(
            preview_handler_for("data.csv", b"a,b\n1,2\n"),
            PreviewHandlerKind::Table
        );
        // Binary named .csv is binary, not a table.
        assert_eq!(
            preview_handler_for("data.csv", &[0, 1, 2, 3, 0, 9]),
            PreviewHandlerKind::Binary
        );
        assert_eq!(
            preview_handler_for("book.epub", b"PK\x03\x04rest"),
            PreviewHandlerKind::Office
        );
        assert_eq!(
            preview_handler_for("bundle.zip", b"PK\x03\x04rest"),
            PreviewHandlerKind::Archive
        );
    }

    #[test]
    fn table_and_structured_previews() {
        let doc = preview_document("t.csv", b"name,note\n\"a, b\",\"say \"\"hi\"\"\"\n", 10);
        assert_eq!(doc.handler, PreviewHandlerKind::Table);
        assert!(doc.fields.iter().any(|(l, v)| l == "Columns" && v == "2"));
        assert!(doc.lines[1].contains("a, b"), "{:?}", doc.lines);
        assert!(doc.lines[1].contains("say \"hi\""), "{:?}", doc.lines);

        let doc = preview_document("t.json", br#"{"a":[1,2],"b":"x,y"}"#, 20);
        assert_eq!(doc.handler, PreviewHandlerKind::Structured);
        assert!(
            doc.lines.iter().any(|l| l.trim() == "\"b\": \"x,y\""),
            "{:?}",
            doc.lines
        );

        let doc = preview_document("t.xml", b"<root><child>hi</child></root>", 20);
        assert!(
            doc.lines.iter().any(|l| l.trim() == "hi"),
            "{:?}",
            doc.lines
        );
    }

    #[test]
    fn image_wav_mp4_metadata_without_decode() {
        let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        let doc = preview_document("x.png", &png, 5);
        assert!(doc
            .fields
            .iter()
            .any(|(l, v)| l == "Dimensions" && v == "640 × 480 px"));

        // Minimal WAV: fmt (stereo 44.1k 16-bit) + 1s of data.
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&0u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&44100u32.to_le_bytes());
        wav.extend_from_slice(&176400u32.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&176400u32.to_le_bytes());
        let meta = wav_metadata(&wav).expect("wav");
        assert_eq!(meta.get("Sample rate"), Some("44100 Hz"));
        assert_eq!(meta.get("Duration"), Some("1.0 s"));

        // Minimal MP4: ftyp + moov/mvhd (timescale 600, 3600 = 6s).
        let mut mp4 = Vec::new();
        mp4.extend_from_slice(&16u32.to_be_bytes());
        mp4.extend_from_slice(b"ftypisom");
        mp4.extend_from_slice(&0u32.to_be_bytes());
        let mut mvhd = vec![0u8; 20];
        mvhd[12..16].copy_from_slice(&600u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&3600u32.to_be_bytes());
        let mut moov_body = Vec::new();
        moov_body.extend_from_slice(&((8 + mvhd.len()) as u32).to_be_bytes());
        moov_body.extend_from_slice(b"mvhd");
        moov_body.extend_from_slice(&mvhd);
        mp4.extend_from_slice(&((8 + moov_body.len()) as u32).to_be_bytes());
        mp4.extend_from_slice(b"moov");
        mp4.extend_from_slice(&moov_body);
        let meta = mp4_metadata(&mp4).expect("mp4");
        assert_eq!(meta.get("Brand"), Some("isom"));
        assert_eq!(meta.get("Duration"), Some("6.0 s"));
    }

    #[test]
    fn office_and_archive_previews() {
        // Build a docx-shaped zip with core properties via our writer.
        let mut writer = crate::archive::ZipWriter::new();
        writer.add_file(
            "docProps/core.xml",
            b"<?xml version=\"1.0\"?><cp:coreProperties><dc:title>Quarterly &amp; Plan</dc:title><dc:creator>Ada</dc:creator></cp:coreProperties>",
            true,
        );
        writer.add_file(
            "docProps/app.xml",
            b"<Properties><Pages>3</Pages><Words>120</Words></Properties>",
            true,
        );
        writer.add_file("word/document.xml", b"<w:document/>", false);
        let zip = writer.finish();
        let doc = preview_document("plan.docx", &zip, 10);
        assert_eq!(doc.handler, PreviewHandlerKind::Office);
        assert!(
            doc.fields
                .iter()
                .any(|(l, v)| l == "Title" && v == "Quarterly & Plan"),
            "{:?}",
            doc.fields
        );
        assert!(doc.fields.iter().any(|(l, v)| l == "Author" && v == "Ada"));
        assert!(doc.fields.iter().any(|(l, v)| l == "Pages" && v == "3"));

        let doc = preview_document("plan.zip", &zip, 2);
        assert_eq!(doc.handler, PreviewHandlerKind::Archive);
        assert!(doc.fields.iter().any(|(l, v)| l == "Entries" && v == "3"));
        assert_eq!(doc.lines.len(), 2);
        assert!(doc.truncated);
    }

    #[test]
    fn hostile_inputs_do_not_panic() {
        for data in [
            &b""[..],
            b"\x00\xff",
            b"PK\x03\x04",
            b"<root",
            b"{\"a\":",
            b"RIFF",
        ] {
            for name in ["x.docx", "x.csv", "x.json", "x.mp4", "x.wav", "x.png"] {
                let _ = preview_document(name, data, 5);
            }
        }
    }
}

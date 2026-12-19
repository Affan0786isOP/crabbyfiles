//! Leap-14 image clipboard metadata depth: PNG chunk
//! walking with CRC verification, JPEG segment + EXIF
//! summary, and pixel statistics (dominant colour, palette
//! quantization, luminance histogram) over raw RGBA.
//!
//! `rich` sniffs format/dimensions from headers and
//! `interchange` frames image containers, but neither
//! answers "what is inside this pasted image, is it
//! intact, and what does it look like" — the questions a
//! paste-preview / share-safety surface needs. This module
//! does, without decoding pixels from compressed formats
//! (no new dependencies; pixel stats take caller-decoded
//! RGBA, which the shell's PNG decoder already produces).
//!
//! Privacy: text chunks / EXIF strings can carry secrets
//! or location. Keywords and camera make/model are
//! reported only when short, printable and not
//! sensitive-looking; GPS is reported as present/absent
//! only, never coordinates; text-chunk values are never
//! returned, only their byte lengths. Hostile caps and
//! checked arithmetic throughout; no panics.

use crate::model::looks_sensitive;

/// Byte cap for header metadata walks.
pub const MAX_IMAGE_META_BYTES: usize = 32 * 1024 * 1024;
/// PNG chunks walked.
pub const MAX_PNG_CHUNKS: usize = 1_024;
/// JPEG segments walked.
pub const MAX_JPEG_SEGMENTS: usize = 512;
/// EXIF entries read per IFD.
pub const MAX_EXIF_ENTRIES: usize = 128;
/// Pixels sampled for statistics.
pub const MAX_SAMPLE_PIXELS: usize = 262_144;
/// Palette colours returned.
pub const MAX_PALETTE: usize = 16;
/// Longest metadata string reported verbatim.
pub const MAX_META_STRING: usize = 64;

// ---------------------------------------------------------------- PNG

#[derive(Clone, Debug, PartialEq)]
pub struct PngChunk {
    pub kind: String,
    pub len: usize,
    pub crc_ok: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PngMeta {
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub color_type: u8,
    pub interlaced: bool,
    pub chunks: Vec<PngChunk>,
    /// (keyword, value byte length) — values never returned.
    pub text_chunks: Vec<(String, usize)>,
    /// Pixels per metre (x, y) from pHYs, if present.
    pub pixels_per_metre: Option<(u32, u32)>,
    /// Gamma * 100000 from gAMA, if present.
    pub gamma: Option<u32>,
    pub has_transparency: bool,
    pub animated: bool,
    pub truncated: bool,
}

impl PngMeta {
    pub fn color_type_label(&self) -> &'static str {
        match self.color_type {
            0 => "grayscale",
            2 => "rgb",
            3 => "palette",
            4 => "grayscale+alpha",
            6 => "rgba",
            _ => "unknown",
        }
    }

    pub fn all_crc_ok(&self) -> bool {
        self.chunks.iter().all(|c| c.crc_ok)
    }

    /// Counts/dimensions only; no text-chunk values.
    pub fn summary(&self) -> String {
        format!(
            "png {}x{} {} {}-bit, {} chunks{}",
            self.width,
            self.height,
            self.color_type_label(),
            self.bit_depth,
            self.chunks.len(),
            if self.all_crc_ok() {
                ""
            } else {
                ", CRC errors"
            }
        )
    }
}

/// CRC-32 (IEEE, as PNG uses), table-free bitwise over
/// bounded input — chunk data is capped by the byte cap
/// and we only CRC chunks we walk.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

fn safe_meta_string(raw: &[u8]) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_META_STRING {
        return None;
    }
    if !raw.iter().all(|b| (0x20..0x7f).contains(b)) {
        return None;
    }
    let s = String::from_utf8_lossy(raw).trim().to_string();
    if s.is_empty() || looks_sensitive(&s) {
        None
    } else {
        Some(s)
    }
}

/// Walk a PNG: validate signature, chunk framing and CRCs,
/// harvest IHDR/pHYs/gAMA/tEXt-keywords. Trailing garbage
/// after IEND is reported via `truncated=false` but not
/// walked. Never returns text values.
pub fn png_metadata(bytes: &[u8]) -> Result<PngMeta, String> {
    if bytes.len() > MAX_IMAGE_META_BYTES {
        return Err("image exceeds metadata byte cap".into());
    }
    if bytes.len() < 8 || bytes[..8] != PNG_SIGNATURE {
        return Err("not a PNG".into());
    }
    let mut meta = PngMeta {
        width: 0,
        height: 0,
        bit_depth: 0,
        color_type: 0,
        interlaced: false,
        chunks: Vec::new(),
        text_chunks: Vec::new(),
        pixels_per_metre: None,
        gamma: None,
        has_transparency: false,
        animated: false,
        truncated: false,
    };
    let mut pos = 8usize;
    let mut seen_ihdr = false;
    while pos < bytes.len() {
        if meta.chunks.len() >= MAX_PNG_CHUNKS {
            meta.truncated = true;
            break;
        }
        if bytes.len() - pos < 8 {
            meta.truncated = true;
            break;
        }
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let kind_bytes = &bytes[pos + 4..pos + 8];
        if !kind_bytes.iter().all(|b| b.is_ascii_alphabetic()) {
            return Err("corrupt PNG chunk type".into());
        }
        let kind = String::from_utf8_lossy(kind_bytes).to_string();
        let data_start = pos + 8;
        let data_end = match data_start.checked_add(len) {
            Some(e) if e + 4 <= bytes.len() => e,
            _ => {
                meta.truncated = true;
                break;
            }
        };
        let data = &bytes[data_start..data_end];
        let stored_crc = u32::from_be_bytes([
            bytes[data_end],
            bytes[data_end + 1],
            bytes[data_end + 2],
            bytes[data_end + 3],
        ]);
        let mut crc_input = Vec::with_capacity(4 + len);
        crc_input.extend_from_slice(kind_bytes);
        crc_input.extend_from_slice(data);
        let crc_ok = crc32(&crc_input) == stored_crc;
        match kind.as_str() {
            "IHDR" if len >= 13 => {
                meta.width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                meta.height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                meta.bit_depth = data[8];
                meta.color_type = data[9];
                meta.interlaced = data[12] != 0;
                seen_ihdr = true;
            }
            "tEXt" | "zTXt" | "iTXt" => {
                if let Some(nul) = data.iter().position(|b| *b == 0) {
                    if let Some(keyword) = safe_meta_string(&data[..nul]) {
                        if meta.text_chunks.len() < 64 {
                            meta.text_chunks.push((keyword, len - nul - 1));
                        }
                    }
                }
            }
            "pHYs" if len >= 9 => {
                let x = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                let y = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                if data[8] == 1 {
                    meta.pixels_per_metre = Some((x, y));
                }
            }
            "gAMA" if len >= 4 => {
                meta.gamma = Some(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
            }
            "tRNS" => meta.has_transparency = true,
            "acTL" => meta.animated = true,
            _ => {}
        }
        if meta.color_type == 4 || meta.color_type == 6 {
            meta.has_transparency = true;
        }
        let is_iend = kind == "IEND";
        meta.chunks.push(PngChunk { kind, len, crc_ok });
        pos = data_end + 4;
        if is_iend {
            break;
        }
    }
    if !seen_ihdr {
        return Err("PNG has no IHDR".into());
    }
    Ok(meta)
}

// ---------------------------------------------------------------- JPEG / EXIF

#[derive(Clone, Debug, PartialEq)]
pub struct ExifSummary {
    pub make: Option<String>,
    pub model: Option<String>,
    pub orientation: Option<u16>,
    /// "YYYY:MM:DD HH:MM:SS" shape-validated, if present.
    pub datetime: Option<String>,
    pub pixel_width: Option<u32>,
    pub pixel_height: Option<u32>,
    /// Presence only — coordinates are never reported.
    pub has_gps: bool,
    pub entries_read: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JpegMeta {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    pub progressive: bool,
    pub segments: usize,
    pub exif: Option<ExifSummary>,
    pub has_jfif: bool,
    pub truncated: bool,
}

impl JpegMeta {
    pub fn summary(&self) -> String {
        format!(
            "jpeg {}x{} {} components{}, {} segments{}",
            self.width,
            self.height,
            self.components,
            if self.progressive {
                ", progressive"
            } else {
                ""
            },
            self.segments,
            if self.exif.as_ref().is_some_and(|e| e.has_gps) {
                ", GPS present"
            } else {
                ""
            }
        )
    }
}

struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}

impl<'a> Tiff<'a> {
    fn u16_at(&self, off: usize) -> Option<u16> {
        let b = self.data.get(off..off + 2)?;
        Some(if self.little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    }
    fn u32_at(&self, off: usize) -> Option<u32> {
        let b = self.data.get(off..off + 4)?;
        Some(if self.little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    }
    /// Raw value bytes for an IFD entry (inline or offset).
    fn value_bytes(&self, entry_off: usize, ty: u16, count: u32) -> Option<&'a [u8]> {
        let unit = match ty {
            1 | 2 | 6 | 7 => 1usize,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        let total = unit.checked_mul(count as usize)?;
        if total > 1_000_000 {
            return None;
        }
        if total <= 4 {
            self.data.get(entry_off + 8..entry_off + 8 + total)
        } else {
            let off = self.u32_at(entry_off + 8)? as usize;
            self.data.get(off..off.checked_add(total)?)
        }
    }
    fn ascii(&self, entry_off: usize, ty: u16, count: u32) -> Option<String> {
        if ty != 2 {
            return None;
        }
        let raw = self.value_bytes(entry_off, ty, count)?;
        let raw = match raw.iter().position(|b| *b == 0) {
            Some(n) => &raw[..n],
            None => raw,
        };
        safe_meta_string(raw)
    }
    fn short(&self, entry_off: usize, ty: u16, count: u32) -> Option<u16> {
        if ty != 3 || count == 0 {
            return None;
        }
        self.u16_at(entry_off + 8)
    }
    fn long(&self, entry_off: usize, ty: u16, count: u32) -> Option<u32> {
        match ty {
            4 if count > 0 => self.u32_at(entry_off + 8),
            3 if count > 0 => self.u16_at(entry_off + 8).map(|v| v as u32),
            _ => None,
        }
    }
}

fn valid_exif_datetime(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 19
        && b[4] == b':'
        && b[7] == b':'
        && b[10] == b' '
        && b[13] == b':'
        && b[16] == b':'
        && b.iter()
            .enumerate()
            .all(|(i, c)| matches!(i, 4 | 7 | 10 | 13 | 16) || c.is_ascii_digit())
}

fn parse_exif(tiff_data: &[u8]) -> Option<ExifSummary> {
    if tiff_data.len() < 8 {
        return None;
    }
    let little = match &tiff_data[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let tiff = Tiff {
        data: tiff_data,
        little,
    };
    if tiff.u16_at(2)? != 42 {
        return None;
    }
    let mut summary = ExifSummary {
        make: None,
        model: None,
        orientation: None,
        datetime: None,
        pixel_width: None,
        pixel_height: None,
        has_gps: false,
        entries_read: 0,
    };
    // Walk IFD0, then Exif/GPS sub-IFDs it points at.
    let mut ifds: Vec<(usize, u8)> = vec![(tiff.u32_at(4)? as usize, 0)];
    let mut visited = 0usize;
    while let Some((off, kind)) = ifds.pop() {
        visited += 1;
        if visited > 4 {
            break;
        }
        let count = match tiff.u16_at(off) {
            Some(c) => (c as usize).min(MAX_EXIF_ENTRIES),
            None => continue,
        };
        for idx in 0..count {
            let entry = off + 2 + idx * 12;
            let (Some(tag), Some(ty), Some(n)) = (
                tiff.u16_at(entry),
                tiff.u16_at(entry + 2),
                tiff.u32_at(entry + 4),
            ) else {
                continue;
            };
            summary.entries_read += 1;
            match (kind, tag) {
                (0, 0x010F) => summary.make = tiff.ascii(entry, ty, n),
                (0, 0x0110) => summary.model = tiff.ascii(entry, ty, n),
                (0, 0x0112) => summary.orientation = tiff.short(entry, ty, n),
                (0, 0x0132) => {
                    summary.datetime = tiff.ascii(entry, ty, n).filter(|s| valid_exif_datetime(s));
                }
                (0, 0x8769) => {
                    if let Some(sub) = tiff.u32_at(entry + 8) {
                        ifds.push((sub as usize, 1));
                    }
                }
                (0, 0x8825) => {
                    summary.has_gps = true;
                    // Deliberately do not walk the GPS IFD.
                }
                (1, 0xA002) => summary.pixel_width = tiff.long(entry, ty, n),
                (1, 0xA003) => summary.pixel_height = tiff.long(entry, ty, n),
                (1, 0x9003) => {
                    if summary.datetime.is_none() {
                        summary.datetime =
                            tiff.ascii(entry, ty, n).filter(|s| valid_exif_datetime(s));
                    }
                }
                _ => {}
            }
        }
    }
    Some(summary)
}

/// Walk JPEG segments to SOS, harvesting SOF dimensions
/// and the EXIF APP1 summary. Entropy data is not scanned.
pub fn jpeg_metadata(bytes: &[u8]) -> Result<JpegMeta, String> {
    if bytes.len() > MAX_IMAGE_META_BYTES {
        return Err("image exceeds metadata byte cap".into());
    }
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err("not a JPEG".into());
    }
    let mut meta = JpegMeta {
        width: 0,
        height: 0,
        components: 0,
        progressive: false,
        segments: 0,
        exif: None,
        has_jfif: false,
        truncated: false,
    };
    let mut pos = 2usize;
    while pos + 4 <= bytes.len() {
        if meta.segments >= MAX_JPEG_SEGMENTS {
            meta.truncated = true;
            break;
        }
        if bytes[pos] != 0xFF {
            return Err("corrupt JPEG segment marker".into());
        }
        let marker = bytes[pos + 1];
        if marker == 0xD9 || marker == 0xDA {
            break; // EOI / SOS: header walk ends
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            pos += 2; // standalone markers carry no length
            continue;
        }
        let seg_len = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
        if seg_len < 2 {
            return Err("corrupt JPEG segment length".into());
        }
        let data_start = pos + 4;
        let data_end = match pos.checked_add(2 + seg_len) {
            Some(e) if e <= bytes.len() => e,
            _ => {
                meta.truncated = true;
                break;
            }
        };
        let data = &bytes[data_start..data_end];
        meta.segments += 1;
        match marker {
            0xE0 if data.starts_with(b"JFIF\0") => meta.has_jfif = true,
            0xE1 if data.starts_with(b"Exif\0\0") => {
                meta.exif = parse_exif(&data[6..]);
            }
            0xC0 | 0xC1 | 0xC2 if data.len() >= 6 => {
                meta.height = u16::from_be_bytes([data[1], data[2]]) as u32;
                meta.width = u16::from_be_bytes([data[3], data[4]]) as u32;
                meta.components = data[5];
                meta.progressive = marker == 0xC2;
            }
            _ => {}
        }
        pos = data_end;
    }
    if meta.width == 0 || meta.height == 0 {
        return Err("JPEG has no frame header".into());
    }
    Ok(meta)
}

// ---------------------------------------------------------------- pixels

#[derive(Clone, Debug, PartialEq)]
pub struct PixelStats {
    pub sampled: usize,
    pub opaque: usize,
    pub transparent: usize,
    /// Mean colour over opaque-ish pixels.
    pub mean_rgb: (u8, u8, u8),
    /// Most common quantized colour (5 bits/channel bin
    /// centre) and its share of sampled opaque pixels.
    pub dominant_rgb: (u8, u8, u8),
    pub dominant_share_pct: u32,
    /// Up to MAX_PALETTE (rgb, share_pct), most common first.
    pub palette: Vec<((u8, u8, u8), u32)>,
    /// 8 luminance buckets (0-31, 32-63, ...), percent each.
    pub luminance_hist_pct: [u32; 8],
    pub mostly_dark: bool,
}

impl PixelStats {
    pub fn summary(&self) -> String {
        format!(
            "{} sampled, dominant #{:02x}{:02x}{:02x} ({}%), {}",
            self.sampled,
            self.dominant_rgb.0,
            self.dominant_rgb.1,
            self.dominant_rgb.2,
            self.dominant_share_pct,
            if self.mostly_dark {
                "mostly dark"
            } else {
                "mostly light"
            }
        )
    }
}

/// Pixel statistics over caller-decoded RGBA. Sampling is
/// strided so a huge screenshot costs bounded work;
/// near-transparent pixels count as transparent and do not
/// skew colour stats.
pub fn pixel_stats(rgba: &[u8], width: u32, height: u32) -> Result<PixelStats, String> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or("dimensions overflow")?;
    if pixels == 0 {
        return Err("image has no pixels".into());
    }
    if rgba.len() < pixels.checked_mul(4).ok_or("dimensions overflow")? {
        return Err("RGBA buffer smaller than dimensions".into());
    }
    let stride = (pixels / MAX_SAMPLE_PIXELS).max(1);
    // 5-bit-per-channel histogram: 32768 bins.
    let mut bins = vec![0u32; 32 * 32 * 32];
    let (mut sampled, mut opaque, mut transparent) = (0usize, 0usize, 0usize);
    let (mut sr, mut sg, mut sb) = (0u64, 0u64, 0u64);
    let mut lum = [0u64; 8];
    let mut idx = 0usize;
    while idx < pixels {
        let o = idx * 4;
        let (r, g, b, a) = (rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]);
        sampled += 1;
        if a < 16 {
            transparent += 1;
        } else {
            opaque += 1;
            sr += r as u64;
            sg += g as u64;
            sb += b as u64;
            let bin = ((r as usize >> 3) << 10) | ((g as usize >> 3) << 5) | (b as usize >> 3);
            bins[bin] += 1;
            // Rec. 601 luma, integer.
            let y = (299 * r as u32 + 587 * g as u32 + 114 * b as u32) / 1000;
            lum[(y / 32).min(7) as usize] += 1;
        }
        idx += stride;
    }
    if opaque == 0 {
        return Ok(PixelStats {
            sampled,
            opaque: 0,
            transparent,
            mean_rgb: (0, 0, 0),
            dominant_rgb: (0, 0, 0),
            dominant_share_pct: 0,
            palette: Vec::new(),
            luminance_hist_pct: [0; 8],
            mostly_dark: false,
        });
    }
    let mut ranked: Vec<(usize, u32)> = bins
        .iter()
        .enumerate()
        .filter(|(_, c)| **c > 0)
        .map(|(i, c)| (i, *c))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let centre = |bin: usize| -> (u8, u8, u8) {
        let r = ((bin >> 10) & 31) as u8;
        let g = ((bin >> 5) & 31) as u8;
        let b = (bin & 31) as u8;
        ((r << 3) | 4, (g << 3) | 4, (b << 3) | 4)
    };
    let pct = |n: u32| ((n as u64 * 100) / opaque as u64) as u32;
    let palette: Vec<((u8, u8, u8), u32)> = ranked
        .iter()
        .take(MAX_PALETTE)
        .map(|(bin, n)| (centre(*bin), pct(*n)))
        .collect();
    let (dom_bin, dom_n) = ranked[0];
    let mut hist = [0u32; 8];
    for (i, n) in lum.iter().enumerate() {
        hist[i] = ((n * 100) / opaque as u64) as u32;
    }
    let dark: u64 = lum[..4].iter().sum();
    Ok(PixelStats {
        sampled,
        opaque,
        transparent,
        mean_rgb: (
            (sr / opaque as u64) as u8,
            (sg / opaque as u64) as u8,
            (sb / opaque as u64) as u8,
        ),
        dominant_rgb: centre(dom_bin),
        dominant_share_pct: pct(dom_n),
        palette,
        luminance_hist_pct: hist,
        mostly_dark: dark * 2 > opaque as u64,
    })
}

/// Combined counts-only report over whichever format the
/// bytes turn out to be. Unknown formats are an error,
/// not a guess.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageMetaReport {
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
    pub detail: String,
    pub has_gps: bool,
    pub text_chunks: usize,
    pub intact: bool,
}

pub fn image_meta_report(bytes: &[u8]) -> Result<ImageMetaReport, String> {
    if bytes.starts_with(&PNG_SIGNATURE) {
        let m = png_metadata(bytes)?;
        Ok(ImageMetaReport {
            format: "png",
            width: m.width,
            height: m.height,
            detail: m.summary(),
            has_gps: false,
            text_chunks: m.text_chunks.len(),
            intact: m.all_crc_ok() && !m.truncated,
        })
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        let m = jpeg_metadata(bytes)?;
        Ok(ImageMetaReport {
            format: "jpeg",
            width: m.width,
            height: m.height,
            detail: m.summary(),
            has_gps: m.exif.as_ref().is_some_and(|e| e.has_gps),
            text_chunks: 0,
            intact: !m.truncated,
        })
    } else {
        Err("unsupported image format for metadata".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_in = kind.to_vec();
        crc_in.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
        out
    }

    fn sample_png() -> Vec<u8> {
        let mut png = PNG_SIGNATURE.to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&4u32.to_be_bytes());
        ihdr.extend_from_slice(&3u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend(chunk(b"IHDR", &ihdr));
        png.extend(chunk(b"gAMA", &45455u32.to_be_bytes()));
        png.extend(chunk(b"tEXt", b"Author\0someone"));
        png.extend(chunk(b"IDAT", &[1, 2, 3, 4]));
        png.extend(chunk(b"IEND", &[]));
        png
    }

    #[test]
    fn png_walk_and_crc() {
        let m = png_metadata(&sample_png()).unwrap();
        assert_eq!((m.width, m.height), (4, 3));
        assert_eq!(m.color_type_label(), "rgba");
        assert!(m.all_crc_ok());
        assert!(m.has_transparency);
        assert_eq!(m.gamma, Some(45455));
        assert_eq!(m.text_chunks, vec![("Author".to_string(), 7)]);
        // Corrupt a data byte: CRC must flag it.
        let mut bad = sample_png();
        let pos = bad.len() - 20;
        bad[pos] ^= 0xFF;
        let m2 = png_metadata(&bad).unwrap();
        assert!(!m2.all_crc_ok());
        assert!(png_metadata(b"not png").is_err());
        assert!(png_metadata(&PNG_SIGNATURE).is_err());
    }

    #[test]
    fn png_hostile() {
        // Absurd chunk length, truncated chunk, bad type.
        let mut p = PNG_SIGNATURE.to_vec();
        p.extend_from_slice(&u32::MAX.to_be_bytes());
        p.extend_from_slice(b"IHDR");
        p.extend_from_slice(&[0; 4]);
        let _ = png_metadata(&p);
        let mut p2 = PNG_SIGNATURE.to_vec();
        p2.extend_from_slice(&5u32.to_be_bytes());
        p2.extend_from_slice(b"\x00\x01\x02\x03");
        p2.extend_from_slice(&[0; 9]);
        assert!(png_metadata(&p2).is_err());
        for n in 0..40 {
            let _ = png_metadata(&sample_png()[..n.min(sample_png().len())]);
        }
    }

    fn sample_jpeg_with_exif() -> Vec<u8> {
        // Minimal TIFF (little-endian): IFD0 with Make,
        // Orientation, GPS pointer; Exif IFD with width.
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
                                                     // IFD0: 3 entries.
        tiff.extend_from_slice(&3u16.to_le_bytes());
        // Make (0x010F) ASCII count 6 -> offset after IFDs.
        // Layout: IFD0 = 8 + 2 + 36 + 4 = 50; ExifIFD at 50:
        // 2 + 12 + 4 = 68; string data at 68.
        let make_off = 68u32;
        let exif_off = 50u32;
        let entry = |tag: u16, ty: u16, count: u32, val: u32| -> Vec<u8> {
            let mut e = Vec::new();
            e.extend_from_slice(&tag.to_le_bytes());
            e.extend_from_slice(&ty.to_le_bytes());
            e.extend_from_slice(&count.to_le_bytes());
            e.extend_from_slice(&val.to_le_bytes());
            e
        };
        tiff.extend(entry(0x010F, 2, 6, make_off));
        tiff.extend(entry(0x0112, 3, 1, 6)); // orientation 6
        tiff.extend(entry(0x8769, 4, 1, exif_off));
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
                                                     // Exif IFD at 50: 1 entry, PixelXDimension=1920.
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend(entry(0xA002, 4, 1, 1920));
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(b"Canon\0");

        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut jpg = vec![0xFF, 0xD8];
        let seg = |marker: u8, data: &[u8]| -> Vec<u8> {
            let mut s = vec![0xFF, marker];
            s.extend_from_slice(&((data.len() + 2) as u16).to_be_bytes());
            s.extend_from_slice(data);
            s
        };
        jpg.extend(seg(0xE1, &app1));
        let mut sof = vec![8u8];
        sof.extend_from_slice(&1080u16.to_be_bytes());
        sof.extend_from_slice(&1920u16.to_be_bytes());
        sof.push(3);
        sof.extend_from_slice(&[1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        jpg.extend(seg(0xC0, &sof));
        jpg.extend_from_slice(&[0xFF, 0xDA]);
        jpg
    }

    #[test]
    fn jpeg_exif_summary() {
        let m = jpeg_metadata(&sample_jpeg_with_exif()).unwrap();
        assert_eq!((m.width, m.height, m.components), (1920, 1080, 3));
        let exif = m.exif.unwrap();
        assert_eq!(exif.make.as_deref(), Some("Canon"));
        assert_eq!(exif.orientation, Some(6));
        assert_eq!(exif.pixel_width, Some(1920));
        assert!(!exif.has_gps);
        assert!(jpeg_metadata(b"\xFF\xD8garbage").is_err());
        for n in 0..60 {
            let j = sample_jpeg_with_exif();
            let _ = jpeg_metadata(&j[..n.min(j.len())]);
        }
    }

    #[test]
    fn pixel_stats_dominant_and_palette() {
        // 4x2: six red, one blue, one transparent.
        let mut rgba = Vec::new();
        for _ in 0..6 {
            rgba.extend_from_slice(&[255, 0, 0, 255]);
        }
        rgba.extend_from_slice(&[0, 0, 255, 255]);
        rgba.extend_from_slice(&[0, 255, 0, 0]);
        let s = pixel_stats(&rgba, 4, 2).unwrap();
        assert_eq!(s.sampled, 8);
        assert_eq!(s.transparent, 1);
        assert_eq!(s.dominant_rgb.0, 252);
        assert_eq!(s.dominant_share_pct, 85);
        assert_eq!(s.palette.len(), 2);
        assert!(pixel_stats(&rgba, 100, 100).is_err());
        assert!(pixel_stats(&[], 0, 0).is_err());
        // All transparent.
        let clear = vec![0u8; 16];
        let s2 = pixel_stats(&clear, 2, 2).unwrap();
        assert_eq!(s2.opaque, 0);
        assert!(s2.palette.is_empty());
    }

    #[test]
    fn report_dispatch() {
        let r = image_meta_report(&sample_png()).unwrap();
        assert_eq!(r.format, "png");
        assert!(r.intact);
        assert_eq!(r.text_chunks, 1);
        assert!(image_meta_report(b"GIF89a....").is_err());
    }
}

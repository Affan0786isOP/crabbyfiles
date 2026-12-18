//! Baseline TIFF decoding (TIFF 6.0), own implementation, std only.
//!
//! The gallery deliberately excluded `.tif`/`.tiff` while nothing in
//! the suite could decode them (EXIF could be read from a TIFF, the
//! pixels could not). This module closes that gap for the still-image
//! subset cameras, scanners and exporters actually write:
//!
//! - both byte orders (`II` little-endian, `MM` big-endian);
//! - strip- and tile-organised data, chunky (interleaved) and planar
//!   (per-channel) sample layouts;
//! - compression: none (1), LZW (5, TIFF early-change variant,
//!   horizontal predictor tag 317 honoured), PackBits (32773),
//!   Deflate (8 Adobe / 32946, zlib streams via the render
//!   crate's own inflate, predictor honoured, output capped at
//!   the expected segment size);
//! - photometrics: WhiteIsZero (0), BlackIsZero (1), RGB (2),
//!   palette (3, ColorMap tag), CMYK (5, per spec 0 = maximum ink);
//! - 1/2/4/8/12/16/32-bit unsigned and signed integer samples
//!   (any width 1..=64 unpacks), 16/32/64-bit float samples,
//!   FillOrder 1 and 2, extra samples treated as alpha
//!   (associated/premultiplied alpha is un-premultiplied);
//! - multi-page files: every page in the IFD chain decodes
//!   (`decode_tiff_page` / `tiff_page_info`); `decode_tiff` and
//!   `tiff_info` remain page 0 for thumbnails and first-open.
//!
//! Honest limits, all reported as named errors rather than a generic
//! "unknown format": BigTIFF (magic 43), JPEG/CCITT/JBIG
//! compression, YCbCr/Lab/LogLuv photometrics, floating-point
//! predictor (317 = 3), and images over [`MAX_PIXELS`] pixels.
//! EXIF orientation is *not* applied here; the caller applies it
//! exactly as for JPEG/PNG (see `exif::parse_orientation`), and the
//! file itself is never rewritten.

use render::Image;

/// Pixel cap for one decoded page (ARGB output is 4 bytes/pixel, so
/// this bounds the canvas at 256 MiB before thumbnails).
pub const MAX_PIXELS: u64 = 64 * 1024 * 1024;
/// Cap on one decompressed strip/tile segment.
const MAX_SEGMENT_BYTES: u64 = 512 * 1024 * 1024;
/// Aggregate normalised-sample cap (pixels x samples-per-pixel):
/// the pixel cap alone allows 64 Mpx x 8 spp = 512M u16 samples
/// (1 GiB) before any segment is read.
const MAX_TOTAL_SAMPLES: u64 = 256 * 1024 * 1024;
/// Tile dimension cap: tile geometry is attacker-declared and
/// padding rows/columns are decompressed even when the image is
/// tiny, so an unbounded tile forces unbounded segment work.
const MAX_TILE_DIM: u32 = 65_536;
/// Cap on IFD entries / array values we will read from a hostile file.
const MAX_ENTRIES: usize = 512;
const MAX_ARRAY: u32 = 1_000_000;
/// Cap on the page chain we walk for `TiffInfo::pages`.
const MAX_PAGES: usize = 1024;

/// True when the bytes carry a TIFF (or BigTIFF) header.
pub fn is_tiff(data: &[u8]) -> bool {
    data.starts_with(b"II*\0")
        || data.starts_with(b"MM\0*")
        || data.starts_with(b"II+\0")
        || data.starts_with(b"MM\0+")
}

/// Facts about one TIFF page, for the Info panel / `--info`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TiffInfo {
    pub width: u32,
    pub height: u32,
    /// Zero-based index of the page these facts describe.
    pub page: usize,
    /// Pages in the IFD chain.
    pub pages: usize,
    pub compression: &'static str,
    pub photometric: &'static str,
    pub bits_per_sample: Vec<u16>,
    pub samples_per_pixel: u16,
    pub tiled: bool,
}

impl TiffInfo {
    /// One-line summary, e.g. `LZW · RGB · 8-bit` (short enough
    /// for the Info panel's value column).
    pub fn summary(&self) -> String {
        let bits = self
            .bits_per_sample
            .first()
            .map(|b| format!("{b}-bit"))
            .unwrap_or_else(|| "?-bit".into());
        let layout = if self.tiled { " · tiled" } else { "" };
        // "Uncompressed" truncates in the Info value column.
        let compression = if self.compression == "Uncompressed" {
            "Raw"
        } else {
            self.compression
        };
        format!(
            "{} · {} · {}{}",
            compression, self.photometric, bits, layout
        )
    }
}

fn compression_name(code: u16) -> &'static str {
    match code {
        1 => "Uncompressed",
        2 => "CCITT RLE",
        3 => "CCITT Group 3",
        4 => "CCITT Group 4",
        5 => "LZW",
        6 => "JPEG (old-style)",
        7 => "JPEG",
        8 | 32946 => "Deflate",
        9 => "JBIG (T.85)",
        10 => "JBIG (T.43)",
        32773 => "PackBits",
        32809 => "ThunderScan",
        34712 => "JPEG 2000",
        _ => "Unknown compression",
    }
}

fn photometric_name(code: u16) -> &'static str {
    match code {
        0 => "Grayscale (W=0)",
        1 => "Grayscale",
        2 => "RGB",
        3 => "Palette",
        4 => "Transparency mask",
        5 => "CMYK",
        6 => "YCbCr",
        8 => "CIELAB",
        9 => "ICCLAB",
        10 => "ITULAB",
        32803 => "Color Filter Array",
        32844 => "LogLuv",
        32845 => "LogLuv (u'v')",
        _ => "Unknown photometric",
    }
}

// ------------------------------------------------------------------
// Container parsing
// ------------------------------------------------------------------

struct Tiff<'a> {
    data: &'a [u8],
    le: bool,
}

#[derive(Clone, Copy)]
struct Entry {
    tag: u16,
    typ: u16,
    count: u32,
    /// Offset of the value bytes (inline field or pointed-to array).
    value_at: usize,
}

fn type_size(typ: u16) -> Option<u64> {
    Some(match typ {
        1 | 2 | 6 | 7 => 1,   // BYTE, ASCII, SBYTE, UNDEFINED
        3 | 8 => 2,           // SHORT, SSHORT
        4 | 9 | 11 | 13 => 4, // LONG, SLONG, FLOAT, IFD
        5 | 10 | 12 => 8,     // RATIONAL, SRATIONAL, DOUBLE
        16 | 17 | 18 => 8,    // LONG8, SLONG8, IFD8 (BigTIFF)
        _ => return None,
    })
}

impl<'a> Tiff<'a> {
    fn open(data: &'a [u8]) -> Result<(Self, usize), String> {
        let le = if data.starts_with(b"II") {
            true
        } else if data.starts_with(b"MM") {
            false
        } else {
            return Err("not a TIFF file".into());
        };
        let t = Tiff { data, le };
        match t.u16(2) {
            Some(42) => {}
            Some(43) => return Err("BigTIFF is not supported yet".into()),
            _ => return Err("not a TIFF file (bad magic)".into()),
        }
        let ifd0 = t
            .u32(4)
            .filter(|&o| o != 0)
            .ok_or("TIFF has no image directory")? as usize;
        Ok((t, ifd0))
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b = self.data.get(at..at + 2)?;
        Some(if self.le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b = self.data.get(at..at + 4)?;
        Some(if self.le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    }

    /// Entries of the IFD at `at`, plus the next-IFD offset.
    fn ifd(&self, at: usize) -> Result<(Vec<Entry>, usize), String> {
        let count = self.u16(at).ok_or("TIFF image directory is truncated")? as usize;
        if count > MAX_ENTRIES {
            return Err(format!(
                "TIFF image directory has {count} entries (cap {MAX_ENTRIES})"
            ));
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let e = at + 2 + i * 12;
            let tag = self.u16(e).ok_or("TIFF image directory is truncated")?;
            let typ = self.u16(e + 2).ok_or("TIFF image directory is truncated")?;
            let n = self.u32(e + 4).ok_or("TIFF image directory is truncated")?;
            let size = type_size(typ).unwrap_or(1);
            let total = size.saturating_mul(n as u64);
            let value_at = if total <= 4 {
                e + 8
            } else {
                self.u32(e + 8).ok_or("TIFF image directory is truncated")? as usize
            };
            entries.push(Entry {
                tag,
                typ,
                count: n,
                value_at,
            });
        }
        let next = self.u32(at + 2 + count * 12).unwrap_or(0) as usize;
        Ok((entries, next))
    }

    /// Numeric values of an entry (BYTE/SHORT/LONG and signed kin),
    /// widened to i64. Non-numeric or oversized entries yield empty.
    fn values(&self, e: &Entry) -> Vec<i64> {
        if e.count > MAX_ARRAY {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(e.count as usize);
        for i in 0..e.count as usize {
            let v = match e.typ {
                1 | 7 => self.data.get(e.value_at + i).map(|&b| b as i64),
                6 => self.data.get(e.value_at + i).map(|&b| b as i8 as i64),
                3 => self.u16(e.value_at + i * 2).map(|v| v as i64),
                8 => self.u16(e.value_at + i * 2).map(|v| v as i16 as i64),
                4 | 13 => self.u32(e.value_at + i * 4).map(|v| v as i64),
                9 => self.u32(e.value_at + i * 4).map(|v| v as i32 as i64),
                _ => None,
            };
            match v {
                Some(v) => out.push(v),
                None => return Vec::new(),
            }
        }
        out
    }

    fn tag(&self, entries: &[Entry], tag: u16) -> Option<Vec<i64>> {
        entries
            .iter()
            .find(|e| e.tag == tag)
            .map(|e| self.values(e))
            .filter(|v| !v.is_empty())
    }

    fn tag1(&self, entries: &[Entry], tag: u16) -> Option<i64> {
        self.tag(entries, tag).and_then(|v| v.into_iter().next())
    }

    /// IFD offsets of every page, in chain order. Cycle-safe: a
    /// next-IFD pointer that revisits an offset (or runs past
    /// [`MAX_PAGES`]) ends the chain instead of looping.
    fn page_offsets(&self, ifd0: usize) -> Vec<usize> {
        let mut seen: Vec<usize> = Vec::new();
        let mut at = ifd0;
        while at != 0 && seen.len() < MAX_PAGES && !seen.contains(&at) {
            seen.push(at);
            match self.ifd(at) {
                Ok((_, next)) => at = next,
                Err(_) => break,
            }
        }
        if seen.is_empty() {
            seen.push(ifd0);
        }
        seen
    }

    fn page_ifd(&self, ifd0: usize, page: usize) -> Result<(Vec<Entry>, usize), String> {
        let offsets = self.page_offsets(ifd0);
        let at = offsets.get(page).copied().ok_or_else(|| {
            format!(
                "TIFF has {} page(s); page {} does not exist",
                offsets.len(),
                page + 1
            )
        })?;
        let (entries, _) = self.ifd(at)?;
        Ok((entries, offsets.len()))
    }
}

// ------------------------------------------------------------------
// Header model
// ------------------------------------------------------------------

struct Header {
    width: u32,
    height: u32,
    bits: Vec<u16>,
    compression: u16,
    photometric: u16,
    spp: usize,
    planar: u16,
    fill_order: u16,
    predictor: u16,
    sample_format: Vec<u16>,
    extra_samples: Vec<u16>,
    color_map: Vec<u16>,
    rows_per_strip: u32,
    tile: Option<(u32, u32)>, // (tile width, tile length)
    offsets: Vec<u64>,
    byte_counts: Vec<u64>,
}

fn header(t: &Tiff, entries: &[Entry]) -> Result<Header, String> {
    let width = t
        .tag1(entries, 256)
        .filter(|&v| v > 0)
        .ok_or("TIFF is missing ImageWidth")? as u32;
    let height = t
        .tag1(entries, 257)
        .filter(|&v| v > 0)
        .ok_or("TIFF is missing ImageLength")? as u32;
    if width as u64 * height as u64 > MAX_PIXELS {
        return Err(format!(
            "TIFF is {width}x{height}, over the {}-megapixel decode cap",
            MAX_PIXELS / (1024 * 1024)
        ));
    }
    let spp = t.tag1(entries, 277).unwrap_or(1);
    if !(1..=8).contains(&spp) {
        return Err(format!("TIFF SamplesPerPixel {spp} is not supported (1-8)"));
    }
    let spp = spp as usize;
    let mut bits: Vec<u16> = t
        .tag(entries, 258)
        .map(|v| v.iter().map(|&x| x.clamp(0, 64) as u16).collect())
        .unwrap_or_else(|| vec![1]);
    if bits.len() == 1 && spp > 1 {
        bits = vec![bits[0]; spp];
    }
    if bits.len() < spp || bits.iter().any(|&b| b == 0) {
        return Err("TIFF BitsPerSample does not cover every sample".into());
    }
    bits.truncate(spp);
    let compression = t.tag1(entries, 259).unwrap_or(1) as u16;
    let photometric = t
        .tag1(entries, 262)
        .ok_or("TIFF is missing PhotometricInterpretation")? as u16;
    let planar = t.tag1(entries, 284).unwrap_or(1) as u16;
    if planar != 1 && planar != 2 {
        return Err(format!(
            "TIFF PlanarConfiguration {planar} is not supported"
        ));
    }
    let mut sample_format: Vec<u16> = t
        .tag(entries, 339)
        .map(|v| v.iter().map(|&x| x as u16).collect())
        .unwrap_or_else(|| vec![1]);
    if sample_format.len() == 1 && spp > 1 {
        sample_format = vec![sample_format[0]; spp];
    }
    sample_format.resize(spp, 1);
    for (i, &fmt) in sample_format.iter().enumerate() {
        match fmt {
            1 | 2 | 4 => {}
            3 if matches!(bits[i], 16 | 32 | 64) => {}
            3 => {
                return Err(format!(
                    "TIFF float samples of {} bits are not supported",
                    bits[i]
                ))
            }
            other => return Err(format!("TIFF SampleFormat {other} is not supported")),
        }
    }
    let extra_samples: Vec<u16> = t
        .tag(entries, 338)
        .map(|v| v.iter().map(|&x| x as u16).collect())
        .unwrap_or_default();
    let color_map: Vec<u16> = t
        .tag(entries, 320)
        .map(|v| v.iter().map(|&x| x.clamp(0, 65535) as u16).collect())
        .unwrap_or_default();
    let tile = match (t.tag1(entries, 322), t.tag1(entries, 323)) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            if w > MAX_TILE_DIM as i64 || h > MAX_TILE_DIM as i64 {
                return Err(format!(
                    "TIFF tile {w}x{h} exceeds the {MAX_TILE_DIM} tile-dimension cap"
                ));
            }
            Some((w as u32, h as u32))
        }
        _ => None,
    };
    let (off_tag, count_tag) = if tile.is_some() {
        (324, 325) // TileOffsets / TileByteCounts
    } else {
        (273, 279) // StripOffsets / StripByteCounts
    };
    let offsets: Vec<u64> = t
        .tag(entries, off_tag)
        .map(|v| v.iter().map(|&x| x.max(0) as u64).collect())
        .unwrap_or_default();
    if offsets.is_empty() {
        return Err(if tile.is_some() {
            "TIFF is missing TileOffsets".into()
        } else {
            "TIFF is missing StripOffsets".into()
        });
    }
    let byte_counts: Vec<u64> = t
        .tag(entries, count_tag)
        .map(|v| v.iter().map(|&x| x.max(0) as u64).collect())
        .unwrap_or_default();
    let rows_per_strip = t
        .tag1(entries, 278)
        .map(|v| if v <= 0 { height } else { v as u32 })
        .unwrap_or(height);
    Ok(Header {
        width,
        height,
        bits,
        compression,
        photometric,
        spp,
        planar,
        fill_order: t.tag1(entries, 266).unwrap_or(1) as u16,
        predictor: t.tag1(entries, 317).unwrap_or(1) as u16,
        sample_format,
        extra_samples,
        color_map,
        rows_per_strip: rows_per_strip.max(1),
        tile,
        offsets,
        byte_counts,
    })
}

/// Facts about the first page without decoding pixels.
pub fn tiff_info(data: &[u8]) -> Result<TiffInfo, String> {
    tiff_page_info(data, 0)
}

/// Facts about page `page` (zero-based) without decoding pixels.
/// Errors by name when the page does not exist.
pub fn tiff_page_info(data: &[u8], page: usize) -> Result<TiffInfo, String> {
    let (t, ifd0) = Tiff::open(data)?;
    let (entries, pages) = t.page_ifd(ifd0, page)?;
    let h = header(&t, &entries)?;
    Ok(TiffInfo {
        width: h.width,
        height: h.height,
        page,
        pages,
        compression: compression_name(h.compression),
        photometric: photometric_name(h.photometric),
        bits_per_sample: h.bits,
        samples_per_pixel: h.spp as u16,
        tiled: h.tile.is_some(),
    })
}

// ------------------------------------------------------------------
// Segment decompression
// ------------------------------------------------------------------

fn decompress(compression: u16, raw: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    match compression {
        1 => {
            if raw.len() < expected {
                return Err(format!(
                    "TIFF strip is truncated ({} of {expected} bytes)",
                    raw.len()
                ));
            }
            Ok(raw[..expected].to_vec())
        }
        32773 => packbits(raw, expected),
        5 => lzw(raw, expected),
        // Adobe Deflate (8) and Deflate (32946) are both zlib
        // streams in files writers actually produce (libtiff and
        // Pillow agree). Inflate with the render crate's own
        // decoder, capped at the segment's expected size so a
        // hostile strip cannot expand past its declared geometry.
        8 | 32946 => {
            let out = render::image::inflate_zlib_limited(raw, expected)
                .map_err(|e| format!("TIFF Deflate strip is corrupt: {e}"))?;
            if out.len() < expected {
                return Err(format!(
                    "TIFF Deflate strip is truncated ({} of {expected} bytes)",
                    out.len()
                ));
            }
            Ok(out)
        }
        other => Err(format!(
            "TIFF {} compression ({other}) is not supported yet \
             (supported: uncompressed, LZW, PackBits, Deflate)",
            compression_name(other)
        )),
    }
}

fn packbits(raw: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(expected)
        .map_err(|_| "TIFF segment is too large to decode".to_string())?;
    let mut i = 0usize;
    while out.len() < expected {
        let Some(&head) = raw.get(i) else {
            return Err("TIFF PackBits stream ended early".into());
        };
        i += 1;
        match head as i8 {
            -128 => {} // no-op
            n @ -127..=-1 => {
                let byte = *raw.get(i).ok_or("TIFF PackBits stream ended early")?;
                i += 1;
                let run = (1 - n as isize) as usize;
                if out.len() + run > expected {
                    return Err("TIFF PackBits stream overruns the segment".into());
                }
                out.resize(out.len() + run, byte);
            }
            n => {
                let run = n as usize + 1;
                let chunk = raw
                    .get(i..i + run)
                    .ok_or("TIFF PackBits stream ended early")?;
                if out.len() + run > expected {
                    return Err("TIFF PackBits stream overruns the segment".into());
                }
                out.extend_from_slice(chunk);
                i += run;
            }
        }
    }
    Ok(out)
}

/// TIFF LZW: MSB-first codes, ClearCode 256, EOI 257, first free
/// entry 258, code width grows one code earlier than GIF ("early
/// change"), table resets on ClearCode and stops growing at 4096.
fn lzw(raw: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    struct Bits<'a> {
        data: &'a [u8],
        pos: usize, // bit position
    }
    impl Bits<'_> {
        fn read(&mut self, width: u32) -> Option<u32> {
            if self.pos + width as usize > self.data.len() * 8 {
                return None;
            }
            let mut v = 0u32;
            for _ in 0..width {
                let byte = self.data[self.pos / 8];
                let bit = (byte >> (7 - (self.pos % 8))) & 1;
                v = (v << 1) | bit as u32;
                self.pos += 1;
            }
            Some(v)
        }
    }

    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(expected)
        .map_err(|_| "TIFF segment is too large to decode".to_string())?;
    // Dictionary as prefix/suffix chains; literals 0..=255.
    let mut prefix = [-1i32; 4096];
    let mut suffix = [0u8; 4096];
    let mut length = [1u16; 4096];
    for i in 0..256 {
        suffix[i] = i as u8;
    }
    let first_byte = |prefix: &[i32; 4096], suffix: &[u8; 4096], mut code: usize| -> u8 {
        while prefix[code] >= 0 {
            code = prefix[code] as usize;
        }
        suffix[code]
    };

    let mut bits = Bits { data: raw, pos: 0 };
    let mut code_size = 9u32;
    let mut next = 258usize;
    let mut prev: Option<usize> = None;
    let mut stack: Vec<u8> = Vec::with_capacity(4096);

    while out.len() < expected {
        let Some(code) = bits.read(code_size) else {
            return Err("TIFF LZW stream ended early".into());
        };
        let code = code as usize;
        if code == 256 {
            code_size = 9;
            next = 258;
            prev = None;
            continue;
        }
        if code == 257 {
            break;
        }
        let Some(prev_code) = prev else {
            // First code after a clear must be a literal.
            if code > 255 {
                return Err("TIFF LZW stream starts with a non-literal code".into());
            }
            out.push(code as u8);
            prev = Some(code);
            continue;
        };
        // Entry to emit: an existing code, or prev + its first byte
        // (the KwKwK case, code == next free entry).
        let (entry, extra): (usize, Option<u8>) = if code < next {
            (code, None)
        } else if code == next {
            (prev_code, Some(first_byte(&prefix, &suffix, prev_code)))
        } else {
            return Err(format!("TIFF LZW code {code} exceeds the dictionary"));
        };
        let entry_first = first_byte(&prefix, &suffix, entry);
        if out.len() + length[entry] as usize + extra.is_some() as usize > expected {
            return Err("TIFF LZW stream overruns the segment".into());
        }
        stack.clear();
        let mut cur = entry;
        loop {
            stack.push(suffix[cur]);
            if prefix[cur] < 0 {
                break;
            }
            cur = prefix[cur] as usize;
        }
        out.extend(stack.iter().rev());
        if let Some(b) = extra {
            out.push(b);
        }
        if next < 4096 {
            prefix[next] = prev_code as i32;
            suffix[next] = entry_first;
            length[next] = length[prev_code] + 1;
            next += 1;
            // Early change: widen when the next free entry reaches
            // one below the current width's limit.
            if next == (1usize << code_size) - 1 && code_size < 12 {
                code_size += 1;
            }
        }
        prev = Some(code);
    }
    if out.len() != expected {
        return Err(format!(
            "TIFF LZW stream produced {} of {expected} bytes",
            out.len()
        ));
    }
    Ok(out)
}

// ------------------------------------------------------------------
// Sample unpacking
// ------------------------------------------------------------------

/// Raw sample bit patterns of one segment row. `channels` lists the
/// sample index of each value in the row (chunky: repeating
/// 0..spp, planar: the plane index).
fn unpack_row(
    row: &[u8],
    count: usize,
    bits: &[u16],
    channels: &[usize],
    le: bool,
    fill_order: u16,
) -> Vec<u64> {
    let mut out = Vec::with_capacity(count);
    let mut bit_pos = 0usize; // for sub-byte / non-multiple widths
    let mut byte_pos = 0usize; // for byte-multiple widths
    for i in 0..count {
        let b = bits[channels[i % channels.len()]] as usize;
        let value = if b % 8 == 0 {
            let n = b / 8;
            let mut v = 0u64;
            for k in 0..n {
                let byte = row.get(byte_pos + k).copied().unwrap_or(0) as u64;
                if le {
                    v |= byte << (8 * k);
                } else {
                    v = (v << 8) | byte;
                }
            }
            byte_pos += n;
            bit_pos = byte_pos * 8;
            v
        } else if fill_order == 2 && b < 8 {
            // Lower column values in lower-order bits of each byte.
            let mut v = 0u64;
            for k in 0..b {
                let byte = row.get(bit_pos / 8).copied().unwrap_or(0);
                let bit = (byte >> (bit_pos % 8)) & 1;
                v |= (bit as u64) << k;
                bit_pos += 1;
            }
            byte_pos = bit_pos.div_ceil(8);
            v
        } else {
            let mut v = 0u64;
            for _ in 0..b {
                let byte = row.get(bit_pos / 8).copied().unwrap_or(0);
                let bit = (byte >> (7 - (bit_pos % 8))) & 1;
                v = (v << 1) | bit as u64;
                bit_pos += 1;
            }
            byte_pos = bit_pos.div_ceil(8);
            v
        };
        out.push(value);
    }
    out
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1f) as i32;
    let frac = (bits & 0x3ff) as u32;
    let v = if exp == 0 {
        (frac as f32) * (1.0 / 1024.0) * (1.0 / 16384.0)
    } else if exp == 31 {
        if frac == 0 {
            f32::INFINITY
        } else {
            f32::NAN
        }
    } else {
        (1.0 + frac as f32 / 1024.0) * (2.0f32).powi(exp - 15)
    };
    if sign == 1 {
        -v
    } else {
        v
    }
}

/// Normalise a raw sample to 0..=65535.
fn normalize(raw: u64, bits: u16, format: u16) -> u16 {
    let unit: f64 = match format {
        3 => {
            let v = match bits {
                16 => half_to_f32(raw as u16) as f64,
                32 => f32::from_bits(raw as u32) as f64,
                _ => f64::from_bits(raw),
            };
            if v.is_nan() {
                0.0
            } else {
                v.clamp(0.0, 1.0)
            }
        }
        2 => {
            // Sign-extend from `bits`, map [min, max] onto [0, 1].
            let shift = 64 - bits as u32;
            let signed = ((raw << shift) as i64) >> shift;
            let min = -(1i64 << (bits - 1).min(62));
            let max = (1i64 << (bits - 1).min(62)) - 1;
            (signed - min) as f64 / (max - min) as f64
        }
        _ => {
            let max = if bits >= 64 {
                u64::MAX as f64
            } else {
                ((1u64 << bits) - 1) as f64
            };
            raw as f64 / max
        }
    };
    (unit.clamp(0.0, 1.0) * 65535.0).round() as u16
}

fn to_u8(v: u16) -> u32 {
    // High byte, matching libtiff-ecosystem handling of 16-bit
    // samples and ColorMap entries (writers commonly store an
    // 8-bit value shifted left 8; rescaling would darken it by 1).
    (v >> 8) as u32
}

// ------------------------------------------------------------------
// Decode
// ------------------------------------------------------------------

/// Decode the first page of a TIFF to ARGB8888.
pub fn decode_tiff(data: &[u8]) -> Result<Image, String> {
    decode_tiff_page(data, 0)
}

/// Decode page `page` (zero-based) of a TIFF to ARGB8888. Each
/// page carries its own geometry/compression/photometric, so a
/// scanned-document TIFF whose pages differ still decodes page
/// by page; a page past the end of the IFD chain is a named
/// error, never a wrap to page 0.
pub fn decode_tiff_page(data: &[u8], page: usize) -> Result<Image, String> {
    let (t, ifd0) = Tiff::open(data)?;
    let (entries, _) = t.page_ifd(ifd0, page)?;
    let h = header(&t, &entries)?;
    match h.photometric {
        0 | 1 => {}
        2 if h.spp >= 3 => {}
        2 => return Err("TIFF RGB image has fewer than 3 samples".into()),
        3 => {
            let need = 3usize << h.bits[0].min(16);
            if h.bits[0] > 16 || h.color_map.len() < need {
                return Err("TIFF palette image has a missing or short ColorMap".into());
            }
        }
        5 if h.spp >= 4 => {}
        5 => return Err("TIFF CMYK image has fewer than 4 samples".into()),
        other => {
            return Err(format!(
                "TIFF {} photometric ({other}) is not supported yet \
                 (supported: grayscale, RGB, palette, CMYK)",
                photometric_name(other)
            ))
        }
    }
    if h.predictor == 3 {
        return Err("TIFF floating-point predictor (317=3) is not supported yet".into());
    }
    if h.predictor != 1 && h.predictor != 2 {
        return Err(format!("TIFF Predictor {} is not supported", h.predictor));
    }

    let (w, ht, spp) = (h.width as usize, h.height as usize, h.spp);
    if (w as u64) * (ht as u64) * (spp as u64) > MAX_TOTAL_SAMPLES {
        return Err(format!(
            "TIFF is {}x{} with {spp} samples/pixel, over the aggregate sample cap",
            h.width, h.height
        ));
    }
    // Normalised samples, w*h*spp.
    let mut samples: Vec<u16> = Vec::new();
    samples
        .try_reserve_exact(w * ht * spp)
        .map_err(|_| "TIFF is too large to decode".to_string())?;
    samples.resize(w * ht * spp, 0);

    // Segment grid: (x0, y0, seg_w, seg_h, plane) per segment index.
    let planes = if h.planar == 2 { spp } else { 1 };
    let (seg_w, seg_h, across, down) = match h.tile {
        Some((tw, th)) => (
            tw as usize,
            th as usize,
            w.div_ceil(tw as usize),
            ht.div_ceil(th as usize),
        ),
        None => (
            w,
            h.rows_per_strip as usize,
            1,
            ht.div_ceil(h.rows_per_strip as usize),
        ),
    };
    let per_plane = across * down;
    let total_segments = per_plane * planes;
    if h.offsets.len() < total_segments {
        return Err(format!(
            "TIFF has {} segment offsets for {total_segments} segments",
            h.offsets.len()
        ));
    }

    for seg in 0..total_segments {
        let plane = seg / per_plane;
        let within = seg % per_plane;
        let (gx, gy) = (within % across, within / across);
        let x0 = gx * seg_w;
        let y0 = gy * seg_h;
        // Rows actually stored: tiles are padded to full tile size,
        // the last strip may be short.
        let stored_rows = if h.tile.is_some() {
            seg_h
        } else {
            seg_h.min(ht - y0)
        };
        let channels: Vec<usize> = if h.planar == 2 {
            vec![plane]
        } else {
            (0..spp).collect()
        };
        let row_bits: u64 = if h.planar == 2 {
            seg_w as u64 * h.bits[plane] as u64
        } else {
            seg_w as u64 * h.bits.iter().map(|&b| b as u64).sum::<u64>()
        };
        let row_bytes = row_bits.div_ceil(8);
        let expected = row_bytes
            .checked_mul(stored_rows as u64)
            .filter(|&n| n <= MAX_SEGMENT_BYTES)
            .ok_or("TIFF segment is too large to decode")? as usize;
        let offset = h.offsets[seg] as usize;
        let declared = h.byte_counts.get(seg).copied().unwrap_or(0) as usize;
        let available = data.len().saturating_sub(offset);
        let take = if declared == 0 {
            available
        } else if h.compression == 1 && declared < expected {
            // Some writers under-report uncompressed byte counts;
            // the pixels are there, use them.
            expected.min(available)
        } else {
            declared.min(available)
        };
        let raw = data
            .get(offset..offset + take)
            .ok_or("TIFF segment offset is outside the file")?;
        let bytes = decompress(h.compression, raw, expected)?;
        let row_bytes = row_bytes as usize;
        let values_per_row = seg_w * channels.len();
        for r in 0..stored_rows {
            let y = y0 + r;
            if y >= ht {
                break;
            }
            let row = &bytes[r * row_bytes..(r + 1) * row_bytes];
            // Only columns inside the image are unpacked: tile
            // padding past the right edge is attacker-declared
            // width that must not size the row allocation.
            let needed = values_per_row.min(w.saturating_sub(x0) * channels.len());
            let mut raw_row = unpack_row(row, needed, &h.bits, &channels, t.le, h.fill_order);
            if h.predictor == 2 {
                // Horizontal differencing, modulo 2^bits per channel.
                let stride = channels.len();
                for i in stride..raw_row.len() {
                    let ch = channels[i % stride];
                    let bits = h.bits[ch] as u32;
                    let mask = if bits >= 64 {
                        u64::MAX
                    } else {
                        (1u64 << bits) - 1
                    };
                    raw_row[i] = raw_row[i].wrapping_add(raw_row[i - stride]) & mask;
                }
            }
            for (i, &raw_v) in raw_row.iter().enumerate() {
                let x = x0 + i / channels.len();
                if x >= w {
                    continue;
                }
                let ch = channels[i % channels.len()];
                samples[(y * w + x) * spp + ch] = normalize(raw_v, h.bits[ch], h.sample_format[ch]);
            }
        }
    }

    // Compose ARGB. First extra sample (if any) is alpha.
    let color_channels = match h.photometric {
        0 | 1 | 3 => 1,
        2 => 3,
        5 => 4,
        _ => unreachable!(),
    };
    let alpha_at = if spp > color_channels {
        Some(color_channels)
    } else {
        None
    };
    let premultiplied = h.extra_samples.first() == Some(&1);
    let mut pixels: Vec<u32> = Vec::new();
    pixels
        .try_reserve_exact(w * ht)
        .map_err(|_| "TIFF is too large to decode".to_string())?;
    for px in samples.chunks_exact(spp) {
        let alpha = alpha_at.map(|i| px[i]).unwrap_or(65535);
        let unpremultiply = |v: u16| -> u16 {
            if premultiplied && alpha > 0 && alpha < 65535 {
                ((v as u32 * 65535) / alpha as u32).min(65535) as u16
            } else {
                v
            }
        };
        let (r, g, b) = match h.photometric {
            0 => {
                let v = 65535 - unpremultiply(px[0]);
                (v, v, v)
            }
            1 => {
                let v = unpremultiply(px[0]);
                (v, v, v)
            }
            2 => (
                unpremultiply(px[0]),
                unpremultiply(px[1]),
                unpremultiply(px[2]),
            ),
            3 => {
                // Recover the palette index from the normalised value.
                let max = ((1u32 << h.bits[0]) - 1) as u32;
                let idx = ((px[0] as u32 * max + 32767) / 65535) as usize;
                let n = 1usize << h.bits[0];
                (
                    h.color_map[idx],
                    h.color_map[n + idx],
                    h.color_map[2 * n + idx],
                )
            }
            5 => {
                // Spec: 0 = maximum ink. r = max(0, c + k - full).
                let (c, m, y, k) = (px[0] as i32, px[1] as i32, px[2] as i32, px[3] as i32);
                (
                    (c + k - 65535).max(0) as u16,
                    (m + k - 65535).max(0) as u16,
                    (y + k - 65535).max(0) as u16,
                )
            }
            _ => unreachable!(),
        };
        pixels.push((to_u8(alpha) << 24) | (to_u8(r) << 16) | (to_u8(g) << 8) | to_u8(b));
    }
    Ok(Image::new(h.width, h.height, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal TIFF builder for fixtures: tags (shorts and longs),
    /// segment payloads; Strip/Tile offset+count tags are inserted.
    /// `tile` selects TileOffsets (324/325) over StripOffsets (273/279).
    fn build(
        le: bool,
        shorts: Vec<(u16, Vec<u16>)>,
        longs: Vec<(u16, Vec<u32>)>,
        segments: &[&[u8]],
        tile: bool,
    ) -> Vec<u8> {
        let (off_tag, count_tag) = if tile { (324, 325) } else { (273, 279) };
        // Layout: header(8) IFD, external values, segments. Two passes
        // because segment offsets depend on the external-value size.
        let mut seg_offsets = vec![0u32; segments.len()];
        for _ in 0..2 {
            let mut tags: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new(); // tag,type,count,bytes
            let enc16 = |vals: &[u16]| -> Vec<u8> {
                vals.iter()
                    .flat_map(|v| if le { v.to_le_bytes() } else { v.to_be_bytes() })
                    .collect()
            };
            let enc32 = |vals: &[u32]| -> Vec<u8> {
                vals.iter()
                    .flat_map(|v| if le { v.to_le_bytes() } else { v.to_be_bytes() })
                    .collect()
            };
            for (tag, vals) in &shorts {
                tags.push((*tag, 3, vals.len() as u32, enc16(vals)));
            }
            for (tag, vals) in &longs {
                tags.push((*tag, 4, vals.len() as u32, enc32(vals)));
            }
            tags.push((off_tag, 4, segments.len() as u32, enc32(&seg_offsets)));
            let counts: Vec<u32> = segments.iter().map(|s| s.len() as u32).collect();
            tags.push((count_tag, 4, counts.len() as u32, enc32(&counts)));
            tags.sort_by_key(|t| t.0);
            let ifd_len = 2 + tags.len() * 12 + 4;
            let ext_at = 8 + ifd_len;
            let mut ext_len = 0usize;
            for (_, _, _, bytes) in &tags {
                if bytes.len() > 4 {
                    ext_len += bytes.len() + (bytes.len() % 2);
                }
            }
            let mut at = ext_at + ext_len;
            let mut new_offsets = Vec::new();
            for seg in segments {
                new_offsets.push(at as u32);
                at += seg.len() + (seg.len() % 2);
            }
            if new_offsets == seg_offsets {
                // Emit.
                let mut out: Vec<u8> = Vec::new();
                let p16 = |out: &mut Vec<u8>, v: u16| {
                    out.extend(if le { v.to_le_bytes() } else { v.to_be_bytes() })
                };
                let p32 = |out: &mut Vec<u8>, v: u32| {
                    out.extend(if le { v.to_le_bytes() } else { v.to_be_bytes() })
                };
                out.extend(if le { b"II" as &[u8] } else { b"MM" });
                p16(&mut out, 42);
                p32(&mut out, 8);
                p16(&mut out, tags.len() as u16);
                let mut ext_cursor = ext_at;
                let mut ext_blob: Vec<u8> = Vec::new();
                for (tag, typ, count, bytes) in &tags {
                    p16(&mut out, *tag);
                    p16(&mut out, *typ);
                    p32(&mut out, *count);
                    if bytes.len() <= 4 {
                        let mut field = bytes.clone();
                        field.resize(4, 0);
                        out.extend(field);
                    } else {
                        p32(&mut out, ext_cursor as u32);
                        ext_blob.extend(bytes);
                        if bytes.len() % 2 == 1 {
                            ext_blob.push(0);
                        }
                        ext_cursor += bytes.len() + (bytes.len() % 2);
                    }
                }
                p32(&mut out, 0); // next IFD
                out.extend(ext_blob);
                for seg in segments {
                    out.extend(*seg);
                    if seg.len() % 2 == 1 {
                        out.push(0);
                    }
                }
                return out;
            }
            seg_offsets = new_offsets;
        }
        unreachable!()
    }

    fn rgb_tags(w: u32, h: u32) -> (Vec<(u16, Vec<u16>)>, Vec<(u16, Vec<u32>)>) {
        (
            vec![
                (258, vec![8, 8, 8]),
                (259, vec![1]),
                (262, vec![2]),
                (277, vec![3]),
                (284, vec![1]),
            ],
            vec![(256, vec![w]), (257, vec![h]), (278, vec![h])],
        )
    }

    #[test]
    fn little_endian_rgb_strips() {
        let (shorts, longs) = rgb_tags(2, 2);
        let px: &[u8] = &[255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30];
        let data = build(true, shorts, longs, &[px], false);
        assert!(is_tiff(&data));
        let img = decode_tiff(&data).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(
            img.pixels,
            vec![0xffff_0000, 0xff00_ff00, 0xff00_00ff, 0xff0a_141e]
        );
        let info = tiff_info(&data).unwrap();
        assert_eq!(info.pages, 1);
        assert_eq!(info.compression, "Uncompressed");
        assert_eq!(info.summary(), "Raw · RGB · 8-bit");
        assert_eq!(info.photometric, "RGB");
        assert!(!info.tiled);
    }

    #[test]
    fn big_endian_gray16_and_white_is_zero() {
        // 3x1, 16-bit big-endian samples 0, 32768, 65535.
        let strip: &[u8] = &[0x00, 0x00, 0x80, 0x00, 0xff, 0xff];
        let data = build(
            false,
            vec![
                (258, vec![16]),
                (259, vec![1]),
                (262, vec![1]),
                (277, vec![1]),
            ],
            vec![(256, vec![3]), (257, vec![1])],
            &[strip],
            false,
        );
        let img = decode_tiff(&data).unwrap();
        assert_eq!(img.pixels, vec![0xff00_0000, 0xff80_8080, 0xffff_ffff]);
        // Same bytes, WhiteIsZero inverts.
        let data = build(
            false,
            vec![
                (258, vec![16]),
                (259, vec![1]),
                (262, vec![0]),
                (277, vec![1]),
            ],
            vec![(256, vec![3]), (257, vec![1])],
            &[strip],
            false,
        );
        let img = decode_tiff(&data).unwrap();
        assert_eq!(img.pixels, vec![0xffff_ffff, 0xff7f_7f7f, 0xff00_0000]);
    }

    #[test]
    fn one_bit_fill_orders() {
        // 8x1 bilevel: pixels 1 0 1 1 0 0 0 1.
        let shorts = |fill: u16| {
            vec![
                (258, vec![1]),
                (259, vec![1]),
                (262, vec![1]),
                (266, vec![fill]),
                (277, vec![1]),
            ]
        };
        let longs = vec![(256, vec![8]), (257, vec![1])];
        let msb = build(true, shorts(1), longs.clone(), &[&[0b1011_0001]], false);
        let img = decode_tiff(&msb).unwrap();
        let expect: Vec<u32> = [1, 0, 1, 1, 0, 0, 0, 1]
            .iter()
            .map(|&v| if v == 1 { 0xffff_ffff } else { 0xff00_0000 })
            .collect();
        assert_eq!(img.pixels, expect);
        // FillOrder 2 stores the same row LSB-first.
        let lsb = build(true, shorts(2), longs, &[&[0b1000_1101]], false);
        assert_eq!(decode_tiff(&lsb).unwrap().pixels, expect);
    }

    #[test]
    fn palette_with_alpha() {
        // 2x1 palette+alpha: index 1 (green), index 2 (blue, half alpha).
        let mut cmap = vec![0u16; 3 * 256];
        cmap[1 + 256] = 65535; // index1 green
        cmap[2 + 512] = 65535; // index2 blue
        let data = build(
            true,
            vec![
                (258, vec![8, 8]),
                (259, vec![1]),
                (262, vec![3]),
                (277, vec![2]),
                (320, cmap),
                (338, vec![2]),
            ],
            vec![(256, vec![2]), (257, vec![1])],
            &[&[1, 255, 2, 128]],
            false,
        );
        let img = decode_tiff(&data).unwrap();
        assert_eq!(img.pixels, vec![0xff00_ff00, 0x8000_00ff]);
    }

    #[test]
    fn cmyk_spec_inversion() {
        // Stored 0 = max ink: (7,5,13,255) is RGB (7,5,13) with no K ink;
        // (0,0,0,0) is full ink everywhere = black; all-255 is white.
        let data = build(
            true,
            vec![
                (258, vec![8, 8, 8, 8]),
                (259, vec![1]),
                (262, vec![5]),
                (277, vec![4]),
            ],
            vec![(256, vec![3]), (257, vec![1])],
            &[&[7, 5, 13, 255, 0, 0, 0, 0, 255, 255, 255, 255]],
            false,
        );
        let img = decode_tiff(&data).unwrap();
        assert_eq!(img.pixels, vec![0xff07_050d, 0xff00_0000, 0xffff_ffff]);
    }

    #[test]
    fn planar_and_tiles() {
        // Planar RGB 2x1: three one-channel strips.
        let (mut shorts, longs) = rgb_tags(2, 1);
        shorts.retain(|(t, _)| *t != 284);
        shorts.push((284, vec![2]));
        let data = build(true, shorts, longs, &[&[255, 0], &[0, 255], &[0, 0]], false);
        assert_eq!(
            decode_tiff(&data).unwrap().pixels,
            vec![0xffff_0000, 0xff00_ff00]
        );

        // Tiled gray 20x20, 16x16 tiles (padded), value = x + y.
        let mut tiles: Vec<Vec<u8>> = Vec::new();
        for ty in 0..2 {
            for tx in 0..2 {
                let mut tile = Vec::new();
                for r in 0..16 {
                    for c in 0..16 {
                        tile.push(((tx * 16 + c) + (ty * 16 + r)) as u8);
                    }
                }
                tiles.push(tile);
            }
        }
        let segs: Vec<&[u8]> = tiles.iter().map(|t| t.as_slice()).collect();
        let data = build(
            true,
            vec![
                (258, vec![8]),
                (259, vec![1]),
                (262, vec![1]),
                (277, vec![1]),
            ],
            vec![
                (256, vec![20]),
                (257, vec![20]),
                (322, vec![16]),
                (323, vec![16]),
            ],
            &segs,
            true,
        );
        let img = decode_tiff(&data).unwrap();
        assert!(tiff_info(&data).unwrap().tiled);
        assert_eq!(img.pixel(19, 19), 0xff26_2626); // 38
        assert_eq!(img.pixel(16, 0), 0xff10_1010);
        assert_eq!(img.pixel(0, 16), 0xff10_1010);
    }

    #[test]
    fn packbits_and_predictor() {
        // PackBits gray 6x1: repeat 0x40 four times, then literals 1,2.
        let data = build(
            true,
            vec![
                (258, vec![8]),
                (259, vec![32773]),
                (262, vec![1]),
                (277, vec![1]),
            ],
            vec![(256, vec![6]), (257, vec![1])],
            &[&[0xFD, 0x40, 0x01, 1, 2]], // -3 => 4 repeats; 1 => 2 literals
            false,
        );
        let img = decode_tiff(&data).unwrap();
        assert_eq!(img.pixel(0, 0), 0xff40_4040);
        assert_eq!(img.pixel(5, 0), 0xff02_0202);

        // Predictor 2 on RGB: stored deltas reconstruct the row.
        let (mut shorts, longs) = rgb_tags(3, 1);
        shorts.push((317, vec![2]));
        // Pixels (10,20,30) (15,25,40) (15,30,40): deltas per channel.
        let strip: &[u8] = &[10, 20, 30, 5, 5, 10, 0, 5, 0];
        let data = build(true, shorts, longs, &[strip], false);
        assert_eq!(
            decode_tiff(&data).unwrap().pixels,
            vec![0xff0a_141e, 0xff0f_1928, 0xff0f_1e28]
        );
    }

    /// Tiny TIFF-LZW encoder for fixtures (literal/dictionary codes,
    /// early-change width growth mirroring the decoder contract).
    fn lzw_encode(data: &[u8]) -> Vec<u8> {
        use std::collections::HashMap;
        let mut out_bits: Vec<bool> = Vec::new();
        let push = |code: u32, width: u32, out_bits: &mut Vec<bool>| {
            for i in (0..width).rev() {
                out_bits.push((code >> i) & 1 == 1);
            }
        };
        let mut table: HashMap<Vec<u8>, u32> = (0..256u32).map(|i| (vec![i as u8], i)).collect();
        let mut next = 258u32;
        let mut width = 9u32;
        push(256, width, &mut out_bits);
        let mut cur: Vec<u8> = Vec::new();
        for &byte in data {
            let mut trial = cur.clone();
            trial.push(byte);
            if table.contains_key(&trial) {
                cur = trial;
            } else {
                push(table[&cur], width, &mut out_bits);
                if next < 4096 {
                    table.insert(trial, next);
                    next += 1;
                    // Encoder widens when the next assignable code no
                    // longer fits; decoder early-change compensates.
                    if next == (1 << width) && width < 12 {
                        width += 1;
                    }
                }
                cur = vec![byte];
            }
        }
        if !cur.is_empty() {
            push(table[&cur], width, &mut out_bits);
        }
        push(257, width, &mut out_bits);
        let mut out = vec![0u8; out_bits.len().div_ceil(8)];
        for (i, bit) in out_bits.iter().enumerate() {
            if *bit {
                out[i / 8] |= 1 << (7 - (i % 8));
            }
        }
        out
    }

    #[test]
    fn lzw_round_trip_grows_past_9_bits() {
        // 64x64 gray gradient: enough dictionary growth to widen codes.
        let raw: Vec<u8> = (0..64 * 64)
            .map(|i| ((i % 64) * 3 + (i / 64)) as u8)
            .collect();
        let encoded = lzw_encode(&raw);
        assert!(encoded.len() < raw.len());
        let data = build(
            true,
            vec![
                (258, vec![8]),
                (259, vec![5]),
                (262, vec![1]),
                (277, vec![1]),
            ],
            vec![(256, vec![64]), (257, vec![64])],
            &[&encoded],
            false,
        );
        let img = decode_tiff(&data).unwrap();
        for (i, &v) in raw.iter().enumerate() {
            let expect = 0xff00_0000 | (v as u32) << 16 | (v as u32) << 8 | v as u32;
            assert_eq!(img.pixels[i], expect, "pixel {i}");
        }
        assert_eq!(tiff_info(&data).unwrap().compression, "LZW");
    }

    #[test]
    fn float_and_signed_samples() {
        // Float32 gray: 0.0, 0.5, 1.0, 2.0 (clamped).
        let mut strip = Vec::new();
        for v in [0.0f32, 0.5, 1.0, 2.0] {
            strip.extend(v.to_le_bytes());
        }
        let data = build(
            true,
            vec![
                (258, vec![32]),
                (259, vec![1]),
                (262, vec![1]),
                (277, vec![1]),
                (339, vec![3]),
            ],
            vec![(256, vec![4]), (257, vec![1])],
            &[&strip],
            false,
        );
        let img = decode_tiff(&data).unwrap();
        assert_eq!(
            img.pixels,
            vec![0xff00_0000, 0xff80_8080, 0xffff_ffff, 0xffff_ffff]
        );

        // Signed 16-bit: -32768 -> black, 0 -> mid, 32767 -> white.
        let mut strip = Vec::new();
        for v in [-32768i16, 0, 32767] {
            strip.extend(v.to_le_bytes());
        }
        let data = build(
            true,
            vec![
                (258, vec![16]),
                (259, vec![1]),
                (262, vec![1]),
                (277, vec![1]),
                (339, vec![2]),
            ],
            vec![(256, vec![3]), (257, vec![1])],
            &[&strip],
            false,
        );
        let img = decode_tiff(&data).unwrap();
        assert_eq!(img.pixels, vec![0xff00_0000, 0xff80_8080, 0xffff_ffff]);
    }

    /// Little-endian multi-page TIFF of 8-bit grayscale pages:
    /// (width, height, compression, strip bytes) per page, each
    /// page with its own IFD chained by next-IFD offsets.
    fn build_multipage(pages: &[(u32, u32, u16, &[u8])]) -> Vec<u8> {
        const IFD_LEN: usize = 2 + 9 * 12 + 4;
        let mut ifd_at = Vec::new();
        let mut strip_at = Vec::new();
        let mut cursor = 8usize;
        for (_, _, _, strip) in pages {
            ifd_at.push(cursor);
            cursor += IFD_LEN;
            strip_at.push(cursor);
            cursor += strip.len() + (strip.len() % 2);
        }
        let mut out: Vec<u8> = Vec::new();
        out.extend(b"II");
        out.extend(42u16.to_le_bytes());
        out.extend(8u32.to_le_bytes());
        for (i, (w, h, comp, strip)) in pages.iter().enumerate() {
            assert_eq!(out.len(), ifd_at[i]);
            let shorts: [(u16, u16); 4] = [(258, 8), (259, *comp), (262, 1), (277, 1)];
            let longs: [(u16, u32); 5] = [
                (256, *w),
                (257, *h),
                (273, strip_at[i] as u32),
                (278, *h),
                (279, strip.len() as u32),
            ];
            let mut tags: Vec<(u16, u16, u32, [u8; 4])> = Vec::new();
            for (tag, v) in shorts {
                let mut field = [0u8; 4];
                field[..2].copy_from_slice(&v.to_le_bytes());
                tags.push((tag, 3, 1, field));
            }
            for (tag, v) in longs {
                tags.push((tag, 4, 1, v.to_le_bytes()));
            }
            tags.sort_by_key(|t| t.0);
            out.extend((tags.len() as u16).to_le_bytes());
            for (tag, typ, count, field) in tags {
                out.extend(tag.to_le_bytes());
                out.extend(typ.to_le_bytes());
                out.extend(count.to_le_bytes());
                out.extend(field);
            }
            let next = ifd_at.get(i + 1).copied().unwrap_or(0) as u32;
            out.extend(next.to_le_bytes());
            assert_eq!(out.len(), strip_at[i]);
            out.extend(*strip);
            if strip.len() % 2 == 1 {
                out.push(0);
            }
        }
        out
    }

    #[test]
    fn multipage_decodes_every_page() {
        // Three grayscale pages, each with its own geometry.
        let data = build_multipage(&[
            (2, 1, 1, &[0, 255]),
            (1, 2, 1, &[64, 192]),
            (3, 1, 1, &[10, 20, 30]),
        ]);
        assert_eq!(tiff_info(&data).unwrap().pages, 3);
        assert_eq!(
            decode_tiff(&data).unwrap().pixels,
            vec![0xff00_0000, 0xffff_ffff]
        );
        let p1 = decode_tiff_page(&data, 1).unwrap();
        assert_eq!((p1.width, p1.height), (1, 2));
        assert_eq!(p1.pixels, vec![0xff40_4040, 0xffc0_c0c0]);
        let p2 = decode_tiff_page(&data, 2).unwrap();
        assert_eq!(p2.pixels, vec![0xff0a_0a0a, 0xff14_1414, 0xff1e_1e1e]);
        let info = tiff_page_info(&data, 2).unwrap();
        assert_eq!((info.page, info.pages, info.width), (2, 3, 3));
        // Past the end is a named error, never a wrap to page 0.
        assert!(decode_tiff_page(&data, 3)
            .unwrap_err()
            .contains("does not exist"));
        assert!(tiff_page_info(&data, 3).is_err());
        // A next-IFD cycle back to page 0 ends the chain at 3.
        let mut cyclic = data.clone();
        let last_next = cyclic.len() - 4 - 4; // strip(3+pad) then next field before it
        cyclic[last_next..last_next + 4].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(tiff_info(&cyclic).unwrap().pages, 3);
        assert_eq!(decode_tiff_page(&cyclic, 2).unwrap().pixels, p2.pixels);
    }

    #[test]
    fn deflate_compression_both_codes_and_predictor() {
        // 8x4 RGB, rows of red/green/blue/(10,20,30) twice.
        // zlib streams produced by Python zlib (level 9) over the
        // raw rows and over predictor-2 differenced rows.
        let plain: &[u8] = &[
            120, 218, 251, 207, 192, 192, 240, 31, 132, 185, 68, 228, 254, 211, 128, 13, 0, 253,
            204, 25, 201,
        ];
        let pred: &[u8] = &[
            120, 218, 251, 207, 192, 192, 248, 31, 132, 185, 68, 228, 191, 190, 121, 4, 103, 255,
            167, 146, 56, 0, 74, 146, 32, 241,
        ];
        let row = [
            0xffff_0000,
            0xff00_ff00,
            0xff00_00ff,
            0xff0a_141e,
            0xffff_0000,
            0xff00_ff00,
            0xff00_00ff,
            0xff0a_141e,
        ];
        let expect: Vec<u32> = row.iter().copied().cycle().take(32).collect();
        for (code, strip, predictor) in [(8u16, plain, 1u16), (32946, pred, 2)] {
            let (mut shorts, longs) = rgb_tags(8, 4);
            shorts.retain(|(t, _)| *t != 259);
            shorts.push((259, vec![code]));
            shorts.push((317, vec![predictor]));
            let data = build(true, shorts, longs, &[strip], false);
            assert_eq!(tiff_info(&data).unwrap().compression, "Deflate");
            assert_eq!(decode_tiff(&data).unwrap().pixels, expect, "code {code}");
        }
        // Corrupt and short Deflate strips are named errors.
        let (mut shorts, longs) = rgb_tags(8, 4);
        shorts.retain(|(t, _)| *t != 259);
        shorts.push((259, vec![8]));
        let data = build(
            true,
            shorts.clone(),
            longs.clone(),
            &[&[0x78, 0x9c, 1, 2, 3]],
            false,
        );
        assert!(decode_tiff(&data).unwrap_err().contains("Deflate"));
        // Valid stream, but the header promises twice the rows.
        let (mut shorts, longs) = rgb_tags(8, 8);
        shorts.retain(|(t, _)| *t != 259);
        shorts.push((259, vec![32946]));
        let data = build(true, shorts, longs, &[plain], false);
        assert!(decode_tiff(&data).unwrap_err().contains("Deflate"));
    }

    #[test]
    fn multipage_counts_pages_decodes_first() {
        let (shorts, longs) = rgb_tags(1, 1);
        let mut data = build(true, shorts, longs, &[&[9, 8, 7]], false);
        // Append a second (empty) IFD and point the first IFD at it.
        let second_at = data.len() as u32;
        let next_field = 8 + 2 + (data[8] as usize) * 12; // entry count at IFD start (LE, small)
        data[next_field..next_field + 4].copy_from_slice(&second_at.to_le_bytes());
        data.extend(0u16.to_le_bytes()); // 0 entries
        data.extend(0u32.to_le_bytes()); // no third page
        assert_eq!(tiff_info(&data).unwrap().pages, 2);
        assert_eq!(decode_tiff(&data).unwrap().pixels, vec![0xff09_0807]);
    }

    #[test]
    fn unsupported_and_hostile_inputs_are_named_errors() {
        assert!(decode_tiff(b"not a tiff").is_err());
        assert!(decode_tiff(b"II+\0\x08\0\0\0\0\0\0\0\0\0\0\0")
            .unwrap_err()
            .contains("BigTIFF"));
        // JPEG compression is named, not "unknown format".
        let (mut shorts, longs) = rgb_tags(1, 1);
        shorts.retain(|(t, _)| *t != 259);
        shorts.push((259, vec![7]));
        let data = build(true, shorts, longs, &[&[0, 0, 0]], false);
        assert!(decode_tiff(&data).unwrap_err().contains("JPEG"));
        // YCbCr photometric is named.
        let (mut shorts, longs) = rgb_tags(1, 1);
        shorts.retain(|(t, _)| *t != 262);
        shorts.push((262, vec![6]));
        let data = build(true, shorts, longs, &[&[0, 0, 0]], false);
        assert!(decode_tiff(&data).unwrap_err().contains("YCbCr"));
        // Every truncation of a valid file: error or image, never panic.
        let (shorts, longs) = rgb_tags(4, 4);
        let strip = vec![128u8; 4 * 4 * 3];
        let data = build(true, shorts, longs, &[&strip], false);
        for cut in 0..data.len() {
            let _ = decode_tiff(&data[..cut]);
            let _ = tiff_info(&data[..cut]);
        }
        // Absurd dimensions hit the pixel cap before allocating.
        let (shorts, mut longs) = rgb_tags(1, 1);
        longs.retain(|(t, _)| *t != 256 && *t != 257);
        longs.push((256, vec![100_000]));
        longs.push((257, vec![100_000]));
        let data = build(true, shorts, longs, &[&[0, 0, 0]], false);
        assert!(decode_tiff(&data).unwrap_err().contains("cap"));
    }
}

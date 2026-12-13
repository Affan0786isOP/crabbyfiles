//! WebP decoding from the public bitstream specifications, std only.
//!
//! Lossless WebP (VP8L) is fully decoded: canonical Huffman prefix codes
//! (simple and normal code-length codes, including the truncated
//! code-length form), LZ77 backward references with the 120-entry plane
//! distance mapping, the color cache, meta prefix codes, and all four
//! transforms (predictor, cross-color, subtract-green, color indexing).
//!
//! Lossy WebP (VP8, with or without an ALPH alpha chunk) and animated
//! WebP are reported as [`ImageError::Unsupported`] rather than being
//! decoded incorrectly. An extended (VP8X) container wrapping a single
//! VP8L image is decoded.

use crate::image::{Image, ImageError};

type Result<T> = std::result::Result<T, ImageError>;

fn corrupt(msg: &'static str) -> ImageError {
    ImageError::Corrupt(msg)
}

/// Decode a WebP file (RIFF container) to ARGB8888 pixels.
pub fn decode_webp(data: &[u8]) -> Result<Image> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return Err(corrupt("bad WebP RIFF header"));
    }
    let mut pos = 12usize;
    let mut canvas: Option<(u32, u32)> = None;
    let mut animated = false;
    let mut lossless: Option<&[u8]> = None;
    let mut lossy = false;
    while pos + 8 <= data.len() {
        let kind = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + 8;
        if start + size > data.len() {
            return Err(corrupt("WebP chunk truncated"));
        }
        let chunk = &data[start..start + size];
        match kind {
            b"VP8X" => {
                if size < 10 {
                    return Err(corrupt("short VP8X chunk"));
                }
                // Flags: animation is bit 1 of the first byte.
                if chunk[0] & 0x02 != 0 {
                    animated = true;
                }
                let w = 1 + (chunk[4] as u32 | (chunk[5] as u32) << 8 | (chunk[6] as u32) << 16);
                let h = 1 + (chunk[7] as u32 | (chunk[8] as u32) << 8 | (chunk[9] as u32) << 16);
                canvas = Some((w, h));
            }
            b"VP8L" => lossless = Some(chunk),
            b"VP8 " => lossy = true,
            b"ANIM" | b"ANMF" => animated = true,
            _ => {}
        }
        // Chunks are padded to even sizes.
        pos = start + size + (size & 1);
    }
    if animated {
        return Err(ImageError::Unsupported("animated WebP"));
    }
    if let Some(payload) = lossless {
        let image = decode_vp8l(payload)?;
        if let Some((w, h)) = canvas {
            if image.width != w || image.height != h {
                return Err(corrupt("VP8X canvas size mismatch"));
            }
        }
        return Ok(image);
    }
    if lossy {
        return Err(ImageError::Unsupported("lossy WebP (VP8)"));
    }
    Err(corrupt("no WebP image chunk"))
}

// ------------------------------------------------------------ bit reader

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize, // bit position
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn read(&mut self, count: u32) -> Result<u32> {
        let mut value = 0u32;
        for i in 0..count {
            let byte = self
                .data
                .get(self.pos / 8)
                .ok_or(corrupt("VP8L stream truncated"))?;
            let bit = (byte >> (self.pos % 8)) & 1;
            value |= (bit as u32) << i;
            self.pos += 1;
        }
        Ok(value)
    }
}

// ------------------------------------------------------------ Huffman

/// Canonical prefix code. Symbols are stored sorted by (length, symbol);
/// decoding walks the canonical code space bit by bit (codes are stored
/// most-significant-bit first in the stream).
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
    /// Set when the code has a single symbol, which consumes no bits.
    single: Option<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err(corrupt("VP8L huffman code too long"));
            }
            counts[len as usize] += 1;
        }
        counts[0] = 0;
        let total: usize = counts.iter().map(|&c| c as usize).sum();
        // The tree must be full (Kraft sum exactly one), except for the
        // single-leaf and empty codes.
        let mut left: i32 = 1;
        for len in 1..16 {
            left <<= 1;
            left -= counts[len] as i32;
            if left < 0 {
                return Err(corrupt("over-subscribed VP8L huffman code"));
            }
        }
        if left > 0 && total > 1 {
            return Err(corrupt("incomplete VP8L huffman code"));
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; total];
        let mut single = None;
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[offsets[len as usize] as usize] = symbol as u16;
                offsets[len as usize] += 1;
                single = Some(symbol as u16);
            }
        }
        if total != 1 {
            single = None;
        }
        Ok(Huffman {
            counts,
            symbols,
            single,
        })
    }

    fn decode(&self, reader: &mut BitReader) -> Result<u16> {
        if let Some(symbol) = self.single {
            return Ok(symbol);
        }
        if self.symbols.is_empty() {
            return Err(corrupt("empty VP8L huffman code used"));
        }
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16 {
            code = (code << 1) | reader.read(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
        }
        Err(corrupt("invalid VP8L huffman code"))
    }
}

const CODE_LENGTH_ORDER: [usize; 19] = [
    17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];

/// Read one prefix code (simple or normal code-length code) for an
/// alphabet of `alphabet` symbols.
fn read_huffman(reader: &mut BitReader, alphabet: usize) -> Result<Huffman> {
    if reader.read(1)? == 1 {
        // Simple code: one or two symbols, each with code length 1.
        let num_symbols = reader.read(1)? + 1;
        let is_first_8bits = reader.read(1)?;
        let symbol0 = reader.read(1 + 7 * is_first_8bits)? as usize;
        let mut lengths = vec![0u8; alphabet];
        if symbol0 >= alphabet {
            return Err(corrupt("VP8L simple code symbol out of range"));
        }
        lengths[symbol0] = 1;
        if num_symbols == 2 {
            let symbol1 = reader.read(8)? as usize;
            if symbol1 >= alphabet {
                return Err(corrupt("VP8L simple code symbol out of range"));
            }
            lengths[symbol1] = 1;
        }
        return Huffman::new(&lengths);
    }
    // Normal code: code-length-code lengths, then the code lengths
    // themselves coded with that prefix code.
    let num_code_lengths = reader.read(4)? as usize + 4;
    let mut cl_lengths = [0u8; 19];
    for &idx in CODE_LENGTH_ORDER.iter().take(num_code_lengths) {
        cl_lengths[idx] = reader.read(3)? as u8;
    }
    let cl_code = Huffman::new(&cl_lengths)?;
    // Optional truncation: when the flag bit is set, `max_symbol` bounds
    // the number of code-length symbols read (trailing zero lengths are
    // omitted); otherwise lengths are read for the whole alphabet.
    let truncated = reader.read(1)? == 1;
    let max_symbols = if truncated {
        let length_nbits = 2 + 2 * reader.read(3)?;
        2 + reader.read(length_nbits)? as usize
    } else {
        alphabet
    };
    let mut lengths: Vec<u8> = Vec::with_capacity(alphabet);
    let mut read_symbols = 0usize;
    while lengths.len() < alphabet && (!truncated || read_symbols < max_symbols) {
        read_symbols += 1;
        let symbol = cl_code.decode(reader)?;
        match symbol {
            0..=15 => lengths.push(symbol as u8),
            16 => {
                // Repeat the previous nonzero length (8 if none yet).
                let prev = lengths
                    .iter()
                    .rev()
                    .find(|&&l| l != 0)
                    .copied()
                    .unwrap_or(8);
                let repeat = 3 + reader.read(2)? as usize;
                for _ in 0..repeat {
                    if lengths.len() < alphabet {
                        lengths.push(prev);
                    }
                }
            }
            17 => {
                let repeat = 3 + reader.read(3)? as usize;
                for _ in 0..repeat {
                    if lengths.len() < alphabet {
                        lengths.push(0);
                    }
                }
            }
            18 => {
                let repeat = 11 + reader.read(7)? as usize;
                for _ in 0..repeat {
                    if lengths.len() < alphabet {
                        lengths.push(0);
                    }
                }
            }
            _ => return Err(corrupt("bad VP8L code length symbol")),
        }
    }
    lengths.resize(alphabet, 0);
    Huffman::new(&lengths)
}

/// One prefix code group: green/length/cache, red, blue, alpha, distance.
struct Group {
    codes: [Huffman; 5],
}

fn read_groups(reader: &mut BitReader, cache_bits: u32, count: usize) -> Result<Vec<Group>> {
    let cache_size = if cache_bits == 0 {
        0
    } else {
        1usize << cache_bits
    };
    let mut groups = Vec::new();
    for _ in 0..count {
        let green = read_huffman(reader, 256 + 24 + cache_size)?;
        let red = read_huffman(reader, 256)?;
        let blue = read_huffman(reader, 256)?;
        let alpha = read_huffman(reader, 256)?;
        let dist = read_huffman(reader, 40)?;
        groups.push(Group {
            codes: [green, red, blue, alpha, dist],
        });
    }
    Ok(groups)
}

fn read_cache_bits(reader: &mut BitReader) -> Result<u32> {
    if reader.read(1)? == 0 {
        return Ok(0);
    }
    let bits = reader.read(4)?;
    if !(1..=11).contains(&bits) {
        return Err(corrupt("bad VP8L color cache size"));
    }
    Ok(bits)
}

/// LZ77 length/distance prefix value: small values are coded directly,
/// larger ones with extra bits.
fn prefix_value(reader: &mut BitReader, code: u32) -> Result<u32> {
    if code < 4 {
        return Ok(code + 1);
    }
    let extra_bits = (code - 2) >> 1;
    let offset = (2 + (code & 1)) << extra_bits;
    Ok(offset + reader.read(extra_bits)? + 1)
}

/// Plane distance mapping for distance codes 1..=120: (dx, dy) offsets
/// to a neighboring pixel, from the VP8L specification.
const PLANE: [(i32, i32); 120] = [
    (0, 1),
    (1, 0),
    (1, 1),
    (-1, 1),
    (0, 2),
    (2, 0),
    (1, 2),
    (-1, 2),
    (2, 1),
    (-2, 1),
    (2, 2),
    (-2, 2),
    (0, 3),
    (3, 0),
    (1, 3),
    (-1, 3),
    (3, 1),
    (-3, 1),
    (2, 3),
    (-2, 3),
    (3, 2),
    (-3, 2),
    (0, 4),
    (4, 0),
    (1, 4),
    (-1, 4),
    (4, 1),
    (-4, 1),
    (3, 3),
    (-3, 3),
    (2, 4),
    (-2, 4),
    (4, 2),
    (-4, 2),
    (0, 5),
    (3, 4),
    (-3, 4),
    (4, 3),
    (-4, 3),
    (5, 0),
    (1, 5),
    (-1, 5),
    (5, 1),
    (-5, 1),
    (2, 5),
    (-2, 5),
    (5, 2),
    (-5, 2),
    (4, 4),
    (-4, 4),
    (3, 5),
    (-3, 5),
    (5, 3),
    (-5, 3),
    (0, 6),
    (6, 0),
    (1, 6),
    (-1, 6),
    (6, 1),
    (-6, 1),
    (2, 6),
    (-2, 6),
    (6, 2),
    (-6, 2),
    (4, 5),
    (-4, 5),
    (5, 4),
    (-5, 4),
    (3, 6),
    (-3, 6),
    (6, 3),
    (-6, 3),
    (0, 7),
    (7, 0),
    (1, 7),
    (-1, 7),
    (5, 5),
    (-5, 5),
    (7, 1),
    (-7, 1),
    (4, 6),
    (-4, 6),
    (6, 4),
    (-6, 4),
    (2, 7),
    (-2, 7),
    (7, 2),
    (-7, 2),
    (3, 7),
    (-3, 7),
    (7, 3),
    (-7, 3),
    (5, 6),
    (-5, 6),
    (6, 5),
    (-6, 5),
    (8, 0),
    (4, 7),
    (-4, 7),
    (7, 4),
    (-7, 4),
    (8, 1),
    (8, 2),
    (6, 6),
    (-6, 6),
    (8, 3),
    (5, 7),
    (-5, 7),
    (7, 5),
    (-7, 5),
    (8, 4),
    (6, 7),
    (-6, 7),
    (7, 6),
    (-7, 6),
    (8, 5),
    (7, 7),
    (-7, 7),
    (8, 6),
    (8, 7),
];

/// Meta prefix code assignment for the main image.
struct Meta {
    prefix_bits: u32,
    image: Vec<u32>,
    image_width: u32,
}

/// Decode entropy-coded pixels (literals, backward references, color
/// cache) for a `width` x `height` image.
fn decode_entropy(
    reader: &mut BitReader,
    width: u32,
    height: u32,
    cache_bits: u32,
    groups: &[Group],
    meta: Option<&Meta>,
) -> Result<Vec<u32>> {
    let total = width as usize * height as usize;
    let mut pixels = vec![0u32; total];
    let cache_size = if cache_bits == 0 {
        0
    } else {
        1usize << cache_bits
    };
    let mut cache = vec![0u32; cache_size];
    let insert_cache = |cache: &mut Vec<u32>, pixel: u32| {
        if cache_bits != 0 {
            let idx = (0x1e35_a7bdu32.wrapping_mul(pixel) >> (32 - cache_bits)) as usize;
            cache[idx] = pixel;
        }
    };
    let mut i = 0usize;
    while i < total {
        let group = match meta {
            Some(meta) => {
                let x = (i as u32) % width;
                let y = (i as u32) / width;
                let pos =
                    ((y >> meta.prefix_bits) * meta.image_width + (x >> meta.prefix_bits)) as usize;
                let code = ((meta.image[pos] >> 8) & 0xffff) as usize;
                groups
                    .get(code)
                    .ok_or(corrupt("VP8L meta prefix code out of range"))?
            }
            None => &groups[0],
        };
        let symbol = group.codes[0].decode(reader)? as u32;
        if symbol < 256 {
            let green = symbol;
            let red = group.codes[1].decode(reader)? as u32;
            let blue = group.codes[2].decode(reader)? as u32;
            let alpha = group.codes[3].decode(reader)? as u32;
            let pixel = (alpha << 24) | (red << 16) | (green << 8) | blue;
            pixels[i] = pixel;
            insert_cache(&mut cache, pixel);
            i += 1;
        } else if symbol < 256 + 24 {
            let length = prefix_value(reader, symbol - 256)? as usize;
            let dist_code = group.codes[4].decode(reader)? as u32;
            let distance_code = prefix_value(reader, dist_code)?;
            let distance = if distance_code > 120 {
                (distance_code - 120) as i64
            } else {
                let (dx, dy) = PLANE[(distance_code - 1) as usize];
                let dist = dx as i64 + dy as i64 * width as i64;
                if dist < 1 {
                    1
                } else {
                    dist
                }
            };
            if distance < 1 || distance as usize > i {
                return Err(corrupt("VP8L backward reference out of range"));
            }
            if i + length > total {
                return Err(corrupt("VP8L backward reference overruns image"));
            }
            let distance = distance as usize;
            for _ in 0..length {
                let pixel = pixels[i - distance];
                pixels[i] = pixel;
                insert_cache(&mut cache, pixel);
                i += 1;
            }
        } else {
            let idx = (symbol - 256 - 24) as usize;
            let pixel = *cache
                .get(idx)
                .ok_or(corrupt("VP8L color cache index out of range"))?;
            pixels[i] = pixel;
            insert_cache(&mut cache, pixel);
            i += 1;
        }
    }
    Ok(pixels)
}

/// Decode a subresolution image (transform data, entropy image, color
/// table): color-cache info and one prefix code group, no meta codes
/// and no transforms.
fn decode_subimage(reader: &mut BitReader, width: u32, height: u32) -> Result<Vec<u32>> {
    let cache_bits = read_cache_bits(reader)?;
    let groups = read_groups(reader, cache_bits, 1)?;
    decode_entropy(reader, width, height, cache_bits, &groups, None)
}

enum Transform {
    Predictor {
        size_bits: u32,
        image: Vec<u32>,
        image_width: u32,
        width: u32,
    },
    CrossColor {
        size_bits: u32,
        image: Vec<u32>,
        image_width: u32,
        width: u32,
    },
    SubtractGreen,
    ColorIndex {
        table: Vec<u32>,
        packing: u32,
        prev_width: u32,
    },
}

fn add_pixel(a: u32, b: u32) -> u32 {
    let mut out = 0u32;
    for shift in [24, 16, 8, 0] {
        let v = ((a >> shift) & 0xff).wrapping_add((b >> shift) & 0xff) & 0xff;
        out |= v << shift;
    }
    out
}

fn channel(pixel: u32, shift: u32) -> i32 {
    ((pixel >> shift) & 0xff) as i32
}

fn average2(a: u32, b: u32) -> u32 {
    let mut out = 0u32;
    for shift in [24, 16, 8, 0] {
        out |= ((((channel(a, shift) + channel(b, shift)) / 2) as u32) & 0xff) << shift;
    }
    out
}

fn clamp255(v: i32) -> u32 {
    v.clamp(0, 255) as u32
}

fn predict(mode: u32, l: u32, t: u32, tl: u32, tr: u32) -> Result<u32> {
    Ok(match mode {
        0 => 0xff00_0000,
        1 => l,
        2 => t,
        3 => tr,
        4 => tl,
        5 => average2(average2(l, tr), t),
        6 => average2(l, tl),
        7 => average2(l, t),
        8 => average2(tl, t),
        9 => average2(t, tr),
        10 => average2(average2(l, tl), average2(t, tr)),
        11 => {
            // Select whichever of L/T is closer (Manhattan) to L+T-TL.
            let mut dist_l = 0i32;
            let mut dist_t = 0i32;
            for shift in [24, 16, 8, 0] {
                let p = channel(l, shift) + channel(t, shift) - channel(tl, shift);
                dist_l += (p - channel(l, shift)).abs();
                dist_t += (p - channel(t, shift)).abs();
            }
            if dist_l < dist_t {
                l
            } else {
                t
            }
        }
        12 => {
            let mut out = 0u32;
            for shift in [24, 16, 8, 0] {
                out |=
                    clamp255(channel(l, shift) + channel(t, shift) - channel(tl, shift)) << shift;
            }
            out
        }
        13 => {
            let avg = average2(l, t);
            let mut out = 0u32;
            for shift in [24, 16, 8, 0] {
                let a = channel(avg, shift);
                out |= clamp255(a + (a - channel(tl, shift)) / 2) << shift;
            }
            out
        }
        _ => return Err(corrupt("bad VP8L predictor mode")),
    })
}

/// Decode a VP8L bitstream (the payload of a VP8L chunk).
fn decode_vp8l(data: &[u8]) -> Result<Image> {
    let mut reader = BitReader::new(data);
    if reader.read(8)? != 0x2f {
        return Err(corrupt("bad VP8L signature"));
    }
    let width = reader.read(14)? + 1;
    let height = reader.read(14)? + 1;
    let _alpha_is_used = reader.read(1)?;
    if reader.read(3)? != 0 {
        return Err(corrupt("bad VP8L version"));
    }
    if width as u64 * height as u64 > 100_000_000 {
        return Err(ImageError::Unsupported("VP8L image too large"));
    }

    // Transforms, in stream order. `cur_width` shrinks when a
    // color-indexing transform packs several pixels into one.
    let mut transforms: Vec<Transform> = Vec::new();
    let mut cur_width = width;
    while reader.read(1)? == 1 {
        let kind = reader.read(2)?;
        match kind {
            0 | 1 => {
                let size_bits = reader.read(3)? + 2;
                let tile = 1u32 << size_bits;
                let image_width = cur_width.div_ceil(tile);
                let image_height = height.div_ceil(tile);
                let image = decode_subimage(&mut reader, image_width, image_height)?;
                if kind == 0 {
                    transforms.push(Transform::Predictor {
                        size_bits,
                        image,
                        image_width,
                        width: cur_width,
                    });
                } else {
                    transforms.push(Transform::CrossColor {
                        size_bits,
                        image,
                        image_width,
                        width: cur_width,
                    });
                }
            }
            2 => transforms.push(Transform::SubtractGreen),
            3 => {
                let count = reader.read(8)? + 1;
                let coded = decode_subimage(&mut reader, count, 1)?;
                // The color table is subtraction-coded: each entry is the
                // previous entry plus the coded delta, per channel.
                let mut table = Vec::with_capacity(count as usize);
                for pixel in coded {
                    let entry = match table.last() {
                        Some(&prev) => add_pixel(prev, pixel),
                        None => pixel,
                    };
                    table.push(entry);
                }
                let packing = if count <= 2 {
                    8
                } else if count <= 4 {
                    4
                } else if count <= 16 {
                    2
                } else {
                    1
                };
                transforms.push(Transform::ColorIndex {
                    table,
                    packing,
                    prev_width: cur_width,
                });
                cur_width = cur_width.div_ceil(packing);
            }
            _ => return Err(corrupt("bad VP8L transform type")),
        }
    }

    // Main image: color cache info, optional meta prefix codes, prefix
    // code groups, then entropy-coded pixels.
    let cache_bits = read_cache_bits(&mut reader)?;
    let mut meta = None;
    let mut num_groups = 1usize;
    if reader.read(1)? == 1 {
        let prefix_bits = reader.read(3)? + 2;
        let tile = 1u32 << prefix_bits;
        let image_width = cur_width.div_ceil(tile);
        let image_height = height.div_ceil(tile);
        let image = decode_subimage(&mut reader, image_width, image_height)?;
        num_groups = image
            .iter()
            .map(|px| ((px >> 8) & 0xffff) as usize)
            .max()
            .unwrap_or(0)
            + 1;
        meta = Some(Meta {
            prefix_bits,
            image,
            image_width,
        });
    }
    let groups = read_groups(&mut reader, cache_bits, num_groups)?;
    let mut pixels = decode_entropy(
        &mut reader,
        cur_width,
        height,
        cache_bits,
        &groups,
        meta.as_ref(),
    )?;

    // Inverse transforms, in reverse stream order.
    for transform in transforms.iter().rev() {
        match transform {
            Transform::SubtractGreen => {
                for pixel in pixels.iter_mut() {
                    let green = (*pixel >> 8) & 0xff;
                    let red = ((*pixel >> 16) & 0xff).wrapping_add(green);
                    let blue = (*pixel & 0xff).wrapping_add(green);
                    *pixel = (*pixel & 0xff00_ff00) | (red << 16) | blue;
                }
            }
            Transform::ColorIndex {
                table,
                packing,
                prev_width,
            } => {
                let mut out = Vec::with_capacity(*prev_width as usize * height as usize);
                let bits = 8 / packing;
                let mask = (1u32 << bits) - 1;
                for y in 0..height {
                    let mut row = Vec::with_capacity(*prev_width as usize);
                    for x in 0..cur_width {
                        let green = (pixels[(y * cur_width + x) as usize] >> 8) & 0xff;
                        if *packing == 1 {
                            row.push(table.get(green as usize).copied().unwrap_or(0));
                        } else {
                            // Indices are packed least-significant first.
                            for k in 0..*packing {
                                let idx = (green >> (bits * k)) & mask;
                                row.push(table.get(idx as usize).copied().unwrap_or(0));
                            }
                        }
                    }
                    row.truncate(*prev_width as usize);
                    out.extend_from_slice(&row);
                }
                pixels = out;
                cur_width = *prev_width;
            }
            Transform::Predictor {
                size_bits,
                image,
                image_width,
                width: transform_width,
            } => {
                let w = *transform_width;
                let mut out = vec![0u32; pixels.len()];
                for y in 0..height {
                    for x in 0..w {
                        let i = (y * w + x) as usize;
                        let mode = (image
                            [((y >> size_bits) * image_width + (x >> size_bits)) as usize]
                            >> 8)
                            & 0xff;
                        let pred = if x == 0 && y == 0 {
                            0xff00_0000
                        } else if y == 0 {
                            out[i - 1]
                        } else if x == 0 {
                            out[i - w as usize]
                        } else {
                            let l = out[i - 1];
                            let t = out[i - w as usize];
                            let tl = out[i - w as usize - 1];
                            // On the rightmost column, TR wraps to the
                            // leftmost pixel of the same row.
                            let tr = if x + 1 < w {
                                out[i - w as usize + 1]
                            } else {
                                out[(y * w) as usize]
                            };
                            predict(mode, l, t, tl, tr)?
                        };
                        out[i] = add_pixel(pred, pixels[i]);
                    }
                }
                pixels = out;
            }
            Transform::CrossColor {
                size_bits,
                image,
                image_width,
                width: transform_width,
            } => {
                let w = *transform_width;
                for y in 0..height {
                    for x in 0..w {
                        let i = (y * w + x) as usize;
                        // Element packing: red = red_to_blue,
                        // green = green_to_blue, blue = green_to_red.
                        let element =
                            image[((y >> size_bits) * image_width + (x >> size_bits)) as usize];
                        let green_to_red = (element & 0xff) as u8 as i8 as i32;
                        let green_to_blue = ((element >> 8) & 0xff) as u8 as i8 as i32;
                        let red_to_blue = ((element >> 16) & 0xff) as u8 as i8 as i32;
                        let pixel = pixels[i];
                        let green = ((pixel >> 8) & 0xff) as u8 as i8 as i32;
                        let mut red = channel(pixel, 16);
                        let mut blue = channel(pixel, 0);
                        red = (red + ((green_to_red * green) >> 5)) & 0xff;
                        blue = (blue + ((green_to_blue * green) >> 5)) & 0xff;
                        let red_signed = red as u8 as i8 as i32;
                        blue = (blue + ((red_to_blue * red_signed) >> 5)) & 0xff;
                        pixels[i] = (pixel & 0xff00_ff00) | ((red as u32) << 16) | blue as u32;
                    }
                }
            }
        }
    }
    if cur_width != width || pixels.len() != width as usize * height as usize {
        return Err(corrupt("VP8L transform width mismatch"));
    }
    Ok(Image::new(width, height, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::decode_image;

    fn fixture(hex: &str) -> Vec<u8> {
        let digits: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        digits
            .chunks_exact(2)
            .map(|pair| {
                let hi = (pair[0] as char).to_digit(16).unwrap() as u8;
                let lo = (pair[1] as char).to_digit(16).unwrap() as u8;
                (hi << 4) | lo
            })
            .collect()
    }

    fn checksum(image: &Image) -> u64 {
        let mut chk = 0u64;
        for &pixel in &image.pixels {
            chk = chk.wrapping_mul(1_000_003) ^ pixel as u64;
        }
        chk
    }

    #[test]
    fn lossless_gradient() {
        // PIL: 64x48 RGB gradient, lossless method 6, exact.
        let data = fixture(include_str!("webp_fixture_grad.hex"));
        let image = decode_image(&data).unwrap();
        assert_eq!((image.width, image.height), (64, 48));
        for y in 0..48u32 {
            for x in 0..64u32 {
                let expected = 0xff00_0000 | ((x * 4) << 16) | ((y * 5) << 8) | ((x + y) * 2);
                assert_eq!(image.pixel(x, y), expected, "at {x},{y}");
            }
        }
    }

    #[test]
    fn lossless_alpha() {
        // PIL: 40x30 RGBA gradient, lossless method 6, exact (RGB of
        // fully transparent pixels preserved).
        let data = fixture(include_str!("webp_fixture_alpha.hex"));
        let image = decode_webp(&data).unwrap();
        assert_eq!((image.width, image.height), (40, 30));
        for y in 0..30u32 {
            for x in 0..40u32 {
                let expected = ((x * 6) << 24) | ((x * 6) << 16) | ((y * 8) << 8) | 128;
                assert_eq!(image.pixel(x, y), expected, "at {x},{y}");
            }
        }
    }

    #[test]
    fn lossless_color_indexing() {
        // PIL: 32x32 four-color blocks (color-indexing transform) and a
        // 16x16 two-color checkerboard (packed indices).
        let data = fixture(include_str!("webp_fixture_few.hex"));
        let image = decode_webp(&data).unwrap();
        let colors = [0xffff_0000, 0xff00_ff00, 0xff00_00ff, 0xffff_ff00];
        for y in 0..32u32 {
            for x in 0..32u32 {
                assert_eq!(
                    image.pixel(x, y),
                    colors[((x / 4 + y / 4) % 4) as usize],
                    "at {x},{y}"
                );
            }
        }
        let data = fixture(include_str!("webp_fixture_checker.hex"));
        let image = decode_webp(&data).unwrap();
        for y in 0..16u32 {
            for x in 0..16u32 {
                let expected = if (x + y) % 2 == 1 {
                    0xffff_0000
                } else {
                    0xff00_00ff
                };
                assert_eq!(image.pixel(x, y), expected, "at {x},{y}");
            }
        }
    }

    #[test]
    fn lossless_photo_meta_and_cache() {
        // PIL: 128x96 synthetic photo, lossless method 3. Exercises
        // predictor + cross-color transforms, meta prefix codes, and
        // the color cache. Expected values from PIL's own decoding.
        let data = fixture(include_str!("webp_fixture_photo.hex"));
        let image = decode_webp(&data).unwrap();
        assert_eq!((image.width, image.height), (128, 96));
        assert_eq!(image.pixels[0], 0xff00_0000);
        assert_eq!(image.pixels[image.pixels.len() / 2], 0xff30_0000);
        assert_eq!(*image.pixels.last().unwrap(), 0xff60_c021);
        assert_eq!(checksum(&image), 0x0eb7_ab30_458c_a600);
    }

    #[test]
    fn lossless_tiny_and_solid() {
        let data = fixture(include_str!("webp_fixture_tiny.hex"));
        let image = decode_webp(&data).unwrap();
        assert_eq!((image.width, image.height), (1, 1));
        assert_eq!(image.pixels[0], 0xff0a_141e);

        let data = fixture(include_str!("webp_fixture_solid.hex"));
        let image = decode_webp(&data).unwrap();
        assert_eq!((image.width, image.height), (50, 50));
        assert!(image.pixels.iter().all(|&p| p == 0xff07_4db1));
    }

    #[test]
    fn vp8x_wrapping_lossless() {
        // Wrap the gradient VP8L chunk in a VP8X container.
        let simple = fixture(include_str!("webp_fixture_grad.hex"));
        let vp8l_chunk = &simple[12..];
        let mut data = Vec::new();
        data.extend_from_slice(b"RIFF");
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(b"WEBP");
        data.extend_from_slice(b"VP8X");
        data.extend_from_slice(&10u32.to_le_bytes());
        data.extend_from_slice(&[0, 0, 0, 0]); // flags + reserved
        data.extend_from_slice(&[63, 0, 0]); // canvas width - 1
        data.extend_from_slice(&[47, 0, 0]); // canvas height - 1
        data.extend_from_slice(vp8l_chunk);
        let image = decode_webp(&data).unwrap();
        assert_eq!((image.width, image.height), (64, 48));
        assert_eq!(image.pixel(63, 47), 0xfffc_ebdc);
    }

    #[test]
    fn lossy_is_unsupported() {
        // PIL: lossy quality 80, plain VP8 and VP8X+ALPH+VP8.
        let data = fixture(include_str!("webp_fixture_lossy.hex"));
        assert!(matches!(
            decode_webp(&data),
            Err(ImageError::Unsupported(_))
        ));
        let data = fixture(include_str!("webp_fixture_lossy_alpha.hex"));
        assert!(matches!(
            decode_webp(&data),
            Err(ImageError::Unsupported(_))
        ));
    }

    #[test]
    fn corrupt_inputs_error() {
        assert!(decode_webp(b"RIFF\x04\x00\x00\x00WEBP").is_err());
        assert!(decode_webp(b"not a webp file at all").is_err());
        let data = fixture(include_str!("webp_fixture_grad.hex"));
        // Truncations at several points must error, not panic.
        for cut in [12, 20, 24, 30, data.len() - 1] {
            assert!(decode_webp(&data[..cut]).is_err(), "cut {cut}");
        }
        // Corrupt the VP8L signature byte.
        let mut bad = data.clone();
        bad[20] = 0x00;
        assert!(decode_webp(&bad).is_err());
        // Mutations throughout the stream must not panic.
        for i in (20..data.len()).step_by(3) {
            let mut mutated = data.clone();
            mutated[i] ^= 0xff;
            let _ = decode_webp(&mutated);
        }
    }
}

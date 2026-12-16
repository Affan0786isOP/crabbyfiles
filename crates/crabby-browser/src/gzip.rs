//! Own pure-Rust DEFLATE (RFC 1951) inflate plus the gzip
//! (RFC 1952) and zlib (RFC 1950) wrappers, so the engine can
//! send `Accept-Encoding: gzip, deflate` and decode what real
//! servers return. No external crate, no C library.
//!
//! Honest limits: single-member gzip only (multi-member streams
//! are refused, not silently truncated), output is capped by the
//! caller (zip-bomb guard), and there is no compressor here --
//! the browser only ever inflates response bodies.

/// Inflate a raw DEFLATE stream. `max_output` is a hard cap:
/// exceeding it is an error, never a silent truncation.
pub fn inflate(data: &[u8], max_output: usize) -> Result<Vec<u8>, String> {
    let mut reader = BitReader::new(data);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let final_block = reader.bits(1)?;
        let block_type = reader.bits(2)?;
        match block_type {
            0 => {
                reader.align_to_byte();
                let len = reader.u16_le()? as usize;
                let nlen = reader.u16_le()?;
                if len != (!nlen & 0xffff) as usize {
                    return Err("stored DEFLATE block LEN/NLEN mismatch".into());
                }
                for _ in 0..len {
                    out.push(reader.byte()?);
                    check_cap(&out, max_output)?;
                }
            }
            1 => {
                let (lit, dist) = fixed_tables();
                inflate_block(&mut reader, &lit, &dist, &mut out, max_output)?;
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut reader)?;
                inflate_block(&mut reader, &lit, &dist, &mut out, max_output)?;
            }
            _ => return Err("reserved DEFLATE block type".into()),
        }
        if final_block == 1 {
            break;
        }
    }
    Ok(out)
}

/// Decode a gzip member: header (with optional FEXTRA/FNAME/
/// FCOMMENT/FHCRC fields), DEFLATE body, CRC32 + ISIZE trailer
/// verified.
pub fn gunzip(data: &[u8], max_output: usize) -> Result<Vec<u8>, String> {
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b {
        return Err("not a gzip stream".into());
    }
    if data[2] != 8 {
        return Err(format!(
            "gzip compression method {} is not DEFLATE",
            data[2]
        ));
    }
    let flags = data[3];
    if flags & 0xe0 != 0 {
        return Err("gzip header has reserved flag bits set".into());
    }
    let mut pos = 10usize;
    if flags & 0x04 != 0 {
        // FEXTRA
        if pos + 2 > data.len() {
            return Err("truncated gzip FEXTRA".into());
        }
        let xlen = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2 + xlen;
    }
    for flag in [0x08u8, 0x10] {
        // FNAME, FCOMMENT: NUL-terminated.
        if flags & flag != 0 {
            match data[pos.min(data.len())..].iter().position(|&b| b == 0) {
                Some(end) => pos += end + 1,
                None => return Err("truncated gzip header string".into()),
            }
        }
    }
    if flags & 0x02 != 0 {
        pos += 2; // FHCRC (not verified; CRC32 trailer is)
    }
    if pos + 8 > data.len() {
        return Err("truncated gzip stream".into());
    }
    let trailer = &data[data.len() - 8..];
    let expected_crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let expected_len = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    let out = inflate(&data[pos..data.len() - 8], max_output)?;
    if crc32(&out) != expected_crc {
        return Err("gzip CRC32 mismatch".into());
    }
    if out.len() as u64 & 0xffff_ffff != expected_len as u64 {
        return Err("gzip ISIZE mismatch".into());
    }
    Ok(out)
}

/// Decode a zlib stream (2-byte header, DEFLATE body, Adler-32
/// trailer verified). This is what HTTP `Content-Encoding:
/// deflate` means in practice, though some servers send raw
/// DEFLATE instead -- the caller falls back to [`inflate`].
pub fn unzlib(data: &[u8], max_output: usize) -> Result<Vec<u8>, String> {
    if data.len() < 6 {
        return Err("truncated zlib stream".into());
    }
    let cmf = data[0];
    let flg = data[1];
    if cmf & 0x0f != 8 {
        return Err("zlib compression method is not DEFLATE".into());
    }
    if (cmf as u16 * 256 + flg as u16) % 31 != 0 {
        return Err("zlib header check failed".into());
    }
    if flg & 0x20 != 0 {
        return Err("zlib preset dictionary is not supported".into());
    }
    let out = inflate(&data[2..data.len() - 4], max_output)?;
    let trailer = &data[data.len() - 4..];
    let expected = u32::from_be_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    if adler32(&out) != expected {
        return Err("zlib Adler-32 mismatch".into());
    }
    Ok(out)
}

/// Decode one HTTP `Content-Encoding` token. `identity` passes
/// through; unknown encodings are an honest error.
pub fn decode_content_encoding(
    encoding: &str,
    body: &[u8],
    max_output: usize,
) -> Result<Vec<u8>, String> {
    match encoding.trim().to_ascii_lowercase().as_str() {
        "" | "identity" => Ok(body.to_vec()),
        "gzip" | "x-gzip" => gunzip(body, max_output),
        // RFC 9110 says deflate = zlib; some servers send raw.
        "deflate" => unzlib(body, max_output).or_else(|_| inflate(body, max_output)),
        other => Err(format!(
            "server sent Content-Encoding: {other}; only gzip/deflate decoding is in the engine"
        )),
    }
}

fn check_cap(out: &[u8], max_output: usize) -> Result<(), String> {
    if out.len() > max_output {
        Err(format!(
            "decompressed body exceeds the {max_output}-byte engine cap"
        ))
    } else {
        Ok(())
    }
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += byte as u32;
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bit_len: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            pos: 0,
            bit_buf: 0,
            bit_len: 0,
        }
    }
    fn bits(&mut self, count: u32) -> Result<u32, String> {
        while self.bit_len < count {
            let byte = *self.data.get(self.pos).ok_or("truncated DEFLATE stream")?;
            self.pos += 1;
            self.bit_buf |= (byte as u32) << self.bit_len;
            self.bit_len += 8;
        }
        let value = self.bit_buf & ((1u32 << count) - 1);
        self.bit_buf >>= count;
        self.bit_len -= count;
        Ok(value)
    }
    fn align_to_byte(&mut self) {
        let drop = self.bit_len % 8;
        self.bit_buf >>= drop;
        self.bit_len -= drop;
    }
    fn byte(&mut self) -> Result<u8, String> {
        debug_assert_eq!(self.bit_len % 8, 0);
        if self.bit_len >= 8 {
            Ok(self.bits(8)? as u8)
        } else {
            let byte = *self.data.get(self.pos).ok_or("truncated DEFLATE stream")?;
            self.pos += 1;
            Ok(byte)
        }
    }
    fn u16_le(&mut self) -> Result<u16, String> {
        let lo = self.byte()? as u16;
        let hi = self.byte()? as u16;
        Ok(lo | (hi << 8))
    }
}

/// Canonical Huffman decode table: counts per code length plus
/// symbols sorted by code (the classic zlib puff.c layout).
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err("Huffman code length over 15".into());
            }
            counts[len as usize] += 1;
        }
        counts[0] = 0;
        // Reject over-subscribed codes; allow the single-code and
        // empty cases DEFLATE permits for distance tables.
        let mut left: i32 = 1;
        for len in 1..16 {
            left <<= 1;
            left -= counts[len] as i32;
            if left < 0 {
                return Err("over-subscribed Huffman code".into());
            }
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.iter().filter(|&&l| l != 0).count()];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[offsets[len as usize] as usize] = symbol as u16;
                offsets[len as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader) -> Result<u16, String> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16 {
            code |= reader.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid Huffman code in DEFLATE stream".into())
    }
}

fn fixed_tables() -> (Huffman, Huffman) {
    let mut lit_lengths = [0u8; 288];
    lit_lengths[0..144].fill(8);
    lit_lengths[144..256].fill(9);
    lit_lengths[256..280].fill(7);
    lit_lengths[280..288].fill(8);
    let dist_lengths = [5u8; 32];
    (
        Huffman::new(&lit_lengths).expect("fixed literal table"),
        Huffman::new(&dist_lengths).expect("fixed distance table"),
    )
}

fn dynamic_tables(reader: &mut BitReader) -> Result<(Huffman, Huffman), String> {
    let hlit = reader.bits(5)? as usize + 257;
    let hdist = reader.bits(5)? as usize + 1;
    let hclen = reader.bits(4)? as usize + 4;
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut code_lengths = [0u8; 19];
    for &slot in ORDER.iter().take(hclen) {
        code_lengths[slot] = reader.bits(3)? as u8;
    }
    let code_table = Huffman::new(&code_lengths)?;
    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0;
    while i < total {
        let symbol = code_table.decode(reader)?;
        match symbol {
            0..=15 => {
                lengths[i] = symbol as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err("repeat code with no previous length".into());
                }
                let prev = lengths[i - 1];
                let repeat = 3 + reader.bits(2)? as usize;
                if i + repeat > total {
                    return Err("code length repeat overflows table".into());
                }
                lengths[i..i + repeat].fill(prev);
                i += repeat;
            }
            17 => {
                let repeat = 3 + reader.bits(3)? as usize;
                if i + repeat > total {
                    return Err("code length repeat overflows table".into());
                }
                i += repeat;
            }
            18 => {
                let repeat = 11 + reader.bits(7)? as usize;
                if i + repeat > total {
                    return Err("code length repeat overflows table".into());
                }
                i += repeat;
            }
            _ => return Err("bad code-length symbol".into()),
        }
    }
    if lengths[256] == 0 {
        return Err("dynamic table has no end-of-block code".into());
    }
    Ok((
        Huffman::new(&lengths[..hlit])?,
        Huffman::new(&lengths[hlit..])?,
    ))
}

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn inflate_block(
    reader: &mut BitReader,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
    max_output: usize,
) -> Result<(), String> {
    loop {
        let symbol = lit.decode(reader)?;
        match symbol {
            0..=255 => {
                out.push(symbol as u8);
                check_cap(out, max_output)?;
            }
            256 => return Ok(()),
            257..=285 => {
                let idx = (symbol - 257) as usize;
                let length = LENGTH_BASE[idx] + reader.bits(LENGTH_EXTRA[idx])? as usize;
                let dist_symbol = dist.decode(reader)? as usize;
                if dist_symbol >= 30 {
                    return Err("invalid DEFLATE distance code".into());
                }
                let distance =
                    DIST_BASE[dist_symbol] + reader.bits(DIST_EXTRA[dist_symbol])? as usize;
                if distance > out.len() {
                    return Err("DEFLATE distance reaches before output start".into());
                }
                let start = out.len() - distance;
                for i in 0..length {
                    let byte = out[start + i];
                    out.push(byte);
                }
                check_cap(out, max_output)?;
            }
            _ => return Err("invalid DEFLATE literal/length code".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    const PLAIN: &[u8] = b"Crabby Browser gzip slice: the quick brown crab jumps over \
        the lazy tide pool. Crabby Browser gzip slice: the quick brown crab jumps \
        over the lazy tide pool. Crabby Browser gzip slice: the quick brown crab \
        jumps over the lazy tide pool. Crabby Browser gzip slice: the quick brown \
        crab jumps over the lazy tide pool. Crabby Browser gzip slice: the quick \
        brown crab jumps over the lazy tide pool. Crabby Browser gzip slice: the \
        quick brown crab jumps over the lazy tide pool. Crabby Browser gzip slice: \
        the quick brown crab jumps over the lazy tide pool. Crabby Browser gzip \
        slice: the quick brown crab jumps over the lazy tide pool. ";

    #[test]
    fn gunzip_dynamic_huffman_vector() {
        // Produced by Python gzip.compress(level=9, mtime=0).
        let gz = unhex(
            "1f8b0800000000000203edccc91180201005d1547e0406e05122019cd2517490450ba217333\
             000ceddf554d0c6144c419e48014b658fe8d8d288b412aecc768769f5846d2bb67cf808b9db\
             fb75a76b41e299e045dc00d5b9cefde15e1f9943f078020000",
        );
        assert_eq!(PLAIN.len(), 632);
        assert_eq!(gunzip(&gz, 1 << 20).unwrap(), PLAIN);
    }

    #[test]
    fn unzlib_and_raw_deflate_vectors() {
        let zl = unhex(
            "78daedccc91180201005d1547e0406e05122019cd2517490450ba217333000ceddf554d0c6144\
             c419e48014b658fe8d8d288b412aecc768769f5846d2bb67cf808b9dbfb75a76b41e299e045dc00\
             d5b9cefde15e1751e499",
        );
        assert_eq!(unzlib(&zl, 1 << 20).unwrap(), PLAIN);
        assert_eq!(
            decode_content_encoding("deflate", &zl[2..zl.len() - 4], 1 << 20).unwrap(),
            PLAIN,
            "raw-deflate fallback"
        );
    }

    #[test]
    fn stored_block_and_identity() {
        let zl = unhex("7801011200edff68656c6c6f2073746f72656420776f726c6442da070e");
        assert_eq!(unzlib(&zl, 1024).unwrap(), b"hello stored world");
        assert_eq!(
            decode_content_encoding("identity", b"plain", 1024).unwrap(),
            b"plain"
        );
        assert!(decode_content_encoding("br", b"x", 1024).is_err());
    }

    #[test]
    fn corrupt_and_capped_streams_are_refused() {
        let mut gz = unhex(
            "1f8b0800000000000203edccc91180201005d1547e0406e05122019cd2517490450ba217333\
             000ceddf554d0c6144c419e48014b658fe8d8d288b412aecc768769f5846d2bb67cf808b9db\
             fb75a76b41e299e045dc00d5b9cefde15e1f9943f078020000",
        );
        assert!(gunzip(&gz, 100).is_err(), "output cap");
        let last = gz.len() - 5;
        gz[last] ^= 0xff; // corrupt CRC32
        assert!(gunzip(&gz, 1 << 20).is_err(), "CRC check");
        assert!(gunzip(b"not gzip at all......", 1024).is_err());
        assert!(inflate(&[0xff, 0xff, 0xff], 1024).is_err());
    }
}

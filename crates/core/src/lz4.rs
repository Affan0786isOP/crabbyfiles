//! LZ4 frame decoder, std only. No encoder.
//!
//! Implemented from the LZ4 frame format specification:
//! - Standard frames (magic `0x184D2204`): FLG/BD descriptor with
//!   header-checksum verification, optional content size and
//!   content checksum (xxHash-32), optional per-block checksums
//!   (xxHash-32 of the *compressed* block bytes), independent and
//!   dependent (block-linked) blocks, stored (uncompressed) blocks.
//! - Skippable frames (`0x184D2A50..=0x184D2A5F`) and concatenated
//!   frames.
//! - Legacy frames (magic `0x184C2102`): fixed 8 MiB blocks, no
//!   checksums; offsets may reference earlier output, matching how
//!   the legacy writer linked its blocks.
//!
//! Not supported, reported as [`ArchiveError::Unsupported`]: frames
//! naming an external dictionary (nonzero dictionary ID). Output is
//! capped during decoding, never allocated at a declared size first:
//! a lying content-size field cannot force an allocation.

use crate::archive::{ArchiveError, Result};

const MAGIC: u32 = 0x184D_2204;
const LEGACY_MAGIC: u32 = 0x184C_2102;
const SKIPPABLE_MIN: u32 = 0x184D_2A50;
const SKIPPABLE_MAX: u32 = 0x184D_2A5F;
const LEGACY_BLOCK_MAX: usize = 8 << 20;
/// Default output cap, matching the other single-file decoders.
const MAX_OUTPUT: u64 = 4 << 30;

/// True if `data` starts with an LZ4 frame, legacy-frame, or
/// skippable-frame magic.
pub fn is_lz4(data: &[u8]) -> bool {
    if data.len() < 4 {
        return false;
    }
    let magic = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    magic == MAGIC || magic == LEGACY_MAGIC || (SKIPPABLE_MIN..=SKIPPABLE_MAX).contains(&magic)
}

fn invalid(msg: &'static str) -> ArchiveError {
    ArchiveError::Invalid(msg)
}

// ---------- xxHash-32 (header / block / content checksums) ----------

fn xxh32(data: &[u8], seed: u32) -> u32 {
    const P1: u32 = 0x9E37_79B1;
    const P2: u32 = 0x85EB_CA77;
    const P3: u32 = 0xC2B2_AE3D;
    const P4: u32 = 0x27D4_EB2F;
    const P5: u32 = 0x1656_67B1;
    fn round(acc: u32, input: u32) -> u32 {
        acc.wrapping_add(input.wrapping_mul(P2))
            .rotate_left(13)
            .wrapping_mul(P1)
    }
    let mut pos = 0usize;
    let mut hash = if data.len() >= 16 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while pos + 16 <= data.len() {
            v1 = round(
                v1,
                u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()),
            );
            v2 = round(
                v2,
                u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()),
            );
            v3 = round(
                v3,
                u32::from_le_bytes(data[pos + 8..pos + 12].try_into().unwrap()),
            );
            v4 = round(
                v4,
                u32::from_le_bytes(data[pos + 12..pos + 16].try_into().unwrap()),
            );
            pos += 16;
        }
        v1.rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18))
    } else {
        seed.wrapping_add(P5)
    };
    hash = hash.wrapping_add(data.len() as u32);
    while pos + 4 <= data.len() {
        hash = hash
            .wrapping_add(
                u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()).wrapping_mul(P3),
            )
            .rotate_left(17)
            .wrapping_mul(P4);
        pos += 4;
    }
    while pos < data.len() {
        hash = hash
            .wrapping_add((data[pos] as u32).wrapping_mul(P5))
            .rotate_left(11)
            .wrapping_mul(P1);
        pos += 1;
    }
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(P2);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(P3);
    hash ^= hash >> 16;
    hash
}

// ---------- block decoder ----------

/// Decode one LZ4 block into `out`. `block_floor` is the output
/// length below which a match offset may not reach: the block start
/// for independent blocks, 0 for dependent/legacy blocks (the u16
/// offset itself bounds the reach to the 64 KiB window). The block
/// may grow `out` by at most `block_max` bytes and never past
/// `max_output` in total; both are enforced while decoding.
fn decode_block(
    data: &[u8],
    out: &mut Vec<u8>,
    block_floor: usize,
    block_max: usize,
    max_output: u64,
) -> Result<()> {
    let block_start = out.len();
    let mut pos = 0usize;
    // Extended-length reader shared by literal and match lengths:
    // 255-terminated byte sum, bounded by the input that remains.
    fn extended_len(data: &[u8], pos: &mut usize) -> Result<usize> {
        let mut len = 0usize;
        loop {
            let byte = *data.get(*pos).ok_or(invalid("lz4 block truncated"))?;
            *pos += 1;
            len = len
                .checked_add(byte as usize)
                .ok_or(invalid("lz4 length overflow"))?;
            if byte != 255 {
                return Ok(len);
            }
        }
    }
    loop {
        let token = *data.get(pos).ok_or(invalid("lz4 block truncated"))?;
        pos += 1;
        let mut literal_len = (token >> 4) as usize;
        if literal_len == 15 {
            literal_len += extended_len(data, &mut pos)?;
        }
        let literals = data
            .get(pos..pos + literal_len)
            .ok_or(invalid("lz4 literals truncated"))?;
        pos += literal_len;
        check_growth(out.len(), literal_len, block_start, block_max, max_output)?;
        out.extend_from_slice(literals);
        if pos == data.len() {
            // Final sequence: literals only, no offset follows.
            return Ok(());
        }
        let offset_bytes = data
            .get(pos..pos + 2)
            .ok_or(invalid("lz4 block truncated"))?;
        let offset = u16::from_le_bytes([offset_bytes[0], offset_bytes[1]]) as usize;
        pos += 2;
        if offset == 0 {
            return Err(invalid("lz4 zero match offset"));
        }
        if offset > out.len() - block_floor {
            return Err(invalid("lz4 match offset before block start"));
        }
        let mut match_len = (token & 0x0F) as usize + 4;
        if match_len == 19 {
            match_len += extended_len(data, &mut pos)?;
        }
        check_growth(out.len(), match_len, block_start, block_max, max_output)?;
        let mut src = out.len() - offset;
        for _ in 0..match_len {
            let byte = out[src];
            out.push(byte);
            src += 1;
        }
        if pos == data.len() {
            // Block ends exactly after a match, with no final
            // literals-only sequence. Encoders are required to
            // emit that final sequence, but the bytes here are
            // unambiguous, so accept rather than refuse.
            return Ok(());
        }
    }
}

fn check_growth(
    current: usize,
    add: usize,
    block_start: usize,
    block_max: usize,
    max_output: u64,
) -> Result<()> {
    if current - block_start + add > block_max {
        return Err(invalid("lz4 block exceeds declared block maximum"));
    }
    if current as u64 + add as u64 > max_output {
        return Err(ArchiveError::LimitExceeded(format!(
            "decompressed data exceeds {max_output} bytes"
        )));
    }
    Ok(())
}

// ---------- frame decoder ----------

fn read_u32(data: &[u8], pos: &mut usize) -> Result<u32> {
    let bytes = data
        .get(*pos..*pos + 4)
        .ok_or(invalid("lz4 frame truncated"))?;
    *pos += 4;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

/// Decode a whole LZ4 stream (one or more frames, skippable frames
/// interspersed, legacy frames included).
pub fn decode_lz4(data: &[u8]) -> Result<Vec<u8>> {
    decode_lz4_capped(data, MAX_OUTPUT)
}

/// [`decode_lz4`] with a hard output cap enforced during decoding.
pub fn decode_lz4_capped(data: &[u8], max_output: u64) -> Result<Vec<u8>> {
    if data.is_empty() {
        return Err(invalid("empty lz4 stream"));
    }
    let mut out: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let magic = read_u32(data, &mut pos)?;
        if (SKIPPABLE_MIN..=SKIPPABLE_MAX).contains(&magic) {
            let size = read_u32(data, &mut pos)? as usize;
            pos = pos
                .checked_add(size)
                .filter(|&end| end <= data.len())
                .ok_or(invalid("lz4 skippable frame truncated"))?;
        } else if magic == MAGIC {
            decode_frame(data, &mut pos, &mut out, max_output)?;
        } else if magic == LEGACY_MAGIC {
            decode_legacy_frame(data, &mut pos, &mut out, max_output)?;
        } else {
            return Err(invalid("not an lz4 frame"));
        }
    }
    Ok(out)
}

fn decode_frame(data: &[u8], pos: &mut usize, out: &mut Vec<u8>, max_output: u64) -> Result<()> {
    let descriptor_start = *pos;
    let flg = *data.get(*pos).ok_or(invalid("lz4 frame truncated"))?;
    let bd = *data.get(*pos + 1).ok_or(invalid("lz4 frame truncated"))?;
    *pos += 2;
    if flg >> 6 != 1 {
        return Err(invalid("unsupported lz4 frame version"));
    }
    if flg & 0x02 != 0 {
        return Err(invalid("lz4 reserved flag bit set"));
    }
    let block_independent = flg & 0x20 != 0;
    let block_checksum = flg & 0x10 != 0;
    let has_content_size = flg & 0x08 != 0;
    let content_checksum = flg & 0x04 != 0;
    let has_dict_id = flg & 0x01 != 0;
    if bd & 0x8F != 0 {
        return Err(invalid("lz4 reserved block-descriptor bits set"));
    }
    let block_max = match (bd >> 4) & 0x07 {
        4 => 64 << 10,
        5 => 256 << 10,
        6 => 1 << 20,
        7 => 4 << 20,
        _ => return Err(invalid("invalid lz4 block maximum size")),
    };
    let content_size = if has_content_size {
        let bytes = data
            .get(*pos..*pos + 8)
            .ok_or(invalid("lz4 frame truncated"))?;
        *pos += 8;
        Some(u64::from_le_bytes(bytes.try_into().unwrap()))
    } else {
        None
    };
    if let Some(size) = content_size {
        // Checked against the cap up front (never allocated at the
        // declared size): a frame claiming more than the caller
        // allows fails before any block is decoded.
        if out.len() as u64 + size > max_output {
            return Err(ArchiveError::LimitExceeded(format!(
                "decompressed data exceeds {max_output} bytes"
            )));
        }
    }
    if has_dict_id {
        let dict_id = read_u32(data, pos)?;
        if dict_id != 0 {
            return Err(ArchiveError::Unsupported(
                "lz4 frame with external dictionary",
            ));
        }
    }
    let header_checksum = *data.get(*pos).ok_or(invalid("lz4 frame truncated"))?;
    let expected = ((xxh32(&data[descriptor_start..*pos], 0) >> 8) & 0xFF) as u8;
    if header_checksum != expected {
        return Err(invalid("lz4 header checksum mismatch"));
    }
    *pos += 1;

    let frame_start = out.len();
    loop {
        let block_header = read_u32(data, pos)?;
        if block_header == 0 {
            break; // EndMark
        }
        let stored = block_header & 0x8000_0000 != 0;
        let block_size = (block_header & 0x7FFF_FFFF) as usize;
        if block_size > block_max {
            return Err(invalid("lz4 block exceeds declared block maximum"));
        }
        let block = data
            .get(*pos..*pos + block_size)
            .ok_or(invalid("lz4 block truncated"))?;
        *pos += block_size;
        if block_checksum {
            let stored_checksum = read_u32(data, pos)?;
            if stored_checksum != xxh32(block, 0) {
                return Err(invalid("lz4 block checksum mismatch"));
            }
        }
        if stored {
            check_growth(out.len(), block_size, out.len(), block_max, max_output)?;
            out.extend_from_slice(block);
        } else {
            let floor = if block_independent { out.len() } else { 0 };
            decode_block(block, out, floor, block_max, max_output)?;
        }
    }
    if let Some(size) = content_size {
        if (out.len() - frame_start) as u64 != size {
            return Err(invalid("lz4 content size mismatch"));
        }
    }
    if content_checksum {
        let stored_checksum = read_u32(data, pos)?;
        if stored_checksum != xxh32(&out[frame_start..], 0) {
            return Err(invalid("lz4 content checksum mismatch"));
        }
    }
    Ok(())
}

fn decode_legacy_frame(
    data: &[u8],
    pos: &mut usize,
    out: &mut Vec<u8>,
    max_output: u64,
) -> Result<()> {
    // Legacy frames have no EndMark: blocks run until the input is
    // exhausted or a following frame magic appears where a block
    // size would sit. A block size that would overrun the input is
    // truncation, not a frame boundary.
    loop {
        if *pos == data.len() {
            return Ok(());
        }
        if data.len() - *pos >= 4 {
            let next = u32::from_le_bytes(data[*pos..*pos + 4].try_into().unwrap());
            if next == MAGIC
                || next == LEGACY_MAGIC
                || (SKIPPABLE_MIN..=SKIPPABLE_MAX).contains(&next)
            {
                return Ok(());
            }
        }
        let block_size = read_u32(data, pos)? as usize;
        if block_size > LEGACY_BLOCK_MAX {
            return Err(invalid("lz4 legacy block too large"));
        }
        let block = data
            .get(*pos..*pos + block_size)
            .ok_or(invalid("lz4 legacy block truncated"))?;
        *pos += block_size;
        if block_size == 0 {
            return Err(invalid("lz4 legacy empty block"));
        }
        decode_block(block, out, 0, LEGACY_BLOCK_MAX, max_output)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::crc32;

    fn fixture(hex: &str) -> Vec<u8> {
        let hex: String = hex.chars().filter(|c| !c.is_whitespace()).collect();
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    fn pattern() -> Vec<u8> {
        (0..200_000usize)
            .map(|i| ((i * 31 + i / 251) % 256) as u8)
            .collect()
    }

    #[test]
    fn xxh32_vectors() {
        assert_eq!(xxh32(b"", 0), 0x02CC_5D05);
        assert_eq!(xxh32(b"hello hello hello", 0), 0x879B_CDB1);
        assert_eq!(xxh32(&vec![b'A'; 100_000], 0), 0xD63A_7BC4);
    }

    #[test]
    fn producer_fixtures() {
        // All fixtures produced by the reference LZ4 library via
        // python-lz4 `lz4.frame.compress`.
        assert_eq!(
            decode_lz4(&fixture(include_str!("lz4_fixture_small.hex"))).unwrap(),
            b"hello lz4 world\n".repeat(4)
        );
        assert_eq!(
            decode_lz4(&fixture(include_str!("lz4_fixture_empty.hex"))).unwrap(),
            Vec::<u8>::new()
        );
        assert_eq!(
            decode_lz4(&fixture(include_str!("lz4_fixture_concat.hex"))).unwrap(),
            b"first frame\nsecond frame\n"
        );
        for name in [
            include_str!("lz4_fixture_linked.hex"),
            include_str!("lz4_fixture_independent.hex"),
        ] {
            let decoded = decode_lz4(&fixture(name)).unwrap();
            assert_eq!(decoded, pattern());
            assert_eq!(crc32(&decoded), 0x7C5D_67E6);
        }
        let rand = decode_lz4(&fixture(include_str!("lz4_fixture_rand.hex"))).unwrap();
        assert_eq!(rand.len(), 20_000);
        assert_eq!(crc32(&rand), 0x6A95_AB42);
    }

    #[test]
    fn detection() {
        assert!(is_lz4(&fixture(include_str!("lz4_fixture_small.hex"))));
        assert!(is_lz4(&LEGACY_MAGIC.to_le_bytes()));
        assert!(is_lz4(&SKIPPABLE_MIN.to_le_bytes()));
        assert!(!is_lz4(b"PK\x03\x04"));
        assert!(!is_lz4(b""));
        assert!(!is_lz4(&[0x04, 0x22]));
    }

    /// Hand-built frame around one raw block payload, for hostile
    /// variants the producer would never emit.
    fn frame(flg: u8, bd: u8, blocks: &[u8]) -> Vec<u8> {
        let mut data = MAGIC.to_le_bytes().to_vec();
        let descriptor_at = data.len();
        data.extend_from_slice(&[flg, bd]);
        let hc = ((xxh32(&data[descriptor_at..], 0) >> 8) & 0xFF) as u8;
        data.push(hc);
        data.extend_from_slice(blocks);
        data.extend_from_slice(&0u32.to_le_bytes());
        data
    }

    fn block(payload: &[u8], stored: bool) -> Vec<u8> {
        let mut data = ((payload.len() as u32) | if stored { 0x8000_0000 } else { 0 })
            .to_le_bytes()
            .to_vec();
        data.extend_from_slice(payload);
        data
    }

    #[test]
    fn hostile_frames_refused() {
        // Bad header checksum.
        let mut bad = frame(0x40, 0x40, &block(b"abc", true));
        bad[6] ^= 0xFF;
        assert!(decode_lz4(&bad).is_err());
        // Reserved flag / version / block-max code.
        assert!(decode_lz4(&frame(0x42, 0x40, &[])).is_err());
        assert!(decode_lz4(&frame(0x00, 0x40, &[])).is_err());
        assert!(decode_lz4(&frame(0x40, 0x30, &[])).is_err());
        assert!(decode_lz4(&frame(0x40, 0xC0, &[])).is_err());
        // Block larger than the declared 64 KiB maximum.
        let big = vec![0u8; 70_000];
        assert!(decode_lz4(&frame(0x40, 0x40, &block(&big, true))).is_err());
        // Truncations at every prefix of a real frame: never panic,
        // and only the full frame decodes.
        let good = fixture(include_str!("lz4_fixture_small.hex"));
        for cut in 0..good.len() {
            assert!(decode_lz4(&good[..cut]).is_err(), "cut {cut}");
        }
        // Trailing garbage after a complete frame.
        let mut trailing = good.clone();
        trailing.extend_from_slice(b"junk");
        assert!(decode_lz4(&trailing).is_err());
        // Content checksum / block checksum corruption.
        let mut bad_content = good.clone();
        let last = bad_content.len() - 1;
        bad_content[last] ^= 0xFF;
        assert!(decode_lz4(&bad_content).is_err());
        // Output cap enforced during decoding.
        assert!(matches!(
            decode_lz4_capped(&good, 10),
            Err(ArchiveError::LimitExceeded(_))
        ));
    }

    #[test]
    fn hostile_blocks_refused() {
        // Zero offset.
        let payload = [0x10, b'a', 0x00, 0x00];
        assert!(decode_lz4(&frame(0x40, 0x40, &block(&payload, false))).is_err());
        // Offset reaching before an independent block's start: the
        // second block tries to copy from the first block's output.
        let first = block(&[0x40, b'a', b'b', b'c', b'd'], false);
        let second = block(&[0x04, 0x04, 0x00], false); // 0 literals, offset 4
        let mut blocks = first.clone();
        blocks.extend_from_slice(&second);
        assert!(decode_lz4(&frame(0x60, 0x40, &blocks)).is_err());
        // The same bytes are legal in a dependent (linked) frame.
        assert_eq!(
            decode_lz4(&frame(0x40, 0x40, &blocks)).unwrap(),
            b"abcdabcdabcd"
        );
        // Literal length overrunning the block.
        assert!(decode_lz4(&frame(0x40, 0x40, &block(&[0xF0, 0xFF], false))).is_err());
        // Match length extension running off the end.
        let payload = [0x1F, b'a', 0x01, 0x00, 0xFF, 0xFF];
        assert!(decode_lz4(&frame(0x40, 0x40, &block(&payload, false))).is_err());
    }

    #[test]
    fn legacy_frame() {
        // One legacy block built by hand: token 0x30 is 3 literals
        // ("abc") plus a match of length 4 at offset 3.
        let payload = [0x30, b'a', b'b', b'c', 0x03, 0x00];
        let mut data = LEGACY_MAGIC.to_le_bytes().to_vec();
        data.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        data.extend_from_slice(&payload);
        assert_eq!(decode_lz4(&data).unwrap(), b"abcabca");
        // Legacy followed by a standard frame.
        let mut both = data.clone();
        both.extend_from_slice(&fixture(include_str!("lz4_fixture_small.hex")));
        let decoded = decode_lz4(&both).unwrap();
        assert!(decoded.starts_with(b"abcabcahello lz4"));
        // Truncated legacy block.
        assert!(decode_lz4(&data[..data.len() - 1]).is_err());
    }

    #[test]
    fn mutation_sweep_never_panics() {
        let good = fixture(include_str!("lz4_fixture_linked.hex"));
        for i in 0..good.len() {
            let mut mutated = good.clone();
            mutated[i] ^= 0xFF;
            let _ = decode_lz4_capped(&mutated, 1 << 20);
        }
        let small = fixture(include_str!("lz4_fixture_small.hex"));
        for i in 0..small.len() {
            for mask in [0x01u8, 0x80, 0xFF] {
                let mut mutated = small.clone();
                mutated[i] ^= mask;
                let _ = decode_lz4_capped(&mutated, 1 << 20);
            }
        }
    }
}

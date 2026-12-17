//! RAR archive reader (RAR5 and RAR 1.5-4.x, stored entries), std only.
//!
//! Implemented from the published header layouts. RAR5: 8-byte
//! signature, then a chain of blocks. Each block is a header (CRC-32,
//! vint header size/type/flags, optional extra-area and data-area sizes,
//! type-specific fields, optional extra records) followed by its data
//! area. File/service headers carry file flags, unpacked size,
//! attributes, optional mtime/data-CRC32, compression information
//! (algorithm version, solid flag, method, dictionary size), host OS
//! and a UTF-8 name; extra records can add encryption settings, a
//! BLAKE2sp hash, high-precision times, link redirection and more.
//!
//! RAR 1.5-4.x: 7-byte signature, then fixed-layout blocks (16-bit
//! header CRC, type, flags, header size, optional ADD_SIZE data-area
//! size). File headers carry packed/unpacked sizes (with optional
//! 64-bit high halves), host OS, data CRC-32, DOS mtime, unpack
//! version, method (0x30 stored .. 0x35 best), attributes and a name
//! (plain, UTF-8, or the compact encoded-Unicode form), optionally
//! followed by an encryption salt and extended times. Service,
//! comment, authenticity and recovery-record blocks are skipped.
//!
//! Honest limits: the RAR compression algorithm itself is not
//! published (the UnRAR source is the only public description, and it
//! is license-restricted), so only **stored** entries (method 0) can
//! be read or extracted, in either format generation. Compressed
//! entries still list with full metadata; reading one returns
//! [`ArchiveError::Unsupported`]. Encrypted headers/files and
//! multi-volume (split) entries are likewise `Unsupported`, never
//! silently mis-decoded; stored data is CRC-32-verified on read.
//! Symlink/hardlink entries (RAR5 redirection extra record, RAR4
//! Unix symlink mode) are listed but never created on disk,
//! mirroring the TAR reader. There is no RAR writer (the format is
//! proprietary).

use crate::archive::{
    crc32, create_contained_dir, dos_datetime_to_unix, prepare_dest, safe_join,
    write_contained_file, ArchiveError, ExtractionBudget, Result,
};
#[cfg(any(unix, test))]
use std::fs;
use std::path::PathBuf;

pub const RAR5_SIGNATURE: &[u8; 8] = b"Rar!\x1a\x07\x01\x00";
const RAR4_SIGNATURE: &[u8; 7] = b"Rar!\x1a\x07\x00";

const HEADER_MAIN: u64 = 1;
const HEADER_FILE: u64 = 2;
const HEADER_SERVICE: u64 = 3;
const HEADER_ENCRYPTION: u64 = 4;
const HEADER_END: u64 = 5;

const FLAG_EXTRA_AREA: u64 = 0x0001;
const FLAG_DATA_AREA: u64 = 0x0002;
const FLAG_SKIP_UNKNOWN: u64 = 0x0004;
const FLAG_SPLIT_BEFORE: u64 = 0x0008;
const FLAG_SPLIT_AFTER: u64 = 0x0010;

const FILE_FLAG_DIRECTORY: u64 = 0x0001;
const FILE_FLAG_MTIME: u64 = 0x0002;
const FILE_FLAG_CRC32: u64 = 0x0004;
const FILE_FLAG_UNKNOWN_SIZE: u64 = 0x0008;

/// Extra record types in a file header.
const EXTRA_ENCRYPTION: u64 = 1;
const EXTRA_HASH: u64 = 2;
const EXTRA_TIME: u64 = 3;
const EXTRA_REDIRECTION: u64 = 5;

/// Spec: the header-size vint is at most 3 bytes, so a header is at
/// most ~2 MiB. Allow some slack, reject absurd claims.
const MAX_HEADER_SIZE: u64 = 16 * 1024 * 1024;
/// Self-extracting archives carry a stub before the signature; RAR
/// searches the first megabyte for it.
const SFX_SEARCH_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RarEntry {
    pub name: String,
    /// Unpacked size (packed size when the header says "unknown").
    pub size: u64,
    pub packed_size: u64,
    pub is_dir: bool,
    pub mtime_unix: Option<i64>,
    /// Unix mode (permission bits) when the host OS is Unix.
    pub mode: Option<u32>,
    /// Compression method: 0 = stored, 1..=5 = fastest..best
    /// (RAR4 method bytes 0x30..=0x35 are normalized to this).
    pub method: u8,
    /// Algorithm version: RAR5 compression information
    /// (0 = RAR 5.0, 1 = RAR 7.0), or the RAR4 unpack version
    /// (15, 20, 26 or 29).
    pub algorithm_version: u8,
    pub solid: bool,
    /// Normalized host OS: 0 = Windows/other, 1 = Unix
    /// (RAR4 host byte 3 maps to 1).
    pub host_os: u64,
    /// An encryption extra record is present on this file.
    pub encrypted: bool,
    /// The entry's data continues from/to another volume.
    pub split: bool,
    /// Link target when a redirection extra record marks this entry
    /// as a symlink/hardlink/junction. Such entries are never
    /// created on disk by [`extract_rar`].
    pub link_target: Option<String>,
    /// Offset of the data area within the archive bytes.
    data_offset: usize,
    data_crc32: Option<u32>,
}

impl RarEntry {
    /// Stored data CRC-32 from the header, when present (listing
    /// depth: shown in archive managers, verified on read).
    pub fn crc32(&self) -> Option<u32> {
        self.data_crc32
    }

    /// True when [`read_rar_entry`] can return this entry's bytes.
    pub fn is_stored(&self) -> bool {
        self.method == 0 && !self.encrypted && !self.split && self.link_target.is_none()
    }
}

/// Strict magic check (signature at offset 0). The parser itself
/// also tolerates a self-extracting stub before the signature.
pub fn is_rar5(data: &[u8]) -> bool {
    data.starts_with(RAR5_SIGNATURE)
}

/// RAR 1.5-4.x signature (strict magic check at offset 0; the
/// parser itself also tolerates a self-extracting stub).
pub fn is_rar4(data: &[u8]) -> bool {
    data.starts_with(RAR4_SIGNATURE)
}

/// Locate a RAR signature, tolerating a self-extracting stub.
/// Returns (offset, is_rar5); the earliest signature in the search
/// window wins.
fn find_signature(data: &[u8]) -> Option<(usize, bool)> {
    if is_rar5(data) {
        return Some((0, true));
    }
    if is_rar4(data) {
        return Some((0, false));
    }
    let limit = data.len().min(SFX_SEARCH_LIMIT);
    let window = &data[..limit];
    let rar5 = window
        .windows(RAR5_SIGNATURE.len())
        .position(|w| w == RAR5_SIGNATURE);
    let rar4 = window
        .windows(RAR4_SIGNATURE.len())
        .position(|w| w == RAR4_SIGNATURE);
    match (rar4, rar5) {
        (Some(a), Some(b)) if a < b => Some((a, false)),
        (_, Some(b)) => Some((b, true)),
        (Some(a), None) => Some((a, false)),
        (None, None) => None,
    }
}

/// Cursor over a header slice with vint decoding.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    /// Variable-length unsigned integer: 7 data bits per byte,
    /// least-significant group first, high bit = continuation.
    /// Writers may pad with leading 0x80 bytes; values are capped
    /// at 64 bits (at most 10 bytes).
    fn vint(&mut self) -> Result<u64> {
        let mut value: u64 = 0;
        let mut shift = 0u32;
        for _ in 0..10 {
            let byte = *self
                .data
                .get(self.pos)
                .ok_or(ArchiveError::Invalid("rar header truncated"))?;
            self.pos += 1;
            let low = (byte & 0x7f) as u64;
            if shift == 63 && low > 1 {
                return Err(ArchiveError::Invalid("rar vint overflows 64 bits"));
            }
            value |= low << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
            if shift >= 70 {
                break;
            }
        }
        Err(ArchiveError::Invalid("rar vint too long"))
    }

    fn u32_le(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(ArchiveError::Invalid("rar header overflow"))?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or(ArchiveError::Invalid("rar header truncated"))?;
        self.pos = end;
        Ok(slice)
    }
}

struct BlockHeader {
    header_type: u64,
    flags: u64,
    /// Header fields after the common prefix, excluding extra area.
    fields: std::ops::Range<usize>,
    extra: std::ops::Range<usize>,
    data: std::ops::Range<usize>,
    /// Offset just past this block (header + data area).
    next: usize,
}

/// Parse one block header at `offset` (pointing at its CRC32).
/// Returns `Ok(None)` at a clean end of input.
fn parse_block(data: &[u8], offset: usize) -> Result<Option<BlockHeader>> {
    if offset >= data.len() {
        return Ok(None);
    }
    if data.len() - offset < 5 {
        return Err(ArchiveError::Invalid(
            "rar trailing bytes after last header",
        ));
    }
    let stored_crc = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
    // The header-size vint follows the CRC; the CRC covers the size
    // field through the end of the extra area (not the data area).
    let mut size_reader = Reader::new(&data[offset + 4..]);
    let header_size = size_reader.vint()?;
    if header_size > MAX_HEADER_SIZE {
        return Err(ArchiveError::Invalid("rar header size implausible"));
    }
    let size_field_len = size_reader.pos;
    let header_start = offset + 4 + size_field_len;
    let header_end = header_start
        .checked_add(header_size as usize)
        .ok_or(ArchiveError::Invalid("rar header overflow"))?;
    let header = data
        .get(header_start..header_end)
        .ok_or(ArchiveError::Invalid("rar header truncated"))?;
    if crc32(&data[offset + 4..header_end]) != stored_crc {
        return Err(ArchiveError::Invalid("rar header crc mismatch"));
    }

    let mut reader = Reader::new(header);
    let header_type = reader.vint()?;
    let flags = reader.vint()?;
    let extra_size = if flags & FLAG_EXTRA_AREA != 0 {
        reader.vint()? as usize
    } else {
        0
    };
    let data_size = if flags & FLAG_DATA_AREA != 0 {
        reader.vint()?
    } else {
        0
    };
    if extra_size > reader.remaining() {
        return Err(ArchiveError::Invalid("rar extra area larger than header"));
    }
    let fields_end = header.len() - extra_size;
    if reader.pos > fields_end {
        return Err(ArchiveError::Invalid(
            "rar header fields overrun extra area",
        ));
    }
    let data_start = header_end;
    let data_end = data_start
        .checked_add(data_size as usize)
        .ok_or(ArchiveError::Invalid("rar data area overflow"))?;
    if data_end > data.len() {
        return Err(ArchiveError::Invalid("rar data area truncated"));
    }
    Ok(Some(BlockHeader {
        header_type,
        flags,
        fields: header_start + reader.pos..header_start + fields_end,
        extra: header_start + fields_end..header_end,
        data: data_start..data_end,
        next: data_end,
    }))
}

/// Extra records: sequence of (record size vint, record type vint,
/// payload). The size counts the type field plus payload.
fn parse_extra_records(extra: &[u8]) -> Result<Vec<(u64, &[u8])>> {
    let mut records = Vec::new();
    let mut reader = Reader::new(extra);
    while reader.remaining() > 0 {
        let size = reader.vint()? as usize;
        let start = reader.pos;
        let end = start
            .checked_add(size)
            .ok_or(ArchiveError::Invalid("rar extra record overflow"))?;
        if end > extra.len() || size == 0 {
            return Err(ArchiveError::Invalid("rar extra record truncated"));
        }
        let mut rec = Reader::new(&extra[start..end]);
        let record_type = rec.vint()?;
        records.push((record_type, &extra[start + rec.pos..end]));
        reader.pos = end;
    }
    Ok(records)
}

fn parse_file_header(data: &[u8], block: &BlockHeader, service: bool) -> Result<Option<RarEntry>> {
    let mut reader = Reader::new(&data[block.fields.clone()]);
    let file_flags = reader.vint()?;
    let unpacked_size = reader.vint()?;
    let attributes = reader.vint()?;
    let mtime = if file_flags & FILE_FLAG_MTIME != 0 {
        Some(reader.u32_le()? as i64)
    } else {
        None
    };
    let data_crc32 = if file_flags & FILE_FLAG_CRC32 != 0 {
        Some(reader.u32_le()?)
    } else {
        None
    };
    let compression = reader.vint()?;
    let host_os = reader.vint()?;
    let name_len = reader.vint()? as usize;
    let name_bytes = reader.take(name_len)?;
    let name = String::from_utf8_lossy(name_bytes).into_owned();

    if service {
        // Comments, recovery records, NTFS streams, quick-open
        // data: belongs to the archive or the preceding file, not
        // a listable entry.
        return Ok(None);
    }

    let packed_size = (block.data.end - block.data.start) as u64;
    let size = if file_flags & FILE_FLAG_UNKNOWN_SIZE != 0 {
        packed_size
    } else {
        unpacked_size
    };
    let mut is_dir = file_flags & FILE_FLAG_DIRECTORY != 0 || name.ends_with('/');
    let mode = if host_os == 1 {
        // Unix mode, possibly with file-type bits.
        if attributes & 0o170000 == 0o040000 {
            is_dir = true;
        }
        Some((attributes & 0o7777) as u32)
    } else {
        if attributes & 0x10 != 0 {
            is_dir = true; // FILE_ATTRIBUTE_DIRECTORY
        }
        None
    };

    let mut encrypted = false;
    let mut link_target = None;
    let mut mtime = mtime;
    for (record_type, payload) in parse_extra_records(&data[block.extra.clone()])? {
        match record_type {
            EXTRA_ENCRYPTION => encrypted = true,
            EXTRA_HASH => {} // BLAKE2sp; CRC32 already verified on read.
            EXTRA_TIME => {
                // Flags: 0x01 unix format, 0x02 mtime, 0x04 ctime,
                // 0x08 atime. Unix times are uint32 seconds; Windows
                // times are uint64 FILETIME. Only mtime is used.
                let mut rec = Reader::new(payload);
                if let Ok(time_flags) = rec.vint() {
                    if time_flags & 0x02 != 0 {
                        if time_flags & 0x01 != 0 {
                            if let Ok(secs) = rec.u32_le() {
                                mtime = Some(secs as i64);
                            }
                        } else if let Ok(bytes) = rec.take(8) {
                            let filetime = u64::from_le_bytes(bytes.try_into().unwrap());
                            // 100ns ticks since 1601-01-01.
                            let unix = filetime / 10_000_000;
                            if unix >= 11_644_473_600 {
                                mtime = Some((unix - 11_644_473_600) as i64);
                            }
                        }
                    }
                }
            }
            EXTRA_REDIRECTION => {
                // Type vint (1 unix symlink, 2 windows symlink,
                // 3 junction, 4 hard link, 5 file copy), flags
                // vint, target name length vint, target name.
                let mut rec = Reader::new(payload);
                let parsed = (|| -> Result<String> {
                    let _link_type = rec.vint()?;
                    let _link_flags = rec.vint()?;
                    let len = rec.vint()? as usize;
                    Ok(String::from_utf8_lossy(rec.take(len)?).into_owned())
                })();
                if let Ok(target) = parsed {
                    link_target = Some(target);
                }
            }
            _ => {} // Version, owner, service data, future records.
        }
    }

    Ok(Some(RarEntry {
        name: name.trim_end_matches('/').to_string(),
        size,
        packed_size,
        is_dir,
        mtime_unix: mtime,
        mode,
        method: ((compression >> 7) & 0x7) as u8,
        algorithm_version: (compression & 0x3f) as u8,
        solid: compression & 0x40 != 0,
        host_os,
        encrypted,
        split: block.flags & (FLAG_SPLIT_BEFORE | FLAG_SPLIT_AFTER) != 0,
        link_target,
        data_offset: block.data.start,
        data_crc32,
    }))
}

// ---------- RAR 1.5-4.x ----------

const HEAD3_MAIN: u8 = 0x73;
const HEAD3_FILE: u8 = 0x74;
const HEAD3_SERVICE: u8 = 0x7a;
const HEAD3_ENDARC: u8 = 0x7b;

/// Common block flag: ADD_SIZE field (and a data area) present.
/// For file/service headers ADD_SIZE coincides with PACK_SIZE.
const HD_ADD_SIZE: u16 = 0x8000;
/// Common block flag: older versions may skip/remove this block.
const HD_SKIP_UNKNOWN: u16 = 0x4000;

const MHD_PASSWORD: u16 = 0x0080;

const LHD_SPLIT_BEFORE: u16 = 0x0001;
const LHD_SPLIT_AFTER: u16 = 0x0002;
const LHD_PASSWORD: u16 = 0x0004;
const LHD_SOLID: u16 = 0x0010;
/// Dictionary-size bits; all set marks a directory.
const LHD_DICT_MASK: u16 = 0x00e0;
const LHD_LARGE: u16 = 0x0100;
const LHD_UNICODE: u16 = 0x0200;
const LHD_SALT: u16 = 0x0400;
const LHD_EXTTIME: u16 = 0x1000;

fn u16_le(data: &[u8], at: usize) -> Result<u16> {
    data.get(at..at + 2)
        .map(|b| u16::from_le_bytes(b.try_into().unwrap()))
        .ok_or(ArchiveError::Invalid("rar4 header truncated"))
}

fn u32_le(data: &[u8], at: usize) -> Result<u32> {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or(ArchiveError::Invalid("rar4 header truncated"))
}

/// Decode a RAR4 file name. Without LHD_UNICODE the bytes are in
/// the creating system's code page (OEM on Windows, usually UTF-8
/// on Unix); they are decoded lossily. With LHD_UNICODE and no
/// zero byte the name is UTF-8. Otherwise the field holds the
/// plain 8-bit name, a zero byte, and a compact encoding of the
/// UTF-16 name: a shared high byte, then 2-bit opcodes (packed
/// four per flag byte, most-significant first) meaning
/// 0 = literal low byte, 1 = low byte with the shared high byte,
/// 2 = literal UTF-16 unit (little-endian),
/// 3 = a run copied from the plain name (length byte, +2; when
/// its high bit is set a correction byte follows and each copied
/// byte is shifted by it and paired with the shared high byte).
fn decode_rar4_name(raw: &[u8], flags: u16) -> Result<String> {
    if flags & LHD_UNICODE == 0 {
        return Ok(String::from_utf8_lossy(raw).into_owned());
    }
    let Some(zero) = raw.iter().position(|&b| b == 0) else {
        return Ok(String::from_utf8_lossy(raw).into_owned());
    };
    let plain = &raw[..zero];
    let enc = &raw[zero + 1..];
    let Some((&high_byte, mut enc)) = enc.split_first() else {
        return Err(ArchiveError::Invalid("rar4 unicode name truncated"));
    };
    let mut units: Vec<u16> = Vec::new();
    let mut flag_byte = 0u8;
    let mut flag_bits = 0u32;
    // Bound the decoded length: every opcode consumes at least
    // one encoded byte or copies from the plain name, so a sane
    // cap is plain + encoded lengths with run slack. The plain
    // name has one byte per character in practice.
    let cap = plain.len() + enc.len() * 2 + 16;
    while !enc.is_empty() {
        if flag_bits == 0 {
            flag_byte = enc[0];
            enc = &enc[1..];
            flag_bits = 8;
            if enc.is_empty() {
                break;
            }
        }
        let opcode = flag_byte >> 6;
        flag_byte <<= 2;
        flag_bits -= 2;
        let take = |enc: &mut &[u8]| -> Result<u8> {
            let (byte, rest) = enc
                .split_first()
                .ok_or(ArchiveError::Invalid("rar4 unicode name truncated"))?;
            *enc = rest;
            Ok(*byte)
        };
        match opcode {
            0 => units.push(take(&mut enc)? as u16),
            1 => units.push(take(&mut enc)? as u16 | (high_byte as u16) << 8),
            2 => {
                let lo = take(&mut enc)? as u16;
                let hi = take(&mut enc)? as u16;
                units.push(lo | hi << 8);
            }
            _ => {
                let length = take(&mut enc)?;
                let correction = if length & 0x80 != 0 {
                    Some(take(&mut enc)?)
                } else {
                    None
                };
                let run = (length & 0x7f) as usize + 2;
                for _ in 0..run {
                    let plain_byte = *plain.get(units.len()).ok_or(ArchiveError::Invalid(
                        "rar4 unicode name run overruns plain name",
                    ))?;
                    units.push(match correction {
                        Some(c) => plain_byte.wrapping_add(c) as u16 | (high_byte as u16) << 8,
                        None => plain_byte as u16,
                    });
                }
            }
        }
        if units.len() > cap {
            return Err(ArchiveError::Invalid("rar4 unicode name implausible"));
        }
    }
    Ok(String::from_utf16_lossy(&units))
}

/// Extended-time field (after the name and optional salt): a u16
/// flag word with four 4-bit groups (mtime, ctime, atime,
/// archive time; mtime most significant). Each group: bit 3 =
/// present, bit 2 = add one second to the DOS time, bits 0-1 =
/// sub-second remainder byte count. Present groups follow in
/// order; mtime has no DOS field of its own (it refines FTIME),
/// the others carry a 4-byte DOS time before their remainder.
/// Returns the mtime adjustment in seconds (0 or 1).
fn rar4_exttime_mtime_adjust(header: &[u8], at: usize) -> Result<i64> {
    let flags = u16_le(header, at)?;
    let mut pos = at + 2;
    let mut adjust = 0i64;
    for group in 0..4 {
        let nibble = (flags >> (12 - group * 4)) & 0xf;
        if nibble & 0x8 == 0 {
            continue;
        }
        if group == 0 {
            if nibble & 0x4 != 0 {
                adjust = 1;
            }
        } else {
            pos += 4; // DOS time for ctime/atime/archive time
        }
        pos += (nibble & 0x3) as usize; // sub-second remainder
        if pos > header.len() {
            return Err(ArchiveError::Invalid("rar4 extended time truncated"));
        }
    }
    Ok(adjust)
}

/// Parse a RAR4 file/service header. Returns the entry (for
/// service headers the caller discards it) and the packed data
/// size in this volume.
fn parse_rar4_file_header(
    data: &[u8],
    offset: usize,
    header: &[u8],
    flags: u16,
) -> Result<(RarEntry, u64)> {
    // Fixed part: base 7 + pack/unp/host/crc/time/ver/method/
    // name-size/attr = 32 bytes, +8 with 64-bit size halves.
    if header.len() < 32 {
        return Err(ArchiveError::Invalid("rar4 file header truncated"));
    }
    let pack_low = u32_le(header, 7)? as u64;
    let unp_low = u32_le(header, 11)? as u64;
    let host_raw = header[15];
    let file_crc = u32_le(header, 16)?;
    let ftime = u32_le(header, 20)?;
    let unp_ver = header[24];
    let method_byte = header[25];
    let name_size = u16_le(header, 26)? as usize;
    let attributes = u32_le(header, 28)?;
    let mut pos = 32;
    let (packed_size, unpacked_size) = if flags & LHD_LARGE != 0 {
        let high_pack = u32_le(header, pos)? as u64;
        let high_unp = u32_le(header, pos + 4)? as u64;
        pos += 8;
        (pack_low | high_pack << 32, unp_low | high_unp << 32)
    } else {
        (pack_low, unp_low)
    };
    let name_raw = header
        .get(pos..pos + name_size)
        .ok_or(ArchiveError::Invalid("rar4 file name truncated"))?;
    pos += name_size;
    if flags & LHD_SALT != 0 {
        pos += 8;
        if pos > header.len() {
            return Err(ArchiveError::Invalid("rar4 salt truncated"));
        }
    }
    let mut mtime = dos_datetime_to_unix(ftime as u16, (ftime >> 16) as u16);
    if flags & LHD_EXTTIME != 0 {
        let adjust = rar4_exttime_mtime_adjust(header, pos)?;
        if let Some(m) = mtime {
            mtime = Some(m + adjust);
        }
    }
    if !(0x30..=0x35).contains(&method_byte) {
        return Err(ArchiveError::Invalid("rar4 unknown compression method"));
    }
    let unix_host = host_raw == 3;
    let mut name = decode_rar4_name(name_raw, flags)?;
    if !unix_host {
        // Windows-created archives separate path components
        // with backslashes; normalize like RAR5 names.
        name = name.replace('\\', "/");
    }
    let mut is_dir = flags & LHD_DICT_MASK == LHD_DICT_MASK
        || name.ends_with('/')
        || (!unix_host && attributes & 0x10 != 0);
    let mut mode = None;
    let mut link_target = None;
    if unix_host {
        let file_type = attributes & 0o170000;
        if file_type == 0o040000 {
            is_dir = true;
        }
        mode = Some((attributes & 0o7777) as u32);
        if !is_dir && file_type != 0 && file_type != 0o100000 {
            // Symlink/fifo/device/socket: listed, never created.
            // A stored symlink's data area holds its target.
            let data_start = offset + header.len();
            let target = if method_byte == 0x30 {
                data.get(data_start..data_start + packed_size as usize)
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            link_target = Some(target);
        }
    }
    let entry = RarEntry {
        name: name.trim_end_matches('/').to_string(),
        size: unpacked_size,
        packed_size,
        is_dir,
        mtime_unix: mtime,
        mode,
        method: method_byte - 0x30,
        algorithm_version: unp_ver,
        solid: flags & LHD_SOLID != 0,
        host_os: u64::from(unix_host),
        encrypted: flags & (LHD_PASSWORD | LHD_SALT) != 0,
        split: flags & (LHD_SPLIT_BEFORE | LHD_SPLIT_AFTER) != 0,
        link_target,
        data_offset: offset + header.len(),
        data_crc32: Some(file_crc),
    };
    Ok((entry, packed_size))
}

/// Walk RAR4 blocks starting just past the signature.
fn parse_entries_rar4(data: &[u8], mut offset: usize) -> Result<Vec<RarEntry>> {
    let mut entries = Vec::new();
    let mut saw_main = false;
    loop {
        if offset >= data.len() {
            break;
        }
        if data.len() - offset < 7 {
            return Err(ArchiveError::Invalid(
                "rar4 trailing bytes after last header",
            ));
        }
        let stored_crc = u16_le(data, offset)?;
        let header_type = data[offset + 2];
        let flags = u16_le(data, offset + 3)?;
        let head_size = u16_le(data, offset + 5)? as usize;
        if head_size < 7 {
            return Err(ArchiveError::Invalid("rar4 header size implausible"));
        }
        let header = data
            .get(offset..offset + head_size)
            .ok_or(ArchiveError::Invalid("rar4 header truncated"))?;
        if crc32(&header[2..]) as u16 != stored_crc {
            return Err(ArchiveError::Invalid("rar4 header crc mismatch"));
        }
        // Data area size: file/service headers carry the full
        // (possibly 64-bit) packed size; other blocks use the
        // ADD_SIZE field when flagged.
        let mut entry = None;
        let data_size = match header_type {
            HEAD3_FILE | HEAD3_SERVICE => {
                let (parsed, packed) = parse_rar4_file_header(data, offset, header, flags)?;
                if header_type == HEAD3_FILE {
                    entry = Some(parsed);
                }
                packed
            }
            _ if flags & HD_ADD_SIZE != 0 => u32_le(header, 7)? as u64,
            _ => 0,
        };
        let next = offset
            .checked_add(head_size)
            .and_then(|n| n.checked_add(data_size as usize))
            .ok_or(ArchiveError::Invalid("rar4 data area overflow"))?;
        if next > data.len() {
            return Err(ArchiveError::Invalid("rar4 data area truncated"));
        }
        offset = next;
        match header_type {
            HEAD3_MAIN => {
                if flags & MHD_PASSWORD != 0 {
                    return Err(ArchiveError::Unsupported(
                        "rar encrypted headers (password-protected archive)",
                    ));
                }
                saw_main = true;
            }
            HEAD3_FILE => entries.push(entry.expect("file entry parsed above")),
            HEAD3_SERVICE => {} // comment/recovery/etc: skipped
            HEAD3_ENDARC => break,
            // Old comment/authenticity/sub/protect/sign blocks and
            // any block older versions may skip: data area already
            // stepped over above.
            0x75..=0x79 => {}
            _ if flags & HD_SKIP_UNKNOWN != 0 => {}
            _ => {
                return Err(ArchiveError::Unsupported(
                    "rar4 unknown header type (archive cannot be read safely)",
                ));
            }
        }
    }
    if !saw_main {
        return Err(ArchiveError::Invalid("rar4 main header missing"));
    }
    Ok(entries)
}

/// Walk all blocks, returning file entries in archive order.
fn parse_entries(data: &[u8]) -> Result<Vec<RarEntry>> {
    let (signature_at, is_rar5) =
        find_signature(data).ok_or(ArchiveError::Invalid("rar signature not found"))?;
    if !is_rar5 {
        return parse_entries_rar4(data, signature_at + RAR4_SIGNATURE.len());
    }
    let mut offset = signature_at + RAR5_SIGNATURE.len();
    let mut entries = Vec::new();
    let mut saw_main = false;
    loop {
        let Some(block) = parse_block(data, offset)? else {
            break;
        };
        offset = block.next;
        match block.header_type {
            HEADER_MAIN => saw_main = true,
            HEADER_FILE => {
                if let Some(entry) = parse_file_header(data, &block, false)? {
                    entries.push(entry);
                }
            }
            HEADER_SERVICE => {
                // Parsed for structural validation, not listed.
                let _ = parse_file_header(data, &block, true)?;
            }
            HEADER_ENCRYPTION => {
                return Err(ArchiveError::Unsupported(
                    "rar encrypted headers (password-protected archive)",
                ));
            }
            HEADER_END => break,
            _ if block.flags & FLAG_SKIP_UNKNOWN != 0 => {}
            _ => {
                return Err(ArchiveError::Unsupported(
                    "rar unknown header type (archive cannot be read safely)",
                ));
            }
        }
    }
    if !saw_main {
        return Err(ArchiveError::Invalid("rar main header missing"));
    }
    Ok(entries)
}

/// List a RAR5 or RAR4 archive's file entries. Compressed
/// entries list fine; only reading them is unsupported.
pub fn list_rar(data: &[u8]) -> Result<Vec<RarEntry>> {
    parse_entries(data)
}

/// Read one entry's bytes. Only stored (method 0), unencrypted,
/// non-split, non-link entries can be read; the data CRC32 is
/// verified when the header carries one.
pub fn read_rar_entry(data: &[u8], entry: &RarEntry) -> Result<Vec<u8>> {
    if entry.is_dir {
        return Ok(Vec::new());
    }
    if entry.encrypted {
        return Err(ArchiveError::Unsupported(
            "rar encrypted file (password-protected entry)",
        ));
    }
    if entry.split {
        return Err(ArchiveError::Unsupported(
            "rar multi-volume entry (split across volumes)",
        ));
    }
    if entry.link_target.is_some() {
        return Err(ArchiveError::Unsupported("rar link entry has no file data"));
    }
    if entry.method != 0 {
        return Err(ArchiveError::Unsupported(
            "rar compression method (only stored entries can be extracted)",
        ));
    }
    let end = entry
        .data_offset
        .checked_add(entry.packed_size as usize)
        .ok_or(ArchiveError::Invalid("rar data area overflow"))?;
    let bytes = data
        .get(entry.data_offset..end)
        .ok_or(ArchiveError::Invalid("rar data area truncated"))?;
    if bytes.len() as u64 != entry.size {
        return Err(ArchiveError::Invalid(
            "rar stored entry packed/unpacked size mismatch",
        ));
    }
    if let Some(expected) = entry.data_crc32 {
        let actual = crc32(bytes);
        if actual != expected {
            return Err(ArchiveError::CrcMismatch { expected, actual });
        }
    }
    Ok(bytes.to_vec())
}

/// Extract a RAR5 or RAR4 archive under `dest` (zip-slip safe via
/// [`safe_join`]). Fails before writing anything if any entry
/// cannot be extracted (compressed/encrypted/split); link entries
/// are skipped, never created. Returns paths of files written.
pub fn extract_rar(data: &[u8], dest: &std::path::Path) -> Result<Vec<PathBuf>> {
    let entries = parse_entries(data)?;
    // Pre-check so a half-extracted tree is never left behind:
    // extractability, unsafe names, and the bomb budget.
    let mut budget = ExtractionBudget::default();
    for entry in &entries {
        if entry.link_target.is_some() {
            continue;
        }
        safe_join(dest, &entry.name)?;
        budget.check_entry(
            if entry.is_dir { 0 } else { entry.size },
            Some(entry.packed_size),
        )?;
        if !entry.is_dir {
            read_rar_entry(data, entry)?;
        }
    }
    let dest = prepare_dest(dest)?;
    let mut written = Vec::new();
    for entry in &entries {
        if entry.link_target.is_some() {
            continue;
        }
        if entry.is_dir {
            create_contained_dir(&dest, &entry.name)?;
            continue;
        }
        let bytes = read_rar_entry(data, entry)?;
        let path = write_contained_file(&dest, &entry.name, &bytes)?;
        #[cfg(unix)]
        if let Some(mode) = entry.mode {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode & 0o777));
        }
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec-crafted fixture builder (no rar/unrar tool exists in the
    // VM): assembles headers exactly per the published layout, with
    // real header CRCs, so the parser is tested against the spec
    // rather than against itself.
    fn vint(out: &mut Vec<u8>, mut value: u64) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn block(header_type: u64, flags: u64, fields: &[u8], extra: &[u8], data: &[u8]) -> Vec<u8> {
        let mut flags = flags;
        if !extra.is_empty() {
            flags |= FLAG_EXTRA_AREA;
        }
        if !data.is_empty() {
            flags |= FLAG_DATA_AREA;
        }
        let mut body = Vec::new();
        vint(&mut body, header_type);
        vint(&mut body, flags);
        if flags & FLAG_EXTRA_AREA != 0 {
            vint(&mut body, extra.len() as u64);
        }
        if flags & FLAG_DATA_AREA != 0 {
            vint(&mut body, data.len() as u64);
        }
        body.extend_from_slice(fields);
        body.extend_from_slice(extra);
        let mut out = Vec::new();
        let mut size_and_body = Vec::new();
        vint(&mut size_and_body, body.len() as u64);
        size_and_body.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&size_and_body).to_le_bytes());
        out.extend_from_slice(&size_and_body);
        out.extend_from_slice(data);
        out
    }

    fn main_header() -> Vec<u8> {
        block(HEADER_MAIN, 0, &[0], &[], &[]) // archive flags: none
    }

    fn end_header() -> Vec<u8> {
        block(HEADER_END, 0, &[0], &[], &[])
    }

    struct FileSpec<'a> {
        name: &'a str,
        data: &'a [u8],
        method: u64,
        directory: bool,
        extra: Vec<u8>,
        header_flags: u64,
    }

    fn file_block(spec: &FileSpec) -> Vec<u8> {
        let mut fields = Vec::new();
        let mut file_flags = FILE_FLAG_MTIME | FILE_FLAG_CRC32;
        if spec.directory {
            file_flags |= FILE_FLAG_DIRECTORY;
        }
        vint(&mut fields, file_flags);
        vint(&mut fields, spec.data.len() as u64); // unpacked size
        vint(&mut fields, 0o100644); // unix attributes
        fields.extend_from_slice(&1_700_000_000u32.to_le_bytes()); // mtime
        fields.extend_from_slice(&crc32(spec.data).to_le_bytes());
        vint(&mut fields, spec.method << 7); // compression info
        vint(&mut fields, 1); // host OS: unix
        vint(&mut fields, spec.name.len() as u64);
        fields.extend_from_slice(spec.name.as_bytes());
        block(
            HEADER_FILE,
            spec.header_flags,
            &fields,
            &spec.extra,
            spec.data,
        )
    }

    fn stored<'a>(name: &'a str, data: &'a [u8]) -> FileSpec<'a> {
        FileSpec {
            name,
            data,
            method: 0,
            directory: false,
            extra: Vec::new(),
            header_flags: 0,
        }
    }

    fn archive(blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = RAR5_SIGNATURE.to_vec();
        out.extend_from_slice(&main_header());
        for b in blocks {
            out.extend_from_slice(b);
        }
        out.extend_from_slice(&end_header());
        out
    }

    fn extra_record(record_type: u64, payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        vint(&mut body, record_type);
        body.extend_from_slice(payload);
        let mut out = Vec::new();
        vint(&mut out, body.len() as u64);
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn stored_entries_list_read_extract() {
        let dir = FileSpec {
            directory: true,
            ..stored("docs", b"")
        };
        let data = archive(&[
            file_block(&dir),
            file_block(&stored("docs/readme.txt", b"hello rar")),
            file_block(&stored("ünïcode.bin", &[0u8, 1, 2, 255])),
        ]);
        assert!(is_rar5(&data));
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries.len(), 3);
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].name, "docs/readme.txt");
        assert_eq!(entries[1].size, 9);
        assert_eq!(entries[1].mtime_unix, Some(1_700_000_000));
        assert_eq!(entries[1].mode, Some(0o644));
        assert!(entries[1].is_stored());
        assert_eq!(read_rar_entry(&data, &entries[1]).unwrap(), b"hello rar");
        assert_eq!(
            read_rar_entry(&data, &entries[2]).unwrap(),
            vec![0, 1, 2, 255]
        );

        let dest = std::env::temp_dir().join(format!("crabby-rar-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let written = extract_rar(&data, &dest).unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(
            fs::read(dest.join("docs/readme.txt")).unwrap(),
            b"hello rar"
        );
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn compressed_lists_but_read_is_unsupported() {
        let mut spec = stored("packed.txt", b"not really compressed bytes");
        spec.method = 3;
        let data = archive(&[file_block(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries[0].method, 3);
        assert!(!entries[0].is_stored());
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));
        // Extract pre-checks: nothing is written.
        let dest = std::env::temp_dir().join(format!("crabby-rar-test-c-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert!(extract_rar(&data, &dest).is_err());
        assert!(!dest.join("packed.txt").exists());
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn encrypted_and_split_are_unsupported() {
        // Archive encryption header right after the signature.
        let mut data = RAR5_SIGNATURE.to_vec();
        data.extend_from_slice(&block(HEADER_ENCRYPTION, 0, &[0, 0, 15], &[0u8; 16], &[]));
        assert!(matches!(list_rar(&data), Err(ArchiveError::Unsupported(_))));

        // Per-file encryption extra record.
        let mut spec = stored("secret.txt", b"ciphertext");
        spec.extra = extra_record(EXTRA_ENCRYPTION, &[0u8; 24]);
        let data = archive(&[file_block(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(entries[0].encrypted);
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));

        // Split across volumes.
        let mut spec = stored("part.bin", b"half");
        spec.header_flags = FLAG_SPLIT_AFTER;
        let data = archive(&[file_block(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(entries[0].split);
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));

        // RAR4 signature with garbage blocks: detected as RAR4
        // and rejected, never mis-parsed as RAR5.
        let mut data = RAR4_SIGNATURE.to_vec();
        data.extend_from_slice(&[0u8; 32]);
        assert!(is_rar4(&data));
        assert!(list_rar(&data).is_err());
    }

    #[test]
    fn service_headers_skipped_and_link_entries_not_created() {
        // Comment service header (name "CMT") between files.
        let mut fields = Vec::new();
        vint(&mut fields, 0); // file flags
        vint(&mut fields, 7); // unpacked size
        vint(&mut fields, 0); // attributes
        vint(&mut fields, 0); // compression: stored
        vint(&mut fields, 1); // host OS
        vint(&mut fields, 3);
        fields.extend_from_slice(b"CMT");
        let comment = block(HEADER_SERVICE, 0, &fields, &[], b"comment");

        // Symlink via redirection extra record.
        let mut payload = Vec::new();
        vint(&mut payload, 1); // unix symlink
        vint(&mut payload, 0); // flags
        vint(&mut payload, 9);
        payload.extend_from_slice(b"target.tx");
        let mut link = stored("link.txt", b"");
        link.extra = extra_record(EXTRA_REDIRECTION, &payload);

        let data = archive(&[
            comment,
            file_block(&stored("real.txt", b"real")),
            file_block(&link),
        ]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].link_target.as_deref(), Some("target.tx"));

        let dest = std::env::temp_dir().join(format!("crabby-rar-test-l-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let written = extract_rar(&data, &dest).unwrap();
        assert_eq!(written.len(), 1);
        assert!(!dest.join("link.txt").exists());
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn corrupt_and_unsafe_archives_rejected() {
        let data = archive(&[file_block(&stored("a.txt", b"abc"))]);
        // Flip a header byte: header CRC must catch it.
        let mut corrupt = data.clone();
        let at = corrupt.len() - 20;
        corrupt[at] ^= 0xff;
        assert!(list_rar(&corrupt).is_err());
        // Truncation inside the data area.
        assert!(list_rar(&data[..data.len() - 12]).is_err());
        // Garbage / empty.
        assert!(list_rar(b"not an archive").is_err());
        assert!(list_rar(&[]).is_err());
        // Data CRC mismatch (header CRC recomputed by builder over
        // a wrong data CRC is hard to craft here; instead corrupt
        // the stored data byte, which the data CRC covers).
        let mut bad_data = data.clone();
        let pos = bad_data.windows(3).position(|w| w == b"abc").unwrap();
        bad_data[pos] = b'z';
        let entries = list_rar(&bad_data).unwrap();
        assert!(matches!(
            read_rar_entry(&bad_data, &entries[0]),
            Err(ArchiveError::CrcMismatch { .. })
        ));
        // Zip-slip name must not extract outside dest.
        let evil = archive(&[file_block(&stored("../evil.txt", b"x"))]);
        let dest = std::env::temp_dir().join(format!("crabby-rar-test-e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert!(matches!(
            extract_rar(&evil, &dest),
            Err(ArchiveError::UnsafePath(_))
        ));
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn sfx_prefix_and_dispatch() {
        let mut data = b"MZ fake sfx stub".to_vec();
        data.extend_from_slice(&archive(&[file_block(&stored("a.txt", b"abc"))]));
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries[0].name, "a.txt");
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), b"abc");

        // Format dispatch (magic at offset 0).
        let plain = archive(&[file_block(&stored("a.txt", b"abc"))]);
        assert_eq!(
            crate::archive::detect_format(&plain),
            Some(crate::archive::ArchiveFormat::Rar)
        );
        assert_eq!(
            crate::archive::list_archive(&plain).unwrap()[0].name,
            "a.txt"
        );
        assert_eq!(
            crate::archive::read_archive_entry(&plain, 0).unwrap(),
            b"abc"
        );
    }
    // ---- RAR4 spec-crafted fixtures ----
    // Block: HEAD_CRC u16 (low half of header CRC-32), type,
    // flags, HEAD_SIZE, then type fields; data area follows.
    fn rar4_block(header_type: u8, flags: u16, fields: &[u8], data: &[u8]) -> Vec<u8> {
        let head_size = (7 + fields.len()) as u16;
        let mut header = vec![0u8, 0, header_type];
        header.extend_from_slice(&flags.to_le_bytes());
        header.extend_from_slice(&head_size.to_le_bytes());
        header.extend_from_slice(fields);
        let crc = crc32(&header[2..]) as u16;
        header[0..2].copy_from_slice(&crc.to_le_bytes());
        header.extend_from_slice(data);
        header
    }

    fn rar4_main(flags: u16) -> Vec<u8> {
        rar4_block(HEAD3_MAIN, flags, &[0u8; 6], &[])
    }

    fn rar4_end() -> Vec<u8> {
        rar4_block(HEAD3_ENDARC, 0, &[], &[])
    }

    struct Rar4Spec<'a> {
        name: &'a [u8],
        data: &'a [u8],
        method: u8,
        flags: u16,
        host: u8,
        attr: u32,
        /// DOS datetime packed as (date << 16) | time.
        ftime: u32,
        unp_size: Option<u64>,
        salt: bool,
        exttime: &'a [u8],
        high_sizes: Option<(u32, u32)>,
    }

    fn rar4_stored<'a>(name: &'a [u8], data: &'a [u8]) -> Rar4Spec<'a> {
        // 2023-11-14 22:13:20 (DOS, UTC-naive) = unix 1700000000.
        let date: u32 = ((2023 - 1980) << 9) | (11 << 5) | 14;
        let time: u32 = (22 << 11) | (13 << 5) | 10;
        Rar4Spec {
            name,
            data,
            method: 0x30,
            flags: 0,
            host: 3, // unix
            attr: 0o100644,
            ftime: (date << 16) | time,
            unp_size: None,
            salt: false,
            exttime: &[],
            high_sizes: None,
        }
    }

    fn rar4_file(spec: &Rar4Spec) -> Vec<u8> {
        let mut flags = HD_ADD_SIZE | spec.flags;
        if spec.salt {
            flags |= LHD_SALT;
        }
        if !spec.exttime.is_empty() {
            flags |= LHD_EXTTIME;
        }
        if spec.high_sizes.is_some() {
            flags |= LHD_LARGE;
        }
        let mut fields = Vec::new();
        fields.extend_from_slice(&(spec.data.len() as u32).to_le_bytes()); // pack
        let unp = spec.unp_size.unwrap_or(spec.data.len() as u64);
        fields.extend_from_slice(&(unp as u32).to_le_bytes());
        fields.push(spec.host);
        fields.extend_from_slice(&crc32(spec.data).to_le_bytes());
        fields.extend_from_slice(&spec.ftime.to_le_bytes());
        fields.push(29); // unpack version
        fields.push(spec.method);
        fields.extend_from_slice(&(spec.name.len() as u16).to_le_bytes());
        fields.extend_from_slice(&spec.attr.to_le_bytes());
        if let Some((high_pack, high_unp)) = spec.high_sizes {
            fields.extend_from_slice(&high_pack.to_le_bytes());
            fields.extend_from_slice(&high_unp.to_le_bytes());
        }
        fields.extend_from_slice(spec.name);
        if spec.salt {
            fields.extend_from_slice(&[0xabu8; 8]);
        }
        fields.extend_from_slice(spec.exttime);
        rar4_block(HEAD3_FILE, flags, &fields, spec.data)
    }

    fn rar4_archive(blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = RAR4_SIGNATURE.to_vec();
        out.extend_from_slice(&rar4_main(0));
        for b in blocks {
            out.extend_from_slice(b);
        }
        out.extend_from_slice(&rar4_end());
        out
    }

    #[test]
    fn rar4_stored_entries_list_read_extract() {
        let mut dir = rar4_stored(b"docs\\", b"");
        dir.host = 2; // windows: backslash separators, DOS attr
        dir.attr = 0x10;
        dir.flags = LHD_DICT_MASK; // directory marker
        let mut win_file = rar4_stored(b"docs\\readme.txt", b"hello rar4");
        win_file.host = 2;
        win_file.attr = 0x20;
        // Old comment block (0x75) and a service header (0x7a,
        // file-shaped) between entries: both skipped.
        let mut comment_fields = Vec::new();
        comment_fields.extend_from_slice(&7u32.to_le_bytes()); // ADD_SIZE
        comment_fields.extend_from_slice(&[0u8; 6]);
        let comment = rar4_block(0x75, HD_ADD_SIZE, &comment_fields, b"comment");
        let mut service_spec = rar4_stored(b"CMT", b"service-data");
        service_spec.flags = LHD_SOLID;
        let service = {
            let block = rar4_file(&service_spec);
            // Retype the file block as a service header and fix CRC.
            let mut block = block;
            block[2] = HEAD3_SERVICE;
            let head_size = u16::from_le_bytes(block[5..7].try_into().unwrap()) as usize;
            let crc = crc32(&block[2..head_size]) as u16;
            block[0..2].copy_from_slice(&crc.to_le_bytes());
            block
        };
        let data = rar4_archive(&[
            rar4_file(&dir),
            comment,
            rar4_file(&win_file),
            service,
            rar4_file(&rar4_stored("ünïcode.bin".as_bytes(), &[0u8, 1, 2, 255])),
            rar4_file(&rar4_stored(b"empty.txt", b"")),
        ]);
        assert!(is_rar4(&data));
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries.len(), 4);
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].name, "docs");
        assert_eq!(entries[1].name, "docs/readme.txt");
        assert_eq!(entries[1].size, 10);
        assert_eq!(entries[1].packed_size, 10);
        assert_eq!(entries[1].method, 0);
        assert_eq!(entries[1].algorithm_version, 29);
        assert_eq!(entries[1].host_os, 0);
        assert_eq!(entries[1].mtime_unix, Some(1_700_000_000));
        assert_eq!(entries[1].crc32(), Some(crc32(b"hello rar4")));
        assert!(entries[1].is_stored());
        assert_eq!(read_rar_entry(&data, &entries[1]).unwrap(), b"hello rar4");
        assert_eq!(entries[2].host_os, 1);
        assert_eq!(entries[2].mode, Some(0o644));
        assert_eq!(
            read_rar_entry(&data, &entries[2]).unwrap(),
            vec![0, 1, 2, 255]
        );
        assert_eq!(read_rar_entry(&data, &entries[3]).unwrap(), b"");

        let dest = std::env::temp_dir().join(format!("crabby-rar4-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let written = extract_rar(&data, &dest).unwrap();
        assert_eq!(written.len(), 3);
        assert_eq!(
            fs::read(dest.join("docs/readme.txt")).unwrap(),
            b"hello rar4"
        );
        let _ = fs::remove_dir_all(&dest);

        // Format dispatch sees RAR4 too.
        assert_eq!(
            crate::archive::detect_format(&data),
            Some(crate::archive::ArchiveFormat::Rar)
        );
        assert_eq!(
            crate::archive::list_archive(&data).unwrap()[1].name,
            "docs/readme.txt"
        );
        assert_eq!(
            crate::archive::read_archive_entry(&data, 1).unwrap(),
            b"hello rar4"
        );
    }

    #[test]
    fn rar4_compressed_encrypted_split_list_only() {
        // Compressed (method 0x33 = normal): lists, read/extract
        // are honest Unsupported and nothing is written.
        let mut spec = rar4_stored(b"packed.txt", b"not really compressed");
        spec.method = 0x33;
        spec.unp_size = Some(1000);
        spec.flags = LHD_SOLID;
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries[0].method, 3);
        assert_eq!(entries[0].size, 1000);
        assert!(entries[0].solid);
        assert!(!entries[0].is_stored());
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));
        let dest = std::env::temp_dir().join(format!("crabby-rar4-test-c-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert!(extract_rar(&data, &dest).is_err());
        assert!(!dest.join("packed.txt").exists());
        let _ = fs::remove_dir_all(&dest);

        // Encrypted stored entry with salt: never returned as plain.
        let mut spec = rar4_stored(b"secret.txt", b"ciphertext123456");
        spec.flags = LHD_PASSWORD;
        spec.salt = true;
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(entries[0].encrypted);
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));

        // Split before/after: detection error on read.
        for flag in [LHD_SPLIT_BEFORE, LHD_SPLIT_AFTER] {
            let mut spec = rar4_stored(b"part.bin", b"half");
            spec.flags = flag;
            let data = rar4_archive(&[rar4_file(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert!(entries[0].split);
            assert!(matches!(
                read_rar_entry(&data, &entries[0]),
                Err(ArchiveError::Unsupported(_))
            ));
        }

        // Encrypted headers (main-header password flag).
        let mut data = RAR4_SIGNATURE.to_vec();
        data.extend_from_slice(&rar4_main(MHD_PASSWORD));
        data.extend_from_slice(&[0u8; 32]);
        assert!(matches!(list_rar(&data), Err(ArchiveError::Unsupported(_))));
    }

    #[test]
    fn rar4_unicode_names() {
        // Encoded-Unicode form, hand-assembled per the opcode
        // layout: plain "h?llo?.txt" + 0 + encoding of
        // "héllo→.txt" (literal, high-byte, plain run,
        // literal UTF-16 unit, plain run).
        let mut name = b"h?llo?.txt".to_vec();
        name.push(0);
        name.extend_from_slice(&[0x00, 0x1e, b'h', 0xe9, 0x01, 0x92, 0x21, 0xc0, 0x02]);
        let mut spec = rar4_stored(&name, b"x");
        spec.flags = LHD_UNICODE;
        // Cyrillic via shared high byte 0x04: "привет.txt".
        let mut name2 = b"??????.txt".to_vec();
        name2.push(0);
        name2.extend_from_slice(&[0x04, 0x55, 0x3f, 0x40, 0x38, 0x32, 0x5c, 0x35, 0x42, 0x02]);
        let mut spec2 = rar4_stored(&name2, b"y");
        spec2.flags = LHD_UNICODE;
        // UTF-8 form: unicode flag, no zero byte.
        let mut spec3 = rar4_stored("café.txt".as_bytes(), b"z");
        spec3.flags = LHD_UNICODE;
        let data = rar4_archive(&[rar4_file(&spec), rar4_file(&spec2), rar4_file(&spec3)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries[0].name, "héllo→.txt");
        assert_eq!(entries[1].name, "привет.txt");
        assert_eq!(entries[2].name, "café.txt");

        // Correction run: plain "abc" shifted by 0 with high
        // byte 0x04 gives U+0461 U+0462 U+0463.
        let mut raw = b"abc".to_vec();
        raw.push(0);
        raw.extend_from_slice(&[0x04, 0xc0, 0x81, 0x00]);
        assert_eq!(
            decode_rar4_name(&raw, LHD_UNICODE).unwrap(),
            "\u{461}\u{462}\u{463}"
        );
        // Run overrunning the plain name is rejected.
        let mut raw = b"ab".to_vec();
        raw.push(0);
        raw.extend_from_slice(&[0x00, 0xc0, 0x7f]);
        assert!(decode_rar4_name(&raw, LHD_UNICODE).is_err());
    }

    #[test]
    fn rar4_large_exttime_symlink_and_corruption() {
        // 64-bit size halves present (zero high halves here; a
        // nonzero high packed size truncates against real data).
        let mut spec = rar4_stored(b"big.bin", b"small");
        spec.high_sizes = Some((0, 0));
        // Extended time: mtime present + add-one-second, ctime
        // present with a DOS field to skip.
        let mut spec2 = rar4_stored(b"odd.txt", b"odd");
        let exttime: [u8; 6] = [0x00, 0xc8, 0, 0, 0, 0]; // flags 0xc800 + ctime
        spec2.exttime = &exttime;
        // Unix symlink: listed with target, never created.
        let mut link = rar4_stored(b"link.txt", b"target.txt");
        link.attr = 0o120777;
        let data = rar4_archive(&[rar4_file(&spec), rar4_file(&spec2), rar4_file(&link)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), b"small");
        assert_eq!(entries[1].mtime_unix, Some(1_700_000_001));
        assert_eq!(entries[2].link_target.as_deref(), Some("target.txt"));
        assert!(matches!(
            read_rar_entry(&data, &entries[2]),
            Err(ArchiveError::Unsupported(_))
        ));
        let dest = std::env::temp_dir().join(format!("crabby-rar4-test-l-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let written = extract_rar(&data, &dest).unwrap();
        assert_eq!(written.len(), 2);
        assert!(!dest.join("link.txt").exists());
        let _ = fs::remove_dir_all(&dest);

        let mut spec = rar4_stored(b"huge.bin", b"small");
        spec.high_sizes = Some((1, 1));
        assert!(list_rar(&rar4_archive(&[rar4_file(&spec)])).is_err());

        // Header CRC, data CRC, truncation, zip-slip, unknown
        // header types.
        let data = rar4_archive(&[rar4_file(&rar4_stored(b"a.txt", b"abc"))]);
        let mut corrupt = data.clone();
        corrupt[20] ^= 0xff; // inside main/file header area
        assert!(list_rar(&corrupt).is_err());
        let mut bad_data = data.clone();
        let pos = bad_data.windows(3).position(|w| w == b"abc").unwrap();
        bad_data[pos] = b'z';
        let entries = list_rar(&bad_data).unwrap();
        assert!(matches!(
            read_rar_entry(&bad_data, &entries[0]),
            Err(ArchiveError::CrcMismatch { .. })
        ));
        assert!(list_rar(&data[..data.len() - 10]).is_err());
        let evil = rar4_archive(&[rar4_file(&rar4_stored(b"../evil.txt", b"x"))]);
        let dest = std::env::temp_dir().join(format!("crabby-rar4-test-e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert!(matches!(
            extract_rar(&evil, &dest),
            Err(ArchiveError::UnsafePath(_))
        ));
        let _ = fs::remove_dir_all(&dest);

        let unknown = rar4_archive(&[rar4_block(0x7c, 0, &[0u8; 4], &[])]);
        assert!(matches!(
            list_rar(&unknown),
            Err(ArchiveError::Unsupported(_))
        ));
        let skippable = rar4_archive(&[
            rar4_block(
                0x7c,
                HD_SKIP_UNKNOWN | HD_ADD_SIZE,
                &3u32.to_le_bytes(),
                b"xyz",
            ),
            rar4_file(&rar4_stored(b"a.txt", b"abc")),
        ]);
        assert_eq!(list_rar(&skippable).unwrap()[0].name, "a.txt");

        // SFX stub before the RAR4 signature.
        let mut sfx = b"MZ fake sfx stub".to_vec();
        sfx.extend_from_slice(&data);
        let entries = list_rar(&sfx).unwrap();
        assert_eq!(read_rar_entry(&sfx, &entries[0]).unwrap(), b"abc");
    }
}

//! RAR archive reader (RAR5 stored + compressed, RAR 1.5-4.x
//! stored, RAR 2.9/3.x-4.x LZSS-compressed), std only.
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
//! Multi-volume (split) sets: a file whose data crosses a volume
//! boundary repeats its header in each volume (split-after on all
//! but the last fragment, split-before on all but the first; the
//! header always carries the full unpacked size and full-data
//! CRC-32, while each volume's data area holds only that volume's
//! fragment). [`load_rar_volume_set`] sequences the volume files
//! beside the one opened (`.partN.rar` and legacy `.rar`/`.rNN`
//! naming, opening any volume finds the first), merges fragments
//! into logical entries, and reassembles stored and
//! RAR5-compressed entries across volumes with CRC-32
//! verification (compressed fragments are reassembled first,
//! then fed to the same RAR5 / RAR4 version-29 decoders, so a
//! volume boundary may fall at any byte of the packed stream);
//! a volume that is not present
//! is [`ArchiveError::MissingVolume`] naming the expected file.
//! Encrypted entries that span volumes list merged like plain
//! ones — fragment continuity also compares the encryption
//! parameters each fragment header repeats (the RAR5 encryption
//! extra record, the RAR4 salt), so fragments from different
//! entries cannot silently merge — and then refuse by name,
//! distinctly for stored vs compressed and split vs unsplit,
//! in [`RarEntry::unsupported_reason`]. Header-encrypted
//! volumes refuse at list time, naming the generation and,
//! when a volume set was supplied or loaded, that the encrypted
//! headers belong to a split-volume set.
//! [`list_rar_volumes`] / [`read_rar_entry_volumes`] /
//! [`extract_rar_volumes`] do the same over in-memory volumes.
//! Single-volume [`list_rar`] still lists a lone volume's
//! fragments, and reading a fragment through it is `Unsupported`.
//!
//! Compressed RAR5 entries (algorithm version 0, methods 1-5,
//! non-solid) decode through the LZSS + Huffman stream the format
//! carries: a chain of blocks (flags/checksum/size header; a block
//! may carry fresh Huffman tables or reuse the previous block's),
//! nibble-coded bit-length alphabet (20 symbols, 15 = escape) for
//! the table stream, then 430 code lengths (306 literal/length,
//! 64 distance-slot, 16 low-distance, 44 repeat-length) with
//! repeat/zero run codes, canonical Huffman codes read MSB-first,
//! literal / filter (256) / repeat-last (257) / repeat-distance
//! (258-261) / match (>=262) commands, a 4-entry distance cache,
//! and delta/E8/E8E9/ARM output filters (matches always read the
//! unfiltered bytes). This follows the behaviour of libarchive's
//! BSD-licensed RAR5 reader (Antoniak); the UnRAR source was not
//! used. Split compressed entries decode once their fragments are
//! merged from a complete volume set.
//!
//! Compressed RAR4 entries at unpack version 29 (RAR 2.9 /
//! 3.x-4.x, non-solid) decode through their LZSS + Huffman
//! stream: byte-aligned blocks, each either PPMd or LZ; an LZ
//! block carries a keep-old-table flag, a 20-symbol nibble-coded
//! bit-length pre-code, and 404 code lengths (299 literal/length,
//! 60 distance-slot, 17 low-distance, 28 repeat-length)
//! delta-coded against the previous block's lengths with
//! repeat/zero run codes, then literal / end-of-block (256) /
//! filter (257) / repeat-last (258) / repeat-distance (259-262)
//! / short-match (263-270, length 2) / match (>=271) commands, a
//! 4-entry distance cache and a low-distance repeat marker. This
//! follows the behaviour of libarchive's BSD-licensed RAR reader;
//! the UnRAR source was not used. Split compressed entries decode
//! once their fragments are merged from a complete volume set.
//!
//! Honest limits: RAR4 compressed entries at unpack versions
//! 15/20/26, PPMd blocks and VM-filter commands inside an
//! otherwise LZSS version-29 stream, RAR 7.0 algorithm-version-1
//! entries, and solid compressed entries (their dictionary and
//! tables continue from earlier files, which the per-entry read
//! API does not carry) still list with full metadata; reading one
//! returns [`ArchiveError::Unsupported`] naming the feature.
//! Header-detectable refusals (solid, unknown/reserved
//! compression method or algorithm/unpack version, reserved
//! compression-information flags) are reported up front by
//! [`RarEntry::unsupported_reason`] before any decoding, in the
//! list, read, integrity-test and extract paths alike; PPMd and
//! VM-filter commands are only detectable inside the packed
//! stream, so those refuse by name when reached and no partial
//! output is returned or written. An archive-level solid flag
//! (RAR5 main header / RAR4 MHD_SOLID) also marks every entry
//! after the first data entry solid, even if a writer omitted
//! the per-file solid flag there. An entry whose unpacked
//! size is unknown is capped at 1 GiB decoded. Encrypted
//! headers/files (split or not, stored or compressed) are
//! likewise `Unsupported` by name, never silently mis-decoded
//! and never returned as ciphertext-as-plaintext; RAR
//! encryption extraction (either generation's KDF/AES scheme,
//! with or without header encryption) is not implemented.
//! Stored
//! data is CRC-32-verified on read. Symlink/hardlink entries (RAR5
//! redirection extra record, RAR4 Unix symlink mode) are listed
//! but never created on disk, mirroring the TAR reader. There is
//! no RAR writer (the format is proprietary). Stored mtimes
//! (RAR5 header/extra-record time, RAR4 DOS + extended time)
//! restore to disk on extraction, directories deepest-first after
//! children; entries with no stored time are left untouched and
//! inexact stamps are reported via
//! [`crate::archive::ExtractionReport`]. Decoded data (stored or
//! compressed) is CRC-32-verified when the header carries a CRC.

use crate::archive::{
    crc32, create_contained_dir, dos_datetime_to_unix, prepare_dest, safe_join,
    write_contained_file, ArchiveError, ExtractionBudget, ExtractionReport, MtimeRestorer, Result,
};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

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
    /// A RAR5 method above 5 is kept as-is; an unknown RAR4
    /// method byte is reported as 0xFF here and verbatim in
    /// [`RarEntry::method_byte`]. Both list and refuse by name.
    pub method: u8,
    /// Raw RAR4 method byte (0x30 stored .. 0x35 best when
    /// recognized); `None` for RAR5 entries.
    pub method_byte: Option<u8>,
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
    /// The entry's data continues from/to another volume (for a
    /// merged multi-volume entry: it was split, and all fragments
    /// are present).
    pub split: bool,
    /// This fragment continues an entry from the previous volume
    /// (always false on a merged logical entry).
    pub split_before: bool,
    /// This fragment continues into the next volume (always false
    /// on a merged logical entry).
    pub split_after: bool,
    /// Link target when a redirection extra record marks this entry
    /// as a symlink/hardlink/junction. Such entries are never
    /// created on disk by [`extract_rar`].
    pub link_target: Option<String>,
    /// Offset of the (first) data area within its volume's bytes.
    data_offset: usize,
    data_crc32: Option<u32>,
    /// Data fragments in volume order. A single-volume listing has
    /// exactly one fragment in volume 0; a merged multi-volume
    /// entry has one fragment per volume it spans, and an entry
    /// wholly inside a later volume has one fragment there.
    fragments: Vec<RarFragment>,
    /// All fragments are present (not split, or merged from a
    /// complete volume set), so the entry can be read through the
    /// matching single- or multi-volume reader.
    split_complete: bool,
    /// Header said the unpacked size is unknown (RAR5); `size`
    /// then holds the packed total.
    unknown_size: bool,
    /// True for RAR5 entries, false for RAR4. Compressed decoding
    /// is RAR5-only, so the read path needs the generation even
    /// though `algorithm_version` alone would usually imply it.
    is_rar5: bool,
    /// RAR5 compression information carried reserved bits above
    /// the dictionary-size field: an unknown compression feature
    /// this reader must not guess at.
    reserved_compression_flags: bool,
    /// Encryption parameters the header carries, verbatim: the
    /// RAR5 encryption extra record payload, or the RAR4 salt
    /// (empty when the password flag is set without a salt).
    /// `None` when unencrypted. Compared across split fragments
    /// so a continuation encrypted under different parameters
    /// cannot merge into this entry.
    encryption_params: Option<Vec<u8>>,
}

/// One volume's slice of an entry's packed data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RarFragment {
    volume: usize,
    offset: usize,
    len: u64,
}

impl RarEntry {
    /// Stored data CRC-32 from the header, when present (listing
    /// depth: shown in archive managers, verified on read).
    pub fn crc32(&self) -> Option<u32> {
        self.data_crc32
    }

    /// True for a RAR5 entry, false for RAR 1.5-4.x.
    pub fn is_rar5(&self) -> bool {
        self.is_rar5
    }

    /// Why this entry cannot be extracted, when that is
    /// knowable from its header alone: encryption (named
    /// distinctly for stored vs compressed and split-volume vs
    /// unsplit entries, in both generations), solid compressed
    /// data, an unknown/reserved compression method, algorithm
    /// or unpack version, or reserved compression-information
    /// flags. `None` does not promise the packed stream decodes:
    /// a RAR4 PPMd block or VM-filter command is only visible
    /// inside the stream and refuses by name at read time.
    /// Stored entries at recognized old unpack versions have no
    /// reason (stored bytes need no dictionary); a stored entry
    /// at an unknown algorithm/unpack version does, because the
    /// header semantics themselves are unrecognized.
    pub fn unsupported_reason(&self) -> Option<&'static str> {
        if self.encrypted {
            // Encryption refuses first, as the read path always
            // has: even a complete split-volume set cannot be
            // decrypted, and ciphertext must never be handed
            // back as if it were the file. The combinations are
            // named distinctly so a split encrypted entry is not
            // confused with a missing-volume problem.
            return Some(match (self.is_rar5, self.split, self.method) {
                (true, true, 0) => "rar5 encrypted split-volume stored entry (password-protected; RAR encryption extraction is not supported)",
                (true, true, 1..=5) => "rar5 encrypted split-volume compressed entry (password-protected; RAR encryption extraction is not supported)",
                (true, true, _) => "rar5 encrypted split-volume entry (password-protected; RAR encryption extraction is not supported)",
                (true, false, 0) => "rar5 encrypted stored entry (password-protected; RAR encryption extraction is not supported)",
                (true, false, 1..=5) => "rar5 encrypted compressed entry (password-protected; RAR encryption extraction is not supported)",
                (true, false, _) => "rar5 encrypted entry (password-protected; RAR encryption extraction is not supported)",
                (false, true, 0) => "rar4 encrypted split-volume stored entry (password-protected; RAR encryption extraction is not supported)",
                (false, true, 1..=5) => "rar4 encrypted split-volume compressed entry (password-protected; RAR encryption extraction is not supported)",
                (false, true, _) => "rar4 encrypted split-volume entry (password-protected; RAR encryption extraction is not supported)",
                (false, false, 0) => "rar4 encrypted stored entry (password-protected; RAR encryption extraction is not supported)",
                (false, false, 1..=5) => "rar4 encrypted compressed entry (password-protected; RAR encryption extraction is not supported)",
                (false, false, _) => "rar4 encrypted entry (password-protected; RAR encryption extraction is not supported)",
            });
        }
        if self.is_rar5 {
            if self.algorithm_version == 1 {
                return Some(
                    "rar 7.0 compression algorithm version 1 (only RAR 5.0 entries can be extracted)",
                );
            }
            if self.algorithm_version > 1 {
                return Some(
                    "rar unknown compression algorithm version (only RAR 5.0 entries can be extracted)",
                );
            }
            if self.reserved_compression_flags {
                return Some(
                    "rar5 reserved compression-information flags (unknown compression feature)",
                );
            }
            if self.method > 5 {
                return Some(
                    "rar5 unknown compression method (only stored and methods 1-5 can be extracted)",
                );
            }
            if self.solid && self.method != 0 {
                return Some(
                    "rar5 solid compressed entry (dictionary continues from earlier files)",
                );
            }
            return None;
        }
        if let Some(byte) = self.method_byte {
            if !(0x30..=0x35).contains(&byte) {
                return Some(
                    "rar4 unknown compression method byte (only stored 0x30 and methods 0x31-0x35 can be extracted)",
                );
            }
        }
        if self.method != 0 {
            match self.algorithm_version {
                15 => {
                    return Some(
                        "rar4 unpack version 15 (RAR 1.5) compressed entry (only version-29 LZSS entries can be extracted)",
                    )
                }
                20 => {
                    return Some(
                        "rar4 unpack version 20 (RAR 2.0) compressed entry (only version-29 LZSS entries can be extracted)",
                    )
                }
                26 => {
                    return Some(
                        "rar4 unpack version 26 (RAR 2.6) compressed entry (only version-29 LZSS entries can be extracted)",
                    )
                }
                _ => {}
            }
        }
        if !matches!(self.algorithm_version, 15 | 20 | 26 | 29) {
            return Some(
                "rar4 unknown unpack version (only versions 15, 20, 26 and 29 are recognized)",
            );
        }
        if self.solid && self.method != 0 {
            return Some("rar4 solid compressed entry (dictionary continues from earlier files)");
        }
        None
    }

    /// True when this entry is stored (method 0), unencrypted,
    /// not a link, and every fragment is present.
    pub fn is_stored(&self) -> bool {
        self.method == 0
            && self.unsupported_reason().is_none()
            && !self.encrypted
            && self.split_complete
            && self.link_target.is_none()
    }

    /// True when this entry's bytes can be read: stored, a
    /// non-solid RAR5 algorithm-version-0 compressed entry, or a
    /// non-solid RAR4 unpack-version-29 LZSS entry (a PPMd block
    /// or VM filter inside such a stream still refuses at read
    /// time with a named `Unsupported`); unencrypted, not a link,
    /// and every fragment present (use [`read_rar_entry`] for a
    /// single-volume listing, [`read_rar_entry_volumes`] /
    /// [`RarVolumeSet::read_entry`] for a merged multi-volume
    /// entry).
    pub fn is_readable(&self) -> bool {
        !self.encrypted
            && self.split_complete
            && self.link_target.is_none()
            && self.unsupported_reason().is_none()
            && (self.method == 0
                || (self.is_rar5 && self.algorithm_version == 0)
                || (!self.is_rar5 && self.algorithm_version == 29))
    }

    /// Number of volume fragments this entry's data spans in the
    /// listing it came from (1 for an unsplit entry).
    pub fn fragment_count(&self) -> usize {
        self.fragments.len()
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
    let mut encryption_params = None;
    let mut link_target = None;
    let mut mtime = mtime;
    for (record_type, payload) in parse_extra_records(&data[block.extra.clone()])? {
        match record_type {
            EXTRA_ENCRYPTION => {
                // Version vint, flags vint (0x0001: password
                // check value present), KDF-count byte, 16-byte
                // salt, 16-byte IV, then the 8-byte password
                // check value and its 4-byte checksum when
                // flagged. A record too short to hold those
                // fields is corrupt, not merely unsupported:
                // refuse the listing rather than guess which
                // bytes are salt/IV. The payload is kept
                // verbatim so split fragments can be checked
                // for identical encryption parameters.
                let mut rec = Reader::new(payload);
                let _version = rec
                    .vint()
                    .map_err(|_| ArchiveError::Invalid("rar5 encryption record truncated"))?;
                let enc_flags = rec
                    .vint()
                    .map_err(|_| ArchiveError::Invalid("rar5 encryption record truncated"))?;
                let need = 1 + 16 + 16 + if enc_flags & 0x0001 != 0 { 12 } else { 0 };
                if payload.len() - rec.pos < need {
                    return Err(ArchiveError::Invalid("rar5 encryption record truncated"));
                }
                encrypted = true;
                encryption_params = Some(payload.to_vec());
            }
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
        method_byte: None,
        algorithm_version: (compression & 0x3f) as u8,
        solid: compression & 0x40 != 0,
        host_os,
        encrypted,
        split: block.flags & (FLAG_SPLIT_BEFORE | FLAG_SPLIT_AFTER) != 0,
        split_before: block.flags & FLAG_SPLIT_BEFORE != 0,
        split_after: block.flags & FLAG_SPLIT_AFTER != 0,
        link_target,
        data_offset: block.data.start,
        data_crc32,
        fragments: vec![RarFragment {
            volume: 0,
            offset: block.data.start,
            len: packed_size,
        }],
        split_complete: block.flags & (FLAG_SPLIT_BEFORE | FLAG_SPLIT_AFTER) == 0,
        unknown_size: file_flags & FILE_FLAG_UNKNOWN_SIZE != 0,
        is_rar5: true,
        // Bits 0-5 version, 6 solid, 7-9 method, 10-13
        // dictionary size; anything above is reserved.
        reserved_compression_flags: compression >> 14 != 0,
        encryption_params,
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

const MHD_VOLUME: u16 = 0x0001;
const MHD_SOLID: u16 = 0x0008;
const MHD_PASSWORD: u16 = 0x0080;

/// End-of-archive header flags (RAR4).
const EARC_NEXT_VOLUME: u16 = 0x0001;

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
    let encryption_params = if flags & LHD_SALT != 0 {
        let salt = header
            .get(pos..pos + 8)
            .ok_or(ArchiveError::Invalid("rar4 salt truncated"))?;
        pos += 8;
        Some(salt.to_vec())
    } else if flags & LHD_PASSWORD != 0 {
        // Password flag without a salt: encrypted with no
        // per-entry parameters to compare across fragments.
        Some(Vec::new())
    } else {
        None
    };
    let mut mtime = dos_datetime_to_unix(ftime as u16, (ftime >> 16) as u16);
    if flags & LHD_EXTTIME != 0 {
        let adjust = rar4_exttime_mtime_adjust(header, pos)?;
        if let Some(m) = mtime {
            mtime = Some(m + adjust);
        }
    }
    // An unknown method byte does not fail the whole listing:
    // the entry lists with the byte preserved and refuses by
    // name on read (see `unsupported_reason`).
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
        method: if (0x30..=0x35).contains(&method_byte) {
            method_byte - 0x30
        } else {
            0xff
        },
        method_byte: Some(method_byte),
        algorithm_version: unp_ver,
        solid: flags & LHD_SOLID != 0,
        host_os: u64::from(unix_host),
        encrypted: flags & (LHD_PASSWORD | LHD_SALT) != 0,
        split: flags & (LHD_SPLIT_BEFORE | LHD_SPLIT_AFTER) != 0,
        split_before: flags & LHD_SPLIT_BEFORE != 0,
        split_after: flags & LHD_SPLIT_AFTER != 0,
        link_target,
        data_offset: offset + header.len(),
        data_crc32: Some(file_crc),
        fragments: vec![RarFragment {
            volume: 0,
            offset: offset + header.len(),
            len: packed_size,
        }],
        split_complete: flags & (LHD_SPLIT_BEFORE | LHD_SPLIT_AFTER) == 0,
        unknown_size: false,
        is_rar5: false,
        reserved_compression_flags: false,
        encryption_params,
    };
    Ok((entry, packed_size))
}

/// One parsed volume: its file entries (fragments, when split)
/// plus the volume-set facts its main/end headers declare.
struct VolumeParse {
    entries: Vec<RarEntry>,
    is_rar5: bool,
    /// Main header says this archive is part of a volume set.
    is_volume: bool,
    /// 0-based volume number when the format records one (RAR5
    /// main header, when the writer included it).
    volume_number: Option<u64>,
    /// End header says more volumes follow this one.
    more_volumes: bool,
    /// Main header declares a solid archive (RAR5 archive flag
    /// 0x0004, RAR4 MHD_SOLID): the dictionary continues across
    /// files even where a per-file solid flag was omitted.
    archive_solid: bool,
}

/// Walk RAR4 blocks starting just past the signature.
fn parse_volume_rar4(data: &[u8], mut offset: usize) -> Result<VolumeParse> {
    let mut entries = Vec::new();
    let mut saw_main = false;
    let mut is_volume = false;
    let mut more_volumes = false;
    let mut archive_solid = false;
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
                        "rar4 encrypted headers (password-protected archive; header decryption is not supported)",
                    ));
                }
                is_volume = flags & MHD_VOLUME != 0;
                archive_solid = flags & MHD_SOLID != 0;
                saw_main = true;
            }
            HEAD3_FILE => entries.push(entry.expect("file entry parsed above")),
            HEAD3_SERVICE => {} // comment/recovery/etc: skipped
            HEAD3_ENDARC => {
                more_volumes = flags & EARC_NEXT_VOLUME != 0;
                break;
            }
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
    Ok(VolumeParse {
        entries,
        is_rar5: false,
        is_volume,
        // RAR4 records a volume number only in the end header
        // (and writers omit it freely); sequencing there rests on
        // the file names plus split-flag continuity instead.
        volume_number: None,
        more_volumes,
        archive_solid,
    })
}

/// Walk all blocks of one volume, returning its entries and
/// volume-set facts.
fn parse_volume(data: &[u8]) -> Result<VolumeParse> {
    let (signature_at, is_rar5) =
        find_signature(data).ok_or(ArchiveError::Invalid("rar signature not found"))?;
    if !is_rar5 {
        return parse_volume_rar4(data, signature_at + RAR4_SIGNATURE.len());
    }
    let mut offset = signature_at + RAR5_SIGNATURE.len();
    let mut entries = Vec::new();
    let mut saw_main = false;
    let mut is_volume = false;
    let mut volume_number = None;
    let mut more_volumes = false;
    let mut archive_solid = false;
    while let Some(block) = parse_block(data, offset)? {
        offset = block.next;
        match block.header_type {
            HEADER_MAIN => {
                // Archive flags vint: 0x0001 volume set, 0x0002
                // volume-number field present (0-based), 0x0004
                // solid, 0x0008 recovery record, 0x0010 locked.
                let mut reader = Reader::new(&data[block.fields.clone()]);
                let archive_flags = reader.vint()?;
                is_volume = archive_flags & 0x0001 != 0;
                archive_solid = archive_flags & 0x0004 != 0;
                if archive_flags & 0x0002 != 0 {
                    volume_number = Some(reader.vint()?);
                }
                saw_main = true;
            }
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
                    "rar5 encrypted headers (password-protected archive; header decryption is not supported)",
                ));
            }
            HEADER_END => {
                // End flags vint: 0x0001 more volumes follow,
                // 0x0002 volume-number field present.
                let mut reader = Reader::new(&data[block.fields.clone()]);
                let end_flags = reader.vint()?;
                more_volumes = end_flags & 0x0001 != 0;
                break;
            }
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
    Ok(VolumeParse {
        entries,
        is_rar5: true,
        is_volume,
        volume_number,
        more_volumes,
        archive_solid,
    })
}

/// Propagate an archive-level solid declaration onto the
/// entries: every entry after the first data entry (directories
/// and links contribute nothing to the dictionary, so they do
/// not count as the first) is solid, whatever its per-file flag
/// says. `mark_first` is for a lone continuation volume, whose
/// first entry already continues an earlier dictionary.
fn mark_archive_solid(entries: &mut [RarEntry], mark_first: bool) {
    let mut seen_data = mark_first;
    for entry in entries {
        if seen_data {
            entry.solid = true;
        }
        if !entry.is_dir && entry.link_target.is_none() {
            seen_data = true;
        }
    }
}

fn parse_entries(data: &[u8]) -> Result<Vec<RarEntry>> {
    let mut volume = parse_volume(data)?;
    if volume.archive_solid {
        let continuation = volume.volume_number.is_some_and(|n| n > 0)
            || volume.entries.first().is_some_and(|e| e.split_before);
        mark_archive_solid(&mut volume.entries, continuation);
    }
    Ok(volume.entries)
}

/// List a RAR5 or RAR4 archive's file entries. Every entry lists
/// with full metadata, readable or not. A lone
/// volume of a split set lists its fragments as-is (split flags
/// set); use [`list_rar_volumes`] / [`load_rar_volume_set`] for
/// the merged logical entries.
pub fn list_rar(data: &[u8]) -> Result<Vec<RarEntry>> {
    parse_entries(data)
}

// ---------- RAR5 compressed-stream decoder ----------
//
// Behaviour follows libarchive's BSD-licensed RAR5 reader
// (archive_read_support_format_rar5.c, Grzegorz Antoniak): block
// headers, Huffman table stream, command codes, distance cache
// and filters. Written from that behaviour, not from UnRAR.

const HUFF_BC: usize = 20;
const HUFF_NC: usize = 306;
const HUFF_DC: usize = 64;
const HUFF_LDC: usize = 16;
const HUFF_RC: usize = 44;
const HUFF_TABLE_SIZE: usize = HUFF_NC + HUFF_DC + HUFF_RC + HUFF_LDC;
/// Decoded-size cap for an entry whose header says the unpacked
/// size is unknown (known sizes are enforced exactly).
const MAX_UNKNOWN_UNPACKED: u64 = 1 << 30;

/// MSB-first bit reader over one compressed block's data. Reads
/// past the end yield zero bits (the format's peek-ahead does the
/// same); callers bound consumption by the block's valid-bit count.
struct BitReader<'a> {
    data: &'a [u8],
    /// Absolute bit position.
    pos: usize,
}

impl BitReader<'_> {
    fn bit(&mut self) -> u32 {
        let byte = self.data.get(self.pos / 8).copied().unwrap_or(0);
        let bit = (byte >> (7 - (self.pos % 8))) & 1;
        self.pos += 1;
        bit as u32
    }

    fn bits(&mut self, n: u32) -> u32 {
        let mut value = 0u32;
        for _ in 0..n {
            value = (value << 1) | self.bit();
        }
        value
    }
}

/// Canonical Huffman table built from code lengths (0 = unused).
/// Codes are assigned in (length, symbol) order, as in the format.
struct Huffman {
    /// Symbols sorted by (length, symbol).
    symbols: Vec<u16>,
    /// Number of codes of each length (index 1..=15).
    counts: [u16; 16],
    max_len: u8,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self> {
        // Kraft check: an over-subscribed length set cannot be a
        // prefix code. Incomplete sets are tolerated (the
        // reference decoder tolerates them too); decoding a bit
        // pattern with no symbol is then an error, never a guess.
        let mut kraft: u32 = 0;
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err(ArchiveError::Invalid("rar huffman code length over 15"));
            }
            if len > 0 {
                kraft += 1u32 << (15 - len);
                if kraft > (1 << 15) {
                    return Err(ArchiveError::Invalid(
                        "rar huffman code lengths over-subscribed",
                    ));
                }
                counts[len as usize] += 1;
            }
        }
        let max_len = lengths.iter().copied().max().unwrap_or(0);
        let mut symbols = Vec::new();
        for len in 1..=max_len {
            for (symbol, &symbol_len) in lengths.iter().enumerate() {
                if symbol_len == len {
                    symbols.push(symbol as u16);
                }
            }
        }
        Ok(Self {
            symbols,
            counts,
            max_len,
        })
    }

    fn decode(&self, reader: &mut BitReader) -> Result<u16> {
        if self.symbols.is_empty() {
            return Err(ArchiveError::Invalid(
                "rar huffman table is empty but a symbol was required",
            ));
        }
        // Standard canonical walk: track the first code of each
        // length and where its symbols start.
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..=self.max_len {
            code |= reader.bit() as i32;
            let count = self.counts[len as usize] as i32;
            if code - first < count {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(ArchiveError::Invalid(
            "rar huffman bit pattern has no symbol",
        ))
    }
}

struct Rar5Tables {
    literal: Huffman,
    distance: Huffman,
    low_distance: Huffman,
    repeat: Huffman,
}

/// Parse the Huffman tables at the start of a block's data,
/// leaving `reader` positioned at the first command bit.
fn parse_rar5_tables(reader: &mut BitReader) -> Result<Rar5Tables> {
    // Bit-length alphabet: HUFF_BC nibble-coded lengths. Nibble 15
    // escapes: followed by 0 it is a literal length 15, followed
    // by n > 0 it is a run of n + 2 zero lengths.
    let mut bit_lengths = [0u8; HUFF_BC];
    let mut w = 0;
    while w < HUFF_BC {
        if reader.pos / 8 >= reader.data.len() {
            return Err(ArchiveError::Invalid(
                "rar5 truncated data in huffman tables",
            ));
        }
        let value = reader.bits(4) as u8;
        if value == 15 {
            let next = reader.bits(4) as u8;
            if next == 0 {
                bit_lengths[w] = 15;
                w += 1;
            } else {
                for _ in 0..(next as usize + 2) {
                    if w < HUFF_BC {
                        bit_lengths[w] = 0;
                        w += 1;
                    }
                }
            }
        } else {
            bit_lengths[w] = value;
            w += 1;
        }
    }
    let bit_length_table = Huffman::new(&bit_lengths)?;

    // The 430 code lengths, Huffman-coded with run symbols:
    // 0-15 literal length, 16 = repeat previous 3 + 3 bits,
    // 17 = repeat previous 11 + 7 bits, 18 = zero 3 + 3 bits,
    // 19 = zero 11 + 7 bits. Runs may overrun the table end and
    // are truncated there, as in the reference decoder.
    let mut table = [0u8; HUFF_TABLE_SIZE];
    let mut i = 0;
    while i < HUFF_TABLE_SIZE {
        let num = bit_length_table.decode(reader)?;
        match num {
            0..=15 => {
                table[i] = num as u8;
                i += 1;
            }
            16..=19 => {
                let count = if num % 2 == 0 {
                    3 + reader.bits(3) as usize
                } else {
                    11 + reader.bits(7) as usize
                };
                if num < 18 {
                    if i == 0 {
                        return Err(ArchiveError::Invalid(
                            "rar5 huffman table repeat with no previous length",
                        ));
                    }
                    let prev = table[i - 1];
                    for _ in 0..count {
                        if i < HUFF_TABLE_SIZE {
                            table[i] = prev;
                            i += 1;
                        }
                    }
                } else {
                    i = (i + count).min(HUFF_TABLE_SIZE);
                }
            }
            _ => {
                return Err(ArchiveError::Invalid(
                    "rar5 huffman table symbol out of range",
                ))
            }
        }
    }
    let mut at = 0;
    let mut take = |n: usize| -> Result<Huffman> {
        let table = Huffman::new(&table[at..at + n])?;
        at += n;
        Ok(table)
    };
    Ok(Rar5Tables {
        literal: take(HUFF_NC)?,
        distance: take(HUFF_DC)?,
        low_distance: take(HUFF_LDC)?,
        repeat: take(HUFF_RC)?,
    })
}

/// Length slot to match length: slots 0-7 are lengths 2-9, higher
/// slots add extra bits. (The caller adds the distance-based
/// increments for fresh matches.)
fn decode_code_length(reader: &mut BitReader, code: u16) -> usize {
    let mut length = 2usize;
    let lbits = if code < 8 {
        length += code as usize;
        0
    } else {
        let lbits = (code / 4 - 1) as u32;
        length += ((4 | (code & 3)) as usize) << lbits;
        lbits
    };
    if lbits > 0 {
        length += reader.bits(lbits) as usize;
    }
    length
}

/// One declared output filter. `start`/`len` address the decoded
/// (unfiltered) stream; filters never overlap and are applied to
/// a copy of the output at the end, so matches keep reading the
/// unfiltered bytes exactly as the format intends.
struct Rar5Filter {
    kind: u32,
    start: usize,
    len: usize,
    channels: usize,
}

fn parse_filter_data(reader: &mut BitReader) -> u32 {
    let bytes = reader.bits(2) + 1;
    let mut data = 0u32;
    for i in 0..bytes {
        data += reader.bits(8) << (i * 8);
    }
    data
}

fn parse_rar5_filter(
    reader: &mut BitReader,
    write_pos: usize,
    previous: Option<(usize, usize)>,
) -> Result<Rar5Filter> {
    let block_start = parse_filter_data(reader) as usize;
    let block_length = parse_filter_data(reader) as usize;
    let kind = reader.bits(3);
    if kind > 3 {
        return Err(ArchiveError::Unsupported(
            "rar5 unknown output filter type (only delta, E8, E8E9 and ARM filters can be extracted)",
        ));
    }
    if !(4..=0x40_0000).contains(&block_length) {
        return Err(ArchiveError::Invalid("rar5 invalid filter encountered"));
    }
    let start = write_pos
        .checked_add(block_start)
        .ok_or(ArchiveError::Invalid("rar5 filter offset overflow"))?;
    // A new filter must start at or after the previous filter's
    // end (the first filter is unconstrained).
    if let Some((prev_start, prev_len)) = previous {
        if start < prev_start + prev_len {
            return Err(ArchiveError::Invalid(
                "rar5 filter overlaps the previous filter",
            ));
        }
    }
    let channels = if kind == 0 {
        reader.bits(5) as usize + 1
    } else {
        0
    };
    Ok(Rar5Filter {
        kind,
        start,
        len: block_length,
        channels,
    })
}

fn apply_rar5_filter(out: &mut [u8], raw: &[u8], filter: &Rar5Filter) {
    let (start, len) = (filter.start, filter.len);
    match filter.kind {
        // Delta: source is grouped by channel; each channel is a
        // running difference (prev -= byte) interleaved back.
        0 => {
            let mut src = start;
            for channel in 0..filter.channels {
                let mut prev = 0u8;
                let mut dest = start + channel;
                while dest < start + len {
                    prev = prev.wrapping_sub(raw[src]);
                    out[dest] = prev;
                    src += 1;
                    dest += filter.channels;
                }
            }
        }
        // E8 / E8E9: x86 call/jump relative addresses were stored
        // absolute-ish; convert back relative to the position.
        1 | 2 => {
            out[start..start + len].copy_from_slice(&raw[start..start + len]);
            const FILE_SIZE: u32 = 0x100_0000;
            let mut i = 0;
            while i + 4 < len {
                let b = raw[start + i];
                i += 1;
                if b == 0xE8 || (filter.kind == 2 && b == 0xE9) {
                    let addr =
                        u32::from_le_bytes(raw[start + i..start + i + 4].try_into().unwrap());
                    let offset = ((i + start) as u32) % FILE_SIZE;
                    let fixed = if addr & 0x8000_0000 != 0 {
                        if (addr.wrapping_add(offset)) & 0x8000_0000 == 0 {
                            Some(addr.wrapping_add(FILE_SIZE))
                        } else {
                            None
                        }
                    } else if addr.wrapping_sub(FILE_SIZE) & 0x8000_0000 != 0 {
                        Some(addr.wrapping_sub(offset))
                    } else {
                        None
                    };
                    if let Some(fixed) = fixed {
                        out[start + i..start + i + 4].copy_from_slice(&fixed.to_le_bytes());
                    }
                    i += 4;
                }
            }
        }
        // ARM: BL instructions (0xEB in the top byte) had their
        // branch offset stored absolute; make it relative again.
        _ => {
            out[start..start + len].copy_from_slice(&raw[start..start + len]);
            let mut i = 0;
            while i + 3 < len {
                if raw[start + i + 3] == 0xEB {
                    let word =
                        u32::from_le_bytes(raw[start + i..start + i + 4].try_into().unwrap());
                    let offset = (word & 0x00ff_ffff).wrapping_sub(((i + start) / 4) as u32);
                    let fixed = (offset & 0x00ff_ffff) | 0xeb00_0000;
                    out[start + i..start + i + 4].copy_from_slice(&fixed.to_le_bytes());
                }
                i += 4;
            }
        }
    }
}

/// Decode a whole RAR5 compressed entry's packed bytes.
/// `expected` is the unpacked size when the header records one.
fn decompress_rar5(packed: &[u8], expected: Option<u64>) -> Result<Vec<u8>> {
    let cap = expected.unwrap_or(MAX_UNKNOWN_UNPACKED);
    let mut out: Vec<u8> = Vec::new();
    let mut filters: Vec<Rar5Filter> = Vec::new();
    let mut tables: Option<Rar5Tables> = None;
    let mut dist_cache = [0usize; 4];
    let mut last_len = 0usize;
    let mut at = 0usize;
    let mut saw_last_block = false;

    let check_room = |out: &Vec<u8>, add: usize| -> Result<()> {
        if out.len() as u64 + add as u64 > cap {
            return Err(if expected.is_some() {
                ArchiveError::Invalid("rar5 decoded data exceeds the unpacked size")
            } else {
                ArchiveError::LimitExceeded(format!(
                    "rar5 entry with unknown unpacked size exceeds {MAX_UNKNOWN_UNPACKED} decoded bytes"
                ))
            });
        }
        Ok(())
    };

    while at < packed.len() {
        if saw_last_block {
            return Err(ArchiveError::Invalid(
                "rar5 packed data continues past the last block",
            ));
        }
        // Block header: flags byte, checksum byte, then the block
        // size in 1-3 little-endian bytes.
        let header = packed.get(at..at + 2).ok_or(ArchiveError::Invalid(
            "rar5 compressed block header truncated",
        ))?;
        let (flags, checksum) = (header[0], header[1]);
        let byte_count = ((flags >> 3) & 7) as usize;
        if byte_count > 2 {
            return Err(ArchiveError::Unsupported(
                "rar5 reserved compressed block header size (unknown compression feature)",
            ));
        }
        let size_bytes = packed
            .get(at + 2..at + 3 + byte_count)
            .ok_or(ArchiveError::Invalid(
                "rar5 compressed block header truncated",
            ))?;
        let mut block_size = 0usize;
        for (i, &byte) in size_bytes.iter().enumerate() {
            block_size |= (byte as usize) << (i * 8);
        }
        let expected_checksum = 0x5Au8
            ^ flags
            ^ (block_size as u8)
            ^ ((block_size >> 8) as u8)
            ^ ((block_size >> 16) as u8);
        if checksum != expected_checksum {
            return Err(ArchiveError::Invalid(
                "rar5 compressed block checksum error",
            ));
        }
        let table_present = flags & 0x80 != 0;
        let last_block = flags & 0x40 != 0;
        // Valid bits in the block's last byte (1-8).
        let last_byte_bits = (flags & 7) as usize + 1;
        at += 3 + byte_count;
        let block = packed
            .get(at..at + block_size)
            .ok_or(ArchiveError::Invalid("rar5 compressed block truncated"))?;
        at += block_size;
        saw_last_block = last_block;
        if block_size == 0 {
            if table_present {
                return Err(ArchiveError::Invalid(
                    "rar5 empty compressed block claims Huffman tables",
                ));
            }
            continue;
        }
        let valid_bits = (block_size - 1) * 8 + last_byte_bits;
        let mut reader = BitReader {
            data: block,
            pos: 0,
        };
        if table_present {
            tables = Some(parse_rar5_tables(&mut reader)?);
            if reader.pos > valid_bits {
                return Err(ArchiveError::Invalid(
                    "rar5 huffman tables overrun the compressed block",
                ));
            }
        }
        let tables = tables.as_ref().ok_or(ArchiveError::Invalid(
            "rar5 compressed block has no Huffman tables",
        ))?;
        while reader.pos < valid_bits {
            let num = tables.literal.decode(&mut reader)?;
            match num {
                0..=255 => {
                    check_room(&out, 1)?;
                    out.push(num as u8);
                }
                256 => {
                    let previous = filters.last().map(|f| (f.start, f.len));
                    filters.push(parse_rar5_filter(&mut reader, out.len(), previous)?);
                }
                257 => {
                    if last_len != 0 {
                        copy_match(&mut out, last_len, dist_cache[0], &check_room)?;
                    }
                }
                258..=261 => {
                    let idx = (num - 258) as usize;
                    let dist = dist_cache[idx];
                    for i in (1..=idx).rev() {
                        dist_cache[i] = dist_cache[i - 1];
                    }
                    dist_cache[0] = dist;
                    let len_slot = tables.repeat.decode(&mut reader)?;
                    let len = decode_code_length(&mut reader, len_slot);
                    last_len = len;
                    copy_match(&mut out, len, dist, &check_room)?;
                }
                _ => {
                    let mut len = decode_code_length(&mut reader, num - 262);
                    let dist_slot = tables.distance.decode(&mut reader)? as usize;
                    let (dbits, mut dist) = if dist_slot < 4 {
                        (0u32, 1 + dist_slot)
                    } else {
                        let dbits = (dist_slot / 2 - 1) as u32;
                        (dbits, 1 + ((2 | (dist_slot & 1)) << dbits))
                    };
                    if dbits >= 4 {
                        if dbits > 4 {
                            dist += (reader.bits(dbits - 4) as usize) << 4;
                        }
                        dist += tables.low_distance.decode(&mut reader)? as usize;
                    } else if dbits > 0 {
                        dist += reader.bits(dbits) as usize;
                    }
                    if dist > 0x100 {
                        len += 1;
                        if dist > 0x2000 {
                            len += 1;
                            if dist > 0x4_0000 {
                                len += 1;
                            }
                        }
                    }
                    dist_cache = [dist, dist_cache[0], dist_cache[1], dist_cache[2]];
                    last_len = len;
                    copy_match(&mut out, len, dist, &check_room)?;
                }
            }
            if reader.pos > valid_bits {
                return Err(ArchiveError::Invalid(
                    "rar5 compressed block overruns its valid bits",
                ));
            }
        }
    }
    if !saw_last_block {
        return Err(ArchiveError::Invalid(
            "rar5 compressed stream has no last block",
        ));
    }
    if let Some(expected) = expected {
        if out.len() as u64 != expected {
            return Err(ArchiveError::Invalid(
                "rar5 decoded size does not match the unpacked size",
            ));
        }
    }
    if filters.is_empty() {
        return Ok(out);
    }
    for filter in &filters {
        if filter.start + filter.len > out.len() {
            return Err(ArchiveError::Invalid(
                "rar5 filter range exceeds the decoded data",
            ));
        }
    }
    let mut filtered = out.clone();
    for filter in &filters {
        apply_rar5_filter(&mut filtered, &out, filter);
    }
    Ok(filtered)
}

fn copy_match(
    out: &mut Vec<u8>,
    len: usize,
    dist: usize,
    check_room: &dyn Fn(&Vec<u8>, usize) -> Result<()>,
) -> Result<()> {
    if dist == 0 || dist > out.len() {
        return Err(ArchiveError::Invalid(
            "rar match distance reaches before the decoded data",
        ));
    }
    check_room(out, len)?;
    for _ in 0..len {
        let byte = out[out.len() - dist];
        out.push(byte);
    }
    Ok(())
}

// ---------- RAR4 (unpack version 29) compressed-stream decoder ----------
//
// Behaviour follows libarchive's BSD-licensed RAR reader
// (archive_read_support_format_rar.c): block/table layout, command
// codes, length/offset slot tables and the low-offset repeat
// marker. Written from that behaviour, not from UnRAR. PPMd
// blocks and VM filters are named Unsupported, never mis-decoded.

const RAR4_NC: usize = 299;
const RAR4_DC: usize = 60;
const RAR4_LDC: usize = 17;
const RAR4_RC: usize = 28;
const RAR4_TABLE_SIZE: usize = RAR4_NC + RAR4_DC + RAR4_LDC + RAR4_RC;

const RAR4_LENGTH_BASES: [usize; 28] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96, 112, 128,
    160, 192, 224,
];
const RAR4_LENGTH_BITS: [u32; 28] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5,
];
const RAR4_OFFSET_BASES: [usize; 60] = [
    0, 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 1536,
    2048, 3072, 4096, 6144, 8192, 12288, 16384, 24576, 32768, 49152, 65536, 98304, 131072, 196608,
    262144, 327680, 393216, 458752, 524288, 589824, 655360, 720896, 786432, 851968, 917504, 983040,
    1048576, 1310720, 1572864, 1835008, 2097152, 2359296, 2621440, 2883584, 3145728, 3407872,
    3670016, 3932160,
];
const RAR4_OFFSET_BITS: [u32; 60] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13, 14, 14, 15, 15, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 18, 18, 18, 18, 18,
    18, 18, 18, 18, 18, 18, 18,
];
const RAR4_SHORT_BASES: [usize; 8] = [0, 4, 8, 16, 32, 64, 128, 192];
const RAR4_SHORT_BITS: [u32; 8] = [2, 2, 3, 4, 5, 6, 6, 6];

struct Rar4Tables {
    literal: Huffman,
    distance: Huffman,
    low_distance: Huffman,
    repeat: Huffman,
}

/// Parse one LZ block's Huffman tables. `lengths` carries the
/// previous block's 404 code lengths; a block either keeps them
/// as the delta base or resets them to zero first.
fn parse_rar4_tables(
    reader: &mut BitReader,
    lengths: &mut [u8; RAR4_TABLE_SIZE],
    keep_old: bool,
) -> Result<Rar4Tables> {
    if !keep_old {
        *lengths = [0; RAR4_TABLE_SIZE];
    }
    // Bit-length pre-code: 20 nibble-coded lengths, nibble 15
    // escaping to a zero run (next nibble n > 0: n + 2 zeros;
    // n == 0: a literal length 15).
    let mut bit_lengths = [0u8; HUFF_BC];
    let mut w = 0;
    while w < HUFF_BC {
        if reader.pos / 8 >= reader.data.len() {
            return Err(ArchiveError::Invalid(
                "rar4 truncated data in huffman tables",
            ));
        }
        let value = reader.bits(4) as u8;
        if value == 15 {
            let next = reader.bits(4) as u8;
            if next == 0 {
                bit_lengths[w] = 15;
                w += 1;
            } else {
                for _ in 0..(next as usize + 2) {
                    if w < HUFF_BC {
                        bit_lengths[w] = 0;
                        w += 1;
                    }
                }
            }
        } else {
            bit_lengths[w] = value;
            w += 1;
        }
    }
    let bit_length_table = Huffman::new(&bit_lengths)?;
    // The 404 code lengths, delta-coded: 0-15 adds to the kept
    // length (mod 16), 16/17 repeat the previous length
    // 3 + 3 bits / 11 + 7 bits, 18/19 zero that many lengths.
    // Runs may overrun the table end and are truncated there.
    let mut i = 0;
    while i < RAR4_TABLE_SIZE {
        let num = bit_length_table.decode(reader)?;
        match num {
            0..=15 => {
                lengths[i] = (lengths[i] + num as u8) & 0x0f;
                i += 1;
            }
            16..=19 => {
                let count = if num % 2 == 0 {
                    3 + reader.bits(3) as usize
                } else {
                    11 + reader.bits(7) as usize
                };
                if num < 18 {
                    if i == 0 {
                        return Err(ArchiveError::Invalid(
                            "rar4 huffman table repeat with no previous length",
                        ));
                    }
                    let prev = lengths[i - 1];
                    for _ in 0..count {
                        if i < RAR4_TABLE_SIZE {
                            lengths[i] = prev;
                            i += 1;
                        }
                    }
                } else {
                    for _ in 0..count {
                        if i < RAR4_TABLE_SIZE {
                            lengths[i] = 0;
                            i += 1;
                        }
                    }
                }
            }
            _ => {
                return Err(ArchiveError::Invalid(
                    "rar4 huffman table symbol out of range",
                ))
            }
        }
    }
    let mut at = 0;
    let mut take = |n: usize| -> Result<Huffman> {
        let table = Huffman::new(&lengths[at..at + n])?;
        at += n;
        Ok(table)
    };
    Ok(Rar4Tables {
        literal: take(RAR4_NC)?,
        distance: take(RAR4_DC)?,
        low_distance: take(RAR4_LDC)?,
        repeat: take(RAR4_RC)?,
    })
}

/// Decode a whole RAR4 unpack-version-29 compressed entry's
/// packed bytes to exactly `expected` bytes. LZ blocks only:
/// a PPMd block or a VM-filter command is named `Unsupported`.
fn decompress_rar4(packed: &[u8], expected: u64) -> Result<Vec<u8>> {
    if expected == 0 {
        // A PPMd block flag is still a named refusal even though
        // it could only decode to nothing; an LZ end marker or
        // padding for an empty file is accepted as empty.
        if packed.first().is_some_and(|byte| byte & 0x80 != 0) {
            return Err(ArchiveError::Unsupported(
                "rar4 PPMd compressed block (only LZSS/Huffman blocks can be extracted)",
            ));
        }
        return Ok(Vec::new());
    }
    let total_bits = packed.len() * 8;
    let mut out: Vec<u8> = Vec::with_capacity(expected.min(16 * 1024 * 1024) as usize);
    let check_room = |out: &Vec<u8>, add: usize| -> Result<()> {
        if out.len() as u64 + add as u64 > expected {
            return Err(ArchiveError::Invalid(
                "rar4 decoded data exceeds the unpacked size",
            ));
        }
        Ok(())
    };
    let mut reader = BitReader {
        data: packed,
        pos: 0,
    };
    let mut lengths = [0u8; RAR4_TABLE_SIZE];
    let mut dist_cache = [0usize; 4];
    let mut last_len = 0usize;
    let mut last_dist = 0usize;
    let mut last_low_offset = 0usize;
    let mut low_offset_repeats = 0usize;

    'blocks: while (out.len() as u64) < expected {
        // Blocks start byte-aligned.
        reader.pos = reader.pos.div_ceil(8) * 8;
        if reader.pos >= total_bits {
            return Err(ArchiveError::Invalid("rar4 compressed data truncated"));
        }
        if reader.bit() != 0 {
            return Err(ArchiveError::Unsupported(
                "rar4 PPMd compressed block (only LZSS/Huffman blocks can be extracted)",
            ));
        }
        let keep_old = reader.bit() != 0;
        let tables = parse_rar4_tables(&mut reader, &mut lengths, keep_old)?;
        loop {
            if (out.len() as u64) >= expected {
                break 'blocks;
            }
            if reader.pos >= total_bits {
                return Err(ArchiveError::Invalid("rar4 compressed data truncated"));
            }
            let num = tables.literal.decode(&mut reader)?;
            match num {
                0..=255 => {
                    check_room(&out, 1)?;
                    out.push(num as u8);
                }
                256 => {
                    // End of block: a set bit means a fresh table
                    // block follows for this entry; a clear bit is
                    // the end of the entry (a further bit, for a
                    // following solid entry, is not ours to read).
                    if reader.bit() != 0 {
                        continue 'blocks;
                    }
                    if (out.len() as u64) < expected {
                        return Err(ArchiveError::Invalid(
                            "rar4 end-of-entry marker before the unpacked size",
                        ));
                    }
                    break 'blocks;
                }
                257 => {
                    return Err(ArchiveError::Unsupported(
                        "rar4 VM filter in compressed stream (VM filters are not implemented; only LZSS/Huffman commands can be extracted)",
                    ));
                }
                258 => {
                    if last_len != 0 {
                        copy_match(&mut out, last_len, last_dist, &check_room)?;
                    }
                }
                259..=262 => {
                    let idx = (num - 259) as usize;
                    let dist = dist_cache[idx];
                    for i in (1..=idx).rev() {
                        dist_cache[i] = dist_cache[i - 1];
                    }
                    dist_cache[0] = dist;
                    let slot = tables.repeat.decode(&mut reader)? as usize;
                    let mut len = RAR4_LENGTH_BASES[slot] + 2;
                    if RAR4_LENGTH_BITS[slot] > 0 {
                        len += reader.bits(RAR4_LENGTH_BITS[slot]) as usize;
                    }
                    last_len = len;
                    last_dist = dist;
                    copy_match(&mut out, len, dist, &check_room)?;
                }
                263..=270 => {
                    let slot = (num - 263) as usize;
                    let dist =
                        RAR4_SHORT_BASES[slot] + 1 + reader.bits(RAR4_SHORT_BITS[slot]) as usize;
                    dist_cache = [dist, dist_cache[0], dist_cache[1], dist_cache[2]];
                    last_len = 2;
                    last_dist = dist;
                    copy_match(&mut out, 2, dist, &check_room)?;
                }
                _ => {
                    let slot = (num - 271) as usize;
                    let mut len = RAR4_LENGTH_BASES[slot] + 3;
                    if RAR4_LENGTH_BITS[slot] > 0 {
                        len += reader.bits(RAR4_LENGTH_BITS[slot]) as usize;
                    }
                    let dist_slot = tables.distance.decode(&mut reader)? as usize;
                    let mut dist = RAR4_OFFSET_BASES[dist_slot] + 1;
                    let dist_bits = RAR4_OFFSET_BITS[dist_slot];
                    if dist_bits > 0 {
                        if dist_slot > 9 {
                            if dist_bits > 4 {
                                dist += (reader.bits(dist_bits - 4) as usize) << 4;
                            }
                            if low_offset_repeats > 0 {
                                low_offset_repeats -= 1;
                                dist += last_low_offset;
                            } else {
                                let low = tables.low_distance.decode(&mut reader)? as usize;
                                if low == 16 {
                                    // Repeat the last low offset for
                                    // this and the next 15 matches.
                                    low_offset_repeats = 15;
                                    dist += last_low_offset;
                                } else {
                                    dist += low;
                                    last_low_offset = low;
                                }
                            }
                        } else {
                            dist += reader.bits(dist_bits) as usize;
                        }
                    }
                    if dist >= 0x2000 {
                        len += 1;
                        if dist >= 0x4_0000 {
                            len += 1;
                        }
                    }
                    dist_cache = [dist, dist_cache[0], dist_cache[1], dist_cache[2]];
                    last_len = len;
                    last_dist = dist;
                    copy_match(&mut out, len, dist, &check_room)?;
                }
            }
            if reader.pos > total_bits {
                return Err(ArchiveError::Invalid("rar4 compressed data truncated"));
            }
        }
    }
    if out.len() as u64 != expected {
        return Err(ArchiveError::Invalid(
            "rar4 decoded size does not match the unpacked size",
        ));
    }
    Ok(out)
}

/// Shared read path over an entry's fragments. `volumes` is the
/// byte slice of each volume in set order (a single-element slice
/// for a plain archive).
fn read_entry_fragments(volumes: &[&[u8]], entry: &RarEntry) -> Result<Vec<u8>> {
    if entry.is_dir {
        return Ok(Vec::new());
    }
    if entry.link_target.is_some() && !entry.encrypted {
        return Err(ArchiveError::Unsupported("rar link entry has no file data"));
    }
    // Header-detectable refusals (encryption, solid,
    // unknown method/version) come before the split check: an
    // encrypted/solid/unknown-method fragment would still
    // refuse in a complete volume set, so name that feature
    // rather than telling the user to open the set.
    if let Some(reason) = entry.unsupported_reason() {
        return Err(ArchiveError::Unsupported(reason));
    }
    if !entry.split_complete {
        return Err(ArchiveError::Unsupported(
            "rar multi-volume entry (split across volumes; open the volume set)",
        ));
    }
    // Reassemble the packed fragments in volume order. The total
    // allocation is bounded by the supplied volume bytes: every
    // fragment must lie inside its volume.
    let mut bytes = Vec::new();
    for fragment in &entry.fragments {
        let volume = volumes.get(fragment.volume).ok_or_else(|| {
            ArchiveError::MissingVolume(format!(
                "volume {} of the set (not supplied)",
                fragment.volume + 1
            ))
        })?;
        let end = fragment
            .offset
            .checked_add(fragment.len as usize)
            .ok_or(ArchiveError::Invalid("rar data area overflow"))?;
        let slice = volume
            .get(fragment.offset..end)
            .ok_or(ArchiveError::Invalid("rar data area truncated"))?;
        bytes.extend_from_slice(slice);
    }
    if bytes.len() as u64 != entry.packed_size {
        return Err(ArchiveError::Invalid(
            "rar entry fragment sizes do not add up",
        ));
    }
    let bytes = if entry.method == 0 {
        if !entry.unknown_size && bytes.len() as u64 != entry.size {
            return Err(ArchiveError::Invalid(
                "rar stored entry packed/unpacked size mismatch",
            ));
        }
        bytes
    } else if entry.is_rar5 {
        decompress_rar5(
            &bytes,
            if entry.unknown_size {
                None
            } else {
                Some(entry.size)
            },
        )?
    } else {
        decompress_rar4(&bytes, entry.size)?
    };
    if let Some(expected) = entry.data_crc32 {
        let actual = crc32(&bytes);
        if actual != expected {
            return Err(ArchiveError::CrcMismatch { expected, actual });
        }
    }
    Ok(bytes)
}

/// Read one entry's bytes from a single-volume archive. Stored
/// entries and non-solid RAR5 algorithm-version-0 compressed
/// entries can be read (unencrypted, non-split, non-link); the
/// data CRC32 is verified when the header carries one. An entry from a merged volume set whose data lies in (or
/// spans) later volumes is refused here — use
/// [`read_rar_entry_volumes`].
pub fn read_rar_entry(data: &[u8], entry: &RarEntry) -> Result<Vec<u8>> {
    if entry.fragments.iter().any(|f| f.volume != 0) {
        return Err(ArchiveError::Unsupported(
            "rar multi-volume entry (split across volumes; open the volume set)",
        ));
    }
    read_entry_fragments(&[data], entry)
}

/// Read one merged entry's bytes from a complete volume set
/// (volumes in set order, as passed to [`list_rar_volumes`]).
/// Stored and compressed (RAR5 / RAR4 version-29) entries are
/// reassembled across volumes, decoded and CRC-32 verified;
/// solid, RAR 7.0, PPMd/filter and encrypted (stored or
/// compressed, split or not) entries stay `Unsupported`, each
/// named distinctly.
pub fn read_rar_entry_volumes(volumes: &[&[u8]], entry: &RarEntry) -> Result<Vec<u8>> {
    read_entry_fragments(volumes, entry)
}

/// Merge per-volume fragment listings into logical entries,
/// validating split continuity: a split-after fragment must be
/// its volume's last file entry, the next volume must open with
/// the matching split-before fragment (same name, unpacked size,
/// method, encryption and CRC), and the set must end complete —
/// a dangling split or a "more volumes" end header on the last
/// supplied volume is [`ArchiveError::MissingVolume`].
fn merge_volumes(parsed: Vec<VolumeParse>) -> Result<Vec<RarEntry>> {
    if parsed.is_empty() {
        return Err(ArchiveError::Invalid("rar volume set is empty"));
    }
    let is_rar5 = parsed[0].is_rar5;
    let archive_solid = parsed.iter().any(|volume| volume.archive_solid);
    let volume_count = parsed.len();
    let mut merged: Vec<RarEntry> = Vec::new();
    let mut pending: Option<RarEntry> = None;
    for (volume_index, volume) in parsed.into_iter().enumerate() {
        if volume.is_rar5 != is_rar5 {
            return Err(ArchiveError::Invalid(
                "rar volume set mixes RAR4 and RAR5 volumes",
            ));
        }
        if let Some(number) = volume.volume_number {
            if number > volume_index as u64 {
                // The set as supplied starts (or jumps) past a
                // volume that was not supplied.
                return Err(ArchiveError::MissingVolume(format!(
                    "volume {} of the set (not supplied)",
                    volume_index + 1
                )));
            }
            if number != volume_index as u64 {
                return Err(ArchiveError::Invalid(
                    "rar volume number does not match its position in the set",
                ));
            }
        }
        let last = volume_index + 1 == volume_count;
        let entry_count = volume.entries.len();
        for (entry_index, mut entry) in volume.entries.into_iter().enumerate() {
            for fragment in &mut entry.fragments {
                fragment.volume = volume_index;
            }
            if entry.split_after && entry_index + 1 != entry_count {
                return Err(ArchiveError::Invalid(
                    "rar split entry is not the last entry of its volume",
                ));
            }
            if entry.split_before && entry_index != 0 {
                return Err(ArchiveError::Invalid(
                    "rar split continuation is not the first entry of its volume",
                ));
            }
            if entry.split_before {
                let Some(mut whole) = pending.take() else {
                    return Err(ArchiveError::MissingVolume(
                        "the previous volume of the set (entry continues from it)".to_string(),
                    ));
                };
                if entry.name != whole.name
                    || entry.method != whole.method
                    || entry.method_byte != whole.method_byte
                    || entry.algorithm_version != whole.algorithm_version
                    || entry.solid != whole.solid
                    || entry.encrypted != whole.encrypted
                    // Same encryption parameters repeated in
                    // every fragment header (RAR5 record /
                    // RAR4 salt): a continuation under
                    // different parameters is a different
                    // entry's fragment, not this one's.
                    || entry.encryption_params != whole.encryption_params
                    || entry.reserved_compression_flags != whole.reserved_compression_flags
                    || entry.unknown_size != whole.unknown_size
                    || entry.is_dir != whole.is_dir
                    || (!entry.unknown_size && !whole.unknown_size && entry.size != whole.size)
                    || matches!(
                        (entry.data_crc32, whole.data_crc32),
                        (Some(a), Some(b)) if a != b
                    )
                {
                    return Err(ArchiveError::Invalid(
                        "rar split continuation does not match the entry it continues",
                    ));
                }
                whole.packed_size = whole
                    .packed_size
                    .checked_add(entry.packed_size)
                    .ok_or(ArchiveError::Invalid("rar packed size overflow"))?;
                if whole.data_crc32.is_none() {
                    whole.data_crc32 = entry.data_crc32;
                }
                whole.fragments.extend(entry.fragments);
                if entry.split_after {
                    pending = Some(whole);
                } else {
                    whole.split_before = false;
                    whole.split_after = false;
                    whole.split_complete = true;
                    if whole.unknown_size {
                        whole.size = whole.packed_size;
                    }
                    merged.push(whole);
                }
            } else {
                if pending.is_some() {
                    return Err(ArchiveError::Invalid(
                        "rar split entry is not continued in the next volume",
                    ));
                }
                if entry.is_dir && entry.split_after {
                    return Err(ArchiveError::Invalid(
                        "rar directory entry split across volumes",
                    ));
                }
                if entry.split_after {
                    pending = Some(entry);
                } else {
                    entry.split_complete = true;
                    merged.push(entry);
                }
            }
        }
        if !last && !volume.more_volumes && pending.is_none() {
            return Err(ArchiveError::Invalid(
                "rar volumes supplied after the final volume of the set",
            ));
        }
        if last && (volume.more_volumes || pending.is_some()) {
            return Err(ArchiveError::MissingVolume(
                "the next volume of the set (not supplied)".to_string(),
            ));
        }
    }
    debug_assert!(pending.is_none());
    if archive_solid {
        // Mark after merging so fragment continuity above still
        // compares the per-file flags the writer repeated.
        mark_archive_solid(&mut merged, false);
    }
    Ok(merged)
}

/// List a complete RAR volume set (volume bytes in set order) as
/// merged logical entries: a file split across volumes appears
/// once, with its full unpacked size, total packed size, and
/// `split` set. Compressed split entries (RAR5, RAR4
/// version-29) list merged and then read through the merged
/// fragments; encrypted split entries list merged and refuse
/// by name on read. A header-encrypted volume refuses the
/// whole listing, naming the split-volume set. An incomplete
/// set is [`ArchiveError::MissingVolume`].
pub fn list_rar_volumes(volumes: &[&[u8]]) -> Result<Vec<RarEntry>> {
    let mut parsed = Vec::with_capacity(volumes.len());
    for data in volumes {
        // A header-encrypted volume in a supplied set refuses
        // as such: supplying the remaining volumes cannot help,
        // which is a different situation from a missing volume.
        parsed
            .push(parse_volume(data).map_err(|e| split_volume_header_error(e, volumes.len() > 1))?);
    }
    merge_volumes(parsed)
}

/// Rename a header-encryption refusal when the archive is
/// known to be a split-volume set (more than one volume
/// supplied, or a set being sequenced from disk), so the
/// failure is not mistaken for a missing-volume problem.
/// Other errors pass through unchanged.
fn split_volume_header_error(error: ArchiveError, in_volume_set: bool) -> ArchiveError {
    if !in_volume_set {
        return error;
    }
    match error {
        ArchiveError::Unsupported(message)
            if message.starts_with("rar5 encrypted headers") =>
        {
            ArchiveError::Unsupported(
                "rar5 encrypted headers in a split-volume set (password-protected volume headers; header decryption is not supported)",
            )
        }
        ArchiveError::Unsupported(message)
            if message.starts_with("rar4 encrypted headers") =>
        {
            ArchiveError::Unsupported(
                "rar4 encrypted headers in a split-volume set (password-protected volume headers; header decryption is not supported)",
            )
        }
        other => other,
    }
}

/// Shared extraction: pre-check every entry (zip-slip names,
/// bomb budget over declared sizes, full CRC-verified decode)
/// before writing anything, so a failure never leaves a
/// half-extracted tree. Link entries are skipped, never created.
fn extract_entries(
    entries: &[RarEntry],
    dest: &Path,
    read: &dyn Fn(&RarEntry) -> Result<Vec<u8>>,
) -> Result<ExtractionReport> {
    let mut budget = ExtractionBudget::default();
    for entry in entries {
        if entry.link_target.is_some() {
            continue;
        }
        safe_join(dest, &entry.name)?;
        budget.check_entry(
            if entry.is_dir { 0 } else { entry.size },
            Some(entry.packed_size),
        )?;
        if !entry.is_dir {
            read(entry)?;
        }
    }
    let dest = prepare_dest(dest)?;
    let mut written = Vec::new();
    let mut mtimes = MtimeRestorer::new();
    for entry in entries {
        if entry.link_target.is_some() {
            continue;
        }
        if entry.is_dir {
            let path = create_contained_dir(&dest, &entry.name)?;
            mtimes.dir(&path, entry.mtime_unix);
            continue;
        }
        let bytes = read(entry)?;
        let path = write_contained_file(&dest, &entry.name, &bytes)?;
        // Stamp before applying the stored mode (read-only modes
        // must not block it); chmod does not change mtime.
        mtimes.file(&path, entry.mtime_unix);
        #[cfg(unix)]
        if let Some(mode) = entry.mode {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode & 0o777));
        }
        written.push(path);
    }
    let (mtimes_restored, mtime_warnings) = mtimes.finish();
    Ok(ExtractionReport {
        written,
        mtimes_restored,
        mtime_warnings,
    })
}

/// Extract a single-volume RAR5 or RAR4 archive under `dest`
/// (zip-slip safe via [`safe_join`]). Fails before writing
/// anything if any entry cannot be extracted
/// (solid/PPMd/filter/encrypted/split); link entries are
/// skipped, never created. Returns paths of files written.
pub fn extract_rar(data: &[u8], dest: &Path) -> Result<Vec<PathBuf>> {
    Ok(extract_rar_with_report(data, dest)?.written)
}

/// [`extract_rar`] keeping the modification-time report.
pub fn extract_rar_with_report(data: &[u8], dest: &Path) -> Result<ExtractionReport> {
    let entries = parse_entries(data)?;
    extract_entries(&entries, dest, &|entry| read_rar_entry(data, entry))
}

/// Extract a complete RAR volume set (volume bytes in set order)
/// under `dest`: split stored and compressed (RAR5 / RAR4
/// version-29) entries are reassembled across volumes, decoded
/// and CRC-verified; encrypted split entries refuse by name
/// before anything is written, with
/// the same zip-slip and
/// bomb-budget pre-checks as [`extract_rar`] — nothing is
/// written unless every entry checks out.
pub fn extract_rar_volumes(volumes: &[&[u8]], dest: &Path) -> Result<Vec<PathBuf>> {
    Ok(extract_rar_volumes_with_report(volumes, dest)?.written)
}

/// [`extract_rar_volumes`] keeping the modification-time report.
pub fn extract_rar_volumes_with_report(volumes: &[&[u8]], dest: &Path) -> Result<ExtractionReport> {
    let entries = list_rar_volumes(volumes)?;
    extract_entries(&entries, dest, &|entry| {
        read_rar_entry_volumes(volumes, entry)
    })
}

// ---------- volume naming & loading from disk ----------

/// How a volume file name encodes its position in the set.
#[derive(Clone, Debug, PartialEq, Eq)]
enum VolumeNaming {
    /// `name.partN.rar` (RAR5, and RAR4 new numbering). `prefix`
    /// includes the original-case `.part`, `suffix` the
    /// original-case `.rar`; `width` is the zero-padded digit
    /// count (numbers wider than it simply grow).
    Part {
        prefix: String,
        suffix: String,
        width: usize,
    },
    /// Legacy: `name.rar` is volume 1, `name.r00` volume 2,
    /// `name.r01` volume 3, ... `rar_ext`/`r_ext` keep the
    /// original case (`.rar`/`.r` or `.RAR`/`.R`).
    Legacy {
        stem: String,
        rar_ext: String,
        r_ext: String,
        width: usize,
    },
}

impl VolumeNaming {
    /// File name of the 1-based `index`-th volume.
    fn name_for(&self, index: u32) -> String {
        match self {
            VolumeNaming::Part {
                prefix,
                suffix,
                width,
            } => format!("{prefix}{index:0width$}{suffix}"),
            VolumeNaming::Legacy {
                stem,
                rar_ext,
                r_ext,
                width,
            } => {
                if index <= 1 {
                    format!("{stem}{rar_ext}")
                } else {
                    let n = index - 2;
                    format!("{stem}{r_ext}{n:0width$}")
                }
            }
        }
    }
}

/// Recognize volume naming in a file name. Returns the naming
/// scheme and the 1-based index the name itself carries. A plain
/// `name.rar` is legacy volume 1; anything else is `None`.
fn parse_volume_naming(file_name: &str) -> Option<(VolumeNaming, u32)> {
    let lower = file_name.to_ascii_lowercase();
    // name.partN.rar
    if let Some(stem) = lower.strip_suffix(".rar") {
        if let Some(pos) = stem.rfind(".part") {
            let digits = &stem[pos + 5..];
            if pos > 0 && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let index: u32 = digits.parse().ok()?;
                if index == 0 {
                    // .part0.rar is not a volume name; do not
                    // fall through to plain-.rar legacy naming.
                    return None;
                }
                if index >= 1 {
                    return Some((
                        VolumeNaming::Part {
                            prefix: file_name[..pos + 5].to_string(),
                            suffix: file_name[file_name.len() - 4..].to_string(),
                            width: digits.len(),
                        },
                        index,
                    ));
                }
            }
        }
        // Plain name.rar: legacy volume 1.
        if !stem.is_empty() {
            let rar_ext = &file_name[file_name.len() - 4..];
            let r_ext = if rar_ext.starts_with(".R") {
                ".R"
            } else {
                ".r"
            };
            return Some((
                VolumeNaming::Legacy {
                    stem: file_name[..file_name.len() - 4].to_string(),
                    rar_ext: rar_ext.to_string(),
                    r_ext: r_ext.to_string(),
                    width: 2,
                },
                1,
            ));
        }
        return None;
    }
    // name.rNN (legacy continuation volumes)
    if lower.len() > 4 {
        if let Some(dot) = lower.rfind(".r") {
            let digits = &lower[dot + 2..];
            if dot > 0 && digits.len() >= 2 && digits.bytes().all(|b| b.is_ascii_digit()) {
                let n: u32 = digits.parse().ok()?;
                let upper = file_name[dot..].starts_with(".R");
                return Some((
                    VolumeNaming::Legacy {
                        stem: file_name[..dot].to_string(),
                        rar_ext: if upper { ".RAR" } else { ".rar" }.to_string(),
                        r_ext: if upper { ".R" } else { ".r" }.to_string(),
                        width: digits.len(),
                    },
                    n + 2,
                ));
            }
        }
    }
    None
}

/// File name of volume `index` (1-based) in the set `file_name`
/// belongs to, when its naming is recognized
/// (`.partN.rar` / legacy `.rar` + `.rNN`).
pub fn rar_volume_name_for(file_name: &str, index: u32) -> Option<String> {
    if index == 0 {
        return None;
    }
    parse_volume_naming(file_name).map(|(naming, _)| naming.name_for(index))
}

/// File name of the first volume of the set `file_name` belongs
/// to, when its naming is recognized.
pub fn rar_first_volume_name(file_name: &str) -> Option<String> {
    rar_volume_name_for(file_name, 1)
}

/// File name of the volume after `file_name`, when its naming is
/// recognized.
pub fn next_rar_volume_name(file_name: &str) -> Option<String> {
    let (naming, index) = parse_volume_naming(file_name)?;
    Some(naming.name_for(index + 1))
}

/// Cap on volumes in one set (a set claiming more is refused
/// rather than walking the directory forever).
pub const MAX_RAR_VOLUMES: u32 = 4096;
/// Default cap on the total bytes [`load_rar_volume_set`] holds
/// in memory across all volumes.
pub const MAX_RAR_VOLUME_SET_BYTES: u64 = 512 * 1024 * 1024;

/// A complete RAR volume set loaded from disk: every volume's
/// bytes plus the merged logical entries.
#[derive(Clone, Debug)]
pub struct RarVolumeSet {
    names: Vec<String>,
    volumes: Vec<Vec<u8>>,
    entries: Vec<RarEntry>,
    is_rar5: bool,
}

impl RarVolumeSet {
    /// Merged logical entries (split files appear once).
    pub fn entries(&self) -> &[RarEntry] {
        &self.entries
    }

    /// Volume file names in set order.
    pub fn volume_names(&self) -> &[String] {
        &self.names
    }

    pub fn volume_count(&self) -> usize {
        self.volumes.len()
    }

    pub fn is_multivolume(&self) -> bool {
        self.volumes.len() > 1
    }

    pub fn is_rar5(&self) -> bool {
        self.is_rar5
    }

    /// Total bytes across all volumes.
    pub fn total_bytes(&self) -> u64 {
        self.volumes.iter().map(|v| v.len() as u64).sum()
    }

    /// Bytes of the first volume.
    pub fn first_volume_bytes(&self) -> &[u8] {
        &self.volumes[0]
    }

    /// Consume the set, returning the first volume's bytes (for
    /// callers that only needed the set check on a single-volume
    /// archive).
    pub fn into_first_volume(self) -> Vec<u8> {
        self.volumes.into_iter().next().unwrap_or_default()
    }

    /// Read the entry at `index` (as in [`RarVolumeSet::entries`]),
    /// reassembling split data across volumes with CRC-32
    /// verification. Solid/PPMd/filter/encrypted entries are
    /// `Unsupported`.
    pub fn read_entry(&self, index: usize) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .get(index)
            .ok_or(ArchiveError::Invalid("archive entry index"))?;
        let volumes: Vec<&[u8]> = self.volumes.iter().map(|v| v.as_slice()).collect();
        read_rar_entry_volumes(&volumes, entry)
    }

    /// Extract the whole set under `dest` with the same zip-slip
    /// and bomb-budget pre-checks as [`extract_rar`].
    pub fn extract(&self, dest: &Path) -> Result<Vec<PathBuf>> {
        Ok(self.extract_with_report(dest)?.written)
    }

    /// [`RarVolumeSet::extract`] keeping the modification-time
    /// report.
    pub fn extract_with_report(&self, dest: &Path) -> Result<ExtractionReport> {
        let volumes: Vec<&[u8]> = self.volumes.iter().map(|v| v.as_slice()).collect();
        extract_entries(&self.entries, dest, &|entry| {
            read_rar_entry_volumes(&volumes, entry)
        })
    }
}

/// Read one volume file, refusing to grow past `remaining_cap`
/// bytes (metadata first, then a bounded read, so a growing file
/// or device node cannot exhaust memory).
fn read_volume_file(path: &Path, remaining_cap: u64) -> Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if meta.is_file() && meta.len() > remaining_cap {
        return Err(ArchiveError::LimitExceeded(format!(
            "rar volume set exceeds the {remaining_cap} byte in-memory limit"
        )));
    }
    let file = fs::File::open(path)?;
    let mut data = Vec::new();
    file.take(remaining_cap + 1).read_to_end(&mut data)?;
    if data.len() as u64 > remaining_cap {
        return Err(ArchiveError::LimitExceeded(format!(
            "rar volume set exceeds the {remaining_cap} byte in-memory limit"
        )));
    }
    Ok(data)
}

/// Load the complete volume set `path` belongs to, sequencing
/// sibling volume files by name (`.partN.rar` or legacy
/// `.rar`/`.rNN`). Opening any volume loads the set from the
/// first; a plain single-volume archive loads as a one-volume
/// set. A needed volume that is not present beside the opened
/// file is [`ArchiveError::MissingVolume`] naming the expected
/// file; total bytes are capped at
/// [`MAX_RAR_VOLUME_SET_BYTES`].
pub fn load_rar_volume_set(path: &Path) -> Result<RarVolumeSet> {
    load_rar_volume_set_with_limit(path, MAX_RAR_VOLUME_SET_BYTES)
}

/// [`load_rar_volume_set`] with an explicit total-bytes cap.
pub fn load_rar_volume_set_with_limit(path: &Path, max_total_bytes: u64) -> Result<RarVolumeSet> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = path.parent().unwrap_or_else(|| Path::new(""));
    let mut naming = parse_volume_naming(&file_name);
    // Part naming and opening a later volume both prove a
    // volume set even before any volume parses, which is how a
    // header-encrypted first volume is reported.
    let opened_as_set = matches!(naming, Some((VolumeNaming::Part { .. }, _)))
        || matches!(naming, Some((_, index)) if index > 1);
    // Start from the first volume: opening part3 / .r01 finds
    // part1 / .rar beside it, or names it as missing.
    if let Some((scheme, index)) = &naming {
        if *index > 1 {
            let first_name = scheme.name_for(1);
            if !dir.join(&first_name).is_file() {
                return Err(ArchiveError::MissingVolume(first_name));
            }
        }
    }
    let mut names: Vec<String> = Vec::new();
    let mut volumes: Vec<Vec<u8>> = Vec::new();
    let mut parsed: Vec<VolumeParse> = Vec::new();
    let mut total: u64 = 0;
    let mut index: u32 = 1;
    loop {
        if index > MAX_RAR_VOLUMES {
            return Err(ArchiveError::LimitExceeded(format!(
                "rar volume set has more than {MAX_RAR_VOLUMES} volumes"
            )));
        }
        let (name, volume_path) = match &naming {
            Some((scheme, _)) => {
                let name = scheme.name_for(index);
                let volume_path = dir.join(&name);
                (name, volume_path)
            }
            None => (file_name.clone(), path.to_path_buf()),
        };
        if index > 1 && !volume_path.is_file() {
            return Err(ArchiveError::MissingVolume(name));
        }
        let data = read_volume_file(&volume_path, max_total_bytes.saturating_sub(total))?;
        total += data.len() as u64;
        let volume = parse_volume(&data)
            .map_err(|e| split_volume_header_error(e, opened_as_set || index > 1))?;
        if index > 1 && !volume.is_volume {
            return Err(ArchiveError::Invalid(
                "rar continuation volume does not declare itself part of a volume set",
            ));
        }
        let split_pending = volume.entries.last().is_some_and(|e| e.split_after);
        let needs_next = volume.more_volumes || split_pending;
        names.push(name);
        volumes.push(data);
        let is_rar5 = volume.is_rar5;
        parsed.push(volume);
        if !needs_next {
            let entries = merge_volumes(parsed)?;
            return Ok(RarVolumeSet {
                names,
                volumes,
                entries,
                is_rar5,
            });
        }
        // A plain name.rar first volume may belong to either
        // naming scheme (legacy .r00 next, or a renamed
        // .part1.rar whose next is .part2.rar): prefer legacy,
        // fall back to part naming when that file is present.
        if index == 1 {
            if let Some((VolumeNaming::Legacy { stem, .. }, _)) = &naming {
                let legacy_next = naming.as_ref().unwrap().0.name_for(2);
                if !dir.join(&legacy_next).is_file() {
                    for width in [1usize, 2, 3] {
                        let part_next = format!("{stem}.part{:0width$}.rar", 2);
                        if dir.join(&part_next).is_file() {
                            naming = Some((
                                VolumeNaming::Part {
                                    prefix: format!("{stem}.part"),
                                    suffix: ".rar".to_string(),
                                    width,
                                },
                                1,
                            ));
                            break;
                        }
                    }
                }
            }
        }
        if naming.is_none() {
            return Err(ArchiveError::MissingVolume(format!(
                "the next volume after {file_name} (unrecognized volume naming)"
            )));
        }
        index += 1;
    }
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
        /// Full unpacked size when `data` is only one fragment.
        unpacked_size: Option<u64>,
        /// Full-data CRC when `data` is only one fragment.
        crc_override: Option<u32>,
        /// Extra compression-information bits (solid, version).
        compression_extra: u64,
        /// Header says the unpacked size is unknown.
        unknown_size: bool,
    }

    fn file_block(spec: &FileSpec) -> Vec<u8> {
        let mut fields = Vec::new();
        let mut file_flags = FILE_FLAG_MTIME | FILE_FLAG_CRC32;
        if spec.directory {
            file_flags |= FILE_FLAG_DIRECTORY;
        }
        if spec.unknown_size {
            file_flags |= FILE_FLAG_UNKNOWN_SIZE;
        }
        vint(&mut fields, file_flags);
        vint(
            &mut fields,
            spec.unpacked_size.unwrap_or(spec.data.len() as u64),
        );
        vint(&mut fields, 0o100644); // unix attributes
        fields.extend_from_slice(&1_700_000_000u32.to_le_bytes()); // mtime
        fields.extend_from_slice(
            &spec
                .crc_override
                .unwrap_or_else(|| crc32(spec.data))
                .to_le_bytes(),
        );
        vint(&mut fields, (spec.method << 7) | spec.compression_extra);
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
            unpacked_size: None,
            crc_override: None,
            compression_extra: 0,
            unknown_size: false,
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

    /// Spec-shaped RAR5 file-encryption extra record payload:
    /// version 0, flags 0 (no password check value), KDF count
    /// 15, 16-byte salt, 16-byte IV. Synthetic: no WinRAR/rar
    /// binary produced it, and the ciphertext in fixtures using
    /// it is placeholder bytes that must never be returned.
    fn encryption_payload(salt_byte: u8) -> Vec<u8> {
        let mut payload = vec![0u8, 0, 15];
        payload.extend_from_slice(&[salt_byte; 16]);
        payload.extend_from_slice(&[0x5au8; 16]);
        payload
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
    fn compressed_garbage_is_refused_not_misdecoded() {
        let mut spec = stored("packed.txt", b"not really compressed bytes");
        spec.method = 3;
        let data = archive(&[file_block(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries[0].method, 3);
        assert!(!entries[0].is_stored());
        assert!(entries[0].is_readable());
        // The garbage first byte claims a reserved block-size
        // field width, so this refuses as a named Unsupported
        // rather than a generic corrupt-stream error.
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
        spec.extra = extra_record(EXTRA_ENCRYPTION, &encryption_payload(0));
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
        salt_byte: u8,
        exttime: &'a [u8],
        high_sizes: Option<(u32, u32)>,
        crc_override: Option<u32>,
        unp_ver: u8,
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
            salt_byte: 0xab,
            exttime: &[],
            high_sizes: None,
            crc_override: None,
            unp_ver: 29,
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
        fields.extend_from_slice(
            &spec
                .crc_override
                .unwrap_or_else(|| crc32(spec.data))
                .to_le_bytes(),
        );
        fields.extend_from_slice(&spec.ftime.to_le_bytes());
        fields.push(spec.unp_ver); // unpack version
        fields.push(spec.method);
        fields.extend_from_slice(&(spec.name.len() as u16).to_le_bytes());
        fields.extend_from_slice(&spec.attr.to_le_bytes());
        if let Some((high_pack, high_unp)) = spec.high_sizes {
            fields.extend_from_slice(&high_pack.to_le_bytes());
            fields.extend_from_slice(&high_unp.to_le_bytes());
        }
        fields.extend_from_slice(spec.name);
        if spec.salt {
            fields.extend_from_slice(&[spec.salt_byte; 8]);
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

    // Packed RAR4 version-29 LZSS streams below were produced by
    // an independent Python encoder written for this fixture
    // (complete prefix codes: 256 main symbols at length 8, 32
    // distance at 5, 16 low-distance at 4, 16 repeat-length at
    // 4, 16 pre-code symbols at 4) and cross-checked byte-exact
    // through libarchive 3.7.2 (ctypes) on the VM: both archives
    // extract to the asserted plaintext there too. No WinRAR /
    // rar binary was available, so no producer-written archive
    // is pinned yet.
    const RAR4_LZ_PACKED_1: &str = "11111111111113c911237fee4e701011c23c3c718eeba53c8a68304d0be0551a19481c5d5a58dac8189c9bdddb88199bde081a9d5b5c1cc81bdd995c881d1a19481b185e9e48191bd9cb883fd2b0c0c4c8ccd0d4d8dce0e7f4fbfe5a3fe5affc822a72210fd0";
    const RAR4_LZ_PLAIN_1: &[u8] = b"The quick brown fox jumps over the lazy dog. The quick brown fox jumps over the lazy dog. 01234567895678quick brown fox jumps over the lazy dog. The quickEND!";
    // Two blocks: the second keeps the old table (delta lengths,
    // repeat/zero runs against a rotated assigned set) and uses
    // a >= 0x2000 distance (length increment) after building
    // 9292 bytes from a 4-byte seed by repeat-last matches.
    const RAR4_LZ_PACKED_2: &str = "11111111111113c911237fee7e1011e72174a7914d0809a13c0b0b131b27ffc7fdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfdfb511111111111113c5013d0077fed5e3c2ec389e0704f021c13a8000c9a9c9fb96a80";

    fn hex_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    fn rar4_compressed_spec<'a>(name: &'a [u8], packed: &'a [u8], plain: &[u8]) -> Rar4Spec<'a> {
        let mut spec = rar4_stored(name, packed);
        spec.method = 0x33; // normal
        spec.unp_size = Some(plain.len() as u64);
        spec.crc_override = Some(crc32(plain));
        spec
    }

    #[test]
    fn rar4_lzss_compressed_entries_read_extract() {
        // Fixture 1 exercises literals, a long match, a short
        // (length-2) match, repeat-last, a low-offset match, the
        // low-offset repeat marker and a repeat-distance match.
        let packed = hex_bytes(RAR4_LZ_PACKED_1);
        let spec = rar4_compressed_spec(b"packed.txt", &packed, RAR4_LZ_PLAIN_1);
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries[0].method, 3);
        assert_eq!(entries[0].algorithm_version, 29);
        assert!(!entries[0].is_stored());
        assert!(entries[0].is_readable());
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), RAR4_LZ_PLAIN_1);
        assert_eq!(
            crate::archive::read_archive_entry(&data, 0).unwrap(),
            RAR4_LZ_PLAIN_1
        );
        let dest = std::env::temp_dir().join(format!("crabby-rar4-lz-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        extract_rar(&data, &dest).unwrap();
        assert_eq!(fs::read(dest.join("packed.txt")).unwrap(), RAR4_LZ_PLAIN_1);
        let _ = fs::remove_dir_all(&dest);

        // Fixture 2: multi-block keep-old-table + large distance.
        let packed = hex_bytes(RAR4_LZ_PACKED_2);
        let mut plain: Vec<u8> = b"abcd".repeat(2323); // 9292 bytes
        plain.extend_from_slice(b"abcdabcdab"); // dist-8200 match, len 10
        plain.extend_from_slice(b"xyz");
        plain.extend_from_slice(b"xy"); // short match, dist 3
        assert_eq!(plain.len(), 9307);
        let spec = rar4_compressed_spec(b"big.txt", &packed, &plain);
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), plain);

        // The same packed stream split across two volumes
        // reassembles and decodes through the volume-set reader.
        let packed = hex_bytes(RAR4_LZ_PACKED_1);
        let (first, second) = packed.split_at(40);
        let frag = |part: &[u8], flags: u16| {
            let mut spec = rar4_compressed_spec(b"packed.txt", part, RAR4_LZ_PLAIN_1);
            spec.flags = flags;
            rar4_file(&spec)
        };
        let vol1 = rar4_archive(&[frag(first, LHD_SPLIT_AFTER)]);
        let vol2 = rar4_archive(&[frag(second, LHD_SPLIT_BEFORE)]);
        let entries = list_rar_volumes(&[&vol1, &vol2]).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].split && entries[0].is_readable());
        assert_eq!(
            read_rar_entry_volumes(&[&vol1, &vol2], &entries[0]).unwrap(),
            RAR4_LZ_PLAIN_1
        );
    }

    #[test]
    fn rar4_compressed_refusals_and_corruption() {
        let packed = hex_bytes(RAR4_LZ_PACKED_1);
        // Solid: dictionary continues from earlier files.
        let mut spec = rar4_compressed_spec(b"packed.txt", &packed, RAR4_LZ_PLAIN_1);
        spec.flags = LHD_SOLID;
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(!entries[0].is_readable());
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));
        // Older unpack versions keep their own algorithms.
        for ver in [15u8, 20, 26] {
            let mut spec = rar4_compressed_spec(b"packed.txt", &packed, RAR4_LZ_PLAIN_1);
            spec.unp_ver = ver;
            let data = rar4_archive(&[rar4_file(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert!(!entries[0].is_readable());
            assert!(matches!(
                read_rar_entry(&data, &entries[0]),
                Err(ArchiveError::Unsupported(_))
            ));
        }
        // PPMd block flag (first bit set): named Unsupported.
        let mut ppm = packed.clone();
        ppm[0] |= 0x80;
        let spec = rar4_compressed_spec(b"packed.txt", &ppm, RAR4_LZ_PLAIN_1);
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));
        // VM-filter command (symbol 257) inside an LZ block:
        // named Unsupported, never silently skipped. Packed
        // stream from the same independent encoder as above.
        let filter_packed =
            hex_bytes("111111111111113c50123bff680088f3cbc53c8a70404e09e0585898d93fd95999da3f80");
        let spec = rar4_compressed_spec(b"packed.txt", &filter_packed, b"abcdefgh");
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));
        // Wrong unpacked size / CRC are errors, never short reads.
        let mut spec = rar4_compressed_spec(b"packed.txt", &packed, RAR4_LZ_PLAIN_1);
        spec.unp_size = Some(RAR4_LZ_PLAIN_1.len() as u64 + 10);
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(read_rar_entry(&data, &entries[0]).is_err());
        let mut spec = rar4_compressed_spec(b"packed.txt", &packed, RAR4_LZ_PLAIN_1);
        spec.crc_override = Some(0xdead_beef);
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::CrcMismatch { .. })
        ));
        // Truncation and single-byte mutation of the packed
        // stream must never panic; a mutated stream that still
        // decodes must produce exactly the unpacked size (the
        // archive-level CRC then guards the contents).
        for cut in 0..packed.len() {
            let _ = decompress_rar4(&packed[..cut], RAR4_LZ_PLAIN_1.len() as u64);
        }
        for at in 0..packed.len() {
            for flip in [0x01u8, 0x80, 0xff] {
                let mut mutated = packed.clone();
                mutated[at] ^= flip;
                if let Ok(out) = decompress_rar4(&mutated, RAR4_LZ_PLAIN_1.len() as u64) {
                    assert_eq!(out.len(), RAR4_LZ_PLAIN_1.len());
                }
            }
        }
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
    // ---- multi-volume fixtures ----
    // RAR5 volume: main header archive flags 0x0001 (volume set)
    // | 0x0002 (volume number present, 0-based); end header flags
    // 0x0001 when more volumes follow.
    fn rar5_volume(number: u64, blocks: &[Vec<u8>], more: bool) -> Vec<u8> {
        let mut main_fields = Vec::new();
        vint(&mut main_fields, 0x0003);
        vint(&mut main_fields, number);
        let mut out = RAR5_SIGNATURE.to_vec();
        out.extend_from_slice(&block(HEADER_MAIN, 0, &main_fields, &[], &[]));
        for b in blocks {
            out.extend_from_slice(b);
        }
        let mut end_fields = Vec::new();
        vint(&mut end_fields, if more { 0x0003 } else { 0x0002 });
        vint(&mut end_fields, number);
        out.extend_from_slice(&block(HEADER_END, 0, &end_fields, &[], &[]));
        out
    }

    fn split_spec<'a>(
        name: &'a str,
        fragment: &'a [u8],
        full: &[u8],
        header_flags: u64,
    ) -> FileSpec<'a> {
        FileSpec {
            header_flags,
            unpacked_size: Some(full.len() as u64),
            crc_override: Some(crc32(full)),
            ..stored(name, fragment)
        }
    }

    /// Three RAR5 volumes: a whole file, a stored file split
    /// across all three, then a whole file in the last volume.
    fn rar5_three_volumes() -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
        let full: Vec<u8> = (0u8..=255).cycle().take(1000).collect();
        let v1 = rar5_volume(
            0,
            &[
                file_block(&stored("first.txt", b"first")),
                file_block(&split_spec(
                    "big.bin",
                    &full[..400],
                    &full,
                    FLAG_SPLIT_AFTER,
                )),
            ],
            true,
        );
        let v2 = rar5_volume(
            1,
            &[file_block(&split_spec(
                "big.bin",
                &full[400..700],
                &full,
                FLAG_SPLIT_BEFORE | FLAG_SPLIT_AFTER,
            ))],
            true,
        );
        let v3 = rar5_volume(
            2,
            &[
                file_block(&split_spec(
                    "big.bin",
                    &full[700..],
                    &full,
                    FLAG_SPLIT_BEFORE,
                )),
                file_block(&stored("last.txt", b"last")),
            ],
            false,
        );
        (v1, v2, v3, full)
    }

    #[test]
    fn rar5_split_stored_reassembles_across_volumes() {
        let (v1, v2, v3, full) = rar5_three_volumes();
        let volumes: Vec<&[u8]> = vec![&v1, &v2, &v3];
        let entries = list_rar_volumes(&volumes).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "first.txt");
        let big = &entries[1];
        assert_eq!(big.name, "big.bin");
        assert_eq!(big.size, 1000);
        assert_eq!(big.packed_size, 1000);
        assert!(big.split);
        assert!(!big.split_before && !big.split_after);
        assert_eq!(big.fragment_count(), 3);
        assert!(big.is_stored());
        assert_eq!(big.crc32(), Some(crc32(&full)));
        assert_eq!(read_rar_entry_volumes(&volumes, big).unwrap(), full);
        // Entry wholly in volume 3 reads through the set, and is
        // refused through the single-volume reader (its fragment
        // offset belongs to volume 3, not volume 1).
        assert_eq!(
            read_rar_entry_volumes(&volumes, &entries[2]).unwrap(),
            b"last"
        );
        assert!(matches!(
            read_rar_entry(&v1, &entries[2]),
            Err(ArchiveError::Unsupported(_))
        ));
        assert!(matches!(
            read_rar_entry(&v1, big),
            Err(ArchiveError::Unsupported(_))
        ));

        let dest = std::env::temp_dir().join(format!("crabby-rar-mv-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let written = extract_rar_volumes(&volumes, &dest).unwrap();
        assert_eq!(written.len(), 3);
        assert_eq!(fs::read(dest.join("big.bin")).unwrap(), full);
        assert_eq!(fs::read(dest.join("first.txt")).unwrap(), b"first");
        assert_eq!(fs::read(dest.join("last.txt")).unwrap(), b"last");
        let _ = fs::remove_dir_all(&dest);

        // Incomplete set: missing-volume error, not a partial list.
        assert!(matches!(
            list_rar_volumes(&[&v1, &v2]),
            Err(ArchiveError::MissingVolume(_))
        ));
        // Starting mid-set (continuation without its first volume).
        assert!(matches!(
            list_rar_volumes(&[&v2, &v3]),
            Err(ArchiveError::MissingVolume(_))
        ));
        // Extra volume after the final one.
        assert!(list_rar_volumes(&[&v1, &v2, &v3, &v3]).is_err());
        // Volumes out of order: volume numbers betray it.
        assert!(list_rar_volumes(&[&v2, &v1, &v3]).is_err());
    }

    #[test]
    fn rar5_split_between_files_and_empty_fragment() {
        // Volume boundary between files (no split entry): the set
        // still sequences via the end header's more-volumes flag.
        let v1 = rar5_volume(0, &[file_block(&stored("a.txt", b"a"))], true);
        let v2 = rar5_volume(1, &[file_block(&stored("b.txt", b"b"))], false);
        let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            read_rar_entry_volumes(&[&v1, &v2], &entries[1]).unwrap(),
            b"b"
        );
        assert!(matches!(
            list_rar_volumes(&[&v1]),
            Err(ArchiveError::MissingVolume(_))
        ));

        // Zero-length middle fragment still reassembles.
        let full = b"0123456789";
        let v1 = rar5_volume(
            0,
            &[file_block(&split_spec(
                "x.bin",
                &full[..4],
                full,
                FLAG_SPLIT_AFTER,
            ))],
            true,
        );
        let v2 = rar5_volume(
            1,
            &[file_block(&split_spec(
                "x.bin",
                &[],
                full,
                FLAG_SPLIT_BEFORE | FLAG_SPLIT_AFTER,
            ))],
            true,
        );
        let v3 = rar5_volume(
            2,
            &[file_block(&split_spec(
                "x.bin",
                &full[4..],
                full,
                FLAG_SPLIT_BEFORE,
            ))],
            false,
        );
        let entries = list_rar_volumes(&[&v1, &v2, &v3]).unwrap();
        assert_eq!(
            read_rar_entry_volumes(&[&v1, &v2, &v3], &entries[0]).unwrap(),
            full
        );
    }

    #[test]
    fn rar5_split_compressed_encrypted_corrupt_and_evil() {
        let full = b"0123456789abcdef";
        // Garbage compressed split entry: merges for listing,
        // read/extract refuse (its first byte claims a reserved
        // block-size field width) and nothing is written. (A
        // real compressed split entry decodes; see
        // rar5_compressed_literals_matches_and_repeats.)
        let mut a = split_spec("packed.bin", &full[..8], full, FLAG_SPLIT_AFTER);
        a.method = 3;
        let mut b = split_spec("packed.bin", &full[8..], full, FLAG_SPLIT_BEFORE);
        b.method = 3;
        let v1 = rar5_volume(0, &[file_block(&a)], true);
        let v2 = rar5_volume(1, &[file_block(&b)], false);
        let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].split && !entries[0].is_stored());
        assert!(matches!(
            read_rar_entry_volumes(&[&v1, &v2], &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));
        let dest = std::env::temp_dir().join(format!("crabby-rar-mv-c-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert!(extract_rar_volumes(&[&v1, &v2], &dest).is_err());
        assert!(!dest.join("packed.bin").exists());
        let _ = fs::remove_dir_all(&dest);

        // Encrypted split entry likewise.
        let mut a = split_spec("secret.bin", &full[..8], full, FLAG_SPLIT_AFTER);
        a.extra = extra_record(EXTRA_ENCRYPTION, &encryption_payload(0));
        let mut b = split_spec("secret.bin", &full[8..], full, FLAG_SPLIT_BEFORE);
        b.extra = extra_record(EXTRA_ENCRYPTION, &encryption_payload(0));
        let v1 = rar5_volume(0, &[file_block(&a)], true);
        let v2 = rar5_volume(1, &[file_block(&b)], false);
        let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
        assert!(entries[0].encrypted);
        assert!(matches!(
            read_rar_entry_volumes(&[&v1, &v2], &entries[0]),
            Err(ArchiveError::Unsupported(_))
        ));

        // Corrupt byte in the second fragment: CRC over the
        // reassembled data catches it; extract writes nothing.
        let (v1, v2, v3, _full) = rar5_three_volumes();
        let mut v2_bad = v2.clone();
        let pos = v2_bad.len() - 30;
        v2_bad[pos] ^= 0xff;
        // (If that byte landed in a header, listing fails instead;
        // either way the set must not extract.)
        let dest = std::env::temp_dir().join(format!("crabby-rar-mv-x-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert!(extract_rar_volumes(&[&v1, &v2_bad, &v3], &dest).is_err());
        assert!(!dest.join("big.bin").exists());
        let _ = fs::remove_dir_all(&dest);

        // Mismatched continuation (different name) is invalid.
        let v1 = rar5_volume(
            0,
            &[file_block(&split_spec(
                "a.bin",
                &full[..8],
                full,
                FLAG_SPLIT_AFTER,
            ))],
            true,
        );
        let v2 = rar5_volume(
            1,
            &[file_block(&split_spec(
                "b.bin",
                &full[8..],
                full,
                FLAG_SPLIT_BEFORE,
            ))],
            false,
        );
        assert!(matches!(
            list_rar_volumes(&[&v1, &v2]),
            Err(ArchiveError::Invalid(_))
        ));

        // Zip-slip split entry: refused before writing.
        let v1 = rar5_volume(
            0,
            &[file_block(&split_spec(
                "../evil.bin",
                &full[..8],
                full,
                FLAG_SPLIT_AFTER,
            ))],
            true,
        );
        let v2 = rar5_volume(
            1,
            &[file_block(&split_spec(
                "../evil.bin",
                &full[8..],
                full,
                FLAG_SPLIT_BEFORE,
            ))],
            false,
        );
        let dest = std::env::temp_dir().join(format!("crabby-rar-mv-e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert!(matches!(
            extract_rar_volumes(&[&v1, &v2], &dest),
            Err(ArchiveError::UnsafePath(_))
        ));
        let _ = fs::remove_dir_all(&dest);

        // Bomb budget: declared 20 MiB from 16 packed bytes trips
        // the ratio limit before anything is written.
        let mut a = split_spec("bomb.bin", &full[..8], full, FLAG_SPLIT_AFTER);
        a.unpacked_size = Some(20 * 1024 * 1024);
        let mut b = split_spec("bomb.bin", &full[8..], full, FLAG_SPLIT_BEFORE);
        b.unpacked_size = Some(20 * 1024 * 1024);
        let v1 = rar5_volume(0, &[file_block(&a)], true);
        let v2 = rar5_volume(1, &[file_block(&b)], false);
        let dest = std::env::temp_dir().join(format!("crabby-rar-mv-b-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert!(matches!(
            extract_rar_volumes(&[&v1, &v2], &dest),
            Err(ArchiveError::LimitExceeded(_))
        ));
        assert!(!dest.join("bomb.bin").exists());
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn volume_naming_sequences() {
        assert_eq!(
            rar_first_volume_name("movie.part3.rar").unwrap(),
            "movie.part1.rar"
        );
        assert_eq!(
            next_rar_volume_name("movie.part3.rar").unwrap(),
            "movie.part4.rar"
        );
        assert_eq!(
            rar_volume_name_for("movie.part01.rar", 2).unwrap(),
            "movie.part02.rar"
        );
        assert_eq!(
            rar_volume_name_for("movie.part001.rar", 12).unwrap(),
            "movie.part012.rar"
        );
        assert_eq!(
            next_rar_volume_name("movie.part99.rar").unwrap(),
            "movie.part100.rar"
        );
        assert_eq!(
            next_rar_volume_name("Movie.PART2.RAR").unwrap(),
            "Movie.PART3.RAR"
        );
        // Legacy: .rar, .r00, .r01, ... .r99, .r100
        assert_eq!(next_rar_volume_name("old.rar").unwrap(), "old.r00");
        assert_eq!(next_rar_volume_name("old.r00").unwrap(), "old.r01");
        assert_eq!(next_rar_volume_name("old.r99").unwrap(), "old.r100");
        assert_eq!(rar_first_volume_name("old.r07").unwrap(), "old.rar");
        assert_eq!(rar_volume_name_for("old.r07", 3).unwrap(), "old.r01");
        assert_eq!(next_rar_volume_name("OLD.R00").unwrap(), "OLD.R01");
        assert_eq!(rar_first_volume_name("OLD.R00").unwrap(), "OLD.RAR");
        // Not volume names.
        assert!(rar_first_volume_name("movie.part0.rar").is_none());
        // Not part naming, but a plain .rar: legacy volume 1 of
        // its own set.
        assert_eq!(
            rar_first_volume_name("movie.partx.rar").unwrap(),
            "movie.partx.rar"
        );
        assert!(rar_first_volume_name("movie.zip").is_none());
        assert!(rar_volume_name_for("movie.part1.rar", 0).is_none());
    }

    #[test]
    fn load_volume_set_from_disk_part_naming() {
        let (v1, v2, v3, full) = rar5_three_volumes();
        let dir = std::env::temp_dir().join(format!("crabby-rar-mv-disk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("set.part01.rar"), &v1).unwrap();
        fs::write(dir.join("set.part02.rar"), &v2).unwrap();
        fs::write(dir.join("set.part03.rar"), &v3).unwrap();

        // Opening the middle volume loads the whole set.
        let set = load_rar_volume_set(&dir.join("set.part02.rar")).unwrap();
        assert_eq!(set.volume_count(), 3);
        assert!(set.is_multivolume() && set.is_rar5());
        assert_eq!(
            set.volume_names(),
            ["set.part01.rar", "set.part02.rar", "set.part03.rar"]
        );
        assert_eq!(set.entries().len(), 3);
        assert_eq!(set.read_entry(1).unwrap(), full);
        let dest = dir.join("out");
        let written = set.extract(&dest).unwrap();
        assert_eq!(written.len(), 3);
        assert_eq!(fs::read(dest.join("big.bin")).unwrap(), full);

        // Missing middle volume: error names the expected file.
        fs::remove_file(dir.join("set.part02.rar")).unwrap();
        match load_rar_volume_set(&dir.join("set.part01.rar")) {
            Err(ArchiveError::MissingVolume(name)) => assert_eq!(name, "set.part02.rar"),
            other => panic!("expected MissingVolume, got {other:?}"),
        }
        // Missing first volume, opened from a later one.
        fs::remove_file(dir.join("set.part01.rar")).unwrap();
        match load_rar_volume_set(&dir.join("set.part03.rar")) {
            Err(ArchiveError::MissingVolume(name)) => assert_eq!(name, "set.part01.rar"),
            other => panic!("expected MissingVolume, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rar4_legacy_volume_set_from_disk() {
        // Legacy naming: old.rar (MHD_VOLUME | first-volume
        // 0x0100), old.r00, old.r01; end headers flag the next
        // volume (EARC_NEXT_VOLUME).
        let full: Vec<u8> = (0u8..200).collect();
        let frag = |name: &'static [u8], data: &'static [u8], flags: u16| {
            let mut spec = rar4_stored(name, data);
            spec.flags = flags;
            spec.unp_size = Some(200);
            spec.crc_override = Some(crc32(&full));
            spec
        };
        // Leak fragment slices so the specs can borrow them.
        let f1: &'static [u8] = Box::leak(full[..80].to_vec().into_boxed_slice());
        let f2: &'static [u8] = Box::leak(full[80..150].to_vec().into_boxed_slice());
        let f3: &'static [u8] = Box::leak(full[150..].to_vec().into_boxed_slice());
        let volume = |main_flags: u16, blocks: &[Vec<u8>], more: bool| {
            let mut out = RAR4_SIGNATURE.to_vec();
            out.extend_from_slice(&rar4_main(main_flags));
            for b in blocks {
                out.extend_from_slice(b);
            }
            out.extend_from_slice(&rar4_block(
                HEAD3_ENDARC,
                if more { EARC_NEXT_VOLUME } else { 0 },
                &[],
                &[],
            ));
            out
        };
        let v1 = volume(
            MHD_VOLUME | 0x0100,
            &[
                rar4_file(&rar4_stored(b"first.txt", b"first")),
                rar4_file(&frag(b"big.bin", f1, LHD_SPLIT_AFTER)),
            ],
            true,
        );
        let v2 = volume(
            MHD_VOLUME,
            &[rar4_file(&frag(
                b"big.bin",
                f2,
                LHD_SPLIT_BEFORE | LHD_SPLIT_AFTER,
            ))],
            true,
        );
        let v3 = volume(
            MHD_VOLUME,
            &[
                rar4_file(&frag(b"big.bin", f3, LHD_SPLIT_BEFORE)),
                rar4_file(&rar4_stored(b"last.txt", b"last")),
            ],
            false,
        );

        let entries = list_rar_volumes(&[&v1, &v2, &v3]).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[1].size, 200);
        assert_eq!(entries[1].fragment_count(), 3);
        assert_eq!(
            read_rar_entry_volumes(&[&v1, &v2, &v3], &entries[1]).unwrap(),
            full
        );

        let dir = std::env::temp_dir().join(format!("crabby-rar4-mv-disk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("old.rar"), &v1).unwrap();
        fs::write(dir.join("old.r00"), &v2).unwrap();
        fs::write(dir.join("old.r01"), &v3).unwrap();
        // Open from .r01: sequences back to old.rar.
        let set = load_rar_volume_set(&dir.join("old.r01")).unwrap();
        assert!(!set.is_rar5());
        assert_eq!(set.volume_names(), ["old.rar", "old.r00", "old.r01"]);
        assert_eq!(set.read_entry(1).unwrap(), full);
        let dest = dir.join("out");
        set.extract(&dest).unwrap();
        assert_eq!(fs::read(dest.join("big.bin")).unwrap(), full);

        // Missing .r00 names it.
        fs::remove_file(dir.join("old.r00")).unwrap();
        match load_rar_volume_set(&dir.join("old.rar")) {
            Err(ArchiveError::MissingVolume(name)) => assert_eq!(name, "old.r00"),
            other => panic!("expected MissingVolume, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_rar_first_volume_falls_back_to_part_naming() {
        // First volume renamed to plain name.rar, continuation
        // still name.part2.rar: the loader finds it.
        let (v1, v2, v3, full) = rar5_three_volumes();
        let dir = std::env::temp_dir().join(format!("crabby-rar-mv-plain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("set.rar"), &v1).unwrap();
        fs::write(dir.join("set.part2.rar"), &v2).unwrap();
        fs::write(dir.join("set.part3.rar"), &v3).unwrap();
        let set = load_rar_volume_set(&dir.join("set.rar")).unwrap();
        assert_eq!(
            set.volume_names(),
            ["set.rar", "set.part2.rar", "set.part3.rar"]
        );
        assert_eq!(set.read_entry(1).unwrap(), full);
        let _ = fs::remove_dir_all(&dir);

        // Single-volume plain archive loads as a one-volume set.
        let single = archive(&[file_block(&stored("a.txt", b"abc"))]);
        let dir = std::env::temp_dir().join(format!("crabby-rar-single-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("one.rar"), &single).unwrap();
        let set = load_rar_volume_set(&dir.join("one.rar")).unwrap();
        assert_eq!(set.volume_count(), 1);
        assert!(!set.is_multivolume());
        assert_eq!(set.read_entry(0).unwrap(), b"abc");
        let _ = fs::remove_dir_all(&dir);
    }

    fn mtime_of(path: &Path) -> i64 {
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        match modified.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        }
    }

    #[test]
    fn extract_restores_mtimes_and_skips_link_stamp() {
        // The fixture stamps every entry 1_700_000_000; the dir
        // must keep it after its child is written, and the link
        // entry is neither created nor stamped.
        let dir_entry = FileSpec {
            directory: true,
            ..stored("docs", b"")
        };
        let mut payload = Vec::new();
        vint(&mut payload, 1); // unix symlink
        vint(&mut payload, 0); // flags
        vint(&mut payload, 9);
        payload.extend_from_slice(b"target.tx");
        let mut link = stored("link.txt", b"");
        link.extra = extra_record(EXTRA_REDIRECTION, &payload);
        let data = archive(&[
            file_block(&dir_entry),
            file_block(&stored("docs/readme.txt", b"hello rar")),
            file_block(&link),
        ]);
        let dest = std::env::temp_dir().join(format!("crabby-rar-mtime-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let report = extract_rar_with_report(&data, &dest).unwrap();
        assert_eq!(report.written.len(), 1);
        assert_eq!(report.mtimes_restored, 2, "{:?}", report.mtime_warnings);
        assert!(report.mtime_warnings.is_empty());
        assert_eq!(mtime_of(&dest.join("docs")), 1_700_000_000);
        assert_eq!(mtime_of(&dest.join("docs/readme.txt")), 1_700_000_000);
        assert!(!dest.join("link.txt").exists());
        let _ = fs::remove_dir_all(&dest);
    }

    // ---- RAR5 compressed-stream fixtures ----
    // Spec-built encoder for the compressed format (no rar tool
    // exists in the VM): complete canonical Huffman tables
    // (306 literal/length, 64 distance, 16 low-distance, 44
    // repeat), nibble-coded bit-length alphabet, MSB-first bits,
    // block headers with the 0x5A checksum. Expected outputs are
    // constructed independently of the decoder.
    fn nc_lengths() -> Vec<u8> {
        (0..HUFF_NC).map(|i| if i < 206 { 8 } else { 9 }).collect()
    }
    fn dc_lengths() -> Vec<u8> {
        (0..HUFF_DC)
            .map(|i| {
                if i < 4 {
                    5
                } else if i < 60 {
                    6
                } else {
                    0
                }
            })
            .collect()
    }
    fn ldc_lengths() -> Vec<u8> {
        vec![4; HUFF_LDC]
    }
    fn rc_lengths() -> Vec<u8> {
        (0..HUFF_RC).map(|i| if i < 20 { 5 } else { 6 }).collect()
    }
    fn bd_lengths() -> Vec<u8> {
        let mut lengths = vec![0u8; HUFF_BC];
        // Complete code: 17 at length 2, the other six used
        // symbols (4, 5, 6, 8, 9, 18) at length 3.
        for i in [4, 5, 6, 8, 9, 18] {
            lengths[i] = 3;
        }
        lengths[17] = 2;
        lengths
    }

    #[derive(Default)]
    struct BitWriter {
        bytes: Vec<u8>,
        nbits: usize,
    }

    impl BitWriter {
        fn bits(&mut self, value: u32, n: u32) {
            for i in (0..n).rev() {
                if self.nbits % 8 == 0 {
                    self.bytes.push(0);
                }
                if (value >> i) & 1 == 1 {
                    let at = self.bytes.len() - 1;
                    self.bytes[at] |= 1 << (7 - (self.nbits % 8));
                }
                self.nbits += 1;
            }
        }

        fn code(&mut self, lengths: &[u8], symbol: usize) {
            let target = lengths[symbol];
            assert!(target > 0, "symbol {symbol} has no code");
            let mut code = 0u32;
            for len in 1..target {
                code = (code + lengths.iter().filter(|&&l| l == len).count() as u32) << 1;
            }
            code += lengths[..symbol].iter().filter(|&&l| l == target).count() as u32;
            self.bits(code, target as u32);
        }

        fn literal(&mut self, byte: u8) {
            self.code(&nc_lengths(), byte as usize);
        }

        fn tables(&mut self) {
            // Nibble-coded bit-length alphabet, 15 = escape
            // (15,0 = literal 15; 15,n = n+2 zeroes).
            let bd = bd_lengths();
            let mut i = 0;
            while i < bd.len() {
                if bd[i] == 0 {
                    let run = bd[i..].iter().take_while(|&&l| l == 0).count();
                    if run >= 3 {
                        let mut chunk = run.min(16);
                        if run - chunk == 1 || run - chunk == 2 {
                            chunk -= 3;
                        }
                        self.bits(15, 4);
                        self.bits((chunk - 2) as u32, 4);
                        i += chunk;
                        continue;
                    }
                }
                if bd[i] == 15 {
                    self.bits(15, 4);
                    self.bits(0, 4);
                } else {
                    self.bits(bd[i] as u32, 4);
                }
                i += 1;
            }
            // The 430 table lengths, run-coded through the
            // bit-length alphabet (16/17 repeat previous,
            // 18/19 zero run; bd_lengths gives 18 a code but not
            // 16/19, so repeats use 17 and short zero runs 18).
            let mut table = nc_lengths();
            table.extend(dc_lengths());
            table.extend(ldc_lengths());
            table.extend(rc_lengths());
            assert_eq!(table.len(), HUFF_TABLE_SIZE);
            let mut i = 0;
            while i < table.len() {
                let value = table[i];
                let run = table[i..].iter().take_while(|&&l| l == value).count();
                if value == 0 && run >= 3 {
                    // 18: zero run of 3 + 3 bits (this fixture's
                    // only zero run is 4 long).
                    assert!(run <= 10);
                    self.code(&bd, 18);
                    self.bits((run - 3) as u32, 3);
                    i += run;
                    continue;
                }
                self.code(&bd, value as usize);
                i += 1;
                let mut remaining = run - 1;
                while remaining > 0 {
                    if remaining < 11 {
                        // No code for 16 in this fixture: repeat
                        // the literal length instead.
                        for _ in 0..remaining {
                            self.code(&bd, value as usize);
                        }
                        remaining = 0;
                    } else {
                        let mut chunk = remaining.min(138);
                        if remaining - chunk == 1 || remaining - chunk == 2 {
                            chunk -= 9;
                        }
                        self.code(&bd, 17);
                        self.bits((chunk - 11) as u32, 7);
                        remaining -= chunk;
                    }
                }
                i += run - 1;
            }
        }

        fn filter(&mut self, start: u32, len: u32, kind: u32, channels: Option<u32>) {
            self.code(&nc_lengths(), 256);
            for value in [start, len] {
                let bytes = if value < 256 {
                    1
                } else if value < 65536 {
                    2
                } else {
                    3
                };
                self.bits(bytes - 1, 2);
                for i in 0..bytes {
                    self.bits((value >> (i * 8)) & 0xff, 8);
                }
            }
            self.bits(kind, 3);
            if let Some(channels) = channels {
                self.bits(channels - 1, 5);
            }
        }
    }

    fn compressed_block(writer: BitWriter, table_present: bool, last: bool) -> Vec<u8> {
        let size = writer.bytes.len();
        let byte_count = if size <= 0xff {
            0
        } else if size <= 0xffff {
            1
        } else {
            2
        };
        let bit_size = if writer.nbits == 0 {
            7
        } else {
            ((writer.nbits - 1) % 8) as u8
        };
        let flags =
            (table_present as u8) << 7 | (last as u8) << 6 | (byte_count as u8) << 3 | bit_size;
        let checksum = 0x5Au8 ^ flags ^ (size as u8) ^ ((size >> 8) as u8) ^ ((size >> 16) as u8);
        let mut out = vec![flags, checksum];
        out.extend_from_slice(&size.to_le_bytes()[..byte_count + 1]);
        out.extend_from_slice(&writer.bytes);
        out
    }

    fn compressed_spec<'a>(name: &'a str, packed: &'a [u8], expected: &[u8]) -> FileSpec<'a> {
        FileSpec {
            method: 3,
            unpacked_size: Some(expected.len() as u64),
            crc_override: Some(crc32(expected)),
            ..stored(name, packed)
        }
    }

    /// "abc" + match(len 9, dist 3) in a table block, then
    /// repeat-last and a repeat-distance match in a second block
    /// reusing the tables: 28 bytes of "abc" pattern.
    fn abc_packed() -> (Vec<u8>, Vec<u8>) {
        let mut first = BitWriter::default();
        first.tables();
        for byte in b"abc" {
            first.literal(*byte);
        }
        first.code(&nc_lengths(), 262 + 7); // length slot 7 => len 9
        first.code(&dc_lengths(), 2); // distance slot 2 => dist 3
        let mut second = BitWriter::default();
        second.code(&nc_lengths(), 257); // repeat last match
        second.code(&nc_lengths(), 258); // repeat distance cache[0]
        second.code(&rc_lengths(), 5); // repeat length slot 5 => len 7
        let mut packed = compressed_block(first, true, false);
        packed.extend(compressed_block(second, false, true));
        let expected: Vec<u8> = b"abc".iter().copied().cycle().take(28).collect();
        (packed, expected)
    }

    #[test]
    fn rar5_compressed_literals_matches_and_repeats() {
        let (packed, expected) = abc_packed();
        let data = archive(&[file_block(&compressed_spec("abc.txt", &packed, &expected))]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(entries[0].method, 3);
        assert!(!entries[0].is_stored());
        assert!(entries[0].is_readable());
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), expected);

        let dest = std::env::temp_dir().join(format!("crabby-rar-comp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let written = extract_rar(&data, &dest).unwrap();
        assert_eq!(written.len(), 1);
        assert_eq!(fs::read(dest.join("abc.txt")).unwrap(), expected);
        let _ = fs::remove_dir_all(&dest);

        // Split across two volumes: fragments merge, then decode.
        let half = packed.len() / 2;
        let mut a = split_spec("abc.txt", &packed[..half], &expected, FLAG_SPLIT_AFTER);
        a.method = 3;
        let mut b = split_spec("abc.txt", &packed[half..], &expected, FLAG_SPLIT_BEFORE);
        b.method = 3;
        let v1 = rar5_volume(0, &[file_block(&a)], true);
        let v2 = rar5_volume(1, &[file_block(&b)], false);
        let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
        assert!(entries[0].split && entries[0].is_readable());
        assert_eq!(
            read_rar_entry_volumes(&[&v1, &v2], &entries[0]).unwrap(),
            expected
        );
    }

    #[test]
    fn rar5_compressed_large_distances_and_low_bits() {
        let pattern: Vec<u8> = (0..260).map(|i| ((i * 7 + 3) % 256) as u8).collect();
        let mut writer = BitWriter::default();
        writer.tables();
        for &byte in &pattern {
            writer.literal(byte);
        }
        // Match len 9 (+1 because dist > 0x100) at dist 260:
        // distance slot 16 (dbits 7, base 257), extra 3 split as
        // 3 raw high bits (0) then low-distance symbol 3.
        writer.code(&nc_lengths(), 262 + 7);
        writer.code(&dc_lengths(), 16);
        writer.bits(0, 3);
        writer.code(&ldc_lengths(), 3);
        // Match len 5 at dist 10: slot 6 (dbits 2, base 9), extra 1.
        writer.code(&nc_lengths(), 262 + 3);
        writer.code(&dc_lengths(), 6);
        writer.bits(1, 2);
        let packed = compressed_block(writer, true, true);
        let mut expected = pattern.clone();
        expected.extend_from_slice(&pattern[..10]);
        expected.extend_from_slice(&pattern[..5]);
        let data = archive(&[file_block(&compressed_spec("big.bin", &packed, &expected))]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), expected);
    }

    #[test]
    fn rar5_compressed_filters_delta_e8_arm() {
        // Delta (2 channels) over "hello world!", then an E8 call
        // and an ARM BL word; filters declared up front, matches
        // would read the unfiltered bytes.
        let desired = b"hello world!";
        let mut raw_delta = Vec::new();
        for channel in 0..2 {
            let mut prev = 0u8;
            let mut at = channel;
            while at < desired.len() {
                raw_delta.push(prev.wrapping_sub(desired[at]));
                prev = desired[at];
                at += 2;
            }
        }
        let raw_e8 = [0xE8u8, 0x10, 0, 0, 0, 0x90, 0x90, 0x90];
        let raw_arm = [0x10u8, 0, 0, 0xEB, 0x78, 0x56, 0x34, 0x12];
        let mut writer = BitWriter::default();
        writer.tables();
        writer.filter(0, 12, 0, Some(2));
        writer.filter(12, 8, 1, None);
        writer.filter(20, 8, 3, None);
        for &byte in raw_delta.iter().chain(&raw_e8).chain(&raw_arm) {
            writer.literal(byte);
        }
        let packed = compressed_block(writer, true, true);
        let mut expected = desired.to_vec();
        // E8 at output 12: addr 0x10 - (1 + 12) = 3.
        expected.extend_from_slice(&[0xE8, 3, 0, 0, 0, 0x90, 0x90, 0x90]);
        // ARM at output 20: offset 0x10 - 20/4 = 0x0B.
        expected.extend_from_slice(&[0x0B, 0, 0, 0xEB, 0x78, 0x56, 0x34, 0x12]);
        let data = archive(&[file_block(&compressed_spec("filt.bin", &packed, &expected))]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), expected);
    }

    #[test]
    fn rar5_compressed_empty_unknown_size_and_honest_limits() {
        // Empty compressed entry: one empty last block.
        let packed = compressed_block(BitWriter::default(), false, true);
        let data = archive(&[file_block(&compressed_spec("empty.txt", &packed, b""))]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), b"");

        // Unknown unpacked size: decode to the stream's end.
        let (packed, expected) = abc_packed();
        let mut spec = compressed_spec("abc.txt", &packed, &expected);
        spec.unknown_size = true;
        spec.unpacked_size = None;
        let data = archive(&[file_block(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), expected);

        // Solid and RAR 7.0 (algorithm version 1) stay Unsupported
        // even with a decodable stream, and say so in is_readable.
        for extra in [0x40u64, 1] {
            let mut spec = compressed_spec("abc.txt", &packed, &expected);
            spec.compression_extra = extra;
            let data = archive(&[file_block(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert!(!entries[0].is_readable());
            assert!(matches!(
                read_rar_entry(&data, &entries[0]),
                Err(ArchiveError::Unsupported(_))
            ));
        }

        // Wrong data CRC over correctly decoded bytes.
        let mut spec = compressed_spec("abc.txt", &packed, &expected);
        spec.crc_override = Some(crc32(b"other"));
        let data = archive(&[file_block(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::CrcMismatch { .. })
        ));

        // Corrupt block checksum and a truncated stream are
        // Invalid, never silently mis-decoded.
        let mut bad = packed.clone();
        bad[1] ^= 0xff;
        let data = archive(&[file_block(&compressed_spec("abc.txt", &bad, &expected))]);
        let entries = list_rar(&data).unwrap();
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Invalid(_))
        ));
        let short = &packed[..packed.len() - 3];
        let data = archive(&[file_block(&compressed_spec("abc.txt", short, &expected))]);
        let entries = list_rar(&data).unwrap();
        assert!(read_rar_entry(&data, &entries[0]).is_err());
    }

    // ---- honest-refusal depth (solid / PPMd / VM / unknown
    // compression features) ----
    // All fixtures below are synthetic: hand-built headers over
    // the spec-crafted streams above, plus a hand-built minimal
    // RAR4 LZ block. No WinRAR/rar-produced archive is claimed.
    fn assert_unsupported<T: std::fmt::Debug>(result: Result<T>, needle: &str) {
        match result {
            Err(ArchiveError::Unsupported(message)) => {
                assert!(
                    message.contains(needle),
                    "message {message:?} should name {needle:?}"
                );
            }
            other => panic!("expected Unsupported naming {needle:?}, got {other:?}"),
        }
    }

    fn assert_extract_writes_nothing(data: &[u8], tag: &str, needle: &str) {
        let dest =
            std::env::temp_dir().join(format!("crabby-rar-refuse-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert_unsupported(extract_rar(data, &dest), needle);
        assert!(!dest.exists(), "refused extract must write nothing");
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn rar5_header_refusals_are_named_up_front() {
        // A decodable stream under each header feature: refusal
        // must come from the header, before any decoding.
        let (packed, expected) = abc_packed();
        let cases: [(u64, u64, &str); 6] = [
            (3, 0x40, "rar5 solid compressed entry"),
            (3, 1, "rar 7.0 compression algorithm version 1"),
            (3, 2, "rar unknown compression algorithm version"),
            (6, 0, "rar5 unknown compression method"),
            (7, 0, "rar5 unknown compression method"),
            (3, 1 << 14, "rar5 reserved compression-information flags"),
        ];
        for (index, (method, extra, needle)) in cases.into_iter().enumerate() {
            let mut spec = compressed_spec("abc.txt", &packed, &expected);
            spec.method = method;
            spec.compression_extra = extra;
            let data = archive(&[file_block(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert_eq!(entries.len(), 1, "case {index} still lists");
            assert!(!entries[0].is_readable(), "case {index}");
            assert!(
                entries[0]
                    .unsupported_reason()
                    .is_some_and(|r| r.contains(needle)),
                "case {index}: {:?}",
                entries[0].unsupported_reason()
            );
            assert_unsupported(read_rar_entry(&data, &entries[0]), needle);
            assert_extract_writes_nothing(&data, &format!("rar5-{index}"), needle);
        }
        // Stored data at an unrecognized algorithm version also
        // refuses: the header semantics themselves are unknown.
        for (extra, needle) in [
            (1u64, "rar 7.0 compression algorithm version 1"),
            (9, "rar unknown compression algorithm version"),
        ] {
            let mut spec = stored("plain.txt", b"plain");
            spec.compression_extra = extra;
            let data = archive(&[file_block(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert!(!entries[0].is_stored() && !entries[0].is_readable());
            assert_unsupported(read_rar_entry(&data, &entries[0]), needle);
        }
        // A good entry before a refused one: extract pre-checks,
        // so the good file is not written either.
        let mut bad = compressed_spec("abc.txt", &packed, &expected);
        bad.method = 6;
        let data = archive(&[file_block(&stored("good.txt", b"good")), file_block(&bad)]);
        assert_extract_writes_nothing(&data, "rar5-good-first", "unknown compression method");
    }

    #[test]
    fn archive_level_solid_marks_later_entries() {
        let (packed, expected) = abc_packed();
        let solid_archive = |blocks: &[Vec<u8>]| {
            let mut out = RAR5_SIGNATURE.to_vec();
            out.extend_from_slice(&block(HEADER_MAIN, 0, &[0x04], &[], &[])); // solid
            for b in blocks {
                out.extend_from_slice(b);
            }
            out.extend_from_slice(&end_header());
            out
        };
        // First compressed entry is self-contained and reads;
        // the second is solid by archive declaration alone (its
        // per-file flag is clear) and refuses by name.
        let data = solid_archive(&[
            file_block(&compressed_spec("one.txt", &packed, &expected)),
            file_block(&compressed_spec("two.txt", &packed, &expected)),
        ]);
        let entries = list_rar(&data).unwrap();
        assert!(!entries[0].solid && entries[0].is_readable());
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), expected);
        assert!(entries[1].solid && !entries[1].is_readable());
        assert_unsupported(read_rar_entry(&data, &entries[1]), "rar5 solid");
        // A leading directory contributes no dictionary, so the
        // first data entry after it still reads.
        let dir = FileSpec {
            directory: true,
            ..stored("docs", b"")
        };
        let data = solid_archive(&[
            file_block(&dir),
            file_block(&compressed_spec("one.txt", &packed, &expected)),
        ]);
        let entries = list_rar(&data).unwrap();
        assert!(entries[1].is_readable());
        assert_eq!(read_rar_entry(&data, &entries[1]).unwrap(), expected);
        // A stored first entry does feed the dictionary: the
        // compressed entry after it is solid.
        let data = solid_archive(&[
            file_block(&stored("seed.txt", b"seed")),
            file_block(&compressed_spec("two.txt", &packed, &expected)),
        ]);
        let entries = list_rar(&data).unwrap();
        assert!(entries[0].is_readable());
        assert!(entries[1].solid);
        assert_unsupported(read_rar_entry(&data, &entries[1]), "rar5 solid");

        // RAR4 MHD_SOLID behaves the same.
        let packed4 = hex_bytes(RAR4_LZ_PACKED_1);
        let mut out = RAR4_SIGNATURE.to_vec();
        out.extend_from_slice(&rar4_main(MHD_SOLID));
        out.extend_from_slice(&rar4_file(&rar4_stored(b"seed.txt", b"seed")));
        out.extend_from_slice(&rar4_file(&rar4_compressed_spec(
            b"two.txt",
            &packed4,
            RAR4_LZ_PLAIN_1,
        )));
        out.extend_from_slice(&rar4_end());
        let entries = list_rar(&out).unwrap();
        assert!(entries[0].is_readable());
        assert!(entries[1].solid && !entries[1].is_readable());
        assert_unsupported(read_rar_entry(&out, &entries[1]), "rar4 solid");
    }

    #[test]
    fn rar4_header_refusals_are_named_up_front() {
        let packed = hex_bytes(RAR4_LZ_PACKED_1);
        for (version, needle) in [
            (15u8, "unpack version 15 (RAR 1.5)"),
            (20, "unpack version 20 (RAR 2.0)"),
            (26, "unpack version 26 (RAR 2.6)"),
        ] {
            let mut spec = rar4_compressed_spec(b"packed.txt", &packed, RAR4_LZ_PLAIN_1);
            spec.unp_ver = version;
            let data = rar4_archive(&[rar4_file(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert!(!entries[0].is_readable());
            assert!(entries[0]
                .unsupported_reason()
                .is_some_and(|r| r.contains(needle)));
            assert_unsupported(read_rar_entry(&data, &entries[0]), needle);
            // Stored entries at the same old version still read:
            // stored bytes need no dictionary or algorithm.
            let mut spec = rar4_stored(b"plain.txt", b"plain");
            spec.unp_ver = version;
            let data = rar4_archive(&[rar4_file(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert!(entries[0].is_stored() && entries[0].is_readable());
            assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), b"plain");
        }
        // Unknown unpack version refuses compressed and stored.
        for (method, version) in [(0x33u8, 30u8), (0x30, 99)] {
            let mut spec = rar4_stored(b"odd.txt", b"odd");
            spec.method = method;
            spec.unp_ver = version;
            let data = rar4_archive(&[rar4_file(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert!(!entries[0].is_readable());
            assert_unsupported(
                read_rar_entry(&data, &entries[0]),
                "rar4 unknown unpack version",
            );
        }
        // Unknown method bytes list (the rest of the archive
        // lists too) and refuse by name, byte preserved.
        for byte in [0x36u8, 0x2f, 0x00] {
            let mut spec = rar4_stored(b"odd.txt", b"odd");
            spec.method = byte;
            let data = rar4_archive(&[
                rar4_file(&rar4_stored(b"good.txt", b"good")),
                rar4_file(&spec),
            ]);
            let entries = list_rar(&data).unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[1].method, 0xff);
            assert_eq!(entries[1].method_byte, Some(byte));
            assert!(!entries[1].is_readable() && !entries[1].is_stored());
            assert_unsupported(
                read_rar_entry(&data, &entries[1]),
                "rar4 unknown compression method byte",
            );
            assert_extract_writes_nothing(
                &data,
                &format!("rar4-method-{byte:02x}"),
                "unknown compression method byte",
            );
        }
        // Solid RAR4 names the generation.
        let mut spec = rar4_compressed_spec(b"packed.txt", &packed, RAR4_LZ_PLAIN_1);
        spec.flags = LHD_SOLID;
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_unsupported(
            read_rar_entry(&data, &entries[0]),
            "rar4 solid compressed entry",
        );
    }

    /// Hand-built minimal RAR4 version-29 LZ block: incomplete
    /// Huffman table with only 'a' (code 00), end-of-block 256
    /// (01) and VM-filter 257 (10) at length 2, delta-coded
    /// through a two-symbol pre-code. `tail` appends raw bits
    /// after the table; the caller adds commands.
    fn rar4_minimal_lz_block() -> BitWriter {
        let mut writer = BitWriter::default();
        writer.bits(0, 1); // LZ block, not PPMd
        writer.bits(0, 1); // fresh table
                           // Pre-code lengths: symbol 0 and 2 at length 1, rest 0
                           // (nibbles 1, 0, 1, then a 17-zero escape run).
        for nibble in [1u32, 0, 1, 15, 15] {
            writer.bits(nibble, 4);
        }
        // 404 delta lengths: pre-code symbol 2 (bit 1) for the
        // three used main symbols, symbol 0 (bit 0) elsewhere.
        for i in 0..RAR4_TABLE_SIZE {
            writer.bits(u32::from([97, 256, 257].contains(&i)), 1);
        }
        writer
    }

    #[test]
    fn rar4_ppmd_and_vm_refusals_no_partial_output() {
        // PPMd as a later block, after an LZ block produced a
        // byte and declared a fresh table block follows.
        let mut writer = rar4_minimal_lz_block();
        writer.bits(0b00, 2); // literal 'a'
        writer.bits(0b01, 2); // end of block
        writer.bits(1, 1); // a fresh block follows
        while writer.nbits % 8 != 0 {
            writer.bits(0, 1); // byte-align
        }
        writer.bits(0x80, 8); // PPMd block flag byte
        let spec = rar4_compressed_spec(b"packed.txt", &writer.bytes, b"ab");
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_unsupported(
            read_rar_entry(&data, &entries[0]),
            "rar4 PPMd compressed block",
        );

        // VM-filter command after a literal: refused by name,
        // the literal is never returned as partial output.
        let mut writer = rar4_minimal_lz_block();
        writer.bits(0b00, 2); // literal 'a'
        writer.bits(0b10, 2); // VM filter command
        let spec = rar4_compressed_spec(b"packed.txt", &writer.bytes, b"ab");
        let data = rar4_archive(&[
            rar4_file(&rar4_stored(b"good.txt", b"good")),
            rar4_file(&spec),
        ]);
        let entries = list_rar(&data).unwrap();
        assert_unsupported(read_rar_entry(&data, &entries[1]), "rar4 VM filter");
        assert_extract_writes_nothing(&data, "rar4-vm", "rar4 VM filter");

        // PPMd-flagged empty entry refuses; an LZ-marked empty
        // entry is accepted as empty.
        let spec = rar4_compressed_spec(b"empty.txt", &[0x80], b"");
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_unsupported(read_rar_entry(&data, &entries[0]), "rar4 PPMd");
        let spec = rar4_compressed_spec(b"empty.txt", &[0x00], b"");
        let data = rar4_archive(&[rar4_file(&spec)]);
        let entries = list_rar(&data).unwrap();
        assert_eq!(read_rar_entry(&data, &entries[0]).unwrap(), b"");
    }

    #[test]
    fn rar5_stream_refusals_are_named() {
        // Unknown output filter types (kinds 4-7) refuse as
        // Unsupported, distinct from a corrupt filter length.
        for kind in [4u32, 7] {
            let mut writer = BitWriter::default();
            writer.tables();
            writer.filter(0, 8, kind, None);
            for byte in b"abcdefgh" {
                writer.literal(*byte);
            }
            let packed = compressed_block(writer, true, true);
            let data = archive(&[file_block(&compressed_spec("f.bin", &packed, b"abcdefgh"))]);
            let entries = list_rar(&data).unwrap();
            assert_unsupported(
                read_rar_entry(&data, &entries[0]),
                "rar5 unknown output filter type",
            );
        }
        let mut writer = BitWriter::default();
        writer.tables();
        writer.filter(0, 3, 1, None); // E8 but length below minimum
        for byte in b"abcdefgh" {
            writer.literal(*byte);
        }
        let packed = compressed_block(writer, true, true);
        let data = archive(&[file_block(&compressed_spec("f.bin", &packed, b"abcdefgh"))]);
        let entries = list_rar(&data).unwrap();
        assert!(matches!(
            read_rar_entry(&data, &entries[0]),
            Err(ArchiveError::Invalid(_))
        ));

        // Reserved compressed-block header size refuses by name.
        let packed = vec![0x40 | (3 << 3) | 7, 0, 1, 0, 0, 0];
        let data = archive(&[file_block(&compressed_spec("x.bin", &packed, b"x"))]);
        let entries = list_rar(&data).unwrap();
        assert_unsupported(
            read_rar_entry(&data, &entries[0]),
            "rar5 reserved compressed block header size",
        );
    }

    #[test]
    fn solid_split_entries_refuse_by_feature_not_split() {
        // A lone solid fragment names solid (it would refuse in
        // the complete set too), and the merged split entry
        // refuses the same way through the volume reader.
        let (packed, expected) = abc_packed();
        let half = packed.len() / 2;
        let mut a = split_spec("abc.txt", &packed[..half], &expected, FLAG_SPLIT_AFTER);
        a.method = 3;
        a.compression_extra = 0x40;
        let mut b = split_spec("abc.txt", &packed[half..], &expected, FLAG_SPLIT_BEFORE);
        b.method = 3;
        b.compression_extra = 0x40;
        let v1 = rar5_volume(0, &[file_block(&a)], true);
        let entries = list_rar(&v1).unwrap();
        assert_unsupported(read_rar_entry(&v1, &entries[0]), "rar5 solid");
        let v2 = rar5_volume(1, &[file_block(&b)], false);
        let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
        assert!(entries[0].split && entries[0].solid && !entries[0].is_readable());
        assert_unsupported(
            read_rar_entry_volumes(&[&v1, &v2], &entries[0]),
            "rar5 solid",
        );
        let dest = std::env::temp_dir().join(format!(
            "crabby-rar-refuse-solid-split-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dest);
        assert_unsupported(extract_rar_volumes(&[&v1, &v2], &dest), "rar5 solid");
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&dest);
    }

    // ---- split-volume compressed / encrypted depth ----
    // Fixtures are synthetic (spec-shaped headers over the
    // spec-crafted compressed streams above; encrypted entries
    // carry placeholder ciphertext). No WinRAR/rar-produced
    // archive is claimed.

    #[test]
    fn split_compressed_every_cut_point_both_generations() {
        // RAR5: the volume boundary may fall at any byte of the
        // packed stream, including empty first/last fragments;
        // fragments reassemble before decoding.
        let (packed, expected) = abc_packed();
        for cut in 0..=packed.len() {
            let mut a = split_spec("abc.txt", &packed[..cut], &expected, FLAG_SPLIT_AFTER);
            a.method = 3;
            let mut b = split_spec("abc.txt", &packed[cut..], &expected, FLAG_SPLIT_BEFORE);
            b.method = 3;
            let v1 = rar5_volume(0, &[file_block(&a)], true);
            let v2 = rar5_volume(1, &[file_block(&b)], false);
            let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
            assert_eq!(entries.len(), 1, "rar5 cut {cut}");
            assert!(
                entries[0].split && entries[0].is_readable(),
                "rar5 cut {cut}"
            );
            assert_eq!(entries[0].fragment_count(), 2, "rar5 cut {cut}");
            assert_eq!(
                read_rar_entry_volumes(&[&v1, &v2], &entries[0]).unwrap(),
                expected,
                "rar5 cut {cut}"
            );
        }
        // Three volumes, 1-byte outer fragments, through extract.
        let mut a = split_spec("abc.txt", &packed[..1], &expected, FLAG_SPLIT_AFTER);
        a.method = 3;
        let mut b = split_spec(
            "abc.txt",
            &packed[1..packed.len() - 1],
            &expected,
            FLAG_SPLIT_BEFORE | FLAG_SPLIT_AFTER,
        );
        b.method = 3;
        let mut c = split_spec(
            "abc.txt",
            &packed[packed.len() - 1..],
            &expected,
            FLAG_SPLIT_BEFORE,
        );
        c.method = 3;
        let v1 = rar5_volume(0, &[file_block(&a)], true);
        let v2 = rar5_volume(1, &[file_block(&b)], true);
        let v3 = rar5_volume(2, &[file_block(&c)], false);
        let dest = std::env::temp_dir().join(format!("crabby-rar-split5-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let written = extract_rar_volumes(&[&v1, &v2, &v3], &dest).unwrap();
        assert_eq!(written.len(), 1);
        assert_eq!(fs::read(dest.join("abc.txt")).unwrap(), expected);
        let _ = fs::remove_dir_all(&dest);

        // RAR4 version-29: same every-cut-point sweep, with
        // proper volume main/end headers (MHD_VOLUME,
        // EARC_NEXT_VOLUME).
        let packed4 = hex_bytes(RAR4_LZ_PACKED_1);
        let rar4_volume = |blocks: &[Vec<u8>], more: bool| {
            let mut out = RAR4_SIGNATURE.to_vec();
            out.extend_from_slice(&rar4_main(MHD_VOLUME));
            for block in blocks {
                out.extend_from_slice(block);
            }
            out.extend_from_slice(&rar4_block(
                HEAD3_ENDARC,
                if more { EARC_NEXT_VOLUME } else { 0 },
                &[],
                &[],
            ));
            out
        };
        let frag4 = |part: &[u8], flags: u16| {
            let mut spec = rar4_compressed_spec(b"packed.txt", part, RAR4_LZ_PLAIN_1);
            spec.flags = flags;
            rar4_file(&spec)
        };
        for cut in 0..=packed4.len() {
            let v1 = rar4_volume(&[frag4(&packed4[..cut], LHD_SPLIT_AFTER)], true);
            let v2 = rar4_volume(&[frag4(&packed4[cut..], LHD_SPLIT_BEFORE)], false);
            let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
            assert_eq!(entries.len(), 1, "rar4 cut {cut}");
            assert!(
                entries[0].split && entries[0].is_readable(),
                "rar4 cut {cut}"
            );
            assert_eq!(
                read_rar_entry_volumes(&[&v1, &v2], &entries[0]).unwrap(),
                RAR4_LZ_PLAIN_1,
                "rar4 cut {cut}"
            );
        }
        // Three RAR4 volumes through extract.
        let v1 = rar4_volume(&[frag4(&packed4[..1], LHD_SPLIT_AFTER)], true);
        let v2 = rar4_volume(
            &[frag4(
                &packed4[1..packed4.len() - 1],
                LHD_SPLIT_BEFORE | LHD_SPLIT_AFTER,
            )],
            true,
        );
        let v3 = rar4_volume(
            &[frag4(&packed4[packed4.len() - 1..], LHD_SPLIT_BEFORE)],
            false,
        );
        let dest = std::env::temp_dir().join(format!("crabby-rar-split4-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        let written = extract_rar_volumes(&[&v1, &v2, &v3], &dest).unwrap();
        assert_eq!(written.len(), 1);
        assert_eq!(fs::read(dest.join("packed.txt")).unwrap(), RAR4_LZ_PLAIN_1);
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn split_encrypted_refusals_are_distinct() {
        let full = b"0123456789abcdef";
        // RAR5 encrypted split entries, stored and compressed:
        // list merged, refuse by the exact combination, extract
        // writes nothing. Placeholder ciphertext is never
        // returned as plaintext.
        for (method, needle) in [
            (0u64, "rar5 encrypted split-volume stored entry"),
            (3, "rar5 encrypted split-volume compressed entry"),
        ] {
            let mut a = split_spec("secret.bin", &full[..8], full, FLAG_SPLIT_AFTER);
            a.method = method;
            a.extra = extra_record(EXTRA_ENCRYPTION, &encryption_payload(0));
            let mut b = split_spec("secret.bin", &full[8..], full, FLAG_SPLIT_BEFORE);
            b.method = method;
            b.extra = extra_record(EXTRA_ENCRYPTION, &encryption_payload(0));
            let v1 = rar5_volume(0, &[file_block(&a)], true);
            let v2 = rar5_volume(1, &[file_block(&b)], false);
            let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
            assert_eq!(entries.len(), 1);
            assert!(entries[0].encrypted && entries[0].split && !entries[0].is_readable());
            assert_eq!(entries[0].fragment_count(), 2);
            assert!(
                entries[0]
                    .unsupported_reason()
                    .is_some_and(|r| r.contains(needle)),
                "{:?}",
                entries[0].unsupported_reason()
            );
            assert_unsupported(read_rar_entry_volumes(&[&v1, &v2], &entries[0]), needle);
            let dest = std::env::temp_dir().join(format!(
                "crabby-rar-enc-split5-{method}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dest);
            assert_unsupported(extract_rar_volumes(&[&v1, &v2], &dest), needle);
            assert!(!dest.exists(), "refused extract must write nothing");
            // A lone first fragment names encryption, not a
            // missing volume: the complete set would refuse too.
            let lone = list_rar(&v1).unwrap();
            assert_unsupported(read_rar_entry(&v1, &lone[0]), needle);
        }
        // Unsplit RAR5 encrypted entries name the unsplit form.
        for (method, needle) in [
            (0u64, "rar5 encrypted stored entry"),
            (3, "rar5 encrypted compressed entry"),
        ] {
            let mut spec = stored("secret.bin", full);
            spec.method = method;
            spec.extra = extra_record(EXTRA_ENCRYPTION, &encryption_payload(0));
            let data = archive(&[file_block(&spec)]);
            let entries = list_rar(&data).unwrap();
            assert!(entries[0].encrypted && !entries[0].split);
            assert_unsupported(read_rar_entry(&data, &entries[0]), needle);
        }

        // RAR4 encrypted split entries, stored and compressed,
        // with salt repeated in each fragment header.
        let rar4_volume = |blocks: &[Vec<u8>], more: bool| {
            let mut out = RAR4_SIGNATURE.to_vec();
            out.extend_from_slice(&rar4_main(MHD_VOLUME));
            for block in blocks {
                out.extend_from_slice(block);
            }
            out.extend_from_slice(&rar4_block(
                HEAD3_ENDARC,
                if more { EARC_NEXT_VOLUME } else { 0 },
                &[],
                &[],
            ));
            out
        };
        for (method, needle) in [
            (0x30u8, "rar4 encrypted split-volume stored entry"),
            (0x33, "rar4 encrypted split-volume compressed entry"),
        ] {
            let frag = |part: &'static [u8], flags: u16| {
                let mut spec = rar4_stored(b"secret.bin", part);
                spec.method = method;
                spec.flags = flags | LHD_PASSWORD;
                spec.salt = true;
                spec.unp_size = Some(full.len() as u64);
                spec.crc_override = Some(crc32(full));
                rar4_file(&spec)
            };
            let v1 = rar4_volume(&[frag(b"01234567", LHD_SPLIT_AFTER)], true);
            let v2 = rar4_volume(&[frag(b"89abcdef", LHD_SPLIT_BEFORE)], false);
            let entries = list_rar_volumes(&[&v1, &v2]).unwrap();
            assert_eq!(entries.len(), 1);
            assert!(entries[0].encrypted && entries[0].split && !entries[0].is_readable());
            assert!(
                entries[0]
                    .unsupported_reason()
                    .is_some_and(|r| r.contains(needle)),
                "{:?}",
                entries[0].unsupported_reason()
            );
            assert_unsupported(read_rar_entry_volumes(&[&v1, &v2], &entries[0]), needle);
            let dest = std::env::temp_dir().join(format!(
                "crabby-rar-enc-split4-{method}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dest);
            assert_unsupported(extract_rar_volumes(&[&v1, &v2], &dest), needle);
            assert!(!dest.exists(), "refused extract must write nothing");
            let lone = list_rar(&v1).unwrap();
            assert_unsupported(read_rar_entry(&v1, &lone[0]), needle);
        }
    }

    #[test]
    fn header_encrypted_and_fragment_mismatch_refusals() {
        let full = b"0123456789abcdef";
        // RAR5 header-encrypted volume: plain message alone,
        // split-volume message when a set is supplied, whichever
        // position the encrypted volume occupies.
        let mut enc5 = RAR5_SIGNATURE.to_vec();
        enc5.extend_from_slice(&block(HEADER_ENCRYPTION, 0, &[0, 0, 15], &[0u8; 16], &[]));
        assert_unsupported(list_rar(&enc5), "rar5 encrypted headers (");
        let plain_v2 = rar5_volume(1, &[file_block(&stored("a.txt", b"a"))], false);
        assert_unsupported(
            list_rar_volumes(&[&enc5, &plain_v2]),
            "rar5 encrypted headers in a split-volume set",
        );
        let split_v1 = rar5_volume(
            0,
            &[file_block(&split_spec(
                "big.bin",
                &full[..8],
                full,
                FLAG_SPLIT_AFTER,
            ))],
            true,
        );
        assert_unsupported(
            list_rar_volumes(&[&split_v1, &enc5]),
            "rar5 encrypted headers in a split-volume set",
        );
        let dest = std::env::temp_dir().join(format!("crabby-rar-hdrenc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest);
        assert_unsupported(
            extract_rar_volumes(&[&split_v1, &enc5], &dest),
            "rar5 encrypted headers in a split-volume set",
        );
        assert!(!dest.exists());

        // RAR4 header-encrypted volume (MHD_PASSWORD), same
        // distinction.
        let mut enc4 = RAR4_SIGNATURE.to_vec();
        enc4.extend_from_slice(&rar4_main(MHD_VOLUME | MHD_PASSWORD));
        enc4.extend_from_slice(&rar4_end());
        assert_unsupported(list_rar(&enc4), "rar4 encrypted headers (");
        let mut plain4_v1 = RAR4_SIGNATURE.to_vec();
        plain4_v1.extend_from_slice(&rar4_main(MHD_VOLUME));
        let mut frag = rar4_stored(b"big.bin", b"01234567");
        frag.flags = LHD_SPLIT_AFTER;
        frag.unp_size = Some(full.len() as u64);
        frag.crc_override = Some(crc32(full));
        plain4_v1.extend_from_slice(&rar4_file(&frag));
        plain4_v1.extend_from_slice(&rar4_block(HEAD3_ENDARC, EARC_NEXT_VOLUME, &[], &[]));
        assert_unsupported(
            list_rar_volumes(&[&plain4_v1, &enc4]),
            "rar4 encrypted headers in a split-volume set",
        );

        // On disk: part naming proves the set before parsing,
        // so a header-encrypted first volume reports the
        // split-volume form, not a missing volume.
        let dir =
            std::env::temp_dir().join(format!("crabby-rar-hdrenc-disk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("set.part1.rar"), &enc5).unwrap();
        fs::write(dir.join("set.part2.rar"), &plain_v2).unwrap();
        assert_unsupported(
            load_rar_volume_set(&dir.join("set.part1.rar")),
            "rar5 encrypted headers in a split-volume set",
        );
        let _ = fs::remove_dir_all(&dir);

        // Malformed RAR5 encryption records are corrupt, not
        // listed as merely encrypted: too short for salt/IV,
        // and password-check flag set without the check value.
        let mut spec = stored("secret.bin", full);
        spec.extra = extra_record(EXTRA_ENCRYPTION, &[0u8; 24]);
        assert!(matches!(
            list_rar(&archive(&[file_block(&spec)])),
            Err(ArchiveError::Invalid("rar5 encryption record truncated"))
        ));
        let mut payload = vec![0u8, 1, 15]; // version, check-present, KDF
        payload.extend_from_slice(&[0u8; 32]); // salt + IV, no check value
        let mut spec = stored("secret.bin", full);
        spec.extra = extra_record(EXTRA_ENCRYPTION, &payload);
        assert!(matches!(
            list_rar(&archive(&[file_block(&spec)])),
            Err(ArchiveError::Invalid("rar5 encryption record truncated"))
        ));

        // Fragments whose repeated encryption parameters differ
        // do not merge: RAR5 record salt, then RAR4 salt.
        let mut a = split_spec("secret.bin", &full[..8], full, FLAG_SPLIT_AFTER);
        a.extra = extra_record(EXTRA_ENCRYPTION, &encryption_payload(0));
        let mut b = split_spec("secret.bin", &full[8..], full, FLAG_SPLIT_BEFORE);
        b.extra = extra_record(EXTRA_ENCRYPTION, &encryption_payload(1));
        let v1 = rar5_volume(0, &[file_block(&a)], true);
        let v2 = rar5_volume(1, &[file_block(&b)], false);
        assert!(matches!(
            list_rar_volumes(&[&v1, &v2]),
            Err(ArchiveError::Invalid(
                "rar split continuation does not match the entry it continues"
            ))
        ));
        let rar4_volume = |blocks: &[Vec<u8>], more: bool| {
            let mut out = RAR4_SIGNATURE.to_vec();
            out.extend_from_slice(&rar4_main(MHD_VOLUME));
            for block in blocks {
                out.extend_from_slice(block);
            }
            out.extend_from_slice(&rar4_block(
                HEAD3_ENDARC,
                if more { EARC_NEXT_VOLUME } else { 0 },
                &[],
                &[],
            ));
            out
        };
        let frag = |part: &'static [u8], flags: u16, salt_byte: u8| {
            let mut spec = rar4_stored(b"secret.bin", part);
            spec.flags = flags | LHD_PASSWORD;
            spec.salt = true;
            spec.salt_byte = salt_byte;
            spec.unp_size = Some(full.len() as u64);
            spec.crc_override = Some(crc32(full));
            rar4_file(&spec)
        };
        let v1 = rar4_volume(&[frag(b"01234567", LHD_SPLIT_AFTER, 0xab)], true);
        let v2 = rar4_volume(&[frag(b"89abcdef", LHD_SPLIT_BEFORE, 0xcd)], false);
        assert!(matches!(
            list_rar_volumes(&[&v1, &v2]),
            Err(ArchiveError::Invalid(
                "rar split continuation does not match the entry it continues"
            ))
        ));

        // Continuation header drift beyond encryption also
        // refuses to merge: different unknown RAR4 method bytes
        // (both normalize to 0xFF), and RAR5 unknown-size flag
        // present on only one fragment.
        let frag = |part: &'static [u8], flags: u16, method: u8| {
            let mut spec = rar4_stored(b"odd.bin", part);
            spec.method = method;
            spec.flags = flags;
            spec.unp_size = Some(full.len() as u64);
            spec.crc_override = Some(crc32(full));
            rar4_file(&spec)
        };
        let v1 = rar4_volume(&[frag(b"01234567", LHD_SPLIT_AFTER, 0x36)], true);
        let v2 = rar4_volume(&[frag(b"89abcdef", LHD_SPLIT_BEFORE, 0x37)], false);
        assert!(matches!(
            list_rar_volumes(&[&v1, &v2]),
            Err(ArchiveError::Invalid(
                "rar split continuation does not match the entry it continues"
            ))
        ));
        let mut a = split_spec("big.bin", &full[..8], full, FLAG_SPLIT_AFTER);
        a.unknown_size = true;
        let b = split_spec("big.bin", &full[8..], full, FLAG_SPLIT_BEFORE);
        let v1 = rar5_volume(0, &[file_block(&a)], true);
        let v2 = rar5_volume(1, &[file_block(&b)], false);
        assert!(matches!(
            list_rar_volumes(&[&v1, &v2]),
            Err(ArchiveError::Invalid(
                "rar split continuation does not match the entry it continues"
            ))
        ));
    }
}

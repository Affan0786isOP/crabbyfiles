//! RAR5 archive reader (stored entries), std only.
//!
//! Implemented from RARLAB's published RAR 5.0 header layout: 8-byte
//! signature, then a chain of blocks. Each block is a header (CRC-32,
//! vint header size/type/flags, optional extra-area and data-area sizes,
//! type-specific fields, optional extra records) followed by its data
//! area. File/service headers carry file flags, unpacked size,
//! attributes, optional mtime/data-CRC32, compression information
//! (algorithm version, solid flag, method, dictionary size), host OS
//! and a UTF-8 name; extra records can add encryption settings, a
//! BLAKE2sp hash, high-precision times, link redirection and more.
//!
//! Honest limits: the RAR compression algorithm itself is not
//! published (the UnRAR source is the only public description, and it
//! is license-restricted), so only **stored** entries (method 0) can
//! be read or extracted. Compressed entries still list with full
//! metadata; reading one returns [`ArchiveError::Unsupported`].
//! Encrypted headers/files, multi-volume (split) entries and the
//! older RAR 1.5-4.x format are likewise `Unsupported`, never
//! silently mis-decoded. Symlink/hardlink entries (redirection extra
//! record) are listed but never created on disk, mirroring the TAR
//! reader. There is no RAR writer (the format is proprietary).

use crate::archive::{
    crc32, create_contained_dir, prepare_dest, safe_join, write_contained_file, ArchiveError,
    ExtractionBudget, Result,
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
    /// Compression method: 0 = stored, 1..=5 = fastest..best.
    pub method: u8,
    /// Algorithm version from the compression information
    /// (0 = RAR 5.0, 1 = RAR 7.0).
    pub algorithm_version: u8,
    pub solid: bool,
    /// 0 = Windows, 1 = Unix.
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

/// RAR 1.5-4.x signature. Detected so callers can report it
/// honestly instead of "unknown format"; not parsed.
pub fn is_rar4(data: &[u8]) -> bool {
    data.starts_with(RAR4_SIGNATURE)
}

fn find_signature(data: &[u8]) -> Option<usize> {
    if is_rar5(data) {
        return Some(0);
    }
    let limit = data.len().min(SFX_SEARCH_LIMIT);
    data[..limit]
        .windows(RAR5_SIGNATURE.len())
        .position(|w| w == RAR5_SIGNATURE)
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

/// Walk all blocks, returning file entries in archive order.
fn parse_entries(data: &[u8]) -> Result<Vec<RarEntry>> {
    if is_rar4(data) {
        return Err(ArchiveError::Unsupported(
            "rar 4.x format (only rar5 headers are parsed)",
        ));
    }
    let signature_at =
        find_signature(data).ok_or(ArchiveError::Invalid("rar5 signature not found"))?;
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

/// List a RAR5 archive's file entries. Compressed entries list
/// fine; only reading them is unsupported.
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

/// Extract a RAR5 archive under `dest` (zip-slip safe via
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
    fn encrypted_split_and_rar4_are_unsupported() {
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

        // RAR4 signature: detected, not parsed.
        let mut data = RAR4_SIGNATURE.to_vec();
        data.extend_from_slice(&[0u8; 32]);
        assert!(is_rar4(&data));
        assert!(matches!(list_rar(&data), Err(ArchiveError::Unsupported(_))));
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
}

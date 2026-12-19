//! TAR (ustar / pax / GNU) and gzip support, std only.
//!
//! Reader handles:
//! - ustar prefix-split long names, GNU longname/longlink (`L`/`K`) entries
//! - pax extended headers (`x`, plus global `g`): `path`, `linkpath`,
//!   `size`, `mtime` (fractional seconds truncated to whole seconds)
//! - GNU base-256 numeric fields (large sizes, negative mtimes)
//! - sparse files, reconstructed to their real size: GNU old format
//!   (typeflag `S`, including extension headers), pax `GNU.sparse` 0.0
//!   (`offset`/`numbytes` pairs), 0.1 (`GNU.sparse.map`), and 1.0
//!   (sparse map stored at the start of the file data)
//! - header checksum verification (unsigned and legacy signed variants)
//!
//! Writer emits ustar, using the prefix field for long names when a clean
//! split exists and a pax extended header otherwise (also for sizes or
//! mtimes that do not fit the octal fields).
//!
//! Extraction is zip-slip safe via [`crate::archive::contained_join`]
//! (pre-existing symlinks inside the destination are refused, not
//! followed) and bounded by [`crate::archive::ExtractionLimits`]. Only
//! regular files and directories are created; symlinks, hardlinks,
//! devices, and fifos are skipped rather than created (a deliberate
//! safety choice, mirroring ZIP extraction rejecting symlinks). File
//! modes are applied masked to `0o777` on Unix, after the entry's
//! mtime is restored (directories stamp deepest-first once all
//! children exist); see [`crate::archive::ExtractionReport`] for
//! how inexact stamps are reported. TAR carries an mtime field on
//! every entry, so it is always restored — including 0, which
//! writers also use for "unknown" and which therefore extracts as
//! the Unix epoch, matching GNU tar.
//!
//! Gzip uses the DEFLATE codec from [`crate::archive`]; multi-member
//! streams are concatenated and each member's CRC-32/ISIZE trailer is
//! verified.

use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::archive::{
    crc32, create_contained_dir, deflate_level, inflate_consumed_capped, open_contained_file,
    prepare_dest, safe_join, ArchiveError, ExtractionBudget, ExtractionLimits, ExtractionReport,
    MtimeRestorer, Result,
};

const BLOCK: usize = 512;
/// Cap for reconstructing a sparse file in memory via `read_tar_entry`.
/// Extraction to disk seeks instead and is bounded by
/// [`ExtractionLimits`] (total bytes / entry count / sparse ratio).
const MAX_IN_MEMORY: u64 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TarKind {
    File,
    Dir,
    Symlink,
    Hardlink,
    CharDevice,
    BlockDevice,
    Fifo,
    Other(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TarEntry {
    pub name: String,
    pub kind: TarKind,
    /// Real (reconstructed) size for files; 0 for most non-files.
    pub size: u64,
    pub mode: u32,
    pub mtime: i64,
    pub link_name: Option<String>,
    /// Offset of the stored data within the archive slice passed to
    /// [`list_tar`]. For sparse files this points at the first chunk.
    pub data_offset: usize,
    /// Bytes stored in the archive for this entry's data (chunk bytes
    /// only for sparse files, excluding any sparse map).
    pub stored_size: u64,
    /// Sparse map as `(offset, length)` chunks, if sparse.
    pub sparse: Option<Vec<(u64, u64)>>,
}

impl TarEntry {
    pub fn is_dir(&self) -> bool {
        self.kind == TarKind::Dir
    }
}

// ---------- numeric fields ----------

/// Parse a tar numeric field: octal ASCII, or GNU base-256 when the high
/// bit of the first byte is set (two's complement, big-endian).
fn parse_number(field: &[u8]) -> Result<i128> {
    if field.is_empty() {
        return Ok(0);
    }
    if field[0] & 0x80 != 0 {
        // Base-256. First byte 0x80 = positive, 0xFF = negative.
        let mut value: i128 = if field[0] & 0x40 != 0 { -1 } else { 0 };
        value = (value << 7) | (field[0] & 0x7F) as i128;
        for &b in &field[1..] {
            value = (value << 8) | b as i128;
        }
        return Ok(value);
    }
    let mut value: i128 = 0;
    let mut seen_digit = false;
    for &b in field {
        match b {
            b'0'..=b'7' => {
                value = value * 8 + (b - b'0') as i128;
                seen_digit = true;
            }
            b' ' | 0 => {
                if seen_digit {
                    break;
                }
            }
            _ => return Err(ArchiveError::Invalid("tar numeric field not octal")),
        }
    }
    Ok(value)
}

fn parse_u64(field: &[u8]) -> Result<u64> {
    let v = parse_number(field)?;
    u64::try_from(v).map_err(|_| ArchiveError::Invalid("tar numeric field negative"))
}

fn parse_string(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn header_checksum_ok(block: &[u8]) -> bool {
    let stored = match parse_number(&block[148..156]) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let mut unsigned: i128 = 0;
    let mut signed: i128 = 0;
    for (i, &b) in block.iter().enumerate() {
        let b = if (148..156).contains(&i) { b' ' } else { b };
        unsigned += b as i128;
        signed += b as i8 as i128;
    }
    stored == unsigned || stored == signed
}

/// Heuristic for format detection: ustar magic, or a valid header checksum
/// on the first block (pre-POSIX v7 archives have no magic).
pub fn looks_like_tar(data: &[u8]) -> bool {
    if data.len() < BLOCK {
        return false;
    }
    let magic = &data[257..263];
    if magic == b"ustar\0" || magic == b"ustar " {
        return true;
    }
    data[..BLOCK].iter().any(|&b| b != 0) && header_checksum_ok(&data[..BLOCK])
}

// ---------- pax records ----------

fn parse_pax(data: &[u8]) -> Result<Vec<(String, String)>> {
    let mut records = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        // "<len> <key>=<value>\n" where len covers the whole record.
        let space = data[pos..]
            .iter()
            .position(|&b| b == b' ')
            .ok_or(ArchiveError::Invalid("pax record missing length"))?;
        let len_str = std::str::from_utf8(&data[pos..pos + space])
            .map_err(|_| ArchiveError::Invalid("pax record length not utf-8"))?;
        let len: usize = len_str
            .parse()
            .map_err(|_| ArchiveError::Invalid("pax record length not a number"))?;
        if len <= space + 1 || pos + len > data.len() || data[pos + len - 1] != b'\n' {
            return Err(ArchiveError::Invalid("pax record truncated"));
        }
        let body = &data[pos + space + 1..pos + len - 1];
        let eq = body
            .iter()
            .position(|&b| b == b'=')
            .ok_or(ArchiveError::Invalid("pax record missing '='"))?;
        records.push((
            String::from_utf8_lossy(&body[..eq]).into_owned(),
            String::from_utf8_lossy(&body[eq + 1..]).into_owned(),
        ));
        pos += len;
    }
    Ok(records)
}

fn pax_get<'a>(records: &'a [(String, String)], key: &str) -> Option<&'a str> {
    records
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

// ---------- reader ----------

struct Pending {
    long_name: Option<String>,
    long_link: Option<String>,
    pax: Vec<(String, String)>,
}

pub fn list_tar(data: &[u8]) -> Result<Vec<TarEntry>> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    let mut global_pax: Vec<(String, String)> = Vec::new();
    let mut pending = Pending {
        long_name: None,
        long_link: None,
        pax: Vec::new(),
    };

    loop {
        if pos + BLOCK > data.len() {
            // Clean EOF (possibly without the two zero end blocks).
            // `pos` can sit past the end when the final entry's data
            // padding is truncated away; that remainder is empty.
            if data.get(pos..).unwrap_or(&[]).iter().all(|&b| b == 0) {
                break;
            }
            return Err(ArchiveError::Invalid("tar truncated in header"));
        }
        let block = &data[pos..pos + BLOCK];
        if block.iter().all(|&b| b == 0) {
            if data[pos..].iter().all(|&b| b == 0) {
                break;
            }
            // Lone zero block with more data after it: skip and continue.
            pos += BLOCK;
            continue;
        }
        if !header_checksum_ok(block) {
            return Err(ArchiveError::Invalid("tar header checksum mismatch"));
        }

        let typeflag = block[156];
        let header_size = parse_u64(&block[124..136])?;
        let data_start = pos + BLOCK;
        let data_end = data_start
            .checked_add(header_size as usize)
            .filter(|&e| e <= data.len())
            .ok_or(ArchiveError::Invalid("tar truncated in file data"))?;
        let next = data_start + (header_size as usize).div_ceil(BLOCK) * BLOCK;

        match typeflag {
            b'x' => {
                pending.pax = parse_pax(&data[data_start..data_end])?;
                pos = next;
                continue;
            }
            b'g' => {
                global_pax = parse_pax(&data[data_start..data_end])?;
                pos = next;
                continue;
            }
            b'L' | b'N' => {
                pending.long_name = Some(parse_string(&data[data_start..data_end]));
                pos = next;
                continue;
            }
            b'K' => {
                pending.long_link = Some(parse_string(&data[data_start..data_end]));
                pos = next;
                continue;
            }
            b'V' => {
                // Volume header: not a file.
                pos = next;
                continue;
            }
            _ => {}
        }

        // Effective pax records: global first, per-file overrides.
        let mut pax = global_pax.clone();
        pax.extend(pending.pax.iter().cloned());

        let mut name = parse_string(&block[0..100]);
        let magic = &block[257..263];
        if (magic == b"ustar\0" || magic == b"ustar ") && block[345] != 0 {
            let prefix = parse_string(&block[345..500]);
            if !prefix.is_empty() {
                name = format!("{prefix}/{name}");
            }
        }
        if let Some(long) = pending.long_name.take() {
            name = long;
        }
        if let Some(path) = pax_get(&pax, "path") {
            name = path.to_string();
        }

        let mut link_name = {
            let l = parse_string(&block[157..257]);
            if l.is_empty() {
                None
            } else {
                Some(l)
            }
        };
        if let Some(long) = pending.long_link.take() {
            link_name = Some(long);
        }
        if let Some(linkpath) = pax_get(&pax, "linkpath") {
            link_name = Some(linkpath.to_string());
        }

        let mode = parse_u64(&block[100..108])? as u32;
        let mut mtime = parse_number(&block[136..148])? as i64;
        if let Some(m) = pax_get(&pax, "mtime") {
            if let Ok(f) = m.parse::<f64>() {
                mtime = f.trunc() as i64;
            }
        }

        let mut size = header_size;
        if let Some(s) = pax_get(&pax, "size") {
            size = s
                .parse()
                .map_err(|_| ArchiveError::Invalid("pax size not a number"))?;
        }

        let kind = match typeflag {
            b'0' | 0 | b'7' | b'S' => TarKind::File,
            b'5' | b'D' => TarKind::Dir,
            b'2' => TarKind::Symlink,
            b'1' => TarKind::Hardlink,
            b'3' => TarKind::CharDevice,
            b'4' => TarKind::BlockDevice,
            b'6' => TarKind::Fifo,
            other => TarKind::Other(other),
        };
        let kind = if kind == TarKind::File && name.ends_with('/') {
            TarKind::Dir
        } else {
            kind
        };

        // Sparse handling. `entry_data_offset`/`stored_size` describe the
        // chunk bytes; `next` above already skips the full stored data.
        let mut entry_data_offset = data_start;
        let mut stored_size = header_size;
        let mut sparse: Option<Vec<(u64, u64)>> = None;

        if typeflag == b'S' {
            // GNU old sparse: 4 map entries in the header at 386, then
            // optional extension blocks (21 entries each) before the data.
            let mut map = Vec::new();
            let read_map = |hdr: &[u8], count: usize, map: &mut Vec<(u64, u64)>| -> Result<()> {
                for i in 0..count {
                    let off = parse_u64(&hdr[386 + i * 24..386 + i * 24 + 12])?;
                    let len = parse_u64(&hdr[386 + i * 24 + 12..386 + i * 24 + 24])?;
                    if len > 0 {
                        map.push((off, len));
                    }
                }
                Ok(())
            };
            read_map(block, 4, &mut map)?;
            let real_size = parse_u64(&block[483..495])?;
            let mut ext_pos = data_start;
            let mut is_extended = block[482] != 0;
            while is_extended {
                let ext = data
                    .get(ext_pos..ext_pos + BLOCK)
                    .ok_or(ArchiveError::Invalid("tar truncated in sparse extension"))?;
                for i in 0..21 {
                    let off = parse_u64(&ext[i * 24..i * 24 + 12])?;
                    let len = parse_u64(&ext[i * 24 + 12..i * 24 + 24])?;
                    if len > 0 {
                        map.push((off, len));
                    }
                }
                is_extended = ext[504] != 0;
                ext_pos += BLOCK;
            }
            entry_data_offset = ext_pos;
            size = real_size;
            stored_size = map.iter().map(|(_, l)| l).sum();
            sparse = Some(map);
            entries.push(TarEntry {
                name,
                kind,
                size,
                mode,
                mtime,
                link_name,
                data_offset: entry_data_offset,
                stored_size,
                sparse,
            });
            pending.pax.clear();
            // Data follows any extension blocks.
            pos = entry_data_offset + (header_size as usize).div_ceil(BLOCK) * BLOCK;
            continue;
        }

        if let Some(major) = pax_get(&pax, "GNU.sparse.major") {
            match major {
                "1" => {
                    // Map is text at the start of the data, padded to a
                    // 512 boundary: count, then offset/length lines.
                    if let Some(n) = pax_get(&pax, "GNU.sparse.name") {
                        name = n.to_string();
                    }
                    if let Some(r) = pax_get(&pax, "GNU.sparse.realsize") {
                        size = r
                            .parse()
                            .map_err(|_| ArchiveError::Invalid("sparse realsize"))?;
                    }
                    let map = parse_sparse_map_text(&data[data_start..data_end])?;
                    let map_bytes = sparse_map_text_len(&data[data_start..data_end])?;
                    entry_data_offset = data_start + map_bytes.div_ceil(BLOCK) * BLOCK;
                    stored_size = map.iter().map(|(_, l)| l).sum();
                    sparse = Some(map);
                }
                _ => {
                    return Err(ArchiveError::Unsupported("GNU.sparse major version"));
                }
            }
        } else if pax_get(&pax, "GNU.sparse.map").is_some() {
            // 0.1: map in pax header, data is just the chunks.
            if let Some(n) = pax_get(&pax, "GNU.sparse.name") {
                name = n.to_string();
            }
            if let Some(r) = pax_get(&pax, "GNU.sparse.size") {
                size = r
                    .parse()
                    .map_err(|_| ArchiveError::Invalid("sparse size"))?;
            }
            let map_str = pax_get(&pax, "GNU.sparse.map").unwrap();
            let nums: Vec<u64> = map_str
                .split(',')
                .map(|s| s.trim().parse())
                .collect::<std::result::Result<_, _>>()
                .map_err(|_| ArchiveError::Invalid("GNU.sparse.map"))?;
            if nums.len() % 2 != 0 {
                return Err(ArchiveError::Invalid("GNU.sparse.map odd length"));
            }
            let map: Vec<(u64, u64)> = nums.chunks(2).map(|c| (c[0], c[1])).collect();
            stored_size = map.iter().map(|(_, l)| l).sum();
            sparse = Some(map);
        } else if pax.iter().any(|(k, _)| k == "GNU.sparse.offset") {
            // 0.0: repeated offset/numbytes record pairs.
            if let Some(r) = pax_get(&pax, "GNU.sparse.size") {
                size = r
                    .parse()
                    .map_err(|_| ArchiveError::Invalid("sparse size"))?;
            }
            let mut map = Vec::new();
            let mut cur_off: Option<u64> = None;
            for (k, v) in &pax {
                match k.as_str() {
                    "GNU.sparse.offset" => {
                        cur_off = Some(
                            v.parse()
                                .map_err(|_| ArchiveError::Invalid("sparse offset"))?,
                        );
                    }
                    "GNU.sparse.numbytes" => {
                        let len: u64 = v
                            .parse()
                            .map_err(|_| ArchiveError::Invalid("sparse numbytes"))?;
                        let off = cur_off
                            .take()
                            .ok_or(ArchiveError::Invalid("sparse numbytes without offset"))?;
                        if len > 0 {
                            map.push((off, len));
                        }
                    }
                    _ => {}
                }
            }
            stored_size = map.iter().map(|(_, l)| l).sum();
            sparse = Some(map);
        }

        entries.push(TarEntry {
            name,
            kind,
            size,
            mode,
            mtime,
            link_name,
            data_offset: entry_data_offset,
            stored_size,
            sparse,
        });
        pending.pax.clear();
        pos = next;
    }
    Ok(entries)
}

fn sparse_map_text_len(data: &[u8]) -> Result<usize> {
    // Lines: count, then 2*count numbers. Return bytes through the last
    // newline of the map.
    let mut lines = 0usize;
    let mut needed = 1usize;
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            lines += 1;
            if lines == 1 {
                let count: usize = std::str::from_utf8(&data[..i])
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                    .ok_or(ArchiveError::Invalid("sparse map count"))?;
                needed = 1 + count * 2;
            }
            if lines == needed {
                return Ok(i + 1);
            }
        }
    }
    Err(ArchiveError::Invalid("sparse map truncated"))
}

fn parse_sparse_map_text(data: &[u8]) -> Result<Vec<(u64, u64)>> {
    let len = sparse_map_text_len(data)?;
    let text = std::str::from_utf8(&data[..len])
        .map_err(|_| ArchiveError::Invalid("sparse map not utf-8"))?;
    let mut nums = text.lines().map(|l| l.trim().parse::<u64>());
    let count = nums
        .next()
        .ok_or(ArchiveError::Invalid("sparse map empty"))?
        .map_err(|_| ArchiveError::Invalid("sparse map count"))?;
    let mut map = Vec::new();
    for _ in 0..count {
        let off = nums
            .next()
            .ok_or(ArchiveError::Invalid("sparse map truncated"))?
            .map_err(|_| ArchiveError::Invalid("sparse map offset"))?;
        let len = nums
            .next()
            .ok_or(ArchiveError::Invalid("sparse map truncated"))?
            .map_err(|_| ArchiveError::Invalid("sparse map length"))?;
        if len > 0 {
            map.push((off, len));
        }
    }
    Ok(map)
}

pub fn read_tar_entry(data: &[u8], entry: &TarEntry) -> Result<Vec<u8>> {
    if entry.kind != TarKind::File {
        return Err(ArchiveError::Invalid("tar entry is not a regular file"));
    }
    if entry.size > MAX_IN_MEMORY {
        return Err(ArchiveError::Unsupported(
            "tar entry too large to read into memory; extract instead",
        ));
    }
    match &entry.sparse {
        None => {
            let end = entry
                .data_offset
                .checked_add(entry.size as usize)
                .filter(|&e| e <= data.len())
                .ok_or(ArchiveError::Invalid("tar truncated in file data"))?;
            Ok(data[entry.data_offset..end].to_vec())
        }
        Some(map) => {
            let mut out = vec![0u8; entry.size as usize];
            let mut src = entry.data_offset;
            for &(off, len) in map {
                let src_end = src
                    .checked_add(len as usize)
                    .filter(|&e| e <= data.len())
                    .ok_or(ArchiveError::Invalid("tar truncated in sparse data"))?;
                let dst_end = (off + len) as usize;
                if dst_end > out.len() {
                    return Err(ArchiveError::Invalid("sparse chunk past end of file"));
                }
                out[off as usize..dst_end].copy_from_slice(&data[src..src_end]);
                src = src_end;
            }
            Ok(out)
        }
    }
}

/// [`extract_tar_with_report`] discarding the modification-time
/// warnings; prefer the report form where a status/result is shown.
pub fn extract_tar(data: &[u8], dest: &Path) -> Result<Vec<PathBuf>> {
    Ok(extract_tar_with_report(data, dest)?.written)
}

/// Extract regular files and directories under `dest`, restoring
/// each entry's mtime. Symlinks, hardlinks, devices, and fifos are
/// skipped, never created (see module docs), so they are not
/// stamped either.
pub fn extract_tar_with_report(data: &[u8], dest: &Path) -> Result<ExtractionReport> {
    extract_tar_progress_with_report(data, dest, &mut |_, _| true)
}

/// [`extract_tar_with_report`] with progress and cooperative
/// cancellation between entries (see
/// [`crate::archive::ExtractProgress`]). Sparse entries count
/// their full logical size. Cancelling stops before the next
/// entry; files already written remain and are counted in
/// [`ArchiveError::Cancelled`].
pub fn extract_tar_progress_with_report(
    data: &[u8],
    dest: &Path,
    progress: crate::archive::ExtractProgress<'_>,
) -> Result<ExtractionReport> {
    let entries = list_tar(data)?;
    // Pre-pass: unsafe names and the bomb budget (sparse entries are
    // ratio-checked against their stored chunk bytes, so a tiny
    // sparse map cannot `set_len` gigabytes) before writing anything.
    let mut budget = ExtractionBudget::default();
    for entry in &entries {
        match entry.kind {
            TarKind::Dir => {
                safe_join(dest, &entry.name)?;
                budget.check_entry(0, Some(0))?;
            }
            TarKind::File => {
                safe_join(dest, &entry.name)?;
                budget.check_entry(entry.size, Some(entry.stored_size))?;
            }
            _ => {}
        }
    }
    let total: u64 = entries
        .iter()
        .filter(|e| e.kind == TarKind::File)
        .map(|e| e.size)
        .sum();
    let dest = prepare_dest(dest)?;
    let mut written = Vec::new();
    let mut mtimes = MtimeRestorer::new();
    let mut done: u64 = 0;
    for entry in &entries {
        match entry.kind {
            TarKind::Dir => {
                let path = create_contained_dir(&dest, &entry.name)?;
                mtimes.dir(&path, Some(entry.mtime));
            }
            TarKind::File => {
                if !progress(done, total) {
                    return Err(ArchiveError::Cancelled {
                        written: written.len(),
                    });
                }
                let (path, mut file) = open_contained_file(&dest, &entry.name)?;
                match &entry.sparse {
                    None => {
                        let end = entry
                            .data_offset
                            .checked_add(entry.size as usize)
                            .filter(|&e| e <= data.len())
                            .ok_or(ArchiveError::Invalid("tar truncated in file data"))?;
                        file.write_all(&data[entry.data_offset..end])?;
                    }
                    Some(map) => {
                        file.set_len(entry.size)?;
                        let mut src = entry.data_offset;
                        for &(off, len) in map {
                            let src_end = src
                                .checked_add(len as usize)
                                .filter(|&e| e <= data.len())
                                .ok_or(ArchiveError::Invalid("tar truncated in sparse data"))?;
                            if off + len > entry.size {
                                return Err(ArchiveError::Invalid("sparse chunk past end of file"));
                            }
                            file.seek(SeekFrom::Start(off))?;
                            file.write_all(&data[src..src_end])?;
                            src = src_end;
                        }
                    }
                }
                // Stamp before applying the stored mode: a
                // read-only mode must not block the stamp. The
                // sparse set_len/writes above are done, and chmod
                // does not change mtime.
                drop(file);
                mtimes.file(&path, Some(entry.mtime));
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = entry.mode & 0o777;
                    if mode != 0 {
                        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode));
                    }
                }
                written.push(path);
                done += entry.size;
            }
            _ => {
                // Links/devices/fifos: deliberately not created.
            }
        }
    }
    let _ = progress(total, total);
    let (mtimes_restored, mtime_warnings) = mtimes.finish();
    Ok(ExtractionReport {
        written,
        mtimes_restored,
        mtime_warnings,
    })
}

// ---------- writer ----------

enum TarItem {
    File {
        name: String,
        data: Vec<u8>,
        mode: u32,
        mtime: i64,
    },
    Dir {
        name: String,
        mode: u32,
        mtime: i64,
    },
    Symlink {
        name: String,
        target: String,
        mtime: i64,
    },
}

#[derive(Default)]
pub struct TarWriter {
    items: Vec<TarItem>,
}

impl TarWriter {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add_file(&mut self, name: &str, data: &[u8], mode: u32, mtime: i64) {
        self.items.push(TarItem::File {
            name: name.to_string(),
            data: data.to_vec(),
            mode,
            mtime,
        });
    }
    pub fn add_dir(&mut self, name: &str, mode: u32, mtime: i64) {
        let mut n = name.to_string();
        if !n.ends_with('/') {
            n.push('/');
        }
        self.items.push(TarItem::Dir {
            name: n,
            mode,
            mtime,
        });
    }
    pub fn add_symlink(&mut self, name: &str, target: &str, mtime: i64) {
        self.items.push(TarItem::Symlink {
            name: name.to_string(),
            target: target.to_string(),
            mtime,
        });
    }

    pub fn finish(self) -> Vec<u8> {
        let mut out = Vec::new();
        for item in &self.items {
            let (name, size, typeflag, mode, mtime, link, payload): (
                &str,
                u64,
                u8,
                u32,
                i64,
                &str,
                &[u8],
            ) = match item {
                TarItem::File {
                    name,
                    data,
                    mode,
                    mtime,
                } => (name, data.len() as u64, b'0', *mode, *mtime, "", data),
                TarItem::Dir { name, mode, mtime } => (name, 0, b'5', *mode, *mtime, "", &[]),
                TarItem::Symlink {
                    name,
                    target,
                    mtime,
                } => (name, 0, b'2', 0o777, *mtime, target, &[]),
            };
            write_header(&mut out, name, size, typeflag, mode, mtime, link);
            out.extend_from_slice(payload);
            let pad = (BLOCK - payload.len() % BLOCK) % BLOCK;
            out.resize(out.len() + pad, 0);
        }
        out.resize(out.len() + 2 * BLOCK, 0);
        // Pad to the traditional 10240-byte record size.
        let rem = out.len() % 10240;
        if rem != 0 {
            out.resize(out.len() + (10240 - rem), 0);
        }
        out
    }
}

fn write_octal(field: &mut [u8], value: u64) {
    let s = format!("{:0width$o}", value, width = field.len() - 1);
    field[..s.len()].copy_from_slice(s.as_bytes());
    field[s.len()] = 0;
}

fn fits_octal(value: u64, field_len: usize) -> bool {
    value < 8u64.pow((field_len - 1) as u32)
}

/// Split `name` into ustar (prefix, name) if a clean split exists.
fn split_prefix(name: &str) -> Option<(&str, &str)> {
    if name.len() <= 100 {
        return Some(("", name));
    }
    // Find a '/' such that prefix <= 155 and rest <= 100.
    for (i, b) in name.bytes().enumerate() {
        if b == b'/' && i <= 155 && name.len() - i - 1 <= 100 && name.len() - i - 1 > 0 {
            return Some((&name[..i], &name[i + 1..]));
        }
    }
    None
}

fn pax_record(out: &mut Vec<u8>, key: &str, value: &str) {
    let body = format!(" {key}={value}\n");
    let mut len = body.len() + 1;
    while len.to_string().len() + body.len() != len {
        len = len.to_string().len() + body.len();
    }
    out.extend_from_slice(len.to_string().as_bytes());
    out.extend_from_slice(body.as_bytes());
}

fn write_header(
    out: &mut Vec<u8>,
    name: &str,
    size: u64,
    typeflag: u8,
    mode: u32,
    mtime: i64,
    link: &str,
) {
    // Decide what needs a pax extended header.
    let mut pax = Vec::new();
    let (prefix, short_name) = match split_prefix(name) {
        Some((p, n)) => (p.to_string(), n.to_string()),
        None => {
            pax_record(&mut pax, "path", name);
            (String::new(), name.chars().take(100).collect())
        }
    };
    let short_link = if link.len() <= 100 {
        link.to_string()
    } else {
        pax_record(&mut pax, "linkpath", link);
        link.chars().take(100).collect()
    };
    let size_field_ok = fits_octal(size, 12);
    if !size_field_ok {
        pax_record(&mut pax, "size", &size.to_string());
    }
    let mtime_field_ok = mtime >= 0 && fits_octal(mtime as u64, 12);
    if !mtime_field_ok {
        pax_record(&mut pax, "mtime", &mtime.to_string());
    }

    if !pax.is_empty() {
        // Pax header entry itself is a plain ustar header named after the
        // file, in the conventional PaxHeaders directory.
        let base = name.rsplit('/').next().unwrap_or(name);
        let pax_name = format!("./PaxHeaders/{base}");
        let pax_name = if pax_name.len() <= 100 {
            pax_name
        } else {
            "./PaxHeaders/pax".to_string()
        };
        write_ustar_header(out, "", &pax_name, pax.len() as u64, b'x', 0o644, 0, "");
        out.extend_from_slice(&pax);
        let pad = (BLOCK - pax.len() % BLOCK) % BLOCK;
        out.resize(out.len() + pad, 0);
    }

    write_ustar_header(
        out,
        &prefix,
        &short_name,
        if size_field_ok { size } else { 0 },
        typeflag,
        mode,
        if mtime_field_ok { mtime } else { 0 },
        &short_link,
    );
}

#[allow(clippy::too_many_arguments)]
fn write_ustar_header(
    out: &mut Vec<u8>,
    prefix: &str,
    name: &str,
    size: u64,
    typeflag: u8,
    mode: u32,
    mtime: i64,
    link: &str,
) {
    let mut h = [0u8; BLOCK];
    let name_b = name.as_bytes();
    h[..name_b.len().min(100)].copy_from_slice(&name_b[..name_b.len().min(100)]);
    write_octal(&mut h[100..108], mode as u64);
    write_octal(&mut h[108..116], 0); // uid
    write_octal(&mut h[116..124], 0); // gid
    write_octal(&mut h[124..136], size);
    write_octal(&mut h[136..148], mtime.max(0) as u64);
    h[148..156].fill(b' ');
    h[156] = typeflag;
    let link_b = link.as_bytes();
    h[157..157 + link_b.len().min(100)].copy_from_slice(&link_b[..link_b.len().min(100)]);
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let prefix_b = prefix.as_bytes();
    h[345..345 + prefix_b.len().min(155)].copy_from_slice(&prefix_b[..prefix_b.len().min(155)]);
    let checksum: u32 = h.iter().map(|&b| b as u32).sum();
    let s = format!("{checksum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    out.extend_from_slice(&h);
}

pub fn write_tar_file(path: &Path, files: &[(&str, &[u8])]) -> Result<()> {
    let mut writer = TarWriter::new();
    for (name, data) in files {
        writer.add_file(name, data, 0o644, 0);
    }
    fs::write(path, writer.finish())?;
    Ok(())
}

// ---------- gzip ----------

struct GzipHeader {
    header_len: usize,
    filename: Option<String>,
    mtime: u32,
}

fn parse_gzip_header(data: &[u8]) -> Result<GzipHeader> {
    if data.len() < 18 || data[0] != 0x1F || data[1] != 0x8B {
        return Err(ArchiveError::Invalid("not gzip data"));
    }
    if data[2] != 8 {
        return Err(ArchiveError::Unsupported("gzip compression method"));
    }
    let flags = data[3];
    if flags & 0xE0 != 0 {
        return Err(ArchiveError::Invalid("gzip reserved flag bits set"));
    }
    let mtime = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    let mut pos = 10;
    if flags & 0x04 != 0 {
        // FEXTRA
        let xlen = u16::from_le_bytes([
            *data
                .get(pos)
                .ok_or(ArchiveError::Invalid("gzip truncated"))?,
            *data
                .get(pos + 1)
                .ok_or(ArchiveError::Invalid("gzip truncated"))?,
        ]) as usize;
        pos += 2 + xlen;
    }
    let mut filename = None;
    for bit in [0x08u8, 0x10] {
        // FNAME, then FCOMMENT: NUL-terminated Latin-1.
        if flags & bit != 0 {
            let start = pos;
            while pos < data.len() && data[pos] != 0 {
                pos += 1;
            }
            if pos >= data.len() {
                return Err(ArchiveError::Invalid("gzip truncated in header string"));
            }
            if bit == 0x08 {
                filename = Some(
                    data[start..pos]
                        .iter()
                        .map(|&b| b as char)
                        .collect::<String>(),
                );
            }
            pos += 1;
        }
    }
    if flags & 0x02 != 0 {
        // FHCRC: low 16 bits of the header CRC-32.
        let stored = u16::from_le_bytes([
            *data
                .get(pos)
                .ok_or(ArchiveError::Invalid("gzip truncated"))?,
            *data
                .get(pos + 1)
                .ok_or(ArchiveError::Invalid("gzip truncated"))?,
        ]);
        if stored != (crc32(&data[..pos]) & 0xFFFF) as u16 {
            return Err(ArchiveError::Invalid("gzip header crc mismatch"));
        }
        pos += 2;
    }
    if pos > data.len() {
        return Err(ArchiveError::Invalid("gzip truncated"));
    }
    Ok(GzipHeader {
        header_len: pos,
        filename,
        mtime,
    })
}

pub fn is_gzip(data: &[u8]) -> bool {
    data.len() >= 3 && data[0] == 0x1F && data[1] == 0x8B && data[2] == 8
}

/// Filename stored in the first gzip member's header, if any.
pub fn gzip_filename(data: &[u8]) -> Option<String> {
    parse_gzip_header(data).ok().and_then(|h| h.filename)
}

/// Modification time stored in the first gzip member's header
/// (0 means "not recorded").
pub fn gzip_mtime(data: &[u8]) -> Option<u32> {
    parse_gzip_header(data).ok().map(|h| h.mtime)
}

pub fn gunzip(data: &[u8]) -> Result<Vec<u8>> {
    gunzip_capped(data, ExtractionLimits::default().max_total_bytes)
}

/// [`gunzip`] with a hard cap on total decompressed bytes across all
/// members, enforced during inflate.
pub fn gunzip_capped(data: &[u8], max_output: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let header = parse_gzip_header(&data[pos..])?;
        let body_start = pos + header.header_len;
        let remaining = max_output.saturating_sub(out.len() as u64);
        let (chunk, consumed) = inflate_consumed_capped(&data[body_start..], remaining)?;
        let trailer = body_start + consumed;
        let trailer_bytes = data
            .get(trailer..trailer + 8)
            .ok_or(ArchiveError::Invalid("gzip truncated in trailer"))?;
        let expected_crc = u32::from_le_bytes(trailer_bytes[0..4].try_into().unwrap());
        let expected_size = u32::from_le_bytes(trailer_bytes[4..8].try_into().unwrap());
        let actual_crc = crc32(&chunk);
        if actual_crc != expected_crc {
            return Err(ArchiveError::CrcMismatch {
                expected: expected_crc,
                actual: actual_crc,
            });
        }
        if chunk.len() as u64 % (1 << 32) != expected_size as u64 {
            return Err(ArchiveError::Invalid("gzip size mismatch"));
        }
        out.extend_from_slice(&chunk);
        pos = trailer + 8;
        if pos >= data.len() {
            break;
        }
        // Another member must follow; trailing garbage is an error.
        if !is_gzip(&data[pos..]) {
            return Err(ArchiveError::Invalid("garbage after gzip member"));
        }
    }
    Ok(out)
}

pub fn gzip(data: &[u8], mtime: u32, filename: Option<&str>) -> Vec<u8> {
    gzip_level(data, mtime, filename, 6)
}

/// [`gzip`] at a DEFLATE effort level (see
/// [`crate::archive::deflate_level`]); XFL marks level 9 / 1
/// the way zlib does.
pub fn gzip_level(data: &[u8], mtime: u32, filename: Option<&str>, level: u8) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0x1F, 0x8B, 8]);
    out.push(if filename.is_some() { 0x08 } else { 0 });
    out.extend_from_slice(&mtime.to_le_bytes());
    out.push(match level {
        9.. => 2,
        0..=1 => 4,
        _ => 0,
    }); // XFL
    out.push(255); // OS = unknown
    if let Some(name) = filename {
        // Header strings are Latin-1; replace anything outside it.
        for ch in name.chars() {
            out.push(if (ch as u32) < 256 && ch != '\0' {
                ch as u8
            } else {
                b'?'
            });
        }
        out.push(0);
    }
    out.extend_from_slice(&deflate_level(data, level));
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&((data.len() as u64 % (1u64 << 32)) as u32).to_le_bytes());
    out
}

pub fn list_tar_gz(data: &[u8]) -> Result<Vec<TarEntry>> {
    list_tar(&gunzip(data)?)
}

pub fn extract_tar_gz(data: &[u8], dest: &Path) -> Result<Vec<PathBuf>> {
    extract_tar(&gunzip(data)?, dest)
}

/// [`extract_tar_with_report`] over a gzip-wrapped tar. The gzip
/// wrapper's own header mtime is not an entry time and is ignored;
/// the tar entries' mtimes are restored.
pub fn extract_tar_gz_with_report(data: &[u8], dest: &Path) -> Result<ExtractionReport> {
    extract_tar_with_report(&gunzip(data)?, dest)
}

/// [`extract_tar_gz_with_report`] with progress and
/// cancellation (see [`extract_tar_progress_with_report`]);
/// the gzip unwrap itself is one in-memory step before the
/// first progress call.
pub fn extract_tar_gz_progress_with_report(
    data: &[u8],
    dest: &Path,
    progress: crate::archive::ExtractProgress<'_>,
) -> Result<ExtractionReport> {
    extract_tar_progress_with_report(&gunzip(data)?, dest, progress)
}

pub fn write_tar_gz_file(path: &Path, files: &[(&str, &[u8])]) -> Result<()> {
    let mut writer = TarWriter::new();
    for (name, data) in files {
        writer.add_file(name, data, 0o644, 0);
    }
    fs::write(path, gzip(&writer.finish(), 0, None))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(hex: &str) -> Vec<u8> {
        let digits: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        digits
            .chunks(2)
            .map(|c| {
                let s = std::str::from_utf8(c).unwrap();
                u8::from_str_radix(s, 16).unwrap()
            })
            .collect()
    }

    fn tempdir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("crabby-tar-test-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn check_standard_fixture(data: &[u8]) {
        let entries = list_tar(data).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"hello.txt"), "{names:?}");
        assert!(names.contains(&"dir/nested/data.bin"), "{names:?}");
        assert!(names.contains(&"dir/empty.txt"), "{names:?}");
        assert!(names.contains(&"ünïcodé-名前.txt"), "{names:?}");
        let hello = entries.iter().find(|e| e.name == "hello.txt").unwrap();
        assert_eq!(hello.kind, TarKind::File);
        assert_eq!(hello.mtime, 1_700_000_000);
        assert_eq!(hello.mode & 0o777, 0o644);
        assert_eq!(
            read_tar_entry(data, hello).unwrap(),
            b"Hello, unify explorer!\n".repeat(10)
        );
        let bin = entries
            .iter()
            .find(|e| e.name == "dir/nested/data.bin")
            .unwrap();
        let expect: Vec<u8> = (0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(4);
        assert_eq!(read_tar_entry(data, bin).unwrap(), expect);
        let link = entries.iter().find(|e| e.name == "link.txt").unwrap();
        assert_eq!(link.kind, TarKind::Symlink);
        assert_eq!(link.link_name.as_deref(), Some("hello.txt"));
        assert!(entries
            .iter()
            .any(|e| e.is_dir() && e.name.starts_with("dir")));
    }

    #[test]
    fn python_ustar_and_pax_fixtures() {
        // Generated with Python tarfile (USTAR_FORMAT / PAX_FORMAT).
        check_standard_fixture(&fixture(include_str!("tar_fixture_ustar.hex")));
        check_standard_fixture(&fixture(include_str!("tar_fixture_pax.hex")));
    }

    #[test]
    fn long_names_pax_and_gnu() {
        let long = format!("{}/{}/deep.txt", "a".repeat(60), "b".repeat(60));
        for hex in [
            include_str!("tar_fixture_pax_long.hex"),
            include_str!("tar_fixture_gnu_long.hex"),
        ] {
            let data = fixture(hex);
            let entries = list_tar(&data).unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].name, long);
            assert_eq!(
                read_tar_entry(&data, &entries[0]).unwrap(),
                b"long path content"
            );
        }
    }

    #[test]
    fn sparse_all_formats() {
        // GNU 'S', pax GNU.sparse 1.0, and pax 0.0; each verified readable
        // by GNU tar and Python tarfile before embedding.
        for hex in [
            include_str!("tar_fixture_gnu_sparse.hex"),
            include_str!("tar_fixture_pax_sparse.hex"),
            include_str!("tar_fixture_pax_sparse0.hex"),
        ] {
            let data = fixture(hex);
            let entries = list_tar(&data).unwrap();
            assert_eq!(entries.len(), 1, "{entries:?}");
            let e = &entries[0];
            assert_eq!(e.name, "sparse.bin");
            assert_eq!(e.size, 200_004);
            assert!(e.sparse.is_some());
            let content = read_tar_entry(&data, e).unwrap();
            assert_eq!(content.len(), 200_004);
            assert_eq!(&content[..5], b"START");
            assert_eq!(&content[200_000..], b"END!");
            assert!(content[5..200_000].iter().all(|&b| b == 0));
            // Extraction seeks rather than materializing zeros.
            let dir = tempdir("sparse");
            let written = extract_tar(&data, &dir).unwrap();
            assert_eq!(written.len(), 1);
            let on_disk = fs::read(&written[0]).unwrap();
            assert_eq!(on_disk, content);
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn gzip_fixtures() {
        // Python gzip module output.
        let tgz = fixture(include_str!("tar_fixture_ustar_gz.hex"));
        assert_eq!(gzip_filename(&tgz).as_deref(), Some("ustar.tar"));
        let entries = list_tar_gz(&tgz).unwrap();
        assert!(entries.iter().any(|e| e.name == "hello.txt"));

        let plain = fixture(include_str!("tar_fixture_plain_gz.hex"));
        assert_eq!(gzip_filename(&plain).as_deref(), Some("plain.txt"));
        assert_eq!(gunzip(&plain).unwrap(), b"plain gzip content ".repeat(20));

        let multi = fixture(include_str!("tar_fixture_multi_gz.hex"));
        assert_eq!(gunzip(&multi).unwrap(), b"first-second");
    }

    #[test]
    fn gzip_roundtrip_and_corruption() {
        for data in [&b""[..], b"x", &vec![7u8; 100_000][..]] {
            let packed = gzip(data, 1_700_000_000, Some("f.bin"));
            assert_eq!(gunzip(&packed).unwrap(), data);
            assert_eq!(gzip_filename(&packed).as_deref(), Some("f.bin"));
        }
        let mut packed = gzip(b"hello world hello", 0, None);
        let n = packed.len();
        packed[n - 8] ^= 0xFF; // corrupt CRC
        assert!(matches!(
            gunzip(&packed),
            Err(ArchiveError::CrcMismatch { .. })
        ));
        assert!(gunzip(b"not gzip").is_err());
        let mut trailing = gzip(b"abc", 0, None);
        trailing.extend_from_slice(b"junk");
        assert!(gunzip(&trailing).is_err());
    }

    #[test]
    fn writer_roundtrip() {
        let long = format!("{}/{}/deep.txt", "x".repeat(80), "y".repeat(80));
        let prefixable = format!("{}/{}.txt", "d".repeat(60), "f".repeat(60));
        let mut w = TarWriter::new();
        w.add_dir("docs", 0o755, 1_700_000_000);
        w.add_file(
            "docs/readme.txt",
            b"hello tar ".repeat(30).as_slice(),
            0o644,
            1_700_000_000,
        );
        w.add_file(&long, b"long", 0o600, -100); // pax path + negative mtime
        w.add_file(&prefixable, b"prefix", 0o644, 0); // ustar prefix split
        w.add_file("empty", b"", 0o644, 0);
        w.add_symlink("link", "docs/readme.txt", 0);
        let tar = w.finish();
        assert_eq!(tar.len() % 10240, 0);
        let entries = list_tar(&tar).unwrap();
        assert_eq!(entries.len(), 6);
        let by_name = |n: &str| entries.iter().find(|e| e.name == n).unwrap();
        assert!(by_name("docs/").is_dir());
        assert_eq!(
            read_tar_entry(&tar, by_name("docs/readme.txt")).unwrap(),
            b"hello tar ".repeat(30)
        );
        assert_eq!(by_name(&long).mtime, -100);
        assert_eq!(by_name(&long).mode & 0o777, 0o600);
        assert_eq!(
            read_tar_entry(&tar, by_name(&prefixable)).unwrap(),
            b"prefix"
        );
        assert_eq!(by_name("link").kind, TarKind::Symlink);
        assert_eq!(
            by_name("link").link_name.as_deref(),
            Some("docs/readme.txt")
        );

        // tar.gz roundtrip through the same writer.
        let packed = gzip(&tar, 0, None);
        assert_eq!(list_tar_gz(&packed).unwrap().len(), 6);
    }

    #[test]
    fn extract_and_slip_safety() {
        let data = fixture(include_str!("tar_fixture_ustar.hex"));
        let dir = tempdir("extract");
        let written = extract_tar(&data, &dir).unwrap();
        // 4 regular files; symlink skipped, not created.
        assert_eq!(written.len(), 4);
        assert!(!dir.join("link.txt").exists());
        assert_eq!(
            fs::read(dir.join("hello.txt")).unwrap(),
            b"Hello, unify explorer!\n".repeat(10)
        );
        let _ = fs::remove_dir_all(&dir);

        let mut w = TarWriter::new();
        w.add_file("../evil.txt", b"pwned", 0o644, 0);
        w.add_file("/abs.txt", b"pwned", 0o644, 0);
        let tar = w.finish();
        let dir = tempdir("slip");
        assert!(matches!(
            extract_tar(&tar, &dir),
            Err(ArchiveError::UnsafePath(_))
        ));
        assert!(!dir.parent().unwrap().join("evil.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_tar_rejected() {
        assert_eq!(list_tar(&[]).unwrap().len(), 0);
        assert_eq!(list_tar(&[0u8; 1024]).unwrap().len(), 0);
        assert!(list_tar(b"short").is_err());
        let mut data = fixture(include_str!("tar_fixture_ustar.hex"));
        data[10] ^= 0xFF; // break first header checksum
        assert!(list_tar(&data).is_err());
        let truncated = &fixture(include_str!("tar_fixture_ustar.hex"))[..600];
        assert!(list_tar(truncated).is_err());
        assert!(looks_like_tar(&fixture(include_str!(
            "tar_fixture_ustar.hex"
        ))));
        assert!(!looks_like_tar(b"PK\x03\x04 rest of a zip file........"));
    }

    fn mtime_of(path: &Path) -> i64 {
        let modified = fs::metadata(path).unwrap().modified().unwrap();
        match modified.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        }
    }

    #[test]
    fn extract_restores_mtimes() {
        // Nested dirs, odd second, 1960, a read-only file (stamp
        // must land before the mode is applied), and a symlink
        // entry that stays uncreated and unstamped.
        let mut w = TarWriter::new();
        w.add_dir("a", 0o755, 1_600_000_000);
        w.add_dir("a/b", 0o755, 1_650_000_001);
        w.add_file("a/b/odd.txt", b"odd", 0o644, 1_709_251_199);
        w.add_file("a/old.txt", b"old", 0o644, -301_233_599); // 1960
        w.add_file("readonly.txt", b"ro", 0o444, 1_700_000_001);
        w.add_symlink("link.txt", "a/b/odd.txt", 1_600_000_000);
        let tar = w.finish();
        for (tag, data) in [("tar", tar.clone()), ("tar-gz", gzip(&tar, 0, None))] {
            let dir = tempdir(&format!("mtime-{tag}"));
            let report = if tag == "tar" {
                extract_tar_with_report(&data, &dir).unwrap()
            } else {
                extract_tar_gz_with_report(&data, &dir).unwrap()
            };
            assert_eq!(report.written.len(), 3, "{tag}");
            assert_eq!(
                report.mtimes_restored, 5,
                "{tag}: {:?}",
                report.mtime_warnings
            );
            assert!(report.mtime_warnings.is_empty(), "{tag}");
            assert_eq!(mtime_of(&dir.join("a")), 1_600_000_000, "{tag}");
            assert_eq!(mtime_of(&dir.join("a/b")), 1_650_000_001, "{tag}");
            assert_eq!(mtime_of(&dir.join("a/b/odd.txt")), 1_709_251_199, "{tag}");
            assert_eq!(mtime_of(&dir.join("a/old.txt")), -301_233_599, "{tag}");
            assert_eq!(mtime_of(&dir.join("readonly.txt")), 1_700_000_001, "{tag}");
            assert!(!dir.join("link.txt").exists(), "{tag}");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(dir.join("readonly.txt"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o444, "{tag}");
                // Restore writability for cleanup on strict setups.
                let _ = fs::set_permissions(
                    dir.join("readonly.txt"),
                    fs::Permissions::from_mode(0o644),
                );
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn extract_extreme_mtimes_exact_or_reported() {
        // Year 9999 and year 1336: filesystems differ, so either
        // the exact time lands or the report names the clamp and
        // the applied value matches what is on disk. Never a
        // silent claim.
        for (tag, requested) in [("far", 253_402_300_799i64), ("ancient", -20_000_000_000)] {
            let mut w = TarWriter::new();
            w.add_file("f.txt", b"x", 0o644, requested);
            let dir = tempdir(&format!("mtime-{tag}"));
            let report = extract_tar_with_report(&w.finish(), &dir).unwrap();
            let on_disk = mtime_of(&dir.join("f.txt"));
            if on_disk == requested {
                assert_eq!(report.mtimes_restored, 1, "{tag}");
                assert!(report.mtime_warnings.is_empty(), "{tag}");
            } else {
                assert_eq!(report.mtimes_restored, 0, "{tag}");
                assert_eq!(report.mtime_warnings.len(), 1, "{tag}");
                assert_eq!(report.mtime_warnings[0].requested_unix, requested, "{tag}");
                assert_eq!(
                    report.mtime_warnings[0].applied_unix,
                    Some(on_disk),
                    "{tag}"
                );
                assert!(report.mtime_warning_summary().is_some(), "{tag}");
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

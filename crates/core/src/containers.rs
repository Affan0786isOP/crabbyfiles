//! Legacy container readers: `ar` (`.a`, `.deb`), `cpio`
//! (newc/odc, as in initramfs and RPM payloads), and ISO 9660
//! disc images (primary + Joliet trees, Rock Ridge `NM`/`PX`
//! when present). Std only, read-only: none of these formats is
//! written (ar/cpio writing is not offered; ISO authoring is out
//! of scope), and that limit is stated rather than implied.
//!
//! All three are uncompressed containers, so entry data is a
//! slice of the image; parsing is nevertheless fully bounded
//! (entry count, name length, directory depth, extent bounds)
//! and every declared size is checked against the image length
//! before any slice is taken. Link entries (cpio symlinks, Rock
//! Ridge symlinks) are listed with their target and refused at
//! extraction by the caller, like every other format here.
//! Thin `ar` archives (`!<thin>`, members external to the file)
//! are refused by name instead of listing phantom entries.

use crate::archive::{ArchiveError, Result};

/// Cap on listed entries, matching the app layer's listing cap.
pub const MAX_CONTAINER_ENTRIES: usize = 100_000;
const MAX_NAME_BYTES: usize = 4096;
const MAX_ISO_DEPTH: usize = 32;

/// One entry in an ar/cpio/ISO container. Data is addressed as
/// one or more `(offset, length)` extents into the image (ISO
/// multi-extent files have several; everything else has one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub modified_unix: Option<i64>,
    /// Unix mode including file-type bits when the format stores
    /// one (cpio always, ar permission bits only, ISO only via
    /// Rock Ridge PX).
    pub mode: Option<u32>,
    pub link_target: Option<String>,
    pub extents: Vec<(usize, usize)>,
    /// cpio `070702` checksum: sum of data bytes mod 2^32.
    pub cpio_checksum: Option<u32>,
    /// Human-readable listing detail (variant, hardlink note...).
    pub detail: String,
}

impl ContainerEntry {
    pub fn is_link(&self) -> bool {
        self.link_target.is_some() || self.mode.is_some_and(|m| m & 0o170000 == 0o120000)
    }
}

/// Read an entry's bytes, verifying the cpio checksum when the
/// format carries one. Extents were bounds-checked at list
/// time; they are re-checked here so a hand-built entry cannot
/// slice out of range.
pub fn read_container_entry(data: &[u8], entry: &ContainerEntry) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(entry.size.min(64 << 20) as usize);
    for &(offset, len) in &entry.extents {
        let end =
            offset
                .checked_add(len)
                .filter(|&e| e <= data.len())
                .ok_or(ArchiveError::Invalid(
                    "container entry extent out of bounds",
                ))?;
        out.extend_from_slice(&data[offset..end]);
    }
    if out.len() as u64 != entry.size {
        return Err(ArchiveError::Invalid("container entry size mismatch"));
    }
    if let Some(expected) = entry.cpio_checksum {
        let actual = out.iter().fold(0u32, |a, &b| a.wrapping_add(b as u32));
        if actual != expected {
            return Err(ArchiveError::Invalid("cpio entry checksum mismatch"));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- ar

pub fn is_ar(data: &[u8]) -> bool {
    data.starts_with(b"!<arch>\n") || data.starts_with(b"!<thin>\n")
}

fn parse_decimal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?.trim();
    if text.is_empty() {
        return Some(0);
    }
    text.parse().ok()
}

fn parse_octal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?.trim();
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

/// List an `ar` archive: System V/GNU variant (symbol table `/`
/// and string table `//` consumed, `/offset` long names, trailing
/// `/` stripped) and BSD variant (`#1/len` name prefix). A `.deb`
/// is an ar archive and lists as its three members; the nested
/// tar members are opened separately, not silently recursed.
pub fn list_ar(data: &[u8]) -> Result<Vec<ContainerEntry>> {
    if data.starts_with(b"!<thin>\n") {
        return Err(ArchiveError::Unsupported(
            "thin ar archive (members are external files, not in this image)",
        ));
    }
    if !data.starts_with(b"!<arch>\n") {
        return Err(ArchiveError::Invalid("not an ar archive"));
    }
    let mut entries = Vec::new();
    let mut string_table: &[u8] = &[];
    let mut pos = 8usize;
    while pos + 60 <= data.len() {
        let header = &data[pos..pos + 60];
        if &header[58..60] != b"`\n" {
            return Err(ArchiveError::Invalid("ar member header magic"));
        }
        let raw_name = std::str::from_utf8(&header[0..16])
            .map_err(|_| ArchiveError::Invalid("ar member name not UTF-8"))?
            .trim_end();
        let mtime = parse_decimal(&header[16..28]);
        let mode = parse_octal(&header[40..48]).map(|m| m as u32);
        let size =
            parse_decimal(&header[48..58]).ok_or(ArchiveError::Invalid("ar member size"))? as usize;
        let data_start = pos + 60;
        let data_end = data_start
            .checked_add(size)
            .filter(|&e| e <= data.len())
            .ok_or(ArchiveError::Invalid("ar member extends past end of file"))?;
        // Members are padded to an even boundary with '\n'.
        let next = data_end + (size & 1);

        if raw_name == "/" || raw_name == "/SYM64/" {
            // Symbol table: consumed, not a file entry.
        } else if raw_name == "//" {
            string_table = &data[data_start..data_end];
        } else {
            let (name, extents, entry_size) = if let Some(rest) = raw_name.strip_prefix("#1/") {
                // BSD: first `rest` bytes of the member are the name.
                let name_len: usize = rest
                    .parse()
                    .map_err(|_| ArchiveError::Invalid("ar BSD name length"))?;
                if name_len > size || name_len > MAX_NAME_BYTES {
                    return Err(ArchiveError::Invalid("ar BSD name length"));
                }
                let name =
                    String::from_utf8_lossy(&data[data_start..data_start + name_len]).into_owned();
                (
                    name,
                    vec![(data_start + name_len, size - name_len)],
                    (size - name_len) as u64,
                )
            } else if let Some(rest) = raw_name.strip_prefix('/') {
                // GNU long name: offset into the string table,
                // terminated by "/\n" (or end of table).
                let offset: usize = rest
                    .parse()
                    .map_err(|_| ArchiveError::Invalid("ar long-name offset"))?;
                let tail = string_table.get(offset..).ok_or(ArchiveError::Invalid(
                    "ar long-name offset past string table",
                ))?;
                let end = tail
                    .windows(2)
                    .position(|w| w == b"/\n")
                    .unwrap_or(tail.len().min(MAX_NAME_BYTES));
                if end > MAX_NAME_BYTES {
                    return Err(ArchiveError::Invalid("ar member name too long"));
                }
                (
                    String::from_utf8_lossy(&tail[..end]).into_owned(),
                    vec![(data_start, size)],
                    size as u64,
                )
            } else {
                (
                    raw_name.trim_end_matches('/').to_string(),
                    vec![(data_start, size)],
                    size as u64,
                )
            };
            if name.is_empty() || name.len() > MAX_NAME_BYTES {
                return Err(ArchiveError::Invalid("ar member name"));
            }
            entries.push(ContainerEntry {
                name,
                size: entry_size,
                is_dir: false,
                modified_unix: mtime.map(|m| m as i64),
                mode,
                link_target: None,
                extents,
                cpio_checksum: None,
                detail: "ar member".into(),
            });
            if entries.len() > MAX_CONTAINER_ENTRIES {
                return Err(ArchiveError::LimitExceeded(format!(
                    "more than {MAX_CONTAINER_ENTRIES} entries; refusing possible decompression bomb"
                )));
            }
        }
        pos = next;
    }
    if pos != data.len() && data[pos..].iter().any(|&b| b != b'\n' && b != 0) {
        return Err(ArchiveError::Invalid("ar trailing garbage"));
    }
    Ok(entries)
}

// ---------------------------------------------------------------- cpio

pub fn is_cpio(data: &[u8]) -> bool {
    data.starts_with(b"070701") || data.starts_with(b"070702") || data.starts_with(b"070707")
}

fn hex_field(field: &[u8]) -> Result<u64> {
    let text = std::str::from_utf8(field)
        .map_err(|_| ArchiveError::Invalid("cpio header field not ASCII"))?;
    u64::from_str_radix(text, 16).map_err(|_| ArchiveError::Invalid("cpio header field"))
}

/// List a cpio archive: newc (`070701`), newc with checksum
/// (`070702`, verified on read), and odc (`070707`, octal
/// fields). The old binary format is refused by name. Hardlink
/// entries with no data of their own say so in `detail` instead
/// of pretending to be empty files.
pub fn list_cpio(data: &[u8]) -> Result<Vec<ContainerEntry>> {
    if data.starts_with(b"070701") || data.starts_with(b"070702") {
        list_cpio_newc(data)
    } else if data.starts_with(b"070707") {
        list_cpio_odc(data)
    } else {
        Err(ArchiveError::Invalid("not a cpio archive"))
    }
}

fn cpio_entry(
    name: String,
    mode: u32,
    mtime: i64,
    size: u64,
    nlink: u64,
    extents: Vec<(usize, usize)>,
    checksum: Option<u32>,
    data: &[u8],
) -> ContainerEntry {
    let kind = mode & 0o170000;
    let is_dir = kind == 0o040000;
    let mut detail = String::new();
    let link_target = if kind == 0o120000 {
        let (off, len) = extents.first().copied().unwrap_or((0, 0));
        Some(
            String::from_utf8_lossy(data.get(off..off + len).unwrap_or(&[]))
                .trim_end_matches('\0')
                .to_string(),
        )
    } else {
        None
    };
    if kind != 0o100000 && !is_dir && link_target.is_none() && kind != 0 {
        detail = format!("special file (mode {mode:06o}); lists only");
    }
    if nlink > 1 && size == 0 && kind == 0o100000 {
        detail = "hardlink; data carried by another entry".into();
    }
    ContainerEntry {
        name,
        size,
        is_dir,
        modified_unix: Some(mtime),
        mode: Some(mode),
        link_target,
        extents,
        cpio_checksum: checksum,
        detail,
    }
}

fn list_cpio_newc(data: &[u8]) -> Result<Vec<ContainerEntry>> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    loop {
        if pos + 110 > data.len() {
            return Err(ArchiveError::Invalid("cpio header truncated"));
        }
        let header = &data[pos..pos + 110];
        let with_crc = &header[0..6] == b"070702";
        if !with_crc && &header[0..6] != b"070701" {
            return Err(ArchiveError::Invalid("cpio magic"));
        }
        let field = |i: usize| hex_field(&header[6 + i * 8..6 + (i + 1) * 8]);
        let mode = field(1)? as u32;
        let nlink = field(4)?;
        let mtime = field(5)? as i64;
        let size = field(6)?;
        let namesize = field(11)? as usize;
        let checksum = if with_crc {
            Some(field(12)? as u32)
        } else {
            None
        };
        if namesize == 0 || namesize > MAX_NAME_BYTES {
            return Err(ArchiveError::Invalid("cpio name size"));
        }
        let name_start = pos + 110;
        let name_end = name_start
            .checked_add(namesize)
            .filter(|&e| e <= data.len())
            .ok_or(ArchiveError::Invalid("cpio name truncated"))?;
        let name = String::from_utf8_lossy(&data[name_start..name_end])
            .trim_end_matches('\0')
            .to_string();
        // Name and data are each padded to a 4-byte boundary.
        let data_start = name_end + ((4 - (name_end % 4)) % 4);
        let data_end = data_start
            .checked_add(size as usize)
            .filter(|&e| e <= data.len())
            .ok_or(ArchiveError::Invalid("cpio data extends past end of file"))?;
        if name == "TRAILER!!!" {
            break;
        }
        if name.is_empty() {
            return Err(ArchiveError::Invalid("cpio entry name"));
        }
        entries.push(cpio_entry(
            name,
            mode,
            mtime,
            size,
            nlink,
            vec![(data_start, size as usize)],
            checksum,
            data,
        ));
        if entries.len() > MAX_CONTAINER_ENTRIES {
            return Err(ArchiveError::LimitExceeded(format!(
                "more than {MAX_CONTAINER_ENTRIES} entries; refusing possible decompression bomb"
            )));
        }
        pos = data_end + ((4 - (data_end % 4)) % 4);
    }
    Ok(entries)
}

fn list_cpio_odc(data: &[u8]) -> Result<Vec<ContainerEntry>> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    loop {
        if pos + 76 > data.len() {
            return Err(ArchiveError::Invalid("cpio header truncated"));
        }
        let header = &data[pos..pos + 76];
        if &header[0..6] != b"070707" {
            return Err(ArchiveError::Invalid("cpio magic"));
        }
        let field = |start: usize, len: usize| -> Result<u64> {
            parse_octal(&header[start..start + len])
                .ok_or(ArchiveError::Invalid("cpio header field"))
        };
        let mode = field(18, 6)? as u32;
        let nlink = field(30, 6)?;
        let mtime = field(48, 11)? as i64;
        let namesize = field(59, 6)? as usize;
        let size = field(65, 11)?;
        if namesize == 0 || namesize > MAX_NAME_BYTES {
            return Err(ArchiveError::Invalid("cpio name size"));
        }
        let name_start = pos + 76;
        let name_end = name_start
            .checked_add(namesize)
            .filter(|&e| e <= data.len())
            .ok_or(ArchiveError::Invalid("cpio name truncated"))?;
        let name = String::from_utf8_lossy(&data[name_start..name_end])
            .trim_end_matches('\0')
            .to_string();
        let data_end = name_end
            .checked_add(size as usize)
            .filter(|&e| e <= data.len())
            .ok_or(ArchiveError::Invalid("cpio data extends past end of file"))?;
        if name == "TRAILER!!!" {
            break;
        }
        if name.is_empty() {
            return Err(ArchiveError::Invalid("cpio entry name"));
        }
        entries.push(cpio_entry(
            name,
            mode,
            mtime,
            size,
            nlink,
            vec![(name_end, size as usize)],
            None,
            data,
        ));
        if entries.len() > MAX_CONTAINER_ENTRIES {
            return Err(ArchiveError::LimitExceeded(format!(
                "more than {MAX_CONTAINER_ENTRIES} entries; refusing possible decompression bomb"
            )));
        }
        pos = data_end;
    }
    Ok(entries)
}

// ---------------------------------------------------------------- ISO 9660

const SECTOR: usize = 2048;

pub fn is_iso(data: &[u8]) -> bool {
    data.len() >= 17 * SECTOR
        && &data[16 * SECTOR + 1..16 * SECTOR + 6] == b"CD001"
        && matches!(data[16 * SECTOR], 0 | 1 | 2)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's
/// algorithm), for ISO recording dates.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn iso_date(bytes: &[u8]) -> Option<i64> {
    if bytes.len() < 7 {
        return None;
    }
    let (year, month, day) = (1900 + bytes[0] as i64, bytes[1] as i64, bytes[2] as i64);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let secs = days_from_civil(year, month, day) * 86_400
        + bytes[3] as i64 * 3600
        + bytes[4] as i64 * 60
        + bytes[5] as i64;
    // Byte 6: GMT offset in 15-minute intervals from -48..=+52,
    // stored signed; local time = GMT + offset.
    Some(secs - bytes[6] as i8 as i64 * 900)
}

struct IsoTree {
    root_extent: u32,
    root_size: u32,
    joliet: bool,
    volume_id: String,
}

fn parse_volume_descriptors(data: &[u8]) -> Result<(IsoTree, Option<IsoTree>)> {
    let mut primary: Option<IsoTree> = None;
    let mut joliet: Option<IsoTree> = None;
    for sector in 16..64 {
        let base = sector * SECTOR;
        if base + SECTOR > data.len() {
            break;
        }
        let vd = &data[base..base + SECTOR];
        if &vd[1..6] != b"CD001" {
            break;
        }
        match vd[0] {
            255 => break,
            1 | 2 => {
                let logical_block = u16::from_le_bytes([vd[128], vd[129]]);
                if logical_block as usize != SECTOR {
                    return Err(ArchiveError::Unsupported(
                        "ISO logical block size other than 2048",
                    ));
                }
                let root = &vd[156..156 + 34];
                let tree = IsoTree {
                    root_extent: u32::from_le_bytes(root[2..6].try_into().unwrap()),
                    root_size: u32::from_le_bytes(root[10..14].try_into().unwrap()),
                    joliet: vd[0] == 2,
                    volume_id: String::from_utf8_lossy(&vd[40..72]).trim().to_string(),
                };
                if vd[0] == 1 {
                    primary = Some(tree);
                } else if vd[88] == b'%' && vd[89] == b'/' && matches!(vd[90], b'@' | b'C' | b'E') {
                    joliet = Some(tree);
                }
            }
            _ => {}
        }
    }
    let primary = primary.ok_or(ArchiveError::Invalid("ISO primary volume descriptor"))?;
    Ok((primary, joliet))
}

/// Rock Ridge system-use fields we honor: `NM` (alternate name,
/// with CONTINUE flag), `PX` (POSIX mode). Everything else is
/// skipped by length; malformed fields stop the walk for that
/// record rather than failing the whole image.
fn rock_ridge(record: &[u8], name_len: usize) -> (Option<String>, Option<u32>) {
    let mut pos = 33 + name_len + if name_len % 2 == 0 { 1 } else { 0 };
    let mut nm = String::new();
    let mut mode = None;
    while pos + 4 <= record.len() {
        let sig = &record[pos..pos + 2];
        let len = record[pos + 2] as usize;
        if len < 4 || pos + len > record.len() {
            break;
        }
        let body = &record[pos + 4..pos + len];
        match sig {
            b"NM" if !body.is_empty() => {
                // Flags: 1=CONTINUE, 2=CURRENT, 4=PARENT.
                if body[0] & 0b110 == 0 {
                    nm.push_str(&String::from_utf8_lossy(&body[1..]));
                }
            }
            b"PX" if body.len() >= 8 => {
                mode = Some(u32::from_le_bytes(body[0..4].try_into().unwrap()));
            }
            b"ST" => break,
            _ => {}
        }
        pos += len;
    }
    (if nm.is_empty() { None } else { Some(nm) }, mode)
}

fn walk_iso_dir(
    data: &[u8],
    extent: u32,
    size: u32,
    prefix: &str,
    joliet: bool,
    depth: usize,
    entries: &mut Vec<ContainerEntry>,
    visited: &mut std::collections::HashSet<u32>,
) -> Result<()> {
    if depth > MAX_ISO_DEPTH {
        return Err(ArchiveError::Invalid("ISO directory nesting too deep"));
    }
    if !visited.insert(extent) {
        return Err(ArchiveError::Invalid("ISO directory extent cycle"));
    }
    let start = extent as usize * SECTOR;
    let end = start
        .checked_add(size as usize)
        .filter(|&e| e <= data.len())
        .ok_or(ArchiveError::Invalid("ISO directory extent out of bounds"))?;
    let mut pos = start;
    while pos < end {
        let record_len = data[pos] as usize;
        if record_len == 0 {
            // Padding to the next sector boundary.
            pos = (pos / SECTOR + 1) * SECTOR;
            continue;
        }
        if record_len < 34 || pos + record_len > end {
            return Err(ArchiveError::Invalid("ISO directory record length"));
        }
        let record = &data[pos..pos + record_len];
        let entry_extent = u32::from_le_bytes(record[2..6].try_into().unwrap());
        let entry_size = u32::from_le_bytes(record[10..14].try_into().unwrap());
        let flags = record[25];
        let name_len = record[32] as usize;
        if 33 + name_len > record_len {
            return Err(ArchiveError::Invalid("ISO directory record name"));
        }
        let raw_name = &record[33..33 + name_len];
        pos += record_len;
        if raw_name == [0] || raw_name == [1] {
            continue; // "." and ".."
        }
        let (rr_name, rr_mode) = if joliet {
            (None, None)
        } else {
            rock_ridge(record, name_len)
        };
        let name = if let Some(rr) = rr_name {
            rr
        } else if joliet {
            let units: Vec<u16> = raw_name
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            let text = String::from_utf8_lossy(raw_name).into_owned();
            // Strip the ";version" suffix and a trailing dot
            // left by extension-less names ("README.;1").
            let base = text.split(';').next().unwrap_or(&text);
            base.strip_suffix('.').unwrap_or(base).to_string()
        };
        if name.is_empty() || name.len() > MAX_NAME_BYTES {
            return Err(ArchiveError::Invalid("ISO entry name"));
        }
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let is_dir = flags & 0x02 != 0;
        let multi_extent = flags & 0x80 != 0;
        if is_dir {
            entries.push(ContainerEntry {
                name: path.clone(),
                size: 0,
                is_dir: true,
                modified_unix: iso_date(&record[18..25]),
                mode: rr_mode,
                link_target: None,
                extents: Vec::new(),
                cpio_checksum: None,
                detail: if joliet {
                    "Joliet directory"
                } else {
                    "ISO directory"
                }
                .into(),
            });
            walk_iso_dir(
                data,
                entry_extent,
                entry_size,
                &path,
                joliet,
                depth + 1,
                entries,
                visited,
            )?;
        } else {
            let data_start = entry_extent as usize * SECTOR;
            let data_end = data_start
                .checked_add(entry_size as usize)
                .filter(|&e| e <= data.len())
                .ok_or(ArchiveError::Invalid("ISO file extent out of bounds"))?;
            let _ = data_end;
            // Consecutive records with the same path and the
            // multi-extent flag are one file in several extents.
            if let Some(prev) = entries.last_mut() {
                if prev.name == path && prev.detail.contains("multi-extent") && !prev.is_dir {
                    prev.extents.push((data_start, entry_size as usize));
                    prev.size += entry_size as u64;
                    if !multi_extent {
                        prev.detail = "ISO file (multi-extent)".into();
                    }
                    continue;
                }
            }
            entries.push(ContainerEntry {
                name: path,
                size: entry_size as u64,
                is_dir: false,
                modified_unix: iso_date(&record[18..25]),
                mode: rr_mode,
                link_target: None,
                extents: vec![(data_start, entry_size as usize)],
                cpio_checksum: None,
                detail: if multi_extent {
                    "ISO file (multi-extent, more follows)".into()
                } else if joliet {
                    "Joliet file".into()
                } else {
                    "ISO file".into()
                },
            });
        }
        if entries.len() > MAX_CONTAINER_ENTRIES {
            return Err(ArchiveError::LimitExceeded(format!(
                "more than {MAX_CONTAINER_ENTRIES} entries; refusing possible decompression bomb"
            )));
        }
    }
    Ok(())
}

/// List an ISO 9660 image. The Joliet tree (long Unicode names)
/// is preferred when present; otherwise the primary tree with
/// Rock Ridge `NM` names / `PX` modes when recorded. El Torito
/// boot images and UDF are not interpreted: a UDF-only image has
/// no primary descriptor and is refused as such.
pub fn list_iso(data: &[u8]) -> Result<Vec<ContainerEntry>> {
    if !is_iso(data) {
        return Err(ArchiveError::Invalid("not an ISO 9660 image"));
    }
    let (primary, joliet) = parse_volume_descriptors(data)?;
    let tree = joliet.as_ref().unwrap_or(&primary);
    let mut entries = Vec::new();
    let mut visited = std::collections::HashSet::new();
    walk_iso_dir(
        data,
        tree.root_extent,
        tree.root_size,
        "",
        tree.joliet,
        0,
        &mut entries,
        &mut visited,
    )?;
    if !primary.volume_id.is_empty() {
        if let Some(first) = entries.first_mut() {
            first.detail = format!("{} · volume {}", first.detail, primary.volume_id);
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ar_member(name: &str, mtime: u64, mode: u32, data: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "{name:<16}{mtime:<12}{:<6}{:<6}{mode:<8o}{:<10}`\n",
            0,
            0,
            data.len()
        )
        .into_bytes();
        assert_eq!(out.len(), 60);
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(b'\n');
        }
        out
    }

    #[test]
    fn ar_gnu_bsd_and_deb_shape() {
        let mut img = b"!<arch>\n".to_vec();
        img.extend(ar_member("/", 0, 0o100644, &[0u8; 8])); // symbol table
        img.extend(ar_member(
            "//",
            0,
            0o100644,
            b"very-long-member-name.txt/\n",
        ));
        img.extend(ar_member(
            "debian-binary/",
            1_700_000_000,
            0o100644,
            b"2.0\n",
        ));
        img.extend(ar_member("/0", 1_700_000_001, 0o100755, b"hello"));
        // BSD long name
        let bsd_data = b"bsd-name.txtcontents!";
        img.extend(ar_member("#1/12", 5, 0o100644, bsd_data));
        let entries = list_ar(&img).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "debian-binary");
        assert_eq!(read_container_entry(&img, &entries[0]).unwrap(), b"2.0\n");
        assert_eq!(entries[1].name, "very-long-member-name.txt");
        assert_eq!(entries[1].mode, Some(0o100755));
        assert_eq!(read_container_entry(&img, &entries[1]).unwrap(), b"hello");
        assert_eq!(entries[2].name, "bsd-name.txt");
        assert_eq!(
            read_container_entry(&img, &entries[2]).unwrap(),
            b"contents!"
        );
        assert!(list_ar(b"!<thin>\n").is_err());
        assert!(list_ar(b"!<arch>\ngarbage").is_err());
        let mut truncated = img.clone();
        truncated.truncate(img.len() - 3);
        assert!(list_ar(&truncated).is_err());
    }

    fn cpio_newc(name: &str, mode: u32, data: &[u8], crc: bool) -> Vec<u8> {
        let namesize = name.len() + 1;
        let checksum: u32 = data.iter().fold(0u32, |a, &b| a.wrapping_add(b as u32));
        let mut out = format!(
            "{}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}{:08x}",
            if crc { "070702" } else { "070701" },
            1, // ino
            mode,
            0, // uid
            0, // gid
            1, // nlink
            1_700_000_000u64,
            data.len(),
            0,
            0,
            0,
            0,
            namesize,
            if crc { checksum } else { 0 },
        )
        .into_bytes();
        assert_eq!(out.len(), 110);
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        while out.len() % 4 != 0 {
            out.push(0);
        }
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
        out
    }

    #[test]
    fn cpio_newc_crc_links_and_trailer() {
        let mut img = cpio_newc("etc", 0o040755, &[], false);
        img.extend(cpio_newc("etc/hostname", 0o100644, b"crabby\n", true));
        img.extend(cpio_newc("etc/link", 0o120777, b"hostname", false));
        img.extend(cpio_newc("TRAILER!!!", 0, &[], false));
        img.extend_from_slice(&[0u8; 512]);
        let entries = list_cpio(&img).unwrap();
        assert_eq!(entries.len(), 3);
        assert!(entries[0].is_dir);
        assert_eq!(
            read_container_entry(&img, &entries[1]).unwrap(),
            b"crabby\n"
        );
        assert_eq!(entries[2].link_target.as_deref(), Some("hostname"));
        assert!(entries[2].is_link());
        // Corrupt the checksummed data: read must refuse.
        let mut bad = img.clone();
        let off = entries[1].extents[0].0;
        bad[off] ^= 0xFF;
        assert!(read_container_entry(&bad, &entries[1]).is_err());
        assert!(list_cpio(b"070701short").is_err());
    }

    #[test]
    fn cpio_odc() {
        let name = "file.txt";
        let data = b"odc!";
        let mut img = format!(
            "070707{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}",
            1,
            0o100644,
            0,
            0,
            1,
            0,
            0,
            1_700_000_000u64,
            name.len() + 1,
            data.len()
        )
        .into_bytes();
        assert_eq!(img.len(), 76);
        img.extend_from_slice(name.as_bytes());
        img.push(0);
        img.extend_from_slice(data);
        img.extend(
            format!(
                "070707{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}",
                0, 0, 0, 0, 1, 0, 0, 0, 11, 0
            )
            .into_bytes(),
        );
        img.extend_from_slice(b"TRAILER!!!\0");
        let entries = list_cpio(&img).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(read_container_entry(&img, &entries[0]).unwrap(), b"odc!");
    }

    /// Build a minimal ISO: primary tree with one dir + file
    /// (Rock Ridge NM on the file), Joliet tree with a Unicode
    /// name. Synthetic fixture, constructed byte by byte.
    fn iso_record(extent: u32, size: u32, flags: u8, name: &[u8], rr: &[u8]) -> Vec<u8> {
        let mut len = 33 + name.len() + if name.len() % 2 == 0 { 1 } else { 0 } + rr.len();
        if len % 2 == 1 {
            len += 1;
        }
        let mut rec = vec![0u8; len];
        rec[0] = len as u8;
        rec[2..6].copy_from_slice(&extent.to_le_bytes());
        rec[6..10].copy_from_slice(&extent.to_be_bytes());
        rec[10..14].copy_from_slice(&size.to_le_bytes());
        rec[14..18].copy_from_slice(&size.to_be_bytes());
        rec[18..25].copy_from_slice(&[124, 6, 15, 12, 0, 0, 0]); // 2024-06-15 12:00 GMT
        rec[25] = flags;
        rec[28..32].copy_from_slice(&1u32.to_le_bytes());
        rec[32] = name.len() as u8;
        rec[33..33 + name.len()].copy_from_slice(name);
        let rr_start = 33 + name.len() + if name.len() % 2 == 0 { 1 } else { 0 };
        rec[rr_start..rr_start + rr.len()].copy_from_slice(rr);
        rec
    }

    fn iso_fixture(joliet: bool) -> Vec<u8> {
        // Sectors: 16 primary VD, 17 supplementary/terminator,
        // 18 terminator, 20 root dir, 21 subdir, 22 file data,
        // 23 joliet root.
        let mut img = vec![0u8; 24 * SECTOR];
        let vd = |img: &mut [u8], sector: usize, kind: u8, root_extent: u32, joliet_esc: bool| {
            let base = sector * SECTOR;
            img[base] = kind;
            img[base + 1..base + 6].copy_from_slice(b"CD001");
            img[base + 6] = 1;
            img[base + 40..base + 47].copy_from_slice(b"CRABBY ");
            img[base + 128..base + 130].copy_from_slice(&2048u16.to_le_bytes());
            if joliet_esc {
                img[base + 88..base + 91].copy_from_slice(b"%/@");
            }
            let root = iso_record(root_extent, SECTOR as u32, 2, &[0], &[]);
            img[base + 156..base + 156 + root.len()].copy_from_slice(&root);
        };
        vd(&mut img, 16, 1, 20, false);
        if joliet {
            vd(&mut img, 17, 2, 23, true);
            vd(&mut img, 18, 255, 0, false);
        } else {
            vd(&mut img, 17, 255, 0, false);
        }
        // Primary root: ".", "..", DOCS dir, README.TXT;1 with RR NM.
        let mut nm = vec![b'N', b'M', 0, 1, 0];
        nm.extend_from_slice(b"Read Me.txt");
        nm[2] = nm.len() as u8;
        let mut root = Vec::new();
        root.extend(iso_record(20, SECTOR as u32, 2, &[0], &[]));
        root.extend(iso_record(20, SECTOR as u32, 2, &[1], &[]));
        root.extend(iso_record(21, SECTOR as u32, 2, b"DOCS", &[]));
        root.extend(iso_record(22, 5, 0, b"README.TXT;1", &nm));
        img[20 * SECTOR..20 * SECTOR + root.len()].copy_from_slice(&root);
        let mut sub = Vec::new();
        sub.extend(iso_record(21, SECTOR as u32, 2, &[0], &[]));
        sub.extend(iso_record(20, SECTOR as u32, 2, &[1], &[]));
        sub.extend(iso_record(22, 5, 0, b"INNER.TXT;1", &[]));
        img[21 * SECTOR..21 * SECTOR + sub.len()].copy_from_slice(&sub);
        img[22 * SECTOR..22 * SECTOR + 5].copy_from_slice(b"hello");
        // Joliet root: one Unicode-named file.
        let jname: Vec<u8> = "caf\u{e9}.txt"
            .encode_utf16()
            .flat_map(|u| u.to_be_bytes())
            .collect();
        let mut jroot = Vec::new();
        jroot.extend(iso_record(23, SECTOR as u32, 2, &[0], &[]));
        jroot.extend(iso_record(23, SECTOR as u32, 2, &[1], &[]));
        jroot.extend(iso_record(22, 5, 0, &jname, &[]));
        img[23 * SECTOR..23 * SECTOR + jroot.len()].copy_from_slice(&jroot);
        img
    }

    #[test]
    fn iso_primary_rock_ridge_and_joliet() {
        let img = iso_fixture(false);
        assert!(is_iso(&img));
        let entries = list_iso(&img).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["DOCS", "DOCS/INNER.TXT", "Read Me.txt"]);
        assert!(entries[0].is_dir);
        assert_eq!(read_container_entry(&img, &entries[2]).unwrap(), b"hello");
        assert_eq!(entries[2].modified_unix, Some(1_718_452_800)); // 2024-06-15T12:00Z
                                                                   // Joliet tree is preferred when present.
        let img = iso_fixture(true);
        let entries = list_iso(&img).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "caf\u{e9}.txt");
        assert_eq!(read_container_entry(&img, &entries[0]).unwrap(), b"hello");
        assert!(!is_iso(b"not an iso"));
        assert!(list_iso(&img[..20 * SECTOR]).is_err());
    }
}

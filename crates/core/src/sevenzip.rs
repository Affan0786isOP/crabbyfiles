//! 7z archive reader, std only. No writer.
//!
//! Supported:
//! - Signature header and next-header CRC-32 verification
//! - Plain and encoded (compressed) headers
//! - Main streams info: pack/unpack/substreams info, folder coder chains
//!   (linear chains of single-input/single-output coders), solid folders
//!   with multiple files via substream sizes
//! - Files info: names (UTF-16LE), empty-stream/empty-file/anti items,
//!   creation/access/modification times (FILETIME), Windows attributes
//!   (including the Unix mode stored in the high 16 bits)
//! - Coders: Copy (stored), LZMA and LZMA2 (via [`crate::lzma`],
//!   including compressed chunks and encoded headers, so archives
//!   created at default settings list and extract), Deflate (via
//!   [`crate::archive::inflate`]), BZip2 (via [`crate::bzip2`]),
//!   Delta filter
//! - Per-file and per-folder CRC-32 verification when digests are present
//!
//! Not supported, reported as [`ArchiveError::Unsupported`] rather than
//! guessed at: PPMD, BCJ/BCJ2 and other branch filters,
//! AES-256 encryption, external (out-of-band) folder/name data, and
//! non-linear coder graphs such as BCJ2.
//!
//! Extraction is zip-slip safe via [`crate::archive::safe_join`]; anti
//! items (deletion markers) are skipped.

use std::collections::HashSet;
#[cfg(any(unix, test))]
use std::fs;
use std::path::{Path, PathBuf};

use crate::archive::{
    crc32, create_contained_dir, inflate_capped, prepare_dest, safe_join, write_contained_file,
    ArchiveError, ExtractionBudget, Result,
};
use crate::lzma::{decode_lzma, decode_lzma2, LzmaProps};

const SIGNATURE: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];
const MAX_FILES: u64 = 1 << 24;
const MAX_FOLDERS: u64 = 1 << 20;

// Header/structure IDs from the 7z format specification.
const K_END: u8 = 0x00;
const K_HEADER: u8 = 0x01;
const K_ARCHIVE_PROPERTIES: u8 = 0x02;
const K_MAIN_STREAMS_INFO: u8 = 0x04;
const K_FILES_INFO: u8 = 0x05;
const K_PACK_INFO: u8 = 0x06;
const K_UNPACK_INFO: u8 = 0x07;
const K_SUB_STREAMS_INFO: u8 = 0x08;
const K_SIZE: u8 = 0x09;
const K_CRC: u8 = 0x0A;
const K_FOLDER: u8 = 0x0B;
const K_CODERS_UNPACK_SIZE: u8 = 0x0C;
const K_NUM_UNPACK_STREAM: u8 = 0x0D;
const K_EMPTY_STREAM: u8 = 0x0E;
const K_EMPTY_FILE: u8 = 0x0F;
const K_ANTI: u8 = 0x10;
const K_NAME: u8 = 0x11;
const K_CTIME: u8 = 0x12;
const K_ATIME: u8 = 0x13;
const K_MTIME: u8 = 0x14;
const K_WIN_ATTRIB: u8 = 0x15;
const K_ENCODED_HEADER: u8 = 0x17;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SevenZipEntry {
    /// Name with `\` normalized to `/`.
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    /// Anti item: marks a file for deletion in incremental archives.
    pub is_anti: bool,
    pub mtime_unix: Option<i64>,
    pub crc32: Option<u32>,
    /// Windows attributes; high 16 bits may hold a Unix mode.
    pub attrib: Option<u32>,
    pub has_stream: bool,
    /// Coder chain for this entry's folder, e.g. `LZMA2`,
    /// `Delta+LZMA`, `AES-256+LZMA2`; `Stored (empty)` for
    /// empty-stream entries. Listing-depth: what a user sees in
    /// the Method column, never a bare format name.
    pub method: String,
    /// Exact packed size when the folder holds only this entry;
    /// `None` for solid folders, where per-entry packed size does
    /// not exist (see `folder_packed_size`) — never apportioned
    /// or invented.
    pub packed_size: Option<u64>,
    /// Packed size of the whole folder this entry lives in.
    pub folder_packed_size: Option<u64>,
    /// Folder holds more than one file (solid archive).
    pub solid: bool,
    /// Folder's coder chain includes AES-256: the entry lists,
    /// but reading it needs a password (unsupported today).
    pub encrypted: bool,
    folder_index: Option<usize>,
    offset_in_folder: u64,
}

pub fn is_7z(data: &[u8]) -> bool {
    data.len() >= 32 && data[..6] == SIGNATURE
}

// ---------- cursor ----------

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn byte(&mut self) -> Result<u8> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or(ArchiveError::Invalid("7z truncated"))?;
        self.pos += 1;
        Ok(b)
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.data.len())
            .ok_or(ArchiveError::Invalid("7z truncated"))?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u32le(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    fn u64le(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.bytes(8)?.try_into().unwrap()))
    }
    /// 7z variable-length UINT64: leading ones in the first byte count
    /// the extra little-endian bytes; remaining bits are the high part.
    fn vint(&mut self) -> Result<u64> {
        let first = self.byte()?;
        if first < 0x80 {
            return Ok(first as u64);
        }
        let mut mask = 0x80u8;
        let mut value: u64 = 0;
        for i in 0..8 {
            if first & mask == 0 {
                value |= ((first & (mask - 1)) as u64) << (8 * i);
                return Ok(value);
            }
            value |= (self.byte()? as u64) << (8 * i);
            mask >>= 1;
        }
        Ok(value)
    }
    fn bitset(&mut self, count: usize) -> Result<Vec<bool>> {
        let bytes = self.bytes(count.div_ceil(8))?;
        Ok((0..count)
            .map(|i| bytes[i / 8] & (0x80 >> (i % 8)) != 0)
            .collect())
    }
    /// "All defined" byte, followed by a bitset when not all defined.
    fn defined_bitset(&mut self, count: usize) -> Result<Vec<bool>> {
        if self.byte()? != 0 {
            Ok(vec![true; count])
        } else {
            self.bitset(count)
        }
    }
    fn digests(&mut self, count: usize) -> Result<Vec<Option<u32>>> {
        let defined = self.defined_bitset(count)?;
        let mut out = Vec::with_capacity(count);
        for d in defined {
            out.push(if d { Some(self.u32le()?) } else { None });
        }
        Ok(out)
    }
}

// ---------- streams info ----------

#[derive(Clone, Debug)]
struct Coder {
    id: Vec<u8>,
    num_in: u64,
    num_out: u64,
    props: Vec<u8>,
}

#[derive(Clone, Debug)]
struct Folder {
    coders: Vec<Coder>,
    bind_pairs: Vec<(u64, u64)>, // (in stream, out stream)
    packed_in: Vec<u64>,
    /// Unpack size per output stream, in coder order.
    unpack_sizes: Vec<u64>,
    digest: Option<u32>,
}

impl Folder {
    fn total_in(&self) -> u64 {
        self.coders.iter().map(|c| c.num_in).sum()
    }
    fn total_out(&self) -> u64 {
        self.coders.iter().map(|c| c.num_out).sum()
    }
    /// Size of the folder's final (unbound) output stream.
    fn unpack_size(&self) -> u64 {
        let bound_out: HashSet<u64> = self.bind_pairs.iter().map(|&(_, o)| o).collect();
        for (i, size) in self.unpack_sizes.iter().enumerate() {
            if !bound_out.contains(&(i as u64)) {
                return *size;
            }
        }
        self.unpack_sizes.last().copied().unwrap_or(0)
    }
}

#[derive(Clone, Debug, Default)]
struct StreamsInfo {
    pack_pos: u64,
    pack_sizes: Vec<u64>,
    folders: Vec<Folder>,
    /// Substream count per folder (default 1).
    sub_num: Vec<u64>,
    /// Substream sizes per folder; filled with defaults after parsing.
    sub_sizes: Vec<Vec<u64>>,
    /// Substream digests per folder, when present.
    sub_digests: Vec<Vec<Option<u32>>>,
}

fn parse_folder(cur: &mut Cursor) -> Result<Folder> {
    let num_coders = cur.vint()?;
    if num_coders == 0 || num_coders > 64 {
        return Err(ArchiveError::Invalid("7z folder coder count"));
    }
    let mut coders = Vec::new();
    for _ in 0..num_coders {
        let flags = cur.byte()?;
        let id_len = (flags & 0x0F) as usize;
        if id_len == 0 {
            return Err(ArchiveError::Invalid("7z coder id empty"));
        }
        let id = cur.bytes(id_len)?.to_vec();
        let (num_in, num_out) = if flags & 0x10 != 0 {
            (cur.vint()?, cur.vint()?)
        } else {
            (1, 1)
        };
        let props = if flags & 0x20 != 0 {
            let n = cur.vint()? as usize;
            cur.bytes(n)?.to_vec()
        } else {
            Vec::new()
        };
        if flags & 0x80 != 0 {
            return Err(ArchiveError::Unsupported("7z coder alternative methods"));
        }
        coders.push(Coder {
            id,
            num_in,
            num_out,
            props,
        });
    }
    let folder = Folder {
        coders,
        bind_pairs: Vec::new(),
        packed_in: Vec::new(),
        unpack_sizes: Vec::new(),
        digest: None,
    };
    let total_in = folder.total_in();
    let total_out = folder.total_out();
    if total_out == 0 || total_in == 0 {
        return Err(ArchiveError::Invalid("7z folder stream counts"));
    }
    let mut bind_pairs = Vec::new();
    for _ in 0..total_out - 1 {
        bind_pairs.push((cur.vint()?, cur.vint()?));
    }
    let num_packed = total_in - (total_out - 1);
    let packed_in = if num_packed == 1 {
        let bound_in: HashSet<u64> = bind_pairs.iter().map(|&(i, _)| i).collect();
        let first = (0..total_in)
            .find(|i| !bound_in.contains(i))
            .ok_or(ArchiveError::Invalid("7z folder packed stream"))?;
        vec![first]
    } else {
        let mut v = Vec::new();
        for _ in 0..num_packed {
            v.push(cur.vint()?);
        }
        v
    };
    Ok(Folder {
        bind_pairs,
        packed_in,
        ..folder
    })
}

fn parse_streams_info(cur: &mut Cursor) -> Result<StreamsInfo> {
    let mut info = StreamsInfo::default();
    loop {
        match cur.byte()? {
            K_END => break,
            K_PACK_INFO => {
                info.pack_pos = cur.vint()?;
                let num_pack = cur.vint()?;
                if num_pack > MAX_FOLDERS * 4 {
                    return Err(ArchiveError::Invalid("7z pack stream count"));
                }
                loop {
                    match cur.byte()? {
                        K_END => break,
                        K_SIZE => {
                            for _ in 0..num_pack {
                                info.pack_sizes.push(cur.vint()?);
                            }
                        }
                        K_CRC => {
                            // Pack digests: verified implicitly via folder
                            // and file digests; parse and discard.
                            let _ = cur.digests(num_pack as usize)?;
                        }
                        _ => return Err(ArchiveError::Invalid("7z pack info id")),
                    }
                }
            }
            K_UNPACK_INFO => {
                if cur.byte()? != K_FOLDER {
                    return Err(ArchiveError::Invalid("7z unpack info missing folder"));
                }
                let num_folders = cur.vint()?;
                if num_folders > MAX_FOLDERS {
                    return Err(ArchiveError::Invalid("7z folder count"));
                }
                if cur.byte()? != 0 {
                    return Err(ArchiveError::Unsupported("7z external folder data"));
                }
                for _ in 0..num_folders {
                    info.folders.push(parse_folder(cur)?);
                }
                loop {
                    match cur.byte()? {
                        K_END => break,
                        K_CODERS_UNPACK_SIZE => {
                            for folder in &mut info.folders {
                                for _ in 0..folder.total_out() {
                                    folder.unpack_sizes.push(cur.vint()?);
                                }
                            }
                        }
                        K_CRC => {
                            let digests = cur.digests(info.folders.len())?;
                            for (folder, d) in info.folders.iter_mut().zip(digests) {
                                folder.digest = d;
                            }
                        }
                        _ => return Err(ArchiveError::Invalid("7z unpack info id")),
                    }
                }
            }
            K_SUB_STREAMS_INFO => {
                info.sub_num = vec![1; info.folders.len()];
                let mut sizes: Vec<Vec<u64>> = vec![Vec::new(); info.folders.len()];
                loop {
                    match cur.byte()? {
                        K_END => break,
                        K_NUM_UNPACK_STREAM => {
                            for n in &mut info.sub_num {
                                *n = cur.vint()?;
                            }
                        }
                        K_SIZE => {
                            for (i, &n) in info.sub_num.iter().enumerate() {
                                for _ in 0..n.saturating_sub(1) {
                                    sizes[i].push(cur.vint()?);
                                }
                            }
                        }
                        K_CRC => {
                            // Digests for every substream except folders
                            // with a single substream whose folder digest
                            // is already defined.
                            let mut digests: Vec<Vec<Option<u32>>> =
                                vec![Vec::new(); info.folders.len()];
                            let mut present: Vec<(usize, usize)> = Vec::new();
                            for (i, &n) in info.sub_num.iter().enumerate() {
                                for j in 0..n as usize {
                                    if n == 1 && info.folders[i].digest.is_some() {
                                        digests[i].push(info.folders[i].digest);
                                    } else {
                                        digests[i].push(None);
                                        present.push((i, j));
                                    }
                                }
                            }
                            let read = cur.digests(present.len())?;
                            for ((i, j), d) in present.into_iter().zip(read) {
                                digests[i][j] = d;
                            }
                            info.sub_digests = digests;
                        }
                        _ => return Err(ArchiveError::Invalid("7z substreams info id")),
                    }
                }
                info.sub_sizes = sizes;
            }
            _ => return Err(ArchiveError::Invalid("7z streams info id")),
        }
    }
    // Fill substream defaults.
    if info.sub_num.is_empty() {
        info.sub_num = vec![1; info.folders.len()];
    }
    if info.sub_sizes.is_empty() {
        info.sub_sizes = vec![Vec::new(); info.folders.len()];
    }
    for (i, folder) in info.folders.iter().enumerate() {
        let n = info.sub_num[i] as usize;
        let known: u64 = info.sub_sizes[i].iter().sum();
        let total = folder.unpack_size();
        if known > total {
            return Err(ArchiveError::Invalid("7z substream sizes exceed folder"));
        }
        while info.sub_sizes[i].len() < n {
            let last = info.sub_sizes[i].len() == n - 1;
            info.sub_sizes[i].push(if last { total - known } else { 0 });
        }
        if info.sub_digests.len() == info.folders.len() && info.sub_digests[i].len() < n {
            info.sub_digests[i].resize(n, None);
        }
    }
    Ok(info)
}

// ---------- coder execution ----------

fn coder_name(id: &[u8]) -> &'static str {
    match id {
        [0x03, 0x04, 0x01] => "PPMD compression in 7z",
        [0x04, 0x01, 0x09] => "Deflate64 compression in 7z",
        [0x03, 0x03, 0x01, 0x03] => "BCJ filter in 7z",
        [0x03, 0x03, 0x01, 0x1B] => "BCJ2 filter in 7z",
        [0x06, 0xF1, 0x07, 0x01] => "AES-256 encrypted 7z",
        _ => "7z coder",
    }
}

/// Human label for one coder id, for listings.
fn coder_label(id: &[u8]) -> String {
    match id {
        [0x00] => "Copy".into(),
        [0x03, 0x01, 0x01] => "LZMA".into(),
        [0x21] => "LZMA2".into(),
        [0x04, 0x01, 0x08] => "Deflate".into(),
        [0x04, 0x01, 0x09] => "Deflate64".into(),
        [0x04, 0x02, 0x02] => "bzip2".into(),
        [0x03] => "Delta".into(),
        [0x03, 0x04, 0x01] => "PPMD".into(),
        [0x03, 0x03, 0x01, 0x03] => "BCJ".into(),
        [0x03, 0x03, 0x01, 0x1B] => "BCJ2".into(),
        [0x06, 0xF1, 0x07, 0x01] => "AES-256".into(),
        other => format!(
            "coder {}",
            other.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ),
    }
}

fn apply_coder(coder: &Coder, input: &[u8], expected_size: u64) -> Result<Vec<u8>> {
    // Declared folder output is budget-checked before any coder runs
    // (bzip2/LZMA decoders are then bounded by their own expected-size
    // checks or, for bzip2, by this cap on the retained result).
    ExtractionBudget::default().check_single(expected_size, None)?;
    let out = match coder.id.as_slice() {
        [0x00] => input.to_vec(), // Copy
        [0x03, 0x01, 0x01] => {
            // LZMA; properties are lc/lp/pb byte + dictionary size.
            let props = LzmaProps::parse(&coder.props)?;
            decode_lzma(&props, input, Some(expected_size))?
        }
        [0x21] => {
            // LZMA2; the single property byte is the dictionary size.
            let dict_prop = coder.props.first().copied();
            let (out, consumed) = decode_lzma2(input, dict_prop, Some(expected_size))?;
            if consumed != input.len() {
                return Err(ArchiveError::Invalid("7z lzma2 trailing packed data"));
            }
            out
        }
        [0x04, 0x01, 0x08] => inflate_capped(input, expected_size)?, // Deflate
        // BZip2; the packed stream is a complete bzip2 stream (the
        // coder properties carry the block-size level, which the
        // stream header already states).
        [0x04, 0x02, 0x02] => crate::bzip2::decode_bzip2(input)?,
        [0x03] => {
            // Delta filter; props byte is delta-1.
            let delta = coder.props.first().copied().unwrap_or(0) as usize + 1;
            let mut out = Vec::with_capacity(input.len());
            for (i, &b) in input.iter().enumerate() {
                let prev = if i >= delta { out[i - delta] } else { 0 };
                out.push(b.wrapping_add(prev));
            }
            out
        }
        id => return Err(ArchiveError::Unsupported(coder_name(id))),
    };
    if out.len() as u64 != expected_size {
        return Err(ArchiveError::Invalid("7z coder output size mismatch"));
    }
    Ok(out)
}

/// Decode one folder's packed data through its coder chain.
fn decode_folder(folder: &Folder, packed: &[u8]) -> Result<Vec<u8>> {
    if folder.packed_in.len() != 1 {
        return Err(ArchiveError::Unsupported(
            "7z folder with multiple packed streams",
        ));
    }
    if folder
        .coders
        .iter()
        .any(|c| c.num_in != 1 || c.num_out != 1)
    {
        return Err(ArchiveError::Unsupported(
            "7z non-linear coder graph (e.g. BCJ2)",
        ));
    }
    // Stream indices: coder i owns in-stream i and out-stream i when all
    // coders are 1-in/1-out (indices assigned in coder order).
    let mut current_in = folder.packed_in[0];
    let mut data = packed.to_vec();
    let mut visited = 0;
    loop {
        let idx = current_in as usize;
        let coder = folder
            .coders
            .get(idx)
            .ok_or(ArchiveError::Invalid("7z coder stream index"))?;
        let expected = folder
            .unpack_sizes
            .get(idx)
            .copied()
            .ok_or(ArchiveError::Invalid("7z missing unpack size"))?;
        data = apply_coder(coder, &data, expected)?;
        visited += 1;
        match folder.bind_pairs.iter().find(|&&(_, o)| o == current_in) {
            Some(&(next_in, _)) => {
                if visited > folder.coders.len() {
                    return Err(ArchiveError::Invalid("7z coder chain cycle"));
                }
                current_in = next_in;
            }
            None => break,
        }
    }
    if visited != folder.coders.len() {
        return Err(ArchiveError::Invalid("7z coder chain disconnected"));
    }
    if let Some(expected) = folder.digest {
        let actual = crc32(&data);
        if actual != expected {
            return Err(ArchiveError::CrcMismatch { expected, actual });
        }
    }
    Ok(data)
}

/// Packed byte range of folder `index` within the archive, given the
/// streams info and the archive length. Packed data starts at
/// 32 + pack_pos; folders consume pack streams in order.
fn folder_packed_range(
    info: &StreamsInfo,
    index: usize,
    archive_len: usize,
) -> Result<(usize, usize)> {
    let mut pack_index = 0usize;
    let mut offset = 32u64 + info.pack_pos;
    for (i, folder) in info.folders.iter().enumerate() {
        let mut size = 0u64;
        for _ in 0..folder.packed_in.len() {
            size += info
                .pack_sizes
                .get(pack_index)
                .copied()
                .ok_or(ArchiveError::Invalid("7z pack sizes missing"))?;
            pack_index += 1;
        }
        if i == index {
            let start = usize::try_from(offset)
                .map_err(|_| ArchiveError::Invalid("7z pack offset overflow"))?;
            let end = start
                .checked_add(size as usize)
                .filter(|&e| e <= archive_len)
                .ok_or(ArchiveError::Invalid("7z packed data truncated"))?;
            return Ok((start, end));
        }
        offset += size;
    }
    Err(ArchiveError::Invalid("7z folder index"))
}

// ---------- files info ----------

#[derive(Default)]
struct FilesInfo {
    names: Vec<String>,
    empty_stream: Vec<bool>,
    empty_file: Vec<bool>,
    anti: Vec<bool>,
    mtime: Vec<Option<i64>>,
    attrib: Vec<Option<u32>>,
}

fn filetime_to_unix(ft: u64) -> Option<i64> {
    if ft == 0 {
        return None;
    }
    // 100ns ticks since 1601-01-01.
    Some((ft / 10_000_000) as i64 - 11_644_473_600)
}

fn parse_files_info(cur: &mut Cursor) -> Result<FilesInfo> {
    let num_files = cur.vint()?;
    if num_files > MAX_FILES {
        return Err(ArchiveError::Invalid("7z file count"));
    }
    let n = num_files as usize;
    let mut info = FilesInfo {
        names: vec![String::new(); n],
        empty_stream: vec![false; n],
        empty_file: vec![false; n],
        anti: vec![false; n],
        mtime: vec![None; n],
        attrib: vec![None; n],
    };
    loop {
        let id = cur.byte()?;
        if id == K_END {
            break;
        }
        let size = cur.vint()? as usize;
        let prop_end = cur
            .pos
            .checked_add(size)
            .filter(|&e| e <= cur.data.len())
            .ok_or(ArchiveError::Invalid("7z files info truncated"))?;
        match id {
            K_EMPTY_STREAM => info.empty_stream = cur.bitset(n)?,
            K_EMPTY_FILE | K_ANTI => {
                let count = info.empty_stream.iter().filter(|&&b| b).count();
                let bits = cur.bitset(count)?;
                let target = if id == K_EMPTY_FILE {
                    &mut info.empty_file
                } else {
                    &mut info.anti
                };
                let mut j = 0;
                for i in 0..n {
                    if info.empty_stream[i] {
                        target[i] = bits[j];
                        j += 1;
                    }
                }
            }
            K_NAME => {
                if cur.byte()? != 0 {
                    return Err(ArchiveError::Unsupported("7z external file names"));
                }
                for name in &mut info.names {
                    let mut units = Vec::new();
                    loop {
                        let lo = cur.byte()?;
                        let hi = cur.byte()?;
                        let unit = u16::from_le_bytes([lo, hi]);
                        if unit == 0 {
                            break;
                        }
                        units.push(unit);
                        if units.len() > 1 << 16 {
                            return Err(ArchiveError::Invalid("7z file name too long"));
                        }
                    }
                    *name = String::from_utf16_lossy(&units).replace('\\', "/");
                }
            }
            K_CTIME | K_ATIME | K_MTIME => {
                let defined = cur.defined_bitset(n)?;
                if cur.byte()? != 0 {
                    return Err(ArchiveError::Unsupported("7z external file times"));
                }
                for i in 0..n {
                    if defined[i] {
                        let ft = cur.u64le()?;
                        if id == K_MTIME {
                            info.mtime[i] = filetime_to_unix(ft);
                        }
                    }
                }
            }
            K_WIN_ATTRIB => {
                let defined = cur.defined_bitset(n)?;
                if cur.byte()? != 0 {
                    return Err(ArchiveError::Unsupported("7z external attributes"));
                }
                for i in 0..n {
                    if defined[i] {
                        info.attrib[i] = Some(cur.u32le()?);
                    }
                }
            }
            _ => {
                // Unknown property (including kDummy padding): skip.
            }
        }
        if cur.pos > prop_end {
            return Err(ArchiveError::Invalid("7z files info property overrun"));
        }
        cur.pos = prop_end;
    }
    Ok(info)
}

// ---------- archive assembly ----------

struct Parsed {
    streams: Option<StreamsInfo>,
    entries: Vec<SevenZipEntry>,
}

fn parse_header_bytes(
    archive: &[u8],
    header: &[u8],
    depth: usize,
) -> Result<(Option<StreamsInfo>, FilesInfo)> {
    if depth > 4 {
        return Err(ArchiveError::Invalid("7z header nesting too deep"));
    }
    let mut cur = Cursor::new(header);
    let mut streams: Option<StreamsInfo> = None;
    let mut files = FilesInfo::default();
    loop {
        if cur.pos >= header.len() {
            break;
        }
        match cur.byte()? {
            K_END => break,
            K_HEADER => continue,
            K_ARCHIVE_PROPERTIES => loop {
                let peek = *header
                    .get(cur.pos)
                    .ok_or(ArchiveError::Invalid("7z truncated"))?;
                if matches!(peek, K_MAIN_STREAMS_INFO | K_FILES_INFO | K_END) {
                    break;
                }
                cur.byte()?;
                let size = cur.vint()? as usize;
                cur.bytes(size)?;
            },
            K_MAIN_STREAMS_INFO => streams = Some(parse_streams_info(&mut cur)?),
            K_FILES_INFO => files = parse_files_info(&mut cur)?,
            K_ENCODED_HEADER => {
                let info = parse_streams_info(&mut cur)?;
                let mut decoded = Vec::new();
                for i in 0..info.folders.len() {
                    let (start, end) = folder_packed_range(&info, i, archive.len())?;
                    decoded
                        .extend_from_slice(&decode_folder(&info.folders[i], &archive[start..end])?);
                }
                return parse_header_bytes(archive, &decoded, depth + 1);
            }
            _ => return Err(ArchiveError::Invalid("7z header id")),
        }
    }
    Ok((streams, files))
}

fn parse_archive(data: &[u8]) -> Result<Parsed> {
    if !is_7z(data) {
        return Err(ArchiveError::Invalid("not a 7z archive"));
    }
    if data[6] != 0 {
        return Err(ArchiveError::Unsupported("7z major version"));
    }
    let start_crc = u32::from_le_bytes(data[8..12].try_into().unwrap());
    if crc32(&data[12..32]) != start_crc {
        return Err(ArchiveError::Invalid("7z start header crc mismatch"));
    }
    let next_offset = u64::from_le_bytes(data[12..20].try_into().unwrap());
    let next_size = u64::from_le_bytes(data[20..28].try_into().unwrap());
    let next_crc = u32::from_le_bytes(data[28..32].try_into().unwrap());
    let header_start = 32usize
        .checked_add(next_offset as usize)
        .ok_or(ArchiveError::Invalid("7z header offset overflow"))?;
    let header_end = header_start
        .checked_add(next_size as usize)
        .filter(|&e| e <= data.len())
        .ok_or(ArchiveError::Invalid("7z header truncated"))?;
    let header = &data[header_start..header_end];
    let actual = crc32(header);
    if actual != next_crc {
        return Err(ArchiveError::CrcMismatch {
            expected: next_crc,
            actual,
        });
    }

    let (streams, files) = parse_header_bytes(data, header, 0)?;

    // Assign substreams to files that have streams, in order.
    let mut assignments: Vec<Option<(usize, u64, u64, Option<u32>)>> =
        vec![None; files.names.len()];
    if let Some(info) = &streams {
        let mut next_file = 0usize;
        for (folder_idx, folder) in info.folders.iter().enumerate() {
            let mut offset = 0u64;
            for (sub_idx, &sub_size) in info.sub_sizes[folder_idx].iter().enumerate() {
                while next_file < files.names.len() && files.empty_stream[next_file] {
                    next_file += 1;
                }
                if next_file >= files.names.len() {
                    return Err(ArchiveError::Invalid(
                        "7z more substreams than files with streams",
                    ));
                }
                let digest = info
                    .sub_digests
                    .get(folder_idx)
                    .and_then(|d| d.get(sub_idx).copied())
                    .flatten()
                    .or(if info.sub_num[folder_idx] == 1 {
                        folder.digest
                    } else {
                        None
                    });
                assignments[next_file] = Some((folder_idx, offset, sub_size, digest));
                offset += sub_size;
                next_file += 1;
            }
        }
    }

    // Packed size per folder (folders consume pack streams in order).
    let folder_packed: Vec<Option<u64>> = match &streams {
        Some(info) => {
            let mut pack_index = 0usize;
            info.folders
                .iter()
                .map(|folder| {
                    let mut size = 0u64;
                    let mut ok = true;
                    for _ in 0..folder.packed_in.len() {
                        match info.pack_sizes.get(pack_index) {
                            Some(n) => size += n,
                            None => ok = false,
                        }
                        pack_index += 1;
                    }
                    ok.then_some(size)
                })
                .collect()
        }
        None => Vec::new(),
    };

    let mut entries = Vec::with_capacity(files.names.len());
    for i in 0..files.names.len() {
        let has_stream = !files.empty_stream[i];
        let (folder_index, offset_in_folder, size, digest) = match assignments[i] {
            Some((f, o, s, d)) => (Some(f), o, s, d),
            None => (None, 0, 0, None),
        };
        if has_stream && folder_index.is_none() && streams.is_some() {
            return Err(ArchiveError::Invalid("7z file stream missing"));
        }
        let attrib = files.attrib[i];
        let is_dir = attrib.map(|a| a & 0x10 != 0).unwrap_or(false)
            || files.names[i].ends_with('/')
            || (files.empty_stream[i] && !files.empty_file[i] && !files.anti[i]);
        let (method, packed_size, folder_packed_size, solid, encrypted) =
            match (folder_index, &streams) {
                (Some(f), Some(info)) => {
                    let folder = &info.folders[f];
                    let method = folder
                        .coders
                        .iter()
                        .map(|c| coder_label(&c.id))
                        .collect::<Vec<_>>()
                        .join("+");
                    let solid = info.sub_num.get(f).copied().unwrap_or(1) > 1;
                    let folder_packed_size = folder_packed.get(f).copied().flatten();
                    (
                        method,
                        if solid { None } else { folder_packed_size },
                        folder_packed_size,
                        solid,
                        folder
                            .coders
                            .iter()
                            .any(|c| c.id == [0x06, 0xF1, 0x07, 0x01]),
                    )
                }
                _ => ("Stored (empty)".into(), Some(0), None, false, false),
            };
        entries.push(SevenZipEntry {
            name: files.names[i].clone(),
            size,
            is_dir,
            is_anti: files.anti[i],
            mtime_unix: files.mtime[i],
            crc32: digest,
            attrib,
            has_stream,
            method,
            packed_size,
            folder_packed_size,
            solid,
            encrypted,
            folder_index,
            offset_in_folder,
        });
    }
    Ok(Parsed { streams, entries })
}

pub fn list_7z(data: &[u8]) -> Result<Vec<SevenZipEntry>> {
    Ok(parse_archive(data)?.entries)
}

fn read_entry_from(parsed: &Parsed, data: &[u8], entry: &SevenZipEntry) -> Result<Vec<u8>> {
    ExtractionBudget::default().check_single(entry.size, None)?;
    if entry.is_dir || entry.is_anti {
        return Err(ArchiveError::Invalid("7z entry is not a regular file"));
    }
    if !entry.has_stream {
        return Ok(Vec::new());
    }
    let info = parsed
        .streams
        .as_ref()
        .ok_or(ArchiveError::Invalid("7z missing streams info"))?;
    let folder_idx = entry
        .folder_index
        .ok_or(ArchiveError::Invalid("7z entry has no folder"))?;
    let (start, end) = folder_packed_range(info, folder_idx, data.len())?;
    let folder_data = decode_folder(&info.folders[folder_idx], &data[start..end])?;
    let from = entry.offset_in_folder as usize;
    let to = from
        .checked_add(entry.size as usize)
        .filter(|&e| e <= folder_data.len())
        .ok_or(ArchiveError::Invalid("7z entry past folder end"))?;
    let out = folder_data[from..to].to_vec();
    if let Some(expected) = entry.crc32 {
        let actual = crc32(&out);
        if actual != expected {
            return Err(ArchiveError::CrcMismatch { expected, actual });
        }
    }
    Ok(out)
}

pub fn read_7z_entry(data: &[u8], entry: &SevenZipEntry) -> Result<Vec<u8>> {
    let parsed = parse_archive(data)?;
    // Re-find by name+size in case the caller passes a stale entry.
    let entry = parsed
        .entries
        .iter()
        .find(|e| e.name == entry.name && e.size == entry.size && e.has_stream == entry.has_stream)
        .unwrap_or(entry);
    read_entry_from(&parsed, data, entry)
}

/// Extract files and directories under `dest`; anti items are skipped.
/// Returns the paths of files written.
pub fn extract_7z(data: &[u8], dest: &Path) -> Result<Vec<PathBuf>> {
    let parsed = parse_archive(data)?;
    // Pre-pass: unsafe names + bomb budget before decoding/writing.
    // Solid folders have no per-entry compressed size, so the ratio
    // check is whole-archive.
    let mut budget = ExtractionBudget::default();
    for entry in &parsed.entries {
        if entry.is_anti {
            continue;
        }
        safe_join(dest, &entry.name)?;
        budget.check_entry(if entry.is_dir { 0 } else { entry.size }, None)?;
    }
    budget.check_archive_ratio(budget.total_bytes(), data.len() as u64)?;
    let dest = prepare_dest(dest)?;
    let mut written = Vec::new();
    // Decode each folder once, on first use.
    let mut folder_cache: Vec<Option<Vec<u8>>> = match &parsed.streams {
        Some(info) => vec![None; info.folders.len()],
        None => Vec::new(),
    };
    for entry in &parsed.entries {
        if entry.is_anti {
            continue;
        }
        if entry.is_dir {
            create_contained_dir(&dest, &entry.name)?;
            continue;
        }
        let bytes = if entry.has_stream {
            let info = parsed.streams.as_ref().unwrap();
            let folder_idx = entry.folder_index.unwrap();
            if folder_cache[folder_idx].is_none() {
                let (start, end) = folder_packed_range(info, folder_idx, data.len())?;
                folder_cache[folder_idx] =
                    Some(decode_folder(&info.folders[folder_idx], &data[start..end])?);
            }
            let folder_data = folder_cache[folder_idx].as_ref().unwrap();
            let from = entry.offset_in_folder as usize;
            let to = from + entry.size as usize;
            if to > folder_data.len() {
                return Err(ArchiveError::Invalid("7z entry past folder end"));
            }
            folder_data[from..to].to_vec()
        } else {
            Vec::new()
        };
        if let Some(expected) = entry.crc32 {
            let actual = crc32(&bytes);
            if actual != expected {
                return Err(ArchiveError::CrcMismatch { expected, actual });
            }
        }
        let path = write_contained_file(&dest, &entry.name, &bytes)?;
        #[cfg(unix)]
        if let Some(attrib) = entry.attrib {
            use std::os::unix::fs::PermissionsExt;
            let mode = (attrib >> 16) & 0o777;
            if mode != 0 {
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode));
            }
        }
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(hex: &str) -> Vec<u8> {
        let digits: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        digits
            .chunks(2)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect()
    }

    fn tempdir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("crabby-7z-test-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn libarchive_stored_fixture() {
        // Written by libarchive (compression=store): 3 Copy folders,
        // plain header, empty file + directory via empty-stream bits.
        let data = fixture(include_str!("sevenzip_fixture_stored.hex"));
        assert!(is_7z(&data));
        let entries = list_7z(&data).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "hello.txt",
                "dir/data.bin",
                "ünïcodé.txt",
                "empty.txt",
                "dir"
            ]
        );
        let hello = &entries[0];
        assert_eq!(hello.size, 230);
        assert_eq!(hello.mtime_unix, Some(1_700_000_000));
        assert_eq!(
            read_7z_entry(&data, hello).unwrap(),
            b"Hello, unify explorer!\n".repeat(10)
        );
        let bin = &entries[1];
        let expect: Vec<u8> = (0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(4);
        assert_eq!(read_7z_entry(&data, bin).unwrap(), expect);
        assert_eq!(read_7z_entry(&data, &entries[2]).unwrap(), b"unicode\n");
        assert_eq!(read_7z_entry(&data, &entries[3]).unwrap(), b"");
        assert!(entries[4].is_dir);

        let dir = tempdir("stored");
        let written = extract_7z(&data, &dir).unwrap();
        assert_eq!(written.len(), 4);
        assert_eq!(fs::read(dir.join("dir/data.bin")).unwrap(), expect);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encoded_header_copy_fixture() {
        // Spec-constructed, verified readable by libarchive: header is
        // itself a Copy-coded stream after the file data.
        let data = fixture(include_str!("sevenzip_fixture_encoded_copy.hex"));
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "enc.txt");
        assert_eq!(
            read_7z_entry(&data, &entries[0]).unwrap(),
            b"encoded header copy content\n".repeat(5)
        );
        assert_eq!(read_7z_entry(&data, &entries[1]).unwrap(), b"");
        assert!(entries[2].is_dir);
    }

    #[test]
    fn lzma2_stored_solid_fixture() {
        // One LZMA2 folder of stored chunks holding two files
        // (substreams); verified readable by libarchive.
        let data = fixture(include_str!("sevenzip_fixture_lzma2_stored.hex"));
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(read_7z_entry(&data, &entries[0]).unwrap(), vec![b'A'; 300]);
        assert_eq!(
            read_7z_entry(&data, &entries[1]).unwrap(),
            b"second file in solid folder"
        );
    }

    #[test]
    fn deflate_coder_fixture() {
        let data = fixture(include_str!("sevenzip_fixture_deflate.hex"));
        let entries = list_7z(&data).unwrap();
        assert_eq!(
            read_7z_entry(&data, &entries[0]).unwrap(),
            b"deflate coder content ".repeat(30)
        );
    }

    #[test]
    fn bzip2_coder_fixture() {
        // libarchive compression=bzip2: BZip2-coded folder(s).
        let data = fixture(include_str!("sevenzip_fixture_bzip2.hex"));
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "bzip2-7z.txt");
        assert_eq!(
            read_7z_entry(&data, &entries[0]).unwrap(),
            b"bzip2 coder inside 7z! ".repeat(40)
        );
        let mut text = b"The quick brown fox jumps over the lazy dog. ".repeat(200);
        text.extend(b"Pack my box with five dozen liquor jugs!\n".repeat(50));
        assert_eq!(read_7z_entry(&data, &entries[1]).unwrap(), text[..2000]);
        let dir = tempdir("bzip2");
        let written = extract_7z(&data, &dir).unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(
            fs::read(dir.join("bzip2-7z.txt")).unwrap(),
            b"bzip2 coder inside 7z! ".repeat(40)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lzma2_compressed_fixture() {
        // libarchive compression=lzma2: the header itself is an
        // LZMA2-compressed stream, so listing exercises the decoder.
        let data = fixture(include_str!("sevenzip_fixture_lzma2.hex"));
        let entries = list_7z(&data).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "hello.txt",
                "dir/data.bin",
                "ünïcodé.txt",
                "empty.txt",
                "dir"
            ]
        );
        assert_eq!(
            read_7z_entry(&data, &entries[0]).unwrap(),
            b"Hello, unify explorer!\n".repeat(10)
        );
        let expect: Vec<u8> = (0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(4);
        assert_eq!(read_7z_entry(&data, &entries[1]).unwrap(), expect);
        assert_eq!(read_7z_entry(&data, &entries[2]).unwrap(), b"unicode\n");
        assert_eq!(read_7z_entry(&data, &entries[3]).unwrap(), b"");
        assert!(entries[4].is_dir);
    }

    #[test]
    fn default_and_lzma_coder_fixtures() {
        // libarchive default settings (LZMA2) and explicit
        // compression=lzma2: three files in solid folders.
        for hex in [
            include_str!("sevenzip_fixture_default.hex"),
            include_str!("sevenzip_fixture_lzma2b.hex"),
        ] {
            let data = fixture(hex);
            let entries = list_7z(&data).unwrap();
            assert_eq!(entries.len(), 3);
            assert_eq!(
                read_7z_entry(&data, &entries[0]).unwrap(),
                b"Hello, unify explorer!\n".repeat(10)
            );
            let expect: Vec<u8> = (0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(4);
            assert_eq!(read_7z_entry(&data, &entries[1]).unwrap(), expect);
            let mut notes = b"# Notes\n".to_vec();
            notes.extend_from_slice(&b"lzma in 7z works\n".repeat(100));
            assert_eq!(read_7z_entry(&data, &entries[2]).unwrap(), notes);
            let dir = tempdir("default");
            let written = extract_7z(&data, &dir).unwrap();
            assert_eq!(written.len(), 3);
            assert_eq!(fs::read(dir.join("notes.md")).unwrap(), notes);
            let _ = fs::remove_dir_all(&dir);
        }
        // LZMA1 coder (spec-constructed archive, verified readable by
        // libarchive): plain header, one LZMA folder.
        let data = fixture(include_str!("sevenzip_fixture_lzma.hex"));
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "lzma1.txt");
        assert_eq!(entries[0].mtime_unix, Some(1_700_000_000));
        assert_eq!(
            read_7z_entry(&data, &entries[0]).unwrap(),
            b"LZMA1 coder inside 7z! ".repeat(40)
        );
    }

    #[test]
    fn listing_depth_method_packed_solid() {
        // Stored fixture: Copy folders, exact packed sizes.
        let data = fixture(include_str!("sevenzip_fixture_stored.hex"));
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries[0].method, "Copy");
        assert_eq!(entries[0].packed_size, Some(230));
        assert!(!entries[0].solid && !entries[0].encrypted);
        assert_eq!(entries[3].method, "Stored (empty)");
        // Solid LZMA2 fixture: method named, per-entry packed size
        // honestly None, folder packed size present.
        let data = fixture(include_str!("sevenzip_fixture_lzma2_stored.hex"));
        let entries = list_7z(&data).unwrap();
        assert!(entries.iter().all(|e| e.method == "LZMA2"));
        assert!(entries.iter().all(|e| e.solid));
        assert!(entries.iter().all(|e| e.packed_size.is_none()));
        assert!(entries
            .iter()
            .all(|e| e.folder_packed_size.is_some_and(|n| n > 0)));
        assert!(entries.iter().all(|e| e.crc32.is_some()));
    }

    #[test]
    fn corrupt_and_slip() {
        let data = fixture(include_str!("sevenzip_fixture_stored.hex"));
        // Flip a byte in the first file's packed data: CRC must catch it.
        let mut bad = data.clone();
        bad[40] ^= 0xFF;
        let entries = list_7z(&bad).unwrap();
        assert!(matches!(
            read_7z_entry(&bad, &entries[0]),
            Err(ArchiveError::CrcMismatch { .. })
        ));
        // Break the signature header CRC.
        let mut bad2 = data.clone();
        bad2[20] ^= 0xFF;
        assert!(list_7z(&bad2).is_err());
        assert!(list_7z(b"not 7z").is_err());
        assert!(!is_7z(b"PK\x03\x04"));

        // Rename deflated.txt -> ../evil.txt in the plain header and
        // repair the header CRCs; extraction must refuse the path.
        let mut evil = fixture(include_str!("sevenzip_fixture_deflate.hex"));
        let needle: Vec<u8> = "deflated.txt"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let pos = evil
            .windows(needle.len())
            .position(|w| w == needle.as_slice())
            .unwrap();
        let replacement: Vec<u8> = "../evil.txt\0"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        evil[pos..pos + replacement.len()].copy_from_slice(&replacement);
        // Repair next-header CRC and start-header CRC.
        let next_offset = u64::from_le_bytes(evil[12..20].try_into().unwrap()) as usize;
        let next_size = u64::from_le_bytes(evil[20..28].try_into().unwrap()) as usize;
        let header_crc = crc32(&evil[32 + next_offset..32 + next_offset + next_size]);
        evil[28..32].copy_from_slice(&header_crc.to_le_bytes());
        let start_crc = crc32(&evil[12..32]);
        evil[8..12].copy_from_slice(&start_crc.to_le_bytes());
        let entries = list_7z(&evil).unwrap();
        assert_eq!(entries[0].name, "../evil.txt");
        let dir = tempdir("slip");
        assert!(matches!(
            extract_7z(&evil, &dir),
            Err(ArchiveError::UnsafePath(_))
        ));
        assert!(!dir.parent().unwrap().join("evil.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

//! 7z archive reader and writer, std only.
//!
//! The writer ([`SevenZipWriter`]) emits one solid folder coded
//! with Copy (stored), Deflate, or LZMA1 (core's own encoders;
//! see [`SevenZipCoder`]),
//! a plain (unencoded) header, per-pack/folder/substream CRC-32s,
//! UTF-16LE names with `/` separators (as libarchive writes), and
//! Windows attributes carrying the Unix mode in the high 16 bits
//! plus the `0x8000` marker. Empty files and directories use the
//! empty-stream/empty-file bitvectors; an archive of only those
//! has no streams info at all. Entries added with a modification
//! time carry it in the FilesInfo MTime property (FILETIME);
//! entries without one leave the property's defined-bit clear
//! rather than fabricating an epoch. No encryption, no anti
//! items.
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
//!   Delta filter, and AES-256 encryption (coder `06F10701`:
//!   SHA-256 key derivation over the UTF-16LE password, AES-256-CBC
//!   via the audited pure-Rust `aes`/`sha2` crates behind
//!   `foundation`; CBC itself is our construction over that block
//!   cipher, like CMAC/CCM). Encrypted folders chain with the
//!   coders above in the usual order (e.g. Deflate/LZMA then AES
//!   when writing, AES first when reading), and an AES-coded
//!   encoded header (7-Zip's "encrypt file names") lists/reads
//!   through the `*_with_password` entry points. Without a
//!   password, encrypted data is refused as password-required;
//!   7z has no password verifier or MAC, so a wrong password is
//!   detected by the downstream coder/CRC failing and reported
//!   as "wrong password or corrupt", never as garbage output.
//!   No encrypted-7z writer is offered.
//! - Per-file and per-folder CRC-32 verification when digests are present
//!
//! Not supported, reported as [`ArchiveError::Unsupported`] rather than
//! guessed at: PPMD, BCJ/BCJ2 and other branch filters,
//! external (out-of-band) folder/name data, and
//! non-linear coder graphs such as BCJ2.
//!
//! Extraction is zip-slip safe via [`crate::archive::safe_join`]; anti
//! items (deletion markers) are skipped. Stored MTime values are
//! restored to disk (directories deepest-first after children;
//! entries with no MTime are left untouched), with inexact stamps
//! reported via [`crate::archive::ExtractionReport`]. An entry
//! whose attributes mark a Unix symlink is extracted as a regular
//! file holding the target text, never as a symlink.

use std::collections::HashSet;
#[cfg(any(unix, test))]
use std::fs;
use std::path::{Path, PathBuf};

use crate::archive::{
    crc32, create_contained_dir, inflate_capped, prepare_dest, safe_join, write_contained_file,
    ArchiveError, ExtractionBudget, ExtractionReport, MtimeRestorer, Result,
};
use crate::lzma::{decode_lzma, decode_lzma2, encode_lzma, LzmaProps};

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

/// AES-256 coder id (`06F10701`).
const AES_CODER_ID: [u8; 4] = [0x06, 0xF1, 0x07, 0x01];
/// Largest NumCyclesPower 7-Zip itself will derive (2^24 rounds);
/// larger values in a hostile header are refused before any
/// hashing, as 7-Zip/py7zr do. `0x3F` is the spec's separate
/// no-hashing mode, not a cycle count.
const MAX_NUM_CYCLES_POWER: u8 = 24;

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
    /// Folder's coder chain includes AES-256: the entry lists
    /// (plain header), but reading it needs the password.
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
    fn has_aes(&self) -> bool {
        self.coders.iter().any(|c| c.id == AES_CODER_ID)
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

// ---------- AES-256 coder (06F10701) ----------

struct AesProps {
    salt: Vec<u8>,
    /// IV zero-padded to a full block, as the format specifies
    /// for IVs shorter than 16 bytes.
    iv: [u8; 16],
    num_cycles_power: u8,
}

/// Property bytes: first byte is NumCyclesPower in the low six
/// bits plus salt/IV-present high bits; when either is present a
/// second byte carries the remaining salt/IV length bits
/// (salt = high-bit + high nibble, IV = next bit + low nibble),
/// followed by the salt then the IV. A lone first byte with both
/// high bits clear means no salt and an all-zero IV.
fn parse_aes_props(props: &[u8]) -> Result<AesProps> {
    let &first = props
        .first()
        .ok_or(ArchiveError::Invalid("7z AES coder properties missing"))?;
    let num_cycles_power = first & 0x3F;
    if first & 0xC0 == 0 {
        if props.len() != 1 {
            return Err(ArchiveError::Invalid(
                "7z AES coder properties size mismatch",
            ));
        }
        return Ok(AesProps {
            salt: Vec::new(),
            iv: [0u8; 16],
            num_cycles_power,
        });
    }
    let &second = props
        .get(1)
        .ok_or(ArchiveError::Invalid("7z AES coder properties truncated"))?;
    let salt_size = ((first >> 7) & 1) as usize + (second >> 4) as usize;
    let iv_size = ((first >> 6) & 1) as usize + (second & 0x0F) as usize;
    if props.len() != 2 + salt_size + iv_size {
        return Err(ArchiveError::Invalid(
            "7z AES coder properties size mismatch",
        ));
    }
    let salt = props[2..2 + salt_size].to_vec();
    let mut iv = [0u8; 16];
    iv[..iv_size].copy_from_slice(&props[2 + salt_size..2 + salt_size + iv_size]);
    Ok(AesProps {
        salt,
        iv,
        num_cycles_power,
    })
}

/// 7z key derivation: one SHA-256 fed `2^NumCyclesPower`
/// repetitions of `salt || password(UTF-16LE) || counter(u64 LE)`.
/// `NumCyclesPower == 0x3F` is the spec's direct mode: the key is
/// `salt || password(UTF-16LE)` truncated/zero-padded to 32 bytes.
fn derive_7z_aes_key(
    password_utf16le: &[u8],
    salt: &[u8],
    num_cycles_power: u8,
) -> Result<[u8; 32]> {
    if num_cycles_power == 0x3F {
        let mut key = [0u8; 32];
        let salt_len = salt.len().min(32);
        key[..salt_len].copy_from_slice(&salt[..salt_len]);
        let pw_len = password_utf16le.len().min(32 - salt_len);
        key[salt_len..salt_len + pw_len].copy_from_slice(&password_utf16le[..pw_len]);
        return Ok(key);
    }
    if num_cycles_power > MAX_NUM_CYCLES_POWER {
        return Err(ArchiveError::Unsupported(
            "7z AES NumCyclesPower above the supported maximum of 24",
        ));
    }
    // One template buffer per round (only the counter tail
    // changes) instead of three hasher updates: at the default
    // 2^19 rounds the call overhead is measurable.
    let mut round = Vec::with_capacity(salt.len() + password_utf16le.len() + 8);
    round.extend_from_slice(salt);
    round.extend_from_slice(password_utf16le);
    round.extend_from_slice(&[0u8; 8]);
    let counter_at = round.len() - 8;
    let mut hasher = foundation::crypto::Sha256::new();
    for i in 0..(1u64 << num_cycles_power) {
        round[counter_at..].copy_from_slice(&i.to_le_bytes());
        hasher.update(&round);
    }
    round.fill(0);
    Ok(hasher.finalize())
}

/// Passwords arrive as UTF-8 bytes (the app password APIs' raw
/// byte contract); 7z hashes the Unicode password as UTF-16LE,
/// so non-UTF-8 bytes cannot be a 7z password and are refused
/// rather than hashed as something the user did not type.
fn password_utf16le(password: &[u8]) -> Result<Vec<u8>> {
    // Unsupported, not Invalid: decode_folder relabels Invalid
    // failures in an AES folder as wrong-password-or-corrupt,
    // and a non-UTF-8 password is neither — it must reach the
    // caller by name, like the NumCyclesPower cap refusal.
    let text = std::str::from_utf8(password).map_err(|_| {
        ArchiveError::Unsupported("7z password is not valid UTF-8 (7z passwords are Unicode)")
    })?;
    let mut out = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    Ok(out)
}

/// AES-256-CBC decrypt one folder stream. The packed data is the
/// plaintext zero-padded to a whole number of blocks; the
/// coder's declared unpack size is the true plaintext length, so
/// the padding is truncated away here (this is what lets the
/// next coder see exactly its own stream).
fn aes_cbc_decrypt(
    props: &AesProps,
    password: &[u8],
    input: &[u8],
    expected_size: u64,
) -> Result<Vec<u8>> {
    if input.len() % 16 != 0 {
        return Err(ArchiveError::Invalid(
            "7z AES packed data is not a whole number of blocks (truncated or corrupt)",
        ));
    }
    if expected_size > input.len() as u64 || input.len() as u64 > expected_size.saturating_add(15) {
        return Err(ArchiveError::Invalid(
            "7z AES packed size does not match the declared unpack size",
        ));
    }
    let mut password_utf16le = password_utf16le(password)?;
    let mut key = derive_7z_aes_key(&password_utf16le, &props.salt, props.num_cycles_power)?;
    password_utf16le.fill(0);
    let cipher =
        foundation::aes::Aes::new(&key).ok_or(ArchiveError::Invalid("7z AES key length"))?;
    key.fill(0);
    let mut out = Vec::with_capacity(input.len());
    let mut prev = props.iv;
    for chunk in input.chunks_exact(16) {
        let block: [u8; 16] = chunk.try_into().unwrap();
        let decrypted = cipher.decrypt_block(&block);
        out.extend(decrypted.iter().zip(&prev).map(|(a, b)| a ^ b));
        prev = block;
    }
    out.truncate(expected_size as usize);
    Ok(out)
}

fn apply_coder(
    coder: &Coder,
    input: &[u8],
    expected_size: u64,
    password: Option<&[u8]>,
) -> Result<Vec<u8>> {
    // Declared folder output is budget-checked before any coder runs
    // (bzip2/LZMA decoders are then bounded by their own expected-size
    // checks or, for bzip2, by this cap on the retained result).
    ExtractionBudget::default().check_single(expected_size, None)?;
    let out = match coder.id.as_slice() {
        [0x00] => input.to_vec(), // Copy
        [0x03, 0x01, 0x01] => {
            // LZMA; properties are exactly the lc/lp/pb byte plus
            // the little-endian dictionary size.
            if coder.props.len() != 5 {
                return Err(ArchiveError::Invalid("7z lzma coder properties"));
            }
            let props = LzmaProps::parse(&coder.props)?;
            decode_lzma(&props, input, Some(expected_size))?
        }
        [0x21] => {
            // LZMA2; the single property byte is the dictionary
            // size (see `lzma2_dict_size`). Missing or extra
            // property bytes are malformed, not a licence to assume
            // an unbounded dictionary.
            if coder.props.len() != 1 {
                return Err(ArchiveError::Invalid("7z lzma2 coder properties"));
            }
            let (out, consumed) = decode_lzma2(input, Some(coder.props[0]), Some(expected_size))?;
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
        id if id == AES_CODER_ID => {
            let password = password.ok_or(ArchiveError::Unsupported(
                "password-protected 7z data (password required)",
            ))?;
            let props = parse_aes_props(&coder.props)?;
            aes_cbc_decrypt(&props, password, input, expected_size)?
        }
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
/// `wrong_password_msg` labels Invalid/CRC failures when a
/// password was supplied for an AES folder: 7z carries no MAC or
/// password verifier, so those failures mean exactly "wrong
/// password or corrupt data" and are reported as such (the ZIP
/// decryption precedent). Unsupported/limit errors pass through
/// untouched so their real reason is never masked.
fn decode_folder(
    folder: &Folder,
    packed: &[u8],
    password: Option<&[u8]>,
    wrong_password_msg: &'static str,
) -> Result<Vec<u8>> {
    decode_folder_inner(folder, packed, password).map_err(|e| {
        if folder.has_aes()
            && password.is_some()
            && matches!(
                e,
                ArchiveError::Invalid(_) | ArchiveError::CrcMismatch { .. }
            )
        {
            ArchiveError::Invalid(wrong_password_msg)
        } else {
            e
        }
    })
}

fn decode_folder_inner(folder: &Folder, packed: &[u8], password: Option<&[u8]>) -> Result<Vec<u8>> {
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
        data = apply_coder(coder, &data, expected, password)?;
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

/// Unix seconds -> FILETIME (100ns ticks since 1601-01-01), or
/// `None` when unrepresentable: before 1601, so far in the future
/// the tick count overflows, or exactly the 1601 epoch, whose
/// zero tick count readers (including ours) treat as "no time".
fn unix_to_filetime(unix: i64) -> Option<u64> {
    let secs = unix.checked_add(11_644_473_600)?;
    let ticks = u64::try_from(secs).ok()?.checked_mul(10_000_000)?;
    (ticks != 0).then_some(ticks)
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
    password: Option<&[u8]>,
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
                    decoded.extend_from_slice(&decode_folder(
                        &info.folders[i],
                        &archive[start..end],
                        password,
                        "wrong password or corrupt encrypted 7z header",
                    )?);
                }
                // An AES header folder with no digest (py7zr
                // writes one) decrypts "successfully" under a
                // wrong password and only fails when the garbage
                // header is parsed; that failure is the same
                // wrong-password-or-corrupt, not a bare parse
                // error. Unsupported/limit errors pass through.
                let encrypted = info.folders.iter().any(|f| f.has_aes());
                return parse_header_bytes(archive, &decoded, depth + 1, password).map_err(|e| {
                    if encrypted
                        && password.is_some()
                        && matches!(
                            e,
                            ArchiveError::Invalid(_) | ArchiveError::CrcMismatch { .. }
                        )
                    {
                        ArchiveError::Invalid("wrong password or corrupt encrypted 7z header")
                    } else {
                        e
                    }
                });
            }
            _ => return Err(ArchiveError::Invalid("7z header id")),
        }
    }
    Ok((streams, files))
}

fn parse_archive(data: &[u8], password: Option<&[u8]>) -> Result<Parsed> {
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

    let (streams, files) = parse_header_bytes(data, header, 0, password)?;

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
                        folder.has_aes(),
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
    list_7z_with_password(data, None)
}

/// [`list_7z`] with an optional password (UTF-8 bytes). Only
/// needed when the header itself is AES-encrypted ("encrypt file
/// names"); a plain-header archive lists its encrypted entries
/// without one. A header-encrypted archive without a password is
/// refused as password-required, never listed as empty.
pub fn list_7z_with_password(data: &[u8], password: Option<&[u8]>) -> Result<Vec<SevenZipEntry>> {
    Ok(parse_archive(data, password)?.entries)
}

fn read_entry_from(
    parsed: &Parsed,
    data: &[u8],
    entry: &SevenZipEntry,
    password: Option<&[u8]>,
) -> Result<Vec<u8>> {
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
    let folder_data = decode_folder(
        &info.folders[folder_idx],
        &data[start..end],
        password,
        "wrong password or corrupt encrypted 7z entry",
    )?;
    let from = entry.offset_in_folder as usize;
    let to = from
        .checked_add(entry.size as usize)
        .filter(|&e| e <= folder_data.len())
        .ok_or(ArchiveError::Invalid("7z entry past folder end"))?;
    let out = folder_data[from..to].to_vec();
    if let Some(expected) = entry.crc32 {
        let actual = crc32(&out);
        if actual != expected {
            // No folder digest caught this first; with a password
            // supplied for an encrypted entry the honest reading
            // is the same wrong-password-or-corrupt.
            if entry.encrypted && password.is_some() {
                return Err(ArchiveError::Invalid(
                    "wrong password or corrupt encrypted 7z entry",
                ));
            }
            return Err(ArchiveError::CrcMismatch { expected, actual });
        }
    }
    Ok(out)
}

pub fn read_7z_entry(data: &[u8], entry: &SevenZipEntry) -> Result<Vec<u8>> {
    read_7z_entry_with_password(data, entry, None)
}

/// [`read_7z_entry`] with an optional password (UTF-8 bytes) for
/// AES-256 folders and AES-encrypted headers.
pub fn read_7z_entry_with_password(
    data: &[u8],
    entry: &SevenZipEntry,
    password: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let parsed = parse_archive(data, password)?;
    // Re-find by name+size in case the caller passes a stale entry.
    let entry = parsed
        .entries
        .iter()
        .find(|e| e.name == entry.name && e.size == entry.size && e.has_stream == entry.has_stream)
        .unwrap_or(entry);
    read_entry_from(&parsed, data, entry, password)
}

/// Read the entry at `index` (as returned by [`list_7z`]) with an
/// optional password. Index-addressed, so duplicate names/sizes
/// cannot select the wrong entry the way the name-based re-find
/// in [`read_7z_entry`] could.
pub fn read_7z_entry_index_with_password(
    data: &[u8],
    index: usize,
    password: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let parsed = parse_archive(data, password)?;
    let entry = parsed
        .entries
        .get(index)
        .ok_or(ArchiveError::Invalid("7z entry index"))?;
    read_entry_from(&parsed, data, entry, password)
}

/// Extract files and directories under `dest`; anti items are skipped.
/// Returns the paths of files written. Modification-time warnings
/// are discarded; prefer [`extract_7z_with_report`] where a
/// status/result is shown.
pub fn extract_7z(data: &[u8], dest: &Path) -> Result<Vec<PathBuf>> {
    extract_7z_with_password(data, dest, None)
}

/// [`extract_7z`] keeping the modification-time report.
pub fn extract_7z_with_report(data: &[u8], dest: &Path) -> Result<ExtractionReport> {
    extract_7z_with_password_with_report(data, dest, None)
}

/// [`extract_7z`] with an optional password (UTF-8 bytes) for
/// AES-256 folders and AES-encrypted headers. Encrypted entries
/// without a password abort before `dest` is created.
pub fn extract_7z_with_password(
    data: &[u8],
    dest: &Path,
    password: Option<&[u8]>,
) -> Result<Vec<PathBuf>> {
    Ok(extract_7z_with_password_with_report(data, dest, password)?.written)
}

/// [`extract_7z_with_password`] keeping the modification-time
/// report: stored MTime values restore to disk, entries without
/// one are left untouched.
pub fn extract_7z_with_password_with_report(
    data: &[u8],
    dest: &Path,
    password: Option<&[u8]>,
) -> Result<ExtractionReport> {
    extract_7z_with_password_progress_with_report(data, dest, password, &mut |_, _| true)
}

/// [`extract_7z_with_password_with_report`] with progress and
/// cooperative cancellation between entries (see
/// [`crate::archive::ExtractProgress`]). A solid folder is
/// decoded on first use, so cancelling cannot interrupt that
/// one decode; it stops before the next entry and files
/// already written remain, counted in
/// [`ArchiveError::Cancelled`].
pub fn extract_7z_with_password_progress_with_report(
    data: &[u8],
    dest: &Path,
    password: Option<&[u8]>,
    progress: crate::archive::ExtractProgress<'_>,
) -> Result<ExtractionReport> {
    let parsed = parse_archive(data, password)?;
    if password.is_none()
        && parsed
            .entries
            .iter()
            .any(|e| e.encrypted && !e.is_dir && !e.is_anti)
    {
        return Err(ArchiveError::Unsupported(
            "password-protected 7z entry (password required)",
        ));
    }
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
    let total: u64 = parsed
        .entries
        .iter()
        .filter(|e| !e.is_dir && !e.is_anti)
        .map(|e| e.size)
        .sum();
    let dest = prepare_dest(dest)?;
    let mut written = Vec::new();
    let mut mtimes = MtimeRestorer::new();
    let mut done: u64 = 0;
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
            let path = create_contained_dir(&dest, &entry.name)?;
            mtimes.dir(&path, entry.mtime_unix);
            continue;
        }
        if !progress(done, total) {
            return Err(ArchiveError::Cancelled {
                written: written.len(),
            });
        }
        let bytes = if entry.has_stream {
            let info = parsed.streams.as_ref().unwrap();
            let folder_idx = entry.folder_index.unwrap();
            if folder_cache[folder_idx].is_none() {
                let (start, end) = folder_packed_range(info, folder_idx, data.len())?;
                folder_cache[folder_idx] = Some(decode_folder(
                    &info.folders[folder_idx],
                    &data[start..end],
                    password,
                    "wrong password or corrupt encrypted 7z entry",
                )?);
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
                if entry.encrypted && password.is_some() {
                    return Err(ArchiveError::Invalid(
                        "wrong password or corrupt encrypted 7z entry",
                    ));
                }
                return Err(ArchiveError::CrcMismatch { expected, actual });
            }
        }
        let path = write_contained_file(&dest, &entry.name, &bytes)?;
        // Stamp before applying the stored mode (read-only modes
        // must not block it); chmod does not change mtime.
        mtimes.file(&path, entry.mtime_unix);
        #[cfg(unix)]
        if let Some(attrib) = entry.attrib {
            use std::os::unix::fs::PermissionsExt;
            let mode = (attrib >> 16) & 0o777;
            if mode != 0 {
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode));
            }
        }
        written.push(path);
        done += entry.size;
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

/// Append a 7z variable-length UINT64 in canonical (shortest) form.
fn push_vint(out: &mut Vec<u8>, value: u64) {
    if value < 0x80 {
        out.push(value as u8);
        return;
    }
    for extra in 1..8usize {
        // `extra` following bytes: 7-extra value bits ride in the
        // first byte behind `extra` leading ones and a zero bit.
        if value < (1u64 << (7 + 7 * extra)) {
            out.push((0xFFu8 << (8 - extra)) | (value >> (8 * extra)) as u8);
            out.extend_from_slice(&value.to_le_bytes()[..extra]);
            return;
        }
    }
    out.push(0xFF);
    out.extend_from_slice(&value.to_le_bytes());
}

/// Append an MSB-first bitvector (the FilesInfo empty-stream /
/// empty-file encoding).
fn push_bitset(out: &mut Vec<u8>, bits: &[bool]) {
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for (i, &bit) in chunk.iter().enumerate() {
            if bit {
                byte |= 0x80 >> i;
            }
        }
        out.push(byte);
    }
}

/// Append one FilesInfo property: id, size, payload.
fn push_property(header: &mut Vec<u8>, id: u8, payload: &[u8]) {
    header.push(id);
    push_vint(header, payload.len() as u64);
    header.extend_from_slice(payload);
}

/// Coder for the writer's solid folder. `Deflate` and `Lzma`
/// fall back to `Copy` when coding would not shrink the folder
/// (never grow the data and call it compression); the archive
/// then honestly lists `Copy` as its method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SevenZipCoder {
    /// Stored, no compression.
    Copy,
    /// Raw Deflate (coder `040108`), core's deflate encoder.
    Deflate,
    /// LZMA1 (coder `030101`, lc=3/lp=0/pb=2, dictionary sized to
    /// the folder up to 8 MiB, no end marker — the header carries
    /// the unpacked size), core's LZMA encoder. Greedy parsing,
    /// so ratios trail 7-Zip/liblzma; see [`crate::lzma`].
    Lzma,
}

/// Builds a 7z archive in memory, mirroring [`crate::archive::ZipWriter`].
/// Names are stored as given (backslashes normalized to `/`, a
/// trailing `/` on directories stripped); callers validate names
/// with the same path-slip rules as extraction before writing.
#[derive(Default)]
pub struct SevenZipWriter {
    /// (name, data, modified Unix seconds); `None` data is a
    /// directory, `None` time writes no MTime for that entry.
    entries: Vec<(String, Option<Vec<u8>>, Option<i64>)>,
}

impl SevenZipWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_dir(&mut self, name: &str) {
        self.add_dir_with_mtime(name, None);
    }

    /// Directory entry carrying its source modification time
    /// (Unix seconds), written to the MTime property when it is
    /// representable as a FILETIME (see `unix_to_filetime`).
    pub fn add_dir_with_mtime(&mut self, name: &str, modified_unix: Option<i64>) {
        let name = name.replace('\\', "/");
        let name = name.trim_end_matches('/');
        if !name.is_empty() {
            self.entries.push((name.to_string(), None, modified_unix));
        }
    }

    pub fn add_file(&mut self, name: &str, data: &[u8]) {
        self.add_file_with_mtime(name, data, None);
    }

    /// File entry carrying its source modification time (Unix
    /// seconds), written to the MTime property when it is
    /// representable as a FILETIME (see `unix_to_filetime`).
    pub fn add_file_with_mtime(&mut self, name: &str, data: &[u8], modified_unix: Option<i64>) {
        self.entries
            .push((name.replace('\\', "/"), Some(data.to_vec()), modified_unix));
    }

    /// Serialize. With `compress`, the solid folder is Deflate-coded
    /// when that actually shrinks it, and Copy-coded otherwise
    /// (same honesty rule as the ZIP writer: never grow the data
    /// and call it compression). Kept for existing callers; new
    /// code picks a coder explicitly with
    /// [`Self::finish_with_coder`].
    pub fn finish(self, compress: bool) -> Vec<u8> {
        self.finish_with_coder(if compress {
            SevenZipCoder::Deflate
        } else {
            SevenZipCoder::Copy
        })
    }

    /// Serialize with an explicit folder coder (see
    /// [`SevenZipCoder`] for the shrink-or-store rule).
    pub fn finish_with_coder(self, coder: SevenZipCoder) -> Vec<u8> {
        self.finish_with_coder_level(coder, 6)
    }

    /// [`SevenZipWriter::finish_with_coder`] with an effort
    /// level: DEFLATE tiers for the Deflate coder, LZMA
    /// dictionary cap for the Lzma coder (64 KiB fast, 8 MiB
    /// normal/maximum — the encoder is greedy, so dictionary
    /// reach is its real effort knob).
    pub fn finish_with_coder_level(self, coder: SevenZipCoder, level: u8) -> Vec<u8> {
        // Non-empty files share one solid folder, in entry order;
        // empty files and directories carry no stream.
        let stream_files: Vec<&[u8]> = self
            .entries
            .iter()
            .filter_map(|(_, data, _)| data.as_deref().filter(|d| !d.is_empty()))
            .collect();
        let unpack: Vec<u8> = stream_files.concat();
        let (coder_id, coder_props, packed): (&[u8], Option<[u8; 5]>, Vec<u8>) = match coder {
            SevenZipCoder::Deflate if unpack.len() > 16 => {
                let deflated = crate::archive::deflate_level(&unpack, level);
                if deflated.len() < unpack.len() {
                    (&[0x04, 0x01, 0x08], None, deflated)
                } else {
                    (&[0x00], None, unpack.clone())
                }
            }
            SevenZipCoder::Lzma if unpack.len() > 16 => {
                // Dictionary sized to the folder (4 KiB..8 MiB)
                // so small archives do not ask readers for an
                // 8 MiB window they will never use.
                let dict_cap: u32 = if level <= 2 { 1 << 16 } else { 1 << 23 };
                let mut dict_size = 4096u32;
                while (dict_size as usize) < unpack.len() && dict_size < dict_cap {
                    dict_size <<= 1;
                }
                let props = LzmaProps {
                    dict_size,
                    ..LzmaProps::default_props()
                };
                match encode_lzma(&unpack, &props, false) {
                    Ok(encoded) if encoded.len() < unpack.len() => {
                        (&[0x03, 0x01, 0x01], Some(props.to_bytes()), encoded)
                    }
                    _ => (&[0x00], None, unpack.clone()),
                }
            }
            _ => (&[0x00], None, unpack.clone()),
        };

        let mut header = vec![K_HEADER];
        if !stream_files.is_empty() {
            header.push(K_MAIN_STREAMS_INFO);
            // PackInfo: one packed stream at offset 0, with its CRC.
            header.push(K_PACK_INFO);
            push_vint(&mut header, 0);
            push_vint(&mut header, 1);
            header.push(K_SIZE);
            push_vint(&mut header, packed.len() as u64);
            header.push(K_CRC);
            header.push(1); // all digests defined
            header.extend_from_slice(&crc32(&packed).to_le_bytes());
            header.push(K_END);
            // UnpackInfo: one folder, one 1-in/1-out coder, folder CRC.
            header.push(K_UNPACK_INFO);
            header.push(K_FOLDER);
            push_vint(&mut header, 1);
            header.push(0); // folder data inline, not external
            push_vint(&mut header, 1); // coders in folder
                                       // Id length in the low nibble; 0x20 flags coder
                                       // properties following the id (LZMA's 5-byte block).
            header.push(coder_id.len() as u8 | if coder_props.is_some() { 0x20 } else { 0 });
            header.extend_from_slice(coder_id);
            if let Some(props) = coder_props {
                push_vint(&mut header, props.len() as u64);
                header.extend_from_slice(&props);
            }
            header.push(K_CODERS_UNPACK_SIZE);
            push_vint(&mut header, unpack.len() as u64);
            header.push(K_CRC);
            header.push(1);
            header.extend_from_slice(&crc32(&unpack).to_le_bytes());
            header.push(K_END);
            // SubStreamsInfo only when the folder holds more than one
            // file; a single substream is the format default and its
            // digest is the folder digest above.
            if stream_files.len() > 1 {
                header.push(K_SUB_STREAMS_INFO);
                header.push(K_NUM_UNPACK_STREAM);
                push_vint(&mut header, stream_files.len() as u64);
                header.push(K_SIZE);
                for data in &stream_files[..stream_files.len() - 1] {
                    push_vint(&mut header, data.len() as u64);
                }
                header.push(K_CRC);
                header.push(1);
                for data in &stream_files {
                    header.extend_from_slice(&crc32(data).to_le_bytes());
                }
                header.push(K_END);
            }
            header.push(K_END); // main streams info
        }

        // FilesInfo.
        header.push(K_FILES_INFO);
        push_vint(&mut header, self.entries.len() as u64);
        let empty_stream: Vec<bool> = self
            .entries
            .iter()
            .map(|(_, data, _)| data.as_deref().is_none_or(|d| d.is_empty()))
            .collect();
        if empty_stream.iter().any(|&b| b) {
            let mut payload = Vec::new();
            push_bitset(&mut payload, &empty_stream);
            push_property(&mut header, K_EMPTY_STREAM, &payload);
            // Among empty-stream entries: 1 = empty file, 0 = directory.
            let empty_file: Vec<bool> = self
                .entries
                .iter()
                .zip(&empty_stream)
                .filter(|(_, &empty)| empty)
                .map(|((_, data, _), _)| data.is_some())
                .collect();
            let mut payload = Vec::new();
            push_bitset(&mut payload, &empty_file);
            push_property(&mut header, K_EMPTY_FILE, &payload);
        }
        let mut names = vec![0u8]; // names inline, not external
        for (name, _, _) in &self.entries {
            for unit in name.encode_utf16() {
                names.extend_from_slice(&unit.to_le_bytes());
            }
            names.extend_from_slice(&[0, 0]);
        }
        push_property(&mut header, K_NAME, &names);
        // MTime property, only when at least one entry has a
        // representable time; undefined entries clear their bit
        // in the defined-bitset instead of getting a fake epoch.
        let filetimes: Vec<Option<u64>> = self
            .entries
            .iter()
            .map(|(_, _, mtime)| mtime.and_then(unix_to_filetime))
            .collect();
        if filetimes.iter().any(|t| t.is_some()) {
            let mut payload = Vec::new();
            if filetimes.iter().all(|t| t.is_some()) {
                payload.push(1); // all defined
            } else {
                payload.push(0);
                push_bitset(
                    &mut payload,
                    &filetimes.iter().map(|t| t.is_some()).collect::<Vec<_>>(),
                );
            }
            payload.push(0); // times inline, not external
            for ticks in filetimes.iter().flatten() {
                payload.extend_from_slice(&ticks.to_le_bytes());
            }
            push_property(&mut header, K_MTIME, &payload);
        }
        let mut attribs = vec![1u8, 0]; // all defined, inline
        for (_, data, _) in &self.entries {
            // Unix mode in the high 16 bits + 0x8000 marker, as
            // libarchive writes; low bits are Windows attributes.
            let attrib: u32 = if data.is_none() {
                (0o40755 << 16) | 0x8010 // directory
            } else {
                (0o100644 << 16) | 0x8020 // archive
            };
            attribs.extend_from_slice(&attrib.to_le_bytes());
        }
        push_property(&mut header, K_WIN_ATTRIB, &attribs);
        header.push(K_END); // files info
        header.push(K_END); // header

        // Signature header, packed data, header.
        let mut out = Vec::with_capacity(32 + packed.len() + header.len());
        out.extend_from_slice(&SIGNATURE);
        out.extend_from_slice(&[0, 4]); // version 0.4
        let mut start = Vec::with_capacity(20);
        start.extend_from_slice(&(packed.len() as u64).to_le_bytes());
        start.extend_from_slice(&(header.len() as u64).to_le_bytes());
        start.extend_from_slice(&crc32(&header).to_le_bytes());
        out.extend_from_slice(&crc32(&start).to_le_bytes());
        out.extend_from_slice(&start);
        out.extend_from_slice(&packed);
        out.extend_from_slice(&header);
        out
    }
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
    fn lzma_coder_properties_length_validated() {
        // LZMA2 coder properties are exactly one dictionary-size
        // byte; missing/extra bytes must not silently widen the
        // dictionary window, and reserved values are invalid.
        let stream: &[u8] = &[0x01, 0x00, 0x02, b'a', b'b', b'c', 0x00];
        let coder = |id: &[u8], props: &[u8]| Coder {
            id: id.to_vec(),
            num_in: 1,
            num_out: 1,
            props: props.to_vec(),
        };
        for props in [&[][..], &[0, 0][..], &[41][..], &[0xFF][..]] {
            assert!(
                apply_coder(&coder(&[0x21], props), stream, 3, None).is_err(),
                "lzma2 props {props:?}"
            );
        }
        for props in [&[0u8][..], &[40][..]] {
            assert_eq!(
                apply_coder(&coder(&[0x21], props), stream, 3, None).unwrap(),
                b"abc"
            );
        }
        // LZMA coder properties are exactly five bytes.
        for props in [&[0x5D, 0, 0, 0][..], &[0x5D, 0, 0, 0, 0, 0][..]] {
            assert!(
                apply_coder(&coder(&[0x03, 0x01, 0x01], props), stream, 3, None).is_err(),
                "lzma props {props:?}"
            );
        }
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
    #[test]
    fn writer_vint_roundtrip() {
        for value in [
            0,
            1,
            127,
            128,
            16_383,
            16_384,
            (1 << 21) - 1,
            1 << 21,
            (1 << 28) + 5,
            u32::MAX as u64,
            1 << 56,
            u64::MAX,
        ] {
            let mut buf = Vec::new();
            push_vint(&mut buf, value);
            let mut cur = Cursor::new(&buf);
            assert_eq!(cur.vint().unwrap(), value, "vint {value}");
            assert_eq!(cur.pos, buf.len(), "vint {value} consumed all bytes");
        }
    }

    fn writer_sample(compress: bool) -> Vec<u8> {
        // Stream files interleaved with empty/dir entries, so the
        // substream-to-file assignment has to skip correctly.
        let mut w = SevenZipWriter::new();
        w.add_file("hello.txt", &b"Hello, unify explorer!\n".repeat(10));
        w.add_file("empty.txt", b"");
        w.add_dir("dir");
        w.add_file(
            "dir/data.bin",
            &(0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(4),
        );
        w.add_file("ünïcodé.txt", b"unicode\n");
        w.add_dir("dir/nested/");
        w.finish(compress)
    }

    #[test]
    fn writer_roundtrip_stored_and_deflate() {
        for (compress, method) in [(false, "Copy"), (true, "Deflate")] {
            let data = writer_sample(compress);
            assert!(is_7z(&data));
            assert_eq!(&data[6..8], &[0, 4], "version 0.4");
            let entries = list_7z(&data).unwrap();
            let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
            assert_eq!(
                names,
                [
                    "hello.txt",
                    "empty.txt",
                    "dir",
                    "dir/data.bin",
                    "ünïcodé.txt",
                    "dir/nested"
                ],
                "compress={compress}"
            );
            assert!(entries[2].is_dir && entries[5].is_dir);
            assert!(!entries[1].is_dir && entries[1].size == 0);
            for entry in entries.iter().filter(|e| e.has_stream) {
                assert_eq!(entry.method, method, "compress={compress}");
                assert!(entry.solid, "one solid folder");
                assert!(
                    entry.packed_size.is_none(),
                    "solid: no per-entry packed size"
                );
                assert!(entry.folder_packed_size.is_some_and(|n| n > 0));
                assert!(entry.crc32.is_some(), "per-file CRC present");
                assert!(!entry.encrypted);
            }
            assert_eq!(
                read_7z_entry(&data, &entries[0]).unwrap(),
                b"Hello, unify explorer!\n".repeat(10)
            );
            assert_eq!(read_7z_entry(&data, &entries[1]).unwrap(), b"");
            let expect: Vec<u8> = (0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(4);
            assert_eq!(read_7z_entry(&data, &entries[3]).unwrap(), expect);
            assert_eq!(read_7z_entry(&data, &entries[4]).unwrap(), b"unicode\n");

            let dir = tempdir(if compress {
                "writer-deflate"
            } else {
                "writer-copy"
            });
            let written = extract_7z(&data, &dir).unwrap();
            assert_eq!(written.len(), 4);
            assert!(dir.join("dir/nested").is_dir());
            assert_eq!(fs::read(dir.join("dir/data.bin")).unwrap(), expect);
            assert_eq!(fs::read(dir.join("empty.txt")).unwrap(), b"");
            let _ = fs::remove_dir_all(&dir);
        }
        // Deflate must actually shrink this compressible sample.
        assert!(writer_sample(true).len() < writer_sample(false).len());
    }

    #[test]
    fn writer_lzma_coder_roundtrip_and_fallback() {
        // Solid LZMA folder: method lists as LZMA, contents and
        // CRCs round-trip, and it beats the stored size.
        let mut w = SevenZipWriter::new();
        w.add_file("hello.txt", &b"Hello, unify explorer!\n".repeat(50));
        w.add_file("empty.txt", b"");
        w.add_dir("dir");
        w.add_file(
            "dir/data.bin",
            &(0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(8),
        );
        let data = w.finish_with_coder(SevenZipCoder::Lzma);
        let entries = list_7z(&data).unwrap();
        for entry in entries.iter().filter(|e| e.has_stream) {
            assert_eq!(entry.method, "LZMA");
            assert!(entry.solid);
            assert!(entry.crc32.is_some());
        }
        assert_eq!(
            read_7z_entry(&data, &entries[0]).unwrap(),
            b"Hello, unify explorer!\n".repeat(50)
        );
        let expect: Vec<u8> = (0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(8);
        assert_eq!(read_7z_entry(&data, &entries[3]).unwrap(), expect);
        let dir = tempdir("writer-lzma");
        let written = extract_7z(&data, &dir).unwrap();
        assert_eq!(written.len(), 3);
        assert_eq!(fs::read(dir.join("dir/data.bin")).unwrap(), expect);
        let _ = fs::remove_dir_all(&dir);

        // Single file: exact packed size, smaller than unpacked.
        let mut w = SevenZipWriter::new();
        w.add_file("one.txt", &b"single ".repeat(200));
        let data = w.finish_with_coder(SevenZipCoder::Lzma);
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries[0].method, "LZMA");
        assert!(entries[0].packed_size.is_some_and(|n| n < 200));
        assert_eq!(
            read_7z_entry(&data, &entries[0]).unwrap(),
            b"single ".repeat(200)
        );

        // Incompressible data falls back to Copy, honestly listed.
        let mut state = 0x1234_5678u32;
        let noise: Vec<u8> = (0..4096)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        let mut w = SevenZipWriter::new();
        w.add_file("noise.bin", &noise);
        let data = w.finish_with_coder(SevenZipCoder::Lzma);
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries[0].method, "Copy");
        assert_eq!(read_7z_entry(&data, &entries[0]).unwrap(), noise);
    }

    #[test]
    fn writer_mtime_roundtrip() {
        // Fixed instants across files, an empty file, and a dir,
        // plus entries whose time must stay undefined: unknown,
        // and pre-1601 (unrepresentable as FILETIME).
        let mut w = SevenZipWriter::new();
        w.add_dir_with_mtime("dir", Some(1_700_000_000));
        w.add_file_with_mtime("dir/a.txt", b"alpha alpha alpha", Some(1_709_251_199));
        w.add_file_with_mtime("empty.txt", b"", Some(-301_233_599)); // 1960, pre-Unix-epoch
        w.add_file("unknown.txt", b"no time");
        w.add_file_with_mtime("ancient.txt", b"old", Some(-20_000_000_000)); // year 1336
        let data = w.finish(true);
        let entries = list_7z(&data).unwrap();
        let times: Vec<Option<i64>> = entries.iter().map(|e| e.mtime_unix).collect();
        assert_eq!(
            times,
            [
                Some(1_700_000_000),
                Some(1_709_251_199),
                Some(-301_233_599),
                None,
                None,
            ]
        );
        assert_eq!(
            read_7z_entry(&data, &entries[1]).unwrap(),
            b"alpha alpha alpha"
        );

        // All-defined form (no defined-bitset) round-trips too.
        let mut w = SevenZipWriter::new();
        w.add_file_with_mtime("one.txt", b"1", Some(0));
        w.add_dir_with_mtime("d", Some(4_500_000_000)); // year 2112: FILETIME holds it
        let entries = list_7z(&w.finish(false)).unwrap();
        assert_eq!(entries[0].mtime_unix, Some(0));
        assert_eq!(entries[1].mtime_unix, Some(4_500_000_000));

        // No times at all: no MTime property, listing stays None.
        let mut w = SevenZipWriter::new();
        w.add_file("plain.txt", b"p");
        let entries = list_7z(&w.finish(false)).unwrap();
        assert_eq!(entries[0].mtime_unix, None);
    }

    #[test]
    fn writer_only_dirs_empty_and_no_entries() {
        let mut w = SevenZipWriter::new();
        w.add_dir("only");
        w.add_file("only/empty.txt", b"");
        let data = w.finish(true);
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_dir);
        assert_eq!(read_7z_entry(&data, &entries[1]).unwrap(), b"");
        let dir = tempdir("writer-empty-only");
        let written = extract_7z(&data, &dir).unwrap();
        assert_eq!(written.len(), 1);
        assert!(dir.join("only").is_dir());
        let _ = fs::remove_dir_all(&dir);

        // Zero entries is still a valid (header-only) 7z archive;
        // the create-archive layer refuses it before this point.
        let data = SevenZipWriter::new().finish(false);
        assert!(is_7z(&data));
        assert!(list_7z(&data).unwrap().is_empty());
    }

    #[test]
    fn writer_single_file_and_incompressible_fallback() {
        // One stream file: no SubStreamsInfo, folder digest is the
        // file digest; listing must still carry the CRC.
        let mut w = SevenZipWriter::new();
        w.add_file("one.txt", &b"single ".repeat(50));
        let data = w.finish(true);
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries[0].method, "Deflate");
        assert!(!entries[0].solid);
        assert!(entries[0].packed_size.is_some_and(|n| n < 350));
        assert_eq!(entries[0].crc32, Some(crc32(&b"single ".repeat(50))));
        assert_eq!(
            read_7z_entry(&data, &entries[0]).unwrap(),
            b"single ".repeat(50)
        );

        // Deterministic incompressible bytes: compress=true must
        // fall back to Copy rather than grow the payload.
        let mut state = 0x1234_5678u32;
        let noise: Vec<u8> = (0..4096)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        let mut w = SevenZipWriter::new();
        w.add_file("noise.bin", &noise);
        let data = w.finish(true);
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries[0].method, "Copy");
        assert_eq!(read_7z_entry(&data, &entries[0]).unwrap(), noise);
    }

    #[test]
    fn writer_many_files_and_corruption_detected() {
        let mut w = SevenZipWriter::new();
        let mut expected = Vec::new();
        for i in 0..20u8 {
            let body = vec![i; (i as usize + 1) * 37];
            w.add_file(&format!("f{i:02}.bin"), &body);
            expected.push(body);
        }
        let data = w.finish(true);
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries.len(), 20);
        for (entry, body) in entries.iter().zip(&expected) {
            assert_eq!(
                &read_7z_entry(&data, entry).unwrap(),
                body,
                "{}",
                entry.name
            );
        }

        // Flip a packed-data byte in a stored archive: folder/file
        // CRCs must refuse the read, never return corrupt bytes.
        let mut w = SevenZipWriter::new();
        w.add_file("a.txt", b"stored payload for crc check");
        let mut bad = w.finish(false);
        bad[32] ^= 0xFF;
        let entries = list_7z(&bad).unwrap();
        assert!(matches!(
            read_7z_entry(&bad, &entries[0]),
            Err(ArchiveError::CrcMismatch { .. })
        ));
    }
    fn hex_bytes(hex: &str) -> Vec<u8> {
        fixture(hex)
    }

    #[test]
    fn aes_kdf_vectors_and_props_parsing() {
        // Vectors computed independently with Python hashlib
        // (salt || UTF-16LE password || u64-LE counter, repeated
        // 2^cycles into one SHA-256); no py7zr/7z binary exists
        // on the build VM to cross-check against a real writer.
        let cases: &[(&str, &str, u8, &str)] = &[
            (
                "password",
                "",
                0,
                "140053b53e9dd0b594a283c08f6205891b2b7717e32a04e78eaf237208e9d484",
            ),
            (
                "password",
                "0102030405060708",
                1,
                "db310c258ca820101c02677bcfb09dd597c6c253db9055d92a5032a3b61eb4bf",
            ),
            (
                "pässwörd-7z",
                "0102030405060708",
                19,
                "20b5666446a0dcf7f44812726cb576a3475a237aee1465ce395ad4e03097d9b4",
            ),
            (
                "",
                "",
                2,
                "a1e03200f1f82ad2c1cec8795c271aaecf98f5aa2d151d2229ec5fa0c177cf77",
            ),
            // 0x3F direct mode: salt || UTF-16LE password, zero-padded.
            (
                "abc",
                "aabbcc",
                0x3F,
                "aabbcc6100620063000000000000000000000000000000000000000000000000",
            ),
        ];
        for (password, salt, cycles, expected) in cases {
            let key = derive_7z_aes_key(
                &password_utf16le(password.as_bytes()).unwrap(),
                &hex_bytes(salt),
                *cycles,
            )
            .unwrap();
            assert_eq!(key.to_vec(), hex_bytes(expected), "cycles {cycles}");
        }
        // Hostile cycle counts are refused before hashing.
        assert!(matches!(
            derive_7z_aes_key(b"p\x00", b"", 25),
            Err(ArchiveError::Unsupported(_))
        ));
        assert!(matches!(
            derive_7z_aes_key(b"p\x00", b"", 62),
            Err(ArchiveError::Unsupported(_))
        ));
        // Non-UTF-8 password bytes cannot be a Unicode 7z password.
        assert!(password_utf16le(&[0xFF, 0xFE]).is_err());

        // Props: salt 8 + IV 16 at cycles 19 (7-Zip defaults shape).
        let mut props = vec![0xC0 | 19, 0x7F];
        props.extend(1..=8u8);
        props.extend(0x10..0x20u8);
        let parsed = parse_aes_props(&props).unwrap();
        assert_eq!(parsed.num_cycles_power, 19);
        assert_eq!(parsed.salt, (1..=8u8).collect::<Vec<_>>());
        assert_eq!(parsed.iv, (0x10..0x20u8).collect::<Vec<_>>().as_slice());
        // Short IV zero-pads; no salt/IV is a lone first byte.
        let parsed = parse_aes_props(&[0x40 | 5, 0x07, 9, 9, 9, 9, 9, 9, 9, 9]).unwrap();
        assert!(parsed.salt.is_empty());
        assert_eq!(&parsed.iv[..8], &[9; 8]);
        assert_eq!(&parsed.iv[8..], &[0; 8]);
        let parsed = parse_aes_props(&[7]).unwrap();
        assert_eq!(parsed.num_cycles_power, 7);
        assert!(parsed.salt.is_empty() && parsed.iv == [0u8; 16]);
        // Truncated / size-mismatched props are corrupt, not guessed.
        assert!(parse_aes_props(&[]).is_err());
        assert!(parse_aes_props(&[0xC0 | 19]).is_err());
        assert!(parse_aes_props(&[0xC0 | 19, 0x7F, 1, 2, 3]).is_err());
        assert!(parse_aes_props(&[7, 0]).is_err());
    }

    #[test]
    fn aes_cbc_truncated_and_size_mismatch_refused() {
        let props = AesProps {
            salt: Vec::new(),
            iv: [0u8; 16],
            num_cycles_power: 0,
        };
        // Not a whole number of blocks: truncated/corrupt.
        assert!(aes_cbc_decrypt(&props, b"pw", &[0u8; 15], 15).is_err());
        // Declared unpack size beyond the packed data, and packed
        // data more than one partial block beyond it.
        assert!(aes_cbc_decrypt(&props, b"pw", &[0u8; 16], 17).is_err());
        assert!(aes_cbc_decrypt(&props, b"pw", &[0u8; 32], 15).is_err());
        assert_eq!(
            aes_cbc_decrypt(&props, b"pw", &[0u8; 16], 16)
                .unwrap()
                .len(),
            16
        );
    }

    #[test]
    fn aes_deflate_solid_fixture() {
        // Spec-built fixture (Python hashlib KDF + OpenSSL
        // AES-256-CBC + zlib deflate; see docs/CORE_SUITE_GAPS.md
        // for provenance/limits): solid Deflate+AES folder, two
        // files, cycles=19, salt 8, IV 16, non-ASCII password
        // proving the UTF-16LE conversion.
        let data = fixture(include_str!("sevenzip_fixture_aes_deflate.hex"));
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| e.encrypted && e.solid));
        assert_eq!(entries[0].method, "Deflate+AES-256");
        // No password: refused as password-required, not garbage.
        let err = read_7z_entry(&data, &entries[0]).unwrap_err();
        assert!(err.to_string().contains("password required"), "{err}");
        // Wrong password: honest wrong-password-or-corrupt.
        let err = read_7z_entry_with_password(&data, &entries[0], Some(b"wrong")).unwrap_err();
        assert!(
            err.to_string().contains("wrong password or corrupt"),
            "{err}"
        );
        let password = "pässwörd-7z".as_bytes();
        assert_eq!(
            read_7z_entry_index_with_password(&data, 0, Some(password)).unwrap(),
            b"AES-256 encrypted deflate content in 7z! ".repeat(12)
        );
        let expect: Vec<u8> = (0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(2);
        assert_eq!(
            read_7z_entry_index_with_password(&data, 1, Some(password)).unwrap(),
            expect
        );
        // Extract without a password aborts before creating dest;
        // with a wrong one it writes nothing either.
        let dir = tempdir("aes-deflate");
        let dest = dir.join("out");
        assert!(extract_7z(&data, &dest).is_err());
        assert!(!dest.exists());
        assert!(extract_7z_with_password(&data, &dest, Some(b"wrong")).is_err());
        let written = extract_7z_with_password(&data, &dest, Some(password)).unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(fs::read(dest.join("dir/second.bin")).unwrap(), expect);
        let _ = fs::remove_dir_all(&dir);
        // Truncated archive: refused, never partially read.
        assert!(list_7z_with_password(&data[..data.len() / 2], Some(password)).is_err());
    }

    #[test]
    fn aes_lzma_fixture() {
        // Spec-built (hashlib + OpenSSL + liblzma raw LZMA1):
        // LZMA+AES, cycles=3, no salt, IV 16 — the usual 7-Zip
        // chain shape.
        let data = fixture(include_str!("sevenzip_fixture_aes_lzma.hex"));
        let entries = list_7z(&data).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].encrypted);
        assert_eq!(entries[0].method, "LZMA+AES-256");
        assert!(read_7z_entry(&data, &entries[0]).is_err());
        assert!(read_7z_entry_with_password(&data, &entries[0], Some(b"nope")).is_err());
        assert_eq!(
            read_7z_entry_with_password(&data, &entries[0], Some(b"lzma-secret")).unwrap(),
            b"LZMA then AES-256: the usual 7-Zip chain. ".repeat(20)
        );
    }

    #[test]
    fn aes_encrypted_header_fixture() {
        // Spec-built (hashlib + OpenSSL): Copy+AES main folder
        // (salt 4, short 8-byte IV) plus an AES-encrypted header
        // ("encrypt file names"), same password.
        let data = fixture(include_str!("sevenzip_fixture_aes_header.hex"));
        // Without a password the archive cannot even list, and
        // says so instead of listing empty.
        let err = list_7z(&data).unwrap_err();
        assert!(err.to_string().contains("password required"), "{err}");
        let err = list_7z_with_password(&data, Some(b"wrong")).unwrap_err();
        assert!(
            err.to_string().contains("wrong password or corrupt"),
            "{err}"
        );
        let entries = list_7z_with_password(&data, Some(b"header-pw")).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["secret.txt", "empty.txt"]);
        assert!(entries[0].encrypted);
        assert_eq!(
            read_7z_entry_index_with_password(&data, 0, Some(b"header-pw")).unwrap(),
            b"header-encrypted secret file contents\n".repeat(4)
        );
        assert_eq!(
            read_7z_entry_index_with_password(&data, 1, Some(b"header-pw")).unwrap(),
            b""
        );
        let dir = tempdir("aes-header");
        let written = extract_7z_with_password(&data, &dir, Some(b"header-pw")).unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(
            fs::read(dir.join("secret.txt")).unwrap(),
            b"header-encrypted secret file contents\n".repeat(4)
        );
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
    fn extract_restores_mtimes() {
        // Nested dirs, odd second, 1960, and an entry with no
        // MTime (left at extraction time, not stamped epoch).
        let mut w = SevenZipWriter::new();
        w.add_dir_with_mtime("a", Some(1_600_000_000));
        w.add_dir_with_mtime("a/b", Some(1_650_000_001));
        w.add_file_with_mtime("a/b/odd.txt", b"odd", Some(1_709_251_199));
        w.add_file_with_mtime("a/old.txt", b"old", Some(-301_233_599)); // 1960
        w.add_file("unknown.txt", b"no time");
        let dir = tempdir("mtime");
        let report = extract_7z_with_report(&w.finish(true), &dir).unwrap();
        assert_eq!(report.written.len(), 3);
        assert_eq!(report.mtimes_restored, 4, "{:?}", report.mtime_warnings);
        assert!(report.mtime_warnings.is_empty());
        assert_eq!(mtime_of(&dir.join("a")), 1_600_000_000);
        assert_eq!(mtime_of(&dir.join("a/b")), 1_650_000_001);
        assert_eq!(mtime_of(&dir.join("a/b/odd.txt")), 1_709_251_199);
        assert_eq!(mtime_of(&dir.join("a/old.txt")), -301_233_599);
        assert!(mtime_of(&dir.join("unknown.txt")) > 1_700_000_000);
        let _ = fs::remove_dir_all(&dir);
    }

    // Third-party interop fixtures, written by py7zr 1.1.4
    // (Python 3.12) — a real third-party 7z writer, unlike the
    // spec-built AES fixtures above. Generation, with source
    // files hello.txt / dir/data.bin / empty.txt (contents
    // asserted below, mtimes fixed at Unix 1700000000):
    //   plain:  SevenZipFile(out, "w",
    //             filters=[{"id": FILTER_LZMA, "preset": 6}])
    //           (py7zr's default filter chain adds BCJ, which
    //           this reader honestly refuses, so the plain
    //           fixture pins the LZMA coder explicitly)
    //   aes:    SevenZipFile(out, "w", password="py7zr-secret")
    //           -> solid LZMA2+AES-256 folder, plain header
    //   header: SevenZipFile(out, "w", password="py7zr-header",
    //             header_encryption=True)
    //           -> solid LZMA2+AES-256 folder, AES-encrypted
    //              header ("encrypt file names")
    // Salt/IV are py7zr's random per-archive values, pinned as
    // generated; the passwords are test-only, as above. This
    // proves py7zr-written archives read here; a real 7-Zip
    // binary archive is still not directly tested (no 7-Zip
    // binary on the build VM).

    fn py7zr_fixture_contents() -> (Vec<u8>, Vec<u8>) {
        (
            b"py7zr-written AES-256 interop fixture for CrabbyFiles.\n".repeat(8),
            (0..256).map(|i| i as u8).collect::<Vec<_>>().repeat(2),
        )
    }

    #[test]
    fn py7zr_plain_lzma_fixture() {
        let data = fixture(include_str!("sevenzip_fixture_py7zr_lzma.hex"));
        let entries = list_7z(&data).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["hello.txt", "dir/data.bin", "empty.txt"]);
        assert!(entries.iter().all(|e| !e.encrypted));
        assert_eq!(entries[0].method, "LZMA");
        let (hello, bin) = py7zr_fixture_contents();
        assert_eq!(
            read_7z_entry_index_with_password(&data, 0, None).unwrap(),
            hello
        );
        assert_eq!(
            read_7z_entry_index_with_password(&data, 1, None).unwrap(),
            bin
        );
        assert_eq!(
            read_7z_entry_index_with_password(&data, 2, None).unwrap(),
            b""
        );
    }

    #[test]
    fn py7zr_aes_fixture() {
        // py7zr-written solid LZMA2+AES-256, plain header: the
        // entries list without a password and decrypt with it.
        let data = fixture(include_str!("sevenzip_fixture_py7zr_aes.hex"));
        let entries = list_7z(&data).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["hello.txt", "dir/data.bin", "empty.txt"]);
        assert!(entries[0].encrypted && entries[0].solid);
        assert_eq!(entries[0].method, "AES-256+LZMA2");
        // No password: refused as password-required, not garbage.
        let err = read_7z_entry(&data, &entries[0]).unwrap_err();
        assert!(err.to_string().contains("password required"), "{err}");
        // Wrong password: honest wrong-password-or-corrupt.
        let err = read_7z_entry_with_password(&data, &entries[0], Some(b"wrong")).unwrap_err();
        assert!(
            err.to_string().contains("wrong password or corrupt"),
            "{err}"
        );
        let (hello, bin) = py7zr_fixture_contents();
        let password = b"py7zr-secret";
        assert_eq!(
            read_7z_entry_index_with_password(&data, 0, Some(password)).unwrap(),
            hello
        );
        assert_eq!(
            read_7z_entry_index_with_password(&data, 1, Some(password)).unwrap(),
            bin
        );
        assert_eq!(
            read_7z_entry_index_with_password(&data, 2, Some(password)).unwrap(),
            b""
        );
        // Extract without a password aborts before creating dest.
        let dir = tempdir("py7zr-aes");
        let dest = dir.join("out");
        assert!(extract_7z(&data, &dest).is_err());
        assert!(!dest.exists());
        let written = extract_7z_with_password(&data, &dest, Some(password)).unwrap();
        assert_eq!(written.len(), 3);
        assert_eq!(fs::read(dest.join("hello.txt")).unwrap(), hello);
        assert_eq!(fs::read(dest.join("dir/data.bin")).unwrap(), bin);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn py7zr_aes_header_fixture() {
        // py7zr-written header-encrypted archive ("encrypt file
        // names"): cannot list without the password, lists and
        // decrypts with it.
        let data = fixture(include_str!("sevenzip_fixture_py7zr_aes_header.hex"));
        let err = list_7z(&data).unwrap_err();
        assert!(err.to_string().contains("password required"), "{err}");
        let err = list_7z_with_password(&data, Some(b"wrong")).unwrap_err();
        assert!(
            err.to_string().contains("wrong password or corrupt"),
            "{err}"
        );
        let password = b"py7zr-header";
        let entries = list_7z_with_password(&data, Some(password)).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["hello.txt", "dir/data.bin", "empty.txt"]);
        assert!(entries[0].encrypted);
        assert_eq!(entries[0].method, "AES-256+LZMA2");
        let (hello, bin) = py7zr_fixture_contents();
        assert_eq!(
            read_7z_entry_index_with_password(&data, 0, Some(password)).unwrap(),
            hello
        );
        assert_eq!(
            read_7z_entry_index_with_password(&data, 1, Some(password)).unwrap(),
            bin
        );
        let dir = tempdir("py7zr-aes-header");
        let dest = dir.join("out");
        assert!(extract_7z(&data, &dest).is_err());
        assert!(!dest.exists());
        let written = extract_7z_with_password(&data, &dest, Some(password)).unwrap();
        assert_eq!(written.len(), 3);
        assert_eq!(fs::read(dest.join("dir/data.bin")).unwrap(), bin);
        let _ = fs::remove_dir_all(&dir);
    }
}

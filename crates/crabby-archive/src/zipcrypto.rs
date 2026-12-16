//! Traditional ZIP password decryption ("ZipCrypto", APPNOTE
//! §6.1) for stored and deflated entries.
//!
//! Why only traditional: WinZip AES entries (method 99) derive
//! keys with PBKDF2-HMAC-SHA1 and authenticate with HMAC-SHA1,
//! and there is no audited SHA-1 in the workspace dependency
//! tree (the same reason `crabby-security` refuses SHA-1 TOTP).
//! Writing our own SHA-1 for production decryption would break
//! the audited-crypto policy, so AES entries are refused with
//! that reason until an audited SHA-1 is adopted through the
//! dependency-audit process. Strong-encryption flag (bit 6)
//! entries and encrypted entries using compression methods
//! other than stored (0) / deflate (8) are likewise refused,
//! never guessed at.
//!
//! ZipCrypto itself is a weak, legacy cipher (known-plaintext
//! attacks are practical). Implementing the *decryptor* is
//! format compatibility for archives users already have; this
//! crate deliberately offers no ZipCrypto *writer* in its
//! public API, so we never steer anyone into creating new
//! weakly-protected archives. The encryptor below exists only
//! under `#[cfg(test)]` to generate fixtures programmatically.
//!
//! Passwords are raw bytes. The ZIP spec historically used
//! code-page bytes; modern tools write UTF-8 (flag bit 11).
//! Callers pass exactly the bytes the creating tool used —
//! for a GUI prompt that is the UTF-8 encoding of the typed
//! password, matching Info-ZIP/7-Zip behaviour for non-ASCII
//! passwords created on UTF-8 systems.
//!
//! Wrong-password handling is honest: the 12-byte encryption
//! header's check byte rejects ~255/256 of wrong passwords
//! immediately, and the survivors are caught by the deflate
//! stream, the uncompressed-size check, and the entry CRC-32.
//! A wrong password therefore never yields `Ok` bytes; it
//! yields [`ArchiveError::Invalid`] with a wrong-password
//! message (post-header failures say "wrong password or
//! corrupt entry", because those two are indistinguishable
//! once the check byte has passed by chance).

use crabby_core::archive::{crc32, inflate_capped, ArchiveError, ExtractionBudget, Result};

/// How a ZIP entry is protected, as far as the central
/// directory says. Used to give precise refusals instead of a
/// generic "password-protected".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZipEncryption {
    /// Flag bit 0 clear.
    None,
    /// Traditional ZipCrypto: decryptable with a password via
    /// [`decrypt_zip_entry`].
    Traditional,
    /// WinZip AES (method 99): refused, see module docs.
    WinZipAes,
    /// Strong-encryption flag (bit 6): refused.
    Strong,
}

impl ZipEncryption {
    pub fn label(&self) -> &'static str {
        match self {
            ZipEncryption::None => "not encrypted",
            ZipEncryption::Traditional => "traditional ZIP password (ZipCrypto)",
            ZipEncryption::WinZipAes => "WinZip AES",
            ZipEncryption::Strong => "ZIP strong encryption",
        }
    }
    /// The refusal for kinds we cannot decrypt, `None` for
    /// kinds we can (or that need no decryption).
    pub(crate) fn refusal(&self) -> Option<ArchiveError> {
        match self {
            ZipEncryption::None | ZipEncryption::Traditional => None,
            ZipEncryption::WinZipAes => Some(ArchiveError::Unsupported(
                "WinZip AES encrypted ZIP entry (needs HMAC-SHA1; no audited SHA-1 in tree yet)",
            )),
            ZipEncryption::Strong => Some(ArchiveError::Unsupported("ZIP strong-encryption entry")),
        }
    }
}

/// One central-directory record, with the fields core's
/// `ZipEntry` drops (flags, DOS time) that decryption needs.
struct CentralEntry {
    flags: u16,
    method: u16,
    dos_time: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
}

impl CentralEntry {
    fn encryption(&self) -> ZipEncryption {
        if self.method == 99 {
            ZipEncryption::WinZipAes
        } else if self.flags & 0x0040 != 0 {
            ZipEncryption::Strong
        } else if self.flags & 0x0001 != 0 {
            ZipEncryption::Traditional
        } else {
            ZipEncryption::None
        }
    }
    /// Encryption-header check byte (APPNOTE §6.1): high byte
    /// of the CRC-32, or — when flag bit 3 says a data
    /// descriptor follows the data (so the local CRC was not
    /// known when the header was written) — high byte of the
    /// DOS modification time.
    fn check_byte(&self) -> u8 {
        if self.flags & 0x0008 != 0 {
            (self.dos_time >> 8) as u8
        } else {
            (self.crc32 >> 24) as u8
        }
    }
}

fn u16le(d: &[u8], o: usize) -> Result<u16> {
    d.get(o..o + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or(ArchiveError::Invalid("truncated zip"))
}
fn u32le(d: &[u8], o: usize) -> Result<u32> {
    d.get(o..o + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(ArchiveError::Invalid("truncated zip"))
}

/// Walk the central directory. ZIP64 and multi-disk archives
/// are refused (core's lister refuses them too, so an
/// `ArchiveDoc` never contains one; this keeps the standalone
/// API equally honest).
fn central_entries(data: &[u8]) -> Result<Vec<CentralEntry>> {
    if data.len() < 22 {
        return Err(ArchiveError::Invalid("too small for zip"));
    }
    let search_start = data.len().saturating_sub(22 + 65536);
    let mut eocd = None;
    for i in (search_start..=data.len() - 22).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            let comment_len = u16le(data, i + 20)? as usize;
            if i + 22 + comment_len == data.len() {
                eocd = Some(i);
                break;
            }
        }
    }
    let eocd = eocd.ok_or(ArchiveError::Invalid("end of central directory not found"))?;
    if u16le(data, eocd + 4)? != 0 || u16le(data, eocd + 6)? != 0 {
        return Err(ArchiveError::Unsupported("multi-disk zip"));
    }
    let total = u16le(data, eocd + 10)? as usize;
    let cd_offset = u32le(data, eocd + 16)?;
    if total == 0xFFFF || cd_offset == 0xFFFF_FFFF {
        return Err(ArchiveError::Unsupported("zip64"));
    }
    let mut entries = Vec::with_capacity(total);
    let mut pos = cd_offset as usize;
    for _ in 0..total {
        if data.get(pos..pos + 4) != Some(b"PK\x01\x02") {
            return Err(ArchiveError::Invalid("bad central directory signature"));
        }
        let entry = CentralEntry {
            flags: u16le(data, pos + 8)?,
            method: u16le(data, pos + 10)?,
            dos_time: u16le(data, pos + 12)?,
            crc32: u32le(data, pos + 16)?,
            compressed_size: u32le(data, pos + 20)? as u64,
            uncompressed_size: u32le(data, pos + 24)? as u64,
            local_header_offset: u32le(data, pos + 42)? as u64,
        };
        if entry.compressed_size == 0xFFFF_FFFF
            || entry.uncompressed_size == 0xFFFF_FFFF
            || entry.local_header_offset == 0xFFFF_FFFF
        {
            return Err(ArchiveError::Unsupported("zip64"));
        }
        let name_len = u16le(data, pos + 28)? as usize;
        let extra_len = u16le(data, pos + 30)? as usize;
        let comment_len = u16le(data, pos + 32)? as usize;
        entries.push(entry);
        pos = pos
            .checked_add(46 + name_len + extra_len + comment_len)
            .ok_or(ArchiveError::Invalid("central directory overflow"))?;
    }
    Ok(entries)
}

/// Classify entry `index`'s protection without a password.
pub fn zip_entry_encryption(data: &[u8], index: usize) -> Result<ZipEncryption> {
    let entries = central_entries(data)?;
    entries
        .get(index)
        .map(|e| e.encryption())
        .ok_or(ArchiveError::Invalid("archive entry index"))
}

// ---------- ZipCrypto key schedule (APPNOTE §6.1) ----------

const fn make_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}
const CRC_TABLE: [u32; 256] = make_crc_table();

/// Raw CRC-32 step as the key schedule uses it: no pre/post
/// inversion (unlike the file CRC-32 in `crabby_core`).
fn crc32_raw(crc: u32, byte: u8) -> u32 {
    (crc >> 8) ^ CRC_TABLE[((crc ^ byte as u32) & 0xFF) as usize]
}

struct Keys {
    key0: u32,
    key1: u32,
    key2: u32,
}

impl Keys {
    fn new(password: &[u8]) -> Self {
        let mut keys = Keys {
            key0: 0x1234_5678,
            key1: 0x2345_6789,
            key2: 0x3456_7890,
        };
        for &b in password {
            keys.update(b);
        }
        keys
    }
    fn update(&mut self, plain: u8) {
        self.key0 = crc32_raw(self.key0, plain);
        self.key1 = self
            .key1
            .wrapping_add(self.key0 & 0xFF)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        self.key2 = crc32_raw(self.key2, (self.key1 >> 24) as u8);
    }
    fn magic_byte(&self) -> u8 {
        let temp = self.key2 | 2;
        ((temp.wrapping_mul(temp ^ 1)) >> 8) as u8
    }
    fn decrypt_byte(&mut self, cipher: u8) -> u8 {
        let plain = cipher ^ self.magic_byte();
        self.update(plain);
        plain
    }
    #[cfg(test)]
    fn encrypt_byte(&mut self, plain: u8) -> u8 {
        let cipher = plain ^ self.magic_byte();
        self.update(plain);
        cipher
    }
    /// Best-effort scrub of password-derived state.
    fn scrub(&mut self) {
        self.key0 = 0;
        self.key1 = 0;
        self.key2 = 0;
        std::hint::black_box(&*self);
    }
}

/// Decrypt traditional-ZipCrypto entry `index` of the ZIP in
/// `data` with `password` (raw bytes, see module docs) and
/// return the decompressed, CRC-verified contents.
///
/// Refuses honestly: unencrypted entries (`Invalid`, caller
/// should use the plain reader), WinZip AES / strong
/// encryption / non-stored-non-deflate methods
/// (`Unsupported` with the reason), ZIP64 and multi-disk
/// archives (`Unsupported`), and wrong passwords (`Invalid`,
/// never `Ok` garbage). Declared sizes go through core's
/// extraction budget before any decryption or inflation.
pub fn decrypt_zip_entry(data: &[u8], index: usize, password: &[u8]) -> Result<Vec<u8>> {
    let entries = central_entries(data)?;
    let entry = entries
        .get(index)
        .ok_or(ArchiveError::Invalid("archive entry index"))?;
    match entry.encryption() {
        ZipEncryption::Traditional => {}
        ZipEncryption::None => {
            return Err(ArchiveError::Invalid("zip entry is not encrypted"));
        }
        other => return Err(other.refusal().expect("refusal for unsupported kind")),
    }
    if !matches!(entry.method, 0 | 8) {
        return Err(ArchiveError::Unsupported(
            "encrypted zip entry compression method (only stored/deflate decrypt)",
        ));
    }
    // Budget on declared sizes before allocating or inflating.
    ExtractionBudget::default()
        .check_single(entry.uncompressed_size, Some(entry.compressed_size))?;
    if entry.compressed_size < 12 {
        return Err(ArchiveError::Invalid(
            "encrypted zip entry shorter than its 12-byte encryption header",
        ));
    }
    let pos = usize::try_from(entry.local_header_offset)
        .map_err(|_| ArchiveError::Invalid("local header offset overflow"))?;
    if data.get(pos..pos + 4) != Some(b"PK\x03\x04") {
        return Err(ArchiveError::Invalid("bad local header signature"));
    }
    let name_len = u16le(data, pos + 26)? as usize;
    let extra_len = u16le(data, pos + 28)? as usize;
    let start = pos
        .checked_add(30 + name_len + extra_len)
        .ok_or(ArchiveError::Invalid("local header overflow"))?;
    let payload_len = usize::try_from(entry.compressed_size)
        .map_err(|_| ArchiveError::Invalid("compressed size overflow"))?;
    let end = start
        .checked_add(payload_len)
        .ok_or(ArchiveError::Invalid("entry data overflow"))?;
    let payload = data
        .get(start..end)
        .ok_or(ArchiveError::Invalid("truncated entry data"))?;

    let mut keys = Keys::new(password);
    let mut plain = Vec::with_capacity(payload_len);
    for &c in payload {
        plain.push(keys.decrypt_byte(c));
    }
    keys.scrub();
    // plain[..11] is random padding; plain[11] is the check byte.
    if plain[11] != entry.check_byte() {
        return Err(ArchiveError::Invalid(
            "wrong password for encrypted zip entry",
        ));
    }
    let compressed = &plain[12..];
    // From here a failure is either a wrong password that
    // passed the 1-byte check by chance or a corrupt entry;
    // the two are indistinguishable, so say both.
    let out = match entry.method {
        0 => compressed.to_vec(),
        8 => inflate_capped(compressed, entry.uncompressed_size)
            .map_err(|_| ArchiveError::Invalid("wrong password or corrupt encrypted zip entry"))?,
        _ => unreachable!("method checked above"),
    };
    if out.len() as u64 != entry.uncompressed_size || crc32(&out) != entry.crc32 {
        return Err(ArchiveError::Invalid(
            "wrong password or corrupt encrypted zip entry",
        ));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    //! Programmatic ZipCrypto fixture builder (tests only —
    //! see module docs for why there is no public writer).
    //! Builds a classic (non-ZIP64) ZIP with traditional
    //! encryption, stored or deflated, with or without a
    //! data descriptor (flag bit 3), from a caller-supplied
    //! 11-byte encryption-header pad so fixtures are
    //! deterministic. Cross-checked against Info-ZIP `zip`
    //! output and Python `zipfile` during development; the
    //! known-vector tests below pin that interop in-tree.

    use super::*;
    use crabby_core::archive::deflate;

    pub struct FixtureEntry<'a> {
        pub name: &'a str,
        pub data: &'a [u8],
        pub compress: bool,
        /// `None` = stored unencrypted in the same archive.
        pub password: Option<&'a [u8]>,
        pub data_descriptor: bool,
        pub header_pad: [u8; 11],
    }

    impl<'a> FixtureEntry<'a> {
        pub fn encrypted(name: &'a str, data: &'a [u8], password: &'a [u8]) -> Self {
            Self {
                name,
                data,
                compress: false,
                password: Some(password),
                data_descriptor: false,
                header_pad: *b"crabby-pad!",
            }
        }
    }

    pub fn build_zip(entries: &[FixtureEntry<'_>]) -> Vec<u8> {
        // Fixed DOS date/time: 2024-01-02 03:04:06.
        let dos_time: u16 = (3 << 11) | (4 << 5) | 3;
        let dos_date: u16 = ((2024 - 1980) << 9) | (1 << 5) | 2;
        let mut out = Vec::new();
        let mut central = Vec::new();
        for e in entries {
            let crc = crc32(e.data);
            let (method, compressed) = if e.compress {
                (8u16, deflate(e.data))
            } else {
                (0u16, e.data.to_vec())
            };
            let mut flags: u16 = 0;
            let payload = match e.password {
                Some(password) => {
                    flags |= 0x0001;
                    if e.data_descriptor {
                        flags |= 0x0008;
                    }
                    let check = if e.data_descriptor {
                        (dos_time >> 8) as u8
                    } else {
                        (crc >> 24) as u8
                    };
                    let mut keys = Keys::new(password);
                    let mut enc = Vec::with_capacity(12 + compressed.len());
                    for &b in e.header_pad.iter().chain(std::iter::once(&check)) {
                        enc.push(keys.encrypt_byte(b));
                    }
                    for &b in &compressed {
                        enc.push(keys.encrypt_byte(b));
                    }
                    keys.scrub();
                    enc
                }
                None => compressed,
            };
            let local_offset = out.len() as u32;
            let (local_crc, local_csize, local_usize) = if e.data_descriptor && e.password.is_some()
            {
                (0, 0, 0)
            } else {
                (crc, payload.len() as u32, e.data.len() as u32)
            };
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&dos_time.to_le_bytes());
            out.extend_from_slice(&dos_date.to_le_bytes());
            out.extend_from_slice(&local_crc.to_le_bytes());
            out.extend_from_slice(&local_csize.to_le_bytes());
            out.extend_from_slice(&local_usize.to_le_bytes());
            out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(e.name.as_bytes());
            out.extend_from_slice(&payload);
            if e.data_descriptor && e.password.is_some() {
                out.extend_from_slice(b"PK\x07\x08");
                out.extend_from_slice(&crc.to_le_bytes());
                out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
                out.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
            }
            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&20u16.to_le_bytes()); // version made by
            central.extend_from_slice(&20u16.to_le_bytes()); // version needed
            central.extend_from_slice(&flags.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&dos_time.to_le_bytes());
            central.extend_from_slice(&dos_date.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            central.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra
            central.extend_from_slice(&0u16.to_le_bytes()); // comment
            central.extend_from_slice(&0u16.to_le_bytes()); // disk start
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(e.name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::{build_zip, FixtureEntry};
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    // Known vectors generated 2026-12-16 with Info-ZIP
    // `zip -X -P crabby-test-password` (traditional
    // encryption, data-descriptor flag set), file mtime
    // 2024-01-02 03:04:06 UTC, and verified readable by
    // Python `zipfile` and `unzip -P` before being pinned
    // here as hex. Plaintexts are stated in each test.
    const INFOZIP_STORED_HEX: &str = "504b03040a0009000000831822585087c1ad280000001c0000000a00000073746f7265642e747874e3e457d16fee93e68b39ed0a0abdbdc572eb1f9f70955b15cffc08d5a7a3d295649bf7fd6bb4f66d504b07085087c1ad280000001c000000504b01021e030a0009000000831822585087c1ad280000001c0000000a0000000000000000000000b0810000000073746f7265642e747874504b0506000000000100010038000000600000000000";
    const INFOZIP_DEFLATED_HEX: &str = "504b030414000b00080083182258da660daf4a000000b9060000070000006269672e747874fa98eb150bd4e865ad06dc596c5ee893518b4c0e642ac5aa0d70f1f98da0dfc17b355ca333bd5dd0c5295442a7c81cd81c1511995f68d09c99d3eb681526b84f9286daa292a152fb9d64504b0708da660daf4a000000b9060000504b01021e0314000b00080083182258da660daf4a000000b9060000070000000000000001000000b081000000006269672e747874504b05060000000001000100350000007f0000000000";

    #[test]
    fn infozip_known_vectors_decrypt() {
        let stored = unhex(INFOZIP_STORED_HEX);
        assert_eq!(
            zip_entry_encryption(&stored, 0).unwrap(),
            ZipEncryption::Traditional
        );
        assert_eq!(
            decrypt_zip_entry(&stored, 0, b"crabby-test-password").unwrap(),
            b"stored entry contents 12345\n"
        );
        let deflated = unhex(INFOZIP_DEFLATED_HEX);
        assert_eq!(
            decrypt_zip_entry(&deflated, 0, b"crabby-test-password").unwrap(),
            ("CrabbyFiles archive decryption round trip. ".repeat(40) + "\n").into_bytes()
        );
        for zip in [&stored, &deflated] {
            let err = decrypt_zip_entry(zip, 0, b"wrong-password").unwrap_err();
            assert!(err.to_string().contains("wrong password"), "{err}");
        }
    }

    #[test]
    fn programmatic_round_trip_stored_and_deflated() {
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let text = b"deflate me, traditionally ".repeat(400);
        let zip = build_zip(&[
            FixtureEntry::encrypted("stored.bin", &big, b"hunter2"),
            FixtureEntry {
                compress: true,
                ..FixtureEntry::encrypted("text.txt", &text, b"hunter2")
            },
            FixtureEntry {
                compress: true,
                data_descriptor: true,
                ..FixtureEntry::encrypted("dd.txt", &text, b"other-password")
            },
            FixtureEntry::encrypted("empty.txt", b"", b"hunter2"),
        ]);
        assert_eq!(decrypt_zip_entry(&zip, 0, b"hunter2").unwrap(), big);
        assert_eq!(decrypt_zip_entry(&zip, 1, b"hunter2").unwrap(), text);
        assert_eq!(decrypt_zip_entry(&zip, 2, b"other-password").unwrap(), text);
        assert_eq!(decrypt_zip_entry(&zip, 3, b"hunter2").unwrap(), b"");
        // Per-entry passwords: the other entry's password fails.
        assert!(decrypt_zip_entry(&zip, 0, b"other-password").is_err());
        assert!(decrypt_zip_entry(&zip, 2, b"hunter2").is_err());
    }

    #[test]
    fn wrong_password_never_succeeds_even_past_check_byte() {
        // Find a wrong password whose check byte passes by
        // chance (expected ~1 in 256) using the raw key
        // schedule, then prove the full decryptor still
        // refuses it via size/CRC instead of returning garbage.
        let data = b"check byte false positives must not leak plaintext";
        let zip = build_zip(&[FixtureEntry::encrypted("a.txt", data, b"right")]);
        let entry = &central_entries(&zip).unwrap()[0];
        let payload_start = 30 + "a.txt".len();
        let payload = &zip[payload_start..payload_start + entry.compressed_size as usize];
        let mut false_positive = None;
        for i in 0..100_000u32 {
            let candidate = format!("wrong-{i}");
            let mut keys = Keys::new(candidate.as_bytes());
            let mut header = [0u8; 12];
            for (slot, &c) in header.iter_mut().zip(payload.iter()) {
                *slot = keys.decrypt_byte(c);
            }
            if header[11] == entry.check_byte() {
                false_positive = Some(candidate);
                break;
            }
        }
        let candidate = false_positive.expect("a check-byte false positive within 100k tries");
        let err = decrypt_zip_entry(&zip, 0, candidate.as_bytes()).unwrap_err();
        assert!(
            err.to_string().contains("wrong password or corrupt"),
            "{err}"
        );
    }

    #[test]
    fn raw_byte_and_empty_passwords() {
        let zip = build_zip(&[
            FixtureEntry::encrypted("a.bin", b"raw bytes", &[0xFF, 0x00, 0xFE, 0x80]),
            FixtureEntry::encrypted("b.bin", b"empty password", b""),
        ]);
        assert_eq!(
            decrypt_zip_entry(&zip, 0, &[0xFF, 0x00, 0xFE, 0x80]).unwrap(),
            b"raw bytes"
        );
        assert_eq!(decrypt_zip_entry(&zip, 1, b"").unwrap(), b"empty password");
        assert!(decrypt_zip_entry(&zip, 1, b"not-empty").is_err());
    }

    #[test]
    fn refusals_are_specific() {
        // Unencrypted entry: caller error, not a decryption.
        let plain = build_zip(&[FixtureEntry {
            password: None,
            ..FixtureEntry::encrypted("a.txt", b"plain", b"pw")
        }]);
        assert_eq!(
            zip_entry_encryption(&plain, 0).unwrap(),
            ZipEncryption::None
        );
        assert!(decrypt_zip_entry(&plain, 0, b"pw")
            .unwrap_err()
            .to_string()
            .contains("not encrypted"));

        // WinZip AES (method 99 in both headers).
        let mut aes = build_zip(&[FixtureEntry::encrypted("a.txt", b"secret", b"pw")]);
        aes[8..10].copy_from_slice(&99u16.to_le_bytes());
        let cd = aes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        aes[cd + 10..cd + 12].copy_from_slice(&99u16.to_le_bytes());
        assert_eq!(
            zip_entry_encryption(&aes, 0).unwrap(),
            ZipEncryption::WinZipAes
        );
        let err = decrypt_zip_entry(&aes, 0, b"pw").unwrap_err();
        assert!(matches!(err, ArchiveError::Unsupported(_)), "{err}");
        assert!(err.to_string().contains("WinZip AES"), "{err}");

        // Strong-encryption flag bit 6.
        let mut strong = build_zip(&[FixtureEntry::encrypted("a.txt", b"secret", b"pw")]);
        let cd = strong.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        strong[cd + 8] |= 0x40;
        assert_eq!(
            zip_entry_encryption(&strong, 0).unwrap(),
            ZipEncryption::Strong
        );
        assert!(decrypt_zip_entry(&strong, 0, b"pw")
            .unwrap_err()
            .to_string()
            .contains("strong-encryption"));

        // Encrypted bzip2-method entry: method refused.
        let mut bz = build_zip(&[FixtureEntry::encrypted("a.txt", b"secret", b"pw")]);
        let cd = bz.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        bz[cd + 10..cd + 12].copy_from_slice(&12u16.to_le_bytes());
        assert!(decrypt_zip_entry(&bz, 0, b"pw")
            .unwrap_err()
            .to_string()
            .contains("only stored/deflate"));

        // Truncated payload and bad index.
        let zip = build_zip(&[FixtureEntry::encrypted("a.txt", b"secret data here", b"pw")]);
        assert!(decrypt_zip_entry(&zip[..zip.len() - 30], 0, b"pw").is_err());
        assert!(decrypt_zip_entry(&zip, 7, b"pw").is_err());
        assert!(zip_entry_encryption(&zip, 7).is_err());
    }

    #[test]
    fn corrupt_ciphertext_fails_crc_not_succeeds() {
        let mut zip = build_zip(&[FixtureEntry::encrypted(
            "a.txt",
            b"integrity of decrypted bytes matters",
            b"pw",
        )]);
        // Flip a ciphertext byte past the encryption header.
        let pos = 30 + "a.txt".len() + 20;
        zip[pos] ^= 0xFF;
        let err = decrypt_zip_entry(&zip, 0, b"pw").unwrap_err();
        assert!(err.to_string().contains("corrupt"), "{err}");
    }
}

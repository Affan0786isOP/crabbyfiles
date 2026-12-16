//! Crabby password vault — encrypted-at-rest credential store.
//!
//! Crypto composition (no homebrew primitives, no new dependencies):
//! - Key derivation: PBKDF2-HMAC-SHA256 (RFC 8018) built on
//!   `foundation::crypto::hmac_sha256`, which is RustCrypto `hmac` +
//!   `sha2` (ADR 0002). PBKDF2 itself is the standard iterated-HMAC
//!   construction and is verified below against the published
//!   PBKDF2-HMAC-SHA256 test vectors. Default work factor is
//!   600,000 iterations (OWASP Password Storage Cheat Sheet
//!   recommendation for PBKDF2-HMAC-SHA256).
//! - Encryption: ChaCha20-Poly1305 AEAD (RFC 8439) via
//!   `foundation::crypto::chacha20_poly1305_*` (RustCrypto
//!   `chacha20poly1305`, NCC Group audited). Fresh random 96-bit
//!   nonce on every seal; the full file header (magic, version, KDF
//!   id, iteration count, salt, nonce) is the AEAD additional data,
//!   so tampering with KDF parameters fails authentication instead
//!   of silently weakening derivation.
//! - Randomness: OS RNG via `foundation::tls::fill_random`
//!   (/dev/urandom, BCryptGenRandom on Windows). Salt is 128-bit,
//!   generated per vault and regenerated on password change.
//!
//! Honest limits (do not over-claim):
//! - Argon2id would be preferable (memory-hard), but no audited
//!   Argon2 crate is in the dependency tree yet. The format carries
//!   a KDF id byte precisely so Argon2id can replace PBKDF2 without
//!   a format break; until then PBKDF2 at 600k iterations is the
//!   OWASP-accepted fallback, and `needs_rehash` flags vaults below
//!   the current default so they can be upgraded on next unlock.
//! - In-memory hygiene is best-effort: keys and entry secrets are
//!   overwritten on lock/drop, but memory is not `mlock`ed, swap /
//!   hibernation images are out of scope, and Rust may have copied
//!   strings during editing. This matches the honesty bar of
//!   mainstream local vaults; it is not a hardware-backed keystore.
//! - There is deliberately **no plaintext export**. Encrypted backup
//!   is "copy the sealed file"; CSV *import* exists for migration
//!   in, and the imported plaintext should be deleted by the user.
//! - A wrong password and a corrupted/tampered file are
//!   indistinguishable by design (single AEAD failure), so the
//!   error says exactly that instead of guessing.

use std::path::Path;

use foundation::crypto::{chacha20_poly1305_decrypt, chacha20_poly1305_encrypt, hmac_sha256};

/// File magic, also part of the AEAD additional data.
pub const VAULT_MAGIC: &[u8; 9] = b"CRABVAULT";
pub const VAULT_FORMAT_VERSION: u8 = 1;
/// KDF id 1 = PBKDF2-HMAC-SHA256. Reserved: 2 = Argon2id (not yet
/// implemented; files claiming it are refused, never guessed at).
pub const KDF_PBKDF2_HMAC_SHA256: u8 = 1;
/// OWASP-recommended PBKDF2-HMAC-SHA256 iteration count.
pub const DEFAULT_ITERATIONS: u32 = 600_000;
/// Refuse absurd header values before doing any work (a hostile
/// file must not turn unlock into a CPU denial of service).
pub const MAX_ITERATIONS: u32 = 10_000_000;
pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;
pub const KEY_LEN: usize = 32;
/// Sanity caps for the decrypted payload parser.
pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_FIELD_LEN: usize = 64 * 1024;
pub const MAX_VAULT_FILE_LEN: usize = 64 * 1024 * 1024;
/// Default idle auto-lock for an unlocked vault (5 minutes).
pub const DEFAULT_AUTO_LOCK_SECS: u64 = 300;

const HEADER_LEN: usize = 9 + 1 + 1 + 4 + 1 + SALT_LEN + NONCE_LEN;
const PLAINTEXT_VERSION: u8 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultError {
    /// AEAD authentication failed: wrong password OR the file was
    /// corrupted/tampered with. Indistinguishable by design.
    WrongPasswordOrCorrupt,
    /// Structurally invalid file (bad magic, truncated, bad lengths).
    Malformed(String),
    /// A format/KDF version this build does not implement.
    Unsupported(String),
    /// OS randomness unavailable; refusing to proceed is the only
    /// safe answer for salt/nonce generation.
    NoRandomness,
    Io(String),
    Validation(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VaultError::WrongPasswordOrCorrupt => {
                write!(f, "wrong password, or the vault file is corrupted/tampered")
            }
            VaultError::Malformed(m) => write!(f, "malformed vault file: {m}"),
            VaultError::Unsupported(m) => write!(f, "unsupported vault: {m}"),
            VaultError::NoRandomness => write!(f, "OS randomness unavailable"),
            VaultError::Io(m) => write!(f, "vault I/O error: {m}"),
            VaultError::Validation(m) => write!(f, "invalid vault entry: {m}"),
        }
    }
}
impl std::error::Error for VaultError {}

pub type VaultResult<T> = Result<T, VaultError>;

/// Randomness source seam: production uses [`OsRandom`]; tests use a
/// deterministic source so sealed bytes are reproducible.
pub trait RandomSource {
    fn fill(&mut self, buf: &mut [u8]) -> VaultResult<()>;
}

/// OS randomness (foundation: /dev/urandom, BCryptGenRandom).
pub struct OsRandom;
impl RandomSource for OsRandom {
    fn fill(&mut self, buf: &mut [u8]) -> VaultResult<()> {
        foundation::tls::fill_random(buf).map_err(|_| VaultError::NoRandomness)
    }
}

fn wipe(bytes: &mut [u8]) {
    // Best-effort overwrite (see module docs): volatile writes so
    // the compiler does not elide them as dead stores.
    for b in bytes.iter_mut() {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

fn wipe_string(s: &mut String) {
    // SAFETY: overwriting the existing bytes in place; the string
    // is cleared immediately after and never read as UTF-8 again.
    unsafe { wipe(s.as_bytes_mut()) };
    s.clear();
}

// ------------------------------------------------------------ PBKDF2

/// PBKDF2-HMAC-SHA256 (RFC 8018 §5.2) over the audited HMAC.
/// Verified against the published test vectors in this module's
/// tests (password/salt at 1, 2 and 4096 iterations).
pub fn pbkdf2_hmac_sha256(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    out_len: usize,
) -> Vec<u8> {
    assert!(iterations >= 1, "PBKDF2 iterations must be >= 1");
    let mut out = Vec::with_capacity(out_len);
    let mut block_index: u32 = 1;
    while out.len() < out_len {
        let mut msg = Vec::with_capacity(salt.len() + 4);
        msg.extend_from_slice(salt);
        msg.extend_from_slice(&block_index.to_be_bytes());
        let mut u = hmac_sha256(password, &msg);
        let mut t = u;
        for _ in 1..iterations {
            u = hmac_sha256(password, &u);
            for i in 0..32 {
                t[i] ^= u[i];
            }
        }
        let take = (out_len - out.len()).min(32);
        out.extend_from_slice(&t[..take]);
        wipe(&mut u);
        wipe(&mut t);
        block_index += 1;
    }
    out
}

fn derive_key(password: &[u8], salt: &[u8], iterations: u32) -> [u8; KEY_LEN] {
    let mut derived = pbkdf2_hmac_sha256(password, salt, iterations, KEY_LEN);
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&derived);
    wipe(&mut derived);
    key
}

// ------------------------------------------------------------ entries

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Login,
    SecureNote,
    /// Reference to a passkey credential (see crabby-auth
    /// `passkey`): the private key never leaves the authenticator,
    /// so only the relying-party id + credential id are stored.
    PasskeyReference,
}

impl EntryKind {
    pub fn label(self) -> &'static str {
        match self {
            EntryKind::Login => "Login",
            EntryKind::SecureNote => "Secure note",
            EntryKind::PasskeyReference => "Passkey",
        }
    }
    fn to_byte(self) -> u8 {
        match self {
            EntryKind::Login => 0,
            EntryKind::SecureNote => 1,
            EntryKind::PasskeyReference => 2,
        }
    }
    fn from_byte(b: u8) -> VaultResult<Self> {
        match b {
            0 => Ok(EntryKind::Login),
            1 => Ok(EntryKind::SecureNote),
            2 => Ok(EntryKind::PasskeyReference),
            other => Err(VaultError::Malformed(format!("unknown entry kind {other}"))),
        }
    }
}

/// One vault entry. `secret` is the password for logins, the note
/// body for secure notes, and empty for passkey references.
#[derive(Clone, PartialEq, Eq)]
pub struct VaultEntry {
    pub id: u64,
    pub kind: EntryKind,
    pub title: String,
    pub username: String,
    pub secret: String,
    pub url: String,
    pub notes: String,
    /// Base32 TOTP secret (see [`crate::totp`]), if enrolled.
    pub totp_secret_base32: Option<String>,
    pub favorite: bool,
    pub created_unix: u64,
    pub modified_unix: u64,
}

impl VaultEntry {
    pub fn new_login(title: &str, username: &str, secret: &str, now_unix: u64) -> Self {
        Self {
            id: 0,
            kind: EntryKind::Login,
            title: title.to_string(),
            username: username.to_string(),
            secret: secret.to_string(),
            url: String::new(),
            notes: String::new(),
            totp_secret_base32: None,
            favorite: false,
            created_unix: now_unix,
            modified_unix: now_unix,
        }
    }
    fn validate(&self) -> VaultResult<()> {
        if self.title.trim().is_empty() {
            return Err(VaultError::Validation("title must not be empty".into()));
        }
        for (name, value) in [
            ("title", &self.title),
            ("username", &self.username),
            ("secret", &self.secret),
            ("url", &self.url),
            ("notes", &self.notes),
        ] {
            if value.len() > MAX_FIELD_LEN {
                return Err(VaultError::Validation(format!(
                    "{name} exceeds {MAX_FIELD_LEN} bytes"
                )));
            }
            if value.contains('\0') {
                return Err(VaultError::Validation(format!(
                    "{name} must not contain NUL"
                )));
            }
        }
        if self.kind == EntryKind::PasskeyReference && !self.secret.is_empty() {
            return Err(VaultError::Validation(
                "passkey references must not carry a secret; the private key stays on the authenticator".into(),
            ));
        }
        Ok(())
    }
    fn wipe_secrets(&mut self) {
        wipe_string(&mut self.secret);
        if let Some(totp) = &mut self.totp_secret_base32 {
            wipe_string(totp);
        }
    }
}

// Never print secrets in debug output.
impl std::fmt::Debug for VaultEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultEntry")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("title", &self.title)
            .field("username", &self.username)
            .field("secret", &"<redacted>")
            .field("url", &self.url)
            .field(
                "totp_secret_base32",
                &self.totp_secret_base32.as_ref().map(|_| "<redacted>"),
            )
            .field("favorite", &self.favorite)
            .finish()
    }
}

// ------------------------------------------------------------ header

/// Parsed vault file header. Safe to read without the password
/// (that is how the UI shows KDF parameters for a locked vault);
/// it reveals only the format, work factor and salt/nonce lengths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultHeader {
    pub format_version: u8,
    pub kdf_id: u8,
    pub iterations: u32,
    pub salt: [u8; SALT_LEN],
    pub nonce: [u8; NONCE_LEN],
    /// Total sealed file size the header came from.
    pub file_len: usize,
}

impl VaultHeader {
    pub fn kdf_label(&self) -> String {
        match self.kdf_id {
            KDF_PBKDF2_HMAC_SHA256 => {
                format!("PBKDF2-HMAC-SHA256, {} iterations", self.iterations)
            }
            other => format!("unknown KDF id {other}"),
        }
    }
    /// True when the stored work factor is below today's default
    /// and the vault should be re-sealed after unlock.
    pub fn needs_rehash(&self) -> bool {
        self.kdf_id == KDF_PBKDF2_HMAC_SHA256 && self.iterations < DEFAULT_ITERATIONS
    }
    fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN);
        out.extend_from_slice(VAULT_MAGIC);
        out.push(self.format_version);
        out.push(self.kdf_id);
        out.extend_from_slice(&self.iterations.to_be_bytes());
        out.push(SALT_LEN as u8);
        out.extend_from_slice(&self.salt);
        out.extend_from_slice(&self.nonce);
        out
    }
}

/// Parse (but do not decrypt) a sealed vault's header.
pub fn parse_header(bytes: &[u8]) -> VaultResult<VaultHeader> {
    if bytes.len() > MAX_VAULT_FILE_LEN {
        return Err(VaultError::Malformed(format!(
            "file exceeds {MAX_VAULT_FILE_LEN} bytes"
        )));
    }
    if bytes.len() < HEADER_LEN + 16 {
        return Err(VaultError::Malformed(
            "file too short for header + AEAD tag".into(),
        ));
    }
    if &bytes[..9] != VAULT_MAGIC {
        return Err(VaultError::Malformed(
            "bad magic (not a Crabby vault)".into(),
        ));
    }
    let format_version = bytes[9];
    if format_version != VAULT_FORMAT_VERSION {
        return Err(VaultError::Unsupported(format!(
            "vault format version {format_version} (this build reads {VAULT_FORMAT_VERSION})"
        )));
    }
    let kdf_id = bytes[10];
    if kdf_id != KDF_PBKDF2_HMAC_SHA256 {
        return Err(VaultError::Unsupported(format!(
            "KDF id {kdf_id} (this build implements PBKDF2-HMAC-SHA256 only)"
        )));
    }
    let iterations = u32::from_be_bytes(bytes[11..15].try_into().unwrap());
    if iterations == 0 || iterations > MAX_ITERATIONS {
        return Err(VaultError::Malformed(format!(
            "implausible PBKDF2 iteration count {iterations}"
        )));
    }
    if bytes[15] as usize != SALT_LEN {
        return Err(VaultError::Malformed(format!(
            "unexpected salt length {}",
            bytes[15]
        )));
    }
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&bytes[16..16 + SALT_LEN]);
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&bytes[16 + SALT_LEN..HEADER_LEN]);
    Ok(VaultHeader {
        format_version,
        kdf_id,
        iterations,
        salt,
        nonce,
        file_len: bytes.len(),
    })
}

// ------------------------------------------------------------ payload codec

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn serialize_entries(entries: &[VaultEntry], next_id: u64) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(PLAINTEXT_VERSION);
    out.extend_from_slice(&next_id.to_be_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for e in entries {
        out.extend_from_slice(&e.id.to_be_bytes());
        out.push(e.kind.to_byte());
        out.push(u8::from(e.favorite));
        out.extend_from_slice(&e.created_unix.to_be_bytes());
        out.extend_from_slice(&e.modified_unix.to_be_bytes());
        put_str(&mut out, &e.title);
        put_str(&mut out, &e.username);
        put_str(&mut out, &e.secret);
        put_str(&mut out, &e.url);
        put_str(&mut out, &e.notes);
        match &e.totp_secret_base32 {
            Some(secret) => {
                out.push(1);
                put_str(&mut out, secret);
            }
            None => out.push(0),
        }
    }
    out
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> VaultResult<&'a [u8]> {
        if self.pos + n > self.bytes.len() {
            return Err(VaultError::Malformed("truncated vault payload".into()));
        }
        let slice = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }
    fn u8(&mut self) -> VaultResult<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> VaultResult<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> VaultResult<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn string(&mut self) -> VaultResult<String> {
        let len = self.u32()? as usize;
        if len > MAX_FIELD_LEN {
            return Err(VaultError::Malformed(format!(
                "field length {len} exceeds cap"
            )));
        }
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| VaultError::Malformed("field is not valid UTF-8".into()))
    }
}

fn deserialize_entries(bytes: &[u8]) -> VaultResult<(Vec<VaultEntry>, u64)> {
    let mut r = Reader { bytes, pos: 0 };
    let version = r.u8()?;
    if version != PLAINTEXT_VERSION {
        return Err(VaultError::Unsupported(format!(
            "vault payload version {version}"
        )));
    }
    let next_id = r.u64()?;
    let count = r.u32()? as usize;
    if count > MAX_ENTRIES {
        return Err(VaultError::Malformed(format!(
            "entry count {count} exceeds cap"
        )));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let id = r.u64()?;
        let kind = EntryKind::from_byte(r.u8()?)?;
        let favorite = r.u8()? != 0;
        let created_unix = r.u64()?;
        let modified_unix = r.u64()?;
        let title = r.string()?;
        let username = r.string()?;
        let secret = r.string()?;
        let url = r.string()?;
        let notes = r.string()?;
        let totp_secret_base32 = match r.u8()? {
            0 => None,
            1 => Some(r.string()?),
            other => {
                return Err(VaultError::Malformed(format!(
                    "bad TOTP presence flag {other}"
                )))
            }
        };
        let entry = VaultEntry {
            id,
            kind,
            title,
            username,
            secret,
            url,
            notes,
            totp_secret_base32,
            favorite,
            created_unix,
            modified_unix,
        };
        entry.validate().map_err(|e| match e {
            VaultError::Validation(m) => VaultError::Malformed(m),
            other => other,
        })?;
        entries.push(entry);
    }
    if r.pos != bytes.len() {
        return Err(VaultError::Malformed(
            "trailing bytes in vault payload".into(),
        ));
    }
    Ok((entries, next_id))
}

// ------------------------------------------------------------ unlocked vault

/// An unlocked vault: entries plus the derived key in memory.
/// Lock it (or drop it) to wipe both. There is no "locked vault"
/// object holding secrets — locked means sealed bytes only.
pub struct UnlockedVault {
    entries: Vec<VaultEntry>,
    next_id: u64,
    key: [u8; KEY_LEN],
    salt: [u8; SALT_LEN],
    iterations: u32,
    last_activity_unix: u64,
    pub auto_lock_secs: u64,
}

impl std::fmt::Debug for UnlockedVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnlockedVault")
            .field("entries", &self.entries.len())
            .field("iterations", &self.iterations)
            .field("key", &"<redacted>")
            .finish()
    }
}

impl Drop for UnlockedVault {
    fn drop(&mut self) {
        wipe(&mut self.key);
        for entry in &mut self.entries {
            entry.wipe_secrets();
        }
    }
}

impl UnlockedVault {
    /// Create a fresh empty vault with the default work factor.
    pub fn create(password: &[u8], rng: &mut dyn RandomSource, now_unix: u64) -> VaultResult<Self> {
        Self::create_with_iterations(password, DEFAULT_ITERATIONS, rng, now_unix)
    }

    /// Create with an explicit work factor. Values below
    /// [`DEFAULT_ITERATIONS`] exist for tests and legacy migration;
    /// production callers should use [`UnlockedVault::create`].
    pub fn create_with_iterations(
        password: &[u8],
        iterations: u32,
        rng: &mut dyn RandomSource,
        now_unix: u64,
    ) -> VaultResult<Self> {
        if password.is_empty() {
            return Err(VaultError::Validation(
                "master password must not be empty".into(),
            ));
        }
        if iterations == 0 || iterations > MAX_ITERATIONS {
            return Err(VaultError::Validation(format!(
                "iterations must be 1..={MAX_ITERATIONS}"
            )));
        }
        let mut salt = [0u8; SALT_LEN];
        rng.fill(&mut salt)?;
        Ok(Self {
            entries: Vec::new(),
            next_id: 1,
            key: derive_key(password, &salt, iterations),
            salt,
            iterations,
            last_activity_unix: now_unix,
            auto_lock_secs: DEFAULT_AUTO_LOCK_SECS,
        })
    }

    /// Decrypt sealed bytes with the master password. AEAD failure
    /// is reported as [`VaultError::WrongPasswordOrCorrupt`] —
    /// never as a definite "wrong password".
    pub fn unlock(bytes: &[u8], password: &[u8], now_unix: u64) -> VaultResult<Self> {
        let header = parse_header(bytes)?;
        let mut key = derive_key(password, &header.salt, header.iterations);
        let aad = &bytes[..HEADER_LEN];
        let plaintext = chacha20_poly1305_decrypt(&key, &header.nonce, &bytes[HEADER_LEN..], aad);
        let Some(mut plaintext) = plaintext else {
            wipe(&mut key);
            return Err(VaultError::WrongPasswordOrCorrupt);
        };
        let parsed = deserialize_entries(&plaintext);
        wipe(&mut plaintext);
        let (entries, next_id) = match parsed {
            Ok(v) => v,
            Err(e) => {
                wipe(&mut key);
                return Err(e);
            }
        };
        Ok(Self {
            entries,
            next_id: next_id.max(1),
            key,
            salt: header.salt,
            iterations: header.iterations,
            last_activity_unix: now_unix,
            auto_lock_secs: DEFAULT_AUTO_LOCK_SECS,
        })
    }

    /// Seal to bytes with a fresh nonce. The header (including KDF
    /// parameters) is authenticated as AEAD additional data.
    pub fn seal(&self, rng: &mut dyn RandomSource) -> VaultResult<Vec<u8>> {
        let mut nonce = [0u8; NONCE_LEN];
        rng.fill(&mut nonce)?;
        let header = VaultHeader {
            format_version: VAULT_FORMAT_VERSION,
            kdf_id: KDF_PBKDF2_HMAC_SHA256,
            iterations: self.iterations,
            salt: self.salt,
            nonce,
            file_len: 0,
        };
        let header_bytes = header.to_bytes();
        let mut plaintext = serialize_entries(&self.entries, self.next_id);
        let ciphertext = chacha20_poly1305_encrypt(&self.key, &nonce, &plaintext, &header_bytes);
        wipe(&mut plaintext);
        let mut out = header_bytes;
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// Change the master password: new salt, re-derived key, work
    /// factor raised to at least the current default. Entries are
    /// untouched; the caller must re-seal and persist.
    pub fn change_password(
        &mut self,
        new_password: &[u8],
        rng: &mut dyn RandomSource,
        now_unix: u64,
    ) -> VaultResult<()> {
        if new_password.is_empty() {
            return Err(VaultError::Validation(
                "master password must not be empty".into(),
            ));
        }
        let mut salt = [0u8; SALT_LEN];
        rng.fill(&mut salt)?;
        let iterations = self.iterations.max(DEFAULT_ITERATIONS);
        let new_key = derive_key(new_password, &salt, iterations);
        wipe(&mut self.key);
        self.key = new_key;
        self.salt = salt;
        self.iterations = iterations;
        self.touch(now_unix);
        Ok(())
    }

    /// True when this vault's work factor is below the current
    /// default; re-sealing after `change_password` (or a future
    /// KDF migration) upgrades it.
    pub fn needs_rehash(&self) -> bool {
        self.iterations < DEFAULT_ITERATIONS
    }
    pub fn iterations(&self) -> u32 {
        self.iterations
    }

    // ---- auto-lock ----
    pub fn touch(&mut self, now_unix: u64) {
        self.last_activity_unix = now_unix;
    }
    /// Idle seconds remaining before auto-lock; `None` when
    /// auto-lock is disabled (0). Callers poll this and drop the
    /// vault at zero — the model never locks behind their back
    /// mid-edit, it only reports.
    pub fn auto_lock_remaining(&self, now_unix: u64) -> Option<u64> {
        if self.auto_lock_secs == 0 {
            return None;
        }
        let idle = now_unix.saturating_sub(self.last_activity_unix);
        Some(self.auto_lock_secs.saturating_sub(idle))
    }
    pub fn should_auto_lock(&self, now_unix: u64) -> bool {
        self.auto_lock_remaining(now_unix) == Some(0)
    }
    /// Explicit lock: wipes key and secrets, consumes the vault.
    pub fn lock(mut self) {
        wipe(&mut self.key);
        for entry in &mut self.entries {
            entry.wipe_secrets();
        }
        // Drop impl wipes again; harmless.
    }

    // ---- entries ----
    pub fn entries(&self) -> &[VaultEntry] {
        &self.entries
    }
    pub fn get(&self, id: u64) -> Option<&VaultEntry> {
        self.entries.iter().find(|e| e.id == id)
    }
    /// Add an entry, assigning its id. Returns the id.
    pub fn add(&mut self, mut entry: VaultEntry, now_unix: u64) -> VaultResult<u64> {
        entry.validate()?;
        if self.entries.len() >= MAX_ENTRIES {
            return Err(VaultError::Validation("vault entry cap reached".into()));
        }
        entry.id = self.next_id;
        self.next_id += 1;
        if entry.created_unix == 0 {
            entry.created_unix = now_unix;
        }
        entry.modified_unix = now_unix;
        let id = entry.id;
        self.entries.push(entry);
        self.touch(now_unix);
        Ok(id)
    }
    pub fn update(&mut self, entry: VaultEntry, now_unix: u64) -> VaultResult<()> {
        entry.validate()?;
        let slot = self
            .entries
            .iter_mut()
            .find(|e| e.id == entry.id)
            .ok_or_else(|| VaultError::Validation(format!("no entry {}", entry.id)))?;
        let created = slot.created_unix;
        slot.wipe_secrets();
        *slot = entry;
        slot.created_unix = created;
        slot.modified_unix = now_unix;
        self.touch(now_unix);
        Ok(())
    }
    pub fn remove(&mut self, id: u64, now_unix: u64) -> bool {
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            let mut entry = self.entries.remove(pos);
            entry.wipe_secrets();
            self.touch(now_unix);
            true
        } else {
            false
        }
    }
    /// Case-insensitive substring search over title/username/url.
    /// Secrets are never searched (and never leave via search).
    pub fn search(&self, query: &str) -> Vec<&VaultEntry> {
        let q = query.to_lowercase();
        self.entries
            .iter()
            .filter(|e| {
                q.is_empty()
                    || e.title.to_lowercase().contains(&q)
                    || e.username.to_lowercase().contains(&q)
                    || e.url.to_lowercase().contains(&q)
            })
            .collect()
    }
    /// Entries sharing a secret with another entry (reuse is the
    /// single biggest real-world vault risk). Returns ids grouped
    /// by shared secret; empty secrets are ignored.
    pub fn reused_secret_groups(&self) -> Vec<Vec<u64>> {
        let mut groups: Vec<Vec<u64>> = Vec::new();
        for entry in &self.entries {
            if entry.secret.is_empty() {
                continue;
            }
            let mut placed = false;
            for group in &mut groups {
                if let Some(first) = self.get(group[0]) {
                    if first.secret == entry.secret {
                        group.push(entry.id);
                        placed = true;
                        break;
                    }
                }
            }
            if !placed {
                groups.push(vec![entry.id]);
            }
        }
        groups.retain(|g| g.len() > 1);
        groups
    }
    /// Health summary for the UI: counts only, no secrets.
    pub fn health(&self, now_unix: u64) -> VaultHealth {
        let reused: usize = self.reused_secret_groups().iter().map(|g| g.len()).sum();
        let weak = self
            .entries
            .iter()
            .filter(|e| e.kind == EntryKind::Login && estimate_strength(&e.secret).score <= 1)
            .count();
        let stale = self
            .entries
            .iter()
            .filter(|e| {
                e.kind == EntryKind::Login
                    && now_unix.saturating_sub(e.modified_unix) > 365 * 24 * 3600
            })
            .count();
        let logins_without_totp = self
            .entries
            .iter()
            .filter(|e| e.kind == EntryKind::Login && e.totp_secret_base32.is_none())
            .count();
        VaultHealth {
            total: self.entries.len(),
            logins: self
                .entries
                .iter()
                .filter(|e| e.kind == EntryKind::Login)
                .count(),
            reused_secret_entries: reused,
            weak_entries: weak,
            stale_entries: stale,
            logins_without_totp,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaultHealth {
    pub total: usize,
    pub logins: usize,
    pub reused_secret_entries: usize,
    pub weak_entries: usize,
    pub stale_entries: usize,
    pub logins_without_totp: usize,
}

// ------------------------------------------------------------ file I/O

/// Atomically write sealed vault bytes: temp file in the same
/// directory, `0600` on Unix, fsync, rename over the target. A
/// crash mid-write leaves the previous vault intact.
pub fn save_sealed(path: &Path, sealed: &[u8]) -> VaultResult<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| VaultError::Io(format!("create {}: {e}", parent.display())))?;
        }
    }
    let tmp = path.with_extension("crabvault.tmp");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)
            .map_err(|e| VaultError::Io(format!("create {}: {e}", tmp.display())))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        file.write_all(sealed)
            .map_err(|e| VaultError::Io(format!("write {}: {e}", tmp.display())))?;
        file.sync_all()
            .map_err(|e| VaultError::Io(format!("sync {}: {e}", tmp.display())))?;
    }
    std::fs::rename(&tmp, path)
        .map_err(|e| VaultError::Io(format!("rename to {}: {e}", path.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn load_sealed(path: &Path) -> VaultResult<Vec<u8>> {
    let meta = std::fs::metadata(path)
        .map_err(|e| VaultError::Io(format!("stat {}: {e}", path.display())))?;
    if meta.len() as usize > MAX_VAULT_FILE_LEN {
        return Err(VaultError::Malformed(format!(
            "vault file exceeds {MAX_VAULT_FILE_LEN} bytes"
        )));
    }
    std::fs::read(path).map_err(|e| VaultError::Io(format!("read {}: {e}", path.display())))
}

// ------------------------------------------------------------ generator + strength

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneratorOptions {
    pub length: usize,
    pub lowercase: bool,
    pub uppercase: bool,
    pub digits: bool,
    pub symbols: bool,
    /// Drop visually ambiguous characters (0/O, 1/l/I).
    pub avoid_ambiguous: bool,
}

impl Default for GeneratorOptions {
    fn default() -> Self {
        Self {
            length: 20,
            lowercase: true,
            uppercase: true,
            digits: true,
            symbols: true,
            avoid_ambiguous: false,
        }
    }
}

const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";
const SYMBOLS: &[u8] = b"!@#$%^&*()-_=+[]{};:,.<>?";
const AMBIGUOUS: &[u8] = b"0O1lI";

fn classes(opts: &GeneratorOptions) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (enabled, set) in [
        (opts.lowercase, LOWER),
        (opts.uppercase, UPPER),
        (opts.digits, DIGITS),
        (opts.symbols, SYMBOLS),
    ] {
        if enabled {
            let filtered: Vec<u8> = set
                .iter()
                .copied()
                .filter(|c| !opts.avoid_ambiguous || !AMBIGUOUS.contains(c))
                .collect();
            if !filtered.is_empty() {
                out.push(filtered);
            }
        }
    }
    out
}

/// Uniform index in `0..n` via rejection sampling (no modulo bias).
fn uniform_below(rng: &mut dyn RandomSource, n: usize) -> VaultResult<usize> {
    debug_assert!(n >= 1 && n <= 256);
    let limit = 256 - (256 % n);
    loop {
        let mut byte = [0u8; 1];
        rng.fill(&mut byte)?;
        if (byte[0] as usize) < limit {
            return Ok(byte[0] as usize % n);
        }
    }
}

/// Generate a password from the OS RNG (or injected source).
/// Guarantees at least one character from each selected class,
/// then Fisher–Yates shuffles so class positions are not fixed.
pub fn generate_password(
    opts: &GeneratorOptions,
    rng: &mut dyn RandomSource,
) -> VaultResult<String> {
    let classes = classes(opts);
    if classes.is_empty() {
        return Err(VaultError::Validation(
            "select at least one character class".into(),
        ));
    }
    if opts.length < classes.len() || opts.length > 256 {
        return Err(VaultError::Validation(format!(
            "length must be {}..=256",
            classes.len()
        )));
    }
    let alphabet: Vec<u8> = classes.concat();
    let mut chars: Vec<u8> = Vec::with_capacity(opts.length);
    for class in &classes {
        chars.push(class[uniform_below(rng, class.len())?]);
    }
    while chars.len() < opts.length {
        chars.push(alphabet[uniform_below(rng, alphabet.len())?]);
    }
    for i in (1..chars.len()).rev() {
        let j = uniform_below(rng, i + 1)?;
        chars.swap(i, j);
    }
    // All sets are ASCII, so this is always valid UTF-8.
    Ok(String::from_utf8(chars).expect("ASCII alphabet"))
}

/// Approximate entropy of a generated password:
/// `length * log2(alphabet size)`. Slightly optimistic because of
/// the per-class guarantee; labeled approximate wherever shown.
pub fn generator_entropy_bits(opts: &GeneratorOptions) -> f64 {
    let alphabet_len: usize = classes(opts).iter().map(|c| c.len()).sum();
    if alphabet_len <= 1 {
        return 0.0;
    }
    opts.length as f64 * (alphabet_len as f64).log2()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrengthEstimate {
    /// 0 (very weak) ..= 4 (very strong). Heuristic, not a proof.
    pub score: u8,
    pub label: &'static str,
    pub suggestions: Vec<&'static str>,
}

const COMMON_PASSWORDS: &[&str] = &[
    "password",
    "123456",
    "123456789",
    "qwerty",
    "letmein",
    "admin",
    "welcome",
    "monkey",
    "dragon",
    "football",
    "iloveyou",
    "sunshine",
    "princess",
    "baseball",
    "superman",
    "trustno1",
    "starwars",
    "whatever",
    "freedom",
    "hello123",
    "password1",
    "12345678",
];

/// Heuristic strength estimate (length, class diversity, common
/// passwords, repetition/sequences). It exists to nudge, not to
/// certify: the label says "estimate" wherever the UI shows it.
pub fn estimate_strength(password: &str) -> StrengthEstimate {
    let mut suggestions = Vec::new();
    let lower = password.to_lowercase();
    if COMMON_PASSWORDS
        .iter()
        .any(|c| lower == *c || lower.starts_with(c))
    {
        return StrengthEstimate {
            score: 0,
            label: "Very weak (common password)",
            suggestions: vec!["This is on common-password lists; pick something unique."],
        };
    }
    let len = password.chars().count();
    let mut classes_present = 0;
    for pred in [
        |c: char| c.is_lowercase(),
        |c: char| c.is_uppercase(),
        |c: char| c.is_ascii_digit(),
        |c: char| !c.is_alphanumeric(),
    ] {
        if password.chars().any(pred) {
            classes_present += 1;
        }
    }
    let mut points: i32 = 0;
    if len >= 8 {
        points += 1;
    }
    if len >= 12 {
        points += 1;
    }
    if len >= 16 {
        points += 1;
    }
    if classes_present >= 3 {
        points += 1;
    }
    // Repetition / sequence penalties.
    let chars: Vec<char> = password.chars().collect();
    let repeated = chars.windows(3).any(|w| w[0] == w[1] && w[1] == w[2]);
    let sequential = chars.windows(4).any(|w| {
        let v: Vec<i32> = w.iter().map(|c| *c as i32).collect();
        v[1] == v[0] + 1 && v[2] == v[1] + 1 && v[3] == v[2] + 1
    });
    if repeated || sequential {
        points -= 1;
        suggestions.push("Avoid repeated or sequential characters (aaa, abcd).");
    }
    if len < 12 {
        suggestions.push("Use at least 12 characters; 16+ is better.");
    }
    if classes_present < 3 {
        suggestions.push("Mix cases, digits and symbols, or use a longer passphrase.");
    }
    let score = points.clamp(0, 4) as u8;
    let label = match score {
        0 => "Very weak",
        1 => "Weak",
        2 => "Fair",
        3 => "Strong",
        _ => "Very strong",
    };
    StrengthEstimate {
        score,
        label,
        suggestions,
    }
}

// ------------------------------------------------------------ CSV import

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CsvImportReport {
    pub entries: Vec<VaultEntry>,
    pub skipped_rows: usize,
}

/// Split one CSV record, honoring double-quoted fields with `""`
/// escapes. Deliberately small: import is a migration path, not a
/// spreadsheet engine. Multi-line quoted fields are not supported
/// and such rows are skipped by the caller.
fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    fields.push(cur);
    fields
}

/// Import the common browser/password-manager CSV shape. Header
/// names are matched case-insensitively (`name`/`title`,
/// `username`/`login`, `password`, `url`/`website`, `notes`/`note`).
/// Rows without a title or password are skipped and counted.
/// There is intentionally no matching plaintext export.
pub fn import_csv(text: &str, now_unix: u64) -> VaultResult<CsvImportReport> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = lines
        .next()
        .ok_or_else(|| VaultError::Validation("CSV is empty".into()))?;
    let columns: Vec<String> = split_csv_line(header)
        .iter()
        .map(|c| c.trim().to_lowercase())
        .collect();
    let find = |names: &[&str]| columns.iter().position(|c| names.contains(&c.as_str()));
    let title_col = find(&["name", "title", "account"])
        .ok_or_else(|| VaultError::Validation("CSV has no name/title column".into()))?;
    let password_col = find(&["password", "pass", "secret"])
        .ok_or_else(|| VaultError::Validation("CSV has no password column".into()))?;
    let username_col = find(&["username", "user", "login", "email"]);
    let url_col = find(&["url", "website", "site", "web site"]);
    let notes_col = find(&["notes", "note", "comments"]);
    let get = |fields: &[String], col: Option<usize>| -> String {
        col.and_then(|i| fields.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let mut report = CsvImportReport::default();
    for line in lines {
        let fields = split_csv_line(line);
        let title = get(&fields, Some(title_col));
        let secret = get(&fields, Some(password_col));
        if title.is_empty() || secret.is_empty() {
            report.skipped_rows += 1;
            continue;
        }
        let mut entry =
            VaultEntry::new_login(&title, &get(&fields, username_col), &secret, now_unix);
        entry.url = get(&fields, url_col);
        entry.notes = get(&fields, notes_col);
        if entry.validate().is_err() {
            report.skipped_rows += 1;
            continue;
        }
        report.entries.push(entry);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic RNG for reproducible seals (tests only).
    struct SeqRandom(u8);
    impl RandomSource for SeqRandom {
        fn fill(&mut self, buf: &mut [u8]) -> VaultResult<()> {
            for b in buf.iter_mut() {
                self.0 = self.0.wrapping_add(37);
                *b = self.0;
            }
            Ok(())
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn sample_vault() -> UnlockedVault {
        let mut rng = SeqRandom(7);
        let mut vault =
            UnlockedVault::create_with_iterations(b"correct horse battery", 1_000, &mut rng, 100)
                .unwrap();
        let mut e = VaultEntry::new_login("Example Bank", "roshan", "s3cret!bank", 100);
        e.url = "https://bank.example".into();
        e.totp_secret_base32 = Some("GEZDGNBVGY3TQOJQ".into());
        e.favorite = true;
        vault.add(e, 100).unwrap();
        vault
            .add(
                VaultEntry::new_login("Mail", "roshan@example.com", "s3cret!bank", 100),
                100,
            )
            .unwrap();
        vault
    }

    #[test]
    fn pbkdf2_matches_published_vectors() {
        // Widely published PBKDF2-HMAC-SHA256 vectors
        // (password / salt), cross-checked against an independent
        // implementation during development.
        assert_eq!(
            hex(&pbkdf2_hmac_sha256(b"password", b"salt", 1, 32)),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
        assert_eq!(
            hex(&pbkdf2_hmac_sha256(b"password", b"salt", 2, 32)),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );
        assert_eq!(
            hex(&pbkdf2_hmac_sha256(b"password", b"salt", 4096, 32)),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
        // Multi-block output extends, never repeats block 1.
        let dk64 = pbkdf2_hmac_sha256(b"password", b"salt", 1, 64);
        assert_eq!(
            &dk64[..32],
            &pbkdf2_hmac_sha256(b"password", b"salt", 1, 32)[..]
        );
        assert_ne!(&dk64[..32], &dk64[32..]);
    }

    #[test]
    fn seal_unlock_round_trip_and_no_plaintext_leak() {
        let vault = sample_vault();
        let mut rng = SeqRandom(99);
        let sealed = vault.seal(&mut rng).unwrap();
        // Secrets, usernames and titles must not appear in the file.
        let as_text = String::from_utf8_lossy(&sealed);
        for needle in [
            "s3cret!bank",
            "Example Bank",
            "roshan@example.com",
            "GEZDGNBV",
        ] {
            assert!(!as_text.contains(needle), "sealed vault leaks {needle}");
        }
        let header = parse_header(&sealed).unwrap();
        assert_eq!(header.iterations, 1_000);
        assert!(header.needs_rehash(), "below default must flag rehash");
        let unlocked = UnlockedVault::unlock(&sealed, b"correct horse battery", 200).unwrap();
        assert_eq!(unlocked.entries().len(), 2);
        let bank = &unlocked.entries()[0];
        assert_eq!(bank.title, "Example Bank");
        assert_eq!(bank.secret, "s3cret!bank");
        assert!(bank.favorite);
        assert_eq!(bank.totp_secret_base32.as_deref(), Some("GEZDGNBVGY3TQOJQ"));
        // Fresh nonce per seal: same vault seals differently.
        let sealed2 = vault.seal(&mut rng).unwrap();
        assert_ne!(sealed, sealed2);
    }

    #[test]
    fn wrong_password_and_tampering_fail_identically() {
        let vault = sample_vault();
        let mut rng = SeqRandom(3);
        let sealed = vault.seal(&mut rng).unwrap();
        assert_eq!(
            UnlockedVault::unlock(&sealed, b"wrong", 0).unwrap_err(),
            VaultError::WrongPasswordOrCorrupt
        );
        // Tamper ciphertext.
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert_eq!(
            UnlockedVault::unlock(&tampered, b"correct horse battery", 0).unwrap_err(),
            VaultError::WrongPasswordOrCorrupt
        );
        // Tamper KDF iterations in the header: AAD binding must
        // reject it (not derive a weaker key and "succeed").
        let mut weakened = sealed.clone();
        weakened[14] = 1; // iterations 1000 -> 769-ish low byte change
        assert_eq!(
            UnlockedVault::unlock(&weakened, b"correct horse battery", 0).unwrap_err(),
            VaultError::WrongPasswordOrCorrupt
        );
        // Structural damage is reported as malformed, not guessed.
        assert!(matches!(
            parse_header(b"not a vault at all, honestly....."),
            Err(VaultError::Malformed(_))
        ));
        let mut future = sealed.clone();
        future[9] = 99;
        assert!(matches!(
            parse_header(&future),
            Err(VaultError::Unsupported(_))
        ));
        let mut argon_claim = sealed.clone();
        argon_claim[10] = 2; // reserved Argon2id id, not implemented
        assert!(matches!(
            parse_header(&argon_claim),
            Err(VaultError::Unsupported(_))
        ));
    }

    #[test]
    fn change_password_resalts_and_upgrades_work_factor() {
        let mut vault = sample_vault();
        assert!(vault.needs_rehash());
        let mut rng = SeqRandom(42);
        // Note: upgrades to DEFAULT_ITERATIONS, so this test pays
        // one real 600k-iteration derivation on unlock below.
        vault
            .change_password(b"new master passphrase", &mut rng, 300)
            .unwrap();
        assert_eq!(vault.iterations(), DEFAULT_ITERATIONS);
        assert!(!vault.needs_rehash());
        let sealed = vault.seal(&mut rng).unwrap();
        assert_eq!(
            parse_header(&sealed).unwrap().iterations,
            DEFAULT_ITERATIONS
        );
        // One full-strength unlock proves the re-derived key works;
        // wrong-password rejection is covered at low iterations
        // above (each 600k derivation is slow in debug builds).
        let unlocked = UnlockedVault::unlock(&sealed, b"new master passphrase", 0).unwrap();
        assert_eq!(unlocked.entries().len(), 2);
    }

    #[test]
    fn entry_crud_search_health_and_autolock() {
        let mut vault = sample_vault();
        assert_eq!(vault.search("bank").len(), 1);
        assert_eq!(vault.search("ROSHAN@").len(), 1);
        assert_eq!(vault.search("").len(), 2);
        // Both sample entries share a secret: reuse must surface.
        assert_eq!(vault.reused_secret_groups().len(), 1);
        let health = vault.health(100 + 400 * 24 * 3600);
        assert_eq!(health.total, 2);
        assert_eq!(health.reused_secret_entries, 2);
        assert_eq!(health.logins_without_totp, 1);
        assert_eq!(health.stale_entries, 2);
        // Update preserves created, bumps modified.
        let mut edited = vault.entries()[0].clone();
        edited.secret = "a much better passphrase!".into();
        vault.update(edited, 500).unwrap();
        assert_eq!(vault.entries()[0].created_unix, 100);
        assert_eq!(vault.entries()[0].modified_unix, 500);
        assert!(vault.reused_secret_groups().is_empty());
        // Remove + auto-lock accounting.
        let id = vault.entries()[1].id;
        assert!(vault.remove(id, 600));
        assert!(!vault.remove(id, 600));
        vault.auto_lock_secs = 60;
        vault.touch(1_000);
        assert_eq!(vault.auto_lock_remaining(1_030), Some(30));
        assert!(!vault.should_auto_lock(1_030));
        assert!(vault.should_auto_lock(1_060));
        vault.auto_lock_secs = 0;
        assert_eq!(vault.auto_lock_remaining(9_999), None);
        // Validation: empty title and secret-carrying passkey refs.
        assert!(vault
            .add(VaultEntry::new_login(" ", "u", "p", 0), 0)
            .is_err());
        let mut pk = VaultEntry::new_login("Passkey", "", "should-not-be-here", 0);
        pk.kind = EntryKind::PasskeyReference;
        assert!(vault.add(pk, 0).is_err());
    }

    #[test]
    fn generator_classes_length_and_entropy() {
        let mut rng = SeqRandom(11);
        let opts = GeneratorOptions::default();
        let pw = generate_password(&opts, &mut rng).unwrap();
        assert_eq!(pw.len(), 20);
        assert!(pw.chars().any(|c| c.is_lowercase()));
        assert!(pw.chars().any(|c| c.is_uppercase()));
        assert!(pw.chars().any(|c| c.is_ascii_digit()));
        assert!(pw.chars().any(|c| !c.is_alphanumeric()));
        assert!(generator_entropy_bits(&opts) > 120.0);
        let digits_only = GeneratorOptions {
            length: 8,
            lowercase: false,
            uppercase: false,
            digits: true,
            symbols: false,
            avoid_ambiguous: true,
        };
        let pin = generate_password(&digits_only, &mut rng).unwrap();
        assert!(pin
            .chars()
            .all(|c| c.is_ascii_digit() && c != '0' && c != '1'));
        assert!(generate_password(&GeneratorOptions { length: 2, ..opts }, &mut rng).is_err());
        // OS RNG path also works end to end.
        let real = generate_password(&opts, &mut OsRandom).unwrap();
        assert_eq!(real.len(), 20);
    }

    #[test]
    fn strength_estimator_flags_common_and_weak() {
        assert_eq!(estimate_strength("password1").score, 0);
        assert!(estimate_strength("abc").score <= 1);
        assert!(estimate_strength("Tr0ub4dor&3xtra-long").score >= 3);
        assert!(estimate_strength("correct horse battery staple").score >= 2);
    }

    #[test]
    fn csv_import_maps_columns_and_counts_skips() {
        let csv = "name,url,username,password,notes\n\
                   Example Bank,https://bank.example,roshan,\"p@ss,word\",\"main \"\"checking\"\"\"\n\
                   Mail,https://mail.example,roshan@example.com,hunter2,\n\
                   Broken Row,,,,\n";
        let report = import_csv(csv, 100).unwrap();
        assert_eq!(report.entries.len(), 2);
        assert_eq!(report.skipped_rows, 1);
        assert_eq!(report.entries[0].secret, "p@ss,word");
        assert_eq!(report.entries[0].notes, "main \"checking\"");
        assert!(import_csv("foo,bar\n1,2\n", 0).is_err());
        assert!(import_csv("", 0).is_err());
    }

    #[test]
    fn save_and_load_sealed_file() {
        let vault = sample_vault();
        let mut rng = SeqRandom(5);
        let sealed = vault.seal(&mut rng).unwrap();
        let dir = std::env::temp_dir().join(format!("crabby-vault-test-{}", std::process::id()));
        let path = dir.join("vault.crabvault");
        save_sealed(&path, &sealed).unwrap();
        let loaded = load_sealed(&path).unwrap();
        assert_eq!(loaded, sealed);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "vault file must be owner-only");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

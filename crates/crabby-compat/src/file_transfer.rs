//! File-content transfer endpoints for the guest-agent
//! protocol (Leap 8): the sender and receiver state machines
//! behind the `FileOffer`/`FileAccept`/`FileChunk`/
//! `FileComplete`/`FileAbort`/`FileStored` kinds in
//! [`crate::guest_agent`].
//!
//! Safety model, both directions:
//! - The receiver writes only into an operator-configured
//!   inbox directory that already exists as a plain directory
//!   (no symlinked component), under the offered *base name*
//!   only — the sender never dictates a path. Bytes land in a
//!   `.crabby-xfer-*.part` temp file created `O_EXCL` at mode
//!   0600; the final name appears only after the exact size
//!   and SHA-256 verify, via a hard link that refuses to
//!   overwrite an existing file. Any failure removes the temp
//!   file; nothing partial is ever visible under the offered
//!   name.
//! - The sender reads only a regular file (symlinks refused),
//!   hashes it streaming before offering, and detects the file
//!   changing size under it. Contents are never printed.
//! - SHA-256 is implemented here because this crate is pure
//!   std with no dependencies (the workspace `crabby-core`
//!   copy is not linkable from here); it is pinned by the
//!   standard test vectors below.
//!
//! Honest limits: fixture files and socketpair/socket hosts
//! only — no live guest channel has carried a file yet.

use crate::guest_agent::{check_drag_name, AgentMessage, MAX_CHUNK_BYTES, MAX_FILE_BYTES};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Streaming SHA-256 (FIPS 180-4), pure std.
#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl std::fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // State is not printed: a hasher mid-transfer is not
        // something logs should carry.
        f.debug_struct("Sha256")
            .field("total_len", &self.total_len)
            .finish_non_exhaustive()
    }
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0]);
        }
        // Append the length without counting it in total_len:
        // feed the 8 length bytes through the block buffer
        // directly (buf_len is 56, so this completes a block).
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            self.state[0],
            self.state[1],
            self.state[2],
            self.state[3],
            self.state[4],
            self.state[5],
            self.state[6],
            self.state[7],
        );
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

/// One-shot digest, for tests and small payloads.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
}

/// The receiving half of one transfer. See the module docs for
/// the containment rules; `Drop` removes an unfinished temp
/// file so an abandoned transfer leaves nothing behind.
#[derive(Debug)]
pub struct FileReceiver {
    transfer_id: u32,
    name: String,
    size: u64,
    expected_sha256: [u8; 32],
    received: u64,
    hasher: Sha256,
    final_path: PathBuf,
    temp_path: PathBuf,
    file: Option<File>,
    finished: bool,
}

impl FileReceiver {
    /// Begin receiving into `inbox`. Refuses (before creating
    /// anything) a missing/symlinked inbox, a non-base name, a
    /// size over `max_file_bytes`, and a final name that
    /// already exists — transfers never overwrite.
    pub fn begin(
        inbox: &Path,
        transfer_id: u32,
        name: &str,
        size: u64,
        sha256: [u8; 32],
        max_file_bytes: u64,
    ) -> Result<Self, String> {
        check_drag_name(name)?;
        if size > max_file_bytes.min(MAX_FILE_BYTES) {
            return Err(format!(
                "file {name:?} size {size} over the {}-byte receive cap",
                max_file_bytes.min(MAX_FILE_BYTES)
            ));
        }
        crate::detection::refuse_symlinked_dir_components(inbox, "file inbox directory")?;
        let meta = std::fs::symlink_metadata(inbox)
            .map_err(|e| format!("cannot stat file inbox {}: {e}", inbox.display()))?;
        if !meta.is_dir() {
            return Err(format!(
                "file inbox {} is not a directory",
                inbox.display()
            ));
        }
        let final_path = inbox.join(name);
        if std::fs::symlink_metadata(&final_path).is_ok() {
            return Err(format!(
                "{} already exists in the inbox; refusing to overwrite",
                final_path.display()
            ));
        }
        // O_EXCL temp creation: a planted symlink or stale temp
        // at this name fails instead of being followed. The pid
        // keeps concurrent receivers in one inbox apart; the
        // transfer id keeps same-process transfers apart.
        let temp_path = inbox.join(format!(
            ".crabby-xfer-{}-{}.part",
            std::process::id(),
            transfer_id
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&temp_path).map_err(|e| {
            format!(
                "cannot create transfer temp {}: {e}",
                temp_path.display()
            )
        })?;
        Ok(Self {
            transfer_id,
            name: name.to_string(),
            size,
            expected_sha256: sha256,
            received: 0,
            hasher: Sha256::new(),
            final_path,
            temp_path,
            file: Some(file),
            finished: false,
        })
    }

    pub fn transfer_id(&self) -> u32 {
        self.transfer_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn received(&self) -> u64 {
        self.received
    }

    /// Accept the next in-order chunk. Out-of-order, empty,
    /// oversize, and past-the-declared-size chunks are refused
    /// without writing.
    pub fn write_chunk(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
        if self.finished {
            return Err(format!("transfer {} already finished", self.transfer_id));
        }
        if data.is_empty() || data.len() > MAX_CHUNK_BYTES {
            return Err(format!(
                "chunk of {} bytes outside the 1..={MAX_CHUNK_BYTES} rule",
                data.len()
            ));
        }
        if offset != self.received {
            return Err(format!(
                "chunk offset {offset} does not continue transfer {} at {}",
                self.transfer_id, self.received
            ));
        }
        let end = self
            .received
            .checked_add(data.len() as u64)
            .filter(|end| *end <= self.size)
            .ok_or_else(|| {
                format!(
                    "chunk ends past transfer {} size {}",
                    self.transfer_id, self.size
                )
            })?;
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| format!("transfer {} temp file closed", self.transfer_id))?;
        file.write_all(data)
            .map_err(|e| format!("cannot write {}: {e}", self.temp_path.display()))?;
        self.hasher.update(data);
        self.received = end;
        Ok(())
    }

    /// Verify size + digest and publish the final name. On any
    /// failure the temp file is removed and nothing is stored
    /// under the offered name.
    pub fn finish(mut self) -> Result<PathBuf, String> {
        let result = self.finish_inner();
        if result.is_err() {
            self.cleanup_temp();
        }
        result
    }

    fn finish_inner(&mut self) -> Result<PathBuf, String> {
        if self.received != self.size {
            return Err(format!(
                "transfer {} incomplete: {} of {} bytes",
                self.transfer_id, self.received, self.size
            ));
        }
        let digest = self.hasher.clone().finalize();
        if digest != self.expected_sha256 {
            return Err(format!(
                "transfer {} SHA-256 mismatch; file rejected, nothing stored",
                self.transfer_id
            ));
        }
        let mut file = self
            .file
            .take()
            .ok_or_else(|| format!("transfer {} temp file closed", self.transfer_id))?;
        file.flush()
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("cannot flush {}: {e}", self.temp_path.display()))?;
        drop(file);
        // Publish without overwriting: hard-link fails if the
        // final name appeared since begin(), where rename
        // would silently replace it. Filesystems without hard
        // links fall back to an existence check + rename (the
        // residual race is documented, not hidden).
        match std::fs::hard_link(&self.temp_path, &self.final_path) {
            Ok(()) => {
                let _ = std::fs::remove_file(&self.temp_path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(format!(
                    "{} already exists in the inbox; refusing to overwrite",
                    self.final_path.display()
                ));
            }
            Err(_) => {
                if std::fs::symlink_metadata(&self.final_path).is_ok() {
                    return Err(format!(
                        "{} already exists in the inbox; refusing to overwrite",
                        self.final_path.display()
                    ));
                }
                std::fs::rename(&self.temp_path, &self.final_path).map_err(|e| {
                    format!(
                        "cannot publish {}: {e}",
                        self.final_path.display()
                    )
                })?;
            }
        }
        self.finished = true;
        Ok(self.final_path.clone())
    }

    /// Abandon the transfer: temp file removed, nothing stored.
    pub fn abort(mut self) {
        self.cleanup_temp();
    }

    fn cleanup_temp(&mut self) {
        self.file = None;
        if !self.finished {
            let _ = std::fs::remove_file(&self.temp_path);
        }
    }
}

impl Drop for FileReceiver {
    fn drop(&mut self) {
        self.cleanup_temp();
    }
}

/// The sending half of one transfer: a regular file, hashed
/// before the offer is built so the digest in the offer is
/// the digest of the bytes the chunks will carry (a size
/// change mid-hash or mid-send is detected and refused).
#[derive(Debug)]
pub struct FileSender {
    path: PathBuf,
    name: String,
    size: u64,
    sha256: [u8; 32],
    file: File,
    sent: u64,
}

impl FileSender {
    pub fn open(path: &Path, max_file_bytes: u64) -> Result<Self, String> {
        let meta = std::fs::symlink_metadata(path)
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "{} is a symlink; refusing to send through it",
                path.display()
            ));
        }
        if !meta.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("{} has no usable file name", path.display()))?
            .to_string();
        check_drag_name(&name)?;
        let size = meta.len();
        if size > max_file_bytes.min(MAX_FILE_BYTES) {
            return Err(format!(
                "file {name:?} size {size} over the {}-byte send cap",
                max_file_bytes.min(MAX_FILE_BYTES)
            ));
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // O_NOFOLLOW: the symlink check above and the open
            // must agree even if the path is swapped between.
            options.custom_flags(libc_o_nofollow());
        }
        let mut file = options
            .open(path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let opened = file
            .metadata()
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        if !opened.is_file() || opened.len() != size {
            return Err(format!(
                "{} changed between stat and open; refusing to send",
                path.display()
            ));
        }
        // Hash streaming; read exactly size bytes, then prove
        // EOF so a growing file is caught before the offer.
        let mut hasher = Sha256::new();
        let mut remaining = size;
        let mut buf = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let want = remaining.min(buf.len() as u64) as usize;
            let n = file
                .read(&mut buf[..want])
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            if n == 0 {
                return Err(format!(
                    "{} shrank while hashing; refusing to send",
                    path.display()
                ));
            }
            hasher.update(&buf[..n]);
            remaining -= n as u64;
        }
        let mut extra = [0u8; 1];
        if file
            .read(&mut extra)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?
            != 0
        {
            return Err(format!(
                "{} grew while hashing; refusing to send",
                path.display()
            ));
        }
        file.seek(SeekFrom::Start(0))
            .map_err(|e| format!("cannot rewind {}: {e}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            name,
            size,
            sha256: hasher.finalize(),
            file,
            sent: 0,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn sent(&self) -> u64 {
        self.sent
    }

    pub fn is_exhausted(&self) -> bool {
        self.sent == self.size
    }

    pub fn offer(&self, transfer_id: u32, guest_to_host: bool) -> AgentMessage {
        AgentMessage::FileOffer {
            transfer_id,
            guest_to_host,
            name: self.name.clone(),
            size: self.size,
            sha256: self.sha256,
        }
    }

    /// Read the next chunk message, or `None` when every byte
    /// has been sent. A short read before the declared size
    /// (file shrank mid-send) is an error, never a silent
    /// truncation the receiver would reject at complete time.
    pub fn next_chunk(
        &mut self,
        transfer_id: u32,
    ) -> Option<Result<AgentMessage, String>> {
        if self.is_exhausted() {
            return None;
        }
        let want = (self.size - self.sent).min(MAX_CHUNK_BYTES as u64) as usize;
        let mut data = vec![0u8; want];
        let mut filled = 0;
        while filled < want {
            match self.file.read(&mut data[filled..]) {
                Ok(0) => {
                    return Some(Err(format!(
                        "{} shrank mid-send at {} of {} bytes",
                        self.path.display(),
                        self.sent + filled as u64,
                        self.size
                    )));
                }
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Some(Err(format!(
                        "cannot read {}: {e}",
                        self.path.display()
                    )));
                }
            }
        }
        let offset = self.sent;
        self.sent += want as u64;
        Some(Ok(AgentMessage::FileChunk {
            transfer_id,
            offset,
            data,
        }))
    }
}

/// `O_NOFOLLOW` value per platform (this crate has no libc
/// dependency; the constants are stable kernel ABI).
#[cfg(unix)]
fn libc_o_nofollow() -> i32 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        0o400000
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    )))]
    {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_standard_vectors() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Streaming in awkward pieces equals one-shot, across
        // block boundaries (55/56/64/119/120-byte edges).
        for len in [55usize, 56, 63, 64, 65, 119, 120, 128, 1000] {
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let mut hasher = Sha256::new();
            for piece in data.chunks(7) {
                hasher.update(piece);
            }
            assert_eq!(hasher.finalize(), sha256(&data), "len {len}");
        }
        // One million 'a' (FIPS example).
        let mut hasher = Sha256::new();
        for _ in 0..1000 {
            hasher.update(&[b'a'; 1000]);
        }
        assert_eq!(
            hex(&hasher.finalize()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-filexfer-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn receiver_round_trip_and_no_overwrite() {
        let inbox = temp_dir("recv");
        let data = b"hello transfer".to_vec();
        let mut rx = FileReceiver::begin(
            &inbox,
            1,
            "a.bin",
            data.len() as u64,
            sha256(&data),
            MAX_FILE_BYTES,
        )
        .unwrap();
        // Out-of-order refused without writing.
        assert!(rx.write_chunk(3, b"lo").is_err());
        rx.write_chunk(0, &data[..5]).unwrap();
        rx.write_chunk(5, &data[5..]).unwrap();
        let stored = rx.finish().unwrap();
        assert_eq!(std::fs::read(&stored).unwrap(), data);
        // No temp left behind.
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 1);
        // Second transfer of the same name refused at begin.
        assert!(FileReceiver::begin(
            &inbox,
            2,
            "a.bin",
            1,
            sha256(b"x"),
            MAX_FILE_BYTES
        )
        .unwrap_err()
        .contains("refusing to overwrite"));
        let _ = std::fs::remove_dir_all(&inbox);
    }

    #[test]
    fn receiver_rejects_digest_mismatch_and_abort_cleans_up() {
        let inbox = temp_dir("digest");
        let mut rx =
            FileReceiver::begin(&inbox, 1, "b.bin", 3, sha256(b"abc"), MAX_FILE_BYTES).unwrap();
        rx.write_chunk(0, b"xyz").unwrap();
        assert!(rx.finish().unwrap_err().contains("SHA-256 mismatch"));
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
        // Abort mid-transfer removes the temp.
        let mut rx =
            FileReceiver::begin(&inbox, 2, "c.bin", 10, sha256(b"0123456789"), MAX_FILE_BYTES)
                .unwrap();
        rx.write_chunk(0, b"0123").unwrap();
        rx.abort();
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
        // Incomplete finish refuses and cleans up.
        let mut rx =
            FileReceiver::begin(&inbox, 3, "d.bin", 10, sha256(b"0123456789"), MAX_FILE_BYTES)
                .unwrap();
        rx.write_chunk(0, b"0123").unwrap();
        assert!(rx.finish().unwrap_err().contains("incomplete"));
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
        // Zero-length file stores empty.
        let rx = FileReceiver::begin(&inbox, 4, "empty", 0, sha256(b""), MAX_FILE_BYTES).unwrap();
        let stored = rx.finish().unwrap();
        assert_eq!(std::fs::read(&stored).unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&inbox);
    }

    #[cfg(unix)]
    #[test]
    fn receiver_refuses_symlinked_inbox_and_planted_temp() {
        let base = temp_dir("links");
        let real = base.join("real");
        std::fs::create_dir(&real).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(
            FileReceiver::begin(&link, 1, "a.bin", 1, sha256(b"x"), MAX_FILE_BYTES).is_err()
        );
        // Planted symlink at the temp name: O_EXCL refuses, the
        // victim is untouched.
        let victim = base.join("victim");
        std::fs::write(&victim, b"precious").unwrap();
        let temp = real.join(format!(".crabby-xfer-{}-9.part", std::process::id()));
        std::os::unix::fs::symlink(&victim, &temp).unwrap();
        assert!(
            FileReceiver::begin(&real, 9, "a.bin", 1, sha256(b"x"), MAX_FILE_BYTES).is_err()
        );
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sender_hashes_chunks_and_refuses_non_regular() {
        let dir = temp_dir("send");
        let path = dir.join("payload.bin");
        let data: Vec<u8> = (0..(MAX_CHUNK_BYTES + 5)).map(|i| (i % 253) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let mut tx = FileSender::open(&path, MAX_FILE_BYTES).unwrap();
        assert_eq!(tx.size(), data.len() as u64);
        match tx.offer(4, true) {
            AgentMessage::FileOffer {
                name, size, sha256: digest, ..
            } => {
                assert_eq!(name, "payload.bin");
                assert_eq!(size, data.len() as u64);
                assert_eq!(digest, sha256(&data));
            }
            other => panic!("expected offer, got {}", other.describe()),
        }
        let mut reassembled = Vec::new();
        while let Some(chunk) = tx.next_chunk(4) {
            match chunk.unwrap() {
                AgentMessage::FileChunk { offset, data, .. } => {
                    assert_eq!(offset, reassembled.len() as u64);
                    reassembled.extend_from_slice(&data);
                }
                other => panic!("expected chunk, got {}", other.describe()),
            }
        }
        assert_eq!(reassembled, data);
        // Oversize cap, directory, and (unix) symlink refused.
        assert!(FileSender::open(&path, 10).is_err());
        assert!(FileSender::open(&dir, MAX_FILE_BYTES).is_err());
        #[cfg(unix)]
        {
            let link = dir.join("link.bin");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(FileSender::open(&link, MAX_FILE_BYTES)
                .unwrap_err()
                .contains("symlink"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

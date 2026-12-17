//! SHA-256 (FIPS 180-4) for file hashing: duplicate detection,
//! nearby-share file digests, update-manifest checks, xz checks.
//!
//! Delegates to [`foundation::crypto`] (RustCrypto `sha2` since the
//! ADR 0002 crypto migration); this module previously carried a
//! second hand-rolled copy, now removed so there is exactly one
//! production SHA-256 path. Our reference implementation remains
//! in `foundation::crypto::reference` for dual-run tests.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Streaming SHA-256 hasher.
#[derive(Clone, Default)]
pub struct Sha256(foundation::crypto::Sha256);

impl Sha256 {
    pub fn new() -> Sha256 {
        Sha256(foundation::crypto::Sha256::new())
    }

    pub fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    pub fn finalize(self) -> [u8; 32] {
        self.0.finalize()
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    foundation::crypto::sha256(data)
}

pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    to_hex(&sha256(data))
}

/// Hash a file by streaming it in 64 KiB chunks.
pub fn hash_file(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

/// Hash a file streaming, refusing once more than `cap` bytes
/// have been read (the file may grow between a size check and
/// the hash). Returns the digest and the exact byte count
/// hashed, or `None` when the cap was exceeded.
pub fn hash_file_capped(path: &Path, cap: u64) -> io::Result<Option<([u8; 32], u64)>> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > cap {
            return Ok(None);
        }
        hasher.update(&buf[..n]);
    }
    Ok(Some((hasher.finalize(), total)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    #[test]
    fn known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // One million 'a' (FIPS example) — exercises multi-block streaming.
        let mut h = Sha256::new();
        for _ in 0..1000 {
            h.update(&[b'a'; 1000]);
        }
        assert_eq!(
            to_hex(&h.finalize()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn chunked_updates_match_one_shot() {
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        let one_shot = sha256(&data);
        for chunk in [1usize, 63, 64, 65, 1000] {
            let mut h = Sha256::new();
            for part in data.chunks(chunk) {
                h.update(part);
            }
            assert_eq!(h.finalize(), one_shot, "chunk size {chunk}");
        }
    }

    #[test]
    fn hash_file_matches_memory() {
        let dir = TempDir::new("hash");
        let path = dir.write("data.bin", b"hello crabby");
        assert_eq!(hash_file(&path).unwrap(), sha256(b"hello crabby"));
    }

    #[test]
    fn dual_run_vs_reference() {
        // Crate-backed production path vs our reference SHA-256.
        for len in [0usize, 1, 55, 56, 64, 65, 1000, 65537] {
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            assert_eq!(
                sha256(&data),
                foundation::crypto::reference::sha256(&data),
                "len {len}"
            );
        }
    }
}

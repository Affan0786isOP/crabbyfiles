//! AES behind CrabbyFiles' internal API.
//!
//! AES-GCM (NIST SP 800-38D) is backed by the audited pure-Rust
//! RustCrypto `aes-gcm` crate (ADR 0002, docs/DEPENDENCY_AUDIT.md
//! migration step 1), for 128/192/256-bit keys with 96-bit nonces —
//! the same API and wire format as our own implementation, which
//! remains in [`reference`] as labeled fallback/reference only. The
//! dual-run tests below check the crate against the reference and
//! the NIST vectors.
//!
//! AES block encryption, AES-CMAC (RFC 4493), and AES-CCM (RFC 3610)
//! are still our own implementation, re-exported from [`reference`]:
//! this migration slice adopted no CMAC/CCM crate, and SMB 3.x
//! signing/encryption needs them. That path is not constant-time
//! and is slow versus AES-NI; adopting `cmac`/`ccm` (or the `aes`
//! block cipher under our CMAC/CCM) is a named follow-up in
//! docs/DEPENDENCY_AUDIT.md.

/// Our own AES implementation. Its GCM functions are
/// reference/fallback only; its block cipher, CMAC, and CCM are
/// still production (see module docs).
#[path = "aes_reference.rs"]
pub mod reference;

pub use reference::{aes_ccm_decrypt, aes_ccm_encrypt, aes_cmac, Aes};

use aes_gcm::aead::{Aead as _, KeyInit as _, Payload};
use aes_gcm::aes::cipher::consts::U12;
use aes_gcm::aes::Aes192;
use aes_gcm::{Aes128Gcm, Aes256Gcm, AesGcm, Nonce};

/// AES-GCM seal with a 96-bit nonce: returns ciphertext || 16-byte
/// tag. `None` if the key length is not 16/24/32 or the nonce is
/// not 12 bytes.
pub fn aes_gcm_encrypt(key: &[u8], nonce: &[u8], plaintext: &[u8], aad: &[u8]) -> Option<Vec<u8>> {
    let nonce: &[u8; 12] = nonce.try_into().ok()?;
    let nonce = Nonce::from(*nonce);
    let payload = Payload {
        msg: plaintext,
        aad,
    };
    match key.len() {
        16 => Aes128Gcm::new_from_slice(key)
            .ok()?
            .encrypt(&nonce, payload)
            .ok(),
        24 => AesGcm::<Aes192, U12>::new_from_slice(key)
            .ok()?
            .encrypt(&nonce, payload)
            .ok(),
        32 => Aes256Gcm::new_from_slice(key)
            .ok()?
            .encrypt(&nonce, payload)
            .ok(),
        _ => None,
    }
}

/// AES-GCM open of ciphertext || tag. `None` on authentication
/// failure or bad key/nonce lengths.
pub fn aes_gcm_decrypt(
    key: &[u8],
    nonce: &[u8],
    ciphertext_and_tag: &[u8],
    aad: &[u8],
) -> Option<Vec<u8>> {
    let nonce: &[u8; 12] = nonce.try_into().ok()?;
    if ciphertext_and_tag.len() < 16 {
        return None;
    }
    let nonce = Nonce::from(*nonce);
    let payload = Payload {
        msg: ciphertext_and_tag,
        aad,
    };
    match key.len() {
        16 => Aes128Gcm::new_from_slice(key)
            .ok()?
            .decrypt(&nonce, payload)
            .ok(),
        24 => AesGcm::<Aes192, U12>::new_from_slice(key)
            .ok()?
            .decrypt(&nonce, payload)
            .ok(),
        32 => Aes256Gcm::new_from_slice(key)
            .ok()?
            .decrypt(&nonce, payload)
            .ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }
    fn sample(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                (z ^ (z >> 31)) as u8
            })
            .collect()
    }

    #[test]
    fn nist_gcm_vectors() {
        // McGrew & Viega GCM test cases (also SP 800-38D examples).
        let cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "00000000000000000000000000000000",
                "000000000000000000000000",
                "",
                "",
                "58e2fccefa7e3061367f1d57a4e7455a",
            ),
            (
                "00000000000000000000000000000000",
                "000000000000000000000000",
                "00000000000000000000000000000000",
                "",
                "0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf",
            ),
            (
                "feffe9928665731c6d6a8f9467308308",
                "cafebabefacedbaddecaf888",
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
                "feedfacedeadbeeffeedfacedeadbeefabaddad2",
                "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e0915bc94fbc3221a5db94fae95ae7121a47",
            ),
            (
                "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308",
                "cafebabefacedbaddecaf888",
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
                "feedfacedeadbeeffeedfacedeadbeefabaddad2",
                "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f66276fc6ece0f4e1768cddf8853bb2d551b",
            ),
        ];
        for (key, iv, pt, aad, expected) in cases {
            let sealed = aes_gcm_encrypt(&unhex(key), &unhex(iv), &unhex(pt), &unhex(aad)).unwrap();
            assert_eq!(sealed, unhex(expected), "key {key}");
            assert_eq!(
                aes_gcm_decrypt(&unhex(key), &unhex(iv), &sealed, &unhex(aad)).unwrap(),
                unhex(pt)
            );
            let mut bad = sealed.clone();
            *bad.last_mut().unwrap() ^= 1;
            assert!(aes_gcm_decrypt(&unhex(key), &unhex(iv), &bad, &unhex(aad)).is_none());
            assert!(aes_gcm_decrypt(&unhex(key), &unhex(iv), &sealed, b"wrong aad").is_none());
        }
        assert!(aes_gcm_encrypt(&[0u8; 15], &[0u8; 12], b"x", b"").is_none());
        assert!(aes_gcm_encrypt(&[0u8; 16], &[0u8; 11], b"x", b"").is_none());
        assert!(aes_gcm_decrypt(&[0u8; 16], &[0u8; 12], &[0u8; 15], b"").is_none());
    }

    /// Dual-run: crate-backed GCM vs our reference implementation,
    /// all key sizes (including AES-192, which the crate exposes
    /// only via its generic type), cross-decrypting both ways.
    #[test]
    fn dual_run_gcm_vs_reference() {
        for (i, key_len) in [16usize, 24, 32].iter().enumerate() {
            for (j, len) in [0usize, 1, 15, 16, 17, 64, 500].iter().enumerate() {
                let key = sample(*key_len, 0x6C0 + (i * 100 + j) as u64);
                let nonce = sample(12, 0xB0B + j as u64);
                let plaintext = sample(*len, 0xD00D + j as u64);
                let aad = sample(j * 5, 0xAAD + j as u64);
                let sealed = aes_gcm_encrypt(&key, &nonce, &plaintext, &aad).unwrap();
                let sealed_ref =
                    reference::aes_gcm_encrypt(&key, &nonce, &plaintext, &aad).unwrap();
                assert_eq!(sealed, sealed_ref, "key {key_len} len {len}");
                assert_eq!(
                    aes_gcm_decrypt(&key, &nonce, &sealed_ref, &aad).unwrap(),
                    plaintext
                );
                assert_eq!(
                    reference::aes_gcm_decrypt(&key, &nonce, &sealed, &aad).unwrap(),
                    plaintext
                );
                // GMAC shape (empty plaintext, message as AAD) — the
                // SMB signing use — agrees too.
                assert_eq!(
                    aes_gcm_encrypt(&key, &nonce, b"", &plaintext).unwrap(),
                    reference::aes_gcm_encrypt(&key, &nonce, b"", &plaintext).unwrap()
                );
            }
        }
    }
}

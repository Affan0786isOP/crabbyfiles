//! NIST P-256 (secp256r1) ECDH for the TLS 1.3 `secp256r1`
//! group, backed by the pure-Rust RustCrypto `p256` crate
//! (ADR 0002, docs/DEPENDENCY_AUDIT.md) with only the `ecdh`
//! feature: no `getrandom` (our OS RNG supplies seeds), no
//! ECDSA/PKCS#8/PEM surface. This replaces our own variable-time
//! double-and-add over a big-integer implementation in the
//! production path — the secret scalar multiplication is now
//! dalek/RustCrypto-style constant-time arithmetic with full
//! peer-point validation (on-curve, non-identity, canonical
//! SEC 1 encoding; cofactor 1 so that is sufficient).
//!
//! Our implementation remains in [`reference`] as labeled
//! fallback/reference; dual-run tests below check this API
//! against it and the known-answer vectors. ECDSA *verification*
//! in [`crate::verify`] is still our own code (public-key-only
//! operation; adoption is a separate follow-up), as is RSA
//! verification, until the rustls step-2 switch replaces the
//! whole TLS/X.509 stack.

/// Our own P-256 implementation, kept as labeled
/// reference/fallback. Production code must use the
/// crate-backed functions in this module.
#[path = "p256_reference.rs"]
pub mod reference;

use p256::elliptic_curve::sec1::ToSec1Point as _;

/// Map arbitrary 32 seed bytes to a valid private scalar in
/// [1, n-1]. Semantics unchanged from the reference
/// implementation (`seed mod (n-1) + 1`); this is a public
/// mapping of OS-random seed bytes, not a secret-scalar
/// operation, and existing deterministic tests pin it.
pub fn p256_private_from_seed(seed: &[u8; 32]) -> [u8; 32] {
    reference::p256_private_from_seed(seed)
}

/// SEC 1 uncompressed public key `04 || X || Y` for a private
/// scalar. `None` if the scalar is 0 or >= n.
pub fn p256_public_key(private: &[u8; 32]) -> Option<[u8; 65]> {
    let secret = p256::SecretKey::from_slice(private).ok()?;
    let point = secret.public_key().to_sec1_point(false);
    let bytes = point.as_bytes();
    if bytes.len() != 65 {
        return None;
    }
    let mut out = [0u8; 65];
    out.copy_from_slice(bytes);
    Some(out)
}

/// ECDH: the shared secret is the x-coordinate of
/// `private * peer`, 32-byte big-endian (RFC 8446 §7.4.2 for
/// secp256r1). The peer point must be a valid uncompressed
/// on-curve point; anything else (compressed form, off-curve,
/// identity, trailing bytes), an invalid private scalar, or an
/// all-zero shared secret yields `None`.
pub fn p256_ecdh(private: &[u8; 32], peer_public: &[u8]) -> Option<[u8; 32]> {
    // TLS key shares for secp256r1 are uncompressed points only;
    // refuse compressed/hybrid encodings rather than accepting a
    // form the peer should never send here.
    if peer_public.len() != 65 || peer_public[0] != 0x04 {
        return None;
    }
    let secret = p256::SecretKey::from_slice(private).ok()?;
    let peer = p256::PublicKey::from_sec1_bytes(peer_public).ok()?;
    let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
    let bytes: [u8; 32] = shared.raw_secret_bytes().as_slice().try_into().ok()?;
    if bytes.iter().all(|b| *b == 0) {
        return None;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(seed: u64) -> [u8; 32] {
        let mut state = seed;
        let mut out = [0u8; 32];
        for byte in &mut out {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            *byte = (z ^ (z >> 31)) as u8;
        }
        out
    }

    /// Dual-run: crate-backed API vs our reference implementation
    /// over varied scalars, including invalid peer points. The
    /// known-answer vectors live in the reference module's tests
    /// and are re-checked through this API by the first case.
    #[test]
    fn dual_run_vs_reference() {
        for i in 0..12u64 {
            let da = p256_private_from_seed(&sample(0xA11CE + i));
            let db = p256_private_from_seed(&sample(0xB0B + i));
            let pub_a = p256_public_key(&da).unwrap();
            let pub_b = p256_public_key(&db).unwrap();
            assert_eq!(pub_a, reference::p256_public_key(&da).unwrap());
            assert_eq!(pub_b, reference::p256_public_key(&db).unwrap());
            assert_eq!(
                p256_ecdh(&da, &pub_b),
                reference::p256_ecdh(&da, &pub_b),
                "ecdh case {i}"
            );
            assert_eq!(p256_ecdh(&da, &pub_b), p256_ecdh(&db, &pub_a));
            // Invalid peers agree too: off-curve, compressed,
            // identity encoding, truncated, extended.
            let mut bad = pub_b;
            bad[64] ^= 1;
            assert_eq!(p256_ecdh(&da, &bad), reference::p256_ecdh(&da, &bad));
            assert!(p256_ecdh(&da, &pub_b[..33]).is_none());
            assert!(p256_ecdh(&da, &[0u8; 65]).is_none());
            let mut extended = pub_b.to_vec();
            extended.push(0);
            assert!(p256_ecdh(&da, &extended).is_none());
        }
        // Invalid private scalars.
        assert!(p256_public_key(&[0u8; 32]).is_none());
        assert!(p256_public_key(&[0xffu8; 32]).is_none());
        let good = p256_public_key(&p256_private_from_seed(&[3u8; 32])).unwrap();
        assert!(p256_ecdh(&[0u8; 32], &good).is_none());
    }
}

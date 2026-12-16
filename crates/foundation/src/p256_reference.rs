//! Our own NIST P-256 (secp256r1) ECDH implementation —
//! REFERENCE / FALLBACK only. Production ECDH goes through the
//! RustCrypto `p256` crate behind [`super`] (ADR 0002); the
//! dual-run tests there check it against this implementation.
//! Do not call these functions from new production code (the one
//! exception is the seed-to-scalar mapping re-exported by
//! [`super`], whose semantics are pinned by existing tests).
//!
//! Originally written for the TLS 1.3
//! `secp256r1` group (RFC 8446 §4.2.7; curve parameters per SEC 2 /
//! FIPS 186-4, as also specified for IKE in RFC 5903).
//!
//! Point arithmetic is Jacobian over [`crate::verify::BigUint`], the
//! same approach as ECDSA verification in [`crate::verify`]. Peer
//! public keys are validated to be on the curve and in range before
//! use (full public-key validation, SP 800-56A §5.6.2.3.3 style: since
//! the cofactor is 1, on-curve + not-infinity is sufficient).
//!
//! Honest limits: scalar multiplication is plain double-and-add over
//! a variable-time big-integer implementation — not constant-time.
//! Acceptable for an ephemeral TLS key share in this codebase's threat
//! model, but not hardened against timing side channels.

use crate::verify::{BigUint, P256PublicKey};

struct Curve {
    p: BigUint,
    a: BigUint,
    gx: BigUint,
    gy: BigUint,
    n: BigUint,
}

fn curve() -> Curve {
    let h = |s: &str| {
        let bytes: Vec<u8> = (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect();
        BigUint::from_be_bytes(&bytes)
    };
    Curve {
        p: h("ffffffff00000001000000000000000000000000ffffffffffffffffffffffff"),
        a: h("ffffffff00000001000000000000000000000000fffffffffffffffffffffffc"),
        gx: h("6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296"),
        gy: h("4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"),
        n: h("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551"),
    }
}

fn mod_add(a: &BigUint, b: &BigUint, m: &BigUint) -> BigUint {
    let sum = a.add(b);
    if sum >= *m {
        sum.sub(m)
    } else {
        sum
    }
}

fn mod_sub(a: &BigUint, b: &BigUint, m: &BigUint) -> BigUint {
    if a >= b {
        a.sub(b)
    } else {
        a.add(m).sub(b)
    }
}

/// Jacobian point (X, Y, Z), affine x = X/Z², y = Y/Z³; Z = 0 is infinity.
#[derive(Clone)]
struct JacPoint {
    x: BigUint,
    y: BigUint,
    z: BigUint,
}

impl JacPoint {
    fn infinity() -> Self {
        Self {
            x: BigUint::zero(),
            y: BigUint::one(),
            z: BigUint::zero(),
        }
    }
    fn is_infinity(&self) -> bool {
        self.z.is_zero()
    }
    fn double(&self, c: &Curve) -> Self {
        if self.is_infinity() || self.y.is_zero() {
            return Self::infinity();
        }
        let p = &c.p;
        let y2 = self.y.modmul(&self.y, p);
        let s = BigUint::from_u64(4).modmul(&self.x, p).modmul(&y2, p);
        let z2 = self.z.modmul(&self.z, p);
        let z4 = z2.modmul(&z2, p);
        let m = mod_add(
            &BigUint::from_u64(3).modmul(&self.x.modmul(&self.x, p), p),
            &c.a.modmul(&z4, p),
            p,
        );
        let x3 = mod_sub(&m.modmul(&m, p), &mod_add(&s, &s, p), p);
        let y4 = y2.modmul(&y2, p);
        let y3 = mod_sub(
            &m.modmul(&mod_sub(&s, &x3, p), p),
            &BigUint::from_u64(8).modmul(&y4, p),
            p,
        );
        let z3 = BigUint::from_u64(2).modmul(&self.y, p).modmul(&self.z, p);
        Self {
            x: x3,
            y: y3,
            z: z3,
        }
    }
    fn add(&self, other: &Self, c: &Curve) -> Self {
        if self.is_infinity() {
            return other.clone();
        }
        if other.is_infinity() {
            return self.clone();
        }
        let p = &c.p;
        let z1z1 = self.z.modmul(&self.z, p);
        let z2z2 = other.z.modmul(&other.z, p);
        let u1 = self.x.modmul(&z2z2, p);
        let u2 = other.x.modmul(&z1z1, p);
        let s1 = self.y.modmul(&other.z, p).modmul(&z2z2, p);
        let s2 = other.y.modmul(&self.z, p).modmul(&z1z1, p);
        if u1 == u2 {
            if s1 != s2 {
                return Self::infinity();
            }
            return self.double(c);
        }
        let h = mod_sub(&u2, &u1, p);
        let r = mod_sub(&s2, &s1, p);
        let h2 = h.modmul(&h, p);
        let h3 = h2.modmul(&h, p);
        let x3 = mod_sub(
            &mod_sub(&r.modmul(&r, p), &h3, p),
            &mod_add(&u1.modmul(&h2, p), &u1.modmul(&h2, p), p),
            p,
        );
        let y3 = mod_sub(
            &r.modmul(&mod_sub(&u1.modmul(&h2, p), &x3, p), p),
            &s1.modmul(&h3, p),
            p,
        );
        let z3 = h.modmul(&self.z, p).modmul(&other.z, p);
        Self {
            x: x3,
            y: y3,
            z: z3,
        }
    }
    fn scalar_mul(&self, k: &BigUint, c: &Curve) -> Self {
        let mut result = Self::infinity();
        for i in (0..k.bit_len()).rev() {
            result = result.double(c);
            if k.bit(i) {
                result = result.add(self, c);
            }
        }
        result
    }
    fn to_affine(&self, c: &Curve) -> Option<(BigUint, BigUint)> {
        if self.is_infinity() {
            return None;
        }
        let z_inv = self.z.modinv_prime(&c.p);
        let z_inv2 = z_inv.modmul(&z_inv, &c.p);
        let z_inv3 = z_inv2.modmul(&z_inv, &c.p);
        Some((self.x.modmul(&z_inv2, &c.p), self.y.modmul(&z_inv3, &c.p)))
    }
}

fn valid_scalar(private: &[u8; 32], c: &Curve) -> Option<BigUint> {
    let d = BigUint::from_be_bytes(private);
    if d.is_zero() || d >= c.n {
        None
    } else {
        Some(d)
    }
}

/// Map arbitrary 32 seed bytes to a valid private scalar in [1, n-1]
/// via `seed mod (n-1) + 1`. For deriving an ephemeral key from OS
/// randomness without a rejection loop; the bias is negligible
/// (n is within 2^-32 of 2^256).
pub fn p256_private_from_seed(seed: &[u8; 32]) -> [u8; 32] {
    let c = curve();
    let n_minus_1 = c.n.sub(&BigUint::one());
    let d = BigUint::from_be_bytes(seed)
        .rem(&n_minus_1)
        .add(&BigUint::one());
    d.to_be_bytes_len(32).try_into().expect("32-byte scalar")
}

/// SEC 1 uncompressed public key `04 || X || Y` for a private scalar.
/// `None` if the scalar is 0 or >= n.
pub fn p256_public_key(private: &[u8; 32]) -> Option<[u8; 65]> {
    let c = curve();
    let d = valid_scalar(private, &c)?;
    let g = JacPoint {
        x: c.gx.clone(),
        y: c.gy.clone(),
        z: BigUint::one(),
    };
    let (x, y) = g.scalar_mul(&d, &c).to_affine(&c)?;
    let mut out = [0u8; 65];
    out[0] = 0x04;
    out[1..33].copy_from_slice(&x.to_be_bytes_len(32));
    out[33..65].copy_from_slice(&y.to_be_bytes_len(32));
    Some(out)
}

/// ECDH: the shared secret is the x-coordinate of `private * peer`,
/// 32-byte big-endian (RFC 8446 §7.4.2 for secp256r1). The peer point
/// must be a valid uncompressed on-curve point; anything else, an
/// invalid private scalar, or a result at infinity yields `None`.
pub fn p256_ecdh(private: &[u8; 32], peer_public: &[u8]) -> Option<[u8; 32]> {
    let c = curve();
    let d = valid_scalar(private, &c)?;
    let peer = P256PublicKey::from_uncompressed(peer_public)?;
    let point = JacPoint {
        x: peer.x,
        y: peer.y,
        z: BigUint::one(),
    };
    let (x, _y) = point.scalar_mul(&d, &c).to_affine(&c)?;
    Some(x.to_be_bytes_len(32).try_into().expect("32-byte x"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arr32(s: &str) -> [u8; 32] {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    }

    #[test]
    fn generator_multiples() {
        // 1*G is the generator; 2*G is the well-known SEC 2 value.
        let mut one = [0u8; 32];
        one[31] = 1;
        let public = p256_public_key(&one).unwrap();
        assert_eq!(
            &public[1..33],
            &arr32("6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296")
        );
        assert_eq!(
            &public[33..65],
            &arr32("4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5")
        );
        let mut two = [0u8; 32];
        two[31] = 2;
        let public = p256_public_key(&two).unwrap();
        assert_eq!(public[0], 0x04);
        assert_eq!(
            &public[1..33],
            &arr32("7cf27b188d034f7e8a52380304b51ac3c08969e277f21b35a60b48fc47669978")
        );
        assert_eq!(
            &public[33..65],
            &arr32("07775510db8ed040293d9ac69f7430dbba7dade63ce982299e04b79d227873d1")
        );
    }

    #[test]
    fn ecdh_known_answer_and_symmetry() {
        // Fixed private scalars; public keys and shared secret
        // cross-checked with an independent implementation.
        let da = arr32("c8ffe688d367b2374c7a7d8b5b53c0c9f0b09a2f9d3a5b6c7d8e9f0a1b2c3d4e");
        let db = arr32("1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef");
        let pub_a = p256_public_key(&da).unwrap();
        let pub_b = p256_public_key(&db).unwrap();
        assert_eq!(
            &pub_a[1..33],
            &arr32("59d13bc7291b2cd50b0c0db0867a914b6d5ea6b247662f49e88d2eb7eaa2ab4c")
        );
        assert_eq!(
            &pub_a[33..65],
            &arr32("ad908716e0feabe7009291ff0ad312db08c81c23303f5c5b2ddc61c61a95fa91")
        );
        assert_eq!(
            &pub_b[1..33],
            &arr32("471c3e758c4904285bba7e53118ed0f524adeb0757d25bd2f8e7b0d76dfa714c")
        );
        let expected = arr32("83867666846598012548d94fb74f9ea5aa4aa6adce0469b8c26ae54db201ef9b");
        assert_eq!(p256_ecdh(&da, &pub_b), Some(expected));
        assert_eq!(p256_ecdh(&db, &pub_a), Some(expected));
    }

    #[test]
    fn invalid_inputs_rejected() {
        let da = arr32("c8ffe688d367b2374c7a7d8b5b53c0c9f0b09a2f9d3a5b6c7d8e9f0a1b2c3d4e");
        // Zero and n scalars.
        assert!(p256_public_key(&[0u8; 32]).is_none());
        let n = arr32("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551");
        assert!(p256_public_key(&n).is_none());
        assert!(p256_public_key(&[0xffu8; 32]).is_none());
        // Off-curve peer (generator with y+1), compressed form, garbage.
        let mut bad = p256_public_key(&da).unwrap();
        bad[64] ^= 1;
        assert!(p256_ecdh(&da, &bad).is_none());
        let good = p256_public_key(&da).unwrap();
        assert!(p256_ecdh(&da, &good[..33]).is_none());
        assert!(p256_ecdh(&da, &[0u8; 65]).is_none());
        assert!(p256_ecdh(&[0u8; 32], &good).is_none());
        // Seed mapping always lands in range.
        for seed in [[0u8; 32], [0xffu8; 32], da] {
            let private = p256_private_from_seed(&seed);
            assert!(p256_public_key(&private).is_some());
        }
        let mut one = [0u8; 32];
        one[31] = 1;
        assert_eq!(p256_private_from_seed(&[0u8; 32]), one);
    }
}

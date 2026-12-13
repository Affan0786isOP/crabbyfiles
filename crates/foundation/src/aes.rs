//! AES (FIPS 197) block encryption and AES-GCM AEAD (NIST SP 800-38D),
//! implemented from the specifications, std only.
//!
//! Only the forward cipher is implemented: GCM is a counter-mode
//! construction, so decryption also only needs block encryption.
//! Key sizes 128, 192, and 256 bits are supported; TLS uses 128/256.
//!
//! Honest limits: this is a straightforward table-free implementation
//! (the S-box is computed from GF(2^8) arithmetic, GHASH multiplication
//! is bit-by-bit). It is not constant-time with respect to cache or
//! branch timing and is much slower than AES-NI; it exists so the TLS
//! client can negotiate the mandatory AES-GCM cipher suites without a
//! dependency. Tag comparison is constant-time.

/// AES forward cipher with an expanded key schedule.
pub struct Aes {
    round_keys: Vec<[u8; 16]>,
}

impl Aes {
    /// Expand a 16-, 24-, or 32-byte key. `None` for other lengths.
    pub fn new(key: &[u8]) -> Option<Self> {
        let nk = match key.len() {
            16 => 4,
            24 => 6,
            32 => 8,
            _ => return None,
        };
        let nr = nk + 6;
        let sbox = sbox();
        let mut words: Vec<[u8; 4]> = Vec::with_capacity(4 * (nr + 1));
        for i in 0..nk {
            words.push([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
        }
        let mut rcon = 1u8;
        for i in nk..4 * (nr + 1) {
            let mut temp = words[i - 1];
            if i % nk == 0 {
                // RotWord, SubWord, xor round constant.
                temp = [
                    sbox[temp[1] as usize] ^ rcon,
                    sbox[temp[2] as usize],
                    sbox[temp[3] as usize],
                    sbox[temp[0] as usize],
                ];
                rcon = xtime(rcon);
            } else if nk > 6 && i % nk == 4 {
                temp = [
                    sbox[temp[0] as usize],
                    sbox[temp[1] as usize],
                    sbox[temp[2] as usize],
                    sbox[temp[3] as usize],
                ];
            }
            let prev = words[i - nk];
            words.push([
                prev[0] ^ temp[0],
                prev[1] ^ temp[1],
                prev[2] ^ temp[2],
                prev[3] ^ temp[3],
            ]);
        }
        let round_keys = words
            .chunks_exact(4)
            .map(|c| {
                let mut rk = [0u8; 16];
                for (j, word) in c.iter().enumerate() {
                    rk[4 * j..4 * j + 4].copy_from_slice(word);
                }
                rk
            })
            .collect();
        Some(Self { round_keys })
    }

    /// Encrypt one 16-byte block (FIPS 197 §5.1). State is column-major:
    /// byte `4*c + r` is row `r`, column `c`, matching the input order.
    pub fn encrypt_block(&self, block: &[u8; 16]) -> [u8; 16] {
        let sbox = sbox();
        let nr = self.round_keys.len() - 1;
        let mut state = *block;
        add_round_key(&mut state, &self.round_keys[0]);
        for round in 1..nr {
            sub_bytes(&mut state, &sbox);
            shift_rows(&mut state);
            mix_columns(&mut state);
            add_round_key(&mut state, &self.round_keys[round]);
        }
        sub_bytes(&mut state, &sbox);
        shift_rows(&mut state);
        add_round_key(&mut state, &self.round_keys[nr]);
        state
    }
}

fn add_round_key(state: &mut [u8; 16], round_key: &[u8; 16]) {
    for i in 0..16 {
        state[i] ^= round_key[i];
    }
}

fn sub_bytes(state: &mut [u8; 16], sbox: &[u8; 256]) {
    for byte in state.iter_mut() {
        *byte = sbox[*byte as usize];
    }
}

fn shift_rows(state: &mut [u8; 16]) {
    let old = *state;
    for r in 0..4 {
        for c in 0..4 {
            state[4 * c + r] = old[4 * ((c + r) % 4) + r];
        }
    }
}

/// Multiply by x modulo the AES polynomial x^8+x^4+x^3+x+1.
fn xtime(mut v: u8) -> u8 {
    let carry = v & 0x80;
    v <<= 1;
    if carry != 0 {
        v ^= 0x1b;
    }
    v
}

fn mix_columns(state: &mut [u8; 16]) {
    for c in 0..4 {
        let s = [
            state[4 * c],
            state[4 * c + 1],
            state[4 * c + 2],
            state[4 * c + 3],
        ];
        state[4 * c] = xtime(s[0]) ^ xtime(s[1]) ^ s[1] ^ s[2] ^ s[3];
        state[4 * c + 1] = s[0] ^ xtime(s[1]) ^ xtime(s[2]) ^ s[2] ^ s[3];
        state[4 * c + 2] = s[0] ^ s[1] ^ xtime(s[2]) ^ xtime(s[3]) ^ s[3];
        state[4 * c + 3] = xtime(s[0]) ^ s[0] ^ s[1] ^ s[2] ^ xtime(s[3]);
    }
}

/// The AES S-box, computed as the GF(2^8) multiplicative inverse
/// followed by the affine transform (FIPS 197 §5.1.1), rather than
/// embedding a 256-entry table that could hide a transcription error.
fn sbox() -> [u8; 256] {
    // exp/log tables with generator 3.
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x = 1u8;
    for i in 0..255 {
        exp[i] = x;
        log[x as usize] = i as u8;
        x ^= xtime(x); // multiply by 3 = x*2 ^ x
    }
    for i in 255..512 {
        exp[i] = exp[i - 255];
    }
    let mut table = [0u8; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let inv = if i == 0 {
            0
        } else {
            exp[255 - log[i] as usize]
        };
        *slot = inv
            ^ inv.rotate_left(1)
            ^ inv.rotate_left(2)
            ^ inv.rotate_left(3)
            ^ inv.rotate_left(4)
            ^ 0x63;
    }
    table
}

// ------------------------------------------------------------------- GCM

/// GHASH multiplication in GF(2^128) with the GCM polynomial
/// x^128 + x^7 + x^2 + x + 1, in the bit-reflected convention of
/// SP 800-38D §6.3 (Algorithm 1 there). Bit-by-bit: simple and
/// obviously correct, not fast.
fn ghash_mul(x: &[u8; 16], y: &[u8; 16]) -> [u8; 16] {
    let mut z = [0u8; 16];
    let mut v = *y;
    for i in 0..128 {
        if (x[i / 8] >> (7 - (i % 8))) & 1 == 1 {
            for j in 0..16 {
                z[j] ^= v[j];
            }
        }
        let lsb = v[15] & 1;
        // v >>= 1 as a 128-bit big-endian integer.
        let mut carry = 0u8;
        for byte in v.iter_mut() {
            let next_carry = (*byte & 1) << 7;
            *byte = (*byte >> 1) | carry;
            carry = next_carry;
        }
        if lsb == 1 {
            v[0] ^= 0xe1; // R = 11100001 || 0^120
        }
    }
    z
}

fn ghash(h: &[u8; 16], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    let mut y = [0u8; 16];
    let mut absorb = |data: &[u8]| {
        for chunk in data.chunks(16) {
            let mut block = [0u8; 16];
            block[..chunk.len()].copy_from_slice(chunk);
            for i in 0..16 {
                y[i] ^= block[i];
            }
            y = ghash_mul(&y, h);
        }
    };
    absorb(aad);
    absorb(ciphertext);
    let mut len_block = [0u8; 16];
    len_block[..8].copy_from_slice(&((aad.len() as u64) * 8).to_be_bytes());
    len_block[8..].copy_from_slice(&((ciphertext.len() as u64) * 8).to_be_bytes());
    for i in 0..16 {
        y[i] ^= len_block[i];
    }
    ghash_mul(&y, h)
}

/// Counter-mode encryption starting at inc32(J0), where
/// J0 = nonce || 0x00000001 for the 96-bit nonces TLS uses.
fn gctr(aes: &Aes, nonce: &[u8; 12], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut counter = 2u32; // inc32(J0)
    for chunk in data.chunks(16) {
        let mut block = [0u8; 16];
        block[..12].copy_from_slice(nonce);
        block[12..].copy_from_slice(&counter.to_be_bytes());
        counter = counter.wrapping_add(1);
        let keystream = aes.encrypt_block(&block);
        out.extend(chunk.iter().zip(keystream.iter()).map(|(a, b)| a ^ b));
    }
    out
}

fn gcm_tag(aes: &Aes, nonce: &[u8; 12], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    let h = aes.encrypt_block(&[0u8; 16]);
    let s = ghash(&h, aad, ciphertext);
    let mut j0 = [0u8; 16];
    j0[..12].copy_from_slice(nonce);
    j0[15] = 1;
    let mask = aes.encrypt_block(&j0);
    let mut tag = [0u8; 16];
    for i in 0..16 {
        tag[i] = s[i] ^ mask[i];
    }
    tag
}

/// AES-GCM seal with a 96-bit nonce: returns ciphertext || 16-byte tag.
/// `None` if the key length is not 16/24/32 or the nonce is not 12 bytes.
pub fn aes_gcm_encrypt(key: &[u8], nonce: &[u8], plaintext: &[u8], aad: &[u8]) -> Option<Vec<u8>> {
    let aes = Aes::new(key)?;
    let nonce: &[u8; 12] = nonce.try_into().ok()?;
    let mut out = gctr(&aes, nonce, plaintext);
    let tag = gcm_tag(&aes, nonce, aad, &out);
    out.extend_from_slice(&tag);
    Some(out)
}

/// AES-GCM open of ciphertext || tag. `None` on authentication failure
/// or bad key/nonce lengths.
pub fn aes_gcm_decrypt(
    key: &[u8],
    nonce: &[u8],
    ciphertext_and_tag: &[u8],
    aad: &[u8],
) -> Option<Vec<u8>> {
    let aes = Aes::new(key)?;
    let nonce: &[u8; 12] = nonce.try_into().ok()?;
    if ciphertext_and_tag.len() < 16 {
        return None;
    }
    let (ciphertext, tag) = ciphertext_and_tag.split_at(ciphertext_and_tag.len() - 16);
    let expected = gcm_tag(&aes, nonce, aad, ciphertext);
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= expected[i] ^ tag[i];
    }
    if diff != 0 {
        return None;
    }
    Some(gctr(&aes, nonce, ciphertext))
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

    #[test]
    fn fips197_block_vectors() {
        // FIPS 197 Appendix C.
        let pt: [u8; 16] = unhex("00112233445566778899aabbccddeeff")
            .try_into()
            .unwrap();
        let aes128 = Aes::new(&unhex("000102030405060708090a0b0c0d0e0f")).unwrap();
        assert_eq!(
            aes128.encrypt_block(&pt).to_vec(),
            unhex("69c4e0d86a7b0430d8cdb78070b4c55a")
        );
        let aes192 = Aes::new(&unhex("000102030405060708090a0b0c0d0e0f1011121314151617")).unwrap();
        assert_eq!(
            aes192.encrypt_block(&pt).to_vec(),
            unhex("dda97ca4864cdfe06eaf70a0ec0d7191")
        );
        let aes256 = Aes::new(&unhex(
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
        ))
        .unwrap();
        assert_eq!(
            aes256.encrypt_block(&pt).to_vec(),
            unhex("8ea2b7ca516745bfeafc49904b496089")
        );
        assert!(Aes::new(&[0u8; 15]).is_none());
    }

    #[test]
    fn nist_gcm_vectors() {
        // McGrew & Viega GCM test cases (also SP 800-38D examples),
        // cross-checked against OpenSSL.
        let cases: &[(&str, &str, &str, &str, &str)] = &[
            // key, iv, plaintext, aad, ciphertext||tag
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
                "0000000000000000000000000000000000000000000000000000000000000000",
                "000000000000000000000000",
                "",
                "",
                "530f8afbc74536b9a963b4f1c4cb738b",
            ),
            (
                "0000000000000000000000000000000000000000000000000000000000000000",
                "000000000000000000000000",
                "00000000000000000000000000000000",
                "",
                "cea7403d4d606b6e074ec5d3baf39d18d0d1c8a799996bf0265b98b5d48ab919",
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
            let opened = aes_gcm_decrypt(&unhex(key), &unhex(iv), &sealed, &unhex(aad)).unwrap();
            assert_eq!(opened, unhex(pt));
            // Tampered tag, ciphertext, and AAD all fail.
            let mut bad = sealed.clone();
            *bad.last_mut().unwrap() ^= 1;
            assert!(aes_gcm_decrypt(&unhex(key), &unhex(iv), &bad, &unhex(aad)).is_none());
            if !pt.is_empty() {
                let mut bad = sealed.clone();
                bad[0] ^= 1;
                assert!(aes_gcm_decrypt(&unhex(key), &unhex(iv), &bad, &unhex(aad)).is_none());
            }
            assert!(aes_gcm_decrypt(&unhex(key), &unhex(iv), &sealed, b"wrong aad").is_none());
        }
        // Bad lengths.
        assert!(aes_gcm_encrypt(&[0u8; 15], &[0u8; 12], b"x", b"").is_none());
        assert!(aes_gcm_encrypt(&[0u8; 16], &[0u8; 11], b"x", b"").is_none());
        assert!(aes_gcm_decrypt(&[0u8; 16], &[0u8; 12], &[0u8; 15], b"").is_none());
    }
}

//! Password-path mutation/truncation sweeps (the
//! docs/TESTING_BACKLOG.md Archive item, KDF cost noted).
//!
//! Every supported password path gets an encrypted fixture:
//! traditional ZipCrypto (stored + deflated), WinZip AES
//! (AE-2/AES-128 stored, AE-1/AES-256 deflated), 7z AES-256
//! (LZMA folder, encrypted header), RAR5 AES-256 (entry,
//! encrypted headers) and RAR4 AES-128 (entry, encrypted
//! headers). The generic sweeps truncate at every length and
//! flip single bytes across the whole archive, always through
//! the app model (`open_bytes_with_password` +
//! `read_entry_with_password` with the correct password), and
//! pin three invariants: never a panic, never wrong plaintext
//! returned as success, and errors are typed `ArchiveError`s
//! with honest messages. The one allowed wrong-plaintext
//! success is a mutation that removes the entry's declared
//! CRC-32 itself (7z/RAR file-info flags): with no integrity
//! value left in the archive there is nothing to check
//! against, which is a format limit, not a reader bug — the
//! sweep asserts that is the *only* way it can happen.
//!
//! KDF cost bounds the sweep shape. Fixtures use the smallest
//! valid KDF parameters available (7z NumCyclesPower 3/5,
//! RAR5 kdf_count 12, WinZip's fixed 1000 PBKDF2 rounds), so
//! the cheap paths sweep every offset with three patterns.
//! RAR4's KDF is fixed at 262144 SHA-1 rounds by the format
//! and RAR5's fixture kdf_count 12 is 4096 PBKDF2-HMAC-SHA256
//! rounds (tens of milliseconds per derivation in a debug
//! build, and header-encrypted archives derive again on read
//! because the password is never retained), so the RAR sweeps
//! stride and spend their budget on structural offsets
//! instead. ZIP/7z fixtures are cheap enough to sweep every
//! offset with every pattern. The cycles=19 7z deflate/py7zr fixtures
//! (2^19 rounds per attempt) are deliberately not swept;
//! they stay covered by the baseline password tests. Mutation
//! patterns (`^= 0xFF`, `= 0`, `^= 1`) are chosen so a mutated
//! KDF-count byte can never land in the expensive-but-allowed
//! range (RAR5 12 -> 243/0/13, 7z cycles 3/5 -> direct-mode
//! or refused): hostile counts above the caps are pinned
//! separately in the targeted tests, where they must be
//! refused before any hashing. The caps themselves (7z
//! NumCyclesPower <= 24, RAR5 kdf_count <= 24) match what
//! 7-Zip/WinRAR readers accept; a hostile header can still
//! force one bounded 2^24 derivation, which is not exercised
//! here for obvious runtime reasons.

use super::*;
use crabby_core::zipcrypto::test_fixtures::{
    build_winzip_aes_zip, build_zip, AesFixtureEntry, FixtureEntry,
};

fn hex_fixture(hex: &str) -> Vec<u8> {
    let hex: String = hex.chars().filter(|c| !c.is_whitespace()).collect();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

struct Fixture {
    label: &'static str,
    file_name: &'static str,
    bytes: Vec<u8>,
    password: &'static [u8],
    /// Entry 0's plaintext in the intact fixture.
    expected: Vec<u8>,
    /// Substring the intact fixture's wrong-password error
    /// must carry (the wrong-vs-corrupt distinction each
    /// format can actually make).
    wrong_msg: &'static str,
    /// 1 = every length/offset; RAR4 strides (see module docs).
    trunc_stride: usize,
    mut_stride: usize,
    /// Mutation patterns to apply (1..=3); RAR4 spends its
    /// KDF budget on structural offsets, not patterns.
    mut_patterns: usize,
    /// Whether some single-byte mutations (timestamps, names,
    /// padding) still read the exact plaintext. False for
    /// RAR4 encrypted headers: header CRCs authenticate
    /// essentially every byte, so mutations never read.
    expect_some_reads: bool,
}

fn fixtures() -> Vec<Fixture> {
    let zip_secret = b"zipcrypto sweep secret contents. ".repeat(2);
    let mut deflated = FixtureEntry::encrypted("secret.txt", &zip_secret, b"sweep-pw");
    deflated.compress = true;
    let aes_secret = b"winzip aes sweep secret contents. ".repeat(2);
    let mut ae2 = AesFixtureEntry::new("secret.txt", &aes_secret, b"sweep-pw");
    ae2.strength = 1;
    ae2.actual_method = 0;
    ae2.salt = b"crabby8b";
    let ae1 = {
        let mut e = AesFixtureEntry::new("secret.txt", &aes_secret, b"sweep-pw");
        e.vendor_version = 1;
        e
    };
    let rar4_secret = b"RAR4 stored secret contents, AES-128 CBC.\n".repeat(3);
    vec![
        Fixture {
            label: "zipcrypto-stored",
            file_name: "secret.zip",
            bytes: build_zip(&[FixtureEntry::encrypted(
                "secret.txt",
                &zip_secret,
                b"sweep-pw",
            )]),
            password: b"sweep-pw",
            expected: zip_secret.clone(),
            wrong_msg: "wrong password",
            trunc_stride: 1,
            mut_stride: 1,
            mut_patterns: 3,
            expect_some_reads: true,
        },
        Fixture {
            label: "zipcrypto-deflated",
            file_name: "secret.zip",
            bytes: build_zip(&[deflated]),
            password: b"sweep-pw",
            expected: zip_secret,
            wrong_msg: "wrong password",
            trunc_stride: 1,
            mut_stride: 1,
            mut_patterns: 3,
            expect_some_reads: true,
        },
        Fixture {
            label: "winzip-aes-ae2-aes128-stored",
            file_name: "secret.zip",
            bytes: build_winzip_aes_zip(&[ae2]),
            password: b"sweep-pw",
            expected: aes_secret.clone(),
            wrong_msg: "wrong password",
            trunc_stride: 1,
            mut_stride: 1,
            mut_patterns: 3,
            expect_some_reads: true,
        },
        Fixture {
            label: "winzip-aes-ae1-aes256-deflated",
            file_name: "secret.zip",
            bytes: build_winzip_aes_zip(&[ae1]),
            password: b"sweep-pw",
            expected: aes_secret,
            wrong_msg: "wrong password",
            trunc_stride: 1,
            mut_stride: 1,
            mut_patterns: 3,
            expect_some_reads: true,
        },
        Fixture {
            label: "7z-aes-lzma",
            file_name: "aes.7z",
            bytes: hex_fixture(include_str!("../../core/src/sevenzip_fixture_aes_lzma.hex")),
            password: b"lzma-secret",
            expected: b"LZMA then AES-256: the usual 7-Zip chain. ".repeat(20),
            wrong_msg: "wrong password or corrupt",
            trunc_stride: 1,
            mut_stride: 1,
            mut_patterns: 3,
            expect_some_reads: true,
        },
        Fixture {
            label: "7z-aes-encrypted-header",
            file_name: "hdr.7z",
            bytes: hex_fixture(include_str!(
                "../../core/src/sevenzip_fixture_aes_header.hex"
            )),
            password: b"header-pw",
            expected: b"header-encrypted secret file contents\n".repeat(4),
            wrong_msg: "wrong password or corrupt",
            trunc_stride: 1,
            mut_stride: 1,
            mut_patterns: 3,
            expect_some_reads: true,
        },
        Fixture {
            label: "rar5-aes-entry",
            file_name: "secret.rar",
            bytes: hex_fixture(include_str!("../../core/src/rar5_fixture_entry_crypt.hex")),
            password: "p\u{e4}ssw\u{f6}rd-rar5".as_bytes(),
            expected: b"stored secret contents, RAR5 AES-256!\n".repeat(3),
            wrong_msg: "wrong password",
            trunc_stride: 4,
            mut_stride: 4,
            mut_patterns: 2,
            expect_some_reads: true,
        },
        Fixture {
            label: "rar5-aes-encrypted-headers",
            file_name: "hdr.rar",
            bytes: hex_fixture(include_str!("../../core/src/rar5_fixture_header_crypt.hex")),
            password: "p\u{e4}ssw\u{f6}rd-rar5".as_bytes(),
            expected: b"header-encrypted archive payload 0123456789".to_vec(),
            wrong_msg: "wrong password",
            trunc_stride: 4,
            mut_stride: 4,
            mut_patterns: 2,
            expect_some_reads: true,
        },
        Fixture {
            label: "rar4-aes-entry",
            file_name: "secret.rar",
            bytes: hex_fixture(include_str!("../../core/src/rar4_fixture_entry_crypt.hex")),
            password: "p\u{e4}ssw\u{f6}rd-\u{1f511}".as_bytes(),
            expected: rar4_secret.clone(),
            wrong_msg: "wrong password or corrupt",
            trunc_stride: 16,
            mut_stride: 16,
            mut_patterns: 1,
            expect_some_reads: true,
        },
        Fixture {
            label: "rar4-aes-encrypted-headers",
            file_name: "hidden.rar",
            bytes: hex_fixture(include_str!("../../core/src/rar4_fixture_header_crypt.hex")),
            password: "p\u{e4}ssw\u{f6}rd-\u{1f511}".as_bytes(),
            expected: rar4_secret,
            wrong_msg: "wrong password or corrupt",
            trunc_stride: 32,
            mut_stride: 32,
            mut_patterns: 1,
            expect_some_reads: false,
        },
    ]
}

enum Outcome {
    /// Open or read refused with a typed error.
    Refused(String),
    /// Entry 0 read back; `crc_declared` is whether the
    /// (possibly mutated) listing still declares a CRC-32.
    Read { bytes: Vec<u8>, crc_declared: bool },
    /// Listing shape no longer has a bounded regular entry 0
    /// to read (mutated size/count/kind); counted so a sweep
    /// cannot silently become vacuous.
    Skipped,
}

/// One open+read attempt through the app model. Declared
/// sizes gate the read so a mutated size field cannot make
/// the sweep itself allocate or derive unboundedly (the
/// model's own extraction budget is the second line).
fn attempt(fx: &Fixture, bytes: Vec<u8>, password: Option<&[u8]>) -> Outcome {
    let doc = match ArchiveDoc::open_bytes_with_password(fx.file_name.into(), bytes, password) {
        Ok(doc) => doc,
        Err(e) => return Outcome::Refused(e.to_string()),
    };
    assert!(
        doc.entries.len() <= MAX_LISTED_ENTRIES,
        "{}: entry cap",
        fx.label
    );
    let Some(entry) = doc.entries.first() else {
        return Outcome::Skipped;
    };
    if entry.is_dir || entry.is_link || entry.special.is_some() || entry.size > 1024 * 1024 {
        return Outcome::Skipped;
    }
    let crc_declared = entry.crc32.is_some();
    match doc.read_entry_with_password(0, password) {
        Ok(bytes) => Outcome::Read {
            bytes,
            crc_declared,
        },
        Err(e) => Outcome::Refused(e.to_string()),
    }
}

/// The core invariant for a correct-password attempt on
/// truncated/mutated bytes.
fn check(fx: &Fixture, what: &str, outcome: Outcome, counts: &mut Counts) {
    match outcome {
        Outcome::Refused(msg) => {
            counts.refused += 1;
            assert!(!msg.is_empty(), "{} {what}: empty error", fx.label);
        }
        Outcome::Read {
            bytes,
            crc_declared,
        } => {
            counts.read += 1;
            if bytes != fx.expected {
                counts.wrong_plaintext += 1;
                assert!(
                    !crc_declared,
                    "{} {what}: wrong plaintext returned as success \
                     while a CRC-32 was still declared",
                    fx.label
                );
            }
        }
        Outcome::Skipped => counts.skipped += 1,
    }
}

#[derive(Default)]
struct Counts {
    refused: usize,
    read: usize,
    skipped: usize,
    wrong_plaintext: usize,
}

#[test]
fn password_fixtures_baseline_wrong_and_missing_password() {
    for fx in fixtures() {
        // Correct password reads entry 0 exactly.
        match attempt(&fx, fx.bytes.clone(), Some(fx.password)) {
            Outcome::Read { bytes, .. } => {
                assert_eq!(bytes, fx.expected, "{} baseline", fx.label)
            }
            Outcome::Refused(msg) => panic!("{} baseline refused: {msg}", fx.label),
            Outcome::Skipped => panic!("{} baseline skipped", fx.label),
        }
        // Wrong password: refused, with the distinction this
        // format can honestly make, never garbage success.
        match attempt(&fx, fx.bytes.clone(), Some(b"wrong-password-sweep")) {
            Outcome::Refused(msg) => assert!(
                msg.contains(fx.wrong_msg),
                "{} wrong-password message {msg:?} lacks {:?}",
                fx.label,
                fx.wrong_msg
            ),
            Outcome::Read { .. } => panic!("{} wrong password succeeded", fx.label),
            Outcome::Skipped => panic!("{} wrong password skipped", fx.label),
        }
        // No password: refused as password-required (at open
        // for encrypted headers, at read otherwise).
        match attempt(&fx, fx.bytes.clone(), None) {
            Outcome::Refused(msg) => assert!(
                msg.contains("password required"),
                "{} no-password message {msg:?}",
                fx.label
            ),
            Outcome::Read { .. } => panic!("{} no password succeeded", fx.label),
            Outcome::Skipped => panic!("{} no password skipped", fx.label),
        }
    }
}

#[test]
fn password_truncation_sweep_never_wrong_plaintext() {
    for fx in fixtures() {
        let mut counts = Counts::default();
        let mut len = 0;
        while len < fx.bytes.len() {
            let outcome = attempt(&fx, fx.bytes[..len].to_vec(), Some(fx.password));
            check(&fx, &format!("truncated to {len}"), outcome, &mut counts);
            len += fx.trunc_stride;
        }
        // The sweep must actually reach the password path, not
        // just fail every open: intact-length reads happen in
        // the baseline test, and near-complete truncations of
        // the streaming formats (RAR) still decrypt entry 0.
        eprintln!(
            "{} truncation: refused={} read={} skipped={} wrong={}",
            fx.label, counts.refused, counts.read, counts.skipped, counts.wrong_plaintext
        );
        assert!(counts.refused > 0, "{} truncation vacuous", fx.label);
    }
}

#[test]
fn password_mutation_sweep_never_wrong_plaintext() {
    for fx in fixtures() {
        let mut counts = Counts::default();
        let mut pos = 0;
        while pos < fx.bytes.len() {
            // Patterns keep a mutated KDF-count byte out of the
            // expensive-but-allowed range (module docs).
            let patterns: [(&str, fn(&mut u8)); 3] = [
                ("xor-ff", |b: &mut u8| *b ^= 0xFF),
                ("zero", |b: &mut u8| *b = 0),
                ("xor-01", |b: &mut u8| *b ^= 0x01),
            ];
            for (name, mutate) in &patterns[..fx.mut_patterns] {
                let mut mutated = fx.bytes.clone();
                mutate(&mut mutated[pos]);
                if mutated == fx.bytes {
                    continue;
                }
                let outcome = attempt(&fx, mutated, Some(fx.password));
                check(
                    &fx,
                    &format!("mutated {name} at {pos}"),
                    outcome,
                    &mut counts,
                );
            }
            pos += fx.mut_stride;
        }
        eprintln!(
            "{} mutation: refused={} read={} skipped={} wrong={}",
            fx.label, counts.refused, counts.read, counts.skipped, counts.wrong_plaintext
        );
        // Non-vacuity: most mutations must reach a refusal,
        // and some (timestamps, names, padding) still read the
        // exact plaintext.
        assert!(
            counts.refused > fx.bytes.len() / fx.mut_stride / 2,
            "{} mutation sweep mostly skipped: {:?}",
            fx.label,
            (counts.refused, counts.read, counts.skipped)
        );
        if fx.expect_some_reads {
            assert!(counts.read > 0, "{} mutation never read", fx.label);
        }
    }
}

// ---------- Targeted structural mutations ----------
//
// The generic sweeps prove no-panic/no-wrong-plaintext; these
// pin the *distinctions* at the offsets that carry the
// password machinery (salt, IV, verification/check values,
// KDF parameters, authentication code), including which
// corruptions are reported as wrong-password, which as
// corrupt, and which KDF counts are refused before hashing.

fn fixture(label: &str) -> Fixture {
    fixtures()
        .into_iter()
        .find(|fx| fx.label == label)
        .unwrap_or_else(|| panic!("no fixture {label}"))
}

fn find(bytes: &[u8], needle: &[u8]) -> usize {
    bytes
        .windows(needle.len())
        .position(|w| w == needle)
        .unwrap_or_else(|| panic!("needle {needle:?} not found"))
}

fn find_all(bytes: &[u8], needle: &[u8]) -> Vec<usize> {
    bytes
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| *w == needle)
        .map(|(i, _)| i)
        .collect()
}

/// Attempt with the correct password must refuse with a
/// message containing `needle`.
fn refused(fx: &Fixture, bytes: Vec<u8>, needle: &str) {
    match attempt(fx, bytes, Some(fx.password)) {
        Outcome::Refused(msg) => assert!(
            msg.contains(needle),
            "{}: error {msg:?} lacks {needle:?}",
            fx.label
        ),
        Outcome::Read { bytes, .. } => {
            panic!(
                "{}: read {} bytes, expected refusal {needle:?}",
                fx.label,
                bytes.len()
            )
        }
        Outcome::Skipped => panic!("{}: skipped, expected refusal {needle:?}", fx.label),
    }
}

fn xor_at(fx: &Fixture, at: usize) -> Vec<u8> {
    let mut bytes = fx.bytes.clone();
    bytes[at] ^= 0xFF;
    bytes
}

fn set_at(fx: &Fixture, at: usize, value: u8) -> Vec<u8> {
    let mut bytes = fx.bytes.clone();
    bytes[at] = value;
    bytes
}

/// Structural mutations inside a CRC-authenticated header
/// (7z next header, RAR5/RAR4 file headers) would otherwise
/// fail at listing before ever reaching the password
/// machinery. A hostile archive written by a real tool
/// carries matching header CRCs, so recompute them after
/// mutating, the way that writer would.
fn fix_7z_header_crc(bytes: &mut [u8]) {
    let header_start = 32 + u64::from_le_bytes(bytes[12..20].try_into().unwrap()) as usize;
    let header_size = u64::from_le_bytes(bytes[20..28].try_into().unwrap()) as usize;
    let crc = crabby_core::archive::crc32(&bytes[header_start..header_start + header_size]);
    bytes[28..32].copy_from_slice(&crc.to_le_bytes());
    let start_crc = crabby_core::archive::crc32(&bytes[12..32]);
    bytes[8..12].copy_from_slice(&start_crc.to_le_bytes());
}

fn fix_rar5_header_crc(bytes: &mut [u8], header_start: usize, header_end: usize) {
    let crc = crabby_core::archive::crc32(&bytes[header_start + 4..header_end]);
    bytes[header_start..header_start + 4].copy_from_slice(&crc.to_le_bytes());
}

fn fix_rar4_header_crc(bytes: &mut [u8], header_start: usize, header_end: usize) {
    let crc = crabby_core::archive::crc32(&bytes[header_start + 2..header_end]) as u16;
    bytes[header_start..header_start + 2].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn zipcrypto_structural_mutations_pin_wrong_vs_corrupt() {
    let fx = fixture("zipcrypto-stored");
    // Local header (30) + name "secret.txt" (10): the 12-byte
    // encryption header starts at 40, its check byte is the
    // last of the twelve, ciphertext follows at 52.
    assert_eq!(&fx.bytes[30..40], b"secret.txt");
    // Check-byte corruption is indistinguishable from a wrong
    // password and must say exactly that.
    let msg = match attempt(&fx, xor_at(&fx, 51), Some(fx.password)) {
        Outcome::Refused(msg) => msg,
        _ => panic!("check-byte mutation must refuse"),
    };
    assert!(msg.contains("wrong password"), "{msg}");
    assert!(!msg.contains("or corrupt"), "{msg}");
    // Ciphertext corruption passes the check byte and fails
    // the CRC: wrong-password-or-corrupt.
    refused(&fx, xor_at(&fx, 52), "wrong password or corrupt");
    refused(&fx, xor_at(&fx, 60), "wrong password or corrupt");
    // Encryption-header pad bytes feed the keystream state,
    // so mutating one garbles everything after it and the
    // check byte/CRC refuse it as a password failure.
    refused(&fx, xor_at(&fx, 40), "wrong password");
    let central = find(&fx.bytes, b"PK\x01\x02");
    // Central CRC low byte: check byte (CRC top byte) still
    // passes, CRC-32 then fails.
    refused(&fx, xor_at(&fx, central + 16), "wrong password or corrupt");
    // Clearing the encryption flag in the central directory
    // must not turn ciphertext into plaintext: the plain
    // reader's size/CRC checks refuse it.
    let mut bytes = fx.bytes.clone();
    bytes[central + 8] &= !0x01;
    match attempt(&fx, bytes, Some(fx.password)) {
        Outcome::Refused(_) => {}
        Outcome::Read { bytes, .. } => {
            assert_eq!(bytes, fx.expected, "flag-clearing leaked ciphertext")
        }
        Outcome::Skipped => panic!("flag-clearing skipped"),
    }
    // Declared compressed size below the 12-byte encryption
    // header (truncated salt/header analogue for ZipCrypto).
    let mut bytes = fx.bytes.clone();
    bytes[central + 20..central + 24].copy_from_slice(&11u32.to_le_bytes());
    refused(&fx, bytes, "shorter than its 12-byte encryption header");
    // Declared size past the end of the archive.
    let mut bytes = fx.bytes.clone();
    bytes[central + 20..central + 24].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
    refused(&fx, bytes, "truncated");
}

#[test]
fn winzip_aes_structural_mutations_pin_wrong_vs_corrupt() {
    let fx = fixture("winzip-aes-ae2-aes128-stored");
    // Payload: salt(8) || password-verification(2) ||
    // ciphertext || authentication code(10).
    let salt = find(&fx.bytes, b"crabby8b");
    let central = find(&fx.bytes, b"PK\x01\x02");
    // Salt and verification-value corruption look exactly
    // like a wrong password (that is what the PV is for).
    refused(&fx, xor_at(&fx, salt), "wrong password");
    refused(&fx, xor_at(&fx, salt + 8), "wrong password");
    // Ciphertext and authentication-code corruption are
    // provably corruption, not a wrong password: the HMAC
    // says so, and the message must not blame the password.
    for at in [salt + 10, central - 1, central - 10] {
        let msg = match attempt(&fx, xor_at(&fx, at), Some(fx.password)) {
            Outcome::Refused(msg) => msg,
            _ => panic!("auth mutation at {at} must refuse"),
        };
        assert!(msg.contains("corrupt WinZip AES"), "{msg}");
        assert!(msg.contains("authentication code mismatch"), "{msg}");
        assert!(!msg.contains("wrong password"), "{msg}");
    }
    // AES extra fields (local + central): vendor version,
    // strength and actual method are structural KDF/shape
    // parameters; hostile values refuse by name.
    let extras = find_all(&fx.bytes, &[0x01, 0x99, 0x07, 0x00]);
    assert_eq!(extras.len(), 2, "local + central AES extras");
    // Extra body: vendor(2) "AE" strength(1) method(2).
    let strength = |extra: usize| extra + 4 + 4;
    let vendor = |extra: usize| extra + 4;
    let method = |extra: usize| extra + 4 + 5;
    // Local/central disagreement is refused, not guessed.
    refused(
        &fx,
        set_at(&fx, strength(extras[0]), 3),
        "extra fields disagree",
    );
    for value in [0u8, 4, 0xFF] {
        let mut bytes = fx.bytes.clone();
        for &extra in &extras {
            bytes[strength(extra)] = value;
        }
        refused(&fx, bytes, "unknown key strength");
    }
    let mut bytes = fx.bytes.clone();
    for &extra in &extras {
        bytes[vendor(extra)] = 3;
    }
    refused(&fx, bytes, "vendor version");
    let mut bytes = fx.bytes.clone();
    for &extra in &extras {
        bytes[method(extra)] = 9;
    }
    refused(&fx, bytes, "compression method");
    // AE-2 -> AE-1: the stored CRC is zero, so the AE-1 CRC
    // check now fails as corruption (HMAC still passes).
    let mut bytes = fx.bytes.clone();
    for &extra in &extras {
        bytes[vendor(extra)] = 1;
    }
    refused(&fx, bytes, "CRC-32 mismatch");
    // Declared payload shorter than salt+PV+auth overhead
    // (truncated salt/verification/authentication).
    let mut bytes = fx.bytes.clone();
    bytes[central + 20..central + 24].copy_from_slice(&19u32.to_le_bytes());
    refused(
        &fx,
        bytes,
        "shorter than its salt/verification/authentication overhead",
    );
}

#[test]
fn sevenzip_aes_structural_mutations_and_kdf_cap() {
    // LZMA+AES fixture: AES coder id at 126, props length at
    // 130, props at 131: [0x43, 0x0F] = IV present,
    // NumCyclesPower 3, no salt, 16-byte IV at 133..149.
    let fx = fixture("7z-aes-lzma");
    assert_eq!(&fx.bytes[126..130], &[0x06, 0xF1, 0x07, 0x01]);
    assert_eq!(&fx.bytes[131..133], &[0x43, 0x0F]);
    // IV and ciphertext corruption: 7z has no MAC or password
    // verifier, so wrong-password-or-corrupt is the honest
    // message (folder/file CRC catches the garbage).
    let mut bytes = xor_at(&fx, 133);
    fix_7z_header_crc(&mut bytes);
    refused(&fx, bytes, "wrong password or corrupt");
    refused(&fx, xor_at(&fx, 40), "wrong password or corrupt");
    // Hostile NumCyclesPower above the cap is refused before
    // any hashing (this test returning quickly is the point);
    // 0x3F direct mode and cycles=0 derive cheaply to a wrong
    // key and fail as wrong-password-or-corrupt.
    for cycles in [25u8, 40, 62] {
        let mut bytes = set_at(&fx, 131, 0x40 | cycles);
        fix_7z_header_crc(&mut bytes);
        refused(
            &fx,
            bytes,
            "NumCyclesPower above the supported maximum of 24",
        );
    }
    for props0 in [0x40 | 0x3F, 0x40] {
        let mut bytes = set_at(&fx, 131, props0);
        fix_7z_header_crc(&mut bytes);
        refused(&fx, bytes, "wrong password or corrupt");
    }
    // Salt/IV length byte inconsistent with the props length.
    for props1 in [0x00u8, 0xFF] {
        let mut bytes = set_at(&fx, 132, props1);
        fix_7z_header_crc(&mut bytes);
        refused(&fx, bytes, "wrong password or corrupt");
    }
    // Passwords are Unicode: non-UTF-8 bytes refuse by name
    // rather than hashing something the user did not type.
    match attempt(&fx, fx.bytes.clone(), Some(&[0xFF, 0xFE])) {
        Outcome::Refused(msg) => assert!(msg.contains("not valid UTF-8"), "{msg}"),
        _ => panic!("non-UTF-8 7z password must refuse"),
    }

    // Encrypted-header fixture: props at 331 are [0xC5, 0x7E]
    // = salt+IV present, NumCyclesPower 5, salt 8 bytes at
    // 333..341, IV 15 bytes at 341..356.
    let fx = fixture("7z-aes-encrypted-header");
    assert_eq!(&fx.bytes[331..333], &[0xC5, 0x7E]);
    for at in [333usize, 341] {
        let mut bytes = xor_at(&fx, at);
        fix_7z_header_crc(&mut bytes);
        refused(&fx, bytes, "wrong password or corrupt");
    }
    for cycles in [25u8, 62] {
        let mut bytes = set_at(&fx, 331, 0xC0 | cycles);
        fix_7z_header_crc(&mut bytes);
        refused(
            &fx,
            bytes,
            "NumCyclesPower above the supported maximum of 24",
        );
    }
    let mut bytes = set_at(&fx, 331, 0xC0 | 0x3F);
    fix_7z_header_crc(&mut bytes);
    refused(&fx, bytes, "wrong password or corrupt");
}

#[test]
fn rar5_aes_structural_mutations_and_kdf_cap() {
    // Entry fixture encryption record: kdf_count at 56 (12),
    // salt 57..73, IV 73..89, password check value 89..97
    // plus its 4-byte checksum 97..101, ciphertext at 101.
    let fx = fixture("rar5-aes-entry");
    assert_eq!(fx.bytes[56], 12);
    // Salt/IV/ciphertext corruption is caught by the check
    // value (salt) or the tweaked CRC (IV/ciphertext).
    let mut bytes = xor_at(&fx, 57);
    fix_rar5_header_crc(&mut bytes, 16, 101);
    refused(&fx, bytes, "wrong password");
    // IV/ciphertext corruption: the check value has already
    // proven the password, so the tweaked-CRC failure is
    // reported as the corruption it is, not blamed on the
    // password.
    let mut bytes = xor_at(&fx, 73);
    fix_rar5_header_crc(&mut bytes, 16, 101);
    refused(&fx, bytes, "crc mismatch");
    refused(&fx, xor_at(&fx, 101), "crc mismatch");
    // Check-value corruption breaks its own checksum: that is
    // provably corrupt data, reported distinctly from a wrong
    // password even though the derived value also mismatches.
    let mut bytes = xor_at(&fx, 89);
    fix_rar5_header_crc(&mut bytes, 16, 101);
    let msg = match attempt(&fx, bytes, Some(fx.password)) {
        Outcome::Refused(msg) => msg,
        _ => panic!("check-value mutation must refuse"),
    };
    assert!(msg.contains("check value is corrupt"), "{msg}");
    assert!(!msg.contains("wrong password"), "{msg}");
    // Checksum-byte corruption with the correct password: the
    // value itself matches, so the entry still reads (the
    // header CRC already covers the record).
    let mut bytes = xor_at(&fx, 97);
    fix_rar5_header_crc(&mut bytes, 16, 101);
    match attempt(&fx, bytes, Some(fx.password)) {
        Outcome::Read { bytes, .. } => assert_eq!(bytes, fx.expected),
        _ => panic!("checksum-only mutation must still read"),
    }
    // Hostile KDF counts above the cap: the entry lists as
    // undecryptable with the DoS-guard reason in its detail,
    // and reading refuses without deriving.
    for count in [25u8, 100, 0xFF] {
        let mut bytes = set_at(&fx, 56, count);
        fix_rar5_header_crc(&mut bytes, 16, 101);
        let doc =
            ArchiveDoc::open_bytes_with_password(fx.file_name.into(), bytes, Some(fx.password))
                .unwrap();
        assert!(!doc.entries[0].decryptable, "kdf {count} decryptable");
        assert!(
            doc.entries[0].detail.contains("implausible KDF count"),
            "kdf {count} detail {:?}",
            doc.entries[0].detail
        );
        assert!(doc.read_entry_with_password(0, Some(fx.password)).is_err());
    }
    // Encryption-record version and flags are structural:
    // unknown version lists undecryptable; clearing the
    // check-value flag shifts the record layout and must
    // refuse, never derive from misaligned salt/IV.
    let mut bytes = set_at(&fx, 54, 1);
    fix_rar5_header_crc(&mut bytes, 16, 101);
    let doc = ArchiveDoc::open_bytes_with_password(fx.file_name.into(), bytes, Some(fx.password))
        .unwrap();
    assert!(!doc.entries[0].decryptable);
    let mut bytes = set_at(&fx, 55, 0);
    fix_rar5_header_crc(&mut bytes, 16, 101);
    match attempt(&fx, bytes, Some(fx.password)) {
        Outcome::Refused(_) => {}
        Outcome::Read { bytes, .. } => assert_eq!(bytes, fx.expected),
        Outcome::Skipped => panic!("flags mutation skipped"),
    }

    // Header-encrypted fixture: archive encryption header
    // kdf_count at 17 (12), salt 18..34, check value 34..46.
    let fx = fixture("rar5-aes-encrypted-headers");
    assert_eq!(fx.bytes[17], 12);
    let mut bytes = xor_at(&fx, 18);
    fix_rar5_header_crc(&mut bytes, 8, 46);
    refused(&fx, bytes, "wrong password");
    let mut bytes = xor_at(&fx, 34);
    fix_rar5_header_crc(&mut bytes, 8, 46);
    let msg = match attempt(&fx, bytes, Some(fx.password)) {
        Outcome::Refused(msg) => msg,
        _ => panic!("header check-value mutation must refuse"),
    };
    assert!(msg.contains("check value is corrupt"), "{msg}");
    // Hostile header KDF counts refuse at open, before hashing.
    for count in [25u8, 0xFF] {
        let mut bytes = set_at(&fx, 17, count);
        fix_rar5_header_crc(&mut bytes, 8, 46);
        refused(&fx, bytes, "kdf count exceeds the supported threshold");
    }
}

#[test]
fn rar4_aes_structural_mutations() {
    // Entry fixture: first file header at 20, name at 52..62
    // ("secret.txt"), per-file salt 62..70, ciphertext at 70.
    // RAR4 has no KDF parameter (fixed 262144 rounds) and no
    // password check value, so salt/ciphertext corruption is
    // wrong-password-or-corrupt via the file CRC. Each attempt
    // pays the fixed KDF, so this list stays short.
    let fx = fixture("rar4-aes-entry");
    assert_eq!(&fx.bytes[52..62], b"secret.txt");
    let mut bytes = xor_at(&fx, 62);
    fix_rar4_header_crc(&mut bytes, 20, 70);
    refused(&fx, bytes, "wrong password or corrupt");
    refused(&fx, xor_at(&fx, 70), "wrong password or corrupt");
    refused(&fx, xor_at(&fx, 85), "wrong password or corrupt");
    // Clearing the salt flag (header flags at 23..25, LHD_SALT
    // 0x0400) while keeping the password flag: listed as
    // encrypted but undecryptable, password cannot help.
    let mut bytes = fx.bytes.clone();
    bytes[24] &= !0x04;
    // Header CRC covers the flags; a real archive with this
    // shape carries a matching CRC, so recompute it the way
    // the fixture builder would (CRC-32 low 16 bits over
    // header[2..50]).
    fix_rar4_header_crc(&mut bytes, 20, 70);
    let doc = ArchiveDoc::open_bytes_with_password(fx.file_name.into(), bytes, Some(fx.password))
        .unwrap();
    assert!(!doc.entries[0].decryptable);
    assert!(
        doc.entries[0].detail.contains("without a salt"),
        "detail {:?}",
        doc.entries[0].detail
    );

    // Header-encrypted fixture: main header at 7..20, then an
    // 8-byte salt at 20..28 before the first encrypted header.
    let fx = fixture("rar4-aes-encrypted-headers");
    refused(&fx, xor_at(&fx, 20), "wrong password or corrupt");
    refused(&fx, xor_at(&fx, 28), "wrong password or corrupt");
    // Truncated salt / first header block refuse by name
    // (before any KDF work for the salt case).
    match attempt(&fx, fx.bytes[..27].to_vec(), Some(fx.password)) {
        Outcome::Refused(msg) => {
            assert!(
                msg.contains("salt truncated") || msg.contains("header truncated"),
                "{msg}"
            )
        }
        _ => panic!("truncated header salt must refuse"),
    }
    // Non-UTF-8 password refuses by name (RAR4 hashes the
    // Unicode password as UTF-16LE).
    match attempt(&fx, fx.bytes.clone(), Some(&[0xFF, 0xFE])) {
        Outcome::Refused(msg) => assert!(msg.contains("not valid UTF-8"), "{msg}"),
        _ => panic!("non-UTF-8 RAR4 password must refuse"),
    }
}

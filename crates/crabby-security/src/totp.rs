//! HOTP (RFC 4226) and TOTP (RFC 6238) one-time codes.
//!
//! Algorithms: HMAC-SHA-1 (the otpauth default most services
//! issue; HMAC use is not affected by SHA-1 collision attacks),
//! HMAC-SHA-256 and HMAC-SHA-512. HMAC-SHA-256 is
//! `foundation::crypto::hmac_sha256` (RustCrypto `hmac` + `sha2`,
//! ADR 0002). HMAC-SHA-512 is the standard RFC 2104 construction
//! over `foundation::crypto::sha512` (the same audited `sha2`
//! crate), verified below against RFC 4231 test cases 1 and 2.
//! Dynamic truncation and counter encoding follow RFC 4226 §5.3;
//! the generator is verified against the RFC 6238 Appendix B
//! SHA-256 and SHA-512 test vectors (8 digits).
//!
//! Verification uses constant-time comparison, a configurable
//! ±window for clock drift, and a replay guard: a counter that
//! has already been accepted is never accepted again.

use foundation::crypto::{hmac_sha1, hmac_sha256, sha512};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TotpAlgorithm {
    Sha1,
    Sha256,
    Sha512,
}

impl TotpAlgorithm {
    pub fn label(self) -> &'static str {
        match self {
            TotpAlgorithm::Sha1 => "SHA-1",
            TotpAlgorithm::Sha256 => "SHA-256",
            TotpAlgorithm::Sha512 => "SHA-512",
        }
    }
    /// Name used in `otpauth://` URIs.
    pub fn otpauth_name(self) -> &'static str {
        match self {
            TotpAlgorithm::Sha1 => "SHA1",
            TotpAlgorithm::Sha256 => "SHA256",
            TotpAlgorithm::Sha512 => "SHA512",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TotpError {
    InvalidSecret(String),
    InvalidUri(String),
    UnsupportedAlgorithm(String),
    Validation(String),
}

impl std::fmt::Display for TotpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TotpError::InvalidSecret(m) => write!(f, "invalid TOTP secret: {m}"),
            TotpError::InvalidUri(m) => write!(f, "invalid otpauth URI: {m}"),
            TotpError::UnsupportedAlgorithm(m) => write!(f, "unsupported TOTP algorithm: {m}"),
            TotpError::Validation(m) => write!(f, "invalid TOTP parameters: {m}"),
        }
    }
}
impl std::error::Error for TotpError {}

pub type TotpResult<T> = Result<T, TotpError>;

/// HMAC-SHA-512 (RFC 2104) over the audited SHA-512. Block size
/// for SHA-512 is 128 bytes. Verified against RFC 4231 below.
pub fn hmac_sha512(key: &[u8], data: &[u8]) -> [u8; 64] {
    const BLOCK: usize = 128;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        key_block[..64].copy_from_slice(&sha512(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(BLOCK + data.len());
    inner.extend(key_block.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(data);
    let inner_hash = sha512(&inner);
    let mut outer = Vec::with_capacity(BLOCK + 64);
    outer.extend(key_block.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    let result = sha512(&outer);
    // Key-derived pads must not linger in freed heap.
    for buf in [&mut key_block[..], &mut inner[..], &mut outer[..]] {
        for b in buf.iter_mut() {
            // SAFETY: uniquely borrowed byte.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
    result
}

pub const MAX_SECRET_LEN: usize = 256;
pub const MAX_VERIFY_WINDOW: u64 = 10;
pub const MAX_URI_LEN: usize = 4096;

fn validate_digits(digits: u32) -> TotpResult<()> {
    if !(6..=8).contains(&digits) {
        return Err(TotpError::Validation(format!(
            "digits must be 6..=8, got {digits}"
        )));
    }
    Ok(())
}

/// HOTP (RFC 4226): HMAC over the 8-byte big-endian counter,
/// dynamic truncation, reduced modulo 10^digits.
pub fn hotp(
    secret: &[u8],
    counter: u64,
    digits: u32,
    algorithm: TotpAlgorithm,
) -> TotpResult<String> {
    validate_digits(digits)?;
    if secret.is_empty() || secret.len() > MAX_SECRET_LEN {
        return Err(TotpError::InvalidSecret(
            "secret length out of range".into(),
        ));
    }
    let counter_bytes = counter.to_be_bytes();
    // Dynamic truncation needs the last nibble + 4 bytes; both
    // digests are >= 32 bytes, so index math is identical.
    let truncated: u32 = match algorithm {
        TotpAlgorithm::Sha1 => {
            let mac = hmac_sha1(secret, &counter_bytes);
            truncate(&mac)
        }
        TotpAlgorithm::Sha256 => {
            let mac = hmac_sha256(secret, &counter_bytes);
            truncate(&mac)
        }
        TotpAlgorithm::Sha512 => {
            let mac = hmac_sha512(secret, &counter_bytes);
            truncate(&mac)
        }
    };
    let modulus = 10u32.pow(digits);
    Ok(format!(
        "{:0width$}",
        truncated % modulus,
        width = digits as usize
    ))
}

fn truncate(mac: &[u8]) -> u32 {
    let offset = (mac[mac.len() - 1] & 0x0f) as usize;
    ((mac[offset] as u32 & 0x7f) << 24)
        | ((mac[offset + 1] as u32) << 16)
        | ((mac[offset + 2] as u32) << 8)
        | (mac[offset + 3] as u32)
}

/// Counter for a Unix time and period (RFC 6238 §4.2, T0 = 0).
pub fn counter_at(unix_secs: u64, period_secs: u64) -> u64 {
    unix_secs / period_secs.max(1)
}

/// TOTP code for a Unix time.
pub fn totp_at(
    secret: &[u8],
    unix_secs: u64,
    period_secs: u64,
    digits: u32,
    algorithm: TotpAlgorithm,
) -> TotpResult<String> {
    if period_secs == 0 || period_secs > 3600 {
        return Err(TotpError::Validation(format!(
            "period must be 1..=3600 seconds, got {period_secs}"
        )));
    }
    hotp(
        secret,
        counter_at(unix_secs, period_secs),
        digits,
        algorithm,
    )
}

/// Seconds until the current code rolls over (for UI countdowns).
pub fn seconds_remaining(unix_secs: u64, period_secs: u64) -> u64 {
    let period = period_secs.max(1);
    period - (unix_secs % period)
}

// ------------------------------------------------------------ base32 (RFC 4648)

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(5) {
        let mut buf = [0u8; 5];
        buf[..chunk.len()].copy_from_slice(chunk);
        let n = u64::from_be_bytes([0, 0, 0, buf[0], buf[1], buf[2], buf[3], buf[4]]);
        let chars = match chunk.len() {
            1 => 2,
            2 => 4,
            3 => 5,
            4 => 7,
            _ => 8,
        };
        for i in 0..8 {
            if i < chars {
                let idx = ((n >> (35 - 5 * i)) & 0x1f) as usize;
                out.push(BASE32_ALPHABET[idx] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Decode base32, accepting lowercase, embedded spaces/hyphens and
/// missing padding (the shapes services actually print). Invalid
/// characters and impossible lengths are errors, never guesses.
pub fn base32_decode(text: &str) -> TotpResult<Vec<u8>> {
    if text.len() > 1024 {
        return Err(TotpError::InvalidSecret("base32 secret too long".into()));
    }
    // Padding only as a canonical suffix: '=' in the middle (or
    // an all-padding string) must not silently decode.
    let trimmed = text.trim();
    let body = trimmed.trim_end_matches('=');
    if body.contains('=') || (!body.is_empty() && trimmed.len() - body.len() > 6) {
        return Err(TotpError::InvalidSecret(
            "base32 padding is not canonical".into(),
        ));
    }
    let cleaned: Vec<u8> = body
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'-' | b'\t'))
        .map(|b| b.to_ascii_uppercase())
        .collect();
    if cleaned.is_empty() {
        // Empty input decodes to empty (callers enforce minimum
        // secret length); all-padding input is malformed.
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        return Err(TotpError::InvalidSecret("base32 secret is empty".into()));
    }
    // Valid unpadded lengths mod 8: 0, 2, 4, 5, 7.
    match cleaned.len() % 8 {
        0 | 2 | 4 | 5 | 7 => {}
        other => {
            return Err(TotpError::InvalidSecret(format!(
                "base32 length mod 8 = {other} is impossible"
            )))
        }
    }
    let mut out = Vec::with_capacity(cleaned.len() * 5 / 8);
    for chunk in cleaned.chunks(8) {
        let mut acc: u64 = 0;
        for &c in chunk {
            let value = match c {
                b'A'..=b'Z' => c - b'A',
                b'2'..=b'7' => c - b'2' + 26,
                _ => return Err(TotpError::InvalidSecret("character is not base32".into())),
            };
            acc = (acc << 5) | value as u64;
        }
        let bits = chunk.len() * 5;
        let bytes = bits / 8;
        // Left-align the meaningful bits, then take whole bytes.
        acc <<= 40 - bits;
        for i in 0..bytes {
            out.push((acc >> (32 - 8 * i)) as u8);
        }
    }
    // Re-encoding must reproduce the input (modulo case/spacing):
    // catches non-canonical trailing bits that would let two
    // printed secrets decode to the same bytes.
    let canonical: Vec<u8> = base32_encode(&out).bytes().filter(|b| *b != b'=').collect();
    if canonical != cleaned {
        return Err(TotpError::InvalidSecret(
            "base32 encoding is not canonical".into(),
        ));
    }
    Ok(out)
}

// ------------------------------------------------------------ otpauth URI

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn percent_decode(text: &str) -> TotpResult<String> {
    percent_decode_plus(text, true)
}

fn percent_decode_plus(text: &str, plus_is_space: bool) -> TotpResult<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(TotpError::InvalidUri("truncated % escape".into()));
                }
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                    .map_err(|_| TotpError::InvalidUri("bad % escape".into()))?;
                let value = u8::from_str_radix(hex, 16)
                    .map_err(|_| TotpError::InvalidUri("bad % escape".into()))?;
                out.push(value);
                i += 3;
            }
            b'+' if plus_is_space => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| TotpError::InvalidUri("not valid UTF-8".into()))
}

fn parse_canonical_u64(value: &str) -> Option<u64> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}

/// One enrolled TOTP account. The secret is wiped on drop
/// (best-effort, same caveat as the vault) and never debugged.
pub struct TotpAccount {
    pub issuer: String,
    pub account: String,
    secret: Vec<u8>,
    pub algorithm: TotpAlgorithm,
    pub digits: u32,
    pub period_secs: u64,
    /// Highest counter ever accepted; replay guard.
    last_accepted_counter: Option<u64>,
}

impl std::fmt::Debug for TotpAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TotpAccount")
            .field("issuer", &self.issuer)
            .field("account", &self.account)
            .field("secret", &"<redacted>")
            .field("algorithm", &self.algorithm)
            .field("digits", &self.digits)
            .field("period_secs", &self.period_secs)
            .finish()
    }
}

impl Drop for TotpAccount {
    fn drop(&mut self) {
        for b in self.secret.iter_mut() {
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        for slot in self.secret.spare_capacity_mut() {
            unsafe { std::ptr::write_volatile(slot.as_mut_ptr(), 0) };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyOutcome {
    /// Code matched this counter (recorded for replay protection).
    Accepted {
        counter: u64,
    },
    /// Code matched an already-accepted counter: replay attempt.
    Replay {
        counter: u64,
    },
    Rejected,
}

impl TotpAccount {
    pub fn new(
        issuer: &str,
        account: &str,
        secret: Vec<u8>,
        algorithm: TotpAlgorithm,
        digits: u32,
        period_secs: u64,
    ) -> TotpResult<Self> {
        validate_digits(digits)?;
        for (what, value) in [("issuer", issuer), ("account", account)] {
            if value.len() > 256 || value.chars().any(|c| {
                c.is_control()
                    || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{feff}')
            }) {
                return Err(TotpError::Validation(format!(
                    "{what} is oversized or contains control/format characters"
                )));
            }
        }
        if account.trim().is_empty() {
            return Err(TotpError::Validation("account must not be empty".into()));
        }
        if secret.len() < 10 || secret.len() > MAX_SECRET_LEN {
            return Err(TotpError::InvalidSecret(
                "secret must be 80..=2048 bits; refusing weak/oversized enrollment".into(),
            ));
        }
        if period_secs == 0 || period_secs > 3600 {
            return Err(TotpError::Validation(
                "period must be 1..=3600 seconds".into(),
            ));
        }
        Ok(Self {
            issuer: issuer.to_string(),
            account: account.to_string(),
            secret,
            algorithm,
            digits,
            period_secs,
            last_accepted_counter: None,
        })
    }

    /// Parse an `otpauth://totp/...` URI (the QR-code payload
    /// shape). `algorithm=SHA1` (the otpauth default) is supported
    /// via HMAC-SHA-1; see the module docs.
    pub fn from_otpauth_uri(uri: &str) -> TotpResult<Self> {
        if uri.len() > MAX_URI_LEN || uri.contains('#') {
            return Err(TotpError::InvalidUri(
                "URI is oversized or carries a fragment".into(),
            ));
        }
        let rest = uri
            .strip_prefix("otpauth://totp/")
            .ok_or_else(|| TotpError::InvalidUri("must start with otpauth://totp/".into()))?;
        let (label, query) = match rest.split_once('?') {
            Some((label, query)) => (label, query),
            None => (rest, ""),
        };
        // Label is a path segment: '+' is a literal plus there,
        // not a space (that rule is for query values only).
        // Split issuer/account on the RAW ':' before decoding:
        // an encoded %3A is part of a name, not a separator an
        // attacker can use to forge the displayed issuer.
        if label.starts_with(':') {
            return Err(TotpError::InvalidUri("label issuer is empty".into()));
        }
        let (label_issuer, account) = match label.split_once(':') {
            Some((issuer, account)) => (
                Some(percent_decode_plus(issuer, false)?.trim().to_string()),
                percent_decode_plus(account, false)?.trim().to_string(),
            ),
            None => (None, percent_decode_plus(label, false)?.trim().to_string()),
        };
        let mut secret_b32: Option<String> = None;
        let mut seen_keys: Vec<&str> = Vec::new();
        let mut issuer: Option<String> = None;
        // Key URI Format default is SHA1 when `algorithm` is
        // absent; defaulting to SHA256 silently enrolls a
        // different code generator than the issuer intended.
        let mut algorithm = TotpAlgorithm::Sha1;
        let mut digits = 6u32;
        let mut period_secs = 30u64;
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            // Never echo the pair: a malformed secret parameter
            // would leak the secret into logs via this error.
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| TotpError::InvalidUri("bad parameter".into()))?;
            if seen_keys.contains(&key) {
                return Err(TotpError::InvalidUri("duplicate otpauth parameter".into()));
            }
            // Case variants of known keys must not be silently
            // ignored while defaults enroll instead.
            if ["secret", "issuer", "algorithm", "digits", "period"]
                .iter()
                .any(|k| k.eq_ignore_ascii_case(key) && *k != key)
            {
                return Err(TotpError::InvalidUri(
                    "otpauth parameter name has wrong case".into(),
                ));
            }
            seen_keys.push(key);
            let value = percent_decode(value)?;
            match key {
                "secret" => secret_b32 = Some(value),
                "issuer" => issuer = Some(value),
                "algorithm" => {
                    algorithm = match value.to_ascii_uppercase().as_str() {
                        "SHA256" => TotpAlgorithm::Sha256,
                        "SHA512" => TotpAlgorithm::Sha512,
                        "SHA1" => TotpAlgorithm::Sha1,
                        _ => {
                            return Err(TotpError::UnsupportedAlgorithm(
                                "not SHA1/SHA256/SHA512".into(),
                            ))
                        }
                    }
                }
                "digits" => {
                    digits = parse_canonical_u64(&value)
                        .and_then(|v| u32::try_from(v).ok())
                        .ok_or_else(|| TotpError::InvalidUri("digits is not a number".into()))?
                }
                "period" => {
                    period_secs = parse_canonical_u64(&value)
                        .ok_or_else(|| TotpError::InvalidUri("period is not a number".into()))?
                }
                // Unknown parameters (image, etc.) are ignored,
                // matching mainstream authenticator behavior.
                _ => {}
            }
        }
        // Label issuer and issuer parameter must agree when both
        // are present (Key URI Format): a mismatch is how a QR
        // code shows one service while enrolling another.
        if let (Some(label_iss), Some(param_iss)) = (&label_issuer, &issuer) {
            if !label_iss.is_empty() && label_iss != param_iss {
                return Err(TotpError::InvalidUri(
                    "label issuer and issuer parameter disagree".into(),
                ));
            }
        }
        let mut secret_b32 =
            secret_b32.ok_or_else(|| TotpError::InvalidUri("missing secret parameter".into()))?;
        let secret = base32_decode(&secret_b32);
        // Best-effort wipe of the printed-secret copy.
        unsafe {
            for b in secret_b32.as_bytes_mut() {
                std::ptr::write_volatile(b, 0);
            }
        }
        let secret = secret?;
        Self::new(
            issuer.as_deref().or(label_issuer.as_deref()).unwrap_or(""),
            &account,
            secret,
            algorithm,
            digits,
            period_secs,
        )
    }

    /// Serialize back to an `otpauth://` URI (for QR display /
    /// migration). Contains the secret: treat like a password.
    pub fn to_otpauth_uri(&self) -> String {
        let label = if self.issuer.is_empty() {
            percent_encode(&self.account)
        } else {
            format!(
                "{}:{}",
                percent_encode(&self.issuer),
                percent_encode(&self.account)
            )
        };
        format!(
            "otpauth://totp/{label}?secret={}&issuer={}&algorithm={}&digits={}&period={}",
            base32_encode(&self.secret).trim_end_matches('='),
            percent_encode(&self.issuer),
            self.algorithm.otpauth_name(),
            self.digits,
            self.period_secs,
        )
    }

    /// Base32 secret for vault storage. Sensitive: store only
    /// inside the encrypted vault.
    pub fn secret_base32(&self) -> String {
        base32_encode(&self.secret)
    }

    pub fn code_at(&self, unix_secs: u64) -> TotpResult<String> {
        totp_at(
            &self.secret,
            unix_secs,
            self.period_secs,
            self.digits,
            self.algorithm,
        )
    }

    /// Verify a user-entered code with ±`window` steps of clock
    /// drift tolerance. Constant-time comparison; a counter that
    /// was already accepted yields [`VerifyOutcome::Replay`] and
    /// is never accepted twice.
    pub fn verify(&mut self, code: &str, unix_secs: u64, window: u64) -> VerifyOutcome {
        if code.len() > 64 {
            return VerifyOutcome::Rejected;
        }
        if validate_digits(self.digits).is_err()
            || self.period_secs == 0
            || self.period_secs > 3600
            || !(10..=MAX_SECRET_LEN).contains(&self.secret.len())
        {
            return VerifyOutcome::Rejected;
        }
        // An unbounded window is a CPU denial of service and a
        // guessing oracle; clamp counters and total drift
        // (window * period) so a long period cannot make one
        // code valid for hours.
        let window = window
            .min(MAX_VERIFY_WINDOW)
            .min(300 / self.period_secs.max(1));
        let cleaned: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        if cleaned.len() != self.digits as usize || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
            return VerifyOutcome::Rejected;
        }
        let current = counter_at(unix_secs, self.period_secs);
        let start = current.saturating_sub(window);
        let end = current.saturating_add(window);
        let mut matched: Option<u64> = None;
        for counter in start..=end {
            if let Ok(expected) = hotp(&self.secret, counter, self.digits, self.algorithm) {
                if constant_time_eq(expected.as_bytes(), cleaned.as_bytes()) {
                    matched = Some(counter);
                }
            }
        }
        match matched {
            None => VerifyOutcome::Rejected,
            Some(counter) => {
                if self
                    .last_accepted_counter
                    .map_or(false, |last| counter <= last)
                {
                    VerifyOutcome::Replay { counter }
                } else {
                    self.last_accepted_counter = Some(counter);
                    VerifyOutcome::Accepted { counter }
                }
            }
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 Appendix B secrets.
    const SECRET_SHA256: &[u8] = b"12345678901234567890123456789012";
    const SECRET_SHA512: &[u8] =
        b"1234567890123456789012345678901234567890123456789012345678901234";

    #[test]
    fn rfc6238_appendix_b_vectors_sha256_and_sha512() {
        // (unix time, SHA-256 code, SHA-512 code), 8 digits,
        // period 30. Cross-checked against an independent
        // implementation during development.
        let vectors: [(u64, &str, &str); 6] = [
            (59, "46119246", "90693936"),
            (1_111_111_109, "68084774", "25091201"),
            (1_111_111_111, "67062674", "99943326"),
            (1_234_567_890, "91819424", "93441116"),
            (2_000_000_000, "90698825", "38618901"),
            (20_000_000_000, "77737706", "47863826"),
        ];
        for (time, sha256_code, sha512_code) in vectors {
            assert_eq!(
                totp_at(SECRET_SHA256, time, 30, 8, TotpAlgorithm::Sha256).unwrap(),
                sha256_code,
                "SHA-256 at {time}"
            );
            assert_eq!(
                totp_at(SECRET_SHA512, time, 30, 8, TotpAlgorithm::Sha512).unwrap(),
                sha512_code,
                "SHA-512 at {time}"
            );
        }
    }

    #[test]
    fn hmac_sha512_matches_rfc4231() {
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        // Test case 1: key = 0x0b * 20, data = "Hi There".
        assert_eq!(
            hex(&hmac_sha512(&[0x0b; 20], b"Hi There")),
            "87aa7cdea5ef619d4ff0b4241a1d6cb02379f4e2ce4ec2787ad0b30545e17cdedaa833b7d6b8a702038b274eaea3f4e4be9d914eeb61f1702e696c203a126854"
        );
        // Test case 2: key = "Jefe".
        assert_eq!(
            hex(&hmac_sha512(b"Jefe", b"what do ya want for nothing?")),
            "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"
        );
        // Key longer than the 128-byte block is hashed first.
        let long_key = [0xaa; 200];
        assert_eq!(hmac_sha512(&long_key, b"data").len(), 64);
    }

    #[test]
    fn hotp_counter_progression_and_digit_widths() {
        // HOTP with the RFC SHA-256 secret, 6 digits, counters
        // 0..2 (independently cross-checked).
        assert_eq!(
            hotp(SECRET_SHA256, 0, 6, TotpAlgorithm::Sha256).unwrap(),
            "920136"
        );
        assert_eq!(
            hotp(SECRET_SHA256, 1, 6, TotpAlgorithm::Sha256).unwrap(),
            "119246"
        );
        assert_eq!(
            hotp(SECRET_SHA256, 2, 6, TotpAlgorithm::Sha256).unwrap(),
            "882438"
        );
        assert_eq!(
            hotp(SECRET_SHA256, 1, 7, TotpAlgorithm::Sha256)
                .unwrap()
                .len(),
            7
        );
        assert!(hotp(SECRET_SHA256, 1, 5, TotpAlgorithm::Sha256).is_err());
        assert!(hotp(b"", 1, 6, TotpAlgorithm::Sha256).is_err());
        assert_eq!(seconds_remaining(59, 30), 1);
        assert_eq!(seconds_remaining(60, 30), 30);
    }

    #[test]
    fn base32_round_trip_and_lenient_decode() {
        assert_eq!(
            base32_encode(b"12345678901234567890"),
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
        );
        assert_eq!(
            base32_decode("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ").unwrap(),
            b"12345678901234567890"
        );
        // Lowercase, spaces, missing padding.
        assert_eq!(base32_decode("gezd gnbv-gy3t qojq").unwrap(), b"1234567890");
        for len in 0..40usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base32_decode(&base32_encode(&data)).unwrap(), data);
        }
        assert!(base32_decode("GEZDGNB!").is_err());
        assert!(base32_decode("A").is_err(), "impossible length");
    }

    #[test]
    fn otpauth_uri_round_trip_and_sha1_support() {
        let uri = "otpauth://totp/Example%20Bank:roshan%40example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA&issuer=Example%20Bank&algorithm=SHA256&digits=8&period=30";
        let account = TotpAccount::from_otpauth_uri(uri).unwrap();
        assert_eq!(account.issuer, "Example Bank");
        assert_eq!(account.account, "roshan@example.com");
        assert_eq!(account.digits, 8);
        assert_eq!(account.code_at(59).unwrap(), "46119246");
        let reparsed = TotpAccount::from_otpauth_uri(&account.to_otpauth_uri()).unwrap();
        assert_eq!(reparsed.code_at(59).unwrap(), "46119246");
        // SHA1 (the otpauth default) computes the RFC 6238
        // Appendix B value: secret "12345678901234567890",
        // t=59, 8 digits -> 94287082.
        let sha1_uri =
            "otpauth://totp/Issuer:acct?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&algorithm=SHA1&digits=8";
        let sha1 = TotpAccount::from_otpauth_uri(sha1_uri).unwrap();
        assert_eq!(sha1.code_at(59).unwrap(), "94287082");
        assert_eq!(
            totp_at(
                b"12345678901234567890",
                1111111109,
                30,
                8,
                TotpAlgorithm::Sha1
            )
            .unwrap(),
            "07081804"
        );
        assert!(matches!(
            TotpAccount::from_otpauth_uri(
                "otpauth://totp/I:a?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&algorithm=MD5"
            ),
            Err(TotpError::UnsupportedAlgorithm(_))
        ));
        assert!(TotpAccount::from_otpauth_uri("https://example.com").is_err());
        assert!(TotpAccount::from_otpauth_uri("otpauth://totp/x?issuer=Y").is_err());
        // Weak secrets are refused at enrollment.
        assert!(TotpAccount::new("I", "a", vec![1, 2, 3], TotpAlgorithm::Sha256, 6, 30).is_err());
    }

    #[test]
    fn hostile_uri_and_base32_rejected_without_leaking_secret() {
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        for uri in [
            format!("otpauth://totp/I:a?secret={secret}&secret={secret}"),
            format!("otpauth://totp/Evil:a?secret={secret}&issuer=Good"),
            format!("otpauth://totp/I:a?secret={secret}#fragment"),
            format!("otpauth://totp/I:a?secret={secret}&digits=06"),
            format!("otpauth://totp/I:a?secret={secret}&digits=+6"),
            format!("otpauth://totp/:a?secret={secret}"),
            format!("otpauth://totp/I:?secret={secret}"),
            "otpauth://totp/I:a?".to_string() + &"x".repeat(MAX_URI_LEN),
        ] {
            assert!(TotpAccount::from_otpauth_uri(&uri).is_err(), "{uri}");
        }
        // A malformed secret parameter must not echo the secret.
        let err = TotpAccount::from_otpauth_uri(&format!("otpauth://totp/I:a?secret{secret}"))
            .unwrap_err()
            .to_string();
        assert!(!err.contains(secret), "{err}");
        // '+' in the label is literal, in the query it is a space.
        let acct = TotpAccount::from_otpauth_uri(&format!(
            "otpauth://totp/I:a+b?secret={secret}&issuer=I"
        ))
        .unwrap();
        assert_eq!(acct.account, "a+b");
        for bad in [
            "GE==ZDGN",
            "========",
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJ 1",
            "MY======",
        ] {
            // Last one is canonical "f"; check separately below.
            if bad != "MY======" {
                assert!(base32_decode(bad).is_err(), "{bad}");
            }
        }
        assert_eq!(base32_decode("MY======").unwrap(), b"f");
        assert!(
            base32_decode("MZ======").is_err(),
            "non-canonical trailing bits"
        );
        // Unbounded verify window is clamped, not a hang.
        let mut account = TotpAccount::new(
            "I",
            "a",
            SECRET_SHA256.to_vec(),
            TotpAlgorithm::Sha256,
            8,
            30,
        )
        .unwrap();
        assert_eq!(
            account.verify("46119246", 59, u64::MAX),
            VerifyOutcome::Accepted { counter: 1 }
        );
        assert_eq!(
            account.verify(&"1".repeat(10_000), 59, 1),
            VerifyOutcome::Rejected
        );
    }

    #[test]
    fn otpauth_absent_algorithm_defaults_to_sha1() {
        // Key URI Format: algorithm defaults to SHA1.
        let acct = TotpAccount::from_otpauth_uri(
            "otpauth://totp/Issuer:acct?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8",
        )
        .unwrap();
        assert_eq!(acct.algorithm, TotpAlgorithm::Sha1);
        assert_eq!(acct.code_at(59).unwrap(), "94287082");
        // Encoded colon in account name is not an issuer separator.
        let acct = TotpAccount::from_otpauth_uri(
            "otpauth://totp/Evil%3Aacct?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ",
        )
        .unwrap();
        assert_eq!(acct.issuer, "");
        assert_eq!(acct.account, "Evil:acct");
    }

    #[test]
    fn verify_window_replay_and_rejection() {
        let mut account = TotpAccount::new(
            "Example Bank",
            "roshan",
            SECRET_SHA256.to_vec(),
            TotpAlgorithm::Sha256,
            8,
            30,
        )
        .unwrap();
        // t=59 is counter 1; code from RFC vector.
        assert_eq!(
            account.verify("46119246", 59, 1),
            VerifyOutcome::Accepted { counter: 1 }
        );
        // Same code again: replay, even inside the window.
        assert_eq!(
            account.verify("46119246", 61, 1),
            VerifyOutcome::Replay { counter: 1 }
        );
        // Wrong code and malformed input are plain rejections.
        assert_eq!(account.verify("00000000", 61, 1), VerifyOutcome::Rejected);
        assert_eq!(account.verify("4611", 61, 1), VerifyOutcome::Rejected);
        assert_eq!(account.verify("abcdefgh", 61, 1), VerifyOutcome::Rejected);
        // Next period's code verifies; grouped input is accepted.
        let next = account.code_at(90).unwrap();
        let grouped = format!("{} {}", &next[..4], &next[4..]);
        assert_eq!(
            account.verify(&grouped, 90, 1),
            VerifyOutcome::Accepted { counter: 3 }
        );
        // Debug output never contains the secret.
        assert!(!format!("{account:?}").contains("1234567890"));
    }
}

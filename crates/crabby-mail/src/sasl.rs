//! SASL mechanism building blocks for real mail servers
//! (Leap-19): OAUTHBEARER (RFC 7628), CRAM-MD5 (RFC 2195),
//! PLAIN (RFC 4616), and the mechanism-selection planner the
//! IMAP/SMTP clients in [`crate::protocol`] negotiate with.
//!
//! Why these exist: XOAUTH2 is a Google/Microsoft dialect;
//! standards-track servers (Dovecot, Cyrus, Stalwart) offer
//! OAUTHBEARER instead, and a long tail of submission/IMAP
//! servers offer *only* CRAM-MD5 for passwords (or disable
//! LOGIN entirely with `LOGINDISABLED` while still offering
//! `AUTH=PLAIN`/`AUTH=CRAM-MD5`). Before this module those
//! servers were simply unreachable.
//!
//! MD5 note: MD5 is broken as a general-purpose hash and is
//! used here *only* because CRAM-MD5 mandates HMAC-MD5
//! (RFC 2195); it never protects stored data or signatures.
//! The implementation is own code (pure Rust, no dependency),
//! verified against the RFC 1321 test suite below. CRAM-MD5
//! is still only ever spoken on an encrypted transport (the
//! protocol layer enforces that for every mechanism), and
//! PLAIN is preferred when both are offered because CRAM-MD5
//! requires the server to hold a plaintext-equivalent secret.

use crate::{base64_decode, base64_encode};

/// A SASL mechanism this client can speak.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaslMechanism {
    Plain,
    Login,
    CramMd5,
    XOAuth2,
    OAuthBearer,
}

impl SaslMechanism {
    pub fn name(self) -> &'static str {
        match self {
            SaslMechanism::Plain => "PLAIN",
            SaslMechanism::Login => "LOGIN",
            SaslMechanism::CramMd5 => "CRAM-MD5",
            SaslMechanism::XOAuth2 => "XOAUTH2",
            SaslMechanism::OAuthBearer => "OAUTHBEARER",
        }
    }
    pub fn from_name(name: &str) -> Option<SaslMechanism> {
        match name.to_ascii_uppercase().as_str() {
            "PLAIN" => Some(SaslMechanism::Plain),
            "LOGIN" => Some(SaslMechanism::Login),
            "CRAM-MD5" => Some(SaslMechanism::CramMd5),
            "XOAUTH2" => Some(SaslMechanism::XOAuth2),
            "OAUTHBEARER" => Some(SaslMechanism::OAuthBearer),
            _ => None,
        }
    }
    /// True when the credential is an OAuth2 access token
    /// rather than a password.
    pub fn is_token(self) -> bool {
        matches!(self, SaslMechanism::XOAuth2 | SaslMechanism::OAuthBearer)
    }
}

/// Pick the mechanism for an OAuth2 access token from what the
/// server advertised. OAUTHBEARER (the standard) wins over
/// XOAUTH2 (the dialect) when both are offered; when the
/// advertisement is unknown/empty the caller keeps its
/// historical default (XOAUTH2) rather than guessing, so this
/// returns `None` and the caller decides.
pub fn choose_token_mechanism(advertised: &[String]) -> Option<SaslMechanism> {
    let has = |m: SaslMechanism| {
        advertised
            .iter()
            .any(|a| SaslMechanism::from_name(a) == Some(m))
    };
    if has(SaslMechanism::OAuthBearer) {
        Some(SaslMechanism::OAuthBearer)
    } else if has(SaslMechanism::XOAuth2) {
        Some(SaslMechanism::XOAuth2)
    } else {
        None
    }
}

/// Pick the mechanism for a password from what the server
/// advertised: PLAIN first (server can store a salted hash),
/// then CRAM-MD5 (challenge-response, but plaintext-equivalent
/// server storage), then LOGIN. `None` when none of the three
/// is advertised.
pub fn choose_password_mechanism(advertised: &[String]) -> Option<SaslMechanism> {
    let has = |m: SaslMechanism| {
        advertised
            .iter()
            .any(|a| SaslMechanism::from_name(a) == Some(m))
    };
    [
        SaslMechanism::Plain,
        SaslMechanism::CramMd5,
        SaslMechanism::Login,
    ]
    .into_iter()
    .find(|m| has(*m))
}

/// Mechanisms named by IMAP `AUTH=<mech>` capabilities
/// (RFC 3501 section 6.2.2; some servers also list a bare
/// mechanism name, accepted here for robustness).
pub fn imap_advertised_mechanisms(capabilities: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for cap in capabilities {
        let upper = cap.to_ascii_uppercase();
        if let Some(mech) = upper.strip_prefix("AUTH=") {
            if !mech.is_empty() {
                out.push(mech.to_string());
            }
        } else if SaslMechanism::from_name(&upper).is_some()
            && matches!(upper.as_str(), "XOAUTH2" | "OAUTHBEARER")
        {
            // Bare token-mechanism names seen in the wild
            // (Gmail lists AUTH=XOAUTH2 properly; a few
            // servers list XOAUTH2 bare). Bare PLAIN/LOGIN
            // would be ambiguous with other capabilities, so
            // only the unambiguous token names are accepted.
            out.push(upper);
        }
    }
    out
}

/// RFC 4616 PLAIN initial response, base64:
/// `authzid NUL authcid NUL passwd` with an empty authzid.
pub fn plain_initial_response(username: &str, password: &str) -> String {
    base64_encode(format!("\0{username}\0{password}").as_bytes())
}

/// GS2 header username escaping (RFC 5801 section 5.1):
/// `=` becomes `=3D`, `,` becomes `=2C`.
fn gs2_escape(username: &str) -> String {
    username.replace('=', "=3D").replace(',', "=2C")
}

/// RFC 7628 OAUTHBEARER initial response, base64:
/// `n,a=<user>,^Ahost=<host>^Aport=<port>^Aauth=Bearer <token>^A^A`
/// (`^A` is 0x01). Host/port are optional key-value pairs;
/// servers that validate the token's audience use them, so
/// callers that know the endpoint should pass them.
pub fn oauthbearer_initial_response(
    username: &str,
    access_token: &str,
    host: Option<&str>,
    port: Option<u16>,
) -> String {
    let mut raw = format!("n,a={},\x01", gs2_escape(username));
    if let Some(host) = host.filter(|h| !h.is_empty()) {
        raw.push_str(&format!("host={host}\x01"));
    }
    if let Some(port) = port {
        raw.push_str(&format!("port={port}\x01"));
    }
    raw.push_str(&format!("auth=Bearer {access_token}\x01\x01"));
    base64_encode(raw.as_bytes())
}

/// The `status` field of an OAUTHBEARER/XOAUTH2 JSON error
/// challenge (RFC 7628 section 3.2.3), e.g. `invalid_token`.
/// Only the status string is surfaced; the rest of the
/// challenge (which can echo request details) is dropped.
pub fn oauth_error_status(challenge_b64: &str) -> Option<String> {
    let decoded = base64_decode(challenge_b64.trim())?;
    let text = String::from_utf8_lossy(&decoded);
    let key = "\"status\"";
    let start = text.find(key)? + key.len();
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    let status = &rest[..end];
    if status.is_empty()
        || status.len() > 64
        || !status
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return None;
    }
    Some(status.to_string())
}

/// RFC 2195 CRAM-MD5 response (not base64; the protocol
/// layer base64-encodes it for the wire):
/// `<username> <hex(HMAC-MD5(password, challenge))>`.
pub fn cram_md5_response(username: &str, password: &str, challenge: &[u8]) -> String {
    format!(
        "{username} {}",
        hex(&hmac_md5(password.as_bytes(), challenge))
    )
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// HMAC-MD5 (RFC 2104 construction over the MD5 below).
pub fn hmac_md5(key: &[u8], message: &[u8]) -> [u8; 16] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..16].copy_from_slice(&md5(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + message.len());
    inner.extend(block.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(message);
    let inner_hash = md5(&inner);
    let mut outer = Vec::with_capacity(64 + 16);
    outer.extend(block.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    md5(&outer)
}

/// MD5 (RFC 1321). Protocol-mandated use only (CRAM-MD5);
/// see the module docs. Not for signatures or storage.
pub fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, //
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, //
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, //
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(tmp.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_rfc1321_test_suite() {
        // RFC 1321 Appendix A.5.
        let cases: &[(&str, &str)] = &[
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(&hex(&md5(input.as_bytes())), want, "md5({input:?})");
        }
        // Padding boundary lengths around the 56-byte edge.
        for len in [54usize, 55, 56, 57, 63, 64, 65, 119, 120] {
            let data = vec![b'x'; len];
            assert_eq!(md5(&data), md5(&data.clone()), "deterministic at {len}");
        }
    }

    #[test]
    fn cram_md5_rfc2195_example() {
        // RFC 2195 section 2 worked example.
        let response = cram_md5_response(
            "tim",
            "tanstaaftanstaaf",
            b"<1896.697170952@postoffice.reston.mci.net>",
        );
        assert_eq!(response, "tim b913a602c7eda7a495b4e6e7334d3890");
    }

    #[test]
    fn hmac_md5_rfc2202_vectors() {
        // RFC 2202 cases 1, 2, and 6 (key longer than block).
        assert_eq!(
            hex(&hmac_md5(&[0x0b; 16], b"Hi There")),
            "9294727a3638bb1c13f48ef8158bfc9d"
        );
        assert_eq!(
            hex(&hmac_md5(b"Jefe", b"what do ya want for nothing?")),
            "750c783e6ab0b503eaa86e310a5db738"
        );
        assert_eq!(
            hex(&hmac_md5(
                &[0xaa; 80],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "6b1ab7fe4bd7bf8f0b62e6ce61b9d0cd"
        );
    }

    #[test]
    fn oauthbearer_rfc7628_shape_and_escaping() {
        let initial = oauthbearer_initial_response(
            "user@example.com",
            "vF9dft4qmTc2Nvb3RlckBhbHRhdmlzdGEuY29t",
            Some("server.example.com"),
            Some(143),
        );
        let decoded = String::from_utf8(base64_decode(&initial).unwrap()).unwrap();
        assert_eq!(
            decoded,
            "n,a=user@example.com,\x01host=server.example.com\x01port=143\x01\
             auth=Bearer vF9dft4qmTc2Nvb3RlckBhbHRhdmlzdGEuY29t\x01\x01"
        );
        // GS2 escaping: = and , in the username cannot break
        // out of the a= field.
        let escaped = oauthbearer_initial_response("a=b,c", "tok", None, None);
        let decoded = String::from_utf8(base64_decode(&escaped).unwrap()).unwrap();
        assert_eq!(decoded, "n,a=a=3Db=2Cc,\x01auth=Bearer tok\x01\x01");
    }

    #[test]
    fn plain_initial_response_shape() {
        let decoded =
            String::from_utf8(base64_decode(&plain_initial_response("ada", "pw")).unwrap())
                .unwrap();
        assert_eq!(decoded, "\0ada\0pw");
    }

    #[test]
    fn oauth_error_status_extraction_is_narrow() {
        let challenge =
            base64_encode(br#"{"status":"invalid_token","schemes":"bearer","scope":"mail"}"#);
        assert_eq!(
            oauth_error_status(&challenge).as_deref(),
            Some("invalid_token")
        );
        assert_eq!(oauth_error_status("not base64!!"), None);
        assert_eq!(
            oauth_error_status(&base64_encode(b"{\"status\":\"x y z\"}")),
            None,
            "status with spaces is not a status token"
        );
        assert_eq!(oauth_error_status(&base64_encode(b"{}")), None);
    }

    #[test]
    fn mechanism_selection_preferences() {
        let both = vec!["XOAUTH2".to_string(), "OAUTHBEARER".to_string()];
        assert_eq!(
            choose_token_mechanism(&both),
            Some(SaslMechanism::OAuthBearer),
            "standard mechanism wins over the dialect"
        );
        assert_eq!(
            choose_token_mechanism(&["XOAUTH2".into()]),
            Some(SaslMechanism::XOAuth2)
        );
        assert_eq!(choose_token_mechanism(&["PLAIN".into()]), None);
        assert_eq!(choose_token_mechanism(&[]), None);

        assert_eq!(
            choose_password_mechanism(&["LOGIN".into(), "CRAM-MD5".into(), "PLAIN".into()]),
            Some(SaslMechanism::Plain)
        );
        assert_eq!(
            choose_password_mechanism(&["LOGIN".into(), "CRAM-MD5".into()]),
            Some(SaslMechanism::CramMd5),
            "CRAM-MD5-only servers are reachable"
        );
        assert_eq!(
            choose_password_mechanism(&["LOGIN".into()]),
            Some(SaslMechanism::Login)
        );
        assert_eq!(choose_password_mechanism(&["GSSAPI".into()]), None);
    }

    #[test]
    fn imap_capability_mechanism_extraction() {
        let caps: Vec<String> = [
            "IMAP4rev1",
            "AUTH=PLAIN",
            "AUTH=CRAM-MD5",
            "LOGINDISABLED",
            "SASL-IR",
            "XOAUTH2",
            "LOGIN",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            imap_advertised_mechanisms(&caps),
            vec!["PLAIN", "CRAM-MD5", "XOAUTH2"],
            "AUTH= forms plus bare XOAUTH2; bare LOGIN is not a mechanism advertisement"
        );
    }
}

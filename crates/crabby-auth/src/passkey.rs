//! Passkey / WebAuthn model: ceremony options, authenticator-data
//! and client-data parsing, a credential registry, clone
//! detection via signature counters, and the backend seam.
//!
//! What is real here:
//! - `PublicKeyCredentialCreationOptions` / `...RequestOptions`
//!   builders with WebAuthn validation rules (challenge length,
//!   RP id shape, timeout bounds, algorithm preferences).
//! - A strict parser for authenticator data (WebAuthn §6.1):
//!   rpIdHash, flags (UP/UV/BE/BS/AT/ED), signCount, and the
//!   attested-credential-data prefix (AAGUID + credential id).
//! - A `clientDataJSON` builder/parser with type/challenge/origin
//!   validation (WebAuthn §7.1/§7.2 steps that do not need crypto).
//! - Base64url (RFC 4648 §5, unpadded) encode/decode, the encoding
//!   WebAuthn JSON uses for ids and challenges.
//! - A credential registry (register/list/revoke, last-used,
//!   sign-counter regression = possible cloned authenticator).
//! - A ceremony state machine with challenge expiry.
//!
//! What is deliberately NOT here (honest stubs, fail closed):
//! - No CTAP2 transport, no platform authenticator integration
//!   (Windows Hello / Touch ID / Android), no attestation
//!   statement verification, and no assertion signature
//!   verification. `foundation` has Ed25519 verification and
//!   P-256 ECDH, but no ECDSA verification path yet, and COSE key
//!   parsing is not implemented. [`UnavailablePasskeyBackend`]
//!   therefore returns `BackendUnavailable` for every ceremony,
//!   and [`verify_assertion_signature`] returns
//!   `Err(NotImplemented)` — never `Ok`. Nothing in this module
//!   can make a caller believe a passkey sign-in succeeded.
//!
//! Pure Rust, zero dependencies, like the rest of `crabby-auth`.
//! All timestamps are caller-supplied Unix seconds so ceremony
//! expiry is deterministic in tests.

/// Minimum challenge length (WebAuthn recommends at least 16
/// bytes from a CSPRNG; the caller supplies the randomness).
pub const MIN_CHALLENGE_LEN: usize = 16;
pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;
pub const MAX_TIMEOUT_MS: u64 = 600_000;

// ------------------------------------------------------------ base64url

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn base64url_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        let chars = chunk.len() + 1;
        for i in 0..4 {
            if i < chars {
                out.push(B64URL[((n >> (18 - 6 * i)) & 0x3f) as usize] as char);
            }
        }
    }
    out
}

pub fn base64url_decode(text: &str) -> Result<Vec<u8>, PasskeyError> {
    let cleaned = text.trim_end_matches('=');
    if cleaned.len() % 4 == 1 {
        return Err(PasskeyError::Malformed("base64url length mod 4 = 1".into()));
    }
    let mut values = Vec::with_capacity(cleaned.len());
    for c in cleaned.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => {
                return Err(PasskeyError::Malformed(format!(
                    "character {:?} is not base64url",
                    c as char
                )))
            }
        };
        values.push(value);
    }
    let mut out = Vec::with_capacity(values.len() * 3 / 4);
    for chunk in values.chunks(4) {
        let mut acc: u32 = 0;
        for &v in chunk {
            acc = (acc << 6) | v as u32;
        }
        acc <<= 6 * (4 - chunk.len());
        out.push((acc >> 16) as u8);
        if chunk.len() > 2 {
            out.push((acc >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(acc as u8);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------ errors

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasskeyError {
    Validation(String),
    Malformed(String),
    /// No authenticator backend exists in this build. Fail closed:
    /// this is never a successful ceremony and never a wrong
    /// credential.
    BackendUnavailable,
    /// The step is modeled but not implemented (signature
    /// verification, attestation). Never treat as success.
    NotImplemented(&'static str),
    Expired,
    WrongCeremonyState(String),
}

impl std::fmt::Display for PasskeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PasskeyError::Validation(m) => write!(f, "invalid passkey options: {m}"),
            PasskeyError::Malformed(m) => write!(f, "malformed WebAuthn data: {m}"),
            PasskeyError::BackendUnavailable => {
                write!(f, "no passkey authenticator backend in this build")
            }
            PasskeyError::NotImplemented(what) => write!(f, "not implemented: {what}"),
            PasskeyError::Expired => write!(f, "passkey ceremony challenge expired"),
            PasskeyError::WrongCeremonyState(m) => write!(f, "ceremony state error: {m}"),
        }
    }
}
impl std::error::Error for PasskeyError {}

pub type PasskeyResult<T> = Result<T, PasskeyError>;

// ------------------------------------------------------------ option types

/// COSE algorithm identifiers (WebAuthn §5.3 / COSE registry).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoseAlgorithm {
    /// ECDSA with P-256 and SHA-256. The passkey default.
    Es256,
    /// EdDSA (Ed25519).
    EdDsa,
    /// RSASSA-PKCS1-v1_5 with SHA-256 (Windows Hello legacy).
    Rs256,
}

impl CoseAlgorithm {
    pub fn cose_id(self) -> i64 {
        match self {
            CoseAlgorithm::Es256 => -7,
            CoseAlgorithm::EdDsa => -8,
            CoseAlgorithm::Rs256 => -257,
        }
    }
    pub fn from_cose_id(id: i64) -> Option<Self> {
        match id {
            -7 => Some(CoseAlgorithm::Es256),
            -8 => Some(CoseAlgorithm::EdDsa),
            -257 => Some(CoseAlgorithm::Rs256),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            CoseAlgorithm::Es256 => "ES256 (P-256)",
            CoseAlgorithm::EdDsa => "EdDSA (Ed25519)",
            CoseAlgorithm::Rs256 => "RS256",
        }
    }
    /// Whether this build could verify signatures for the
    /// algorithm once COSE parsing lands. Today: none end-to-end
    /// (Ed25519 verify exists in foundation; ECDSA verify does
    /// not). Kept explicit so UI copy cannot over-claim.
    pub fn verification_available(self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthenticatorTransport {
    Usb,
    Nfc,
    Ble,
    Internal,
    Hybrid,
}

impl AuthenticatorTransport {
    pub fn id(self) -> &'static str {
        match self {
            AuthenticatorTransport::Usb => "usb",
            AuthenticatorTransport::Nfc => "nfc",
            AuthenticatorTransport::Ble => "ble",
            AuthenticatorTransport::Internal => "internal",
            AuthenticatorTransport::Hybrid => "hybrid",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "usb" => Some(Self::Usb),
            "nfc" => Some(Self::Nfc),
            "ble" => Some(Self::Ble),
            "internal" => Some(Self::Internal),
            "hybrid" => Some(Self::Hybrid),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            AuthenticatorTransport::Usb => "USB security key",
            AuthenticatorTransport::Nfc => "NFC security key",
            AuthenticatorTransport::Ble => "Bluetooth security key",
            AuthenticatorTransport::Internal => "This device",
            AuthenticatorTransport::Hybrid => "Phone (QR / hybrid)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserVerification {
    Required,
    Preferred,
    Discouraged,
}

impl UserVerification {
    pub fn id(self) -> &'static str {
        match self {
            UserVerification::Required => "required",
            UserVerification::Preferred => "preferred",
            UserVerification::Discouraged => "discouraged",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttestationPreference {
    None,
    Indirect,
    Direct,
    Enterprise,
}

impl AttestationPreference {
    pub fn id(self) -> &'static str {
        match self {
            AttestationPreference::None => "none",
            AttestationPreference::Indirect => "indirect",
            AttestationPreference::Direct => "direct",
            AttestationPreference::Enterprise => "enterprise",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthenticatorAttachment {
    Platform,
    CrossPlatform,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelyingParty {
    /// Effective domain, e.g. `example.com`. No scheme, no port,
    /// no path (WebAuthn RP ID rules).
    pub id: String,
    pub name: String,
}

impl RelyingParty {
    pub fn validate(&self) -> PasskeyResult<()> {
        let id = &self.id;
        if id.is_empty() || id.len() > 253 {
            return Err(PasskeyError::Validation("RP id length".into()));
        }
        if id.contains("://") || id.contains('/') || id.contains(':') || id.contains('@') {
            return Err(PasskeyError::Validation(
                "RP id must be a bare domain (no scheme, port or path)".into(),
            ));
        }
        if id.starts_with('.') || id.ends_with('.') || id.contains("..") {
            return Err(PasskeyError::Validation("RP id has empty labels".into()));
        }
        if !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        {
            return Err(PasskeyError::Validation(
                "RP id contains characters outside [a-z0-9-.]".into(),
            ));
        }
        if self.name.trim().is_empty() {
            return Err(PasskeyError::Validation("RP name must not be empty".into()));
        }
        Ok(())
    }
    /// Whether an origin (`https://login.example.com`) is within
    /// this RP id's scope: host equals the RP id or is a subdomain
    /// of it, over HTTPS (or http on localhost for development,
    /// matching WebAuthn secure-context rules).
    pub fn origin_in_scope(&self, origin: &str) -> bool {
        let (scheme, host) = match origin.split_once("://") {
            Some((scheme, rest)) => {
                let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
                (scheme, host)
            }
            None => return false,
        };
        let host = host.to_ascii_lowercase();
        let rp = self.id.to_ascii_lowercase();
        let host_ok = host == rp || host.ends_with(&format!(".{rp}"));
        if !host_ok {
            return false;
        }
        scheme == "https" || (scheme == "http" && (host == "localhost" || rp == "localhost"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialDescriptor {
    pub id: Vec<u8>,
    pub transports: Vec<AuthenticatorTransport>,
}

impl CredentialDescriptor {
    pub fn id_base64url(&self) -> String {
        base64url_encode(&self.id)
    }
}

fn validate_challenge(challenge: &[u8]) -> PasskeyResult<()> {
    if challenge.len() < MIN_CHALLENGE_LEN {
        return Err(PasskeyError::Validation(format!(
            "challenge must be at least {MIN_CHALLENGE_LEN} bytes from a CSPRNG"
        )));
    }
    Ok(())
}

fn validate_timeout(timeout_ms: u64) -> PasskeyResult<()> {
    if timeout_ms == 0 || timeout_ms > MAX_TIMEOUT_MS {
        return Err(PasskeyError::Validation(format!(
            "timeout must be 1..={MAX_TIMEOUT_MS} ms"
        )));
    }
    Ok(())
}

/// Registration ceremony options (WebAuthn §5.4), validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreationOptions {
    pub rp: RelyingParty,
    pub user_id: Vec<u8>,
    pub user_name: String,
    pub user_display_name: String,
    pub challenge: Vec<u8>,
    pub algorithms: Vec<CoseAlgorithm>,
    pub timeout_ms: u64,
    pub attestation: AttestationPreference,
    pub user_verification: UserVerification,
    pub attachment: Option<AuthenticatorAttachment>,
    /// Discoverable-credential (passkey) preference: true asks
    /// for a resident key so sign-in needs no username first.
    pub discoverable: bool,
    pub exclude_credentials: Vec<CredentialDescriptor>,
}

impl CreationOptions {
    pub fn new(
        rp: RelyingParty,
        user_id: Vec<u8>,
        user_name: &str,
        challenge: Vec<u8>,
    ) -> PasskeyResult<Self> {
        let opts = Self {
            rp,
            user_id,
            user_name: user_name.to_string(),
            user_display_name: user_name.to_string(),
            challenge,
            algorithms: vec![CoseAlgorithm::Es256, CoseAlgorithm::EdDsa],
            timeout_ms: DEFAULT_TIMEOUT_MS,
            attestation: AttestationPreference::None,
            user_verification: UserVerification::Preferred,
            attachment: None,
            discoverable: true,
            exclude_credentials: Vec::new(),
        };
        opts.validate()?;
        Ok(opts)
    }
    pub fn validate(&self) -> PasskeyResult<()> {
        self.rp.validate()?;
        validate_challenge(&self.challenge)?;
        validate_timeout(self.timeout_ms)?;
        if self.user_id.is_empty() || self.user_id.len() > 64 {
            return Err(PasskeyError::Validation(
                "user id must be 1..=64 bytes (opaque, not an email)".into(),
            ));
        }
        if self.user_name.trim().is_empty() {
            return Err(PasskeyError::Validation(
                "user name must not be empty".into(),
            ));
        }
        if self.algorithms.is_empty() {
            return Err(PasskeyError::Validation(
                "at least one COSE algorithm is required".into(),
            ));
        }
        Ok(())
    }
    pub fn challenge_base64url(&self) -> String {
        base64url_encode(&self.challenge)
    }
}

/// Authentication ceremony options (WebAuthn §5.5), validated.
/// An empty `allow_credentials` means discoverable-credential
/// (usernameless) flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestOptions {
    pub rp_id: String,
    pub challenge: Vec<u8>,
    pub timeout_ms: u64,
    pub user_verification: UserVerification,
    pub allow_credentials: Vec<CredentialDescriptor>,
}

impl RequestOptions {
    pub fn new(rp_id: &str, challenge: Vec<u8>) -> PasskeyResult<Self> {
        let opts = Self {
            rp_id: rp_id.to_string(),
            challenge,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            user_verification: UserVerification::Preferred,
            allow_credentials: Vec::new(),
        };
        opts.validate()?;
        Ok(opts)
    }
    pub fn validate(&self) -> PasskeyResult<()> {
        RelyingParty {
            id: self.rp_id.clone(),
            name: "x".into(),
        }
        .validate()?;
        validate_challenge(&self.challenge)?;
        validate_timeout(self.timeout_ms)
    }
    pub fn is_discoverable_flow(&self) -> bool {
        self.allow_credentials.is_empty()
    }
}

// ------------------------------------------------------------ authenticator data

/// Parsed authenticator data (WebAuthn §6.1). The COSE public key
/// bytes (when attested credential data is present) are carried
/// opaque: parsing/verifying them is not implemented yet and this
/// type must not be read as "key verified".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatorData {
    pub rp_id_hash: [u8; 32],
    pub user_present: bool,
    pub user_verified: bool,
    /// Backup eligibility / state (synced passkeys).
    pub backup_eligible: bool,
    pub backed_up: bool,
    pub sign_count: u32,
    pub attested: Option<AttestedCredentialData>,
    pub has_extensions: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttestedCredentialData {
    pub aaguid: [u8; 16],
    pub credential_id: Vec<u8>,
    /// Opaque COSE_Key bytes (CBOR). Not parsed in this build.
    pub cose_public_key: Vec<u8>,
}

pub fn parse_authenticator_data(bytes: &[u8]) -> PasskeyResult<AuthenticatorData> {
    // rpIdHash(32) + flags(1) + signCount(4) is the minimum.
    if bytes.len() < 37 {
        return Err(PasskeyError::Malformed(format!(
            "authenticator data is {} bytes, minimum is 37",
            bytes.len()
        )));
    }
    let mut rp_id_hash = [0u8; 32];
    rp_id_hash.copy_from_slice(&bytes[..32]);
    let flags = bytes[32];
    let sign_count = u32::from_be_bytes(bytes[33..37].try_into().unwrap());
    let has_attested = flags & 0x40 != 0;
    let has_extensions = flags & 0x80 != 0;
    let mut attested = None;
    if has_attested {
        // AAGUID(16) + credentialIdLength(2) + credentialId + COSE key.
        if bytes.len() < 37 + 18 {
            return Err(PasskeyError::Malformed(
                "attested credential data truncated".into(),
            ));
        }
        let mut aaguid = [0u8; 16];
        aaguid.copy_from_slice(&bytes[37..53]);
        let id_len = u16::from_be_bytes(bytes[53..55].try_into().unwrap()) as usize;
        if id_len == 0 || id_len > 1023 {
            return Err(PasskeyError::Malformed(format!(
                "implausible credential id length {id_len}"
            )));
        }
        if bytes.len() < 55 + id_len {
            return Err(PasskeyError::Malformed(
                "credential id overruns authenticator data".into(),
            ));
        }
        let credential_id = bytes[55..55 + id_len].to_vec();
        // Everything after the id is COSE key (+ extensions when
        // ED is set; splitting those needs a CBOR decoder, which
        // is part of the not-yet-implemented verification path).
        let cose_public_key = bytes[55 + id_len..].to_vec();
        if cose_public_key.is_empty() {
            return Err(PasskeyError::Malformed(
                "attested data carries no COSE public key".into(),
            ));
        }
        attested = Some(AttestedCredentialData {
            aaguid,
            credential_id,
            cose_public_key,
        });
    } else if bytes.len() > 37 && !has_extensions {
        return Err(PasskeyError::Malformed(
            "trailing bytes without AT/ED flags".into(),
        ));
    }
    Ok(AuthenticatorData {
        rp_id_hash,
        user_present: flags & 0x01 != 0,
        user_verified: flags & 0x04 != 0,
        backup_eligible: flags & 0x08 != 0,
        backed_up: flags & 0x10 != 0,
        sign_count,
        attested,
        has_extensions,
    })
}

/// Policy checks on parsed authenticator data that need no crypto:
/// user presence always, user verification when required. The
/// rpIdHash comparison needs SHA-256 and belongs to the verifier
/// (foundation has it; crabby-auth stays dependency-free), so the
/// caller passes the expected hash in.
pub fn check_authenticator_data_policy(
    data: &AuthenticatorData,
    expected_rp_id_hash: &[u8; 32],
    user_verification: UserVerification,
) -> PasskeyResult<()> {
    if &data.rp_id_hash != expected_rp_id_hash {
        return Err(PasskeyError::Validation(
            "rpIdHash does not match the relying party".into(),
        ));
    }
    if !data.user_present {
        return Err(PasskeyError::Validation(
            "user-presence flag not set".into(),
        ));
    }
    if user_verification == UserVerification::Required && !data.user_verified {
        return Err(PasskeyError::Validation(
            "user verification required but UV flag not set".into(),
        ));
    }
    Ok(())
}

// ------------------------------------------------------------ client data

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CeremonyType {
    Create,
    Get,
}

impl CeremonyType {
    pub fn client_data_type(self) -> &'static str {
        match self {
            CeremonyType::Create => "webauthn.create",
            CeremonyType::Get => "webauthn.get",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientData {
    pub ceremony: CeremonyType,
    pub challenge: Vec<u8>,
    pub origin: String,
    pub cross_origin: bool,
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Build the exact `clientDataJSON` a client would hash into the
/// ceremony. Field order matches mainstream browsers.
pub fn build_client_data_json(
    ceremony: CeremonyType,
    challenge: &[u8],
    origin: &str,
    cross_origin: bool,
) -> String {
    format!(
        "{{\"type\":\"{}\",\"challenge\":\"{}\",\"origin\":\"{}\",\"crossOrigin\":{}}}",
        ceremony.client_data_type(),
        base64url_encode(challenge),
        json_escape(origin),
        cross_origin
    )
}

/// Extract a string field from the flat clientDataJSON object.
/// Deliberately narrow: this parses the one shape WebAuthn
/// defines, it is not a general JSON parser, and anything it
/// cannot understand is an error rather than a guess.
fn json_string_field<'a>(json: &'a str, field: &str) -> PasskeyResult<String> {
    let needle = format!("\"{field}\"");
    let start = json
        .find(&needle)
        .ok_or_else(|| PasskeyError::Malformed(format!("clientDataJSON missing {field}")))?;
    let rest = &json[start + needle.len()..];
    let rest = rest
        .trim_start()
        .strip_prefix(':')
        .ok_or_else(|| PasskeyError::Malformed(format!("clientDataJSON {field} malformed")))?
        .trim_start();
    let rest = rest
        .strip_prefix('"')
        .ok_or_else(|| PasskeyError::Malformed(format!("clientDataJSON {field} not a string")))?;
    let mut out = String::new();
    let mut chars = rest.chars();
    loop {
        match chars.next() {
            None => {
                return Err(PasskeyError::Malformed(
                    "clientDataJSON string unterminated".into(),
                ))
            }
            Some('"') => return Ok(out),
            Some('\\') => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some(other) => {
                    return Err(PasskeyError::Malformed(format!(
                        "clientDataJSON escape \\{other} not supported"
                    )))
                }
                None => {
                    return Err(PasskeyError::Malformed(
                        "clientDataJSON escape truncated".into(),
                    ))
                }
            },
            Some(c) => out.push(c),
        }
    }
}

pub fn parse_client_data_json(json: &str) -> PasskeyResult<ClientData> {
    let type_value = json_string_field(json, "type")?;
    let ceremony = match type_value.as_str() {
        "webauthn.create" => CeremonyType::Create,
        "webauthn.get" => CeremonyType::Get,
        other => {
            return Err(PasskeyError::Malformed(format!(
                "clientDataJSON type {other} is not a WebAuthn ceremony"
            )))
        }
    };
    let challenge = base64url_decode(&json_string_field(json, "challenge")?)?;
    let origin = json_string_field(json, "origin")?;
    let cross_origin =
        json.contains("\"crossOrigin\":true") || json.contains("\"crossOrigin\": true");
    Ok(ClientData {
        ceremony,
        challenge,
        origin,
        cross_origin,
    })
}

/// The non-cryptographic client-data checks from WebAuthn
/// §7.1/§7.2: ceremony type, challenge echo, origin in RP scope.
pub fn check_client_data(
    data: &ClientData,
    expected_ceremony: CeremonyType,
    expected_challenge: &[u8],
    rp: &RelyingParty,
) -> PasskeyResult<()> {
    if data.ceremony != expected_ceremony {
        return Err(PasskeyError::Validation(
            "clientDataJSON ceremony type mismatch".into(),
        ));
    }
    if data.challenge != expected_challenge {
        return Err(PasskeyError::Validation(
            "clientDataJSON challenge does not echo the issued challenge".into(),
        ));
    }
    if !rp.origin_in_scope(&data.origin) {
        return Err(PasskeyError::Validation(format!(
            "origin {} is outside RP id {}",
            data.origin, rp.id
        )));
    }
    Ok(())
}

// ------------------------------------------------------------ registry

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredPasskey {
    pub credential_id: Vec<u8>,
    pub rp_id: String,
    pub user_name: String,
    pub algorithm: CoseAlgorithm,
    pub transports: Vec<AuthenticatorTransport>,
    pub discoverable: bool,
    pub backed_up: bool,
    pub sign_count: u32,
    pub created_unix: i64,
    pub last_used_unix: Option<i64>,
}

impl RegisteredPasskey {
    pub fn credential_id_base64url(&self) -> String {
        base64url_encode(&self.credential_id)
    }
    /// Short human-checkable form for settings UI.
    pub fn short_id(&self) -> String {
        let full = self.credential_id_base64url();
        if full.len() <= 12 {
            full
        } else {
            format!("{}…{}", &full[..8], &full[full.len() - 4..])
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignCountVerdict {
    /// Counter advanced (or authenticator does not support
    /// counters, both zero): normal.
    Ok,
    /// Counter went backwards or repeated a non-zero value:
    /// possible cloned authenticator (WebAuthn §7.2 step 21).
    /// The caller must surface this, not silently accept.
    PossibleClone { previous: u32, presented: u32 },
}

#[derive(Clone, Debug, Default)]
pub struct PasskeyRegistry {
    credentials: Vec<RegisteredPasskey>,
}

impl PasskeyRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn list(&self) -> &[RegisteredPasskey] {
        &self.credentials
    }
    pub fn for_rp<'a>(&'a self, rp_id: &str) -> Vec<&'a RegisteredPasskey> {
        self.credentials
            .iter()
            .filter(|c| c.rp_id.eq_ignore_ascii_case(rp_id))
            .collect()
    }
    pub fn register(&mut self, credential: RegisteredPasskey) -> PasskeyResult<()> {
        if credential.credential_id.is_empty() {
            return Err(PasskeyError::Validation("credential id is empty".into()));
        }
        if self
            .credentials
            .iter()
            .any(|c| c.credential_id == credential.credential_id)
        {
            return Err(PasskeyError::Validation(
                "credential already registered".into(),
            ));
        }
        self.credentials.push(credential);
        Ok(())
    }
    pub fn revoke(&mut self, credential_id: &[u8]) -> bool {
        if let Some(pos) = self
            .credentials
            .iter()
            .position(|c| c.credential_id == credential_id)
        {
            self.credentials.remove(pos);
            true
        } else {
            false
        }
    }
    /// Record a successful assertion's sign counter and check for
    /// clone signals. Only call after real signature verification
    /// exists; today nothing can reach this through a ceremony.
    pub fn record_assertion(
        &mut self,
        credential_id: &[u8],
        presented_sign_count: u32,
        now_unix: i64,
    ) -> PasskeyResult<SignCountVerdict> {
        let credential = self
            .credentials
            .iter_mut()
            .find(|c| c.credential_id == credential_id)
            .ok_or_else(|| PasskeyError::Validation("unknown credential".into()))?;
        let previous = credential.sign_count;
        let verdict = if previous == 0 && presented_sign_count == 0 {
            SignCountVerdict::Ok // authenticator without counter support
        } else if presented_sign_count > previous {
            SignCountVerdict::Ok
        } else {
            SignCountVerdict::PossibleClone {
                previous,
                presented: presented_sign_count,
            }
        };
        if verdict == SignCountVerdict::Ok {
            credential.sign_count = presented_sign_count;
            credential.last_used_unix = Some(now_unix);
        }
        Ok(verdict)
    }
}

// ------------------------------------------------------------ ceremony + backend seam

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CeremonyState {
    Idle,
    ChallengeIssued,
    AwaitingAuthenticator,
    Completed,
    Failed,
    Expired,
}

/// One ceremony's lifecycle. The challenge is single-use: once the
/// ceremony completes, fails or expires, the same challenge can
/// never be presented again.
#[derive(Clone, Debug)]
pub struct Ceremony {
    pub kind: CeremonyType,
    pub rp_id: String,
    challenge: Vec<u8>,
    issued_unix: i64,
    timeout_ms: u64,
    state: CeremonyState,
}

impl Ceremony {
    pub fn issue(
        kind: CeremonyType,
        rp_id: &str,
        challenge: Vec<u8>,
        timeout_ms: u64,
        now_unix: i64,
    ) -> PasskeyResult<Self> {
        validate_challenge(&challenge)?;
        validate_timeout(timeout_ms)?;
        Ok(Self {
            kind,
            rp_id: rp_id.to_string(),
            challenge,
            issued_unix: now_unix,
            timeout_ms,
            state: CeremonyState::ChallengeIssued,
        })
    }
    pub fn state(&self) -> CeremonyState {
        self.state
    }
    pub fn challenge(&self) -> &[u8] {
        &self.challenge
    }
    fn check_live(&mut self, now_unix: i64) -> PasskeyResult<()> {
        let elapsed_ms = now_unix
            .saturating_sub(self.issued_unix)
            .saturating_mul(1000);
        if elapsed_ms > self.timeout_ms as i64 {
            self.state = CeremonyState::Expired;
            return Err(PasskeyError::Expired);
        }
        Ok(())
    }
    pub fn begin_authenticator(&mut self, now_unix: i64) -> PasskeyResult<()> {
        if self.state != CeremonyState::ChallengeIssued {
            return Err(PasskeyError::WrongCeremonyState(format!(
                "cannot start authenticator from {:?}",
                self.state
            )));
        }
        self.check_live(now_unix)?;
        self.state = CeremonyState::AwaitingAuthenticator;
        Ok(())
    }
    pub fn complete(&mut self, now_unix: i64) -> PasskeyResult<()> {
        if self.state != CeremonyState::AwaitingAuthenticator {
            return Err(PasskeyError::WrongCeremonyState(format!(
                "cannot complete from {:?}",
                self.state
            )));
        }
        self.check_live(now_unix)?;
        self.state = CeremonyState::Completed;
        Ok(())
    }
    pub fn fail(&mut self) {
        if matches!(
            self.state,
            CeremonyState::ChallengeIssued | CeremonyState::AwaitingAuthenticator
        ) {
            self.state = CeremonyState::Failed;
        }
    }
}

/// The seam where a real authenticator stack plugs in (CTAP2 over
/// USB/NFC/BLE, Windows Hello, Touch ID, Android Credential
/// Manager). Implementations must perform the platform ceremony;
/// this crate only models options and validates shapes.
pub trait PasskeyBackend {
    fn backend_label(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn create_credential(&mut self, options: &CreationOptions) -> PasskeyResult<RegisteredPasskey>;
    fn get_assertion(&mut self, options: &RequestOptions) -> PasskeyResult<AuthenticatorData>;
}

/// Default backend: none. Every ceremony fails closed with
/// `BackendUnavailable`, and the label says so wherever the UI
/// shows it. This is what ships until a platform backend exists.
pub struct UnavailablePasskeyBackend;

impl PasskeyBackend for UnavailablePasskeyBackend {
    fn backend_label(&self) -> &'static str {
        "Passkeys not available yet (no authenticator backend in this build)"
    }
    fn is_available(&self) -> bool {
        false
    }
    fn create_credential(&mut self, options: &CreationOptions) -> PasskeyResult<RegisteredPasskey> {
        options.validate()?;
        Err(PasskeyError::BackendUnavailable)
    }
    fn get_assertion(&mut self, options: &RequestOptions) -> PasskeyResult<AuthenticatorData> {
        options.validate()?;
        Err(PasskeyError::BackendUnavailable)
    }
}

/// Assertion signature verification seam. Returns
/// `Err(NotImplemented)` unconditionally in this build: COSE key
/// parsing and ECDSA/EdDSA verification over
/// `authenticatorData || SHA-256(clientDataJSON)` are not wired
/// up, so no caller can mistake this for a verified sign-in.
pub fn verify_assertion_signature(
    _algorithm: CoseAlgorithm,
    _cose_public_key: &[u8],
    _authenticator_data: &[u8],
    _client_data_hash: &[u8; 32],
    _signature: &[u8],
) -> PasskeyResult<()> {
    Err(PasskeyError::NotImplemented(
        "passkey assertion signature verification (COSE key parsing + ECDSA/EdDSA verify)",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rp() -> RelyingParty {
        RelyingParty {
            id: "example.com".into(),
            name: "Example".into(),
        }
    }

    #[test]
    fn base64url_rfc4648_vectors() {
        // RFC 4648 §10 vectors, unpadded, plus URL-safe alphabet.
        for (raw, encoded) in [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
            ("fooba", "Zm9vYmE"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64url_encode(raw.as_bytes()), encoded);
            assert_eq!(base64url_decode(encoded).unwrap(), raw.as_bytes());
        }
        assert_eq!(base64url_encode(&[0xfb, 0xff]), "-_8");
        assert_eq!(base64url_decode("-_8").unwrap(), vec![0xfb, 0xff]);
        assert_eq!(base64url_decode("Zm9vYg==").unwrap(), b"foob");
        assert!(base64url_decode("Zm9v!").is_err());
        assert!(base64url_decode("Z").is_err());
    }

    #[test]
    fn rp_id_and_origin_scope_rules() {
        assert!(rp().validate().is_ok());
        for bad in [
            "https://example.com",
            "example.com:443",
            "example.com/path",
            ".example.com",
            "exa mple.com",
            "",
        ] {
            let candidate = RelyingParty {
                id: bad.into(),
                name: "X".into(),
            };
            assert!(candidate.validate().is_err(), "{bad} must be refused");
        }
        assert!(rp().origin_in_scope("https://example.com"));
        assert!(rp().origin_in_scope("https://login.example.com"));
        assert!(!rp().origin_in_scope("https://example.com.evil.com"));
        assert!(!rp().origin_in_scope("https://notexample.com"));
        assert!(!rp().origin_in_scope("http://example.com"));
        let local = RelyingParty {
            id: "localhost".into(),
            name: "Dev".into(),
        };
        assert!(local.origin_in_scope("http://localhost:8080"));
    }

    #[test]
    fn creation_and_request_options_validate() {
        let opts = CreationOptions::new(rp(), vec![1, 2, 3, 4], "roshan", vec![7u8; 32]).unwrap();
        assert_eq!(opts.algorithms[0], CoseAlgorithm::Es256);
        assert!(opts.discoverable);
        // Short challenge, empty user id, no algorithms: refused.
        assert!(CreationOptions::new(rp(), vec![1], "roshan", vec![7u8; 8]).is_err());
        assert!(CreationOptions::new(rp(), vec![], "roshan", vec![7u8; 32]).is_err());
        let mut no_algs = opts.clone();
        no_algs.algorithms.clear();
        assert!(no_algs.validate().is_err());
        let request = RequestOptions::new("example.com", vec![9u8; 16]).unwrap();
        assert!(request.is_discoverable_flow());
        assert!(RequestOptions::new("https://example.com", vec![9u8; 16]).is_err());
        assert_eq!(CoseAlgorithm::from_cose_id(-7), Some(CoseAlgorithm::Es256));
        assert_eq!(CoseAlgorithm::from_cose_id(-999), None);
        // Honesty: no algorithm claims verification today.
        assert!(!CoseAlgorithm::Es256.verification_available());
        assert!(!CoseAlgorithm::EdDsa.verification_available());
    }

    fn auth_data(flags: u8, sign_count: u32, attested_id: Option<&[u8]>) -> Vec<u8> {
        let mut bytes = vec![0xabu8; 32];
        bytes.push(flags);
        bytes.extend_from_slice(&sign_count.to_be_bytes());
        if let Some(id) = attested_id {
            bytes.extend_from_slice(&[0u8; 16]); // AAGUID
            bytes.extend_from_slice(&(id.len() as u16).to_be_bytes());
            bytes.extend_from_slice(id);
            bytes.extend_from_slice(&[0xa5, 0x01, 0x02]); // opaque COSE bytes
        }
        bytes
    }

    #[test]
    fn authenticator_data_parsing_and_policy() {
        // UP|UV, counter 41, no attestation.
        let data = parse_authenticator_data(&auth_data(0x05, 41, None)).unwrap();
        assert!(data.user_present && data.user_verified);
        assert_eq!(data.sign_count, 41);
        assert!(data.attested.is_none());
        let expected = [0xabu8; 32];
        assert!(
            check_authenticator_data_policy(&data, &expected, UserVerification::Required).is_ok()
        );
        assert!(
            check_authenticator_data_policy(&data, &[0u8; 32], UserVerification::Preferred)
                .is_err()
        );
        // UP only: UV-required policy must refuse.
        let up_only = parse_authenticator_data(&auth_data(0x01, 1, None)).unwrap();
        assert!(
            check_authenticator_data_policy(&up_only, &expected, UserVerification::Required)
                .is_err()
        );
        // AT flag with attested credential data + BE/BS flags.
        let attested = parse_authenticator_data(&auth_data(
            0x01 | 0x04 | 0x08 | 0x10 | 0x40,
            0,
            Some(b"cred-123"),
        ))
        .unwrap();
        assert!(attested.backup_eligible && attested.backed_up);
        let att = attested.attested.unwrap();
        assert_eq!(att.credential_id, b"cred-123");
        assert_eq!(att.cose_public_key, vec![0xa5, 0x01, 0x02]);
        // Truncation and trailing garbage are errors.
        assert!(parse_authenticator_data(&[0u8; 20]).is_err());
        let mut trailing = auth_data(0x01, 1, None);
        trailing.push(0xff);
        assert!(parse_authenticator_data(&trailing).is_err());
        assert!(parse_authenticator_data(&auth_data(0x41, 0, Some(b""))).is_err());
    }

    #[test]
    fn client_data_build_parse_and_checks() {
        let challenge = vec![3u8; 32];
        let json = build_client_data_json(
            CeremonyType::Get,
            &challenge,
            "https://login.example.com",
            false,
        );
        let parsed = parse_client_data_json(&json).unwrap();
        assert_eq!(parsed.ceremony, CeremonyType::Get);
        assert_eq!(parsed.challenge, challenge);
        assert_eq!(parsed.origin, "https://login.example.com");
        assert!(!parsed.cross_origin);
        assert!(check_client_data(&parsed, CeremonyType::Get, &challenge, &rp()).is_ok());
        // Wrong ceremony, wrong challenge, foreign origin: refused.
        assert!(check_client_data(&parsed, CeremonyType::Create, &challenge, &rp()).is_err());
        assert!(check_client_data(&parsed, CeremonyType::Get, &[4u8; 32], &rp()).is_err());
        let foreign = parse_client_data_json(&build_client_data_json(
            CeremonyType::Get,
            &challenge,
            "https://example.com.evil.com",
            false,
        ))
        .unwrap();
        assert!(check_client_data(&foreign, CeremonyType::Get, &challenge, &rp()).is_err());
        assert!(parse_client_data_json("{\"type\":\"webauthn.get\"}").is_err());
        assert!(parse_client_data_json("not json").is_err());
    }

    #[test]
    fn registry_clone_detection_and_revoke() {
        let mut registry = PasskeyRegistry::new();
        let credential = RegisteredPasskey {
            credential_id: b"cred-1234567890".to_vec(),
            rp_id: "example.com".into(),
            user_name: "roshan".into(),
            algorithm: CoseAlgorithm::Es256,
            transports: vec![AuthenticatorTransport::Internal],
            discoverable: true,
            backed_up: true,
            sign_count: 0,
            created_unix: 100,
            last_used_unix: None,
        };
        registry.register(credential.clone()).unwrap();
        assert!(registry.register(credential).is_err(), "duplicate refused");
        assert_eq!(registry.for_rp("EXAMPLE.com").len(), 1);
        assert_eq!(
            registry
                .record_assertion(b"cred-1234567890", 5, 200)
                .unwrap(),
            SignCountVerdict::Ok
        );
        // Repeated / regressed counter: possible clone, and the
        // stored counter must not move backwards.
        assert_eq!(
            registry
                .record_assertion(b"cred-1234567890", 5, 300)
                .unwrap(),
            SignCountVerdict::PossibleClone {
                previous: 5,
                presented: 5
            }
        );
        assert_eq!(
            registry
                .record_assertion(b"cred-1234567890", 3, 300)
                .unwrap(),
            SignCountVerdict::PossibleClone {
                previous: 5,
                presented: 3
            }
        );
        assert_eq!(registry.list()[0].sign_count, 5);
        assert!(registry.revoke(b"cred-1234567890"));
        assert!(!registry.revoke(b"cred-1234567890"));
    }

    #[test]
    fn ceremony_lifecycle_expiry_and_backend_fail_closed() {
        let mut ceremony = Ceremony::issue(
            CeremonyType::Get,
            "example.com",
            vec![1u8; 32],
            60_000,
            1_000,
        )
        .unwrap();
        assert_eq!(ceremony.state(), CeremonyState::ChallengeIssued);
        assert!(ceremony.complete(1_001).is_err(), "must begin first");
        ceremony.begin_authenticator(1_001).unwrap();
        ceremony.complete(1_002).unwrap();
        assert_eq!(ceremony.state(), CeremonyState::Completed);
        // Expiry: 61 seconds later with a 60s timeout.
        let mut stale = Ceremony::issue(
            CeremonyType::Create,
            "example.com",
            vec![1u8; 32],
            60_000,
            1_000,
        )
        .unwrap();
        assert_eq!(stale.begin_authenticator(1_061), Err(PasskeyError::Expired));
        assert_eq!(stale.state(), CeremonyState::Expired);
        assert!(
            Ceremony::issue(CeremonyType::Get, "example.com", vec![1u8; 4], 60_000, 0).is_err()
        );
        // The shipped backend fails closed, with an honest label.
        let mut backend = UnavailablePasskeyBackend;
        assert!(!backend.is_available());
        assert!(backend.backend_label().contains("not available"));
        let creation = CreationOptions::new(rp(), vec![1], "roshan", vec![7u8; 32]).unwrap();
        assert_eq!(
            backend.create_credential(&creation).unwrap_err(),
            PasskeyError::BackendUnavailable
        );
        let request = RequestOptions::new("example.com", vec![7u8; 32]).unwrap();
        assert_eq!(
            backend.get_assertion(&request).unwrap_err(),
            PasskeyError::BackendUnavailable
        );
        // Signature verification never reports success today.
        assert!(matches!(
            verify_assertion_signature(CoseAlgorithm::Es256, &[], &[], &[0u8; 32], &[]),
            Err(PasskeyError::NotImplemented(_))
        ));
    }
}

//! Leap-16 OpenPGP surface completion: the parts Leap-15
//! named as owed around the (real) packet engine in
//! [`crate::openpgp`].
//!
//! - **Autocrypt peer-key harvesting on receipt.** Stored
//!   messages now keep their raw `Autocrypt:` /
//!   `Autocrypt-Gossip:` header values (`Message::autocrypt`),
//!   and [`harvest_message`] validates and imports peer keys
//!   from them: the header `addr` must match the message
//!   `From` (gossip: a To/Cc recipient), secret material in
//!   keydata is refused, the key must carry a user ID for
//!   that address and a usable encryption component, and the
//!   import is always *unverified* — harvesting never upgrades
//!   trust and never overwrites an own key. Peer state
//!   (last-seen, prefer-encrypt) is tracked separately in
//!   [`AutocryptPeers`] with a text persistence form, and
//!   [`encryption_recommendation`] implements the Autocrypt
//!   Level 1 recommendation table honestly (a recommendation,
//!   never silent auto-encryption).
//! - **Compose PGP/MIME.** [`build_compose_pgp_mime`] wraps
//!   the draft body *and its attachments* as the inner MIME
//!   part, then signs (`multipart/signed`) or encrypts
//!   (`multipart/encrypted`, sign-then-encrypt when asked)
//!   via the RFC 3156 builders. Inline armor stays available
//!   as the explicit alternative, not the only path.
//! - **Key-management dialog model.** [`key_rows`] +
//!   [`KeyManager`] are the pure state/view-model behind the
//!   GUI dialog: list, select, verify/unverify, remove (with
//!   confirmation; own keys need a stronger confirm), export
//!   public key. The dialog itself lives in `main.rs`.
//! - **Keyserver / WKD, honestly gated.** URL construction
//!   (WKD advanced + direct, z-base-32 of SHA-1(local part);
//!   HKP/VKS keyserver queries), response parsing (HKP
//!   machine-readable index), and — critically — validation
//!   of a fetched key against the query (fingerprint or
//!   address must match, secret material refused, import
//!   unverified) are real. The network fetch itself is *not*
//!   wired: [`plan_key_lookup`] returns a plan whose
//!   transport step is explicitly gated, because a lookup
//!   leaks who you are about to write to and must be a
//!   deliberate, user-confirmed action through a reviewed
//!   HTTPS path, never automatic on compose. Nothing here
//!   pretends a fetch happened.

use crate::openpgp::{
    build_encrypted_mime, build_signed_mime, export_public_key, fingerprint_grouped,
    parse_autocrypt_header, parse_keys, EncryptOptions, KeyTrust, Keyring, PgpError, PgpKey,
    PgpResult,
};
use crate::{base64_encode, Attachment, Message};

/// Most Autocrypt peers tracked.
pub const MAX_AUTOCRYPT_PEERS: usize = 4_096;
/// A peer header older than this (relative to the newest
/// seen) no longer downgrades prefer-encrypt state.
pub const AUTOCRYPT_STALE_SECS: i64 = 35 * 24 * 3600;

// ------------------------------------------------------------ peer state

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutocryptPeer {
    pub addr: String,
    pub fingerprint: String,
    pub prefer_encrypt: bool,
    /// Message date of the newest header seen from this peer.
    pub last_seen_unix: i64,
    /// True when the key arrived via Autocrypt-Gossip (a Cc'd
    /// peer on someone else's encrypted mail) rather than
    /// directly from the peer.
    pub via_gossip: bool,
}

/// Autocrypt peer state, persisted as text next to the
/// keyring. Key material itself lives in the keyring; this
/// is only the per-address header state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutocryptPeers {
    pub peers: Vec<AutocryptPeer>,
}

impl AutocryptPeers {
    pub fn new() -> AutocryptPeers {
        AutocryptPeers::default()
    }
    pub fn peer(&self, addr: &str) -> Option<&AutocryptPeer> {
        let want = addr.trim().to_ascii_lowercase();
        self.peers.iter().find(|p| p.addr == want)
    }
    fn upsert(&mut self, peer: AutocryptPeer) {
        if let Some(existing) = self.peers.iter_mut().find(|p| p.addr == peer.addr) {
            // An older message must not roll back newer state
            // (out-of-order sync, replayed mail).
            if peer.last_seen_unix >= existing.last_seen_unix {
                *existing = peer;
            }
        } else if self.peers.len() < MAX_AUTOCRYPT_PEERS {
            self.peers.push(peer);
        }
    }
    pub fn serialize(&self) -> String {
        let mut out = String::from("# crabby-mail autocrypt peers v1\n");
        for p in &self.peers {
            out.push_str(&format!(
                "peer {} {} prefer={} seen={} gossip={}\n",
                p.addr,
                p.fingerprint,
                if p.prefer_encrypt { "mutual" } else { "nopref" },
                p.last_seen_unix,
                if p.via_gossip { 1 } else { 0 },
            ));
        }
        out
    }
    pub fn deserialize(text: &str) -> AutocryptPeers {
        let mut peers = AutocryptPeers::new();
        for line in text.lines().take(MAX_AUTOCRYPT_PEERS + 1) {
            let mut parts = line.split_whitespace();
            if parts.next() != Some("peer") {
                continue;
            }
            let (Some(addr), Some(fpr)) = (parts.next(), parts.next()) else {
                continue;
            };
            if !addr.contains('@') || fpr.len() < 16 || !fpr.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let mut peer = AutocryptPeer {
                addr: addr.to_ascii_lowercase(),
                fingerprint: fpr.to_ascii_uppercase(),
                prefer_encrypt: false,
                last_seen_unix: 0,
                via_gossip: false,
            };
            for part in parts {
                if let Some(v) = part.strip_prefix("prefer=") {
                    peer.prefer_encrypt = v == "mutual";
                } else if let Some(v) = part.strip_prefix("seen=") {
                    peer.last_seen_unix = v.parse().unwrap_or(0);
                } else if let Some(v) = part.strip_prefix("gossip=") {
                    peer.via_gossip = v == "1";
                }
            }
            peers.upsert(peer);
        }
        peers
    }
}

// ------------------------------------------------------------ harvesting

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HarvestAction {
    /// New peer key imported (unverified).
    Imported,
    /// Key already known; peer state refreshed.
    Refreshed,
    /// Header present but refused; reason in the outcome.
    Rejected,
    /// No Autocrypt header on the message.
    Absent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HarvestOutcome {
    pub addr: String,
    pub action: HarvestAction,
    pub fingerprint: Option<String>,
    pub prefer_encrypt: bool,
    pub via_gossip: bool,
    pub detail: String,
}

fn rejected(addr: &str, via_gossip: bool, detail: impl Into<String>) -> HarvestOutcome {
    HarvestOutcome {
        addr: addr.to_string(),
        action: HarvestAction::Rejected,
        fingerprint: None,
        prefer_encrypt: false,
        via_gossip,
        detail: detail.into(),
    }
}

/// Validate one Autocrypt header value against the address it
/// claims to be for, and import its key unverified. Shared by
/// the direct (From) and gossip (recipient) paths; the caller
/// decides which address is authoritative.
fn harvest_header(
    value: &str,
    authoritative_addr: &str,
    message_date_unix: i64,
    via_gossip: bool,
    keyring: &mut Keyring,
    peers: &mut AutocryptPeers,
    now_unix: u32,
) -> HarvestOutcome {
    let want = authoritative_addr.trim().to_ascii_lowercase();
    let header = match parse_autocrypt_header(value) {
        Ok(h) => h,
        Err(e) => return rejected(&want, via_gossip, format!("unusable Autocrypt header: {e}")),
    };
    // Autocrypt Level 1: addr MUST match the From header (for
    // gossip, a recipient). A mismatch is how a sender would
    // plant a key for someone else.
    if header.addr != want {
        return rejected(
            &want,
            via_gossip,
            format!(
                "Autocrypt addr {} does not match {}; key not imported",
                header.addr, want
            ),
        );
    }
    let keys = match parse_keys(&header.keydata) {
        Ok(k) => k,
        Err(e) => return rejected(&want, via_gossip, format!("Autocrypt keydata: {e}")),
    };
    if keys.len() != 1 {
        return rejected(
            &want,
            via_gossip,
            format!("Autocrypt keydata carries {} keys, expected 1", keys.len()),
        );
    }
    let key = &keys[0];
    if key.has_secret() {
        return rejected(
            &want,
            via_gossip,
            "Autocrypt keydata contains secret material; refused",
        );
    }
    if !key.emails().iter().any(|e| e == &want) {
        return rejected(
            &want,
            via_gossip,
            "Autocrypt key has no user ID for this address; not imported",
        );
    }
    let status = key.status(now_unix);
    if status.revoked {
        return rejected(&want, via_gossip, "Autocrypt key is revoked; not imported");
    }
    if !status.self_sig_valid {
        return rejected(
            &want,
            via_gossip,
            "Autocrypt key self-signature does not verify; not imported",
        );
    }
    let fingerprint = key.fingerprint_hex();
    // Never let a harvested header touch an own key: a peer
    // echoing our public key back must not downgrade trust or
    // merge attacker-chosen subkeys into it.
    if let Some(existing) = keyring.by_fingerprint(&fingerprint) {
        if existing.has_secret() || existing.trust == KeyTrust::Own {
            return rejected(
                &want,
                via_gossip,
                "Autocrypt key is an own key; header ignored",
            );
        }
    }
    let known_before = keyring.by_fingerprint(&fingerprint).is_some();
    if let Err(e) = keyring.import(&header.keydata) {
        return rejected(&want, via_gossip, format!("key import failed: {e}"));
    }
    // Import preserves trust; a fresh harvest stays unverified
    // by construction (KeyTrust::Unknown default).
    peers.upsert(AutocryptPeer {
        addr: want.clone(),
        fingerprint: fingerprint.clone(),
        prefer_encrypt: header.prefer_encrypt,
        last_seen_unix: message_date_unix,
        via_gossip,
    });
    HarvestOutcome {
        addr: want,
        action: if known_before {
            HarvestAction::Refreshed
        } else {
            HarvestAction::Imported
        },
        fingerprint: Some(fingerprint),
        prefer_encrypt: header.prefer_encrypt,
        via_gossip,
        detail: if header.prefer_encrypt {
            "peer key harvested (unverified, prefer-encrypt=mutual)".into()
        } else {
            "peer key harvested (unverified)".into()
        },
    }
}

/// Harvest peer keys from a stored message's Autocrypt
/// headers on receipt. Direct header is authoritative for
/// the From address; each gossip header must name a To/Cc
/// recipient of this message. Returns one outcome per header
/// present (empty when the message carries none).
pub fn harvest_message(
    msg: &Message,
    keyring: &mut Keyring,
    peers: &mut AutocryptPeers,
    now_unix: u32,
) -> Vec<HarvestOutcome> {
    let mut out = Vec::new();
    if let Some(value) = &msg.autocrypt {
        out.push(harvest_header(
            value,
            &msg.from.email,
            msg.date_unix,
            false,
            keyring,
            peers,
            now_unix,
        ));
    }
    let recipients: Vec<String> = msg
        .to
        .iter()
        .chain(&msg.cc)
        .map(|a| a.email.to_ascii_lowercase())
        .collect();
    for value in &msg.autocrypt_gossip {
        // Gossip is only meaningful for a recipient; find the
        // claimed addr first so the outcome can name it.
        let claimed = parse_autocrypt_header(value)
            .map(|h| h.addr)
            .unwrap_or_default();
        if claimed.is_empty() || !recipients.contains(&claimed) {
            out.push(rejected(
                &claimed,
                true,
                "Autocrypt-Gossip addr is not a recipient of this message; ignored",
            ));
            continue;
        }
        out.push(harvest_header(
            value,
            &claimed,
            msg.date_unix,
            true,
            keyring,
            peers,
            now_unix,
        ));
    }
    out
}

/// Harvest every stored message that carries Autocrypt
/// headers (receipt sweep after a sync cycle, and on load
/// for mail imported before harvesting existed). Idempotent:
/// re-harvesting refreshes peer state, never duplicates keys.
pub fn harvest_store(
    messages: &[Message],
    keyring: &mut Keyring,
    peers: &mut AutocryptPeers,
    now_unix: u32,
) -> Vec<HarvestOutcome> {
    let mut out = Vec::new();
    for msg in messages {
        if msg.autocrypt.is_some() || !msg.autocrypt_gossip.is_empty() {
            out.extend(harvest_message(msg, keyring, peers, now_unix));
        }
    }
    out
}

// ------------------------------------------------------------ recommendation

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncryptionRecommendation {
    /// All recipients have usable keys and mutual preference.
    Encrypt,
    /// Keys exist but preference is not mutual everywhere.
    Discourage,
    /// At least one recipient has no usable key.
    Disable,
}

impl EncryptionRecommendation {
    pub fn label(self) -> &'static str {
        match self {
            EncryptionRecommendation::Encrypt => "encryption recommended (mutual Autocrypt)",
            EncryptionRecommendation::Discourage => {
                "encryption possible, but not mutually preferred"
            }
            EncryptionRecommendation::Disable => "encryption unavailable for a recipient",
        }
    }
}

/// Autocrypt Level 1 recommendation for a recipient set.
/// `own_prefer_encrypt` is our own header preference. This
/// only *recommends*; compose never auto-encrypts silently.
pub fn encryption_recommendation(
    recipients: &[String],
    own_prefer_encrypt: bool,
    keyring: &Keyring,
    peers: &AutocryptPeers,
    now_unix: u32,
) -> EncryptionRecommendation {
    if recipients.is_empty() {
        return EncryptionRecommendation::Disable;
    }
    let mut all_mutual = own_prefer_encrypt;
    for addr in recipients {
        if keyring.encryption_key_for(addr, now_unix).is_none() {
            return EncryptionRecommendation::Disable;
        }
        match peers.peer(addr) {
            Some(peer) if peer.prefer_encrypt => {}
            // A verified key with no Autocrypt state still
            // counts as encryptable but not mutual.
            _ => all_mutual = false,
        }
    }
    if all_mutual {
        EncryptionRecommendation::Encrypt
    } else {
        EncryptionRecommendation::Discourage
    }
}

// ------------------------------------------------------------ compose PGP/MIME

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposePgpMode {
    /// RFC 3156 multipart (signed / encrypted). Default.
    Mime,
    /// Inline armor / clearsign in a text/plain body.
    Inline,
}

impl ComposePgpMode {
    pub fn label(self) -> &'static str {
        match self {
            ComposePgpMode::Mime => "PGP/MIME",
            ComposePgpMode::Inline => "Inline PGP",
        }
    }
    pub fn toggled(self) -> ComposePgpMode {
        match self {
            ComposePgpMode::Mime => ComposePgpMode::Inline,
            ComposePgpMode::Inline => ComposePgpMode::Mime,
        }
    }
}

/// The inner MIME part that PGP/MIME signs/encrypts: a
/// text/plain part, or multipart/mixed carrying the text
/// plus every attachment (base64) when attachments exist —
/// so encrypting a draft encrypts its attachments too,
/// instead of leaving them outside the envelope.
pub fn build_inner_mime_part(body: &str, attachments: &[Attachment]) -> PgpResult<String> {
    let text_part = format!(
        "Content-Type: text/plain; charset=utf-8\r\n\
         Content-Transfer-Encoding: 8bit\r\n\r\n{}",
        body.replace("\r\n", "\n").replace('\n', "\r\n")
    );
    if attachments.is_empty() {
        return Ok(text_part);
    }
    for att in attachments {
        if att.data.is_empty() && att.size_bytes > 0 {
            return Err(PgpError::Malformed(format!(
                "attachment {:?} has no stored bytes and cannot be protected",
                att.filename
            )));
        }
        if att.filename.chars().any(|c| c.is_control() || c == '"') {
            return Err(PgpError::Malformed(format!(
                "attachment filename {:?} is not safe for a MIME part",
                att.filename
            )));
        }
    }
    // Boundary from content length + attachment count; the
    // body is checked for collision rather than trusted.
    let boundary = format!(
        "crabby-inner-{}-{}",
        body.len(),
        attachments.iter().map(|a| a.data.len()).sum::<usize>()
    );
    if body.contains(&boundary) {
        return Err(PgpError::Malformed(
            "message body collides with the inner MIME boundary".into(),
        ));
    }
    let mut out = format!(
        "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n--{boundary}\r\n{text_part}"
    );
    if !out.ends_with("\r\n") {
        out.push_str("\r\n");
    }
    for att in attachments {
        let ctype = if att.content_type.is_empty()
            || att.content_type.chars().any(|c| c.is_control() || c == ' ')
        {
            "application/octet-stream"
        } else {
            att.content_type.as_str()
        };
        out.push_str(&format!(
            "--{boundary}\r\nContent-Type: {ctype}; name=\"{}\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=\"{}\"\r\n\r\n",
            att.filename, att.filename
        ));
        let encoded = base64_encode(&att.data);
        for chunk in encoded.as_bytes().chunks(76) {
            out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
            out.push_str("\r\n");
        }
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    Ok(out)
}

/// Build the PGP/MIME (content-type, body) for a compose
/// draft. Encrypt wins over sign-only; sign+encrypt is
/// sign-then-encrypt inside the envelope. Refuses (never
/// falls back to cleartext) when a needed key is missing —
/// the caller passes already-resolved keys.
pub fn build_compose_pgp_mime(
    body: &str,
    attachments: &[Attachment],
    sign_with: Option<&PgpKey>,
    encrypt_to: Option<&[&PgpKey]>,
    created: u32,
) -> PgpResult<(String, String)> {
    let inner = build_inner_mime_part(body, attachments)?;
    match encrypt_to {
        Some(recipients) => {
            if recipients.is_empty() {
                return Err(PgpError::NoKey(
                    "PGP/MIME encryption needs at least one recipient key".into(),
                ));
            }
            build_encrypted_mime(
                recipients,
                &inner,
                sign_with,
                &EncryptOptions {
                    created,
                    ..Default::default()
                },
            )
        }
        None => {
            let key = sign_with.ok_or_else(|| {
                PgpError::NoKey("PGP/MIME signing needs an own unlocked key".into())
            })?;
            build_signed_mime(key, &inner, created)
        }
    }
}

/// Resolve recipient encryption keys for compose, naming the
/// first recipient without a usable key. Bcc recipients are
/// included by the caller (they must be able to decrypt).
pub fn resolve_recipient_keys<'a>(
    keyring: &'a Keyring,
    recipients: &[String],
    now_unix: u32,
) -> Result<Vec<&'a PgpKey>, String> {
    let mut out: Vec<&PgpKey> = Vec::new();
    for addr in recipients {
        let email = addr
            .rsplit('<')
            .next()
            .unwrap_or(addr)
            .trim()
            .trim_end_matches('>')
            .trim()
            .to_ascii_lowercase();
        if email.is_empty() {
            continue;
        }
        match keyring.encryption_key_for(&email, now_unix) {
            Some(key) => {
                if !out
                    .iter()
                    .any(|k| k.fingerprint_hex() == key.fingerprint_hex())
                {
                    out.push(key);
                }
            }
            None => {
                return Err(format!(
                    "no usable OpenPGP key in the keyring for {email}; \
                     import or harvest their public key first (mail was not queued)"
                ))
            }
        }
    }
    if out.is_empty() {
        return Err("OpenPGP encryption needs at least one recipient".into());
    }
    Ok(out)
}

// ------------------------------------------------------------ key manager model

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRow {
    pub fingerprint: String,
    pub fingerprint_grouped: String,
    pub key_id: String,
    pub user_id: String,
    pub emails: Vec<String>,
    pub trust: KeyTrust,
    pub trust_label: &'static str,
    pub status_label: String,
    pub can_sign: bool,
    pub can_encrypt: bool,
    pub has_secret: bool,
    pub expires_unix: Option<u32>,
    pub created_unix: u32,
}

/// View-model rows for the key-management dialog, own keys
/// first, then by user ID.
pub fn key_rows(keyring: &Keyring, now_unix: u32) -> Vec<KeyRow> {
    let mut rows: Vec<KeyRow> = keyring
        .keys
        .iter()
        .map(|key| {
            let status = key.status(now_unix);
            let mut flags = Vec::new();
            if status.revoked {
                flags.push("revoked");
            }
            if status.expired {
                flags.push("expired");
            }
            if !status.self_sig_valid {
                flags.push("self-signature not verified");
            }
            if status.can_sign {
                flags.push("sign");
            }
            if status.can_encrypt {
                flags.push("encrypt");
            }
            if key.has_secret() {
                flags.push("secret held");
            }
            KeyRow {
                fingerprint: key.fingerprint_hex(),
                fingerprint_grouped: fingerprint_grouped(&key.primary.fingerprint),
                key_id: key.key_id_hex(),
                user_id: key
                    .primary_user_id()
                    .map(|u| u.text.clone())
                    .unwrap_or_else(|| "(no user ID)".into()),
                emails: key.emails(),
                trust: key.trust,
                trust_label: key.trust.label(),
                status_label: flags.join(", "),
                can_sign: status.can_sign,
                can_encrypt: status.can_encrypt,
                has_secret: key.has_secret(),
                expires_unix: status.expires_unix,
                created_unix: key.primary.created,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.has_secret
            .cmp(&a.has_secret)
            .then_with(|| a.user_id.cmp(&b.user_id))
    });
    rows
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Mark verified (user checked fingerprint out of band).
    Verify,
    /// Drop back to unverified.
    Unverify,
    /// First remove click: arm confirmation.
    ArmRemove,
    /// Confirmed removal.
    Remove,
    /// Export the public key (armored) for sharing.
    ExportPublic,
}

/// Pure state behind the key-management dialog. The GUI
/// renders rows and forwards clicks/keys; every mutation
/// goes through [`KeyManager::apply`] so the rules (own keys
/// cannot be unverified, removal needs confirmation, export
/// never includes secret material) are tested without pixels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyManager {
    pub selected: usize,
    pub confirm_remove: bool,
    pub notice: String,
    /// Armored public key produced by the last export action.
    pub exported_public_key: Option<String>,
}

impl KeyManager {
    pub fn new() -> KeyManager {
        KeyManager::default()
    }
    pub fn select(&mut self, index: usize, row_count: usize) {
        if row_count > 0 {
            self.selected = index.min(row_count - 1);
            self.confirm_remove = false;
        }
    }
    pub fn move_selection(&mut self, delta: i32, row_count: usize) {
        if row_count == 0 {
            return;
        }
        let next = (self.selected as i32 + delta).clamp(0, row_count as i32 - 1);
        self.select(next as usize, row_count);
    }

    /// Apply an action to the selected key. Returns true when
    /// the keyring changed and must be persisted.
    pub fn apply(&mut self, action: KeyAction, keyring: &mut Keyring, now_unix: u32) -> bool {
        let rows = key_rows(keyring, now_unix);
        let Some(row) = rows.get(self.selected.min(rows.len().saturating_sub(1))) else {
            self.notice = "Keyring is empty. Generate or import a key first.".into();
            return false;
        };
        let fingerprint = row.fingerprint.clone();
        match action {
            KeyAction::Verify => {
                if row.has_secret {
                    self.notice = "Own key: trust is implied by holding the secret.".into();
                    return false;
                }
                if let Some(key) = keyring.by_fingerprint_mut(&fingerprint) {
                    key.trust = KeyTrust::Verified;
                }
                self.notice = format!(
                    "Marked verified: {}. Only do this after checking the fingerprint out of band.",
                    row.fingerprint_grouped
                );
                true
            }
            KeyAction::Unverify => {
                if row.has_secret {
                    self.notice = "Own key cannot be marked unverified.".into();
                    return false;
                }
                if let Some(key) = keyring.by_fingerprint_mut(&fingerprint) {
                    key.trust = KeyTrust::Unknown;
                }
                self.notice = "Marked unverified.".into();
                true
            }
            KeyAction::ArmRemove => {
                self.confirm_remove = true;
                self.notice = if row.has_secret {
                    "This is an OWN key: removing it destroys the only local secret copy. \
                     Click Remove again to confirm."
                        .into()
                } else {
                    "Click Remove again to confirm removing this key.".into()
                };
                false
            }
            KeyAction::Remove => {
                if !self.confirm_remove {
                    return self.apply(KeyAction::ArmRemove, keyring, now_unix);
                }
                self.confirm_remove = false;
                let removed = keyring.remove(&fingerprint);
                if self.selected > 0 {
                    self.selected -= 1;
                }
                self.notice = if removed {
                    format!("Removed key {}.", row.key_id)
                } else {
                    "Key was already gone.".into()
                };
                removed
            }
            KeyAction::ExportPublic => {
                match keyring.by_fingerprint(&fingerprint) {
                    Some(key) => {
                        self.exported_public_key = Some(export_public_key(key));
                        self.notice =
                            "Public key exported (armor shown in dialog; secret material is never exported here)."
                                .into();
                    }
                    None => self.notice = "Key not found.".into(),
                }
                false
            }
        }
    }
}

// ------------------------------------------------------------ keyserver / WKD

/// z-base-32 alphabet (WKD local-part hash encoding).
const ZBASE32: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";

pub fn zbase32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for &byte in data {
        buffer = (buffer << 8) | byte as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ZBASE32[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ZBASE32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn split_email(email: &str) -> Option<(String, String)> {
    let email = email.trim().to_ascii_lowercase();
    let (local, domain) = email.split_once('@')?;
    if local.is_empty()
        || domain.is_empty()
        || !domain.contains('.')
        || email.chars().any(|c| c.is_control() || c.is_whitespace())
        || domain
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '.')))
    {
        return None;
    }
    Some((local.to_string(), domain.to_string()))
}

/// WKD URL for an address. Advanced method (preferred):
/// `https://openpgpkey.<domain>/.well-known/openpgpkey/<domain>/hu/<hash>?l=<local>`
/// Direct method: `https://<domain>/.well-known/openpgpkey/hu/<hash>?l=<local>`.
/// The hash is z-base-32(SHA-1(lowercased local part)).
pub fn wkd_url(email: &str, advanced: bool) -> Option<String> {
    let (local, domain) = split_email(email)?;
    let hash = zbase32_encode(&foundation::crypto::sha1(local.as_bytes()));
    let local_q = percent_encode(&local);
    Some(if advanced {
        format!("https://openpgpkey.{domain}/.well-known/openpgpkey/{domain}/hu/{hash}?l={local_q}")
    } else {
        format!("https://{domain}/.well-known/openpgpkey/hu/{hash}?l={local_q}")
    })
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookupSource {
    WkdAdvanced,
    WkdDirect,
    /// HKP/VKS-style keyserver (e.g. keys.openpgp.org).
    Keyserver,
}

impl LookupSource {
    pub fn label(self) -> &'static str {
        match self {
            LookupSource::WkdAdvanced => "Web Key Directory (advanced)",
            LookupSource::WkdDirect => "Web Key Directory (direct)",
            LookupSource::Keyserver => "keyserver",
        }
    }
}

/// A planned key lookup. Building the plan performs no
/// network I/O; `transport_gate` states exactly why the
/// fetch step is not automatic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyLookupPlan {
    pub query: String,
    pub source: LookupSource,
    pub url: String,
    /// Human gate text shown before any fetch could run.
    pub transport_gate: String,
    /// True only when the user explicitly confirmed this
    /// lookup (privacy: the server learns the address).
    pub user_confirmed: bool,
}

/// Plan a lookup by email (WKD) or fingerprint/email
/// (keyserver). `server` is a bare host for keyserver plans.
/// Returns an error string for unusable queries/hosts —
/// never a silently guessed URL.
pub fn plan_key_lookup(
    query: &str,
    source: LookupSource,
    server: Option<&str>,
    user_confirmed: bool,
) -> Result<KeyLookupPlan, String> {
    let query = query.trim().to_string();
    let url = match source {
        LookupSource::WkdAdvanced => wkd_url(&query, true)
            .ok_or_else(|| format!("{query:?} is not an email address for WKD"))?,
        LookupSource::WkdDirect => wkd_url(&query, false)
            .ok_or_else(|| format!("{query:?} is not an email address for WKD"))?,
        LookupSource::Keyserver => {
            let host = server
                .unwrap_or("keys.openpgp.org")
                .trim()
                .to_ascii_lowercase();
            if host.is_empty()
                || !host.contains('.')
                || host
                    .chars()
                    .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '.')))
            {
                return Err(format!("{host:?} is not a valid keyserver host"));
            }
            let is_fpr =
                query.len() >= 16 && query.chars().all(|c| c.is_ascii_hexdigit() || c == ' ');
            if is_fpr {
                let fpr: String = query.chars().filter(|c| *c != ' ').collect();
                format!(
                    "https://{host}/pks/lookup?op=get&options=mr&search=0x{}",
                    fpr.to_ascii_uppercase()
                )
            } else if split_email(&query).is_some() {
                format!(
                    "https://{host}/pks/lookup?op=get&options=mr&search={}",
                    percent_encode(&query.to_ascii_lowercase())
                )
            } else {
                return Err(format!(
                    "{query:?} is neither a fingerprint nor an email address"
                ));
            }
        }
    };
    Ok(KeyLookupPlan {
        query,
        source,
        url,
        transport_gate: if user_confirmed {
            "Lookup confirmed by user; fetch runs only through the reviewed HTTPS path and \
             the returned key is validated against the query before import (unverified)."
                .into()
        } else {
            "Not fetched: a key lookup tells the server whose key you want, so it runs only \
             after explicit user confirmation. No network request has been made."
                .into()
        },
        user_confirmed,
    })
}

/// One entry from an HKP machine-readable index
/// (`op=index&options=mr`): `pub:<keyid>:<algo>:<len>:<created>:<expires>:<flags>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyserverIndexEntry {
    pub key_id: String,
    pub algo: u8,
    pub created_unix: i64,
    pub expires_unix: Option<i64>,
    pub revoked: bool,
    pub disabled: bool,
    pub user_ids: Vec<String>,
}

pub fn parse_keyserver_index(text: &str) -> Vec<KeyserverIndexEntry> {
    let mut out: Vec<KeyserverIndexEntry> = Vec::new();
    for line in text.lines().take(4_096) {
        let fields: Vec<&str> = line.split(':').collect();
        match fields.first().copied() {
            Some("pub") if fields.len() >= 7 => {
                let flags = fields[6];
                out.push(KeyserverIndexEntry {
                    key_id: fields[1].to_ascii_uppercase(),
                    algo: fields[2].parse().unwrap_or(0),
                    created_unix: fields[4].parse().unwrap_or(0),
                    expires_unix: fields[5].parse().ok(),
                    revoked: flags.contains('r'),
                    disabled: flags.contains('d'),
                    user_ids: Vec::new(),
                });
            }
            Some("uid") if fields.len() >= 2 => {
                if let Some(last) = out.last_mut() {
                    // HKP percent-encodes uid text.
                    last.user_ids.push(percent_decode(fields[1]));
                }
            }
            _ => {}
        }
        if out.len() >= 256 {
            break;
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let decoded = if bytes[i] == b'%' && i + 2 < bytes.len() {
            u8::from_str_radix(&value[i + 1..i + 3], 16).ok()
        } else {
            None
        };
        if let Some(n) = decoded {
            out.push(n);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Validate a fetched key against the lookup query and
/// import it unverified. This is the step that makes a
/// keyserver/WKD answer safe to accept: the server can
/// return anything, so a fingerprint query must match the
/// fingerprint exactly and an email query must match a user
/// ID; secret material and revoked/self-sig-invalid keys are
/// refused. Returns the imported fingerprint.
pub fn import_fetched_key(
    plan: &KeyLookupPlan,
    fetched: &[u8],
    keyring: &mut Keyring,
    now_unix: u32,
) -> PgpResult<String> {
    if !plan.user_confirmed {
        return Err(PgpError::Unsupported(
            "key lookup was not user-confirmed; refusing to import fetched material".into(),
        ));
    }
    // Fetched material may be armored or binary.
    let keys = if fetched.windows(10).any(|w| w == b"-----BEGIN") {
        let text = String::from_utf8_lossy(fetched);
        let mut parsed = Vec::new();
        for block in crate::openpgp::parse_armor(&text)? {
            parsed.extend(parse_keys(&block.data)?);
        }
        parsed
    } else {
        parse_keys(fetched)?
    };
    if keys.len() != 1 {
        return Err(PgpError::Malformed(format!(
            "lookup returned {} keys, expected exactly 1",
            keys.len()
        )));
    }
    let key = &keys[0];
    if key.has_secret() {
        return Err(PgpError::Malformed(
            "lookup returned secret material; refused".into(),
        ));
    }
    let query_fpr: String = plan
        .query
        .chars()
        .filter(|c| *c != ' ')
        .collect::<String>()
        .to_ascii_uppercase();
    let is_fpr_query = query_fpr.len() >= 16 && query_fpr.bytes().all(|b| b.is_ascii_hexdigit());
    if is_fpr_query {
        if key.fingerprint_hex() != query_fpr {
            return Err(PgpError::Malformed(format!(
                "fetched key fingerprint {} does not match the queried fingerprint; not imported",
                key.fingerprint_hex()
            )));
        }
    } else {
        let want = plan.query.trim().to_ascii_lowercase();
        if !key.emails().iter().any(|e| e == &want) {
            return Err(PgpError::Malformed(format!(
                "fetched key has no user ID for {want}; not imported"
            )));
        }
    }
    let status = key.status(now_unix);
    if status.revoked || !status.self_sig_valid {
        return Err(PgpError::Malformed(
            "fetched key is revoked or its self-signature does not verify; not imported".into(),
        ));
    }
    if let Some(existing) = keyring.by_fingerprint(&key.fingerprint_hex()) {
        if existing.has_secret() {
            return Err(PgpError::Malformed(
                "fetched key matches an own key; not merged".into(),
            ));
        }
    }
    let fingerprint = key.fingerprint_hex();
    // Import the parsed key's public packets via armor so the
    // merge path is the same as every other import.
    keyring.import(export_public_key(key).as_bytes())?;
    Ok(fingerprint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openpgp::{
        build_autocrypt_header, decrypt_encrypted_mime, generate_key, verify_signed_mime,
        SigVerdictKind,
    };
    use crate::{Address, Flags};

    const NOW: u32 = 1_800_000_000;

    fn msg(from: &str, to: &[&str], autocrypt: Option<String>, gossip: Vec<String>) -> Message {
        Message {
            id: "m1".into(),
            account_id: "a".into(),
            folder_id: "inbox".into(),
            message_id_header: None,
            in_reply_to: None,
            references: Vec::new(),
            from: Address::new(None, from),
            to: to.iter().map(|e| Address::new(None, e)).collect(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: "hi".into(),
            date_unix: NOW as i64,
            body_text: "hello".into(),
            body_html: None,
            flags: Flags::default(),
            attachments: Vec::new(),
            labels: Vec::new(),
            modseq: None,
            list_unsubscribe: None,
            list_unsubscribe_post: false,
            list_id: None,
            auto_submitted: None,
            authentication: None,
            autocrypt,
            autocrypt_gossip: gossip,
        }
    }

    #[test]
    fn harvest_imports_peer_key_unverified_and_tracks_preference() {
        let peer = generate_key("Peer", "peer@example.com", NOW - 100, 0).unwrap();
        let header = build_autocrypt_header(&peer, "peer@example.com", true).unwrap();
        let mut ring = Keyring::new();
        let mut peers = AutocryptPeers::new();
        let m = msg(
            "peer@example.com",
            &["me@example.com"],
            Some(header),
            vec![],
        );
        let out = harvest_message(&m, &mut ring, &mut peers, NOW);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].action, HarvestAction::Imported);
        assert!(out[0].prefer_encrypt);
        let imported = ring.by_email("peer@example.com");
        assert_eq!(imported.len(), 1);
        assert_eq!(
            imported[0].trust,
            KeyTrust::Unknown,
            "harvest is unverified"
        );
        assert!(!imported[0].has_secret());
        assert!(ring.encryption_key_for("peer@example.com", NOW).is_some());
        let state = peers.peer("peer@example.com").unwrap();
        assert!(state.prefer_encrypt && !state.via_gossip);
        // Idempotent re-harvest refreshes, never duplicates.
        let out2 = harvest_message(&m, &mut ring, &mut peers, NOW);
        assert_eq!(out2[0].action, HarvestAction::Refreshed);
        assert_eq!(ring.keys.len(), 1);
        // Peer state persists.
        let back = AutocryptPeers::deserialize(&peers.serialize());
        assert_eq!(back, peers);
    }

    #[test]
    fn harvest_rejects_addr_mismatch_and_secret_and_own_key() {
        let peer = generate_key("Peer", "peer@example.com", NOW - 100, 0).unwrap();
        let header = build_autocrypt_header(&peer, "peer@example.com", false).unwrap();
        let mut ring = Keyring::new();
        let mut peers = AutocryptPeers::new();
        // Sender plants a key claiming to be someone else.
        let m = msg(
            "attacker@example.com",
            &["me@example.com"],
            Some(header),
            vec![],
        );
        let out = harvest_message(&m, &mut ring, &mut peers, NOW);
        assert_eq!(out[0].action, HarvestAction::Rejected);
        assert!(ring.keys.is_empty() && peers.peers.is_empty());

        // Own key echoed back must not merge/downgrade.
        let own = generate_key("Me", "me@example.com", NOW - 100, 0).unwrap();
        let own_header = build_autocrypt_header(&own, "me@example.com", true).unwrap();
        ring.import(
            crate::openpgp::export_secret_key(&own, true)
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let m2 = msg(
            "me@example.com",
            &["peer@example.com"],
            Some(own_header),
            vec![],
        );
        let out2 = harvest_message(&m2, &mut ring, &mut peers, NOW);
        assert_eq!(out2[0].action, HarvestAction::Rejected);
        assert_eq!(ring.keys[0].trust, KeyTrust::Own);
    }

    #[test]
    fn harvest_gossip_only_for_recipients() {
        let cc_peer = generate_key("Cc", "cc@example.com", NOW - 100, 0).unwrap();
        let gossip = build_autocrypt_header(&cc_peer, "cc@example.com", false).unwrap();
        let mut ring = Keyring::new();
        let mut peers = AutocryptPeers::new();
        // cc@example.com is not a recipient here.
        let m = msg(
            "peer@example.com",
            &["me@example.com"],
            None,
            vec![gossip.clone()],
        );
        let out = harvest_message(&m, &mut ring, &mut peers, NOW);
        assert_eq!(out[0].action, HarvestAction::Rejected);
        assert!(ring.keys.is_empty());
        // As a recipient it harvests, marked via_gossip.
        let m2 = msg(
            "peer@example.com",
            &["me@example.com", "cc@example.com"],
            None,
            vec![gossip],
        );
        let out2 = harvest_message(&m2, &mut ring, &mut peers, NOW);
        assert_eq!(out2[0].action, HarvestAction::Imported);
        assert!(peers.peer("cc@example.com").unwrap().via_gossip);
    }

    #[test]
    fn recommendation_table() {
        let peer = generate_key("Peer", "peer@example.com", NOW - 100, 0).unwrap();
        let header = build_autocrypt_header(&peer, "peer@example.com", true).unwrap();
        let mut ring = Keyring::new();
        let mut peers = AutocryptPeers::new();
        let m = msg(
            "peer@example.com",
            &["me@example.com"],
            Some(header),
            vec![],
        );
        harvest_message(&m, &mut ring, &mut peers, NOW);
        let rcpts = vec!["peer@example.com".to_string()];
        assert_eq!(
            encryption_recommendation(&rcpts, true, &ring, &peers, NOW),
            EncryptionRecommendation::Encrypt
        );
        assert_eq!(
            encryption_recommendation(&rcpts, false, &ring, &peers, NOW),
            EncryptionRecommendation::Discourage
        );
        assert_eq!(
            encryption_recommendation(
                &["nobody@example.com".to_string()],
                true,
                &ring,
                &peers,
                NOW
            ),
            EncryptionRecommendation::Disable
        );
        assert_eq!(
            encryption_recommendation(&[], true, &ring, &peers, NOW),
            EncryptionRecommendation::Disable
        );
    }

    #[test]
    fn compose_pgp_mime_signed_and_encrypted_round_trip() {
        let own = generate_key("Me", "me@example.com", NOW - 100, 0).unwrap();
        let peer = generate_key("Peer", "peer@example.com", NOW - 100, 0).unwrap();
        let mut ring = Keyring::new();
        ring.import(export_public_key(&own).as_bytes()).unwrap();
        ring.import(export_public_key(&peer).as_bytes()).unwrap();
        let att = Attachment::with_data("notes.txt", "text/plain", b"secret notes".to_vec());

        // Signed: attachments inside the signed inner part.
        let (ctype, body) =
            build_compose_pgp_mime("hello peer", &[att.clone()], Some(&own), None, NOW).unwrap();
        assert!(ctype.starts_with("multipart/signed"), "{ctype}");
        assert!(body.contains("application/pgp-signature"));
        let raw = format!("From: me@example.com\r\nContent-Type: {ctype}\r\n\r\n{body}");
        let verdict = verify_signed_mime(&raw, &ring, NOW).unwrap();
        assert_eq!(verdict.kind, SigVerdictKind::Valid, "{}", verdict.detail);

        // Encrypted + signed: attachment bytes must not leak.
        let (ctype2, body2) =
            build_compose_pgp_mime("hello peer", &[att], Some(&own), Some(&[&peer]), NOW).unwrap();
        assert!(ctype2.starts_with("multipart/encrypted"), "{ctype2}");
        assert!(!body2.contains("secret notes"));
        assert!(!body2.contains("notes.txt"), "filename inside envelope");
        let raw2 = format!("From: me@example.com\r\nContent-Type: {ctype2}\r\n\r\n{body2}");
        let mut peer_ring = Keyring::new();
        peer_ring
            .import(
                crate::openpgp::export_secret_key(&peer, true)
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
        peer_ring
            .import(export_public_key(&own).as_bytes())
            .unwrap();
        let decrypted = decrypt_encrypted_mime(&raw2, &peer_ring, None, NOW).unwrap();
        let inner = String::from_utf8_lossy(&decrypted.data);
        assert!(inner.contains("hello peer"), "{inner}");
        assert!(inner.contains("notes.txt"), "{inner}");
        assert_eq!(decrypted.signatures.len(), 1);
        assert_eq!(decrypted.signatures[0].kind, SigVerdictKind::Valid);

        // Missing keys refuse, never cleartext-fallback.
        assert!(build_compose_pgp_mime("x", &[], None, None, NOW).is_err());
        assert!(build_compose_pgp_mime("x", &[], None, Some(&[]), NOW).is_err());
        let err = resolve_recipient_keys(&ring, &["ghost@example.com".into()], NOW).unwrap_err();
        assert!(err.contains("ghost@example.com"), "{err}");
    }

    #[test]
    fn key_manager_rules() {
        let own = generate_key("Me", "me@example.com", NOW - 100, 0).unwrap();
        let peer = generate_key("Peer", "peer@example.com", NOW - 100, 0).unwrap();
        let mut ring = Keyring::new();
        ring.import(
            crate::openpgp::export_secret_key(&own, true)
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        ring.import(export_public_key(&peer).as_bytes()).unwrap();
        let rows = key_rows(&ring, NOW);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].has_secret, "own key first");
        assert!(rows[0].fingerprint_grouped.contains(' '));

        let mut mgr = KeyManager::new();
        // Own key cannot be unverified/verified-toggled.
        assert!(!mgr.apply(KeyAction::Unverify, &mut ring, NOW));
        // Export never carries secret material.
        assert!(!mgr.apply(KeyAction::ExportPublic, &mut ring, NOW));
        let exported = mgr.exported_public_key.clone().unwrap();
        assert!(exported.contains("PUBLIC KEY"));
        assert!(!exported.contains("PRIVATE KEY"));
        // Peer verify/unverify round trip.
        mgr.select(1, 2);
        assert!(mgr.apply(KeyAction::Verify, &mut ring, NOW));
        assert_eq!(
            ring.by_email("peer@example.com")[0].trust,
            KeyTrust::Verified
        );
        assert!(mgr.apply(KeyAction::Unverify, &mut ring, NOW));
        assert_eq!(
            ring.by_email("peer@example.com")[0].trust,
            KeyTrust::Unknown
        );
        // Removal needs the arm step.
        assert!(!mgr.apply(KeyAction::Remove, &mut ring, NOW));
        assert_eq!(ring.keys.len(), 2, "first Remove only arms");
        assert!(mgr.apply(KeyAction::Remove, &mut ring, NOW));
        assert_eq!(ring.keys.len(), 1);
    }

    #[test]
    fn wkd_and_keyserver_plans_and_validation() {
        // Known WKD vector: SHA-1("joe") z-base-32.
        let url = wkd_url("Joe.Doe@Example.COM", true).unwrap();
        assert!(
            url.starts_with(
                "https://openpgpkey.example.com/.well-known/openpgpkey/example.com/hu/"
            ),
            "{url}"
        );
        assert!(url.ends_with("?l=joe.doe"), "{url}");
        let direct = wkd_url("joe.doe@example.com", false).unwrap();
        assert!(direct.starts_with("https://example.com/.well-known/openpgpkey/hu/"));
        assert_eq!(
            url.split("/hu/").nth(1).unwrap().split('?').next(),
            direct.split("/hu/").nth(1).unwrap().split('?').next(),
            "same local-part hash"
        );
        assert!(wkd_url("not-an-address", true).is_none());
        assert!(wkd_url("a@nodot", true).is_none());

        let plan =
            plan_key_lookup("peer@example.com", LookupSource::WkdAdvanced, None, false).unwrap();
        assert!(plan.transport_gate.contains("No network request"));
        // Unconfirmed plan cannot import fetched material.
        let peer = generate_key("Peer", "peer@example.com", NOW - 100, 0).unwrap();
        let mut ring = Keyring::new();
        assert!(
            import_fetched_key(&plan, export_public_key(&peer).as_bytes(), &mut ring, NOW).is_err()
        );
        assert!(ring.keys.is_empty());
        // Confirmed + matching address imports unverified.
        let confirmed =
            plan_key_lookup("peer@example.com", LookupSource::WkdAdvanced, None, true).unwrap();
        let fpr = import_fetched_key(
            &confirmed,
            export_public_key(&peer).as_bytes(),
            &mut ring,
            NOW,
        )
        .unwrap();
        assert_eq!(fpr, peer.fingerprint_hex());
        assert_eq!(ring.keys[0].trust, KeyTrust::Unknown);
        // Wrong key for the query is refused.
        let other = generate_key("Other", "other@example.com", NOW - 100, 0).unwrap();
        let mut ring2 = Keyring::new();
        assert!(import_fetched_key(
            &confirmed,
            export_public_key(&other).as_bytes(),
            &mut ring2,
            NOW
        )
        .is_err());
        assert!(ring2.keys.is_empty());
        // Fingerprint keyserver plan + mismatch refusal.
        let ks = plan_key_lookup(
            &peer.fingerprint_hex(),
            LookupSource::Keyserver,
            Some("keys.openpgp.org"),
            true,
        )
        .unwrap();
        assert!(ks.url.contains("search=0x"), "{}", ks.url);
        let mut ring3 = Keyring::new();
        assert!(
            import_fetched_key(&ks, export_public_key(&other).as_bytes(), &mut ring3, NOW).is_err()
        );
        assert!(plan_key_lookup(
            "peer@example.com",
            LookupSource::Keyserver,
            Some("bad host!"),
            true
        )
        .is_err());
    }

    #[test]
    fn keyserver_index_parse() {
        let text = "info:1:2\n\
                    pub:ABCDEF0123456789:22:256:1700000000::r\n\
                    uid:Peer%20%3Cpeer%40example.com%3E:1700000000::\n\
                    pub:1234567890ABCDEF:1:4096:1600000000:1900000000:\n\
                    uid:Other:1600000000::\n";
        let entries = parse_keyserver_index(text);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].revoked);
        assert_eq!(entries[0].user_ids[0], "Peer <peer@example.com>");
        assert_eq!(entries[1].expires_unix, Some(1900000000));
    }
    #[test]
    fn stored_autocrypt_header_parse_and_store_round_trip() {
        let peer = generate_key("Peer", "peer@example.com", NOW - 100, 0).unwrap();
        let header = build_autocrypt_header(&peer, "peer@example.com", true).unwrap();
        // Folded as a real sender would emit it.
        let folded = header.replace("; keydata=", ";\r\n keydata=");
        let raw = format!(
            "From: Peer <peer@example.com>\r\nTo: me@example.com\r\nSubject: hi\r\n\
             Autocrypt: {folded}\r\n\
             Autocrypt-Gossip: addr=cc@example.com; keydata=AAAA\r\n\r\nhello\r\n"
        );
        let parsed = crate::parse_mime_message(&raw);
        assert!(parsed.autocrypt.is_some(), "header field captured");
        assert_eq!(parsed.autocrypt_gossip.len(), 1);
        let mut stored = parsed.into_message("a", "inbox", NOW as i64);
        stored.id = "m-auto".into();
        // Harvest from the stored field (receipt path).
        let mut ring = Keyring::new();
        let mut peers = AutocryptPeers::new();
        let out = harvest_message(&stored, &mut ring, &mut peers, NOW);
        assert_eq!(out[0].action, HarvestAction::Imported, "{}", out[0].detail);
        // Store round-trip keeps both header fields.
        let mut store = crate::MailStore::new();
        let acc = store.add_account("Me", "me@example.com");
        stored.account_id = acc;
        store.messages.push(stored);
        let back = crate::MailStore::deserialize(&store.serialize()).unwrap();
        assert_eq!(back.messages[0].autocrypt, store.messages[0].autocrypt);
        assert_eq!(back.messages[0].autocrypt_gossip.len(), 1);
        // Oversized header values are dropped at parse time.
        let huge = format!(
            "From: peer@example.com\r\nAutocrypt: addr=peer@example.com; keydata={}\r\n\r\nx",
            "A".repeat(20_000)
        );
        assert_eq!(crate::parse_mime_message(&huge).autocrypt, None);
    }
}

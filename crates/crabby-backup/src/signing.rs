//! Signed snapshot manifests (Leap-23).
//!
//! Until now manifests were only digest-chained: tamper-evident
//! against a partial rewrite, but a writer who rewrites every
//! manifest (and recomputes every parent digest) defeats the
//! chain, because nothing binds a manifest to a key the writer
//! does not hold. This module adds that binding: an Ed25519
//! signature sidecar (`manifest.sig`) next to `manifest.txt`,
//! signed over a domain-separated message naming the job, the
//! snapshot, and the SHA-256 of the exact manifest bytes.
//!
//! Honest scope:
//! - Signing is explicit (`--sign-manifest` /
//!   `--sign-all-manifests` CLI with a seed file), or
//!   configured per job (Leap-25): a jobs-file
//!   `signing-key-file <path>` line makes every backup of
//!   that job sign its manifest before the snapshot lands,
//!   failing the run before ingest when the key file is
//!   unreadable. `--generate-signing-key <path>` creates a
//!   seed file (owner-only on Unix, never overwriting).
//!   There is still no key-rotation UI; rotation is
//!   generate + re-sign + trust the new key.
//! - The seed never passes through the agent facade (it would
//!   land in audit trails); the agent gets a read-only
//!   verification verb only. Seed files are 64 hex chars, read
//!   bounded, symlinks refused.
//! - Verification distinguishes unsigned / signed-and-trusted /
//!   signed-by-an-untrusted-key / invalid (tampered manifest,
//!   spliced sidecar from another snapshot or job, malformed
//!   sidecar, bad signature). With no trusted keys configured a
//!   valid signature is reported as untrusted, never as trusted:
//!   a signature by an unknown key proves only self-consistency.
//! - The signature covers the manifest bytes, which name every
//!   chunk hash, so a verified manifest plus the existing
//!   re-hash verify binds the snapshot contents to the key.
//!   It does not encrypt anything; `.crabenc` stays the
//!   confidentiality layer.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use foundation::crypto::sha256;
use foundation::verify::{ed25519_public_key, sign_ed25519, verify_ed25519};

use crate::{hex, list_snapshots, read_manifest_text, BackupError, BackupJob, Result};

pub const SIGNATURE_NAME: &str = "manifest.sig";
const SIG_HEADER: &str = "crabby-backup-manifest-sig v1";
const DOMAIN: &[u8] = b"crabby-backup manifest signature v1\0";
/// Sidecars are tiny; anything larger is not one of ours.
pub const MAX_SIGNATURE_BYTES: u64 = 4096;
/// Seed/public-key files are one hex line; bound the read.
pub const MAX_KEY_FILE_BYTES: u64 = 4096;
/// Most trusted keys one verification accepts (a keyring, not a
/// phone book).
pub const MAX_TRUSTED_KEYS: usize = 64;

fn invalid<T>(msg: impl Into<String>) -> Result<T> {
    Err(BackupError::Invalid(msg.into()))
}

/// Short stable fingerprint of a public key (first 8 bytes of
/// its SHA-256, hex). Display only; trust is by full key.
pub fn key_id(public_key: &[u8; 32]) -> String {
    hex(&sha256(public_key)[..8])
}

pub fn parse_hex_32(text: &str, what: &str) -> Result<[u8; 32]> {
    let t = text.trim();
    if t.len() != 64 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return invalid(format!("{what} must be exactly 64 hex characters"));
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&t[i * 2..i * 2 + 2], 16)
            .map_err(|_| BackupError::Invalid(format!("{what} is not valid hex")))?;
    }
    Ok(out)
}

fn read_key_file(path: &Path, what: &str) -> Result<[u8; 32]> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| BackupError::NotFound(format!("{what} file {}: {e}", path.display())))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return invalid(format!(
            "{what} file {} is not a regular file (symlinks refused)",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_KEY_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_KEY_FILE_BYTES {
        return invalid(format!("{what} file {} is too large", path.display()));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| BackupError::Invalid(format!("{what} file is not UTF-8")))?;
    // First non-empty, non-comment line is the key, so a seed
    // file can carry a human label above it.
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        return parse_hex_32(line, what);
    }
    invalid(format!("{what} file {} holds no key line", path.display()))
}

/// Load a signing seed (32 bytes hex) from a file. The seed is
/// the private key material; keep the file owner-only and out
/// of the backup destination.
pub fn load_signing_seed(path: &Path) -> Result<[u8; 32]> {
    read_key_file(path, "signing seed")
}

/// Load a trusted public key (32 bytes hex) from a file.
pub fn load_public_key(path: &Path) -> Result<[u8; 32]> {
    read_key_file(path, "public key")
}

fn signed_message(job_id: &str, snapshot_id: &str, manifest_sha256: &[u8; 32]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(DOMAIN.len() + job_id.len() + snapshot_id.len() + 34);
    msg.extend_from_slice(DOMAIN);
    msg.extend_from_slice(job_id.as_bytes());
    msg.push(0);
    msg.extend_from_slice(snapshot_id.as_bytes());
    msg.push(0);
    msg.extend_from_slice(manifest_sha256);
    msg
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestSignature {
    pub job_id: String,
    pub snapshot_id: String,
    pub manifest_sha256: String,
    pub public_key: [u8; 32],
    pub signature: [u8; 64],
    pub signed_unix: u64,
}

impl ManifestSignature {
    pub fn key_id(&self) -> String {
        key_id(&self.public_key)
    }
    pub fn to_text(&self) -> String {
        format!(
            "{SIG_HEADER}\njob\t{}\nsnapshot\t{}\nmanifest-sha256\t{}\npublic-key\t{}\nkey-id\t{}\nsigned-unix\t{}\nsignature\t{}\n",
            self.job_id,
            self.snapshot_id,
            self.manifest_sha256,
            hex(&self.public_key),
            self.key_id(),
            self.signed_unix,
            hex(&self.signature),
        )
    }
    pub fn from_text(text: &str) -> Result<Self> {
        let mut lines = text.lines();
        if lines.next() != Some(SIG_HEADER) {
            return invalid("signature sidecar header is not crabby-backup-manifest-sig v1");
        }
        let (mut job, mut snap, mut digest, mut pubkey, mut kid, mut when, mut sig) =
            (None, None, None, None, None, None, None);
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let (k, v) = line
                .split_once('\t')
                .ok_or_else(|| BackupError::Invalid(format!("bad signature line {line:?}")))?;
            let slot = match k {
                "job" => &mut job,
                "snapshot" => &mut snap,
                "manifest-sha256" => &mut digest,
                "public-key" => &mut pubkey,
                "key-id" => &mut kid,
                "signed-unix" => &mut when,
                "signature" => &mut sig,
                other => return invalid(format!("unknown signature field {other:?}")),
            };
            if slot.is_some() {
                return invalid(format!("duplicate signature field {k:?}"));
            }
            *slot = Some(v.to_string());
        }
        let need = |v: Option<String>, name: &str| {
            v.ok_or_else(|| BackupError::Invalid(format!("signature sidecar missing {name}")))
        };
        let job_id = need(job, "job")?;
        let snapshot_id = need(snap, "snapshot")?;
        let manifest_sha256 = need(digest, "manifest-sha256")?.to_ascii_lowercase();
        if !crate::is_sha256_hex(&manifest_sha256) {
            return invalid("signature manifest-sha256 is not 64 hex digits");
        }
        let public_key = parse_hex_32(&need(pubkey, "public-key")?, "public key")?;
        if need(kid, "key-id")? != key_id(&public_key) {
            return invalid("signature key-id does not match its public key");
        }
        let signed_unix: u64 = need(when, "signed-unix")?
            .parse()
            .map_err(|_| BackupError::Invalid("signature signed-unix is not a number".into()))?;
        let sig_hex = need(sig, "signature")?;
        if sig_hex.len() != 128 || !sig_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return invalid("signature must be exactly 128 hex characters");
        }
        let mut signature = [0u8; 64];
        for i in 0..64 {
            signature[i] = u8::from_str_radix(&sig_hex[i * 2..i * 2 + 2], 16)
                .map_err(|_| BackupError::Invalid("signature is not valid hex".into()))?;
        }
        if job_id.is_empty() || snapshot_id.is_empty() {
            return invalid("signature job/snapshot must not be empty");
        }
        Ok(Self {
            job_id,
            snapshot_id,
            manifest_sha256,
            public_key,
            signature,
            signed_unix,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SignatureVerdict {
    /// No sidecar: digest chain only, as before Leap-23.
    #[default]
    Unsigned,
    /// Valid signature by a configured trusted key.
    Trusted { key_id: String, signed_unix: u64 },
    /// Valid signature, but the key is not in the trusted set
    /// (or no trusted set was configured).
    Untrusted { key_id: String, signed_unix: u64 },
    /// Sidecar present but does not bind this manifest: tamper,
    /// splice, or corruption. The reason names which.
    Invalid(String),
}

impl SignatureVerdict {
    pub fn label(&self) -> String {
        match self {
            SignatureVerdict::Unsigned => "unsigned".into(),
            SignatureVerdict::Trusted { key_id, .. } => {
                format!("signed, trusted key {key_id}")
            }
            SignatureVerdict::Untrusted { key_id, .. } => {
                format!("signed by untrusted key {key_id}")
            }
            SignatureVerdict::Invalid(why) => format!("INVALID signature: {why}"),
        }
    }
    pub fn is_trusted(&self) -> bool {
        matches!(self, SignatureVerdict::Trusted { .. })
    }
}

fn refuse_symlink_dir(dir: &Path, what: &str) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
            invalid(format!("{what} {} is not a real directory", dir.display()))
        }
        Ok(_) => Ok(()),
        Err(e) => Err(BackupError::NotFound(format!(
            "{what} {}: {e}",
            dir.display()
        ))),
    }
}

/// Sign one snapshot's manifest. The manifest must parse and
/// belong to `job_id`; the sidecar is written atomically
/// (temp + rename, fsynced) and a symlinked sidecar path is
/// refused rather than followed. Re-signing replaces the
/// sidecar (key rotation is re-sign + trust the new key).
pub fn sign_manifest(
    snapshot_dir: &Path,
    job_id: &str,
    seed: &[u8; 32],
    signed_unix: u64,
) -> Result<ManifestSignature> {
    refuse_symlink_dir(snapshot_dir, "snapshot")?;
    let text = read_manifest_text(snapshot_dir)?;
    let manifest = crate::SnapshotManifest::from_text(&text)?;
    if manifest.job_id != job_id {
        return invalid(format!(
            "manifest belongs to job {:?}, not {job_id:?}; refusing to sign",
            manifest.job_id
        ));
    }
    let digest = sha256(text.as_bytes());
    let public_key = ed25519_public_key(seed);
    let signature = sign_ed25519(
        seed,
        &signed_message(job_id, &manifest.snapshot_id, &digest),
    );
    let sig = ManifestSignature {
        job_id: job_id.to_string(),
        snapshot_id: manifest.snapshot_id.clone(),
        manifest_sha256: hex(&digest),
        public_key,
        signature,
        signed_unix,
    };
    let target = snapshot_dir.join(SIGNATURE_NAME);
    if let Ok(m) = fs::symlink_metadata(&target) {
        if m.file_type().is_symlink() || !m.is_file() {
            return invalid(format!(
                "{} is not a regular file; refusing to replace it",
                target.display()
            ));
        }
    }
    let tmp = snapshot_dir.join(".manifest.sig.tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(sig.to_text().as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &target)?;
    Ok(sig)
}

/// Load a snapshot's exact `manifest.sig` text, if present
/// (Leap-24: bundle export carries these exact bytes).
/// Symlinked/oversized/non-UTF-8 sidecars are refused, never
/// followed or truncated.
pub fn load_signature_text(snapshot_dir: &Path) -> Result<Option<String>> {
    let path = snapshot_dir.join(SIGNATURE_NAME);
    let meta = match fs::symlink_metadata(&path) {
        Err(_) => return Ok(None),
        Ok(m) => m,
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return invalid("manifest.sig is not a regular file");
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)?
        .take(MAX_SIGNATURE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SIGNATURE_BYTES {
        return invalid("manifest.sig is oversized");
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| BackupError::Invalid("manifest.sig is not UTF-8".into()))
}

/// Verify a sidecar's exact text against exact manifest bytes
/// (Leap-24: the same check for a snapshot directory and for
/// a signature record inside a `.crabbundle`, so a bundle
/// cannot claim a weaker verdict than the snapshot would).
/// `None` is unsigned; with no trusted keys a valid signature
/// is untrusted, never trusted.
pub fn verify_signature_text(
    manifest_text: &str,
    signature_text: Option<&str>,
    trusted: &[[u8; 32]],
) -> SignatureVerdict {
    if trusted.len() > MAX_TRUSTED_KEYS {
        return SignatureVerdict::Invalid(format!(
            "more than {MAX_TRUSTED_KEYS} trusted keys configured"
        ));
    }
    let Some(text) = signature_text else {
        return SignatureVerdict::Unsigned;
    };
    if text.len() as u64 > MAX_SIGNATURE_BYTES {
        return SignatureVerdict::Invalid("manifest.sig is oversized".into());
    }
    let sig = match ManifestSignature::from_text(text) {
        Ok(s) => s,
        Err(e) => return SignatureVerdict::Invalid(e.to_string()),
    };
    let manifest = match crate::SnapshotManifest::from_text(manifest_text) {
        Ok(m) => m,
        Err(e) => return SignatureVerdict::Invalid(format!("manifest unparseable: {e}")),
    };
    if sig.job_id != manifest.job_id {
        return SignatureVerdict::Invalid(format!(
            "sidecar is for job {:?}, manifest is job {:?} (spliced sidecar)",
            sig.job_id, manifest.job_id
        ));
    }
    if sig.snapshot_id != manifest.snapshot_id {
        return SignatureVerdict::Invalid(format!(
            "sidecar is for snapshot {:?}, manifest is {:?} (spliced sidecar)",
            sig.snapshot_id, manifest.snapshot_id
        ));
    }
    let digest = sha256(manifest_text.as_bytes());
    if sig.manifest_sha256 != hex(&digest) {
        return SignatureVerdict::Invalid(
            "manifest bytes changed since signing (digest mismatch)".into(),
        );
    }
    let msg = signed_message(&sig.job_id, &sig.snapshot_id, &digest);
    if !verify_ed25519(&sig.public_key, &msg, &sig.signature) {
        return SignatureVerdict::Invalid("Ed25519 signature does not verify".into());
    }
    if trusted.contains(&sig.public_key) {
        SignatureVerdict::Trusted {
            key_id: sig.key_id(),
            signed_unix: sig.signed_unix,
        }
    } else {
        SignatureVerdict::Untrusted {
            key_id: sig.key_id(),
            signed_unix: sig.signed_unix,
        }
    }
}

/// Verify one snapshot's sidecar against its manifest bytes
/// and the trusted key set.
pub fn verify_manifest_signature(snapshot_dir: &Path, trusted: &[[u8; 32]]) -> SignatureVerdict {
    let text = match load_signature_text(snapshot_dir) {
        Ok(t) => t,
        Err(e) => return SignatureVerdict::Invalid(e.to_string()),
    };
    if text.is_none() {
        // Preserve the oversized-trusted-set verdict even for
        // unsigned snapshots (verify_signature_text checks it).
        return verify_signature_text("", None, trusted);
    }
    let manifest_text = match read_manifest_text(snapshot_dir) {
        Ok(t) => t,
        Err(e) => return SignatureVerdict::Invalid(format!("manifest unreadable: {e}")),
    };
    verify_signature_text(&manifest_text, text.as_deref(), trusted)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignatureReport {
    /// (snapshot id, verdict), oldest first.
    pub rows: Vec<(String, SignatureVerdict)>,
    pub trusted: usize,
    pub untrusted: usize,
    pub unsigned: usize,
    pub invalid: usize,
    /// Parent-digest chain breaks found while walking (a child
    /// whose recorded parent digest does not match the parent
    /// manifest on disk, or whose parent is missing while a
    /// digest is recorded).
    pub chain_breaks: Vec<String>,
}

impl SignatureReport {
    /// Everything present is trusted and the chain is intact.
    /// Unsigned snapshots make this false only under
    /// `require_signed`; invalid/untrusted/chain breaks always do.
    pub fn ok(&self, require_signed: bool) -> bool {
        self.invalid == 0
            && self.untrusted == 0
            && self.chain_breaks.is_empty()
            && (!require_signed || self.unsigned == 0)
            && !self.rows.is_empty()
    }
    pub fn summary(&self) -> String {
        format!(
            "{} snapshot(s): {} trusted, {} untrusted, {} unsigned, {} invalid, {} chain break(s)",
            self.rows.len(),
            self.trusted,
            self.untrusted,
            self.unsigned,
            self.invalid,
            self.chain_breaks.len()
        )
    }
    pub fn report_text(&self) -> String {
        let mut out = String::new();
        for (id, verdict) in &self.rows {
            out.push_str(&format!("{id}: {}\n", verdict.label()));
        }
        for b in &self.chain_breaks {
            out.push_str(&format!("chain break: {b}\n"));
        }
        out.push_str(&format!("{}\n", self.summary()));
        out
    }
}

/// Verify every snapshot of a job: sidecars plus the parent
/// digest chain, oldest first.
pub fn verify_job_signatures(job: &BackupJob, trusted: &[[u8; 32]]) -> SignatureReport {
    let snaps = list_snapshots(job);
    let mut report = SignatureReport::default();
    let mut prev: Option<(String, String)> = None; // (id, manifest digest hex)
    for snap in &snaps {
        let verdict = verify_manifest_signature(&snap.dir, trusted);
        match &verdict {
            SignatureVerdict::Trusted { .. } => report.trusted += 1,
            SignatureVerdict::Untrusted { .. } => report.untrusted += 1,
            SignatureVerdict::Unsigned => report.unsigned += 1,
            SignatureVerdict::Invalid(_) => report.invalid += 1,
        }
        report.rows.push((snap.id.clone(), verdict));
        if let Some(recorded) = &snap.manifest.parent_manifest_sha256 {
            match &prev {
                Some((pid, pdigest)) => {
                    if snap.manifest.parent_id.as_deref() != Some(pid.as_str())
                        || recorded != pdigest
                    {
                        report.chain_breaks.push(format!(
                            "{} records parent {:?} digest {}…, previous snapshot is {} digest {}…",
                            snap.id,
                            snap.manifest.parent_id,
                            &recorded[..8.min(recorded.len())],
                            pid,
                            &pdigest[..8]
                        ));
                    }
                }
                None => report.chain_breaks.push(format!(
                    "{} records a parent digest but no earlier snapshot is present",
                    snap.id
                )),
            }
        }
        let digest = read_manifest_text(&snap.dir)
            .map(|t| hex(&sha256(t.as_bytes())))
            .unwrap_or_default();
        prev = Some((snap.id.clone(), digest));
    }
    report
}

/// Sign every snapshot of a job (oldest first). Returns the
/// signatures written; stops at the first failure, naming the
/// snapshot, with earlier sidecars already in place.
pub fn sign_all_manifests(
    job: &BackupJob,
    seed: &[u8; 32],
    signed_unix: u64,
) -> Result<Vec<ManifestSignature>> {
    let snaps = list_snapshots(job);
    if snaps.is_empty() {
        return invalid(format!("job {:?} has no snapshots to sign", job.id));
    }
    let mut out = Vec::new();
    for snap in &snaps {
        let sig = sign_manifest(&snap.dir, &job.id, seed, signed_unix)
            .map_err(|e| BackupError::Invalid(format!("signing snapshot {}: {e}", snap.id)))?;
        out.push(sig);
    }
    Ok(out)
}

pub fn signature_path(snapshot_dir: &Path) -> PathBuf {
    snapshot_dir.join(SIGNATURE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{run_backup, Retention, Schedule};

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-backup-sign-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn job_with_snapshots(tag: &str, runs: usize) -> (PathBuf, BackupJob) {
        let root = tempdir(tag);
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        let mut job = BackupJob::new("Sign Job", vec![src.clone()], root.join("dest"));
        job.schedule = Schedule::Manual;
        job.retention = Retention::default();
        for i in 0..runs {
            fs::write(src.join("a.txt"), format!("version {i}")).unwrap();
            run_backup(&job, 1_700_000_000 + i as u64 * 3600).unwrap();
        }
        (root, job)
    }

    const SEED: [u8; 32] = [7u8; 32];

    #[test]
    fn sign_then_verify_trusted_untrusted_unsigned() {
        let (root, job) = job_with_snapshots("basic", 2);
        let snaps = list_snapshots(&job);
        assert_eq!(snaps.len(), 2);
        // Unsigned before signing.
        let report = verify_job_signatures(&job, &[]);
        assert_eq!(report.unsigned, 2);
        assert!(report.ok(false));
        assert!(!report.ok(true));
        let sigs = sign_all_manifests(&job, &SEED, 1_700_100_000).unwrap();
        assert_eq!(sigs.len(), 2);
        let pubkey = ed25519_public_key(&SEED);
        assert_eq!(sigs[0].public_key, pubkey);
        // No trusted set: valid but untrusted, never trusted.
        let report = verify_job_signatures(&job, &[]);
        assert_eq!(report.untrusted, 2);
        assert!(!report.ok(false));
        // Trusted set: all trusted, chain intact.
        let report = verify_job_signatures(&job, &[pubkey]);
        assert_eq!(report.trusted, 2);
        assert!(report.chain_breaks.is_empty(), "{:?}", report.chain_breaks);
        assert!(report.ok(true));
        assert!(report.report_text().contains("trusted key"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn tampered_manifest_and_spliced_sidecar_are_invalid() {
        let (root, job) = job_with_snapshots("tamper", 2);
        sign_all_manifests(&job, &SEED, 1).unwrap();
        let snaps = list_snapshots(&job);
        let pubkey = ed25519_public_key(&SEED);
        // Splice: copy snapshot 1's sidecar onto snapshot 2.
        fs::copy(
            snaps[0].dir.join(SIGNATURE_NAME),
            snaps[1].dir.join(SIGNATURE_NAME),
        )
        .unwrap();
        match verify_manifest_signature(&snaps[1].dir, &[pubkey]) {
            SignatureVerdict::Invalid(why) => assert!(why.contains("spliced"), "{why}"),
            other => panic!("expected invalid splice, got {other:?}"),
        }
        // Tamper: re-sign 2, then edit its manifest bytes.
        sign_manifest(&snaps[1].dir, &job.id, &SEED, 2).unwrap();
        let mpath = snaps[1].dir.join(crate::MANIFEST_NAME);
        let mut text = fs::read_to_string(&mpath).unwrap();
        text.push_str("# hand edit\n");
        fs::write(&mpath, text).unwrap();
        match verify_manifest_signature(&snaps[1].dir, &[pubkey]) {
            SignatureVerdict::Invalid(why) => {
                assert!(
                    why.contains("digest") || why.contains("unparseable"),
                    "{why}"
                )
            }
            other => panic!("expected invalid tamper, got {other:?}"),
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn wrong_key_and_forged_signature_are_not_trusted() {
        let (root, job) = job_with_snapshots("wrongkey", 1);
        sign_all_manifests(&job, &SEED, 1).unwrap();
        let snaps = list_snapshots(&job);
        let other = ed25519_public_key(&[9u8; 32]);
        assert!(matches!(
            verify_manifest_signature(&snaps[0].dir, &[other]),
            SignatureVerdict::Untrusted { .. }
        ));
        // Forge: flip a signature hex digit in the sidecar.
        let path = snaps[0].dir.join(SIGNATURE_NAME);
        let text = fs::read_to_string(&path).unwrap();
        let forged = text.replacen("signature\t", "signature\t0", 1);
        // (length now wrong -> malformed) and a same-length flip:
        fs::write(&path, &forged).unwrap();
        assert!(matches!(
            verify_manifest_signature(&snaps[0].dir, &[ed25519_public_key(&SEED)]),
            SignatureVerdict::Invalid(_)
        ));
        sign_manifest(&snaps[0].dir, &job.id, &SEED, 3).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let mut chars: Vec<char> = text.chars().collect();
        let pos = text.rfind("signature\t").unwrap() + "signature\t".len();
        chars[pos] = if chars[pos] == '0' { '1' } else { '0' };
        fs::write(&path, chars.into_iter().collect::<String>()).unwrap();
        match verify_manifest_signature(&snaps[0].dir, &[ed25519_public_key(&SEED)]) {
            SignatureVerdict::Invalid(why) => assert!(why.contains("does not verify"), "{why}"),
            other => panic!("expected invalid forge, got {other:?}"),
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sidecar_text_round_trips_and_rejects_junk() {
        let (root, job) = job_with_snapshots("roundtrip", 1);
        let sigs = sign_all_manifests(&job, &SEED, 42).unwrap();
        let text = sigs[0].to_text();
        assert_eq!(ManifestSignature::from_text(&text).unwrap(), sigs[0]);
        assert!(ManifestSignature::from_text("nope\n").is_err());
        assert!(ManifestSignature::from_text(&text.replace("key-id\t", "key-id\t00")).is_err());
        assert!(ManifestSignature::from_text(&format!("{text}extra\t1\n")).is_err());
        assert!(ManifestSignature::from_text(&format!("{text}job\tx\n")).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn key_files_parse_and_refuse_junk() {
        let root = tempdir("keys");
        let seed_path = root.join("seed.txt");
        fs::write(&seed_path, format!("# my key\n{}\n", hex(&SEED))).unwrap();
        assert_eq!(load_signing_seed(&seed_path).unwrap(), SEED);
        fs::write(&seed_path, "abcd\n").unwrap();
        assert!(load_signing_seed(&seed_path).is_err());
        fs::write(&seed_path, format!("{}\n", "z".repeat(64))).unwrap();
        assert!(load_signing_seed(&seed_path).is_err());
        assert!(load_signing_seed(&root.join("missing")).is_err());
        assert_eq!(parse_hex_32(&hex(&SEED), "seed").unwrap(), SEED);
        assert!(parse_hex_32("00", "seed").is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn signing_refuses_wrong_job_and_empty_job() {
        let (root, job) = job_with_snapshots("wrongjob", 1);
        let snaps = list_snapshots(&job);
        assert!(sign_manifest(&snaps[0].dir, "other-job", &SEED, 1).is_err());
        let empty = BackupJob::new("Empty", vec![root.join("src")], root.join("nowhere"));
        assert!(sign_all_manifests(&empty, &SEED, 1).is_err());
        assert!(!verify_job_signatures(&empty, &[]).ok(false));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn chain_break_is_reported() {
        let (root, job) = job_with_snapshots("chain", 2);
        sign_all_manifests(&job, &SEED, 1).unwrap();
        // Remove the first snapshot: the second now records a
        // parent digest with no earlier snapshot present.
        let snaps = list_snapshots(&job);
        fs::remove_dir_all(&snaps[0].dir).unwrap();
        let report = verify_job_signatures(&job, &[ed25519_public_key(&SEED)]);
        assert_eq!(report.chain_breaks.len(), 1, "{:?}", report.chain_breaks);
        assert!(!report.ok(true));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn generate_signing_key_creates_owner_only_and_refuses_overwrite() {
        let root = tempdir("genkey");
        let path = root.join("keys").join("seed.txt");
        let public = generate_signing_key(&path).unwrap();
        let seed = load_signing_seed(&path).unwrap();
        assert_eq!(public_key_for_seed(&seed), public);
        assert_eq!(key_id(&public).len(), 16);
        // Second generation over the same file refuses and
        // leaves the original seed untouched.
        assert!(generate_signing_key(&path).is_err());
        assert_eq!(load_signing_seed(&path).unwrap(), seed);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "seed file must be owner-only");
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn auto_sign_custody_signs_before_landing_and_bad_key_fails_fast() {
        let root = tempdir("autosign");
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), "alpha").unwrap();
        let seed_path = root.join("seed.txt");
        let public = generate_signing_key(&seed_path).unwrap();
        let mut job = BackupJob::new("Auto", vec![src.clone()], root.join("dest"));
        job.signing_key_file = Some(seed_path.clone());
        let report = run_backup(&job, 1_700_000_000).unwrap();
        assert_eq!(
            report.signed_key_id.as_deref(),
            Some(key_id(&public).as_str())
        );
        assert!(report.snapshot_dir.join(SIGNATURE_NAME).is_file());
        let verdicts = verify_job_signatures(&job, &[public]);
        assert_eq!(verdicts.trusted, 1);
        assert!(verdicts.ok(true));
        // A bad key path fails before any snapshot lands.
        let mut bad = BackupJob::new("Bad", vec![src], root.join("dest2"));
        bad.signing_key_file = Some(root.join("missing-seed.txt"));
        assert!(run_backup(&bad, 1_700_000_000).is_err());
        assert!(list_snapshots(&bad).is_empty(), "no snapshot on bad key");
        let _ = fs::remove_dir_all(root);
    }
}

/// Public key for a signing seed (display/trust lists).
pub fn public_key_for_seed(seed: &[u8; 32]) -> [u8; 32] {
    ed25519_public_key(seed)
}

/// Generate a fresh signing seed file (Leap-25): 32 bytes
/// from the OS entropy source, written as one hex line,
/// create-new (an existing file is refused, never
/// overwritten), owner-only permissions on Unix. Returns
/// the public key; the seed itself is only in the file.
/// Non-Unix hosts have no entropy source wired here and
/// refuse honestly instead of inventing randomness.
pub fn generate_signing_key(path: &Path) -> Result<[u8; 32]> {
    #[cfg(unix)]
    let seed = {
        let mut seed = [0u8; 32];
        let mut f = fs::File::open("/dev/urandom")
            .map_err(|e| BackupError::Invalid(format!("entropy source unavailable: {e}")))?;
        f.read_exact(&mut seed)
            .map_err(|e| BackupError::Invalid(format!("entropy read failed: {e}")))?;
        seed
    };
    #[cfg(not(unix))]
    let seed: [u8; 32] = {
        let _ = path;
        return invalid("signing-key generation needs an OS entropy source (Unix /dev/urandom); create a 64-hex seed file with your platform tool instead");
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| {
        BackupError::Invalid(format!(
            "signing key file {} not created (refusing to overwrite?): {e}",
            path.display()
        ))
    })?;
    file.write_all(
        format!(
            "# Crabby Backup signing seed - keep owner-only, out of the backup destination\n{}\n",
            hex(&seed)
        )
        .as_bytes(),
    )?;
    file.sync_all()?;
    Ok(ed25519_public_key(&seed))
}

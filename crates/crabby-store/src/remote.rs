//! Remote store manifest fetch, verified artifact download, and
//! install staging.
//!
//! Trust model (mirrors `crabby_core::update`, see `docs/UPDATES.md`
//! and `docs/SIGNING.md`):
//! 1. The manifest is fetched over **HTTPS** with the Crabby TLS 1.3
//!    stack ([`crabby_core::net::HttpClient`]). Plain HTTP is refused
//!    except to loopback (local fixture / developer servers), and
//!    every redirect hop is re-validated *before* it is followed, so
//!    an HTTPS URL cannot be downgraded to plain HTTP off-loopback.
//! 2. The manifest envelope carries an **Ed25519 signature** over its
//!    canonical bytes, verified against a caller-pinned public key.
//!    A compromised server/CDN cannot forge entries without the
//!    offline signing seed.
//! 3. Artifact bytes must match the **size + SHA-256** in the signed
//!    manifest before anything is staged; the staged file is
//!    re-hashed before install, and the installed copy is re-hashed
//!    after the move. A mismatch stages/installs nothing.
//!
//! Honest current state: **no production store server and no
//! production signing key exist yet**, so [`STORE_MANIFEST_URL`] is
//! empty and [`STORE_PUBLIC_KEY`] is `None`. Nothing here invents a
//! URL, key, or hash. Developers can point a *debug* build at their
//! own fixture with `CRABBY_STORE_MANIFEST_URL` +
//! `CRABBY_STORE_PUBKEY` (64 hex chars); in release builds those
//! environment overrides are inert, and a pinned key always wins.
//! The CLI also accepts an explicit `--manifest-url`/`--pubkey` pair
//! typed by the user, which is refused if it disagrees with a pinned
//! key once one exists.
//!
//! Install staging here means: verified bytes land in
//! `<stage>/<app-id>/<version>/artifact.bin` with a marker, then
//! [`install_staged`] moves them to
//! `<install>/<app-id>/<version>/artifact.bin`. It deliberately does
//! **not** execute an installer or replace a running executable;
//! self-replace for CrabbyFiles itself is `crabby_core::update`'s
//! staged-restart flow, and per-OS installer execution stays with
//! the platform installer (Inno/.app/AppImage) until those are
//! signed (see `docs/SIGNING.md`).

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use crabby_core::net::{HttpClient, Url};

use crate::channels::Channel;
use crate::preflight::{check_space_for, SpaceRequirement, SpaceVerdict};
use crate::{
    assess_manifest_freshness, check_updates, delta, generated_at_epoch, hex_decode, hex_encode,
    DeltaEntry, DownloadProgress, Manifest, ManifestEntry, ManifestError, ManifestFreshness,
    SignedManifest, UpdateOffer, Version, DEFAULT_MANIFEST_MAX_AGE_SECS, MAX_ARTIFACT_BYTES,
    MAX_MANIFEST_BYTES,
};

/// Pinned Ed25519 public key for store manifests. `None` until the
/// first signed store release exists: generate the seed offline
/// (`crabby-store --generate-signing-key <file>`, see
/// `docs/SIGNING.md`), keep it off any server, paste only the public
/// half here.
pub const STORE_PUBLIC_KEY: Option<[u8; 32]> = None;

/// Default remote manifest location once a store server exists.
/// Empty for the same reason as [`STORE_PUBLIC_KEY`]; do not fill
/// this with a guessed URL.
pub const STORE_MANIFEST_URL: &str = "";

pub const ENV_MANIFEST_URL: &str = "CRABBY_STORE_MANIFEST_URL";
pub const ENV_PUBKEY: &str = "CRABBY_STORE_PUBKEY";

const MAX_REDIRECTS: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteError {
    /// No manifest URL / public key configured (the shipped state).
    NotConfigured,
    /// Network or HTTP failure.
    Network(String),
    /// URL, manifest, or staging-marker validation failed.
    Invalid(String),
    /// Manifest signature did not verify against the pinned key.
    BadSignature,
    /// Downloaded/staged bytes did not match the signed size/SHA-256.
    HashMismatch {
        expected: String,
        actual: String,
    },
    /// The caller's progress callback asked to stop.
    Cancelled,
    /// Known disk-space shortfall at peak (staged + installed
    /// copies), refused before downloading/writing anything.
    InsufficientSpace {
        needed: u64,
        available: u64,
    },
    Io(String),
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RemoteError::NotConfigured => {
                write!(f, "no remote store server configured (pre-release build)")
            }
            RemoteError::Network(m) => write!(f, "remote store fetch failed: {m}"),
            RemoteError::Invalid(m) => write!(f, "invalid remote store data: {m}"),
            RemoteError::BadSignature => {
                write!(f, "store manifest signature did not verify; refusing")
            }
            RemoteError::HashMismatch { expected, actual } => write!(
                f,
                "artifact hash mismatch (expected {expected}, got {actual}); refusing"
            ),
            RemoteError::Cancelled => write!(f, "download cancelled"),
            RemoteError::InsufficientSpace { needed, available } => write!(
                f,
                "not enough disk space: need {} at peak (staged + installed copies), only {} free; free at least {} and retry",
                crate::format_bytes(*needed),
                crate::format_bytes(*available),
                crate::format_bytes(needed.saturating_sub(*available))
            ),
            RemoteError::Io(m) => write!(f, "remote store I/O error: {m}"),
        }
    }
}
impl std::error::Error for RemoteError {}

impl From<ManifestError> for RemoteError {
    fn from(e: ManifestError) -> Self {
        match e {
            ManifestError::BadSignature => RemoteError::BadSignature,
            ManifestError::Invalid(m) => RemoteError::Invalid(m),
            ManifestError::Io(m) => RemoteError::Io(m),
        }
    }
}
impl From<io::Error> for RemoteError {
    fn from(e: io::Error) -> Self {
        RemoteError::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, RemoteError>;

fn invalid<T>(msg: impl Into<String>) -> Result<T> {
    Err(RemoteError::Invalid(msg.into()))
}

// ------------------------------------------------------------------ config

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteConfig {
    pub manifest_url: String,
    pub public_key: [u8; 32],
    /// Where the config came from, shown verbatim in UI/CLI so a
    /// developer fixture is never mistaken for the production store.
    pub source_label: String,
}

/// Pure config resolution, split out for tests.
///
/// Rules: a pinned key always wins over an environment key; env
/// overrides are honored only when `allow_env` (debug builds); URL
/// and key must both be present or the result is `NotConfigured`
/// (a URL alone is never trusted, a key alone has nothing to fetch).
/// A half-set env pair is an error, not a silent fallback, so a typo
/// cannot quietly repoint trust.
pub fn resolve_remote_config(
    pinned_url: &str,
    pinned_key: Option<[u8; 32]>,
    env_url: Option<&str>,
    env_pubkey_hex: Option<&str>,
    allow_env: bool,
) -> Result<Option<RemoteConfig>> {
    let env_url = env_url.map(str::trim).filter(|s| !s.is_empty());
    let env_key = env_pubkey_hex.map(str::trim).filter(|s| !s.is_empty());
    if allow_env && (env_url.is_some() || env_key.is_some()) {
        let (Some(url), Some(key_hex)) = (env_url, env_key) else {
            return invalid(format!(
                "{ENV_MANIFEST_URL} and {ENV_PUBKEY} must be set together"
            ));
        };
        let key = parse_pubkey_hex(key_hex)?;
        if let Some(pinned) = pinned_key {
            if pinned != key {
                return invalid("environment public key disagrees with the pinned key; refusing");
            }
        }
        require_secure_url(url)?;
        return Ok(Some(RemoteConfig {
            manifest_url: url.to_string(),
            public_key: key,
            source_label: "Developer fixture manifest (environment override)".to_string(),
        }));
    }
    if pinned_url.trim().is_empty() || pinned_key.is_none() {
        return Ok(None);
    }
    require_secure_url(pinned_url)?;
    Ok(Some(RemoteConfig {
        manifest_url: pinned_url.to_string(),
        public_key: pinned_key.unwrap(),
        source_label: "Remote store manifest (pinned key)".to_string(),
    }))
}

/// Config for this build: pinned constants, plus env overrides in
/// debug builds only (release env overrides are inert by design).
pub fn remote_config_from_env() -> Result<Option<RemoteConfig>> {
    resolve_remote_config(
        STORE_MANIFEST_URL,
        STORE_PUBLIC_KEY,
        std::env::var(ENV_MANIFEST_URL).ok().as_deref(),
        std::env::var(ENV_PUBKEY).ok().as_deref(),
        cfg!(debug_assertions),
    )
}

pub fn parse_pubkey_hex(hex: &str) -> Result<[u8; 32]> {
    let bytes = hex_decode(hex.trim())
        .ok_or_else(|| RemoteError::Invalid("public key is not hex".into()))?;
    <[u8; 32]>::try_from(bytes.as_slice())
        .map_err(|_| RemoteError::Invalid("public key must be 32 bytes (64 hex chars)".into()))
}

/// HTTPS everywhere; plain HTTP only to loopback. Credentials in the
/// URL are refused (they would leak into logs/markers).
pub fn require_secure_url(url: &str) -> Result<Url> {
    let parsed =
        Url::parse(url).map_err(|e| RemoteError::Invalid(format!("bad url {url:?}: {e}")))?;
    if parsed.username.is_some() || parsed.password.is_some() {
        return invalid("store URLs must not contain credentials");
    }
    match parsed.scheme.as_str() {
        "https" => Ok(parsed),
        "http" if is_loopback_host(&parsed.host) => Ok(parsed),
        _ => invalid(format!(
            "store URLs must be https (got {}://{}); plain http is loopback-only",
            parsed.scheme, parsed.host
        )),
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    // Whole 127.0.0.0/8 is loopback, plus localhost names.
    let host = host.trim_end_matches('.');
    host == "localhost"
        || host == "::1"
        || host == "[::1]"
        || (host.split('.').count() == 4
            && host.split('.').next() == Some("127")
            && host.split('.').all(|o| {
                // Canonical octets only: "127.999.1.1" is not an
                // IPv4 literal, and a resolver may treat it as a
                // DNS name — plain http must not follow it off-box.
                !o.is_empty()
                    && o.bytes().all(|b| b.is_ascii_digit())
                    && (o.len() == 1 || !o.starts_with('0'))
                    && o.parse::<u16>().is_ok_and(|n| n <= 255)
            }))
}

fn url_to_string(url: &Url) -> String {
    format!("{}://{}{}", url.scheme, url.host_header(), url.path)
}

// ------------------------------------------------------------------- fetch

/// GET with manual redirect handling: each hop is validated with
/// [`require_secure_url`] *before* it is requested, bodies are
/// capped at `max_bytes`, and only 2xx is success. The underlying
/// client buffers the whole body (no streaming in `HttpClient`
/// yet), so callers report progress as start/complete for network
/// downloads rather than inventing intermediate numbers.
pub fn fetch_bytes(client: &HttpClient, url: &str, max_bytes: u64) -> Result<Vec<u8>> {
    let mut current = require_secure_url(url)?;
    // Clone with redirects disabled; we follow them ourselves so a
    // downgrade hop is refused before any bytes are requested.
    let mut hop_client = client.clone();
    hop_client.follow_redirects = false;
    for _ in 0..=MAX_REDIRECTS {
        let response = hop_client
            .get(&url_to_string(&current))
            .map_err(|e| RemoteError::Network(e.to_string()))?;
        if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            let Some(location) = response.header("Location") else {
                return Err(RemoteError::Network(format!(
                    "HTTP {} redirect without Location",
                    response.status
                )));
            };
            let next = current
                .resolve(location)
                .map_err(|e| RemoteError::Invalid(format!("bad redirect: {e}")))?;
            // Validate the *next* hop before following it. This is
            // the downgrade guard: https -> http off-loopback dies
            // here, unfetched.
            current = require_secure_url(&url_to_string(&next))?;
            continue;
        }
        if !response.is_success() {
            return Err(RemoteError::Network(format!(
                "HTTP {} {} for {}",
                response.status,
                response.reason,
                url_to_string(&current)
            )));
        }
        if response.body.len() as u64 > max_bytes {
            return invalid(format!(
                "response from {} exceeds {max_bytes} byte cap",
                url_to_string(&current)
            ));
        }
        return Ok(response.body);
    }
    invalid("too many redirects")
}

/// Fetch + signature-verify the remote manifest. Nothing in the
/// returned manifest is trusted until this returns `Ok`.
pub fn fetch_remote_manifest(
    client: &HttpClient,
    manifest_url: &str,
    public_key: &[u8; 32],
) -> Result<Manifest> {
    Ok(fetch_remote_signed_manifest(client, manifest_url, public_key)?.manifest)
}

/// Like [`fetch_remote_manifest`] but keeps the signed envelope,
/// so the caller can cache the exact verified bytes for offline
/// use ([`save_cached_manifest`]) instead of re-serializing.
pub fn fetch_remote_signed_manifest(
    client: &HttpClient,
    manifest_url: &str,
    public_key: &[u8; 32],
) -> Result<SignedManifest> {
    if manifest_url.trim().is_empty() {
        return Err(RemoteError::NotConfigured);
    }
    let body = fetch_bytes(client, manifest_url, MAX_MANIFEST_BYTES as u64)?;
    let text = std::str::from_utf8(&body)
        .map_err(|_| RemoteError::Invalid("manifest is not UTF-8".into()))?;
    let signed = SignedManifest::parse(text)?;
    signed.verify(public_key)?;
    Ok(signed)
}

/// Fetch the remote manifest and compute update offers for the
/// installed set. Only strictly newer versions are offered.
pub fn check_remote_updates(
    client: &HttpClient,
    config: &RemoteConfig,
    installed: &[(String, Version)],
) -> Result<(Manifest, Vec<UpdateOffer>)> {
    let manifest = fetch_remote_manifest(client, &config.manifest_url, &config.public_key)?;
    let offers = check_updates(installed, &manifest);
    Ok((manifest, offers))
}

// ------------------------------------------------------- download + staging

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedInstall {
    pub app_id: String,
    pub version: Version,
    pub sha256_hex: String,
    pub size_bytes: u64,
    /// `<stage_root>/<app-id>/<version>/artifact.bin`
    pub staged_path: PathBuf,
    pub stage_dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledArtifact {
    pub app_id: String,
    pub version: Version,
    pub sha256_hex: String,
    pub size_bytes: u64,
    /// `<install_root>/<app-id>/<version>/artifact.bin`
    pub installed_path: PathBuf,
}

/// App ids / versions become path components; refuse anything that
/// could escape the stage/install root.
fn safe_component(s: &str) -> Result<()> {
    if s.is_empty()
        || s == "."
        || s == ".."
        || s.contains(['/', '\\', '\0'])
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
    {
        return invalid(format!("unsafe path component {s:?}"));
    }
    Ok(())
}

fn stage_dir_for(stage_root: &Path, app_id: &str, version: &Version) -> Result<PathBuf> {
    safe_component(app_id)?;
    safe_component(&version.raw)?;
    Ok(stage_root.join(app_id).join(&version.raw))
}

fn marker_text(
    app_id: &str,
    version: &Version,
    sha256_hex: &str,
    size: u64,
    source: &str,
) -> String {
    // Source is informational only; strip newlines so the marker
    // stays one-field-per-line parseable.
    let source: String = source
        .chars()
        .filter(|c| *c != '\n' && *c != '\r')
        .collect();
    format!(
        "crabby-store-staged v1\napp: {app_id}\nversion: {}\nsha256: {sha256_hex}\nsize: {size}\nsource: {source}\n",
        version.raw
    )
}

fn parse_marker(text: &str, header: &str) -> Result<(String, Version, String, u64)> {
    // Same strictness as the library audit parser: exact header,
    // each field once, no unknown lines except source:, canonical
    // version/size/hash spellings, bounded size.
    let mut lines = text.lines();
    if lines.next() != Some(header) {
        return invalid("bad staged marker header");
    }
    let (mut app, mut version, mut sha, mut size) = (None, None, None, None);
    for line in lines {
        let slot = if let Some(v) = line.strip_prefix("app: ") {
            app.replace(v.to_string()).map(|_| ())
        } else if let Some(v) = line.strip_prefix("version: ") {
            match Version::parse(v).filter(|parsed| parsed.raw == v) {
                Some(parsed) => version.replace(parsed).map(|_| ()),
                None => return invalid("bad staged marker version"),
            }
        } else if let Some(v) = line.strip_prefix("sha256: ") {
            if v != v.to_ascii_lowercase() {
                return invalid("staged marker sha256 is not canonical");
            }
            sha.replace(v.to_string()).map(|_| ())
        } else if let Some(v) = line.strip_prefix("size: ") {
            match v.parse::<u64>() {
                Ok(n) if n.to_string() == v && n <= MAX_ARTIFACT_BYTES => {
                    size.replace(n).map(|_| ())
                }
                _ => return invalid("bad staged marker size"),
            }
        } else if line.starts_with("source: ") {
            None
        } else {
            return invalid(format!("unknown staged marker line {line:?}"));
        };
        if slot.is_some() {
            return invalid("duplicate staged marker field");
        }
    }
    match (app, version, sha, size) {
        (Some(a), Some(v), Some(s), Some(n))
            if crate::state::valid_app_id(&a)
                && s.len() == 64
                && s.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Ok((a, v, s, n))
        }
        _ => invalid("incomplete staged marker"),
    }
}

fn verify_bytes(entry: &ManifestEntry, bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 != entry.size_bytes {
        return Err(RemoteError::HashMismatch {
            expected: format!("{} bytes", entry.size_bytes),
            actual: format!("{} bytes", bytes.len()),
        });
    }
    let actual = hex_encode(&foundation::crypto::sha256(bytes));
    if actual != entry.sha256_hex.to_ascii_lowercase() {
        return Err(RemoteError::HashMismatch {
            expected: entry.sha256_hex.to_ascii_lowercase(),
            actual,
        });
    }
    Ok(())
}

fn verify_file(path: &Path, sha256_hex: &str, size: u64) -> Result<()> {
    // Streaming: a 512 MiB artifact must not be loaded whole
    // just to re-hash it (install does this three times).
    let mut file = fs::File::open(path)?;
    let mut hasher = foundation::crypto::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        len = len.saturating_add(n as u64);
        if len > MAX_ARTIFACT_BYTES {
            return invalid("artifact exceeds size cap");
        }
    }
    if len != size {
        return Err(RemoteError::HashMismatch {
            expected: format!("{size} bytes"),
            actual: format!("{len} bytes"),
        });
    }
    let actual = hex_encode(&hasher.finalize());
    if actual != sha256_hex.to_ascii_lowercase() {
        return Err(RemoteError::HashMismatch {
            expected: sha256_hex.to_ascii_lowercase(),
            actual,
        });
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        WRITE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Executable images get +x; archives/installers stay 0644.
        // Nothing here executes the artifact either way.
        let mode = if bytes.starts_with(b"\x7fELF") || bytes.starts_with(b"MZ") {
            0o755
        } else {
            0o644
        };
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    }
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

/// Refuse when any existing component of `<root>/<app>/<version>`
/// below the root is a symlink: staging/installing/uninstalling
/// must never write or delete through a planted link into another
/// directory. The root itself is the caller's chosen home.
fn ensure_no_symlink_components(root: &Path, app_id: &str, version: &Version) -> Result<()> {
    for dir in [root.join(app_id), root.join(app_id).join(&version.raw)] {
        if let Ok(meta) = fs::symlink_metadata(&dir) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return invalid(format!(
                    "refusing to use non-directory {} in store home",
                    dir.display()
                ));
            }
        }
    }
    Ok(())
}

/// Refuse on a *known* space shortfall for `needed` peak bytes on
/// the volume holding `root`. Unknown (unprobeable platform)
/// proceeds: the write itself will surface an honest I/O error,
/// and blocking every install there would be worse. See
/// [`crate::preflight`].
fn ensure_space(root: &Path, needed: u64) -> Result<()> {
    match check_space_for(root, needed) {
        SpaceVerdict::Insufficient {
            needed, available, ..
        } => Err(RemoteError::InsufficientSpace { needed, available }),
        SpaceVerdict::Enough { .. } | SpaceVerdict::Unknown { .. } => Ok(()),
    }
}

/// Bytes an atomic rewrite transiently needs beyond the new copy:
/// the file being replaced still exists until the rename.
fn existing_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Refuse a yanked offered build before any transfer, staging,
/// or install copy. The entry comes from a signature-verified
/// manifest, so its `revoked:` lines are publisher-signed; a
/// staged copy made before the yank is caught again in
/// [`install_staged`], which re-checks against the new entry.
fn ensure_not_revoked(entry: &ManifestEntry) -> Result<()> {
    if let Some(r) = entry.revocation(&entry.version) {
        return invalid(format!(
            "{} v{} was revoked by the publisher ({}); refusing",
            entry.app_id, entry.version, r.reason
        ));
    }
    Ok(())
}

/// Verify already-downloaded bytes against the signed entry and
/// stage them. On any mismatch nothing is written. A known
/// disk-space shortfall for the staged copy also writes nothing.
pub fn stage_artifact_bytes(
    entry: &ManifestEntry,
    bytes: &[u8],
    stage_root: &Path,
    source_label: &str,
) -> Result<StagedInstall> {
    ensure_not_revoked(entry)?;
    if entry.size_bytes > MAX_ARTIFACT_BYTES {
        return invalid(format!("artifact for {} exceeds size cap", entry.app_id));
    }
    verify_bytes(entry, bytes)?;
    ensure_no_symlink_components(stage_root, &entry.app_id, &entry.version)?;
    let dir = stage_dir_for(stage_root, &entry.app_id, &entry.version)?;
    let staged_path = dir.join("artifact.bin");
    ensure_space(
        stage_root,
        SpaceRequirement::for_entry(entry, None)
            .single_copy_bytes()
            .saturating_add(existing_len(&staged_path)),
    )?;
    write_atomic(&staged_path, bytes)?;
    write_atomic(
        &dir.join("staged.txt"),
        marker_text(
            &entry.app_id,
            &entry.version,
            &entry.sha256_hex.to_ascii_lowercase(),
            entry.size_bytes,
            source_label,
        )
        .as_bytes(),
    )?;
    Ok(StagedInstall {
        app_id: entry.app_id.clone(),
        version: entry.version.clone(),
        sha256_hex: entry.sha256_hex.to_ascii_lowercase(),
        size_bytes: entry.size_bytes,
        staged_path,
        stage_dir: dir,
    })
}

/// Read a verified staged install back, re-hashing the artifact.
/// A tampered/corrupt stage is an error, never silently trusted.
pub fn pending_staged(
    stage_root: &Path,
    app_id: &str,
    version: &Version,
) -> Result<Option<StagedInstall>> {
    let dir = stage_dir_for(stage_root, app_id, version)?;
    let marker_path = dir.join("staged.txt");
    if !marker_path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&marker_path)?;
    let (m_app, m_version, sha, size) = parse_marker(&text, "crabby-store-staged v1")?;
    if m_app != app_id || m_version != *version {
        return invalid("staged marker does not match requested app/version");
    }
    let staged_path = dir.join("artifact.bin");
    verify_file(&staged_path, &sha, size)?;
    Ok(Some(StagedInstall {
        app_id: app_id.to_string(),
        version: version.clone(),
        sha256_hex: sha,
        size_bytes: size,
        staged_path,
        stage_dir: dir,
    }))
}

pub fn discard_staged(stage_root: &Path, app_id: &str, version: &Version) -> Result<()> {
    ensure_no_symlink_components(stage_root, app_id, version)?;
    let dir = stage_dir_for(stage_root, app_id, version)?;
    let _ = fs::remove_file(dir.join("artifact.bin"));
    let _ = fs::remove_file(dir.join("staged.txt"));
    Ok(())
}

/// Move a verified staged artifact into the install root,
/// re-hashing before and after. Does not execute anything.
///
/// `entry` must come from a signature-verified manifest: the
/// staged marker is unsigned, so trusting its hash alone
/// would let anyone who can write the stage directory plant
/// an arbitrary artifact plus a self-consistent marker and
/// have it installed. The marker's app/version/SHA-256/size
/// must match the signed entry exactly.
pub fn install_staged(
    stage_root: &Path,
    install_root: &Path,
    entry: &ManifestEntry,
) -> Result<InstalledArtifact> {
    ensure_not_revoked(entry)?;
    let app_id = entry.app_id.as_str();
    let version = &entry.version;
    let staged = pending_staged(stage_root, app_id, version)?.ok_or_else(|| {
        RemoteError::Invalid(format!("no staged install for {app_id} v{version}"))
    })?;
    if staged.sha256_hex != entry.sha256_hex.to_ascii_lowercase()
        || staged.size_bytes != entry.size_bytes
    {
        return invalid(
            "staged artifact does not match the verified manifest entry; refusing install",
        );
    }
    ensure_no_symlink_components(install_root, app_id, version)?;
    let dest_dir = {
        safe_component(app_id)?;
        safe_component(&version.raw)?;
        install_root.join(app_id).join(&version.raw)
    };
    let dest = dest_dir.join("artifact.bin");
    // The staged copy still exists while the installed copy is
    // written, so the install volume needs one more full copy
    // (plus any copy being replaced, until the rename).
    ensure_space(
        install_root,
        SpaceRequirement::for_entry(entry, None)
            .single_copy_bytes()
            .saturating_add(existing_len(&dest)),
    )?;
    let bytes = fs::read(&staged.staged_path)?;
    // Re-verify the exact bytes being installed (TOCTOU guard).
    verify_file(&staged.staged_path, &staged.sha256_hex, staged.size_bytes)?;
    write_atomic(&dest, &bytes)?;
    verify_file(&dest, &staged.sha256_hex, staged.size_bytes)?;
    write_atomic(
        &dest_dir.join("installed.txt"),
        marker_text(
            app_id,
            version,
            &staged.sha256_hex,
            staged.size_bytes,
            "staged",
        )
        .replace("crabby-store-staged v1", "crabby-store-installed v1")
        .as_bytes(),
    )?;
    discard_staged(stage_root, app_id, version)?;
    Ok(InstalledArtifact {
        app_id: app_id.to_string(),
        version: version.clone(),
        sha256_hex: staged.sha256_hex,
        size_bytes: staged.size_bytes,
        installed_path: dest,
    })
}

/// Download one manifest entry and stage it after verification.
///
/// Source resolution: `https://` (or loopback `http://`) entries are
/// fetched over the network; relative-path entries are read from
/// under `base_dir` (file-based distribution / local fixtures) with
/// `..` traversal refused. `progress` returns `false` to cancel;
/// for network downloads it is called at start and completion only
/// (the HTTP client buffers the body), for local files per chunk.
pub fn download_and_stage(
    client: &HttpClient,
    entry: &ManifestEntry,
    stage_root: &Path,
    base_dir: Option<&Path>,
    progress: &mut dyn FnMut(DownloadProgress) -> bool,
) -> Result<StagedInstall> {
    ensure_not_revoked(entry)?;
    // Preflight before any transfer: peak is staged + installed
    // copies on the stage volume (shipped layout keeps both
    // under one home). Refusing here costs no bandwidth and
    // leaves nothing partial behind.
    ensure_space(
        stage_root,
        SpaceRequirement::for_entry(entry, None).peak_bytes,
    )?;
    let mut prog = DownloadProgress::new(entry.size_bytes);
    if !progress(prog) {
        return Err(RemoteError::Cancelled);
    }
    let bytes = if entry.url.contains("://") {
        let body = fetch_bytes(client, &entry.url, entry.size_bytes)?;
        prog.advance_to(body.len() as u64);
        if !progress(prog) {
            return Err(RemoteError::Cancelled);
        }
        body
    } else {
        let base = base_dir.ok_or_else(|| {
            RemoteError::Invalid(format!(
                "entry {} uses a relative path but no base directory was given",
                entry.app_id
            ))
        })?;
        let path = resolve_relative(base, &entry.url)?;
        read_file_with_progress(&path, entry.size_bytes, progress)?
    };
    stage_artifact_bytes(entry, &bytes, stage_root, &entry.url)
}

fn resolve_relative(base: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return invalid(format!("relative artifact path escapes base: {rel:?}"));
    }
    Ok(base.join(rel_path))
}

fn read_file_with_progress(
    path: &Path,
    total: u64,
    progress: &mut dyn FnMut(DownloadProgress) -> bool,
) -> Result<Vec<u8>> {
    let mut file =
        fs::File::open(path).map_err(|e| RemoteError::Io(format!("{}: {e}", path.display())))?;
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    let mut prog = DownloadProgress::new(total);
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() as u64 > total.min(MAX_ARTIFACT_BYTES) {
            // Stop at the signed size: a local file larger than
            // the manifest entry can never verify.
            return invalid("artifact exceeds signed size");
        }
        prog.advance_to(out.len() as u64);
        if !progress(prog) {
            return Err(RemoteError::Cancelled);
        }
    }
    Ok(out)
}

// ------------------------------------------------- delta download plan

/// Which bytes to fetch for an update. `Delta` is chosen only
/// when the signed manifest carries a delta from exactly the
/// installed version *and* artifact hash; anything else is the
/// full artifact. There is no "try the delta and hope" state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadPlan {
    Full,
    Delta(DeltaEntry),
}

impl DownloadPlan {
    pub fn download_size_bytes(&self, entry: &ManifestEntry) -> u64 {
        match self {
            DownloadPlan::Full => entry.size_bytes,
            DownloadPlan::Delta(d) => d.size_bytes,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            DownloadPlan::Full => "full download",
            DownloadPlan::Delta(_) => "delta update",
        }
    }
}

pub fn plan_download(
    entry: &ManifestEntry,
    installed_version: Option<&Version>,
    installed_sha256_hex: Option<&str>,
) -> DownloadPlan {
    match (installed_version, installed_sha256_hex) {
        (Some(version), Some(sha)) => match entry.delta_for(version, sha) {
            Some(d) => DownloadPlan::Delta(d.clone()),
            None => DownloadPlan::Full,
        },
        _ => DownloadPlan::Full,
    }
}

/// Download the signed delta for `entry`, apply it to the
/// installed artifact bytes, and stage the reconstructed target.
/// Every layer is verified: delta size+SHA-256 against the signed
/// descriptor, base hash inside the delta header, and the
/// reconstructed target against the signed entry (via
/// [`stage_artifact_bytes`]). On any failure nothing is staged
/// and the caller falls back to [`download_and_stage`].
pub fn download_delta_and_stage(
    client: &HttpClient,
    entry: &ManifestEntry,
    delta_entry: &DeltaEntry,
    base_bytes: &[u8],
    stage_root: &Path,
    base_dir: Option<&Path>,
    progress: &mut dyn FnMut(DownloadProgress) -> bool,
) -> Result<StagedInstall> {
    ensure_not_revoked(entry)?;
    // Refuse before any network traffic when the installed bytes
    // are not the base this delta was signed for.
    let base_sha = hex_encode(&foundation::crypto::sha256(base_bytes));
    if !base_sha.eq_ignore_ascii_case(&delta_entry.from_sha256_hex) {
        return Err(RemoteError::HashMismatch {
            expected: delta_entry.from_sha256_hex.to_ascii_lowercase(),
            actual: base_sha,
        });
    }
    ensure_space(
        stage_root,
        SpaceRequirement::for_entry(entry, Some(delta_entry)).peak_bytes,
    )?;
    let pseudo_entry = ManifestEntry {
        app_id: entry.app_id.clone(),
        version: entry.version.clone(),
        size_bytes: delta_entry.size_bytes,
        sha256_hex: delta_entry.sha256_hex.clone(),
        url: delta_entry.url.clone(),
        release_notes: String::new(),
        deltas: Vec::new(),
        security_floor: None,
        revoked: Vec::new(),
        depends_on: Vec::new(),
        conflicts_with: Vec::new(),
    };
    let mut prog = DownloadProgress::new(delta_entry.size_bytes);
    if !progress(prog) {
        return Err(RemoteError::Cancelled);
    }
    let delta_bytes = if delta_entry.url.contains("://") {
        let body = fetch_bytes(client, &delta_entry.url, delta_entry.size_bytes)?;
        prog.advance_to(body.len() as u64);
        if !progress(prog) {
            return Err(RemoteError::Cancelled);
        }
        body
    } else {
        let base = base_dir.ok_or_else(|| {
            RemoteError::Invalid(format!(
                "delta for {} uses a relative path but no base directory was given",
                entry.app_id
            ))
        })?;
        let path = resolve_relative(base, &delta_entry.url)?;
        read_file_with_progress(&path, delta_entry.size_bytes, progress)?
    };
    verify_bytes(&pseudo_entry, &delta_bytes)?;
    let target = delta::apply_delta(base_bytes, &delta_bytes)
        .map_err(|e| RemoteError::Invalid(e.to_string()))?;
    stage_artifact_bytes(entry, &target, stage_root, &delta_entry.url)
}

// ------------------------------------------------------ manifest cache

/// A signature-verified manifest loaded from the on-disk cache,
/// with its freshness verdict. Stale is returned (labeled) for
/// offline catalog display; rollback/future caches are errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedManifest {
    pub manifest: Manifest,
    pub freshness: ManifestFreshness,
}

const CACHE_FILE: &str = "manifest-cache.txt";

/// Persist the exact signed manifest text atomically (0600 on
/// unix). Callers must only pass text that already verified —
/// loading re-verifies anyway, so a tampered cache is refused
/// there rather than trusted here.
pub fn save_cached_manifest(cache_dir: &Path, signed: &SignedManifest) -> Result<PathBuf> {
    fs::create_dir_all(cache_dir)?;
    let path = cache_dir.join(CACHE_FILE);
    write_atomic(&path, signed.to_text().as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(path)
}

/// Load + re-verify the cached manifest. `Ok(None)` = no cache
/// yet. A cache that fails signature, is future-dated, or is
/// older than `last_seen_generated_at_epoch` is an error, never
/// silently used or silently discarded.
pub fn load_cached_manifest(
    cache_dir: &Path,
    public_key: &[u8; 32],
    now_epoch: i64,
    last_seen_generated_at_epoch: Option<i64>,
) -> Result<Option<CachedManifest>> {
    let path = cache_dir.join(CACHE_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    let manifest =
        crate::load_signed_manifest_file(&path, public_key).map_err(RemoteError::from)?;
    let freshness = assess_manifest_freshness(
        &manifest,
        now_epoch,
        last_seen_generated_at_epoch,
        DEFAULT_MANIFEST_MAX_AGE_SECS,
    );
    if !freshness.acceptable() {
        return invalid(format!("cached manifest refused: {}", freshness.label()));
    }
    Ok(Some(CachedManifest {
        manifest,
        freshness,
    }))
}

/// Epoch of the cached manifest when its signature verifies,
/// regardless of freshness. An expired-but-genuine cache still
/// proves "nothing older than this was accepted"; a cache whose
/// signature fails proves nothing and returns `None` (a fresh
/// fetch then overwrites it, so key rotation or a tampered cache
/// cannot brick update checks forever).
pub fn cached_manifest_epoch(cache_dir: &Path, public_key: &[u8; 32]) -> Option<i64> {
    let path = cache_dir.join(CACHE_FILE);
    let manifest = crate::load_signed_manifest_file(&path, public_key).ok()?;
    generated_at_epoch(&manifest.generated_at)
}

/// Anti-rollback gate for a freshly fetched manifest against the
/// cache: returns the epoch to record as last-seen on success.
/// A replayed older signed manifest is refused even though its
/// signature verifies.
pub fn accept_fetched_manifest(
    fetched: &Manifest,
    cached: Option<&Manifest>,
    now_epoch: i64,
) -> Result<i64> {
    let last_seen = cached.and_then(|m| generated_at_epoch(&m.generated_at));
    let freshness =
        assess_manifest_freshness(fetched, now_epoch, last_seen, DEFAULT_MANIFEST_MAX_AGE_SECS);
    if !freshness.acceptable() {
        return invalid(format!("remote manifest refused: {}", freshness.label()));
    }
    generated_at_epoch(&fetched.generated_at)
        .ok_or_else(|| RemoteError::Invalid("manifest generated-at unparseable".into()))
}

/// Gate a signature-verified fetched manifest before anything in
/// it is trusted: channel acceptance, freshness, and
/// anti-rollback against both the cached manifest and the
/// persisted last-seen epoch. Pure, so the refusal paths are
/// unit-testable without a network. Returns the freshness verdict
/// (stale is acceptable but must be labeled by the caller).
pub fn gate_fetched_manifest(
    fetched: &Manifest,
    cached: Option<&Manifest>,
    last_seen_epoch: Option<i64>,
    channel: &Channel,
    now_epoch: i64,
) -> Result<ManifestFreshness> {
    let manifest_channel = Channel::parse(&fetched.channel);
    if !channel.accepts(&manifest_channel) {
        return invalid(format!(
            "manifest is for the {} channel; this device is on {} (refusing)",
            manifest_channel.name(),
            channel.name()
        ));
    }
    // accept_fetched_manifest covers rollback-vs-cache and
    // future-dating; the persisted clock additionally covers a
    // cache that was deleted to try to replay an old manifest.
    accept_fetched_manifest(fetched, cached, now_epoch)?;
    let generated = generated_at_epoch(&fetched.generated_at)
        .ok_or_else(|| RemoteError::Invalid("manifest generated-at unparseable".into()))?;
    if let Some(last) = last_seen_epoch {
        if generated < last {
            return invalid(
                "remote manifest is older than the last manifest accepted on this device (rollback refused)",
            );
        }
    }
    Ok(assess_manifest_freshness(
        fetched,
        now_epoch,
        last_seen_epoch,
        DEFAULT_MANIFEST_MAX_AGE_SECS,
    ))
}

/// The one update-check path GUI and CLI share: fetch + verify
/// signature, gate on channel/freshness/anti-rollback against the
/// on-disk cache and the persisted clock, cache the exact signed
/// bytes, then compute offers. Nothing is offered from a manifest
/// that failed any gate, and a failed check leaves the previous
/// cache untouched.
pub fn check_remote_updates_gated(
    client: &HttpClient,
    config: &RemoteConfig,
    installed: &[(String, Version)],
    cache_dir: &Path,
    channel: &Channel,
    last_seen_epoch: Option<i64>,
    now_epoch: i64,
) -> Result<(Manifest, Vec<UpdateOffer>, ManifestFreshness)> {
    let signed = fetch_remote_signed_manifest(client, &config.manifest_url, &config.public_key)?;
    // An expired or tampered cache must not brick the check: the
    // fresh manifest is gated against the persisted clock and,
    // when the cache signature still verifies, its epoch too.
    let cached = load_cached_manifest(cache_dir, &config.public_key, now_epoch, last_seen_epoch)
        .ok()
        .flatten();
    let cache_epoch = cached_manifest_epoch(cache_dir, &config.public_key);
    let effective_last_seen = [last_seen_epoch, cache_epoch].into_iter().flatten().max();
    let freshness = gate_fetched_manifest(
        &signed.manifest,
        cached.as_ref().map(|c| &c.manifest),
        effective_last_seen,
        channel,
        now_epoch,
    )?;
    save_cached_manifest(cache_dir, &signed)?;
    let offers = check_updates(installed, &signed.manifest);
    Ok((signed.manifest, offers, freshness))
}

/// Remove a real installed artifact (`<install>/<app>/<version>/`).
/// Returns `false` when nothing was there (preview state only).
/// Refuses symlinked directories and unsafe components, and only
/// ever removes the artifact + marker this module wrote.
pub fn uninstall_artifact(install_root: &Path, app_id: &str, version: &Version) -> Result<bool> {
    safe_component(app_id)?;
    safe_component(&version.raw)?;
    ensure_no_symlink_components(install_root, app_id, version)?;
    let dir = install_root.join(app_id).join(&version.raw);
    let Ok(meta) = fs::symlink_metadata(&dir) else {
        return Ok(false);
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return invalid(format!(
            "refusing to uninstall through non-directory {}",
            dir.display()
        ));
    }
    let mut removed = false;
    for name in ["artifact.bin", "installed.txt"] {
        match fs::remove_file(dir.join(name)) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let _ = fs::remove_dir(&dir);
    Ok(removed)
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    // Test-only seed; no production key exists (see module docs).
    const SEED: [u8; 32] = [7u8; 32];

    fn pubkey() -> [u8; 32] {
        foundation::verify::ed25519_public_key(&SEED)
    }

    fn entry_for(url: String, bytes: &[u8]) -> ManifestEntry {
        ManifestEntry {
            app_id: "com.crabbyfiles.files".into(),
            version: Version::parse("0.1.4").unwrap(),
            size_bytes: bytes.len() as u64,
            sha256_hex: hex_encode(&foundation::crypto::sha256(bytes)),
            url,
            release_notes: "fixture".into(),
            deltas: Vec::new(),
            security_floor: None,
            revoked: Vec::new(),
            depends_on: Vec::new(),
            conflicts_with: Vec::new(),
        }
    }

    fn manifest_text(entries: Vec<ManifestEntry>) -> String {
        SignedManifest::sign(
            Manifest {
                channel: "stable".into(),
                generated_at: "2026-12-15T00:00:00Z".into(),
                expires_at: None,
                rollout_percent: None,
                entries,
            },
            &SEED,
        )
        .unwrap()
        .to_text()
    }

    /// Loopback HTTP fixture: routes filled after the port is known
    /// (artifact URLs must be known before signing). Counts hits.
    struct Fixture {
        base: String,
        routes: Arc<Mutex<Vec<(String, u16, Vec<u8>, Option<String>)>>>,
        hits: Arc<Mutex<Vec<String>>>,
    }

    fn fixture(requests: usize) -> Fixture {
        let routes: Arc<Mutex<Vec<(String, u16, Vec<u8>, Option<String>)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (shared, shared_hits) = (routes.clone(), hits.clone());
        std::thread::spawn(move || {
            for _ in 0..requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                shared_hits.lock().unwrap().push(path.clone());
                let (status, body, location) = shared
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(p, _, _, _)| *p == path)
                    .map(|(_, s, b, l)| (*s, b.clone(), l.clone()))
                    .unwrap_or((404, Vec::new(), None));
                let reason = if status == 200 { "OK" } else { "Fixture" };
                let mut head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                if let Some(loc) = location {
                    head.push_str(&format!("Location: {loc}\r\n"));
                }
                head.push_str("\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        Fixture {
            base: format!("http://{addr}"),
            routes,
            hits,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("crabby-store-remote-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Linux: `/dev` is a small tmpfs in the VM/CI, so a verified
    /// entry whose peak exceeds its real free space must be
    /// refused before any transfer or write. Sized from the live
    /// probe so the test does not assume a particular `/dev`.
    #[cfg(target_os = "linux")]
    #[test]
    fn insufficient_space_refuses_before_download_and_staging() {
        let stage_root = Path::new("/dev/crabby-store-preflight-stage");
        let Some(available) = crate::available_space_bytes(stage_root) else {
            return; // probe unavailable: nothing honest to assert
        };
        if available >= 2 * MAX_ARTIFACT_BYTES {
            return; // volume too large to exceed with a legal entry
        }
        // Peak (2 copies + margin) exceeds free space, while the
        // artifact itself stays under the size cap.
        let size = (available / 2 + 1).min(MAX_ARTIFACT_BYTES);
        let entry = ManifestEntry {
            size_bytes: size,
            ..entry_for("artifacts/files.zip".into(), b"x")
        };
        assert!(
            SpaceRequirement::for_entry(&entry, None).peak_bytes > available,
            "peak must exceed probed free space for this test"
        );

        // Download path: refused before progress, file read, or
        // any stage directory creation.
        let client = HttpClient::default();
        let mut progress_calls = 0;
        let err = download_and_stage(
            &client,
            &entry,
            stage_root,
            Some(Path::new("/nonexistent-base")),
            &mut |_| {
                progress_calls += 1;
                true
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, RemoteError::InsufficientSpace { .. }),
            "{err}"
        );
        assert!(err.to_string().contains("not enough disk space"), "{err}");
        assert_eq!(progress_calls, 0);
        assert!(!stage_root.exists());

        // Staging already-downloaded bytes: a single copy that
        // alone exceeds free space is refused, nothing written.
        // (The download check above is stricter: peak, two
        // copies.) Only when allocating matching bytes is cheap.
        if available <= 64 * 1024 * 1024 {
            let bytes = vec![0u8; available as usize];
            let big = ManifestEntry {
                size_bytes: available,
                sha256_hex: hex_encode(&foundation::crypto::sha256(&bytes)),
                ..entry.clone()
            };
            let err = stage_artifact_bytes(&big, &bytes, stage_root, "test").unwrap_err();
            assert!(
                matches!(err, RemoteError::InsufficientSpace { .. }),
                "{err}"
            );
            assert!(!stage_root.exists());
        }
    }

    #[test]
    fn config_resolution_pinned_wins_and_env_is_debug_only() {
        // Shipped state: nothing configured.
        assert_eq!(
            resolve_remote_config("", None, None, None, true).unwrap(),
            None
        );
        // Env pair honored when allowed.
        let key_hex = hex_encode(&pubkey());
        let cfg = resolve_remote_config(
            "",
            None,
            Some("https://example.invalid/manifest.txt"),
            Some(&key_hex),
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(cfg.public_key, pubkey());
        assert!(cfg.source_label.contains("Developer fixture"));
        // Same env in release mode (allow_env=false) is inert.
        assert_eq!(
            resolve_remote_config(
                "",
                None,
                Some("https://example.invalid/manifest.txt"),
                Some(&key_hex),
                false,
            )
            .unwrap(),
            None
        );
        // Half-set env is an error, not a fallback.
        assert!(resolve_remote_config("", None, Some("https://x.invalid/m"), None, true).is_err());
        // Env key disagreeing with a pinned key is refused.
        let other = hex_encode(&foundation::verify::ed25519_public_key(&[9u8; 32]));
        assert!(resolve_remote_config(
            "https://example.invalid/m",
            Some(pubkey()),
            Some("https://example.invalid/m"),
            Some(&other),
            true,
        )
        .is_err());
        // Pinned config alone resolves.
        let cfg = resolve_remote_config(
            "https://example.invalid/m",
            Some(pubkey()),
            None,
            None,
            false,
        )
        .unwrap()
        .unwrap();
        assert!(cfg.source_label.contains("pinned"));
        // Plain http off-loopback never resolves.
        assert!(resolve_remote_config(
            "http://example.invalid/m",
            Some(pubkey()),
            None,
            None,
            false
        )
        .is_err());
    }

    #[test]
    fn secure_url_rules() {
        assert!(require_secure_url("https://example.invalid/m.txt").is_ok());
        assert!(require_secure_url("http://127.0.0.1:8080/m.txt").is_ok());
        assert!(require_secure_url("http://localhost:8080/m.txt").is_ok());
        assert!(require_secure_url("http://example.invalid/m.txt").is_err());
        assert!(require_secure_url("ftp://example.invalid/m.txt").is_err());
        assert!(require_secure_url("https://user:pass@example.invalid/m.txt").is_err());
    }

    #[test]
    fn revoked_offered_build_is_never_staged_or_installed() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-store-remote-revoked-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let stage = dir.join("stage");
        let install = dir.join("install");
        let bytes = b"yanked-artifact-bytes";
        let mut entry = entry_for("artifacts/files.zip".into(), bytes);
        entry.revoked = vec![crate::RevokedVersion {
            version: entry.version.clone(),
            reason: "compromised artifact".into(),
        }];

        // Staging refuses before writing anything.
        let err = stage_artifact_bytes(&entry, bytes, &stage, "test").unwrap_err();
        assert!(err.to_string().contains("revoked"), "{err}");
        assert!(!stage.join(&entry.app_id).exists());

        // Download refuses before any transfer: the relative
        // path does not even exist, yet revocation is the error.
        let client = HttpClient::default();
        let err =
            download_and_stage(&client, &entry, &stage, Some(&dir), &mut |_| true).unwrap_err();
        assert!(err.to_string().contains("revoked"), "{err}");

        // A copy staged before the yank is caught at install
        // time against the new (revoking) entry.
        let mut good = entry.clone();
        good.revoked.clear();
        stage_artifact_bytes(&good, bytes, &stage, "test").unwrap();
        let err = install_staged(&stage, &install, &entry).unwrap_err();
        assert!(err.to_string().contains("revoked"), "{err}");
        assert!(!install.join(&entry.app_id).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_check_download_stage_install_over_loopback() {
        let artifact = b"\x7fELFfixture-artifact-v0.1.4".to_vec();
        let fx = fixture(2);
        let entry = entry_for(format!("{}/artifact.bin", fx.base), &artifact);
        let text = manifest_text(vec![entry.clone()]);
        fx.routes.lock().unwrap().extend([
            ("/manifest.txt".into(), 200, text.into_bytes(), None),
            ("/artifact.bin".into(), 200, artifact.clone(), None),
        ]);
        let config = RemoteConfig {
            manifest_url: format!("{}/manifest.txt", fx.base),
            public_key: pubkey(),
            source_label: "fixture".into(),
        };
        let client = HttpClient::default();
        let installed = vec![(
            "com.crabbyfiles.files".to_string(),
            Version::parse("0.1.3").unwrap(),
        )];
        let (manifest, offers) = check_remote_updates(&client, &config, &installed).unwrap();
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].available, Version::parse("0.1.4").unwrap());

        let dir = temp_dir("e2e");
        let stage_root = dir.join("stage");
        let install_root = dir.join("install");
        let mut seen = Vec::new();
        let staged = download_and_stage(
            &client,
            manifest.entry("com.crabbyfiles.files").unwrap(),
            &stage_root,
            None,
            &mut |p| {
                seen.push(p.percent());
                true
            },
        )
        .unwrap();
        assert_eq!(seen.first(), Some(&0));
        assert_eq!(seen.last(), Some(&100));
        assert_eq!(fs::read(&staged.staged_path).unwrap(), artifact);
        assert_eq!(
            pending_staged(&stage_root, &staged.app_id, &staged.version)
                .unwrap()
                .unwrap(),
            staged
        );
        // Adversarial: a planted artifact + self-consistent
        // unsigned marker must not install against the signed
        // entry (marker hash alone is not trust).
        {
            let evil = b"\x7fELFplanted-store-artifact".to_vec();
            fs::write(&staged.staged_path, &evil).unwrap();
            fs::write(
                staged.stage_dir.join("staged.txt"),
                marker_text(
                    &staged.app_id,
                    &staged.version,
                    &crate::hex_encode(&foundation::crypto::sha256(&evil)),
                    evil.len() as u64,
                    "planted",
                ),
            )
            .unwrap();
            assert!(install_staged(
                &stage_root,
                &install_root,
                manifest.entry("com.crabbyfiles.files").unwrap()
            )
            .is_err());
            // Restore the genuine stage for the install below.
            fs::write(&staged.staged_path, &artifact).unwrap();
            fs::write(
                staged.stage_dir.join("staged.txt"),
                marker_text(
                    &staged.app_id,
                    &staged.version,
                    &staged.sha256_hex,
                    staged.size_bytes,
                    "fixture",
                ),
            )
            .unwrap();
        }
        let installed_artifact = install_staged(
            &stage_root,
            &install_root,
            manifest.entry("com.crabbyfiles.files").unwrap(),
        )
        .unwrap();
        assert_eq!(
            fs::read(&installed_artifact.installed_path).unwrap(),
            artifact
        );
        // Stage is consumed by install.
        assert!(pending_staged(&stage_root, &staged.app_id, &staged.version)
            .unwrap()
            .is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_remote_manifest_and_wrong_key_refused() {
        let artifact = b"fixture-bytes";
        let fx = fixture(2);
        let entry = entry_for(format!("{}/a.bin", fx.base), artifact);
        let text = manifest_text(vec![entry]);
        let tampered = text.replace("0.1.4", "9.9.9");
        fx.routes.lock().unwrap().extend([
            ("/manifest.txt".into(), 200, tampered.into_bytes(), None),
            ("/good.txt".into(), 200, text.into_bytes(), None),
        ]);
        let client = HttpClient::default();
        assert_eq!(
            fetch_remote_manifest(&client, &format!("{}/manifest.txt", fx.base), &pubkey()),
            Err(RemoteError::BadSignature)
        );
        let other = foundation::verify::ed25519_public_key(&[9u8; 32]);
        assert_eq!(
            fetch_remote_manifest(&client, &format!("{}/good.txt", fx.base), &other),
            Err(RemoteError::BadSignature)
        );
    }

    #[test]
    fn hash_mismatch_stages_nothing_and_cancel_stages_nothing() {
        let good = b"good-artifact-bytes".to_vec();
        let mut bad = good.clone();
        bad[0] ^= 0xff;
        let fx = fixture(1);
        let entry = entry_for(format!("{}/a.bin", fx.base), &good);
        fx.routes
            .lock()
            .unwrap()
            .push(("/a.bin".into(), 200, bad, None));
        let dir = temp_dir("mismatch");
        let stage_root = dir.join("stage");
        let err = download_and_stage(
            &HttpClient::default(),
            &entry,
            &stage_root,
            None,
            &mut |_| true,
        )
        .unwrap_err();
        assert!(matches!(err, RemoteError::HashMismatch { .. }), "{err}");
        assert!(pending_staged(&stage_root, &entry.app_id, &entry.version)
            .unwrap()
            .is_none());
        // Cancel before download.
        let err = download_and_stage(
            &HttpClient::default(),
            &entry,
            &stage_root,
            None,
            &mut |_| false,
        )
        .unwrap_err();
        assert_eq!(err, RemoteError::Cancelled);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn redirect_downgrade_refused_before_fetch_and_loopback_redirect_ok() {
        let artifact = b"redirected-artifact";
        let fx = fixture(3);
        fx.routes.lock().unwrap().extend([
            // Downgrade attempt: https is not involved here, but
            // loopback http -> off-loopback http must die unfetched.
            (
                "/downgrade".into(),
                302,
                Vec::new(),
                Some("http://example.invalid/evil".into()),
            ),
            ("/hop".into(), 302, Vec::new(), Some("/artifact.bin".into())),
            ("/artifact.bin".into(), 200, artifact.to_vec(), None),
        ]);
        let client = HttpClient::default();
        let err = fetch_bytes(&client, &format!("{}/downgrade", fx.base), 1024).unwrap_err();
        assert!(matches!(err, RemoteError::Invalid(_)), "{err}");
        // Only the first hop was ever requested.
        assert_eq!(fx.hits.lock().unwrap().len(), 1);
        let body = fetch_bytes(&client, &format!("{}/hop", fx.base), 1024).unwrap();
        assert_eq!(body, artifact);
        // Size cap enforced.
        assert!(fetch_bytes(&client, &format!("{}/artifact.bin", fx.base), 4).is_err());
    }

    #[test]
    fn https_url_to_plain_server_fails_tls_not_downgraded() {
        let fx = fixture(1);
        let https = fx.base.replacen("http://", "https://", 1);
        let mut client = HttpClient::default();
        client.timeout = std::time::Duration::from_secs(5);
        let err = fetch_remote_manifest(&client, &format!("{https}/manifest.txt"), &pubkey())
            .unwrap_err();
        assert!(matches!(err, RemoteError::Network(_)), "{err}");
    }

    #[test]
    fn local_relative_artifact_with_progress_and_traversal_guard() {
        let artifact = vec![0x5au8; 200_000];
        let dir = temp_dir("local");
        let base = dir.join("dist");
        fs::create_dir_all(base.join("artifacts")).unwrap();
        fs::write(base.join("artifacts/app.bin"), &artifact).unwrap();
        let entry = entry_for("artifacts/app.bin".into(), &artifact);
        let mut calls = 0usize;
        let staged = download_and_stage(
            &HttpClient::default(),
            &entry,
            &dir.join("stage"),
            Some(&base),
            &mut |_| {
                calls += 1;
                true
            },
        )
        .unwrap();
        assert!(calls > 2, "local reads report per-chunk progress");
        assert_eq!(fs::read(&staged.staged_path).unwrap(), artifact);
        // Traversal outside the base is refused.
        let evil = entry_for("../secret.bin".into(), &artifact);
        assert!(download_and_stage(
            &HttpClient::default(),
            &evil,
            &dir.join("stage"),
            Some(&base),
            &mut |_| true,
        )
        .is_err());
        // Tampering with the staged file is caught on read-back.
        fs::write(&staged.staged_path, b"tampered").unwrap();
        assert!(pending_staged(&dir.join("stage"), &entry.app_id, &entry.version).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn delta_download_stages_target_and_wrong_base_refused() {
        // Base/target with a small edit so the delta is worthwhile.
        let mut base = vec![0u8; 128 * 1024];
        for (i, b) in base.iter_mut().enumerate() {
            *b = (i.wrapping_mul(31) >> 3) as u8;
        }
        let mut target = base.clone();
        target[50_000..50_040].copy_from_slice(&[0xEE; 40]);
        let delta_bytes = delta::create_delta(&base, &target);
        assert!(delta::is_worthwhile(
            delta_bytes.len() as u64,
            target.len() as u64
        ));
        let fx = fixture(1);
        let mut entry = entry_for(format!("{}/full.bin", fx.base), &target);
        entry.deltas.push(crate::DeltaEntry {
            from_version: Version::parse("0.1.3").unwrap(),
            from_sha256_hex: hex_encode(&foundation::crypto::sha256(&base)),
            size_bytes: delta_bytes.len() as u64,
            sha256_hex: hex_encode(&foundation::crypto::sha256(&delta_bytes)),
            url: format!("{}/update.crabdlt", fx.base),
        });
        fx.routes
            .lock()
            .unwrap()
            .push(("/update.crabdlt".into(), 200, delta_bytes.clone(), None));
        // Plan selection demands version + hash.
        let base_sha = hex_encode(&foundation::crypto::sha256(&base));
        assert!(matches!(
            plan_download(
                &entry,
                Some(&Version::parse("0.1.3").unwrap()),
                Some(&base_sha)
            ),
            DownloadPlan::Delta(_)
        ));
        assert_eq!(
            plan_download(&entry, Some(&Version::parse("0.1.3").unwrap()), Some("00")),
            DownloadPlan::Full
        );
        assert_eq!(plan_download(&entry, None, None), DownloadPlan::Full);

        let dir = temp_dir("delta");
        let stage_root = dir.join("stage");
        let delta_entry = entry.deltas[0].clone();
        let staged = download_delta_and_stage(
            &HttpClient::default(),
            &entry,
            &delta_entry,
            &base,
            &stage_root,
            None,
            &mut |_| true,
        )
        .unwrap();
        assert_eq!(fs::read(&staged.staged_path).unwrap(), target);
        // Wrong installed bytes: refused before staging.
        let err = download_delta_and_stage(
            &HttpClient::default(),
            &entry,
            &delta_entry,
            b"not the installed artifact",
            &dir.join("stage2"),
            None,
            &mut |_| true,
        )
        .unwrap_err();
        assert!(matches!(err, RemoteError::HashMismatch { .. }), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_cache_roundtrip_tamper_and_rollback() {
        let dir = temp_dir("cache");
        let signed = SignedManifest::sign(
            Manifest {
                channel: "stable".into(),
                generated_at: "2026-12-15T00:00:00Z".into(),
                expires_at: None,
                rollout_percent: None,
                entries: vec![entry_for("artifacts/a.bin".into(), b"artifact")],
            },
            &SEED,
        )
        .unwrap();
        let gen = generated_at_epoch("2026-12-15T00:00:00Z").unwrap();
        assert!(load_cached_manifest(&dir, &pubkey(), gen + 60, None)
            .unwrap()
            .is_none());
        save_cached_manifest(&dir, &signed).unwrap();
        let cached = load_cached_manifest(&dir, &pubkey(), gen + 60, None)
            .unwrap()
            .unwrap();
        assert_eq!(cached.manifest, signed.manifest);
        assert!(matches!(cached.freshness, ManifestFreshness::Fresh { .. }));
        // Stale cache still loads, labeled.
        let stale = load_cached_manifest(&dir, &pubkey(), gen + 90 * 86_400, None)
            .unwrap()
            .unwrap();
        assert!(matches!(stale.freshness, ManifestFreshness::Stale { .. }));
        // Rollback gate: fetched older than cache is refused.
        let mut older = signed.manifest.clone();
        older.generated_at = "2026-12-01T00:00:00Z".into();
        assert!(accept_fetched_manifest(&older, Some(&signed.manifest), gen + 60).is_err());
        assert_eq!(
            accept_fetched_manifest(&signed.manifest, Some(&signed.manifest), gen + 60).unwrap(),
            gen
        );
        // Tampered cache file fails re-verification.
        let path = dir.join(CACHE_FILE);
        fs::write(&path, signed.to_text().replace("0.1.4", "9.9.9")).unwrap();
        assert!(load_cached_manifest(&dir, &pubkey(), gen + 60, None).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn gate_refuses_wrong_channel_and_replay_after_cache_deletion() {
        let manifest = Manifest {
            channel: "stable".into(),
            generated_at: "2026-12-15T00:00:00Z".into(),
            expires_at: None,
            rollout_percent: None,
            entries: vec![entry_for("artifacts/a.bin".into(), b"artifact")],
        };
        let gen = generated_at_epoch(&manifest.generated_at).unwrap();
        // Stable device, stable manifest, no history: fresh.
        assert!(matches!(
            gate_fetched_manifest(&manifest, None, None, &Channel::Stable, gen + 60).unwrap(),
            ManifestFreshness::Fresh { .. }
        ));
        // Beta device also accepts the more-stable manifest.
        assert!(gate_fetched_manifest(&manifest, None, None, &Channel::Beta, gen + 60).is_ok());
        // Stable device refuses a nightly manifest outright.
        let mut nightly = manifest.clone();
        nightly.channel = "nightly".into();
        assert!(gate_fetched_manifest(&nightly, None, None, &Channel::Stable, gen + 60).is_err());
        // Replay after cache deletion: persisted clock still refuses.
        assert!(gate_fetched_manifest(
            &manifest,
            None,
            Some(gen + 3600),
            &Channel::Stable,
            gen + 7200
        )
        .is_err());
    }

    #[test]
    fn uninstall_removes_only_the_installed_artifact() {
        let dir = temp_dir("uninstall");
        let entry = entry_for("artifacts/a.bin".into(), b"artifact");
        stage_artifact_bytes(&entry, b"artifact", &dir.join("stage"), "test").unwrap();
        let installed = install_staged(&dir.join("stage"), &dir.join("install"), &entry).unwrap();
        assert!(installed.installed_path.is_file());
        assert!(uninstall_artifact(&dir.join("install"), &entry.app_id, &entry.version).unwrap());
        assert!(!installed.installed_path.exists());
        // Second uninstall: nothing there, reported as such.
        assert!(!uninstall_artifact(&dir.join("install"), &entry.app_id, &entry.version).unwrap());
        // Unsafe components never reach the filesystem.
        assert!(uninstall_artifact(&dir.join("install"), "../escape", &entry.version).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loopback_host_range_and_marker_strictness() {
        assert!(is_loopback_host("127.0.0.2"));
        assert!(is_loopback_host("localhost."));
        assert!(!is_loopback_host("127.0.0.1.evil.example"));
        assert!(!is_loopback_host("127.999.1.1"));
        assert!(!is_loopback_host("127.000.0.1"));
        assert!(!is_loopback_host("example.com"));
        let good = "crabby-store-staged v1\napp: com.crabbyfiles.files\nversion: 1.0.0\nsha256: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsize: 3\nsource: test\n";
        assert!(parse_marker(good, "crabby-store-staged v1").is_ok());
        let dup = format!("{good}size: 3\n");
        assert!(parse_marker(&dup, "crabby-store-staged v1").is_err());
        let unknown = format!("{good}evil: 1\n");
        assert!(parse_marker(&unknown, "crabby-store-staged v1").is_err());
    }
}

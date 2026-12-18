//! Transactional install journal + crash recovery (Leap-16).
//!
//! Installing is a multi-step mutation: stage verified bytes,
//! copy into `install/<app>/<version>/`, write the marker,
//! record the new version in `store-state.txt`. A crash (or
//! kill) between steps used to leave the persisted state and
//! the artifact tree disagreeing, discoverable only by the
//! library audit. This module makes the sequence recoverable:
//!
//! 1. [`begin_install`] writes `install-txn.txt` in the store
//!    home (atomic rename, fsync) *before* any artifact moves,
//!    naming app, from-version, to-version, and the signed
//!    entry's SHA-256/size the artifact must match.
//! 2. The caller stages + installs through the existing
//!    verified paths, then records state and saves it.
//! 3. [`commit_install`] deletes the journal. A journal that
//!    survives to the next launch means the sequence was
//!    interrupted; [`recover_installs`] reconciles:
//!    - state already records the to-version and the artifact
//!      verifies against the journal hash: committed, journal
//!      cleared (`AlreadyRecorded`).
//!    - state still records the from-version (or nothing) but
//!      the installed artifact is present and verifies against
//!      the journal hash: roll *forward* — record the install
//!      in state and save (`RolledForward`). The bytes are the
//!      signature-verified ones the journal pinned, so finishing
//!      is safe.
//!    - artifact missing/corrupt/mismatched: roll *back* —
//!      remove only the to-version artifact+marker (never the
//!      from-version), discard any staged copy, state untouched
//!      (`RolledBack`).
//!    - journal malformed, or state records a third version
//!      neither from nor to: refuse, journal kept for a human
//!      (`Refused`). Nothing is guessed.
//!
//! One journal at a time: beginning a second transaction while
//! one is pending is refused (the GUI already serializes
//! operations; this makes the invariant durable). The journal
//! is unsigned local state like the markers — it pins the hash
//! from the signature-verified manifest entry at begin time,
//! and recovery only ever rolls forward to bytes matching it.
//! Nothing here downloads, executes, or phones home.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::state::{load_state, save_state, valid_app_id, StoreState};
use crate::{hex_encode, Version, MAX_ARTIFACT_BYTES};

pub const TXN_FILE: &str = "install-txn.txt";
const HEADER: &str = "crabby-store-install-txn v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallTxn {
    pub app_id: String,
    pub from_version: Option<Version>,
    pub to_version: Version,
    pub sha256_hex: String,
    pub size_bytes: u64,
    pub started_unix: i64,
}

impl InstallTxn {
    pub fn encode(&self) -> String {
        format!(
            "{HEADER}\napp: {}\nfrom: {}\nto: {}\nsha256: {}\nsize: {}\nstarted: {}\n",
            self.app_id,
            self.from_version
                .as_ref()
                .map(|v| v.raw.as_str())
                .unwrap_or("-"),
            self.to_version.raw,
            self.sha256_hex,
            self.size_bytes,
            self.started_unix,
        )
    }
    /// Strict parse: exact header, each field once, no unknown
    /// lines, canonical hash/size/version spellings.
    pub fn decode(text: &str) -> Result<InstallTxn, String> {
        if text.len() > 4096 {
            return Err("install journal too large".into());
        }
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Err("bad install journal header".into());
        }
        let (mut app, mut from, mut to, mut sha, mut size, mut started) =
            (None, None, None, None, None, None);
        for line in lines {
            let (key, value) = line
                .split_once(": ")
                .ok_or_else(|| format!("bad install journal line {line:?}"))?;
            let slot = match key {
                "app" => &mut app,
                "from" => &mut from,
                "to" => &mut to,
                "sha256" => &mut sha,
                "size" => &mut size,
                "started" => &mut started,
                _ => return Err(format!("unknown install journal field {key:?}")),
            };
            if slot.is_some() {
                return Err(format!("duplicate install journal field {key:?}"));
            }
            *slot = Some(value.to_string());
        }
        let app_id = app.ok_or("install journal missing app")?;
        if !valid_app_id(&app_id) {
            return Err("install journal has invalid app id".into());
        }
        let from_raw = from.ok_or("install journal missing from")?;
        let from_version = if from_raw == "-" {
            None
        } else {
            Some(Version::parse(&from_raw).ok_or("bad from version")?)
        };
        let to_version =
            Version::parse(&to.ok_or("install journal missing to")?).ok_or("bad to version")?;
        if from_version.as_ref() == Some(&to_version) {
            return Err("install journal from == to".into());
        }
        let sha256_hex = sha.ok_or("install journal missing sha256")?;
        if sha256_hex.len() != 64
            || !sha256_hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("install journal sha256 not canonical lowercase hex".into());
        }
        let size_bytes: u64 = size
            .ok_or("install journal missing size")?
            .parse()
            .map_err(|_| "bad install journal size")?;
        if size_bytes > MAX_ARTIFACT_BYTES {
            return Err("install journal size over cap".into());
        }
        let started_unix: i64 = started
            .ok_or("install journal missing started")?
            .parse()
            .map_err(|_| "bad install journal started")?;
        Ok(InstallTxn {
            app_id,
            from_version,
            to_version,
            sha256_hex,
            size_bytes,
            started_unix,
        })
    }
}

pub fn txn_path(home: &Path) -> PathBuf {
    home.join(TXN_FILE)
}

/// The pending journal, if any. Malformed is an error, never
/// silently dropped.
pub fn pending_txn(home: &Path) -> Result<Option<InstallTxn>, String> {
    let path = txn_path(home);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    InstallTxn::decode(&text).map(Some)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("txt.tmp");
    {
        let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

/// Begin a transaction. Refuses when one is already pending
/// (recover or commit it first) and validates every field the
/// journal will pin.
pub fn begin_install(home: &Path, txn: &InstallTxn) -> Result<PathBuf, String> {
    // Round-trip through the strict parser so only canonical
    // journals ever land on disk.
    let parsed = InstallTxn::decode(&txn.encode())?;
    if parsed != *txn {
        return Err("install journal fields are not canonical".into());
    }
    if pending_txn(home)?.is_some() {
        return Err(
            "an install transaction is already pending; recover it before starting another".into(),
        );
    }
    if pending_uninstall_txn(home)?.is_some() {
        return Err("an uninstall transaction is pending; recover it before installing".into());
    }
    let path = txn_path(home);
    write_atomic(&path, txn.encode().as_bytes())?;
    Ok(path)
}

/// Commit: the caller has installed the artifact *and* saved
/// state recording the to-version. Clears the journal only
/// when it matches `app_id`/`to_version`, so a stale commit
/// cannot clear someone else's transaction.
pub fn commit_install(home: &Path, app_id: &str, to_version: &Version) -> Result<bool, String> {
    match pending_txn(home)? {
        None => Ok(false),
        Some(txn) if txn.app_id == app_id && txn.to_version == *to_version => {
            fs::remove_file(txn_path(home)).map_err(|e| e.to_string())?;
            Ok(true)
        }
        Some(txn) => Err(format!(
            "pending install transaction is for {} v{}, not {app_id} v{to_version}",
            txn.app_id, txn.to_version
        )),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryOutcome {
    NoJournal,
    AlreadyRecorded,
    RolledForward,
    RolledBack,
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryReport {
    pub outcome: RecoveryOutcome,
    pub txn: Option<InstallTxn>,
}

impl RecoveryReport {
    pub fn summary(&self) -> String {
        match (&self.outcome, &self.txn) {
            (RecoveryOutcome::NoJournal, _) => "no pending install transaction".into(),
            (RecoveryOutcome::AlreadyRecorded, Some(t)) => format!(
                "{} v{} was already recorded; journal cleared",
                t.app_id, t.to_version
            ),
            (RecoveryOutcome::RolledForward, Some(t)) => format!(
                "recovered interrupted install: {} v{} artifact verified, state recorded",
                t.app_id, t.to_version
            ),
            (RecoveryOutcome::RolledBack, Some(t)) => format!(
                "recovered interrupted install: {} v{} artifact missing/corrupt, rolled back to {}",
                t.app_id,
                t.to_version,
                t.from_version
                    .as_ref()
                    .map(|v| format!("v{v}"))
                    .unwrap_or_else(|| "not installed".into())
            ),
            (RecoveryOutcome::Refused(why), _) => {
                format!("install recovery refused: {why}")
            }
            (_, None) => "install recovery: no journal".into(),
        }
    }
}

fn artifact_verifies(path: &Path, sha256_hex: &str, size: u64) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != size {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut hasher = foundation::crypto::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return false,
        }
    }
    hex_encode(&hasher.finalize()) == sha256_hex
}

fn remove_artifact_files(dir: &Path) {
    // Only the files the store itself writes; never follow a
    // symlinked directory, never delete unknown files.
    if fs::symlink_metadata(dir)
        .map(|m| m.file_type().is_symlink() || !m.is_dir())
        .unwrap_or(true)
    {
        return;
    }
    for name in ["artifact.bin", "installed.txt", "staged.txt"] {
        let _ = fs::remove_file(dir.join(name));
    }
    let _ = fs::remove_dir(dir);
}

/// Reconcile a pending journal against state + artifact tree.
/// Loads and (on roll-forward) saves state itself; returns the
/// state the caller should continue with.
pub fn recover_installs(
    home: &Path,
    now_unix: i64,
) -> Result<(RecoveryReport, Option<StoreState>), String> {
    let state = load_state(home)?;
    let txn = match pending_txn(home) {
        Ok(t) => t,
        Err(e) => {
            return Ok((
                RecoveryReport {
                    outcome: RecoveryOutcome::Refused(e),
                    txn: None,
                },
                state,
            ));
        }
    };
    let Some(txn) = txn else {
        return Ok((
            RecoveryReport {
                outcome: RecoveryOutcome::NoJournal,
                txn: None,
            },
            state,
        ));
    };
    let mut state = state.unwrap_or_default();
    let recorded = state.installed.get(&txn.app_id).cloned();
    if recorded.is_some()
        && recorded != txn.from_version
        && recorded.as_ref() != Some(&txn.to_version)
    {
        return Ok((
            RecoveryReport {
                outcome: RecoveryOutcome::Refused(format!(
                    "state records {} v{}, journal is {} -> {}; leaving both untouched",
                    txn.app_id,
                    recorded.unwrap(),
                    txn.from_version
                        .as_ref()
                        .map(|v| v.raw.as_str())
                        .unwrap_or("-"),
                    txn.to_version
                )),
                txn: Some(txn),
            },
            Some(state),
        ));
    }
    let install_dir = home
        .join("install")
        .join(&txn.app_id)
        .join(&txn.to_version.raw);
    let artifact = install_dir.join("artifact.bin");
    let verifies = artifact_verifies(&artifact, &txn.sha256_hex, txn.size_bytes);
    if recorded.as_ref() == Some(&txn.to_version) && verifies {
        fs::remove_file(txn_path(home)).map_err(|e| e.to_string())?;
        return Ok((
            RecoveryReport {
                outcome: RecoveryOutcome::AlreadyRecorded,
                txn: Some(txn),
            },
            Some(state),
        ));
    }
    if verifies {
        // Bytes are exactly the pinned verified artifact and
        // state has not recorded them yet: finish the install.
        state.record_install(&txn.app_id, txn.to_version.clone(), now_unix);
        save_state(home, &state)?;
        fs::remove_file(txn_path(home)).map_err(|e| e.to_string())?;
        return Ok((
            RecoveryReport {
                outcome: RecoveryOutcome::RolledForward,
                txn: Some(txn),
            },
            Some(state),
        ));
    }
    // Missing/corrupt/mismatched: roll back the partial
    // to-version only. If state had (somehow) recorded the
    // to-version, restore the from-version record so state
    // never claims bytes that are not there.
    remove_artifact_files(&install_dir);
    remove_artifact_files(
        &home
            .join("stage")
            .join(&txn.app_id)
            .join(&txn.to_version.raw),
    );
    if recorded.as_ref() == Some(&txn.to_version) {
        match &txn.from_version {
            Some(from) => {
                state.installed.insert(txn.app_id.clone(), from.clone());
            }
            None => {
                state.installed.remove(&txn.app_id);
            }
        }
        save_state(home, &state)?;
    }
    fs::remove_file(txn_path(home)).map_err(|e| e.to_string())?;
    Ok((
        RecoveryReport {
            outcome: RecoveryOutcome::RolledBack,
            txn: Some(txn),
        },
        Some(state),
    ))
}

// ---------------------------------------------------------------- uninstall

/// Uninstall transaction journal (Leap-17): the mirror of the
/// install journal for removal. Uninstalling is also a
/// multi-step mutation — remove `artifact.bin`, remove the
/// `installed.txt` marker, record the uninstall in state —
/// and a crash between steps used to leave state claiming an
/// app whose bytes were gone, or bytes orphaned with no
/// record. [`begin_uninstall`] journals app, version and the
/// installed artifact's SHA-256/size *before* anything is
/// removed; [`commit_uninstall`] clears the journal after
/// removal + state save; a surviving journal is reconciled
/// by [`recover_uninstalls`]:
///
/// - artifact intact (hash matches the journal, marker
///   present) and state still records the version: removal
///   never started — roll *back*, keep the install, clear
///   the journal (`RolledBack`).
/// - artifact/marker partially or fully removed: roll
///   *forward* — finish removing exactly that version's
///   artifact+marker, record the uninstall, save
///   (`RolledForward`; `AlreadyRecorded` when state had
///   already dropped the record and only cleanup remained).
/// - artifact present with marker but bytes do not match
///   the journal hash, state records a different version,
///   or the journal is malformed: refuse, journal kept
///   (`Refused`). Tampered bytes are never silently deleted
///   on a journal's say-so.
///
/// One transaction at a time across both journals: an
/// install and an uninstall never run concurrently.
pub const UNINSTALL_TXN_FILE: &str = "uninstall-txn.txt";
const UNINSTALL_HEADER: &str = "crabby-store-uninstall-txn v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallTxn {
    pub app_id: String,
    pub version: Version,
    pub sha256_hex: String,
    pub size_bytes: u64,
    pub started_unix: i64,
}

impl UninstallTxn {
    pub fn encode(&self) -> String {
        format!(
            "{UNINSTALL_HEADER}\napp: {}\nversion: {}\nsha256: {}\nsize: {}\nstarted: {}\n",
            self.app_id, self.version.raw, self.sha256_hex, self.size_bytes, self.started_unix,
        )
    }
    /// Strict parse, same rules as the install journal.
    pub fn decode(text: &str) -> Result<UninstallTxn, String> {
        if text.len() > 4096 {
            return Err("uninstall journal too large".into());
        }
        let mut lines = text.lines();
        if lines.next() != Some(UNINSTALL_HEADER) {
            return Err("bad uninstall journal header".into());
        }
        let (mut app, mut version, mut sha, mut size, mut started) = (None, None, None, None, None);
        for line in lines {
            let (key, value) = line
                .split_once(": ")
                .ok_or_else(|| format!("bad uninstall journal line {line:?}"))?;
            let slot = match key {
                "app" => &mut app,
                "version" => &mut version,
                "sha256" => &mut sha,
                "size" => &mut size,
                "started" => &mut started,
                _ => return Err(format!("unknown uninstall journal field {key:?}")),
            };
            if slot.is_some() {
                return Err(format!("duplicate uninstall journal field {key:?}"));
            }
            *slot = Some(value.to_string());
        }
        let app_id = app.ok_or("uninstall journal missing app")?;
        if !valid_app_id(&app_id) {
            return Err("uninstall journal has invalid app id".into());
        }
        let version = Version::parse(&version.ok_or("uninstall journal missing version")?)
            .ok_or("bad uninstall journal version")?;
        let sha256_hex = sha.ok_or("uninstall journal missing sha256")?;
        if sha256_hex.len() != 64
            || !sha256_hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("uninstall journal sha256 not canonical lowercase hex".into());
        }
        let size_bytes: u64 = size
            .ok_or("uninstall journal missing size")?
            .parse()
            .map_err(|_| "bad uninstall journal size")?;
        if size_bytes > MAX_ARTIFACT_BYTES {
            return Err("uninstall journal size over cap".into());
        }
        let started_unix: i64 = started
            .ok_or("uninstall journal missing started")?
            .parse()
            .map_err(|_| "bad uninstall journal started")?;
        Ok(UninstallTxn {
            app_id,
            version,
            sha256_hex,
            size_bytes,
            started_unix,
        })
    }
}

pub fn uninstall_txn_path(home: &Path) -> PathBuf {
    home.join(UNINSTALL_TXN_FILE)
}

pub fn pending_uninstall_txn(home: &Path) -> Result<Option<UninstallTxn>, String> {
    let path = uninstall_txn_path(home);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    UninstallTxn::decode(&text).map(Some)
}

/// Begin an uninstall transaction. Refuses while any install
/// or uninstall transaction is pending.
pub fn begin_uninstall(home: &Path, txn: &UninstallTxn) -> Result<PathBuf, String> {
    let parsed = UninstallTxn::decode(&txn.encode())?;
    if parsed != *txn {
        return Err("uninstall journal fields are not canonical".into());
    }
    if pending_txn(home)?.is_some() {
        return Err("an install transaction is pending; recover it before uninstalling".into());
    }
    if pending_uninstall_txn(home)?.is_some() {
        return Err(
            "an uninstall transaction is already pending; recover it before starting another"
                .into(),
        );
    }
    let path = uninstall_txn_path(home);
    write_atomic(&path, txn.encode().as_bytes())?;
    Ok(path)
}

/// Begin an uninstall for the artifact actually on disk,
/// pinning its current hash/size. Refuses when the artifact
/// is missing or a symlink: there is nothing verifiable to
/// journal, and removal of unverifiable bytes is exactly
/// what recovery refuses to guess at.
pub fn begin_uninstall_for_installed(
    home: &Path,
    app_id: &str,
    version: &Version,
    started_unix: i64,
) -> Result<UninstallTxn, String> {
    if !valid_app_id(app_id) {
        return Err(format!("invalid app id {app_id:?}"));
    }
    let artifact = home
        .join("install")
        .join(app_id)
        .join(&version.raw)
        .join("artifact.bin");
    let meta = fs::symlink_metadata(&artifact)
        .map_err(|_| format!("no installed artifact for {app_id} v{version} to uninstall"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "installed artifact for {app_id} v{version} is not a regular file; refusing to journal its removal"
        ));
    }
    if meta.len() > MAX_ARTIFACT_BYTES {
        return Err("installed artifact over size cap".into());
    }
    let mut file = fs::File::open(&artifact).map_err(|e| e.to_string())?;
    let mut hasher = foundation::crypto::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) => return Err(e.to_string()),
        }
    }
    let txn = UninstallTxn {
        app_id: app_id.to_string(),
        version: version.clone(),
        sha256_hex: hex_encode(&hasher.finalize()),
        size_bytes: meta.len(),
        started_unix,
    };
    begin_uninstall(home, &txn)?;
    Ok(txn)
}

/// Commit: removal done and state saved. Clears only a
/// matching journal.
pub fn commit_uninstall(home: &Path, app_id: &str, version: &Version) -> Result<bool, String> {
    match pending_uninstall_txn(home)? {
        None => Ok(false),
        Some(txn) if txn.app_id == app_id && txn.version == *version => {
            fs::remove_file(uninstall_txn_path(home)).map_err(|e| e.to_string())?;
            Ok(true)
        }
        Some(txn) => Err(format!(
            "pending uninstall transaction is for {} v{}, not {app_id} v{version}",
            txn.app_id, txn.version
        )),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UninstallRecoveryOutcome {
    NoJournal,
    AlreadyRecorded,
    RolledForward,
    RolledBack,
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallRecoveryReport {
    pub outcome: UninstallRecoveryOutcome,
    pub txn: Option<UninstallTxn>,
}

impl UninstallRecoveryReport {
    pub fn summary(&self) -> String {
        match (&self.outcome, &self.txn) {
            (UninstallRecoveryOutcome::NoJournal, _) => {
                "no pending uninstall transaction".into()
            }
            (UninstallRecoveryOutcome::AlreadyRecorded, Some(t)) => format!(
                "{} v{} uninstall was already recorded; leftover files cleaned, journal cleared",
                t.app_id, t.version
            ),
            (UninstallRecoveryOutcome::RolledForward, Some(t)) => format!(
                "recovered interrupted uninstall: {} v{} removal finished, state recorded",
                t.app_id, t.version
            ),
            (UninstallRecoveryOutcome::RolledBack, Some(t)) => format!(
                "recovered interrupted uninstall: {} v{} artifact intact, uninstall had not started; install kept",
                t.app_id, t.version
            ),
            (UninstallRecoveryOutcome::Refused(why), _) => {
                format!("uninstall recovery refused: {why}")
            }
            (_, None) => "uninstall recovery: no journal".into(),
        }
    }
}

/// Reconcile a pending uninstall journal against state and
/// the artifact tree. Loads and (on roll-forward) saves
/// state itself; returns the state to continue with.
pub fn recover_uninstalls(
    home: &Path,
    now_unix: i64,
) -> Result<(UninstallRecoveryReport, Option<StoreState>), String> {
    let state = load_state(home)?;
    let txn = match pending_uninstall_txn(home) {
        Ok(t) => t,
        Err(e) => {
            return Ok((
                UninstallRecoveryReport {
                    outcome: UninstallRecoveryOutcome::Refused(e),
                    txn: None,
                },
                state,
            ));
        }
    };
    let Some(txn) = txn else {
        return Ok((
            UninstallRecoveryReport {
                outcome: UninstallRecoveryOutcome::NoJournal,
                txn: None,
            },
            state,
        ));
    };
    let mut state = state.unwrap_or_default();
    let recorded = state.installed.get(&txn.app_id).cloned();
    if recorded.is_some() && recorded.as_ref() != Some(&txn.version) {
        return Ok((
            UninstallRecoveryReport {
                outcome: UninstallRecoveryOutcome::Refused(format!(
                    "state records {} v{}, journal uninstalls v{}; leaving both untouched",
                    txn.app_id,
                    recorded.unwrap(),
                    txn.version
                )),
                txn: Some(txn),
            },
            Some(state),
        ));
    }
    let install_dir = home
        .join("install")
        .join(&txn.app_id)
        .join(&txn.version.raw);
    let artifact = install_dir.join("artifact.bin");
    let marker = install_dir.join("installed.txt");
    let artifact_present = fs::symlink_metadata(&artifact).is_ok();
    let marker_present = fs::symlink_metadata(&marker).is_ok();
    let intact = artifact_present
        && marker_present
        && artifact_verifies(&artifact, &txn.sha256_hex, txn.size_bytes);
    if intact && recorded.as_ref() == Some(&txn.version) {
        // Removal never started; the install is whole.
        fs::remove_file(uninstall_txn_path(home)).map_err(|e| e.to_string())?;
        return Ok((
            UninstallRecoveryReport {
                outcome: UninstallRecoveryOutcome::RolledBack,
                txn: Some(txn),
            },
            Some(state),
        ));
    }
    if artifact_present && marker_present && !intact {
        // Bytes that do not match the journal with the marker
        // still in place: tampering or a swapped artifact,
        // not a half-finished removal (removal deletes the
        // artifact first, so a partial removal has no
        // artifact or no marker). Never delete on a guess.
        return Ok((
            UninstallRecoveryReport {
                outcome: UninstallRecoveryOutcome::Refused(format!(
                    "{} v{} artifact bytes do not match the uninstall journal; leaving artifact, state and journal untouched",
                    txn.app_id, txn.version
                )),
                txn: Some(txn),
            },
            Some(state),
        ));
    }
    // Partially or fully removed (or state already dropped
    // the record): finish exactly this version's removal.
    remove_artifact_files(&install_dir);
    // Best-effort: drop the now-empty app directory.
    let _ = fs::remove_dir(home.join("install").join(&txn.app_id));
    let outcome = if recorded.as_ref() == Some(&txn.version) {
        state.record_uninstall_at(&txn.app_id, now_unix);
        save_state(home, &state)?;
        UninstallRecoveryOutcome::RolledForward
    } else {
        UninstallRecoveryOutcome::AlreadyRecorded
    };
    fs::remove_file(uninstall_txn_path(home)).map_err(|e| e.to_string())?;
    Ok((
        UninstallRecoveryReport {
            outcome,
            txn: Some(txn),
        },
        Some(state),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir()
                .join(format!("crabby-store-txn-{}-{tag}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn txn(bytes: &[u8]) -> InstallTxn {
        InstallTxn {
            app_id: "com.crabbyfiles.files".into(),
            from_version: Some(Version::parse("0.1.3").unwrap()),
            to_version: Version::parse("0.1.4").unwrap(),
            sha256_hex: hex_encode(&foundation::crypto::sha256(bytes)),
            size_bytes: bytes.len() as u64,
            started_unix: 1_765_000_000,
        }
    }

    fn seed_state(home: &Path, version: &str) {
        let mut state = StoreState::default();
        state.record_install(
            "com.crabbyfiles.files",
            Version::parse(version).unwrap(),
            1_764_000_000,
        );
        save_state(home, &state).unwrap();
    }

    fn write_artifact(home: &Path, version: &str, bytes: &[u8]) {
        let dir = home.join("install/com.crabbyfiles.files").join(version);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("artifact.bin"), bytes).unwrap();
        fs::write(dir.join("installed.txt"), "marker").unwrap();
    }

    #[test]
    fn journal_round_trip_and_strict_parse() {
        let t = txn(b"payload");
        assert_eq!(InstallTxn::decode(&t.encode()).unwrap(), t);
        assert!(InstallTxn::decode("nope").is_err());
        assert!(InstallTxn::decode(&t.encode().replace("size: 7", "size: 07x")).is_err());
        assert!(InstallTxn::decode(&format!("{}extra: 1\n", t.encode())).is_err());
        assert!(InstallTxn::decode(
            &t.encode()
                .replace(&t.sha256_hex, &t.sha256_hex.to_uppercase())
        )
        .is_err());
    }

    #[test]
    fn roll_forward_when_artifact_verifies_but_state_lags() {
        let tmp = TempDir::new("fwd");
        let home = &tmp.0;
        seed_state(home, "0.1.3");
        write_artifact(home, "0.1.3", b"old");
        begin_install(home, &txn(b"new-bytes")).unwrap();
        // Crash after artifact copy, before state save.
        write_artifact(home, "0.1.4", b"new-bytes");
        let (report, state) = recover_installs(home, 1_765_100_000).unwrap();
        assert_eq!(report.outcome, RecoveryOutcome::RolledForward);
        let state = state.unwrap();
        assert_eq!(
            state.installed["com.crabbyfiles.files"],
            Version::parse("0.1.4").unwrap()
        );
        assert!(pending_txn(home).unwrap().is_none());
        // Persisted, not just in memory.
        let loaded = load_state(home).unwrap().unwrap();
        assert_eq!(loaded.installed, state.installed);
        // Old version artifact untouched.
        assert_eq!(
            fs::read(home.join("install/com.crabbyfiles.files/0.1.3/artifact.bin")).unwrap(),
            b"old"
        );
    }

    #[test]
    fn roll_back_when_artifact_corrupt_or_missing() {
        for corrupt in [true, false] {
            let tmp = TempDir::new(if corrupt { "corrupt" } else { "missing" });
            let home = &tmp.0;
            seed_state(home, "0.1.3");
            write_artifact(home, "0.1.3", b"old");
            begin_install(home, &txn(b"new-bytes")).unwrap();
            if corrupt {
                write_artifact(home, "0.1.4", b"tampered!");
            }
            let (report, state) = recover_installs(home, 1_765_100_000).unwrap();
            assert_eq!(report.outcome, RecoveryOutcome::RolledBack);
            assert_eq!(
                state.unwrap().installed["com.crabbyfiles.files"],
                Version::parse("0.1.3").unwrap()
            );
            assert!(!home.join("install/com.crabbyfiles.files/0.1.4").exists());
            assert_eq!(
                fs::read(home.join("install/com.crabbyfiles.files/0.1.3/artifact.bin")).unwrap(),
                b"old"
            );
            assert!(pending_txn(home).unwrap().is_none());
        }
    }

    #[test]
    fn already_recorded_and_third_version_refusal_and_double_begin() {
        let tmp = TempDir::new("recorded");
        let home = &tmp.0;
        seed_state(home, "0.1.4");
        begin_install(home, &txn(b"new-bytes")).unwrap();
        assert!(
            begin_install(home, &txn(b"other")).is_err(),
            "one at a time"
        );
        write_artifact(home, "0.1.4", b"new-bytes");
        let (report, _) = recover_installs(home, 1).unwrap();
        assert_eq!(report.outcome, RecoveryOutcome::AlreadyRecorded);
        assert!(pending_txn(home).unwrap().is_none());

        // State moved to a third version: refuse, keep journal.
        seed_state(home, "0.2.0");
        begin_install(home, &txn(b"new-bytes")).unwrap();
        let (report, _) = recover_installs(home, 1).unwrap();
        assert!(matches!(report.outcome, RecoveryOutcome::Refused(_)));
        assert!(pending_txn(home).unwrap().is_some());
        // Commit only clears a matching journal.
        assert!(commit_install(
            home,
            "com.crabbyfiles.files",
            &Version::parse("9.9.9").unwrap()
        )
        .is_err());
        assert!(commit_install(
            home,
            "com.crabbyfiles.files",
            &Version::parse("0.1.4").unwrap()
        )
        .unwrap());
    }

    #[test]
    fn no_journal_and_malformed_journal() {
        let tmp = TempDir::new("none");
        let (report, _) = recover_installs(&tmp.0, 1).unwrap();
        assert_eq!(report.outcome, RecoveryOutcome::NoJournal);
        fs::write(txn_path(&tmp.0), "garbage\n").unwrap();
        let (report, _) = recover_installs(&tmp.0, 1).unwrap();
        assert!(matches!(report.outcome, RecoveryOutcome::Refused(_)));
        assert!(txn_path(&tmp.0).exists(), "malformed journal kept");
    }

    fn uninstall_txn(bytes: &[u8]) -> UninstallTxn {
        UninstallTxn {
            app_id: "com.crabbyfiles.files".into(),
            version: Version::parse("0.1.4").unwrap(),
            sha256_hex: hex_encode(&foundation::crypto::sha256(bytes)),
            size_bytes: bytes.len() as u64,
            started_unix: 1_765_000_000,
        }
    }

    #[test]
    fn uninstall_journal_round_trip_and_cross_pending_refusal() {
        let tmp = TempDir::new("uninstall-parse");
        let home = &tmp.0;
        let t = uninstall_txn(b"payload");
        assert_eq!(UninstallTxn::decode(&t.encode()).unwrap(), t);
        assert!(UninstallTxn::decode("nope").is_err());
        begin_uninstall(home, &t).unwrap();
        assert!(begin_install(home, &txn(b"new")).is_err(), "cross pending");
        assert!(begin_uninstall(home, &t).is_err(), "one at a time");
        assert!(commit_uninstall(
            home,
            "com.crabbyfiles.files",
            &Version::parse("9.9.9").unwrap()
        )
        .is_err());
        assert!(commit_uninstall(
            home,
            "com.crabbyfiles.files",
            &Version::parse("0.1.4").unwrap()
        )
        .unwrap());
        assert!(pending_uninstall_txn(home).unwrap().is_none());
    }

    #[test]
    fn uninstall_roll_back_when_removal_never_started() {
        let tmp = TempDir::new("uninstall-rollback");
        let home = &tmp.0;
        seed_state(home, "0.1.4");
        write_artifact(home, "0.1.4", b"payload");
        let t = begin_uninstall_for_installed(
            home,
            "com.crabbyfiles.files",
            &Version::parse("0.1.4").unwrap(),
            1_765_000_000,
        )
        .unwrap();
        assert_eq!(t.sha256_hex, uninstall_txn(b"payload").sha256_hex);
        let (report, state) = recover_uninstalls(home, 1_765_100_000).unwrap();
        assert_eq!(report.outcome, UninstallRecoveryOutcome::RolledBack);
        assert_eq!(
            state.unwrap().installed["com.crabbyfiles.files"],
            Version::parse("0.1.4").unwrap()
        );
        assert!(home
            .join("install/com.crabbyfiles.files/0.1.4/artifact.bin")
            .exists());
        assert!(pending_uninstall_txn(home).unwrap().is_none());
    }

    #[test]
    fn uninstall_roll_forward_on_partial_removal() {
        for stage in ["artifact-gone", "marker-gone", "both-gone"] {
            let tmp = TempDir::new(stage);
            let home = &tmp.0;
            seed_state(home, "0.1.4");
            write_artifact(home, "0.1.4", b"payload");
            write_artifact(home, "0.1.3", b"old");
            begin_uninstall(home, &uninstall_txn(b"payload")).unwrap();
            let dir = home.join("install/com.crabbyfiles.files/0.1.4");
            match stage {
                "artifact-gone" => fs::remove_file(dir.join("artifact.bin")).unwrap(),
                "marker-gone" => fs::remove_file(dir.join("installed.txt")).unwrap(),
                _ => {
                    fs::remove_file(dir.join("artifact.bin")).unwrap();
                    fs::remove_file(dir.join("installed.txt")).unwrap();
                }
            }
            let (report, state) = recover_uninstalls(home, 1_765_100_000).unwrap();
            assert_eq!(
                report.outcome,
                UninstallRecoveryOutcome::RolledForward,
                "{stage}"
            );
            assert!(!state
                .unwrap()
                .installed
                .contains_key("com.crabbyfiles.files"));
            assert!(!dir.exists(), "{stage}");
            // Other versions untouched; state persisted.
            assert_eq!(
                fs::read(home.join("install/com.crabbyfiles.files/0.1.3/artifact.bin")).unwrap(),
                b"old"
            );
            assert!(!load_state(home)
                .unwrap()
                .unwrap()
                .installed
                .contains_key("com.crabbyfiles.files"));
            assert!(pending_uninstall_txn(home).unwrap().is_none());
        }
    }

    #[test]
    fn uninstall_refusals_keep_journal_and_bytes() {
        // Tampered bytes with marker present.
        let tmp = TempDir::new("uninstall-tamper");
        let home = &tmp.0;
        seed_state(home, "0.1.4");
        write_artifact(home, "0.1.4", b"tampered");
        begin_uninstall(home, &uninstall_txn(b"payload")).unwrap();
        let (report, _) = recover_uninstalls(home, 1).unwrap();
        assert!(matches!(
            report.outcome,
            UninstallRecoveryOutcome::Refused(_)
        ));
        assert!(pending_uninstall_txn(home).unwrap().is_some());
        assert_eq!(
            fs::read(home.join("install/com.crabbyfiles.files/0.1.4/artifact.bin")).unwrap(),
            b"tampered"
        );
        // State records a different version.
        let tmp = TempDir::new("uninstall-third");
        let home = &tmp.0;
        seed_state(home, "0.2.0");
        begin_uninstall(home, &uninstall_txn(b"payload")).unwrap();
        let (report, _) = recover_uninstalls(home, 1).unwrap();
        assert!(matches!(
            report.outcome,
            UninstallRecoveryOutcome::Refused(_)
        ));
        assert!(pending_uninstall_txn(home).unwrap().is_some());
        // Malformed journal kept; no journal is a clean no-op.
        let tmp = TempDir::new("uninstall-malformed");
        let (report, _) = recover_uninstalls(&tmp.0, 1).unwrap();
        assert_eq!(report.outcome, UninstallRecoveryOutcome::NoJournal);
        fs::write(uninstall_txn_path(&tmp.0), "garbage\n").unwrap();
        let (report, _) = recover_uninstalls(&tmp.0, 1).unwrap();
        assert!(matches!(
            report.outcome,
            UninstallRecoveryOutcome::Refused(_)
        ));
        assert!(uninstall_txn_path(&tmp.0).exists());
    }
}

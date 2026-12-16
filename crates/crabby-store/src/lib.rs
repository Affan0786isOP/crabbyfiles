//! Crabby Store / Updater core (P1).
//!
//! What this is, honestly:
//! - A catalog model for the Crabby suite only. Entries come from a
//!   local manifest ([`builtin_catalog`] for the shipped preview), a
//!   signed manifest file loaded from disk, or a signed manifest
//!   fetched over HTTPS ([`remote`]). There is no production remote
//!   store service or signing key yet, no third-party catalog, no
//!   purchases, and no telemetry. Every suite app is free and
//!   MIT-licensed; "Get" never charges.
//! - An install / update / uninstall state machine
//!   ([`InstallState`] + [`Store::apply`]) with explicit legal
//!   transitions; illegal transitions are errors, never silent no-ops.
//! - A signed update manifest: canonical text bytes signed with
//!   Ed25519 via `foundation::verify` (audited pure-Rust
//!   `ed25519-dalek`, ADR 0002) and verified against a caller-pinned
//!   public key. Tampered manifests are rejected (see tests).
//!   Artifact bytes are checked against the manifest's SHA-256 + size
//!   before install. No production signing key exists yet, so the
//!   shipped app pins no key and says so; the test/demo key in the CLI
//!   is labeled test-only wherever it appears.
//! - Download progress modeling ([`DownloadProgress`]: percent,
//!   throughput, ETA), update checking against a local manifest
//!   file ([`check_updates`], [`load_signed_manifest_file`]), and
//!   remote update checking / verified download / install staging
//!   ([`remote`]: HTTPS via the Crabby TLS 1.3 stack, Ed25519
//!   manifest verification, SHA-256 artifact verification).
//!
//! What this is not yet: a production store. No store server or
//! production signing key exists, so the shipped app pins no key
//! and its GUI downloads stay clearly labeled simulated until a
//! remote manifest is configured (debug fixture or, later, the
//! pinned production key). Staging never executes an installer;
//! see `docs/SIGNING.md`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

pub mod agent;
pub mod remote;

pub use remote::{
    check_remote_updates, discard_staged, download_and_stage, fetch_bytes, fetch_remote_manifest,
    install_staged, parse_pubkey_hex, pending_staged, remote_config_from_env, require_secure_url,
    resolve_remote_config, stage_artifact_bytes, InstalledArtifact, RemoteConfig, RemoteError,
    StagedInstall, STORE_MANIFEST_URL, STORE_PUBLIC_KEY,
};

// ------------------------------------------------------------------ version

/// `MAJOR.MINOR.PATCH[-prerelease]`, compared numerically; a release
/// outranks its own prereleases (`1.0.0` > `1.0.0-rc1`).
#[derive(Clone, Debug, Eq)]
pub struct Version {
    pub parts: [u64; 3],
    pub prerelease: Vec<String>,
    pub raw: String,
}

impl Version {
    pub fn parse(raw: &str) -> Option<Version> {
        let raw = raw.trim().trim_start_matches('v');
        if raw.is_empty() {
            return None;
        }
        let (core, pre) = match raw.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (raw, None),
        };
        let mut parts = [0u64; 3];
        let mut seen = 0;
        for (i, piece) in core.split('.').enumerate() {
            if i >= 3 || piece.is_empty() || !piece.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            parts[i] = piece.parse().ok()?;
            seen += 1;
        }
        if seen == 0 {
            return None;
        }
        let prerelease = match pre {
            None => Vec::new(),
            Some(p) => {
                if p.is_empty() || p.split('.').any(|s| s.is_empty()) {
                    return None;
                }
                p.split('.').map(|s| s.to_string()).collect()
            }
        };
        Some(Version {
            parts,
            prerelease,
            raw: raw.to_string(),
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.raw)
    }
}
impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}
impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        match self.parts.cmp(&other.parts) {
            Equal => {}
            ord => return ord,
        }
        match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
            (true, true) => Equal,
            (true, false) => Greater,
            (false, true) => Less,
            (false, false) => {
                for (a, b) in self.prerelease.iter().zip(&other.prerelease) {
                    let ord = match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(x), Ok(y)) => x.cmp(&y),
                        (Ok(_), Err(_)) => Less,
                        (Err(_), Ok(_)) => Greater,
                        (Err(_), Err(_)) => a.cmp(b),
                    };
                    if ord != Equal {
                        return ord;
                    }
                }
                self.prerelease.len().cmp(&other.prerelease.len())
            }
        }
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

// ------------------------------------------------------------------ catalog

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Files,
    System,
    Developer,
    Productivity,
    Suite,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Files => "Files",
            Category::System => "System",
            Category::Developer => "Developer tools",
            Category::Productivity => "Productivity",
            Category::Suite => "Crabby suite",
        }
    }
    pub const ALL: [Category; 5] = [
        Category::Files,
        Category::System,
        Category::Developer,
        Category::Productivity,
        Category::Suite,
    ];
}

/// Honest availability. `Planned` entries are roadmap items shown for
/// transparency; they have no version, no size, and cannot install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    /// Released (pre-release builds today; unsigned, labeled as such).
    Available,
    /// Built and usable, not yet a numbered public release.
    Preview,
    /// On the roadmap; not built yet.
    Planned,
}

impl Availability {
    pub fn label(self) -> &'static str {
        match self {
            Availability::Available => "Available",
            Availability::Preview => "Preview",
            Availability::Planned => "Planned",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseNote {
    pub version: String,
    /// ISO date `YYYY-MM-DD`, or empty when not dated.
    pub date: String,
    pub highlights: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct AppEntry {
    /// Stable reverse-style id, e.g. `com.crabbyfiles.files`.
    pub id: String,
    pub name: String,
    pub tagline: String,
    pub description: String,
    pub category: Category,
    /// `None` for planned apps that have no build yet.
    pub version: Option<Version>,
    /// Download size when a real artifact size is known. `None` is
    /// shown as "size varies by platform" rather than invented.
    pub size_bytes: Option<u64>,
    pub publisher: String,
    pub license: String,
    pub availability: Availability,
    pub platforms: Vec<&'static str>,
    pub release_notes: Vec<ReleaseNote>,
}

impl AppEntry {
    pub fn installable(&self) -> bool {
        self.availability != Availability::Planned && self.version.is_some()
    }
    pub fn version_label(&self) -> String {
        match &self.version {
            Some(v) => format!("v{v}"),
            None => "No release yet".to_string(),
        }
    }
    pub fn size_label(&self) -> String {
        match self.size_bytes {
            Some(n) => format_bytes(n),
            None if self.availability == Availability::Planned => "—".to_string(),
            None => "Varies by platform".to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Catalog {
    pub apps: Vec<AppEntry>,
    /// Where these entries came from, shown in the UI verbatim so a
    /// local/preview catalog is never mistaken for a live store.
    pub source_label: String,
}

impl Catalog {
    pub fn get(&self, id: &str) -> Option<&AppEntry> {
        self.apps.iter().find(|a| a.id == id)
    }
    /// Case-insensitive substring search over name/tagline/category,
    /// optionally restricted to one category. Empty query = all.
    pub fn search<'a>(&'a self, query: &str, category: Option<Category>) -> Vec<&'a AppEntry> {
        let q = query.trim().to_lowercase();
        self.apps
            .iter()
            .filter(|a| category.is_none_or(|c| a.category == c))
            .filter(|a| {
                q.is_empty()
                    || a.name.to_lowercase().contains(&q)
                    || a.tagline.to_lowercase().contains(&q)
                    || a.category.label().to_lowercase().contains(&q)
            })
            .collect()
    }
}

fn entry(
    id: &str,
    name: &str,
    tagline: &str,
    description: &str,
    category: Category,
    version: Option<&str>,
    availability: Availability,
    notes: Vec<ReleaseNote>,
) -> AppEntry {
    AppEntry {
        id: id.to_string(),
        name: name.to_string(),
        tagline: tagline.to_string(),
        description: description.to_string(),
        category,
        version: version.and_then(Version::parse),
        // Real artifact sizes differ per OS/arch and are not pinned
        // here; a signed manifest carries the exact size per artifact.
        size_bytes: None,
        publisher: "CrabbyFiles".to_string(),
        license: "MIT (free, open source)".to_string(),
        availability,
        platforms: vec!["Windows", "Linux", "macOS"],
        release_notes: notes,
    }
}

/// The shipped preview catalog: real Crabby suite apps at their real
/// workspace versions, plus roadmap apps labeled `Planned`. Sizes are
/// deliberately not invented (see [`AppEntry::size_bytes`]).
pub fn builtin_catalog() -> Catalog {
    let apps = vec![
        entry(
            "com.crabbyfiles.files",
            "CrabbyFiles",
            "Fast file explorer with a familiar Windows feel",
            "A polished cross-platform file explorer built on the Crabby UI engine: own platform layer, CPU renderer, and text engine in pure Rust. Tabs, search, previews, and nearby sharing, with no telemetry.",
            Category::Files,
            Some("0.1.3"),
            Availability::Available,
            vec![ReleaseNote {
                version: "0.1.3".into(),
                date: "2026-12-14".into(),
                highlights: vec![
                    "Fixed blank text on Arch Linux (first real-user bug report)".into(),
                    "Pre-release builds for Windows, Linux, and macOS (unsigned)".into(),
                ],
            }],
        ),
        entry(
            "com.crabbyfiles.task-manager",
            "Crabby Task Manager",
            "CPU, memory, and process manager",
            "Live CPU (total, per-core, history graph), memory and swap, and a sortable, searchable process table with guarded End task. Same engine and themes as CrabbyFiles.",
            Category::System,
            Some("0.1.3"),
            Availability::Preview,
            vec![],
        ),
        entry(
            "com.crabbyfiles.terminal",
            "Crabby Terminal",
            "Tabbed terminal on the Crabby engine",
            "A native tabbed terminal with profiles and sessions, rendered by the Crabby engine instead of a webview.",
            Category::Developer,
            Some("0.1.3"),
            Availability::Preview,
            vec![],
        ),
        entry(
            "com.crabbyfiles.shell",
            "Crabby Shell",
            "Taskbar, launcher, and control center layer",
            "A shell layer (taskbar, Start/launcher, control center) over your existing window manager — not a shell replacement. Boot-proven in the Crabby distro image.",
            Category::System,
            Some("0.1.3"),
            Availability::Preview,
            vec![],
        ),
        entry(
            "com.crabbyfiles.store",
            "Crabby Store",
            "Suite catalog and signed updater (this app)",
            "Browse the Crabby suite, see what is installed, and check for updates against an Ed25519-signed manifest (local file or HTTPS). Free apps only; no purchases and no telemetry.",
            Category::Suite,
            Some("0.1.0"),
            Availability::Preview,
            vec![ReleaseNote {
                version: "0.1.0".into(),
                date: String::new(),
                highlights: vec![
                    "Catalog, install/update state machine, signed-manifest verification".into(),
                ],
            }],
        ),
        entry(
            "com.crabbyfiles.widgets",
            "Crabby Widgets",
            "Widget board: clock, calendar, system and notes",
            "A reorderable widget dashboard on the Crabby UI engine: live clock, mini calendar, system/battery/network readouts, notes and to-dos. Weather and media show an honest not-connected state until a provider/session backend is wired.",
            Category::Productivity,
            Some("0.1.3"),
            Availability::Preview,
            vec![],
        ),
        entry(
            "com.crabbyfiles.text-editor",
            "Crabby Text Editor",
            "Planned: lightweight editor on the Crabby engine",
            "Roadmap app (suite Phase 3). Not built yet; listed so the suite direction is visible, not installable.",
            Category::Productivity,
            None,
            Availability::Planned,
            vec![],
        ),
        entry(
            "com.crabbyfiles.image-viewer",
            "Crabby Image Viewer",
            "Planned: fast image viewing and light edits",
            "Roadmap app (suite Phase 3). Not built yet; listed so the suite direction is visible, not installable.",
            Category::Productivity,
            None,
            Availability::Planned,
            vec![],
        ),
    ];
    Catalog {
        apps,
        source_label: "Local catalog manifest (preview) — no remote store service".to_string(),
    }
}

/// Human byte size, binary units, one decimal past KB.
pub fn format_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

// ---------------------------------------------------------- download progress

/// Byte-count progress for one artifact download. Time is supplied by
/// the caller (elapsed seconds) so the model stays deterministic and
/// testable; the GUI feeds it a real clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: u64,
}

impl DownloadProgress {
    pub fn new(total: u64) -> Self {
        Self {
            downloaded: 0,
            total,
        }
    }
    /// Record progress; clamped so a buggy transport can never report
    /// more than the signed manifest size.
    pub fn advance_to(&mut self, downloaded: u64) {
        self.downloaded = downloaded.min(self.total);
    }
    pub fn advance_by(&mut self, delta: u64) {
        self.advance_to(self.downloaded.saturating_add(delta));
    }
    pub fn fraction(&self) -> f64 {
        if self.total == 0 {
            return 1.0;
        }
        self.downloaded as f64 / self.total as f64
    }
    pub fn percent(&self) -> u32 {
        (self.fraction() * 100.0).round() as u32
    }
    pub fn is_complete(&self) -> bool {
        self.downloaded >= self.total
    }
    pub fn remaining(&self) -> u64 {
        self.total.saturating_sub(self.downloaded)
    }
    /// Bytes/sec over `elapsed_secs`; `None` before any measurable time.
    pub fn bytes_per_sec(&self, elapsed_secs: f64) -> Option<f64> {
        if elapsed_secs <= 0.0 || self.downloaded == 0 {
            None
        } else {
            Some(self.downloaded as f64 / elapsed_secs)
        }
    }
    /// Estimated seconds left at the average rate; `None` when the
    /// rate is unknown, `Some(0)` when complete.
    pub fn eta_secs(&self, elapsed_secs: f64) -> Option<f64> {
        if self.is_complete() {
            return Some(0.0);
        }
        self.bytes_per_sec(elapsed_secs)
            .map(|rate| self.remaining() as f64 / rate)
    }
    pub fn label(&self, elapsed_secs: f64) -> String {
        let mut s = format!(
            "{} of {} ({}%)",
            format_bytes(self.downloaded),
            format_bytes(self.total),
            self.percent()
        );
        if let Some(rate) = self.bytes_per_sec(elapsed_secs) {
            s.push_str(&format!(" · {}/s", format_bytes(rate as u64)));
        }
        if let Some(eta) = self.eta_secs(elapsed_secs) {
            if eta > 0.0 {
                s.push_str(&format!(" · {} left", format_duration(eta)));
            }
        }
        s
    }
}

pub fn format_duration(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    }
}

// ------------------------------------------------------------- state machine

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailStage {
    Download,
    Verify,
    Install,
    Uninstall,
}

impl FailStage {
    pub fn label(self) -> &'static str {
        match self {
            FailStage::Download => "Download",
            FailStage::Verify => "Verification",
            FailStage::Install => "Install",
            FailStage::Uninstall => "Uninstall",
        }
    }
}

/// Per-app install lifecycle. Busy states carry the data the UI needs
/// (progress, from/to versions) so rendering never guesses.
#[derive(Clone, Debug, PartialEq)]
pub enum InstallState {
    NotInstalled,
    Queued {
        target: Version,
    },
    Downloading {
        target: Version,
        progress: DownloadProgress,
        /// Installed version being replaced, when this is an update.
        updating_from: Option<Version>,
    },
    Verifying {
        target: Version,
        updating_from: Option<Version>,
    },
    Installing {
        target: Version,
        updating_from: Option<Version>,
    },
    Installed {
        version: Version,
    },
    UpdateAvailable {
        installed: Version,
        available: Version,
    },
    Uninstalling {
        version: Version,
    },
    Failed {
        stage: FailStage,
        reason: String,
        /// Version still usable on disk, if any (failed update keeps
        /// the old install; failed first install keeps nothing).
        installed: Option<Version>,
        retryable: bool,
    },
}

impl InstallState {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            InstallState::Queued { .. }
                | InstallState::Downloading { .. }
                | InstallState::Verifying { .. }
                | InstallState::Installing { .. }
                | InstallState::Uninstalling { .. }
        )
    }
    pub fn installed_version(&self) -> Option<&Version> {
        match self {
            InstallState::Installed { version } => Some(version),
            InstallState::UpdateAvailable { installed, .. } => Some(installed),
            InstallState::Downloading { updating_from, .. }
            | InstallState::Verifying { updating_from, .. }
            | InstallState::Installing { updating_from, .. } => updating_from.as_ref(),
            InstallState::Uninstalling { version } => Some(version),
            InstallState::Failed { installed, .. } => installed.as_ref(),
            InstallState::NotInstalled | InstallState::Queued { .. } => None,
        }
    }
    /// Short chip text for cards/lists.
    pub fn chip_label(&self) -> String {
        match self {
            InstallState::NotInstalled => "Not installed".into(),
            InstallState::Queued { .. } => "Queued".into(),
            InstallState::Downloading { progress, .. } => {
                format!("Downloading {}%", progress.percent())
            }
            InstallState::Verifying { .. } => "Verifying signature".into(),
            InstallState::Installing { .. } => "Installing".into(),
            InstallState::Installed { version } => format!("Installed v{version}"),
            InstallState::UpdateAvailable { available, .. } => {
                format!("Update to v{available}")
            }
            InstallState::Uninstalling { .. } => "Uninstalling".into(),
            InstallState::Failed { stage, .. } => format!("{} failed", stage.label()),
        }
    }
}

#[derive(Clone, Debug)]
pub enum StoreEvent {
    /// User asked to install (from NotInstalled / Failed-retryable)
    /// or update (from UpdateAvailable). `total_bytes` is the signed
    /// manifest size when known.
    RequestInstall {
        target: Version,
        total_bytes: u64,
    },
    DownloadStarted,
    DownloadProgressed {
        downloaded: u64,
    },
    DownloadFinished,
    /// Artifact hash + manifest signature checked OK.
    VerificationPassed,
    InstallFinished,
    RequestUninstall,
    UninstallFinished,
    /// An update check found a newer version than installed.
    UpdateFound {
        available: Version,
    },
    /// An update check found nothing newer (clears a stale offer).
    UpdateCleared,
    Failed {
        stage: FailStage,
        reason: String,
        retryable: bool,
    },
    /// User cancelled a queued/downloading operation.
    Cancelled,
    /// Dismiss a failure, returning to the pre-failure resting state.
    DismissFailure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitionError {
    pub from: String,
    pub event: String,
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "illegal store transition: {} on state {}",
            self.event, self.from
        )
    }
}
impl std::error::Error for TransitionError {}

fn state_name(s: &InstallState) -> &'static str {
    match s {
        InstallState::NotInstalled => "NotInstalled",
        InstallState::Queued { .. } => "Queued",
        InstallState::Downloading { .. } => "Downloading",
        InstallState::Verifying { .. } => "Verifying",
        InstallState::Installing { .. } => "Installing",
        InstallState::Installed { .. } => "Installed",
        InstallState::UpdateAvailable { .. } => "UpdateAvailable",
        InstallState::Uninstalling { .. } => "Uninstalling",
        InstallState::Failed { .. } => "Failed",
    }
}

fn event_name(e: &StoreEvent) -> &'static str {
    match e {
        StoreEvent::RequestInstall { .. } => "RequestInstall",
        StoreEvent::DownloadStarted => "DownloadStarted",
        StoreEvent::DownloadProgressed { .. } => "DownloadProgressed",
        StoreEvent::DownloadFinished => "DownloadFinished",
        StoreEvent::VerificationPassed => "VerificationPassed",
        StoreEvent::InstallFinished => "InstallFinished",
        StoreEvent::RequestUninstall => "RequestUninstall",
        StoreEvent::UninstallFinished => "UninstallFinished",
        StoreEvent::UpdateFound { .. } => "UpdateFound",
        StoreEvent::UpdateCleared => "UpdateCleared",
        StoreEvent::Failed { .. } => "Failed",
        StoreEvent::Cancelled => "Cancelled",
        StoreEvent::DismissFailure => "DismissFailure",
    }
}

/// Pure transition function: `(state, event) -> Result<state>`.
/// `pending_total` remembers the queued download size between
/// `RequestInstall` and `DownloadStarted` (kept by [`Store`]).
pub fn transition(
    state: &InstallState,
    event: &StoreEvent,
    pending_total: u64,
) -> Result<InstallState, TransitionError> {
    use InstallState as S;
    use StoreEvent as E;
    let illegal = || TransitionError {
        from: state_name(state).to_string(),
        event: event_name(event).to_string(),
    };
    match (state, event) {
        // --- start install / update / retry
        (S::NotInstalled, E::RequestInstall { target, .. }) => Ok(S::Queued {
            target: target.clone(),
        }),
        (
            S::Failed {
                retryable: true, ..
            },
            E::RequestInstall { target, .. },
        ) => Ok(S::Queued {
            target: target.clone(),
        }),
        (S::UpdateAvailable { available, .. }, E::RequestInstall { target, .. })
            if target == available =>
        {
            Ok(S::Queued {
                target: target.clone(),
            })
        }
        // Reinstall same/newer over an installed app is an update path.
        (S::Installed { version }, E::RequestInstall { target, .. }) if target > version => {
            Ok(S::Queued {
                target: target.clone(),
            })
        }
        // --- download
        (S::Queued { target }, E::DownloadStarted) => Ok(S::Downloading {
            target: target.clone(),
            progress: DownloadProgress::new(pending_total),
            updating_from: None,
        }),
        (
            S::Downloading {
                target,
                progress,
                updating_from,
            },
            E::DownloadProgressed { downloaded },
        ) => {
            let mut progress = *progress;
            progress.advance_to(*downloaded);
            Ok(S::Downloading {
                target: target.clone(),
                progress,
                updating_from: updating_from.clone(),
            })
        }
        (
            S::Downloading {
                target,
                progress,
                updating_from,
            },
            E::DownloadFinished,
        ) if progress.is_complete() => Ok(S::Verifying {
            target: target.clone(),
            updating_from: updating_from.clone(),
        }),
        // --- verify + install
        (
            S::Verifying {
                target,
                updating_from,
            },
            E::VerificationPassed,
        ) => Ok(S::Installing {
            target: target.clone(),
            updating_from: updating_from.clone(),
        }),
        (S::Installing { target, .. }, E::InstallFinished) => Ok(S::Installed {
            version: target.clone(),
        }),
        // --- uninstall
        (S::Installed { version }, E::RequestUninstall) => Ok(S::Uninstalling {
            version: version.clone(),
        }),
        (S::UpdateAvailable { installed, .. }, E::RequestUninstall) => Ok(S::Uninstalling {
            version: installed.clone(),
        }),
        (S::Uninstalling { .. }, E::UninstallFinished) => Ok(S::NotInstalled),
        // --- update offers
        (S::Installed { version }, E::UpdateFound { available }) if available > version => {
            Ok(S::UpdateAvailable {
                installed: version.clone(),
                available: available.clone(),
            })
        }
        (S::UpdateAvailable { installed, .. }, E::UpdateFound { available })
            if available > installed =>
        {
            Ok(S::UpdateAvailable {
                installed: installed.clone(),
                available: available.clone(),
            })
        }
        (S::UpdateAvailable { installed, .. }, E::UpdateCleared) => Ok(S::Installed {
            version: installed.clone(),
        }),
        (S::Installed { .. }, E::UpdateCleared) => Ok(state.clone()),
        // --- failure from any busy state; old install survives
        (
            s,
            E::Failed {
                stage,
                reason,
                retryable,
            },
        ) if s.is_busy() => Ok(S::Failed {
            stage: *stage,
            reason: reason.clone(),
            installed: s.installed_version().cloned(),
            retryable: *retryable,
        }),
        // --- cancel queued/downloading; back to resting state
        (S::Queued { .. }, E::Cancelled) => Ok(S::NotInstalled),
        (
            S::Downloading {
                updating_from: Some(v),
                target,
                ..
            },
            E::Cancelled,
        ) => Ok(S::UpdateAvailable {
            installed: v.clone(),
            available: target.clone(),
        }),
        (
            S::Downloading {
                updating_from: None,
                ..
            },
            E::Cancelled,
        ) => Ok(S::NotInstalled),
        // --- dismiss failure
        (
            S::Failed {
                installed: Some(v), ..
            },
            E::DismissFailure,
        ) => Ok(S::Installed { version: v.clone() }),
        (
            S::Failed {
                installed: None, ..
            },
            E::DismissFailure,
        ) => Ok(S::NotInstalled),
        _ => Err(illegal()),
    }
}

/// The store's per-app state registry. Unknown ids read as
/// `NotInstalled`; only catalog ids should ever be written.
#[derive(Clone, Debug, Default)]
pub struct Store {
    states: BTreeMap<String, InstallState>,
    pending_totals: BTreeMap<String, u64>,
    /// Version being replaced, remembered across Queued -> Downloading
    /// so a failed/cancelled update restores the old install.
    updating_from: BTreeMap<String, Version>,
}

impl Store {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn state(&self, app_id: &str) -> InstallState {
        self.states
            .get(app_id)
            .cloned()
            .unwrap_or(InstallState::NotInstalled)
    }
    pub fn set_installed(&mut self, app_id: &str, version: Version) {
        self.states
            .insert(app_id.to_string(), InstallState::Installed { version });
    }
    pub fn installed(&self) -> Vec<(&String, &Version)> {
        self.states
            .iter()
            .filter_map(|(id, s)| s.installed_version().map(|v| (id, v)))
            .collect()
    }
    pub fn updates_pending(&self) -> usize {
        self.states
            .values()
            .filter(|s| matches!(s, InstallState::UpdateAvailable { .. }))
            .count()
    }
    pub fn apply(
        &mut self,
        app_id: &str,
        event: StoreEvent,
    ) -> Result<InstallState, TransitionError> {
        let current = self.state(app_id);
        if let StoreEvent::RequestInstall { total_bytes, .. } = &event {
            self.pending_totals.insert(app_id.to_string(), *total_bytes);
            if let Some(v) = current.installed_version() {
                self.updating_from.insert(app_id.to_string(), v.clone());
            } else {
                self.updating_from.remove(app_id);
            }
        }
        let pending = self.pending_totals.get(app_id).copied().unwrap_or(0);
        let mut next = transition(&current, &event, pending)?;
        // Stamp the remembered replaced-version onto busy states.
        if let InstallState::Downloading { updating_from, .. } = &mut next {
            if updating_from.is_none() {
                *updating_from = self.updating_from.get(app_id).cloned();
            }
        }
        if matches!(
            next,
            InstallState::Installed { .. } | InstallState::NotInstalled
        ) {
            self.pending_totals.remove(app_id);
            self.updating_from.remove(app_id);
        }
        self.states.insert(app_id.to_string(), next.clone());
        Ok(next)
    }
}

// --------------------------------------------------------- signed manifest
//
// Envelope format (UTF-8 text, LF lines):
//
//   crabby-store-manifest v1
//   channel: stable
//   generated-at: 2026-12-15T00:00:00Z
//   app: <id>|<version>|<size_bytes>|<sha256_hex>|<url>|<notes>
//   ...
//   signature: <128 hex chars, Ed25519 over all bytes above this line>
//
// The signed bytes are exactly the canonical serialization produced
// by `Manifest::canonical_bytes` (entries sorted by id, fields
// validated to contain no `|` or newline). Verification recomputes
// the canonical bytes from the parsed manifest and checks the
// signature against a caller-pinned public key, so any tampering
// with version, size, hash, URL, or notes invalidates it.

pub const MANIFEST_HEADER: &str = "crabby-store-manifest v1";
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    pub app_id: String,
    pub version: Version,
    pub size_bytes: u64,
    pub sha256_hex: String,
    /// `https://…` download URL, or a local relative path for
    /// file-based distribution. Plain `http://` is refused.
    pub url: String,
    pub release_notes: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub channel: String,
    pub generated_at: String,
    pub entries: Vec<ManifestEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    Invalid(String),
    BadSignature,
    Io(String),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::Invalid(m) => write!(f, "invalid update manifest: {m}"),
            ManifestError::BadSignature => {
                write!(f, "update manifest signature did not verify; refusing")
            }
            ManifestError::Io(m) => write!(f, "update manifest I/O error: {m}"),
        }
    }
}
impl std::error::Error for ManifestError {}

fn invalid<T>(msg: impl Into<String>) -> Result<T, ManifestError> {
    Err(ManifestError::Invalid(msg.into()))
}

fn field_ok(s: &str) -> bool {
    !s.is_empty() && !s.contains(['|', '\n', '\r'])
}

impl Manifest {
    pub fn validate(&self) -> Result<(), ManifestError> {
        if !field_ok(&self.channel)
            || !self
                .channel
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return invalid("channel must be a bare [A-Za-z0-9_-] name");
        }
        // Fixed-width UTC so lexical comparison is chronological;
        // the agent facade uses it for anti-rollback (a replayed
        // older signed manifest must not downgrade anyone).
        let g = self.generated_at.as_bytes();
        let generated_ok = g.len() == 20
            && g[4] == b'-'
            && g[7] == b'-'
            && g[10] == b'T'
            && g[13] == b':'
            && g[16] == b':'
            && g[19] == b'Z'
            && g.iter()
                .enumerate()
                .all(|(i, b)| matches!(i, 4 | 7 | 10 | 13 | 16 | 19) || b.is_ascii_digit());
        if !generated_ok {
            return invalid("generated-at must be YYYY-MM-DDTHH:MM:SSZ (UTC)");
        }
        let mut seen = std::collections::BTreeSet::new();
        for e in &self.entries {
            // App ids become directory names at install time, so
            // they are a strict reverse-DNS-ish charset: no path
            // separators, no "..", no leading/trailing dot.
            if !field_ok(&e.app_id)
                || e.app_id.starts_with('.')
                || e.app_id.ends_with('.')
                || e.app_id.contains("..")
                || !e
                    .app_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            {
                return invalid(format!("bad app id {:?}", e.app_id));
            }
            if !seen.insert(e.app_id.clone()) {
                return invalid(format!("duplicate app id {}", e.app_id));
            }
            if e.size_bytes == 0 || e.size_bytes > MAX_ARTIFACT_BYTES {
                return invalid(format!("implausible size for {}", e.app_id));
            }
            if e.sha256_hex.len() != 64 || !e.sha256_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return invalid(format!("bad sha256 for {}", e.app_id));
            }
            if !field_ok(&e.url) {
                return invalid(format!("bad url for {}", e.app_id));
            }
            // https, loopback http (local fixtures/dev servers
            // only), or a local relative path. Plain http to any
            // other host is refused even inside a signed manifest.
            // Relative paths must stay relative on every OS: no
            // ".." components, backslashes, or drive colon.
            let url_ok = e.url.starts_with("https://")
                || e.url.starts_with("http://127.0.0.1")
                || e.url.starts_with("http://localhost")
                || e.url.starts_with("http://[::1]")
                || (!e.url.contains("://")
                    && !e.url.starts_with('/')
                    && !e.url.contains('\\')
                    && !e.url.contains(':')
                    && e.url
                        .split('/')
                        .all(|c| !c.is_empty() && c != "." && c != ".."));
            if !url_ok {
                return invalid(format!(
                    "url for {} must be https, loopback http, or a local relative path",
                    e.app_id
                ));
            }
            if e.release_notes.contains(['|', '\n', '\r']) {
                return invalid(format!(
                    "release notes for {} must be single-line",
                    e.app_id
                ));
            }
        }
        Ok(())
    }

    /// Deterministic bytes the signature covers (entries sorted by id).
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut entries: Vec<&ManifestEntry> = self.entries.iter().collect();
        entries.sort_by(|a, b| a.app_id.cmp(&b.app_id));
        let mut out = String::new();
        out.push_str(MANIFEST_HEADER);
        out.push('\n');
        out.push_str(&format!("channel: {}\n", self.channel));
        out.push_str(&format!("generated-at: {}\n", self.generated_at));
        for e in entries {
            out.push_str(&format!(
                "app: {}|{}|{}|{}|{}|{}\n",
                e.app_id,
                e.version.raw,
                e.size_bytes,
                e.sha256_hex.to_lowercase(),
                e.url,
                e.release_notes
            ));
        }
        out.into_bytes()
    }

    pub fn entry(&self, app_id: &str) -> Option<&ManifestEntry> {
        self.entries.iter().find(|e| e.app_id == app_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedManifest {
    pub manifest: Manifest,
    pub signature: [u8; 64],
}

impl SignedManifest {
    /// Sign with a 32-byte Ed25519 seed. Release tooling only: the
    /// seed must live offline, never on a server or in the app.
    pub fn sign(manifest: Manifest, seed: &[u8; 32]) -> Result<SignedManifest, ManifestError> {
        manifest.validate()?;
        let signature = foundation::verify::sign_ed25519(seed, &manifest.canonical_bytes());
        Ok(SignedManifest {
            manifest,
            signature,
        })
    }

    pub fn verify(&self, public_key: &[u8; 32]) -> Result<(), ManifestError> {
        self.manifest.validate()?;
        if foundation::verify::verify_ed25519(
            public_key,
            &self.manifest.canonical_bytes(),
            &self.signature,
        ) {
            Ok(())
        } else {
            Err(ManifestError::BadSignature)
        }
    }

    pub fn to_text(&self) -> String {
        let mut s = String::from_utf8(self.manifest.canonical_bytes())
            .expect("canonical manifest is UTF-8");
        s.push_str(&format!("signature: {}\n", hex_encode(&self.signature)));
        s
    }

    /// Parse the envelope. Does NOT verify — call [`Self::verify`]
    /// with the pinned key before trusting any entry.
    pub fn parse(text: &str) -> Result<SignedManifest, ManifestError> {
        let (manifest, signature) = Self::parse_envelope(text, true)?;
        Ok(SignedManifest {
            manifest,
            signature: signature.expect("required signature checked"),
        })
    }

    /// Parse an *unsigned* manifest (release tooling input for
    /// `--sign-manifest`). Refuses input that already carries a
    /// signature line, so re-signing is never accidental.
    pub fn parse_unsigned(text: &str) -> Result<Manifest, ManifestError> {
        let (manifest, signature) = Self::parse_envelope(text, false)?;
        if signature.is_some() {
            return invalid("manifest already has a signature line");
        }
        Ok(manifest)
    }

    fn parse_envelope(
        text: &str,
        require_signature: bool,
    ) -> Result<(Manifest, Option<[u8; 64]>), ManifestError> {
        if text.len() > MAX_MANIFEST_BYTES {
            return invalid("manifest too large");
        }
        let mut lines = text.lines();
        if lines.next() != Some(MANIFEST_HEADER) {
            return invalid("missing manifest header");
        }
        let mut channel = None;
        let mut generated_at = None;
        let mut entries = Vec::new();
        let mut signature = None;
        for line in lines {
            if line.is_empty() {
                continue;
            }
            if let Some(v) = line.strip_prefix("channel: ") {
                channel = Some(v.to_string());
            } else if let Some(v) = line.strip_prefix("generated-at: ") {
                generated_at = Some(v.to_string());
            } else if let Some(v) = line.strip_prefix("app: ") {
                let f: Vec<&str> = v.split('|').collect();
                if f.len() != 6 {
                    return invalid(format!("app line needs 6 fields: {line:?}"));
                }
                let version = Version::parse(f[1])
                    .ok_or_else(|| ManifestError::Invalid(format!("bad version {:?}", f[1])))?;
                let size_bytes: u64 = f[2]
                    .parse()
                    .map_err(|_| ManifestError::Invalid(format!("bad size {:?}", f[2])))?;
                entries.push(ManifestEntry {
                    app_id: f[0].to_string(),
                    version,
                    size_bytes,
                    sha256_hex: f[3].to_lowercase(),
                    url: f[4].to_string(),
                    release_notes: f[5].to_string(),
                });
            } else if let Some(v) = line.strip_prefix("signature: ") {
                let bytes = hex_decode(v.trim())
                    .ok_or_else(|| ManifestError::Invalid("signature is not hex".into()))?;
                signature =
                    Some(<[u8; 64]>::try_from(bytes.as_slice()).map_err(|_| {
                        ManifestError::Invalid("signature must be 64 bytes".into())
                    })?);
            } else {
                return invalid(format!("unknown manifest line: {line:?}"));
            }
        }
        let manifest = Manifest {
            channel: channel.ok_or_else(|| ManifestError::Invalid("missing channel".into()))?,
            generated_at: generated_at
                .ok_or_else(|| ManifestError::Invalid("missing generated-at".into()))?,
            entries,
        };
        manifest.validate()?;
        if require_signature && signature.is_none() {
            return invalid("missing signature");
        }
        Ok((manifest, signature))
    }
}

/// Load + verify a signed manifest from a local file (USB, shared
/// folder, downloaded by hand). The remote transport in
/// [`remote::fetch_remote_manifest`] reuses this same verification
/// before trusting entries.
pub fn load_signed_manifest_file(
    path: &Path,
    public_key: &[u8; 32],
) -> Result<Manifest, ManifestError> {
    // Bounded read: never slurp an unbounded file just to discover
    // in parse() that it exceeds MAX_MANIFEST_BYTES.
    let text = {
        use std::io::Read as _;
        let file = std::fs::File::open(path)
            .map_err(|e| ManifestError::Io(format!("{}: {e}", path.display())))?;
        let mut buf = Vec::new();
        file.take((MAX_MANIFEST_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| ManifestError::Io(format!("{}: {e}", path.display())))?;
        String::from_utf8(buf)
            .map_err(|_| ManifestError::Invalid("manifest is not UTF-8".into()))?
    };
    let signed = SignedManifest::parse(&text)?;
    signed.verify(public_key)?;
    Ok(signed.manifest)
}

/// Check downloaded artifact bytes against a (verified) manifest
/// entry: exact size + SHA-256. Run before staging/installing.
pub fn verify_artifact(bytes: &[u8], entry: &ManifestEntry) -> bool {
    bytes.len() as u64 == entry.size_bytes
        && hex_encode(&foundation::crypto::sha256(bytes)) == entry.sha256_hex.to_lowercase()
}

// ------------------------------------------------------------ update check

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateOffer {
    pub app_id: String,
    pub installed: Version,
    pub available: Version,
    pub size_bytes: u64,
    pub release_notes: String,
}

/// Compare installed versions against a verified manifest. Only
/// strictly newer versions are offered (downgrades and same-version
/// entries are ignored); manifest entries for apps that are not
/// installed are not updates and are skipped.
pub fn check_updates(installed: &[(String, Version)], manifest: &Manifest) -> Vec<UpdateOffer> {
    let mut offers = Vec::new();
    for (app_id, version) in installed {
        if let Some(entry) = manifest.entry(app_id) {
            if entry.version > *version {
                offers.push(UpdateOffer {
                    app_id: app_id.clone(),
                    installed: version.clone(),
                    available: entry.version.clone(),
                    size_bytes: entry.size_bytes,
                    release_notes: entry.release_notes.clone(),
                });
            }
        }
    }
    offers.sort_by(|a, b| a.app_id.cmp(&b.app_id));
    offers
}

/// Apply update-check results to the store registry: offers become
/// `UpdateAvailable`, previously offered apps with no offer anymore
/// are cleared back to `Installed`. Busy apps are left alone.
pub fn apply_update_offers(store: &mut Store, offers: &[UpdateOffer], known_ids: &[String]) {
    let offered: std::collections::BTreeSet<&str> =
        offers.iter().map(|o| o.app_id.as_str()).collect();
    for offer in offers {
        let _ = store.apply(
            &offer.app_id,
            StoreEvent::UpdateFound {
                available: offer.available.clone(),
            },
        );
    }
    for id in known_ids {
        if !offered.contains(id.as_str())
            && matches!(store.state(id), InstallState::UpdateAvailable { .. })
        {
            let _ = store.apply(id, StoreEvent::UpdateCleared);
        }
    }
}

// ------------------------------------------------------------------ helpers

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// Minimal PNG encoder (8-bit RGB, stored DEFLATE blocks) for
/// headless screenshots. Same approach as the other suite apps'
/// `--render` path; compression is not a goal here.
pub fn encode_png_argb(pixels: &[u32], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut raw = Vec::with_capacity(h * (1 + w * 3));
    for y in 0..h {
        raw.push(0u8); // filter: none
        for x in 0..w {
            let px = pixels.get(y * w + x).copied().unwrap_or(0xff00_0000);
            raw.extend_from_slice(&[(px >> 16) as u8, (px >> 8) as u8, px as u8]);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(chunk) = chunks.next() {
        zlib.push(if chunks.peek().is_none() { 1 } else { 0 });
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &ihdr);
    png_chunk(&mut png, b"IDAT", &zlib);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

fn png_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    png.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn version_ordering_and_parse() {
        assert!(v("0.1.3") < v("0.1.4"));
        assert!(v("1.0.0-rc1") < v("1.0.0"));
        assert!(v("1.0.0-rc2") > v("1.0.0-rc1"));
        assert_eq!(v("1.2"), v("1.2.0"));
        assert_eq!(v("v2.0.0").raw, "2.0.0");
        assert!(Version::parse("").is_none());
        assert!(Version::parse("1..2").is_none());
        assert!(Version::parse("1.2.3.4").is_none());
        assert!(Version::parse("a.b.c").is_none());
    }

    #[test]
    fn builtin_catalog_is_honest_and_searchable() {
        let cat = builtin_catalog();
        assert!(cat.source_label.contains("Local catalog"));
        let files = cat.get("com.crabbyfiles.files").unwrap();
        assert_eq!(files.version.as_ref().unwrap().raw, "0.1.3");
        assert!(files.installable());
        assert_eq!(files.size_label(), "Varies by platform");
        let planned = cat.get("com.crabbyfiles.text-editor").unwrap();
        assert_eq!(planned.availability, Availability::Planned);
        assert!(!planned.installable());
        assert!(planned.version.is_none());
        // No invented prices/sizes anywhere; everything MIT/free.
        assert!(cat.apps.iter().all(|a| a.license.contains("MIT")));
        assert_eq!(cat.search("terminal", None).len(), 1);
        assert_eq!(cat.search("", Some(Category::System)).len(), 2);
        assert!(cat.search("nonexistent-xyz", None).is_empty());
    }

    #[test]
    fn progress_math_clamps_and_estimates() {
        let mut p = DownloadProgress::new(1000);
        p.advance_to(250);
        assert_eq!(p.percent(), 25);
        assert_eq!(p.bytes_per_sec(2.0), Some(125.0));
        assert_eq!(p.eta_secs(2.0), Some(6.0));
        p.advance_by(10_000); // transport overshoot clamps to signed size
        assert_eq!(p.downloaded, 1000);
        assert!(p.is_complete());
        assert_eq!(p.eta_secs(2.0), Some(0.0));
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_duration(125.0), "2m 05s");
    }

    #[test]
    fn install_happy_path_and_illegal_transitions() {
        let mut store = Store::new();
        let id = "com.crabbyfiles.terminal";
        // Cannot finish what never started.
        assert!(store.apply(id, StoreEvent::InstallFinished).is_err());
        assert!(store.apply(id, StoreEvent::RequestUninstall).is_err());
        store
            .apply(
                id,
                StoreEvent::RequestInstall {
                    target: v("0.1.3"),
                    total_bytes: 100,
                },
            )
            .unwrap();
        // Double-request while queued is illegal.
        assert!(store
            .apply(
                id,
                StoreEvent::RequestInstall {
                    target: v("0.1.3"),
                    total_bytes: 100,
                },
            )
            .is_err());
        store.apply(id, StoreEvent::DownloadStarted).unwrap();
        // Cannot finish download before bytes arrive.
        assert!(store.apply(id, StoreEvent::DownloadFinished).is_err());
        store
            .apply(id, StoreEvent::DownloadProgressed { downloaded: 100 })
            .unwrap();
        store.apply(id, StoreEvent::DownloadFinished).unwrap();
        // Cannot skip verification.
        assert!(store.apply(id, StoreEvent::InstallFinished).is_err());
        store.apply(id, StoreEvent::VerificationPassed).unwrap();
        let s = store.apply(id, StoreEvent::InstallFinished).unwrap();
        assert_eq!(
            s,
            InstallState::Installed {
                version: v("0.1.3")
            }
        );
        store.apply(id, StoreEvent::RequestUninstall).unwrap();
        assert_eq!(
            store.apply(id, StoreEvent::UninstallFinished).unwrap(),
            InstallState::NotInstalled
        );
    }

    #[test]
    fn update_flow_and_failed_update_keeps_old_install() {
        let mut store = Store::new();
        let id = "com.crabbyfiles.files";
        store.set_installed(id, v("0.1.2"));
        // Same/older "updates" are rejected by the machine.
        assert!(store
            .apply(
                id,
                StoreEvent::UpdateFound {
                    available: v("0.1.2")
                }
            )
            .is_err());
        store
            .apply(
                id,
                StoreEvent::UpdateFound {
                    available: v("0.1.3"),
                },
            )
            .unwrap();
        assert_eq!(store.updates_pending(), 1);
        store
            .apply(
                id,
                StoreEvent::RequestInstall {
                    target: v("0.1.3"),
                    total_bytes: 50,
                },
            )
            .unwrap();
        store.apply(id, StoreEvent::DownloadStarted).unwrap();
        let s = store
            .apply(
                id,
                StoreEvent::Failed {
                    stage: FailStage::Download,
                    reason: "connection reset".into(),
                    retryable: true,
                },
            )
            .unwrap();
        // Old version survives a failed update.
        assert_eq!(s.installed_version(), Some(&v("0.1.2")));
        let s = store.apply(id, StoreEvent::DismissFailure).unwrap();
        assert_eq!(
            s,
            InstallState::Installed {
                version: v("0.1.2")
            }
        );
    }

    #[test]
    fn cancel_download_restores_resting_state() {
        let mut store = Store::new();
        let id = "com.crabbyfiles.shell";
        store.set_installed(id, v("0.1.2"));
        store
            .apply(
                id,
                StoreEvent::UpdateFound {
                    available: v("0.1.3"),
                },
            )
            .unwrap();
        store
            .apply(
                id,
                StoreEvent::RequestInstall {
                    target: v("0.1.3"),
                    total_bytes: 10,
                },
            )
            .unwrap();
        store.apply(id, StoreEvent::DownloadStarted).unwrap();
        let s = store.apply(id, StoreEvent::Cancelled).unwrap();
        assert_eq!(
            s,
            InstallState::UpdateAvailable {
                installed: v("0.1.2"),
                available: v("0.1.3"),
            }
        );
    }

    // Test-only signing seed. Production release signing must use an
    // offline seed whose public half is pinned in the binary; no such
    // key exists yet (same honest state as crabby_core::update).
    const TEST_SEED: [u8; 32] = [7u8; 32];

    fn demo_manifest() -> Manifest {
        let artifact = b"fake-crabbyfiles-artifact-bytes";
        Manifest {
            channel: "stable".into(),
            generated_at: "2026-12-15T00:00:00Z".into(),
            entries: vec![
                ManifestEntry {
                    app_id: "com.crabbyfiles.files".into(),
                    version: v("0.1.4"),
                    size_bytes: artifact.len() as u64,
                    sha256_hex: hex_encode(&foundation::crypto::sha256(artifact)),
                    url: "artifacts/crabbyfiles-0.1.4.zip".into(),
                    release_notes: "Bug fixes".into(),
                },
                ManifestEntry {
                    app_id: "com.crabbyfiles.terminal".into(),
                    version: v("0.1.3"),
                    size_bytes: 1234,
                    sha256_hex: "a".repeat(64),
                    url: "artifacts/crabby-terminal.zip".into(),
                    release_notes: String::new(),
                },
            ],
        }
    }

    #[test]
    fn signed_manifest_roundtrip_and_verify() {
        let pubkey = foundation::verify::ed25519_public_key(&TEST_SEED);
        let signed = SignedManifest::sign(demo_manifest(), &TEST_SEED).unwrap();
        signed.verify(&pubkey).unwrap();
        let parsed = SignedManifest::parse(&signed.to_text()).unwrap();
        assert_eq!(parsed, signed);
        parsed.verify(&pubkey).unwrap();
    }

    #[test]
    fn tampered_manifest_is_rejected() {
        let pubkey = foundation::verify::ed25519_public_key(&TEST_SEED);
        let signed = SignedManifest::sign(demo_manifest(), &TEST_SEED).unwrap();
        let text = signed.to_text();
        // Bump a version after signing.
        let tampered = text.replace("0.1.4", "9.9.9");
        let parsed = SignedManifest::parse(&tampered).unwrap();
        assert_eq!(parsed.verify(&pubkey), Err(ManifestError::BadSignature));
        // Swap the artifact hash after signing.
        let hash = &demo_manifest().entries[0].sha256_hex;
        let tampered = text.replace(hash.as_str(), &"b".repeat(64));
        let parsed = SignedManifest::parse(&tampered).unwrap();
        assert_eq!(parsed.verify(&pubkey), Err(ManifestError::BadSignature));
        // Point the URL elsewhere after signing.
        let tampered = text.replace("artifacts/crabbyfiles", "evil/crabbyfiles");
        let parsed = SignedManifest::parse(&tampered).unwrap();
        assert_eq!(parsed.verify(&pubkey), Err(ManifestError::BadSignature));
        // Right manifest, wrong pinned key.
        let other = foundation::verify::ed25519_public_key(&[9u8; 32]);
        assert_eq!(signed.verify(&other), Err(ManifestError::BadSignature));
        // Truncated / garbage envelopes fail parsing, never panic.
        assert!(SignedManifest::parse("hello").is_err());
        assert!(SignedManifest::parse(&text[..text.len() / 2]).is_err());
    }

    #[test]
    fn manifest_validation_refuses_http_and_duplicates() {
        let mut m = demo_manifest();
        m.entries[0].url = "http://example.invalid/x.zip".into();
        assert!(SignedManifest::sign(m, &TEST_SEED).is_err());
        let mut m = demo_manifest();
        m.entries.push(m.entries[0].clone());
        assert!(SignedManifest::sign(m, &TEST_SEED).is_err());
        let mut m = demo_manifest();
        m.entries[0].sha256_hex = "xyz".into();
        assert!(SignedManifest::sign(m, &TEST_SEED).is_err());
        // App ids / relative URLs must not be path-traversal vectors.
        for bad_id in ["../evil", "a/b", ".hidden", "a..b", "a b"] {
            let mut m = demo_manifest();
            m.entries[0].app_id = bad_id.into();
            assert!(SignedManifest::sign(m, &TEST_SEED).is_err(), "{bad_id}");
        }
        for bad_url in [
            "../evil.zip",
            "a/../../evil.zip",
            "C:\\evil.zip",
            "//evil/x",
        ] {
            let mut m = demo_manifest();
            m.entries[0].url = bad_url.into();
            assert!(SignedManifest::sign(m, &TEST_SEED).is_err(), "{bad_url}");
        }
        let mut m = demo_manifest();
        m.generated_at = "yesterday".into();
        assert!(SignedManifest::sign(m, &TEST_SEED).is_err());
    }

    #[test]
    fn artifact_verification_checks_size_and_hash() {
        let m = demo_manifest();
        let entry = &m.entries[0];
        assert!(verify_artifact(b"fake-crabbyfiles-artifact-bytes", entry));
        assert!(!verify_artifact(b"fake-crabbyfiles-artifact-bytez", entry));
        assert!(!verify_artifact(b"short", entry));
    }

    #[test]
    fn update_check_offers_only_strictly_newer() {
        let m = demo_manifest();
        let installed = vec![
            ("com.crabbyfiles.files".to_string(), v("0.1.3")),
            ("com.crabbyfiles.terminal".to_string(), v("0.1.3")), // same
            ("com.crabbyfiles.shell".to_string(), v("0.1.3")),    // not in manifest
        ];
        let offers = check_updates(&installed, &m);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].app_id, "com.crabbyfiles.files");
        assert_eq!(offers[0].available, v("0.1.4"));
        // Downgrade in manifest is never offered.
        let installed = vec![("com.crabbyfiles.files".to_string(), v("0.2.0"))];
        assert!(check_updates(&installed, &m).is_empty());
    }

    #[test]
    fn local_manifest_file_roundtrip_and_tamper() {
        let pubkey = foundation::verify::ed25519_public_key(&TEST_SEED);
        let signed = SignedManifest::sign(demo_manifest(), &TEST_SEED).unwrap();
        let dir = std::env::temp_dir().join(format!("crabby-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("manifest.txt");
        std::fs::write(&path, signed.to_text()).unwrap();
        let loaded = load_signed_manifest_file(&path, &pubkey).unwrap();
        assert_eq!(loaded, demo_manifest());
        // Tamper on disk -> refused.
        std::fs::write(&path, signed.to_text().replace("0.1.4", "0.1.5")).unwrap();
        assert_eq!(
            load_signed_manifest_file(&path, &pubkey),
            Err(ManifestError::BadSignature)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn png_encoder_emits_valid_header() {
        let png = encode_png_argb(&[0xff11_2233; 4], 2, 2);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert!(png.windows(4).any(|w| w == b"IHDR"));
        assert!(png.windows(4).any(|w| w == b"IEND"));
    }
}

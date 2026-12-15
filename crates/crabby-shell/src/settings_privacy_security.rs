//! Privacy & Security settings model for Crabby Shell.
//!
//! Pure `std`, no dependencies, and deliberately not wired into
//! `lib.rs` yet: this is the self-contained model the shell renders
//! once the parent integration adds `pub mod
//! settings_privacy_security;`. It compiles and tests standalone
//! with `rustc --test`.
//!
//! Defaults are the privacy promise, not a suggestion:
//! - every global app-permission switch (camera, microphone,
//!   location, files) starts **off**, and a per-app grant is
//!   ineffective while its global switch is off;
//! - telemetry is off and locked off (Crabby collects none, matching
//!   `settings.rs`); a hand-edited config asking for it is coerced
//!   back off with a validation issue, never honoured;
//! - diagnostics are local-only, off by default, redacted, and
//!   sharing one always needs per-report consent;
//! - activity history is off by default, local, capped, and pruned
//!   by retention;
//! - agent (AI/automation) capabilities are **deny by default**,
//!   high-risk capabilities can never hold a standing allow, every
//!   authorization decision lands in an audit log, and reversible
//!   agent actions carry an undo entry.
//!
//! Honesty rules, as in `settings.rs`: firewall / antivirus /
//! encryption fields are *status supplied by a probe*, not values
//! this model detects or changes. Their rows are links to the
//! owning settings surface (internal `@settings/...` routes the
//! shell resolves), never external URLs and never a fake toggle
//! that pretends to flip a system service.

use std::fmt;

// ---------- shared validation vocabulary ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    /// Stable machine-readable code, e.g. `"telemetry-locked"`.
    pub code: &'static str,
    pub message: String,
}

impl Issue {
    fn new(severity: Severity, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity,
            code,
            message: message.into(),
        }
    }
    fn warn(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, code, message)
    }
    fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(Severity::Error, code, message)
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{:?}] {}: {}", self.severity, self.code, self.message)
    }
}

// ---------- app permissions ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PermissionKind {
    Camera,
    Microphone,
    Location,
    Files,
}

impl PermissionKind {
    pub const ALL: [PermissionKind; 4] = [
        PermissionKind::Camera,
        PermissionKind::Microphone,
        PermissionKind::Location,
        PermissionKind::Files,
    ];
    pub fn label(self) -> &'static str {
        match self {
            PermissionKind::Camera => "Camera",
            PermissionKind::Microphone => "Microphone",
            PermissionKind::Location => "Location",
            PermissionKind::Files => "Files",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            PermissionKind::Camera => "camera",
            PermissionKind::Microphone => "microphone",
            PermissionKind::Location => "location",
            PermissionKind::Files => "files",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|k| k.key() == key.trim().to_ascii_lowercase())
    }
}

/// Per-app decision. `Ask` is the implicit state for an app with no
/// grant row; it never grants access by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Deny,
    Ask,
    Allow,
}

impl Decision {
    pub fn key(self) -> &'static str {
        match self {
            Decision::Deny => "deny",
            Decision::Ask => "ask",
            Decision::Allow => "allow",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "deny" | "denied" | "off" => Some(Decision::Deny),
            "ask" | "prompt" => Some(Decision::Ask),
            "allow" | "allowed" | "on" => Some(Decision::Allow),
            _ => None,
        }
    }
}

/// How much of the filesystem a Files grant covers. Only meaningful
/// for `PermissionKind::Files`; validation strips it elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileScope {
    Documents,
    Downloads,
    Pictures,
    Home,
    /// Everything the user can read. Allowed, but always warned on.
    FullDisk,
}

impl FileScope {
    pub fn label(self) -> &'static str {
        match self {
            FileScope::Documents => "Documents only",
            FileScope::Downloads => "Downloads only",
            FileScope::Pictures => "Pictures only",
            FileScope::Home => "Home folder",
            FileScope::FullDisk => "Full disk",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            FileScope::Documents => "documents",
            FileScope::Downloads => "downloads",
            FileScope::Pictures => "pictures",
            FileScope::Home => "home",
            FileScope::FullDisk => "full_disk",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "documents" => Some(FileScope::Documents),
            "downloads" => Some(FileScope::Downloads),
            "pictures" => Some(FileScope::Pictures),
            "home" => Some(FileScope::Home),
            "full_disk" | "fulldisk" | "full" => Some(FileScope::FullDisk),
            _ => None,
        }
    }
    /// Does this scope cover a path under `area`? `area` is one of
    /// the scope keys; `Home` covers the home sub-areas, `FullDisk`
    /// covers everything. Unknown areas are covered only by
    /// `FullDisk`.
    pub fn covers(self, area: &str) -> bool {
        let area = area.trim().to_ascii_lowercase();
        match self {
            FileScope::FullDisk => true,
            FileScope::Home => matches!(
                area.as_str(),
                "home" | "documents" | "downloads" | "pictures"
            ),
            s => s.key() == area,
        }
    }
}

/// App ids are desktop-entry style (`org.example.App`) or plain
/// slugs (`firefox`). No paths, no whitespace, no `..`, so an id
/// can never double as a filesystem path or config injection.
pub fn valid_app_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppGrant {
    pub app_id: String,
    pub kind: PermissionKind,
    pub decision: Decision,
    /// Required for an allowed Files grant; `None` otherwise.
    pub scope: Option<FileScope>,
}

/// Result of an effective-access check, with the reason so the UI
/// can explain *why* instead of showing a bare denial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Allowed,
    /// Global switch for this kind is off; grants are inert.
    DeniedGlobalOff,
    /// The user explicitly denied this app.
    DeniedByUser,
    /// No standing grant: prompt the user, do not proceed yet.
    AskFirst,
    /// Files grant exists but does not cover the requested area.
    DeniedOutsideScope,
}

impl Access {
    pub fn is_allowed(self) -> bool {
        self == Access::Allowed
    }
    pub fn explain(self, kind: PermissionKind) -> String {
        match self {
            Access::Allowed => format!("{} access allowed", kind.label()),
            Access::DeniedGlobalOff => {
                format!("{} access is off for all apps", kind.label())
            }
            Access::DeniedByUser => format!("{} access denied for this app", kind.label()),
            Access::AskFirst => format!("Ask before allowing {} access", kind.label()),
            Access::DeniedOutsideScope => {
                "This app's file access does not cover that folder".into()
            }
        }
    }
}

// ---------- telemetry, diagnostics, activity history ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostics {
    /// Local crash/diagnostic reports. Off by default.
    pub local_reports: bool,
    /// Locked `true`: sharing a report always needs consent for
    /// that specific report; there is no standing upload consent.
    pub share_requires_consent: bool,
    /// Locked `true`: paths and user names are redacted from any
    /// report before it is shown or shared.
    pub redact_paths: bool,
    /// Local retention, clamped to 1..=90 days.
    pub retention_days: u16,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            local_reports: false,
            share_requires_consent: true,
            redact_paths: true,
            retention_days: 30,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityHistory {
    /// Off by default. When off, `record_activity` stores nothing.
    pub enabled: bool,
    /// Clamped to 1..=365 days.
    pub retention_days: u16,
    /// Clamped to 10..=5000 entries; oldest dropped first.
    pub max_entries: usize,
}

impl Default for ActivityHistory {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_days: 30,
            max_entries: 500,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityEntry {
    pub at_unix: i64,
    pub category: String,
    /// Already redacted/truncated by `record_activity`.
    pub summary: String,
}

// ---------- encryption & protection status (probe-supplied) ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncryptionState {
    Unknown,
    Encrypted,
    NotEncrypted,
    PartiallyEncrypted,
}

impl EncryptionState {
    pub fn label(self) -> &'static str {
        match self {
            EncryptionState::Unknown => "Unknown",
            EncryptionState::Encrypted => "Encrypted",
            EncryptionState::NotEncrypted => "Not encrypted",
            EncryptionState::PartiallyEncrypted => "Partially encrypted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncryptionStatus {
    pub disk: EncryptionState,
    pub home_folder: EncryptionState,
    /// e.g. "LUKS2", "FileVault", "BitLocker"; empty if unknown.
    /// Display only; this model never claims an algorithm it was
    /// not told about.
    pub algorithm: String,
    /// Whether the user confirmed a recovery key is backed up
    /// somewhere other than this device.
    pub recovery_key_backed_up: bool,
}

impl Default for EncryptionStatus {
    fn default() -> Self {
        Self {
            disk: EncryptionState::Unknown,
            home_folder: EncryptionState::Unknown,
            algorithm: String::new(),
            recovery_key_backed_up: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Unknown,
    On,
    Off,
    NotInstalled,
}

impl ServiceState {
    pub fn label(self) -> &'static str {
        match self {
            ServiceState::Unknown => "Unknown",
            ServiceState::On => "On",
            ServiceState::Off => "Off",
            ServiceState::NotInstalled => "Not installed",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "unknown" => Some(ServiceState::Unknown),
            "on" | "active" | "running" => Some(ServiceState::On),
            "off" | "inactive" | "stopped" => Some(ServiceState::Off),
            "not_installed" | "missing" | "none" => Some(ServiceState::NotInstalled),
            _ => None,
        }
    }
}

/// Firewall / antivirus status as reported by a system probe.
/// Timestamps are unix seconds; `None` means "probe did not say",
/// which health evaluation treats as unknown, never as fresh.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProtectionStatus {
    pub firewall: ServiceState,
    pub antivirus: ServiceState,
    pub antivirus_name: String,
    pub last_scan_unix: Option<i64>,
    pub definitions_updated_unix: Option<i64>,
}

impl Default for ServiceState {
    fn default() -> Self {
        ServiceState::Unknown
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Good,
    Warning,
    Critical,
    Unknown,
}

impl Health {
    pub fn label(self) -> &'static str {
        match self {
            Health::Good => "Protected",
            Health::Warning => "Needs attention",
            Health::Critical => "At risk",
            Health::Unknown => "Status unknown",
        }
    }
}

/// A link row target. Internal shell routes only; opening the
/// owning surface is the shell's job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurityLink {
    pub id: &'static str,
    pub label: &'static str,
    pub desc: String,
    /// Internal route, e.g. `@settings/privacy-security/firewall`.
    pub target: &'static str,
    pub status: String,
}

// ---------- agent permissions, audit, undo ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AgentCapability {
    ReadFiles,
    WriteFiles,
    DeleteFiles,
    RunCommands,
    NetworkAccess,
    SendMessages,
    SpendMoney,
    ChangeSettings,
    UseCamera,
    UseMicrophone,
    UseLocation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Medium,
    High,
    Critical,
}

impl AgentCapability {
    pub const ALL: [AgentCapability; 11] = [
        AgentCapability::ReadFiles,
        AgentCapability::WriteFiles,
        AgentCapability::DeleteFiles,
        AgentCapability::RunCommands,
        AgentCapability::NetworkAccess,
        AgentCapability::SendMessages,
        AgentCapability::SpendMoney,
        AgentCapability::ChangeSettings,
        AgentCapability::UseCamera,
        AgentCapability::UseMicrophone,
        AgentCapability::UseLocation,
    ];
    pub fn label(self) -> &'static str {
        match self {
            AgentCapability::ReadFiles => "Read files",
            AgentCapability::WriteFiles => "Write files",
            AgentCapability::DeleteFiles => "Delete files",
            AgentCapability::RunCommands => "Run commands",
            AgentCapability::NetworkAccess => "Network access",
            AgentCapability::SendMessages => "Send messages",
            AgentCapability::SpendMoney => "Spend money",
            AgentCapability::ChangeSettings => "Change settings",
            AgentCapability::UseCamera => "Use camera",
            AgentCapability::UseMicrophone => "Use microphone",
            AgentCapability::UseLocation => "Use location",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            AgentCapability::ReadFiles => "read_files",
            AgentCapability::WriteFiles => "write_files",
            AgentCapability::DeleteFiles => "delete_files",
            AgentCapability::RunCommands => "run_commands",
            AgentCapability::NetworkAccess => "network",
            AgentCapability::SendMessages => "send_messages",
            AgentCapability::SpendMoney => "spend_money",
            AgentCapability::ChangeSettings => "change_settings",
            AgentCapability::UseCamera => "camera",
            AgentCapability::UseMicrophone => "microphone",
            AgentCapability::UseLocation => "location",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|c| c.key() == key.trim().to_ascii_lowercase())
    }
    pub fn risk(self) -> Risk {
        match self {
            AgentCapability::ReadFiles | AgentCapability::UseLocation => Risk::Medium,
            AgentCapability::WriteFiles
            | AgentCapability::NetworkAccess
            | AgentCapability::ChangeSettings
            | AgentCapability::UseCamera
            | AgentCapability::UseMicrophone => Risk::High,
            AgentCapability::DeleteFiles
            | AgentCapability::RunCommands
            | AgentCapability::SendMessages
            | AgentCapability::SpendMoney => Risk::Critical,
        }
    }
    /// Critical capabilities may be allowed once, with explicit
    /// confirmation, but never as a standing grant.
    pub fn standing_allow_forbidden(self) -> bool {
        self.risk() == Risk::Critical
    }
    /// The app-permission kind that must also be globally on for
    /// sensor capabilities, so an agent grant can never bypass the
    /// user's camera/mic/location master switch.
    pub fn gated_by(self) -> Option<PermissionKind> {
        match self {
            AgentCapability::UseCamera => Some(PermissionKind::Camera),
            AgentCapability::UseMicrophone => Some(PermissionKind::Microphone),
            AgentCapability::UseLocation => Some(PermissionKind::Location),
            AgentCapability::ReadFiles
            | AgentCapability::WriteFiles
            | AgentCapability::DeleteFiles => Some(PermissionKind::Files),
            _ => None,
        }
    }
}

/// Standing agent decision. Default for every capability is
/// `Deny`; absence of a grant row means `Deny`, not `Ask`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentDecision {
    Deny,
    Ask,
    /// Standing allow. Forbidden for critical capabilities.
    Allow,
    /// One authorization, then back to `Deny`. Consumed by
    /// `authorize_agent`.
    AllowOnce,
}

impl AgentDecision {
    pub fn key(self) -> &'static str {
        match self {
            AgentDecision::Deny => "deny",
            AgentDecision::Ask => "ask",
            AgentDecision::Allow => "allow",
            AgentDecision::AllowOnce => "allow_once",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "deny" | "denied" | "off" => Some(AgentDecision::Deny),
            "ask" | "prompt" => Some(AgentDecision::Ask),
            "allow" | "allowed" | "on" => Some(AgentDecision::Allow),
            "allow_once" | "once" => Some(AgentDecision::AllowOnce),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentGrant {
    pub capability: AgentCapability,
    pub decision: AgentDecision,
    /// Optional expiry (unix seconds). An expired grant is `Deny`.
    pub expires_unix: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditOutcome {
    Allowed,
    Denied,
    /// Needs the user's confirmation before anything happens.
    PendingConfirmation,
    Completed,
    Failed,
    Undone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    /// Monotonic sequence number, never reused even after the log
    /// is capped.
    pub seq: u64,
    pub at_unix: i64,
    pub agent: String,
    pub capability: AgentCapability,
    /// Redacted, truncated description of the target/action.
    pub summary: String,
    pub outcome: AuditOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoEntry {
    pub id: u64,
    pub at_unix: i64,
    pub agent: String,
    pub capability: AgentCapability,
    /// What was done, redacted.
    pub summary: String,
    /// How to reverse it, redacted (e.g. the restore path). The
    /// shell/executor performs the reversal; this model only
    /// tracks that it is available, unexpired, and used once.
    pub inverse: String,
    pub expires_unix: Option<i64>,
    pub undone: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoError {
    NotFound,
    AlreadyUndone,
    Expired,
}

impl fmt::Display for UndoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UndoError::NotFound => write!(f, "no such undoable action"),
            UndoError::AlreadyUndone => write!(f, "action was already undone"),
            UndoError::Expired => write!(f, "undo window has expired"),
        }
    }
}

impl std::error::Error for UndoError {}

/// Mask credential-looking values and truncate, so audit/activity
/// text can be shown and exported without leaking secrets. Masks
/// the value after `password=`, `token=`, `secret=`, `api_key=`,
/// `authorization:` and similar, plus `Bearer <value>`.
pub fn redact_summary(text: &str) -> String {
    const SECRET_KEYS: [&str; 8] = [
        "password",
        "passwd",
        "token",
        "secret",
        "api_key",
        "apikey",
        "authorization",
        "credential",
    ];
    let mut out = String::with_capacity(text.len().min(200));
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        if !out.is_empty() {
            out.push(' ');
        }
        let lower = word.to_ascii_lowercase();
        if lower == "bearer" {
            out.push_str(word);
            if words.next().is_some() {
                out.push_str(" [redacted]");
            }
            continue;
        }
        let masked = SECRET_KEYS
            .iter()
            .any(|k| lower.starts_with(&format!("{k}=")) || lower.starts_with(&format!("{k}:")));
        if masked {
            let sep = word.find(['=', ':']).unwrap_or(word.len());
            out.push_str(&word[..=sep.min(word.len().saturating_sub(1))]);
            if word.ends_with(':') {
                out.push_str(" [redacted]");
                // `key: value` form: swallow the following value,
                // including a `Bearer <token>` pair.
                if let Some(next) = words.next() {
                    if next.eq_ignore_ascii_case("bearer") {
                        let _ = words.next();
                    }
                }
            } else {
                out.push_str("[redacted]");
            }
        } else {
            out.push_str(word);
        }
        if out.chars().count() >= 160 {
            break;
        }
    }
    if out.chars().count() > 160 {
        out = out.chars().take(157).collect::<String>() + "...";
    }
    out
}

// ---------- the settings aggregate ----------

pub const MAX_AUDIT_ENTRIES: usize = 1000;
pub const MAX_UNDO_ENTRIES: usize = 200;
/// Antivirus scan/definitions older than this are stale.
pub const SCAN_STALE_SECS: i64 = 7 * 86_400;

#[derive(Clone, Debug, PartialEq)]
pub struct PrivacySecuritySettings {
    // Global master switches; all off by default.
    pub camera: bool,
    pub microphone: bool,
    pub location: bool,
    pub files: bool,
    /// Locked off. Present as a field so a config file asking for
    /// telemetry round-trips through validation and is reported,
    /// but `effective_telemetry()` is always `false` and
    /// `sanitize()` forces this back to `false`.
    pub telemetry: bool,
    pub diagnostics: Diagnostics,
    pub activity: ActivityHistory,
    /// Minutes of inactivity before the screen locks; 0 = never
    /// (allowed, but warned on). Clamped to 0..=240.
    pub auto_lock_minutes: u16,
    pub require_password_on_wake: bool,
    // Probe-supplied status; not persisted in the config text.
    pub encryption: EncryptionStatus,
    pub protection: ProtectionStatus,
    app_grants: Vec<AppGrant>,
    agent_grants: Vec<AgentGrant>,
    activity_entries: Vec<ActivityEntry>,
    audit: Vec<AuditEntry>,
    undo_stack: Vec<UndoEntry>,
    next_seq: u64,
}

impl Default for PrivacySecuritySettings {
    fn default() -> Self {
        Self {
            camera: false,
            microphone: false,
            location: false,
            files: false,
            telemetry: false,
            diagnostics: Diagnostics::default(),
            activity: ActivityHistory::default(),
            auto_lock_minutes: 5,
            require_password_on_wake: true,
            encryption: EncryptionStatus::default(),
            protection: ProtectionStatus::default(),
            app_grants: Vec::new(),
            agent_grants: Vec::new(),
            activity_entries: Vec::new(),
            audit: Vec::new(),
            undo_stack: Vec::new(),
            next_seq: 1,
        }
    }
}

impl PrivacySecuritySettings {
    pub fn global_enabled(&self, kind: PermissionKind) -> bool {
        match kind {
            PermissionKind::Camera => self.camera,
            PermissionKind::Microphone => self.microphone,
            PermissionKind::Location => self.location,
            PermissionKind::Files => self.files,
        }
    }

    pub fn set_global(&mut self, kind: PermissionKind, on: bool) {
        match kind {
            PermissionKind::Camera => self.camera = on,
            PermissionKind::Microphone => self.microphone = on,
            PermissionKind::Location => self.location = on,
            PermissionKind::Files => self.files = on,
        }
        // Turning a master switch off never deletes per-app
        // grants; they simply become inert until it is back on.
    }

    /// Telemetry cannot be turned on. Returns the issue explaining
    /// why, for the UI status line.
    pub fn set_telemetry(&mut self, on: bool) -> Result<(), Issue> {
        self.telemetry = false;
        if on {
            Err(Issue::error(
                "telemetry-locked",
                "Telemetry is always off in Crabby; nothing is collected",
            ))
        } else {
            Ok(())
        }
    }

    pub fn effective_telemetry(&self) -> bool {
        false
    }

    // ----- app grants -----

    pub fn app_grants(&self) -> &[AppGrant] {
        &self.app_grants
    }

    pub fn app_decision(&self, app_id: &str, kind: PermissionKind) -> Decision {
        self.app_grants
            .iter()
            .find(|g| g.app_id == app_id && g.kind == kind)
            .map(|g| g.decision)
            .unwrap_or(Decision::Ask)
    }

    /// Insert or replace one grant, validating the app id and the
    /// Files-scope rules up front (config loading uses the lenient
    /// `sanitize` path instead).
    pub fn set_app_permission(
        &mut self,
        app_id: &str,
        kind: PermissionKind,
        decision: Decision,
        scope: Option<FileScope>,
    ) -> Result<(), Issue> {
        let app_id = app_id.trim();
        if !valid_app_id(app_id) {
            return Err(Issue::error(
                "invalid-app-id",
                format!("{app_id:?} is not a valid app id"),
            ));
        }
        if kind != PermissionKind::Files && scope.is_some() {
            return Err(Issue::error(
                "scope-not-applicable",
                format!("{} grants do not take a file scope", kind.label()),
            ));
        }
        if kind == PermissionKind::Files && decision == Decision::Allow && scope.is_none() {
            return Err(Issue::error(
                "files-scope-required",
                "Allowing file access requires choosing a folder scope",
            ));
        }
        self.app_grants
            .retain(|g| !(g.app_id == app_id && g.kind == kind));
        self.app_grants.push(AppGrant {
            app_id: app_id.to_string(),
            kind,
            decision,
            scope: if kind == PermissionKind::Files {
                scope
            } else {
                None
            },
        });
        self.app_grants
            .sort_by(|a, b| a.app_id.cmp(&b.app_id).then(a.kind.key().cmp(b.kind.key())));
        Ok(())
    }

    pub fn revoke_app_permission(&mut self, app_id: &str, kind: PermissionKind) -> bool {
        let before = self.app_grants.len();
        self.app_grants
            .retain(|g| !(g.app_id == app_id && g.kind == kind));
        self.app_grants.len() != before
    }

    /// Remove every grant for an app (e.g. on uninstall).
    pub fn revoke_all_for_app(&mut self, app_id: &str) -> usize {
        let before = self.app_grants.len();
        self.app_grants.retain(|g| g.app_id != app_id);
        before - self.app_grants.len()
    }

    pub fn apps_with(&self, kind: PermissionKind, decision: Decision) -> Vec<&str> {
        self.app_grants
            .iter()
            .filter(|g| g.kind == kind && g.decision == decision)
            .map(|g| g.app_id.as_str())
            .collect()
    }

    /// Effective access for an app. `area` is only consulted for
    /// Files (a scope key such as `"documents"`); pass `None` for
    /// the other kinds.
    pub fn check_app(&self, app_id: &str, kind: PermissionKind, area: Option<&str>) -> Access {
        if !self.global_enabled(kind) {
            return Access::DeniedGlobalOff;
        }
        match self.app_decision(app_id, kind) {
            Decision::Deny => Access::DeniedByUser,
            Decision::Ask => Access::AskFirst,
            Decision::Allow => {
                if kind == PermissionKind::Files {
                    let scope = self
                        .app_grants
                        .iter()
                        .find(|g| g.app_id == app_id && g.kind == kind)
                        .and_then(|g| g.scope);
                    match (scope, area) {
                        (Some(s), Some(a)) if !s.covers(a) => Access::DeniedOutsideScope,
                        (None, _) => Access::AskFirst,
                        _ => Access::Allowed,
                    }
                } else {
                    Access::Allowed
                }
            }
        }
    }

    // ----- agent grants, audit, undo -----

    pub fn agent_grants(&self) -> &[AgentGrant] {
        &self.agent_grants
    }

    /// Standing decision for a capability at `now_unix`.
    /// Deny-by-default: no grant row, or an expired one, is `Deny`.
    pub fn agent_decision(&self, cap: AgentCapability, now_unix: i64) -> AgentDecision {
        match self.agent_grants.iter().find(|g| g.capability == cap) {
            Some(g) if g.expires_unix.is_some_and(|e| now_unix >= e) => AgentDecision::Deny,
            Some(g) => g.decision,
            None => AgentDecision::Deny,
        }
    }

    pub fn set_agent_permission(
        &mut self,
        cap: AgentCapability,
        decision: AgentDecision,
        expires_unix: Option<i64>,
    ) -> Result<(), Issue> {
        if decision == AgentDecision::Allow && cap.standing_allow_forbidden() {
            return Err(Issue::error(
                "agent-standing-allow-forbidden",
                format!(
                    "{} is high-risk: allow it once or ask each time, never as a standing grant",
                    cap.label()
                ),
            ));
        }
        self.agent_grants.retain(|g| g.capability != cap);
        // Deny is the default, so storing it explicitly is only
        // needed to record an expiry-free explicit denial; keep
        // the row either way so the UI can show the choice.
        self.agent_grants.push(AgentGrant {
            capability: cap,
            decision,
            expires_unix,
        });
        self.agent_grants.sort_by_key(|g| g.capability.key());
        Ok(())
    }

    fn push_audit(
        &mut self,
        now_unix: i64,
        agent: &str,
        cap: AgentCapability,
        summary: &str,
        outcome: AuditOutcome,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.audit.push(AuditEntry {
            seq,
            at_unix: now_unix,
            agent: agent.trim().chars().take(64).collect(),
            capability: cap,
            summary: redact_summary(summary),
            outcome,
        });
        if self.audit.len() > MAX_AUDIT_ENTRIES {
            let excess = self.audit.len() - MAX_AUDIT_ENTRIES;
            self.audit.drain(..excess);
        }
        seq
    }

    pub fn audit_log(&self) -> &[AuditEntry] {
        &self.audit
    }

    /// Authorize one agent action. Always writes an audit entry,
    /// including for denials. `AllowOnce` is consumed (back to
    /// deny-by-default) whether or not the caller then succeeds.
    /// Sensor/file capabilities additionally require the matching
    /// global app-permission switch to be on.
    pub fn authorize_agent(
        &mut self,
        agent: &str,
        cap: AgentCapability,
        summary: &str,
        now_unix: i64,
    ) -> AuditOutcome {
        if let Some(kind) = cap.gated_by() {
            if !self.global_enabled(kind) {
                self.push_audit(now_unix, agent, cap, summary, AuditOutcome::Denied);
                return AuditOutcome::Denied;
            }
        }
        let outcome = match self.agent_decision(cap, now_unix) {
            AgentDecision::Allow => AuditOutcome::Allowed,
            AgentDecision::AllowOnce => {
                self.agent_grants.retain(|g| g.capability != cap);
                AuditOutcome::Allowed
            }
            AgentDecision::Ask => AuditOutcome::PendingConfirmation,
            AgentDecision::Deny => AuditOutcome::Denied,
        };
        self.push_audit(now_unix, agent, cap, summary, outcome);
        outcome
    }

    /// Record a finished agent action. When `inverse` is given the
    /// action becomes undoable until `undo_expires_unix` (or
    /// indefinitely); the returned id is the undo id, otherwise
    /// the audit sequence number.
    pub fn record_agent_action(
        &mut self,
        agent: &str,
        cap: AgentCapability,
        summary: &str,
        inverse: Option<&str>,
        success: bool,
        now_unix: i64,
        undo_expires_unix: Option<i64>,
    ) -> u64 {
        let outcome = if success {
            AuditOutcome::Completed
        } else {
            AuditOutcome::Failed
        };
        let seq = self.push_audit(now_unix, agent, cap, summary, outcome);
        if success {
            if let Some(inverse) = inverse {
                self.undo_stack.push(UndoEntry {
                    id: seq,
                    at_unix: now_unix,
                    agent: agent.trim().chars().take(64).collect(),
                    capability: cap,
                    summary: redact_summary(summary),
                    inverse: redact_summary(inverse),
                    expires_unix: undo_expires_unix,
                    undone: false,
                });
                if self.undo_stack.len() > MAX_UNDO_ENTRIES {
                    let excess = self.undo_stack.len() - MAX_UNDO_ENTRIES;
                    self.undo_stack.drain(..excess);
                }
            }
        }
        seq
    }

    pub fn undoable(&self, now_unix: i64) -> Vec<&UndoEntry> {
        self.undo_stack
            .iter()
            .filter(|u| !u.undone && u.expires_unix.is_none_or(|e| now_unix < e))
            .collect()
    }

    /// Mark an action undone (the caller performs the actual
    /// reversal described by `inverse`). One-shot: a second undo,
    /// an unknown id, or an expired window is an error, and the
    /// successful undo is itself audited.
    pub fn undo(&mut self, id: u64, now_unix: i64) -> Result<UndoEntry, UndoError> {
        let entry = self
            .undo_stack
            .iter_mut()
            .find(|u| u.id == id)
            .ok_or(UndoError::NotFound)?;
        if entry.undone {
            return Err(UndoError::AlreadyUndone);
        }
        if entry.expires_unix.is_some_and(|e| now_unix >= e) {
            return Err(UndoError::Expired);
        }
        entry.undone = true;
        let done = entry.clone();
        self.push_audit(
            now_unix,
            &done.agent.clone(),
            done.capability,
            &format!("Undo: {}", done.summary),
            AuditOutcome::Undone,
        );
        Ok(done)
    }

    // ----- activity history -----

    pub fn activity_entries(&self) -> &[ActivityEntry] {
        &self.activity_entries
    }

    /// Record one activity item. Stores nothing (and returns
    /// `false`) while history is disabled, which is the default.
    pub fn record_activity(&mut self, now_unix: i64, category: &str, summary: &str) -> bool {
        if !self.activity.enabled {
            return false;
        }
        self.activity_entries.push(ActivityEntry {
            at_unix: now_unix,
            category: category.trim().chars().take(48).collect(),
            summary: redact_summary(summary),
        });
        self.prune_activity(now_unix);
        true
    }

    /// Drop entries past retention or over the cap. Returns how
    /// many were removed.
    pub fn prune_activity(&mut self, now_unix: i64) -> usize {
        let before = self.activity_entries.len();
        let cutoff = now_unix - i64::from(self.activity.retention_days.max(1)) * 86_400;
        self.activity_entries.retain(|e| e.at_unix >= cutoff);
        let max = self.activity.max_entries.clamp(10, 5000);
        if self.activity_entries.len() > max {
            let excess = self.activity_entries.len() - max;
            self.activity_entries.drain(..excess);
        }
        before - self.activity_entries.len()
    }

    pub fn clear_activity(&mut self) -> usize {
        let n = self.activity_entries.len();
        self.activity_entries.clear();
        n
    }

    // ----- status summaries & links -----

    /// Overall firewall/antivirus/encryption health with the
    /// reasons, worst-first. Unknown probe data yields `Unknown`
    /// (or a warning alongside a known-good half), never `Good`.
    pub fn protection_health(&self, now_unix: i64) -> (Health, Vec<String>) {
        let p = &self.protection;
        let mut health = Health::Good;
        let mut reasons: Vec<String> = Vec::new();
        let mut raise = |h: Health, why: String, health: &mut Health| {
            let rank = |x: Health| match x {
                Health::Good => 0,
                Health::Unknown => 1,
                Health::Warning => 2,
                Health::Critical => 3,
            };
            if rank(h) > rank(*health) {
                *health = h;
            }
            reasons.push(why);
        };
        match p.firewall {
            ServiceState::On => {}
            ServiceState::Off => raise(Health::Critical, "Firewall is off".into(), &mut health),
            ServiceState::NotInstalled => raise(
                Health::Warning,
                "No firewall is installed".into(),
                &mut health,
            ),
            ServiceState::Unknown => raise(
                Health::Unknown,
                "Firewall status unknown".into(),
                &mut health,
            ),
        }
        match p.antivirus {
            ServiceState::On => {
                if p.last_scan_unix
                    .is_none_or(|t| now_unix - t > SCAN_STALE_SECS)
                {
                    raise(
                        Health::Warning,
                        "Antivirus scan is overdue or never ran".into(),
                        &mut health,
                    );
                }
                if p.definitions_updated_unix
                    .is_none_or(|t| now_unix - t > SCAN_STALE_SECS)
                {
                    raise(
                        Health::Warning,
                        "Antivirus definitions are stale or unknown".into(),
                        &mut health,
                    );
                }
            }
            ServiceState::Off => raise(Health::Critical, "Antivirus is off".into(), &mut health),
            ServiceState::NotInstalled => raise(
                Health::Warning,
                "No antivirus is installed".into(),
                &mut health,
            ),
            ServiceState::Unknown => raise(
                Health::Unknown,
                "Antivirus status unknown".into(),
                &mut health,
            ),
        }
        match self.encryption.disk {
            EncryptionState::Encrypted => {
                if !self.encryption.recovery_key_backed_up {
                    raise(
                        Health::Warning,
                        "Disk is encrypted but no recovery-key backup is confirmed".into(),
                        &mut health,
                    );
                }
            }
            EncryptionState::NotEncrypted => {
                raise(Health::Warning, "Disk is not encrypted".into(), &mut health)
            }
            EncryptionState::PartiallyEncrypted => raise(
                Health::Warning,
                "Disk is only partially encrypted".into(),
                &mut health,
            ),
            EncryptionState::Unknown => raise(
                Health::Unknown,
                "Disk encryption status unknown".into(),
                &mut health,
            ),
        }
        if reasons.is_empty() {
            reasons.push("Firewall and antivirus on, disk encrypted".into());
        }
        (health, reasons)
    }

    pub fn encryption_summary(&self) -> String {
        let e = &self.encryption;
        let algo = if e.algorithm.trim().is_empty() {
            String::new()
        } else {
            format!(" ({})", e.algorithm.trim())
        };
        format!(
            "Disk: {}{}; home folder: {}; recovery key backup {}",
            e.disk.label(),
            algo,
            e.home_folder.label(),
            if e.recovery_key_backed_up {
                "confirmed"
            } else {
                "not confirmed"
            }
        )
    }

    /// Status rows that link to the owning surface. The shell
    /// resolves `@settings/...` routes; this model never opens a
    /// browser or a system tool itself.
    pub fn security_links(&self, now_unix: i64) -> Vec<SecurityLink> {
        let (health, _) = self.protection_health(now_unix);
        let p = &self.protection;
        let av_name = if p.antivirus_name.trim().is_empty() {
            "Antivirus".to_string()
        } else {
            p.antivirus_name.trim().to_string()
        };
        vec![
            SecurityLink {
                id: "security.overview",
                label: "Protection overview",
                desc: "Firewall, antivirus and encryption at a glance".into(),
                target: "@settings/privacy-security/overview",
                status: health.label().into(),
            },
            SecurityLink {
                id: "security.firewall",
                label: "Firewall",
                desc: "Managed by the system firewall service".into(),
                target: "@settings/privacy-security/firewall",
                status: p.firewall.label().into(),
            },
            SecurityLink {
                id: "security.antivirus",
                label: "Antivirus",
                desc: format!("{av_name}; scans and definitions"),
                target: "@settings/privacy-security/antivirus",
                status: p.antivirus.label().into(),
            },
            SecurityLink {
                id: "security.encryption",
                label: "Disk encryption",
                desc: self.encryption_summary(),
                target: "@settings/privacy-security/encryption",
                status: self.encryption.disk.label().into(),
            },
            SecurityLink {
                id: "security.agent_audit",
                label: "Agent activity & undo",
                desc: format!(
                    "{} audited decision(s), {} undoable action(s)",
                    self.audit.len(),
                    self.undoable(now_unix).len()
                ),
                target: "@settings/privacy-security/agent-audit",
                status: format!("{} entries", self.audit.len()),
            },
        ]
    }
}

// ---------- validation & sanitization ----------

impl PrivacySecuritySettings {
    /// Report every problem with the current state without
    /// changing it. `sanitize` fixes the fixable ones.
    pub fn validate(&self, now_unix: i64) -> Vec<Issue> {
        let mut issues = Vec::new();
        if self.telemetry {
            issues.push(Issue::error(
                "telemetry-locked",
                "Telemetry was requested in config; Crabby collects none and it stays off",
            ));
        }
        if !self.diagnostics.share_requires_consent {
            issues.push(Issue::error(
                "diagnostics-consent-locked",
                "Sharing diagnostics always requires per-report consent",
            ));
        }
        if !self.diagnostics.redact_paths {
            issues.push(Issue::error(
                "diagnostics-redaction-locked",
                "Diagnostics redaction cannot be turned off",
            ));
        }
        if !(1..=90).contains(&self.diagnostics.retention_days) {
            issues.push(Issue::warn(
                "diagnostics-retention-range",
                "Diagnostics retention must be 1..=90 days",
            ));
        }
        if !(1..=365).contains(&self.activity.retention_days) {
            issues.push(Issue::warn(
                "activity-retention-range",
                "Activity retention must be 1..=365 days",
            ));
        }
        if !(10..=5000).contains(&self.activity.max_entries) {
            issues.push(Issue::warn(
                "activity-cap-range",
                "Activity history cap must be 10..=5000 entries",
            ));
        }
        if self.auto_lock_minutes == 0 {
            issues.push(Issue::warn(
                "auto-lock-never",
                "Screen never locks automatically",
            ));
        } else if self.auto_lock_minutes > 240 {
            issues.push(Issue::warn(
                "auto-lock-range",
                "Auto-lock must be 0..=240 minutes",
            ));
        }
        if !self.require_password_on_wake {
            issues.push(Issue::warn(
                "password-on-wake-off",
                "No password is required when the device wakes",
            ));
        }
        let mut seen: Vec<(&str, PermissionKind)> = Vec::new();
        for g in &self.app_grants {
            if !valid_app_id(&g.app_id) {
                issues.push(Issue::error(
                    "invalid-app-id",
                    format!(
                        "{:?} is not a valid app id; grant will be dropped",
                        g.app_id
                    ),
                ));
            }
            if seen.contains(&(g.app_id.as_str(), g.kind)) {
                issues.push(Issue::warn(
                    "duplicate-app-grant",
                    format!(
                        "Duplicate {} grant for {}; the last one wins",
                        g.kind.label(),
                        g.app_id
                    ),
                ));
            } else {
                seen.push((&g.app_id, g.kind));
            }
            if g.kind != PermissionKind::Files && g.scope.is_some() {
                issues.push(Issue::error(
                    "scope-not-applicable",
                    format!(
                        "{} grant for {} carries a file scope",
                        g.kind.label(),
                        g.app_id
                    ),
                ));
            }
            if g.kind == PermissionKind::Files && g.decision == Decision::Allow {
                match g.scope {
                    None => issues.push(Issue::error(
                        "files-scope-required",
                        format!(
                            "{} may read files with no folder scope; downgraded to ask",
                            g.app_id
                        ),
                    )),
                    Some(FileScope::FullDisk) => issues.push(Issue::warn(
                        "files-full-disk",
                        format!("{} can read the full disk", g.app_id),
                    )),
                    _ => {}
                }
            }
            if g.decision == Decision::Allow && !self.global_enabled(g.kind) {
                issues.push(Issue::new(
                    Severity::Info,
                    "grant-inert-global-off",
                    format!(
                        "{} is allowed {} but the global switch is off, so it has no effect",
                        g.app_id,
                        g.kind.label()
                    ),
                ));
            }
        }
        for g in &self.agent_grants {
            if g.decision == AgentDecision::Allow && g.capability.standing_allow_forbidden() {
                issues.push(Issue::error(
                    "agent-standing-allow-forbidden",
                    format!(
                        "Agent capability {} cannot hold a standing allow; downgraded to ask",
                        g.capability.label()
                    ),
                ));
            }
            if g.expires_unix.is_some_and(|e| now_unix >= e) {
                issues.push(Issue::new(
                    Severity::Info,
                    "agent-grant-expired",
                    format!(
                        "Agent grant for {} has expired and denies",
                        g.capability.label()
                    ),
                ));
            }
        }
        let (health, reasons) = self.protection_health(now_unix);
        if health == Health::Critical || health == Health::Warning {
            for r in reasons {
                issues.push(Issue::warn("protection-health", r));
            }
        }
        issues
    }

    /// Coerce the state into a safe one, returning the issues that
    /// were found (and, where possible, fixed). Never panics and
    /// never *grants* anything the input did not already grant:
    /// fixes only remove, downgrade, or clamp.
    pub fn sanitize(&mut self, now_unix: i64) -> Vec<Issue> {
        let issues = self.validate(now_unix);
        self.telemetry = false;
        self.diagnostics.share_requires_consent = true;
        self.diagnostics.redact_paths = true;
        self.diagnostics.retention_days = self.diagnostics.retention_days.clamp(1, 90);
        self.activity.retention_days = self.activity.retention_days.clamp(1, 365);
        self.activity.max_entries = self.activity.max_entries.clamp(10, 5000);
        self.auto_lock_minutes = self.auto_lock_minutes.min(240);
        // App grants: drop invalid ids, last duplicate wins, strip
        // stray scopes, downgrade unscoped file allows to Ask.
        let mut kept: Vec<AppGrant> = Vec::new();
        for mut g in std::mem::take(&mut self.app_grants) {
            if !valid_app_id(&g.app_id) {
                continue;
            }
            g.app_id = g.app_id.trim().to_string();
            if g.kind != PermissionKind::Files {
                g.scope = None;
            }
            if g.kind == PermissionKind::Files && g.decision == Decision::Allow && g.scope.is_none()
            {
                g.decision = Decision::Ask;
            }
            kept.retain(|k: &AppGrant| !(k.app_id == g.app_id && k.kind == g.kind));
            kept.push(g);
        }
        kept.sort_by(|a, b| a.app_id.cmp(&b.app_id).then(a.kind.key().cmp(b.kind.key())));
        self.app_grants = kept;
        // Agent grants: last duplicate wins; critical standing
        // allows downgrade to Ask.
        let mut kept: Vec<AgentGrant> = Vec::new();
        for mut g in std::mem::take(&mut self.agent_grants) {
            if g.decision == AgentDecision::Allow && g.capability.standing_allow_forbidden() {
                g.decision = AgentDecision::Ask;
            }
            kept.retain(|k: &AgentGrant| k.capability != g.capability);
            kept.push(g);
        }
        kept.sort_by_key(|g| g.capability.key());
        self.agent_grants = kept;
        issues
    }
}

// ---------- config text (key=value, like ShellConfig) ----------

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

impl PrivacySecuritySettings {
    /// Parse `key=value` config text. Unknown keys and malformed
    /// values are reported as issues and ignored; the result is
    /// always sanitized, so a hand-edited or corrupt file can
    /// never enable telemetry, a critical standing agent allow,
    /// or an unscoped file grant.
    ///
    /// Grant lines repeat:
    /// `app_permission=<app_id>:<kind>:<decision>[:<scope>]` and
    /// `agent_permission=<capability>:<decision>[:<expires_unix>]`.
    /// Probe status (firewall/antivirus/encryption), activity
    /// entries, audit and undo are runtime state and are not read
    /// from config.
    pub fn parse_config(text: &str, now_unix: i64) -> (Self, Vec<Issue>) {
        let mut s = Self::default();
        let mut issues = Vec::new();
        for (lineno, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                issues.push(Issue::warn(
                    "config-malformed-line",
                    format!("line {} is not key=value and was ignored", lineno + 1),
                ));
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            let bool_field = |slot: &mut bool, issues: &mut Vec<Issue>| match parse_bool(value) {
                Some(b) => *slot = b,
                None => issues.push(Issue::warn(
                    "config-invalid-bool",
                    format!("{key}={value:?} is not a boolean; keeping the default"),
                )),
            };
            match key {
                "privacy.camera" => bool_field(&mut s.camera, &mut issues),
                "privacy.microphone" => bool_field(&mut s.microphone, &mut issues),
                "privacy.location" => bool_field(&mut s.location, &mut issues),
                "privacy.files" => bool_field(&mut s.files, &mut issues),
                // Recorded so validation can report it; sanitize
                // forces it back off.
                "privacy.telemetry" => bool_field(&mut s.telemetry, &mut issues),
                "diagnostics.local_reports" => {
                    bool_field(&mut s.diagnostics.local_reports, &mut issues)
                }
                "diagnostics.retention_days" => match value.parse::<i64>() {
                    Ok(n) => s.diagnostics.retention_days = n.clamp(0, i64::from(u16::MAX)) as u16,
                    Err(_) => issues.push(Issue::warn(
                        "config-invalid-number",
                        format!("{key}={value:?} is not a number; keeping the default"),
                    )),
                },
                "activity.enabled" => bool_field(&mut s.activity.enabled, &mut issues),
                "activity.retention_days" => match value.parse::<i64>() {
                    Ok(n) => s.activity.retention_days = n.clamp(0, i64::from(u16::MAX)) as u16,
                    Err(_) => issues.push(Issue::warn(
                        "config-invalid-number",
                        format!("{key}={value:?} is not a number; keeping the default"),
                    )),
                },
                "activity.max_entries" => match value.parse::<i64>() {
                    Ok(n) => s.activity.max_entries = n.clamp(0, 1_000_000) as usize,
                    Err(_) => issues.push(Issue::warn(
                        "config-invalid-number",
                        format!("{key}={value:?} is not a number; keeping the default"),
                    )),
                },
                "security.auto_lock_minutes" => match value.parse::<i64>() {
                    Ok(n) => s.auto_lock_minutes = n.clamp(0, i64::from(u16::MAX)) as u16,
                    Err(_) => issues.push(Issue::warn(
                        "config-invalid-number",
                        format!("{key}={value:?} is not a number; keeping the default"),
                    )),
                },
                "security.require_password_on_wake" => {
                    bool_field(&mut s.require_password_on_wake, &mut issues)
                }
                "app_permission" => {
                    let parts: Vec<&str> = value.split(':').collect();
                    let parsed = (|| {
                        if parts.len() < 3 || parts.len() > 4 {
                            return None;
                        }
                        let kind = PermissionKind::from_key(parts[1])?;
                        let decision = Decision::from_key(parts[2])?;
                        let scope = match parts.get(3) {
                            Some(sc) => Some(FileScope::from_key(sc)?),
                            None => None,
                        };
                        Some((parts[0].trim().to_string(), kind, decision, scope))
                    })();
                    match parsed {
                        Some((app_id, kind, decision, scope)) => s.app_grants.push(AppGrant {
                            app_id,
                            kind,
                            decision,
                            scope,
                        }),
                        None => issues.push(Issue::warn(
                            "config-invalid-app-permission",
                            format!("app_permission={value:?} was ignored"),
                        )),
                    }
                }
                "agent_permission" => {
                    let parts: Vec<&str> = value.split(':').collect();
                    let parsed = (|| {
                        if parts.len() < 2 || parts.len() > 3 {
                            return None;
                        }
                        let capability = AgentCapability::from_key(parts[0])?;
                        let decision = AgentDecision::from_key(parts[1])?;
                        let expires_unix = match parts.get(2) {
                            Some(e) => Some(e.trim().parse::<i64>().ok()?),
                            None => None,
                        };
                        Some(AgentGrant {
                            capability,
                            decision,
                            expires_unix,
                        })
                    })();
                    match parsed {
                        Some(g) => s.agent_grants.push(g),
                        None => issues.push(Issue::warn(
                            "config-invalid-agent-permission",
                            format!("agent_permission={value:?} was ignored"),
                        )),
                    }
                }
                _ => issues.push(Issue::warn(
                    "config-unknown-key",
                    format!("unknown key {key:?} was ignored"),
                )),
            }
        }
        issues.extend(s.sanitize(now_unix));
        (s, issues)
    }

    /// Serialize preferences and grants. Runtime state (probe
    /// status, activity entries, audit, undo) is intentionally
    /// excluded; telemetry is written as the locked `false` it
    /// always effectively is.
    pub fn to_config_text(&self) -> String {
        let mut out = String::from("# Crabby privacy & security settings\n");
        out.push_str(&format!("privacy.camera={}\n", self.camera));
        out.push_str(&format!("privacy.microphone={}\n", self.microphone));
        out.push_str(&format!("privacy.location={}\n", self.location));
        out.push_str(&format!("privacy.files={}\n", self.files));
        out.push_str("privacy.telemetry=false\n");
        out.push_str(&format!(
            "diagnostics.local_reports={}\n",
            self.diagnostics.local_reports
        ));
        out.push_str(&format!(
            "diagnostics.retention_days={}\n",
            self.diagnostics.retention_days
        ));
        out.push_str(&format!("activity.enabled={}\n", self.activity.enabled));
        out.push_str(&format!(
            "activity.retention_days={}\n",
            self.activity.retention_days
        ));
        out.push_str(&format!(
            "activity.max_entries={}\n",
            self.activity.max_entries
        ));
        out.push_str(&format!(
            "security.auto_lock_minutes={}\n",
            self.auto_lock_minutes
        ));
        out.push_str(&format!(
            "security.require_password_on_wake={}\n",
            self.require_password_on_wake
        ));
        for g in &self.app_grants {
            out.push_str(&format!(
                "app_permission={}:{}:{}",
                g.app_id,
                g.kind.key(),
                g.decision.key()
            ));
            if let Some(scope) = g.scope {
                out.push_str(&format!(":{}", scope.key()));
            }
            out.push('\n');
        }
        for g in &self.agent_grants {
            out.push_str(&format!(
                "agent_permission={}:{}",
                g.capability.key(),
                g.decision.key()
            ));
            if let Some(exp) = g.expires_unix {
                out.push_str(&format!(":{exp}"));
            }
            out.push('\n');
        }
        out
    }
}

// ---------- row model the shell renders ----------

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    Info(String),
    Toggle {
        on: bool,
        locked: bool,
    },
    /// Opens an internal `@settings/...` route; `status` is the
    /// probe-supplied state shown on the row.
    Link {
        target: &'static str,
        status: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: &'static str,
    pub section: &'static str,
    pub label: String,
    pub desc: String,
    pub kind: RowKind,
}

fn toggle_row(
    id: &'static str,
    section: &'static str,
    label: &str,
    desc: String,
    on: bool,
    locked: bool,
) -> Row {
    Row {
        id,
        section,
        label: label.into(),
        desc,
        kind: RowKind::Toggle { on, locked },
    }
}

impl PrivacySecuritySettings {
    pub fn rows(&self, now_unix: i64) -> Vec<Row> {
        let mut rows = Vec::new();
        for kind in PermissionKind::ALL {
            let allowed = self.apps_with(kind, Decision::Allow).len();
            rows.push(toggle_row(
                match kind {
                    PermissionKind::Camera => "privacy.camera",
                    PermissionKind::Microphone => "privacy.microphone",
                    PermissionKind::Location => "privacy.location",
                    PermissionKind::Files => "privacy.files",
                },
                "App permissions",
                &format!("{} access", kind.label()),
                format!("Master switch for all apps; {allowed} app(s) allowed individually"),
                self.global_enabled(kind),
                false,
            ));
        }
        rows.push(toggle_row(
            "privacy.telemetry",
            "Telemetry & diagnostics",
            "Telemetry",
            "Crabby collects none. This cannot be turned on.".into(),
            false,
            true,
        ));
        rows.push(toggle_row(
            "diagnostics.local_reports",
            "Telemetry & diagnostics",
            "Local diagnostic reports",
            format!(
                "Stored on this device only, redacted, kept {} day(s); sharing always asks first",
                self.diagnostics.retention_days
            ),
            self.diagnostics.local_reports,
            false,
        ));
        rows.push(toggle_row(
            "activity.enabled",
            "Activity history",
            "Record activity history",
            format!(
                "Local only, kept {} day(s), up to {} entries; {} recorded",
                self.activity.retention_days,
                self.activity.max_entries,
                self.activity_entries.len()
            ),
            self.activity.enabled,
            false,
        ));
        rows.push(Row {
            id: "activity.clear",
            section: "Activity history",
            label: "Clear activity history".into(),
            desc: "Deletes every recorded entry on this device".into(),
            kind: RowKind::Info(format!("{} entries", self.activity_entries.len())),
        });
        for link in self.security_links(now_unix) {
            rows.push(Row {
                id: link.id,
                section: "Security status",
                label: link.label.into(),
                desc: link.desc,
                kind: RowKind::Link {
                    target: link.target,
                    status: link.status,
                },
            });
        }
        rows.push(Row {
            id: "security.auto_lock",
            section: "Security status",
            label: "Lock screen automatically".into(),
            desc: if self.require_password_on_wake {
                "Password required on wake".into()
            } else {
                "No password required on wake".into()
            },
            kind: RowKind::Info(if self.auto_lock_minutes == 0 {
                "Never".into()
            } else {
                format!("After {} min", self.auto_lock_minutes)
            }),
        });
        for cap in AgentCapability::ALL {
            let decision = self.agent_decision(cap, now_unix);
            rows.push(Row {
                id: match cap {
                    AgentCapability::ReadFiles => "agent.read_files",
                    AgentCapability::WriteFiles => "agent.write_files",
                    AgentCapability::DeleteFiles => "agent.delete_files",
                    AgentCapability::RunCommands => "agent.run_commands",
                    AgentCapability::NetworkAccess => "agent.network",
                    AgentCapability::SendMessages => "agent.send_messages",
                    AgentCapability::SpendMoney => "agent.spend_money",
                    AgentCapability::ChangeSettings => "agent.change_settings",
                    AgentCapability::UseCamera => "agent.camera",
                    AgentCapability::UseMicrophone => "agent.microphone",
                    AgentCapability::UseLocation => "agent.location",
                },
                section: "Agent permissions",
                label: cap.label().into(),
                desc: format!(
                    "{:?} risk{}; every decision is audited",
                    cap.risk(),
                    if cap.standing_allow_forbidden() {
                        ", no standing allow"
                    } else {
                        ""
                    }
                ),
                kind: RowKind::Info(match decision {
                    AgentDecision::Deny => "Denied".into(),
                    AgentDecision::Ask => "Ask each time".into(),
                    AgentDecision::Allow => "Allowed".into(),
                    AgentDecision::AllowOnce => "Allowed once".into(),
                }),
            });
        }
        rows
    }

    /// Apply a toggle-row interaction by id. Returns a status
    /// line; locked and non-toggle rows are explanatory no-ops.
    /// The caller persists `to_config_text()` afterwards.
    pub fn apply_toggle(&mut self, id: &str) -> String {
        let on_off = |b: bool| if b { "on" } else { "off" };
        match id {
            "privacy.camera" | "privacy.microphone" | "privacy.location" | "privacy.files" => {
                let kind = PermissionKind::from_key(id.trim_start_matches("privacy."))
                    .expect("static row id");
                let on = !self.global_enabled(kind);
                self.set_global(kind, on);
                format!("{} access {}", kind.label(), on_off(on))
            }
            "privacy.telemetry" => "Telemetry is always off in Crabby".into(),
            "diagnostics.local_reports" => {
                self.diagnostics.local_reports = !self.diagnostics.local_reports;
                format!(
                    "Local diagnostic reports {}",
                    on_off(self.diagnostics.local_reports)
                )
            }
            "activity.enabled" => {
                self.activity.enabled = !self.activity.enabled;
                format!("Activity history {}", on_off(self.activity.enabled))
            }
            "activity.clear" => format!("Cleared {} activity entries", self.clear_activity()),
            _ => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000;

    #[test]
    fn defaults_are_private() {
        let s = PrivacySecuritySettings::default();
        for kind in PermissionKind::ALL {
            assert!(!s.global_enabled(kind), "{kind:?} must start off");
            assert_eq!(
                s.check_app("org.example.App", kind, None),
                Access::DeniedGlobalOff
            );
        }
        assert!(!s.effective_telemetry());
        assert!(!s.diagnostics.local_reports);
        assert!(s.diagnostics.share_requires_consent && s.diagnostics.redact_paths);
        assert!(!s.activity.enabled);
        assert!(s.require_password_on_wake);
        for cap in AgentCapability::ALL {
            assert_eq!(
                s.agent_decision(cap, NOW),
                AgentDecision::Deny,
                "{cap:?} must deny by default"
            );
        }
    }

    #[test]
    fn app_permissions_global_gate_and_scope() {
        let mut s = PrivacySecuritySettings::default();
        s.set_app_permission(
            "org.example.Camera",
            PermissionKind::Camera,
            Decision::Allow,
            None,
        )
        .unwrap();
        // Grant is inert while the master switch is off.
        assert_eq!(
            s.check_app("org.example.Camera", PermissionKind::Camera, None),
            Access::DeniedGlobalOff
        );
        s.set_global(PermissionKind::Camera, true);
        assert_eq!(
            s.check_app("org.example.Camera", PermissionKind::Camera, None),
            Access::Allowed
        );
        assert_eq!(
            s.check_app("org.other.App", PermissionKind::Camera, None),
            Access::AskFirst
        );
        s.set_app_permission(
            "org.other.App",
            PermissionKind::Camera,
            Decision::Deny,
            None,
        )
        .unwrap();
        assert_eq!(
            s.check_app("org.other.App", PermissionKind::Camera, None),
            Access::DeniedByUser
        );
        // Files: scope required, scope enforced, Home covers sub-areas.
        assert!(s
            .set_app_permission(
                "org.example.Files",
                PermissionKind::Files,
                Decision::Allow,
                None
            )
            .is_err());
        s.set_app_permission(
            "org.example.Files",
            PermissionKind::Files,
            Decision::Allow,
            Some(FileScope::Documents),
        )
        .unwrap();
        s.set_global(PermissionKind::Files, true);
        assert_eq!(
            s.check_app(
                "org.example.Files",
                PermissionKind::Files,
                Some("documents")
            ),
            Access::Allowed
        );
        assert_eq!(
            s.check_app(
                "org.example.Files",
                PermissionKind::Files,
                Some("downloads")
            ),
            Access::DeniedOutsideScope
        );
        assert!(FileScope::Home.covers("pictures") && !FileScope::Home.covers("system"));
        assert!(FileScope::FullDisk.covers("system"));
        // Invalid ids and stray scopes are rejected, revocation works.
        assert!(s
            .set_app_permission("../evil", PermissionKind::Camera, Decision::Allow, None)
            .is_err());
        assert!(s
            .set_app_permission(
                "org.example.Camera",
                PermissionKind::Camera,
                Decision::Allow,
                Some(FileScope::Home)
            )
            .is_err());
        assert_eq!(s.revoke_all_for_app("org.example.Camera"), 1);
        assert!(s.revoke_app_permission("org.other.App", PermissionKind::Camera));
        assert!(!valid_app_id("has space") && !valid_app_id(".hidden") && valid_app_id("firefox"));
    }

    #[test]
    fn telemetry_and_diagnostics_are_locked() {
        let mut s = PrivacySecuritySettings::default();
        assert!(s.set_telemetry(true).is_err());
        assert!(!s.telemetry && !s.effective_telemetry());
        assert!(s.set_telemetry(false).is_ok());
        // Even direct field tampering is coerced by sanitize.
        s.telemetry = true;
        s.diagnostics.share_requires_consent = false;
        s.diagnostics.redact_paths = false;
        let issues = s.sanitize(NOW);
        assert!(!s.telemetry);
        assert!(s.diagnostics.share_requires_consent && s.diagnostics.redact_paths);
        assert!(issues.iter().any(|i| i.code == "telemetry-locked"));
        assert_eq!(
            s.apply_toggle("privacy.telemetry"),
            "Telemetry is always off in Crabby"
        );
    }

    #[test]
    fn activity_history_off_by_default_prunes_and_clears() {
        let mut s = PrivacySecuritySettings::default();
        assert!(!s.record_activity(NOW, "files", "opened report.txt"));
        assert!(s.activity_entries().is_empty());
        s.activity.enabled = true;
        s.activity.retention_days = 1;
        s.activity.max_entries = 10;
        assert!(s.record_activity(NOW - 2 * 86_400, "files", "old entry"));
        // Recording a fresh entry prunes the expired one.
        assert!(s.record_activity(NOW, "files", "token=abc123 opened x"));
        assert_eq!(s.activity_entries().len(), 1);
        assert!(!s.activity_entries()[0].summary.contains("abc123"));
        for i in 0..15 {
            s.record_activity(NOW, "apps", &format!("launch {i}"));
        }
        assert_eq!(s.activity_entries().len(), 10);
        assert_eq!(s.clear_activity(), 10);
        assert!(s.activity_entries().is_empty());
    }

    #[test]
    fn agent_deny_default_audit_allow_once_and_undo() {
        let mut s = PrivacySecuritySettings::default();
        s.set_global(PermissionKind::Files, true);
        // Deny by default, and the denial is audited.
        assert_eq!(
            s.authorize_agent(
                "agent-a",
                AgentCapability::WriteFiles,
                "write notes.txt",
                NOW
            ),
            AuditOutcome::Denied
        );
        assert_eq!(s.audit_log().len(), 1);
        assert_eq!(s.audit_log()[0].outcome, AuditOutcome::Denied);
        // Critical capabilities cannot hold a standing allow.
        assert!(s
            .set_agent_permission(AgentCapability::DeleteFiles, AgentDecision::Allow, None)
            .is_err());
        assert!(s
            .set_agent_permission(AgentCapability::SpendMoney, AgentDecision::Allow, None)
            .is_err());
        // Ask -> pending; AllowOnce -> allowed exactly once.
        s.set_agent_permission(AgentCapability::DeleteFiles, AgentDecision::Ask, None)
            .unwrap();
        assert_eq!(
            s.authorize_agent("agent-a", AgentCapability::DeleteFiles, "delete tmp", NOW),
            AuditOutcome::PendingConfirmation
        );
        s.set_agent_permission(AgentCapability::DeleteFiles, AgentDecision::AllowOnce, None)
            .unwrap();
        assert_eq!(
            s.authorize_agent("agent-a", AgentCapability::DeleteFiles, "delete tmp", NOW),
            AuditOutcome::Allowed
        );
        assert_eq!(
            s.authorize_agent("agent-a", AgentCapability::DeleteFiles, "delete tmp", NOW),
            AuditOutcome::Denied
        );
        // Sensor capability is gated by the global master switch
        // even with a standing allow.
        s.set_agent_permission(AgentCapability::UseCamera, AgentDecision::Allow, None)
            .unwrap();
        assert_eq!(
            s.authorize_agent("agent-a", AgentCapability::UseCamera, "photo", NOW),
            AuditOutcome::Denied
        );
        s.set_global(PermissionKind::Camera, true);
        assert_eq!(
            s.authorize_agent("agent-a", AgentCapability::UseCamera, "photo", NOW),
            AuditOutcome::Allowed
        );
        // Expired grants deny.
        s.set_agent_permission(
            AgentCapability::NetworkAccess,
            AgentDecision::Allow,
            Some(NOW - 1),
        )
        .unwrap();
        assert_eq!(
            s.agent_decision(AgentCapability::NetworkAccess, NOW),
            AgentDecision::Deny
        );
        // Undo: one-shot, expiry-aware, audited.
        let id = s.record_agent_action(
            "agent-a",
            AgentCapability::WriteFiles,
            "renamed a.txt to b.txt password=hunter2",
            Some("rename b.txt back to a.txt"),
            true,
            NOW,
            Some(NOW + 3600),
        );
        assert_eq!(s.undoable(NOW).len(), 1);
        assert!(!s.undoable(NOW)[0].summary.contains("hunter2"));
        let undone = s.undo(id, NOW + 10).unwrap();
        assert!(undone.undone);
        assert_eq!(s.undo(id, NOW + 20), Err(UndoError::AlreadyUndone));
        assert_eq!(s.undo(999_999, NOW), Err(UndoError::NotFound));
        let id2 = s.record_agent_action(
            "agent-a",
            AgentCapability::WriteFiles,
            "moved c.txt",
            Some("move c.txt back"),
            true,
            NOW,
            Some(NOW + 60),
        );
        assert_eq!(s.undo(id2, NOW + 61), Err(UndoError::Expired));
        // Failed actions are audited but never undoable.
        s.record_agent_action(
            "agent-a",
            AgentCapability::WriteFiles,
            "write failed",
            Some("nothing"),
            false,
            NOW,
            None,
        );
        assert!(s.undoable(NOW + 61).is_empty());
        assert!(s
            .audit_log()
            .iter()
            .any(|e| e.outcome == AuditOutcome::Undone));
        // Sequence numbers are monotonic.
        assert!(s.audit_log().windows(2).all(|w| w[0].seq < w[1].seq));
    }

    #[test]
    fn protection_health_and_links() {
        let mut s = PrivacySecuritySettings::default();
        let (health, _) = s.protection_health(NOW);
        assert_eq!(health, Health::Unknown);
        s.protection.firewall = ServiceState::Off;
        assert_eq!(s.protection_health(NOW).0, Health::Critical);
        s.protection.firewall = ServiceState::On;
        s.protection.antivirus = ServiceState::On;
        s.protection.antivirus_name = "ClamAV".into();
        // On but never scanned: warning, not good.
        assert_eq!(s.protection_health(NOW).0, Health::Warning);
        s.protection.last_scan_unix = Some(NOW - 3600);
        s.protection.definitions_updated_unix = Some(NOW - 3600);
        s.encryption.disk = EncryptionState::Encrypted;
        s.encryption.algorithm = "LUKS2".into();
        // Encrypted without confirmed recovery backup: warning.
        assert_eq!(s.protection_health(NOW).0, Health::Warning);
        s.encryption.recovery_key_backed_up = true;
        assert_eq!(s.protection_health(NOW).0, Health::Good);
        assert!(s.encryption_summary().contains("LUKS2"));
        // Stale scan drops back to warning.
        s.protection.last_scan_unix = Some(NOW - SCAN_STALE_SECS - 1);
        assert_eq!(s.protection_health(NOW).0, Health::Warning);
        let links = s.security_links(NOW);
        assert_eq!(links.len(), 5);
        assert!(links.iter().all(|l| l.target.starts_with("@settings/")));
        assert!(links
            .iter()
            .any(|l| l.id == "security.firewall" && l.status == "On"));
        assert!(links
            .iter()
            .any(|l| l.id == "security.antivirus" && l.desc.contains("ClamAV")));
    }

    #[test]
    fn config_round_trip() {
        let mut s = PrivacySecuritySettings::default();
        s.camera = true;
        s.files = true;
        s.diagnostics.local_reports = true;
        s.activity.enabled = true;
        s.activity.retention_days = 90;
        s.auto_lock_minutes = 15;
        s.set_app_permission(
            "org.example.Files",
            PermissionKind::Files,
            Decision::Allow,
            Some(FileScope::Documents),
        )
        .unwrap();
        s.set_app_permission(
            "org.example.Cam",
            PermissionKind::Camera,
            Decision::Deny,
            None,
        )
        .unwrap();
        s.set_agent_permission(AgentCapability::ReadFiles, AgentDecision::Ask, None)
            .unwrap();
        s.set_agent_permission(
            AgentCapability::NetworkAccess,
            AgentDecision::Allow,
            Some(NOW + 86_400),
        )
        .unwrap();
        let (back, issues) = PrivacySecuritySettings::parse_config(&s.to_config_text(), NOW);
        assert!(
            issues.iter().all(|i| i.severity == Severity::Info),
            "unexpected issues: {issues:?}"
        );
        assert_eq!(back.to_config_text(), s.to_config_text());
        assert_eq!(back.app_grants(), s.app_grants());
        assert_eq!(back.agent_grants(), s.agent_grants());
    }

    #[test]
    fn config_validation_coerces_unsafe_input() {
        let text = "\
privacy.telemetry=true
privacy.camera=maybe
diagnostics.retention_days=9999
activity.retention_days=-3
activity.max_entries=2
security.auto_lock_minutes=99999
app_permission=../evil:camera:allow
app_permission=org.example.Files:files:allow
app_permission=org.example.Files:files:allow:full_disk
app_permission=org.example.Cam:camera:allow:home
app_permission=garbage
agent_permission=delete_files:allow
agent_permission=spend_money:allow_once
agent_permission=bogus:allow
unknown.key=1
not a config line
";
        let (s, issues) = PrivacySecuritySettings::parse_config(text, NOW);
        assert!(!s.telemetry && !s.effective_telemetry());
        assert!(!s.camera, "invalid bool keeps the off default");
        assert_eq!(s.diagnostics.retention_days, 90);
        assert_eq!(s.activity.retention_days, 1);
        assert_eq!(s.activity.max_entries, 10);
        assert_eq!(s.auto_lock_minutes, 240);
        // Invalid app dropped; duplicate last-wins keeps full_disk
        // (warned, not silently narrowed); stray scope stripped.
        assert_eq!(s.app_grants().len(), 2);
        let files = s
            .app_grants()
            .iter()
            .find(|g| g.app_id == "org.example.Files")
            .unwrap();
        assert_eq!(files.scope, Some(FileScope::FullDisk));
        let cam = s
            .app_grants()
            .iter()
            .find(|g| g.app_id == "org.example.Cam")
            .unwrap();
        assert_eq!(cam.scope, None);
        // Critical standing allow downgraded to ask; allow_once kept.
        assert_eq!(
            s.agent_decision(AgentCapability::DeleteFiles, NOW),
            AgentDecision::Ask
        );
        assert_eq!(
            s.agent_decision(AgentCapability::SpendMoney, NOW),
            AgentDecision::AllowOnce
        );
        for code in [
            "telemetry-locked",
            "config-invalid-bool",
            "invalid-app-id",
            "files-full-disk",
            "agent-standing-allow-forbidden",
            "config-unknown-key",
            "config-malformed-line",
        ] {
            assert!(
                issues.iter().any(|i| i.code == code),
                "missing issue {code}: {issues:?}"
            );
        }
    }

    #[test]
    fn rows_cover_every_area_and_toggles_apply() {
        let mut s = PrivacySecuritySettings::default();
        let rows = s.rows(NOW);
        for section in [
            "App permissions",
            "Telemetry & diagnostics",
            "Activity history",
            "Security status",
            "Agent permissions",
        ] {
            assert!(
                rows.iter().any(|r| r.section == section),
                "missing {section}"
            );
        }
        let telemetry = rows.iter().find(|r| r.id == "privacy.telemetry").unwrap();
        assert_eq!(
            telemetry.kind,
            RowKind::Toggle {
                on: false,
                locked: true
            }
        );
        assert_eq!(
            rows.iter()
                .filter(|r| r.section == "Agent permissions")
                .count(),
            AgentCapability::ALL.len()
        );
        assert!(rows
            .iter()
            .any(|r| matches!(&r.kind, RowKind::Link { target, .. } if *target == "@settings/privacy-security/firewall")));
        assert_eq!(s.apply_toggle("privacy.camera"), "Camera access on");
        assert!(s.camera);
        assert_eq!(s.apply_toggle("privacy.camera"), "Camera access off");
        assert_eq!(s.apply_toggle("activity.enabled"), "Activity history on");
        assert_eq!(s.apply_toggle("bogus.id"), "");
    }

    #[test]
    fn redaction_masks_secrets_and_truncates() {
        assert_eq!(
            redact_summary("login password=hunter2 ok"),
            "login password=[redacted] ok"
        );
        assert_eq!(
            redact_summary("Authorization: Bearer abc.def"),
            "Authorization: [redacted]"
        );
        assert_eq!(
            redact_summary("token: abc123 done"),
            "token: [redacted] done"
        );
        assert!(!redact_summary(&"x ".repeat(200)).chars().count() > 160);
        assert_eq!(redact_summary("plain summary"), "plain summary");
    }
}

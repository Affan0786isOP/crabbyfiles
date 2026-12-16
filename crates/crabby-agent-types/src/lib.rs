//! Shared semantic-agent vocabulary for the Crabby suite.
//!
//! Why a separate crate instead of living in `crabby-agent`: the bus
//! crate depends on `crabby-core` and the app facades, so types the
//! facades themselves use cannot live there without a dependency
//! cycle. This crate has **zero dependencies** and sits below every
//! facade; facades re-export these types under their historical names
//! (`Access`, `Permission`, `AgentPermissions`, ...) so callers do not
//! change. See `docs/AGENT_SECURITY_MODEL.md` for the model and the
//! migration recipe for facades not yet migrated.
//!
//! The vocabulary, deliberately small:
//! - [`PermissionLevel`] — ordered grant strength, including `Deny`
//!   (an explicit carve-out that beats a broader grant).
//! - [`AgentPermissions`] — the boolean facade grant shape
//!   (read / sensitive-read / control / confirmation).
//! - [`ActionInfo`] — one catalog entry describing an action.
//! - [`Plan`] + [`Confirmation`] — dry-run description and the
//!   confirmation gate state.
//! - [`AuditEntry`] / [`AuditOutcome`] — one append-only audit record.
//! - [`AgentError`] — the shared error taxonomy.
//! - [`SessionQuota`] — per-session request/mutation caps + expiry.
//! - [`is_sensitive_file_name`] / [`windows_unsafe_name_reason`] —
//!   name checks every file-touching facade should apply on all
//!   platforms, so a grant made on Linux cannot be used to plant or
//!   read names that are dangerous on Windows.

use std::path::PathBuf;

/// Ordered grant strength. `Deny` is an explicit carve-out: a nested
/// `Deny` grant inside a broader read/write grant wins for its subtree
/// (longest-match resolution in the file facade). `Operator`/`Admin`
/// are the system-tool levels (services/devices); for file roots they
/// simply satisfy `ReadWrite`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum PermissionLevel {
    #[default]
    Deny,
    ReadOnly,
    ReadWrite,
    Operator,
    Admin,
}

impl PermissionLevel {
    pub fn label(self) -> &'static str {
        match self {
            PermissionLevel::Deny => "denied",
            PermissionLevel::ReadOnly => "read-only",
            PermissionLevel::ReadWrite => "read-write",
            PermissionLevel::Operator => "operator",
            PermissionLevel::Admin => "administrator",
        }
    }

    /// Does this grant satisfy `needed`? `Deny` satisfies nothing
    /// except an explicit `Deny` requirement (which no action has).
    pub fn allows(self, needed: PermissionLevel) -> bool {
        self >= needed && self != PermissionLevel::Deny
    }
}

/// The boolean grant shape shared by the per-app facades. Sensitive
/// reads (note bodies, clipboard secrets, credential files) are a
/// separate grant from ordinary reads on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPermissions {
    pub can_read: bool,
    /// Bodies/secrets/credential material. Separate from `can_read`;
    /// every sensitive read should be audited.
    pub can_read_sensitive: bool,
    pub can_control: bool,
    /// Control actions additionally need explicit confirmation.
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    /// Read-only by default; control and sensitive reads must be
    /// granted explicitly.
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_sensitive: false,
            can_control: false,
            require_confirmation: true,
        }
    }
}

impl AgentPermissions {
    pub fn read_only() -> Self {
        Self::default()
    }

    pub fn denied() -> Self {
        Self {
            can_read: false,
            can_read_sensitive: false,
            can_control: false,
            require_confirmation: true,
        }
    }

    /// Coarse level this grant amounts to, for catalogs/UIs.
    pub fn level(&self) -> PermissionLevel {
        if self.can_control {
            PermissionLevel::ReadWrite
        } else if self.can_read {
            PermissionLevel::ReadOnly
        } else {
            PermissionLevel::Deny
        }
    }
}

/// One catalog entry: what an action is and whether this caller may
/// run it right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    /// Why not allowed / what confirmation is needed; empty if plain.
    pub reason: String,
    pub mutates: bool,
    pub level: PermissionLevel,
}

impl ActionInfo {
    pub fn new(
        name: &'static str,
        description: &'static str,
        allowed: bool,
        requires_confirmation: bool,
        reason: String,
    ) -> Self {
        Self {
            name,
            description,
            allowed,
            requires_confirmation,
            reason,
            mutates: false,
            level: PermissionLevel::ReadOnly,
        }
    }

    pub fn mutating(mut self, level: PermissionLevel) -> Self {
        self.mutates = true;
        self.level = level;
        self
    }
}

/// Confirmation gate state for one action invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmation {
    NotRequired,
    Required,
    Confirmed,
}

impl Confirmation {
    pub fn for_action(requires_confirmation: bool, confirmed: bool) -> Confirmation {
        match (requires_confirmation, confirmed) {
            (false, _) => Confirmation::NotRequired,
            (true, true) => Confirmation::Confirmed,
            (true, false) => Confirmation::Required,
        }
    }

    /// `Err(ConfirmationRequired)` while the gate is still `Required`.
    pub fn check(self, action: &str) -> Result<(), AgentError> {
        match self {
            Confirmation::Required => Err(AgentError::ConfirmationRequired {
                action: action.to_string(),
            }),
            _ => Ok(()),
        }
    }
}

/// A validated, not-yet-executed action: what *would* happen. Hosts
/// show this in an approval prompt, then execute the same request.
/// `description` is for the human approver; audit trails should record
/// `action` + `paths`, not free-text descriptions that may embed
/// user query text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub action: String,
    pub description: String,
    pub mutates: bool,
    pub requires_confirmation: bool,
    pub paths: Vec<PathBuf>,
}

/// Outcome recorded for every audited attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditOutcome {
    Completed,
    Denied,
    Failed,
    DryRun,
}

impl AuditOutcome {
    pub fn label(self) -> &'static str {
        match self {
            AuditOutcome::Completed => "completed",
            AuditOutcome::Denied => "denied",
            AuditOutcome::Failed => "failed",
            AuditOutcome::DryRun => "dry_run",
        }
    }
}

/// One append-only audit record. Superset of the shapes the facades
/// historically defined locally; fields a facade does not use stay at
/// their empty defaults (`seq` 0, no paths, empty actor/target).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    /// Monotonic sequence within the owning session, starting at 1
    /// where the facade sequences entries; 0 when it does not.
    pub seq: u64,
    pub at_unix: i64,
    pub actor: String,
    /// Stable machine-readable action/kind name.
    pub action: String,
    /// Target id (service/device/note id) where applicable.
    pub target: String,
    pub paths: Vec<PathBuf>,
    pub outcome: AuditOutcome,
    pub ok: bool,
    pub detail: String,
    /// How a human would undo this, where that applies.
    pub undo_note: String,
    /// Hex hash-chain commitment of the persisted entry, when a
    /// persistent audit file (`foundation::audit`) recorded it;
    /// `None` for in-memory-only entries and for the entry whose
    /// sink write failed.
    pub hash: Option<String>,
}

impl AuditEntry {
    /// The per-app facade shape: time, action, detail, ok, undo note.
    pub fn new(at_unix: i64, action: &str, detail: String, ok: bool, undo_note: &str) -> Self {
        Self {
            seq: 0,
            at_unix,
            actor: String::new(),
            action: action.to_string(),
            target: String::new(),
            paths: Vec::new(),
            outcome: if ok {
                AuditOutcome::Completed
            } else {
                AuditOutcome::Denied
            },
            ok,
            detail,
            undo_note: undo_note.to_string(),
            hash: None,
        }
    }

    /// One JSON object (no trailing newline), for JSON-lines sinks.
    /// Keys keep the file facade's historical spelling
    /// (`unix_time`, `kind`) so existing audit files stay parseable.
    pub fn to_json(&self) -> String {
        let paths: Vec<String> = self
            .paths
            .iter()
            .map(|p| format!("\"{}\"", json_escape(&p.to_string_lossy())))
            .collect();
        let hash = match &self.hash {
            Some(h) => format!("\"{}\"", json_escape(h)),
            None => "null".to_string(),
        };
        format!(
            "{{\"seq\":{},\"unix_time\":{},\"actor\":\"{}\",\"kind\":\"{}\",\"paths\":[{}],\"outcome\":\"{}\",\"detail\":\"{}\",\"hash\":{}}}",
            self.seq,
            self.at_unix,
            json_escape(&self.actor),
            json_escape(&self.action),
            paths.join(","),
            self.outcome.label(),
            json_escape(&self.detail),
            hash,
        )
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Shared error taxonomy. `PermissionDenied` / `OutsideRoot` /
/// `ConfirmationRequired` / `QuotaExceeded` / `Expired` mean policy
/// said no and nothing was touched; hosts can surface these to the
/// agent so it adjusts instead of retrying blindly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentError {
    /// Canonical path is not inside any granted root.
    OutsideRoot {
        path: PathBuf,
    },
    PermissionDenied {
        reason: String,
    },
    ConfirmationRequired {
        action: String,
    },
    NotFound {
        path: PathBuf,
    },
    Conflict {
        path: PathBuf,
    },
    InvalidInput {
        reason: String,
    },
    /// A per-request bound (entries/bytes/files) was exceeded.
    LimitExceeded {
        reason: String,
    },
    /// A per-session quota (requests/mutations) is exhausted.
    QuotaExceeded {
        reason: String,
    },
    /// The session grant has expired.
    Expired,
    NotImplemented {
        reason: String,
    },
    NothingToUndo,
    NothingToRedo,
    Io {
        reason: String,
    },
}

impl AgentError {
    /// Policy said no (as opposed to the operation failing).
    pub fn is_denial(&self) -> bool {
        matches!(
            self,
            AgentError::OutsideRoot { .. }
                | AgentError::PermissionDenied { .. }
                | AgentError::ConfirmationRequired { .. }
                | AgentError::QuotaExceeded { .. }
                | AgentError::Expired
        )
    }

    /// Stable machine-readable code for transports (MCP/IPC).
    pub fn code(&self) -> &'static str {
        match self {
            AgentError::OutsideRoot { .. } => "outside_root",
            AgentError::PermissionDenied { .. } => "permission_denied",
            AgentError::ConfirmationRequired { .. } => "confirmation_required",
            AgentError::NotFound { .. } => "not_found",
            AgentError::Conflict { .. } => "conflict",
            AgentError::InvalidInput { .. } => "invalid_input",
            AgentError::LimitExceeded { .. } => "limit_exceeded",
            AgentError::QuotaExceeded { .. } => "quota_exceeded",
            AgentError::Expired => "expired",
            AgentError::NotImplemented { .. } => "not_implemented",
            AgentError::NothingToUndo => "nothing_to_undo",
            AgentError::NothingToRedo => "nothing_to_redo",
            AgentError::Io { .. } => "io",
        }
    }
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::OutsideRoot { path } => {
                write!(f, "outside granted roots: {}", path.display())
            }
            AgentError::PermissionDenied { reason } => write!(f, "permission denied: {reason}"),
            AgentError::ConfirmationRequired { action } => {
                write!(f, "confirmation required: {action}")
            }
            AgentError::NotFound { path } => write!(f, "not found: {}", path.display()),
            AgentError::Conflict { path } => {
                write!(f, "destination already exists: {}", path.display())
            }
            AgentError::InvalidInput { reason } => write!(f, "invalid input: {reason}"),
            AgentError::LimitExceeded { reason } => write!(f, "limit exceeded: {reason}"),
            AgentError::QuotaExceeded { reason } => write!(f, "quota exceeded: {reason}"),
            AgentError::Expired => write!(f, "agent session grant has expired"),
            AgentError::NotImplemented { reason } => write!(f, "not implemented: {reason}"),
            AgentError::NothingToUndo => write!(f, "nothing to undo"),
            AgentError::NothingToRedo => write!(f, "nothing to redo"),
            AgentError::Io { reason } => write!(f, "io error: {reason}"),
        }
    }
}

impl std::error::Error for AgentError {}

impl From<std::io::Error> for AgentError {
    fn from(e: std::io::Error) -> AgentError {
        AgentError::Io {
            reason: e.to_string(),
        }
    }
}

/// Per-session caps. Defaults are generous (a long interactive
/// session never notices) but finite, so a runaway or hostile agent
/// cannot loop forever, grow the audit log without bound, or keep a
/// grant alive indefinitely when the host set an expiry.
/// `0` means unlimited for the numeric caps (host opt-out).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionQuota {
    /// Total requests (plans + executions) in the session.
    pub max_requests: u64,
    /// Total mutating executions in the session.
    pub max_mutations: u64,
    /// Unix time after which every request is `Expired`.
    pub expires_at_unix: Option<i64>,
}

impl Default for SessionQuota {
    fn default() -> Self {
        Self {
            max_requests: 100_000,
            max_mutations: 10_000,
            expires_at_unix: None,
        }
    }
}

impl SessionQuota {
    pub fn unlimited() -> Self {
        Self {
            max_requests: 0,
            max_mutations: 0,
            expires_at_unix: None,
        }
    }

    /// Check counters *before* running request number
    /// `requests_done + 1`. `mutating` counts against the mutation cap.
    pub fn check(
        &self,
        requests_done: u64,
        mutations_done: u64,
        mutating: bool,
        now_unix: i64,
    ) -> Result<(), AgentError> {
        if let Some(expiry) = self.expires_at_unix {
            if now_unix >= expiry {
                return Err(AgentError::Expired);
            }
        }
        if self.max_requests > 0 && requests_done >= self.max_requests {
            return Err(AgentError::QuotaExceeded {
                reason: format!("session request cap {} reached", self.max_requests),
            });
        }
        if mutating && self.max_mutations > 0 && mutations_done >= self.max_mutations {
            return Err(AgentError::QuotaExceeded {
                reason: format!("session mutation cap {} reached", self.max_mutations),
            });
        }
        Ok(())
    }
}

/// Credential/secret file names that a plain read grant must not
/// expose. Matched case-insensitively on the bare file name. This is
/// a denylist, not a proof: hosts handling real secrets should also
/// use `Deny` roots. Hosts may override per policy
/// (`allow_sensitive_read` in the file facade).
pub fn is_sensitive_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == ".env" || lower.starts_with(".env.") {
        return true;
    }
    const EXACT: &[&str] = &[
        ".npmrc",
        ".netrc",
        "_netrc",
        ".pypirc",
        ".git-credentials",
        ".dockercfg",
        "credentials",
        "credentials.json",
        "secrets.json",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "id_ecdsa_sk",
        "id_ed25519_sk",
        // Credential directories: callers check every path
        // component, so `notes.txt -> ../.ssh/config` and a
        // tree copy containing `.aws/` are judged by the
        // directory even when the leaf name is benign.
        ".ssh",
        ".aws",
        ".gnupg",
        ".kube",
        ".docker",
        ".azure",
        ".password-store",
    ];
    if EXACT.contains(&lower.as_str()) {
        return true;
    }
    // Private-key / credential-store extensions and key-file prefixes
    // (id_rsa.pub is the public half and stays readable).
    if lower.ends_with(".pub") {
        return false;
    }
    const PREFIXES: &[&str] = &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "credentials"];
    if PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    const SUFFIXES: &[&str] = &[
        ".pem",
        ".key",
        ".p12",
        ".pfx",
        ".keystore",
        ".jks",
        ".kdbx",
        ".ppk",
    ];
    SUFFIXES.iter().any(|s| lower.ends_with(s))
}

/// Why a bare file name is unsafe on Windows (alternate data streams,
/// reserved device names, trailing dot/space, illegal characters),
/// or `None` if it is fine. Applied on **all** platforms by the file
/// facade: a name planted or read through a grant on Linux must not
/// become a stream/device alias when the tree is later opened on
/// Windows, and vice versa.
pub fn windows_unsafe_name_reason(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("empty name");
    }
    if name.contains(':') {
        return Some("colon (alternate data stream / drive syntax)");
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*') || (c as u32) < 0x20)
    {
        return Some("character illegal on Windows");
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("trailing dot or space (stripped by Windows)");
    }
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&upper.as_str()) {
        return Some("reserved Windows device name");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_allows_nothing_and_orders_lowest() {
        assert!(PermissionLevel::Deny < PermissionLevel::ReadOnly);
        assert!(!PermissionLevel::Deny.allows(PermissionLevel::ReadOnly));
        assert!(PermissionLevel::ReadWrite.allows(PermissionLevel::ReadOnly));
        assert!(!PermissionLevel::ReadOnly.allows(PermissionLevel::ReadWrite));
        assert!(PermissionLevel::Admin.allows(PermissionLevel::Operator));
    }

    #[test]
    fn sensitive_names() {
        for n in [
            ".env",
            ".env.production",
            "server.pem",
            "id_rsa",
            "id_ed25519.bak",
            "credentials.json",
            "Credentials",
            ".ssh",
            ".aws",
            ".gnupg",
            ".npmrc",
            "key.p12",
        ] {
            assert!(is_sensitive_file_name(n), "{n}");
        }
        for n in [
            "env.txt",
            "id_rsa.pub",
            "notes.md",
            "monkey.txt",
            "keyboard.key.txt",
        ] {
            assert!(!is_sensitive_file_name(n), "{n}");
        }
    }

    #[test]
    fn windows_unsafe_names() {
        for n in [
            "file.txt:stream",
            "CON",
            "con.txt",
            "COM1",
            "lpt9.log",
            "name.",
            "name ",
            "a<b",
            "",
        ] {
            assert!(windows_unsafe_name_reason(n).is_some(), "{n:?}");
        }
        for n in ["console.txt", "com10", "normal file.txt", ".env"] {
            assert!(windows_unsafe_name_reason(n).is_none(), "{n:?}");
        }
    }

    #[test]
    fn quota_and_expiry() {
        let q = SessionQuota {
            max_requests: 2,
            max_mutations: 1,
            expires_at_unix: Some(100),
        };
        assert!(q.check(0, 0, true, 99).is_ok());
        assert!(matches!(
            q.check(2, 0, false, 99),
            Err(AgentError::QuotaExceeded { .. })
        ));
        assert!(matches!(
            q.check(0, 1, true, 99),
            Err(AgentError::QuotaExceeded { .. })
        ));
        assert!(q.check(0, 1, false, 99).is_ok());
        assert!(matches!(
            q.check(0, 0, false, 100),
            Err(AgentError::Expired)
        ));
        assert!(SessionQuota::unlimited()
            .check(u64::MAX, u64::MAX, true, i64::MAX)
            .is_ok());
    }

    #[test]
    fn audit_json_keeps_historical_keys() {
        let mut e = AuditEntry::new(7, "read_text", "ok".into(), true, "");
        e.seq = 3;
        e.actor = "a\"b".into();
        e.paths = vec![PathBuf::from("/x/y.txt")];
        let j = e.to_json();
        assert!(j.contains("\"unix_time\":7"), "{j}");
        assert!(j.contains("\"kind\":\"read_text\""), "{j}");
        assert!(j.contains("a\\\"b"), "{j}");
    }
}

//! Agent semantic API facade for Crabby Terminal.
//!
//! Suite pattern (see `docs/AGENT_API_TTEV.md`): default read-only,
//! an honest [`AgentTerminal::actions`] catalog (unavailable verbs are
//! listed as unavailable, never faked), confirmation gates on every
//! destructive/executing verb, and an audit ring recording every
//! facade attempt — denied ones included — without sensitive content
//! (commands are audited as argc + byte length + hash, never argv).
//!
//! Terminal is the highest-risk surface in the suite, so:
//! - Reading session output is default-off (`can_read_output`): a
//!   scrollback routinely contains secrets the user printed.
//! - Executing is default-off (`can_execute`), always requires
//!   confirmation, runs argv directly with **no shell** (shell
//!   interpreters are refused as argv[0]), confines the working
//!   directory to explicitly granted roots, clears the environment
//!   except `PATH`, caps captured output, and enforces a timeout.
//!   This is injection-avoidance, **not a sandbox**: a granted
//!   program can still do anything the user can. Grant accordingly.
//! - There is deliberately no "type into session" verb: writing to a
//!   PTY is shell execution with none of the above gates, so the
//!   catalog lists it as unavailable.
//!
//! Confirmation is caller-asserted (`confirmed: bool`). That is a
//! placeholder for a host-issued confirmation token; before any MCP
//! or other external transport exposes this facade, the host must
//! mint/verify confirmation itself, or a compromised caller can
//! simply pass `true`.

use crate::profiles::{resolve_current, ProfileKind};
use crate::session::TabSession;
use crate::tabs::TabSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const MAX_OUTPUT_LINES: usize = 200;
pub const MAX_OUTPUT_CHARS: usize = 16_384;
pub const MAX_CAPTURE_BYTES: usize = 64 * 1024;
pub const MAX_TIMEOUT_SECS: u64 = 30;
const AUDIT_CAP: usize = 256;

/// Shell interpreters refused as argv[0] for `run_command`: allowing
/// them would silently reintroduce shell-string execution.
const SHELL_PROGRAMS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentError {
    PermissionDenied(&'static str),
    ConfirmationRequired(&'static str),
    Unavailable(&'static str),
    NotFound(&'static str),
    Invalid(String),
    Io(String),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::PermissionDenied(what) => write!(f, "permission denied: {what}"),
            AgentError::ConfirmationRequired(what) => {
                write!(f, "confirmation required: {what}")
            }
            AgentError::Unavailable(what) => write!(f, "unavailable: {what}"),
            AgentError::NotFound(what) => write!(f, "not found: {what}"),
            AgentError::Invalid(m) | AgentError::Io(m) => write!(f, "{m}"),
        }
    }
}
impl std::error::Error for AgentError {}

pub type AgentResult<T> = Result<T, AgentError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Read,
    SensitiveRead,
    Control,
    Destructive,
    Execute,
}

#[derive(Clone, Copy, Debug)]
pub struct AgentAction {
    pub name: &'static str,
    pub description: &'static str,
    pub risk: Risk,
    pub available: bool,
    pub requires_permission: Option<&'static str>,
    pub requires_confirmation: bool,
}

/// Permissions: metadata read is the only default-on capability.
/// Fields are private; the host grants explicitly via builders.
#[derive(Clone, Debug)]
pub struct AgentPermissions {
    can_read_metadata: bool,
    can_read_output: bool,
    can_execute: bool,
    can_kill_session: bool,
    granted_roots: Vec<PathBuf>,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read_metadata: true,
            can_read_output: false,
            can_execute: false,
            can_kill_session: false,
            granted_roots: Vec::new(),
        }
    }
}

impl AgentPermissions {
    pub fn read_only() -> Self {
        Self::default()
    }
    pub fn grant_read_output(mut self) -> Self {
        self.can_read_output = true;
        self
    }
    /// Execution also needs at least one granted root (see
    /// [`Self::grant_root`]); without one every run is denied.
    pub fn grant_execute(mut self) -> Self {
        self.can_execute = true;
        self
    }
    pub fn grant_kill_session(mut self) -> Self {
        self.can_kill_session = true;
        self
    }
    /// Confine `run_command` working directories to this root
    /// (canonicalised; a nonexistent root grants nothing).
    pub fn grant_root(mut self, root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        if let Ok(canon) = std::fs::canonicalize(&root) {
            self.granted_roots.push(canon);
        }
        self
    }
    pub fn can_read_output(&self) -> bool {
        self.can_read_output
    }
    pub fn can_execute(&self) -> bool {
        self.can_execute
    }
    pub fn can_kill_session(&self) -> bool {
        self.can_kill_session
    }
    pub fn granted_roots(&self) -> &[PathBuf] {
        &self.granted_roots
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub seq: u64,
    pub action: &'static str,
    pub outcome: &'static str, // "ok" | "denied" | "error"
    /// Non-sensitive detail only (counts, hashes, indices).
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub index: usize,
    pub title: String,
    pub profile: &'static str,
    pub cwd: PathBuf,
    pub exited: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileInfo {
    pub kind: &'static str,
    pub installed: bool,
    /// Resolved program path when installed (metadata, not a secret).
    pub program: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub timed_out: bool,
    pub duration_ms: u64,
}

pub struct AgentTerminal {
    perms: AgentPermissions,
    audit: Vec<AuditEntry>,
    seq: u64,
}

impl Default for AgentTerminal {
    fn default() -> Self {
        Self::new(AgentPermissions::default())
    }
}

impl AgentTerminal {
    pub fn new(perms: AgentPermissions) -> Self {
        Self {
            perms,
            audit: Vec::new(),
            seq: 0,
        }
    }

    pub fn permissions(&self) -> &AgentPermissions {
        &self.perms
    }

    pub fn audit_log(&self) -> &[AuditEntry] {
        &self.audit
    }

    fn record(&mut self, action: &'static str, outcome: &'static str, detail: String) {
        self.seq += 1;
        if self.audit.len() >= AUDIT_CAP {
            self.audit.remove(0);
        }
        self.audit.push(AuditEntry {
            seq: self.seq,
            action,
            outcome,
            detail,
        });
    }

    pub fn actions(&self) -> Vec<AgentAction> {
        use Risk::*;
        vec![
            AgentAction { name: "terminal.list_sessions", description: "List tabs/sessions (title, profile, cwd, exited)", risk: Read, available: true, requires_permission: Some("can_read_metadata"), requires_confirmation: false },
            AgentAction { name: "terminal.list_profiles", description: "List shell profiles and whether each is installed", risk: Read, available: true, requires_permission: Some("can_read_metadata"), requires_confirmation: false },
            AgentAction { name: "terminal.read_output", description: "Read recent session output (capped; may contain secrets, no redaction is performed)", risk: SensitiveRead, available: true, requires_permission: Some("can_read_output"), requires_confirmation: false },
            AgentAction { name: "terminal.run_command", description: "Run one argv command without a shell, cwd confined to granted roots, output capped, timeout enforced", risk: Execute, available: true, requires_permission: Some("can_execute"), requires_confirmation: true },
            AgentAction { name: "terminal.kill_session", description: "Close a session tab (SIGHUP/terminate its shell)", risk: Destructive, available: true, requires_permission: Some("can_kill_session"), requires_confirmation: true },
            AgentAction { name: "terminal.send_input", description: "Type into a live session — not exposed: PTY input is ungated shell execution", risk: Execute, available: false, requires_permission: None, requires_confirmation: true },
            AgentAction { name: "terminal.open_session", description: "Open a new shell tab — not exposed to agents", risk: Execute, available: false, requires_permission: None, requires_confirmation: true },
        ]
    }

    fn require_metadata(&mut self, action: &'static str) -> AgentResult<()> {
        if self.perms.can_read_metadata {
            Ok(())
        } else {
            self.record(action, "denied", "can_read_metadata not granted".into());
            Err(AgentError::PermissionDenied("can_read_metadata"))
        }
    }

    pub fn list_sessions(&mut self, tabs: &TabSet<TabSession>) -> AgentResult<Vec<SessionInfo>> {
        self.require_metadata("terminal.list_sessions")?;
        let active = tabs.active_index();
        let out: Vec<SessionInfo> = tabs
            .iter()
            .enumerate()
            .map(|(index, s)| SessionInfo {
                index,
                title: s.title(),
                profile: s.kind.label(),
                cwd: s.cwd.clone(),
                exited: s.exited,
                active: index == active,
            })
            .collect();
        self.record(
            "terminal.list_sessions",
            "ok",
            format!("sessions={}", out.len()),
        );
        Ok(out)
    }

    pub fn list_profiles(&mut self) -> AgentResult<Vec<ProfileInfo>> {
        self.require_metadata("terminal.list_profiles")?;
        let out: Vec<ProfileInfo> = ProfileKind::all()
            .into_iter()
            .map(|kind| {
                let resolved = resolve_current(kind);
                ProfileInfo {
                    kind: kind.label(),
                    installed: resolved.is_some(),
                    program: resolved.map(|r| r.program),
                }
            })
            .collect();
        self.record(
            "terminal.list_profiles",
            "ok",
            format!("profiles={}", out.len()),
        );
        Ok(out)
    }

    /// Recent output lines (scrollback tail + visible grid), capped
    /// at [`MAX_OUTPUT_LINES`] lines / [`MAX_OUTPUT_CHARS`] chars.
    /// No secret redaction is performed — that is why this is
    /// default-off; treat the result as sensitive.
    pub fn read_output(
        &mut self,
        tabs: &TabSet<TabSession>,
        index: usize,
        max_lines: usize,
    ) -> AgentResult<Vec<String>> {
        const ACTION: &str = "terminal.read_output";
        if !self.perms.can_read_output {
            self.record(ACTION, "denied", "can_read_output not granted".into());
            return Err(AgentError::PermissionDenied("can_read_output"));
        }
        let Some(session) = tabs.iter().nth(index) else {
            self.record(ACTION, "error", format!("index={index} not found"));
            return Err(AgentError::NotFound("session index"));
        };
        let want = max_lines.clamp(1, MAX_OUTPUT_LINES);
        let total = session.scrollback_len() + session.rows();
        let start = total.saturating_sub(want);
        let mut lines = Vec::new();
        let mut chars = 0usize;
        for row in start..total {
            // visible_line(offset, i) indexes absolute line
            // total-(rows+offset)+i, so offset=scrollback_len makes
            // `i` the absolute line number across scrollback+grid.
            let Some(cells) = session.visible_line(session.scrollback_len(), row) else {
                continue;
            };
            let line: String = cells.iter().map(|c| c.ch).collect();
            let line = line.trim_end().to_string();
            chars += line.chars().count();
            if chars > MAX_OUTPUT_CHARS {
                break;
            }
            lines.push(line);
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        self.record(
            ACTION,
            "ok",
            format!("index={index} lines={} chars={chars}", lines.len()),
        );
        Ok(lines)
    }

    /// Run `argv` directly (no shell). Highest gate in the suite:
    /// `can_execute` + confirmation + granted-root cwd + shell
    /// denylist + timeout + capped capture. Audit records argc,
    /// total argv bytes and an FNV-1a hash — never the argv itself,
    /// which may carry tokens/passwords.
    pub fn run_command(
        &mut self,
        argv: &[String],
        cwd: &Path,
        timeout_secs: u64,
        confirmed: bool,
    ) -> AgentResult<CommandOutput> {
        const ACTION: &str = "terminal.run_command";
        let argv_bytes: usize = argv.iter().map(|a| a.len()).sum();
        let detail = format!(
            "argc={} argv_bytes={argv_bytes} argv_hash={:016x}",
            argv.len(),
            fnv1a(argv)
        );
        let deny = |this: &mut Self, e: AgentError| {
            this.record(ACTION, "denied", detail.clone());
            e
        };
        if !self.perms.can_execute {
            return Err(deny(self, AgentError::PermissionDenied("can_execute")));
        }
        if !confirmed {
            return Err(deny(
                self,
                AgentError::ConfirmationRequired("terminal.run_command"),
            ));
        }
        if argv.is_empty() || argv[0].is_empty() || argv.iter().any(|a| a.contains('\0')) {
            return Err(deny(
                self,
                AgentError::Invalid("argv must be non-empty without NUL bytes".into()),
            ));
        }
        let program_base = Path::new(&argv[0])
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if SHELL_PROGRAMS.contains(&program_base.as_str()) {
            return Err(deny(
                self,
                AgentError::Invalid(format!(
                    "shell interpreter {program_base} refused: run_command is argv-only, no shell"
                )),
            ));
        }
        if self.perms.granted_roots.is_empty() {
            return Err(deny(
                self,
                AgentError::PermissionDenied("no granted roots for cwd confinement"),
            ));
        }
        let canon_cwd = match std::fs::canonicalize(cwd) {
            Ok(c) if c.is_dir() => c,
            _ => {
                return Err(deny(
                    self,
                    AgentError::Invalid("cwd does not exist or is not a directory".into()),
                ))
            }
        };
        if !self
            .perms
            .granted_roots
            .iter()
            .any(|root| canon_cwd.starts_with(root))
        {
            return Err(deny(
                self,
                AgentError::PermissionDenied("cwd outside granted roots"),
            ));
        }

        let timeout = Duration::from_secs(timeout_secs.clamp(1, MAX_TIMEOUT_SECS));
        let started = Instant::now();
        let mut cmd = std::process::Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .current_dir(&canon_cwd)
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if let Some(path) = std::env::var_os("PATH") {
            cmd.env("PATH", path);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.record(ACTION, "error", detail);
                return Err(AgentError::Io(format!("spawn failed: {e}")));
            }
        };
        let out_thread = child
            .stdout
            .take()
            .map(|s| std::thread::spawn(move || read_capped(s)));
        let err_thread = child
            .stderr
            .take()
            .map(|s| std::thread::spawn(move || read_capped(s)));
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if started.elapsed() >= timeout {
                        timed_out = true;
                        let _ = child.kill();
                        break child.wait().ok();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break None,
            }
        };
        let (stdout, out_trunc) = out_thread.and_then(|t| t.join().ok()).unwrap_or_default();
        let (stderr, err_trunc) = err_thread.and_then(|t| t.join().ok()).unwrap_or_default();
        let output = CommandOutput {
            exit_code: status.and_then(|s| s.code()),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            truncated: out_trunc || err_trunc,
            timed_out,
            duration_ms: started.elapsed().as_millis() as u64,
        };
        self.record(
            ACTION,
            "ok",
            format!(
                "{detail} exit={:?} timed_out={timed_out} stdout_bytes={} stderr_bytes={}",
                output.exit_code,
                output.stdout.len(),
                output.stderr.len()
            ),
        );
        Ok(output)
    }

    /// Close a session tab; dropping it SIGHUPs/terminates the shell.
    pub fn kill_session(
        &mut self,
        tabs: &mut TabSet<TabSession>,
        index: usize,
        confirmed: bool,
    ) -> AgentResult<()> {
        const ACTION: &str = "terminal.kill_session";
        if !self.perms.can_kill_session {
            self.record(ACTION, "denied", format!("index={index}"));
            return Err(AgentError::PermissionDenied("can_kill_session"));
        }
        if !confirmed {
            self.record(ACTION, "denied", format!("index={index} unconfirmed"));
            return Err(AgentError::ConfirmationRequired("terminal.kill_session"));
        }
        if index >= tabs.len() {
            self.record(ACTION, "error", format!("index={index} not found"));
            return Err(AgentError::NotFound("session index"));
        }
        let closed = tabs.close(index);
        self.record(ACTION, "ok", format!("index={index}"));
        drop(closed); // PtySession Drop ends the shell.
        Ok(())
    }
}

fn fnv1a(argv: &[String]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for arg in argv {
        for &b in arg.as_bytes().iter().chain(std::iter::once(&0u8)) {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// Read to EOF keeping only the first [`MAX_CAPTURE_BYTES`]; draining
/// past the cap prevents a chatty child deadlocking on a full pipe.
fn read_capped(mut stream: impl Read) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if kept.len() < MAX_CAPTURE_BYTES {
                    let take = (MAX_CAPTURE_BYTES - kept.len()).min(n);
                    kept.extend_from_slice(&buf[..take]);
                    truncated |= take < n;
                } else {
                    truncated = true;
                }
            }
        }
    }
    (kept, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs_with_dead_session() -> TabSet<TabSession> {
        let mut tabs = TabSet::new();
        // None profile: no PTY spawned, grid holds the hint text.
        tabs.push(TabSession::spawn(
            ProfileKind::Bash,
            None,
            Path::new("/tmp"),
            80,
            24,
        ));
        tabs
    }

    #[test]
    fn default_is_read_only_and_catalog_is_honest() {
        let mut agent = AgentTerminal::default();
        let actions = agent.actions();
        let send = actions
            .iter()
            .find(|a| a.name == "terminal.send_input")
            .unwrap();
        assert!(!send.available);
        let run = actions
            .iter()
            .find(|a| a.name == "terminal.run_command")
            .unwrap();
        assert!(run.available && run.requires_confirmation && run.risk == Risk::Execute);
        let tabs = tabs_with_dead_session();
        assert_eq!(agent.list_sessions(&tabs).unwrap().len(), 1);
        assert_eq!(
            agent.read_output(&tabs, 0, 10),
            Err(AgentError::PermissionDenied("can_read_output"))
        );
        assert!(matches!(
            agent.run_command(&["echo".into()], Path::new("/tmp"), 5, true),
            Err(AgentError::PermissionDenied("can_execute"))
        ));
        // Denied attempts are audited too.
        assert_eq!(agent.audit_log().len(), 3);
        assert_eq!(agent.audit_log()[1].outcome, "denied");
    }

    #[test]
    fn read_output_granted_returns_capped_lines() {
        let mut agent = AgentTerminal::new(AgentPermissions::default().grant_read_output());
        let tabs = tabs_with_dead_session();
        let lines = agent.read_output(&tabs, 0, 10_000).unwrap();
        assert!(lines.len() <= MAX_OUTPUT_LINES);
        assert!(lines
            .iter()
            .any(|l| l.contains("Bash") || l.contains("bash")));
        assert_eq!(
            agent.read_output(&tabs, 9, 10),
            Err(AgentError::NotFound("session index"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_command_gates_and_audit_hides_argv() {
        let root = std::env::temp_dir();
        let mut agent = AgentTerminal::new(
            AgentPermissions::default()
                .grant_execute()
                .grant_root(root.clone()),
        );
        // Unconfirmed.
        assert!(matches!(
            agent.run_command(&["echo".into(), "hi".into()], &root, 5, false),
            Err(AgentError::ConfirmationRequired(_))
        ));
        // Shell refused even when confirmed.
        assert!(matches!(
            agent.run_command(
                &["bash".into(), "-c".into(), "echo hi".into()],
                &root,
                5,
                true
            ),
            Err(AgentError::Invalid(_))
        ));
        // Cwd outside granted roots.
        assert!(matches!(
            agent.run_command(&["echo".into()], Path::new("/"), 5, true),
            Err(AgentError::PermissionDenied(_))
        ));
        // Happy path; secret-looking argv must not reach the audit log.
        let out = agent
            .run_command(&["echo".into(), "secret-token-123".into()], &root, 5, true)
            .unwrap();
        assert_eq!(out.exit_code, Some(0));
        assert!(out.stdout.contains("secret-token-123"));
        for entry in agent.audit_log() {
            assert!(!entry.detail.contains("secret-token-123"), "{entry:?}");
        }
        let last = agent.audit_log().last().unwrap();
        assert!(last.detail.contains("argv_hash="));
    }

    #[cfg(unix)]
    #[test]
    fn run_command_times_out() {
        let root = std::env::temp_dir();
        let mut agent = AgentTerminal::new(
            AgentPermissions::default()
                .grant_execute()
                .grant_root(root.clone()),
        );
        let out = agent
            .run_command(&["sleep".into(), "30".into()], &root, 1, true)
            .unwrap();
        assert!(out.timed_out);
    }

    #[test]
    fn kill_session_needs_permission_and_confirmation() {
        let mut tabs = tabs_with_dead_session();
        let mut agent = AgentTerminal::default();
        assert!(matches!(
            agent.kill_session(&mut tabs, 0, true),
            Err(AgentError::PermissionDenied("can_kill_session"))
        ));
        let mut agent = AgentTerminal::new(AgentPermissions::default().grant_kill_session());
        assert!(matches!(
            agent.kill_session(&mut tabs, 0, false),
            Err(AgentError::ConfirmationRequired(_))
        ));
        agent.kill_session(&mut tabs, 0, true).unwrap();
        assert!(tabs.is_empty());
    }
}

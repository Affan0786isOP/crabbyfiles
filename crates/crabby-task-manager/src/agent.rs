//! Agent semantic API facade for Crabby Task Manager.
//!
//! Suite pattern (see `docs/AGENT_API_TTEV.md`): default read-only,
//! honest [`AgentTaskManager::actions`] catalog, confirmation gates
//! on destructive verbs, audit ring for every attempt (denied
//! included) with no sensitive content — notably, command lines are
//! never audited and are only returned under `can_read_cmdline`
//! (argv routinely carries tokens, paths and usernames).
//!
//! Kill is, with terminal execution, the highest-risk verb in the
//! suite: `can_kill` is default-off, confirmation is always
//! required, the target must exist in a caller-supplied fresh
//! snapshot (no blind pid kills), and a protected set is refused
//! outright: pid 0/1, this process, its ancestors in the snapshot,
//! kernel threads, and named system processes. The underlying
//! [`crate::kill_guard`] still runs inside [`crate::kill_process`]
//! as a second line of defence. Residual risk: pid reuse between
//! snapshot and signal (TOCTOU) — hosts should snapshot immediately
//! before confirming.
//!
//! Confirmation is caller-asserted (`confirmed: bool`), a placeholder
//! for a host-issued token; before any MCP/external transport, the
//! host must mint/verify confirmation itself.

use crate::{kill_process, KillSignal, ProcRow, SystemSnapshot};

pub const MAX_LIST: usize = 1000;
const AUDIT_CAP: usize = 256;

/// Named system processes an agent may never end, whatever the
/// permissions say. Compared case-insensitively against the process
/// name (and its `.exe`-stripped form).
const PROTECTED_NAMES: &[&str] = &[
    "init",
    "systemd",
    "launchd",
    "kthreadd",
    "kernel_task",
    "system",
    "registry",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "dwm",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentError {
    PermissionDenied(&'static str),
    ConfirmationRequired(&'static str),
    Unavailable(&'static str),
    NotFound(&'static str),
    Protected(String),
    Invalid(String),
    Io(String),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::PermissionDenied(w) => write!(f, "permission denied: {w}"),
            AgentError::ConfirmationRequired(w) => write!(f, "confirmation required: {w}"),
            AgentError::Unavailable(w) => write!(f, "unavailable: {w}"),
            AgentError::NotFound(w) => write!(f, "not found: {w}"),
            AgentError::Protected(m) | AgentError::Invalid(m) | AgentError::Io(m) => {
                write!(f, "{m}")
            }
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

/// Private fields, explicit grants; only metadata read defaults on.
#[derive(Clone, Debug)]
pub struct AgentPermissions {
    can_read_metadata: bool,
    can_read_cmdline: bool,
    can_kill: bool,
    can_change_priority: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read_metadata: true,
            can_read_cmdline: false,
            can_kill: false,
            can_change_priority: false,
        }
    }
}

impl AgentPermissions {
    pub fn read_only() -> Self {
        Self::default()
    }
    pub fn grant_read_cmdline(mut self) -> Self {
        self.can_read_cmdline = true;
        self
    }
    pub fn grant_kill(mut self) -> Self {
        self.can_kill = true;
        self
    }
    pub fn grant_change_priority(mut self) -> Self {
        self.can_change_priority = true;
        self
    }
    pub fn can_read_cmdline(&self) -> bool {
        self.can_read_cmdline
    }
    pub fn can_kill(&self) -> bool {
        self.can_kill
    }
    pub fn can_change_priority(&self) -> bool {
        self.can_change_priority
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    pub seq: u64,
    pub action: &'static str,
    pub outcome: &'static str,
    /// Pid/signal/counts only — never names' command lines.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessSummary {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub user: String,
    pub state: &'static str,
    pub cpu_pct: f32,
    pub cpu_time_secs: f64,
    pub rss_kb: u64,
    pub threads: u32,
    /// `None` unless `can_read_cmdline` was granted.
    pub cmdline: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SystemSummary {
    pub process_count: usize,
    pub running_count: usize,
    pub thread_count: u64,
    pub mem_total_kb: u64,
    pub mem_used_pct: f32,
    pub swap_used_pct: f32,
    pub load: (f32, f32, f32),
    pub uptime_secs: u64,
    pub cores: usize,
}

pub struct AgentTaskManager {
    perms: AgentPermissions,
    audit: Vec<AuditEntry>,
    seq: u64,
}

impl Default for AgentTaskManager {
    fn default() -> Self {
        Self::new(AgentPermissions::default())
    }
}

impl AgentTaskManager {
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
            AgentAction { name: "task.list_processes", description: "List processes (pid, name, cpu, memory, state); cmdline only with can_read_cmdline", risk: Read, available: true, requires_permission: Some("can_read_metadata"), requires_confirmation: false },
            AgentAction { name: "task.process_details", description: "Details for one pid from a fresh snapshot", risk: Read, available: true, requires_permission: Some("can_read_metadata"), requires_confirmation: false },
            AgentAction { name: "task.system_summary", description: "CPU/memory/load/uptime summary", risk: Read, available: true, requires_permission: Some("can_read_metadata"), requires_confirmation: false },
            AgentAction { name: "task.kill_process", description: "SIGTERM/SIGKILL a process; protected system/self/ancestor processes always refused", risk: Destructive, available: true, requires_permission: Some("can_kill"), requires_confirmation: true },
            AgentAction { name: "task.set_priority", description: "Renice a process (-20..=19) via renice(1) argv; unavailable on Windows", risk: Control, available: cfg!(not(windows)), requires_permission: Some("can_change_priority"), requires_confirmation: true },
            AgentAction { name: "task.start_process", description: "Launch a program — not exposed; that is terminal.run_command's gated surface", risk: Execute, available: false, requires_permission: None, requires_confirmation: true },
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

    fn summarise(&self, row: &ProcRow) -> ProcessSummary {
        let p = &row.proc;
        ProcessSummary {
            pid: p.pid,
            ppid: p.ppid,
            name: p.name.clone(),
            user: p.user.clone(),
            state: p.state_label(),
            cpu_pct: row.cpu_pct,
            cpu_time_secs: p.cpu_time_secs(),
            rss_kb: p.rss_kb,
            threads: p.threads,
            cmdline: self.perms.can_read_cmdline.then(|| p.cmdline.clone()),
        }
    }

    pub fn list_processes(
        &mut self,
        rows: &[ProcRow],
        limit: usize,
    ) -> AgentResult<Vec<ProcessSummary>> {
        self.require_metadata("task.list_processes")?;
        let out: Vec<_> = rows
            .iter()
            .take(limit.clamp(1, MAX_LIST))
            .map(|r| self.summarise(r))
            .collect();
        self.record(
            "task.list_processes",
            "ok",
            format!("returned={} total={}", out.len(), rows.len()),
        );
        Ok(out)
    }

    pub fn process_details(&mut self, rows: &[ProcRow], pid: u32) -> AgentResult<ProcessSummary> {
        self.require_metadata("task.process_details")?;
        match rows.iter().find(|r| r.proc.pid == pid) {
            Some(row) => {
                let out = self.summarise(row);
                self.record("task.process_details", "ok", format!("pid={pid}"));
                Ok(out)
            }
            None => {
                self.record("task.process_details", "error", format!("pid={pid}"));
                Err(AgentError::NotFound("pid in snapshot"))
            }
        }
    }

    pub fn system_summary(&mut self, snap: &SystemSnapshot) -> AgentResult<SystemSummary> {
        self.require_metadata("task.system_summary")?;
        let out = SystemSummary {
            process_count: snap.procs.len(),
            running_count: snap.running_count(),
            thread_count: snap.thread_count(),
            mem_total_kb: snap.mem.total_kb,
            mem_used_pct: snap.mem.used_pct(),
            swap_used_pct: snap.mem.swap_used_pct(),
            load: snap.load,
            uptime_secs: snap.uptime_secs,
            cores: snap.cores.len(),
        };
        self.record("task.system_summary", "ok", String::new());
        Ok(out)
    }

    /// Why `pid` may not be signalled/reniced by an agent, if it is
    /// protected. Checked against the same snapshot the caller used
    /// to pick the target.
    fn protected_reason(&self, rows: &[ProcRow], pid: u32) -> Option<String> {
        if pid <= 1 {
            return Some(format!("pid {pid} is a system process"));
        }
        let self_pid = std::process::id();
        if pid == self_pid {
            return Some("refusing to signal Crabby Task Manager itself".into());
        }
        // Ancestors of this process (host shell, supervisor, …):
        // killing them kills the session that asked.
        let mut cursor = self_pid;
        for _ in 0..64 {
            let Some(row) = rows.iter().find(|r| r.proc.pid == cursor) else {
                break;
            };
            let parent = row.proc.ppid;
            if parent == 0 || parent == cursor {
                break;
            }
            if parent == pid {
                return Some(format!("pid {pid} is an ancestor of this process"));
            }
            cursor = parent;
        }
        let row = rows.iter().find(|r| r.proc.pid == pid)?;
        let name = row.proc.name.to_ascii_lowercase();
        let bare = name.strip_suffix(".exe").unwrap_or(&name);
        if PROTECTED_NAMES.contains(&bare) {
            return Some(format!("{bare} is a protected system process"));
        }
        if row.proc.ppid == 0 || row.proc.cmdline.starts_with('[') {
            return Some(format!("pid {pid} is a kernel thread"));
        }
        None
    }

    pub fn kill_process(
        &mut self,
        rows: &[ProcRow],
        pid: u32,
        signal: KillSignal,
        confirmed: bool,
    ) -> AgentResult<String> {
        self.kill_inner(rows, pid, signal, confirmed, kill_process)
    }

    fn kill_inner(
        &mut self,
        rows: &[ProcRow],
        pid: u32,
        signal: KillSignal,
        confirmed: bool,
        executor: impl FnOnce(u32, KillSignal) -> Result<String, String>,
    ) -> AgentResult<String> {
        const ACTION: &str = "task.kill_process";
        let detail = format!("pid={pid} signal={}", signal.label());
        if !self.perms.can_kill {
            self.record(ACTION, "denied", detail);
            return Err(AgentError::PermissionDenied("can_kill"));
        }
        if !confirmed {
            self.record(ACTION, "denied", format!("{detail} unconfirmed"));
            return Err(AgentError::ConfirmationRequired("task.kill_process"));
        }
        if !rows.iter().any(|r| r.proc.pid == pid) {
            self.record(ACTION, "error", format!("{detail} not in snapshot"));
            return Err(AgentError::NotFound(
                "pid in snapshot (blind kills are refused; take a fresh snapshot)",
            ));
        }
        if let Some(reason) = self.protected_reason(rows, pid) {
            self.record(ACTION, "denied", format!("{detail} protected"));
            return Err(AgentError::Protected(reason));
        }
        match executor(pid, signal) {
            Ok(msg) => {
                self.record(ACTION, "ok", detail);
                Ok(msg)
            }
            Err(e) => {
                self.record(ACTION, "error", detail);
                Err(AgentError::Io(e))
            }
        }
    }

    /// Renice via `renice -n <nice> -p <pid>` (argv, no shell).
    /// Windows has no equivalent plumbing here, so it honestly
    /// reports unavailable instead of pretending.
    pub fn set_priority(
        &mut self,
        rows: &[ProcRow],
        pid: u32,
        nice: i32,
        confirmed: bool,
    ) -> AgentResult<String> {
        self.set_priority_inner(rows, pid, nice, confirmed, renice)
    }

    fn set_priority_inner(
        &mut self,
        rows: &[ProcRow],
        pid: u32,
        nice: i32,
        confirmed: bool,
        executor: impl FnOnce(u32, i32) -> Result<String, String>,
    ) -> AgentResult<String> {
        const ACTION: &str = "task.set_priority";
        let detail = format!("pid={pid} nice={nice}");
        if !self.perms.can_change_priority {
            self.record(ACTION, "denied", detail);
            return Err(AgentError::PermissionDenied("can_change_priority"));
        }
        if !confirmed {
            self.record(ACTION, "denied", format!("{detail} unconfirmed"));
            return Err(AgentError::ConfirmationRequired("task.set_priority"));
        }
        if !(-20..=19).contains(&nice) {
            self.record(ACTION, "denied", detail);
            return Err(AgentError::Invalid("nice must be in -20..=19".into()));
        }
        if !rows.iter().any(|r| r.proc.pid == pid) {
            self.record(ACTION, "error", format!("{detail} not in snapshot"));
            return Err(AgentError::NotFound("pid in snapshot"));
        }
        if let Some(reason) = self.protected_reason(rows, pid) {
            self.record(ACTION, "denied", format!("{detail} protected"));
            return Err(AgentError::Protected(reason));
        }
        match executor(pid, nice) {
            Ok(msg) => {
                self.record(ACTION, "ok", detail);
                Ok(msg)
            }
            Err(e) => {
                self.record(ACTION, "error", detail);
                Err(AgentError::Io(e))
            }
        }
    }
}

#[cfg(not(windows))]
fn renice(pid: u32, nice: i32) -> Result<String, String> {
    let out = std::process::Command::new("renice")
        .args(["-n", &nice.to_string(), "-p", &pid.to_string()])
        .output()
        .map_err(|e| format!("could not run renice for pid {pid}: {e}"))?;
    if out.status.success() {
        Ok(format!("Set pid {pid} nice to {nice}"))
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("Renice pid {pid} failed (permission?)")
        } else {
            format!("Renice pid {pid} failed: {err}")
        })
    }
}

#[cfg(windows)]
fn renice(_pid: u32, _nice: i32) -> Result<String, String> {
    Err("priority change is not available on Windows in this build".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProcInfo;

    fn row(pid: u32, ppid: u32, name: &str, cmdline: &str) -> ProcRow {
        ProcRow {
            proc: ProcInfo {
                pid,
                ppid,
                name: name.into(),
                cmdline: cmdline.into(),
                user: "user".into(),
                state: 'S',
                rss_kb: 1024,
                threads: 2,
                ..Default::default()
            },
            cpu_pct: 1.5,
        }
    }

    fn snapshot() -> Vec<ProcRow> {
        vec![
            row(1, 0, "systemd", "/sbin/init"),
            row(4242, 1, "sleep", "sleep 60 --token=hunter2"),
            row(2, 0, "kthreadd", "[kthreadd]"),
            row(
                std::process::id(),
                4242,
                "crabby-task-manager",
                "crabby-task-manager",
            ),
        ]
    }

    #[test]
    fn default_read_only_cmdline_hidden() {
        let mut agent = AgentTaskManager::default();
        let rows = snapshot();
        let list = agent.list_processes(&rows, 100).unwrap();
        assert_eq!(list.len(), 4);
        assert!(list.iter().all(|p| p.cmdline.is_none()));
        assert!(matches!(
            agent.kill_process(&rows, 4242, KillSignal::Term, true),
            Err(AgentError::PermissionDenied("can_kill"))
        ));
        let granted = AgentTaskManager::new(AgentPermissions::default().grant_read_cmdline());
        let mut granted = granted;
        assert!(granted.list_processes(&rows, 10).unwrap()[1]
            .cmdline
            .as_deref()
            .unwrap()
            .contains("sleep"));
        // Cmdline never lands in either audit log.
        for a in [&agent, &granted] {
            assert!(a.audit_log().iter().all(|e| !e.detail.contains("hunter2")));
        }
    }

    #[test]
    fn kill_gates_protected_and_blind() {
        let rows = snapshot();
        let mut agent = AgentTaskManager::new(AgentPermissions::default().grant_kill());
        let never =
            |_: u32, _: KillSignal| -> Result<String, String> { panic!("executor must not run") };
        assert!(matches!(
            agent.kill_inner(&rows, 4242, KillSignal::Term, false, never),
            Err(AgentError::ConfirmationRequired(_))
        ));
        for pid in [1, 2, std::process::id()] {
            assert!(
                matches!(
                    agent.kill_inner(&rows, pid, KillSignal::Kill, true, never),
                    Err(AgentError::Protected(_))
                ),
                "pid {pid}"
            );
        }
        // Ancestor of self (ppid of self is 4242 in the fixture)…
        // is protected, so use a separate fixture for the happy path.
        let rows2 = vec![row(4242, 1, "sleep", "sleep 60")];
        assert!(matches!(
            agent.kill_inner(&rows2, 9999, KillSignal::Term, true, never),
            Err(AgentError::NotFound(_))
        ));
        let msg = agent
            .kill_inner(&rows2, 4242, KillSignal::Term, true, |pid, sig| {
                Ok(format!("sent {} to {pid}", sig.label()))
            })
            .unwrap();
        assert!(msg.contains("SIGTERM"));
        assert_eq!(agent.audit_log().last().unwrap().outcome, "ok");
    }

    #[test]
    fn ancestor_is_protected() {
        let rows = snapshot(); // self's parent is 4242 here
        let mut agent = AgentTaskManager::new(AgentPermissions::default().grant_kill());
        assert!(matches!(
            agent.kill_inner(
                &rows,
                4242,
                KillSignal::Term,
                true,
                |_, _| Ok(String::new())
            ),
            Err(AgentError::Protected(_))
        ));
    }

    #[test]
    fn priority_gated_and_ranged() {
        let rows = vec![row(4242, 1, "sleep", "sleep 60")];
        let mut agent = AgentTaskManager::default();
        assert!(matches!(
            agent.set_priority_inner(&rows, 4242, 5, true, |_, _| Ok(String::new())),
            Err(AgentError::PermissionDenied("can_change_priority"))
        ));
        let mut agent = AgentTaskManager::new(AgentPermissions::default().grant_change_priority());
        assert!(matches!(
            agent.set_priority_inner(&rows, 4242, 99, true, |_, _| Ok(String::new())),
            Err(AgentError::Invalid(_))
        ));
        assert!(matches!(
            agent.set_priority_inner(&rows, 4242, 5, false, |_, _| Ok(String::new())),
            Err(AgentError::ConfirmationRequired(_))
        ));
        agent
            .set_priority_inner(&rows, 4242, 5, true, |pid, nice| {
                Ok(format!("{pid}:{nice}"))
            })
            .unwrap();
    }
}

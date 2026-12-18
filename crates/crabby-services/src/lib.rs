//! Crabby Services core: service discovery, parsing, guarded control
//! actions and a semantic agent API. Pure Rust, no new dependencies;
//! the only external programs ever invoked are the platform's own
//! service tools (`systemctl` / `service` on Linux), always with an
//! argument vector (never a shell) and a validated unit name.
//!
//! Backends:
//! - Linux systemd: real, via `systemctl list-units` / `list-unit-files`
//!   / `show` parsing and `systemctl start|stop|...` for control.
//! - Linux SysV init: fallback listing from `/etc/init.d` when systemd
//!   is unavailable; start/stop/restart via `service`, enable/disable
//!   honestly reported as unsupported here.
//! - Windows SCM: real enumeration/control via direct advapi32 FFI
//!   (`EnumServicesStatusExW`, `QueryServiceConfigW`, `StartServiceW`,
//!   `ControlService`, `ChangeServiceConfigW`; see `winmac` module).
//! - macOS launchd: real enumeration/control via `launchctl`
//!   (`list` / `print` / `kickstart` / `kill` / `enable` / `disable`).
//!   Both are cross-checked for windows-gnu / macos-arm64 and their
//!   parsers are fixture-tested, but neither has been run on real
//!   Windows/macOS hardware yet — OS errors surface verbatim.
//!
//! Control actions are never executed silently: callers go through
//! [`ConfirmationGate`] (GUI dialog) or the agent API's
//! `confirmed` flag, every attempt lands in an audit log, and
//! privilege failures are reported verbatim-ish ("needs administrator
//! privileges ...") rather than escalating behind the user's back.
//! This crate never runs `sudo`/`pkexec` itself.

use std::collections::HashMap;

pub mod bundle;
pub mod lifecycle;
pub mod unitfiles;
pub mod units;
pub use bundle::{
    export_csv, health, labels, load_prefs, parse_locale, save_prefs, Health, Labels, Locale, Prefs,
};
pub use unitfiles::{
    discover_offline, enumerate_unit_files, enumerate_unit_files_in_kinds, parse_unit_file,
    UnitFile,
};
pub use units::{
    analyse_graph, format_epoch_utc, format_timespan_us, instantiate_template, journal_tail_plan,
    next_elapse_utc, parse_journal_json, parse_on_calendar, parse_timespan_us, parse_unit_name,
    unescape_instance, user_unit_dirs, user_unit_dirs_from_env, validate_instance, CalendarSpec,
    GraphReport, InstantiatedUnit, JournalEntry, JournalTailPlan, UnitKind, UnitName, UnitScope,
};
mod winmac;
pub use winmac::{
    launchd_state, parse_launchctl_print, parse_sc_qc, sc_state_from_code, sc_state_name,
    startup_from_sc_start_type, LaunchdPrint, ScConfig,
};

// ---------- model ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Systemd,
    SysVInit,
    WindowsScm,
    Launchd,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Systemd => "systemd",
            Backend::SysVInit => "SysV init (/etc/init.d)",
            Backend::WindowsScm => "Windows Service Control Manager",
            Backend::Launchd => "macOS launchd",
        }
    }
    /// The backend this build would use on the current OS.
    pub fn native() -> Backend {
        #[cfg(target_os = "windows")]
        {
            Backend::WindowsScm
        }
        #[cfg(target_os = "macos")]
        {
            Backend::Launchd
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            Backend::Systemd
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Running,
    /// Active but the main process already exited (oneshot units).
    Exited,
    Stopped,
    Failed,
    /// Frozen in place (SIGSTOP / SCM paused): still loaded, not running.
    Paused,
    Starting,
    Stopping,
    Unknown,
}

impl ServiceState {
    pub fn label(self) -> &'static str {
        match self {
            ServiceState::Running => "Running",
            ServiceState::Exited => "Exited",
            ServiceState::Stopped => "Stopped",
            ServiceState::Failed => "Failed",
            ServiceState::Paused => "Paused",
            ServiceState::Starting => "Starting",
            ServiceState::Stopping => "Stopping",
            ServiceState::Unknown => "Unknown",
        }
    }
    pub fn is_running(self) -> bool {
        self == ServiceState::Running
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    Enabled,
    Disabled,
    /// No [Install] section; can only be started as a dependency.
    Static,
    Masked,
    /// Windows SCM start types.
    Automatic,
    Manual,
    Unknown,
}

impl Startup {
    pub fn label(self) -> &'static str {
        match self {
            Startup::Enabled => "Enabled",
            Startup::Disabled => "Disabled",
            Startup::Static => "Static",
            Startup::Masked => "Masked",
            Startup::Automatic => "Automatic",
            Startup::Manual => "Manual",
            Startup::Unknown => "Unknown",
        }
    }
    pub fn is_enabled(self) -> bool {
        matches!(self, Startup::Enabled | Startup::Automatic)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    /// Canonical id: systemd unit (`sshd.service`), init script name,
    /// SCM service name or launchd label.
    pub id: String,
    /// Human name: id without the `.service` suffix (or SCM display name).
    pub name: String,
    pub description: String,
    pub state: ServiceState,
    pub startup: Startup,
    /// Raw backend fields, kept for the detail pane / agent API.
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub main_pid: Option<u32>,
    pub backend: Backend,
}

impl Service {
    fn new(id: &str, backend: Backend) -> Self {
        Self {
            name: crate::units::parse_unit_name(id)
                .map(|n| n.stem)
                .unwrap_or_else(|_| id.to_string()),
            id: id.to_string(),
            description: String::new(),
            state: ServiceState::Unknown,
            startup: Startup::Unknown,
            load_state: String::new(),
            active_state: String::new(),
            sub_state: String::new(),
            main_pid: None,
            backend,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServiceDetail {
    pub id: String,
    pub description: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub unit_file_state: String,
    pub main_pid: Option<u32>,
    pub exec_start: String,
    pub fragment_path: String,
    pub user: String,
    pub result: String,
    pub n_restarts: Option<u64>,
    pub memory_current: Option<u64>,
    pub tasks_current: Option<u64>,
    pub active_since: String,
    pub requires: Vec<String>,
    pub wants: Vec<String>,
    pub after: Vec<String>,
    pub before: Vec<String>,
    pub conflicts: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub total: usize,
    pub running: usize,
    pub stopped: usize,
    pub failed: usize,
    pub paused: usize,
    pub enabled: usize,
}

pub fn counts(services: &[Service]) -> Counts {
    let mut c = Counts {
        total: services.len(),
        ..Counts::default()
    };
    for s in services {
        match s.state {
            ServiceState::Running | ServiceState::Starting => c.running += 1,
            ServiceState::Failed => c.failed += 1,
            ServiceState::Paused => c.paused += 1,
            ServiceState::Stopped | ServiceState::Exited => c.stopped += 1,
            _ => {}
        }
        if s.startup.is_enabled() {
            c.enabled += 1;
        }
    }
    c
}

// ---------- systemd parsing ----------

fn systemd_state(active: &str, sub: &str) -> ServiceState {
    match (active, sub) {
        ("failed", _) | (_, "failed") => ServiceState::Failed,
        ("activating", _) => ServiceState::Starting,
        ("deactivating", _) => ServiceState::Stopping,
        ("active", "running") => ServiceState::Running,
        ("active", "exited") => ServiceState::Exited,
        ("active", _) => ServiceState::Running,
        ("inactive", _) => ServiceState::Stopped,
        _ => ServiceState::Unknown,
    }
}

/// Parse `systemctl list-units --type=service --all --no-legend` output.
/// Columns: UNIT LOAD ACTIVE SUB DESCRIPTION... Failed units are
/// prefixed with a bullet glyph, which is stripped.
pub fn parse_systemctl_list_units(text: &str) -> Vec<Service> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('●').trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line
            .splitn(5, char::is_whitespace)
            .filter(|p| !p.is_empty());
        // splitn on whitespace yields empty fields for column padding;
        // tokenise properly instead, keeping the description intact.
        let mut fields: Vec<&str> = Vec::with_capacity(5);
        let mut rest = line;
        for _ in 0..4 {
            rest = rest.trim_start();
            match rest.find(char::is_whitespace) {
                Some(i) => {
                    fields.push(&rest[..i]);
                    rest = &rest[i..];
                }
                None => break,
            }
        }
        let _ = parts.next();
        if fields.len() < 4 || !fields[0].contains('.') {
            continue;
        }
        let mut svc = Service::new(fields[0], Backend::Systemd);
        svc.load_state = fields[1].to_string();
        svc.active_state = fields[2].to_string();
        svc.sub_state = fields[3].to_string();
        svc.state = systemd_state(fields[2], fields[3]);
        svc.description = rest.trim().to_string();
        out.push(svc);
    }
    out
}

fn parse_startup(word: &str) -> Startup {
    match word {
        "enabled" | "enabled-runtime" | "linked" | "linked-runtime" | "alias" => Startup::Enabled,
        "disabled" => Startup::Disabled,
        "static" | "indirect" | "generated" | "transient" => Startup::Static,
        "masked" | "masked-runtime" => Startup::Masked,
        _ => Startup::Unknown,
    }
}

/// Parse `systemctl list-unit-files --type=service --no-legend` output.
/// Columns: UNIT FILE STATE [PRESET]. Returns unit -> startup.
pub fn parse_unit_files(text: &str) -> HashMap<String, Startup> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if let (Some(unit), Some(state)) = (it.next(), it.next()) {
            if unit.contains('.') {
                map.insert(unit.to_string(), parse_startup(state));
            }
        }
    }
    map
}

/// Fill in startup states from a unit-files map. Units that only exist
/// as files (never loaded) are appended as stopped services, so a
/// disabled service is still listed and can be enabled/started.
pub fn merge_unit_files(services: &mut Vec<Service>, files: &HashMap<String, Startup>) {
    for svc in services.iter_mut() {
        if let Some(startup) = files.get(&svc.id) {
            svc.startup = *startup;
        }
    }
    let known: std::collections::HashSet<String> = services.iter().map(|s| s.id.clone()).collect();
    for (unit, startup) in files {
        if !known.contains(unit) && unit.ends_with(".service") && !unit.contains('@') {
            let mut svc = Service::new(unit, Backend::Systemd);
            svc.state = ServiceState::Stopped;
            svc.startup = *startup;
            svc.load_state = "not-loaded".into();
            svc.active_state = "inactive".into();
            svc.sub_state = "dead".into();
            services.push(svc);
        }
    }
}

/// Parse `systemctl show <unit>` key=value output.
pub fn parse_systemctl_show(text: &str) -> ServiceDetail {
    let mut d = ServiceDetail::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key {
            "Id" => d.id = value.into(),
            "Description" => d.description = value.into(),
            "LoadState" => d.load_state = value.into(),
            "ActiveState" => d.active_state = value.into(),
            "SubState" => d.sub_state = value.into(),
            "UnitFileState" => d.unit_file_state = value.into(),
            "MainPID" => d.main_pid = value.parse().ok().filter(|p| *p != 0),
            "FragmentPath" => d.fragment_path = value.into(),
            "User" => d.user = value.into(),
            "Result" => d.result = value.into(),
            "NRestarts" => d.n_restarts = value.parse().ok(),
            "MemoryCurrent" => d.memory_current = value.parse().ok(),
            "TasksCurrent" => d.tasks_current = value.parse().ok(),
            "ActiveEnterTimestamp" => d.active_since = value.into(),
            "ExecStart" => d.exec_start = parse_exec_start(value),
            "Requires" => {
                d.requires = value
                    .split_whitespace()
                    .filter(|s| s.len() <= 255)
                    .take(256)
                    .map(str::to_string)
                    .collect()
            }
            "Wants" => {
                d.wants = value
                    .split_whitespace()
                    .filter(|s| s.len() <= 255)
                    .take(256)
                    .map(str::to_string)
                    .collect()
            }
            "After" => {
                d.after = value
                    .split_whitespace()
                    .filter(|s| s.len() <= 255)
                    .take(256)
                    .map(str::to_string)
                    .collect()
            }
            "Before" => {
                d.before = value
                    .split_whitespace()
                    .filter(|s| s.len() <= 255)
                    .take(256)
                    .map(str::to_string)
                    .collect()
            }
            "Conflicts" => {
                d.conflicts = value
                    .split_whitespace()
                    .filter(|s| s.len() <= 255)
                    .take(256)
                    .map(str::to_string)
                    .collect()
            }
            _ => {}
        }
    }
    d
}

/// `ExecStart={ path=/usr/sbin/sshd ; argv[]=/usr/sbin/sshd -D ; ... }`
fn parse_exec_start(value: &str) -> String {
    if let Some(start) = value.find("argv[]=") {
        let rest = &value[start + "argv[]=".len()..];
        let end = rest.find(';').unwrap_or(rest.len());
        return unitfiles::redact_exec(rest[..end].trim());
    }
    if let Some(start) = value.find("path=") {
        let rest = &value[start + "path=".len()..];
        let end = rest.find(|c| c == ';' || c == ' ').unwrap_or(rest.len());
        return unitfiles::redact_exec(rest[..end].trim());
    }
    unitfiles::redact_exec(value)
}

// ---------- SysV init fallback ----------

/// Build services from `/etc/init.d` entry names. State is honestly
/// Unknown: probing every script with `status` is slow and several
/// scripts do not implement it.
pub fn services_from_initd(names: &[String]) -> Vec<Service> {
    names
        .iter()
        .filter(|n| {
            !n.starts_with('.')
                && !matches!(
                    n.as_str(),
                    "README" | "skeleton" | "rc" | "rcS" | "functions" | "halt" | "reboot"
                )
        })
        .map(|n| {
            let mut svc = Service::new(n, Backend::SysVInit);
            svc.description = "SysV init script".into();
            svc
        })
        .collect()
}

// ---------- Windows SCM / launchd text parsers (see winmac for execution) ----------

/// Parse `sc.exe query type= service state= all` blocks:
/// SERVICE_NAME / DISPLAY_NAME / STATE : 4  RUNNING ...
pub fn parse_sc_query(text: &str) -> Vec<Service> {
    let mut out: Vec<Service> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("SERVICE_NAME:") {
            out.push(Service::new(name.trim(), Backend::WindowsScm));
        } else if let Some(display) = line.strip_prefix("DISPLAY_NAME:") {
            if let Some(svc) = out.last_mut() {
                svc.name = display.trim().to_string();
                svc.description = display.trim().to_string();
            }
        } else if line.starts_with("STATE") {
            if let Some(svc) = out.last_mut() {
                svc.state = if line.contains("RUNNING") {
                    ServiceState::Running
                } else if line.contains("START_PENDING") {
                    ServiceState::Starting
                } else if line.contains("STOP_PENDING") {
                    ServiceState::Stopping
                } else if line.contains("STOPPED") {
                    ServiceState::Stopped
                } else {
                    ServiceState::Unknown
                };
                svc.active_state = line
                    .rsplit(char::is_whitespace)
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
            }
        }
    }
    out
}

/// Parse `launchctl list` output: `PID  Status  Label` (PID is `-`
/// when the job is not running). The header row is skipped.
pub fn parse_launchctl_list(text: &str) -> Vec<Service> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(pid), Some(_status), Some(label)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        if pid == "PID" {
            continue;
        }
        let mut svc = Service::new(label, Backend::Launchd);
        svc.main_pid = pid.parse().ok();
        svc.state = if svc.main_pid.is_some() {
            ServiceState::Running
        } else {
            ServiceState::Stopped
        };
        out.push(svc);
    }
    out
}

// ---------- search / filter / sort ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateFilter {
    All,
    Running,
    Stopped,
    Failed,
    Enabled,
    Disabled,
}

impl StateFilter {
    pub const ALL: [StateFilter; 6] = [
        StateFilter::All,
        StateFilter::Running,
        StateFilter::Stopped,
        StateFilter::Failed,
        StateFilter::Enabled,
        StateFilter::Disabled,
    ];
    pub fn label(self) -> &'static str {
        match self {
            StateFilter::All => "All",
            StateFilter::Running => "Running",
            StateFilter::Stopped => "Stopped",
            StateFilter::Failed => "Failed",
            StateFilter::Enabled => "Enabled",
            StateFilter::Disabled => "Disabled",
        }
    }
    pub fn matches(self, svc: &Service) -> bool {
        match self {
            StateFilter::All => true,
            StateFilter::Running => svc.state.is_running(),
            StateFilter::Stopped => {
                matches!(svc.state, ServiceState::Stopped | ServiceState::Exited)
            }
            StateFilter::Failed => svc.state == ServiceState::Failed,
            StateFilter::Enabled => svc.startup.is_enabled(),
            StateFilter::Disabled => {
                matches!(svc.startup, Startup::Disabled | Startup::Masked)
            }
        }
    }
}

pub fn filter_services<'a>(
    services: &'a [Service],
    query: &str,
    filter: StateFilter,
) -> Vec<&'a Service> {
    let q = query.trim().to_ascii_lowercase();
    services
        .iter()
        .filter(|s| filter.matches(s))
        .filter(|s| {
            q.is_empty()
                || s.id.to_ascii_lowercase().contains(&q)
                || s.name.to_ascii_lowercase().contains(&q)
                || s.description.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

/// Running first, then failed, then the rest; alphabetical inside.
pub fn sort_services(services: &mut [Service]) {
    fn rank(s: &Service) -> u8 {
        match s.state {
            ServiceState::Running | ServiceState::Starting => 0,
            ServiceState::Failed => 1,
            ServiceState::Paused => 2,
            ServiceState::Exited => 3,
            ServiceState::Stopped => 4,
            _ => 5,
        }
    }
    services.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.id.cmp(&b.id)));
}

// ---------- control actions ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
    Pause,
    Resume,
    Enable,
    Disable,
}

impl Action {
    pub const ALL: [Action; 7] = [
        Action::Start,
        Action::Stop,
        Action::Restart,
        Action::Pause,
        Action::Resume,
        Action::Enable,
        Action::Disable,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Action::Start => "Start",
            Action::Stop => "Stop",
            Action::Restart => "Restart",
            Action::Pause => "Pause",
            Action::Resume => "Resume",
            Action::Enable => "Enable",
            Action::Disable => "Disable",
        }
    }
    pub fn verb(self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Stop => "stop",
            Action::Restart => "restart",
            Action::Pause => "pause",
            Action::Resume => "resume",
            Action::Enable => "enable",
            Action::Disable => "disable",
        }
    }
    /// The action that undoes this one, for audit/undo notes.
    /// Restart has no true inverse; it is its own note.
    pub fn inverse(self) -> Option<Action> {
        match self {
            Action::Start => Some(Action::Stop),
            Action::Stop => Some(Action::Start),
            Action::Pause => Some(Action::Resume),
            Action::Resume => Some(Action::Pause),
            Action::Enable => Some(Action::Disable),
            Action::Disable => Some(Action::Enable),
            Action::Restart => None,
        }
    }
    pub fn undo_note(self, id: &str) -> String {
        match self.inverse() {
            Some(inv) => format!("Undo: {} {id}", inv.verb()),
            None => format!("No direct undo for restart; {id} keeps running with fresh state"),
        }
    }
    pub fn consequence(self, id: &str) -> String {
        match self {
            Action::Start => format!("{id} will start now. It will not be enabled at boot unless you also enable it."),
            Action::Stop => format!("{id} will stop now. Anything depending on it may fail until it is started again."),
            Action::Restart => format!("{id} will stop and start again. Active connections to it will drop."),
            Action::Pause => format!("{id} will be frozen in place (paused). It stays loaded but does no work until resumed."),
            Action::Resume => format!("{id} will resume from its paused state and continue where it left off."),
            Action::Enable => format!("{id} will start automatically at boot. It is not started right now."),
            Action::Disable => format!("{id} will no longer start at boot. A running instance keeps running until stopped."),
        }
    }
    /// Whether the action makes sense for this service right now,
    /// with the reason when it does not.
    pub fn availability(self, svc: &Service) -> Result<(), String> {
        match self {
            Action::Start if svc.state.is_running() => {
                Err(format!("{} is already running", svc.id))
            }
            Action::Start if svc.startup == Startup::Masked => {
                Err(format!("{} is masked; unmask it before starting", svc.id))
            }
            Action::Stop if matches!(svc.state, ServiceState::Stopped | ServiceState::Exited) => {
                Err(format!("{} is not running", svc.id))
            }
            Action::Pause if svc.state != ServiceState::Running => {
                Err(format!("{} is not running, so it cannot be paused", svc.id))
            }
            Action::Resume if svc.state != ServiceState::Paused => {
                Err(format!("{} is not paused", svc.id))
            }
            Action::Enable if svc.startup.is_enabled() => {
                Err(format!("{} is already enabled", svc.id))
            }
            Action::Enable if svc.startup == Startup::Static => Err(format!(
                "{} is static (no install section); it starts only as a dependency",
                svc.id
            )),
            Action::Enable if svc.startup == Startup::Masked => {
                Err(format!("{} is masked; unmask it before enabling", svc.id))
            }
            Action::Disable if svc.startup == Startup::Disabled => {
                Err(format!("{} is already disabled", svc.id))
            }
            Action::Disable if svc.startup == Startup::Static => {
                Err(format!("{} is static; there is nothing to disable", svc.id))
            }
            _ if svc.backend == Backend::SysVInit
                && matches!(
                    self,
                    Action::Enable | Action::Disable | Action::Pause | Action::Resume
                ) =>
            {
                Err(
                    "Enable/disable/pause/resume for SysV init scripts is not supported here"
                        .into(),
                )
            }
            _ => Ok(()),
        }
    }
    /// The exact command that would run, for confirmation dialogs and
    /// audit logs. Display only; execution uses an argument vector.
    pub fn command_preview(self, backend: Backend, id: &str) -> String {
        match backend {
            Backend::Systemd => match self {
                // No systemctl pause verb: freeze/thaw the unit's
                // processes with signals, which is what run_action does.
                Action::Pause => format!("systemctl kill --signal=SIGSTOP {id}"),
                Action::Resume => format!("systemctl kill --signal=SIGCONT {id}"),
                _ => format!("systemctl {} {id}", self.verb()),
            },
            Backend::SysVInit => format!("service {id} {}", self.verb()),
            Backend::WindowsScm => match self {
                Action::Enable => format!("sc.exe config {id} start= auto"),
                Action::Disable => format!("sc.exe config {id} start= disabled"),
                _ => format!("sc.exe {} {id}", self.verb()),
            },
            Backend::Launchd => match self {
                Action::Start | Action::Restart => {
                    format!("launchctl kickstart -k system/{id}")
                }
                Action::Stop => format!("launchctl kill SIGTERM system/{id}"),
                Action::Pause => format!("launchctl kill SIGSTOP system/{id}"),
                Action::Resume => format!("launchctl kill SIGCONT system/{id}"),
                Action::Enable => format!("launchctl enable system/{id}"),
                Action::Disable => format!("launchctl disable system/{id}"),
            },
        }
    }
}

/// Reject anything that could be read as a flag or a path. Unit names
/// allow letters, digits and `_.@:\-`; a leading `-` is refused so a
/// crafted id can never become a `systemctl` option.
pub fn validate_service_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 255 {
        return Err("service id is empty or too long".into());
    }
    if id.starts_with('-') || id.contains("..") || id.contains('/') {
        return Err(format!("refusing suspicious service id {id:?}"));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | ':' | '\\' | '-'))
    {
        return Err(format!("service id {id:?} contains unsupported characters"));
    }
    Ok(())
}

/// Map a failed control command to an honest, actionable message.
/// Privilege failures are named as such; nothing is retried with sudo.
pub fn describe_action_error(action: Action, id: &str, stderr: &str) -> String {
    let s = stderr.trim();
    let lower = s.to_ascii_lowercase();
    if lower.contains("interactive authentication required")
        || lower.contains("access denied")
        || lower.contains("permission denied")
        || lower.contains("authentication is required")
        || lower.contains("not authorized")
    {
        return format!(
            "Could not {} {id}: this needs administrator privileges. \
             Run Crabby Services as root, or approve the system authentication prompt if one appears. ({s})",
            action.verb()
        );
    }
    if lower.contains("not found") || lower.contains("no such") {
        return format!("Could not {} {id}: unit not found. ({s})", action.verb());
    }
    if lower.contains("masked") {
        return format!(
            "Could not {} {id}: the unit is masked. ({s})",
            action.verb()
        );
    }
    if s.is_empty() {
        format!(
            "Could not {} {id}: the service manager reported a failure with no detail",
            action.verb()
        )
    } else {
        format!("Could not {} {id}: {s}", action.verb())
    }
}

/// Execute a control action on the native backend. Linux/systemd and
/// SysV are real; Windows goes through the SCM FFI and macOS through
/// `launchctl` (both unverified on hardware yet, errors verbatim).
pub fn run_action(backend: Backend, action: Action, id: &str) -> Result<String, String> {
    validate_service_id(id)?;
    #[cfg(target_os = "linux")]
    {
        use std::process::Command;
        let (program, args): (&str, Vec<&str>) = match backend {
            Backend::Systemd => match action {
                Action::Pause => ("systemctl", vec!["kill", "--signal=SIGSTOP", id]),
                Action::Resume => ("systemctl", vec!["kill", "--signal=SIGCONT", id]),
                _ => ("systemctl", vec![action.verb(), id]),
            },
            Backend::SysVInit => ("service", vec![id, action.verb()]),
            other => {
                return Err(format!(
                    "{} control is not wired up in this build yet",
                    other.label()
                ))
            }
        };
        let output = Command::new(program)
            .args(&args)
            .output()
            .map_err(|e| format!("could not run {program}: {e}"))?;
        if output.status.success() {
            Ok(format!("{}: {} done", id, action.verb()))
        } else {
            Err(describe_action_error(
                action,
                id,
                &String::from_utf8_lossy(&output.stderr),
            ))
        }
    }
    #[cfg(windows)]
    {
        if backend != Backend::WindowsScm {
            return Err(format!(
                "{} control is not available on Windows; no change was made to {id}",
                backend.label()
            ));
        }
        winmac::run_action_scm(action, id)
    }
    #[cfg(target_os = "macos")]
    {
        if backend != Backend::Launchd {
            return Err(format!(
                "{} control is not available on macOS; no change was made to {id}",
                backend.label()
            ));
        }
        winmac::run_action_launchd(action, id)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = action;
        Err(format!(
            "{} control is not wired up on this platform; no change was made to {id}",
            backend.label()
        ))
    }
}

/// Clearly-labelled demo services for screenshots and layout QA.
/// These are NOT real system state: ids carry a `demo-` prefix, the
/// UI subtitle says demo data, and control actions on them are
/// refused by the GUI before the confirmation gate.
pub fn demo_services() -> Vec<Service> {
    let rows: [(&str, &str, ServiceState, Startup, Option<u32>); 10] = [
        (
            "demo-network",
            "Network Manager (demo)",
            ServiceState::Running,
            Startup::Enabled,
            Some(812),
        ),
        (
            "demo-ssh",
            "OpenSSH server (demo)",
            ServiceState::Running,
            Startup::Enabled,
            Some(1044),
        ),
        (
            "demo-database",
            "Database engine (demo)",
            ServiceState::Running,
            Startup::Enabled,
            Some(2210),
        ),
        (
            "demo-web",
            "Web server (demo)",
            ServiceState::Paused,
            Startup::Enabled,
            Some(3315),
        ),
        (
            "demo-backup",
            "Nightly backup (demo)",
            ServiceState::Stopped,
            Startup::Enabled,
            None,
        ),
        (
            "demo-print",
            "Print spooler (demo)",
            ServiceState::Stopped,
            Startup::Disabled,
            None,
        ),
        (
            "demo-update",
            "Update checker (demo)",
            ServiceState::Failed,
            Startup::Enabled,
            None,
        ),
        (
            "demo-bluetooth",
            "Bluetooth (demo)",
            ServiceState::Running,
            Startup::Enabled,
            Some(640),
        ),
        (
            "demo-firewall-sync",
            "Firewall sync (demo)",
            ServiceState::Exited,
            Startup::Static,
            None,
        ),
        (
            "demo-telemetry-off",
            "Telemetry agent (demo, masked)",
            ServiceState::Stopped,
            Startup::Masked,
            None,
        ),
    ];
    rows.iter()
        .map(|(name, desc, state, startup, pid)| {
            let mut svc = Service::new(&format!("{name}.service"), Backend::Systemd);
            svc.description = desc.to_string();
            svc.state = *state;
            svc.startup = *startup;
            svc.main_pid = *pid;
            svc.load_state = "loaded".into();
            svc.active_state = match state {
                ServiceState::Running | ServiceState::Paused | ServiceState::Exited => "active",
                ServiceState::Failed => "failed",
                _ => "inactive",
            }
            .into();
            svc.sub_state = state.label().to_ascii_lowercase();
            svc
        })
        .collect()
}

// ---------- confirmation gate + audit ----------

#[derive(Clone, Debug, PartialEq)]
pub struct PendingAction {
    pub action: Action,
    pub service_id: String,
    pub command: String,
    pub consequence: String,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub seq: u64,
    pub action: Action,
    pub service_id: String,
    pub command: String,
    pub outcome: String,
    pub ok: bool,
    pub undo_note: String,
}

/// Two-step gate shared by the GUI dialog and the agent API: the
/// first request only arms a [`PendingAction`]; execution requires an
/// explicit confirm of that exact pending action. Every executed or
/// refused attempt is audited with its undo note.
#[derive(Clone, Debug, Default)]
pub struct ConfirmationGate {
    pub pending: Option<PendingAction>,
    pub audit: Vec<AuditEntry>,
    next_seq: u64,
}

impl ConfirmationGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Arm an action. Returns the pending confirmation to show.
    pub fn request(&mut self, svc: &Service, action: Action) -> Result<PendingAction, String> {
        validate_service_id(&svc.id)?;
        action.availability(svc)?;
        let pending = PendingAction {
            action,
            service_id: svc.id.clone(),
            command: action.command_preview(svc.backend, &svc.id),
            consequence: action.consequence(&svc.id),
            undo_note: action.undo_note(&svc.id),
        };
        self.pending = Some(pending.clone());
        Ok(pending)
    }

    pub fn cancel(&mut self) -> Option<PendingAction> {
        self.pending.take()
    }

    /// Audit a control attempt that never executed (permission
    /// denied, or confirmation not given), so the trail covers
    /// refusals as well as executions.
    pub fn record_refusal(&mut self, action: Action, service_id: &str, outcome: &str) {
        self.next_seq += 1;
        self.audit.push(AuditEntry {
            seq: self.next_seq,
            action,
            service_id: service_id.to_string(),
            command: String::new(),
            outcome: outcome.to_string(),
            ok: false,
            undo_note: action.undo_note(service_id),
        });
    }

    /// Confirm and execute with the supplied runner (real:
    /// [`run_action`]; tests: a fake). Audits either way.
    pub fn confirm_with<F>(&mut self, runner: F) -> Result<String, String>
    where
        F: FnOnce(Action, &str) -> Result<String, String>,
    {
        let pending = self
            .pending
            .take()
            .ok_or_else(|| "no pending action to confirm".to_string())?;
        let result = runner(pending.action, &pending.service_id);
        self.next_seq += 1;
        self.audit.push(AuditEntry {
            seq: self.next_seq,
            action: pending.action,
            service_id: pending.service_id.clone(),
            command: pending.command.clone(),
            outcome: match &result {
                Ok(m) => m.clone(),
                Err(e) => e.clone(),
            },
            ok: result.is_ok(),
            undo_note: pending.undo_note.clone(),
        });
        result
    }

    pub fn confirm(&mut self, backend: Backend) -> Result<String, String> {
        self.confirm_with(|action, id| run_action(backend, action, id))
    }
}

// ---------- discovery ----------

#[derive(Clone, Debug)]
pub struct Discovery {
    pub services: Vec<Service>,
    pub backend: Backend,
    /// Human note about where the list came from (or why it is empty).
    pub source_note: String,
}

/// List services on this machine. Linux: systemd first, `/etc/init.d`
/// fallback. Windows: SCM enumeration via FFI. macOS: `launchctl list`.
/// A backend failure yields an empty list plus the OS error in
/// `source_note` — never invented services.
pub fn discover() -> Discovery {
    #[cfg(target_os = "linux")]
    {
        use std::process::Command;
        if let Ok(out) = Command::new("systemctl")
            .args([
                "list-units",
                "--type=service",
                "--all",
                "--no-pager",
                "--no-legend",
            ])
            .output()
        {
            if out.status.success() {
                let mut services =
                    parse_systemctl_list_units(&String::from_utf8_lossy(&out.stdout));
                if let Ok(files) = Command::new("systemctl")
                    .args([
                        "list-unit-files",
                        "--type=service",
                        "--no-pager",
                        "--no-legend",
                    ])
                    .output()
                {
                    if files.status.success() {
                        let map = parse_unit_files(&String::from_utf8_lossy(&files.stdout));
                        merge_unit_files(&mut services, &map);
                    }
                }
                sort_services(&mut services);
                return Discovery {
                    services,
                    backend: Backend::Systemd,
                    source_note: "systemd via systemctl".into(),
                };
            }
        }
        // Offline: unit files on disk + /proc evidence.
        let (offline, note) = unitfiles::discover_offline();
        if !offline.is_empty() {
            return Discovery {
                services: offline,
                backend: Backend::Systemd,
                source_note: note,
            };
        }
        // Fallback: SysV init scripts.
        let mut names: Vec<String> = std::fs::read_dir("/etc/init.d")
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        let mut services = services_from_initd(&names);
        sort_services(&mut services);
        let note = if services.is_empty() {
            "systemctl unavailable and no /etc/init.d scripts found".to_string()
        } else {
            "systemctl unavailable; listing /etc/init.d scripts (state unknown)".to_string()
        };
        Discovery {
            services,
            backend: Backend::SysVInit,
            source_note: note,
        }
    }
    #[cfg(windows)]
    {
        match winmac::discover_scm() {
            Ok(services) => Discovery {
                services,
                backend: Backend::WindowsScm,
                source_note:
                    "Windows Service Control Manager via advapi32 FFI (unverified on hardware)"
                        .into(),
            },
            Err(e) => Discovery {
                services: Vec::new(),
                backend: Backend::WindowsScm,
                source_note: format!("SCM enumeration failed: {e}"),
            },
        }
    }
    #[cfg(target_os = "macos")]
    {
        match winmac::discover_launchd() {
            Ok(services) => Discovery {
                services,
                backend: Backend::Launchd,
                source_note: "macOS launchd via launchctl list (unverified on hardware)".into(),
            },
            Err(e) => Discovery {
                services: Vec::new(),
                backend: Backend::Launchd,
                source_note: format!("launchctl enumeration failed: {e}"),
            },
        }
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let backend = Backend::native();
        Discovery {
            services: Vec::new(),
            backend,
            source_note: format!(
                "{} enumeration is not wired up on this platform",
                backend.label()
            ),
        }
    }
}

/// Detail for one service. Linux/systemd, Windows SCM (FFI) and
/// macOS launchd (`launchctl print`) are real; mismatched backends
/// return an honest error.
pub fn service_detail(backend: Backend, id: &str) -> Result<ServiceDetail, String> {
    validate_service_id(id)?;
    #[cfg(target_os = "linux")]
    {
        if backend != Backend::Systemd {
            return Err(format!(
                "detail view is only available for systemd units, not {}",
                backend.label()
            ));
        }
        let out = std::process::Command::new("systemctl")
            .args(["show", id, "--no-pager"])
            .output()
            .map_err(|e| format!("could not run systemctl: {e}"))?;
        if !out.status.success() {
            if let Some(d) = unitfiles::unit_file_detail(id) {
                return Ok(d);
            }
            return Err(describe_action_error(
                Action::Start,
                id,
                &String::from_utf8_lossy(&out.stderr),
            ));
        }
        Ok(parse_systemctl_show(&String::from_utf8_lossy(&out.stdout)))
    }
    #[cfg(windows)]
    {
        if backend != Backend::WindowsScm {
            return Err(format!(
                "detail view is only available for SCM services on Windows, not {}",
                backend.label()
            ));
        }
        winmac::scm_detail(id)
    }
    #[cfg(target_os = "macos")]
    {
        if backend != Backend::Launchd {
            return Err(format!(
                "detail view is only available for launchd jobs on macOS, not {}",
                backend.label()
            ));
        }
        winmac::launchd_detail(id)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = backend;
        Err("detail view is not wired up on this platform yet".into())
    }
}

/// Effective uid from a `/proc/self/status` `Uid:` line
/// (real, effective, saved, fs). Used for the privilege banner.
pub fn parse_effective_uid(status: &str) -> Option<u32> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let mut it = rest.split_whitespace();
            let _real = it.next()?;
            return it.next()?.parse().ok();
        }
    }
    None
}

pub fn is_elevated() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| parse_effective_uid(&s))
            .map(|uid| uid == 0)
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        winmac::is_elevated_windows()
    }
    #[cfg(target_os = "macos")]
    {
        winmac::is_elevated_macos()
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        false
    }
}

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

// ---------- semantic agent API ----------

/// What an agent caller is allowed to do. Read is separate from
/// control; control additionally requires per-action confirmation
/// unless the caller was explicitly granted unconfirmed control
/// (never the default).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPermissions {
    pub can_read: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_control: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionDescriptor {
    pub action: Action,
    pub allowed: bool,
    pub reason: String,
    pub requires_confirmation: bool,
    pub requires_privilege: bool,
    pub command: String,
    pub undo_note: String,
}

/// Semantic, UI-free facade for agents: list / get / actions /
/// request, with permissions, confirmation and an audit trail.
/// Construct from a [`Discovery`] (or any service list in tests).
pub struct AgentApi {
    pub services: Vec<Service>,
    pub backend: Backend,
    pub permissions: AgentPermissions,
    pub gate: ConfirmationGate,
}

impl AgentApi {
    pub fn new(services: Vec<Service>, backend: Backend, permissions: AgentPermissions) -> Self {
        Self {
            services,
            backend,
            permissions,
            gate: ConfirmationGate::new(),
        }
    }

    pub fn from_discovery(d: Discovery, permissions: AgentPermissions) -> Self {
        Self::new(d.services, d.backend, permissions)
    }

    pub fn list(&self, query: &str, filter: StateFilter) -> Result<Vec<Service>, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read services".into());
        }
        Ok(filter_services(&self.services, query, filter)
            .into_iter()
            .cloned()
            .collect())
    }

    pub fn get(&self, id: &str) -> Result<Service, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read services".into());
        }
        self.services
            .iter()
            .find(|s| s.id == id || s.name == id)
            .cloned()
            .ok_or_else(|| format!("no such service: {id}"))
    }

    /// Every action for a service with allowed/reason/privilege/undo,
    /// so an agent can plan without guessing.
    pub fn actions_for(&self, id: &str) -> Result<Vec<ActionDescriptor>, String> {
        let svc = self.get(id)?;
        Ok(Action::ALL
            .iter()
            .map(|action| {
                let availability = action.availability(&svc);
                let (allowed, reason) = if !self.permissions.can_control {
                    (
                        false,
                        "permission denied: agent has read-only access".to_string(),
                    )
                } else {
                    match availability {
                        Ok(()) => (true, String::new()),
                        Err(e) => (false, e),
                    }
                };
                ActionDescriptor {
                    action: *action,
                    allowed,
                    reason,
                    requires_confirmation: self.permissions.require_confirmation,
                    // System services are root-owned on every backend;
                    // say so up front instead of failing later.
                    requires_privilege: !is_elevated(),
                    command: action.command_preview(svc.backend, &svc.id),
                    undo_note: action.undo_note(&svc.id),
                }
            })
            .collect())
    }

    /// Request a control action. With confirmation required (the
    /// default) an unconfirmed request only arms the gate and
    /// returns the pending confirmation as an `Err` describing what
    /// must be confirmed; pass `confirmed: true` to execute.
    pub fn request_action_with<F>(
        &mut self,
        id: &str,
        action: Action,
        confirmed: bool,
        runner: F,
    ) -> Result<String, String>
    where
        F: FnOnce(Action, &str) -> Result<String, String>,
    {
        if !self.permissions.can_control {
            self.gate
                .record_refusal(action, id, "permission denied: agent has read-only access");
            return Err("permission denied: agent has read-only access".into());
        }
        let svc = self.get(id)?;
        let pending = self.gate.request(&svc, action)?;
        if self.permissions.require_confirmation && !confirmed {
            self.gate
                .record_refusal(action, id, "confirmation required: not executed");
            return Err(format!(
                "confirmation required: {} (command: {}; {})",
                pending.consequence, pending.command, pending.undo_note
            ));
        }
        self.gate.confirm_with(runner)
    }

    pub fn request_action(
        &mut self,
        id: &str,
        action: Action,
        confirmed: bool,
    ) -> Result<String, String> {
        let backend = self.backend;
        self.request_action_with(id, action, confirmed, |a, i| run_action(backend, a, i))
    }

    pub fn health(&self) -> Result<Health, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read services".into());
        }
        Ok(health(&self.services))
    }
    pub fn export_csv(&self) -> Result<String, String> {
        if !self.permissions.can_read {
            return Err("permission denied: agent may not read services".into());
        }
        Ok(export_csv(&self.services))
    }
    pub fn audit(&self) -> &[AuditEntry] {
        &self.gate.audit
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

pub fn service_json(s: &Service) -> String {
    format!(
        "{{\"id\":\"{}\",\"name\":\"{}\",\"description\":\"{}\",\"state\":\"{}\",\"startup\":\"{}\",\"load_state\":\"{}\",\"active_state\":\"{}\",\"sub_state\":\"{}\",\"main_pid\":{},\"backend\":\"{}\"}}",
        json_escape(&s.id),
        json_escape(&s.name),
        json_escape(&s.description),
        s.state.label().to_ascii_lowercase(),
        s.startup.label().to_ascii_lowercase(),
        json_escape(&s.load_state),
        json_escape(&s.active_state),
        json_escape(&s.sub_state),
        s.main_pid.map(|p| p.to_string()).unwrap_or_else(|| "null".into()),
        s.backend.label(),
    )
}

pub fn services_json(services: &[Service]) -> String {
    let items: Vec<String> = services.iter().map(service_json).collect();
    format!("[{}]", items.join(","))
}

// ---------- CLI ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    Light,
    Dark,
    Glass,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub theme: Option<ThemeChoice>,
    pub render: Option<String>,
    pub once: bool,
    pub json: bool,
    /// With --render: also show the opaque confirmation dialog
    /// (visual QA of the gated-action state).
    pub confirm_dialog: bool,
    /// Clearly-labelled demo services (screenshots); never real state.
    pub demo: bool,
    pub help: bool,
    pub locale: Option<Locale>,
    pub export_csv: bool,
    pub detail: Option<String>,
    pub state: Option<String>,
}

pub fn parse_theme(s: &str) -> Option<ThemeChoice> {
    match s.to_ascii_lowercase().as_str() {
        "light" => Some(ThemeChoice::Light),
        "dark" => Some(ThemeChoice::Dark),
        "glass" => Some(ThemeChoice::Glass),
        _ => None,
    }
}

pub fn parse_args<I: Iterator<Item = String>>(mut it: I) -> Result<Args, String> {
    let mut a = Args::default();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--help" | "-h" => a.help = true,
            "--once" => a.once = true,
            "--json" => a.json = true,
            "--confirm-dialog" => a.confirm_dialog = true,
            "--demo" => a.demo = true,
            "--export-csv" => a.export_csv = true,
            "--locale" => {
                let v = it.next().ok_or("--locale needs en|fr|de|es")?;
                a.locale = Some(parse_locale(&v).ok_or(format!("unknown locale {v:?}"))?);
            }
            "--detail" => a.detail = Some(it.next().ok_or("--detail needs a service id")?),
            "--state" => a.state = Some(it.next().ok_or("--state needs a name")?),
            "--theme" => {
                let v = it.next().ok_or("--theme needs light|dark|glass")?;
                a.theme = Some(parse_theme(&v).ok_or(format!("unknown theme {v:?}"))?);
            }
            "--render" => {
                a.render = Some(it.next().ok_or("--render needs a .png path")?);
            }
            other if other.starts_with("--theme=") => {
                let v = &other["--theme=".len()..];
                a.theme = Some(parse_theme(v).ok_or(format!("unknown theme {v:?}"))?);
            }
            other if other.starts_with("--render=") => {
                a.render = Some(other["--render=".len()..].to_string());
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

pub const HELP: &str = "\
Crabby Services — system services on the Crabby UI engine

Usage: crabby-services [--theme light|dark|glass] [--render out.png] [--once] [--json]

  --theme <name>    Start in Light, Dark or Glass (default: glass;
                    env CRABBY_SERVICES_THEME works too)
  --render <path>   Render one frame headlessly to a PNG and exit
                    (env CRABBY_SERVICES_RENDER works too)
  --confirm-dialog  With --render, show the action confirmation dialog
  --demo            Use clearly-labelled demo services (screenshots)
  --once            Print a one-shot service table to stdout and exit
  --json            Print services as JSON (agent API shape) and exit
  --export-csv      Print services as CSV and exit
  --detail <id>     Print one service detail incl. dependencies
  --locale <code>   UI labels en|fr|de|es (env CRABBY_SERVICES_LOCALE)
  --state <name>    With --render/--demo: dependencies|no-matches|failed|offline
  --help            This text

In the window: type to search, use the filter chips, Up/Down to
select, F5 refreshes. Start/stop/restart/enable/disable always ask
for confirmation first and report privilege failures honestly;
nothing is ever run through sudo behind your back.
";

// ---------- PNG writer (stored zlib blocks, no dependencies) ----------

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
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65_521;
        b %= 65_521;
    }
    (b << 16) | a
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

/// Encode an ARGB framebuffer (`0xAARRGGBB`) as an RGB PNG using
/// stored (uncompressed) DEFLATE blocks: larger than the explorer's
/// compressor, but dependency-free and readable everywhere.
pub fn encode_png_argb(pixels: &[u32], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut raw = Vec::with_capacity(h * (1 + w * 3));
    for y in 0..h {
        raw.push(0); // filter: none
        for x in 0..w {
            let px = pixels.get(y * w + x).copied().unwrap_or(0xff00_0000);
            raw.push((px >> 16) as u8);
            raw.push((px >> 8) as u8);
            raw.push(px as u8);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65_535).peekable();
    if raw.is_empty() {
        zlib.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        zlib.push(if last { 1 } else { 0 });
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

#[cfg(test)]
mod tests {
    use super::*;

    const LIST_UNITS: &str = "\
  systemd-journald.service loaded active   running Journal Service
  cron.service             loaded active   running Regular background program processing daemon
  apt-daily.service        loaded inactive dead    Daily apt download activities
  ldconfig.service         loaded active   exited  Rebuild Dynamic Linker Cache
● broken.service           loaded failed   failed  A broken thing
  getty@tty1.service       loaded active   running Getty on tty1
";

    const UNIT_FILES: &str = "\
cron.service enabled enabled
apt-daily.service static -
ldconfig.service static -
masked-thing.service masked enabled
never-loaded.service disabled disabled
autovt@.service alias -
";

    #[test]
    fn parses_list_units_states_and_descriptions() {
        let svcs = parse_systemctl_list_units(LIST_UNITS);
        assert_eq!(svcs.len(), 6);
        let journal = &svcs[0];
        assert_eq!(journal.id, "systemd-journald.service");
        assert_eq!(journal.name, "systemd-journald");
        assert_eq!(journal.state, ServiceState::Running);
        assert_eq!(journal.description, "Journal Service");
        assert_eq!(svcs[2].state, ServiceState::Stopped);
        assert_eq!(svcs[3].state, ServiceState::Exited);
        assert_eq!(
            svcs[4].state,
            ServiceState::Failed,
            "bullet prefix stripped"
        );
        assert_eq!(svcs[4].id, "broken.service");
        assert_eq!(svcs[5].id, "getty@tty1.service");
    }

    #[test]
    fn merge_unit_files_fills_startup_and_adds_unloaded() {
        let mut svcs = parse_systemctl_list_units(LIST_UNITS);
        merge_unit_files(&mut svcs, &parse_unit_files(UNIT_FILES));
        let get = |id: &str| svcs.iter().find(|s| s.id == id).unwrap();
        assert_eq!(get("cron.service").startup, Startup::Enabled);
        assert_eq!(get("apt-daily.service").startup, Startup::Static);
        assert_eq!(get("never-loaded.service").startup, Startup::Disabled);
        assert_eq!(get("never-loaded.service").state, ServiceState::Stopped);
        assert!(
            svcs.iter().all(|s| s.id != "autovt@.service"),
            "templates skipped"
        );
        let c = counts(&svcs);
        assert_eq!(c.running, 3);
        assert_eq!(c.failed, 1);
    }

    #[test]
    fn parses_systemctl_show() {
        let d = parse_systemctl_show(
            "Id=sshd.service\nDescription=OpenSSH server\nLoadState=loaded\n\
             ActiveState=active\nSubState=running\nUnitFileState=enabled\n\
             MainPID=1234\nFragmentPath=/lib/systemd/system/ssh.service\n\
             ExecStart={ path=/usr/sbin/sshd ; argv[]=/usr/sbin/sshd -D ; ignore_errors=no }\n\
             NRestarts=2\nMemoryCurrent=10485760\nTasksCurrent=3\nResult=success\n",
        );
        assert_eq!(d.id, "sshd.service");
        assert_eq!(d.main_pid, Some(1234));
        assert_eq!(d.exec_start, "/usr/sbin/sshd -D");
        assert_eq!(d.memory_current, Some(10_485_760));
        assert_eq!(human_bytes(d.memory_current.unwrap()), "10.0 MiB");
        // MainPID=0 means none.
        assert_eq!(parse_systemctl_show("MainPID=0\n").main_pid, None);
    }

    #[test]
    fn initd_fallback_filters_noise() {
        let names: Vec<String> = ["dbus", "README", ".hidden", "kmod", "halt"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let svcs = services_from_initd(&names);
        assert_eq!(svcs.len(), 2);
        assert!(svcs.iter().all(|s| s.backend == Backend::SysVInit));
        assert!(svcs.iter().all(|s| s.state == ServiceState::Unknown));
    }

    #[test]
    fn parses_sc_query_and_launchctl() {
        let win = parse_sc_query(
            "SERVICE_NAME: Spooler\nDISPLAY_NAME: Print Spooler\n        STATE              : 4  RUNNING\n\n\
             SERVICE_NAME: Fax\nDISPLAY_NAME: Fax\n        STATE              : 1  STOPPED\n",
        );
        assert_eq!(win.len(), 2);
        assert_eq!(win[0].name, "Print Spooler");
        assert_eq!(win[0].state, ServiceState::Running);
        assert_eq!(win[1].state, ServiceState::Stopped);

        let mac = parse_launchctl_list(
            "PID\tStatus\tLabel\n501\t0\tcom.apple.Dock.agent\n-\t0\tcom.example.daemon\n",
        );
        assert_eq!(mac.len(), 2);
        assert_eq!(mac[0].main_pid, Some(501));
        assert_eq!(mac[0].state, ServiceState::Running);
        assert_eq!(mac[1].state, ServiceState::Stopped);
    }

    #[test]
    fn filter_and_search() {
        let mut svcs = parse_systemctl_list_units(LIST_UNITS);
        merge_unit_files(&mut svcs, &parse_unit_files(UNIT_FILES));
        sort_services(&mut svcs);
        assert_eq!(svcs[0].state, ServiceState::Running);
        assert_eq!(filter_services(&svcs, "", StateFilter::Failed).len(), 1);
        assert_eq!(filter_services(&svcs, "journal", StateFilter::All).len(), 1);
        assert_eq!(
            filter_services(&svcs, "CRON", StateFilter::Running).len(),
            1
        );
        assert_eq!(
            filter_services(&svcs, "cron", StateFilter::Stopped).len(),
            0
        );
        assert_eq!(filter_services(&svcs, "", StateFilter::Enabled).len(), 1);
    }

    #[test]
    fn action_availability_and_commands() {
        let svcs = parse_systemctl_list_units(LIST_UNITS);
        let running = &svcs[0];
        assert!(Action::Start.availability(running).is_err());
        assert!(Action::Stop.availability(running).is_ok());
        let stopped = &svcs[2];
        assert!(Action::Stop.availability(stopped).is_err());
        assert_eq!(
            Action::Restart.command_preview(Backend::Systemd, "cron.service"),
            "systemctl restart cron.service"
        );
        assert_eq!(
            Action::Enable.command_preview(Backend::WindowsScm, "Spooler"),
            "sc.exe config Spooler start= auto"
        );
        assert_eq!(Action::Stop.inverse(), Some(Action::Start));
        assert_eq!(Action::Restart.inverse(), None);
        assert!(Action::Stop.undo_note("cron.service").contains("start"));
    }

    #[test]
    fn id_validation_blocks_injection() {
        assert!(validate_service_id("sshd.service").is_ok());
        assert!(validate_service_id("getty@tty1.service").is_ok());
        assert!(validate_service_id("--force").is_err());
        assert!(validate_service_id("a; rm -rf /").is_err());
        assert!(validate_service_id("../etc/passwd").is_err());
        assert!(validate_service_id("").is_err());
    }

    #[test]
    fn privilege_errors_are_honest() {
        let msg = describe_action_error(
            Action::Stop,
            "cron.service",
            "Failed to stop cron.service: Interactive authentication required.",
        );
        assert!(msg.contains("administrator privileges"), "{msg}");
        assert!(
            msg.contains("Interactive authentication"),
            "keeps original detail"
        );
        let msg = describe_action_error(
            Action::Start,
            "nope.service",
            "Unit nope.service not found.",
        );
        assert!(msg.contains("not found"));
    }

    #[test]
    fn gate_requires_confirmation_and_audits() {
        let svcs = parse_systemctl_list_units(LIST_UNITS);
        let mut gate = ConfirmationGate::new();
        // Confirm with nothing pending is an error, not a no-op success.
        assert!(gate.confirm_with(|_, _| Ok("x".into())).is_err());
        let pending = gate.request(&svcs[0], Action::Stop).unwrap();
        assert_eq!(pending.command, "systemctl stop systemd-journald.service");
        assert!(pending.undo_note.contains("start"));
        // Cancel drops it; a later confirm must not execute.
        assert!(gate.cancel().is_some());
        assert!(gate.confirm_with(|_, _| panic!("must not run")).is_err());
        // Confirmed path executes once and audits with undo note.
        gate.request(&svcs[0], Action::Stop).unwrap();
        let out = gate
            .confirm_with(|action, id| Ok(format!("{} {id}", action.verb())))
            .unwrap();
        assert_eq!(out, "stop systemd-journald.service");
        assert_eq!(gate.audit.len(), 1);
        assert!(gate.audit[0].ok);
        assert!(gate.audit[0].undo_note.contains("start"));
        // Unavailable actions cannot even be armed.
        assert!(gate.request(&svcs[0], Action::Start).is_err());
    }

    #[test]
    fn agent_api_permissions_confirmation_audit() {
        let svcs = parse_systemctl_list_units(LIST_UNITS);
        // Read-only by default.
        let mut api = AgentApi::new(svcs.clone(), Backend::Systemd, AgentPermissions::default());
        assert_eq!(api.list("", StateFilter::Running).unwrap().len(), 3);
        assert_eq!(api.get("cron").unwrap().id, "cron.service");
        assert!(api.get("nope").is_err());
        let actions = api.actions_for("cron.service").unwrap();
        assert!(actions
            .iter()
            .all(|a| !a.allowed && a.reason.contains("read-only")));
        assert!(api
            .request_action_with("cron.service", Action::Stop, true, |_, _| Ok("x".into()))
            .is_err());
        // The refusal itself is audited.
        assert_eq!(api.audit().len(), 1);
        assert!(!api.audit()[0].ok);

        // Control granted, confirmation still required.
        let perms = AgentPermissions {
            can_read: true,
            can_control: true,
            require_confirmation: true,
        };
        let mut api = AgentApi::new(svcs, Backend::Systemd, perms);
        let actions = api.actions_for("cron.service").unwrap();
        let stop = actions.iter().find(|a| a.action == Action::Stop).unwrap();
        assert!(stop.allowed && stop.requires_confirmation);
        assert_eq!(stop.command, "systemctl stop cron.service");
        let err = api
            .request_action_with("cron.service", Action::Stop, false, |_, _| {
                panic!("must not run unconfirmed")
            })
            .unwrap_err();
        assert!(err.contains("confirmation required"), "{err}");
        // Unconfirmed request is audited as a refusal, not executed.
        assert_eq!(api.audit().len(), 1);
        assert!(!api.audit()[0].ok);
        assert!(api.audit()[0].outcome.contains("confirmation"));
        let ok = api
            .request_action_with("cron.service", Action::Stop, true, |a, id| {
                Ok(format!("{} {id} done", a.verb()))
            })
            .unwrap();
        assert_eq!(ok, "stop cron.service done");
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit()[1].ok);
        assert!(api.audit()[1].undo_note.contains("start cron.service"));
    }

    #[test]
    fn json_and_cli_and_png() {
        let svcs = parse_systemctl_list_units(LIST_UNITS);
        let json = services_json(&svcs[..1]);
        assert!(json.contains("\"id\":\"systemd-journald.service\""));
        assert!(json.contains("\"state\":\"running\""));
        assert!(json.contains("\"main_pid\":null"));

        let a = parse_args(
            ["--theme", "dark", "--once", "--confirm-dialog"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        assert_eq!(a.theme, Some(ThemeChoice::Dark));
        assert!(a.once && a.confirm_dialog);
        assert!(parse_args(["--nope"].into_iter().map(String::from)).is_err());

        let png = encode_png_argb(&[0xffff_0000, 0xff00_ff00], 2, 1);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert!(png.windows(4).any(|w| w == b"IEND"));
    }

    #[test]
    fn effective_uid_parse() {
        assert_eq!(
            parse_effective_uid("Name:\tx\nUid:\t1000\t0\t0\t1000\n"),
            Some(0)
        );
        assert_eq!(
            parse_effective_uid("Uid:\t1000\t1000\t1000\t1000\n"),
            Some(1000)
        );
        assert_eq!(parse_effective_uid("nothing"), None);
    }
}

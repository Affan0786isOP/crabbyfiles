//! Adapters for the high-risk suite facades: Terminal, Task
//! Manager, Text Editor, Image Viewer.
//!
//! Security stance (stricter than the low-risk adapters in
//! `apps`):
//! - Descriptors are derived from each facade's own
//!   `actions()` so the registry cannot drift from what the
//!   facade enforces; verbs the facade lists as never offered
//!   (shell strings, keystroke injection, kill-by-name,
//!   delete/rename/run, EXIF-adjacent edits, ...) are listed
//!   with `available: false` and are never grantable, not
//!   even by `*`.
//! - Sensitive reads (screen text, cmdlines, document bodies,
//!   EXIF) are `sensitive: true`: excluded from `readonly`,
//!   and the facade capability behind them is a separate
//!   host flag, default off ([`SuiteCapabilities`]). An
//!   explicit bus grant alone cannot enable them.
//! - Destructive verbs (terminal open/run/close, kill,
//!   editor open/save/save-as/close, viewer open-gallery) are
//!   `host_confirmation_only`: a client-asserted
//!   `_confirmed` never approves them, even when the host
//!   trusts client confirmation for ordinary mutations. The
//!   host prompt (later: a host-issued confirmation token
//!   bound to the issued plan) is the only approval path.
//!   Agent arguments never carry actor/permissions/confirmed;
//!   the bus rejects those keys outright.
//! - Path-taking verbs are confined to host roots: editor
//!   open / viewer gallery to read roots, editor save-as /
//!   terminal cwd to write roots. With no root configured
//!   they are denied, so these facades cannot be used to
//!   escape the files policy.
//! - Plans and audit details are redacted: program basenames
//!   and argument counts, byte/line counts, pids and names —
//!   never argv values, typed text, document text, cmdlines,
//!   screen text or EXIF values. The host prompt receives the
//!   full arguments separately and must render them for the
//!   human approving a host-confirmation-only call.
//!
//! State is session-local (empty terminal/editor/viewer, live
//! process snapshot), same caveat as the other adapters: a
//! host owning real app state should register adapters built
//! over that state instead of `register_suite`.

use std::path::{Path, PathBuf};

use crate::bus::{
    arg_str, arg_u64, classify, opt_bool, opt_str, opt_u64, schema, ActionDescriptor, BusError,
    CallOutcome, SemanticApp, UndoToken,
};
use crate::json::Json;

/// Host-side capability flags for the high-risk facades.
/// Every flag defaults off; the bus grant is necessary but
/// not sufficient for the gated verbs.
#[derive(Clone, Debug, Default)]
pub struct SuiteCapabilities {
    pub terminal_read_output: bool,
    pub terminal_execute: bool,
    pub task_read_cmdline: bool,
    pub task_kill: bool,
    pub editor_read_body: bool,
    pub editor_save: bool,
    pub viewer_read_exif: bool,
    pub viewer_read_location: bool,
    /// Roots editor-open / viewer-gallery may read from.
    pub read_roots: Vec<PathBuf>,
    /// Roots editor-save-as / terminal cwd may write/run in.
    pub write_roots: Vec<PathBuf>,
}

struct Spec {
    mutates: bool,
    sensitive: bool,
    host_only: bool,
    schema: Json,
}

fn spec(mutates: bool, sensitive: bool, host_only: bool, schema: Json) -> Spec {
    Spec {
        mutates,
        sensitive,
        host_only,
        schema,
    }
}
fn read(schema: Json) -> Spec {
    spec(false, false, false, schema)
}
fn sensitive_read(schema: Json) -> Spec {
    spec(false, true, false, schema)
}
fn control(schema: Json) -> Spec {
    spec(true, false, false, schema)
}
fn destructive(schema: Json) -> Spec {
    spec(true, false, true, schema)
}

/// Build descriptors from a facade's `actions()`; `spec_for`
/// returns `None` for verbs never offered to agents.
fn descriptors(
    app: &str,
    actions: Vec<(&'static str, &'static str, bool)>,
    spec_for: &dyn Fn(&str) -> Option<Spec>,
) -> Vec<ActionDescriptor> {
    actions
        .into_iter()
        .map(|(name, description, facade_confirm)| match spec_for(name) {
            Some(s) => ActionDescriptor {
                id: format!("{app}.{name}"),
                app: app.to_string(),
                name: name.to_string(),
                description: description.to_string(),
                mutates: s.mutates,
                // Every mutation confirms on the bus, even
                // where the facade would allow plain control.
                requires_confirmation: s.mutates || facade_confirm,
                available: true,
                sensitive: s.sensitive,
                host_confirmation_only: s.host_only,
                input_schema: s.schema,
            },
            None => ActionDescriptor {
                id: format!("{app}.{name}"),
                app: app.to_string(),
                name: name.to_string(),
                description: format!("{description} (not available to agents)"),
                mutates: false,
                requires_confirmation: false,
                available: false,
                sensitive: false,
                host_confirmation_only: false,
                input_schema: schema(&[]),
            },
        })
        .collect()
}

fn no_undo(app: &str) -> BusError {
    BusError::Failed {
        reason: format!("{app} actions are not undoable through the bus"),
    }
}

fn arg_usize(args: &Json, key: &str) -> Result<usize, BusError> {
    Ok(arg_u64(args, key)? as usize)
}
fn opt_usize(args: &Json, key: &str) -> Option<usize> {
    opt_u64(args, key).map(|n| n as usize)
}

/// Canonicalize `path` and require it inside a canonical root.
fn confine_existing(path: &Path, roots: &[PathBuf], what: &str) -> Result<PathBuf, BusError> {
    if roots.is_empty() {
        return Err(BusError::PermissionDenied {
            reason: format!("{what} is not granted (no host root configured)"),
        });
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| BusError::NotFound {
        reason: format!("{what}: path does not exist"),
    })?;
    for root in roots {
        if let Ok(root) = std::fs::canonicalize(root) {
            if canonical.starts_with(&root) {
                return Ok(canonical);
            }
        }
    }
    Err(BusError::PermissionDenied {
        reason: format!("{what}: path is outside the host-granted roots"),
    })
}

/// Confine a not-yet-existing file path by its parent.
fn confine_parent(path: &Path, roots: &[PathBuf], what: &str) -> Result<PathBuf, BusError> {
    let name = path.file_name().ok_or_else(|| BusError::InvalidInput {
        reason: format!("{what}: path has no file name"),
    })?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(confine_existing(parent, roots, what)?.join(name))
}

fn basename(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or(program)
}

// -------------------------------------------------------------- terminal

pub struct TerminalApp {
    api: crabby_terminal::AgentApi,
    write_roots: Vec<PathBuf>,
}

impl TerminalApp {
    pub fn new(caps: &SuiteCapabilities) -> TerminalApp {
        TerminalApp {
            api: crabby_terminal::AgentApi::empty(crabby_terminal::AgentPermissions {
                can_read: true,
                can_read_output: caps.terminal_read_output,
                can_control: true,
                can_execute: caps.terminal_execute,
                require_confirmation: true,
            }),
            write_roots: caps.write_roots.clone(),
        }
    }

    fn cwd(&self, args: &Json) -> Result<PathBuf, BusError> {
        match opt_str(args, "cwd") {
            Some(cwd) => confine_existing(Path::new(cwd), &self.write_roots, "terminal cwd"),
            None => match self.write_roots.first() {
                Some(root) => confine_existing(root, &self.write_roots, "terminal cwd"),
                None => Err(BusError::PermissionDenied {
                    reason: "terminal execution is not granted (no host write root for cwd)".into(),
                }),
            },
        }
    }

    fn argv(args: &Json) -> Result<Vec<String>, BusError> {
        match args.get("args") {
            None => Ok(Vec::new()),
            Some(Json::Arr(items)) => items
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| BusError::InvalidInput {
                            reason: "args must be an array of strings".into(),
                        })
                })
                .collect(),
            Some(_) => Err(BusError::InvalidInput {
                reason: "args must be an array of strings".into(),
            }),
        }
    }
}

impl SemanticApp for TerminalApp {
    fn app_id(&self) -> &'static str {
        "terminal"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let actions = self
            .api
            .actions()
            .iter()
            .map(|a| (a.name, a.description, a.requires_confirmation))
            .collect();
        descriptors("terminal", actions, &|name| match name {
            "list_profiles" | "list_tabs" => Some(read(schema(&[]))),
            "read_output" => Some(sensitive_read(schema(&[
                ("index", "integer", true),
                ("max_lines", "integer", false),
            ]))),
            "activate_tab" => Some(control(schema(&[("index", "integer", true)]))),
            "scroll_tab" => Some(control(schema(&[
                ("index", "integer", true),
                ("lines", "integer", true),
            ]))),
            "close_tab" => Some(destructive(schema(&[("index", "integer", true)]))),
            "open_tab" => Some(destructive(schema(&[
                ("profile", "string", false),
                ("cwd", "string", false),
            ]))),
            "run_argv" => Some(destructive(schema(&[
                ("program", "string", true),
                ("args", "array", false),
                ("cwd", "string", false),
            ]))),
            _ => None,
        })
    }
    fn plan(&mut self, action: &str, args: &Json) -> Result<String, BusError> {
        Ok(match action {
            "run_argv" => format!(
                "Run {} with {} argument(s) on a new terminal tab (no shell); \
                 host must review the exact argv",
                basename(arg_str(args, "program")?),
                Self::argv(args)?.len()
            ),
            "open_tab" => "Open a new shell tab (starts a process)".into(),
            "close_tab" => format!(
                "Close terminal tab {} (ends its session)",
                arg_usize(args, "index")?
            ),
            "read_output" => format!(
                "Read visible screen text of tab {}",
                arg_usize(args, "index")?
            ),
            other => format!("terminal.{other}"),
        })
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list_profiles" => {
                let profiles: Vec<Json> = self
                    .api
                    .list_profiles()
                    .map_err(classify)?
                    .iter()
                    .map(|p| {
                        Json::obj(vec![
                            ("label", Json::s(p.label)),
                            ("installed", Json::Bool(p.installed)),
                            ("program", Json::s(&p.program)),
                        ])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "profiles",
                    Json::Arr(profiles),
                )])))
            }
            "list_tabs" => {
                let tabs: Vec<Json> = self
                    .api
                    .list_tabs()
                    .map_err(classify)?
                    .iter()
                    .map(|t| {
                        Json::obj(vec![
                            ("index", Json::Num(t.index as f64)),
                            ("active", Json::Bool(t.active)),
                            ("label", Json::s(t.label)),
                            ("exited", Json::Bool(t.exited)),
                            ("cols", Json::Num(t.cols as f64)),
                            ("rows", Json::Num(t.rows as f64)),
                            ("scrollback_lines", Json::Num(t.scrollback_lines as f64)),
                            ("title", Json::s(&t.title)),
                            ("cwd", Json::s(&t.cwd)),
                        ])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "tabs",
                    Json::Arr(tabs),
                )])))
            }
            "read_output" => {
                let lines = self
                    .api
                    .read_output(
                        arg_usize(args, "index")?,
                        opt_usize(args, "max_lines").unwrap_or(usize::MAX),
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "lines",
                    Json::Arr(lines.iter().map(Json::s).collect()),
                )])))
            }
            "activate_tab" => {
                let index = arg_usize(args, "index")?;
                self.api
                    .activate_tab(index, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("index", Json::Num(index as f64))]),
                    None,
                    Some("activate another tab to undo".into()),
                ))
            }
            "scroll_tab" => {
                let index = arg_usize(args, "index")?;
                let lines = args.get("lines").and_then(Json::as_i64).ok_or_else(|| {
                    BusError::InvalidInput {
                        reason: "missing integer argument \"lines\"".into(),
                    }
                })? as isize;
                self.api
                    .scroll_tab(index, lines, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("index", Json::Num(index as f64))]),
                    None,
                    Some("scroll back to undo".into()),
                ))
            }
            "close_tab" => {
                let index = arg_usize(args, "index")?;
                self.api
                    .close_tab(index, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("closed", Json::Num(index as f64))]),
                    None,
                    Some("the session has ended; not undoable".into()),
                ))
            }
            "open_tab" => {
                let kind = match opt_str(args, "profile") {
                    Some(p) => {
                        crabby_terminal::profiles::ProfileKind::parse(p).ok_or_else(|| {
                            BusError::InvalidInput {
                                reason: "profile must be powershell|bash".into(),
                            }
                        })?
                    }
                    None => crabby_terminal::profiles::ProfileKind::Bash,
                };
                let cwd = self.cwd(args)?;
                let (index, installed) = self
                    .api
                    .open_tab(kind, Some(&cwd), confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("index", Json::Num(index as f64)),
                        ("installed", Json::Bool(installed)),
                    ]),
                    None,
                    Some("close the tab to undo".into()),
                ))
            }
            "run_argv" => {
                let program = arg_str(args, "program")?.to_string();
                let argv = Self::argv(args)?;
                let cwd = self.cwd(args)?;
                let index = self
                    .api
                    .run_argv(&program, &argv, Some(&cwd), confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("index", Json::Num(index as f64))]),
                    None,
                    Some("close the tab to stop it; program effects are not undoable".into()),
                ))
            }
            other => Err(BusError::UnknownAction {
                id: format!("terminal.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(no_undo("terminal"))
    }
}

// ---------------------------------------------------------- task manager

pub struct TaskManagerApp {
    api: crabby_task_manager::AgentApi,
}

impl TaskManagerApp {
    pub fn new(caps: &SuiteCapabilities) -> TaskManagerApp {
        TaskManagerApp {
            api: crabby_task_manager::AgentApi::live(crabby_task_manager::AgentPermissions {
                can_read: true,
                can_read_cmdline: caps.task_read_cmdline,
                can_control: true,
                can_kill: caps.task_kill,
                require_confirmation: true,
            }),
        }
    }
}

fn process_json(p: &crabby_task_manager::ProcessSummary) -> Json {
    Json::obj(vec![
        ("pid", Json::Num(p.pid as f64)),
        ("ppid", Json::Num(p.ppid as f64)),
        ("name", Json::s(&p.name)),
        ("user", Json::s(&p.user)),
        ("state", Json::s(p.state.to_string())),
        ("state_label", Json::s(p.state_label)),
        ("cpu_pct", Json::Num(p.cpu_pct as f64)),
        ("cpu_time_secs", Json::Num(p.cpu_time_secs)),
        ("rss_kb", Json::Num(p.rss_kb as f64)),
        ("threads", Json::Num(p.threads as f64)),
        // Empty unless the host enabled cmdline reads.
        ("cmdline", Json::s(&p.cmdline)),
    ])
}

impl SemanticApp for TaskManagerApp {
    fn app_id(&self) -> &'static str {
        "task_manager"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let actions = self
            .api
            .actions()
            .iter()
            .map(|a| (a.name, a.description, a.requires_confirmation))
            .collect();
        descriptors("task_manager", actions, &|name| match name {
            "system_summary" => Some(read(schema(&[]))),
            "list_processes" => Some(read(schema(&[
                ("query", "string", false),
                ("sort", "string", false),
                ("descending", "boolean", false),
                ("limit", "integer", false),
            ]))),
            "process_detail" => Some(read(schema(&[("pid", "integer", true)]))),
            "read_cmdline" => Some(sensitive_read(schema(&[("pid", "integer", true)]))),
            "refresh" => Some(control(schema(&[("dt_secs", "number", false)]))),
            "kill_process" => Some(destructive(schema(&[
                ("pid", "integer", true),
                ("expected_name", "string", true),
                ("signal", "string", false),
            ]))),
            _ => None,
        })
    }
    fn plan(&mut self, action: &str, args: &Json) -> Result<String, BusError> {
        Ok(match action {
            "kill_process" => format!(
                "Send {} to pid {} ({:?}); exact pid+name rechecked before signalling",
                match opt_str(args, "signal").unwrap_or("term") {
                    "kill" => "SIGKILL",
                    _ => "SIGTERM",
                },
                arg_u64(args, "pid")?,
                arg_str(args, "expected_name")?
            ),
            "read_cmdline" => format!("Read command line of pid {}", arg_u64(args, "pid")?),
            other => format!("task_manager.{other}"),
        })
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        use crabby_task_manager::{KillSignal, SortKey};
        match action {
            "system_summary" => {
                let s = self.api.system_summary().map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![
                    ("sampler_available", Json::Bool(s.sampler_available)),
                    ("cpu_pct", Json::Num(s.cpu_pct as f64)),
                    (
                        "core_pct",
                        Json::Arr(s.core_pct.iter().map(|v| Json::Num(*v as f64)).collect()),
                    ),
                    ("mem_used_pct", Json::Num(s.mem_used_pct as f64)),
                    ("mem_total_kb", Json::Num(s.mem_total_kb as f64)),
                    ("mem_used_kb", Json::Num(s.mem_used_kb as f64)),
                    ("swap_used_pct", Json::Num(s.swap_used_pct as f64)),
                    (
                        "load",
                        Json::Arr(vec![
                            Json::Num(s.load.0 as f64),
                            Json::Num(s.load.1 as f64),
                            Json::Num(s.load.2 as f64),
                        ]),
                    ),
                    ("uptime_secs", Json::Num(s.uptime_secs as f64)),
                    ("process_count", Json::Num(s.process_count as f64)),
                    ("thread_count", Json::Num(s.thread_count as f64)),
                    ("running_count", Json::Num(s.running_count as f64)),
                ])))
            }
            "list_processes" => {
                let sort = match opt_str(args, "sort").unwrap_or("cpu") {
                    "cpu" => SortKey::Cpu,
                    "memory" => SortKey::Memory,
                    "name" => SortKey::Name,
                    "pid" => SortKey::Pid,
                    "threads" => SortKey::Threads,
                    "cpu_time" => SortKey::CpuTime,
                    other => {
                        return Err(BusError::InvalidInput {
                            reason: format!(
                                "sort must be cpu|memory|name|pid|threads|cpu_time, got {other:?}"
                            ),
                        })
                    }
                };
                let rows = self
                    .api
                    .list_processes(
                        opt_str(args, "query"),
                        sort,
                        opt_bool(args, "descending", true),
                        opt_usize(args, "limit").unwrap_or(usize::MAX),
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "processes",
                    Json::Arr(rows.iter().map(process_json).collect()),
                )])))
            }
            "process_detail" => {
                let p = self
                    .api
                    .process_detail(arg_u64(args, "pid")? as u32)
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "process",
                    process_json(&p),
                )])))
            }
            "read_cmdline" => {
                let cmdline = self
                    .api
                    .read_cmdline(arg_u64(args, "pid")? as u32, now)
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "cmdline",
                    Json::s(cmdline),
                )])))
            }
            "refresh" => {
                let dt = args.get("dt_secs").and_then(Json::as_f64).unwrap_or(1.0) as f32;
                let count = self.api.refresh(dt, confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("process_count", Json::Num(count as f64))]),
                    None,
                    Some("snapshot refresh; nothing to undo".into()),
                ))
            }
            "kill_process" => {
                let signal = match opt_str(args, "signal").unwrap_or("term") {
                    "term" => KillSignal::Term,
                    "kill" => KillSignal::Kill,
                    other => {
                        return Err(BusError::InvalidInput {
                            reason: format!("signal must be term|kill, got {other:?}"),
                        })
                    }
                };
                let pid = arg_u64(args, "pid")? as u32;
                let msg = self
                    .api
                    .kill_process(pid, arg_str(args, "expected_name")?, signal, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("pid", Json::Num(pid as f64)),
                        ("message", Json::s(msg)),
                    ]),
                    None,
                    Some("a killed process cannot be restored".into()),
                ))
            }
            other => Err(BusError::UnknownAction {
                id: format!("task_manager.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(no_undo("task_manager"))
    }
}

// ------------------------------------------------------------ text editor

pub struct TextEditorApp {
    api: crabby_text_editor::AgentApi,
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
}

impl TextEditorApp {
    pub fn new(caps: &SuiteCapabilities) -> TextEditorApp {
        TextEditorApp {
            api: crabby_text_editor::AgentApi::new(
                crabby_text_editor::Editor::new(),
                crabby_text_editor::AgentPermissions {
                    can_read: true,
                    can_read_body: caps.editor_read_body,
                    can_control: true,
                    can_save: caps.editor_save,
                    require_confirmation: true,
                },
            ),
            read_roots: caps.read_roots.clone(),
            write_roots: caps.write_roots.clone(),
        }
    }
}

impl SemanticApp for TextEditorApp {
    fn app_id(&self) -> &'static str {
        "text_editor"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let actions = self
            .api
            .actions()
            .iter()
            .map(|a| (a.name, a.description, a.requires_confirmation))
            .collect();
        descriptors("text_editor", actions, &|name| match name {
            "list_tabs" => Some(read(schema(&[]))),
            "read_document" => Some(sensitive_read(schema(&[("tab", "integer", true)]))),
            "read_lines" => Some(sensitive_read(schema(&[
                ("tab", "integer", true),
                ("start", "integer", true),
                ("count", "integer", true),
            ]))),
            "search" => Some(sensitive_read(schema(&[
                ("tab", "integer", false),
                ("query", "string", true),
                ("case_sensitive", "boolean", false),
                ("whole_word", "boolean", false),
            ]))),
            "new_tab" => Some(control(schema(&[]))),
            "activate_tab" | "undo" | "redo" => Some(control(schema(&[("tab", "integer", true)]))),
            "insert_text" => Some(control(schema(&[
                ("tab", "integer", true),
                ("offset", "integer", false),
                ("text", "string", true),
            ]))),
            "replace_all" => Some(control(schema(&[
                ("tab", "integer", true),
                ("query", "string", true),
                ("replacement", "string", true),
                ("case_sensitive", "boolean", false),
                ("whole_word", "boolean", false),
            ]))),
            "close_tab" => Some(destructive(schema(&[
                ("tab", "integer", true),
                ("discard_dirty", "boolean", false),
            ]))),
            "open_path" => Some(destructive(schema(&[("path", "string", true)]))),
            "save" => Some(destructive(schema(&[("tab", "integer", true)]))),
            "save_as" => Some(destructive(schema(&[
                ("tab", "integer", true),
                ("path", "string", true),
            ]))),
            _ => None,
        })
    }
    fn plan(&mut self, action: &str, args: &Json) -> Result<String, BusError> {
        Ok(match action {
            "insert_text" => format!(
                "Insert {} byte(s) into tab {} (in memory, undoable)",
                arg_str(args, "text")?.len(),
                arg_usize(args, "tab")?
            ),
            "replace_all" => format!(
                "Replace all matches in tab {} (in memory, undoable); host must review query/replacement",
                arg_usize(args, "tab")?
            ),
            "open_path" => format!(
                "Open {} into a new editor tab",
                basename(arg_str(args, "path")?)
            ),
            "save" => format!("Save tab {} to its own path", arg_usize(args, "tab")?),
            "save_as" => format!(
                "Save tab {} as {} (never overwrites another file)",
                arg_usize(args, "tab")?,
                basename(arg_str(args, "path")?)
            ),
            "close_tab" => format!(
                "Close editor tab {} (discard_dirty={})",
                arg_usize(args, "tab")?,
                opt_bool(args, "discard_dirty", false)
            ),
            other => format!("text_editor.{other}"),
        })
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list_tabs" => {
                let tabs: Vec<Json> = self
                    .api
                    .list_tabs()
                    .map_err(classify)?
                    .iter()
                    .map(|t| {
                        Json::obj(vec![
                            ("index", Json::Num(t.index as f64)),
                            ("active", Json::Bool(t.active)),
                            ("title", Json::s(&t.title)),
                            ("path", t.path.as_ref().map(Json::s).unwrap_or(Json::Null)),
                            ("language", Json::s(t.language)),
                            ("dirty", Json::Bool(t.dirty)),
                            ("line_count", Json::Num(t.line_count as f64)),
                            ("word_count", Json::Num(t.word_count as f64)),
                            ("char_count", Json::Num(t.char_count as f64)),
                            ("caret_line", Json::Num(t.caret_line as f64)),
                            ("caret_col", Json::Num(t.caret_col as f64)),
                            ("has_selection", Json::Bool(t.has_selection)),
                        ])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "tabs",
                    Json::Arr(tabs),
                )])))
            }
            "read_document" => {
                let text = self
                    .api
                    .read_document(arg_usize(args, "tab")?, now)
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![("text", Json::s(text))])))
            }
            "read_lines" => {
                let lines = self
                    .api
                    .read_lines(
                        arg_usize(args, "tab")?,
                        arg_usize(args, "start")?,
                        arg_usize(args, "count")?,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "lines",
                    Json::Arr(lines.iter().map(Json::s).collect()),
                )])))
            }
            "search" => {
                let matches = self
                    .api
                    .search(
                        opt_usize(args, "tab"),
                        arg_str(args, "query")?,
                        opt_bool(args, "case_sensitive", false),
                        opt_bool(args, "whole_word", false),
                        now,
                    )
                    .map_err(classify)?;
                let matches: Vec<Json> = matches
                    .iter()
                    .map(|m| {
                        Json::obj(vec![
                            ("tab", Json::Num(m.tab as f64)),
                            ("line", Json::Num(m.line as f64)),
                            ("col", Json::Num(m.col as f64)),
                            ("line_text", Json::s(&m.line_text)),
                        ])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "matches",
                    Json::Arr(matches),
                )])))
            }
            "new_tab" => {
                let index = self.api.new_tab(confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("index", Json::Num(index as f64))]),
                    None,
                    Some("close the tab to undo".into()),
                ))
            }
            "activate_tab" => {
                let tab = arg_usize(args, "tab")?;
                self.api
                    .activate_tab(tab, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("tab", Json::Num(tab as f64))]),
                    None,
                    None,
                ))
            }
            "insert_text" => {
                let tab = arg_usize(args, "tab")?;
                self.api
                    .insert_text(
                        tab,
                        opt_usize(args, "offset"),
                        arg_str(args, "text")?,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("tab", Json::Num(tab as f64))]),
                    None,
                    Some("undoable via text_editor.undo".into()),
                ))
            }
            "replace_all" => {
                let tab = arg_usize(args, "tab")?;
                let count = self
                    .api
                    .replace_all(
                        tab,
                        arg_str(args, "query")?,
                        arg_str(args, "replacement")?,
                        opt_bool(args, "case_sensitive", false),
                        opt_bool(args, "whole_word", false),
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("tab", Json::Num(tab as f64)),
                        ("replaced", Json::Num(count as f64)),
                    ]),
                    None,
                    Some("undoable via text_editor.undo".into()),
                ))
            }
            "undo" | "redo" => {
                let tab = arg_usize(args, "tab")?;
                let done = if action == "undo" {
                    self.api.undo(tab, confirmed, now)
                } else {
                    self.api.redo(tab, confirmed, now)
                }
                .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("tab", Json::Num(tab as f64)),
                        ("done", Json::Bool(done)),
                    ]),
                    None,
                    None,
                ))
            }
            "close_tab" => {
                let tab = arg_usize(args, "tab")?;
                self.api
                    .close_tab(tab, opt_bool(args, "discard_dirty", false), confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("closed", Json::Num(tab as f64))]),
                    None,
                    Some("discarded changes cannot be recovered".into()),
                ))
            }
            "open_path" => {
                let path = confine_existing(
                    Path::new(arg_str(args, "path")?),
                    &self.read_roots,
                    "editor open",
                )?;
                let index = self
                    .api
                    .open_path(&path, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("index", Json::Num(index as f64))]),
                    None,
                    Some("close the tab to undo".into()),
                ))
            }
            "save" => {
                let tab = arg_usize(args, "tab")?;
                let path = self.api.save(tab, confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("path", Json::s(path.to_string_lossy()))]),
                    None,
                    Some("previous file contents are not kept".into()),
                ))
            }
            "save_as" => {
                let tab = arg_usize(args, "tab")?;
                let path = confine_parent(
                    Path::new(arg_str(args, "path")?),
                    &self.write_roots,
                    "editor save-as",
                )?;
                let saved = self
                    .api
                    .save_as(tab, &path, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("path", Json::s(saved.to_string_lossy()))]),
                    None,
                    Some("previous file contents are not kept".into()),
                ))
            }
            other => Err(BusError::UnknownAction {
                id: format!("text_editor.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(no_undo("text_editor"))
    }
}

// ----------------------------------------------------------- image viewer

pub struct ImageViewerApp {
    api: crabby_image_viewer::AgentApi,
    read_roots: Vec<PathBuf>,
}

impl ImageViewerApp {
    pub fn new(caps: &SuiteCapabilities) -> ImageViewerApp {
        ImageViewerApp {
            api: crabby_image_viewer::AgentApi::empty(crabby_image_viewer::AgentPermissions {
                can_read: true,
                can_read_exif: caps.viewer_read_exif,
                can_read_location: caps.viewer_read_location,
                can_control: true,
                require_confirmation: true,
            }),
            read_roots: caps.read_roots.clone(),
        }
    }
}

fn view_json(v: &crabby_image_viewer::ViewState) -> Json {
    Json::obj(vec![
        ("index", Json::Num(v.index as f64)),
        ("total", Json::Num(v.total as f64)),
        ("current_name", Json::s(&v.current_name)),
        ("scale", Json::Num(v.scale as f64)),
        ("rotation_degrees", Json::Num(v.rotation_degrees as f64)),
        ("fit_mode", Json::Bool(v.fit_mode)),
        ("slideshow", Json::Bool(v.slideshow)),
    ])
}

impl SemanticApp for ImageViewerApp {
    fn app_id(&self) -> &'static str {
        "image_viewer"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let actions = self
            .api
            .actions()
            .iter()
            .map(|a| (a.name, a.description, a.requires_confirmation))
            .collect();
        descriptors("image_viewer", actions, &|name| match name {
            "list_images" => Some(read(schema(&[("limit", "integer", false)]))),
            "view_state" => Some(read(schema(&[]))),
            "read_exif" => Some(sensitive_read(schema(&[("index", "integer", false)]))),
            "next_image" | "previous_image" | "rotate_view" => Some(control(schema(&[]))),
            "select_image" => Some(control(schema(&[("index", "integer", true)]))),
            "set_scale" => Some(control(schema(&[("scale", "number", true)]))),
            "set_fit_mode" => Some(control(schema(&[("fit", "boolean", true)]))),
            "set_slideshow" => Some(control(schema(&[("on", "boolean", true)]))),
            "open_gallery" => Some(destructive(schema(&[("path", "string", true)]))),
            _ => None,
        })
    }
    fn plan(&mut self, action: &str, args: &Json) -> Result<String, BusError> {
        Ok(match action {
            "open_gallery" => format!(
                "Open gallery from {} (scans the filesystem)",
                basename(arg_str(args, "path")?)
            ),
            "read_exif" => "Read EXIF fields (GPS withheld without the location grant)".into(),
            other => format!("image_viewer.{other}"),
        })
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list_images" => {
                let images = self
                    .api
                    .list_images(opt_usize(args, "limit").unwrap_or(usize::MAX))
                    .map_err(classify)?;
                let images: Vec<Json> = images
                    .iter()
                    .map(|i| {
                        Json::obj(vec![
                            ("index", Json::Num(i.index as f64)),
                            ("current", Json::Bool(i.current)),
                            ("name", Json::s(&i.name)),
                            ("path", Json::s(&i.path)),
                            ("extension", Json::s(&i.extension)),
                            (
                                "size_bytes",
                                i.size_bytes
                                    .map(|n| Json::Num(n as f64))
                                    .unwrap_or(Json::Null),
                            ),
                        ])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "images",
                    Json::Arr(images),
                )])))
            }
            "view_state" => Ok(CallOutcome::read(view_json(
                &self.api.view_state().map_err(classify)?,
            ))),
            "read_exif" => {
                let report = self
                    .api
                    .read_exif(opt_usize(args, "index"), now)
                    .map_err(classify)?;
                let fields: Vec<Json> = report
                    .fields
                    .iter()
                    .map(|(label, value)| {
                        Json::obj(vec![("label", Json::s(label)), ("value", Json::s(value))])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![
                    ("name", Json::s(&report.name)),
                    ("format", Json::s(report.format)),
                    (
                        "size_bytes",
                        report
                            .size_bytes
                            .map(|n| Json::Num(n as f64))
                            .unwrap_or(Json::Null),
                    ),
                    ("fields", Json::Arr(fields)),
                    ("location_withheld", Json::Bool(report.location_withheld)),
                ])))
            }
            "next_image" | "previous_image" => {
                let moved = if action == "next_image" {
                    self.api.next_image(confirmed, now)
                } else {
                    self.api.previous_image(confirmed, now)
                }
                .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("moved", Json::Bool(moved))]),
                    None,
                    None,
                ))
            }
            "select_image" => {
                let index = arg_usize(args, "index")?;
                self.api
                    .select_image(index, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("index", Json::Num(index as f64))]),
                    None,
                    None,
                ))
            }
            "rotate_view" => {
                let degrees = self.api.rotate_view(confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("rotation_degrees", Json::Num(degrees as f64))]),
                    None,
                    Some("view-only rotation; the file is never written".into()),
                ))
            }
            "set_scale" => {
                let scale = args.get("scale").and_then(Json::as_f64).ok_or_else(|| {
                    BusError::InvalidInput {
                        reason: "missing number argument \"scale\"".into(),
                    }
                })? as f32;
                let applied = self
                    .api
                    .set_scale(scale, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("scale", Json::Num(applied as f64))]),
                    None,
                    None,
                ))
            }
            "set_fit_mode" => {
                let fit = args.get("fit").and_then(Json::as_bool).ok_or_else(|| {
                    BusError::InvalidInput {
                        reason: "missing boolean argument \"fit\"".into(),
                    }
                })?;
                self.api
                    .set_fit_mode(fit, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("fit_mode", Json::Bool(fit))]),
                    None,
                    None,
                ))
            }
            "set_slideshow" => {
                let on = args.get("on").and_then(Json::as_bool).ok_or_else(|| {
                    BusError::InvalidInput {
                        reason: "missing boolean argument \"on\"".into(),
                    }
                })?;
                self.api
                    .set_slideshow(on, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("slideshow", Json::Bool(on))]),
                    None,
                    None,
                ))
            }
            "open_gallery" => {
                let path = confine_existing(
                    Path::new(arg_str(args, "path")?),
                    &self.read_roots,
                    "viewer open-gallery",
                )?;
                let (total, index) = self
                    .api
                    .open_gallery(&path, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("total", Json::Num(total as f64)),
                        ("index", Json::Num(index as f64)),
                    ]),
                    None,
                    Some("open the previous gallery to undo".into()),
                ))
            }
            other => Err(BusError::UnknownAction {
                id: format!("image_viewer.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(no_undo("image_viewer"))
    }
}

/// Register the four high-risk adapters.
pub fn register_ttev(registry: &mut crate::bus::Registry, caps: &SuiteCapabilities) {
    registry.register(Box::new(TerminalApp::new(caps)));
    registry.register(Box::new(TaskManagerApp::new(caps)));
    registry.register(Box::new(TextEditorApp::new(caps)));
    registry.register(Box::new(ImageViewerApp::new(caps)));
}

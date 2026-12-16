//! Semantic agent API: a UI-free facade over terminal tabs for
//! agents and automation, following the suite pattern
//! (crabby-clock / crabby-clipboard / crabby-notes): explicit
//! permissions, confirmation for state-changing control actions,
//! and an audit entry for every control attempt and every
//! sensitive read, allowed or refused.
//!
//! This is the highest-risk facade in the suite, so execution is
//! shaped narrowly:
//!
//! - Default grant is read-only tab metadata. Tab titles, working
//!   directories and screen text are withheld: a title or screen
//!   can contain paths, commands and secrets.
//! - Screen text needs the separate default-off
//!   `can_read_output` grant; every such read is audited with
//!   line/character counts only, never the text itself.
//! - Starting a shell tab or running a program needs the
//!   separate default-off `can_execute` grant **and** explicit
//!   confirmation on every call, even when the host disabled
//!   confirmation for ordinary control.
//! - There is no shell-string verb and no keystroke/input verb:
//!   an agent cannot type into a shell. `run_argv` spawns one
//!   program directly on a fresh PTY tab with an argv array
//!   (execvp / CreateProcess, no shell interpretation), and
//!   known shells, interpreters and exec-wrappers are refused
//!   as the program so `bash -c ...` cannot sneak a shell
//!   string back in. That denylist is defence in depth, not a
//!   sandbox: the real gate is `can_execute` plus the user
//!   confirming the exact argv the host shows them.
//! - Audit details carry tab indexes, profile labels, program
//!   basenames and argument counts. Argument values, typed
//!   input and terminal output are never written to the audit.
//!
//! Library facade only, not a network service or MCP endpoint.

use crate::profiles::{resolve_current, Os, ProfileKind, ResolvedProfile};
use crate::session::TabSession;
use crate::tabs::TabSet;
use std::path::{Path, PathBuf};

/// Cap on screen lines returned by one output read.
pub const MAX_OUTPUT_LINES: usize = 200;
/// Cap on characters returned by one output read.
pub const MAX_OUTPUT_CHARS: usize = 64 * 1024;
/// Caps on one `run_argv` request.
pub const MAX_ARGS: usize = 64;
pub const MAX_ARG_BYTES: usize = 4096;
/// Default geometry for agent-opened tabs; the host window
/// resizes via `TabSession::poll` when it adopts the tab set.
pub const DEFAULT_COLS: usize = 80;
pub const DEFAULT_ROWS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    /// Tab count, profile kind, exited state, geometry.
    pub can_read: bool,
    /// Screen text, tab titles, working directories. Separate
    /// from `can_read` on purpose; every output read is audited.
    pub can_read_output: bool,
    /// Activate / scroll tabs. Closing a tab always confirms.
    pub can_control: bool,
    /// Open shell tabs and `run_argv`. Separate from
    /// `can_control`; always requires explicit confirmation.
    pub can_execute: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_output: false,
            can_control: false,
            can_execute: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    pub reason: String,
}

/// One shell profile and whether it resolves on this machine.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileInfo {
    pub kind: ProfileKind,
    pub label: &'static str,
    pub installed: bool,
    /// Resolved program path; empty unless `can_read_output`
    /// (paths are host detail, not needed to pick a profile).
    pub program: String,
}

/// Tab metadata. `title` and `cwd` are empty without the
/// output grant: both can leak paths and command names.
#[derive(Clone, Debug, PartialEq)]
pub struct TabSummary {
    pub index: usize,
    pub active: bool,
    pub kind: ProfileKind,
    pub label: &'static str,
    pub exited: bool,
    pub cols: usize,
    pub rows: usize,
    pub scrollback_lines: usize,
    pub title: String,
    pub cwd: String,
}

pub struct AgentApi {
    pub tabs: TabSet<TabSession>,
    pub permissions: AgentPermissions,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(tabs: TabSet<TabSession>, permissions: AgentPermissions) -> Self {
        Self {
            tabs,
            permissions,
            audit: Vec::new(),
        }
    }

    pub fn empty(permissions: AgentPermissions) -> Self {
        Self::new(TabSet::new(), permissions)
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    fn read_gate(&self) -> Result<(), String> {
        if self.permissions.can_read {
            Ok(())
        } else {
            Err("permission denied: agent may not read terminal state".into())
        }
    }

    pub fn list_profiles(&self) -> Result<Vec<ProfileInfo>, String> {
        self.read_gate()?;
        Ok(ProfileKind::all()
            .into_iter()
            .map(|kind| {
                let resolved = resolve_current(kind);
                ProfileInfo {
                    kind,
                    label: kind.label(),
                    installed: resolved.is_some(),
                    program: if self.permissions.can_read_output {
                        resolved.map(|r| r.program).unwrap_or_default()
                    } else {
                        String::new()
                    },
                }
            })
            .collect())
    }

    pub fn list_tabs(&self) -> Result<Vec<TabSummary>, String> {
        self.read_gate()?;
        let active = self.tabs.active_index();
        Ok(self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| TabSummary {
                index,
                active: index == active,
                kind: tab.kind,
                label: tab.kind.label(),
                exited: tab.exited,
                cols: tab.cols(),
                rows: tab.rows(),
                scrollback_lines: tab.scrollback_len(),
                title: if self.permissions.can_read_output {
                    tab.title()
                } else {
                    String::new()
                },
                cwd: if self.permissions.can_read_output {
                    tab.cwd.display().to_string()
                } else {
                    String::new()
                },
            })
            .collect())
    }

    /// Read the visible screen text of one tab (trailing blank
    /// cells trimmed per line). Sensitive: needs
    /// `can_read_output`, is audited either way, and the audit
    /// detail carries counts only, never the text.
    pub fn read_output(
        &mut self,
        index: usize,
        max_lines: usize,
        now: i64,
    ) -> Result<Vec<String>, String> {
        if !self.permissions.can_read_output {
            self.log(
                now,
                "read_output",
                format!("refused output read of tab {index}: no output permission"),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read terminal output".into());
        }
        let Some(tab) = self.tabs.iter().nth(index) else {
            self.log(
                now,
                "read_output",
                format!("no tab {index}"),
                false,
                "no state changed",
            );
            return Err(format!("no tab with index {index}"));
        };
        let want = max_lines.clamp(1, MAX_OUTPUT_LINES).min(tab.rows());
        let mut lines: Vec<String> = Vec::new();
        let mut chars = 0usize;
        for row in 0..want {
            let Some(cells) = tab.visible_line(tab.scroll_offset, row) else {
                continue;
            };
            let text: String = cells.iter().map(|c| c.ch).collect();
            let text = text.trim_end().to_string();
            chars += text.chars().count();
            if chars > MAX_OUTPUT_CHARS {
                break;
            }
            lines.push(text);
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        let total_chars: usize = lines.iter().map(|l| l.chars().count()).sum();
        self.log(
            now,
            "read_output",
            format!(
                "read output of tab {index} ({} lines, {total_chars} chars)",
                lines.len()
            ),
            true,
            "read-only",
        );
        Ok(lines)
    }

    /// Read one bounded page of a tab's scrollback (oldest line
    /// first; the live screen follows the scrollback). Same
    /// sensitive gate and audit discipline as
    /// [`Self::read_output`]: needs `can_read_output`, returns
    /// at most [`MAX_OUTPUT_LINES`] lines / [`MAX_OUTPUT_CHARS`]
    /// chars per call, and the audit carries counts only.
    /// Returns `(lines, total_lines)` so callers can page with
    /// `offset` instead of dumping the whole history at once.
    pub fn read_scrollback(
        &mut self,
        index: usize,
        offset: usize,
        max_lines: usize,
        now: i64,
    ) -> Result<(Vec<String>, usize), String> {
        if !self.permissions.can_read_output {
            self.log(
                now,
                "read_scrollback",
                format!("refused scrollback read of tab {index}: no output permission"),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read terminal output".into());
        }
        let Some(tab) = self.tabs.iter().nth(index) else {
            self.log(
                now,
                "read_scrollback",
                format!("no tab {index}"),
                false,
                "no state changed",
            );
            return Err(format!("no tab with index {index}"));
        };
        let all = tab.search_lines();
        let total = all.len();
        let want = max_lines.clamp(1, MAX_OUTPUT_LINES);
        let mut lines: Vec<String> = Vec::new();
        let mut chars = 0usize;
        for line in all.into_iter().skip(offset).take(want) {
            chars += line.chars().count();
            if chars > MAX_OUTPUT_CHARS && !lines.is_empty() {
                break;
            }
            lines.push(line);
        }
        let total_chars: usize = lines.iter().map(|l| l.chars().count()).sum();
        self.log(
            now,
            "read_scrollback",
            format!(
                "read scrollback of tab {index} at offset {offset} ({} of {total} lines, {total_chars} chars)",
                lines.len()
            ),
            true,
            "read-only",
        );
        Ok((lines, total))
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let p = self.permissions;
        let read_reason = if p.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let output_reason = if p.can_read_output {
            "allowed; every output read is audited".to_string()
        } else {
            "permission denied: output needs its own grant".to_string()
        };
        let control_reason = if !p.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if p.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        let execute_reason = if p.can_execute {
            "allowed with explicit confirmation on every call".to_string()
        } else {
            "permission denied: execution needs its own grant".to_string()
        };
        let info = |name, description, allowed, requires_confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation,
            reason,
        };
        vec![
            info("list_profiles", "List shell profiles and install state", p.can_read, false, read_reason.clone()),
            info("list_tabs", "List tab metadata (titles/cwd need output grant)", p.can_read, false, read_reason),
            info("read_output", "Read visible screen text of a tab (audited)", p.can_read_output, false, output_reason.clone()),
            info("activate_tab", "Make a tab active", p.can_control, p.require_confirmation, control_reason.clone()),
            info("scroll_tab", "Scroll a tab's scrollback view", p.can_control, p.require_confirmation, control_reason.clone()),
            info("close_tab", "Close a tab (ends its shell/session)", p.can_control, true, if p.can_control { "allowed with explicit confirmation on every call".into() } else { control_reason }),
            info("open_tab", "Open a new shell tab (starts a process)", p.can_execute, true, execute_reason.clone()),
            info("run_argv", "Run one program with an argv array on a new tab, no shell", p.can_execute, true, execute_reason),
            info("execute_shell_string", "Run a shell command string", false, false,
                "not available to agents: shell-string execution is never offered; use run_argv with an argv array".into()),
            info("send_input", "Type text or keys into a tab", false, false,
                "not available to agents: keystroke injection into a shell is user-only".into()),
            info("read_scrollback", "Read a bounded page of scrollback history (audited)", p.can_read_output, false, output_reason),
            info("change_settings", "Change terminal settings or profiles", false, false,
                "not available to agents: settings are user-only".into()),
        ]
    }

    fn gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if self.permissions.require_confirmation && !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    /// Gate for execution and other always-confirm verbs:
    /// confirmation is required even if the host disabled it
    /// for ordinary control.
    fn execute_gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        if !self.permissions.can_execute {
            self.log(
                now,
                action,
                "refused: no execute permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not execute programs".into());
        }
        if !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    fn always_confirm_gate(
        &mut self,
        action: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    pub fn activate_tab(&mut self, index: usize, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate("activate_tab", confirmed, now)?;
        if self.tabs.activate(index) {
            self.log(
                now,
                "activate_tab",
                format!("tab {index} active"),
                true,
                "activate another tab to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "activate_tab",
                format!("no tab {index}"),
                false,
                "no state changed",
            );
            Err(format!("no tab with index {index}"))
        }
    }

    pub fn scroll_tab(
        &mut self,
        index: usize,
        lines: isize,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("scroll_tab", confirmed, now)?;
        let found = match self.tabs.iter_mut().nth(index) {
            Some(tab) => {
                tab.scroll_by(lines);
                true
            }
            None => false,
        };
        if found {
            self.log(
                now,
                "scroll_tab",
                format!("tab {index} scrolled {lines} lines"),
                true,
                "scroll back to undo",
            );
            Ok(())
        } else {
            self.log(
                now,
                "scroll_tab",
                format!("no tab {index}"),
                false,
                "no state changed",
            );
            Err(format!("no tab with index {index}"))
        }
    }

    /// Close a tab, ending its shell/session. Always confirms.
    pub fn close_tab(&mut self, index: usize, confirmed: bool, now: i64) -> Result<(), String> {
        self.always_confirm_gate("close_tab", confirmed, now)?;
        match self.tabs.close(index) {
            Some(tab) => {
                let label = tab.kind.label();
                drop(tab);
                self.log(
                    now,
                    "close_tab",
                    format!("closed {label} tab {index}"),
                    true,
                    "the session has ended; open a new tab to replace it",
                );
                Ok(())
            }
            None => {
                self.log(
                    now,
                    "close_tab",
                    format!("no tab {index}"),
                    false,
                    "no state changed",
                );
                Err(format!("no tab with index {index}"))
            }
        }
    }

    /// Open a new interactive shell tab. Starting a process is
    /// execution: needs `can_execute` and confirmation. A
    /// profile that is not installed still opens a tab that
    /// explains that (never a silent shell substitution); the
    /// returned flag says whether the shell actually started.
    pub fn open_tab(
        &mut self,
        kind: ProfileKind,
        cwd: Option<&Path>,
        confirmed: bool,
        now: i64,
    ) -> Result<(usize, bool), String> {
        self.execute_gate("open_tab", confirmed, now)?;
        let cwd = match cwd {
            Some(dir) if dir.is_dir() => dir.to_path_buf(),
            Some(dir) => {
                self.log(
                    now,
                    "open_tab",
                    "refused: working directory is not a directory".into(),
                    false,
                    "no state changed",
                );
                return Err(format!("not a directory: {}", dir.display()));
            }
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };
        let resolved = resolve_current(kind);
        let installed = resolved.is_some();
        let tab = TabSession::spawn(kind, resolved, &cwd, DEFAULT_COLS, DEFAULT_ROWS);
        let index = self.tabs.push(tab);
        self.log(
            now,
            "open_tab",
            format!(
                "opened {} tab {index} (installed={installed})",
                kind.label()
            ),
            true,
            "close the tab to undo",
        );
        Ok((index, installed))
    }

    /// Run one program directly (argv array, no shell) on a new
    /// PTY tab. Needs `can_execute` and explicit confirmation
    /// of the exact argv on every call. Shells, interpreters
    /// and exec-wrappers are refused as `program`; argument
    /// values are never written to the audit.
    pub fn run_argv(
        &mut self,
        program: &str,
        args: &[String],
        cwd: Option<&Path>,
        confirmed: bool,
        now: i64,
    ) -> Result<usize, String> {
        self.execute_gate("run_argv", confirmed, now)?;
        if let Err(e) = validate_argv(program, args) {
            self.log(
                now,
                "run_argv",
                format!("refused argv for {}: {e}", program_basename(program)),
                false,
                "no state changed",
            );
            return Err(e);
        }
        let cwd = match cwd {
            Some(dir) if dir.is_dir() => dir.to_path_buf(),
            Some(dir) => {
                self.log(
                    now,
                    "run_argv",
                    "refused: working directory is not a directory".into(),
                    false,
                    "no state changed",
                );
                return Err(format!("not a directory: {}", dir.display()));
            }
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };
        if !crate::profiles::program_exists(program) {
            self.log(
                now,
                "run_argv",
                format!("program not found: {}", program_basename(program)),
                false,
                "no state changed",
            );
            return Err(format!("program not found: {program}"));
        }
        // The session kind is only the tab's profile label; the
        // spawned program is exactly `program` + `args`.
        let kind = ProfileKind::default_for(Os::current());
        let profile = ResolvedProfile {
            kind,
            program: program.to_string(),
            args: args.to_vec(),
        };
        let tab = TabSession::spawn(kind, Some(profile), &cwd, DEFAULT_COLS, DEFAULT_ROWS);
        let index = self.tabs.push(tab);
        self.log(
            now,
            "run_argv",
            format!(
                "ran {} with {} args on tab {index}",
                program_basename(program),
                args.len()
            ),
            true,
            "close the tab to stop it; effects of the program itself are not undoable here",
        );
        Ok(index)
    }

    /// Honest stub: shell-string execution is never offered.
    /// Audited like every other attempt.
    pub fn execute_shell_string(&mut self, _command: &str, now: i64) -> Result<(), String> {
        self.log(
            now,
            "execute_shell_string",
            "refused: shell-string execution is not available to agents".into(),
            false,
            "no state changed",
        );
        Err("not available to agents: use run_argv with an argv array".into())
    }

    /// Honest stub: keystroke injection is user-only.
    pub fn send_input(&mut self, index: usize, _text: &str, now: i64) -> Result<(), String> {
        self.log(
            now,
            "send_input",
            format!("refused input to tab {index}: keystroke injection is user-only"),
            false,
            "no state changed",
        );
        Err("not available to agents: typing into a shell is user-only".into())
    }
}

fn program_basename(program: &str) -> String {
    let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
    if base.is_empty() {
        "(empty)".into()
    } else {
        base.to_string()
    }
}

/// Programs that would turn an argv array back into a shell or
/// code string, or wrap another program. Defence in depth
/// only; see module docs.
const REFUSED_PROGRAMS: &[&str] = &[
    // shells
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "pwsh",
    "powershell",
    "cmd",
    "command",
    "wsl",
    "busybox",
    // interpreters with code-string flags
    "python",
    "python3",
    "perl",
    "ruby",
    "node",
    "deno",
    "php",
    "lua",
    "osascript",
    "cscript",
    "wscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "awk",
    "gawk",
    "mawk",
    // exec wrappers
    "env",
    "sudo",
    "doas",
    "runuser",
    "su",
    "xargs",
    "timeout",
    "nohup",
    "setsid",
    "nice",
    "ionice",
    "stdbuf",
    "chroot",
    "nsenter",
    "unshare",
    "find",
];

fn validate_argv(program: &str, args: &[String]) -> Result<(), String> {
    if program.trim().is_empty() {
        return Err("program is empty".into());
    }
    if program.contains('\0') || args.iter().any(|a| a.contains('\0')) {
        return Err("program and args must not contain NUL".into());
    }
    // The Windows ConPTY spawn builds a quoted command line;
    // refuse quotes rather than risk argument splitting there.
    #[cfg(windows)]
    if program.contains('"') || args.iter().any(|a| a.contains('"')) {
        return Err("program and args must not contain double quotes on Windows".into());
    }
    if args.len() > MAX_ARGS {
        return Err(format!("too many args (max {MAX_ARGS})"));
    }
    if program.len() > MAX_ARG_BYTES || args.iter().any(|a| a.len() > MAX_ARG_BYTES) {
        return Err(format!("program/arg too long (max {MAX_ARG_BYTES} bytes)"));
    }
    let base = program_basename(program).to_ascii_lowercase();
    let stem = base.strip_suffix(".exe").unwrap_or(&base);
    // Versioned interpreters (python3.12) count as the stem.
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if REFUSED_PROGRAMS.contains(&stem) || REFUSED_PROGRAMS.contains(&base.as_str()) {
        return Err(format!(
            "refusing to run {base}: shells, interpreters and exec-wrappers are not agent-runnable"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing_profile_tab() -> TabSet<TabSession> {
        // `None` resolved profile: a tab that explains the shell
        // is not installed. No process is spawned in tests.
        let mut tabs = TabSet::new();
        tabs.push(TabSession::spawn(
            ProfileKind::Bash,
            None,
            Path::new("."),
            DEFAULT_COLS,
            DEFAULT_ROWS,
        ));
        tabs
    }

    #[test]
    fn default_grant_is_read_only_metadata() {
        let mut api = AgentApi::new(missing_profile_tab(), AgentPermissions::default());
        let now = 1_700_000_100;
        let tabs = api.list_tabs().unwrap();
        assert_eq!(tabs.len(), 1);
        assert!(tabs[0].title.is_empty() && tabs[0].cwd.is_empty());
        assert_eq!(api.list_profiles().unwrap().len(), 2);
        assert!(api.read_output(0, 10, now).is_err());
        assert!(api.activate_tab(0, true, now).is_err());
        assert!(api.close_tab(0, true, now).is_err());
        assert!(api.open_tab(ProfileKind::Bash, None, true, now).is_err());
        assert!(api
            .run_argv("echo", &["hi".into()], None, true, now)
            .is_err());
        assert_eq!(api.audit().len(), 5);
        assert!(api.audit().iter().all(|e| !e.ok));
    }

    #[test]
    fn output_read_audited_without_text_in_detail() {
        let perms = AgentPermissions {
            can_read_output: true,
            ..Default::default()
        };
        let mut api = AgentApi::new(missing_profile_tab(), perms);
        let now = 1_700_000_100;
        let lines = api.read_output(0, 10, now).unwrap();
        assert!(lines.iter().any(|l| l.contains("not installed")));
        assert_eq!(api.audit().len(), 1);
        assert!(api.audit()[0].ok);
        assert!(!api.audit()[0].detail.contains("not installed"));
        assert!(api.read_output(9, 10, now).is_err());
    }

    #[test]
    fn execute_needs_grant_and_confirmation_every_time() {
        // Even with confirmation disabled for ordinary control,
        // execution and tab close still demand it.
        let perms = AgentPermissions {
            can_control: true,
            can_execute: true,
            require_confirmation: false,
            ..Default::default()
        };
        let mut api = AgentApi::new(missing_profile_tab(), perms);
        let now = 1_700_000_100;
        assert!(api.run_argv("echo", &[], None, false, now).is_err());
        assert!(api.open_tab(ProfileKind::Bash, None, false, now).is_err());
        assert!(api.close_tab(0, false, now).is_err());
        api.activate_tab(0, false, now).unwrap();
        api.close_tab(0, true, now).unwrap();
        assert!(api.list_tabs().unwrap().is_empty());
    }

    #[test]
    fn shell_strings_and_wrappers_refused() {
        let perms = AgentPermissions {
            can_execute: true,
            ..Default::default()
        };
        let mut api = AgentApi::empty(perms);
        let now = 1_700_000_100;
        for (prog, args) in [
            ("bash", vec!["-c".to_string(), "id".to_string()]),
            ("/bin/sh", vec!["-c".to_string(), "id".to_string()]),
            (
                "powershell.exe",
                vec!["-Command".to_string(), "id".to_string()],
            ),
            ("python3.12", vec!["-c".to_string(), "print(1)".to_string()]),
            ("env", vec!["bash".to_string()]),
            ("sudo", vec!["id".to_string()]),
            ("", vec![]),
            ("echo", vec!["a\0b".to_string()]),
        ] {
            assert!(
                api.run_argv(prog, &args, None, true, now).is_err(),
                "{prog}"
            );
        }
        assert!(api.execute_shell_string("rm -rf /", now).is_err());
        assert!(api.send_input(0, "id\n", now).is_err());
        // Audit never carries the refused command text.
        assert!(api.audit().iter().all(|e| !e.detail.contains("rm -rf")));
        assert!(api.list_tabs().unwrap().is_empty());
    }

    #[test]
    fn run_argv_spawns_directly_and_audits_counts_only() {
        let perms = AgentPermissions {
            can_execute: true,
            ..Default::default()
        };
        let mut api = AgentApi::empty(perms);
        let now = 1_700_000_100;
        // The test binary itself with --list: a real argv spawn
        // that exits on its own, on every platform.
        let exe = std::env::current_exe().unwrap();
        let secret = "secret-token-xyz";
        let index = api
            .run_argv(
                exe.to_str().unwrap(),
                &["--list".into(), secret.into()],
                None,
                true,
                now,
            )
            .unwrap();
        assert_eq!(index, 0);
        assert_eq!(api.list_tabs().unwrap().len(), 1);
        let entry = api.audit().last().unwrap();
        assert!(entry.ok && entry.detail.contains("2 args"));
        assert!(!entry.detail.contains(secret));
        // Unknown program is refused before spawning a tab.
        assert!(api
            .run_argv("crabby-no-such-program-xyz", &[], None, true, now)
            .is_err());
        assert_eq!(api.list_tabs().unwrap().len(), 1);
    }

    #[test]
    fn actions_catalog_marks_unavailable_verbs() {
        let api = AgentApi::empty(AgentPermissions::default());
        let actions = api.actions();
        let find = |name: &str| actions.iter().find(|a| a.name == name).unwrap();
        assert!(find("list_tabs").allowed);
        assert!(!find("read_output").allowed);
        assert!(!find("run_argv").allowed && find("run_argv").requires_confirmation);
        assert!(!find("execute_shell_string").allowed);
        assert!(!find("send_input").allowed);
    }

    #[test]
    fn scrollback_read_is_bounded_paged_and_gated() {
        let now = 1_700_000_100;
        let mut denied = AgentApi::new(missing_profile_tab(), AgentPermissions::default());
        assert!(denied.read_scrollback(0, 0, 10, now).is_err());
        let perms = AgentPermissions {
            can_read_output: true,
            ..Default::default()
        };
        let mut api = AgentApi::new(missing_profile_tab(), perms);
        let (page, total) = api.read_scrollback(0, 0, 2, now).unwrap();
        assert_eq!(page.len(), 2);
        assert!(total >= page.len());
        let (rest, total2) = api.read_scrollback(0, 2, usize::MAX, now).unwrap();
        assert_eq!(total, total2);
        assert!(rest.len() <= MAX_OUTPUT_LINES);
        assert!(api.read_scrollback(9, 0, 10, now).is_err());
        // Audit carries counts, never scrollback text.
        assert!(api
            .audit()
            .iter()
            .all(|e| !e.detail.contains("not installed")));
    }
}

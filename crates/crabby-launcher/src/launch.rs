//! Launch plans: an app entry plus optional extra arguments,
//! validated into an argv vector that is spawned directly with
//! `std::process::Command`. There is no shell anywhere in the
//! path, so shell metacharacters in names or arguments are inert
//! data, and a plan can be shown to the user (or an agent's
//! caller) for confirmation before anything runs.

use crate::registry::AppEntry;

/// A validated, ready-to-spawn launch.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchPlan {
    pub app_id: String,
    pub app_name: String,
    pub program: String,
    pub args: Vec<String>,
    /// Working directory to start in (from a parsed `.lnk`),
    /// applied with `Command::current_dir`; `None` inherits.
    pub working_dir: Option<String>,
    /// App asked for a terminal (freedesktop `Terminal=true`).
    /// The executor wraps it in `$TERMINAL -e` when set; without
    /// a known terminal it spawns directly and says so.
    pub needs_terminal: bool,
}

impl LaunchPlan {
    /// Display form (quoted where needed). Never re-parsed.
    pub fn display(&self) -> String {
        let mut parts = vec![quote(&self.program)];
        parts.extend(self.args.iter().map(|a| quote(a)));
        let mut out = parts.join(" ");
        if let Some(dir) = &self.working_dir {
            out.push_str(&format!(" (working directory {})", quote(dir)));
        }
        out
    }

    /// Full argv including the program.
    pub fn argv(&self) -> Vec<String> {
        let mut v = vec![self.program.clone()];
        v.extend(self.args.iter().cloned());
        v
    }
}

fn quote(s: &str) -> String {
    if s.is_empty() || s.chars().any(|c| c.is_whitespace() || c == '"') {
        format!("\"{}\"", s.replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// Programs that are shells. A discovered entry pointing at a
/// shell with a `-c` style payload is refused: the launcher
/// spawns apps, it does not evaluate command strings. (A plain
/// interactive shell entry without command payload is fine, for
/// example a terminal profile.)
fn is_shell_program(program: &str) -> bool {
    let base = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    matches!(
        base,
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "cmd" | "powershell" | "pwsh"
    )
}

fn has_shell_payload(args: &[String]) -> bool {
    args.iter().any(|a| {
        matches!(
            a.to_ascii_lowercase().as_str(),
            "-c" | "/c" | "-command" | "--command" | "-encodedcommand"
        )
    })
}

/// Build a launch plan for an entry, appending `extra_args`.
/// Refuses, with a human-readable reason:
/// - entries marked not launchable (unparsed `.lnk`, a parsed
///   `.lnk` whose target needs the OS handler / elevation, URL
///   shortcuts),
/// - empty argv / empty program,
/// - URL-looking programs (those belong to the OS URL handler),
/// - shell programs carrying a command payload.
pub fn plan_for(app: &AppEntry, extra_args: &[String]) -> Result<LaunchPlan, String> {
    if !app.launchable {
        return Err(if app.note.is_empty() {
            format!("{} is not launchable from the launcher", app.name)
        } else {
            format!("{}: {}", app.name, app.note)
        });
    }
    let Some(program) = app.argv.first() else {
        return Err(format!("{} has no program to launch", app.name));
    };
    if program.trim().is_empty() {
        return Err(format!("{} has an empty program", app.name));
    }
    if program.contains("://") {
        return Err(format!(
            "{} is a web shortcut; it opens through the OS URL handler",
            app.name
        ));
    }
    let mut args: Vec<String> = app.argv[1..].to_vec();
    args.extend(extra_args.iter().cloned());
    if is_shell_program(program) && has_shell_payload(&args) {
        return Err(format!(
            "refusing to launch {}: shell command payloads are not spawned by the launcher",
            app.name
        ));
    }
    let working_dir = match &app.working_dir {
        Some(dir) if dir.trim().is_empty() || dir.contains('\0') => {
            return Err(format!("{} has an invalid working directory", app.name));
        }
        other => other.clone(),
    };
    Ok(LaunchPlan {
        app_id: app.id.clone(),
        app_name: app.name.clone(),
        program: program.clone(),
        args,
        working_dir,
        needs_terminal: app.terminal,
    })
}

/// Outcome of executing a plan.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchOutcome {
    pub pid: Option<u32>,
    /// How it was spawned (direct, or wrapped in a terminal).
    pub how: String,
}

/// Spawn a plan directly (no shell). Terminal apps are wrapped
/// in `$TERMINAL -e <argv>` when `TERMINAL` is set; otherwise
/// they spawn directly, which the outcome states honestly.
pub fn execute(plan: &LaunchPlan) -> Result<LaunchOutcome, String> {
    if plan.needs_terminal {
        if let Ok(term) = std::env::var("TERMINAL") {
            if !term.trim().is_empty() {
                let mut cmd = std::process::Command::new(&term);
                cmd.arg("-e").arg(&plan.program).args(&plan.args);
                if let Some(dir) = &plan.working_dir {
                    cmd.current_dir(dir);
                }
                let child = cmd
                    .spawn()
                    .map_err(|e| format!("could not launch {} in {term}: {e}", plan.app_name))?;
                return Ok(LaunchOutcome {
                    pid: Some(child.id()),
                    how: format!("spawned in terminal {term}"),
                });
            }
        }
    }
    let mut cmd = std::process::Command::new(&plan.program);
    cmd.args(&plan.args);
    if let Some(dir) = &plan.working_dir {
        cmd.current_dir(dir);
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("could not launch {} ({}): {e}", plan.app_name, plan.program))?;
    Ok(LaunchOutcome {
        pid: Some(child.id()),
        how: match (&plan.working_dir, plan.needs_terminal) {
            (Some(dir), true) => {
                format!("spawned directly in {dir} (no TERMINAL set for this terminal app)")
            }
            (Some(dir), false) => format!("spawned directly in {dir}, no shell"),
            (None, true) => "spawned directly (no TERMINAL set for this terminal app)".into(),
            (None, false) => "spawned directly, no shell".into(),
        },
    })
}

/// Program basename used for running-process matching: path and
/// `.exe` stripped, lower-cased. Linux `comm` truncates to 15
/// chars, so matching also accepts that truncation.
pub fn program_basename(program: &str) -> String {
    let base = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    base.strip_suffix(".exe").unwrap_or(&base).to_string()
}

/// Which registry apps are running, given live process names
/// (basenames). Pure, so it is testable on every platform; the
/// caller supplies names from `/proc` on Linux. An app matches
/// when a process name equals its program basename (or its
/// 15-char `comm` truncation). URL/empty argv never matches.
pub fn running_ids_from_process_names<'a>(
    entries: impl IntoIterator<Item = &'a AppEntry>,
    process_names: &[String],
) -> std::collections::HashSet<String> {
    let names: std::collections::HashSet<String> =
        process_names.iter().map(|n| program_basename(n)).collect();
    entries
        .into_iter()
        .filter(|e| match e.program() {
            Some(prog) if !prog.contains("://") => {
                let base = program_basename(prog);
                // Linux comm truncates to 15 *bytes*; slice on a
                // char boundary so a multibyte basename cannot
                // panic here.
                let truncated = if base.len() > 15 {
                    let mut end = 15;
                    while !base.is_char_boundary(end) {
                        end -= 1;
                    }
                    Some(&base[..end])
                } else {
                    None
                };
                names.contains(&base) || truncated.map(|t| names.contains(t)).unwrap_or(false)
            }
            _ => false,
        })
        .map(|e| e.id.clone())
        .collect()
}

/// Live process basenames on Linux via `/proc/<pid>/comm`.
/// Other platforms return empty: there the running indicator
/// reflects apps launched from this launcher session only
/// (stated in the launcher help/status, not hidden).
pub fn live_process_names() -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/proc") {
            for e in rd.flatten() {
                let name = e.file_name();
                let Some(name) = name.to_str() else { continue };
                if !name.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                if let Ok(comm) = std::fs::read_to_string(e.path().join("comm")) {
                    let comm = comm.trim();
                    if !comm.is_empty() {
                        out.push(comm.to_string());
                    }
                }
            }
        }
        out
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{AppSource, Category, IconGlyph, Registry};

    fn entry(argv: Vec<&str>, launchable: bool) -> AppEntry {
        AppEntry {
            id: "desktop:test".into(),
            name: "Test App".into(),
            description: String::new(),
            category: Category::Other,
            keywords: String::new(),
            argv: argv.into_iter().map(|s| s.to_string()).collect(),
            working_dir: None,
            icon: IconGlyph::Generic,
            icon_name: String::new(),
            source: AppSource::DesktopFile,
            terminal: false,
            launchable,
            note: String::new(),
        }
    }

    #[test]
    fn plan_argv_no_shell() {
        let reg = Registry::with_suite();
        let files = reg.get("suite:files").unwrap();
        let plan = plan_for(files, &["/tmp/my folder".to_string()]).unwrap();
        assert_eq!(plan.program, "crabbyfiles");
        assert_eq!(plan.args, vec!["/tmp/my folder"]);
        assert_eq!(plan.display(), "crabbyfiles \"/tmp/my folder\"");
        // Metacharacters stay inert argv data.
        let plan = plan_for(files, &["; rm -rf /".to_string()]).unwrap();
        assert_eq!(plan.args, vec!["; rm -rf /"]);
    }

    #[test]
    fn running_match_by_basename_and_comm_truncation() {
        let reg = Registry::with_suite();
        let names = vec![
            "crabbyfiles".to_string(),
            "/usr/bin/crabby-terminal".to_string(),
            "firefox".to_string(),
        ];
        let running = running_ids_from_process_names(reg.apps.iter(), &names);
        assert!(running.contains("suite:files"));
        assert!(running.contains("suite:terminal"));
        assert!(!running.contains("suite:browser"));
        assert_eq!(program_basename("C:\\Apps\\CrabbyFiles.EXE"), "crabbyfiles");
        // 15-char comm truncation of a longer program name.
        let long = entry(vec!["crabby-notifications"], true);
        let names = vec!["crabby-notifica".to_string()];
        assert!(running_ids_from_process_names([&long], &names).contains("desktop:test"));
        // Multibyte basename longer than 15 bytes: no panic,
        // boundary-truncated comm name still matches.
        let multi = entry(
            vec!["\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}"],
            true,
        );
        let names = vec!["\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}".to_string()];
        assert!(running_ids_from_process_names([&multi], &names).contains("desktop:test"));
        // Settings and Shell share the crabby-shell binary: both
        // light up, which is honest (same process).
        let names = vec!["crabby-shell".to_string()];
        let running = running_ids_from_process_names(reg.apps.iter(), &names);
        assert!(running.contains("suite:shell") && running.contains("suite:settings"));
    }

    #[test]
    fn plan_carries_working_directory() {
        let mut e = entry(vec!["C:\\Apps\\tool.exe", "--safe"], true);
        e.working_dir = Some("C:\\Apps".into());
        let plan = plan_for(&e, &[]).unwrap();
        assert_eq!(plan.working_dir.as_deref(), Some("C:\\Apps"));
        assert!(plan.display().contains("working directory"));
        // Blank working directory is refused, not silently ignored.
        e.working_dir = Some("  ".into());
        assert!(plan_for(&e, &[]).is_err());
    }

    #[test]
    fn plan_refusals() {
        assert!(plan_for(&entry(vec![], false), &[]).is_err());
        assert!(plan_for(&entry(vec!["https://example.com"], true), &[]).is_err());
        assert!(plan_for(&entry(vec!["/bin/sh", "-c", "echo hi"], true), &[]).is_err());
        assert!(plan_for(&entry(vec!["cmd.exe", "/c", "dir"], true), &[]).is_err());
        // Interactive shell without payload is allowed.
        assert!(plan_for(&entry(vec!["/bin/bash"], true), &[]).is_ok());
        // Extra args cannot smuggle a shell payload either.
        assert!(plan_for(
            &entry(vec!["bash"], true),
            &["-c".to_string(), "id".to_string()]
        )
        .is_err());
    }
}

//! Host-leg executors (shell-next28): the first real host
//! legs behind the shell-next27 panels. Six legs execute for
//! real where that is provable offline, and refuse honestly
//! where the host service is absent:
//!
//! 1. State repair: integrity scan of the actual guarded
//!    panel state files in a scoped directory, schema-version
//!    detection, rename-aside quarantine execution (never
//!    deletes), migration execution for known schema bumps
//!    (legacy/non-canonical files rewritten to the canonical
//!    current schema), per-surface reset-to-default execution
//!    with a backup-before-repair copy, journal entries.
//! 2. Diagnostics probes (read-only): an allowlisted fixed
//!    set only — `/proc` and sysfs facts, environment
//!    presence (values redacted), D-Bus socket presence
//!    (stat only; a socket is not proof a name is owned), and
//!    two fixed-argv version/status commands resolved from
//!    fixed system paths, run without a shell, with a
//!    timeout, an output cap and redaction. An absent service
//!    is reported unavailable, never fake-healthy.
//! 3. Layout apply: export of the layout panel state files
//!    to a bundle, diff preview (counts and changed pref
//!    keys only), apply execution with a backup-before-apply
//!    copy and a rollback execution that restores the backup.
//! 4. Measured performance: a local measurement harness for
//!    panel state parse/serialize, scoped state load/save and
//!    search-corpus queries, with labelled methodology,
//!    percentile reporting and budget comparison against the
//!    perf-budget panel. Measured on this host, local only,
//!    no telemetry.
//! 5. Extension verification: offline manifest signature
//!    structure and checksum-chain verification (hash of the
//!    manifest and of every declared file), trust states,
//!    a capability grant ledger that records host decisions,
//!    and revocation-list handling. The checksum is FNV-1a
//!    structure/checksum evidence, explicitly not a
//!    cryptographic signature; nothing executes third-party
//!    code and a recorded grant enforces nothing by itself.
//! 6. Guest session isolation: per-user state-directory
//!    isolation proof in a scoped users root, shared-device
//!    rule enforcement in the model, and guest sign-out wipe
//!    execution inside the scoped guest directory only. No
//!    credential is handled anywhere here.
//!
//! Safety: executors only touch a scoped shell state
//! directory (absolute, no parent components, symlinked
//! components refused). Destructive operations (quarantine,
//! migrate, reset, layout apply/rollback, grant recording,
//! guest wipe) require a confirm token bound to the hash of
//! the exact plan that was shown; a changed plan invalidates
//! the token. Repair/layout/reset copy a backup first and
//! quarantine renames aside — user files are never deleted
//! (the guest wipe deletes only regular `.txt` state files
//! directly inside the scoped guest directory, which is the
//! documented purpose of a guest wipe, and refuses symlinks
//! and subdirectories). Probes are a fixed argv allowlist,
//! no shell, timeouts, output caps, redaction. Agent verbs
//! are assess-only: an agent cannot execute probes, repairs,
//! resets, applies, wipes or grant capabilities, and no
//! credential/unlock/power-execute/extension-execute verb
//! exists. Journal entries carry counts and module names
//! only — never contents, paths outside the scope, or
//! secrets.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use crate::settings_applet_backends::write_atomic_0600;
use crate::shell_panels::{PanelKind, PanelState, EXTENSION_CAPABILITIES};

/// Current panel state schema. Files with an explicit
/// `schema=N` header below this, and legacy files with no
/// header that parse but are not in canonical form, are
/// migration-available; a header above this is a future
/// schema and is refused, never guessed at.
pub const CURRENT_SCHEMA: u32 = 2;
const MAX_STATE_BYTES: u64 = 1024 * 1024;
pub const JOURNAL_FILE: &str = "host_exec_journal.txt";

/// FNV-1a 64-bit, hex. Structure/checksum evidence and plan
/// binding only — never presented as a cryptographic hash.
pub fn hash_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Confirm token bound to a plan hash: executing requires
/// presenting the token for the exact plan that was shown.
pub fn confirm_token(plan_hash: &str) -> String {
    format!(
        "confirm-{}",
        hash_hex(format!("crabby-hostexec-confirm:{plan_hash}").as_bytes())
    )
}

fn check_token(plan_hash: &str, token: &str, what: &str) -> Result<(), String> {
    if token == confirm_token(plan_hash) {
        Ok(())
    } else {
        Err(format!(
            "{what} refused: confirm token does not match the current plan hash; re-run the plan/scan and confirm the plan that is shown"
        ))
    }
}

/// Validate a scoped executor directory: absolute, no parent
/// components, no symlinked existing component. This is the
/// only tree an executor may touch.
pub fn scoped_dir(dir: &Path) -> Result<PathBuf, String> {
    if !dir.is_absolute() {
        return Err(format!(
            "scoped dir refused: {} is not absolute",
            dir.display()
        ));
    }
    if dir.components().any(|c| c == Component::ParentDir) {
        return Err("scoped dir refused: parent-directory component".into());
    }
    let mut cur = PathBuf::new();
    for comp in dir.components() {
        cur.push(comp.as_os_str());
        if let Ok(md) = std::fs::symlink_metadata(&cur) {
            if md.file_type().is_symlink() {
                return Err(format!(
                    "scoped dir refused: {} is a symlink",
                    cur.display()
                ));
            }
            if !md.is_dir() {
                return Err(format!(
                    "scoped dir refused: {} is not a directory",
                    cur.display()
                ));
            }
        }
    }
    Ok(dir.to_path_buf())
}

fn ensure_dir(dir: &Path) -> Result<(), String> {
    scoped_dir(dir)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    scoped_dir(dir)?;
    Ok(())
}

fn sanitize(detail: &str) -> String {
    detail
        .chars()
        .map(|c| if c.is_control() || c == '|' { ' ' } else { c })
        .take(200)
        .collect()
}

/// Append a redacted journal entry (counts/module names
/// only) to the scoped journal, 0600.
pub fn journal(dir: &Path, leg: &str, action: &str, detail: &str, now: i64) {
    let path = dir.join(JOURNAL_FILE);
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    // Bounded journal: keep the newest 400 lines.
    let mut lines: Vec<&str> = existing.lines().collect();
    if lines.len() > 400 {
        lines.drain(..lines.len() - 400);
    }
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&format!("{now}|{leg}|{action}|{}\n", sanitize(detail)));
    let _ = write_atomic_0600(&path, &text);
}

/// Last journal entry per leg, for panel cards. Counts and
/// module names only (that is all the journal ever holds).
pub fn journal_tail(dir: &Path, leg: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(JOURNAL_FILE)).ok()?;
    text.lines()
        .rev()
        .find(|l| l.split('|').nth(1) == Some(leg))
        .map(|l| {
            let p: Vec<&str> = l.splitn(4, '|').collect();
            format!("{} {} (at {})", p[2], p.get(3).copied().unwrap_or(""), p[0])
        })
}

fn read_scoped_file(path: &Path) -> Result<Option<String>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(md) => {
            if md.file_type().is_symlink() {
                return Err("symlink-refused".into());
            }
            if !md.is_file() {
                return Err("not-a-regular-file".into());
            }
            if md.len() > MAX_STATE_BYTES {
                return Err("oversize".into());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("stat failed: {e}")),
    }
    std::fs::read_to_string(path)
        .map(Some)
        .map_err(|e| format!("read failed: {e}"))
}

fn backup_copy(dir: &Path, backup_name: &str, file_name: &str, text: &str) -> Result<(), String> {
    let backup_dir = dir.join("backups").join(backup_name);
    ensure_dir(&backup_dir)?;
    write_atomic_0600(&backup_dir.join(file_name), text)
}

// ------------------------------------------------------------ leg 1: state repair

/// Every panel kind whose guarded state file the repair leg
/// knows how to scan.
pub fn all_panel_kinds() -> Vec<PanelKind> {
    use PanelKind::*;
    vec![
        Widgets,
        Clipboard,
        Emoji,
        Snip,
        TaskView,
        QuickEdit,
        Share,
        Greeter,
        PrintQueue,
        Flyout,
        DesktopMenu,
        Oobe,
        StartRecs,
        TrayOverflow,
        NotifGroups,
        SearchProviders,
        SessionPower,
        WindowRules,
        InputMethod,
        LayoutBackup,
        Kiosk,
        Diagnostics,
        A11yShortcuts,
        Extensions,
        HostLegs,
        StateRepair,
        Consistency,
        PerfBudget,
        GuestSession,
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub module: String,
    pub status: &'static str,
    pub schema: u32,
    pub bytes: usize,
    pub hash: String,
}

pub struct ScanReport {
    pub findings: Vec<Finding>,
    pub unknown_files: usize,
    pub plan_hash: String,
}

impl ScanReport {
    pub fn count(&self, status: &str) -> usize {
        self.findings.iter().filter(|f| f.status == status).count()
    }
    pub fn rows(&self) -> Vec<String> {
        let mut out = vec![format!(
            "scan:executed; {} files: {} ok, {} migration, {} corrupt, {} missing, {} future/refused/unknown",
            self.findings.len(),
            self.count("ok"),
            self.count("migration-available"),
            self.count("corrupt"),
            self.count("missing"),
            self.count("future-schema")
                + self.count("symlink-refused")
                + self.count("oversize")
                + self.count("not-a-regular-file")
                + self.unknown_files
        )];
        for f in &self.findings {
            if f.status != "ok" && f.status != "missing" {
                out.push(format!(
                    "finding:{}:schema v{}:{}:{} byte(s)",
                    f.module, f.schema, f.status, f.bytes
                ));
            }
        }
        out.push(format!("plan_hash:{}", self.plan_hash));
        out.push(format!(
            "confirm_token:{} (bound to this scan; quarantine renames aside and never deletes, migration rewrites canonical current schema, backup copy first)",
            confirm_token(&self.plan_hash)
        ));
        out
    }
}

fn detect_schema(text: &str) -> Option<u32> {
    text.lines().next().and_then(|first| {
        first
            .trim()
            .strip_prefix("schema=")
            .and_then(|v| v.trim().parse::<u32>().ok())
    })
}

/// Real integrity scan of the actual panel state files in a
/// scoped directory. Read-only.
pub fn scan_state_dir(dir: &Path) -> Result<ScanReport, String> {
    let dir = scoped_dir(dir)?;
    let mut findings = Vec::new();
    let mut known_names: Vec<String> = Vec::new();
    for kind in all_panel_kinds() {
        let module = kind.module().to_string();
        let file_name = format!("{module}.txt");
        known_names.push(file_name.clone());
        let path = dir.join(&file_name);
        let finding = match read_scoped_file(&path) {
            Ok(None) => Finding {
                module,
                status: "missing",
                schema: 0,
                bytes: 0,
                hash: hash_hex(b""),
            },
            Err(status) => Finding {
                module,
                status: match status.as_str() {
                    "symlink-refused" => "symlink-refused",
                    "oversize" => "oversize",
                    _ => "not-a-regular-file",
                },
                schema: 0,
                bytes: 0,
                hash: hash_hex(status.as_bytes()),
            },
            Ok(Some(text)) => {
                let explicit = detect_schema(&text);
                let schema = explicit.unwrap_or(1);
                let body = match explicit {
                    Some(_) => text
                        .split_once('\n')
                        .map(|(_, rest)| rest.to_string())
                        .unwrap_or_default(),
                    None => text.clone(),
                };
                let status = if schema > CURRENT_SCHEMA {
                    "future-schema"
                } else {
                    match PanelState::parse_checked(kind, &body) {
                        Ok(parsed) => {
                            let canonical = parsed.to_text_for(kind);
                            if explicit == Some(CURRENT_SCHEMA)
                                || (explicit.is_none() && body.trim_end() == canonical.trim_end())
                            {
                                "ok"
                            } else {
                                "migration-available"
                            }
                        }
                        Err(_) => "corrupt",
                    }
                };
                Finding {
                    module,
                    status,
                    schema,
                    bytes: text.len(),
                    hash: hash_hex(text.as_bytes()),
                }
            }
        };
        findings.push(finding);
    }
    let mut unknown_files = 0usize;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".txt")
                && !known_names.contains(&name)
                && name != JOURNAL_FILE
                && !name.contains(".quarantine-")
            {
                unknown_files += 1;
            }
        }
    }
    let plan = findings
        .iter()
        .map(|f| format!("{}:{}:{}:{}", f.module, f.status, f.schema, f.hash))
        .collect::<Vec<_>>()
        .join(";");
    Ok(ScanReport {
        findings,
        unknown_files,
        plan_hash: hash_hex(plan.as_bytes()),
    })
}

/// Execute the repair plan from a scan: quarantine corrupt
/// files rename-aside (never delete), migrate
/// migration-available files to canonical current schema,
/// backup copy of every touched file first. Future-schema
/// and refused files are left exactly as they are.
pub fn execute_repair(dir: &Path, token: &str, now: i64) -> Result<Vec<String>, String> {
    let dir = scoped_dir(dir)?;
    let scan = scan_state_dir(&dir)?;
    check_token(&scan.plan_hash, token, "state repair execute")?;
    let backup_name = format!("repair-{now}");
    let mut quarantined = 0usize;
    let mut migrated = 0usize;
    let mut rows = Vec::new();
    for kind in all_panel_kinds() {
        let module = kind.module();
        let Some(f) = scan.findings.iter().find(|f| f.module == module) else {
            continue;
        };
        let path = dir.join(format!("{module}.txt"));
        match f.status {
            "corrupt" => {
                let text = read_scoped_file(&path)?.unwrap_or_default();
                backup_copy(&dir, &backup_name, &format!("{module}.txt"), &text)?;
                let aside = dir.join(format!("{module}.txt.quarantine-{now}"));
                if aside.exists() {
                    return Err(format!(
                        "quarantine refused: {} already exists; nothing overwritten",
                        aside.display()
                    ));
                }
                std::fs::rename(&path, &aside)
                    .map_err(|e| format!("quarantine rename failed for {module}: {e}"))?;
                quarantined += 1;
                rows.push(format!(
                    "quarantined:{module}:renamed aside to {module}.txt.quarantine-{now} (never deleted, backup copy kept)"
                ));
            }
            "migration-available" => {
                let text = read_scoped_file(&path)?.unwrap_or_default();
                backup_copy(&dir, &backup_name, &format!("{module}.txt"), &text)?;
                let body = match detect_schema(&text) {
                    Some(_) => text
                        .split_once('\n')
                        .map(|(_, rest)| rest.to_string())
                        .unwrap_or_default(),
                    None => text.clone(),
                };
                let parsed = PanelState::parse_checked(kind, &body)
                    .map_err(|e| format!("migration refused for {module}: {e}"))?;
                write_atomic_0600(&path, &format!("{}\n", parsed.to_text_for(kind)))?;
                migrated += 1;
                rows.push(format!(
                    "migrated:{module}:schema v{} to canonical current schema (backup copy kept)",
                    f.schema
                ));
            }
            _ => {}
        }
    }
    journal(
        &dir,
        "staterepair",
        "execute",
        &format!("quarantined {quarantined}, migrated {migrated}, backup {backup_name}"),
        now,
    );
    rows.insert(
        0,
        format!(
            "repair:executed in scoped state dir; quarantined {quarantined}, migrated {migrated}, backup backups/{backup_name}; ok/missing/future-schema/refused files untouched"
        ),
    );
    Ok(rows)
}

/// Plan hash for resetting one surface to defaults.
pub fn reset_plan(dir: &Path, module: &str) -> Result<(PanelKind, String), String> {
    let dir = scoped_dir(dir)?;
    let kind = all_panel_kinds()
        .into_iter()
        .find(|k| k.module() == module)
        .ok_or_else(|| format!("reset refused: unknown state module {module:?}"))?;
    let current = read_scoped_file(&dir.join(format!("{module}.txt")))
        .unwrap_or(None)
        .unwrap_or_default();
    Ok((
        kind,
        hash_hex(format!("reset:{module}:{}", hash_hex(current.as_bytes())).as_bytes()),
    ))
}

/// Reset one surface to defaults: backup copy first, then
/// the canonical default state. Token bound to the reset
/// plan (module + current file hash).
pub fn execute_reset(
    dir: &Path,
    module: &str,
    token: &str,
    now: i64,
) -> Result<Vec<String>, String> {
    let dir = scoped_dir(dir)?;
    let (kind, plan_hash) = reset_plan(&dir, module)?;
    check_token(&plan_hash, token, "state reset execute")?;
    let path = dir.join(format!("{module}.txt"));
    let backup_name = format!("reset-{now}");
    if let Ok(Some(text)) = read_scoped_file(&path) {
        backup_copy(&dir, &backup_name, &format!("{module}.txt"), &text)?;
    }
    let default = PanelState::default_for(kind);
    write_atomic_0600(&path, &format!("{}\n", default.to_text_for(kind)))?;
    journal(
        &dir,
        "staterepair",
        "reset",
        &format!("{module} reset to defaults, backup {backup_name}"),
        now,
    );
    Ok(vec![format!(
        "reset:executed for {module}; defaults written (0600), previous state kept in backups/{backup_name}; nothing deleted"
    )])
}

// ------------------------------------------------------------ leg 2: diagnostics probes

/// The complete probe allowlist. Nothing outside this list
/// can run; commands are fixed argv from fixed system paths,
/// never a shell, never caller-supplied.
pub const PROBE_ALLOWLIST: &[&str] = &[
    "proc:kernel-release (/proc/sys/kernel/osrelease)",
    "proc:uptime (/proc/uptime)",
    "proc:memory-total (/proc/meminfo MemTotal line)",
    "proc:load-average (/proc/loadavg)",
    "sysfs:power-supplies (count of /sys/class/power_supply entries)",
    "env:wayland-display (presence only, value redacted)",
    "env:display (presence only, value redacted)",
    "env:dbus-session-bus (presence only, value redacted)",
    "dbus:system-bus-socket (stat /run/dbus/system_bus_socket)",
    "dbus:session-bus-socket (stat of the unix:path from the environment; socket presence is not proof a name is owned)",
    "command:lpstat -r (fixed argv, fixed system paths)",
    "command:systemctl --version (fixed argv, fixed system paths)",
];

#[derive(Clone, Debug)]
pub struct ProbeOutcome {
    pub id: &'static str,
    pub status: &'static str, // available | unavailable | degraded
    pub detail: String,
    pub micros: u128,
}

impl ProbeOutcome {
    pub fn row(&self) -> String {
        format!(
            "probe:{}:{}:{} ({} us, measured)",
            self.id, self.status, self.detail, self.micros
        )
    }
}

fn redact(text: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut out = text.to_string();
    if home.len() > 2 {
        out = out.replace(&home, "<home>");
    }
    out.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(160)
        .collect::<String>()
        .trim()
        .to_string()
}

fn probe_file(id: &'static str, path: &str, pick: fn(&str) -> String) -> ProbeOutcome {
    let start = Instant::now();
    let (status, detail) = match std::fs::read_to_string(path) {
        Ok(text) => ("available", redact(&pick(&text))),
        Err(_) => ("unavailable", format!("{path} not readable; unavailable")),
    };
    ProbeOutcome {
        id,
        status,
        detail,
        micros: start.elapsed().as_micros(),
    }
}

fn probe_command(id: &'static str, candidates: &[&str], args: &[&str]) -> ProbeOutcome {
    let start = Instant::now();
    let Some(program) = candidates.iter().find(|p| Path::new(p).is_file()) else {
        return ProbeOutcome {
            id,
            status: "unavailable",
            detail: format!(
                "none of {} exists on this host; reported unavailable, not healthy",
                candidates.join(", ")
            ),
            micros: start.elapsed().as_micros(),
        };
    };
    let spawned = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            return ProbeOutcome {
                id,
                status: "unavailable",
                detail: redact(&format!("{program} could not start: {e}")),
                micros: start.elapsed().as_micros(),
            }
        }
    };
    // Fixed 2s timeout; output capped by reading after exit
    // (these allowlisted commands print a few lines).
    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break None,
        }
    };
    let micros = start.elapsed().as_micros();
    match status {
        None => ProbeOutcome {
            id,
            status: "degraded",
            detail: format!(
                "{program} {} timed out after 2s and was killed",
                args.join(" ")
            ),
            micros,
        },
        Some(s) => {
            use std::io::Read;
            let mut buf = String::new();
            if let Some(mut out) = child.stdout.take() {
                let _ = out.by_ref().take(512).read_to_string(&mut buf);
            }
            let first = buf.lines().next().unwrap_or("").to_string();
            if s.success() {
                ProbeOutcome {
                    id,
                    status: "available",
                    detail: redact(&format!("{program} {}: {}", args.join(" "), first)),
                    micros,
                }
            } else {
                ProbeOutcome {
                    id,
                    status: "degraded",
                    detail: redact(&format!(
                        "{program} {} exited {}: {}",
                        args.join(" "),
                        s.code()
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "signal".into()),
                        first
                    )),
                    micros,
                }
            }
        }
    }
}

/// Run the allowlisted read-only probes. `env` is injectable
/// so tests never depend on the real session.
pub fn run_probes(env: &dyn Fn(&str) -> Option<String>) -> Vec<ProbeOutcome> {
    let mut out = Vec::new();
    out.push(probe_file(
        "proc:kernel-release",
        "/proc/sys/kernel/osrelease",
        |t| t.trim().to_string(),
    ));
    out.push(probe_file("proc:uptime", "/proc/uptime", |t| {
        format!("up {}s", t.split_whitespace().next().unwrap_or("?"))
    }));
    out.push(probe_file("proc:memory-total", "/proc/meminfo", |t| {
        t.lines()
            .find(|l| l.starts_with("MemTotal:"))
            .unwrap_or("MemTotal not reported")
            .trim()
            .to_string()
    }));
    out.push(probe_file("proc:load-average", "/proc/loadavg", |t| {
        t.split_whitespace().take(3).collect::<Vec<_>>().join(" ")
    }));
    {
        let start = Instant::now();
        let (status, detail) = match std::fs::read_dir("/sys/class/power_supply") {
            Ok(entries) => (
                "available",
                format!("{} power supply entr(ies)", entries.count()),
            ),
            Err(_) => (
                "unavailable",
                "/sys/class/power_supply not readable; unavailable".into(),
            ),
        };
        out.push(ProbeOutcome {
            id: "sysfs:power-supplies",
            status,
            detail,
            micros: start.elapsed().as_micros(),
        });
    }
    for (id, var) in [
        ("env:wayland-display", "WAYLAND_DISPLAY"),
        ("env:display", "DISPLAY"),
        ("env:dbus-session-bus", "DBUS_SESSION_BUS_ADDRESS"),
    ] {
        let start = Instant::now();
        let present = env(var).map(|v| !v.trim().is_empty()).unwrap_or(false);
        out.push(ProbeOutcome {
            id,
            status: if present { "available" } else { "unavailable" },
            detail: if present {
                format!("{var} is set (value redacted)")
            } else {
                "not set; unavailable".to_string()
            },
            micros: start.elapsed().as_micros(),
        });
    }
    {
        let start = Instant::now();
        let present = Path::new("/run/dbus/system_bus_socket").exists();
        out.push(ProbeOutcome {
            id: "dbus:system-bus-socket",
            status: if present { "available" } else { "unavailable" },
            detail: if present {
                "system bus socket present (stat only, no D-Bus call)".into()
            } else {
                "no system bus socket; unavailable".into()
            },
            micros: start.elapsed().as_micros(),
        });
    }
    {
        let start = Instant::now();
        let socket = env("DBUS_SESSION_BUS_ADDRESS").and_then(|addr| {
            addr.split(';').find_map(|part| {
                part.strip_prefix("unix:path=")
                    .map(|p| p.split(',').next().unwrap_or(p).to_string())
            })
        });
        let (status, detail) = match socket {
            Some(path) if Path::new(&path).exists() => (
                "available",
                "session bus socket present (stat only, name ownership not proven)".into(),
            ),
            Some(_) => (
                "degraded",
                "session bus address is set but its socket is absent (stale session?)".into(),
            ),
            None => ("unavailable", "no session bus address; unavailable".into()),
        };
        out.push(ProbeOutcome {
            id: "dbus:session-bus-socket",
            status,
            detail,
            micros: start.elapsed().as_micros(),
        });
    }
    out.push(probe_command(
        "command:lpstat",
        &["/usr/bin/lpstat", "/bin/lpstat", "/usr/sbin/lpstat"],
        &["-r"],
    ));
    out.push(probe_command(
        "command:systemctl",
        &["/usr/bin/systemctl", "/bin/systemctl"],
        &["--version"],
    ));
    out
}

pub fn probe_rows(outcomes: &[ProbeOutcome]) -> Vec<String> {
    let count = |s: &str| outcomes.iter().filter(|o| o.status == s).count();
    let mut rows = vec![format!(
        "probes:read-only allowlist executed: {} available, {} degraded, {} unavailable",
        count("available"),
        count("degraded"),
        count("unavailable")
    )];
    rows.extend(outcomes.iter().map(ProbeOutcome::row));
    rows.push(
        "honesty:absent services are unavailable, never fake-healthy; fixed argv, no shell, 2s timeout, output capped and redacted"
            .into(),
    );
    rows
}

// ------------------------------------------------------------ leg 3: layout apply

pub fn layout_kinds() -> Vec<PanelKind> {
    vec![
        PanelKind::LayoutBackup,
        PanelKind::TaskView,
        PanelKind::Widgets,
        PanelKind::TrayOverflow,
        PanelKind::StartRecs,
    ]
}

const BUNDLE_HEADER: &str = "crabby-layout-bundle v1";

/// Export the layout state files in a scoped dir to a bundle
/// text. Missing surfaces export their defaults, labelled.
pub fn export_layout(dir: &Path) -> Result<String, String> {
    let dir = scoped_dir(dir)?;
    let mut out = format!("{BUNDLE_HEADER}\n");
    for kind in layout_kinds() {
        let module = kind.module();
        let text = match read_scoped_file(&dir.join(format!("{module}.txt"))) {
            Ok(Some(t)) => {
                let body = match detect_schema(&t) {
                    Some(_) => t
                        .split_once('\n')
                        .map(|(_, r)| r.to_string())
                        .unwrap_or_default(),
                    None => t,
                };
                PanelState::parse_checked(kind, &body)
                    .map_err(|e| format!("layout export refused: {module} state is corrupt: {e}"))?
                    .to_text_for(kind)
            }
            _ => PanelState::default_for(kind).to_text_for(kind),
        };
        out.push_str(&format!(
            "module={module} bytes={} hash={}\n{text}\nend-module\n",
            text.len(),
            hash_hex(text.as_bytes())
        ));
    }
    Ok(out)
}

fn parse_bundle(bundle: &str) -> Result<Vec<(PanelKind, String)>, String> {
    let mut lines = bundle.lines();
    if lines.next() != Some(BUNDLE_HEADER) {
        return Err("layout bundle refused: missing crabby-layout-bundle v1 header".into());
    }
    let mut sections = Vec::new();
    let mut current: Option<(PanelKind, usize, String, Vec<String>)> = None;
    for line in lines {
        if let Some(rest) = line.strip_prefix("module=") {
            if current.is_some() {
                return Err("layout bundle refused: nested module section".into());
            }
            let mut parts = rest.split_whitespace();
            let module = parts.next().unwrap_or("");
            let kind = layout_kinds()
                .into_iter()
                .find(|k| k.module() == module)
                .ok_or_else(|| format!("layout bundle refused: unknown module {module:?}"))?;
            let bytes: usize = parts
                .next()
                .and_then(|p| p.strip_prefix("bytes="))
                .and_then(|v| v.parse().ok())
                .ok_or("layout bundle refused: malformed bytes field")?;
            let hash = parts
                .next()
                .and_then(|p| p.strip_prefix("hash="))
                .ok_or("layout bundle refused: malformed hash field")?
                .to_string();
            current = Some((kind, bytes, hash, Vec::new()));
        } else if line == "end-module" {
            let (kind, bytes, hash, body) = current
                .take()
                .ok_or("layout bundle refused: end-module without module")?;
            let text = body.join("\n");
            if text.len() != bytes || hash_hex(text.as_bytes()) != hash {
                return Err(format!(
                    "layout bundle refused: {} section checksum/length mismatch",
                    kind.module()
                ));
            }
            let parsed = PanelState::parse_checked(kind, &text).map_err(|e| {
                format!(
                    "layout bundle refused: {} section does not parse: {e}",
                    kind.module()
                )
            })?;
            sections.push((kind, parsed.to_text_for(kind)));
        } else if let Some((_, _, _, body)) = current.as_mut() {
            body.push(line.to_string());
        } else if !line.trim().is_empty() {
            return Err("layout bundle refused: content outside a module section".into());
        }
    }
    if current.is_some() || sections.len() != layout_kinds().len() {
        return Err("layout bundle refused: incomplete bundle".into());
    }
    Ok(sections)
}

pub struct LayoutDiff {
    pub rows: Vec<String>,
    pub diff_hash: String,
    pub changed: usize,
}

/// Diff preview: counts and changed pref keys only — layout
/// contents never appear in diff rows (agent-safe).
pub fn diff_layout(dir: &Path, bundle: &str) -> Result<LayoutDiff, String> {
    let dir = scoped_dir(dir)?;
    let sections = parse_bundle(bundle)?;
    let mut rows = Vec::new();
    let mut changed = 0usize;
    let mut plan = String::new();
    for (kind, incoming) in &sections {
        let module = kind.module();
        let current_text = match read_scoped_file(&dir.join(format!("{module}.txt"))) {
            Ok(Some(t)) => {
                let body = match detect_schema(&t) {
                    Some(_) => t
                        .split_once('\n')
                        .map(|(_, r)| r.to_string())
                        .unwrap_or_default(),
                    None => t,
                };
                PanelState::parse_checked(*kind, &body)
                    .map(|p| p.to_text_for(*kind))
                    .unwrap_or_else(|_| PanelState::default_for(*kind).to_text_for(*kind))
            }
            _ => PanelState::default_for(*kind).to_text_for(*kind),
        };
        plan.push_str(&format!(
            "{module}:{}>{};",
            hash_hex(current_text.as_bytes()),
            hash_hex(incoming.as_bytes())
        ));
        if current_text.trim_end() == incoming.trim_end() {
            rows.push(format!("diff:{module}:unchanged"));
        } else {
            changed += 1;
            let cur = PanelState::parse_checked(*kind, &current_text)
                .unwrap_or_else(|_| PanelState::default_for(*kind));
            let inc = PanelState::parse_checked(*kind, incoming)
                .unwrap_or_else(|_| PanelState::default_for(*kind));
            let changed_keys: Vec<&str> = inc
                .prefs
                .iter()
                .filter(|(k, v)| cur.pref(k) != v.as_str())
                .map(|(k, _)| k.as_str())
                .collect();
            rows.push(format!(
                "diff:{module}:changed; items {} -> {}; changed pref keys: {}",
                cur.items.len(),
                inc.items.len(),
                if changed_keys.is_empty() {
                    "none (items only)".to_string()
                } else {
                    changed_keys.join(",")
                }
            ));
        }
    }
    let diff_hash = hash_hex(plan.as_bytes());
    rows.insert(
        0,
        format!(
            "layout-diff:executed preview, counts/keys only; {changed} of {} surface(s) would change",
            sections.len()
        ),
    );
    rows.push(format!("diff_hash:{diff_hash}"));
    rows.push(format!(
        "confirm_token:{} (bound to this diff; apply backs up first and rollback restores the backup)",
        confirm_token(&diff_hash)
    ));
    Ok(LayoutDiff {
        rows,
        diff_hash,
        changed,
    })
}

/// Apply a layout bundle: backup-before-apply copy of every
/// surface, then atomic 0600 writes of the validated bundle.
pub fn apply_layout(
    dir: &Path,
    bundle: &str,
    token: &str,
    now: i64,
) -> Result<Vec<String>, String> {
    let dir = scoped_dir(dir)?;
    let diff = diff_layout(&dir, bundle)?;
    check_token(&diff.diff_hash, token, "layout apply")?;
    let sections = parse_bundle(bundle)?;
    let backup_name = format!("layout-{now}");
    for (kind, _) in &sections {
        let module = kind.module();
        if let Ok(Some(text)) = read_scoped_file(&dir.join(format!("{module}.txt"))) {
            backup_copy(&dir, &backup_name, &format!("{module}.txt"), &text)?;
        }
    }
    for (kind, text) in &sections {
        write_atomic_0600(
            &dir.join(format!("{}.txt", kind.module())),
            &format!("{text}\n"),
        )?;
    }
    journal(
        &dir,
        "layout",
        "apply",
        &format!("{} surface(s) changed, backup {backup_name}", diff.changed),
        now,
    );
    Ok(vec![
        format!(
            "layout-apply:executed in scoped state dir; {} surface(s) changed, backup backups/{backup_name}",
            diff.changed
        ),
        format!(
            "rollback:hostexec layout rollback {backup_name} <token from layout rollback-plan {backup_name}>"
        ),
    ])
}

pub fn rollback_plan(dir: &Path, backup_name: &str) -> Result<String, String> {
    let dir = scoped_dir(dir)?;
    if backup_name.is_empty()
        || !backup_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err("rollback refused: malformed backup name".into());
    }
    let backup_dir = dir.join("backups").join(backup_name);
    scoped_dir(&backup_dir)?;
    let mut plan = format!("rollback:{backup_name}:");
    let mut found = 0usize;
    for kind in layout_kinds() {
        if let Ok(Some(text)) = read_scoped_file(&backup_dir.join(format!("{}.txt", kind.module())))
        {
            found += 1;
            plan.push_str(&format!("{}:{};", kind.module(), hash_hex(text.as_bytes())));
        }
    }
    if found == 0 {
        return Err(format!(
            "rollback refused: backup {backup_name} holds no layout state files"
        ));
    }
    Ok(hash_hex(plan.as_bytes()))
}

/// Rollback execution: restore the backup-before-apply copy.
/// The current state is itself backed up first.
pub fn rollback_layout(
    dir: &Path,
    backup_name: &str,
    token: &str,
    now: i64,
) -> Result<Vec<String>, String> {
    let dir = scoped_dir(dir)?;
    let plan_hash = rollback_plan(&dir, backup_name)?;
    check_token(&plan_hash, token, "layout rollback")?;
    let backup_dir = dir.join("backups").join(backup_name);
    let safety = format!("layout-pre-rollback-{now}");
    let mut restored = 0usize;
    for kind in layout_kinds() {
        let module = kind.module();
        let Ok(Some(text)) = read_scoped_file(&backup_dir.join(format!("{module}.txt"))) else {
            continue;
        };
        let body = match detect_schema(&text) {
            Some(_) => text
                .split_once('\n')
                .map(|(_, r)| r.to_string())
                .unwrap_or_default(),
            None => text.clone(),
        };
        let parsed = PanelState::parse_checked(kind, &body)
            .map_err(|e| format!("rollback refused: backup {module} does not parse: {e}"))?;
        if let Ok(Some(current)) = read_scoped_file(&dir.join(format!("{module}.txt"))) {
            backup_copy(&dir, &safety, &format!("{module}.txt"), &current)?;
        }
        write_atomic_0600(
            &dir.join(format!("{module}.txt")),
            &format!("{}\n", parsed.to_text_for(kind)),
        )?;
        restored += 1;
    }
    journal(
        &dir,
        "layout",
        "rollback",
        &format!("restored {restored} surface(s) from {backup_name}, safety backup {safety}"),
        now,
    );
    Ok(vec![format!(
        "layout-rollback:executed; restored {restored} surface(s) from backups/{backup_name}; pre-rollback state kept in backups/{safety}"
    )])
}

// ------------------------------------------------------------ leg 4: measured performance

fn percentile(samples: &mut [u128], pct: usize) -> u128 {
    if samples.is_empty() {
        return 0;
    }
    samples.sort_unstable();
    let idx = ((samples.len() - 1) * pct) / 100;
    samples[idx]
}

/// Measured performance harness. Methodology: warmup pass,
/// then `iterations` timed samples per surface on this host
/// (parse+serialize of the canonical panel state, scoped
/// state load/save round-trip, search-corpus substring
/// query). Percentiles are nearest-rank over the samples.
/// Budget comparison is against the perf-budget panel
/// thresholds and is labelled a proxy — parse time is not
/// startup time and model build is not a compositor frame.
pub fn measure_perf(dir: &Path, iterations: usize, now: i64) -> Result<Vec<String>, String> {
    let dir = scoped_dir(dir)?;
    let iterations = iterations.clamp(5, 200);
    let kinds = [
        PanelKind::HostLegs,
        PanelKind::StateRepair,
        PanelKind::PerfBudget,
        PanelKind::Extensions,
        PanelKind::GuestSession,
        PanelKind::LayoutBackup,
    ];
    let mut rows = vec![format!(
        "perf:measured on this host, not an estimate; 1 warmup + {iterations} samples/surface, percentiles"
    )];
    let mut total_p95_us: u128 = 0;
    let mut worst_model_p95_us: u128 = 0;
    for kind in kinds {
        let text = PanelState::default_for(kind).to_text_for(kind);
        let _ = PanelState::parse_checked(kind, &text);
        let mut samples = Vec::new();
        for _ in 0..iterations {
            let start = Instant::now();
            let parsed = PanelState::parse_checked(kind, &text)
                .map_err(|e| format!("perf measure refused: {e}"))?;
            let _ = parsed.to_text_for(kind);
            samples.push(start.elapsed().as_micros());
        }
        let p50 = percentile(&mut samples.clone(), 50);
        let p95 = percentile(&mut samples.clone(), 95);
        let max = *samples.iter().max().unwrap_or(&0);
        total_p95_us += p95;
        worst_model_p95_us = worst_model_p95_us.max(p95);
        rows.push(format!(
            "measured:{}:parse+serialize p50 {} us, p95 {} us, max {} us ({} byte state)",
            kind.module(),
            p50,
            p95,
            max,
            text.len()
        ));
    }
    // Scoped state load/save round-trip (own probe file,
    // removed afterwards; it is our artifact, not user data).
    let probe_dir = dir.join("perf-probe");
    ensure_dir(&probe_dir)?;
    let probe_file = probe_dir.join("probe_state.txt");
    let probe_text =
        PanelState::default_for(PanelKind::PerfBudget).to_text_for(PanelKind::PerfBudget);
    let mut save_samples = Vec::new();
    let mut load_samples = Vec::new();
    for _ in 0..iterations {
        let start = Instant::now();
        write_atomic_0600(&probe_file, &format!("{probe_text}\n"))?;
        save_samples.push(start.elapsed().as_micros());
        let start = Instant::now();
        let loaded = read_scoped_file(&probe_file)?.unwrap_or_default();
        let _ = PanelState::parse_checked(PanelKind::PerfBudget, &loaded);
        load_samples.push(start.elapsed().as_micros());
    }
    let _ = std::fs::remove_file(&probe_file);
    rows.push(format!(
        "measured:state-save p50 {} p95 {}; load p50 {} p95 {} us (probe removed)",
        percentile(&mut save_samples.clone(), 50),
        percentile(&mut save_samples, 95),
        percentile(&mut load_samples.clone(), 50),
        percentile(&mut load_samples, 95)
    ));
    // Search corpus query over every panel's items.
    let corpus: Vec<String> = all_panel_kinds()
        .iter()
        .flat_map(|k| PanelState::default_for(*k).items)
        .map(|i| i.to_lowercase())
        .collect();
    let mut query_samples = Vec::new();
    let mut hits = 0usize;
    for _ in 0..iterations {
        let start = Instant::now();
        hits = corpus.iter().filter(|i| i.contains("state")).count();
        query_samples.push(start.elapsed().as_micros());
    }
    rows.push(format!(
        "measured:search-corpus {} items, query p50 {} us, p95 {} us, {} hits (query not logged)",
        corpus.len(),
        percentile(&mut query_samples.clone(), 50),
        percentile(&mut query_samples, 95),
        hits
    ));
    let budget = PanelState::default_for(PanelKind::PerfBudget);
    let startup_ms: u128 = budget.pref("startup_budget_ms").parse().unwrap_or(1500);
    let frame_ms: u128 = budget.pref("frame_budget_ms").parse().unwrap_or(16);
    rows.push(format!(
        "budget-compare:parse p95 sum {} us vs startup {} ms (proxy) {}; model p95 {} us vs frame {} ms (proxy) {}",
        total_p95_us,
        startup_ms,
        if total_p95_us <= startup_ms * 1000 { "within" } else { "over" },
        worst_model_p95_us,
        frame_ms,
        if worst_model_p95_us <= frame_ms * 1000 { "within" } else { "over" }
    ));
    journal(
        &dir,
        "perf",
        "measure",
        &format!(
            "{iterations} samples/surface, parse p95 sum {total_p95_us} us, worst model p95 {worst_model_p95_us} us"
        ),
        now,
    );
    Ok(rows)
}

// ------------------------------------------------------------ leg 5: extension verification + grant ledger

#[derive(Clone, Debug)]
pub struct ExtensionVerify {
    pub id: String,
    pub version: String,
    pub capabilities: Vec<String>,
    pub trust: &'static str,
    pub detail: String,
    pub verify_hash: String,
}

impl ExtensionVerify {
    pub fn rows(&self) -> Vec<String> {
        vec![
            format!(
                "extension-verify:executed offline; {} v{} trust {}; capabilities {}",
                self.id,
                self.version,
                self.trust,
                if self.capabilities.is_empty() {
                    "none".to_string()
                } else {
                    self.capabilities.join("+")
                }
            ),
            format!("extension-detail:{}", self.detail),
            "honesty:FNV-1a checksum evidence, not a cryptographic signature; nothing executed"
                .into(),
            format!("verify_hash:{}", self.verify_hash),
        ]
    }
}

/// Verify an extension directory offline: manifest structure,
/// declared-file checksum chain, signature structure,
/// revocation list. Read-only; executes nothing.
pub fn verify_extension(ext_dir: &Path) -> Result<ExtensionVerify, String> {
    let ext_dir = scoped_dir(ext_dir)?;
    let manifest = read_scoped_file(&ext_dir.join("manifest.txt"))?
        .ok_or("extension verify refused: no manifest.txt in the scoped extension dir")?;
    let mut id = String::new();
    let mut version = String::new();
    let mut capabilities: Vec<String> = Vec::new();
    let mut files: Vec<(String, String)> = Vec::new();
    let mut signature: Option<String> = None;
    let mut canonical_lines: Vec<String> = Vec::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("extension verify refused: malformed manifest line {line:?}"))?;
        let (key, value) = (key.trim(), value.trim());
        if key != "signature" {
            canonical_lines.push(format!("{key}={value}"));
        }
        match key {
            "id" => id = value.to_string(),
            "version" => version = value.to_string(),
            "capabilities" => {
                capabilities = value
                    .split('+')
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty() && c != "none")
                    .collect()
            }
            "files" => {
                for entry in value.split(',').filter(|e| !e.trim().is_empty()) {
                    let (name, hash) = entry
                        .trim()
                        .split_once(':')
                        .ok_or("extension verify refused: malformed files entry")?;
                    files.push((name.trim().to_string(), hash.trim().to_string()));
                }
            }
            "signature" => signature = Some(value.to_string()),
            other => {
                return Err(format!(
                    "extension verify refused: unknown manifest key {other:?}"
                ))
            }
        }
    }
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err("extension verify refused: malformed extension id".into());
    }
    if version.split('.').count() != 3
        || !version
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        return Err("extension verify refused: version must be x.y.z".into());
    }
    for cap in &capabilities {
        if cap == "credentials" {
            return Err(
                "extension verify refused: credentials capability is never declarable".into(),
            );
        }
        if !EXTENSION_CAPABILITIES.contains(&cap.as_str()) {
            return Err(format!(
                "extension verify refused: unknown capability {cap:?}"
            ));
        }
    }
    // Revocation list handling.
    let revoked = read_scoped_file(&ext_dir.join("revocations.txt"))
        .ok()
        .flatten()
        .map(|text| text.lines().any(|l| l.trim() == id))
        .unwrap_or(false);
    // Checksum chain over declared files.
    let mut chain_ok = true;
    let mut chain_detail = String::new();
    for (name, declared) in &files {
        if name.contains('/') || name.contains('\\') || name == ".." || name.is_empty() {
            return Err(format!(
                "extension verify refused: declared file {name:?} escapes the extension dir"
            ));
        }
        match read_scoped_file(&ext_dir.join(name)) {
            Ok(Some(text)) => {
                if hash_hex(text.as_bytes()) != *declared {
                    chain_ok = false;
                    chain_detail = format!("declared file {name} checksum mismatch");
                }
            }
            _ => {
                chain_ok = false;
                chain_detail = format!("declared file {name} missing or refused");
            }
        }
    }
    let manifest_hash = hash_hex(canonical_lines.join("\n").as_bytes());
    let (trust, detail) = if revoked {
        (
            "revoked",
            "id is on the revocation list; grants are refused".to_string(),
        )
    } else if !chain_ok {
        ("mismatch", chain_detail)
    } else {
        match &signature {
            None => (
                "unsigned",
                "no signature structure present; checksum chain intact".to_string(),
            ),
            Some(sig) => match sig.strip_prefix("fnv1a:") {
                Some(declared) if declared == manifest_hash => (
                    "checksum-verified",
                    format!(
                        "signature structure matches manifest checksum; {} declared file(s) verified",
                        files.len()
                    ),
                ),
                _ => (
                    "mismatch",
                    "signature structure does not match the manifest checksum".to_string(),
                ),
            },
        }
    };
    let verify_hash = hash_hex(
        format!(
            "verify:{id}:{version}:{trust}:{manifest_hash}:{}",
            capabilities.join("+")
        )
        .as_bytes(),
    );
    Ok(ExtensionVerify {
        id,
        version,
        capabilities,
        trust,
        detail,
        verify_hash,
    })
}

pub const GRANT_LEDGER_FILE: &str = "extension_grants.txt";

/// Record a host capability grant/revocation decision in the
/// append-only ledger. Recording enforces nothing and
/// executes nothing; it is the auditable decision record the
/// future sandbox leg would consume. Token bound to the
/// verification hash + capability + decision.
pub fn record_grant(
    state_dir: &Path,
    verify: &ExtensionVerify,
    capability: &str,
    grant: bool,
    token: &str,
    now: i64,
) -> Result<Vec<String>, String> {
    let state_dir = scoped_dir(state_dir)?;
    if verify.trust == "revoked" || verify.trust == "mismatch" {
        return Err(format!(
            "grant refused: extension trust is {}; fix verification first",
            verify.trust
        ));
    }
    if capability == "credentials" || !verify.capabilities.iter().any(|c| c == capability) {
        return Err(format!(
            "grant refused: capability {capability:?} was not declared by the manifest (credentials are never grantable)"
        ));
    }
    let decision = if grant { "grant" } else { "revoke" };
    let plan_hash = hash_hex(
        format!(
            "{decision}:{}:{capability}:{}",
            verify.id, verify.verify_hash
        )
        .as_bytes(),
    );
    check_token(&plan_hash, token, "capability grant record")?;
    let ledger = state_dir.join(GRANT_LEDGER_FILE);
    let existing = std::fs::read_to_string(&ledger).unwrap_or_default();
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!(
        "{now}|{}|{capability}|{decision}|verify {}\n",
        verify.id, verify.verify_hash
    ));
    write_atomic_0600(&ledger, &text)?;
    journal(
        &state_dir,
        "extensions",
        decision,
        &format!(
            "{} capability {capability} recorded (not enforced, nothing executed)",
            verify.id
        ),
        now,
    );
    Ok(vec![format!(
        "grant-ledger:executed; {decision} of {capability} for {} recorded in {GRANT_LEDGER_FILE} (0600); recording enforces nothing and no third-party code ran",
        verify.id
    )])
}

pub fn grant_token(verify: &ExtensionVerify, capability: &str, grant: bool) -> String {
    let decision = if grant { "grant" } else { "revoke" };
    confirm_token(&hash_hex(
        format!(
            "{decision}:{}:{capability}:{}",
            verify.id, verify.verify_hash
        )
        .as_bytes(),
    ))
}

pub fn ledger_rows(state_dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(state_dir.join(GRANT_LEDGER_FILE)).unwrap_or_default();
    let entries: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let grants = entries.iter().filter(|l| l.contains("|grant|")).count();
    let revokes = entries.iter().filter(|l| l.contains("|revoke|")).count();
    vec![format!(
        "grant-ledger:{} entr(ies): {grants} grant(s), {revokes} revoke(s); recorded only, not enforced",
        entries.len()
    )]
}

/// Seed a labelled demo extension (manifest + payload +
/// matching checksum signature structure) so verification
/// can be exercised end-to-end offline.
pub fn seed_demo_extension(ext_dir: &Path) -> Result<Vec<String>, String> {
    ensure_dir(ext_dir)?;
    let payload = "demo panel payload; this file is never executed\n";
    write_atomic_0600(&ext_dir.join("payload.txt"), payload)?;
    let canonical = format!(
        "id=ext-demo\nversion=1.0.0\ncapabilities=panel\nfiles=payload.txt:{}",
        hash_hex(payload.as_bytes())
    );
    let signature = hash_hex(canonical.as_bytes());
    write_atomic_0600(
        &ext_dir.join("manifest.txt"),
        &format!("{canonical}\nsignature=fnv1a:{signature}\n"),
    )?;
    Ok(vec![
        "extension-seed:executed; labelled demo extension written to the scoped extension dir (manifest + payload, checksum signature structure); nothing was installed or executed".into(),
    ])
}

// ------------------------------------------------------------ leg 6: guest isolation

/// Shared-device rule enforcement in the model: on a shared
/// device, guest sessions require wipe-on-sign-out and state
/// isolation; anything weaker refuses.
pub fn shared_device_check(
    shared_device: bool,
    guest_sessions: bool,
    isolate_state: bool,
    wipe_on_signout: bool,
) -> Result<(), String> {
    if shared_device && guest_sessions && !(isolate_state && wipe_on_signout) {
        return Err(
            "shared-device rule refused: guest sessions on a shared device require isolated state and wipe on sign-out"
                .into(),
        );
    }
    if guest_sessions && !isolate_state {
        return Err("guest rule refused: guest sessions require per-user state isolation".into());
    }
    Ok(())
}

fn guest_files(guest_dir: &Path) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    if !guest_dir.exists() {
        return Ok(out);
    }
    scoped_dir(guest_dir)?;
    for entry in std::fs::read_dir(guest_dir)
        .map_err(|e| format!("guest dir unreadable: {e}"))?
        .flatten()
    {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let md = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("guest entry {name} unreadable: {e}"))?;
        if md.file_type().is_symlink() {
            return Err(format!(
                "guest isolation refused: {name} is a symlink; wipe and proof refuse symlinked guest state"
            ));
        }
        if md.is_dir() {
            return Err(format!(
                "guest isolation refused: {name} is a subdirectory; only flat guest state files are in scope"
            ));
        }
        if !name.ends_with(".txt") {
            return Err(format!(
                "guest isolation refused: {name} is not a guest state (.txt) file; left untouched"
            ));
        }
        let text = read_scoped_file(&path)?.unwrap_or_default();
        out.push((name, hash_hex(text.as_bytes())));
    }
    out.sort();
    Ok(out)
}

/// Per-user state-dir isolation proof in a scoped users
/// root: primary and guest dirs are separate, guest state
/// holds no symlinks/subdirectories, counts only.
pub fn guest_proof(users_root: &Path) -> Result<Vec<String>, String> {
    let users_root = scoped_dir(users_root)?;
    let primary = users_root.join("primary");
    let guest = users_root.join("guest");
    let guest_entries = guest_files(&guest)?;
    let primary_count = if primary.exists() {
        std::fs::read_dir(&primary).map(|e| e.count()).unwrap_or(0)
    } else {
        0
    };
    let plan_hash = hash_hex(
        format!(
            "guest-wipe:{}",
            guest_entries
                .iter()
                .map(|(n, h)| format!("{n}:{h}"))
                .collect::<Vec<_>>()
                .join(";")
        )
        .as_bytes(),
    );
    Ok(vec![
        format!(
            "guest-isolation:proof executed; primary {primary_count}, guest holds {} state file(s), separate dirs",
            guest_entries.len()
        ),
        format!("wipe_plan_hash:{plan_hash}"),
        format!(
            "confirm_token:{} (bound to the exact guest file list; wipe deletes only those guest state files and intentionally keeps no copy)",
            confirm_token(&plan_hash)
        ),
    ])
}

/// Guest sign-out wipe execution: deletes only the regular
/// `.txt` state files directly inside the scoped guest dir,
/// token bound to the exact file list shown by the proof.
/// Primary state is never touched.
pub fn guest_wipe(users_root: &Path, token: &str, now: i64) -> Result<Vec<String>, String> {
    let users_root = scoped_dir(users_root)?;
    let guest = users_root.join("guest");
    let entries = guest_files(&guest)?;
    let plan_hash = hash_hex(
        format!(
            "guest-wipe:{}",
            entries
                .iter()
                .map(|(n, h)| format!("{n}:{h}"))
                .collect::<Vec<_>>()
                .join(";")
        )
        .as_bytes(),
    );
    check_token(&plan_hash, token, "guest wipe execute")?;
    let mut wiped = 0usize;
    for (name, _) in &entries {
        std::fs::remove_file(guest.join(name))
            .map_err(|e| format!("guest wipe failed for {name}: {e}"))?;
        wiped += 1;
    }
    journal(
        &users_root,
        "guest",
        "wipe",
        &format!("wiped {wiped} guest state file(s); primary untouched, no copy kept"),
        now,
    );
    Ok(vec![format!(
        "guest-wipe:executed in scoped users root; {wiped} guest state file(s) deleted, primary state untouched, no copy kept (that is the point of a guest wipe); no credential handled"
    )])
}

/// Seed labelled demo per-user state for the isolation proof.
pub fn seed_demo_guest(users_root: &Path) -> Result<Vec<String>, String> {
    ensure_dir(&users_root.join("primary"))?;
    ensure_dir(&users_root.join("guest"))?;
    write_atomic_0600(
        &users_root.join("primary").join("primary_state.txt"),
        "primary user state (demo seed)\n",
    )?;
    write_atomic_0600(
        &users_root.join("guest").join("guest_state.txt"),
        "guest session state (demo seed, wiped on sign-out)\n",
    )?;
    Ok(vec![
        "guest-seed:executed; labelled demo primary/guest state written in the scoped users root; no session was started and no credential handled".into(),
    ])
}

// ------------------------------------------------------------ agent assess (plan only)

/// Agent-facing assess rows: counts/plans only. An agent can
/// never execute a probe, repair, reset, apply, wipe or
/// grant through this seam; execute-shaped ops refuse.
pub fn agent_assess(op: &str) -> Result<Vec<String>, String> {
    match op {
        "repair-plan" => Ok(vec![
            "assess:state repair execution is host-confirmed CLI/panel only (scan, confirm token bound to scan hash, backup first, quarantine renames aside and never deletes); agents cannot execute repairs or resets".into(),
        ]),
        "probe-plan" => Ok(vec![
            format!(
                "assess:diagnostics probes are a fixed read-only allowlist of {} probes run by the host leg; agents cannot execute probes",
                PROBE_ALLOWLIST.len()
            ),
        ]),
        "layout-plan" => Ok(vec![
            "assess:layout apply is host-confirmed only (diff preview counts-only, confirm token bound to diff hash, backup before apply, rollback execution); agents cannot apply or roll back layouts".into(),
        ]),
        "perf-plan" => Ok(vec![
            "assess:performance measurement is a local host-leg harness with labelled methodology and percentiles; agents cannot run measurements or fake measured figures".into(),
        ]),
        "extension-plan" => Ok(vec![
            "assess:extension verification is offline checksum/structure evidence and grants are host-recorded ledger decisions; agents cannot grant capabilities or execute third-party code".into(),
        ]),
        "guest-plan" => Ok(vec![
            "assess:guest wipe is host-confirmed only inside the scoped guest dir; agents cannot wipe guest state, switch users or handle credentials".into(),
        ]),
        other => Err(format!(
            "hostexec assess refused: {other:?} is not an assess op (repair-plan|probe-plan|layout-plan|perf-plan|extension-plan|guest-plan); execution verbs do not exist for agents"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-hostexec-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn shell_next28_repair_scan_quarantine_migrate_reset() {
        let dir = temp_dir("repair");
        // Canonical ok file.
        let ok = PanelState::default_for(PanelKind::HostLegs).to_text_for(PanelKind::HostLegs);
        write_atomic_0600(&dir.join("host_leg_executor.txt"), &format!("{ok}\n")).unwrap();
        // Corrupt file.
        write_atomic_0600(&dir.join("clipboard_panel.txt"), "not a state file\n").unwrap();
        // Legacy schema v1 header + non-canonical (missing prefs).
        write_atomic_0600(
            &dir.join("widgets_board.txt"),
            "schema=1\npanel=widgets\nenabled=true\n",
        )
        .unwrap();
        // Future schema.
        write_atomic_0600(&dir.join("snip_tool.txt"), "schema=99\npanel=snip\n").unwrap();
        let scan = scan_state_dir(&dir).unwrap();
        assert_eq!(scan.count("ok"), 1);
        assert_eq!(scan.count("corrupt"), 1);
        assert_eq!(scan.count("migration-available"), 1);
        assert_eq!(scan.count("future-schema"), 1);
        // Wrong token refuses and changes nothing.
        assert!(execute_repair(&dir, "confirm-wrong", 100).is_err());
        assert!(dir.join("clipboard_panel.txt").exists());
        let rows = execute_repair(&dir, &confirm_token(&scan.plan_hash), 100).unwrap();
        assert!(rows[0].contains("quarantined 1, migrated 1"), "{rows:?}");
        // Quarantine renamed aside, never deleted; backup kept.
        assert!(!dir.join("clipboard_panel.txt").exists());
        assert!(dir.join("clipboard_panel.txt.quarantine-100").exists());
        assert!(dir.join("backups/repair-100/clipboard_panel.txt").exists());
        assert!(dir.join("backups/repair-100/widgets_board.txt").exists());
        // Migrated file is canonical and parses; future untouched.
        let migrated = std::fs::read_to_string(dir.join("widgets_board.txt")).unwrap();
        assert!(PanelState::parse_checked(PanelKind::Widgets, &migrated).is_ok());
        assert!(!migrated.starts_with("schema="));
        assert_eq!(
            std::fs::read_to_string(dir.join("snip_tool.txt")).unwrap(),
            "schema=99\npanel=snip\n"
        );
        // Token is single-plan: rescan hash changed, old token refuses.
        assert!(execute_repair(&dir, &confirm_token(&scan.plan_hash), 101).is_err());
        // Reset with backup.
        let (_, plan) = reset_plan(&dir, "host_leg_executor").unwrap();
        assert!(execute_reset(&dir, "host_leg_executor", "confirm-wrong", 102).is_err());
        let rows = execute_reset(&dir, "host_leg_executor", &confirm_token(&plan), 102).unwrap();
        assert!(rows[0].contains("reset:executed"), "{rows:?}");
        assert!(dir.join("backups/reset-102/host_leg_executor.txt").exists());
        // Journal holds counts, no contents.
        let journal = std::fs::read_to_string(dir.join(JOURNAL_FILE)).unwrap();
        assert!(journal.contains("staterepair|execute|quarantined 1, migrated 1"));
        assert!(!journal.contains("not a state file"));
        // Scoped dir refusals.
        assert!(scoped_dir(Path::new("relative/path")).is_err());
        assert!(scoped_dir(Path::new("/tmp/../etc")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_next28_probes_allowlist_honest_unavailable() {
        let outcomes = run_probes(&|_| None);
        assert_eq!(outcomes.len(), PROBE_ALLOWLIST.len());
        // No session env: env/dbus-session probes unavailable, never healthy.
        for id in [
            "env:wayland-display",
            "env:display",
            "env:dbus-session-bus",
            "dbus:session-bus-socket",
        ] {
            let o = outcomes.iter().find(|o| o.id == id).unwrap();
            assert_eq!(o.status, "unavailable", "{id}: {}", o.detail);
        }
        // /proc probes are real on this Linux host.
        let kernel = outcomes
            .iter()
            .find(|o| o.id == "proc:kernel-release")
            .unwrap();
        assert_eq!(kernel.status, "available");
        assert!(!kernel.detail.is_empty());
        // Command probes: fixed argv only; available/degraded/unavailable honestly.
        for id in ["command:lpstat", "command:systemctl"] {
            let o = outcomes.iter().find(|o| o.id == id).unwrap();
            assert!(matches!(o.status, "available" | "degraded" | "unavailable"));
            assert!(
                !o.detail
                    .contains(std::env::var("HOME").unwrap_or_default().as_str())
                    || o.detail.contains("<home>")
            );
        }
        let rows = probe_rows(&outcomes);
        assert!(rows[0].contains("unavailable"));
    }

    #[test]
    fn shell_next28_layout_export_diff_apply_rollback() {
        let dir = temp_dir("layout");
        // Seed a non-default widgets state, export, then change it.
        let mut widgets = PanelState::default_for(PanelKind::Widgets);
        widgets
            .prefs
            .iter_mut()
            .find(|(k, _)| k == "enabled")
            .unwrap()
            .1 = "false".into();
        write_atomic_0600(
            &dir.join("widgets_board.txt"),
            &format!("{}\n", widgets.to_text_for(PanelKind::Widgets)),
        )
        .unwrap();
        let bundle = export_layout(&dir).unwrap();
        // Change current state back to default; diff must show it.
        let default = PanelState::default_for(PanelKind::Widgets).to_text_for(PanelKind::Widgets);
        write_atomic_0600(&dir.join("widgets_board.txt"), &format!("{default}\n")).unwrap();
        let diff = diff_layout(&dir, &bundle).unwrap();
        assert_eq!(diff.changed, 1);
        assert!(diff
            .rows
            .iter()
            .any(|r| r.contains("diff:widgets_board:changed")));
        assert!(diff.rows.iter().all(|r| !r.contains("clock:medium")));
        // Wrong token refuses.
        assert!(apply_layout(&dir, &bundle, "confirm-wrong", 200).is_err());
        let rows = apply_layout(&dir, &bundle, &confirm_token(&diff.diff_hash), 200).unwrap();
        assert!(rows[0].contains("layout-apply:executed"), "{rows:?}");
        let applied = std::fs::read_to_string(dir.join("widgets_board.txt")).unwrap();
        assert!(applied.contains("enabled=false"));
        assert!(dir.join("backups/layout-200/widgets_board.txt").exists());
        // Rollback restores the pre-apply state.
        let plan = rollback_plan(&dir, "layout-200").unwrap();
        assert!(rollback_layout(&dir, "layout-200", "confirm-wrong", 201).is_err());
        let rows = rollback_layout(&dir, "layout-200", &confirm_token(&plan), 201).unwrap();
        assert!(rows[0].contains("layout-rollback:executed"), "{rows:?}");
        let restored = std::fs::read_to_string(dir.join("widgets_board.txt")).unwrap();
        assert!(restored.contains("enabled=true"));
        // Tampered bundle refuses.
        let tampered = bundle.replace("enabled=false", "enabled=true");
        assert!(diff_layout(&dir, &tampered).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_next28_measured_perf_percentiles_and_budgets() {
        let dir = temp_dir("perf");
        let rows = measure_perf(&dir, 10, 300).unwrap();
        assert!(rows[0].contains("measured on this host"));
        assert!(rows
            .iter()
            .any(|r| r.starts_with("measured:host_leg_executor:parse+serialize p50")));
        assert!(rows.iter().any(|r| r.starts_with("measured:state-save ")));
        assert!(rows
            .iter()
            .any(|r| r.starts_with("measured:search-corpus ")));
        assert!(rows
            .iter()
            .any(|r| r.starts_with("budget-compare:") && r.contains("(proxy)")));
        // Probe file cleaned up; journal recorded counts only.
        assert!(!dir.join("perf-probe/probe_state.txt").exists());
        let journal = std::fs::read_to_string(dir.join(JOURNAL_FILE)).unwrap();
        assert!(journal.contains("perf|measure|"));
        let mut samples = vec![10u128, 20, 30, 40, 100];
        assert_eq!(percentile(&mut samples, 50), 30);
        assert_eq!(percentile(&mut samples, 95), 40);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_next28_extension_verify_grant_ledger_revocation() {
        let dir = temp_dir("ext");
        let ext = dir.join("extensions/demo");
        seed_demo_extension(&ext).unwrap();
        let verify = verify_extension(&ext).unwrap();
        assert_eq!(verify.trust, "checksum-verified");
        assert_eq!(verify.capabilities, vec!["panel".to_string()]);
        // Grant recording needs the bound token; undeclared refuses.
        assert!(record_grant(&dir, &verify, "panel", true, "confirm-wrong", 400).is_err());
        assert!(record_grant(
            &dir,
            &verify,
            "network",
            true,
            &grant_token(&verify, "network", true),
            400
        )
        .is_err());
        assert!(record_grant(&dir, &verify, "credentials", true, "x", 400).is_err());
        let rows = record_grant(
            &dir,
            &verify,
            "panel",
            true,
            &grant_token(&verify, "panel", true),
            400,
        )
        .unwrap();
        assert!(rows[0].contains("grant-ledger:executed"));
        assert!(ledger_rows(&dir)[0].contains("1 grant(s), 0 revoke(s)"));
        // Tampered payload -> mismatch, grants refused.
        write_atomic_0600(&ext.join("payload.txt"), "tampered\n").unwrap();
        let verify2 = verify_extension(&ext).unwrap();
        assert_eq!(verify2.trust, "mismatch");
        assert!(record_grant(
            &dir,
            &verify2,
            "panel",
            true,
            &grant_token(&verify2, "panel", true),
            401
        )
        .is_err());
        // Revocation list wins.
        seed_demo_extension(&ext).unwrap();
        write_atomic_0600(&ext.join("revocations.txt"), "ext-demo\n").unwrap();
        assert_eq!(verify_extension(&ext).unwrap().trust, "revoked");
        // Unsigned manifest.
        let ext2 = dir.join("extensions/unsigned");
        ensure_dir(&ext2).unwrap();
        write_atomic_0600(
            &ext2.join("manifest.txt"),
            "id=ext-plain\nversion=0.1.0\ncapabilities=none\nfiles=\n",
        )
        .unwrap();
        assert_eq!(verify_extension(&ext2).unwrap().trust, "unsigned");
        // Credentials capability refused outright.
        write_atomic_0600(
            &ext2.join("manifest.txt"),
            "id=ext-bad\nversion=0.1.0\ncapabilities=credentials\nfiles=\n",
        )
        .unwrap();
        assert!(verify_extension(&ext2).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_next28_guest_isolation_proof_and_wipe() {
        let dir = temp_dir("guest");
        seed_demo_guest(&dir).unwrap();
        // Shared-device rules.
        assert!(shared_device_check(true, true, true, false).is_err());
        assert!(shared_device_check(true, true, true, true).is_ok());
        assert!(shared_device_check(false, true, false, true).is_err());
        let proof = guest_proof(&dir).unwrap();
        assert!(
            proof[0].contains("guest holds 1 state file(s)"),
            "{proof:?}"
        );
        let token = proof[2]
            .strip_prefix("confirm_token:")
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
        assert!(guest_wipe(&dir, "confirm-wrong", 500).is_err());
        assert!(dir.join("guest/guest_state.txt").exists());
        let rows = guest_wipe(&dir, &token, 500).unwrap();
        assert!(rows[0].contains("guest-wipe:executed"));
        assert!(!dir.join("guest/guest_state.txt").exists());
        // Primary untouched.
        assert!(dir.join("primary/primary_state.txt").exists());
        // Symlinked guest state refuses proof and wipe.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                dir.join("primary/primary_state.txt"),
                dir.join("guest/link.txt"),
            )
            .unwrap();
            assert!(guest_proof(&dir).is_err());
            assert!(guest_wipe(&dir, &token, 501).is_err());
            assert!(dir.join("primary/primary_state.txt").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_next28_agent_assess_only_no_execute_ops() {
        for op in [
            "repair-plan",
            "probe-plan",
            "layout-plan",
            "perf-plan",
            "extension-plan",
            "guest-plan",
        ] {
            let rows = agent_assess(op).unwrap();
            assert!(rows[0].starts_with("assess:"), "{op}");
        }
        for op in [
            "repair-execute",
            "probe-run",
            "layout-apply",
            "guest-wipe",
            "grant",
            "reset",
            "unlock",
            "power",
        ] {
            assert!(agent_assess(op).is_err(), "{op} must refuse for agents");
        }
    }
}

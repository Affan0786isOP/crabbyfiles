//! Real backend executor for confirmed Quick Settings changes.
//!
//! Until now every system mutation was plan + confirm into a
//! labelled stub: the model updated, hardware untouched. This
//! module executes the confirmed plan for real where an
//! unprivileged backend exists, with the same honesty rules:
//!
//! - argv only, never a shell, never sudo. The program must be
//!   on the allowlist below; anything else refuses.
//! - Local preferences (Do Not Disturb, night light, dark
//!   mode) are real local state, reported as `LocalOnly`.
//! - Brightness writes the sysfs backlight directly when
//!   writable (scaled by `max_brightness`), else falls back
//!   to `brightnessctl`.
//! - A missing tool or a failed command is reported as
//!   `Unavailable`/`Failed` with the exact argv, and the
//!   caller must not claim the hardware changed. The model
//!   update is the caller's decision based on the report.
//! - Each system change has a fallback chain (nmcli ->
//!   rfkill, bluetoothctl -> rfkill, wpctl -> pactl): a
//!   missing or failing primary tries the next unprivileged
//!   tool, and every attempt is named in the outcome.
//! - After a successful command the state is read back with
//!   the same tool family (nmcli radio, bluetoothctl show,
//!   rfkill list, wpctl/pactl volume+mute, powerprofilesctl
//!   get, sysfs brightness) and parsed; `verified` is
//!   `Some(true)` only when the read-back agrees, `Some(false)`
//!   when it disagrees (the model must not fold then), and
//!   `None` when no honest read-back exists.
//!
//! The runner is a trait so tests inject a fake and never
//! touch real hardware; `SystemRunner` is the production one.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::model::{Change, MutationPlan, QuickState, Slider, Toggle};

/// Programs the executor may spawn. All are unprivileged
/// seat-user tools; sudo/doas/pkexec are deliberately absent.
pub const ALLOWED_PROGRAMS: &[&str] = &[
    "nmcli",
    "bluetoothctl",
    "rfkill",
    "wpctl",
    "pactl",
    "brightnessctl",
    "powerprofilesctl",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendOutcome {
    /// Backend command ran and succeeded. `verified` is the
    /// read-back verdict (see module docs); `attempts` names
    /// every argv tried, primary first.
    Applied {
        argv: Vec<String>,
        verified: Option<bool>,
        attempts: Vec<Vec<String>>,
    },
    /// Crabby-local preference; no hardware involved.
    LocalOnly,
    /// Dry run: argv validated, nothing spawned.
    DryRun { argv: Vec<String> },
    /// Tool missing / not allowlisted / no backlight.
    Unavailable { argv: Vec<String>, reason: String },
    /// Tool ran and failed.
    Failed { argv: Vec<String>, reason: String },
}

impl BackendOutcome {
    pub fn hardware_changed(&self) -> bool {
        matches!(self, BackendOutcome::Applied { .. })
    }
    pub fn label(&self) -> String {
        match self {
            BackendOutcome::Applied {
                argv,
                verified,
                attempts,
            } => {
                let mut out = format!("applied: {}", argv.join(" "));
                if attempts.len() > 1 {
                    out.push_str(&format!(
                        " (fallback after {} failed attempt(s))",
                        attempts.len() - 1
                    ));
                }
                match verified {
                    Some(true) => out.push_str(" (read-back verified)"),
                    Some(false) => out.push_str(" (read-back disagrees; model not updated)"),
                    None => out.push_str(" (no read-back available)"),
                }
                out
            }
            BackendOutcome::LocalOnly => "applied (local preference)".into(),
            BackendOutcome::DryRun { argv } => format!("dry run, would run: {}", argv.join(" ")),
            BackendOutcome::Unavailable { reason, .. } => {
                format!("backend unavailable: {reason}; hardware untouched")
            }
            BackendOutcome::Failed { argv, reason } => {
                format!(
                    "{} failed: {reason}; hardware may be unchanged",
                    argv.join(" ")
                )
            }
        }
    }
}

pub trait CommandRunner {
    /// Run argv (program first), return Ok(()) on exit 0.
    /// Err carries a human-readable reason; "not found" must
    /// be distinguishable via `is_not_found`.
    fn run(&mut self, argv: &[String]) -> Result<(), RunnerError>;
    /// Run argv and capture stdout (read-back probes). The
    /// default degrades to `run` with empty output, which
    /// parsers treat as unverifiable, never as agreement.
    fn run_capture(&mut self, argv: &[String]) -> Result<String, RunnerError> {
        self.run(argv).map(|()| String::new())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunnerError {
    pub message: String,
    pub not_found: bool,
}

pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&mut self, argv: &[String]) -> Result<(), RunnerError> {
        let (program, args) = argv.split_first().ok_or(RunnerError {
            message: "empty argv".into(),
            not_found: false,
        })?;
        match Command::new(program).args(args).output() {
            Ok(out) if out.status.success() => Ok(()),
            Ok(out) => Err(RunnerError {
                message: format!(
                    "exit {}: {}",
                    out.status
                        .code()
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "signal".into()),
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
                not_found: false,
            }),
            Err(e) => Err(RunnerError {
                not_found: e.kind() == std::io::ErrorKind::NotFound,
                message: e.to_string(),
            }),
        }
    }
    fn run_capture(&mut self, argv: &[String]) -> Result<String, RunnerError> {
        let (program, args) = argv.split_first().ok_or(RunnerError {
            message: "empty argv".into(),
            not_found: false,
        })?;
        match Command::new(program).args(args).output() {
            Ok(out) if out.status.success() => {
                Ok(String::from_utf8_lossy(&out.stdout).into_owned())
            }
            Ok(out) => Err(RunnerError {
                message: format!(
                    "exit {}: {}",
                    out.status
                        .code()
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "signal".into()),
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
                not_found: false,
            }),
            Err(e) => Err(RunnerError {
                not_found: e.kind() == std::io::ErrorKind::NotFound,
                message: e.to_string(),
            }),
        }
    }
}

/// Exact argv for a change, or None for local-only changes.
/// This is the single source the plan text and the executor
/// agree on (the plan's display command may add explanation).
pub fn argv_for_change(change: &Change) -> Option<Vec<String>> {
    let argv = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match change {
        Change::Toggle(Toggle::Wifi, on) => Some(argv(&[
            "nmcli",
            "radio",
            "wifi",
            if *on { "on" } else { "off" },
        ])),
        Change::Toggle(Toggle::Bluetooth, on) => Some(argv(&[
            "bluetoothctl",
            "power",
            if *on { "on" } else { "off" },
        ])),
        Change::Toggle(Toggle::Airplane, on) => Some(argv(&[
            "rfkill",
            if *on { "block" } else { "unblock" },
            "all",
        ])),
        Change::Toggle(_, _) => None,
        Change::Slider(Slider::Volume, v) => Some(vec![
            "wpctl".into(),
            "set-volume".into(),
            "@DEFAULT_AUDIO_SINK@".into(),
            format!("{}%", v.min(&100)),
        ]),
        Change::Slider(Slider::Brightness, v) => Some(vec![
            "brightnessctl".into(),
            "set".into(),
            format!("{}%", v.min(&100)),
        ]),
        Change::Muted(m) => Some(argv(&[
            "wpctl",
            "set-mute",
            "@DEFAULT_AUDIO_SINK@",
            if *m { "1" } else { "0" },
        ])),
        Change::PowerProfile(p) => Some(argv(&["powerprofilesctl", "set", p.id()])),
    }
}

/// Fallback chain for a change: primary argv first, then
/// equivalent unprivileged tools. Empty for local changes.
/// `argv_for_change` is always the head of the chain, so the
/// plan text and the first attempt agree.
pub fn argv_chain_for_change(change: &Change) -> Vec<Vec<String>> {
    let argv = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match change {
        Change::Toggle(Toggle::Wifi, on) => vec![
            argv(&["nmcli", "radio", "wifi", if *on { "on" } else { "off" }]),
            argv(&["rfkill", if *on { "unblock" } else { "block" }, "wifi"]),
        ],
        Change::Toggle(Toggle::Bluetooth, on) => vec![
            argv(&["bluetoothctl", "power", if *on { "on" } else { "off" }]),
            argv(&["rfkill", if *on { "unblock" } else { "block" }, "bluetooth"]),
        ],
        Change::Toggle(Toggle::Airplane, on) => vec![
            argv(&["rfkill", if *on { "block" } else { "unblock" }, "all"]),
            argv(&["nmcli", "radio", "all", if *on { "off" } else { "on" }]),
        ],
        Change::Toggle(_, _) => Vec::new(),
        Change::Slider(Slider::Volume, v) => vec![
            vec![
                "wpctl".into(),
                "set-volume".into(),
                "@DEFAULT_AUDIO_SINK@".into(),
                format!("{}%", v.min(&100)),
            ],
            vec![
                "pactl".into(),
                "set-sink-volume".into(),
                "@DEFAULT_SINK@".into(),
                format!("{}%", v.min(&100)),
            ],
        ],
        Change::Slider(Slider::Brightness, v) => vec![vec![
            "brightnessctl".into(),
            "set".into(),
            format!("{}%", v.min(&100)),
        ]],
        Change::Muted(m) => vec![
            argv(&[
                "wpctl",
                "set-mute",
                "@DEFAULT_AUDIO_SINK@",
                if *m { "1" } else { "0" },
            ]),
            argv(&[
                "pactl",
                "set-sink-mute",
                "@DEFAULT_SINK@",
                if *m { "1" } else { "0" },
            ]),
        ],
        Change::PowerProfile(p) => vec![argv(&["powerprofilesctl", "set", p.id()])],
    }
}

/// Read-back probe argv for a change applied by `program`.
/// `None` when that tool family has no honest read-back
/// (brightnessctl: current/max need two calls whose ratio
/// the sysfs path already verifies directly).
pub fn readback_argv(change: &Change, program: &str) -> Option<Vec<String>> {
    let argv = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match (change, program) {
        (Change::Toggle(Toggle::Wifi, _), "nmcli") => Some(argv(&["nmcli", "-t", "radio", "wifi"])),
        (Change::Toggle(Toggle::Wifi, _), "rfkill") => Some(argv(&["rfkill", "list", "wifi"])),
        (Change::Toggle(Toggle::Bluetooth, _), "bluetoothctl") => {
            Some(argv(&["bluetoothctl", "show"]))
        }
        (Change::Toggle(Toggle::Bluetooth, _), "rfkill") => {
            Some(argv(&["rfkill", "list", "bluetooth"]))
        }
        (Change::Toggle(Toggle::Airplane, _), "rfkill") => Some(argv(&["rfkill", "list"])),
        (Change::Toggle(Toggle::Airplane, _), "nmcli") => {
            Some(argv(&["nmcli", "-t", "radio", "all"]))
        }
        (Change::Slider(Slider::Volume, _), "wpctl") | (Change::Muted(_), "wpctl") => {
            Some(argv(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]))
        }
        (Change::Slider(Slider::Volume, _), "pactl") => {
            Some(argv(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"]))
        }
        (Change::Muted(_), "pactl") => Some(argv(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"])),
        (Change::PowerProfile(_), "powerprofilesctl") => Some(argv(&["powerprofilesctl", "get"])),
        _ => None,
    }
}

/// Parse a read-back probe's stdout: `Some(true)` when the
/// observed state matches the change, `Some(false)` when it
/// plainly disagrees, `None` when the output does not carry
/// the fact (never guessed).
pub fn parse_readback(change: &Change, program: &str, stdout: &str) -> Option<bool> {
    let text = stdout.trim();
    // rfkill: "Soft blocked: yes/no" lines.
    let rfkill_soft = |t: &str| -> Vec<bool> {
        t.lines()
            .filter_map(|l| l.trim().strip_prefix("Soft blocked:"))
            .map(|v| v.trim().eq_ignore_ascii_case("yes"))
            .collect()
    };
    match (change, program) {
        (Change::Toggle(Toggle::Wifi, on), "nmcli") => match text {
            "enabled" => Some(*on),
            "disabled" => Some(!*on),
            _ => None,
        },
        (Change::Toggle(Toggle::Wifi, on), "rfkill")
        | (Change::Toggle(Toggle::Bluetooth, on), "rfkill") => {
            let blocked = rfkill_soft(text);
            if blocked.is_empty() {
                None
            } else if *on {
                Some(blocked.iter().any(|b| !b))
            } else {
                Some(blocked.iter().all(|b| *b))
            }
        }
        (Change::Toggle(Toggle::Bluetooth, on), "bluetoothctl") => text
            .lines()
            .find_map(|l| l.trim().strip_prefix("Powered:"))
            .map(|v| v.trim().eq_ignore_ascii_case("yes") == *on),
        (Change::Toggle(Toggle::Airplane, on), "rfkill") => {
            let blocked = rfkill_soft(text);
            if blocked.is_empty() {
                None
            } else if *on {
                Some(blocked.iter().all(|b| *b))
            } else {
                Some(blocked.iter().all(|b| !b))
            }
        }
        (Change::Toggle(Toggle::Airplane, on), "nmcli") => {
            // `nmcli -t radio all`: "enabled:enabled:enabled:enabled"
            // (wifi, wwan, wimax, all). Airplane on = wifi disabled.
            let first = text.split(':').next()?.trim();
            match first {
                "enabled" => Some(!*on),
                "disabled" => Some(*on),
                _ => None,
            }
        }
        (Change::Slider(Slider::Volume, v), "wpctl") => {
            // "Volume: 0.45" optionally followed by "[MUTED]".
            let raw = text.strip_prefix("Volume:")?.split_whitespace().next()?;
            let frac: f64 = raw.parse().ok()?;
            let pct = (frac * 100.0).round() as i32;
            Some((pct - *v.min(&100) as i32).abs() <= 2)
        }
        (Change::Slider(Slider::Volume, v), "pactl") => {
            // "Volume: front-left: 29491 /  45% / -20.83 dB, ..."
            let pct = text
                .split('/')
                .filter_map(|part| part.trim().strip_suffix('%'))
                .find_map(|n| n.trim().parse::<i32>().ok())?;
            Some((pct - *v.min(&100) as i32).abs() <= 2)
        }
        (Change::Muted(m), "wpctl") => {
            if text.starts_with("Volume:") {
                Some(text.contains("[MUTED]") == *m)
            } else {
                None
            }
        }
        (Change::Muted(m), "pactl") => text
            .strip_prefix("Mute:")
            .map(|v| v.trim().eq_ignore_ascii_case("yes") == *m),
        (Change::PowerProfile(p), "powerprofilesctl") => {
            if text.is_empty() {
                None
            } else {
                Some(text.lines().next().unwrap_or("").trim() == p.id())
            }
        }
        _ => None,
    }
}

fn validate_argv(argv: &[String]) -> Result<(), String> {
    let program = argv.first().ok_or("empty argv")?;
    let base = Path::new(program)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !ALLOWED_PROGRAMS.contains(&base.as_str()) {
        return Err(format!(
            "{base:?} is not an allowlisted unprivileged backend; refusing to run it"
        ));
    }
    if argv
        .iter()
        .any(|a| a == "sudo" || a == "doas" || a == "pkexec")
    {
        return Err("privilege escalation is never used by Quick Settings".into());
    }
    Ok(())
}

/// Scale a percent to a sysfs backlight value. Never returns
/// 0 for a nonzero percent (a black panel looks like a hang),
/// and never exceeds max.
pub fn brightness_value(percent: u8, max: u32) -> u32 {
    if max == 0 {
        return 0;
    }
    let v = (percent.min(100) as u64 * max as u64 + 50) / 100;
    (v as u32).clamp(if percent == 0 { 0 } else { 1 }, max)
}

/// Find the first backlight device under a sysfs root
/// (`/sys/class/backlight` in production, a temp dir in tests).
pub fn find_backlight(sysfs_root: &Path) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(sysfs_root)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("max_brightness").exists() && p.join("brightness").exists())
        .collect();
    entries.sort();
    entries.into_iter().next()
}

/// Write brightness percent to a backlight device dir.
pub fn write_brightness(device: &Path, percent: u8) -> Result<u32, String> {
    let max: u32 = std::fs::read_to_string(device.join("max_brightness"))
        .map_err(|e| format!("read max_brightness: {e}"))?
        .trim()
        .parse()
        .map_err(|_| "max_brightness is not a number".to_string())?;
    let value = brightness_value(percent, max);
    std::fs::write(device.join("brightness"), value.to_string())
        .map_err(|e| format!("write brightness: {e}"))?;
    Ok(value)
}

/// Execute a confirmed plan. `dry_run` validates and reports
/// without spawning or writing. Brightness prefers a writable
/// sysfs backlight under `sysfs_root` (read back directly),
/// else brightnessctl. Other changes walk the fallback chain:
/// a missing/failing primary tries the next tool, then the
/// applied state is read back and parsed (see module docs).
pub fn execute_plan(
    plan: &MutationPlan,
    runner: &mut dyn CommandRunner,
    sysfs_root: &Path,
    dry_run: bool,
) -> BackendOutcome {
    if let Change::Slider(Slider::Brightness, v) = plan.change {
        if let Some(device) = find_backlight(sysfs_root) {
            if dry_run {
                return BackendOutcome::DryRun {
                    argv: vec![format!(
                        "write {}% to {}",
                        v.min(100),
                        device.join("brightness").display()
                    )],
                };
            }
            return match write_brightness(&device, v) {
                Ok(written) => {
                    let verified = std::fs::read_to_string(device.join("brightness"))
                        .ok()
                        .and_then(|t| t.trim().parse::<u32>().ok())
                        .map(|actual| actual == written);
                    BackendOutcome::Applied {
                        argv: vec![format!("sysfs:{}", device.display())],
                        verified,
                        attempts: vec![vec![format!("sysfs:{}", device.display())]],
                    }
                }
                Err(reason) => BackendOutcome::Failed {
                    argv: vec![format!("sysfs:{}", device.display())],
                    reason,
                },
            };
        }
        // No backlight device: fall through to brightnessctl.
    }
    let chain = argv_chain_for_change(&plan.change);
    if chain.is_empty() {
        return BackendOutcome::LocalOnly;
    }
    for argv in &chain {
        if let Err(reason) = validate_argv(argv) {
            return BackendOutcome::Unavailable {
                argv: argv.clone(),
                reason,
            };
        }
    }
    if dry_run {
        return BackendOutcome::DryRun {
            argv: chain[0].clone(),
        };
    }
    let mut attempts: Vec<Vec<String>> = Vec::new();
    let mut reasons: Vec<String> = Vec::new();
    let mut all_not_found = true;
    for argv in &chain {
        attempts.push(argv.clone());
        match runner.run(argv) {
            Ok(()) => {
                let program = argv.first().map(String::as_str).unwrap_or("");
                let verified = readback_argv(&plan.change, program).and_then(|probe| {
                    runner
                        .run_capture(&probe)
                        .ok()
                        .and_then(|out| parse_readback(&plan.change, program, &out))
                });
                return BackendOutcome::Applied {
                    argv: argv.clone(),
                    verified,
                    attempts,
                };
            }
            Err(e) => {
                if !e.not_found {
                    all_not_found = false;
                }
                reasons.push(format!(
                    "{}: {}",
                    argv.join(" "),
                    if e.not_found {
                        format!("{} is not installed", argv[0])
                    } else {
                        e.message
                    }
                ));
            }
        }
    }
    let argv = chain[0].clone();
    if all_not_found {
        BackendOutcome::Unavailable {
            argv,
            reason: reasons.join("; "),
        }
    } else {
        BackendOutcome::Failed {
            argv,
            reason: reasons.join("; "),
        }
    }
}

/// Execute and, only when the backend applied (or the change
/// is local) and the read-back does not disagree, fold the
/// change into the model. Returns the outcome plus the
/// inverse change for undo when folded. A failed backend or
/// a disagreeing read-back never pretends in the model.
pub fn execute_and_apply(
    state: &mut QuickState,
    plan: &MutationPlan,
    runner: &mut dyn CommandRunner,
    sysfs_root: &Path,
    dry_run: bool,
) -> (BackendOutcome, Option<Change>) {
    let outcome = execute_plan(plan, runner, sysfs_root, dry_run);
    let fold = match &outcome {
        BackendOutcome::Applied { verified, .. } => *verified != Some(false),
        BackendOutcome::LocalOnly => true,
        _ => false,
    };
    if fold {
        let inverse = state.apply(&plan.change);
        (outcome, Some(inverse))
    } else {
        (outcome, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PowerProfile, QuickState};

    #[derive(Default)]
    struct FakeRunner {
        calls: Vec<Vec<String>>,
        fail: Option<RunnerError>,
        /// Programs that fail (fallback tests).
        fail_programs: Vec<String>,
        /// Read-back stdout by program name.
        capture: Vec<(String, String)>,
    }
    impl CommandRunner for FakeRunner {
        fn run(&mut self, argv: &[String]) -> Result<(), RunnerError> {
            self.calls.push(argv.to_vec());
            if self.fail_programs.iter().any(|p| p == &argv[0]) {
                return Err(RunnerError {
                    message: "not found".into(),
                    not_found: true,
                });
            }
            match &self.fail {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
        fn run_capture(&mut self, argv: &[String]) -> Result<String, RunnerError> {
            self.calls.push(argv.to_vec());
            Ok(self
                .capture
                .iter()
                .find(|(p, _)| p == &argv[0])
                .map(|(_, out)| out.clone())
                .unwrap_or_default())
        }
    }

    fn plan(state: &QuickState, change: Change) -> MutationPlan {
        state.plan(change).expect("plan")
    }

    #[test]
    fn argv_for_every_system_change_is_allowlisted() {
        let changes = [
            Change::Toggle(Toggle::Wifi, false),
            Change::Toggle(Toggle::Bluetooth, true),
            Change::Toggle(Toggle::Airplane, true),
            Change::Slider(Slider::Volume, 30),
            Change::Slider(Slider::Brightness, 80),
            Change::Muted(true),
            Change::PowerProfile(PowerProfile::Performance),
        ];
        for change in changes {
            let argv = argv_for_change(&change).expect("argv");
            validate_argv(&argv).unwrap();
            assert!(!argv.iter().any(|a| a.contains("sudo")));
        }
        assert!(argv_for_change(&Change::Toggle(Toggle::DoNotDisturb, true)).is_none());
        assert!(validate_argv(&["sudo".into(), "rfkill".into()]).is_err());
        assert!(validate_argv(&["rm".into(), "-rf".into(), "/".into()]).is_err());
    }

    #[test]
    fn execute_applies_model_only_on_backend_success() {
        let mut state = QuickState::default();
        let p = plan(&state, Change::Toggle(Toggle::Wifi, false));
        let mut runner = FakeRunner::default();
        let (outcome, inverse) = execute_and_apply(
            &mut state,
            &p,
            &mut runner,
            Path::new("/nonexistent"),
            false,
        );
        assert!(outcome.hardware_changed());
        assert!(!state.wifi);
        assert!(inverse.is_some());
        assert_eq!(runner.calls[0][0], "nmcli");

        // Failure: model must not pretend.
        let mut state = QuickState::default();
        let p = plan(&state, Change::Toggle(Toggle::Wifi, false));
        let mut runner = FakeRunner {
            fail: Some(RunnerError {
                message: "nope".into(),
                not_found: false,
            }),
            ..Default::default()
        };
        let (outcome, inverse) = execute_and_apply(
            &mut state,
            &p,
            &mut runner,
            Path::new("/nonexistent"),
            false,
        );
        assert!(matches!(outcome, BackendOutcome::Failed { .. }));
        assert!(state.wifi, "model unchanged on backend failure");
        assert!(inverse.is_none());
    }

    #[test]
    fn missing_tool_and_dry_run_and_local() {
        let state = QuickState::default();
        let p = plan(&state, Change::Muted(true));
        let mut runner = FakeRunner {
            fail: Some(RunnerError {
                message: "not found".into(),
                not_found: true,
            }),
            ..Default::default()
        };
        let outcome = execute_plan(&p, &mut runner, Path::new("/nonexistent"), false);
        assert!(matches!(outcome, BackendOutcome::Unavailable { .. }));
        assert!(outcome.label().contains("hardware untouched"));

        let mut runner = FakeRunner::default();
        let outcome = execute_plan(&p, &mut runner, Path::new("/nonexistent"), true);
        assert!(matches!(outcome, BackendOutcome::DryRun { .. }));
        assert!(runner.calls.is_empty());

        let p = plan(&state, Change::Toggle(Toggle::DoNotDisturb, true));
        let outcome = execute_plan(&p, &mut runner, Path::new("/nonexistent"), false);
        assert_eq!(outcome, BackendOutcome::LocalOnly);
    }

    #[test]
    fn brightness_scaling_and_sysfs_write() {
        assert_eq!(brightness_value(0, 255), 0);
        assert_eq!(brightness_value(100, 255), 255);
        assert_eq!(brightness_value(50, 255), 128);
        assert_eq!(brightness_value(1, 1000), 10);
        assert_eq!(brightness_value(1, 10), 1); // never black for nonzero
        let dir = std::env::temp_dir().join(format!("crabby-qs-backlight-{}", std::process::id()));
        let device = dir.join("intel_backlight");
        std::fs::create_dir_all(&device).unwrap();
        std::fs::write(device.join("max_brightness"), "200").unwrap();
        std::fs::write(device.join("brightness"), "100").unwrap();
        assert_eq!(find_backlight(&dir), Some(device.clone()));
        assert_eq!(write_brightness(&device, 25).unwrap(), 50);
        assert_eq!(
            std::fs::read_to_string(device.join("brightness")).unwrap(),
            "50"
        );
        let state = QuickState::default();
        let p = plan(&state, Change::Slider(Slider::Brightness, 75));
        let mut runner = FakeRunner::default();
        let outcome = execute_plan(&p, &mut runner, &dir, false);
        assert!(outcome.hardware_changed());
        assert!(runner.calls.is_empty(), "sysfs path spawns nothing");
        assert_eq!(
            std::fs::read_to_string(device.join("brightness")).unwrap(),
            "150"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn fallback_chain_and_readback_verdicts() {
        // Chain heads agree with argv_for_change; every link allowlisted.
        for change in [
            Change::Toggle(Toggle::Wifi, false),
            Change::Toggle(Toggle::Bluetooth, true),
            Change::Toggle(Toggle::Airplane, true),
            Change::Slider(Slider::Volume, 30),
            Change::Muted(true),
            Change::PowerProfile(PowerProfile::Performance),
        ] {
            let chain = argv_chain_for_change(&change);
            assert_eq!(chain[0], argv_for_change(&change).unwrap());
            for argv in &chain {
                validate_argv(argv).unwrap();
            }
        }
        assert!(argv_chain_for_change(&Change::Toggle(Toggle::NightLight, true)).is_empty());

        // nmcli missing -> rfkill fallback applies and verifies.
        let mut state = QuickState::default();
        let p = plan(&state, Change::Toggle(Toggle::Wifi, false));
        let mut runner = FakeRunner {
            fail_programs: vec!["nmcli".into()],
            capture: vec![(
                "rfkill".into(),
                "0: phy0: Wireless LAN\n\tSoft blocked: yes\n\tHard blocked: no\n".into(),
            )],
            ..Default::default()
        };
        let (outcome, inverse) = execute_and_apply(
            &mut state,
            &p,
            &mut runner,
            Path::new("/nonexistent"),
            false,
        );
        match &outcome {
            BackendOutcome::Applied {
                argv,
                verified,
                attempts,
            } => {
                assert_eq!(argv[0], "rfkill");
                assert_eq!(*verified, Some(true));
                assert_eq!(attempts.len(), 2);
            }
            other => panic!("expected applied, got {other:?}"),
        }
        assert!(!state.wifi && inverse.is_some());
        assert!(outcome.label().contains("fallback"));
        assert!(outcome.label().contains("read-back verified"));

        // Read-back disagrees: command ran, model must not fold.
        let mut state = QuickState::default();
        let p = plan(&state, Change::Toggle(Toggle::Wifi, false));
        let mut runner = FakeRunner {
            capture: vec![("nmcli".into(), "enabled\n".into())],
            ..Default::default()
        };
        let (outcome, inverse) = execute_and_apply(
            &mut state,
            &p,
            &mut runner,
            Path::new("/nonexistent"),
            false,
        );
        assert!(matches!(
            outcome,
            BackendOutcome::Applied {
                verified: Some(false),
                ..
            }
        ));
        assert!(state.wifi, "disagreeing read-back keeps the model honest");
        assert!(inverse.is_none());

        // wpctl missing -> pactl volume, verified by pactl read-back.
        let mut state = QuickState::default();
        let p = plan(&state, Change::Slider(Slider::Volume, 30));
        let mut runner = FakeRunner {
            fail_programs: vec!["wpctl".into()],
            capture: vec![(
                "pactl".into(),
                "Volume: front-left: 19660 /  30% / -31.39 dB,   front-right: 19660 /  30% / -31.39 dB\n".into(),
            )],
            ..Default::default()
        };
        let (outcome, _) = execute_and_apply(
            &mut state,
            &p,
            &mut runner,
            Path::new("/nonexistent"),
            false,
        );
        assert!(matches!(
            outcome,
            BackendOutcome::Applied {
                verified: Some(true),
                ..
            }
        ));
        assert_eq!(state.volume, 30);
    }

    #[test]
    fn readback_parsers_are_honest() {
        let wifi_off = Change::Toggle(Toggle::Wifi, false);
        assert_eq!(parse_readback(&wifi_off, "nmcli", "disabled"), Some(true));
        assert_eq!(parse_readback(&wifi_off, "nmcli", "enabled"), Some(false));
        assert_eq!(parse_readback(&wifi_off, "nmcli", ""), None);
        let bt_on = Change::Toggle(Toggle::Bluetooth, true);
        assert_eq!(
            parse_readback(&bt_on, "bluetoothctl", "Controller AA\n\tPowered: yes\n"),
            Some(true)
        );
        assert_eq!(parse_readback(&bt_on, "bluetoothctl", "no adapter"), None);
        let air_on = Change::Toggle(Toggle::Airplane, true);
        let rf =
            "0: phy0: Wireless LAN\n\tSoft blocked: yes\n1: hci0: Bluetooth\n\tSoft blocked: yes\n";
        assert_eq!(parse_readback(&air_on, "rfkill", rf), Some(true));
        let rf2 =
            "0: phy0: Wireless LAN\n\tSoft blocked: yes\n1: hci0: Bluetooth\n\tSoft blocked: no\n";
        assert_eq!(parse_readback(&air_on, "rfkill", rf2), Some(false));
        assert_eq!(
            parse_readback(&Change::Muted(true), "wpctl", "Volume: 0.45 [MUTED]"),
            Some(true)
        );
        assert_eq!(
            parse_readback(&Change::Muted(true), "pactl", "Mute: no"),
            Some(false)
        );
        assert_eq!(
            parse_readback(&Change::Slider(Slider::Volume, 45), "wpctl", "Volume: 0.45"),
            Some(true)
        );
        assert_eq!(
            parse_readback(
                &Change::PowerProfile(PowerProfile::Performance),
                "powerprofilesctl",
                "balanced\n"
            ),
            Some(false)
        );
        // No probe exists for brightnessctl: unverifiable, not guessed.
        assert!(readback_argv(&Change::Slider(Slider::Brightness, 50), "brightnessctl").is_none());
    }
}

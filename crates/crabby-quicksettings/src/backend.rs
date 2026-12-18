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
    /// Backend command ran and succeeded.
    Applied { argv: Vec<String> },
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
            BackendOutcome::Applied { argv } => format!("applied: {}", argv.join(" ")),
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
/// sysfs backlight under `sysfs_root`, else brightnessctl.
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
                Ok(_) => BackendOutcome::Applied {
                    argv: vec![format!("sysfs:{}", device.display())],
                },
                Err(reason) => BackendOutcome::Failed {
                    argv: vec![format!("sysfs:{}", device.display())],
                    reason,
                },
            };
        }
        // No backlight device: fall through to brightnessctl.
    }
    let Some(argv) = argv_for_change(&plan.change) else {
        return BackendOutcome::LocalOnly;
    };
    if let Err(reason) = validate_argv(&argv) {
        return BackendOutcome::Unavailable { argv, reason };
    }
    if dry_run {
        return BackendOutcome::DryRun { argv };
    }
    match runner.run(&argv) {
        Ok(()) => BackendOutcome::Applied { argv },
        Err(e) if e.not_found => BackendOutcome::Unavailable {
            reason: format!("{} is not installed", argv[0]),
            argv,
        },
        Err(e) => BackendOutcome::Failed {
            argv,
            reason: e.message,
        },
    }
}

/// Execute and, only when the backend applied (or the change
/// is local), fold the change into the model. Returns the
/// outcome plus the inverse change for undo when applied.
/// This replaces the stub executor's unconditional model
/// update: a failed backend no longer pretends in the model.
pub fn execute_and_apply(
    state: &mut QuickState,
    plan: &MutationPlan,
    runner: &mut dyn CommandRunner,
    sysfs_root: &Path,
    dry_run: bool,
) -> (BackendOutcome, Option<Change>) {
    let outcome = execute_plan(plan, runner, sysfs_root, dry_run);
    match outcome {
        BackendOutcome::Applied { .. } | BackendOutcome::LocalOnly => {
            let inverse = state.apply(&plan.change);
            (outcome, Some(inverse))
        }
        _ => (outcome, None),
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
    }
    impl CommandRunner for FakeRunner {
        fn run(&mut self, argv: &[String]) -> Result<(), RunnerError> {
            self.calls.push(argv.to_vec());
            match &self.fail {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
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
}

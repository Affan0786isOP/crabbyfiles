//! Dry-run launch plans for Proton/Wine.
//!
//! A plan is argv + env + warnings, built from a *detected*
//! runtime. Nothing here spawns a process. Env is allowlisted:
//! loader-injection keys (`LD_PRELOAD`, `DYLD_*`, ...) and shell
//! metacharacter tricks can never enter a plan, and argv is a
//! vector end to end (no shell string is ever constructed).

use crate::detection::{BinaryKind, PeArch, RuntimeInstall};
use crate::learning::FailureStore;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeChoice {
    /// Learned recommendation, else newest detected Proton, else Wine.
    Auto,
    ById(String),
    ProtonOnly,
    WineOnly,
}

/// Wine virtual desktop (`explorer /desktop=name,WxH`), set from a
/// per-app profile. Proton plans warn instead of applying it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopSpec {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug)]
pub struct LaunchRequest {
    pub program: PathBuf,
    pub program_kind: BinaryKind,
    /// PE machine type when classified; `None` = not inspected.
    pub program_arch: Option<PeArch>,
    pub args: Vec<String>,
    /// Wine prefix / Proton compatdata directory.
    pub prefix: PathBuf,
    pub choice: RuntimeChoice,
    pub dxvk: bool,
    pub vkd3d: bool,
    pub esync: bool,
    pub fsync: bool,
    /// Extra env, filtered through the allowlist in `build_launch_plan`.
    pub extra_env: Vec<(String, String)>,
    pub desktop: Option<DesktopSpec>,
}

impl LaunchRequest {
    pub fn new(program: PathBuf, program_kind: BinaryKind, prefix: PathBuf) -> Self {
        Self {
            program,
            program_kind,
            program_arch: None,
            args: Vec::new(),
            prefix,
            choice: RuntimeChoice::Auto,
            dxvk: true,
            vkd3d: true,
            esync: false,
            fsync: true,
            extra_env: Vec::new(),
            desktop: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Block,
}

impl CheckStatus {
    pub fn label(self) -> &'static str {
        match self {
            CheckStatus::Pass => "pass",
            CheckStatus::Warn => "warn",
            CheckStatus::Block => "block",
        }
    }
}

/// One preflight check on a launch plan. `Block` means a future
/// executor must refuse; the plan is still returned so the user
/// sees why, instead of a bare error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanCheck {
    pub label: String,
    pub status: CheckStatus,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPlan {
    pub runtime_id: String,
    pub runtime_name: String,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub warnings: Vec<String>,
    /// Why this runtime was chosen (learned counts or default rule).
    pub reasons: Vec<String>,
    pub checks: Vec<PlanCheck>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    NoRuntimeInstalled,
    RuntimeNotFound(String),
    NotAWindowsProgram,
    EmptyPrefix,
    /// MSI/batch need a host tool (`msiexec` / `cmd`) inside Wine;
    /// supported via Wine only, never Proton's `run` verb.
    NeedsWineHostTool(&'static str),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRuntimeInstalled => {
                write!(
                    f,
                    "no Proton/Wine runtime detected; install Steam or Wine first"
                )
            }
            Self::RuntimeNotFound(id) => write!(f, "runtime {id} is not in the detected list"),
            Self::NotAWindowsProgram => {
                write!(f, "program is not a Windows PE/MSI/batch file")
            }
            Self::EmptyPrefix => write!(f, "a Wine prefix / compatdata path is required"),
            Self::NeedsWineHostTool(tool) => {
                write!(
                    f,
                    "this file type needs Wine's {tool}; Proton cannot run it directly"
                )
            }
        }
    }
}
impl std::error::Error for PlanError {}

const DENIED_ENV: &[&str] = &[
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "PATH",
    "STEAM_COMPAT_DATA_PATH",
    "STEAM_COMPAT_CLIENT_INSTALL_PATH",
    "WINEPREFIX",
];

fn env_allowed(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !DENIED_ENV.contains(&key)
        && !key.starts_with("LD_")
        && !key.starts_with("DYLD_")
}

fn pick<'a>(
    req: &LaunchRequest,
    installs: &'a [RuntimeInstall],
    learned: Option<&FailureStore>,
) -> Result<(&'a RuntimeInstall, Vec<String>), PlanError> {
    if installs.is_empty() {
        return Err(PlanError::NoRuntimeInstalled);
    }
    match &req.choice {
        RuntimeChoice::ById(id) => installs
            .iter()
            .find(|i| &i.id == id)
            .map(|i| (i, vec![format!("explicitly selected ({})", i.name)]))
            .ok_or_else(|| PlanError::RuntimeNotFound(id.clone())),
        RuntimeChoice::ProtonOnly => installs
            .iter()
            .find(|i| i.kind.is_proton())
            .map(|i| (i, vec!["newest detected Proton".into()]))
            .ok_or(PlanError::NoRuntimeInstalled),
        RuntimeChoice::WineOnly => installs
            .iter()
            .find(|i| !i.kind.is_proton())
            .map(|i| (i, vec!["newest detected Wine".into()]))
            .ok_or(PlanError::NoRuntimeInstalled),
        RuntimeChoice::Auto => {
            if let Some(store) = learned {
                let rec = store.recommend(&req.program, installs);
                if let Some(id) = rec.runtime_id {
                    if let Some(install) = installs.iter().find(|i| i.id == id) {
                        return Ok((install, rec.reasons));
                    }
                }
            }
            // Detection order is Proton-first, newest first.
            Ok((
                &installs[0],
                vec![format!(
                    "no learned history; newest detected runtime ({})",
                    installs[0].name
                )],
            ))
        }
    }
}

fn check(label: &str, status: CheckStatus, detail: String) -> PlanCheck {
    PlanCheck {
        label: label.into(),
        status,
        detail,
    }
}

/// Honest preflight: what is known-good, what is risky, and what
/// must block a future executor. Pure path/arch inspection; the
/// filesystem is not probed here (detection already proved the
/// runtime executable exists).
fn preflight_checks(
    req: &LaunchRequest,
    runtime: &RuntimeInstall,
    warnings: &[String],
) -> Vec<PlanCheck> {
    let mut checks = vec![check(
        "Runtime detected",
        CheckStatus::Pass,
        format!("{} at {}", runtime.name, runtime.executable.display()),
    )];
    checks.push(if req.program.is_absolute() {
        check(
            "Program path",
            CheckStatus::Pass,
            req.program.display().to_string(),
        )
    } else {
        check(
            "Program path",
            CheckStatus::Warn,
            "relative path; resolution depends on the executor's working directory".into(),
        )
    });
    checks.push(if req.prefix.is_absolute() {
        check(
            "Prefix path",
            CheckStatus::Pass,
            req.prefix.display().to_string(),
        )
    } else {
        check(
            "Prefix path",
            CheckStatus::Warn,
            "relative prefix; Wine/Proton may create it in an unexpected place".into(),
        )
    });
    if let Some(parent) = req.program.parent() {
        if req.prefix.starts_with(parent) && !parent.as_os_str().is_empty() {
            checks.push(check(
                "Prefix location",
                CheckStatus::Warn,
                "prefix is inside the program directory; uninstalling the program could delete saves/settings".into(),
            ));
        }
    }
    match req.program_arch {
        Some(PeArch::X86_64) => checks.push(check(
            "Architecture",
            CheckStatus::Pass,
            "x86_64 program on a standard 64-bit runtime".into(),
        )),
        Some(PeArch::X86) => checks.push(check(
            "Architecture",
            CheckStatus::Warn,
            "32-bit program; needs 32-bit Wine libraries / a win32-capable prefix".into(),
        )),
        Some(PeArch::Arm64) => checks.push(check(
            "Architecture",
            CheckStatus::Block,
            "ARM64 Windows program; x86 Proton/Wine cannot run it without emulation".into(),
        )),
        Some(PeArch::Unknown(m)) => checks.push(check(
            "Architecture",
            CheckStatus::Block,
            format!("unknown PE machine type 0x{m:04x}; refusing to guess a runtime"),
        )),
        None => checks.push(check(
            "Architecture",
            CheckStatus::Warn,
            "program architecture was not inspected".into(),
        )),
    }
    if runtime.kind.is_proton() && runtime.steam_root.is_none() {
        checks.push(check(
            "Steam root",
            CheckStatus::Warn,
            "Proton found outside a Steam root; some builds refuse to start".into(),
        ));
    }
    if !warnings.is_empty() {
        checks.push(check(
            "Plan warnings",
            CheckStatus::Warn,
            format!("{} warning(s) attached to this plan", warnings.len()),
        ));
    }
    checks.push(check(
        "Execution",
        CheckStatus::Warn,
        "dry-run plan only; nothing has been launched".into(),
    ));
    checks
}

impl LaunchPlan {
    /// True when any preflight check blocks execution.
    pub fn is_blocked(&self) -> bool {
        self.checks.iter().any(|c| c.status == CheckStatus::Block)
    }
}

pub fn build_launch_plan(
    req: &LaunchRequest,
    installs: &[RuntimeInstall],
    learned: Option<&FailureStore>,
) -> Result<LaunchPlan, PlanError> {
    if req.program_kind == BinaryKind::NotWindows {
        return Err(PlanError::NotAWindowsProgram);
    }
    if req.prefix.as_os_str().is_empty() {
        return Err(PlanError::EmptyPrefix);
    }
    let (runtime, reasons) = pick(req, installs, learned)?;
    let mut warnings = Vec::new();
    let mut env: Vec<(String, String)> = Vec::new();
    let program = req.program.to_string_lossy().into_owned();
    let prefix = req.prefix.to_string_lossy().into_owned();

    let argv = if runtime.kind.is_proton() {
        match req.program_kind {
            BinaryKind::MsiInstaller => return Err(PlanError::NeedsWineHostTool("msiexec")),
            BinaryKind::BatchScript => return Err(PlanError::NeedsWineHostTool("cmd")),
            _ => {}
        }
        env.push(("STEAM_COMPAT_DATA_PATH".into(), prefix));
        match &runtime.steam_root {
            Some(root) => env.push((
                "STEAM_COMPAT_CLIENT_INSTALL_PATH".into(),
                root.to_string_lossy().into_owned(),
            )),
            None => warnings.push(
                "Proton was not found under a Steam root; \
                 STEAM_COMPAT_CLIENT_INSTALL_PATH is unset and some builds refuse to start"
                    .into(),
            ),
        }
        if !req.dxvk {
            env.push(("PROTON_USE_WINED3D".into(), "1".into()));
        }
        if !req.vkd3d {
            env.push(("PROTON_NO_D3D12".into(), "1".into()));
        }
        if req.esync {
            env.push(("PROTON_NO_ESYNC".into(), "0".into()));
        }
        if req.fsync {
            env.push(("PROTON_NO_FSYNC".into(), "0".into()));
        }
        if req.desktop.is_some() {
            warnings.push(
                "virtual desktop requested but not applied on Proton; \
                 use a Wine profile for explorer /desktop"
                    .into(),
            );
        }
        let mut argv = vec![
            runtime.executable.to_string_lossy().into_owned(),
            "run".into(),
            program,
        ];
        argv.extend(req.args.iter().cloned());
        argv
    } else {
        env.push(("WINEPREFIX".into(), prefix));
        // WINEARCH is fixed at prefix creation; only hint it.
        env.push(("WINEARCH".into(), "win64".into()));
        if req.esync {
            env.push(("WINEESYNC".into(), "1".into()));
        }
        if req.fsync {
            env.push(("WINEFSYNC".into(), "1".into()));
        }
        if !req.dxvk {
            warnings.push("DXVK off on plain Wine: Direct3D falls back to WineD3D (OpenGL)".into());
        }
        let exe = runtime.executable.to_string_lossy().into_owned();
        let mut argv = match req.program_kind {
            BinaryKind::MsiInstaller => vec![exe, "msiexec".into(), "/i".into(), program],
            BinaryKind::BatchScript => vec![exe, "cmd".into(), "/c".into(), program],
            _ => match &req.desktop {
                Some(d) => vec![
                    exe,
                    "explorer".into(),
                    format!("/desktop={},{}x{}", d.name, d.width, d.height),
                    program,
                ],
                None => vec![exe, program],
            },
        };
        if req.desktop.is_some()
            && matches!(
                req.program_kind,
                BinaryKind::MsiInstaller | BinaryKind::BatchScript
            )
        {
            warnings.push("virtual desktop not applied to MSI/batch host-tool launches".into());
        }
        argv.extend(req.args.iter().cloned());
        argv
    };

    for (k, v) in &req.extra_env {
        if env_allowed(k) {
            if let Some(existing) = env.iter_mut().find(|(ek, _)| ek == k) {
                warnings.push(format!("env key {k} set twice; last value wins"));
                existing.1 = v.clone();
            } else {
                env.push((k.clone(), v.clone()));
            }
        } else {
            warnings.push(format!("dropped disallowed env key {k}"));
        }
    }
    // Deterministic env order for display, diffing, and tests.
    env.sort();

    let checks = preflight_checks(req, runtime, &warnings);
    Ok(LaunchPlan {
        checks,
        runtime_id: runtime.id.clone(),
        runtime_name: runtime.name.clone(),
        argv,
        env,
        warnings,
        reasons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::{RuntimeKind, RuntimeSource};
    use std::path::Path;

    fn proton() -> RuntimeInstall {
        RuntimeInstall {
            id: "proton:Proton 9.0".into(),
            kind: RuntimeKind::Proton,
            name: "Proton 9.0".into(),
            version: "9.0".into(),
            executable: PathBuf::from("/steam/steamapps/common/Proton 9.0/proton"),
            source: RuntimeSource::Steam,
            steam_root: Some(PathBuf::from("/steam")),
        }
    }
    fn wine() -> RuntimeInstall {
        RuntimeInstall {
            id: "wine:wine".into(),
            kind: RuntimeKind::Wine,
            name: "wine".into(),
            version: String::new(),
            executable: PathBuf::from("/usr/bin/wine"),
            source: RuntimeSource::SystemPath,
            steam_root: None,
        }
    }
    fn req(kind: BinaryKind) -> LaunchRequest {
        LaunchRequest::new(
            PathBuf::from("/games/Game.exe"),
            kind,
            PathBuf::from("/home/u/.local/share/crabby/compat/game"),
        )
    }

    #[test]
    fn proton_plan_has_compat_env_and_run_verb() {
        let plan =
            build_launch_plan(&req(BinaryKind::PeExecutable), &[proton(), wine()], None).unwrap();
        assert_eq!(plan.argv[1], "run");
        assert_eq!(plan.argv[2], "/games/Game.exe");
        assert!(plan
            .env
            .contains(&("STEAM_COMPAT_CLIENT_INSTALL_PATH".into(), "/steam".into())));
        assert!(plan.env.iter().any(|(k, _)| k == "STEAM_COMPAT_DATA_PATH"));
    }

    #[test]
    fn wine_plan_and_host_tools() {
        let mut r = req(BinaryKind::MsiInstaller);
        r.choice = RuntimeChoice::WineOnly;
        let plan = build_launch_plan(&r, &[proton(), wine()], None).unwrap();
        assert_eq!(
            plan.argv,
            vec!["/usr/bin/wine", "msiexec", "/i", "/games/Game.exe"]
        );
        assert!(plan.env.iter().any(|(k, _)| k == "WINEPREFIX"));
        // Same MSI under Proton is an honest error, not a fake plan.
        let mut r2 = req(BinaryKind::MsiInstaller);
        r2.choice = RuntimeChoice::ProtonOnly;
        assert_eq!(
            build_launch_plan(&r2, &[proton(), wine()], None),
            Err(PlanError::NeedsWineHostTool("msiexec"))
        );
    }

    #[test]
    fn errors_and_env_allowlist() {
        assert_eq!(
            build_launch_plan(&req(BinaryKind::PeExecutable), &[], None),
            Err(PlanError::NoRuntimeInstalled)
        );
        assert_eq!(
            build_launch_plan(&req(BinaryKind::NotWindows), &[wine()], None),
            Err(PlanError::NotAWindowsProgram)
        );
        let mut r = req(BinaryKind::PeExecutable);
        r.extra_env = vec![
            ("LD_PRELOAD".into(), "/tmp/evil.so".into()),
            ("MANGOHUD".into(), "1".into()),
            ("bad-key".into(), "x".into()),
        ];
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        assert!(plan.env.iter().all(|(k, _)| k != "LD_PRELOAD"));
        assert!(plan.env.contains(&("MANGOHUD".into(), "1".into())));
        assert_eq!(plan.warnings.len(), 2);
    }

    #[test]
    fn auto_choice_follows_learned_history() {
        let mut store = FailureStore::new();
        let prog = Path::new("/games/Game.exe");
        for i in 0..2 {
            store.record_failure(
                prog,
                "proton:Proton 9.0",
                Some(1),
                "Library A.dll not found",
                i,
            );
        }
        let plan = build_launch_plan(
            &req(BinaryKind::PeExecutable),
            &[proton(), wine()],
            Some(&store),
        )
        .unwrap();
        assert_eq!(plan.runtime_id, "wine:wine");
        assert!(plan.reasons.iter().any(|r| r.contains("avoided")));
    }
    #[test]
    fn preflight_blocks_arm64_and_warns_relative_paths() {
        let mut r = req(BinaryKind::PeExecutable);
        r.program_arch = Some(PeArch::Arm64);
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        assert!(plan.is_blocked());
        let mut r2 = LaunchRequest::new(
            PathBuf::from("Game.exe"),
            BinaryKind::PeExecutable,
            PathBuf::from("prefix"),
        );
        r2.program_arch = Some(PeArch::X86_64);
        let plan2 = build_launch_plan(&r2, &[wine()], None).unwrap();
        assert!(!plan2.is_blocked());
        assert_eq!(
            plan2
                .checks
                .iter()
                .filter(|c| c.status == CheckStatus::Warn)
                .count(),
            3 // relative program, relative prefix, dry-run notice
        );
    }

    #[test]
    fn duplicate_env_key_last_wins_once() {
        let mut r = req(BinaryKind::PeExecutable);
        r.extra_env = vec![
            ("MANGOHUD".into(), "0".into()),
            ("MANGOHUD".into(), "1".into()),
        ];
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        let hits: Vec<_> = plan.env.iter().filter(|(k, _)| k == "MANGOHUD").collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, "1");
        assert!(plan.warnings.iter().any(|w| w.contains("last value wins")));
    }

    #[test]
    fn virtual_desktop_wraps_wine_but_warns_on_proton() {
        let mut r = req(BinaryKind::PeExecutable);
        r.choice = RuntimeChoice::WineOnly;
        r.desktop = Some(DesktopSpec {
            name: "crabby".into(),
            width: 1920,
            height: 1080,
        });
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        assert_eq!(
            plan.argv[1..3],
            [
                "explorer".to_string(),
                "/desktop=crabby,1920x1080".to_string()
            ]
        );
        r.choice = RuntimeChoice::ProtonOnly;
        let plan = build_launch_plan(&r, &[proton()], None).unwrap();
        assert!(!plan.argv.iter().any(|a| a == "explorer"));
        assert!(plan.warnings.iter().any(|w| w.contains("virtual desktop")));
    }
}

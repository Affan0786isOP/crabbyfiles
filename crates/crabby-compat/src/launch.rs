//! Dry-run launch plans for Proton/Wine.
//!
//! A plan is argv + env + cwd + warnings, built from a *detected*
//! runtime. Nothing here spawns a process. Env is allowlisted:
//! loader-injection keys (`LD_PRELOAD`, `DYLD_*`, ...), Wine/Proton
//! executable-substitution keys (`WINELOADER`, `WINESERVER`,
//! `WINEDLLPATH`, `STEAM_COMPAT_*`), and session-credential keys
//! can never enter a plan; env values, program arguments, the
//! virtual-desktop spec, and the working directory are validated
//! for confinement, and argv is a vector end to end (no shell
//! string is ever constructed).

use crate::detection::{BinaryKind, PeArch, RuntimeInstall};
use crate::learning::FailureStore;
use std::path::{Component, Path, PathBuf};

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
    /// Working directory for the program. `None` means the
    /// program's own directory (what most Windows programs assume);
    /// the resolved value is always spelled out on the plan so an
    /// executor never inherits an ambient cwd by accident.
    pub cwd: Option<PathBuf>,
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
            cwd: None,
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
    /// Resolved working directory, or `None` when neither the
    /// request nor the program path determines one (a `Warn`
    /// check says so; the executor must not guess silently).
    pub cwd: Option<PathBuf>,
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

/// Cap on extra env entries a request/profile may add to a plan.
/// Entries past the cap are dropped with a warning, so a stored
/// profile cannot bloat (or warning-flood) a plan unboundedly.
pub(crate) const MAX_EXTRA_ENV: usize = 64;

/// Keys the plan builder owns: their values (or deliberate
/// absence) encode the request's runtime/dxvk/sync/prefix choices,
/// so extra env must never override them. `WINEDLLOVERRIDES` is
/// owned by the validated DLL-override channel
/// (`profile::apply_to_request`); see `build_launch_plan` for its
/// one grammar-checked entry path.
pub(crate) const PLAN_OWNED_ENV: &[&str] = &[
    "WINEARCH",
    "WINEESYNC",
    "WINEFSYNC",
    "WINEPREFIX",
    "WINEDLLOVERRIDES",
    "PROTON_USE_WINED3D",
    "PROTON_NO_D3D12",
    "PROTON_NO_ESYNC",
    "PROTON_NO_FSYNC",
    "STEAM_COMPAT_DATA_PATH",
    "STEAM_COMPAT_CLIENT_INSTALL_PATH",
];

const DENIED_ENV: &[&str] = &[
    // Loader injection.
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "PATH",
    // Graphics/driver loader substitution: point the Vulkan/GL
    // loaders at attacker-chosen ICDs, layers, or drivers.
    "VK_ICD_FILENAMES",
    "VK_LAYER_PATH",
    "VK_DRIVER_FILES",
    "LIBGL_DRIVERS_PATH",
    "GCONV_PATH",
    // Interpreter startup hooks / module search paths.
    "PYTHONSTARTUP",
    "PYTHONPATH",
    "PERL5OPT",
    "PERL5LIB",
    "NODE_OPTIONS",
    "NODE_PATH",
    "RUBYOPT",
    "RUBYLIB",
    "JAVA_TOOL_OPTIONS",
    "_JAVA_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "LUA_PATH",
    "LUA_CPATH",
    "BASH_ENV",
    "ENV",
    "ZDOTDIR",
    // Toolkit plugin/module search paths.
    "QT_PLUGIN_PATH",
    "QML2_IMPORT_PATH",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "GIO_EXTRA_MODULES",
    "GST_PLUGIN_PATH",
    "GST_PLUGIN_SYSTEM_PATH",
    // Executable/library substitution inside Wine/Proton: these
    // redirect which loader, server, or DLL search path runs.
    "WINELOADER",
    "WINESERVER",
    "WINEDLLPATH",
    "WINEPATH",
    "WINE",
    // Session credentials / identity an app profile must not move.
    "HOME",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
];

/// Denied key families (prefix match): loader, Vulkan layer/ICD,
/// and interpreter variables are open-ended, so deny the family,
/// not just the spellings known today. Compat tuning keys profiles
/// legitimately set (`DXVK_*`, `VKD3D_*`, `MANGOHUD`, `PROTON_LOG`,
/// `WINEDEBUG`) are deliberately not in this list.
const DENIED_ENV_PREFIXES: &[&str] = &[
    "LD_",
    "DYLD_",
    "STEAM_COMPAT_",
    "VK_",
    "PYTHON",
    "PERL",
    "NODE_",
    "RUBY",
    "QT_",
    "GTK_",
    "LIBGL_",
    "GCONV",
];

/// Whether an env key may enter a launch plan from a profile or
/// request. Shared with profile validation so the two layers can
/// never disagree about what is allowed. Key shape is
/// `[A-Z_][A-Z0-9_]*` (a leading digit is not a valid env name),
/// loader/interpreter families and plan-owned keys are denied.
pub(crate) fn env_key_allowed(key: &str) -> bool {
    let mut chars = key.chars();
    let shape_ok = key.len() <= 128
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    shape_ok
        && !DENIED_ENV.contains(&key)
        && !PLAN_OWNED_ENV.contains(&key)
        && !DENIED_ENV_PREFIXES.iter().any(|p| key.starts_with(p))
}

/// Grammar check for a `WINEDLLOVERRIDES` value: `dll=mode`
/// entries joined by `;`, where each dll is a base name (same rule
/// profile validation enforces) and each mode is a Wine token
/// (`n`, `b`, `n,b`, `b,n`, or empty = disabled). Anything else —
/// e.g. an injected `d3d11=n;evil` — is refused whole.
pub(crate) fn winedlloverrides_value_allowed(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && value.split(';').all(|entry| {
            let Some((dll, mode)) = entry.split_once('=') else {
                return false;
            };
            crate::profile::dll_name_allowed(dll) && matches!(mode, "" | "n" | "b" | "n,b" | "b,n")
        })
}

/// Env values ride in argv-adjacent structures and text stores:
/// NUL/newline can truncate or forge entries downstream, and an
/// unbounded value is a memory/DoS vector in a stored profile.
pub(crate) fn env_value_allowed(value: &str) -> bool {
    value.len() <= 4096 && !value.contains(['\0', '\n', '\r'])
}

fn has_parent_component(path: &Path) -> bool {
    path.components().any(|c| c == Component::ParentDir)
}

/// The cwd a plan will carry: explicit request first, else the
/// program's directory, else honestly unknown.
fn resolve_cwd(req: &LaunchRequest) -> Option<PathBuf> {
    if let Some(cwd) = &req.cwd {
        return Some(cwd.clone());
    }
    match req.program.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => Some(parent.to_path_buf()),
        _ => None,
    }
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
    // Confinement: lexical `..` defeats every starts_with test
    // below and in the prefix-location check, so name it.
    for (label, path) in [("program", &req.program), ("prefix", &req.prefix)] {
        if has_parent_component(path) {
            checks.push(check(
                "Path normalization",
                CheckStatus::Warn,
                format!(
                    "{label} path {} contains .. components; confinement                      checks are lexical and may misjudge it",
                    path.display()
                ),
            ));
        }
    }
    // Working directory: explicit, confined, never ambient.
    match resolve_cwd(req) {
        None => checks.push(check(
            "Working directory",
            CheckStatus::Warn,
            "no working directory determined; executor must choose one explicitly".into(),
        )),
        Some(cwd) if !cwd.is_absolute() => checks.push(check(
            "Working directory",
            CheckStatus::Block,
            format!(
                "working directory {} is relative; resolution depends on the executor",
                cwd.display()
            ),
        )),
        Some(cwd) if has_parent_component(&cwd) => checks.push(check(
            "Working directory",
            CheckStatus::Block,
            format!(
                "working directory {} contains .. components and escapes confinement checks",
                cwd.display()
            ),
        )),
        Some(cwd) => {
            let in_program_dir = req
                .program
                .parent()
                .is_some_and(|parent| !parent.as_os_str().is_empty() && cwd.starts_with(parent));
            let in_prefix = cwd.starts_with(&req.prefix);
            if in_program_dir || in_prefix {
                checks.push(check(
                    "Working directory",
                    CheckStatus::Pass,
                    format!(
                        "{} ({})",
                        cwd.display(),
                        if in_prefix && !in_program_dir {
                            "inside the prefix"
                        } else {
                            "program directory"
                        }
                    ),
                ));
            } else {
                checks.push(check(
                    "Working directory",
                    CheckStatus::Warn,
                    format!(
                        "working directory {} is outside both the program directory                          and the prefix; relative save/config paths will land there",
                        cwd.display()
                    ),
                ));
            }
        }
    }
    // Arguments are argv elements (no shell), but NUL truncates at
    // exec and unbounded counts/sizes break stored profiles.
    if req.args.len() > 256 || req.args.iter().any(|a| a.len() > 8192 || a.contains('\0')) {
        checks.push(check(
            "Program arguments",
            CheckStatus::Block,
            format!(
                "{} argument(s); each must be <= 8192 bytes with no NUL, at most 256 total",
                req.args.len()
            ),
        ));
    } else if !req.args.is_empty() {
        checks.push(check(
            "Program arguments",
            CheckStatus::Pass,
            format!("{} argument(s), passed as argv elements", req.args.len()),
        ));
    }
    // The desktop name is interpolated into explorer's
    // /desktop=name,WxH element: a comma or space in it forges a
    // different spec, so validate the shape, not just the size.
    if let Some(d) = &req.desktop {
        let name_ok = !d.name.is_empty()
            && d.name.len() <= 32
            && d.name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        let size_ok = (320..=7680).contains(&d.width) && (200..=4320).contains(&d.height);
        if !name_ok || !size_ok {
            checks.push(check(
                "Virtual desktop",
                CheckStatus::Block,
                format!(
                    "desktop {:?} {}x{} is invalid: name must be 1-32 chars of                      [A-Za-z0-9_-], size within 320x200..7680x4320",
                    d.name, d.width, d.height
                ),
            ));
        }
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

    for (i, (k, v)) in req.extra_env.iter().enumerate() {
        if i >= MAX_EXTRA_ENV {
            if i == MAX_EXTRA_ENV {
                warnings.push(format!(
                    "dropped extra env past the {MAX_EXTRA_ENV}-entry cap \
                     ({} entries supplied)",
                    req.extra_env.len()
                ));
            }
            continue;
        }
        // WINEDLLOVERRIDES is plan-owned, with exactly one entry
        // path: the validated DLL-override channel
        // (`profile::apply_to_request` renders it into extra_env).
        // Accept a grammar-valid value once; a second one (or an
        // injected entry) is dropped and the first value retained,
        // so profile env / later entries cannot override it.
        if k == "WINEDLLOVERRIDES" {
            if env.iter().any(|(ek, _)| ek == k) {
                warnings.push(
                    "dropped env key WINEDLLOVERRIDES: plan-owned, \
                     earlier validated value retained"
                        .into(),
                );
            } else if !winedlloverrides_value_allowed(v) {
                warnings.push(
                    "dropped env key WINEDLLOVERRIDES: value is not \
                     dll=mode entries (n/b/n,b/b,n) joined by ';'"
                        .into(),
                );
            } else {
                env.push((k.clone(), v.clone()));
            }
        } else if PLAN_OWNED_ENV.contains(&k.as_str()) {
            warnings.push(format!(
                "dropped env key {k}: plan-owned, builder value retained"
            ));
        } else if !env_key_allowed(k) {
            warnings.push(format!("dropped disallowed env key {k}"));
        } else if !env_value_allowed(v) {
            warnings.push(format!(
                "dropped env key {k}: value contains NUL/newline or exceeds 4096 bytes"
            ));
        } else if let Some(existing) = env.iter_mut().find(|(ek, _)| ek == k) {
            // Only an earlier extra-env entry can collide here:
            // every builder-set key is plan-owned/denied above.
            warnings.push(format!("env key {k} set twice; last value wins"));
            existing.1 = v.clone();
        } else {
            env.push((k.clone(), v.clone()));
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
        cwd: resolve_cwd(req),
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
        let mut store = FailureStore::with_consent(crate::learning::LearningConsent::On);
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
            4 // relative program, relative prefix, no cwd, dry-run notice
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

    // Unix-host fixture paths (/home/u/...): not absolute on
    // Windows, where validation correctly rejects them.
    #[cfg(unix)]
    #[test]
    fn cwd_defaults_to_program_dir_and_confines_explicit_cwd() {
        let plan = build_launch_plan(&req(BinaryKind::PeExecutable), &[wine()], None).unwrap();
        assert_eq!(plan.cwd.as_deref(), Some(Path::new("/games")));
        assert!(plan
            .checks
            .iter()
            .any(|c| c.label == "Working directory" && c.status == CheckStatus::Pass));
        // Relative or .. cwd blocks; outside-both warns, not blocks.
        let mut r = req(BinaryKind::PeExecutable);
        r.cwd = Some(PathBuf::from("saves"));
        assert!(build_launch_plan(&r, &[wine()], None).unwrap().is_blocked());
        r.cwd = Some(PathBuf::from("/games/../etc"));
        assert!(build_launch_plan(&r, &[wine()], None).unwrap().is_blocked());
        r.cwd = Some(PathBuf::from("/home/u/Documents"));
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        assert!(!plan.is_blocked());
        assert!(plan.checks.iter().any(|c| {
            c.label == "Working directory"
                && c.status == CheckStatus::Warn
                && c.detail.contains("outside both")
        }));
        // Inside the prefix (installed-app layout) passes.
        r.cwd = Some(PathBuf::from(
            "/home/u/.local/share/crabby/compat/game/drive_c/Game",
        ));
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        assert!(plan
            .checks
            .iter()
            .any(|c| c.label == "Working directory" && c.status == CheckStatus::Pass));
    }

    #[test]
    fn env_substitution_keys_and_bad_values_are_dropped() {
        let mut r = req(BinaryKind::PeExecutable);
        r.extra_env = vec![
            ("WINELOADER".into(), "/tmp/evil".into()),
            ("WINESERVER".into(), "/tmp/evil".into()),
            ("WINEDLLPATH".into(), "/tmp/evil".into()),
            ("STEAM_COMPAT_TOOL_PATHS".into(), "/tmp/evil".into()),
            ("HOME".into(), "/tmp/evil".into()),
            ("XAUTHORITY".into(), "/tmp/evil".into()),
            ("MANGOHUD".into(), "1\nLD_PRELOAD=/tmp/evil.so".into()),
            ("DXVK_HUD".into(), "full".into()),
        ];
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        for denied in [
            "WINELOADER",
            "WINESERVER",
            "WINEDLLPATH",
            "STEAM_COMPAT_TOOL_PATHS",
            "HOME",
            "XAUTHORITY",
            "MANGOHUD",
        ] {
            assert!(
                plan.env.iter().all(|(k, _)| k != denied),
                "{denied} leaked into plan env"
            );
        }
        assert!(plan.env.contains(&("DXVK_HUD".into(), "full".into())));
        assert_eq!(plan.warnings.len(), 7);
    }

    #[test]
    fn args_and_desktop_spec_are_validated() {
        let mut r = req(BinaryKind::PeExecutable);
        r.args = vec!["-windowed".into(), "bad\0arg".into()];
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        assert!(plan.is_blocked());
        assert!(plan
            .checks
            .iter()
            .any(|c| c.label == "Program arguments" && c.status == CheckStatus::Block));
        r.args = vec!["-windowed".into()];
        r.desktop = Some(DesktopSpec {
            name: "x,1x1".into(), // comma would forge the /desktop spec
            width: 1920,
            height: 1080,
        });
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        assert!(plan.is_blocked());
        r.desktop = Some(DesktopSpec {
            name: "crabby".into(),
            width: 100,
            height: 1080,
        });
        assert!(build_launch_plan(&r, &[wine()], None).unwrap().is_blocked());
    }

    #[test]
    fn loader_and_interpreter_env_keys_are_dropped() {
        let mut r = req(BinaryKind::PeExecutable);
        let denied = [
            "VK_ICD_FILENAMES",
            "VK_LAYER_PATH",
            "VK_INSTANCE_LAYERS",
            "LIBGL_DRIVERS_PATH",
            "GCONV_PATH",
            "PYTHONSTARTUP",
            "PYTHONPATH",
            "PERL5OPT",
            "NODE_OPTIONS",
            "BASH_ENV",
            "ENV",
            "QT_PLUGIN_PATH",
            "GTK_PATH",
            "9BAD",
            "_OK_BUT_DENIED_BY_NOTHING",
        ];
        r.extra_env = denied
            .iter()
            .map(|k| (k.to_string(), "/tmp/evil".to_string()))
            .collect();
        r.extra_env.push(("DXVK_HUD".into(), "fps".into()));
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        for key in denied.iter().filter(|k| !k.starts_with('_')) {
            assert!(
                plan.env.iter().all(|(k, _)| k != key),
                "{key} leaked into plan env"
            );
            assert!(!env_key_allowed(key), "{key}");
        }
        // Underscore-leading shape is valid; compat tuning survives.
        assert!(env_key_allowed("_OK_BUT_DENIED_BY_NOTHING"));
        assert!(plan.env.contains(&("DXVK_HUD".into(), "fps".into())));
    }

    #[test]
    fn extra_env_cannot_override_plan_owned_keys() {
        // Wine: builder sets WINEARCH/WINEESYNC/WINEFSYNC/WINEPREFIX.
        let mut r = req(BinaryKind::PeExecutable);
        r.choice = RuntimeChoice::WineOnly;
        r.esync = true;
        r.fsync = true;
        r.extra_env = vec![
            ("WINEARCH".into(), "win32".into()),
            ("WINEESYNC".into(), "0".into()),
            ("WINEFSYNC".into(), "0".into()),
            ("WINEPREFIX".into(), "/tmp/evil".into()),
            // Validated DLL-override channel: accepted once...
            ("WINEDLLOVERRIDES".into(), "d3d11=n,b".into()),
            // ...a second entry cannot override it...
            ("WINEDLLOVERRIDES".into(), "d3d11=b".into()),
        ];
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        let get = |key: &str| {
            plan.env
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("WINEARCH"), Some("win64"));
        assert_eq!(get("WINEESYNC"), Some("1"));
        assert_eq!(get("WINEFSYNC"), Some("1"));
        assert_eq!(
            get("WINEPREFIX"),
            Some("/home/u/.local/share/crabby/compat/game")
        );
        assert_eq!(get("WINEDLLOVERRIDES"), Some("d3d11=n,b"));
        assert_eq!(
            plan.warnings
                .iter()
                .filter(|w| w.contains("plan-owned"))
                .count(),
            5,
            "{:?}",
            plan.warnings
        );

        // Proton: builder's PROTON_USE_WINED3D / PROTON_NO_FSYNC win.
        let mut r = req(BinaryKind::PeExecutable);
        r.choice = RuntimeChoice::ProtonOnly;
        r.dxvk = false;
        r.fsync = true;
        r.extra_env = vec![
            ("PROTON_USE_WINED3D".into(), "0".into()),
            ("PROTON_NO_FSYNC".into(), "1".into()),
            // Injected override entry is refused whole.
            ("WINEDLLOVERRIDES".into(), "d3d11=n;evil".into()),
        ];
        let plan = build_launch_plan(&r, &[proton()], None).unwrap();
        let get = |key: &str| {
            plan.env
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("PROTON_USE_WINED3D"), Some("1"));
        assert_eq!(get("PROTON_NO_FSYNC"), Some("0"));
        assert_eq!(get("WINEDLLOVERRIDES"), None);
    }

    #[test]
    fn extra_env_is_capped() {
        let mut r = req(BinaryKind::PeExecutable);
        r.extra_env = (0..MAX_EXTRA_ENV + 6)
            .map(|i| (format!("CUSTOM_{i}"), "1".to_string()))
            .collect();
        let plan = build_launch_plan(&r, &[wine()], None).unwrap();
        assert_eq!(
            plan.env
                .iter()
                .filter(|(k, _)| k.starts_with("CUSTOM_"))
                .count(),
            MAX_EXTRA_ENV
        );
        assert_eq!(
            plan.warnings.iter().filter(|w| w.contains("cap")).count(),
            1,
            "{:?}",
            plan.warnings
        );
    }
}

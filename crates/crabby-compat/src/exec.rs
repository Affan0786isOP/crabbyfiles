//! Compat execution harness: the layer that can actually run a
//! validated Wine/Proton/QEMU/native command plan — or honestly
//! refuse to.
//!
//! What existed before this module: detection (filesystem probing),
//! dry-run launch/VM/probe *plans*, and failure learning. Nothing
//! spawned a process, so "compat" could describe a launch but never
//! perform one, and there was no ELF side at all (a native Linux
//! binary and a foreign-arch ELF were both just "not Windows").
//!
//! This module adds, in order:
//! 1. **Sniffing** ([`sniff_bytes`]): structural PE (reusing
//!    [`crate::detection::classify_windows_binary`]), ELF (magic,
//!    class, endianness, `e_machine`), MSI/OLE2, batch, and shebang
//!    scripts, from the file's first bytes — never from the name
//!    alone.
//! 2. **Tool probing** ([`probe_tools`]): `wine`/`wine64`/
//!    `wine-staging`, `qemu-system-*`, `qemu-<arch>` (user mode),
//!    and `qemu-img` are looked up in caller-supplied PATH dirs and
//!    reported `Available` only when an executable file is really
//!    there. Absent means `Unavailable` with the searched dirs
//!    named; probing itself never executes a candidate.
//! 3. **Routing** ([`decide_route`]): PE/MSI/batch -> Wine/Proton
//!    when detected, else seamless VM when QEMU exists, else
//!    honestly unavailable; native-arch ELF -> native; foreign ELF
//!    -> `qemu-<arch>` user mode when present, else VM/unavailable;
//!    ARM64 PE -> VM only (x86 Wine cannot run it). Every decision
//!    carries reasons; nothing silently falls back to a fake.
//! 4. **Validated command plans** ([`CommandPlan`]): argv vector
//!    end to end (no shell string is ever executed), absolute
//!    program path re-checked for existence/executability, bounded
//!    argv/env, loader-injection env denied, prefix and disk-image
//!    paths validated (absolute, no `..`, disk image must exist —
//!    the harness never invents or creates one), explicit timeout
//!    and bounded output capture. Display rendering
//!    ([`render_posix_command_line`], [`render_windows_command_line`])
//!    is for logs/UI only and is escaped accordingly.
//! 5. **Execution** ([`execute`]): [`ExecMode::DryRun`] is the
//!    default everywhere and spawns nothing. [`ExecMode::Execute`]
//!    re-validates, re-checks the program still exists (a plan is
//!    not proof at spawn time), optionally creates the Wine prefix
//!    directory (recorded in the outcome), spawns with stdin from
//!    null, filtered inherited env plus plan env, piped
//!    stdout/stderr captured up to a cap with truncation flagged,
//!    enforces the timeout by killing the child, and reports the
//!    real exit code (or signal on Unix). Spawn failure, timeout,
//!    and non-zero exit are distinct outcomes, never success.
//!
//! Honesty: tests drive this harness with *fake* wine/qemu fixture
//! scripts. That proves argv/env/timeout/exit-code plumbing; it is
//! not evidence that real Wine or QEMU runs a real guest program,
//! and nothing here claims otherwise.

use crate::detection::{classify_windows_binary, BinaryKind, PeArch, RuntimeInstall};
use crate::launch::{CheckStatus, LaunchPlan};
use crate::probe::VersionProbePlan;
use crate::vm::VmPlan;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ------------------------------------------------------------ sniffing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfArch {
    X86,
    X86_64,
    Arm,
    Arm64,
    RiscV64,
    Unknown(u16),
}

impl ElfArch {
    pub fn label(self) -> String {
        match self {
            Self::X86 => "x86".into(),
            Self::X86_64 => "x86_64".into(),
            Self::Arm => "arm".into(),
            Self::Arm64 => "aarch64".into(),
            Self::RiscV64 => "riscv64".into(),
            Self::Unknown(m) => format!("unknown e_machine {m}"),
        }
    }
    /// `qemu-<arch>` user-mode binary name for this arch, if QEMU
    /// ships one under a stable name.
    pub fn qemu_user_binary(self) -> Option<&'static str> {
        match self {
            Self::X86 => Some("qemu-i386"),
            Self::X86_64 => Some("qemu-x86_64"),
            Self::Arm => Some("qemu-arm"),
            Self::Arm64 => Some("qemu-aarch64"),
            Self::RiscV64 => Some("qemu-riscv64"),
            Self::Unknown(_) => None,
        }
    }
}

/// Host architecture as far as native ELF execution is concerned.
pub fn host_elf_arch() -> ElfArch {
    if cfg!(target_arch = "x86_64") {
        ElfArch::X86_64
    } else if cfg!(target_arch = "x86") {
        ElfArch::X86
    } else if cfg!(target_arch = "aarch64") {
        ElfArch::Arm64
    } else if cfg!(target_arch = "arm") {
        ElfArch::Arm
    } else if cfg!(target_arch = "riscv64") {
        ElfArch::RiscV64
    } else {
        ElfArch::Unknown(0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sniffed {
    Pe {
        arch: Option<PeArch>,
    },
    MsiInstaller,
    BatchScript,
    Elf {
        arch: ElfArch,
        /// 32 or 64 (EI_CLASS), 0 when the class byte is invalid.
        bits: u8,
        little_endian: bool,
    },
    /// `#!` script; the interpreter line, trimmed and bounded.
    Script {
        interpreter: String,
    },
    Unknown,
}

impl Sniffed {
    pub fn label(&self) -> String {
        match self {
            Self::Pe { arch } => format!(
                "Windows PE{}",
                arch.map(|a| format!(" ({})", a.label()))
                    .unwrap_or_default()
            ),
            Self::MsiInstaller => "Windows MSI installer".into(),
            Self::BatchScript => "Windows batch script".into(),
            Self::Elf { arch, bits, .. } => format!("ELF {bits}-bit ({})", arch.label()),
            Self::Script { interpreter } => format!("script ({interpreter})"),
            Self::Unknown => "unknown format".into(),
        }
    }
}

/// Classify a candidate program from its first bytes. PE/MSI/batch
/// reuse the structural Windows classifier; ELF is parsed from the
/// ident + `e_machine` (offset 18, in the file's own endianness);
/// a truncated or invalid ELF header is `Unknown`, not a guess.
pub fn sniff_bytes(path: &Path, head: &[u8]) -> Sniffed {
    let (kind, arch) = classify_windows_binary(path, head);
    match kind {
        BinaryKind::PeExecutable => return Sniffed::Pe { arch },
        BinaryKind::MsiInstaller => return Sniffed::MsiInstaller,
        BinaryKind::BatchScript => return Sniffed::BatchScript,
        BinaryKind::NotWindows => {}
    }
    if head.len() >= 20 && &head[0..4] == b"\x7fELF" {
        let bits = match head[4] {
            1 => 32,
            2 => 64,
            _ => return Sniffed::Unknown,
        };
        let little_endian = match head[5] {
            1 => true,
            2 => false,
            _ => return Sniffed::Unknown,
        };
        // EI_VERSION must be 1 (current); anything else is not a
        // header we understand well enough to route on.
        if head[6] != 1 {
            return Sniffed::Unknown;
        }
        let machine = if little_endian {
            u16::from_le_bytes([head[18], head[19]])
        } else {
            u16::from_be_bytes([head[18], head[19]])
        };
        let arch = match machine {
            3 => ElfArch::X86,
            62 => ElfArch::X86_64,
            40 => ElfArch::Arm,
            183 => ElfArch::Arm64,
            243 => ElfArch::RiscV64,
            other => ElfArch::Unknown(other),
        };
        return Sniffed::Elf {
            arch,
            bits,
            little_endian,
        };
    }
    if head.starts_with(b"#!") {
        let line = head
            .split(|b| *b == b'\n')
            .next()
            .unwrap_or(&[])
            .iter()
            .take(128)
            .copied()
            .collect::<Vec<u8>>();
        let interpreter = String::from_utf8_lossy(&line[2..]).trim().to_string();
        if !interpreter.is_empty() {
            return Sniffed::Script { interpreter };
        }
    }
    Sniffed::Unknown
}

/// Read just enough of `path` to sniff it (64 KiB covers PE headers
/// with large `e_lfanew` stubs). A read error is reported, not
/// papered over as `Unknown`.
pub fn sniff_file(path: &Path) -> std::io::Result<Sniffed> {
    use std::io::Read as _;
    let mut f = crate::textfmt::open_regular_file(path)?;
    let mut head = vec![0u8; 65536];
    let mut filled = 0;
    while filled < head.len() {
        let n = f.read(&mut head[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    head.truncate(filled);
    Ok(sniff_bytes(path, &head))
}

// ---------------------------------------------------------- tool probing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Wine,
    QemuSystem,
    QemuUser,
    QemuImg,
}

impl ToolKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wine => "Wine",
            Self::QemuSystem => "QEMU (system)",
            Self::QemuUser => "QEMU (user mode)",
            Self::QemuImg => "qemu-img",
        }
    }
}

/// One probed tool. `path: None` is the honest unavailable state;
/// `searched` names where we looked so the user can fix PATH.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolProbe {
    pub kind: ToolKind,
    /// Binary name searched for, e.g. `wine64`, `qemu-aarch64`.
    pub name: String,
    pub path: Option<PathBuf>,
    pub searched: Vec<PathBuf>,
    /// Argv that *would* ask this tool its version (`--version`
    /// for both wine and qemu). Present only when the tool exists;
    /// probing never runs it — execution is [`execute`]'s job,
    /// under an explicit mode.
    pub version_argv: Option<Vec<String>>,
}

impl ToolProbe {
    pub fn is_available(&self) -> bool {
        self.path.is_some()
    }
    pub fn describe(&self) -> String {
        match &self.path {
            Some(p) => format!("{}: {} ({})", self.kind.label(), self.name, p.display()),
            None => format!(
                "{}: {} not found (searched {} PATH dir(s)); unavailable",
                self.kind.label(),
                self.name,
                self.searched.len()
            ),
        }
    }
}

fn is_executable_file(p: &Path) -> bool {
    if !p.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Probe one binary name in `path_dirs`. Pure filesystem check:
/// an existing-but-not-executable file does not count.
///
/// Empty and relative PATH segments are skipped, never searched:
/// an empty segment means "current directory" in PATH semantics
/// and a relative segment resolves against whatever cwd the
/// caller happens to have, so either would let a planted
/// `./wine` in an untrusted directory be probed (and later
/// executed) as the system tool. `searched` reports only the
/// absolute dirs actually searched.
pub fn probe_tool(kind: ToolKind, name: &str, path_dirs: &[PathBuf]) -> ToolProbe {
    let searched: Vec<PathBuf> = path_dirs
        .iter()
        .filter(|d| d.is_absolute())
        .cloned()
        .collect();
    let found = searched
        .iter()
        .map(|d| d.join(name))
        .find(|cand| is_executable_file(cand));
    let version_argv = found
        .as_ref()
        .map(|p| vec![p.to_string_lossy().into_owned(), "--version".to_string()]);
    ToolProbe {
        kind,
        name: name.to_string(),
        path: found,
        searched,
        version_argv,
    }
}

/// The full compat tool set, in preference order per kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolAvailability {
    pub wine: Vec<ToolProbe>,
    pub qemu_system: Vec<ToolProbe>,
    pub qemu_user: Vec<ToolProbe>,
    pub qemu_img: ToolProbe,
}

impl ToolAvailability {
    pub fn first_wine(&self) -> Option<&ToolProbe> {
        self.wine.iter().find(|t| t.is_available())
    }
    pub fn first_qemu_system(&self) -> Option<&ToolProbe> {
        self.qemu_system.iter().find(|t| t.is_available())
    }
    pub fn qemu_user_for(&self, arch: ElfArch) -> Option<&ToolProbe> {
        let name = arch.qemu_user_binary()?;
        self.qemu_user
            .iter()
            .find(|t| t.name == name && t.is_available())
    }
    pub fn describe_lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for t in self
            .wine
            .iter()
            .chain(self.qemu_system.iter())
            .chain(self.qemu_user.iter())
        {
            lines.push(t.describe());
        }
        lines.push(self.qemu_img.describe());
        lines
    }
}

/// Probe every compat tool in `path_dirs` (injectable for fixture
/// tests). Nothing is executed.
pub fn probe_tools(path_dirs: &[PathBuf]) -> ToolAvailability {
    ToolAvailability {
        wine: ["wine-staging", "wine64", "wine"]
            .iter()
            .map(|n| probe_tool(ToolKind::Wine, n, path_dirs))
            .collect(),
        qemu_system: [
            "qemu-system-x86_64",
            "qemu-system-aarch64",
            "qemu-system-i386",
        ]
        .iter()
        .map(|n| probe_tool(ToolKind::QemuSystem, n, path_dirs))
        .collect(),
        qemu_user: [
            "qemu-x86_64",
            "qemu-i386",
            "qemu-aarch64",
            "qemu-arm",
            "qemu-riscv64",
        ]
        .iter()
        .map(|n| probe_tool(ToolKind::QemuUser, n, path_dirs))
        .collect(),
        qemu_img: probe_tool(ToolKind::QemuImg, "qemu-img", path_dirs),
    }
}

// --------------------------------------------------------------- routing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Detected Proton/Wine runtime (launch plan path).
    WineOrProton,
    /// Run the binary directly on this host.
    Native,
    /// Foreign-arch ELF under `qemu-<arch>` user-mode emulation.
    QemuUser,
    /// Full seamless VM (QEMU system emulation).
    SeamlessVm,
    /// No honest way to run this here right now.
    Unavailable,
    /// Not a program format we route at all.
    Reject,
}

impl Route {
    pub fn label(self) -> &'static str {
        match self {
            Self::WineOrProton => "Wine/Proton",
            Self::Native => "native",
            Self::QemuUser => "QEMU user-mode",
            Self::SeamlessVm => "seamless VM",
            Self::Unavailable => "unavailable",
            Self::Reject => "rejected",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteDecision {
    pub route: Route,
    pub sniffed: Sniffed,
    pub reasons: Vec<String>,
}

/// Decide how `sniffed` would run given detected runtimes and
/// probed tools. `host_arch` is a parameter (not read from cfg)
/// so routing is testable for foreign hosts.
pub fn decide_route(
    sniffed: Sniffed,
    runtimes: &[RuntimeInstall],
    tools: &ToolAvailability,
    host_arch: ElfArch,
) -> RouteDecision {
    let mut reasons = vec![format!("sniffed: {}", sniffed.label())];
    let route = match &sniffed {
        Sniffed::Pe { arch } => match arch {
            Some(PeArch::Arm64) => {
                reasons.push(
                    "ARM64 Windows program; x86 Proton/Wine cannot run it without emulation".into(),
                );
                if tools.first_qemu_system().is_some() {
                    reasons.push("QEMU present: seamless VM is the honest route".into());
                    Route::SeamlessVm
                } else {
                    reasons.push("no QEMU either: unavailable, not faked".into());
                    Route::Unavailable
                }
            }
            Some(PeArch::Unknown(m)) => {
                reasons.push(format!(
                    "unknown PE machine type 0x{m:04x}; refusing to guess a runtime"
                ));
                Route::Reject
            }
            _ => {
                if !runtimes.is_empty() {
                    reasons.push(format!(
                        "{} Proton/Wine runtime(s) detected",
                        runtimes.len()
                    ));
                    Route::WineOrProton
                } else if tools.first_wine().is_some() {
                    reasons.push("wine binary on PATH (no managed runtime detected)".into());
                    Route::WineOrProton
                } else if tools.first_qemu_system().is_some() {
                    reasons.push("no Wine/Proton detected; QEMU present, seamless VM route".into());
                    Route::SeamlessVm
                } else {
                    reasons.push(
                        "no Wine/Proton runtime and no QEMU detected; install one first".into(),
                    );
                    Route::Unavailable
                }
            }
        },
        Sniffed::MsiInstaller | Sniffed::BatchScript => {
            // Host tools (msiexec/cmd) exist inside Wine only.
            if runtimes.iter().any(|r| !r.kind.is_proton()) || tools.first_wine().is_some() {
                reasons.push("MSI/batch runs through Wine host tools (msiexec/cmd)".into());
                Route::WineOrProton
            } else if tools.first_qemu_system().is_some() {
                reasons.push("no Wine for host tools; QEMU present, seamless VM route".into());
                Route::SeamlessVm
            } else {
                reasons.push("no Wine and no QEMU detected; unavailable".into());
                Route::Unavailable
            }
        }
        Sniffed::Elf {
            arch,
            bits,
            little_endian,
        } => {
            // e_machine alone does not make a runnable binary:
            // EI_CLASS and endianness must agree with the arch
            // (a 32-bit or big-endian "x86_64" ELF, a 32-bit
            // "aarch64", ... is not native-runnable and the
            // qemu-<arch> user binary would not run it either).
            // The known arches here are all little-endian in
            // their standard ABI; anything else is refused
            // rather than guessed at.
            let expected_bits = match arch {
                ElfArch::X86 | ElfArch::Arm => Some(32),
                ElfArch::X86_64 | ElfArch::Arm64 | ElfArch::RiscV64 => Some(64),
                ElfArch::Unknown(_) => None,
            };
            let inconsistent =
                expected_bits.is_some_and(|expected| *bits != expected || !little_endian);
            if inconsistent {
                reasons.push(format!(
                    "ELF e_machine {} with EI_CLASS {bits}-bit, {}-endian \
                     is inconsistent with that arch's ABI (expected \
                     {}-bit little-endian); refusing to guess",
                    arch.label(),
                    if *little_endian { "little" } else { "big" },
                    expected_bits.unwrap_or(0)
                ));
                Route::Reject
            } else if *arch == host_arch {
                reasons.push(format!(
                    "ELF arch matches host ({}): run natively",
                    host_arch.label()
                ));
                Route::Native
            } else if matches!(arch, ElfArch::Unknown(_)) {
                reasons.push("unknown ELF e_machine; refusing to guess an emulator".into());
                Route::Reject
            } else if let Some(tool) = tools.qemu_user_for(*arch) {
                reasons.push(format!(
                    "foreign ELF ({} on {} host): {} user-mode emulation",
                    arch.label(),
                    host_arch.label(),
                    tool.name
                ));
                Route::QemuUser
            } else if tools.first_qemu_system().is_some() {
                reasons.push(format!(
                    "no {} user-mode binary; QEMU system present, VM route",
                    arch.qemu_user_binary().unwrap_or("qemu-<arch>")
                ));
                Route::SeamlessVm
            } else {
                reasons.push(format!(
                    "foreign ELF and no {} / QEMU detected; unavailable",
                    arch.qemu_user_binary().unwrap_or("qemu-<arch>")
                ));
                Route::Unavailable
            }
        }
        Sniffed::Script { interpreter } => {
            reasons.push(format!(
                "shebang script; native route via its interpreter ({interpreter})"
            ));
            Route::Native
        }
        Sniffed::Unknown => {
            reasons.push("unrecognized format; not offered a compat launch".into());
            Route::Reject
        }
    };
    RouteDecision {
        route,
        sniffed,
        reasons,
    }
}

// -------------------------------------------------------- command plans

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanKind {
    WineLaunch,
    VmLaunch,
    VersionProbe,
    NativeLaunch,
    QemuUserLaunch,
    QemuImg,
}

impl PlanKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::WineLaunch => "Wine/Proton launch",
            Self::VmLaunch => "QEMU VM launch",
            Self::VersionProbe => "version probe",
            Self::NativeLaunch => "native launch",
            Self::QemuUserLaunch => "QEMU user-mode launch",
            Self::QemuImg => "qemu-img image operation",
        }
    }
}

/// A validated, executable command: argv vector, plan env, cwd,
/// timeout, and capture caps. Construct via the `plan_*` builders
/// (which validate), or directly and call [`CommandPlan::validate`]
/// — [`execute`] re-validates either way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandPlan {
    pub kind: PlanKind,
    /// Absolute path to the executable (argv[0] mirrors it).
    pub program: PathBuf,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
    /// `None` = no timeout (long-running VM / game). Probes and
    /// short launches should always set one.
    pub timeout: Option<Duration>,
    /// Per-stream capture cap; excess is drained and flagged
    /// truncated, never buffered unboundedly.
    pub capture_cap_bytes: usize,
    /// Wine prefix / Proton compatdata dir, when this plan has
    /// one. Validated absolute; created on Execute only when
    /// `create_prefix_dir` is set.
    pub prefix: Option<PathBuf>,
    pub create_prefix_dir: bool,
    /// VM disk image, when this plan has one. Must exist; the
    /// harness never creates or grows it implicitly.
    pub disk_image: Option<PathBuf>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecError {
    /// Tool/program absent at plan or spawn time. Honest
    /// unavailable, with what was looked for.
    Unavailable(String),
    /// Plan failed validation; nothing was spawned.
    InvalidPlan(String),
    /// A preflight `Block` check on the source launch plan.
    Blocked(String),
    /// Spawn itself failed (permission, exec format, ...).
    SpawnFailed(String),
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(m) => write!(f, "unavailable: {m}"),
            Self::InvalidPlan(m) => write!(f, "invalid command plan: {m}"),
            Self::Blocked(m) => write!(f, "blocked by preflight: {m}"),
            Self::SpawnFailed(m) => write!(f, "spawn failed: {m}"),
        }
    }
}
impl std::error::Error for ExecError {}

const MAX_ARGV: usize = 512;
const MAX_ARG_BYTES: usize = 32 * 1024;
const MAX_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
pub const DEFAULT_CAPTURE_CAP: usize = 256 * 1024;

/// Env keys that must never ride into a child from a plan:
/// loader injection and executable substitution. Plan-owned keys
/// (`WINEPREFIX`, `STEAM_COMPAT_*`, `PROTON_*`, `WINEDEBUG`, ...)
/// are allowed here because the plan builders set them; profile
/// input was already allowlisted upstream in `launch.rs`.
fn plan_env_key_allowed(key: &str) -> bool {
    const DENIED: &[&str] = &[
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "LD_AUDIT",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
        "PATH",
        "HOME",
        "WINELOADER",
        "WINESERVER",
        "WINEDLLPATH",
        "WINEPATH",
        "WINE",
        "XAUTHORITY",
        "DBUS_SESSION_BUS_ADDRESS",
        "SSH_AUTH_SOCK",
        // Driver/interpreter/toolkit loader substitution, same
        // families the launch builder denies for profile env —
        // a hand-built plan gets no wider door.
        "VK_ICD_FILENAMES",
        "VK_LAYER_PATH",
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
    ];
    const DENIED_PREFIXES: &[&str] = &[
        "LD_", "DYLD_", "VK_", "PYTHON", "PERL", "NODE_", "RUBY", "QT_", "GTK_", "LIBGL_", "GCONV",
    ];
    let mut chars = key.chars();
    key.len() <= 128
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !DENIED.contains(&key)
        && !DENIED_PREFIXES.iter().any(|p| key.starts_with(p))
}

fn validate_abs_no_parent(label: &str, path: &Path) -> Result<(), ExecError> {
    if path.as_os_str().is_empty() {
        return Err(ExecError::InvalidPlan(format!("{label} path is empty")));
    }
    if !path.is_absolute() {
        return Err(ExecError::InvalidPlan(format!(
            "{label} path {} must be absolute (relative resolution depends on the executor's cwd)",
            path.display()
        )));
    }
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(ExecError::InvalidPlan(format!(
            "{label} path {} contains .. components",
            path.display()
        )));
    }
    Ok(())
}

/// Refuse a prefix that is a symlink, or whose existing parent
/// chain contains one. The shallow-root check is spelled-path
/// only and `exists()`/`is_dir()` follow links, so a prefix
/// symlinked to a home/system directory would pass and
/// Wine/Proton would initialize into the target; a symlinked
/// parent likewise redirects `create_dir_all`. Prefix
/// create/delete already refuse symlinked roots/bases
/// (`prefix.rs`) — launch matches. macOS's canonical
/// `/tmp`/`/var`/`/etc` links to `/private/*` are exempt so
/// temp-dir prefixes keep working.
fn validate_prefix_components(prefix: &Path) -> Result<(), ExecError> {
    let mut chain: Vec<&Path> = prefix.ancestors().collect();
    chain.reverse();
    for component in chain {
        let Ok(meta) = std::fs::symlink_metadata(component) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            let canonical_macos = matches!(component.to_str(), Some("/tmp" | "/var" | "/etc"))
                && std::fs::canonicalize(component)
                    .map(|p| p == Path::new("/private").join(component.file_name().unwrap()))
                    .unwrap_or(false);
            if !canonical_macos {
                return Err(ExecError::InvalidPlan(format!(
                    "prefix {} passes through symlinked component {}; refusing to launch into its target",
                    prefix.display(),
                    component.display()
                )));
            }
        } else if component != prefix && !meta.is_dir() {
            return Err(ExecError::InvalidPlan(format!(
                "prefix {} parent {} exists and is not a directory",
                prefix.display(),
                component.display()
            )));
        }
    }
    Ok(())
}

impl CommandPlan {
    /// Full validation, including that the program exists and is
    /// executable *now*. Called by builders and again by
    /// [`execute`] (the filesystem may have changed in between).
    pub fn validate(&self) -> Result<(), ExecError> {
        validate_abs_no_parent("program", &self.program)?;
        if !self.program.exists() {
            return Err(ExecError::Unavailable(format!(
                "{} does not exist; not spawning a guess",
                self.program.display()
            )));
        }
        if !is_executable_file(&self.program) {
            return Err(ExecError::Unavailable(format!(
                "{} exists but is not an executable file",
                self.program.display()
            )));
        }
        if self.argv.is_empty() {
            return Err(ExecError::InvalidPlan("argv is empty".into()));
        }
        if self.argv.len() > MAX_ARGV {
            return Err(ExecError::InvalidPlan(format!(
                "argv has {} elements (max {MAX_ARGV})",
                self.argv.len()
            )));
        }
        // argv[0] must be the validated program, so what was
        // checked is what runs — no substitution between the two.
        if self.argv[0] != self.program.to_string_lossy() {
            return Err(ExecError::InvalidPlan(format!(
                "argv[0] {:?} does not match validated program {}",
                self.argv[0],
                self.program.display()
            )));
        }
        for arg in &self.argv {
            if arg.len() > MAX_ARG_BYTES || arg.contains('\0') {
                return Err(ExecError::InvalidPlan(
                    "argv element exceeds 32 KiB or contains NUL".into(),
                ));
            }
        }
        let mut seen_env: Vec<&str> = Vec::new();
        for (k, v) in &self.env {
            if !plan_env_key_allowed(k) {
                return Err(ExecError::InvalidPlan(format!(
                    "env key {k} is not allowed in a command plan (loader-injection / substitution guard)"
                )));
            }
            if v.len() > 4096 || v.contains(['\0', '\n', '\r']) {
                return Err(ExecError::InvalidPlan(format!(
                    "env value for {k} contains NUL/newline or exceeds 4096 bytes"
                )));
            }
            if seen_env.contains(&k.as_str()) {
                return Err(ExecError::InvalidPlan(format!(
                    "env key {k} set twice in command plan"
                )));
            }
            seen_env.push(k);
        }
        if let Some(cwd) = &self.cwd {
            validate_abs_no_parent("working directory", cwd)?;
            if !cwd.is_dir() {
                return Err(ExecError::Unavailable(format!(
                    "working directory {} does not exist",
                    cwd.display()
                )));
            }
        }
        if let Some(t) = self.timeout {
            if t.is_zero() || t > MAX_TIMEOUT {
                return Err(ExecError::InvalidPlan(format!(
                    "timeout {t:?} outside (0, 24h]"
                )));
            }
        }
        if self.capture_cap_bytes == 0 || self.capture_cap_bytes > 64 * 1024 * 1024 {
            return Err(ExecError::InvalidPlan(
                "capture cap must be within (0, 64 MiB]".into(),
            ));
        }
        if let Some(prefix) = &self.prefix {
            validate_abs_no_parent("prefix", prefix)?;
            // A prefix is a per-app directory; refusing shallow
            // roots keeps a bad plan from turning `/` or a home
            // dir into a Wine prefix.
            if prefix.components().count() < 3 {
                return Err(ExecError::InvalidPlan(format!(
                    "prefix {} is too shallow to be a per-app prefix",
                    prefix.display()
                )));
            }
            if prefix.exists() && !prefix.is_dir() {
                return Err(ExecError::InvalidPlan(format!(
                    "prefix {} exists and is not a directory",
                    prefix.display()
                )));
            }
            validate_prefix_components(prefix)?;
        }
        if let Some(disk) = &self.disk_image {
            validate_abs_no_parent("disk image", disk)?;
            if disk.to_string_lossy().contains([',', '\n', '\r']) {
                return Err(ExecError::InvalidPlan(
                    "disk image path must not contain commas or newlines (QEMU argv safety)".into(),
                ));
            }
            if !disk.is_file() {
                return Err(ExecError::Unavailable(format!(
                    "disk image {} does not exist; the harness does not create one implicitly (qemu-img create is an explicit step)",
                    disk.display()
                )));
            }
        }
        Ok(())
    }
}

fn base_plan(kind: PlanKind, argv: Vec<String>) -> Result<CommandPlan, ExecError> {
    let program = argv
        .first()
        .map(PathBuf::from)
        .ok_or_else(|| ExecError::InvalidPlan("argv is empty".into()))?;
    Ok(CommandPlan {
        kind,
        program,
        argv,
        env: Vec::new(),
        cwd: None,
        timeout: None,
        capture_cap_bytes: DEFAULT_CAPTURE_CAP,
        prefix: None,
        create_prefix_dir: false,
        disk_image: None,
        notes: Vec::new(),
    })
}

/// Turn a dry-run [`LaunchPlan`] into an executable command plan.
/// Refuses when preflight blocked the launch, and re-derives the
/// prefix from the plan env (`WINEPREFIX` /
/// `STEAM_COMPAT_DATA_PATH`) so prefix validation cannot be
/// skipped by a hand-built plan.
pub fn plan_wine_launch(
    plan: &LaunchPlan,
    timeout: Option<Duration>,
    create_prefix_dir: bool,
) -> Result<CommandPlan, ExecError> {
    if plan.is_blocked() {
        let blocks: Vec<String> = plan
            .checks
            .iter()
            .filter(|c| c.status == CheckStatus::Block)
            .map(|c| format!("{}: {}", c.label, c.detail))
            .collect();
        return Err(ExecError::Blocked(blocks.join("; ")));
    }
    let mut cmd = base_plan(PlanKind::WineLaunch, plan.argv.clone())?;
    cmd.env = plan.env.clone();
    cmd.cwd = plan.cwd.clone();
    cmd.timeout = timeout;
    cmd.create_prefix_dir = create_prefix_dir;
    cmd.prefix = plan
        .env
        .iter()
        .find(|(k, _)| k == "WINEPREFIX" || k == "STEAM_COMPAT_DATA_PATH")
        .map(|(_, v)| PathBuf::from(v));
    if cmd.prefix.is_none() {
        return Err(ExecError::InvalidPlan(
            "launch plan carries no WINEPREFIX / STEAM_COMPAT_DATA_PATH".into(),
        ));
    }
    cmd.notes.push(format!(
        "runtime {} ({})",
        plan.runtime_name, plan.runtime_id
    ));
    cmd.validate()?;
    Ok(cmd)
}

/// Turn a dry-run [`VmPlan`] into an executable command plan.
/// `disk_image` must already exist (see [`CommandPlan::validate`]);
/// a VM normally has no timeout, but one may be set for tests and
/// smoke boots.
pub fn plan_vm_launch(
    plan: &VmPlan,
    disk_image: PathBuf,
    timeout: Option<Duration>,
) -> Result<CommandPlan, ExecError> {
    let mut cmd = base_plan(PlanKind::VmLaunch, plan.argv.clone())?;
    cmd.timeout = timeout;
    cmd.disk_image = Some(disk_image);
    cmd.notes = plan.steps.clone();
    if !plan.kvm {
        cmd.notes
            .push("TCG software emulation (no KVM): expect a very slow guest".into());
    }
    cmd.validate()?;
    Ok(cmd)
}

/// Executable version probe from a [`VersionProbePlan`] (Wine) or
/// a probed tool's `version_argv` (QEMU). Short timeout enforced:
/// a version query that hangs is a broken install.
pub fn plan_version_probe_exec(plan: &VersionProbePlan) -> Result<CommandPlan, ExecError> {
    let mut cmd = base_plan(PlanKind::VersionProbe, plan.argv.clone())?;
    cmd.env = plan.env.clone();
    cmd.timeout = Some(Duration::from_secs(u64::from(plan.timeout_secs.max(1))));
    cmd.notes = plan.notes.clone();
    cmd.validate()?;
    Ok(cmd)
}

pub fn plan_tool_version_probe(tool: &ToolProbe) -> Result<CommandPlan, ExecError> {
    let argv = tool.version_argv.clone().ok_or_else(|| {
        ExecError::Unavailable(format!(
            "{} ({}) not found; no version probe to run",
            tool.kind.label(),
            tool.name
        ))
    })?;
    let mut cmd = base_plan(PlanKind::VersionProbe, argv)?;
    if tool.kind == ToolKind::Wine {
        cmd.env.push(("WINEDEBUG".into(), "-all".into()));
    }
    cmd.timeout = Some(Duration::from_secs(5));
    cmd.validate()?;
    Ok(cmd)
}

/// Native launch of a host-arch ELF / script, argv as given.
pub fn plan_native_launch(
    program: PathBuf,
    args: &[String],
    cwd: Option<PathBuf>,
    timeout: Option<Duration>,
) -> Result<CommandPlan, ExecError> {
    let mut argv = vec![program.to_string_lossy().into_owned()];
    argv.extend(args.iter().cloned());
    let mut cmd = base_plan(PlanKind::NativeLaunch, argv)?;
    cmd.cwd = cwd;
    cmd.timeout = timeout;
    cmd.validate()?;
    Ok(cmd)
}

/// Foreign-arch ELF under a probed `qemu-<arch>` binary. The
/// emulator must be the probed one; a missing emulator is
/// `Unavailable`, never a bare-name spawn hoping PATH agrees.
pub fn plan_qemu_user_launch(
    tool: &ToolProbe,
    program: PathBuf,
    args: &[String],
    timeout: Option<Duration>,
) -> Result<CommandPlan, ExecError> {
    let emulator = tool.path.clone().ok_or_else(|| {
        ExecError::Unavailable(format!(
            "{} not found in searched PATH dirs; cannot emulate {}",
            tool.name,
            program.display()
        ))
    })?;
    validate_abs_no_parent("program", &program)?;
    if !program.is_file() {
        return Err(ExecError::Unavailable(format!(
            "program {} does not exist",
            program.display()
        )));
    }
    let mut argv = vec![
        emulator.to_string_lossy().into_owned(),
        program.to_string_lossy().into_owned(),
    ];
    argv.extend(args.iter().cloned());
    let mut cmd = base_plan(PlanKind::QemuUserLaunch, argv)?;
    cmd.timeout = timeout;
    cmd.notes.push(format!(
        "user-mode emulation via {}; guest syscalls are translated, \
         this is not a full VM and not native speed",
        tool.name
    ));
    cmd.validate()?;
    Ok(cmd)
}

// ------------------------------------------------- display escaping only
//
// Execution never goes through a shell or a command-line string.
// These renderers exist so logs/UI can show a plan faithfully;
// each escapes for its target grammar and is unit-tested with
// hostile inputs (quotes, $, backticks, trailing backslashes).

/// POSIX shell single-quote escaping: safe bare words pass
/// through, everything else is single-quoted with `'\''` for
/// embedded quotes.
pub fn shell_escape_posix(arg: &str) -> String {
    if arg.is_empty() {
        return "''".into();
    }
    let safe = arg.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '_' | '-' | '.' | '/' | ':' | '=' | ',' | '+' | '@' | '%')
    });
    if safe {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

pub fn render_posix_command_line(plan: &CommandPlan) -> String {
    let mut parts: Vec<String> = plan
        .env
        .iter()
        .map(|(k, v)| format!("{k}={}", shell_escape_posix(v)))
        .collect();
    parts.extend(plan.argv.iter().map(|a| shell_escape_posix(a)));
    parts.join(" ")
}

/// Windows `CommandLineToArgvW`-compatible quoting: quote when the
/// arg is empty or contains space/quote; backslashes double only
/// before a quote or at the end; quotes are `\"`.
pub fn windows_escape_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                out.push(c);
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

pub fn render_windows_command_line(plan: &CommandPlan) -> String {
    plan.argv
        .iter()
        .map(|a| windows_escape_arg(a))
        .collect::<Vec<_>>()
        .join(" ")
}

// ------------------------------------------------------------- execution

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecMode {
    /// Validate and render only; spawn nothing. The default.
    DryRun,
    /// Actually spawn, after re-validation. Callers must only
    /// pass this on explicit user confirmation.
    Execute,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecOutcome {
    /// Dry-run: validated, rendered, nothing spawned.
    NotRun {
        rendered_posix: String,
        notes: Vec<String>,
    },
    /// Child ran to completion (any exit code, including non-zero
    /// — that is the program's verdict, reported faithfully).
    Completed {
        exit_code: Option<i32>,
        /// Unix signal number when killed by a signal.
        signal: Option<i32>,
        stdout: String,
        stderr: String,
        stdout_truncated: bool,
        stderr_truncated: bool,
        elapsed: Duration,
        notes: Vec<String>,
    },
    /// Timeout hit; the child was killed and reaped.
    TimedOut {
        stdout: String,
        stderr: String,
        stdout_truncated: bool,
        stderr_truncated: bool,
        elapsed: Duration,
        notes: Vec<String>,
    },
}

impl ExecOutcome {
    pub fn describe(&self) -> String {
        match self {
            Self::NotRun { rendered_posix, .. } => {
                format!("dry run (nothing executed): {rendered_posix}")
            }
            Self::Completed {
                exit_code,
                signal,
                elapsed,
                ..
            } => match (exit_code, signal) {
                (Some(code), _) => format!("exited with code {code} in {elapsed:?}"),
                (None, Some(sig)) => format!("killed by signal {sig} in {elapsed:?}"),
                _ => format!("exited (no code reported) in {elapsed:?}"),
            },
            Self::TimedOut { elapsed, .. } => {
                format!("timed out after {elapsed:?}; child killed")
            }
        }
    }
}

/// Whether an inherited env key may ride into a child. This is
/// an *allowlist* of session keys a Wine/QEMU/native child
/// legitimately needs — identity, display, locale, XDG dirs.
/// Everything else is dropped, which by construction excludes
/// credentials (`SSH_AUTH_SOCK`, `XAUTHORITY`, `*_TOKEN`,
/// `*_API_KEY`, `*_SECRET`, the D-Bus session address), loader
/// keys (`LD_*`/`DYLD_*`, `VK_*`), and interpreter hooks
/// (`PYTHON*`, `NODE_OPTIONS`, ...) that an ambient environment
/// might carry, without having to enumerate them. Plan env is
/// applied on top of what survives.
fn inherited_env_key_allowed(key: &str) -> bool {
    matches!(
        key,
        "HOME"
            | "PATH"
            | "DISPLAY"
            | "WAYLAND_DISPLAY"
            | "XDG_RUNTIME_DIR"
            | "XDG_SESSION_TYPE"
            | "XDG_CONFIG_HOME"
            | "XDG_DATA_HOME"
            | "XDG_CACHE_HOME"
            | "LANG"
            | "USER"
            | "LOGNAME"
            | "SHELL"
            | "TERM"
            | "TMPDIR"
    ) || key.starts_with("LC_")
}

fn inherited_env_filtered() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(k, v)| {
            let k = k.to_string_lossy().into_owned();
            if inherited_env_key_allowed(&k) {
                Some((k, v.to_string_lossy().into_owned()))
            } else {
                None
            }
        })
        .collect()
}

/// Chunks buffered between a reader thread and the collector.
/// Bounded so a flooding child cannot make the harness buffer
/// unbounded output in the channel while the collector is
/// between drains: at most this many 8 KiB chunks per stream are
/// ever in flight, the reader blocks (applying pipe backpressure
/// to the child) when the channel is full, and the collector
/// drains/discards past its capture cap.
const READER_CHANNEL_CHUNKS: usize = 16;

/// Reader threads forward chunks over a bounded channel instead
/// of returning at EOF: a daemonized grandchild (wineserver is
/// the canonical case) can hold the pipe open long after the
/// direct child exits, and joining on EOF would hang the harness
/// on a process it no longer owns. The collector caps what it
/// keeps and drains/discards the rest so the child never blocks
/// on a full pipe while it runs; after the grace drain the
/// receiver is dropped, the reader's next send fails, and the
/// thread exits instead of buffering for a dead collector.
fn spawn_reader(pipe: Option<impl Read + Send + 'static>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(READER_CHANNEL_CHUNKS);
    std::thread::spawn(move || {
        if let Some(mut pipe) = pipe {
            let mut buf = [0u8; 8192];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    });
    rx
}

struct Capture {
    kept: Vec<u8>,
    truncated: bool,
    cap: usize,
}

impl Capture {
    fn new(cap: usize) -> Self {
        Self {
            kept: Vec::new(),
            truncated: false,
            cap,
        }
    }
    fn absorb(&mut self, chunk: &[u8]) {
        if self.kept.len() < self.cap {
            let take = (self.cap - self.kept.len()).min(chunk.len());
            self.kept.extend_from_slice(&chunk[..take]);
            if take < chunk.len() {
                self.truncated = true;
            }
        } else if !chunk.is_empty() {
            self.truncated = true;
        }
    }
    fn drain(&mut self, rx: &std::sync::mpsc::Receiver<Vec<u8>>) {
        // Bounded per call: a child flooding faster than the
        // collector drains must not starve the timeout check in
        // the wait loop. Excess stays in the bounded channel /
        // pipe (backpressure), never in unbounded memory, and is
        // discarded by later drains once past the capture cap.
        for _ in 0..(READER_CHANNEL_CHUNKS * 4) {
            match rx.try_recv() {
                Ok(chunk) => self.absorb(&chunk),
                Err(_) => break,
            }
        }
    }
    /// After the child exits, collect whatever is still in flight
    /// for a short grace period, then stop — a grandchild holding
    /// the pipe must not hang the harness.
    fn drain_grace(&mut self, rx: &std::sync::mpsc::Receiver<Vec<u8>>, grace: Duration) {
        let deadline = Instant::now() + grace;
        loop {
            self.drain(rx);
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(20))) {
                Ok(chunk) => self.absorb(&chunk),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
            }
        }
        self.drain(rx);
    }
}

/// Run (or dry-run) a validated command plan.
///
/// Dry-run still validates, so "would run" is never claimed for a
/// plan whose program/prefix/disk is missing. Execute re-validates,
/// creates the prefix dir only when the plan opted in (and says
/// so in the outcome notes), and never uses a shell.
pub fn execute(plan: &CommandPlan, mode: ExecMode) -> Result<ExecOutcome, ExecError> {
    plan.validate()?;
    let mut notes = plan.notes.clone();
    if mode == ExecMode::DryRun {
        notes.push(format!(
            "{} plan validated; dry run, nothing executed",
            plan.kind.label()
        ));
        if let Some(t) = plan.timeout {
            notes.push(format!("timeout would be {t:?}"));
        }
        return Ok(ExecOutcome::NotRun {
            rendered_posix: render_posix_command_line(plan),
            notes,
        });
    }

    if plan.create_prefix_dir {
        if let Some(prefix) = &plan.prefix {
            if !prefix.exists() {
                std::fs::create_dir_all(prefix).map_err(|e| {
                    ExecError::SpawnFailed(format!(
                        "could not create prefix {}: {e}",
                        prefix.display()
                    ))
                })?;
                notes.push(format!(
                    "created prefix directory {} (Wine/Proton initializes it on first launch)",
                    prefix.display()
                ));
            }
            // Re-check after creation: a component swapped for a
            // symlink between validate and create must not send
            // Wine/Proton into the link target.
            validate_prefix_components(prefix)?;
        }
    }

    let mut command = Command::new(&plan.program);
    command
        .args(&plan.argv[1..])
        .env_clear()
        .envs(inherited_env_filtered())
        .envs(plan.env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = &plan.cwd {
        command.current_dir(cwd);
    }
    let started = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|e| ExecError::SpawnFailed(format!("{}: {e}", plan.program.display())))?;
    let stdout_rx = spawn_reader(child.stdout.take());
    let stderr_rx = spawn_reader(child.stderr.take());
    let mut stdout_cap = Capture::new(plan.capture_cap_bytes);
    let mut stderr_cap = Capture::new(plan.capture_cap_bytes);

    let deadline = plan.timeout.map(|t| started + t);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                stdout_cap.drain(&stdout_rx);
                stderr_cap.drain(&stderr_rx);
                if let Some(deadline) = deadline {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ExecError::SpawnFailed(format!(
                    "waiting on {}: {e}",
                    plan.program.display()
                )));
            }
        }
    };
    let elapsed = started.elapsed();
    stdout_cap.drain_grace(&stdout_rx, Duration::from_millis(250));
    stderr_cap.drain_grace(&stderr_rx, Duration::from_millis(250));
    let stdout_truncated = stdout_cap.truncated;
    let stderr_truncated = stderr_cap.truncated;
    let stdout = String::from_utf8_lossy(&stdout_cap.kept).into_owned();
    let stderr = String::from_utf8_lossy(&stderr_cap.kept).into_owned();

    match status {
        None => {
            notes.push(
                "direct child killed on timeout; grandchildren it spawned                  (e.g. wineserver) are not guaranteed to be reaped"
                    .into(),
            );
            Ok(ExecOutcome::TimedOut {
                stdout,
                stderr,
                stdout_truncated,
                stderr_truncated,
                elapsed,
                notes,
            })
        }
        Some(status) => {
            #[cfg(unix)]
            let signal = {
                use std::os::unix::process::ExitStatusExt;
                status.signal()
            };
            #[cfg(not(unix))]
            let signal = None;
            Ok(ExecOutcome::Completed {
                exit_code: status.code(),
                signal,
                stdout,
                stderr,
                stdout_truncated,
                stderr_truncated,
                elapsed,
                notes,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::testutil::fixture_dir;
    use crate::detection::{RuntimeKind, RuntimeSource};
    use crate::launch::{build_launch_plan, LaunchRequest, RuntimeChoice};
    use crate::vm::{build_vm_plan, HostCaps, SeamlessVmSpec};

    fn pe_head(machine: u16) -> Vec<u8> {
        let mut head = vec![0u8; 0x90];
        head[0] = b'M';
        head[1] = b'Z';
        head[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        head[0x80..0x84].copy_from_slice(b"PE\0\0");
        head[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        head
    }

    fn elf_head(machine: u16, bits: u8, little: bool) -> Vec<u8> {
        let mut head = vec![0u8; 64];
        head[0..4].copy_from_slice(b"\x7fELF");
        head[4] = if bits == 64 { 2 } else { 1 };
        head[5] = if little { 1 } else { 2 };
        head[6] = 1;
        let bytes = if little {
            machine.to_le_bytes()
        } else {
            machine.to_be_bytes()
        };
        head[18..20].copy_from_slice(&bytes);
        head
    }

    #[cfg(unix)]
    fn make_exe(path: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn wine_install(exe: PathBuf) -> RuntimeInstall {
        RuntimeInstall {
            id: "wine:wine".into(),
            kind: RuntimeKind::Wine,
            name: "wine".into(),
            version: String::new(),
            executable: exe,
            source: RuntimeSource::SystemPath,
            steam_root: None,
        }
    }

    #[test]
    fn sniff_pe_elf_script_and_garbage() {
        assert_eq!(
            sniff_bytes(Path::new("/x/Game.exe"), &pe_head(0x8664)),
            Sniffed::Pe {
                arch: Some(PeArch::X86_64)
            }
        );
        assert_eq!(
            sniff_bytes(Path::new("/x/tool"), &elf_head(62, 64, true)),
            Sniffed::Elf {
                arch: ElfArch::X86_64,
                bits: 64,
                little_endian: true
            }
        );
        // Big-endian e_machine is read in file endianness.
        assert_eq!(
            sniff_bytes(Path::new("/x/tool"), &elf_head(183, 64, false)),
            Sniffed::Elf {
                arch: ElfArch::Arm64,
                bits: 64,
                little_endian: false
            }
        );
        assert_eq!(
            sniff_bytes(Path::new("/x/run.sh"), b"#!/bin/sh\necho hi\n"),
            Sniffed::Script {
                interpreter: "/bin/sh".into()
            }
        );
        // Renamed text, truncated ELF, bad ELF class: unknown.
        assert_eq!(
            sniff_bytes(Path::new("/x/Game.exe"), b"not a program"),
            Sniffed::Unknown
        );
        assert_eq!(
            sniff_bytes(Path::new("/x/tool"), b"\x7fELF\x02"),
            Sniffed::Unknown
        );
        let mut bad = elf_head(62, 64, true);
        bad[4] = 9;
        assert_eq!(sniff_bytes(Path::new("/x/tool"), &bad), Sniffed::Unknown);
    }

    #[test]
    fn probe_tools_honest_about_absence() {
        let dir = fixture_dir("exec-probe");
        let tools = probe_tools(std::slice::from_ref(&dir));
        assert!(tools.first_wine().is_none());
        assert!(tools.first_qemu_system().is_none());
        assert!(!tools.qemu_img.is_available());
        assert!(tools.qemu_img.describe().contains("unavailable"));
        // Version probe of an absent tool is an error, not a plan.
        assert!(matches!(
            plan_tool_version_probe(&tools.qemu_img),
            Err(ExecError::Unavailable(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn probe_finds_fake_tools_and_skips_non_executable() {
        let dir = fixture_dir("exec-probe-fake");
        make_exe(&dir.join("wine64"), "#!/bin/sh\necho wine-9.0\n");
        make_exe(
            &dir.join("qemu-system-x86_64"),
            "#!/bin/sh\necho QEMU emulator version 8.2.0\n",
        );
        // Present but not executable: must not count as available.
        std::fs::write(dir.join("qemu-img"), b"nope").unwrap();
        let tools = probe_tools(std::slice::from_ref(&dir));
        let wine = tools.first_wine().unwrap();
        assert_eq!(wine.name, "wine64");
        assert_eq!(
            wine.version_argv.as_ref().unwrap()[1],
            "--version".to_string()
        );
        assert!(tools.first_qemu_system().is_some());
        assert!(!tools.qemu_img.is_available());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn routing_matrix() {
        let empty = probe_tools(&[]);
        let pe = Sniffed::Pe {
            arch: Some(PeArch::X86_64),
        };
        // No runtime, no QEMU: unavailable, never faked.
        let d = decide_route(pe.clone(), &[], &empty, ElfArch::X86_64);
        assert_eq!(d.route, Route::Unavailable);
        // With a detected runtime: Wine/Proton.
        let d = decide_route(
            pe,
            &[wine_install(PathBuf::from("/usr/bin/wine"))],
            &empty,
            ElfArch::X86_64,
        );
        assert_eq!(d.route, Route::WineOrProton);
        // ARM64 PE never routes to x86 Wine.
        let d = decide_route(
            Sniffed::Pe {
                arch: Some(PeArch::Arm64),
            },
            &[wine_install(PathBuf::from("/usr/bin/wine"))],
            &empty,
            ElfArch::X86_64,
        );
        assert_eq!(d.route, Route::Unavailable);
        // Native ELF vs foreign ELF without emulator.
        let elf = Sniffed::Elf {
            arch: ElfArch::X86_64,
            bits: 64,
            little_endian: true,
        };
        assert_eq!(
            decide_route(elf.clone(), &[], &empty, ElfArch::X86_64).route,
            Route::Native
        );
        assert_eq!(
            decide_route(elf, &[], &empty, ElfArch::Arm64).route,
            Route::Unavailable
        );
        assert_eq!(
            decide_route(Sniffed::Unknown, &[], &empty, ElfArch::X86_64).route,
            Route::Reject
        );
    }

    #[cfg(unix)]
    #[test]
    fn foreign_elf_routes_to_fake_qemu_user() {
        let dir = fixture_dir("exec-route-qemu-user");
        make_exe(&dir.join("qemu-aarch64"), "#!/bin/sh\nexit 0\n");
        let tools = probe_tools(std::slice::from_ref(&dir));
        let d = decide_route(
            Sniffed::Elf {
                arch: ElfArch::Arm64,
                bits: 64,
                little_endian: true,
            },
            &[],
            &tools,
            ElfArch::X86_64,
        );
        assert_eq!(d.route, Route::QemuUser);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn escaping_posix_and_windows() {
        assert_eq!(shell_escape_posix("/usr/bin/wine"), "/usr/bin/wine");
        assert_eq!(shell_escape_posix(""), "''");
        assert_eq!(shell_escape_posix("a b"), "'a b'");
        assert_eq!(shell_escape_posix("it's"), "'it'\\''s'");
        assert_eq!(shell_escape_posix("$(rm -rf /)"), "'$(rm -rf /)'");
        assert_eq!(shell_escape_posix("a`b`"), "'a`b`'");
        assert_eq!(windows_escape_arg("plain"), "plain");
        assert_eq!(windows_escape_arg(""), "\"\"");
        assert_eq!(windows_escape_arg("a b"), "\"a b\"");
        assert_eq!(windows_escape_arg("a\"b"), "\"a\\\"b\"");
        // Trailing backslash doubles before the closing quote.
        assert_eq!(windows_escape_arg("C:\\dir\\"), "C:\\dir\\");
        assert_eq!(
            windows_escape_arg("C:\\Program Files\\"),
            "\"C:\\Program Files\\\\\""
        );
    }

    #[cfg(unix)]
    #[test]
    fn fake_wine_launch_dry_run_then_execute() {
        let dir = fixture_dir("exec-fake-wine");
        let fake_wine = dir.join("bin/wine");
        // Fake wine: echoes argv + prefix, exits 7. Proves the
        // harness plumbing only — not real Wine behavior.
        make_exe(
            &fake_wine,
            "#!/bin/sh\necho \"fake-wine args: $@\"\necho \"prefix=$WINEPREFIX\"\necho oops >&2\nexit 7\n",
        );
        let program = dir.join("games/Game.exe");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, pe_head(0x8664)).unwrap();
        let prefix = dir.join("compat/game-prefix");
        let mut req = LaunchRequest::new(program, BinaryKind::PeExecutable, prefix.clone());
        req.program_arch = Some(PeArch::X86_64);
        req.choice = RuntimeChoice::WineOnly;
        req.args = vec!["--level=2".into(), "two words".into()];
        let launch = build_launch_plan(&req, &[wine_install(fake_wine)], None).unwrap();
        let cmd = plan_wine_launch(&launch, Some(Duration::from_secs(10)), true).unwrap();
        assert_eq!(cmd.prefix.as_deref(), Some(prefix.as_path()));

        // Dry run: validated, rendered with escaping, no spawn,
        // prefix not created.
        let out = execute(&cmd, ExecMode::DryRun).unwrap();
        match &out {
            ExecOutcome::NotRun { rendered_posix, .. } => {
                assert!(rendered_posix.contains("'two words'"), "{rendered_posix}");
                assert!(rendered_posix.contains("WINEPREFIX="), "{rendered_posix}");
            }
            other => panic!("expected NotRun, got {other:?}"),
        }
        assert!(!prefix.exists(), "dry run must not create the prefix");

        // Execute: real spawn of the fixture, exit code + streams
        // captured, prefix dir created and noted.
        let out = execute(&cmd, ExecMode::Execute).unwrap();
        match &out {
            ExecOutcome::Completed {
                exit_code,
                stdout,
                stderr,
                notes,
                ..
            } => {
                assert_eq!(*exit_code, Some(7));
                assert!(stdout.contains("fake-wine args:"), "{stdout}");
                assert!(stdout.contains("--level=2"), "{stdout}");
                assert!(
                    stdout.contains(&format!("prefix={}", prefix.display())),
                    "{stdout}"
                );
                assert!(stderr.contains("oops"), "{stderr}");
                assert!(
                    notes.iter().any(|n| n.contains("created prefix")),
                    "{notes:?}"
                );
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        assert!(prefix.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_and_capture_truncates() {
        let dir = fixture_dir("exec-timeout");
        let sleeper = dir.join("sleeper");
        make_exe(&sleeper, "#!/bin/sh\necho start\nsleep 30\n");
        let cmd = plan_native_launch(sleeper, &[], None, Some(Duration::from_millis(300))).unwrap();
        let out = execute(&cmd, ExecMode::Execute).unwrap();
        match &out {
            ExecOutcome::TimedOut {
                stdout, elapsed, ..
            } => {
                assert!(stdout.contains("start"), "{stdout}");
                assert!(*elapsed < Duration::from_secs(10), "{elapsed:?}");
            }
            other => panic!("expected TimedOut, got {other:?}"),
        }

        let loud = dir.join("loud");
        make_exe(
            &loud,
            "#!/bin/sh\ni=0; while [ $i -lt 5000 ]; do echo 0123456789; i=$((i+1)); done\n",
        );
        let mut cmd = plan_native_launch(loud, &[], None, Some(Duration::from_secs(10))).unwrap();
        cmd.capture_cap_bytes = 1024;
        let out = execute(&cmd, ExecMode::Execute).unwrap();
        match &out {
            ExecOutcome::Completed {
                exit_code,
                stdout,
                stdout_truncated,
                ..
            } => {
                assert_eq!(*exit_code, Some(0));
                assert_eq!(stdout.len(), 1024);
                assert!(*stdout_truncated);
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fake_qemu_vm_plan_requires_existing_disk() {
        let dir = fixture_dir("exec-fake-qemu");
        let fake_qemu = dir.join("bin/qemu-system-x86_64");
        make_exe(&fake_qemu, "#!/bin/sh\necho \"fake-qemu: $@\"\nexit 0\n");
        let disk = dir.join("vm/windows.qcow2");
        let spec = SeamlessVmSpec::windows_default("windows-apps", disk.clone());
        let host = HostCaps {
            kvm_available: false,
            host_ram_mib: 0,
            host_cpus: 8,
            qemu_present: true,
            virtiofsd_present: false,
            swtpm_present: false,
        };
        let vm_plan = build_vm_plan(&spec, &host, &fake_qemu.to_string_lossy()).unwrap();
        // Disk image missing: unavailable, harness invents nothing.
        let err = plan_vm_launch(&vm_plan, disk.clone(), Some(Duration::from_secs(5))).unwrap_err();
        assert!(matches!(err, ExecError::Unavailable(_)), "{err}");
        assert!(!disk.exists());
        // With a (fixture) disk file present, dry-run + execute
        // against the fake qemu prove argv plumbing only.
        std::fs::create_dir_all(disk.parent().unwrap()).unwrap();
        std::fs::write(&disk, b"QFI\xfb fixture, not a real qcow2").unwrap();
        let cmd = plan_vm_launch(&vm_plan, disk, Some(Duration::from_secs(5))).unwrap();
        assert!(matches!(
            execute(&cmd, ExecMode::DryRun).unwrap(),
            ExecOutcome::NotRun { .. }
        ));
        match execute(&cmd, ExecMode::Execute).unwrap() {
            ExecOutcome::Completed {
                exit_code, stdout, ..
            } => {
                assert_eq!(exit_code, Some(0));
                assert!(stdout.contains("fake-qemu:"), "{stdout}");
                assert!(stdout.contains("format=qcow2"), "{stdout}");
                assert!(stdout.contains("accel=tcg"), "{stdout}");
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn validation_rejects_substitution_and_injection() {
        let dir = fixture_dir("exec-validate");
        let fake = dir.join("wine");
        make_exe(&fake, "#!/bin/sh\nexit 0\n");
        let mut cmd = plan_native_launch(fake.clone(), &[], None, None).unwrap();
        // argv[0] swapped after validation: refused at execute.
        cmd.argv[0] = "/bin/sh".into();
        assert!(matches!(
            execute(&cmd, ExecMode::DryRun),
            Err(ExecError::InvalidPlan(_))
        ));
        // Loader-injection env: refused.
        let mut cmd = plan_native_launch(fake.clone(), &[], None, None).unwrap();
        cmd.env.push(("LD_PRELOAD".into(), "/tmp/evil.so".into()));
        assert!(matches!(
            execute(&cmd, ExecMode::Execute),
            Err(ExecError::InvalidPlan(_))
        ));
        // Relative program: refused.
        let mut cmd = plan_native_launch(fake, &[], None, None).unwrap();
        cmd.program = PathBuf::from("wine");
        cmd.argv[0] = "wine".into();
        assert!(matches!(
            execute(&cmd, ExecMode::DryRun),
            Err(ExecError::InvalidPlan(_))
        ));
        // Program deleted between plan and execute: unavailable.
        let gone = dir.join("gone");
        make_exe(&gone, "#!/bin/sh\nexit 0\n");
        let cmd = plan_native_launch(gone.clone(), &[], None, None).unwrap();
        std::fs::remove_file(&gone).unwrap();
        assert!(matches!(
            execute(&cmd, ExecMode::Execute),
            Err(ExecError::Unavailable(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_prefix_and_parent_are_refused() {
        let dir = fixture_dir("exec-prefix-symlink");
        let fake = dir.join("bin/wine");
        make_exe(&fake, "#!/bin/sh\nexit 0\n");
        let victim = dir.join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep.txt"), "keep").unwrap();
        let mut cmd = plan_native_launch(fake.clone(), &[], None, None).unwrap();
        // Prefix itself a symlink into the victim: refused, and
        // execute must not create/initialize anything there.
        let linked = dir.join("compat/game-prefix");
        std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&victim, &linked).unwrap();
        cmd.prefix = Some(linked);
        cmd.create_prefix_dir = true;
        assert!(matches!(
            execute(&cmd, ExecMode::Execute),
            Err(ExecError::InvalidPlan(_))
        ));
        // Dangling symlinked prefix: exists() is false, still refused.
        let dangling = dir.join("compat/dangling-prefix");
        std::os::unix::fs::symlink(dir.join("nowhere"), &dangling).unwrap();
        cmd.prefix = Some(dangling);
        assert!(matches!(cmd.validate(), Err(ExecError::InvalidPlan(_))));
        // Symlinked parent component with a not-yet-created prefix.
        let linked_parent = dir.join("linked-parent");
        std::os::unix::fs::symlink(&victim, &linked_parent).unwrap();
        cmd.prefix = Some(linked_parent.join("game-prefix"));
        assert!(matches!(
            execute(&cmd, ExecMode::Execute),
            Err(ExecError::InvalidPlan(_))
        ));
        assert_eq!(
            std::fs::read_to_string(victim.join("keep.txt")).unwrap(),
            "keep"
        );
        assert!(!victim.join("game-prefix").exists());
        // A plain prefix still validates.
        cmd.prefix = Some(dir.join("compat/plain-prefix"));
        assert!(cmd.validate().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocked_launch_plan_is_refused() {
        // ARM64 PE produces a Block preflight check; the executor
        // must refuse rather than spawn Wine anyway.
        let mut req = LaunchRequest::new(
            PathBuf::from("/games/Game.exe"),
            BinaryKind::PeExecutable,
            PathBuf::from("/home/u/.local/share/crabby/compat/game"),
        );
        req.program_arch = Some(PeArch::Arm64);
        req.choice = RuntimeChoice::WineOnly;
        let launch =
            build_launch_plan(&req, &[wine_install(PathBuf::from("/usr/bin/wine"))], None).unwrap();
        assert!(launch.is_blocked());
        assert!(matches!(
            plan_wine_launch(&launch, None, false),
            Err(ExecError::Blocked(_))
        ));
    }

    #[test]
    fn inherited_env_is_an_allowlist() {
        for key in [
            "HOME",
            "PATH",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "XDG_SESSION_TYPE",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "USER",
            "LOGNAME",
            "SHELL",
            "TERM",
            "TMPDIR",
        ] {
            assert!(inherited_env_key_allowed(key), "{key} should be inherited");
        }
        for key in [
            "SSH_AUTH_SOCK",
            "XAUTHORITY",
            "DBUS_SESSION_BUS_ADDRESS",
            "GITHUB_TOKEN",
            "OPENAI_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "VK_ICD_FILENAMES",
            "VK_LAYER_PATH",
            "PYTHONPATH",
            "PYTHONSTARTUP",
            "NODE_OPTIONS",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "WINELOADER",
            "RANDOM_AMBIENT_KEY",
        ] {
            assert!(!inherited_env_key_allowed(key), "{key} must be dropped");
        }
        // The live filter agrees: nothing outside the allowlist.
        assert!(inherited_env_filtered()
            .iter()
            .all(|(k, _)| inherited_env_key_allowed(k)));
    }

    #[test]
    fn probe_tool_skips_empty_and_relative_path_segments() {
        // Only empty/relative segments: nothing is searched, so a
        // planted ./wine can never be probed as the system tool.
        let probe = probe_tool(
            ToolKind::Wine,
            "wine",
            &[PathBuf::new(), PathBuf::from("."), PathBuf::from("bin")],
        );
        assert!(probe.path.is_none());
        assert!(probe.searched.is_empty(), "{:?}", probe.searched);

        // Relative segments before a real absolute dir are skipped,
        // not searched; the absolute dir still finds the tool.
        #[cfg(unix)]
        {
            let dir = fixture_dir("exec-probe-relative");
            make_exe(&dir.join("wine"), "#!/bin/sh\nexit 0\n");
            let probe = probe_tool(
                ToolKind::Wine,
                "wine",
                &[PathBuf::new(), PathBuf::from("relative"), dir.clone()],
            );
            assert_eq!(probe.path.as_deref(), Some(dir.join("wine").as_path()));
            assert_eq!(probe.searched, vec![dir.clone()]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn elf_class_and_endianness_must_match_arch() {
        let empty = probe_tools(&[]);
        let route = |arch, bits, little, host| {
            decide_route(
                Sniffed::Elf {
                    arch,
                    bits,
                    little_endian: little,
                },
                &[],
                &empty,
                host,
            )
            .route
        };
        // Consistent headers route as before.
        assert_eq!(
            route(ElfArch::X86_64, 64, true, ElfArch::X86_64),
            Route::Native
        );
        assert_eq!(route(ElfArch::X86, 32, true, ElfArch::X86), Route::Native);
        assert_eq!(
            route(ElfArch::Arm64, 64, true, ElfArch::Arm64),
            Route::Native
        );
        // e_machine matches the host but EI_CLASS/endianness do
        // not: never native, never guessed at.
        assert_eq!(
            route(ElfArch::X86_64, 32, true, ElfArch::X86_64),
            Route::Reject
        );
        assert_eq!(
            route(ElfArch::X86_64, 64, false, ElfArch::X86_64),
            Route::Reject
        );
        assert_eq!(
            route(ElfArch::Arm64, 32, true, ElfArch::Arm64),
            Route::Reject
        );
        assert_eq!(route(ElfArch::X86, 64, true, ElfArch::X86), Route::Reject);
        // Inconsistent foreign ELF is rejected, not sent to qemu.
        assert_eq!(
            route(ElfArch::Arm64, 64, false, ElfArch::X86_64),
            Route::Reject
        );
        assert_eq!(
            route(ElfArch::RiscV64, 32, true, ElfArch::X86_64),
            Route::Reject
        );
    }

    #[cfg(unix)]
    #[test]
    fn flooding_child_is_drained_and_discarded_past_cap() {
        // Far more output than the bounded reader channel holds:
        // the collector must keep draining/discarding so the child
        // finishes instead of deadlocking on a full pipe/channel,
        // while keeping only the capture cap.
        let dir = fixture_dir("exec-flood");
        let loud = dir.join("loud");
        make_exe(
            &loud,
            "#!/bin/sh\ni=0; while [ $i -lt 50000 ]; do echo 0123456789; i=$((i+1)); done\n",
        );
        let mut cmd = plan_native_launch(loud, &[], None, Some(Duration::from_secs(20))).unwrap();
        cmd.capture_cap_bytes = 1024;
        // ETXTBSY flake: a parallel test's fork can briefly hold
        // the just-written fixture open. Retry the spawn only.
        let mut out = execute(&cmd, ExecMode::Execute);
        for _ in 0..40 {
            match &out {
                Err(ExecError::SpawnFailed(m)) if m.contains("Text file busy") => {
                    std::thread::sleep(Duration::from_millis(50));
                    out = execute(&cmd, ExecMode::Execute);
                }
                _ => break,
            }
        }
        let out = out.unwrap();
        match &out {
            ExecOutcome::Completed {
                exit_code,
                stdout,
                stdout_truncated,
                ..
            } => {
                assert_eq!(*exit_code, Some(0));
                assert_eq!(stdout.len(), 1024);
                assert!(*stdout_truncated);
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

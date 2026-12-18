//! Proton/Wine runtime detection by filesystem probing.
//!
//! Roots are injectable ([`ProbeRoots`]) so tests build fixture
//! trees instead of depending on the host. Detection never runs a
//! candidate binary (no `--version` execution): a runtime is only
//! reported when its executable file exists. Version labels come
//! from directory names, which is how Steam, Bottles, Lutris, and
//! Heroic all lay runtimes out on disk.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuntimeKind {
    Proton,
    GeProton,
    Wine,
    WineStaging,
}

impl RuntimeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Proton => "Proton",
            Self::GeProton => "GE-Proton",
            Self::Wine => "Wine",
            Self::WineStaging => "Wine Staging",
        }
    }
    pub fn is_proton(self) -> bool {
        matches!(self, Self::Proton | Self::GeProton)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeSource {
    Steam,
    SteamCompatibilityTools,
    Bottles,
    Lutris,
    Heroic,
    SystemPath,
    Custom,
}

impl RuntimeSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::SteamCompatibilityTools => "Steam compatibilitytools.d",
            Self::Bottles => "Bottles",
            Self::Lutris => "Lutris",
            Self::Heroic => "Heroic",
            Self::SystemPath => "System PATH",
            Self::Custom => "Custom root",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeInstall {
    /// Stable id, e.g. `proton:Proton 9.0` or `wine:/usr/bin/wine`.
    pub id: String,
    pub kind: RuntimeKind,
    /// Display name from the install directory, e.g. `Proton 9.0`.
    pub name: String,
    /// Version label parsed from the name (`9.0`, `GE-Proton9-20`),
    /// empty when the layout carries none (system Wine).
    pub version: String,
    pub executable: PathBuf,
    pub source: RuntimeSource,
    /// Steam client root, needed for `STEAM_COMPAT_CLIENT_INSTALL_PATH`.
    pub steam_root: Option<PathBuf>,
}

impl RuntimeInstall {
    /// Sort key: Proton family first, then newest version first.
    fn rank(&self) -> (u8, Vec<u32>) {
        let family = if self.kind.is_proton() { 0 } else { 1 };
        (family, parse_version_key(&self.version))
    }
}

/// Injectable probe roots. `from_env` is the real machine; tests
/// point every field at a fixture tree.
#[derive(Clone, Debug, Default)]
pub struct ProbeRoots {
    pub home: PathBuf,
    pub path_dirs: Vec<PathBuf>,
    /// Extra directories scanned like Steam roots (custom installs).
    pub extra_steam_roots: Vec<PathBuf>,
}

impl ProbeRoots {
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let path_dirs = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        Self {
            home,
            path_dirs,
            extra_steam_roots: Vec::new(),
        }
    }

    fn steam_roots(&self) -> Vec<(PathBuf, RuntimeSource)> {
        let mut roots = vec![
            (self.home.join(".steam/steam"), RuntimeSource::Steam),
            (self.home.join(".local/share/Steam"), RuntimeSource::Steam),
            (
                self.home
                    .join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
                RuntimeSource::Steam,
            ),
            (
                self.home.join("snap/steam/common/.local/share/Steam"),
                RuntimeSource::Steam,
            ),
        ];
        roots.extend(
            self.extra_steam_roots
                .iter()
                .cloned()
                .map(|p| (p, RuntimeSource::Custom)),
        );
        roots
    }
}

/// Numeric version key: `9.0-4` -> [9,0,4], `GE-Proton9-20` -> [9,20].
/// Non-numeric runs are separators; empty version sorts lowest.
pub fn parse_version_key(version: &str) -> Vec<u32> {
    let mut key = Vec::new();
    let mut cur: Option<u32> = None;
    for ch in version.chars() {
        if let Some(d) = ch.to_digit(10) {
            cur = Some(cur.unwrap_or(0).saturating_mul(10).saturating_add(d));
        } else if let Some(n) = cur.take() {
            key.push(n);
        }
    }
    if let Some(n) = cur {
        key.push(n);
    }
    key
}

fn is_executable_file(p: &Path) -> bool {
    if !p.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(p) {
            return meta.permissions().mode() & 0o111 != 0;
        }
        false
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Refuse a directory path whose existing components include a
/// symlink or a non-directory. Socket binds and config writes
/// below such a path would land in the link target, not where
/// the spelled path says. macOS's canonical `/tmp`, `/var`,
/// and `/etc` links to `/private/*` and Linux's canonical
/// `/dev/shm` link to `/run/shm` are exempt so temp-dir and
/// default shm paths keep working there; the exemption is
/// spelled-path only and the canonical target must match
/// exactly.
pub(crate) fn refuse_symlinked_dir_components(dir: &Path, what: &str) -> Result<(), String> {
    for component in dir.ancestors() {
        if component.as_os_str().is_empty() {
            continue;
        }
        match std::fs::symlink_metadata(component) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let canonical_ok = (matches!(component.to_str(), Some("/tmp" | "/var" | "/etc"))
                    && std::fs::canonicalize(component)
                        .map(|c| c == Path::new("/private").join(component.file_name().unwrap()))
                        .unwrap_or(false))
                    || (component == Path::new("/dev/shm")
                        && std::fs::canonicalize(component)
                            .map(|c| c == Path::new("/run/shm"))
                            .unwrap_or(false));
                if !canonical_ok {
                    return Err(format!(
                        "{what} {} passes through symlinked component {}; refusing",
                        dir.display(),
                        component.display()
                    ));
                }
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(format!(
                    "{what} {} passes through non-directory {}; refusing",
                    dir.display(),
                    component.display()
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "{what} {} does not exist; create it first",
                    component.display()
                ));
            }
            Err(e) => {
                return Err(format!("cannot inspect {}: {e}", component.display()));
            }
        }
    }
    Ok(())
}

/// Read a text file with a hard size cap. Oversize is proven by
/// reading cap+1 bytes rather than trusting metadata (which a
/// growing file can outrun), and non-regular files (fifo,
/// device) are refused instead of blocking. Symlinks to a
/// regular file are followed, matching the reads this replaces.
/// Note: #493 adds the same helper to textfmt.rs for the text
/// stores; the integrator may dedupe to one copy at union.
pub(crate) fn read_bounded_text(path: &Path, cap: u64) -> std::io::Result<String> {
    crate::textfmt::read_bounded_text(path, cap)
}

/// Runtime install roots hold a handful of versions; cap the
/// listing so a planted tree with millions of entries cannot
/// make detection collect (and stat) them all.
const MAX_CHILD_DIRS: usize = 4096;

fn child_dirs(dir: &Path) -> Vec<PathBuf> {
    child_dirs_capped(dir, MAX_CHILD_DIRS, MAX_CHILD_DIRS * 2)
}

fn child_dirs_capped(dir: &Path, cap: usize, scanned_cap: usize) -> Vec<PathBuf> {
    // Cap scanned entries as well as collected dirs: a root
    // full of non-directory entries would otherwise be stat-ed
    // entry by entry without bound before `take(cap)` bites.
    let mut out: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .take(scanned_cap)
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .take(cap)
            .collect(),
        Err(_) => Vec::new(),
    };
    out.sort();
    out
}

fn dir_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn version_from_name(name: &str, kind: RuntimeKind) -> String {
    // "Proton 9.0" -> "9.0"; "Proton - Experimental" -> "Experimental";
    // "GE-Proton9-20" -> "9-20"; "wine-ge-8-26" -> "8-26".
    let lower = name.to_ascii_lowercase();
    for prefix in ["ge-proton", "proton", "wine-ge-", "wine-"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let rest = rest.trim_start_matches([' ', '-', '_']);
            if !rest.is_empty() {
                // Preserve original casing for labels like Experimental.
                let start = name.len() - rest.len();
                return name[start..].trim().to_string();
            }
        }
    }
    if kind.is_proton() {
        String::new()
    } else {
        name.to_string()
    }
}

fn kind_from_name(name: &str, default: RuntimeKind) -> RuntimeKind {
    let lower = name.to_ascii_lowercase();
    if lower.contains("ge-proton") || lower.starts_with("ge-") {
        RuntimeKind::GeProton
    } else if lower.contains("staging") {
        RuntimeKind::WineStaging
    } else {
        default
    }
}

fn push_unique(out: &mut Vec<RuntimeInstall>, install: RuntimeInstall) {
    // Dedupe by executable path: ~/.steam/steam is usually a symlink
    // to ~/.local/share/Steam, so the same Proton appears twice.
    let key =
        std::fs::canonicalize(&install.executable).unwrap_or_else(|_| install.executable.clone());
    let dup = out.iter().any(|i| {
        std::fs::canonicalize(&i.executable).unwrap_or_else(|_| i.executable.clone()) == key
    });
    if !dup {
        out.push(install);
    }
}

/// Probe all known layouts. Returns installs sorted Proton-first,
/// newest version first within a family. Empty when nothing is
/// installed — that is a real answer, not an error.
pub fn detect_runtimes(roots: &ProbeRoots) -> Vec<RuntimeInstall> {
    let mut out: Vec<RuntimeInstall> = Vec::new();

    // Steam: steamapps/common/Proton*/proton and
    // compatibilitytools.d/*/proton (GE-Proton lives here).
    for (root, source) in roots.steam_roots() {
        let common = root.join("steamapps/common");
        for dir in child_dirs(&common) {
            let name = dir_name(&dir);
            if !name.to_ascii_lowercase().starts_with("proton") {
                continue;
            }
            let exe = dir.join("proton");
            if is_executable_file(&exe) {
                let kind = kind_from_name(&name, RuntimeKind::Proton);
                push_unique(
                    &mut out,
                    RuntimeInstall {
                        id: format!("proton:{name}"),
                        kind,
                        version: version_from_name(&name, kind),
                        name,
                        executable: exe,
                        source,
                        steam_root: Some(root.clone()),
                    },
                );
            }
        }
        let compat = root.join("compatibilitytools.d");
        for dir in child_dirs(&compat) {
            let exe = dir.join("proton");
            if is_executable_file(&exe) {
                let name = dir_name(&dir);
                let kind = kind_from_name(&name, RuntimeKind::Proton);
                push_unique(
                    &mut out,
                    RuntimeInstall {
                        id: format!("proton:{name}"),
                        kind,
                        version: version_from_name(&name, kind),
                        name,
                        executable: exe,
                        source: RuntimeSource::SteamCompatibilityTools,
                        steam_root: Some(root.clone()),
                    },
                );
            }
        }
    }

    // Runner managers: <root>/<runner>/bin/wine (Bottles, Lutris)
    // and Heroic's tools/{proton,wine}/<name>/{proton,bin/wine}.
    let runner_roots: [(PathBuf, RuntimeSource); 3] = [
        (
            roots.home.join(".local/share/bottles/runners"),
            RuntimeSource::Bottles,
        ),
        (
            roots.home.join(".local/share/lutris/runners/wine"),
            RuntimeSource::Lutris,
        ),
        (
            roots
                .home
                .join(".var/app/com.usebottles.bottles/data/bottles/runners"),
            RuntimeSource::Bottles,
        ),
    ];
    for (root, source) in runner_roots {
        for dir in child_dirs(&root) {
            for cand in [dir.join("bin/wine"), dir.join("bin/wine64")] {
                if is_executable_file(&cand) {
                    let name = dir_name(&dir);
                    let kind = kind_from_name(&name, RuntimeKind::Wine);
                    push_unique(
                        &mut out,
                        RuntimeInstall {
                            id: format!("wine:{name}"),
                            kind,
                            version: version_from_name(&name, kind),
                            name,
                            executable: cand,
                            source,
                            steam_root: None,
                        },
                    );
                    break;
                }
            }
        }
    }
    let heroic = roots.home.join(".config/heroic/tools");
    for dir in child_dirs(&heroic.join("proton")) {
        let exe = dir.join("proton");
        if is_executable_file(&exe) {
            let name = dir_name(&dir);
            let kind = kind_from_name(&name, RuntimeKind::Proton);
            push_unique(
                &mut out,
                RuntimeInstall {
                    id: format!("proton:{name}"),
                    kind,
                    version: version_from_name(&name, kind),
                    name,
                    executable: exe,
                    source: RuntimeSource::Heroic,
                    steam_root: None,
                },
            );
        }
    }
    for dir in child_dirs(&heroic.join("wine")) {
        let exe = dir.join("bin/wine");
        if is_executable_file(&exe) {
            let name = dir_name(&dir);
            let kind = kind_from_name(&name, RuntimeKind::Wine);
            push_unique(
                &mut out,
                RuntimeInstall {
                    id: format!("wine:{name}"),
                    kind,
                    version: version_from_name(&name, kind),
                    name,
                    executable: exe,
                    source: RuntimeSource::Heroic,
                    steam_root: None,
                },
            );
        }
    }

    // System PATH: wine / wine64 / wine-staging.
    for (bin, kind) in [
        ("wine-staging", RuntimeKind::WineStaging),
        ("wine64", RuntimeKind::Wine),
        ("wine", RuntimeKind::Wine),
    ] {
        for dir in &roots.path_dirs {
            let exe = dir.join(bin);
            if is_executable_file(&exe) {
                push_unique(
                    &mut out,
                    RuntimeInstall {
                        id: format!("wine:{}", exe.display()),
                        kind,
                        name: bin.to_string(),
                        version: String::new(),
                        executable: exe,
                        source: RuntimeSource::SystemPath,
                        steam_root: None,
                    },
                );
                break; // first PATH hit wins, like the shell
            }
        }
    }

    out.sort_by(|a, b| {
        let (fa, va) = a.rank();
        let (fb, vb) = b.rank();
        fa.cmp(&fb)
            .then_with(|| vb.cmp(&va))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

// ------------------------------------------------------- PE inspection

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryKind {
    PeExecutable,
    MsiInstaller,
    BatchScript,
    NotWindows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeArch {
    X86,
    X86_64,
    Arm64,
    Unknown(u16),
}

impl PeArch {
    pub fn label(self) -> String {
        match self {
            Self::X86 => "x86".into(),
            Self::X86_64 => "x86_64".into(),
            Self::Arm64 => "arm64".into(),
            Self::Unknown(m) => format!("unknown machine 0x{m:04x}"),
        }
    }
}

/// Classify a candidate program from its first bytes + extension.
/// PE files are verified structurally (MZ stub, `PE\0\0` signature
/// at the `e_lfanew` offset, COFF machine type) so a renamed text
/// file is not offered a Wine launch.
pub fn classify_windows_binary(path: &Path, head: &[u8]) -> (BinaryKind, Option<PeArch>) {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "msi" {
        // MSI is an OLE2 compound file: D0 CF 11 E0 A1 B1 1A E1.
        const OLE2: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        if head.len() >= 8 && head[..8] == OLE2 {
            return (BinaryKind::MsiInstaller, None);
        }
        return (BinaryKind::NotWindows, None);
    }
    if ext == "bat" || ext == "cmd" {
        return (BinaryKind::BatchScript, None);
    }
    if head.len() < 0x40 || &head[0..2] != b"MZ" {
        return (BinaryKind::NotWindows, None);
    }
    let e_lfanew = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]) as usize;
    if e_lfanew + 6 > head.len() || &head[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return (BinaryKind::NotWindows, None);
    }
    let machine = u16::from_le_bytes([head[e_lfanew + 4], head[e_lfanew + 5]]);
    let arch = match machine {
        0x014c => PeArch::X86,
        0x8664 => PeArch::X86_64,
        0xaa64 => PeArch::Arm64,
        other => PeArch::Unknown(other),
    };
    (BinaryKind::PeExecutable, Some(arch))
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    pub fn fixture_dir(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("crabby-compat-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub fn make_exe(path: &std::path::Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;

    #[test]
    fn child_dirs_listing_is_capped() {
        let root = fixture_dir("child-dirs-cap");
        for i in 0..6 {
            std::fs::create_dir_all(root.join(format!("v{i}"))).unwrap();
        }
        std::fs::write(root.join("afile"), b"x").unwrap();
        assert_eq!(child_dirs_capped(&root, 3, 8192).len(), 3);
        // Scanned cap bites before collection: zero scanned
        // entries yields nothing even though dirs exist.
        assert!(child_dirs_capped(&root, 3, 0).is_empty());
        assert_eq!(child_dirs(&root).len(), 6);
        assert!(child_dirs(&root.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn version_keys_order_numerically() {
        assert!(parse_version_key("9.0") > parse_version_key("8.0-5"));
        assert_eq!(parse_version_key("GE-Proton9-20"), vec![9, 20]);
        assert!(parse_version_key("").is_empty());
        assert!(parse_version_key("10.0") > parse_version_key("9.9"));
    }

    #[test]
    fn detects_steam_proton_ge_bottles_and_path_wine() {
        let home = fixture_dir("detect");
        let steam = home.join(".local/share/Steam");
        make_exe(&steam.join("steamapps/common/Proton 8.0/proton"));
        make_exe(&steam.join("steamapps/common/Proton 9.0/proton"));
        make_exe(&steam.join("steamapps/common/Proton - Experimental/proton"));
        // A non-Proton game dir must not be reported.
        make_exe(&steam.join("steamapps/common/Some Game/run.sh"));
        make_exe(&steam.join("compatibilitytools.d/GE-Proton9-20/proton"));
        make_exe(&home.join(".local/share/bottles/runners/wine-ge-8-26/bin/wine"));
        make_exe(&home.join(".local/share/lutris/runners/wine/lutris-7.2/bin/wine"));
        let bindir = home.join("bin");
        make_exe(&bindir.join("wine"));
        // Non-executable file named wine in an earlier PATH dir is skipped.
        let early = home.join("early-bin");
        std::fs::create_dir_all(&early).unwrap();
        std::fs::write(early.join("wine"), b"not executable").unwrap();

        let roots = ProbeRoots {
            home: home.clone(),
            path_dirs: vec![early, bindir],
            extra_steam_roots: vec![],
        };
        let found = detect_runtimes(&roots);
        let names: Vec<&str> = found.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "GE-Proton9-20",
                "Proton 9.0",
                "Proton 8.0",
                "Proton - Experimental",
                "wine-ge-8-26",
                "lutris-7.2",
                "wine",
            ],
            "{found:#?}"
        );
        assert_eq!(found[0].kind, RuntimeKind::GeProton);
        assert_eq!(found[0].source, RuntimeSource::SteamCompatibilityTools);
        assert_eq!(found[1].version, "9.0");
        assert_eq!(found[1].steam_root.as_deref(), Some(steam.as_path()));
        assert_eq!(found[6].source, RuntimeSource::SystemPath);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn empty_machine_detects_nothing() {
        let home = fixture_dir("empty");
        let roots = ProbeRoots {
            home: home.clone(),
            path_dirs: vec![home.join("nope")],
            extra_steam_roots: vec![],
        };
        assert!(detect_runtimes(&roots).is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    fn pe_bytes(machine: u16) -> Vec<u8> {
        let mut b = vec![0u8; 0x100];
        b[0] = b'M';
        b[1] = b'Z';
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        b
    }

    #[test]
    fn pe_classification_is_structural() {
        let p = Path::new("game.exe");
        assert_eq!(
            classify_windows_binary(p, &pe_bytes(0x8664)),
            (BinaryKind::PeExecutable, Some(PeArch::X86_64))
        );
        assert_eq!(
            classify_windows_binary(p, &pe_bytes(0x014c)).1,
            Some(PeArch::X86)
        );
        // Renamed text file, truncated PE, and bad signature all fail.
        assert_eq!(
            classify_windows_binary(p, b"hello world, not a PE........").0,
            BinaryKind::NotWindows
        );
        let mut bad = pe_bytes(0x8664);
        bad[0x80] = b'X';
        assert_eq!(classify_windows_binary(p, &bad).0, BinaryKind::NotWindows);
        assert_eq!(
            classify_windows_binary(
                Path::new("setup.msi"),
                &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]
            )
            .0,
            BinaryKind::MsiInstaller
        );
        assert_eq!(
            classify_windows_binary(Path::new("run.bat"), b"@echo off").0,
            BinaryKind::BatchScript
        );
    }
}

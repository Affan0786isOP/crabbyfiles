//! Looking Glass planning: IVSHMEM shared-memory sizing, the QEMU
//! device fragment, the tmpfiles.d line that creates the shared
//! file, and the host client config — as a dry-run plan.
//!
//! Honest scope: Looking Glass copies the guest framebuffer through
//! shared memory to a host client, which only pays off with a
//! passed-through GPU (see the VFIO planning slice) and the
//! Looking Glass host service running inside the guest. This
//! module sizes and validates that setup and emits the pieces as
//! data. [`prepare_shm_file`] creates the shared file itself,
//! guarded (exact size, 0660, existing path/symlink refused);
//! nothing loads the kvmfr module, installs anything in the
//! guest, or spawns the client, and no real Looking Glass run
//! is verified.

use crate::vm::GuestOs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct LookingGlassRequest {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub guest: GuestOs,
    /// Shared-memory file the IVSHMEM device maps. Must live on
    /// tmpfs (`/dev/shm/...`) for the copy to stay in RAM.
    pub shm_path: PathBuf,
    /// SPICE port for keyboard/mouse/audio. `None` means display
    /// only: no input reaches the guest through the client.
    pub spice_port: Option<u16>,
    pub client_binary: String,
}

impl Default for LookingGlassRequest {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            guest: GuestOs::Windows,
            shm_path: PathBuf::from("/dev/shm/looking-glass"),
            spice_port: Some(5900),
            client_binary: "looking-glass-client".into(),
        }
    }
}

/// IVSHMEM size in MiB for a resolution: two 32-bit frames plus
/// 10 MiB of header/queue overhead, rounded up to a power of two
/// (the device requires it). Matches the documented table:
/// 1920x1080 -> 32, 2560x1440 -> 64, 3840x2160 -> 128.
pub fn shm_size_mib(width: u32, height: u32) -> u32 {
    let frames = u64::from(width) * u64::from(height) * 4 * 2;
    let needed = frames + 10 * 1024 * 1024;
    let mut mib = 32u64;
    while mib * 1024 * 1024 < needed {
        mib *= 2;
    }
    mib as u32
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookingGlassPlan {
    pub shm_size_mib: u32,
    /// QEMU argv fragments to append to a VM plan.
    pub qemu_fragments: Vec<String>,
    /// tmpfiles.d line creating the shared file at boot. The user
    /// is a placeholder: whoever runs QEMU and the client.
    pub tmpfiles_line: String,
    /// `~/.config/looking-glass/client.ini` contents.
    pub client_ini: String,
    pub client_argv: Vec<String>,
    pub steps: Vec<String>,
    pub warnings: Vec<String>,
}

fn path_problems(path: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let shown = path.display().to_string();
    if !path.is_absolute() {
        problems.push(format!("shm path {shown} is not absolute"));
    }
    if shown.contains(',') {
        problems.push(format!(
            "shm path {shown} contains a comma, which QEMU option parsing would split on"
        ));
    }
    if shown.chars().any(|c| c.is_control() || c.is_whitespace()) {
        problems.push(
            "shm path contains whitespace or control characters (printed \
             prepare steps must stay shell-unambiguous)"
                .into(),
        );
    }
    if path.to_str().is_none() {
        problems.push("shm path must be valid UTF-8".into());
    }
    if shown.ends_with('/') {
        problems.push(format!("shm path {shown} names a directory, not a file"));
    }
    // A `..` component would let /dev/shm/../etc/... pass the
    // tmpfs prefix check while landing off tmpfs (Remy, #402).
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        problems.push(format!("shm path {shown} must not contain .. components"));
    }
    if path.file_name().is_none() {
        problems.push(format!("shm path {shown} names no file"));
    }
    problems
}

pub fn plan_looking_glass(req: &LookingGlassRequest) -> Result<LookingGlassPlan, Vec<String>> {
    let mut errors = Vec::new();
    if !(640..=7680).contains(&req.width) {
        errors.push(format!("width {} outside 640..=7680", req.width));
    }
    if !(480..=4320).contains(&req.height) {
        errors.push(format!("height {} outside 480..=4320", req.height));
    }
    if !(24..=360).contains(&req.refresh_hz) {
        errors.push(format!("refresh {} Hz outside 24..=360", req.refresh_hz));
    }
    errors.extend(path_problems(&req.shm_path));
    if let Some(port) = req.spice_port {
        if port < 1024 {
            errors.push(format!("SPICE port {port} is privileged; use 1024..=65535"));
        }
    }
    if req.client_binary.is_empty()
        || req
            .client_binary
            .chars()
            .any(|c| c.is_control() || matches!(c, ';' | '|' | '&' | '$' | '`'))
    {
        errors.push("client binary name is empty or contains shell metacharacters".into());
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let size = shm_size_mib(req.width, req.height);
    let shm = req.shm_path.display().to_string();
    let mut warnings = Vec::new();
    if !req.shm_path.starts_with("/dev/shm") {
        warnings.push(format!(
            "shm path {shm} is not under /dev/shm; off tmpfs the framebuffer copy hits disk"
        ));
    }
    if req.spice_port.is_none() {
        warnings.push(
            "no SPICE port: the client shows frames but keyboard/mouse/audio do not reach \
             the guest"
                .into(),
        );
    }
    if req.refresh_hz > 60 {
        warnings.push(format!(
            "{} Hz needs the guest display set to the same refresh and a client display \
             that can present it; the shared-memory copy itself is not the bottleneck",
            req.refresh_hz
        ));
    }

    let qemu_fragments = vec![
        "-object".into(),
        format!("memory-backend-file,id=ivshmem,share=on,mem-path={shm},size={size}M"),
        "-device".into(),
        "ivshmem-plain,memdev=ivshmem,bus=pcie.0".into(),
    ];
    // 0660 with the kvm group: QEMU and the client both need rw,
    // other local users get nothing (the file is a live framebuffer).
    let tmpfiles_line = format!("f {shm} 0660 <user> kvm -");
    let mut client_ini = format!("[app]\nshmFile={shm}\n");
    if let Some(port) = req.spice_port {
        client_ini.push_str(&format!("[spice]\nhost=127.0.0.1\nport={port}\n"));
    }

    let mut steps = vec![
        format!(
            "Create the shared file at boot via tmpfiles.d ({size} MiB for {}x{}): {tmpfiles_line} \
             (replace <user> with the account running QEMU and the client, and add it to the \
             kvm group)",
            req.width, req.height
        ),
        "Append the IVSHMEM fragments to the VM's QEMU argv; the guest needs a passed-through \
         GPU for this to beat SPICE display (see VFIO planning)"
            .into(),
        match req.guest {
            GuestOs::Windows => format!(
                "Install the Looking Glass host service inside the Windows guest and set the \
                 passed-through GPU's display to {}x{} @ {} Hz (a dummy plug may be needed \
                 if no monitor is attached)",
                req.width, req.height, req.refresh_hz
            ),
            GuestOs::Linux => format!(
                "Run the Looking Glass host inside the Linux guest at {}x{} @ {} Hz; it needs \
                 access to the passed-through GPU's framebuffer",
                req.width, req.height, req.refresh_hz
            ),
        },
    ];
    if let Some(port) = req.spice_port {
        steps.push(format!(
            "Expose SPICE on 127.0.0.1:{port} in the VM plan for keyboard/mouse/audio; keep it \
             loopback-only"
        ));
    }
    steps.push(
        "Write client.ini to ~/.config/looking-glass/client.ini and start the client after \
         the VM; Crabby spawns neither"
            .into(),
    );

    Ok(LookingGlassPlan {
        shm_size_mib: size,
        qemu_fragments,
        tmpfiles_line,
        client_ini,
        client_argv: vec![req.client_binary.clone()],
        steps,
        warnings,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedShm {
    pub path: PathBuf,
    pub size_mib: u32,
    pub size_bytes: u64,
}

/// Create the IVSHMEM shared file for a validated request: exact
/// planned size, mode 0660 on Unix (the file is a live
/// framebuffer; other local users get nothing). Guarded: the
/// request must plan cleanly, the parent directory must already
/// exist, and an existing target — file, directory, or symlink,
/// dangling or not — is refused, never replaced or truncated
/// (a running VM/client may be mapping it). A partial file is
/// removed if sizing or permissions fail. Creates nothing else:
/// no tmpfiles.d entry, no client.ini, no client spawn.
pub fn prepare_shm_file(req: &LookingGlassRequest) -> Result<PreparedShm, Vec<String>> {
    let plan = plan_looking_glass(req)?;
    let path = &req.shm_path;
    let shown = path.display().to_string();
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    match parent {
        Some(parent) if parent.is_dir() => {}
        _ => {
            return Err(vec![format!(
                "shm parent directory of {shown} does not exist; create it (or use /dev/shm) first"
            )])
        }
    }
    match std::fs::symlink_metadata(path) {
        Ok(_) => {
            return Err(vec![format!(
                "shm path {shown} already exists; refusing to replace or truncate it \
                 (remove it yourself once no VM/client is using it)"
            )])
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(vec![format!("cannot inspect shm path {shown}: {e}")]),
    }
    let size_bytes = u64::from(plan.shm_size_mib) * 1024 * 1024;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o660);
    }
    let file = options
        .open(path)
        .map_err(|e| vec![format!("cannot create shm file {shown}: {e}")])?;
    let finish = |file: &std::fs::File| -> Result<(), String> {
        file.set_len(size_bytes)
            .map_err(|e| format!("cannot size shm file {shown} to {size_bytes} bytes: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Creation mode is masked by umask; set 0660 exactly.
            file.set_permissions(std::fs::Permissions::from_mode(0o660))
                .map_err(|e| format!("cannot set shm file {shown} mode 0660: {e}"))?;
        }
        Ok(())
    };
    if let Err(e) = finish(&file) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(vec![e]);
    }
    Ok(PreparedShm {
        path: path.clone(),
        size_mib: plan.shm_size_mib,
        size_bytes,
    })
}

/// Validated config contents for a request and the account that
/// runs QEMU and the client: the plan's `client.ini` plus the
/// tmpfiles.d line with the `<user>` placeholder replaced. The
/// user name is held to the portable login-name shape so it can
/// never smuggle extra tmpfiles.d fields or whitespace.
pub fn config_contents(
    req: &LookingGlassRequest,
    user: &str,
) -> Result<(String, String), Vec<String>> {
    let plan = plan_looking_glass(req)?;
    let valid_user = !user.is_empty()
        && user.len() <= 32
        && user
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && user
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'));
    if !valid_user {
        return Err(vec![format!(
            "user {user:?} is not a plain login name ([a-z_][a-z0-9_-]*, max 32)"
        )]);
    }
    let tmpfiles = format!("{}\n", plan.tmpfiles_line.replace("<user>", user));
    Ok((plan.client_ini, tmpfiles))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenConfig {
    pub client_ini_path: PathBuf,
    pub tmpfiles_path: PathBuf,
    /// False when the file already held exactly the planned
    /// contents (left untouched).
    pub client_ini_written: bool,
    pub tmpfiles_written: bool,
}

/// Write `client.ini` into `client_dir` and
/// `crabby-looking-glass.conf` into `tmpfiles_dir`, guarded:
/// both directories must be explicit, absolute, and already
/// exist (never an implicit real home or /etc); both targets
/// are preflighted before either is written, so a refusal
/// leaves no partial config; a symlinked or non-file target is
/// refused; an existing file with different contents is
/// refused, never clobbered (it may be the user's own config);
/// an identical file is left untouched. Writes are atomic
/// (temp + rename, mode 0644). Installs nothing else: no
/// tmpfiles reload, no shm creation, no client spawn.
pub fn write_looking_glass_config(
    req: &LookingGlassRequest,
    user: &str,
    client_dir: &Path,
    tmpfiles_dir: &Path,
) -> Result<WrittenConfig, Vec<String>> {
    let (client_ini, tmpfiles) = config_contents(req, user)?;
    let targets = [
        (client_dir, "client.ini", client_ini),
        (tmpfiles_dir, "crabby-looking-glass.conf", tmpfiles),
    ];
    let mut errors = Vec::new();
    let mut pending: Vec<(PathBuf, String, bool)> = Vec::new();
    for (dir, name, contents) in &targets {
        if !dir.is_absolute() {
            errors.push(format!("config dir {} is not absolute", dir.display()));
            continue;
        }
        if !dir.is_dir() {
            errors.push(format!(
                "config dir {} does not exist; create it first",
                dir.display()
            ));
            continue;
        }
        let path = dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                errors.push(format!(
                    "config target {} is a symlink; refusing to write through it",
                    path.display()
                ));
            }
            Ok(meta) if !meta.is_file() => {
                errors.push(format!(
                    "config target {} exists and is not a regular file",
                    path.display()
                ));
            }
            Ok(_) => match std::fs::read_to_string(&path) {
                Ok(existing) if existing == *contents => {
                    pending.push((path, contents.clone(), false));
                }
                Ok(_) => errors.push(format!(
                    "config target {} already exists with different contents; \
                     refusing to clobber it (edit or remove it yourself)",
                    path.display()
                )),
                Err(e) => errors.push(format!("cannot read {}: {e}", path.display())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                pending.push((path, contents.clone(), true));
            }
            Err(e) => errors.push(format!("cannot inspect {}: {e}", path.display())),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut written = [false, false];
    for (index, (path, contents, needs_write)) in pending.iter().enumerate() {
        if !needs_write {
            continue;
        }
        let tmp = path.with_extension(format!("crabby-tmp-{}", std::process::id()));
        let write = (|| -> Result<(), String> {
            std::fs::write(&tmp, contents)
                .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))
                    .map_err(|e| format!("cannot set {} mode 0644: {e}", tmp.display()))?;
            }
            std::fs::rename(&tmp, path)
                .map_err(|e| format!("cannot install {}: {e}", path.display()))
        })();
        if let Err(e) = write {
            let _ = std::fs::remove_file(&tmp);
            return Err(vec![e]);
        }
        written[index] = true;
    }
    Ok(WrittenConfig {
        client_ini_path: pending[0].0.clone(),
        tmpfiles_path: pending[1].0.clone(),
        client_ini_written: written[0],
        tmpfiles_written: written[1],
    })
}

/// Honest presence probe: is an executable named `name` in any of
/// `dirs`? Executes nothing.
pub fn client_present_in(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shm_size_matches_documented_table() {
        assert_eq!(shm_size_mib(1920, 1080), 32);
        assert_eq!(shm_size_mib(2560, 1440), 64);
        assert_eq!(shm_size_mib(3840, 2160), 128);
        assert_eq!(shm_size_mib(1280, 720), 32);
        assert_eq!(shm_size_mib(7680, 4320), 512);
    }

    #[test]
    fn default_plan_fragments_and_config() {
        let plan = plan_looking_glass(&LookingGlassRequest::default()).unwrap();
        assert_eq!(plan.shm_size_mib, 32);
        let joined = plan.qemu_fragments.join(" ");
        assert!(joined.contains("memory-backend-file,id=ivshmem,share=on"));
        assert!(joined.contains("mem-path=/dev/shm/looking-glass,size=32M"));
        assert!(joined.contains("ivshmem-plain,memdev=ivshmem"));
        assert_eq!(
            plan.tmpfiles_line,
            "f /dev/shm/looking-glass 0660 <user> kvm -"
        );
        assert!(plan.client_ini.contains("shmFile=/dev/shm/looking-glass"));
        assert!(plan.client_ini.contains("port=5900"));
        assert_eq!(plan.client_argv, vec!["looking-glass-client".to_string()]);
        assert!(plan.warnings.is_empty());
        assert!(plan.steps.iter().any(|s| s.contains("host service")));
    }

    #[test]
    fn invalid_requests_are_refused_with_reasons() {
        let mut req = LookingGlassRequest {
            width: 320,
            refresh_hz: 1000,
            spice_port: Some(80),
            ..Default::default()
        };
        req.shm_path = PathBuf::from("relative,path");
        let errors = plan_looking_glass(&req).unwrap_err();
        assert!(errors.iter().any(|e| e.contains("width")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("refresh")), "{errors:?}");
        assert!(
            errors.iter().any(|e| e.contains("privileged")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("not absolute")),
            "{errors:?}"
        );
        assert!(errors.iter().any(|e| e.contains("comma")), "{errors:?}");
    }

    #[test]
    fn warnings_for_off_tmpfs_no_spice_and_high_refresh() {
        let req = LookingGlassRequest {
            shm_path: PathBuf::from("/var/tmp/lg"),
            spice_port: None,
            refresh_hz: 144,
            ..Default::default()
        };
        let plan = plan_looking_glass(&req).unwrap();
        assert_eq!(plan.warnings.len(), 3, "{:?}", plan.warnings);
        assert!(!plan.client_ini.contains("[spice]"));
    }

    #[test]
    fn prepare_creates_exact_size_and_refuses_existing() {
        let dir = std::env::temp_dir().join(format!("crabby-lg-prepare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let req = LookingGlassRequest {
            shm_path: dir.join("looking-glass"),
            ..Default::default()
        };
        let prepared = prepare_shm_file(&req).unwrap();
        assert_eq!(prepared.size_mib, 32);
        assert_eq!(prepared.size_bytes, 32 * 1024 * 1024);
        assert_eq!(
            std::fs::metadata(&prepared.path).unwrap().len(),
            prepared.size_bytes
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&prepared.path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o660
            );
        }
        // Second run refuses and leaves the file untouched.
        let errors = prepare_shm_file(&req).unwrap_err();
        assert!(errors[0].contains("already exists"), "{errors:?}");
        assert_eq!(
            std::fs::metadata(&prepared.path).unwrap().len(),
            prepared.size_bytes
        );
        // Missing parent and invalid request are refused, nothing created.
        let missing = LookingGlassRequest {
            shm_path: dir.join("nope").join("lg"),
            ..Default::default()
        };
        assert!(prepare_shm_file(&missing).unwrap_err()[0].contains("parent"));
        let invalid = LookingGlassRequest {
            width: 320,
            shm_path: dir.join("lg2"),
            ..Default::default()
        };
        assert!(prepare_shm_file(&invalid).is_err());
        assert!(!dir.join("lg2").exists());
        #[cfg(unix)]
        {
            // A dangling symlink at the target is refused, not followed.
            std::os::unix::fs::symlink(dir.join("gone"), dir.join("lg3")).unwrap();
            let linked = LookingGlassRequest {
                shm_path: dir.join("lg3"),
                ..Default::default()
            };
            assert!(prepare_shm_file(&linked).unwrap_err()[0].contains("already exists"));
            assert!(!dir.join("gone").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_config_guarded_and_no_clobber() {
        let dir = std::env::temp_dir().join(format!("crabby-lg-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let client_dir = dir.join("looking-glass");
        let tmpfiles_dir = dir.join("tmpfiles.d");
        std::fs::create_dir_all(&client_dir).unwrap();
        std::fs::create_dir_all(&tmpfiles_dir).unwrap();
        let req = LookingGlassRequest::default();
        // Bad user names never reach the tmpfiles line.
        for bad in ["", "Root", "a b", "a;kvm", "-x", "a/b"] {
            assert!(config_contents(&req, bad).is_err(), "{bad:?}");
        }
        let written =
            write_looking_glass_config(&req, "crabby", &client_dir, &tmpfiles_dir).unwrap();
        assert!(written.client_ini_written && written.tmpfiles_written);
        assert!(std::fs::read_to_string(&written.client_ini_path)
            .unwrap()
            .contains("shmFile=/dev/shm/looking-glass"));
        assert_eq!(
            std::fs::read_to_string(&written.tmpfiles_path).unwrap(),
            "f /dev/shm/looking-glass 0660 crabby kvm -\n"
        );
        // Identical re-run is a no-op, not a rewrite.
        let again = write_looking_glass_config(&req, "crabby", &client_dir, &tmpfiles_dir).unwrap();
        assert!(!again.client_ini_written && !again.tmpfiles_written);
        // Differing existing config refuses both writes (preflight).
        std::fs::write(&written.client_ini_path, "[app]\nshmFile=/mine\n").unwrap();
        std::fs::remove_file(&written.tmpfiles_path).unwrap();
        let errors =
            write_looking_glass_config(&req, "crabby", &client_dir, &tmpfiles_dir).unwrap_err();
        assert!(errors[0].contains("refusing to clobber"), "{errors:?}");
        assert!(
            !written.tmpfiles_path.exists(),
            "preflight refusal must leave no partial config"
        );
        // Relative and missing dirs are refused.
        assert!(
            write_looking_glass_config(&req, "crabby", Path::new("rel"), &tmpfiles_dir)
                .unwrap_err()[0]
                .contains("not absolute")
        );
        assert!(
            write_looking_glass_config(&req, "crabby", &dir.join("nope"), &tmpfiles_dir)
                .unwrap_err()[0]
                .contains("does not exist")
        );
        #[cfg(unix)]
        {
            // Symlinked target is refused, not written through.
            std::fs::remove_file(&written.client_ini_path).unwrap();
            std::os::unix::fs::symlink(dir.join("elsewhere.ini"), &written.client_ini_path)
                .unwrap();
            let errors =
                write_looking_glass_config(&req, "crabby", &client_dir, &tmpfiles_dir).unwrap_err();
            assert!(errors[0].contains("symlink"), "{errors:?}");
            assert!(!dir.join("elsewhere.ini").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_probe_finds_only_executables() {
        let dir = std::env::temp_dir().join(format!("crabby-lg-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("looking-glass-client");
        std::fs::write(&plain, b"#!/bin/sh\n").unwrap();
        assert_eq!(
            client_present_in("looking-glass-client", &[dir.clone()]),
            None,
            "non-executable file must not count"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(
                client_present_in("looking-glass-client", &[dir.clone()]),
                Some(plain)
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

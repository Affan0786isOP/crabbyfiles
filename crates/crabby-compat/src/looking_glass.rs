//! Looking Glass planning: IVSHMEM shared-memory sizing, the QEMU
//! device fragment, the tmpfiles.d line that creates the shared
//! file, and the host client config — as a dry-run plan.
//!
//! Honest scope: Looking Glass copies the guest framebuffer through
//! shared memory to a host client, which only pays off with a
//! passed-through GPU (see the VFIO planning slice) and the
//! Looking Glass host service running inside the guest. This
//! module sizes and validates that setup and emits the pieces as
//! data. It does not create the shared file, load the kvmfr
//! module, install anything in the guest, or spawn the client;
//! no real Looking Glass run is verified.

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
    if shown.chars().any(|c| c.is_control()) {
        problems.push("shm path contains control characters".into());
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

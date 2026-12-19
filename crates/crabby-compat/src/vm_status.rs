//! Aggregate read-only status probe for a seamless-VM spec.
//!
//! `probe_vm_status` walks every host-side seam a
//! [`crate::vm::SeamlessVmSpec`] can configure — disk image,
//! UEFI firmware code/vars, the QMP / guest-agent / SPICE / TPM
//! Unix sockets, and the Looking Glass shared-memory file — and
//! reports each one as [`SeamState::NotConfigured`],
//! [`SeamState::Absent`], [`SeamState::Present`], or
//! [`SeamState::Refused`] in a single [`VmStatusReport`], so a
//! caller can answer "is everything this VM needs actually on
//! disk right now?" without re-deriving the checks per seam.
//!
//! Honest limits: this is metadata only. Probes use
//! `symlink_metadata` exclusively — nothing is opened, read,
//! written, or connected to, and symlinks are never followed
//! (a symlink at any seam path is `Refused`, not chased).
//! `Present` therefore means only "a file of the expected type
//! exists at the configured path": it does not prove the VM is
//! running, that a socket has a live listener behind it (a
//! socket file left by a crashed QEMU/swtpm looks identical),
//! or that a disk/firmware image is valid beyond being a
//! regular file. The one content-adjacent check is the Looking
//! Glass shm size, which must match the framebuffer size the
//! spec's resolution implies exactly.

use std::path::Path;

/// State of one configured (or unconfigured) VM seam on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeamState {
    /// The spec does not configure this seam at all.
    NotConfigured,
    /// Configured, but nothing exists at the path.
    Absent,
    /// Configured and a file of the expected type exists.
    /// Metadata only: not proof anything is running or valid.
    Present,
    /// Something exists (or stat failed) but it is not safe to
    /// trust: a symlink, the wrong file type, a wrong size, or
    /// a stat error other than not-found.
    Refused,
}

/// One seam's probe result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeamReport {
    /// Stable seam name (e.g. `"disk"`, `"qmp-socket"`).
    pub seam: &'static str,
    pub state: SeamState,
    /// Short human-readable detail, including the path.
    pub detail: String,
}

/// Aggregate probe result for one VM spec.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmStatusReport {
    pub name: String,
    /// Seam reports in fixed probe order: disk, firmware-code,
    /// firmware-vars, qmp-socket, guest-agent-socket,
    /// spice-socket, tpm-socket, looking-glass-shm.
    pub seams: Vec<SeamReport>,
}

impl VmStatusReport {
    /// Seams the spec configures (anything but `NotConfigured`).
    pub fn configured(&self) -> usize {
        self.seams
            .iter()
            .filter(|s| s.state != SeamState::NotConfigured)
            .count()
    }

    pub fn present(&self) -> usize {
        self.count(SeamState::Present)
    }

    pub fn absent(&self) -> usize {
        self.count(SeamState::Absent)
    }

    pub fn refused(&self) -> usize {
        self.count(SeamState::Refused)
    }

    /// True when at least one seam is configured and every
    /// configured seam is present. Metadata only — see the
    /// module docs for what "present" does not prove.
    pub fn all_present(&self) -> bool {
        self.configured() > 0 && self.absent() == 0 && self.refused() == 0
    }

    fn count(&self, state: SeamState) -> usize {
        self.seams.iter().filter(|s| s.state == state).count()
    }
}

/// Probe every seam of `spec` with read-only metadata checks.
pub fn probe_vm_status(spec: &crate::vm::SeamlessVmSpec) -> VmStatusReport {
    let mut seams = Vec::with_capacity(8);
    seams.push(regular_file_seam("disk", &spec.disk_path));
    match &spec.firmware {
        None => {
            seams.push(not_configured("firmware-code"));
            seams.push(not_configured("firmware-vars"));
        }
        Some(fw) => {
            seams.push(regular_file_seam("firmware-code", &fw.code_path));
            seams.push(regular_file_seam("firmware-vars", &fw.vars_path));
        }
    }
    seams.push(socket_seam("qmp-socket", spec.qmp_socket.as_deref()));
    seams.push(socket_seam(
        "guest-agent-socket",
        spec.guest_agent_socket.as_deref(),
    ));
    seams.push(socket_seam("spice-socket", spec.spice_socket.as_deref()));
    seams.push(socket_seam("tpm-socket", spec.tpm_socket.as_deref()));
    seams.push(looking_glass_seam(spec.looking_glass.as_ref()));
    VmStatusReport {
        name: spec.name.clone(),
        seams,
    }
}

fn not_configured(seam: &'static str) -> SeamReport {
    SeamReport {
        seam,
        state: SeamState::NotConfigured,
        detail: "not configured in spec".to_string(),
    }
}

/// Regular-file rule shared by disk and firmware seams.
fn regular_file_seam(seam: &'static str, path: &Path) -> SeamReport {
    let shown = path.display();
    let (state, detail) = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => (
            SeamState::Refused,
            format!("{shown} is a symlink; refusing to follow it"),
        ),
        // Zero-size disk/firmware is a truncated placeholder,
        // not a present image: refused, never all_present.
        Ok(meta) if meta.is_file() && meta.len() == 0 => (
            SeamState::Refused,
            format!("{shown} is zero-size (empty); refusing to treat it as present"),
        ),
        Ok(meta) if meta.is_file() => (
            SeamState::Present,
            format!("{shown} present ({} bytes, regular file)", meta.len()),
        ),
        Ok(_) => (
            SeamState::Refused,
            format!("{shown} exists but is not a regular file"),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (SeamState::Absent, format!("{shown} absent"))
        }
        Err(e) => (
            SeamState::Refused,
            format!("{shown} could not be stat'ed: {e}"),
        ),
    };
    SeamReport {
        seam,
        state,
        detail,
    }
}

/// Unix-socket rule shared by the four socket seams. Never
/// connects: a present socket file may be stale.
fn socket_seam(seam: &'static str, path: Option<&Path>) -> SeamReport {
    let Some(path) = path else {
        return not_configured(seam);
    };
    let shown = path.display();
    let (state, detail) = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => (
            SeamState::Refused,
            format!("{shown} is a symlink; refusing to follow it"),
        ),
        Ok(meta) => socket_type_verdict(&meta, &shown.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (SeamState::Absent, format!("{shown} absent"))
        }
        Err(e) => (
            SeamState::Refused,
            format!("{shown} could not be stat'ed: {e}"),
        ),
    };
    SeamReport {
        seam,
        state,
        detail,
    }
}

#[cfg(unix)]
fn socket_type_verdict(meta: &std::fs::Metadata, shown: &str) -> (SeamState, String) {
    use std::os::unix::fs::FileTypeExt;
    if meta.file_type().is_socket() {
        (
            SeamState::Present,
            format!("{shown} present (socket file; may be stale — probe does not connect)"),
        )
    } else {
        (
            SeamState::Refused,
            format!("{shown} exists but is not a socket"),
        )
    }
}

#[cfg(not(unix))]
fn socket_type_verdict(_meta: &std::fs::Metadata, shown: &str) -> (SeamState, String) {
    (
        SeamState::Refused,
        format!("{shown} exists but socket files cannot be verified on this platform"),
    )
}

/// Looking Glass shm: regular file of exactly the size the
/// spec's resolution implies.
fn looking_glass_seam(lg: Option<&crate::vm::LookingGlassVm>) -> SeamReport {
    let seam = "looking-glass-shm";
    let Some(lg) = lg else {
        return not_configured(seam);
    };
    let path = &lg.shm_path;
    let shown = path.display();
    // Bound dimensions before any shm-size arithmetic: an
    // out-of-range resolution from a stored spec must refuse
    // here, not overflow/panic in the size computation.
    if !(640..=7680).contains(&lg.width) || !(480..=4320).contains(&lg.height) {
        return SeamReport {
            seam,
            state: SeamState::Refused,
            detail: format!(
                "{shown} Looking Glass resolution {}x{} outside 640..=7680 x \
                 480..=4320; refusing to size the shm file",
                lg.width, lg.height
            ),
        };
    }
    let expected = u64::from(crate::looking_glass::shm_size_mib(lg.width, lg.height)) * 1024 * 1024;
    let (state, detail) = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => (
            SeamState::Refused,
            format!("{shown} is a symlink; refusing to follow it"),
        ),
        Ok(meta) if meta.is_file() && meta.len() == expected => (
            SeamState::Present,
            format!("{shown} present ({expected} bytes, exact shm size)"),
        ),
        Ok(meta) if meta.is_file() => (
            SeamState::Refused,
            format!(
                "{shown} has wrong size: expected {expected} bytes, found {} bytes",
                meta.len()
            ),
        ),
        Ok(_) => (
            SeamState::Refused,
            format!("{shown} exists but is not a regular file"),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (SeamState::Absent, format!("{shown} absent"))
        }
        Err(e) => (
            SeamState::Refused,
            format!("{shown} could not be stat'ed: {e}"),
        ),
    };
    SeamReport {
        seam,
        state,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::{FirmwareSpec, LookingGlassVm, SeamlessVmSpec};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("crabby-vm-status-{tag}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn seam<'a>(report: &'a VmStatusReport, name: &str) -> &'a SeamReport {
        report
            .seams
            .iter()
            .find(|s| s.seam == name)
            .unwrap_or_else(|| panic!("seam {name} missing"))
    }

    #[test]
    fn all_none_spec_disk_absent_rest_not_configured() {
        let dir = TempDir::new("none");
        let spec = SeamlessVmSpec::windows_default("win-none", dir.join("win.qcow2"));
        let report = probe_vm_status(&spec);
        assert_eq!(report.name, "win-none");
        let names: Vec<&str> = report.seams.iter().map(|s| s.seam).collect();
        assert_eq!(
            names,
            [
                "disk",
                "firmware-code",
                "firmware-vars",
                "qmp-socket",
                "guest-agent-socket",
                "spice-socket",
                "tpm-socket",
                "looking-glass-shm",
            ]
        );
        assert_eq!(seam(&report, "disk").state, SeamState::Absent);
        for name in &names[1..] {
            assert_eq!(
                seam(&report, name).state,
                SeamState::NotConfigured,
                "{name}"
            );
        }
        assert_eq!(report.configured(), 1);
        assert_eq!(report.present(), 0);
        assert_eq!(report.absent(), 1);
        assert_eq!(report.refused(), 0);
        assert!(!report.all_present());
    }

    #[cfg(unix)]
    #[test]
    fn disk_and_qmp_socket_present_spice_absent() {
        let dir = TempDir::new("present");
        let disk = dir.join("win.qcow2");
        std::fs::write(&disk, b"qcow2-ish").expect("write disk");
        let qmp = dir.join("qmp.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&qmp).expect("bind qmp");
        let mut spec = SeamlessVmSpec::windows_default("win-up", disk);
        spec.qmp_socket = Some(qmp);
        spec.spice_socket = Some(dir.join("spice.sock"));
        let report = probe_vm_status(&spec);
        assert_eq!(seam(&report, "disk").state, SeamState::Present);
        let qmp_report = seam(&report, "qmp-socket");
        assert_eq!(qmp_report.state, SeamState::Present);
        assert!(
            qmp_report.detail.contains("stale"),
            "detail must note staleness: {}",
            qmp_report.detail
        );
        assert_eq!(seam(&report, "spice-socket").state, SeamState::Absent);
        assert_eq!(report.configured(), 3);
        assert_eq!(report.present(), 2);
        assert_eq!(report.absent(), 1);
        assert!(!report.all_present());
    }

    #[test]
    fn looking_glass_exact_size_present_wrong_size_refused() {
        let dir = TempDir::new("lg");
        let shm = dir.join("looking-glass");
        let expected = u64::from(crate::looking_glass::shm_size_mib(1920, 1080)) * 1024 * 1024;
        let file = std::fs::File::create(&shm).expect("create shm");
        file.set_len(expected).expect("size shm");
        drop(file);
        let mut spec = SeamlessVmSpec::windows_default("win-lg", dir.join("win.qcow2"));
        spec.looking_glass = Some(LookingGlassVm {
            shm_path: shm.clone(),
            width: 1920,
            height: 1080,
        });
        let report = probe_vm_status(&spec);
        assert_eq!(seam(&report, "looking-glass-shm").state, SeamState::Present);

        let file = std::fs::File::create(&shm).expect("truncate shm");
        file.set_len(1024).expect("shrink shm");
        drop(file);
        let report = probe_vm_status(&spec);
        let lg = seam(&report, "looking-glass-shm");
        assert_eq!(lg.state, SeamState::Refused);
        assert!(
            lg.detail.contains(&expected.to_string()) && lg.detail.contains("1024"),
            "detail must name expected vs actual bytes: {}",
            lg.detail
        );
        assert_eq!(report.refused(), 1);
        assert!(!report.all_present());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_disk_refused_and_victim_intact() {
        let dir = TempDir::new("symlink");
        let victim = dir.join("victim.bin");
        std::fs::write(&victim, b"do not touch").expect("write victim");
        let disk = dir.join("win.qcow2");
        std::os::unix::fs::symlink(&victim, &disk).expect("symlink disk");
        let spec = SeamlessVmSpec::windows_default("win-link", disk);
        let report = probe_vm_status(&spec);
        assert_eq!(seam(&report, "disk").state, SeamState::Refused);
        assert_eq!(report.refused(), 1);
        assert_eq!(
            std::fs::read(&victim).expect("read victim"),
            b"do not touch",
            "probe must not modify the symlink target"
        );
    }

    #[test]
    fn firmware_present_and_absent() {
        let dir = TempDir::new("fw");
        let code = dir.join("OVMF_CODE.fd");
        std::fs::write(&code, b"code").expect("write code");
        let mut spec = SeamlessVmSpec::windows_default("win-fw", dir.join("win.qcow2"));
        spec.firmware = Some(FirmwareSpec {
            code_path: code,
            vars_path: dir.join("OVMF_VARS.fd"),
            secure_boot: false,
        });
        let report = probe_vm_status(&spec);
        assert_eq!(seam(&report, "firmware-code").state, SeamState::Present);
        assert_eq!(seam(&report, "firmware-vars").state, SeamState::Absent);
        assert_eq!(report.configured(), 3);
        assert!(!report.all_present());
    }

    #[test]
    fn all_configured_present_is_all_present() {
        let dir = TempDir::new("all");
        let disk = dir.join("win.qcow2");
        std::fs::write(&disk, b"disk").expect("write disk");
        let spec = SeamlessVmSpec::windows_default("win-all", disk);
        let report = probe_vm_status(&spec);
        assert_eq!(report.configured(), 1);
        assert_eq!(report.present(), 1);
        assert!(report.all_present());
    }

    #[test]
    fn zero_size_disk_and_firmware_refused_not_all_present() {
        let dir = TempDir::new("zero");
        let disk = dir.join("win.qcow2");
        std::fs::write(&disk, b"").unwrap();
        let code = dir.join("OVMF_CODE.fd");
        std::fs::write(&code, b"code").unwrap();
        let vars = dir.join("OVMF_VARS.fd");
        std::fs::write(&vars, b"").unwrap();
        let mut spec = SeamlessVmSpec::windows_default("win-zero", disk);
        spec.firmware = Some(FirmwareSpec {
            code_path: code,
            vars_path: vars,
            secure_boot: false,
        });
        let report = probe_vm_status(&spec);
        assert_eq!(seam(&report, "disk").state, SeamState::Refused);
        assert!(seam(&report, "disk").detail.contains("zero-size"));
        assert_eq!(seam(&report, "firmware-code").state, SeamState::Present);
        assert_eq!(seam(&report, "firmware-vars").state, SeamState::Refused);
        assert!(!report.all_present());
    }

    #[test]
    fn looking_glass_huge_dimensions_refused_without_overflow() {
        let dir = TempDir::new("lg-huge");
        let mut spec = SeamlessVmSpec::windows_default("win-lg", dir.join("win.qcow2"));
        for (width, height) in [(u32::MAX, u32::MAX), (0, 0), (7681, 4320), (7680, 4321)] {
            spec.looking_glass = Some(LookingGlassVm {
                shm_path: dir.join("looking-glass"),
                width,
                height,
            });
            let report = probe_vm_status(&spec);
            let lg = seam(&report, "looking-glass-shm");
            assert_eq!(lg.state, SeamState::Refused, "{width}x{height}");
            assert!(lg.detail.contains("outside"), "{}", lg.detail);
        }
    }
}

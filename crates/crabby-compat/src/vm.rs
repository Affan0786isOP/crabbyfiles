//! Seamless-VM design subset: spec, validation against host
//! capabilities, a QEMU dry-run plan, and the guest-agent state
//! machine that "seamless" (per-window integration, shared
//! clipboard, drag-and-drop) actually depends on.
//!
//! Honest scope: this builds and validates plans. It does not
//! create disk images, download ISOs, start QEMU, or talk to a
//! guest agent. Seamless windows additionally require the guest
//! agent inside the VM (SPICE vdagent on Linux guests, SPICE guest
//! tools on Windows) — the plan lists that as an explicit step
//! instead of pretending the host side alone is seamless.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestOs {
    Windows,
    Linux,
}

impl GuestOs {
    pub fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::Linux => "Linux",
        }
    }
    /// Guest-side component seamless mode needs.
    pub fn agent_name(self) -> &'static str {
        match self {
            Self::Windows => "SPICE guest tools (vdagent)",
            Self::Linux => "spice-vdagent",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkMode {
    Nat,
    HostOnly,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedFolder {
    pub host_path: PathBuf,
    /// Mount tag / guest-visible name, `[a-z0-9_-]+`.
    pub tag: String,
    pub read_only: bool,
}

#[derive(Clone, Debug)]
pub struct SeamlessVmSpec {
    pub name: String,
    pub guest: GuestOs,
    pub vcpus: u32,
    pub ram_mib: u32,
    pub disk_path: PathBuf,
    pub disk_gib: u32,
    pub shared_folders: Vec<SharedFolder>,
    pub seamless_windows: bool,
    pub shared_clipboard: bool,
    pub drag_and_drop: bool,
    pub network: NetworkMode,
    /// Request KVM acceleration; validation downgrades honestly
    /// when `/dev/kvm` is absent instead of failing the plan.
    pub want_kvm: bool,
}

impl SeamlessVmSpec {
    pub fn windows_default(name: &str, disk_path: PathBuf) -> Self {
        Self {
            name: name.to_string(),
            guest: GuestOs::Windows,
            vcpus: 4,
            ram_mib: 8192,
            disk_path,
            disk_gib: 64,
            shared_folders: Vec::new(),
            seamless_windows: true,
            shared_clipboard: true,
            drag_and_drop: true,
            network: NetworkMode::Nat,
            want_kvm: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HostCaps {
    pub kvm_available: bool,
    pub host_ram_mib: u32,
    pub host_cpus: u32,
    pub qemu_present: bool,
}

impl HostCaps {
    /// Real probe: `/dev/kvm` existence + CPU count. RAM is left 0
    /// (unknown) rather than guessed; validation skips the RAM
    /// check when it is 0. `qemu_present` comes from
    /// [`detect_qemu`] with the caller's PATH.
    pub fn probe(path_dirs: &[PathBuf]) -> Self {
        Self {
            kvm_available: std::path::Path::new("/dev/kvm").exists(),
            host_ram_mib: 0,
            host_cpus: std::thread::available_parallelism()
                .map(|n| n.get() as u32)
                .unwrap_or(0),
            qemu_present: detect_qemu(path_dirs).is_some(),
        }
    }
}

/// First `qemu-system-*` on the given PATH dirs, x86_64 preferred.
pub fn detect_qemu(path_dirs: &[PathBuf]) -> Option<PathBuf> {
    for bin in [
        "qemu-system-x86_64",
        "qemu-system-aarch64",
        "qemu-system-i386",
    ] {
        for dir in path_dirs {
            let cand = dir.join(bin);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VmValidation {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl VmValidation {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 32
        && tag
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

pub fn validate_vm_spec(spec: &SeamlessVmSpec, host: &HostCaps) -> VmValidation {
    let mut v = VmValidation::default();
    if spec.name.trim().is_empty() {
        v.errors.push("VM name is empty".into());
    }
    if spec.vcpus == 0 {
        v.errors.push("vCPUs must be at least 1".into());
    }
    if host.host_cpus > 0 && spec.vcpus > host.host_cpus {
        v.warnings.push(format!(
            "{} vCPUs on a {}-CPU host will oversubscribe",
            spec.vcpus, host.host_cpus
        ));
    }
    let min_ram = match spec.guest {
        GuestOs::Windows => 4096,
        GuestOs::Linux => 2048,
    };
    if spec.ram_mib < min_ram {
        v.errors.push(format!(
            "{} guest needs at least {min_ram} MiB RAM (spec: {} MiB)",
            spec.guest.label(),
            spec.ram_mib
        ));
    }
    if host.host_ram_mib > 0 && spec.ram_mib > host.host_ram_mib.saturating_sub(2048) {
        v.warnings
            .push("guest RAM leaves under 2 GiB for the host; expect swapping".into());
    }
    if spec.disk_gib < 16 {
        v.errors.push(format!(
            "disk of {} GiB is too small for a {} guest (min 16 GiB)",
            spec.disk_gib,
            spec.guest.label()
        ));
    }
    if spec.disk_path.as_os_str().is_empty() {
        v.errors.push("disk image path is empty".into());
    }
    let mut tags: Vec<&str> = Vec::new();
    for folder in &spec.shared_folders {
        if !valid_tag(&folder.tag) {
            v.errors.push(format!(
                "shared-folder tag {:?} must be [a-z0-9_-], max 32 chars",
                folder.tag
            ));
        }
        if tags.contains(&folder.tag.as_str()) {
            v.errors
                .push(format!("duplicate shared-folder tag {:?}", folder.tag));
        }
        tags.push(&folder.tag);
        if !folder.read_only {
            v.warnings.push(format!(
                "shared folder {:?} is writable from the guest; \
                 a compromised guest can modify host files there",
                folder.tag
            ));
        }
    }
    if spec.want_kvm && !host.kvm_available {
        v.warnings.push(
            "KVM not available (/dev/kvm missing): plan falls back to \
             software emulation, which is far too slow for a desktop guest"
                .into(),
        );
    }
    if !host.qemu_present {
        v.warnings.push(
            "qemu-system-* not found on PATH; plan cannot run until QEMU is installed".into(),
        );
    }
    if spec.seamless_windows && !spec.shared_clipboard {
        v.warnings.push(
            "seamless windows without shared clipboard feels broken; \
             both ride the same guest-agent channel"
                .into(),
        );
    }
    v
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmPlan {
    pub argv: Vec<String>,
    /// Ordered bring-up steps, including the guest-side ones a
    /// host-only plan cannot do for the user.
    pub steps: Vec<String>,
    pub warnings: Vec<String>,
    pub kvm: bool,
}

/// Build the QEMU argv (dry run). SPICE display + vdagent channel
/// is the seamless substrate: per-window integration, clipboard,
/// and drag-and-drop all arrive over `com.redhat.spice.0`.
/// Shared folders use 9p in this subset (virtiofs needs a separate
/// daemon and is a later step, noted in the plan steps).
pub fn build_vm_plan(
    spec: &SeamlessVmSpec,
    host: &HostCaps,
    qemu_binary: &str,
) -> Result<VmPlan, VmValidation> {
    let validation = validate_vm_spec(spec, host);
    if !validation.is_ok() {
        return Err(validation);
    }
    let kvm = spec.want_kvm && host.kvm_available;
    let mut argv: Vec<String> = vec![
        qemu_binary.to_string(),
        "-name".into(),
        spec.name.clone(),
        "-machine".into(),
        if kvm {
            "q35,accel=kvm".into()
        } else {
            "q35,accel=tcg".into()
        },
        "-cpu".into(),
        if kvm { "host".into() } else { "qemu64".into() },
        "-smp".into(),
        spec.vcpus.to_string(),
        "-m".into(),
        spec.ram_mib.to_string(),
        "-drive".into(),
        format!("file={},format=qcow2,if=virtio", spec.disk_path.display()),
        "-vga".into(),
        "qxl".into(),
        "-display".into(),
        "spice-app".into(),
        "-device".into(),
        "virtio-serial-pci".into(),
        "-chardev".into(),
        "spicevmc,id=vdagent,name=vdagent".into(),
        "-device".into(),
        "virtserialport,chardev=vdagent,name=com.redhat.spice.0".into(),
    ];
    match spec.network {
        NetworkMode::Nat => {
            argv.push("-netdev".into());
            argv.push("user,id=net0".into());
            argv.push("-device".into());
            argv.push("virtio-net-pci,netdev=net0".into());
        }
        NetworkMode::HostOnly => {
            argv.push("-netdev".into());
            argv.push("socket,id=net0,listen=:0".into());
            argv.push("-device".into());
            argv.push("virtio-net-pci,netdev=net0".into());
        }
        NetworkMode::Off => {
            argv.push("-nic".into());
            argv.push("none".into());
        }
    }
    for folder in &spec.shared_folders {
        argv.push("-virtfs".into());
        argv.push(format!(
            "local,path={},mount_tag={},security_model=mapped-xattr{}",
            folder.host_path.display(),
            folder.tag,
            if folder.read_only { ",readonly=on" } else { "" }
        ));
    }

    let mut steps = vec![
        format!(
            "Create the disk image if missing: qemu-img create -f qcow2 {} {}G (not run by Crabby)",
            spec.disk_path.display(),
            spec.disk_gib
        ),
        format!(
            "Install {} inside the {} guest; seamless windows, clipboard, and \
             drag-and-drop stay unavailable until the agent connects",
            spec.guest.agent_name(),
            spec.guest.label()
        ),
    ];
    if !spec.shared_folders.is_empty() {
        steps.push(
            "Shared folders use 9p in this subset; virtiofs (faster, needs \
             virtiofsd) is a later step"
                .into(),
        );
    }
    if spec.guest == GuestOs::Windows {
        steps.push(
            "Windows guest needs a valid Windows license; Crabby does not \
             provide or activate one"
                .into(),
        );
    }

    Ok(VmPlan {
        argv,
        steps,
        warnings: validation.warnings,
        kvm,
    })
}

// ------------------------------------------------- guest-agent states

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmState {
    Stopped,
    Starting,
    /// Guest booted, agent not yet connected: windowed only.
    RunningWindowed,
    /// Agent connected: seamless windows/clipboard available.
    SeamlessReady,
    Stopping,
    Failed,
}

impl VmState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stopped => "Stopped",
            Self::Starting => "Starting",
            Self::RunningWindowed => "Running (windowed)",
            Self::SeamlessReady => "Seamless ready",
            Self::Stopping => "Stopping",
            Self::Failed => "Failed",
        }
    }

    /// Legal transitions. Notably `Starting -> SeamlessReady` is
    /// illegal: seamless is only claimed after the guest agent
    /// actually connects, never assumed at boot.
    pub fn can_transition_to(self, next: VmState) -> bool {
        use VmState::*;
        matches!(
            (self, next),
            (Stopped, Starting)
                | (Starting, RunningWindowed)
                | (Starting, Failed)
                | (RunningWindowed, SeamlessReady)
                | (SeamlessReady, RunningWindowed)
                | (RunningWindowed, Stopping)
                | (SeamlessReady, Stopping)
                | (Stopping, Stopped)
                | (Stopping, Failed)
                | (Failed, Stopped)
                | (Failed, Starting)
        )
    }

    pub fn transition(self, next: VmState) -> Result<VmState, String> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(format!(
                "illegal VM transition {} -> {}",
                self.label(),
                next.label()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> HostCaps {
        HostCaps {
            kvm_available: true,
            host_ram_mib: 32768,
            host_cpus: 8,
            qemu_present: true,
        }
    }

    #[test]
    fn valid_windows_spec_plans_spice_seamless() {
        let mut spec = SeamlessVmSpec::windows_default("win-apps", PathBuf::from("/vm/win.qcow2"));
        spec.shared_folders.push(SharedFolder {
            host_path: PathBuf::from("/home/u/Documents"),
            tag: "documents".into(),
            read_only: true,
        });
        let plan = build_vm_plan(&spec, &host(), "qemu-system-x86_64").unwrap();
        assert!(plan.kvm);
        let joined = plan.argv.join(" ");
        assert!(joined.contains("accel=kvm"), "{joined}");
        assert!(joined.contains("com.redhat.spice.0"));
        assert!(joined.contains("mount_tag=documents"));
        assert!(joined.contains("readonly=on"));
        assert!(plan.steps.iter().any(|s| s.contains("SPICE guest tools")));
        assert!(plan.steps.iter().any(|s| s.contains("license")));
    }

    #[test]
    fn validation_catches_undersized_and_bad_tags() {
        let mut spec = SeamlessVmSpec::windows_default("", PathBuf::from(""));
        spec.ram_mib = 1024;
        spec.disk_gib = 4;
        spec.shared_folders.push(SharedFolder {
            host_path: PathBuf::from("/x"),
            tag: "Bad Tag!".into(),
            read_only: false,
        });
        let v = validate_vm_spec(&spec, &host());
        assert!(!v.is_ok());
        assert!(v.errors.len() >= 4, "{v:?}");
        assert!(v.warnings.iter().any(|w| w.contains("writable")));
        assert!(build_vm_plan(&spec, &host(), "qemu").is_err());
    }

    #[test]
    fn no_kvm_downgrades_with_warning_not_silence() {
        let spec = SeamlessVmSpec::windows_default("win", PathBuf::from("/vm/win.qcow2"));
        let mut h = host();
        h.kvm_available = false;
        h.qemu_present = false;
        let plan = build_vm_plan(&spec, &h, "qemu-system-x86_64").unwrap();
        assert!(!plan.kvm);
        assert!(plan.argv.join(" ").contains("accel=tcg"));
        assert!(plan.warnings.iter().any(|w| w.contains("KVM")));
        assert!(plan.warnings.iter().any(|w| w.contains("QEMU")));
    }

    #[test]
    fn seamless_requires_agent_connection() {
        use VmState::*;
        assert!(Stopped.transition(Starting).is_ok());
        assert!(Starting.transition(SeamlessReady).is_err());
        let s = Starting
            .transition(RunningWindowed)
            .unwrap()
            .transition(SeamlessReady)
            .unwrap();
        assert_eq!(s, SeamlessReady);
        // Agent disconnect drops back to windowed, not to stopped.
        assert_eq!(s.transition(RunningWindowed).unwrap(), RunningWindowed);
    }

    #[test]
    fn qemu_detection_prefers_x86_64() {
        let dir = crate::detection::testutil::fixture_dir("qemu");
        crate::detection::testutil::make_exe(&dir.join("qemu-system-aarch64"));
        assert_eq!(
            detect_qemu(std::slice::from_ref(&dir)),
            Some(dir.join("qemu-system-aarch64"))
        );
        crate::detection::testutil::make_exe(&dir.join("qemu-system-x86_64"));
        assert_eq!(
            detect_qemu(std::slice::from_ref(&dir)),
            Some(dir.join("qemu-system-x86_64"))
        );
        assert_eq!(detect_qemu(&[dir.join("nope")]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

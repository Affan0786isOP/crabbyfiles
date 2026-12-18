//! Calamares-style installer model: steps, choices, validation,
//! partition layout computation and the dry-run job plan.
//!
//! Calamares is the reference flow (welcome/language, location,
//! keyboard, partitions, users, summary, install, finished) and
//! the reference job vocabulary (partition, mount, unpackfs,
//! machineid, fstab, locale, keyboard, users, displaymanager,
//! grub, umount). This is our own pure-Rust implementation of
//! that shape on the Crabby UI engine, not Calamares itself:
//! no Qt, no C, no new dependencies.
//!
//! Safety contract: this crate is a prototype. It computes and
//! displays a plan and simulates progress; it never opens,
//! partitions, formats or writes a disk. [`InstallPlan::
//! execute_real`] always refuses. Real execution needs the
//! privileged helper, QEMU install test and real-hardware gates
//! in `docs/DISTRO_INSTALLER.md`.

use crate::persistence::{Encryption, PersistencePlan, TargetFacts};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Welcome,
    Location,
    Keyboard,
    Partitions,
    Users,
    Summary,
    Install,
    Finished,
}

impl Step {
    pub const ALL: [Step; 8] = [
        Step::Welcome,
        Step::Location,
        Step::Keyboard,
        Step::Partitions,
        Step::Users,
        Step::Summary,
        Step::Install,
        Step::Finished,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Location => "Location",
            Step::Keyboard => "Keyboard",
            Step::Partitions => "Partitions",
            Step::Users => "Users",
            Step::Summary => "Summary",
            Step::Install => "Install",
            Step::Finished => "Finished",
        }
    }
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|s| s.title().eq_ignore_ascii_case(name))
            .copied()
    }
}

pub const LANGUAGES: [(&str, &str); 8] = [
    ("English (United States)", "en_US.UTF-8"),
    ("English (United Kingdom)", "en_GB.UTF-8"),
    ("Español", "es_ES.UTF-8"),
    ("Deutsch", "de_DE.UTF-8"),
    ("Français", "fr_FR.UTF-8"),
    ("Português (Brasil)", "pt_BR.UTF-8"),
    ("Hindi", "hi_IN.UTF-8"),
    ("Japanese", "ja_JP.UTF-8"),
];

/// (city label, IANA zone). Fixed list for the prototype; a real
/// build reads the system tzdata list.
pub const TIMEZONES: [(&str, &str); 8] = [
    ("New York", "America/New_York"),
    ("Chicago", "America/Chicago"),
    ("Denver", "America/Denver"),
    ("Los Angeles", "America/Los_Angeles"),
    ("London", "Europe/London"),
    ("Berlin", "Europe/Berlin"),
    ("Kolkata", "Asia/Kolkata"),
    ("Tokyo", "Asia/Tokyo"),
];

pub const KEYBOARDS: [(&str, &str); 7] = [
    ("English (US)", "us"),
    ("English (UK)", "gb"),
    ("Spanish", "es"),
    ("German", "de"),
    ("French", "fr"),
    ("Portuguese (Brazil)", "br"),
    ("Japanese", "jp"),
];

#[derive(Debug, Clone, PartialEq)]
pub struct ExistingPartition {
    pub name: String,
    pub size_gib: u32,
    /// Filesystem type, or "unknown" when probing could not
    /// determine it read-only. Never invented.
    pub fs: String,
    pub label: String,
    /// Filesystem UUID from /dev/disk/by-uuid when probed;
    /// empty when unknown.
    pub uuid: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    pub device: String,
    pub model: String,
    /// Hardware serial / WWN from sysfs (`device/serial`, else
    /// `device/wwid`), normalised by the probe. `None` when the
    /// device exposes neither (demo data, some virtual disks):
    /// identity then rests on path+model+size+removable only,
    /// and the helper refuses a sealed plan that omits a serial
    /// its own probe can see. Never invented.
    pub serial: Option<String>,
    pub size_gib: u32,
    pub removable: bool,
    /// The live system booted from this device: installing onto
    /// it (or persisting onto its ISO partition) is refused.
    pub is_boot_medium: bool,
    /// Probe safety verdict: `Some(reason)` refuses this disk
    /// as an install target (boot medium, running root,
    /// mounted partitions, virtual device, unknown size).
    /// `None` = offerable (execution gates still apply).
    pub refusal: Option<String>,
    pub partitions: Vec<ExistingPartition>,
}

/// Demo disks for the prototype/screenshots. Labelled as demo
/// data in the UI; a real build probes lsblk/udev.
pub fn demo_disks() -> Vec<Disk> {
    vec![
        Disk {
            device: "/dev/nvme0n1".into(),
            model: "Demo NVMe SSD".into(),
            serial: None,
            size_gib: 512,
            removable: false,
            is_boot_medium: false,
            refusal: None,
            partitions: vec![
                ExistingPartition {
                    name: "/dev/nvme0n1p1".into(),
                    size_gib: 1,
                    fs: "fat32".into(),
                    label: "EFI".into(),
                    uuid: String::new(),
                },
                ExistingPartition {
                    name: "/dev/nvme0n1p2".into(),
                    size_gib: 400,
                    fs: "ntfs".into(),
                    label: "Windows".into(),
                    uuid: String::new(),
                },
                ExistingPartition {
                    name: "/dev/nvme0n1p3".into(),
                    size_gib: 111,
                    fs: "ext4".into(),
                    label: "data".into(),
                    uuid: String::new(),
                },
            ],
        },
        Disk {
            device: "/dev/sda".into(),
            model: "Demo SATA SSD".into(),
            serial: None,
            size_gib: 256,
            removable: false,
            is_boot_medium: false,
            refusal: None,
            partitions: vec![ExistingPartition {
                name: "/dev/sda1".into(),
                size_gib: 256,
                fs: "ext4".into(),
                label: "old-linux".into(),
                uuid: String::new(),
            }],
        },
        Disk {
            device: "/dev/sdb".into(),
            model: "Demo USB stick (live medium)".into(),
            serial: None,
            size_gib: 32,
            removable: true,
            is_boot_medium: true,
            refusal: Some(
                "live boot medium: installing onto the device we booted from is refused".into(),
            ),
            partitions: vec![ExistingPartition {
                name: "/dev/sdb1".into(),
                size_gib: 4,
                fs: "iso9660".into(),
                label: "CRABBY_LIVE".into(),
                uuid: String::new(),
            }],
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionMode {
    EraseDisk,
    Alongside,
    Manual,
}

impl PartitionMode {
    pub const ALL: [PartitionMode; 3] = [
        PartitionMode::EraseDisk,
        PartitionMode::Alongside,
        PartitionMode::Manual,
    ];
    pub fn title(self) -> &'static str {
        match self {
            PartitionMode::EraseDisk => "Erase disk",
            PartitionMode::Alongside => "Install alongside",
            PartitionMode::Manual => "Manual partitioning",
        }
    }
    pub fn blurb(self) -> &'static str {
        match self {
            PartitionMode::EraseDisk => {
                "Use the whole disk for Crabby Linux. Everything on it is removed."
            }
            PartitionMode::Alongside => {
                "Shrink an existing partition and install in the freed space."
            }
            PartitionMode::Manual => {
                "Choose existing partitions for root, EFI, swap and home yourself."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootFs {
    Ext4,
    Btrfs,
}

impl RootFs {
    pub fn label(self) -> &'static str {
        match self {
            RootFs::Ext4 => "ext4",
            RootFs::Btrfs => "btrfs",
        }
    }
}

/// One partition in the computed layout.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedPartition {
    pub mount: String,
    pub size_gib: u32,
    pub fs: String,
    pub format: bool,
    pub note: String,
}

pub const ESP_GIB: u32 = 1;
pub const SWAP_GIB: u32 = 4;
pub const MIN_INSTALL_GIB: u32 = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct UserAccount {
    pub full_name: String,
    pub username: String,
    pub hostname: String,
    pub password: String,
    pub password_confirm: String,
    pub autologin: bool,
    pub admin: bool,
}

impl Default for UserAccount {
    fn default() -> Self {
        Self {
            full_name: String::new(),
            username: String::new(),
            hostname: "crabby-pc".into(),
            password: String::new(),
            password_confirm: String::new(),
            autologin: false,
            admin: true,
        }
    }
}

/// Derive a login name from a display name ("Roshan Singh" ->
/// "roshan"). ASCII-lowercase letters/digits, must not start
/// with a digit.
pub fn derive_username(full_name: &str) -> String {
    let first = full_name.split_whitespace().next().unwrap_or("");
    let mut out: String = first
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    while out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.remove(0);
    }
    out.truncate(32);
    out
}

pub fn valid_username(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 32
        && u.chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && u.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && u != "root"
        && u != "crabby" // live user; installed user must differ
}

pub fn valid_hostname(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 63
        && !h.starts_with('-')
        && !h.ends_with('-')
        && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// 0 (empty) .. 4 (strong). Length + character classes; common
/// passwords score low regardless.
pub fn password_strength(pw: &str) -> u8 {
    if pw.is_empty() {
        return 0;
    }
    const COMMON: [&str; 6] = [
        "password",
        "12345678",
        "qwerty123",
        "letmein1",
        "crabby123",
        "changeme",
    ];
    if COMMON.contains(&pw.to_ascii_lowercase().as_str()) {
        return 1;
    }
    let classes = [
        pw.chars().any(|c| c.is_ascii_lowercase()),
        pw.chars().any(|c| c.is_ascii_uppercase()),
        pw.chars().any(|c| c.is_ascii_digit()),
        pw.chars().any(|c| !c.is_ascii_alphanumeric()),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    let mut score = 0u8;
    if pw.len() >= 8 {
        score += 1;
    }
    if pw.len() >= 12 {
        score += 1;
    }
    if classes >= 3 {
        score += 1;
    }
    if classes == 4 && pw.len() >= 10 {
        score += 1;
    }
    score.min(4)
}

impl UserAccount {
    pub fn errors(&self) -> Vec<String> {
        let mut e = Vec::new();
        if self.full_name.trim().is_empty() {
            e.push("enter your name".into());
        }
        if !valid_username(&self.username) {
            e.push(
                "username must start with a lowercase letter, use a-z 0-9 _ -, and not be root/crabby"
                    .into(),
            );
        }
        if !valid_hostname(&self.hostname) {
            e.push(
                "computer name must be letters/digits/hyphens, not starting or ending with -"
                    .into(),
            );
        }
        if self.password.len() < 8 {
            e.push("password must be at least 8 characters".into());
        }
        if self.password != self.password_confirm {
            e.push("passwords do not match".into());
        }
        if self.autologin && password_strength(&self.password) < 2 {
            e.push(
                "autologin with a weak password is refused; strengthen it or turn autologin off"
                    .into(),
            );
        }
        e
    }
}

/// Welcome-step requirement checks (Calamares shows these on
/// Welcome). Demo values in the prototype, labelled as such.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Requirements {
    pub ram_gib: u32,
    pub free_disk_gib: u32,
    pub uefi: bool,
    pub network: bool,
    pub on_ac_power: bool,
}

impl Default for Requirements {
    fn default() -> Self {
        Self {
            ram_gib: 16,
            free_disk_gib: 512,
            uefi: true,
            network: true,
            on_ac_power: true,
        }
    }
}

impl Requirements {
    /// (label, ok, detail). RAM/disk are hard gates; network and
    /// AC power are warnings (install works offline/on battery).
    pub fn checks(&self) -> Vec<(String, bool, String)> {
        vec![
            (
                "Memory".into(),
                self.ram_gib >= 4,
                format!("{} GiB (4 GiB minimum)", self.ram_gib),
            ),
            (
                "Disk space".into(),
                self.free_disk_gib >= MIN_INSTALL_GIB,
                format!(
                    "{} GiB available ({} GiB minimum)",
                    self.free_disk_gib, MIN_INSTALL_GIB
                ),
            ),
            (
                "Firmware".into(),
                true,
                if self.uefi {
                    "UEFI (EFI system partition will be created)".into()
                } else {
                    "BIOS (GRUB will install to the MBR)".into()
                },
            ),
            (
                "Network".into(),
                self.network,
                if self.network {
                    "connected (updates can download during install)".into()
                } else {
                    "offline: install still works, updates wait".into()
                },
            ),
            (
                "Power".into(),
                self.on_ac_power,
                if self.on_ac_power {
                    "plugged in".into()
                } else {
                    "on battery: plug in before installing".into()
                },
            ),
        ]
    }
    pub fn hard_gates_ok(&self) -> bool {
        self.ram_gib >= 4 && self.free_disk_gib >= MIN_INSTALL_GIB
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstallerState {
    pub step: Step,
    pub language: usize,
    pub timezone: usize,
    pub keyboard: usize,
    pub keyboard_test: String,
    pub disks: Vec<Disk>,
    pub disk: usize,
    pub mode: PartitionMode,
    pub root_fs: RootFs,
    pub encrypt_root: bool,
    pub separate_home: bool,
    pub swap: bool,
    /// Alongside: GiB to give Crabby Linux.
    pub alongside_gib: u32,
    /// Manual: indices into the selected disk's partitions.
    pub manual_root: Option<usize>,
    pub manual_esp: Option<usize>,
    pub user: UserAccount,
    /// Optional live-persistence enable plan (separate from the
    /// installed system; see persistence.rs).
    pub persistence: Option<PersistencePlan>,
    pub requirements: Requirements,
    /// Where disks/requirements came from, shown in the UI:
    /// probed from this machine, or labelled demo fallback.
    pub data_source: String,
    /// Probe notes (unknowns, hardware verdicts) shown on
    /// Welcome; empty for demo data.
    pub probe_notes: Vec<String>,
    /// Summary step: user ticked "I understand this erases...".
    pub erase_acknowledged: bool,
}

impl Default for InstallerState {
    fn default() -> Self {
        Self::demo()
    }
}

impl InstallerState {
    /// Seeded state for screenshots/QA (labelled demo data).
    pub fn demo() -> Self {
        let mut user = UserAccount {
            full_name: "Demo User".into(),
            username: "demo".into(),
            hostname: "crabby-pc".into(),
            password: "correct-horse-9".into(),
            password_confirm: "correct-horse-9".into(),
            autologin: false,
            admin: true,
        };
        user.username = derive_username(&user.full_name);
        Self {
            step: Step::Welcome,
            language: 0,
            timezone: 0,
            keyboard: 0,
            keyboard_test: String::new(),
            disks: demo_disks(),
            disk: 0,
            mode: PartitionMode::EraseDisk,
            root_fs: RootFs::Ext4,
            encrypt_root: false,
            separate_home: false,
            swap: true,
            alongside_gib: 64,
            manual_root: None,
            manual_esp: None,
            user,
            persistence: None,
            requirements: Requirements::default(),
            data_source: "demo data (not probed)".into(),
            probe_notes: Vec::new(),
            erase_acknowledged: false,
        }
    }

    pub fn selected_disk(&self) -> Option<&Disk> {
        self.disks.get(self.disk)
    }

    /// Computed partition layout for the current choices.
    pub fn layout(&self) -> Vec<PlannedPartition> {
        let Some(disk) = self.selected_disk() else {
            return Vec::new();
        };
        let swap = if self.swap { SWAP_GIB } else { 0 };
        match self.mode {
            PartitionMode::EraseDisk => {
                let total = disk.size_gib;
                let mut parts = vec![PlannedPartition {
                    mount: "/boot/efi".into(),
                    size_gib: ESP_GIB,
                    fs: "fat32".into(),
                    format: true,
                    note: "EFI system partition".into(),
                }];
                let rest = total.saturating_sub(ESP_GIB + swap);
                if self.separate_home && rest > 32 {
                    let home = rest / 2;
                    parts.push(PlannedPartition {
                        mount: "/".into(),
                        size_gib: rest - home,
                        fs: self.root_fs.label().into(),
                        format: true,
                        note: root_note(self.encrypt_root),
                    });
                    parts.push(PlannedPartition {
                        mount: "/home".into(),
                        size_gib: home,
                        fs: self.root_fs.label().into(),
                        format: true,
                        note: "separate home (kept across reinstalls)".into(),
                    });
                } else {
                    parts.push(PlannedPartition {
                        mount: "/".into(),
                        size_gib: rest,
                        fs: self.root_fs.label().into(),
                        format: true,
                        note: root_note(self.encrypt_root),
                    });
                }
                if swap > 0 {
                    parts.push(PlannedPartition {
                        mount: "swap".into(),
                        size_gib: swap,
                        fs: "swap".into(),
                        format: true,
                        note: "swap".into(),
                    });
                }
                parts
            }
            PartitionMode::Alongside => {
                let total = self.alongside_gib;
                let mut parts = vec![
                    PlannedPartition {
                        mount: "/boot/efi".into(),
                        size_gib: ESP_GIB,
                        fs: "fat32".into(),
                        format: false,
                        note: "reuse existing EFI partition".into(),
                    },
                    PlannedPartition {
                        mount: "/".into(),
                        size_gib: total.saturating_sub(swap),
                        fs: self.root_fs.label().into(),
                        format: true,
                        note: format!(
                            "new partition in space freed by shrinking {}",
                            disk.partitions
                                .iter()
                                .max_by_key(|p| p.size_gib)
                                .map(|p| p.name.as_str())
                                .unwrap_or("existing partition")
                        ),
                    },
                ];
                if swap > 0 {
                    parts.push(PlannedPartition {
                        mount: "swap".into(),
                        size_gib: swap,
                        fs: "swap".into(),
                        format: true,
                        note: "swap".into(),
                    });
                }
                parts
            }
            PartitionMode::Manual => {
                let mut parts = Vec::new();
                if let Some(i) = self.manual_esp {
                    if let Some(p) = disk.partitions.get(i) {
                        parts.push(PlannedPartition {
                            mount: "/boot/efi".into(),
                            size_gib: p.size_gib,
                            fs: p.fs.clone(),
                            format: false,
                            note: format!("{} (existing, not formatted)", p.name),
                        });
                    }
                }
                if let Some(i) = self.manual_root {
                    if let Some(p) = disk.partitions.get(i) {
                        parts.push(PlannedPartition {
                            mount: "/".into(),
                            size_gib: p.size_gib,
                            fs: self.root_fs.label().into(),
                            format: true,
                            note: format!("{} (will be formatted)", p.name),
                        });
                    }
                }
                parts
            }
        }
    }

    /// Validation errors blocking advance from `step`.
    pub fn step_errors(&self, step: Step) -> Vec<String> {
        match step {
            Step::Welcome => {
                if self.requirements.hard_gates_ok() {
                    Vec::new()
                } else {
                    vec!["this machine does not meet the minimum requirements".into()]
                }
            }
            Step::Location | Step::Keyboard => Vec::new(),
            Step::Partitions => self.partition_errors(),
            Step::Users => self.user.errors(),
            Step::Summary => {
                let mut e = self.partition_errors();
                e.extend(self.user.errors());
                if self.mode == PartitionMode::EraseDisk && !self.erase_acknowledged {
                    e.push("tick the erase acknowledgement to continue".into());
                }
                e
            }
            Step::Install | Step::Finished => Vec::new(),
        }
    }

    fn partition_errors(&self) -> Vec<String> {
        let mut e = Vec::new();
        let Some(disk) = self.selected_disk() else {
            return vec!["no disk selected".into()];
        };
        if disk.is_boot_medium {
            e.push(format!(
                "{} is the live boot medium; choose another disk",
                disk.device
            ));
        } else if let Some(refusal) = &disk.refusal {
            e.push(format!("{} refused as target: {refusal}", disk.device));
        }
        if disk.size_gib < MIN_INSTALL_GIB {
            e.push(format!(
                "{} is {} GiB; Crabby Linux needs at least {} GiB",
                disk.device, disk.size_gib, MIN_INSTALL_GIB
            ));
        }
        match self.mode {
            PartitionMode::Alongside => {
                let biggest = disk
                    .partitions
                    .iter()
                    .map(|p| p.size_gib)
                    .max()
                    .unwrap_or(0);
                if self.alongside_gib < MIN_INSTALL_GIB {
                    e.push(format!(
                        "alongside size {} GiB is below the {} GiB minimum",
                        self.alongside_gib, MIN_INSTALL_GIB
                    ));
                }
                if self.alongside_gib + 16 > biggest {
                    e.push(format!(
                        "cannot shrink the largest partition ({biggest} GiB) by {} GiB and leave it usable",
                        self.alongside_gib
                    ));
                }
            }
            PartitionMode::Manual => {
                match self.manual_root {
                    None => e.push("choose a partition for / (root)".into()),
                    Some(i) => match disk.partitions.get(i) {
                        None => e.push("root partition selection is stale".into()),
                        Some(p) if p.size_gib < MIN_INSTALL_GIB => e.push(format!(
                            "root partition {} is {} GiB; needs at least {} GiB",
                            p.name, p.size_gib, MIN_INSTALL_GIB
                        )),
                        Some(_) => {}
                    },
                }
                if self.requirements.uefi && self.manual_esp.is_none() {
                    e.push("UEFI install needs an EFI system partition".into());
                }
                if self.manual_root.is_some() && self.manual_root == self.manual_esp {
                    e.push("root and EFI must be different partitions".into());
                }
            }
            PartitionMode::EraseDisk => {}
        }
        // Deep geometry/config validation (configgen): overlap,
        // ESP size/fs, duplicate mounts, alongside ESP reformat.
        // Codes already covered above are not repeated.
        {
            let parts = crate::configgen::detailed_partitions(self);
            let report = crate::configgen::validate_partition_plan(self, &parts);
            for issue in report.errors() {
                if !matches!(issue.code, "boot-medium" | "no-disk" | "no-esp" | "no-root") {
                    e.push(issue.message.clone());
                }
            }
        }
        if let Some(plan) = &self.persistence {
            let facts = TargetFacts {
                is_boot_medium: self
                    .disks
                    .iter()
                    .any(|d| d.device == plan.device && d.is_boot_medium),
                has_existing_data: true,
                available_gib: self
                    .disks
                    .iter()
                    .find(|d| d.device == plan.device)
                    .map(|d| d.size_gib)
                    .unwrap_or(0),
            };
            // Confirmation is collected at setup time, not in the
            // installer summary; only structural errors block here.
            let report = plan.validate(facts);
            e.extend(
                report
                    .errors
                    .into_iter()
                    .filter(|m| !m.contains("type the device name")),
            );
        }
        e
    }

    pub fn can_advance(&self) -> bool {
        self.step_errors(self.step).is_empty()
    }

    pub fn advance(&mut self) -> Result<(), Vec<String>> {
        let errors = self.step_errors(self.step);
        if !errors.is_empty() {
            return Err(errors);
        }
        let idx = self.step.index();
        if idx + 1 < Step::ALL.len() {
            self.step = Step::ALL[idx + 1];
        }
        Ok(())
    }

    pub fn back(&mut self) -> bool {
        // Never go back once installing/finished (Calamares rule).
        if matches!(self.step, Step::Install | Step::Finished) {
            return false;
        }
        let idx = self.step.index();
        if idx == 0 {
            return false;
        }
        self.step = Step::ALL[idx - 1];
        true
    }

    /// Summary rows for the Summary step / CLI.
    pub fn summary_lines(&self) -> Vec<(String, String)> {
        let disk = self
            .selected_disk()
            .map(|d| {
                // Show the serial identity the manifest will
                // seal, when the probe found one; demo and
                // no-serial output is unchanged.
                match d.serial.as_deref().filter(|s| !s.trim().is_empty()) {
                    Some(serial) => format!(
                        "{} ({}, {} GiB, serial {})",
                        d.device, d.model, d.size_gib, serial
                    ),
                    None => format!("{} ({}, {} GiB)", d.device, d.model, d.size_gib),
                }
            })
            .unwrap_or_else(|| "none".into());
        let layout = self
            .layout()
            .iter()
            .map(|p| {
                format!(
                    "{} {} GiB {}{}",
                    p.mount,
                    p.size_gib,
                    p.fs,
                    if p.format { " (format)" } else { "" }
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        let mut rows = vec![
            (
                "Language".into(),
                format!(
                    "{} ({})",
                    LANGUAGES[self.language.min(7)].0,
                    LANGUAGES[self.language.min(7)].1
                ),
            ),
            ("Time zone".into(), TIMEZONES[self.timezone.min(7)].1.into()),
            (
                "Keyboard".into(),
                format!(
                    "{} ({})",
                    KEYBOARDS[self.keyboard.min(6)].0,
                    KEYBOARDS[self.keyboard.min(6)].1
                ),
            ),
            ("Install mode".into(), self.mode.title().into()),
            ("Disk".into(), disk),
            ("Layout".into(), layout),
            (
                "Encryption".into(),
                if self.encrypt_root {
                    "LUKS on root (passphrase at boot)".into()
                } else {
                    "none".into()
                },
            ),
            (
                "User".into(),
                format!(
                    "{} ({}){}",
                    self.user.full_name,
                    self.user.username,
                    if self.user.admin {
                        ", administrator"
                    } else {
                        ""
                    }
                ),
            ),
            ("Computer name".into(), self.user.hostname.clone()),
            (
                "Autologin".into(),
                if self.user.autologin {
                    "on".into()
                } else {
                    "off".into()
                },
            ),
        ];
        if let Some(plan) = &self.persistence {
            rows.push((
                "Live persistence".into(),
                format!(
                    "{} GiB on {}, {} (home-only, opt-in boot entry)",
                    plan.size_gib,
                    plan.device,
                    match plan.encryption {
                        Encryption::Luks => "LUKS",
                        Encryption::None => "unencrypted",
                    }
                ),
            ));
        }
        rows
    }

    /// Build the Calamares-style job plan. Fails with the same
    /// errors the Summary step shows.
    pub fn build_plan(&self) -> Result<InstallPlan, Vec<String>> {
        let errors = self.step_errors(Step::Summary);
        if !errors.is_empty() {
            return Err(errors);
        }
        let disk = self.selected_disk().unwrap();
        let mut jobs: Vec<Job> = Vec::new();
        let mut job =
            |module: &str, title: String, detail: String, destructive: bool, weight: u32| {
                jobs.push(Job {
                    module: module.into(),
                    title,
                    detail,
                    destructive,
                    weight,
                });
            };
        match self.mode {
            PartitionMode::EraseDisk => job(
                "partition",
                format!("Erase {} and create the layout", disk.device),
                self.layout()
                    .iter()
                    .map(|p| format!("{} {} GiB {}", p.mount, p.size_gib, p.fs))
                    .collect::<Vec<_>>()
                    .join(", "),
                true,
                10,
            ),
            PartitionMode::Alongside => job(
                "partition",
                format!(
                    "Shrink existing partition, create {} GiB for Crabby Linux",
                    self.alongside_gib
                ),
                format!("on {}", disk.device),
                true,
                12,
            ),
            PartitionMode::Manual => job(
                "partition",
                "Format the chosen root partition".into(),
                self.layout()
                    .iter()
                    .map(|p| format!("{} -> {}", p.note, p.mount))
                    .collect::<Vec<_>>()
                    .join(", "),
                true,
                8,
            ),
        }
        if self.encrypt_root {
            job(
                "luks",
                "LUKS-encrypt the root partition".into(),
                "passphrase asked twice, never stored".into(),
                true,
                4,
            );
        }
        job(
            "mount",
            "Mount target partitions".into(),
            "/, /boot/efi, swap".into(),
            false,
            2,
        );
        job(
            "unpackfs",
            "Copy the Crabby Linux system image".into(),
            "Debian base + Crabby suite (catalog: packaging/suite-apps.tsv)".into(),
            false,
            45,
        );
        job(
            "machineid",
            "Generate machine ID".into(),
            "/etc/machine-id".into(),
            false,
            1,
        );
        job(
            "fstab",
            "Write /etc/fstab".into(),
            "by UUID, root + EFI + swap".into(),
            false,
            1,
        );
        job(
            "locale",
            "Set language and time zone".into(),
            format!(
                "{} / {}",
                LANGUAGES[self.language.min(7)].1,
                TIMEZONES[self.timezone.min(7)].1
            ),
            false,
            2,
        );
        job(
            "keyboard",
            "Set keyboard layout".into(),
            KEYBOARDS[self.keyboard.min(6)].1.into(),
            false,
            1,
        );
        job(
            "users",
            format!(
                "Create user {} ({})",
                self.user.username, self.user.full_name
            ),
            format!(
                "hostname {}, admin {}, autologin {}",
                self.user.hostname, self.user.admin, self.user.autologin
            ),
            false,
            3,
        );
        job(
            "displaymanager",
            "Configure LightDM + Crabby session".into(),
            "first-boot wizard runs once for the new user".into(),
            false,
            2,
        );
        job(
            "grub",
            "Install GRUB bootloader".into(),
            if self.requirements.uefi {
                "UEFI, EFI system partition".into()
            } else {
                "BIOS, MBR".into()
            },
            true,
            6,
        );
        if let Some(plan) = &self.persistence {
            job(
                "persistence",
                "Set up live persistence (opt-in boot entry)".into(),
                format!(
                    "{} GiB on {}, home-only union, {}",
                    plan.size_gib,
                    plan.device,
                    plan.encryption.boot_value()
                ),
                true,
                5,
            );
        }
        job(
            "umount",
            "Unmount and finish".into(),
            "sync, unmount target".into(),
            false,
            2,
        );
        Ok(InstallPlan { jobs })
    }
}

fn root_note(encrypt: bool) -> String {
    if encrypt {
        "root (LUKS encrypted)".into()
    } else {
        "root".into()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub module: String,
    pub title: String,
    pub detail: String,
    pub destructive: bool,
    pub weight: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstallPlan {
    pub jobs: Vec<Job>,
}

impl InstallPlan {
    pub fn total_weight(&self) -> u32 {
        self.jobs.iter().map(|j| j.weight).sum()
    }

    /// Deterministic dry-run log: what would happen, in order,
    /// with destructive jobs flagged. Writes nothing.
    pub fn dry_run_log(&self) -> Vec<String> {
        let mut lines =
            vec!["DRY RUN: no disk will be opened, partitioned, formatted or written.".into()];
        for (i, j) in self.jobs.iter().enumerate() {
            lines.push(format!(
                "[{}/{}] {}{}: {} — {}",
                i + 1,
                self.jobs.len(),
                j.module,
                if j.destructive { " (DESTRUCTIVE)" } else { "" },
                j.title,
                j.detail
            ));
        }
        lines.push("DRY RUN complete: plan is valid, nothing was changed.".into());
        lines
    }

    /// The prototype never executes for real.
    pub fn execute_real(&self) -> Result<(), String> {
        Err("prototype: real installation is refused until the privileged helper, QEMU install test and real-hardware gates in docs/DISTRO_INSTALLER.md pass".into())
    }

    pub fn to_json(&self, state: &InstallerState) -> String {
        let summary: Vec<String> = state
            .summary_lines()
            .iter()
            .map(|(k, v)| {
                format!(
                    "    {}: {}",
                    json_str(&k.to_ascii_lowercase().replace(' ', "_")),
                    json_str(v)
                )
            })
            .collect();
        let jobs: Vec<String> = self
            .jobs
            .iter()
            .map(|j| {
                format!(
                    "    {{\"module\": {}, \"title\": {}, \"detail\": {}, \"destructive\": {}, \"weight\": {}}}",
                    json_str(&j.module),
                    json_str(&j.title),
                    json_str(&j.detail),
                    j.destructive,
                    j.weight
                )
            })
            .collect();
        format!(
            "{{\n  \"prototype\": true,\n  \"dry_run\": true,\n  \"summary\": {{\n{}\n  }},\n  \"jobs\": [\n{}\n  ]\n}}\n",
            summary.join(",\n"),
            jobs.join(",\n")
        )
    }
}

pub fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Simulated install progress over a plan (Install step).
#[derive(Debug, Clone)]
pub struct Progress {
    pub plan: InstallPlan,
    /// 0..=total_weight
    pub done_weight: f32,
}

impl Progress {
    pub fn new(plan: InstallPlan) -> Self {
        Self {
            plan,
            done_weight: 0.0,
        }
    }
    pub fn fraction(&self) -> f32 {
        let total = self.plan.total_weight() as f32;
        if total <= 0.0 {
            1.0
        } else {
            (self.done_weight / total).clamp(0.0, 1.0)
        }
    }
    pub fn is_done(&self) -> bool {
        self.fraction() >= 1.0
    }
    /// Advance by `weight` units; returns the current job.
    pub fn advance(&mut self, weight: f32) -> Option<&Job> {
        self.done_weight = (self.done_weight + weight).min(self.plan.total_weight() as f32);
        self.current_job()
    }
    pub fn current_job(&self) -> Option<&Job> {
        let mut acc = 0.0f32;
        for j in &self.plan.jobs {
            acc += j.weight as f32;
            if self.done_weight < acc {
                return Some(j);
            }
        }
        self.plan.jobs.last()
    }
    pub fn completed_jobs(&self) -> usize {
        let mut acc = 0.0f32;
        let mut n = 0;
        for j in &self.plan.jobs {
            acc += j.weight as f32;
            if self.done_weight >= acc {
                n += 1;
            }
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> InstallerState {
        let mut s = InstallerState::demo();
        s.erase_acknowledged = true;
        s
    }

    #[test]
    fn step_walk_respects_validation_and_install_lock() {
        let mut s = InstallerState::demo();
        assert_eq!(s.step, Step::Welcome);
        assert!(!s.back());
        s.advance().unwrap();
        assert_eq!(s.step, Step::Location);
        assert!(s.back());
        s.step = Step::Install;
        assert!(!s.back(), "no going back once installing");
        s.step = Step::Finished;
        assert!(!s.back());
    }

    #[test]
    fn boot_medium_and_small_disk_are_refused() {
        let mut s = ready();
        s.disk = 2; // USB live medium
        let errors = s.step_errors(Step::Partitions);
        assert!(
            errors.iter().any(|e| e.contains("boot medium")),
            "{errors:?}"
        );
        assert!(s.build_plan().is_err());
    }

    #[test]
    fn erase_layout_sums_to_disk() {
        let s = ready();
        let layout = s.layout();
        let total: u32 = layout.iter().map(|p| p.size_gib).sum();
        assert_eq!(total, 512);
        assert_eq!(layout[0].mount, "/boot/efi");
        assert!(layout.iter().any(|p| p.mount == "/" && p.format));
        let mut s2 = ready();
        s2.separate_home = true;
        let layout2 = s2.layout();
        assert_eq!(layout2.iter().map(|p| p.size_gib).sum::<u32>(), 512);
        assert!(layout2.iter().any(|p| p.mount == "/home"));
    }

    #[test]
    fn alongside_and_manual_validation() {
        let mut s = ready();
        s.mode = PartitionMode::Alongside;
        s.alongside_gib = 8;
        assert!(!s.step_errors(Step::Partitions).is_empty(), "too small");
        s.alongside_gib = 500;
        assert!(
            !s.step_errors(Step::Partitions).is_empty(),
            "cannot shrink that far"
        );
        s.alongside_gib = 64;
        assert!(s.step_errors(Step::Partitions).is_empty());
        assert!(!s.layout()[0].format, "EFI reused, not formatted");

        s.mode = PartitionMode::Manual;
        assert!(
            !s.step_errors(Step::Partitions).is_empty(),
            "no root chosen"
        );
        s.manual_root = Some(2); // 111 GiB ext4
        assert!(
            !s.step_errors(Step::Partitions).is_empty(),
            "UEFI needs ESP"
        );
        s.manual_esp = Some(0);
        assert!(s.step_errors(Step::Partitions).is_empty());
        s.manual_esp = Some(2);
        assert!(!s.step_errors(Step::Partitions).is_empty(), "root != EFI");
    }

    #[test]
    fn user_validation_rules() {
        assert_eq!(derive_username("Roshan Kumar Singh"), "roshan");
        assert_eq!(derive_username("  9lives Cat"), "lives");
        assert!(valid_username("roshan_1"));
        assert!(!valid_username("Root"));
        assert!(!valid_username("root"));
        assert!(!valid_username("crabby"));
        assert!(!valid_username("9bob"));
        assert!(valid_hostname("crabby-pc"));
        assert!(!valid_hostname("-bad"));
        assert!(!valid_hostname("bad_name"));
        assert_eq!(password_strength(""), 0);
        assert_eq!(password_strength("password"), 1);
        assert!(password_strength("correct-horse-9") >= 2);
        assert_eq!(password_strength("Tr0ub4dor&3xtra"), 4);

        let mut u = UserAccount::default();
        assert!(!u.errors().is_empty());
        u.full_name = "Demo User".into();
        u.username = "demo".into();
        u.password = "correct-horse-9".into();
        u.password_confirm = "different-9".into();
        assert!(u.errors().iter().any(|e| e.contains("do not match")));
        u.password_confirm = u.password.clone();
        assert!(u.errors().is_empty());
        u.autologin = true;
        u.password = "weakweak".into();
        u.password_confirm = "weakweak".into();
        assert!(u.errors().iter().any(|e| e.contains("autologin")));
    }

    #[test]
    fn summary_requires_erase_acknowledgement() {
        let mut s = InstallerState::demo();
        assert!(s
            .step_errors(Step::Summary)
            .iter()
            .any(|e| e.contains("acknowledgement")));
        s.erase_acknowledged = true;
        assert!(s.step_errors(Step::Summary).is_empty());
        s.mode = PartitionMode::Alongside;
        s.erase_acknowledged = false;
        assert!(
            s.step_errors(Step::Summary).is_empty(),
            "alongside needs no erase ack"
        );
    }

    #[test]
    fn plan_is_calamares_shaped_dry_run_only() {
        let s = ready();
        let plan = s.build_plan().unwrap();
        let modules: Vec<&str> = plan.jobs.iter().map(|j| j.module.as_str()).collect();
        assert_eq!(
            modules,
            [
                "partition",
                "mount",
                "unpackfs",
                "machineid",
                "fstab",
                "locale",
                "keyboard",
                "users",
                "displaymanager",
                "grub",
                "umount"
            ]
        );
        assert!(plan.jobs[0].destructive);
        assert!(plan.execute_real().is_err());
        let log = plan.dry_run_log();
        assert!(log[0].contains("DRY RUN"));
        assert!(log.iter().any(|l| l.contains("DESTRUCTIVE")));
        let json = plan.to_json(&s);
        assert!(json.contains("\"dry_run\": true"));
        assert!(json.contains("\"module\": \"unpackfs\""));
        // Password must never leak into summary/plan/json.
        assert!(!json.contains("correct-horse"));
        assert!(!log.join("\n").contains("correct-horse"));
    }

    #[test]
    fn persistence_option_joins_plan_and_validates() {
        let mut s = ready();
        s.persistence = Some(PersistencePlan {
            device: "/dev/sdb".into(), // the boot medium: refused
            ..Default::default()
        });
        assert!(!s.step_errors(Step::Partitions).is_empty());
        s.persistence = Some(PersistencePlan {
            device: "/dev/sda".into(),
            size_gib: 16,
            ..Default::default()
        });
        assert!(s.step_errors(Step::Partitions).is_empty());
        let plan = s.build_plan().unwrap();
        assert!(plan.jobs.iter().any(|j| j.module == "persistence"));
        assert!(s
            .summary_lines()
            .iter()
            .any(|(k, v)| k == "Live persistence" && v.contains("LUKS")));
    }

    #[test]
    fn summary_disk_row_shows_serial_only_when_probed() {
        // Demo/no-serial output is pinned unchanged
        // (screenshot fixtures render this row).
        let s = InstallerState::demo();
        let disk_row = |s: &InstallerState| {
            s.summary_lines()
                .into_iter()
                .find(|(k, _)| k == "Disk")
                .map(|(_, v)| v)
                .unwrap()
        };
        assert_eq!(disk_row(&s), "/dev/nvme0n1 (Demo NVMe SSD, 512 GiB)");

        // A probed serial is shown: it is the identity the
        // manifest seals, so the user confirms it here.
        let mut s = InstallerState::demo();
        s.disks[0].serial = Some("S3Z9NB0K123456".into());
        assert_eq!(
            disk_row(&s),
            "/dev/nvme0n1 (Demo NVMe SSD, 512 GiB, serial S3Z9NB0K123456)"
        );

        // An empty serial is not an identity; row unchanged.
        s.disks[0].serial = Some(String::new());
        assert_eq!(disk_row(&s), "/dev/nvme0n1 (Demo NVMe SSD, 512 GiB)");
    }

    #[test]
    fn progress_advances_through_jobs() {
        let plan = ready().build_plan().unwrap();
        let mut p = Progress::new(plan);
        assert_eq!(p.fraction(), 0.0);
        assert_eq!(p.current_job().unwrap().module, "partition");
        p.advance(10_000.0);
        assert!(p.is_done());
        assert_eq!(p.completed_jobs(), p.plan.jobs.len());
    }

    #[test]
    fn requirements_hard_gates() {
        let mut r = Requirements::default();
        assert!(r.hard_gates_ok());
        r.ram_gib = 2;
        assert!(!r.hard_gates_ok());
        assert_eq!(r.checks().len(), 5);
    }
}

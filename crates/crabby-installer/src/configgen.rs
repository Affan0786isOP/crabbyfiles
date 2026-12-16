//! Deep plan validation and generated-config text for the
//! installer: detailed partition geometry, locale / timezone /
//! keyboard profiles, user account files, fstab and bootloader
//! configuration (GRUB UEFI/BIOS and systemd-boot).
//!
//! Everything here is **plan text only**. Functions return
//! strings, argument vectors and validation reports; nothing
//! opens a device, runs a command, or writes a file. The
//! privileged helper (docs/DISTRO_INSTALLER.md gate 1) would
//! consume a bundle like this after the QEMU/hardware gates;
//! `execute_real` in `model` still always refuses. Generated
//! files carry clearly-marked placeholder UUIDs that a real
//! helper must replace with the UUIDs read back after format,
//! and the user password never appears in any generated text
//! (the shadow entry is locked until the helper sets it).

use crate::model::{
    InstallerState, PartitionMode, RootFs, KEYBOARDS, LANGUAGES, MIN_INSTALL_GIB, TIMEZONES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    /// Stable machine-readable code, e.g. "esp-too-small".
    pub code: &'static str,
    pub message: String,
}

impl Issue {
    fn err(code: &'static str, message: String) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message,
        }
    }
    fn warn(code: &'static str, message: String) -> Self {
        Self {
            severity: Severity::Warning,
            code,
            message,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidationReport {
    pub issues: Vec<Issue>,
}

impl ValidationReport {
    pub fn errors(&self) -> Vec<&Issue> {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .collect()
    }
    pub fn warnings(&self) -> Vec<&Issue> {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .collect()
    }
    pub fn is_ok(&self) -> bool {
        self.errors().is_empty()
    }
    pub fn extend(&mut self, other: ValidationReport) {
        self.issues.extend(other.issues);
    }
}

// ---------- detailed partition geometry ----------

pub const MIB_PER_GIB: u64 = 1024;
/// GPT: first usable sector is after the protective MBR +
/// header + entries; installers align the first partition to
/// 1 MiB and reserve the last MiB for the backup GPT.
pub const GPT_HEAD_RESERVE_MIB: u64 = 1;
pub const GPT_TAIL_RESERVE_MIB: u64 = 1;
pub const MIN_ESP_MIB: u64 = 256;
pub const RECOMMENDED_ESP_MIB: u64 = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailedPartition {
    pub number: u32,
    pub device_node: String,
    pub mount: String,
    /// `None` when reusing an existing partition whose exact
    /// offset the prototype has not probed (manual/alongside).
    pub start_mib: Option<u64>,
    pub size_mib: u64,
    pub fs: String,
    pub format: bool,
    /// GPT type / flags vocabulary: "esp", "swap", "luks",
    /// "root", "home".
    pub role: &'static str,
    /// Placeholder until the helper reads the real UUID back
    /// after formatting. Never a fabricated "real" UUID.
    pub uuid_placeholder: String,
}

impl DetailedPartition {
    pub fn end_mib(&self) -> Option<u64> {
        self.start_mib.map(|s| s + self.size_mib)
    }
}

/// Linux partition-node naming: nvme0n1 -> nvme0n1p2,
/// mmcblk0 -> mmcblk0p2, sda -> sda2, vda -> vda2.
pub fn partition_node(disk_device: &str, number: u32) -> String {
    let base = disk_device.rsplit('/').next().unwrap_or(disk_device);
    let needs_p =
        base.starts_with("nvme") || base.starts_with("mmcblk") || base.starts_with("loop");
    if needs_p {
        format!("{disk_device}p{number}")
    } else {
        format!("{disk_device}{number}")
    }
}

fn placeholder_uuid(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// Expand the coarse layout into numbered partitions with
/// 1 MiB-aligned offsets (erase mode), or reused-partition
/// entries with unknown offsets (alongside/manual).
pub fn detailed_partitions(state: &InstallerState) -> Vec<DetailedPartition> {
    let Some(disk) = state.selected_disk() else {
        return Vec::new();
    };
    let layout = state.layout();
    let mut out = Vec::new();
    let mut cursor = GPT_HEAD_RESERVE_MIB;
    for (i, p) in layout.iter().enumerate() {
        let number = (i + 1) as u32;
        let role = match p.mount.as_str() {
            "/boot/efi" => "esp",
            "/" => {
                if state.encrypt_root {
                    "luks"
                } else {
                    "root"
                }
            }
            "/home" => "home",
            "swap" => "swap",
            _ => "root",
        };
        let mut size_mib = p.size_gib as u64 * MIB_PER_GIB;
        // Erase layout sums to the whole disk in GiB; the last
        // partition absorbs the GPT head+tail reserves so the
        // detailed geometry fits inside the disk exactly.
        if state.mode == PartitionMode::EraseDisk && i + 1 == layout.len() {
            size_mib = size_mib.saturating_sub(GPT_HEAD_RESERVE_MIB + GPT_TAIL_RESERVE_MIB);
        }
        // Alongside root starts where the shrink frees space:
        // the tail of the disk. Reused ESP / manual partitions
        // keep unknown offsets rather than invented ones.
        let start_mib = match state.mode {
            PartitionMode::EraseDisk => {
                let s = cursor;
                cursor += size_mib;
                Some(s)
            }
            PartitionMode::Alongside if p.mount == "/" => Some(
                (disk.size_gib as u64 * MIB_PER_GIB)
                    .saturating_sub(state.alongside_gib as u64 * MIB_PER_GIB),
            ),
            _ => None,
        };
        out.push(DetailedPartition {
            number,
            device_node: partition_node(&disk.device, number),
            mount: p.mount.clone(),
            start_mib,
            size_mib,
            fs: p.fs.clone(),
            format: p.format,
            role,
            uuid_placeholder: placeholder_uuid(number),
        });
    }
    out
}

/// Structural validation of a detailed partition plan. This is
/// deliberately stricter than the wizard's step checks: it is
/// the last line of defence a privileged helper would re-run
/// before touching a disk.
pub fn validate_partition_plan(
    state: &InstallerState,
    parts: &[DetailedPartition],
) -> ValidationReport {
    let mut r = ValidationReport::default();
    let Some(disk) = state.selected_disk() else {
        r.issues
            .push(Issue::err("no-disk", "no target disk selected".into()));
        return r;
    };
    if disk.is_boot_medium {
        r.issues.push(Issue::err(
            "boot-medium",
            format!("{} is the live boot medium", disk.device),
        ));
    }
    if parts.is_empty() {
        r.issues
            .push(Issue::err("empty-plan", "partition plan is empty".into()));
        return r;
    }
    // Duplicate mounts / numbers.
    for (i, a) in parts.iter().enumerate() {
        for b in &parts[i + 1..] {
            if a.mount == b.mount {
                r.issues.push(Issue::err(
                    "duplicate-mount",
                    format!("mount point {} appears twice", a.mount),
                ));
            }
            if a.number == b.number {
                r.issues.push(Issue::err(
                    "duplicate-number",
                    format!("partition number {} appears twice", a.number),
                ));
            }
        }
    }
    // Root and ESP requirements.
    match parts.iter().find(|p| p.mount == "/") {
        None => r.issues.push(Issue::err(
            "no-root",
            "no root (/) partition in plan".into(),
        )),
        Some(root) => {
            if root.size_mib < MIN_INSTALL_GIB as u64 * MIB_PER_GIB {
                r.issues.push(Issue::err(
                    "root-too-small",
                    format!(
                        "root is {} MiB; minimum is {} GiB",
                        root.size_mib, MIN_INSTALL_GIB
                    ),
                ));
            }
            if !matches!(root.fs.as_str(), "ext4" | "btrfs") {
                r.issues.push(Issue::err(
                    "root-fs",
                    format!("root filesystem {:?} is not ext4/btrfs", root.fs),
                ));
            }
            if state.mode == PartitionMode::EraseDisk && !root.format {
                r.issues.push(Issue::err(
                    "root-not-formatted",
                    "erase-disk root must be formatted".into(),
                ));
            }
        }
    }
    if state.requirements.uefi {
        match parts.iter().find(|p| p.mount == "/boot/efi") {
            None => r.issues.push(Issue::err(
                "no-esp",
                "UEFI install has no EFI system partition".into(),
            )),
            Some(esp) => {
                if esp.size_mib < MIN_ESP_MIB {
                    r.issues.push(Issue::err(
                        "esp-too-small",
                        format!(
                            "EFI partition is {} MiB; minimum is {MIN_ESP_MIB} MiB",
                            esp.size_mib
                        ),
                    ));
                } else if esp.size_mib < RECOMMENDED_ESP_MIB {
                    r.issues.push(Issue::warn(
                        "esp-small",
                        format!(
                            "EFI partition is {} MiB; {RECOMMENDED_ESP_MIB} MiB+ recommended for kernel/firmware updates",
                            esp.size_mib
                        ),
                    ));
                }
                if !matches!(esp.fs.as_str(), "fat32" | "vfat") {
                    r.issues.push(Issue::err(
                        "esp-fs",
                        format!("EFI partition filesystem {:?} is not fat32", esp.fs),
                    ));
                }
                // Reformatting a shared ESP in alongside mode
                // would delete other systems' bootloaders.
                if state.mode == PartitionMode::Alongside && esp.format {
                    r.issues.push(Issue::err(
                        "esp-reformat-alongside",
                        "alongside mode must reuse, never reformat, the shared EFI partition"
                            .into(),
                    ));
                }
            }
        }
    }
    // Geometry: alignment, overlap, disk bounds.
    let disk_mib = disk.size_gib as u64 * MIB_PER_GIB;
    let mut known: Vec<&DetailedPartition> =
        parts.iter().filter(|p| p.start_mib.is_some()).collect();
    known.sort_by_key(|p| p.start_mib.unwrap_or(0));
    for p in &known {
        let start = p.start_mib.unwrap_or(0);
        if start < GPT_HEAD_RESERVE_MIB {
            r.issues.push(Issue::err(
                "gpt-head",
                format!(
                    "{} starts at {start} MiB, inside the GPT head reserve",
                    p.device_node
                ),
            ));
        }
        if let Some(end) = p.end_mib() {
            if end > disk_mib.saturating_sub(GPT_TAIL_RESERVE_MIB)
                && state.mode == PartitionMode::EraseDisk
            {
                // Erase layout sums to the full disk size, so
                // the tail reserve is reported, not hidden:
                // a real helper shrinks the last partition.
                r.issues.push(Issue::warn(
                    "gpt-tail-reserve",
                    format!(
                        "{} ends at {end} MiB of {disk_mib} MiB; helper must leave {GPT_TAIL_RESERVE_MIB} MiB for the backup GPT",
                        p.device_node
                    ),
                ));
            }
            if end > disk_mib {
                r.issues.push(Issue::err(
                    "beyond-disk",
                    format!(
                        "{} ends beyond the disk ({end} > {disk_mib} MiB)",
                        p.device_node
                    ),
                ));
            }
        }
    }
    for pair in known.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if let (Some(a_end), Some(b_start)) = (a.end_mib(), b.start_mib) {
            if a_end > b_start {
                r.issues.push(Issue::err(
                    "overlap",
                    format!(
                        "{} (ends {a_end} MiB) overlaps {} (starts {b_start} MiB)",
                        a.device_node, b.device_node
                    ),
                ));
            }
        }
    }
    let total_mib: u64 = parts.iter().map(|p| p.size_mib).sum();
    if state.mode == PartitionMode::EraseDisk && total_mib > disk_mib {
        r.issues.push(Issue::err(
            "plan-exceeds-disk",
            format!("planned {total_mib} MiB exceeds disk {disk_mib} MiB"),
        ));
    }
    if state.encrypt_root {
        r.issues.push(Issue::warn(
            "luks-boot",
            "LUKS root: GRUB needs cryptodisk or an unencrypted /boot; passphrase is asked at boot and never stored in the plan"
                .into(),
        ));
    }
    if !state.swap {
        r.issues.push(Issue::warn(
            "no-swap",
            "no swap partition: hibernation will be unavailable".into(),
        ));
    }
    r
}

// ---------- locale / timezone / keyboard ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleProfile {
    pub language_label: String,
    pub locale: String,
    pub timezone_label: String,
    pub timezone: String,
    pub keyboard_label: String,
    pub keyboard: String,
}

impl LocaleProfile {
    pub fn from_state(state: &InstallerState) -> Self {
        let (language_label, locale) = LANGUAGES[state.language.min(LANGUAGES.len() - 1)];
        let (timezone_label, timezone) = TIMEZONES[state.timezone.min(TIMEZONES.len() - 1)];
        let (keyboard_label, keyboard) = KEYBOARDS[state.keyboard.min(KEYBOARDS.len() - 1)];
        Self {
            language_label: language_label.into(),
            locale: locale.into(),
            timezone_label: timezone_label.into(),
            timezone: timezone.into(),
            keyboard_label: keyboard_label.into(),
            keyboard: keyboard.into(),
        }
    }

    pub fn validate(&self) -> ValidationReport {
        let mut r = ValidationReport::default();
        if !valid_locale(&self.locale) {
            r.issues.push(Issue::err(
                "locale-format",
                format!("locale {:?} is not of the form ll_CC.UTF-8", self.locale),
            ));
        }
        if !valid_timezone(&self.timezone) {
            r.issues.push(Issue::err(
                "timezone-format",
                format!(
                    "time zone {:?} is not an IANA Area/City name",
                    self.timezone
                ),
            ));
        }
        if !valid_keyboard_code(&self.keyboard) {
            r.issues.push(Issue::err(
                "keyboard-format",
                format!(
                    "keyboard code {:?} is not a short XKB layout code",
                    self.keyboard
                ),
            ));
        }
        // Soft consistency hints only: people legitimately mix
        // language, zone and keyboard, so never block on these.
        let region = self.locale.get(3..5).unwrap_or("");
        let zone_country = match self.timezone.as_str() {
            "America/New_York" | "America/Chicago" | "America/Denver" | "America/Los_Angeles" => {
                Some("US")
            }
            "Europe/London" => Some("GB"),
            "Europe/Berlin" => Some("DE"),
            "Asia/Kolkata" => Some("IN"),
            "Asia/Tokyo" => Some("JP"),
            _ => None,
        };
        if let Some(country) = zone_country {
            if !region.is_empty() && region != country {
                r.issues.push(Issue::warn(
                    "locale-zone-mismatch",
                    format!(
                        "locale region {region} differs from time-zone country {country}; formats and clock may surprise"
                    ),
                ));
            }
        }
        r
    }
}

pub fn valid_locale(locale: &str) -> bool {
    // ll_CC.UTF-8 (language 2-3 lowercase, region 2 uppercase).
    let Some((lang_region, charset)) = locale.split_once('.') else {
        return false;
    };
    if charset != "UTF-8" {
        return false;
    }
    let Some((lang, region)) = lang_region.split_once('_') else {
        return false;
    };
    (2..=3).contains(&lang.len())
        && lang.chars().all(|c| c.is_ascii_lowercase())
        && region.len() == 2
        && region.chars().all(|c| c.is_ascii_uppercase())
}

pub fn valid_timezone(tz: &str) -> bool {
    // IANA names: Area/City[/Sub], letters, '_', '-', '+'.
    // Reject traversal / absolute paths outright: this string
    // becomes a symlink target under /usr/share/zoneinfo.
    if tz.is_empty() || tz.starts_with('/') || tz.contains("..") || tz.contains('\\') {
        return false;
    }
    let parts: Vec<&str> = tz.split('/').collect();
    (2..=3).contains(&parts.len())
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '-' | '+'))
        })
}

pub fn valid_keyboard_code(code: &str) -> bool {
    (2..=3).contains(&code.len()) && code.chars().all(|c| c.is_ascii_lowercase())
}

// ---------- bootloader ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootloaderKind {
    GrubUefi,
    GrubBios,
    SystemdBoot,
}

impl BootloaderKind {
    pub fn label(self) -> &'static str {
        match self {
            BootloaderKind::GrubUefi => "GRUB (UEFI)",
            BootloaderKind::GrubBios => "GRUB (BIOS/MBR)",
            BootloaderKind::SystemdBoot => "systemd-boot (UEFI)",
        }
    }
    /// Default choice: GRUB on both firmwares (dual-boot and
    /// LUKS cryptodisk support); systemd-boot is generated as
    /// an alternative entry set on UEFI for comparison.
    pub fn for_state(state: &InstallerState) -> Self {
        if state.requirements.uefi {
            BootloaderKind::GrubUefi
        } else {
            BootloaderKind::GrubBios
        }
    }
}

pub fn valid_uuid(u: &str) -> bool {
    let groups: Vec<&str> = u.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(len, g)| g.len() == *len && g.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Kernel command line built from validated tokens only. Any
/// value containing whitespace/control/quote/semicolon is
/// refused, so a hostile hostname/locale can never smuggle
/// extra kernel parameters into the generated config.
pub fn kernel_cmdline(
    state: &InstallerState,
    parts: &[DetailedPartition],
) -> Result<String, String> {
    let root = parts
        .iter()
        .find(|p| p.mount == "/")
        .ok_or("no root partition for kernel command line")?;
    if !valid_uuid(&root.uuid_placeholder) {
        return Err(format!(
            "root UUID {:?} is malformed",
            root.uuid_placeholder
        ));
    }
    let mut tokens = vec![
        format!("root=UUID={}", root.uuid_placeholder),
        "ro".to_string(),
        "quiet".to_string(),
        "splash".to_string(),
    ];
    if state.encrypt_root {
        tokens.push(format!(
            "cryptdevice=UUID={}:crabby-root",
            root.uuid_placeholder
        ));
        tokens.push("root=/dev/mapper/crabby-root".to_string());
    }
    if let Some(swap) = parts.iter().find(|p| p.mount == "swap") {
        if valid_uuid(&swap.uuid_placeholder) {
            tokens.push(format!("resume=UUID={}", swap.uuid_placeholder));
        }
    }
    let profile = LocaleProfile::from_state(state);
    for (key, value) in [
        ("locale", profile.locale.as_str()),
        ("keyboard", profile.keyboard.as_str()),
    ] {
        if value.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | ';' | '`' | '$')
        }) {
            return Err(format!(
                "{key} value {value:?} is unsafe for a kernel command line"
            ));
        }
    }
    tokens.push(format!("crabby.locale={}", profile.locale));
    tokens.push(format!("crabby.keyboard={}", profile.keyboard));
    Ok(tokens.join(" "))
}

pub fn grub_cfg(state: &InstallerState, parts: &[DetailedPartition]) -> Result<String, String> {
    let cmdline = kernel_cmdline(state, parts)?;
    let root = parts.iter().find(|p| p.mount == "/").unwrap();
    Ok(format!(
        "# Generated by Crabby Installer (dry-run plan text; not written to disk)\n\
         # Placeholder UUIDs must be replaced after formatting.\n\
         set default=0\n\
         set timeout=5\n\
         insmod part_gpt\n\
         insmod ext2\n\
         search --no-floppy --fs-uuid --set=root {}\n\
         menuentry \"Crabby Linux\" {{\n\
         \x20   linux /vmlinuz {cmdline}\n\
         \x20   initrd /initrd.img\n\
         }}\n\
         menuentry \"Crabby Linux (recovery)\" {{\n\
         \x20   linux /vmlinuz root=UUID={} ro single\n\
         \x20   initrd /initrd.img\n\
         }}\n",
        root.uuid_placeholder, root.uuid_placeholder
    ))
}

pub fn grub_default(state: &InstallerState, parts: &[DetailedPartition]) -> Result<String, String> {
    let cmdline = kernel_cmdline(state, parts)?;
    Ok(format!(
        "# /etc/default/grub - generated plan text (dry run)\n\
         GRUB_DEFAULT=0\n\
         GRUB_TIMEOUT=5\n\
         GRUB_DISTRIBUTOR=\"Crabby\"\n\
         GRUB_CMDLINE_LINUX_DEFAULT=\"{cmdline}\"\n\
         GRUB_CMDLINE_LINUX=\"\"\n\
         # Dual-boot probing stays off until the user opts in:\n\
         GRUB_DISABLE_OS_PROBER=true\n"
    ))
}

pub fn systemd_boot_files(
    state: &InstallerState,
    parts: &[DetailedPartition],
) -> Result<Vec<ConfigFile>, String> {
    let cmdline = kernel_cmdline(state, parts)?;
    Ok(vec![
        ConfigFile {
            path: "EFI/loader/loader.conf".into(),
            mode: "0644",
            content: "# Generated plan text (dry run)\ndefault crabby.conf\ntimeout 5\nconsole-mode max\neditor no\n".into(),
        },
        ConfigFile {
            path: "EFI/loader/entries/crabby.conf".into(),
            mode: "0644",
            content: format!(
                "title Crabby Linux\nlinux /vmlinuz\ninitrd /initrd.img\noptions {cmdline}\n"
            ),
        },
    ])
}

/// The efibootmgr invocation a helper *would* run, as an argv
/// vector (never a shell string, never executed here).
pub fn efibootmgr_argv(state: &InstallerState, parts: &[DetailedPartition]) -> Option<Vec<String>> {
    if !state.requirements.uefi {
        return None;
    }
    let disk = state.selected_disk()?;
    let esp = parts.iter().find(|p| p.mount == "/boot/efi")?;
    Some(vec![
        "efibootmgr".into(),
        "--create".into(),
        "--disk".into(),
        disk.device.clone(),
        "--part".into(),
        esp.number.to_string(),
        "--label".into(),
        "Crabby Linux".into(),
        "--loader".into(),
        "\\EFI\\crabby\\grubx64.efi".into(),
    ])
}

/// Re-validate generated bootloader text before it could ever
/// be handed to a helper: balanced braces, a boot entry, a
/// kernel + initrd line, and a root=UUID= token.
pub fn validate_bootloader_text(kind: BootloaderKind, text: &str) -> ValidationReport {
    let mut r = ValidationReport::default();
    let opens = text.matches('{').count();
    let closes = text.matches('}').count();
    if opens != closes {
        r.issues.push(Issue::err(
            "boot-braces",
            format!("unbalanced braces in bootloader config ({opens} open, {closes} close)"),
        ));
    }
    match kind {
        BootloaderKind::GrubUefi | BootloaderKind::GrubBios => {
            if !text.contains("menuentry \"Crabby Linux\"") {
                r.issues.push(Issue::err(
                    "boot-entry",
                    "GRUB config has no Crabby Linux menuentry".into(),
                ));
            }
            if !text
                .lines()
                .any(|l| l.trim_start().starts_with("linux /vmlinuz"))
            {
                r.issues.push(Issue::err(
                    "boot-kernel",
                    "GRUB config has no linux /vmlinuz line".into(),
                ));
            }
            if !text.lines().any(|l| l.trim_start().starts_with("initrd ")) {
                r.issues.push(Issue::err(
                    "boot-initrd",
                    "GRUB config has no initrd line".into(),
                ));
            }
        }
        BootloaderKind::SystemdBoot => {
            if !text.contains("title Crabby Linux") || !text.contains("options ") {
                r.issues.push(Issue::err(
                    "boot-entry",
                    "systemd-boot entry lacks title/options".into(),
                ));
            }
        }
    }
    if !text.contains("root=UUID=") {
        r.issues.push(Issue::err(
            "boot-root",
            "bootloader config has no root=UUID= kernel parameter".into(),
        ));
    }
    if text.contains("root=/dev/sd") || text.contains("root=/dev/nvme") {
        r.issues.push(Issue::err(
            "boot-root-device",
            "root must be by UUID, never a device node that can rename".into(),
        ));
    }
    r
}

// ---------- generated config bundle ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFile {
    pub path: String,
    pub mode: &'static str,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigBundle {
    pub files: Vec<ConfigFile>,
    pub partitions: Vec<DetailedPartition>,
    pub bootloader: BootloaderKind,
    pub efibootmgr_argv: Option<Vec<String>>,
    pub report: ValidationReport,
}

fn fstab(parts: &[DetailedPartition], root_fs: RootFs) -> String {
    let mut out = String::from(
        "# /etc/fstab - generated plan text (dry run); placeholder UUIDs\n\
         # <file system> <mount point> <type> <options> <dump> <pass>\n",
    );
    for p in parts {
        let (fs, options, pass) = match p.mount.as_str() {
            "/" => (root_fs.label(), "defaults,noatime", 1),
            "/boot/efi" => ("vfat", "umask=0077,shortname=winnt", 2),
            "/home" => (root_fs.label(), "defaults,noatime,nodev", 2),
            "swap" => ("swap", "sw", 0),
            _ => (p.fs.as_str(), "defaults", 2),
        };
        out.push_str(&format!(
            "UUID={} {} {} {} 0 {}\n",
            p.uuid_placeholder, p.mount, fs, options, pass
        ));
    }
    out
}

/// GECOS field must not contain ':' ',' or newlines (passwd
/// file structure). Strip rather than fail the whole plan.
fn sanitize_gecos(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ':' | ',' | '\n' | '\r'))
        .collect::<String>()
        .trim()
        .to_string()
}

pub const FIRST_UID: u32 = 1000;

fn user_files(state: &InstallerState) -> Vec<ConfigFile> {
    let u = &state.user;
    let groups = if u.admin {
        "sudo,audio,video,plugdev,netdev"
    } else {
        "audio,video,plugdev,netdev"
    };
    let mut files = vec![
        ConfigFile {
            path: "etc/passwd (append)".into(),
            mode: "0644",
            content: format!(
                "{}:x:{}:{}:{}:/home/{}:/bin/bash\n",
                u.username,
                FIRST_UID,
                FIRST_UID,
                sanitize_gecos(&u.full_name),
                u.username
            ),
        },
        ConfigFile {
            path: "etc/group (append)".into(),
            mode: "0644",
            content: format!(
                "{}:x:{}:\n# supplementary groups for {}: {}\n",
                u.username, FIRST_UID, u.username, groups
            ),
        },
        ConfigFile {
            path: "etc/shadow (append)".into(),
            mode: "0640",
            // Locked placeholder: the helper sets the password
            // via stdin at install time; it is never in a plan.
            content: format!(
                "{}:!:20000:0:99999:7:::\n# password set by helper from stdin, never stored in plan text\n",
                u.username
            ),
        },
        ConfigFile {
            path: "etc/hostname".into(),
            mode: "0644",
            content: format!("{}\n", u.hostname),
        },
        ConfigFile {
            path: "etc/hosts".into(),
            mode: "0644",
            content: format!(
                "127.0.0.1 localhost\n127.0.1.1 {}\n::1 localhost ip6-localhost ip6-loopback\n",
                u.hostname
            ),
        },
    ];
    if u.admin {
        files.push(ConfigFile {
            path: format!("etc/sudoers.d/{}", u.username),
            mode: "0440",
            content: format!(
                "# Generated plan text (dry run)\n{} ALL=(ALL:ALL) ALL\n",
                u.username
            ),
        });
    }
    if u.autologin {
        files.push(ConfigFile {
            path: "etc/lightdm/lightdm.conf.d/50-crabby-autologin.conf".into(),
            mode: "0644",
            content: format!(
                "[Seat:*]\nautologin-user={}\nautologin-user-timeout=0\n",
                u.username
            ),
        });
    }
    files
}

/// Build the full generated-config bundle and validate every
/// part of it. `Err(report)` when any error-severity issue is
/// present; warnings ride along in the bundle.
pub fn build_config_bundle(state: &InstallerState) -> Result<ConfigBundle, ValidationReport> {
    let parts = detailed_partitions(state);
    let mut report = validate_partition_plan(state, &parts);
    let profile = LocaleProfile::from_state(state);
    report.extend(profile.validate());
    for e in state.user.errors() {
        report.issues.push(Issue::err("user", e));
    }
    let bootloader = BootloaderKind::for_state(state);

    let grub = grub_cfg(state, &parts);
    let grub_def = grub_default(state, &parts);
    match (&grub, &grub_def) {
        (Ok(text), Ok(_)) => report.extend(validate_bootloader_text(bootloader, text)),
        (Err(e), _) | (_, Err(e)) => report.issues.push(Issue::err("boot-cmdline", e.clone())),
    }
    if !report.is_ok() {
        return Err(report);
    }
    let mut files = vec![
        ConfigFile {
            path: "etc/locale.conf".into(),
            mode: "0644",
            content: format!("LANG={}\n", profile.locale),
        },
        ConfigFile {
            path: "etc/vconsole.conf".into(),
            mode: "0644",
            content: format!("KEYMAP={}\nFONT=Lat2-Terminus16\n", profile.keyboard),
        },
        ConfigFile {
            path: "etc/default/keyboard".into(),
            mode: "0644",
            content: format!(
                "XKBMODEL=\"pc105\"\nXKBLAYOUT=\"{}\"\nXKBVARIANT=\"\"\nXKBOPTIONS=\"\"\n",
                profile.keyboard
            ),
        },
        ConfigFile {
            path: "etc/timezone".into(),
            mode: "0644",
            content: format!("{}\n", profile.timezone),
        },
        ConfigFile {
            path: "etc/localtime (symlink)".into(),
            mode: "0777",
            content: format!("-> /usr/share/zoneinfo/{}\n", profile.timezone),
        },
        ConfigFile {
            path: "etc/fstab".into(),
            mode: "0644",
            content: fstab(&parts, state.root_fs),
        },
    ];
    files.extend(user_files(state));
    files.push(ConfigFile {
        path: "etc/default/grub".into(),
        mode: "0644",
        content: grub_def.unwrap_or_default(),
    });
    files.push(ConfigFile {
        path: "boot/grub/grub.cfg".into(),
        mode: "0644",
        content: grub.unwrap_or_default(),
    });
    if bootloader == BootloaderKind::GrubUefi {
        if let Ok(sd) = systemd_boot_files(state, &parts) {
            // Alternative entry set, clearly labelled; only one
            // bootloader is ever installed by a real helper.
            for mut f in sd {
                f.content = format!(
                    "# Alternative (not installed alongside GRUB)\n{}",
                    f.content
                );
                files.push(f);
            }
        }
    }
    Ok(ConfigBundle {
        files,
        efibootmgr_argv: efibootmgr_argv(state, &parts),
        partitions: parts,
        bootloader,
        report,
    })
}

impl ConfigBundle {
    /// Human-readable dry-run manifest: every file that would
    /// be written, with its full generated content.
    pub fn render_manifest(&self) -> String {
        let mut out =
            String::from("DRY RUN config bundle: generated plan text only, nothing written.\n");
        out.push_str(&format!("Bootloader: {}\n", self.bootloader.label()));
        out.push_str("Partitions:\n");
        for p in &self.partitions {
            out.push_str(&format!(
                "  {} {} {} MiB {} role={} format={} start={}\n",
                p.device_node,
                p.mount,
                p.size_mib,
                p.fs,
                p.role,
                p.format,
                p.start_mib
                    .map(|s| format!("{s} MiB"))
                    .unwrap_or_else(|| "existing".into())
            ));
        }
        if let Some(argv) = &self.efibootmgr_argv {
            out.push_str(&format!(
                "EFI boot entry (argv, not executed): {}\n",
                argv.join(" ")
            ));
        }
        for issue in &self.report.issues {
            out.push_str(&format!(
                "{} [{}] {}\n",
                match issue.severity {
                    Severity::Error => "ERROR",
                    Severity::Warning => "warning",
                },
                issue.code,
                issue.message
            ));
        }
        for f in &self.files {
            out.push_str(&format!("\n--- {} ({}) ---\n{}", f.path, f.mode, f.content));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PartitionMode;

    fn ready() -> InstallerState {
        let mut s = InstallerState::demo();
        s.erase_acknowledged = true;
        s
    }

    #[test]
    fn partition_node_naming() {
        assert_eq!(partition_node("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
        assert_eq!(partition_node("/dev/mmcblk0", 1), "/dev/mmcblk0p1");
        assert_eq!(partition_node("/dev/sda", 3), "/dev/sda3");
        assert_eq!(partition_node("/dev/vda", 1), "/dev/vda1");
    }

    #[test]
    fn erase_geometry_is_aligned_and_ordered() {
        let s = ready();
        let parts = detailed_partitions(&s);
        assert_eq!(parts[0].mount, "/boot/efi");
        assert_eq!(parts[0].start_mib, Some(1));
        assert_eq!(parts[0].size_mib, 1024);
        assert_eq!(parts[1].start_mib, Some(1025));
        let report = validate_partition_plan(&s, &parts);
        assert!(report.is_ok(), "{:?}", report.issues);
        // Last partition absorbed the GPT reserves: ends 1 MiB
        // before the disk end, no warnings needed.
        let last = parts.last().unwrap();
        assert_eq!(
            last.end_mib(),
            Some(512 * MIB_PER_GIB - GPT_TAIL_RESERVE_MIB)
        );
    }

    #[test]
    fn overlap_and_duplicate_mount_are_errors() {
        let s = ready();
        let mut parts = detailed_partitions(&s);
        parts[1].start_mib = Some(512); // inside the ESP
        let report = validate_partition_plan(&s, &parts);
        assert!(report.errors().iter().any(|i| i.code == "overlap"));
        let mut parts = detailed_partitions(&s);
        parts[1].mount = "/boot/efi".into();
        let report = validate_partition_plan(&s, &parts);
        assert!(report
            .errors()
            .iter()
            .any(|i| i.code == "duplicate-mount" || i.code == "no-root"));
    }

    #[test]
    fn alongside_esp_reformat_and_small_esp_are_errors() {
        let mut s = ready();
        s.mode = PartitionMode::Alongside;
        let mut parts = detailed_partitions(&s);
        assert!(!parts[0].format, "alongside ESP is reused");
        parts[0].format = true;
        let report = validate_partition_plan(&s, &parts);
        assert!(report
            .errors()
            .iter()
            .any(|i| i.code == "esp-reformat-alongside"));
        parts[0].format = false;
        parts[0].size_mib = 128;
        let report = validate_partition_plan(&s, &parts);
        assert!(report.errors().iter().any(|i| i.code == "esp-too-small"));
    }

    #[test]
    fn locale_timezone_keyboard_validation() {
        assert!(valid_locale("en_US.UTF-8"));
        assert!(valid_locale("hi_IN.UTF-8"));
        assert!(!valid_locale("en_US"));
        assert!(!valid_locale("EN_us.UTF-8"));
        assert!(!valid_locale("en_US.UTF-8; rm -rf /"));
        assert!(valid_timezone("America/New_York"));
        assert!(valid_timezone("Asia/Kolkata"));
        assert!(!valid_timezone("../etc/passwd"));
        assert!(!valid_timezone("/etc/localtime"));
        assert!(!valid_timezone("UTC"));
        assert!(valid_keyboard_code("us"));
        assert!(!valid_keyboard_code("us;id"));
        let mut s = ready();
        s.language = 6; // Hindi hi_IN
        s.timezone = 0; // New York
        let report = LocaleProfile::from_state(&s).validate();
        assert!(report.is_ok());
        assert!(report
            .warnings()
            .iter()
            .any(|i| i.code == "locale-zone-mismatch"));
    }

    #[test]
    fn bootloader_generation_and_revalidation() {
        let s = ready();
        let parts = detailed_partitions(&s);
        let cfg = grub_cfg(&s, &parts).unwrap();
        assert!(cfg.contains("menuentry \"Crabby Linux\""));
        assert!(cfg.contains("root=UUID="));
        assert!(validate_bootloader_text(BootloaderKind::GrubUefi, &cfg).is_ok());
        let broken = cfg.replace("initrd /initrd.img", "");
        assert!(!validate_bootloader_text(BootloaderKind::GrubUefi, &broken).is_ok());
        let argv = efibootmgr_argv(&s, &parts).unwrap();
        assert_eq!(argv[0], "efibootmgr");
        assert!(argv.iter().any(|a| a == "Crabby Linux"));
        // BIOS: no EFI entry, GRUB to MBR.
        let mut bios = ready();
        bios.requirements.uefi = false;
        assert_eq!(BootloaderKind::for_state(&bios), BootloaderKind::GrubBios);
        assert!(efibootmgr_argv(&bios, &parts).is_none());
        // LUKS adds cryptdevice, never a passphrase.
        let mut luks = ready();
        luks.encrypt_root = true;
        let cmdline = kernel_cmdline(&luks, &detailed_partitions(&luks)).unwrap();
        assert!(cmdline.contains("cryptdevice=UUID="));
        assert!(!cmdline.contains("correct-horse"));
    }

    #[test]
    fn bundle_contains_all_config_and_no_password() {
        let s = ready();
        let bundle = build_config_bundle(&s).unwrap();
        let paths: Vec<&str> = bundle.files.iter().map(|f| f.path.as_str()).collect();
        for expected in [
            "etc/locale.conf",
            "etc/vconsole.conf",
            "etc/timezone",
            "etc/fstab",
            "etc/hostname",
            "boot/grub/grub.cfg",
            "etc/default/grub",
        ] {
            assert!(paths.contains(&expected), "missing {expected}: {paths:?}");
        }
        let manifest = bundle.render_manifest();
        assert!(manifest.contains("DRY RUN"));
        assert!(!manifest.contains("correct-horse"), "password leaked");
        assert!(manifest.contains("LANG=en_US.UTF-8"));
        assert!(manifest.contains("America/New_York"));
        // Shadow is locked placeholder, sudoers present for admin.
        assert!(manifest.contains(":!:"));
        assert!(paths.iter().any(|p| p.starts_with("etc/sudoers.d/")));
        // Non-admin + autologin variants.
        let mut s2 = ready();
        s2.user.admin = false;
        s2.user.autologin = true;
        let b2 = build_config_bundle(&s2).unwrap();
        assert!(!b2
            .files
            .iter()
            .any(|f| f.path.starts_with("etc/sudoers.d/")));
        assert!(b2.files.iter().any(|f| f.path.contains("autologin")));
    }

    #[test]
    fn bundle_refuses_boot_medium_and_bad_user() {
        let mut s = ready();
        s.disk = 2; // live USB
        assert!(build_config_bundle(&s).is_err());
        let mut s = ready();
        s.user.username = "root".into();
        let report = build_config_bundle(&s).unwrap_err();
        assert!(report.errors().iter().any(|i| i.code == "user"));
    }

    #[test]
    fn uuid_and_gecos_safety() {
        assert!(valid_uuid("00000000-0000-4000-8000-000000000001"));
        assert!(!valid_uuid("not-a-uuid"));
        assert!(!valid_uuid("00000000-0000-4000-8000-00000000001g"));
        assert_eq!(sanitize_gecos("Doe, Jane: x\nroot"), "Doe Jane xroot");
    }
}

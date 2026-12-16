//! Live persistence "enable" design, as testable code.
//!
//! Implements `packaging/distro/PERSISTENCE.md`: Debian live-boot
//! persistence, opt-in only, home-only union, LUKS by default
//! because the live session autologins. This module only *plans*
//! and *validates*; it never opens, formats or writes a device.
//! The destructive setup step is refused in the prototype
//! ([`PersistencePlan::execute_real`]) until the QEMU two-boot and
//! real-USB gates in PERSISTENCE.md pass.

/// Encryption for the persistence partition. LUKS is the default:
/// with autologin, an unencrypted stick hands the saved home to
/// anyone holding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encryption {
    #[default]
    Luks,
    None,
}

impl Encryption {
    pub fn boot_value(self) -> &'static str {
        match self {
            Encryption::Luks => "luks",
            Encryption::None => "none",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Encryption::Luks => "LUKS encrypted (passphrase at boot)",
            Encryption::None => "Unencrypted (anyone with the stick can read your files)",
        }
    }
}

/// Below this the setup flow refuses; below the recommended size
/// it warns (PERSISTENCE.md: warn below 4 GiB, recommend 8 GiB).
pub const MIN_SIZE_GIB: u32 = 2;
pub const WARN_BELOW_GIB: u32 = 4;
pub const RECOMMENDED_GIB: u32 = 8;
/// The only path the default design persists.
pub const PERSISTED_HOME: &str = "/home/crabby";
pub const TEMPLATE_CONF: &str = "/home/crabby union\n";

/// A proposed persistence setup. `confirmed_device` is what the
/// user typed back; it must equal `device` exactly (no `--yes`).
#[derive(Debug, Clone, PartialEq)]
pub struct PersistencePlan {
    pub device: String,
    pub size_gib: u32,
    pub encryption: Encryption,
    pub confirmed_device: Option<String>,
}

impl Default for PersistencePlan {
    fn default() -> Self {
        Self {
            device: "/dev/sdb".into(),
            size_gib: RECOMMENDED_GIB,
            encryption: Encryption::default(),
            confirmed_device: None,
        }
    }
}

/// Facts about the target the caller probed (lsblk in a real
/// tool; fixtures in tests). Kept as inputs so this module stays
/// pure and never touches hardware.
#[derive(Debug, Clone, Copy, Default)]
pub struct TargetFacts {
    /// Target is the medium the live system booted from.
    pub is_boot_medium: bool,
    /// Target already holds a filesystem with data.
    pub has_existing_data: bool,
    /// Free/available space on the target, GiB.
    pub available_gib: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl PlanReport {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

impl PersistencePlan {
    /// Validate against the PERSISTENCE.md gates. Errors block;
    /// warnings must be shown but do not block.
    pub fn validate(&self, facts: TargetFacts) -> PlanReport {
        let mut r = PlanReport::default();
        if !self.device.starts_with("/dev/") || self.device.len() <= 5 {
            r.errors
                .push(format!("device {:?} is not a /dev node", self.device));
        }
        if facts.is_boot_medium {
            r.errors.push(
                "refusing: target is the boot medium; its ISO partition is never touched".into(),
            );
        }
        if self.size_gib < MIN_SIZE_GIB {
            r.errors.push(format!(
                "persistence partition {} GiB is below the {} GiB minimum",
                self.size_gib, MIN_SIZE_GIB
            ));
        } else if self.size_gib < WARN_BELOW_GIB {
            r.warnings.push(format!(
                "{} GiB is small for a persistent home ({} GiB recommended)",
                self.size_gib, RECOMMENDED_GIB
            ));
        }
        if facts.available_gib > 0 && self.size_gib > facts.available_gib {
            r.errors.push(format!(
                "requested {} GiB but only {} GiB is available on {}",
                self.size_gib, facts.available_gib, self.device
            ));
        }
        if facts.has_existing_data {
            r.warnings.push(format!(
                "this erases existing data on {} (typed confirmation required)",
                self.device
            ));
        }
        match &self.confirmed_device {
            None => r.errors.push(format!(
                "type the device name ({}) to confirm; there is no --yes",
                self.device
            )),
            Some(c) if c != &self.device => r.errors.push(format!(
                "confirmation {c:?} does not match device {:?}",
                self.device
            )),
            Some(_) => {}
        }
        if self.encryption == Encryption::None {
            r.warnings.push(
                "unencrypted persistence + autologin: anyone with this stick can read the saved home"
                    .into(),
            );
        }
        r
    }

    /// The exact `persistence.conf` the setup would write.
    pub fn persistence_conf(&self) -> &'static str {
        TEMPLATE_CONF
    }

    /// Kernel parameters for the opt-in persistent boot entry.
    pub fn boot_params(&self) -> String {
        format!(
            "boot=live components hostname=crabby username=crabby persistence persistence-encryption={}",
            self.encryption.boot_value()
        )
    }

    /// Ordered, gated setup steps (what a future privileged tool
    /// would run, in order, verifying before reporting success).
    pub fn setup_steps(&self) -> Vec<String> {
        let mut steps = vec![
            format!(
                "probe {} (model/size/serial) and show the erase summary",
                self.device
            ),
            "require the typed device confirmation to match exactly".into(),
        ];
        match self.encryption {
            Encryption::Luks => steps.push(format!(
                "create a {} GiB partition on {}, LUKS-format it (passphrase asked twice, never stored)",
                self.size_gib, self.device
            )),
            Encryption::None => steps.push(format!(
                "create a {} GiB partition on {} (unencrypted, explicit choice)",
                self.size_gib, self.device
            )),
        }
        steps.push("mkfs.ext4 with label 'persistence'".into());
        steps.push(format!(
            "write persistence.conf ({:?}) and re-read label + conf to verify",
            TEMPLATE_CONF.trim()
        ));
        steps.push(
            "add the opt-in 'Crabby Linux (persistent)' boot entry; default entry unchanged".into(),
        );
        steps.push(
            "reboot test: marker written to /home/crabby survives a second persistent boot".into(),
        );
        steps
    }

    /// The prototype never executes the destructive step.
    pub fn execute_real(&self) -> Result<(), String> {
        Err("prototype: persistence setup is dry-run only until the QEMU two-boot and real-USB gates in packaging/distro/PERSISTENCE.md pass".into())
    }
}

/// Default live boot parameters: never persistent, never smoke.
pub fn default_boot_params() -> &'static str {
    "boot=live components hostname=crabby username=crabby"
}

/// Validate a proposed `persistence.conf` (Rust twin of
/// `packaging/distro/check-persistence.py`; same rules, same
/// rejections: full-root overlay, bind mounts, outside-home).
pub fn check_conf(text: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut entries: Vec<(&str, &str)> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let lineno = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 2 {
            problems.push(format!(
                "line {lineno}: expected '<path> <option>', got {raw:?}"
            ));
            continue;
        }
        let (path, option) = (parts[0], parts[1]);
        entries.push((path, option));
        if option != "union" {
            problems.push(format!(
                "line {lineno}: option {option:?} not allowed (bind mounts are out of scope; union only)"
            ));
        }
        if path == "/" {
            problems.push(format!(
                "line {lineno}: full-root overlay '/ union' is not the default design (see PERSISTENCE.md)"
            ));
        } else if path != PERSISTED_HOME {
            problems.push(format!(
                "line {lineno}: path {path:?} outside the live user's home is not allowed by default"
            ));
        }
        if path.split('/').any(|seg| seg == "..") {
            problems.push(format!("line {lineno}: path {path:?} contains '..'"));
        }
    }
    if entries.is_empty() {
        problems.push("no persistence entries (empty conf persists nothing)".into());
    }
    let mut paths: Vec<&str> = entries.iter().map(|(p, _)| *p).collect();
    paths.sort_unstable();
    paths.dedup();
    if paths.len() != entries.len() {
        problems.push("duplicate persistence paths".into());
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_facts() -> TargetFacts {
        TargetFacts {
            is_boot_medium: false,
            has_existing_data: false,
            available_gib: 32,
        }
    }

    #[test]
    fn defaults_are_luks_home_only_opt_in() {
        let plan = PersistencePlan::default();
        assert_eq!(plan.encryption, Encryption::Luks);
        assert_eq!(plan.persistence_conf(), "/home/crabby union\n");
        assert!(plan.boot_params().contains("persistence-encryption=luks"));
        assert!(!default_boot_params().contains("persistence"));
        assert!(!default_boot_params().contains("crabby.smoke"));
    }

    #[test]
    fn template_conf_passes_and_bad_confs_fail() {
        assert!(check_conf(TEMPLATE_CONF).is_empty());
        assert!(!check_conf("/ union\n").is_empty());
        assert!(!check_conf("/home/crabby bind\n").is_empty());
        assert!(!check_conf("/etc union\n").is_empty());
        assert!(!check_conf("").is_empty());
        assert!(!check_conf("/home/crabby union\n/home/crabby union\n").is_empty());
        assert!(!check_conf("garbage line here\n").is_empty());
        assert!(check_conf("# comment\n\n/home/crabby union\n").is_empty());
    }

    #[test]
    fn typed_confirmation_is_mandatory_and_exact() {
        let mut plan = PersistencePlan::default();
        assert!(
            !plan.validate(ok_facts()).is_ok(),
            "no confirmation must block"
        );
        plan.confirmed_device = Some("/dev/sdc".into());
        assert!(!plan.validate(ok_facts()).is_ok(), "mismatch must block");
        plan.confirmed_device = Some("/dev/sdb".into());
        assert!(plan.validate(ok_facts()).is_ok());
    }

    #[test]
    fn boot_medium_and_tiny_and_oversize_are_refused() {
        let mut plan = PersistencePlan {
            confirmed_device: Some("/dev/sdb".into()),
            ..Default::default()
        };
        let boot = TargetFacts {
            is_boot_medium: true,
            ..ok_facts()
        };
        assert!(!plan.validate(boot).is_ok());
        plan.size_gib = 1;
        assert!(!plan.validate(ok_facts()).is_ok());
        plan.size_gib = 64;
        assert!(!plan.validate(ok_facts()).is_ok(), "bigger than device");
        plan.size_gib = 3;
        let report = plan.validate(ok_facts());
        assert!(
            report.is_ok() && !report.warnings.is_empty(),
            "3 GiB warns only"
        );
    }

    #[test]
    fn unencrypted_warns_about_autologin() {
        let plan = PersistencePlan {
            encryption: Encryption::None,
            confirmed_device: Some("/dev/sdb".into()),
            ..Default::default()
        };
        let report = plan.validate(ok_facts());
        assert!(report.is_ok());
        assert!(report.warnings.iter().any(|w| w.contains("autologin")));
        assert!(plan.boot_params().contains("persistence-encryption=none"));
    }

    #[test]
    fn prototype_never_executes() {
        assert!(PersistencePlan::default().execute_real().is_err());
        let steps = PersistencePlan::default().setup_steps();
        assert!(steps.iter().any(|s| s.contains("persistence.conf")));
        assert!(steps.iter().any(|s| s.contains("opt-in")));
    }
}

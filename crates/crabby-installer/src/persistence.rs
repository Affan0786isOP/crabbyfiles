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
/// Hard cap on `persistence.conf` bytes considered. A real conf is
/// one short line; anything beyond this is oversized, never parsed.
pub const MAX_CONF_BYTES: usize = 4096;
pub const FULL_UNION_CONF: &str = "/ union\n";

/// What the overlay covers. Home-only is the default design;
/// full-union persists system state too and rots across ISO
/// updates (PERSISTENCE.md), so it is an explicit, separately
/// acknowledged choice — never a silent toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    HomeOnly,
    FullUnion,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::HomeOnly => "home-only (/home/crabby union)",
            Scope::FullUnion => {
                "FULL union (/ union) — system state persists and can rot across ISO updates"
            }
        }
    }
    pub fn conf(self) -> &'static str {
        match self {
            Scope::HomeOnly => TEMPLATE_CONF,
            Scope::FullUnion => FULL_UNION_CONF,
        }
    }
    /// The single path this scope may persist.
    pub fn allowed_path(self) -> &'static str {
        match self {
            Scope::HomeOnly => PERSISTED_HOME,
            Scope::FullUnion => "/",
        }
    }
}

/// A proposed persistence setup. `confirmed_device` is what the
/// user typed back; it must equal `device` exactly (no `--yes`).
#[derive(Debug, Clone, PartialEq)]
pub struct PersistencePlan {
    pub device: String,
    pub size_gib: u32,
    pub encryption: Encryption,
    pub confirmed_device: Option<String>,
    pub scope: Scope,
    /// Separate explicit acknowledgement for full-union;
    /// required in addition to the typed device confirmation.
    pub full_union_ack: bool,
}

impl Default for PersistencePlan {
    fn default() -> Self {
        Self {
            device: "/dev/sdb".into(),
            size_gib: RECOMMENDED_GIB,
            encryption: Encryption::default(),
            confirmed_device: None,
            scope: Scope::default(),
            full_union_ack: false,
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

/// Shared device-node shape (same rule as the helper's
/// `valid_disk_device`, restated locally so this module stays
/// pure): `^/dev/[A-Za-z0-9._-]+$` — one plain node directly
/// under `/dev`, no traversal (`/dev/../x`), no subdirectories
/// (`/dev/disk/by-id/...` is a symlink farm, not the node the
/// typed confirmation names), no whitespace/newlines/control
/// characters, no leading/trailing dot. Anything else is not a
/// device this plan may name, however it was spelled.
pub fn valid_persistence_device(device: &str) -> bool {
    let Some(base) = device.strip_prefix("/dev/") else {
        return false;
    };
    // Shape alone admits character devices that can never hold
    // a partition (/dev/null validated as a plan target before):
    // known non-disk nodes refuse however exact the typed
    // confirmation is. This is a denylist of last resort; the
    // probed-facts gates still decide real disks.
    const NON_DISK: &[&str] = &[
        "null",
        "zero",
        "full",
        "random",
        "urandom",
        "console",
        "ptmx",
        "mem",
        "kmem",
        "port",
        "kmsg",
        "fuse",
        "btrfs-control",
        "loop-control",
        "mapper",
        "pts",
        "shm",
        "mqueue",
        "hugepages",
    ];
    if NON_DISK.contains(&base)
        || base.starts_with("tty")
        || base.starts_with("watchdog")
        || base.starts_with("ram")
    {
        return false;
    }
    !base.is_empty()
        && device.len() <= 128
        && base != "."
        && base != ".."
        && !base.starts_with('.')
        && !base.ends_with('.')
        && base
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl PersistencePlan {
    /// Validate against the PERSISTENCE.md gates. Errors block;
    /// warnings must be shown but do not block.
    pub fn validate(&self, facts: TargetFacts) -> PlanReport {
        let mut r = PlanReport::default();
        if !valid_persistence_device(&self.device) {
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
        if facts.available_gib == 0 {
            // Unknown space (device not probed / not found)
            // must fail closed, not skip the size gate.
            r.errors.push(format!(
                "available space on {} is unknown; refusing to size persistence blind",
                self.device
            ));
        } else if self.size_gib > facts.available_gib {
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
        if self.scope == Scope::FullUnion {
            if !self.full_union_ack {
                r.errors.push(
                    "full-union persistence needs its own explicit acknowledgement                      (system state persists; overlay can rot across ISO updates)"
                        .into(),
                );
            } else {
                r.warnings.push(
                    "full-union overlay is pinned to this ISO build; replacing the ISO                      needs a version check before reuse (not implemented)"
                        .into(),
                );
            }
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
        self.scope.conf()
    }

    /// LUKS dry-run steps, mirroring
    /// `qemu-persistence-test.sh --luks-dry-run`: the plan is
    /// printed, cryptsetup is never run, and the passphrase
    /// exists only on the guest/boot console — never in argv,
    /// env, kernel cmdline, this plan, or any log. Empty for
    /// the unencrypted choice.
    pub fn luks_dry_run_steps(&self) -> Vec<String> {
        if self.encryption != Encryption::Luks {
            return Vec::new();
        }
        vec![
            "dry-run only: cryptsetup is NOT run and nothing is encrypted".into(),
            format!(
                "would LUKS-format the {} GiB partition on {} (label inside: 'persistence')",
                self.size_gib, self.device
            ),
            "passphrase asked twice on the console at setup and once at each              persistent boot; never argv/env/cmdline/stored"
                .into(),
            "wrong passphrase at boot must fall back to a non-persistent session              with a clear message, never a half-mounted home"
                .into(),
        ]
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
            self.persistence_conf().trim()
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

/// Read a user-supplied `persistence.conf` for [`check_conf`]
/// without loading it whole: at most `MAX_CONF_BYTES + 1` bytes
/// are read (the extra byte proves oversize, which `check_conf`
/// then reports exactly as before), and a non-regular file (fifo,
/// device) is refused instead of blocking the checker. A symlink
/// is refused (matching check-persistence.py): the conf checked
/// must be the file spelled, not wherever a link points today.
/// Non-UTF-8
/// content within the cap is an error, as `read_to_string` was.
pub fn read_conf_file(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    // Stat before opening: opening a fifo for reading blocks until
    // a writer appears, so the regular-file check must come first.
    // O_NONBLOCK then closes the stat-then-open swap window (it is
    // harmless on a regular file); the fstat re-check refuses a
    // non-regular file swapped in after the stat.
    let link_meta = std::fs::symlink_metadata(path)?;
    if link_meta.file_type().is_symlink() || !link_meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW closes the stat-then-open swap to a symlink.
        #[cfg(target_os = "linux")]
        const FLAGS: i32 = 0o4000 | 0o400000; // O_NONBLOCK | O_NOFOLLOW
        #[cfg(target_os = "macos")]
        const FLAGS: i32 = 0x0004 | 0x0100;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        const FLAGS: i32 = 0x0004;
        opts.custom_flags(FLAGS);
    }
    let file = opts.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONF_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CONF_BYTES {
        // Oversized: hand check_conf a string it rejects as
        // oversized, without decoding (or loading) the rest.
        return Ok("x".repeat(MAX_CONF_BYTES + 1));
    }
    String::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Validate a proposed `persistence.conf` under the default
/// home-only design (Rust twin of `check-persistence.py`).
pub fn check_conf(text: &str) -> Vec<String> {
    check_conf_scoped(text, Scope::HomeOnly)
}

/// Scope-aware conf validation. Exactly one entry, exactly
/// the scope's path, union only: a full-union conf checked as
/// home-only fails, a home conf checked as full-union fails,
/// and mixed/multi-entry confs fail under both. Hostile
/// input (control chars, oversized lines, trailing slash,
/// case-variant option) is rejected, never normalized away.
pub fn check_conf_scoped(text: &str, scope: Scope) -> Vec<String> {
    let mut problems = Vec::new();
    if text.len() > MAX_CONF_BYTES {
        problems.push(format!("conf is oversized (>{MAX_CONF_BYTES} bytes)"));
        return problems;
    }
    // ASCII whitespace only, mirroring check-persistence.py:
    // live-boot splits on space/tab, so a NBSP/Unicode-space
    // separator Rust's split_whitespace accepted would be one
    // malformed field to the consumer (false-ready). Bidi,
    // zero-width and line-separator spoofing chars refuse too.
    if text.chars().any(|c| {
        (c.is_control() && c != '\n' && c != '\t' && c != '\r')
            || (c.is_whitespace() && !matches!(c, ' ' | '\t' | '\r' | '\n'))
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}')
            || ('\u{200b}'..='\u{200f}').contains(&c)
            || ('\u{202a}'..='\u{202e}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c)
    }) {
        problems.push("conf contains control or non-ASCII whitespace characters".into());
        return problems;
    }
    let mut entries: Vec<(&str, &str)> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let lineno = i + 1;
        if raw.len() > 256 {
            problems.push(format!("line {lineno}: oversized line"));
            continue;
        }
        let line = raw.trim_matches([' ', '\t', '\r']);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split([' ', '\t']).filter(|p| !p.is_empty()).collect();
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
        if path != scope.allowed_path() {
            problems.push(match (scope, path) {
                (Scope::HomeOnly, "/") => format!(
                    "line {lineno}: full-root overlay '/ union' is not the default design (see PERSISTENCE.md)"
                ),
                (Scope::HomeOnly, _) => format!(
                    "line {lineno}: path {path:?} outside the live user's home is not allowed by default"
                ),
                (Scope::FullUnion, _) => format!(
                    "line {lineno}: full-union conf must be exactly '/ union', got {path:?}"
                ),
            });
        }
        if path.split('/').any(|seg| seg == "..") {
            problems.push(format!("line {lineno}: path {path:?} contains '..'"));
        }
    }
    if entries.is_empty() {
        problems.push("no persistence entries (empty conf persists nothing)".into());
    }
    if entries.len() > 1 {
        problems.push("multiple persistence entries (exactly one scope entry allowed)".into());
    }
    let mut paths: Vec<&str> = entries.iter().map(|(p, _)| *p).collect();
    paths.sort_unstable();
    paths.dedup();
    if paths.len() != entries.len() {
        problems.push("duplicate persistence paths".into());
    }
    problems
}

/// Read-only persistence status from probed facts: kernel
/// cmdline, /proc/mounts text, and whether a filesystem
/// labelled `persistence` is visible. Pure; the CLI feeds it
/// /proc files. Never mounts, unlocks or writes anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistenceStatus {
    /// No persistence parameter, no overlay: the default
    /// "try it, nothing is kept" session.
    NotActive,
    /// A labelled partition exists but this boot did not opt
    /// in — correct opt-in behavior, worth surfacing.
    AvailableNotActive,
    /// Opted in and an overlay mount is present.
    Active { encryption: Encryption },
    /// Facts disagree (opted in but no overlay, recovery boot
    /// carrying persistence params, unknown encryption value):
    /// report, never guess.
    Inconsistent(String),
}

/// Status when the fact reads themselves may have failed:
/// unreadable cmdline/mounts is INCONSISTENT (unknown), never
/// the empty-facts "not active" a defaulted read produced.
pub fn status_from_reads(
    cmdline: std::io::Result<String>,
    mounts: std::io::Result<String>,
    label_present: bool,
) -> PersistenceStatus {
    match (cmdline, mounts) {
        (Ok(c), Ok(m)) => status_from_facts(&c, &m, label_present),
        _ => PersistenceStatus::Inconsistent(
            "could not read /proc/cmdline or /proc/mounts; persistence state unknown".into(),
        ),
    }
}

pub fn status_from_facts(cmdline: &str, mounts: &str, label_present: bool) -> PersistenceStatus {
    // Kernel cmdline/mounts are ASCII-space separated; Unicode
    // whitespace (NBSP) inside a token must not split it into a
    // persistence opt-in the kernel never saw.
    let tokens: Vec<&str> = cmdline.split_ascii_whitespace().collect();
    let opted_in = tokens.contains(&"persistence");
    let recovery = tokens.contains(&"crabby.recovery=1");
    // Ambiguous persistence spellings (persistence=1, a bare
    // persistence-encryption, persistence-read-only, ...) may
    // or may not engage live-boot; never report them as plain
    // inactive/active by ignoring the token.
    if let Some(tok) = tokens.iter().find(|t| {
        ((t.starts_with("persistence=") || t.starts_with("persistence-"))
            && !t.starts_with("persistence-encryption="))
            // NBSP/Unicode-space glued spellings are one token
            // to the kernel, never an opt-in plus parameter.
            || (t.contains("persistence")
                && t.chars().any(|c| c.is_whitespace() && !c.is_ascii_whitespace()))
    }) {
        return PersistenceStatus::Inconsistent(format!(
            "ambiguous persistence parameter {tok:?} (not guessed)"
        ));
    }
    let enc_tokens: Vec<&str> = tokens
        .iter()
        .filter_map(|t| t.strip_prefix("persistence-encryption="))
        .collect();
    if enc_tokens.len() > 1 {
        return PersistenceStatus::Inconsistent(
            "duplicate persistence-encryption= parameters (ambiguous, not guessed)".into(),
        );
    }
    let enc_token = enc_tokens.first().copied();
    // A plain live session already has an overlay root
    // (squashfs+tmpfs), so any-overlay is not evidence. Only
    // an overlay on the persisted home, or one whose options
    // reference the persistence mount (upperdir/lowerdir),
    // counts; its absence after opt-in is the inconsistency.
    let overlay_mounted = mounts.lines().any(|l| {
        let f: Vec<&str> = l.split_ascii_whitespace().collect();
        // A real /proc/mounts line has exactly six fields; a
        // truncated/hostile line is not evidence. The overlay
        // must be writable (ro persistence keeps nothing) and
        // either on the persisted home itself or backed by a
        // path with an exact `persistence` component — a mere
        // substring (upperdir=/run/notpersistence-evil) or an
        // unrelated /home/<other> overlay proves nothing.
        if f.len() != 6 || f[0] != "overlay" || f[2] != "overlay" {
            return false;
        }
        let opts: Vec<&str> = f[3].split(',').collect();
        if !opts.contains(&"rw") || opts.contains(&"ro") {
            return false;
        }
        if f[1] == PERSISTED_HOME {
            return true;
        }
        opts.iter().any(|o| {
            o.split_once('=').is_some_and(|(k, v)| {
                matches!(k, "upperdir" | "workdir" | "lowerdir")
                    && v.split('/').any(|seg| seg == "persistence")
            })
        })
    });
    if recovery && (opted_in || enc_token.is_some()) {
        return PersistenceStatus::Inconsistent(
            "recovery boot carries persistence parameters (recovery must not              mount the persistent home)"
                .into(),
        );
    }
    if !opted_in {
        return if label_present {
            PersistenceStatus::AvailableNotActive
        } else {
            PersistenceStatus::NotActive
        };
    }
    let encryption = match enc_token {
        Some("luks") => Encryption::Luks,
        Some("none") => Encryption::None,
        Some(other) => {
            return PersistenceStatus::Inconsistent(format!(
                "unknown persistence-encryption={other:?}"
            ))
        }
        None => {
            return PersistenceStatus::Inconsistent(
                "persistence parameter without persistence-encryption=                  (encryption state unknown, not guessed)"
                    .into(),
            )
        }
    };
    if !overlay_mounted {
        return PersistenceStatus::Inconsistent(
            "opted into persistence but no overlay mount is present              (partition missing, unlock failed, or conf rejected)"
                .into(),
        );
    }
    if !label_present {
        return PersistenceStatus::Inconsistent(
            "overlay present but no filesystem labelled 'persistence' is visible              (facts disagree, not guessed)"
                .into(),
        );
    }
    PersistenceStatus::Active { encryption }
}

impl PersistenceStatus {
    pub fn render(&self) -> String {
        match self {
            PersistenceStatus::NotActive => {
                "persistence: not active (default non-persistent session)".into()
            }
            PersistenceStatus::AvailableNotActive => {
                "persistence: labelled partition present but not opted in this boot                  (choose the persistent boot entry to use it)"
                    .into()
            }
            PersistenceStatus::Active { encryption } => {
                format!("persistence: ACTIVE, {}", encryption.label())
            }
            PersistenceStatus::Inconsistent(why) => {
                format!("persistence: INCONSISTENT — {why}")
            }
        }
    }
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
    fn full_union_needs_own_ack_and_scoped_conf() {
        let mut plan = PersistencePlan {
            confirmed_device: Some("/dev/sdb".into()),
            scope: Scope::FullUnion,
            ..Default::default()
        };
        assert_eq!(plan.persistence_conf(), "/ union\n");
        assert!(!plan.validate(ok_facts()).is_ok(), "no ack must block");
        plan.full_union_ack = true;
        let report = plan.validate(ok_facts());
        assert!(report.is_ok());
        assert!(report.warnings.iter().any(|w| w.contains("pinned")));
        // Scoped checker: each conf passes only its own scope.
        assert!(check_conf_scoped(FULL_UNION_CONF, Scope::FullUnion).is_empty());
        assert!(!check_conf_scoped(FULL_UNION_CONF, Scope::HomeOnly).is_empty());
        assert!(!check_conf_scoped(TEMPLATE_CONF, Scope::FullUnion).is_empty());
        assert!(
            !check_conf_scoped("/ union\n/home/crabby union\n", Scope::FullUnion).is_empty(),
            "mixed conf rejected"
        );
    }

    #[test]
    fn hostile_confs_rejected_not_normalized() {
        assert!(
            !check_conf("/home/crabby/ union\n").is_empty(),
            "trailing slash"
        );
        assert!(
            !check_conf("/home/crabby Union\n").is_empty(),
            "case variant"
        );
        assert!(!check_conf("/home/crabby union\u{0}\n").is_empty(), "NUL");
        assert!(!check_conf(&format!("/home/crabby union {}\n", "x".repeat(300))).is_empty());
        assert!(
            !check_conf(&"/home/crabby union\n".repeat(300)).is_empty(),
            "oversized"
        );
        assert!(
            check_conf("/home/crabby\tunion\r\n").is_empty(),
            "tab+CRLF ok"
        );
    }

    #[test]
    fn luks_dry_run_never_carries_passphrase() {
        let steps = PersistencePlan::default().luks_dry_run_steps();
        assert!(steps.iter().any(|s| s.contains("cryptsetup is NOT run")));
        assert!(steps.iter().any(|s| s.contains("never argv/env/cmdline")));
        assert!(!PersistencePlan::default()
            .boot_params()
            .contains("passphrase"));
        let plain = PersistencePlan {
            encryption: Encryption::None,
            ..Default::default()
        };
        assert!(plain.luks_dry_run_steps().is_empty());
    }

    #[test]
    fn status_probe_from_facts() {
        let overlay = "overlay /home/crabby overlay rw,relatime 0 0\n";
        assert_eq!(
            status_from_facts("boot=live components", "", false),
            PersistenceStatus::NotActive
        );
        assert_eq!(
            status_from_facts("boot=live components", "", true),
            PersistenceStatus::AvailableNotActive
        );
        assert_eq!(
            status_from_facts(
                "boot=live persistence persistence-encryption=luks",
                overlay,
                true
            ),
            PersistenceStatus::Active {
                encryption: Encryption::Luks
            }
        );
        // Opted in, no overlay: inconsistent, not "active".
        assert!(matches!(
            status_from_facts("persistence persistence-encryption=luks", "", true),
            PersistenceStatus::Inconsistent(_)
        ));
        // Recovery must never mount persistence.
        assert!(matches!(
            status_from_facts(
                "crabby.recovery=1 persistence persistence-encryption=none",
                overlay,
                true
            ),
            PersistenceStatus::Inconsistent(_)
        ));
        // Unknown/missing encryption value is not guessed.
        assert!(matches!(
            status_from_facts("persistence persistence-encryption=rot13", overlay, true),
            PersistenceStatus::Inconsistent(_)
        ));
        assert!(matches!(
            status_from_facts("persistence", overlay, true),
            PersistenceStatus::Inconsistent(_)
        ));
        // Hostile cmdline tokens don't opt in by substring.
        assert_eq!(
            status_from_facts("xpersistence persistence-encryption=luks", "", false),
            PersistenceStatus::NotActive
        );
        // A plain live overlay root is not persistence evidence.
        assert!(matches!(
            status_from_facts(
                "persistence persistence-encryption=none",
                "overlay / overlay rw,lowerdir=/run/live/rootfs/filesystem.squashfs,upperdir=/run/live/overlay/rw 0 0\n",
                true
            ),
            PersistenceStatus::Inconsistent(_)
        ));
        // Full-union overlay referencing the persistence mount is.
        assert_eq!(
            status_from_facts(
                "persistence persistence-encryption=none",
                "overlay / overlay rw,upperdir=/run/live/persistence/rw,workdir=/run/live/persistence/work 0 0\n",
                true
            ),
            PersistenceStatus::Active {
                encryption: Encryption::None
            }
        );
        // Duplicate encryption tokens are ambiguous, not first-wins.
        assert!(matches!(
            status_from_facts(
                "persistence persistence-encryption=none persistence-encryption=luks",
                overlay,
                true
            ),
            PersistenceStatus::Inconsistent(_)
        ));
    }

    #[test]
    fn device_shape_rejects_traversal_newlines_and_non_devices() {
        for good in ["/dev/sdb", "/dev/nvme0n1", "/dev/mmcblk0", "/dev/vda"] {
            assert!(valid_persistence_device(good), "{good}");
        }
        for bad in [
            "/dev/../etc/passwd",
            "/dev/..",
            "/dev/.",
            "/dev/",
            "/dev",
            "sdb",
            "/etc/sdb",
            "/dev/sdb\n",
            "/dev/sdb extra",
            "/dev/disk/by-id/usb-stick",
            "/dev/.hidden",
            "/dev/sdb.",
            "/dev/sdb/",
            "/dev/sd b",
            "/dev/sdb\0",
            "",
        ] {
            assert!(!valid_persistence_device(bad), "{bad:?}");
            // And the plan validator blocks on it even when the
            // typed confirmation matches the bad spelling.
            let plan = PersistencePlan {
                device: bad.into(),
                confirmed_device: Some(bad.into()),
                ..Default::default()
            };
            assert!(!plan.validate(ok_facts()).is_ok(), "{bad:?}");
        }
    }

    #[test]
    fn prototype_never_executes() {
        assert!(PersistencePlan::default().execute_real().is_err());
        let steps = PersistencePlan::default().setup_steps();
        assert!(steps.iter().any(|s| s.contains("persistence.conf")));
        assert!(steps.iter().any(|s| s.contains("opt-in")));
    }

    #[test]
    fn read_conf_file_is_bounded_and_regular_only() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-installer-conf-read-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("persistence.conf");
        std::fs::write(&good, TEMPLATE_CONF).unwrap();
        assert_eq!(read_conf_file(&good).unwrap(), TEMPLATE_CONF);
        // Oversized: bounded read, check_conf still reports oversize.
        let big = dir.join("big.conf");
        std::fs::write(&big, "x".repeat(MAX_CONF_BYTES * 4)).unwrap();
        let text = read_conf_file(&big).unwrap();
        assert_eq!(text.len(), MAX_CONF_BYTES + 1);
        assert!(check_conf(&text)[0].contains("oversized"));
        // Non-UTF-8 within the cap stays an error.
        let bad = dir.join("bad.conf");
        std::fs::write(&bad, [0xff, 0xfe]).unwrap();
        assert!(read_conf_file(&bad).is_err());
        // A directory is refused, never read.
        assert!(read_conf_file(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_available_space_fails_closed() {
        let plan = PersistencePlan {
            confirmed_device: Some("/dev/sdb".into()),
            ..Default::default()
        };
        let mut facts = ok_facts();
        facts.available_gib = 0;
        let report = plan.validate(facts);
        assert!(
            report.errors.iter().any(|e| e.contains("unknown")),
            "{report:?}"
        );
    }

    #[test]
    fn status_read_failure_is_inconsistent_not_inactive() {
        let err = || std::io::Error::new(std::io::ErrorKind::PermissionDenied, "no");
        assert!(matches!(
            status_from_reads(Err(err()), Ok(String::new()), false),
            PersistenceStatus::Inconsistent(_)
        ));
        assert!(matches!(
            status_from_reads(Ok(String::new()), Err(err()), true),
            PersistenceStatus::Inconsistent(_)
        ));
        assert_eq!(
            status_from_reads(Ok("boot=live".into()), Ok(String::new()), false),
            PersistenceStatus::NotActive
        );
    }

    #[test]
    fn unicode_whitespace_and_spoof_chars_are_not_separators() {
        // NBSP: split_whitespace accepted this; live-boot sees
        // one malformed field. Zero-width/bidi spoofing too.
        assert!(!check_conf("/home/crabby\u{a0}union\n").is_empty());
        assert!(!check_conf("/home/crabby\u{2003}union\n").is_empty());
        assert!(!check_conf("\u{feff}/home/crabby union\n").is_empty());
        assert!(!check_conf("/home/crabby union\u{202e}\n").is_empty());
        assert!(!check_conf("/home/crabby\r union\n").is_empty(), "lone CR");
        assert!(check_conf("  /home/crabby   union  \n").is_empty());
    }

    #[test]
    fn status_ambiguous_tokens_and_weak_overlay_evidence_refuse() {
        let overlay = "overlay /home/crabby overlay rw,relatime 0 0\n";
        // persistence=1 / persistence-read-only are not ignored.
        for cmd in [
            "persistence=1 persistence-encryption=luks",
            "persistence persistence-encryption=luks persistence-read-only",
            "crabby.recovery=1 persistence=1",
            // Recovery carrying only the encryption parameter.
            "crabby.recovery=1 persistence-encryption=luks",
            // NBSP does not split a cmdline token for the kernel.
            "persistence\u{a0}persistence-encryption=luks",
        ] {
            assert!(
                matches!(
                    status_from_facts(cmd, overlay, true),
                    PersistenceStatus::Inconsistent(_)
                ),
                "{cmd:?}"
            );
        }
        let cmd = "persistence persistence-encryption=luks";
        for mounts in [
            // Substring is not a persistence path component.
            "overlay / overlay rw,upperdir=/run/notpersistence-evil/rw 0 0\n",
            // Unrelated home overlay.
            "overlay /home/other overlay rw,relatime 0 0\n",
            // Read-only overlay keeps nothing.
            "overlay /home/crabby overlay ro,relatime 0 0\n",
            // Truncated mounts line is not evidence.
            "overlay /home/crabby overlay\n",
            // Non-overlay source name.
            "evil /home/crabby overlay rw,relatime 0 0\n",
        ] {
            assert!(
                matches!(
                    status_from_facts(cmd, mounts, true),
                    PersistenceStatus::Inconsistent(_)
                ),
                "{mounts:?}"
            );
        }
        // Overlay without a visible persistence label disagrees.
        assert!(matches!(
            status_from_facts(cmd, overlay, false),
            PersistenceStatus::Inconsistent(_)
        ));
    }

    #[test]
    fn non_disk_device_nodes_refuse() {
        for bad in [
            "/dev/null",
            "/dev/zero",
            "/dev/urandom",
            "/dev/tty1",
            "/dev/console",
            "/dev/mem",
            "/dev/watchdog0",
            "/dev/ram0",
        ] {
            assert!(!valid_persistence_device(bad), "{bad}");
            let plan = PersistencePlan {
                device: bad.into(),
                confirmed_device: Some(bad.into()),
                ..Default::default()
            };
            assert!(!plan.validate(ok_facts()).is_ok(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_conf_file_refuses_symlink() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-installer-conf-symlink-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.conf");
        std::fs::write(&real, TEMPLATE_CONF).unwrap();
        let link = dir.join("link.conf");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(read_conf_file(&link).is_err(), "symlinked conf refused");
        assert_eq!(read_conf_file(&real).unwrap(), TEMPLATE_CONF);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

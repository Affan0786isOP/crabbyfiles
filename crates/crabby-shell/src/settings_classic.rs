//! Crabby Settings: Classic Control Panel registry
//! (`settings.classic`).
//!
//! Self-contained pure model (std only, no dependencies) mapping
//! the classic Windows Control Panel applets people still look
//! for by name onto Crabby's modern settings pages. It is a
//! *registry and router*, not a reimplementation of any applet:
//! choosing an entry deep-links to the modern page (or an
//! external Crabby panel) that owns the setting today.
//!
//! Honesty rules:
//! - The classic launch hints (`control /name …`, `.cpl` files)
//!   are recorded as *data* so a migrant can recognise the applet
//!   they mean. Nothing in this module executes them, and Crabby
//!   has no Win32 Control Panel to execute them in — the
//!   capability table says so on every platform.
//! - Every applet is classified: `Mapped` (a modern page owns
//!   it), `Partial` (a page owns part of it; the note says what
//!   is missing), `ExternalPanel` (a sibling Crabby tool owns
//!   it), or `Unavailable` (no Crabby equivalent; the entry
//!   exists so search can say that honestly instead of returning
//!   nothing). Unavailable entries never deep-link anywhere.
//! - Sensitive applets (credential manager, disk encryption)
//!   are human-only for agents: an agent may *find* them in the
//!   registry but may not request opening them. Navigation is
//!   still audited, deny-by-default, like every settings page.
//!
//! The user's own classic-view preferences (view mode, pinned
//! and recent applets) persist as a small `key=value` text
//! format. Parsing is strict: unknown keys, duplicate keys, and
//! bad values are all reported, never silently dropped.

use std::collections::BTreeSet;
use std::fmt;

pub const PAGE_ID: &str = "classic";
pub const PAGE_LABEL: &str = "Classic Control Panel";

// ---------------------------------------------------------------------------
// Row classification (integrator lifts this into the registry)
// ---------------------------------------------------------------------------

/// How a row relates to the real system (SETTINGS_CONTROL_PANEL §8.1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowClass {
    LiveRead,
    Applied,
    AppliedIfBackend,
    /// Stored preference; no consumer yet. Copy must say "Stored".
    Stored,
    Locked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowMeta {
    pub id: &'static str,
    pub class: RowClass,
    pub agent_writable: bool,
    pub confirm_gated: bool,
}

pub const ROW_META: &[RowMeta] = &[
    RowMeta {
        id: "classic.applets",
        class: RowClass::LiveRead,
        agent_writable: false,
        confirm_gated: false,
    },
    RowMeta {
        id: "classic.view_mode",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "classic.pinned",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "classic.recent",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "classic.show_unavailable",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
];

pub const KEYWORDS: &[(&str, &[&str])] = &[
    (
        "classic.applets",
        &["control panel", "classic", "applets", "cpl"],
    ),
    (
        "classic.view_mode",
        &["category view", "large icons", "small icons", "view by"],
    ),
    (
        "classic.pinned",
        &["pinned applets", "favourites", "favorites"],
    ),
    ("classic.recent", &["recently used", "recent applets"]),
    (
        "classic.show_unavailable",
        &["show unavailable", "missing applets"],
    ),
];

// ---------------------------------------------------------------------------
// Registry types
// ---------------------------------------------------------------------------

/// Classic Control Panel categories (the Windows 7+ grouping
/// people remember from category view).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClassicCategory {
    SystemAndSecurity,
    NetworkAndInternet,
    HardwareAndSound,
    Programs,
    UserAccounts,
    AppearanceAndPersonalization,
    ClockAndRegion,
    EaseOfAccess,
}

impl ClassicCategory {
    pub const ALL: [ClassicCategory; 8] = [
        ClassicCategory::SystemAndSecurity,
        ClassicCategory::NetworkAndInternet,
        ClassicCategory::HardwareAndSound,
        ClassicCategory::Programs,
        ClassicCategory::UserAccounts,
        ClassicCategory::AppearanceAndPersonalization,
        ClassicCategory::ClockAndRegion,
        ClassicCategory::EaseOfAccess,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ClassicCategory::SystemAndSecurity => "System and Security",
            ClassicCategory::NetworkAndInternet => "Network and Internet",
            ClassicCategory::HardwareAndSound => "Hardware and Sound",
            ClassicCategory::Programs => "Programs",
            ClassicCategory::UserAccounts => "User Accounts",
            ClassicCategory::AppearanceAndPersonalization => "Appearance and Personalization",
            ClassicCategory::ClockAndRegion => "Clock and Region",
            ClassicCategory::EaseOfAccess => "Ease of Access",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            ClassicCategory::SystemAndSecurity => "system-and-security",
            ClassicCategory::NetworkAndInternet => "network-and-internet",
            ClassicCategory::HardwareAndSound => "hardware-and-sound",
            ClassicCategory::Programs => "programs",
            ClassicCategory::UserAccounts => "user-accounts",
            ClassicCategory::AppearanceAndPersonalization => "appearance-and-personalization",
            ClassicCategory::ClockAndRegion => "clock-and-region",
            ClassicCategory::EaseOfAccess => "ease-of-access",
        }
    }
}

/// How completely Crabby covers a classic applet today.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MappingStatus {
    /// A modern settings page owns this; deep-link there.
    Mapped,
    /// A modern page owns part of it; `note` says what is missing.
    Partial,
    /// A sibling Crabby panel/tool owns this, not a settings page.
    ExternalPanel,
    /// No Crabby equivalent. Listed so search can say so.
    Unavailable,
}

impl MappingStatus {
    pub fn label(self) -> &'static str {
        match self {
            MappingStatus::Mapped => "In Settings",
            MappingStatus::Partial => "Partly in Settings",
            MappingStatus::ExternalPanel => "Separate Crabby tool",
            MappingStatus::Unavailable => "Not in Crabby yet",
        }
    }
    /// Whether choosing this entry navigates anywhere.
    pub fn navigable(self) -> bool {
        !matches!(self, MappingStatus::Unavailable)
    }
}

/// Modern page ids a mapping may point at. Kept in step with the
/// `settings_*.rs` modules (Batch B) plus the pages in
/// `docs/SETTINGS_CONTROL_PANEL.md` §4; `validate_registry`
/// fails if an applet points anywhere else, so a typo'd page id
/// cannot ship as a dead deep link.
pub const KNOWN_MODERN_PAGES: &[&str] = &[
    "accessibility",
    "accounts",
    "apps",
    "classic",
    "devices",
    "display",
    "gaming",
    "input",
    "multitasking",
    "network",
    "notifications",
    "personalization",
    "power",
    "privacy-security",
    "search",
    "sound",
    "storage",
    "system-update",
    "time-language",
];

/// External Crabby panels a mapping may point at (sibling tools,
/// not settings pages).
pub const KNOWN_EXTERNAL_PANELS: &[&str] = &[
    "device-manager",
    "disk-management",
    "event-viewer",
    "file-explorer",
    "firewall",
    "recovery",
    "security-center",
    "services",
];

/// One classic applet and where it lives now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ClassicApplet {
    /// Stable kebab-case id, e.g. `power-options`.
    pub id: &'static str,
    /// The name people search for, e.g. "Power Options".
    pub name: &'static str,
    pub category: ClassicCategory,
    /// Classic launch hint as data only (`control /name …` or a
    /// `.cpl` file). Never executed by Crabby.
    pub classic_hint: &'static str,
    pub status: MappingStatus,
    /// Modern page id (`KNOWN_MODERN_PAGES`) or external panel id
    /// (`KNOWN_EXTERNAL_PANELS`); empty iff `Unavailable`.
    pub target: &'static str,
    /// Row to highlight on the target page, e.g. `power.plan`;
    /// empty when the whole page is the destination.
    pub target_row: &'static str,
    /// One honest sentence: what lives there, or what is missing.
    pub note: &'static str,
    pub keywords: &'static [&'static str],
    /// Agents may find it but may not request opening it.
    pub human_only: bool,
}

impl ClassicApplet {
    /// `crabby://settings/<page>#<row>`, or `crabby://panel/<id>`
    /// for external tools. `None` for unavailable applets: no
    /// fake destination.
    pub fn deep_link(&self) -> Option<String> {
        match self.status {
            MappingStatus::Unavailable => None,
            MappingStatus::ExternalPanel => Some(format!("crabby://panel/{}", self.target)),
            MappingStatus::Mapped | MappingStatus::Partial => {
                if self.target_row.is_empty() {
                    Some(format!("crabby://settings/{}", self.target))
                } else {
                    Some(format!(
                        "crabby://settings/{}#{}",
                        self.target, self.target_row
                    ))
                }
            }
        }
    }
    pub fn summary(&self) -> String {
        match self.deep_link() {
            Some(link) => format!("{} — {} ({link})", self.name, self.note),
            None => format!("{} — {}", self.name, self.note),
        }
    }
}

macro_rules! applet {
    ($id:expr, $name:expr, $cat:expr, $hint:expr, $status:expr, $target:expr,
     $row:expr, $note:expr, $kw:expr) => {
        ClassicApplet {
            id: $id,
            name: $name,
            category: $cat,
            classic_hint: $hint,
            status: $status,
            target: $target,
            target_row: $row,
            note: $note,
            keywords: $kw,
            human_only: false,
        }
    };
    ($id:expr, $name:expr, $cat:expr, $hint:expr, $status:expr, $target:expr,
     $row:expr, $note:expr, $kw:expr, human_only) => {
        ClassicApplet {
            id: $id,
            name: $name,
            category: $cat,
            classic_hint: $hint,
            status: $status,
            target: $target,
            target_row: $row,
            note: $note,
            keywords: $kw,
            human_only: true,
        }
    };
}

use ClassicCategory::*;
use MappingStatus::*;

/// The registry. Order is category view order; search re-ranks.
/// Notes must stay honest as pages gain backends: when a Partial
/// becomes Mapped, update the note in the same change.
pub const APPLETS: &[ClassicApplet] =
    &[
        // -- System and Security ----------------------------------------------
        applet!(
            "system",
            "System",
            SystemAndSecurity,
            "control /name Microsoft.System",
            Partial,
            "system-update",
            "",
            "Device and OS summary live with system info; renaming the device is not wired yet",
            &["about", "device name", "specs", "ram", "processor"]
        ),
        applet!(
            "security-and-maintenance",
            "Security and Maintenance",
            SystemAndSecurity,
            "control /name Microsoft.ActionCenter",
            ExternalPanel,
            "security-center",
            "",
            "Security posture lives in the Crabby Security Center",
            &["action center", "maintenance", "security status"]
        ),
        applet!(
            "windows-firewall",
            "Windows Defender Firewall",
            SystemAndSecurity,
            "control /name Microsoft.WindowsFirewall",
            ExternalPanel,
            "firewall",
            "",
            "Firewall rules live in the Crabby Firewall panel",
            &["firewall", "ports", "inbound", "outbound"]
        ),
        applet!(
            "power-options",
            "Power Options",
            SystemAndSecurity,
            "control /name Microsoft.PowerOptions",
            Mapped,
            "power",
            "power.plan",
            "Power plans, timeouts, and lid actions are on the Power & battery page",
            &["power plan", "sleep", "lid", "battery"]
        ),
        applet!(
            "backup-and-restore",
            "Backup and Restore",
            SystemAndSecurity,
            "control /name Microsoft.BackupAndRestore",
            Partial,
            "system-update",
            "",
            "Recovery options exist; scheduled backup is not built yet",
            &["backup", "restore", "system image"]
        ),
        applet!("bitlocker", "BitLocker Drive Encryption", SystemAndSecurity,
        "control /name Microsoft.BitLockerDriveEncryption", Partial, "privacy-security", "",
        "Disk encryption status is shown with privacy & security; managing keys is not wired yet",
        &["bitlocker", "encryption", "drive encryption"], human_only),
        applet!(
            "storage-spaces",
            "Storage Spaces",
            SystemAndSecurity,
            "control /name Microsoft.StorageSpaces",
            Partial,
            "storage",
            "",
            "Storage usage is on the Storage page; pooled volumes are not supported",
            &["storage spaces", "pool", "raid"]
        ),
        applet!(
            "administrative-tools",
            "Administrative Tools",
            SystemAndSecurity,
            "control /name Microsoft.AdministrativeTools",
            Partial,
            "system-update",
            "",
            "Admin tools are separate Crabby panels (Services, Event Viewer, Disk Management)",
            &["admin tools", "management", "tools"]
        ),
        applet!(
            "event-viewer",
            "Event Viewer",
            SystemAndSecurity,
            "eventvwr.msc",
            ExternalPanel,
            "event-viewer",
            "",
            "Logs live in the Crabby Event Viewer",
            &["event log", "logs", "errors"]
        ),
        applet!(
            "services",
            "Services",
            SystemAndSecurity,
            "services.msc",
            ExternalPanel,
            "services",
            "",
            "Service control lives in the Crabby Services panel",
            &["services", "daemon", "startup type"]
        ),
        applet!(
            "computer-management",
            "Computer Management",
            SystemAndSecurity,
            "compmgmt.msc",
            Partial,
            "system-update",
            "",
            "Split across Crabby panels: Device Manager, Disk Management, Services, Event Viewer",
            &["computer management", "mmc"]
        ),
        applet!(
            "credential-manager",
            "Credential Manager",
            SystemAndSecurity,
            "control /name Microsoft.CredentialManager",
            Partial,
            "privacy-security",
            "",
            "Saved credentials are listed with privacy & security; viewing secrets is human-only",
            &["credentials", "saved passwords", "vault"],
            human_only
        ),
        applet!(
            "recovery",
            "Recovery",
            SystemAndSecurity,
            "control /name Microsoft.Recovery",
            ExternalPanel,
            "recovery",
            "",
            "Reset and recovery options live in the Crabby Recovery panel",
            &["recovery", "reset", "restore point"]
        ),
        // -- Network and Internet ---------------------------------------------
        applet!(
            "network-and-sharing",
            "Network and Sharing Center",
            NetworkAndInternet,
            "control /name Microsoft.NetworkAndSharingCenter",
            Mapped,
            "network",
            "",
            "Interfaces, Wi-Fi, and connection details are on the Network page",
            &["network", "wifi", "ethernet", "adapter settings"]
        ),
        applet!(
            "internet-options",
            "Internet Options",
            NetworkAndInternet,
            "inetcpl.cpl",
            Partial,
            "network",
            "",
            "Proxy settings are on the Network page; browser-specific options live in the browser",
            &["internet options", "proxy", "browser settings"]
        ),
        applet!(
            "sync-center",
            "Sync Center",
            NetworkAndInternet,
            "control /name Microsoft.SyncCenter",
            Unavailable,
            "",
            "",
            "Offline-file sync partnerships have no Crabby equivalent yet",
            &["sync", "offline files"]
        ),
        // -- Hardware and Sound -----------------------------------------------
        applet!(
            "devices-and-printers",
            "Devices and Printers",
            HardwareAndSound,
            "control /name Microsoft.DevicesAndPrinters",
            Mapped,
            "devices",
            "",
            "Connected devices and printers are on the Bluetooth & devices page",
            &["printers", "devices", "bluetooth"]
        ),
        applet!(
            "device-manager",
            "Device Manager",
            HardwareAndSound,
            "devmgmt.msc",
            ExternalPanel,
            "device-manager",
            "",
            "Hardware tree and drivers live in the Crabby Device Manager",
            &["device manager", "drivers", "hardware"]
        ),
        applet!(
            "sound",
            "Sound",
            HardwareAndSound,
            "mmsys.cpl",
            Mapped,
            "sound",
            "sound.volume",
            "Output, input, volume, and per-app levels are on the Sound page",
            &[
                "sound",
                "volume",
                "speakers",
                "microphone",
                "playback",
                "recording"
            ]
        ),
        applet!(
            "display",
            "Display",
            HardwareAndSound,
            "control /name Microsoft.Display",
            Mapped,
            "display",
            "",
            "Resolution, scale, and night light are on the Display page",
            &["display", "resolution", "scale", "monitor"]
        ),
        applet!(
            "mouse",
            "Mouse",
            HardwareAndSound,
            "main.cpl",
            Mapped,
            "input",
            "",
            "Pointer speed, buttons, and scrolling are on the Input page",
            &["mouse", "pointer", "cursor speed", "scroll"]
        ),
        applet!(
            "keyboard",
            "Keyboard",
            HardwareAndSound,
            "control keyboard",
            Mapped,
            "input",
            "",
            "Repeat rate and layout are on the Input page",
            &["keyboard", "repeat rate", "layout"]
        ),
        applet!(
            "autoplay",
            "AutoPlay",
            HardwareAndSound,
            "control /name Microsoft.AutoPlay",
            Mapped,
            "devices",
            "",
            "Removable-media defaults are on the Bluetooth & devices page",
            &["autoplay", "usb", "removable media"]
        ),
        applet!(
            "color-management",
            "Color Management",
            HardwareAndSound,
            "colorcpl.exe",
            Partial,
            "display",
            "",
            "Colour space choice is on the Display page; ICC profile management is stored only",
            &["color management", "icc", "colour profile"]
        ),
        applet!(
            "game-controllers",
            "Game Controllers",
            HardwareAndSound,
            "joy.cpl",
            Partial,
            "gaming",
            "",
            "Controller settings are on the Gaming page; calibration is not built yet",
            &["game controller", "joystick", "gamepad"]
        ),
        applet!(
            "phone-and-modem",
            "Phone and Modem",
            HardwareAndSound,
            "telephon.cpl",
            Unavailable,
            "",
            "",
            "Dial-up modem settings have no Crabby equivalent",
            &["modem", "dial-up", "phone"]
        ),
        // -- Programs ----------------------------------------------------------
        applet!(
            "programs-and-features",
            "Programs and Features",
            Programs,
            "control /name Microsoft.ProgramsAndFeatures",
            Mapped,
            "apps",
            "",
            "Installed apps and uninstall are on the Apps page",
            &["uninstall", "installed programs", "remove program"]
        ),
        applet!(
            "default-programs",
            "Default Programs",
            Programs,
            "control /name Microsoft.DefaultPrograms",
            Mapped,
            "apps",
            "",
            "Default app choices are on the Apps page",
            &["default apps", "file associations", "open with"]
        ),
        applet!(
            "windows-features",
            "Turn Windows features on or off",
            Programs,
            "optionalfeatures.exe",
            Unavailable,
            "",
            "",
            "Optional OS features have no Crabby equivalent; Crabby components install as apps",
            &["windows features", "optional features"]
        ),
        // -- User Accounts -----------------------------------------------------
        applet!(
            "user-accounts",
            "User Accounts",
            UserAccounts,
            "control /name Microsoft.UserAccounts",
            Mapped,
            "accounts",
            "",
            "Accounts and sign-in options are on the Accounts page",
            &["users", "accounts", "password", "sign-in"]
        ),
        applet!(
            "mail",
            "Mail (Microsoft Outlook)",
            UserAccounts,
            "mlcfg32.cpl",
            Unavailable,
            "",
            "",
            "Outlook profiles have no Crabby equivalent; mail accounts live in the mail app",
            &["mail", "outlook", "email profile"]
        ),
        // -- Appearance and Personalization ------------------------------------
        applet!(
            "personalization",
            "Personalization",
            AppearanceAndPersonalization,
            "control /name Microsoft.Personalization",
            Mapped,
            "personalization",
            "personalization.theme",
            "Theme, accent, wallpaper, Start style, and taskbar are on the Personalization page",
            &["theme", "wallpaper", "accent", "background"]
        ),
        applet!(
            "fonts",
            "Fonts",
            AppearanceAndPersonalization,
            "control /name Microsoft.Fonts",
            Partial,
            "personalization",
            "personalization.font",
            "UI font choice is on the Personalization page; installing fonts is not wired yet",
            &["fonts", "typefaces"]
        ),
        applet!(
            "file-explorer-options",
            "File Explorer Options",
            AppearanceAndPersonalization,
            "control /name Microsoft.FolderOptions",
            ExternalPanel,
            "file-explorer",
            "",
            "Folder and view options live in CrabbyFiles settings",
            &["folder options", "explorer options", "show hidden files"]
        ),
        applet!(
            "taskbar-and-navigation",
            "Taskbar and Navigation",
            AppearanceAndPersonalization,
            "control /name Microsoft.TaskbarAndStartMenu",
            Mapped,
            "personalization",
            "personalization.taskbar",
            "Taskbar position, alignment, and Start style are on the Personalization page",
            &["taskbar", "start menu", "navigation"]
        ),
        applet!(
            "indexing-options",
            "Indexing Options",
            AppearanceAndPersonalization,
            "control /name Microsoft.IndexingOptions",
            Mapped,
            "search",
            "",
            "Search index locations are on the Search page",
            &["indexing", "search index"]
        ),
        // -- Clock and Region --------------------------------------------------
        applet!(
            "date-and-time",
            "Date and Time",
            ClockAndRegion,
            "timedate.cpl",
            Mapped,
            "time-language",
            "",
            "Clock, time zone, and sync are on the Time & language page",
            &["date", "time", "clock", "time zone"]
        ),
        applet!(
            "region",
            "Region",
            ClockAndRegion,
            "intl.cpl",
            Mapped,
            "time-language",
            "",
            "Region and formats are on the Time & language page",
            &["region", "locale", "formats", "currency"]
        ),
        applet!(
            "language",
            "Language",
            ClockAndRegion,
            "control /name Microsoft.Language",
            Mapped,
            "time-language",
            "",
            "Display and input languages are on the Time & language page",
            &["language", "input language", "keyboard language"]
        ),
        // -- Ease of Access ----------------------------------------------------
        applet!(
            "ease-of-access",
            "Ease of Access Center",
            EaseOfAccess,
            "control /name Microsoft.EaseOfAccessCenter",
            Mapped,
            "accessibility",
            "",
            "Text size, contrast, motion, and cursor options are on the Accessibility page",
            &["accessibility", "ease of access", "magnifier", "narrator"]
        ),
        applet!("speech-recognition", "Speech Recognition", EaseOfAccess,
        "control /name Microsoft.SpeechRecognition", Partial, "accessibility", "",
        "Speech options are noted on the Accessibility page; recognition itself is not built yet",
        &["speech", "voice control", "dictation"]),
    ];

// ---------------------------------------------------------------------------
// Registry queries
// ---------------------------------------------------------------------------

pub fn applet_by_id(id: &str) -> Option<&'static ClassicApplet> {
    APPLETS.iter().find(|a| a.id == id)
}

/// Resolve free text to an applet: exact id, exact name, or a
/// classic hint (`mmsys.cpl`, `control /name Microsoft.PowerOptions`)
/// all work, because people paste what they remember.
pub fn resolve(text: &str) -> Option<&'static ClassicApplet> {
    let needle = text.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return None;
    }
    APPLETS.iter().find(|a| {
        a.id == needle
            || a.name.to_ascii_lowercase() == needle
            || a.classic_hint.to_ascii_lowercase() == needle
    })
}

pub fn applets_in_category(category: ClassicCategory) -> Vec<&'static ClassicApplet> {
    APPLETS.iter().filter(|a| a.category == category).collect()
}

pub fn applets_for_target(target: &str) -> Vec<&'static ClassicApplet> {
    APPLETS.iter().filter(|a| a.target == target).collect()
}

/// Ranked search over names, ids, categories, hints, and
/// keywords. Exact name beats prefix beats keyword beats
/// substring; ties keep registry order. An empty query returns
/// the whole registry (the "all applets" view).
pub fn search_applets(query: &str) -> Vec<&'static ClassicApplet> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return APPLETS.iter().collect();
    }
    let mut scored: Vec<(u8, usize, &ClassicApplet)> = APPLETS
        .iter()
        .enumerate()
        .filter_map(|(index, applet)| {
            let name = applet.name.to_ascii_lowercase();
            let score = if name == needle || applet.id == needle {
                0
            } else if name.starts_with(&needle) || applet.id.starts_with(&needle) {
                1
            } else if applet.keywords.iter().any(|k| *k == needle) {
                2
            } else if name.contains(&needle)
                || applet.id.contains(&needle)
                || applet.keywords.iter().any(|k| k.contains(&needle))
                || applet
                    .category
                    .label()
                    .to_ascii_lowercase()
                    .contains(&needle)
                || applet.classic_hint.to_ascii_lowercase().contains(&needle)
            {
                3
            } else {
                return None;
            };
            Some((score, index, applet))
        })
        .collect();
    scored.sort_by_key(|(score, index, _)| (*score, *index));
    scored.into_iter().map(|(_, _, applet)| applet).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Coverage {
    pub total: usize,
    pub mapped: usize,
    pub partial: usize,
    pub external: usize,
    pub unavailable: usize,
}

impl Coverage {
    /// Share of applets that navigate somewhere, percent.
    pub fn navigable_pct(&self) -> u8 {
        if self.total == 0 {
            return 0;
        }
        (((self.total - self.unavailable) * 100) / self.total) as u8
    }
    pub fn summary(&self) -> String {
        format!(
            "{} classic applets: {} in Settings, {} partly, {} separate tools, {} not in Crabby yet",
            self.total, self.mapped, self.partial, self.external, self.unavailable
        )
    }
}

pub fn coverage() -> Coverage {
    let mut cov = Coverage {
        total: APPLETS.len(),
        ..Coverage::default()
    };
    for applet in APPLETS {
        match applet.status {
            MappingStatus::Mapped => cov.mapped += 1,
            MappingStatus::Partial => cov.partial += 1,
            MappingStatus::ExternalPanel => cov.external += 1,
            MappingStatus::Unavailable => cov.unavailable += 1,
        }
    }
    cov
}

/// Registry invariants, checked in tests and available to the
/// integrator as a CI gate: unique ids, known targets, row ids
/// belonging to their page, honest notes and keywords present,
/// unavailable applets pointing nowhere.
pub fn validate_registry() -> Vec<String> {
    let mut errors = Vec::new();
    let mut ids = BTreeSet::new();
    for applet in APPLETS {
        if !ids.insert(applet.id) {
            errors.push(format!("duplicate applet id {}", applet.id));
        }
        if applet.name.is_empty() || applet.note.is_empty() || applet.keywords.is_empty() {
            errors.push(format!("{} is missing name, note, or keywords", applet.id));
        }
        if applet.classic_hint.is_empty() {
            errors.push(format!("{} is missing its classic hint", applet.id));
        }
        match applet.status {
            MappingStatus::Unavailable => {
                if !applet.target.is_empty() || !applet.target_row.is_empty() {
                    errors.push(format!("{} is unavailable but points somewhere", applet.id));
                }
            }
            MappingStatus::ExternalPanel => {
                if !KNOWN_EXTERNAL_PANELS.contains(&applet.target) {
                    errors.push(format!(
                        "{} points at unknown panel {}",
                        applet.id, applet.target
                    ));
                }
            }
            MappingStatus::Mapped | MappingStatus::Partial => {
                if !KNOWN_MODERN_PAGES.contains(&applet.target) {
                    errors.push(format!(
                        "{} points at unknown page {}",
                        applet.id, applet.target
                    ));
                }
                if !applet.target_row.is_empty() {
                    // Row ids are `<page>.<snake_case>`; the page
                    // part uses underscores where the page id
                    // uses hyphens (privacy-security ->
                    // privacy_security.*) per §10.4 grandfathering.
                    let prefix = applet.target.replace('-', "_");
                    if !applet.target_row.starts_with(&format!("{prefix}.")) {
                        errors.push(format!(
                            "{} row {} does not belong to page {}",
                            applet.id, applet.target_row, applet.target
                        ));
                    }
                }
            }
        }
    }
    errors
}

// ---------------------------------------------------------------------------
// User preferences for the classic view
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    Category,
    LargeIcons,
    SmallIcons,
}

impl ViewMode {
    pub const ALL: [ViewMode; 3] = [
        ViewMode::Category,
        ViewMode::LargeIcons,
        ViewMode::SmallIcons,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Category => "Category",
            ViewMode::LargeIcons => "Large icons",
            ViewMode::SmallIcons => "Small icons",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            ViewMode::Category => "category",
            ViewMode::LargeIcons => "large-icons",
            ViewMode::SmallIcons => "small-icons",
        }
    }
    pub fn from_name(name: &str) -> Option<ViewMode> {
        ViewMode::ALL
            .iter()
            .copied()
            .find(|v| v.name() == name.trim().to_ascii_lowercase())
    }
}

pub const MAX_RECENT_APPLETS: usize = 10;
pub const MAX_PINNED_APPLETS: usize = 24;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClassicSettings {
    pub view_mode: ViewMode,
    /// Show `Unavailable` applets (greyed, with their honest
    /// note) instead of hiding them. Default on: hiding them
    /// makes search look broken for exactly the names people
    /// came looking for.
    pub show_unavailable: bool,
    pub pinned: Vec<String>,
    /// Most recently opened first.
    pub recent: Vec<String>,
}

impl Default for ClassicSettings {
    fn default() -> Self {
        ClassicSettings {
            view_mode: ViewMode::Category,
            show_unavailable: true,
            pinned: Vec::new(),
            recent: Vec::new(),
        }
    }
}

impl ClassicSettings {
    /// Record an applet opening. Unknown ids are ignored (a
    /// stale id from a future registry must not corrupt the
    /// list); unavailable applets never open, so never record.
    pub fn record_open(&mut self, applet_id: &str) -> bool {
        match applet_by_id(applet_id) {
            Some(applet) if applet.status.navigable() => {
                self.recent.retain(|id| id != applet_id);
                self.recent.insert(0, applet_id.to_string());
                self.recent.truncate(MAX_RECENT_APPLETS);
                true
            }
            _ => false,
        }
    }
    pub fn pin(&mut self, applet_id: &str) -> bool {
        if applet_by_id(applet_id).is_none()
            || self.pinned.iter().any(|id| id == applet_id)
            || self.pinned.len() >= MAX_PINNED_APPLETS
        {
            return false;
        }
        self.pinned.push(applet_id.to_string());
        true
    }
    pub fn unpin(&mut self, applet_id: &str) -> bool {
        let before = self.pinned.len();
        self.pinned.retain(|id| id != applet_id);
        self.pinned.len() != before
    }
    /// Applets to render, honouring `show_unavailable`.
    pub fn visible_applets(&self) -> Vec<&'static ClassicApplet> {
        APPLETS
            .iter()
            .filter(|a| self.show_unavailable || a.status.navigable())
            .collect()
    }
    pub fn summary(&self) -> String {
        format!("{} view; {}", self.view_mode.label(), coverage().summary())
    }
}

// ---------------------------------------------------------------------------
// Validation + config text
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ConfigError {
    pub key: String,
    pub message: String,
}

impl ConfigError {
    fn new(key: &str, message: impl Into<String>) -> ConfigError {
        ConfigError {
            key: key.to_string(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.message)
    }
}

impl ClassicSettings {
    pub fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        for (key, ids, max) in [
            ("pinned", &self.pinned, MAX_PINNED_APPLETS),
            ("recent", &self.recent, MAX_RECENT_APPLETS),
        ] {
            if ids.len() > max {
                errors.push(ConfigError::new(
                    key,
                    format!("{} entries exceeds the maximum of {max}", ids.len()),
                ));
            }
            let mut seen = BTreeSet::new();
            for id in ids {
                if applet_by_id(id).is_none() {
                    errors.push(ConfigError::new(key, format!("unknown applet id {id:?}")));
                }
                if !seen.insert(id) {
                    errors.push(ConfigError::new(key, format!("duplicate applet id {id:?}")));
                }
            }
        }
        errors
    }

    /// Drop unknown/duplicate ids and cap list lengths. Repair
    /// for in-code construction; config *parsing* stays strict.
    pub fn normalized(mut self) -> Self {
        for (ids, max) in [
            (&mut self.pinned, MAX_PINNED_APPLETS),
            (&mut self.recent, MAX_RECENT_APPLETS),
        ] {
            let mut seen = BTreeSet::new();
            ids.retain(|id| applet_by_id(id).is_some() && seen.insert(id.clone()));
            ids.truncate(max);
        }
        self
    }

    pub fn to_config_text(&self) -> String {
        format!(
            "# Crabby classic control panel settings\nversion=1\nview_mode={}\nshow_unavailable={}\npinned={}\nrecent={}\n",
            self.view_mode.name(),
            if self.show_unavailable { "true" } else { "false" },
            self.pinned.join(","),
            self.recent.join(",")
        )
    }

    /// Strict parse: every unknown key, duplicate, and bad value
    /// is reported. Missing keys fall back to defaults.
    pub fn from_config_text(text: &str) -> Result<ClassicSettings, Vec<ConfigError>> {
        let mut settings = ClassicSettings::default();
        let mut errors = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                errors.push(ConfigError::new(line, "expected key=value"));
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if !seen.insert(key.to_string()) {
                errors.push(ConfigError::new(key, "duplicate key"));
                continue;
            }
            match key {
                "version" => {
                    if value != "1" {
                        errors.push(ConfigError::new(
                            key,
                            format!("unsupported version {value:?}"),
                        ));
                    }
                }
                "view_mode" => match ViewMode::from_name(value) {
                    Some(mode) => settings.view_mode = mode,
                    None => errors.push(ConfigError::new(
                        key,
                        format!("unknown view mode {value:?}"),
                    )),
                },
                "show_unavailable" => match value {
                    "true" => settings.show_unavailable = true,
                    "false" => settings.show_unavailable = false,
                    _ => errors.push(ConfigError::new(
                        key,
                        format!("expected true/false, got {value:?}"),
                    )),
                },
                "pinned" => {
                    if !value.is_empty() {
                        settings.pinned =
                            value.split(',').map(|id| id.trim().to_string()).collect();
                    }
                }
                "recent" => {
                    if !value.is_empty() {
                        settings.recent =
                            value.split(',').map(|id| id.trim().to_string()).collect();
                    }
                }
                _ => errors.push(ConfigError::new(key, "unknown key")),
            }
        }
        errors.extend(settings.validate());
        if errors.is_empty() {
            Ok(settings)
        } else {
            Err(errors)
        }
    }
}

// ---------------------------------------------------------------------------
// Honest platform capabilities
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
    Other,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Other
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Support {
    Supported,
    ReadOnly(&'static str),
    Stored(&'static str),
    NotImplemented(&'static str),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BackendCapabilities {
    pub registry_search: Support,
    pub deep_link_navigation: Support,
    pub classic_applet_launch: Support,
    pub view_preferences: Support,
}

/// The registry is pure data and works everywhere. Launching a
/// real classic applet works nowhere: Crabby is not Windows and
/// does not pretend to be, even when running on Windows — the
/// modern page is the destination, by design.
pub fn backend_capabilities(_platform: Platform) -> BackendCapabilities {
    BackendCapabilities {
        registry_search: Support::Supported,
        deep_link_navigation: Support::Stored(
            "deep links resolve in this registry; shell navigation wiring is the integrator's",
        ),
        classic_applet_launch: Support::NotImplemented(
            "Crabby has no Win32 Control Panel; classic hints are recognition data, never executed",
        ),
        view_preferences: Support::Stored("classic view does not read preferences yet"),
    }
}

// ---------------------------------------------------------------------------
// Semantic agent actions, permissions, audit
// ---------------------------------------------------------------------------

/// Deny-by-default: an action runs only if its exact permission
/// was granted. Searching the registry, navigating to a page,
/// changing view preferences, and resetting are separate grants.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentPermission {
    ReadClassic,
    NavigateClassic,
    ModifyClassicView,
    ResetClassic,
}

impl AgentPermission {
    pub fn label(self) -> &'static str {
        match self {
            AgentPermission::ReadClassic => "search the classic control panel registry",
            AgentPermission::NavigateClassic => "open a modern page from a classic applet",
            AgentPermission::ModifyClassicView => "change classic view preferences",
            AgentPermission::ResetClassic => "reset classic view preferences",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ClassicAction {
    Search {
        query: String,
    },
    Resolve {
        text: String,
    },
    GetCoverage,
    /// Request navigation to an applet's modern destination.
    /// The audit detail carries the deep link; the shell performs
    /// the navigation. Human-only and unavailable applets are
    /// rejected, never silently redirected elsewhere.
    RequestOpen {
        applet_id: String,
    },
    SetViewMode {
        mode: ViewMode,
    },
    SetShowUnavailable {
        show: bool,
    },
    Pin {
        applet_id: String,
    },
    Unpin {
        applet_id: String,
    },
    ResetAll,
}

impl ClassicAction {
    pub fn required_permission(&self) -> AgentPermission {
        use ClassicAction::*;
        match self {
            Search { .. } | Resolve { .. } | GetCoverage => AgentPermission::ReadClassic,
            RequestOpen { .. } => AgentPermission::NavigateClassic,
            SetViewMode { .. } | SetShowUnavailable { .. } | Pin { .. } | Unpin { .. } => {
                AgentPermission::ModifyClassicView
            }
            ResetAll => AgentPermission::ResetClassic,
        }
    }
    pub fn requires_confirmation(&self) -> bool {
        matches!(self, ClassicAction::ResetAll)
    }
    pub fn describe(&self) -> String {
        use ClassicAction::*;
        match self {
            Search { query } => format!("Search classic applets for {query:?}"),
            Resolve { text } => format!("Resolve classic applet {text:?}"),
            GetCoverage => "Read classic applet coverage".to_string(),
            RequestOpen { applet_id } => match applet_by_id(applet_id) {
                Some(applet) => format!("Open {} ({})", applet.name, applet.status.label()),
                None => format!("Open unknown applet {applet_id:?}"),
            },
            SetViewMode { mode } => format!("Set classic view to {}", mode.label()),
            SetShowUnavailable { show } => {
                format!(
                    "{} unavailable applets",
                    if *show { "Show" } else { "Hide" }
                )
            }
            Pin { applet_id } => format!("Pin {applet_id}"),
            Unpin { applet_id } => format!("Unpin {applet_id}"),
            ResetAll => "Reset classic view preferences to defaults".to_string(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ClassicError {
    PermissionDenied(AgentPermission),
    UnknownApplet(String),
    /// The applet exists but has no Crabby destination.
    Unavailable(String),
    /// The applet exists but agents may not open it.
    HumanOnly(String),
    Invalid(Vec<ConfigError>),
}

impl fmt::Display for ClassicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClassicError::PermissionDenied(p) => write!(f, "missing permission: {}", p.label()),
            ClassicError::UnknownApplet(id) => write!(f, "unknown classic applet {id:?}"),
            ClassicError::Unavailable(id) => {
                write!(f, "{id:?} has no Crabby equivalent yet")
            }
            ClassicError::HumanOnly(id) => {
                write!(f, "{id:?} is human-only; an agent may not open it")
            }
            ClassicError::Invalid(errors) => {
                let joined: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
                write!(f, "invalid classic settings: {}", joined.join("; "))
            }
        }
    }
}

impl std::error::Error for ClassicError {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuditOutcome {
    Read,
    /// Navigation requested; the shell performs it and confirms.
    NavigationRequested,
    /// Model updated; the shell still has to apply/redraw it.
    ModelOnly,
    AppliedByBackend,
    Rejected,
}

/// One audit-log entry; caller supplies timestamp and actor.
/// Denied attempts are the caller's to log with
/// `AuditOutcome::Rejected` (audit cannot be disabled).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AuditEntry {
    pub timestamp_unix: u64,
    pub actor: String,
    pub action: String,
    pub permission: AgentPermission,
    pub outcome: AuditOutcome,
    pub detail: Option<String>,
}

impl AuditEntry {
    pub fn to_log_line(&self) -> String {
        format!(
            "{} actor={} page={} permission={:?} outcome={:?} action={:?}{}",
            self.timestamp_unix,
            self.actor,
            PAGE_ID,
            self.permission,
            self.outcome,
            self.action,
            match &self.detail {
                Some(d) => format!(" detail={d:?}"),
                None => String::new(),
            }
        )
    }
}

/// Apply one agent action: check permission (deny by default),
/// mutate a copy, validate, and only then commit. Read actions
/// return their result in the audit detail so the integrator can
/// hand it back without a second lookup.
pub fn apply_action(
    settings: &mut ClassicSettings,
    action: &ClassicAction,
    granted: &[AgentPermission],
    actor: &str,
    timestamp_unix: u64,
) -> Result<AuditEntry, ClassicError> {
    let permission = action.required_permission();
    if !granted.contains(&permission) {
        return Err(ClassicError::PermissionDenied(permission));
    }
    let mut next = settings.clone();
    let (outcome, detail) = match action {
        ClassicAction::Search { query } => {
            let results = search_applets(query);
            let ids: Vec<&str> = results.iter().map(|a| a.id).collect();
            (
                AuditOutcome::Read,
                format!("{} result(s): {}", ids.len(), ids.join(",")),
            )
        }
        ClassicAction::Resolve { text } => match resolve(text) {
            Some(applet) => (AuditOutcome::Read, applet.summary()),
            None => return Err(ClassicError::UnknownApplet(text.clone())),
        },
        ClassicAction::GetCoverage => (AuditOutcome::Read, coverage().summary()),
        ClassicAction::RequestOpen { applet_id } => {
            let applet = applet_by_id(applet_id)
                .ok_or_else(|| ClassicError::UnknownApplet(applet_id.clone()))?;
            if applet.human_only {
                return Err(ClassicError::HumanOnly(applet_id.clone()));
            }
            let link = applet
                .deep_link()
                .ok_or_else(|| ClassicError::Unavailable(applet_id.clone()))?;
            next.record_open(applet_id);
            (AuditOutcome::NavigationRequested, link)
        }
        ClassicAction::SetViewMode { mode } => {
            next.view_mode = *mode;
            (
                AuditOutcome::ModelOnly,
                "model updated; shell must redraw".to_string(),
            )
        }
        ClassicAction::SetShowUnavailable { show } => {
            next.show_unavailable = *show;
            (
                AuditOutcome::ModelOnly,
                "model updated; shell must redraw".to_string(),
            )
        }
        ClassicAction::Pin { applet_id } => {
            if applet_by_id(applet_id).is_none() {
                return Err(ClassicError::UnknownApplet(applet_id.clone()));
            }
            if !next.pin(applet_id) {
                return Err(ClassicError::Invalid(vec![ConfigError::new(
                    "pinned",
                    format!("cannot pin {applet_id:?} (already pinned or list full)"),
                )]));
            }
            (
                AuditOutcome::ModelOnly,
                "model updated; shell must redraw".to_string(),
            )
        }
        ClassicAction::Unpin { applet_id } => {
            next.unpin(applet_id);
            (
                AuditOutcome::ModelOnly,
                "model updated; shell must redraw".to_string(),
            )
        }
        ClassicAction::ResetAll => {
            next = ClassicSettings::default();
            (
                AuditOutcome::ModelOnly,
                "model updated; shell must redraw".to_string(),
            )
        }
    };
    let errors = next.validate();
    if !errors.is_empty() {
        return Err(ClassicError::Invalid(errors));
    }
    *settings = next;
    Ok(AuditEntry {
        timestamp_unix,
        actor: actor.to_string(),
        action: action.describe(),
        permission,
        outcome,
        detail: Some(detail),
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_invariants_hold() {
        assert_eq!(validate_registry(), Vec::<String>::new());
        assert!(APPLETS.len() >= 35, "registry shrank: {}", APPLETS.len());
        for category in ClassicCategory::ALL {
            assert!(
                !applets_in_category(category).is_empty(),
                "empty category {}",
                category.label()
            );
        }
    }

    #[test]
    fn row_meta_ids_are_unique_prefixed_and_keyworded() {
        let mut ids = BTreeSet::new();
        for row in ROW_META {
            assert!(row.id.starts_with("classic."), "{}", row.id);
            assert!(ids.insert(row.id), "duplicate {}", row.id);
            assert!(
                KEYWORDS
                    .iter()
                    .any(|(id, words)| *id == row.id && !words.is_empty()),
                "no keywords for {}",
                row.id
            );
        }
    }

    #[test]
    fn coverage_counts_add_up() {
        let cov = coverage();
        assert_eq!(cov.total, APPLETS.len());
        assert_eq!(
            cov.mapped + cov.partial + cov.external + cov.unavailable,
            cov.total
        );
        assert!(cov.mapped > 0 && cov.unavailable > 0);
        assert!(cov.navigable_pct() > 50 && cov.navigable_pct() < 100);
    }

    #[test]
    fn deep_links_for_each_status() {
        let power = applet_by_id("power-options").unwrap();
        assert_eq!(
            power.deep_link().as_deref(),
            Some("crabby://settings/power#power.plan")
        );
        let firewall = applet_by_id("windows-firewall").unwrap();
        assert_eq!(
            firewall.deep_link().as_deref(),
            Some("crabby://panel/firewall")
        );
        let modem = applet_by_id("phone-and-modem").unwrap();
        assert_eq!(modem.status, MappingStatus::Unavailable);
        assert_eq!(
            modem.deep_link(),
            None,
            "unavailable must not fake a destination"
        );
    }

    #[test]
    fn batch_b_pages_are_reachable_from_classic() {
        // The four Batch B pages must each be the target of at
        // least one classic applet, or migrants cannot find them.
        for page in ["sound", "personalization", "power"] {
            assert!(
                !applets_for_target(page).is_empty(),
                "no classic route to {page}"
            );
        }
        assert!(applets_for_target("personalization").len() >= 3);
    }

    #[test]
    fn resolve_by_id_name_and_classic_hint() {
        assert_eq!(resolve("power-options").unwrap().id, "power-options");
        assert_eq!(resolve("Power Options").unwrap().id, "power-options");
        assert_eq!(resolve("mmsys.cpl").unwrap().id, "sound");
        assert_eq!(
            resolve("control /name Microsoft.PowerOptions").unwrap().id,
            "power-options"
        );
        assert!(resolve("").is_none());
        assert!(resolve("definitely not an applet").is_none());
    }

    #[test]
    fn search_ranks_exact_then_prefix_then_keyword() {
        let results = search_applets("sound");
        assert_eq!(results[0].id, "sound");
        let results = search_applets("power");
        assert_eq!(results[0].id, "power-options");
        let results = search_applets("uninstall");
        assert_eq!(results[0].id, "programs-and-features");
        let results = search_applets("hidden files");
        assert!(results.iter().any(|a| a.id == "file-explorer-options"));
        assert_eq!(search_applets("").len(), APPLETS.len());
        assert!(search_applets("zzqqxxyy").is_empty());
        // Search is case-insensitive and finds unavailable
        // applets too, so the answer can be an honest "not yet".
        let results = search_applets("MODEM");
        assert_eq!(results[0].id, "phone-and-modem");
        assert_eq!(results[0].status, MappingStatus::Unavailable);
    }

    #[test]
    fn recent_and_pinned_preferences() {
        let mut s = ClassicSettings::default();
        assert!(s.record_open("sound"));
        assert!(s.record_open("display"));
        assert!(s.record_open("sound"), "re-open moves to front");
        assert_eq!(s.recent, vec!["sound".to_string(), "display".to_string()]);
        assert!(!s.record_open("phone-and-modem"), "unavailable never opens");
        assert!(!s.record_open("nope"));
        assert!(s.pin("power-options"));
        assert!(!s.pin("power-options"), "duplicate");
        assert!(!s.pin("nope"));
        assert!(s.unpin("power-options"));
        for i in 0..MAX_RECENT_APPLETS + 5 {
            let applet = APPLETS[i % APPLETS.len()];
            if applet.status.navigable() {
                s.record_open(applet.id);
            }
        }
        assert!(s.recent.len() <= MAX_RECENT_APPLETS);
    }

    #[test]
    fn visible_applets_honour_show_unavailable() {
        let mut s = ClassicSettings::default();
        assert_eq!(s.visible_applets().len(), APPLETS.len());
        s.show_unavailable = false;
        let visible = s.visible_applets();
        assert!(visible.iter().all(|a| a.status.navigable()));
        assert_eq!(visible.len(), APPLETS.len() - coverage().unavailable);
    }

    #[test]
    fn config_round_trips() {
        let mut s = ClassicSettings::default();
        s.view_mode = ViewMode::SmallIcons;
        s.show_unavailable = false;
        s.pin("sound");
        s.record_open("display");
        let text = s.to_config_text();
        let parsed = ClassicSettings::from_config_text(&text).expect("round trip");
        assert_eq!(parsed, s);
        assert_eq!(parsed.to_config_text(), text);
    }

    #[test]
    fn config_strictness() {
        let errors = ClassicSettings::from_config_text(
            "view_mode=category\nview_mode=large-icons\nbogus=1\npinned=nope\nshow_unavailable=maybe\n",
        )
        .unwrap_err();
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(ClassicSettings::from_config_text("version=2\n").is_err());
        let s = ClassicSettings::from_config_text("view_mode=large-icons\n").unwrap();
        assert_eq!(s.view_mode, ViewMode::LargeIcons);
        assert!(s.show_unavailable, "missing keys use defaults");
    }

    #[test]
    fn normalized_drops_unknown_and_duplicates() {
        let mut s = ClassicSettings::default();
        s.pinned = vec!["sound".into(), "sound".into(), "nope".into()];
        let s = s.normalized();
        assert_eq!(s.pinned, vec!["sound".to_string()]);
        assert!(s.validate().is_empty());
    }

    #[test]
    fn capabilities_never_launch_classic_applets() {
        for platform in [
            Platform::Linux,
            Platform::Windows,
            Platform::MacOs,
            Platform::Other,
        ] {
            let caps = backend_capabilities(platform);
            assert_eq!(caps.registry_search, Support::Supported);
            assert!(matches!(
                caps.classic_applet_launch,
                Support::NotImplemented(_)
            ));
        }
    }

    #[test]
    fn agent_actions_are_deny_by_default() {
        let mut s = ClassicSettings::default();
        let search = ClassicAction::Search {
            query: "sound".into(),
        };
        let err = apply_action(&mut s, &search, &[], "agent", 1).unwrap_err();
        assert_eq!(
            err,
            ClassicError::PermissionDenied(AgentPermission::ReadClassic)
        );
        // Read grant does not imply navigation grant.
        let open = ClassicAction::RequestOpen {
            applet_id: "sound".into(),
        };
        assert!(apply_action(&mut s, &open, &[AgentPermission::ReadClassic], "agent", 1).is_err());
        assert!(
            s.recent.is_empty(),
            "denied navigation must not record a recent"
        );
    }

    #[test]
    fn agent_search_resolve_and_coverage_reads() {
        let mut s = ClassicSettings::default();
        let entry = apply_action(
            &mut s,
            &ClassicAction::Search {
                query: "power".into(),
            },
            &[AgentPermission::ReadClassic],
            "agent-1",
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(entry.outcome, AuditOutcome::Read);
        assert!(entry.detail.as_ref().unwrap().contains("power-options"));
        assert!(entry.to_log_line().contains("page=classic"));
        let entry = apply_action(
            &mut s,
            &ClassicAction::Resolve {
                text: "mmsys.cpl".into(),
            },
            &[AgentPermission::ReadClassic],
            "agent-1",
            2,
        )
        .unwrap();
        assert!(entry
            .detail
            .as_ref()
            .unwrap()
            .contains("crabby://settings/sound"));
        assert!(apply_action(
            &mut s,
            &ClassicAction::Resolve {
                text: "nope".into()
            },
            &[AgentPermission::ReadClassic],
            "agent-1",
            3,
        )
        .is_err());
    }

    #[test]
    fn agent_navigation_audits_and_records_recent() {
        let mut s = ClassicSettings::default();
        let entry = apply_action(
            &mut s,
            &ClassicAction::RequestOpen {
                applet_id: "power-options".into(),
            },
            &[AgentPermission::NavigateClassic],
            "agent-1",
            4,
        )
        .unwrap();
        assert_eq!(entry.outcome, AuditOutcome::NavigationRequested);
        assert_eq!(
            entry.detail.as_deref(),
            Some("crabby://settings/power#power.plan")
        );
        assert_eq!(s.recent, vec!["power-options".to_string()]);
    }

    #[test]
    fn agent_cannot_open_human_only_or_unavailable() {
        let mut s = ClassicSettings::default();
        for (id, check) in [
            ("credential-manager", "human"),
            ("bitlocker", "human"),
            ("phone-and-modem", "unavailable"),
            ("nope", "unknown"),
        ] {
            let err = apply_action(
                &mut s,
                &ClassicAction::RequestOpen {
                    applet_id: id.into(),
                },
                &[AgentPermission::NavigateClassic],
                "agent",
                5,
            )
            .unwrap_err();
            match check {
                "human" => assert!(matches!(err, ClassicError::HumanOnly(_)), "{id}: {err}"),
                "unavailable" => {
                    assert!(matches!(err, ClassicError::Unavailable(_)), "{id}: {err}")
                }
                _ => assert!(matches!(err, ClassicError::UnknownApplet(_)), "{id}: {err}"),
            }
        }
        assert!(s.recent.is_empty());
        // But an agent may still *find* human-only applets.
        let entry = apply_action(
            &mut s,
            &ClassicAction::Search {
                query: "credential".into(),
            },
            &[AgentPermission::ReadClassic],
            "agent",
            6,
        )
        .unwrap();
        assert!(entry
            .detail
            .as_ref()
            .unwrap()
            .contains("credential-manager"));
    }

    #[test]
    fn agent_view_preferences_and_reset() {
        let mut s = ClassicSettings::default();
        apply_action(
            &mut s,
            &ClassicAction::SetViewMode {
                mode: ViewMode::LargeIcons,
            },
            &[AgentPermission::ModifyClassicView],
            "agent",
            7,
        )
        .unwrap();
        assert_eq!(s.view_mode, ViewMode::LargeIcons);
        assert!(ClassicAction::ResetAll.requires_confirmation());
        assert!(apply_action(
            &mut s,
            &ClassicAction::ResetAll,
            &[AgentPermission::ModifyClassicView],
            "agent",
            8,
        )
        .is_err());
        apply_action(
            &mut s,
            &ClassicAction::ResetAll,
            &[AgentPermission::ResetClassic],
            "agent",
            9,
        )
        .unwrap();
        assert_eq!(s, ClassicSettings::default());
    }
}

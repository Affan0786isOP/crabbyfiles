//! Settings core page catalog (LEAP 3, 2026-12-17): the 42 core
//! pages, grouped into the eleven Windows-Settings-familiar
//! bundles, each mapped to the surface that actually backs it —
//! a core [`Category`] page (live backend rows), a registered
//! extension page in [`crate::settings_registry`] (stored
//! preferences, some now dispatched to core backends), a sibling
//! program (Device Manager, Firewall, ...), or an honest locked
//! statement (telemetry).
//!
//! This catalog is the single source of truth for "which pages
//! exist and how real is each one". The GUI sidebar, the
//! `settings pages` CLI, search keywords, and the agent facade all
//! read it instead of re-deriving page lists, so a page can never
//! be advertised in one surface and missing in another, and its
//! backend status can never be upgraded in copy without changing
//! the classification here (tests pin coverage: 42 pages, every
//! category and every extension module referenced, no dup ids).

use crate::settings::Category;
use crate::settings_bundle::Lang;
use crate::settings_registry;

/// The eleven top-level bundles, in sidebar order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bundle {
    System,
    Devices,
    Network,
    Personalization,
    Apps,
    Accounts,
    TimeLanguage,
    Gaming,
    Accessibility,
    Privacy,
    Update,
}

impl Bundle {
    pub const ALL: [Bundle; 11] = [
        Bundle::System,
        Bundle::Devices,
        Bundle::Network,
        Bundle::Personalization,
        Bundle::Apps,
        Bundle::Accounts,
        Bundle::TimeLanguage,
        Bundle::Gaming,
        Bundle::Accessibility,
        Bundle::Privacy,
        Bundle::Update,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Bundle::System => "system",
            Bundle::Devices => "devices",
            Bundle::Network => "network",
            Bundle::Personalization => "personalization",
            Bundle::Apps => "apps",
            Bundle::Accounts => "accounts",
            Bundle::TimeLanguage => "time-language",
            Bundle::Gaming => "gaming",
            Bundle::Accessibility => "accessibility",
            Bundle::Privacy => "privacy",
            Bundle::Update => "update",
        }
    }

    pub fn label(self) -> &'static str {
        self.label_lang(Lang::En)
    }

    /// Bundle chrome labels. Page titles/row bodies remain English
    /// until per-module catalogues land (TESTING_BACKLOG); unknown
    /// languages fall back to English via [`Lang::from_id`].
    pub fn label_lang(self, lang: Lang) -> &'static str {
        use Bundle::*;
        match lang {
            Lang::En => match self {
                System => "System",
                Devices => "Bluetooth & devices",
                Network => "Network & internet",
                Personalization => "Personalization",
                Apps => "Apps",
                Accounts => "Accounts",
                TimeLanguage => "Time & language",
                Gaming => "Gaming",
                Accessibility => "Accessibility",
                Privacy => "Privacy & security",
                Update => "Update",
            },
            Lang::Es => match self {
                System => "Sistema",
                Devices => "Bluetooth y dispositivos",
                Network => "Red e Internet",
                Personalization => "Personalización",
                Apps => "Aplicaciones",
                Accounts => "Cuentas",
                TimeLanguage => "Hora e idioma",
                Gaming => "Juegos",
                Accessibility => "Accesibilidad",
                Privacy => "Privacidad y seguridad",
                Update => "Actualización",
            },
            Lang::Fr => match self {
                System => "Système",
                Devices => "Bluetooth et appareils",
                Network => "Réseau et Internet",
                Personalization => "Personnalisation",
                Apps => "Applications",
                Accounts => "Comptes",
                TimeLanguage => "Heure et langue",
                Gaming => "Jeux",
                Accessibility => "Accessibilité",
                Privacy => "Confidentialité et sécurité",
                Update => "Mise à jour",
            },
            Lang::De => match self {
                System => "System",
                Devices => "Bluetooth und Geräte",
                Network => "Netzwerk und Internet",
                Personalization => "Personalisierung",
                Apps => "Apps",
                Accounts => "Konten",
                TimeLanguage => "Zeit und Sprache",
                Gaming => "Gaming",
                Accessibility => "Barrierefreiheit",
                Privacy => "Datenschutz und Sicherheit",
                Update => "Update",
            },
            Lang::Pt => match self {
                System => "Sistema",
                Devices => "Bluetooth e dispositivos",
                Network => "Rede e Internet",
                Personalization => "Personalização",
                Apps => "Aplicativos",
                Accounts => "Contas",
                TimeLanguage => "Hora e idioma",
                Gaming => "Jogos",
                Accessibility => "Acessibilidade",
                Privacy => "Privacidade e segurança",
                Update => "Atualização",
            },
        }
    }
}

/// How real a page's backend is. Never upgraded in UI copy: the
/// label rendered to the user comes from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendStatus {
    /// Core rows apply to a real backend (or persist + shell
    /// effect) today.
    Live,
    /// Live core rows plus extension rows; extension writes that
    /// duplicate a core setting dispatch to the core backend, the
    /// rest are stored preferences and say so.
    Mixed,
    /// Extension model only: writes persist as stored preferences;
    /// no system backend applies them yet.
    Stored,
    /// A sibling Crabby program owns this surface; Settings links
    /// to it instead of reimplementing it.
    Sibling,
    /// Locked by design (a statement of fact, not a setting).
    Locked,
}

impl BackendStatus {
    pub fn label(self) -> &'static str {
        match self {
            BackendStatus::Live => "applies to the system",
            BackendStatus::Mixed => "core rows apply; advanced rows stored unless dispatched",
            BackendStatus::Stored => "stored preferences; no system backend yet",
            BackendStatus::Sibling => "opens the sibling Crabby program",
            BackendStatus::Locked => "locked by design",
        }
    }
}

/// One of the 42 core pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CorePage {
    /// Stable dotted id, e.g. `system.display`.
    pub id: &'static str,
    pub bundle: Bundle,
    pub title: &'static str,
    /// Core category whose page hosts this surface.
    pub category: Category,
    /// Registered extension module backing the advanced rows, if
    /// any (`settings_registry::PAGES` module slug).
    pub ext_module: Option<&'static str>,
    /// Sibling program slug when `status == Sibling`.
    pub sibling: Option<&'static str>,
    pub status: BackendStatus,
    pub keywords: &'static str,
}

use BackendStatus::{Live, Locked, Mixed, Sibling, Stored};
use Bundle as B;
use Category as C;

const fn page(
    id: &'static str,
    bundle: Bundle,
    title: &'static str,
    category: Category,
    ext_module: Option<&'static str>,
    status: BackendStatus,
    keywords: &'static str,
) -> CorePage {
    CorePage {
        id,
        bundle,
        title,
        category,
        ext_module,
        sibling: None,
        status,
        keywords,
    }
}

const fn sibling_page(
    id: &'static str,
    bundle: Bundle,
    title: &'static str,
    category: Category,
    sibling: &'static str,
    keywords: &'static str,
) -> CorePage {
    CorePage {
        id,
        bundle,
        title,
        category,
        ext_module: None,
        sibling: Some(sibling),
        status: Sibling,
        keywords,
    }
}

/// The 42 core pages. Order is sidebar order within each bundle.
pub const CORE_PAGES: &[CorePage] = &[
    // System (7)
    page(
        "system.display",
        B::System,
        "Display",
        C::Display,
        Some("display"),
        Mixed,
        "brightness resolution scale orientation night light hdr monitor",
    ),
    page(
        "system.sound",
        B::System,
        "Sound",
        C::Sound,
        Some("sound"),
        Mixed,
        "volume output input microphone speakers mute balance",
    ),
    page(
        "system.notifications",
        B::System,
        "Notifications & focus",
        C::Sound,
        Some("notifications"),
        Mixed,
        "alerts banner do not disturb focus lock screen badge",
    ),
    page(
        "system.power",
        B::System,
        "Power & battery",
        C::Power,
        Some("power"),
        Mixed,
        "battery saver sleep screen off lid charge plan energy",
    ),
    page(
        "system.storage",
        B::System,
        "Storage",
        C::Storage,
        Some("storage"),
        Mixed,
        "disk cleanup sense trash temp save locations low space",
    ),
    page(
        "system.multitasking",
        B::System,
        "Multitasking",
        C::Personalization,
        Some("multitasking"),
        Stored,
        "snap alt-tab workspaces virtual desktops tiling shake",
    ),
    page(
        "system.about",
        B::System,
        "About",
        C::Update,
        Some("system_update"),
        Mixed,
        "device specifications version rename remote desktop clipboard",
    ),
    // Devices (5)
    page(
        "devices.bluetooth",
        B::Devices,
        "Bluetooth",
        C::Bluetooth,
        Some("devices"),
        Mixed,
        "pairing adapter discoverable scan wireless",
    ),
    page(
        "devices.printers",
        B::Devices,
        "Printers & scanners",
        C::Printers,
        None,
        Live,
        "printer scanner default duplex color test page cups",
    ),
    page(
        "devices.input",
        B::Devices,
        "Mouse, touchpad & pen",
        C::Accessibility,
        Some("input"),
        Stored,
        "mouse pointer touchpad keyboard pen touch speed scroll",
    ),
    page(
        "devices.autoplay-usb",
        B::Devices,
        "AutoPlay & USB",
        C::Bluetooth,
        Some("devices"),
        Stored,
        "autoplay usb camera removable drive eject",
    ),
    sibling_page(
        "devices.device-manager",
        B::Devices,
        "Device Manager",
        C::Bluetooth,
        "crabby-devmgr",
        "drivers hardware devices enable disable uninstall",
    ),
    // Network (3)
    page(
        "network.wifi-ethernet",
        B::Network,
        "Wi-Fi & Ethernet",
        C::Network,
        Some("network"),
        Mixed,
        "wifi ethernet airplane metered dns gateway interfaces",
    ),
    page(
        "network.vpn-proxy",
        B::Network,
        "VPN & proxy",
        C::Network,
        Some("network"),
        Stored,
        "vpn proxy dns encrypted ip configuration",
    ),
    page(
        "network.hotspot-data",
        B::Network,
        "Hotspot & data usage",
        C::Network,
        Some("network"),
        Stored,
        "hotspot tethering data usage limit metered",
    ),
    // Personalization (4)
    page(
        "personalization.theme",
        B::Personalization,
        "Theme & accent",
        C::Personalization,
        Some("personalization"),
        Mixed,
        "theme accent dark light glass wallpaper density",
    ),
    page(
        "personalization.taskbar-start",
        B::Personalization,
        "Taskbar & Start",
        C::Personalization,
        Some("personalization"),
        Mixed,
        "taskbar start menu clock sidebar icon size",
    ),
    page(
        "personalization.lock-screen",
        B::Personalization,
        "Lock screen",
        C::Personalization,
        Some("personalization"),
        Stored,
        "lock screen background clock notifications blur",
    ),
    page(
        "personalization.fonts-cursor",
        B::Personalization,
        "Fonts & cursor",
        C::Personalization,
        Some("personalization"),
        Stored,
        "font cursor text scale ui scale weight",
    ),
    // Apps (5)
    page(
        "apps.defaults",
        B::Apps,
        "Default apps",
        C::DefaultApps,
        Some("apps"),
        Mixed,
        "default browser mail files terminal mime protocol",
    ),
    page(
        "apps.startup",
        B::Apps,
        "Startup",
        C::Startup,
        Some("apps"),
        Mixed,
        "startup autostart login launch boot",
    ),
    page(
        "apps.installed-features",
        B::Apps,
        "Installed apps & optional features",
        C::DefaultApps,
        Some("apps"),
        Stored,
        "installed uninstall optional features permissions",
    ),
    page(
        "apps.control-panel",
        B::Apps,
        "Control Panel",
        C::DefaultApps,
        Some("control_applets"),
        Mixed,
        "control panel applets classic cpl msc",
    ),
    sibling_page(
        "apps.services",
        B::Apps,
        "Services",
        C::DefaultApps,
        "crabby-services",
        "services daemon start stop restart systemd",
    ),
    // Accounts (3)
    page(
        "accounts.users",
        B::Accounts,
        "Your info & other users",
        C::Users,
        Some("accounts"),
        Mixed,
        "users account type groups home administrator",
    ),
    page(
        "accounts.sign-in",
        B::Accounts,
        "Sign-in options",
        C::Users,
        Some("accounts"),
        Mixed,
        "auto login lock password wake pin sign-in",
    ),
    page(
        "accounts.sync-agent",
        B::Accounts,
        "Sync & agent access",
        C::Users,
        Some("accounts"),
        Stored,
        "sync email family agent access permissions",
    ),
    // Time & language (2)
    page(
        "time-language.datetime",
        B::TimeLanguage,
        "Date & time",
        C::TimeLanguage,
        Some("time_language"),
        Mixed,
        "date time timezone clock format first day",
    ),
    page(
        "time-language.language-keyboard",
        B::TimeLanguage,
        "Language & keyboard",
        C::TimeLanguage,
        Some("time_language"),
        Mixed,
        "language region keyboard layout speech typing",
    ),
    // Gaming (2)
    page(
        "gaming.game-mode",
        B::Gaming,
        "Game Mode",
        C::Gaming,
        Some("gaming"),
        Mixed,
        "game mode gpu controllers proton performance",
    ),
    page(
        "gaming.capture-overlay",
        B::Gaming,
        "Capture & overlay",
        C::Gaming,
        Some("gaming"),
        Mixed,
        "capture recording overlay fps screenshots",
    ),
    // Accessibility (3)
    page(
        "accessibility.vision",
        B::Accessibility,
        "Vision",
        C::Accessibility,
        Some("accessibility"),
        Mixed,
        "text scale contrast magnifier narrator color filter cursor motion",
    ),
    page(
        "accessibility.hearing",
        B::Accessibility,
        "Hearing",
        C::Accessibility,
        Some("accessibility"),
        Stored,
        "captions live captions mono audio visual alerts",
    ),
    page(
        "accessibility.mobility",
        B::Accessibility,
        "Mobility & keyboard",
        C::Accessibility,
        Some("accessibility"),
        Mixed,
        "sticky keys on-screen keyboard filter keys",
    ),
    // Privacy & security (5)
    page(
        "privacy.permissions",
        B::Privacy,
        "App permissions",
        C::Privacy,
        Some("privacy_security"),
        Mixed,
        "location microphone camera activity history nearby agent",
    ),
    page(
        "privacy.search",
        B::Privacy,
        "Search permissions",
        C::Startup,
        Some("search"),
        Stored,
        "search indexing history web search find files",
    ),
    sibling_page(
        "privacy.security-center",
        B::Privacy,
        "Security center",
        C::Privacy,
        "crabby-security",
        "antivirus protection threat scan security",
    ),
    sibling_page(
        "privacy.firewall",
        B::Privacy,
        "Firewall",
        C::Privacy,
        "crabby-firewall",
        "firewall rules inbound outbound network protection",
    ),
    page(
        "privacy.diagnostics",
        B::Privacy,
        "Diagnostics & feedback",
        C::Privacy,
        None,
        Locked,
        "telemetry diagnostics feedback data collection",
    ),
    // Update (3)
    page(
        "update.windows-update",
        B::Update,
        "Crabby Update",
        C::Update,
        Some("system_update"),
        Mixed,
        "update channel automatic check restart",
    ),
    page(
        "update.advanced",
        B::Update,
        "Advanced update options",
        C::Update,
        Some("system_update"),
        Stored,
        "optional updates delivery optimization active hours",
    ),
    sibling_page(
        "update.recovery",
        B::Update,
        "Recovery",
        C::Update,
        "crabby-recovery",
        "recovery reset restore backup troubleshoot",
    ),
];

pub fn page_by_id(id: &str) -> Option<&'static CorePage> {
    CORE_PAGES.iter().find(|p| p.id == id)
}

pub fn pages_in_bundle(bundle: Bundle) -> Vec<&'static CorePage> {
    CORE_PAGES.iter().filter(|p| p.bundle == bundle).collect()
}

pub fn pages_for_category(cat: Category) -> Vec<&'static CorePage> {
    CORE_PAGES.iter().filter(|p| p.category == cat).collect()
}

/// Deep-link that lands on this page's host category (and its
/// extension section when it has one).
pub fn deep_link(p: &CorePage) -> String {
    match p.ext_module {
        Some(module) => settings_registry::deep_link(p.category, &format!("ext.{module}.__header")),
        None => settings_registry::deep_link(p.category, p.id),
    }
}

/// Ranked page search for the sidebar/CLI/agent: every token must
/// match title, bundle label (any catalogue language), keywords,
/// or id. Returns pages in catalog order within equal score.
pub fn search_pages(query: &str) -> Vec<&'static CorePage> {
    use crate::settings_bundle::fold;
    let mut tokens: Vec<String> = Vec::new();
    for tok in fold(&query.chars().take(512).collect::<String>())
        .split_whitespace()
        .take(16)
    {
        // Repeated tokens must not inflate a page's score.
        if !tokens.iter().any(|t| t == tok) {
            tokens.push(tok.to_string());
        }
    }
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u32, usize, &CorePage)> = CORE_PAGES
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let title = fold(p.title);
            let hay = format!(
                "{} {} {} {}",
                title,
                fold(p.keywords),
                p.id,
                Lang::ALL
                    .iter()
                    .map(|l| fold(p.bundle.label_lang(*l)))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            // Whole-query exact id/title wins outright (deep-link
            // style queries: "system.display", "Display").
            let whole = tokens.join(" ");
            let mut score = if p.id == whole {
                10_000
            } else if title == whole {
                5_000
            } else {
                0
            };
            let title_words: Vec<&str> = title.split_whitespace().collect();
            let hay_words: Vec<&str> = hay
                .split(|c: char| c.is_whitespace() || c == '.' || c == '-')
                .collect();
            for tok in &tokens {
                // Word-prefix beats mid-word substring, so "on"
                // does not rank every page containing "on" inside
                // another word above a real word match.
                if title.starts_with(tok.as_str()) {
                    score += 100;
                } else if title_words.iter().any(|w| w.starts_with(tok.as_str())) {
                    score += 80;
                } else if title.contains(tok.as_str()) {
                    score += 60;
                } else if hay_words.iter().any(|w| w.starts_with(tok.as_str())) {
                    score += 45;
                } else if hay.contains(tok.as_str()) {
                    score += 30;
                } else {
                    return None;
                }
            }
            Some((score, i, p))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, p)| p).collect()
}

/// Coverage invariants, checked by tests and available to the CLI
/// as a self-audit. Returns every violation found (empty = ok).
pub fn audit_catalog() -> Vec<String> {
    let mut problems = Vec::new();
    if CORE_PAGES.len() != 42 {
        problems.push(format!(
            "expected 42 core pages, found {}",
            CORE_PAGES.len()
        ));
    }
    let mut ids = std::collections::BTreeSet::new();
    for p in CORE_PAGES {
        if !ids.insert(p.id) {
            problems.push(format!("duplicate page id {}", p.id));
        }
        if p.title.is_empty() || p.keywords.is_empty() {
            problems.push(format!("page {} missing title/keywords", p.id));
        }
        match (p.status, p.ext_module, p.sibling) {
            (BackendStatus::Sibling, _, None) => {
                problems.push(format!("sibling page {} names no program", p.id))
            }
            (BackendStatus::Sibling, Some(_), _) => {
                problems.push(format!("sibling page {} also claims an ext module", p.id))
            }
            (BackendStatus::Stored, None, _) => {
                problems.push(format!("stored page {} has no ext module", p.id))
            }
            _ => {}
        }
        if let Some(module) = p.ext_module {
            match settings_registry::page_for_module(module) {
                None => problems.push(format!(
                    "page {} references unregistered module {module}",
                    p.id
                )),
                // A module may be shared by pages in several
                // categories (apps -> DefaultApps + Startup);
                // it must have a host page in its own category.
                Some(ext)
                    if !CORE_PAGES
                        .iter()
                        .any(|q| q.ext_module == Some(module) && q.category == ext.category) =>
                {
                    problems.push(format!(
                        "module {module} has no host page in its category {:?}",
                        ext.category
                    ))
                }
                _ => {}
            }
        }
    }
    for cat in Category::ALL {
        if pages_for_category(cat).is_empty() {
            problems.push(format!("category {:?} has no core page", cat));
        }
    }
    for ext in settings_registry::PAGES {
        if !CORE_PAGES.iter().any(|p| p.ext_module == Some(ext.module)) {
            problems.push(format!("extension module {} has no core page", ext.module));
        }
    }
    for bundle in Bundle::ALL {
        if pages_in_bundle(bundle).is_empty() {
            problems.push(format!("bundle {} has no pages", bundle.id()));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_complete_and_consistent() {
        assert_eq!(CORE_PAGES.len(), 42);
        assert_eq!(audit_catalog(), Vec::<String>::new());
    }

    #[test]
    fn every_bundle_and_status_is_represented() {
        for bundle in Bundle::ALL {
            assert!(!pages_in_bundle(bundle).is_empty(), "{}", bundle.id());
            for lang in Lang::ALL {
                assert!(!bundle.label_lang(lang).is_empty());
            }
        }
        for status in [Live, Mixed, Stored, Sibling, Locked] {
            assert!(
                CORE_PAGES.iter().any(|p| p.status == status),
                "status {status:?} unrepresented"
            );
            assert!(!status.label().is_empty());
        }
        // Honesty: sibling pages name real sibling crates, the
        // locked page is diagnostics/telemetry only.
        for p in CORE_PAGES.iter().filter(|p| p.status == Sibling) {
            assert!(p.sibling.unwrap().starts_with("crabby-"), "{}", p.id);
        }
        let locked: Vec<_> = CORE_PAGES.iter().filter(|p| p.status == Locked).collect();
        assert_eq!(locked.len(), 1);
        assert_eq!(locked[0].id, "privacy.diagnostics");
    }

    #[test]
    fn page_lookup_and_deep_links() {
        let p = page_by_id("system.display").unwrap();
        assert_eq!(p.bundle, Bundle::System);
        assert!(deep_link(p).starts_with("settings://display/ext.display."));
        assert!(page_by_id("system.nope").is_none());
        for p in CORE_PAGES {
            let link = deep_link(p);
            let (cat, _id) = settings_registry::parse_deep_link(&link).unwrap();
            assert_eq!(cat, Some(p.category), "{link}");
        }
    }

    #[test]
    fn search_pages_multilingual_and_ranked() {
        assert_eq!(search_pages("display")[0].id, "system.display");
        assert!(search_pages("wifi dns")
            .iter()
            .any(|p| p.id == "network.wifi-ethernet"));
        // Spanish bundle label finds System pages.
        assert!(search_pages("sistema")
            .iter()
            .any(|p| p.bundle == Bundle::System));
        assert!(search_pages("zzzznope").is_empty());
        assert!(search_pages("").is_empty());
    }

    #[test]
    fn leap2_search_exact_and_word_prefix_ranking() {
        assert_eq!(search_pages("system.display")[0].id, "system.display");
        assert_eq!(search_pages("Display")[0].id, "system.display");
        // Repeated tokens do not change the ranking.
        let once: Vec<_> = search_pages("display").iter().map(|p| p.id).collect();
        let thrice: Vec<_> = search_pages("display display display")
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(once, thrice);
        // Word-prefix: "print" finds Printers first.
        assert_eq!(search_pages("print")[0].id, "devices.printers");
    }
}

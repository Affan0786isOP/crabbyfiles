//! Crabby Launcher core: the Crabby suite app registry plus
//! discovered system apps (`.desktop` files, Start Menu
//! entries), pinned / recent / frequent ordering, categories,
//! ranked search, shell-free launch plans, Start-menu style
//! preferences, and a semantic agent API with permissions and
//! audit.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a Start-menu window on the shared Crabby UI engine with
//! switchable Windows-style, Linux-style and Crabby layouts.
//!
//! Honest limits: binary `.lnk` shortcuts are parsed for their
//! target, but only plain local programs are launchable here
//! (documents, batch/installer and network targets, elevation
//! requests and advertised MSI shortcuts are shown with the
//! reason they are not spawned; malformed files are listed by
//! name only), URL shortcuts open through the OS handler rather
//! than a direct spawn, and the agent API is a library facade,
//! not a network endpoint.

pub mod agent;
pub mod discover;
pub mod launch;
pub mod lnk;
pub mod persist;
pub mod ranking;
pub use crabby_suite_ui::png;
pub mod registry;
pub mod start;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, MAX_AUDIT_ENTRIES};
pub use discover::{
    demo_discovered_fixtures, discover_desktop_apps, discover_desktop_in_dirs,
    discover_start_menu_apps, discover_start_menu_in_dirs, exec_argv, lnk_placeholder,
    parse_desktop_entry, parse_lnk_shortcut, parse_shortcut_fixture, parse_url_shortcut,
    split_windows_args, MAX_DISCOVERED_ENTRIES, MAX_DISCOVER_BYTES,
};
pub use launch::{
    execute, live_process_names, plan_for, program_basename, running_ids_from_process_names,
    LaunchOutcome, LaunchPlan, MAX_PLAN_ARGS, MAX_PLAN_ARG_CHARS,
};
pub use lnk::{parse_lnk, LnkShortcut, MAX_LNK_BYTES};
pub use persist::{
    clean_app_id, default_store_path, default_store_path_from, load_prefs, save_prefs,
    LauncherPrefs, StartStyle, MAX_ID_CHARS, MAX_PINS, MAX_STORE_BYTES, MAX_USAGE_ROWS,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use ranking::{
    acronym, frecency_boost, frecency_score, fuzzy_subsequence_score, within_one_edit,
};
pub use registry::{
    known_suite_slugs, slugify, suite_entries, AppEntry, AppSource, Category, IconGlyph, Registry,
    Usage, DEFAULT_PINNED,
};
pub use start::{
    letter_index, power_menu, recommended, PinGroup, PowerMenuItem, RecentFile, RecommendedItem,
    RecommendedKind, StartFocus, StartLayout, StartSection,
};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

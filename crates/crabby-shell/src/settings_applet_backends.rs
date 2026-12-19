//! File backends for the Control Panel applet settings modules.
//!
//! The 17 applet modules (Advanced/env, Scheduler, Optimize,
//! Troubleshooting, Storage Spaces, Policy, Config Editor, Color,
//! Fonts, Character Map, Remote, Power Plans, Phone/Modem,
//! Graphics Diagnostic, Family, Explorer Options, Speech) shipped
//! as pure models: registry writes stored `ext.<module>.*`
//! overrides and honestly reported "(no backend applies it yet)".
//! This module is the backend half for the 16 modules with a
//! text form (Graphics Diagnostic is a report model with no
//! persisted state, so it stays report-only):
//!
//! * Each module gets a guarded backend state file
//!   (`<settings dir>/applets/<module>.txt`, atomic 0600 write,
//!   bounded regular-file read, symlinked parent/target refusal)
//!   holding the module's canonical model text merged with the
//!   confirmed overrides and re-validated through the module's
//!   own parser. Rows overlay backend state under overrides, so
//!   the panel shows what the backend actually holds.
//! * Where a real external consumer exists, the canonical state
//!   is also synced to it: env user scope ->
//!   `environment.d/50-crabby.conf` (systemd user session),
//!   hidden fonts -> a fontconfig reject conf, scheduler tasks
//!   -> systemd user timer/service units (written, never
//!   enabled or run from here; the enable argv is reported).
//!   Color assignments persist in the state file only — colord
//!   is not driven, and the sync report says so.
//! * Honesty: a write reports "applied" only for files actually
//!   written. Overrides whose key/value the model parser does
//!   not accept stay stored-only and are counted in the report,
//!   never silently claimed as applied.

use std::path::{Path, PathBuf};

use crate::settings;
use crate::{
    settings_charmap, settings_color, settings_config_editor, settings_devices, settings_env,
    settings_explorer_options, settings_family, settings_fonts, settings_notifications,
    settings_optimize, settings_phone_modem, settings_policy, settings_power, settings_power_plans,
    settings_remote, settings_scheduler, settings_sound, settings_speech, settings_storage_spaces,
    settings_troubleshoot,
};

/// Applet modules with a backend state file. `graphics_diag`
/// is deliberately absent: it renders a diagnostic report and
/// has no persisted settings state to apply.
pub const APPLET_BACKEND_MODULES: &[&str] = &[
    "advanced",
    "scheduler",
    "optimize",
    "troubleshooting",
    "storage_spaces",
    "policy",
    "config_editor",
    "color",
    "fonts",
    "charmap",
    "remote",
    "power_plans",
    "phone_modem",
    "family",
    "explorer_options",
    "speech",
];

pub fn has_backend(module: &str) -> bool {
    APPLET_BACKEND_MODULES.contains(&module)
}

/// Whole-surface modules (shell-next17: sound, power,
/// notifications/focus, devices) that persist through the same
/// guarded state files as the applet modules but are NOT
/// registry-override modules: their ext rows keep their existing
/// dispatch, and only the shared surface (Settings card / CLI /
/// agent verbs) writes this state. `has_backend` therefore stays
/// applet-only so registry override sync never merges row keys
/// into these models.
pub const SURFACE_BACKEND_MODULES: &[&str] = &[
    "sound",
    "power",
    "notifications",
    "devices",
    // Shell-next18: update/recovery, apps/defaults,
    // display/graphics, accounts/sign-in.
    "update",
    "apps",
    "display",
    "accounts",
    // Shell-next19: personalization, network/internet,
    // time/language, privacy/security.
    "personalization",
    "network",
    "time_language",
    "privacy_security",
    // Shell-next20: gaming, accessibility, multitasking, input.
    "gaming",
    "accessibility",
    "multitasking",
    "input",
    // Shell-next21: storage model plus the six grouped-surface
    // extras files (fonts/colour/speech/remote/storage/
    // advanced). The grouped applet models themselves keep
    // their existing applet backend files above.
    "storage",
    "fonts_text",
    "colour_effects",
    "speech_typing",
    "remote_casting",
    "storage_maintenance",
    "advanced_system",
    // Shell-next22 non-Settings panels: widgets board,
    // clipboard history, emoji picker, snipping tool.
    "widgets_board",
    "clipboard_panel",
    "emoji_picker",
    "snip_tool",
    // Shell-next23 dedicated panels: task-view overview,
    // quick-settings tile edit, share sheet, lock greeter.
    "taskview_overview",
    "quickedit_tiles",
    "share_sheet",
    "lock_greeter",
    // Shell-next24 depth panels: print queue, flyout,
    // desktop context-menu/arrangement, OOBE first-run.
    "print_queue_depth",
    "flyout_depth",
    "desktop_menu_depth",
    "oobe_depth",
    // Shell-next25 depth panels: Start recommendations,
    // taskbar overflow, notification grouping, search providers.
    "start_recommendations_depth",
    "tray_overflow_depth",
    "notification_grouping_depth",
    "search_provider_depth",
    // Shell-next26 panels.
    "session_power_depth",
    "window_rules_depth",
    "input_method_depth",
    "shell_layout_backup",
    "kiosk_assigned_access",
    "shell_diagnostics_depth",
    "accessibility_shortcuts_depth",
    // Shell-next27 panels.
    "shell_extension_host",
    "host_leg_executor",
    "shell_state_repair",
    "shell_consistency_audit",
    "shell_perf_budget",
    "guest_session_depth",
];

pub fn has_surface_backend(module: &str) -> bool {
    SURFACE_BACKEND_MODULES.contains(&module)
}

fn has_state_backend(module: &str) -> bool {
    has_backend(module) || has_surface_backend(module)
}

/// Where backend files live. Injectable so tests never touch
/// the real config home.
#[derive(Clone, Debug)]
pub struct BackendRoots {
    /// `<settings file dir>/applets` — per-module state files.
    pub state_dir: PathBuf,
    /// XDG config home — external syncs (environment.d,
    /// fontconfig, systemd user units) live under here.
    pub config_home: PathBuf,
}

pub fn default_roots() -> BackendRoots {
    let settings_path = settings::Settings::file_path();
    let state_dir = settings_path
        .parent()
        .map(|p| p.join("applets"))
        .unwrap_or_else(|| PathBuf::from("applets"));
    // XDG spec: a relative XDG_CONFIG_HOME must be ignored, or
    // external syncs would land relative to the process cwd.
    let config_home = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| settings::home_dir().join(".config"));
    BackendRoots {
        state_dir,
        config_home,
    }
}

const MAX_STATE_BYTES: u64 = 1024 * 1024;

// ------------------------------------------------------------ guarded IO

/// Refuse when any existing component of `dir` is a symlink or
/// not a directory, so a planted link cannot redirect backend
/// writes out of the config tree. Missing components are fine
/// (created later, then re-checked by the caller path).
fn refuse_symlinked_components(dir: &Path) -> Result<(), String> {
    let mut cur = PathBuf::new();
    for comp in dir.components() {
        // A `..` component resolves through whatever precedes
        // it, so it can walk out of the intended tree even
        // when every named component is a plain directory.
        if comp == std::path::Component::ParentDir {
            return Err(format!(
                "{} contains a parent-directory component; refusing",
                dir.display()
            ));
        }
        cur.push(comp.as_os_str());
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                if md.file_type().is_symlink() {
                    return Err(format!("{} is a symlink; refusing", cur.display()));
                }
                if !md.is_dir() {
                    return Err(format!("{} is not a directory; refusing", cur.display()));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("could not stat {}: {e}", cur.display())),
        }
    }
    Ok(())
}

/// Bounded regular-file read: a fifo/device/symlink at the path
/// is refused, never opened-and-blocked-on or followed.
pub(crate) fn read_bounded_regular(path: &Path) -> Result<Option<String>, String> {
    use std::io::Read;
    match std::fs::symlink_metadata(path) {
        Ok(md) => {
            if md.file_type().is_symlink() {
                return Err(format!(
                    "{} is a symlink; refusing to read it",
                    path.display()
                ));
            }
            if !md.is_file() {
                return Err(format!(
                    "{} is not a regular file; refusing",
                    path.display()
                ));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("could not stat {}: {e}", path.display())),
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW|O_NONBLOCK: even if the path was swapped
        // for a symlink or fifo after the stat, the open
        // refuses the link and cannot block. Values are
        // platform-specific (Linux vs macOS/BSD), mirroring
        // crabby-compat's open_no_follow.
        #[cfg(target_os = "linux")]
        const FLAGS: i32 = 0o400000 | 0o4000; // O_NOFOLLOW | O_NONBLOCK
        #[cfg(not(target_os = "linux"))]
        const FLAGS: i32 = 0x0100 | 0x0004; // O_NOFOLLOW | O_NONBLOCK
        opts.custom_flags(FLAGS);
    }
    let mut f = opts
        .open(path)
        .map_err(|e| format!("could not open {}: {e}", path.display()))?;
    let md = f
        .metadata()
        .map_err(|e| format!("could not stat {}: {e}", path.display()))?;
    if !md.is_file() {
        return Err(format!(
            "{} is not a regular file; refusing",
            path.display()
        ));
    }
    let mut buf = Vec::new();
    f.by_ref()
        .take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_STATE_BYTES {
        return Err(format!(
            "{} exceeds {MAX_STATE_BYTES} bytes; refusing whole",
            path.display()
        ));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| format!("{} is not valid UTF-8; refusing", path.display()))
}

/// Atomic owner-only write: parent components must be plain
/// directories, an existing symlink target is refused, the temp
/// file is `create_new` 0600 beside the target, then renamed.
pub(crate) fn write_atomic_0600(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    refuse_symlinked_components(dir)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    refuse_symlinked_components(dir)?;
    if let Ok(md) = std::fs::symlink_metadata(path) {
        if md.file_type().is_symlink() {
            return Err(format!(
                "{} is a symlink; refusing to write through it",
                path.display()
            ));
        }
        if !md.is_file() {
            return Err(format!(
                "{} is not a regular file; refusing",
                path.display()
            ));
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(
        ".{}.tmp-{}-{nonce}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let write_tmp = |tmp: &Path| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    };
    if let Err(e) = write_tmp(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("could not write {}: {e}", tmp.display()));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not rename onto {}: {e}", path.display())
    })
}

/// Guarded removal for stale generated files (scheduler units,
/// empty fontconfig conf): only a plain regular file is removed;
/// a symlink or anything else is left alone and reported.
pub(crate) fn remove_regular(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(md) if md.is_file() && !md.file_type().is_symlink() => std::fs::remove_file(path)
            .map(|()| true)
            .map_err(|e| format!("could not remove {}: {e}", path.display())),
        Ok(_) => Err(format!(
            "{} is not a plain regular file; leaving it alone",
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("could not stat {}: {e}", path.display())),
    }
}

// ------------------------------------------------------------ model text

fn default_text(module: &str) -> Option<String> {
    Some(match module {
        "advanced" => settings_env::EnvSettings::default().to_text(),
        "scheduler" => settings_scheduler::SchedulerSettings::default().to_text(),
        "optimize" => settings_optimize::OptimizeSettings::default().to_text(),
        "troubleshooting" => settings_troubleshoot::TroubleshootSettings::default().to_text(),
        "storage_spaces" => settings_storage_spaces::StorageSpacesSettings::default().to_text(),
        "policy" => settings_policy::PolicySettings::default().to_text(),
        "config_editor" => settings_config_editor::ConfigEditorSettings::default().to_text(),
        "color" => settings_color::ColorSettings::default().to_text(),
        "fonts" => settings_fonts::FontsSettings::default().to_text(),
        "charmap" => settings_charmap::CharmapSettings::default().to_text(),
        "remote" => settings_remote::RemoteSettings::default().to_text(),
        "power_plans" => settings_power_plans::PowerPlanSet::default().to_text(),
        "phone_modem" => settings_phone_modem::PhoneModemSettings::default().to_text(),
        "family" => settings_family::FamilySettings::default().to_text(),
        "explorer_options" => settings_explorer_options::ExplorerSettings::default().to_text(),
        "speech" => settings_speech::SpeechSettings::default().to_text(),
        "sound" => settings_sound::SoundSettings::default().to_config_text(),
        "power" => settings_power::PowerSettings::default().to_text(),
        "notifications" => {
            settings_notifications::NotificationsSettings::default().to_config_text()
        }
        "devices" => settings_devices::DevicesConfig::default().to_text(),
        "update" => crate::shell_surfaces::UpdateState::default().to_text(),
        "apps" => crate::shell_surfaces::AppsState::default().to_text(),
        "display" => crate::shell_surfaces::DisplayState::default().to_text(),
        "accounts" => crate::shell_surfaces::AccountsState::default().to_text(),
        "personalization" => crate::shell_surfaces::PersonalizationState::default().to_text(),
        "network" => crate::shell_surfaces::NetworkState::default().to_text(),
        "time_language" => crate::shell_surfaces::TimeLanguageState::default().to_text(),
        "privacy_security" => crate::shell_surfaces::PrivacyState::default().to_text(),
        "gaming" => crate::shell_surfaces::GamingState::default().to_text(),
        "accessibility" => crate::shell_surfaces::AccessibilityState::default().to_text(),
        "multitasking" => crate::shell_surfaces::MultitaskingState::default().to_text(),
        "input" => crate::shell_surfaces::InputState::default().to_text(),
        "storage" => {
            crate::settings_storage::StorageSettings::defaults_for_home(&settings::home_dir())
                .to_text()
        }
        "fonts_text" => crate::shell_surfaces::FontsTextState::default().to_text(),
        "colour_effects" => crate::shell_surfaces::ColourState::default().to_text(),
        "speech_typing" => crate::shell_surfaces::SpeechTypingState::default().to_text(),
        "remote_casting" => crate::shell_surfaces::RemoteCastingState::default().to_text(),
        "storage_maintenance" => {
            crate::shell_surfaces::StorageMaintenanceState::default().to_text()
        }
        "advanced_system" => crate::shell_surfaces::AdvancedSystemState::default().to_text(),
        "widgets_board" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Widgets)
                .to_text_for(crate::shell_panels::PanelKind::Widgets)
        }
        "clipboard_panel" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Clipboard)
                .to_text_for(crate::shell_panels::PanelKind::Clipboard)
        }
        "emoji_picker" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Emoji)
                .to_text_for(crate::shell_panels::PanelKind::Emoji)
        }
        "snip_tool" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Snip)
                .to_text_for(crate::shell_panels::PanelKind::Snip)
        }
        "taskview_overview" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::TaskView)
                .to_text_for(crate::shell_panels::PanelKind::TaskView)
        }
        "quickedit_tiles" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::QuickEdit)
                .to_text_for(crate::shell_panels::PanelKind::QuickEdit)
        }
        "share_sheet" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Share)
                .to_text_for(crate::shell_panels::PanelKind::Share)
        }
        "lock_greeter" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Greeter)
                .to_text_for(crate::shell_panels::PanelKind::Greeter)
        }
        "print_queue_depth" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::PrintQueue)
                .to_text_for(crate::shell_panels::PanelKind::PrintQueue)
        }
        "flyout_depth" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Flyout)
                .to_text_for(crate::shell_panels::PanelKind::Flyout)
        }
        "desktop_menu_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::DesktopMenu,
        )
        .to_text_for(crate::shell_panels::PanelKind::DesktopMenu),
        "oobe_depth" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Oobe)
                .to_text_for(crate::shell_panels::PanelKind::Oobe)
        }
        "start_recommendations_depth" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::StartRecs)
                .to_text_for(crate::shell_panels::PanelKind::StartRecs)
        }
        "tray_overflow_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::TrayOverflow,
        )
        .to_text_for(crate::shell_panels::PanelKind::TrayOverflow),
        "notification_grouping_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::NotifGroups,
        )
        .to_text_for(crate::shell_panels::PanelKind::NotifGroups),
        "search_provider_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::SearchProviders,
        )
        .to_text_for(crate::shell_panels::PanelKind::SearchProviders),
        "session_power_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::SessionPower,
        )
        .to_text_for(crate::shell_panels::PanelKind::SessionPower),
        "window_rules_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::WindowRules,
        )
        .to_text_for(crate::shell_panels::PanelKind::WindowRules),
        "input_method_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::InputMethod,
        )
        .to_text_for(crate::shell_panels::PanelKind::InputMethod),
        "shell_layout_backup" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::LayoutBackup,
        )
        .to_text_for(crate::shell_panels::PanelKind::LayoutBackup),
        "kiosk_assigned_access" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Kiosk)
                .to_text_for(crate::shell_panels::PanelKind::Kiosk)
        }
        "shell_diagnostics_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::Diagnostics,
        )
        .to_text_for(crate::shell_panels::PanelKind::Diagnostics),
        "accessibility_shortcuts_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::A11yShortcuts,
        )
        .to_text_for(crate::shell_panels::PanelKind::A11yShortcuts),
        "shell_extension_host" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::Extensions)
                .to_text_for(crate::shell_panels::PanelKind::Extensions)
        }
        "host_leg_executor" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::HostLegs)
                .to_text_for(crate::shell_panels::PanelKind::HostLegs)
        }
        "shell_state_repair" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::StateRepair,
        )
        .to_text_for(crate::shell_panels::PanelKind::StateRepair),
        "shell_consistency_audit" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::Consistency,
        )
        .to_text_for(crate::shell_panels::PanelKind::Consistency),
        "shell_perf_budget" => {
            crate::shell_panels::PanelState::default_for(crate::shell_panels::PanelKind::PerfBudget)
                .to_text_for(crate::shell_panels::PanelKind::PerfBudget)
        }
        "guest_session_depth" => crate::shell_panels::PanelState::default_for(
            crate::shell_panels::PanelKind::GuestSession,
        )
        .to_text_for(crate::shell_panels::PanelKind::GuestSession),
        _ => return None,
    })
}

/// Parse through the module's own parser and re-serialize:
/// the canonical text the backend persists. Returns the
/// canonical text plus how many input lines the parser dropped.
fn canonical_text(module: &str, text: &str) -> Result<(String, usize), String> {
    macro_rules! plain {
        ($t:ty) => {{
            let s = <$t>::from_text(text);
            (s.to_text(), 0)
        }};
    }
    macro_rules! counted {
        ($t:ty) => {{
            let (s, skipped) = <$t>::from_text(text).map_err(|e| format!("{e:?}"))?;
            (s.to_text(), skipped)
        }};
    }
    Ok(match module {
        "advanced" => plain!(settings_env::EnvSettings),
        "scheduler" => plain!(settings_scheduler::SchedulerSettings),
        "optimize" => plain!(settings_optimize::OptimizeSettings),
        "troubleshooting" => plain!(settings_troubleshoot::TroubleshootSettings),
        "storage_spaces" => plain!(settings_storage_spaces::StorageSpacesSettings),
        "policy" => plain!(settings_policy::PolicySettings),
        "config_editor" => plain!(settings_config_editor::ConfigEditorSettings),
        "color" => counted!(settings_color::ColorSettings),
        "fonts" => plain!(settings_fonts::FontsSettings),
        "charmap" => {
            let s =
                settings_charmap::CharmapSettings::from_text(text).map_err(|e| format!("{e:?}"))?;
            (s.to_text(), 0)
        }
        "remote" => counted!(settings_remote::RemoteSettings),
        "power_plans" => counted!(settings_power_plans::PowerPlanSet),
        "phone_modem" => counted!(settings_phone_modem::PhoneModemSettings),
        "family" => counted!(settings_family::FamilySettings),
        "explorer_options" => counted!(settings_explorer_options::ExplorerSettings),
        "speech" => counted!(settings_speech::SpeechSettings),
        // Shell-next17 surfaces: strict parsers, validation
        // errors refuse (bounds never silently clamp on write).
        "sound" => {
            let s = settings_sound::SoundSettings::from_config_text(text)
                .map_err(|errs| format!("sound state refused: {errs:?}"))?;
            let errors = s.validate(&[]);
            if !errors.is_empty() {
                return Err(format!("sound state refused: {errors:?}"));
            }
            (s.to_config_text(), 0)
        }
        "power" => {
            // PowerSettings::parse is lenient (hand-edited files
            // fall back); the backend is strict: every line must
            // be a known key=value and validation errors refuse,
            // so corrupt state is never silently reset.
            let s = settings_power::PowerSettings::parse(text);
            let canonical = s.to_text();
            let known: std::collections::BTreeSet<&str> = canonical
                .lines()
                .filter_map(|l| l.split_once('=').map(|(k, _)| k.trim()))
                .collect();
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((key, _)) = line.split_once('=') else {
                    return Err(format!("power state refused: malformed line {line:?}"));
                };
                // Repeated wake_timer / app_policy rows are in
                // the canonical key set whenever they parse.
                let key = key.trim();
                if !known.contains(key) {
                    return Err(format!("power state refused: unknown key {key:?}"));
                }
            }
            if s.has_errors() {
                let errors: Vec<String> = s
                    .validate()
                    .into_iter()
                    .filter(|i| i.severity == settings_power::IssueSeverity::Error)
                    .map(|i| format!("{}: {}", i.field, i.message))
                    .collect();
                return Err(format!("power state refused: {}", errors.join("; ")));
            }
            (canonical, 0)
        }
        "notifications" => {
            let s = settings_notifications::NotificationsSettings::from_config_text(text)
                .map_err(|errs| format!("notifications state refused: {errs:?}"))?;
            let errors = s.validate();
            if !errors.is_empty() {
                return Err(format!("notifications state refused: {errors:?}"));
            }
            (s.to_config_text(), 0)
        }
        "devices" => {
            let s = settings_devices::DevicesConfig::parse_checked(text)
                .map_err(|errs| format!("devices state refused: {errs:?}"))?;
            let report = s.validate();
            if !report.is_valid() {
                return Err(format!("devices state refused: {:?}", report.errors));
            }
            (s.to_text(), 0)
        }
        // Shell-next18 surfaces: strict shared-state parsers;
        // bounds and credential-shaped keys refuse.
        "update" => (
            crate::shell_surfaces::UpdateState::parse_checked(text)?.to_text(),
            0,
        ),
        "apps" => (
            crate::shell_surfaces::AppsState::parse_checked(text)?.to_text(),
            0,
        ),
        "display" => (
            crate::shell_surfaces::DisplayState::parse_checked(text)?.to_text(),
            0,
        ),
        "accounts" => (
            crate::shell_surfaces::AccountsState::parse_checked(text)?.to_text(),
            0,
        ),
        // Shell-next19 surfaces: strict shared-state parsers;
        // bounds and credential-shaped keys refuse.
        "personalization" => (
            crate::shell_surfaces::PersonalizationState::parse_checked(text)?.to_text(),
            0,
        ),
        "network" => (
            crate::shell_surfaces::NetworkState::parse_checked(text)?.to_text(),
            0,
        ),
        "time_language" => (
            crate::shell_surfaces::TimeLanguageState::parse_checked(text)?.to_text(),
            0,
        ),
        "privacy_security" => (
            crate::shell_surfaces::PrivacyState::parse_checked(text)?.to_text(),
            0,
        ),
        // Shell-next20 surfaces: strict shared-state parsers;
        // bounds and credential-shaped keys refuse.
        "gaming" => (
            crate::shell_surfaces::GamingState::parse_checked(text)?.to_text(),
            0,
        ),
        "accessibility" => (
            crate::shell_surfaces::AccessibilityState::parse_checked(text)?.to_text(),
            0,
        ),
        "multitasking" => (
            crate::shell_surfaces::MultitaskingState::parse_checked(text)?.to_text(),
            0,
        ),
        "input" => (
            crate::shell_surfaces::InputState::parse_checked(text)?.to_text(),
            0,
        ),
        // Shell-next21: storage model (strict shared parser in
        // shell_surfaces) plus grouped-surface extras files.
        "storage" => (crate::shell_surfaces::storage_canon21(text)?, 0),
        "fonts_text" => (
            crate::shell_surfaces::FontsTextState::parse_checked(text)?.to_text(),
            0,
        ),
        "colour_effects" => (
            crate::shell_surfaces::ColourState::parse_checked(text)?.to_text(),
            0,
        ),
        "speech_typing" => (
            crate::shell_surfaces::SpeechTypingState::parse_checked(text)?.to_text(),
            0,
        ),
        "remote_casting" => (
            crate::shell_surfaces::RemoteCastingState::parse_checked(text)?.to_text(),
            0,
        ),
        "storage_maintenance" => (
            crate::shell_surfaces::StorageMaintenanceState::parse_checked(text)?.to_text(),
            0,
        ),
        "advanced_system" => (
            crate::shell_surfaces::AdvancedSystemState::parse_checked(text)?.to_text(),
            0,
        ),
        // Shell-next22 panels: strict shared-state parsers.
        "widgets_board" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Widgets,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Widgets),
            0,
        ),
        "clipboard_panel" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Clipboard,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Clipboard),
            0,
        ),
        "emoji_picker" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Emoji,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Emoji),
            0,
        ),
        "snip_tool" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Snip,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Snip),
            0,
        ),
        // Shell-next23 panels: strict shared-state parsers.
        "taskview_overview" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::TaskView,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::TaskView),
            0,
        ),
        "quickedit_tiles" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::QuickEdit,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::QuickEdit),
            0,
        ),
        "share_sheet" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Share,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Share),
            0,
        ),
        "lock_greeter" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Greeter,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Greeter),
            0,
        ),
        "print_queue_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::PrintQueue,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::PrintQueue),
            0,
        ),
        "flyout_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Flyout,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Flyout),
            0,
        ),
        "desktop_menu_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::DesktopMenu,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::DesktopMenu),
            0,
        ),
        "oobe_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Oobe,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Oobe),
            0,
        ),
        "start_recommendations_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::StartRecs,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::StartRecs),
            0,
        ),
        "tray_overflow_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::TrayOverflow,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::TrayOverflow),
            0,
        ),
        "notification_grouping_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::NotifGroups,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::NotifGroups),
            0,
        ),
        "search_provider_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::SearchProviders,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::SearchProviders),
            0,
        ),
        "session_power_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::SessionPower,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::SessionPower),
            0,
        ),
        "window_rules_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::WindowRules,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::WindowRules),
            0,
        ),
        "input_method_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::InputMethod,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::InputMethod),
            0,
        ),
        "shell_layout_backup" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::LayoutBackup,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::LayoutBackup),
            0,
        ),
        "kiosk_assigned_access" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Kiosk,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Kiosk),
            0,
        ),
        "shell_diagnostics_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Diagnostics,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Diagnostics),
            0,
        ),
        "accessibility_shortcuts_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::A11yShortcuts,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::A11yShortcuts),
            0,
        ),
        "shell_extension_host" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Extensions,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Extensions),
            0,
        ),
        "host_leg_executor" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::HostLegs,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::HostLegs),
            0,
        ),
        "shell_state_repair" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::StateRepair,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::StateRepair),
            0,
        ),
        "shell_consistency_audit" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::Consistency,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::Consistency),
            0,
        ),
        "shell_perf_budget" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::PerfBudget,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::PerfBudget),
            0,
        ),
        "guest_session_depth" => (
            crate::shell_panels::PanelState::parse_checked(
                crate::shell_panels::PanelKind::GuestSession,
                text,
            )?
            .to_text_for(crate::shell_panels::PanelKind::GuestSession),
            0,
        ),
        _ => return Err(format!("{module} has no applet backend")),
    })
}

pub fn state_file(roots: &BackendRoots, module: &str) -> PathBuf {
    roots.state_dir.join(format!("{module}.txt"))
}

/// Canonical backend state text, when a state file exists and
/// parses. Missing/corrupt/hostile state reads as `None` (the
/// panel falls back to model defaults + overrides; a corrupt
/// file is never silently treated as authoritative).
pub fn load_state_text(roots: &BackendRoots, module: &str) -> Option<String> {
    if !has_state_backend(module) {
        return None;
    }
    let text = read_bounded_regular(&state_file(roots, module)).ok()??;
    canonical_text(module, &text).ok().map(|(c, _)| c)
}

/// Persist a whole module state text through the same guarded
/// path as `sync_module`: canonicalize through the module
/// parser (corrupt input refuses, never overwrites), atomic
/// 0600 write, then external-consumer sync. Shared surfaces
/// (family/policy) that edit structured state use this instead
/// of key-merge overrides, which cannot remove entries.
pub fn write_state_text(
    roots: &BackendRoots,
    module: &str,
    text: &str,
) -> Result<SyncReport, String> {
    if !has_state_backend(module) {
        return Err(format!("{module} has no applet backend"));
    }
    let (canonical, skipped) = canonical_text(module, text)?;
    let mut report = SyncReport {
        state_file: state_file(roots, module),
        merged: 1,
        unmerged: 0,
        skipped_lines: skipped,
        ..Default::default()
    };
    write_atomic_0600(&report.state_file, &format!("{canonical}\n"))?;
    match module {
        "advanced" => sync_env(roots, &canonical, &mut report)?,
        "fonts" => sync_fonts(roots, &canonical, &mut report)?,
        "scheduler" => sync_scheduler(roots, &canonical, &mut report)?,
        "color" => report
            .notes
            .push("color assignments persist in backend state; colord is not driven".into()),
        _ => crate::settings_applet_consumers::sync_consumers(
            roots,
            module,
            &canonical,
            &mut report,
        )?,
    }
    Ok(report)
}

/// Scalar `key=value` pairs from the canonical backend state,
/// for the registry row overlay.
pub fn state_scalars(roots: &BackendRoots, module: &str) -> Vec<(String, String)> {
    let Some(text) = load_state_text(roots, module) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.to_string()))
        .collect()
}

// ------------------------------------------------------------ sync

#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub state_file: PathBuf,
    /// External-consumer files actually written/removed.
    pub external: Vec<PathBuf>,
    pub notes: Vec<String>,
    /// Overrides merged into the canonical backend state.
    pub merged: usize,
    /// Overrides the model parser would not accept; they stay
    /// stored-only in the settings file.
    pub unmerged: usize,
    /// Lines the module parser dropped from the merged text.
    pub skipped_lines: usize,
}

impl SyncReport {
    /// Honest one-line suffix for the apply status.
    pub fn suffix(&self) -> String {
        let mut s = format!("backend state applied to {}", self.state_file.display());
        for p in &self.external {
            s.push_str(&format!("; synced {}", p.display()));
        }
        if self.unmerged > 0 {
            s.push_str(&format!(
                "; {} override(s) not accepted by the model stay stored-only",
                self.unmerged
            ));
        }
        for n in &self.notes {
            s.push_str(&format!("; {n}"));
        }
        s
    }
}

/// Merge confirmed overrides (native key -> stored value) into
/// the module's backend state, validate through the module
/// parser, persist atomically, and sync external consumers.
pub fn sync_module(
    roots: &BackendRoots,
    module: &str,
    overrides: &[(String, String)],
) -> Result<SyncReport, String> {
    if !has_backend(module) {
        return Err(format!("{module} has no applet backend"));
    }
    let base = load_state_text(roots, module)
        .or_else(|| default_text(module))
        .ok_or_else(|| format!("{module} has no applet backend"))?;
    let mut lines: Vec<String> = base.lines().map(str::to_string).collect();
    let mut merged_keys: Vec<String> = Vec::new();
    for (key, value) in overrides {
        if key.contains('=') || key.contains('\n') || value.contains('\n') {
            continue;
        }
        let pos = lines
            .iter()
            .position(|l| l.split_once('=').map(|(k, _)| k.trim()) == Some(key.as_str()));
        // Toggle overrides store on/off; model text stores
        // true/false. Translate only when the existing line is
        // a boolean line, never guess for other kinds.
        let translated = match (pos, value.as_str()) {
            (Some(i), "on") if lines[i].ends_with("=true") || lines[i].ends_with("=false") => {
                "true".to_string()
            }
            (Some(i), "off") if lines[i].ends_with("=true") || lines[i].ends_with("=false") => {
                "false".to_string()
            }
            _ => value.clone(),
        };
        match pos {
            Some(i) => lines[i] = format!("{key}={translated}"),
            None => lines.push(format!("{key}={translated}")),
        }
        merged_keys.push(key.clone());
    }
    let (canonical, skipped) = canonical_text(module, &lines.join("\n"))?;
    let canonical_keys: Vec<&str> = canonical
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k.trim()))
        .collect();
    let merged = merged_keys
        .iter()
        .filter(|k| canonical_keys.contains(&k.as_str()))
        .count();
    let mut report = SyncReport {
        state_file: state_file(roots, module),
        merged,
        unmerged: overrides.len() - merged,
        skipped_lines: skipped,
        ..Default::default()
    };
    write_atomic_0600(&report.state_file, &format!("{canonical}\n"))?;
    match module {
        "advanced" => sync_env(roots, &canonical, &mut report)?,
        "fonts" => sync_fonts(roots, &canonical, &mut report)?,
        "scheduler" => sync_scheduler(roots, &canonical, &mut report)?,
        "color" => report
            .notes
            .push("color assignments persist in backend state; colord is not driven".into()),
        _ => crate::settings_applet_consumers::sync_consumers(
            roots,
            module,
            &canonical,
            &mut report,
        )?,
    }
    Ok(report)
}

// ------------------------------------------------------------ external syncs

fn sync_env(roots: &BackendRoots, canonical: &str, report: &mut SyncReport) -> Result<(), String> {
    let settings = settings_env::EnvSettings::from_text(canonical);
    let mut out = String::from(
        "# Generated by CrabbyFiles Settings (Advanced / environment).\n\
         # User-scope variables for the systemd user session.\n",
    );
    let mut refused = 0usize;
    for v in &settings.set.user {
        if !settings_env::valid_name(&v.name)
            || v.value.contains('\n')
            || v.value.contains('\r')
            || v.value.contains('\0')
        {
            refused += 1;
            continue;
        }
        // environment.d: quote when the value needs it; systemd
        // expands $VAR inside double quotes, so escape $ and ".
        if v.value.is_empty()
            || v.value
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '#' | '"' | '\'' | '$' | '\\'))
        {
            let q = v
                .value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "$$");
            out.push_str(&format!("{}=\"{q}\"\n", v.name));
        } else {
            out.push_str(&format!("{}={}\n", v.name, v.value));
        }
    }
    let path = roots
        .config_home
        .join("environment.d")
        .join("50-crabby.conf");
    write_atomic_0600(&path, &out)?;
    report.external.push(path);
    if !settings.set.system.is_empty() {
        report.notes.push(format!(
            "{} system-scope variable(s) not written (needs admin); user scope synced",
            settings.set.system.len()
        ));
    }
    if refused > 0 {
        report.notes.push(format!(
            "{refused} variable(s) refused for environment.d (unsafe value)"
        ));
    }
    report
        .notes
        .push("takes effect at next login (systemd user session)".into());
    Ok(())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn sync_fonts(
    roots: &BackendRoots,
    canonical: &str,
    report: &mut SyncReport,
) -> Result<(), String> {
    let settings = settings_fonts::FontsSettings::from_text(canonical);
    let mut hidden: Vec<String> = settings
        .inventory
        .faces
        .iter()
        .filter(|f| !f.enabled)
        .map(|f| f.family.clone())
        .collect();
    hidden.sort();
    hidden.dedup();
    let path = roots
        .config_home
        .join("fontconfig")
        .join("conf.d")
        .join("50-crabby-hidden.conf");
    if hidden.is_empty() {
        if remove_regular(&path)? {
            report.external.push(path);
            report
                .notes
                .push("no hidden fonts; fontconfig hide conf removed".into());
        }
        return Ok(());
    }
    let mut out = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"fonts.dtd\">\n\
         <!-- Generated by CrabbyFiles Settings (Fonts): hidden families. -->\n<fontconfig>\n",
    );
    for family in &hidden {
        out.push_str(&format!(
            "  <selectfont><rejectfont><pattern><patelt name=\"family\"><string>{}</string></patelt></pattern></rejectfont></selectfont>\n",
            xml_escape(family)
        ));
    }
    out.push_str("</fontconfig>\n");
    write_atomic_0600(&path, &out)?;
    report.external.push(path);
    report.notes.push(format!(
        "{} hidden famil{} rejected via fontconfig",
        hidden.len(),
        if hidden.len() == 1 { "y" } else { "ies" }
    ));
    Ok(())
}

fn systemd_quote(arg: &str) -> String {
    // systemd ExecStart: % is a specifier introducer; quote
    // arguments containing whitespace or quotes.
    let arg = arg.replace('%', "%%");
    if arg.is_empty()
        || arg
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
    {
        format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        arg
    }
}

fn on_calendar(trigger: settings_scheduler::Trigger) -> Option<String> {
    use settings_scheduler::Trigger;
    Some(match trigger {
        Trigger::Daily { hour, min } => format!("*-*-* {hour:02}:{min:02}:00"),
        Trigger::Weekly { days, hour, min } => {
            const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            let list: Vec<&str> = (0..7)
                .filter(|d| days & (1 << d) != 0)
                .map(|d| NAMES[d])
                .collect();
            if list.is_empty() {
                return None;
            }
            format!("{} *-*-* {hour:02}:{min:02}:00", list.join(","))
        }
        Trigger::Monthly { day, hour, min } => format!("*-*-{day:02} {hour:02}:{min:02}:00"),
        Trigger::Interval { .. } | Trigger::AtLogon | Trigger::AtBoot => return None,
    })
}

fn sync_scheduler(
    roots: &BackendRoots,
    canonical: &str,
    report: &mut SyncReport,
) -> Result<(), String> {
    use settings_scheduler::{MissedPolicy, Trigger};
    let settings = settings_scheduler::SchedulerSettings::from_text(canonical);
    let unit_dir = roots.config_home.join("systemd").join("user");
    let mut desired: Vec<String> = Vec::new();
    if settings.scheduler.enabled {
        for task in settings.scheduler.tasks.iter().filter(|t| t.enabled) {
            if !settings_scheduler::valid_task_id(&task.id)
                || !settings_scheduler::valid_program(&task.program)
            {
                report
                    .notes
                    .push(format!("task {} refused (invalid id/program)", task.id));
                continue;
            }
            let base = format!("crabby-task-{}", task.id);
            let exec = std::iter::once(task.program.as_str())
                .chain(task.args.iter().map(String::as_str))
                .map(systemd_quote)
                .collect::<Vec<_>>()
                .join(" ");
            let service = format!(
                "# Generated by CrabbyFiles Settings (Task Scheduler).\n\
                 [Unit]\nDescription=CrabbyFiles task: {}\n\n\
                 [Service]\nType=oneshot\nExecStart={exec}\n",
                task.name.replace('\n', " ")
            );
            let service_path = unit_dir.join(format!("{base}.service"));
            write_atomic_0600(&service_path, &service)?;
            report.external.push(service_path);
            desired.push(format!("{base}.service"));
            let timer_body = match task.trigger {
                Trigger::AtLogon => None,
                Trigger::AtBoot => Some("[Timer]\nOnBootSec=1min\n".to_string()),
                Trigger::Interval { minutes, .. } => Some(format!(
                    "[Timer]\nOnBootSec=1min\nOnUnitActiveSec={minutes}min\n"
                )),
                t => on_calendar(t).map(|cal| {
                    let persistent = if task.missed == MissedPolicy::RunOnce {
                        "Persistent=true\n"
                    } else {
                        ""
                    };
                    format!("[Timer]\nOnCalendar={cal}\n{persistent}")
                }),
            };
            match timer_body {
                Some(body) => {
                    let timer = format!(
                        "# Generated by CrabbyFiles Settings (Task Scheduler).\n\
                         [Unit]\nDescription=CrabbyFiles task timer: {}\n\n{body}\n\
                         [Install]\nWantedBy=timers.target\n",
                        task.name.replace('\n', " ")
                    );
                    let timer_path = unit_dir.join(format!("{base}.timer"));
                    write_atomic_0600(&timer_path, &timer)?;
                    report.external.push(timer_path);
                    desired.push(format!("{base}.timer"));
                }
                None => {
                    // AtLogon: the service itself is wanted by the
                    // user session target.
                    let service = format!(
                        "# Generated by CrabbyFiles Settings (Task Scheduler).\n\
                         [Unit]\nDescription=CrabbyFiles task: {}\n\n\
                         [Service]\nType=oneshot\nExecStart={exec}\n\n\
                         [Install]\nWantedBy=default.target\n",
                        task.name.replace('\n', " ")
                    );
                    let service_path = unit_dir.join(format!("{base}.service"));
                    write_atomic_0600(&service_path, &service)?;
                }
            }
        }
    }
    // Remove stale generated units (disabled/removed tasks, or
    // the scheduler master switch off). Only our own naming
    // pattern, only plain regular files.
    if let Ok(entries) = std::fs::read_dir(&unit_dir) {
        let mut names: Vec<String> = entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            let ours = name.starts_with("crabby-task-")
                && (name.ends_with(".timer") || name.ends_with(".service"));
            if ours && !desired.contains(&name) {
                let path = unit_dir.join(&name);
                match remove_regular(&path) {
                    Ok(true) => report.external.push(path),
                    Ok(false) => {}
                    Err(e) => report.notes.push(e),
                }
            }
        }
    }
    if !desired.is_empty() {
        report.notes.push(
            "units written, not enabled: run `systemctl --user daemon-reload` and \
             `systemctl --user enable --now <unit>` to activate"
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(tag: &str) -> BackendRoots {
        let base = std::env::temp_dir().join(format!(
            "crabby-appletbe-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        BackendRoots {
            state_dir: base.join("applets"),
            config_home: base.join("config"),
        }
    }

    #[test]
    fn every_backend_module_round_trips_default() {
        for module in APPLET_BACKEND_MODULES {
            let text = default_text(module).expect("default text");
            let (canonical, _) = canonical_text(module, &text).expect("canonical");
            let (again, _) = canonical_text(module, &canonical).expect("re-canonical");
            assert_eq!(canonical, again, "{module} canonical form must be stable");
        }
        assert!(!has_backend("graphics_diag"));
        assert!(!has_backend("display"));
        // Shell-next17 surface modules round-trip the same way
        // but stay out of the registry-override backend list.
        for module in SURFACE_BACKEND_MODULES {
            assert!(!has_backend(module), "{module} must not join registry sync");
            assert!(has_surface_backend(module));
            let text = default_text(module).expect("default text");
            let (canonical, _) = canonical_text(module, &text).expect("canonical");
            let (again, _) = canonical_text(module, &canonical).expect("re-canonical");
            assert_eq!(canonical, again, "{module} canonical form must be stable");
        }
        // Corrupt surface state refuses instead of resetting.
        assert!(canonical_text("sound", "master_volume_percent=999\n").is_err());
        assert!(canonical_text("power", "bogus.key=1\n").is_err());
        assert!(canonical_text("power", "not a line\n").is_err());
        assert!(canonical_text("notifications", "global.enabled=maybe\n").is_err());
        assert!(canonical_text("devices", "devices.bluetooth_scan_timeout_secs=9999\n").is_err());
        assert!(canonical_text("update", "update.check_interval_hours=999\n").is_err());
        assert!(canonical_text("apps", "slot.browser=ghost.app\n").is_err());
        assert!(canonical_text("display", "surface.text_size_pct=999\n").is_err());
        assert!(canonical_text("accounts", "signin.password=hunter2\n").is_err());
    }

    #[test]
    fn sync_persists_state_and_overlay_scalars() {
        let r = roots("state");
        let report =
            sync_module(&r, "fonts", &[("fonts.show_hidden".into(), "on".into())]).expect("sync");
        assert_eq!(report.merged, 1);
        assert_eq!(report.unmerged, 0);
        let scalars = state_scalars(&r, "fonts");
        assert!(scalars.contains(&("fonts.show_hidden".into(), "true".into())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&report.state_file)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn unaccepted_override_stays_stored_only_and_is_counted() {
        let r = roots("unmerged");
        let report =
            sync_module(&r, "fonts", &[("fonts.nonexistent".into(), "on".into())]).expect("sync");
        assert_eq!(report.merged, 0);
        assert_eq!(report.unmerged, 1);
        assert!(report.suffix().contains("stored-only"));
    }

    #[test]
    fn env_sync_writes_environment_d_user_scope_only() {
        let r = roots("env");
        // Seed state with user + system vars through the model.
        let mut s = settings_env::EnvSettings::default();
        s.set
            .set(settings_env::Scope::User, "CRABBY_TEST", "hello world")
            .unwrap();
        s.set
            .set(settings_env::Scope::System, "CRABBY_SYS", "nope")
            .unwrap();
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(&r, "advanced"), s.to_text()).unwrap();
        let report = sync_module(&r, "advanced", &[]).expect("sync");
        let conf = r.config_home.join("environment.d/50-crabby.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.contains("CRABBY_TEST=\"hello world\""), "{text}");
        assert!(!text.contains("CRABBY_SYS"), "{text}");
        assert!(report.notes.iter().any(|n| n.contains("system-scope")));
    }

    #[test]
    fn scheduler_sync_writes_units_and_removes_stale() {
        let r = roots("sched");
        let mut s = settings_scheduler::SchedulerSettings::default();
        s.scheduler
            .add(settings_scheduler::Task {
                id: "backup".into(),
                name: "Nightly backup".into(),
                program: "/usr/bin/crabby-backup".into(),
                args: vec!["--quiet".into()],
                trigger: settings_scheduler::Trigger::Daily { hour: 2, min: 30 },
                enabled: true,
                missed: settings_scheduler::MissedPolicy::RunOnce,
                last_run: None,
                last_result: None,
            })
            .unwrap();
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(&r, "scheduler"), s.to_text()).unwrap();
        // Stale unit from a removed task + a foreign unit.
        let unit_dir = r.config_home.join("systemd/user");
        std::fs::create_dir_all(&unit_dir).unwrap();
        std::fs::write(unit_dir.join("crabby-task-gone.timer"), "stale").unwrap();
        std::fs::write(unit_dir.join("other.timer"), "foreign").unwrap();
        let report = sync_module(&r, "scheduler", &[]).expect("sync");
        let timer = std::fs::read_to_string(unit_dir.join("crabby-task-backup.timer")).unwrap();
        assert!(timer.contains("OnCalendar=*-*-* 02:30:00"), "{timer}");
        assert!(timer.contains("Persistent=true"), "{timer}");
        let service = std::fs::read_to_string(unit_dir.join("crabby-task-backup.service")).unwrap();
        assert!(
            service.contains("ExecStart=/usr/bin/crabby-backup --quiet"),
            "{service}"
        );
        assert!(!unit_dir.join("crabby-task-gone.timer").exists());
        assert!(unit_dir.join("other.timer").exists());
        assert!(report.notes.iter().any(|n| n.contains("not enabled")));
    }

    #[test]
    fn fonts_sync_writes_and_removes_hide_conf() {
        let r = roots("fonts");
        let mut s = settings_fonts::FontsSettings::default();
        s.inventory
            .install(settings_fonts::FontFace {
                family: "Comic <Sans>".into(),
                style: "Regular".into(),
                weight: 400,
                format: settings_fonts::FontFormat::TrueType,
                source: settings_fonts::FontSource::System,
                enabled: false,
            })
            .unwrap();
        std::fs::create_dir_all(&r.state_dir).unwrap();
        std::fs::write(state_file(&r, "fonts"), s.to_text()).unwrap();
        sync_module(&r, "fonts", &[]).expect("sync");
        let conf = r
            .config_home
            .join("fontconfig/conf.d/50-crabby-hidden.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.contains("Comic &lt;Sans&gt;"), "{text}");
        // Unhide: back to defaults -> conf removed.
        std::fs::write(
            state_file(&r, "fonts"),
            settings_fonts::FontsSettings::default().to_text(),
        )
        .unwrap();
        sync_module(&r, "fonts", &[]).expect("sync2");
        assert!(!conf.exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_state_parent_and_target_refused_victim_intact() {
        let r = roots("symlink");
        let victim = r.state_dir.parent().unwrap().join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::create_dir_all(r.state_dir.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&victim, &r.state_dir).unwrap();
        let err = sync_module(&r, "fonts", &[]).expect_err("symlinked parent refused");
        assert!(err.contains("symlink"), "{err}");
        assert!(!victim.join("fonts.txt").exists());

        let r2 = roots("symlink2");
        std::fs::create_dir_all(&r2.state_dir).unwrap();
        let victim_file = r2.state_dir.parent().unwrap().join("victim.txt");
        std::fs::write(&victim_file, "keep me").unwrap();
        std::os::unix::fs::symlink(&victim_file, state_file(&r2, "fonts")).unwrap();
        assert!(load_state_text(&r2, "fonts").is_none());
        let err = sync_module(&r2, "fonts", &[]).expect_err("symlinked target refused");
        assert!(err.contains("symlink"), "{err}");
        assert_eq!(std::fs::read_to_string(&victim_file).unwrap(), "keep me");
    }

    #[cfg(unix)]
    #[test]
    fn fifo_state_file_refused_without_blocking() {
        let r = roots("fifo");
        std::fs::create_dir_all(&r.state_dir).unwrap();
        let path = state_file(&r, "fonts");
        let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        unsafe {
            assert_eq!(libc_mkfifo(c.as_ptr(), 0o600), 0);
        }
        assert!(load_state_text(&r, "fonts").is_none());
        assert!(sync_module(&r, "fonts", &[]).is_err());
    }

    #[test]
    fn parent_dir_component_in_root_refused() {
        let r = roots("parentdir");
        std::fs::create_dir_all(&r.state_dir).unwrap();
        let escaping = r.state_dir.join("..").join("applets");
        let err = refuse_symlinked_components(&escaping).expect_err(".. refused");
        assert!(err.contains("parent-directory"), "{err}");
        // The plain path itself is still accepted.
        refuse_symlinked_components(&r.state_dir).expect("plain dir ok");
    }

    #[cfg(unix)]
    extern "C" {
        #[link_name = "mkfifo"]
        fn libc_mkfifo(path: *const std::os::raw::c_char, mode: u32) -> i32;
    }
}

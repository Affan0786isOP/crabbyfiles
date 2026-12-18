//! First-boot wizard (OOBE) model: the setup a fresh Crabby
//! Linux home lands on, once per home.
//!
//! Replaces the old behaviour of opening the CrabbyFiles
//! migration wizard as the whole first-boot experience: this is
//! the OS-level wizard (appearance, default apps, privacy,
//! updates), and the file-manager migration stays available
//! inside CrabbyFiles. Pure model: choices in, a settings
//! snippet + apply plan out. The hook
//! (`packaging/distro/.../crabby-first-boot`) owns the
//! once-per-home marker and the `CRABBY_FIRST_BOOT=0` opt-out;
//! [`should_run`] is the same decision as testable code.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstBootStep {
    Welcome,
    Locale,
    Appearance,
    Defaults,
    Privacy,
    Updates,
    Done,
}

impl FirstBootStep {
    pub const ALL: [FirstBootStep; 7] = [
        FirstBootStep::Welcome,
        FirstBootStep::Locale,
        FirstBootStep::Appearance,
        FirstBootStep::Defaults,
        FirstBootStep::Privacy,
        FirstBootStep::Updates,
        FirstBootStep::Done,
    ];
    pub fn title(self) -> &'static str {
        match self {
            FirstBootStep::Welcome => "Welcome",
            FirstBootStep::Locale => "Language & region",
            FirstBootStep::Appearance => "Appearance",
            FirstBootStep::Defaults => "Default apps",
            FirstBootStep::Privacy => "Privacy",
            FirstBootStep::Updates => "Updates",
            FirstBootStep::Done => "Done",
        }
    }
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
    pub fn next(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }
    pub fn prev(self) -> Option<Self> {
        self.index().checked_sub(1).map(|i| Self::ALL[i])
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|s| {
                s.title().eq_ignore_ascii_case(name) || format!("{s:?}").eq_ignore_ascii_case(name)
            })
            .copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeChoice {
    Light,
    Dark,
    Glass,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::Light, ThemeChoice::Dark, ThemeChoice::Glass];
    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::Light => "Light",
            ThemeChoice::Dark => "Dark",
            ThemeChoice::Glass => "Glass",
        }
    }
    pub fn settings_value(self) -> &'static str {
        match self {
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
            ThemeChoice::Glass => "glass",
        }
    }
}

/// Accent choices (name, hex). Crab orange is the brand default.
pub const ACCENTS: [(&str, &str); 5] = [
    ("Crab orange", "#e85d26"),
    ("Ocean blue", "#2563eb"),
    ("Forest green", "#1f7a4d"),
    ("Plum", "#7c3aed"),
    ("Slate", "#475569"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    /// Ask before downloading; still no silent installs.
    Manual,
}

impl UpdateChannel {
    pub fn label(self) -> &'static str {
        match self {
            UpdateChannel::Stable => "Stable (notify, install on my say-so)",
            UpdateChannel::Manual => "Manual only (never check in the background)",
        }
    }
    pub fn settings_value(self) -> &'static str {
        match self {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Manual => "manual",
        }
    }
}

/// Marker path relative to `$XDG_CONFIG_HOME` (or `~/.config`).
/// Under `crabby/` so a persistent home keeps it and the wizard
/// runs once, as PERSISTENCE.md requires.
pub const DONE_MARKER: &str = "crabby/first-boot-done";

/// The hook's decision, as code: run unless the done marker
/// exists or the user opted out; `force` (manual re-run) wins
/// over the marker but never over an explicit opt-out.
pub fn should_run(done_marker_exists: bool, opt_out: bool, force: bool) -> bool {
    if opt_out {
        return false;
    }
    force || !done_marker_exists
}

#[derive(Debug, Clone, PartialEq)]
pub struct FirstBootState {
    pub step: FirstBootStep,
    /// Indices into model::LANGUAGES / KEYBOARDS / TIMEZONES.
    /// Out-of-range values fall back to entry 0, never panic.
    pub language: usize,
    pub keyboard: usize,
    pub timezone: usize,
    pub theme: ThemeChoice,
    pub accent: usize,
    /// Default-app choices are suite apps; the wizard confirms
    /// the shipped mimeapps defaults rather than inventing new
    /// handlers. Toggles let the user drop Browser/Mail defaults
    /// (both are honestly-labelled shells/stubs today).
    pub browser_default: bool,
    pub mail_default: bool,
    pub open_files_on_finish: bool,
    /// Privacy: telemetry is locked off (Crabby collects none);
    /// these are the real, user-scoped choices.
    pub recent_files: bool,
    pub clipboard_history: bool,
    pub agent_access: bool,
    pub updates: UpdateChannel,
}

impl Default for FirstBootState {
    fn default() -> Self {
        Self {
            step: FirstBootStep::Welcome,
            language: 0,
            keyboard: 0,
            timezone: 0,
            theme: ThemeChoice::Light,
            accent: 0,
            browser_default: true,
            mail_default: true,
            open_files_on_finish: true,
            recent_files: true,
            clipboard_history: true,
            // Agent access is deny-by-default; the wizard must
            // not quietly turn it on.
            agent_access: false,
            updates: UpdateChannel::Stable,
        }
    }
}

impl FirstBootState {
    pub fn advance(&mut self) -> bool {
        match self.step.next() {
            Some(s) => {
                self.step = s;
                true
            }
            None => false,
        }
    }
    pub fn back(&mut self) -> bool {
        match self.step.prev() {
            Some(s) => {
                self.step = s;
                true
            }
            None => false,
        }
    }
    pub fn language_choice(&self) -> (&'static str, &'static str) {
        crate::model::LANGUAGES
            .get(self.language)
            .copied()
            .unwrap_or(crate::model::LANGUAGES[0])
    }
    pub fn keyboard_choice(&self) -> (&'static str, &'static str) {
        crate::model::KEYBOARDS
            .get(self.keyboard)
            .copied()
            .unwrap_or(crate::model::KEYBOARDS[0])
    }
    pub fn timezone_choice(&self) -> (&'static str, &'static str) {
        crate::model::TIMEZONES
            .get(self.timezone)
            .copied()
            .unwrap_or(crate::model::TIMEZONES[0])
    }
    /// Cycle one locale group to its next entry (GUI rows).
    pub fn cycle_locale(&mut self, group: &str) {
        match group {
            "language" => self.language = (self.language + 1) % crate::model::LANGUAGES.len(),
            "keyboard" => self.keyboard = (self.keyboard + 1) % crate::model::KEYBOARDS.len(),
            "timezone" => self.timezone = (self.timezone + 1) % crate::model::TIMEZONES.len(),
            _ => {}
        }
    }

    pub fn accent_hex(&self) -> &'static str {
        ACCENTS
            .get(self.accent)
            .map(|a| a.1)
            .unwrap_or(ACCENTS[0].1)
    }

    /// The `~/.config/crabby/settings.toml` snippet applying
    /// these choices (unknown keys are ignored by readers, so
    /// this stays forward/backward tolerant).
    pub fn settings_toml(&self) -> String {
        format!(
            "# Written by the Crabby Linux first-boot wizard.\n\
             [locale]\nlanguage = \"{}\"\nkeyboard = \"{}\"\ntimezone = \"{}\"\n\n\
             [appearance]\ntheme = \"{}\"\naccent = \"{}\"\n\n\
             [defaults]\nbrowser = {}\nmail = {}\n\n\
             [privacy]\ntelemetry = false # locked off: Crabby collects none\nrecent_files = {}\nclipboard_history = {}\nagent_access = {}\n\n\
             [updates]\nchannel = \"{}\"\n",
            self.language_choice().1,
            self.keyboard_choice().1,
            self.timezone_choice().1,
            self.theme.settings_value(),
            self.accent_hex(),
            self.browser_default,
            self.mail_default,
            self.recent_files,
            self.clipboard_history,
            self.agent_access,
            self.updates.settings_value(),
        )
    }

    /// Human-readable apply plan (what finishing would do).
    pub fn apply_plan(&self) -> Vec<String> {
        let mut plan = vec![
            format!(
                "language {}, keyboard {}, time zone {} (user settings; system locale/keymap apply is not wired yet)",
                self.language_choice().0,
                self.keyboard_choice().0,
                self.timezone_choice().0
            ),
            format!(
                "apply {} theme with {} accent",
                self.theme.label(),
                ACCENTS
                    .get(self.accent)
                    .map(|a| a.0)
                    .unwrap_or("Crab orange")
            ),
            "keep CrabbyFiles/Text Editor/Image Viewer/PDF suite defaults".into(),
        ];
        if !self.browser_default {
            plan.push("remove Crabby Browser as http/https default".into());
        }
        if !self.mail_default {
            plan.push("remove Crabby Mail as mailto default".into());
        }
        plan.push(format!(
            "privacy: telemetry off (locked), recent files {}, clipboard history {}, agent access {}",
            on_off(self.recent_files),
            on_off(self.clipboard_history),
            on_off(self.agent_access)
        ));
        plan.push(format!("updates: {}", self.updates.label()));
        plan.push(format!(
            "write the done marker ({DONE_MARKER}) so this runs once"
        ));
        if self.open_files_on_finish {
            plan.push("open CrabbyFiles on your home folder".into());
        }
        plan
    }
}

fn on_off(v: bool) -> &'static str {
    if v {
        "on"
    } else {
        "off"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_once_per_home_and_opt_out_wins() {
        assert!(should_run(false, false, false), "fresh home runs");
        assert!(!should_run(true, false, false), "done marker suppresses");
        assert!(!should_run(false, true, false), "opt-out suppresses");
        assert!(should_run(true, false, true), "manual re-run forces");
        assert!(!should_run(true, true, true), "opt-out beats force");
    }

    #[test]
    fn steps_walk_and_stop_at_ends() {
        let mut s = FirstBootState::default();
        assert!(!s.back());
        for _ in 0..6 {
            assert!(s.advance());
        }
        assert_eq!(s.step, FirstBootStep::Done);
        assert!(!s.advance());
        assert_eq!(
            FirstBootStep::from_name("privacy"),
            Some(FirstBootStep::Privacy)
        );
    }

    #[test]
    fn defaults_are_honest_and_deny_by_default() {
        let s = FirstBootState::default();
        assert!(!s.agent_access, "agent access must not default on");
        let toml = s.settings_toml();
        assert!(toml.contains("telemetry = false"));
        assert!(toml.contains("theme = \"light\""));
        assert!(toml.contains("accent = \"#e85d26\""));
        assert!(s.apply_plan().iter().any(|l| l.contains("once")));
    }

    #[test]
    fn locale_choices_cycle_fallback_and_flow_into_settings() {
        let mut s = FirstBootState::default();
        assert_eq!(s.language_choice().1, "en_US.UTF-8");
        s.cycle_locale("language");
        s.cycle_locale("keyboard");
        s.cycle_locale("timezone");
        s.cycle_locale("bogus"); // ignored, never panics
        assert_eq!(s.language_choice().1, "en_GB.UTF-8");
        assert_eq!(s.keyboard_choice().1, "gb");
        assert_eq!(s.timezone_choice().1, "America/Chicago");
        let toml = s.settings_toml();
        assert!(toml.contains("[locale]"));
        assert!(toml.contains("language = \"en_GB.UTF-8\""));
        assert!(toml.contains("keyboard = \"gb\""));
        assert!(toml.contains("timezone = \"America/Chicago\""));
        assert!(s
            .apply_plan()
            .iter()
            .any(|l| l.contains("system locale/keymap apply is not wired yet")));
        // Wrap-around and out-of-range fallback.
        s.language = crate::model::LANGUAGES.len() - 1;
        s.cycle_locale("language");
        assert_eq!(s.language, 0);
        s.keyboard = 999;
        assert_eq!(s.keyboard_choice().1, "us");
        assert_eq!(
            FirstBootStep::from_name("locale"),
            Some(FirstBootStep::Locale)
        );
        assert_eq!(
            FirstBootStep::from_name("Language & region"),
            Some(FirstBootStep::Locale)
        );
    }

    #[test]
    fn choices_flow_into_settings_and_plan() {
        let mut s = FirstBootState {
            theme: ThemeChoice::Glass,
            accent: 1,
            browser_default: false,
            updates: UpdateChannel::Manual,
            ..Default::default()
        };
        s.accent = 99; // out of range falls back, never panics
        assert_eq!(s.accent_hex(), "#e85d26");
        s.accent = 1;
        let toml = s.settings_toml();
        assert!(toml.contains("theme = \"glass\""));
        assert!(toml.contains("browser = false"));
        assert!(toml.contains("channel = \"manual\""));
        assert!(s
            .apply_plan()
            .iter()
            .any(|l| l.contains("remove Crabby Browser")));
    }
}

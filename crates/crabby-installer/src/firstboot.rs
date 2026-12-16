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
    Appearance,
    Defaults,
    Privacy,
    Updates,
    Done,
}

impl FirstBootStep {
    pub const ALL: [FirstBootStep; 6] = [
        FirstBootStep::Welcome,
        FirstBootStep::Appearance,
        FirstBootStep::Defaults,
        FirstBootStep::Privacy,
        FirstBootStep::Updates,
        FirstBootStep::Done,
    ];
    pub fn title(self) -> &'static str {
        match self {
            FirstBootStep::Welcome => "Welcome",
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
             [appearance]\ntheme = \"{}\"\naccent = \"{}\"\n\n\
             [defaults]\nbrowser = {}\nmail = {}\n\n\
             [privacy]\ntelemetry = false # locked off: Crabby collects none\nrecent_files = {}\nclipboard_history = {}\nagent_access = {}\n\n\
             [updates]\nchannel = \"{}\"\n",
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
        for _ in 0..5 {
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

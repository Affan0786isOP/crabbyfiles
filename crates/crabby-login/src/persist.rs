//! Greeter remembered choices: last user, last session,
//! locale, keyboard and accessibility settings, persisted
//! across greeter restarts.
//!
//! A real greeter remembers who signed in last and with which
//! session/language; this preview rebuilt defaults every run.
//! This module stores exactly those non-credential choices.
//!
//! SECURITY: nothing here is a credential, a credential hint,
//! or derived from one. Usernames/session ids/locale codes
//! only, validated against the discovered lists on apply so a
//! stale or forged file cannot select a nonexistent user or
//! session (it falls back to defaults and says so).

use std::path::Path;

use crate::model::{
    AccessibilitySettings, DesktopSession, LocalePicker, LoginUser, KEYBOARDS, LOCALES,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GreeterPrefs {
    pub last_user: Option<String>,
    pub last_session: Option<String>,
    pub locale_code: Option<String>,
    pub keyboard_code: Option<String>,
    pub accessibility: AccessibilitySettings,
}

fn esc(s: &str) -> String {
    s.replace('%', "%25").replace('\t', "%09").replace('\n', "%0A")
}
fn unesc(s: &str) -> String {
    s.replace("%0A", "\n").replace("%09", "\t").replace("%25", "%")
}
fn flag(b: bool) -> &'static str {
    if b {
        "1"
    } else {
        "0"
    }
}

impl GreeterPrefs {
    pub fn serialize(&self) -> String {
        let a = &self.accessibility;
        let mut out = String::from("crabby-greeter\t1\n");
        if let Some(u) = &self.last_user {
            out.push_str(&format!("user\t{}\n", esc(u)));
        }
        if let Some(s) = &self.last_session {
            out.push_str(&format!("session\t{}\n", esc(s)));
        }
        if let Some(l) = &self.locale_code {
            out.push_str(&format!("locale\t{}\n", esc(l)));
        }
        if let Some(k) = &self.keyboard_code {
            out.push_str(&format!("keyboard\t{}\n", esc(k)));
        }
        out.push_str(&format!(
            "a11y\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            flag(a.large_text),
            flag(a.high_contrast),
            flag(a.reduce_motion),
            flag(a.announcements),
            flag(a.screen_reader),
            flag(a.on_screen_keyboard),
            flag(a.magnifier)
        ));
        out
    }

    /// Tolerant parse: foreign header = defaults, garbled
    /// lines skipped.
    pub fn deserialize(text: &str) -> GreeterPrefs {
        let mut prefs = GreeterPrefs::default();
        let mut lines = text.lines();
        match lines.next() {
            Some("crabby-greeter\t1") => {}
            _ => return prefs,
        }
        for line in lines {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts.first().copied() {
                Some("user") if parts.len() == 2 => prefs.last_user = Some(unesc(parts[1])),
                Some("session") if parts.len() == 2 => {
                    prefs.last_session = Some(unesc(parts[1]))
                }
                Some("locale") if parts.len() == 2 => {
                    prefs.locale_code = Some(unesc(parts[1]))
                }
                Some("keyboard") if parts.len() == 2 => {
                    prefs.keyboard_code = Some(unesc(parts[1]))
                }
                Some("a11y") if parts.len() == 8 => {
                    let b = |i: usize| parts[i] == "1";
                    prefs.accessibility = AccessibilitySettings {
                        large_text: b(1),
                        high_contrast: b(2),
                        reduce_motion: b(3),
                        announcements: b(4),
                        screen_reader: b(5),
                        on_screen_keyboard: b(6),
                        magnifier: b(7),
                    };
                }
                _ => continue,
            }
        }
        prefs
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.serialize())?;
        std::fs::rename(&tmp, path)
    }

    pub fn load_from(path: &Path) -> GreeterPrefs {
        std::fs::read_to_string(path)
            .map(|t| GreeterPrefs::deserialize(&t))
            .unwrap_or_default()
    }

    /// Index of the remembered user in the discovered list,
    /// or 0. A remembered user who no longer exists never
    /// selects anyone else silently: index 0 is the documented
    /// fallback and `remembered_user_missing` reports it.
    pub fn user_index(&self, users: &[LoginUser]) -> usize {
        match &self.last_user {
            Some(name) => users
                .iter()
                .position(|u| &u.username == name)
                .unwrap_or(0),
            None => 0,
        }
    }
    pub fn remembered_user_missing(&self, users: &[LoginUser]) -> bool {
        match &self.last_user {
            Some(name) => !users.iter().any(|u| &u.username == name),
            None => false,
        }
    }
    pub fn session_index(&self, sessions: &[DesktopSession]) -> usize {
        match &self.last_session {
            Some(id) => sessions.iter().position(|s| &s.id == id).unwrap_or(0),
            None => 0,
        }
    }
    pub fn remembered_session_missing(&self, sessions: &[DesktopSession]) -> bool {
        match &self.last_session {
            Some(id) => !sessions.iter().any(|s| &s.id == id),
            None => false,
        }
    }

    /// Locale/keyboard picker from remembered codes, falling
    /// back per-field to defaults for unknown codes.
    pub fn locale_picker(&self) -> LocalePicker {
        let mut picker = LocalePicker::default();
        if let Some(code) = &self.locale_code {
            if let Some(i) = LOCALES.iter().position(|l| l.code == code) {
                picker.locale = i;
            }
        }
        if let Some(code) = &self.keyboard_code {
            if let Some(i) = KEYBOARDS.iter().position(|k| k.code == code) {
                picker.keyboard = i;
            }
        }
        picker
    }

    /// Record a successful sign-in choice (called by the
    /// session backend after real authentication; the preview
    /// never calls this on its own).
    pub fn record_sign_in(&mut self, user: &str, session: &str, picker: LocalePicker) {
        self.last_user = Some(user.to_string());
        self.last_session = Some(session.to_string());
        self.locale_code = Some(picker.locale().code.to_string());
        self.keyboard_code = Some(picker.keyboard().code.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{sample_sessions, sample_users};

    #[test]
    fn prefs_round_trip_and_apply() {
        let users = sample_users();
        let sessions = sample_sessions();
        let mut prefs = GreeterPrefs::default();
        let mut picker = LocalePicker::default();
        picker.cycle_locale(true);
        picker.cycle_keyboard(true);
        prefs.record_sign_in(&users[0].username, &sessions[0].id, picker);
        prefs.accessibility.large_text = true;
        let back = GreeterPrefs::deserialize(&prefs.serialize());
        assert_eq!(back, prefs);
        assert_eq!(back.user_index(&users), 0);
        assert!(!back.remembered_user_missing(&users));
        assert_eq!(back.locale_picker(), picker);
    }

    #[test]
    fn stale_or_forged_prefs_fall_back_visibly() {
        let users = sample_users();
        let sessions = sample_sessions();
        let prefs = GreeterPrefs::deserialize(
            "crabby-greeter\t1\nuser\tghost\nsession\tno-such\nlocale\txx_YY\nkeyboard\tzz\n",
        );
        assert_eq!(prefs.user_index(&users), 0);
        assert!(prefs.remembered_user_missing(&users));
        assert!(prefs.remembered_session_missing(&sessions));
        assert_eq!(prefs.locale_picker(), LocalePicker::default());
        assert_eq!(GreeterPrefs::deserialize("junk"), GreeterPrefs::default());
    }
}

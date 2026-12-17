//! Persisted Recovery preferences: theme, last section, locale.
//! Plain key=value under the per-user state dir; corruption in
//! one line never loses the rest, unknown keys are ignored.

use std::path::PathBuf;

use crate::i18n::Locale;
use crate::{Section, ThemeChoice};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub theme: ThemeChoice,
    pub section: Section,
    pub locale: Locale,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: ThemeChoice::Glass,
            section: Section::Points,
            locale: Locale::En,
        }
    }
}

impl Prefs {
    pub fn parse(text: &str) -> Prefs {
        let mut p = Prefs::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match (k.trim(), v.trim()) {
                ("theme", v) => {
                    if let Some(t) = crate::parse_theme(v) {
                        p.theme = t;
                    }
                }
                ("section", v) => {
                    if let Some(s) = Section::parse(v) {
                        p.section = s;
                    }
                }
                ("locale", v) => {
                    if let Some(l) = Locale::parse(v) {
                        p.locale = l;
                    }
                }
                _ => {}
            }
        }
        p
    }

    pub fn serialize(&self) -> String {
        let theme = match self.theme {
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
            ThemeChoice::Glass => "glass",
        };
        let section = match self.section {
            Section::Points => "points",
            Section::Backup => "backup",
            Section::Startup => "startup",
            Section::Reset => "reset",
            Section::Drive => "drive",
        };
        format!(
            "theme={theme}\nsection={section}\nlocale={}\n",
            self.locale.code()
        )
    }

    pub fn path() -> Option<PathBuf> {
        if let Ok(p) = std::env::var("CRABBY_RECOVERY_PREFS") {
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state"))
            })?;
        Some(base.join("crabby-recovery").join("prefs.txt"))
    }

    pub fn load() -> Prefs {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Prefs::parse(&t))
            .unwrap_or_default()
    }

    /// Best-effort save; failure is reported, never fatal.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("no state directory available")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, self.serialize()).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefs_roundtrip_and_corruption() {
        let p = Prefs {
            theme: ThemeChoice::Dark,
            section: Section::Drive,
            locale: Locale::Fr,
        };
        assert_eq!(Prefs::parse(&p.serialize()), p);
        let messy = "theme=dark\ngarbage line\nsection=nope\nlocale=de\nfuture=1\n";
        let q = Prefs::parse(messy);
        assert_eq!(q.theme, ThemeChoice::Dark);
        assert_eq!(q.section, Section::Points);
        assert_eq!(q.locale, Locale::De);
    }
}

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
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
        Some(base.join("crabby-recovery").join("prefs.txt"))
    }

    pub fn load() -> Prefs {
        use std::io::Read;
        // Bounded load: an oversized or non-UTF8 prefs file is
        // ignored (defaults), never read whole into memory.
        let Some(path) = Self::path() else {
            return Prefs::default();
        };
        let Ok(file) = std::fs::File::open(&path) else {
            return Prefs::default();
        };
        let mut buf = Vec::new();
        if file.take(64 * 1024 + 1).read_to_end(&mut buf).is_err() || buf.len() > 64 * 1024 {
            return Prefs::default();
        }
        String::from_utf8(buf)
            .map(|t| Prefs::parse(&t))
            .unwrap_or_default()
    }

    /// Best-effort save; failure is reported, never fatal.
    /// Atomic: unique create_new temp (0600 on Unix) + fsync +
    /// rename, so a symlink at the prefs path is replaced, never
    /// followed, and a crash cannot leave a torn file.
    pub fn save(&self) -> Result<(), String> {
        use std::io::Write;
        let path = Self::path().ok_or("no state directory available")?;
        let parent = path.parent().ok_or("prefs path has no parent")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let mut attempt = 0u32;
        let (tmp, mut file) = loop {
            let cand = parent.join(format!(".prefs.txt.tmp-{}-{attempt}", std::process::id()));
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&cand) {
                Ok(f) => break (cand, f),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 100 => {
                    attempt += 1;
                }
                Err(e) => return Err(e.to_string()),
            }
        };
        let result = (|| -> Result<(), String> {
            file.write_all(self.serialize().as_bytes())
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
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

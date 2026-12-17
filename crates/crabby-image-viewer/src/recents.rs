//! Recent photos: the last opened files, persisted as a small
//! text list beside the slideshow settings so relaunching the
//! viewer offers one-click reopening from the empty state.
//! Most-recent first, de-duplicated, capped; missing files are
//! pruned on load (a recent that no longer exists is a broken
//! promise). Paths are stored one per line with backslash
//! escaping for newline/backslash in names.

use std::path::PathBuf;

pub const MAX_RECENTS: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recents {
    pub paths: Vec<PathBuf>,
}

impl Recents {
    /// Record an opened photo (moves it to the front).
    pub fn record(&mut self, path: PathBuf) {
        self.paths.retain(|p| p != &path);
        self.paths.insert(0, path);
        self.paths.truncate(MAX_RECENTS);
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from("# Crabby Image Viewer recent photos\n");
        for p in &self.paths {
            for c in p.display().to_string().chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    c => out.push(c),
                }
            }
            out.push('\n');
        }
        out
    }

    pub fn from_text(text: &str) -> Self {
        let mut r = Recents::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut s = String::new();
            let mut chars = line.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some('n') => s.push('\n'),
                        Some(other) => s.push(other),
                        None => s.push('\\'),
                    }
                } else {
                    s.push(c);
                }
            }
            let p = PathBuf::from(s);
            if !r.paths.contains(&p) {
                r.paths.push(p);
            }
            if r.paths.len() >= MAX_RECENTS {
                break;
            }
        }
        r
    }

    /// Load + prune entries whose file is gone. Bounded read:
    /// a hostile or corrupted recents file must not force an
    /// unbounded allocation (12 short paths never need 64 KiB).
    pub fn load(path: &std::path::Path) -> Self {
        // Bounded, all-or-nothing: oversized = defaults, never
        // a partially-applied prefix.
        let mut r =
            crate::safeio::read_text_bounded(path, crate::safeio::MAX_PREFS_BYTES, "recents")
                .map(|t| Self::from_text(&t))
                .unwrap_or_default();
        r.paths.retain(|p| p.is_file());
        r
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        crate::safeio::write_prefs_atomic(path, &self.to_text())
    }
}

/// `$CRABBY_IMAGE_RECENTS` override (tests/QA), else
/// `~/.config/crabby/image-viewer-recents.txt`.
pub fn default_recents_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("CRABBY_IMAGE_RECENTS") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config/crabby/image-viewer-recents.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_dedupe_cap_and_roundtrip() {
        let mut r = Recents::default();
        for i in 0..20 {
            r.record(PathBuf::from(format!("/photos/{i}.jpg")));
        }
        assert_eq!(r.paths.len(), MAX_RECENTS);
        assert_eq!(r.paths[0], PathBuf::from("/photos/19.jpg"));
        r.record(PathBuf::from("/photos/15.jpg"));
        assert_eq!(r.paths[0], PathBuf::from("/photos/15.jpg"));
        assert_eq!(
            r.paths
                .iter()
                .filter(|p| **p == PathBuf::from("/photos/15.jpg"))
                .count(),
            1
        );
        let weird = PathBuf::from("/photos/back\\slash\nnewline.jpg");
        r.record(weird.clone());
        let back = Recents::from_text(&r.to_text());
        assert_eq!(back.paths, r.paths);
        assert_eq!(back.paths[0], weird);
    }
}

//! Picker models for form controls: select dropdown, color
//! picker and file picker. Pure logic (no UI, no new
//! dependencies) so the shell chrome in `main.rs` stays a thin
//! draw/hit-test layer over tested behavior.
//!
//! Honest scope: the file picker is Crabby's own in-window
//! dialog (no OS file dialog exists in the own UI engine yet);
//! it lists real directories, honors the `accept` attribute for
//! extensions and common media types, and caps uploads at
//! [`MAX_UPLOAD_BYTES`]. Color values normalize to `#rrggbb`
//! exactly as HTML requires. Select dropdowns show every
//! option (disabled ones visible but unchoosable), with
//! keyboard navigation that skips disabled options.

use std::path::{Path, PathBuf};

/// Upload cap: a chosen file larger than this is refused with a
/// labeled status instead of being read into memory.
pub const MAX_UPLOAD_BYTES: u64 = 16 * 1024 * 1024;

// ---------- color ----------

/// Normalize a color value to lowercase `#rrggbb`. Accepts
/// `#rgb`, `#rrggbb`, and bare hex; anything else is `None`
/// (the caller keeps the previous value and says so).
pub fn normalize_hex(input: &str) -> Option<String> {
    let hex = input.trim().trim_start_matches('#');
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let mut out = String::from("#");
            for c in hex.chars() {
                out.push(c.to_ascii_lowercase());
                out.push(c.to_ascii_lowercase());
            }
            Some(out)
        }
        6 => Some(format!("#{}", hex.to_ascii_lowercase())),
        _ => None,
    }
}

/// The picker palette: 8 hues x 4 shades plus neutrals, as
/// `#rrggbb` strings in row-major order (8 columns).
pub const COLOR_PALETTE: &[&str] = &[
    "#f6c9b8", "#f9e2ae", "#fdf3b8", "#cdeac0", "#b8e3e0", "#bcd6f7", "#d9c8f5", "#f5c6e0",
    "#f06423", "#f2b705", "#e8d44d", "#2e9e5b", "#1f8a8c", "#2f6fd0", "#7c4dff", "#d6336c",
    "#b23c0e", "#c47f02", "#a68b00", "#1d6b3c", "#145c5e", "#1e4a8a", "#4a2a9e", "#8f1d47",
    "#ffffff", "#d8d2c4", "#a49c8c", "#6b6558", "#3d3a33", "#1a1d24", "#122238", "#000000",
];

// ---------- select dropdown ----------

/// Next enabled option index moving `delta` (+1/-1) from
/// `current`, wrapping. `None` when every option is disabled
/// (or there are none).
pub fn next_enabled(disabled: &[bool], current: usize, delta: isize) -> Option<usize> {
    let n = disabled.len();
    if n == 0 || disabled.iter().all(|d| *d) {
        return None;
    }
    let mut i = current.min(n - 1) as isize;
    loop {
        i = (i + delta).rem_euclid(n as isize);
        if !disabled[i as usize] {
            return Some(i as usize);
        }
    }
}

/// First enabled option, if any.
pub fn first_enabled(disabled: &[bool]) -> Option<usize> {
    disabled.iter().position(|d| !d)
}

/// Scroll offset (in rows) keeping `highlight` inside a window
/// of `visible` rows, clamped to the list.
pub fn dropdown_scroll(highlight: usize, scroll: usize, visible: usize, total: usize) -> usize {
    if visible == 0 || total <= visible {
        return 0;
    }
    let mut s = scroll.min(total - visible);
    if highlight < s {
        s = highlight;
    } else if highlight >= s + visible {
        s = highlight + 1 - visible;
    }
    s.min(total - visible)
}

// ---------- file picker ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
}

/// Does `name` satisfy an HTML `accept` list? Empty accept
/// matches everything. Tokens are extensions (`.png`), exact
/// MIME types (`image/png`, matched by a small built-in
/// extension table), or wildcards (`image/*`, `audio/*`,
/// `video/*`, `text/*`). Unknown MIME tokens match nothing
/// rather than everything, so the filter never lies.
pub fn accept_matches(accept: &str, name: &str) -> bool {
    let accept = accept.trim();
    if accept.is_empty() {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    accept
        .split(',')
        .map(|t| t.trim().to_ascii_lowercase())
        .any(|tok| {
            if let Some(want_ext) = tok.strip_prefix('.') {
                ext == want_ext
            } else if tok == "*/*" {
                true
            } else if let Some(kind) = tok.strip_suffix("/*") {
                mime_kind(ext) == Some(kind)
            } else {
                mime_for_ext(ext) == Some(tok.as_str())
            }
        })
}

fn mime_kind(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "avif" => "image",
        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" => "audio",
        "mp4" | "webm" | "mkv" | "mov" | "avi" => "video",
        "txt" | "md" | "csv" | "html" | "htm" | "log" => "text",
        _ => return None,
    })
}

/// Content-Type sent for an uploaded file (multipart part).
pub fn mime_for_ext(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" | "md" | "log" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => return None,
    })
}

/// List a directory for the picker: folders first, then files,
/// each alphabetical (case-insensitive). Hidden entries (dot
/// names) are excluded; files failing `accept` are excluded
/// (folders always show so the user can keep navigating).
/// Unreadable entries are skipped, never faked.
pub fn list_dir(dir: &Path, accept: &str) -> Vec<FileEntry> {
    let mut out = Vec::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        if !is_dir && !accept_matches(accept, &name) {
            continue;
        }
        out.push(FileEntry {
            name,
            path: entry.path(),
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Where the file picker opens: Downloads when it exists, else
/// the home directory, else the filesystem root.
pub fn picker_start_dir() -> PathBuf {
    if let Some(home) = home_dir() {
        let downloads = home.join("Downloads");
        if downloads.is_dir() {
            return downloads;
        }
        return home;
    }
    PathBuf::from("/")
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_normalizes() {
        assert_eq!(normalize_hex("#F06423").as_deref(), Some("#f06423"));
        assert_eq!(normalize_hex("f60").as_deref(), Some("#ff6600"));
        assert_eq!(normalize_hex(" #abc ").as_deref(), Some("#aabbcc"));
        assert_eq!(normalize_hex("#12345"), None);
        assert_eq!(normalize_hex("red"), None);
        assert_eq!(normalize_hex(""), None);
        assert!(COLOR_PALETTE.iter().all(|c| normalize_hex(c).is_some()));
        assert_eq!(COLOR_PALETTE.len() % 8, 0);
    }

    #[test]
    fn dropdown_keyboard_skips_disabled_and_wraps() {
        let d = [false, true, false, true];
        assert_eq!(next_enabled(&d, 0, 1), Some(2));
        assert_eq!(next_enabled(&d, 2, 1), Some(0));
        assert_eq!(next_enabled(&d, 0, -1), Some(2));
        assert_eq!(next_enabled(&[true, true], 0, 1), None);
        assert_eq!(next_enabled(&[], 0, 1), None);
        assert_eq!(first_enabled(&d), Some(0));
        assert_eq!(dropdown_scroll(9, 0, 5, 20), 5);
        assert_eq!(dropdown_scroll(2, 5, 5, 20), 2);
        assert_eq!(dropdown_scroll(3, 0, 5, 4), 0);
    }

    #[test]
    fn accept_filtering() {
        assert!(accept_matches("", "anything.bin"));
        assert!(accept_matches(".png,.jpg", "Photo.PNG"));
        assert!(!accept_matches(".png", "notes.txt"));
        assert!(accept_matches("image/*", "a.webp"));
        assert!(!accept_matches("image/*", "a.mp3"));
        assert!(accept_matches("application/pdf", "a.pdf"));
        assert!(!accept_matches("application/x-unknown", "a.pdf"));
        assert!(accept_matches("*/*", "a.bin"));
    }

    #[test]
    fn list_dir_sorts_and_filters() {
        let dir = std::env::temp_dir().join(format!("crabby-pickers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Zeta")).unwrap();
        std::fs::create_dir_all(dir.join("alpha")).unwrap();
        std::fs::write(dir.join("b.txt"), b"bb").unwrap();
        std::fs::write(dir.join("a.png"), b"a").unwrap();
        std::fs::write(dir.join(".hidden"), b"h").unwrap();
        let all = list_dir(&dir, "");
        let names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "a.png", "b.txt"]);
        let imgs = list_dir(&dir, "image/*");
        let names: Vec<&str> = imgs.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "a.png"]);
        assert_eq!(imgs[2].size, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

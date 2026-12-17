//! Editor session persistence: settings, open tabs, recent files
//! and unsaved-buffer recovery, in one small versioned text file
//! (same pattern as crabby-terminal's session file).
//!
//! Format (v1), one record per line, tab-separated, with `\\`,
//! `\t`, `\n`, `\r` escaping in string fields:
//! ```text
//! crabby-text-editor-session 1
//! theme\tlight|dark|glass
//! font\t<points, one decimal>
//! outline\t0|1
//! active\t<index>
//! tab\t<path or empty for untitled>\t<cursor byte>\t<scroll line>
//! folds\t<tab index>\t<line:fingerprint-hex,...>  (collapsed folds)
//! recovery\t<tab index>\t<escaped unsaved buffer text>
//! filefolds\t<path>\t<line:fingerprint-hex,...>  (closed files)
//! recent\t<path>
//! ```
//! Honest scope: recovery stores the unsaved *text* of dirty tabs
//! (capped, see [`MAX_RECOVERY_BYTES`]) so a crash or accidental
//! quit does not lose work; it is not autosave — the file on disk
//! is only written when the user saves. Collapsed folds are
//! restored per tab and remembered per file path (capped) so
//! reopening a file brings its folds back; undo history,
//! multi-cursor sets and find state are not restored. The
//! `folds`/`filefolds` records are additive within v1: older
//! builds skip them as unknown lines. A file with
//! a foreign header or newer version is refused whole (caller
//! starts fresh) rather than half-applied; malformed individual
//! lines are skipped.

use std::path::PathBuf;

/// Per-tab cap on stored unsaved text. Larger dirty buffers are
/// still listed as tabs; only their recovery copy is skipped (the
/// GUI says so in the status bar instead of pretending).
pub const MAX_RECOVERY_BYTES: usize = 2 * 1024 * 1024;
/// Recent-files list length kept.
pub const MAX_RECENT: usize = 12;
/// Files whose collapsed folds are remembered after closing.
pub const MAX_FILE_FOLDS: usize = 64;
/// Collapsed folds kept per file (a pathological file cannot
/// bloat the session).
pub const MAX_FOLDS_PER_FILE: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    Light,
    Dark,
    Glass,
}

impl ThemeChoice {
    pub fn key(self) -> &'static str {
        match self {
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
            ThemeChoice::Glass => "glass",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "light" => Some(ThemeChoice::Light),
            "dark" => Some(ThemeChoice::Dark),
            "glass" => Some(ThemeChoice::Glass),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabState {
    /// `None` for an untitled tab.
    pub path: Option<PathBuf>,
    pub cursor: usize,
    pub scroll_line: usize,
    /// Unsaved buffer text when the tab was dirty at save time.
    pub recovery: Option<String>,
    /// Collapsed folds as `(start_line, start_line_fingerprint)`
    /// (see `folding.rs`); re-anchored by fingerprint on restore.
    pub folds: Vec<(usize, u64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    pub theme: ThemeChoice,
    pub font_size: f32,
    pub outline_open: bool,
    pub tabs: Vec<TabState>,
    pub active: usize,
    /// Most recent first.
    pub recent: Vec<PathBuf>,
    /// Collapsed folds remembered per file path, most recent
    /// first, so reopening a closed file restores its folds.
    pub file_folds: Vec<(PathBuf, Vec<(usize, u64)>)>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::Dark,
            font_size: 14.0,
            outline_open: true,
            tabs: Vec::new(),
            active: 0,
            recent: Vec::new(),
            file_folds: Vec::new(),
        }
    }
}

impl SessionState {
    /// Note a file as most-recently used (deduped, capped).
    pub fn note_recent(&mut self, path: PathBuf) {
        self.recent.retain(|p| p != &path);
        self.recent.insert(0, path);
        self.recent.truncate(MAX_RECENT);
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("crabby-text-editor-session 1\n");
        out.push_str(&format!("theme\t{}\n", self.theme.key()));
        out.push_str(&format!("font\t{:.1}\n", self.font_size));
        out.push_str(&format!("outline\t{}\n", u8::from(self.outline_open)));
        out.push_str(&format!("active\t{}\n", self.active));
        for tab in &self.tabs {
            out.push_str(&format!(
                "tab\t{}\t{}\t{}\n",
                escape(
                    &tab.path
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ),
                tab.cursor,
                tab.scroll_line,
            ));
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            if !tab.folds.is_empty() {
                out.push_str(&format!("folds\t{i}\t{}\n", encode_folds(&tab.folds)));
            }
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some(text) = &tab.recovery {
                if text.len() <= MAX_RECOVERY_BYTES {
                    out.push_str(&format!("recovery\t{i}\t{}\n", escape(text)));
                }
            }
        }
        for (path, folds) in self.file_folds.iter().take(MAX_FILE_FOLDS) {
            if !folds.is_empty() {
                out.push_str(&format!(
                    "filefolds\t{}\t{}\n",
                    escape(&path.to_string_lossy()),
                    encode_folds(folds)
                ));
            }
        }
        for path in &self.recent {
            out.push_str(&format!("recent\t{}\n", escape(&path.to_string_lossy())));
        }
        out
    }

    pub fn parse(text: &str) -> Result<SessionState, String> {
        let mut lines = text.lines();
        let header = lines.next().unwrap_or("").trim();
        let version: u32 = header
            .strip_prefix("crabby-text-editor-session ")
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| "not a crabby-text-editor session file".to_string())?;
        if version != 1 {
            return Err(format!(
                "session file version {version} is newer than supported (1)"
            ));
        }
        let mut state = SessionState::default();
        let mut recoveries: Vec<(usize, String)> = Vec::new();
        let mut tab_folds: Vec<(usize, Vec<(usize, u64)>)> = Vec::new();
        for line in lines {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.as_slice() {
                ["theme", key] => {
                    if let Some(theme) = ThemeChoice::parse(key) {
                        state.theme = theme;
                    }
                }
                ["font", size] => {
                    if let Ok(size) = size.parse::<f32>() {
                        state.font_size = size.clamp(10.0, 28.0);
                    }
                }
                ["outline", flag] => state.outline_open = *flag == "1",
                ["active", idx] => state.active = idx.parse().unwrap_or(0),
                ["tab", path, cursor, scroll] => {
                    let path = unescape(path);
                    state.tabs.push(TabState {
                        path: if path.is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(path))
                        },
                        cursor: cursor.parse().unwrap_or(0),
                        scroll_line: scroll.parse().unwrap_or(0),
                        recovery: None,
                        folds: Vec::new(),
                    });
                }
                ["recovery", idx, text] => {
                    if let Ok(idx) = idx.parse::<usize>() {
                        let text = unescape(text);
                        if text.len() <= MAX_RECOVERY_BYTES {
                            recoveries.push((idx, text));
                        }
                    }
                }
                ["folds", idx, entries] => {
                    if let Ok(idx) = idx.parse::<usize>() {
                        tab_folds.push((idx, decode_folds(entries)));
                    }
                }
                ["filefolds", path, entries] => {
                    let path = PathBuf::from(unescape(path));
                    let folds = decode_folds(entries);
                    if !folds.is_empty() && !state.file_folds.iter().any(|(p, _)| *p == path) {
                        state.file_folds.push((path, folds));
                    }
                }
                ["recent", path] => {
                    let path = PathBuf::from(unescape(path));
                    if !state.recent.contains(&path) {
                        state.recent.push(path);
                    }
                }
                _ => {} // skip malformed/unknown lines
            }
        }
        for (idx, text) in recoveries {
            if let Some(tab) = state.tabs.get_mut(idx) {
                tab.recovery = Some(text);
            }
        }
        for (idx, folds) in tab_folds {
            if let Some(tab) = state.tabs.get_mut(idx) {
                tab.folds = folds;
            }
        }
        state.file_folds.truncate(MAX_FILE_FOLDS);
        state.recent.truncate(MAX_RECENT);
        if state.active >= state.tabs.len() {
            state.active = state.tabs.len().saturating_sub(1);
        }
        Ok(state)
    }
}

/// Default session-file location (per-OS config dir). The GUI
/// honours `CRABBY_EDIT_SESSION` over this, and
/// `CRABBY_EDIT_SESSION=off` disables persistence entirely.
pub fn default_session_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("crabby-text-editor/session.txt"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("CrabbyTextEditor/session.txt"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h).join("Library/Application Support/CrabbyTextEditor/session.txt")
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".config/crabby-text-editor/session.txt"))
    }
}

fn encode_folds(folds: &[(usize, u64)]) -> String {
    folds
        .iter()
        .take(MAX_FOLDS_PER_FILE)
        .map(|(line, fp)| format!("{line}:{fp:x}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Malformed entries are skipped; result is sorted/deduped/capped.
/// A bare `line` (no fingerprint) decodes with fingerprint 0.
fn decode_folds(s: &str) -> Vec<(usize, u64)> {
    let mut out: Vec<(usize, u64)> = s
        .split(',')
        .filter_map(|entry| {
            let (line, fp) = match entry.split_once(':') {
                Some((line, fp)) => (line, u64::from_str_radix(fp, 16).ok()?),
                None => (entry, 0),
            };
            Some((line.parse::<usize>().ok()?, fp))
        })
        .collect();
    // Stable by line only: for duplicate lines the first entry
    // in the file wins the dedup.
    out.sort_by_key(|e| e.0);
    out.dedup_by_key(|e| e.0);
    out.truncate(MAX_FOLDS_PER_FILE);
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SessionState {
        SessionState {
            theme: ThemeChoice::Glass,
            font_size: 16.0,
            outline_open: false,
            tabs: vec![
                TabState {
                    path: Some(PathBuf::from("/home/u/dev/main.rs")),
                    cursor: 42,
                    scroll_line: 3,
                    recovery: None,
                    folds: vec![(3, 0xabc), (17, 0)],
                },
                TabState {
                    path: None,
                    cursor: 5,
                    scroll_line: 0,
                    recovery: Some("draft\twith\\escapes\nand lines\r\n".into()),
                    folds: Vec::new(),
                },
            ],
            active: 1,
            recent: vec![PathBuf::from("/home/u/dev/main.rs")],
            file_folds: vec![(
                PathBuf::from("/home/u/dev/lib.rs"),
                vec![(0, 0x1234), (40, 0x5678)],
            )],
        }
    }

    #[test]
    fn round_trip() {
        let state = sample();
        assert_eq!(SessionState::parse(&state.serialize()).unwrap(), state);
    }

    #[test]
    fn foreign_and_future_files_refused() {
        assert!(SessionState::parse("hello\n").is_err());
        assert!(SessionState::parse("crabby-text-editor-session 99\n").is_err());
    }

    #[test]
    fn malformed_lines_skipped_and_active_clamped() {
        let text =
            "crabby-text-editor-session 1\nactive\t9\nbogus line\ntab\t/a.txt\t1\t0\nfont\t99\n";
        let state = SessionState::parse(text).unwrap();
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.active, 0);
        assert_eq!(state.font_size, 28.0);
    }

    #[test]
    fn recent_dedupes_and_caps() {
        let mut state = SessionState::default();
        for i in 0..20 {
            state.note_recent(PathBuf::from(format!("/f{i}.txt")));
        }
        state.note_recent(PathBuf::from("/f5.txt"));
        assert_eq!(state.recent.len(), MAX_RECENT);
        assert_eq!(state.recent[0], PathBuf::from("/f5.txt"));
        assert_eq!(
            state
                .recent
                .iter()
                .filter(|p| **p == PathBuf::from("/f5.txt"))
                .count(),
            1
        );
    }

    #[test]
    fn folds_old_format_and_malformed_entries() {
        // A pre-folds v1 file parses with empty folds.
        let old = "crabby-text-editor-session 1\ntab\t/a.rs\t1\t0\nrecent\t/a.rs\n";
        let parsed = SessionState::parse(old).unwrap();
        assert!(parsed.tabs[0].folds.is_empty());
        assert!(parsed.file_folds.is_empty());
        // Malformed fold entries are skipped, bare lines keep fp 0,
        // duplicates collapse.
        let text = "crabby-text-editor-session 1\ntab\t/a.rs\t1\t0\n\
                    folds\t0\t5:ff,bogus,9,5:aa,3:zz\n\
                    filefolds\t/b.rs\t2:10\n";
        let parsed = SessionState::parse(text).unwrap();
        assert_eq!(parsed.tabs[0].folds, vec![(5, 0xff), (9, 0)]);
        assert_eq!(
            parsed.file_folds,
            vec![(PathBuf::from("/b.rs"), vec![(2, 0x10)])]
        );
    }

    #[test]
    fn oversize_recovery_not_serialized() {
        let mut state = sample();
        state.tabs[1].recovery = Some("x".repeat(MAX_RECOVERY_BYTES + 1));
        let parsed = SessionState::parse(&state.serialize()).unwrap();
        assert_eq!(parsed.tabs[1].recovery, None);
    }
}

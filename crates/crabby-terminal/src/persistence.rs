//! Pane/tab layout persistence: save the window shape (tabs,
//! profiles, working directories, split orientation/ratio/focus,
//! active tab) to a small versioned text file and restore it.
//!
//! Format (v1), one record per line, tab-separated, with `\\`,
//! `\t`, `\n` escaping in string fields:
//! ```text
//! crabby-terminal-session 1
//! active <index>
//! font-size <points>
//! tab <profile> <cwd> <title>
//! split <right|down> <ratio-milli> <primary|secondary> <profile> <cwd>
//! ```
//! Honest scope: this restores layout and respawns shells in the
//! saved directories — it does not resurrect running processes or
//! scrollback (no terminal can, across a restart). Unknown lines
//! and future-version files are refused/ignored explicitly rather
//! than half-applied: a version we do not understand returns Err
//! so the caller starts fresh instead of guessing.

use std::path::PathBuf;

use crate::panes::{PaneFocus, SplitLayout, SplitOrientation};
use crate::profiles::ProfileKind;

/// Font-zoom bounds (points), shared by the Ctrl+=/-/0 keys and
/// session restore so a hand-edited session file cannot put the
/// grid at an unusable size.
pub const MIN_FONT_SIZE: f32 = 9.0;
pub const MAX_FONT_SIZE: f32 = 28.0;

/// Clamp a font size to the zoom bounds; non-finite values
/// (a corrupt/hand-edited session line) fall back to the
/// default size instead of propagating NaN into layout math.
pub fn clamp_font_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
    } else {
        crate::FONT_SIZE
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabState {
    pub profile: ProfileKind,
    pub cwd: PathBuf,
    /// Last OSC title; restored as the tab label until the shell
    /// sets a new one. Empty = profile label.
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SplitState {
    pub layout: SplitLayout,
    pub secondary: TabState,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    pub tabs: Vec<TabState>,
    pub active: usize,
    pub split: Option<SplitState>,
    /// Terminal font size in points (Ctrl+=/-/0 zoom), restored
    /// on start. Files saved before this field existed parse to
    /// the default size.
    pub font_size: f32,
}

impl SessionState {
    pub fn new(tabs: Vec<TabState>, active: usize) -> SessionState {
        SessionState {
            tabs,
            active,
            split: None,
            font_size: crate::FONT_SIZE,
        }
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("crabby-terminal-session 1\n");
        out.push_str(&format!("active {}\n", self.active));
        out.push_str(&format!(
            "font-size {}\n",
            format_points(clamp_font_size(self.font_size))
        ));
        for tab in &self.tabs {
            out.push_str(&format!(
                "tab\t{}\t{}\t{}\n",
                profile_key(tab.profile),
                escape(&tab.cwd.to_string_lossy()),
                escape(&tab.title),
            ));
        }
        if let Some(split) = &self.split {
            out.push_str(&format!(
                "split\t{}\t{}\t{}\t{}\t{}\n",
                match split.layout.orientation {
                    SplitOrientation::SideBySide => "right",
                    SplitOrientation::Stacked => "down",
                },
                (split.layout.ratio * 1000.0).round() as i32,
                match split.layout.focus {
                    PaneFocus::Primary => "primary",
                    PaneFocus::Secondary => "secondary",
                },
                profile_key(split.secondary.profile),
                escape(&split.secondary.cwd.to_string_lossy()),
            ));
        }
        out
    }

    /// Parse a saved session. Err on a missing/foreign header or a
    /// newer version; malformed individual lines are skipped so
    /// one bad tab does not lose the rest.
    pub fn parse(text: &str) -> Result<SessionState, String> {
        let mut lines = text.lines();
        let header = lines.next().unwrap_or("").trim();
        let version: u32 = header
            .strip_prefix("crabby-terminal-session ")
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| "not a crabby-terminal session file".to_string())?;
        if version != 1 {
            return Err(format!(
                "session file version {version} is newer than supported (1)"
            ));
        }
        let mut state = SessionState {
            tabs: Vec::new(),
            active: 0,
            split: None,
            font_size: crate::FONT_SIZE,
        };
        for line in lines {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.first().copied() {
                Some("active") => {
                    // Stored as a plain line, not tab fields.
                }
                _ => {}
            }
            if let Some(rest) = line.strip_prefix("active ") {
                state.active = rest.trim().parse().unwrap_or(0);
                continue;
            }
            if let Some(rest) = line.strip_prefix("font-size ") {
                // Malformed value keeps the default; a parsed one
                // is clamped to the zoom bounds (NaN/inf included).
                if let Ok(size) = rest.trim().parse::<f32>() {
                    state.font_size = clamp_font_size(size);
                }
                continue;
            }
            match fields.as_slice() {
                ["tab", profile, cwd, title] => {
                    if let Some(kind) = ProfileKind::parse(profile) {
                        state.tabs.push(TabState {
                            profile: kind,
                            cwd: PathBuf::from(unescape(cwd)),
                            title: unescape(title),
                        });
                    }
                }
                ["split", orient, ratio, focus, profile, cwd] => {
                    let orientation = match *orient {
                        "right" => Some(SplitOrientation::SideBySide),
                        "down" => Some(SplitOrientation::Stacked),
                        _ => None,
                    };
                    if let (Some(orientation), Some(kind)) =
                        (orientation, ProfileKind::parse(profile))
                    {
                        let mut layout = SplitLayout::new(orientation);
                        if let Ok(milli) = ratio.parse::<i32>() {
                            layout.ratio = (milli as f32 / 1000.0)
                                .clamp(crate::panes::MIN_RATIO, crate::panes::MAX_RATIO);
                        }
                        layout.focus = if *focus == "primary" {
                            PaneFocus::Primary
                        } else {
                            PaneFocus::Secondary
                        };
                        state.split = Some(SplitState {
                            layout,
                            secondary: TabState {
                                profile: kind,
                                cwd: PathBuf::from(unescape(cwd)),
                                title: String::new(),
                            },
                        });
                    }
                }
                _ => {} // unknown/malformed line: skip, keep the rest
            }
        }
        if state.tabs.is_empty() {
            return Err("session file has no tabs".to_string());
        }
        state.active = state.active.min(state.tabs.len() - 1);
        Ok(state)
    }

    /// Drop tabs whose saved directory no longer exists, remapping
    /// them to `fallback` instead of failing the restore (the tab
    /// and profile are still worth keeping). Returns how many were
    /// remapped. Split pane likewise.
    pub fn repair_cwds(&mut self, fallback: &std::path::Path) -> usize {
        let mut remapped = 0;
        for tab in &mut self.tabs {
            if !tab.cwd.is_dir() {
                tab.cwd = fallback.to_path_buf();
                remapped += 1;
            }
        }
        if let Some(split) = &mut self.split {
            if !split.secondary.cwd.is_dir() {
                split.secondary.cwd = fallback.to_path_buf();
                remapped += 1;
            }
        }
        remapped
    }
}

/// Default session-file location (per-OS config dir, same
/// pattern as crabby-text-editor). The GUI honours
/// `CRABBY_TERMINAL_SESSION=<path>` over this, and
/// `CRABBY_TERMINAL_SESSION=off` disables persistence entirely.
pub fn default_session_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("crabby-terminal/session.txt"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("CrabbyTerminal/session.txt"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h).join("Library/Application Support/CrabbyTerminal/session.txt")
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".config/crabby-terminal/session.txt"))
    }
}

/// Points without a trailing `.0` for whole sizes (13, 14.5).
fn format_points(size: f32) -> String {
    let s = format!("{size:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn profile_key(kind: ProfileKind) -> &'static str {
    match kind {
        ProfileKind::PowerShell => "powershell",
        ProfileKind::Bash => "bash",
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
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
        let mut layout = SplitLayout::new(SplitOrientation::Stacked);
        layout.ratio = 0.35;
        layout.focus = PaneFocus::Primary;
        SessionState {
            tabs: vec![
                TabState {
                    profile: ProfileKind::PowerShell,
                    cwd: PathBuf::from(r"C:\Users\roshan\dev"),
                    title: "pwsh — dev".to_string(),
                },
                TabState {
                    profile: ProfileKind::Bash,
                    cwd: PathBuf::from("/home/roshan/my dir"),
                    title: String::new(),
                },
            ],
            active: 1,
            font_size: 16.0,
            split: Some(SplitState {
                layout,
                secondary: TabState {
                    profile: ProfileKind::Bash,
                    cwd: PathBuf::from("/tmp"),
                    title: String::new(),
                },
            }),
        }
    }

    #[test]
    fn round_trip() {
        let state = sample();
        let text = state.serialize();
        let back = SessionState::parse(&text).unwrap();
        assert_eq!(back.tabs.len(), 2);
        assert_eq!(back.active, 1);
        assert_eq!(back.font_size, 16.0);
        assert_eq!(back.tabs[0], state.tabs[0]);
        assert_eq!(back.tabs[1].cwd, PathBuf::from("/home/roshan/my dir"));
        let split = back.split.unwrap();
        assert_eq!(split.layout.orientation, SplitOrientation::Stacked);
        assert!((split.layout.ratio - 0.35).abs() < 0.001);
        assert_eq!(split.layout.focus, PaneFocus::Primary);
        assert_eq!(split.secondary.cwd, PathBuf::from("/tmp"));
    }

    #[test]
    fn escapes_and_malformed_lines() {
        let mut state = sample();
        state.tabs[0].title = "weird\t title\nline".to_string();
        state.split = None;
        let mut text = state.serialize();
        text.push_str("garbage line\ntab\tunknown-profile\t/x\t\n");
        let back = SessionState::parse(&text).unwrap();
        assert_eq!(back.tabs.len(), 2);
        assert_eq!(back.tabs[0].title, "weird\t title\nline");
    }

    #[test]
    fn version_and_header_refused() {
        assert!(SessionState::parse("hello\n").is_err());
        assert!(SessionState::parse("crabby-terminal-session 99\ntab\tbash\t/tmp\t\n").is_err());
        assert!(SessionState::parse("crabby-terminal-session 1\nactive 0\n").is_err());
        // Active index clamped.
        let s = SessionState::parse("crabby-terminal-session 1\nactive 9\ntab\tbash\t/tmp\t\n")
            .unwrap();
        assert_eq!(s.active, 0);
    }

    #[test]
    fn font_size_round_trip_clamp_and_legacy_default() {
        // Round-trip, including a fractional size.
        let mut state = sample();
        state.font_size = 14.5;
        let back = SessionState::parse(&state.serialize()).unwrap();
        assert_eq!(back.font_size, 14.5);
        // Legacy file without the line: default size.
        let legacy =
            SessionState::parse("crabby-terminal-session 1\nactive 0\ntab\tbash\t/tmp\t\n")
                .unwrap();
        assert_eq!(legacy.font_size, crate::FONT_SIZE);
        // Out-of-range and non-finite values are clamped/defaulted
        // on parse, and clamp_font_size agrees for the zoom keys.
        for (line, want) in [
            ("font-size 100", MAX_FONT_SIZE),
            ("font-size 2", MIN_FONT_SIZE),
            ("font-size NaN", crate::FONT_SIZE),
            ("font-size inf", crate::FONT_SIZE),
            ("font-size banana", crate::FONT_SIZE),
        ] {
            let text = format!("crabby-terminal-session 1\nactive 0\n{line}\ntab\tbash\t/tmp\t\n");
            assert_eq!(
                SessionState::parse(&text).unwrap().font_size,
                want,
                "{line}"
            );
        }
        assert_eq!(clamp_font_size(9.0), 9.0);
        assert_eq!(clamp_font_size(28.0), 28.0);
        assert_eq!(clamp_font_size(f32::NAN), crate::FONT_SIZE);
        // Serializing an out-of-range in-memory size clamps too.
        state.font_size = 99.0;
        assert!(state.serialize().contains("font-size 28\n"));
    }

    #[test]
    fn repair_missing_cwds() {
        let mut state = sample();
        let fallback = std::env::temp_dir();
        let n = state.repair_cwds(&fallback);
        // C:\… and /home/roshan/my dir and /tmp: at least the
        // first two remap on this machine; /tmp exists.
        assert!(n >= 2);
        assert!(state.tabs.iter().all(|t| t.cwd.is_dir()));
    }
}

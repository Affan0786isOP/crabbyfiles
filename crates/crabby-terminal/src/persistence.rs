//! Pane/tab layout persistence: save the window shape (tabs,
//! profiles, working directories, split orientation/ratio/focus,
//! active tab) to a small versioned text file and restore it.
//!
//! Format (v1), one record per line, tab-separated, with `\\`,
//! `\t`, `\n` escaping in string fields:
//! ```text
//! crabby-terminal-session 1
//! active <index>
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
}

impl SessionState {
    pub fn new(tabs: Vec<TabState>, active: usize) -> SessionState {
        SessionState {
            tabs,
            active,
            split: None,
        }
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("crabby-terminal-session 1\n");
        out.push_str(&format!("active {}\n", self.active));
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

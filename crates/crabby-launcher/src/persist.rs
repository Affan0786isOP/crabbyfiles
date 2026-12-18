//! Launcher preferences: Start-menu style, pinned order and
//! usage history, in a strict line-oriented store with atomic
//! save (write temp, then rename), following the suite pattern.
//!
//! Format (one record per line, `#` comments allowed):
//! ```text
//! crabby-launcher 1
//! style windows|linux|crabby
//! pin <app-id>
//! usage <app-id> <launches> <last-launched-unix>
//! group\t<escaped name>\t<app-id,app-id,...>   (pin groups)
//! ```
//! Unknown lines are ignored on load (forward compatibility);
//! a bad header is an error.

use std::path::Path;

use crate::registry::{Registry, Usage};
use crate::start::StartLayout;

/// Customizable Start-menu presentation. The default follows
/// the host OS convention (Windows style on Windows, Linux
/// style elsewhere); the Crabby crab style is always available
/// as an explicit choice. The Start button glyph follows the
/// style: four panes, app grid, or the crab mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartStyle {
    Windows,
    Linux,
    Crabby,
}

impl StartStyle {
    pub const ALL: [StartStyle; 3] = [StartStyle::Windows, StartStyle::Linux, StartStyle::Crabby];

    pub fn label(self) -> &'static str {
        match self {
            StartStyle::Windows => "Windows",
            StartStyle::Linux => "Linux",
            StartStyle::Crabby => "Crabby",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            StartStyle::Windows => "windows",
            StartStyle::Linux => "linux",
            StartStyle::Crabby => "crabby",
        }
    }

    pub fn from_slug(s: &str) -> Option<StartStyle> {
        match s.trim().to_ascii_lowercase().as_str() {
            "windows" | "win" => Some(StartStyle::Windows),
            "linux" => Some(StartStyle::Linux),
            "crabby" | "crab" => Some(StartStyle::Crabby),
            _ => None,
        }
    }

    /// Host-convention default: Windows style on Windows, Linux
    /// style on Linux and other Unix. Crabby is opt-in.
    pub fn host_default() -> StartStyle {
        if cfg!(target_os = "windows") {
            StartStyle::Windows
        } else {
            StartStyle::Linux
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            StartStyle::Windows => "Pinned tiles with Recommended and All apps",
            StartStyle::Linux => "Category sidebar with an app grid",
            StartStyle::Crabby => "Crab header with pinned, frequent and all apps",
        }
    }
}

/// Persisted launcher state.
#[derive(Clone, Debug, PartialEq)]
pub struct LauncherPrefs {
    pub style: StartStyle,
    pub pinned: Vec<String>,
    pub usage: Vec<(String, Usage)>,
    /// Start pin groups (folders); pruned against `pinned`
    /// on apply so stale groups cannot resurrect unpinned apps.
    pub layout: StartLayout,
}

impl Default for LauncherPrefs {
    fn default() -> Self {
        Self {
            style: StartStyle::host_default(),
            pinned: Vec::new(),
            usage: Vec::new(),
            layout: StartLayout::new(),
        }
    }
}

impl LauncherPrefs {
    /// Snapshot prefs from a live registry.
    pub fn from_registry(style: StartStyle, reg: &Registry) -> Self {
        Self {
            style,
            pinned: reg.pinned.clone(),
            usage: reg.usage.iter().map(|(id, u)| (id.clone(), *u)).collect(),
            layout: StartLayout::new(),
        }
    }

    /// Apply to a registry. Pinned/usage ids that no longer
    /// resolve are kept in the prefs file but skipped here, so
    /// reinstalling an app restores its pin.
    pub fn apply_to(&self, reg: &mut Registry) {
        if !self.pinned.is_empty() {
            reg.pinned = self
                .pinned
                .iter()
                .filter(|id| reg.get(id).is_some())
                .cloned()
                .collect();
        }
        for (id, u) in &self.usage {
            if reg.get(id).is_some() {
                reg.usage.insert(id.clone(), *u);
            }
        }
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("crabby-launcher 1\n");
        out.push_str(&format!("style {}\n", self.style.slug()));
        for id in &self.pinned {
            out.push_str(&format!("pin {id}\n"));
        }
        for (id, u) in &self.usage {
            out.push_str(&format!(
                "usage {id} {} {}\n",
                u.launches, u.last_launched_unix
            ));
        }
        out.push_str(&self.layout.serialize_lines());
        out
    }

    pub fn deserialize(text: &str) -> Result<LauncherPrefs, String> {
        let mut prefs = LauncherPrefs::default();
        let mut saw_header = false;
        for raw in text.lines() {
            if raw.starts_with("group\t") {
                if let Some(group) = StartLayout::parse_line(raw) {
                    if prefs.layout.groups.len() < crate::start::MAX_PIN_GROUPS
                        && !prefs
                            .layout
                            .groups
                            .iter()
                            .any(|g| g.name.eq_ignore_ascii_case(&group.name))
                    {
                        prefs.layout.groups.push(group);
                    }
                }
                continue;
            }
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            match parts.next() {
                Some("crabby-launcher") => {
                    let version = parts.next().unwrap_or("");
                    if version != "1" {
                        return Err(format!("unsupported launcher store version {version:?}"));
                    }
                    saw_header = true;
                }
                Some("style") => {
                    if let Some(style) = parts.next().and_then(StartStyle::from_slug) {
                        prefs.style = style;
                    }
                }
                Some("pin") => {
                    if let Some(id) = parts.next() {
                        if !prefs.pinned.iter().any(|p| p == id) {
                            prefs.pinned.push(id.to_string());
                        }
                    }
                }
                Some("usage") => {
                    if let (Some(id), Some(n), Some(t)) = (parts.next(), parts.next(), parts.next())
                    {
                        if let (Ok(launches), Ok(last)) = (n.parse::<u32>(), t.parse::<i64>()) {
                            prefs.usage.push((
                                id.to_string(),
                                Usage {
                                    launches,
                                    last_launched_unix: last,
                                },
                            ));
                        }
                    }
                }
                // Unknown record: ignore for forward compatibility.
                _ => {}
            }
        }
        if !saw_header {
            return Err("not a crabby-launcher store (missing header)".into());
        }
        Ok(prefs)
    }
}

/// Load prefs from `path`. A missing file is an error the caller
/// treats as "fresh profile".
pub fn load_prefs(path: &Path) -> Result<LauncherPrefs, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    LauncherPrefs::deserialize(&text)
}

/// Save prefs atomically: write a sibling temp file, then rename.
pub fn save_prefs(prefs: &LauncherPrefs, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, prefs.serialize())
        .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("could not save {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_roundtrip_and_apply() {
        let mut reg = Registry::with_suite();
        reg.record_launch("suite:clock", 1_797_372_330);
        reg.record_launch("suite:clock", 1_797_372_400);
        let prefs = LauncherPrefs::from_registry(StartStyle::Crabby, &reg);
        let text = prefs.serialize();
        let back = LauncherPrefs::deserialize(&text).unwrap();
        assert_eq!(back, prefs);

        let mut reg2 = Registry::with_suite();
        reg2.pinned.clear();
        back.apply_to(&mut reg2);
        assert_eq!(reg2.pinned, reg.pinned);
        assert_eq!(reg2.usage["suite:clock"].launches, 2);

        // Bad header / version refused; unknown lines ignored.
        assert!(LauncherPrefs::deserialize("style linux\n").is_err());
        assert!(LauncherPrefs::deserialize("crabby-launcher 99\n").is_err());
        let ok = LauncherPrefs::deserialize(
            "crabby-launcher 1\nfuture-record x y\nstyle crab\npin suite:files\npin suite:files\n",
        )
        .unwrap();
        assert_eq!(ok.style, StartStyle::Crabby);
        assert_eq!(ok.pinned, vec!["suite:files"]);
    }

    #[test]
    fn start_style_slugs() {
        for style in StartStyle::ALL {
            assert_eq!(StartStyle::from_slug(style.slug()), Some(style));
        }
        assert_eq!(StartStyle::from_slug("crab"), Some(StartStyle::Crabby));
        assert_eq!(StartStyle::from_slug("nope"), None);
        // Host default is a convention style, never Crabby.
        assert_ne!(StartStyle::host_default(), StartStyle::Crabby);
    }
}

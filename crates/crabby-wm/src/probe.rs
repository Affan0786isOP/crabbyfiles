//! Real host readout, honestly labelled.
//!
//! What is actually read from the machine (Linux): session
//! environment (`DISPLAY`, `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE`,
//! `XDG_CURRENT_DESKTOP`), connected DRM outputs from
//! `/sys/class/drm` (status + first mode), and a scan of
//! `/proc/*/comm` for known compositor/window-manager processes.
//!
//! What is NOT done: this crate does not speak any compositor
//! control protocol, so it cannot enumerate or move real
//! windows. The control paths, in the order they would be
//! wired, are:
//!
//! * X11: EWMH on the root window — `_NET_CLIENT_LIST`,
//!   `_NET_ACTIVE_WINDOW`, `_NET_WM_DESKTOP`, `_NET_NUMBER_OF_
//!   DESKTOPS`, `_NET_DESKTOP_NAMES`, `_NET_WORKAREA`,
//!   `_NET_MOVERESIZE_WINDOW`, `_NET_CLOSE_WINDOW` (a request to
//!   the WM, never a kill). Any X client may read these; the
//!   platform crate already has an X11 client for its own
//!   window, so this is the shortest path.
//! * Wayland: there is no generic window list by design.
//!   `wlr-foreign-toplevel-management-unstable-v1` (wlroots:
//!   sway, Hyprland, labwc) lists/activates/closes toplevels;
//!   `ext-workspace-v1` lists/activates workspaces. GNOME/Mutter
//!   and KDE/KWin expose neither to arbitrary clients — KWin
//!   has a D-Bus/scripting interface, GNOME needs a shell
//!   extension. A Crabby compositor (the long-term suite plan)
//!   would implement the model natively.
//! * Windows: `EnumWindows` + `GetWindowPlacement` /
//!   `SetWindowPos`, virtual desktops via the undocumented
//!   `IVirtualDesktopManager` COM interface (documented
//!   `MoveWindowToDesktop` only), Alt-Tab is the shell's.
//! * macOS: Accessibility API (`AXUIElement`) for other apps'
//!   windows, Spaces are not publicly enumerable.
//!
//! Until one of those lands, the window model is exactly that:
//! a model, and the UI says so.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKind {
    X11,
    Wayland,
    /// Neither DISPLAY nor WAYLAND_DISPLAY: headless / TTY / VM.
    None,
    /// Non-Linux host; session detection is not implemented.
    OtherOs,
}

impl SessionKind {
    pub fn label(self) -> &'static str {
        match self {
            SessionKind::X11 => "X11",
            SessionKind::Wayland => "Wayland",
            SessionKind::None => "No graphical session detected",
            SessionKind::OtherOs => "Non-Linux host (not probed)",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrmOutput {
    pub connector: String,
    pub connected: bool,
    pub mode: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionProbe {
    pub kind: SessionKind,
    pub display: Option<String>,
    pub wayland_display: Option<String>,
    pub desktop: Option<String>,
    pub compositor: Option<String>,
    pub drm_outputs: Vec<DrmOutput>,
}

impl SessionProbe {
    /// One-line honest summary for the status bar / sidebar.
    pub fn summary(&self) -> String {
        let mut parts = vec![self.kind.label().to_string()];
        if let Some(d) = &self.desktop {
            parts.push(d.clone());
        }
        if let Some(c) = &self.compositor {
            parts.push(format!("compositor: {c}"));
        }
        let connected = self.drm_outputs.iter().filter(|o| o.connected).count();
        if !self.drm_outputs.is_empty() {
            parts.push(format!("{connected} DRM output(s) connected"));
        }
        parts.join(" · ")
    }

    /// The control channel that *would* be used on this host,
    /// and its current status. Control is model-only today;
    /// X11/EWMH listing is real and read-only.
    pub fn control_path(&self) -> &'static str {
        match self.kind {
            SessionKind::X11 => {
                "Model canvas; real windows list read-only via X11/EWMH (--list-windows). Control not wired."
            }
            SessionKind::Wayland => {
                "Model only. Control path: wlr-foreign-toplevel + ext-workspace (wlroots) or compositor D-Bus — not wired yet."
            }
            SessionKind::None => {
                "Model only. No graphical session on this host; nothing to control."
            }
            SessionKind::OtherOs => {
                "Model only. Control path: Win32 EnumWindows/SetWindowPos or macOS Accessibility — not wired yet."
            }
        }
    }
}

/// Classify from environment pairs (pure, testable).
pub fn classify(
    env: &dyn Fn(&str) -> Option<String>,
) -> (SessionKind, Option<String>, Option<String>) {
    let display = env("DISPLAY").filter(|s| !s.is_empty());
    let wayland = env("WAYLAND_DISPLAY").filter(|s| !s.is_empty());
    let session = env("XDG_SESSION_TYPE").unwrap_or_default();
    let kind = if session.eq_ignore_ascii_case("wayland") || wayland.is_some() {
        SessionKind::Wayland
    } else if session.eq_ignore_ascii_case("x11") || display.is_some() {
        SessionKind::X11
    } else {
        SessionKind::None
    };
    (kind, display, wayland)
}

pub fn parse_mode(s: &str) -> Option<(u32, u32)> {
    let first = s.lines().next()?.trim();
    let (w, h) = first.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

const COMPOSITORS: &[&str] = &[
    "sway",
    "Hyprland",
    "labwc",
    "wayfire",
    "river",
    "kwin_wayland",
    "kwin_x11",
    "mutter",
    "gnome-shell",
    "openbox",
    "i3",
    "bspwm",
    "awesome",
    "dwm",
    "xfwm4",
    "marco",
    "cinnamon",
    "weston",
    "crabby-shell",
];

pub fn known_compositor(comm: &str) -> Option<&'static str> {
    COMPOSITORS.iter().find(|c| **c == comm.trim()).copied()
}

fn read_drm(root: &Path) -> Vec<DrmOutput> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // card0-HDMI-A-1 style entries carry status/modes.
        if !name.starts_with("card") || !name.contains('-') {
            continue;
        }
        let dir = entry.path();
        let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
        let modes = std::fs::read_to_string(dir.join("modes")).unwrap_or_default();
        out.push(DrmOutput {
            connector: name,
            connected: status.trim() == "connected",
            mode: parse_mode(&modes),
        });
    }
    out.sort_by(|a, b| a.connector.cmp(&b.connector));
    out
}

fn scan_compositor(proc_root: &Path) -> Option<String> {
    let entries = std::fs::read_dir(proc_root).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
            if let Some(c) = known_compositor(&comm) {
                return Some(c.to_string());
            }
        }
    }
    None
}

/// Probe the real host. Read-only; safe anywhere.
pub fn probe_host() -> SessionProbe {
    if !cfg!(target_os = "linux") {
        return SessionProbe {
            kind: SessionKind::OtherOs,
            display: None,
            wayland_display: None,
            desktop: None,
            compositor: None,
            drm_outputs: Vec::new(),
        };
    }
    let (kind, display, wayland_display) = classify(&|k| std::env::var(k).ok());
    SessionProbe {
        kind,
        display,
        wayland_display,
        desktop: std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .filter(|s| !s.is_empty()),
        compositor: scan_compositor(Path::new("/proc")),
        drm_outputs: read_drm(Path::new("/sys/class/drm")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| map.get(k).cloned()
    }

    #[test]
    fn classify_sessions() {
        assert_eq!(classify(&env(&[("DISPLAY", ":0")])).0, SessionKind::X11);
        assert_eq!(
            classify(&env(&[("WAYLAND_DISPLAY", "wayland-1"), ("DISPLAY", ":0")])).0,
            SessionKind::Wayland,
            "XWayland DISPLAY must not mask a Wayland session"
        );
        assert_eq!(
            classify(&env(&[("XDG_SESSION_TYPE", "tty")])).0,
            SessionKind::None
        );
        assert_eq!(classify(&env(&[])).0, SessionKind::None);
    }

    #[test]
    fn parse_modes_and_compositors() {
        assert_eq!(parse_mode("1920x1080\n1280x720\n"), Some((1920, 1080)));
        assert_eq!(parse_mode(""), None);
        assert_eq!(parse_mode("garbage"), None);
        assert_eq!(known_compositor("sway\n"), Some("sway"));
        assert_eq!(known_compositor("bash"), None);
    }

    #[test]
    fn probe_host_is_honest_and_never_panics() {
        let probe = probe_host();
        assert!(
            probe.control_path().contains("not wired")
                || probe.control_path().contains("nothing to control")
        );
        assert!(!probe.summary().is_empty());
    }
}

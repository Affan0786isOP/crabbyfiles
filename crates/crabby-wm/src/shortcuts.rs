//! Keyboard shortcut registry: chord parsing/formatting,
//! conflict detection, and the default Crabby WM keymap.
//! Registration is model-only until a compositor/global-hotkey
//! channel exists (see `probe`); conflicts are still detected
//! here so the keymap is always internally consistent.

use crate::model::{Direction, LayoutKind, SnapZone};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub sup: bool,
    /// Canonical key name: "Tab", "Left", "1", "H", "Space", ...
    pub key: String,
}

impl Chord {
    pub fn new(key: &str) -> Chord {
        Chord {
            ctrl: false,
            alt: false,
            shift: false,
            sup: false,
            key: canonical_key(key),
        }
    }
    pub fn alt(key: &str) -> Chord {
        Chord {
            alt: true,
            ..Chord::new(key)
        }
    }
    pub fn sup(key: &str) -> Chord {
        Chord {
            sup: true,
            ..Chord::new(key)
        }
    }
    pub fn sup_shift(key: &str) -> Chord {
        Chord {
            sup: true,
            shift: true,
            ..Chord::new(key)
        }
    }

    /// Parse "Super+Shift+1", "Alt+Tab", "Ctrl+Alt+T".
    /// "Win"/"Meta"/"Cmd" are accepted aliases for Super.
    pub fn parse(s: &str) -> Result<Chord, String> {
        let mut chord = Chord::new("");
        let parts: Vec<&str> = s
            .split('+')
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .collect();
        if parts.is_empty() {
            return Err("empty chord".into());
        }
        for part in &parts[..parts.len() - 1] {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => chord.ctrl = true,
                "alt" => chord.alt = true,
                "shift" => chord.shift = true,
                "super" | "win" | "meta" | "cmd" | "command" => chord.sup = true,
                other => return Err(format!("unknown modifier {other:?}")),
            }
        }
        chord.key = canonical_key(parts[parts.len() - 1]);
        if chord.key.is_empty() {
            return Err("chord has no key".into());
        }
        Ok(chord)
    }

    pub fn format(&self) -> String {
        let mut out = String::new();
        if self.ctrl {
            out.push_str("Ctrl+");
        }
        if self.alt {
            out.push_str("Alt+");
        }
        if self.sup {
            out.push_str("Super+");
        }
        if self.shift {
            out.push_str("Shift+");
        }
        out.push_str(&self.key);
        out
    }
}

fn canonical_key(k: &str) -> String {
    match k.trim().to_ascii_lowercase().as_str() {
        "tab" => "Tab".into(),
        "space" => "Space".into(),
        "enter" | "return" => "Enter".into(),
        "escape" | "esc" => "Escape".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        other if other.len() == 1 => other.to_ascii_uppercase(),
        other => {
            let mut c = other.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WmAction {
    AltTabNext,
    AltTabPrev,
    SwitchWorkspace(usize),
    MoveWindowToWorkspace(usize),
    FocusDirection(Direction),
    Snap(SnapZone),
    ToggleMaximize,
    Minimize,
    ToggleFullscreen,
    ToggleFloating,
    SetLayout(LayoutKind),
    /// Always routed through a confirmation dialog; the
    /// registry itself never closes anything.
    CloseWindow,
    WorkspaceOverview,
    NewWorkspace,
    SwapDirection(Direction),
    PromoteToMaster,
    RotateTiles(bool),
    CycleLayout(bool),
    /// Delta per-mille for the master-column share.
    AdjustMasterRatio(i32),
    AdjustMasterCount(i32),
    /// Delta pixels for inner+outer gaps.
    AdjustGaps(i32),
    /// Keyboard nudge of the focused window (dx, dy).
    MoveWindowBy(i32, i32),
    ResizeWindowBy(i32, i32),
}

impl WmAction {
    pub fn describe(&self) -> String {
        match self {
            WmAction::AltTabNext => "Alt-Tab switcher (next)".into(),
            WmAction::AltTabPrev => "Alt-Tab switcher (previous)".into(),
            WmAction::SwitchWorkspace(i) => format!("Switch to workspace {}", i + 1),
            WmAction::MoveWindowToWorkspace(i) => {
                format!("Move window to workspace {}", i + 1)
            }
            WmAction::FocusDirection(d) => format!("Focus {d:?}"),
            WmAction::Snap(z) => format!("Snap: {}", z.label()),
            WmAction::ToggleMaximize => "Maximize / restore".into(),
            WmAction::Minimize => "Minimize".into(),
            WmAction::ToggleFullscreen => "Fullscreen".into(),
            WmAction::ToggleFloating => "Toggle floating".into(),
            WmAction::SetLayout(l) => format!("Layout: {}", l.label()),
            WmAction::CloseWindow => "Close window (asks first)".into(),
            WmAction::WorkspaceOverview => "Workspace overview".into(),
            WmAction::NewWorkspace => "New workspace".into(),
            WmAction::SwapDirection(d) => format!("Swap window {d:?}"),
            WmAction::PromoteToMaster => "Promote to master".into(),
            WmAction::RotateTiles(f) => {
                if *f {
                    "Rotate tiles forward".into()
                } else {
                    "Rotate tiles back".into()
                }
            }
            WmAction::CycleLayout(f) => {
                if *f {
                    "Cycle layout".into()
                } else {
                    "Cycle layout back".into()
                }
            }
            WmAction::AdjustMasterRatio(d) => format!("Master ratio {d:+} per-mille"),
            WmAction::AdjustMasterCount(d) => format!("Master count {d:+}"),
            WmAction::AdjustGaps(d) => format!("Gaps {d:+}px"),
            WmAction::MoveWindowBy(dx, dy) => format!("Move window ({dx:+},{dy:+})"),
            WmAction::ResizeWindowBy(dw, dh) => format!("Resize window ({dw:+},{dh:+})"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ShortcutRegistry {
    entries: Vec<(Chord, WmAction)>,
}

impl ShortcutRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register, refusing a chord that is already bound (the
    /// existing binding is named in the error).
    pub fn register(&mut self, chord: Chord, action: WmAction) -> Result<(), String> {
        if let Some((_, existing)) = self.entries.iter().find(|(c, _)| *c == chord) {
            return Err(format!(
                "{} is already bound to {:?}",
                chord.format(),
                existing.describe()
            ));
        }
        self.entries.push((chord, action));
        Ok(())
    }

    /// Rebind: replace any existing binding for the chord.
    pub fn rebind(&mut self, chord: Chord, action: WmAction) {
        self.entries.retain(|(c, _)| *c != chord);
        self.entries.push((chord, action));
    }

    pub fn unregister(&mut self, chord: &Chord) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(c, _)| c != chord);
        self.entries.len() != before
    }

    pub fn lookup(&self, chord: &Chord) -> Option<&WmAction> {
        self.entries
            .iter()
            .find(|(c, _)| c == chord)
            .map(|(_, a)| a)
    }

    pub fn entries(&self) -> &[(Chord, WmAction)] {
        &self.entries
    }

    pub fn defaults() -> ShortcutRegistry {
        let mut r = ShortcutRegistry::new();
        let mut add = |chord: Chord, action: WmAction| {
            r.register(chord, action)
                .expect("default keymap has no conflicts");
        };
        add(Chord::alt("Tab"), WmAction::AltTabNext);
        add(
            Chord {
                alt: true,
                shift: true,
                ..Chord::new("Tab")
            },
            WmAction::AltTabPrev,
        );
        for i in 0..9 {
            add(
                Chord::sup(&(i + 1).to_string()),
                WmAction::SwitchWorkspace(i),
            );
            add(
                Chord::sup_shift(&(i + 1).to_string()),
                WmAction::MoveWindowToWorkspace(i),
            );
        }
        add(Chord::sup("H"), WmAction::FocusDirection(Direction::Left));
        add(Chord::sup("L"), WmAction::FocusDirection(Direction::Right));
        add(Chord::sup("K"), WmAction::FocusDirection(Direction::Up));
        add(Chord::sup("J"), WmAction::FocusDirection(Direction::Down));
        add(
            Chord::sup_shift("H"),
            WmAction::SwapDirection(Direction::Left),
        );
        add(
            Chord::sup_shift("L"),
            WmAction::SwapDirection(Direction::Right),
        );
        add(
            Chord::sup_shift("K"),
            WmAction::SwapDirection(Direction::Up),
        );
        add(
            Chord::sup_shift("J"),
            WmAction::SwapDirection(Direction::Down),
        );
        add(Chord::sup("Enter"), WmAction::PromoteToMaster);
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("Space")
            },
            WmAction::CycleLayout(true),
        );
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("H")
            },
            WmAction::AdjustMasterRatio(-25),
        );
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("L")
            },
            WmAction::AdjustMasterRatio(25),
        );
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("J")
            },
            WmAction::AdjustGaps(-2),
        );
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("K")
            },
            WmAction::AdjustGaps(2),
        );
        add(Chord::sup("Left"), WmAction::Snap(SnapZone::LeftHalf));
        add(Chord::sup("Right"), WmAction::Snap(SnapZone::RightHalf));
        add(Chord::sup("Up"), WmAction::ToggleMaximize);
        add(Chord::sup("Down"), WmAction::Minimize);
        add(Chord::sup("F"), WmAction::ToggleFullscreen);
        add(Chord::sup("Space"), WmAction::ToggleFloating);
        add(Chord::sup("Q"), WmAction::CloseWindow);
        add(Chord::sup("Tab"), WmAction::WorkspaceOverview);
        add(Chord::sup("N"), WmAction::NewWorkspace);
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("1")
            },
            WmAction::SetLayout(LayoutKind::Bsp),
        );
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("2")
            },
            WmAction::SetLayout(LayoutKind::Grid),
        );
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("3")
            },
            WmAction::SetLayout(LayoutKind::MasterStack),
        );
        add(
            Chord {
                sup: true,
                ctrl: true,
                ..Chord::new("4")
            },
            WmAction::SetLayout(LayoutKind::Floating),
        );
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_parse_format_roundtrip() {
        for s in [
            "Alt+Tab",
            "Super+Shift+1",
            "Ctrl+Alt+T",
            "Super+Space",
            "Super+H",
        ] {
            assert_eq!(Chord::parse(s).unwrap().format(), s);
        }
        assert_eq!(Chord::parse("win+left").unwrap(), Chord::sup("Left"));
        assert_eq!(Chord::parse("meta+esc").unwrap().key, "Escape");
        assert!(Chord::parse("Hyper+X").is_err());
        assert!(Chord::parse("").is_err());
    }

    #[test]
    fn registry_conflicts_and_defaults() {
        let mut r = ShortcutRegistry::defaults();
        assert_eq!(r.lookup(&Chord::alt("Tab")), Some(&WmAction::AltTabNext));
        assert_eq!(
            r.lookup(&Chord::sup("3")),
            Some(&WmAction::SwitchWorkspace(2))
        );
        assert_eq!(
            r.lookup(&Chord::sup_shift("3")),
            Some(&WmAction::MoveWindowToWorkspace(2))
        );
        // Duplicate registration is refused and names the holder.
        let err = r
            .register(Chord::alt("Tab"), WmAction::Minimize)
            .unwrap_err();
        assert!(err.contains("Alt+Tab"), "{err}");
        // Rebind replaces; unregister removes.
        r.rebind(Chord::alt("Tab"), WmAction::WorkspaceOverview);
        assert_eq!(
            r.lookup(&Chord::alt("Tab")),
            Some(&WmAction::WorkspaceOverview)
        );
        assert!(r.unregister(&Chord::alt("Tab")));
        assert!(r.lookup(&Chord::alt("Tab")).is_none());
        // Every default chord is unique (register would have
        // panicked otherwise) and described.
        assert!(r.entries().len() > 30);
        for (_, a) in r.entries() {
            assert!(!a.describe().is_empty());
        }
    }
}

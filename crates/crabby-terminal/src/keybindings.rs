//! Keybinding profiles: parse, canonicalise, and conflict-check
//! the terminal's keyboard shortcuts.
//!
//! The shortcuts themselves live in `main.rs` (hard-coded match
//! arms, documented in the crate README). This module is the
//! data layer underneath them: a chord type with one canonical
//! spelling (`Ctrl+Shift+T`, never `shift+ctrl+t` or
//! `CTRL+SHIFT+t`), the default binding table mirroring the
//! documented keys, conflict detection (two actions on one
//! chord; a binding that shadows a shell control key like
//! Ctrl+C), and a parser for user override lines
//! (`action = chord`, one per line) that reports every bad line
//! instead of failing on the first. The event loop consults
//! [`load_overrides`] at startup (config file beside the
//! session file, or `CRABBY_TERMINAL_KEYBINDINGS`), and
//! [`default_bindings`] is pinned by
//! tests so the README, the help text, and this table cannot
//! drift apart silently.
//!
//! Parsing is bounded and total: hostile config text yields
//! errors with line numbers, never a panic or an unbounded
//! allocation.

/// Override lines parsed from one config text.
pub const MAX_BINDING_LINES: usize = 512;
/// Characters in one chord spelling.
pub const MAX_CHORD_CHARS: usize = 64;

/// Modifier keys, as a set. `meta` is Cmd on macOS / Super
/// elsewhere; the terminal's own defaults do not use it, but
/// user bindings may.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    const fn new(ctrl: bool, shift: bool, alt: bool, meta: bool) -> Modifiers {
        Modifiers {
            ctrl,
            shift,
            alt,
            meta,
        }
    }
    pub const NONE: Modifiers = Modifiers::new(false, false, false, false);
    pub const CTRL: Modifiers = Modifiers::new(true, false, false, false);
    pub const CTRL_SHIFT: Modifiers = Modifiers::new(true, true, false, false);
    pub const ALT: Modifiers = Modifiers::new(false, false, true, false);
    pub const SHIFT: Modifiers = Modifiers::new(false, true, false, false);

    fn any(self) -> bool {
        self.ctrl || self.shift || self.alt || self.meta
    }
}

/// The non-modifier key of a chord. Character keys are stored
/// lowercase (`'t'`, never `'T'` — Shift is a modifier, so
/// `Ctrl+Shift+T` and `Ctrl+T` stay distinct chords).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    /// F1..=F24.
    F(u8),
    Tab,
    Enter,
    Escape,
    Space,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
}

impl Key {
    /// Canonical spelling: uppercase letter for chars, the
    /// usual name otherwise (`PageUp`, `F3`, `=`).
    pub fn label(self) -> String {
        match self {
            Key::Char(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase().to_string(),
            Key::Char(c) => c.to_string(),
            Key::F(n) => format!("F{n}"),
            Key::Tab => "Tab".into(),
            Key::Enter => "Enter".into(),
            Key::Escape => "Esc".into(),
            Key::Space => "Space".into(),
            Key::Backspace => "Backspace".into(),
            Key::Delete => "Delete".into(),
            Key::Insert => "Insert".into(),
            Key::Home => "Home".into(),
            Key::End => "End".into(),
            Key::PageUp => "PageUp".into(),
            Key::PageDown => "PageDown".into(),
            Key::Left => "Left".into(),
            Key::Right => "Right".into(),
            Key::Up => "Up".into(),
            Key::Down => "Down".into(),
        }
    }

    fn parse(token: &str) -> Option<Key> {
        let lower = token.to_ascii_lowercase();
        Some(match lower.as_str() {
            "tab" => Key::Tab,
            "enter" | "return" => Key::Enter,
            "esc" | "escape" => Key::Escape,
            "space" => Key::Space,
            "backspace" | "bksp" => Key::Backspace,
            "delete" | "del" => Key::Delete,
            "insert" | "ins" => Key::Insert,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" | "pgup" | "prior" => Key::PageUp,
            "pagedown" | "pgdn" | "next" => Key::PageDown,
            "left" => Key::Left,
            "right" => Key::Right,
            "up" => Key::Up,
            "down" => Key::Down,
            // Punctuation aliases people actually type.
            "plus" => Key::Char('='),
            "minus" => Key::Char('-'),
            "comma" => Key::Char(','),
            "period" | "dot" => Key::Char('.'),
            "slash" => Key::Char('/'),
            "backslash" => Key::Char('\\'),
            _ => {
                if let Some(rest) = lower.strip_prefix('f') {
                    if let Ok(n) = rest.parse::<u8>() {
                        if (1..=24).contains(&n) && rest.len() <= 2 {
                            return Some(Key::F(n));
                        }
                    }
                }
                let mut chars = token.chars();
                let c = chars.next()?;
                if chars.next().is_some() || c.is_control() || c.is_whitespace() {
                    return None;
                }
                Key::Char(c.to_ascii_lowercase())
            }
        })
    }
}

/// One keyboard chord: modifiers + key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub modifiers: Modifiers,
    pub key: Key,
}

impl Chord {
    pub const fn new(modifiers: Modifiers, key: Key) -> Chord {
        Chord { modifiers, key }
    }

    /// Canonical spelling, modifiers in Ctrl, Shift, Alt, Meta
    /// order: `Ctrl+Shift+T`, `Alt+1`, `Shift+PageUp`, `F3`.
    pub fn label(self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.modifiers.ctrl {
            parts.push("Ctrl");
        }
        if self.modifiers.shift {
            parts.push("Shift");
        }
        if self.modifiers.alt {
            parts.push("Alt");
        }
        if self.modifiers.meta {
            parts.push("Meta");
        }
        if parts.is_empty() {
            self.key.label()
        } else {
            format!("{}+{}", parts.join("+"), self.key.label())
        }
    }

    /// Parse a chord spelling. Modifier order and case do not
    /// matter; aliases (`control`, `option`, `cmd`, `super`,
    /// `pgup`, `return`, …) are accepted. A bare key with no
    /// modifier parses too — whether it may be *bound* is
    /// [`validate_binding`]'s question, not the parser's.
    pub fn parse(text: &str) -> Result<Chord, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("empty chord".into());
        }
        if text.chars().count() > MAX_CHORD_CHARS {
            return Err(format!("chord longer than {MAX_CHORD_CHARS} characters"));
        }
        // `Ctrl++` means Ctrl plus the '+' key spelled '=' on
        // most layouts; treat a trailing "++" as the plus key.
        let (body, plus_key) = match text.strip_suffix("++") {
            Some(head) => (head, true),
            None => (text, false),
        };
        let mut modifiers = Modifiers::NONE;
        let mut key: Option<Key> = if plus_key { Some(Key::Char('=')) } else { None };
        for token in body.split('+') {
            let token = token.trim();
            if token.is_empty() {
                return Err(format!("empty component in chord '{text}'"));
            }
            let lower = token.to_ascii_lowercase();
            let slot = match lower.as_str() {
                "ctrl" | "control" | "ctl" => Some(&mut modifiers.ctrl),
                "shift" => Some(&mut modifiers.shift),
                "alt" | "option" | "opt" => Some(&mut modifiers.alt),
                "meta" | "cmd" | "command" | "super" | "win" => Some(&mut modifiers.meta),
                _ => None,
            };
            if let Some(slot) = slot {
                if *slot {
                    return Err(format!("duplicate modifier '{token}' in chord '{text}'"));
                }
                *slot = true;
                continue;
            }
            if key.is_some() {
                return Err(format!("more than one key in chord '{text}'"));
            }
            key = Some(
                Key::parse(token)
                    .ok_or_else(|| format!("unknown key '{token}' in chord '{text}'"))?,
            );
        }
        match key {
            Some(key) => Ok(Chord { modifiers, key }),
            None => Err(format!("chord '{text}' has modifiers but no key")),
        }
    }

    /// True for chords a shell program expects to receive:
    /// Ctrl+letter control codes (Ctrl+C interrupt, Ctrl+D
    /// EOF, Ctrl+Z suspend, …), Ctrl+[ (Esc), Ctrl+Space
    /// (NUL), and unmodified typing keys. Binding a terminal
    /// action to one of these steals it from every program in
    /// the pane, so defaults never do and overrides are
    /// flagged by [`validate_binding`]. Ctrl+Shift+letter is
    /// the conventional escape hatch and is not reserved.
    pub fn is_shell_reserved(self) -> bool {
        let m = self.modifiers;
        if !m.any() {
            // Plain keys belong to the program, except the
            // function/navigation keys terminals conventionally
            // intercept in some contexts — still flag chars and
            // editing keys, allow F-keys and navigation.
            return matches!(
                self.key,
                Key::Char(_) | Key::Tab | Key::Enter | Key::Space | Key::Backspace
            );
        }
        if m.ctrl && !m.shift && !m.alt && !m.meta {
            return match self.key {
                Key::Char(c) => {
                    c.is_ascii_alphabetic() || matches!(c, '[' | '\\' | ']' | '^' | '_')
                }
                Key::Space => true,
                _ => false,
            };
        }
        false
    }
}

/// Terminal actions a chord can be bound to. Mirrors the
/// documented shortcuts; `name()` is the stable config-file
/// spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    JumpTab(u8), // Alt+1..9
    ReopenClosedTab,
    DuplicateTab,
    RenameTab,
    Find,
    CycleTheme,
    CopyLastCommandOutput,
    ExportTranscript,
    Copy,
    Paste,
    FontIncrease,
    FontDecrease,
    FontReset,
    Settings,
    ClosePane,
    PrevPrompt,
    NextPrompt,
    ScrollPageUp,
    ScrollPageDown,
    SplitRight,
    SplitDown,
    ToggleBookmark,
    NextBookmark,
    PrevBookmark,
}

impl Action {
    pub fn name(self) -> String {
        match self {
            Action::NewTab => "new-tab".into(),
            Action::CloseTab => "close-tab".into(),
            Action::NextTab => "next-tab".into(),
            Action::PrevTab => "prev-tab".into(),
            Action::JumpTab(n) => format!("jump-tab-{n}"),
            Action::ReopenClosedTab => "reopen-closed-tab".into(),
            Action::DuplicateTab => "duplicate-tab".into(),
            Action::RenameTab => "rename-tab".into(),
            Action::Find => "find".into(),
            Action::CycleTheme => "cycle-theme".into(),
            Action::CopyLastCommandOutput => "copy-last-command-output".into(),
            Action::ExportTranscript => "export-transcript".into(),
            Action::Copy => "copy".into(),
            Action::Paste => "paste".into(),
            Action::FontIncrease => "font-increase".into(),
            Action::FontDecrease => "font-decrease".into(),
            Action::FontReset => "font-reset".into(),
            Action::Settings => "settings".into(),
            Action::ClosePane => "close-pane".into(),
            Action::PrevPrompt => "prev-prompt".into(),
            Action::NextPrompt => "next-prompt".into(),
            Action::ScrollPageUp => "scroll-page-up".into(),
            Action::ScrollPageDown => "scroll-page-down".into(),
            Action::SplitRight => "split-right".into(),
            Action::SplitDown => "split-down".into(),
            Action::ToggleBookmark => "toggle-bookmark".into(),
            Action::NextBookmark => "next-bookmark".into(),
            Action::PrevBookmark => "prev-bookmark".into(),
        }
    }

    pub fn parse(name: &str) -> Option<Action> {
        let name = name.trim().to_ascii_lowercase().replace('_', "-");
        if let Some(rest) = name.strip_prefix("jump-tab-") {
            let n: u8 = rest.parse().ok()?;
            return (1..=9).contains(&n).then_some(Action::JumpTab(n));
        }
        Some(match name.as_str() {
            "new-tab" => Action::NewTab,
            "close-tab" => Action::CloseTab,
            "next-tab" => Action::NextTab,
            "prev-tab" | "previous-tab" => Action::PrevTab,
            "reopen-closed-tab" | "reopen-tab" => Action::ReopenClosedTab,
            "duplicate-tab" => Action::DuplicateTab,
            "rename-tab" => Action::RenameTab,
            "find" => Action::Find,
            "cycle-theme" => Action::CycleTheme,
            "copy-last-command-output" => Action::CopyLastCommandOutput,
            "export-transcript" => Action::ExportTranscript,
            "copy" => Action::Copy,
            "paste" => Action::Paste,
            "font-increase" => Action::FontIncrease,
            "font-decrease" => Action::FontDecrease,
            "font-reset" => Action::FontReset,
            "settings" => Action::Settings,
            "close-pane" => Action::ClosePane,
            "prev-prompt" | "previous-prompt" => Action::PrevPrompt,
            "next-prompt" => Action::NextPrompt,
            "scroll-page-up" => Action::ScrollPageUp,
            "scroll-page-down" => Action::ScrollPageDown,
            "split-right" => Action::SplitRight,
            "split-down" => Action::SplitDown,
            "toggle-bookmark" => Action::ToggleBookmark,
            "next-bookmark" => Action::NextBookmark,
            "prev-bookmark" | "previous-bookmark" => Action::PrevBookmark,
            _ => return None,
        })
    }
}

/// One action bound to one chord. An action may appear more
/// than once (alternate chords); a chord may not serve two
/// actions (see [`conflicts`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    pub chord: Chord,
}

/// The documented default shortcuts (README "Use" section).
/// Jump-tab is expanded to Alt+1..=Alt+9.
pub fn default_bindings() -> Vec<Binding> {
    use Action::*;
    use Key::*;
    let (cs, c) = (Modifiers::CTRL_SHIFT, Modifiers::CTRL);
    let b = |action, modifiers, key| Binding {
        action,
        chord: Chord::new(modifiers, key),
    };
    let mut out = vec![
        b(NewTab, cs, Char('t')),
        b(CloseTab, cs, Char('w')),
        b(NextTab, c, Tab),
        b(PrevTab, cs, Tab),
        b(ReopenClosedTab, cs, Char('u')),
        b(DuplicateTab, cs, Char('d')),
        b(RenameTab, cs, Char('r')),
        b(Find, cs, Char('f')),
        b(CycleTheme, cs, Char('l')),
        b(CopyLastCommandOutput, cs, Char('o')),
        b(ExportTranscript, cs, Char('e')),
        b(Copy, cs, Char('c')),
        b(Paste, cs, Char('v')),
        b(FontIncrease, c, Char('=')),
        b(FontDecrease, c, Char('-')),
        b(FontReset, c, Char('0')),
        b(Settings, c, Char(',')),
        b(ClosePane, cs, Char('x')),
        b(PrevPrompt, c, Up),
        b(NextPrompt, c, Down),
        b(ScrollPageUp, Modifiers::SHIFT, PageUp),
        b(ScrollPageDown, Modifiers::SHIFT, PageDown),
        b(
            SplitRight,
            Modifiers {
                alt: true,
                shift: true,
                ..Modifiers::NONE
            },
            Char('='),
        ),
        b(
            SplitDown,
            Modifiers {
                alt: true,
                shift: true,
                ..Modifiers::NONE
            },
            Char('-'),
        ),
        b(ToggleBookmark, cs, Char('b')),
        b(NextBookmark, cs, Char(']')),
        b(PrevBookmark, cs, Char('[')),
    ];
    for n in 1..=9u8 {
        out.push(b(JumpTab(n), Modifiers::ALT, Char((b'0' + n) as char)));
    }
    out
}

/// A problem in a binding table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conflict {
    /// Two different actions claim the same chord; only one
    /// can win, so the table is ambiguous.
    DuplicateChord {
        chord: Chord,
        first: Action,
        second: Action,
    },
    /// The same action+chord pair listed twice (harmless, but
    /// almost certainly a config mistake).
    Redundant { action: Action, chord: Chord },
    /// The chord is one shell programs expect to receive
    /// (see [`Chord::is_shell_reserved`]).
    ShellReserved { action: Action, chord: Chord },
}

impl Conflict {
    pub fn describe(&self) -> String {
        match self {
            Conflict::DuplicateChord {
                chord,
                first,
                second,
            } => format!(
                "{} is bound to both {} and {}",
                chord.label(),
                first.name(),
                second.name()
            ),
            Conflict::Redundant { action, chord } => {
                format!("{} = {} is listed twice", action.name(), chord.label())
            }
            Conflict::ShellReserved { action, chord } => format!(
                "{} = {} steals a key shell programs expect",
                action.name(),
                chord.label()
            ),
        }
    }
}

/// Every conflict in `bindings`, in table order. The default
/// table has none (pinned by test).
pub fn conflicts(bindings: &[Binding]) -> Vec<Conflict> {
    let mut out = Vec::new();
    for (i, b) in bindings.iter().enumerate() {
        if b.chord.is_shell_reserved() {
            out.push(Conflict::ShellReserved {
                action: b.action,
                chord: b.chord,
            });
        }
        for prev in &bindings[..i] {
            if prev.chord == b.chord {
                if prev.action == b.action {
                    out.push(Conflict::Redundant {
                        action: b.action,
                        chord: b.chord,
                    });
                } else {
                    out.push(Conflict::DuplicateChord {
                        chord: b.chord,
                        first: prev.action,
                        second: b.action,
                    });
                }
                break;
            }
        }
    }
    out
}

/// Validate one proposed binding in isolation (the table-level
/// checks are [`conflicts`]).
pub fn validate_binding(binding: Binding) -> Result<(), String> {
    if binding.chord.is_shell_reserved() {
        return Err(Conflict::ShellReserved {
            action: binding.action,
            chord: binding.chord,
        }
        .describe());
    }
    Ok(())
}

/// Look up the action for a chord (first match wins; a table
/// with conflicts is the caller's bug, reported by
/// [`conflicts`] at load time).
pub fn lookup(bindings: &[Binding], chord: Chord) -> Option<Action> {
    bindings.iter().find(|b| b.chord == chord).map(|b| b.action)
}

/// Result of parsing user override text: the bindings that
/// parsed, plus one error per bad line (never fail-fast, so a
/// user fixing their config sees every problem at once).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedBindings {
    pub bindings: Vec<Binding>,
    pub errors: Vec<String>,
}

/// Parse override lines of the form `action = chord`.
/// Blank lines and `#` comments are skipped. This wrapper
/// drops the unbind list; callers that honour `action = none`
/// use [`parse_overrides`] directly.
pub fn parse_bindings(text: &str) -> ParsedBindings {
    let (parsed, _unbound) = parse_overrides(text);
    parsed
}

/// Parse overrides, returning (bindings+errors, unbound
/// actions). Bounded at [`MAX_BINDING_LINES`] non-comment
/// lines; beyond that one error notes the truncation.
pub fn parse_overrides(text: &str) -> (ParsedBindings, Vec<Action>) {
    let mut parsed = ParsedBindings::default();
    let mut unbound = Vec::new();
    let mut seen = 0usize;
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        seen += 1;
        if seen > MAX_BINDING_LINES {
            parsed.errors.push(format!(
                "line {}: more than {MAX_BINDING_LINES} binding lines; rest ignored",
                lineno + 1
            ));
            break;
        }
        let Some((name, chord_text)) = line.split_once('=') else {
            parsed.errors.push(format!(
                "line {}: expected 'action = chord', got '{line}'",
                lineno + 1
            ));
            continue;
        };
        let Some(action) = Action::parse(name) else {
            parsed.errors.push(format!(
                "line {}: unknown action '{}'",
                lineno + 1,
                name.trim()
            ));
            continue;
        };
        let chord_text = chord_text.trim();
        if chord_text.eq_ignore_ascii_case("none") || chord_text.is_empty() {
            unbound.push(action);
            continue;
        }
        match Chord::parse(chord_text) {
            Ok(chord) => parsed.bindings.push(Binding { action, chord }),
            Err(e) => parsed.errors.push(format!("line {}: {e}", lineno + 1)),
        }
    }
    (parsed, unbound)
}

/// Apply parsed overrides onto a base table: an override for
/// an action replaces *all* its base chords (so rebinding
/// `find` does not leave the old chord live), unbinds remove
/// the action entirely, and overrides for other actions are
/// appended. The result is not conflict-checked — call
/// [`conflicts`] on it and surface problems to the user.
pub fn apply_overrides(
    base: &[Binding],
    overrides: &[Binding],
    unbound: &[Action],
) -> Vec<Binding> {
    let replaced: Vec<Action> = overrides.iter().map(|b| b.action).collect();
    let mut out: Vec<Binding> = base
        .iter()
        .copied()
        .filter(|b| !replaced.contains(&b.action) && !unbound.contains(&b.action))
        .collect();
    out.extend(
        overrides
            .iter()
            .copied()
            .filter(|b| !unbound.contains(&b.action)),
    );
    out
}

/// Load a user override file's text into the live table:
/// defaults, with overrides applied and unbinds honoured.
/// An override that would steal a shell key or collide with
/// another action's chord is dropped (the default it tried
/// to replace is restored) and reported in the problems
/// list, so a bad config line can never leave the terminal
/// with an ambiguous or shell-breaking table. Parse errors
/// are reported the same way. Problems are capped so a
/// hostile file cannot flood the status bar.
pub fn load_overrides(text: &str) -> (Vec<Binding>, Vec<String>) {
    let (parsed, unbound) = parse_overrides(text);
    let mut problems: Vec<String> = parsed.errors;
    // Drop shell-reserved overrides up front.
    let mut overrides: Vec<Binding> = Vec::new();
    for binding in parsed.bindings {
        if binding.chord.is_shell_reserved() {
            problems.push(format!(
                "{} = {} steals a key shell programs expect; ignored",
                binding.action.name(),
                binding.chord.label()
            ));
        } else if overrides
            .iter()
            .any(|b: &Binding| b.action == binding.action && b.chord == binding.chord)
        {
            problems.push(format!(
                "{} = {} is listed twice; duplicate ignored",
                binding.action.name(),
                binding.chord.label()
            ));
        } else {
            overrides.push(binding);
        }
    }
    // Resolve chord collisions: an override colliding with a
    // *different* action (default or earlier override) is
    // dropped and that action keeps its default chords.
    loop {
        let table = apply_overrides(&default_bindings(), &overrides, &unbound);
        let collision = conflicts(&table).into_iter().find_map(|c| match c {
            Conflict::DuplicateChord { chord, .. } => Some(chord),
            _ => None,
        });
        let Some(chord) = collision else {
            problems.truncate(8);
            return (table, problems);
        };
        // The later override claiming the chord loses; a
        // collision between two overrides drops the second.
        let loser = overrides
            .iter()
            .rposition(|b| b.chord == chord)
            .expect("collision involves an override");
        let dropped = overrides.remove(loser);
        problems.push(format!(
            "{} = {} collides with another action; ignored",
            dropped.action.name(),
            dropped.chord.label()
        ));
        if problems.len() > 64 {
            // Pathological config: fall back to defaults
            // rather than looping over hundreds of lines.
            problems.truncate(8);
            return (default_bindings(), problems);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_canonicalisation() {
        for spelling in [
            "Ctrl+Shift+T",
            "shift+ctrl+t",
            "CONTROL+SHIFT+T",
            " ctrl + shift + t ",
        ] {
            let c = Chord::parse(spelling).unwrap();
            assert_eq!(c.label(), "Ctrl+Shift+T", "{spelling}");
        }
        assert_eq!(Chord::parse("alt+1").unwrap().label(), "Alt+1");
        assert_eq!(Chord::parse("option+pgup").unwrap().label(), "Alt+PageUp");
        assert_eq!(Chord::parse("cmd+k").unwrap().label(), "Meta+K");
        assert_eq!(Chord::parse("Ctrl++").unwrap().label(), "Ctrl+=");
        assert_eq!(Chord::parse("Ctrl+plus").unwrap().label(), "Ctrl+=");
        assert_eq!(Chord::parse("f3").unwrap().label(), "F3");
        assert_eq!(Chord::parse("Shift+Return").unwrap().label(), "Shift+Enter");
        // Round-trip every default.
        for b in default_bindings() {
            assert_eq!(Chord::parse(&b.chord.label()).unwrap(), b.chord);
        }
    }

    #[test]
    fn chord_parse_errors() {
        for bad in [
            "",
            "Ctrl+",
            "Ctrl+Shift",
            "Ctrl+Ctrl+T",
            "Ctrl+T+U",
            "Ctrl+banana",
            "Ctrl+F25",
            "Ctrl+F0",
            "+T",
        ] {
            assert!(Chord::parse(bad).is_err(), "{bad}");
        }
        assert!(Chord::parse(&"x".repeat(200)).is_err());
    }

    #[test]
    fn defaults_are_conflict_free_and_not_reserved() {
        let d = default_bindings();
        assert_eq!(conflicts(&d), Vec::new());
        // Spot-check the documented table.
        assert_eq!(
            lookup(&d, Chord::parse("Ctrl+Shift+F").unwrap()),
            Some(Action::Find)
        );
        assert_eq!(
            lookup(&d, Chord::parse("Alt+9").unwrap()),
            Some(Action::JumpTab(9))
        );
        assert_eq!(lookup(&d, Chord::parse("Ctrl+C").unwrap()), None);
    }

    #[test]
    fn shell_reserved_detection() {
        for reserved in ["Ctrl+C", "Ctrl+D", "Ctrl+Z", "Ctrl+[", "a", "Enter", "Tab"] {
            assert!(
                Chord::parse(reserved).unwrap().is_shell_reserved(),
                "{reserved}"
            );
        }
        for free in [
            "Ctrl+Shift+C",
            "Alt+C",
            "Ctrl+Tab",
            "F3",
            "Shift+PageUp",
            "Ctrl+1",
        ] {
            assert!(!Chord::parse(free).unwrap().is_shell_reserved(), "{free}");
        }
    }

    #[test]
    fn conflict_kinds() {
        let table = vec![
            Binding {
                action: Action::Find,
                chord: Chord::parse("Ctrl+Shift+F").unwrap(),
            },
            Binding {
                action: Action::NewTab,
                chord: Chord::parse("shift+ctrl+f").unwrap(),
            },
            Binding {
                action: Action::Find,
                chord: Chord::parse("Ctrl+Shift+F").unwrap(),
            },
            Binding {
                action: Action::Copy,
                chord: Chord::parse("Ctrl+C").unwrap(),
            },
        ];
        let c = conflicts(&table);
        assert!(c
            .iter()
            .any(|x| matches!(x, Conflict::DuplicateChord { .. })));
        assert!(c.iter().any(|x| matches!(x, Conflict::Redundant { .. })));
        assert!(c
            .iter()
            .any(|x| matches!(x, Conflict::ShellReserved { .. })));
        assert!(validate_binding(table[3]).is_err());
        assert!(validate_binding(table[0]).is_ok());
    }

    #[test]
    fn override_parsing_reports_every_bad_line() {
        let text = "\
# my bindings
find = Ctrl+Alt+F
bogus-action = Ctrl+T
new-tab Ctrl+T
copy = Ctrl+banana
paste = none
jump-tab-3 = Alt+3
";
        let (parsed, unbound) = parse_overrides(text);
        assert_eq!(parsed.bindings.len(), 2);
        assert_eq!(unbound, vec![Action::Paste]);
        assert_eq!(parsed.errors.len(), 3, "{:?}", parsed.errors);
        assert!(parsed.errors[0].contains("line 3"));
    }

    #[test]
    fn apply_overrides_replaces_and_unbinds() {
        let base = default_bindings();
        let (parsed, unbound) = parse_overrides("find = Ctrl+Alt+F\npaste = none\n");
        let table = apply_overrides(&base, &parsed.bindings, &unbound);
        assert_eq!(
            lookup(&table, Chord::parse("Ctrl+Alt+F").unwrap()),
            Some(Action::Find)
        );
        // Old find chord and paste are gone.
        assert_eq!(lookup(&table, Chord::parse("Ctrl+Shift+F").unwrap()), None);
        assert_eq!(lookup(&table, Chord::parse("Ctrl+Shift+V").unwrap()), None);
        // Untouched defaults remain; result is conflict-free.
        assert_eq!(
            lookup(&table, Chord::parse("Ctrl+Shift+T").unwrap()),
            Some(Action::NewTab)
        );
        assert_eq!(conflicts(&table), Vec::new());
    }

    #[test]
    fn action_names_round_trip() {
        for b in default_bindings() {
            assert_eq!(Action::parse(&b.action.name()), Some(b.action));
        }
        assert_eq!(Action::parse("jump-tab-0"), None);
        assert_eq!(Action::parse("jump-tab-10"), None);
        assert_eq!(Action::parse("NEW_TAB"), Some(Action::NewTab));
    }

    #[test]
    fn load_overrides_drops_bad_lines_and_keeps_defaults() {
        let (table, problems) = load_overrides(
            "find = Ctrl+Alt+F\ncopy = Ctrl+C\nnew-tab = Ctrl+Alt+F\npaste = none\nbogus = Ctrl+T\n",
        );
        // Good override applied, old chord gone.
        assert_eq!(
            lookup(&table, Chord::parse("Ctrl+Alt+F").unwrap()),
            Some(Action::Find)
        );
        assert_eq!(lookup(&table, Chord::parse("Ctrl+Shift+F").unwrap()), None);
        // Shell-reserved copy override dropped, default kept.
        assert_eq!(
            lookup(&table, Chord::parse("Ctrl+Shift+C").unwrap()),
            Some(Action::Copy)
        );
        assert_eq!(lookup(&table, Chord::parse("Ctrl+C").unwrap()), None);
        // Colliding new-tab override dropped, default kept.
        assert_eq!(
            lookup(&table, Chord::parse("Ctrl+Shift+T").unwrap()),
            Some(Action::NewTab)
        );
        // Unbind honoured.
        assert_eq!(lookup(&table, Chord::parse("Ctrl+Shift+V").unwrap()), None);
        assert_eq!(conflicts(&table), Vec::new());
        assert!(problems.len() >= 3, "{problems:?}");
        // Empty config = defaults, no problems.
        let (table, problems) = load_overrides("");
        assert_eq!(table, default_bindings());
        assert!(problems.is_empty());
        // Bookmark/split defaults present and round-trip.
        for action in [
            Action::SplitRight,
            Action::SplitDown,
            Action::ToggleBookmark,
            Action::NextBookmark,
            Action::PrevBookmark,
        ] {
            assert_eq!(Action::parse(&action.name()), Some(action));
            assert!(default_bindings().iter().any(|b| b.action == action));
        }
    }

    #[test]
    fn hostile_config_is_bounded() {
        let text = "find = Ctrl+F\n".repeat(MAX_BINDING_LINES + 50);
        let (parsed, _) = parse_overrides(&text);
        assert_eq!(parsed.bindings.len(), MAX_BINDING_LINES);
        assert_eq!(parsed.errors.len(), 1);
        // NULs / multibyte do not panic.
        let _ = parse_overrides("find = Ctrl+\u{0}\n\u{1f980} = x\n");
    }
}

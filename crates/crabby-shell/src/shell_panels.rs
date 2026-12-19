//! Shell panels (shell-next22): the non-Settings shell surfaces
//! that had no shared entry point — widgets board, clipboard
//! history panel, emoji/symbol/GIF picker and the snipping /
//! screenshot tool. Start, tray, notification center, taskbar
//! progress/pins, quick settings, Alt-Tab switcher, desktop
//! icons, lock policy, window/workspace and search-privacy
//! surfaces already exist in `shell_surfaces` and are not
//! rebuilt here; standalone crabby-widgets / crabby-clipboard
//! apps exist but the shell panels had no GUI/CLI/agent seam.
//!
//! One shared model per panel: the shell card, the
//! `surfaces widgets|clipboard|emoji|snip ...` CLI and the
//! agent verbs all read/write through `PanelSurface`, so they
//! cannot drift. Persistence is the guarded applet-backend
//! state file (canonicalized roots, atomic 0600, symlink and
//! corrupt state refused, strict parsers, bounds refuse with
//! out-of-bounds wording and are never clamped).
//!
//! Safety: agent writes are tighten-only (clipboard history /
//! sync, widget location/news, recording audio and cursor
//! capture cannot be enabled; caps and retention cannot grow;
//! sensitive masking cannot be turned off). Agent state rows
//! are counts/metadata only — clipboard previews, the coarse
//! widget city and the screenshot folder never cross the agent
//! seam. No capture-execute, paste, insert, share-send,
//! credential, PIN or unlock verb exists: capture, paste and
//! insert are preview plans with honest host-leg refusals.
//! Precise location is never stored (city label only, and the
//! `precise` value refuses), weather/news/GIF data is local
//! seeded data labelled as such (no network fetch), password-
//! manager-flagged clipboard entries are never stored, and
//! sensitive-looking clipboard content is masked and its
//! preview is not persisted at all. No telemetry.

use crate::settings_applet_backends::{
    default_roots, read_bounded_regular, state_file, write_atomic_0600, BackendRoots,
};
use crate::shell_surfaces::{SurfaceOutcome, SurfaceStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Widgets,
    Clipboard,
    Emoji,
    Snip,
}

impl PanelKind {
    pub fn name(self) -> &'static str {
        match self {
            PanelKind::Widgets => "widgets",
            PanelKind::Clipboard => "clipboard",
            PanelKind::Emoji => "emoji",
            PanelKind::Snip => "snip",
        }
    }
    /// Guarded applet-backend state file stem.
    pub fn module(self) -> &'static str {
        match self {
            PanelKind::Widgets => "widgets_board",
            PanelKind::Clipboard => "clipboard_panel",
            PanelKind::Emoji => "emoji_picker",
            PanelKind::Snip => "snip_tool",
        }
    }
    pub fn owed(self) -> &'static str {
        match self {
            PanelKind::Widgets => {
                "compositor/widgets host leg owed (board layout stored; no widget was rendered, fetched or refreshed live, weather/news are seeded local data)"
            }
            PanelKind::Clipboard => {
                "clipboard portal host leg owed (panel state stored; nothing was captured from, pasted to or synced with a real clipboard)"
            }
            PanelKind::Emoji => {
                "input-method host leg owed (picker state stored; nothing was typed, pasted or fetched, GIFs are local seeded entries)"
            }
            PanelKind::Snip => {
                "capture pipeline host leg owed (tool prefs stored; no screenshot or recording was taken, saved, copied or shared)"
            }
        }
    }
    fn item_key(self) -> &'static str {
        match self {
            PanelKind::Widgets => "widget",
            PanelKind::Clipboard => "entry",
            PanelKind::Emoji => "item",
            PanelKind::Snip => "capture",
        }
    }
}

#[derive(Clone, Copy)]
enum PrefKind {
    Bool,
    Num(i64, i64),
    Choice(&'static [&'static str]),
    Text(usize),
}

struct PrefSpec {
    key: &'static str,
    kind: PrefKind,
    default: &'static str,
}

const WIDGET_PREFS: &[PrefSpec] = &[
    PrefSpec {
        key: "enabled",
        kind: PrefKind::Bool,
        default: "true",
    },
    PrefSpec {
        key: "open_on_hover",
        kind: PrefKind::Bool,
        default: "false",
    },
    PrefSpec {
        key: "location_mode",
        kind: PrefKind::Choice(&["none", "city"]),
        default: "none",
    },
    PrefSpec {
        key: "city",
        kind: PrefKind::Text(64),
        default: "",
    },
    PrefSpec {
        key: "weather_source",
        kind: PrefKind::Choice(&["seeded", "none"]),
        default: "seeded",
    },
    PrefSpec {
        key: "refresh_policy",
        kind: PrefKind::Choice(&["manual", "hourly", "daily"]),
        default: "hourly",
    },
    PrefSpec {
        key: "show_news",
        kind: PrefKind::Bool,
        default: "false",
    },
    PrefSpec {
        key: "telemetry",
        kind: PrefKind::Bool,
        default: "false",
    },
];
const CLIPBOARD_PREFS: &[PrefSpec] = &[
    PrefSpec {
        key: "history_enabled",
        kind: PrefKind::Bool,
        default: "false",
    },
    PrefSpec {
        key: "sync_enabled",
        kind: PrefKind::Bool,
        default: "false",
    },
    PrefSpec {
        key: "mask_sensitive",
        kind: PrefKind::Bool,
        default: "true",
    },
    PrefSpec {
        key: "confirm_clear",
        kind: PrefKind::Bool,
        default: "true",
    },
    PrefSpec {
        key: "max_entries",
        kind: PrefKind::Num(1, 200),
        default: "50",
    },
    PrefSpec {
        key: "retention_days",
        kind: PrefKind::Num(1, 365),
        default: "30",
    },
    PrefSpec {
        key: "max_entry_kb",
        kind: PrefKind::Num(1, 1024),
        default: "256",
    },
];
const EMOJI_PREFS: &[PrefSpec] = &[
    PrefSpec {
        key: "enabled",
        kind: PrefKind::Bool,
        default: "true",
    },
    PrefSpec {
        key: "tab",
        kind: PrefKind::Choice(&["emoji", "symbols", "kaomoji", "gifs"]),
        default: "emoji",
    },
    PrefSpec {
        key: "skin_tone",
        kind: PrefKind::Choice(&[
            "default",
            "light",
            "medium-light",
            "medium",
            "medium-dark",
            "dark",
        ]),
        default: "default",
    },
    PrefSpec {
        key: "recent_cap",
        kind: PrefKind::Num(1, 64),
        default: "24",
    },
    PrefSpec {
        key: "gif_source",
        kind: PrefKind::Choice(&["local", "none"]),
        default: "local",
    },
    PrefSpec {
        key: "insert_mode",
        kind: PrefKind::Choice(&["paste", "type"]),
        default: "paste",
    },
];
const SNIP_PREFS: &[PrefSpec] = &[
    PrefSpec {
        key: "enabled",
        kind: PrefKind::Bool,
        default: "true",
    },
    PrefSpec {
        key: "mode",
        kind: PrefKind::Choice(&["rectangle", "window", "fullscreen", "freeform"]),
        default: "rectangle",
    },
    PrefSpec {
        key: "delay_secs",
        kind: PrefKind::Num(0, 30),
        default: "0",
    },
    PrefSpec {
        key: "tool",
        kind: PrefKind::Choice(&["pen", "highlighter", "eraser", "crop", "none"]),
        default: "pen",
    },
    PrefSpec {
        key: "pen_colour",
        kind: PrefKind::Choice(&["accent", "red", "black", "white", "blue"]),
        default: "accent",
    },
    PrefSpec {
        key: "thickness_px",
        kind: PrefKind::Num(1, 24),
        default: "4",
    },
    PrefSpec {
        key: "auto_copy",
        kind: PrefKind::Bool,
        default: "true",
    },
    PrefSpec {
        key: "auto_save",
        kind: PrefKind::Bool,
        default: "false",
    },
    PrefSpec {
        key: "include_cursor",
        kind: PrefKind::Bool,
        default: "false",
    },
    PrefSpec {
        key: "save_folder",
        kind: PrefKind::Text(96),
        default: "~/Pictures/Screenshots",
    },
    PrefSpec {
        key: "recording_fps",
        kind: PrefKind::Num(5, 60),
        default: "30",
    },
    PrefSpec {
        key: "recording_audio",
        kind: PrefKind::Bool,
        default: "false",
    },
];

fn prefs(kind: PanelKind) -> &'static [PrefSpec] {
    match kind {
        PanelKind::Widgets => WIDGET_PREFS,
        PanelKind::Clipboard => CLIPBOARD_PREFS,
        PanelKind::Emoji => EMOJI_PREFS,
        PanelKind::Snip => SNIP_PREFS,
    }
}

/// Widget catalogue: (id, label, data source, default refresh
/// minutes; 0 = manual only). Weather/news/traffic are seeded
/// local data, never a network fetch from the shell.
pub const WIDGET_CATALOGUE: &[(&str, &str, &str, u32)] = &[
    ("clock", "Clock", "local clock", 1),
    ("weather", "Weather", "seeded local data, no network", 60),
    ("calendar", "Calendar", "local calendar", 15),
    ("tasks", "Tasks", "local tasks", 15),
    ("photos", "Photos", "local photo library", 0),
    ("system", "System stats", "local system counters", 1),
    ("news", "News", "seeded local headlines, no network", 120),
    ("traffic", "Traffic", "seeded local data, no network", 60),
];

/// Emoji catalogue as data: (glyph, name, category, supports
/// skin-tone variants). Chrome itself uses SVG icons, never
/// emoji; these glyphs are picker content only.
pub const EMOJI_CATALOGUE: &[(&str, &str, &str, bool)] = &[
    ("😀", "grinning face", "smileys", false),
    ("😂", "face with tears of joy", "smileys", false),
    ("🙂", "slightly smiling face", "smileys", false),
    ("😍", "smiling face with heart-eyes", "smileys", false),
    ("🤔", "thinking face", "smileys", false),
    ("😴", "sleepy face", "smileys", false),
    ("👍", "thumbs up", "people", true),
    ("👏", "clapping hands", "people", true),
    ("🙏", "folded hands", "people", true),
    ("👋", "waving hand", "people", true),
    ("🧑", "person", "people", true),
    ("❤️", "red heart", "symbols", false),
    ("🔥", "fire", "objects", false),
    ("⭐", "star", "symbols", false),
    ("✅", "check mark button", "symbols", false),
    ("🎉", "party popper", "objects", false),
    ("🚀", "rocket", "objects", false),
    ("🐛", "bug", "nature", false),
    ("🌧️", "cloud with rain", "nature", false),
    ("☀️", "sun", "nature", false),
    ("🍕", "pizza", "food", false),
    ("☕", "hot beverage", "food", false),
    ("⚽", "soccer ball", "activity", false),
    ("🎵", "musical note", "activity", false),
];
pub const SYMBOL_CATALOGUE: &[(&str, &str)] = &[
    ("©", "copyright"),
    ("®", "registered"),
    ("™", "trade mark"),
    ("°", "degree"),
    ("±", "plus-minus"),
    ("×", "multiplication"),
    ("÷", "division"),
    ("→", "right arrow"),
    ("←", "left arrow"),
    ("↑", "up arrow"),
    ("↓", "down arrow"),
    ("✓", "check mark"),
    ("✗", "ballot x"),
    ("★", "black star"),
    ("♥", "heart suit"),
    ("€", "euro sign"),
    ("£", "pound sign"),
    ("¥", "yen sign"),
];
pub const KAOMOJI_CATALOGUE: &[(&str, &str)] = &[
    ("(◕‿◕)", "happy"),
    ("¯\\_(ツ)_/¯", "shrug"),
    ("(╯°□°)╯", "table flip"),
    ("(¬_¬)", "unamused"),
    ("(^_^)", "smile"),
    ("(>_<)", "ouch"),
    ("(T_T)", "crying"),
    ("(o_o)", "surprised"),
];
/// Local seeded GIF entries (names only; no network fetch).
pub const GIF_CATALOGUE: &[&str] = &["wave", "thumbs-up", "celebrate", "facepalm", "nod", "shrug"];

fn skin_tone_modifier(tone: &str) -> &'static str {
    match tone {
        "light" => "\u{1F3FB}",
        "medium-light" => "\u{1F3FC}",
        "medium" => "\u{1F3FD}",
        "medium-dark" => "\u{1F3FE}",
        "dark" => "\u{1F3FF}",
        _ => "",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelState {
    pub prefs: Vec<(String, String)>,
    /// Encoded items, one per line in the state file.
    pub items: Vec<String>,
}

impl PanelState {
    pub fn default_for(kind: PanelKind) -> PanelState {
        let items = match kind {
            PanelKind::Widgets => vec![
                "clock:medium:1".into(),
                "calendar:medium:15".into(),
                "system:small:1".into(),
            ],
            PanelKind::Clipboard => Vec::new(),
            PanelKind::Emoji => vec![
                "recent:👍".into(),
                "recent:😀".into(),
                "recent:🎉".into(),
                "fav:⭐".into(),
                "fav:✅".into(),
            ],
            PanelKind::Snip => vec![
                "s1:rectangle:1280:720:0".into(),
                "s2:window:1024:768:1".into(),
            ],
        };
        PanelState {
            prefs: prefs(kind)
                .iter()
                .map(|p| (p.key.to_string(), p.default.to_string()))
                .collect(),
            items,
        }
    }
    pub fn pref(&self, key: &str) -> &str {
        self.prefs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    }
    fn set_pref(&mut self, key: &str, value: String) {
        if let Some(slot) = self.prefs.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        }
    }
    /// Canonical state text (applet-backend round-trip).
    pub fn to_text_for(&self, kind: PanelKind) -> String {
        self.to_text(kind)
    }
    /// Strict checked parse (applet-backend canonicalizer).
    pub fn parse_checked(kind: PanelKind, text: &str) -> Result<PanelState, String> {
        parse_state(kind, text)
    }
    fn to_text(&self, kind: PanelKind) -> String {
        let mut s = format!("panel={}\n", kind.name());
        for spec in prefs(kind) {
            s.push_str(&format!("{}={}\n", spec.key, self.pref(spec.key)));
        }
        for item in &self.items {
            s.push_str(&format!("{}={}\n", kind.item_key(), item));
        }
        s
    }
}

fn validate_pref(kind: PanelKind, key: &str, value: &str) -> Result<String, String> {
    let name = kind.name();
    if key == "location_mode" && value == "precise" {
        return Err(format!(
            "{name} location_mode refused: precise location is never stored; use none or a coarse city label"
        ));
    }
    if key == "telemetry" && value == "true" {
        return Err(format!(
            "{name} telemetry refused: the widgets board never collects telemetry"
        ));
    }
    let Some(spec) = prefs(kind).iter().find(|p| p.key == key) else {
        return Err(format!("{name} key {key:?} refused: unknown preference"));
    };
    match spec.kind {
        PrefKind::Bool => match value {
            "true" | "false" => Ok(value.to_string()),
            _ => Err(format!(
                "{name} {key} refused: expected true or false, got {value:?}"
            )),
        },
        PrefKind::Num(lo, hi) => {
            let n: i64 = value
                .parse()
                .map_err(|_| format!("{name} {key} refused: {value:?} is not a whole number"))?;
            if n < lo || n > hi {
                return Err(format!(
                    "{name} {key}={n} is out of bounds ({lo}..={hi}); refusing, not clamping"
                ));
            }
            Ok(n.to_string())
        }
        PrefKind::Choice(choices) => {
            if choices.contains(&value) {
                Ok(value.to_string())
            } else {
                Err(format!(
                    "{name} {key} refused: {value:?} is not one of {}",
                    choices.join("|")
                ))
            }
        }
        PrefKind::Text(max) => {
            if value.chars().count() > max || value.chars().any(|c| c.is_control()) {
                return Err(format!(
                    "{name} {key} refused: text must be at most {max} characters with no control characters"
                ));
            }
            if key == "save_folder" && value.split('/').any(|p| p == "..") {
                return Err(format!(
                    "{name} save_folder refused: parent-directory components are not stored"
                ));
            }
            Ok(value.to_string())
        }
    }
}

fn escape_preview(text: &str) -> String {
    text.replace('%', "%25")
        .replace(':', "%3A")
        .replace(['\n', '\r', '\t'], " ")
}
fn unescape_preview(text: &str) -> String {
    text.replace("%3A", ":").replace("%25", "%")
}

/// Sensitive-content heuristic for clipboard previews: reuses
/// the shell's secret-shape check and adds card/OTP shapes.
/// Masked entries never persist their preview.
pub fn clipboard_sensitive(text: &str) -> bool {
    if crate::looks_sensitive_clipboard(text) {
        return true;
    }
    let t = text.trim();
    let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
    let only_card_chars = t
        .chars()
        .all(|c| c.is_ascii_digit() || c == ' ' || c == '-');
    if only_card_chars && (13..=19).contains(&digits.len()) {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    (lower.contains("password") || lower.contains("one-time code") || lower.contains("otp"))
        && t.chars().any(|c| c.is_ascii_digit())
}

fn validate_item(kind: PanelKind, item: &str) -> Result<String, String> {
    let name = kind.name();
    if item.is_empty() || item.chars().count() > 512 || item.chars().any(|c| c.is_control()) {
        return Err(format!(
            "{name} item refused: empty, oversized or control characters"
        ));
    }
    match kind {
        PanelKind::Widgets => {
            let parts: Vec<&str> = item.split(':').collect();
            if parts.len() != 3 || !WIDGET_CATALOGUE.iter().any(|(id, ..)| *id == parts[0]) {
                return Err(format!(
                    "{name} widget refused: {item:?} is not a catalogue widget"
                ));
            }
            if !matches!(parts[1], "small" | "medium" | "large") {
                return Err(format!("{name} widget size refused: {:?}", parts[1]));
            }
            let refresh: i64 = parts[2]
                .parse()
                .map_err(|_| format!("{name} widget refresh refused: {:?}", parts[2]))?;
            if !(0..=1440).contains(&refresh) {
                return Err(format!(
                    "{name} widget refresh={refresh} is out of bounds (0..=1440); refusing, not clamping"
                ));
            }
            Ok(item.to_string())
        }
        PanelKind::Clipboard => {
            // id:kind:bytes:pinned:sensitive:age_days:preview
            let parts: Vec<&str> = item.splitn(7, ':').collect();
            if parts.len() != 7
                || parts[0].is_empty()
                || !matches!(parts[1], "text" | "image" | "file")
                || parts[2].parse::<u64>().is_err()
                || !matches!(parts[3], "true" | "false")
                || !matches!(parts[4], "true" | "false")
                || parts[5].parse::<u32>().is_err()
            {
                return Err(format!("{name} entry refused: malformed entry record"));
            }
            if parts[4] == "true" && parts[6] != "<masked>" {
                return Err(format!(
                    "{name} entry refused: a sensitive entry must not persist its preview"
                ));
            }
            Ok(item.to_string())
        }
        PanelKind::Emoji => {
            let Some((tag, glyph)) = item.split_once(':') else {
                return Err(format!(
                    "{name} item refused: expected recent:<glyph> or fav:<glyph>"
                ));
            };
            if !matches!(tag, "recent" | "fav") || glyph.is_empty() || glyph.chars().count() > 8 {
                return Err(format!(
                    "{name} item refused: malformed recent/favourite record"
                ));
            }
            Ok(item.to_string())
        }
        PanelKind::Snip => {
            let parts: Vec<&str> = item.split(':').collect();
            if parts.len() != 5
                || parts[0].is_empty()
                || !matches!(parts[1], "rectangle" | "window" | "fullscreen" | "freeform")
                || parts[2]
                    .parse::<u32>()
                    .map(|w| w == 0 || w > 16384)
                    .unwrap_or(true)
                || parts[3]
                    .parse::<u32>()
                    .map(|h| h == 0 || h > 16384)
                    .unwrap_or(true)
                || parts[4].parse::<u32>().is_err()
            {
                return Err(format!(
                    "{name} capture refused: malformed capture metadata record"
                ));
            }
            Ok(item.to_string())
        }
    }
}

fn parse_state(kind: PanelKind, text: &str) -> Result<PanelState, String> {
    let name = kind.name();
    let mut state = PanelState::default_for(kind);
    state.items.clear();
    let mut seen_prefs: Vec<&str> = Vec::new();
    let mut seen_header = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("{name} state refused: malformed line {line:?}"));
        };
        let (key, value) = (key.trim(), value.trim());
        if key == "panel" {
            if seen_header || value != name {
                return Err(format!(
                    "{name} state refused: wrong or duplicate panel header"
                ));
            }
            seen_header = true;
        } else if key == kind.item_key() {
            state.items.push(validate_item(kind, value)?);
            if state.items.len() > 512 {
                return Err(format!("{name} state refused: more than 512 items"));
            }
        } else {
            if seen_prefs.contains(&key) {
                return Err(format!("{name} state refused: duplicate key {key}"));
            }
            seen_prefs.push(key);
            let canonical = validate_pref(kind, key, value)?;
            state.set_pref(key, canonical);
        }
    }
    if !seen_header {
        return Err(format!("{name} state refused: missing panel header"));
    }
    // Duplicate board widgets / entry ids are corrupt state.
    let mut ids: Vec<&str> = Vec::new();
    for item in &state.items {
        let id = item.split(':').next().unwrap_or("");
        let scoped = if kind == PanelKind::Emoji {
            item.as_str()
        } else {
            id
        };
        if ids.contains(&scoped) {
            return Err(format!("{name} state refused: duplicate item {scoped}"));
        }
        ids.push(scoped);
    }
    Ok(state)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelAction {
    /// Preference key, or `size:<widget>`, `refresh:<widget>`,
    /// `pin:<entry-id>`, `fav:<glyph>`.
    Set {
        key: String,
        value: String,
    },
    /// Widgets: widget id. Clipboard:
    /// `text|image|file:<bytes>:<age-days>:<normal|password-manager>:<preview>`.
    /// Emoji: glyph (records a recent). Snip:
    /// `mode:<width>x<height>:<age-days>` capture metadata.
    Add {
        value: String,
    },
    /// Widget id / entry id / recent glyph / capture id.
    Remove {
        value: String,
    },
    Move {
        value: String,
        delta: i64,
    },
    /// Clipboard clear-all requires the `confirm-clear` token.
    Clear {
        value: String,
    },
    Reset,
}

pub struct PanelSurface {
    pub kind: PanelKind,
    roots: Option<BackendRoots>,
    pub state: PanelState,
    pub load_error: Option<String>,
}

impl PanelSurface {
    pub fn load(kind: PanelKind) -> PanelSurface {
        PanelSurface::with_roots(kind, default_roots())
    }
    pub fn with_roots(kind: PanelKind, roots: BackendRoots) -> PanelSurface {
        let mut state = PanelState::default_for(kind);
        let mut load_error = None;
        match read_bounded_regular(&state_file(&roots, kind.module())) {
            Ok(Some(text)) => match parse_state(kind, &text) {
                Ok(parsed) => state = parsed,
                Err(e) => load_error = Some(e),
            },
            Ok(None) => {}
            Err(e) => load_error = Some(e),
        }
        PanelSurface {
            kind,
            roots: Some(roots),
            state,
            load_error,
        }
    }
    pub fn in_memory(kind: PanelKind) -> PanelSurface {
        PanelSurface {
            kind,
            roots: None,
            state: PanelState::default_for(kind),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = PanelSurface::with_roots(self.kind, roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }

    /// Full rows for the shell card / CLI. Clipboard previews
    /// are masked for sensitive entries.
    pub fn state_rows(&self) -> Vec<String> {
        self.rows(false)
    }
    /// Agent rows: counts/metadata only. Clipboard previews,
    /// the widget city and the screenshot folder never appear.
    pub fn agent_rows(&self) -> Vec<String> {
        self.rows(true)
    }

    fn rows(&self, redacted: bool) -> Vec<String> {
        let kind = self.kind;
        let s = &self.state;
        let mut out = vec![format!("attached:{}", self.attached())];
        for spec in prefs(kind) {
            let value = s.pref(spec.key);
            let shown = if redacted && matches!(spec.key, "city" | "save_folder") {
                if value.is_empty() {
                    "<unset>".to_string()
                } else {
                    "<redacted>".to_string()
                }
            } else {
                value.to_string()
            };
            out.push(format!("{}:{}", spec.key, shown));
        }
        match kind {
            PanelKind::Widgets => {
                out.push(format!("widgets:{}", s.items.len()));
                for item in &s.items {
                    let p: Vec<&str> = item.split(':').collect();
                    let source = WIDGET_CATALOGUE
                        .iter()
                        .find(|(id, ..)| *id == p[0])
                        .map(|(_, _, src, _)| *src)
                        .unwrap_or("");
                    out.push(format!(
                        "widget:{}:{}:refresh {} min:{}",
                        p[0], p[1], p[2], source
                    ));
                }
                for (id, label, source, refresh) in WIDGET_CATALOGUE {
                    out.push(format!(
                        "catalogue:{id}:{label}:{source}:default refresh {refresh} min"
                    ));
                }
                out.push("privacy:no precise location stored, no telemetry; weather/news/traffic are seeded local data".into());
            }
            PanelKind::Clipboard => {
                let pinned = s
                    .items
                    .iter()
                    .filter(|i| i.split(':').nth(3) == Some("true"))
                    .count();
                let sensitive = s
                    .items
                    .iter()
                    .filter(|i| i.split(':').nth(4) == Some("true"))
                    .count();
                out.push(format!("entries:{}", s.items.len()));
                out.push(format!("pinned:{pinned}"));
                out.push(format!("sensitive_masked:{sensitive}"));
                for item in &s.items {
                    let p: Vec<&str> = item.splitn(7, ':').collect();
                    let preview = if redacted || p[4] == "true" {
                        "<masked>".to_string()
                    } else {
                        unescape_preview(p[6]).chars().take(48).collect()
                    };
                    out.push(format!(
                        "entry:{}:{}:{} bytes:pinned {}:sensitive {}:{} days old:{}",
                        p[0], p[1], p[2], p[3], p[4], p[5], preview
                    ));
                }
                out.push(
                    "sync_link:history/sync toggles mirror Advanced & system clipboard prefs"
                        .into(),
                );
                out.push("privacy:password-manager entries are never stored; sensitive previews are masked and not persisted".into());
            }
            PanelKind::Emoji => {
                let recents: Vec<&str> = s
                    .items
                    .iter()
                    .filter_map(|i| i.strip_prefix("recent:"))
                    .collect();
                let favs: Vec<&str> = s
                    .items
                    .iter()
                    .filter_map(|i| i.strip_prefix("fav:"))
                    .collect();
                out.push(format!("recents:{}", recents.len()));
                // Names, not glyphs: the shell UI font has no
                // colour-emoji coverage and tofu boxes in the
                // card would read as broken icons.
                let name_of = |g: &str| {
                    EMOJI_CATALOGUE
                        .iter()
                        .find(|(glyph, ..)| *glyph == g)
                        .map(|(_, name, ..)| *name)
                        .unwrap_or("custom glyph")
                };
                out.push(format!(
                    "recent_names:{}",
                    recents
                        .iter()
                        .map(|g| name_of(g))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                out.push(format!("favourites:{}", favs.len()));
                out.push(format!(
                    "favourite_names:{}",
                    favs.iter()
                        .map(|g| name_of(g))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                out.push(format!("catalogue_emoji:{}", EMOJI_CATALOGUE.len()));
                out.push(format!("catalogue_symbols:{}", SYMBOL_CATALOGUE.len()));
                out.push(format!("catalogue_kaomoji:{}", KAOMOJI_CATALOGUE.len()));
                out.push(format!(
                    "catalogue_gifs:{} local seeded, no network fetch",
                    GIF_CATALOGUE.len()
                ));
            }
            PanelKind::Snip => {
                out.push(format!("capture_count:{}", s.items.len()));
                for item in &s.items {
                    let p: Vec<&str> = item.split(':').collect();
                    out.push(format!(
                        "capture:{}:{}:{}x{}:{} days old (metadata only, no pixels stored)",
                        p[0], p[1], p[2], p[3], p[4]
                    ));
                }
                out.push("annotation_tools:pen, highlighter, eraser, crop".into());
            }
        }
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        out.push(format!("backend:stored panel state; {}", kind.owed()));
        out
    }

    pub fn plan_rows(&self, what: &str, arg: &str) -> Vec<String> {
        let s = &self.state;
        let mut out = vec![format!("plan:{what}")];
        let preview = |out: &mut Vec<String>, note: &str| {
            out.push(format!("execution:preview only; {note}"));
        };
        match (self.kind, what) {
            (PanelKind::Widgets, "board-plan") => {
                out.push(format!(
                    "plan_board:{} widget(s) in order {}; enabled {}; open on hover {}",
                    s.items.len(),
                    s.items
                        .iter()
                        .map(|i| i.split(':').next().unwrap_or(""))
                        .collect::<Vec<_>>()
                        .join(", "),
                    s.pref("enabled"),
                    s.pref("open_on_hover")
                ));
                preview(&mut out, "the compositor leg renders the board");
            }
            (PanelKind::Widgets, "refresh-plan") => {
                out.push(format!(
                    "plan_refresh:policy {}; per-widget minutes {}",
                    s.pref("refresh_policy"),
                    s.items
                        .iter()
                        .map(|i| {
                            let p: Vec<&str> = i.split(':').collect();
                            format!("{}={}", p[0], p[2])
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                preview(&mut out, "no widget was refreshed and nothing was fetched");
            }
            (PanelKind::Widgets, "weather-plan") => {
                out.push(format!(
                    "plan_weather:source {}; location mode {}; seeded local forecast shown, no network fetch and no precise location",
                    s.pref("weather_source"),
                    s.pref("location_mode")
                ));
                preview(&mut out, "a weather provider leg is owed before live data");
            }
            (PanelKind::Widgets, "privacy-plan") => {
                out.push(
                    "plan_privacy:no precise location stored, no telemetry, news off unless the user enables it".into(),
                );
                preview(&mut out, "nothing was collected or sent");
            }
            (PanelKind::Clipboard, "keyboard-plan") => {
                out.push(
                    "plan_keyboard:open panel, arrow keys move, Enter pastes, P pins, Delete removes, Esc closes".into(),
                );
                preview(&mut out, "keyboard routing is a compositor leg");
            }
            (PanelKind::Clipboard, "sync-plan") => {
                out.push(format!(
                    "plan_sync:history {}; sync {}; mirrors Advanced & system clipboard prefs; sensitive and password-manager entries never sync",
                    s.pref("history_enabled"),
                    s.pref("sync_enabled")
                ));
                preview(&mut out, "no clipboard content left this device");
            }
            (PanelKind::Clipboard, "retention-plan") => {
                let expired = s
                    .items
                    .iter()
                    .filter(|i| {
                        i.split(':')
                            .nth(5)
                            .and_then(|d| d.parse::<i64>().ok())
                            .map(|d| d > s.pref("retention_days").parse::<i64>().unwrap_or(30))
                            .unwrap_or(false)
                            && i.split(':').nth(3) != Some("true")
                    })
                    .count();
                out.push(format!(
                    "plan_retention:keep {} entries for {} days, max {} KB each; {} unpinned entr(ies) past retention",
                    s.pref("max_entries"),
                    s.pref("retention_days"),
                    s.pref("max_entry_kb"),
                    expired
                ));
                preview(
                    &mut out,
                    "pruning is a confirmed user action, nothing was deleted",
                );
            }
            (PanelKind::Clipboard, "paste-plan") => {
                match s.items.iter().find(|i| i.split(':').next() == Some(arg)) {
                    Some(item) => {
                        let p: Vec<&str> = item.splitn(7, ':').collect();
                        out.push(format!(
                            "plan_paste:entry {} ({}, {} bytes, sensitive {}) would paste via the clipboard portal",
                            p[0], p[1], p[2], p[4]
                        ));
                    }
                    None => out.push(format!("plan_paste:no entry {arg:?} in the panel")),
                }
                preview(&mut out, "nothing was pasted; the portal leg is owed");
            }
            (PanelKind::Emoji, "search") => {
                let q = arg.to_ascii_lowercase();
                let mut hits = 0;
                for (glyph, name, category, tones) in EMOJI_CATALOGUE {
                    if q.is_empty() || name.contains(&q) || category.contains(&q) {
                        hits += 1;
                        out.push(format!(
                            "hit:{glyph}:{name}:{category}{}",
                            if *tones { ":skin-tone variants" } else { "" }
                        ));
                    }
                }
                for (glyph, name) in SYMBOL_CATALOGUE {
                    if !q.is_empty() && name.contains(&q) {
                        hits += 1;
                        out.push(format!("hit:{glyph}:{name}:symbols"));
                    }
                }
                out.push(format!("plan_search:{hits} hit(s) for {arg:?}"));
                preview(&mut out, "search is local catalogue only");
            }
            (PanelKind::Emoji, "insert-plan") => {
                let tone = s.pref("skin_tone");
                let supports = EMOJI_CATALOGUE.iter().any(|(g, _, _, t)| *g == arg && *t);
                let rendered = if supports {
                    format!("{arg}{}", skin_tone_modifier(tone))
                } else {
                    arg.to_string()
                };
                out.push(format!(
                    "plan_insert:{rendered} via {} mode, skin tone {tone}",
                    s.pref("insert_mode")
                ));
                preview(
                    &mut out,
                    "nothing was typed or pasted; the input-method leg is owed",
                );
            }
            (PanelKind::Emoji, "gif-plan") => {
                out.push(format!(
                    "plan_gifs:source {}; local seeded entries {}; no network GIF fetch",
                    s.pref("gif_source"),
                    GIF_CATALOGUE.join(", ")
                ));
                preview(&mut out, "nothing was fetched or inserted");
            }
            (PanelKind::Emoji, "categories") => {
                out.push(
                    "plan_categories:smileys, people, nature, food, activity, objects, symbols, kaomoji, gifs".into(),
                );
                preview(&mut out, "category browsing is local");
            }
            (PanelKind::Snip, "capture-plan") => {
                out.push(format!(
                    "plan_capture:mode {}; delay {} s; include cursor {}; auto-copy {}; auto-save {} to the configured folder",
                    s.pref("mode"),
                    s.pref("delay_secs"),
                    s.pref("include_cursor"),
                    s.pref("auto_copy"),
                    s.pref("auto_save")
                ));
                preview(
                    &mut out,
                    "no screenshot was taken; the capture pipeline leg is owed",
                );
            }
            (PanelKind::Snip, "annotate-plan") => {
                out.push(format!(
                    "plan_annotate:tool {}; colour {}; thickness {} px; toolbar pen, highlighter, eraser, crop",
                    s.pref("tool"),
                    s.pref("pen_colour"),
                    s.pref("thickness_px")
                ));
                preview(
                    &mut out,
                    "annotation edits a captured image in the host leg",
                );
            }
            (PanelKind::Snip, "recording-plan") => {
                out.push(format!(
                    "plan_recording:{} fps; audio {}; recording is a preview plan only",
                    s.pref("recording_fps"),
                    s.pref("recording_audio")
                ));
                preview(&mut out, "nothing was recorded");
            }
            (PanelKind::Snip, "share-plan") => {
                out.push(
                    "plan_share:save, copy or share-sheet targets are offered after a capture; nearby sharing needs its PIN/QR accept flow".into(),
                );
                preview(&mut out, "nothing was saved, copied or sent");
            }
            _ => {
                out.push(format!(
                    "execution:refused: unknown {} plan {what:?}",
                    self.kind.name()
                ));
            }
        }
        out
    }

    pub fn apply(&mut self, action: PanelAction, allow_loosen: bool) -> SurfaceOutcome {
        let kind = self.kind;
        let name = kind.name();
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("{name} write refused: {e}"));
        }
        let mut next = self.state.clone();
        let result: Result<String, String> = (|| match &action {
            PanelAction::Set { key, value } => apply_set(kind, &mut next, key, value, allow_loosen),
            PanelAction::Add { value } => {
                if !allow_loosen {
                    return Err(refuse_loosen(name, "adding panel entries"));
                }
                apply_add(kind, &mut next, value)
            }
            PanelAction::Remove { value } => {
                if !allow_loosen && kind != PanelKind::Clipboard {
                    return Err(refuse_loosen(name, "removing panel entries"));
                }
                apply_remove(kind, &mut next, value)
            }
            PanelAction::Move { value, delta } => {
                if !allow_loosen {
                    return Err(refuse_loosen(name, "reordering the panel"));
                }
                apply_move(kind, &mut next, value, *delta)
            }
            PanelAction::Clear { value } => {
                if kind == PanelKind::Clipboard && value != "confirm-clear" {
                    return Err(format!(
                        "{name} clear-all refused: re-run with the confirm-clear token"
                    ));
                }
                if !allow_loosen && kind != PanelKind::Clipboard {
                    return Err(refuse_loosen(name, "clearing the panel"));
                }
                let n = match kind {
                    PanelKind::Emoji => {
                        let before = next.items.len();
                        next.items.retain(|i| i.starts_with("fav:"));
                        before - next.items.len()
                    }
                    _ => {
                        let n = next.items.len();
                        next.items.clear();
                        n
                    }
                };
                Ok(format!("{name} cleared {n} entr(ies) stored"))
            }
            PanelAction::Reset => {
                if !allow_loosen {
                    return Err(refuse_loosen(name, "reset"));
                }
                next = PanelState::default_for(kind);
                Ok(format!("{name} panel reset stored"))
            }
        })();
        match result {
            Err(e) => SurfaceOutcome::refused(e),
            Ok(message) => {
                if let Some(roots) = &self.roots {
                    let path = state_file(roots, kind.module());
                    if let Err(e) = write_atomic_0600(&path, &next.to_text(kind)) {
                        return SurfaceOutcome::refused(format!("{name} write refused: {e}"));
                    }
                    self.state = next;
                    SurfaceOutcome::applied(format!(
                        "{message}; saved (atomic, 0600); {}",
                        kind.owed()
                    ))
                } else {
                    self.state = next;
                    SurfaceOutcome::applied(format!("{message}; {}", kind.owed()))
                }
            }
        }
    }
}

fn refuse_loosen(name: &str, what: &str) -> String {
    format!("{name} {what} refused for agents: tighten-only, the user does this in the shell panel")
}

fn apply_set(
    kind: PanelKind,
    state: &mut PanelState,
    key: &str,
    value: &str,
    allow_loosen: bool,
) -> Result<String, String> {
    let name = kind.name();
    // Item-scoped sets.
    if let Some((scope, target)) = key.split_once(':') {
        match (kind, scope) {
            (PanelKind::Widgets, "size") | (PanelKind::Widgets, "refresh") => {
                let item = state
                    .items
                    .iter_mut()
                    .find(|i| i.split(':').next() == Some(target))
                    .ok_or_else(|| {
                        format!("{name} {scope} refused: no widget {target:?} on the board")
                    })?;
                let p: Vec<&str> = item.split(':').collect();
                let candidate = if scope == "size" {
                    format!("{}:{}:{}", p[0], value, p[2])
                } else {
                    format!("{}:{}:{}", p[0], p[1], value)
                };
                *item = validate_item(kind, &candidate)?;
                return Ok(format!("{name} widget {target} {scope} stored: {value}"));
            }
            (PanelKind::Clipboard, "pin") => {
                if !matches!(value, "true" | "false") {
                    return Err(format!("{name} pin refused: expected true or false"));
                }
                let item = state
                    .items
                    .iter_mut()
                    .find(|i| i.split(':').next() == Some(target))
                    .ok_or_else(|| format!("{name} pin refused: no entry {target:?}"))?;
                let p: Vec<&str> = item.splitn(7, ':').collect();
                *item = format!(
                    "{}:{}:{}:{}:{}:{}:{}",
                    p[0], p[1], p[2], value, p[4], p[5], p[6]
                );
                return Ok(format!("{name} entry {target} pinned stored: {value}"));
            }
            (PanelKind::Emoji, "fav") => {
                if !matches!(value, "true" | "false") {
                    return Err(format!("{name} fav refused: expected true or false"));
                }
                let record = format!("fav:{target}");
                validate_item(kind, &record)?;
                state.items.retain(|i| i != &record);
                if value == "true" {
                    state.items.push(record);
                }
                return Ok(format!("{name} favourite {target} stored: {value}"));
            }
            _ => {
                return Err(format!(
                    "{name} key {key:?} refused: unknown scoped key for this panel"
                ))
            }
        }
    }
    let canonical = validate_pref(kind, key, value)?;
    if !allow_loosen {
        let old = state.pref(key).to_string();
        let enabling = canonical == "true"
            && old != "true"
            && matches!(
                key,
                "open_on_hover"
                    | "show_news"
                    | "history_enabled"
                    | "sync_enabled"
                    | "auto_copy"
                    | "auto_save"
                    | "include_cursor"
                    | "recording_audio"
            );
        let weakening = canonical == "false"
            && old == "true"
            && matches!(key, "mask_sensitive" | "confirm_clear");
        let growing = matches!(
            key,
            "max_entries" | "retention_days" | "max_entry_kb" | "recent_cap"
        ) && canonical.parse::<i64>().unwrap_or(0) > old.parse::<i64>().unwrap_or(0);
        let exposing = (key == "location_mode" && canonical != "none")
            || (key == "city" && !canonical.is_empty())
            || (key == "weather_source" && canonical == "seeded" && old == "none")
            || (key == "gif_source" && canonical == "local" && old == "none");
        if enabling || weakening || growing || exposing {
            return Err(refuse_loosen(name, &format!("setting {key}")));
        }
    }
    state.set_pref(key, canonical.clone());
    let shown = if matches!(key, "city" | "save_folder") && !canonical.is_empty() {
        "<redacted>".to_string()
    } else {
        canonical
    };
    Ok(format!("{name} {key} stored: {shown}"))
}

fn apply_add(kind: PanelKind, state: &mut PanelState, value: &str) -> Result<String, String> {
    let name = kind.name();
    match kind {
        PanelKind::Widgets => {
            let Some((_, _, _, refresh)) = WIDGET_CATALOGUE.iter().find(|(id, ..)| *id == value)
            else {
                return Err(format!(
                    "{name} add refused: {value:?} is not a catalogue widget"
                ));
            };
            if state
                .items
                .iter()
                .any(|i| i.split(':').next() == Some(value))
            {
                return Err(format!(
                    "{name} add refused: widget {value} is already on the board"
                ));
            }
            if state.items.len() >= 24 {
                return Err(format!("{name} add refused: board is full (24 widgets)"));
            }
            state.items.push(format!("{value}:medium:{refresh}"));
            Ok(format!("{name} widget {value} added stored"))
        }
        PanelKind::Clipboard => {
            // kind:bytes:age-days:source:preview
            let parts: Vec<&str> = value.splitn(5, ':').collect();
            if parts.len() != 5 || !matches!(parts[0], "text" | "image" | "file") {
                return Err(format!(
                    "{name} add refused: use text|image|file:<bytes>:<age-days>:<normal|password-manager>:<preview>"
                ));
            }
            if parts[3] == "password-manager" {
                return Err(format!(
                    "{name} add refused: password-manager entries are never stored in history"
                ));
            }
            if parts[3] != "normal" {
                return Err(format!(
                    "{name} add refused: unknown source flag {:?}",
                    parts[3]
                ));
            }
            let bytes: u64 = parts[1]
                .parse()
                .map_err(|_| format!("{name} add refused: bytes {:?} is not a number", parts[1]))?;
            let max_kb: u64 = state.pref("max_entry_kb").parse().unwrap_or(256);
            if bytes > max_kb * 1024 {
                return Err(format!(
                    "{name} add refused: entry of {bytes} bytes is out of bounds (max {max_kb} KB); refusing, not truncating"
                ));
            }
            let age: u32 = parts[2]
                .parse()
                .map_err(|_| format!("{name} add refused: age {:?} is not a number", parts[2]))?;
            let preview = parts[4];
            if preview.chars().count() > 256 {
                return Err(format!("{name} add refused: preview over 256 characters"));
            }
            let sensitive = clipboard_sensitive(preview);
            let stored_preview = if sensitive {
                "<masked>".to_string()
            } else {
                escape_preview(preview)
            };
            let next_id = state
                .items
                .iter()
                .filter_map(|i| i.split(':').next()?.strip_prefix('c')?.parse::<u64>().ok())
                .max()
                .unwrap_or(0)
                + 1;
            state.items.push(format!(
                "c{next_id}:{}:{}:false:{}:{}:{}",
                parts[0], bytes, sensitive, age, stored_preview
            ));
            // Cap: drop oldest unpinned beyond max_entries.
            let cap: usize = state.pref("max_entries").parse().unwrap_or(50);
            while state.items.len() > cap {
                match state
                    .items
                    .iter()
                    .position(|i| i.split(':').nth(3) != Some("true"))
                {
                    Some(pos) => {
                        state.items.remove(pos);
                    }
                    None => break,
                }
            }
            Ok(format!(
                "{name} entry c{next_id} added stored{}",
                if sensitive {
                    " (sensitive, preview masked and not persisted)"
                } else {
                    ""
                }
            ))
        }
        PanelKind::Emoji => {
            let record = format!("recent:{value}");
            validate_item(kind, &record)?;
            state.items.retain(|i| i != &record);
            state.items.insert(0, record);
            let cap: usize = state.pref("recent_cap").parse().unwrap_or(24);
            let mut seen = 0;
            state.items.retain(|i| {
                if i.starts_with("recent:") {
                    seen += 1;
                    seen <= cap
                } else {
                    true
                }
            });
            Ok(format!("{name} recent {value} stored"))
        }
        PanelKind::Snip => {
            // mode:<width>x<height>:<age-days>
            let parts: Vec<&str> = value.split(':').collect();
            if parts.len() != 3 {
                return Err(format!(
                    "{name} add refused: use mode:<width>x<height>:<age-days> capture metadata"
                ));
            }
            let Some((w, h)) = parts[1].split_once('x') else {
                return Err(format!(
                    "{name} add refused: dimensions {:?} are not <width>x<height>",
                    parts[1]
                ));
            };
            let next_id = state
                .items
                .iter()
                .filter_map(|i| i.split(':').next()?.strip_prefix('s')?.parse::<u64>().ok())
                .max()
                .unwrap_or(0)
                + 1;
            let record = format!("s{next_id}:{}:{}:{}:{}", parts[0], w, h, parts[2]);
            validate_item(kind, &record)?;
            state.items.push(record);
            Ok(format!(
                "{name} capture s{next_id} metadata stored (no pixels)"
            ))
        }
    }
}

fn apply_remove(kind: PanelKind, state: &mut PanelState, value: &str) -> Result<String, String> {
    let name = kind.name();
    let before = state.items.len();
    match kind {
        PanelKind::Emoji => {
            state
                .items
                .retain(|i| i != &format!("recent:{value}") && i != &format!("fav:{value}"));
        }
        _ => {
            state.items.retain(|i| i.split(':').next() != Some(value));
        }
    }
    if state.items.len() == before {
        return Err(format!("{name} remove refused: no such entry {value:?}"));
    }
    Ok(format!("{name} entry {value} removed stored"))
}

fn apply_move(
    kind: PanelKind,
    state: &mut PanelState,
    value: &str,
    delta: i64,
) -> Result<String, String> {
    let name = kind.name();
    if delta == 0 || delta.abs() > 512 {
        return Err(format!(
            "{name} move refused: delta {delta} is out of bounds (-512..=512 excluding 0); refusing, not clamping"
        ));
    }
    let pos = state
        .items
        .iter()
        .position(|i| {
            i.split(':').next() == Some(value)
                || (kind == PanelKind::Emoji && i == &format!("recent:{value}"))
        })
        .ok_or_else(|| format!("{name} move refused: no such entry {value:?}"))?;
    let target = pos as i64 + delta;
    if target < 0 || target >= state.items.len() as i64 {
        return Err(format!(
            "{name} move refused: target position {target} is out of bounds (0..{}); refusing, not clamping",
            state.items.len().saturating_sub(1)
        ));
    }
    let item = state.items.remove(pos);
    state.items.insert(target as usize, item);
    Ok(format!(
        "{name} entry {value} moved to position {target} stored"
    ))
}

/// Shared op parsing for GUI/CLI/agent (one grammar):
/// set <key> <value> | add <value> | remove <value> |
/// move <value> <delta> | clear [confirm-clear] | reset.
pub fn parse_panel_action(
    op: &str,
    name: &str,
    value: &str,
    number: i64,
) -> Result<PanelAction, String> {
    match op {
        "set" => {
            if name.is_empty() {
                Err("set needs a key".into())
            } else {
                Ok(PanelAction::Set { key: name.to_string(), value: value.to_string() })
            }
        }
        "add" => {
            let v = if value.is_empty() { name } else { value };
            if v.is_empty() {
                Err("add needs a value".into())
            } else {
                Ok(PanelAction::Add { value: v.to_string() })
            }
        }
        "remove" => {
            let v = if value.is_empty() { name } else { value };
            if v.is_empty() {
                Err("remove needs a value".into())
            } else {
                Ok(PanelAction::Remove { value: v.to_string() })
            }
        }
        "move" => {
            let v = if value.is_empty() { name } else { value };
            if v.is_empty() {
                Err("move needs a value".into())
            } else {
                Ok(PanelAction::Move { value: v.to_string(), delta: number })
            }
        }
        "clear" => Ok(PanelAction::Clear {
            value: if value.is_empty() { name.to_string() } else { value.to_string() },
        }),
        "reset" => Ok(PanelAction::Reset),
        other => Err(format!(
            "unknown panel op {other:?}: use set|add|remove|move|clear|reset (no capture, paste, insert or share-send op exists)"
        )),
    }
}

impl PanelSurface {
    pub fn status_applied(&self, out: &SurfaceOutcome) -> bool {
        out.status == SurfaceStatus::Applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(key: &str, value: &str) -> PanelAction {
        PanelAction::Set {
            key: key.into(),
            value: value.into(),
        }
    }

    #[test]
    fn shell_next22_widgets_board() {
        let mut w = PanelSurface::in_memory(PanelKind::Widgets);
        assert_eq!(w.state.items.len(), 3);
        assert!(w
            .apply(
                PanelAction::Add {
                    value: "weather".into()
                },
                true
            )
            .is_applied());
        assert!(!w
            .apply(
                PanelAction::Add {
                    value: "weather".into()
                },
                true
            )
            .is_applied());
        assert!(w.apply(set("size:weather", "large"), true).is_applied());
        assert!(w.apply(set("refresh:weather", "30"), true).is_applied());
        let oob = w.apply(set("refresh:weather", "9999"), true);
        assert!(!oob.is_applied() && oob.message.contains("out of bounds"));
        assert!(w
            .apply(
                PanelAction::Move {
                    value: "weather".into(),
                    delta: -1
                },
                true
            )
            .is_applied());
        assert!(!w
            .apply(
                PanelAction::Move {
                    value: "weather".into(),
                    delta: -99
                },
                true
            )
            .is_applied());
        // Precise location and telemetry refuse for everyone.
        assert!(!w.apply(set("location_mode", "precise"), true).is_applied());
        assert!(!w.apply(set("telemetry", "true"), true).is_applied());
        assert!(w.apply(set("location_mode", "city"), true).is_applied());
        assert!(w.apply(set("city", "Bethlehem"), true).is_applied());
        // Agent tighten-only: no news, no location, no add.
        assert!(!w.apply(set("show_news", "true"), false).is_applied());
        assert!(!w.apply(set("location_mode", "city"), false).is_applied());
        assert!(!w
            .apply(
                PanelAction::Add {
                    value: "news".into()
                },
                false
            )
            .is_applied());
        assert!(w.apply(set("show_news", "false"), false).is_applied());
        // Agent rows never carry the city.
        assert!(w.agent_rows().iter().all(|r| !r.contains("Bethlehem")));
        assert!(w
            .state_rows()
            .iter()
            .any(|r| r.contains("seeded local data")));
        assert!(w
            .plan_rows("weather-plan", "")
            .iter()
            .any(|r| r.contains("no network fetch")));
    }

    #[test]
    fn shell_next22_clipboard_panel() {
        let mut c = PanelSurface::in_memory(PanelKind::Clipboard);
        assert_eq!(c.state.pref("history_enabled"), "false");
        assert!(c
            .apply(
                PanelAction::Add {
                    value: "text:12:0:normal:hello world".into()
                },
                true
            )
            .is_applied());
        // Sensitive content: masked, preview not persisted.
        let secret = "ghp_1234567890abcdefghij";
        let out = c.apply(
            PanelAction::Add {
                value: format!("text:24:0:normal:{secret}"),
            },
            true,
        );
        assert!(out.is_applied() && out.message.contains("masked"));
        assert!(c.state.items.iter().all(|i| !i.contains(secret)));
        assert!(c.state_rows().iter().all(|r| !r.contains(secret)));
        // Password-manager entries are never stored.
        assert!(!c
            .apply(
                PanelAction::Add {
                    value: "text:8:0:password-manager:hunter2x".into()
                },
                true
            )
            .is_applied());
        // Oversized entry refuses, never truncates.
        assert!(!c
            .apply(
                PanelAction::Add {
                    value: "image:999999999:0:normal:big".into()
                },
                true
            )
            .is_applied());
        // Pin, agent metadata-only rows, tighten-only toggles.
        assert!(c.apply(set("pin:c1", "true"), true).is_applied());
        assert!(c.agent_rows().iter().all(|r| !r.contains("hello world")));
        assert!(c.agent_rows().iter().any(|r| r == "entries:2"));
        assert!(!c.apply(set("history_enabled", "true"), false).is_applied());
        assert!(!c.apply(set("sync_enabled", "true"), false).is_applied());
        assert!(!c.apply(set("mask_sensitive", "false"), false).is_applied());
        assert!(!c.apply(set("max_entries", "200"), false).is_applied());
        assert!(c.apply(set("max_entries", "10"), false).is_applied());
        assert!(!c
            .apply(
                PanelAction::Add {
                    value: "text:1:0:normal:x".into()
                },
                false
            )
            .is_applied());
        // Clear-all needs the confirm token; agent may clear
        // (privacy-tightening, host-confirmation gated above).
        assert!(!c
            .apply(PanelAction::Clear { value: "".into() }, true)
            .is_applied());
        assert!(c
            .apply(
                PanelAction::Clear {
                    value: "confirm-clear".into()
                },
                false
            )
            .is_applied());
        assert!(c.state.items.is_empty());
        assert!(c
            .plan_rows("paste-plan", "c1")
            .iter()
            .any(|r| r.contains("preview only")));
    }

    #[test]
    fn shell_next22_emoji_picker() {
        let mut e = PanelSurface::in_memory(PanelKind::Emoji);
        let hits = e.plan_rows("search", "thumbs");
        assert!(hits.iter().any(|r| r.contains("thumbs up")));
        assert!(e.apply(set("skin_tone", "medium"), true).is_applied());
        let insert = e.plan_rows("insert-plan", "👍");
        assert!(insert.iter().any(|r| r.contains("👍\u{1F3FD}")));
        assert!(insert.iter().any(|r| r.contains("preview only")));
        assert!(e
            .apply(
                PanelAction::Add {
                    value: "🚀".into()
                },
                true
            )
            .is_applied());
        assert_eq!(e.state.items[0], "recent:🚀");
        assert!(e.apply(set("fav:🚀", "true"), true).is_applied());
        assert!(e.apply(set("tab", "kaomoji"), true).is_applied());
        assert!(!e.apply(set("tab", "stickers"), true).is_applied());
        assert!(!e.apply(set("recent_cap", "999"), true).is_applied());
        // Agent cannot grow recents cap or re-enable GIF source.
        assert!(e.apply(set("gif_source", "none"), false).is_applied());
        assert!(!e.apply(set("gif_source", "local"), false).is_applied());
        assert!(e
            .plan_rows("gif-plan", "")
            .iter()
            .any(|r| r.contains("no network GIF fetch")));
    }

    #[test]
    fn shell_next22_snip_tool() {
        let mut s = PanelSurface::in_memory(PanelKind::Snip);
        assert!(s.apply(set("mode", "freeform"), true).is_applied());
        assert!(s.apply(set("delay_secs", "5"), true).is_applied());
        let oob = s.apply(set("delay_secs", "99"), true);
        assert!(!oob.is_applied() && oob.message.contains("out of bounds"));
        assert!(s.apply(set("tool", "highlighter"), true).is_applied());
        assert!(!s.apply(set("save_folder", "../escape"), true).is_applied());
        assert!(s
            .apply(
                PanelAction::Add {
                    value: "fullscreen:1920x1080:0".into()
                },
                true
            )
            .is_applied());
        assert!(!s
            .apply(
                PanelAction::Add {
                    value: "fullscreen:0x0:0".into()
                },
                true
            )
            .is_applied());
        // Agent cannot enable audio/cursor capture or add captures.
        assert!(!s.apply(set("recording_audio", "true"), false).is_applied());
        assert!(!s.apply(set("include_cursor", "true"), false).is_applied());
        assert!(!s
            .apply(
                PanelAction::Add {
                    value: "window:800x600:0".into()
                },
                false
            )
            .is_applied());
        for plan in [
            "capture-plan",
            "annotate-plan",
            "recording-plan",
            "share-plan",
        ] {
            assert!(
                s.plan_rows(plan, "")
                    .iter()
                    .any(|r| r.contains("preview only")),
                "{plan}"
            );
        }
        // No capture-execute op in the grammar.
        assert!(parse_panel_action("capture", "", "", 0).is_err());
        assert!(parse_panel_action("paste", "", "", 0).is_err());
    }

    #[test]
    fn shell_next22_panel_persistence_guards() {
        let dir = std::env::temp_dir().join(format!("crabby-panels22-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let roots = BackendRoots {
            state_dir: dir.join("applets"),
            config_home: dir.clone(),
        };
        let mut w = PanelSurface::with_roots(PanelKind::Widgets, roots.clone());
        assert!(w.apply(set("refresh_policy", "daily"), true).is_applied());
        let path = state_file(&roots, "widgets_board");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let reloaded = PanelSurface::with_roots(PanelKind::Widgets, roots.clone());
        assert_eq!(reloaded.state.pref("refresh_policy"), "daily");
        // Corrupt state refuses writes instead of resetting.
        std::fs::write(&path, "panel=widgets\nbogus_key=1\n").unwrap();
        let mut corrupt = PanelSurface::with_roots(PanelKind::Widgets, roots.clone());
        assert!(corrupt.load_error.is_some());
        assert!(!corrupt.apply(set("enabled", "false"), true).is_applied());
        // Symlinked state file is refused.
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&path);
            std::os::unix::fs::symlink("/etc/hostname", &path).unwrap();
            let linked = PanelSurface::with_roots(PanelKind::Widgets, roots.clone());
            assert!(linked.load_error.is_some());
        }
        // Sensitive clipboard preview in a hand-edited file refuses.
        let cpath = state_file(&roots, "clipboard_panel");
        std::fs::create_dir_all(cpath.parent().unwrap()).unwrap();
        std::fs::write(
            &cpath,
            "panel=clipboard\nentry=c1:text:4:false:true:0:leaked\n",
        )
        .unwrap();
        let clip = PanelSurface::with_roots(PanelKind::Clipboard, roots);
        assert!(clip.load_error.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

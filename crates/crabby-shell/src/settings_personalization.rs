//! Crabby Settings: Personalization completeness model
//! (`settings.personalization`).
//!
//! Self-contained pure model (std only, no dependencies) covering
//! theme (Light / Dark / Glass / System), accent colour, wallpaper,
//! Start-menu style (Windows / Linux / Crabby), taskbar/dock
//! options, lock-screen appearance, and shell font preference. The
//! shell renders this generically from its own theme tokens.
//!
//! Honesty rules:
//! - Accent and built-in wallpaper gradients are read by the shell
//!   at draw time today (`accent_color()` / `wallpaper_colors()` in
//!   `main.rs`), and their RGB values are mirrored here exactly so
//!   previews cannot drift from what the shell draws. Theme choice
//!   persists and drives shell chrome, but the Settings panel
//!   itself must be routed through theme tokens by the integrator
//!   before Light can be claimed to restyle Settings
//!   (`docs/SETTINGS_CONTROL_PANEL.md` §1.4.1) — the capability
//!   table says so.
//! - `System` theme, custom accent, image/slideshow wallpaper,
//!   Start styles, and taskbar/dock layout are stored preferences
//!   until the shell consumes them; each capability entry names
//!   what is missing instead of implying it works.
//! - This module reads no files and writes nothing. A wallpaper
//!   image path is validated as a *string* (extension, no control
//!   characters); existence/decoding is the shell's job at apply
//!   time, and a missing file must fall back to the built-in
//!   gradient, never a black desktop.
//!
//! Defaults mirror the existing shell settings (`settings.rs`):
//! theme `glass`, accent `orange`, wallpaper `deep-sea`.
//!
//! Persistence is a small `key=value` text format (one key per
//! line, `#` comments). Parsing is strict: unknown keys, duplicate
//! keys, and bad values are all reported, never silently dropped.
//! [`PersonalizationSettings::normalized`] clamps/repairs values
//! constructed in code.

use std::collections::BTreeSet;
use std::fmt;

pub const PAGE_ID: &str = "personalization";
pub const PAGE_LABEL: &str = "Personalization";

// ---------------------------------------------------------------------------
// Row classification (integrator lifts this into the registry)
// ---------------------------------------------------------------------------

/// How a row relates to the real system (SETTINGS_CONTROL_PANEL §8.1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowClass {
    LiveRead,
    /// Changing it changes the shell now.
    Applied,
    AppliedIfBackend,
    /// Stored preference; no consumer yet. Copy must say "Stored".
    Stored,
    Locked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowMeta {
    pub id: &'static str,
    pub class: RowClass,
    pub agent_writable: bool,
    pub confirm_gated: bool,
}

pub const ROW_META: &[RowMeta] = &[
    RowMeta {
        id: "personalization.theme",
        class: RowClass::Applied,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.accent",
        class: RowClass::Applied,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.wallpaper",
        class: RowClass::Applied,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.wallpaper_fit",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.start_style",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.taskbar",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.dock",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.pinned_apps",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.lock_screen",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.font",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.transparency",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
    RowMeta {
        id: "personalization.animations",
        class: RowClass::Stored,
        agent_writable: true,
        confirm_gated: false,
    },
];

pub const KEYWORDS: &[(&str, &[&str])] = &[
    (
        "personalization.theme",
        &[
            "theme",
            "dark mode",
            "light mode",
            "glass",
            "appearance",
            "color mode",
        ],
    ),
    (
        "personalization.accent",
        &[
            "accent",
            "accent colour",
            "accent color",
            "highlight colour",
        ],
    ),
    (
        "personalization.wallpaper",
        &["wallpaper", "background", "desktop background", "slideshow"],
    ),
    (
        "personalization.wallpaper_fit",
        &["wallpaper fit", "fill", "stretch", "tile", "span"],
    ),
    (
        "personalization.start_style",
        &[
            "start menu",
            "start style",
            "launcher style",
            "windows style",
            "linux style",
        ],
    ),
    (
        "personalization.taskbar",
        &["taskbar", "panel", "clock", "system tray", "search box"],
    ),
    (
        "personalization.dock",
        &["dock", "magnification", "auto hide dock"],
    ),
    (
        "personalization.pinned_apps",
        &["pinned", "pin apps", "favourites", "favorites"],
    ),
    (
        "personalization.lock_screen",
        &["lock screen", "lockscreen wallpaper"],
    ),
    ("personalization.font", &["font", "typeface", "text size"]),
    (
        "personalization.transparency",
        &["transparency", "translucent", "blur", "glass intensity"],
    ),
    (
        "personalization.animations",
        &["animations", "motion", "effects"],
    ),
];

// ---------------------------------------------------------------------------
// Colour
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    /// `#f06423` / `f06423` / `#f06` (short form expands per digit).
    pub fn parse_hex(text: &str) -> Option<Rgb> {
        let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
        let digit = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            }
        };
        let bytes = hex.as_bytes();
        match bytes.len() {
            3 => Some(Rgb::new(
                digit(bytes[0])? * 17,
                digit(bytes[1])? * 17,
                digit(bytes[2])? * 17,
            )),
            6 => Some(Rgb::new(
                digit(bytes[0])? * 16 + digit(bytes[1])?,
                digit(bytes[2])? * 16 + digit(bytes[3])?,
                digit(bytes[4])? * 16 + digit(bytes[5])?,
            )),
            _ => None,
        }
    }
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
    /// WCAG relative luminance, 0.0 (black) .. 1.0 (white).
    pub fn relative_luminance(self) -> f32 {
        fn channel(c: u8) -> f32 {
            let v = f32::from(c) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }
    /// WCAG contrast ratio against another colour, 1.0 .. 21.0.
    pub fn contrast_ratio(self, other: Rgb) -> f32 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
    /// Black or white, whichever reads better on this colour —
    /// the foreground for text sitting on an accent fill.
    pub fn readable_foreground(self) -> Rgb {
        if self.contrast_ratio(Rgb::BLACK) >= self.contrast_ratio(Rgb::WHITE) {
            Rgb::BLACK
        } else {
            Rgb::WHITE
        }
    }
    /// Linear blend toward `other` by `t` (0.0 = self, 1.0 = other).
    pub fn blend(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        Rgb::new(
            mix(self.r, other.r),
            mix(self.g, other.g),
            mix(self.b, other.b),
        )
    }
}

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

/// The user's theme *choice*. `System` is a choice, not a look:
/// it resolves through [`Theme::resolve`] once the shell knows
/// the platform preference.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    Light,
    Dark,
    /// Crabby's translucent glass chrome (the default).
    Glass,
    /// Follow the operating system's light/dark preference.
    System,
}

/// The concrete look the shell actually draws with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EffectiveTheme {
    Light,
    Dark,
    Glass,
}

impl Theme {
    pub const ALL: [Theme; 4] = [Theme::Light, Theme::Dark, Theme::Glass, Theme::System];
    pub fn label(self) -> &'static str {
        match self {
            Theme::Light => "Light",
            Theme::Dark => "Dark",
            Theme::Glass => "Glass",
            Theme::System => "System",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Theme::Light => "light",
            Theme::Dark => "dark",
            Theme::Glass => "glass",
            Theme::System => "system",
        }
    }
    pub fn from_name(name: &str) -> Option<Theme> {
        Theme::ALL
            .iter()
            .copied()
            .find(|t| t.name() == name.trim().to_ascii_lowercase())
    }
    /// Resolve to a drawable theme. `system_prefers_dark` is the
    /// platform signal the shell supplies; when it is unknown the
    /// caller passes `None` and `System` falls back to Glass —
    /// Crabby's own default — rather than guessing Light.
    pub fn resolve(self, system_prefers_dark: Option<bool>) -> EffectiveTheme {
        match self {
            Theme::Light => EffectiveTheme::Light,
            Theme::Dark => EffectiveTheme::Dark,
            Theme::Glass => EffectiveTheme::Glass,
            Theme::System => match system_prefers_dark {
                Some(true) => EffectiveTheme::Dark,
                Some(false) => EffectiveTheme::Light,
                None => EffectiveTheme::Glass,
            },
        }
    }
}

impl EffectiveTheme {
    pub fn is_dark(self) -> bool {
        // Glass chrome is drawn over the wallpaper with light text
        // today, so it counts as dark for contrast decisions.
        matches!(self, EffectiveTheme::Dark | EffectiveTheme::Glass)
    }
    pub fn name(self) -> &'static str {
        match self {
            EffectiveTheme::Light => "light",
            EffectiveTheme::Dark => "dark",
            EffectiveTheme::Glass => "glass",
        }
    }
}

// ---------------------------------------------------------------------------
// Accent
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Accent {
    Orange,
    Blue,
    Green,
    Purple,
    Custom(Rgb),
}

impl Accent {
    pub const PRESETS: [Accent; 4] = [Accent::Orange, Accent::Blue, Accent::Green, Accent::Purple];
    pub fn label(self) -> String {
        match self {
            Accent::Orange => "Orange".to_string(),
            Accent::Blue => "Blue".to_string(),
            Accent::Green => "Green".to_string(),
            Accent::Purple => "Purple".to_string(),
            Accent::Custom(rgb) => format!("Custom {}", rgb.to_hex()),
        }
    }
    /// Config name: a preset name, or `#rrggbb` for custom.
    pub fn name(self) -> String {
        match self {
            Accent::Orange => "orange".to_string(),
            Accent::Blue => "blue".to_string(),
            Accent::Green => "green".to_string(),
            Accent::Purple => "purple".to_string(),
            Accent::Custom(rgb) => rgb.to_hex(),
        }
    }
    pub fn from_name(name: &str) -> Option<Accent> {
        match name.trim().to_ascii_lowercase().as_str() {
            "orange" => Some(Accent::Orange),
            "blue" => Some(Accent::Blue),
            "green" => Some(Accent::Green),
            "purple" => Some(Accent::Purple),
            other => Rgb::parse_hex(other).map(Accent::Custom),
        }
    }
    /// The colour the shell draws. Preset values mirror
    /// `accent_color()` in `main.rs` exactly.
    pub fn color(self) -> Rgb {
        match self {
            Accent::Orange => Rgb::new(0xf0, 0x64, 0x23),
            Accent::Blue => Rgb::new(0x2f, 0x7d, 0xf6),
            Accent::Green => Rgb::new(0x1f, 0xa8, 0x6b),
            Accent::Purple => Rgb::new(0x8b, 0x5c, 0xf6),
            Accent::Custom(rgb) => rgb,
        }
    }
    pub fn is_custom(self) -> bool {
        matches!(self, Accent::Custom(_))
    }
}

// ---------------------------------------------------------------------------
// Wallpaper
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuiltinWallpaper {
    DeepSea,
    Sunset,
    Forest,
    Mono,
}

impl BuiltinWallpaper {
    pub const ALL: [BuiltinWallpaper; 4] = [
        BuiltinWallpaper::DeepSea,
        BuiltinWallpaper::Sunset,
        BuiltinWallpaper::Forest,
        BuiltinWallpaper::Mono,
    ];
    pub fn label(self) -> &'static str {
        match self {
            BuiltinWallpaper::DeepSea => "Deep sea",
            BuiltinWallpaper::Sunset => "Sunset",
            BuiltinWallpaper::Forest => "Forest",
            BuiltinWallpaper::Mono => "Mono",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            BuiltinWallpaper::DeepSea => "deep-sea",
            BuiltinWallpaper::Sunset => "sunset",
            BuiltinWallpaper::Forest => "forest",
            BuiltinWallpaper::Mono => "mono",
        }
    }
    pub fn from_name(name: &str) -> Option<BuiltinWallpaper> {
        BuiltinWallpaper::ALL
            .iter()
            .copied()
            .find(|w| w.name() == name.trim().to_ascii_lowercase())
    }
    /// (top, bottom) gradient, mirroring `wallpaper_colors()` in
    /// `main.rs` exactly so previews match the desktop.
    pub fn gradient(self) -> (Rgb, Rgb) {
        match self {
            BuiltinWallpaper::DeepSea => (Rgb::new(0x1e, 0x3a, 0x5f), Rgb::new(0x12, 0x22, 0x38)),
            BuiltinWallpaper::Sunset => (Rgb::new(0x5b, 0x2a, 0x4a), Rgb::new(0x2a, 0x14, 0x2e)),
            BuiltinWallpaper::Forest => (Rgb::new(0x1d, 0x42, 0x33), Rgb::new(0x0e, 0x24, 0x1c)),
            BuiltinWallpaper::Mono => (Rgb::new(0x2b, 0x2f, 0x36), Rgb::new(0x14, 0x16, 0x1a)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WallpaperFit {
    Fill,
    Fit,
    Stretch,
    Tile,
    Center,
    /// One image stretched across all displays.
    Span,
}

impl WallpaperFit {
    pub const ALL: [WallpaperFit; 6] = [
        WallpaperFit::Fill,
        WallpaperFit::Fit,
        WallpaperFit::Stretch,
        WallpaperFit::Tile,
        WallpaperFit::Center,
        WallpaperFit::Span,
    ];
    pub fn label(self) -> &'static str {
        match self {
            WallpaperFit::Fill => "Fill",
            WallpaperFit::Fit => "Fit",
            WallpaperFit::Stretch => "Stretch",
            WallpaperFit::Tile => "Tile",
            WallpaperFit::Center => "Centre",
            WallpaperFit::Span => "Span",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            WallpaperFit::Fill => "fill",
            WallpaperFit::Fit => "fit",
            WallpaperFit::Stretch => "stretch",
            WallpaperFit::Tile => "tile",
            WallpaperFit::Center => "center",
            WallpaperFit::Span => "span",
        }
    }
    pub fn from_name(name: &str) -> Option<WallpaperFit> {
        WallpaperFit::ALL
            .iter()
            .copied()
            .find(|f| f.name() == name.trim().to_ascii_lowercase())
    }
}

/// Where the desktop background comes from. Image/slideshow are
/// stored preferences until the shell can decode and draw them;
/// the built-in gradient is the always-available fallback.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Wallpaper {
    Builtin(BuiltinWallpaper),
    SolidColor(Rgb),
    Image {
        path: String,
        fit: WallpaperFit,
    },
    Slideshow {
        folder: String,
        interval_minutes: u16,
        shuffle: bool,
        fit: WallpaperFit,
    },
}

impl Default for Wallpaper {
    fn default() -> Self {
        Wallpaper::Builtin(BuiltinWallpaper::DeepSea)
    }
}

/// Image extensions the shell's decoders are expected to handle.
/// Validation is by name only; decoding can still fail, and the
/// fallback rule in the module header applies.
pub const WALLPAPER_IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "bmp", "gif"];

pub fn is_plausible_image_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 4096 || path.chars().any(|c| c.is_control()) {
        return false;
    }
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    // A dot in a directory component is not an extension.
    if ext.contains('/') || ext.contains('\\') {
        return false;
    }
    WALLPAPER_IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

impl Wallpaper {
    pub fn label(&self) -> String {
        match self {
            Wallpaper::Builtin(w) => w.label().to_string(),
            Wallpaper::SolidColor(rgb) => format!("Solid {}", rgb.to_hex()),
            Wallpaper::Image { path, .. } => {
                let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
                format!("Picture: {file}")
            }
            Wallpaper::Slideshow {
                interval_minutes, ..
            } => {
                format!("Slideshow, every {interval_minutes} min")
            }
        }
    }
    /// The gradient to draw when no image is (yet) drawable:
    /// built-ins use their own, solid colour is flat, and
    /// image/slideshow fall back to Deep sea rather than black.
    pub fn fallback_gradient(&self) -> (Rgb, Rgb) {
        match self {
            Wallpaper::Builtin(w) => w.gradient(),
            Wallpaper::SolidColor(rgb) => (*rgb, *rgb),
            Wallpaper::Image { .. } | Wallpaper::Slideshow { .. } => {
                BuiltinWallpaper::DeepSea.gradient()
            }
        }
    }
    pub fn fit(&self) -> Option<WallpaperFit> {
        match self {
            Wallpaper::Image { fit, .. } | Wallpaper::Slideshow { fit, .. } => Some(*fit),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Start style, taskbar, dock
// ---------------------------------------------------------------------------

/// Which launcher idiom the Start button opens. This is the
/// headline Crabby choice: familiar Windows, familiar Linux, or
/// Crabby's own crab-centred launcher. Stored until the launcher
/// reads it; picking one also offers a matching taskbar preset
/// via [`StartStyle::taskbar_preset`], applied only on request —
/// a style change must never silently rearrange the user's bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartStyle {
    /// Centred pinned grid + search, Windows 11 idiom.
    Windows,
    /// Left-aligned menu with categories, Linux desktop idiom.
    Linux,
    /// Crabby's own: crab button, glass panel, pinned + recent.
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
    pub fn description(self) -> &'static str {
        match self {
            StartStyle::Windows => "Centred Start button, pinned grid and search",
            StartStyle::Linux => "Left-aligned menu with app categories",
            StartStyle::Crabby => "Crab button with a glass pinned-and-recent panel",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            StartStyle::Windows => "windows",
            StartStyle::Linux => "linux",
            StartStyle::Crabby => "crabby",
        }
    }
    pub fn from_name(name: &str) -> Option<StartStyle> {
        StartStyle::ALL
            .iter()
            .copied()
            .find(|s| s.name() == name.trim().to_ascii_lowercase())
    }
    /// The taskbar arrangement that matches this style. A preset
    /// the UI may *offer*; never auto-applied.
    pub fn taskbar_preset(self) -> TaskbarSettings {
        match self {
            StartStyle::Windows => TaskbarSettings {
                position: BarPosition::Bottom,
                alignment: BarAlignment::Center,
                search_mode: SearchMode::Box,
                ..TaskbarSettings::default()
            },
            StartStyle::Linux => TaskbarSettings {
                position: BarPosition::Bottom,
                alignment: BarAlignment::Start,
                search_mode: SearchMode::Icon,
                show_task_view: false,
                show_widgets: false,
                ..TaskbarSettings::default()
            },
            StartStyle::Crabby => TaskbarSettings {
                position: BarPosition::Bottom,
                alignment: BarAlignment::Center,
                search_mode: SearchMode::Icon,
                ..TaskbarSettings::default()
            },
        }
    }
}

/// A hint, never a decision: guess which Start style a newcomer
/// will find familiar from their previous desktop. Pure over the
/// `XDG_CURRENT_DESKTOP`-style string a caller read; unknown
/// desktops get Crabby's own style.
pub fn suggested_start_style(xdg_current_desktop: &str) -> StartStyle {
    let desktop = xdg_current_desktop.to_ascii_lowercase();
    if desktop.contains("windows") {
        StartStyle::Windows
    } else if [
        "gnome", "kde", "plasma", "xfce", "cinnamon", "mate", "lxqt", "pantheon",
    ]
    .iter()
    .any(|name| desktop.contains(name))
    {
        StartStyle::Linux
    } else {
        StartStyle::Crabby
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarPosition {
    Bottom,
    Top,
    Left,
    Right,
}

impl BarPosition {
    pub const ALL: [BarPosition; 4] = [
        BarPosition::Bottom,
        BarPosition::Top,
        BarPosition::Left,
        BarPosition::Right,
    ];
    pub fn label(self) -> &'static str {
        match self {
            BarPosition::Bottom => "Bottom",
            BarPosition::Top => "Top",
            BarPosition::Left => "Left",
            BarPosition::Right => "Right",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            BarPosition::Bottom => "bottom",
            BarPosition::Top => "top",
            BarPosition::Left => "left",
            BarPosition::Right => "right",
        }
    }
    pub fn from_name(name: &str) -> Option<BarPosition> {
        BarPosition::ALL
            .iter()
            .copied()
            .find(|p| p.name() == name.trim().to_ascii_lowercase())
    }
    pub fn is_vertical(self) -> bool {
        matches!(self, BarPosition::Left | BarPosition::Right)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarAlignment {
    Start,
    Center,
    End,
}

impl BarAlignment {
    pub fn label(self) -> &'static str {
        match self {
            BarAlignment::Start => "Left",
            BarAlignment::Center => "Centre",
            BarAlignment::End => "Right",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            BarAlignment::Start => "start",
            BarAlignment::Center => "center",
            BarAlignment::End => "end",
        }
    }
    pub fn from_name(name: &str) -> Option<BarAlignment> {
        match name.trim().to_ascii_lowercase().as_str() {
            "start" | "left" => Some(BarAlignment::Start),
            "center" | "centre" => Some(BarAlignment::Center),
            "end" | "right" => Some(BarAlignment::End),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarSize {
    Small,
    Medium,
    Large,
}

impl BarSize {
    pub fn label(self) -> &'static str {
        match self {
            BarSize::Small => "Small",
            BarSize::Medium => "Medium",
            BarSize::Large => "Large",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            BarSize::Small => "small",
            BarSize::Medium => "medium",
            BarSize::Large => "large",
        }
    }
    pub fn from_name(name: &str) -> Option<BarSize> {
        match name.trim().to_ascii_lowercase().as_str() {
            "small" => Some(BarSize::Small),
            "medium" => Some(BarSize::Medium),
            "large" => Some(BarSize::Large),
            _ => None,
        }
    }
    /// Bar thickness in logical pixels.
    pub fn thickness_px(self) -> u16 {
        match self {
            BarSize::Small => 36,
            BarSize::Medium => 48,
            BarSize::Large => 64,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CombineButtons {
    Always,
    WhenFull,
    Never,
}

impl CombineButtons {
    pub fn label(self) -> &'static str {
        match self {
            CombineButtons::Always => "Always combine, hide labels",
            CombineButtons::WhenFull => "Combine when taskbar is full",
            CombineButtons::Never => "Never combine, show labels",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            CombineButtons::Always => "always",
            CombineButtons::WhenFull => "when-full",
            CombineButtons::Never => "never",
        }
    }
    pub fn from_name(name: &str) -> Option<CombineButtons> {
        match name.trim().to_ascii_lowercase().as_str() {
            "always" => Some(CombineButtons::Always),
            "when-full" => Some(CombineButtons::WhenFull),
            "never" => Some(CombineButtons::Never),
            _ => None,
        }
    }
    pub fn shows_labels(self) -> bool {
        matches!(self, CombineButtons::Never)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchMode {
    Hidden,
    Icon,
    Box,
}

impl SearchMode {
    pub fn label(self) -> &'static str {
        match self {
            SearchMode::Hidden => "Hidden",
            SearchMode::Icon => "Search icon",
            SearchMode::Box => "Search box",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            SearchMode::Hidden => "hidden",
            SearchMode::Icon => "icon",
            SearchMode::Box => "box",
        }
    }
    pub fn from_name(name: &str) -> Option<SearchMode> {
        match name.trim().to_ascii_lowercase().as_str() {
            "hidden" => Some(SearchMode::Hidden),
            "icon" => Some(SearchMode::Icon),
            "box" => Some(SearchMode::Box),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TaskbarSettings {
    pub position: BarPosition,
    pub alignment: BarAlignment,
    pub size: BarSize,
    pub auto_hide: bool,
    pub combine: CombineButtons,
    pub search_mode: SearchMode,
    pub show_task_view: bool,
    pub show_widgets: bool,
    pub show_clock: bool,
    pub clock_show_date: bool,
    pub clock_show_seconds: bool,
    pub show_tray: bool,
    /// Show the taskbar on every display (stored; multi-monitor
    /// shell behaviour is the compositor's to confirm).
    pub on_all_displays: bool,
}

impl Default for TaskbarSettings {
    fn default() -> Self {
        TaskbarSettings {
            position: BarPosition::Bottom,
            alignment: BarAlignment::Center,
            size: BarSize::Medium,
            auto_hide: false,
            combine: CombineButtons::Always,
            search_mode: SearchMode::Icon,
            show_task_view: true,
            show_widgets: true,
            show_clock: true,
            clock_show_date: true,
            clock_show_seconds: false,
            show_tray: true,
            on_all_displays: true,
        }
    }
}

/// Dock options, used when the bar is in dock mode (Linux/Crabby
/// styles). Kept separate from the taskbar so switching styles
/// does not destroy either arrangement.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DockSettings {
    pub enabled: bool,
    pub position: BarPosition,
    pub icon_size_px: u16,
    pub magnification: bool,
    /// Magnification strength, percent of icon size (100 = none).
    pub magnification_pct: u16,
    pub auto_hide: bool,
    pub show_running_indicators: bool,
    pub show_trash: bool,
}

impl Default for DockSettings {
    fn default() -> Self {
        DockSettings {
            enabled: false,
            position: BarPosition::Bottom,
            icon_size_px: 48,
            magnification: true,
            magnification_pct: 150,
            auto_hide: true,
            show_running_indicators: true,
            show_trash: true,
        }
    }
}

impl DockSettings {
    pub const MIN_ICON_PX: u16 = 24;
    pub const MAX_ICON_PX: u16 = 96;
    /// Icon size under the cursor when magnification is on.
    pub fn magnified_icon_px(&self) -> u16 {
        if self.magnification {
            ((u32::from(self.icon_size_px) * u32::from(self.magnification_pct)) / 100) as u16
        } else {
            self.icon_size_px
        }
    }
}

// ---------------------------------------------------------------------------
// Lock screen, font, effects
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LockScreenSettings {
    /// `None` = reuse the desktop wallpaper.
    pub wallpaper: Option<Wallpaper>,
    pub show_clock: bool,
    /// Stored preference only: whether notifications *may* show
    /// is enforced by the notifications page, not here. This flag
    /// is the appearance choice, never a privacy guarantee.
    pub show_notifications: bool,
    pub show_user_picture: bool,
}

impl Default for LockScreenSettings {
    fn default() -> Self {
        LockScreenSettings {
            wallpaper: None,
            show_clock: true,
            show_notifications: true,
            show_user_picture: true,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FontSettings {
    /// Family name; empty = shell default. Stored until the text
    /// engine loads user fonts.
    pub family: String,
    /// UI text scale, percent. Accessibility text scale (its own
    /// page) multiplies on top of this; neither overrides the
    /// other silently.
    pub scale_pct: u16,
}

impl Default for FontSettings {
    fn default() -> Self {
        FontSettings {
            family: String::new(),
            scale_pct: 100,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EffectsSettings {
    pub transparency: bool,
    /// Glass intensity 0..=100 when transparency is on.
    pub glass_intensity_pct: u8,
    pub animations: bool,
    pub accent_on_title_bars: bool,
    pub accent_on_taskbar: bool,
    /// Window corner radius, logical pixels (0 = square).
    pub corner_radius_px: u8,
}

impl Default for EffectsSettings {
    fn default() -> Self {
        EffectsSettings {
            transparency: true,
            glass_intensity_pct: 70,
            animations: true,
            accent_on_title_bars: false,
            accent_on_taskbar: false,
            corner_radius_px: 10,
        }
    }
}

/// App ids pinned to Start/taskbar, in display order.
pub fn is_valid_app_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !id.starts_with(['.', '-'])
}

pub const MAX_PINNED_APPS: usize = 48;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PersonalizationSettings {
    pub theme: Theme,
    pub accent: Accent,
    pub wallpaper: Wallpaper,
    pub start_style: StartStyle,
    pub taskbar: TaskbarSettings,
    pub dock: DockSettings,
    pub pinned_apps: Vec<String>,
    pub lock_screen: LockScreenSettings,
    pub font: FontSettings,
    pub effects: EffectsSettings,
}

impl Default for PersonalizationSettings {
    fn default() -> Self {
        PersonalizationSettings {
            theme: Theme::Glass,
            accent: Accent::Orange,
            wallpaper: Wallpaper::default(),
            start_style: StartStyle::Crabby,
            taskbar: TaskbarSettings::default(),
            dock: DockSettings::default(),
            pinned_apps: Vec::new(),
            lock_screen: LockScreenSettings::default(),
            font: FontSettings::default(),
            effects: EffectsSettings::default(),
        }
    }
}

impl PersonalizationSettings {
    pub fn pin_app(&mut self, app_id: &str) -> bool {
        if !is_valid_app_id(app_id)
            || self.pinned_apps.iter().any(|id| id == app_id)
            || self.pinned_apps.len() >= MAX_PINNED_APPS
        {
            return false;
        }
        self.pinned_apps.push(app_id.to_string());
        true
    }
    pub fn unpin_app(&mut self, app_id: &str) -> bool {
        let before = self.pinned_apps.len();
        self.pinned_apps.retain(|id| id != app_id);
        self.pinned_apps.len() != before
    }
    /// Move a pinned app one slot; `false` at the edges / unknown.
    pub fn move_pinned(&mut self, app_id: &str, delta: i32) -> bool {
        let Some(index) = self.pinned_apps.iter().position(|id| id == app_id) else {
            return false;
        };
        let target = index as i32 + delta;
        if target < 0 || target as usize >= self.pinned_apps.len() {
            return false;
        }
        self.pinned_apps.swap(index, target as usize);
        true
    }
    /// One-line summary for a settings home card / agent read.
    pub fn summary(&self) -> String {
        format!(
            "{} theme, {} accent, {} wallpaper, {} Start",
            self.theme.label(),
            self.accent.label(),
            self.wallpaper.label(),
            self.start_style.label()
        )
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ConfigError {
    pub key: String,
    pub message: String,
}

impl ConfigError {
    fn new(key: &str, message: impl Into<String>) -> ConfigError {
        ConfigError {
            key: key.to_string(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.message)
    }
}

fn validate_wallpaper(key: &str, wallpaper: &Wallpaper, errors: &mut Vec<ConfigError>) {
    match wallpaper {
        Wallpaper::Builtin(_) | Wallpaper::SolidColor(_) => {}
        Wallpaper::Image { path, .. } => {
            if !is_plausible_image_path(path) {
                errors.push(ConfigError::new(
                    key,
                    format!("not a plausible image path: {path:?}"),
                ));
            }
        }
        Wallpaper::Slideshow {
            folder,
            interval_minutes,
            ..
        } => {
            if folder.is_empty() || folder.chars().any(|c| c.is_control()) {
                errors.push(ConfigError::new(
                    key,
                    "slideshow folder is empty or invalid",
                ));
            }
            if !(1..=1440).contains(interval_minutes) {
                errors.push(ConfigError::new(
                    key,
                    format!("slideshow interval {interval_minutes} min is outside 1..=1440"),
                ));
            }
        }
    }
}

impl PersonalizationSettings {
    /// Collect *all* problems, so a UI can show them together.
    pub fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        validate_wallpaper("wallpaper", &self.wallpaper, &mut errors);
        if let Some(wallpaper) = &self.lock_screen.wallpaper {
            validate_wallpaper("lock_screen.wallpaper", wallpaper, &mut errors);
        }
        if self.pinned_apps.len() > MAX_PINNED_APPS {
            errors.push(ConfigError::new(
                "pinned_apps",
                format!(
                    "{} pinned apps exceeds the maximum of {MAX_PINNED_APPS}",
                    self.pinned_apps.len()
                ),
            ));
        }
        let mut seen = BTreeSet::new();
        for id in &self.pinned_apps {
            if !is_valid_app_id(id) {
                errors.push(ConfigError::new(
                    "pinned_apps",
                    format!("invalid app id {id:?}"),
                ));
            }
            if !seen.insert(id) {
                errors.push(ConfigError::new(
                    "pinned_apps",
                    format!("duplicate pinned app {id:?}"),
                ));
            }
        }
        if !(DockSettings::MIN_ICON_PX..=DockSettings::MAX_ICON_PX)
            .contains(&self.dock.icon_size_px)
        {
            errors.push(ConfigError::new(
                "dock.icon_size_px",
                format!(
                    "icon size {}px is outside {}..={}",
                    self.dock.icon_size_px,
                    DockSettings::MIN_ICON_PX,
                    DockSettings::MAX_ICON_PX
                ),
            ));
        }
        if !(100..=250).contains(&self.dock.magnification_pct) {
            errors.push(ConfigError::new(
                "dock.magnification_pct",
                format!(
                    "magnification {}% is outside 100..=250",
                    self.dock.magnification_pct
                ),
            ));
        }
        if !(75..=200).contains(&self.font.scale_pct) {
            errors.push(ConfigError::new(
                "font.scale_pct",
                format!("font scale {}% is outside 75..=200", self.font.scale_pct),
            ));
        }
        if self.font.family.chars().any(|c| c.is_control() || c == '=')
            || self.font.family.len() > 128
        {
            errors.push(ConfigError::new("font.family", "invalid font family name"));
        }
        if self.effects.glass_intensity_pct > 100 {
            errors.push(ConfigError::new(
                "effects.glass_intensity_pct",
                format!(
                    "glass intensity {}% is above 100%",
                    self.effects.glass_intensity_pct
                ),
            ));
        }
        if self.effects.corner_radius_px > 32 {
            errors.push(ConfigError::new(
                "effects.corner_radius_px",
                format!(
                    "corner radius {}px is above 32px",
                    self.effects.corner_radius_px
                ),
            ));
        }
        errors
    }

    /// Clamp ranges, dedupe pins, and fall back from structurally
    /// invalid wallpapers. Repair for in-code construction;
    /// config *parsing* stays strict.
    pub fn normalized(mut self) -> Self {
        let mut errors = Vec::new();
        validate_wallpaper("wallpaper", &self.wallpaper, &mut errors);
        if !errors.is_empty() {
            self.wallpaper = Wallpaper::default();
        }
        if let Some(wallpaper) = &self.lock_screen.wallpaper {
            let mut lock_errors = Vec::new();
            validate_wallpaper("lock_screen.wallpaper", wallpaper, &mut lock_errors);
            if !lock_errors.is_empty() {
                self.lock_screen.wallpaper = None;
            }
        }
        let mut seen = BTreeSet::new();
        self.pinned_apps
            .retain(|id| is_valid_app_id(id) && seen.insert(id.clone()));
        self.pinned_apps.truncate(MAX_PINNED_APPS);
        self.dock.icon_size_px = self
            .dock
            .icon_size_px
            .clamp(DockSettings::MIN_ICON_PX, DockSettings::MAX_ICON_PX);
        self.dock.magnification_pct = self.dock.magnification_pct.clamp(100, 250);
        self.font.scale_pct = self.font.scale_pct.clamp(75, 200);
        self.effects.glass_intensity_pct = self.effects.glass_intensity_pct.min(100);
        self.effects.corner_radius_px = self.effects.corner_radius_px.min(32);
        self
    }
}

// ---------------------------------------------------------------------------
// Config text (key=value, strict)
// ---------------------------------------------------------------------------

fn bool_text(v: bool) -> &'static str {
    if v {
        "true"
    } else {
        "false"
    }
}

fn wallpaper_lines(prefix: &str, wallpaper: &Wallpaper, out: &mut String) {
    let mut line = |key: String, value: &str| {
        out.push_str(&key);
        out.push('=');
        out.push_str(value);
        out.push('\n');
    };
    match wallpaper {
        Wallpaper::Builtin(w) => {
            line(format!("{prefix}.kind"), "builtin");
            line(format!("{prefix}.builtin"), w.name());
        }
        Wallpaper::SolidColor(rgb) => {
            line(format!("{prefix}.kind"), "solid");
            line(format!("{prefix}.color"), &rgb.to_hex());
        }
        Wallpaper::Image { path, fit } => {
            line(format!("{prefix}.kind"), "image");
            line(format!("{prefix}.path"), path);
            line(format!("{prefix}.fit"), fit.name());
        }
        Wallpaper::Slideshow {
            folder,
            interval_minutes,
            shuffle,
            fit,
        } => {
            line(format!("{prefix}.kind"), "slideshow");
            line(format!("{prefix}.folder"), folder);
            line(
                format!("{prefix}.interval_minutes"),
                &interval_minutes.to_string(),
            );
            line(format!("{prefix}.shuffle"), bool_text(*shuffle));
            line(format!("{prefix}.fit"), fit.name());
        }
    }
}

impl PersonalizationSettings {
    /// Canonical text form: fixed key order, so equal settings
    /// produce equal text.
    pub fn to_config_text(&self) -> String {
        let mut out = String::from("# Crabby personalization settings\nversion=1\n");
        let mut line = |key: &str, value: &str| {
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            out.push('\n');
        };
        line("theme", self.theme.name());
        line("accent", &self.accent.name());
        line("start_style", self.start_style.name());
        line("taskbar.position", self.taskbar.position.name());
        line("taskbar.alignment", self.taskbar.alignment.name());
        line("taskbar.size", self.taskbar.size.name());
        line("taskbar.auto_hide", bool_text(self.taskbar.auto_hide));
        line("taskbar.combine", self.taskbar.combine.name());
        line("taskbar.search_mode", self.taskbar.search_mode.name());
        line(
            "taskbar.show_task_view",
            bool_text(self.taskbar.show_task_view),
        );
        line("taskbar.show_widgets", bool_text(self.taskbar.show_widgets));
        line("taskbar.show_clock", bool_text(self.taskbar.show_clock));
        line(
            "taskbar.clock_show_date",
            bool_text(self.taskbar.clock_show_date),
        );
        line(
            "taskbar.clock_show_seconds",
            bool_text(self.taskbar.clock_show_seconds),
        );
        line("taskbar.show_tray", bool_text(self.taskbar.show_tray));
        line(
            "taskbar.on_all_displays",
            bool_text(self.taskbar.on_all_displays),
        );
        line("dock.enabled", bool_text(self.dock.enabled));
        line("dock.position", self.dock.position.name());
        line("dock.icon_size_px", &self.dock.icon_size_px.to_string());
        line("dock.magnification", bool_text(self.dock.magnification));
        line(
            "dock.magnification_pct",
            &self.dock.magnification_pct.to_string(),
        );
        line("dock.auto_hide", bool_text(self.dock.auto_hide));
        line(
            "dock.show_running_indicators",
            bool_text(self.dock.show_running_indicators),
        );
        line("dock.show_trash", bool_text(self.dock.show_trash));
        line("pinned_apps", &self.pinned_apps.join(","));
        line(
            "lock_screen.show_clock",
            bool_text(self.lock_screen.show_clock),
        );
        line(
            "lock_screen.show_notifications",
            bool_text(self.lock_screen.show_notifications),
        );
        line(
            "lock_screen.show_user_picture",
            bool_text(self.lock_screen.show_user_picture),
        );
        line(
            "lock_screen.wallpaper_source",
            if self.lock_screen.wallpaper.is_some() {
                "custom"
            } else {
                "desktop"
            },
        );
        line("font.family", &self.font.family);
        line("font.scale_pct", &self.font.scale_pct.to_string());
        line("effects.transparency", bool_text(self.effects.transparency));
        line(
            "effects.glass_intensity_pct",
            &self.effects.glass_intensity_pct.to_string(),
        );
        line("effects.animations", bool_text(self.effects.animations));
        line(
            "effects.accent_on_title_bars",
            bool_text(self.effects.accent_on_title_bars),
        );
        line(
            "effects.accent_on_taskbar",
            bool_text(self.effects.accent_on_taskbar),
        );
        line(
            "effects.corner_radius_px",
            &self.effects.corner_radius_px.to_string(),
        );
        wallpaper_lines("wallpaper", &self.wallpaper, &mut out);
        if let Some(wallpaper) = &self.lock_screen.wallpaper {
            wallpaper_lines("lock_screen.wallpaper", wallpaper, &mut out);
        }
        out
    }

    /// Strict parse: every unknown key, duplicate, and bad value
    /// is reported. Missing keys fall back to defaults.
    pub fn from_config_text(text: &str) -> Result<PersonalizationSettings, Vec<ConfigError>> {
        use std::collections::BTreeMap;
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        let mut errors = Vec::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                errors.push(ConfigError::new(line, "expected key=value"));
                continue;
            };
            let (key, value) = (key.trim().to_string(), value.trim().to_string());
            if map.insert(key.clone(), value).is_some() {
                errors.push(ConfigError::new(&key, "duplicate key"));
            }
        }

        const KNOWN: &[&str] = &[
            "version",
            "theme",
            "accent",
            "start_style",
            "taskbar.position",
            "taskbar.alignment",
            "taskbar.size",
            "taskbar.auto_hide",
            "taskbar.combine",
            "taskbar.search_mode",
            "taskbar.show_task_view",
            "taskbar.show_widgets",
            "taskbar.show_clock",
            "taskbar.clock_show_date",
            "taskbar.clock_show_seconds",
            "taskbar.show_tray",
            "taskbar.on_all_displays",
            "dock.enabled",
            "dock.position",
            "dock.icon_size_px",
            "dock.magnification",
            "dock.magnification_pct",
            "dock.auto_hide",
            "dock.show_running_indicators",
            "dock.show_trash",
            "pinned_apps",
            "lock_screen.show_clock",
            "lock_screen.show_notifications",
            "lock_screen.show_user_picture",
            "lock_screen.wallpaper_source",
            "font.family",
            "font.scale_pct",
            "effects.transparency",
            "effects.glass_intensity_pct",
            "effects.animations",
            "effects.accent_on_title_bars",
            "effects.accent_on_taskbar",
            "effects.corner_radius_px",
        ];
        let wallpaper_key = |key: &str| {
            ["wallpaper.", "lock_screen.wallpaper."]
                .iter()
                .any(|prefix| {
                    key.strip_prefix(prefix).is_some_and(|rest| {
                        matches!(
                            rest,
                            "kind"
                                | "builtin"
                                | "color"
                                | "path"
                                | "fit"
                                | "folder"
                                | "interval_minutes"
                                | "shuffle"
                        )
                    })
                })
        };
        for key in map.keys() {
            if !KNOWN.contains(&key.as_str()) && !wallpaper_key(key) {
                errors.push(ConfigError::new(key, "unknown key"));
            }
        }

        let mut s = PersonalizationSettings::default();
        let get = |key: &str| map.get(key).map(|v| v.as_str());
        let parse_bool = |key: &str, slot: &mut bool, errors: &mut Vec<ConfigError>| {
            if let Some(value) = get(key) {
                match value {
                    "true" => *slot = true,
                    "false" => *slot = false,
                    _ => errors.push(ConfigError::new(
                        key,
                        format!("expected true/false, got {value:?}"),
                    )),
                }
            }
        };
        if let Some(value) = get("version") {
            if value != "1" {
                errors.push(ConfigError::new(
                    "version",
                    format!("unsupported version {value:?}"),
                ));
            }
        }
        if let Some(value) = get("theme") {
            match Theme::from_name(value) {
                Some(theme) => s.theme = theme,
                None => errors.push(ConfigError::new(
                    "theme",
                    format!("unknown theme {value:?}"),
                )),
            }
        }
        if let Some(value) = get("accent") {
            match Accent::from_name(value) {
                Some(accent) => s.accent = accent,
                None => errors.push(ConfigError::new(
                    "accent",
                    format!("unknown accent {value:?}"),
                )),
            }
        }
        if let Some(value) = get("start_style") {
            match StartStyle::from_name(value) {
                Some(style) => s.start_style = style,
                None => errors.push(ConfigError::new(
                    "start_style",
                    format!("unknown start style {value:?}"),
                )),
            }
        }
        if let Some(value) = get("taskbar.position") {
            match BarPosition::from_name(value) {
                Some(v) => s.taskbar.position = v,
                None => errors.push(ConfigError::new(
                    "taskbar.position",
                    format!("unknown position {value:?}"),
                )),
            }
        }
        if let Some(value) = get("taskbar.alignment") {
            match BarAlignment::from_name(value) {
                Some(v) => s.taskbar.alignment = v,
                None => errors.push(ConfigError::new(
                    "taskbar.alignment",
                    format!("unknown alignment {value:?}"),
                )),
            }
        }
        if let Some(value) = get("taskbar.size") {
            match BarSize::from_name(value) {
                Some(v) => s.taskbar.size = v,
                None => errors.push(ConfigError::new(
                    "taskbar.size",
                    format!("unknown size {value:?}"),
                )),
            }
        }
        if let Some(value) = get("taskbar.combine") {
            match CombineButtons::from_name(value) {
                Some(v) => s.taskbar.combine = v,
                None => errors.push(ConfigError::new(
                    "taskbar.combine",
                    format!("unknown combine mode {value:?}"),
                )),
            }
        }
        if let Some(value) = get("taskbar.search_mode") {
            match SearchMode::from_name(value) {
                Some(v) => s.taskbar.search_mode = v,
                None => errors.push(ConfigError::new(
                    "taskbar.search_mode",
                    format!("unknown search mode {value:?}"),
                )),
            }
        }
        if let Some(value) = get("dock.position") {
            match BarPosition::from_name(value) {
                Some(v) => s.dock.position = v,
                None => errors.push(ConfigError::new(
                    "dock.position",
                    format!("unknown position {value:?}"),
                )),
            }
        }
        parse_bool("taskbar.auto_hide", &mut s.taskbar.auto_hide, &mut errors);
        parse_bool(
            "taskbar.show_task_view",
            &mut s.taskbar.show_task_view,
            &mut errors,
        );
        parse_bool(
            "taskbar.show_widgets",
            &mut s.taskbar.show_widgets,
            &mut errors,
        );
        parse_bool("taskbar.show_clock", &mut s.taskbar.show_clock, &mut errors);
        parse_bool(
            "taskbar.clock_show_date",
            &mut s.taskbar.clock_show_date,
            &mut errors,
        );
        parse_bool(
            "taskbar.clock_show_seconds",
            &mut s.taskbar.clock_show_seconds,
            &mut errors,
        );
        parse_bool("taskbar.show_tray", &mut s.taskbar.show_tray, &mut errors);
        parse_bool(
            "taskbar.on_all_displays",
            &mut s.taskbar.on_all_displays,
            &mut errors,
        );
        parse_bool("dock.enabled", &mut s.dock.enabled, &mut errors);
        parse_bool("dock.magnification", &mut s.dock.magnification, &mut errors);
        parse_bool("dock.auto_hide", &mut s.dock.auto_hide, &mut errors);
        parse_bool(
            "dock.show_running_indicators",
            &mut s.dock.show_running_indicators,
            &mut errors,
        );
        parse_bool("dock.show_trash", &mut s.dock.show_trash, &mut errors);
        parse_bool(
            "lock_screen.show_clock",
            &mut s.lock_screen.show_clock,
            &mut errors,
        );
        parse_bool(
            "lock_screen.show_notifications",
            &mut s.lock_screen.show_notifications,
            &mut errors,
        );
        parse_bool(
            "lock_screen.show_user_picture",
            &mut s.lock_screen.show_user_picture,
            &mut errors,
        );
        parse_bool(
            "effects.transparency",
            &mut s.effects.transparency,
            &mut errors,
        );
        parse_bool("effects.animations", &mut s.effects.animations, &mut errors);
        parse_bool(
            "effects.accent_on_title_bars",
            &mut s.effects.accent_on_title_bars,
            &mut errors,
        );
        parse_bool(
            "effects.accent_on_taskbar",
            &mut s.effects.accent_on_taskbar,
            &mut errors,
        );

        let parse_num = |key: &str, errors: &mut Vec<ConfigError>| -> Option<u32> {
            match get(key) {
                None => None,
                Some(value) => match value.parse::<u32>() {
                    Ok(n) => Some(n),
                    Err(_) => {
                        errors.push(ConfigError::new(
                            key,
                            format!("expected a number, got {value:?}"),
                        ));
                        None
                    }
                },
            }
        };
        if let Some(n) = parse_num("dock.icon_size_px", &mut errors) {
            s.dock.icon_size_px = n.min(u32::from(u16::MAX)) as u16;
        }
        if let Some(n) = parse_num("dock.magnification_pct", &mut errors) {
            s.dock.magnification_pct = n.min(u32::from(u16::MAX)) as u16;
        }
        if let Some(n) = parse_num("font.scale_pct", &mut errors) {
            s.font.scale_pct = n.min(u32::from(u16::MAX)) as u16;
        }
        if let Some(n) = parse_num("effects.glass_intensity_pct", &mut errors) {
            s.effects.glass_intensity_pct = n.min(255) as u8;
        }
        if let Some(n) = parse_num("effects.corner_radius_px", &mut errors) {
            s.effects.corner_radius_px = n.min(255) as u8;
        }
        if let Some(value) = get("pinned_apps") {
            if !value.is_empty() {
                s.pinned_apps = value.split(',').map(|id| id.trim().to_string()).collect();
            }
        }
        if let Some(value) = get("font.family") {
            s.font.family = value.to_string();
        }

        fn parse_wallpaper(
            map: &std::collections::BTreeMap<String, String>,
            prefix: &str,
            errors: &mut Vec<ConfigError>,
        ) -> Option<Wallpaper> {
            let get = |suffix: &str| map.get(&format!("{prefix}.{suffix}")).map(|v| v.as_str());
            let kind = get("kind")?;
            let fit = match get("fit") {
                None => WallpaperFit::Fill,
                Some(value) => match WallpaperFit::from_name(value) {
                    Some(fit) => fit,
                    None => {
                        errors.push(ConfigError::new(
                            &format!("{prefix}.fit"),
                            format!("unknown fit {value:?}"),
                        ));
                        WallpaperFit::Fill
                    }
                },
            };
            match kind {
                "builtin" => match get("builtin").and_then(BuiltinWallpaper::from_name) {
                    Some(w) => Some(Wallpaper::Builtin(w)),
                    None => {
                        errors.push(ConfigError::new(
                            &format!("{prefix}.builtin"),
                            "missing or unknown built-in wallpaper",
                        ));
                        None
                    }
                },
                "solid" => match get("color").and_then(Rgb::parse_hex) {
                    Some(rgb) => Some(Wallpaper::SolidColor(rgb)),
                    None => {
                        errors.push(ConfigError::new(
                            &format!("{prefix}.color"),
                            "missing or invalid colour (expected #rrggbb)",
                        ));
                        None
                    }
                },
                "image" => match get("path") {
                    Some(path) => Some(Wallpaper::Image {
                        path: path.to_string(),
                        fit,
                    }),
                    None => {
                        errors.push(ConfigError::new(
                            &format!("{prefix}.path"),
                            "missing image path",
                        ));
                        None
                    }
                },
                "slideshow" => {
                    let folder = get("folder").unwrap_or("").to_string();
                    let interval = get("interval_minutes")
                        .and_then(|v| v.parse::<u16>().ok())
                        .unwrap_or(30);
                    let shuffle = get("shuffle") == Some("true");
                    Some(Wallpaper::Slideshow {
                        folder,
                        interval_minutes: interval,
                        shuffle,
                        fit,
                    })
                }
                other => {
                    errors.push(ConfigError::new(
                        &format!("{prefix}.kind"),
                        format!("unknown wallpaper kind {other:?}"),
                    ));
                    None
                }
            }
        }
        if let Some(wallpaper) = parse_wallpaper(&map, "wallpaper", &mut errors) {
            s.wallpaper = wallpaper;
        }
        match get("lock_screen.wallpaper_source") {
            None | Some("desktop") => {}
            Some("custom") => {
                s.lock_screen.wallpaper =
                    parse_wallpaper(&map, "lock_screen.wallpaper", &mut errors);
                if s.lock_screen.wallpaper.is_none() && errors.is_empty() {
                    errors.push(ConfigError::new(
                        "lock_screen.wallpaper_source",
                        "custom lock wallpaper chosen but none defined",
                    ));
                }
            }
            Some(other) => errors.push(ConfigError::new(
                "lock_screen.wallpaper_source",
                format!("expected desktop/custom, got {other:?}"),
            )),
        }

        errors.extend(s.validate());
        if errors.is_empty() {
            Ok(s)
        } else {
            Err(errors)
        }
    }
}

// ---------------------------------------------------------------------------
// Honest platform capabilities
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
    Other,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Other
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Support {
    Supported,
    ReadOnly(&'static str),
    /// Preference is stored; nothing consumes it yet.
    Stored(&'static str),
    NotImplemented(&'static str),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BackendCapabilities {
    pub theme: Support,
    pub system_theme_signal: Support,
    pub accent: Support,
    pub builtin_wallpaper: Support,
    pub image_wallpaper: Support,
    pub start_style: Support,
    pub taskbar_layout: Support,
    pub dock: Support,
    pub lock_screen: Support,
    pub font: Support,
}

/// What the shell can really do with each preference today.
/// Personalization is mostly shell-drawn, so the split is
/// "shell reads it at draw time" vs "stored until the shell
/// learns to", on every platform; only the System-theme signal
/// is platform-specific.
pub fn backend_capabilities(platform: Platform) -> BackendCapabilities {
    let system_theme_signal = match platform {
        Platform::Linux => Support::Stored(
            "no freedesktop appearance-portal reader yet; System falls back to Glass",
        ),
        Platform::Windows => Support::NotImplemented(
            "Windows backend not written yet (AppsUseLightTheme registry value)",
        ),
        Platform::MacOs => {
            Support::NotImplemented("macOS backend not written yet (AppleInterfaceStyle)")
        }
        Platform::Other => Support::NotImplemented("no platform backend for this OS"),
    };
    BackendCapabilities {
        theme: Support::Stored(
            "choice persists and drives shell chrome; the Settings panel itself \
             must move to theme tokens before Light restyles Settings",
        ),
        system_theme_signal,
        accent: Support::Supported,
        builtin_wallpaper: Support::Supported,
        image_wallpaper: Support::Stored(
            "image decoding/drawing in the shell pending; built-in gradient is the fallback",
        ),
        start_style: Support::Stored("launcher does not read the style choice yet"),
        taskbar_layout: Support::Stored("shell bar layout is fixed until it reads these options"),
        dock: Support::Stored("no dock surface in the shell yet"),
        lock_screen: Support::Stored("lock screen does not read appearance options yet"),
        font: Support::Stored("text engine does not load user font choices yet"),
    }
}

// ---------------------------------------------------------------------------
// Semantic agent actions, permissions, audit
// ---------------------------------------------------------------------------

/// Deny-by-default: an action runs only if its exact permission
/// was granted. Appearance, shell layout, and reset are separate
/// grants; there is no wildcard and no raw-config escape hatch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentPermission {
    ReadPersonalization,
    ModifyAppearance,
    ModifyShellLayout,
    ResetPersonalization,
}

impl AgentPermission {
    pub fn label(self) -> &'static str {
        match self {
            AgentPermission::ReadPersonalization => "read personalization settings",
            AgentPermission::ModifyAppearance => "change theme, accent, and wallpaper",
            AgentPermission::ModifyShellLayout => "change Start style, taskbar, dock, and pins",
            AgentPermission::ResetPersonalization => "reset personalization settings",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PersonalizationAction {
    GetSettings,
    SetTheme {
        theme: Theme,
    },
    SetAccent {
        accent: Accent,
    },
    SetWallpaper {
        wallpaper: Wallpaper,
    },
    SetStartStyle {
        style: StartStyle,
    },
    /// Apply the matching taskbar preset for a Start style.
    /// Separate from `SetStartStyle` so a style change alone
    /// never rearranges the user's bar.
    ApplyStartPreset {
        style: StartStyle,
    },
    SetTaskbarPosition {
        position: BarPosition,
    },
    SetTaskbarAlignment {
        alignment: BarAlignment,
    },
    SetTaskbarAutoHide {
        auto_hide: bool,
    },
    SetSearchMode {
        mode: SearchMode,
    },
    SetDockEnabled {
        enabled: bool,
    },
    SetDockPosition {
        position: BarPosition,
    },
    PinApp {
        app_id: String,
    },
    UnpinApp {
        app_id: String,
    },
    SetTransparency {
        enabled: bool,
    },
    SetAnimations {
        enabled: bool,
    },
    ResetAll,
}

impl PersonalizationAction {
    pub fn required_permission(&self) -> AgentPermission {
        use PersonalizationAction::*;
        match self {
            GetSettings => AgentPermission::ReadPersonalization,
            SetTheme { .. }
            | SetAccent { .. }
            | SetWallpaper { .. }
            | SetTransparency { .. }
            | SetAnimations { .. } => AgentPermission::ModifyAppearance,
            SetStartStyle { .. }
            | ApplyStartPreset { .. }
            | SetTaskbarPosition { .. }
            | SetTaskbarAlignment { .. }
            | SetTaskbarAutoHide { .. }
            | SetSearchMode { .. }
            | SetDockEnabled { .. }
            | SetDockPosition { .. }
            | PinApp { .. }
            | UnpinApp { .. } => AgentPermission::ModifyShellLayout,
            ResetAll => AgentPermission::ResetPersonalization,
        }
    }
    pub fn requires_confirmation(&self) -> bool {
        // Reset discards the whole page; an image wallpaper points
        // the desktop at a user file, so the user confirms the path.
        matches!(
            self,
            PersonalizationAction::ResetAll
                | PersonalizationAction::SetWallpaper {
                    wallpaper: Wallpaper::Image { .. } | Wallpaper::Slideshow { .. }
                }
        )
    }
    pub fn describe(&self) -> String {
        use PersonalizationAction::*;
        match self {
            GetSettings => "Read personalization settings".to_string(),
            SetTheme { theme } => format!("Set theme to {}", theme.label()),
            SetAccent { accent } => format!("Set accent to {}", accent.label()),
            SetWallpaper { wallpaper } => format!("Set wallpaper to {}", wallpaper.label()),
            SetStartStyle { style } => format!("Set Start style to {}", style.label()),
            ApplyStartPreset { style } => {
                format!("Apply the {} taskbar preset", style.label())
            }
            SetTaskbarPosition { position } => {
                format!(
                    "Move the taskbar to the {}",
                    position.label().to_ascii_lowercase()
                )
            }
            SetTaskbarAlignment { alignment } => {
                format!(
                    "Align taskbar buttons {}",
                    alignment.label().to_ascii_lowercase()
                )
            }
            SetTaskbarAutoHide { auto_hide } => {
                format!(
                    "Turn taskbar auto-hide {}",
                    if *auto_hide { "on" } else { "off" }
                )
            }
            SetSearchMode { mode } => format!("Set taskbar search to {}", mode.label()),
            SetDockEnabled { enabled } => {
                format!("Turn the dock {}", if *enabled { "on" } else { "off" })
            }
            SetDockPosition { position } => {
                format!(
                    "Move the dock to the {}",
                    position.label().to_ascii_lowercase()
                )
            }
            PinApp { app_id } => format!("Pin {app_id}"),
            UnpinApp { app_id } => format!("Unpin {app_id}"),
            SetTransparency { enabled } => {
                format!(
                    "Turn transparency effects {}",
                    if *enabled { "on" } else { "off" }
                )
            }
            SetAnimations { enabled } => {
                format!("Turn animations {}", if *enabled { "on" } else { "off" })
            }
            ResetAll => "Reset all personalization settings to defaults".to_string(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PersonalizationError {
    PermissionDenied(AgentPermission),
    Invalid(Vec<ConfigError>),
}

impl fmt::Display for PersonalizationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PersonalizationError::PermissionDenied(p) => {
                write!(f, "missing permission: {}", p.label())
            }
            PersonalizationError::Invalid(errors) => {
                let joined: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
                write!(f, "invalid personalization settings: {}", joined.join("; "))
            }
        }
    }
}

impl std::error::Error for PersonalizationError {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuditOutcome {
    Read,
    /// Model updated; the shell still has to redraw/apply it.
    ModelOnly,
    AppliedByBackend,
    Rejected,
}

/// One audit-log entry; caller supplies timestamp and actor.
/// Denied attempts are the caller's to log with
/// `AuditOutcome::Rejected` (audit cannot be disabled).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AuditEntry {
    pub timestamp_unix: u64,
    pub actor: String,
    pub action: String,
    pub permission: AgentPermission,
    pub outcome: AuditOutcome,
    pub detail: Option<String>,
}

impl AuditEntry {
    pub fn to_log_line(&self) -> String {
        format!(
            "{} actor={} page={} permission={:?} outcome={:?} action={:?}{}",
            self.timestamp_unix,
            self.actor,
            PAGE_ID,
            self.permission,
            self.outcome,
            self.action,
            match &self.detail {
                Some(d) => format!(" detail={d:?}"),
                None => String::new(),
            }
        )
    }
}

/// Apply one agent action: check permission (deny by default),
/// mutate a copy, validate, and only then commit.
pub fn apply_action(
    settings: &mut PersonalizationSettings,
    action: &PersonalizationAction,
    granted: &[AgentPermission],
    actor: &str,
    timestamp_unix: u64,
) -> Result<AuditEntry, PersonalizationError> {
    let permission = action.required_permission();
    if !granted.contains(&permission) {
        return Err(PersonalizationError::PermissionDenied(permission));
    }
    let mut next = settings.clone();
    use PersonalizationAction::*;
    match action {
        GetSettings => {}
        SetTheme { theme } => next.theme = *theme,
        SetAccent { accent } => next.accent = *accent,
        SetWallpaper { wallpaper } => next.wallpaper = wallpaper.clone(),
        SetStartStyle { style } => next.start_style = *style,
        ApplyStartPreset { style } => {
            next.start_style = *style;
            next.taskbar = style.taskbar_preset();
        }
        SetTaskbarPosition { position } => next.taskbar.position = *position,
        SetTaskbarAlignment { alignment } => next.taskbar.alignment = *alignment,
        SetTaskbarAutoHide { auto_hide } => next.taskbar.auto_hide = *auto_hide,
        SetSearchMode { mode } => next.taskbar.search_mode = *mode,
        SetDockEnabled { enabled } => next.dock.enabled = *enabled,
        SetDockPosition { position } => next.dock.position = *position,
        PinApp { app_id } => {
            if !next.pin_app(app_id) {
                return Err(PersonalizationError::Invalid(vec![ConfigError::new(
                    "pinned_apps",
                    format!("cannot pin {app_id:?} (invalid, already pinned, or list full)"),
                )]));
            }
        }
        UnpinApp { app_id } => {
            next.unpin_app(app_id);
        }
        SetTransparency { enabled } => next.effects.transparency = *enabled,
        SetAnimations { enabled } => next.effects.animations = *enabled,
        ResetAll => next = PersonalizationSettings::default(),
    }
    let errors = next.validate();
    if !errors.is_empty() {
        return Err(PersonalizationError::Invalid(errors));
    }
    let read_only = matches!(action, GetSettings);
    *settings = next;
    Ok(AuditEntry {
        timestamp_unix,
        actor: actor.to_string(),
        action: action.describe(),
        permission,
        outcome: if read_only {
            AuditOutcome::Read
        } else {
            AuditOutcome::ModelOnly
        },
        detail: Some(if read_only {
            settings.summary()
        } else {
            "model updated; shell must redraw/apply and confirm".to_string()
        }),
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_mirror_existing_shell() {
        let s = PersonalizationSettings::default();
        assert_eq!(s.theme, Theme::Glass);
        assert_eq!(s.accent, Accent::Orange);
        assert_eq!(s.wallpaper, Wallpaper::Builtin(BuiltinWallpaper::DeepSea));
        assert_eq!(s.start_style, StartStyle::Crabby);
        assert!(s.validate().is_empty());
    }

    #[test]
    fn row_meta_ids_are_unique_prefixed_and_keyworded() {
        let mut ids = BTreeSet::new();
        for row in ROW_META {
            assert!(row.id.starts_with("personalization."), "{}", row.id);
            assert!(ids.insert(row.id), "duplicate {}", row.id);
            assert!(
                KEYWORDS
                    .iter()
                    .any(|(id, words)| *id == row.id && !words.is_empty()),
                "no keywords for {}",
                row.id
            );
        }
    }

    #[test]
    fn theme_resolution_including_system() {
        assert_eq!(Theme::Light.resolve(Some(true)), EffectiveTheme::Light);
        assert_eq!(Theme::System.resolve(Some(true)), EffectiveTheme::Dark);
        assert_eq!(Theme::System.resolve(Some(false)), EffectiveTheme::Light);
        assert_eq!(Theme::System.resolve(None), EffectiveTheme::Glass);
        assert!(EffectiveTheme::Glass.is_dark());
        assert!(!EffectiveTheme::Light.is_dark());
        for theme in Theme::ALL {
            assert_eq!(Theme::from_name(theme.name()), Some(theme));
        }
        assert_eq!(Theme::from_name("neon"), None);
    }

    #[test]
    fn accent_presets_mirror_shell_colours() {
        // Values copied from accent_color() in main.rs.
        assert_eq!(Accent::Orange.color(), Rgb::new(0xf0, 0x64, 0x23));
        assert_eq!(Accent::Blue.color(), Rgb::new(0x2f, 0x7d, 0xf6));
        assert_eq!(Accent::Green.color(), Rgb::new(0x1f, 0xa8, 0x6b));
        assert_eq!(Accent::Purple.color(), Rgb::new(0x8b, 0x5c, 0xf6));
        assert_eq!(Accent::from_name("blue"), Some(Accent::Blue));
        assert_eq!(
            Accent::from_name("#12ab34"),
            Some(Accent::Custom(Rgb::new(0x12, 0xab, 0x34)))
        );
        assert_eq!(Accent::Custom(Rgb::new(0x12, 0xab, 0x34)).name(), "#12ab34");
        assert_eq!(Accent::from_name("chartreuse"), None);
    }

    #[test]
    fn rgb_hex_and_contrast() {
        assert_eq!(Rgb::parse_hex("#f06423"), Some(Rgb::new(0xf0, 0x64, 0x23)));
        assert_eq!(Rgb::parse_hex("F06423"), Some(Rgb::new(0xf0, 0x64, 0x23)));
        assert_eq!(Rgb::parse_hex("#f06"), Some(Rgb::new(0xff, 0x00, 0x66)));
        assert_eq!(Rgb::parse_hex("#12345"), None);
        assert_eq!(Rgb::parse_hex("#gggggg"), None);
        assert_eq!(Rgb::new(0xf0, 0x64, 0x23).to_hex(), "#f06423");
        assert!((Rgb::BLACK.contrast_ratio(Rgb::WHITE) - 21.0).abs() < 0.01);
        assert_eq!(Rgb::WHITE.readable_foreground(), Rgb::BLACK);
        assert_eq!(Rgb::BLACK.readable_foreground(), Rgb::WHITE);
        for accent in Accent::PRESETS {
            let color = accent.color();
            assert!(color.contrast_ratio(color.readable_foreground()) >= 3.0);
        }
        assert_eq!(Rgb::BLACK.blend(Rgb::WHITE, 0.5), Rgb::new(128, 128, 128));
        assert_eq!(Rgb::BLACK.blend(Rgb::WHITE, 2.0), Rgb::WHITE);
    }

    #[test]
    fn builtin_wallpaper_gradients_mirror_shell() {
        // Values copied from wallpaper_colors() in main.rs.
        assert_eq!(
            BuiltinWallpaper::DeepSea.gradient(),
            (Rgb::new(0x1e, 0x3a, 0x5f), Rgb::new(0x12, 0x22, 0x38))
        );
        assert_eq!(
            BuiltinWallpaper::Sunset.gradient(),
            (Rgb::new(0x5b, 0x2a, 0x4a), Rgb::new(0x2a, 0x14, 0x2e))
        );
        for w in BuiltinWallpaper::ALL {
            assert_eq!(BuiltinWallpaper::from_name(w.name()), Some(w));
        }
    }

    #[test]
    fn wallpaper_image_validation_and_fallback() {
        assert!(is_plausible_image_path("/home/user/Pictures/mountains.JPG"));
        assert!(is_plausible_image_path("wallpaper.png"));
        assert!(!is_plausible_image_path("/home/user/notes.txt"));
        assert!(!is_plausible_image_path("/home/user.v2/wallpaper"));
        assert!(!is_plausible_image_path(""));
        let image = Wallpaper::Image {
            path: "/tmp/x.png".into(),
            fit: WallpaperFit::Fill,
        };
        assert_eq!(
            image.fallback_gradient(),
            BuiltinWallpaper::DeepSea.gradient()
        );
        assert_eq!(image.label(), "Picture: x.png");
        assert_eq!(image.fit(), Some(WallpaperFit::Fill));
    }

    #[test]
    fn start_styles_and_presets() {
        for style in StartStyle::ALL {
            assert_eq!(StartStyle::from_name(style.name()), Some(style));
            assert!(!style.description().is_empty());
        }
        let windows = StartStyle::Windows.taskbar_preset();
        assert_eq!(windows.alignment, BarAlignment::Center);
        assert_eq!(windows.search_mode, SearchMode::Box);
        let linux = StartStyle::Linux.taskbar_preset();
        assert_eq!(linux.alignment, BarAlignment::Start);
        assert!(!linux.show_widgets);
        assert_eq!(suggested_start_style("GNOME"), StartStyle::Linux);
        assert_eq!(suggested_start_style("KDE"), StartStyle::Linux);
        assert_eq!(suggested_start_style("Windows"), StartStyle::Windows);
        assert_eq!(suggested_start_style(""), StartStyle::Crabby);
    }

    #[test]
    fn pinned_apps_pin_unpin_move() {
        let mut s = PersonalizationSettings::default();
        assert!(s.pin_app("crabbyfiles"));
        assert!(s.pin_app("org.example.Player"));
        assert!(!s.pin_app("crabbyfiles"), "duplicate");
        assert!(!s.pin_app("bad id"));
        assert!(s.move_pinned("org.example.Player", -1));
        assert_eq!(s.pinned_apps[0], "org.example.Player");
        assert!(!s.move_pinned("org.example.Player", -1), "already first");
        assert!(s.unpin_app("crabbyfiles"));
        assert!(!s.unpin_app("crabbyfiles"));
    }

    #[test]
    fn validate_collects_all_problems() {
        let mut s = PersonalizationSettings::default();
        s.wallpaper = Wallpaper::Image {
            path: "notes.txt".into(),
            fit: WallpaperFit::Fill,
        };
        s.dock.icon_size_px = 200;
        s.font.scale_pct = 500;
        s.effects.glass_intensity_pct = 101;
        s.pinned_apps = vec!["a".into(), "a".into(), "bad id".into()];
        let errors = s.validate();
        assert_eq!(errors.len(), 6, "{errors:?}");
    }

    #[test]
    fn normalized_repairs() {
        let mut s = PersonalizationSettings::default();
        s.wallpaper = Wallpaper::Slideshow {
            folder: String::new(),
            interval_minutes: 0,
            shuffle: false,
            fit: WallpaperFit::Fill,
        };
        s.pinned_apps = vec!["a".into(), "a".into(), "bad id".into(), "b".into()];
        s.dock.icon_size_px = 4;
        let s = s.normalized();
        assert_eq!(s.wallpaper, Wallpaper::default());
        assert_eq!(s.pinned_apps, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(s.dock.icon_size_px, DockSettings::MIN_ICON_PX);
        assert!(s.validate().is_empty());
    }

    #[test]
    fn config_round_trips_all_wallpaper_kinds() {
        for wallpaper in [
            Wallpaper::Builtin(BuiltinWallpaper::Sunset),
            Wallpaper::SolidColor(Rgb::new(0x10, 0x20, 0x30)),
            Wallpaper::Image {
                path: "/home/u/pic.png".into(),
                fit: WallpaperFit::Span,
            },
            Wallpaper::Slideshow {
                folder: "/home/u/pics".into(),
                interval_minutes: 15,
                shuffle: true,
                fit: WallpaperFit::Fit,
            },
        ] {
            let mut s = PersonalizationSettings::default();
            s.theme = Theme::System;
            s.accent = Accent::Custom(Rgb::new(0x12, 0x34, 0x56));
            s.wallpaper = wallpaper;
            s.start_style = StartStyle::Windows;
            s.taskbar.position = BarPosition::Top;
            s.dock.enabled = true;
            s.pinned_apps = vec!["crabbyfiles".into(), "terminal".into()];
            s.lock_screen.wallpaper = Some(Wallpaper::Builtin(BuiltinWallpaper::Mono));
            let text = s.to_config_text();
            let parsed = PersonalizationSettings::from_config_text(&text).expect("round trip");
            assert_eq!(parsed, s);
            assert_eq!(parsed.to_config_text(), text);
        }
    }

    #[test]
    fn config_missing_keys_use_defaults() {
        let s = PersonalizationSettings::from_config_text("theme=dark\n").unwrap();
        assert_eq!(s.theme, Theme::Dark);
        assert_eq!(s.accent, Accent::Orange);
    }

    #[test]
    fn config_strictness_reports_unknown_duplicate_and_bad() {
        let errors = PersonalizationSettings::from_config_text(
            "theme=dark\ntheme=light\nbogus=1\naccent=chartreuse\ntaskbar.auto_hide=maybe\n",
        )
        .unwrap_err();
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(PersonalizationSettings::from_config_text("version=9\n").is_err());
        assert!(PersonalizationSettings::from_config_text("wallpaper.kind=hologram\n").is_err());
        assert!(
            PersonalizationSettings::from_config_text("lock_screen.wallpaper_source=custom\n")
                .is_err()
        );
    }

    #[test]
    fn capabilities_are_honest() {
        let linux = backend_capabilities(Platform::Linux);
        assert_eq!(linux.accent, Support::Supported);
        assert_eq!(linux.builtin_wallpaper, Support::Supported);
        assert!(matches!(linux.start_style, Support::Stored(_)));
        assert!(matches!(linux.image_wallpaper, Support::Stored(_)));
        let windows = backend_capabilities(Platform::Windows);
        assert!(matches!(
            windows.system_theme_signal,
            Support::NotImplemented(_)
        ));
    }

    #[test]
    fn agent_actions_are_deny_by_default() {
        let mut s = PersonalizationSettings::default();
        let action = PersonalizationAction::SetTheme { theme: Theme::Dark };
        let err = apply_action(&mut s, &action, &[], "agent", 1).unwrap_err();
        assert_eq!(
            err,
            PersonalizationError::PermissionDenied(AgentPermission::ModifyAppearance)
        );
        assert_eq!(s.theme, Theme::Glass, "denied action must not mutate");
        // Layout grant does not imply appearance grant.
        assert!(apply_action(
            &mut s,
            &action,
            &[AgentPermission::ModifyShellLayout],
            "agent",
            1
        )
        .is_err());
    }

    #[test]
    fn agent_action_applies_and_audits() {
        let mut s = PersonalizationSettings::default();
        let entry = apply_action(
            &mut s,
            &PersonalizationAction::SetStartStyle {
                style: StartStyle::Windows,
            },
            &[AgentPermission::ModifyShellLayout],
            "agent-1",
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(s.start_style, StartStyle::Windows);
        // Style alone must not rearrange the taskbar.
        assert_eq!(s.taskbar.search_mode, SearchMode::Icon);
        assert_eq!(entry.outcome, AuditOutcome::ModelOnly);
        assert!(entry.to_log_line().contains("page=personalization"));
        apply_action(
            &mut s,
            &PersonalizationAction::ApplyStartPreset {
                style: StartStyle::Windows,
            },
            &[AgentPermission::ModifyShellLayout],
            "agent-1",
            2,
        )
        .unwrap();
        assert_eq!(s.taskbar.search_mode, SearchMode::Box);
    }

    #[test]
    fn agent_invalid_wallpaper_and_duplicate_pin_rejected() {
        let mut s = PersonalizationSettings::default();
        s.pin_app("crabbyfiles");
        let err = apply_action(
            &mut s,
            &PersonalizationAction::SetWallpaper {
                wallpaper: Wallpaper::Image {
                    path: "x.txt".into(),
                    fit: WallpaperFit::Fill,
                },
            },
            &[AgentPermission::ModifyAppearance],
            "agent",
            3,
        )
        .unwrap_err();
        assert!(matches!(err, PersonalizationError::Invalid(_)));
        assert_eq!(s.wallpaper, Wallpaper::default());
        assert!(apply_action(
            &mut s,
            &PersonalizationAction::PinApp {
                app_id: "crabbyfiles".into()
            },
            &[AgentPermission::ModifyShellLayout],
            "agent",
            4,
        )
        .is_err());
        assert!(PersonalizationAction::ResetAll.requires_confirmation());
        assert!(PersonalizationAction::SetWallpaper {
            wallpaper: Wallpaper::Image {
                path: "/tmp/x.png".into(),
                fit: WallpaperFit::Fill
            }
        }
        .requires_confirmation());
        assert!(!PersonalizationAction::SetTheme {
            theme: Theme::Light
        }
        .requires_confirmation());
    }

    #[test]
    fn dock_magnification_math() {
        let dock = DockSettings::default();
        assert_eq!(dock.magnified_icon_px(), 72);
        let flat = DockSettings {
            magnification: false,
            ..dock
        };
        assert_eq!(flat.magnified_icon_px(), 48);
        assert_eq!(BarSize::Medium.thickness_px(), 48);
        assert!(BarPosition::Left.is_vertical());
        assert!(!BarPosition::Bottom.is_vertical());
    }
}

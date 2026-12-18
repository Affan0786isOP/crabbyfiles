//! UI density / scale / text-size model, shared by Explorer, the
//! shell, Settings and every suite app (via `crabby-suite-ui`).
//!
//! Grounded in established OS practice (see
//! `docs/UI_DENSITY_RESEARCH.md` for the full table + sources):
//! Windows 11/WinUI (32px controls, 12px button side padding,
//! 4px spacing grid, Body 14/Caption 12, Compact view toggle,
//! display scale presets 100-200%, text-size slider 100-225%),
//! macOS (28px default control target, Body 13, sidebar icon
//! Small/Medium/Large, preferred-reading-size slider, display
//! resolution ladder), GNOME/libadwaita (34px buttons/entries,
//! ~50-54px settings rows, 36px sidebar rows, 6/12/18px spacing
//! increments, Large Text = 1.25x), KDE Plasma/Kirigami
//! (gridUnit 18, spacing 4/6/8, icons 16/22/32/48, buttons
//! >=72x32, global scale in 5% steps) and Ubuntu (fractional
//! scaling 100/125/150/175/200%, Large Text 1.2x).
//!
//! Three independent, composable knobs, like the OSes above:
//! * [`Density`] — padding/row/control geometry preset.
//! * UI scale — everything (geometry + text), 75-200% in 5%
//!   steps (KDE-style step; Ubuntu/Windows preset range, plus a
//!   75% floor for dense hi-res panels; capped at 200% so fixed
//!   layouts stay usable — Windows custom scaling goes higher
//!   but is explicitly not recommended there either).
//! * Text scale — text only, 80-225% in 5% steps (Windows
//!   accessibility slider range, extended below 100% like
//!   GNOME's `text-scaling-factor`).
//!
//! Row/control heights grow with the *effective* font size, so
//! large text never clips inside a density row (the GNOME HIG
//! large-text test, applied as a unit test below).

/// UI scale slider range/step (percent).
pub const UI_SCALE_MIN: u16 = 75;
pub const UI_SCALE_MAX: u16 = 200;
pub const UI_SCALE_STEP: u16 = 5;
/// Text scale slider range/step (percent).
pub const TEXT_SCALE_MIN: u16 = 80;
pub const TEXT_SCALE_MAX: u16 = 225;
pub const TEXT_SCALE_STEP: u16 = 5;
/// Base body font size at 100%/100% (WinUI Body; macOS 13 and
/// GNOME ~14.7 bracket it).
pub const BASE_FONT_SIZE: f32 = 14.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

impl Density {
    pub const ALL: [Density; 3] = [Density::Compact, Density::Comfortable, Density::Spacious];
    pub fn id(self) -> &'static str {
        match self {
            Density::Compact => "compact",
            Density::Comfortable => "comfortable",
            Density::Spacious => "spacious",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Density::Compact => "Compact",
            Density::Comfortable => "Comfortable",
            Density::Spacious => "Spacious",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "compact" | "small" => Some(Density::Compact),
            "comfortable" | "default" | "medium" | "normal" => Some(Density::Comfortable),
            "spacious" | "large" | "comfortable-large" => Some(Density::Spacious),
            _ => None,
        }
    }
    /// Unscaled (100% UI, 100% text) geometry for this density.
    pub fn base(self) -> DensityMetrics {
        match self {
            // Windows Compact view / KDE minimums: 32px controls,
            // 12px button side padding (WinUI), 32px list rows.
            Density::Compact => DensityMetrics {
                button_pad_x: 12.0,
                button_pad_y: 6.0,
                control_height: 32.0,
                row_height: 32.0,
                settings_row_height: 50.0,
                sidebar_row_height: 32.0,
                grid_cell_height: 92.0,
                spacing_xs: 3.0,
                spacing_sm: 6.0,
                spacing_md: 9.0,
                spacing_lg: 12.0,
                icon_size: 16.0,
                icon_size_large: 32.0,
                sidebar_icon_size: 18.0,
            },
            // Default, deliberately roomier than the old Crabby
            // defaults (suite buttons clipped labels at 5px side
            // padding; Explorer rows were 36px): 16px button side
            // padding (GNOME boxed-list inset / WinUI surface
            // inset), 36px controls (between GNOME 34 and a
            // touch-friendlier 40), 38px list rows, 56px settings
            // rows (GNOME ~54, Win11 Settings cards ~64 with
            // subtitle), 20px icons (GNOME symbolic / KDE
            // smallMedium 22 bracket).
            Density::Comfortable => DensityMetrics {
                button_pad_x: 16.0,
                button_pad_y: 8.0,
                control_height: 36.0,
                row_height: 40.0,
                settings_row_height: 64.0,
                sidebar_row_height: 38.0,
                grid_cell_height: 108.0,
                spacing_xs: 4.0,
                spacing_sm: 8.0,
                spacing_md: 12.0,
                spacing_lg: 16.0,
                icon_size: 20.0,
                icon_size_large: 40.0,
                sidebar_icon_size: 22.0,
            },
            // Touch / large-target: 20px side padding, 42px
            // controls (approaching the 44px touch target macOS/
            // iOS and Material use), 46px rows.
            Density::Spacious => DensityMetrics {
                button_pad_x: 20.0,
                button_pad_y: 10.0,
                control_height: 42.0,
                row_height: 46.0,
                settings_row_height: 72.0,
                sidebar_row_height: 44.0,
                grid_cell_height: 124.0,
                spacing_xs: 5.0,
                spacing_sm: 10.0,
                spacing_md: 15.0,
                spacing_lg: 20.0,
                icon_size: 24.0,
                icon_size_large: 48.0,
                sidebar_icon_size: 26.0,
            },
        }
    }
}

/// Geometry tokens for one density at one scale combination.
/// All values are logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DensityMetrics {
    pub button_pad_x: f32,
    pub button_pad_y: f32,
    pub control_height: f32,
    pub row_height: f32,
    pub settings_row_height: f32,
    pub sidebar_row_height: f32,
    pub grid_cell_height: f32,
    pub spacing_xs: f32,
    pub spacing_sm: f32,
    pub spacing_md: f32,
    pub spacing_lg: f32,
    pub icon_size: f32,
    pub icon_size_large: f32,
    pub sidebar_icon_size: f32,
}

/// The persisted, user-facing setting: density preset + the two
/// sliders. `Copy`, validated on construction from config/env.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiScaleSettings {
    pub density: Density,
    pub ui_scale_pct: u16,
    pub text_scale_pct: u16,
}

impl Default for UiScaleSettings {
    fn default() -> Self {
        Self {
            density: Density::Comfortable,
            ui_scale_pct: 100,
            text_scale_pct: 100,
        }
    }
}

/// Snap `pct` to the slider grid: clamp to `[min, max]`, round to
/// the nearest `step`. Corrupt/hand-edited values can never put
/// the UI in a broken state.
pub fn snap_pct(pct: i64, min: u16, max: u16, step: u16) -> u16 {
    let step = step.max(1) as i64;
    let clamped = pct.clamp(min as i64, max as i64);
    let snapped = ((clamped + step / 2) / step) * step;
    snapped.clamp(min as i64, max as i64) as u16
}

impl UiScaleSettings {
    pub fn new(density: Density, ui_scale_pct: i64, text_scale_pct: i64) -> Self {
        Self {
            density,
            ui_scale_pct: snap_pct(ui_scale_pct, UI_SCALE_MIN, UI_SCALE_MAX, UI_SCALE_STEP),
            text_scale_pct: snap_pct(
                text_scale_pct,
                TEXT_SCALE_MIN,
                TEXT_SCALE_MAX,
                TEXT_SCALE_STEP,
            ),
        }
    }
    pub fn with_ui_scale_pct(self, pct: i64) -> Self {
        Self::new(self.density, pct, self.text_scale_pct as i64)
    }
    pub fn with_text_scale_pct(self, pct: i64) -> Self {
        Self::new(self.density, self.ui_scale_pct as i64, pct)
    }
    /// Re-validate after possible public-field corruption
    /// (hand-edited config assigned directly, etc.).
    pub fn normalized(self) -> Self {
        Self::new(
            self.density,
            i64::from(self.ui_scale_pct),
            i64::from(self.text_scale_pct),
        )
    }
    /// Slider position 0.0..=1.0 for the UI-scale knob (for drawing).
    pub fn ui_scale_frac(self) -> f32 {
        let pct = self.normalized().ui_scale_pct;
        (pct - UI_SCALE_MIN) as f32 / (UI_SCALE_MAX - UI_SCALE_MIN) as f32
    }
    pub fn text_scale_frac(self) -> f32 {
        let pct = self.normalized().text_scale_pct;
        (pct - TEXT_SCALE_MIN) as f32 / (TEXT_SCALE_MAX - TEXT_SCALE_MIN) as f32
    }
    /// Inverse of the frac helpers: a click/drag at `frac` along
    /// the slider track.
    pub fn ui_scale_from_frac(self, frac: f32) -> Self {
        let frac = if frac.is_finite() { frac } else { 0.0 };
        let pct = UI_SCALE_MIN as f32 + frac.clamp(0.0, 1.0) * (UI_SCALE_MAX - UI_SCALE_MIN) as f32;
        self.with_ui_scale_pct(pct.round() as i64)
    }
    pub fn text_scale_from_frac(self, frac: f32) -> Self {
        let frac = if frac.is_finite() { frac } else { 0.0 };
        let pct =
            TEXT_SCALE_MIN as f32 + frac.clamp(0.0, 1.0) * (TEXT_SCALE_MAX - TEXT_SCALE_MIN) as f32;
        self.with_text_scale_pct(pct.round() as i64)
    }

    pub fn ui_scale(self) -> f32 {
        self.normalized().ui_scale_pct as f32 / 100.0
    }
    pub fn text_scale(self) -> f32 {
        self.normalized().text_scale_pct as f32 / 100.0
    }
    /// Effective body font size for a given unscaled base size:
    /// text grows with both sliders (display scale enlarges
    /// everything; the text slider enlarges text further).
    pub fn font_size(self, base: f32) -> f32 {
        let base = if base.is_finite() {
            base.clamp(6.0, 96.0)
        } else {
            BASE_FONT_SIZE
        };
        base * self.ui_scale() * self.text_scale()
    }
    pub fn body_font_size(self) -> f32 {
        self.font_size(BASE_FONT_SIZE)
    }
    /// Scale a geometry length by the UI slider only.
    pub fn scale(self, v: f32) -> f32 {
        if v.is_finite() {
            v * self.ui_scale()
        } else {
            0.0
        }
    }

    /// Full geometry: density base scaled by UI scale, with row /
    /// control heights additionally floored by the effective font
    /// size so large text grows its container instead of clipping
    /// (1.9x font for a single-line row with breathing room,
    /// 3.2x for a two-line settings row).
    pub fn metrics(self) -> DensityMetrics {
        let b = self.density.base();
        let s = self.ui_scale();
        let font = self.body_font_size();
        DensityMetrics {
            button_pad_x: b.button_pad_x * s,
            button_pad_y: b.button_pad_y * s,
            control_height: (b.control_height * s).max(font * 1.9),
            row_height: (b.row_height * s).max(font * 1.9),
            settings_row_height: (b.settings_row_height * s).max(font * 3.2),
            sidebar_row_height: (b.sidebar_row_height * s).max(font * 1.9),
            grid_cell_height: (b.grid_cell_height * s).max(font * 4.5),
            spacing_xs: b.spacing_xs * s,
            spacing_sm: b.spacing_sm * s,
            spacing_md: b.spacing_md * s,
            spacing_lg: b.spacing_lg * s,
            icon_size: b.icon_size * s,
            icon_size_large: b.icon_size_large * s,
            sidebar_icon_size: b.sidebar_icon_size * s,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_comfortable_100_100() {
        let s = UiScaleSettings::default();
        assert_eq!(s.density, Density::Comfortable);
        assert_eq!((s.ui_scale_pct, s.text_scale_pct), (100, 100));
        let m = s.metrics();
        // Increased default button padding vs the old suite-ui
        // 5px clip / ui-widget 12px: 16px side, 36px control.
        assert_eq!(m.button_pad_x, 16.0);
        assert_eq!(m.control_height, 36.0);
        assert_eq!(m.row_height, 40.0);
        assert_eq!(s.body_font_size(), 14.0);
    }

    #[test]
    fn density_ordering_is_monotonic() {
        let (c, m, l) = (
            Density::Compact.base(),
            Density::Comfortable.base(),
            Density::Spacious.base(),
        );
        for (a, b, d) in [
            (c.button_pad_x, m.button_pad_x, l.button_pad_x),
            (c.control_height, m.control_height, l.control_height),
            (c.row_height, m.row_height, l.row_height),
            (
                c.settings_row_height,
                m.settings_row_height,
                l.settings_row_height,
            ),
            (c.icon_size, m.icon_size, l.icon_size),
            (c.spacing_md, m.spacing_md, l.spacing_md),
        ] {
            assert!(a < b && b < d, "{a} < {b} < {d}");
        }
        assert_eq!(Density::from_id("compact"), Some(Density::Compact));
        assert_eq!(Density::from_id("SPACIOUS"), Some(Density::Spacious));
        assert_eq!(Density::from_id("huge"), None);
    }

    #[test]
    fn sliders_snap_and_clamp_to_researched_ranges() {
        // UI: 75-200 step 5; text: 80-225 step 5 (Windows range).
        assert_eq!(
            UiScaleSettings::new(Density::Compact, 10, 10).ui_scale_pct,
            75
        );
        assert_eq!(
            UiScaleSettings::new(Density::Compact, 999, 999).ui_scale_pct,
            200
        );
        assert_eq!(
            UiScaleSettings::new(Density::Compact, 999, 999).text_scale_pct,
            225
        );
        assert_eq!(
            UiScaleSettings::new(Density::Compact, 137, 112).ui_scale_pct,
            135
        );
        assert_eq!(
            UiScaleSettings::new(Density::Compact, 137, 112).text_scale_pct,
            110
        );
        let s = UiScaleSettings::default();
        assert_eq!(s.ui_scale_from_frac(0.0).ui_scale_pct, UI_SCALE_MIN);
        assert_eq!(s.ui_scale_from_frac(1.0).ui_scale_pct, UI_SCALE_MAX);
        assert_eq!(s.text_scale_from_frac(1.0).text_scale_pct, TEXT_SCALE_MAX);
        assert_eq!(s.ui_scale_from_frac(-3.0).ui_scale_pct, UI_SCALE_MIN);
        // Frac round-trips through the snap grid.
        for pct in [75i64, 100, 125, 150, 175, 200] {
            let s = UiScaleSettings::default().with_ui_scale_pct(pct);
            assert_eq!(
                s.ui_scale_from_frac(s.ui_scale_frac()).ui_scale_pct as i64,
                pct
            );
        }
    }

    #[test]
    fn scales_compose_and_rows_grow_with_text() {
        let s = UiScaleSettings::new(Density::Comfortable, 150, 100);
        assert_eq!(s.body_font_size(), 21.0);
        assert_eq!(s.metrics().button_pad_x, 24.0);
        assert_eq!(s.metrics().row_height, 60.0);
        // Text-only growth: padding unchanged, font + rows grow.
        let t = UiScaleSettings::new(Density::Comfortable, 100, 225);
        assert_eq!(t.metrics().button_pad_x, 16.0);
        assert!((t.body_font_size() - 31.5).abs() < 0.01);
        assert!(t.metrics().row_height >= t.body_font_size() * 1.9);
        assert!(t.metrics().settings_row_height >= t.body_font_size() * 3.2);
        // Every density x slider extreme keeps text inside rows.
        for d in Density::ALL {
            for ui in [75, 100, 200] {
                for tx in [80, 100, 225] {
                    let s = UiScaleSettings::new(d, ui, tx);
                    let (m, f) = (s.metrics(), s.body_font_size());
                    assert!(m.row_height >= f * 1.9, "{d:?} {ui} {tx}");
                    assert!(m.control_height >= f * 1.9, "{d:?} {ui} {tx}");
                    assert!(m.button_pad_x >= 9.0, "{d:?} {ui} {tx}");
                }
            }
        }
    }
    #[test]
    fn corrupted_public_fields_never_underflow_or_explode() {
        // Direct field assignment bypasses `new` validation.
        let s = UiScaleSettings {
            density: Density::Compact,
            ui_scale_pct: 0,
            text_scale_pct: u16::MAX,
        };
        assert_eq!(s.normalized().ui_scale_pct, UI_SCALE_MIN);
        assert_eq!(s.normalized().text_scale_pct, TEXT_SCALE_MAX);
        assert_eq!(s.ui_scale_frac(), 0.0);
        assert_eq!(s.text_scale_frac(), 1.0);
        assert!(s.metrics().row_height.is_finite());
        assert!(s.font_size(f32::NAN).is_finite());
        assert!(s.font_size(1e30) < 1000.0);
        assert_eq!(s.scale(f32::INFINITY), 0.0);
        assert_eq!(s.ui_scale_from_frac(f32::NAN).ui_scale_pct, UI_SCALE_MIN);
    }
}

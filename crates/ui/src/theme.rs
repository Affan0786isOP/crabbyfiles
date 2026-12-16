//! Design tokens: one polished design system, light and dark.

use crate::density::{Density, UiScaleSettings};
use foundation::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeKind {
    Light,
    Dark,
    /// Frosted glass: translucent surfaces over a deep-sea gradient,
    /// painted with Painter::glass_panel where chrome floats.
    Glass,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub kind: ThemeKind,
    pub background: Color,
    pub surface: Color,
    /// Main content pane fill (brighter than chrome in light mode,
    /// like Explorer's file list against the Mica title/toolbar).
    pub content: Color,
    /// Resting control fill (buttons, fields, segmented tracks).
    pub control: Color,
    pub control_hover: Color,
    pub surface_hover: Color,
    pub surface_selected: Color,
    pub border: Color,
    pub text: Color,
    pub text_muted: Color,
    /// Tertiary text: hints, placeholders, disabled labels.
    pub text_faint: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub danger: Color,
    /// Text drawn on a `danger` fill (confirm-delete buttons).
    pub danger_text: Color,
    pub spacing_xs: f32,
    pub spacing_sm: f32,
    pub spacing_md: f32,
    pub spacing_lg: f32,
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
    pub row_height: f32,
    pub font_size: f32,
    /// Density/scale tokens (see `density`): button padding,
    /// control + settings-row heights, icon size, and the
    /// settings they came from so any surface can re-derive.
    pub button_pad_x: f32,
    pub button_pad_y: f32,
    pub control_height: f32,
    pub settings_row_height: f32,
    pub icon_size: f32,
    pub density: Density,
    pub ui_scale_pct: u16,
    pub text_scale_pct: u16,
}

const fn hex(v: u32) -> Color {
    Color::from_argb_u32(0xff00_0000 | v)
}

impl Theme {
    pub fn light() -> Self {
        Self {
            kind: ThemeKind::Light,
            background: hex(0xf3f3f3),
            surface: hex(0xf9f9f9),
            content: hex(0xffffff),
            control: hex(0xfbfbfb),
            control_hover: hex(0xf0f0f0),
            surface_hover: hex(0xeaeaea),
            surface_selected: hex(0xdbeafe),
            border: hex(0xe2e2e2),
            text: hex(0x1b1b1b),
            text_muted: hex(0x545454),
            text_faint: hex(0x666666),
            accent: hex(0x0067c0),
            accent_text: hex(0xffffff),
            danger: hex(0xb91c1c),
            danger_text: hex(0xffffff),
            ..Self::metrics(ThemeKind::Light)
        }
    }

    pub fn dark() -> Self {
        Self {
            kind: ThemeKind::Dark,
            background: hex(0x202020),
            surface: hex(0x2b2b2b),
            content: hex(0x272727),
            control: hex(0x2d2d2d),
            control_hover: hex(0x383838),
            surface_hover: hex(0x333333),
            surface_selected: hex(0x1e3a5f),
            border: hex(0x3d3d3d),
            text: hex(0xffffff),
            text_muted: hex(0xc8c8c8),
            text_faint: hex(0xa8a8a8),
            accent: hex(0x4cc2ff),
            accent_text: hex(0x003354),
            danger: hex(0xfca5a5),
            danger_text: hex(0x450a0a),
            ..Self::metrics(ThemeKind::Dark)
        }
    }

    pub fn glass() -> Self {
        let mut t = Self::dark();
        t.kind = ThemeKind::Glass;
        t.background = hex(0x122238);
        t.surface = Color::rgb(0x1e, 0x3a, 0x5f).with_alpha(150);
        t.content = Color::rgb(0x16, 0x2c, 0x47).with_alpha(205);
        t.control = Color::WHITE.with_alpha(28);
        t.control_hover = Color::WHITE.with_alpha(46);
        t.surface_hover = Color::WHITE.with_alpha(34);
        t.surface_selected = Color::rgb(0x4c, 0xc2, 0xff).with_alpha(52);
        t.border = Color::WHITE.with_alpha(64);
        // Glass surfaces composite lighter than Dark's (translucent
        // hover/selection over the gradient), so secondary text and
        // danger step one notch brighter than Dark to stay >= 4.5:1
        // on the effective (composited) surfaces; see contrast tests.
        t.text_muted = hex(0xd4d4d4);
        t.text_faint = hex(0xbdbdbd);
        t.accent = hex(0x7dd3fc);
        t.danger = hex(0xfda4af);
        t.radius_sm = 8.0;
        t.radius_md = 12.0;
        t.radius_lg = 16.0;
        t
    }
    /// Opaque surface for modal dialogs/overlays. Glass chrome is
    /// translucent by design, but dialog content must never let the
    /// file list behind it bleed through and hurt readability.
    pub fn dialog_surface(&self) -> Color {
        if self.is_glass() {
            Color::rgb(0x1a, 0x32, 0x52)
        } else {
            self.surface.with_alpha(255)
        }
    }
    pub fn dialog_card(&self) -> Color {
        if self.is_glass() {
            Color::rgb(0x21, 0x3d, 0x63)
        } else {
            self.surface.with_alpha(255)
        }
    }
    pub fn is_glass(&self) -> bool {
        self.kind == ThemeKind::Glass
    }

    fn metrics(kind: ThemeKind) -> Self {
        Self {
            kind,
            background: Color::TRANSPARENT,
            surface: Color::TRANSPARENT,
            content: Color::TRANSPARENT,
            control: Color::TRANSPARENT,
            control_hover: Color::TRANSPARENT,
            surface_hover: Color::TRANSPARENT,
            surface_selected: Color::TRANSPARENT,
            border: Color::TRANSPARENT,
            text: Color::TRANSPARENT,
            text_muted: Color::TRANSPARENT,
            text_faint: Color::TRANSPARENT,
            accent: Color::TRANSPARENT,
            accent_text: Color::TRANSPARENT,
            danger: Color::TRANSPARENT,
            danger_text: Color::TRANSPARENT,
            spacing_xs: 4.0,
            spacing_sm: 8.0,
            spacing_md: 12.0,
            spacing_lg: 16.0,
            radius_sm: 4.0,
            radius_md: 6.0,
            radius_lg: 8.0,
            row_height: 40.0,
            font_size: 14.0,
            button_pad_x: 16.0,
            button_pad_y: 8.0,
            control_height: 36.0,
            settings_row_height: 64.0,
            icon_size: 20.0,
            density: Density::Comfortable,
            ui_scale_pct: 100,
            text_scale_pct: 100,
        }
    }

    pub fn is_dark(&self) -> bool {
        matches!(self.kind, ThemeKind::Dark | ThemeKind::Glass)
    }

    /// Recolor the accent family: accent itself, the selected-surface
    /// tint (accent blended over the surface so selection follows the
    /// chosen color in both light and dark), and accent text picked
    /// for contrast against the accent.
    pub fn with_accent(mut self, accent: Color) -> Self {
        let mut accent = Color::rgb(accent.r, accent.g, accent.b);
        // Dark chrome needs a lighter accent for text/breadcrumb
        // contrast (WinUI does the same: #0067C0 -> #4CC2FF family).
        if self.is_dark() && accent.luminance() < 0.45 {
            accent = accent.lerp(Color::WHITE, 0.38);
        }
        // Accent doubles as small text (links, active labels), so
        // shade it toward black (light) / white (dark) until it
        // clears WCAG AA on the resting surfaces. Hue is kept;
        // already-passing accents (the default blue) are untouched.
        let resting = [
            self.background,
            self.surface.blend_over(self.background),
            self.content.blend_over(self.background),
            self.surface_hover
                .blend_over(self.content.blend_over(self.background)),
            self.control_hover.blend_over(self.background),
        ];
        for _ in 0..24 {
            if resting.iter().all(|bg| accent.contrast_ratio(*bg) >= 4.5) {
                break;
            }
            accent = accent.lerp(
                if self.is_dark() {
                    Color::WHITE
                } else {
                    Color::BLACK
                },
                0.08,
            );
        }
        self.accent = accent;
        // Strongest selection tint that keeps every text token at
        // WCAG AA (>= 4.5:1) on the tinted surface. A fixed alpha
        // failed this for the default accent (faint text on a
        // selected row measured 2.6-3.2:1); saturated user accents
        // get a paler tint instead of illegible rows. The tint is
        // measured composited over the theme background, which is
        // the effective color for translucent (Glass) surfaces.
        let mut tint_alpha: u8 = if self.is_dark() { 72 } else { 44 };
        loop {
            let sel = accent.with_alpha(tint_alpha).blend_over(self.surface);
            // Rows sit on content, menus on surface: a translucent
            // tint must pass over both backdrops.
            let backdrops = [
                sel.blend_over(self.background),
                sel.blend_over(self.content.blend_over(self.background)),
            ];
            let ok = [self.text, self.text_muted, self.text_faint]
                .iter()
                .all(|fg| backdrops.iter().all(|eff| fg.contrast_ratio(*eff) >= 4.5));
            if ok || tint_alpha <= 12 {
                self.surface_selected = sel;
                break;
            }
            tint_alpha -= 4;
        }
        self.accent_text =
            if Color::WHITE.contrast_ratio(accent) >= hex(0x1a2233).contrast_ratio(accent) {
                Color::WHITE
            } else {
                hex(0x1a2233)
            };
        self
    }

    /// Apply density/font metrics: row height, base font size, and a
    /// spacing scale applied to the spacing tokens.
    pub fn with_metrics(mut self, row_height: f32, font_size: f32, spacing_scale: f32) -> Self {
        self.row_height = row_height;
        self.font_size = font_size;
        self.spacing_xs *= spacing_scale;
        self.spacing_sm *= spacing_scale;
        self.spacing_md *= spacing_scale;
        self.spacing_lg *= spacing_scale;
        self
    }

    /// Apply the shared density/UI-scale/text-scale settings
    /// (`density::UiScaleSettings`): spacing, row/control
    /// heights, button padding, icon size and the effective
    /// body font size all derive from the one model. `base_font`
    /// is the user's unscaled body size (14 default).
    pub fn with_density(mut self, settings: UiScaleSettings, base_font: f32) -> Self {
        let m = settings.metrics();
        self.spacing_xs = m.spacing_xs;
        self.spacing_sm = m.spacing_sm;
        self.spacing_md = m.spacing_md;
        self.spacing_lg = m.spacing_lg;
        self.row_height = m.row_height;
        self.font_size = settings.font_size(base_font);
        self.button_pad_x = m.button_pad_x;
        self.button_pad_y = m.button_pad_y;
        self.control_height = m.control_height;
        self.settings_row_height = m.settings_row_height;
        self.icon_size = m.icon_size;
        self.density = settings.density;
        self.ui_scale_pct = settings.ui_scale_pct;
        self.text_scale_pct = settings.text_scale_pct;
        self
    }

    /// The density settings this theme was built with.
    pub fn density_settings(&self) -> UiScaleSettings {
        UiScaleSettings::new(
            self.density,
            self.ui_scale_pct as i64,
            self.text_scale_pct as i64,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_dark_differ_and_metrics_shared() {
        let (l, d) = (Theme::light(), Theme::dark());
        assert_ne!(l.background, d.background);
        assert_ne!(l.text, d.text);
        assert_eq!(l.row_height, d.row_height);
        assert!(l.accent.is_opaque() && d.accent.is_opaque());
        assert!(!l.is_dark() && d.is_dark());
    }

    #[test]
    fn density_settings_drive_theme_metrics() {
        let t =
            Theme::light().with_density(UiScaleSettings::new(Density::Spacious, 150, 125), 14.0);
        assert_eq!(t.button_pad_x, 30.0);
        assert_eq!(t.control_height, 63.0);
        assert!((t.font_size - 26.25).abs() < 0.01);
        assert_eq!(t.density_settings().ui_scale_pct, 150);
        let d = Theme::dark();
        assert_eq!(
            (d.button_pad_x, d.control_height, d.row_height),
            (16.0, 36.0, 40.0)
        );
    }

    #[test]
    fn glass_theme_translucent() {
        let g = Theme::glass();
        assert!(g.is_glass() && g.is_dark());
        assert!(g.surface.a < 255 && g.border.a < 255);
        assert_eq!(g.dialog_surface().a, 255);
        assert!(g.radius_lg > Theme::dark().radius_lg);
    }
    #[test]
    fn accent_recolors_selection_and_metrics_apply() {
        let rose = Color::rgb(0xe1, 0x1d, 0x48);
        let t = Theme::light()
            .with_accent(rose)
            .with_metrics(30.0, 13.0, 0.8);
        // Rose is shaded darker until it clears AA as text on light surfaces.
        assert!(t.accent.r < rose.r && t.accent.contrast_ratio(t.background) >= 4.5);
        assert_ne!(t.surface_selected, Theme::light().surface_selected);
        // Selection tint leans toward the accent (red channel dominant).
        assert!(t.surface_selected.r > t.surface_selected.b);
        assert_eq!(t.accent_text, Color::WHITE);
        let pale = Theme::dark().with_accent(Color::rgb(0xf5, 0xd0, 0xfe));
        assert_ne!(pale.accent_text, Color::WHITE);
        assert_eq!(t.row_height, 30.0);
        assert_eq!(t.font_size, 13.0);
        assert!(t.spacing_md < Theme::light().spacing_md);
    }
    /// Effective (composited) surface colors text can sit on.
    /// Translucent Glass surfaces are measured over both the theme
    /// background and the content pane, whichever is worse.
    fn effective_surfaces(t: &Theme) -> Vec<(&'static str, Color)> {
        let content = t.content.blend_over(t.background);
        let over = |c: Color| {
            let a = c.blend_over(t.background);
            let b = c.blend_over(content);
            // Worst case = closer in luminance to mid-gray text is
            // not well-defined; return both via caller instead.
            (a, b)
        };
        let mut out = vec![
            ("background", t.background),
            ("surface", t.surface.blend_over(t.background)),
            ("content", content),
            ("control", t.control.blend_over(t.background)),
            ("control_hover", t.control_hover.blend_over(t.background)),
        ];
        for (name, c) in [
            ("surface_hover", t.surface_hover),
            ("surface_selected", t.surface_selected),
        ] {
            let (a, b) = over(c);
            out.push((name, a));
            out.push((name, b));
        }
        out
    }

    #[test]
    fn all_themes_meet_wcag_aa_text_contrast() {
        // Default accent is what the app applies on top of each
        // base theme (settings::theme), so test both forms, plus
        // saturated user accents whose selection tint must adapt.
        let accents = [
            Color::rgb(0x00, 0x67, 0xc0),
            Color::rgb(0xe1, 0x1d, 0x48),
            Color::rgb(0x16, 0xa3, 0x4a),
            Color::rgb(0x7c, 0x3a, 0xed),
            Color::rgb(0xf5, 0x9e, 0x0b),
        ];
        let mut themes = vec![Theme::light(), Theme::dark(), Theme::glass()];
        for base in [Theme::light(), Theme::dark(), Theme::glass()] {
            for a in accents {
                themes.push(base.with_accent(a));
            }
        }
        for t in &themes {
            for (bg_name, bg) in effective_surfaces(t) {
                for (fg_name, fg) in [
                    ("text", t.text),
                    ("text_muted", t.text_muted),
                    ("text_faint", t.text_faint),
                    ("danger", t.danger),
                ] {
                    let ratio = fg.contrast_ratio(bg);
                    assert!(
                        ratio >= 4.5,
                        "{:?} {fg_name} on {bg_name} ({}) = {ratio:.2}:1 < 4.5",
                        t.kind,
                        bg.to_hex()
                    );
                }
                // Accent is also used for small text (links, checked
                // menu icons are non-text, but hold the AA line on
                // the resting surfaces; on the accent-tinted
                // selection it only needs the 3:1 non-text ratio).
                let ratio = t.accent.contrast_ratio(bg);
                let floor = if bg_name == "surface_selected" {
                    3.0
                } else {
                    4.5
                };
                assert!(
                    ratio >= floor,
                    "{:?} accent on {bg_name} ({}) = {ratio:.2}:1 < {floor}",
                    t.kind,
                    bg.to_hex()
                );
            }
            assert!(
                t.accent_text.contrast_ratio(t.accent) >= 4.5,
                "{:?} accent_text on accent = {:.2}:1",
                t.kind,
                t.accent_text.contrast_ratio(t.accent)
            );
            assert!(
                t.danger_text.contrast_ratio(t.danger) >= 4.5,
                "{:?} danger_text on danger = {:.2}:1",
                t.kind,
                t.danger_text.contrast_ratio(t.danger)
            );
        }
    }
}

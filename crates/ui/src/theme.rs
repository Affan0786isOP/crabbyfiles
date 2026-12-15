//! Design tokens: one polished design system, light and dark.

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
    pub spacing_xs: f32,
    pub spacing_sm: f32,
    pub spacing_md: f32,
    pub spacing_lg: f32,
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
    pub row_height: f32,
    pub font_size: f32,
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
            text_muted: hex(0x5d5d5d),
            text_faint: hex(0x8a8a8a),
            accent: hex(0x0067c0),
            accent_text: hex(0xffffff),
            danger: hex(0xdc2626),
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
            text_faint: hex(0x9a9a9a),
            accent: hex(0x4cc2ff),
            accent_text: hex(0x003354),
            danger: hex(0xf87171),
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
        t.surface_selected = Color::rgb(0xf0, 0x64, 0x23).with_alpha(90);
        t.border = Color::WHITE.with_alpha(64);
        t.radius_sm = 8.0;
        t.radius_md = 12.0;
        t.radius_lg = 16.0;
        t
    }
    pub fn is_glass(&self) -> bool {
        self.kind == ThemeKind::Glass
    }

    /// Opaque fill for floating panels: dialogs, menus, popovers,
    /// the command palette — anything painted over the file list.
    /// Glass `surface` is translucent (alpha 150) so chrome can
    /// frost over the backdrop gradient, but a modal panel must
    /// never let the content behind it show through: file names
    /// bleeding through Settings/menu text is unreadable. So glass
    /// overlays get a solid deep-sea fill (controls/cards inside
    /// stay translucent tints over it, keeping the glass feel),
    /// while light/dark keep their already-opaque `surface`.
    pub fn overlay(&self) -> Color {
        if self.is_glass() {
            hex(0x1c3550)
        } else {
            self.surface
        }
    }

    /// Opaque page fill behind Settings cards. Settings paints its
    /// page with `surface_hover`, which in glass is a near-invisible
    /// white tint (alpha 34) meant for hover states — as a panel
    /// fill it left the whole content pane transparent. Light/dark
    /// keep `surface_hover` unchanged.
    pub fn overlay_page(&self) -> Color {
        if self.is_glass() {
            hex(0x162c47)
        } else {
            self.surface_hover
        }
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
            spacing_xs: 4.0,
            spacing_sm: 8.0,
            spacing_md: 12.0,
            spacing_lg: 16.0,
            radius_sm: 4.0,
            radius_md: 6.0,
            radius_lg: 8.0,
            row_height: 36.0,
            font_size: 14.0,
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
        self.accent = accent;
        let tint_alpha = if self.is_dark() { 72 } else { 44 };
        self.surface_selected = accent.with_alpha(tint_alpha).blend_over(self.surface);
        self.accent_text = if accent.luminance() > 0.62 {
            hex(0x1a2233)
        } else {
            Color::WHITE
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
    fn glass_theme_translucent() {
        let g = Theme::glass();
        assert!(g.is_glass() && g.is_dark());
        assert!(g.surface.a < 255 && g.border.a < 255);
        assert!(g.radius_lg > Theme::dark().radius_lg);
    }

    #[test]
    fn overlay_panels_are_opaque_in_every_theme() {
        // Regression: glass Settings/dialogs/menus painted their
        // panel with translucent `surface`/`surface_hover`, so the
        // file list showed through the text. Floating panels must
        // be solid in all themes; light/dark are unchanged.
        for t in [Theme::light(), Theme::dark(), Theme::glass()] {
            assert!(t.overlay().is_opaque(), "{:?} overlay", t.kind);
            assert!(t.overlay_page().is_opaque(), "{:?} overlay_page", t.kind);
        }
        assert_eq!(Theme::light().overlay(), Theme::light().surface);
        assert_eq!(Theme::dark().overlay(), Theme::dark().surface);
        assert_eq!(Theme::light().overlay_page(), Theme::light().surface_hover);
        assert_eq!(Theme::dark().overlay_page(), Theme::dark().surface_hover);
        // Glass page sits between the sidebar background and the
        // dialog overlay so sidebar/page/cards stay distinguishable.
        let g = Theme::glass();
        assert!(g.background.luminance() < g.overlay_page().luminance());
        assert!(g.overlay_page().luminance() < g.overlay().luminance());
    }
    #[test]
    fn accent_recolors_selection_and_metrics_apply() {
        let rose = Color::rgb(0xe1, 0x1d, 0x48);
        let t = Theme::light()
            .with_accent(rose)
            .with_metrics(30.0, 13.0, 0.8);
        assert_eq!(t.accent, rose);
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
}

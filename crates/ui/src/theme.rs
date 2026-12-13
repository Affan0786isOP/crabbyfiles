//! Design tokens: one polished design system, light and dark.

use foundation::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeKind {
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub kind: ThemeKind,
    pub background: Color,
    pub surface: Color,
    pub surface_hover: Color,
    pub surface_selected: Color,
    pub border: Color,
    pub text: Color,
    pub text_muted: Color,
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
            background: hex(0xf5f6f8),
            surface: hex(0xffffff),
            surface_hover: hex(0xeef1f6),
            surface_selected: hex(0xdbeafe),
            border: hex(0xd8dee9),
            text: hex(0x1a2233),
            text_muted: hex(0x64748b),
            accent: hex(0x2563eb),
            accent_text: hex(0xffffff),
            danger: hex(0xdc2626),
            ..Self::metrics(ThemeKind::Light)
        }
    }

    pub fn dark() -> Self {
        Self {
            kind: ThemeKind::Dark,
            background: hex(0x11141a),
            surface: hex(0x1a1f28),
            surface_hover: hex(0x232a36),
            surface_selected: hex(0x1e3a5f),
            border: hex(0x2c3442),
            text: hex(0xe6ebf2),
            text_muted: hex(0x94a3b8),
            accent: hex(0x3b82f6),
            accent_text: hex(0xffffff),
            danger: hex(0xf87171),
            ..Self::metrics(ThemeKind::Dark)
        }
    }

    fn metrics(kind: ThemeKind) -> Self {
        Self {
            kind,
            background: Color::TRANSPARENT,
            surface: Color::TRANSPARENT,
            surface_hover: Color::TRANSPARENT,
            surface_selected: Color::TRANSPARENT,
            border: Color::TRANSPARENT,
            text: Color::TRANSPARENT,
            text_muted: Color::TRANSPARENT,
            accent: Color::TRANSPARENT,
            accent_text: Color::TRANSPARENT,
            danger: Color::TRANSPARENT,
            spacing_xs: 4.0,
            spacing_sm: 8.0,
            spacing_md: 12.0,
            spacing_lg: 16.0,
            radius_sm: 4.0,
            radius_md: 8.0,
            radius_lg: 12.0,
            row_height: 36.0,
            font_size: 14.0,
        }
    }

    pub fn is_dark(&self) -> bool {
        self.kind == ThemeKind::Dark
    }

    /// Recolor the accent family: accent itself, the selected-surface
    /// tint (accent blended over the surface so selection follows the
    /// chosen color in both light and dark), and accent text picked
    /// for contrast against the accent.
    pub fn with_accent(mut self, accent: Color) -> Self {
        let accent = Color::rgb(accent.r, accent.g, accent.b);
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

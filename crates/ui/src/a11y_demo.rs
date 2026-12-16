//! Demo surface for the accessibility settings model: a
//! Settings > Accessibility page painted with the real
//! [`Theme`] + [`AccessibilitySettings`] tokens, used for the
//! Light / Dark / Glass / high-contrast screenshots in
//! `screenshots/accessibility-i18n/` and as the reference layout
//! a Settings applet should mirror. It is a paint function, not
//! a widget: the registry/semantics/settings models are the
//! product, this proves they compose into an OS-grade surface.
//!
//! Layout follows Windows 11 Settings: title bar, left nav rail
//! with the selected section pill, then stacked cards with
//! title/subtitle rows and right-aligned controls. Button
//! padding is the density model's generous 16px side padding;
//! the focus-order preview shows the ring the focus indicator
//! settings produce, with numbered Tab-order badges.

use std::cell::RefCell;
use std::collections::HashMap;

use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use render::Painter;

use crate::a11y_settings::{
    AccessibilitySettings, ContrastMode, HighContrastTheme, Preference, SystemPreferences,
};
use crate::density::{Density, UiScaleSettings};
use crate::theme::{Theme, ThemeKind};

/// Minimal glyph-cached text painter (same approach as suite
/// chrome; kept local so `ui` does not depend on suite-ui).
pub struct DemoText {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
}

impl DemoText {
    pub fn load() -> Self {
        Self {
            font: crabby_text::load_ui_font(),
            cache: RefCell::new(HashMap::new()),
        }
    }
    pub fn has_font(&self) -> bool {
        self.font.is_some()
    }
    pub fn width(&self, s: &str, size: f32) -> f32 {
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
    }
    pub fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        self.draw_styled(p, s, x, baseline, size, color, false);
    }
    pub fn draw_bold(
        &self,
        p: &mut Painter,
        s: &str,
        x: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        self.draw_styled(p, s, x, baseline, size, color, true);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn draw_right(
        &self,
        p: &mut Painter,
        s: &str,
        right: f32,
        baseline: f32,
        size: f32,
        color: Color,
        bold: bool,
    ) {
        let w = self.width(s, size);
        self.draw_styled(p, s, right - w, baseline, size, color, bold);
    }
    #[allow(clippy::too_many_arguments)]
    fn draw_styled(
        &self,
        p: &mut Painter,
        s: &str,
        x: f32,
        baseline: f32,
        size: f32,
        color: Color,
        bold: bool,
    ) {
        let Some(font) = &self.font else { return };
        let k = p.scale();
        let ds = size * k;
        let mut pen = x;
        for ch in s.chars() {
            if ch == '\n' {
                continue;
            }
            let key = (ch, (ds * 16.0).round() as u32);
            let mut cache = self.cache.borrow_mut();
            cache.entry(key).or_insert_with(|| {
                let gid = font.glyph_id(ch);
                let adv = font.advance(gid) * size / font.units_per_em() as f32;
                (font.rasterize(gid, ds), adv)
            });
            let (bmp, adv) = &cache[&key];
            let adv = *adv;
            p.glyph_at(
                bmp,
                pen + bmp.left as f32 / k,
                baseline - bmp.top as f32 / k,
                color,
            );
            if bold {
                p.glyph_at(
                    bmp,
                    pen + bmp.left as f32 / k + 0.7,
                    baseline - bmp.top as f32 / k,
                    color,
                );
            }
            drop(cache);
            pen += adv;
        }
    }
}

fn card(p: &mut Painter, t: &Theme, r: Rect) {
    if t.is_glass() {
        p.glass_panel(r, t.radius_lg, t.surface, 18.0);
        p.border(r, t.radius_lg, 1.0, t.border);
    } else {
        p.shadow(
            r,
            t.radius_lg,
            Point::new(0.0, 2.0),
            10.0,
            Color::BLACK.with_alpha(28),
        );
        p.rounded_rect(r, t.radius_lg, t.surface);
        p.border(r, t.radius_lg, 1.0, t.border);
    }
}

fn toggle(p: &mut Painter, t: &Theme, x: f32, cy: f32, on: bool) {
    let track = Rect::new(x, cy - 11.0, 44.0, 22.0);
    let fill = if on { t.accent } else { t.control_hover };
    p.rounded_rect(track, 11.0, fill);
    p.border(track, 11.0, 1.0, t.border);
    let knob_cx = if on { x + 33.0 } else { x + 11.0 };
    let knob = if on { t.accent_text } else { t.text_muted };
    p.circle(Point::new(knob_cx, cy), 8.0, knob);
}

fn setting_row(
    p: &mut Painter,
    text: &DemoText,
    t: &Theme,
    card_r: Rect,
    y: f32,
    title: &str,
    subtitle: &str,
) {
    text.draw(p, title, card_r.x() + 24.0, y + 22.0, 14.5, t.text);
    text.draw(p, subtitle, card_r.x() + 24.0, y + 42.0, 12.0, t.text_muted);
}

/// Paint the demo page at 1280x800 logical pixels. `settings`
/// should already be the resolved settings to showcase; the theme
/// is derived through `apply_to_theme`, so high-contrast and
/// reduced-transparency variants paint exactly what a real
/// surface would get.
pub fn paint_accessibility_settings(
    p: &mut Painter,
    text: &DemoText,
    base: Theme,
    settings: &AccessibilitySettings,
    system: &SystemPreferences,
) {
    let t = settings.apply_to_theme(base, system);
    let (w, h) = (1280.0f32, 800.0f32);
    // Background: Glass gets the deep-sea gradient the theme is
    // designed over; flat themes get their background token.
    if t.is_glass() {
        p.rounded_rect_gradient(
            Rect::new(0.0, 0.0, w, h),
            0.0,
            Color::rgb(0x1b, 0x3a, 0x5f),
            Color::rgb(0x0b, 0x1a, 0x2e),
        );
    } else {
        p.fill_rect(Rect::new(0.0, 0.0, w, h), t.background);
    }

    // Title bar.
    let title = Rect::new(0.0, 0.0, w, 52.0);
    if t.is_glass() {
        p.glass_panel(title, 0.0, t.surface, 18.0);
    } else {
        p.fill_rect(title, t.surface);
    }
    p.line(Point::new(0.0, 52.0), Point::new(w, 52.0), 1.0, t.border);
    // Crab mark: orange disc with two claw arcs (vector, no emoji).
    let crab = Color::rgb(0xf0, 0x64, 0x23);
    p.circle(Point::new(34.0, 27.0), 11.0, crab);
    p.circle(Point::new(21.0, 16.0), 5.0, crab);
    p.circle(Point::new(47.0, 16.0), 5.0, crab);
    p.circle(Point::new(30.0, 24.0), 2.2, Color::WHITE);
    p.circle(Point::new(38.0, 24.0), 2.2, Color::WHITE);
    text.draw_bold(p, "Settings", 58.0, 33.0, 16.0, t.text);
    text.draw(p, "Crabby OS", 142.0, 33.0, 12.5, t.text_muted);
    // Window controls.
    for (i, glyph) in ["-", "□", "×"].iter().enumerate() {
        let cx = w - 138.0 + i as f32 * 46.0;
        text.draw(p, glyph, cx, 33.0, 15.0, t.text_muted);
    }

    // Left nav rail.
    let nav = Rect::new(0.0, 52.0, 264.0, h - 52.0);
    if t.is_glass() {
        p.glass_panel(nav, 0.0, t.surface, 18.0);
    } else {
        p.fill_rect(nav, t.surface);
    }
    p.line(Point::new(264.0, 52.0), Point::new(264.0, h), 1.0, t.border);
    let sections = [
        "System",
        "Display",
        "Personalization",
        "Accessibility",
        "Keyboard",
        "Privacy",
        "About",
    ];
    for (i, name) in sections.iter().enumerate() {
        let y = 84.0 + i as f32 * 48.0;
        let row = Rect::new(14.0, y, 236.0, 40.0);
        let selected = *name == "Accessibility";
        if selected {
            p.rounded_rect(row, t.radius_md, t.surface_selected);
            p.rounded_rect(Rect::new(14.0, y + 9.0, 4.0, 22.0), 2.0, t.accent);
        }
        // Simple geometric section icons.
        let ic = Point::new(42.0, y + 20.0);
        let icol = if selected { t.accent } else { t.text_muted };
        match i % 3 {
            0 => {
                p.circle_border(ic, 8.0, 2.0, icol);
                p.circle(ic, 2.5, icol);
            }
            1 => p.border(
                Rect::new(ic.x - 9.0, ic.y - 7.0, 18.0, 14.0),
                3.0,
                2.0,
                icol,
            ),
            _ => {
                p.line(
                    Point::new(ic.x - 8.0, ic.y + 6.0),
                    Point::new(ic.x, ic.y - 8.0),
                    2.0,
                    icol,
                );
                p.line(
                    Point::new(ic.x, ic.y - 8.0),
                    Point::new(ic.x + 8.0, ic.y + 6.0),
                    2.0,
                    icol,
                );
            }
        }
        let label_color = if selected { t.text } else { t.text_muted };
        if selected {
            text.draw_bold(p, name, 66.0, y + 26.0, 14.5, label_color);
        } else {
            text.draw(p, name, 66.0, y + 26.0, 14.5, label_color);
        }
    }

    // Main column.
    let mx = 300.0;
    let mw = w - mx - 36.0;
    text.draw_bold(p, "Accessibility", mx, 104.0, 30.0, t.text);
    text.draw(
        p,
        "Vision, motion and keyboard settings apply across Crabby OS.",
        mx,
        130.0,
        13.5,
        t.text_muted,
    );

    // Card 1: Vision.
    let card1 = Rect::new(mx, 152.0, mw, 252.0);
    card(p, &t, card1);
    text.draw_bold(p, "Vision", mx + 24.0, 186.0, 16.0, t.text);
    let hc_on = settings.high_contrast(system).is_some();
    setting_row(
        p,
        text,
        &t,
        card1,
        196.0,
        "High contrast",
        "Stronger colours and borders for text and controls",
    );
    toggle(p, &t, mx + mw - 84.0, 224.0, hc_on);
    // Palette swatches.
    let sw_w = (mw - 48.0 - 3.0 * 14.0) / 4.0;
    for (i, hc) in HighContrastTheme::ALL.iter().enumerate() {
        let sx = mx + 24.0 + i as f32 * (sw_w + 14.0);
        let sw = Rect::new(sx, 258.0, sw_w, 54.0);
        let preview = hc.apply(Theme::dark());
        p.rounded_rect(sw, t.radius_md, preview.background);
        p.border(sw, t.radius_md, 1.5, preview.border);
        text.draw_bold(p, "Aa", sx + 14.0, 292.0, 18.0, preview.text);
        p.rounded_rect(Rect::new(sx + 52.0, 276.0, 34.0, 16.0), 4.0, preview.accent);
        text.draw(p, hc.label(), sx + 2.0, 332.0, 12.5, t.text_muted);
        if settings.high_contrast(system) == Some(*hc) {
            p.border(sw, t.radius_md, 2.5, t.accent);
        }
    }
    // Text size slider.
    setting_row(
        p,
        text,
        &t,
        card1,
        340.0,
        "Text size",
        "Scales text everywhere; rows grow so nothing clips",
    );
    let pct = settings.text_scale_pct(system);
    let track = Rect::new(mx + mw - 320.0, 366.0, 220.0, 6.0);
    p.rounded_rect(track, 3.0, t.text_faint.with_alpha(110));
    let frac = (pct as f32 - 80.0) / (225.0 - 80.0);
    p.rounded_rect(
        Rect::new(track.x(), track.y(), track.width() * frac, 6.0),
        3.0,
        t.accent,
    );
    p.circle(
        Point::new(track.x() + track.width() * frac, 369.0),
        10.0,
        t.accent,
    );
    p.circle(
        Point::new(track.x() + track.width() * frac, 369.0),
        5.0,
        t.accent_text,
    );
    text.draw_right(
        p,
        &format!("{pct}%"),
        mx + mw - 24.0,
        375.0,
        14.0,
        t.text,
        true,
    );

    // Card 2: Motion and transparency.
    let card2 = Rect::new(mx, 424.0, mw, 148.0);
    card(p, &t, card2);
    text.draw_bold(p, "Motion and transparency", mx + 24.0, 458.0, 16.0, t.text);
    setting_row(
        p,
        text,
        &t,
        card2,
        468.0,
        "Reduce motion",
        "Animations become instant state changes",
    );
    toggle(
        p,
        &t,
        mx + mw - 84.0,
        496.0,
        settings.motion_reduced(system),
    );
    setting_row(
        p,
        text,
        &t,
        card2,
        516.0,
        "Reduce transparency",
        "Glass surfaces become opaque",
    );
    toggle(
        p,
        &t,
        mx + mw - 84.0,
        544.0,
        settings.transparency_reduced(system),
    );

    // Card 3: Keyboard + focus-order preview.
    let card3 = Rect::new(mx, 592.0, mw, 172.0);
    card(p, &t, card3);
    text.draw_bold(p, "Keyboard", mx + 24.0, 626.0, 16.0, t.text);
    setting_row(
        p,
        text,
        &t,
        card3,
        636.0,
        "Sticky keys",
        "Press shortcut keys one at a time",
    );
    toggle(p, &t, mx + mw - 84.0, 664.0, settings.sticky_keys);
    // Focus-order preview: numbered controls, ring on the third.
    text.draw(p, "Tab order preview", mx + 24.0, 712.0, 12.5, t.text_muted);
    let labels = ["Back", "Search", "Open", "Delete"];
    let mut bx = mx + 24.0;
    for (i, label) in labels.iter().enumerate() {
        let bw = text.width(label, 14.0) + t.button_pad_x * 2.0 + 14.0;
        let btn = Rect::new(bx, 722.0, bw, 36.0);
        let primary = *label == "Open";
        let fill = if primary { t.accent } else { t.control };
        p.rounded_rect(btn, t.radius_md, fill);
        p.border(btn, t.radius_md, 1.0, t.border);
        let fg = if primary { t.accent_text } else { t.text };
        text.draw_bold(p, label, bx + t.button_pad_x + 12.0, 745.0, 14.0, fg);
        // Number badge.
        let badge_c = Point::new(bx + 13.0, 740.0);
        p.circle(badge_c, 8.0, if primary { t.accent_text } else { t.accent });
        let num = format!("{}", i + 1);
        let nw = text.width(&num, 10.5);
        text.draw_bold(
            p,
            &num,
            badge_c.x - nw / 2.0,
            744.0,
            10.5,
            if primary { t.accent } else { t.accent_text },
        );
        if primary {
            let fi = settings.focus_indicator;
            p.border(
                fi.ring_rect(btn),
                fi.ring_radius(t.radius_md),
                fi.thickness,
                t.accent,
            );
        }
        bx += bw + 16.0;
    }
    text.draw_right(
        p,
        "Focus ring shown for keyboard navigation",
        mx + mw - 24.0,
        745.0,
        12.0,
        t.text_muted,
        false,
    );
}

/// The showcase settings used by the screenshots: text at 125%,
/// sticky keys on, motion following the system. High contrast is
/// layered per-shot by the caller.
pub fn showcase_settings() -> AccessibilitySettings {
    AccessibilitySettings {
        contrast: ContrastMode::Off,
        reduced_motion: Preference::System,
        reduced_transparency: Preference::System,
        scale: UiScaleSettings::new(Density::Comfortable, 100, 125),
        text_scale_follows_system: false,
        sticky_keys: true,
        key_filter: crate::a11y_settings::KeyFilter {
            slow_keys: true,
            bounce_keys: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn base_theme(kind: ThemeKind) -> Theme {
    match kind {
        ThemeKind::Light => Theme::light(),
        ThemeKind::Dark => Theme::dark(),
        ThemeKind::Glass => Theme::glass(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render::Framebuffer;

    #[test]
    fn demo_paints_all_themes_and_high_contrast() {
        let text = DemoText::load();
        let system = SystemPreferences::default();
        for kind in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass] {
            let mut fb = Framebuffer::new(1280, 800);
            let mut p = Painter::new(&mut fb);
            paint_accessibility_settings(
                &mut p,
                &text,
                base_theme(kind),
                &showcase_settings(),
                &system,
            );
            // Something was painted: not a blank frame.
            let distinct: std::collections::HashSet<u32> = fb.pixels().iter().copied().collect();
            assert!(distinct.len() > 20, "{kind:?} frame looks blank");
        }
        // High-contrast variant: background is pure black.
        let hc = AccessibilitySettings {
            contrast: ContrastMode::Theme(HighContrastTheme::NightSky),
            ..showcase_settings()
        };
        let mut fb = Framebuffer::new(1280, 800);
        let mut p = Painter::new(&mut fb);
        paint_accessibility_settings(&mut p, &text, Theme::dark(), &hc, &system);
        assert_eq!(fb.get_pixel(1200, 780), Color::BLACK);
    }
}

/// Paint the keyboard input-aids page (sticky / slow / bounce
/// keys wired into the real input path) at 1280x800. The live
/// state panel is driven by an actual [`crate::input_aids::InputAids`]
/// run: Ctrl tapped once (latched), Shift tapped twice (locked),
/// painted with the same pill style Explorer's status bar uses.
pub fn paint_keyboard_aids(
    p: &mut Painter,
    text: &DemoText,
    base: Theme,
    settings: &AccessibilitySettings,
    system: &SystemPreferences,
) {
    use platform::{Key, Modifiers};

    use crate::a11y_settings::{Modifier, StickyState};
    use crate::input_aids::InputAids;

    let t = settings.apply_to_theme(base, system);
    let (w, h) = (1280.0f32, 800.0f32);
    if t.is_glass() {
        p.rounded_rect_gradient(
            Rect::new(0.0, 0.0, w, h),
            0.0,
            Color::rgb(0x1b, 0x3a, 0x5f),
            Color::rgb(0x0b, 0x1a, 0x2e),
        );
    } else {
        p.fill_rect(Rect::new(0.0, 0.0, w, h), t.background);
    }
    let title = Rect::new(0.0, 0.0, w, 52.0);
    if t.is_glass() {
        p.glass_panel(title, 0.0, t.surface, 18.0);
    } else {
        p.fill_rect(title, t.surface);
    }
    p.line(Point::new(0.0, 52.0), Point::new(w, 52.0), 1.0, t.border);
    let crab = Color::rgb(0xf0, 0x64, 0x23);
    p.circle(Point::new(34.0, 27.0), 11.0, crab);
    p.circle(Point::new(21.0, 16.0), 5.0, crab);
    p.circle(Point::new(47.0, 16.0), 5.0, crab);
    p.circle(Point::new(30.0, 24.0), 2.2, Color::WHITE);
    p.circle(Point::new(38.0, 24.0), 2.2, Color::WHITE);
    text.draw_bold(p, "Settings", 58.0, 33.0, 16.0, t.text);
    text.draw(
        p,
        "Accessibility / Keyboard",
        142.0,
        33.0,
        12.5,
        t.text_muted,
    );

    let mx = 180.0;
    let mw = w - mx * 2.0;
    text.draw_bold(p, "Keyboard input aids", mx, 104.0, 30.0, t.text);
    text.draw(
        p,
        "Sticky, slow and bounce keys apply in Explorer's real input path, not just here.",
        mx,
        130.0,
        13.5,
        t.text_muted,
    );

    // Card 1: the three aids.
    let card1 = Rect::new(mx, 152.0, mw, 232.0);
    card(p, &t, card1);
    text.draw_bold(p, "Input aids", mx + 24.0, 186.0, 16.0, t.text);
    let rows = [
        (
            "Sticky keys",
            "Tap Ctrl, Shift or Alt, then the key. Tap twice to lock, again to release.",
            settings.sticky_keys,
        ),
        (
            "Slow keys",
            "Hold a key for 500 ms before it registers; early release discards it.",
            settings.key_filter.slow_keys,
        ),
        (
            "Bounce keys",
            "Ignore a repeat of the same key within 500 ms of releasing it.",
            settings.key_filter.bounce_keys,
        ),
    ];
    for (i, (name, sub, on)) in rows.iter().enumerate() {
        let y = 200.0 + i as f32 * 58.0;
        setting_row(p, text, &t, card1, y, name, sub);
        toggle(p, &t, mx + mw - 84.0, y + 28.0, *on);
    }

    // Card 2: live sticky state from the real pipeline.
    let mut aids = InputAids::new();
    let ctrl = Key::Unknown(0x11);
    let shift = Key::Unknown(0xA0);
    aids.key_down(ctrl, Modifiers::NONE, 0, settings);
    aids.key_up(ctrl, 40, settings);
    aids.key_down(shift, Modifiers::NONE, 100, settings);
    aids.key_up(shift, 140, settings);
    aids.key_down(shift, Modifiers::NONE, 200, settings);
    aids.key_up(shift, 240, settings);
    let card2 = Rect::new(mx, 404.0, mw, 168.0);
    card(p, &t, card2);
    text.draw_bold(p, "Live state", mx + 24.0, 438.0, 16.0, t.text);
    text.draw(
        p,
        "After tapping Ctrl once and Shift twice. The same pills appear in Explorer's status bar.",
        mx + 24.0,
        462.0,
        12.5,
        t.text_muted,
    );
    let mut x = mx + 24.0;
    for (m, label) in [
        (Modifier::Control, "Ctrl"),
        (Modifier::Shift, "Shift"),
        (Modifier::Alt, "Alt"),
        (Modifier::Super, "Super"),
    ] {
        let (word, locked) = match aids.sticky_state(m) {
            StickyState::Latched => ("latched", false),
            StickyState::Locked => ("locked", true),
            StickyState::Off => ("off", false),
        };
        let pill_label = format!("{label} {word}");
        let pw = text.width(&pill_label, 13.0) + 28.0;
        let r = Rect::new(x, 482.0, pw, 30.0);
        if locked {
            p.rounded_rect(r, 15.0, t.accent);
            text.draw(p, &pill_label, x + 14.0, 502.0, 13.0, t.accent_text);
        } else if word == "latched" {
            p.rounded_rect(r, 15.0, t.control);
            p.border(r, 15.0, 1.5, t.accent);
            text.draw(p, &pill_label, x + 14.0, 502.0, 13.0, t.text);
        } else {
            p.rounded_rect(r, 15.0, t.control);
            p.border(r, 15.0, 1.0, t.border);
            text.draw(p, &pill_label, x + 14.0, 502.0, 13.0, t.text_muted);
        }
        x += pw + 10.0;
    }
    text.draw(
        p,
        "Next key is delivered as Ctrl+Shift+key; the latch is then consumed, the lock stays.",
        mx + 24.0,
        544.0,
        12.5,
        t.text_muted,
    );

    // Card 3: keyboard focus (focus-visible).
    let card3 = Rect::new(mx, 592.0, mw, 152.0);
    card(p, &t, card3);
    text.draw_bold(p, "Keyboard focus", mx + 24.0, 626.0, 16.0, t.text);
    text.draw(
        p,
        "Tab / Shift+Tab, arrows and Alt+letter move focus; the ring shows for keyboard focus, not pointer clicks.",
        mx + 24.0,
        650.0,
        12.5,
        t.text_muted,
    );
    let labels = ["Back", "Search", "Open", "Delete"];
    let mut bx = mx + 24.0;
    for label in labels {
        let bw = text.width(label, 14.0) + t.button_pad_x * 2.0;
        let btn = Rect::new(bx, 672.0, bw, 40.0);
        let primary = label == "Open";
        p.rounded_rect(btn, t.radius_md, if primary { t.accent } else { t.control });
        p.border(btn, t.radius_md, 1.0, t.border);
        text.draw_bold(
            p,
            label,
            bx + t.button_pad_x,
            697.0,
            14.0,
            if primary { t.accent_text } else { t.text },
        );
        if primary {
            let fi = settings.focus_indicator;
            p.border(
                fi.ring_rect(btn),
                fi.ring_radius(t.radius_md),
                fi.thickness,
                t.accent,
            );
        }
        bx += bw + 16.0;
    }
}

//! Overlay visual language for this surface (visual/overlays).
//!
//! Real-OS overlay treatment shared by the seven overlay
//! surfaces (launcher, search, quick settings, notifications,
//! widgets, lock, login) plus the WM switcher: a saturated
//! Crabby wallpaper backdrop, one floating rounded panel with
//! material depth (shadow, hairline, top sheen), a slim
//! transparent top strip instead of an app title bar, and a
//! floating hint pill instead of a status bar.
//!
//! NOTE: this file is intentionally duplicated per overlay
//! crate because `crabby-suite-ui` is owned by another slice;
//! consolidate into suite-ui chrome once that slice lands.
//! Keep the copies identical.
//!
//! Glass rule: only chrome (wallpaper-adjacent panels, top
//! strip, hint pill) is translucent. Reading material and
//! modals/menus stay opaque in every theme; callers keep using
//! opaque fills for those.

#![allow(dead_code)] // shared copy: not every surface uses every helper

use crabby_suite_ui::chrome::{self, Hits, Pal, Text, CRAB, STATUS_H, TITLE_H};
use foundation::{Color, Point, Rect};
use render::Painter;
use ui::ThemeKind;

fn hex(v: u32) -> Color {
    chrome::hex(v)
}

/// Full-bleed Crabby wallpaper: deep navy-teal gradient with a
/// warm crab-orange horizon glow, soft light blobs and a
/// diagonal sheen. Saturated in every theme (Light is brighter,
/// Dark deeper) so overlays read as floating over a desktop,
/// not as a document window.
fn soft_blob(p: &mut Painter, c: Point, radius: f32, color: Color) {
    // Concentric alpha steps fake a soft falloff (painter
    // circles have hard edges).
    for (scale, alpha) in [(1.0, 0.30), (0.78, 0.34), (0.55, 0.36)] {
        p.circle(c, radius * scale, color.scale_alpha(alpha));
    }
}

pub fn wallpaper(p: &mut Painter, w: f32, h: f32, kind: ThemeKind) {
    let (top, bottom) = match kind {
        ThemeKind::Light => (hex(0x1d4e6e), hex(0x0e2c47)),
        ThemeKind::Dark => (hex(0x102a45), hex(0x060f1c)),
        ThemeKind::Glass => (hex(0x1d3d63), hex(0x0a1626)),
    };
    p.rounded_rect_gradient(Rect::new(0.0, 0.0, w, h), 0.0, top, bottom);
    // Warm horizon glow, lower right (crab identity).
    soft_blob(
        p,
        Point::new(w * 0.92, h * 1.02),
        w.max(h) * 0.46,
        CRAB.with_alpha(match kind {
            ThemeKind::Light => 88,
            _ => 68,
        }),
    );
    // Teal light pool, upper left.
    soft_blob(
        p,
        Point::new(w * 0.06, h * -0.08),
        w.max(h) * 0.44,
        Color::rgb(0x1f, 0x9d, 0x8b).with_alpha(match kind {
            ThemeKind::Light => 96,
            _ => 64,
        }),
    );
    // Cool blue pool, centre bottom.
    soft_blob(
        p,
        Point::new(w * 0.52, h * 1.10),
        w.max(h) * 0.40,
        Color::rgb(0x2e, 0x6f, 0xb8).with_alpha(58),
    );
    // Diagonal sheen sweep.
    p.polygon(
        &[
            Point::new(w * 0.30, 0.0),
            Point::new(w * 0.62, 0.0),
            Point::new(w * 0.34, h),
            Point::new(w * 0.02, h),
        ],
        Color::WHITE.with_alpha(match kind {
            ThemeKind::Light => 9,
            _ => 6,
        }),
    );
    // Bottom vignette so hint pills / taskbars sit grounded.
    p.rounded_rect_gradient(
        Rect::new(0.0, h - 120.0, w, 120.0),
        0.0,
        Color::BLACK.with_alpha(0),
        Color::BLACK.with_alpha(64),
    );
}

/// The floating overlay panel: large radius, deep soft shadow,
/// hairline border, top sheen and a short crab accent segment
/// on the top edge. Glass = frosted translucent chrome;
/// Light/Dark = opaque material gradient.
pub fn panel(p: &mut Painter, r: Rect, kind: ThemeKind, pal: &Pal) {
    let radius = 22.0;
    p.shadow(
        r,
        radius,
        Point::new(0.0, 14.0),
        34.0,
        Color::BLACK.with_alpha(96),
    );
    p.shadow(
        r,
        radius,
        Point::new(0.0, 3.0),
        10.0,
        Color::BLACK.with_alpha(70),
    );
    match kind {
        ThemeKind::Glass => {
            p.glass_panel(
                r,
                radius,
                Color::rgb(0x16, 0x30, 0x4f).with_alpha(150),
                10.0,
            );
            p.border(r, radius, 1.0, Color::WHITE.with_alpha(64));
        }
        ThemeKind::Light => {
            p.rounded_rect_gradient(r, radius, hex(0xfbf8f1), hex(0xf1ead9));
            p.border(r, radius, 1.0, Color::WHITE.with_alpha(160));
            p.border(r, radius, 1.0, pal.border);
        }
        ThemeKind::Dark => {
            p.rounded_rect_gradient(r, radius, hex(0x1c3552), hex(0x12263f));
            p.border(r, radius, 1.0, Color::WHITE.with_alpha(38));
        }
    }
    // Top sheen hairline + crab accent segment.
    p.fill_rect(
        Rect::new(r.x() + radius, r.y() + 1.0, r.width() - radius * 2.0, 1.0),
        Color::WHITE.with_alpha(match kind {
            ThemeKind::Light => 200,
            _ => 70,
        }),
    );
    p.rounded_rect(Rect::new(r.x() + 26.0, r.y() - 1.5, 54.0, 3.0), 1.5, CRAB);
}

/// Inner surface card on the panel: 16px radius, soft shadow,
/// gradient material, hairline; selected gets accent border
/// and tint, hover lifts the fill. Replaces flat chrome cards
/// inside overlay panels.
pub fn card(p: &mut Painter, r: Rect, pal: &Pal, glass: bool, selected: bool, hover: bool) {
    let radius = 16.0;
    if !glass {
        p.shadow(
            r,
            radius,
            Point::new(0.0, 3.0),
            10.0,
            Color::BLACK.with_alpha(if hover { 42 } else { 24 }),
        );
    }
    if glass {
        let tint = if selected {
            CRAB.with_alpha(70)
        } else if hover {
            Color::WHITE.with_alpha(46)
        } else {
            Color::WHITE.with_alpha(28)
        };
        p.glass_panel(r, radius, tint, 8.0);
    } else {
        let base = if selected { pal.card_sel } else { pal.card };
        let lift = if hover { 0.10 } else { 0.05 };
        p.rounded_rect_gradient(
            r,
            radius,
            base.lerp(Color::WHITE, lift),
            base.lerp(Color::BLACK, 0.07),
        );
        // Top sheen hairline.
        p.fill_rect(
            Rect::new(
                r.x() + radius,
                r.y() + 1.0,
                (r.width() - radius * 2.0).max(0.0),
                1.0,
            ),
            Color::WHITE.with_alpha(40),
        );
    }
    p.border(
        r,
        radius,
        if selected { 1.8 } else { 1.0 },
        if selected {
            CRAB
        } else if glass {
            Color::WHITE.with_alpha(52)
        } else {
            pal.border
        },
    );
}

/// Slim transparent top strip over the wallpaper (replaces the
/// navy app title bar): crab squircle mark, title + subtitle in
/// white, segmented Light/Dark/Glass pill on the right. Same
/// height and hit ids (`theme:light|dark|glass`) as the shared
/// title bar so layout and click handling are unchanged.
#[allow(clippy::too_many_arguments)]
pub fn topbar(
    text: &Text,
    p: &mut Painter,
    w: f32,
    title: &str,
    subtitle: &str,
    kind: ThemeKind,
    pal: &Pal,
    hits: &mut Hits,
) {
    let _ = pal;
    // Crab mark in a gradient squircle.
    let mark = Rect::new(14.0, 9.0, 36.0, 36.0);
    p.shadow(
        mark,
        10.0,
        Point::new(0.0, 3.0),
        8.0,
        Color::BLACK.with_alpha(80),
    );
    p.rounded_rect_gradient(mark, 10.0, hex(0xf47b3a), hex(0xd94f16));
    p.border(mark, 10.0, 1.0, Color::WHITE.with_alpha(90));
    chrome::crab_mark(p, Point::new(32.0, 29.0), 10.5, Color::WHITE);
    text.draw_bold(p, title, 62.0, 26.0, 16.5, Color::WHITE);
    text.draw(
        p,
        &text.fit(subtitle, 11.5, (w - 330.0).max(80.0)),
        62.0,
        44.0,
        11.5,
        Color::WHITE.with_alpha(185),
    );
    // Segmented theme pill.
    let labels = [
        ("Light", ThemeKind::Light),
        ("Dark", ThemeKind::Dark),
        ("Glass", ThemeKind::Glass),
    ];
    let bw = 62.0;
    let container = Rect::new(w - 14.0 - bw * 3.0 - 16.0, 11.0, bw * 3.0 + 16.0, 32.0);
    p.rounded_rect(container, 16.0, Color::BLACK.with_alpha(96));
    p.border(container, 16.0, 1.0, Color::WHITE.with_alpha(56));
    let mut x = container.x() + 4.0;
    for (label, k) in labels {
        let r = Rect::new(x, 14.0, bw, 26.0);
        let active = k == kind;
        if active {
            p.rounded_rect_gradient(r, 13.0, hex(0xf47b3a), hex(0xd94f16));
            p.border(r, 13.0, 1.0, Color::WHITE.with_alpha(80));
        }
        text.draw_center(
            p,
            label,
            x + bw / 2.0,
            31.5,
            12.5,
            if active {
                Color::WHITE
            } else {
                Color::WHITE.with_alpha(190)
            },
            active,
        );
        hits.push(r, format!("theme:{}", label.to_ascii_lowercase()));
        x += bw + 4.0;
    }
    let _ = TITLE_H;
}

/// Floating hint pill over the wallpaper (replaces the status
/// bar): same strip height, same left/right text, dark
/// translucent material with hairline in every theme.
pub fn hintbar(
    text: &Text,
    p: &mut Painter,
    w: f32,
    h: f32,
    left: &str,
    right: &str,
    kind: ThemeKind,
    pal: &Pal,
) {
    let _ = (kind, pal);
    let r = Rect::new(12.0, h - STATUS_H + 1.0, w - 24.0, STATUS_H - 5.0);
    p.shadow(
        r,
        12.0,
        Point::new(0.0, 3.0),
        10.0,
        Color::BLACK.with_alpha(80),
    );
    p.rounded_rect(r, 12.0, Color::rgb(0x0a, 0x1a, 0x2c).with_alpha(205));
    p.border(r, 12.0, 1.0, Color::WHITE.with_alpha(48));
    // Crab status dot.
    p.circle(
        Point::new(r.x() + 16.0, r.y() + r.height() / 2.0),
        3.5,
        CRAB,
    );
    let right_w = text.width(right, 12.0);
    let left_fit = text.fit(left, 12.0, (w - right_w - 84.0).max(60.0));
    text.draw(
        p,
        &left_fit,
        r.x() + 28.0,
        r.y() + r.height() / 2.0 + 4.5,
        12.0,
        Color::WHITE.with_alpha(228),
    );
    text.draw_right(
        p,
        right,
        r.x() + r.width() - 14.0,
        r.y() + r.height() / 2.0 + 4.5,
        12.0,
        Color::WHITE.with_alpha(165),
        false,
    );
}

/// Gradient icon squircle with sheen and hairline, centred at
/// `center`. Callers draw their glyph on top in white.
pub fn icon_tile(p: &mut Painter, center: Point, size: f32, base: Color) {
    let r = Rect::new(center.x - size / 2.0, center.y - size / 2.0, size, size);
    let radius = size * 0.28;
    p.shadow(
        r,
        radius,
        Point::new(0.0, 3.0),
        8.0,
        Color::BLACK.with_alpha(64),
    );
    p.rounded_rect_gradient(
        r,
        radius,
        base.lerp(Color::WHITE, 0.22),
        base.lerp(Color::BLACK, 0.16),
    );
    // Top sheen.
    p.rounded_rect(
        Rect::new(r.x() + 2.0, r.y() + 2.0, r.width() - 4.0, r.height() * 0.42),
        radius * 0.8,
        Color::WHITE.with_alpha(36),
    );
    p.border(r, radius, 1.0, Color::WHITE.with_alpha(70));
}

/// Avatar disc: navy-teal gradient feel (layered circles),
/// crab ring, soft shadow, initials in white.
pub fn avatar(text: &Text, p: &mut Painter, center: Point, radius: f32, initials: &str) {
    p.circle(
        Point::new(center.x, center.y + 3.0),
        radius,
        Color::BLACK.with_alpha(70),
    );
    p.circle(center, radius, hex(0x173a5c));
    p.circle(
        Point::new(center.x - radius * 0.32, center.y - radius * 0.38),
        radius * 0.62,
        Color::rgb(0x2e, 0x6f, 0xb8).with_alpha(120),
    );
    p.circle_border(center, radius, 2.0, CRAB);
    p.circle_border(center, radius + 3.0, 1.0, Color::WHITE.with_alpha(70));
    text.draw_center(
        p,
        initials,
        center.x,
        center.y + radius * 0.34,
        radius * 0.72,
        Color::WHITE,
        true,
    );
}

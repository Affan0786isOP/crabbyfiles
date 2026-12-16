//! Shared window chrome for Crabby suite apps: glyph-cached text,
//! the navy / crab-orange / paper palette in Light, Dark and Glass,
//! a drawn crab mark (vector shapes, never an emoji or image),
//! title bar with theme switcher, status bar, buttons, tabs,
//! chips / status pills, search bar, modal dialog panel and a
//! click-hit registry. This is the single shared copy for every
//! suite app (crate `crabby-suite-ui`); do not fork it per app.
//!
//! Glass rule (suite-wide): only chrome is translucent. Content
//! surfaces that carry reading material (paper, canvas, display)
//! stay opaque in every theme.

use std::cell::RefCell;
use std::collections::HashMap;

use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use render::Painter;
use ui::{ThemeKind, UiScaleSettings};

pub const CRAB: Color = Color::rgb(0xf0, 0x64, 0x23);
#[allow(dead_code)]
pub const NAVY: Color = Color::rgb(0x10, 0x24, 0x3e);
pub const TITLE_H: f32 = 56.0;
pub const STATUS_H: f32 = 32.0;
/// Density-scaled title-bar height (layout code should use this,
/// not the 100% [`TITLE_H`] constant).
pub fn title_h() -> f32 {
    crate::density::metrics().title_h
}
pub fn status_h() -> f32 {
    crate::density::metrics().status_h
}

pub fn hex(v: u32) -> Color {
    Color::from_argb_u32(0xff00_0000 | v)
}

pub fn theme_from_str(s: &str) -> Option<ThemeKind> {
    match s.to_ascii_lowercase().as_str() {
        "light" => Some(ThemeKind::Light),
        "dark" => Some(ThemeKind::Dark),
        "glass" => Some(ThemeKind::Glass),
        _ => None,
    }
}

pub fn theme_name(kind: ThemeKind) -> &'static str {
    match kind {
        ThemeKind::Light => "Light",
        ThemeKind::Dark => "Dark",
        ThemeKind::Glass => "Glass",
    }
}

// ---------- text (glyph cache, same approach as explorer/shell) ----------
pub struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
}

impl Text {
    pub fn load() -> Self {
        // Every suite app loads chrome text at startup: publish
        // the shared density/scale/text settings once so shared
        // chrome honours Shell/Explorer Settings without each
        // app wiring it up. (Shell publishes explicitly on change.)
        static DENSITY_ONCE: std::sync::Once = std::sync::Once::new();
        DENSITY_ONCE.call_once(|| {
            crate::density::load_and_publish();
        });
        Self {
            font: crabby_text::load_ui_font(),
            cache: RefCell::new(HashMap::new()),
        }
    }
    #[allow(dead_code)]
    pub fn has_font(&self) -> bool {
        self.font.is_some()
    }
    pub fn width(&self, s: &str, size: f32) -> f32 {
        let size = size * crate::density::current().text();
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
    }
    /// Effective (density-scaled) size for a nominal text size.
    pub fn scaled(&self, size: f32) -> f32 {
        size * crate::density::current().text()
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
    /// Draw right-aligned ending at `right`.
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
    /// Draw centered on `cx`.
    pub fn draw_center(
        &self,
        p: &mut Painter,
        s: &str,
        cx: f32,
        baseline: f32,
        size: f32,
        color: Color,
        bold: bool,
    ) {
        let w = self.width(s, size);
        self.draw_styled(p, s, cx - w / 2.0, baseline, size, color, bold);
    }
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
        let size = size * crate::density::current().text();
        let k = p.scale();
        let ds = size * k;
        let mut pen = x;
        for ch in s.chars() {
            if ch == '\n' {
                continue;
            }
            let key = (ch, (ds * 16.0).round() as u32);
            let mut cache = self.cache.borrow_mut();
            if !cache.contains_key(&key) {
                let gid = font.glyph_id(ch);
                let adv = font.advance(gid) * size / font.units_per_em() as f32;
                cache.insert(key, (font.rasterize(gid, ds), adv));
            }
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
    /// Truncate with an ellipsis to fit `max` logical pixels.
    pub fn fit(&self, s: &str, size: f32, max: f32) -> String {
        if max <= 0.0 {
            return String::new();
        }
        if self.width(s, size) <= max {
            return s.into();
        }
        let mut out = String::new();
        for ch in s.chars() {
            if self.width(&out, size) + self.width("…", size) > max {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }
    /// Word-wrap plain text to at most `max_lines` lines.
    pub fn wrap(&self, s: &str, size: f32, max_w: f32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for para in s.split('\n') {
            let mut cur = String::new();
            for word in para.split_whitespace() {
                let trial = if cur.is_empty() {
                    word.to_string()
                } else {
                    format!("{cur} {word}")
                };
                if self.width(&trial, size) <= max_w || cur.is_empty() {
                    cur = trial;
                } else {
                    lines.push(std::mem::take(&mut cur));
                    cur = word.to_string();
                    if lines.len() >= max_lines {
                        break;
                    }
                }
            }
            if lines.len() < max_lines {
                lines.push(cur);
            }
            if lines.len() >= max_lines {
                break;
            }
        }
        lines.truncate(max_lines);
        if lines.len() == max_lines {
            if let Some(last) = lines.last_mut() {
                *last = self.fit(last, size, max_w);
            }
        }
        lines
    }
}

// ---------- palette ----------
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct Pal {
    pub chrome: Color,
    pub sidebar: Color,
    pub bg: Color,
    pub card: Color,
    pub card_sel: Color,
    pub paper: Color,
    pub ink: Color,
    pub muted: Color,
    pub faint: Color,
    pub border: Color,
    pub chip: Color,
    pub field: Color,
    pub key: Color,
    pub key_op: Color,
    pub on_chrome: Color,
    pub on_chrome_muted: Color,
    pub good: Color,
    pub warn: Color,
    pub danger: Color,
    /// OS tokens (see `os`): accent, elevation, strokes, acrylic.
    pub accent: Color,
    pub accent_soft: Color,
    pub surface0: Color,
    pub surface1: Color,
    pub surface2: Color,
    pub surface3: Color,
    pub hover: Color,
    pub selected: Color,
    pub stroke_strong: Color,
    pub acrylic: Color,
}

pub fn palette(kind: ThemeKind) -> Pal {
    match kind {
        ThemeKind::Light => Pal {
            chrome: hex(0x10243e),
            sidebar: hex(0x142c4c),
            bg: hex(0xe9eef5),
            card: hex(0xffffff),
            card_sel: hex(0xffe3d3),
            paper: hex(0xfffdf6),
            ink: hex(0x1c2b3a),
            muted: hex(0x5d6b7a),
            faint: hex(0x8a97a5),
            border: hex(0xd5dde8),
            chip: hex(0xe4ebf4),
            field: hex(0xffffff),
            key: hex(0xffffff),
            key_op: hex(0xe4ebf4),
            on_chrome: hex(0xf2f6fb),
            on_chrome_muted: Color::WHITE.with_alpha(170),
            good: hex(0x1f7a4d),
            warn: hex(0xb26a00),
            danger: hex(0xc0392b),
            accent: CRAB,
            accent_soft: CRAB.with_alpha(34),
            surface0: hex(0xe9eef5),
            surface1: hex(0xf5f7fb),
            surface2: hex(0xffffff),
            surface3: hex(0xffffff),
            hover: Color::BLACK.with_alpha(14),
            selected: CRAB.with_alpha(38),
            stroke_strong: Color::BLACK.with_alpha(52),
            acrylic: Color::rgb(0xf4, 0xf7, 0xfb).with_alpha(216),
        },
        ThemeKind::Dark => Pal {
            chrome: hex(0x0b1828),
            sidebar: hex(0x0f2138),
            bg: hex(0x141a23),
            card: hex(0x232e3d),
            card_sel: hex(0x274263),
            paper: hex(0x1b232f),
            ink: hex(0xe9eff7),
            muted: hex(0xa9b8c9),
            faint: hex(0x7d90a6),
            border: hex(0x27405e),
            chip: hex(0x1e3550),
            field: hex(0x0f2138),
            key: hex(0x1e3550),
            key_op: hex(0x162c47),
            on_chrome: hex(0xf2f6fb),
            on_chrome_muted: Color::WHITE.with_alpha(170),
            good: hex(0x4cc38a),
            warn: hex(0xe8a33d),
            danger: hex(0xe5736a),
            accent: CRAB,
            accent_soft: CRAB.with_alpha(46),
            surface0: hex(0x141a23),
            surface1: hex(0x1b232f),
            surface2: hex(0x232e3d),
            surface3: hex(0x2c3a4d),
            hover: Color::WHITE.with_alpha(20),
            selected: CRAB.with_alpha(56),
            stroke_strong: Color::WHITE.with_alpha(58),
            acrylic: Color::rgb(0x18, 0x22, 0x30).with_alpha(222),
        },
        ThemeKind::Glass => Pal {
            chrome: Color::rgb(0x16, 0x30, 0x4f).with_alpha(150),
            sidebar: Color::rgb(0x14, 0x2c, 0x4c).with_alpha(140),
            bg: Color::rgb(0x1a, 0x34, 0x56).with_alpha(120),
            card: Color::WHITE.with_alpha(26),
            card_sel: CRAB.with_alpha(78),
            paper: hex(0x162c47), // opaque: content never bleeds through
            ink: hex(0xf2f6fb),
            muted: hex(0xc3d2e2),
            faint: hex(0x93a9bf),
            border: Color::WHITE.with_alpha(55),
            chip: Color::WHITE.with_alpha(32),
            field: Color::WHITE.with_alpha(30),
            key: Color::WHITE.with_alpha(34),
            key_op: Color::WHITE.with_alpha(18),
            on_chrome: hex(0xf2f6fb),
            on_chrome_muted: Color::WHITE.with_alpha(185),
            good: hex(0x5fd39b),
            warn: hex(0xf0b35e),
            danger: hex(0xff8a7a),
            accent: CRAB,
            accent_soft: CRAB.with_alpha(64),
            surface0: Color::rgb(0x12, 0x26, 0x42).with_alpha(150),
            surface1: Color::rgb(0x18, 0x32, 0x54).with_alpha(168),
            surface2: Color::WHITE.with_alpha(30),
            surface3: Color::WHITE.with_alpha(46),
            hover: Color::WHITE.with_alpha(34),
            selected: CRAB.with_alpha(84),
            stroke_strong: Color::WHITE.with_alpha(104),
            acrylic: Color::rgb(0x16, 0x2f, 0x4e).with_alpha(196),
        },
    }
}

// ---------- hit registry ----------
#[derive(Default)]
pub struct Hits {
    items: Vec<(Rect, String)>,
}

impl Hits {
    pub fn clear(&mut self) {
        self.items.clear();
    }
    pub fn push(&mut self, rect: Rect, id: impl Into<String>) {
        self.items.push((rect, id.into()));
    }
    /// Current hit count, for later `clip_from`.
    pub fn mark(&self) -> usize {
        self.items.len()
    }
    /// Intersect hits pushed since `mark` with `view`, dropping
    /// any left empty. Scrolled board cards are drawn clipped
    /// to the board area, so their hits must be clipped the
    /// same way or invisible card parts stay clickable.
    /// (Ported from crabby-widgets, its last local chrome copy.)
    pub fn clip_from(&mut self, mark: usize, view: Rect) {
        let mut kept = Vec::with_capacity(self.items.len());
        for (i, (r, id)) in self.items.drain(..).enumerate() {
            if i < mark {
                kept.push((r, id));
                continue;
            }
            let x0 = r.x().max(view.x());
            let y0 = r.y().max(view.y());
            let x1 = (r.x() + r.width()).min(view.x() + view.width());
            let y1 = (r.y() + r.height()).min(view.y() + view.height());
            if x1 > x0 && y1 > y0 {
                kept.push((Rect::new(x0, y0, x1 - x0, y1 - y0), id));
            }
        }
        self.items = kept;
    }
    /// Topmost (last pushed) hit wins.
    pub fn hit(&self, pt: Point) -> Option<&str> {
        self.items
            .iter()
            .rev()
            .find(|(r, _)| r.contains(pt))
            .map(|(_, id)| id.as_str())
    }
}

// ---------- drawing helpers ----------
pub fn draw_background(p: &mut Painter, w: f32, h: f32, kind: ThemeKind, pal: &Pal) {
    // Every theme gets the procedural OS wallpaper scene (Light is
    // a light scene); content cards/dialogs stay opaque on top.
    let tok = crate::os::tokens(kind, pal.accent);
    crate::os::draw_wallpaper(p, Rect::new(0.0, 0.0, w, h), &tok, "ocean");
    if kind != ThemeKind::Glass {
        // Calm the scene under app content so text surfaces win.
        p.fill_rect(
            Rect::new(0.0, 0.0, w, h),
            pal.bg
                .with_alpha(if kind == ThemeKind::Light { 150 } else { 168 }),
        );
    }
}
pub fn panel(p: &mut Painter, r: Rect, fill: Color, glass: bool) {
    if glass {
        p.glass_panel(r, 0.0, fill, 7.0);
    } else {
        p.fill_rect(r, fill);
    }
}

pub fn card(p: &mut Painter, r: Rect, pal: &Pal, glass: bool) {
    let rad = crate::density::metrics().radius_lg;
    if glass {
        p.glass_panel(r, rad, pal.card, 7.0);
        p.border(r, rad, 1.0, pal.border);
    } else {
        p.shadow(
            r,
            rad,
            Point::new(0.0, 3.0),
            10.0,
            Color::BLACK.with_alpha(30),
        );
        p.rounded_rect(r, rad, pal.card);
        p.border(r, rad, 1.0, pal.border);
        p.line(
            Point::new(r.x() + rad, r.y() + 1.0),
            Point::new(r.right() - rad, r.y() + 1.0),
            1.0,
            Color::WHITE.with_alpha(90),
        );
    }
}

/// The drawn crab mark: body, claws, legs, eye stalks. `s` is the
/// half-width of the mark.
pub fn crab_mark(p: &mut Painter, c: Point, s: f32, color: Color) {
    let (x, y) = (c.x, c.y);
    // Legs.
    for i in 0..3 {
        let dy = -s * 0.1 + i as f32 * s * 0.34;
        p.line(
            Point::new(x - s * 0.62, y + dy),
            Point::new(x - s * 1.05, y + dy + s * 0.42),
            s * 0.13,
            color,
        );
        p.line(
            Point::new(x + s * 0.62, y + dy),
            Point::new(x + s * 1.05, y + dy + s * 0.42),
            s * 0.13,
            color,
        );
    }
    // Claw arms + claws.
    p.line(
        Point::new(x - s * 0.55, y - s * 0.3),
        Point::new(x - s * 0.95, y - s * 0.72),
        s * 0.16,
        color,
    );
    p.line(
        Point::new(x + s * 0.55, y - s * 0.3),
        Point::new(x + s * 0.95, y - s * 0.72),
        s * 0.16,
        color,
    );
    p.circle(Point::new(x - s * 1.0, y - s * 0.82), s * 0.34, color);
    p.circle(Point::new(x + s * 1.0, y - s * 0.82), s * 0.34, color);
    // Body (wide rounded rect reads as a shell at small sizes).
    p.rounded_rect(
        Rect::new(x - s * 0.78, y - s * 0.52, s * 1.56, s * 1.04),
        s * 0.5,
        color,
    );
    // Eye stalks + eyes.
    p.line(
        Point::new(x - s * 0.28, y - s * 0.5),
        Point::new(x - s * 0.34, y - s * 0.86),
        s * 0.11,
        color,
    );
    p.line(
        Point::new(x + s * 0.28, y - s * 0.5),
        Point::new(x + s * 0.34, y - s * 0.86),
        s * 0.11,
        color,
    );
    p.circle(Point::new(x - s * 0.36, y - s * 0.92), s * 0.16, color);
    p.circle(Point::new(x + s * 0.36, y - s * 0.92), s * 0.16, color);
}

/// Title bar: crab mark, app title + subtitle, theme switcher on
/// the right (hit ids `theme:light|dark|glass`).
#[allow(clippy::too_many_arguments)]
pub fn draw_titlebar(
    text: &Text,
    p: &mut Painter,
    w: f32,
    title: &str,
    subtitle: &str,
    kind: ThemeKind,
    pal: &Pal,
    hits: &mut Hits,
) {
    let glass = kind == ThemeKind::Glass;
    let m = crate::density::metrics();
    let th = m.title_h;
    if glass {
        panel(p, Rect::new(0.0, 0.0, w, th), pal.chrome, glass);
    } else {
        p.rounded_rect_gradient(
            Rect::new(0.0, 0.0, w, th),
            0.0,
            pal.chrome.lerp(Color::WHITE, 0.10),
            pal.chrome,
        );
    }
    p.fill_rect(Rect::new(0.0, th - 2.0, w, 2.0), CRAB);
    p.line(
        Point::new(0.0, 1.0),
        Point::new(w, 1.0),
        1.0,
        Color::WHITE.with_alpha(64),
    );
    // App tile: accent squircle with the crab mark, like the shell.
    let tile_s = m.icon_tile * 0.82;
    let tile = Rect::new(m.space_lg, th / 2.0 - tile_s / 2.0, tile_s, tile_s);
    p.shadow(
        tile,
        9.0,
        Point::new(0.0, 2.0),
        6.0,
        Color::BLACK.with_alpha(70),
    );
    p.rounded_rect(tile, m.radius_md, CRAB);
    p.border(tile, m.radius_md, 1.0, Color::WHITE.with_alpha(80));
    crab_mark(
        p,
        Point::new(tile.center().x, tile.center().y + 1.0),
        tile_s * 0.30,
        Color::WHITE,
    );
    let tx = tile.right() + m.space_md;
    text.draw_bold(p, title, tx, th / 2.0 - 2.0, 17.0, pal.on_chrome);
    text.draw(
        p,
        subtitle,
        tx,
        th / 2.0 + 16.0 * crate::density::current().text(),
        11.5,
        pal.on_chrome_muted,
    );
    // Theme switcher.
    let labels = [
        ("Light", ThemeKind::Light),
        ("Dark", ThemeKind::Dark),
        ("Glass", ThemeKind::Glass),
    ];
    let bw = (62.0 * crate::density::current().ui())
        .max(text.width("Glass", 12.5) + m.button_pad_x * 1.4);
    let bh = m.control_h * 0.86;
    let mut x = w - m.space_lg - bw * 3.0 - m.space_sm;
    for (label, k) in labels {
        let r = Rect::new(x, (th - bh) / 2.0, bw, bh);
        let active = k == kind;
        if active {
            p.rounded_rect(r, m.radius_sm + 1.0, CRAB);
        } else {
            p.rounded_rect(r, m.radius_sm + 1.0, Color::WHITE.with_alpha(22));
            p.border(r, m.radius_sm + 1.0, 1.0, Color::WHITE.with_alpha(45));
        }
        text.draw_center(
            p,
            label,
            x + bw / 2.0,
            r.center().y + text.scaled(12.5) * 0.36,
            12.5,
            if active {
                Color::WHITE
            } else {
                pal.on_chrome_muted
            },
            active,
        );
        hits.push(r, format!("theme:{}", label.to_ascii_lowercase()));
        x += bw + m.space_xs;
    }
}

/// Status bar: opaque navy in every theme.
pub fn draw_statusbar(
    text: &Text,
    p: &mut Painter,
    w: f32,
    h: f32,
    left: &str,
    right: &str,
    kind: ThemeKind,
    pal: &Pal,
) {
    let bg = if kind == ThemeKind::Glass {
        hex(0x10243e)
    } else {
        pal.chrome
    };
    let m = crate::density::metrics();
    let sh = m.status_h;
    p.fill_rect(Rect::new(0.0, h - sh, w, sh), bg);
    let right_w = text.width(right, 12.0);
    let left_fit = text.fit(left, 12.0, (w - right_w - m.space_xl * 2.0).max(60.0));
    let baseline = h - sh / 2.0 + text.scaled(12.0) * 0.36;
    text.draw(
        p,
        &left_fit,
        m.space_lg,
        baseline,
        12.0,
        Color::WHITE.with_alpha(220),
    );
    text.draw_right(
        p,
        right,
        w - m.space_lg,
        baseline,
        12.0,
        Color::WHITE.with_alpha(165),
        false,
    );
}

#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub enum Btn {
    Normal,
    /// Operator/function key: tinted fill, muted ink.
    Op,
    Accent,
    Ghost,
    Danger,
    Selected,
    Disabled,
}

/// Width a button needs for `label` at `size` under `settings`:
/// text plus `button_pad_x` on both sides (16px/side default,
/// up from the old 5px label clip).
pub fn button_width(text: &Text, label: &str, size: f32, settings: UiScaleSettings) -> f32 {
    text.width(label, size) + settings.metrics().button_pad_x * 2.0
}

/// A rounded button; returns nothing, caller registers the hit.
/// Label is fitted inside the density button padding.
pub fn button(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    label: &str,
    style: Btn,
    pal: &Pal,
    hover: bool,
    size: f32,
) {
    button_with_density(
        text,
        p,
        r,
        label,
        style,
        pal,
        hover,
        size,
        UiScaleSettings::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn button_with_density(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    label: &str,
    style: Btn,
    pal: &Pal,
    hover: bool,
    size: f32,
    settings: UiScaleSettings,
) {
    let (fill, ink, bold) = match style {
        Btn::Normal => (if hover { pal.card_sel } else { pal.key }, pal.ink, false),
        Btn::Op => (
            if hover { pal.card_sel } else { pal.key_op },
            pal.ink,
            false,
        ),
        Btn::Accent => (CRAB, Color::WHITE, true),
        Btn::Ghost => (Color::TRANSPARENT, pal.muted, false),
        Btn::Danger => (pal.danger.with_alpha(28), pal.danger, false),
        Btn::Selected => (pal.card_sel, pal.ink, true),
        Btn::Disabled => (pal.key.with_alpha(120), pal.faint, false),
    };
    let m = crate::density::metrics();
    if style != Btn::Ghost {
        if hover && style != Btn::Disabled {
            p.shadow(
                r,
                m.radius_md,
                Point::new(0.0, 2.0),
                6.0,
                Color::BLACK.with_alpha(36),
            );
        }
        p.rounded_rect(r, m.radius_md, fill);
        if matches!(style, Btn::Accent) {
            p.line(
                Point::new(r.x() + m.radius_md, r.y() + 1.0),
                Point::new(r.right() - m.radius_md, r.y() + 1.0),
                1.0,
                Color::WHITE.with_alpha(110),
            );
        }
        if matches!(style, Btn::Normal | Btn::Selected | Btn::Op) {
            p.border(r, m.radius_md, 1.0, pal.border);
        }
        if style == Btn::Selected {
            p.border(r, m.radius_md, 1.6, CRAB);
        }
    } else if hover {
        p.rounded_rect(r, m.radius_md, pal.chip);
    }
    // Generous horizontal padding (density slider): labels are
    // fitted inside button_pad_x on both sides, never edge-to-edge.
    // Explicit settings win; the default (plain `button`) follows
    // the process-global density sliders.
    let pad_x = if settings == UiScaleSettings::default() {
        m.button_pad_x
    } else {
        settings.metrics().button_pad_x
    };
    let label = text.fit(label, size, (r.width() - pad_x * 2.0).max(8.0));
    text.draw_center(
        p,
        &label,
        r.x() + r.width() / 2.0,
        r.y() + r.height() / 2.0 + text.scaled(size) * 0.36,
        size,
        ink,
        bold,
    );
}

#[allow(dead_code)]
pub fn chip(text: &Text, p: &mut Painter, label: &str, x: f32, y: f32, pal: &Pal) -> f32 {
    let m = crate::density::metrics();
    let w = text.width(label, 11.5) + m.button_pad_x * 1.5;
    p.rounded_rect(Rect::new(x, y, w, m.chip_h), m.chip_h / 2.0, pal.chip);
    text.draw(
        p,
        label,
        x + m.button_pad_x * 0.75,
        y + m.chip_h / 2.0 + text.scaled(11.5) * 0.36,
        11.5,
        pal.muted,
    );
    w
}

/// A tab strip; hit ids are `tab:<index>`. Returns strip height used.
#[allow(dead_code)]
pub fn tab_strip(
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    tabs: &[&str],
    active: usize,
    pal: &Pal,
    hover: Point,
    hits: &mut Hits,
) -> f32 {
    let m = crate::density::metrics();
    let mut cx = x;
    for (i, label) in tabs.iter().enumerate() {
        let w = text.width(label, 13.5) + m.button_pad_x * 2.0;
        let r = Rect::new(cx, y, w, m.tab_h);
        let is_active = i == active;
        if is_active {
            p.rounded_rect(r, m.radius_md, pal.card);
            p.border(r, m.radius_md, 1.0, pal.border);
            p.fill_rect(
                Rect::new(
                    cx + m.space_md,
                    y + m.tab_h - 3.0,
                    w - m.space_md * 2.0,
                    3.0,
                ),
                CRAB,
            );
        } else if r.contains(hover) {
            p.rounded_rect(r, m.radius_md, pal.chip);
        }
        text.draw_center(
            p,
            label,
            cx + w / 2.0,
            y + m.tab_h / 2.0 + text.scaled(13.5) * 0.36,
            13.5,
            if is_active { pal.ink } else { pal.muted },
            is_active,
        );
        hits.push(r, format!("tab:{i}"));
        cx += w + m.space_sm;
    }
    m.tab_h
}

/// Section heading inside a card.
pub fn heading(text: &Text, p: &mut Painter, label: &str, x: f32, y: f32, pal: &Pal) {
    let m = crate::density::metrics();
    let s = text.scaled(13.5);
    p.fill_rect(Rect::new(x, y - s * 0.82, 4.0, s * 1.12), CRAB);
    text.draw_bold(p, label, x + m.space_md, y, 13.5, pal.ink);
}

/// Tone for [`status_pill`].
#[derive(Clone, Copy, PartialEq)]
pub enum PillTone {
    /// Quiet chip fill, muted ink (identical to [`chip`]).
    Neutral,
    /// Crab-orange outline pill, bold (e.g. a "DEMO DATA" badge).
    Accent,
    Good,
    Warn,
    Danger,
}

/// A status pill at (`x`, `y`), 24px tall; returns its width so
/// callers can chain pills left to right. `Neutral` renders
/// exactly like [`chip`]; `Accent` matches the demo-data badge
/// Clipboard drew inline before this extraction.
pub fn status_pill(
    text: &Text,
    p: &mut Painter,
    label: &str,
    x: f32,
    y: f32,
    pal: &Pal,
    tone: PillTone,
) -> f32 {
    match tone {
        PillTone::Neutral => chip(text, p, label, x, y, pal),
        PillTone::Accent => {
            let m = crate::density::metrics();
            let w = text.width(label, 11.0) + m.button_pad_x * 1.5;
            let r = Rect::new(x, y, w, m.chip_h);
            p.rounded_rect(r, m.chip_h / 2.0, CRAB.with_alpha(36));
            p.border(r, m.chip_h / 2.0, 1.0, CRAB.with_alpha(140));
            text.draw_center(
                p,
                label,
                x + w / 2.0,
                y + m.chip_h / 2.0 + text.scaled(11.0) * 0.36,
                11.0,
                CRAB,
                true,
            );
            w
        }
        PillTone::Good | PillTone::Warn | PillTone::Danger => {
            let ink = match tone {
                PillTone::Good => pal.good,
                PillTone::Warn => pal.warn,
                _ => pal.danger,
            };
            let m = crate::density::metrics();
            let w = text.width(label, 11.0) + m.button_pad_x * 1.5;
            let r = Rect::new(x, y, w, m.chip_h);
            p.rounded_rect(r, m.chip_h / 2.0, ink.with_alpha(30));
            p.border(r, m.chip_h / 2.0, 1.0, ink.with_alpha(130));
            text.draw_center(
                p,
                label,
                x + w / 2.0,
                y + m.chip_h / 2.0 + text.scaled(11.0) * 0.36,
                11.0,
                ink,
                true,
            );
            w
        }
    }
}

/// Search field: rounded field, crab border when focused, query or
/// placeholder text starting at `text_inset` from the left edge
/// (room for a caller-drawn icon). Caller registers the hit rect.
/// Extracted pixel-identically from Crabby Clipboard's inline
/// search field (42px tall, 14.5px text).
#[allow(clippy::too_many_arguments)]
pub fn search_bar(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    query: &str,
    placeholder: &str,
    focused: bool,
    pal: &Pal,
    text_inset: f32,
) {
    let m = crate::density::metrics();
    p.rounded_rect(r, m.radius_md, pal.field);
    p.border(
        r,
        m.radius_md,
        if focused { 1.8 } else { 1.0 },
        if focused { CRAB } else { pal.border },
    );
    let shown = if query.is_empty() { placeholder } else { query };
    text.draw(
        p,
        &text.fit(shown, 14.5, r.width() - text_inset - m.button_pad_x),
        r.x() + text_inset,
        r.y() + r.height() / 2.0 + text.scaled(14.5) * 0.36,
        14.5,
        if query.is_empty() { pal.faint } else { pal.ink },
    );
}

/// Centered modal dialog rect, clamped inside the window with a
/// 16px margin.
pub fn dialog_rect(w: f32, h: f32, dw: f32, dh: f32) -> Rect {
    let dw = dw.min((w - 32.0).max(120.0));
    let dh = dh.min((h - 32.0).max(120.0));
    Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh)
}

/// Modal dialog: dim backdrop, then a fully opaque panel (the
/// Glass rule — dialogs carry reading material, so they never go
/// translucent), a [`heading`] title and wrapped body text.
/// Returns the dialog rect so the caller can place its buttons
/// and register hits; the caller owns dismissal behaviour.
#[allow(clippy::too_many_arguments)]
pub fn draw_dialog(
    text: &Text,
    p: &mut Painter,
    w: f32,
    h: f32,
    dw: f32,
    dh: f32,
    title: &str,
    body: &str,
    pal: &Pal,
) -> Rect {
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(120));
    let m = crate::density::metrics();
    let d = dialog_rect(w, h, dw, dh);
    p.shadow(
        d,
        m.radius_xl,
        Point::new(0.0, 6.0),
        18.0,
        Color::BLACK.with_alpha(70),
    );
    p.rounded_rect(d, m.radius_xl, pal.paper);
    p.border(d, m.radius_xl, 1.0, pal.border);
    heading(
        text,
        p,
        title,
        d.x() + m.card_pad,
        d.y() + m.card_pad + text.scaled(13.5),
        pal,
    );
    let lines = text.wrap(body, 13.5, d.width() - m.card_pad * 2.0, 8);
    for (i, line) in lines.iter().enumerate() {
        text.draw(
            p,
            line,
            d.x() + m.card_pad,
            d.y()
                + m.card_pad
                + text.scaled(13.5)
                + m.space_lg
                + i as f32 * text.scaled(13.5) * 1.45,
            13.5,
            pal.muted,
        );
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use render::Framebuffer;

    #[test]
    fn theme_parse_and_name_roundtrip() {
        for (s, k, name) in [
            ("light", ThemeKind::Light, "Light"),
            ("DARK", ThemeKind::Dark, "Dark"),
            ("Glass", ThemeKind::Glass, "Glass"),
        ] {
            assert_eq!(theme_from_str(s), Some(k));
            assert_eq!(theme_name(k), name);
        }
        assert_eq!(theme_from_str("sepia"), None);
    }

    #[test]
    fn glass_content_surfaces_stay_opaque() {
        let pal = palette(ThemeKind::Glass);
        // Paper (reading material) is opaque; chrome is not.
        assert_eq!(pal.paper.a, 255);
        assert!(pal.chrome.a < 255);
        for kind in [ThemeKind::Light, ThemeKind::Dark] {
            assert_eq!(palette(kind).chrome.a, 255);
        }
    }

    #[test]
    fn hits_topmost_wins() {
        let mut hits = Hits::default();
        hits.push(Rect::new(0.0, 0.0, 100.0, 100.0), "under");
        hits.push(Rect::new(10.0, 10.0, 20.0, 20.0), "over");
        assert_eq!(hits.hit(Point::new(15.0, 15.0)), Some("over"));
        assert_eq!(hits.hit(Point::new(50.0, 50.0)), Some("under"));
        assert_eq!(hits.hit(Point::new(500.0, 500.0)), None);
        hits.clear();
        assert_eq!(hits.hit(Point::new(15.0, 15.0)), None);
    }

    #[test]
    fn hits_clip_from_intersects_scrolled_hits() {
        let mut hits = Hits::default();
        hits.push(Rect::new(0.0, 0.0, 50.0, 50.0), "chrome");
        let mark = hits.mark();
        hits.push(Rect::new(0.0, 80.0, 50.0, 50.0), "card-partly");
        hits.push(Rect::new(0.0, 300.0, 50.0, 50.0), "card-hidden");
        hits.clip_from(mark, Rect::new(0.0, 0.0, 100.0, 100.0));
        // Pre-mark hits untouched; partly visible card clipped
        // to the view; fully hidden card dropped.
        assert_eq!(hits.hit(Point::new(10.0, 10.0)), Some("chrome"));
        assert_eq!(hits.hit(Point::new(10.0, 90.0)), Some("card-partly"));
        assert_eq!(hits.hit(Point::new(10.0, 110.0)), None);
        assert_eq!(hits.hit(Point::new(10.0, 310.0)), None);
    }

    #[test]
    fn button_padding_increased_and_density_aware() {
        let text = Text::load();
        let d = UiScaleSettings::default();
        let w = button_width(&text, "Save", 14.0, d);
        // 16px padding each side (was a 5px label clip).
        assert!((w - text.width("Save", 14.0) - 32.0).abs() < 0.01);
        let compact = UiScaleSettings::new(ui::Density::Compact, 100, 100);
        let spacious = UiScaleSettings::new(ui::Density::Spacious, 150, 100);
        assert!(button_width(&text, "Save", 14.0, compact) < w);
        assert!(button_width(&text, "Save", 14.0, spacious) > w);
        // Chip/tab geometry follows the global density sliders.
        let pal = palette(ThemeKind::Light);
        let mut fb = Framebuffer::new(640, 200);
        let mut p = Painter::new(&mut fb);
        let mut hits = Hits::default();
        crate::density::set_current(crate::UiDensity::preset("large").unwrap());
        let h = tab_strip(
            &text,
            &mut p,
            10.0,
            10.0,
            &["Files", "Settings"],
            0,
            &pal,
            Point::new(-1.0, -1.0),
            &mut hits,
        );
        assert!(h > 36.0, "large preset tab height {h}");
        assert!(chip(&text, &mut p, "Ready", 10.0, 90.0, &pal) > 60.0);
        crate::density::set_current(crate::UiDensity::default());
    }

    #[test]
    fn dialog_rect_centers_and_clamps() {
        let d = dialog_rect(800.0, 600.0, 400.0, 200.0);
        assert_eq!(
            (d.x(), d.y(), d.width(), d.height()),
            (200.0, 200.0, 400.0, 200.0)
        );
        let d = dialog_rect(300.0, 200.0, 900.0, 900.0);
        assert!(d.x() >= 0.0 && d.y() >= 0.0 && d.width() <= 300.0 && d.height() <= 200.0);
    }

    #[test]
    fn chrome_renders_all_themes() {
        // Title bar, search bar, pills and dialog paint non-blank
        // output in Light, Dark and Glass.
        let text = Text::load();
        for kind in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass] {
            let pal = palette(kind);
            let mut fb = Framebuffer::new(640, 400);
            {
                let mut p = Painter::new(&mut fb);
                let mut hits = Hits::default();
                draw_background(&mut p, 640.0, 400.0, kind, &pal);
                draw_titlebar(
                    &text,
                    &mut p,
                    640.0,
                    "Crabby Test",
                    "suite-ui",
                    kind,
                    &pal,
                    &mut hits,
                );
                search_bar(
                    &text,
                    &mut p,
                    Rect::new(20.0, 80.0, 360.0, 42.0),
                    "",
                    "Search",
                    true,
                    &pal,
                    46.0,
                );
                let mut x = 20.0;
                for tone in [
                    PillTone::Neutral,
                    PillTone::Accent,
                    PillTone::Good,
                    PillTone::Warn,
                    PillTone::Danger,
                ] {
                    x += status_pill(&text, &mut p, "Status", x, 140.0, &pal, tone) + 8.0;
                }
                draw_dialog(
                    &text,
                    &mut p,
                    640.0,
                    400.0,
                    380.0,
                    190.0,
                    "Confirm",
                    "Dialog body stays opaque in every theme.",
                    &pal,
                );
                draw_statusbar(&text, &mut p, 640.0, 400.0, "Ready", "suite-ui", kind, &pal);
                assert!(hits.hit(Point::new(600.0, 27.0)).is_some());
            }
            let painted = fb.pixels().iter().filter(|&&px| px != 0).count();
            assert!(painted > 640 * 400 / 2, "{kind:?} painted {painted}");
            // Dialog centre is opaque paper, even in Glass.
            let centre = fb.pixels()[200 * 640 + 320];
            assert_eq!(centre >> 24, 0xff, "{kind:?} dialog centre alpha");
        }
    }
}

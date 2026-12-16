//! Shared window chrome for Crabby suite apps: glyph-cached text,
//! the Crabby design system (harbor navy / crab orange / warm paper
//! / sea-teal info accent, layered Fluent-style materials: gradient
//! surfaces, hairline borders, top-light sheen, soft shadows) in
//! Light, Dark and Glass,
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
use ui::ThemeKind;

pub const CRAB: Color = Color::rgb(0xf0, 0x64, 0x23);
#[allow(dead_code)]
pub const NAVY: Color = Color::rgb(0x10, 0x24, 0x3e);
pub const TITLE_H: f32 = 54.0;
pub const STATUS_H: f32 = 30.0;

/// Typography scale (logical px). One scale for the whole suite so
/// apps stop inventing sizes: display > title > heading > body >
/// caption > micro. Bold is the weight axis (see `Text::draw_bold`).
pub mod type_scale {
    pub const DISPLAY: f32 = 34.0;
    pub const TITLE: f32 = 17.0;
    pub const SUBTITLE: f32 = 11.5;
    pub const HEADING: f32 = 13.5;
    pub const BODY: f32 = 13.0;
    pub const BODY_LG: f32 = 14.5;
    pub const CAPTION: f32 = 11.5;
    pub const MICRO: f32 = 11.0;
}

/// Corner-radius scale: controls < cards < dialogs.
pub mod radius {
    pub const CONTROL: f32 = 8.0;
    pub const CARD: f32 = 12.0;
    pub const DIALOG: f32 = 16.0;
    pub const PILL: f32 = 11.0;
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
/// Semantic palette. Consumers must draw from these tokens, never
/// hardcode hex: that is what lets one design-system change lift
/// every suite app at once. `*_top`/`*_bottom` pairs are the
/// gradient stops for layered material depth; the plain token is
/// the mid/flat equivalent for fills that cannot gradient.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct Pal {
    pub chrome: Color,
    pub chrome_top: Color,
    pub chrome_bottom: Color,
    pub sidebar: Color,
    pub sidebar_top: Color,
    pub sidebar_bottom: Color,
    pub bg: Color,
    pub bg_top: Color,
    pub bg_bottom: Color,
    pub card: Color,
    pub card_top: Color,
    pub card_sel: Color,
    pub paper: Color,
    pub ink: Color,
    pub muted: Color,
    pub faint: Color,
    pub border: Color,
    pub border_strong: Color,
    pub chip: Color,
    pub field: Color,
    pub key: Color,
    pub key_op: Color,
    pub hover: Color,
    pub pressed: Color,
    /// Primary-action fill (deepened crab so white bold text meets
    /// WCAG AA; brand `CRAB` itself is for marks/decoration).
    pub accent: Color,
    pub accent_top: Color,
    pub accent_soft: Color,
    pub on_accent: Color,
    /// Sea-teal secondary accent (info, links, focus in charts).
    pub info: Color,
    pub on_chrome: Color,
    pub on_chrome_muted: Color,
    pub good: Color,
    pub warn: Color,
    pub danger: Color,
}

pub fn palette(kind: ThemeKind) -> Pal {
    match kind {
        ThemeKind::Light => Pal {
            chrome: hex(0x122a47),
            chrome_top: hex(0x1a3a5f),
            chrome_bottom: hex(0x0d2038),
            sidebar: hex(0x16304f),
            sidebar_top: hex(0x1d4066),
            sidebar_bottom: hex(0x10263f),
            bg: hex(0xf2ecdf),
            bg_top: hex(0xf8f3e8),
            bg_bottom: hex(0xe9dfca),
            card: hex(0xffffff),
            card_top: hex(0xffffff),
            card_sel: hex(0xffe3d1),
            paper: hex(0xfffdf6),
            ink: hex(0x17263a),
            muted: hex(0x4f6076),
            faint: hex(0x75859a),
            border: hex(0xddd2bc),
            border_strong: hex(0xc4b48f),
            chip: hex(0xefe5d2),
            field: hex(0xffffff),
            key: hex(0xffffff),
            key_op: hex(0xf3ead9),
            hover: hex(0xf7efe0),
            pressed: hex(0xece0c9),
            accent: hex(0xb93f0c),
            accent_top: hex(0xe85a1e),
            accent_soft: hex(0xffe3d1),
            on_accent: Color::WHITE,
            info: hex(0x0e7c86),
            on_chrome: hex(0xf2f6fb),
            on_chrome_muted: hex(0xb9c9dc),
            good: hex(0x177245),
            warn: hex(0x9a5b00),
            danger: hex(0xb3261e),
        },
        ThemeKind::Dark => Pal {
            chrome: hex(0x0d1e33),
            chrome_top: hex(0x16304f),
            chrome_bottom: hex(0x081527),
            sidebar: hex(0x11273f),
            sidebar_top: hex(0x183453),
            sidebar_bottom: hex(0x0c1d31),
            bg: hex(0x12253d),
            bg_top: hex(0x17304e),
            bg_bottom: hex(0x0a1829),
            card: hex(0x1c334f),
            card_top: hex(0x24405f),
            card_sel: hex(0x2e4a6e),
            paper: hex(0x142a44),
            ink: hex(0xeef3fa),
            muted: hex(0xb3c2d4),
            faint: hex(0x8498af),
            border: hex(0x2e4a6c),
            border_strong: hex(0x40648c),
            chip: hex(0x213a57),
            field: hex(0x0f2239),
            key: hex(0x213a57),
            key_op: hex(0x182f49),
            hover: hex(0x274463),
            pressed: hex(0x1a3049),
            accent: hex(0xb93f0c),
            accent_top: hex(0xe85a1e),
            accent_soft: CRAB.with_alpha(52),
            on_accent: Color::WHITE,
            info: hex(0x3ec6d4),
            on_chrome: hex(0xf2f6fb),
            on_chrome_muted: hex(0xaec2d8),
            good: hex(0x4cc38a),
            warn: hex(0xe8a33d),
            danger: hex(0xf0857a),
        },
        ThemeKind::Glass => Pal {
            chrome: Color::rgb(0x16, 0x30, 0x4f).with_alpha(168),
            chrome_top: Color::rgb(0x22, 0x42, 0x68).with_alpha(178),
            chrome_bottom: Color::rgb(0x0e, 0x22, 0x3c).with_alpha(168),
            sidebar: Color::rgb(0x14, 0x2c, 0x4c).with_alpha(152),
            sidebar_top: Color::rgb(0x1e, 0x3d, 0x63).with_alpha(160),
            sidebar_bottom: Color::rgb(0x0d, 0x20, 0x38).with_alpha(152),
            bg: Color::rgb(0x1a, 0x34, 0x56).with_alpha(120),
            bg_top: hex(0x21456e),
            bg_bottom: hex(0x081426),
            card: Color::WHITE.with_alpha(30),
            card_top: Color::WHITE.with_alpha(44),
            card_sel: CRAB.with_alpha(84),
            paper: hex(0x162c47), // opaque: content never bleeds through
            ink: hex(0xf2f6fb),
            muted: hex(0xc9d8e8),
            faint: hex(0x9db2c8),
            border: Color::WHITE.with_alpha(64),
            border_strong: Color::WHITE.with_alpha(110),
            chip: Color::WHITE.with_alpha(36),
            field: Color::WHITE.with_alpha(34),
            key: Color::WHITE.with_alpha(38),
            key_op: Color::WHITE.with_alpha(22),
            hover: Color::WHITE.with_alpha(52),
            pressed: Color::WHITE.with_alpha(24),
            accent: hex(0xb93f0c),
            accent_top: hex(0xe85a1e),
            accent_soft: CRAB.with_alpha(64),
            on_accent: Color::WHITE,
            info: hex(0x4fd8e4),
            on_chrome: hex(0xf2f6fb),
            on_chrome_muted: hex(0xc4d4e6),
            good: hex(0x5fd39b),
            warn: hex(0xf0b35e),
            danger: hex(0xff9585),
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
/// Window backdrop: a vertical material gradient in every theme
/// (warm paper in Light, harbor navy in Dark) with two soft color
/// orbs for Mica-like depth. Glass gets the full wallpaper: deeper
/// gradient plus crab / sea-green / harbor-blue orbs that the
/// translucent chrome then frosts over.
/// Soft radial glow: concentric discs with falling alpha, so the
/// edge feathers instead of reading as a hard circle (painter has
/// no radial gradient primitive).
fn soft_orb(p: &mut Painter, c: Point, r: f32, color: Color) {
    for i in (1..=5).rev() {
        let t = i as f32 / 5.0;
        p.circle(c, r * t, color.scale_alpha(0.16 + 0.20 * (1.0 - t)));
    }
}

pub fn draw_background(p: &mut Painter, w: f32, h: f32, kind: ThemeKind, pal: &Pal) {
    p.rounded_rect_gradient(Rect::new(0.0, 0.0, w, h), 0.0, pal.bg_top, pal.bg_bottom);
    match kind {
        ThemeKind::Glass => {
            soft_orb(p, Point::new(w - 120.0, 40.0), 230.0, CRAB.with_alpha(120));
            soft_orb(
                p,
                Point::new(90.0, h - 20.0),
                260.0,
                Color::rgb(0x14, 0xb8, 0xa6).with_alpha(104),
            );
            soft_orb(
                p,
                Point::new(w * 0.52, h + 80.0),
                300.0,
                Color::rgb(0x2e, 0x6f, 0xb8).with_alpha(100),
            );
            soft_orb(
                p,
                Point::new(w * 0.18, -60.0),
                190.0,
                Color::rgb(0x7a, 0x4f, 0xb8).with_alpha(76),
            );
        }
        ThemeKind::Light => {
            soft_orb(p, Point::new(w - 80.0, -40.0), 260.0, CRAB.with_alpha(42));
            soft_orb(
                p,
                Point::new(40.0, h + 30.0),
                280.0,
                Color::rgb(0x14, 0xb8, 0xa6).with_alpha(36),
            );
        }
        ThemeKind::Dark => {
            soft_orb(p, Point::new(w - 80.0, -40.0), 260.0, CRAB.with_alpha(54));
            soft_orb(
                p,
                Point::new(40.0, h + 30.0),
                280.0,
                Color::rgb(0x14, 0xb8, 0xa6).with_alpha(46),
            );
        }
    }
}

/// Flat chrome panel (sidebar / toolbar band). In Glass it frosts;
/// otherwise a top-light sheen line keeps it from reading flat.
pub fn panel(p: &mut Painter, r: Rect, fill: Color, glass: bool) {
    if glass {
        p.glass_panel(r, 0.0, fill, 7.0);
    } else {
        // Derive a top-lit gradient from the flat token so every
        // existing sidebar/toolbar call gains material depth.
        p.rounded_rect_gradient(
            r,
            0.0,
            fill.lerp(Color::WHITE, 0.07),
            fill.lerp(Color::BLACK, 0.07),
        );
        p.fill_rect(
            Rect::new(r.x(), r.y(), r.width(), 1.0),
            Color::WHITE.with_alpha(26),
        );
    }
}

/// Gradient variant of [`panel`] for sidebars/title bands.
pub fn panel_gradient(p: &mut Painter, r: Rect, top: Color, bottom: Color, glass: bool) {
    if glass {
        p.glass_panel(r, 0.0, top, 7.0);
    } else {
        p.rounded_rect_gradient(r, 0.0, top, bottom);
        p.fill_rect(
            Rect::new(r.x(), r.y(), r.width(), 1.0),
            Color::WHITE.with_alpha(30),
        );
    }
}

/// Layered card: soft shadow, gradient surface, hairline border
/// and a 1px top-light highlight. Glass cards frost instead and
/// keep a brighter rim so they separate from the wallpaper.
pub fn card(p: &mut Painter, r: Rect, pal: &Pal, glass: bool) {
    let rad = radius::CARD;
    if glass {
        p.shadow(
            r,
            rad,
            Point::new(0.0, 3.0),
            10.0,
            Color::BLACK.with_alpha(46),
        );
        p.glass_panel(r, rad, pal.card, 7.0);
        p.border(r, rad, 1.0, pal.border);
    } else {
        p.shadow(
            r,
            rad,
            Point::new(0.0, 3.0),
            10.0,
            Color::BLACK.with_alpha(26),
        );
        p.rounded_rect_gradient(r, rad, pal.card_top, pal.card);
        p.border(r, rad, 1.0, pal.border);
        p.fill_rect(
            Rect::new(
                r.x() + rad,
                r.y() + 1.0,
                (r.width() - rad * 2.0).max(0.0),
                1.0,
            ),
            Color::WHITE.with_alpha(90),
        );
    }
}

/// Selected card/row surface: accent-soft fill, accent border and
/// a left accent bar (the suite's selection language).
pub fn card_selected(p: &mut Painter, r: Rect, pal: &Pal, glass: bool) {
    let rad = radius::CARD;
    if glass {
        p.glass_panel(r, rad, pal.card_sel, 7.0);
    } else {
        p.shadow(
            r,
            rad,
            Point::new(0.0, 3.0),
            10.0,
            Color::BLACK.with_alpha(26),
        );
        p.rounded_rect_gradient(r, rad, pal.card_sel, pal.accent_soft);
    }
    p.border(r, rad, 1.4, CRAB);
    p.rounded_rect(
        Rect::new(r.x() + 5.0, r.y() + 9.0, 3.5, (r.height() - 18.0).max(4.0)),
        1.75,
        CRAB,
    );
}

/// One list row surface (navigation / file / message lists):
/// quiet at rest, `hover` fill under the pointer, accent-soft
/// with left bar when selected.
pub fn list_row(p: &mut Painter, r: Rect, pal: &Pal, hover: bool, selected: bool) {
    let rad = radius::CONTROL;
    if selected {
        p.rounded_rect(r, rad, pal.accent_soft);
        p.rounded_rect(
            Rect::new(r.x() + 3.0, r.y() + 6.0, 3.5, (r.height() - 12.0).max(4.0)),
            1.75,
            CRAB,
        );
    } else if hover {
        p.rounded_rect(r, rad, pal.hover);
    }
}

/// Slim overlay-style scrollbar thumb on a faint track. `frac` is
/// the visible fraction (0..=1), `pos` the scroll position of the
/// thumb start as a fraction of the scrollable range. Draws
/// nothing when everything fits.
pub fn draw_scrollbar(
    p: &mut Painter,
    track: Rect,
    pal: &Pal,
    frac: f32,
    pos: f32,
    vertical: bool,
) {
    if frac >= 1.0 {
        return;
    }
    let frac = frac.clamp(0.05, 1.0);
    let pos = pos.clamp(0.0, 1.0);
    p.rounded_rect(track, 3.0, pal.chip);
    let thumb = if vertical {
        let th = (track.height() * frac).max(28.0);
        Rect::new(
            track.x() + 1.0,
            track.y() + (track.height() - th) * pos,
            track.width() - 2.0,
            th,
        )
    } else {
        let tw = (track.width() * frac).max(28.0);
        Rect::new(
            track.x() + (track.width() - tw) * pos,
            track.y() + 1.0,
            tw,
            track.height() - 2.0,
        )
    };
    p.rounded_rect(thumb, 3.0, pal.faint.with_alpha(190));
}

/// Window caption controls (minimize / maximize / close) for
/// shells and window managers that own the window frame; hit ids
/// `window:minimize|maximize|close`. Suite apps do NOT draw these
/// in their title bar — the host OS/WM owns caption buttons, and
/// drawing inert copies would be fake functionality. `hover` is
/// the pointer position; close hovers danger-red, Windows-style.
pub fn draw_window_controls(
    p: &mut Painter,
    right: f32,
    y: f32,
    pal: &Pal,
    hover: Point,
    hits: &mut Hits,
) {
    let (bw, bh) = (46.0, 32.0);
    let ids = ["window:minimize", "window:maximize", "window:close"];
    for (i, id) in ids.iter().enumerate() {
        let r = Rect::new(right - bw * (3 - i) as f32, y, bw, bh);
        let hov = r.contains(hover);
        if hov {
            p.rounded_rect(r, 6.0, if i == 2 { pal.danger } else { pal.hover });
        }
        let ink = if hov && i == 2 {
            Color::WHITE
        } else {
            pal.on_chrome
        };
        let (cx, cy) = (r.x() + bw / 2.0, r.y() + bh / 2.0);
        match i {
            0 => p.line(
                Point::new(cx - 6.0, cy + 3.0),
                Point::new(cx + 6.0, cy + 3.0),
                1.4,
                ink,
            ),
            1 => p.border(Rect::new(cx - 5.5, cy - 5.5, 11.0, 11.0), 2.0, 1.4, ink),
            _ => {
                p.line(
                    Point::new(cx - 5.0, cy - 5.0),
                    Point::new(cx + 5.0, cy + 5.0),
                    1.4,
                    ink,
                );
                p.line(
                    Point::new(cx + 5.0, cy - 5.0),
                    Point::new(cx - 5.0, cy + 5.0),
                    1.4,
                    ink,
                );
            }
        }
        hits.push(r, *id);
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

/// Title bar: gradient harbor-navy chrome (frosted in Glass), the
/// crab mark on a gradient accent app-icon tile, app title +
/// subtitle, and a segmented Light/Dark/Glass switcher on the
/// right (hit ids `theme:light|dark|glass`). A soft shadow and a
/// 1px accent hairline separate chrome from content. Caption
/// buttons belong to the host OS/WM (see [`draw_window_controls`]).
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
    panel_gradient(
        p,
        Rect::new(0.0, 0.0, w, TITLE_H),
        pal.chrome_top,
        pal.chrome_bottom,
        glass,
    );
    p.shadow(
        Rect::new(0.0, TITLE_H - 4.0, w, 4.0),
        0.0,
        Point::new(0.0, 3.0),
        6.0,
        Color::BLACK.with_alpha(38),
    );
    p.fill_rect(Rect::new(0.0, TITLE_H - 1.0, w, 1.0), CRAB.with_alpha(210));
    // App-icon tile: gradient accent rounded square, white crab.
    let tile = Rect::new(14.0, 11.0, 32.0, 32.0);
    p.shadow(
        tile,
        9.0,
        Point::new(0.0, 2.0),
        5.0,
        Color::BLACK.with_alpha(70),
    );
    p.rounded_rect_gradient(tile, 9.0, pal.accent_top, pal.accent);
    p.border(tile, 9.0, 1.0, Color::WHITE.with_alpha(70));
    crab_mark(p, Point::new(30.0, TITLE_H / 2.0 + 1.0), 10.5, Color::WHITE);
    let title_fit = text.fit(title, type_scale::TITLE, (w - 290.0).max(80.0));
    text.draw_bold(p, &title_fit, 58.0, 26.0, type_scale::TITLE, pal.on_chrome);
    let sub_fit = text.fit(subtitle, type_scale::SUBTITLE, (w - 290.0).max(80.0));
    text.draw(
        p,
        &sub_fit,
        58.0,
        44.0,
        type_scale::SUBTITLE,
        pal.on_chrome_muted,
    );
    // Segmented theme switcher: one track, raised active segment.
    let labels = [
        ("Light", ThemeKind::Light),
        ("Dark", ThemeKind::Dark),
        ("Glass", ThemeKind::Glass),
    ];
    let bw = 62.0;
    let track = Rect::new(w - 14.0 - bw * 3.0 - 8.0, 12.0, bw * 3.0 + 8.0, 30.0);
    p.rounded_rect(track, 9.0, Color::BLACK.with_alpha(52));
    p.border(track, 9.0, 1.0, Color::WHITE.with_alpha(48));
    let mut x = track.x() + 4.0;
    for (label, k) in labels {
        let r = Rect::new(x, 15.0, bw, 24.0);
        let active = k == kind;
        if active {
            p.shadow(
                r,
                7.0,
                Point::new(0.0, 1.5),
                4.0,
                Color::BLACK.with_alpha(80),
            );
            p.rounded_rect_gradient(r, 7.0, pal.accent_top, pal.accent);
            p.border(r, 7.0, 1.0, Color::WHITE.with_alpha(60));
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
                pal.on_chrome_muted
            },
            active,
        );
        hits.push(r, format!("theme:{}", label.to_ascii_lowercase()));
        x += bw;
    }
}

/// Status bar: opaque gradient navy in every theme (even Glass —
/// status text is reading material), accent hairline on top, a
/// small accent status dot before the left message.
#[allow(clippy::too_many_arguments)]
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
    let (top, bottom) = if kind == ThemeKind::Glass {
        (hex(0x16304f), hex(0x0b1c30))
    } else {
        (pal.chrome_top, pal.chrome_bottom)
    };
    p.rounded_rect_gradient(Rect::new(0.0, h - STATUS_H, w, STATUS_H), 0.0, top, bottom);
    p.fill_rect(Rect::new(0.0, h - STATUS_H, w, 1.0), CRAB.with_alpha(160));
    p.circle(Point::new(17.0, h - STATUS_H / 2.0), 3.5, CRAB);
    let right_w = text.width(right, 12.0);
    let left_fit = text.fit(left, 12.0, (w - right_w - 60.0).max(60.0));
    text.draw(
        p,
        &left_fit,
        28.0,
        h - 10.0,
        12.0,
        Color::WHITE.with_alpha(228),
    );
    text.draw_right(
        p,
        right,
        w - 14.0,
        h - 10.0,
        12.0,
        Color::WHITE.with_alpha(175),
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

/// Interaction state for [`button_ex`]. `button` covers the common
/// hover-only case; apps with keyboard focus / press tracking use
/// the full state so focus rings and pressed depth render.
#[derive(Clone, Copy, Default)]
pub struct BtnState {
    pub hover: bool,
    pub pressed: bool,
    pub focused: bool,
}

/// A rounded button; returns nothing, caller registers the hit.
/// Layered material: gradient fill, hairline border, darker bottom
/// edge; Accent is the primary action (gradient crab, white bold,
/// soft shadow, lifts on hover).
#[allow(clippy::too_many_arguments)]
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
    button_ex(
        text,
        p,
        r,
        label,
        style,
        pal,
        BtnState {
            hover,
            ..Default::default()
        },
        size,
    )
}

/// [`button`] with pressed/focused states.
#[allow(clippy::too_many_arguments)]
pub fn button_ex(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    label: &str,
    style: Btn,
    pal: &Pal,
    state: BtnState,
    size: f32,
) {
    let rad = radius::CONTROL;
    let hover = state.hover && style != Btn::Disabled;
    let (top, bottom, ink, bold, border) = match style {
        Btn::Normal => {
            let base = if state.pressed {
                pal.pressed
            } else if hover {
                pal.hover
            } else {
                pal.key
            };
            (
                base,
                base.lerp(pal.ink, 0.05),
                pal.ink,
                false,
                Some(pal.border),
            )
        }
        Btn::Op => {
            let base = if state.pressed {
                pal.pressed
            } else if hover {
                pal.card_sel
            } else {
                pal.key_op
            };
            (
                base,
                base.lerp(pal.ink, 0.05),
                pal.ink,
                false,
                Some(pal.border),
            )
        }
        Btn::Accent => {
            let (t, b) = if state.pressed {
                (pal.accent, pal.accent.lerp(Color::BLACK, 0.12))
            } else if hover {
                (
                    pal.accent_top.lerp(Color::WHITE, 0.10),
                    pal.accent.lerp(Color::WHITE, 0.06),
                )
            } else {
                (pal.accent_top, pal.accent.lerp(pal.accent_top, 0.30))
            };
            (
                t,
                b,
                pal.on_accent,
                true,
                Some(pal.accent.lerp(Color::BLACK, 0.18)),
            )
        }
        Btn::Ghost => (
            if state.pressed {
                pal.pressed
            } else if hover {
                pal.chip
            } else {
                Color::TRANSPARENT
            },
            if state.pressed {
                pal.pressed
            } else if hover {
                pal.chip
            } else {
                Color::TRANSPARENT
            },
            if hover { pal.ink } else { pal.muted },
            false,
            None,
        ),
        Btn::Danger => {
            let a = if state.pressed {
                64
            } else if hover {
                46
            } else {
                30
            };
            (
                pal.danger.with_alpha(a),
                pal.danger.with_alpha(a),
                pal.danger,
                false,
                Some(pal.danger.with_alpha(120)),
            )
        }
        Btn::Selected => (pal.card_sel, pal.accent_soft, pal.ink, true, Some(CRAB)),
        Btn::Disabled => (
            pal.key.with_alpha(110),
            pal.key.with_alpha(110),
            pal.faint,
            false,
            Some(pal.border.with_alpha(120)),
        ),
    };
    if style == Btn::Accent && !state.pressed {
        p.shadow(
            r,
            rad,
            Point::new(0.0, if hover { 3.0 } else { 2.0 }),
            6.0,
            CRAB.with_alpha(64),
        );
    }
    if top.a > 0 {
        p.rounded_rect_gradient(r, rad, top, bottom);
    }
    if let Some(bc) = border {
        p.border(r, rad, if style == Btn::Selected { 1.5 } else { 1.0 }, bc);
    }
    if state.focused && style != Btn::Disabled {
        // Focus ring outside the border, accent, never clipped by fill.
        p.border(r.inflate(2.5), rad + 2.5, 2.0, CRAB.with_alpha(220));
    }
    let label = text.fit(label, size, r.width() - 10.0);
    text.draw_center(
        p,
        &label,
        r.x() + r.width() / 2.0,
        r.y() + r.height() / 2.0 + size * 0.36 + if state.pressed { 0.7 } else { 0.0 },
        size,
        ink,
        bold,
    );
}

#[allow(dead_code)]
pub fn chip(text: &Text, p: &mut Painter, label: &str, x: f32, y: f32, pal: &Pal) -> f32 {
    let w = text.width(label, type_scale::CAPTION) + 18.0;
    let r = Rect::new(x, y, w, 22.0);
    p.rounded_rect(r, radius::PILL, pal.chip);
    p.border(r, radius::PILL, 1.0, pal.border);
    text.draw(p, label, x + 9.0, y + 15.5, type_scale::CAPTION, pal.muted);
    w
}

/// A tab strip; hit ids are `tab:<index>`. Returns strip height
/// used. Active tab is a raised card with a rounded accent
/// underline pill; inactive tabs are quiet text with hover fill.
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
    let mut cx = x;
    for (i, label) in tabs.iter().enumerate() {
        let w = text.width(label, 13.5) + 30.0;
        let r = Rect::new(cx, y, w, 34.0);
        let is_active = i == active;
        if is_active {
            p.shadow(
                r,
                9.0,
                Point::new(0.0, 2.0),
                5.0,
                Color::BLACK.with_alpha(24),
            );
            p.rounded_rect_gradient(r, 9.0, pal.card_top, pal.card);
            p.border(r, 9.0, 1.0, pal.border);
            p.rounded_rect(Rect::new(cx + 12.0, y + 28.5, w - 24.0, 3.5), 1.75, CRAB);
        } else if r.contains(hover) {
            p.rounded_rect(r, 9.0, pal.hover);
        }
        text.draw_center(
            p,
            label,
            cx + w / 2.0,
            y + 22.0,
            13.5,
            if is_active { pal.ink } else { pal.muted },
            is_active,
        );
        hits.push(r, format!("tab:{i}"));
        cx += w + 6.0;
    }
    34.0
}

/// Section heading inside a card: rounded gradient accent bar.
pub fn heading(text: &Text, p: &mut Painter, label: &str, x: f32, y: f32, pal: &Pal) {
    p.rounded_rect_gradient(
        Rect::new(x, y - 11.5, 4.0, 16.0),
        2.0,
        pal.accent_top,
        pal.accent,
    );
    text.draw_bold(p, label, x + 12.0, y, type_scale::HEADING, pal.ink);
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

/// A status pill at (`x`, `y`), 22px tall; returns its width so
/// callers can chain pills left to right. Semantic tones carry a
/// status dot; `Neutral` is a bordered quiet chip.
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
        PillTone::Accent | PillTone::Good | PillTone::Warn | PillTone::Danger => {
            let ink = match tone {
                PillTone::Accent => CRAB,
                PillTone::Good => pal.good,
                PillTone::Warn => pal.warn,
                _ => pal.danger,
            };
            // Accent text darkens on light surfaces for contrast;
            // semantic inks are already theme-tuned.
            let text_ink = if tone == PillTone::Accent && pal.paper.luminance() > 0.6 {
                pal.accent
            } else {
                ink
            };
            let w = text.width(label, type_scale::MICRO) + 30.0;
            let r = Rect::new(x, y, w, 22.0);
            p.rounded_rect(r, radius::PILL, ink.with_alpha(30));
            p.border(r, radius::PILL, 1.0, ink.with_alpha(140));
            p.circle(Point::new(x + 11.0, y + 11.0), 3.2, ink);
            text.draw_bold(p, label, x + 19.0, y + 15.0, type_scale::MICRO, text_ink);
            w
        }
    }
}

/// Search field: sunken rounded field (top inner shade), accent
/// focus ring with soft glow when focused, query or placeholder
/// text starting at `text_inset` from the left edge (room for a
/// caller-drawn icon). Caller registers the hit rect.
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
    if focused {
        p.border(r.inflate(2.5), 12.5, 2.0, CRAB.with_alpha(90));
    }
    p.rounded_rect_gradient(r, 10.0, pal.field.lerp(pal.ink, 0.04), pal.field);
    p.border(
        r,
        10.0,
        if focused { 1.8 } else { 1.0 },
        if focused { CRAB } else { pal.border },
    );
    let shown = if query.is_empty() { placeholder } else { query };
    text.draw(
        p,
        &text.fit(shown, type_scale::BODY_LG, r.width() - text_inset - 24.0),
        r.x() + text_inset,
        r.y() + r.height() / 2.0 + 6.0,
        type_scale::BODY_LG,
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

/// Modal dialog: dim backdrop, then a fully opaque layered panel
/// (the Glass rule — dialogs carry reading material, so they never
/// go translucent), a [`heading`] title and wrapped body text.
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
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(138));
    let d = dialog_rect(w, h, dw, dh);
    p.shadow(
        d,
        radius::DIALOG,
        Point::new(0.0, 10.0),
        26.0,
        Color::BLACK.with_alpha(90),
    );
    let top = if pal.card_top.a < 255 {
        pal.paper.lerp(Color::WHITE, 0.07)
    } else {
        pal.card_top
    };
    p.rounded_rect_gradient(d, radius::DIALOG, top, pal.paper);
    p.border(d, radius::DIALOG, 1.0, pal.border_strong);
    p.fill_rect(
        Rect::new(
            d.x() + radius::DIALOG,
            d.y() + 1.0,
            (d.width() - radius::DIALOG * 2.0).max(0.0),
            1.0,
        ),
        Color::WHITE.with_alpha(100),
    );
    heading(text, p, title, d.x() + 22.0, d.y() + 36.0, pal);
    let lines = text.wrap(body, 13.5, d.width() - 44.0, 8);
    for (i, line) in lines.iter().enumerate() {
        text.draw(
            p,
            line,
            d.x() + 22.0,
            d.y() + 64.0 + i as f32 * 20.0,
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
    #[test]
    fn palette_text_contrast_meets_aa() {
        for kind in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass] {
            let pal = palette(kind);
            // Reading text on opaque content surfaces.
            assert!(
                pal.ink.contrast_ratio(pal.paper) >= 4.5,
                "{kind:?} ink/paper {}",
                pal.ink.contrast_ratio(pal.paper)
            );
            assert!(
                pal.muted.contrast_ratio(pal.paper) >= 4.5,
                "{kind:?} muted/paper {}",
                pal.muted.contrast_ratio(pal.paper)
            );
            // Primary button + title bar text.
            assert!(
                pal.on_accent.contrast_ratio(pal.accent) >= 4.5,
                "{kind:?} on_accent/accent {}",
                pal.on_accent.contrast_ratio(pal.accent)
            );
            let chrome = pal.chrome.blend_over(pal.bg_bottom);
            assert!(
                pal.on_chrome.contrast_ratio(chrome) >= 4.5,
                "{kind:?} on_chrome/chrome {}",
                pal.on_chrome.contrast_ratio(chrome)
            );
            assert!(
                pal.on_chrome_muted.contrast_ratio(chrome) >= 4.5,
                "{kind:?} on_chrome_muted/chrome {}",
                pal.on_chrome_muted.contrast_ratio(chrome)
            );
            // Semantic inks readable on paper.
            for (name, c) in [
                ("good", pal.good),
                ("warn", pal.warn),
                ("danger", pal.danger),
                ("info", pal.info),
            ] {
                assert!(
                    c.contrast_ratio(pal.paper) >= 3.0,
                    "{kind:?} {name}/paper {}",
                    c.contrast_ratio(pal.paper)
                );
            }
        }
    }

    #[test]
    fn design_system_components_render_and_hit() {
        let text = Text::load();
        for kind in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass] {
            let pal = palette(kind);
            let mut fb = Framebuffer::new(640, 420);
            let mut hits = Hits::default();
            {
                let mut p = Painter::new(&mut fb);
                draw_background(&mut p, 640.0, 420.0, kind, &pal);
                card(
                    &mut p,
                    Rect::new(20.0, 20.0, 280.0, 120.0),
                    &pal,
                    kind == ThemeKind::Glass,
                );
                card_selected(
                    &mut p,
                    Rect::new(320.0, 20.0, 280.0, 120.0),
                    &pal,
                    kind == ThemeKind::Glass,
                );
                list_row(
                    &mut p,
                    Rect::new(20.0, 160.0, 280.0, 36.0),
                    &pal,
                    true,
                    false,
                );
                list_row(
                    &mut p,
                    Rect::new(20.0, 200.0, 280.0, 36.0),
                    &pal,
                    false,
                    true,
                );
                for (i, style) in [
                    Btn::Normal,
                    Btn::Accent,
                    Btn::Ghost,
                    Btn::Danger,
                    Btn::Selected,
                    Btn::Disabled,
                ]
                .iter()
                .enumerate()
                {
                    button_ex(
                        &text,
                        &mut p,
                        Rect::new(320.0, 160.0 + i as f32 * 40.0, 150.0, 32.0),
                        "Button",
                        *style,
                        &pal,
                        BtnState {
                            hover: i % 2 == 0,
                            pressed: i == 1,
                            focused: i == 2,
                        },
                        13.0,
                    );
                }
                draw_scrollbar(
                    &mut p,
                    Rect::new(612.0, 20.0, 8.0, 300.0),
                    &pal,
                    0.4,
                    0.5,
                    true,
                );
                draw_window_controls(&mut p, 640.0, 0.0, &pal, Point::new(630.0, 16.0), &mut hits);
            }
            assert_eq!(hits.hit(Point::new(630.0, 16.0)), Some("window:close"));
            assert_eq!(hits.hit(Point::new(530.0, 16.0)), Some("window:minimize"));
            let painted = fb.pixels().iter().filter(|&&px| px != 0).count();
            assert!(painted > 640 * 420 / 2, "{kind:?} painted {painted}");
        }
    }
}

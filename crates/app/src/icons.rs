//! Vector icons drawn with the painter (no icon font, no emoji).
//!
//! File icons follow the Windows Explorer visual language: a yellow
//! folder with a tab and a lighter front face; documents are white
//! pages with a folded corner and a colored type band/glyph. UI
//! glyphs are simple stroked paths (chevrons, arrows, gear, star)
//! so chrome never shows crude text characters like `<`, `^`, `R`.

use crabby_core::Kind;
use foundation::{Color, Point, Rect};
use render::Painter;
use ui::Theme;

fn pt(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

/// Folder: back plate with tab, front face slightly lower/lighter.
pub fn folder(p: &mut Painter, r: Rect, _theme: &Theme) {
    let (x, y, w, h) = (r.left(), r.top(), r.width(), r.height());
    let back = Color::rgb(0xe8, 0xa8, 0x13);
    let front_top = Color::rgb(0xff, 0xc9, 0x3d);
    let front_bot = Color::rgb(0xf7, 0xb9, 0x2e);
    // Back plate + tab.
    p.polygon(
        &[
            pt(x + w * 0.04, y + h * 0.22),
            pt(x + w * 0.04, y + h * 0.14),
            pt(x + w * 0.42, y + h * 0.14),
            pt(x + w * 0.52, y + h * 0.26),
            pt(x + w * 0.96, y + h * 0.26),
            pt(x + w * 0.96, y + h * 0.88),
            pt(x + w * 0.04, y + h * 0.88),
        ],
        back,
    );
    // Paper sheet peeking out of the folder mouth.
    p.polygon(
        &[
            pt(x + w * 0.16, y + h * 0.30),
            pt(x + w * 0.16, y + h * 0.20),
            pt(x + w * 0.78, y + h * 0.20),
            pt(x + w * 0.78, y + h * 0.30),
        ],
        Color::rgb(0xff, 0xff, 0xff),
    );
    p.polygon(
        &[
            pt(x + w * 0.16, y + h * 0.30),
            pt(x + w * 0.16, y + h * 0.20),
            pt(x + w * 0.30, y + h * 0.20),
            pt(x + w * 0.30, y + h * 0.30),
        ],
        Color::rgb(0xe8, 0xee, 0xf5),
    );
    // Front face (trapezoid, top edge slants like an open folder).
    let front = Rect::new(x + w * 0.02, y + h * 0.34, w * 0.96, h * 0.56);
    p.polygon(
        &[
            pt(front.left(), front.top() + h * 0.06),
            pt(front.right(), front.top()),
            pt(front.right() - w * 0.04, front.bottom()),
            pt(front.left() + w * 0.04, front.bottom()),
        ],
        front_bot,
    );
    p.polygon(
        &[
            pt(front.left(), front.top() + h * 0.06),
            pt(front.right(), front.top()),
            pt(front.right() - w * 0.02, front.top() + h * 0.14),
            pt(front.left() + w * 0.02, front.top() + h * 0.20),
        ],
        front_top,
    );
    // Bottom shade strip grounds the icon (Explorer folders have a
    // darker base edge rather than one flat yellow slab).
    p.polygon(
        &[
            pt(front.left() + w * 0.035, front.bottom() - h * 0.07),
            pt(front.right() - w * 0.035, front.bottom() - h * 0.07),
            pt(front.right() - w * 0.04, front.bottom()),
            pt(front.left() + w * 0.04, front.bottom()),
        ],
        Color::rgb(0xd9, 0x8f, 0x0e),
    );
}

/// Known-folder / place icon: a small colored tile with a white
/// pictogram, the way Explorer tints Desktop/Downloads/etc. so the
/// navigation pane scans by color, not just by label.
pub fn place(p: &mut Painter, r: Rect, icon: &str, theme: &Theme) {
    let (x, y, w, h) = (r.left(), r.top(), r.width(), r.height());
    let s = w.min(h);
    let c = r.center();
    match icon {
        "home" => {
            // House on an accent tile.
            p.rounded_rect(r, s * 0.24, theme.accent);
            let u = s / 20.0;
            p.polygon(
                &[
                    pt(c.x - 5.5 * u, c.y - 0.5 * u),
                    pt(c.x, c.y - 5.5 * u),
                    pt(c.x + 5.5 * u, c.y - 0.5 * u),
                    pt(c.x + 4.0 * u, c.y - 0.5 * u),
                    pt(c.x + 4.0 * u, c.y + 5.0 * u),
                    pt(c.x + 1.6 * u, c.y + 5.0 * u),
                    pt(c.x + 1.6 * u, c.y + 1.2 * u),
                    pt(c.x - 1.6 * u, c.y + 1.2 * u),
                    pt(c.x - 1.6 * u, c.y + 5.0 * u),
                    pt(c.x - 4.0 * u, c.y + 5.0 * u),
                    pt(c.x - 4.0 * u, c.y - 0.5 * u),
                ],
                Color::WHITE,
            );
        }
        "drive" => drive(p, r, theme),
        "desktop" => {
            p.rounded_rect(r, s * 0.24, Color::rgb(0x0e, 0x74, 0xc9));
            let scr = Rect::new(x + w * 0.16, y + h * 0.20, w * 0.68, h * 0.46);
            p.rounded_rect(scr, 2.0, Color::WHITE);
            p.rounded_rect(
                Rect::new(
                    scr.left() + 2.0,
                    scr.top() + 2.0,
                    scr.width() - 4.0,
                    scr.height() - 4.0,
                ),
                1.5,
                Color::rgb(0x7d, 0xc3, 0xf0),
            );
            p.line(
                pt(c.x, scr.bottom()),
                pt(c.x, y + h * 0.78),
                (s * 0.07).max(1.4),
                Color::WHITE,
            );
            p.line(
                pt(c.x - w * 0.18, y + h * 0.82),
                pt(c.x + w * 0.18, y + h * 0.82),
                (s * 0.07).max(1.4),
                Color::WHITE,
            );
        }
        "downloads" => {
            p.rounded_rect(r, s * 0.24, Color::rgb(0x10, 0x7c, 0x41));
            let u = s / 20.0;
            p.polygon(
                &[
                    pt(c.x - 1.8 * u, c.y - 5.5 * u),
                    pt(c.x + 1.8 * u, c.y - 5.5 * u),
                    pt(c.x + 1.8 * u, c.y + 0.5 * u),
                    pt(c.x + 4.6 * u, c.y + 0.5 * u),
                    pt(c.x, c.y + 5.6 * u),
                    pt(c.x - 4.6 * u, c.y + 0.5 * u),
                    pt(c.x - 1.8 * u, c.y + 0.5 * u),
                ],
                Color::WHITE,
            );
            p.rounded_rect(
                Rect::new(c.x - 5.5 * u, c.y + 6.2 * u, 11.0 * u, 1.7 * u),
                0.8,
                Color::WHITE,
            );
        }
        "documents" => {
            folder(p, r, theme);
            // Blue document badge bottom-right.
            let b = Rect::new(x + w * 0.52, y + h * 0.44, w * 0.42, h * 0.50);
            p.rounded_rect(b, 2.0, Color::rgb(0x1d, 0x5f, 0xc4));
            for i in 0..3 {
                let ly = b.top() + b.height() * (0.28 + i as f32 * 0.22);
                p.line(
                    pt(b.left() + b.width() * 0.18, ly),
                    pt(b.right() - b.width() * 0.18, ly),
                    (s * 0.055).max(1.1),
                    Color::WHITE,
                );
            }
        }
        "pictures" => {
            folder(p, r, theme);
            let b = Rect::new(x + w * 0.48, y + h * 0.42, w * 0.48, h * 0.52);
            p.rounded_rect(b, 2.0, Color::rgb(0x0e, 0xa5, 0x5a));
            p.circle(
                pt(b.left() + b.width() * 0.70, b.top() + b.height() * 0.30),
                s * 0.07,
                Color::rgb(0xff, 0xd6, 0x4d),
            );
            p.polygon(
                &[
                    pt(b.left() + b.width() * 0.10, b.bottom() - b.height() * 0.14),
                    pt(b.left() + b.width() * 0.42, b.top() + b.height() * 0.42),
                    pt(b.left() + b.width() * 0.66, b.bottom() - b.height() * 0.14),
                ],
                Color::WHITE,
            );
            p.polygon(
                &[
                    pt(b.left() + b.width() * 0.52, b.bottom() - b.height() * 0.14),
                    pt(b.left() + b.width() * 0.76, b.top() + b.height() * 0.56),
                    pt(b.right() - b.width() * 0.08, b.bottom() - b.height() * 0.14),
                ],
                Color::WHITE.with_alpha(190),
            );
        }
        "music" => {
            folder(p, r, theme);
            let b = Rect::new(x + w * 0.52, y + h * 0.40, w * 0.44, h * 0.54);
            p.rounded_rect(b, 2.0, Color::rgb(0xe1, 0x1d, 0x48));
            let bc = b.center();
            p.line(
                pt(bc.x + s * 0.07, bc.y - s * 0.16),
                pt(bc.x + s * 0.07, bc.y + s * 0.10),
                (s * 0.05).max(1.2),
                Color::WHITE,
            );
            p.polygon(
                &[
                    pt(bc.x + s * 0.07, bc.y - s * 0.16),
                    pt(bc.x + s * 0.17, bc.y - s * 0.11),
                    pt(bc.x + s * 0.17, bc.y - s * 0.02),
                    pt(bc.x + s * 0.07, bc.y - s * 0.07),
                ],
                Color::WHITE,
            );
            p.circle(
                pt(bc.x - s * 0.01, bc.y + s * 0.12),
                s * 0.085,
                Color::WHITE,
            );
        }
        "videos" => {
            folder(p, r, theme);
            let b = Rect::new(x + w * 0.48, y + h * 0.42, w * 0.48, h * 0.52);
            p.rounded_rect(b, 2.0, Color::rgb(0x7c, 0x3a, 0xed));
            let bc = b.center();
            p.polygon(
                &[
                    pt(bc.x - s * 0.07, bc.y - s * 0.12),
                    pt(bc.x - s * 0.07, bc.y + s * 0.12),
                    pt(bc.x + s * 0.12, bc.y),
                ],
                Color::WHITE,
            );
        }
        _ => folder(p, r, theme),
    }
}

/// Drive icon: shaded platter housing with an LED, Explorer-style.
pub fn drive(p: &mut Painter, r: Rect, theme: &Theme) {
    let (x, y, w, h) = (r.left(), r.top(), r.width(), r.height());
    let body = Rect::new(x + w * 0.04, y + h * 0.26, w * 0.92, h * 0.52);
    let top = if theme.is_dark() {
        Color::rgb(0x8a, 0x94, 0xa6)
    } else {
        Color::rgb(0xb9, 0xc4, 0xd4)
    };
    let bot = if theme.is_dark() {
        Color::rgb(0x55, 0x5e, 0x6e)
    } else {
        Color::rgb(0x7e, 0x8c, 0xa3)
    };
    p.rounded_rect_gradient(body, h * 0.10, top, bot);
    // Platter sheen line + label slot + LED.
    p.line(
        pt(body.left() + w * 0.10, body.top() + h * 0.13),
        pt(body.right() - w * 0.10, body.top() + h * 0.13),
        (h * 0.045).max(1.0),
        Color::WHITE.with_alpha(120),
    );
    p.rounded_rect(
        Rect::new(
            body.left() + w * 0.10,
            body.bottom() - h * 0.17,
            w * 0.42,
            h * 0.07,
        ),
        1.5,
        Color::rgb(0x2e, 0x36, 0x44).with_alpha(160),
    );
    p.circle(
        pt(body.right() - w * 0.14, body.bottom() - h * 0.13),
        (h * 0.045).max(1.2),
        Color::rgb(0x2e, 0xcc, 0x71),
    );
}

/// Crabby mark: a simple crab (shell + claws + legs) in accent
/// orange-red, used as the titlebar app mark. Vector-drawn like
/// every other icon; no emoji, no bitmap.
pub fn crab(p: &mut Painter, r: Rect) {
    let c = r.center();
    // Claws/legs extend to ~0.54s from center; scale down so the
    // whole mark stays inside its rect (no clipped claws).
    let s = r.width().min(r.height()) * 0.86;
    let body = Color::rgb(0xe8, 0x4d, 0x2a);
    let dark = Color::rgb(0xc2, 0x3a, 0x1c);
    // Legs (three per side, angled down-out).
    for side in [-1.0f32, 1.0] {
        for i in 0..3 {
            let t = i as f32;
            p.line(
                pt(
                    c.x + side * s * (0.20 + t * 0.05),
                    c.y + s * (0.02 + t * 0.07),
                ),
                pt(
                    c.x + side * s * (0.40 + t * 0.03),
                    c.y + s * (0.16 + t * 0.09),
                ),
                (s * 0.055).max(1.2),
                dark,
            );
        }
        // Claw: arm + pincer (two arcs approximated by polygons).
        p.line(
            pt(c.x + side * s * 0.22, c.y - s * 0.10),
            pt(c.x + side * s * 0.38, c.y - s * 0.24),
            (s * 0.07).max(1.4),
            body,
        );
        p.circle(pt(c.x + side * s * 0.42, c.y - s * 0.28), s * 0.11, body);
        p.polygon(
            &[
                pt(c.x + side * s * 0.42, c.y - s * 0.28),
                pt(c.x + side * s * 0.54, c.y - s * 0.40),
                pt(c.x + side * s * 0.50, c.y - s * 0.22),
            ],
            body,
        );
    }
    // Shell.
    p.polygon(
        &[
            pt(c.x - s * 0.30, c.y + s * 0.10),
            pt(c.x - s * 0.26, c.y - s * 0.14),
            pt(c.x - s * 0.10, c.y - s * 0.24),
            pt(c.x + s * 0.10, c.y - s * 0.24),
            pt(c.x + s * 0.26, c.y - s * 0.14),
            pt(c.x + s * 0.30, c.y + s * 0.10),
            pt(c.x + s * 0.16, c.y + s * 0.20),
            pt(c.x - s * 0.16, c.y + s * 0.20),
        ],
        body,
    );
    p.polygon(
        &[
            pt(c.x - s * 0.26, c.y - s * 0.14),
            pt(c.x - s * 0.10, c.y - s * 0.24),
            pt(c.x + s * 0.10, c.y - s * 0.24),
            pt(c.x + s * 0.26, c.y - s * 0.14),
            pt(c.x, c.y - s * 0.04),
        ],
        Color::rgb(0xf2, 0x6b, 0x45),
    );
    // Eyes on stalks.
    for side in [-1.0f32, 1.0] {
        p.line(
            pt(c.x + side * s * 0.09, c.y - s * 0.20),
            pt(c.x + side * s * 0.11, c.y - s * 0.30),
            (s * 0.04).max(1.0),
            dark,
        );
        p.circle(
            pt(c.x + side * s * 0.11, c.y - s * 0.32),
            s * 0.045,
            Color::rgb(0x1b, 0x1b, 0x1b),
        );
    }
}

/// Page with folded corner; `band` colors the type stripe/glyph area.
fn page(p: &mut Painter, r: Rect, theme: &Theme, band: Color) -> Rect {
    let (x, y, w, h) = (r.left(), r.top(), r.width(), r.height());
    let doc = Rect::new(x + w * 0.14, y + h * 0.04, w * 0.72, h * 0.92);
    let fold = w * 0.20;
    let fill = if theme.is_dark() {
        Color::rgb(0xf2, 0xf2, 0xf2)
    } else {
        Color::WHITE
    };
    p.polygon(
        &[
            pt(doc.left(), doc.top()),
            pt(doc.right() - fold, doc.top()),
            pt(doc.right(), doc.top() + fold),
            pt(doc.right(), doc.bottom()),
            pt(doc.left(), doc.bottom()),
        ],
        fill,
    );
    p.border(doc, 1.5, 1.0, theme.border);
    // Folded corner triangle.
    p.polygon(
        &[
            pt(doc.right() - fold, doc.top()),
            pt(doc.right() - fold, doc.top() + fold),
            pt(doc.right(), doc.top() + fold),
        ],
        band.with_alpha(90).blend_over(fill),
    );
    doc
}

fn lines(p: &mut Painter, doc: Rect, color: Color, n: usize) {
    for i in 0..n {
        let y = doc.top() + doc.height() * (0.42 + i as f32 * 0.16);
        p.line(
            pt(doc.left() + doc.width() * 0.18, y),
            pt(doc.right() - doc.width() * 0.18, y),
            (doc.height() * 0.045).max(1.2),
            color,
        );
    }
}

/// File/folder icon for a listing entry, sized to `r` (square-ish).
pub fn entry(p: &mut Painter, r: Rect, kind: Kind, is_dir: bool, theme: &Theme) {
    if is_dir || kind == Kind::Folder {
        folder(p, r, theme);
        return;
    }
    let s = r.width().min(r.height());
    match kind {
        Kind::Image => {
            let doc = page(p, r, theme, Color::rgb(0x0e, 0xa5, 0x5a));
            // Sun + mountains.
            p.circle(
                pt(
                    doc.left() + doc.width() * 0.68,
                    doc.top() + doc.height() * 0.34,
                ),
                s * 0.09,
                Color::rgb(0xf7, 0xb9, 0x2e),
            );
            p.polygon(
                &[
                    pt(
                        doc.left() + doc.width() * 0.12,
                        doc.bottom() - doc.height() * 0.14,
                    ),
                    pt(
                        doc.left() + doc.width() * 0.42,
                        doc.top() + doc.height() * 0.48,
                    ),
                    pt(
                        doc.left() + doc.width() * 0.62,
                        doc.bottom() - doc.height() * 0.14,
                    ),
                ],
                Color::rgb(0x2f, 0x9e, 0x6e),
            );
            p.polygon(
                &[
                    pt(
                        doc.left() + doc.width() * 0.48,
                        doc.bottom() - doc.height() * 0.14,
                    ),
                    pt(
                        doc.left() + doc.width() * 0.72,
                        doc.top() + doc.height() * 0.58,
                    ),
                    pt(
                        doc.right() - doc.width() * 0.10,
                        doc.bottom() - doc.height() * 0.14,
                    ),
                ],
                Color::rgb(0x1f, 0x7a, 0x54),
            );
        }
        Kind::Video => {
            let doc = page(p, r, theme, Color::rgb(0x7c, 0x3a, 0xed));
            let c = doc.center();
            p.circle(c, s * 0.20, Color::rgb(0x7c, 0x3a, 0xed));
            p.polygon(
                &[
                    pt(c.x - s * 0.06, c.y - s * 0.10),
                    pt(c.x - s * 0.06, c.y + s * 0.10),
                    pt(c.x + s * 0.11, c.y),
                ],
                Color::WHITE,
            );
        }
        Kind::Audio => {
            let doc = page(p, r, theme, Color::rgb(0xe1, 0x1d, 0x48));
            let c = doc.center();
            // Eighth note: stem + flag + head.
            let col = Color::rgb(0xe1, 0x1d, 0x48);
            p.line(
                pt(c.x + s * 0.10, c.y - s * 0.22),
                pt(c.x + s * 0.10, c.y + s * 0.14),
                (s * 0.05).max(1.4),
                col,
            );
            p.polygon(
                &[
                    pt(c.x + s * 0.10, c.y - s * 0.22),
                    pt(c.x + s * 0.24, c.y - s * 0.15),
                    pt(c.x + s * 0.24, c.y - s * 0.04),
                    pt(c.x + s * 0.10, c.y - s * 0.10),
                ],
                col,
            );
            p.circle(pt(c.x - s * 0.01, c.y + s * 0.16), s * 0.11, col);
        }
        Kind::Spreadsheet => {
            let doc = page(p, r, theme, Color::rgb(0x10, 0x7c, 0x41));
            let col = Color::rgb(0x10, 0x7c, 0x41);
            let gx = doc.left() + doc.width() * 0.16;
            let gy = doc.top() + doc.height() * 0.34;
            let gw = doc.width() * 0.68;
            let gh = doc.height() * 0.48;
            p.rounded_rect(
                Rect::new(gx, gy, gw, gh),
                1.5,
                col.with_alpha(36).blend_over(Color::WHITE),
            );
            for i in 0..=2 {
                let y = gy + gh * i as f32 / 2.0;
                p.line(pt(gx, y), pt(gx + gw, y), 1.2, col);
                let x = gx + gw * i as f32 / 2.0;
                p.line(pt(x, gy), pt(x, gy + gh), 1.2, col);
            }
        }
        Kind::Presentation => {
            let doc = page(p, r, theme, Color::rgb(0xd2, 0x47, 0x26));
            let col = Color::rgb(0xd2, 0x47, 0x26);
            // Pie chart.
            let c = pt(doc.center().x, doc.top() + doc.height() * 0.58);
            p.circle(c, s * 0.17, col.with_alpha(120).blend_over(Color::WHITE));
            p.polygon(
                &[
                    c,
                    pt(c.x, c.y - s * 0.17),
                    pt(c.x + s * 0.15, c.y + s * 0.08),
                ],
                col,
            );
        }
        Kind::Archive => {
            let doc = page(p, r, theme, Color::rgb(0xb4, 0x53, 0x09));
            let col = Color::rgb(0xb4, 0x53, 0x09);
            // Zipper teeth down the middle.
            for i in 0..5 {
                let y = doc.top() + doc.height() * (0.16 + i as f32 * 0.15);
                let off = if i % 2 == 0 { -1.0 } else { 1.0 } * s * 0.045;
                p.rounded_rect(
                    Rect::new(doc.center().x + off - s * 0.05, y, s * 0.10, s * 0.08),
                    1.0,
                    col,
                );
            }
        }
        Kind::Code => {
            let doc = page(p, r, theme, Color::rgb(0x25, 0x63, 0xeb));
            let col = Color::rgb(0x25, 0x63, 0xeb);
            let c = pt(doc.center().x, doc.top() + doc.height() * 0.58);
            let wdt = (s * 0.055).max(1.5);
            // < / >
            p.line(
                pt(c.x - s * 0.10, c.y - s * 0.13),
                pt(c.x - s * 0.24, c.y),
                wdt,
                col,
            );
            p.line(
                pt(c.x - s * 0.24, c.y),
                pt(c.x - s * 0.10, c.y + s * 0.13),
                wdt,
                col,
            );
            p.line(
                pt(c.x + s * 0.10, c.y - s * 0.13),
                pt(c.x + s * 0.24, c.y),
                wdt,
                col,
            );
            p.line(
                pt(c.x + s * 0.24, c.y),
                pt(c.x + s * 0.10, c.y + s * 0.13),
                wdt,
                col,
            );
            p.line(
                pt(c.x + s * 0.05, c.y - s * 0.16),
                pt(c.x - s * 0.05, c.y + s * 0.16),
                wdt,
                col,
            );
        }
        Kind::Document => {
            let doc = page(p, r, theme, Color::rgb(0xc0, 0x39, 0x2b));
            // Red type band.
            p.fill_rect(
                Rect::new(
                    doc.left(),
                    doc.top() + doc.height() * 0.30,
                    doc.width(),
                    doc.height() * 0.16,
                ),
                Color::rgb(0xc0, 0x39, 0x2b),
            );
            lines(p, doc, theme.text_faint, 2);
        }
        Kind::Executable => {
            let doc = page(p, r, theme, theme.accent);
            let c = pt(doc.center().x, doc.top() + doc.height() * 0.58);
            p.rounded_rect(
                Rect::new(c.x - s * 0.20, c.y - s * 0.16, s * 0.40, s * 0.32),
                2.0,
                theme.accent,
            );
            p.polygon(
                &[
                    pt(c.x - s * 0.05, c.y - s * 0.08),
                    pt(c.x - s * 0.05, c.y + s * 0.08),
                    pt(c.x + s * 0.09, c.y),
                ],
                Color::WHITE,
            );
        }
        Kind::Link => {
            let doc = page(p, r, theme, theme.accent);
            lines(p, doc, theme.text_faint, 2);
            // Shortcut arrow badge, bottom-left (Explorer style).
            let badge = Rect::new(r.left(), r.bottom() - s * 0.34, s * 0.34, s * 0.34);
            p.rounded_rect(badge, 2.0, Color::WHITE);
            p.border(badge, 2.0, 1.0, theme.border);
            let c = badge.center();
            p.line(
                pt(c.x - s * 0.08, c.y + s * 0.08),
                pt(c.x + s * 0.08, c.y - s * 0.08),
                (s * 0.05).max(1.3),
                theme.accent,
            );
            p.line(
                pt(c.x - s * 0.01, c.y - s * 0.09),
                pt(c.x + s * 0.09, c.y - s * 0.09),
                (s * 0.05).max(1.3),
                theme.accent,
            );
            p.line(
                pt(c.x + s * 0.09, c.y - s * 0.09),
                pt(c.x + s * 0.09, c.y + s * 0.01),
                (s * 0.05).max(1.3),
                theme.accent,
            );
        }
        Kind::Text | Kind::Other | Kind::Folder => {
            let doc = page(p, r, theme, theme.accent);
            lines(p, doc, theme.text_faint, 3);
        }
    }
}

/// Small stroked UI glyphs for chrome (nav, tabs, toolbar).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Back,
    Forward,
    Up,
    Refresh,
    Plus,
    Close,
    Gear,
    Star,
    Home,
    Drive,
    Globe,
    ChevronRight,
    Eye,
    Moon,
    Sun,
    Columns,
    Grid,
    List,
    Gallery,
    Terminal,
    Split,
    Preview,
    Gauge,
    Search,
    Cut,
    Copy,
    Paste,
    Pencil,
    Trash,
    Share,
    NewFolder,
    ChevronDown,
    ChevronUp,
    Sort,
    Properties,
    Check,
}

pub fn glyph(p: &mut Painter, r: Rect, g: Glyph, color: Color) {
    let c = r.center();
    let s = r.width().min(r.height());
    let w = (s * 0.09).clamp(1.3, 2.2);
    match g {
        Glyph::Back => {
            p.line(
                pt(c.x + s * 0.14, c.y - s * 0.26),
                pt(c.x - s * 0.16, c.y),
                w,
                color,
            );
            p.line(
                pt(c.x - s * 0.16, c.y),
                pt(c.x + s * 0.14, c.y + s * 0.26),
                w,
                color,
            );
        }
        Glyph::Forward | Glyph::ChevronRight => {
            p.line(
                pt(c.x - s * 0.14, c.y - s * 0.26),
                pt(c.x + s * 0.16, c.y),
                w,
                color,
            );
            p.line(
                pt(c.x + s * 0.16, c.y),
                pt(c.x - s * 0.14, c.y + s * 0.26),
                w,
                color,
            );
        }
        Glyph::Up => {
            p.line(
                pt(c.x - s * 0.26, c.y + s * 0.14),
                pt(c.x, c.y - s * 0.16),
                w,
                color,
            );
            p.line(
                pt(c.x, c.y - s * 0.16),
                pt(c.x + s * 0.26, c.y + s * 0.14),
                w,
                color,
            );
        }
        Glyph::Refresh => {
            // Arc of segments + arrow head.
            let rad = s * 0.30;
            let mut prev: Option<Point> = None;
            for i in 0..=14 {
                let a = -1.1 + i as f32 / 14.0 * 5.0;
                let cur = pt(c.x + rad * a.cos(), c.y + rad * a.sin());
                if let Some(pr) = prev {
                    p.line(pr, cur, w, color);
                }
                prev = Some(cur);
            }
            let tip = pt(c.x + rad * (-1.1f32).cos(), c.y + rad * (-1.1f32).sin());
            p.polygon(
                &[
                    pt(tip.x + s * 0.20, tip.y - s * 0.02),
                    pt(tip.x - s * 0.04, tip.y - s * 0.20),
                    pt(tip.x - s * 0.02, tip.y + s * 0.12),
                ],
                color,
            );
        }
        Glyph::Plus => {
            p.line(pt(c.x - s * 0.26, c.y), pt(c.x + s * 0.26, c.y), w, color);
            p.line(pt(c.x, c.y - s * 0.26), pt(c.x, c.y + s * 0.26), w, color);
        }
        Glyph::Close => {
            p.line(
                pt(c.x - s * 0.20, c.y - s * 0.20),
                pt(c.x + s * 0.20, c.y + s * 0.20),
                w,
                color,
            );
            p.line(
                pt(c.x + s * 0.20, c.y - s * 0.20),
                pt(c.x - s * 0.20, c.y + s * 0.20),
                w,
                color,
            );
        }
        Glyph::Gear => {
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                p.line(
                    pt(c.x + s * 0.24 * a.cos(), c.y + s * 0.24 * a.sin()),
                    pt(c.x + s * 0.38 * a.cos(), c.y + s * 0.38 * a.sin()),
                    w * 1.4,
                    color,
                );
            }
            p.circle_border(c, s * 0.24, w, color);
            p.circle(c, s * 0.08, color);
        }
        Glyph::Star => {
            let mut pts = Vec::new();
            for i in 0..10 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let rad = if i % 2 == 0 { s * 0.38 } else { s * 0.16 };
                pts.push(pt(c.x + rad * a.cos(), c.y + rad * a.sin()));
            }
            p.polygon(&pts, color);
        }
        Glyph::Home => {
            p.polygon(
                &[
                    pt(c.x - s * 0.34, c.y - s * 0.02),
                    pt(c.x, c.y - s * 0.34),
                    pt(c.x + s * 0.34, c.y - s * 0.02),
                    pt(c.x + s * 0.26, c.y - s * 0.02),
                    pt(c.x + s * 0.26, c.y + s * 0.32),
                    pt(c.x - s * 0.26, c.y + s * 0.32),
                    pt(c.x - s * 0.26, c.y - s * 0.02),
                ],
                color,
            );
        }
        Glyph::Drive => {
            let body = Rect::new(c.x - s * 0.36, c.y - s * 0.24, s * 0.72, s * 0.48);
            p.rounded_rect(body, 3.0, color.with_alpha(50));
            p.border(body, 3.0, w, color);
            p.line(
                pt(body.left() + s * 0.10, c.y + s * 0.08),
                pt(body.right() - s * 0.22, c.y + s * 0.08),
                w,
                color,
            );
            p.circle(
                pt(body.right() - s * 0.12, c.y + s * 0.08),
                s * 0.045,
                color,
            );
        }
        Glyph::Globe => {
            p.circle_border(c, s * 0.34, w, color);
            p.line(
                pt(c.x - s * 0.34, c.y),
                pt(c.x + s * 0.34, c.y),
                w * 0.8,
                color,
            );
            // Meridian ellipse approximated by two arcs of segments.
            for side in [-1.0f32, 1.0] {
                let mut prev: Option<Point> = None;
                for i in 0..=10 {
                    let a = -std::f32::consts::FRAC_PI_2 + i as f32 / 10.0 * std::f32::consts::PI;
                    let cur = pt(c.x + side * s * 0.16 * a.cos(), c.y + s * 0.34 * a.sin());
                    if let Some(pr) = prev {
                        p.line(pr, cur, w * 0.8, color);
                    }
                    prev = Some(cur);
                }
            }
        }
        Glyph::Eye => {
            p.polygon(
                &[
                    pt(c.x - s * 0.38, c.y),
                    pt(c.x - s * 0.16, c.y - s * 0.24),
                    pt(c.x + s * 0.16, c.y - s * 0.24),
                    pt(c.x + s * 0.38, c.y),
                    pt(c.x + s * 0.16, c.y + s * 0.24),
                    pt(c.x - s * 0.16, c.y + s * 0.24),
                ],
                color.with_alpha(45),
            );
            p.circle_border(c, s * 0.14, w, color);
            p.circle(c, s * 0.06, color);
        }
        Glyph::Moon => {
            // Crescent as a single polygon (outer arc + inner arc).
            let mut pts = Vec::new();
            for i in 0..=16 {
                let a = -1.2 + i as f32 / 16.0 * 4.4;
                pts.push(pt(c.x + s * 0.32 * a.cos(), c.y + s * 0.32 * a.sin()));
            }
            for i in (0..=16).rev() {
                let a = -1.2 + i as f32 / 16.0 * 4.4;
                pts.push(pt(
                    c.x + s * 0.14 + s * 0.26 * a.cos(),
                    c.y - s * 0.06 + s * 0.26 * a.sin(),
                ));
            }
            p.polygon(&pts, color);
        }
        Glyph::Sun => {
            p.circle_border(c, s * 0.18, w, color);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                p.line(
                    pt(c.x + s * 0.26 * a.cos(), c.y + s * 0.26 * a.sin()),
                    pt(c.x + s * 0.38 * a.cos(), c.y + s * 0.38 * a.sin()),
                    w,
                    color,
                );
            }
        }
        Glyph::List => {
            for i in 0..3 {
                let y = c.y - s * 0.24 + i as f32 * s * 0.24;
                p.circle(pt(c.x - s * 0.30, y), s * 0.05, color);
                p.line(pt(c.x - s * 0.16, y), pt(c.x + s * 0.34, y), w, color);
            }
        }
        Glyph::Grid => {
            for dx in [-0.20f32, 0.06] {
                for dy in [-0.20f32, 0.06] {
                    p.rounded_rect(
                        Rect::new(c.x + s * dx, c.y + s * dy, s * 0.20, s * 0.20),
                        2.0,
                        color,
                    );
                }
            }
        }
        Glyph::Columns => {
            for i in 0..3 {
                let x = c.x - s * 0.34 + i as f32 * s * 0.26;
                p.border(
                    Rect::new(x, c.y - s * 0.30, s * 0.20, s * 0.60),
                    2.0,
                    w,
                    color,
                );
            }
        }
        Glyph::Gallery => {
            let body = Rect::new(c.x - s * 0.36, c.y - s * 0.28, s * 0.72, s * 0.56);
            p.border(body, 3.0, w, color);
            p.circle(pt(c.x + s * 0.16, c.y - s * 0.12), s * 0.07, color);
            p.polygon(
                &[
                    pt(body.left() + s * 0.06, body.bottom() - s * 0.06),
                    pt(c.x - s * 0.08, c.y + s * 0.02),
                    pt(c.x + s * 0.10, body.bottom() - s * 0.06),
                ],
                color,
            );
        }
        Glyph::Terminal => {
            let body = Rect::new(c.x - s * 0.38, c.y - s * 0.30, s * 0.76, s * 0.60);
            p.rounded_rect(body, 3.0, color.with_alpha(45));
            p.border(body, 3.0, w, color);
            p.line(
                pt(c.x - s * 0.22, c.y - s * 0.12),
                pt(c.x - s * 0.06, c.y),
                w,
                color,
            );
            p.line(
                pt(c.x - s * 0.06, c.y),
                pt(c.x - s * 0.22, c.y + s * 0.12),
                w,
                color,
            );
            p.line(
                pt(c.x + s * 0.02, c.y + s * 0.14),
                pt(c.x + s * 0.22, c.y + s * 0.14),
                w,
                color,
            );
        }
        Glyph::Split => {
            let body = Rect::new(c.x - s * 0.36, c.y - s * 0.28, s * 0.72, s * 0.56);
            p.border(body, 3.0, w, color);
            p.line(pt(c.x, body.top()), pt(c.x, body.bottom()), w, color);
        }
        Glyph::Gauge => {
            let rad = s * 0.36;
            let mut prev: Option<Point> = None;
            for i in 0..=16 {
                let a = std::f32::consts::PI * (0.85 + i as f32 / 16.0 * 1.3);
                let cur = pt(c.x + rad * a.cos(), c.y + s * 0.12 + rad * a.sin());
                if let Some(pr) = prev {
                    p.line(pr, cur, w, color);
                }
                prev = Some(cur);
            }
            p.line(
                pt(c.x, c.y + s * 0.12),
                pt(c.x + s * 0.24, c.y - s * 0.18),
                w,
                color,
            );
            p.circle(pt(c.x, c.y + s * 0.12), s * 0.07, color);
        }
        Glyph::Preview => {
            let body = Rect::new(c.x - s * 0.36, c.y - s * 0.28, s * 0.72, s * 0.56);
            p.border(body, 3.0, w, color);
            p.line(
                pt(c.x + s * 0.08, body.top()),
                pt(c.x + s * 0.08, body.bottom()),
                w,
                color,
            );
            p.fill_rect(
                Rect::new(c.x + s * 0.12, c.y - s * 0.16, s * 0.18, s * 0.10),
                color.with_alpha(120),
            );
        }
        Glyph::Search => {
            p.circle_border(pt(c.x - s * 0.08, c.y - s * 0.08), s * 0.24, w, color);
            p.line(
                pt(c.x + s * 0.09, c.y + s * 0.09),
                pt(c.x + s * 0.32, c.y + s * 0.32),
                w * 1.15,
                color,
            );
        }
        Glyph::Cut => {
            // Scissors: two finger rings + crossing blades.
            p.circle_border(pt(c.x - s * 0.24, c.y + s * 0.24), s * 0.13, w, color);
            p.circle_border(pt(c.x - s * 0.24, c.y - s * 0.24), s * 0.13, w, color);
            p.line(
                pt(c.x - s * 0.14, c.y + s * 0.16),
                pt(c.x + s * 0.32, c.y - s * 0.30),
                w,
                color,
            );
            p.line(
                pt(c.x - s * 0.14, c.y - s * 0.16),
                pt(c.x + s * 0.32, c.y + s * 0.30),
                w,
                color,
            );
            p.circle(c, s * 0.045, color);
        }
        Glyph::Copy => {
            let back = Rect::new(c.x - s * 0.10, c.y - s * 0.34, s * 0.42, s * 0.52);
            let front = Rect::new(c.x - s * 0.32, c.y - s * 0.16, s * 0.42, s * 0.52);
            p.border(back, 2.5, w, color);
            p.rounded_rect(front, 2.5, color.with_alpha(38));
            p.border(front, 2.5, w, color);
        }
        Glyph::Paste => {
            let body = Rect::new(c.x - s * 0.26, c.y - s * 0.30, s * 0.52, s * 0.66);
            p.rounded_rect(body, 3.0, color.with_alpha(38));
            p.border(body, 3.0, w, color);
            p.rounded_rect(
                Rect::new(c.x - s * 0.13, c.y - s * 0.40, s * 0.26, s * 0.18),
                2.5,
                color,
            );
            for i in 0..3 {
                let y = c.y - s * 0.04 + i as f32 * s * 0.15;
                p.line(
                    pt(c.x - s * 0.14, y),
                    pt(c.x + s * 0.14, y),
                    w * 0.85,
                    color,
                );
            }
        }
        Glyph::Pencil => {
            // Diagonal pencil with tip.
            p.polygon(
                &[
                    pt(c.x - s * 0.30, c.y + s * 0.30),
                    pt(c.x - s * 0.18, c.y + s * 0.06),
                    pt(c.x + s * 0.16, c.y - s * 0.28),
                    pt(c.x + s * 0.30, c.y - s * 0.14),
                    pt(c.x - s * 0.04, c.y + s * 0.20),
                ],
                color.with_alpha(52),
            );
            p.line(
                pt(c.x - s * 0.18, c.y + s * 0.06),
                pt(c.x + s * 0.16, c.y - s * 0.28),
                w,
                color,
            );
            p.line(
                pt(c.x - s * 0.04, c.y + s * 0.20),
                pt(c.x + s * 0.30, c.y - s * 0.14),
                w,
                color,
            );
            p.line(
                pt(c.x + s * 0.16, c.y - s * 0.28),
                pt(c.x + s * 0.30, c.y - s * 0.14),
                w,
                color,
            );
            p.polygon(
                &[
                    pt(c.x - s * 0.30, c.y + s * 0.30),
                    pt(c.x - s * 0.18, c.y + s * 0.06),
                    pt(c.x - s * 0.04, c.y + s * 0.20),
                ],
                color,
            );
        }
        Glyph::Trash => {
            p.line(
                pt(c.x - s * 0.32, c.y - s * 0.22),
                pt(c.x + s * 0.32, c.y - s * 0.22),
                w * 1.1,
                color,
            );
            p.line(
                pt(c.x - s * 0.12, c.y - s * 0.22),
                pt(c.x - s * 0.12, c.y - s * 0.34),
                w,
                color,
            );
            p.line(
                pt(c.x + s * 0.12, c.y - s * 0.22),
                pt(c.x + s * 0.12, c.y - s * 0.34),
                w,
                color,
            );
            p.line(
                pt(c.x - s * 0.12, c.y - s * 0.34),
                pt(c.x + s * 0.12, c.y - s * 0.34),
                w,
                color,
            );
            p.polygon(
                &[
                    pt(c.x - s * 0.24, c.y - s * 0.16),
                    pt(c.x + s * 0.24, c.y - s * 0.16),
                    pt(c.x + s * 0.19, c.y + s * 0.34),
                    pt(c.x - s * 0.19, c.y + s * 0.34),
                ],
                color.with_alpha(46),
            );
            for dx in [-0.11f32, 0.0, 0.11] {
                p.line(
                    pt(c.x + s * dx, c.y - s * 0.06),
                    pt(c.x + s * dx * 0.85, c.y + s * 0.24),
                    w * 0.85,
                    color,
                );
            }
        }
        Glyph::Share => {
            // Three nodes, two links (nearby-share graph).
            let a = pt(c.x + s * 0.26, c.y - s * 0.26);
            let b = pt(c.x - s * 0.26, c.y);
            let d = pt(c.x + s * 0.26, c.y + s * 0.26);
            p.line(b, a, w, color);
            p.line(b, d, w, color);
            for n in [a, b, d] {
                p.circle(n, s * 0.11, color);
            }
        }
        Glyph::NewFolder => {
            // Folder silhouette + plus badge.
            p.polygon(
                &[
                    pt(c.x - s * 0.36, c.y + s * 0.26),
                    pt(c.x - s * 0.36, c.y - s * 0.20),
                    pt(c.x - s * 0.08, c.y - s * 0.20),
                    pt(c.x + s * 0.02, c.y - s * 0.08),
                    pt(c.x + s * 0.30, c.y - s * 0.08),
                    pt(c.x + s * 0.30, c.y + s * 0.26),
                ],
                color.with_alpha(52),
            );
            p.line(
                pt(c.x - s * 0.36, c.y - s * 0.20),
                pt(c.x - s * 0.08, c.y - s * 0.20),
                w,
                color,
            );
            p.line(
                pt(c.x - s * 0.36, c.y - s * 0.20),
                pt(c.x - s * 0.36, c.y + s * 0.26),
                w,
                color,
            );
            p.line(
                pt(c.x - s * 0.36, c.y + s * 0.26),
                pt(c.x + s * 0.30, c.y + s * 0.26),
                w,
                color,
            );
            p.line(
                pt(c.x + s * 0.30, c.y - s * 0.08),
                pt(c.x + s * 0.30, c.y + s * 0.26),
                w,
                color,
            );
            let bx = c.x + s * 0.26;
            let by = c.y + s * 0.24;
            p.circle(pt(bx, by), s * 0.17, color);
            // Plus knocked out in the surface color is not known here;
            // draw it with alpha-white so it reads on the badge.
            p.line(
                pt(bx - s * 0.08, by),
                pt(bx + s * 0.08, by),
                w,
                Color::WHITE,
            );
            p.line(
                pt(bx, by - s * 0.08),
                pt(bx, by + s * 0.08),
                w,
                Color::WHITE,
            );
        }
        Glyph::ChevronDown => {
            p.line(
                pt(c.x - s * 0.26, c.y - s * 0.14),
                pt(c.x, c.y + s * 0.16),
                w,
                color,
            );
            p.line(
                pt(c.x, c.y + s * 0.16),
                pt(c.x + s * 0.26, c.y - s * 0.14),
                w,
                color,
            );
        }
        Glyph::ChevronUp => {
            p.line(
                pt(c.x - s * 0.26, c.y + s * 0.14),
                pt(c.x, c.y - s * 0.16),
                w,
                color,
            );
            p.line(
                pt(c.x, c.y - s * 0.16),
                pt(c.x + s * 0.26, c.y + s * 0.14),
                w,
                color,
            );
        }
        Glyph::Sort => {
            p.line(
                pt(c.x - s * 0.30, c.y - s * 0.22),
                pt(c.x + s * 0.30, c.y - s * 0.22),
                w,
                color,
            );
            p.line(pt(c.x - s * 0.30, c.y), pt(c.x + s * 0.12, c.y), w, color);
            p.line(
                pt(c.x - s * 0.30, c.y + s * 0.22),
                pt(c.x - s * 0.04, c.y + s * 0.22),
                w,
                color,
            );
            p.polygon(
                &[
                    pt(c.x + s * 0.20, c.y + s * 0.08),
                    pt(c.x + s * 0.34, c.y + s * 0.08),
                    pt(c.x + s * 0.27, c.y + s * 0.28),
                ],
                color,
            );
        }
        Glyph::Properties => {
            // Sliders.
            for (i, frac) in [0.62f32, 0.30, 0.78].iter().enumerate() {
                let y = c.y - s * 0.24 + i as f32 * s * 0.24;
                p.line(pt(c.x - s * 0.32, y), pt(c.x + s * 0.32, y), w * 0.9, color);
                p.circle(pt(c.x - s * 0.32 + s * 0.64 * frac, y), s * 0.09, color);
            }
        }
        Glyph::Check => {
            p.line(
                pt(c.x - s * 0.28, c.y + s * 0.02),
                pt(c.x - s * 0.08, c.y + s * 0.24),
                w * 1.15,
                color,
            );
            p.line(
                pt(c.x - s * 0.08, c.y + s * 0.24),
                pt(c.x + s * 0.30, c.y - s * 0.24),
                w * 1.15,
                color,
            );
        }
    }
}

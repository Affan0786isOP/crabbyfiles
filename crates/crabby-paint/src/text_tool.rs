//! Text tool: an in-canvas text entry that rasterizes into the
//! active layer on commit (like classic Paint — the result is
//! pixels, not an editable text layer; see `document`).
//!
//! Glyphs come from the suite text engine (`crabby-text`): the
//! same UI font the chrome draws with, rasterized to alpha
//! coverage and blended source-over in the entry's colour, so
//! layer opacity/blend/mask apply at composite time exactly as
//! they do for brush strokes. Bold is the suite's synthetic
//! bold (a second strike offset by a fraction of the size),
//! labelled as such in the GUI — there is no bold face lookup.
//!
//! The family comes from the font picker (`font_picker`):
//! any installed family the text engine can rasterize, with
//! the UI font as the default and the embedded face as the
//! floor. Honest limits: no IME/composition handling beyond
//! the platform's committed text events, no kerning/shaping
//! beyond per-glyph advances (matching chrome text), bold is
//! synthetic (no bold-face lookup), and committed text cannot
//! be re-edited as text.

use crabby_text::Font;

use crate::canvas::Canvas;

/// Font-size range the GUI slider offers, in canvas pixels.
pub const TEXT_SIZE_MIN: f32 = 12.0;
pub const TEXT_SIZE_MAX: f32 = 96.0;
/// Cap on typed characters per entry, so a stuck key cannot
/// grow the entry (or a commit) without bound.
pub const TEXT_MAX_CHARS: usize = 512;

pub fn clamp_text_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(TEXT_SIZE_MIN, TEXT_SIZE_MAX)
    } else {
        32.0
    }
}

/// One in-progress text entry. `(x, y)` is the top-left of the
/// text box in canvas coordinates; lines flow downward.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEntry {
    pub x: f32,
    pub y: f32,
    pub text: String,
    /// Em size in canvas pixels.
    pub size: f32,
    /// Synthetic bold (offset second strike), as in chrome text.
    pub bold: bool,
    /// ARGB fill colour (the foreground colour at commit time
    /// is copied in by the GUI before rasterizing).
    pub color: u32,
    /// Chosen font family (font picker), copied in by the GUI
    /// at commit time. Empty means the suite UI font — the
    /// pre-picker behaviour, kept as the default.
    pub family: String,
}

impl TextEntry {
    pub fn new(x: f32, y: f32, size: f32, bold: bool, color: u32) -> Self {
        Self {
            x,
            y,
            text: String::new(),
            size: clamp_text_size(size),
            bold,
            color,
            family: String::new(),
        }
    }

    /// Insert committed text (platform `Text` events). Control
    /// characters are dropped; `\n`/`\r` become line breaks.
    /// Returns how many characters were inserted.
    pub fn insert(&mut self, s: &str) -> usize {
        let mut added = 0;
        for c in s.chars() {
            if self.text.chars().count() >= TEXT_MAX_CHARS {
                break;
            }
            match c {
                '\n' | '\r' => {
                    self.text.push('\n');
                    added += 1;
                }
                c if c.is_control() => {}
                c => {
                    self.text.push(c);
                    added += 1;
                }
            }
        }
        added
    }

    pub fn newline(&mut self) {
        self.insert("\n");
    }

    /// Delete the last character (a line break counts as one).
    pub fn backspace(&mut self) -> bool {
        self.text.pop().is_some()
    }

    /// Nothing worth committing: empty, or whitespace/line
    /// breaks only. Such an entry commits no pixels and must
    /// not create an undo step.
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub fn line_count(&self) -> usize {
        self.text.split('\n').count()
    }

    /// Line height in canvas pixels.
    pub fn line_height(&self) -> f32 {
        self.size * 1.25
    }
}

/// Measured box `(width, height)` of an entry in canvas pixels:
/// widest line by glyph advances (plus the bold offset), and
/// one line height per line.
pub fn measure_entry(font: &Font, entry: &TextEntry) -> (f32, f32) {
    let bold_dx = if entry.bold {
        bold_offset(entry.size)
    } else {
        0.0
    };
    let width = entry
        .text
        .split('\n')
        .map(|line| font.measure(line, entry.size))
        .fold(0.0f32, f32::max)
        + bold_dx;
    (width, entry.line_count() as f32 * entry.line_height())
}

/// Horizontal offset of the synthetic-bold second strike.
fn bold_offset(size: f32) -> f32 {
    (size * 0.035).round().max(1.0)
}

/// Rasterize an entry into a canvas, blending glyph coverage
/// in the entry colour. Returns the number of canvas pixels
/// touched (coverage > 0, in bounds). A blank entry touches
/// nothing. Text running off the canvas edge is clipped.
pub fn rasterize_entry(canvas: &mut Canvas, font: &Font, entry: &TextEntry) -> usize {
    if entry.is_blank() {
        return 0;
    }
    let size = entry.size.clamp(4.0, 512.0);
    let ascent = font.ascender() as f32 / font.units_per_em().max(1) as f32 * size;
    let ascent = if ascent > 1.0 { ascent } else { size * 0.8 };
    let base_alpha = (entry.color >> 24) & 0xff;
    if base_alpha == 0 {
        return 0;
    }
    let strikes: &[f32] = if entry.bold {
        &[0.0, bold_offset(size)]
    } else {
        &[0.0]
    };
    let mut touched = 0usize;
    for (row, line) in entry.text.split('\n').enumerate() {
        let baseline = entry.y + ascent + row as f32 * entry.line_height();
        let mut pen = entry.x;
        for ch in line.chars() {
            let gid = font.glyph_id(ch);
            let bmp = font.rasterize(gid, size);
            if !bmp.is_empty() {
                for dx in strikes {
                    let origin_x = (pen + *dx).round() as i32 + bmp.left;
                    let origin_y = baseline.round() as i32 - bmp.top;
                    for by in 0..bmp.height {
                        for bx in 0..bmp.width {
                            let coverage = bmp.at(bx, by) as u32;
                            if coverage == 0 {
                                continue;
                            }
                            let a = coverage * base_alpha / 255;
                            if a == 0 {
                                continue;
                            }
                            let (px, py) = (origin_x + bx as i32, origin_y + by as i32);
                            if px < 0
                                || py < 0
                                || px >= canvas.width as i32
                                || py >= canvas.height as i32
                            {
                                continue;
                            }
                            canvas.set(px, py, (entry.color & 0x00ff_ffff) | (a << 24));
                            touched += 1;
                        }
                    }
                }
            }
            pen += font.advance_px(gid, size);
        }
    }
    touched
}

/// Commit an entry using the suite UI font (system font with
/// the embedded fallback, exactly what chrome text uses).
/// Returns pixels touched; 0 for a blank entry or if no font
/// could be loaded at all.
pub fn commit_entry(canvas: &mut Canvas, entry: &TextEntry) -> usize {
    if entry.is_blank() {
        return 0;
    }
    match crabby_text::load_ui_font() {
        Some(font) => rasterize_entry(canvas, &font, entry),
        None => 0,
    }
}

/// Commit an entry in a specific face — the font picker's
/// chosen family, already resolved to a loadable font by
/// `font_picker::FontCatalog::resolve`. Same rasterizer,
/// same blending; only the glyphs change.
pub fn commit_entry_with_font(canvas: &mut Canvas, entry: &TextEntry, font: &Font) -> usize {
    rasterize_entry(canvas, font, entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{DocHistory, Document};

    const WHITE: u32 = 0xffff_ffff;
    const INK: u32 = 0xff10_243e;

    fn font() -> Font {
        crabby_text::load_ui_font().expect("UI font (embedded fallback) loads")
    }

    fn entry(text: &str, size: f32, color: u32) -> TextEntry {
        let mut e = TextEntry::new(20.0, 20.0, size, false, color);
        e.insert(text);
        e
    }

    fn changed_pixels(before: &Canvas, after: &Canvas) -> Vec<(i32, i32, u32)> {
        let mut out = Vec::new();
        for y in 0..after.height as i32 {
            for x in 0..after.width as i32 {
                let (a, b) = (before.get(x, y).unwrap(), after.get(x, y).unwrap());
                if a != b {
                    out.push((x, y, b));
                }
            }
        }
        out
    }

    #[test]
    fn commit_rasterizes_pixels_in_expected_region() {
        let f = font();
        let mut canvas = Canvas::new(320, 160, WHITE);
        let before = canvas.clone();
        let e = entry("Crabby", 48.0, INK);
        let touched = rasterize_entry(&mut canvas, &f, &e);
        assert!(touched > 200, "glyph coverage touched {touched} px");
        let changed = changed_pixels(&before, &canvas);
        assert!(!changed.is_empty());
        let (w, h) = measure_entry(&f, &e);
        for (x, y, _) in &changed {
            assert!(
                *x >= 15 && (*x as f32) < 20.0 + w + 4.0,
                "x={x} outside text box width {w}"
            );
            assert!(
                *y >= 15 && (*y as f32) < 20.0 + h + 12.0,
                "y={y} outside text box height {h}"
            );
        }
        // Far corner untouched.
        assert_eq!(canvas.get(310, 150), Some(WHITE));
    }

    #[test]
    fn empty_and_whitespace_entries_commit_nothing() {
        let f = font();
        for text in ["", "   ", "\n\n", " \n "] {
            let mut canvas = Canvas::new(120, 80, WHITE);
            let e = entry(text, 32.0, INK);
            assert!(e.is_blank(), "{text:?}");
            assert_eq!(rasterize_entry(&mut canvas, &f, &e), 0);
            assert!(canvas.pixels.iter().all(|p| *p == WHITE));
        }
    }

    #[test]
    fn size_and_color_are_respected() {
        let f = font();
        // Colour: fully covered pixels take the entry colour.
        let mut canvas = Canvas::new(320, 160, WHITE);
        rasterize_entry(&mut canvas, &f, &entry("MMMM", 64.0, 0xffc0_392b));
        let exact = canvas.pixels.iter().filter(|p| **p == 0xffc0_392b).count();
        assert!(exact > 100, "solid colour pixels: {exact}");
        // Size: a 72px entry covers far more than a 16px one,
        // and measures wider/taller.
        let small = entry("Crabby Paint", 16.0, INK);
        let large = entry("Crabby Paint", 72.0, INK);
        let (sw, sh) = measure_entry(&f, &small);
        let (lw, lh) = measure_entry(&f, &large);
        assert!(lw > sw * 3.0 && lh > sh * 3.0, "{sw}x{sh} vs {lw}x{lh}");
        let mut c1 = Canvas::new(640, 200, WHITE);
        let mut c2 = Canvas::new(640, 200, WHITE);
        let t1 = rasterize_entry(&mut c1, &f, &small);
        let t2 = rasterize_entry(&mut c2, &f, &large);
        assert!(t2 > t1 * 4, "touched small={t1} large={t2}");
    }

    #[test]
    fn bold_thickens_and_multiline_stacks() {
        let f = font();
        let plain = entry("Crabby", 48.0, INK);
        let mut bold = plain.clone();
        bold.bold = true;
        let mut c1 = Canvas::new(320, 160, WHITE);
        let mut c2 = Canvas::new(320, 160, WHITE);
        rasterize_entry(&mut c1, &f, &plain);
        rasterize_entry(&mut c2, &f, &bold);
        let solid = |c: &Canvas| c.pixels.iter().filter(|p| **p == INK).count();
        assert!(
            solid(&c2) > solid(&c1),
            "bold solid {} vs plain {}",
            solid(&c2),
            solid(&c1)
        );

        // Two lines paint in both line bands, second below first.
        let mut canvas = Canvas::new(320, 200, WHITE);
        let before = canvas.clone();
        let e = entry("Top\nBottom", 40.0, INK);
        assert_eq!(e.line_count(), 2);
        rasterize_entry(&mut canvas, &f, &e);
        let changed = changed_pixels(&before, &canvas);
        let band = |y0: i32, y1: i32| {
            changed
                .iter()
                .filter(|(_, y, _)| *y >= y0 && *y < y1)
                .count()
        };
        assert!(band(20, 70) > 50, "first line band");
        assert!(band(70, 130) > 50, "second line band");
    }

    #[test]
    fn editing_insert_backspace_and_cap() {
        let mut e = TextEntry::new(0.0, 0.0, 32.0, false, INK);
        assert_eq!(e.insert("Crab"), 4);
        e.newline();
        assert_eq!(e.insert("by\u{7}"), 2, "control chars dropped");
        assert_eq!(e.text, "Crab\nby");
        assert!(e.backspace());
        assert!(e.backspace());
        assert!(e.backspace(), "backspace removes the line break");
        assert_eq!(e.text, "Crab");
        let mut big = TextEntry::new(0.0, 0.0, 32.0, false, INK);
        big.insert(&"x".repeat(TEXT_MAX_CHARS + 50));
        assert_eq!(big.text.chars().count(), TEXT_MAX_CHARS);
        assert_eq!(clamp_text_size(4.0), TEXT_SIZE_MIN);
        assert_eq!(clamp_text_size(400.0), TEXT_SIZE_MAX);
    }

    #[test]
    fn commit_is_one_undo_step_on_the_active_layer() {
        // The GUI pattern: push history once, rasterize into the
        // active layer. Undo restores the pre-text document and
        // the text respects layer opacity at composite time.
        let mut doc = Document::new(320, 160, WHITE);
        assert!(doc.add_layer());
        let mut history = DocHistory::default();
        history.push(&doc);
        let touched = commit_entry(doc.active_canvas_mut(), &entry("Crabby", 48.0, INK));
        assert!(touched > 200, "commit_entry touched {touched}");
        assert_ne!(doc.flatten().pixels, vec![WHITE; 320 * 160]);
        // Half-opacity layer: solid ink pixels composite lighter.
        doc.layers[1].opacity = 0.5;
        let flat = doc.flatten();
        let darkest = flat.pixels.iter().map(|p| (p >> 16) & 0xff).min().unwrap();
        assert!(
            darkest > 0x60,
            "opacity lightened ink: min red {darkest:#x}"
        );
        doc.layers[1].opacity = 1.0;
        assert!(history.undo(&mut doc));
        assert!(doc.flatten().pixels.iter().all(|p| *p == WHITE));
        assert!(history.redo(&mut doc));
        assert!(doc.flatten().pixels.iter().any(|p| *p == INK));
    }

    #[test]
    fn chosen_family_changes_committed_glyphs() {
        // The font picker's promise: committing in a chosen
        // family paints that family's glyphs, not the UI
        // font's. Serif vs sans DejaVu must differ visibly.
        use crate::font_picker::FontCatalog;
        let mut db = crabby_text::FontDatabase::new();
        let mut added = 0;
        for path in [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
        ] {
            added += db.add_file(std::path::Path::new(path));
        }
        if added < 2 {
            return; // DejaVu not installed in this environment
        }
        let catalog = FontCatalog::from_database(db);
        let paint_in = |family: &str| {
            let resolved = catalog.resolve(Some(family)).expect("family resolves");
            assert!(!resolved.fell_back, "{family} must not fall back");
            let mut canvas = Canvas::new(480, 160, WHITE);
            let mut e = entry("Crabby Paint", 56.0, INK);
            e.family = family.to_string();
            let touched = commit_entry_with_font(&mut canvas, &e, &resolved.font);
            assert!(touched > 500, "{family} touched {touched}");
            canvas.pixels
        };
        let sans = paint_in("DejaVu Sans");
        let serif = paint_in("DejaVu Serif");
        let differing = sans.iter().zip(&serif).filter(|(a, b)| a != b).count();
        assert!(
            differing > 1000,
            "serif vs sans glyphs differ in {differing} px"
        );
    }

    #[test]
    fn off_canvas_text_clips_without_panicking() {
        let f = font();
        let mut canvas = Canvas::new(80, 60, WHITE);
        let mut e = entry("Crabby Paint", 48.0, INK);
        e.x = 60.0;
        e.y = 40.0;
        assert!(rasterize_entry(&mut canvas, &f, &e) > 0);
        e.x = -500.0;
        e.y = -500.0;
        assert_eq!(rasterize_entry(&mut canvas, &f, &e), 0);
    }
}

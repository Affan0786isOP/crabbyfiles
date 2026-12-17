//! Text tool: an in-canvas text entry that commits as a
//! retained, re-editable [`TextObject`] on the active layer
//! (see `document`). The object keeps the typed content,
//! position, family/size/bold/colour plus a cropped glyph
//! raster rendered from that model; flatten/export composite
//! the raster over the layer, merge-down bakes it into pixels,
//! and double-clicking the text re-opens the entry with the
//! old glyphs hidden until the edit commits or cancels.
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
//! floor. IME composition is modelled here too: the platform
//! layer's preedit/candidate events (XIM, Wayland
//! text-input-v3, Windows IMM, macOS marked text) land in
//! [`TextEntry::composition`] / [`TextEntry::candidates`],
//! render underlined after the committed text in the entry
//! preview, and only become committed text when the IME
//! commits them as ordinary text input; cancelling a
//! composition never touches committed text, and preedit is
//! never rasterized into a text object or the project file.
//! Honest limits: composition lives at the end of the entry
//! (the entry has no mid-text caret), no kerning/shaping
//! beyond per-glyph advances (matching chrome text), bold is
//! synthetic (no bold-face lookup), and glyphs come from the
//! single chosen face (no per-glyph fallback, so composing a
//! script the face lacks shows its missing-glyph boxes until
//! a covering family is picked).

use crabby_text::Font;

use crate::canvas::Canvas;
use crate::document::TextObject;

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

/// Snap a byte offset down to a char boundary of `s`.
fn snap_boundary(s: &str, pos: usize) -> usize {
    let mut pos = pos.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Drop control characters (including line breaks: a
/// composition is one inline run at the entry caret) from
/// IME-supplied text. Backends should not send them, but a
/// stray control must not corrupt the entry or the project.
fn sanitize_ime_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

/// One in-progress IME composition (preedit / marked text):
/// shown underlined after the committed text, not yet part
/// of it. `cursor` and `selection` are byte offsets into
/// `text`, always on char boundaries; `selection` is the
/// clause being converted (drawn highlighted with a thicker
/// underline, e.g. the current Japanese bunsetsu).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompositionState {
    pub text: String,
    pub cursor: usize,
    pub selection: Option<(usize, usize)>,
}

impl CompositionState {
    /// Sanitizing constructor: control characters dropped,
    /// text capped at `max_chars`, cursor/selection clamped
    /// onto char boundaries (a reversed or empty selection
    /// becomes `None`).
    pub fn new(
        raw: &str,
        cursor: usize,
        selection: Option<(usize, usize)>,
        max_chars: usize,
    ) -> Self {
        let text = sanitize_ime_text(raw, max_chars);
        let cursor = snap_boundary(&text, cursor);
        let selection = selection.and_then(|(a, b)| {
            let (a, b) = (snap_boundary(&text, a), snap_boundary(&text, b));
            (b > a).then_some((a, b))
        });
        Self {
            text,
            cursor,
            selection,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

/// IME candidate list for the current composition
/// (conversion choices). Only backends whose IME does not
/// draw its own candidate window supply one (Windows IMM);
/// elsewhere this stays `None` and the IME's own popup is
/// the UI. The GUI draws it as a popup under the entry box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CandidateList {
    pub items: Vec<String>,
    /// Index into `items` of the highlighted candidate.
    pub selected: usize,
    /// Index of the first item of the current page.
    pub page_start: usize,
    /// Items per page (0 = all on one page).
    pub page_size: usize,
}

/// Caps so a misbehaving IME cannot grow the popup (or the
/// entry) without bound.
pub const CANDIDATE_MAX_ITEMS: usize = 64;
pub const CANDIDATE_MAX_CHARS: usize = 64;

impl CandidateList {
    /// Sanitizing constructor: control characters dropped,
    /// empty/overlong items trimmed to the caps, indices
    /// clamped into range.
    pub fn new(items: Vec<String>, selected: usize, page_start: usize, page_size: usize) -> Self {
        let items: Vec<String> = items
            .iter()
            .map(|item| sanitize_ime_text(item, CANDIDATE_MAX_CHARS))
            .filter(|item| !item.is_empty())
            .take(CANDIDATE_MAX_ITEMS)
            .collect();
        let selected = selected.min(items.len().saturating_sub(1));
        let page_start = page_start.min(items.len().saturating_sub(1));
        Self {
            items,
            selected,
            page_start,
            page_size,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The visible page as `(index, text, is_selected)` rows.
    pub fn page(&self) -> Vec<(usize, &str, bool)> {
        let start = self.page_start.min(self.items.len());
        let size = if self.page_size == 0 {
            self.items.len() - start
        } else {
            self.page_size.min(self.items.len() - start)
        };
        (start..start + size)
            .map(|i| (i, self.items[i].as_str(), i == self.selected))
            .collect()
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
    /// In-progress IME composition at the end of `text`
    /// (the entry caret). Display-only: never rasterized,
    /// persisted, or counted as committed content.
    pub composition: Option<CompositionState>,
    /// Candidate list for `composition`, when the backend
    /// supplies one (Windows IMM). Display-only, like the
    /// composition itself.
    pub candidates: Option<CandidateList>,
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
            composition: None,
            candidates: None,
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
    /// A no-op while composing: the IME owns Backspace then
    /// (it edits the preedit), and deleting committed text
    /// under it would desync the composition.
    pub fn backspace(&mut self) -> bool {
        if self.is_composing() {
            return false;
        }
        self.text.pop().is_some()
    }

    /// True while an IME composition is in progress.
    pub fn is_composing(&self) -> bool {
        self.composition.as_ref().is_some_and(|c| !c.is_empty())
    }

    /// Replace the composition from a platform preedit
    /// event. `None` (or an empty composition) clears the
    /// preedit and its candidates: that is both the IME
    /// commit-clear and the IME cancel signal — committed
    /// text is untouched either way, and a commit's text
    /// arrives separately via [`TextEntry::commit_text`].
    /// The preedit is capped so committed + preedit never
    /// exceeds [`TEXT_MAX_CHARS`]. Returns true when the
    /// visible composition changed.
    pub fn set_composition(&mut self, composition: Option<CompositionState>) -> bool {
        let next = composition.and_then(|c| {
            let room = TEXT_MAX_CHARS.saturating_sub(self.text.chars().count());
            let c = CompositionState::new(&c.text, c.cursor, c.selection, room);
            (!c.is_empty()).then_some(c)
        });
        if next.is_none() {
            self.candidates = None;
        }
        let changed = self.composition != next;
        self.composition = next;
        changed
    }

    /// Replace the candidate list from a platform event.
    /// Ignored (cleared) when no composition is active, so a
    /// stale list cannot outlive its preedit.
    pub fn set_candidates(&mut self, candidates: Option<CandidateList>) -> bool {
        let next = if self.is_composing() {
            candidates.filter(|c| !c.is_empty())
        } else {
            None
        };
        let changed = self.candidates != next;
        self.candidates = next;
        changed
    }

    /// Cancel the composition locally (Esc while composing,
    /// focus loss): preedit and candidates go away, the
    /// committed text and the entry itself stay. Returns
    /// true when there was a composition to cancel.
    pub fn cancel_composition(&mut self) -> bool {
        let had = self.is_composing() || self.candidates.is_some();
        self.composition = None;
        self.candidates = None;
        had
    }

    /// Insert text the IME (or keyboard) committed: clears
    /// any composition first, so a commit that arrives
    /// before the backend's preedit-clear cannot leave the
    /// preedit displayed twice. Returns characters inserted.
    pub fn commit_text(&mut self, s: &str) -> usize {
        self.cancel_composition();
        self.insert(s)
    }

    /// Wayland `delete_surrounding_text`: the IME asks to
    /// delete `before` bytes before the caret and `after`
    /// bytes after it. The entry caret is at the end of the
    /// committed text, so only `before` can bite (snapped to
    /// a char boundary, never into the preedit); `after` is
    /// honestly a no-op. Returns characters deleted.
    pub fn delete_surrounding(&mut self, before: u32, _after: u32) -> usize {
        if before == 0 || self.text.is_empty() {
            return 0;
        }
        let keep = snap_boundary(&self.text, self.text.len().saturating_sub(before as usize));
        let deleted = self.text[keep..].chars().count();
        self.text.truncate(keep);
        deleted
    }

    /// What the entry preview shows: committed text with the
    /// preedit appended at the caret (end of the last line).
    pub fn display_text(&self) -> String {
        match &self.composition {
            Some(c) if !c.is_empty() => format!("{}{}", self.text, c.text),
            _ => self.text.clone(),
        }
    }

    /// Byte range of the preedit inside [`Self::display_text`],
    /// for the composition underline. `None` when not composing.
    pub fn composition_range(&self) -> Option<(usize, usize)> {
        self.composition
            .as_ref()
            .filter(|c| !c.is_empty())
            .map(|c| (self.text.len(), self.text.len() + c.text.len()))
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

/// Render an entry into a retained [`TextObject`] for a
/// `width` x `height` document: glyphs are rasterized on a
/// transparent canvas (clipped to the document, exactly as
/// the old rasterize-into-layer commit clipped) and cropped
/// to their ink bounding box. `None` for a blank entry or
/// one that touches no pixels (fully off-canvas / no ink),
/// so callers never store an invisible object or an undo
/// step for it. The returned id is 0 (unassigned);
/// `Document::add_text_object` assigns the real one.
pub fn make_text_object(
    entry: &TextEntry,
    font: &Font,
    width: u32,
    height: u32,
) -> Option<TextObject> {
    if entry.is_blank() || width == 0 || height == 0 {
        return None;
    }
    if !entry.x.is_finite() || !entry.y.is_finite() {
        return None;
    }
    // Normalise to what the model/persistence guarantees:
    // size in the GUI range, content within the entry cap,
    // so a hand-built entry cannot create an object its own
    // project file would refuse to load back.
    let mut owned = entry.clone();
    // Preedit is display-only: it must never reach the
    // retained object, even if the entry is committed
    // (click-away) mid-composition.
    owned.composition = None;
    owned.candidates = None;
    owned.size = clamp_text_size(owned.size);
    if owned.text.chars().count() > TEXT_MAX_CHARS {
        owned.text = owned.text.chars().take(TEXT_MAX_CHARS).collect();
    }
    let entry = &owned;
    let mut full = Canvas::new(width, height, 0x0000_0000);
    if rasterize_entry(&mut full, font, entry) == 0 {
        return None;
    }
    // Ink bounding box (alpha > 0).
    let (mut x0, mut y0) = (width as i32, height as i32);
    let (mut x1, mut y1) = (-1i32, -1i32);
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            if (full.pixels[(y as u32 * width + x as u32) as usize] >> 24) != 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x1 < x0 || y1 < y0 {
        return None;
    }
    let (rw, rh) = ((x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32);
    let mut pixels = vec![0u32; (rw * rh) as usize];
    for y in 0..rh as i32 {
        for x in 0..rw as i32 {
            pixels[(y as u32 * rw + x as u32) as usize] =
                full.pixels[((y0 + y) as u32 * width + (x0 + x) as u32) as usize];
        }
    }
    let (mw, mh) = measure_entry(font, entry);
    Some(TextObject {
        id: 0,
        x: entry.x,
        y: entry.y,
        text: entry.text.clone(),
        size: entry.size,
        bold: entry.bold,
        color: entry.color,
        family: entry.family.clone(),
        // Hit bounds cover the measured box and any ink that
        // overhangs it (italic-ish bearings, descenders).
        width: mw.max((x1 as f32 + 1.0 - entry.x).max(0.0)),
        height: mh.max((y1 as f32 + 1.0 - entry.y).max(0.0)),
        raster_origin_x: x0,
        raster_origin_y: y0,
        raster: Canvas::from_pixels(rw, rh, pixels)?,
    })
}

/// Like [`make_text_object`], resolving the suite UI font.
/// `None` when blank/off-canvas or no font loads at all.
pub fn make_text_object_ui_font(entry: &TextEntry, width: u32, height: u32) -> Option<TextObject> {
    let font = crabby_text::load_ui_font()?;
    make_text_object(entry, &font, width, height)
}

/// The editable entry for re-opening an object (double-click):
/// every model field round-trips into the entry.
pub fn entry_from_object(obj: &TextObject) -> TextEntry {
    TextEntry {
        x: obj.x,
        y: obj.y,
        text: obj.text.clone(),
        size: clamp_text_size(obj.size),
        bold: obj.bold,
        color: obj.color,
        family: obj.family.clone(),
        composition: None,
        candidates: None,
    }
}

/// Rasterize an entry straight into a canvas using the suite
/// UI font (the pre-editable-text commit). Kept for callers
/// that explicitly want pixels; the GUI now commits retained
/// objects via [`make_text_object`]. Returns pixels touched;
/// 0 for a blank entry or if no font could be loaded.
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
    #[test]
    fn editable_text_object_lifecycle_create_edit_move_delete_undo() {
        let f = font();
        let mut doc = Document::new(480, 240, WHITE);
        assert!(doc.add_layer()); // text lives on layer 1
        let mut history = DocHistory::default();

        // Create: retained on the layer, layer pixels untouched,
        // flatten (the export image) shows the ink.
        history.push(&doc);
        let mut e = entry("Crabby", 48.0, INK);
        e.family = "DejaVu Sans".into();
        let obj = make_text_object(&e, &f, doc.width, doc.height).expect("object renders");
        assert!(
            obj.width > 80.0 && obj.height > 40.0,
            "bounds {}x{}",
            obj.width,
            obj.height
        );
        let id = doc.add_text_object(obj).expect("added");
        assert_eq!(doc.text_object_count(), 1);
        assert!(
            doc.layers[1].canvas.pixels.iter().all(|px| *px == 0),
            "commit must not rasterize into the layer"
        );
        let created = doc.flatten();
        assert!(created.pixels.iter().filter(|px| **px == INK).count() > 200);
        // Hit test finds it; empty canvas does not.
        assert_eq!(doc.find_text_at(30.0, 30.0), Some((1, id)));
        assert_eq!(doc.find_text_at(470.0, 230.0), None);
        let stored = doc.text_object(1, id).unwrap();
        assert_eq!(
            (
                stored.text.as_str(),
                stored.family.as_str(),
                stored.size,
                stored.color
            ),
            ("Crabby", "DejaVu Sans", 48.0, INK)
        );
        // While re-editing, the object is hidden from the
        // composite so the preview is the only copy.
        assert!(doc
            .flatten_excluding(Some((1, id)))
            .pixels
            .iter()
            .all(|px| *px == WHITE));

        // Edit: replace content + colour; old glyphs are gone
        // cleanly (no residue where the longer word was), and
        // the export pixels change.
        history.push(&doc);
        let mut edited = entry_from_object(doc.text_object(1, id).unwrap());
        edited.text = "Hi".into();
        edited.color = 0xffc0_392b;
        let replacement = make_text_object(&edited, &f, doc.width, doc.height).unwrap();
        assert!(doc.replace_text_object(1, id, replacement));
        let after_edit = doc.flatten();
        assert_ne!(
            after_edit.pixels, created.pixels,
            "export pixels change after edit"
        );
        assert_ne!(
            crate::encode_png_rgba(&after_edit.pixels, after_edit.width, after_edit.height),
            crate::encode_png_rgba(&created.pixels, created.width, created.height),
            "exported PNG bytes change after edit"
        );
        assert!(
            after_edit.pixels.iter().all(|px| *px != INK),
            "old ink colour must not linger after re-edit"
        );
        assert!(after_edit.pixels.contains(&0xffc0_392b));
        // Right side of the old word's box is clean again.
        for y in 20..80 {
            for x in 220..420 {
                assert_eq!(after_edit.get(x, y), Some(WHITE), "residue at {x},{y}");
            }
        }

        // Move: ink follows, origin is clean.
        history.push(&doc);
        assert!(doc.move_text_object(1, id, 300.0, 150.0));
        let moved = doc.flatten();
        assert_eq!(doc.find_text_at(310.0, 160.0), Some((1, id)));
        assert_eq!(doc.find_text_at(30.0, 30.0), None);
        for y in 20..90 {
            for x in 20..160 {
                assert_eq!(moved.get(x, y), Some(WHITE), "move residue at {x},{y}");
            }
        }
        assert!(moved.pixels.contains(&0xffc0_392b));

        // Delete, then walk the whole history back and forth:
        // delete -> move -> edit -> create, each one undo step.
        history.push(&doc);
        assert!(doc.remove_text_object(1, id).is_some());
        assert!(doc.flatten().pixels.iter().all(|px| *px == WHITE));
        assert!(history.undo(&mut doc)); // un-delete
        assert_eq!(doc.text_object(1, id).unwrap().text, "Hi");
        assert!(history.undo(&mut doc)); // un-move
        assert_eq!(doc.text_object(1, id).unwrap().x, 20.0);
        assert!(history.undo(&mut doc)); // un-edit
        assert_eq!(doc.text_object(1, id).unwrap().text, "Crabby");
        assert_eq!(doc.flatten().pixels, created.pixels);
        assert!(history.undo(&mut doc)); // un-create
        assert_eq!(doc.text_object_count(), 0);
        assert!(history.redo(&mut doc));
        assert_eq!(doc.text_object(1, id).unwrap().text, "Crabby");
        assert_eq!(doc.flatten().pixels, created.pixels);
    }

    #[test]
    fn merge_down_and_duplicate_handle_text_objects() {
        let f = font();
        let mut doc = Document::new(320, 160, WHITE);
        // Text on the background, then a translucent layer with
        // its own text merged over it.
        let below = make_text_object(&entry("below", 40.0, INK), &f, 320, 160).unwrap();
        let below_id = doc.add_text_object(below).unwrap();
        assert!(doc.add_layer());
        doc.active_canvas_mut().clear(0x8040_80c0);
        let top = make_text_object(&entry("top", 40.0, 0xffc0_392b), &f, 320, 160).unwrap();
        let top_id = doc.add_text_object(top).unwrap();
        doc.layers[1].opacity = 0.5;
        let before = doc.flatten().pixels;
        assert!(doc.merge_down());
        assert_eq!(doc.layers.len(), 1);
        assert_eq!(doc.text_object_count(), 0, "merge bakes text to pixels");
        assert_eq!(
            doc.flatten().pixels,
            before,
            "merged export matches pre-merge"
        );
        assert!(doc.text_object(0, below_id).is_none());
        assert!(doc.text_object(0, top_id).is_none());

        // Duplicate: copies are independent objects with fresh ids.
        let mut doc = Document::new(320, 160, WHITE);
        doc.add_layer();
        let obj = make_text_object(&entry("copy me", 40.0, INK), &f, 320, 160).unwrap();
        let id = doc.add_text_object(obj).unwrap();
        assert!(doc.duplicate_active());
        assert_eq!(doc.text_object_count(), 2);
        let copy_id = doc.layers[2].text_objects[0].id;
        assert_ne!(copy_id, id);
        assert!(doc.remove_text_object(2, copy_id).is_some());
        assert!(
            doc.text_object(1, id).is_some(),
            "original survives copy delete"
        );
        // Deleting a layer deletes its text with it.
        doc.active = 1;
        assert!(doc.delete_active());
        assert_eq!(doc.text_object_count(), 0);
    }

    #[test]
    fn blank_and_off_canvas_entries_make_no_object() {
        let f = font();
        assert!(make_text_object(&entry("   ", 40.0, INK), &f, 320, 160).is_none());
        let mut off = entry("Crabby", 40.0, INK);
        off.x = -500.0;
        off.y = -500.0;
        assert!(make_text_object(&off, &f, 320, 160).is_none());
        // Layer opacity/mask gate text exactly like pixels.
        let mut doc = Document::new(320, 160, WHITE);
        doc.add_layer();
        let obj = make_text_object(&entry("Crabby", 48.0, INK), &f, 320, 160).unwrap();
        doc.add_text_object(obj).unwrap();
        doc.layers[1].add_mask(0);
        assert!(
            doc.flatten().pixels.iter().all(|px| *px == WHITE),
            "mask hides text"
        );
        // Applying the (hide-all) mask bakes text away with it.
        assert!(doc.apply_active_mask());
        assert_eq!(doc.text_object_count(), 0);
        assert!(doc.flatten().pixels.iter().all(|px| *px == WHITE));
    }
    #[test]
    fn composition_lifecycle_commit_cancel_and_display() {
        let mut e = entry("fresh ", 40.0, INK);
        assert!(!e.is_composing());
        // Preedit arrives (Japanese conversion in progress):
        // display shows it after the committed text, the
        // committed text itself is untouched.
        let comp = CompositionState::new("にほんご", 12, Some((0, 6)), TEXT_MAX_CHARS);
        assert!(e.set_composition(Some(comp)));
        assert!(e.is_composing());
        assert_eq!(e.text, "fresh ");
        assert_eq!(e.display_text(), "fresh にほんご");
        assert_eq!(e.composition_range(), Some((6, 18)));
        // Same preedit again: no visible change.
        let comp = CompositionState::new("にほんご", 12, Some((0, 6)), TEXT_MAX_CHARS);
        assert!(!e.set_composition(Some(comp)));
        // Candidates ride along only while composing.
        let cands = CandidateList::new(
            vec!["日本語".into(), "にほんご".into(), "日本".into()],
            0,
            0,
            0,
        );
        assert!(e.set_candidates(Some(cands)));
        assert_eq!(e.candidates.as_ref().unwrap().page().len(), 3);
        assert!(e.candidates.as_ref().unwrap().page()[0].2);
        // Backspace is the IME's while composing.
        assert!(!e.backspace());
        assert_eq!(e.text, "fresh ");
        // Commit: the converted text lands, preedit and
        // candidates clear in the same step (commit-before-
        // clear ordering cannot double-display).
        assert_eq!(e.commit_text("日本語"), 3);
        assert_eq!(e.text, "fresh 日本語");
        assert!(!e.is_composing());
        assert!(e.candidates.is_none());
        assert_eq!(e.display_text(), "fresh 日本語");
        // Cancel: preedit goes, committed text and entry stay.
        e.set_composition(Some(CompositionState::new(
            "かんじ",
            9,
            None,
            TEXT_MAX_CHARS,
        )));
        assert!(e.cancel_composition());
        assert_eq!(e.text, "fresh 日本語");
        assert!(!e.cancel_composition(), "nothing left to cancel");
        // Preedit-clear event (IME cancel / commit-clear):
        // same, and candidates cannot outlive it.
        e.set_composition(Some(CompositionState::new("かん", 6, None, TEXT_MAX_CHARS)));
        e.set_candidates(Some(CandidateList::new(vec!["漢".into()], 0, 0, 0)));
        assert!(e.set_composition(None));
        assert!(e.candidates.is_none());
        assert_eq!(e.text, "fresh 日本語");
        // Candidates with no composition are dropped.
        assert!(!e.set_candidates(Some(CandidateList::new(vec!["漢".into()], 0, 0, 0,))));
        assert!(e.candidates.is_none());
    }

    #[test]
    fn composition_sanitizes_clamps_and_never_bakes() {
        let f = font();
        // Controls/newlines dropped, cursor and selection
        // snapped onto char boundaries, reversed selection
        // discarded, cap honoured.
        let c = CompositionState::new("に\nほ\u{7}ん", 4, Some((9, 3)), 2);
        assert_eq!(c.text, "にほ");
        assert_eq!(c.cursor, 3, "cursor snapped to boundary");
        assert_eq!(c.selection, None);
        // Committed + preedit share the entry cap.
        let mut e = TextEntry::new(20.0, 20.0, 40.0, false, INK);
        e.insert(&"x".repeat(TEXT_MAX_CHARS - 2));
        e.set_composition(Some(CompositionState::new(
            "にほんご",
            12,
            Some((0, 12)),
            TEXT_MAX_CHARS,
        )));
        assert_eq!(
            e.composition.as_ref().unwrap().text.chars().count(),
            2,
            "preedit truncated to the remaining room"
        );
        // Preedit never reaches a retained object or raster:
        // committing mid-composition stores committed text only.
        let mut e = entry("Crabby", 48.0, INK);
        e.set_composition(Some(CompositionState::new(
            "にほん",
            9,
            None,
            TEXT_MAX_CHARS,
        )));
        let obj = make_text_object(&e, &f, 480, 240).expect("object renders");
        assert_eq!(obj.text, "Crabby", "preedit not persisted");
        let plain = make_text_object(&entry("Crabby", 48.0, INK), &f, 480, 240).unwrap();
        assert_eq!(obj.raster.pixels, plain.raster.pixels);
        assert_eq!((obj.width, obj.height), (plain.width, plain.height));
        // A preedit-only entry is still blank: click-away
        // commits nothing and creates no undo-worthy object.
        let mut e = TextEntry::new(20.0, 20.0, 40.0, false, INK);
        e.set_composition(Some(CompositionState::new(
            "にほん",
            9,
            None,
            TEXT_MAX_CHARS,
        )));
        assert!(e.is_blank());
        assert!(make_text_object(&e, &f, 480, 240).is_none());
        // Candidate sanitizing: empties/controls dropped,
        // indices clamped, page window honoured.
        let cands = CandidateList::new(
            vec![
                "".into(),
                "日\u{1}本".into(),
                "二本".into(),
                "日本語".into(),
            ],
            99,
            1,
            2,
        );
        assert_eq!(cands.items, vec!["日本", "二本", "日本語"]);
        assert_eq!(cands.selected, 2);
        let page = cands.page();
        assert_eq!(page.len(), 2);
        assert_eq!(page[0], (1, "二本", false));
        assert_eq!(page[1], (2, "日本語", true));
    }

    #[test]
    fn delete_surrounding_only_bites_before_the_caret() {
        let mut e = entry("fresh 日本語", 40.0, INK);
        // Delete 3 bytes before the caret = the last char.
        assert_eq!(e.delete_surrounding(3, 0), 1);
        assert_eq!(e.text, "fresh 日本");
        // Mid-character byte counts snap down, never split.
        assert_eq!(e.delete_surrounding(4, 0), 2);
        assert_eq!(e.text, "fresh ");
        // Nothing after the caret: `after` is a no-op, and
        // over-deleting stops at the start.
        assert_eq!(e.delete_surrounding(0, 100), 0);
        assert_eq!(e.delete_surrounding(10_000, 0), 6);
        assert_eq!(e.text, "");
        assert_eq!(e.delete_surrounding(5, 0), 0);
    }
}

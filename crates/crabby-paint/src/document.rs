//! Layered document model for Crabby Paint: named layers with
//! visibility, opacity and blend modes, a rectangular selection
//! with copy/cut/paste, and a bounded document undo history.
//!
//! Layers composite bottom-to-top over transparency. The bottom
//! layer normally starts opaque (the page); upper layers start
//! transparent so the eraser can genuinely erase to transparency
//! there. Flattening produces the single [`Canvas`] that PNG/BMP
//! export writes, so exports always match what the editor shows.
//!
//! Blend modes are per-channel arithmetic (Normal, Multiply, Screen,
//! Overlay, Darken, Lighten, Difference, Exclusion, Hard/Soft Light,
//! Color Dodge/Burn). Layers may carry a grayscale mask (255 = fully
//! shown, 0 = hidden) honoured by flatten/merge and transformed with
//! the layer. Honest limits: no text layers (the text tool rasterizes
//! into the active layer) and no adjustment layers;
//! adjustments apply destructively to the active layer (undoable).

use crate::canvas::{blend_over, Canvas};

/// How a layer combines with the composite beneath it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
    Exclusion,
    HardLight,
    SoftLight,
    ColorDodge,
    ColorBurn,
}

impl BlendMode {
    pub const ALL: [BlendMode; 12] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
    ];
    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Multiply => "Multiply",
            BlendMode::Screen => "Screen",
            BlendMode::Overlay => "Overlay",
            BlendMode::Darken => "Darken",
            BlendMode::Lighten => "Lighten",
            BlendMode::Difference => "Difference",
            BlendMode::Exclusion => "Exclusion",
            BlendMode::HardLight => "Hard Light",
            BlendMode::SoftLight => "Soft Light",
            BlendMode::ColorDodge => "Color Dodge",
            BlendMode::ColorBurn => "Color Burn",
        }
    }
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|m| *m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    fn channel(self, dst: u32, src: u32) -> u32 {
        match self {
            BlendMode::Normal => src,
            BlendMode::Multiply => dst * src / 255,
            BlendMode::Screen => 255 - (255 - dst) * (255 - src) / 255,
            BlendMode::Overlay => {
                if dst < 128 {
                    2 * dst * src / 255
                } else {
                    255 - 2 * (255 - dst) * (255 - src) / 255
                }
            }
            BlendMode::Darken => dst.min(src),
            BlendMode::Lighten => dst.max(src),
            BlendMode::Difference => dst.abs_diff(src),
            BlendMode::Exclusion => {
                // dst + src - 2*dst*src/255, in u32 (max 510 fits).
                (dst + src).saturating_sub(2 * dst * src / 255).min(255)
            }
            BlendMode::HardLight => {
                if src < 128 {
                    2 * dst * src / 255
                } else {
                    255 - 2 * (255 - dst) * (255 - src) / 255
                }
            }
            BlendMode::SoftLight => {
                let d = dst as f32 / 255.0;
                let s = src as f32 / 255.0;
                let out = if s <= 0.5 {
                    d - (1.0 - 2.0 * s) * d * (1.0 - d)
                } else {
                    let g = if d <= 0.25 {
                        ((16.0 * d - 12.0) * d + 4.0) * d
                    } else {
                        d.sqrt()
                    };
                    d + (2.0 * s - 1.0) * (g - d)
                };
                (out.clamp(0.0, 1.0) * 255.0).round() as u32
            }
            BlendMode::ColorDodge => {
                if src >= 255 {
                    255
                } else {
                    (dst * 255 / (255 - src)).min(255)
                }
            }
            BlendMode::ColorBurn => {
                if src == 0 {
                    0
                } else {
                    255 - ((255 - dst) * 255 / src).min(255)
                }
            }
        }
    }
}

/// Blend one layer pixel over the composite beneath it, honouring
/// layer opacity (0..=1) and the layer pixel's own alpha.
pub fn blend_layer_pixel(dst: u32, src: u32, opacity: f32, mode: BlendMode) -> u32 {
    let src_a = ((src >> 24) & 0xff) as f32 * opacity.clamp(0.0, 1.0);
    if src_a <= 0.5 {
        return dst;
    }
    if mode == BlendMode::Normal {
        let a = src_a.round() as u32;
        return blend_over(dst, (src & 0x00ff_ffff) | (a << 24));
    }
    let t = src_a / 255.0;
    let dst_a = (dst >> 24) & 0xff;
    let out_a = (src_a + dst_a as f32 * (1.0 - t)).round() as u32;
    let chan = |shift: u32| -> u32 {
        let d = (dst >> shift) & 0xff;
        let s = (src >> shift) & 0xff;
        let blended = mode.channel(d, s) as f32;
        // Where the backdrop is transparent there is nothing to
        // blend with, so fall back to the source colour.
        let base = if dst_a == 0 { s as f32 } else { blended };
        (d as f32 * (1.0 - t) + base * t).round() as u32
    };
    (out_a.min(255) << 24) | (chan(16) << 16) | (chan(8) << 8) | chan(0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub canvas: Canvas,
    pub visible: bool,
    /// 0.0..=1.0
    pub opacity: f32,
    pub blend: BlendMode,
    /// Optional grayscale mask, one byte per canvas pixel
    /// (255 = fully shown, 0 = fully hidden). `None` = no mask.
    /// A mask whose length no longer matches the canvas (should not
    /// happen through Document transforms) is ignored, not panicked on.
    pub mask: Option<Vec<u8>>,
}

impl Layer {
    pub fn new(name: impl Into<String>, canvas: Canvas) -> Self {
        Self {
            name: name.into(),
            canvas,
            visible: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
            mask: None,
        }
    }
    pub fn has_mask(&self) -> bool {
        self.mask
            .as_ref()
            .is_some_and(|m| m.len() == self.canvas.pixels.len())
    }
    /// Add (or reset) a mask filled with `value` (255 = reveal all,
    /// 0 = hide all, the two mainstream starting points).
    pub fn add_mask(&mut self, value: u8) {
        self.mask = Some(vec![value; self.canvas.pixels.len()]);
    }
    pub fn remove_mask(&mut self) -> bool {
        self.mask.take().is_some()
    }
    /// Invert the mask in place. False when there is no usable mask.
    pub fn invert_mask(&mut self) -> bool {
        if !self.has_mask() {
            return false;
        }
        if let Some(m) = &mut self.mask {
            for v in m.iter_mut() {
                *v = 255 - *v;
            }
        }
        true
    }
    /// Mask value at a pixel; 255 when unmasked or out of bounds.
    pub fn mask_at(&self, x: u32, y: u32) -> u8 {
        if !self.has_mask() || x >= self.canvas.width || y >= self.canvas.height {
            return 255;
        }
        self.mask.as_ref().unwrap()[(y * self.canvas.width + x) as usize]
    }
    /// Paint into the mask with a soft round brush toward `value`
    /// (255 reveals, 0 hides); `strength` 0..=1 scales each stamp.
    /// Creates a reveal-all mask first if none exists, so painting a
    /// mask never silently does nothing. Returns pixels touched.
    pub fn paint_mask_stamp(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        value: u8,
        strength: f32,
    ) -> usize {
        if !self.has_mask() {
            self.add_mask(255);
        }
        let (w, h) = (self.canvas.width as i32, self.canvas.height as i32);
        let r = radius.max(0.5);
        let strength = strength.clamp(0.0, 1.0);
        let mut touched = 0;
        let mask = self.mask.as_mut().unwrap();
        for y in (cy - r - 1.0).floor() as i32..=(cy + r + 1.0).ceil() as i32 {
            for x in (cx - r - 1.0).floor() as i32..=(cx + r + 1.0).ceil() as i32 {
                if x < 0 || y < 0 || x >= w || y >= h {
                    continue;
                }
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > r {
                    continue;
                }
                let feather = 1.0 - (dist / r).powi(2);
                let t = (strength * feather).clamp(0.0, 1.0);
                let i = (y * w + x) as usize;
                let cur = mask[i] as f32;
                mask[i] = (cur + (value as f32 - cur) * t).round() as u8;
                touched += 1;
            }
        }
        touched
    }
    /// Effective opacity of one pixel: layer opacity x mask.
    fn effective_opacity(&self, index: usize) -> f32 {
        if self.has_mask() {
            self.opacity * self.mask.as_ref().unwrap()[index] as f32 / 255.0
        } else {
            self.opacity
        }
    }
}

/// Axis-aligned rectangular selection in canvas coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Selection {
    /// Normalise a drag between two corners (inclusive).
    pub fn from_corners(ax: i32, ay: i32, bx: i32, by: i32) -> Self {
        let x = ax.min(bx);
        let y = ay.min(by);
        Self {
            x,
            y,
            width: (ax.max(bx) - x + 1).max(1) as u32,
            height: (ay.max(by) - y + 1).max(1) as u32,
        }
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x
            && y >= self.y
            && x < self.x + self.width as i32
            && y < self.y + self.height as i32
    }
    /// Intersection with a `w` x `h` canvas, if any.
    pub fn clipped(&self, w: u32, h: u32) -> Option<Selection> {
        let x0 = self.x.max(0);
        let y0 = self.y.max(0);
        let x1 = (self.x + self.width as i32).min(w as i32);
        let y1 = (self.y + self.height as i32).min(h as i32);
        if x1 <= x0 || y1 <= y0 {
            None
        } else {
            Some(Selection {
                x: x0,
                y: y0,
                width: (x1 - x0) as u32,
                height: (y1 - y0) as u32,
            })
        }
    }
    pub fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

pub const MAX_LAYERS: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub width: u32,
    pub height: u32,
    /// Bottom layer first.
    pub layers: Vec<Layer>,
    pub active: usize,
}

impl Document {
    pub fn from_canvas(canvas: Canvas, layer_name: &str) -> Self {
        Self {
            width: canvas.width,
            height: canvas.height,
            layers: vec![Layer::new(layer_name, canvas)],
            active: 0,
        }
    }

    pub fn new(width: u32, height: u32, background: u32) -> Self {
        Self::from_canvas(Canvas::new(width, height, background), "Background")
    }

    pub fn active_layer(&self) -> &Layer {
        &self.layers[self.active.min(self.layers.len() - 1)]
    }
    pub fn active_layer_mut(&mut self) -> &mut Layer {
        let i = self.active.min(self.layers.len() - 1);
        &mut self.layers[i]
    }
    pub fn active_canvas(&self) -> &Canvas {
        &self.active_layer().canvas
    }
    pub fn active_canvas_mut(&mut self) -> &mut Canvas {
        &mut self.active_layer_mut().canvas
    }

    /// Add a transparent layer above the active one and select it.
    /// Returns false at the layer cap.
    pub fn add_layer(&mut self) -> bool {
        if self.layers.len() >= MAX_LAYERS {
            return false;
        }
        let n = self.layers.len() + 1;
        let layer = Layer::new(
            format!("Layer {n}"),
            Canvas::new(self.width, self.height, 0x0000_0000),
        );
        self.active += 1;
        self.layers.insert(self.active, layer);
        true
    }

    pub fn duplicate_active(&mut self) -> bool {
        if self.layers.len() >= MAX_LAYERS {
            return false;
        }
        let mut copy = self.active_layer().clone();
        copy.name = format!("{} copy", copy.name);
        self.active += 1;
        self.layers.insert(self.active, copy);
        true
    }

    /// Delete the active layer. The last remaining layer is kept.
    pub fn delete_active(&mut self) -> bool {
        if self.layers.len() <= 1 {
            return false;
        }
        self.layers.remove(self.active);
        if self.active >= self.layers.len() {
            self.active = self.layers.len() - 1;
        }
        true
    }

    pub fn move_active_up(&mut self) -> bool {
        if self.active + 1 >= self.layers.len() {
            return false;
        }
        self.layers.swap(self.active, self.active + 1);
        self.active += 1;
        true
    }

    pub fn move_active_down(&mut self) -> bool {
        if self.active == 0 {
            return false;
        }
        self.layers.swap(self.active, self.active - 1);
        self.active -= 1;
        true
    }

    /// Merge the active layer into the one below it (respecting
    /// visibility/opacity/blend), removing the active layer.
    pub fn merge_down(&mut self) -> bool {
        if self.active == 0 {
            return false;
        }
        let top = self.layers.remove(self.active);
        self.active -= 1;
        if top.visible {
            let below = &mut self.layers[self.active];
            for (i, (dst, src)) in below
                .canvas
                .pixels
                .iter_mut()
                .zip(top.canvas.pixels.iter())
                .enumerate()
            {
                *dst = blend_layer_pixel(*dst, *src, top.effective_opacity(i), top.blend);
            }
        }
        true
    }

    /// Bake the active layer's mask into its alpha and drop the
    /// mask (mainstream "Apply Layer Mask"). False without a mask.
    pub fn apply_active_mask(&mut self) -> bool {
        let layer = self.active_layer_mut();
        if !layer.has_mask() {
            return false;
        }
        let mask = layer.mask.take().unwrap();
        for (px, m) in layer.canvas.pixels.iter_mut().zip(mask.iter()) {
            let a = ((*px >> 24) & 0xff) * *m as u32 / 255;
            *px = (*px & 0x00ff_ffff) | (a << 24);
        }
        true
    }

    /// Composite all visible layers into one canvas.
    pub fn flatten(&self) -> Canvas {
        let mut out = Canvas::new(self.width, self.height, 0x0000_0000);
        for layer in &self.layers {
            if !layer.visible {
                continue;
            }
            for (i, (dst, src)) in out
                .pixels
                .iter_mut()
                .zip(layer.canvas.pixels.iter())
                .enumerate()
            {
                *dst = blend_layer_pixel(*dst, *src, layer.effective_opacity(i), layer.blend);
            }
        }
        out
    }

    /// Resize every layer (top-left anchored, like Canvas::resize).
    pub fn resize(&mut self, width: u32, height: u32, background: u32) {
        for (i, layer) in self.layers.iter_mut().enumerate() {
            let fill = if i == 0 { background } else { 0 };
            if layer.has_mask() {
                let (ow, oh) = (layer.canvas.width, layer.canvas.height);
                let old = layer.mask.take().unwrap();
                let mut mask = vec![255u8; (width * height) as usize];
                for y in 0..height.min(oh) {
                    for x in 0..width.min(ow) {
                        mask[(y * width + x) as usize] = old[(y * ow + x) as usize];
                    }
                }
                layer.mask = Some(mask);
            }
            layer.canvas.resize(width, height, fill);
        }
        self.width = width;
        self.height = height;
    }

    pub fn flip_horizontal(&mut self) {
        for layer in &mut self.layers {
            layer.canvas.flip_horizontal();
            if layer.has_mask() {
                let w = layer.canvas.width as usize;
                for row in layer.mask.as_mut().unwrap().chunks_mut(w) {
                    row.reverse();
                }
            }
        }
    }
    pub fn flip_vertical(&mut self) {
        for layer in &mut self.layers {
            layer.canvas.flip_vertical();
            if layer.has_mask() {
                let w = layer.canvas.width as usize;
                let mask = layer.mask.as_mut().unwrap();
                let rows: Vec<&[u8]> = mask.chunks(w).collect();
                *mask = rows.iter().rev().flat_map(|r| r.iter().copied()).collect();
            }
        }
    }
    pub fn rotate_90_cw(&mut self) {
        for layer in &mut self.layers {
            if layer.has_mask() {
                let (w, h) = (layer.canvas.width, layer.canvas.height);
                let old = layer.mask.take().unwrap();
                let mut mask = vec![255u8; old.len()];
                for y in 0..h {
                    for x in 0..w {
                        // CW: (x, y) -> (h-1-y, x) in an h-wide image.
                        mask[(x * h + (h - 1 - y)) as usize] = old[(y * w + x) as usize];
                    }
                }
                layer.mask = Some(mask);
            }
            layer.canvas.rotate_90_cw();
        }
        std::mem::swap(&mut self.width, &mut self.height);
    }

    fn byte_size(&self) -> usize {
        self.layers
            .iter()
            .map(|l| l.canvas.pixels.len() * 4 + l.mask.as_ref().map_or(0, |m| m.len()))
            .sum::<usize>()
            .max(1)
    }
}

/// Bounded undo/redo over whole-document snapshots.
#[derive(Clone, Debug)]
pub struct DocHistory {
    undo: Vec<Document>,
    redo: Vec<Document>,
    pub cap_bytes: usize,
}

impl Default for DocHistory {
    fn default() -> Self {
        Self::new(96 * 1024 * 1024)
    }
}

impl DocHistory {
    pub fn new(cap_bytes: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            cap_bytes,
        }
    }
    fn trim(&mut self) {
        while self.undo.iter().map(|d| d.byte_size()).sum::<usize>() > self.cap_bytes
            && self.undo.len() > 1
        {
            self.undo.remove(0);
        }
    }
    pub fn push(&mut self, current: &Document) {
        self.undo.push(current.clone());
        self.redo.clear();
        self.trim();
    }
    pub fn undo(&mut self, current: &mut Document) -> bool {
        match self.undo.pop() {
            Some(prev) => {
                self.redo.push(current.clone());
                *current = prev;
                true
            }
            None => false,
        }
    }
    pub fn redo(&mut self, current: &mut Document) -> bool {
        match self.redo.pop() {
            Some(next) => {
                self.undo.push(current.clone());
                *current = next;
                true
            }
            None => false,
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: u32 = 0xffff_0000;
    const BLUE: u32 = 0xff00_00ff;
    const WHITE: u32 = 0xffff_ffff;

    #[test]
    fn layers_composite_with_opacity_and_visibility() {
        let mut doc = Document::new(8, 8, WHITE);
        assert!(doc.add_layer());
        assert_eq!(doc.active, 1);
        doc.active_canvas_mut().clear(RED);
        assert_eq!(doc.flatten().get(4, 4), Some(RED));
        // Half opacity red over white is pinkish.
        doc.layers[1].opacity = 0.5;
        let px = doc.flatten().get(4, 4).unwrap();
        assert_eq!((px >> 16) & 0xff, 0xff);
        assert!(((px >> 8) & 0xff) > 0x60 && ((px >> 8) & 0xff) < 0xa0);
        // Hidden layer does not composite.
        doc.layers[1].visible = false;
        assert_eq!(doc.flatten().get(4, 4), Some(WHITE));
        // Transparent upper layer shows the page.
        doc.layers[1].visible = true;
        doc.layers[1].opacity = 1.0;
        doc.active_canvas_mut().clear(0);
        assert_eq!(doc.flatten().get(4, 4), Some(WHITE));
    }

    #[test]
    fn blend_modes_math() {
        // Multiply: white x red = red; red x blue = black.
        assert_eq!(blend_layer_pixel(WHITE, RED, 1.0, BlendMode::Multiply), RED);
        assert_eq!(
            blend_layer_pixel(RED, BLUE, 1.0, BlendMode::Multiply),
            0xff00_0000
        );
        // Screen: black screened with anything = that thing.
        assert_eq!(
            blend_layer_pixel(0xff00_0000, RED, 1.0, BlendMode::Screen),
            RED
        );
        // Overlay with mid grey is close to identity.
        let base = 0xff40_80c0;
        let out = blend_layer_pixel(base, 0xff80_8080, 1.0, BlendMode::Overlay);
        for shift in [16, 8, 0] {
            let d = ((out >> shift) & 0xff) as i32 - ((base >> shift) & 0xff) as i32;
            assert!(d.abs() <= 2, "overlay grey shifted channel {shift} by {d}");
        }
        assert_eq!(BlendMode::Normal.next(), BlendMode::Multiply);
    }

    #[test]
    fn layer_ops_and_merge() {
        let mut doc = Document::new(6, 6, WHITE);
        assert!(!doc.delete_active()); // last layer is kept
        assert!(!doc.merge_down());
        doc.add_layer();
        doc.active_canvas_mut().clear(BLUE);
        assert!(doc.duplicate_active());
        assert_eq!(doc.layers.len(), 3);
        assert!(doc.layers[2].name.contains("copy"));
        assert!(doc.move_active_down());
        assert_eq!(doc.active, 1);
        assert!(doc.move_active_up());
        assert!(doc.merge_down());
        assert_eq!(doc.layers.len(), 2);
        assert_eq!(doc.flatten().get(3, 3), Some(BLUE));
        assert!(doc.delete_active());
        assert_eq!(doc.layers.len(), 1);
        // Cap is enforced.
        for _ in 0..MAX_LAYERS + 5 {
            doc.add_layer();
        }
        assert_eq!(doc.layers.len(), MAX_LAYERS);
    }

    #[test]
    fn selection_geometry() {
        let s = Selection::from_corners(10, 8, 3, 20);
        assert_eq!((s.x, s.y, s.width, s.height), (3, 8, 8, 13));
        assert!(s.contains(3, 8) && s.contains(10, 20) && !s.contains(11, 20));
        let clipped = Selection::from_corners(-5, -5, 4, 4)
            .clipped(100, 100)
            .unwrap();
        assert_eq!((clipped.x, clipped.y, clipped.width), (0, 0, 5));
        assert!(Selection::from_corners(-9, -9, -2, -2)
            .clipped(10, 10)
            .is_none());
    }

    #[test]
    fn doc_history_undo_redo() {
        let mut doc = Document::new(4, 4, WHITE);
        let mut h = DocHistory::new(1024 * 1024);
        h.push(&doc);
        doc.add_layer();
        doc.active_canvas_mut().clear(RED);
        assert!(h.can_undo() && !h.can_redo());
        assert!(h.undo(&mut doc));
        assert_eq!(doc.layers.len(), 1);
        assert!(h.redo(&mut doc));
        assert_eq!(doc.flatten().get(2, 2), Some(RED));
    }

    #[test]
    fn transforms_apply_to_all_layers() {
        let mut doc = Document::new(4, 2, WHITE);
        doc.add_layer();
        doc.active_canvas_mut().set(0, 0, RED);
        doc.flip_horizontal();
        assert_eq!(doc.layers[1].canvas.get(3, 0), Some(RED));
        doc.rotate_90_cw();
        assert_eq!((doc.width, doc.height), (2, 4));
        assert_eq!(doc.layers[0].canvas.width, 2);
        doc.resize(8, 8, WHITE);
        assert_eq!(doc.layers[1].canvas.get(7, 7), Some(0)); // transparent fill
        assert_eq!(doc.layers[0].canvas.get(7, 7), Some(WHITE));
    }

    #[test]
    fn extended_blend_modes_pixel_math() {
        // Opaque src over opaque dst: result channel = mode formula.
        let dst = 0xff64_c832; // 100,200,50
        let src = 0xffc8_6496; // 200,100,150
        let ch = |px: u32, sh: u32| (px >> sh) & 0xff;
        let d = blend_layer_pixel(dst, src, 1.0, BlendMode::Darken);
        assert_eq!((ch(d, 16), ch(d, 8), ch(d, 0)), (100, 100, 50));
        let l = blend_layer_pixel(dst, src, 1.0, BlendMode::Lighten);
        assert_eq!((ch(l, 16), ch(l, 8), ch(l, 0)), (200, 200, 150));
        let df = blend_layer_pixel(dst, src, 1.0, BlendMode::Difference);
        assert_eq!((ch(df, 16), ch(df, 8), ch(df, 0)), (100, 100, 100));
        // Dodge with white src saturates; burn with black src blacks out.
        assert_eq!(
            blend_layer_pixel(dst, WHITE, 1.0, BlendMode::ColorDodge),
            WHITE
        );
        assert_eq!(
            blend_layer_pixel(dst, 0xff00_0000, 1.0, BlendMode::ColorBurn),
            0xff00_0000
        );
        // Hard light with mid-gray src is ~identity; soft light too.
        let gray = 0xff80_8080;
        for mode in [BlendMode::HardLight, BlendMode::SoftLight] {
            let out = blend_layer_pixel(dst, gray, 1.0, mode);
            for sh in [16, 8, 0] {
                assert!(ch(out, sh).abs_diff(ch(dst, sh)) <= 2, "{mode:?} {out:#x}");
            }
        }
        // Exclusion with black src is identity.
        assert_eq!(
            blend_layer_pixel(dst, 0xff00_0000, 1.0, BlendMode::Exclusion),
            dst
        );
        // Cycle visits every mode exactly once and returns to start.
        let mut m = BlendMode::Normal;
        for _ in 0..BlendMode::ALL.len() {
            m = m.next();
        }
        assert_eq!(m, BlendMode::Normal);
    }

    #[test]
    fn layer_mask_hides_reveals_and_bakes() {
        let mut doc = Document::new(4, 4, WHITE);
        doc.add_layer();
        doc.active_canvas_mut().clear(RED);
        doc.active_layer_mut().add_mask(0); // hide all
        assert_eq!(doc.flatten().get(1, 1), Some(WHITE));
        // Paint a reveal stamp in the middle.
        let touched = doc
            .active_layer_mut()
            .paint_mask_stamp(2.0, 2.0, 1.5, 255, 1.0);
        assert!(touched > 0);
        let flat = doc.flatten();
        assert_eq!(flat.get(0, 0), Some(WHITE)); // corner still hidden
        let mid = flat.get(2, 2).unwrap();
        assert!(
            (mid >> 16) & 0xff > 200 && (mid >> 8) & 0xff < 80,
            "{mid:#x}"
        );
        // Invert flips hidden/revealed.
        assert!(doc.active_layer_mut().invert_mask());
        assert_eq!(doc.flatten().get(0, 0), Some(RED));
        // Bake: mask becomes alpha, mask dropped, composite unchanged.
        let before = doc.flatten().pixels.clone();
        assert!(doc.apply_active_mask());
        assert!(!doc.active_layer().has_mask());
        assert_eq!(doc.flatten().pixels, before);
        assert!(!doc.apply_active_mask()); // nothing left to bake
    }

    #[test]
    fn mask_survives_transforms_and_merge() {
        let mut doc = Document::new(4, 2, WHITE);
        doc.add_layer();
        doc.active_canvas_mut().clear(RED);
        doc.active_layer_mut().add_mask(255);
        doc.active_layer_mut().mask.as_mut().unwrap()[0] = 0; // hide (0,0)
        doc.flip_horizontal();
        assert_eq!(doc.active_layer().mask_at(3, 0), 0);
        assert_eq!(doc.active_layer().mask_at(0, 0), 255);
        doc.rotate_90_cw();
        assert_eq!((doc.width, doc.height), (2, 4));
        assert!(doc.active_layer().has_mask());
        doc.resize(6, 6, WHITE);
        assert!(doc.active_layer().has_mask());
        assert_eq!(doc.active_layer().mask_at(5, 5), 255); // new area revealed
                                                           // Merge honours the mask: hidden pixel stays background.
        let mut doc2 = Document::new(2, 1, WHITE);
        doc2.add_layer();
        doc2.active_canvas_mut().clear(RED);
        doc2.active_layer_mut().add_mask(255);
        doc2.active_layer_mut().mask.as_mut().unwrap()[0] = 0;
        assert!(doc2.merge_down());
        assert_eq!(doc2.flatten().get(0, 0), Some(WHITE));
        assert_eq!(doc2.flatten().get(1, 0), Some(RED));
    }
}

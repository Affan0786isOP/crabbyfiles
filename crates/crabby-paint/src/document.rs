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
//! Honest limits: blend modes are per-channel arithmetic (Normal,
//! Multiply, Screen, Overlay), there are no layer masks, no text
//! layers and no adjustment layers; adjustments apply destructively
//! to the active layer (undoable).

use crate::canvas::{blend_over, Canvas};

/// How a layer combines with the composite beneath it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
}

impl BlendMode {
    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Multiply => "Multiply",
            BlendMode::Screen => "Screen",
            BlendMode::Overlay => "Overlay",
        }
    }
    pub fn next(self) -> Self {
        match self {
            BlendMode::Normal => BlendMode::Multiply,
            BlendMode::Multiply => BlendMode::Screen,
            BlendMode::Screen => BlendMode::Overlay,
            BlendMode::Overlay => BlendMode::Normal,
        }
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
}

impl Layer {
    pub fn new(name: impl Into<String>, canvas: Canvas) -> Self {
        Self {
            name: name.into(),
            canvas,
            visible: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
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
            for (dst, src) in below.canvas.pixels.iter_mut().zip(top.canvas.pixels.iter()) {
                *dst = blend_layer_pixel(*dst, *src, top.opacity, top.blend);
            }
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
            for (dst, src) in out.pixels.iter_mut().zip(layer.canvas.pixels.iter()) {
                *dst = blend_layer_pixel(*dst, *src, layer.opacity, layer.blend);
            }
        }
        out
    }

    /// Resize every layer (top-left anchored, like Canvas::resize).
    pub fn resize(&mut self, width: u32, height: u32, background: u32) {
        for (i, layer) in self.layers.iter_mut().enumerate() {
            let fill = if i == 0 { background } else { 0 };
            layer.canvas.resize(width, height, fill);
        }
        self.width = width;
        self.height = height;
    }

    pub fn flip_horizontal(&mut self) {
        for layer in &mut self.layers {
            layer.canvas.flip_horizontal();
        }
    }
    pub fn flip_vertical(&mut self) {
        for layer in &mut self.layers {
            layer.canvas.flip_vertical();
        }
    }
    pub fn rotate_90_cw(&mut self) {
        for layer in &mut self.layers {
            layer.canvas.rotate_90_cw();
        }
        std::mem::swap(&mut self.width, &mut self.height);
    }

    fn byte_size(&self) -> usize {
        self.layers
            .iter()
            .map(|l| l.canvas.pixels.len() * 4)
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
}

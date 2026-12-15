//! Raster canvas: ARGB pixel buffer with brush stamps, strokes,
//! shapes, flood fill, transforms and a bounded undo history.
//!
//! Pixels are `0xAARRGGBB`, matching the engine framebuffer.
//! Painting blends source-over using the colour's alpha, so a
//! translucent brush builds up like real paint. Erasing paints
//! with the background colour (this is a single-layer editor;
//! there is no transparency-erase mode, and the UI labels the
//! eraser accordingly).
//!
//! Honest limits: one layer, no text tool, no selection tool,
//! PNG export is stored-deflate (valid but uncompressed, so
//! files are large), BMP export is 32-bit uncompressed.

/// Blend `src` over `dst` (both ARGB, non-premultiplied).
pub fn blend_over(dst: u32, src: u32) -> u32 {
    let sa = (src >> 24) & 0xff;
    if sa == 0 {
        return dst;
    }
    if sa == 0xff {
        return src;
    }
    let da = (dst >> 24) & 0xff;
    let out_a = sa + da * (0xff - sa) / 0xff;
    let chan = |shift: u32| -> u32 {
        let s = (src >> shift) & 0xff;
        let d = (dst >> shift) & 0xff;
        (s * sa + d * da * (0xff - sa) / 0xff) / out_a.max(1)
    };
    (out_a << 24) | (chan(16) << 16) | (chan(8) << 8) | chan(0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, background: u32) -> Self {
        let width = width.clamp(1, 8192);
        let height = height.clamp(1, 8192);
        Self {
            width,
            height,
            pixels: vec![background; (width * height) as usize],
        }
    }

    pub fn from_pixels(width: u32, height: u32, pixels: Vec<u32>) -> Option<Self> {
        if pixels.len() != (width * height) as usize || width == 0 || height == 0 {
            return None;
        }
        Some(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn get(&self, x: i32, y: i32) -> Option<u32> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return None;
        }
        Some(self.pixels[(y as u32 * self.width + x as u32) as usize])
    }

    pub fn set(&mut self, x: i32, y: i32, color: u32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let i = (y as u32 * self.width + x as u32) as usize;
        self.pixels[i] = blend_over(self.pixels[i], color);
    }

    pub fn clear(&mut self, color: u32) {
        for px in &mut self.pixels {
            *px = color;
        }
    }

    /// Round brush stamp. `hardness` 0..1: 1 is a hard edge,
    /// lower values feather the rim by scaling alpha.
    pub fn stamp(&mut self, cx: f32, cy: f32, radius: f32, color: u32, hardness: f32) {
        let r = radius.max(0.5);
        let x0 = (cx - r - 1.0).floor() as i32;
        let x1 = (cx + r + 1.0).ceil() as i32;
        let y0 = (cy - r - 1.0).floor() as i32;
        let y1 = (cy + r + 1.0).ceil() as i32;
        let base_alpha = (color >> 24) & 0xff;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > r {
                    continue;
                }
                let feather = if hardness >= 0.99 {
                    1.0
                } else {
                    let inner = r * hardness.clamp(0.0, 0.99);
                    if dist <= inner {
                        1.0
                    } else {
                        1.0 - (dist - inner) / (r - inner).max(0.001)
                    }
                };
                let a = (base_alpha as f32 * feather).round() as u32;
                if a > 0 {
                    self.set(x, y, (color & 0x00ff_ffff) | (a << 24));
                }
            }
        }
    }

    /// Stroke from a to b, stamping along the segment so fast
    /// mouse movement leaves no gaps.
    pub fn stroke(
        &mut self,
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        radius: f32,
        color: u32,
        hardness: f32,
    ) {
        let dist = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        let step = (radius * 0.35).max(0.6);
        let steps = (dist / step).ceil().max(1.0) as i32;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.stamp(
                ax + (bx - ax) * t,
                ay + (by - ay) * t,
                radius,
                color,
                hardness,
            );
        }
    }

    pub fn line_shape(&mut self, ax: f32, ay: f32, bx: f32, by: f32, width: f32, color: u32) {
        self.stroke(ax, ay, bx, by, (width / 2.0).max(0.5), color, 1.0);
    }

    pub fn rect_shape(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        width: f32,
        color: u32,
        filled: bool,
    ) {
        let (xa, xb) = (x0.min(x1), x0.max(x1));
        let (ya, yb) = (y0.min(y1), y0.max(y1));
        if filled {
            for y in ya..=yb {
                for x in xa..=xb {
                    self.set(x, y, color);
                }
            }
        } else {
            let w = width.max(1.0);
            self.line_shape(xa as f32, ya as f32, xb as f32, ya as f32, w, color);
            self.line_shape(xb as f32, ya as f32, xb as f32, yb as f32, w, color);
            self.line_shape(xb as f32, yb as f32, xa as f32, yb as f32, w, color);
            self.line_shape(xa as f32, yb as f32, xa as f32, ya as f32, w, color);
        }
    }

    pub fn ellipse_shape(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        width: f32,
        color: u32,
        filled: bool,
    ) {
        let (xa, xb) = (x0.min(x1) as f32, x0.max(x1) as f32);
        let (ya, yb) = (y0.min(y1) as f32, y0.max(y1) as f32);
        let (cx, cy) = ((xa + xb) / 2.0, (ya + yb) / 2.0);
        let (rx, ry) = (((xb - xa) / 2.0).max(0.5), ((yb - ya) / 2.0).max(0.5));
        if filled {
            for y in ya as i32..=yb as i32 {
                for x in xa as i32..=xb as i32 {
                    let nx = (x as f32 + 0.5 - cx) / rx;
                    let ny = (y as f32 + 0.5 - cy) / ry;
                    if nx * nx + ny * ny <= 1.0 {
                        self.set(x, y, color);
                    }
                }
            }
        } else {
            // Stamp along the parametric curve.
            let circumference = std::f32::consts::PI * (rx + ry);
            let steps = (circumference * 2.0).ceil().max(24.0) as i32;
            let mut prev: Option<(f32, f32)> = None;
            for i in 0..=steps {
                let a = i as f32 / steps as f32 * std::f32::consts::TAU;
                let pt = (cx + a.cos() * rx, cy + a.sin() * ry);
                if let Some((px, py)) = prev {
                    self.line_shape(px, py, pt.0, pt.1, width, color);
                }
                prev = Some(pt);
            }
        }
    }

    /// Flood fill from (x, y): replaces the connected region
    /// whose colour is within `tolerance` (per channel) of the
    /// seed colour. Returns pixels changed.
    pub fn flood_fill(&mut self, x: i32, y: i32, color: u32, tolerance: u8) -> usize {
        let Some(seed) = self.get(x, y) else {
            return 0;
        };
        if seed == color {
            return 0;
        }
        let close = |px: u32| -> bool {
            [24u32, 16, 8, 0].iter().all(|shift| {
                let a = ((px >> shift) & 0xff) as i32;
                let b = ((seed >> shift) & 0xff) as i32;
                (a - b).abs() <= tolerance as i32
            })
        };
        let (w, h) = (self.width as i32, self.height as i32);
        let mut visited = vec![false; self.pixels.len()];
        let mut stack = vec![(x, y)];
        let mut changed = 0usize;
        while let Some((cx, cy)) = stack.pop() {
            if cx < 0 || cy < 0 || cx >= w || cy >= h {
                continue;
            }
            let i = (cy * w + cx) as usize;
            if visited[i] || !close(self.pixels[i]) {
                continue;
            }
            visited[i] = true;
            self.pixels[i] = color;
            changed += 1;
            stack.push((cx + 1, cy));
            stack.push((cx - 1, cy));
            stack.push((cx, cy + 1));
            stack.push((cx, cy - 1));
        }
        changed
    }

    /// Resize keeping the top-left anchored; new area gets
    /// `background`.
    pub fn resize(&mut self, width: u32, height: u32, background: u32) {
        let mut next = Canvas::new(width, height, background);
        let copy_w = width.min(self.width);
        let copy_h = height.min(self.height);
        for y in 0..copy_h {
            for x in 0..copy_w {
                let src = self.pixels[(y * self.width + x) as usize];
                next.pixels[(y * width + x) as usize] = src;
            }
        }
        *self = next;
    }

    pub fn flip_horizontal(&mut self) {
        let w = self.width as usize;
        for y in 0..self.height as usize {
            self.pixels[y * w..(y + 1) * w].reverse();
        }
    }

    pub fn flip_vertical(&mut self) {
        let w = self.width as usize;
        let h = self.height as usize;
        for y in 0..h / 2 {
            for x in 0..w {
                self.pixels.swap(y * w + x, (h - 1 - y) * w + x);
            }
        }
    }

    pub fn rotate_90_cw(&mut self) {
        let (w, h) = (self.width, self.height);
        let mut next = vec![0u32; self.pixels.len()];
        for y in 0..h {
            for x in 0..w {
                // (x, y) -> (h-1-y, x) in an h-wide, w-tall canvas.
                next[(x * h + (h - 1 - y)) as usize] = self.pixels[(y * w + x) as usize];
            }
        }
        self.width = h;
        self.height = w;
        self.pixels = next;
    }

    pub fn invert(&mut self) {
        for px in &mut self.pixels {
            *px = (*px & 0xff00_0000) | (!*px & 0x00ff_ffff);
        }
    }

    pub fn grayscale(&mut self) {
        for px in &mut self.pixels {
            let (r, g, b) = (
                ((*px >> 16) & 0xff) as f32,
                ((*px >> 8) & 0xff) as f32,
                (*px & 0xff) as f32,
            );
            let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b).round() as u32;
            *px = (*px & 0xff00_0000) | (lum << 16) | (lum << 8) | lum;
        }
    }

    /// Simple 3x3 box blur, one pass.
    pub fn blur(&mut self) {
        let (w, h) = (self.width as i32, self.height as i32);
        let src = self.pixels.clone();
        let sample = |x: i32, y: i32| -> u32 {
            let x = x.clamp(0, w - 1);
            let y = y.clamp(0, h - 1);
            src[(y * w + x) as usize]
        };
        for y in 0..h {
            for x in 0..w {
                let mut sums = [0u32; 4];
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let px = sample(x + dx, y + dy);
                        sums[0] += (px >> 24) & 0xff;
                        sums[1] += (px >> 16) & 0xff;
                        sums[2] += (px >> 8) & 0xff;
                        sums[3] += px & 0xff;
                    }
                }
                self.pixels[(y * w + x) as usize] = ((sums[0] / 9) << 24)
                    | ((sums[1] / 9) << 16)
                    | ((sums[2] / 9) << 8)
                    | (sums[3] / 9);
            }
        }
    }
}

/// Bounded undo/redo over whole-canvas snapshots. The byte cap
/// keeps memory predictable on large canvases: oldest snapshots
/// drop first.
#[derive(Clone, Debug)]
pub struct History {
    undo: Vec<Canvas>,
    redo: Vec<Canvas>,
    pub cap_bytes: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new(64 * 1024 * 1024)
    }
}

impl History {
    pub fn new(cap_bytes: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            cap_bytes,
        }
    }
    fn bytes(stack: &[Canvas]) -> usize {
        stack.iter().map(|c| c.pixels.len() * 4).sum()
    }
    fn trim(&mut self) {
        while Self::bytes(&self.undo) > self.cap_bytes && self.undo.len() > 1 {
            self.undo.remove(0);
        }
    }
    /// Snapshot before a change; clears the redo stack.
    pub fn push(&mut self, current: &Canvas) {
        self.undo.push(current.clone());
        self.redo.clear();
        self.trim();
    }
    pub fn undo(&mut self, current: &mut Canvas) -> bool {
        match self.undo.pop() {
            Some(prev) => {
                self.redo.push(current.clone());
                *current = prev;
                true
            }
            None => false,
        }
    }
    pub fn redo(&mut self, current: &mut Canvas) -> bool {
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

/// 32-bit BMP (BITMAPINFOHEADER, bottom-up BGRA). Uncompressed.
pub fn encode_bmp(canvas: &Canvas) -> Vec<u8> {
    let (w, h) = (canvas.width, canvas.height);
    let pixel_bytes = (w * h * 4) as usize;
    let file_size = 54 + pixel_bytes;
    let mut out = Vec::with_capacity(file_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes()); // 72 DPI
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for y in (0..h).rev() {
        for x in 0..w {
            let px = canvas.pixels[(y * w + x) as usize];
            out.extend_from_slice(&[
                (px & 0xff) as u8,
                ((px >> 8) & 0xff) as u8,
                ((px >> 16) & 0xff) as u8,
                ((px >> 24) & 0xff) as u8,
            ]);
        }
    }
    out
}

/// Decode image bytes with the engine decoder (PNG/JPEG/GIF/
/// WebP/BMP as supported by `render`) into a canvas.
pub fn decode_to_canvas(bytes: &[u8]) -> Result<Canvas, String> {
    let img = render::decode_image(bytes).map_err(|e| format!("cannot decode image: {e:?}"))?;
    Canvas::from_pixels(img.width, img.height, img.pixels)
        .ok_or_else(|| "decoded image has inconsistent dimensions".into())
}

/// Seeded demo artwork, drawn with the canvas primitives
/// themselves. The UI labels demo mode.
pub fn demo_artwork() -> Canvas {
    let (w, h) = (960u32, 640u32);
    let mut c = Canvas::new(w, h, 0xffffffff);
    // Sky gradient.
    for y in 0..h {
        let t = y as f32 / h as f32;
        let (r, g, b) = (
            (135.0 + (240.0 - 135.0) * t) as u32,
            (190.0 + (225.0 - 190.0) * t) as u32,
            (235.0 + (200.0 - 235.0) * t) as u32,
        );
        let color = 0xff00_0000 | (r << 16) | (g << 8) | b;
        for x in 0..w {
            c.pixels[(y * w + x) as usize] = color;
        }
    }
    // Sun with soft halo.
    c.stamp(790.0, 120.0, 95.0, 0x55f7c948, 0.0);
    c.ellipse_shape(740, 70, 840, 170, 1.0, 0xfff7c948, true);
    // Clouds.
    for (cx, cy, r) in [
        (180.0, 110.0, 46.0),
        (235.0, 95.0, 58.0),
        (295.0, 112.0, 42.0),
        (560.0, 80.0, 38.0),
        (610.0, 68.0, 48.0),
    ] {
        c.stamp(cx, cy, r, 0xe6ffffff, 0.35);
    }
    // Hills.
    c.ellipse_shape(-260, 380, 560, 760, 1.0, 0xff7fb069, true);
    c.ellipse_shape(420, 420, 1220, 800, 1.0, 0xff5a9367, true);
    c.rect_shape(0, 560, 959, 639, 1.0, 0xff4c8055, true);
    // House.
    c.rect_shape(150, 400, 330, 540, 1.0, 0xfff3e5cf, true);
    c.rect_shape(150, 400, 330, 540, 4.0, 0xff8a5a3b, false);
    // Roof (triangle via strokes).
    for i in 0..46 {
        let t = i as f32 / 46.0;
        c.line_shape(
            240.0 - 115.0 * (1.0 - t),
            400.0 - 78.0 * t,
            240.0 + 115.0 * (1.0 - t),
            400.0 - 78.0 * t,
            3.0,
            0xffc8553d,
        );
    }
    c.rect_shape(218, 462, 262, 540, 1.0, 0xff8a5a3b, true);
    c.rect_shape(168, 428, 202, 462, 1.0, 0xffbfe3f0, true);
    c.rect_shape(168, 428, 202, 462, 3.0, 0xff8a5a3b, false);
    c.rect_shape(280, 428, 314, 462, 1.0, 0xffbfe3f0, true);
    c.rect_shape(280, 428, 314, 462, 3.0, 0xff8a5a3b, false);
    // Tree.
    c.rect_shape(688, 452, 706, 545, 1.0, 0xff7a4a2b, true);
    for (cx, cy, r) in [
        (697.0, 400.0, 62.0),
        (655.0, 432.0, 44.0),
        (740.0, 432.0, 44.0),
    ] {
        c.stamp(cx, cy, r, 0xff3e7c4f, 0.55);
    }
    // Path.
    for i in 0..40 {
        let t = i as f32 / 40.0;
        c.stamp(
            240.0 + 60.0 * t,
            545.0 + 90.0 * t,
            12.0 + 22.0 * t,
            0xffe3d3ae,
            0.6,
        );
    }
    // Crab in the foreground.
    let crab = 0xfff06423;
    c.ellipse_shape(430, 520, 560, 592, 1.0, crab, true);
    c.ellipse_shape(398, 478, 452, 532, 1.0, crab, true);
    c.ellipse_shape(538, 478, 592, 532, 1.0, crab, true);
    for i in 0..3 {
        let dy = i as f32 * 20.0;
        c.line_shape(438.0, 545.0 + dy, 392.0, 575.0 + dy, 9.0, crab);
        c.line_shape(552.0, 545.0 + dy, 598.0, 575.0 + dy, 9.0, crab);
    }
    c.line_shape(472.0, 524.0, 466.0, 492.0, 6.0, crab);
    c.line_shape(518.0, 524.0, 524.0, 492.0, 6.0, crab);
    c.ellipse_shape(456, 478, 478, 500, 1.0, crab, true);
    c.ellipse_shape(514, 478, 536, 500, 1.0, crab, true);
    c.ellipse_shape(462, 484, 472, 494, 1.0, 0xffffffff, true);
    c.ellipse_shape(520, 484, 530, 494, 1.0, 0xffffffff, true);
    // Flowers.
    for (fx, fy, col) in [
        (90.0, 590.0, 0xffe4572e),
        (130.0, 612.0, 0xfff2c14e),
        (640.0, 600.0, 0xffe4572e),
        (760.0, 585.0, 0xffd166),
        (850.0, 615.0, 0xffe4572e),
        (360.0, 605.0, 0xfff2c14e),
    ] {
        c.stamp(fx, fy, 7.0, col, 0.8);
        c.stamp(fx, fy, 3.0, 0xffffffff, 1.0);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: u32 = 0xffff_0000;
    const WHITE: u32 = 0xffff_ffff;
    const BLACK: u32 = 0xff00_0000;

    #[test]
    fn blend_and_stamp() {
        assert_eq!(blend_over(WHITE, RED), RED);
        assert_eq!(blend_over(WHITE, 0x00ff_0000), WHITE);
        let half_red = blend_over(WHITE, 0x80ff_0000);
        assert_eq!((half_red >> 16) & 0xff, 0xff);
        assert!(((half_red >> 8) & 0xff) < 0x90);
        let mut c = Canvas::new(40, 40, WHITE);
        c.stamp(20.0, 20.0, 6.0, RED, 1.0);
        assert_eq!(c.get(20, 20), Some(RED));
        assert_eq!(c.get(0, 0), Some(WHITE));
        // Stroke leaves no gaps.
        c.stroke(2.0, 35.0, 38.0, 35.0, 2.0, BLACK, 1.0);
        for x in 3..38 {
            assert_eq!(c.get(x, 35), Some(BLACK), "gap at {x}");
        }
    }

    #[test]
    fn shapes_and_fill() {
        let mut c = Canvas::new(60, 60, WHITE);
        c.rect_shape(10, 10, 49, 49, 2.0, BLACK, false);
        assert_eq!(c.get(10, 10), Some(BLACK));
        assert_eq!(c.get(30, 30), Some(WHITE));
        let changed = c.flood_fill(30, 30, RED, 0);
        assert!(changed > 1000);
        assert_eq!(c.get(30, 30), Some(RED));
        assert_eq!(c.get(2, 2), Some(WHITE)); // outside the box untouched
        assert_eq!(c.flood_fill(30, 30, RED, 0), 0); // same colour no-op
        c.ellipse_shape(20, 20, 40, 40, 1.0, BLACK, true);
        assert_eq!(c.get(30, 30), Some(BLACK));
    }

    #[test]
    fn transforms_and_filters() {
        let mut c = Canvas::new(4, 2, WHITE);
        c.set(0, 0, RED);
        c.flip_horizontal();
        assert_eq!(c.get(3, 0), Some(RED));
        c.rotate_90_cw();
        assert_eq!((c.width, c.height), (2, 4));
        c.invert();
        assert_eq!(c.get(1, 3).map(|p| p & 0xffffff), Some(0x00ffff));
        c.grayscale();
        let px = c.get(0, 0).unwrap();
        assert_eq!((px >> 16) & 0xff, (px >> 8) & 0xff);
        c.resize(8, 8, BLACK);
        assert_eq!((c.width, c.height), (8, 8));
        assert_eq!(c.get(7, 7), Some(BLACK));
    }

    #[test]
    fn history_undo_redo_and_cap() {
        let mut c = Canvas::new(10, 10, WHITE);
        let mut h = History::new(10 * 10 * 4 * 2); // room for ~2 snapshots
        for i in 0..5 {
            h.push(&c);
            c.set(i, 0, RED);
        }
        assert!(h.undo_depth() <= 2);
        assert!(h.undo(&mut c));
        assert!(h.can_redo());
        assert!(h.redo(&mut c));
        assert_eq!(c.get(4, 0), Some(RED));
    }

    #[test]
    fn bmp_and_decode_roundtrip() {
        let c = demo_artwork();
        let bmp = encode_bmp(&c);
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(bmp.len(), 54 + (960 * 640 * 4) as usize);
        let back = decode_to_canvas(&bmp).expect("engine decodes our bmp");
        assert_eq!((back.width, back.height), (960, 640));
        assert_eq!(back.pixels, c.pixels);
        // PNG roundtrip through the shared writer.
        let png = crate::png::encode_png_rgba(&c.pixels, c.width, c.height);
        let back = decode_to_canvas(&png).expect("engine decodes our png");
        assert_eq!(back.pixels, c.pixels);
    }
}

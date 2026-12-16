//! Anti-aliased 2D painter, in two modes with one API:
//!
//! - CPU mode ([`Painter::new`]): shapes are rasterized into a
//!   [`Framebuffer`] with signed-distance fields — for each pixel in
//!   the shape's bounding box we compute the signed distance to the
//!   edge and turn it into coverage (`clamp(0.5 - distance)`), which
//!   gives clean 1px anti-aliased edges at any position, including
//!   fractional coordinates. This is the always-works baseline.
//! - Recording mode ([`Painter::recording`]): the same calls append
//!   GPU quads to a [`Scene`](crate::scene::Scene) display list
//!   (SDF quads, glyph-atlas quads, image-atlas quads) for the Vulkan
//!   presenter, with CPU replay as the identical-output fallback.
//!
//! Draw code does not know which mode it is in.
//!
//! HiDPI: draw code always uses *logical* pixels. [`Painter::set_scale`]
//! (called once per frame with the window's scale factor) makes every
//! coordinate, radius, line width, and clip land in *device* pixels
//! in the framebuffer/scene, so a 150% display gets a 1.5×
//! framebuffer rendered crisply instead of an upscaled 1× one. Glyph
//! bitmaps are the one exception: the text renderer rasterizes them
//! at `size * scale` and the painter only scales their position.

use crabby_text::AlphaBitmap;
use foundation::{Color, Point, Rect, ScaleFactor};

use crate::framebuffer::Framebuffer;
use crate::image::Image;
use crate::scene::Scene;

enum Target<'a> {
    Cpu(&'a mut Framebuffer),
    Scene(&'a mut Scene),
}

/// Draws shapes into a framebuffer or records them into a scene,
/// honoring a clip rectangle.
pub struct Painter<'a> {
    target: Target<'a>,
    width: u32,
    height: u32,
    /// Current clip in *device* pixels.
    clip: Rect,
    clip_stack: Vec<Rect>,
    scale: ScaleFactor,
}

impl<'a> Painter<'a> {
    pub fn new(fb: &'a mut Framebuffer) -> Self {
        let (width, height) = (fb.width(), fb.height());
        let clip = Rect::new(0.0, 0.0, width as f32, height as f32);
        Self {
            target: Target::Cpu(fb),
            width,
            height,
            clip,
            clip_stack: Vec::new(),
            scale: ScaleFactor::ONE,
        }
    }

    /// Record into a scene display list instead of rasterizing.
    pub fn recording(scene: &'a mut Scene) -> Self {
        let (width, height) = (scene.width(), scene.height());
        let clip = Rect::new(0.0, 0.0, width as f32, height as f32);
        Self {
            target: Target::Scene(scene),
            width,
            height,
            clip,
            clip_stack: Vec::new(),
            scale: ScaleFactor::ONE,
        }
    }

    pub fn is_recording(&self) -> bool {
        matches!(self.target, Target::Scene(_))
    }

    /// Set the display scale factor for this frame. Call right after
    /// construction, before drawing: all subsequent coordinates are
    /// logical pixels and are converted to device pixels here. The
    /// framebuffer/scene must already be sized in device pixels
    /// (`logical * scale`).
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = ScaleFactor::new(scale);
    }

    pub fn scale(&self) -> f32 {
        self.scale.get()
    }

    fn s(&self, v: f32) -> f32 {
        v * self.scale.get()
    }
    fn rect_s(&self, r: Rect) -> Rect {
        let k = self.scale.get();
        Rect::new(r.x() * k, r.y() * k, r.width() * k, r.height() * k)
    }
    fn point_s(&self, p: Point) -> Point {
        self.scale.point_to_device(p)
    }

    fn fb(&mut self) -> &mut Framebuffer {
        match &mut self.target {
            Target::Cpu(fb) => fb,
            Target::Scene(_) => unreachable!("CPU rasterizer in recording mode"),
        }
    }

    /// Current clip in logical pixels.
    pub fn clip(&self) -> Rect {
        let k = self.scale.get();
        Rect::new(
            self.clip.x() / k,
            self.clip.y() / k,
            self.clip.width() / k,
            self.clip.height() / k,
        )
    }

    /// Restrict subsequent drawing to `rect` intersected with the current
    /// clip. Pair with [`Painter::pop_clip`].
    pub fn push_clip(&mut self, rect: Rect) {
        self.clip_stack.push(self.clip);
        // Snap clip edges to device pixels: a fractional clip edge
        // would let a half-covered seam of the clipped content show.
        let device = self.scale.rect_to_device(rect);
        self.clip = self.clip.intersect(device).unwrap_or(Rect::ZERO);
    }

    pub fn pop_clip(&mut self) {
        if let Some(prev) = self.clip_stack.pop() {
            self.clip = prev;
        }
    }

    /// Set the clip directly (intersected with the framebuffer bounds).
    pub fn set_clip(&mut self, rect: Rect) {
        let bounds = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        let device = self.scale.rect_to_device(rect);
        self.clip = bounds.intersect(device).unwrap_or(Rect::ZERO);
    }

    pub fn clear(&mut self, color: Color) {
        // Respect clip: fill only the clipped region (already in
        // device pixels, so bypass the logical transform).
        let clip = self.clip;
        self.fill_rect_phys(clip, color);
    }

    /// Blend one pixel with coverage in `0.0..=1.0`, honoring the clip.
    fn plot(&mut self, x: i32, y: i32, color: Color, coverage: f32) {
        if coverage <= 0.0 {
            return;
        }
        let cx = x as f32 + 0.5;
        let cy = y as f32 + 0.5;
        if cx < self.clip.left()
            || cx >= self.clip.right()
            || cy < self.clip.top()
            || cy >= self.clip.bottom()
        {
            return;
        }
        self.fb().set_pixel(x, y, color.scale_alpha(coverage));
    }

    /// Rasterize a shape defined by a signed-distance function.
    /// `bounds` is the region to scan; `sdf` returns negative inside.
    fn rasterize<F: Fn(f32, f32) -> f32>(&mut self, bounds: Rect, color: Color, sdf: F) {
        if color.a == 0 {
            return;
        }
        let region = match bounds.inflate(1.0).intersect(self.clip) {
            Some(r) => r,
            None => return,
        };
        let x0 = region.left().floor() as i32;
        let y0 = region.top().floor() as i32;
        let x1 = region.right().ceil() as i32;
        let y1 = region.bottom().ceil() as i32;
        // Pixel centers inside the clip: plot() re-checks this per
        // pixel, so clamp the scan to it once. Centers are at x+0.5,
        // so x must satisfy clip.left()-0.5 <= x < clip.right()-0.5.
        let cx0 = x0.max((self.clip.left() - 0.5).ceil() as i32);
        let cy0 = y0.max((self.clip.top() - 0.5).ceil() as i32);
        let cx1 = x1.min((self.clip.right() - 0.5).ceil() as i32);
        let cy1 = y1.min((self.clip.bottom() - 0.5).ceil() as i32);
        let opaque = color.is_opaque();
        for y in cy0..cy1 {
            // Interior run of full-coverage pixels, flushed as one
            // span fill (the common case for large shapes).
            let mut span_start: Option<i32> = None;
            for x in cx0..cx1 {
                let d = sdf(x as f32 + 0.5, y as f32 + 0.5);
                let coverage = (0.5 - d).clamp(0.0, 1.0);
                if opaque && coverage >= 1.0 {
                    if span_start.is_none() {
                        span_start = Some(x);
                    }
                    continue;
                }
                if let Some(s) = span_start.take() {
                    self.fb().fill_span(y, s, x, color);
                }
                if coverage > 0.0 {
                    self.fb().set_pixel(x, y, color.scale_alpha(coverage));
                }
            }
            if let Some(s) = span_start {
                self.fb().fill_span(y, s, cx1, color);
            }
        }
    }

    /// Filled rectangle with anti-aliased edges.
    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        let rect = self.rect_s(rect);
        self.fill_rect_phys(rect, color);
    }

    fn fill_rect_phys(&mut self, rect: Rect, color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.fill_rect(rect, color, self.clip);
            return;
        }
        if rect.is_empty() {
            return;
        }
        // Fast path: fully opaque, pixel-aligned, inside clip.
        if color.is_opaque()
            && rect.x().fract() == 0.0
            && rect.y().fract() == 0.0
            && rect.width().fract() == 0.0
            && rect.height().fract() == 0.0
        {
            if let Some(region) = rect.intersect(self.clip) {
                let x0 = region.left().ceil() as i32;
                let y0 = region.top().ceil() as i32;
                let x1 = region.right().floor() as i32;
                let y1 = region.bottom().floor() as i32;
                for y in y0..y1 {
                    self.fb().fill_span(y, x0, x1, color);
                }
                return;
            }
            return;
        }
        self.rasterize(rect, color, |px, py| rect_sdf(px, py, rect));
    }

    /// Filled rounded rectangle with anti-aliased edges.
    /// `radius` is clamped to half the smaller side.
    pub fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        let (rect, radius) = (self.rect_s(rect), self.s(radius));
        self.rounded_rect_phys(rect, radius, color);
    }

    fn rounded_rect_phys(&mut self, rect: Rect, radius: f32, color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.rounded_rect(rect, radius, color, self.clip);
            return;
        }
        if rect.is_empty() {
            return;
        }
        let r = clamp_radius(rect, radius);
        if r <= 0.0 {
            self.fill_rect_phys(rect, color);
            return;
        }
        self.rasterize(rect, color, |px, py| rounded_rect_sdf(px, py, rect, r));
    }

    /// Stroked rounded-rectangle border, drawn inside `rect`.
    pub fn border(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        let (rect, radius, width) = (self.rect_s(rect), self.s(radius), self.s(width));
        self.border_phys(rect, radius, width, color);
    }

    fn border_phys(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.border(rect, radius, width, color, self.clip);
            return;
        }
        if rect.is_empty() || width <= 0.0 {
            return;
        }
        let r = clamp_radius(rect, radius);
        let half = width / 2.0;
        // Stroke centered on the path inset by half the width, so the outer
        // edge aligns with `rect`.
        let path = rect.inflate(-half);
        let path_r = (r - half).max(0.0);
        self.rasterize(rect, color, |px, py| {
            rounded_rect_sdf(px, py, path, path_r).abs() - half
        });
    }

    /// Straight line segment with round caps, anti-aliased.
    pub fn line(&mut self, from: Point, to: Point, width: f32, color: Color) {
        let (from, to, width) = (self.point_s(from), self.point_s(to), self.s(width));
        self.line_phys(from, to, width, color);
    }

    fn line_phys(&mut self, from: Point, to: Point, width: f32, color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.line(from, to, width, color, self.clip);
            return;
        }
        if width <= 0.0 {
            return;
        }
        let bounds = Rect::from_corners(from, to).inflate(width / 2.0);
        let half = width / 2.0;
        self.rasterize(bounds, color, |px, py| {
            segment_distance(px, py, from, to) - half
        });
    }

    /// Filled circle with anti-aliased edge.
    pub fn circle(&mut self, center: Point, radius: f32, color: Color) {
        let (center, radius) = (self.point_s(center), self.s(radius));
        self.circle_phys(center, radius, color);
    }

    fn circle_phys(&mut self, center: Point, radius: f32, color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.circle(center, radius, color, self.clip);
            return;
        }
        if radius <= 0.0 {
            return;
        }
        let bounds = Rect::new(
            center.x - radius,
            center.y - radius,
            radius * 2.0,
            radius * 2.0,
        );
        self.rasterize(bounds, color, |px, py| {
            let dx = px - center.x;
            let dy = py - center.y;
            (dx * dx + dy * dy).sqrt() - radius
        });
    }

    /// Stroked circle outline.
    pub fn circle_border(&mut self, center: Point, radius: f32, width: f32, color: Color) {
        let (center, radius, width) = (self.point_s(center), self.s(radius), self.s(width));
        self.circle_border_phys(center, radius, width, color);
    }

    fn circle_border_phys(&mut self, center: Point, radius: f32, width: f32, color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.circle_border(center, radius, width, color, self.clip);
            return;
        }
        if radius <= 0.0 || width <= 0.0 {
            return;
        }
        let half = width / 2.0;
        let bounds = Rect::new(
            center.x - radius - half,
            center.y - radius - half,
            (radius + half) * 2.0,
            (radius + half) * 2.0,
        );
        self.rasterize(bounds, color, |px, py| {
            let dx = px - center.x;
            let dy = py - center.y;
            ((dx * dx + dy * dy).sqrt() - radius).abs() - half
        });
    }

    /// Filled polygon (even-odd), anti-aliased via signed distance to
    /// the nearest edge. Used for vector icons (folder tabs, play
    /// triangles, document folds, chevrons).
    pub fn polygon(&mut self, points: &[Point], color: Color) {
        if self.scale.is_one() {
            self.polygon_phys(points, color);
        } else {
            let scaled: Vec<Point> = points.iter().map(|p| self.point_s(*p)).collect();
            self.polygon_phys(&scaled, color);
        }
    }

    fn polygon_phys(&mut self, points: &[Point], color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.polygon(points, color, self.clip);
            return;
        }
        if points.len() < 3 || color.a == 0 {
            return;
        }
        // NB: Rect::union treats zero-size rects as empty, so compute
        // the bounding box directly from point extremes.
        let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
        let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
        for pt in points {
            min_x = min_x.min(pt.x);
            min_y = min_y.min(pt.y);
            max_x = max_x.max(pt.x);
            max_y = max_y.max(pt.y);
        }
        let bounds = Rect::new(min_x, min_y, max_x - min_x, max_y - min_y);
        let pts: Vec<Point> = points.to_vec();
        self.rasterize(bounds, color, |px, py| {
            let mut dist = f32::MAX;
            let mut inside = false;
            let n = pts.len();
            for i in 0..n {
                let a = pts[i];
                let b = pts[(i + 1) % n];
                dist = dist.min(segment_distance(px, py, a, b));
                // Ray cast to +x for the sign.
                if (a.y > py) != (b.y > py) {
                    let x_cross = a.x + (py - a.y) / (b.y - a.y) * (b.x - a.x);
                    if px < x_cross {
                        inside = !inside;
                    }
                }
            }
            if inside {
                -dist
            } else {
                dist
            }
        });
    }

    /// Vertical linear gradient inside a rounded rectangle. Gives
    /// surfaces the subtle top-light depth of WinUI/Mica materials
    /// instead of flat fills.
    pub fn rounded_rect_gradient(&mut self, rect: Rect, radius: f32, top: Color, bottom: Color) {
        let (rect, radius) = (self.rect_s(rect), self.s(radius));
        self.rounded_rect_gradient_phys(rect, radius, top, bottom);
    }

    fn rounded_rect_gradient_phys(&mut self, rect: Rect, radius: f32, top: Color, bottom: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.gradient(rect, radius, top, bottom, self.clip);
            return;
        }
        if rect.is_empty() || rect.height() <= 0.0 {
            return;
        }
        // True SDF coverage with a per-row color lerp — the same
        // model the GPU gradient quad evaluates (per-vertex color
        // interpolation + SDF factor), so CPU and GPU corners match.
        // (The old row-band approximation cut corners differently.)
        let r = clamp_radius(rect, radius);
        let region = match rect.inflate(1.0).intersect(self.clip) {
            Some(region) => region,
            None => return,
        };
        let cx0 = (region.left().floor() as i32).max((self.clip.left() - 0.5).ceil() as i32);
        let cy0 = (region.top().floor() as i32).max((self.clip.top() - 0.5).ceil() as i32);
        let cx1 = (region.right().ceil() as i32).min((self.clip.right() - 0.5).ceil() as i32);
        let cy1 = (region.bottom().ceil() as i32).min((self.clip.bottom() - 0.5).ceil() as i32);
        for y in cy0..cy1 {
            let cy = y as f32 + 0.5;
            let t = ((cy - rect.top()) / rect.height()).clamp(0.0, 1.0);
            let color = top.lerp(bottom, t);
            if color.a == 0 {
                continue;
            }
            let opaque = color.is_opaque();
            let mut span_start: Option<i32> = None;
            for x in cx0..cx1 {
                let d = rounded_rect_sdf(x as f32 + 0.5, cy, rect, r);
                let coverage = (0.5 - d).clamp(0.0, 1.0);
                if opaque && coverage >= 1.0 {
                    if span_start.is_none() {
                        span_start = Some(x);
                    }
                    continue;
                }
                if let Some(start) = span_start.take() {
                    self.fb().fill_span(y, start, x, color);
                }
                if coverage > 0.0 {
                    self.fb().set_pixel(x, y, color.scale_alpha(coverage));
                }
            }
            if let Some(start) = span_start {
                self.fb().fill_span(y, start, cx1, color);
            }
        }
    }

    /// Glass material panel: frosted backdrop blur + tint + SDF edge
    /// highlight with a refraction offset near the rim.
    ///
    /// CPU mode samples the already-painted backdrop, averages a 3x3
    /// tap grid spread by `blur` (box-blur approximation), shifts the
    /// sample toward the panel centre near the edge (refraction),
    /// blends `tint` over it, and adds a specular rim + top sheen.
    /// Recording (GPU) mode has no backdrop texture in the scene, so
    /// it approximates with a translucent gradient + rim border quad;
    /// the Vulkan presenter blends it over the frame identically in
    /// spirit. Technique inspired by the Rust glass-UI ecosystem
    /// (rust-glass, glassloom, egui-glass); implementation is ours.
    pub fn glass_panel(&mut self, rect: Rect, radius: f32, tint: Color, blur: f32) {
        let (rect, radius, blur) = (self.rect_s(rect), self.s(radius), self.s(blur));
        if matches!(self.target, Target::Scene(_)) {
            let top = tint.lerp(Color::WHITE, 0.18);
            self.rounded_rect_gradient_phys(rect, radius, top, tint);
            self.border_phys(rect, radius, self.s(1.0), Color::WHITE.with_alpha(90));
            return;
        }
        if rect.is_empty() {
            return;
        }
        let r = clamp_radius(rect, radius);
        let region = match rect.inflate(1.0).intersect(self.clip) {
            Some(v) => v,
            None => return,
        };
        // Snapshot only this panel's backdrop region (with blur
        // margin) before writing -- never the whole window, and
        // downsampled: a blur kernel is low-frequency, so at blur
        // >= 4 a half/quarter-resolution snapshot is visually
        // identical while copying 4-16x fewer pixels. The buffer
        // is the framebuffer's reusable scratch, so steady-state
        // glass chrome allocates nothing per panel or per frame.
        let step: i32 = if blur >= 8.0 {
            4
        } else if blur >= 4.0 {
            2
        } else {
            1
        };
        let m = blur.ceil() as i32 + 2;
        let sx0 = region.left().floor() as i32 - m;
        let sy0 = region.top().floor() as i32 - m;
        let sx1 = region.right().ceil() as i32 + m;
        let sy1 = region.bottom().ceil() as i32 + m;
        let (sw, sh) = (
            (((sx1 - sx0).max(0) + step - 1) / step) as usize,
            (((sy1 - sy0).max(0) + step - 1) / step) as usize,
        );
        let mut snap = self.fb().take_glass_scratch();
        snap.clear();
        snap.resize(sw * sh, Color::TRANSPARENT);
        for y in 0..sh {
            for x in 0..sw {
                snap[y * sw + x] = self
                    .fb()
                    .get_pixel(sx0 + x as i32 * step, sy0 + y as i32 * step);
            }
        }
        let sample = |snap: &[Color], x: f32, y: f32| -> Color {
            let ix = (((x.round() as i32 - sx0) / step).clamp(0, sw as i32 - 1)) as usize;
            let iy = (((y.round() as i32 - sy0) / step).clamp(0, sh as i32 - 1)) as usize;
            snap[iy * sw + ix]
        };
        let cx0 = (region.left().floor() as i32).max((self.clip.left() - 0.5).ceil() as i32);
        let cy0 = (region.top().floor() as i32).max((self.clip.top() - 0.5).ceil() as i32);
        let cx1 = (region.right().ceil() as i32).min((self.clip.right() - 0.5).ceil() as i32);
        let cy1 = (region.bottom().ceil() as i32).min((self.clip.bottom() - 0.5).ceil() as i32);
        let center = rect.center();
        for y in cy0..cy1 {
            let py = y as f32 + 0.5;
            // Top sheen depends only on the row; hoist it out of the
            // per-pixel loop (it was a division per pixel).
            let sheen = (1.0 - (py - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0) * 0.10;
            for x in cx0..cx1 {
                let px = x as f32 + 0.5;
                let d = rounded_rect_sdf(px, py, rect, r);
                let coverage = (0.5 - d).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    continue;
                }
                // Refraction: bend sample toward centre within 12px of
                // rim. Deep interior (d <= -12) has bend exactly 0, so
                // skip the sqrt/direction math there -- most panel
                // pixels are interior, and output is bit-identical.
                let (bx, by) = if d <= -12.0 {
                    (px, py)
                } else {
                    let bend = ((1.0 + d / 12.0).clamp(0.0, 1.0)).powi(2) * 5.0;
                    let (dx, dy) = (center.x - px, center.y - py);
                    let len = (dx * dx + dy * dy).sqrt().max(1.0);
                    (px + dx / len * bend, py + dy / len * bend)
                };
                // 3x3 box blur taps.
                let (mut rr, mut gg, mut bb, mut n) = (0f32, 0f32, 0f32, 0f32);
                for oy in [-1.0, 0.0, 1.0] {
                    for ox in [-1.0, 0.0, 1.0] {
                        let c = sample(&snap, bx + ox * blur * 0.5, by + oy * blur * 0.5);
                        rr += c.r as f32;
                        gg += c.g as f32;
                        bb += c.b as f32;
                        n += 1.0;
                    }
                }
                let backdrop = Color::rgb((rr / n) as u8, (gg / n) as u8, (bb / n) as u8);
                let mut out = tint.blend_over(backdrop);
                out = out.lerp(Color::WHITE, sheen);
                // Specular rim only exists within 1.6px of the edge;
                // elsewhere its alpha is 0 and blending is identity.
                if d.abs() < 1.6 {
                    let rim = (1.0 - (d.abs() / 1.6)).clamp(0.0, 1.0);
                    out = Color::WHITE.with_alpha((rim * 110.0) as u8).blend_over(out);
                }
                self.fb()
                    .set_pixel(x, y, out.with_alpha((coverage * 255.0) as u8));
            }
        }
        self.fb().put_glass_scratch(snap);
    }

    /// Soft drop shadow for a rounded rectangle: alpha falls off smoothly
    /// with distance from the shape (a blur approximation — no convolution
    /// passes, so it is cheap and resolution independent).
    ///
    /// Draw the shadow before the shape itself. `offset` shifts the shadow,
    /// `blur` is the falloff radius in pixels.
    pub fn shadow(&mut self, rect: Rect, radius: f32, offset: Point, blur: f32, color: Color) {
        let (rect, radius, offset, blur) = (
            self.rect_s(rect),
            self.s(radius),
            self.point_s(offset),
            self.s(blur),
        );
        self.shadow_phys(rect, radius, offset, blur, color);
    }

    fn shadow_phys(&mut self, rect: Rect, radius: f32, offset: Point, blur: f32, color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.shadow(rect, radius, offset, blur, color, self.clip);
            return;
        }
        if rect.is_empty() || blur <= 0.0 || color.a == 0 {
            return;
        }
        let r = clamp_radius(rect, radius);
        let shifted = rect.translate(offset.x, offset.y);
        let bounds = shifted.inflate(blur);
        // Sample the SDF and map distance through a smoothstep falloff.
        let region = match bounds.intersect(self.clip) {
            Some(r) => r,
            None => return,
        };
        let x0 = region.left().floor() as i32;
        let y0 = region.top().floor() as i32;
        let x1 = region.right().ceil() as i32;
        let y1 = region.bottom().ceil() as i32;
        for y in y0..y1 {
            for x in x0..x1 {
                let d = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, shifted, r);
                // Inside the shape: full strength. Outside: smooth falloff
                // reaching zero at `blur` pixels.
                let t = (1.0 - (d / blur)).clamp(0.0, 1.0);
                let coverage = t * t * (3.0 - 2.0 * t); // smoothstep
                if coverage > 0.0 {
                    self.plot(x, y, color, coverage);
                }
            }
        }
    }

    /// Blend a glyph coverage bitmap at integer position,
    /// clipped to the current clip rectangle. In recording mode
    /// this becomes a glyph-atlas quad.
    pub fn glyph(&mut self, bmp: &AlphaBitmap, x: i32, y: i32, color: Color) {
        self.glyph_at(bmp, x as f32, y as f32, color);
    }

    /// Blend a glyph bitmap whose top-left corner is at logical
    /// `(x, y)`. The bitmap itself must already be rasterized at
    /// device resolution (`font size * scale`); only its position
    /// is scaled here, rounded to the nearest device pixel.
    pub fn glyph_at(&mut self, bmp: &AlphaBitmap, x: f32, y: f32, color: Color) {
        let dx = (x * self.scale.get()).round() as i32;
        let dy = (y * self.scale.get()).round() as i32;
        self.glyph_phys(bmp, dx, dy, color);
    }

    fn glyph_phys(&mut self, bmp: &AlphaBitmap, x: i32, y: i32, color: Color) {
        if let Target::Scene(scene) = &mut self.target {
            scene.glyph(bmp, x, y, color);
            return;
        }
        if bmp.width == 0 || bmp.height == 0 || color.a == 0 {
            return;
        }
        let clip = self.clip;
        let cx0 = clip.x().floor() as i32;
        let cy0 = clip.y().floor() as i32;
        let cx1 = (clip.x() + clip.width()).ceil() as i32;
        let cy1 = (clip.y() + clip.height()).ceil() as i32;
        let fb = self.fb();
        let fw = fb.width() as i32;
        let fh = fb.height() as i32;
        let x0 = x.max(0).max(cx0);
        let x1 = (x + bmp.width as i32).min(fw).min(cx1);
        if x1 <= x0 {
            return;
        }
        let pixels = fb.pixels_mut();
        for row in 0..bmp.height as i32 {
            let fy = y + row;
            if fy < 0 || fy >= fh || fy < cy0 || fy >= cy1 {
                continue;
            }
            let src_row = (row as u32 * bmp.width) as usize;
            let dst_row = (fy * fw) as usize;
            for fx in x0..x1 {
                let cov = bmp.data[src_row + (fx - x) as usize];
                if cov == 0 {
                    continue;
                }
                let a = (u32::from(cov) * u32::from(color.a) / 255) as u8;
                if a == 0 {
                    continue;
                }
                let i = dst_row + fx as usize;
                pixels[i] = if a == 255 {
                    color.to_argb_u32()
                } else {
                    Color::rgba(color.r, color.g, color.b, a)
                        .blend_over(Color::from_argb_u32(pixels[i]))
                        .to_argb_u32()
                };
            }
        }
    }

    /// Draw `img` scaled to fit `max_w`x`max_h` (never up) with
    /// bilinear sampling; returns the drawn height. Ignores the clip
    /// rectangle (legacy thumbnail-blit semantics). In recording
    /// mode this becomes an image-atlas quad sampled by the GPU.
    pub fn image_scaled(&mut self, img: &Image, x: f32, y: f32, max_w: f32, max_h: f32) -> f32 {
        // Fit box scales to device pixels, so thumbnails use the
        // extra resolution instead of being upscaled; the returned
        // height is logical again for layout.
        let k = self.scale.get();
        self.image_scaled_phys(img, x * k, y * k, max_w * k, max_h * k) / k
    }

    /// Draw `img` stretched to exactly `rect` (logical pixels),
    /// bilinear-sampled, alpha-blended, and clipped to the
    /// current clip rectangle. Unlike [`Painter::image_scaled`]
    /// this upscales and honors the clip, which page layout
    /// (browser images inside a scrolled canvas) requires.
    pub fn image_rect(&mut self, img: &Image, rect: Rect) {
        if img.width == 0 || img.height == 0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let k = self.scale.get();
        if let Target::Scene(scene) = &mut self.target {
            scene.image_scaled(
                img,
                rect.x() * k,
                rect.y() * k,
                rect.width() * k,
                rect.height() * k,
            );
            return;
        }
        let clip = self.clip;
        let x0 = (rect.x() * k).floor() as i32;
        let y0 = (rect.y() * k).floor() as i32;
        let x1 = ((rect.x() + rect.width()) * k).ceil() as i32;
        let y1 = ((rect.y() + rect.height()) * k).ceil() as i32;
        let cx0 = clip.x().floor() as i32;
        let cy0 = clip.y().floor() as i32;
        let cx1 = (clip.x() + clip.width()).ceil() as i32;
        let cy1 = (clip.y() + clip.height()).ceil() as i32;
        let fb = self.fb();
        let fw = fb.width() as i32;
        let fh = fb.height() as i32;
        let pixels = fb.pixels_mut();
        let dw = (x1 - x0).max(1) as f32;
        let dh = (y1 - y0).max(1) as f32;
        for fy in y0.max(cy0).max(0)..y1.min(cy1).min(fh) {
            let v = (fy - y0) as f32;
            let sy = ((v + 0.5) / dh) * img.height as f32 - 0.5;
            let sy0 = sy.floor().max(0.0) as u32;
            let sy1 = (sy0 + 1).min(img.height - 1);
            let fy_frac = (sy - sy0 as f32).clamp(0.0, 1.0);
            let row0 = (sy0 * img.width) as usize;
            let row1 = (sy1 * img.width) as usize;
            for fx in x0.max(cx0).max(0)..x1.min(cx1).min(fw) {
                let u = (fx - x0) as f32;
                let sx = ((u + 0.5) / dw) * img.width as f32 - 0.5;
                let sx0 = sx.floor().max(0.0) as u32;
                let sx1 = (sx0 + 1).min(img.width - 1);
                let fx_frac = (sx - sx0 as f32).clamp(0.0, 1.0);
                let c00 = img.pixels[row0 + sx0 as usize];
                let c10 = img.pixels[row0 + sx1 as usize];
                let c01 = img.pixels[row1 + sx0 as usize];
                let c11 = img.pixels[row1 + sx1 as usize];
                let mut px = 0u32;
                for shift in [24, 16, 8, 0] {
                    let v00 = ((c00 >> shift) & 0xff) as f32;
                    let v10 = ((c10 >> shift) & 0xff) as f32;
                    let v01 = ((c01 >> shift) & 0xff) as f32;
                    let v11 = ((c11 >> shift) & 0xff) as f32;
                    let top = v00 + (v10 - v00) * fx_frac;
                    let bottom = v01 + (v11 - v01) * fx_frac;
                    let val = (top + (bottom - top) * fy_frac).round().clamp(0.0, 255.0) as u32;
                    px |= val << shift;
                }
                let a = px >> 24;
                if a == 0 {
                    continue;
                }
                let i = (fy * fw + fx) as usize;
                pixels[i] = if a == 255 {
                    px
                } else {
                    Color::from_argb_u32(px)
                        .blend_over(Color::from_argb_u32(pixels[i]))
                        .to_argb_u32()
                };
            }
        }
    }

    fn image_scaled_phys(&mut self, img: &Image, x: f32, y: f32, max_w: f32, max_h: f32) -> f32 {
        if let Target::Scene(scene) = &mut self.target {
            return scene.image_scaled(img, x, y, max_w, max_h);
        }
        if img.width == 0 || img.height == 0 {
            return 0.0;
        }
        let scale = (max_w / img.width as f32)
            .min(max_h / img.height as f32)
            .min(1.0);
        let dw = ((img.width as f32 * scale) as u32).max(1);
        let dh = ((img.height as f32 * scale) as u32).max(1);
        // Bilinear-sample directly into the framebuffer: allocating a
        // scaled copy of the image on every frame was a major cost
        // in gallery/preview redraws.
        let fb = self.fb();
        let fw = fb.width() as i32;
        let fh = fb.height() as i32;
        let (ox, oy) = (x as i32, y as i32);
        let x_ratio = img.width as f32 / dw as f32;
        let y_ratio = img.height as f32 / dh as f32;
        let pixels = fb.pixels_mut();
        for dy in 0..dh as i32 {
            let fy = oy + dy;
            if fy < 0 || fy >= fh {
                continue;
            }
            let sy = (dy as f32 + 0.5) * y_ratio - 0.5;
            let y0 = sy.floor().max(0.0) as u32;
            let y1 = (y0 + 1).min(img.height - 1);
            let fy_frac = (sy - y0 as f32).clamp(0.0, 1.0);
            let row0 = (y0 * img.width) as usize;
            let row1 = (y1 * img.width) as usize;
            let dst_row = (fy * fw) as usize;
            for dx in 0..dw as i32 {
                let fx = ox + dx;
                if fx < 0 || fx >= fw {
                    continue;
                }
                let sx = (dx as f32 + 0.5) * x_ratio - 0.5;
                let x0 = sx.floor().max(0.0) as u32;
                let x1 = (x0 + 1).min(img.width - 1);
                let fx_frac = (sx - x0 as f32).clamp(0.0, 1.0);
                let c00 = img.pixels[row0 + x0 as usize];
                let c10 = img.pixels[row0 + x1 as usize];
                let c01 = img.pixels[row1 + x0 as usize];
                let c11 = img.pixels[row1 + x1 as usize];
                let mut px = 0u32;
                for shift in [24, 16, 8, 0] {
                    let v00 = ((c00 >> shift) & 0xff) as f32;
                    let v10 = ((c10 >> shift) & 0xff) as f32;
                    let v01 = ((c01 >> shift) & 0xff) as f32;
                    let v11 = ((c11 >> shift) & 0xff) as f32;
                    let top = v00 + (v10 - v00) * fx_frac;
                    let bottom = v01 + (v11 - v01) * fx_frac;
                    let v = (top + (bottom - top) * fy_frac).round().clamp(0.0, 255.0) as u32;
                    px |= v << shift;
                }
                let a = px >> 24;
                if a == 0 {
                    continue;
                }
                let i = dst_row + fx as usize;
                pixels[i] = if a == 255 {
                    px
                } else {
                    Color::from_argb_u32(px)
                        .blend_over(Color::from_argb_u32(pixels[i]))
                        .to_argb_u32()
                };
            }
        }
        dh as f32
    }
}

fn clamp_radius(rect: Rect, radius: f32) -> f32 {
    radius
        .max(0.0)
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0)
}

/// Signed distance to an axis-aligned rectangle (negative inside).
fn rect_sdf(px: f32, py: f32, rect: Rect) -> f32 {
    let dx = (rect.left() - px).max(px - rect.right());
    let dy = (rect.top() - py).max(py - rect.bottom());
    if dx > 0.0 && dy > 0.0 {
        (dx * dx + dy * dy).sqrt()
    } else {
        dx.max(dy)
    }
}

/// Signed distance to a rounded rectangle (negative inside).
fn rounded_rect_sdf(px: f32, py: f32, rect: Rect, radius: f32) -> f32 {
    let center = rect.center();
    let half_w = rect.width() / 2.0 - radius;
    let half_h = rect.height() / 2.0 - radius;
    let qx = (px - center.x).abs() - half_w;
    let qy = (py - center.y).abs() - half_h;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - radius
}

/// Distance from a point to a line segment.
fn segment_distance(px: f32, py: f32, a: Point, b: Point) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq == 0.0 {
        0.0
    } else {
        (((px - a.x) * abx + (py - a.y) * aby) / len_sq).clamp(0.0, 1.0)
    };
    let cx = a.x + abx * t;
    let cy = a.y + aby * t;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fb_with_bg(w: u32, h: u32) -> Framebuffer {
        let mut fb = Framebuffer::new(w, h);
        fb.fill(Color::WHITE);
        fb
    }

    #[test]
    fn fill_rect_aligned() {
        let mut fb = fb_with_bg(20, 20);
        {
            let mut p = Painter::new(&mut fb);
            p.fill_rect(Rect::new(5.0, 5.0, 10.0, 10.0), Color::BLACK);
        }
        assert_eq!(fb.get_pixel(5, 5), Color::BLACK);
        assert_eq!(fb.get_pixel(14, 14), Color::BLACK);
        assert_eq!(fb.get_pixel(15, 15), Color::WHITE);
        assert_eq!(fb.get_pixel(4, 5), Color::WHITE);
    }

    #[test]
    fn fill_rect_fractional_edges_antialiased() {
        let mut fb = fb_with_bg(20, 20);
        {
            let mut p = Painter::new(&mut fb);
            p.fill_rect(Rect::new(5.5, 5.0, 10.0, 10.0), Color::BLACK);
        }
        // Edge pixel is partially covered: gray, not black or white.
        let edge = fb.get_pixel(5, 10);
        assert!(edge.r > 0 && edge.r < 255, "edge pixel: {edge:?}");
        assert_eq!(fb.get_pixel(10, 10), Color::BLACK);
    }

    #[test]
    fn rounded_rect_corners_cut() {
        let mut fb = fb_with_bg(40, 40);
        {
            let mut p = Painter::new(&mut fb);
            p.rounded_rect(Rect::new(5.0, 5.0, 30.0, 30.0), 10.0, Color::BLACK);
        }
        assert_eq!(fb.get_pixel(20, 20), Color::BLACK); // center
        assert_eq!(fb.get_pixel(5, 5), Color::WHITE); // corner cut away
        assert_eq!(fb.get_pixel(20, 5), Color::BLACK); // top edge middle
    }

    #[test]
    fn border_is_hollow() {
        let mut fb = fb_with_bg(40, 40);
        {
            let mut p = Painter::new(&mut fb);
            p.border(Rect::new(5.0, 5.0, 30.0, 30.0), 6.0, 2.0, Color::BLACK);
        }
        assert_eq!(fb.get_pixel(20, 20), Color::WHITE); // interior untouched
        assert_eq!(fb.get_pixel(20, 5), Color::BLACK); // top border
        assert_eq!(fb.get_pixel(20, 34), Color::BLACK); // bottom border
    }

    #[test]
    fn line_and_circle() {
        let mut fb = fb_with_bg(40, 40);
        {
            let mut p = Painter::new(&mut fb);
            p.line(
                Point::new(2.0, 20.0),
                Point::new(38.0, 20.0),
                3.0,
                Color::BLACK,
            );
            p.circle(Point::new(20.0, 10.0), 5.0, Color::rgb(255, 0, 0));
        }
        assert_eq!(fb.get_pixel(20, 20), Color::BLACK);
        assert_eq!(fb.get_pixel(20, 26), Color::WHITE);
        assert_eq!(fb.get_pixel(20, 10), Color::rgb(255, 0, 0));
        assert_eq!(fb.get_pixel(20, 3), Color::WHITE);
    }

    #[test]
    fn clip_restricts_drawing() {
        let mut fb = fb_with_bg(40, 40);
        {
            let mut p = Painter::new(&mut fb);
            p.push_clip(Rect::new(0.0, 0.0, 10.0, 40.0));
            p.fill_rect(Rect::new(0.0, 0.0, 40.0, 40.0), Color::BLACK);
            p.pop_clip();
            // After pop, drawing works everywhere again.
            p.fill_rect(Rect::new(30.0, 30.0, 5.0, 5.0), Color::rgb(255, 0, 0));
        }
        assert_eq!(fb.get_pixel(5, 20), Color::BLACK);
        assert_eq!(fb.get_pixel(20, 20), Color::WHITE); // clipped out
        assert_eq!(fb.get_pixel(32, 32), Color::rgb(255, 0, 0));
    }

    #[test]
    fn nested_clip_intersects() {
        let mut fb = fb_with_bg(40, 40);
        {
            let mut p = Painter::new(&mut fb);
            p.push_clip(Rect::new(0.0, 0.0, 30.0, 30.0));
            p.push_clip(Rect::new(10.0, 10.0, 30.0, 30.0));
            assert_eq!(p.clip(), Rect::new(10.0, 10.0, 20.0, 20.0));
            p.fill_rect(Rect::new(0.0, 0.0, 40.0, 40.0), Color::BLACK);
            p.pop_clip();
            p.pop_clip();
        }
        assert_eq!(fb.get_pixel(15, 15), Color::BLACK);
        assert_eq!(fb.get_pixel(5, 5), Color::WHITE);
        assert_eq!(fb.get_pixel(35, 35), Color::WHITE);
    }

    #[test]
    fn shadow_falls_off() {
        let mut fb = fb_with_bg(80, 80);
        {
            let mut p = Painter::new(&mut fb);
            p.shadow(
                Rect::new(20.0, 20.0, 40.0, 40.0),
                8.0,
                Point::new(0.0, 4.0),
                12.0,
                Color::rgba(0, 0, 0, 160),
            );
        }
        let near = fb.get_pixel(40, 66).r; // just below the shape
        let far = fb.get_pixel(40, 78).r; // far below
        assert!(near < 255, "shadow should darken near pixels");
        assert!(far > near, "shadow should fade with distance");
        assert_eq!(fb.get_pixel(2, 2), Color::WHITE); // untouched corner
    }

    #[test]
    fn translucent_fill_blends() {
        let mut fb = fb_with_bg(10, 10);
        {
            let mut p = Painter::new(&mut fb);
            p.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgba(0, 0, 0, 128));
        }
        let px = fb.get_pixel(5, 5);
        assert!((px.r as i32 - 127).abs() <= 1);
        assert_eq!(px.a, 255);
    }

    #[test]
    fn polygon_triangle_and_gradient() {
        let mut fb = fb_with_bg(40, 40);
        {
            let mut p = Painter::new(&mut fb);
            p.polygon(
                &[
                    Point::new(20.0, 4.0),
                    Point::new(36.0, 36.0),
                    Point::new(4.0, 36.0),
                ],
                Color::BLACK,
            );
            p.rounded_rect_gradient(
                Rect::new(2.0, 2.0, 10.0, 20.0),
                4.0,
                Color::WHITE,
                Color::BLACK,
            );
        }
        assert_eq!(fb.get_pixel(20, 30), Color::BLACK); // inside triangle
        assert_eq!(fb.get_pixel(38, 6), Color::WHITE); // outside triangle
        assert!(fb.get_pixel(7, 4).r > 200); // gradient top light
        assert!(fb.get_pixel(7, 20).r < 60); // gradient bottom dark
        assert_eq!(fb.get_pixel(2, 2), Color::WHITE); // corner cut
    }

    #[test]
    fn drawing_outside_framebuffer_is_safe() {
        let mut fb = fb_with_bg(10, 10);
        let mut p = Painter::new(&mut fb);
        p.fill_rect(Rect::new(-50.0, -50.0, 30.0, 30.0), Color::BLACK);
        p.circle(Point::new(-100.0, -100.0), 10.0, Color::BLACK);
        p.line(
            Point::new(-10.0, -10.0),
            Point::new(-5.0, -5.0),
            2.0,
            Color::BLACK,
        );
        p.rounded_rect(Rect::new(100.0, 100.0, 10.0, 10.0), 3.0, Color::BLACK);
        assert!(fb
            .pixels()
            .iter()
            .all(|&px| px == Color::WHITE.to_argb_u32()));
    }
    #[test]
    fn scale_transforms_shapes_and_clip() {
        // 40x40 logical at 150% = 60x60 device framebuffer.
        let mut fb = fb_with_bg(60, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.set_scale(1.5);
            assert_eq!(p.scale(), 1.5);
            p.fill_rect(Rect::new(10.0, 10.0, 10.0, 10.0), Color::BLACK);
            // Clip in logical pixels restricts device drawing.
            p.push_clip(Rect::new(0.0, 0.0, 30.0, 40.0));
            assert_eq!(p.clip(), Rect::new(0.0, 0.0, 30.0, 40.0));
            p.fill_rect(Rect::new(20.0, 30.0, 20.0, 10.0), Color::rgb(255, 0, 0));
            p.pop_clip();
        }
        // Logical (10,10)-(20,20) -> device (15,15)-(30,30).
        assert_eq!(fb.get_pixel(15, 15), Color::BLACK);
        assert_eq!(fb.get_pixel(29, 29), Color::BLACK);
        assert_eq!(fb.get_pixel(14, 15), Color::WHITE);
        assert_eq!(fb.get_pixel(30, 15), Color::WHITE);
        // Red rect logical x 20..40 clipped at logical 30:
        // device x 30..45 painted, 45+ untouched.
        assert_eq!(fb.get_pixel(44, 50), Color::rgb(255, 0, 0));
        assert_eq!(fb.get_pixel(45, 50), Color::WHITE);
    }

    #[test]
    fn scale_glyph_position_and_image() {
        let mut fb = fb_with_bg(90, 90);
        let bmp = AlphaBitmap {
            width: 2,
            height: 2,
            left: 0,
            top: 2,
            data: vec![255, 255, 255, 255],
        };
        let img = Image::new(40, 20, vec![Color::BLACK.to_argb_u32(); 800]);
        let drawn_h;
        {
            let mut p = Painter::new(&mut fb);
            p.set_scale(1.5);
            // Logical (10, 10) -> device (15, 15); bitmap is already
            // device-resolution, so it covers exactly 2x2 device px.
            p.glyph_at(&bmp, 10.0, 10.0, Color::BLACK);
            drawn_h = p.image_scaled(&img, 0.0, 20.0, 20.0, 20.0);
        }
        assert_eq!(fb.get_pixel(15, 15), Color::BLACK);
        assert_eq!(fb.get_pixel(16, 16), Color::BLACK);
        assert_eq!(fb.get_pixel(17, 15), Color::WHITE);
        // Image 40x20 into logical 20x20 box: drawn 20x10 logical
        // (30x15 device), height reported back in logical pixels.
        assert_eq!(drawn_h, 10.0);
        assert_eq!(fb.get_pixel(29, 30 + 14), Color::BLACK);
        assert_eq!(fb.get_pixel(30, 44), Color::WHITE);
    }

    #[test]
    fn scale_recording_scene_is_device_pixels() {
        let mut scene = Scene::new(1770, 1140);
        {
            let mut p = Painter::recording(&mut scene);
            p.set_scale(1.5);
            p.fill_rect(Rect::new(100.0, 50.0, 200.0, 40.0), Color::BLACK);
        }
        scene.finish();
        assert_eq!(scene.stats().quads, 1);
        // Quad geometry is in device pixels for the swapchain.
        let dbg = format!("{:?}", scene.quads()[0]);
        assert!(dbg.contains("150.0"), "quad not scaled: {dbg}");
        assert!(dbg.contains("300.0"), "quad not scaled: {dbg}");
    }

    #[test]
    fn glass_panel_blurs_backdrop_and_rims() {
        // Sharp black/white split backdrop; glass over the seam must
        // produce intermediate (blurred) pixels, not a hard edge.
        let mut fb = Framebuffer::new(120, 80);
        fb.fill(Color::WHITE);
        {
            let mut p = Painter::new(&mut fb);
            p.fill_rect(Rect::new(60.0, 0.0, 60.0, 80.0), Color::BLACK);
        }
        {
            let mut p = Painter::new(&mut fb);
            p.glass_panel(
                Rect::new(20.0, 10.0, 80.0, 60.0),
                12.0,
                Color::rgb(0x1e, 0x3a, 0x5f).with_alpha(90),
                16.0,
            );
        }
        let seam = fb.get_pixel(60, 40);
        assert!(seam.r > 30 && seam.r < 225, "seam not blurred: {seam:?}");
        // Outside panel untouched; rim brighter than interior near top edge.
        assert_eq!(fb.get_pixel(2, 2), Color::WHITE);
        assert!(fb.get_pixel(60, 10).luminance() > fb.get_pixel(60, 40).luminance());
        // Recording mode records quads without panicking.
        let mut scene = Scene::new(200, 120);
        {
            let mut p = Painter::recording(&mut scene);
            p.glass_panel(
                Rect::new(10.0, 10.0, 100.0, 60.0),
                12.0,
                Color::WHITE.with_alpha(80),
                14.0,
            );
        }
        scene.finish();
        assert!(scene.stats().quads >= 2);
    }

    #[test]
    fn glass_interior_pixel_is_exact() {
        // Golden pixel pinning the interior fast paths (no refraction
        // sqrt, no rim blend, row-hoisted sheen): output must stay
        // bit-identical to the unoptimized formula. Uniform white
        // backdrop, tint rgba(30,58,95,90) blends to (176,185,199),
        // row sheen at y=40 lerps toward white to (180,188,202).
        let mut fb = Framebuffer::new(120, 80);
        fb.fill(Color::WHITE);
        {
            let mut p = Painter::new(&mut fb);
            p.glass_panel(
                Rect::new(20.0, 10.0, 80.0, 60.0),
                12.0,
                Color::rgb(30, 58, 95).with_alpha(90),
                16.0,
            );
        }
        assert_eq!(fb.get_pixel(60, 40), Color::rgb(180, 188, 202));
    }

    #[test]
    fn glass_backdrop_snapshot_is_region_sized_and_reused() {
        // Large window, small panel: snapshot must be panel-sized
        // (downsampled), not window-sized, and its buffer retained
        // for the next panel/frame instead of reallocating.
        let mut fb = Framebuffer::new(1920, 1080);
        fb.fill(Color::rgb(0x12, 0x22, 0x38));
        {
            let mut p = Painter::new(&mut fb);
            p.glass_panel(
                Rect::new(100.0, 100.0, 300.0, 80.0),
                12.0,
                Color::WHITE.with_alpha(60),
                16.0,
            );
        }
        let cap = fb.glass_scratch_capacity();
        assert!(cap > 0, "scratch not retained");
        // Quarter-res snapshot of ~332x112 region, far below window.
        assert!(cap < 20_000, "snapshot too large: {cap}");
        {
            let mut p = Painter::new(&mut fb);
            p.glass_panel(
                Rect::new(100.0, 100.0, 300.0, 80.0),
                12.0,
                Color::WHITE.with_alpha(60),
                16.0,
            );
        }
        assert_eq!(fb.glass_scratch_capacity(), cap, "buffer reallocated");
    }
}

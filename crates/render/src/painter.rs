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

/// Per-corner elliptical radii in CSS corner order
/// (top-left, top-right, bottom-right, bottom-left); each
/// corner is `(horizontal, vertical)` in logical pixels. A
/// corner with either radius zero is square. Callers resolve
/// percentages and corner-overlap scaling before handing
/// radii here (the browser engine does, per CSS Backgrounds);
/// the painter only clamps negatives/non-finite values away.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CornerRadii {
    pub corners: [(f32, f32); 4],
}

impl CornerRadii {
    pub const ZERO: CornerRadii = CornerRadii {
        corners: [(0.0, 0.0); 4],
    };
    pub fn uniform(radius: f32) -> CornerRadii {
        CornerRadii {
            corners: [(radius, radius); 4],
        }
    }
    pub fn is_zero(&self) -> bool {
        self.corners.iter().all(|&(rx, ry)| !(rx > 0.0 && ry > 0.0))
    }
    /// Radii scaled by `k` (device-pixel conversion), with
    /// square corners normalized to `(0, 0)`.
    fn scaled(&self, k: f32) -> CornerRadii {
        let mut corners = [(0.0, 0.0); 4];
        for (out, &(rx, ry)) in corners.iter_mut().zip(&self.corners) {
            if rx > 0.0 && ry > 0.0 && rx.is_finite() && ry.is_finite() {
                *out = (rx * k, ry * k);
            }
        }
        CornerRadii { corners }
    }
    /// Radii shrunk by a uniform inset (border width): the
    /// inner curve of a border ring / padding box.
    fn inset(&self, by: f32) -> CornerRadii {
        let mut corners = [(0.0, 0.0); 4];
        for (out, &(rx, ry)) in corners.iter_mut().zip(&self.corners) {
            let (rx, ry) = ((rx - by).max(0.0), (ry - by).max(0.0));
            if rx > 0.0 && ry > 0.0 {
                *out = (rx, ry);
            }
        }
        CornerRadii { corners }
    }
}

/// One rounded clip shape on the painter's clip stack, in
/// device pixels. `clip_x`/`clip_y` model one-axis clipping
/// (CSS `overflow-x: clip` with `overflow-y: visible`): the
/// corner curve cuts only where the point is inside the box
/// on the visible axis too, so content past the box on the
/// visible axis is untouched.
#[derive(Clone, Copy, Debug)]
struct RoundedClipShape {
    rect: Rect,
    radii: CornerRadii,
    clip_x: bool,
    clip_y: bool,
}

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
    /// Rounded clip shapes (device px) intersected with
    /// `clip`; empty in the common rectangular case.
    rounded_clips: Vec<RoundedClipShape>,
    /// Saved `(clip, rounded_clips.len())` per push.
    clip_stack: Vec<(Rect, usize)>,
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
            rounded_clips: Vec::new(),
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
            rounded_clips: Vec::new(),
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
        self.clip_stack.push((self.clip, self.rounded_clips.len()));
        // Snap clip edges to device pixels: a fractional clip edge
        // would let a half-covered seam of the clipped content show.
        let device = self.scale.rect_to_device(rect);
        self.clip = self.clip.intersect(device).unwrap_or(Rect::ZERO);
    }

    /// Like [`Painter::push_clip`], but the clip shape is the
    /// rounded rectangle `rect` with per-corner elliptical
    /// `radii` (CSS `border-radius` + `overflow` clipping):
    /// drawing is cut by the corner curves with 1px
    /// anti-aliased coverage on the CPU path, for fills, text
    /// glyphs, and images alike. Nested rounded clips
    /// intersect. In recording (GPU scene) mode the shape
    /// degrades to its bounding-rect scissor -- the scene has
    /// no rounded-scissor quad yet (labeled limit; the
    /// browser paints on the CPU path).
    pub fn push_rounded_clip(&mut self, rect: Rect, radii: CornerRadii) {
        self.push_rounded_clip_axes(rect, radii, true, true);
    }

    /// [`Painter::push_rounded_clip`] for one-axis clipping:
    /// with `clip_y == false` only the left/right edges and
    /// the corner curves (where the point is vertically
    /// inside the box) cut; content above/below the box
    /// paints untouched, matching CSS one-axis `overflow`.
    pub fn push_rounded_clip_axes(
        &mut self,
        rect: Rect,
        radii: CornerRadii,
        clip_x: bool,
        clip_y: bool,
    ) {
        // The scissor bounds only the clipped axes; a visible
        // axis expands to a large span so spill paints, and
        // the shape below cuts the corner curve.
        const SPAN: f32 = 1_000_000.0;
        self.push_clip(Rect::new(
            if clip_x { rect.x() } else { -SPAN },
            if clip_y { rect.y() } else { -SPAN },
            if clip_x { rect.width() } else { SPAN * 2.0 },
            if clip_y { rect.height() } else { SPAN * 2.0 },
        ));
        if !radii.is_zero() {
            // The shape keeps the unsnapped device rect: its
            // curve is anti-aliased, unlike the hard scissor.
            self.rounded_clips.push(RoundedClipShape {
                rect: self.rect_s(rect),
                radii: radii.scaled(self.scale.get()),
                clip_x,
                clip_y,
            });
        }
    }

    pub fn pop_clip(&mut self) {
        if let Some((prev, rounded_len)) = self.clip_stack.pop() {
            self.clip = prev;
            self.rounded_clips.truncate(rounded_len);
        }
    }

    /// Coverage multiplier (0..=1) of the rounded clip stack
    /// at a device-pixel point; 1 when no rounded clip is
    /// active or the point is clear of every corner curve.
    fn rounded_clip_coverage(&self, px: f32, py: f32) -> f32 {
        let mut coverage = 1.0f32;
        for shape in &self.rounded_clips {
            coverage *= rounded_clip_shape_coverage(px, py, shape);
            if coverage <= 0.0 {
                return 0.0;
            }
        }
        coverage
    }

    /// Set the clip directly (intersected with the framebuffer bounds).
    pub fn set_clip(&mut self, rect: Rect) {
        self.rounded_clips.clear();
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
        let coverage = coverage * self.rounded_clip_coverage(cx, cy);
        if coverage <= 0.0 {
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
                let mut coverage = (0.5 - d).clamp(0.0, 1.0);
                if coverage > 0.0 && !self.rounded_clips.is_empty() {
                    coverage *= self.rounded_clip_coverage(x as f32 + 0.5, y as f32 + 0.5);
                }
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
            && self.rounded_clips.is_empty()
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

    /// Filled rectangle with per-corner elliptical radii
    /// (CSS `border-radius` background painting), anti-aliased
    /// via the corner-ellipse signed distance. Zero radii
    /// degrade to [`Painter::fill_rect`]. Recording mode
    /// approximates the curve with an arc-segment polygon tile
    /// (the scene has no per-corner quad yet).
    pub fn rounded_rect_corners(&mut self, rect: Rect, radii: CornerRadii, color: Color) {
        let (rect, radii) = (self.rect_s(rect), radii.scaled(self.scale.get()));
        if radii.is_zero() {
            self.fill_rect_phys(rect, color);
            return;
        }
        if let Target::Scene(scene) = &mut self.target {
            let points = rounded_corners_points(rect, &radii);
            scene.polygon(&points, color, self.clip);
            return;
        }
        if rect.is_empty() {
            return;
        }
        self.rasterize(rect, color, |px, py| {
            rounded_corners_sdf(px, py, rect, &radii)
        });
    }

    /// Border ring inside `rect` following per-corner
    /// elliptical radii: the area between the outer curve
    /// (`radii`) and the inner curve (`radii` shrunk by
    /// `width`), anti-aliased on both edges. Recording mode
    /// approximates with a bridged polygon ring tile (a faint
    /// AA seam where the bridge crosses the ring is possible;
    /// the CPU path is exact).
    pub fn border_corners(&mut self, rect: Rect, radii: CornerRadii, width: f32, color: Color) {
        let (rect, radii, width) = (
            self.rect_s(rect),
            radii.scaled(self.scale.get()),
            self.s(width),
        );
        if rect.is_empty() || width <= 0.0 || color.a == 0 {
            return;
        }
        let inner_rect = rect.inflate(-width);
        let inner_radii = radii.inset(width);
        if let Target::Scene(scene) = &mut self.target {
            let mut points = rounded_corners_points(rect, &radii);
            if !inner_rect.is_empty() {
                // Bridge to the inner loop, reversed, so the
                // even-odd tile fill leaves the interior hollow.
                let mut inner = rounded_corners_points(inner_rect, &inner_radii);
                inner.reverse();
                points.extend(inner);
            }
            scene.polygon(&points, color, self.clip);
            return;
        }
        self.rasterize(rect, color, |px, py| {
            let outer = rounded_corners_sdf(px, py, rect, &radii);
            if inner_rect.is_empty() {
                return outer;
            }
            let inner = rounded_corners_sdf(px, py, inner_rect, &inner_radii);
            outer.max(-inner)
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
                let mut coverage = (0.5 - d).clamp(0.0, 1.0);
                if coverage > 0.0 && !self.rounded_clips.is_empty() {
                    coverage *= self.rounded_clip_coverage(x as f32 + 0.5, cy);
                }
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
                let coverage = (0.5 - d).clamp(0.0, 1.0) * self.rounded_clip_coverage(px, py);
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
        let rounded = self.rounded_clips.clone();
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
                let cov = if rounded.is_empty() {
                    cov
                } else {
                    let c = rounded
                        .iter()
                        .map(|shape| {
                            rounded_clip_shape_coverage(fx as f32 + 0.5, fy as f32 + 0.5, shape)
                        })
                        .product::<f32>();
                    (f32::from(cov) * c).round() as u8
                };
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
        let rounded = self.rounded_clips.clone();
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
                let mut a = px >> 24;
                if a == 0 {
                    continue;
                }
                if !rounded.is_empty() {
                    let c = rounded
                        .iter()
                        .map(|shape| {
                            rounded_clip_shape_coverage(fx as f32 + 0.5, fy as f32 + 0.5, shape)
                        })
                        .product::<f32>();
                    a = (a as f32 * c).round() as u32;
                    if a == 0 {
                        continue;
                    }
                }
                let i = (fy * fw + fx) as usize;
                pixels[i] = if a == 255 {
                    px
                } else {
                    let mut src = Color::from_argb_u32(px);
                    src.a = a as u8;
                    src.blend_over(Color::from_argb_u32(pixels[i]))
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

/// Signed distance to a rectangle with per-corner elliptical
/// radii (negative inside). In a corner's quadrant the
/// distance is the ellipse implicit function over its
/// gradient magnitude -- a close approximation near the
/// curve, which is where the 1px AA band reads it; straight
/// regions use the exact rectangle distance. Honest limit:
/// far from the curve the value is approximate, but coverage
/// saturates there either way.
fn rounded_corners_sdf(px: f32, py: f32, rect: Rect, radii: &CornerRadii) -> f32 {
    // (corner index, ellipse center) for the quadrant the
    // point falls in, when that corner is rounded.
    let [tl, tr, br, bl] = radii.corners;
    let corner = if px < rect.left() + tl.0 && py < rect.top() + tl.1 && tl.0 > 0.0 {
        Some((tl, rect.left() + tl.0, rect.top() + tl.1))
    } else if px > rect.right() - tr.0 && py < rect.top() + tr.1 && tr.0 > 0.0 {
        Some((tr, rect.right() - tr.0, rect.top() + tr.1))
    } else if px > rect.right() - br.0 && py > rect.bottom() - br.1 && br.0 > 0.0 {
        Some((br, rect.right() - br.0, rect.bottom() - br.1))
    } else if px < rect.left() + bl.0 && py > rect.bottom() - bl.1 && bl.0 > 0.0 {
        Some((bl, rect.left() + bl.0, rect.bottom() - bl.1))
    } else {
        None
    };
    match corner {
        Some(((rx, ry), cx, cy)) => {
            let (dx, dy) = (px - cx, py - cy);
            let f = (dx / rx).powi(2) + (dy / ry).powi(2) - 1.0;
            let grad = ((2.0 * dx / (rx * rx)).powi(2) + (2.0 * dy / (ry * ry)).powi(2)).sqrt();
            if grad > 0.0 {
                f / grad
            } else {
                -rx.min(ry)
            }
        }
        None => rect_sdf(px, py, rect),
    }
}

/// Coverage of one rounded clip shape at a device point.
/// Points clear of the corner bands inside the box are fully
/// covered; outside the box on a clipped axis coverage is
/// zero (the rect scissor already enforces that, this keeps
/// the function self-contained for glyph/image paths), and
/// outside on a visible axis coverage is full.
fn rounded_clip_shape_coverage(px: f32, py: f32, shape: &RoundedClipShape) -> f32 {
    let rect = shape.rect;
    let inside_x = px >= rect.left() && px < rect.right();
    let inside_y = py >= rect.top() && py < rect.bottom();
    if shape.clip_x && !inside_x {
        // Anti-alias the straight edge like the shape SDF.
        let d = (rect.left() - px).max(px - rect.right());
        return (0.5 - d).clamp(0.0, 1.0);
    }
    if shape.clip_y && !inside_y {
        let d = (rect.top() - py).max(py - rect.bottom());
        return (0.5 - d).clamp(0.0, 1.0);
    }
    if !inside_x || !inside_y {
        // Past the box on a visible axis: no cut.
        return 1.0;
    }
    (0.5 - rounded_corners_sdf(px, py, rect, &shape.radii)).clamp(0.0, 1.0)
}

/// Arc-segment polygon approximating a per-corner rounded
/// rectangle (recording-mode tiles). Segment count grows
/// with radius so large curves stay smooth, capped so a
/// huge radius cannot explode the tile rasterization.
fn rounded_corners_points(rect: Rect, radii: &CornerRadii) -> Vec<Point> {
    let [tl, tr, br, bl] = radii.corners;
    // (radii, center, start angle) walking clockwise from
    // the top-left corner's top point.
    let corners = [
        (
            tl,
            rect.left() + tl.0,
            rect.top() + tl.1,
            std::f32::consts::PI,
        ),
        (
            tr,
            rect.right() - tr.0,
            rect.top() + tr.1,
            -std::f32::consts::FRAC_PI_2,
        ),
        (br, rect.right() - br.0, rect.bottom() - br.1, 0.0),
        (
            bl,
            rect.left() + bl.0,
            rect.bottom() - bl.1,
            std::f32::consts::FRAC_PI_2,
        ),
    ];
    let mut points = Vec::new();
    for ((rx, ry), cx, cy, start) in corners {
        if rx <= 0.0 || ry <= 0.0 {
            // Square corner: the rect corner itself.
            let x = if cx <= rect.center().x {
                rect.left()
            } else {
                rect.right()
            };
            let y = if cy <= rect.center().y {
                rect.top()
            } else {
                rect.bottom()
            };
            points.push(Point::new(x, y));
            continue;
        }
        let segments = ((rx.max(ry) / 4.0).ceil() as usize).clamp(4, 24);
        for i in 0..=segments {
            let angle = start + std::f32::consts::FRAC_PI_2 * i as f32 / segments as f32;
            points.push(Point::new(cx + rx * angle.cos(), cy + ry * angle.sin()));
        }
    }
    points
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

/// One stop of a multi-stop gradient: `offset` in `0.0..=1.0`
/// along the gradient axis (values outside are clamped when
/// sampling), `color` the color at that offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    pub offset: f32,
    pub color: Color,
}

impl GradientStop {
    pub fn new(offset: f32, color: Color) -> GradientStop {
        GradientStop {
            offset: if offset.is_finite() {
                offset.clamp(0.0, 1.0)
            } else {
                0.0
            },
            color,
        }
    }
}

/// Sample a gradient at `t` (clamped to `0.0..=1.0`). Stops
/// need not be sorted; an empty stop list samples transparent,
/// a single stop samples that color everywhere. Between stops
/// colors lerp linearly (the same lerp the vertical gradient
/// quad uses, so CPU and recorded output agree in spirit).
pub fn sample_gradient(stops: &[GradientStop], t: f32) -> Color {
    if stops.is_empty() {
        return Color::TRANSPARENT;
    }
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut sorted: Vec<GradientStop> = stops.to_vec();
    sorted.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    if t <= sorted[0].offset {
        return sorted[0].color;
    }
    let last = sorted[sorted.len() - 1];
    if t >= last.offset {
        return last.color;
    }
    for pair in sorted.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t >= a.offset && t <= b.offset {
            let span = b.offset - a.offset;
            let local = if span > 0.0 {
                (t - a.offset) / span
            } else {
                0.0
            };
            return a.color.lerp(b.color, local);
        }
    }
    last.color
}

/// Dash pattern for stroked lines/borders, in logical pixels:
/// `on` painted, `off` skipped, repeating, starting `phase`
/// pixels into the pattern (phase animates the marching-ants
/// selection marquee). Non-positive/non-finite lengths degrade
/// to a solid stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashPattern {
    pub on: f32,
    pub off: f32,
    pub phase: f32,
}

impl DashPattern {
    pub const DASHED: DashPattern = DashPattern {
        on: 6.0,
        off: 4.0,
        phase: 0.0,
    };
    pub const DOTTED: DashPattern = DashPattern {
        on: 1.5,
        off: 3.0,
        phase: 0.0,
    };
    pub const SOLID: DashPattern = DashPattern {
        on: f32::INFINITY,
        off: 0.0,
        phase: 0.0,
    };

    pub fn new(on: f32, off: f32) -> DashPattern {
        DashPattern {
            on,
            off,
            phase: 0.0,
        }
    }
    pub fn with_phase(mut self, phase: f32) -> DashPattern {
        self.phase = if phase.is_finite() { phase } else { 0.0 };
        self
    }
    fn is_solid(&self) -> bool {
        !(self.on > 0.0) || !(self.off > 0.0) || !self.on.is_finite()
    }
    /// Is the stroke painted at arc-length `distance`?
    pub fn is_on(&self, distance: f32) -> bool {
        if self.is_solid() {
            return true;
        }
        let period = self.on + self.off;
        let d = (distance + self.phase).rem_euclid(period);
        d < self.on
    }
    /// Painted sub-intervals of `[0, length]` as
    /// `(start, end)` arc-length pairs, in order.
    pub fn intervals(&self, length: f32) -> Vec<(f32, f32)> {
        if !(length > 0.0) || !length.is_finite() {
            return Vec::new();
        }
        if self.is_solid() {
            return vec![(0.0, length)];
        }
        let period = self.on + self.off;
        // Position of distance 0 inside the pattern.
        let start = self.phase.rem_euclid(period);
        let mut out = Vec::new();
        let mut d = 0.0f32;
        let mut pos = start;
        // Bounded: each iteration advances by at least the
        // smaller of on/off, both positive here.
        while d < length {
            if pos < self.on {
                let end = (d + (self.on - pos)).min(length);
                if end > d {
                    out.push((d, end));
                }
                d = end;
                pos = self.on;
            } else {
                let advance = period - pos;
                d += advance;
                pos = 0.0;
            }
        }
        out
    }
}

/// Point on a circle; angles are radians, 0 = +x axis,
/// positive clockwise (screen coordinates, y down) — so
/// `-FRAC_PI_2` is the top, where progress rings start.
fn arc_point(center: Point, radius: f32, angle: f32) -> Point {
    Point::new(
        center.x + radius * angle.cos(),
        center.y + radius * angle.sin(),
    )
}

/// Segment count for approximating an arc/ellipse of the given
/// radius and sweep so chord error stays sub-pixel, capped so
/// huge radii cannot explode tile rasterization.
fn arc_segments(radius: f32, sweep: f32) -> usize {
    let by_sweep = (sweep.abs() / (std::f32::consts::PI / 24.0)).ceil() as usize;
    let by_radius = (radius.abs() / 3.0).ceil() as usize;
    by_sweep.max(by_radius).clamp(4, 128)
}

impl<'a> Painter<'a> {
    /// Dashed/dotted straight line (round caps per dash, like
    /// [`Painter::line`]). Recording mode decomposes into the
    /// same dash segments, so CPU and GPU output match.
    pub fn dashed_line(
        &mut self,
        from: Point,
        to: Point,
        width: f32,
        color: Color,
        dash: DashPattern,
    ) {
        let length = from.distance(to);
        if !(length > 0.0) || !length.is_finite() {
            // Zero-length: a dot, matching round-cap line().
            self.line(from, to, width, color);
            return;
        }
        let (ux, uy) = ((to.x - from.x) / length, (to.y - from.y) / length);
        for (a, b) in dash.intervals(length) {
            self.line(
                Point::new(from.x + ux * a, from.y + uy * a),
                Point::new(from.x + ux * b, from.y + uy * b),
                width,
                color,
            );
        }
    }

    /// Dashed border inside a rounded rectangle — the
    /// selection marquee / drop-target outline. Dashes follow
    /// arc length around the whole perimeter (corner arcs
    /// included) so the pattern is continuous at corners;
    /// animate `dash.phase` for marching ants.
    pub fn dashed_border(
        &mut self,
        rect: Rect,
        radius: f32,
        width: f32,
        color: Color,
        dash: DashPattern,
    ) {
        if rect.is_empty() || width <= 0.0 || color.a == 0 {
            return;
        }
        if dash.is_solid() {
            self.border(rect, radius, width, color);
            return;
        }
        // Walk the border path (inset by half width, like
        // border()) as a dense polyline with cumulative length.
        let half = width / 2.0;
        let path = rect.inflate(-half);
        if path.is_empty() {
            self.border(rect, radius, width, color);
            return;
        }
        let r = clamp_radius(rect, radius);
        let pr = (r - half).max(0.0);
        let corners = [
            // (center, start angle) clockwise from top-left.
            (
                Point::new(path.left() + pr, path.top() + pr),
                std::f32::consts::PI,
            ),
            (
                Point::new(path.right() - pr, path.top() + pr),
                -std::f32::consts::FRAC_PI_2,
            ),
            (Point::new(path.right() - pr, path.bottom() - pr), 0.0),
            (
                Point::new(path.left() + pr, path.bottom() - pr),
                std::f32::consts::FRAC_PI_2,
            ),
        ];
        let mut points: Vec<Point> = Vec::new();
        if pr <= 0.0 {
            points = vec![
                Point::new(path.left(), path.top()),
                Point::new(path.right(), path.top()),
                Point::new(path.right(), path.bottom()),
                Point::new(path.left(), path.bottom()),
            ];
        } else {
            let segments = arc_segments(pr, std::f32::consts::FRAC_PI_2);
            for (center, start) in corners {
                for i in 0..=segments {
                    let angle = start + std::f32::consts::FRAC_PI_2 * i as f32 / segments as f32;
                    points.push(arc_point(center, pr, angle));
                }
            }
        }
        // Cumulative arc length, closed loop.
        let n = points.len();
        let mut cum = vec![0.0f32; n + 1];
        for i in 0..n {
            cum[i + 1] = cum[i] + points[i].distance(points[(i + 1) % n]);
        }
        let total = cum[n];
        let point_at = |d: f32| -> Point {
            let d = d.clamp(0.0, total);
            let mut i = 0;
            while i + 1 < n && cum[i + 1] < d {
                i += 1;
            }
            let seg = cum[i + 1] - cum[i];
            let t = if seg > 0.0 { (d - cum[i]) / seg } else { 0.0 };
            let a = points[i];
            let b = points[(i + 1) % n];
            Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
        };
        for (a, b) in dash.intervals(total) {
            // Subdivide long dashes at path vertices so corner
            // arcs are followed, not chorded across.
            let mut d = a;
            while d < b {
                let next_vertex = cum
                    .iter()
                    .copied()
                    .filter(|&c| c > d + 0.01 && c < b)
                    .fold(b, f32::min);
                self.line(point_at(d), point_at(next_vertex), width, color);
                d = next_vertex;
            }
        }
    }

    /// Filled ellipse, anti-aliased. CPU mode uses the
    /// implicit-function SDF; recording mode a polygon tile.
    pub fn ellipse(&mut self, center: Point, rx: f32, ry: f32, color: Color) {
        if !(rx > 0.0) || !(ry > 0.0) || color.a == 0 {
            return;
        }
        if (rx - ry).abs() < 0.01 {
            self.circle(center, rx, color);
            return;
        }
        let (center, rx, ry) = (self.point_s(center), self.s(rx), self.s(ry));
        if matches!(self.target, Target::Scene(_)) {
            let segments = arc_segments(rx.max(ry), std::f32::consts::TAU);
            let points: Vec<Point> = (0..segments)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / segments as f32;
                    Point::new(center.x + rx * a.cos(), center.y + ry * a.sin())
                })
                .collect();
            self.polygon_phys(&points, color);
            return;
        }
        let bounds = Rect::new(center.x - rx, center.y - ry, rx * 2.0, ry * 2.0);
        self.rasterize(bounds, color, |px, py| ellipse_sdf(px, py, center, rx, ry));
    }

    /// Stroked ellipse outline, centered on the ellipse curve.
    pub fn ellipse_border(&mut self, center: Point, rx: f32, ry: f32, width: f32, color: Color) {
        if !(rx > 0.0) || !(ry > 0.0) || width <= 0.0 || color.a == 0 {
            return;
        }
        if (rx - ry).abs() < 0.01 {
            self.circle_border(center, rx, width, color);
            return;
        }
        let (center, rx, ry, width) = (self.point_s(center), self.s(rx), self.s(ry), self.s(width));
        if matches!(self.target, Target::Scene(_)) {
            // Ring tile: outer loop bridged to reversed inner.
            let segments = arc_segments(rx.max(ry), std::f32::consts::TAU);
            let half = width / 2.0;
            let mut points: Vec<Point> = (0..segments)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / segments as f32;
                    Point::new(
                        center.x + (rx + half) * a.cos(),
                        center.y + (ry + half) * a.sin(),
                    )
                })
                .collect();
            let inner: Vec<Point> = (0..segments)
                .rev()
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / segments as f32;
                    Point::new(
                        center.x + (rx - half).max(0.0) * a.cos(),
                        center.y + (ry - half).max(0.0) * a.sin(),
                    )
                })
                .collect();
            points.extend(inner);
            self.polygon_phys(&points, color);
            return;
        }
        let half = width / 2.0;
        let bounds = Rect::new(
            center.x - rx - half,
            center.y - ry - half,
            (rx + half) * 2.0,
            (ry + half) * 2.0,
        );
        self.rasterize(bounds, color, |px, py| {
            ellipse_sdf(px, py, center, rx, ry).abs() - half
        });
    }

    /// Stroked circular arc from `start` sweeping `sweep`
    /// radians (positive = clockwise, y down; negative sweeps
    /// counter-clockwise). Round caps. The spinner /
    /// progress-ring primitive; a full `TAU` sweep is a ring.
    pub fn arc(
        &mut self,
        center: Point,
        radius: f32,
        start: f32,
        sweep: f32,
        width: f32,
        color: Color,
    ) {
        if !(radius > 0.0) || width <= 0.0 || color.a == 0 || !start.is_finite() {
            return;
        }
        let sweep = if sweep.is_finite() {
            sweep.clamp(-std::f32::consts::TAU, std::f32::consts::TAU)
        } else {
            0.0
        };
        if sweep.abs() >= std::f32::consts::TAU - 0.001 {
            self.circle_border(center, radius, width, color);
            return;
        }
        let segments = arc_segments(radius, sweep);
        let mut prev = arc_point(center, radius, start);
        if sweep == 0.0 {
            self.circle(prev, width / 2.0, color);
            return;
        }
        for i in 1..=segments {
            let angle = start + sweep * i as f32 / segments as f32;
            let point = arc_point(center, radius, angle);
            self.line(prev, point, width, color);
            prev = point;
        }
    }

    /// Filled pie wedge from `start` sweeping `sweep` radians
    /// (clockwise positive). Full sweep is a disc.
    pub fn pie(&mut self, center: Point, radius: f32, start: f32, sweep: f32, color: Color) {
        if !(radius > 0.0) || color.a == 0 || !start.is_finite() {
            return;
        }
        let sweep = if sweep.is_finite() {
            sweep.clamp(-std::f32::consts::TAU, std::f32::consts::TAU)
        } else {
            0.0
        };
        if sweep.abs() >= std::f32::consts::TAU - 0.001 {
            self.circle(center, radius, color);
            return;
        }
        if sweep == 0.0 {
            return;
        }
        let segments = arc_segments(radius, sweep);
        let mut points = vec![center];
        for i in 0..=segments {
            points.push(arc_point(
                center,
                radius,
                start + sweep * i as f32 / segments as f32,
            ));
        }
        self.polygon(&points, color);
    }

    /// Filled ring segment between `inner` and `outer` radius
    /// (donut slice) — the determinate progress ring with
    /// flat radial ends. Full sweep is a complete ring.
    pub fn ring_segment(
        &mut self,
        center: Point,
        outer: f32,
        inner: f32,
        start: f32,
        sweep: f32,
        color: Color,
    ) {
        if !(outer > 0.0) || color.a == 0 || !start.is_finite() {
            return;
        }
        let inner = inner.clamp(0.0, outer);
        if inner <= 0.0 {
            self.pie(center, outer, start, sweep, color);
            return;
        }
        let sweep = if sweep.is_finite() {
            sweep.clamp(-std::f32::consts::TAU, std::f32::consts::TAU)
        } else {
            0.0
        };
        if sweep == 0.0 {
            return;
        }
        let segments = arc_segments(outer, sweep);
        let mut points: Vec<Point> = (0..=segments)
            .map(|i| arc_point(center, outer, start + sweep * i as f32 / segments as f32))
            .collect();
        points.extend(
            (0..=segments)
                .rev()
                .map(|i| arc_point(center, inner, start + sweep * i as f32 / segments as f32)),
        );
        self.polygon(&points, color);
    }

    /// Stroked polyline through `points` with round joins and
    /// caps; `closed` joins the last point back to the first.
    pub fn polyline(&mut self, points: &[Point], width: f32, color: Color, closed: bool) {
        if points.len() < 2 || width <= 0.0 || color.a == 0 {
            if points.len() == 1 && width > 0.0 {
                self.circle(points[0], width / 2.0, color);
            }
            return;
        }
        for pair in points.windows(2) {
            self.line(pair[0], pair[1], width, color);
        }
        if closed {
            self.line(points[points.len() - 1], points[0], width, color);
        }
    }

    /// Stroked cubic Bezier, adaptively flattened to sub-pixel
    /// chord error (recursion capped; degenerate control
    /// points degrade to a line/dot, never a hang).
    pub fn cubic_bezier(
        &mut self,
        p0: Point,
        p1: Point,
        p2: Point,
        p3: Point,
        width: f32,
        color: Color,
    ) {
        if width <= 0.0 || color.a == 0 {
            return;
        }
        let mut points = vec![p0];
        flatten_cubic(p0, p1, p2, p3, 0.25, 0, &mut points);
        self.polyline(&points, width, color, false);
    }

    /// Stroked quadratic Bezier (see [`Painter::cubic_bezier`]).
    pub fn quadratic_bezier(&mut self, p0: Point, p1: Point, p2: Point, width: f32, color: Color) {
        // Degree-elevate to cubic and reuse the flattener.
        let c1 = Point::new(
            p0.x + (p1.x - p0.x) * 2.0 / 3.0,
            p0.y + (p1.y - p0.y) * 2.0 / 3.0,
        );
        let c2 = Point::new(
            p2.x + (p1.x - p2.x) * 2.0 / 3.0,
            p2.y + (p1.y - p2.y) * 2.0 / 3.0,
        );
        self.cubic_bezier(p0, c1, c2, p2, width, color);
    }

    /// Multi-stop linear gradient inside a rounded rectangle,
    /// along `angle` radians (0 = left-to-right, `FRAC_PI_2`
    /// = top-to-bottom, clockwise positive). The gradient axis
    /// spans the rect's projection extent, CSS-style, so stops
    /// 0 and 1 land on the extreme corners. CPU mode is exact
    /// per-pixel; recording mode decomposes a square-corner
    /// rect into clipped band polygons along the axis, and a
    /// rounded rect into the vertical gradient quad sampled at
    /// the top/bottom edge midpoints (labeled approximation —
    /// the scene has no angled-gradient quad yet).
    pub fn linear_gradient(&mut self, rect: Rect, radius: f32, angle: f32, stops: &[GradientStop]) {
        if rect.is_empty() || stops.is_empty() || !angle.is_finite() {
            return;
        }
        let (dx, dy) = (angle.cos(), angle.sin());
        let center = rect.center();
        // Half-extent of the rect projected on the axis.
        let half = (rect.width() / 2.0 * dx.abs()) + (rect.height() / 2.0 * dy.abs());
        if !(half > 0.0) {
            return;
        }
        let t_at = |px: f32, py: f32| -> f32 {
            (((px - center.x) * dx + (py - center.y) * dy) / (2.0 * half) + 0.5).clamp(0.0, 1.0)
        };
        if matches!(self.target, Target::Scene(_)) {
            if radius > 0.5 {
                let top = sample_gradient(stops, t_at(center.x, rect.top()));
                let bottom = sample_gradient(stops, t_at(center.x, rect.bottom()));
                self.rounded_rect_gradient(rect, radius, top, bottom);
                return;
            }
            // Band polygons: strips perpendicular to the axis,
            // clipped to the rect (Sutherland-Hodgman).
            const BANDS: usize = 48;
            let (px, py) = (-dy, dx); // perpendicular
            let reach = rect.width().max(rect.height());
            for i in 0..BANDS {
                let t0 = i as f32 / BANDS as f32;
                let t1 = (i + 1) as f32 / BANDS as f32;
                let a0 = (t0 - 0.5) * 2.0 * half;
                let a1 = (t1 - 0.5) * 2.0 * half;
                let strip = [
                    Point::new(
                        center.x + dx * a0 - px * reach,
                        center.y + dy * a0 - py * reach,
                    ),
                    Point::new(
                        center.x + dx * a1 - px * reach,
                        center.y + dy * a1 - py * reach,
                    ),
                    Point::new(
                        center.x + dx * a1 + px * reach,
                        center.y + dy * a1 + py * reach,
                    ),
                    Point::new(
                        center.x + dx * a0 + px * reach,
                        center.y + dy * a0 + py * reach,
                    ),
                ];
                let clipped = clip_polygon_to_rect(&strip, rect);
                if clipped.len() >= 3 {
                    let color = sample_gradient(stops, (t0 + t1) / 2.0);
                    self.polygon(&clipped, color);
                }
            }
            return;
        }
        let (rect_d, radius_d) = (self.rect_s(rect), self.s(radius));
        // Sample in logical space: convert device pixel back.
        let k = self.scale.get();
        self.gradient_phys(rect_d, radius_d, |px, py| {
            sample_gradient(stops, t_at(px / k, py / k))
        });
    }

    /// Multi-stop radial gradient inside a rounded rectangle,
    /// centered at `center` (logical pixels) reaching stop 1
    /// at `radius` logical pixels. CPU mode exact per-pixel;
    /// recording mode draws concentric clipped discs from the
    /// outside in (square corners), or the vertical gradient
    /// approximation for rounded corners (labeled, as
    /// [`Painter::linear_gradient`]).
    pub fn radial_gradient(
        &mut self,
        rect: Rect,
        corner_radius: f32,
        center: Point,
        radius: f32,
        stops: &[GradientStop],
    ) {
        if rect.is_empty() || stops.is_empty() || !(radius > 0.0) {
            return;
        }
        if matches!(self.target, Target::Scene(_)) {
            if corner_radius > 0.5 {
                let top = sample_gradient(
                    stops,
                    ((center.y - rect.top()).abs() / radius).clamp(0.0, 1.0),
                );
                let bottom = sample_gradient(
                    stops,
                    ((rect.bottom() - center.y).abs() / radius).clamp(0.0, 1.0),
                );
                self.rounded_rect_gradient(rect, corner_radius, top, bottom);
                return;
            }
            const RINGS: usize = 48;
            self.push_clip(rect);
            // Base: outermost stop everywhere, then discs inward.
            self.fill_rect(rect, sample_gradient(stops, 1.0));
            for i in (0..RINGS).rev() {
                let t = i as f32 / RINGS as f32;
                self.circle(
                    center,
                    radius * (i + 1) as f32 / RINGS as f32,
                    sample_gradient(stops, t),
                );
            }
            self.pop_clip();
            return;
        }
        let (rect_d, radius_d) = (self.rect_s(rect), self.s(corner_radius));
        let k = self.scale.get();
        self.gradient_phys(rect_d, radius_d, |px, py| {
            let (lx, ly) = (px / k, py / k);
            let d = ((lx - center.x).powi(2) + (ly - center.y).powi(2)).sqrt();
            sample_gradient(stops, (d / radius).clamp(0.0, 1.0))
        });
    }

    /// Per-pixel gradient fill of a rounded rect (device px),
    /// color from `color_at(device_x, device_y)`, coverage
    /// from the rounded-rect SDF — the shared engine behind
    /// the angled/radial gradients, mirroring
    /// `rounded_rect_gradient_phys`.
    fn gradient_phys<F: Fn(f32, f32) -> Color>(&mut self, rect: Rect, radius: f32, color_at: F) {
        if rect.is_empty() {
            return;
        }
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
            for x in cx0..cx1 {
                let cx = x as f32 + 0.5;
                let d = rounded_rect_sdf(cx, cy, rect, r);
                let mut coverage = (0.5 - d).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    continue;
                }
                if !self.rounded_clips.is_empty() {
                    coverage *= self.rounded_clip_coverage(cx, cy);
                    if coverage <= 0.0 {
                        continue;
                    }
                }
                let color = color_at(cx, cy);
                if color.a == 0 {
                    continue;
                }
                self.fb().set_pixel(x, y, color.scale_alpha(coverage));
            }
        }
    }

    /// Transparency checkerboard (image viewer / paint canvas
    /// backdrop): alternating `light`/`dark` squares of
    /// `cell` logical pixels, anchored to the rect's top-left
    /// so it does not swim when the rect moves by whole cells.
    /// Exact in both modes (decomposes to fill_rect cells).
    pub fn checkerboard(&mut self, rect: Rect, cell: f32, light: Color, dark: Color) {
        if rect.is_empty() || !(cell > 0.0) || !cell.is_finite() {
            return;
        }
        self.fill_rect(rect, light);
        let cols = (rect.width() / cell).ceil() as i32;
        let rows = (rect.height() / cell).ceil() as i32;
        // Cap cell count so a tiny cell on a huge rect cannot
        // explode into millions of quads; below the cap the
        // board is visually solid anyway.
        if cols.saturating_mul(rows) > 65_536 {
            return;
        }
        self.push_clip(rect);
        for row in 0..rows {
            for col in 0..cols {
                if (row + col) % 2 == 1 {
                    self.fill_rect(
                        Rect::new(
                            rect.left() + col as f32 * cell,
                            rect.top() + row as f32 * cell,
                            cell,
                            cell,
                        ),
                        dark,
                    );
                }
            }
        }
        self.pop_clip();
    }

    /// Two-tone focus ring: an `outer` border just outside
    /// `rect` and an `inner` border just inside it, so the
    /// ring stays visible on any background (WinUI focus
    /// visual). `width` is each ring's thickness.
    pub fn focus_ring(&mut self, rect: Rect, radius: f32, width: f32, inner: Color, outer: Color) {
        if rect.is_empty() || width <= 0.0 {
            return;
        }
        self.border(rect.inflate(width), radius + width, width, outer);
        self.border(rect, radius, width, inner);
    }
}

/// Ellipse signed distance approximation (implicit function
/// over gradient magnitude), accurate near the curve where
/// the 1px AA band reads it — same technique as the
/// per-corner radii SDF.
fn ellipse_sdf(px: f32, py: f32, center: Point, rx: f32, ry: f32) -> f32 {
    let (dx, dy) = (px - center.x, py - center.y);
    let f = (dx / rx).powi(2) + (dy / ry).powi(2) - 1.0;
    let grad = ((2.0 * dx / (rx * rx)).powi(2) + (2.0 * dy / (ry * ry)).powi(2)).sqrt();
    if grad > 0.0 {
        f / grad
    } else {
        -rx.min(ry)
    }
}

/// Adaptive cubic flattening: subdivide until both control
/// points lie within `tolerance` of the chord (or depth 12).
fn flatten_cubic(
    p0: Point,
    p1: Point,
    p2: Point,
    p3: Point,
    tolerance: f32,
    depth: u32,
    out: &mut Vec<Point>,
) {
    let flat = segment_distance(p1.x, p1.y, p0, p3).max(segment_distance(p2.x, p2.y, p0, p3));
    if flat <= tolerance || depth >= 12 {
        out.push(p3);
        return;
    }
    let mid = |a: Point, b: Point| Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    let (a, b, c) = (mid(p0, p1), mid(p1, p2), mid(p2, p3));
    let (d, e) = (mid(a, b), mid(b, c));
    let m = mid(d, e);
    flatten_cubic(p0, a, d, m, tolerance, depth + 1, out);
    flatten_cubic(m, e, c, p3, tolerance, depth + 1, out);
}

/// Sutherland-Hodgman clip of a polygon to an axis-aligned
/// rect (recording-mode gradient bands).
fn clip_polygon_to_rect(points: &[Point], rect: Rect) -> Vec<Point> {
    let mut poly: Vec<Point> = points.to_vec();
    // (keep predicate axis, bound, keep greater?)
    let edges: [(bool, f32, bool); 4] = [
        (true, rect.left(), true),
        (true, rect.right(), false),
        (false, rect.top(), true),
        (false, rect.bottom(), false),
    ];
    for (is_x, bound, keep_greater) in edges {
        if poly.is_empty() {
            break;
        }
        let coord = |p: Point| if is_x { p.x } else { p.y };
        let inside = |p: Point| {
            if keep_greater {
                coord(p) >= bound
            } else {
                coord(p) <= bound
            }
        };
        let mut next = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let cur = poly[i];
            let prev = poly[(i + poly.len() - 1) % poly.len()];
            if inside(cur) {
                if !inside(prev) {
                    next.push(edge_intersect(prev, cur, is_x, bound));
                }
                next.push(cur);
            } else if inside(prev) {
                next.push(edge_intersect(prev, cur, is_x, bound));
            }
        }
        poly = next;
    }
    poly
}

fn edge_intersect(a: Point, b: Point, is_x: bool, bound: f32) -> Point {
    let (ca, cb) = if is_x { (a.x, b.x) } else { (a.y, b.y) };
    let t = if (cb - ca).abs() > f32::EPSILON {
        ((bound - ca) / (cb - ca)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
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

    #[test]
    fn corner_radii_fill_cuts_elliptical_corners() {
        let mut fb = fb_with_bg(100, 60);
        {
            let mut p = Painter::new(&mut fb);
            // Wide, shallow ellipse corners (40x15), square BR.
            let radii = CornerRadii {
                corners: [(40.0, 15.0), (40.0, 15.0), (0.0, 0.0), (40.0, 15.0)],
            };
            p.rounded_rect_corners(Rect::new(0.0, 0.0, 100.0, 60.0), radii, Color::BLACK);
        }
        assert_eq!(fb.get_pixel(1, 1), Color::WHITE, "TL cutout");
        assert_eq!(fb.get_pixel(98, 1), Color::WHITE, "TR cutout");
        assert_eq!(fb.get_pixel(1, 58), Color::WHITE, "BL cutout");
        assert_eq!(fb.get_pixel(99, 59), Color::BLACK, "square BR fills");
        assert_eq!(fb.get_pixel(50, 30), Color::BLACK, "center");
        assert_eq!(fb.get_pixel(50, 1), Color::BLACK, "top edge center");
        assert_eq!(fb.get_pixel(2, 14), Color::BLACK, "inside ellipse flank");
    }

    #[test]
    fn border_corners_ring_is_hollow_and_rounded() {
        let mut fb = fb_with_bg(100, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.border_corners(
                Rect::new(0.0, 0.0, 100.0, 60.0),
                CornerRadii::uniform(20.0),
                6.0,
                Color::BLACK,
            );
        }
        assert_eq!(fb.get_pixel(1, 1), Color::WHITE, "outer corner cut");
        assert_eq!(fb.get_pixel(50, 2), Color::BLACK, "top ring");
        assert_eq!(fb.get_pixel(50, 30), Color::WHITE, "hollow interior");
        assert_eq!(fb.get_pixel(7, 7), Color::BLACK, "corner ring band");
        assert_eq!(fb.get_pixel(97, 30), Color::BLACK, "right ring");
    }

    #[test]
    fn rounded_clip_cuts_fill_glyph_and_image() {
        let mut fb = fb_with_bg(80, 80);
        {
            let mut p = Painter::new(&mut fb);
            p.push_rounded_clip(Rect::new(0.0, 0.0, 80.0, 80.0), CornerRadii::uniform(40.0));
            p.fill_rect(Rect::new(0.0, 0.0, 80.0, 80.0), Color::BLACK);
            // Glyph block in the corner cutout must not paint;
            // one at the center must.
            let bmp = AlphaBitmap {
                width: 4,
                height: 4,
                left: 0,
                top: 4,
                data: vec![255; 16],
            };
            p.glyph(&bmp, 0, 0, Color::rgb(255, 0, 0));
            p.glyph(&bmp, 38, 38, Color::rgb(255, 0, 0));
            // Image in the corner cutout likewise.
            let img = crate::image::Image::new(4, 4, vec![0xffff_0000; 16]);
            p.image_rect(&img, Rect::new(76.0, 0.0, 4.0, 4.0));
            p.pop_clip();
            // After pop, corner painting works again.
            p.fill_rect(Rect::new(0.0, 76.0, 4.0, 4.0), Color::BLACK);
        }
        assert_eq!(fb.get_pixel(1, 1), Color::WHITE, "fill+glyph corner cut");
        assert_eq!(fb.get_pixel(78, 1), Color::WHITE, "image corner cut");
        assert_eq!(fb.get_pixel(40, 40), Color::rgb(255, 0, 0), "glyph center");
        assert_eq!(fb.get_pixel(40, 10), Color::BLACK, "fill inside curve");
        assert_eq!(fb.get_pixel(1, 78), Color::BLACK, "pop restores painting");
    }

    #[test]
    fn rounded_clip_one_axis_and_nested() {
        let mut fb = fb_with_bg(100, 100);
        {
            let mut p = Painter::new(&mut fb);
            // Clip x only, box y 30..70: corner curve cuts
            // inside the box, content above it spills.
            p.push_rounded_clip_axes(
                Rect::new(0.0, 30.0, 100.0, 40.0),
                CornerRadii::uniform(20.0),
                true,
                false,
            );
            p.fill_rect(Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
            p.pop_clip();
        }
        assert_eq!(
            fb.get_pixel(1, 1),
            Color::BLACK,
            "visible axis spills above box"
        );
        assert_eq!(fb.get_pixel(50, 5), Color::BLACK, "above box paints");
        assert_eq!(fb.get_pixel(1, 32), Color::WHITE, "corner cut inside box");
        assert_eq!(fb.get_pixel(50, 32), Color::BLACK, "inside box paints");
        // The one-axis shape itself: coverage above the box
        // is full at the corner x, zero inside the cutout.
        let shape = RoundedClipShape {
            rect: Rect::new(0.0, 30.0, 100.0, 40.0),
            radii: CornerRadii::uniform(20.0),
            clip_x: true,
            clip_y: false,
        };
        assert_eq!(rounded_clip_shape_coverage(2.0, 5.0, &shape), 1.0);
        assert_eq!(rounded_clip_shape_coverage(2.0, 32.0, &shape), 0.0);
        assert_eq!(rounded_clip_shape_coverage(50.0, 32.0, &shape), 1.0);
        assert_eq!(rounded_clip_shape_coverage(102.0, 50.0, &shape), 0.0);
        // Nested rounded clips intersect: inner small circle
        // inside outer rounded box.
        let mut fb = fb_with_bg(100, 100);
        {
            let mut p = Painter::new(&mut fb);
            p.push_rounded_clip(
                Rect::new(0.0, 0.0, 100.0, 100.0),
                CornerRadii::uniform(24.0),
            );
            p.push_rounded_clip(
                Rect::new(25.0, 25.0, 50.0, 50.0),
                CornerRadii::uniform(25.0),
            );
            p.fill_rect(Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
            p.pop_clip();
            p.pop_clip();
        }
        assert_eq!(fb.get_pixel(50, 50), Color::BLACK);
        assert_eq!(fb.get_pixel(27, 27), Color::WHITE, "inner corner cut");
        assert_eq!(fb.get_pixel(10, 50), Color::WHITE, "outside inner box");
    }

    #[test]
    fn gradient_sampling() {
        let stops = [
            GradientStop::new(1.0, Color::WHITE),
            GradientStop::new(0.0, Color::BLACK),
            GradientStop::new(0.5, Color::rgb(255, 0, 0)),
        ];
        assert_eq!(sample_gradient(&stops, 0.0), Color::BLACK);
        assert_eq!(sample_gradient(&stops, 0.5), Color::rgb(255, 0, 0));
        assert_eq!(sample_gradient(&stops, 1.0), Color::WHITE);
        assert_eq!(sample_gradient(&stops, -1.0), Color::BLACK);
        assert_eq!(sample_gradient(&[], 0.5), Color::TRANSPARENT);
        let mid = sample_gradient(&stops, 0.25);
        assert!(mid.r > 100 && mid.g < 10, "black->red midpoint {mid:?}");
    }

    #[test]
    fn dash_intervals_and_phase() {
        let dash = DashPattern::new(6.0, 4.0);
        assert_eq!(
            dash.intervals(25.0),
            vec![(0.0, 6.0), (10.0, 16.0), (20.0, 25.0)]
        );
        assert!(dash.is_on(3.0) && !dash.is_on(8.0) && dash.is_on(13.0));
        let phased = dash.with_phase(8.0);
        // Starts 8 into the pattern: 2 off, then on at 2..8.
        assert_eq!(
            phased.intervals(12.0),
            vec![(2.0, 8.0), (12.0, 12.0)]
                .into_iter()
                .filter(|(a, b)| b > a)
                .collect::<Vec<_>>()
        );
        assert_eq!(DashPattern::SOLID.intervals(10.0), vec![(0.0, 10.0)]);
        assert!(DashPattern::new(0.0, 0.0).is_on(123.0));
        assert!(dash.intervals(0.0).is_empty());
    }

    #[test]
    fn dashed_line_has_gaps() {
        let mut fb = fb_with_bg(60, 20);
        {
            let mut p = Painter::new(&mut fb);
            p.dashed_line(
                Point::new(2.0, 10.0),
                Point::new(58.0, 10.0),
                3.0,
                Color::BLACK,
                DashPattern::new(8.0, 8.0),
            );
        }
        assert_eq!(fb.get_pixel(5, 10), Color::BLACK, "first dash");
        assert_eq!(fb.get_pixel(14, 10), Color::WHITE, "gap");
        assert_eq!(fb.get_pixel(21, 10), Color::BLACK, "second dash");
    }

    #[test]
    fn dashed_border_marquee() {
        let mut fb = fb_with_bg(80, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.dashed_border(
                Rect::new(10.0, 10.0, 60.0, 40.0),
                6.0,
                2.0,
                Color::BLACK,
                DashPattern::new(8.0, 8.0),
            );
        }
        assert_eq!(fb.get_pixel(40, 30), Color::WHITE, "interior hollow");
        // Some top-edge pixels painted, some gap: not solid.
        let painted = (15..65)
            .filter(|&x| fb.get_pixel(x, 10) == Color::BLACK)
            .count();
        assert!(
            painted > 5 && painted < 45,
            "dashed top edge painted={painted}"
        );
    }

    #[test]
    fn ellipse_and_border() {
        let mut fb = fb_with_bg(80, 50);
        {
            let mut p = Painter::new(&mut fb);
            p.ellipse(Point::new(40.0, 25.0), 30.0, 12.0, Color::BLACK);
        }
        assert_eq!(fb.get_pixel(40, 25), Color::BLACK);
        assert_eq!(fb.get_pixel(68, 25), Color::BLACK, "wide axis reaches");
        assert_eq!(fb.get_pixel(40, 8), Color::WHITE, "short axis does not");
        assert_eq!(fb.get_pixel(66, 14), Color::WHITE, "corner outside curve");

        let mut fb = fb_with_bg(80, 50);
        {
            let mut p = Painter::new(&mut fb);
            p.ellipse_border(Point::new(40.0, 25.0), 30.0, 12.0, 2.0, Color::BLACK);
        }
        assert_eq!(fb.get_pixel(40, 25), Color::WHITE, "hollow");
        assert!(
            fb.get_pixel(40, 13).r < 20,
            "top of ring {:?}",
            fb.get_pixel(40, 13)
        );
    }

    #[test]
    fn arc_pie_and_ring_segment() {
        // Quarter arc top -> right (start -pi/2, sweep +pi/2).
        let mut fb = fb_with_bg(60, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.arc(
                Point::new(30.0, 30.0),
                20.0,
                -std::f32::consts::FRAC_PI_2,
                std::f32::consts::FRAC_PI_2,
                4.0,
                Color::BLACK,
            );
        }
        assert_eq!(fb.get_pixel(30, 10), Color::BLACK, "arc top");
        assert_eq!(fb.get_pixel(50, 30), Color::BLACK, "arc right");
        assert_eq!(fb.get_pixel(30, 50), Color::WHITE, "no bottom arc");
        assert_eq!(fb.get_pixel(30, 30), Color::WHITE, "hollow center");

        // Half pie to the right.
        let mut fb = fb_with_bg(60, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.pie(
                Point::new(30.0, 30.0),
                20.0,
                -std::f32::consts::FRAC_PI_2,
                std::f32::consts::PI,
                Color::BLACK,
            );
        }
        assert_eq!(fb.get_pixel(42, 30), Color::BLACK, "right half filled");
        assert_eq!(fb.get_pixel(18, 30), Color::WHITE, "left half empty");

        // Ring segment: top quarter, hollow middle.
        let mut fb = fb_with_bg(60, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.ring_segment(
                Point::new(30.0, 30.0),
                22.0,
                14.0,
                -std::f32::consts::FRAC_PI_2,
                std::f32::consts::FRAC_PI_2,
                Color::BLACK,
            );
        }
        assert_eq!(fb.get_pixel(43, 17), Color::BLACK, "on the ring band");
        assert_eq!(fb.get_pixel(30, 30), Color::WHITE, "donut hole");
        assert_eq!(fb.get_pixel(17, 43), Color::WHITE, "outside sweep");
    }

    #[test]
    fn polyline_and_bezier() {
        let mut fb = fb_with_bg(60, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.polyline(
                &[
                    Point::new(5.0, 50.0),
                    Point::new(30.0, 10.0),
                    Point::new(55.0, 50.0),
                ],
                3.0,
                Color::BLACK,
                false,
            );
        }
        assert_eq!(fb.get_pixel(30, 10), Color::BLACK, "apex join");
        assert_eq!(fb.get_pixel(30, 50), Color::WHITE, "open polyline");

        let mut fb = fb_with_bg(80, 60);
        {
            let mut p = Painter::new(&mut fb);
            // Symmetric arch peaking near y=15 at x=40.
            p.cubic_bezier(
                Point::new(5.0, 50.0),
                Point::new(5.0, 5.0),
                Point::new(75.0, 5.0),
                Point::new(75.0, 50.0),
                3.0,
                Color::BLACK,
            );
            p.quadratic_bezier(
                Point::new(5.0, 55.0),
                Point::new(40.0, 35.0),
                Point::new(75.0, 55.0),
                2.0,
                Color::rgb(255, 0, 0),
            );
        }
        let arch = (10..30).any(|y| fb.get_pixel(40, y) == Color::BLACK);
        assert!(arch, "bezier arch crosses center column");
        assert_eq!(fb.get_pixel(40, 50), Color::WHITE, "under the arch");
    }

    #[test]
    fn linear_and_radial_gradients() {
        let stops = [
            GradientStop::new(0.0, Color::BLACK),
            GradientStop::new(1.0, Color::WHITE),
        ];
        // Horizontal: dark left, light right, uniform vertically.
        let mut fb = fb_with_bg(60, 40);
        {
            let mut p = Painter::new(&mut fb);
            p.linear_gradient(Rect::new(0.0, 0.0, 60.0, 40.0), 0.0, 0.0, &stops);
        }
        assert!(
            fb.get_pixel(2, 20).r < 30,
            "left dark {:?}",
            fb.get_pixel(2, 20)
        );
        assert!(fb.get_pixel(57, 20).r > 225, "right light");
        assert_eq!(
            fb.get_pixel(30, 5),
            fb.get_pixel(30, 35),
            "vertical uniform"
        );

        // Diagonal rounded: corners cut, center mid-gray.
        let mut fb = fb_with_bg(60, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.linear_gradient(
                Rect::new(5.0, 5.0, 50.0, 50.0),
                12.0,
                std::f32::consts::FRAC_PI_4,
                &stops,
            );
        }
        assert_eq!(fb.get_pixel(5, 5), Color::WHITE, "rounded corner cut");
        let center = fb.get_pixel(30, 30);
        assert!(center.r > 100 && center.r < 155, "center mid {center:?}");

        // Radial: center dark, edge light.
        let mut fb = fb_with_bg(60, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.radial_gradient(
                Rect::new(0.0, 0.0, 60.0, 60.0),
                0.0,
                Point::new(30.0, 30.0),
                30.0,
                &stops,
            );
        }
        assert!(fb.get_pixel(30, 30).r < 30, "center dark");
        assert!(fb.get_pixel(57, 30).r > 200, "edge light");
    }

    #[test]
    fn checkerboard_and_focus_ring() {
        let mut fb = fb_with_bg(40, 40);
        {
            let mut p = Painter::new(&mut fb);
            p.checkerboard(
                Rect::new(0.0, 0.0, 40.0, 40.0),
                10.0,
                Color::WHITE,
                Color::rgb(180, 180, 180),
            );
        }
        assert_eq!(fb.get_pixel(5, 5), Color::WHITE);
        assert_eq!(fb.get_pixel(15, 5), Color::rgb(180, 180, 180));
        assert_eq!(fb.get_pixel(15, 15), Color::WHITE);
        assert_eq!(fb.get_pixel(25, 15), Color::rgb(180, 180, 180));

        let mut fb = fb_with_bg(60, 60);
        {
            let mut p = Painter::new(&mut fb);
            p.focus_ring(
                Rect::new(15.0, 15.0, 30.0, 30.0),
                4.0,
                2.0,
                Color::WHITE,
                Color::BLACK,
            );
        }
        assert_eq!(fb.get_pixel(30, 13), Color::BLACK, "outer ring above rect");
        assert_eq!(fb.get_pixel(30, 15), Color::WHITE, "inner ring inside edge");
        assert_eq!(fb.get_pixel(30, 30), Color::WHITE, "interior untouched");
    }

    #[test]
    fn new_primitives_record_to_scene() {
        // Recording mode must not panic and must emit quads for
        // every new primitive (CPU/GPU parity contract).
        let mut scene = Scene::new(120, 90);
        {
            let mut p = Painter::recording(&mut scene);
            p.dashed_line(
                Point::new(0.0, 0.0),
                Point::new(100.0, 0.0),
                2.0,
                Color::BLACK,
                DashPattern::DASHED,
            );
            p.dashed_border(
                Rect::new(5.0, 5.0, 80.0, 50.0),
                8.0,
                2.0,
                Color::BLACK,
                DashPattern::DOTTED,
            );
            p.ellipse(Point::new(60.0, 45.0), 30.0, 15.0, Color::BLACK);
            p.ellipse_border(Point::new(60.0, 45.0), 35.0, 20.0, 2.0, Color::BLACK);
            p.arc(Point::new(30.0, 30.0), 18.0, 0.0, 2.0, 3.0, Color::BLACK);
            p.pie(Point::new(90.0, 30.0), 15.0, 0.0, 1.5, Color::BLACK);
            p.ring_segment(Point::new(90.0, 65.0), 18.0, 10.0, 0.0, 3.0, Color::BLACK);
            p.polyline(
                &[
                    Point::new(0.0, 80.0),
                    Point::new(40.0, 60.0),
                    Point::new(80.0, 80.0),
                ],
                2.0,
                Color::BLACK,
                true,
            );
            p.cubic_bezier(
                Point::new(0.0, 90.0),
                Point::new(30.0, 40.0),
                Point::new(90.0, 40.0),
                Point::new(120.0, 90.0),
                2.0,
                Color::BLACK,
            );
            let stops = [
                GradientStop::new(0.0, Color::BLACK),
                GradientStop::new(1.0, Color::WHITE),
            ];
            p.linear_gradient(Rect::new(0.0, 0.0, 60.0, 30.0), 0.0, 0.6, &stops);
            p.linear_gradient(Rect::new(60.0, 0.0, 60.0, 30.0), 8.0, 0.0, &stops);
            p.radial_gradient(
                Rect::new(0.0, 45.0, 60.0, 45.0),
                0.0,
                Point::new(30.0, 67.0),
                30.0,
                &stops,
            );
            p.checkerboard(
                Rect::new(60.0, 45.0, 60.0, 45.0),
                8.0,
                Color::WHITE,
                Color::BLACK,
            );
            p.focus_ring(
                Rect::new(20.0, 20.0, 40.0, 30.0),
                6.0,
                2.0,
                Color::WHITE,
                Color::BLACK,
            );
        }
        scene.finish();
        assert!(scene.stats().quads > 100, "quads {}", scene.stats().quads);
        // CPU replay of the recorded scene paints something.
        let mut fb = Framebuffer::new(120, 90);
        fb.fill(Color::WHITE);
        scene.render_cpu(&mut fb);
        let painted = fb
            .pixels()
            .iter()
            .filter(|&&px| px != Color::WHITE.to_argb_u32())
            .count();
        assert!(painted > 500, "replayed painted pixels {painted}");
    }

    #[test]
    fn degenerate_primitives_do_not_panic() {
        let mut fb = fb_with_bg(30, 30);
        {
            let mut p = Painter::new(&mut fb);
            p.ellipse(Point::new(15.0, 15.0), 0.0, -3.0, Color::BLACK);
            p.arc(
                Point::new(15.0, 15.0),
                f32::NAN,
                0.0,
                1.0,
                2.0,
                Color::BLACK,
            );
            p.pie(
                Point::new(15.0, 15.0),
                10.0,
                0.0,
                f32::INFINITY,
                Color::BLACK,
            );
            p.ring_segment(Point::new(15.0, 15.0), 10.0, 99.0, 0.0, 1.0, Color::BLACK);
            p.polyline(&[], 2.0, Color::BLACK, true);
            p.cubic_bezier(
                Point::new(5.0, 5.0),
                Point::new(5.0, 5.0),
                Point::new(5.0, 5.0),
                Point::new(5.0, 5.0),
                2.0,
                Color::BLACK,
            );
            p.linear_gradient(Rect::new(0.0, 0.0, 10.0, 10.0), 0.0, f32::NAN, &[]);
            p.checkerboard(
                Rect::new(0.0, 0.0, 30.0, 30.0),
                0.001,
                Color::WHITE,
                Color::BLACK,
            );
            p.dashed_border(Rect::ZERO, 4.0, 2.0, Color::BLACK, DashPattern::DASHED);
        }
    }
}

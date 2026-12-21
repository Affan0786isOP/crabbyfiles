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
    /// Saved `(clip, rounded_clips.len())` per push, capped at
    /// MAX_CLIP_DEPTH entries; deeper pushes only bump
    /// `clip_overflow` (clip stays empty) so storage is bounded
    /// while push/pop stay balanced.
    clip_stack: Vec<(Rect, usize)>,
    clip_overflow: usize,
    clip_overflow_saved: Option<(Rect, usize)>,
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
            clip_overflow: 0,
            clip_overflow_saved: None,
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
            clip_overflow: 0,
            clip_overflow_saved: None,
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

    /// CPU target with no pixel storage (over-cap geometry):
    /// rasterizing into it is a no-op, and scanning its claimed
    /// clip would be an unbounded loop/allocation.
    fn cpu_empty(&self) -> bool {
        matches!(&self.target, Target::Cpu(fb) if fb.is_empty())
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

    /// Current clip nesting depth (diagnostics / leak checks).
    pub fn clip_depth(&self) -> usize {
        self.clip_stack.len() + self.clip_overflow
    }

    /// Restrict subsequent drawing to `rect` intersected with the current
    /// clip. Pair with [`Painter::pop_clip`].
    pub fn push_clip(&mut self, rect: Rect) {
        // Bounded storage: a draw routine that pushes without
        // popping (or hostile layout recursion) must not grow
        // the stack without limit. Past the cap only a counter
        // grows and the clip collapses to empty (visible-but-
        // safe); pops unwind the counter first, then the stack.
        const MAX_CLIP_DEPTH: usize = 64;
        if self.clip_overflow > 0 || self.clip_stack.len() >= MAX_CLIP_DEPTH {
            if self.clip_overflow == 0 {
                self.clip_overflow_saved = Some((self.clip, self.rounded_clips.len()));
            }
            self.clip_overflow += 1;
            self.clip = Rect::ZERO;
            return;
        }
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
        if !radii.is_zero() && self.clip_overflow == 0 {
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
        if self.clip_overflow > 0 {
            self.clip_overflow -= 1;
            if self.clip_overflow == 0 {
                if let Some((prev, rounded_len)) = self.clip_overflow_saved.take() {
                    self.clip = prev;
                    self.rounded_clips.truncate(rounded_len);
                }
            }
            return;
        }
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
        if self.cpu_empty()
            || color.a == 0
            || !(bounds.x().is_finite()
                && bounds.y().is_finite()
                && bounds.width().is_finite()
                && bounds.height().is_finite())
        {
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
        if rect.is_empty() || self.cpu_empty() {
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
        // Past the cap refuse the whole polygon: drawing the
        // truncated point list would paint a different shape
        // than the caller asked for.
        if points.len() > 4096 {
            return;
        }
        if self.scale.is_one() {
            self.polygon_phys(points, color);
        } else {
            let scaled: Vec<Point> = points.iter().map(|p| self.point_s(*p)).collect();
            self.polygon_phys(&scaled, color);
        }
    }

    fn polygon_phys(&mut self, points: &[Point], color: Color) {
        // Bounded + finite: the CPU scan is O(bbox * points), so
        // an unbounded/hostile point list is a frame-time DoS.
        const MAX_POLYGON_POINTS: usize = 4096;
        if points.len() > MAX_POLYGON_POINTS {
            return;
        }
        if points.iter().any(|p| !(p.x.is_finite() && p.y.is_finite())) {
            return;
        }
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
        if rect.is_empty() || rect.height() <= 0.0 || self.cpu_empty() {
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
        if rect.is_empty()
            || self.cpu_empty()
            || !(rect.x().is_finite()
                && rect.y().is_finite()
                && rect.width().is_finite()
                && rect.height().is_finite())
        {
            return;
        }
        // Blur is a sample spread, not a size: clamp hostile
        // values so the snapshot margin cannot overflow/allocate.
        let blur = if blur.is_finite() {
            blur.clamp(0.0, 64.0)
        } else {
            0.0
        };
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
        if rect.is_empty()
            || self.cpu_empty()
            || !(blur > 0.0)
            || color.a == 0
            || !(offset.x.is_finite() && offset.y.is_finite())
        {
            return;
        }
        let blur = blur.min(512.0);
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
        // Validate before the scene branch too: the atlas copy
        // indexes bmp.data by claimed geometry.
        if bmp.width == 0
            || bmp.height == 0
            || color.a == 0
            || (bmp.data.len() as u64) < u64::from(bmp.width) * u64::from(bmp.height)
        {
            return;
        }
        if let Target::Scene(scene) = &mut self.target {
            scene.glyph(bmp, x, y, color);
            return;
        }
        if self.cpu_empty() {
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
        let x1 = x
            .saturating_add(bmp.width.min(i32::MAX as u32) as i32)
            .min(fw)
            .min(cx1);
        if x1 <= x0 {
            return;
        }
        let pixels = fb.pixels_mut();
        for row in 0..bmp.height {
            let fy = y.saturating_add(row.min(i32::MAX as u32) as i32);
            if fy < 0 || fy >= fh || fy < cy0 || fy >= cy1 {
                continue;
            }
            let src_row = (u64::from(row) * u64::from(bmp.width)) as usize;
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
        if img.is_empty()
            || !img.is_consistent()
            || !(rect.width() > 0.0 && rect.height() > 0.0)
            || !(rect.x().is_finite()
                && rect.y().is_finite()
                && rect.width().is_finite()
                && rect.height().is_finite())
        {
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
        if self.fb().is_empty() {
            return;
        }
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
        // Device size in i64: a rect spanning past both i32
        // edges saturates x0/x1, and their difference must not
        // overflow i32.
        let dw = (i64::from(x1) - i64::from(x0)).max(1) as f32;
        let dh = (i64::from(y1) - i64::from(y0)).max(1) as f32;
        for fy in y0.max(cy0).max(0)..y1.min(cy1).min(fh) {
            let v = (i64::from(fy) - i64::from(y0)) as f32;
            let sy = ((v + 0.5) / dh) * img.height as f32 - 0.5;
            let sy0 = sy.floor().max(0.0) as u32;
            let sy1 = (sy0 + 1).min(img.height - 1);
            let fy_frac = (sy - sy0 as f32).clamp(0.0, 1.0);
            let row0 = (sy0 * img.width) as usize;
            let row1 = (sy1 * img.width) as usize;
            for fx in x0.max(cx0).max(0)..x1.min(cx1).min(fw) {
                let u = (i64::from(fx) - i64::from(x0)) as f32;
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
        // Validate before the scene branch too: the atlas copy
        // loops over claimed image geometry.
        if img.is_empty()
            || !img.is_consistent()
            || !(max_w.is_finite() && max_h.is_finite() && x.is_finite() && y.is_finite())
            || max_w <= 0.0
            || max_h <= 0.0
        {
            return 0.0;
        }
        if let Target::Scene(scene) = &mut self.target {
            return scene.image_scaled(img, x, y, max_w, max_h);
        }
        if self.fb().is_empty() {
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
            let fy = oy.saturating_add(dy);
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
                let fx = ox.saturating_add(dx);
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
    fn hostile_geometry_never_panics_or_hangs() {
        let mut fb = Framebuffer::new(32, 32);
        fb.fill(Color::BLACK);
        let mut p = Painter::new(&mut fb);
        let nan = Rect::new(f32::NAN, 0.0, 10.0, 10.0);
        let inf = Rect::new(0.0, 0.0, f32::INFINITY, f32::INFINITY);
        for r in [nan, inf, Rect::new(-1e9, -1e9, 2e9, 2e9)] {
            p.fill_rect(r, Color::WHITE);
            p.rounded_rect(r, f32::NAN, Color::WHITE);
            p.border(r, 4.0, f32::INFINITY, Color::WHITE);
            p.rounded_rect_gradient(r, 4.0, Color::WHITE, Color::BLACK);
            p.glass_panel(r, 4.0, Color::WHITE, f32::INFINITY);
            p.shadow(
                r,
                4.0,
                Point::new(f32::NAN, 0.0),
                f32::INFINITY,
                Color::BLACK,
            );
        }
        p.line(
            Point::new(f32::NAN, 0.0),
            Point::new(10.0, 10.0),
            2.0,
            Color::WHITE,
        );
        p.circle(Point::new(16.0, 16.0), f32::INFINITY, Color::WHITE);
        p.circle_border(Point::new(16.0, 16.0), 8.0, f32::NAN, Color::WHITE);
        // Polygon: NaN points rejected, huge lists capped.
        p.polygon(
            &[
                Point::new(0.0, 0.0),
                Point::new(f32::NAN, 5.0),
                Point::new(5.0, 5.0),
            ],
            Color::WHITE,
        );
        let many: Vec<Point> = (0..100_000)
            .map(|i| Point::new((i % 32) as f32, (i / 32 % 32) as f32))
            .collect();
        p.polygon(&many, Color::WHITE);
        // Clip stack: balanced past the cap, depth reported.
        for _ in 0..200 {
            p.push_clip(Rect::new(0.0, 0.0, 32.0, 32.0));
        }
        assert_eq!(p.clip_depth(), 200);
        for _ in 0..200 {
            p.pop_clip();
        }
        assert_eq!(p.clip_depth(), 0);
        p.pop_clip(); // extra pop is a no-op
                      // Short glyph/image storage is rejected, not indexed.
        let bmp = AlphaBitmap {
            width: 8,
            height: 8,
            left: 0,
            top: 0,
            data: vec![255; 4],
        };
        p.glyph(&bmp, 0, 0, Color::WHITE);
        let bad = Image {
            width: 8,
            height: 8,
            pixels: vec![0xffff_ffff; 2],
        };
        assert_eq!(p.image_scaled(&bad, 0.0, 0.0, 16.0, 16.0), 0.0);
        p.image_rect(&bad, Rect::new(0.0, 0.0, 16.0, 16.0));
        assert_eq!(
            p.image_scaled(&bad, f32::NAN, 0.0, f32::INFINITY, 16.0),
            0.0
        );
        // Recording mode: hostile geometry must not reach the
        // scene as NaN/inf quads (GPU validation would reject
        // the whole frame), and short glyph/image storage must
        // not be atlas-copied.
        let mut scene = crate::scene::Scene::new(32, 32);
        {
            let mut rp = Painter::recording(&mut scene);
            rp.fill_rect(nan, Color::WHITE);
            rp.fill_rect(inf, Color::WHITE);
            rp.rounded_rect(nan, f32::NAN, Color::WHITE);
            rp.border(inf, 4.0, f32::INFINITY, Color::WHITE);
            rp.line(
                Point::new(f32::NAN, 0.0),
                Point::new(10.0, 10.0),
                2.0,
                Color::WHITE,
            );
            rp.circle(Point::new(16.0, 16.0), f32::INFINITY, Color::WHITE);
            rp.shadow(
                Rect::new(0.0, 0.0, 10.0, 10.0),
                4.0,
                Point::new(f32::NAN, 0.0),
                f32::INFINITY,
                Color::BLACK,
            );
            rp.glyph(&bmp, 0, 0, Color::WHITE);
            assert_eq!(rp.image_scaled(&bad, 0.0, 0.0, 16.0, 16.0), 0.0);
            // One valid shape still records.
            rp.fill_rect(Rect::new(0.0, 0.0, 4.0, 4.0), Color::WHITE);
        }
        assert_eq!(scene.quads().len(), 1, "only the valid quad records");
        // Normal painting still works afterwards.
        p.fill_rect(Rect::new(0.0, 0.0, 4.0, 4.0), Color::rgb(255, 0, 0));
        drop(p);
        assert_eq!(fb.get_pixel(1, 1), Color::rgb(255, 0, 0));
    }

    #[test]
    fn proof77_painter_extreme_coordinates_and_polygon_cap() {
        let mut fb = fb_with_bg(16, 16);
        let img = Image::new(2, 2, vec![0xffff_0000; 4]);
        {
            let mut p = Painter::new(&mut fb);
            // Glyph origin at the i32 edge: origin + width must
            // not overflow.
            let bmp = AlphaBitmap {
                width: 2,
                height: 1,
                left: 0,
                top: 0,
                data: vec![255, 255],
            };
            p.glyph(&bmp, i32::MAX, 0, Color::BLACK);
            p.glyph(&bmp, 0, i32::MAX, Color::BLACK);
            // Image rect spanning past both i32 edges: the
            // device-size subtraction must not overflow.
            p.image_rect(&img, Rect::new(-1e30, 0.0, 2e30, 10.0));
            // Scaled image at a saturating origin: origin + dy
            // must not overflow.
            assert_eq!(p.image_scaled(&img, 1e30, 1e30, 2.0, 2.0), 2.0);
            // A polygon past the point cap refuses whole instead
            // of silently drawing the truncated shape (a
            // different shape than the caller asked for).
            let mut points = vec![
                Point::new(0.0, 0.0),
                Point::new(16.0, 0.0),
                Point::new(16.0, 16.0),
                Point::new(0.0, 16.0),
            ];
            points.resize(5000, Point::new(0.0, 0.0));
            p.polygon(&points, Color::BLACK);
        }
        // (8,14) is inside the polygon square but below the
        // image_rect band above, so only the polygon could
        // have painted it.
        assert_eq!(
            fb.get_pixel(8, 14),
            Color::WHITE,
            "over-cap polygon must not draw truncated"
        );
    }
}

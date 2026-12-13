//! Anti-aliased 2D painter over a [`Framebuffer`].
//!
//! Shapes are rasterized with signed-distance fields: for each pixel in the
//! shape's bounding box we compute the signed distance to the edge and turn
//! it into coverage (`clamp(0.5 - distance)`), which gives clean 1px
//! anti-aliased edges at any position, including fractional coordinates.

use foundation::{Color, Point, Rect};

use crate::framebuffer::Framebuffer;

/// Draws shapes into a framebuffer, honoring a clip rectangle.
pub struct Painter<'a> {
    fb: &'a mut Framebuffer,
    clip: Rect,
    clip_stack: Vec<Rect>,
}

impl<'a> Painter<'a> {
    pub fn new(fb: &'a mut Framebuffer) -> Self {
        let clip = Rect::new(0.0, 0.0, fb.width() as f32, fb.height() as f32);
        Self {
            fb,
            clip,
            clip_stack: Vec::new(),
        }
    }

    pub fn framebuffer(&mut self) -> &mut Framebuffer {
        self.fb
    }

    pub fn clip(&self) -> Rect {
        self.clip
    }

    /// Restrict subsequent drawing to `rect` intersected with the current
    /// clip. Pair with [`Painter::pop_clip`].
    pub fn push_clip(&mut self, rect: Rect) {
        self.clip_stack.push(self.clip);
        self.clip = self.clip.intersect(rect).unwrap_or(Rect::ZERO);
    }

    pub fn pop_clip(&mut self) {
        if let Some(prev) = self.clip_stack.pop() {
            self.clip = prev;
        }
    }

    /// Set the clip directly (intersected with the framebuffer bounds).
    pub fn set_clip(&mut self, rect: Rect) {
        let bounds = Rect::new(0.0, 0.0, self.fb.width() as f32, self.fb.height() as f32);
        self.clip = bounds.intersect(rect).unwrap_or(Rect::ZERO);
    }

    pub fn clear(&mut self, color: Color) {
        // Respect clip: fill only the clipped region.
        self.fill_rect(self.clip, color);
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
        self.fb.set_pixel(x, y, color.scale_alpha(coverage));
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
                    self.fb.fill_span(y, s, x, color);
                }
                if coverage > 0.0 {
                    self.fb.set_pixel(x, y, color.scale_alpha(coverage));
                }
            }
            if let Some(s) = span_start {
                self.fb.fill_span(y, s, cx1, color);
            }
        }
    }

    /// Filled rectangle with anti-aliased edges.
    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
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
                    self.fb.fill_span(y, x0, x1, color);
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
        if rect.is_empty() {
            return;
        }
        let r = clamp_radius(rect, radius);
        if r <= 0.0 {
            self.fill_rect(rect, color);
            return;
        }
        self.rasterize(rect, color, |px, py| rounded_rect_sdf(px, py, rect, r));
    }

    /// Stroked rounded-rectangle border, drawn inside `rect`.
    pub fn border(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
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
        if rect.is_empty() || rect.height() <= 0.0 {
            return;
        }
        // Per-row bands clipped to the rounded rect's exact
        // horizontal extent at that row, so corners stay clean.
        let r = clamp_radius(rect, radius);
        let y0 = rect.top().floor() as i32;
        let y1 = rect.bottom().ceil() as i32;
        for y in y0..y1 {
            let cy = y as f32 + 0.5;
            if cy < rect.top() || cy >= rect.bottom() {
                continue;
            }
            let dy = (rect.top() + r - cy).max(cy - (rect.bottom() - r)).max(0.0);
            let inset = if dy > 0.0 {
                r - (r * r - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            };
            let t = ((cy - rect.top()) / rect.height()).clamp(0.0, 1.0);
            let c = top.lerp(bottom, t);
            self.fill_rect(
                Rect::new(
                    rect.left() + inset,
                    y as f32,
                    rect.width() - inset * 2.0,
                    1.0,
                ),
                c,
            );
        }
    }

    /// Soft drop shadow for a rounded rectangle: alpha falls off smoothly
    /// with distance from the shape (a blur approximation — no convolution
    /// passes, so it is cheap and resolution independent).
    ///
    /// Draw the shadow before the shape itself. `offset` shifts the shadow,
    /// `blur` is the falloff radius in pixels.
    pub fn shadow(&mut self, rect: Rect, radius: f32, offset: Point, blur: f32, color: Color) {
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
}

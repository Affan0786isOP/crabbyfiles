//! Brush dynamics and gradient fills for Crabby Paint.
//!
//! The base [`Canvas::stamp`]/`stroke` are fixed-radius. This module
//! adds the dynamics a drawing app is expected to have, as pure
//! functions over a canvas so they are unit-testable without a window:
//!
//! - **Pressure** (stylus, 0..=1; mouse reports 1.0) can drive radius
//!   and/or opacity.
//! - **Velocity thinning**: fast strokes taper, like ink/marker tools.
//! - **Spacing**: stamps are interpolated along the path at a fraction
//!   of the radius, so fast pointer motion leaves no gaps and slow
//!   motion does not pile up alpha.
//! - **Taper**: optional fade-in/out over the first/last fraction of
//!   the stroke's arc length.
//! - **Stabilizer**: exponential smoothing of incoming points
//!   (pull-string lite) for shaky hands / trackpads.
//! - **Gradient fill**: linear (any angle) and radial, multi-stop,
//!   optionally clipped to a [`Selection`].
//!
//! Honest limits: no tilt/rotation dynamics, no textured tips, and
//! pressure is only as real as the platform layer reports it.

use crate::canvas::{blend_over, lerp_color, Canvas};
use crate::document::Selection;

/// One sampled pointer point along a stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokePoint {
    pub x: f32,
    pub y: f32,
    /// Stylus pressure 0..=1 (1.0 for mouse/touch without pressure).
    pub pressure: f32,
    /// Milliseconds since the previous point (for velocity). 0 = unknown.
    pub dt_ms: f32,
}

impl StrokePoint {
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            pressure: 1.0,
            dt_ms: 0.0,
        }
    }
    pub fn with_pressure(x: f32, y: f32, pressure: f32, dt_ms: f32) -> Self {
        Self {
            x,
            y,
            pressure: pressure.clamp(0.0, 1.0),
            dt_ms: dt_ms.max(0.0),
        }
    }
}

/// Dynamic brush parameters. Defaults = the plain fixed brush.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushDynamics {
    pub radius: f32,
    pub hardness: f32,
    /// Overall opacity multiplier 0..=1.
    pub opacity: f32,
    /// Stamp spacing as a fraction of radius (0.05..=1.0).
    pub spacing: f32,
    /// 0 = pressure ignored for size, 1 = radius scales fully with it.
    pub pressure_size: f32,
    /// 0 = pressure ignored for opacity, 1 = alpha scales fully with it.
    pub pressure_opacity: f32,
    /// 0..=1: how much fast movement thins the stroke.
    pub velocity_thinning: f32,
    /// Fraction of arc length over which the stroke tapers in (0..=0.5).
    pub taper_in: f32,
    /// Fraction of arc length over which the stroke tapers out (0..=0.5).
    pub taper_out: f32,
    /// Minimum radius factor, so pressure 0 still leaves a hairline
    /// instead of vanishing (mainstream brushes keep a floor).
    pub min_factor: f32,
}

impl Default for BrushDynamics {
    fn default() -> Self {
        Self {
            radius: 6.0,
            hardness: 0.85,
            opacity: 1.0,
            spacing: 0.25,
            pressure_size: 0.0,
            pressure_opacity: 0.0,
            velocity_thinning: 0.0,
            taper_in: 0.0,
            taper_out: 0.0,
            min_factor: 0.08,
        }
    }
}

impl BrushDynamics {
    pub fn clamped(self) -> Self {
        Self {
            radius: self.radius.clamp(0.5, 256.0),
            hardness: self.hardness.clamp(0.0, 1.0),
            opacity: self.opacity.clamp(0.0, 1.0),
            spacing: self.spacing.clamp(0.05, 1.0),
            pressure_size: self.pressure_size.clamp(0.0, 1.0),
            pressure_opacity: self.pressure_opacity.clamp(0.0, 1.0),
            velocity_thinning: self.velocity_thinning.clamp(0.0, 1.0),
            taper_in: self.taper_in.clamp(0.0, 0.5),
            taper_out: self.taper_out.clamp(0.0, 0.5),
            min_factor: self.min_factor.clamp(0.0, 1.0),
        }
    }

    /// Radius/alpha factors for one stamp.
    /// `speed_px_per_ms` is the local pointer speed, `arc_frac` the
    /// 0..=1 position along the whole stroke (for taper).
    pub fn factors(&self, pressure: f32, speed_px_per_ms: f32, arc_frac: f32) -> (f32, f32) {
        let d = self.clamped();
        let p = pressure.clamp(0.0, 1.0);
        let size_p = 1.0 - d.pressure_size + d.pressure_size * p;
        let alpha_p = 1.0 - d.pressure_opacity + d.pressure_opacity * p;
        // Velocity: 0 px/ms = full, >= 4 px/ms = maximally thinned.
        let v = (speed_px_per_ms.max(0.0) / 4.0).clamp(0.0, 1.0);
        let size_v = 1.0 - d.velocity_thinning * 0.75 * v;
        // Taper envelopes (smoothstep-ish linear ramps).
        let mut taper = 1.0f32;
        if d.taper_in > 0.0 && arc_frac < d.taper_in {
            taper = taper.min(arc_frac / d.taper_in);
        }
        if d.taper_out > 0.0 && arc_frac > 1.0 - d.taper_out {
            taper = taper.min((1.0 - arc_frac) / d.taper_out);
        }
        let taper = taper.clamp(0.0, 1.0);
        let radius =
            (d.radius * size_p * size_v * (d.min_factor + (1.0 - d.min_factor) * taper)).max(0.4);
        let alpha = (d.opacity * alpha_p * taper).clamp(0.0, 1.0);
        (radius, alpha)
    }
}

/// Exponential point stabilizer: each output point moves a fraction
/// `1 - smoothing` of the way to the raw point. `smoothing` 0 = raw,
/// approaching 1 = very lazy (call [`Stabilizer::finish`] on pen-up
/// to flush the tail so the stroke ends where the user lifted).
#[derive(Clone, Copy, Debug)]
pub struct Stabilizer {
    pub smoothing: f32,
    current: Option<(f32, f32)>,
}

impl Stabilizer {
    pub fn new(smoothing: f32) -> Self {
        Self {
            smoothing: smoothing.clamp(0.0, 0.95),
            current: None,
        }
    }
    pub fn push(&mut self, x: f32, y: f32) -> (f32, f32) {
        let k = 1.0 - self.smoothing;
        let out = match self.current {
            None => (x, y),
            Some((cx, cy)) => (cx + (x - cx) * k, cy + (y - cy) * k),
        };
        self.current = Some(out);
        out
    }
    /// Remaining points to reach (x, y) exactly, for pen-up flush.
    pub fn finish(&mut self, x: f32, y: f32) -> Vec<(f32, f32)> {
        let mut pts = Vec::new();
        for _ in 0..64 {
            let (cx, cy) = self.push(x, y);
            pts.push((cx, cy));
            if (cx - x).abs() < 0.05 && (cy - y).abs() < 0.05 {
                break;
            }
        }
        self.current = None;
        pts
    }
    pub fn reset(&mut self) {
        self.current = None;
    }
}

/// Draw a dynamic stroke through `points`, interpolating stamps at
/// the configured spacing. Returns the number of stamps laid.
/// A single point is a dot (taper does not erase a deliberate dot:
/// arc fraction is treated as mid-stroke).
pub fn stroke_dynamic(
    canvas: &mut Canvas,
    points: &[StrokePoint],
    color: u32,
    dynamics: BrushDynamics,
) -> usize {
    if points.is_empty() || dynamics.opacity <= 0.0 {
        return 0;
    }
    let d = dynamics.clamped();
    // Cumulative arc length for taper fractions.
    let mut seg_len = Vec::with_capacity(points.len());
    let mut total = 0.0f32;
    for w in points.windows(2) {
        let l = ((w[1].x - w[0].x).powi(2) + (w[1].y - w[0].y).powi(2)).sqrt();
        seg_len.push(l);
        total += l;
    }
    let stamp_at = |canvas: &mut Canvas, x: f32, y: f32, pressure: f32, speed: f32, arc: f32| {
        let frac = if total > 0.0 { arc / total } else { 0.5 };
        let (radius, alpha) = d.factors(pressure, speed, frac);
        if alpha <= 0.003 {
            return;
        }
        let base_a = ((color >> 24) & 0xff) as f32;
        let a = (base_a * alpha).round() as u32;
        if a == 0 {
            return;
        }
        canvas.stamp(x, y, radius, (color & 0x00ff_ffff) | (a << 24), d.hardness);
    };
    let mut stamps = 0usize;
    let first = points[0];
    stamp_at(canvas, first.x, first.y, first.pressure, 0.0, 0.0);
    stamps += 1;
    let mut arc = 0.0f32;
    let mut carry = 0.0f32; // distance since last stamp
    for (i, w) in points.windows(2).enumerate() {
        let (a, b) = (w[0], w[1]);
        let len = seg_len[i];
        if len <= 0.0 {
            continue;
        }
        let speed = if b.dt_ms > 0.0 { len / b.dt_ms } else { 0.0 };
        let step = (d.radius * d.spacing).max(0.5);
        let mut travelled = step - carry;
        while travelled <= len {
            let t = travelled / len;
            let x = a.x + (b.x - a.x) * t;
            let y = a.y + (b.y - a.y) * t;
            let pressure = a.pressure + (b.pressure - a.pressure) * t;
            stamp_at(canvas, x, y, pressure, speed, arc + travelled);
            stamps += 1;
            travelled += step;
        }
        carry = len - (travelled - step);
        arc += len;
    }
    // Always land a final stamp at the exact end point.
    if points.len() > 1 {
        let last = points[points.len() - 1];
        stamp_at(canvas, last.x, last.y, last.pressure, 0.0, total);
        stamps += 1;
    }
    stamps
}

/// Gradient shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientKind {
    /// `angle_deg`: 0 = left-to-right, 90 = top-to-bottom.
    Linear { angle_deg: f32 },
    /// Centered on the fill region, radius = half the diagonal.
    Radial,
}

/// Sample a multi-stop gradient at `t` (0..=1). Stops are
/// `(position, argb)`; they are sorted, clamped, and the ends extend
/// flat. Empty stops = transparent black.
pub fn gradient_color(stops: &[(f32, u32)], t: f32) -> u32 {
    if stops.is_empty() {
        return 0;
    }
    let mut sorted: Vec<(f32, u32)> = stops.iter().map(|(p, c)| (p.clamp(0.0, 1.0), *c)).collect();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let t = t.clamp(0.0, 1.0);
    if t <= sorted[0].0 {
        return sorted[0].1;
    }
    if t >= sorted[sorted.len() - 1].0 {
        return sorted[sorted.len() - 1].1;
    }
    for w in sorted.windows(2) {
        if t >= w[0].0 && t <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-6);
            return lerp_color(w[0].1, w[1].1, (t - w[0].0) / span);
        }
    }
    sorted[sorted.len() - 1].1
}

/// Fill the canvas (or a selection within it) with a gradient,
/// alpha-blended over existing pixels. Returns pixels written.
pub fn gradient_fill(
    canvas: &mut Canvas,
    selection: Option<Selection>,
    stops: &[(f32, u32)],
    kind: GradientKind,
) -> usize {
    let region = match selection {
        Some(sel) => match sel.clipped(canvas.width, canvas.height) {
            Some(r) => r,
            None => return 0,
        },
        None => Selection {
            x: 0,
            y: 0,
            width: canvas.width,
            height: canvas.height,
        },
    };
    let (rw, rh) = (region.width as f32, region.height as f32);
    let (cx, cy) = (region.x as f32 + rw / 2.0, region.y as f32 + rh / 2.0);
    let (sin, cos) = match kind {
        GradientKind::Linear { angle_deg } => angle_deg.to_radians().sin_cos(),
        GradientKind::Radial => (0.0, 1.0),
    };
    // Projection extent of the region corners on the gradient axis.
    let extent = (rw * cos.abs() + rh * sin.abs()).max(1.0);
    let max_r = ((rw / 2.0).powi(2) + (rh / 2.0).powi(2)).sqrt().max(1.0);
    let mut written = 0;
    for y in region.y..region.y + region.height as i32 {
        for x in region.x..region.x + region.width as i32 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let t = match kind {
                GradientKind::Linear { .. } => 0.5 + ((px - cx) * cos + (py - cy) * sin) / extent,
                GradientKind::Radial => {
                    (((px - cx).powi(2) + (py - cy).powi(2)).sqrt() / max_r).clamp(0.0, 1.0)
                }
            };
            let color = gradient_color(stops, t);
            if (color >> 24) & 0xff > 0 {
                let i = (y as u32 * canvas.width + x as u32) as usize;
                canvas.pixels[i] = blend_over(canvas.pixels[i], color);
                written += 1;
            }
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK: u32 = 0xff00_0000;
    const WHITE: u32 = 0xffff_ffff;

    #[test]
    fn pressure_drives_radius_and_alpha() {
        let d = BrushDynamics {
            radius: 10.0,
            pressure_size: 1.0,
            pressure_opacity: 1.0,
            ..Default::default()
        };
        let (r_full, a_full) = d.factors(1.0, 0.0, 0.5);
        let (r_half, a_half) = d.factors(0.5, 0.0, 0.5);
        assert!((r_full - 10.0).abs() < 0.01 && (a_full - 1.0).abs() < 0.01);
        assert!((r_half - 5.0).abs() < 0.01 && (a_half - 0.5).abs() < 0.01);
        // No pressure mapping = fixed brush regardless of pressure.
        let fixed = BrushDynamics::default();
        assert_eq!(fixed.factors(0.1, 0.0, 0.5), fixed.factors(1.0, 0.0, 0.5));
    }

    #[test]
    fn velocity_thins_and_taper_fades_ends() {
        let d = BrushDynamics {
            radius: 10.0,
            velocity_thinning: 1.0,
            taper_in: 0.25,
            taper_out: 0.25,
            ..Default::default()
        };
        let (slow, _) = d.factors(1.0, 0.0, 0.5);
        let (fast, _) = d.factors(1.0, 8.0, 0.5);
        assert!(fast < slow * 0.4, "slow {slow} fast {fast}");
        let (_, a_start) = d.factors(1.0, 0.0, 0.0);
        let (_, a_mid) = d.factors(1.0, 0.0, 0.5);
        let (_, a_end) = d.factors(1.0, 0.0, 1.0);
        assert_eq!(a_start, 0.0);
        assert_eq!(a_mid, 1.0);
        assert_eq!(a_end, 0.0);
    }

    #[test]
    fn dynamic_stroke_has_no_gaps_and_respects_spacing() {
        // Two far-apart samples: interpolation must fill the middle.
        let mut c = Canvas::new(120, 40, WHITE);
        let pts = [StrokePoint::new(5.0, 20.0), StrokePoint::new(115.0, 20.0)];
        let stamps = stroke_dynamic(&mut c, &pts, BLACK, BrushDynamics::default());
        assert!(stamps > 20, "stamps {stamps}");
        for x in 10..110 {
            assert_ne!(c.get(x, 20), Some(WHITE), "gap at {x}");
        }
        // A dot still paints.
        let mut c2 = Canvas::new(20, 20, WHITE);
        assert_eq!(
            stroke_dynamic(
                &mut c2,
                &[StrokePoint::new(10.0, 10.0)],
                BLACK,
                BrushDynamics::default()
            ),
            1
        );
        assert_eq!(c2.get(10, 10), Some(BLACK));
        // Empty / zero-opacity strokes paint nothing.
        assert_eq!(
            stroke_dynamic(&mut c2, &[], BLACK, BrushDynamics::default()),
            0
        );
    }

    #[test]
    fn stabilizer_smooths_and_flushes_to_endpoint() {
        let mut s = Stabilizer::new(0.75);
        assert_eq!(s.push(0.0, 0.0), (0.0, 0.0));
        let (x, _) = s.push(100.0, 0.0);
        assert!(x < 30.0, "smoothed x {x}");
        let tail = s.finish(100.0, 0.0);
        let (lx, ly) = *tail.last().unwrap();
        assert!((lx - 100.0).abs() < 0.1 && ly.abs() < 0.1);
        // Zero smoothing is identity.
        let mut raw = Stabilizer::new(0.0);
        assert_eq!(raw.push(3.0, 4.0), (3.0, 4.0));
        assert_eq!(raw.push(9.0, 1.0), (9.0, 1.0));
    }

    #[test]
    fn gradient_stops_and_fills() {
        let stops = [(0.0, BLACK), (0.5, 0xffff_0000), (1.0, WHITE)];
        assert_eq!(gradient_color(&stops, 0.0), BLACK);
        assert_eq!(gradient_color(&stops, 0.5), 0xffff_0000);
        assert_eq!(gradient_color(&stops, 1.0), WHITE);
        // Unsorted stops and out-of-range t are handled.
        let shuffled = [(1.0, WHITE), (0.0, BLACK)];
        assert_eq!(gradient_color(&shuffled, -1.0), BLACK);
        assert_eq!(gradient_color(&shuffled, 2.0), WHITE);
        assert_eq!(gradient_color(&[], 0.5), 0);

        let mut c = Canvas::new(100, 10, WHITE);
        let n = gradient_fill(
            &mut c,
            None,
            &[(0.0, BLACK), (1.0, WHITE)],
            GradientKind::Linear { angle_deg: 0.0 },
        );
        assert_eq!(n, 1000);
        let left = c.get(0, 5).unwrap() & 0xff;
        let mid = c.get(50, 5).unwrap() & 0xff;
        let right = c.get(99, 5).unwrap() & 0xff;
        assert!(
            left < 10 && (110..145).contains(&mid) && right > 245,
            "{left} {mid} {right}"
        );

        // Radial: center = first stop, corners approach the last.
        let mut c2 = Canvas::new(41, 41, WHITE);
        gradient_fill(
            &mut c2,
            None,
            &[(0.0, BLACK), (1.0, WHITE)],
            GradientKind::Radial,
        );
        assert!(c2.get(20, 20).unwrap() & 0xff < 20);
        assert!(c2.get(0, 0).unwrap() & 0xff > 230);

        // Selection clips the fill.
        let mut c3 = Canvas::new(20, 20, WHITE);
        let sel = Selection::from_corners(0, 0, 9, 19);
        gradient_fill(
            &mut c3,
            Some(sel),
            &[(0.0, BLACK), (1.0, BLACK)],
            GradientKind::Radial,
        );
        assert_eq!(c3.get(5, 10), Some(BLACK));
        assert_eq!(c3.get(15, 10), Some(WHITE));
    }
}

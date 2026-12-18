//! Reusable painted controls: progress bar/ring, spinner,
//! toggle switch, slider, segmented control, scrollbar.
//!
//! Each control is a small pure model (value/geometry/hit
//! testing/keyboard adjustment, all unit-tested without a
//! window) plus a `paint` that draws through
//! [`render::Painter`] with theme tokens, so Light/Dark/Glass
//! and CPU/recording modes all share one code path. Text
//! labels stay with the caller (the text engine owns glyphs);
//! these controls paint tracks, fills, thumbs, and rings.
//! Reduced-motion is honored where animation exists: a
//! spinner under reduced motion paints a static arc and does
//! not advance.

use foundation::{Color, Point, Rect};
use render::Painter;

use crate::theme::Theme;

fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Determinate or indeterminate horizontal progress bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProgressBar {
    /// Completion `0.0..=1.0` (determinate mode).
    pub fraction: f32,
    /// `Some(phase)` = indeterminate: a segment slides along
    /// the track; phase advances with [`ProgressBar::tick`].
    pub indeterminate_phase: Option<f32>,
}

impl ProgressBar {
    pub fn determinate(fraction: f32) -> ProgressBar {
        ProgressBar {
            fraction: clamp01(fraction),
            indeterminate_phase: None,
        }
    }
    pub fn indeterminate() -> ProgressBar {
        ProgressBar {
            fraction: 0.0,
            indeterminate_phase: Some(0.0),
        }
    }
    pub fn set_fraction(&mut self, fraction: f32) {
        self.fraction = clamp01(fraction);
        self.indeterminate_phase = None;
    }
    /// Advance the indeterminate animation; returns true while
    /// it still needs frames. Reduced motion freezes the
    /// segment centered (visible, not moving).
    pub fn tick(&mut self, dt: f32, reduced_motion: bool) -> bool {
        match &mut self.indeterminate_phase {
            Some(phase) => {
                if reduced_motion {
                    *phase = 0.5;
                    false
                } else {
                    *phase = (*phase + dt.max(0.0) * 0.7).rem_euclid(1.0);
                    true
                }
            }
            None => false,
        }
    }
    /// Filled segment rect inside `track` for the current
    /// state (determinate: from the left; indeterminate: a
    /// 35%-wide segment whose center sweeps past both ends).
    pub fn fill_rect(&self, track: Rect) -> Rect {
        match self.indeterminate_phase {
            None => Rect::new(
                track.left(),
                track.top(),
                track.width() * self.fraction,
                track.height(),
            ),
            Some(phase) => {
                let seg_w = track.width() * 0.35;
                // Center travels -seg/2 .. width+seg/2.
                let center = track.left() - seg_w / 2.0 + phase * (track.width() + seg_w);
                let x0 = (center - seg_w / 2.0).max(track.left());
                let x1 = (center + seg_w / 2.0).min(track.right());
                Rect::new(x0, track.top(), (x1 - x0).max(0.0), track.height())
            }
        }
    }
    pub fn paint(&self, p: &mut Painter, theme: &Theme, track: Rect) {
        let radius = track.height() / 2.0;
        p.rounded_rect(track, radius, theme.surface_hover);
        let fill = self.fill_rect(track);
        if fill.width() > 0.5 {
            p.push_rounded_clip(track, render::CornerRadii::uniform(radius));
            p.rounded_rect(fill, radius, theme.accent);
            p.pop_clip();
        }
    }
}

/// Determinate progress ring (donut) with a track ring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProgressRing {
    pub fraction: f32,
    /// Ring thickness in logical pixels.
    pub thickness: f32,
}

impl ProgressRing {
    pub fn new(fraction: f32) -> ProgressRing {
        ProgressRing {
            fraction: clamp01(fraction),
            thickness: 4.0,
        }
    }
    pub fn paint(&self, p: &mut Painter, theme: &Theme, center: Point, radius: f32) {
        let inner = (radius - self.thickness).max(0.0);
        p.ring_segment(
            center,
            radius,
            inner,
            0.0,
            std::f32::consts::TAU,
            theme.surface_hover,
        );
        if self.fraction > 0.0 {
            p.ring_segment(
                center,
                radius,
                inner,
                -std::f32::consts::FRAC_PI_2,
                std::f32::consts::TAU * self.fraction,
                theme.accent,
            );
            // Round caps at both ends of the sweep.
            let cap_r = self.thickness / 2.0;
            let mid_r = (radius + inner) / 2.0;
            for angle in [
                -std::f32::consts::FRAC_PI_2,
                -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * self.fraction,
            ] {
                p.circle(
                    Point::new(
                        center.x + mid_r * angle.cos(),
                        center.y + mid_r * angle.sin(),
                    ),
                    cap_r,
                    theme.accent,
                );
            }
        }
    }
}

/// Indeterminate spinner: a rotating arc with a fading tail
/// (three arc segments of decreasing alpha).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spinner {
    /// Rotation in radians.
    pub phase: f32,
    pub thickness: f32,
}

impl Default for Spinner {
    fn default() -> Self {
        Spinner {
            phase: 0.0,
            thickness: 3.0,
        }
    }
}

impl Spinner {
    pub fn new() -> Spinner {
        Spinner::default()
    }
    /// Advance rotation; returns false (no more frames needed)
    /// under reduced motion, which parks the arc at the top.
    pub fn tick(&mut self, dt: f32, reduced_motion: bool) -> bool {
        if reduced_motion {
            self.phase = -std::f32::consts::FRAC_PI_2;
            return false;
        }
        self.phase = (self.phase + dt.max(0.0) * 4.5).rem_euclid(std::f32::consts::TAU);
        true
    }
    pub fn paint(&self, p: &mut Painter, theme: &Theme, center: Point, radius: f32) {
        // Head segment full accent, tail segments fade out
        // behind it (counter-clockwise from the head).
        let head_sweep = std::f32::consts::PI * 0.9;
        for (i, alpha) in [255u8, 140, 60].iter().enumerate() {
            let start = self.phase - head_sweep * (i as f32 + 1.0) / 3.0;
            p.arc(
                center,
                radius,
                start,
                head_sweep / 3.0,
                self.thickness,
                theme.accent.with_alpha(*alpha),
            );
        }
    }
}

/// Toggle switch with animated thumb position (`anim` 0=off,
/// 1=on; callers ease it with animation::Tween/HoverFade or
/// [`ToggleSwitch::tick`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToggleSwitch {
    pub on: bool,
    pub anim: f32,
    pub enabled: bool,
}

impl ToggleSwitch {
    pub fn new(on: bool) -> ToggleSwitch {
        ToggleSwitch {
            on,
            anim: if on { 1.0 } else { 0.0 },
            enabled: true,
        }
    }
    /// Flip and report the new state; disabled switches do
    /// not flip.
    pub fn toggle(&mut self) -> Option<bool> {
        if !self.enabled {
            return None;
        }
        self.on = !self.on;
        Some(self.on)
    }
    /// Ease `anim` toward the state; true while still moving.
    /// Reduced motion snaps.
    pub fn tick(&mut self, dt: f32, reduced_motion: bool) -> bool {
        let target = if self.on { 1.0 } else { 0.0 };
        if reduced_motion {
            self.anim = target;
            return false;
        }
        let step = dt.max(0.0) / 0.16;
        if (target - self.anim).abs() <= step {
            self.anim = target;
            false
        } else {
            self.anim += step * (target - self.anim).signum();
            true
        }
    }
    /// Thumb center inside the switch track rect.
    pub fn thumb_center(&self, track: Rect) -> Point {
        let r = track.height() / 2.0;
        let inset = 3.0;
        let x0 = track.left() + r;
        let x1 = track.right() - r;
        Point::new(x0 + (x1 - x0) * clamp01(self.anim), track.center().y)
            .clamp_to(track.inflate(-inset))
    }
    pub fn paint(&self, p: &mut Painter, theme: &Theme, track: Rect) {
        let radius = track.height() / 2.0;
        let track_color = if self.enabled {
            theme.surface_hover.lerp(theme.accent, clamp01(self.anim))
        } else {
            theme.surface_hover
        };
        p.rounded_rect(track, radius, track_color);
        if self.anim < 0.5 {
            p.border(track, radius, 1.0, theme.border);
        }
        let thumb_r = radius - 3.0;
        let thumb = if self.enabled {
            Color::WHITE
        } else {
            theme.text_faint
        };
        p.shadow(
            Rect::new(
                self.thumb_center(track).x - thumb_r,
                self.thumb_center(track).y - thumb_r,
                thumb_r * 2.0,
                thumb_r * 2.0,
            ),
            thumb_r,
            Point::new(0.0, 1.0),
            3.0,
            Color::BLACK.with_alpha(50),
        );
        p.circle(self.thumb_center(track), thumb_r, thumb);
    }
}

trait ClampTo {
    fn clamp_to(self, rect: Rect) -> Point;
}
impl ClampTo for Point {
    fn clamp_to(self, rect: Rect) -> Point {
        rect.clamp_point(self)
    }
}

/// Slider model: value range, optional step snapping,
/// pointer/keyboard adjustment, painted track/fill/thumb.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slider {
    pub min: f32,
    pub max: f32,
    pub value: f32,
    /// Snap increment; 0 = continuous.
    pub step: f32,
    pub enabled: bool,
}

impl Slider {
    pub fn new(min: f32, max: f32, value: f32) -> Slider {
        let mut s = Slider {
            min: min.min(max),
            max: min.max(max),
            value,
            step: 0.0,
            enabled: true,
        };
        s.value = s.snapped(value);
        s
    }
    fn snapped(&self, v: f32) -> f32 {
        let v = if v.is_finite() {
            v.clamp(self.min, self.max)
        } else {
            self.min
        };
        if self.step > 0.0 {
            let snapped = self.min + ((v - self.min) / self.step).round() * self.step;
            snapped.clamp(self.min, self.max)
        } else {
            v
        }
    }
    pub fn set_value(&mut self, v: f32) -> f32 {
        self.value = self.snapped(v);
        self.value
    }
    pub fn fraction(&self) -> f32 {
        if self.max > self.min {
            clamp01((self.value - self.min) / (self.max - self.min))
        } else {
            0.0
        }
    }
    /// Thumb center x for a track rect (thumb radius inset at
    /// both ends so the thumb never overhangs the track).
    pub fn thumb_x(&self, track: Rect) -> f32 {
        let inset = 9.0;
        track.left() + inset + (track.width() - inset * 2.0).max(0.0) * self.fraction()
    }
    /// Value for a pointer x over the track (drag/click).
    pub fn value_at_x(&self, track: Rect, x: f32) -> f32 {
        let inset = 9.0;
        let span = (track.width() - inset * 2.0).max(1.0);
        let frac = clamp01((x - track.left() - inset) / span);
        self.snapped(self.min + frac * (self.max - self.min))
    }
    pub fn drag_to_x(&mut self, track: Rect, x: f32) -> Option<f32> {
        if !self.enabled {
            return None;
        }
        Some(self.set_value(self.value_at_x(track, x)))
    }
    /// Keyboard adjustment: arrows step (or 1% of range),
    /// PageUp/Down 10%, Home/End extremes. Returns the new
    /// value when the key was handled.
    pub fn key(&mut self, key: SliderKey) -> Option<f32> {
        if !self.enabled {
            return None;
        }
        let range = self.max - self.min;
        let small = if self.step > 0.0 {
            self.step
        } else {
            range / 100.0
        };
        let next = match key {
            SliderKey::Left | SliderKey::Down => self.value - small,
            SliderKey::Right | SliderKey::Up => self.value + small,
            SliderKey::PageDown => self.value - range / 10.0,
            SliderKey::PageUp => self.value + range / 10.0,
            SliderKey::Home => self.min,
            SliderKey::End => self.max,
        };
        Some(self.set_value(next))
    }
    pub fn paint(&self, p: &mut Painter, theme: &Theme, track: Rect, ticks: usize) {
        let cy = track.center().y;
        let bar = Rect::new(track.left(), cy - 2.0, track.width(), 4.0);
        p.rounded_rect(bar, 2.0, theme.surface_hover);
        let thumb_x = self.thumb_x(track);
        let fill = Rect::new(bar.left(), bar.top(), thumb_x - bar.left(), bar.height());
        if fill.width() > 0.5 {
            p.rounded_rect(
                fill,
                2.0,
                if self.enabled {
                    theme.accent
                } else {
                    theme.text_faint
                },
            );
        }
        if ticks > 1 {
            for i in 0..ticks {
                let frac = i as f32 / (ticks - 1) as f32;
                let inset = 9.0;
                let x = track.left() + inset + (track.width() - inset * 2.0) * frac;
                p.circle(Point::new(x, cy + 12.0), 1.5, theme.text_faint);
            }
        }
        p.shadow(
            Rect::new(thumb_x - 9.0, cy - 9.0, 18.0, 18.0),
            9.0,
            Point::new(0.0, 1.0),
            4.0,
            Color::BLACK.with_alpha(60),
        );
        p.circle(Point::new(thumb_x, cy), 9.0, Color::WHITE);
        p.circle_border(Point::new(thumb_x, cy), 9.0, 1.0, theme.border);
        if self.enabled {
            p.circle(Point::new(thumb_x, cy), 4.0, theme.accent);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderKey {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Segmented control geometry + paint (labels by caller).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentedControl {
    pub segments: usize,
    pub selected: usize,
    pub enabled: bool,
}

impl SegmentedControl {
    pub fn new(segments: usize, selected: usize) -> SegmentedControl {
        SegmentedControl {
            segments: segments.max(1),
            selected: selected.min(segments.max(1) - 1),
            enabled: true,
        }
    }
    /// Rect of segment `i` inside the control rect (2px inset
    /// padding around the selected pill track).
    pub fn segment_rect(&self, rect: Rect, i: usize) -> Rect {
        let inner = rect.inflate(-2.0);
        let w = inner.width() / self.segments as f32;
        Rect::new(inner.left() + w * i as f32, inner.top(), w, inner.height())
    }
    /// Segment under a point, if inside the control.
    pub fn hit(&self, rect: Rect, point: Point) -> Option<usize> {
        if !rect.contains(point) {
            return None;
        }
        let inner = rect.inflate(-2.0);
        let w = inner.width() / self.segments as f32;
        if w <= 0.0 {
            return None;
        }
        let i = ((point.x - inner.left()) / w).floor() as i32;
        if i < 0 {
            Some(0)
        } else if (i as usize) >= self.segments {
            Some(self.segments - 1)
        } else {
            Some(i as usize)
        }
    }
    pub fn select_at(&mut self, rect: Rect, point: Point) -> Option<usize> {
        if !self.enabled {
            return None;
        }
        let i = self.hit(rect, point)?;
        self.selected = i;
        Some(i)
    }
    /// Arrow-key selection movement with wraparound off
    /// (clamped at the ends, like WinUI segmented).
    pub fn key(&mut self, right: bool) -> Option<usize> {
        if !self.enabled {
            return None;
        }
        self.selected = if right {
            (self.selected + 1).min(self.segments - 1)
        } else {
            self.selected.saturating_sub(1)
        };
        Some(self.selected)
    }
    pub fn paint(&self, p: &mut Painter, theme: &Theme, rect: Rect, hovered: Option<usize>) {
        p.rounded_rect(rect, theme.radius_md, theme.surface_hover);
        for i in 0..self.segments {
            let seg = self.segment_rect(rect, i);
            if i == self.selected {
                p.shadow(
                    seg,
                    theme.radius_sm,
                    Point::new(0.0, 1.0),
                    3.0,
                    Color::BLACK.with_alpha(40),
                );
                p.rounded_rect(seg, theme.radius_sm, theme.control);
                p.border(seg, theme.radius_sm, 1.0, theme.border);
            } else if hovered == Some(i) && self.enabled {
                p.rounded_rect(seg, theme.radius_sm, theme.control_hover);
            }
        }
    }
}

/// Scrollbar geometry: thumb size/position from content and
/// viewport extents, drag mapping, page-click zones, paint.
/// Axis-agnostic: caller passes the track rect and reads the
/// thumb rect; `vertical` selects the axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrollbar {
    /// Total content extent (logical px).
    pub content: f32,
    /// Visible viewport extent.
    pub viewport: f32,
    /// Scroll offset `0..=content-viewport`.
    pub offset: f32,
    pub vertical: bool,
}

impl Scrollbar {
    pub fn new(content: f32, viewport: f32, vertical: bool) -> Scrollbar {
        Scrollbar {
            content: content.max(0.0),
            viewport: viewport.max(0.0),
            offset: 0.0,
            vertical,
        }
    }
    pub fn max_offset(&self) -> f32 {
        (self.content - self.viewport).max(0.0)
    }
    pub fn scrollable(&self) -> bool {
        self.max_offset() > 0.5
    }
    pub fn set_offset(&mut self, offset: f32) -> f32 {
        self.offset = if offset.is_finite() {
            offset.clamp(0.0, self.max_offset())
        } else {
            0.0
        };
        self.offset
    }
    /// Thumb length along the track (min 24px, full track when
    /// everything fits).
    pub fn thumb_len(&self, track_len: f32) -> f32 {
        if !self.scrollable() || self.content <= 0.0 {
            return track_len;
        }
        (track_len * self.viewport / self.content).clamp(24.0f32.min(track_len), track_len)
    }
    pub fn thumb_rect(&self, track: Rect) -> Rect {
        let track_len = if self.vertical {
            track.height()
        } else {
            track.width()
        };
        let len = self.thumb_len(track_len);
        let travel = (track_len - len).max(0.0);
        let frac = if self.max_offset() > 0.0 {
            self.offset / self.max_offset()
        } else {
            0.0
        };
        if self.vertical {
            Rect::new(
                track.left(),
                track.top() + travel * frac,
                track.width(),
                len,
            )
        } else {
            Rect::new(
                track.left() + travel * frac,
                track.top(),
                len,
                track.height(),
            )
        }
    }
    /// Offset for a thumb-drag pointer position along the
    /// track axis (`grab` = distance from thumb start where
    /// the pointer grabbed, in track pixels).
    pub fn offset_for_drag(&self, track: Rect, pointer: f32, grab: f32) -> f32 {
        let (start, track_len) = if self.vertical {
            (track.top(), track.height())
        } else {
            (track.left(), track.width())
        };
        let len = self.thumb_len(track_len);
        let travel = (track_len - len).max(1.0);
        let frac = clamp01((pointer - grab - start) / travel);
        frac * self.max_offset()
    }
    /// Page-click: pointer in the track before/after the thumb
    /// pages by one viewport; on the thumb, no page.
    pub fn page_click(&mut self, track: Rect, point: Point) -> Option<f32> {
        if !self.scrollable() || !track.contains(point) {
            return None;
        }
        let thumb = self.thumb_rect(track);
        if thumb.contains(point) {
            return None;
        }
        let before = if self.vertical {
            point.y < thumb.top()
        } else {
            point.x < thumb.left()
        };
        let delta = if before {
            -self.viewport
        } else {
            self.viewport
        };
        Some(self.set_offset(self.offset + delta))
    }
    pub fn paint(
        &self,
        p: &mut Painter,
        theme: &Theme,
        track: Rect,
        hovered: bool,
        dragging: bool,
    ) {
        if !self.scrollable() {
            return;
        }
        let thumb = self.thumb_rect(track);
        // Slim resting thumb centered in the track, full-width
        // on hover/drag (WinUI overlay scrollbar behavior).
        let (inset, alpha) = if dragging {
            (1.0, 200u8)
        } else if hovered {
            (1.0, 150u8)
        } else {
            (3.0, 110u8)
        };
        let bar = if self.vertical {
            Rect::new(
                thumb.left() + inset,
                thumb.top() + 2.0,
                (thumb.width() - inset * 2.0).max(2.0),
                (thumb.height() - 4.0).max(4.0),
            )
        } else {
            Rect::new(
                thumb.left() + 2.0,
                thumb.top() + inset,
                (thumb.width() - 4.0).max(4.0),
                (thumb.height() - inset * 2.0).max(2.0),
            )
        };
        let radius = (if self.vertical {
            bar.width()
        } else {
            bar.height()
        }) / 2.0;
        p.rounded_rect(bar, radius, theme.text_muted.with_alpha(alpha));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render::Framebuffer;

    fn painted_pixels(theme: Theme, draw: impl Fn(&mut Painter, &Theme)) -> usize {
        let mut fb = Framebuffer::new(240, 120);
        fb.fill(theme.background.with_alpha(255));
        let bg = fb.get_pixel(0, 0).to_argb_u32();
        {
            let mut p = Painter::new(&mut fb);
            draw(&mut p, &theme);
        }
        fb.pixels().iter().filter(|&&px| px != bg).count()
    }

    #[test]
    fn progress_bar_geometry() {
        let track = Rect::new(0.0, 0.0, 200.0, 8.0);
        let bar = ProgressBar::determinate(0.25);
        assert_eq!(bar.fill_rect(track).width(), 50.0);
        assert_eq!(ProgressBar::determinate(2.0).fraction, 1.0);
        assert_eq!(ProgressBar::determinate(f32::NAN).fraction, 0.0);
        let mut ind = ProgressBar::indeterminate();
        assert!(ind.tick(0.5, false));
        let fill = ind.fill_rect(track);
        assert!(fill.width() > 0.0 && fill.left() >= 0.0 && fill.right() <= 200.0);
        assert!(!ind.tick(0.5, true), "reduced motion freezes");
        assert_eq!(ind.indeterminate_phase, Some(0.5));
    }

    #[test]
    fn toggle_slider_segmented_models() {
        let mut toggle = ToggleSwitch::new(false);
        assert_eq!(toggle.toggle(), Some(true));
        assert!(toggle.tick(0.08, false));
        assert!(!toggle.tick(1.0, false));
        assert_eq!(toggle.anim, 1.0);
        toggle.enabled = false;
        assert_eq!(toggle.toggle(), None);
        let track = Rect::new(0.0, 0.0, 44.0, 24.0);
        assert!(ToggleSwitch::new(true).thumb_center(track).x > 30.0);
        assert!(ToggleSwitch::new(false).thumb_center(track).x < 14.0);

        let mut slider = Slider::new(0.0, 100.0, 50.0);
        slider.step = 5.0;
        assert_eq!(slider.set_value(52.0), 50.0);
        assert_eq!(slider.set_value(53.0), 55.0);
        assert_eq!(slider.key(SliderKey::Right), Some(60.0));
        assert_eq!(slider.key(SliderKey::Home), Some(0.0));
        assert_eq!(slider.key(SliderKey::End), Some(100.0));
        let track = Rect::new(0.0, 0.0, 218.0, 24.0);
        assert_eq!(slider.value_at_x(track, 9.0), 0.0);
        assert_eq!(slider.value_at_x(track, 209.0), 100.0);
        assert_eq!(slider.drag_to_x(track, 109.0), Some(50.0));

        let mut seg = SegmentedControl::new(3, 0);
        let rect = Rect::new(0.0, 0.0, 180.0, 32.0);
        assert_eq!(seg.hit(rect, Point::new(90.0, 16.0)), Some(1));
        assert_eq!(seg.hit(rect, Point::new(500.0, 16.0)), None);
        assert_eq!(seg.select_at(rect, Point::new(170.0, 16.0)), Some(2));
        assert_eq!(seg.key(true), Some(2), "clamped at end");
        assert_eq!(seg.key(false), Some(1));
    }

    #[test]
    fn scrollbar_geometry_and_paging() {
        let mut bar = Scrollbar::new(1000.0, 250.0, true);
        assert!(bar.scrollable());
        assert_eq!(bar.max_offset(), 750.0);
        let track = Rect::new(0.0, 0.0, 12.0, 400.0);
        assert_eq!(bar.thumb_len(400.0), 100.0);
        assert_eq!(bar.thumb_rect(track).top(), 0.0);
        bar.set_offset(750.0);
        assert_eq!(bar.thumb_rect(track).bottom(), 400.0);
        assert_eq!(bar.offset_for_drag(track, 400.0, 100.0), 750.0);
        assert_eq!(bar.offset_for_drag(track, 0.0, 0.0), 0.0);
        // Page click above the thumb pages up one viewport.
        assert_eq!(bar.page_click(track, Point::new(6.0, 10.0)), Some(500.0));
        // Click on the thumb does not page.
        let thumb = bar.thumb_rect(track);
        assert_eq!(
            bar.page_click(track, Point::new(6.0, thumb.center().y)),
            None
        );
        let fits = Scrollbar::new(100.0, 250.0, true);
        assert!(!fits.scrollable());
        assert_eq!(fits.thumb_len(400.0), 400.0);
    }

    #[test]
    fn spinner_reduced_motion() {
        let mut spinner = Spinner::new();
        assert!(spinner.tick(0.1, false));
        assert!(spinner.phase > 0.0);
        assert!(!spinner.tick(0.1, true));
        assert_eq!(spinner.phase, -std::f32::consts::FRAC_PI_2);
    }

    #[test]
    fn controls_paint_all_themes() {
        for theme in [Theme::light(), Theme::dark(), Theme::glass()] {
            let n = painted_pixels(theme, |p, t| {
                ProgressBar::determinate(0.6).paint(p, t, Rect::new(10.0, 10.0, 200.0, 8.0));
                ProgressRing::new(0.75).paint(p, t, Point::new(40.0, 60.0), 24.0);
                let mut spinner = Spinner::new();
                spinner.tick(0.2, false);
                spinner.paint(p, t, Point::new(100.0, 60.0), 18.0);
                ToggleSwitch::new(true).paint(p, t, Rect::new(140.0, 48.0, 44.0, 24.0));
                Slider::new(0.0, 10.0, 7.0).paint(p, t, Rect::new(10.0, 92.0, 200.0, 24.0), 5);
                SegmentedControl::new(3, 1).paint(
                    p,
                    t,
                    Rect::new(140.0, 80.0, 90.0, 28.0),
                    Some(0),
                );
                let mut sb = Scrollbar::new(1000.0, 250.0, true);
                sb.set_offset(300.0);
                sb.paint(p, t, Rect::new(226.0, 0.0, 12.0, 120.0), true, false);
            });
            assert!(n > 2000, "{:?} painted {n}", theme.kind);
        }
    }
}

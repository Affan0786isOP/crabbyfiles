//! Split-pane layout model: one primary session plus one secondary
//! session, side by side or stacked, with a draggable divider.
//!
//! Pure geometry + focus rules so the behaviour is unit-tested
//! headlessly; the window owns the two PTY sessions and rendering.
//! Honest scope: exactly two panes (Windows Terminal-style first
//! split). Nested/arbitrary pane trees are not claimed.

use foundation::{Point, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitOrientation {
    /// Secondary pane to the right of the primary.
    SideBySide,
    /// Secondary pane below the primary.
    Stacked,
}

impl SplitOrientation {
    pub fn label(self) -> &'static str {
        match self {
            SplitOrientation::SideBySide => "Split right",
            SplitOrientation::Stacked => "Split down",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneFocus {
    Primary,
    Secondary,
}

impl PaneFocus {
    pub fn toggled(self) -> Self {
        match self {
            PaneFocus::Primary => PaneFocus::Secondary,
            PaneFocus::Secondary => PaneFocus::Primary,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            PaneFocus::Primary => "pane 1",
            PaneFocus::Secondary => "pane 2",
        }
    }
}

/// Divider thickness in logical pixels (generous drag target).
pub const DIVIDER: f32 = 7.0;
/// A pane never shrinks below this share of the split axis, so both
/// shells stay usable and the divider stays grabbable.
pub const MIN_RATIO: f32 = 0.20;
pub const MAX_RATIO: f32 = 0.80;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitLayout {
    pub orientation: SplitOrientation,
    /// Primary pane's share of the split axis, MIN_RATIO..=MAX_RATIO.
    pub ratio: f32,
    pub focus: PaneFocus,
}

impl SplitLayout {
    pub fn new(orientation: SplitOrientation) -> Self {
        Self {
            orientation,
            ratio: 0.5,
            focus: PaneFocus::Secondary,
        }
    }

    /// (primary rect, secondary rect, divider rect) inside `area`.
    pub fn rects(&self, area: Rect) -> (Rect, Rect, Rect) {
        match self.orientation {
            SplitOrientation::SideBySide => {
                let avail = (area.width() - DIVIDER).max(0.0);
                let pw = (avail * self.ratio).round();
                let primary = Rect::new(area.x(), area.y(), pw, area.height());
                let divider = Rect::new(area.x() + pw, area.y(), DIVIDER, area.height());
                let secondary = Rect::new(
                    divider.right(),
                    area.y(),
                    (area.right() - divider.right()).max(0.0),
                    area.height(),
                );
                (primary, secondary, divider)
            }
            SplitOrientation::Stacked => {
                let avail = (area.height() - DIVIDER).max(0.0);
                let ph = (avail * self.ratio).round();
                let primary = Rect::new(area.x(), area.y(), area.width(), ph);
                let divider = Rect::new(area.x(), area.y() + ph, area.width(), DIVIDER);
                let secondary = Rect::new(
                    area.x(),
                    divider.bottom(),
                    area.width(),
                    (area.bottom() - divider.bottom()).max(0.0),
                );
                (primary, secondary, divider)
            }
        }
    }

    /// Which pane contains `pt` (divider counts as neither).
    pub fn pane_at(&self, area: Rect, pt: Point) -> Option<PaneFocus> {
        let (primary, secondary, _) = self.rects(area);
        if primary.contains(pt) {
            Some(PaneFocus::Primary)
        } else if secondary.contains(pt) {
            Some(PaneFocus::Secondary)
        } else {
            None
        }
    }

    pub fn divider_contains(&self, area: Rect, pt: Point) -> bool {
        // Widen the hit target a little beyond the painted divider.
        let (_, _, d) = self.rects(area);
        let hit = match self.orientation {
            SplitOrientation::SideBySide => {
                Rect::new(d.x() - 3.0, d.y(), d.width() + 6.0, d.height())
            }
            SplitOrientation::Stacked => Rect::new(d.x(), d.y() - 3.0, d.width(), d.height() + 6.0),
        };
        hit.contains(pt)
    }

    /// Drag the divider to `pt`; ratio clamps so neither pane vanishes.
    pub fn drag_to(&mut self, area: Rect, pt: Point) {
        let frac = match self.orientation {
            SplitOrientation::SideBySide => {
                if area.width() <= DIVIDER {
                    return;
                }
                (pt.x - area.x() - DIVIDER / 2.0) / (area.width() - DIVIDER)
            }
            SplitOrientation::Stacked => {
                if area.height() <= DIVIDER {
                    return;
                }
                (pt.y - area.y() - DIVIDER / 2.0) / (area.height() - DIVIDER)
            }
        };
        self.ratio = frac.clamp(MIN_RATIO, MAX_RATIO);
    }

    /// Keyboard resize: move the divider by a fraction of the axis.
    pub fn resize_by(&mut self, delta: f32) {
        self.ratio = (self.ratio + delta).clamp(MIN_RATIO, MAX_RATIO);
    }

    pub fn reset_ratio(&mut self) {
        self.ratio = 0.5;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect::new(0.0, 46.0, 1280.0, 700.0)
    }

    #[test]
    fn side_by_side_rects_tile_the_area() {
        let l = SplitLayout::new(SplitOrientation::SideBySide);
        let (p, s, d) = l.rects(area());
        assert_eq!(p.x(), 0.0);
        assert_eq!(d.x(), p.right());
        assert_eq!(s.x(), d.right());
        assert_eq!(s.right(), 1280.0);
        assert!((p.width() - s.width()).abs() <= 1.0);
        assert_eq!(p.height(), 700.0);
    }

    #[test]
    fn stacked_rects_tile_the_area() {
        let l = SplitLayout::new(SplitOrientation::Stacked);
        let (p, s, d) = l.rects(area());
        assert_eq!(d.y(), p.bottom());
        assert_eq!(s.y(), d.bottom());
        assert_eq!(s.bottom(), 746.0);
        assert_eq!(p.width(), 1280.0);
    }

    #[test]
    fn drag_clamps_ratio_and_focus_toggles() {
        let mut l = SplitLayout::new(SplitOrientation::SideBySide);
        assert_eq!(l.focus, PaneFocus::Secondary);
        l.focus = l.focus.toggled();
        assert_eq!(l.focus, PaneFocus::Primary);
        l.drag_to(area(), Point::new(-500.0, 100.0));
        assert_eq!(l.ratio, MIN_RATIO);
        l.drag_to(area(), Point::new(5000.0, 100.0));
        assert_eq!(l.ratio, MAX_RATIO);
        l.resize_by(-10.0);
        assert_eq!(l.ratio, MIN_RATIO);
        l.reset_ratio();
        assert_eq!(l.ratio, 0.5);
    }

    #[test]
    fn pane_at_and_divider_hit() {
        let l = SplitLayout::new(SplitOrientation::SideBySide);
        assert_eq!(
            l.pane_at(area(), Point::new(100.0, 100.0)),
            Some(PaneFocus::Primary)
        );
        assert_eq!(
            l.pane_at(area(), Point::new(1200.0, 100.0)),
            Some(PaneFocus::Secondary)
        );
        let (_, _, d) = l.rects(area());
        assert!(l.divider_contains(area(), d.center()));
        assert_eq!(l.pane_at(area(), d.center()), None);
    }
}

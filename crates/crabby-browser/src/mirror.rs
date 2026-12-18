//! Leap-18 RTL mirroring for internal pages, the find bar and
//! dialogs -- the pure layout planner behind the shell paint.
//!
//! Leap-16 mirrored the chrome (tab strip, toolbar, bookmarks
//! bar, menu, omnibox, status bar) with `strip::mirror_x`.
//! Internal-page bodies (history / bookmarks / reading /
//! downloads / settings / permissions rows), the find bar and
//! the modal dialogs (script, clear-data, chrome editor) still
//! laid out left-to-right under an Arabic locale. This module
//! is the shared logical-layout vocabulary those surfaces now
//! paint through: every rect is described in *logical* terms
//! (leading / trailing edge, flow from the leading edge,
//! start-aligned text) and resolved to physical coordinates
//! for the locale direction. LTR resolution is the identity
//! the old hand-placed coordinates produced, so only RTL
//! paint moves. Page content is never mirrored -- only the
//! browser's own chrome and internal pages.
//!
//! Hit rects come from the same resolved rects the painter
//! draws, so a mirrored button is clickable where it paints.

/// A physical rect in window coordinates (the shell converts
/// to its `foundation::Rect` at the paint boundary).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl MRect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center_x(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
    /// This rect mirrored inside `container` for RTL, or
    /// itself for LTR. Mirroring twice is the identity.
    pub fn mirrored_in(&self, container: MRect, rtl: bool) -> MRect {
        if rtl {
            MRect::new(
                container.x + (container.right() - self.right()),
                self.y,
                self.w,
                self.h,
            )
        } else {
            *self
        }
    }
}

/// Rect anchored to the *leading* edge of `container`:
/// `inset` from the left in LTR, from the right in RTL.
/// This is where titles, icons and first-in-flow controls go.
pub fn leading(container: MRect, inset: f32, y: f32, w: f32, h: f32, rtl: bool) -> MRect {
    let x = if rtl {
        container.right() - inset - w
    } else {
        container.x + inset
    };
    MRect::new(x, y, w, h)
}

/// Rect anchored to the *trailing* edge of `container`:
/// `inset` from the right in LTR, from the left in RTL.
/// Header action buttons, row remove buttons and dialog
/// primary/secondary pairs are trailing-anchored.
pub fn trailing(container: MRect, inset: f32, y: f32, w: f32, h: f32, rtl: bool) -> MRect {
    let x = if rtl {
        container.x + inset
    } else {
        container.right() - inset - w
    };
    MRect::new(x, y, w, h)
}

/// The `index`-th rect in a flow that starts at the leading
/// edge: `cursor` is the logical distance already consumed
/// from the leading edge (the caller advances it by width +
/// gap, exactly as the old left-to-right chip rows did).
/// Filter chips, editor swatches and reader tools flow this
/// way, so their logical order reads right-to-left in RTL.
pub fn flow(container: MRect, cursor: f32, y: f32, w: f32, h: f32, rtl: bool) -> MRect {
    leading(container, cursor, y, w, h, rtl)
}

/// Where start-aligned text anchors inside `container`:
/// the x to draw from in LTR, the right edge to draw
/// right-aligned to in RTL, plus which alignment to use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextAnchor {
    pub x: f32,
    pub align_right: bool,
}

/// Start-aligned text `inset` from the leading edge.
pub fn text_start(container: MRect, inset: f32, rtl: bool) -> TextAnchor {
    if rtl {
        TextAnchor {
            x: container.right() - inset,
            align_right: true,
        }
    } else {
        TextAnchor {
            x: container.x + inset,
            align_right: false,
        }
    }
}

/// End-aligned text `inset` from the trailing edge (meta
/// columns, counts): right-aligned in LTR, left-aligned in
/// RTL, mirroring with the row it belongs to.
pub fn text_end(container: MRect, inset: f32, rtl: bool) -> TextAnchor {
    if rtl {
        TextAnchor {
            x: container.x + inset,
            align_right: false,
        }
    } else {
        TextAnchor {
            x: container.right() - inset,
            align_right: true,
        }
    }
}

/// Center x of a leading-edge icon `inset` from the edge
/// (row globes, search magnifiers, dialog icons).
pub fn leading_icon_cx(container: MRect, inset: f32, rtl: bool) -> f32 {
    if rtl {
        container.right() - inset
    } else {
        container.x + inset
    }
}

/// Logical layout of one internal-page list row: leading
/// icon, start-aligned title/subtitle block, and the
/// trailing meta column. `reserve_trailing` is the width
/// kept clear at the trailing edge for row buttons, so long
/// titles never paint under them in either direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowLayout {
    pub icon_cx: f32,
    pub title: TextAnchor,
    pub meta: TextAnchor,
    /// Width available to title/subtitle text.
    pub text_w: f32,
}

pub fn row_layout(row: MRect, reserve_trailing: f32, rtl: bool) -> RowLayout {
    RowLayout {
        icon_cx: leading_icon_cx(row, 24.0, rtl),
        title: text_start(row, 44.0, rtl),
        meta: text_end(row, 52.0, rtl),
        text_w: (row.w - reserve_trailing).max(40.0),
    }
}

/// Logical layout of the find bar. In LTR the bar hugs the
/// trailing (right) edge below the chrome; in RTL it hugs
/// the left, the magnifier and query move to the right end,
/// and the toggle chips / prev / next / close buttons read
/// in logical order from the left. Prev/next chevrons stay
/// up/down (find direction is vertical in both locales).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FindBarLayout {
    pub bar: MRect,
    pub icon_cx: f32,
    pub query: TextAnchor,
    pub count: TextAnchor,
    /// Match-case then whole-word chips, logical order.
    pub chips: [MRect; 2],
    pub prev: MRect,
    pub next: MRect,
    pub close: MRect,
}

pub fn find_bar_layout(window_w: f32, top: f32, rtl: bool) -> FindBarLayout {
    // Logical (LTR) placement, mirrored as one unit in RTL.
    let bar_w = 548.0f32.min((window_w - 32.0).max(320.0));
    let logical = MRect::new(window_w - 16.0 - bar_w, top, bar_w, 48.0);
    let window = MRect::new(0.0, 0.0, window_w, 0.0);
    let bar = logical.mirrored_in(window, rtl);
    let cy = bar.center_y();
    // Inside the bar everything is leading/trailing logical:
    // icon + query at the leading end, count after the query,
    // then chips, prev, next, close toward the trailing end.
    let chip_y = cy - 15.0;
    let close = trailing(bar, 10.0, chip_y, 30.0, 30.0, rtl);
    let next = trailing(bar, 44.0, chip_y, 30.0, 30.0, rtl);
    let prev = trailing(bar, 78.0, chip_y, 30.0, 30.0, rtl);
    let chip_word = trailing(bar, 116.0, chip_y, 52.0, 30.0, rtl);
    let chip_case = trailing(bar, 174.0, chip_y, 52.0, 30.0, rtl);
    FindBarLayout {
        bar,
        icon_cx: leading_icon_cx(bar, 22.0, rtl),
        query: text_start(bar, 40.0, rtl),
        count: text_start(bar, 244.0, rtl),
        chips: [chip_case, chip_word],
        prev,
        next,
        close,
    }
}

/// Primary/secondary dialog buttons: primary at the trailing
/// edge, secondary beside it toward the leading edge. In RTL
/// the pair mirrors to the left, primary leftmost -- the
/// Windows/Edge RTL convention.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogButtons {
    pub primary: MRect,
    pub secondary: MRect,
}

pub fn dialog_buttons(panel: MRect, rtl: bool) -> DialogButtons {
    let y = panel.bottom() - 60.0;
    DialogButtons {
        primary: trailing(panel, 16.0, y, 112.0, 38.0, rtl),
        secondary: trailing(panel, 140.0, y, 112.0, 38.0, rtl),
    }
}

/// Toggle-switch knob center x: on = toward the trailing
/// edge of the track in LTR; mirrored in RTL so "on" still
/// points in the reading direction.
pub fn toggle_knob_cx(track: MRect, on: bool, rtl: bool) -> f32 {
    let toward_trailing = on != rtl;
    if toward_trailing {
        track.right() - 13.0
    } else {
        track.x + 13.0
    }
}

/// Segment `index` of `count` inside a segmented control:
/// logical order runs leading-to-trailing, so segment 0 is
/// leftmost in LTR and rightmost in RTL.
pub fn segment_rect(track: MRect, index: usize, count: usize, rtl: bool) -> MRect {
    let count = count.max(1);
    let seg_w = track.w / count as f32;
    flow(track, index as f32 * seg_w, track.y, seg_w, track.h, rtl)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col() -> MRect {
        MRect::new(180.0, 100.0, 920.0, 600.0)
    }

    #[test]
    fn ltr_is_identity_and_rtl_mirrors() {
        let c = col();
        // Header button: 170 wide, flush trailing (old code:
        // col.right() - 170).
        assert_eq!(trailing(c, 0.0, 130.0, 170.0, 36.0, false).x, 930.0);
        assert_eq!(trailing(c, 0.0, 130.0, 170.0, 36.0, true).x, 180.0);
        // Leading title text.
        assert_eq!(
            text_start(c, 0.0, false),
            TextAnchor {
                x: 180.0,
                align_right: false
            }
        );
        assert_eq!(
            text_start(c, 0.0, true),
            TextAnchor {
                x: 1100.0,
                align_right: true
            }
        );
        // Mirroring twice returns the original rect.
        let r = MRect::new(200.0, 10.0, 50.0, 20.0);
        assert_eq!(r.mirrored_in(c, true).mirrored_in(c, true), r);
        assert_eq!(r.mirrored_in(c, false), r);
    }

    #[test]
    fn row_layout_mirrors_icon_title_and_meta() {
        let row = MRect::new(186.0, 300.0, 908.0, 56.0);
        let ltr = row_layout(row, 260.0, false);
        assert_eq!(ltr.icon_cx, 210.0);
        assert_eq!(ltr.title.x, 230.0);
        assert!(!ltr.title.align_right);
        assert_eq!(ltr.meta.x, row.right() - 52.0);
        assert!(ltr.meta.align_right);
        let rtl = row_layout(row, 260.0, true);
        assert_eq!(rtl.icon_cx, row.right() - 24.0);
        assert_eq!(rtl.title.x, row.right() - 44.0);
        assert!(rtl.title.align_right);
        assert_eq!(rtl.meta.x, row.x + 52.0);
        assert!(!rtl.meta.align_right);
        assert_eq!(ltr.text_w, rtl.text_w);
    }

    #[test]
    fn find_bar_mirrors_as_a_unit() {
        let ltr = find_bar_layout(1280.0, 142.0, false);
        assert_eq!(ltr.bar.x, 1280.0 - 16.0 - 548.0);
        assert!(ltr.icon_cx < ltr.query.x);
        assert!(ltr.chips[0].x < ltr.chips[1].x);
        assert!(ltr.chips[1].x < ltr.prev.x);
        assert!(ltr.prev.x < ltr.next.x && ltr.next.x < ltr.close.x);
        let rtl = find_bar_layout(1280.0, 142.0, true);
        assert_eq!(rtl.bar.x, 16.0);
        // Icon/query at the right (leading) end, close at the
        // left (trailing) end, logical order preserved.
        assert!(rtl.icon_cx > rtl.query.x - 1.0);
        assert!(rtl.chips[0].x > rtl.chips[1].x);
        assert!(rtl.chips[1].x > rtl.prev.x);
        assert!(rtl.prev.x > rtl.next.x && rtl.next.x > rtl.close.x);
        // Nothing escapes the bar in either direction.
        for layout in [ltr, rtl] {
            for r in [
                layout.chips[0],
                layout.chips[1],
                layout.prev,
                layout.next,
                layout.close,
            ] {
                assert!(r.x >= layout.bar.x && r.right() <= layout.bar.right());
            }
        }
        // Narrow windows shrink the bar instead of overflowing.
        let narrow = find_bar_layout(700.0, 142.0, true);
        assert!(narrow.bar.x >= 16.0 && narrow.bar.right() <= 700.0 - 16.0 + 548.0);
        assert!(narrow.bar.w <= 700.0 - 32.0);
    }

    #[test]
    fn dialog_buttons_and_flow_mirror() {
        let panel = MRect::new(400.0, 150.0, 480.0, 508.0);
        let ltr = dialog_buttons(panel, false);
        assert_eq!(ltr.primary.x, panel.right() - 128.0);
        assert_eq!(ltr.secondary.x, panel.right() - 252.0);
        let rtl = dialog_buttons(panel, true);
        assert_eq!(rtl.primary.x, panel.x + 16.0);
        assert_eq!(rtl.secondary.x, panel.x + 140.0);
        // Chips flow from the leading edge.
        let c = col();
        assert_eq!(flow(c, 0.0, 0.0, 80.0, 32.0, false).x, c.x);
        assert_eq!(flow(c, 0.0, 0.0, 80.0, 32.0, true).x, c.right() - 80.0);
        assert_eq!(flow(c, 88.0, 0.0, 80.0, 32.0, true).x, c.right() - 168.0);
    }

    #[test]
    fn toggle_and_segments_follow_reading_direction() {
        let track = MRect::new(1000.0, 0.0, 48.0, 24.0);
        assert_eq!(toggle_knob_cx(track, true, false), track.right() - 13.0);
        assert_eq!(toggle_knob_cx(track, false, false), track.x + 13.0);
        assert_eq!(toggle_knob_cx(track, true, true), track.x + 13.0);
        assert_eq!(toggle_knob_cx(track, false, true), track.right() - 13.0);
        let seg = MRect::new(700.0, 0.0, 332.0, 36.0);
        assert!(segment_rect(seg, 0, 3, false).x < segment_rect(seg, 2, 3, false).x);
        assert!(segment_rect(seg, 0, 3, true).x > segment_rect(seg, 2, 3, true).x);
        assert_eq!(segment_rect(seg, 0, 3, true).right(), seg.right());
    }
}

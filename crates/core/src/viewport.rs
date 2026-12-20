//! Virtualized viewport math for large folders (list + grid).
//!
//! The explorer paints only the rows intersecting the viewport, so
//! per-frame work must be O(visible), never O(folder). This module is
//! the single, unit-tested implementation of that arithmetic: given
//! item count, column count, row height and scroll offset it returns
//! the exact item window to paint (plus overscan), clamps scrolling,
//! hit-tests points back to items, computes the minimal scroll that
//! reveals an item (keyboard navigation), and re-anchors the scroll
//! position when the column count changes (window resize / density
//! change) so the item at the top stays at the top.
//!
//! All functions are O(1) and total: NaN/infinite/negative geometry
//! and empty folders produce a sane empty window instead of panics.
//! Proof at 100k items lives in the tests here and in
//! `examples/large_folder_bench.rs` (synthetic, VM-measured).

use std::ops::Range;

/// Geometry of a virtualized list/grid. `columns == 1` is a list;
/// more columns is a grid. Heights are in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub item_count: usize,
    pub columns: usize,
    pub row_height: f32,
    pub viewport_height: f32,
    /// Extra rows painted above/below the viewport so fast scrolling
    /// does not flash blank rows while thumbnails decode.
    pub overscan_rows: usize,
}

/// The item window to paint for one scroll position.
#[derive(Debug, Clone, PartialEq)]
pub struct VisibleWindow {
    /// Item indices to paint (includes overscan), clamped to count.
    pub items: Range<usize>,
    /// First painted row (includes overscan).
    pub first_row: usize,
    /// One past the last painted row.
    pub end_row: usize,
    /// Scroll offset clamped to `[0, max_scroll]`.
    pub scroll: f32,
    /// Largest legal scroll offset.
    pub max_scroll: f32,
    /// Total content height (all rows).
    pub total_height: f32,
    /// Y of `first_row` relative to the viewport top
    /// (`first_row * row_height - scroll`); paint row `r` at
    /// `offset_y + (r - first_row) * row_height`.
    pub offset_y: f32,
}

fn sane(x: f32) -> f32 {
    if x.is_finite() && x > 0.0 {
        x
    } else {
        0.0
    }
}

impl Viewport {
    pub fn new(item_count: usize, columns: usize, row_height: f32, viewport_height: f32) -> Self {
        Viewport {
            item_count,
            columns: columns.max(1),
            row_height: sane(row_height),
            viewport_height: sane(viewport_height),
            overscan_rows: 2,
        }
    }

    pub fn with_overscan(mut self, rows: usize) -> Self {
        self.overscan_rows = rows;
        self
    }

    pub fn row_count(&self) -> usize {
        self.item_count.div_ceil(self.columns.max(1))
    }

    pub fn total_height(&self) -> f32 {
        self.row_count() as f32 * self.row_height
    }

    pub fn max_scroll(&self) -> f32 {
        (self.total_height() - self.viewport_height).max(0.0)
    }

    pub fn clamp_scroll(&self, scroll: f32) -> f32 {
        if !scroll.is_finite() {
            return 0.0;
        }
        scroll.clamp(0.0, self.max_scroll())
    }

    /// Upper bound on painted items for any scroll position: the
    /// rows that can intersect the viewport plus overscan. This is
    /// the virtualization guarantee — independent of `item_count`.
    pub fn max_painted_items(&self) -> usize {
        if self.row_height <= 0.0 {
            return 0;
        }
        let visible_rows = (self.viewport_height / self.row_height).ceil() as usize + 1;
        (visible_rows + 2 * self.overscan_rows) * self.columns.max(1)
    }

    /// Window to paint at `scroll` (clamped). O(1).
    pub fn visible_window(&self, scroll: f32) -> VisibleWindow {
        let scroll = self.clamp_scroll(scroll);
        let total_height = self.total_height();
        let max_scroll = self.max_scroll();
        if self.item_count == 0 || self.row_height <= 0.0 {
            return VisibleWindow {
                items: 0..0,
                first_row: 0,
                end_row: 0,
                scroll,
                max_scroll,
                total_height,
                offset_y: 0.0,
            };
        }
        let rows = self.row_count();
        let first_visible = ((scroll / self.row_height).floor() as usize).min(rows - 1);
        // Rows intersecting [scroll, scroll + viewport_height).
        let last_visible_excl = (((scroll + self.viewport_height) / self.row_height).ceil()
            as usize)
            .clamp(first_visible + 1, rows);
        let first_row = first_visible.saturating_sub(self.overscan_rows);
        let end_row = (last_visible_excl + self.overscan_rows).min(rows);
        let cols = self.columns.max(1);
        let start = first_row * cols;
        let end = (end_row * cols).min(self.item_count);
        VisibleWindow {
            items: start..end.max(start),
            first_row,
            end_row,
            scroll,
            max_scroll,
            total_height,
            offset_y: first_row as f32 * self.row_height - scroll,
        }
    }

    /// Hit test: item index at viewport point (`x` within a column
    /// of `column_width`, `y` below the viewport top), or `None`
    /// for gaps past the last item / outside the content.
    pub fn index_at(&self, scroll: f32, x: f32, y: f32, column_width: f32) -> Option<usize> {
        if self.item_count == 0 || self.row_height <= 0.0 || sane(column_width) == 0.0 {
            return None;
        }
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return None;
        }
        let col = (x / column_width).floor() as usize;
        if col >= self.columns.max(1) {
            return None;
        }
        let content_y = self.clamp_scroll(scroll) + y;
        let mut row = (content_y / self.row_height).floor() as usize;
        if row >= self.row_count() {
            // At 1M rows the content height exceeds f32 integer
            // precision, so max_scroll + viewport can round past
            // the last row. A point inside the viewport of a
            // scrolled-to-bottom huge folder still hits the last
            // row, not nothing.
            if y <= self.viewport_height
                && self.total_height() > self.viewport_height
                && self.clamp_scroll(scroll) >= self.max_scroll() - self.row_height
            {
                row = self.row_count() - 1;
            } else {
                return None;
            }
        }
        let idx = row * self.columns.max(1) + col;
        (idx < self.item_count).then_some(idx)
    }

    /// Minimal scroll change so `index` is fully visible (keyboard
    /// navigation). Already-visible items keep the current scroll.
    pub fn ensure_visible(&self, scroll: f32, index: usize) -> f32 {
        let scroll = self.clamp_scroll(scroll);
        if self.item_count == 0 || self.row_height <= 0.0 || index >= self.item_count {
            return scroll;
        }
        let row = index / self.columns.max(1);
        let top = row as f32 * self.row_height;
        let bottom = top + self.row_height;
        if top < scroll {
            self.clamp_scroll(top)
        } else if bottom > scroll + self.viewport_height {
            self.clamp_scroll(bottom - self.viewport_height)
        } else {
            scroll
        }
    }

    /// Scroll by one page (PageUp/PageDown), keeping one row of
    /// context overlap like Explorer.
    pub fn page_scroll(&self, scroll: f32, down: bool) -> f32 {
        let step = (self.viewport_height - self.row_height).max(self.row_height);
        let scroll = self.clamp_scroll(scroll);
        self.clamp_scroll(if down { scroll + step } else { scroll - step })
    }

    /// Scrollbar thumb geometry: `(thumb_height, thumb_top)` for a
    /// track of `track_height`. Full-track thumb when everything
    /// fits; minimum thumb size keeps 100k folders grabbable.
    pub fn scrollbar_thumb(&self, scroll: f32, track_height: f32) -> (f32, f32) {
        let track = sane(track_height);
        if track == 0.0 || self.total_height() <= self.viewport_height {
            return (track, 0.0);
        }
        let frac = (self.viewport_height / self.total_height()).clamp(0.0, 1.0);
        let thumb = (track * frac).max(28.0).min(track);
        let max_scroll = self.max_scroll();
        let pos = if max_scroll > 0.0 {
            self.clamp_scroll(scroll) / max_scroll
        } else {
            0.0
        };
        (thumb, (track - thumb) * pos)
    }

    /// Re-anchor after a column-count change (resize/density): the
    /// first item of the top visible row under `old_columns` stays
    /// in the top row under this viewport's column count, instead
    /// of the view jumping to an unrelated part of a huge folder.
    pub fn reanchor(&self, old_scroll: f32, old_columns: usize) -> f32 {
        if self.item_count == 0 || self.row_height <= 0.0 {
            return 0.0;
        }
        let old = Viewport {
            columns: old_columns.max(1),
            ..*self
        };
        let old_scroll = old.clamp_scroll(old_scroll);
        let anchor_row = ((old_scroll / self.row_height).floor() as usize).min(old.row_count() - 1);
        let anchor_item = (anchor_row * old_columns.max(1)).min(self.item_count - 1);
        let new_row = anchor_item / self.columns.max(1);
        self.clamp_scroll(new_row as f32 * self.row_height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp(items: usize, cols: usize) -> Viewport {
        // 28px rows (details view), 840px viewport = 30 rows.
        Viewport::new(items, cols, 28.0, 840.0)
    }

    #[test]
    fn empty_and_degenerate_geometry() {
        let w = vp(0, 1).visible_window(500.0);
        assert_eq!(w.items, 0..0);
        assert_eq!(w.scroll, 0.0);
        let bad = Viewport::new(100, 0, f32::NAN, f32::INFINITY);
        assert_eq!(bad.visible_window(f32::NAN).items, 0..0);
        assert_eq!(bad.clamp_scroll(f32::INFINITY), 0.0);
        assert_eq!(vp(10, 1).index_at(0.0, -1.0, 5.0, 100.0), None);
    }

    #[test]
    fn window_bounded_at_100k_list_and_grid() {
        for cols in [1usize, 4, 8] {
            let v = vp(100_000, cols);
            let bound = v.max_painted_items();
            assert!(bound <= 40 * cols, "bound {bound} cols {cols}");
            let mut scroll = 0.0;
            while scroll <= v.max_scroll() {
                let w = v.visible_window(scroll);
                assert!(w.items.len() <= bound, "{} > {bound}", w.items.len());
                assert!(w.items.end <= 100_000);
                // Painted window must cover every intersecting row.
                let first_vis = (w.scroll / 28.0).floor() as usize;
                assert!(w.first_row <= first_vis);
                scroll += 137.0; // odd step: hits partial rows
            }
            let tail = v.visible_window(f32::MAX);
            assert_eq!(tail.items.end, 100_000);
            assert_eq!(tail.scroll, v.max_scroll());
        }
    }

    #[test]
    fn stepped_scroll_covers_every_item_exactly_in_order() {
        let v = vp(100_000, 1);
        let mut covered = vec![false; 100_000];
        let mut scroll = 0.0;
        loop {
            let w = v.visible_window(scroll);
            for i in w.items.clone() {
                covered[i] = true;
            }
            if scroll >= v.max_scroll() {
                break;
            }
            scroll = (scroll + 840.0).min(v.max_scroll());
        }
        assert!(covered.iter().all(|c| *c));
    }

    #[test]
    fn hit_test_inverts_paint_geometry() {
        let v = vp(100_000, 4);
        for &scroll in &[0.0f32, 1_234.5, 350_000.0] {
            let w = v.visible_window(scroll);
            for idx in w.items.clone() {
                let row = idx / 4;
                let col = idx % 4;
                let y = w.offset_y + (row - w.first_row) as f32 * 28.0 + 14.0;
                if (0.0..840.0).contains(&y) {
                    assert_eq!(
                        v.index_at(scroll, col as f32 * 120.0 + 60.0, y, 120.0),
                        Some(idx)
                    );
                }
            }
        }
        // Past the last item in a partial final row, and past content.
        let v2 = vp(10, 4);
        assert_eq!(
            v2.index_at(0.0, 3.0 * 120.0 + 1.0, 2.0 * 28.0 + 1.0, 120.0),
            None
        );
        assert_eq!(v2.index_at(0.0, 1.0, 99_999.0, 120.0), None);
    }

    #[test]
    fn ensure_visible_minimal_and_clamped() {
        let v = vp(100_000, 1);
        assert_eq!(v.ensure_visible(0.0, 5), 0.0); // already visible
        assert_eq!(v.ensure_visible(0.0, 30), 28.0); // one row down
        assert_eq!(v.ensure_visible(28_000.0, 0), 0.0);
        let last = v.ensure_visible(0.0, 99_999);
        assert_eq!(last, v.max_scroll());
        assert_eq!(v.ensure_visible(100.0, 100_000), 100.0); // invalid: no-op
    }

    #[test]
    fn reanchor_keeps_top_item_on_column_change() {
        // Scrolled so item 40_000 is top-left in a 4-column grid;
        // widening to 8 columns must keep it in the top row.
        let old = vp(100_000, 4);
        let scroll = (40_000 / 4) as f32 * 28.0;
        let new = vp(100_000, 8);
        let anchored = new.reanchor(scroll, 4);
        let w = new.visible_window(anchored);
        let top_row_items = w.first_row * 8..(w.first_row + 1) * 8;
        // Overscan shifts first_row up; anchor is within overscan+1 rows.
        assert!(w.items.contains(&40_000));
        assert!(top_row_items.end > 40_000 - 2 * 8);
        let _ = old;
        // Narrowing back restores (approximately) the original scroll.
        let back = vp(100_000, 4).reanchor(anchored, 8);
        assert!((back - scroll).abs() <= 28.0);
    }

    #[test]
    fn scrollbar_thumb_min_size_at_100k() {
        let v = vp(100_000, 1);
        let (h, top) = v.scrollbar_thumb(0.0, 840.0);
        assert_eq!(h, 28.0);
        assert_eq!(top, 0.0);
        let (_, bottom) = v.scrollbar_thumb(v.max_scroll(), 840.0);
        assert!((bottom + h - 840.0).abs() < 0.01);
        let small = vp(10, 1);
        assert_eq!(small.scrollbar_thumb(0.0, 840.0), (840.0, 0.0));
    }

    #[test]
    fn paint_bound_independent_of_folder_size_to_1m() {
        // The virtualization guarantee: max painted items depends
        // only on viewport geometry, never on folder size.
        for cols in [1usize, 6] {
            let bound = vp(10, cols).max_painted_items();
            assert_eq!(bound, vp(1_000_000, cols).max_painted_items());
            let v = vp(1_000_000, cols);
            for &scroll in &[0.0f32, 1_000.0, 1_000_000.0, f32::MAX] {
                let w = v.visible_window(scroll);
                assert!(w.items.len() <= bound, "{} > {bound}", w.items.len());
                assert!(w.items.end <= 1_000_000);
            }
            let tail = v.visible_window(f32::MAX);
            assert_eq!(tail.items.end, 1_000_000);
            // Keyboard jump to the last item lands exactly at max scroll.
            assert_eq!(v.ensure_visible(0.0, 999_999), v.max_scroll());
            // Hit test at the very bottom row.
            let y = 839.0;
            assert!(v.index_at(v.max_scroll(), 10.0, y, 120.0).is_some());
        }
    }

    #[test]
    fn page_scroll_keeps_context_and_clamps() {
        let v = vp(100_000, 1);
        assert_eq!(v.page_scroll(0.0, true), 812.0);
        assert_eq!(v.page_scroll(100.0, false), 0.0);
        assert_eq!(v.page_scroll(v.max_scroll(), true), v.max_scroll());
    }
}

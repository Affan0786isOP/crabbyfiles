//! Virtualized list math: only visible rows are materialized/rendered.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VirtualList {
    pub item_count: usize,
    pub row_height: f32,
    pub viewport_height: f32,
    pub scroll_offset: f32,
    /// Extra rows rendered above/below the viewport.
    pub overscan: usize,
}

impl VirtualList {
    pub fn new(item_count: usize, row_height: f32, viewport_height: f32) -> Self {
        Self {
            item_count,
            row_height,
            viewport_height,
            scroll_offset: 0.0,
            overscan: 2,
        }
    }

    pub fn total_height(&self) -> f32 {
        self.item_count as f32 * self.row_height
    }

    pub fn max_scroll(&self) -> f32 {
        (self.total_height() - self.viewport_height).max(0.0)
    }

    pub fn clamp_scroll(&mut self) {
        self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll());
    }

    pub fn scroll_by(&mut self, delta: f32) {
        self.scroll_offset += delta;
        self.clamp_scroll();
    }

    /// Range of item indices to render for the current scroll position.
    pub fn visible_range(&self) -> Range<usize> {
        if self.item_count == 0 || self.row_height <= 0.0 {
            return 0..0;
        }
        let first = (self.scroll_offset / self.row_height).floor() as usize;
        let visible = (self.viewport_height / self.row_height).ceil() as usize + 1;
        let start = first.saturating_sub(self.overscan).min(self.item_count);
        let end = (first + visible + self.overscan).min(self.item_count);
        start..end.max(start)
    }

    /// Y position (viewport space) of an item's top edge.
    pub fn item_y(&self, index: usize) -> f32 {
        index as f32 * self.row_height - self.scroll_offset
    }

    /// Scroll the minimum amount so `index` is fully visible.
    pub fn ensure_visible(&mut self, index: usize) {
        let top = index as f32 * self.row_height;
        let bottom = top + self.row_height;
        if top < self.scroll_offset {
            self.scroll_offset = top;
        } else if bottom > self.scroll_offset + self.viewport_height {
            self.scroll_offset = bottom - self.viewport_height;
        }
        self.clamp_scroll();
    }

    /// Item index at viewport y, if any.
    pub fn index_at(&self, y: f32) -> Option<usize> {
        if y < 0.0 || self.row_height <= 0.0 {
            return None;
        }
        let idx = ((y + self.scroll_offset) / self.row_height).floor() as usize;
        (idx < self.item_count).then_some(idx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_range_with_overscan() {
        let mut l = VirtualList::new(100_000, 36.0, 720.0);
        assert_eq!(l.visible_range(), 0..23);
        l.scroll_offset = 36.0 * 1000.0;
        assert_eq!(l.visible_range(), 998..1023);
        l.scroll_offset = l.max_scroll();
        let r = l.visible_range();
        assert_eq!(r.end, 100_000);
        assert!(r.start < r.end);
    }

    #[test]
    fn ensure_visible_and_index_at() {
        let mut l = VirtualList::new(100, 20.0, 200.0);
        l.ensure_visible(50);
        assert_eq!(l.scroll_offset, 51.0 * 20.0 - 200.0);
        assert_eq!(l.index_at(0.0), Some(41));
        l.ensure_visible(0);
        assert_eq!(l.scroll_offset, 0.0);
        assert_eq!(l.index_at(10_000.0), None);
    }

    #[test]
    fn empty_list() {
        let l = VirtualList::new(0, 36.0, 720.0);
        assert_eq!(l.visible_range(), 0..0);
        assert_eq!(l.max_scroll(), 0.0);
    }
}

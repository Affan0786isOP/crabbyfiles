//! Flex layout: row/column, gap, padding, flex-grow, fixed/intrinsic sizes.
//! Two passes: `measure` (bottom-up intrinsic size) and `arrange`
//! (top-down rect assignment).

use foundation::{Rect, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Edges {
    pub fn all(v: f32) -> Self {
        Self {
            left: v,
            top: v,
            right: v,
            bottom: v,
        }
    }
    pub fn horizontal(&self) -> f32 {
        self.left + self.right
    }
    pub fn vertical(&self) -> f32 {
        self.top + self.bottom
    }
}

/// A layout node. Leaves carry an intrinsic size; containers lay out children.
#[derive(Clone, Debug)]
pub struct LayoutNode {
    pub direction: Direction,
    pub gap: f32,
    pub padding: Edges,
    /// Share of leftover main-axis space; 0 = intrinsic/fixed size.
    pub flex_grow: f32,
    /// Explicit main/cross size overrides (None = auto).
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub intrinsic: Size,
    pub children: Vec<LayoutNode>,
    /// Assigned by `arrange`.
    pub rect: Rect,
}

impl LayoutNode {
    pub fn leaf(intrinsic: Size) -> Self {
        Self {
            direction: Direction::Row,
            gap: 0.0,
            padding: Edges::default(),
            flex_grow: 0.0,
            width: None,
            height: None,
            intrinsic,
            children: Vec::new(),
            rect: Rect::ZERO,
        }
    }

    pub fn container(direction: Direction, children: Vec<LayoutNode>) -> Self {
        Self {
            direction,
            children,
            ..Self::leaf(Size::ZERO)
        }
    }

    pub fn with_gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }
    pub fn with_padding(mut self, padding: Edges) -> Self {
        self.padding = padding;
        self
    }
    pub fn with_flex(mut self, grow: f32) -> Self {
        self.flex_grow = grow;
        self
    }
    pub fn with_size(mut self, width: f32, height: f32) -> Self {
        self.width = Some(width);
        self.height = Some(height);
        self
    }

    fn is_row(&self) -> bool {
        self.direction == Direction::Row
    }

    /// Intrinsic size given available space (used for flex children sizing).
    pub fn measure(&self) -> Size {
        if self.children.is_empty() {
            return Size::new(
                self.width.unwrap_or(self.intrinsic.width),
                self.height.unwrap_or(self.intrinsic.height),
            );
        }
        let mut main = 0.0f32;
        let mut cross = 0.0f32;
        for (i, child) in self.children.iter().enumerate() {
            let s = child.measure();
            let (cm, cc) = if self.is_row() {
                (s.width, s.height)
            } else {
                (s.height, s.width)
            };
            main += cm;
            if i > 0 {
                main += self.gap;
            }
            cross = cross.max(cc);
        }
        let size = if self.is_row() {
            Size::new(
                main + self.padding.horizontal(),
                cross + self.padding.vertical(),
            )
        } else {
            Size::new(
                cross + self.padding.horizontal(),
                main + self.padding.vertical(),
            )
        };
        Size::new(
            self.width.unwrap_or(size.width),
            self.height.unwrap_or(size.height),
        )
    }

    /// Assign rects to this node and descendants inside `rect`.
    pub fn arrange(&mut self, rect: Rect) {
        self.rect = rect;
        if self.children.is_empty() {
            return;
        }
        let inner = Rect::new(
            rect.x() + self.padding.left,
            rect.y() + self.padding.top,
            (rect.width() - self.padding.horizontal()).max(0.0),
            (rect.height() - self.padding.vertical()).max(0.0),
        );
        let row = self.is_row();
        let inner_main = if row { inner.width() } else { inner.height() };
        let gaps = self.gap * (self.children.len().saturating_sub(1)) as f32;
        let measured: Vec<Size> = self.children.iter().map(|c| c.measure()).collect();
        let fixed_main: f32 = self
            .children
            .iter()
            .zip(&measured)
            .filter(|(c, _)| c.flex_grow <= 0.0)
            .map(|(_, s)| if row { s.width } else { s.height })
            .sum();
        let total_grow: f32 = self.children.iter().map(|c| c.flex_grow.max(0.0)).sum();
        let leftover = (inner_main - gaps - fixed_main).max(0.0);

        let mut cursor = if row { inner.x() } else { inner.y() };
        for (child, size) in self.children.iter_mut().zip(&measured) {
            let main = if child.flex_grow > 0.0 && total_grow > 0.0 {
                leftover * child.flex_grow / total_grow
            } else if row {
                size.width
            } else {
                size.height
            };
            let child_rect = if row {
                Rect::new(
                    cursor,
                    inner.y(),
                    main,
                    child.height.unwrap_or(inner.height()),
                )
            } else {
                Rect::new(
                    inner.x(),
                    cursor,
                    child.width.unwrap_or(inner.width()),
                    main,
                )
            };
            child.arrange(child_rect);
            cursor += main + self.gap;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_gap_padding_flex() {
        let mut root = LayoutNode::container(
            Direction::Row,
            vec![
                LayoutNode::leaf(Size::new(100.0, 20.0)),
                LayoutNode::leaf(Size::new(50.0, 20.0)).with_flex(1.0),
                LayoutNode::leaf(Size::new(50.0, 20.0)).with_flex(1.0),
            ],
        )
        .with_gap(10.0)
        .with_padding(Edges::all(5.0));
        root.arrange(Rect::new(0.0, 0.0, 330.0, 40.0));
        // inner main = 320, gaps 20, fixed 100, leftover 200 -> 100 each
        assert_eq!(root.children[0].rect, Rect::new(5.0, 5.0, 100.0, 30.0));
        assert_eq!(root.children[1].rect.x(), 115.0);
        assert_eq!(root.children[1].rect.width(), 100.0);
        assert_eq!(root.children[2].rect.x(), 225.0);
    }

    #[test]
    fn column_measure_and_arrange() {
        let mut root = LayoutNode::container(
            Direction::Column,
            vec![
                LayoutNode::leaf(Size::new(80.0, 30.0)),
                LayoutNode::leaf(Size::new(60.0, 10.0)),
            ],
        )
        .with_gap(4.0);
        assert_eq!(root.measure(), Size::new(80.0, 44.0));
        root.arrange(Rect::new(0.0, 0.0, 200.0, 100.0));
        assert_eq!(root.children[1].rect.y(), 34.0);
        assert_eq!(root.children[1].rect.width(), 200.0); // cross stretches
    }

    #[test]
    fn nested() {
        let mut root = LayoutNode::container(
            Direction::Column,
            vec![
                LayoutNode::leaf(Size::new(0.0, 40.0)),
                LayoutNode::container(
                    Direction::Row,
                    vec![
                        LayoutNode::leaf(Size::new(200.0, 0.0)),
                        LayoutNode::leaf(Size::ZERO).with_flex(1.0),
                    ],
                )
                .with_flex(1.0),
            ],
        );
        root.arrange(Rect::new(0.0, 0.0, 1000.0, 600.0));
        let body = &root.children[1];
        assert_eq!(body.rect.height(), 560.0);
        assert_eq!(body.children[1].rect.width(), 800.0);
    }
}

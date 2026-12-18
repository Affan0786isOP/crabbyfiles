//! Responsive board geometry: turning the cell grid from
//! [`crate::model`] into pixels, and pointer positions back
//! into board operations.
//!
//! `model::Board::layout` packs widgets into cells and
//! `shell` reasons about focus order, but every surface that
//! draws the board (the Widgets window, a shell widgets
//! panel, a narrow sidebar) still needs the same answers:
//! how many columns fit this width, where exactly is each
//! card, which card is under the pointer, where would a
//! dragged card land, what size does a resize drag mean, and
//! how far can this board scroll. Re-deriving that per
//! surface is how hit areas drift away from drawn cards.
//! This module is the one geometry implementation; it is
//! pure data in / data out so it is testable without a
//! window.
//!
//! Hostile-input rules: every float entering here is
//! sanitised (NaN, infinities, negatives and absurd
//! magnitudes become bounded values), column counts are
//! clamped to `1..=MAX_BOARD_COLUMNS`, and no function
//! allocates in proportion to an unclamped caller value.
//! Nothing here invents widget data; it only positions the
//! widgets the board already has.

use crate::model::{Board, Placement, WidgetSize, MAX_BOARD_COLUMNS, MAX_WIDGETS};

/// Smallest cell edge (logical px) a board will use. Below
/// this a card cannot carry a title plus one line of
/// content, so narrow surfaces scroll instead of shrinking
/// cards into illegibility.
pub const MIN_CELL_PX: f32 = 96.0;
/// Largest cell edge; very wide monitors get more columns
/// (up to the caller's cap), not gigantic cards.
pub const MAX_CELL_PX: f32 = 320.0;
/// Default gap between cards, logical px.
pub const DEFAULT_GAP_PX: f32 = 12.0;
/// Default board padding, logical px.
pub const DEFAULT_PAD_PX: f32 = 16.0;
/// Pointer grab zone (logical px) at a card's bottom-right
/// corner that means "resize" rather than "drag".
pub const RESIZE_GRAB_PX: f32 = 18.0;
/// Any coordinate or extent beyond this is treated as
/// hostile/buggy input and clamped. Far above any real
/// display, far below f32 precision trouble.
pub const MAX_COORD_PX: f32 = 1_000_000.0;

/// Sanitise one incoming float: non-finite becomes
/// `fallback`, finite values clamp to `0..=MAX_COORD_PX`.
pub fn sane_px(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, MAX_COORD_PX)
    } else {
        fallback.clamp(0.0, MAX_COORD_PX)
    }
}

/// Sanitise a possibly-negative coordinate (pointer
/// positions may legitimately be slightly off-board).
pub fn sane_coord(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-MAX_COORD_PX, MAX_COORD_PX)
    } else {
        0.0
    }
}

/// Layout inputs for one board surface. Construct with
/// [`BoardGeometry::new`] (sanitising) rather than struct
/// literals so invariants hold.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardGeometry {
    /// Viewport width available to the board, logical px.
    pub viewport_w: f32,
    /// Viewport height, logical px (0 = unbounded height,
    /// e.g. a page that grows; scroll metrics then report
    /// "no scrolling needed").
    pub viewport_h: f32,
    /// Gap between cards, logical px.
    pub gap: f32,
    /// Padding around the grid, logical px.
    pub pad: f32,
    /// Preferred cell edge; columns are chosen so the real
    /// cell edge lands near this within the min/max bounds.
    pub target_cell: f32,
    /// Hard column cap for this surface (a sidebar may cap
    /// at 2 even when wider). Clamped to the board maximum.
    pub max_columns: usize,
    /// Hard column floor (the full window keeps at least the
    /// classic 4 when it can; a tiny panel may floor at 1).
    pub min_columns: usize,
}

impl BoardGeometry {
    pub fn new(viewport_w: f32, viewport_h: f32) -> Self {
        BoardGeometry {
            viewport_w: sane_px(viewport_w, 0.0),
            viewport_h: sane_px(viewport_h, 0.0),
            gap: DEFAULT_GAP_PX,
            pad: DEFAULT_PAD_PX,
            target_cell: 180.0,
            max_columns: MAX_BOARD_COLUMNS,
            min_columns: 1,
        }
        .sanitised()
    }

    /// Re-apply every invariant. Public so callers that
    /// tweak fields directly can restore them in one call.
    pub fn sanitised(mut self) -> Self {
        self.viewport_w = sane_px(self.viewport_w, 0.0);
        self.viewport_h = sane_px(self.viewport_h, 0.0);
        self.gap = sane_px(self.gap, DEFAULT_GAP_PX).min(64.0);
        self.pad = sane_px(self.pad, DEFAULT_PAD_PX).min(128.0);
        self.target_cell = if self.target_cell.is_finite() {
            self.target_cell.clamp(MIN_CELL_PX, MAX_CELL_PX)
        } else {
            180.0
        };
        self.max_columns = self.max_columns.clamp(1, MAX_BOARD_COLUMNS);
        self.min_columns = self.min_columns.clamp(1, self.max_columns);
        self
    }

    /// Width inside the padding, never negative.
    pub fn inner_w(&self) -> f32 {
        (self.viewport_w - 2.0 * self.pad).max(0.0)
    }

    /// Column count for this viewport: as many target-sized
    /// cells as fit, bounded by the surface's floor/cap and
    /// by the minimum legible cell. A zero-width viewport
    /// still yields `min_columns` so layout stays defined
    /// (cards will overflow and the surface can scroll).
    pub fn columns(&self) -> usize {
        let inner = self.inner_w();
        if inner <= 0.0 {
            return self.min_columns;
        }
        // Columns that fit at the minimum cell size.
        let fit_min = ((inner + self.gap) / (MIN_CELL_PX + self.gap)).floor();
        // Columns that fit at the target cell size.
        let fit_target = ((inner + self.gap) / (self.target_cell + self.gap)).floor();
        let mut cols = fit_target.max(1.0);
        // Never choose so many columns that cells drop below
        // the legible minimum, unless even one column does.
        if fit_min >= 1.0 {
            cols = cols.min(fit_min);
        }
        (cols as usize).clamp(self.min_columns, self.max_columns)
    }

    /// Real cell edge for the chosen column count: the inner
    /// width divided evenly, clamped so a very wide surface
    /// with a low column cap leaves trailing space instead
    /// of stretching cards, and a too-narrow surface keeps
    /// legible cards that overflow.
    pub fn cell_px(&self) -> f32 {
        let cols = self.columns() as f32;
        let inner = self.inner_w();
        if inner <= 0.0 {
            return self.target_cell;
        }
        let raw = (inner - self.gap * (cols - 1.0)) / cols;
        raw.clamp(MIN_CELL_PX, MAX_CELL_PX)
    }

    /// Pixel rectangle of one placement. Spans are clamped
    /// to at least 1 and to the board maxima, so a corrupt
    /// placement cannot produce an absurd rectangle.
    pub fn rect_for(&self, placement: &Placement) -> CardRect {
        let cell = self.cell_px();
        let col = placement.col.min(MAX_BOARD_COLUMNS);
        let row = placement.row.min(MAX_WIDGETS * 4);
        let col_span = placement.col_span.clamp(1, MAX_BOARD_COLUMNS);
        let row_span = placement.row_span.clamp(1, MAX_WIDGETS);
        CardRect {
            id: placement.id,
            x: self.pad + col as f32 * (cell + self.gap),
            y: self.pad + row as f32 * (cell + self.gap),
            w: col_span as f32 * cell + (col_span - 1) as f32 * self.gap,
            h: row_span as f32 * cell + (row_span - 1) as f32 * self.gap,
        }
    }

    /// Rectangles for the whole board at this geometry, in
    /// board order.
    pub fn rects(&self, board: &Board) -> Vec<CardRect> {
        board
            .layout(self.columns())
            .iter()
            .map(|p| self.rect_for(p))
            .collect()
    }

    /// Total content height (grid + padding) for `rows`
    /// grid rows. Zero rows is just the padding.
    pub fn content_h(&self, rows: usize) -> f32 {
        let rows = rows.min(MAX_WIDGETS * 4);
        if rows == 0 {
            return 2.0 * self.pad;
        }
        let cell = self.cell_px();
        2.0 * self.pad + rows as f32 * cell + (rows - 1) as f32 * self.gap
    }

    /// Total content width for the chosen column count.
    /// May exceed the viewport when cells hit the legible
    /// minimum on a narrow surface; that is the signal to
    /// offer horizontal scrolling rather than shrink cards.
    pub fn content_w(&self) -> f32 {
        let cols = self.columns();
        let cell = self.cell_px();
        2.0 * self.pad + cols as f32 * cell + (cols - 1) as f32 * self.gap
    }

    /// Scroll metrics for a board: how far the surface can
    /// scroll and whether it needs to at all.
    pub fn scroll_metrics(&self, board: &Board) -> ScrollMetrics {
        let rows = board.layout_rows(self.columns());
        let content_h = self.content_h(rows);
        let content_w = self.content_w();
        let max_scroll_y = if self.viewport_h > 0.0 {
            (content_h - self.viewport_h).max(0.0)
        } else {
            0.0
        };
        let max_scroll_x = (content_w - self.viewport_w).max(0.0);
        ScrollMetrics {
            rows,
            columns: self.columns(),
            content_w,
            content_h,
            max_scroll_x,
            max_scroll_y,
            needs_scroll_x: max_scroll_x > 0.5,
            needs_scroll_y: max_scroll_y > 0.5,
        }
    }

    /// Clamp a proposed scroll offset into the legal range
    /// for this board. Non-finite offsets become 0 (top),
    /// never a jump to the end.
    pub fn clamp_scroll(&self, board: &Board, x: f32, y: f32) -> (f32, f32) {
        let m = self.scroll_metrics(board);
        (
            sane_px(x, 0.0).min(m.max_scroll_x),
            sane_px(y, 0.0).min(m.max_scroll_y),
        )
    }
}

/// One card's pixel rectangle (logical px, board origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardRect {
    pub id: u64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl CardRect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    /// Half-open containment: a point exactly on the right
    /// or bottom edge belongs to the gap/next card, so
    /// adjacent cards never both claim a click.
    pub fn contains(&self, px: f32, py: f32) -> bool {
        let px = sane_coord(px);
        let py = sane_coord(py);
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    /// True when the point is in the bottom-right resize
    /// grab zone. The zone shrinks on tiny cards so it can
    /// never cover more than half the card.
    pub fn in_resize_zone(&self, px: f32, py: f32) -> bool {
        if !self.contains(px, py) {
            return false;
        }
        let zone = RESIZE_GRAB_PX.min(self.w / 2.0).min(self.h / 2.0);
        sane_coord(px) >= self.right() - zone && sane_coord(py) >= self.bottom() - zone
    }
    pub fn overlaps(&self, other: &CardRect) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
}

/// Scroll extents for one board surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollMetrics {
    pub rows: usize,
    pub columns: usize,
    pub content_w: f32,
    pub content_h: f32,
    pub max_scroll_x: f32,
    pub max_scroll_y: f32,
    pub needs_scroll_x: bool,
    pub needs_scroll_y: bool,
}

/// What a pointer press on the board means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerHit {
    /// On a card body: select / begin drag.
    Card(u64),
    /// On a card's resize corner.
    Resize(u64),
    /// On padding or a gap: deselect / nothing.
    Empty,
}

/// Hit-test a pointer position against laid-out cards.
/// Later cards win on overlap (board order is paint order),
/// matching what the user sees on top.
pub fn hit_test(rects: &[CardRect], px: f32, py: f32) -> PointerHit {
    for rect in rects.iter().rev() {
        if rect.in_resize_zone(px, py) {
            return PointerHit::Resize(rect.id);
        }
        if rect.contains(px, py) {
            return PointerHit::Card(rect.id);
        }
    }
    PointerHit::Empty
}

/// Where a dragged card would land, as a board-order index
/// suitable for `Board::move_to`, given the pointer
/// position. The rule is reading order over card centres:
/// the insertion point is before the first card whose
/// centre is after the pointer in row-major order. The
/// dragged card itself is excluded, so dragging in place
/// reports its own index (a no-op move), and dragging past
/// the last card reports the final index.
pub fn drag_insertion_index(rects: &[CardRect], dragged_id: u64, px: f32, py: f32) -> usize {
    let px = sane_coord(px);
    let py = sane_coord(py);
    let mut index = 0usize;
    for rect in rects {
        if rect.id == dragged_id {
            continue;
        }
        let (cx, cy) = rect.center();
        // Row-major centre comparison with a half-card row
        // tolerance: pointers in the same visual row compare
        // by x, pointers clearly below compare by row.
        let row_tol = rect.h / 2.0;
        let pointer_before = if py < cy - row_tol {
            true
        } else if py > cy + row_tol {
            false
        } else {
            px < cx
        };
        if pointer_before {
            return index;
        }
        index += 1;
    }
    index
}

/// Snap a resize drag to a widget size. `drag_w`/`drag_h`
/// are the pointer's offset from the card's top-left (the
/// proposed new extent). The nearest span in cells wins,
/// then the nearest real `WidgetSize` by span distance;
/// ties prefer the larger size when growing, the smaller
/// when shrinking, so the gesture feels responsive in the
/// direction of travel.
pub fn size_for_drag(geometry: &BoardGeometry, drag_w: f32, drag_h: f32) -> WidgetSize {
    let cell = geometry.cell_px() + geometry.gap;
    let want_cols = ((sane_px(drag_w, 0.0) + geometry.gap) / cell)
        .round()
        .clamp(1.0, MAX_BOARD_COLUMNS as f32) as i64;
    let want_rows = ((sane_px(drag_h, 0.0) + geometry.gap) / cell)
        .round()
        .clamp(1.0, MAX_WIDGETS as f32) as i64;
    let mut best = WidgetSize::Small;
    let mut best_score = i64::MAX;
    for size in WidgetSize::ALL {
        let (cs, rs) = size.span();
        let score = (cs as i64 - want_cols).abs() * 2 + (rs as i64 - want_rows).abs() * 3;
        // Strictly-less keeps the earlier (smaller) size on
        // ties when shrinking; the growing check below
        // flips exact ties upward.
        if score < best_score || (score == best_score && want_cols > 1 && cs > best.span().0) {
            best = size;
            best_score = score;
        }
    }
    best
}

/// Direction for geometric neighbour lookup (keyboard move
/// of a card, not focus: focus lives in `shell`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridDirection {
    Left,
    Right,
    Up,
    Down,
}

/// The widget geometrically adjacent to `id` in `direction`
/// on the packed grid, if any. Adjacency is by cell
/// overlap: the neighbour must share the row band (for
/// left/right) or column band (for up/down) and be the
/// nearest such card. Returns `None` at board edges and
/// for unknown ids; never wraps, because moving a card
/// past an edge should be a no-op, not a teleport.
pub fn geometric_neighbour(
    board: &Board,
    columns: usize,
    id: u64,
    direction: GridDirection,
) -> Option<u64> {
    let placements = board.layout(columns);
    let me = placements.iter().find(|p| p.id == id)?;
    let mut best: Option<(usize, u64)> = None;
    for p in &placements {
        if p.id == id {
            continue;
        }
        let (distance, aligned) = match direction {
            GridDirection::Left => (
                me.col.checked_sub(p.col + p.col_span),
                bands_overlap(me.row, me.row_span, p.row, p.row_span),
            ),
            GridDirection::Right => (
                p.col.checked_sub(me.col + me.col_span),
                bands_overlap(me.row, me.row_span, p.row, p.row_span),
            ),
            GridDirection::Up => (
                me.row.checked_sub(p.row + p.row_span),
                bands_overlap(me.col, me.col_span, p.col, p.col_span),
            ),
            GridDirection::Down => (
                p.row.checked_sub(me.row + me.row_span),
                bands_overlap(me.col, me.col_span, p.col, p.col_span),
            ),
        };
        if let (Some(d), true) = (distance, aligned) {
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, p.id));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn bands_overlap(a_start: usize, a_span: usize, b_start: usize, b_span: usize) -> bool {
    a_start < b_start + b_span && b_start < a_start + a_span
}

/// Empty-cell analysis of a packed board: how much of the
/// bounding grid is holes, and where the largest hole run
/// is. Surfaces use this to decide whether to suggest
/// compaction or a different column count; it is a report,
/// never an automatic rearrangement (the user's order is
/// theirs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoleReport {
    pub columns: usize,
    pub rows: usize,
    pub occupied_cells: usize,
    pub hole_cells: usize,
    /// Longest run of consecutive empty cells in one row.
    pub largest_hole_run: usize,
    /// Row containing that run, if any hole exists.
    pub largest_hole_row: Option<usize>,
}

impl HoleReport {
    /// Occupied share of the bounding grid, 0..=100.
    /// An empty board reports 100 (nothing wasted).
    pub fn utilisation_percent(&self) -> u32 {
        let total = self.occupied_cells + self.hole_cells;
        if total == 0 {
            return 100;
        }
        (self.occupied_cells * 100 / total) as u32
    }
}

pub fn hole_report(board: &Board, columns: usize) -> HoleReport {
    let columns = columns.clamp(1, MAX_BOARD_COLUMNS);
    let placements = board.layout(columns);
    let rows = placements
        .iter()
        .map(|p| p.row + p.row_span)
        .max()
        .unwrap_or(0)
        .min(MAX_WIDGETS * 4);
    let mut grid = vec![vec![false; columns]; rows];
    let mut occupied = 0usize;
    for p in &placements {
        for row_cells in grid
            .iter_mut()
            .skip(p.row)
            .take(p.row_span.min(rows.saturating_sub(p.row)))
        {
            for cell in row_cells
                .iter_mut()
                .skip(p.col)
                .take(p.col_span.min(columns.saturating_sub(p.col)))
            {
                if !*cell {
                    *cell = true;
                    occupied += 1;
                }
            }
        }
    }
    let mut largest_run = 0usize;
    let mut largest_row = None;
    for (r, row) in grid.iter().enumerate() {
        let mut run = 0usize;
        for cell in row {
            if *cell {
                run = 0;
            } else {
                run += 1;
                if run > largest_run {
                    largest_run = run;
                    largest_row = Some(r);
                }
            }
        }
    }
    HoleReport {
        columns,
        rows,
        occupied_cells: occupied,
        hole_cells: rows * columns - occupied,
        largest_hole_run: largest_run,
        largest_hole_row: largest_row,
    }
}

/// Pick the column count in `min..=max` that packs this
/// board with the fewest hole cells, preferring counts
/// closer to `preferred` on ties. Used when a surface is
/// resized: staying near the previous count avoids cards
/// jumping around for a one-cell gain. Bounded search;
/// hostile bounds are clamped.
pub fn best_columns(board: &Board, min: usize, max: usize, preferred: usize) -> usize {
    let lo = min.clamp(1, MAX_BOARD_COLUMNS);
    let hi = max.clamp(lo, MAX_BOARD_COLUMNS);
    let pref = preferred.clamp(lo, hi);
    let mut best = pref;
    let mut best_key = (usize::MAX, usize::MAX);
    for cols in lo..=hi {
        let report = hole_report(board, cols);
        // Primary: holes. Secondary: distance from preferred.
        let key = (report.hole_cells, cols.abs_diff(pref));
        if key < best_key {
            best_key = key;
            best = cols;
        }
    }
    best
}

/// Whether two geometry configurations would produce the
/// same visible layout (same columns and near-identical
/// cell size). Resize handlers use this to skip relayout
/// churn during a window drag.
pub fn layout_equivalent(a: &BoardGeometry, b: &BoardGeometry) -> bool {
    a.columns() == b.columns() && (a.cell_px() - b.cell_px()).abs() < 0.5 && a.gap == b.gap
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WidgetKind;

    fn board_of(kinds: &[WidgetKind]) -> Board {
        let mut board = Board::new();
        for kind in kinds {
            board.add(*kind).unwrap();
        }
        board
    }

    #[test]
    fn sane_px_bounds_hostile_floats() {
        assert_eq!(sane_px(f32::NAN, 10.0), 10.0);
        assert_eq!(sane_px(f32::INFINITY, 10.0), 10.0);
        assert_eq!(sane_px(-50.0, 10.0), 0.0);
        assert_eq!(sane_px(1e30, 10.0), MAX_COORD_PX);
        assert_eq!(sane_coord(f32::NAN), 0.0);
        assert_eq!(sane_coord(-5.0), -5.0);
    }

    #[test]
    fn columns_grow_with_width_and_respect_caps() {
        let narrow = BoardGeometry::new(320.0, 600.0);
        let wide = BoardGeometry::new(1600.0, 900.0);
        assert!(wide.columns() > narrow.columns());
        let mut capped = BoardGeometry::new(4000.0, 900.0);
        capped.max_columns = 4;
        assert_eq!(capped.sanitised().columns(), 4);
        let mut floored = BoardGeometry::new(200.0, 600.0);
        floored.min_columns = 4;
        assert_eq!(floored.sanitised().columns(), 4);
    }

    #[test]
    fn zero_and_hostile_viewports_stay_defined() {
        for w in [0.0, -10.0, f32::NAN, f32::INFINITY] {
            let g = BoardGeometry::new(w, f32::NAN);
            assert!(g.columns() >= 1);
            assert!(g.cell_px() >= MIN_CELL_PX);
            assert!(g.content_w().is_finite());
        }
    }

    #[test]
    fn cell_never_below_legible_minimum() {
        // Inner width 68px is below the legible minimum.
        let g = BoardGeometry::new(100.0, 600.0);
        assert_eq!(g.cell_px(), MIN_CELL_PX);
        // Content wider than viewport => horizontal scroll.
        let board = board_of(&[WidgetKind::Clock]);
        assert!(g.scroll_metrics(&board).needs_scroll_x);
    }

    #[test]
    fn rects_do_not_overlap_and_match_spans() {
        let board = Board::starter();
        let mut g = BoardGeometry::new(900.0, 900.0);
        g.max_columns = 4;
        let g = g.sanitised();
        let rects = g.rects(&board);
        assert_eq!(rects.len(), board.widgets.len());
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(!a.overlaps(b), "rects {a:?} and {b:?} overlap");
            }
        }
        // Clock is Large (2x2): twice the cell plus a gap.
        let clock = rects[0];
        assert!((clock.w - (2.0 * g.cell_px() + g.gap)).abs() < 0.01);
        assert!((clock.h - clock.w).abs() < 0.01);
    }

    #[test]
    fn hit_test_card_resize_and_empty() {
        let board = board_of(&[WidgetKind::Battery, WidgetKind::Network]);
        let g = BoardGeometry::new(500.0, 500.0);
        let rects = g.rects(&board);
        let first = rects[0];
        let (cx, cy) = first.center();
        assert_eq!(hit_test(&rects, cx, cy), PointerHit::Card(first.id));
        assert_eq!(
            hit_test(&rects, first.right() - 2.0, first.bottom() - 2.0),
            PointerHit::Resize(first.id)
        );
        assert_eq!(hit_test(&rects, 1.0, 1.0), PointerHit::Empty);
        assert_eq!(hit_test(&rects, f32::NAN, f32::NAN), PointerHit::Empty);
        // Right edge is half-open: belongs to the gap.
        assert_ne!(
            hit_test(&rects, first.right(), cy),
            PointerHit::Card(first.id)
        );
    }

    #[test]
    fn drag_insertion_reading_order() {
        let board = board_of(&[
            WidgetKind::Battery,
            WidgetKind::Network,
            WidgetKind::Battery,
        ]);
        let mut g = BoardGeometry::new(900.0, 500.0);
        g.max_columns = 4;
        let rects = g.sanitised().rects(&board);
        let dragged = rects[2].id;
        // Before everything.
        assert_eq!(drag_insertion_index(&rects, dragged, 0.0, 0.0), 0);
        // Past everything: last index.
        assert_eq!(
            drag_insertion_index(&rects, dragged, 100_000.0, 100_000.0),
            2
        );
        // Hostile pointer still yields a legal index.
        let idx = drag_insertion_index(&rects, dragged, f32::NAN, f32::INFINITY);
        assert!(idx <= 2);
    }

    #[test]
    fn size_for_drag_snaps_to_real_sizes() {
        let g = BoardGeometry::new(900.0, 900.0);
        let cell = g.cell_px() + g.gap;
        assert_eq!(size_for_drag(&g, cell * 0.6, cell * 0.6), WidgetSize::Small);
        assert_eq!(
            size_for_drag(&g, cell * 2.0, cell * 0.6),
            WidgetSize::Medium
        );
        assert_eq!(size_for_drag(&g, cell * 2.0, cell * 2.0), WidgetSize::Large);
        assert_eq!(size_for_drag(&g, cell * 4.0, cell * 0.6), WidgetSize::Wide);
        assert_eq!(size_for_drag(&g, f32::NAN, -5.0), WidgetSize::Small);
    }

    #[test]
    fn geometric_neighbour_edges_do_not_wrap() {
        let board = Board::starter();
        let placements = board.layout(4);
        let first = placements[0].id;
        assert_eq!(
            geometric_neighbour(&board, 4, first, GridDirection::Left),
            None
        );
        assert_eq!(
            geometric_neighbour(&board, 4, first, GridDirection::Up),
            None
        );
        assert!(geometric_neighbour(&board, 4, first, GridDirection::Right).is_some());
        assert!(geometric_neighbour(&board, 4, first, GridDirection::Down).is_some());
        assert_eq!(
            geometric_neighbour(&board, 4, 999_999, GridDirection::Right),
            None
        );
    }

    #[test]
    fn hole_report_counts_empty_cells() {
        let empty = Board::new();
        let report = hole_report(&empty, 4);
        assert_eq!(report.hole_cells, 0);
        assert_eq!(report.utilisation_percent(), 100);
        // One Small widget in 4 columns: 1 occupied, 3 holes.
        let board = board_of(&[WidgetKind::Battery]);
        let report = hole_report(&board, 4);
        assert_eq!(report.occupied_cells, 1);
        assert_eq!(report.hole_cells, 3);
        assert_eq!(report.largest_hole_run, 3);
        assert_eq!(report.largest_hole_row, Some(0));
        // Hostile column count is clamped, not allocated.
        assert_eq!(hole_report(&board, usize::MAX).columns, MAX_BOARD_COLUMNS);
    }

    #[test]
    fn best_columns_prefers_few_holes_then_preferred() {
        // Four Small widgets pack perfectly at 4 or 2 columns.
        let board = board_of(&[WidgetKind::Battery; 4]);
        assert_eq!(best_columns(&board, 1, 8, 4), 4);
        assert_eq!(best_columns(&board, 1, 8, 2), 2);
        // Bounds are clamped and ordered.
        let cols = best_columns(&board, usize::MAX, 0, usize::MAX);
        assert!((1..=MAX_BOARD_COLUMNS).contains(&cols));
    }

    #[test]
    fn scroll_clamp_and_metrics() {
        let board = Board::starter();
        let mut g = BoardGeometry::new(500.0, 300.0);
        g.max_columns = 2;
        let g = g.sanitised();
        let m = g.scroll_metrics(&board);
        assert!(m.needs_scroll_y);
        let (x, y) = g.clamp_scroll(&board, f32::NAN, 1e9);
        assert_eq!(x, 0.0);
        assert_eq!(y, m.max_scroll_y);
        // Unbounded height never needs vertical scrolling.
        let tall = BoardGeometry::new(500.0, 0.0);
        assert!(!tall.scroll_metrics(&board).needs_scroll_y);
    }

    #[test]
    fn layout_equivalent_detects_noop_resizes() {
        let a = BoardGeometry::new(900.0, 700.0);
        let b = BoardGeometry::new(901.0, 700.0);
        assert!(layout_equivalent(&a, &b));
        let c = BoardGeometry::new(400.0, 700.0);
        assert!(!layout_equivalent(&a, &c));
    }
}

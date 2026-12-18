//! Browser Leap-16: tab-strip layout, drag-to-group, and RTL
//! mirroring -- the pure model behind the shell strip.
//!
//! Three owed surfaces from GAPS.md close here as one bundle:
//!
//! - **Narrow windows**: [`plan_strip`] shrinks tabs and group
//!   chips in stages (full -> compact chips -> compact tabs ->
//!   count-only chips -> icon-only tabs) so the strip, the
//!   new-tab button, and (when it fits) the caption always fit
//!   the window instead of pushing controls off-window. The
//!   caption is the first thing dropped, never a tab.
//! - **Drag-to-group**: [`TabDrag`] is the pointer state
//!   machine (press, threshold, hover target, drop/cancel).
//!   Dropping on a group chip -- or the middle of a grouped
//!   tab -- joins that group; dropping on a tab edge reorders;
//!   dropping on the new-tab button moves the tab to the end
//!   and out of its group. Pinned tabs never drag and never
//!   accept a drop in front of them. [`apply_drop`] performs
//!   the outcome on a [`Session`]; dragging a grouped tab out
//!   of its group's range ungroups it, dragging inside the
//!   range keeps membership. [`move_tab_keyboard`] is the
//!   non-pointer equivalent (Ctrl+Shift+Left/Right in the
//!   shell) with the same pinned/group rules.
//! - **RTL chrome**: [`mirror_x`] / [`StripRect::mirrored`]
//!   map logical (leading-edge) geometry to physical pixels.
//!   The shell lays the tab strip, toolbar, bookmarks bar,
//!   menu, omnibox and status bar out logically and mirrors
//!   them for RTL locales, so Arabic chrome reads
//!   right-to-left instead of only reversing Tab order.
//!   Page content is never mirrored.
//!
//! No rendering or platform types here: geometry is plain
//! `f32` rects the shell converts, so every rule is unit
//! tested offline.

use crate::session::Session;

/// Pointer travel (px) before a tab press becomes a drag, so
/// a plain click still just activates the tab.
pub const DRAG_THRESHOLD_PX: f32 = 6.0;
/// Widest a tab grows when the strip has room to spare.
pub const TAB_MAX_W: f32 = 228.0;
/// Narrowest tab before the planner starts squeezing harder
/// (icon-only tabs can go below this only under overflow).
pub const TAB_MIN_W: f32 = 56.0;
/// Pinned tabs are icon-only squares.
pub const PINNED_W: f32 = 46.0;
/// Widest group chip (label truncated inside it).
pub const CHIP_MAX_W: f32 = 196.0;
/// Count-only chip: member count plus the edit zone.
pub const CHIP_COUNT_W: f32 = 64.0;
/// Gap between strip cells.
pub const CELL_GAP: f32 = 6.0;
/// Leading reserve for the crab mark.
pub const LEADING_W: f32 = 52.0;
/// Reserve for the new-tab button plus its gap.
pub const NEW_TAB_W: f32 = 42.0;
/// Reserve for the "Crabby Browser - N tabs" caption when shown.
pub const CAPTION_W: f32 = 248.0;

/// How much of a group chip's label the strip can afford.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipMode {
    /// Full label (truncated only by the chip cap).
    Full,
    /// Shortened label; edit zone still present.
    Compact,
    /// Member count only; the name lives in the a11y label,
    /// the editor, and the status line.
    CountOnly,
}

/// How much of a tab the strip can afford.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabMode {
    /// Favicon, title, close button.
    Full,
    /// Favicon, short title, close button.
    Compact,
    /// Favicon and close button only; title in a11y/status.
    IconOnly,
}

/// One strip cell the planner sizes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StripCellInput {
    Pinned,
    Tab,
    Chip {
        /// Measured label width at the chip font size.
        label_w: f32,
        members: usize,
    },
}

impl StripCellInput {
    fn desired_w(self) -> f32 {
        match self {
            StripCellInput::Pinned => PINNED_W,
            StripCellInput::Tab => TAB_MAX_W,
            StripCellInput::Chip { label_w, .. } => {
                let label = if label_w.is_finite() {
                    label_w.clamp(0.0, 140.0)
                } else {
                    0.0
                };
                (label + 56.0).clamp(72.0, CHIP_MAX_W)
            }
        }
    }
}

/// The planner's answer: one width per input cell, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct StripPlan {
    pub widths: Vec<f32>,
    pub chip_mode: ChipMode,
    pub tab_mode: TabMode,
    /// False when the window is too narrow for the caption;
    /// the shell hides it rather than squeezing tabs for it.
    pub caption_visible: bool,
    /// True only when even minimum cells cannot fit and the
    /// planner squeezed below the usual floors. The strip
    /// still fits; cells are just very small.
    pub overflow: bool,
}

impl StripPlan {
    /// Total strip width: leading mark, cells, gaps, new-tab
    /// button, and the caption reserve when visible.
    pub fn total_w(&self) -> f32 {
        LEADING_W
            + self.widths.iter().sum::<f32>()
            + CELL_GAP * self.widths.len() as f32
            + NEW_TAB_W
            + if self.caption_visible {
                CAPTION_W
            } else {
                12.0
            }
    }
}

/// Shrink every cell matching `pick` proportionally toward
/// `floor` until `total` fits `avail` or all are at the floor.
/// Returns the new total.
fn shrink_toward(
    widths: &mut [f32],
    cells: &[StripCellInput],
    avail: f32,
    floor: f32,
    pick: fn(&StripCellInput) -> bool,
) -> f32 {
    let mut total: f32 = widths.iter().sum();
    if total <= avail {
        return total;
    }
    let room: f32 = widths
        .iter()
        .zip(cells)
        .filter(|(_, c)| pick(c))
        .map(|(w, _)| (w - floor).max(0.0))
        .sum();
    if room <= 0.0 {
        return total;
    }
    let cut = (total - avail).min(room);
    for (w, c) in widths.iter_mut().zip(cells) {
        if pick(c) && *w > floor {
            let share = cut * (*w - floor) / room;
            *w = (*w - share).max(floor);
        }
    }
    total = widths.iter().sum();
    total
}

fn is_tab(c: &StripCellInput) -> bool {
    matches!(c, StripCellInput::Tab)
}
fn is_chip(c: &StripCellInput) -> bool {
    matches!(c, StripCellInput::Chip { .. })
}
fn is_pinned(c: &StripCellInput) -> bool {
    matches!(c, StripCellInput::Pinned)
}

/// Plan strip cell widths for a window `window_w` px wide.
///
/// Shrink order is deliberate: tabs give up title room first,
/// then chips shorten, then tabs go compact, chips go
/// count-only, and only then do tabs become icon-only -- a
/// group name is worth more than a long tab title, and a tab
/// title is worth more than the caption (dropped below
/// 980px). The result always fits the window: under extreme
/// pressure cells squeeze below their floors and `overflow`
/// is set, rather than the new-tab button leaving the window.
pub fn plan_strip(window_w: f32, cells: &[StripCellInput]) -> StripPlan {
    let window_w = if window_w.is_finite() {
        window_w.clamp(320.0, 10_000.0)
    } else {
        1280.0
    };
    let caption_visible = window_w >= 980.0;
    let reserve = LEADING_W
        + NEW_TAB_W
        + CELL_GAP * cells.len() as f32
        + if caption_visible { CAPTION_W } else { 12.0 };
    let avail = (window_w - reserve).max(0.0);
    let mut widths: Vec<f32> = cells.iter().map(|c| c.desired_w()).collect();
    let total: f32 = widths.iter().sum();
    if total <= avail {
        // Room to spare: tabs already at their cap, nothing
        // stretches past it (matches the pre-Leap-16 strip).
        return StripPlan {
            widths,
            chip_mode: ChipMode::Full,
            tab_mode: TabMode::Full,
            caption_visible,
            overflow: false,
        };
    }
    // Stage 1: tabs down to a still-readable 132px.
    shrink_toward(&mut widths, cells, avail, 132.0, is_tab);
    // Stage 2: chips compact (label truncates, edit zone stays).
    shrink_toward(&mut widths, cells, avail, 112.0, is_chip);
    // Stage 3: tabs compact (short title + close).
    shrink_toward(&mut widths, cells, avail, 84.0, is_tab);
    // Stage 4: chips count-only.
    shrink_toward(&mut widths, cells, avail, CHIP_COUNT_W, is_chip);
    // Stage 5: tabs icon-only.
    shrink_toward(&mut widths, cells, avail, TAB_MIN_W, is_tab);
    // Stage 6: pinned squares squeeze a little.
    shrink_toward(&mut widths, cells, avail, 40.0, is_pinned);
    let mut overflow = false;
    if widths.iter().sum::<f32>() > avail {
        // Extreme pressure (very narrow window, many cells):
        // squeeze everything proportionally to fit. Cells stay
        // clickable; the shell hides titles/close at this size.
        overflow = true;
        let total: f32 = widths.iter().sum();
        if total > 0.0 {
            let scale = (avail / total).clamp(0.0, 1.0);
            for w in &mut widths {
                *w = (*w * scale).max(24.0);
            }
        }
        // The 24px floor can still overshoot on a tiny window;
        // take the remainder off the widest cells.
        let mut excess = widths.iter().sum::<f32>() - avail;
        while excess > 0.5 {
            let Some((i, _)) = widths
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
            else {
                break;
            };
            if widths[i] <= 18.0 {
                break;
            }
            let cut = excess.min(widths[i] - 18.0);
            widths[i] -= cut;
            excess -= cut;
        }
    }
    let chip_mode = {
        let mut mode = ChipMode::Full;
        for (w, c) in widths.iter().zip(cells) {
            if is_chip(c) {
                if *w <= CHIP_COUNT_W + 4.0 {
                    mode = ChipMode::CountOnly;
                } else if *w < c.desired_w() - 1.0 && mode == ChipMode::Full {
                    mode = ChipMode::Compact;
                }
            }
        }
        mode
    };
    let tab_mode = {
        let min_tab = widths
            .iter()
            .zip(cells)
            .filter(|(_, c)| is_tab(c))
            .map(|(w, _)| *w)
            .fold(f32::INFINITY, f32::min);
        if min_tab >= 110.0 {
            TabMode::Full
        } else if min_tab >= 72.0 {
            TabMode::Compact
        } else {
            TabMode::IconOnly
        }
    };
    StripPlan {
        widths,
        chip_mode,
        tab_mode,
        caption_visible,
        overflow,
    }
}

/// Mirror a logical x (measured from the leading edge) to a
/// physical x for an RTL window `window_w` wide.
pub fn mirror_x(x: f32, width: f32, window_w: f32) -> f32 {
    window_w - x - width
}

/// Plain rectangle for strip geometry (shell converts to its
/// painter rect type).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl StripRect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn center_x(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.y + self.h
    }
    /// The same rect mirrored for RTL, or itself for LTR.
    pub fn mirrored(&self, window_w: f32, rtl: bool) -> StripRect {
        if rtl {
            StripRect::new(mirror_x(self.x, self.w, window_w), self.y, self.w, self.h)
        } else {
            *self
        }
    }
}

/// A strip cell a dragged tab can be dropped on, with its
/// physical (already mirrored) rect from the last paint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DropCell {
    Chip {
        group_id: u64,
        rect: StripRect,
    },
    Tab {
        index: usize,
        group_id: Option<u64>,
        pinned: bool,
        rect: StripRect,
    },
    NewTab {
        rect: StripRect,
    },
}

impl DropCell {
    fn rect(&self) -> StripRect {
        match self {
            DropCell::Chip { rect, .. }
            | DropCell::Tab { rect, .. }
            | DropCell::NewTab { rect } => *rect,
        }
    }
}

/// Where a drop would land, resolved from the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    /// Join this group (chip, or middle of a grouped tab).
    Group(u64),
    /// Reorder next to this tab index (before/after it).
    Reorder { target: usize, before: bool },
    /// Move to the end of the strip, leaving any group.
    UngroupToEnd,
    /// No valid drop here; releasing changes nothing.
    None,
}

/// Resolve the drop target under a physical point.
///
/// `dragged` is the dragged tab's index and its current group;
/// `first_unpinned` is the first index a reorder may land on
/// (pinned tabs stay left, even in RTL where "left" is the
/// physical right -- indices, not pixels, carry the rule).
/// `rtl` flips the before/after reading of a tab's halves:
/// in RTL the leading half of a tab is its physical right.
pub fn resolve_drop(
    px: f32,
    py: f32,
    dragged: usize,
    dragged_group: Option<u64>,
    first_unpinned: usize,
    rtl: bool,
    cells: &[DropCell],
) -> DropTarget {
    for cell in cells {
        let rect = cell.rect();
        if !rect.contains(px, py) {
            continue;
        }
        return match *cell {
            DropCell::Chip { group_id, .. } => {
                if dragged_group == Some(group_id) {
                    DropTarget::None
                } else {
                    DropTarget::Group(group_id)
                }
            }
            DropCell::NewTab { .. } => DropTarget::UngroupToEnd,
            DropCell::Tab {
                index,
                group_id,
                pinned,
                rect,
            } => {
                if index == dragged || pinned {
                    return DropTarget::None;
                }
                // Middle third of a grouped tab joins its group;
                // the edges reorder, like Chrome's strip.
                let third = rect.w / 3.0;
                let in_middle = px >= rect.x + third && px < rect.right() - third;
                if in_middle {
                    if let Some(gid) = group_id {
                        if dragged_group != Some(gid) {
                            return DropTarget::Group(gid);
                        }
                    }
                }
                let leading_half = if rtl {
                    px >= rect.center_x()
                } else {
                    px < rect.center_x()
                };
                if leading_half && index < first_unpinned {
                    return DropTarget::None;
                }
                DropTarget::Reorder {
                    target: index,
                    before: leading_half,
                }
            }
        };
    }
    DropTarget::None
}

/// Final index for a reorder drop: `target`/`before` from
/// [`resolve_drop`], adjusted for removing the dragged tab
/// first and clamped past the pinned block.
pub fn reorder_destination(
    from: usize,
    target: usize,
    before: bool,
    len: usize,
    first_unpinned: usize,
) -> usize {
    if len == 0 {
        return 0;
    }
    let mut dest = if before { target } else { target + 1 };
    if from < dest {
        dest -= 1;
    }
    dest.clamp(first_unpinned.min(len - 1), len - 1)
}

/// What a finished drag did, for the shell's status line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragEffect {
    /// Pointer never crossed the threshold: it was a click.
    Click,
    /// Dropped nowhere valid, or cancelled: nothing changed.
    NoChange,
    /// Joined (or created membership in) this group.
    Grouped(u64),
    /// Moved to this final index (membership kept if the move
    /// stayed inside the tab's own group).
    Reordered(usize),
    /// Left its group and moved to the end.
    UngroupedToEnd,
}

/// In-progress tab drag. The shell feeds pointer positions and
/// the last painted drop cells; the machine owns threshold,
/// target tracking, and the outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct TabDrag {
    pub tab_index: usize,
    pub tab_id: u64,
    pub start: (f32, f32),
    pub current: (f32, f32),
    pub active: bool,
    pub target: DropTarget,
    cancelled: bool,
}

impl TabDrag {
    /// Begin a potential drag. Pinned tabs refuse (returns
    /// None): they keep their click behavior only.
    pub fn begin(tab_index: usize, tab_id: u64, pinned: bool, x: f32, y: f32) -> Option<Self> {
        if pinned {
            return None;
        }
        Some(Self {
            tab_index,
            tab_id,
            start: (x, y),
            current: (x, y),
            active: false,
            target: DropTarget::None,
            cancelled: false,
        })
    }

    /// Pointer moved. Returns true once the drag is active
    /// (threshold crossed); the hover target updates live so
    /// the shell can highlight the chip/tab under the pointer.
    pub fn move_to(
        &mut self,
        x: f32,
        y: f32,
        dragged_group: Option<u64>,
        first_unpinned: usize,
        rtl: bool,
        cells: &[DropCell],
    ) -> bool {
        self.current = (x, y);
        if !self.active {
            let dx = x - self.start.0;
            let dy = y - self.start.1;
            if (dx * dx + dy * dy).sqrt() < DRAG_THRESHOLD_PX {
                return false;
            }
            self.active = true;
        }
        self.target = resolve_drop(
            x,
            y,
            self.tab_index,
            dragged_group,
            first_unpinned,
            rtl,
            cells,
        );
        true
    }

    /// Esc during a drag: releasing after this changes nothing.
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.target = DropTarget::None;
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }
}

/// Perform a finished drag on the session. The dragged tab is
/// found by id, so a strip that changed mid-drag (a tab
/// closed under it) drops nothing instead of moving the
/// wrong tab.
pub fn apply_drop(session: &mut Session, drag: &TabDrag) -> DragEffect {
    if !drag.active {
        return DragEffect::Click;
    }
    if drag.cancelled || drag.target == DropTarget::None {
        return DragEffect::NoChange;
    }
    let Some(from) = session.tabs().iter().position(|t| t.id == drag.tab_id) else {
        return DragEffect::NoChange;
    };
    if session.tabs()[from].pinned {
        return DragEffect::NoChange;
    }
    let first_unpinned = session.tabs().iter().take_while(|t| t.pinned).count();
    match drag.target {
        DropTarget::Group(gid) => {
            if session.add_tab_to_group(from, gid) {
                DragEffect::Grouped(gid)
            } else {
                DragEffect::NoChange
            }
        }
        DropTarget::UngroupToEnd => {
            let was_grouped = session.tabs()[from].group_id.is_some();
            if was_grouped {
                session.remove_tab_from_group(from);
            }
            let last = session.tabs().len() - 1;
            if from != last {
                session.move_tab(from, last);
            }
            if was_grouped {
                DragEffect::UngroupedToEnd
            } else if from != last {
                DragEffect::Reordered(last)
            } else {
                DragEffect::NoChange
            }
        }
        DropTarget::Reorder { target, before } => {
            if target >= session.tabs().len() {
                return DragEffect::NoChange;
            }
            let dest =
                reorder_destination(from, target, before, session.tabs().len(), first_unpinned);
            if dest == from {
                return DragEffect::NoChange;
            }
            // Leaving the group's member range ungroups; moving
            // inside it keeps membership (and the chip order).
            if let Some(gid) = session.tabs()[from].group_id {
                let members = session.group_members(gid);
                let inside = members
                    .first()
                    .zip(members.last())
                    .is_some_and(|(first, last)| dest >= *first && dest <= *last);
                if !inside {
                    session.remove_tab_from_group(from);
                }
            }
            session.move_tab(from, dest);
            DragEffect::Reordered(dest)
        }
        DropTarget::None => DragEffect::NoChange,
    }
}

/// Keyboard equivalent of a drag reorder: move the tab at
/// `index` by `delta` positions (shell: Ctrl+Shift+Left/Right,
/// with the sign already flipped for RTL so the tab follows
/// the arrow key visually). Pinned tabs do not move, nothing
/// moves into the pinned block, and stepping out of a group's
/// range ungroups -- the same rules as [`apply_drop`].
/// Returns the new index, or None when nothing moved.
pub fn move_tab_keyboard(session: &mut Session, index: usize, delta: isize) -> Option<usize> {
    let tab = session.tabs().get(index)?;
    if tab.pinned || delta == 0 {
        return None;
    }
    let first_unpinned = session.tabs().iter().take_while(|t| t.pinned).count();
    let len = session.tabs().len();
    let dest = (index as isize + delta).clamp(first_unpinned as isize, len as isize - 1) as usize;
    if dest == index {
        return None;
    }
    if let Some(gid) = session.tabs()[index].group_id {
        let members = session.group_members(gid);
        let inside = members
            .first()
            .zip(members.last())
            .is_some_and(|(first, last)| dest >= *first && dest <= *last);
        if !inside {
            session.remove_tab_from_group(index);
        }
    }
    session.move_tab(index, dest);
    Some(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{GroupColor, NavEntry};

    fn cells(n_tabs: usize, chips: usize) -> Vec<StripCellInput> {
        let mut out = Vec::new();
        for _ in 0..chips {
            out.push(StripCellInput::Chip {
                label_w: 90.0,
                members: 3,
            });
        }
        for _ in 0..n_tabs {
            out.push(StripCellInput::Tab);
        }
        out
    }

    #[test]
    fn leap16_wide_strip_keeps_full_cells_and_caption() {
        let plan = plan_strip(1280.0, &cells(3, 1));
        assert!(plan.caption_visible);
        assert_eq!(plan.chip_mode, ChipMode::Full);
        assert_eq!(plan.tab_mode, TabMode::Full);
        assert!(!plan.overflow);
        assert!(plan.total_w() <= 1280.0, "{}", plan.total_w());
        assert_eq!(plan.widths[0], 146.0);
    }

    #[test]
    fn leap16_narrow_strip_shrinks_chips_and_tabs_to_fit() {
        // 760px, two groups, six tabs: the pre-Leap-16 strip
        // pushed the new-tab button off-window here.
        let plan = plan_strip(760.0, &cells(6, 2));
        assert!(!plan.caption_visible, "caption drops first");
        assert!(plan.total_w() <= 760.0, "total {}", plan.total_w());
        assert_ne!(plan.chip_mode, ChipMode::Full);
        assert_ne!(plan.tab_mode, TabMode::Full);
        // Every cell stays a usable click target.
        assert!(plan.widths.iter().all(|w| *w >= 40.0), "{:?}", plan.widths);
    }

    #[test]
    fn leap16_extreme_narrow_still_fits_with_overflow_flag() {
        let plan = plan_strip(480.0, &cells(10, 3));
        assert!(plan.total_w() <= 480.0 + 0.5, "total {}", plan.total_w());
        assert!(plan.overflow);
        assert_eq!(plan.chip_mode, ChipMode::CountOnly);
        assert_eq!(plan.tab_mode, TabMode::IconOnly);
        // Hostile widths never panic or produce NaN cells.
        for w in [f32::NAN, f32::INFINITY, -50.0, 0.0] {
            let plan = plan_strip(w, &cells(4, 1));
            assert!(plan.widths.iter().all(|x| x.is_finite() && *x > 0.0));
        }
        let plan = plan_strip(
            800.0,
            &[StripCellInput::Chip {
                label_w: f32::NAN,
                members: 2,
            }],
        );
        assert!(plan.widths[0].is_finite());
    }

    #[test]
    fn leap16_pinned_cells_keep_their_square_until_last() {
        let mut input = vec![StripCellInput::Pinned, StripCellInput::Pinned];
        input.extend(cells(5, 1));
        let plan = plan_strip(900.0, &input);
        assert_eq!(plan.widths[0], PINNED_W);
        assert_eq!(plan.widths[1], PINNED_W);
        assert!(plan.total_w() <= 900.0);
    }

    fn session_with_tabs(n: usize) -> Session {
        let mut s = Session::new();
        for i in 0..n {
            let last = s.tabs().len() - 1;
            s.activate(last);
            s.open_tab(
                NavEntry::new(format!("https://t{i}.example/"), format!("Tab {i}")),
                false,
            );
        }
        s
    }

    fn drop_cells(s: &Session) -> Vec<DropCell> {
        // Synthetic strip: chip at x=52 w=120, tabs 160px each
        // from x=180, new-tab button after the last tab.
        let mut out = Vec::new();
        if let Some(g) = s.groups().first() {
            out.push(DropCell::Chip {
                group_id: g.id,
                rect: StripRect::new(52.0, 10.0, 120.0, 30.0),
            });
        }
        for (i, tab) in s.tabs().iter().enumerate() {
            out.push(DropCell::Tab {
                index: i,
                group_id: tab.group_id,
                pinned: tab.pinned,
                rect: StripRect::new(180.0 + i as f32 * 166.0, 7.0, 160.0, 37.0),
            });
        }
        let x = 180.0 + s.tabs().len() as f32 * 166.0;
        out.push(DropCell::NewTab {
            rect: StripRect::new(x, 9.0, 34.0, 30.0),
        });
        out
    }

    #[test]
    fn leap16_drag_onto_chip_joins_group_click_does_not() {
        let mut s = session_with_tabs(4);
        let gid = s.create_group(&[1, 2], "Work", GroupColor::Blue).unwrap();
        let cells = drop_cells(&s);
        // A press without travel is a click, not a drop.
        let dragged = s.tabs()[4].id;
        let mut drag = TabDrag::begin(4, dragged, false, 900.0, 20.0).unwrap();
        assert!(!drag.move_to(902.0, 21.0, None, 0, false, &cells));
        assert_eq!(apply_drop(&mut s, &drag), DragEffect::Click);
        assert!(s.tabs()[4].group_id.is_none());
        // Drag onto the chip joins the group and gathers.
        let mut drag = TabDrag::begin(4, dragged, false, 900.0, 20.0).unwrap();
        assert!(drag.move_to(100.0, 20.0, None, 0, false, &cells));
        assert_eq!(drag.target, DropTarget::Group(gid));
        assert_eq!(apply_drop(&mut s, &drag), DragEffect::Grouped(gid));
        assert_eq!(s.group_members(gid).len(), 3);
        // Dropping a member back on its own chip is a no-op.
        let member = s.group_members(gid)[0];
        let mut drag = TabDrag::begin(member, s.tabs()[member].id, false, 300.0, 20.0).unwrap();
        drag.move_to(100.0, 20.0, Some(gid), 0, false, &cells);
        assert_eq!(drag.target, DropTarget::None);
        assert_eq!(apply_drop(&mut s, &drag), DragEffect::NoChange);
    }

    #[test]
    fn leap16_drag_reorders_ungroups_and_cancels() {
        let mut s = session_with_tabs(4);
        let gid = s.create_group(&[1, 2], "Work", GroupColor::Blue).unwrap();
        let cells = drop_cells(&s);
        // Middle of a grouped tab joins its group.
        let free = 4;
        let mut drag = TabDrag::begin(free, s.tabs()[free].id, false, 900.0, 20.0).unwrap();
        // Tab 1 rect center: 180+166+80.
        drag.move_to(426.0, 20.0, None, 0, false, &cells);
        assert_eq!(drag.target, DropTarget::Group(gid));
        // Edge of a tab reorders instead.
        let mut drag = TabDrag::begin(free, s.tabs()[free].id, false, 900.0, 20.0).unwrap();
        drag.move_to(185.0, 20.0, None, 0, false, &cells);
        assert_eq!(
            drag.target,
            DropTarget::Reorder {
                target: 0,
                before: true
            }
        );
        assert_eq!(apply_drop(&mut s, &drag), DragEffect::Reordered(0));
        // Dragging a grouped tab to the new-tab button ungroups
        // it and moves it to the end.
        let cells = drop_cells(&s);
        let member = s.group_members(gid)[0];
        let new_tab_x = 180.0 + s.tabs().len() as f32 * 166.0 + 10.0;
        let mut drag = TabDrag::begin(member, s.tabs()[member].id, false, 400.0, 20.0).unwrap();
        drag.move_to(new_tab_x, 20.0, Some(gid), 0, false, &cells);
        assert_eq!(drag.target, DropTarget::UngroupToEnd);
        assert_eq!(apply_drop(&mut s, &drag), DragEffect::UngroupedToEnd);
        assert!(s.tabs().last().unwrap().group_id.is_none());
        // Esc cancels even over a valid target.
        let cells = drop_cells(&s);
        let mut drag = TabDrag::begin(0, s.tabs()[0].id, false, 200.0, 20.0).unwrap();
        drag.move_to(100.0, 20.0, None, 0, false, &cells);
        drag.cancel();
        assert_eq!(apply_drop(&mut s, &drag), DragEffect::NoChange);
        // Pinned tabs never start a drag.
        assert!(TabDrag::begin(0, 1, true, 0.0, 0.0).is_none());
    }

    #[test]
    fn leap16_drag_out_of_group_range_ungroups_inside_keeps() {
        let mut s = session_with_tabs(5);
        let gid = s
            .create_group(&[1, 2, 3], "Work", GroupColor::Blue)
            .unwrap();
        // Reorder within the group keeps membership.
        let cells = drop_cells(&s);
        let mut drag = TabDrag::begin(1, s.tabs()[1].id, false, 400.0, 20.0).unwrap();
        // Right edge of tab 3 (rect 678..838): after it, still
        // inside the member range once adjusted.
        drag.move_to(830.0, 20.0, Some(gid), 0, false, &cells);
        assert_eq!(apply_drop(&mut s, &drag), DragEffect::Reordered(3));
        assert_eq!(s.group_members(gid).len(), 3);
        // Reorder to the very front leaves the group.
        let cells = drop_cells(&s);
        let member = s.group_members(gid)[0];
        let mut drag = TabDrag::begin(member, s.tabs()[member].id, false, 400.0, 20.0).unwrap();
        drag.move_to(185.0, 20.0, Some(gid), 0, false, &cells);
        assert!(matches!(
            apply_drop(&mut s, &drag),
            DragEffect::Reordered(0)
        ));
        assert!(s.tabs()[0].group_id.is_none());
        assert_eq!(s.group_members(gid).len(), 2);
    }

    #[test]
    fn leap16_keyboard_move_respects_pinned_and_group() {
        let mut s = session_with_tabs(4);
        s.toggle_pin(0);
        // Nothing moves into the pinned block.
        assert_eq!(move_tab_keyboard(&mut s, 1, -1), None);
        assert_eq!(move_tab_keyboard(&mut s, 0, 1), None, "pinned stays");
        assert_eq!(move_tab_keyboard(&mut s, 1, 1), Some(2));
        let gid = s.create_group(&[2, 3], "Work", GroupColor::Blue).unwrap();
        // Stepping left out of the group ungroups.
        let member = s.group_members(gid)[0];
        let moved = move_tab_keyboard(&mut s, member, -1).unwrap();
        assert!(s.tabs()[moved].group_id.is_none());
    }

    #[test]
    fn leap16_rtl_mirror_and_drop_halves_flip() {
        assert_eq!(mirror_x(52.0, 160.0, 1280.0), 1068.0);
        let rect = StripRect::new(52.0, 10.0, 160.0, 30.0);
        assert_eq!(rect.mirrored(1280.0, true).x, 1068.0);
        assert_eq!(rect.mirrored(1280.0, false), rect);
        // In RTL the physical right half of a tab is "before".
        let cells = vec![DropCell::Tab {
            index: 2,
            group_id: None,
            pinned: false,
            rect: StripRect::new(400.0, 7.0, 160.0, 37.0),
        }];
        assert_eq!(
            resolve_drop(540.0, 20.0, 0, None, 0, true, &cells),
            DropTarget::Reorder {
                target: 2,
                before: true
            }
        );
        assert_eq!(
            resolve_drop(540.0, 20.0, 0, None, 0, false, &cells),
            DropTarget::Reorder {
                target: 2,
                before: false
            }
        );
        assert_eq!(reorder_destination(0, 2, false, 5, 0), 2);
        assert_eq!(reorder_destination(4, 1, true, 5, 0), 1);
        assert_eq!(reorder_destination(3, 0, true, 5, 2), 2, "pinned clamp");
    }
}

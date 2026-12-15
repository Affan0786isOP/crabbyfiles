//! Window-management model: workspaces, MRU Alt-Tab, tiling and
//! snap geometry, and focus policy. Pure geometry/state — this
//! crate does not talk to any compositor or OS window server.
//! The GUI is a preview that renders this model; wiring it to
//! Wayland/X11/Win32/macOS window management is integration work
//! (see README).
//!
//! Invariants the tests pin down:
//! - focus is always a visible (non-minimized) window on the
//!   active workspace, or a pinned window, or `None`;
//! - the MRU list contains each live window exactly once;
//! - snap/tile geometry stays inside the work area;
//! - maximizing/snapping remembers the floating rect to restore.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            x,
            y,
            w: w.max(0),
            h: h.max(0),
        }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn area(&self) -> i64 {
        self.w as i64 * self.h as i64
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    pub fn intersects(&self, other: &RectI) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
    pub fn inset(&self, gap: i32) -> RectI {
        RectI::new(
            self.x + gap,
            self.y + gap,
            (self.w - gap * 2).max(0),
            (self.h - gap * 2).max(0),
        )
    }
    /// Clamp position/size so the rect lies inside `bounds`
    /// (shrinking only when larger than the bounds themselves).
    pub fn clamped_inside(&self, bounds: RectI) -> RectI {
        let w = self.w.min(bounds.w);
        let h = self.h.min(bounds.h);
        let x = self.x.clamp(bounds.x, (bounds.right() - w).max(bounds.x));
        let y = self.y.clamp(bounds.y, (bounds.bottom() - h).max(bounds.y));
        RectI::new(x, y, w, h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapZone {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Maximize,
    Center,
}

impl SnapZone {
    pub const ALL: [SnapZone; 10] = [
        SnapZone::Left,
        SnapZone::Right,
        SnapZone::Top,
        SnapZone::Bottom,
        SnapZone::TopLeft,
        SnapZone::TopRight,
        SnapZone::BottomLeft,
        SnapZone::BottomRight,
        SnapZone::Maximize,
        SnapZone::Center,
    ];
    pub fn label(self) -> &'static str {
        match self {
            SnapZone::Left => "Left half",
            SnapZone::Right => "Right half",
            SnapZone::Top => "Top half",
            SnapZone::Bottom => "Bottom half",
            SnapZone::TopLeft => "Top-left quarter",
            SnapZone::TopRight => "Top-right quarter",
            SnapZone::BottomLeft => "Bottom-left quarter",
            SnapZone::BottomRight => "Bottom-right quarter",
            SnapZone::Maximize => "Maximize",
            SnapZone::Center => "Center",
        }
    }
    pub fn slug(self) -> &'static str {
        match self {
            SnapZone::Left => "left",
            SnapZone::Right => "right",
            SnapZone::Top => "top",
            SnapZone::Bottom => "bottom",
            SnapZone::TopLeft => "top-left",
            SnapZone::TopRight => "top-right",
            SnapZone::BottomLeft => "bottom-left",
            SnapZone::BottomRight => "bottom-right",
            SnapZone::Maximize => "maximize",
            SnapZone::Center => "center",
        }
    }
}

/// Snap geometry inside `work` with an outer/inner `gap`.
/// Adjacent halves share the gap so they never overlap.
pub fn snap_rect(zone: SnapZone, work: RectI, gap: i32) -> RectI {
    let inner = work.inset(gap);
    let half_w = (inner.w - gap) / 2;
    let half_h = (inner.h - gap) / 2;
    let right_x = inner.x + half_w + gap;
    let bottom_y = inner.y + half_h + gap;
    let right_w = inner.right() - right_x;
    let bottom_h = inner.bottom() - bottom_y;
    match zone {
        SnapZone::Left => RectI::new(inner.x, inner.y, half_w, inner.h),
        SnapZone::Right => RectI::new(right_x, inner.y, right_w, inner.h),
        SnapZone::Top => RectI::new(inner.x, inner.y, inner.w, half_h),
        SnapZone::Bottom => RectI::new(inner.x, bottom_y, inner.w, bottom_h),
        SnapZone::TopLeft => RectI::new(inner.x, inner.y, half_w, half_h),
        SnapZone::TopRight => RectI::new(right_x, inner.y, right_w, half_h),
        SnapZone::BottomLeft => RectI::new(inner.x, bottom_y, half_w, bottom_h),
        SnapZone::BottomRight => RectI::new(right_x, bottom_y, right_w, bottom_h),
        SnapZone::Maximize => inner,
        SnapZone::Center => {
            let w = inner.w * 3 / 5;
            let h = inner.h * 3 / 5;
            RectI::new(
                inner.x + (inner.w - w) / 2,
                inner.y + (inner.h - h) / 2,
                w,
                h,
            )
        }
    }
}

/// Master-stack tiling: first window takes `master_ratio` of the
/// width, the rest stack vertically. Deterministic and gap-aware.
pub fn tile_layout(count: usize, work: RectI, gap: i32, master_ratio: f32) -> Vec<RectI> {
    if count == 0 {
        return Vec::new();
    }
    let inner = work.inset(gap);
    if count == 1 {
        return vec![inner];
    }
    let ratio = master_ratio.clamp(0.2, 0.8);
    let master_w = ((inner.w - gap) as f32 * ratio) as i32;
    let stack_x = inner.x + master_w + gap;
    let stack_w = inner.right() - stack_x;
    let mut out = vec![RectI::new(inner.x, inner.y, master_w, inner.h)];
    let n = (count - 1) as i32;
    let cell_h = (inner.h - gap * (n - 1)) / n;
    for i in 0..n {
        let y = inner.y + i * (cell_h + gap);
        let h = if i == n - 1 {
            inner.bottom() - y
        } else {
            cell_h
        };
        out.push(RectI::new(stack_x, y, stack_w, h));
    }
    out
}

/// Overlapping cascade placement for floating windows.
pub fn cascade_rect(index: usize, work: RectI, size: (i32, i32)) -> RectI {
    let step = 36;
    let span_x = (work.w - size.0).max(1);
    let span_y = (work.h - size.1).max(1);
    let offset = (index as i32 * step) % span_x.min(span_y).max(1);
    RectI::new(work.x + offset, work.y + offset, size.0, size.1).clamped_inside(work)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowState {
    Floating,
    Snapped(SnapZone),
    Maximized,
    Minimized,
}

impl WindowState {
    pub fn label(self) -> &'static str {
        match self {
            WindowState::Floating => "Floating",
            WindowState::Snapped(z) => z.label(),
            WindowState::Maximized => "Maximized",
            WindowState::Minimized => "Minimized",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedWindow {
    pub id: u32,
    pub title: String,
    pub app: String,
    pub rect: RectI,
    /// Floating rect to return to after snap/maximize/minimize.
    pub restore_rect: RectI,
    pub workspace: usize,
    pub state: WindowState,
    /// Visible on every workspace.
    pub pinned: bool,
    pub always_on_top: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusPolicy {
    ClickToFocus,
    FocusFollowsMouse,
    /// Focus follows mouse but keeps focus over empty desktop.
    Sloppy,
}

impl FocusPolicy {
    pub fn label(self) -> &'static str {
        match self {
            FocusPolicy::ClickToFocus => "Click to focus",
            FocusPolicy::FocusFollowsMouse => "Focus follows mouse",
            FocusPolicy::Sloppy => "Sloppy focus",
        }
    }
    pub fn next(self) -> Self {
        match self {
            FocusPolicy::ClickToFocus => FocusPolicy::FocusFollowsMouse,
            FocusPolicy::FocusFollowsMouse => FocusPolicy::Sloppy,
            FocusPolicy::Sloppy => FocusPolicy::ClickToFocus,
        }
    }
}

/// An in-progress Alt-Tab: selection moves over the MRU order
/// without committing focus until `commit`. Cancelling restores
/// the window that was focused when the session began.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AltTabSession {
    pub order: Vec<u32>,
    pub index: usize,
    pub origin: Option<u32>,
}

impl AltTabSession {
    pub fn selected(&self) -> Option<u32> {
        self.order.get(self.index).copied()
    }
    pub fn step(&mut self, forward: bool) {
        if self.order.is_empty() {
            return;
        }
        let n = self.order.len();
        self.index = if forward {
            (self.index + 1) % n
        } else {
            (self.index + n - 1) % n
        };
    }
}

#[derive(Clone, Debug)]
pub struct WindowManager {
    pub work_area: RectI,
    pub gap: i32,
    pub workspaces: Vec<Workspace>,
    pub active_workspace: usize,
    pub windows: Vec<ManagedWindow>,
    /// Most-recently-used first; each live window exactly once.
    pub mru: Vec<u32>,
    pub focus: Option<u32>,
    pub focus_policy: FocusPolicy,
    next_id: u32,
}

impl WindowManager {
    pub fn new(work_area: RectI, workspace_names: &[&str]) -> Self {
        let names: Vec<&str> = if workspace_names.is_empty() {
            vec!["Workspace 1"]
        } else {
            workspace_names.to_vec()
        };
        Self {
            work_area,
            gap: 12,
            workspaces: names
                .into_iter()
                .map(|n| Workspace { name: n.into() })
                .collect(),
            active_workspace: 0,
            windows: Vec::new(),
            mru: Vec::new(),
            focus: None,
            focus_policy: FocusPolicy::ClickToFocus,
            next_id: 1,
        }
    }

    pub fn get(&self, id: u32) -> Option<&ManagedWindow> {
        self.windows.iter().find(|w| w.id == id)
    }
    fn get_mut(&mut self, id: u32) -> Option<&mut ManagedWindow> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    pub fn is_visible(&self, w: &ManagedWindow) -> bool {
        w.state != WindowState::Minimized && (w.pinned || w.workspace == self.active_workspace)
    }

    pub fn visible_windows(&self) -> Vec<&ManagedWindow> {
        // MRU order is the stacking order: most recent on top,
        // always-on-top above everything else.
        let mut out: Vec<&ManagedWindow> = self
            .mru
            .iter()
            .rev()
            .filter_map(|id| self.get(*id))
            .filter(|w| self.is_visible(w))
            .collect();
        out.sort_by_key(|w| w.always_on_top);
        out
    }

    pub fn add_window(&mut self, title: &str, app: &str, rect: RectI) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let rect = rect.clamped_inside(self.work_area);
        self.windows.push(ManagedWindow {
            id,
            title: title.into(),
            app: app.into(),
            rect,
            restore_rect: rect,
            workspace: self.active_workspace,
            state: WindowState::Floating,
            pinned: false,
            always_on_top: false,
        });
        self.mru.insert(0, id);
        self.focus = Some(id);
        id
    }

    fn touch_mru(&mut self, id: u32) {
        self.mru.retain(|&x| x != id);
        self.mru.insert(0, id);
    }

    /// Focus a window: un-minimizes it and switches workspace if
    /// needed (unless pinned). Returns false for unknown ids.
    pub fn focus_window(&mut self, id: u32) -> bool {
        let Some(w) = self.get(id) else { return false };
        let (workspace, pinned, state) = (w.workspace, w.pinned, w.state);
        if !pinned {
            self.active_workspace = workspace;
        }
        if state == WindowState::Minimized {
            let w = self.get_mut(id).unwrap();
            w.state = WindowState::Floating;
            w.rect = w.restore_rect;
        }
        self.touch_mru(id);
        self.focus = Some(id);
        true
    }

    /// Hover focus honoring the policy. `None` = pointer over
    /// empty desktop: only strict focus-follows-mouse drops focus.
    pub fn hover_focus(&mut self, id: Option<u32>) {
        match self.focus_policy {
            FocusPolicy::ClickToFocus => {}
            FocusPolicy::FocusFollowsMouse => match id {
                Some(id) => {
                    self.focus_window(id);
                }
                None => self.focus = None,
            },
            FocusPolicy::Sloppy => {
                if let Some(id) = id {
                    self.focus_window(id);
                }
            }
        }
    }

    fn refocus_after_loss(&mut self) {
        self.focus = self
            .mru
            .iter()
            .copied()
            .find(|id| self.get(*id).map(|w| self.is_visible(w)).unwrap_or(false));
    }

    pub fn close_window(&mut self, id: u32) -> bool {
        let Some(pos) = self.windows.iter().position(|w| w.id == id) else {
            return false;
        };
        self.windows.remove(pos);
        self.mru.retain(|&x| x != id);
        if self.focus == Some(id) {
            self.focus = None;
            self.refocus_after_loss();
        }
        true
    }

    pub fn minimize(&mut self, id: u32) -> bool {
        let Some(w) = self.get_mut(id) else {
            return false;
        };
        if w.state != WindowState::Minimized {
            w.restore_rect = w.rect;
            w.state = WindowState::Minimized;
        }
        if self.focus == Some(id) {
            self.focus = None;
            self.refocus_after_loss();
        }
        true
    }

    pub fn snap(&mut self, id: u32, zone: SnapZone) -> bool {
        let work = self.work_area;
        let gap = self.gap;
        let Some(w) = self.get_mut(id) else {
            return false;
        };
        if w.state == WindowState::Floating {
            w.restore_rect = w.rect;
        }
        w.rect = snap_rect(zone, work, gap);
        w.state = if zone == SnapZone::Maximize {
            WindowState::Maximized
        } else {
            WindowState::Snapped(zone)
        };
        self.focus_window(id);
        true
    }

    pub fn restore(&mut self, id: u32) -> bool {
        let Some(w) = self.get_mut(id) else {
            return false;
        };
        w.rect = w.restore_rect;
        w.state = WindowState::Floating;
        self.focus_window(id);
        true
    }

    pub fn toggle_maximize(&mut self, id: u32) -> bool {
        match self.get(id).map(|w| w.state) {
            Some(WindowState::Maximized) => self.restore(id),
            Some(_) => self.snap(id, SnapZone::Maximize),
            None => false,
        }
    }

    pub fn switch_workspace(&mut self, index: usize) -> bool {
        if index >= self.workspaces.len() {
            return false;
        }
        self.active_workspace = index;
        // Focus the most recent visible window there (pinned
        // windows keep focus across the switch).
        let keep = self
            .focus
            .and_then(|id| self.get(id))
            .map(|w| w.pinned && w.state != WindowState::Minimized)
            .unwrap_or(false);
        if !keep {
            self.focus = None;
            self.refocus_after_loss();
            if let Some(id) = self.focus {
                self.touch_mru(id);
            }
        }
        true
    }

    pub fn move_to_workspace(&mut self, id: u32, index: usize, follow: bool) -> bool {
        if index >= self.workspaces.len() {
            return false;
        }
        let Some(w) = self.get_mut(id) else {
            return false;
        };
        w.workspace = index;
        w.pinned = false;
        if follow {
            self.switch_workspace(index);
            self.focus_window(id);
        } else if self.focus == Some(id) {
            self.focus = None;
            self.refocus_after_loss();
        }
        true
    }

    /// Tile every visible non-minimized window on the active
    /// workspace (pinned windows included) in MRU order.
    pub fn tile_active(&mut self, master_ratio: f32) -> usize {
        let ids: Vec<u32> = self
            .mru
            .iter()
            .copied()
            .filter(|id| self.get(*id).map(|w| self.is_visible(w)).unwrap_or(false))
            .collect();
        let rects = tile_layout(ids.len(), self.work_area, self.gap, master_ratio);
        for (id, rect) in ids.iter().zip(rects) {
            if let Some(w) = self.get_mut(*id) {
                if w.state == WindowState::Floating {
                    w.restore_rect = w.rect;
                }
                w.rect = rect;
                w.state = WindowState::Snapped(SnapZone::Left);
            }
        }
        ids.len()
    }

    pub fn cascade_active(&mut self) -> usize {
        let ids: Vec<u32> = self
            .mru
            .iter()
            .rev()
            .copied()
            .filter(|id| self.get(*id).map(|w| self.is_visible(w)).unwrap_or(false))
            .collect();
        for (i, id) in ids.iter().enumerate() {
            let rect = cascade_rect(i, self.work_area, (880, 560));
            if let Some(w) = self.get_mut(*id) {
                w.rect = rect;
                w.restore_rect = rect;
                w.state = WindowState::Floating;
            }
        }
        ids.len()
    }

    /// Begin Alt-Tab over visible + minimized windows on the
    /// active workspace (pinned included), MRU first. The initial
    /// selection is the previous window, like real Alt-Tab.
    pub fn begin_alt_tab(&self) -> AltTabSession {
        let order: Vec<u32> = self
            .mru
            .iter()
            .copied()
            .filter(|id| {
                self.get(*id)
                    .map(|w| w.pinned || w.workspace == self.active_workspace)
                    .unwrap_or(false)
            })
            .collect();
        AltTabSession {
            index: if order.len() > 1 { 1 } else { 0 },
            order,
            origin: self.focus,
        }
    }

    pub fn commit_alt_tab(&mut self, session: &AltTabSession) -> Option<u32> {
        let id = session.selected()?;
        self.focus_window(id);
        Some(id)
    }

    pub fn cancel_alt_tab(&mut self, session: &AltTabSession) {
        if let Some(origin) = session.origin {
            if self.get(origin).is_some() {
                self.focus = Some(origin);
            }
        }
    }

    pub fn toggle_pinned(&mut self, id: u32) -> bool {
        let active = self.active_workspace;
        let Some(w) = self.get_mut(id) else {
            return false;
        };
        w.pinned = !w.pinned;
        if w.pinned {
            w.workspace = active;
        }
        true
    }

    pub fn toggle_always_on_top(&mut self, id: u32) -> bool {
        let Some(w) = self.get_mut(id) else {
            return false;
        };
        w.always_on_top = !w.always_on_top;
        true
    }

    pub fn window_count_on(&self, workspace: usize) -> usize {
        self.windows
            .iter()
            .filter(|w| w.workspace == workspace && !w.pinned)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wm() -> WindowManager {
        WindowManager::new(RectI::new(0, 0, 1600, 900), &["One", "Two", "Three"])
    }

    #[test]
    fn snap_halves_tile_the_work_area_without_overlap() {
        let work = RectI::new(0, 0, 1600, 900);
        let left = snap_rect(SnapZone::Left, work, 12);
        let right = snap_rect(SnapZone::Right, work, 12);
        assert!(!left.intersects(&right));
        assert_eq!(left.x, 12);
        assert_eq!(right.right(), 1588);
        for zone in SnapZone::ALL {
            let r = snap_rect(zone, work, 12);
            assert!(
                r.x >= 0 && r.y >= 0 && r.right() <= 1600 && r.bottom() <= 900,
                "{zone:?}"
            );
            assert!(r.w > 0 && r.h > 0);
        }
        let quarters = [
            snap_rect(SnapZone::TopLeft, work, 12),
            snap_rect(SnapZone::TopRight, work, 12),
            snap_rect(SnapZone::BottomLeft, work, 12),
            snap_rect(SnapZone::BottomRight, work, 12),
        ];
        for i in 0..4 {
            for j in i + 1..4 {
                assert!(!quarters[i].intersects(&quarters[j]));
            }
        }
    }

    #[test]
    fn tile_layout_covers_without_overlap() {
        let work = RectI::new(0, 0, 1600, 900);
        for count in 1..=6 {
            let rects = tile_layout(count, work, 12, 0.55);
            assert_eq!(rects.len(), count);
            for i in 0..count {
                assert!(rects[i].right() <= 1600 && rects[i].bottom() <= 900);
                for j in i + 1..count {
                    assert!(!rects[i].intersects(&rects[j]), "count {count}");
                }
            }
        }
        assert!(tile_layout(0, work, 12, 0.5).is_empty());
    }

    #[test]
    fn focus_mru_minimize_and_close_refocus() {
        let mut m = wm();
        let a = m.add_window("Files", "CrabbyFiles", RectI::new(0, 0, 800, 600));
        let b = m.add_window("Terminal", "Crabby Terminal", RectI::new(100, 80, 800, 600));
        let c = m.add_window("Notes", "Crabby Notes", RectI::new(200, 160, 700, 500));
        assert_eq!(m.focus, Some(c));
        assert_eq!(m.mru, vec![c, b, a]);
        m.focus_window(a);
        assert_eq!(m.mru, vec![a, c, b]);
        m.minimize(a);
        assert_eq!(m.focus, Some(c), "focus falls to next MRU visible");
        m.close_window(c);
        assert_eq!(m.focus, Some(b));
        assert_eq!(m.mru, vec![a, b]);
        m.focus_window(a);
        assert_eq!(
            m.get(a).unwrap().state,
            WindowState::Floating,
            "un-minimized"
        );
    }

    #[test]
    fn alt_tab_previews_then_commits_or_cancels() {
        let mut m = wm();
        let a = m.add_window("A", "App", RectI::new(0, 0, 800, 600));
        let b = m.add_window("B", "App", RectI::new(0, 0, 800, 600));
        let c = m.add_window("C", "App", RectI::new(0, 0, 800, 600));
        let mut session = m.begin_alt_tab();
        assert_eq!(session.order, vec![c, b, a]);
        assert_eq!(session.selected(), Some(b), "starts on previous window");
        session.step(true);
        assert_eq!(session.selected(), Some(a));
        assert_eq!(m.focus, Some(c), "preview does not move focus");
        m.cancel_alt_tab(&session);
        assert_eq!(m.focus, Some(c));
        let mut session = m.begin_alt_tab();
        session.step(false);
        assert_eq!(session.selected(), Some(c));
        session.step(false);
        assert_eq!(m.commit_alt_tab(&session), Some(a));
        assert_eq!(m.mru[0], a);
    }

    #[test]
    fn workspaces_pinning_and_move() {
        let mut m = wm();
        let a = m.add_window("A", "App", RectI::new(0, 0, 800, 600));
        let b = m.add_window("B", "App", RectI::new(0, 0, 800, 600));
        m.move_to_workspace(b, 1, false);
        assert_eq!(m.focus, Some(a), "moved-away window loses focus");
        assert_eq!(m.window_count_on(1), 1);
        m.switch_workspace(1);
        assert_eq!(m.focus, Some(b));
        // Pinned window is visible and keeps focus across switches.
        m.get_mut(b).unwrap().pinned = true;
        m.switch_workspace(0);
        assert_eq!(m.focus, Some(b));
        assert!(m.visible_windows().iter().any(|w| w.id == b));
        assert!(!m.switch_workspace(99));
    }

    #[test]
    fn snap_maximize_restore_and_focus_policies() {
        let mut m = wm();
        let floating = RectI::new(120, 90, 760, 520);
        let a = m.add_window("A", "App", floating);
        let b = m.add_window("B", "App", RectI::new(300, 200, 760, 520));
        m.snap(a, SnapZone::Left);
        assert_eq!(
            m.get(a).unwrap().rect,
            snap_rect(SnapZone::Left, m.work_area, m.gap)
        );
        m.toggle_maximize(a);
        assert_eq!(m.get(a).unwrap().state, WindowState::Maximized);
        m.restore(a);
        assert_eq!(m.get(a).unwrap().rect, floating, "floating rect remembered");

        m.focus_policy = FocusPolicy::ClickToFocus;
        m.hover_focus(Some(b));
        assert_eq!(m.focus, Some(a), "click-to-focus ignores hover");
        m.focus_policy = FocusPolicy::Sloppy;
        m.hover_focus(Some(b));
        assert_eq!(m.focus, Some(b));
        m.hover_focus(None);
        assert_eq!(m.focus, Some(b), "sloppy keeps focus over desktop");
        m.focus_policy = FocusPolicy::FocusFollowsMouse;
        m.hover_focus(None);
        assert_eq!(m.focus, None, "strict FFM drops focus over desktop");
    }

    #[test]
    fn tile_and_cascade_active_workspace() {
        let mut m = wm();
        for i in 0..4 {
            m.add_window(&format!("W{i}"), "App", RectI::new(0, 0, 800, 600));
        }
        assert_eq!(m.tile_active(0.55), 4);
        let rects: Vec<RectI> = m.visible_windows().iter().map(|w| w.rect).collect();
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                assert!(!rects[i].intersects(&rects[j]));
            }
        }
        assert_eq!(m.cascade_active(), 4);
        assert!(m.windows.iter().all(|w| w.state == WindowState::Floating));
    }
}

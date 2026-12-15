//! Alt-Tab switcher + workspaces model (pure, unit-tested).
//!
//! Crabby Shell is a shell surface, not (yet) the window manager:
//! this model tracks windows the shell knows about (launched this
//! session today; EWMH `_NET_CLIENT_LIST`/`_NET_WM_DESKTOP` values
//! map in through [`parse_client_list`]/[`desktop_of`] when a WM
//! provides them) and owns the switching semantics: MRU order,
//! Alt-Tab cycling with commit/cancel, workspace switching,
//! move-window-to-workspace, sticky windows, urgency.
//!
//! Keys the shell wires to it: Alt+Tab / Alt+Shift+Tab (cycle,
//! release-to-commit is approximated by Enter/click because the
//! platform layer reports key presses, not modifier release),
//! Ctrl+Alt+Left/Right (switch workspace), Ctrl+Alt+1..9.

#[derive(Clone, Debug, PartialEq)]
pub struct WindowEntry {
    pub id: u64,
    pub title: String,
    pub app: String,
    /// None = sticky (shown on every workspace).
    pub workspace: Option<usize>,
    pub minimized: bool,
    pub urgent: bool,
    /// Monotonic focus sequence; higher = more recently focused.
    pub last_focused: u64,
}

#[derive(Clone, Debug)]
pub struct WorkspaceManager {
    pub count: usize,
    pub current: usize,
    windows: Vec<WindowEntry>,
    focused: Option<u64>,
    seq: u64,
}

impl Default for WorkspaceManager {
    fn default() -> Self {
        Self::new(4)
    }
}

impl WorkspaceManager {
    pub fn new(count: usize) -> Self {
        Self {
            count: count.clamp(1, 9),
            current: 0,
            windows: Vec::new(),
            focused: None,
            seq: 0,
        }
    }
    pub fn windows(&self) -> &[WindowEntry] {
        &self.windows
    }
    pub fn focused(&self) -> Option<u64> {
        self.focused
    }
    pub fn get(&self, id: u64) -> Option<&WindowEntry> {
        self.windows.iter().find(|w| w.id == id)
    }
    /// Add (or retitle) a window on the current workspace unless
    /// `workspace` says otherwise. New windows take focus.
    pub fn add_window(&mut self, id: u64, title: &str, app: &str, workspace: Option<usize>) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.title = title.into();
            w.app = app.into();
            return;
        }
        self.seq += 1;
        self.windows.push(WindowEntry {
            id,
            title: title.into(),
            app: app.into(),
            workspace: workspace.map(|ws| ws.min(self.count - 1)),
            minimized: false,
            urgent: false,
            last_focused: self.seq,
        });
        self.focused = Some(id);
    }
    pub fn close_window(&mut self, id: u64) -> bool {
        let before = self.windows.len();
        self.windows.retain(|w| w.id != id);
        if self.focused == Some(id) {
            self.focused = self.mru().first().copied();
        }
        self.windows.len() != before
    }
    /// Focus a window: switch to its workspace, un-minimize,
    /// clear urgency, bump MRU. Returns false for unknown ids.
    pub fn focus(&mut self, id: u64) -> bool {
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else {
            return false;
        };
        if let Some(ws) = w.workspace {
            self.current = ws;
        }
        w.minimized = false;
        w.urgent = false;
        self.seq += 1;
        w.last_focused = self.seq;
        self.focused = Some(id);
        true
    }
    pub fn set_minimized(&mut self, id: u64, minimized: bool) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.minimized = minimized;
        }
        if minimized && self.focused == Some(id) {
            self.focused = self
                .mru()
                .into_iter()
                .find(|x| *x != id && !self.get(*x).is_some_and(|w| w.minimized));
        }
    }
    pub fn set_urgent(&mut self, id: u64) {
        if self.focused != Some(id) {
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                w.urgent = true;
            }
        }
    }
    /// Window ids most-recently-focused first (all workspaces).
    pub fn mru(&self) -> Vec<u64> {
        let mut ws: Vec<&WindowEntry> = self.windows.iter().collect();
        ws.sort_by_key(|w| std::cmp::Reverse(w.last_focused));
        ws.iter().map(|w| w.id).collect()
    }
    pub fn windows_on(&self, workspace: usize) -> Vec<&WindowEntry> {
        self.windows
            .iter()
            .filter(|w| w.workspace.is_none() || w.workspace == Some(workspace))
            .collect()
    }
    pub fn switch_workspace(&mut self, workspace: usize) -> bool {
        if workspace >= self.count {
            return false;
        }
        self.current = workspace;
        // Focus the MRU window on the new workspace, if any.
        self.focused = self
            .mru()
            .into_iter()
            .find(|id| {
                self.get(*id)
                    .is_some_and(|w| w.workspace.is_none() || w.workspace == Some(workspace))
            })
            .or(self.focused);
        true
    }
    pub fn switch_relative(&mut self, delta: i32) {
        let next = (self.current as i32 + delta).rem_euclid(self.count as i32) as usize;
        self.switch_workspace(next);
    }
    /// Move a window to a workspace (None = sticky). Moving the
    /// focused window does not follow it (GNOME/Windows behaviour:
    /// you stay where you are).
    pub fn move_window(&mut self, id: u64, workspace: Option<usize>) -> bool {
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else {
            return false;
        };
        w.workspace = workspace.map(|ws| ws.min(self.count - 1));
        true
    }
    pub fn urgent_count(&self, workspace: usize) -> usize {
        self.windows_on(workspace)
            .iter()
            .filter(|w| w.urgent)
            .count()
    }
}

/// One Alt-Tab gesture: a frozen MRU order plus a cursor. The
/// first Tab lands on the previously focused window.
#[derive(Clone, Debug, PartialEq)]
pub struct AltTabSession {
    pub order: Vec<u64>,
    pub index: usize,
}
impl AltTabSession {
    pub fn begin(manager: &WorkspaceManager, reverse: bool) -> Option<Self> {
        let order = manager.mru();
        if order.is_empty() {
            return None;
        }
        let index = if order.len() == 1 {
            0
        } else if reverse {
            order.len() - 1
        } else {
            1
        };
        Some(Self { order, index })
    }
    pub fn cycle(&mut self, reverse: bool) {
        if self.order.is_empty() {
            return;
        }
        self.index = if reverse {
            (self.index + self.order.len() - 1) % self.order.len()
        } else {
            (self.index + 1) % self.order.len()
        };
    }
    pub fn selected(&self) -> Option<u64> {
        self.order.get(self.index).copied()
    }
    /// Commit: focus the selected window (switching workspace).
    pub fn commit(self, manager: &mut WorkspaceManager) -> Option<u64> {
        let id = self.selected()?;
        manager.focus(id).then_some(id)
    }
}

/// EWMH `_NET_CLIENT_LIST` (WINDOW[] as u32s) -> window ids.
pub fn parse_client_list(values: &[u32]) -> Vec<u64> {
    values
        .iter()
        .copied()
        .filter(|v| *v != 0)
        .map(u64::from)
        .collect()
}
/// EWMH `_NET_WM_DESKTOP`: 0xFFFFFFFF = sticky/all desktops.
pub fn desktop_of(value: u32, count: usize) -> Option<Option<usize>> {
    match value {
        0xFFFF_FFFF => Some(None),
        v if (v as usize) < count.max(1) => Some(Some(v as usize)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> WorkspaceManager {
        let mut m = WorkspaceManager::new(4);
        m.add_window(1, "Files", "crabbyfiles", Some(0));
        m.add_window(2, "Terminal", "xterm", Some(0));
        m.add_window(3, "Browser", "firefox", Some(1));
        m.focus(1);
        m
    }

    #[test]
    fn alt_tab_cycles_mru_and_commits() {
        let mut m = manager();
        // MRU: 1 (focused), 3, 2. First Tab -> 3.
        let mut s = AltTabSession::begin(&m, false).unwrap();
        assert_eq!(s.selected(), Some(3));
        s.cycle(false);
        assert_eq!(s.selected(), Some(2));
        s.cycle(false);
        assert_eq!(s.selected(), Some(1));
        s.cycle(true);
        assert_eq!(s.selected(), Some(2));
        assert_eq!(s.commit(&mut m), Some(2));
        assert_eq!(m.focused(), Some(2));
        assert_eq!(m.current, 0);
        // Reverse begin lands on the least recent.
        let s = AltTabSession::begin(&m, true).unwrap();
        assert_eq!(s.selected(), Some(3));
        assert!(AltTabSession::begin(&WorkspaceManager::new(2), false).is_none());
    }

    #[test]
    fn workspaces_move_sticky_urgent() {
        let mut m = manager();
        assert!(m.switch_workspace(1));
        assert_eq!(m.focused(), Some(3));
        assert!(!m.switch_workspace(9));
        m.switch_relative(1);
        assert_eq!(m.current, 2);
        m.switch_relative(-1);
        assert_eq!(m.current, 1);
        // Move focused window away; focus stays (window leaves).
        assert!(m.move_window(3, Some(2)));
        assert_eq!(m.windows_on(1).len(), 0);
        // Sticky shows everywhere.
        assert!(m.move_window(3, None));
        assert_eq!(m.windows_on(0).len(), 3);
        assert_eq!(m.windows_on(3).len(), 1);
        m.set_urgent(2);
        assert_eq!(m.urgent_count(0), 1);
        m.focus(2);
        assert_eq!(m.urgent_count(0), 0);
        assert_eq!(m.current, 0);
        // Close focused -> MRU fallback.
        m.close_window(2);
        assert!(m.focused().is_some());
        assert!(!m.close_window(99));
    }

    #[test]
    fn ewmh_helpers() {
        assert_eq!(parse_client_list(&[10, 0, 20]), vec![10, 20]);
        assert_eq!(desktop_of(0xFFFF_FFFF, 4), Some(None));
        assert_eq!(desktop_of(2, 4), Some(Some(2)));
        assert_eq!(desktop_of(7, 4), None);
    }
}

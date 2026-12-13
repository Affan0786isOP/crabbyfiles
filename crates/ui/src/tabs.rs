//! Tab bar logic: open/close/activate/reorder/pin. Rendering is host-side.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: u64,
    pub title: String,
    pub pinned: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TabBar {
    tabs: Vec<Tab>,
    active: Option<u64>,
    next_id: u64,
}

impl TabBar {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }
    pub fn active_id(&self) -> Option<u64> {
        self.active
    }
    pub fn active_index(&self) -> Option<usize> {
        self.active
            .and_then(|id| self.tabs.iter().position(|t| t.id == id))
    }
    pub fn active_tab(&self) -> Option<&Tab> {
        self.active
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
    }

    /// Open a tab (after the active one, pinned tabs stay first) and activate it.
    pub fn open(&mut self, title: impl Into<String>) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let tab = Tab {
            id,
            title: title.into(),
            pinned: false,
        };
        let insert = match self.active_index() {
            Some(i) => i + 1,
            None => self.tabs.len(),
        };
        self.tabs.insert(insert, tab);
        self.active = Some(id);
        id
    }

    /// Close a tab; activates the right neighbor, else left. Returns closed tab.
    pub fn close(&mut self, id: u64) -> Option<Tab> {
        let i = self.tabs.iter().position(|t| t.id == id)?;
        let tab = self.tabs.remove(i);
        if self.active == Some(id) {
            self.active = self.tabs.get(i).or_else(|| self.tabs.last()).map(|t| t.id);
        }
        Some(tab)
    }

    pub fn activate(&mut self, id: u64) -> bool {
        if self.tabs.iter().any(|t| t.id == id) {
            self.active = Some(id);
            true
        } else {
            false
        }
    }

    pub fn activate_index(&mut self, index: usize) -> bool {
        match self.tabs.get(index) {
            Some(t) => {
                self.active = Some(t.id);
                true
            }
            None => false,
        }
    }

    pub fn next(&mut self) {
        self.step(1);
    }
    pub fn prev(&mut self) {
        self.step(-1);
    }
    fn step(&mut self, dir: isize) {
        if self.tabs.is_empty() {
            return;
        }
        let n = self.tabs.len() as isize;
        let cur = self.active_index().unwrap_or(0) as isize;
        let i = (cur + dir).rem_euclid(n) as usize;
        self.active = Some(self.tabs[i].id);
    }

    /// Move tab to a new index (drag reorder), clamped; pinned stay before unpinned.
    pub fn reorder(&mut self, id: u64, to_index: usize) -> bool {
        let Some(from) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let tab = self.tabs.remove(from);
        let pinned_count = self.tabs.iter().take_while(|t| t.pinned).count();
        let mut to = to_index.min(self.tabs.len());
        if tab.pinned {
            to = to.min(pinned_count);
        } else {
            to = to.max(pinned_count);
        }
        self.tabs.insert(to, tab);
        true
    }

    /// Pin/unpin; pinned tabs move to the front group, unpinned to its end.
    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> bool {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        if self.tabs[i].pinned == pinned {
            return true;
        }
        let mut tab = self.tabs.remove(i);
        tab.pinned = pinned;
        let pinned_count = self.tabs.iter().take_while(|t| t.pinned).count();
        self.tabs.insert(pinned_count, tab);
        true
    }

    pub fn rename(&mut self, id: u64, title: impl Into<String>) -> bool {
        match self.tabs.iter_mut().find(|t| t.id == id) {
            Some(t) => {
                t.title = title.into();
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_close_activate_neighbors() {
        let mut b = TabBar::new();
        let a = b.open("A");
        let c = b.open("C");
        b.activate(a);
        let d = b.open("D"); // after A
        assert_eq!(
            b.tabs()
                .iter()
                .map(|t| t.title.as_str())
                .collect::<Vec<_>>(),
            ["A", "D", "C"]
        );
        assert_eq!(b.active_id(), Some(d));
        b.close(d);
        assert_eq!(b.active_id(), Some(c)); // right neighbor
        b.close(c);
        assert_eq!(b.active_id(), Some(a));
        b.close(a);
        assert_eq!(b.active_id(), None);
        assert!(b.close(999).is_none());
    }

    #[test]
    fn cycle_pin_reorder() {
        let mut b = TabBar::new();
        let a = b.open("A");
        let c = b.open("C");
        let d = b.open("D");
        b.activate(a);
        b.prev();
        assert_eq!(b.active_id(), Some(d));
        b.next();
        assert_eq!(b.active_id(), Some(a));
        b.set_pinned(d, true);
        assert_eq!(b.tabs()[0].id, d);
        // unpinned cannot reorder into pinned zone
        b.reorder(c, 0);
        assert_eq!(b.tabs()[0].id, d);
        b.set_pinned(d, false);
        assert!(b.tabs().iter().all(|t| !t.pinned));
        assert!(b.rename(c, "C2"));
        assert_eq!(b.tabs().iter().find(|t| t.id == c).unwrap().title, "C2");
    }
}

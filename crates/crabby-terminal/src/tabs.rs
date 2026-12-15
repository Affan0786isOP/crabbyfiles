//! Pure tab model: ordering, activation, close semantics.
//! The window owns rendering/input; this owns which tab is active
//! after every mutation so the rules are unit-tested headlessly.

pub struct TabSet<T> {
    tabs: Vec<T>,
    active: usize,
}

impl<T> Default for TabSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> TabSet<T> {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
        }
    }
    pub fn len(&self) -> usize {
        self.tabs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }
    pub fn active_index(&self) -> usize {
        self.active
    }
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.tabs.iter()
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.tabs.iter_mut()
    }
    pub fn active(&self) -> Option<&T> {
        self.tabs.get(self.active)
    }
    pub fn active_mut(&mut self) -> Option<&mut T> {
        self.tabs.get_mut(self.active)
    }
    /// Append a tab and make it active (browser/terminal convention).
    pub fn push(&mut self, tab: T) -> usize {
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.active
    }
    pub fn activate(&mut self, index: usize) -> bool {
        if index < self.tabs.len() {
            self.active = index;
            true
        } else {
            false
        }
    }
    /// Close `index`. Closing the active tab activates its right
    /// neighbour (or the new last tab); closing a tab left of the
    /// active one keeps the same tab active. Returns the removed tab
    /// so the caller drops its PTY session.
    pub fn close(&mut self, index: usize) -> Option<T> {
        if index >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = 0;
        } else if index < self.active {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        Some(removed)
    }
    pub fn cycle(&mut self, delta: isize) {
        if self.tabs.is_empty() {
            return;
        }
        let n = self.tabs.len() as isize;
        self.active = (self.active as isize + delta).rem_euclid(n) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_activates_and_cycle_wraps() {
        let mut t = TabSet::new();
        t.push("ps");
        t.push("bash");
        t.push("bash2");
        assert_eq!(t.active(), Some(&"bash2"));
        t.cycle(1);
        assert_eq!(t.active(), Some(&"ps"));
        t.cycle(-1);
        assert_eq!(t.active(), Some(&"bash2"));
    }

    #[test]
    fn close_active_picks_neighbour() {
        let mut t = TabSet::new();
        for s in ["a", "b", "c"] {
            t.push(s);
        }
        t.activate(1);
        assert_eq!(t.close(1), Some("b"));
        assert_eq!(t.active(), Some(&"c"));
        assert_eq!(t.close(1), Some("c"));
        assert_eq!(t.active(), Some(&"a"));
        assert_eq!(t.close(0), Some("a"));
        assert!(t.is_empty());
        assert_eq!(t.active(), None);
        assert_eq!(t.close(0), None);
    }

    #[test]
    fn close_left_of_active_keeps_tab() {
        let mut t = TabSet::new();
        for s in ["a", "b", "c"] {
            t.push(s);
        }
        t.activate(2);
        t.close(0);
        assert_eq!(t.active(), Some(&"c"));
        assert_eq!(t.active_index(), 1);
    }
}

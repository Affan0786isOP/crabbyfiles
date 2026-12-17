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
    /// Insert a tab at `index` (clamped to the end) without
    /// stealing activation, unless the set was empty. The active
    /// tab stays the same tab, shifting right when needed.
    pub fn insert(&mut self, index: usize, tab: T) -> usize {
        let index = index.min(self.tabs.len());
        let was_empty = self.tabs.is_empty();
        self.tabs.insert(index, tab);
        if was_empty {
            self.active = 0;
        } else if index <= self.active {
            self.active += 1;
        }
        index
    }
    /// Move the tab at `from` to position `to` (both must exist).
    /// Activation follows the moved tab when it was active, and
    /// stays on the same tab otherwise. Returns false, changing
    /// nothing, for out-of-range indices.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tabs.len() || to >= self.tabs.len() {
            return false;
        }
        if from == to {
            return true;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = if self.active == from {
            to
        } else if from < self.active && to >= self.active {
            self.active - 1
        } else if from > self.active && to <= self.active {
            self.active + 1
        } else {
            self.active
        };
        true
    }
    /// Close every tab except `index`, which becomes active.
    /// Removed tabs return in their original order so the caller
    /// drops their PTY sessions. Out-of-range closes nothing.
    pub fn close_others(&mut self, index: usize) -> Vec<T> {
        if index >= self.tabs.len() {
            return Vec::new();
        }
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(1);
        for (i, tab) in self.tabs.drain(..).enumerate() {
            if i == index {
                kept.push(tab);
            } else {
                removed.push(tab);
            }
        }
        self.tabs = kept;
        self.active = 0;
        removed
    }
    /// Close every tab right of `index`. Activation stays on the
    /// same tab unless it was closed, in which case `index`
    /// becomes active. Removed tabs return in original order.
    pub fn close_to_right(&mut self, index: usize) -> Vec<T> {
        if index >= self.tabs.len() {
            return Vec::new();
        }
        let removed = self.tabs.split_off(index + 1);
        if self.active > index {
            self.active = index;
        }
        removed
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
    fn move_tab_activation_follows_the_same_tab() {
        let mut t = TabSet::new();
        for s in ["a", "b", "c", "d"] {
            t.push(s);
        }
        t.activate(1); // b
        assert!(t.move_tab(1, 3));
        assert_eq!(t.iter().copied().collect::<Vec<_>>(), ["a", "c", "d", "b"]);
        assert_eq!(t.active(), Some(&"b"));
        // Moving another tab across the active one shifts index only.
        assert!(t.move_tab(0, 2));
        assert_eq!(t.iter().copied().collect::<Vec<_>>(), ["c", "d", "a", "b"]);
        assert_eq!(t.active(), Some(&"b"));
        assert!(t.move_tab(3, 0));
        assert_eq!(t.active(), Some(&"b"));
        assert_eq!(t.active_index(), 0);
        assert!(!t.move_tab(0, 4));
        assert!(!t.move_tab(9, 0));
        assert!(t.move_tab(2, 2));
        assert_eq!(t.active(), Some(&"b"));
    }

    #[test]
    fn insert_keeps_active_tab_and_clamps_index() {
        let mut t = TabSet::new();
        assert_eq!(t.insert(5, "a"), 0);
        assert_eq!(t.active(), Some(&"a"));
        t.push("c");
        t.activate(1);
        assert_eq!(t.insert(1, "b"), 1);
        assert_eq!(t.iter().copied().collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(t.active(), Some(&"c"));
        assert_eq!(t.insert(99, "d"), 3);
        assert_eq!(t.active(), Some(&"c"));
    }

    #[test]
    fn close_others_and_close_to_right() {
        let mut t = TabSet::new();
        for s in ["a", "b", "c", "d"] {
            t.push(s);
        }
        t.activate(3);
        assert_eq!(t.close_to_right(1), ["c", "d"]);
        assert_eq!(t.active(), Some(&"b"));
        assert_eq!(t.close_to_right(9), Vec::<&str>::new());
        t.push("c");
        t.push("d");
        assert_eq!(t.close_others(1), ["a", "c", "d"]);
        assert_eq!(t.iter().copied().collect::<Vec<_>>(), ["b"]);
        assert_eq!(t.active(), Some(&"b"));
        assert_eq!(t.close_others(5), Vec::<&str>::new());
        assert_eq!(t.active(), Some(&"b"));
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

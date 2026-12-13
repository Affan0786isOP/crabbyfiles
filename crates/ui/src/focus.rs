//! Focus manager: tab order over focusable widget ids.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId(pub u32);

#[derive(Clone, Debug, Default)]
pub struct FocusManager {
    order: Vec<WidgetId>,
    focused: Option<WidgetId>,
}

impl FocusManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, id: WidgetId) {
        if !self.order.contains(&id) {
            self.order.push(id);
        }
    }

    pub fn unregister(&mut self, id: WidgetId) {
        self.order.retain(|&x| x != id);
        if self.focused == Some(id) {
            self.focused = None;
        }
    }

    pub fn focus(&mut self, id: WidgetId) {
        self.register(id);
        self.focused = Some(id);
    }

    pub fn blur(&mut self) {
        self.focused = None;
    }

    pub fn focused(&self) -> Option<WidgetId> {
        self.focused
    }

    pub fn is_focused(&self, id: WidgetId) -> bool {
        self.focused == Some(id)
    }

    /// Move focus to next (Tab) / previous (Shift+Tab), wrapping around.
    pub fn cycle(&mut self, forward: bool) -> Option<WidgetId> {
        if self.order.is_empty() {
            return None;
        }
        let next = match self
            .focused
            .and_then(|f| self.order.iter().position(|&x| x == f))
        {
            None => {
                if forward {
                    self.order[0]
                } else {
                    *self.order.last().unwrap()
                }
            }
            Some(i) => {
                let n = self.order.len();
                let j = if forward {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                };
                self.order[j]
            }
        };
        self.focused = Some(next);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_cycles_and_wraps() {
        let mut fm = FocusManager::new();
        for i in 1..=3 {
            fm.register(WidgetId(i));
        }
        assert_eq!(fm.cycle(true), Some(WidgetId(1)));
        assert_eq!(fm.cycle(true), Some(WidgetId(2)));
        assert_eq!(fm.cycle(false), Some(WidgetId(1)));
        assert_eq!(fm.cycle(false), Some(WidgetId(3)));
        fm.unregister(WidgetId(3));
        assert_eq!(fm.focused(), None);
    }
}

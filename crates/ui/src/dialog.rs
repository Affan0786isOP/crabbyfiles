//! Modal dialog logic: stack, buttons, keyboard focus. Rendering is host-side.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogButton {
    pub id: &'static str,
    pub label: String,
    pub is_default: bool,
    pub is_cancel: bool,
    pub destructive: bool,
}

impl DialogButton {
    pub fn new(id: &'static str, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            is_default: false,
            is_cancel: false,
            destructive: false,
        }
    }
    pub fn default(mut self) -> Self {
        self.is_default = true;
        self
    }
    pub fn cancel(mut self) -> Self {
        self.is_cancel = true;
        self
    }
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }
}

#[derive(Clone, Debug)]
pub struct Dialog {
    pub id: &'static str,
    pub title: String,
    pub message: String,
    pub buttons: Vec<DialogButton>,
    focused: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKey {
    Enter,
    Escape,
    Tab,
    ShiftTab,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogOutcome {
    None,
    Chosen(&'static str),
}

impl Dialog {
    pub fn new(
        id: &'static str,
        title: impl Into<String>,
        message: impl Into<String>,
        buttons: Vec<DialogButton>,
    ) -> Self {
        let focused = buttons.iter().position(|b| b.is_default).unwrap_or(0);
        Self {
            id,
            title: title.into(),
            message: message.into(),
            buttons,
            focused,
        }
    }
    pub fn focused_button(&self) -> Option<&DialogButton> {
        self.buttons.get(self.focused)
    }

    pub fn handle_key(&mut self, key: DialogKey) -> DialogOutcome {
        match key {
            DialogKey::Enter => self
                .focused_button()
                .map(|b| DialogOutcome::Chosen(b.id))
                .unwrap_or(DialogOutcome::None),
            DialogKey::Escape => self
                .buttons
                .iter()
                .find(|b| b.is_cancel)
                .map(|b| DialogOutcome::Chosen(b.id))
                .unwrap_or(DialogOutcome::None),
            DialogKey::Tab | DialogKey::Right => {
                self.step(1);
                DialogOutcome::None
            }
            DialogKey::ShiftTab | DialogKey::Left => {
                self.step(-1);
                DialogOutcome::None
            }
        }
    }

    fn step(&mut self, dir: isize) {
        if self.buttons.is_empty() {
            return;
        }
        let n = self.buttons.len() as isize;
        self.focused = (self.focused as isize + dir).rem_euclid(n) as usize;
    }

    pub fn click_button(&mut self, index: usize) -> DialogOutcome {
        match self.buttons.get(index) {
            Some(b) => {
                self.focused = index;
                DialogOutcome::Chosen(b.id)
            }
            None => DialogOutcome::None,
        }
    }
}

/// Modal stack: only the top dialog receives input; choosing pops it.
#[derive(Default)]
pub struct DialogStack {
    stack: Vec<Dialog>,
}

impl DialogStack {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push(&mut self, d: Dialog) {
        self.stack.push(d);
    }
    pub fn top(&self) -> Option<&Dialog> {
        self.stack.last()
    }
    pub fn depth(&self) -> usize {
        self.stack.len()
    }
    pub fn is_modal(&self) -> bool {
        !self.stack.is_empty()
    }

    /// Route a key to the top dialog; pops it when a button is chosen.
    /// Returns (dialog id, button id) on choice.
    pub fn handle_key(&mut self, key: DialogKey) -> Option<(&'static str, &'static str)> {
        let top = self.stack.last_mut()?;
        match top.handle_key(key) {
            DialogOutcome::Chosen(btn) => {
                let d = self.stack.pop().unwrap();
                Some((d.id, btn))
            }
            DialogOutcome::None => None,
        }
    }

    pub fn click_button(&mut self, index: usize) -> Option<(&'static str, &'static str)> {
        let top = self.stack.last_mut()?;
        match top.click_button(index) {
            DialogOutcome::Chosen(btn) => {
                let d = self.stack.pop().unwrap();
                Some((d.id, btn))
            }
            DialogOutcome::None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn confirm() -> Dialog {
        Dialog::new(
            "delete",
            "Delete?",
            "3 items",
            vec![
                DialogButton::new("cancel", "Cancel").cancel(),
                DialogButton::new("delete", "Delete")
                    .default()
                    .destructive(),
            ],
        )
    }

    #[test]
    fn default_focus_enter_escape_tab() {
        let mut d = confirm();
        assert_eq!(d.focused_button().unwrap().id, "delete");
        assert_eq!(d.handle_key(DialogKey::Tab), DialogOutcome::None);
        assert_eq!(d.focused_button().unwrap().id, "cancel");
        assert_eq!(
            d.handle_key(DialogKey::Enter),
            DialogOutcome::Chosen("cancel")
        );
        assert_eq!(
            d.handle_key(DialogKey::Escape),
            DialogOutcome::Chosen("cancel")
        );
    }

    #[test]
    fn stack_modal_routing() {
        let mut s = DialogStack::new();
        assert!(!s.is_modal());
        s.push(confirm());
        s.push(Dialog::new(
            "error",
            "Error",
            "x",
            vec![DialogButton::new("ok", "OK").default()],
        ));
        assert_eq!(s.depth(), 2);
        assert_eq!(s.handle_key(DialogKey::Enter), Some(("error", "ok")));
        assert_eq!(s.top().unwrap().id, "delete");
        assert_eq!(s.click_button(1), Some(("delete", "delete")));
        assert!(!s.is_modal());
        assert_eq!(s.handle_key(DialogKey::Enter), None);
    }
}

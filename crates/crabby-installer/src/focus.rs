//! Keyboard focus model for the installer wizard and the
//! first-boot GUI: a pure, testable focus order over the same
//! action ids the renderer registers as click regions.
//!
//! The GUI builds one [`FocusControl`] per registered hit
//! region (id, accessible label, role, group, enabled state)
//! each frame and hands the list to [`FocusModel::sync`], so
//! pointer, keyboard and the semantic metadata cannot drift
//! apart: a control the mouse can reach is in the Tab order
//! under the same id, and a disabled/refused control is
//! skipped by every key. Activation returns the action id;
//! the GUI routes it through the exact handler a click uses.
//!
//! Honest limits: this is keyboard operability plus a plain
//! text status-line announcement of the focused control. It
//! is not a screen-reader bridge: no AT-SPI/UIA tree is
//! published by this crate yet, and real assistive-technology
//! proof stays owed in `docs/TESTING_BACKLOG.md`. Secret
//! fields announce their label only — never a value, never a
//! length.

/// What a focusable control is, for activation and
/// announcement semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusKind {
    Button,
    /// On/off switch (checkbox semantics).
    Toggle,
    /// One-of-many choice; arrow keys move within its group
    /// and the GUI selects on arrow, as native radio groups do.
    Radio,
    TextField,
    /// Masked secret entry (account password, LUKS
    /// passphrase). Announced by label only.
    SecretField,
}

impl FocusKind {
    pub fn is_text_entry(self) -> bool {
        matches!(self, FocusKind::TextField | FocusKind::SecretField)
    }
}

/// One focusable control, mirroring one registered hit region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusControl {
    /// Action id, identical to the click-region id
    /// (`nav:next`, `disk:0`, `field:username`, ...).
    pub id: String,
    /// Accessible name shown in the status announcement.
    /// Never contains a field value.
    pub label: String,
    pub kind: FocusKind,
    /// Roving group name (language list, disk list, ...):
    /// arrow keys move between enabled members.
    pub group: Option<String>,
    /// Disabled controls (refused disk, blocked execute,
    /// disabled footer action, locked toggle) are never
    /// focused and never activated from the keyboard.
    pub enabled: bool,
    /// Radio: selected. Toggle: on.
    pub checked: bool,
}

impl FocusControl {
    pub fn new(id: impl Into<String>, label: impl Into<String>, kind: FocusKind) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            group: None,
            enabled: true,
            checked: false,
        }
    }

    pub fn button(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(id, label, FocusKind::Button)
    }

    pub fn toggle(id: impl Into<String>, label: impl Into<String>, on: bool) -> Self {
        let mut c = Self::new(id, label, FocusKind::Toggle);
        c.checked = on;
        c
    }

    pub fn radio(
        id: impl Into<String>,
        label: impl Into<String>,
        group: impl Into<String>,
        selected: bool,
    ) -> Self {
        let mut c = Self::new(id, label, FocusKind::Radio);
        c.group = Some(group.into());
        c.checked = selected;
        c
    }

    pub fn text_field(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(id, label, FocusKind::TextField)
    }

    pub fn secret_field(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(id, label, FocusKind::SecretField)
    }

    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Status-line announcement for this control receiving
    /// focus. Label and state only; field values (secret or
    /// not) are never announced.
    pub fn announcement(&self) -> String {
        match self.kind {
            FocusKind::Button => format!("Focus: {}", self.label),
            FocusKind::Toggle => format!(
                "Focus: {}, {}",
                self.label,
                if self.checked { "on" } else { "off" }
            ),
            FocusKind::Radio => format!(
                "Focus: {}{}",
                self.label,
                if self.checked { ", selected" } else { "" }
            ),
            FocusKind::TextField => format!("Focus: {}, text field", self.label),
            FocusKind::SecretField => format!("Focus: {}, password field", self.label),
        }
    }
}

/// Keys the focus model consumes. Character input, Backspace
/// and Escape stay with the GUI (text editing / back action).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusKey {
    Tab,
    ShiftTab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    Space,
}

/// What handling a key decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusOutcome {
    /// Focus moved to (or stayed on) this control id.
    Focused(String),
    /// Enter/Space on the focused control: activate this id
    /// through the same handler as a click.
    Activate(String),
    /// Not a focus key for the current control (for example
    /// an arrow outside any group, or Enter with no focus):
    /// the GUI applies its own meaning.
    Unhandled,
}

/// Ordered focus state for one wizard step's controls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FocusModel {
    controls: Vec<FocusControl>,
    focused: Option<String>,
}

impl FocusModel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn controls(&self) -> &[FocusControl] {
        &self.controls
    }

    /// Enabled control ids in Tab order.
    pub fn tab_order(&self) -> Vec<&str> {
        self.controls
            .iter()
            .filter(|c| c.enabled)
            .map(|c| c.id.as_str())
            .collect()
    }

    pub fn focused_id(&self) -> Option<&str> {
        self.focused.as_deref()
    }

    pub fn focused(&self) -> Option<&FocusControl> {
        let id = self.focused.as_deref()?;
        self.controls.iter().find(|c| c.id == id && c.enabled)
    }

    pub fn is_focused(&self, id: &str) -> bool {
        self.focused_id() == Some(id)
    }

    /// The focused text-entry control id, when typing should
    /// go to a field (`field:username`, ...).
    pub fn text_entry_id(&self) -> Option<&str> {
        self.focused()
            .filter(|c| c.kind.is_text_entry())
            .map(|c| c.id.as_str())
    }

    /// Replace the control list with this frame's registered
    /// regions, keeping focus by id. If the focused control
    /// became disabled or disappeared, focus moves
    /// deterministically: the next enabled control at or after
    /// its old position, else the previous enabled one, else
    /// none. With no prior focus, sync never invents one —
    /// entry focus is set explicitly on step change.
    pub fn sync(&mut self, controls: Vec<FocusControl>) {
        let old_index = self
            .focused
            .as_deref()
            .and_then(|id| self.controls.iter().position(|c| c.id == id));
        self.controls = controls;
        let Some(id) = self.focused.clone() else {
            return;
        };
        if self.controls.iter().any(|c| c.id == id && c.enabled) {
            return;
        }
        let start = old_index.unwrap_or(0).min(self.controls.len());
        let next = self.controls[start..]
            .iter()
            .find(|c| c.enabled)
            .map(|c| c.id.clone());
        let prev = self.controls[..start]
            .iter()
            .rev()
            .find(|c| c.enabled)
            .map(|c| c.id.clone());
        self.focused = next.or(prev);
    }

    /// Step change: replace the controls and land focus
    /// deterministically on `entry` when it names an enabled
    /// control, else on the first enabled control.
    pub fn reset(&mut self, controls: Vec<FocusControl>, entry: Option<&str>) {
        self.controls = controls;
        self.focused = entry
            .filter(|id| self.controls.iter().any(|c| c.id == *id && c.enabled))
            .map(|id| id.to_string())
            .or_else(|| {
                self.controls
                    .iter()
                    .find(|c| c.enabled)
                    .map(|c| c.id.clone())
            });
    }

    /// Focus a specific enabled control (pointer click,
    /// programmatic move after sealing a plan, ...). Refuses
    /// unknown or disabled ids, leaving focus unchanged.
    pub fn focus(&mut self, id: &str) -> bool {
        if self.controls.iter().any(|c| c.id == id && c.enabled) {
            self.focused = Some(id.to_string());
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.focused = None;
    }

    fn enabled_positions(&self) -> Vec<usize> {
        self.controls
            .iter()
            .enumerate()
            .filter(|(_, c)| c.enabled)
            .map(|(i, _)| i)
            .collect()
    }

    fn move_tab(&mut self, forward: bool) -> FocusOutcome {
        let positions = self.enabled_positions();
        if positions.is_empty() {
            self.focused = None;
            return FocusOutcome::Unhandled;
        }
        let current = self
            .focused
            .as_deref()
            .and_then(|id| self.controls.iter().position(|c| c.id == id))
            .and_then(|pos| positions.iter().position(|p| *p == pos));
        let next = match current {
            None if forward => positions[0],
            None => positions[positions.len() - 1],
            Some(i) if forward => positions[(i + 1) % positions.len()],
            Some(i) => positions[(i + positions.len() - 1) % positions.len()],
        };
        let id = self.controls[next].id.clone();
        self.focused = Some(id.clone());
        FocusOutcome::Focused(id)
    }

    fn move_arrow(&mut self, forward: bool) -> FocusOutcome {
        let Some(current) = self.focused().cloned() else {
            return FocusOutcome::Unhandled;
        };
        let Some(group) = current.group.clone() else {
            return FocusOutcome::Unhandled;
        };
        let members: Vec<usize> = self
            .controls
            .iter()
            .enumerate()
            .filter(|(_, c)| c.enabled && c.group.as_deref() == Some(group.as_str()))
            .map(|(i, _)| i)
            .collect();
        if members.len() < 2 {
            return FocusOutcome::Unhandled;
        }
        let pos = self
            .controls
            .iter()
            .position(|c| c.id == current.id)
            .unwrap_or(0);
        let i = members.iter().position(|p| *p == pos).unwrap_or(0);
        let next = if forward {
            members[(i + 1) % members.len()]
        } else {
            members[(i + members.len() - 1) % members.len()]
        };
        let id = self.controls[next].id.clone();
        self.focused = Some(id.clone());
        FocusOutcome::Focused(id)
    }

    fn move_edge(&mut self, last: bool) -> FocusOutcome {
        // Home/End: edges of the focused group when grouped,
        // else edges of the whole step.
        let group = self.focused().and_then(|c| c.group.clone());
        let candidates: Vec<&FocusControl> = self
            .controls
            .iter()
            .filter(|c| c.enabled)
            .filter(|c| match &group {
                Some(g) => c.group.as_deref() == Some(g.as_str()),
                None => true,
            })
            .collect();
        let pick = if last {
            candidates.last()
        } else {
            candidates.first()
        };
        match pick {
            Some(c) => {
                let id = c.id.clone();
                self.focused = Some(id.clone());
                FocusOutcome::Focused(id)
            }
            None => FocusOutcome::Unhandled,
        }
    }

    /// Handle one navigation/activation key.
    ///
    /// Enter/Space on a text-entry field is `Unhandled`: the
    /// GUI owns text semantics there (Space types a space,
    /// Enter moves to the next control), so a secret field
    /// can never be "activated" into echoing or submitting.
    pub fn handle_key(&mut self, key: FocusKey) -> FocusOutcome {
        match key {
            FocusKey::Tab => self.move_tab(true),
            FocusKey::ShiftTab => self.move_tab(false),
            FocusKey::Down | FocusKey::Right => self.move_arrow(true),
            FocusKey::Up | FocusKey::Left => self.move_arrow(false),
            FocusKey::Home => self.move_edge(false),
            FocusKey::End => self.move_edge(true),
            FocusKey::Enter | FocusKey::Space => match self.focused() {
                Some(c) if !c.kind.is_text_entry() => FocusOutcome::Activate(c.id.clone()),
                _ => FocusOutcome::Unhandled,
            },
        }
    }

    /// Announcement for the currently focused control, if any.
    pub fn announcement(&self) -> Option<String> {
        self.focused().map(|c| c.announcement())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wizard_controls() -> Vec<FocusControl> {
        // Mirrors a Partitions-shaped step: mode radios, disk
        // radios with a refused (disabled) target, toggles and
        // a disabled footer action.
        vec![
            FocusControl::radio("mode:erase", "Erase disk", "Partition mode", true),
            FocusControl::radio(
                "mode:alongside",
                "Install alongside",
                "Partition mode",
                false,
            ),
            FocusControl::radio(
                "mode:manual",
                "Manual partitioning",
                "Partition mode",
                false,
            ),
            FocusControl::radio(
                "disk:0",
                "/dev/nvme0n1 — Demo NVMe SSD",
                "Target disk",
                true,
            ),
            FocusControl::radio("disk:1", "/dev/sda — Demo SATA SSD", "Target disk", false),
            FocusControl::radio(
                "disk:2",
                "/dev/sdb — Demo USB stick (live medium), refused target",
                "Target disk",
                false,
            )
            .enabled(false),
            FocusControl::toggle("toggle:encrypt", "Encrypt root (LUKS)", false),
            FocusControl::button("nav:back", "Back"),
            FocusControl::button("nav:next", "Next").enabled(false),
        ]
    }

    #[test]
    fn tab_order_skips_disabled_and_wraps() {
        let mut m = FocusModel::new();
        m.reset(wizard_controls(), Some("mode:erase"));
        assert_eq!(
            m.tab_order(),
            vec![
                "mode:erase",
                "mode:alongside",
                "mode:manual",
                "disk:0",
                "disk:1",
                "toggle:encrypt",
                "nav:back"
            ]
        );
        // Walk the whole order: refused disk and disabled Next
        // never receive focus, and Tab wraps to the start.
        let mut seen = vec![m.focused_id().unwrap().to_string()];
        for _ in 0..7 {
            match m.handle_key(FocusKey::Tab) {
                FocusOutcome::Focused(id) => seen.push(id),
                other => panic!("expected focus move, got {other:?}"),
            }
        }
        assert_eq!(seen.first(), seen.last(), "tab wraps: {seen:?}");
        assert!(!seen.iter().any(|id| id == "disk:2" || id == "nav:next"));
        // Shift+Tab from the first control wraps to the last.
        assert_eq!(
            m.handle_key(FocusKey::ShiftTab),
            FocusOutcome::Focused("nav:back".into())
        );
    }

    #[test]
    fn tab_from_no_focus_enters_at_an_edge() {
        let mut m = FocusModel::new();
        m.sync(wizard_controls());
        assert_eq!(m.focused_id(), None, "sync invents no focus");
        assert_eq!(
            m.handle_key(FocusKey::Tab),
            FocusOutcome::Focused("mode:erase".into())
        );
        m.clear();
        assert_eq!(
            m.handle_key(FocusKey::ShiftTab),
            FocusOutcome::Focused("nav:back".into())
        );
    }

    #[test]
    fn arrows_move_within_group_skipping_disabled() {
        let mut m = FocusModel::new();
        m.reset(wizard_controls(), Some("disk:1"));
        // Down from the last enabled disk wraps inside the
        // group, skipping the refused disk:2.
        assert_eq!(
            m.handle_key(FocusKey::Down),
            FocusOutcome::Focused("disk:0".into())
        );
        assert_eq!(
            m.handle_key(FocusKey::Up),
            FocusOutcome::Focused("disk:1".into())
        );
        // Home/End stay inside the group.
        assert_eq!(
            m.handle_key(FocusKey::Home),
            FocusOutcome::Focused("disk:0".into())
        );
        assert_eq!(
            m.handle_key(FocusKey::End),
            FocusOutcome::Focused("disk:1".into())
        );
        // Arrows on an ungrouped control are not consumed.
        assert!(m.focus("toggle:encrypt"));
        assert_eq!(m.handle_key(FocusKey::Down), FocusOutcome::Unhandled);
        assert_eq!(m.focused_id(), Some("toggle:encrypt"));
    }

    #[test]
    fn enter_space_activate_focused_id_only() {
        let mut m = FocusModel::new();
        m.reset(wizard_controls(), Some("toggle:encrypt"));
        assert_eq!(
            m.handle_key(FocusKey::Space),
            FocusOutcome::Activate("toggle:encrypt".into())
        );
        assert_eq!(
            m.handle_key(FocusKey::Enter),
            FocusOutcome::Activate("toggle:encrypt".into())
        );
        // Disabled and unknown ids cannot be focused at all.
        assert!(!m.focus("disk:2"));
        assert!(!m.focus("nav:next"));
        assert!(!m.focus("nope"));
        assert_eq!(m.focused_id(), Some("toggle:encrypt"));
        // No focus: activation is the GUI's legacy meaning.
        m.clear();
        assert_eq!(m.handle_key(FocusKey::Enter), FocusOutcome::Unhandled);
    }

    #[test]
    fn text_and_secret_fields_tab_and_never_echo() {
        let controls = vec![
            FocusControl::text_field("field:full_name", "Your name"),
            FocusControl::text_field("field:username", "Username"),
            FocusControl::secret_field("field:password", "Password"),
            FocusControl::secret_field("field:luks_passphrase", "LUKS passphrase"),
            FocusControl::button("run:execute", "Execute").enabled(false),
            FocusControl::button("run:cancel", "Cancel run"),
        ];
        let mut m = FocusModel::new();
        m.reset(controls, Some("field:full_name"));
        assert_eq!(m.text_entry_id(), Some("field:full_name"));
        // Tab moves field to field; blocked Execute is skipped.
        for expected in [
            "field:username",
            "field:password",
            "field:luks_passphrase",
            "run:cancel",
        ] {
            assert_eq!(
                m.handle_key(FocusKey::Tab),
                FocusOutcome::Focused(expected.into())
            );
        }
        // Enter/Space inside a secret field never activates.
        assert!(m.focus("field:luks_passphrase"));
        assert_eq!(m.handle_key(FocusKey::Enter), FocusOutcome::Unhandled);
        assert_eq!(m.handle_key(FocusKey::Space), FocusOutcome::Unhandled);
        // Announcement is label + kind only: no value, no length.
        assert_eq!(
            m.announcement().as_deref(),
            Some("Focus: LUKS passphrase, password field")
        );
        assert!(m.focus("field:password"));
        assert_eq!(
            m.announcement().as_deref(),
            Some("Focus: Password, password field")
        );
    }

    #[test]
    fn sync_moves_focus_deterministically_when_disabled_or_removed() {
        let mut m = FocusModel::new();
        m.reset(wizard_controls(), Some("disk:1"));
        // Focused control becomes disabled: next enabled wins.
        let mut controls = wizard_controls();
        controls[4] = controls[4].clone().enabled(false);
        m.sync(controls);
        assert_eq!(m.focused_id(), Some("toggle:encrypt"));
        // Focused control disappears at the end: previous wins.
        let mut m = FocusModel::new();
        m.reset(wizard_controls(), Some("nav:back"));
        let mut controls = wizard_controls();
        controls.retain(|c| c.id != "nav:back");
        m.sync(controls);
        assert_eq!(m.focused_id(), Some("toggle:encrypt"));
        // Everything disabled: focus clears, keys are unhandled.
        let controls: Vec<FocusControl> = wizard_controls()
            .into_iter()
            .map(|c| c.enabled(false))
            .collect();
        m.sync(controls);
        assert_eq!(m.focused_id(), None);
        assert_eq!(m.handle_key(FocusKey::Tab), FocusOutcome::Unhandled);
        // Focus survives a sync that keeps it enabled, even
        // when earlier controls appear/disappear.
        let mut m = FocusModel::new();
        m.reset(wizard_controls(), Some("disk:0"));
        let mut controls = wizard_controls();
        controls.remove(0);
        m.sync(controls);
        assert_eq!(m.focused_id(), Some("disk:0"));
    }

    #[test]
    fn reset_lands_on_entry_or_first_enabled() {
        let mut m = FocusModel::new();
        m.reset(wizard_controls(), Some("disk:2"));
        assert_eq!(
            m.focused_id(),
            Some("mode:erase"),
            "disabled entry falls back to first enabled"
        );
        m.reset(wizard_controls(), Some("toggle:encrypt"));
        assert_eq!(m.focused_id(), Some("toggle:encrypt"));
        m.reset(Vec::new(), None);
        assert_eq!(m.focused_id(), None);
    }

    #[test]
    fn announcements_carry_state_not_values() {
        assert_eq!(
            FocusControl::toggle("toggle:swap", "Swap 4 GiB", true).announcement(),
            "Focus: Swap 4 GiB, on"
        );
        assert_eq!(
            FocusControl::radio("lang:0", "English (United States)", "Language", true)
                .announcement(),
            "Focus: English (United States), selected"
        );
        assert_eq!(
            FocusControl::button("nav:next", "Next").announcement(),
            "Focus: Next"
        );
    }
}

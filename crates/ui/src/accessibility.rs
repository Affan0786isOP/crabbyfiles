//! Accessibility tree types: roles, names, states, bounds, tree builder.
//! Platform bridges (AT-SPI / UIA / NSAccessibility) consume this tree;
//! it is UI-framework pure.
//!
//! Two-way model: bridges read snapshots from [`A11yShared`] and push
//! [`A11yCommand`]s back; the app drains commands on its UI thread and
//! routes them through the same paths keyboard input uses, so AT-driven
//! activation cannot diverge from keyboard behavior. Commands address
//! nodes by their stable `action_id` (semantic identity such as
//! `nav.back` or `row:/home/user/file.txt`), never by the positional
//! numeric id, which renumbers when the tree shape changes.

use foundation::Rect;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Window,
    Button,
    /// Toolbar-style on/off button without a separate check indicator
    /// (AT-SPI toggle button / UIA Toggle pattern), unlike CheckBox.
    ToggleButton,
    CheckBox,
    RadioButton,
    TextField,
    Label,
    List,
    ListItem,
    Tree,
    TreeItem,
    Tab,
    TabList,
    Menu,
    MenuItem,
    Dialog,
    ProgressBar,
    ScrollBar,
    Toolbar,
    StatusBar,
    Image,
    Link,
    Group,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct A11yState {
    pub focused: bool,
    pub selected: bool,
    pub checked: bool,
    pub expanded: bool,
    pub disabled: bool,
    pub read_only: bool,
    /// Container allows several children selected at once (file list),
    /// as opposed to single-select lists/tab lists.
    pub multi_selectable: bool,
}

/// Numeric range for progress bars / scroll bars / sliders
/// (AT-SPI Value, UIA RangeValue, NSAccessibility value/min/max).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeValue {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// Smallest meaningful increment (AT-SPI MinimumIncrement,
    /// UIA SmallChange); 0 when unknown.
    pub step: f64,
}

impl RangeValue {
    pub fn new(value: f64, min: f64, max: f64) -> Self {
        Self {
            value,
            min,
            max,
            step: 0.0,
        }
    }
    pub fn clamped_value(&self) -> f64 {
        if self.max >= self.min {
            self.value.clamp(self.min, self.max)
        } else {
            self.value
        }
    }
}

/// How a Selection-interface request changes a container's selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectMode {
    /// Replace the selection with just this child.
    Replace,
    /// Add this child, keeping the rest (multi-select containers).
    Add,
    /// Remove this child from the selection.
    Remove,
}

/// A request from assistive technology, delivered to the app's UI
/// thread. `action_id` is the target node's stable semantic id;
/// nodes without one cannot be operated on (bridges must not
/// advertise actions for them).
#[derive(Clone, Debug, PartialEq)]
pub enum A11yCommand {
    /// Invoke/toggle/activate the node (button press, menu item,
    /// tab switch, open file row, place navigation...).
    Activate {
        action_id: String,
    },
    /// Move keyboard focus to the node without activating it
    /// (AT-SPI GrabFocus, UIA SetFocus, NSAccessibility focused).
    Focus {
        action_id: String,
    },
    /// Replace a text field's contents (EditableText.SetTextContents,
    /// UIA Value.SetValue on an edit, NSAccessibility setValue).
    SetText {
        action_id: String,
        text: String,
    },
    /// Move the caret / set the text selection, in character offsets.
    SetTextSelection {
        action_id: String,
        start: usize,
        end: usize,
    },
    /// Set a range value (AT-SPI Value.CurrentValue write,
    /// UIA RangeValue.SetValue).
    SetValue {
        action_id: String,
        value: f64,
    },
    /// Select/deselect child `index` of a selection container.
    SelectChild {
        action_id: String,
        index: usize,
        mode: SelectMode,
    },
    SelectAll {
        action_id: String,
    },
    ClearSelection {
        action_id: String,
    },
}

impl A11yCommand {
    pub fn action_id(&self) -> &str {
        match self {
            A11yCommand::Activate { action_id }
            | A11yCommand::Focus { action_id }
            | A11yCommand::SetText { action_id, .. }
            | A11yCommand::SetTextSelection { action_id, .. }
            | A11yCommand::SetValue { action_id, .. }
            | A11yCommand::SelectChild { action_id, .. }
            | A11yCommand::SelectAll { action_id }
            | A11yCommand::ClearSelection { action_id } => action_id,
        }
    }
}

/// Live-region politeness for status announcements (AT-SPI
/// `Announcement`, UIA live region, NSAccessibility announcement).
/// `None` for ordinary nodes: only nodes the app explicitly marks
/// announce, so a constantly-changing status bar does not spam a
/// screen reader on every navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiveRegion {
    #[default]
    None,
    Polite,
    Assertive,
}

#[derive(Clone, Debug, PartialEq)]
pub struct A11yNode {
    pub id: u64,
    pub role: Role,
    pub name: String,
    pub value: Option<String>,
    pub bounds: Rect,
    pub state: A11yState,
    pub children: Vec<A11yNode>,
    /// Stable semantic identity for AT commands and automation ids
    /// (AT-SPI AccessibleId, UIA AutomationId, NSAccessibility
    /// identifier). `None` for purely structural nodes.
    pub action_id: Option<String>,
    /// Range payload for ProgressBar/ScrollBar nodes.
    pub range: Option<RangeValue>,
    /// Text selection as character offsets `(start, end)`; equal
    /// values are a bare caret. TextField nodes only.
    pub text_selection: Option<(usize, usize)>,
    pub live: LiveRegion,
}

impl A11yNode {
    pub fn new(id: u64, role: Role, name: impl Into<String>, bounds: Rect) -> Self {
        Self {
            id,
            role,
            name: name.into(),
            value: None,
            bounds,
            state: A11yState::default(),
            children: Vec::new(),
            action_id: None,
            range: None,
            text_selection: None,
            live: LiveRegion::None,
        }
    }
    pub fn value(mut self, v: impl Into<String>) -> Self {
        self.value = Some(v.into());
        self
    }
    pub fn state(mut self, s: A11yState) -> Self {
        self.state = s;
        self
    }
    pub fn child(mut self, c: A11yNode) -> Self {
        self.children.push(c);
        self
    }
    pub fn children(mut self, cs: Vec<A11yNode>) -> Self {
        self.children = cs;
        self
    }
    pub fn action_id(mut self, id: impl Into<String>) -> Self {
        self.action_id = Some(id.into());
        self
    }
    pub fn range(mut self, range: RangeValue) -> Self {
        self.range = Some(range);
        self
    }
    pub fn text_selection(mut self, start: usize, end: usize) -> Self {
        self.text_selection = Some((start, end));
        self
    }
    pub fn live(mut self, live: LiveRegion) -> Self {
        self.live = live;
        self
    }

    /// True when AT can operate this node: it has a stable id and
    /// is not disabled. Bridges gate Action/Invoke advertisement
    /// on this (no silent advertising).
    pub fn is_actionable(&self) -> bool {
        self.action_id.is_some() && !self.state.disabled
    }

    pub fn find_by_action_id(&self, action_id: &str) -> Option<&A11yNode> {
        if self.action_id.as_deref() == Some(action_id) {
            return Some(self);
        }
        self.children
            .iter()
            .find_map(|c| c.find_by_action_id(action_id))
    }

    /// Parent of the node with numeric `id`, if present.
    pub fn parent_of(&self, id: u64) -> Option<&A11yNode> {
        if self.children.iter().any(|c| c.id == id) {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.parent_of(id))
    }

    pub fn find(&self, id: u64) -> Option<&A11yNode> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(id))
    }

    /// Depth-first flattening (pre-order), as platform bridges walk it.
    pub fn flatten<'a>(&'a self, out: &mut Vec<&'a A11yNode>) {
        out.push(self);
        for c in &self.children {
            c.flatten(out);
        }
    }

    pub fn is_focusable(&self) -> bool {
        !self.state.disabled
            && matches!(
                self.role,
                Role::Button
                    | Role::ToggleButton
                    | Role::CheckBox
                    | Role::RadioButton
                    | Role::TextField
                    | Role::ListItem
                    | Role::TreeItem
                    | Role::Tab
                    | Role::MenuItem
                    | Role::Link
            )
    }

    pub fn focusable_ids(&self, out: &mut Vec<u64>) {
        if self.is_focusable() {
            out.push(self.id);
        }
        for c in &self.children {
            c.focusable_ids(out);
        }
    }
}

/// Incremental builder with auto-assigned ids.
#[derive(Default)]
pub struct A11yTreeBuilder {
    next_id: u64,
    root: Option<A11yNode>,
}

impl A11yTreeBuilder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
    pub fn node(&mut self, role: Role, name: impl Into<String>, bounds: Rect) -> A11yNode {
        let id = self.next_id();
        A11yNode::new(id, role, name, bounds)
    }
    pub fn set_root(&mut self, root: A11yNode) {
        self.root = Some(root);
    }
    pub fn build(self) -> Option<A11yNode> {
        self.root
    }
}

/// The bridge/app rendezvous: latest tree snapshot (app writes,
/// bridges read) plus the AT command queue (bridges write, app
/// drains on the UI thread). Clone-cheap handle.
#[derive(Clone, Default)]
pub struct A11yShared {
    tree: Arc<RwLock<(Option<A11yNode>, u64)>>,
    commands: Arc<Mutex<VecDeque<A11yCommand>>>,
}

impl A11yShared {
    pub fn new() -> A11yShared {
        A11yShared::default()
    }

    /// Publish a fresh snapshot. Cheap enough per redraw (tens of
    /// nodes); bumps the generation so bridges can tell a stale
    /// provider/element from a current one.
    pub fn set(&self, tree: A11yNode) {
        let mut guard = self.tree.write().unwrap_or_else(|e| e.into_inner());
        guard.0 = Some(tree);
        guard.1 = guard.1.wrapping_add(1);
    }

    /// Latest snapshot and its generation.
    pub fn snapshot(&self) -> (Option<A11yNode>, u64) {
        let guard = self.tree.read().unwrap_or_else(|e| e.into_inner());
        (guard.0.clone(), guard.1)
    }

    /// Queue an AT command for the app. Bounded: a misbehaving or
    /// racing AT client cannot grow this without limit; excess
    /// commands are dropped (the newest state is in the snapshot).
    pub fn push_command(&self, command: A11yCommand) {
        const MAX_PENDING: usize = 256;
        let mut guard = self.commands.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < MAX_PENDING {
            guard.push_back(command);
        }
    }

    /// Take all pending commands (app UI thread, once per frame).
    pub fn drain_commands(&self) -> Vec<A11yCommand> {
        let mut guard = self.commands.lock().unwrap_or_else(|e| e.into_inner());
        guard.drain(..).collect()
    }

    pub fn pending_commands(&self) -> usize {
        self.commands
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_find_flatten_focusable() {
        let mut b = A11yTreeBuilder::new();
        let item = b
            .node(Role::ListItem, "file.txt", Rect::new(0.0, 0.0, 100.0, 30.0))
            .state(A11yState {
                selected: true,
                ..Default::default()
            });
        let item_id = item.id;
        let btn = b.node(Role::Button, "Open", Rect::new(0.0, 40.0, 80.0, 30.0));
        let disabled = b
            .node(Role::Button, "Delete", Rect::new(0.0, 80.0, 80.0, 30.0))
            .state(A11yState {
                disabled: true,
                ..Default::default()
            });
        let root = b
            .node(
                Role::Window,
                "CrabbyFiles",
                Rect::new(0.0, 0.0, 800.0, 600.0),
            )
            .children(vec![item, btn, disabled]);
        b.set_root(root);
        let tree = b.build().unwrap();
        assert_eq!(tree.find(item_id).unwrap().name, "file.txt");
        assert!(tree.find(9999).is_none());
        let mut flat = Vec::new();
        tree.flatten(&mut flat);
        assert_eq!(flat.len(), 4);
        let mut focusable = Vec::new();
        tree.focusable_ids(&mut focusable);
        assert_eq!(focusable.len(), 2); // list item + enabled button
    }

    #[test]
    fn shared_snapshot_and_command_queue() {
        let shared = A11yShared::new();
        assert_eq!(shared.snapshot(), (None, 0));
        let node = A11yNode::new(1, Role::Button, "Open", Rect::ZERO).action_id("nav.open");
        assert!(node.is_actionable());
        let disabled = A11yNode::new(2, Role::Button, "Back", Rect::ZERO)
            .action_id("nav.back")
            .state(A11yState {
                disabled: true,
                ..Default::default()
            });
        assert!(!disabled.is_actionable());
        let root = A11yNode::new(0, Role::Window, "W", Rect::ZERO).children(vec![node, disabled]);
        assert_eq!(root.find_by_action_id("nav.back").unwrap().id, 2);
        assert_eq!(root.parent_of(2).unwrap().id, 0);
        shared.set(root);
        let (snap, gen) = shared.snapshot();
        assert_eq!(gen, 1);
        assert!(snap.is_some());
        shared.push_command(A11yCommand::Activate {
            action_id: "nav.open".into(),
        });
        shared.push_command(A11yCommand::SetValue {
            action_id: "list.scroll".into(),
            value: 0.5,
        });
        assert_eq!(shared.pending_commands(), 2);
        let drained = shared.drain_commands();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].action_id(), "nav.open");
        assert!(shared.drain_commands().is_empty());
        // Queue is bounded.
        for _ in 0..300 {
            shared.push_command(A11yCommand::Focus {
                action_id: "x".into(),
            });
        }
        assert_eq!(shared.pending_commands(), 256);
    }

    #[test]
    fn range_clamps() {
        let r = RangeValue::new(150.0, 0.0, 100.0);
        assert_eq!(r.clamped_value(), 100.0);
    }
}

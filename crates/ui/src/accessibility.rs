//! Accessibility tree types: roles, names, states, bounds, tree builder.
//! Platform bridges (UIA / AT-SPI) consume this tree; it is UI-framework pure.

use foundation::Rect;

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

#[derive(Clone, Debug)]
pub struct A11yNode {
    pub id: u64,
    pub role: Role,
    pub name: String,
    pub value: Option<String>,
    pub bounds: Rect,
    pub state: A11yState,
    pub children: Vec<A11yNode>,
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
}

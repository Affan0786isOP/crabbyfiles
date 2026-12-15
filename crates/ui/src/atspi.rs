//! AT-SPI2 bridge groundwork: map the accessibility tree to AT-SPI roles
//! and states, and build D-Bus reply payloads for the
//! `org.a11y.atspi.Accessible` / `Component` interfaces.
//!
//! Everything here is a pure function of an [`A11yNode`]. The runtime
//! that serves these payloads on the accessibility bus is
//! [`crate::atspi_server`] (Unix only); see `docs/ACCESSIBILITY.md` for
//! the honest status and the remaining plan. Payloads are
//! [`platform::dbus::Value`]s, handed to `Message::method_return` by the
//! server's dispatcher.
//!
//! AT-SPI object references are `(so)` structs: the application's unique
//! bus name (e.g. `:1.42`) and an object path. Ours are
//! `/org/a11y/atspi/accessible/<node id>`; the null reference is
//! `("", "/org/a11y/atspi/null")`, as other toolkits emit.

use crate::accessibility::{A11yNode, Role};
use platform::dbus::Value;

/// `org.a11y.atspi.Accessible` interface name.
pub const IFACE_ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
/// `org.a11y.atspi.Component` interface name.
pub const IFACE_COMPONENT: &str = "org.a11y.atspi.Component";
/// `org.a11y.atspi.Action` interface name.
pub const IFACE_ACTION: &str = "org.a11y.atspi.Action";
/// `org.a11y.atspi.Text` interface name.
pub const IFACE_TEXT: &str = "org.a11y.atspi.Text";
/// `org.a11y.atspi.EditableText` interface name.
pub const IFACE_EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
/// `org.a11y.atspi.Value` interface name.
pub const IFACE_VALUE: &str = "org.a11y.atspi.Value";
/// `org.a11y.atspi.Selection` interface name.
pub const IFACE_SELECTION: &str = "org.a11y.atspi.Selection";
/// `org.a11y.atspi.Application` interface name (the root object).
pub const IFACE_APPLICATION: &str = "org.a11y.atspi.Application";
/// `org.a11y.atspi.Cache` interface name (the root object).
pub const IFACE_CACHE: &str = "org.a11y.atspi.Cache";
/// `org.a11y.atspi.Socket` interface name (registry embedding).
pub const IFACE_SOCKET: &str = "org.a11y.atspi.Socket";

/// Object path prefix for our accessible objects.
pub const OBJECT_PATH_PREFIX: &str = "/org/a11y/atspi/accessible";
/// Object path of the application root object, per AT-SPI convention.
pub const ROOT_OBJECT_PATH: &str = "/org/a11y/atspi/accessible/root";
/// The AT-SPI null object path.
pub const NULL_OBJECT_PATH: &str = "/org/a11y/atspi/null";

/// AT-SPI role (`AtspiRole` in at-spi2-core). Only the roles we map to
/// are defined; numeric values are the wire values returned by `GetRole`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum AtspiRole {
    CheckBox = 7,
    Dialog = 16,
    Frame = 23,
    Image = 27,
    Label = 29,
    List = 31,
    ListItem = 32,
    Menu = 33,
    MenuItem = 35,
    PageTab = 37,
    PageTabList = 38,
    ProgressBar = 42,
    PushButton = 43,
    RadioButton = 44,
    ScrollBar = 48,
    StatusBar = 54,
    ToggleButton = 62,
    ToolBar = 63,
    Tree = 65,
    Entry = 79,
    Link = 88,
    TreeItem = 91,
    Grouping = 99,
    /// The application root object (not produced from a tree [`Role`];
    /// the bridge synthesizes it above the window node).
    Application = 75,
}

impl AtspiRole {
    pub fn value(self) -> u32 {
        self as u32
    }

    /// Unlocalized role name, as returned by `GetRoleName`.
    pub fn name(self) -> &'static str {
        match self {
            AtspiRole::CheckBox => "check box",
            AtspiRole::Dialog => "dialog",
            AtspiRole::Frame => "frame",
            AtspiRole::Image => "image",
            AtspiRole::Label => "label",
            AtspiRole::List => "list",
            AtspiRole::ListItem => "list item",
            AtspiRole::Menu => "menu",
            AtspiRole::MenuItem => "menu item",
            AtspiRole::PageTab => "page tab",
            AtspiRole::PageTabList => "page tab list",
            AtspiRole::ProgressBar => "progress bar",
            AtspiRole::PushButton => "push button",
            AtspiRole::RadioButton => "radio button",
            AtspiRole::ScrollBar => "scroll bar",
            AtspiRole::StatusBar => "status bar",
            AtspiRole::ToggleButton => "toggle button",
            AtspiRole::ToolBar => "tool bar",
            AtspiRole::Tree => "tree",
            AtspiRole::Entry => "entry",
            AtspiRole::Link => "link",
            AtspiRole::TreeItem => "tree item",
            AtspiRole::Grouping => "grouping",
            AtspiRole::Application => "application",
        }
    }

    pub fn from_role(role: Role) -> AtspiRole {
        match role {
            // A top-level window is a "frame" in AT-SPI (as in GTK); the
            // application object above it is added by the bus bridge.
            Role::Window => AtspiRole::Frame,
            Role::Button => AtspiRole::PushButton,
            Role::ToggleButton => AtspiRole::ToggleButton,
            Role::CheckBox => AtspiRole::CheckBox,
            Role::RadioButton => AtspiRole::RadioButton,
            Role::TextField => AtspiRole::Entry,
            Role::Label => AtspiRole::Label,
            Role::List => AtspiRole::List,
            Role::ListItem => AtspiRole::ListItem,
            Role::Tree => AtspiRole::Tree,
            Role::TreeItem => AtspiRole::TreeItem,
            Role::Tab => AtspiRole::PageTab,
            Role::TabList => AtspiRole::PageTabList,
            Role::Menu => AtspiRole::Menu,
            Role::MenuItem => AtspiRole::MenuItem,
            Role::Dialog => AtspiRole::Dialog,
            Role::ProgressBar => AtspiRole::ProgressBar,
            Role::ScrollBar => AtspiRole::ScrollBar,
            Role::Toolbar => AtspiRole::ToolBar,
            Role::StatusBar => AtspiRole::StatusBar,
            Role::Image => AtspiRole::Image,
            Role::Link => AtspiRole::Link,
            Role::Group => AtspiRole::Grouping,
        }
    }
}

/// AT-SPI state (`AtspiStateType`). Only states we emit are defined;
/// numeric values are the wire values returned by `GetState` (`au`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum AtspiState {
    Active = 1,
    Checked = 4,
    Editable = 7,
    Enabled = 8,
    Expandable = 9,
    Expanded = 10,
    Focusable = 11,
    Focused = 12,
    Modal = 16,
    MultiSelectable = 18,
    Selectable = 22,
    Selected = 23,
    Sensitive = 24,
    Showing = 25,
    SingleLine = 26,
    Visible = 30,
    Checkable = 41,
}

impl AtspiState {
    pub fn value(self) -> u32 {
        self as u32
    }
}

fn role_is_focusable(role: Role) -> bool {
    // Mirrors A11yNode::is_focusable, minus the disabled check: a disabled
    // control is still focusable in AT-SPI, it just loses Enabled/Sensitive.
    matches!(
        role,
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

/// Map a node's role + state to AT-SPI states, sorted by wire value.
///
/// Notes on judgment calls:
/// - `Showing`/`Visible` are emitted when the node has non-empty bounds;
///   the tree has no separate hidden flag yet.
/// - `read_only` is expressed by the *absence* of `Editable` on a text
///   field (there is no long-standing read-only state in the classic
///   `AtspiStateType` numbering we target).
/// - `Checked` is only emitted for checkable roles (check box, radio
///   button, toggle button); callers must not park unrelated flags
///   (e.g. a pinned tab) in `checked`.
pub fn states_for(node: &A11yNode) -> Vec<AtspiState> {
    let s = &node.state;
    let mut states = Vec::new();
    if node.bounds.width() > 0.0 && node.bounds.height() > 0.0 {
        states.push(AtspiState::Showing);
        states.push(AtspiState::Visible);
    }
    if !s.disabled {
        states.push(AtspiState::Enabled);
        states.push(AtspiState::Sensitive);
    }
    if role_is_focusable(node.role) {
        states.push(AtspiState::Focusable);
    }
    if s.focused {
        states.push(AtspiState::Focused);
        if matches!(node.role, Role::Window | Role::Dialog) {
            states.push(AtspiState::Active);
        }
    }
    if matches!(
        node.role,
        Role::CheckBox | Role::RadioButton | Role::ToggleButton
    ) {
        states.push(AtspiState::Checkable);
        if s.checked {
            states.push(AtspiState::Checked);
        }
    }
    if matches!(
        node.role,
        Role::ListItem | Role::TreeItem | Role::Tab | Role::MenuItem
    ) {
        states.push(AtspiState::Selectable);
    }
    // Selected also applies to the active sort header (a push button):
    // without this its `selected` flag was silently dropped on the wire.
    if s.selected
        && matches!(
            node.role,
            Role::ListItem
                | Role::TreeItem
                | Role::Tab
                | Role::MenuItem
                | Role::Button
                | Role::ToggleButton
        )
    {
        states.push(AtspiState::Selected);
    }
    if s.multi_selectable {
        states.push(AtspiState::MultiSelectable);
    }
    if matches!(node.role, Role::TreeItem | Role::Menu) && !node.children.is_empty() {
        states.push(AtspiState::Expandable);
        if s.expanded {
            states.push(AtspiState::Expanded);
        }
    }
    if node.role == Role::TextField {
        states.push(AtspiState::SingleLine);
        if !s.read_only && !s.disabled {
            states.push(AtspiState::Editable);
        }
    }
    if node.role == Role::Dialog {
        states.push(AtspiState::Modal);
    }
    states.sort_by_key(|state| state.value());
    states.dedup();
    states
}

/// D-Bus object path for a node id.
pub fn object_path(id: u64) -> String {
    format!("{OBJECT_PATH_PREFIX}/{id}")
}

/// An AT-SPI object reference `(so)`: bus name + object path.
pub fn object_ref(bus_name: &str, id: u64) -> Value {
    Value::Struct(vec![
        Value::String(bus_name.to_string()),
        Value::ObjectPath(object_path(id)),
    ])
}

/// The null object reference `("", "/org/a11y/atspi/null")`.
pub fn null_ref() -> Value {
    Value::Struct(vec![
        Value::String(String::new()),
        Value::ObjectPath(NULL_OBJECT_PATH.to_string()),
    ])
}

/// `GetRole() -> u`
pub fn get_role_reply(node: &A11yNode) -> Value {
    Value::UInt32(AtspiRole::from_role(node.role).value())
}

/// `GetRoleName() -> s` (unlocalized; localized names need i18n wiring).
pub fn get_role_name_reply(node: &A11yNode) -> Value {
    Value::String(AtspiRole::from_role(node.role).name().to_string())
}

/// The `Name` property value (`s`). On the wire this is read through
/// `org.freedesktop.DBus.Properties.Get`, which wraps it in a variant;
/// see [`property_reply`].
pub fn get_name_reply(node: &A11yNode) -> Value {
    Value::String(node.name.clone())
}

/// Wrap a property value the way `Properties.Get` returns it: `v`.
pub fn property_reply(value: Value) -> Value {
    Value::variant(value).expect("property value has a valid signature")
}

/// `ChildCount` property value (`i`).
pub fn get_child_count_reply(node: &A11yNode) -> Value {
    Value::Int32(node.children.len() as i32)
}

/// `GetChildren() -> a(so)`
pub fn get_children_reply(node: &A11yNode, bus_name: &str) -> Value {
    Value::array(
        "(so)",
        node.children
            .iter()
            .map(|child| object_ref(bus_name, child.id))
            .collect(),
    )
}

/// `GetChildAtIndex(i) -> (so)`; `None` for an out-of-range index (the
/// bridge turns that into an error reply).
pub fn get_child_at_index_reply(node: &A11yNode, bus_name: &str, index: i32) -> Option<Value> {
    let child = node.children.get(usize::try_from(index).ok()?)?;
    Some(object_ref(bus_name, child.id))
}

/// `Parent` property value (`(so)`); null reference for the root.
pub fn get_parent_reply(parent: Option<&A11yNode>, bus_name: &str) -> Value {
    match parent {
        Some(parent) => object_ref(bus_name, parent.id),
        None => null_ref(),
    }
}

/// `GetState() -> au`
pub fn get_state_reply(node: &A11yNode) -> Value {
    Value::array(
        "u",
        states_for(node)
            .into_iter()
            .map(|state| Value::UInt32(state.value()))
            .collect(),
    )
}

/// `GetAttributes() -> a{ss}`. We expose the node id so tools can correlate
/// objects with our tree; more attributes (e.g. `level` for tree items)
/// can be added as the tree grows fields for them.
pub fn get_attributes_reply(node: &A11yNode) -> Value {
    Value::dict(
        "s",
        "s",
        vec![(
            Value::String("id".to_string()),
            Value::String(node.id.to_string()),
        )],
    )
}

/// Interfaces a node *would* implement once the corresponding handlers
/// exist, by role. This is the planned mapping only: the runtime server
/// must not advertise these until they answer (see
/// [`served_interfaces_for`], which is what `GetInterfaces` returns).
pub fn interfaces_for(node: &A11yNode) -> Vec<&'static str> {
    let mut ifaces = vec![IFACE_ACCESSIBLE, IFACE_COMPONENT];
    match node.role {
        Role::Button
        | Role::ToggleButton
        | Role::CheckBox
        | Role::RadioButton
        | Role::Link
        | Role::MenuItem
        | Role::Tab
        | Role::ListItem
        | Role::TreeItem => ifaces.push(IFACE_ACTION),
        Role::TextField => {
            ifaces.push(IFACE_TEXT);
            if !node.state.read_only {
                ifaces.push(IFACE_EDITABLE_TEXT);
            }
        }
        Role::ProgressBar | Role::ScrollBar => ifaces.push(IFACE_VALUE),
        Role::List | Role::Tree | Role::TabList => ifaces.push(IFACE_SELECTION),
        _ => {}
    }
    ifaces
}

/// Interfaces the runtime server actually answers for a node today.
/// No silent advertising: Action/Text/EditableText/Value/Selection stay
/// unclaimed until their handlers are wired to the app.
pub fn served_interfaces_for(_node: &A11yNode) -> Vec<&'static str> {
    vec![IFACE_ACCESSIBLE, IFACE_COMPONENT]
}

/// `Description` property value (`s`): the node's value (file kind/size,
/// place path, field contents, status detail). Without this the value
/// built into the tree never reached the wire at all.
pub fn get_description_reply(node: &A11yNode) -> Value {
    Value::String(node.value.clone().unwrap_or_default())
}

/// `GetInterfaces() -> as` (planned mapping; the server overrides with
/// [`served_interfaces_for`]).
pub fn get_interfaces_reply(node: &A11yNode) -> Value {
    Value::array(
        "s",
        interfaces_for(node)
            .into_iter()
            .map(|iface| Value::String(iface.to_string()))
            .collect(),
    )
}

/// `Component.GetExtents(coord_type) -> (iiii)`: x, y, width, height in
/// window coordinates (the tree's bounds), rounded to whole pixels. The
/// coordinate-type argument (screen/window/parent) is the bridge's
/// concern once window positions are known.
pub fn get_extents_reply(node: &A11yNode) -> Value {
    Value::Struct(vec![
        Value::Int32(node.bounds.x().round() as i32),
        Value::Int32(node.bounds.y().round() as i32),
        Value::Int32(node.bounds.width().round() as i32),
        Value::Int32(node.bounds.height().round() as i32),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::{A11yState, A11yTreeBuilder};
    use foundation::Rect;
    use platform::dbus::{decode_values, encode_body, signature_of, Endian};

    fn sample_tree() -> A11yNode {
        let mut b = A11yTreeBuilder::new();
        let item = b
            .node(
                Role::ListItem,
                "file.txt",
                Rect::new(240.0, 96.0, 600.0, 36.0),
            )
            .state(A11yState {
                selected: true,
                focused: true,
                ..Default::default()
            });
        let check = b
            .node(
                Role::CheckBox,
                "Show hidden",
                Rect::new(16.0, 500.0, 140.0, 24.0),
            )
            .state(A11yState {
                checked: true,
                ..Default::default()
            });
        let field = b
            .node(
                Role::TextField,
                "Search",
                Rect::new(600.0, 12.0, 236.0, 36.0),
            )
            .value("photo");
        let list = b
            .node(Role::List, "Files", Rect::new(232.0, 96.0, 700.0, 500.0))
            .children(vec![item]);
        b.node(
            Role::Window,
            "CrabbyFiles",
            Rect::new(0.0, 0.0, 1180.0, 760.0),
        )
        .children(vec![list, check, field])
    }

    #[test]
    fn role_mapping_and_names() {
        assert_eq!(AtspiRole::from_role(Role::Window), AtspiRole::Frame);
        assert_eq!(AtspiRole::from_role(Role::Button).value(), 43);
        assert_eq!(AtspiRole::from_role(Role::Button).name(), "push button");
        assert_eq!(AtspiRole::from_role(Role::TextField), AtspiRole::Entry);
        assert_eq!(AtspiRole::from_role(Role::Tab).value(), 37);
        assert_eq!(AtspiRole::from_role(Role::Group), AtspiRole::Grouping);
        // Every UI role maps somewhere with a non-empty name.
        for role in [
            Role::Window,
            Role::Button,
            Role::ToggleButton,
            Role::CheckBox,
            Role::RadioButton,
            Role::TextField,
            Role::Label,
            Role::List,
            Role::ListItem,
            Role::Tree,
            Role::TreeItem,
            Role::Tab,
            Role::TabList,
            Role::Menu,
            Role::MenuItem,
            Role::Dialog,
            Role::ProgressBar,
            Role::ScrollBar,
            Role::Toolbar,
            Role::StatusBar,
            Role::Image,
            Role::Link,
            Role::Group,
        ] {
            assert!(!AtspiRole::from_role(role).name().is_empty());
        }
    }

    #[test]
    fn state_mapping() {
        let tree = sample_tree();
        let list = &tree.children[0];
        let item = &list.children[0];
        let states = states_for(item);
        for expected in [
            AtspiState::Enabled,
            AtspiState::Sensitive,
            AtspiState::Focusable,
            AtspiState::Focused,
            AtspiState::Selectable,
            AtspiState::Selected,
            AtspiState::Showing,
            AtspiState::Visible,
        ] {
            assert!(states.contains(&expected), "missing {expected:?}");
        }
        // Sorted by wire value, no duplicates.
        let values: Vec<u32> = states.iter().map(|s| s.value()).collect();
        let mut sorted = values.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(values, sorted);

        let check = &tree.children[1];
        let states = states_for(check);
        assert!(states.contains(&AtspiState::Checkable));
        assert!(states.contains(&AtspiState::Checked));

        let field = &tree.children[2];
        let states = states_for(field);
        assert!(states.contains(&AtspiState::Editable));
        assert!(states.contains(&AtspiState::SingleLine));

        // Disabled + read-only + empty bounds.
        let mut node = A11yNode::new(99, Role::TextField, "Address", Rect::ZERO);
        node.state = A11yState {
            disabled: true,
            read_only: true,
            ..Default::default()
        };
        let states = states_for(&node);
        assert!(!states.contains(&AtspiState::Enabled));
        assert!(!states.contains(&AtspiState::Sensitive));
        assert!(!states.contains(&AtspiState::Editable));
        assert!(!states.contains(&AtspiState::Showing));
        assert!(states.contains(&AtspiState::Focusable));
    }

    #[test]
    fn reply_payloads_have_atspi_signatures() {
        let tree = sample_tree();
        let bus = ":1.42";
        let cases: Vec<(Value, &str)> = vec![
            (get_role_reply(&tree), "u"),
            (get_role_name_reply(&tree), "s"),
            (get_name_reply(&tree), "s"),
            (property_reply(get_name_reply(&tree)), "v"),
            (get_child_count_reply(&tree), "i"),
            (get_children_reply(&tree, bus), "a(so)"),
            (get_child_at_index_reply(&tree, bus, 0).unwrap(), "(so)"),
            (get_parent_reply(None, bus), "(so)"),
            (get_parent_reply(Some(&tree), bus), "(so)"),
            (get_state_reply(&tree), "au"),
            (get_attributes_reply(&tree), "a{ss}"),
            (get_interfaces_reply(&tree), "as"),
            (get_extents_reply(&tree), "(iiii)"),
        ];
        for (value, expected_sig) in cases {
            assert_eq!(value.signature().unwrap(), expected_sig);
            // And it survives the wire codec.
            let bytes = encode_body(std::slice::from_ref(&value), Endian::Little).unwrap();
            let decoded = decode_values(expected_sig, &bytes, Endian::Little).unwrap();
            assert_eq!(decoded, vec![value]);
        }
        assert_eq!(
            signature_of(&[get_children_reply(&tree, bus)]).unwrap(),
            "a(so)"
        );
    }

    #[test]
    fn children_and_parent_refs() {
        let tree = sample_tree();
        let Value::Array { items, .. } = get_children_reply(&tree, ":1.42") else {
            panic!("children must be an array");
        };
        assert_eq!(items.len(), 3);
        assert_eq!(
            items[0],
            Value::Struct(vec![
                Value::String(":1.42".into()),
                Value::ObjectPath(object_path(tree.children[0].id)),
            ])
        );
        assert!(get_child_at_index_reply(&tree, ":1.42", 3).is_none());
        assert!(get_child_at_index_reply(&tree, ":1.42", -1).is_none());
        assert_eq!(
            get_parent_reply(None, ":1.42"),
            Value::Struct(vec![
                Value::String(String::new()),
                Value::ObjectPath("/org/a11y/atspi/null".into()),
            ])
        );
    }

    #[test]
    fn interfaces_follow_role() {
        let tree = sample_tree();
        assert_eq!(
            interfaces_for(&tree),
            vec![IFACE_ACCESSIBLE, IFACE_COMPONENT]
        );
        let field = &tree.children[2];
        assert!(interfaces_for(field).contains(&IFACE_TEXT));
        assert!(interfaces_for(field).contains(&IFACE_EDITABLE_TEXT));
        let list = &tree.children[0];
        assert!(interfaces_for(list).contains(&IFACE_SELECTION));
        let item = &list.children[0];
        assert!(interfaces_for(item).contains(&IFACE_ACTION));
    }

    #[test]
    fn toggle_multi_selected_and_description() {
        // Toggle button: role 62, checkable + checked + focusable.
        let toggle = A11yNode::new(
            1,
            Role::ToggleButton,
            "Preview",
            Rect::new(0.0, 0.0, 40.0, 30.0),
        )
        .state(A11yState {
            checked: true,
            ..Default::default()
        });
        assert_eq!(AtspiRole::from_role(Role::ToggleButton).value(), 62);
        assert_eq!(
            AtspiRole::from_role(Role::ToggleButton).name(),
            "toggle button"
        );
        let states = states_for(&toggle);
        for expected in [
            AtspiState::Checkable,
            AtspiState::Checked,
            AtspiState::Focusable,
        ] {
            assert!(states.contains(&expected), "missing {expected:?}");
        }
        assert!(toggle.is_focusable());
        assert!(interfaces_for(&toggle).contains(&IFACE_ACTION));
        // ...but Action is not served yet, so it must not be advertised.
        assert_eq!(
            served_interfaces_for(&toggle),
            vec![IFACE_ACCESSIBLE, IFACE_COMPONENT]
        );

        // Active sort header: selected push button keeps Selected.
        let sort = A11yNode::new(
            2,
            Role::Button,
            "Sort by Name",
            Rect::new(0.0, 0.0, 80.0, 30.0),
        )
        .state(A11yState {
            selected: true,
            ..Default::default()
        });
        assert!(states_for(&sort).contains(&AtspiState::Selected));

        // Multi-selectable file list; single-select list stays clean.
        let list = A11yNode::new(3, Role::List, "Files", Rect::new(0.0, 0.0, 400.0, 300.0)).state(
            A11yState {
                multi_selectable: true,
                ..Default::default()
            },
        );
        assert_eq!(AtspiState::MultiSelectable.value(), 18);
        assert!(states_for(&list).contains(&AtspiState::MultiSelectable));
        let single = A11yNode::new(4, Role::List, "Places", Rect::new(0.0, 0.0, 200.0, 300.0));
        assert!(!states_for(&single).contains(&AtspiState::MultiSelectable));

        // Value reaches the wire as Description; absent value is empty.
        let item = A11yNode::new(5, Role::ListItem, "a.txt", Rect::new(0.0, 0.0, 100.0, 30.0))
            .value("Text, 12 B");
        assert_eq!(
            get_description_reply(&item),
            Value::String("Text, 12 B".into())
        );
        assert_eq!(get_description_reply(&single), Value::String(String::new()));
    }

    #[test]
    fn extents_round_bounds() {
        let node = A11yNode::new(1, Role::Button, "Open", Rect::new(10.4, 20.6, 80.2, 29.5));
        assert_eq!(
            get_extents_reply(&node),
            Value::Struct(vec![
                Value::Int32(10),
                Value::Int32(21),
                Value::Int32(80),
                Value::Int32(30),
            ])
        );
    }
}

//! UI engine: layout, widgets, theme, focus, virtualized lists, menus,
//! tabs, dialogs, animation, accessibility tree.
//! Depends only on our foundation/render/text crates (std only overall).

pub mod accessibility;
pub mod animation;
pub mod dialog;
pub mod focus;
pub mod layout;
pub mod list;
pub mod menu;
pub mod plugin;
pub mod tabs;
pub mod theme;
pub mod widgets;

pub use accessibility::{A11yNode, A11yState, A11yTreeBuilder, Role};
pub use animation::{Easing, Spring, Tween};
pub use dialog::{Dialog, DialogButton, DialogKey, DialogOutcome, DialogStack};
pub use focus::{FocusManager, WidgetId};
pub use layout::{Direction, Edges, LayoutNode};
pub use list::VirtualList;
pub use menu::{ContextMenu, MenuEntry, MenuItem, MenuKey, MenuOutcome, TextDraw};
pub use plugin::{
    ActionContext, Capability, CommandRegistry, PermissionSet, PluginAction, PluginCommand,
    PluginError, PluginHost, PluginManifest, PluginOutcome, PluginRuntime,
};
pub use tabs::{Tab, TabBar};
pub use theme::{Theme, ThemeKind};
pub use widgets::{Button, ButtonState, Label, Node, TextField, Widget};

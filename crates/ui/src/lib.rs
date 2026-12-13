//! UI engine: layout, widgets, theme, focus, virtualized lists.
//! Depends only on our foundation/render/text crates (std only overall).

pub mod focus;
pub mod layout;
pub mod list;
pub mod theme;
pub mod widgets;

pub use focus::{FocusManager, WidgetId};
pub use layout::{Direction, Edges, LayoutNode};
pub use list::VirtualList;
pub use theme::{Theme, ThemeKind};
pub use widgets::{Button, ButtonState, Label, Node, TextField, Widget};

//! Retained widget tree + core widget state logic (Button, Label, TextField).
//! Painting is done by the app/engine walking the tree with `render`;
//! this module owns state and behavior so it is fully unit-testable.

use crate::density::UiScaleSettings;
use crate::focus::WidgetId;
use crate::layout::LayoutNode;
use crate::theme::Theme;
use foundation::{Rect, Size};
use render::Framebuffer;

pub trait Widget {
    fn id(&self) -> WidgetId;
    fn layout(&mut self) -> &mut LayoutNode;
    fn focusable(&self) -> bool {
        false
    }
    /// Paint background/foreground into the framebuffer at the laid-out rect.
    fn paint(&self, fb: &mut Framebuffer, theme: &Theme);
}

fn fill_rect(fb: &mut Framebuffer, rect: Rect, color: foundation::Color) {
    let (x0, y0) = (rect.x() as i32, rect.y() as i32);
    let (x1, y1) = (rect.right() as i32, rect.bottom() as i32);
    for y in y0..y1 {
        for x in x0..x1 {
            fb.set_pixel(x, y, color);
        }
    }
}

// ---------------------------------------------------------------- Button

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonState {
    Normal,
    Hover,
    Pressed,
    Disabled,
}

pub struct Button {
    pub id: WidgetId,
    pub label: String,
    pub state: ButtonState,
    pub layout: LayoutNode,
}

impl Button {
    pub fn new(id: WidgetId, label: impl Into<String>) -> Self {
        Self::with_density(id, label, UiScaleSettings::default())
    }

    /// Sized from the shared density model: label estimate plus
    /// `button_pad_x` on both sides (16px default, up from the
    /// old fixed 12px), `control_height` tall (36px default).
    pub fn with_density(id: WidgetId, label: impl Into<String>, settings: UiScaleSettings) -> Self {
        let label = label.into();
        let m = settings.metrics();
        let text_w = label.chars().count() as f32 * settings.body_font_size() * 0.57;
        let w = text_w + m.button_pad_x * 2.0;
        Self {
            id,
            label,
            state: ButtonState::Normal,
            layout: LayoutNode::leaf(Size::new(w, m.control_height)),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.state = if enabled {
            ButtonState::Normal
        } else {
            ButtonState::Disabled
        };
    }

    /// Returns true when a press completes (down then up inside) = click.
    pub fn mouse_down(&mut self) -> bool {
        if self.state == ButtonState::Disabled {
            return false;
        }
        self.state = ButtonState::Pressed;
        false
    }

    pub fn mouse_up(&mut self, inside: bool) -> bool {
        let clicked = self.state == ButtonState::Pressed && inside;
        if self.state != ButtonState::Disabled {
            self.state = if inside {
                ButtonState::Hover
            } else {
                ButtonState::Normal
            };
        }
        clicked
    }

    pub fn hover(&mut self, inside: bool) {
        if matches!(self.state, ButtonState::Normal | ButtonState::Hover) {
            self.state = if inside {
                ButtonState::Hover
            } else {
                ButtonState::Normal
            };
        }
    }
}

impl Widget for Button {
    fn id(&self) -> WidgetId {
        self.id
    }
    fn layout(&mut self) -> &mut LayoutNode {
        &mut self.layout
    }
    fn focusable(&self) -> bool {
        self.state != ButtonState::Disabled
    }
    fn paint(&self, fb: &mut Framebuffer, theme: &Theme) {
        let color = match self.state {
            ButtonState::Normal => theme.surface,
            ButtonState::Hover => theme.surface_hover,
            ButtonState::Pressed => theme.surface_selected,
            ButtonState::Disabled => theme.background,
        };
        fill_rect(fb, self.layout.rect, color);
    }
}

// ----------------------------------------------------------------- Label

pub struct Label {
    pub id: WidgetId,
    pub text: String,
    pub muted: bool,
    pub layout: LayoutNode,
}

impl Label {
    pub fn new(id: WidgetId, text: impl Into<String>) -> Self {
        let text = text.into();
        let w = text.chars().count() as f32 * 8.0;
        Self {
            id,
            text,
            muted: false,
            layout: LayoutNode::leaf(Size::new(w, 20.0)),
        }
    }
}

impl Widget for Label {
    fn id(&self) -> WidgetId {
        self.id
    }
    fn layout(&mut self) -> &mut LayoutNode {
        &mut self.layout
    }
    fn paint(&self, _fb: &mut Framebuffer, _theme: &Theme) {
        // Text glyphs are painted by the text engine pass.
    }
}

// ------------------------------------------------------------- TextField

/// Single-line text editing state: cursor/selection in byte offsets snapped
/// to grapheme boundaries (via crabby-text), undo/redo snapshots.
#[derive(Clone, Debug)]
pub struct TextField {
    pub id: WidgetId,
    pub placeholder: String,
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    pub layout: LayoutNode,
}

impl TextField {
    pub fn new(id: WidgetId, placeholder: impl Into<String>) -> Self {
        Self {
            id,
            placeholder: placeholder.into(),
            text: String::new(),
            cursor: 0,
            anchor: None,
            undo: Vec::new(),
            redo: Vec::new(),
            layout: LayoutNode::leaf(Size::new(
                240.0,
                UiScaleSettings::default().metrics().control_height,
            )),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn cursor(&self) -> usize {
        self.cursor
    }
    pub fn selection(&self) -> Option<(usize, usize)> {
        self.anchor
            .map(|a| (a.min(self.cursor), a.max(self.cursor)))
    }
    pub fn selected_text(&self) -> &str {
        match self.selection() {
            Some((s, e)) => &self.text[s..e],
            None => "",
        }
    }

    fn boundaries(&self) -> Vec<usize> {
        crabby_text::grapheme_boundaries(&self.text)
    }

    fn snap(&self, pos: usize) -> usize {
        let b = self.boundaries();
        b.iter().copied().filter(|&x| x <= pos).last().unwrap_or(0)
    }

    fn snapshot(&mut self) {
        self.undo.push((self.text.clone(), self.cursor));
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn delete_selection(&mut self) -> bool {
        if let Some((s, e)) = self.selection() {
            if s != e {
                self.text.replace_range(s..e, "");
                self.cursor = s;
                self.anchor = None;
                return true;
            }
        }
        self.anchor = None;
        false
    }

    pub fn insert(&mut self, s: &str) {
        let clean: String = s.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if clean.is_empty() {
            return;
        }
        self.snapshot();
        self.delete_selection();
        self.text.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
    }

    pub fn backspace(&mut self) {
        if self.selection().map(|(s, e)| s != e).unwrap_or(false) {
            self.snapshot();
            self.delete_selection();
            return;
        }
        let prev = self
            .boundaries()
            .iter()
            .copied()
            .filter(|&x| x < self.cursor)
            .last();
        if let Some(prev) = prev {
            self.snapshot();
            self.text.replace_range(prev..self.cursor, "");
            self.cursor = prev;
        }
    }

    pub fn delete(&mut self) {
        if self.selection().map(|(s, e)| s != e).unwrap_or(false) {
            self.snapshot();
            self.delete_selection();
            return;
        }
        let next = self.boundaries().iter().copied().find(|&x| x > self.cursor);
        if let Some(next) = next {
            self.snapshot();
            self.text.replace_range(self.cursor..next, "");
        }
    }

    /// Delete `before` bytes before and `after` bytes after the
    /// cursor (IME delete-surrounding-text), snapped to grapheme
    /// boundaries. One undo snapshot for the whole deletion.
    pub fn delete_surrounding(&mut self, before: usize, after: usize) {
        if before == 0 && after == 0 {
            return;
        }
        self.snapshot();
        self.anchor = None;
        let start = self.snap(self.cursor.saturating_sub(before));
        let end = {
            let target = (self.cursor + after).min(self.text.len());
            // Snap forward so a partial grapheme is fully removed.
            self.boundaries()
                .iter()
                .copied()
                .find(|&b| b >= target)
                .unwrap_or(self.text.len())
        };
        if end > start {
            self.text.replace_range(start..end, "");
        }
        self.cursor = start;
    }

    pub fn move_left(&mut self, extend: bool) {
        if !extend {
            if let Some((s, _)) = self.selection() {
                self.cursor = s;
                self.anchor = None;
                return;
            }
        } else if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        if let Some(prev) = self
            .boundaries()
            .iter()
            .copied()
            .filter(|&x| x < self.cursor)
            .last()
        {
            self.cursor = prev;
        }
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend {
            if let Some((_, e)) = self.selection() {
                self.cursor = e;
                self.anchor = None;
                return;
            }
        } else if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        if let Some(next) = self.boundaries().iter().copied().find(|&x| x > self.cursor) {
            self.cursor = next;
        }
    }

    pub fn home(&mut self, extend: bool) {
        if extend && self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        if !extend {
            self.anchor = None;
        }
        self.cursor = 0;
    }

    pub fn end(&mut self, extend: bool) {
        if extend && self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        if !extend {
            self.anchor = None;
        }
        self.cursor = self.text.len();
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
    }

    pub fn set_cursor(&mut self, pos: usize, extend: bool) {
        if extend && self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        if !extend {
            self.anchor = None;
        }
        self.cursor = self.snap(pos.min(self.text.len()));
    }

    pub fn set_text(&mut self, s: impl Into<String>) {
        self.text = s.into();
        self.cursor = self.text.len();
        self.anchor = None;
        self.undo.clear();
        self.redo.clear();
    }

    pub fn undo(&mut self) {
        if let Some((text, cursor)) = self.undo.pop() {
            self.redo.push((self.text.clone(), self.cursor));
            self.text = text;
            self.cursor = cursor.min(self.text.len());
            self.anchor = None;
        }
    }

    pub fn redo(&mut self) {
        if let Some((text, cursor)) = self.redo.pop() {
            self.undo.push((self.text.clone(), self.cursor));
            self.text = text;
            self.cursor = cursor.min(self.text.len());
            self.anchor = None;
        }
    }
}

impl Widget for TextField {
    fn id(&self) -> WidgetId {
        self.id
    }
    fn layout(&mut self) -> &mut LayoutNode {
        &mut self.layout
    }
    fn focusable(&self) -> bool {
        true
    }
    fn paint(&self, fb: &mut Framebuffer, theme: &Theme) {
        fill_rect(fb, self.layout.rect, theme.surface);
    }
}

// ------------------------------------------------------------ Node tree

/// Retained node tree: a widget plus children, laid out as one tree.
pub struct Node {
    pub widget: Box<dyn Widget>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(widget: Box<dyn Widget>) -> Self {
        Self {
            widget,
            children: Vec::new(),
        }
    }
    pub fn with_children(mut self, children: Vec<Node>) -> Self {
        self.children = children;
        self
    }
    pub fn paint_tree(&self, fb: &mut Framebuffer, theme: &Theme) {
        self.widget.paint(fb, theme);
        for child in &self.children {
            child.paint_tree(fb, theme);
        }
    }
    pub fn focusable_ids(&self, out: &mut Vec<WidgetId>) {
        if self.widget.focusable() {
            out.push(self.widget.id());
        }
        for child in &self.children {
            child.focusable_ids(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_click_lifecycle() {
        let mut b = Button::new(WidgetId(1), "Open");
        b.hover(true);
        assert_eq!(b.state, ButtonState::Hover);
        assert!(!b.mouse_down());
        assert!(b.mouse_up(true));
        b.mouse_down();
        assert!(!b.mouse_up(false));
        b.set_enabled(false);
        assert!(!b.mouse_down());
        assert!(!b.focusable());
    }

    #[test]
    fn button_size_follows_density_padding() {
        let d = Button::new(WidgetId(9), "Open");
        let c = Button::with_density(
            WidgetId(9),
            "Open",
            UiScaleSettings::new(crate::Density::Compact, 100, 100),
        );
        let l = Button::with_density(
            WidgetId(9),
            "Open",
            UiScaleSettings::new(crate::Density::Spacious, 150, 100),
        );
        assert_eq!(d.layout.intrinsic.height, 36.0);
        assert!(c.layout.intrinsic.width < d.layout.intrinsic.width);
        assert!(l.layout.intrinsic.width > d.layout.intrinsic.width);
        assert!(l.layout.intrinsic.height > d.layout.intrinsic.height);
    }

    #[test]
    fn textfield_edit_select_undo() {
        let mut f = TextField::new(WidgetId(2), "Search");
        f.insert("hello");
        f.insert(" world");
        assert_eq!(f.text(), "hello world");
        f.move_left(true);
        f.move_left(true);
        assert_eq!(f.selected_text(), "ld");
        f.backspace();
        assert_eq!(f.text(), "hello wor");
        f.undo();
        assert_eq!(f.text(), "hello world");
        f.redo();
        assert_eq!(f.text(), "hello wor");
        f.select_all();
        assert_eq!(f.selected_text(), "hello wor");
        f.insert("x\ny");
        assert_eq!(f.text(), "xy");
        f.home(false);
        f.delete();
        assert_eq!(f.text(), "y");
    }

    #[test]
    fn textfield_cursor_snaps_to_grapheme() {
        let mut f = TextField::new(WidgetId(3), "");
        f.set_text("aé"); // é may be 2 bytes
        f.set_cursor(2, false);
        assert!(f.text().is_char_boundary(f.cursor()));
    }
    #[test]
    fn textfield_delete_surrounding() {
        let mut f = TextField::new(WidgetId(4), "");
        f.set_text("hello world");
        f.set_cursor(5, false);
        f.delete_surrounding(2, 3); // removes "lo wo"
        assert_eq!(f.text(), "helrld");
        assert_eq!(f.cursor(), 3);
        f.undo();
        assert_eq!(f.text(), "hello world");
        // Byte counts landing inside a grapheme snap outward.
        let mut g = TextField::new(WidgetId(5), "");
        g.set_text("aé b"); // é = 2 bytes
        g.set_cursor(3, false); // after é
        g.delete_surrounding(1, 1); // 1 byte into é + the space
        assert_eq!(g.text(), "ab");
        assert_eq!(g.cursor(), 1);
        // Clamped at the ends.
        g.delete_surrounding(99, 99);
        assert_eq!(g.text(), "");
    }
}

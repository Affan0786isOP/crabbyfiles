//! Context menu widget: logic + rendering.
//!
//! The menu does not own fonts. Text is measured/drawn through the
//! [`TextDraw`] callback trait, implemented by the app with the text engine.

use crate::theme::Theme;
use foundation::{Color, Point, Rect};
use render::Painter;

/// Text measurement/drawing supplied by the host (app + text engine).
pub trait TextDraw {
    fn measure(&self, text: &str, size: f32) -> f32;
    /// Draw `text` with its baseline at (`x`, `y_baseline`).
    fn draw(
        &self,
        painter: &mut Painter,
        text: &str,
        x: f32,
        y_baseline: f32,
        size: f32,
        color: Color,
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub id: &'static str,
    pub label: String,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub checked: bool,
}

impl MenuItem {
    pub fn new(id: &'static str, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            shortcut: None,
            enabled: true,
            checked: false,
        }
    }
    pub fn shortcut(mut self, s: impl Into<String>) -> Self {
        self.shortcut = Some(s.into());
        self
    }
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
    pub fn checked(mut self, v: bool) -> Self {
        self.checked = v;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Item(MenuItem),
    Separator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Up,
    Down,
    Home,
    End,
    Enter,
    Space,
    Escape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    None,
    Dismissed,
    Activated(&'static str),
}

pub const ITEM_HEIGHT: f32 = 36.0;
pub const SEPARATOR_HEIGHT: f32 = 9.0;
pub const MENU_PADDING: f32 = 4.0;
pub const MENU_MIN_WIDTH: f32 = 224.0;

#[derive(Clone, Debug)]
pub struct ContextMenu {
    entries: Vec<MenuEntry>,
    highlighted: Option<usize>,
    position: Point,
    width: f32,
}

impl ContextMenu {
    pub fn new(entries: Vec<MenuEntry>) -> Self {
        let highlighted = entries
            .iter()
            .position(|e| matches!(e, MenuEntry::Item(i) if i.enabled));
        Self {
            entries,
            highlighted,
            position: Point::new(0.0, 0.0),
            width: MENU_MIN_WIDTH,
        }
    }

    pub fn entries(&self) -> &[MenuEntry] {
        &self.entries
    }
    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted
    }
    pub fn position(&self) -> Point {
        self.position
    }

    pub fn height(&self) -> f32 {
        MENU_PADDING * 2.0
            + self
                .entries
                .iter()
                .map(|e| match e {
                    MenuEntry::Item(_) => ITEM_HEIGHT,
                    MenuEntry::Separator => SEPARATOR_HEIGHT,
                })
                .sum::<f32>()
    }

    /// Size the menu to its content and clamp it inside `viewport`.
    pub fn open_at(&mut self, at: Point, viewport: Rect, text: &dyn TextDraw, font_size: f32) {
        let mut w = MENU_MIN_WIDTH;
        for e in &self.entries {
            if let MenuEntry::Item(i) = e {
                let mut need = 52.0 + text.measure(&i.label, font_size);
                if let Some(s) = &i.shortcut {
                    need += 24.0 + text.measure(s, font_size);
                }
                w = w.max(need);
            }
        }
        self.width = w;
        let h = self.height();
        let x =
            at.x.min(viewport.right() - w - 8.0)
                .max(viewport.left() + 8.0);
        let y =
            at.y.min(viewport.bottom() - h - 8.0)
                .max(viewport.top() + 8.0);
        self.position = Point::new(x, y);
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(self.position.x, self.position.y, self.width, self.height())
    }

    pub fn item_rect(&self, index: usize) -> Option<Rect> {
        let mut y = self.position.y + MENU_PADDING;
        for (i, e) in self.entries.iter().enumerate() {
            let h = match e {
                MenuEntry::Item(_) => ITEM_HEIGHT,
                MenuEntry::Separator => SEPARATOR_HEIGHT,
            };
            if i == index {
                return Some(Rect::new(
                    self.position.x + MENU_PADDING,
                    y,
                    self.width - MENU_PADDING * 2.0,
                    h,
                ));
            }
            y += h;
        }
        None
    }

    fn selectable(&self, i: usize) -> bool {
        matches!(self.entries.get(i), Some(MenuEntry::Item(item)) if item.enabled)
    }

    fn step(&mut self, dir: isize) {
        if self.entries.is_empty() {
            return;
        }
        let n = self.entries.len() as isize;
        let mut i = self
            .highlighted
            .map(|h| h as isize)
            .unwrap_or(if dir > 0 { -1 } else { 0 });
        for _ in 0..n {
            i = (i + dir).rem_euclid(n);
            if self.selectable(i as usize) {
                self.highlighted = Some(i as usize);
                return;
            }
        }
        self.highlighted = None;
    }

    pub fn handle_key(&mut self, key: MenuKey) -> MenuOutcome {
        match key {
            MenuKey::Down => {
                self.step(1);
                MenuOutcome::None
            }
            MenuKey::Up => {
                self.step(-1);
                MenuOutcome::None
            }
            MenuKey::Home => {
                self.highlighted = (0..self.entries.len()).find(|&i| self.selectable(i));
                MenuOutcome::None
            }
            MenuKey::End => {
                self.highlighted = (0..self.entries.len()).rev().find(|&i| self.selectable(i));
                MenuOutcome::None
            }
            MenuKey::Enter | MenuKey::Space => match self.highlighted {
                Some(i) if self.selectable(i) => match &self.entries[i] {
                    MenuEntry::Item(item) => MenuOutcome::Activated(item.id),
                    MenuEntry::Separator => MenuOutcome::None,
                },
                _ => MenuOutcome::None,
            },
            MenuKey::Escape => MenuOutcome::Dismissed,
        }
    }

    /// Hover sync. Returns true if highlight changed.
    pub fn mouse_move(&mut self, p: Point) -> bool {
        for i in 0..self.entries.len() {
            if self.selectable(i) {
                if let Some(r) = self.item_rect(i) {
                    if r.contains(p) {
                        let changed = self.highlighted != Some(i);
                        self.highlighted = Some(i);
                        return changed;
                    }
                }
            }
        }
        false
    }

    /// Click: activate item, dismiss on outside click, ignore separators/disabled.
    pub fn mouse_click(&mut self, p: Point) -> MenuOutcome {
        if !self.bounds().contains(p) {
            return MenuOutcome::Dismissed;
        }
        for i in 0..self.entries.len() {
            if let Some(r) = self.item_rect(i) {
                if r.contains(p) {
                    return if self.selectable(i) {
                        match &self.entries[i] {
                            MenuEntry::Item(item) => MenuOutcome::Activated(item.id),
                            MenuEntry::Separator => MenuOutcome::None,
                        }
                    } else {
                        MenuOutcome::None
                    };
                }
            }
        }
        MenuOutcome::None
    }

    pub fn render(&self, painter: &mut Painter, theme: &Theme, text: &dyn TextDraw) {
        let b = self.bounds();
        let shadow = Color::from_argb_u32(0x3300_0000);
        painter.shadow(b, theme.radius_md, Point::new(0.0, 6.0), 20.0, shadow);
        painter.rounded_rect(b, theme.radius_md, theme.surface);
        painter.border(b, theme.radius_md, 1.0, theme.border);
        let size = theme.font_size;
        for (i, e) in self.entries.iter().enumerate() {
            let Some(r) = self.item_rect(i) else { continue };
            match e {
                MenuEntry::Separator => {
                    let y = r.center().y;
                    painter.line(
                        Point::new(r.left() + 12.0, y),
                        Point::new(r.right() - 12.0, y),
                        1.0,
                        theme.border,
                    );
                }
                MenuEntry::Item(item) => {
                    if self.highlighted == Some(i) && item.enabled {
                        painter.rounded_rect(r, theme.radius_sm, theme.surface_selected);
                    }
                    let color = if item.enabled {
                        theme.text
                    } else {
                        theme.text_muted.with_alpha(150)
                    };
                    let baseline = r.center().y + size * 0.36;
                    if item.checked {
                        // check mark
                        let cx = r.left() + 16.0;
                        let cy = r.center().y;
                        painter.line(
                            Point::new(cx - 5.0, cy),
                            Point::new(cx - 1.0, cy + 4.0),
                            2.0,
                            theme.accent,
                        );
                        painter.line(
                            Point::new(cx - 1.0, cy + 4.0),
                            Point::new(cx + 6.0, cy - 5.0),
                            2.0,
                            theme.accent,
                        );
                    }
                    text.draw(painter, &item.label, r.left() + 32.0, baseline, size, color);
                    if let Some(s) = &item.shortcut {
                        let w = text.measure(s, size);
                        text.draw(
                            painter,
                            s,
                            r.right() - 12.0 - w,
                            baseline,
                            size,
                            if item.enabled {
                                theme.text_muted
                            } else {
                                theme.text_muted.with_alpha(150)
                            },
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render::Framebuffer;

    struct FakeText;
    impl TextDraw for FakeText {
        fn measure(&self, t: &str, size: f32) -> f32 {
            t.chars().count() as f32 * size * 0.5
        }
        fn draw(&self, _p: &mut Painter, _t: &str, _x: f32, _y: f32, _s: f32, _c: Color) {}
    }

    fn menu() -> ContextMenu {
        ContextMenu::new(vec![
            MenuEntry::Item(MenuItem::new("open", "Open")),
            MenuEntry::Separator,
            MenuEntry::Item(MenuItem::new("copy", "Copy Path").shortcut("Ctrl+Shift+C")),
            MenuEntry::Item(MenuItem::new("del", "Delete").disabled()),
            MenuEntry::Item(MenuItem::new("props", "Properties")),
        ])
    }

    #[test]
    fn keyboard_skips_separator_and_disabled_wraps() {
        let mut m = menu();
        assert_eq!(m.highlighted(), Some(0));
        m.handle_key(MenuKey::Down);
        assert_eq!(m.highlighted(), Some(2));
        m.handle_key(MenuKey::Down);
        assert_eq!(m.highlighted(), Some(4));
        m.handle_key(MenuKey::Down);
        assert_eq!(m.highlighted(), Some(0));
        m.handle_key(MenuKey::Up);
        assert_eq!(m.highlighted(), Some(4));
        m.handle_key(MenuKey::Home);
        assert_eq!(m.highlighted(), Some(0));
        m.handle_key(MenuKey::End);
        assert_eq!(m.highlighted(), Some(4));
        assert_eq!(
            m.handle_key(MenuKey::Enter),
            MenuOutcome::Activated("props")
        );
        assert_eq!(m.handle_key(MenuKey::Escape), MenuOutcome::Dismissed);
    }

    #[test]
    fn open_clamps_and_mouse() {
        let mut m = menu();
        m.open_at(
            Point::new(790.0, 590.0),
            Rect::new(0.0, 0.0, 800.0, 600.0),
            &FakeText,
            14.0,
        );
        assert!(m.bounds().right() <= 800.0 && m.bounds().bottom() <= 600.0);
        let r = m.item_rect(2).unwrap();
        assert!(m.mouse_move(r.center()));
        assert_eq!(m.highlighted(), Some(2));
        assert_eq!(m.mouse_click(r.center()), MenuOutcome::Activated("copy"));
        assert_eq!(m.mouse_click(Point::new(1.0, 1.0)), MenuOutcome::Dismissed);
        let d = m.item_rect(3).unwrap();
        assert_eq!(m.mouse_click(d.center()), MenuOutcome::None);
    }

    #[test]
    fn render_paints_surface() {
        let mut m = menu();
        m.open_at(
            Point::new(10.0, 10.0),
            Rect::new(0.0, 0.0, 800.0, 600.0),
            &FakeText,
            14.0,
        );
        let mut fb = Framebuffer::new(800, 600);
        let theme = Theme::light();
        {
            let mut p = Painter::new(&mut fb);
            p.clear(theme.background);
            m.render(&mut p, &theme, &FakeText);
        }
        assert_eq!(fb.get_pixel(30, 20), theme.surface_selected); // highlighted row
    }
}

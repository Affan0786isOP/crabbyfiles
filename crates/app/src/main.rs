//! Unify Explorer application shell.
//!
//! Phase 1-3 integration: our platform window, CPU renderer, text engine,
//! theme, and explorer core composed into the first real window. Sidebar
//! places, toolbar with address/search, virtualized details list, status
//! bar, mouse selection + double-click navigation, wheel scrolling,
//! keyboard navigation. No dependencies above the OS.

use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use ui::Theme;
use unify_core::{format_size, list_directory, places, sort_entries, Entry, Place, SortKey};
use unify_text::{AlphaBitmap, Font};

const SIDEBAR_W: f32 = 232.0;
const TOOLBAR_H: f32 = 58.0;
const HEADER_H: f32 = 38.0;
const STATUS_H: f32 = 34.0;
const ROW_H: f32 = 36.0;

fn load_font() -> Option<Font> {
    let candidates = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = Font::load(bytes) {
                return Some(font);
            }
        }
    }
    None
}

struct TextRenderer {
    font: Option<Font>,
    cache: HashMap<(char, u32), AlphaBitmap>,
}

impl TextRenderer {
    fn draw(&mut self, fb: &mut Framebuffer, text: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let Some(font) = &self.font else { return };
        let mut pen = x;
        for ch in text.chars() {
            let key = (ch, size as u32);
            if !self.cache.contains_key(&key) {
                let bmp = font.rasterize(font.glyph_id(ch), size);
                self.cache.insert(key, bmp);
            }
            let bmp = &self.cache[&key];
            for row in 0..bmp.height {
                for col in 0..bmp.width {
                    let cov = bmp.data[(row * bmp.width + col) as usize];
                    if cov == 0 {
                        continue;
                    }
                    let px = pen as i32 + bmp.left + col as i32;
                    let py = baseline as i32 - bmp.top + row as i32;
                    let a = (cov as u32 * color.a as u32 / 255) as u8;
                    fb.set_pixel(px, py, Color::rgba(color.r, color.g, color.b, a));
                }
            }
            pen += font.advance(font.glyph_id(ch)) * size / font.units_per_em() as f32;
        }
    }
    fn width(&self, text: &str, size: f32) -> f32 {
        self.font.as_ref().map(|f| f.measure(text, size)).unwrap_or(0.0)
    }
}

struct App {
    theme: Theme,
    places: Vec<Place>,
    current: PathBuf,
    entries: Vec<Entry>,
    selected: Option<usize>,
    scroll: f32,
    status: String,
    last_click: Option<(usize, Instant)>,
}

impl App {
    fn new() -> Self {
        let start = std::env::var_os("EXPLORER_START_DIR")
            .map(PathBuf::from)
            .or_else(unify_core::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut app = Self {
            theme: Theme::light(),
            places: places(),
            current: start.clone(),
            entries: Vec::new(),
            selected: None,
            scroll: 0.0,
            status: String::new(),
            last_click: None,
        };
        app.navigate(start);
        app
    }

    fn navigate(&mut self, path: PathBuf) {
        match list_directory(&path) {
            Ok(listing) => {
                self.entries = listing.entries.into_iter().filter(|e| !e.is_hidden).collect();
                sort_entries(&mut self.entries, SortKey::Name, true);
                self.current = path;
                self.selected = None;
                self.scroll = 0.0;
                self.status = format!("{} items", self.entries.len());
            }
            Err(err) => {
                self.status = format!("Cannot open {}: {err}", path.display());
            }
        }
    }

    fn open_selected(&mut self) {
        if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)).cloned_entry() {
            if entry.is_dir {
                self.navigate(entry.path);
            } else {
                self.status = format!("{} — opening files comes with native integration", entry.name);
            }
        }
    }

    fn draw(&self, fb: &mut Framebuffer, text: &mut TextRenderer) {
        let t = &self.theme;
        let (w, h) = (fb.width() as f32, fb.height() as f32);
        let mut p = Painter::new(fb);
        p.clear(t.background);

        // Toolbar
        p.fill_rect(Rect::new(0.0, 0.0, w, TOOLBAR_H), t.surface);
        p.fill_rect(Rect::new(0.0, TOOLBAR_H - 1.0, w, 1.0), t.border);
        for (i, label) in ["<", ">", "^", "R"].iter().enumerate() {
            let x = 14.0 + i as f32 * 40.0;
            p.rounded_rect(Rect::new(x, 13.0, 32.0, 32.0), 8.0, t.surface_hover);
            let tw = text.width(label, 15.0);
            text.draw(p.framebuffer(), label, x + (32.0 - tw) / 2.0, 35.0, 15.0, t.text);
        }
        // Address field
        let addr = Rect::new(182.0, 11.0, (w - 182.0 - 268.0).max(120.0), 36.0);
        p.rounded_rect(addr, 9.0, t.background);
        p.border(addr, 9.0, 1.0, t.border);
        text.draw(p.framebuffer(), &self.current.display().to_string(), addr.origin.x + 14.0, 35.0, 14.0, t.text);
        // Search field
        let search = Rect::new(w - 252.0, 11.0, 236.0, 36.0);
        p.rounded_rect(search, 9.0, t.background);
        p.border(search, 9.0, 1.0, t.border);
        text.draw(p.framebuffer(), "Search this folder", search.origin.x + 14.0, 35.0, 14.0, t.text_muted);

        // Sidebar
        p.fill_rect(Rect::new(0.0, TOOLBAR_H, SIDEBAR_W, h - TOOLBAR_H - STATUS_H), t.surface);
        p.fill_rect(Rect::new(SIDEBAR_W - 1.0, TOOLBAR_H, 1.0, h - TOOLBAR_H - STATUS_H), t.border);
        text.draw(p.framebuffer(), "QUICK ACCESS", 18.0, TOOLBAR_H + 30.0, 11.0, t.text_muted);
        for (i, place) in self.places.iter().enumerate() {
            let y = TOOLBAR_H + 48.0 + i as f32 * 42.0;
            if place.path == self.current {
                p.rounded_rect(Rect::new(10.0, y, SIDEBAR_W - 20.0, 36.0), 8.0, t.surface_selected);
            }
            p.rounded_rect(Rect::new(20.0, y + 8.0, 20.0, 20.0), 5.0, t.accent.with_alpha(40));
            text.draw(p.framebuffer(), &place.label, 52.0, y + 24.0, 14.0, t.text);
        }
        // Engine card
        let card_y = h - STATUS_H - 104.0;
        p.rounded_rect(Rect::new(14.0, card_y, SIDEBAR_W - 28.0, 88.0), 12.0, t.background);
        p.border(Rect::new(14.0, card_y, SIDEBAR_W - 28.0, 88.0), 12.0, 1.0, t.border);
        text.draw(p.framebuffer(), "Unify Engine", 28.0, card_y + 30.0, 14.0, t.text);
        text.draw(p.framebuffer(), "Our UI, renderer and text.", 28.0, card_y + 54.0, 12.0, t.text_muted);
        text.draw(p.framebuffer(), "No dependencies above the OS.", 28.0, card_y + 74.0, 12.0, t.text_muted);

        // Column header
        let list_x = SIDEBAR_W;
        let list_w = w - list_x;
        let header_y = TOOLBAR_H;
        p.fill_rect(Rect::new(list_x, header_y, list_w, HEADER_H), t.surface);
        p.fill_rect(Rect::new(list_x, header_y + HEADER_H - 1.0, list_w, 1.0), t.border);
        text.draw(p.framebuffer(), "Name", list_x + 58.0, header_y + 25.0, 13.0, t.text_muted);
        text.draw(p.framebuffer(), "Type", list_x + list_w * 0.58, header_y + 25.0, 13.0, t.text_muted);
        text.draw(p.framebuffer(), "Size", w - 190.0, header_y + 25.0, 13.0, t.text_muted);
        text.draw(p.framebuffer(), "Modified", w - 120.0, header_y + 25.0, 13.0, t.text_muted);

        // Rows (virtualized: only visible range is painted)
        let list_top = TOOLBAR_H + HEADER_H;
        let list_h = h - list_top - STATUS_H;
        let first = (self.scroll / ROW_H).floor().max(0.0) as usize;
        let visible = (list_h / ROW_H).ceil() as usize + 1;
        for vi in 0..visible {
            let idx = first + vi;
            let Some(entry) = self.entries.get(idx) else { break };
            let y = list_top + idx as f32 * ROW_H - self.scroll;
            if Some(idx) == self.selected {
                p.fill_rect(Rect::new(list_x, y, list_w, ROW_H), t.surface_selected);
            }
            let icon_color = if entry.is_dir {
                Color::rgb(245, 197, 66)
            } else {
                t.accent.with_alpha(46)
            };
            p.rounded_rect(Rect::new(list_x + 16.0, y + 6.0, 24.0, 24.0), 6.0, icon_color);
            text.draw(p.framebuffer(), &entry.name, list_x + 52.0, y + 24.0, 14.0, t.text);
            text.draw(p.framebuffer(), &format!("{:?}", entry.kind), list_x + list_w * 0.58, y + 24.0, 13.0, t.text_muted);
            let size = if entry.is_dir { "—".to_string() } else { format_size(entry.size) };
            let sw = text.width(&size, 13.0);
            text.draw(p.framebuffer(), &size, w - 150.0 - sw, y + 24.0, 13.0, t.text_muted);
            text.draw(p.framebuffer(), &unify_core::entry::format_date(entry.modified_unix), w - 120.0, y + 24.0, 13.0, t.text_muted);
            p.fill_rect(Rect::new(list_x, y + ROW_H - 1.0, list_w, 1.0), t.border.with_alpha(90));
        }

        // Status bar
        let sy = h - STATUS_H;
        p.fill_rect(Rect::new(0.0, sy, w, STATUS_H), t.surface);
        p.fill_rect(Rect::new(0.0, sy, w, 1.0), t.border);
        let left = match self.selected.and_then(|i| self.entries.get(i)) {
            Some(e) => format!("{} shown    {} · {}", self.entries.len(), e.name, if e.is_dir { "Folder".into() } else { format_size(e.size) }),
            None => format!("{} shown", self.entries.len()),
        };
        text.draw(p.framebuffer(), &left, 16.0, sy + 22.0, 12.5, t.text_muted);
        let right = self.current.display().to_string();
        let rw = text.width(&right, 12.5);
        text.draw(p.framebuffer(), &right, w - rw - 16.0, sy + 22.0, 12.5, t.text_muted);
        let _ = Point::ZERO;
    }

    fn on_click(&mut self, x: i32, y: i32, height: u32) {
        let (x, y) = (x as f32, y as f32);
        if x < SIDEBAR_W && y > TOOLBAR_H {
            let idx = ((y - TOOLBAR_H - 48.0) / 42.0).floor();
            if idx >= 0.0 {
                if let Some(place) = self.places.get(idx as usize) {
                    let path = place.path.clone();
                    self.navigate(path);
                }
            }
            return;
        }
        let list_top = TOOLBAR_H + HEADER_H;
        if x >= SIDEBAR_W && y >= list_top && y < height as f32 - STATUS_H {
            let idx = ((y - list_top + self.scroll) / ROW_H).floor() as usize;
            if idx < self.entries.len() {
                let now = Instant::now();
                let double = matches!(self.last_click, Some((i, t)) if i == idx && now.duration_since(t) < Duration::from_millis(450));
                self.selected = Some(idx);
                self.last_click = Some((idx, now));
                if double {
                    self.open_selected();
                }
            }
        }
    }
}

trait ClonedEntry {
    fn cloned_entry(&self) -> Option<Entry>;
}
impl ClonedEntry for Option<&Entry> {
    fn cloned_entry(&self) -> Option<Entry> {
        self.map(|e| Entry {
            name: e.name.clone(),
            path: e.path.clone(),
            is_dir: e.is_dir,
            is_symlink: e.is_symlink,
            is_hidden: e.is_hidden,
            size: e.size,
            modified_unix: e.modified_unix,
            kind: e.kind,
            extension: e.extension.clone(),
        })
    }
}

fn main() {
    let mut window = match create_window(&WindowConfig::default()) {
        Ok(w) => w,
        Err(err) => {
            eprintln!("unify-explorer: {err}");
            std::process::exit(1);
        }
    };
    let mut app = App::new();
    let mut text = TextRenderer { font: load_font(), cache: HashMap::new() };
    let (mut width, mut height) = window.size();
    let mut fb = Framebuffer::new(width, height);
    let mut dirty = true;
    loop {
        match window.next_event(Duration::from_millis(50)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width: w, height: h }) => {
                width = w;
                height = h;
                fb.resize(w, h);
                dirty = true;
            }
            Some(Event::MouseDown { x, y, button: MouseButton::Left, .. }) => {
                app.on_click(x, y, height);
                dirty = true;
            }
            Some(Event::Wheel { delta_y, .. }) => {
                let max = (app.entries.len() as f32 * ROW_H).max(0.0);
                app.scroll = (app.scroll + delta_y * ROW_H).clamp(0.0, max);
                dirty = true;
            }
            Some(Event::Key { key, pressed: true, .. }) => {
                match key {
                    Key::Down => {
                        let next = app.selected.map(|i| (i + 1).min(app.entries.len().saturating_sub(1))).unwrap_or(0);
                        app.selected = Some(next);
                    }
                    Key::Up => {
                        let prev = app.selected.map(|i| i.saturating_sub(1)).unwrap_or(0);
                        app.selected = Some(prev);
                    }
                    Key::Enter => app.open_selected(),
                    Key::Backspace => {
                        if let Some(parent) = app.current.parent().map(|p| p.to_path_buf()) {
                            app.navigate(parent);
                        }
                    }
                    Key::Escape => break,
                    _ => {}
                }
                dirty = true;
            }
            Some(_) => {}
            None => {}
        }
        if dirty {
            app.draw(&mut fb, &mut text);
            window.present(fb.pixels(), width, height);
            dirty = false;
        }
    }
}

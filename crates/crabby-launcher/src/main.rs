//! Crabby Launcher — suite app registry and customizable Start
//! menu on the Crabby UI engine (own platform/render/text/theme
//! crates, no frameworks, no new dependencies, no emojis: icons
//! are drawn vector glyphs).
//!
//!   crabby-launcher [--theme light|dark|glass]
//!                   [--style windows|linux|crabby] [--demo]
//!                   [--store PATH] [--query TEXT]
//!   crabby-launcher --render out.png   (headless screenshot)
//! Env equivalents: CRABBY_LAUNCHER_THEME / _STYLE / _RENDER /
//! _STORE.
//!
//! The Start style defaults to the host convention (Windows on
//! Windows, Linux elsewhere); the Crabby crab style is an
//! explicit choice. All three are switchable live in the window
//! and share the same registry, search and sections. Launching
//! spawns argv directly, never through a shell; in demo mode
//! launches are dry runs and say so.

mod chrome;

use std::path::PathBuf;
use std::time::Duration;

use chrome::{Btn, Hits, Pal, Text, CRAB, STATUS_H, TITLE_H};
use crabby_launcher::discover::{
    demo_discovered_fixtures, discover_desktop_apps, discover_start_menu_apps,
};
use crabby_launcher::launch::{execute, plan_for};
use crabby_launcher::persist::{load_prefs, save_prefs, LauncherPrefs, StartStyle};
use crabby_launcher::registry::{AppEntry, AppSource, Category, IconGlyph, Registry};
use crabby_launcher::{encode_png_argb, now_unix};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

const DEMO_NOW_UNIX: i64 = 1_797_372_330; // Tue 2026-12-15 17:05:30 at UTC-5
const TASKBAR_H: f32 = 50.0;
const DETAIL_H: f32 = 66.0;

/// Which section of the registry the menu is showing. Search
/// text overrides the section in every style.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Home,
    Pinned,
    Recent,
    Frequent,
    Cat(Category),
}

impl Section {
    fn label(self) -> String {
        match self {
            Section::Home => "Home".into(),
            Section::Pinned => "Pinned".into(),
            Section::Recent => "Recent".into(),
            Section::Frequent => "Frequent".into(),
            Section::Cat(c) => c.label().into(),
        }
    }
    fn id(self) -> String {
        match self {
            Section::Home => "section:home".into(),
            Section::Pinned => "section:pinned".into(),
            Section::Recent => "section:recent".into(),
            Section::Frequent => "section:frequent".into(),
            Section::Cat(c) => format!("section:cat:{}", c.label()),
        }
    }
}

struct App {
    kind: ThemeKind,
    style: StartStyle,
    hover: Point,
    hits: Hits,
    status: String,
    demo: bool,
    registry: Registry,
    query: String,
    section: Section,
    selected: Option<String>,
    menu_open: bool,
    store_path: Option<PathBuf>,
    discovered_note: String,
    /// App ids in on-screen order from the last draw, for
    /// arrow-key navigation.
    visible: Vec<String>,
}

impl App {
    fn new(kind: ThemeKind, style: StartStyle, demo: bool, store_path: Option<PathBuf>) -> Self {
        let mut registry = Registry::with_suite();
        let discovered_note;
        if demo {
            let fixtures = demo_discovered_fixtures();
            let n = registry.add_discovered(fixtures);
            // Seeded usage so Recent/Frequent/Recommended have
            // honest demo content, labelled DEMO DATA.
            for (id, launches, ago) in [
                ("suite:files", 42, 3_600),
                ("suite:terminal", 31, 7_200),
                ("suite:browser", 27, 1_800),
                ("suite:text-editor", 19, 86_400),
                ("suite:clock", 12, 900),
                ("suite:notes", 9, 172_800),
                ("suite:media", 7, 259_200),
                ("desktop:firefox", 5, 5_400),
            ] {
                for _ in 0..launches {
                    registry.record_launch(id, DEMO_NOW_UNIX - ago);
                }
            }
            if !registry.is_pinned("desktop:firefox") {
                registry.toggle_pin("desktop:firefox");
            }
            discovered_note = format!("{n} demo discovered fixtures");
        } else {
            let desktop = discover_desktop_apps();
            let menu = discover_start_menu_apps();
            let (dn, mn) = (desktop.len(), menu.len());
            registry.add_discovered(desktop);
            registry.add_discovered(menu);
            discovered_note = format!("{dn} .desktop + {mn} Start Menu discovered");
        }
        let mut app = Self {
            kind,
            style,
            hover: Point::new(-10.0, -10.0),
            hits: Hits::default(),
            status: String::new(),
            demo,
            registry,
            query: String::new(),
            section: Section::Home,
            selected: Some("suite:files".into()),
            menu_open: true,
            store_path,
            discovered_note,
            visible: Vec::new(),
        };
        if demo {
            app.status =
                "Demo data: seeded usage and discovered fixtures. Launches are dry runs.".into();
        } else if let Some(path) = &app.store_path.clone() {
            match load_prefs(path) {
                Ok(prefs) => {
                    app.style = prefs.style;
                    prefs.apply_to(&mut app.registry);
                    app.status = format!(
                        "Loaded pins, usage and Start style from {}. {}",
                        path.display(),
                        app.discovered_note
                    );
                }
                Err(_) => {
                    app.status = format!(
                        "Fresh profile. {} Pins and usage will be saved.",
                        app.discovered_note
                    );
                }
            }
        } else {
            app.status = format!(
                "{}. Start with --store PATH to persist pins and usage.",
                app.discovered_note
            );
        }
        app
    }

    fn persist(&mut self) {
        if self.demo {
            return;
        }
        if let Some(path) = &self.store_path {
            let prefs = LauncherPrefs::from_registry(self.style, &self.registry);
            if let Err(e) = save_prefs(&prefs, path) {
                self.status = format!("Could not save launcher prefs: {e}");
            }
        }
    }

    fn now(&self) -> i64 {
        if self.demo {
            DEMO_NOW_UNIX
        } else {
            now_unix()
        }
    }

    /// Entries for the current section / search, cloned for draw.
    fn section_entries(&self) -> Vec<AppEntry> {
        let rows: Vec<&AppEntry> = if !self.query.trim().is_empty() {
            let cat = match self.section {
                Section::Cat(c) => Some(c),
                _ => None,
            };
            self.registry.search(&self.query, cat)
        } else {
            match self.section {
                Section::Home => self.registry.all_sorted(),
                Section::Pinned => self.registry.pinned_apps(),
                Section::Recent => self.registry.recent(48),
                Section::Frequent => self.registry.frequent(48),
                Section::Cat(c) => self.registry.by_category(c),
            }
        };
        rows.into_iter().cloned().collect()
    }

    fn click(&mut self, pt: Point) {
        let Some(id) = self.hits.hit(pt).map(str::to_string) else {
            return;
        };
        self.activate(&id);
    }

    fn activate(&mut self, id: &str) {
        if let Some(name) = id.strip_prefix("theme:") {
            if let Some(k) = chrome::theme_from_str(name) {
                self.kind = k;
                self.status = format!("{} theme", chrome::theme_name(k));
            }
            return;
        }
        if let Some(slug) = id.strip_prefix("style:") {
            if let Some(style) = StartStyle::from_slug(slug) {
                self.style = style;
                self.menu_open = true;
                self.status = format!("{} Start style: {}", style.label(), style.description());
                self.persist();
            }
            return;
        }
        if id == "start-toggle" {
            self.menu_open = !self.menu_open;
            self.status = if self.menu_open {
                format!("{} Start menu open.", self.style.label())
            } else {
                "Start menu closed. Press the Start button to reopen.".into()
            };
            return;
        }
        if let Some(rest) = id.strip_prefix("section:") {
            self.section = match rest {
                "home" => Section::Home,
                "pinned" => Section::Pinned,
                "recent" => Section::Recent,
                "frequent" => Section::Frequent,
                other => match other.strip_prefix("cat:").and_then(Category::from_label) {
                    Some(c) => Section::Cat(c),
                    None => self.section,
                },
            };
            self.menu_open = true;
            return;
        }
        if let Some(app_id) = id.strip_prefix("app:") {
            self.selected = Some(app_id.to_string());
            return;
        }
        match id {
            "launch" => self.launch_selected(),
            "pin-toggle" => {
                if let Some(app_id) = self.selected.clone() {
                    let pinned = self.registry.toggle_pin(&app_id);
                    let name = self
                        .registry
                        .get(&app_id)
                        .map(|a| a.name.clone())
                        .unwrap_or_default();
                    self.status = if pinned {
                        format!("Pinned {name} to Start.")
                    } else {
                        format!("Unpinned {name} from Start.")
                    };
                    self.persist();
                }
            }
            "clear-query" => {
                self.query.clear();
            }
            _ => {}
        }
    }

    fn launch_selected(&mut self) {
        let Some(app_id) = self.selected.clone() else {
            self.status = "Select an app first.".into();
            return;
        };
        let Some(app) = self.registry.get(&app_id).cloned() else {
            self.status = "Selected app is no longer in the registry.".into();
            return;
        };
        match plan_for(&app, &[]) {
            Ok(plan) => {
                if self.demo {
                    self.registry.record_launch(&app_id, self.now());
                    self.status = format!(
                        "Demo dry run: would launch {} (argv, no shell).",
                        plan.display()
                    );
                } else {
                    match execute(&plan) {
                        Ok(outcome) => {
                            self.registry.record_launch(&app_id, self.now());
                            self.status = format!(
                                "Launched {}: {} (pid {}).",
                                app.name,
                                outcome.how,
                                outcome.pid.map(|p| p.to_string()).unwrap_or_default()
                            );
                            self.persist();
                        }
                        Err(e) => {
                            self.status = e;
                        }
                    }
                }
            }
            Err(e) => {
                self.status = e;
            }
        }
    }

    fn move_selection(&mut self, delta: i32) {
        if self.visible.is_empty() {
            return;
        }
        let cur = self
            .selected
            .as_ref()
            .and_then(|s| self.visible.iter().position(|v| v == s))
            .unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, self.visible.len() as i32 - 1) as usize;
        self.selected = Some(self.visible[next].clone());
    }
}

// ---------- icons (drawn vector glyphs, never emojis) ----------

fn category_color(cat: Category) -> Color {
    chrome::hex(match cat {
        Category::Productivity => 0x2e6fb8,
        Category::Internet => 0x1f9d8a,
        Category::Media => 0x8a4fb8,
        Category::Graphics => 0xd14f7a,
        Category::Files => 0xe8a33d,
        Category::System => 0x3d5a80,
        Category::Security => 0x1f7a4d,
        Category::Utilities => 0x5d6b7a,
        Category::Development => 0x243b53,
        Category::Other => 0x7d90a6,
    })
}

/// Draw one glyph centered at `c`, half-size `s`, in `color`.
fn draw_glyph(p: &mut Painter, glyph: IconGlyph, c: Point, s: f32, color: Color) {
    let (x, y) = (c.x, c.y);
    let w = (s * 0.16).max(1.6);
    match glyph {
        IconGlyph::Crab => chrome::crab_mark(p, c, s * 0.92, color),
        IconGlyph::Folder => {
            p.rounded_rect(
                Rect::new(x - s, y - s * 0.55, s * 2.0, s * 1.35),
                s * 0.22,
                color,
            );
            p.rounded_rect(
                Rect::new(x - s, y - s * 0.85, s * 0.95, s * 0.45),
                s * 0.18,
                color,
            );
        }
        IconGlyph::Gauge => {
            p.circle_border(c, s * 0.9, w, color);
            p.line(c, Point::new(x + s * 0.55, y - s * 0.55), w, color);
            p.circle(c, s * 0.16, color);
        }
        IconGlyph::Terminal => {
            p.rounded_rect(
                Rect::new(x - s, y - s * 0.8, s * 2.0, s * 1.6),
                s * 0.2,
                color,
            );
            let ink = chrome::hex(0x10243e);
            p.line(
                Point::new(x - s * 0.6, y - s * 0.35),
                Point::new(x - s * 0.15, y),
                w,
                ink,
            );
            p.line(
                Point::new(x - s * 0.15, y),
                Point::new(x - s * 0.6, y + s * 0.35),
                w,
                ink,
            );
            p.line(
                Point::new(x + s * 0.05, y + s * 0.42),
                Point::new(x + s * 0.62, y + s * 0.42),
                w,
                ink,
            );
        }
        IconGlyph::Pencil => {
            p.line(
                Point::new(x - s * 0.7, y + s * 0.7),
                Point::new(x + s * 0.55, y - s * 0.55),
                s * 0.42,
                color,
            );
            p.circle(Point::new(x + s * 0.72, y - s * 0.72), s * 0.24, color);
            p.line(
                Point::new(x - s * 0.85, y + s * 0.9),
                Point::new(x - s * 0.1, y + s * 0.9),
                w,
                color,
            );
        }
        IconGlyph::Image => {
            p.border(
                Rect::new(x - s, y - s * 0.8, s * 2.0, s * 1.6),
                s * 0.15,
                w,
                color,
            );
            p.circle(Point::new(x - s * 0.45, y - s * 0.3), s * 0.22, color);
            p.line(
                Point::new(x - s * 0.85, y + s * 0.65),
                Point::new(x - s * 0.1, y - s * 0.05),
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.1, y - s * 0.05),
                Point::new(x + s * 0.45, y + s * 0.45),
                w,
                color,
            );
            p.line(
                Point::new(x + s * 0.45, y + s * 0.45),
                Point::new(x + s * 0.85, y + s * 0.65),
                w,
                color,
            );
        }
        IconGlyph::Globe => {
            p.circle_border(c, s * 0.92, w, color);
            p.line(
                Point::new(x - s * 0.92, y),
                Point::new(x + s * 0.92, y),
                w * 0.8,
                color,
            );
            p.circle_border(c, s * 0.45, w * 0.8, color);
        }
        IconGlyph::Mail => {
            p.border(
                Rect::new(x - s, y - s * 0.7, s * 2.0, s * 1.4),
                s * 0.15,
                w,
                color,
            );
            p.line(
                Point::new(x - s, y - s * 0.7),
                Point::new(x, y + s * 0.15),
                w,
                color,
            );
            p.line(
                Point::new(x + s, y - s * 0.7),
                Point::new(x, y + s * 0.15),
                w,
                color,
            );
        }
        IconGlyph::Calendar => {
            p.border(
                Rect::new(x - s * 0.9, y - s * 0.75, s * 1.8, s * 1.65),
                s * 0.15,
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.9, y - s * 0.3),
                Point::new(x + s * 0.9, y - s * 0.3),
                w,
                color,
            );
            for dx in [-0.45, 0.0, 0.45] {
                p.circle(Point::new(x + dx * s, y + s * 0.28), s * 0.13, color);
            }
        }
        IconGlyph::Note => {
            p.border(
                Rect::new(x - s * 0.75, y - s * 0.95, s * 1.5, s * 1.9),
                s * 0.12,
                w,
                color,
            );
            for i in 0..3 {
                let ly = y - s * 0.45 + i as f32 * s * 0.45;
                p.line(
                    Point::new(x - s * 0.45, ly),
                    Point::new(x + s * 0.45, ly),
                    w * 0.85,
                    color,
                );
            }
        }
        IconGlyph::Play => {
            p.circle_border(c, s * 0.92, w, color);
            p.line(
                Point::new(x - s * 0.28, y - s * 0.45),
                Point::new(x - s * 0.28, y + s * 0.45),
                s * 0.3,
                color,
            );
            p.line(
                Point::new(x - s * 0.28, y - s * 0.45),
                Point::new(x + s * 0.55, y),
                s * 0.3,
                color,
            );
            p.line(
                Point::new(x - s * 0.28, y + s * 0.45),
                Point::new(x + s * 0.55, y),
                s * 0.3,
                color,
            );
        }
        IconGlyph::Document => {
            p.border(
                Rect::new(x - s * 0.7, y - s * 0.95, s * 1.4, s * 1.9),
                s * 0.12,
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.4, y - s * 0.4),
                Point::new(x + s * 0.4, y - s * 0.4),
                w * 0.85,
                color,
            );
            p.line(
                Point::new(x - s * 0.4, y),
                Point::new(x + s * 0.4, y),
                w * 0.85,
                color,
            );
            p.line(
                Point::new(x - s * 0.4, y + s * 0.4),
                Point::new(x + s * 0.15, y + s * 0.4),
                w * 0.85,
                color,
            );
        }
        IconGlyph::Archive => {
            p.border(
                Rect::new(x - s * 0.9, y - s * 0.85, s * 1.8, s * 1.7),
                s * 0.12,
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.9, y - s * 0.35),
                Point::new(x + s * 0.9, y - s * 0.35),
                w,
                color,
            );
            p.rounded_rect(
                Rect::new(x - s * 0.3, y + s * 0.05, s * 0.6, s * 0.28),
                s * 0.1,
                color,
            );
        }
        IconGlyph::Backup => {
            p.circle_border(c, s * 0.85, w, color);
            p.line(
                Point::new(x + s * 0.85, y - s * 0.25),
                Point::new(x + s * 0.45, y - s * 0.55),
                w,
                color,
            );
            p.line(
                Point::new(x + s * 0.85, y - s * 0.25),
                Point::new(x + s * 0.5, y + s * 0.12),
                w,
                color,
            );
            p.line(c, Point::new(x, y - s * 0.45), w, color);
            p.line(c, Point::new(x + s * 0.35, y + s * 0.1), w, color);
        }
        IconGlyph::Store => {
            p.line(
                Point::new(x - s, y - s * 0.35),
                Point::new(x - s * 0.7, y - s * 0.9),
                w,
                color,
            );
            p.line(
                Point::new(x + s, y - s * 0.35),
                Point::new(x + s * 0.7, y - s * 0.9),
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.7, y - s * 0.9),
                Point::new(x + s * 0.7, y - s * 0.9),
                w,
                color,
            );
            p.border(
                Rect::new(x - s * 0.8, y - s * 0.35, s * 1.6, s * 1.25),
                s * 0.1,
                w,
                color,
            );
            p.circle(Point::new(x - s * 0.45, y - s * 0.35), s * 0.2, color);
            p.circle(Point::new(x + s * 0.45, y - s * 0.35), s * 0.2, color);
        }
        IconGlyph::Chip => {
            p.border(
                Rect::new(x - s * 0.6, y - s * 0.6, s * 1.2, s * 1.2),
                s * 0.12,
                w,
                color,
            );
            p.rounded_rect(
                Rect::new(x - s * 0.28, y - s * 0.28, s * 0.56, s * 0.56),
                s * 0.08,
                color,
            );
            for i in -1..=1 {
                let d = i as f32 * s * 0.45;
                p.line(
                    Point::new(x + d, y - s * 0.6),
                    Point::new(x + d, y - s * 0.95),
                    w * 0.85,
                    color,
                );
                p.line(
                    Point::new(x + d, y + s * 0.6),
                    Point::new(x + d, y + s * 0.95),
                    w * 0.85,
                    color,
                );
                p.line(
                    Point::new(x - s * 0.6, y + d),
                    Point::new(x - s * 0.95, y + d),
                    w * 0.85,
                    color,
                );
                p.line(
                    Point::new(x + s * 0.6, y + d),
                    Point::new(x + s * 0.95, y + d),
                    w * 0.85,
                    color,
                );
            }
        }
        IconGlyph::Disk => {
            p.circle_border(c, s * 0.92, w, color);
            p.circle_border(c, s * 0.34, w * 0.85, color);
            p.circle(c, s * 0.12, color);
        }
        IconGlyph::List => {
            for i in 0..3 {
                let ly = y - s * 0.55 + i as f32 * s * 0.55;
                p.circle(Point::new(x - s * 0.75, ly), s * 0.14, color);
                p.line(
                    Point::new(x - s * 0.4, ly),
                    Point::new(x + s * 0.85, ly),
                    w,
                    color,
                );
            }
        }
        IconGlyph::Gear => {
            p.circle_border(c, s * 0.55, w, color);
            p.circle(c, s * 0.18, color);
            for i in 0..8 {
                let a = i as f32 / 8.0 * std::f32::consts::TAU;
                p.line(
                    Point::new(x + a.cos() * s * 0.68, y + a.sin() * s * 0.68),
                    Point::new(x + a.cos() * s * 0.98, y + a.sin() * s * 0.98),
                    w,
                    color,
                );
            }
        }
        IconGlyph::Shield => {
            p.line(
                Point::new(x - s * 0.75, y - s * 0.85),
                Point::new(x + s * 0.75, y - s * 0.85),
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.75, y - s * 0.85),
                Point::new(x - s * 0.75, y + s * 0.1),
                w,
                color,
            );
            p.line(
                Point::new(x + s * 0.75, y - s * 0.85),
                Point::new(x + s * 0.75, y + s * 0.1),
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.75, y + s * 0.1),
                Point::new(x, y + s * 0.95),
                w,
                color,
            );
            p.line(
                Point::new(x + s * 0.75, y + s * 0.1),
                Point::new(x, y + s * 0.95),
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.32, y - s * 0.05),
                Point::new(x - s * 0.05, y + s * 0.28),
                w,
                color,
            );
            p.line(
                Point::new(x - s * 0.05, y + s * 0.28),
                Point::new(x + s * 0.42, y - s * 0.38),
                w,
                color,
            );
        }
        IconGlyph::Wrench => {
            p.line(
                Point::new(x - s * 0.65, y + s * 0.75),
                Point::new(x + s * 0.35, y - s * 0.25),
                s * 0.34,
                color,
            );
            p.circle_border(Point::new(x + s * 0.55, y - s * 0.5), s * 0.42, w, color);
        }
        IconGlyph::Calculator => {
            p.border(
                Rect::new(x - s * 0.65, y - s * 0.95, s * 1.3, s * 1.9),
                s * 0.12,
                w,
                color,
            );
            p.rounded_rect(
                Rect::new(x - s * 0.42, y - s * 0.72, s * 0.84, s * 0.4),
                s * 0.06,
                color,
            );
            for row in 0..3 {
                for col in 0..3 {
                    p.circle(
                        Point::new(
                            x - s * 0.38 + col as f32 * s * 0.38,
                            y + s * 0.05 + row as f32 * s * 0.38,
                        ),
                        s * 0.11,
                        color,
                    );
                }
            }
        }
        IconGlyph::Clock => {
            p.circle_border(c, s * 0.92, w, color);
            p.line(c, Point::new(x, y - s * 0.55), w, color);
            p.line(c, Point::new(x + s * 0.42, y + s * 0.18), w, color);
        }
        IconGlyph::Palette => {
            p.circle_border(c, s * 0.92, w, color);
            for (dx, dy) in [(-0.4, -0.35), (0.15, -0.5), (0.5, -0.05), (-0.15, 0.35)] {
                p.circle(Point::new(x + dx * s, y + dy * s), s * 0.16, color);
            }
        }
        IconGlyph::Clipboard => {
            p.border(
                Rect::new(x - s * 0.7, y - s * 0.8, s * 1.4, s * 1.75),
                s * 0.12,
                w,
                color,
            );
            p.rounded_rect(
                Rect::new(x - s * 0.32, y - s * 1.0, s * 0.64, s * 0.4),
                s * 0.1,
                color,
            );
            for i in 0..3 {
                let ly = y - s * 0.25 + i as f32 * s * 0.42;
                p.line(
                    Point::new(x - s * 0.42, ly),
                    Point::new(x + s * 0.42, ly),
                    w * 0.85,
                    color,
                );
            }
        }
        IconGlyph::Sliders => {
            for (i, frac) in [0.3f32, 0.7, 0.45].iter().enumerate() {
                let ly = y - s * 0.55 + i as f32 * s * 0.55;
                p.line(
                    Point::new(x - s * 0.85, ly),
                    Point::new(x + s * 0.85, ly),
                    w,
                    color,
                );
                p.circle(
                    Point::new(x - s * 0.85 + frac * s * 1.7, ly),
                    s * 0.2,
                    color,
                );
            }
        }
        IconGlyph::Search => {
            p.circle_border(Point::new(x - s * 0.18, y - s * 0.18), s * 0.62, w, color);
            p.line(
                Point::new(x + s * 0.28, y + s * 0.28),
                Point::new(x + s * 0.85, y + s * 0.85),
                w * 1.3,
                color,
            );
        }
        IconGlyph::Lock => {
            // Padlock: shackle arc + body + keyhole.
            let mut prev = Point::new(x - s * 0.5, y - s * 0.1);
            for i in 1..=16 {
                let a = std::f32::consts::PI + std::f32::consts::PI * i as f32 / 16.0;
                let pt = Point::new(x + s * 0.5 * a.cos(), y - s * 0.1 + s * 0.55 * a.sin());
                p.line(prev, pt, w, color);
                prev = pt;
            }
            p.border(
                Rect::new(x - s * 0.72, y - s * 0.05, s * 1.44, s * 0.95),
                s * 0.18,
                w,
                color,
            );
            p.circle(Point::new(x, y + s * 0.38), s * 0.14, color);
        }
        IconGlyph::Login => {
            // Person + entry arrow.
            p.circle_border(Point::new(x - s * 0.22, y - s * 0.42), s * 0.34, w, color);
            let mut prev = Point::new(x - s * 0.85, y + s * 0.8);
            for i in 1..=16 {
                let a = std::f32::consts::PI + std::f32::consts::PI * i as f32 / 16.0;
                let pt = Point::new(
                    x - s * 0.22 + s * 0.63 * a.cos(),
                    y + s * 0.8 + s * 0.62 * a.sin(),
                );
                p.line(prev, pt, w, color);
                prev = pt;
            }
            p.line(
                Point::new(x + s * 0.3, y + s * 0.05),
                Point::new(x + s * 0.9, y + s * 0.05),
                w,
                color,
            );
            p.line(
                Point::new(x + s * 0.62, y - s * 0.22),
                Point::new(x + s * 0.9, y + s * 0.05),
                w,
                color,
            );
            p.line(
                Point::new(x + s * 0.62, y + s * 0.32),
                Point::new(x + s * 0.9, y + s * 0.05),
                w,
                color,
            );
        }
        IconGlyph::Generic => {
            p.border(
                Rect::new(x - s * 0.85, y - s * 0.85, s * 1.7, s * 1.7),
                s * 0.25,
                w,
                color,
            );
            p.circle(c, s * 0.22, color);
        }
    }
}

/// App icon: category-tinted rounded square with a white glyph.
/// Discovered apps without a glyph show their initial letter.
fn draw_app_icon(text: &Text, p: &mut Painter, app: &AppEntry, center: Point, size: f32) {
    let r = Rect::new(center.x - size / 2.0, center.y - size / 2.0, size, size);
    let fill = if app.source == AppSource::Suite {
        category_color(app.category)
    } else {
        chrome::hex(0x5d6b7a)
    };
    p.rounded_rect(r, size * 0.24, fill);
    if app.icon == IconGlyph::Generic && app.source != AppSource::Suite {
        let initial = app
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        text.draw_center(
            p,
            &initial,
            center.x,
            center.y + size * 0.19,
            size * 0.52,
            Color::WHITE,
            true,
        );
    } else {
        draw_glyph(p, app.icon, center, size * 0.32, Color::WHITE);
    }
}

// ---------- drawing ----------

fn draw(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let pal = chrome::palette(app.kind);
    let glass = app.kind == ThemeKind::Glass;
    app.hits.clear();
    app.visible.clear();
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    chrome::draw_background(&mut p, w, h, app.kind, &pal);
    chrome::draw_titlebar(
        text,
        &mut p,
        w,
        "Crabby Launcher",
        "Suite registry, pinned, recent, frequent and search",
        app.kind,
        &pal,
        &mut app.hits,
    );
    draw_toolbar(app, text, &mut p, w, &pal);
    let chips_y = TITLE_H + 64.0;
    draw_section_chips(app, text, &mut p, w, chips_y, &pal);
    let cy = chips_y + 44.0;
    let content_h = h - STATUS_H - TASKBAR_H - DETAIL_H - cy - 18.0;
    if app.menu_open {
        let searching = !app.query.trim().is_empty();
        if searching || app.section != Section::Home {
            draw_filtered(
                app,
                text,
                &mut p,
                16.0,
                cy,
                w - 32.0,
                content_h,
                &pal,
                glass,
            );
        } else {
            match app.style {
                StartStyle::Windows => draw_windows_home(
                    app,
                    text,
                    &mut p,
                    16.0,
                    cy,
                    w - 32.0,
                    content_h,
                    &pal,
                    glass,
                ),
                StartStyle::Linux => draw_linux_home(
                    app,
                    text,
                    &mut p,
                    16.0,
                    cy,
                    w - 32.0,
                    content_h,
                    &pal,
                    glass,
                ),
                StartStyle::Crabby => draw_crabby_home(
                    app,
                    text,
                    &mut p,
                    16.0,
                    cy,
                    w - 32.0,
                    content_h,
                    &pal,
                    glass,
                ),
            }
        }
    } else {
        draw_closed(
            app,
            text,
            &mut p,
            16.0,
            cy,
            w - 32.0,
            content_h,
            &pal,
            glass,
        );
    }
    draw_detail(app, text, &mut p, w, h, &pal, glass);
    draw_taskbar(app, text, &mut p, w, h, &pal);
    chrome::draw_statusbar(
        text,
        &mut p,
        w,
        h,
        &app.status.clone(),
        "Type to search  ·  Enter launch  ·  F1/F2/F3 Start style",
        app.kind,
        &pal,
    );
}

fn draw_toolbar(app: &mut App, text: &Text, p: &mut Painter, w: f32, pal: &Pal) {
    let y = TITLE_H + 12.0;
    // Search field (always focused: typing goes here).
    let field = Rect::new(16.0, y, 430.0, 40.0);
    p.rounded_rect(field, 10.0, pal.field);
    p.border(field, 10.0, 1.6, CRAB);
    draw_glyph(
        p,
        IconGlyph::Search,
        Point::new(field.x() + 22.0, y + 20.0),
        9.0,
        pal.muted,
    );
    if app.query.is_empty() {
        text.draw(
            p,
            "Search apps, keywords, categories",
            field.x() + 42.0,
            y + 26.0,
            14.0,
            pal.faint,
        );
    } else {
        let shown = text.fit(&app.query, 14.5, field.width() - 92.0);
        text.draw(p, &shown, field.x() + 42.0, y + 26.0, 14.5, pal.ink);
        let clear = Rect::new(field.x() + field.width() - 38.0, y + 6.0, 30.0, 28.0);
        chrome::button(
            text,
            p,
            clear,
            "x",
            Btn::Ghost,
            pal,
            clear.contains(app.hover),
            14.0,
        );
        app.hits.push(clear, "clear-query");
    }
    // Start style switcher.
    let label = "Start style";
    let switch_w = 3.0 * 104.0 + 16.0;
    let sx = w - 16.0 - switch_w;
    text.draw_right(p, label, sx - 14.0, y + 26.0, 13.0, pal.muted, true);
    for (i, style) in StartStyle::ALL.iter().enumerate() {
        let r = Rect::new(sx + i as f32 * 108.0, y, 104.0, 40.0);
        let active = *style == app.style;
        if active {
            p.rounded_rect(r, 8.0, CRAB);
        } else {
            p.rounded_rect(
                r,
                8.0,
                if r.contains(app.hover) {
                    pal.card_sel
                } else {
                    pal.key
                },
            );
            p.border(r, 8.0, 1.0, pal.border);
        }
        // Mini Start glyph inside the button, left of the label.
        draw_start_glyph(
            p,
            *style,
            Point::new(r.x() + 19.0, y + 20.0),
            8.0,
            if active { Color::WHITE } else { CRAB },
        );
        text.draw_bold(
            p,
            style.label(),
            r.x() + 36.0,
            y + 25.0,
            14.0,
            if active { Color::WHITE } else { pal.ink },
        );
        app.hits.push(r, format!("style:{}", style.slug()));
    }
    if app.demo {
        let label = "DEMO DATA";
        let cw = text.width(label, 11.0) + 18.0;
        let r = Rect::new(field.x() + field.width() + 14.0, y + 8.0, cw, 24.0);
        p.rounded_rect(r, 12.0, CRAB.with_alpha(36));
        p.border(r, 12.0, 1.0, CRAB.with_alpha(140));
        text.draw_center(p, label, r.x() + cw / 2.0, y + 24.0, 11.0, CRAB, true);
    }
}

fn sections(app: &App) -> Vec<Section> {
    let mut out = vec![
        Section::Home,
        Section::Pinned,
        Section::Recent,
        Section::Frequent,
    ];
    for (cat, _) in app.registry.categories_present() {
        out.push(Section::Cat(cat));
    }
    out
}

fn draw_section_chips(app: &mut App, text: &Text, p: &mut Painter, w: f32, y: f32, pal: &Pal) {
    let mut cx = 16.0;
    for section in sections(app) {
        let label = section.label();
        let bw = text.width(&label, 12.5) + 24.0;
        if cx + bw > w - 16.0 {
            break;
        }
        let r = Rect::new(cx, y, bw, 32.0);
        let active = section == app.section && app.query.trim().is_empty();
        chrome::button(
            text,
            p,
            r,
            &label,
            if active { Btn::Selected } else { Btn::Normal },
            pal,
            r.contains(app.hover),
            12.5,
        );
        app.hits.push(r, section.id());
        cx += bw + 7.0;
    }
    let count = format!("{} apps · {}", app.registry.apps.len(), app.discovered_note);
    text.draw_right(p, &count, w - 16.0, y + 21.0, 12.0, pal.faint, false);
}

/// One app tile in a grid. Registers the hit and visible order.
#[allow(clippy::too_many_arguments)]
fn draw_tile(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    entry: &AppEntry,
    r: Rect,
    pal: &Pal,
    glass: bool,
) {
    let selected = app.selected.as_deref() == Some(entry.id.as_str());
    let hover = r.contains(app.hover);
    if glass {
        p.glass_panel(r, 10.0, if selected { pal.card_sel } else { pal.card }, 7.0);
    } else {
        p.rounded_rect(
            r,
            10.0,
            if selected || hover {
                pal.card_sel
            } else {
                pal.card
            },
        );
    }
    p.border(
        r,
        10.0,
        if selected { 1.8 } else { 1.0 },
        if selected { CRAB } else { pal.border },
    );
    draw_app_icon(
        text,
        p,
        entry,
        Point::new(r.x() + r.width() / 2.0, r.y() + r.height() / 2.0 - 14.0),
        40.0,
    );
    let name = text.fit(&entry.name, 12.5, r.width() - 12.0);
    text.draw_center(
        p,
        &name,
        r.x() + r.width() / 2.0,
        r.y() + r.height() / 2.0 + 24.0,
        12.5,
        pal.ink,
        selected,
    );
    if app.registry.is_pinned(&entry.id) {
        p.circle(
            Point::new(r.x() + r.width() - 11.0, r.y() + 11.0),
            4.0,
            CRAB,
        );
    }
    if !entry.launchable {
        text.draw_center(
            p,
            "not launchable",
            r.x() + r.width() / 2.0,
            r.y() + r.height() - 6.0,
            10.0,
            pal.warn,
            false,
        );
    }
    app.hits.push(r, format!("app:{}", entry.id));
    app.visible.push(entry.id.clone());
}

/// Grid of tiles; returns how many were shown (rest are counted
/// in a "+n more" note by the caller).
#[allow(clippy::too_many_arguments)]
fn draw_grid(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    entries: &[AppEntry],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cols: usize,
    pal: &Pal,
    glass: bool,
) -> usize {
    let gap = 10.0;
    let tile_w = (w - gap * (cols as f32 - 1.0)) / cols as f32;
    let rows = ((h + gap) / 94.0).floor().max(1.0) as usize;
    let tile_h = ((h - gap * (rows as f32 - 1.0)) / rows as f32).clamp(72.0, 108.0);
    let mut shown = 0;
    for (i, entry) in entries.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        if row >= rows {
            break;
        }
        let r = Rect::new(
            x + col as f32 * (tile_w + gap),
            y + row as f32 * (tile_h + gap),
            tile_w,
            tile_h,
        );
        draw_tile(app, text, p, entry, r, pal, glass);
        shown += 1;
    }
    shown
}

/// Compact list row (icon, name, description).
#[allow(clippy::too_many_arguments)]
fn draw_row(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    entry: &AppEntry,
    r: Rect,
    pal: &Pal,
    show_desc: bool,
) {
    let selected = app.selected.as_deref() == Some(entry.id.as_str());
    if selected || r.contains(app.hover) {
        p.rounded_rect(r, 8.0, pal.card_sel);
        if selected {
            p.border(r, 8.0, 1.4, CRAB);
        }
    }
    draw_app_icon(
        text,
        p,
        entry,
        Point::new(r.x() + 24.0, r.y() + r.height() / 2.0),
        32.0,
    );
    text.draw_bold(
        p,
        &text.fit(&entry.name, 13.5, r.width() - 70.0),
        r.x() + 48.0,
        r.y()
            + if show_desc {
                20.0
            } else {
                r.height() / 2.0 + 5.0
            },
        13.5,
        pal.ink,
    );
    if show_desc {
        text.draw(
            p,
            &text.fit(&entry.description, 11.5, r.width() - 70.0),
            r.x() + 48.0,
            r.y() + 38.0,
            11.5,
            pal.muted,
        );
    }
    app.hits.push(r, format!("app:{}", entry.id));
    app.visible.push(entry.id.clone());
}

fn more_note(text: &Text, p: &mut Painter, shown: usize, total: usize, x: f32, y: f32, pal: &Pal) {
    if total > shown {
        text.draw(
            p,
            &format!(
                "+{} more - search or pick a category to narrow down",
                total - shown
            ),
            x,
            y,
            12.0,
            pal.faint,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_filtered(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    // Linux style keeps its category sidebar while filtering.
    let (gx, gw) = if app.style == StartStyle::Linux {
        draw_linux_sidebar(app, text, p, x, y, 216.0, h, pal, glass);
        (x + 232.0, w - 232.0)
    } else {
        (x, w)
    };
    let entries = app.section_entries();
    // Keep the selection inside the filtered set so Enter and
    // the detail strip always act on a visible result.
    if !entries.is_empty() && !entries.iter().any(|e| Some(&e.id) == app.selected.as_ref()) {
        app.selected = Some(entries[0].id.clone());
    }
    let panel = Rect::new(gx - 8.0, y, gw + 16.0, h);
    chrome::card(p, panel, pal, glass);
    let title = if app.query.trim().is_empty() {
        format!("{} ({})", app.section.label(), entries.len())
    } else {
        format!("Results for \"{}\" ({})", app.query.trim(), entries.len())
    };
    chrome::heading(text, p, &title, gx + 8.0, y + 26.0, pal);
    if entries.is_empty() {
        let msg = if app.query.trim().is_empty() {
            "Nothing here yet. Launch an app and it will appear in Recent and Frequent."
        } else {
            "No apps match. Try a shorter search or another category."
        };
        text.draw(p, msg, gx + 8.0, y + 60.0, 13.5, pal.muted);
        return;
    }
    let cols = if gw > 900.0 { 7 } else { 5 };
    let shown = draw_grid(
        app,
        text,
        p,
        &entries,
        gx + 8.0,
        y + 42.0,
        gw - 16.0,
        h - 72.0,
        cols,
        pal,
        glass,
    );
    more_note(text, p, shown, entries.len(), gx + 8.0, y + h - 12.0, pal);
}

#[allow(clippy::too_many_arguments)]
fn draw_windows_home(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    let left_w = w * 0.60;
    let panel = Rect::new(x, y, left_w, h);
    chrome::card(p, panel, pal, glass);
    chrome::heading(text, p, "Pinned", x + 18.0, y + 28.0, pal);
    text.draw_right(
        p,
        "All apps >",
        x + left_w - 18.0,
        y + 28.0,
        12.5,
        pal.muted,
        false,
    );
    let pinned: Vec<AppEntry> = app.registry.pinned_apps().into_iter().cloned().collect();
    let grid_h = 84.0 * 2.0 + 10.0;
    let shown = draw_grid(
        app,
        text,
        p,
        &pinned,
        x + 18.0,
        y + 42.0,
        left_w - 36.0,
        grid_h,
        6,
        pal,
        glass,
    );
    more_note(
        text,
        p,
        shown,
        pinned.len(),
        x + 18.0,
        y + 42.0 + grid_h + 16.0,
        pal,
    );

    let rec_y = y + 42.0 + grid_h + 34.0;
    chrome::heading(text, p, "Recommended", x + 18.0, rec_y, pal);
    text.draw_right(
        p,
        "Recent and frequent",
        x + left_w - 18.0,
        rec_y,
        12.0,
        pal.faint,
        false,
    );
    let recent: Vec<AppEntry> = app.registry.recent(4).into_iter().cloned().collect();
    if recent.is_empty() {
        text.draw(
            p,
            "Apps you launch will be recommended here.",
            x + 18.0,
            rec_y + 30.0,
            13.0,
            pal.muted,
        );
    }
    for (i, entry) in recent.iter().enumerate() {
        let r = Rect::new(
            x + 12.0,
            rec_y + 12.0 + i as f32 * 48.0,
            left_w - 24.0,
            46.0,
        );
        if r.y() + 46.0 > y + h - 6.0 {
            break;
        }
        draw_row(app, text, p, entry, r, pal, true);
    }

    // All apps alphabetical list.
    let rx = x + left_w + 16.0;
    let rw = x + w - rx;
    let rpanel = Rect::new(rx, y, rw, h);
    chrome::card(p, rpanel, pal, glass);
    chrome::heading(text, p, "All apps", rx + 18.0, y + 28.0, pal);
    let all: Vec<AppEntry> = app.registry.all_sorted().into_iter().cloned().collect();
    let row_h = 35.0;
    let max_rows = ((h - 96.0) / row_h).floor().max(1.0) as usize;
    for (i, entry) in all.iter().take(max_rows).enumerate() {
        let r = Rect::new(
            rx + 10.0,
            y + 42.0 + i as f32 * row_h,
            rw - 20.0,
            row_h - 2.0,
        );
        draw_row(app, text, p, entry, r, pal, false);
    }
    more_note(
        text,
        p,
        max_rows.min(all.len()),
        all.len(),
        rx + 18.0,
        y + h - 14.0,
        pal,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_linux_sidebar(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    let panel = Rect::new(x, y, w, h);
    if glass {
        p.glass_panel(panel, 10.0, pal.sidebar, 7.0);
        p.border(panel, 10.0, 1.0, pal.border);
    } else {
        p.rounded_rect(panel, 10.0, pal.sidebar);
    }
    let ink = pal.on_chrome;
    let muted = pal.on_chrome_muted;
    let mut cy = y + 14.0;
    let counts: Vec<(Section, usize)> = {
        let mut v = vec![
            (Section::Home, app.registry.apps.len()),
            (Section::Pinned, app.registry.pinned_apps().len()),
            (Section::Recent, app.registry.recent(48).len()),
            (Section::Frequent, app.registry.frequent(48).len()),
        ];
        for (cat, n) in app.registry.categories_present() {
            v.push((Section::Cat(cat), n));
        }
        v
    };
    for (i, (section, count)) in counts.iter().enumerate() {
        if i == 4 {
            cy += 8.0;
            p.fill_rect(
                Rect::new(x + 14.0, cy, w - 28.0, 1.0),
                Color::WHITE.with_alpha(45),
            );
            cy += 10.0;
            text.draw(p, "CATEGORIES", x + 16.0, cy + 12.0, 10.5, muted);
            cy += 22.0;
        }
        let r = Rect::new(x + 8.0, cy, w - 16.0, 32.0);
        if r.y() + 32.0 > y + h - 6.0 {
            break;
        }
        let active = *section == app.section && app.query.trim().is_empty();
        if active {
            p.rounded_rect(r, 8.0, CRAB);
        } else if r.contains(app.hover) {
            p.rounded_rect(r, 8.0, Color::WHITE.with_alpha(24));
        }
        text.draw_bold(
            p,
            &section.label(),
            r.x() + 12.0,
            cy + 21.0,
            13.0,
            if active { Color::WHITE } else { ink },
        );
        text.draw_right(
            p,
            &count.to_string(),
            r.x() + r.width() - 12.0,
            cy + 21.0,
            12.0,
            if active {
                Color::WHITE.with_alpha(210)
            } else {
                muted
            },
            false,
        );
        app.hits.push(r, section.id());
        cy += 36.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_linux_home(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    draw_linux_sidebar(app, text, p, x, y, 216.0, h, pal, glass);
    let gx = x + 232.0;
    let gw = w - 232.0;
    chrome::heading(text, p, "All apps", gx, y + 18.0, pal);
    text.draw_right(
        p,
        "Pinned apps carry an orange dot",
        x + w,
        y + 18.0,
        12.0,
        pal.faint,
        false,
    );
    let all: Vec<AppEntry> = app.registry.all_sorted().into_iter().cloned().collect();
    let shown = draw_grid(
        app,
        text,
        p,
        &all,
        gx,
        y + 32.0,
        gw,
        h - 58.0,
        6,
        pal,
        glass,
    );
    more_note(text, p, shown, all.len(), gx, y + h - 4.0, pal);
}

#[allow(clippy::too_many_arguments)]
fn draw_crabby_home(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    // Hero band: big crab mark, suite counts.
    let hero = Rect::new(x, y, w, 84.0);
    p.rounded_rect_gradient(hero, 12.0, chrome::hex(0x1d3d63), chrome::hex(0x10243e));
    p.border(hero, 12.0, 1.0, CRAB.with_alpha(160));
    chrome::crab_mark(p, Point::new(x + 58.0, y + 44.0), 30.0, CRAB);
    text.draw_bold(p, "Crabby Start", x + 112.0, y + 40.0, 24.0, Color::WHITE);
    let suite_n = app
        .registry
        .apps
        .iter()
        .filter(|a| a.source == AppSource::Suite)
        .count();
    let sub = format!(
        "{suite_n} Crabby suite apps · {} total in the registry · {}",
        app.registry.apps.len(),
        app.discovered_note
    );
    text.draw(
        p,
        &sub,
        x + 112.0,
        y + 64.0,
        13.0,
        Color::WHITE.with_alpha(190),
    );
    text.draw_right(
        p,
        "Pure Rust · own engine · no shell launches",
        x + w - 20.0,
        y + 64.0,
        12.0,
        Color::WHITE.with_alpha(150),
        false,
    );

    let py = y + 100.0;
    chrome::heading(text, p, "Pinned", x, py + 16.0, pal);
    let pinned: Vec<AppEntry> = app.registry.pinned_apps().into_iter().cloned().collect();
    let grid_h = 196.0;
    let shown = draw_grid(
        app,
        text,
        p,
        &pinned,
        x,
        py + 28.0,
        w,
        grid_h,
        8,
        pal,
        glass,
    );
    more_note(
        text,
        p,
        shown,
        pinned.len(),
        x,
        py + 28.0 + grid_h + 16.0,
        pal,
    );

    let fy = py + 28.0 + grid_h + 30.0;
    if fy + 100.0 <= y + h {
        chrome::heading(text, p, "Frequent", x, fy + 16.0, pal);
        let frequent: Vec<AppEntry> = app.registry.frequent(8).into_iter().cloned().collect();
        if frequent.is_empty() {
            text.draw(
                p,
                "Apps you launch often will gather here.",
                x,
                fy + 46.0,
                13.0,
                pal.muted,
            );
        } else {
            draw_grid(
                app,
                text,
                p,
                &frequent,
                x,
                fy + 28.0,
                w,
                96.0,
                8,
                pal,
                glass,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_closed(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    let panel = Rect::new(x, y, w, h);
    chrome::card(p, panel, pal, glass);
    chrome::crab_mark(p, Point::new(x + w / 2.0, y + h / 2.0 - 56.0), 44.0, CRAB);
    text.draw_center(
        p,
        "Start menu closed",
        x + w / 2.0,
        y + h / 2.0 + 28.0,
        20.0,
        pal.ink,
        true,
    );
    text.draw_center(
        p,
        &format!(
            "Press the {} Start button on the taskbar below to reopen it.",
            app.style.label()
        ),
        x + w / 2.0,
        y + h / 2.0 + 54.0,
        13.5,
        pal.muted,
        false,
    );
}

fn draw_detail(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    w: f32,
    h: f32,
    pal: &Pal,
    glass: bool,
) {
    let y = h - STATUS_H - TASKBAR_H - DETAIL_H - 8.0;
    let panel = Rect::new(16.0, y, w - 32.0, DETAIL_H);
    chrome::card(p, panel, pal, glass);
    let Some(entry) = app
        .selected
        .as_ref()
        .and_then(|id| app.registry.get(id).cloned())
    else {
        text.draw(
            p,
            "Select an app to see its details.",
            34.0,
            y + 40.0,
            14.0,
            pal.muted,
        );
        return;
    };
    draw_app_icon(text, p, &entry, Point::new(48.0, y + DETAIL_H / 2.0), 44.0);
    let tx = 84.0;
    let title = format!(
        "{}  ·  {}  ·  {}",
        entry.name,
        entry.category.label(),
        entry.source.label()
    );
    text.draw_bold(
        p,
        &text.fit(&title, 15.0, w - 560.0),
        tx,
        y + 27.0,
        15.0,
        pal.ink,
    );
    let detail = if entry.note.is_empty() {
        entry.description.clone()
    } else {
        format!("{} {}", entry.description, entry.note)
    };
    text.draw(
        p,
        &text.fit(&detail, 12.5, w - 560.0),
        tx,
        y + 47.0,
        12.5,
        pal.muted,
    );
    let cmd = if entry.argv.is_empty() {
        "no launch target".to_string()
    } else {
        entry.command_line()
    };
    text.draw_right(
        p,
        &text.fit(&cmd, 12.0, 260.0),
        w - 16.0 - 252.0,
        y + 40.0,
        12.0,
        pal.faint,
        false,
    );
    let pinned = app.registry.is_pinned(&entry.id);
    let pin_r = Rect::new(w - 16.0 - 240.0, y + 14.0, 108.0, 38.0);
    chrome::button(
        text,
        p,
        pin_r,
        if pinned { "Unpin" } else { "Pin to Start" },
        Btn::Normal,
        pal,
        pin_r.contains(app.hover),
        13.0,
    );
    app.hits.push(pin_r, "pin-toggle");
    let launch_r = Rect::new(w - 16.0 - 122.0, y + 14.0, 106.0, 38.0);
    chrome::button(
        text,
        p,
        launch_r,
        if app.demo { "Launch (demo)" } else { "Launch" },
        if entry.launchable {
            Btn::Accent
        } else {
            Btn::Disabled
        },
        pal,
        launch_r.contains(app.hover),
        13.5,
    );
    app.hits.push(launch_r, "launch");
}

/// The Start button glyph for a style: Windows four panes,
/// Linux app grid, Crabby crab mark.
fn draw_start_glyph(p: &mut Painter, style: StartStyle, c: Point, s: f32, color: Color) {
    match style {
        StartStyle::Windows => {
            let cell = s * 0.82;
            let gap = s * 0.22;
            for row in 0..2 {
                for col in 0..2 {
                    p.rounded_rect(
                        Rect::new(
                            c.x - cell - gap / 2.0 + col as f32 * (cell + gap),
                            c.y - cell - gap / 2.0 + row as f32 * (cell + gap),
                            cell,
                            cell,
                        ),
                        1.5,
                        color,
                    );
                }
            }
        }
        StartStyle::Linux => {
            for row in 0..3 {
                for col in 0..3 {
                    p.circle(
                        Point::new(
                            c.x + (col as f32 - 1.0) * s * 0.72,
                            c.y + (row as f32 - 1.0) * s * 0.72,
                        ),
                        s * 0.26,
                        color,
                    );
                }
            }
        }
        StartStyle::Crabby => chrome::crab_mark(p, c, s * 0.95, color),
    }
}

fn draw_taskbar(app: &mut App, text: &Text, p: &mut Painter, w: f32, h: f32, pal: &Pal) {
    let y = h - STATUS_H - TASKBAR_H;
    p.fill_rect(
        Rect::new(0.0, y, w, TASKBAR_H),
        if app.kind == ThemeKind::Glass {
            chrome::hex(0x10243e)
        } else {
            pal.chrome
        },
    );
    p.fill_rect(Rect::new(0.0, y, w, 2.0), CRAB);
    // Start button: glyph follows the chosen style.
    let start = Rect::new(12.0, y + 7.0, 132.0, TASKBAR_H - 14.0);
    p.rounded_rect(
        start,
        9.0,
        if app.menu_open {
            CRAB
        } else if start.contains(app.hover) {
            Color::WHITE.with_alpha(36)
        } else {
            Color::WHITE.with_alpha(20)
        },
    );
    draw_start_glyph(
        p,
        app.style,
        Point::new(start.x() + 26.0, y + TASKBAR_H / 2.0),
        10.0,
        Color::WHITE,
    );
    text.draw_bold(
        p,
        "Start",
        start.x() + 48.0,
        y + TASKBAR_H / 2.0 + 6.0,
        15.0,
        Color::WHITE,
    );
    app.hits.push(start, "start-toggle");
    // Pinned mini-icons, as on a real taskbar.
    let pinned: Vec<AppEntry> = app.registry.pinned_apps().into_iter().cloned().collect();
    let mut cx = start.x() + start.width() + 22.0;
    for entry in pinned.iter().take(10) {
        let r = Rect::new(cx, y + 8.0, 38.0, TASKBAR_H - 16.0);
        if r.contains(app.hover) {
            p.rounded_rect(r, 8.0, Color::WHITE.with_alpha(30));
        }
        draw_app_icon(
            text,
            p,
            entry,
            Point::new(cx + 19.0, y + TASKBAR_H / 2.0),
            30.0,
        );
        app.hits.push(r, format!("app:{}", entry.id));
        cx += 44.0;
    }
    let right = if app.demo {
        "Taskbar preview · Tue 5:05 PM".to_string()
    } else {
        "Taskbar preview".to_string()
    };
    text.draw_right(
        p,
        &right,
        w - 16.0,
        y + TASKBAR_H / 2.0 + 5.0,
        12.5,
        Color::WHITE.with_alpha(180),
        false,
    );
}

// ---------- args + main ----------

struct Args {
    theme: Option<ThemeKind>,
    style: Option<StartStyle>,
    render: Option<String>,
    demo: bool,
    help: bool,
    store: Option<PathBuf>,
    query: Option<String>,
    section: Option<Section>,
    closed: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        theme: None,
        style: None,
        render: None,
        demo: false,
        help: false,
        store: None,
        query: None,
        section: None,
        closed: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        let value =
            |it: &mut std::iter::Skip<std::env::Args>, name: &str| -> Result<String, String> {
                inline
                    .clone()
                    .or_else(|| it.next())
                    .ok_or_else(|| format!("{name} needs a value"))
            };
        match key.as_str() {
            "--help" | "-h" => a.help = true,
            "--demo" => a.demo = true,
            "--closed" => a.closed = true,
            "--theme" => {
                let v = value(&mut it, "--theme")?;
                a.theme = Some(
                    chrome::theme_from_str(&v)
                        .ok_or_else(|| format!("unknown theme {v:?} (light|dark|glass)"))?,
                );
            }
            "--style" => {
                let v = value(&mut it, "--style")?;
                a.style = Some(
                    StartStyle::from_slug(&v)
                        .ok_or_else(|| format!("unknown style {v:?} (windows|linux|crabby)"))?,
                );
            }
            "--render" => a.render = Some(value(&mut it, "--render")?),
            "--store" => a.store = Some(PathBuf::from(value(&mut it, "--store")?)),
            "--query" => a.query = Some(value(&mut it, "--query")?),
            "--section" => {
                let v = value(&mut it, "--section")?;
                a.section = Some(match v.to_ascii_lowercase().as_str() {
                    "home" => Section::Home,
                    "pinned" => Section::Pinned,
                    "recent" => Section::Recent,
                    "frequent" => Section::Frequent,
                    other => Category::from_label(other)
                        .map(Section::Cat)
                        .ok_or_else(|| format!("unknown section {v:?}"))?,
                });
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Launcher — suite registry and customizable Start menu

Usage: crabby-launcher [--theme light|dark|glass]
                       [--style windows|linux|crabby] [--demo]
                       [--store PATH] [--query TEXT]
                       [--section home|pinned|recent|frequent|CATEGORY]
                       [--closed] [--render out.png]

  --theme <name>   Start in Light, Dark or Glass (default: light;
                   env CRABBY_LAUNCHER_THEME works too)
  --style <name>   Start style (default: host convention, Windows
                   on Windows, Linux elsewhere; Crabby is opt-in;
                   env CRABBY_LAUNCHER_STYLE works too)
  --demo           Seeded demo registry (labelled); launches are
                   dry runs that show the exact argv
  --store <path>   Persist style, pins and usage to this file
                   (env CRABBY_LAUNCHER_STORE works too)
  --query <text>   Start with this search text
  --section <name> Start on this section
  --closed         Start with the menu closed (taskbar only)
  --render <path>  Render one frame headlessly to a PNG and exit
                   (demo state; env CRABBY_LAUNCHER_RENDER too)
  --help           This text

Keys: type to search, Enter launches the selection, arrows move,
Esc clears the search, F1/F2/F3 switch the Start style.

Honest limits: binary .lnk shortcut targets are listed but not
launchable yet, and URL shortcuts open through the OS handler.
";

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-launcher: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    let kind = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_LAUNCHER_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let style = args
        .style
        .or_else(|| {
            std::env::var("CRABBY_LAUNCHER_STYLE")
                .ok()
                .and_then(|v| StartStyle::from_slug(&v))
        })
        .unwrap_or_else(StartStyle::host_default);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_LAUNCHER_RENDER").ok());
    let demo = args.demo || render.is_some();
    let store = if demo {
        None
    } else {
        args.store
            .clone()
            .or_else(|| std::env::var_os("CRABBY_LAUNCHER_STORE").map(PathBuf::from))
    };
    let mut app = App::new(kind, style, demo, store);
    if let Some(q) = &args.query {
        app.query = q.clone();
    }
    if let Some(section) = args.section {
        app.section = section;
    }
    if args.closed {
        app.menu_open = false;
    }
    let text = Text::load();

    if let Some(path) = render {
        let (w, h) = (1280u32, 820u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&mut app, &text, &mut fb, w as f32, h as f32, 1.0);
        let png = encode_png_argb(fb.pixels(), w, h);
        if let Some(parent) = PathBuf::from(&path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(&path, png).expect("write screenshot png");
        println!("rendered {path} ({w}x{h})");
        return;
    }

    let config = WindowConfig {
        title: "Crabby Launcher".into(),
        width: 1180,
        height: 780,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-launcher: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut dirty = true;
    loop {
        match window.next_event(Duration::from_millis(250)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
                dirty = true;
            }
            Some(Event::MouseMove { x, y, .. }) => {
                app.hover = Point::new(x as f32, y as f32);
                dirty = true;
            }
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => {
                app.click(Point::new(x as f32, y as f32));
                dirty = true;
            }
            Some(Event::Text(s)) => {
                for c in s.chars() {
                    if !c.is_control() && app.query.len() < 64 {
                        app.query.push(c);
                        app.menu_open = true;
                    }
                }
                dirty = true;
            }
            Some(Event::Key {
                key, pressed: true, ..
            }) => {
                match key {
                    PKey::Backspace => {
                        app.query.pop();
                    }
                    PKey::Enter => app.launch_selected(),
                    PKey::Escape => {
                        if !app.query.is_empty() {
                            app.query.clear();
                        } else {
                            app.menu_open = false;
                        }
                    }
                    PKey::Left | PKey::Up => app.move_selection(-1),
                    PKey::Right | PKey::Down => app.move_selection(1),
                    PKey::F(1) => app.activate("style:windows"),
                    PKey::F(2) => app.activate("style:linux"),
                    PKey::F(3) => app.activate("style:crabby"),
                    PKey::Tab => {
                        let all = sections(&app);
                        let cur = all.iter().position(|s| *s == app.section).unwrap_or(0);
                        app.section = all[(cur + 1) % all.len()];
                        app.menu_open = true;
                    }
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
            dirty = false;
        }
    }
    app.persist();
}

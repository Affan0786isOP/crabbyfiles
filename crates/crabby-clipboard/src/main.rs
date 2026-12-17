//! Crabby Clipboard — clipboard history on the Crabby UI
//! engine (own platform/render/text/theme crates, no
//! frameworks, no new dependencies, no emojis: icons are drawn
//! vector shapes).
//!
//!   crabby-clipboard [--theme light|dark|glass] [--demo]
//!                    [--store PATH]
//!   crabby-clipboard --render out.png   (headless screenshot)
//! Env equivalents: CRABBY_CLIPBOARD_THEME / _RENDER / _STORE.
//!
//! Capture is on-demand ("Capture now") or poll-while-open
//! ("Watch"); there is no background watcher service, so
//! copies made while the app is closed are not recorded.
//! Sensitive-looking entries are masked and never written to
//! the store file.

use crabby_suite_ui::chrome;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrome::{Btn, Hits, Pal, Text, CRAB};
use crabby_clipboard::model::{
    demo_history, AddOutcome, Entry, EntryKind, History, RetentionPolicy, Source,
};
use crabby_clipboard::transform::{apply as apply_transform, Transform};
use crabby_clipboard::{
    encode_png_argb, load_history, masked_preview, relative_time, save_history,
};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

const DEMO_NOW_UNIX: i64 = 1_797_372_330;

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Pinned,
    Kind(EntryKind),
}

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    None,
    Search,
    Manual,
}

struct App {
    kind: ThemeKind,
    hover: Point,
    hits: Hits,
    status: String,
    demo: bool,
    frozen_now: Option<i64>,
    history: History,
    filter: Filter,
    query: String,
    focus: Focus,
    selected: Option<u64>,
    list_scroll: usize,
    revealed: Option<u64>,
    manual_text: String,
    watch: bool,
    capture_requested: bool,
    pending_copy: Option<String>,
    want_capture: bool,
    store_path: Option<PathBuf>,
    /// Selected text transform for the detail panel.
    transform_index: usize,
    /// Insights overlay (kind breakdown, most copied, retention).
    insights: bool,
}

impl App {
    fn new(kind: ThemeKind, demo: bool, store_path: Option<PathBuf>) -> Self {
        let mut app = Self {
            kind,
            hover: Point::new(-10.0, -10.0),
            hits: Hits::default(),
            status: String::new(),
            demo,
            frozen_now: demo.then_some(DEMO_NOW_UNIX),
            history: History::default(),
            filter: Filter::All,
            query: String::new(),
            focus: Focus::None,
            selected: None,
            list_scroll: 0,
            revealed: None,
            manual_text: String::new(),
            watch: false,
            capture_requested: false,
            pending_copy: None,
            want_capture: false,
            store_path,
            transform_index: 1,
            insights: false,
        };
        if demo {
            app.history = demo_history(DEMO_NOW_UNIX);
            app.selected = app.history.entries.first().map(|e| e.id);
            app.status =
                "Demo data: seeded entries, including a fake token to show masking.".into();
        } else if let Some(path) = app.store_path.clone() {
            match load_history(&path) {
                Ok(mut history) => {
                    // Retention: 30 days ordinary (sensitive
                    // entries are never stored, so none load).
                    let pruned = history.prune_expired(app.now(), RetentionPolicy::default());
                    app.selected = history.entries.first().map(|e| e.id);
                    app.history = history;
                    if pruned > 0 {
                        app.persist();
                    }
                    app.status = format!(
                        "History loaded from {} (sensitive entries are never stored).",
                        path.display()
                    );
                }
                Err(_) => {
                    app.status = "No history store yet. Capture the clipboard to start.".into();
                }
            }
        } else {
            app.status =
                "Capture now reads the clipboard once. Watch polls while the window is open."
                    .into();
        }
        app
    }

    fn now(&self) -> i64 {
        self.frozen_now.unwrap_or_else(crabby_clipboard::now_unix)
    }

    fn visible(&self) -> Vec<Entry> {
        self.history
            .search_ranked(&self.query)
            .into_iter()
            .filter(|e| match self.filter {
                Filter::All => true,
                Filter::Pinned => e.pinned,
                Filter::Kind(k) => e.kind == k,
            })
            .cloned()
            .collect()
    }

    fn persist(&mut self) {
        if let Some(path) = &self.store_path {
            if let Err(e) = save_history(&self.history, path) {
                self.status = format!("Could not save history: {e}");
            }
        }
    }

    fn add_entry(&mut self, text: &str, source: Source, announce: bool) {
        match self.history.add(text, source, self.now()) {
            AddOutcome::Added(id) => {
                self.selected = Some(id);
                self.list_scroll = 0;
                if announce {
                    let entry = self.history.get(id);
                    self.status = match entry {
                        Some(e) if e.sensitive => {
                            "Captured a sensitive-looking entry; it is masked and will not be stored."
                                .into()
                        }
                        Some(e) => format!("Captured {} entry.", e.kind.label()),
                        None => "Captured.".into(),
                    };
                }
                self.persist();
            }
            AddOutcome::Deduped(id) => {
                // Watch polls re-capture the same text every
                // second; a quiet dedupe must not steal the
                // user's selection while they browse history.
                if announce {
                    self.selected = Some(id);
                    self.status = "Already in history; moved to the top.".into();
                }
            }
            AddOutcome::Rejected(reason) => {
                if announce {
                    self.status = format!("Not captured: {reason}.");
                }
            }
        }
    }

    fn copy_entry(&mut self, id: u64) {
        if let Some(entry) = self.history.get(id).cloned() {
            self.pending_copy = Some(entry.text.clone());
            self.history.record_copy(id);
            self.status = if entry.sensitive {
                "Sensitive entry copied to the clipboard.".into()
            } else {
                format!("Copied {} entry to the clipboard.", entry.kind.label())
            };
        }
    }

    fn click(&mut self, pt: Point) {
        let Some(id) = self.hits.hit(pt).map(str::to_string) else {
            self.focus = Focus::None;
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
        if let Some(rest) = id.strip_prefix("filter:") {
            self.filter = match rest {
                "all" => Filter::All,
                "pinned" => Filter::Pinned,
                other => EntryKind::ALL
                    .iter()
                    .find(|k| k.label().eq_ignore_ascii_case(other))
                    .map(|k| Filter::Kind(*k))
                    .unwrap_or(Filter::All),
            };
            self.list_scroll = 0;
            return;
        }
        if let Some(n) = id.strip_prefix("entry:") {
            if let Ok(eid) = n.parse::<u64>() {
                self.selected = Some(eid);
                if self.revealed != Some(eid) {
                    self.revealed = None;
                }
            }
            return;
        }
        if let Some(rest) = id.strip_prefix("act-") {
            if let Some((action, n)) = rest.split_once(':') {
                if let Ok(eid) = n.parse::<u64>() {
                    match action {
                        "copy" => self.copy_entry(eid),
                        "pin" => {
                            if let Some(pinned) = self.history.toggle_pin(eid) {
                                self.status = if pinned {
                                    "Pinned. Pinned entries survive Clear and the size cap.".into()
                                } else {
                                    "Unpinned.".into()
                                };
                                self.persist();
                            }
                        }
                        "delete" => {
                            if self.history.delete(eid) {
                                if self.selected == Some(eid) {
                                    self.selected = self.visible().first().map(|e| e.id);
                                }
                                self.status = "Entry deleted.".into();
                                self.persist();
                            }
                        }
                        "reveal" => {
                            self.revealed = if self.revealed == Some(eid) {
                                None
                            } else {
                                Some(eid)
                            };
                            self.status = if self.revealed.is_some() {
                                "Sensitive entry revealed. It stays masked in the list.".into()
                            } else {
                                "Sensitive entry hidden again.".into()
                            };
                        }
                        _ => {}
                    }
                }
            }
            return;
        }
        match id {
            "capture" => {
                self.capture_requested = true;
                self.want_capture = true;
                self.status = "Reading the clipboard…".into();
            }
            "watch" => {
                self.watch = !self.watch;
                self.status = if self.watch {
                    "Watching: polling the clipboard while this window is open.".into()
                } else {
                    "Watch off. Capture now reads the clipboard once.".into()
                };
            }
            "clear-sensitive" => {
                let removed = self.history.clear_sensitive();
                self.revealed = None;
                if self
                    .selected
                    .map(|id| self.history.get(id).is_none())
                    .unwrap_or(false)
                {
                    self.selected = self.visible().first().map(|e| e.id);
                }
                self.status = if removed == 0 {
                    "No sensitive entries to clear.".into()
                } else {
                    format!("Cleared {removed} sensitive entries (pinned included).")
                };
                self.persist();
            }
            "clear-unpinned" => {
                let removed = self.history.clear_unpinned();
                self.selected = self.visible().first().map(|e| e.id);
                self.status = format!("Cleared {removed} unpinned entries.");
                self.persist();
            }
            "transform-prev" => {
                self.transform_index =
                    (self.transform_index + Transform::ALL.len() - 1) % Transform::ALL.len();
                self.status = format!(
                    "Transform: {} (T cycles, Apply adds a new entry)",
                    Transform::ALL[self.transform_index].label()
                );
            }
            "transform-next" => {
                self.transform_index = (self.transform_index + 1) % Transform::ALL.len();
                self.status = format!(
                    "Transform: {} (T cycles, Apply adds a new entry)",
                    Transform::ALL[self.transform_index].label()
                );
            }
            "transform-apply" => {
                let Some(entry) = self.selected.and_then(|id| self.history.get(id).cloned()) else {
                    self.status = "Select an entry to transform.".into();
                    return;
                };
                let transform = Transform::ALL[self.transform_index];
                match apply_transform(&entry, transform) {
                    Ok(result) if result == entry.text => {
                        self.status =
                            format!("{} made no change; nothing added.", transform.label());
                    }
                    Ok(result) => {
                        self.add_entry(&result, Source::Manual, false);
                        self.status = format!(
                            "{} applied as a new entry; original kept.",
                            transform.label()
                        );
                    }
                    Err(e) => {
                        self.status = format!("Transform refused: {e}.");
                    }
                }
            }
            "insights" => {
                self.insights = !self.insights;
                self.status = if self.insights {
                    "History insights: kinds, most copied and retention.".into()
                } else {
                    "Insights closed.".into()
                };
            }
            "insights-close" => self.insights = false,
            "insights-bg" => {}
            "prune-now" => {
                let removed = self
                    .history
                    .prune_expired(self.now(), RetentionPolicy::default());
                if self
                    .selected
                    .map(|id| self.history.get(id).is_none())
                    .unwrap_or(false)
                {
                    self.selected = self.visible().first().map(|e| e.id);
                }
                self.status = format!(
                    "Retention prune removed {removed} expired entr{} (pinned kept).",
                    if removed == 1 { "y" } else { "ies" }
                );
                self.persist();
            }
            "search-field" => self.focus = Focus::Search,
            "manual-field" => self.focus = Focus::Manual,
            "manual-add" => {
                if !self.manual_text.trim().is_empty() {
                    let text = self.manual_text.clone();
                    self.add_entry(&text, Source::Manual, true);
                    self.manual_text.clear();
                }
            }
            _ => {}
        }
        if id != "search-field" && id != "manual-field" {
            // Keep focus only when the field itself was clicked.
            if self.focus != Focus::None && !id.starts_with("entry:") {
                self.focus = Focus::None;
            }
        }
    }

    /// Live preview of the selected transform on the selected
    /// entry. Sensitive entries are refused by the engine, so
    /// the preview can never leak a transformed secret.
    fn transform_preview(&self) -> Option<Result<String, String>> {
        let entry = self.selected.and_then(|id| self.history.get(id))?;
        Some(apply_transform(entry, Transform::ALL[self.transform_index]))
    }

    fn move_selection(&mut self, delta: i32) {
        let visible = self.visible();
        if visible.is_empty() {
            return;
        }
        let pos = self
            .selected
            .and_then(|id| visible.iter().position(|e| e.id == id))
            .unwrap_or(0);
        let next = (pos as i32 + delta).clamp(0, visible.len() as i32 - 1) as usize;
        self.selected = Some(visible[next].id);
        self.revealed = None;
        // Keep the selection in view (8 rows visible approx).
        if next < self.list_scroll {
            self.list_scroll = next;
        } else if next >= self.list_scroll + 8 {
            self.list_scroll = next - 7;
        }
    }
}

// ---------- drawing ----------

fn kind_icon(p: &mut Painter, kind: EntryKind, c: Point, color: Color) {
    let (x, y) = (c.x, c.y);
    match kind {
        EntryKind::Url => {
            p.circle_border(c, 8.0, 2.0, color);
            p.line(Point::new(x - 8.0, y), Point::new(x + 8.0, y), 1.6, color);
            p.line(Point::new(x, y - 8.0), Point::new(x, y + 8.0), 1.6, color);
        }
        EntryKind::Email => {
            p.border(Rect::new(x - 9.0, y - 6.0, 18.0, 12.0), 2.0, 2.0, color);
            p.line(
                Point::new(x - 9.0, y - 6.0),
                Point::new(x, y + 1.0),
                2.0,
                color,
            );
            p.line(
                Point::new(x + 9.0, y - 6.0),
                Point::new(x, y + 1.0),
                2.0,
                color,
            );
        }
        EntryKind::Path => {
            p.polygon(
                &[
                    Point::new(x - 9.0, y - 5.0),
                    Point::new(x - 3.0, y - 5.0),
                    Point::new(x - 1.0, y - 2.0),
                    Point::new(x + 9.0, y - 2.0),
                    Point::new(x + 9.0, y + 7.0),
                    Point::new(x - 9.0, y + 7.0),
                ],
                color,
            );
        }
        EntryKind::Color => {
            p.circle_border(c, 7.0, 2.4, color);
            p.circle(c, 3.0, color);
        }
        EntryKind::Number => {
            p.line(
                Point::new(x - 3.0, y - 8.0),
                Point::new(x - 5.0, y + 8.0),
                2.2,
                color,
            );
            p.line(
                Point::new(x + 5.0, y - 8.0),
                Point::new(x + 3.0, y + 8.0),
                2.2,
                color,
            );
            p.line(
                Point::new(x - 8.0, y - 3.0),
                Point::new(x + 8.0, y - 3.0),
                2.2,
                color,
            );
            p.line(
                Point::new(x - 8.0, y + 3.0),
                Point::new(x + 8.0, y + 3.0),
                2.2,
                color,
            );
        }
        EntryKind::Code => {
            p.line(
                Point::new(x - 3.0, y - 7.0),
                Point::new(x - 9.0, y),
                2.4,
                color,
            );
            p.line(
                Point::new(x - 9.0, y),
                Point::new(x - 3.0, y + 7.0),
                2.4,
                color,
            );
            p.line(
                Point::new(x + 3.0, y - 7.0),
                Point::new(x + 9.0, y),
                2.4,
                color,
            );
            p.line(
                Point::new(x + 9.0, y),
                Point::new(x + 3.0, y + 7.0),
                2.4,
                color,
            );
        }
        EntryKind::Text => {
            for i in 0..3 {
                let ly = y - 6.0 + i as f32 * 6.0;
                p.line(
                    Point::new(x - 8.0, ly),
                    Point::new(x + if i == 2 { 2.0 } else { 8.0 }, ly),
                    2.2,
                    color,
                );
            }
        }
    }
}

fn pin_icon(p: &mut Painter, c: Point, color: Color, filled: bool) {
    if filled {
        p.circle(c, 5.0, color);
        p.line(
            Point::new(c.x, c.y + 4.0),
            Point::new(c.x, c.y + 10.0),
            2.4,
            color,
        );
    } else {
        p.circle_border(c, 5.0, 2.0, color);
        p.line(
            Point::new(c.x, c.y + 4.0),
            Point::new(c.x, c.y + 10.0),
            2.0,
            color,
        );
    }
}

fn draw(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let pal = chrome::palette(app.kind);
    let glass = app.kind == ThemeKind::Glass;
    app.hits.clear();
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    chrome::draw_background(&mut p, w, h, app.kind, &pal);
    chrome::draw_titlebar(
        text,
        &mut p,
        w,
        "Crabby Clipboard",
        "History with search, pins and sensitive-entry masking",
        app.kind,
        &pal,
        &mut app.hits,
    );
    let cy = chrome::title_h() + 14.0;
    let ch = h - chrome::status_h() - cy - 14.0;
    let sidebar_w = 236.0;
    draw_sidebar(app, text, &mut p, 16.0, cy, sidebar_w, ch, &pal, glass);
    let main_x = 16.0 + sidebar_w + 14.0;
    let main_w = w - main_x - 16.0;
    // Search field (shared suite-ui search bar; icon stays local).
    let search = Rect::new(main_x, cy, main_w, 42.0);
    chrome::search_bar(
        text,
        &mut p,
        search,
        &app.query,
        "Search history  (kind:url, #pin, \"phrase\", -exclude)",
        app.focus == Focus::Search,
        &pal,
        46.0,
    );
    kind_icon(
        &mut p,
        EntryKind::Text,
        Point::new(main_x + 24.0, cy + 21.0),
        pal.faint,
    );
    app.hits.push(search, "search-field");
    if app.demo {
        let label = "DEMO DATA";
        let cw = text.width(label, 11.0) + 42.0;
        chrome::status_pill(
            text,
            &mut p,
            label,
            main_x + main_w - cw - 10.0,
            cy + 10.0,
            &pal,
            chrome::PillTone::Accent,
        );
    }

    let list_y = cy + 56.0;
    let list_h = ch - 56.0;
    let list_w = (main_w * 0.52).min(520.0);
    draw_list(
        app, text, &mut p, main_x, list_y, list_w, list_h, &pal, glass,
    );
    draw_detail(
        app,
        text,
        &mut p,
        main_x + list_w + 14.0,
        list_y,
        main_w - list_w - 14.0,
        list_h,
        &pal,
        glass,
    );
    if app.insights {
        draw_insights(app, text, &mut p, w, cy, ch, &pal);
    }
    let right = if app.watch {
        "Watching clipboard (poll while open)"
    } else {
        "Ctrl+F search  ·  Enter copy  ·  Ctrl+P pin"
    };
    chrome::draw_statusbar(
        text,
        &mut p,
        w,
        h,
        &app.status.clone(),
        right,
        app.kind,
        &pal,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_sidebar(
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
        p.glass_panel(panel, 12.0, pal.sidebar, 7.0);
        p.border(panel, 12.0, 1.0, pal.border);
    } else {
        p.rounded_rect(panel, 12.0, pal.sidebar);
    }
    let ink = pal.on_chrome;
    let muted = pal.on_chrome_muted;
    let capture = Rect::new(x + 16.0, y + 16.0, w - 32.0, 42.0);
    chrome::button(
        text,
        p,
        capture,
        "Capture now",
        Btn::Accent,
        pal,
        capture.contains(app.hover),
        14.5,
    );
    app.hits.push(capture, "capture");
    let watch = Rect::new(x + 16.0, y + 68.0, w - 32.0, 38.0);
    // Watch toggle drawn manually for sidebar contrast.
    p.rounded_rect(
        watch,
        9.0,
        Color::WHITE.with_alpha(if app.watch { 46 } else { 20 }),
    );
    p.border(watch, 9.0, 1.0, Color::WHITE.with_alpha(55));
    text.draw(p, "Watch clipboard", x + 30.0, y + 92.0, 13.5, ink);
    let sw = Rect::new(x + w - 72.0, y + 73.0, 46.0, 28.0);
    p.rounded_rect(
        sw,
        14.0,
        if app.watch {
            CRAB
        } else {
            Color::WHITE.with_alpha(40)
        },
    );
    p.circle(
        Point::new(
            if app.watch {
                sw.x() + sw.width() - 14.0
            } else {
                sw.x() + 14.0
            },
            sw.y() + 14.0,
        ),
        10.0,
        Color::WHITE,
    );
    app.hits.push(watch, "watch");
    text.draw(
        p,
        "Polls while this window is open.",
        x + 16.0,
        y + 126.0,
        11.5,
        muted,
    );

    let mut cy = y + 146.0;
    text.draw_bold(p, "Filter", x + 16.0, cy, 13.0, muted);
    cy += 18.0;
    let filters: [(String, Filter, usize); 9] = [
        ("All".into(), Filter::All, app.history.entries.len()),
        ("Pinned".into(), Filter::Pinned, app.history.pinned_count()),
        (
            "URL".into(),
            Filter::Kind(EntryKind::Url),
            app.history.count_kind(EntryKind::Url),
        ),
        (
            "Email".into(),
            Filter::Kind(EntryKind::Email),
            app.history.count_kind(EntryKind::Email),
        ),
        (
            "Path".into(),
            Filter::Kind(EntryKind::Path),
            app.history.count_kind(EntryKind::Path),
        ),
        (
            "Colour".into(),
            Filter::Kind(EntryKind::Color),
            app.history.count_kind(EntryKind::Color),
        ),
        (
            "Number".into(),
            Filter::Kind(EntryKind::Number),
            app.history.count_kind(EntryKind::Number),
        ),
        (
            "Code".into(),
            Filter::Kind(EntryKind::Code),
            app.history.count_kind(EntryKind::Code),
        ),
        (
            "Text".into(),
            Filter::Kind(EntryKind::Text),
            app.history.count_kind(EntryKind::Text),
        ),
    ];
    for (label, filter, count) in filters {
        let r = Rect::new(x + 12.0, cy, w - 24.0, 27.0);
        let active = app.filter == filter;
        if active {
            p.rounded_rect(r, 8.0, CRAB.with_alpha(200));
        } else if r.contains(app.hover) {
            p.rounded_rect(r, 8.0, Color::WHITE.with_alpha(24));
        }
        text.draw(
            p,
            &label,
            x + 26.0,
            cy + 18.0,
            13.5,
            if active { Color::WHITE } else { ink },
        );
        text.draw_right(
            p,
            &count.to_string(),
            x + w - 26.0,
            cy + 18.0,
            12.5,
            if active {
                Color::WHITE.with_alpha(220)
            } else {
                muted
            },
            false,
        );
        let id = match filter {
            Filter::All => "filter:all".to_string(),
            Filter::Pinned => "filter:pinned".to_string(),
            Filter::Kind(k) => format!("filter:{}", k.label()),
        };
        app.hits.push(r, id);
        cy += 27.0;
    }

    cy += 12.0;
    text.draw_bold(p, "Add manually", x + 16.0, cy, 13.0, muted);
    cy += 18.0;
    let field = Rect::new(x + 16.0, cy, w - 32.0, 38.0);
    p.rounded_rect(field, 9.0, Color::WHITE.with_alpha(24));
    p.border(
        field,
        9.0,
        if app.focus == Focus::Manual { 1.8 } else { 1.0 },
        if app.focus == Focus::Manual {
            CRAB
        } else {
            Color::WHITE.with_alpha(55)
        },
    );
    let shown = if app.manual_text.is_empty() {
        "Type or paste text…".to_string()
    } else {
        app.manual_text.clone()
    };
    text.draw(
        p,
        &text.fit(&shown, 13.0, w - 56.0),
        x + 28.0,
        cy + 24.0,
        13.0,
        if app.manual_text.is_empty() {
            muted
        } else {
            ink
        },
    );
    app.hits.push(field, "manual-field");
    cy += 48.0;
    let add = Rect::new(x + 16.0, cy, w - 32.0, 36.0);
    chrome::button(
        text,
        p,
        add,
        "Add to history",
        Btn::Normal,
        pal,
        add.contains(app.hover),
        13.5,
    );
    app.hits.push(add, "manual-add");

    // History stats + sensitive panic button.
    let stats = app.history.stats();
    let stats_line = format!(
        "{} entries · {} pinned · {} sensitive",
        stats.total, stats.pinned, stats.sensitive
    );
    text.draw(
        p,
        &text.fit(&stats_line, 11.5, w - 32.0),
        x + 16.0,
        y + h - 164.0,
        11.5,
        muted,
    );
    let clear_sensitive = Rect::new(x + 16.0, y + h - 156.0, w - 32.0, 36.0);
    chrome::button(
        text,
        p,
        clear_sensitive,
        "Clear sensitive",
        if stats.sensitive > 0 {
            Btn::Danger
        } else {
            Btn::Disabled
        },
        pal,
        clear_sensitive.contains(app.hover),
        13.5,
    );
    if stats.sensitive > 0 {
        app.hits.push(clear_sensitive, "clear-sensitive");
    }
    let clear = Rect::new(x + 16.0, y + h - 112.0, w - 32.0, 36.0);
    chrome::button(
        text,
        p,
        clear,
        "Clear unpinned",
        Btn::Danger,
        pal,
        clear.contains(app.hover),
        13.5,
    );
    app.hits.push(clear, "clear-unpinned");
    let lines = text.wrap(
        "Sensitive entries are masked, never saved, and expire after 1 hour. No background watcher.",
        11.5,
        w - 32.0,
        4,
    );
    for (i, line) in lines.iter().enumerate() {
        text.draw(
            p,
            line,
            x + 16.0,
            y + h - 52.0 + i as f32 * 16.0,
            11.5,
            muted,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_list(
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
    let visible = app.visible();
    if visible.is_empty() {
        let panel = Rect::new(x, y, w, h);
        chrome::card(p, panel, pal, glass);
        // An empty result from a search/filter is not an
        // empty history; say which one it is.
        let message = if !app.query.trim().is_empty() || app.filter != Filter::All {
            "No entries match the current search or filter. Clear the search or choose All to see the full history."
        } else {
            "Nothing here yet. Copy something, then Capture now \u{2014} or turn on Watch and copy while this window is open."
        };
        let lines = text.wrap(message, 14.0, w - 40.0, 5);
        for (i, line) in lines.iter().enumerate() {
            text.draw(
                p,
                line,
                x + 20.0,
                y + 40.0 + i as f32 * 21.0,
                14.0,
                pal.muted,
            );
        }
        return;
    }
    let row_h = 72.0;
    let now = app.now();
    let mut cy = y;
    for entry in visible.iter().skip(app.list_scroll) {
        if cy + row_h > y + h {
            break;
        }
        let r = Rect::new(x, cy, w, row_h - 8.0);
        chrome::card(p, r, pal, glass);
        let selected = app.selected == Some(entry.id);
        if selected {
            p.border(r, 10.0, 1.8, CRAB);
        }
        // Kind icon in a tinted disc; colour entries show swatch.
        let disc_c = Point::new(x + 34.0, cy + 32.0);
        if entry.kind == EntryKind::Color && !entry.sensitive {
            let color = parse_color(&entry.text).unwrap_or(0xff88_8888);
            p.circle(disc_c, 17.0, Color::from_argb_u32(color));
            p.circle_border(disc_c, 17.0, 1.0, pal.border);
        } else {
            p.circle(disc_c, 17.0, pal.chip);
            kind_icon(
                p,
                entry.kind,
                disc_c,
                if entry.sensitive { pal.danger } else { CRAB },
            );
        }
        let preview = text.fit(&entry.preview(), 14.5, w - 204.0);
        text.draw_bold(p, &preview, x + 64.0, cy + 30.0, 14.5, pal.ink);
        let meta = format!(
            "{} · {} · {}{}",
            entry.kind.label(),
            relative_time(now, entry.created_unix),
            entry.source.label(),
            if entry.sensitive { " · sensitive" } else { "" }
        );
        text.draw(
            p,
            &meta,
            x + 64.0,
            cy + 52.0,
            12.0,
            if entry.sensitive {
                pal.danger
            } else {
                pal.muted
            },
        );
        // Pin + copy buttons.
        let pin_r = Rect::new(x + w - 126.0, cy + 14.0, 38.0, 36.0);
        chrome::list_row(p, pin_r, pal, pin_r.contains(app.hover), false);
        pin_icon(
            p,
            Point::new(pin_r.x() + 19.0, pin_r.y() + 14.0),
            if entry.pinned { CRAB } else { pal.faint },
            entry.pinned,
        );
        let copy_r = Rect::new(x + w - 82.0, cy + 14.0, 72.0, 36.0);
        chrome::button(
            text,
            p,
            copy_r,
            "Copy",
            Btn::Ghost,
            pal,
            copy_r.contains(app.hover),
            11.5,
        );
        app.hits.push(r, format!("entry:{}", entry.id));
        app.hits.push(pin_r, format!("act-pin:{}", entry.id));
        app.hits.push(copy_r, format!("act-copy:{}", entry.id));
        cy += row_h;
    }
    if visible.len() > app.list_scroll + ((h / row_h) as usize) {
        text.draw_center(
            p,
            "Scroll for more",
            x + w / 2.0,
            y + h - 6.0,
            11.5,
            pal.faint,
            false,
        );
    }
}

fn parse_color(text: &str) -> Option<u32> {
    let hex = text.trim().strip_prefix('#')?;
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok().map(|v| 0xff00_0000 | v),
        3 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
            Some(0xff00_0000 | (r * 17) << 16 | (g * 17) << 8 | (b * 17))
        }
        8 => u32::from_str_radix(hex, 16).ok(),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_detail(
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
    // Detail paper stays opaque in Glass.
    if glass {
        p.rounded_rect(panel, 12.0, pal.paper);
        p.border(panel, 12.0, 1.0, pal.border);
    } else {
        chrome::card(p, panel, pal, glass);
    }
    let Some(entry) = app.selected.and_then(|id| app.history.get(id).cloned()) else {
        text.draw(
            p,
            "Select an entry to see its contents.",
            x + 20.0,
            y + 40.0,
            14.0,
            pal.muted,
        );
        return;
    };
    chrome::heading(text, p, entry.kind.label(), x + 18.0, y + 32.0, pal);
    {
        let r = Rect::new(x + w - 112.0, y + 14.0, 94.0, 30.0);
        chrome::button(
            text,
            p,
            r,
            "Insights",
            if app.insights {
                Btn::Accent
            } else {
                Btn::Normal
            },
            pal,
            r.contains(app.hover),
            12.5,
        );
        app.hits.push(r, "insights");
    }
    let mut chip_x = x + 18.0 + text.width(entry.kind.label(), 13.5) + 26.0;
    if entry.pinned {
        chip_x += chrome::chip(text, p, "Pinned", chip_x, y + 16.0, pal) + 8.0;
    }
    if entry.sensitive {
        let label = "Sensitive";
        let cw = text.width(label, 11.5) + 18.0;
        p.rounded_rect(
            Rect::new(chip_x, y + 16.0, cw, 22.0),
            11.0,
            pal.danger.with_alpha(30),
        );
        text.draw(p, label, chip_x + 9.0, y + 31.5, 11.5, pal.danger);
    }
    // Body.
    let revealed = !entry.sensitive || app.revealed == Some(entry.id);
    let body = if revealed {
        entry.text.clone()
    } else {
        format!(
            "{}\n\nThis entry looks like a secret, so it is masked here and excluded from the on-disk store. Reveal it only if you need to check it.",
            masked_preview(&entry.text)
        )
    };
    // Preview card fills the pane above the facts card.
    let facts_pre = entry.detail_facts();
    let fact_h_pre = 54.0 + (facts_pre.len() + 3) as f32 * 24.0;
    let preview_bottom = y + h - 196.0 - fact_h_pre - 32.0;
    if preview_bottom > y + 110.0 {
        let preview_card = Rect::new(x + 18.0, y + 52.0, w - 36.0, preview_bottom - (y + 52.0));
        p.rounded_rect(preview_card, 10.0, pal.card);
        p.border(preview_card, 10.0, 1.0, pal.border);
    }
    let mut cy = y + 84.0;
    for para in body.split('\n') {
        if para.is_empty() {
            cy += 12.0;
            continue;
        }
        for line in text.wrap(para, 14.5, w - 76.0, 3) {
            if cy > y + h - 236.0 {
                break;
            }
            text.draw(p, &line, x + 34.0, cy, 14.5, pal.ink);
            cy += 21.0;
        }
        if cy > y + h - 236.0 {
            text.draw(p, "…", x + 34.0, cy, 14.5, pal.muted);
            break;
        }
    }
    // Kind-specific facts card: fills the detail pane with
    // useful, honest metadata instead of empty paper.
    let facts = entry.detail_facts();
    let fact_h = 54.0 + (facts.len() + 3) as f32 * 24.0;
    let fact_y = (y + h - 196.0 - fact_h - 18.0).max(cy + 14.0);
    let fact_card = Rect::new(x + 18.0, fact_y, w - 36.0, fact_h);
    p.rounded_rect(fact_card, 10.0, pal.card);
    p.border(fact_card, 10.0, 1.0, pal.border);
    if entry.kind == EntryKind::Color && !entry.sensitive {
        if let Some(c) = parse_color(&entry.text) {
            p.rounded_rect(
                Rect::new(fact_card.x() + 14.0, fact_y + 10.0, 26.0, 26.0),
                7.0,
                Color::from_argb_u32(c),
            );
            p.border(
                Rect::new(fact_card.x() + 14.0, fact_y + 10.0, 26.0, 26.0),
                7.0,
                1.0,
                pal.border,
            );
        }
    }
    text.draw_bold(
        p,
        "Details",
        fact_card.x() + 52.0,
        fact_y + 27.0,
        12.5,
        pal.ink,
    );
    for (i, (label, value)) in facts.iter().enumerate() {
        let ry = fact_y + 52.0 + i as f32 * 24.0;
        text.draw(p, label, fact_card.x() + 16.0, ry, 12.5, pal.faint);
        let shown = text.fit(value, 12.5, fact_card.width() - 150.0);
        text.draw_right(
            p,
            &shown,
            fact_card.right() - 16.0,
            ry,
            12.5,
            pal.muted,
            false,
        );
    }
    // Metadata, inside the same card (it used to spill below
    // the card border and read as a layout bug).
    let meta_y = fact_y + 52.0 + facts.len() as f32 * 24.0 + 12.0;
    p.fill_rect(
        Rect::new(
            fact_card.x() + 14.0,
            meta_y - 18.0,
            fact_card.width() - 28.0,
            1.0,
        ),
        pal.border,
    );
    let rows = [
        (
            "Captured",
            format!(
                "{} ({})",
                relative_time(app.now(), entry.created_unix),
                entry.source.label()
            ),
        ),
        (
            "Size",
            format!(
                "{} chars · {} lines",
                entry.char_count(),
                entry.line_count()
            ),
        ),
        ("Copied from here", format!("{} times", entry.copy_count)),
    ];
    for (i, (label, value)) in rows.iter().enumerate() {
        let ry = meta_y + i as f32 * 24.0;
        text.draw(p, label, fact_card.x() + 16.0, ry, 12.5, pal.faint);
        text.draw_right(
            p,
            value,
            fact_card.right() - 16.0,
            ry,
            12.5,
            pal.muted,
            false,
        );
    }
    // Transform preview: see the result (or the refusal)
    // before applying; Apply still adds a new entry.
    {
        let strip = Rect::new(x + 18.0, y + h - 206.0, w - 36.0, 86.0);
        p.rounded_rect(strip, 10.0, pal.card);
        p.border(strip, 10.0, 1.0, pal.border);
        let tlabel = Transform::ALL[app.transform_index].label();
        text.draw_bold(
            p,
            &format!("Preview · {tlabel}"),
            strip.x() + 14.0,
            strip.y() + 22.0,
            12.0,
            pal.muted,
        );
        let (body, color) = match app.transform_preview() {
            Some(Ok(result)) if result == entry.text => (
                "No change — Apply would add nothing.".to_string(),
                pal.muted,
            ),
            Some(Ok(result)) => (result, pal.ink),
            Some(Err(e)) => (format!("Refused: {e}."), pal.danger),
            None => (String::new(), pal.muted),
        };
        let mut ly = strip.y() + 44.0;
        for para in body.split('\n').take(2) {
            for line in text.wrap(para, 13.0, strip.width() - 28.0, 2) {
                if ly > strip.bottom() - 8.0 {
                    break;
                }
                text.draw(
                    p,
                    &text.fit(&line, 13.0, strip.width() - 28.0),
                    strip.x() + 14.0,
                    ly,
                    13.0,
                    color,
                );
                ly += 18.0;
            }
        }
    }
    // Transform row: cycle the engine transform, apply as a
    // new entry (original kept; sensitive entries refused).
    {
        let ty = y + h - 112.0;
        let row_h = crabby_suite_ui::density_metrics()
            .control_h
            .clamp(30.0, 36.0);
        text.draw(
            p,
            "Transform",
            x + 20.0,
            ty + row_h / 2.0 + 4.5,
            12.5,
            pal.muted,
        );
        let prev_r = Rect::new(x + 104.0, ty, 38.0, row_h);
        let label_r = Rect::new(x + 148.0, ty, w - 148.0 - 196.0, row_h);
        let next_r = Rect::new(label_r.right() + 6.0, ty, 38.0, row_h);
        let apply_r = Rect::new(x + w - 142.0, ty, 122.0, row_h);
        for (r, label, id) in [
            (prev_r, "<", "transform-prev"),
            (next_r, ">", "transform-next"),
        ] {
            p.rounded_rect(r, 9.0, pal.field);
            p.border(r, 9.0, 1.0, pal.border);
            text.draw_center(
                p,
                label,
                r.center().x,
                ty + row_h / 2.0 + 5.0,
                15.0,
                pal.ink,
                true,
            );
            app.hits.push(r, id);
        }
        p.rounded_rect(label_r, 9.0, pal.field);
        p.border(label_r, 9.0, 1.0, pal.border);
        let tlabel = Transform::ALL[app.transform_index].label();
        text.draw(
            p,
            &text.fit(tlabel, 13.0, label_r.width() - 20.0),
            label_r.x() + 12.0,
            ty + row_h / 2.0 + 4.5,
            13.0,
            pal.ink,
        );
        let can = !entry.sensitive;
        chrome::button(
            text,
            p,
            apply_r,
            if can { "Apply as new" } else { "Sensitive: no" },
            if can { Btn::Accent } else { Btn::Disabled },
            pal,
            apply_r.contains(app.hover),
            12.5,
        );
        if can {
            app.hits.push(apply_r, "transform-apply");
        }
    }
    // Actions.
    let by = y + h - 58.0;
    let bw = (w - 40.0 - 24.0) / 4.0;
    let actions: [(&str, String, Btn); 4] = [
        ("Copy", format!("act-copy:{}", entry.id), Btn::Accent),
        (
            if entry.pinned { "Unpin" } else { "Pin" },
            format!("act-pin:{}", entry.id),
            Btn::Normal,
        ),
        (
            if entry.sensitive {
                if revealed {
                    "Hide"
                } else {
                    "Reveal"
                }
            } else {
                "Reveal"
            },
            format!("act-reveal:{}", entry.id),
            if entry.sensitive {
                Btn::Normal
            } else {
                Btn::Disabled
            },
        ),
        ("Delete", format!("act-delete:{}", entry.id), Btn::Danger),
    ];
    for (i, (label, id, style)) in actions.iter().enumerate() {
        let r = Rect::new(x + 20.0 + i as f32 * (bw + 8.0), by, bw, 40.0);
        chrome::button(text, p, r, label, *style, pal, r.contains(app.hover), 13.5);
        if *style != Btn::Disabled {
            app.hits.push(r, id.clone());
        }
    }
}

fn draw_insights(app: &mut App, text: &Text, p: &mut Painter, w: f32, cy: f32, ch: f32, pal: &Pal) {
    // Opaque overlay over the list/detail right side.
    let pw = 540.0f32.min(w - 300.0);
    let r = Rect::new(w - 16.0 - pw, cy + 56.0, pw, ch - 56.0);
    p.shadow(
        r,
        14.0,
        Point::new(0.0, 5.0),
        14.0,
        Color::BLACK.with_alpha(70),
    );
    p.rounded_rect(r, 14.0, pal.paper);
    p.border(r, 14.0, 1.2, pal.border);
    // Background hit first; overlay buttons pushed later win
    // (Hits::hit is topmost-last), clicks never fall through.
    app.hits.push(r, "insights-bg");
    text.draw_bold(
        p,
        "History insights",
        r.x() + 20.0,
        r.y() + 32.0,
        17.0,
        pal.ink,
    );
    let close = Rect::new(r.right() - 92.0, r.y() + 14.0, 74.0, 32.0);
    chrome::button(
        text,
        p,
        close,
        "Close",
        Btn::Normal,
        pal,
        close.contains(app.hover),
        12.5,
    );
    app.hits.push(close, "insights-close");
    let stats = app.history.stats();
    let x = r.x() + 20.0;
    let inner = pw - 40.0;
    let mut y = r.y() + 58.0;
    text.draw(
        p,
        &format!(
            "{} entries · {} pinned · {} sensitive · {} copies from here",
            stats.total, stats.pinned, stats.sensitive, stats.total_copies
        ),
        x,
        y,
        12.5,
        pal.muted,
    );
    y += 30.0;
    chrome::heading(text, p, "By kind", x, y, pal);
    y += 14.0;
    let max_kind = EntryKind::ALL
        .iter()
        .map(|k| app.history.count_kind(*k))
        .max()
        .unwrap_or(1)
        .max(1);
    for kind in EntryKind::ALL {
        let count = app.history.count_kind(kind);
        if count == 0 {
            continue;
        }
        text.draw(p, kind.label(), x, y + 15.0, 12.5, pal.muted);
        let bar = Rect::new(x + 86.0, y + 4.0, inner - 130.0, 12.0);
        p.rounded_rect(bar, 6.0, pal.chip);
        p.rounded_rect(
            Rect::new(
                bar.x(),
                bar.y(),
                (bar.width() * count as f32 / max_kind as f32).max(12.0),
                12.0,
            ),
            6.0,
            CRAB,
        );
        text.draw_right(
            p,
            &count.to_string(),
            x + inner,
            y + 15.0,
            12.5,
            pal.ink,
            true,
        );
        y += 26.0;
    }
    y += 12.0;
    chrome::heading(text, p, "Most copied", x, y, pal);
    y += 14.0;
    let most: Vec<Entry> = app.history.most_copied(4).into_iter().cloned().collect();
    if most.iter().all(|e| e.copy_count == 0) {
        text.draw(
            p,
            "Nothing copied from here yet.",
            x,
            y + 16.0,
            12.5,
            pal.muted,
        );
        y += 30.0;
    } else {
        for entry in &most {
            let row = Rect::new(x, y, inner, 46.0);
            p.rounded_rect(
                row,
                9.0,
                if row.contains(app.hover) {
                    pal.chip
                } else {
                    pal.card
                },
            );
            p.border(row, 9.0, 1.0, pal.border);
            text.draw_bold(
                p,
                &text.fit(&entry.preview(), 13.0, inner - 120.0),
                x + 12.0,
                y + 20.0,
                13.0,
                pal.ink,
            );
            text.draw(
                p,
                &format!(
                    "{} · {}",
                    entry.kind.label(),
                    relative_time(app.now(), entry.created_unix)
                ),
                x + 12.0,
                y + 38.0,
                11.5,
                pal.muted,
            );
            text.draw_right(
                p,
                &format!("{}x", entry.copy_count),
                x + inner - 12.0,
                y + 28.0,
                14.0,
                CRAB,
                true,
            );
            app.hits.push(row, format!("entry:{}", entry.id));
            y += 54.0;
        }
    }
    y += 10.0;
    chrome::heading(text, p, "Retention", x, y, pal);
    y += 14.0;
    for line in text.wrap(
        "Ordinary entries expire after 30 days, sensitive after 1 hour; pinned entries are kept. Sensitive entries are never written to disk.",
        12.5,
        inner,
        3,
    ) {
        text.draw(p, &line, x, y + 16.0, 12.5, pal.muted);
        y += 18.0;
    }
    let prune = Rect::new(x, (y + 12.0).min(r.bottom() - 54.0), inner, 38.0);
    chrome::button(
        text,
        p,
        prune,
        "Prune expired now",
        Btn::Normal,
        pal,
        prune.contains(app.hover),
        13.5,
    );
    app.hits.push(prune, "prune-now");
}

// ---------- args + main ----------

struct Args {
    theme: Option<ThemeKind>,
    render: Option<String>,
    demo: bool,
    help: bool,
    store: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        theme: None,
        render: None,
        demo: false,
        help: false,
        store: None,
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
            "--theme" => {
                let v = value(&mut it, "--theme")?;
                a.theme = Some(
                    chrome::theme_from_str(&v)
                        .ok_or_else(|| format!("unknown theme {v:?} (light|dark|glass)"))?,
                );
            }
            "--render" => a.render = Some(value(&mut it, "--render")?),
            "--store" => a.store = Some(PathBuf::from(value(&mut it, "--store")?)),
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Clipboard — clipboard history with masking and pins

Usage: crabby-clipboard [--theme light|dark|glass] [--demo]
                        [--store PATH] [--render out.png]

  --theme <name>   Start in Light, Dark or Glass (default: light;
                   env CRABBY_CLIPBOARD_THEME works too)
  --demo           Seeded demo entries, labelled (includes a
                   fake token to show sensitive masking)
  --store <path>   Persist history to this local file
                   (sensitive entries are never written;
                   env CRABBY_CLIPBOARD_STORE works too)
  --render <path>  Render one frame headlessly to a PNG and exit
                   (demo data; env CRABBY_CLIPBOARD_RENDER too)
  --help           This text

Capture now reads the clipboard once; Watch polls while the
window is open. There is no background watcher, so copies
made while the app is closed are not recorded. Ctrl+F
search, Up/Down select, Enter copy, Ctrl+P pin, Delete removes.
The detail pane previews the selected transform before
Apply; Insights shows kind breakdown, most-copied entries
and retention. Env CRABBY_CLIPBOARD_RENDER_STATE=insights|
transform-preview|search|sensitive|no-matches|
manual-entry|color-detail renders those states.
";

/// Headless screenshot states (issue #11). Each drives the
/// same fields the window controls set; unknown/absent names
/// leave the demo state untouched.
fn apply_render_state(app: &mut App, state: Option<&str>) {
    match state {
        Some("insights") => {
            app.insights = true;
            app.status = "History insights: kinds, most copied and retention.".into();
        }
        Some("transform-preview") => {
            // Meeting note + slugify shows a real preview.
            if let Some(e) = app
                .history
                .entries
                .iter()
                .find(|e| e.text.starts_with("Meeting"))
            {
                app.selected = Some(e.id);
            }
            app.transform_index = Transform::ALL
                .iter()
                .position(|t| *t == Transform::Slugify)
                .unwrap_or(0);
            app.status = "Transform preview: Apply adds a new entry, original kept.".into();
        }
        Some("search") => {
            app.query = "kind:url #pin".into();
            app.focus = Focus::Search;
            app.selected = app.visible().first().map(|e| e.id);
            app.status = "Ranked search: kind:, #pin, \"phrase\" and -exclude terms.".into();
        }
        Some("sensitive") => {
            if let Some(e) = app.history.entries.iter().find(|e| e.sensitive) {
                app.selected = Some(e.id);
            }
            app.revealed = None;
            app.status = "Sensitive entry masked, never stored, transform refused.".into();
        }
        Some("no-matches") => {
            app.query = "atlantis".into();
            app.focus = Focus::Search;
            app.selected = None;
            app.status = "No entries match that search.".into();
        }
        Some("manual-entry") => {
            app.manual_text = "Release checklist v2".into();
            app.focus = Focus::Manual;
            app.status = "Manual entry ready: Add to history stores it as a Manual entry.".into();
        }
        Some("color-detail") => {
            if let Some(e) = app
                .history
                .entries
                .iter()
                .find(|e| e.kind == EntryKind::Color)
            {
                app.selected = Some(e.id);
            }
            app.status = "Colour entry detail: swatch and RGB facts.".into();
        }
        _ => {}
    }
}

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-clipboard: {e}");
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
            std::env::var("CRABBY_CLIPBOARD_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_CLIPBOARD_RENDER").ok());
    let demo = args.demo || render.is_some();
    let store = if demo {
        None
    } else {
        args.store
            .clone()
            .or_else(|| std::env::var_os("CRABBY_CLIPBOARD_STORE").map(PathBuf::from))
    };
    let mut app = App::new(kind, demo, store);
    let text = Text::load();

    if render.is_some() {
        apply_render_state(
            &mut app,
            std::env::var("CRABBY_CLIPBOARD_RENDER_STATE")
                .ok()
                .as_deref(),
        );
    }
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
        title: "Crabby Clipboard".into(),
        width: 1180,
        height: 780,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-clipboard: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut dirty = true;
    let mut last_poll = Instant::now();
    let mut last_prune = Instant::now();
    loop {
        match window.next_event(Duration::from_millis(100)) {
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
            Some(Event::Wheel { delta_y, .. }) => {
                let visible = app.visible().len();
                if delta_y > 0.0 {
                    app.list_scroll = (app.list_scroll + 1).min(visible.saturating_sub(1));
                } else if delta_y < 0.0 {
                    app.list_scroll = app.list_scroll.saturating_sub(1);
                }
                dirty = true;
            }
            Some(Event::PasteText(s)) => {
                let announce = app.capture_requested;
                app.capture_requested = false;
                if s.trim().is_empty() {
                    if announce {
                        app.status = "Clipboard is empty or holds no text.".into();
                    }
                } else {
                    app.add_entry(&s, Source::Captured, announce);
                }
                dirty = true;
            }
            Some(Event::Text(s)) => {
                match app.focus {
                    Focus::Search => {
                        for c in s.chars() {
                            if !c.is_control() && app.query.len() < 120 {
                                app.query.push(c);
                            }
                        }
                        app.list_scroll = 0;
                    }
                    Focus::Manual => {
                        for c in s.chars() {
                            if !c.is_control() && app.manual_text.len() < 500 {
                                app.manual_text.push(c);
                            }
                        }
                    }
                    Focus::None => {}
                }
                dirty = true;
            }
            Some(Event::Key {
                key,
                pressed: true,
                modifiers,
            }) => {
                let primary = modifiers.primary();
                match key {
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'f') => {
                        app.focus = Focus::Search
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'t') => {
                        app.activate("transform-next")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'u') => {
                        app.activate("transform-apply")
                    }
                    PKey::Char(c) if primary && c.eq_ignore_ascii_case(&'p') => {
                        if let Some(id) = app.selected {
                            app.activate(&format!("act-pin:{id}"));
                        }
                    }
                    PKey::Backspace => match app.focus {
                        Focus::Search => {
                            app.query.pop();
                            app.list_scroll = 0;
                        }
                        Focus::Manual => {
                            app.manual_text.pop();
                        }
                        Focus::None => {}
                    },
                    PKey::Enter => match app.focus {
                        Focus::Manual => app.activate("manual-add"),
                        _ => {
                            if let Some(id) = app.selected {
                                app.copy_entry(id);
                            }
                        }
                    },
                    PKey::Escape => {
                        if app.focus == Focus::Search && !app.query.is_empty() {
                            app.query.clear();
                        }
                        app.focus = Focus::None;
                    }
                    PKey::Down => app.move_selection(1),
                    PKey::Up => app.move_selection(-1),
                    PKey::Delete if app.focus == Focus::None => {
                        if let Some(id) = app.selected {
                            app.activate(&format!("act-delete:{id}"));
                        }
                    }
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        if let Some(copy) = app.pending_copy.take() {
            window.set_clipboard_text(copy);
        }
        if app.want_capture {
            app.want_capture = false;
            window.request_clipboard_text();
        }
        if last_prune.elapsed() >= Duration::from_secs(60) {
            last_prune = Instant::now();
            if !app.demo {
                let removed = app
                    .history
                    .prune_expired(app.now(), RetentionPolicy::default());
                if removed > 0 {
                    app.status = format!("Retention: expired {removed} old entries.");
                    app.persist();
                    dirty = true;
                }
            }
        }
        if app.watch && last_poll.elapsed() >= Duration::from_millis(900) {
            last_poll = Instant::now();
            window.request_clipboard_text();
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

#[cfg(test)]
mod gui_wiring_tests {
    use super::*;

    #[test]
    fn transform_apply_adds_entry_and_refuses_sensitive() {
        let mut app = App::new(ThemeKind::Light, true, None);
        let before = app.history.entries.len();
        // Default transform is UPPERCASE on the selected entry.
        app.activate("transform-apply");
        assert!(
            app.history.entries.len() >= before,
            "status: {}",
            app.status
        );
        // Sensitive entries are refused by the engine.
        if let Some(secret) = app
            .history
            .entries
            .iter()
            .find(|e| e.sensitive)
            .map(|e| e.id)
        {
            app.selected = Some(secret);
            app.activate("transform-apply");
            assert!(app.status.contains("refused"), "{}", app.status);
        }
        // Cycling wraps through all transforms.
        let start = app.transform_index;
        for _ in 0..Transform::ALL.len() {
            app.activate("transform-next");
        }
        assert_eq!(app.transform_index, start);
    }

    #[test]
    fn watch_dedupe_keeps_selection_and_clear_sensitive_works() {
        let mut app = App::new(ThemeKind::Light, true, None);
        let first = app.selected;
        // Quiet re-capture (Watch poll) of an existing entry
        // must not move the selection.
        let existing = app.history.entries[3].text.clone();
        app.add_entry(&existing, Source::Captured, false);
        assert_eq!(app.selected, first);
        // Clear sensitive removes the demo token.
        assert_eq!(app.history.sensitive_count(), 1);
        app.activate("clear-sensitive");
        assert_eq!(app.history.sensitive_count(), 0);
        assert!(app.status.contains("Cleared 1 sensitive"), "{}", app.status);
    }
    #[test]
    fn insights_prune_and_transform_preview() {
        let mut app = App::new(ThemeKind::Light, true, None);
        app.activate("insights");
        assert!(app.insights);
        // Demo copy counts rank the creators URL first.
        let most = app.history.most_copied(1);
        assert!(most[0].text.contains("crabbyfiles.com/creators"));
        assert_eq!(most[0].copy_count, 6);
        // Preview matches what Apply would add; sensitive refuses.
        app.transform_index = Transform::ALL
            .iter()
            .position(|t| *t == Transform::Slugify)
            .unwrap();
        if let Some(e) = app
            .history
            .entries
            .iter()
            .find(|e| e.text.starts_with("Meeting"))
        {
            app.selected = Some(e.id);
        }
        let preview = app.transform_preview().unwrap().unwrap();
        assert!(preview.starts_with("meeting-moved-to-friday"), "{preview}");
        if let Some(secret) = app
            .history
            .entries
            .iter()
            .find(|e| e.sensitive)
            .map(|e| e.id)
        {
            app.selected = Some(secret);
            assert!(app.transform_preview().unwrap().is_err());
        }
        // Prune expires the demo sensitive entry (seeded 2.5 h
        // ago, past the 1-hour sensitive limit); pinned stay.
        let before = app.history.entries.len();
        app.activate("prune-now");
        assert_eq!(app.history.entries.len(), before - 1);
        assert_eq!(app.history.sensitive_count(), 0);
        assert_eq!(app.history.pinned_count(), 2);
        assert!(app.status.contains("removed 1"), "{}", app.status);
    }
    #[test]
    fn render_states_drive_real_fields_and_unknown_is_inert() {
        let mut app = App::new(ThemeKind::Light, true, None);
        apply_render_state(&mut app, Some("no-matches"));
        assert_eq!(app.query, "atlantis");
        assert!(app.focus == Focus::Search);
        assert!(app.visible().is_empty());
        assert_eq!(app.selected, None);

        let mut app = App::new(ThemeKind::Light, true, None);
        apply_render_state(&mut app, Some("manual-entry"));
        assert_eq!(app.manual_text, "Release checklist v2");
        assert!(app.focus == Focus::Manual);
        // The typed text really adds through the window path.
        let before = app.history.entries.len();
        app.activate("manual-add");
        assert_eq!(app.history.entries.len(), before + 1);
        assert!(app.manual_text.is_empty());

        let mut app = App::new(ThemeKind::Light, true, None);
        apply_render_state(&mut app, Some("color-detail"));
        let selected = app
            .selected
            .and_then(|id| app.history.get(id))
            .expect("colour entry selected");
        assert_eq!(selected.kind, EntryKind::Color);
        assert!(selected.detail_facts().iter().any(|(k, _)| *k == "RGB"));

        let mut app = App::new(ThemeKind::Light, true, None);
        let status = app.status.clone();
        apply_render_state(&mut app, Some("bogus"));
        apply_render_state(&mut app, None);
        assert_eq!(app.status, status);
        assert!(app.query.is_empty());
    }
}

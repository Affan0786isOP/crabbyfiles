//! Crabby Calendar — standalone app on the Crabby UI engine (own
//! platform/render/text/theme crates, no frameworks, no new
//! dependencies, no emojis: icons are drawn vector shapes).
//!
//! Month / week / day / agenda views over multiple coloured
//! calendars, recurrence, reminders, search, new-event and
//! event-detail dialogs (opaque overlays even in the Glass theme,
//! where only the chrome is translucent), and ICS import/export.
//! Without `--ics`/`--store` it opens clearly-labelled demo data.
//! With `--store PATH` calendars/events persist to that local file
//! (atomic save on every change; a missing file starts a fresh
//! store with one Personal calendar).
//!
//!   crabby-calendar [--theme light|dark|glass] [--view month|week|day|agenda]
//!                   [--date YYYY-MM-DD] [--ics file.ics] [--store store.crabby]
//!   crabby-calendar --render out.png    (headless screenshot)
//!   crabby-calendar --once              (agenda text, then exit)
//!   crabby-calendar --export-ics out.ics
//! Env equivalents: CRABBY_CAL_THEME, CRABBY_CAL_RENDER, CRABBY_CAL_VIEW.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use crabby_calendar::datetime::{now_utc, today_utc};
use crabby_calendar::demo::{demo_store, DEMO_BADGE};
use crabby_calendar::views::{agenda_view, day_view, month_view, week_view, DayColumn};
use crabby_calendar::*;
use crabby_suite_ui::chrome as suite;
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event as WindowEvent, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::{Theme, ThemeKind};

const BRAND: Color = Color::rgb(0xf0, 0x64, 0x23); // crab orange
const NAVY: Color = Color::rgb(0x12, 0x22, 0x38);
const NAVY_2: Color = Color::rgb(0x1e, 0x3a, 0x5f);
const PAPER: Color = Color::rgb(0xf7, 0xf3, 0xec);
const WEEK_START: Weekday = Weekday::Mon;
const DAY_START_HOUR: i64 = 6;
const DAY_END_HOUR: i64 = 22;

// ---------- text (same glyph-cache approach as the explorer/shell) ----------
struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
}
impl Text {
    fn load() -> Self {
        // Shared density/scale/text settings (Shell/Explorer
        // Settings) drive this app's text, buttons and rows.
        static DENSITY_ONCE: std::sync::Once = std::sync::Once::new();
        DENSITY_ONCE.call_once(|| {
            crabby_suite_ui::load_and_publish_density();
        });
        Self {
            font: crabby_text::load_ui_font(),
            cache: RefCell::new(HashMap::new()),
        }
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        let size = size * crabby_suite_ui::current_density().text();
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
    }
    fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let size = size * crabby_suite_ui::current_density().text();
        let Some(font) = &self.font else { return };
        let k = p.scale();
        let ds = size * k;
        let mut pen = x;
        for ch in s.chars() {
            let key = (ch, (ds * 16.0).round() as u32);
            let mut cache = self.cache.borrow_mut();
            if !cache.contains_key(&key) {
                let gid = font.glyph_id(ch);
                let adv = font.advance(gid) * size / font.units_per_em() as f32;
                cache.insert(key, (font.rasterize(gid, ds), adv));
            }
            let (bmp, adv) = &cache[&key];
            let adv = *adv;
            p.glyph_at(
                bmp,
                pen + bmp.left as f32 / k,
                baseline - bmp.top as f32 / k,
                color,
            );
            drop(cache);
            pen += adv;
        }
    }
    fn draw_right(
        &self,
        p: &mut Painter,
        s: &str,
        right: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        self.draw(p, s, right - self.width(s, size), baseline, size, color);
    }
    fn draw_center(
        &self,
        p: &mut Painter,
        s: &str,
        cx: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        self.draw(p, s, cx - self.width(s, size) / 2.0, baseline, size, color);
    }
    fn fit(&self, s: &str, size: f32, max: f32) -> String {
        if max <= 0.0 {
            return String::new();
        }
        if self.width(s, size) <= max {
            return s.into();
        }
        let mut out = String::new();
        for ch in s.chars() {
            if self.width(&out, size) + self.width("…", size) > max {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }
}

// ---------- app state ----------
#[derive(Clone, Copy, PartialEq)]
enum ThemeChoice {
    Light,
    Dark,
    Glass,
}

struct NewEventForm {
    title: String,
    date: Date,
    start_hour: u32,
    duration_minutes: i64,
    calendar_idx: usize,
    reminder_minutes: Option<i64>,
}

enum Dialog {
    New(NewEventForm),
    Detail {
        event_id: String,
        occurrence_start: DateTime,
    },
}

struct App {
    theme: Theme,
    store: CalendarStore,
    view: ViewKind,
    focus: Date, // selected day; its month/week is what is shown
    today: Date,
    query: String,
    hover: Point,
    dialog: Option<Dialog>,
    status: String,
    demo: bool,
    next_id: u32,
    /// Local store file to autosave to (`--store`); `None` for
    /// demo / ICS-import sessions, which stay in memory.
    store_path: Option<std::path::PathBuf>,
}

impl App {
    fn period_title(&self) -> String {
        match self.view {
            ViewKind::Month => format!("{} {}", self.focus.month_name(), self.focus.year),
            ViewKind::Week => week_view(&self.store, self.focus, WEEK_START, self.today).title(),
            ViewKind::Day => format!(
                "{}, {} {} {}",
                self.focus.weekday().long(),
                self.focus.month_name(),
                self.focus.day,
                self.focus.year
            ),
            ViewKind::Agenda => format!("From {}", self.focus.pretty()),
        }
    }

    fn step_period(&mut self, dir: i64) {
        self.focus = match self.view {
            ViewKind::Month => self.focus.add_months_clamped(dir),
            ViewKind::Week | ViewKind::Agenda => self.focus.add_days(dir * 7),
            ViewKind::Day => self.focus.add_days(dir),
        };
    }

    fn calendar_color(&self, calendar_id: &str) -> Color {
        self.store
            .calendar(calendar_id)
            .and_then(|c| Color::from_hex(&c.color_hex))
            .unwrap_or(BRAND)
    }

    fn search_hits(&self) -> Vec<(String, String, Option<DateTime>)> {
        // (event_id, label, next occurrence start)
        let from = DateTime::midnight(self.today);
        self.store
            .search(&self.query, from)
            .iter()
            .take(8)
            .map(|e| {
                let next = e.next_occurrence(from).map(|o| o.start);
                let when = next
                    .map(|s| {
                        format!(
                            "{} {} · {}",
                            s.date.weekday().short(),
                            s.date.day,
                            s.time.pretty12()
                        )
                    })
                    .unwrap_or_else(|| "no upcoming".into());
                (e.id.clone(), format!("{}  ·  {}", e.title, when), next)
            })
            .collect()
    }

    fn open_new_event(&mut self) {
        self.dialog = Some(Dialog::New(NewEventForm {
            title: String::new(),
            date: self.focus,
            start_hour: 9,
            duration_minutes: 60,
            calendar_idx: 0,
            reminder_minutes: Some(15),
        }));
    }

    /// Autosave after a mutation when running on a `--store` file.
    /// A failed save is surfaced in the status line, never silent:
    /// the in-memory change stands but the user knows it is not on
    /// disk yet.
    fn persist(&mut self) {
        if let Some(path) = &self.store_path {
            if let Err(e) = save_store(&self.store, path) {
                self.status = format!("Could not save {}: {e}", path.display());
            }
        }
    }

    fn save_new_event(&mut self) {
        let Some(Dialog::New(form)) = &self.dialog else {
            return;
        };
        if self.store.calendars.is_empty() {
            self.status = "No calendar to save into".into();
            return;
        }
        let cal = &self.store.calendars[form.calendar_idx % self.store.calendars.len()];
        let title = if form.title.trim().is_empty() {
            "Untitled event".to_string()
        } else {
            form.title.trim().to_string()
        };
        self.next_id += 1;
        let start = DateTime::at(form.date, form.start_hour, 0);
        let mut event = Event::new(
            format!("crabby-{}@crabby-calendar", self.next_id),
            cal.id.clone(),
            title.clone(),
            start,
            start.add_minutes(form.duration_minutes),
        );
        event.timezone = TimeZone::fixed(-300);
        if let Some(m) = form.reminder_minutes {
            event.reminders = vec![Reminder::display(m)];
        }
        let problems = self.store.add_event(event);
        let date = form.date;
        self.focus = date;
        self.dialog = None;
        self.status = if problems.is_empty() {
            format!("Added \"{title}\" on {}", date.pretty())
        } else {
            format!("Added with warnings: {}", problems.join(", "))
        };
        self.persist();
    }
}

// ---------- layout ----------
struct Layout {
    search: Rect,
    theme_btns: [Rect; 3],
    today_btn: Rect,
    prev_btn: Rect,
    next_btn: Rect,
    view_btns: [Rect; 4],
    new_btn: Rect,
    sidebar: Rect,
    main: Rect,
}

fn layout(w: f32, h: f32) -> Layout {
    let pad = 20.0;
    let theme_w = 64.0 * 3.0;
    let search = Rect::new(w - pad - theme_w - 12.0 - 272.0, 20.0, 272.0, 36.0);
    let tx = w - pad - theme_w;
    let theme_btns = [
        Rect::new(tx, 20.0, 64.0, 36.0),
        Rect::new(tx + 64.0, 20.0, 64.0, 36.0),
        Rect::new(tx + 128.0, 20.0, 64.0, 36.0),
    ];
    let bar_y = 72.0;
    let today_btn = Rect::new(pad, bar_y, 76.0, 36.0);
    let prev_btn = Rect::new(pad + 84.0, bar_y, 36.0, 36.0);
    let next_btn = Rect::new(pad + 124.0, bar_y, 36.0, 36.0);
    let new_btn = Rect::new(w - pad - 132.0, bar_y, 132.0, 36.0);
    let view_w = 76.0 * 4.0;
    let vx = new_btn.x() - 12.0 - view_w;
    let view_btns = [
        Rect::new(vx, bar_y, 76.0, 36.0),
        Rect::new(vx + 76.0, bar_y, 76.0, 36.0),
        Rect::new(vx + 152.0, bar_y, 76.0, 36.0),
        Rect::new(vx + 228.0, bar_y, 76.0, 36.0),
    ];
    let body_y = bar_y + 48.0;
    let sidebar = Rect::new(pad, body_y, 248.0, h - body_y - pad);
    let main = Rect::new(
        pad + 248.0 + 16.0,
        body_y,
        w - pad - (pad + 248.0 + 16.0),
        h - body_y - pad,
    );
    Layout {
        search,
        theme_btns,
        today_btn,
        prev_btn,
        next_btn,
        view_btns,
        new_btn,
        sidebar,
        main,
    }
}

/// Sidebar sub-geometry shared by draw + click.
struct SidebarGeom {
    mini_title_y: f32,
    mini_grid: Rect,  // 7x6 cells
    calendars_y: f32, // first calendar row top
    reminders_y: f32,
}
fn sidebar_geom(sidebar: Rect, calendar_count: usize) -> SidebarGeom {
    let mini_title_y = sidebar.y() + 32.0;
    let mini_grid = Rect::new(
        sidebar.x() + 14.0,
        mini_title_y + 28.0,
        sidebar.width() - 28.0,
        6.0 * 25.0,
    );
    let calendars_y = mini_grid.bottom() + 38.0;
    let reminders_y = calendars_y + calendar_count as f32 * 30.0 + 34.0;
    SidebarGeom {
        mini_title_y,
        mini_grid,
        calendars_y,
        reminders_y,
    }
}

fn cal_row_rect(sidebar: Rect, geom: &SidebarGeom, i: usize) -> Rect {
    Rect::new(
        sidebar.x() + 10.0,
        geom.calendars_y + i as f32 * 30.0,
        sidebar.width() - 20.0,
        28.0,
    )
}

fn month_grid_rect(main: Rect) -> Rect {
    // Below the weekday header inside the main panel.
    Rect::new(
        main.x() + 10.0,
        main.y() + 40.0,
        main.width() - 20.0,
        main.height() - 52.0,
    )
}

fn search_results_rect(l: &Layout, count: usize) -> Rect {
    Rect::new(
        l.search.x(),
        l.search.bottom() + 6.0,
        l.search.width(),
        12.0 + count.max(1) as f32 * 34.0,
    )
}

fn dialog_rect(w: f32, h: f32, app: &App) -> Rect {
    let (dw, dh) = match app.dialog {
        Some(Dialog::New(_)) => (460.0, 428.0),
        _ => (460.0, 380.0),
    };
    Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh)
}

// ---------- drawing helpers ----------
fn panel(app: &App, p: &mut Painter, r: Rect, radius: f32) {
    let t = &app.theme;
    if t.is_glass() {
        p.shadow(
            r,
            radius,
            Point::new(0.0, 6.0),
            18.0,
            Color::BLACK.with_alpha(90),
        );
        p.glass_panel(r, radius, t.content, 6.0);
    } else {
        p.rounded_rect(r, radius, t.content);
    }
    p.border(r, radius, 1.0, t.border);
}

fn button(app: &App, text: &Text, p: &mut Painter, r: Rect, label: &str, primary: bool) {
    let t = &app.theme;
    let hovered = r.contains(app.hover);
    let pal = suite::palette(t.kind);
    let style = if primary {
        suite::Btn::Accent
    } else {
        suite::Btn::Normal
    };
    suite::button_surface(
        p,
        r,
        style,
        &pal,
        suite::BtnState {
            hover: hovered,
            ..Default::default()
        },
    );
    let col = if primary { Color::WHITE } else { t.text };
    text.draw_center(p, label, r.center().x, r.center().y + 5.0, 13.5, col);
}

fn segmented(
    app: &App,
    text: &Text,
    p: &mut Painter,
    btns: &[Rect],
    labels: &[&str],
    selected: usize,
) {
    let t = &app.theme;
    let track = Rect::new(
        btns[0].x(),
        btns[0].y(),
        btns.iter().map(|b| b.width()).sum(),
        btns[0].height(),
    );
    p.rounded_rect(track, 10.0, t.control);
    p.border(track, 10.0, 1.0, t.border);
    for (i, r) in btns.iter().enumerate() {
        if i == selected {
            suite::button_surface(
                p,
                Rect::new(r.x() + 3.0, r.y() + 3.0, r.width() - 6.0, r.height() - 6.0),
                suite::Btn::Accent,
                &suite::palette(t.kind),
                suite::BtnState::default(),
            );
        }
        let col = if i == selected {
            Color::WHITE
        } else if t.is_glass() {
            Color::WHITE.with_alpha(200)
        } else {
            t.text_muted
        };
        text.draw_center(p, labels[i], r.center().x, r.center().y + 5.0, 13.0, col);
    }
}

/// The crab mark: drawn shapes only (body, claws, eyes, legs).
fn crab_mark(p: &mut Painter, cx: f32, cy: f32, scale: f32, body: Color, eye_bg: Color) {
    let s = scale;
    // Legs.
    for side in [-1.0f32, 1.0] {
        for i in 0..3 {
            let y = cy + (2.0 + i as f32 * 4.5) * s;
            p.line(
                Point::new(cx + side * 12.0 * s, y - 3.0 * s),
                Point::new(cx + side * 20.0 * s, y + 3.0 * s),
                2.4 * s,
                body,
            );
        }
        // Claw: big circle with a notch cut by an eye_bg circle.
        let claw = Point::new(cx + side * 17.0 * s, cy - 11.0 * s);
        p.circle(claw, 7.5 * s, body);
        p.circle(
            Point::new(claw.x + side * 4.5 * s, claw.y - 3.5 * s),
            4.2 * s,
            eye_bg,
        );
        // Arm.
        p.line(
            Point::new(cx + side * 10.0 * s, cy - 4.0 * s),
            Point::new(claw.x - side * 3.0 * s, claw.y + 4.0 * s),
            3.0 * s,
            body,
        );
    }
    // Body (wide ellipse from overlapping circles).
    p.circle(Point::new(cx - 7.0 * s, cy), 10.5 * s, body);
    p.circle(Point::new(cx + 7.0 * s, cy), 10.5 * s, body);
    p.circle(Point::new(cx, cy - 1.0 * s), 11.5 * s, body);
    // Eye stalks + eyes.
    for side in [-1.0f32, 1.0] {
        let eye = Point::new(cx + side * 5.5 * s, cy - 13.0 * s);
        p.line(
            Point::new(cx + side * 4.0 * s, cy - 8.0 * s),
            eye,
            2.2 * s,
            body,
        );
        p.circle(eye, 3.6 * s, Color::WHITE);
        p.circle(eye, 1.7 * s, NAVY);
    }
}

fn chevron(p: &mut Painter, cx: f32, cy: f32, dir: f32, color: Color) {
    p.line(
        Point::new(cx - dir * 3.0, cy - 6.0),
        Point::new(cx + dir * 3.0, cy),
        2.0,
        color,
    );
    p.line(
        Point::new(cx + dir * 3.0, cy),
        Point::new(cx - dir * 3.0, cy + 6.0),
        2.0,
        color,
    );
}

fn bell_icon(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.polygon(
        &[
            Point::new(cx - 6.0, cy + 5.0),
            Point::new(cx - 4.5, cy - 2.0),
            Point::new(cx - 2.0, cy - 6.0),
            Point::new(cx + 2.0, cy - 6.0),
            Point::new(cx + 4.5, cy - 2.0),
            Point::new(cx + 6.0, cy + 5.0),
        ],
        color,
    );
    p.circle(Point::new(cx, cy + 8.0), 2.0, color);
}

fn chip(app: &App, text: &Text, p: &mut Painter, r: Rect, occ: &Occurrence, show_time: bool) {
    let color = app.calendar_color(&occ.calendar_id);
    let fill = if app.theme.is_glass() {
        color.with_alpha(215)
    } else {
        color
    };
    p.rounded_rect(r, 4.5, fill);
    let label = if occ.all_day || !show_time {
        occ.title.clone()
    } else {
        format!("{} {}", occ.start.time.hhmm(), occ.title)
    };
    let fitted = text.fit(&label, 11.0, r.width() - 10.0);
    text.draw(
        p,
        &fitted,
        r.x() + 5.0,
        r.center().y + 4.0,
        11.0,
        Color::WHITE,
    );
}

// ---------- main draw ----------
fn draw(app: &App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let t = &app.theme;
    let l = layout(w, h);
    let mut p = Painter::new(fb);
    p.set_scale(scale);

    if t.is_glass() {
        p.rounded_rect_gradient(Rect::new(0.0, 0.0, w, h), 0.0, NAVY_2, NAVY);
        p.circle(Point::new(w * 0.9, h * 0.08), 180.0, BRAND.with_alpha(34));
        p.circle(
            Point::new(w * 0.05, h * 0.95),
            150.0,
            Color::rgb(0x4c, 0xc2, 0xff).with_alpha(26),
        );
    } else if t.kind == ThemeKind::Light {
        p.clear(PAPER);
    } else {
        p.clear(t.background);
    }
    let header_bg = if t.is_glass() {
        NAVY_2
    } else if t.kind == ThemeKind::Light {
        PAPER
    } else {
        t.background
    };

    // Header: crab mark + title + demo badge + subtitle.
    crab_mark(&mut p, 46.0, 38.0, 1.0, BRAND, header_bg);
    text.draw(&mut p, "Crabby Calendar", 80.0, 36.0, 22.0, t.text);
    let title_w = text.width("Crabby Calendar", 22.0);
    if app.demo {
        let badge = Rect::new(
            80.0 + title_w + 12.0,
            18.0,
            text.width(DEMO_BADGE, 11.5) + 18.0,
            22.0,
        );
        p.rounded_rect(
            badge,
            11.0,
            BRAND.with_alpha(if t.is_glass() { 220 } else { 255 }),
        );
        text.draw_center(
            &mut p,
            DEMO_BADGE,
            badge.center().x,
            badge.center().y + 4.0,
            11.5,
            Color::WHITE,
        );
    }
    let sub = format!(
        "{}  ·  {} calendars  ·  {} events{}",
        app.period_title(),
        app.store.calendars.len(),
        app.store.events.len(),
        if app.demo {
            "  ·  sample events, not your data  ·  CalDAV-ready"
        } else {
            "  ·  CalDAV-ready"
        }
    );
    text.draw(
        &mut p,
        &text.fit(&sub, 13.0, l.search.x() - 92.0),
        81.0,
        58.0,
        13.0,
        t.text_muted,
    );

    // Search box.
    let s = l.search;
    suite::field_surface(&mut p, s, &suite::palette(t.kind), false);
    p.circle_border(
        Point::new(s.x() + 20.0, s.center().y - 2.0),
        6.0,
        1.8,
        t.text_faint,
    );
    p.line(
        Point::new(s.x() + 24.5, s.center().y + 2.5),
        Point::new(s.x() + 29.0, s.center().y + 7.0),
        1.8,
        t.text_faint,
    );
    if app.query.is_empty() {
        text.draw(
            &mut p,
            "Search events…",
            s.x() + 38.0,
            s.center().y + 5.0,
            14.0,
            t.text_faint,
        );
    } else {
        text.draw(
            &mut p,
            &text.fit(&app.query, 14.0, s.width() - 52.0),
            s.x() + 38.0,
            s.center().y + 5.0,
            14.0,
            t.text,
        );
    }

    // Theme segmented control.
    let theme_idx = match t.kind {
        ThemeKind::Light => 0,
        ThemeKind::Dark => 1,
        ThemeKind::Glass => 2,
    };
    segmented(
        app,
        text,
        &mut p,
        &l.theme_btns,
        &["Light", "Dark", "Glass"],
        theme_idx,
    );

    // Toolbar: Today / prev / next / period / views / New event.
    button(app, text, &mut p, l.today_btn, "Today", false);
    for (btn, dir) in [(l.prev_btn, -1.0), (l.next_btn, 1.0)] {
        p.rounded_rect(
            btn,
            9.0,
            if btn.contains(app.hover) {
                t.control_hover
            } else {
                t.control
            },
        );
        p.border(btn, 9.0, 1.0, t.border);
        chevron(&mut p, btn.center().x, btn.center().y, dir, t.text_muted);
    }
    let period_x = l.next_btn.right() + 16.0;
    let period = app.period_title();
    text.draw(
        &mut p,
        &text.fit(&period, 19.0, l.view_btns[0].x() - period_x - 10.0),
        period_x,
        l.today_btn.center().y + 7.0,
        19.0,
        t.text,
    );
    let view_idx = ViewKind::ALL
        .iter()
        .position(|v| *v == app.view)
        .unwrap_or(0);
    segmented(
        app,
        text,
        &mut p,
        &l.view_btns,
        &["Month", "Week", "Day", "Agenda"],
        view_idx,
    );
    // New event (brand) with a drawn plus.
    let nb = l.new_btn;
    p.rounded_rect(
        nb,
        9.0,
        if nb.contains(app.hover) {
            BRAND.lerp(Color::WHITE, 0.12)
        } else {
            BRAND
        },
    );
    p.line(
        Point::new(nb.x() + 22.0, nb.center().y - 6.0),
        Point::new(nb.x() + 22.0, nb.center().y + 6.0),
        2.2,
        Color::WHITE,
    );
    p.line(
        Point::new(nb.x() + 16.0, nb.center().y),
        Point::new(nb.x() + 28.0, nb.center().y),
        2.2,
        Color::WHITE,
    );
    text.draw(
        &mut p,
        "New event",
        nb.x() + 38.0,
        nb.center().y + 5.0,
        13.5,
        Color::WHITE,
    );

    draw_sidebar(app, text, &mut p, &l);
    panel(app, &mut p, l.main, t.radius_lg);
    match app.view {
        ViewKind::Month => draw_month(app, text, &mut p, &l),
        ViewKind::Week => draw_week(app, text, &mut p, &l),
        ViewKind::Day => draw_day(app, text, &mut p, &l),
        ViewKind::Agenda => draw_agenda(app, text, &mut p, &l),
    }

    // Search results: opaque card over everything below the search box.
    if !app.query.is_empty() && app.dialog.is_none() {
        draw_search_results(app, text, &mut p, &l);
    }
    if app.dialog.is_some() {
        draw_dialog(app, text, &mut p, w, h);
    }
}

fn sidebar_colors(app: &App) -> (Color, Color, Color) {
    // (text, muted, faint) on the sidebar surface.
    if app.theme.kind == ThemeKind::Light {
        (
            Color::WHITE,
            Color::rgb(0xb9, 0xc8, 0xdd),
            Color::rgb(0x8f, 0xa5, 0xbf),
        )
    } else {
        (app.theme.text, app.theme.text_muted, app.theme.text_faint)
    }
}

fn draw_sidebar(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let sb = l.sidebar;
    if t.is_glass() {
        p.shadow(
            sb,
            t.radius_lg,
            Point::new(0.0, 6.0),
            18.0,
            Color::BLACK.with_alpha(90),
        );
        p.glass_panel(sb, t.radius_lg, NAVY_2.with_alpha(170), 6.0);
    } else if t.kind == ThemeKind::Light {
        p.rounded_rect(sb, t.radius_lg, NAVY);
    } else {
        p.rounded_rect(sb, t.radius_lg, t.surface);
    }
    p.border(sb, t.radius_lg, 1.0, t.border);
    let (fg, muted, faint) = sidebar_colors(app);
    let geom = sidebar_geom(sb, app.store.calendars.len());

    // Mini month.
    let mini_title = format!("{} {}", app.focus.month_name(), app.focus.year);
    text.draw(p, &mini_title, sb.x() + 16.0, geom.mini_title_y, 15.0, fg);
    let cell_w = geom.mini_grid.width() / 7.0;
    let cell_h = geom.mini_grid.height() / 6.0;
    for i in 0..7 {
        let wd = Weekday::from_index(WEEK_START.index() + i);
        text.draw_center(
            p,
            &wd.short()[..1],
            geom.mini_grid.x() + cell_w * (i as f32 + 0.5),
            geom.mini_grid.y() - 6.0,
            11.0,
            faint,
        );
    }
    let mv = month_view(
        &app.store,
        app.focus.year,
        app.focus.month,
        WEEK_START,
        app.today,
        app.focus,
    );
    for (row_i, row) in mv.weeks.iter().enumerate() {
        for (col_i, cell) in row.iter().enumerate() {
            let cx = geom.mini_grid.x() + cell_w * (col_i as f32 + 0.5);
            let cy = geom.mini_grid.y() + cell_h * (row_i as f32 + 0.5);
            if cell.is_today {
                p.circle(Point::new(cx, cy), 11.0, BRAND);
            } else if cell.is_selected {
                p.circle_border(Point::new(cx, cy), 11.0, 1.6, fg);
            }
            let col = if cell.is_today {
                Color::WHITE
            } else if cell.in_month {
                fg
            } else {
                faint
            };
            text.draw_center(p, &cell.date.day.to_string(), cx, cy + 4.5, 12.5, col);
            if !cell.occurrences.is_empty() && !cell.is_today {
                p.circle(Point::new(cx, cy + 9.0), 1.8, BRAND);
            }
        }
    }

    // Calendars with visibility toggles.
    text.draw(
        p,
        "MY CALENDARS",
        sb.x() + 16.0,
        geom.calendars_y - 12.0,
        11.5,
        faint,
    );
    for (i, cal) in app.store.calendars.iter().enumerate() {
        let r = cal_row_rect(sb, &geom, i);
        if r.contains(app.hover) {
            p.rounded_rect(r, 7.0, Color::WHITE.with_alpha(18));
        }
        let color = app.calendar_color(&cal.id);
        let box_r = Rect::new(r.x() + 6.0, r.center().y - 8.0, 16.0, 16.0);
        if cal.visible {
            p.rounded_rect(box_r, 4.5, color);
            // Check mark.
            p.line(
                Point::new(box_r.x() + 3.5, box_r.center().y),
                Point::new(box_r.x() + 6.5, box_r.center().y + 3.5),
                2.0,
                Color::WHITE,
            );
            p.line(
                Point::new(box_r.x() + 6.5, box_r.center().y + 3.5),
                Point::new(box_r.x() + 12.5, box_r.center().y - 4.0),
                2.0,
                Color::WHITE,
            );
        } else {
            p.border(box_r, 4.5, 1.6, color);
        }
        let count = app
            .store
            .events
            .iter()
            .filter(|e| e.calendar_id == cal.id)
            .count();
        text.draw(
            p,
            &text.fit(&cal.name, 13.5, r.width() - 70.0),
            box_r.right() + 10.0,
            r.center().y + 5.0,
            13.5,
            if cal.visible { fg } else { faint },
        );
        text.draw_right(
            p,
            &count.to_string(),
            r.right() - 8.0,
            r.center().y + 5.0,
            12.0,
            faint,
        );
    }

    // Upcoming reminders (next 7 days from the focus day).
    let ry = geom.reminders_y;
    bell_icon(p, sb.x() + 22.0, ry - 16.0, BRAND);
    text.draw(
        p,
        "UPCOMING REMINDERS",
        sb.x() + 36.0,
        ry - 12.0,
        11.5,
        faint,
    );
    let from = DateTime::midnight(app.focus);
    let due = app.store.reminders_between(from, from.add_days(7));
    if due.is_empty() {
        text.draw(
            p,
            "None in the next 7 days",
            sb.x() + 16.0,
            ry + 14.0,
            12.5,
            muted,
        );
    } else {
        for (i, r) in due.iter().take(4).enumerate() {
            let y = ry + 14.0 + i as f32 * 36.0;
            if y + 30.0 > sb.bottom() - 118.0 {
                break;
            }
            text.draw(
                p,
                &text.fit(&r.title, 13.0, sb.width() - 32.0),
                sb.x() + 16.0,
                y,
                13.0,
                fg,
            );
            let lead = match r.minutes_before {
                0 => "at start".to_string(),
                m if m < 60 => format!("{m} min before"),
                60 => "1 hr before".to_string(),
                m if m < 1440 => format!("{} hr before", m / 60),
                1440 => "1 day before".to_string(),
                m => format!("{} days before", m / 1440),
            };
            let when = format!(
                "{} {} · {} · {}",
                r.trigger.date.weekday().short(),
                r.trigger.date.day,
                r.trigger.time.pretty12(),
                lead
            );
            text.draw(
                p,
                &text.fit(&when, 11.5, sb.width() - 32.0),
                sb.x() + 16.0,
                y + 16.0,
                11.5,
                muted,
            );
        }
    }

    // Recurrence summary card: series + exception counts from the
    // exceptions model (detach/cancel/restore single occurrences).
    {
        let summary = recurrence_summary(&app.store);
        let card = Rect::new(sb.x() + 12.0, sb.bottom() - 104.0, sb.width() - 24.0, 66.0);
        p.rounded_rect(card, 10.0, Color::WHITE.with_alpha(16));
        p.border(card, 10.0, 1.0, Color::WHITE.with_alpha(36));
        p.fill_rect(
            Rect::new(card.x(), card.y() + 10.0, 3.0, card.height() - 20.0),
            BRAND,
        );
        text.draw(
            p,
            "RECURRENCE",
            card.x() + 14.0,
            card.y() + 22.0,
            11.0,
            faint,
        );
        let line = format!(
            "{} recurring series · {} exception{}",
            summary.recurring_series,
            summary.excluded_occurrences,
            if summary.excluded_occurrences == 1 {
                ""
            } else {
                "s"
            }
        );
        text.draw(
            p,
            &text.fit(&line, 12.5, card.width() - 28.0),
            card.x() + 14.0,
            card.y() + 42.0,
            12.5,
            fg,
        );
        text.draw(
            p,
            &text.fit("Detach or cancel one at a time", 11.0, card.width() - 28.0),
            card.x() + 14.0,
            card.y() + 58.0,
            11.0,
            muted,
        );
    }

    // Status line pinned to the sidebar bottom.
    if !app.status.is_empty() {
        text.draw(
            p,
            &text.fit(&app.status, 11.5, sb.width() - 32.0),
            sb.x() + 16.0,
            sb.bottom() - 14.0,
            11.5,
            muted,
        );
    }
}

fn draw_month(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let main = l.main;
    let grid = month_grid_rect(main);
    let cell_w = grid.width() / 7.0;
    let cell_h = grid.height() / 6.0;
    for i in 0..7 {
        let wd = Weekday::from_index(WEEK_START.index() + i);
        text.draw(
            p,
            wd.short(),
            grid.x() + cell_w * i as f32 + 8.0,
            main.y() + 28.0,
            12.5,
            t.text_muted,
        );
    }
    let mv = month_view(
        &app.store,
        app.focus.year,
        app.focus.month,
        WEEK_START,
        app.today,
        app.focus,
    );
    for (row_i, row) in mv.weeks.iter().enumerate() {
        for (col_i, cell) in row.iter().enumerate() {
            let r = Rect::new(
                grid.x() + cell_w * col_i as f32,
                grid.y() + cell_h * row_i as f32,
                cell_w,
                cell_h,
            );
            let weekend = matches!(cell.date.weekday(), Weekday::Sat | Weekday::Sun);
            if !cell.in_month {
                p.fill_rect(
                    r,
                    t.surface_hover
                        .with_alpha(if t.is_glass() { 40 } else { 90 }),
                );
            } else if weekend {
                p.fill_rect(
                    r,
                    t.surface_hover
                        .with_alpha(if t.is_glass() { 26 } else { 55 }),
                );
            }
            if r.contains(app.hover) && app.dialog.is_none() {
                p.fill_rect(r, t.surface_hover.with_alpha(70));
            }
            p.border(
                r,
                0.0,
                1.0,
                t.border.with_alpha(if t.is_glass() { 70 } else { 160 }),
            );
            // Day number; today gets a brand disc.
            let num_c = Point::new(r.x() + 16.0, r.y() + 16.0);
            if cell.is_today {
                p.circle(num_c, 11.5, BRAND);
                text.draw_center(
                    p,
                    &cell.date.day.to_string(),
                    num_c.x,
                    num_c.y + 4.5,
                    13.0,
                    Color::WHITE,
                );
            } else {
                text.draw_center(
                    p,
                    &cell.date.day.to_string(),
                    num_c.x,
                    num_c.y + 4.5,
                    13.0,
                    if cell.in_month { t.text } else { t.text_faint },
                );
            }
            if cell.is_selected && !cell.is_today {
                p.border(
                    Rect::new(r.x() + 1.5, r.y() + 1.5, r.width() - 3.0, r.height() - 3.0),
                    6.0,
                    2.0,
                    BRAND,
                );
            } else if cell.is_selected && cell.is_today {
                p.border(
                    Rect::new(r.x() + 1.5, r.y() + 1.5, r.width() - 3.0, r.height() - 3.0),
                    6.0,
                    2.0,
                    BRAND.with_alpha(160),
                );
            }
            // Event chips.
            let max_chips = (((cell_h - 34.0) / 21.0).floor() as usize).clamp(1, 4);
            let (shown, more) = cell.visible_chips(max_chips);
            for (i, occ) in shown.iter().enumerate() {
                let cr = Rect::new(
                    r.x() + 5.0,
                    r.y() + 30.0 + i as f32 * 21.0,
                    r.width() - 10.0,
                    18.0,
                );
                chip(app, text, p, cr, occ, true);
            }
            if more > 0 {
                text.draw(
                    p,
                    &format!("+{more} more"),
                    r.x() + 8.0,
                    r.y() + 30.0 + shown.len() as f32 * 21.0 + 13.0,
                    11.0,
                    t.text_muted,
                );
            }
        }
    }
}

/// Shared week/day timeline. `columns` is 7 for week, 1 for day.
fn draw_timeline(app: &App, text: &Text, p: &mut Painter, l: &Layout, days: &[DayColumn]) {
    let t = &app.theme;
    let main = l.main;
    let gutter = 58.0;
    let area = Rect::new(
        main.x() + 10.0,
        main.y() + 10.0,
        main.width() - 20.0,
        main.height() - 20.0,
    );
    let col_w = (area.width() - gutter) / days.len() as f32;
    let header_h = 46.0;
    let allday_h = 30.0;
    let grid_y = area.y() + header_h + allday_h;
    let grid_h = area.bottom() - grid_y;
    let hours = (DAY_END_HOUR - DAY_START_HOUR) as f32;
    let hour_h = grid_h / hours;
    let y_for = |minute: i64| grid_y + ((minute - DAY_START_HOUR * 60) as f32 / 60.0) * hour_h;

    // Day headers + all-day chips.
    for (i, day) in days.iter().enumerate() {
        let x = area.x() + gutter + col_w * i as f32;
        text.draw_center(
            p,
            day.date.weekday().short(),
            x + col_w / 2.0,
            area.y() + 18.0,
            12.0,
            t.text_muted,
        );
        let num_c = Point::new(x + col_w / 2.0, area.y() + 34.0);
        if day.is_today {
            p.circle(num_c, 11.5, BRAND);
            text.draw_center(
                p,
                &day.date.day.to_string(),
                num_c.x,
                num_c.y + 4.5,
                13.0,
                Color::WHITE,
            );
        } else {
            text.draw_center(
                p,
                &day.date.day.to_string(),
                num_c.x,
                num_c.y + 4.5,
                14.0,
                t.text,
            );
        }
        if day.date == app.focus && days.len() > 1 {
            p.border(
                Rect::new(
                    x + 1.0,
                    area.y() + 2.0,
                    col_w - 2.0,
                    header_h + allday_h - 2.0,
                ),
                7.0,
                1.6,
                BRAND.with_alpha(170),
            );
        }
        for (j, occ) in day.all_day.iter().take(1).enumerate() {
            let cr = Rect::new(
                x + 4.0,
                area.y() + header_h + 4.0 + j as f32 * 21.0,
                col_w - 8.0,
                19.0,
            );
            chip(app, text, p, cr, occ, false);
        }
        if day.all_day.len() > 1 {
            text.draw_right(
                p,
                &format!("+{}", day.all_day.len() - 1),
                x + col_w - 6.0,
                area.y() + header_h + 18.0,
                11.0,
                t.text_muted,
            );
        }
    }
    text.draw_right(
        p,
        "All day",
        area.x() + gutter - 8.0,
        area.y() + header_h + 18.0,
        11.0,
        t.text_faint,
    );

    // Hour grid.
    for h in DAY_START_HOUR..=DAY_END_HOUR {
        let y = y_for(h * 60);
        p.line(
            Point::new(area.x() + gutter, y),
            Point::new(area.right(), y),
            1.0,
            t.border.with_alpha(if t.is_glass() { 60 } else { 140 }),
        );
        if h < DAY_END_HOUR {
            let label = TimeOfDay::hm(h as u32, 0).pretty12();
            text.draw_right(
                p,
                &label,
                area.x() + gutter - 8.0,
                y + 13.0,
                11.0,
                t.text_faint,
            );
        }
    }
    for i in 0..=days.len() {
        let x = area.x() + gutter + col_w * i as f32;
        p.line(
            Point::new(x, grid_y),
            Point::new(x, area.bottom()),
            1.0,
            t.border.with_alpha(if t.is_glass() { 60 } else { 140 }),
        );
    }

    // Timed blocks.
    for (i, day) in days.iter().enumerate() {
        let x0 = area.x() + gutter + col_w * i as f32;
        for block in &day.blocks {
            if block.end_minute <= DAY_START_HOUR * 60 || block.start_minute >= DAY_END_HOUR * 60 {
                continue;
            }
            let bw = (col_w - 8.0) / block.columns as f32;
            let bx = x0 + 4.0 + bw * block.column as f32;
            let by = y_for(block.start_minute.max(DAY_START_HOUR * 60));
            let bh = (y_for(block.end_minute.min(DAY_END_HOUR * 60)) - by).max(18.0);
            let r = Rect::new(bx, by + 1.0, bw - 3.0, bh - 2.0);
            let color = app.calendar_color(&block.occurrence.calendar_id);
            p.rounded_rect(
                r,
                6.0,
                color.with_alpha(if t.is_glass() { 220 } else { 255 }),
            );
            if bh < 26.0 {
                // Short block (e.g. 15-minute standup): one centred line.
                let title = text.fit(&block.occurrence.title, 11.0, r.width() - 10.0);
                text.draw(
                    p,
                    &title,
                    r.x() + 5.0,
                    r.center().y + 4.0,
                    11.0,
                    Color::WHITE,
                );
                continue;
            }
            let title = text.fit(&block.occurrence.title, 12.0, r.width() - 12.0);
            text.draw(p, &title, r.x() + 6.0, r.y() + 16.0, 12.0, Color::WHITE);
            if bh >= 38.0 {
                let when = if r.width() < 140.0 {
                    block.occurrence.start.time.pretty12()
                } else {
                    format!(
                        "{} – {}",
                        block.occurrence.start.time.pretty12(),
                        block.occurrence.end.time.pretty12()
                    )
                };
                text.draw(
                    p,
                    &text.fit(&when, 11.0, r.width() - 12.0),
                    r.x() + 6.0,
                    r.y() + 32.0,
                    11.0,
                    Color::WHITE.with_alpha(215),
                );
            }
            if bh >= 56.0 && !block.occurrence.location.is_empty() {
                text.draw(
                    p,
                    &text.fit(&block.occurrence.location, 11.0, r.width() - 12.0),
                    r.x() + 6.0,
                    r.y() + 48.0,
                    11.0,
                    Color::WHITE.with_alpha(190),
                );
            }
        }
    }
}

fn draw_week(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let wv = week_view(&app.store, app.focus, WEEK_START, app.today);
    draw_timeline(app, text, p, l, &wv.days);
}

fn draw_day(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let dv = day_view(&app.store, app.focus, app.today);
    // Day view: timeline on the left 62%, agenda-style list right.
    let mut l2 = layout(l.main.right() + 20.0, l.main.bottom() + 20.0);
    l2.main = Rect::new(
        l.main.x(),
        l.main.y(),
        l.main.width() * 0.62,
        l.main.height(),
    );
    draw_timeline(app, text, p, &l2, std::slice::from_ref(&dv));

    let t = &app.theme;
    let side = Rect::new(
        l.main.x() + l.main.width() * 0.62 + 14.0,
        l.main.y() + 16.0,
        l.main.width() * 0.38 - 30.0,
        l.main.height() - 32.0,
    );
    text.draw(p, "SCHEDULE", side.x(), side.y() + 14.0, 11.5, t.text_faint);
    let mut y = side.y() + 30.0;
    let mut rows: Vec<&Occurrence> = dv.all_day.iter().collect();
    rows.extend(dv.blocks.iter().map(|b| &b.occurrence));
    if rows.is_empty() {
        text.draw(
            p,
            "Nothing scheduled",
            side.x(),
            y + 16.0,
            13.5,
            t.text_muted,
        );
        text.draw(
            p,
            "Use New event to add one.",
            side.x(),
            y + 38.0,
            12.5,
            t.text_faint,
        );
    }
    for occ in rows {
        if y + 52.0 > side.bottom() {
            break;
        }
        let color = app.calendar_color(&occ.calendar_id);
        p.rounded_rect(Rect::new(side.x(), y, 5.0, 44.0), 2.5, color);
        text.draw(
            p,
            &text.fit(&occ.title, 14.0, side.width() - 18.0),
            side.x() + 14.0,
            y + 16.0,
            14.0,
            t.text,
        );
        let when = if occ.all_day {
            "All day".to_string()
        } else {
            format!(
                "{} – {}",
                occ.start.time.pretty12(),
                occ.end.time.pretty12()
            )
        };
        let detail = if occ.location.is_empty() {
            when
        } else {
            format!("{when}  ·  {}", occ.location)
        };
        text.draw(
            p,
            &text.fit(&detail, 12.0, side.width() - 18.0),
            side.x() + 14.0,
            y + 36.0,
            12.0,
            t.text_muted,
        );
        y += 56.0;
    }
}

fn draw_agenda(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let main = l.main;
    let agenda = agenda_view(&app.store, app.focus, 30, app.today);
    let mut y = main.y() + 18.0;
    if agenda.is_empty() {
        text.draw(
            p,
            "Nothing in the next 30 days",
            main.x() + 24.0,
            y + 20.0,
            15.0,
            t.text_muted,
        );
        return;
    }
    for day in &agenda {
        if y + 40.0 > main.bottom() - 10.0 {
            break;
        }
        let label = if day.is_today {
            format!("Today · {}", day.date.pretty())
        } else {
            format!(
                "{} · {} {} {}",
                day.date.weekday().long(),
                day.date.day,
                &day.date.month_name()[..3],
                day.date.year
            )
        };
        if day.is_today {
            p.circle(Point::new(main.x() + 30.0, y + 8.0), 5.0, BRAND);
        }
        text.draw(
            p,
            &label,
            main.x() + 44.0,
            y + 14.0,
            14.5,
            if day.is_today { BRAND } else { t.text },
        );
        y += 26.0;
        for occ in &day.occurrences {
            if y + 40.0 > main.bottom() - 8.0 {
                break;
            }
            let row = Rect::new(main.x() + 44.0, y, main.width() - 68.0, 38.0);
            suite::list_row(
                p,
                row,
                &suite::palette(t.kind),
                row.contains(app.hover) && app.dialog.is_none(),
                false,
            );
            let color = app.calendar_color(&occ.calendar_id);
            p.rounded_rect(Rect::new(row.x(), row.y() + 5.0, 5.0, 28.0), 2.5, color);
            let when = if occ.all_day {
                "All day".to_string()
            } else {
                format!(
                    "{} – {}",
                    occ.start.time.pretty12(),
                    occ.end.time.pretty12()
                )
            };
            text.draw(
                p,
                &when,
                row.x() + 16.0,
                row.center().y + 5.0,
                12.5,
                t.text_muted,
            );
            text.draw(
                p,
                &text.fit(&occ.title, 14.0, row.width() * 0.48),
                row.x() + 168.0,
                row.center().y + 5.0,
                14.0,
                t.text,
            );
            if !occ.location.is_empty() {
                text.draw_right(
                    p,
                    &text.fit(&occ.location, 12.5, row.width() * 0.3),
                    row.right() - 12.0,
                    row.center().y + 5.0,
                    12.5,
                    t.text_faint,
                );
            }
            y += 42.0;
        }
        y += 12.0;
    }
}

fn draw_search_results(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let hits = app.search_hits();
    let r = search_results_rect(l, hits.len());
    // Opaque overlay card (never glass) for readability.
    p.shadow(
        r,
        12.0,
        Point::new(0.0, 8.0),
        20.0,
        Color::BLACK.with_alpha(110),
    );
    p.rounded_rect(r, 12.0, t.dialog_surface());
    p.border(r, 12.0, 1.0, t.border);
    if hits.is_empty() {
        text.draw(
            p,
            "No matching events",
            r.x() + 16.0,
            r.y() + 28.0,
            13.0,
            t.text_muted,
        );
        return;
    }
    for (i, (_, label, _)) in hits.iter().enumerate() {
        let row = Rect::new(
            r.x() + 6.0,
            r.y() + 6.0 + i as f32 * 34.0,
            r.width() - 12.0,
            32.0,
        );
        suite::list_row(
            p,
            row,
            &suite::palette(t.kind),
            row.contains(app.hover),
            false,
        );
        text.draw(
            p,
            &text.fit(label, 13.0, row.width() - 20.0),
            row.x() + 10.0,
            row.center().y + 5.0,
            13.0,
            t.text,
        );
    }
}

// ---------- dialogs (opaque overlays, including in Glass) ----------
fn dialog_field_rects(r: Rect) -> Vec<Rect> {
    // Title input + 5 option rows.
    (0..6)
        .map(|i| {
            Rect::new(
                r.x() + 24.0,
                r.y() + 78.0 + i as f32 * 48.0,
                r.width() - 48.0,
                38.0,
            )
        })
        .collect()
}
fn dialog_button_rects(r: Rect) -> (Rect, Rect) {
    // (cancel/close, primary)
    let y = r.bottom() - 58.0;
    (
        Rect::new(r.right() - 24.0 - 116.0 - 10.0 - 104.0, y, 104.0, 38.0),
        Rect::new(r.right() - 24.0 - 116.0, y, 116.0, 38.0),
    )
}

fn draw_dialog(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let t = &app.theme;
    // Scrim + opaque card. Glass applies to chrome only; dialog
    // content never lets the calendar bleed through.
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(120));
    let r = dialog_rect(w, h, app);
    p.shadow(
        r,
        16.0,
        Point::new(0.0, 14.0),
        30.0,
        Color::BLACK.with_alpha(140),
    );
    p.rounded_rect(r, 16.0, t.dialog_surface());
    p.border(r, 16.0, 1.0, t.border);
    let (cancel, primary) = dialog_button_rects(r);

    match &app.dialog {
        Some(Dialog::New(form)) => {
            text.draw(p, "New event", r.x() + 24.0, r.y() + 40.0, 20.0, t.text);
            text.draw(
                p,
                "Click a row to change it. Type to edit the title.",
                r.x() + 24.0,
                r.y() + 62.0,
                12.5,
                t.text_muted,
            );
            let fields = dialog_field_rects(r);
            let cal_name = app
                .store
                .calendars
                .get(form.calendar_idx % app.store.calendars.len().max(1))
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "(none)".into());
            let rows: Vec<(String, String)> = vec![
                (
                    "Title".into(),
                    if form.title.is_empty() {
                        "Untitled event".into()
                    } else {
                        form.title.clone()
                    },
                ),
                ("Date".into(), form.date.pretty()),
                (
                    "Starts".into(),
                    TimeOfDay::hm(form.start_hour, 0).pretty12(),
                ),
                (
                    "Duration".into(),
                    match form.duration_minutes {
                        30 => "30 minutes".into(),
                        60 => "1 hour".into(),
                        120 => "2 hours".into(),
                        m => format!("{m} minutes"),
                    },
                ),
                ("Calendar".into(), cal_name),
                (
                    "Reminder".into(),
                    form.reminder_minutes
                        .map(|m| Reminder::display(m).label())
                        .unwrap_or_else(|| "None".into()),
                ),
            ];
            for (i, ((label, value), fr)) in rows.iter().zip(&fields).enumerate() {
                p.rounded_rect(*fr, 9.0, t.dialog_card());
                p.border(*fr, 9.0, 1.0, if i == 0 { BRAND } else { t.border });
                text.draw(
                    p,
                    label,
                    fr.x() + 14.0,
                    fr.center().y + 5.0,
                    12.5,
                    t.text_muted,
                );
                let vx = fr.x() + 104.0;
                let vcol = if i == 0 && form.title.is_empty() {
                    t.text_faint
                } else {
                    t.text
                };
                text.draw(
                    p,
                    &text.fit(value, 14.0, fr.right() - vx - 34.0),
                    vx,
                    fr.center().y + 5.0,
                    14.0,
                    vcol,
                );
                if i == 1 {
                    chevron(p, fr.right() - 42.0, fr.center().y, -1.0, t.text_faint);
                    chevron(p, fr.right() - 18.0, fr.center().y, 1.0, t.text_faint);
                } else if i > 0 {
                    chevron(p, fr.right() - 18.0, fr.center().y, 1.0, t.text_faint);
                }
            }
            button(app, text, p, cancel, "Cancel", false);
            button(app, text, p, primary, "Save event", true);
        }
        Some(Dialog::Detail {
            event_id,
            occurrence_start,
        }) => {
            let Some(event) = app.store.event(event_id) else {
                text.draw(
                    p,
                    "Event no longer exists",
                    r.x() + 24.0,
                    r.y() + 48.0,
                    16.0,
                    t.text,
                );
                button(app, text, p, primary, "Close", true);
                return;
            };
            let color = app.calendar_color(&event.calendar_id);
            p.rounded_rect(Rect::new(r.x() + 24.0, r.y() + 26.0, 6.0, 34.0), 3.0, color);
            text.draw(
                p,
                &text.fit(&event.title, 20.0, r.width() - 72.0),
                r.x() + 44.0,
                r.y() + 50.0,
                20.0,
                t.text,
            );
            let cal_name = app
                .store
                .calendar(&event.calendar_id)
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let end = occurrence_start.add_seconds(event.duration_seconds());
            let when = if event.all_day {
                format!("{} · All day", occurrence_start.date.pretty())
            } else {
                format!(
                    "{} · {} – {}",
                    occurrence_start.date.pretty(),
                    occurrence_start.time.pretty12(),
                    end.time.pretty12()
                )
            };
            let mut rows: Vec<(String, String)> = vec![
                ("When".into(), when),
                ("Calendar".into(), cal_name),
                ("Timezone".into(), event.timezone.label()),
            ];
            if !event.location.is_empty() {
                rows.push(("Location".into(), event.location.clone()));
            }
            if let Some(rule) = &event.recurrence {
                rows.push(("Repeats".into(), rule.describe()));
            }
            if !event.reminders.is_empty() {
                rows.push((
                    "Reminders".into(),
                    event
                        .reminders
                        .iter()
                        .map(|r| r.label())
                        .collect::<Vec<_>>()
                        .join(", "),
                ));
            }
            if !event.attendees.is_empty() {
                rows.push(("Attendees".into(), event.attendees.join(", ")));
            }
            if !event.description.is_empty() {
                rows.push(("Notes".into(), event.description.clone()));
            }
            let mut y = r.y() + 92.0;
            for (label, value) in &rows {
                if y + 22.0 > cancel.y() - 8.0 {
                    break;
                }
                text.draw(p, label, r.x() + 24.0, y, 12.5, t.text_muted);
                text.draw(
                    p,
                    &text.fit(value, 13.5, r.width() - 140.0),
                    r.x() + 116.0,
                    y,
                    13.5,
                    t.text,
                );
                y += 30.0;
            }
            button(app, text, p, cancel, "Delete series", false);
            button(app, text, p, primary, "Close", true);
        }
        None => {}
    }
}

// ---------- interaction ----------
fn click(app: &mut App, x: f32, y: f32, w: f32, h: f32) {
    let pt = Point::new(x, y);
    let l = layout(w, h);

    if app.dialog.is_some() {
        click_dialog(app, pt, w, h);
        return;
    }
    // Search results first (they overlay the toolbar/sidebar).
    if !app.query.is_empty() {
        let hits = app.search_hits();
        let r = search_results_rect(&l, hits.len());
        if r.contains(pt) {
            let idx = ((y - r.y() - 6.0) / 34.0).floor() as usize;
            if let Some((_, _, next)) = hits.get(idx) {
                if let Some(start) = next {
                    app.focus = start.date;
                    app.view = ViewKind::Day;
                    app.status = format!("Jumped to {}", start.date.pretty());
                }
                app.query.clear();
            }
            return;
        }
    }
    for (i, kind) in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass]
        .iter()
        .enumerate()
    {
        if l.theme_btns[i].contains(pt) {
            app.theme = match kind {
                ThemeKind::Light => suite::theme_for(ThemeKind::Light),
                ThemeKind::Dark => suite::theme_for(ThemeKind::Dark),
                ThemeKind::Glass => suite::theme_for(ThemeKind::Glass),
            };
            return;
        }
    }
    for (i, view) in ViewKind::ALL.iter().enumerate() {
        if l.view_btns[i].contains(pt) {
            app.view = *view;
            return;
        }
    }
    if l.today_btn.contains(pt) {
        app.focus = app.today;
        return;
    }
    if l.prev_btn.contains(pt) {
        app.step_period(-1);
        return;
    }
    if l.next_btn.contains(pt) {
        app.step_period(1);
        return;
    }
    if l.new_btn.contains(pt) {
        app.open_new_event();
        return;
    }
    // Sidebar: mini month + calendar toggles.
    let geom = sidebar_geom(l.sidebar, app.store.calendars.len());
    if geom.mini_grid.contains(pt) {
        let col = ((x - geom.mini_grid.x()) / (geom.mini_grid.width() / 7.0)).floor() as i64;
        let row = ((y - geom.mini_grid.y()) / (geom.mini_grid.height() / 6.0)).floor() as i64;
        let first = app.focus.first_of_month().start_of_week(WEEK_START);
        app.focus = first.add_days(row * 7 + col);
        return;
    }
    for i in 0..app.store.calendars.len() {
        if cal_row_rect(l.sidebar, &geom, i).contains(pt) {
            let cal = &mut app.store.calendars[i];
            cal.visible = !cal.visible;
            app.status = format!(
                "{} {}",
                cal.name,
                if cal.visible { "shown" } else { "hidden" }
            );
            app.persist();
            return;
        }
    }
    // Main area per view.
    if !l.main.contains(pt) {
        return;
    }
    match app.view {
        ViewKind::Month => click_month(app, pt, &l),
        ViewKind::Week => {
            let wv = week_view(&app.store, app.focus, WEEK_START, app.today);
            click_timeline(app, pt, &l, &wv.days);
        }
        ViewKind::Day => {
            let dv = day_view(&app.store, app.focus, app.today);
            let mut l2 = layout(w, h);
            l2.main = Rect::new(
                l.main.x(),
                l.main.y(),
                l.main.width() * 0.62,
                l.main.height(),
            );
            if pt.x < l2.main.right() {
                click_timeline(app, pt, &l2, std::slice::from_ref(&dv));
            } else {
                // Schedule list rows.
                let side_y = l.main.y() + 16.0 + 30.0;
                let idx = ((y - side_y) / 56.0).floor();
                let mut rows: Vec<&Occurrence> = dv.all_day.iter().collect();
                rows.extend(dv.blocks.iter().map(|b| &b.occurrence));
                if idx >= 0.0 {
                    if let Some(occ) = rows.get(idx as usize) {
                        app.dialog = Some(Dialog::Detail {
                            event_id: occ.event_id.clone(),
                            occurrence_start: occ.start,
                        });
                    }
                }
            }
        }
        ViewKind::Agenda => click_agenda(app, pt, &l),
    }
}

fn click_month(app: &mut App, pt: Point, l: &Layout) {
    let grid = month_grid_rect(l.main);
    if !grid.contains(pt) {
        return;
    }
    let cell_w = grid.width() / 7.0;
    let cell_h = grid.height() / 6.0;
    let col = ((pt.x - grid.x()) / cell_w).floor() as usize;
    let row = ((pt.y - grid.y()) / cell_h).floor() as usize;
    let mv = month_view(
        &app.store,
        app.focus.year,
        app.focus.month,
        WEEK_START,
        app.today,
        app.focus,
    );
    let Some(cell) = mv.weeks.get(row).and_then(|r| r.get(col)) else {
        return;
    };
    let cell_rect = Rect::new(
        grid.x() + cell_w * col as f32,
        grid.y() + cell_h * row as f32,
        cell_w,
        cell_h,
    );
    // Chip hit?
    let max_chips = (((cell_h - 34.0) / 21.0).floor() as usize).clamp(1, 4);
    let (shown, _) = cell.visible_chips(max_chips);
    for (i, occ) in shown.iter().enumerate() {
        let cr = Rect::new(
            cell_rect.x() + 5.0,
            cell_rect.y() + 30.0 + i as f32 * 21.0,
            cell_rect.width() - 10.0,
            18.0,
        );
        if cr.contains(pt) {
            app.focus = cell.date;
            app.dialog = Some(Dialog::Detail {
                event_id: occ.event_id.clone(),
                occurrence_start: occ.start,
            });
            return;
        }
    }
    app.focus = cell.date;
}

fn click_timeline(app: &mut App, pt: Point, l: &Layout, days: &[DayColumn]) {
    let main = l.main;
    let gutter = 58.0;
    let area = Rect::new(
        main.x() + 10.0,
        main.y() + 10.0,
        main.width() - 20.0,
        main.height() - 20.0,
    );
    let col_w = (area.width() - gutter) / days.len() as f32;
    let grid_y = area.y() + 46.0 + 30.0;
    let hour_h = (area.bottom() - grid_y) / (DAY_END_HOUR - DAY_START_HOUR) as f32;
    let y_for = |minute: i64| grid_y + ((minute - DAY_START_HOUR * 60) as f32 / 60.0) * hour_h;
    for (i, day) in days.iter().enumerate() {
        let x0 = area.x() + gutter + col_w * i as f32;
        if pt.x < x0 || pt.x >= x0 + col_w {
            continue;
        }
        for occ in day.all_day.iter().take(1) {
            let cr = Rect::new(x0 + 4.0, area.y() + 50.0, col_w - 8.0, 19.0);
            if cr.contains(pt) {
                app.focus = day.date;
                app.dialog = Some(Dialog::Detail {
                    event_id: occ.event_id.clone(),
                    occurrence_start: occ.start,
                });
                return;
            }
        }
        for block in &day.blocks {
            let bw = (col_w - 8.0) / block.columns as f32;
            let bx = x0 + 4.0 + bw * block.column as f32;
            let by = y_for(block.start_minute.max(DAY_START_HOUR * 60));
            let bh = (y_for(block.end_minute.min(DAY_END_HOUR * 60)) - by).max(18.0);
            if Rect::new(bx, by + 1.0, bw - 3.0, bh - 2.0).contains(pt) {
                app.focus = day.date;
                app.dialog = Some(Dialog::Detail {
                    event_id: block.occurrence.event_id.clone(),
                    occurrence_start: block.occurrence.start,
                });
                return;
            }
        }
        app.focus = day.date;
        return;
    }
}

fn click_agenda(app: &mut App, pt: Point, l: &Layout) {
    let main = l.main;
    let agenda = agenda_view(&app.store, app.focus, 30, app.today);
    let mut y = main.y() + 18.0;
    for day in &agenda {
        if y + 40.0 > main.bottom() - 10.0 {
            break;
        }
        y += 26.0;
        for occ in &day.occurrences {
            if y + 40.0 > main.bottom() - 8.0 {
                break;
            }
            let row = Rect::new(main.x() + 44.0, y, main.width() - 68.0, 38.0);
            if row.contains(pt) {
                app.focus = day.date;
                app.dialog = Some(Dialog::Detail {
                    event_id: occ.event_id.clone(),
                    occurrence_start: occ.start,
                });
                return;
            }
            y += 42.0;
        }
        y += 12.0;
    }
}

fn click_dialog(app: &mut App, pt: Point, w: f32, h: f32) {
    let r = dialog_rect(w, h, app);
    let (cancel, primary) = dialog_button_rects(r);
    match &mut app.dialog {
        Some(Dialog::New(form)) => {
            if primary.contains(pt) {
                app.save_new_event();
                return;
            }
            if cancel.contains(pt) || !r.contains(pt) {
                app.dialog = None;
                return;
            }
            let fields = dialog_field_rects(r);
            for (i, fr) in fields.iter().enumerate() {
                if !fr.contains(pt) {
                    continue;
                }
                match i {
                    1 => {
                        // Date: left chevron = previous day, else next.
                        if pt.x > fr.right() - 54.0 && pt.x < fr.right() - 30.0 {
                            form.date = form.date.add_days(-1);
                        } else {
                            form.date = form.date.add_days(1);
                        }
                    }
                    2 => form.start_hour = (form.start_hour + 1) % 24,
                    3 => {
                        form.duration_minutes = match form.duration_minutes {
                            30 => 60,
                            60 => 120,
                            _ => 30,
                        }
                    }
                    4 => {
                        let n = app.store.calendars.len().max(1);
                        form.calendar_idx = (form.calendar_idx + 1) % n;
                    }
                    5 => {
                        form.reminder_minutes = match form.reminder_minutes {
                            None => Some(10),
                            Some(10) => Some(15),
                            Some(15) => Some(30),
                            Some(30) => Some(60),
                            Some(60) => Some(1440),
                            _ => None,
                        }
                    }
                    _ => {}
                }
                return;
            }
        }
        Some(Dialog::Detail { event_id, .. }) => {
            if primary.contains(pt) || !r.contains(pt) {
                app.dialog = None;
            } else if cancel.contains(pt) {
                let id = event_id.clone();
                if app.store.remove_event(&id) {
                    app.status = "Event series deleted".into();
                    app.persist();
                }
                app.dialog = None;
            }
        }
        None => {}
    }
}

// ---------- CLI ----------
const HELP: &str = "\
Crabby Calendar — month/week/day/agenda calendar on the Crabby UI engine

USAGE:
  crabby-calendar [--theme light|dark|glass] [--view month|week|day|agenda]
                  [--date YYYY-MM-DD] [--ics file.ics] [--store store.crabby]
  crabby-calendar --render out.png     headless screenshot, then exit
  crabby-calendar --once               print the next 14 days, then exit
  crabby-calendar --export-ics out.ics export calendars to ICS, then exit

Without --ics/--store the app opens clearly-labelled demo data
anchored to --date (default: today, UTC). With --ics it imports
that calendar (in memory). With --store PATH it loads that local
store file (creating a fresh one with a Personal calendar if the
file does not exist yet) and autosaves every change to it.
Multiple calendars export as out-<calendar-id>.ics files.
Env: CRABBY_CAL_THEME, CRABBY_CAL_RENDER, CRABBY_CAL_VIEW.
Keys: arrows move the selected day, PgUp/PgDn change period,
Home = today, type to search, Ctrl+N = new event, Esc closes.
";

struct Args {
    theme: Option<ThemeChoice>,
    view: Option<ViewKind>,
    date: Option<Date>,
    ics: Option<String>,
    store: Option<String>,
    render: Option<String>,
    export_ics: Option<String>,
    once: bool,
    help: bool,
    dialog: Option<String>,
    search: Option<String>,
}

fn parse_theme(s: &str) -> Option<ThemeChoice> {
    match s.to_ascii_lowercase().as_str() {
        "light" => Some(ThemeChoice::Light),
        "dark" => Some(ThemeChoice::Dark),
        "glass" => Some(ThemeChoice::Glass),
        _ => None,
    }
}
fn parse_view(s: &str) -> Option<ViewKind> {
    match s.to_ascii_lowercase().as_str() {
        "month" => Some(ViewKind::Month),
        "week" => Some(ViewKind::Week),
        "day" => Some(ViewKind::Day),
        "agenda" => Some(ViewKind::Agenda),
        _ => None,
    }
}
fn parse_date(s: &str) -> Option<Date> {
    let mut it = s.split('-');
    Date::new(
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    )
}

fn parse_args<I: Iterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut out = Args {
        theme: None,
        view: None,
        date: None,
        ics: None,
        store: None,
        render: None,
        export_ics: None,
        once: false,
        help: false,
        dialog: None,
        search: None,
    };
    let mut it = args.peekable();
    while let Some(arg) = it.next() {
        let mut value = |name: &str, inline: Option<String>| -> Result<String, String> {
            match inline {
                Some(v) => Ok(v),
                None => it.next().ok_or_else(|| format!("{name} needs a value")),
            }
        };
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        match flag.as_str() {
            "--help" | "-h" => out.help = true,
            "--once" => out.once = true,
            "--theme" => {
                let v = value("--theme", inline)?;
                out.theme = Some(parse_theme(&v).ok_or_else(|| format!("unknown theme {v:?}"))?);
            }
            "--view" => {
                let v = value("--view", inline)?;
                out.view = Some(parse_view(&v).ok_or_else(|| format!("unknown view {v:?}"))?);
            }
            "--date" => {
                let v = value("--date", inline)?;
                out.date = Some(
                    parse_date(&v).ok_or_else(|| format!("bad date {v:?} (want YYYY-MM-DD)"))?,
                );
            }
            "--ics" => out.ics = Some(value("--ics", inline)?),
            "--store" => out.store = Some(value("--store", inline)?),
            // Screenshot-QA helpers: open a dialog / prefill search.
            "--dialog" => out.dialog = Some(value("--dialog", inline)?),
            "--search" => out.search = Some(value("--search", inline)?),
            "--render" => out.render = Some(value("--render", inline)?),
            "--export-ics" => out.export_ics = Some(value("--export-ics", inline)?),
            other => return Err(format!("unknown argument {other:?} (see --help)")),
        }
    }
    Ok(out)
}

fn theme_from(choice: ThemeChoice) -> Theme {
    match choice {
        ThemeChoice::Light => suite::theme_for(ThemeKind::Light),
        ThemeChoice::Dark => suite::theme_for(ThemeKind::Dark),
        ThemeChoice::Glass => suite::theme_for(ThemeKind::Glass),
    }
}

fn build_app(args: &Args) -> Result<App, String> {
    let today = args.date.unwrap_or_else(today_utc);
    if args.ics.is_some() && args.store.is_some() {
        return Err("--ics and --store are mutually exclusive (import or open a store)".into());
    }
    let (store, demo, status) = match &args.store {
        Some(path) => {
            let path = std::path::Path::new(path);
            if path.exists() {
                let store = load_store(path)
                    .map_err(|e| format!("cannot load store {}: {e}", path.display()))?;
                let n = store.events.len();
                (
                    store,
                    false,
                    format!("Loaded {n} events from {}", path.display()),
                )
            } else {
                // First run on a fresh store file: one Personal
                // calendar, written immediately so the file the
                // user named exists and is a valid store.
                let mut store = CalendarStore::new();
                store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
                save_store(&store, path)
                    .map_err(|e| format!("cannot create store {}: {e}", path.display()))?;
                (
                    store,
                    false,
                    format!("New calendar store at {}", path.display()),
                )
            }
        }
        None => match &args.ics {
            Some(path) => {
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("cannot read {path}: {e}"))?;
                let imp = parse_ics(&text, "imported", "Imported", "#2563EB")
                    .map_err(|e| format!("{path}: {e}"))?;
                for warning in &imp.warnings {
                    eprintln!("crabby-calendar: {warning}");
                }
                let mut store = CalendarStore::new();
                let name = imp.calendar.name.clone();
                let n = imp.events.len();
                store.add_calendar(imp.calendar);
                for event in imp.events {
                    store.add_event(event);
                }
                (store, false, format!("Imported {n} events from {name}"))
            }
            None => (demo_store(today), true, String::new()),
        },
    };
    let choice = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_CAL_THEME")
                .ok()
                .and_then(|v| parse_theme(&v))
        })
        .unwrap_or(ThemeChoice::Light);
    let view = args
        .view
        .or_else(|| {
            std::env::var("CRABBY_CAL_VIEW")
                .ok()
                .and_then(|v| parse_view(&v))
        })
        .unwrap_or(ViewKind::Month);
    // Continue past any `crabby-<n>@...` ids already in the store,
    // so a reloaded --store session never reuses an id and silently
    // replaces an existing event.
    let next_id = store
        .events
        .iter()
        .filter_map(|e| {
            e.id.strip_prefix("crabby-")?
                .split('@')
                .next()?
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(1000)
        .max(1000);
    let mut app = App {
        theme: theme_from(choice),
        store,
        view,
        focus: today,
        today,
        query: String::new(),
        hover: Point::new(-100.0, -100.0),
        dialog: None,
        status,
        demo,
        next_id,
        store_path: args.store.as_ref().map(std::path::PathBuf::from),
    };
    if let Some(q) = &args.search {
        app.query = q.clone();
    }
    match args.dialog.as_deref() {
        Some("new") => app.open_new_event(),
        Some("detail") => {
            let from = DateTime::midnight(app.focus);
            if let Some(occ) = app
                .store
                .occurrences_between(from, from.add_days(1))
                .into_iter()
                .find(|o| !o.all_day)
            {
                app.dialog = Some(Dialog::Detail {
                    event_id: occ.event_id,
                    occurrence_start: occ.start,
                });
            }
        }
        Some(other) => return Err(format!("unknown --dialog {other:?} (want new|detail)")),
        None => {}
    }
    Ok(app)
}

fn print_once(app: &App) {
    println!(
        "Crabby Calendar — {}{}",
        app.period_title(),
        if app.demo { " (demo data)" } else { "" }
    );
    for day in agenda_view(&app.store, app.focus, 14, app.today) {
        println!(
            "\n{} {} {} {}",
            day.date.weekday().long(),
            day.date.day,
            &day.date.month_name()[..3],
            day.date.year
        );
        for occ in &day.occurrences {
            let when = if occ.all_day {
                "All day".to_string()
            } else {
                format!("{} – {}", occ.start.time.hhmm(), occ.end.time.hhmm())
            };
            let loc = if occ.location.is_empty() {
                String::new()
            } else {
                format!("  @ {}", occ.location)
            };
            println!("  {when:<15} {}{loc}", occ.title);
        }
    }
    let from = DateTime::midnight(app.focus);
    let due = app.store.reminders_between(from, from.add_days(7));
    if !due.is_empty() {
        println!("\nReminders (next 7 days):");
        for r in &due {
            println!(
                "  {} {}  {} ({})",
                r.trigger.date.iso(),
                r.trigger.time.hhmm(),
                r.title,
                Reminder::display(r.minutes_before).label()
            );
        }
    }
}

fn export_ics(app: &App, path: &str) -> Result<(), String> {
    let stamp = now_utc();
    if app.store.calendars.len() == 1 {
        let cal = &app.store.calendars[0];
        std::fs::write(path, write_ics(cal, &app.store.events, stamp))
            .map_err(|e| format!("cannot write {path}: {e}"))?;
        println!("exported {} to {path}", cal.name);
        return Ok(());
    }
    let (stem, ext) = match path.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (path.to_string(), ".ics".to_string()),
    };
    for cal in &app.store.calendars {
        let file = format!("{stem}-{}{ext}", cal.id);
        std::fs::write(&file, write_ics(cal, &app.store.events, stamp))
            .map_err(|e| format!("cannot write {file}: {e}"))?;
        println!("exported {} to {file}", cal.name);
    }
    Ok(())
}

fn render_png(app: &App, text: &Text, path: &str) {
    let (w, h) = (1280u32, 800u32);
    let mut fb = Framebuffer::new(w, h);
    draw(app, text, &mut fb, w as f32, h as f32, 1.0);
    let png = encode_png_argb(fb.pixels(), w, h);
    std::fs::write(path, png).expect("write screenshot png");
    println!("rendered {path} ({w}x{h})");
}

fn main() {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-calendar: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    let mut app = match build_app(&args) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("crabby-calendar: {e}");
            std::process::exit(1);
        }
    };
    if args.once {
        print_once(&app);
        return;
    }
    if let Some(path) = &args.export_ics {
        if let Err(e) = export_ics(&app, path) {
            eprintln!("crabby-calendar: {e}");
            std::process::exit(1);
        }
        return;
    }
    let text = Text::load();
    if let Some(path) = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_CAL_RENDER").ok())
    {
        render_png(&app, &text, &path);
        return;
    }

    let config = WindowConfig {
        title: "Crabby Calendar".into(),
        width: 1280,
        height: 800,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-calendar: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    loop {
        let mut dirty = true;
        match window.next_event(Duration::from_millis(250)) {
            Some(WindowEvent::Close) => break,
            Some(WindowEvent::Resize { width, height }) => {
                w = width;
                h = height;
            }
            Some(WindowEvent::MouseMove { x, y, .. }) => app.hover = Point::new(x as f32, y as f32),
            Some(WindowEvent::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => click(&mut app, x as f32, y as f32, w as f32, h as f32),
            Some(WindowEvent::Wheel { delta_y, .. }) => {
                if app.dialog.is_none() {
                    app.step_period(if delta_y > 0.0 { 1 } else { -1 });
                }
            }
            Some(WindowEvent::Text(s)) => match &mut app.dialog {
                Some(Dialog::New(form)) => form.title.push_str(&s),
                Some(Dialog::Detail { .. }) => {}
                None => app.query.push_str(&s),
            },
            Some(WindowEvent::Key {
                key,
                pressed: true,
                modifiers,
            }) => match key {
                Key::Escape => {
                    if app.dialog.is_some() {
                        app.dialog = None;
                    } else {
                        app.query.clear();
                    }
                }
                Key::Backspace => match &mut app.dialog {
                    Some(Dialog::New(form)) => {
                        form.title.pop();
                    }
                    Some(Dialog::Detail { .. }) => {}
                    None => {
                        app.query.pop();
                    }
                },
                Key::Enter => {
                    if matches!(app.dialog, Some(Dialog::New(_))) {
                        app.save_new_event();
                    } else if app.dialog.is_some() {
                        app.dialog = None;
                    } else if let Some((_, _, Some(start))) = app.search_hits().into_iter().next() {
                        app.focus = start.date;
                        app.view = ViewKind::Day;
                        app.query.clear();
                    }
                }
                Key::Left if app.dialog.is_none() => app.focus = app.focus.add_days(-1),
                Key::Right if app.dialog.is_none() => app.focus = app.focus.add_days(1),
                Key::Up if app.dialog.is_none() => app.focus = app.focus.add_days(-7),
                Key::Down if app.dialog.is_none() => app.focus = app.focus.add_days(7),
                Key::PageUp if app.dialog.is_none() => app.step_period(-1),
                Key::PageDown if app.dialog.is_none() => app.step_period(1),
                Key::Home if app.dialog.is_none() => app.focus = app.today,
                Key::Char('n') if modifiers.primary() && app.dialog.is_none() => {
                    app.open_new_event()
                }
                _ => dirty = false,
            },
            _ => dirty = false,
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
        }
    }
}

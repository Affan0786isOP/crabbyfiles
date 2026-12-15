//! Crabby Widgets — desktop widget board on the Crabby UI
//! engine (own platform/render/text/theme crates, no frameworks,
//! no new dependencies, no emojis: icons are drawn vector shapes).
//!
//!   crabby-widgets [--theme light|dark|glass]
//!                  [--state board|notes] [--render out.png]
//! Env equivalents: CRABBY_WIDGETS_THEME / CRABBY_WIDGETS_RENDER.
//!
//! Honest labels: weather is fixed sample data (no weather
//! service wired) and says so on the widget; system stats use
//! real Linux /proc memory/uptime when readable, otherwise
//! labelled sample data; the note is local only.

mod chrome;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrome::{Btn, Hits, Pal, Text, CRAB, STATUS_H, TITLE_H};
use crabby_widgets::encode_png_argb;
use crabby_widgets::model::{
    format_uptime, month_grid, Board, CalendarWidget, ClockWidget, Condition, NotesWidget,
    StatsHistory, StatsSample, WeatherWidget, WidgetKind, WidgetSize,
};
use crabby_widgets::time::{civil_from_unix, discover_offset_min, format_date_long, MONTHS};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

const DEMO_NOW_UNIX: i64 = 1_797_372_330; // Tue 2026-12-15 17:05:30 at UTC-5

struct App {
    kind: ThemeKind,
    hover: Point,
    hits: Hits,
    status: String,
    board: Board,
    selected: Option<u32>,
    clock: ClockWidget,
    calendar: CalendarWidget,
    weather: WeatherWidget,
    stats: StatsSample,
    history: StatsHistory,
    note: NotesWidget,
    offset_min: i32,
    frozen_now: Option<i64>,
    start: Instant,
    base_unix: i64,
    use_proc: bool,
    tick: u64,
}

impl App {
    fn new(kind: ThemeKind, demo: bool, state: &str) -> Self {
        let (offset_min, _) = if demo {
            (-300, crabby_widgets::OffsetSource::Explicit)
        } else {
            discover_offset_min()
        };
        let base_unix = if demo {
            DEMO_NOW_UNIX
        } else {
            crabby_widgets::now_unix()
        };
        let mut board = Board::new(4, 3);
        let clock_id = board.add(WidgetKind::Clock, WidgetSize::Wide).unwrap();
        board.add(WidgetKind::Weather, WidgetSize::Wide).unwrap();
        board.add(WidgetKind::Calendar, WidgetSize::Large).unwrap();
        board
            .add(WidgetKind::SystemStats, WidgetSize::Wide)
            .unwrap();
        let notes_id = board.add(WidgetKind::Notes, WidgetSize::Wide).unwrap();
        let civil = civil_from_unix(base_unix, offset_min);
        let mut history = StatsHistory::new(36);
        for t in 0..36 {
            history.push(&StatsSample::demo(t));
        }
        let mut app = Self {
            kind,
            hover: Point::new(-10.0, -10.0),
            hits: Hits::default(),
            status: "Weather is sample data. Stats are sample unless /proc is readable.".into(),
            board,
            selected: Some(clock_id),
            clock: ClockWidget::default(),
            calendar: CalendarWidget {
                year: civil.year,
                month: civil.month,
                selected_day: Some(civil.day),
            },
            weather: WeatherWidget::sample_stub(base_unix),
            stats: StatsSample::demo(6),
            history,
            note: NotesWidget::new(
                "Desktop note",
                "Ship Batch C widgets, login and WM.\nThen screenshot QA in all three themes.",
                base_unix,
            ),
            offset_min,
            frozen_now: demo.then_some(DEMO_NOW_UNIX),
            start: Instant::now(),
            base_unix,
            use_proc: false,
            tick: 6,
        };
        if state == "notes" {
            app.selected = Some(notes_id);
            app.status = "Notes widget selected: type to edit the local note.".into();
        }
        app
    }

    fn now_unix(&self) -> i64 {
        self.frozen_now
            .unwrap_or_else(|| self.base_unix + self.start.elapsed().as_secs() as i64)
    }

    fn tick(&mut self) {
        if self.frozen_now.is_some() {
            return;
        }
        self.tick += 1;
        if self.tick % 8 == 0 {
            self.stats = if self.use_proc {
                StatsSample::read_linux_proc().unwrap_or_else(|| StatsSample::demo(self.tick / 8))
            } else {
                StatsSample::demo(self.tick / 8)
            };
            self.history.push(&self.stats);
        }
    }

    fn selected_kind(&self) -> Option<WidgetKind> {
        self.selected
            .and_then(|id| self.board.get(id))
            .map(|w| w.kind)
    }

    fn activate(&mut self, id: &str) {
        if let Some(name) = id.strip_prefix("theme:") {
            if let Some(k) = chrome::theme_from_str(name) {
                self.kind = k;
                self.status = format!("{} theme", chrome::theme_name(k));
            }
            return;
        }
        if let Some(slug) = id.strip_prefix("add:") {
            if let Some(kind) = WidgetKind::from_slug(slug) {
                match self.board.add(kind, kind.default_size()) {
                    Ok(new_id) => {
                        self.selected = Some(new_id);
                        self.status = format!("Added {} widget.", kind.label());
                    }
                    Err(e) => self.status = e,
                }
            }
            return;
        }
        if let Some(n) = id.strip_prefix("widget:") {
            if let Ok(wid) = n.parse::<u32>() {
                self.selected = Some(wid);
                if let Some(w) = self.board.get(wid) {
                    self.status = format!(
                        "{} widget selected. {}",
                        w.kind.label(),
                        w.kind.source_label()
                    );
                }
            }
            return;
        }
        match id {
            "size-cycle" => {
                if let Some(wid) = self.selected {
                    let next = self.board.get(wid).map(|w| w.size.next());
                    if let Some(size) = next {
                        match self.board.resize(wid, size) {
                            Ok(()) => self.status = format!("Resized to {}.", size.label()),
                            Err(e) => self.status = e,
                        }
                    }
                }
            }
            "pin" => {
                if let Some(wid) = self.selected {
                    if let Some(w) = self.board.get_mut(wid) {
                        w.pinned = !w.pinned;
                        self.status = if w.pinned {
                            "Pinned: removal is refused until unpinned.".into()
                        } else {
                            "Unpinned.".into()
                        };
                    }
                }
            }
            "remove" => {
                if let Some(wid) = self.selected {
                    match self.board.remove(wid) {
                        Ok(w) => {
                            self.selected = self.board.widgets.first().map(|x| x.id);
                            self.status = format!("Removed {} widget.", w.kind.label());
                        }
                        Err(e) => self.status = e,
                    }
                }
            }
            "cal-prev" => self.calendar.shift_month(-1),
            "cal-next" => self.calendar.shift_month(1),
            "hour12" => {
                self.clock.hour12 = !self.clock.hour12;
                self.status = if self.clock.hour12 {
                    "12-hour clock.".into()
                } else {
                    "24-hour clock.".into()
                };
            }
            "unit" => {
                self.weather.fahrenheit = !self.weather.fahrenheit;
                self.status = "Weather units toggled (sample data either way).".into();
            }
            "stats-source" => {
                self.use_proc = !self.use_proc;
                if self.use_proc {
                    match StatsSample::read_linux_proc() {
                        Some(s) => {
                            self.stats = s;
                            self.status =
                                "Stats: real memory/uptime from /proc; CPU/disk/battery not wired."
                                    .into();
                        }
                        None => {
                            self.stats = StatsSample::demo(self.tick / 8);
                            self.status =
                                "/proc not readable here; showing labelled sample stats.".into();
                        }
                    }
                } else {
                    self.stats = StatsSample::demo(self.tick / 8);
                    self.status = "Stats: labelled sample data.".into();
                }
                self.history.push(&self.stats);
            }
            _ => {}
        }
    }

    fn click(&mut self, pt: Point) {
        if let Some(id) = self.hits.hit(pt).map(str::to_string) {
            self.activate(&id);
        }
    }
}

// ---------- drawing ----------

fn draw_icon(p: &mut Painter, kind: WidgetKind, c: Point, s: f32, color: Color) {
    match kind {
        WidgetKind::Clock => {
            p.circle_border(c, s, 2.0, color);
            p.line(c, Point::new(c.x, c.y - s * 0.62), 2.0, color);
            p.line(c, Point::new(c.x + s * 0.45, c.y + s * 0.2), 2.0, color);
        }
        WidgetKind::Calendar => {
            let r = Rect::new(c.x - s, c.y - s * 0.85, s * 2.0, s * 1.7);
            p.border(r, 3.0, 2.0, color);
            p.fill_rect(Rect::new(r.x(), r.y(), r.width(), s * 0.45), color);
        }
        WidgetKind::Weather => {
            p.circle(Point::new(c.x - s * 0.35, c.y - s * 0.35), s * 0.42, CRAB);
            p.circle(Point::new(c.x + s * 0.25, c.y + s * 0.25), s * 0.55, color);
            p.circle(Point::new(c.x - s * 0.3, c.y + s * 0.4), s * 0.42, color);
        }
        WidgetKind::SystemStats => {
            for (i, hgt) in [0.5f32, 0.95, 0.7].iter().enumerate() {
                let x = c.x - s + i as f32 * s * 0.72;
                p.fill_rect(
                    Rect::new(x, c.y + s - s * 2.0 * hgt, s * 0.48, s * 2.0 * hgt),
                    color,
                );
            }
        }
        WidgetKind::Notes => {
            let r = Rect::new(c.x - s * 0.8, c.y - s, s * 1.6, s * 2.0);
            p.border(r, 3.0, 2.0, color);
            for i in 0..3 {
                let y = c.y - s * 0.45 + i as f32 * s * 0.45;
                p.line(
                    Point::new(c.x - s * 0.5, y),
                    Point::new(c.x + s * 0.5, y),
                    2.0,
                    color,
                );
            }
        }
    }
}

fn meter(
    text: &Text,
    p: &mut Painter,
    pal: &Pal,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    pct: Option<f32>,
) {
    text.draw(p, label, x, y + 4.0, 12.0, pal.muted);
    let bar = Rect::new(x + 62.0, y - 6.0, w - 118.0, 10.0);
    p.rounded_rect(bar, 5.0, pal.chip);
    match pct {
        Some(v) => {
            let fill_w = (bar.width() * v.clamp(0.0, 100.0) / 100.0).max(6.0);
            let color = if v > 85.0 { pal.danger } else { CRAB };
            p.rounded_rect(Rect::new(bar.x(), bar.y(), fill_w, 10.0), 5.0, color);
            text.draw_right(p, &format!("{v:.0}%"), x + w, y + 4.0, 12.0, pal.ink, true);
        }
        None => {
            text.draw_right(p, "n/a", x + w, y + 4.0, 12.0, pal.faint, false);
        }
    }
}

fn draw_widget(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    pal: &Pal,
    glass: bool,
    r: Rect,
    id: u32,
) {
    let Some(w) = app.board.get(id).cloned() else {
        return;
    };
    let selected = app.selected == Some(id);
    chrome::card(p, r, pal, glass);
    if selected {
        p.border(r, 10.0, 2.0, CRAB);
    }
    let (x, y, width, height) = (r.x(), r.y(), r.width(), r.height());
    draw_icon(p, w.kind, Point::new(x + 24.0, y + 24.0), 10.0, pal.muted);
    text.draw_bold(p, w.kind.label(), x + 44.0, y + 29.0, 14.0, pal.ink);
    if w.pinned {
        text.draw_right(p, "PINNED", x + width - 14.0, y + 29.0, 10.5, CRAB, true);
    }
    let now = app.now_unix();
    let civil = civil_from_unix(now, app.offset_min);
    match w.kind {
        WidgetKind::Clock => {
            let center = Point::new(x + 92.0, y + height / 2.0 + 18.0);
            let radius = (height / 2.0 - 34.0).clamp(34.0, 78.0);
            p.circle(center, radius, pal.paper);
            p.circle_border(center, radius, 2.0, pal.border);
            for i in 0..12 {
                let a = i as f32 * std::f32::consts::TAU / 12.0;
                let inner = radius - if i % 3 == 0 { 10.0 } else { 6.0 };
                p.line(
                    Point::new(center.x + a.sin() * inner, center.y - a.cos() * inner),
                    Point::new(
                        center.x + a.sin() * (radius - 3.0),
                        center.y - a.cos() * (radius - 3.0),
                    ),
                    2.0,
                    pal.faint,
                );
            }
            let (ha, ma, sa) = ClockWidget::hand_angles(&civil);
            p.line(
                center,
                Point::new(
                    center.x + ha.sin() * radius * 0.52,
                    center.y - ha.cos() * radius * 0.52,
                ),
                5.0,
                pal.ink,
            );
            p.line(
                center,
                Point::new(
                    center.x + ma.sin() * radius * 0.78,
                    center.y - ma.cos() * radius * 0.78,
                ),
                3.5,
                pal.ink,
            );
            p.line(
                center,
                Point::new(
                    center.x + sa.sin() * radius * 0.85,
                    center.y - sa.cos() * radius * 0.85,
                ),
                1.6,
                CRAB,
            );
            p.circle(center, 4.5, CRAB);
            let tx = x + 92.0 + radius + 26.0;
            text.draw_bold(
                p,
                &app.clock.digital(now, app.offset_min),
                tx,
                y + height / 2.0 + 8.0,
                40.0,
                pal.ink,
            );
            text.draw(
                p,
                &format_date_long(&civil),
                tx,
                y + height / 2.0 + 38.0,
                14.5,
                pal.muted,
            );
            text.draw(
                p,
                &format!(
                    "UTC{:+03}:{:02}",
                    app.offset_min / 60,
                    app.offset_min.rem_euclid(60)
                ),
                tx,
                y + height / 2.0 + 62.0,
                12.5,
                pal.faint,
            );
        }
        WidgetKind::Calendar => {
            let title = format!(
                "{} {}",
                MONTHS[(app.calendar.month - 1) as usize],
                app.calendar.year
            );
            text.draw_bold(p, &title, x + 20.0, y + 62.0, 19.0, pal.ink);
            let prev = Rect::new(x + width - 84.0, y + 42.0, 32.0, 28.0);
            let next = Rect::new(x + width - 46.0, y + 42.0, 32.0, 28.0);
            chrome::button(
                text,
                p,
                prev,
                "<",
                Btn::Op,
                pal,
                prev.contains(app.hover),
                14.0,
            );
            chrome::button(
                text,
                p,
                next,
                ">",
                Btn::Op,
                pal,
                next.contains(app.hover),
                14.0,
            );
            app.hits.push(prev, "cal-prev");
            app.hits.push(next, "cal-next");
            let grid_x = x + 18.0;
            let grid_y = y + 84.0;
            let cell_w = (width - 36.0) / 7.0;
            let cell_h = ((height - 96.0) / 7.0).max(24.0);
            for (i, d) in ["S", "M", "T", "W", "T", "F", "S"].iter().enumerate() {
                text.draw_center(
                    p,
                    d,
                    grid_x + cell_w * (i as f32 + 0.5),
                    grid_y + 14.0,
                    11.5,
                    pal.faint,
                    true,
                );
            }
            for (i, cell) in month_grid(app.calendar.year, app.calendar.month)
                .iter()
                .enumerate()
            {
                let Some(day) = cell else { continue };
                let cx = grid_x + cell_w * ((i % 7) as f32 + 0.5);
                let cy = grid_y + cell_h * ((i / 7) as f32 + 1.0) + cell_h / 2.0;
                if app.calendar.is_today(*day, &civil) {
                    p.circle(Point::new(cx, cy), 15.0, CRAB);
                    text.draw_center(p, &day.to_string(), cx, cy + 5.0, 13.5, Color::WHITE, true);
                } else {
                    if app.calendar.selected_day == Some(*day) {
                        p.circle_border(Point::new(cx, cy), 15.0, 1.6, CRAB);
                    }
                    text.draw_center(p, &day.to_string(), cx, cy + 5.0, 13.5, pal.ink, false);
                }
            }
        }
        WidgetKind::Weather => {
            let wx = &app.weather;
            // Sun + cloud vector mark.
            let c = Point::new(x + 66.0, y + 96.0);
            if matches!(wx.condition, Condition::Sunny | Condition::PartlyCloudy) {
                p.circle(Point::new(c.x - 18.0, c.y - 22.0), 20.0, CRAB);
            }
            p.circle(Point::new(c.x + 8.0, c.y + 4.0), 26.0, pal.muted);
            p.circle(Point::new(c.x - 20.0, c.y + 12.0), 19.0, pal.muted);
            p.rounded_rect(
                Rect::new(c.x - 38.0, c.y + 8.0, 82.0, 22.0),
                11.0,
                pal.muted,
            );
            text.draw_bold(p, &wx.temp(wx.temp_c), x + 128.0, y + 104.0, 44.0, pal.ink);
            text.draw(
                p,
                wx.condition.label(),
                x + 130.0,
                y + 130.0,
                15.0,
                pal.muted,
            );
            text.draw(
                p,
                &format!(
                    "{}  H {}  L {}  Humidity {}%  Wind {} km/h",
                    wx.location,
                    wx.temp(wx.hi_c),
                    wx.temp(wx.lo_c),
                    wx.humidity_pct,
                    wx.wind_kph
                ),
                x + 20.0,
                y + 162.0,
                12.5,
                pal.muted,
            );
            let fw = (width - 40.0) / 4.0;
            for (i, day) in wx.forecast.iter().enumerate() {
                let fx = x + 20.0 + fw * i as f32;
                text.draw_bold(p, day.weekday, fx, y + 192.0, 12.5, pal.ink);
                text.draw(
                    p,
                    &format!("{} / {}", wx.temp(day.hi_c), wx.temp(day.lo_c)),
                    fx,
                    y + 212.0,
                    12.0,
                    pal.muted,
                );
            }
            let chip = Rect::new(x + width - 118.0, y + 14.0, 104.0, 22.0);
            p.rounded_rect(chip, 11.0, pal.warn.with_alpha(36));
            text.draw_center(
                p,
                "SAMPLE DATA",
                chip.x() + 52.0,
                chip.y() + 15.5,
                10.5,
                pal.warn,
                true,
            );
        }
        WidgetKind::SystemStats => {
            let s = app.stats;
            let mx = x + 20.0;
            let mw = width - 40.0;
            meter(text, p, pal, mx, y + 66.0, mw, "CPU", s.cpu_pct);
            meter(text, p, pal, mx, y + 94.0, mw, "Memory", Some(s.mem_pct()));
            meter(text, p, pal, mx, y + 122.0, mw, "Disk", s.disk_used_pct);
            meter(
                text,
                p,
                pal,
                mx,
                y + 150.0,
                mw,
                "Battery",
                s.battery_pct.map(|v| v as f32),
            );
            // CPU sparkline (gaps stay gaps).
            let plot = Rect::new(mx, y + 166.0, mw - 150.0, 40.0);
            p.rounded_rect(plot, 6.0, pal.chip);
            let pts = app.history.sparkline();
            for pair in pts.windows(2) {
                let a = Point::new(
                    plot.x() + pair[0].0 * plot.width(),
                    plot.y() + 4.0 + pair[0].1 * (plot.height() - 8.0),
                );
                let b = Point::new(
                    plot.x() + pair[1].0 * plot.width(),
                    plot.y() + 4.0 + pair[1].1 * (plot.height() - 8.0),
                );
                p.line(a, b, 2.0, CRAB);
            }
            text.draw(
                p,
                &format!("Uptime {}", format_uptime(s.uptime_secs)),
                plot.x() + plot.width() + 14.0,
                y + 184.0,
                12.5,
                pal.muted,
            );
            text.draw(
                p,
                if s.is_sample {
                    "Sample data"
                } else {
                    "Memory/uptime from /proc"
                },
                plot.x() + plot.width() + 14.0,
                y + 204.0,
                11.5,
                pal.faint,
            );
        }
        WidgetKind::Notes => {
            text.draw_bold(p, &app.note.title, x + 20.0, y + 62.0, 16.0, pal.ink);
            let lines = text.wrap(&app.note.body, 13.5, width - 40.0, 6);
            for (i, line) in lines.iter().enumerate() {
                text.draw(
                    p,
                    line,
                    x + 20.0,
                    y + 90.0 + i as f32 * 20.0,
                    13.5,
                    pal.muted,
                );
            }
            text.draw(
                p,
                &format!(
                    "{} words · local only{}",
                    app.note.word_count(),
                    if selected { " · type to edit" } else { "" }
                ),
                x + 20.0,
                y + height - 16.0,
                11.5,
                pal.faint,
            );
        }
    }
    app.hits.push(r, format!("widget:{id}"));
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
        "Crabby Widgets",
        "Desktop widget board - weather is labelled sample data",
        app.kind,
        &pal,
        &mut app.hits,
    );

    // Board.
    let board_rect = Rect::new(
        16.0,
        TITLE_H + 16.0,
        w - 412.0,
        h - TITLE_H - STATUS_H - 32.0,
    );
    let cell_w = board_rect.width() / app.board.cols as f32;
    let cell_h = board_rect.height() / app.board.rows as f32;
    // Empty-cell hints.
    for row in 0..app.board.rows {
        for col in 0..app.board.cols {
            let occupied = app.board.widgets.iter().any(|wd| {
                let (cw, ch) = wd.size.cells();
                col >= wd.col && col < wd.col + cw && row >= wd.row && row < wd.row + ch
            });
            if occupied {
                continue;
            }
            let r = Rect::new(
                board_rect.x() + col as f32 * cell_w + 5.0,
                board_rect.y() + row as f32 * cell_h + 5.0,
                cell_w - 10.0,
                cell_h - 10.0,
            );
            p.border(r, 10.0, 1.0, pal.border.with_alpha(90));
        }
    }
    let widgets = app.board.widgets.clone();
    for widget in &widgets {
        let (cw, ch) = widget.size.cells();
        let r = Rect::new(
            board_rect.x() + widget.col as f32 * cell_w + 5.0,
            board_rect.y() + widget.row as f32 * cell_h + 5.0,
            cw as f32 * cell_w - 10.0,
            ch as f32 * cell_h - 10.0,
        );
        draw_widget(app, text, &mut p, &pal, glass, r, widget.id);
    }

    // Right rail: catalog + selected controls. Opaque card in
    // Glass too (dialogs/reading surfaces stay opaque).
    let rail = Rect::new(
        w - 380.0,
        TITLE_H + 16.0,
        364.0,
        h - TITLE_H - STATUS_H - 32.0,
    );
    if glass {
        p.rounded_rect(rail, 12.0, pal.paper);
        p.border(rail, 12.0, 1.0, pal.border);
    } else {
        chrome::card(&mut p, rail, &pal, false);
    }
    let rx = rail.x() + 20.0;
    chrome::heading(text, &mut p, "Add a widget", rx, rail.y() + 34.0, &pal);
    let mut y = rail.y() + 52.0;
    for kind in WidgetKind::ALL {
        let r = Rect::new(rx, y, rail.width() - 40.0, 52.0);
        let hover = r.contains(app.hover);
        p.rounded_rect(r, 9.0, if hover { pal.card_sel } else { pal.chip });
        draw_icon(
            &mut p,
            kind,
            Point::new(rx + 26.0, y + 26.0),
            11.0,
            pal.muted,
        );
        text.draw_bold(&mut p, kind.label(), rx + 50.0, y + 23.0, 14.0, pal.ink);
        text.draw(
            &mut p,
            &text.fit(kind.description(), 11.5, rail.width() - 110.0),
            rx + 50.0,
            y + 42.0,
            11.5,
            pal.muted,
        );
        text.draw_right(
            &mut p,
            "+",
            r.x() + r.width() - 16.0,
            y + 33.0,
            18.0,
            CRAB,
            true,
        );
        app.hits.push(r, format!("add:{}", kind.slug()));
        y += 60.0;
    }
    y += 8.0;
    chrome::heading(text, &mut p, "Selected widget", rx, y + 16.0, &pal);
    y += 32.0;
    let sel_label = app
        .selected
        .and_then(|id| app.board.get(id))
        .map(|w| {
            format!(
                "{} - {} - {}",
                w.kind.label(),
                w.size.label(),
                if w.pinned { "pinned" } else { "not pinned" }
            )
        })
        .unwrap_or_else(|| "None".into());
    text.draw(&mut p, &sel_label, rx, y + 14.0, 13.5, pal.muted);
    y += 28.0;
    let bw = (rail.width() - 56.0) / 3.0;
    for (i, (label, id)) in [
        ("Resize", "size-cycle"),
        ("Pin", "pin"),
        ("Remove", "remove"),
    ]
    .iter()
    .enumerate()
    {
        let r = Rect::new(rx + i as f32 * (bw + 8.0), y, bw, 36.0);
        let style = if *id == "remove" {
            Btn::Danger
        } else {
            Btn::Normal
        };
        chrome::button(
            text,
            &mut p,
            r,
            label,
            style,
            &pal,
            r.contains(app.hover),
            13.0,
        );
        app.hits.push(r, *id);
    }
    y += 56.0;
    chrome::heading(text, &mut p, "Widget options", rx, y + 16.0, &pal);
    y += 32.0;
    let options = [
        (
            if app.clock.hour12 {
                "Clock: 12-hour"
            } else {
                "Clock: 24-hour"
            },
            "hour12",
        ),
        (
            if app.weather.fahrenheit {
                "Weather: Fahrenheit"
            } else {
                "Weather: Celsius"
            },
            "unit",
        ),
        (
            if app.use_proc {
                "Stats: /proc if readable"
            } else {
                "Stats: sample data"
            },
            "stats-source",
        ),
    ];
    for (label, id) in options {
        let r = Rect::new(rx, y, rail.width() - 40.0, 36.0);
        chrome::button(
            text,
            &mut p,
            r,
            label,
            Btn::Op,
            &pal,
            r.contains(app.hover),
            13.0,
        );
        app.hits.push(r, id);
        y += 44.0;
    }
    text.draw(
        &mut p,
        &format!(
            "Board: {} free cells of {}",
            app.board.free_cells(),
            app.board.cols * app.board.rows
        ),
        rx,
        rail.y() + rail.height() - 18.0,
        12.0,
        pal.faint,
    );

    chrome::draw_statusbar(
        text,
        &mut p,
        w,
        h,
        &app.status,
        "Crabby Widgets - sample weather labelled",
        app.kind,
        &pal,
    );
}

// ---------- args + main ----------

struct Args {
    theme: Option<ThemeKind>,
    render: Option<String>,
    state: String,
    help: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        theme: None,
        render: None,
        state: "board".into(),
        help: false,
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
            "--theme" => {
                let v = value(&mut it, "--theme")?;
                a.theme = Some(
                    chrome::theme_from_str(&v)
                        .ok_or_else(|| format!("unknown theme {v:?} (light|dark|glass)"))?,
                );
            }
            "--render" => a.render = Some(value(&mut it, "--render")?),
            "--state" => {
                let v = value(&mut it, "--state")?;
                if !["board", "notes"].contains(&v.as_str()) {
                    return Err(format!("unknown state {v:?} (board|notes)"));
                }
                a.state = v;
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Widgets - desktop widget board

Usage: crabby-widgets [--theme light|dark|glass]
                      [--state board|notes] [--render out.png]

  --theme <name>   Light, Dark or Glass (env CRABBY_WIDGETS_THEME)
  --state <name>   Seed state for QA (implies frozen demo clock)
  --render <path>  Render one frame headlessly to a PNG and exit
                   (env CRABBY_WIDGETS_RENDER works too)
  --help           This text

Weather is fixed sample data - no weather service is wired -
and is labelled on the widget. System stats use real Linux
/proc memory/uptime when readable, otherwise labelled sample
data. The note is local only.
";

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-widgets: {e}");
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
            std::env::var("CRABBY_WIDGETS_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_WIDGETS_RENDER").ok());
    let demo = render.is_some();
    let mut app = App::new(kind, demo, &args.state);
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
        title: "Crabby Widgets".into(),
        width: 1280,
        height: 820,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-widgets: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    loop {
        match window.next_event(Duration::from_millis(250)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
            }
            Some(Event::MouseMove { x, y, .. }) => app.hover = Point::new(x as f32, y as f32),
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => app.click(Point::new(x as f32, y as f32)),
            Some(Event::Text(s)) => {
                if app.selected_kind() == Some(WidgetKind::Notes) {
                    let now = app.now_unix();
                    app.note.append_text(&s, now);
                }
            }
            Some(Event::Key {
                key, pressed: true, ..
            }) => match key {
                PKey::Backspace => {
                    if app.selected_kind() == Some(WidgetKind::Notes) {
                        let now = app.now_unix();
                        app.note.backspace(now);
                    }
                }
                PKey::Enter => {
                    if app.selected_kind() == Some(WidgetKind::Notes) {
                        let now = app.now_unix();
                        app.note.append_text("\n", now);
                    }
                }
                _ => {}
            },
            _ => {}
        }
        app.tick();
        let scale = window.scale_factor();
        let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
        let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
        draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
        window.present(fb.pixels(), pw, ph);
    }
}

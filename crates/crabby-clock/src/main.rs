//! Crabby Clock — world clock, stopwatch, timers and alarms on
//! the Crabby UI engine (own platform/render/text/theme crates,
//! no frameworks, no new dependencies, no emojis: icons are
//! drawn vector shapes).
//!
//!   crabby-clock [--theme light|dark|glass] [--demo]
//!                [--store PATH] [--offset-min N] [--now UNIX]
//!   crabby-clock --render out.png   (headless screenshot)
//! Env equivalents: CRABBY_CLOCK_THEME / _RENDER / _STORE.
//!
//! Honest limits, labelled in the window: world-clock offsets
//! are fixed standard-time offsets (no DST database), and
//! alarms ring only while Crabby Clock is running.

use crabby_suite_ui::chrome;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrome::{Btn, Hits, Pal, Text, CRAB, STATUS_H, TITLE_H};
use crabby_clock::model::{
    Alarm, CountdownTimer, Stopwatch, TimerState, TIMER_PRESETS, WORLD_CITIES,
};
use crabby_clock::time::{
    civil_from_unix, discover_offset_min, format_date_long, format_duration_ms, format_offset,
    format_remaining, format_time, OffsetSource,
};
use crabby_clock::{
    day_part, encode_png_argb, load_alarms, relative_day_label, save_alarms, DayPart,
};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

const TABS: [&str; 4] = ["Clock", "Stopwatch", "Timer", "Alarms"];
const DEMO_NOW_UNIX: i64 = 1_797_372_330; // Tue 2026-12-15 17:05:30 at UTC-5

/// Time source: real wall clock, or frozen for demo/render QA.
struct TimeSource {
    base_unix_ms: i64,
    start: Instant,
    frozen: bool,
}

impl TimeSource {
    fn real() -> Self {
        Self {
            base_unix_ms: crabby_clock::now_unix_ms(),
            start: Instant::now(),
            frozen: false,
        }
    }
    fn frozen(unix_secs: i64) -> Self {
        Self {
            base_unix_ms: unix_secs * 1000,
            start: Instant::now(),
            frozen: true,
        }
    }
    fn now_ms(&self) -> i64 {
        if self.frozen {
            self.base_unix_ms
        } else {
            self.base_unix_ms + self.start.elapsed().as_millis() as i64
        }
    }
    fn now_unix(&self) -> i64 {
        self.now_ms() / 1000
    }
}

struct App {
    kind: ThemeKind,
    tab: usize,
    hover: Point,
    hits: Hits,
    status: String,
    demo: bool,
    time: TimeSource,
    offset_min: i32,
    offset_source: OffsetSource,
    hour12: bool,
    stopwatch: Stopwatch,
    timers: Vec<CountdownTimer>,
    alarms: Vec<Alarm>,
    next_id: u64,
    store_path: Option<PathBuf>,
    last_tick_unix: i64,
    ringing: Option<u64>,
    finished_timer: Option<u64>,
    // Alarm editor
    edit_id: Option<u64>,
    edit_hour: u32,
    edit_minute: u32,
    edit_label: String,
    edit_days: [bool; 7],
    focus_label: bool,
    // Custom timer
    custom_minutes: i64,
}

impl App {
    fn new(
        kind: ThemeKind,
        demo: bool,
        offset_min: i32,
        offset_source: OffsetSource,
        store_path: Option<PathBuf>,
        frozen_now: Option<i64>,
    ) -> Self {
        let time = match frozen_now {
            Some(t) => TimeSource::frozen(t),
            None if demo => TimeSource::frozen(DEMO_NOW_UNIX),
            None => TimeSource::real(),
        };
        let now_ms = time.now_ms();
        let mut app = Self {
            kind,
            tab: 0,
            hover: Point::new(-10.0, -10.0),
            hits: Hits::default(),
            status: String::new(),
            demo,
            time,
            offset_min,
            offset_source,
            hour12: true,
            stopwatch: Stopwatch::new(),
            timers: Vec::new(),
            alarms: Vec::new(),
            next_id: 1,
            store_path,
            last_tick_unix: 0,
            ringing: None,
            finished_timer: None,
            edit_id: None,
            edit_hour: 7,
            edit_minute: 30,
            edit_label: "Alarm".into(),
            edit_days: [false, true, true, true, true, true, false],
            focus_label: false,
            custom_minutes: 5,
        };
        app.last_tick_unix = app.time.now_unix();
        if demo {
            app.seed_demo(now_ms);
            app.status = "Demo data: frozen clock, seeded stopwatch, timers and alarms.".into();
        } else if let Some(path) = &app.store_path {
            match load_alarms(path) {
                Ok(alarms) => {
                    app.next_id = alarms.iter().map(|a| a.id).max().unwrap_or(0) + 1;
                    app.alarms = alarms;
                    app.status = format!("Alarms loaded from {}.", path.display());
                }
                Err(_) => {
                    app.status = "No alarm store yet; alarms you add will be saved.".into();
                }
            }
        } else {
            app.status =
                "Alarms ring while Crabby Clock runs. Start with --store PATH to persist them."
                    .into();
        }
        app
    }

    fn seed_demo(&mut self, now_ms: i64) {
        // Stopwatch running with three laps.
        let start = now_ms - 92_340;
        self.stopwatch.start(start);
        self.stopwatch.lap(start + 28_120);
        self.stopwatch.lap(start + 57_890);
        self.stopwatch.lap(start + 86_450);
        // Timers: one running, one paused, one idle.
        let mut focus = CountdownTimer::new(1, "25 min focus", 1_500_000);
        focus.start(now_ms - 378_000); // 18:42 remaining
        let mut tea = CountdownTimer::new(2, "Tea", 180_000);
        tea.start(now_ms - 60_000);
        tea.pause(now_ms - 15_000);
        let pasta = CountdownTimer::new(3, "Pasta", 600_000);
        self.timers = vec![focus, tea, pasta];
        // Alarms.
        let mut wake = Alarm::new(4, "Wake up", 7, 30);
        wake.days = [false, true, true, true, true, true, false];
        let mut gym = Alarm::new(5, "Gym", 18, 15);
        gym.days = [false, true, false, true, false, true, false];
        let mut meds = Alarm::new(6, "Take medication", 21, 0);
        meds.days = [true; 7];
        let mut flight = Alarm::new(7, "Leave for airport", 5, 45);
        flight.enabled = false;
        self.alarms = vec![wake, gym, meds, flight];
        self.next_id = 8;
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn persist(&mut self) {
        if let Some(path) = &self.store_path {
            if let Err(e) = save_alarms(&self.alarms, path) {
                self.status = format!("Could not save alarms: {e}");
            }
        }
    }

    /// Per-tick checks: timer finishes and alarm rings.
    fn tick(&mut self) {
        let now_ms = self.time.now_ms();
        let now_unix = self.time.now_unix();
        for timer in &mut self.timers {
            if timer.poll(now_ms) {
                self.finished_timer = Some(timer.id);
                self.status = format!("Timer finished: {}.", timer.label);
            }
        }
        if self.ringing.is_none() && now_unix > self.last_tick_unix {
            for alarm in &self.alarms {
                if alarm.triggered_between(self.last_tick_unix, now_unix, self.offset_min) {
                    self.ringing = Some(alarm.id);
                    self.status = format!("Alarm ringing: {}.", alarm.label);
                    break;
                }
            }
        }
        self.last_tick_unix = now_unix;
    }

    fn click(&mut self, pt: Point) {
        let Some(id) = self.hits.hit(pt).map(str::to_string) else {
            self.focus_label = false;
            return;
        };
        self.activate(&id);
    }

    fn activate(&mut self, id: &str) {
        let now_ms = self.time.now_ms();
        let now_unix = self.time.now_unix();
        if let Some(name) = id.strip_prefix("theme:") {
            if let Some(k) = chrome::theme_from_str(name) {
                self.kind = k;
                self.status = format!("{} theme", chrome::theme_name(k));
            }
            return;
        }
        if let Some(n) = id.strip_prefix("tab:") {
            if let Ok(i) = n.parse::<usize>() {
                self.tab = i.min(TABS.len() - 1);
            }
            return;
        }
        match id {
            "hour12" => {
                self.hour12 = !self.hour12;
                self.status = if self.hour12 {
                    "12-hour clock.".into()
                } else {
                    "24-hour clock.".into()
                };
            }
            "sw-toggle" => {
                if self.stopwatch.is_running() {
                    self.stopwatch.pause(now_ms);
                } else {
                    self.stopwatch.start(now_ms);
                }
            }
            "sw-lap" => {
                if let Some(lap) = self.stopwatch.lap(now_ms) {
                    self.status = format!(
                        "Lap {}: {}.",
                        lap.index,
                        format_duration_ms(lap.lap_ms, true)
                    );
                }
            }
            "sw-reset" => {
                self.stopwatch.reset();
                self.status = "Stopwatch reset.".into();
            }
            "alarm-snooze" => {
                if let Some(rid) = self.ringing.take() {
                    if let Some(a) = self.alarms.iter_mut().find(|a| a.id == rid) {
                        a.snooze(now_unix, 10);
                        self.status = format!("Snoozed {} for 10 minutes.", a.label);
                    }
                }
            }
            "alarm-dismiss" => {
                if let Some(rid) = self.ringing.take() {
                    if let Some(a) = self.alarms.iter_mut().find(|a| a.id == rid) {
                        a.acknowledge();
                        self.status = format!("Dismissed {}.", a.label);
                    }
                    self.persist();
                }
            }
            "timer-dismiss" => {
                if let Some(tid) = self.finished_timer.take() {
                    if let Some(t) = self.timers.iter_mut().find(|t| t.id == tid) {
                        t.reset();
                    }
                }
            }
            "edit-label" => self.focus_label = true,
            "edit-hour-up" => self.edit_hour = (self.edit_hour + 1) % 24,
            "edit-hour-down" => self.edit_hour = (self.edit_hour + 23) % 24,
            "edit-min-up" => self.edit_minute = (self.edit_minute + 5) % 60,
            "edit-min-down" => self.edit_minute = (self.edit_minute + 55) % 60,
            "edit-save" => self.save_edited_alarm(),
            "edit-new" => {
                self.edit_id = None;
                self.edit_label = "Alarm".into();
                self.status = "New alarm: set time, days and label, then Add.".into();
            }
            "custom-add" => {
                let id = self.alloc_id();
                let label = format!("{} min timer", self.custom_minutes);
                self.timers
                    .push(CountdownTimer::new(id, label, self.custom_minutes * 60_000));
                self.status = "Timer added. Press Start on its card.".into();
            }
            _ => {
                if let Some(n) = id.strip_prefix("preset:") {
                    if let Ok(i) = n.parse::<usize>() {
                        if let Some((label, ms)) = TIMER_PRESETS.get(i) {
                            let tid = self.alloc_id();
                            let mut t = CountdownTimer::new(tid, *label, *ms);
                            t.start(now_ms);
                            self.timers.push(t);
                            self.status = format!("{label} timer started.");
                        }
                    }
                } else if let Some(rest) = id.strip_prefix("timer-") {
                    if let Some((action, n)) = rest.split_once(':') {
                        if let Ok(tid) = n.parse::<u64>() {
                            self.timer_action(action, tid, now_ms);
                        }
                    }
                } else if let Some(rest) = id.strip_prefix("alarm-") {
                    if let Some((action, n)) = rest.split_once(':') {
                        if let Ok(aid) = n.parse::<u64>() {
                            self.alarm_action(action, aid);
                        }
                    }
                } else if let Some(n) = id.strip_prefix("edit-day:") {
                    if let Ok(i) = n.parse::<usize>() {
                        if i < 7 {
                            self.edit_days[i] = !self.edit_days[i];
                        }
                    }
                } else if let Some(n) = id.strip_prefix("custom-step:") {
                    if let Ok(step) = n.parse::<i64>() {
                        self.custom_minutes = (self.custom_minutes + step).clamp(1, 24 * 60);
                    }
                }
            }
        }
        if id != "edit-label" {
            self.focus_label = false;
        }
    }

    fn timer_action(&mut self, action: &str, tid: u64, now_ms: i64) {
        match action {
            "toggle" => {
                if let Some(t) = self.timers.iter_mut().find(|t| t.id == tid) {
                    match t.state {
                        TimerState::Running => t.pause(now_ms),
                        _ => t.start(now_ms),
                    }
                }
            }
            "reset" => {
                if let Some(t) = self.timers.iter_mut().find(|t| t.id == tid) {
                    t.reset();
                }
                if self.finished_timer == Some(tid) {
                    self.finished_timer = None;
                }
            }
            "delete" => {
                self.timers.retain(|t| t.id != tid);
                self.status = "Timer deleted.".into();
            }
            _ => {}
        }
    }

    fn alarm_action(&mut self, action: &str, aid: u64) {
        match action {
            "toggle" => {
                if let Some(a) = self.alarms.iter_mut().find(|a| a.id == aid) {
                    a.enabled = !a.enabled;
                    if a.enabled {
                        a.snooze_until_unix = None;
                    }
                    self.status = format!(
                        "{} {}.",
                        a.label,
                        if a.enabled { "enabled" } else { "disabled" }
                    );
                }
                self.persist();
            }
            "delete" => {
                self.alarms.retain(|a| a.id != aid);
                if self.edit_id == Some(aid) {
                    self.edit_id = None;
                }
                self.status = "Alarm deleted.".into();
                self.persist();
            }
            "edit" => {
                if let Some(a) = self.alarms.iter().find(|a| a.id == aid).cloned() {
                    self.edit_id = Some(a.id);
                    self.edit_hour = a.hour;
                    self.edit_minute = a.minute;
                    self.edit_label = a.label;
                    self.edit_days = a.days;
                    self.status = "Editing alarm. Save applies the changes.".into();
                }
            }
            _ => {}
        }
    }

    fn save_edited_alarm(&mut self) {
        let label = if self.edit_label.trim().is_empty() {
            "Alarm".to_string()
        } else {
            self.edit_label.trim().to_string()
        };
        match self.edit_id {
            Some(aid) => {
                if let Some(a) = self.alarms.iter_mut().find(|a| a.id == aid) {
                    a.hour = self.edit_hour;
                    a.minute = self.edit_minute;
                    a.label = label;
                    a.days = self.edit_days;
                    a.enabled = true;
                    a.snooze_until_unix = None;
                }
                self.status = "Alarm saved.".into();
            }
            None => {
                let id = self.alloc_id();
                let mut a = Alarm::new(id, label, self.edit_hour, self.edit_minute);
                a.days = self.edit_days;
                self.alarms.push(a);
                self.edit_id = Some(id);
                self.status = "Alarm added.".into();
            }
        }
        self.alarms.sort_by_key(|a| (a.hour, a.minute));
        self.persist();
    }
}

// ---------- drawing ----------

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
        "Crabby Clock",
        "World clock, stopwatch, timers and alarms",
        app.kind,
        &pal,
        &mut app.hits,
    );
    let tabs_y = TITLE_H + 12.0;
    chrome::tab_strip(
        text,
        &mut p,
        16.0,
        tabs_y,
        &TABS,
        app.tab,
        &pal,
        app.hover,
        &mut app.hits,
    );
    if app.demo {
        let label = "DEMO DATA";
        let cw = text.width(label, 11.0) + 18.0;
        let r = Rect::new(w - 16.0 - cw, tabs_y + 6.0, cw, 22.0);
        p.rounded_rect(r, 11.0, CRAB.with_alpha(36));
        p.border(r, 11.0, 1.0, CRAB.with_alpha(140));
        text.draw_center(
            &mut p,
            label,
            r.x() + cw / 2.0,
            tabs_y + 21.0,
            11.0,
            CRAB,
            true,
        );
    }
    let cy = tabs_y + 46.0;
    let ch = h - STATUS_H - cy - 14.0;
    match app.tab {
        0 => draw_clock_tab(app, text, &mut p, 16.0, cy, w - 32.0, ch, &pal, glass),
        1 => draw_stopwatch_tab(app, text, &mut p, 16.0, cy, w - 32.0, ch, &pal, glass),
        2 => draw_timer_tab(app, text, &mut p, 16.0, cy, w - 32.0, ch, &pal, glass),
        _ => draw_alarms_tab(app, text, &mut p, 16.0, cy, w - 32.0, ch, &pal, glass),
    }
    draw_banners(app, text, &mut p, w, h, &pal);
    let right = match app.tab {
        0 => "World offsets: standard time, DST not applied",
        3 => "Alarms ring only while Crabby Clock runs",
        _ => "Space start/pause  ·  L lap",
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

fn draw_banners(app: &mut App, text: &Text, p: &mut Painter, w: f32, h: f32, pal: &Pal) {
    // Ringing alarm / finished timer banner above the status bar.
    let (title, body, primary, secondary) = if let Some(rid) = app.ringing {
        let label = app
            .alarms
            .iter()
            .find(|a| a.id == rid)
            .map(|a| a.label.clone())
            .unwrap_or_else(|| "Alarm".into());
        (
            "Alarm".to_string(),
            label,
            ("Snooze 10 min", "alarm-snooze"),
            ("Dismiss", "alarm-dismiss"),
        )
    } else if let Some(tid) = app.finished_timer {
        let label = app
            .timers
            .iter()
            .find(|t| t.id == tid)
            .map(|t| t.label.clone())
            .unwrap_or_else(|| "Timer".into());
        (
            "Timer finished".to_string(),
            label,
            ("Dismiss", "timer-dismiss"),
            ("", ""),
        )
    } else {
        return;
    };
    let bw = 520.0f32.min(w - 32.0);
    let r = Rect::new((w - bw) / 2.0, h - STATUS_H - 92.0, bw, 78.0);
    p.shadow(
        r,
        14.0,
        Point::new(0.0, 4.0),
        12.0,
        Color::BLACK.with_alpha(60),
    );
    p.rounded_rect(r, 14.0, chrome::hex(0x10243e));
    p.border(r, 14.0, 1.6, CRAB);
    chrome::crab_mark(p, Point::new(r.x() + 36.0, r.y() + 40.0), 15.0, CRAB);
    text.draw_bold(p, &title, r.x() + 66.0, r.y() + 32.0, 15.0, Color::WHITE);
    text.draw(
        p,
        &body,
        r.x() + 66.0,
        r.y() + 56.0,
        14.0,
        Color::WHITE.with_alpha(200),
    );
    let mut bx = r.x() + bw - 16.0;
    for (label, id) in [secondary, primary] {
        if label.is_empty() {
            continue;
        }
        let btn_w = text.width(label, 13.5) + 30.0;
        bx -= btn_w;
        let br = Rect::new(bx, r.y() + 22.0, btn_w, 34.0);
        chrome::button(
            text,
            p,
            br,
            label,
            if id == primary.1 {
                Btn::Accent
            } else {
                Btn::Normal
            },
            pal,
            br.contains(app.hover),
            13.5,
        );
        app.hits.push(br, id);
        bx -= 10.0;
    }
}

fn analog_clock(
    text: &Text,
    p: &mut Painter,
    center: Point,
    radius: f32,
    hour: u32,
    minute: u32,
    second: u32,
    pal: &Pal,
) {
    p.circle(center, radius, pal.paper);
    p.circle_border(center, radius, 2.0, pal.border);
    p.circle_border(center, radius - 6.0, 1.0, pal.border.with_alpha(120));
    for i in 0..60 {
        let a = i as f32 / 60.0 * std::f32::consts::TAU;
        let (sin, cos) = (a.sin(), a.cos());
        let major = i % 5 == 0;
        let inner = radius - if major { 20.0 } else { 13.0 };
        p.line(
            Point::new(center.x + sin * inner, center.y - cos * inner),
            Point::new(
                center.x + sin * (radius - 9.0),
                center.y - cos * (radius - 9.0),
            ),
            if major { 3.0 } else { 1.4 },
            if major { pal.ink } else { pal.faint },
        );
    }
    for (label, dx, dy) in [
        ("12", 0.0, -1.0),
        ("3", 1.0, 0.0),
        ("6", 0.0, 1.0),
        ("9", -1.0, 0.0),
    ] {
        text.draw_center(
            p,
            label,
            center.x + dx * (radius - 38.0),
            center.y + dy * (radius - 38.0) + 7.0,
            17.0,
            pal.muted,
            true,
        );
    }
    let hand = |p: &mut Painter, frac: f32, len: f32, width: f32, color: Color| {
        let a = frac * std::f32::consts::TAU;
        p.line(
            center,
            Point::new(center.x + a.sin() * len, center.y - a.cos() * len),
            width,
            color,
        );
    };
    hand(
        p,
        ((hour % 12) as f32 + minute as f32 / 60.0) / 12.0,
        radius * 0.52,
        7.0,
        pal.ink,
    );
    hand(
        p,
        (minute as f32 + second as f32 / 60.0) / 60.0,
        radius * 0.74,
        4.5,
        pal.ink,
    );
    hand(p, second as f32 / 60.0, radius * 0.82, 2.0, CRAB);
    p.circle(center, 7.0, CRAB);
    p.circle(center, 3.0, Color::WHITE);
}

fn day_part_icon(p: &mut Painter, c: Point, part: DayPart, pal: &Pal) {
    match part {
        DayPart::Night => {
            // Crescent: moon disc with a paper-coloured cutout.
            p.circle(c, 8.0, chrome::hex(0xe8c95a));
            p.circle(Point::new(c.x + 4.5, c.y - 3.0), 6.5, pal.card);
        }
        _ => {
            let color = if part == DayPart::Evening {
                CRAB
            } else {
                chrome::hex(0xe8a33d)
            };
            p.circle(c, 6.0, color);
            for i in 0..8 {
                let a = i as f32 / 8.0 * std::f32::consts::TAU;
                p.line(
                    Point::new(c.x + a.sin() * 8.5, c.y - a.cos() * 8.5),
                    Point::new(c.x + a.sin() * 11.5, c.y - a.cos() * 11.5),
                    2.0,
                    color,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_clock_tab(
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
    let now = app.time.now_unix();
    let local = civil_from_unix(now, app.offset_min);
    let left_w = (w * 0.38).min(460.0);
    let card_r = Rect::new(x, y, left_w, h);
    chrome::card(p, card_r, pal, glass);
    let radius = (left_w / 2.0 - 34.0).min(h * 0.34);
    analog_clock(
        text,
        p,
        Point::new(x + left_w / 2.0, y + radius + 30.0),
        radius,
        local.hour,
        local.minute,
        local.second,
        pal,
    );
    let digital = format_time(&local, app.hour12, true);
    text.draw_center(
        p,
        &digital,
        x + left_w / 2.0,
        y + radius * 2.0 + 84.0,
        42.0,
        pal.ink,
        true,
    );
    text.draw_center(
        p,
        &format_date_long(&local),
        x + left_w / 2.0,
        y + radius * 2.0 + 114.0,
        15.0,
        pal.muted,
        false,
    );
    let offset_note = format!(
        "Local {} ({})",
        format_offset(app.offset_min),
        app.offset_source.label()
    );
    text.draw_center(
        p,
        &offset_note,
        x + left_w / 2.0,
        y + radius * 2.0 + 138.0,
        12.5,
        pal.faint,
        false,
    );
    let toggle = Rect::new(x + left_w / 2.0 - 62.0, y + h - 52.0, 124.0, 34.0);
    chrome::button(
        text,
        p,
        toggle,
        if app.hour12 { "12-hour" } else { "24-hour" },
        Btn::Normal,
        pal,
        toggle.contains(app.hover),
        13.5,
    );
    app.hits.push(toggle, "hour12");

    // World clock: two columns of city cards.
    let wx = x + left_w + 16.0;
    let ww = x + w - wx;
    chrome::heading(text, p, "World clock", wx, y + 18.0, pal);
    text.draw_right(
        p,
        "Standard-time offsets; DST not applied",
        x + w,
        y + 18.0,
        12.0,
        pal.faint,
        false,
    );
    let cols = 2;
    let rows = (WORLD_CITIES.len() + cols - 1) / cols;
    let gap = 10.0;
    let cw = (ww - gap) / cols as f32;
    let chh = ((h - 34.0) / rows as f32 - gap).min(74.0);
    for (i, city) in WORLD_CITIES.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let r = Rect::new(
            wx + col as f32 * (cw + gap),
            y + 32.0 + row as f32 * (chh + gap),
            cw,
            chh,
        );
        chrome::card(p, r, pal, glass);
        let civil = civil_from_unix(now, city.offset_min);
        day_part_icon(
            p,
            Point::new(r.x() + 26.0, r.y() + chh / 2.0),
            day_part(civil.hour),
            pal,
        );
        text.draw_bold(p, city.name, r.x() + 48.0, r.y() + 26.0, 15.0, pal.ink);
        let sub = format!(
            "{} · {} · {}",
            city.country,
            format_offset(city.offset_min),
            relative_day_label(now, app.offset_min, city.offset_min)
        );
        text.draw(
            p,
            &text.fit(&sub, 11.5, cw - 150.0),
            r.x() + 48.0,
            r.y() + 46.0,
            11.5,
            pal.muted,
        );
        text.draw_right(
            p,
            &format_time(&civil, app.hour12, false),
            r.x() + cw - 16.0,
            r.y() + chh / 2.0 + 8.0,
            21.0,
            pal.ink,
            true,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_stopwatch_tab(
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
    let now_ms = app.time.now_ms();
    let left_w = (w * 0.52).min(620.0);
    let card_r = Rect::new(x, y, left_w, h);
    chrome::card(p, card_r, pal, glass);
    let elapsed = app.stopwatch.elapsed_ms(now_ms);
    let label = format_duration_ms(elapsed, true);
    let mut size = 76.0;
    while size > 36.0 && text.width(&label, size) > left_w - 48.0 {
        size -= 4.0;
    }
    text.draw_center(
        p,
        &label,
        x + left_w / 2.0,
        y + h * 0.42,
        size,
        pal.ink,
        true,
    );
    let state = if app.stopwatch.is_running() {
        "Running"
    } else if elapsed > 0 {
        "Paused"
    } else {
        "Ready"
    };
    text.draw_center(
        p,
        state,
        x + left_w / 2.0,
        y + h * 0.42 + 34.0,
        14.0,
        pal.muted,
        false,
    );
    // Controls.
    let bw = 132.0;
    let by = y + h * 0.42 + 64.0;
    let start_r = Rect::new(x + left_w / 2.0 - bw - 12.0, by, bw, 46.0);
    chrome::button(
        text,
        p,
        start_r,
        if app.stopwatch.is_running() {
            "Pause"
        } else if elapsed > 0 {
            "Resume"
        } else {
            "Start"
        },
        Btn::Accent,
        pal,
        start_r.contains(app.hover),
        16.0,
    );
    app.hits.push(start_r, "sw-toggle");
    let lap_r = Rect::new(x + left_w / 2.0 + 12.0, by, bw, 46.0);
    chrome::button(
        text,
        p,
        lap_r,
        "Lap",
        if elapsed > 0 {
            Btn::Normal
        } else {
            Btn::Disabled
        },
        pal,
        lap_r.contains(app.hover),
        16.0,
    );
    if elapsed > 0 {
        app.hits.push(lap_r, "sw-lap");
    }
    let reset_r = Rect::new(x + left_w / 2.0 - 56.0, by + 58.0, 112.0, 36.0);
    chrome::button(
        text,
        p,
        reset_r,
        "Reset",
        Btn::Ghost,
        pal,
        reset_r.contains(app.hover),
        14.0,
    );
    app.hits.push(reset_r, "sw-reset");
    if let (Some(fast), Some(slow), Some(avg)) = (
        app.stopwatch.fastest_lap(),
        app.stopwatch.slowest_lap(),
        app.stopwatch.average_lap_ms(),
    ) {
        if app.stopwatch.laps.len() > 1 {
            let stats = format!(
                "Fastest lap {} · Slowest lap {} · Average {}",
                fast.index,
                slow.index,
                format_duration_ms(avg, true)
            );
            text.draw_center(
                p,
                &stats,
                x + left_w / 2.0,
                by + 126.0,
                13.0,
                pal.muted,
                false,
            );
        }
    }

    // Laps panel.
    let lx = x + left_w + 16.0;
    let lw = x + w - lx;
    let panel = Rect::new(lx, y, lw, h);
    chrome::card(p, panel, pal, glass);
    chrome::heading(text, p, "Laps", lx + 16.0, y + 28.0, pal);
    if app.stopwatch.laps.is_empty() {
        let lines = text.wrap(
            "No laps yet. Start the stopwatch and press Lap (or the L key) to record splits.",
            13.0,
            lw - 32.0,
            4,
        );
        for (i, line) in lines.iter().enumerate() {
            text.draw(
                p,
                line,
                lx + 16.0,
                y + 62.0 + i as f32 * 19.0,
                13.0,
                pal.muted,
            );
        }
        return;
    }
    let fastest = app.stopwatch.fastest_lap().map(|l| l.index);
    let slowest = app.stopwatch.slowest_lap().map(|l| l.index);
    text.draw(p, "Lap", lx + 20.0, y + 56.0, 12.0, pal.faint);
    text.draw_right(p, "Split", lx + lw * 0.62, y + 56.0, 12.0, pal.faint, false);
    text.draw_right(p, "Total", lx + lw - 20.0, y + 56.0, 12.0, pal.faint, false);
    let mut cy = y + 66.0;
    for lap in app.stopwatch.laps.iter().rev() {
        if cy + 36.0 > y + h - 8.0 {
            break;
        }
        let row = Rect::new(lx + 10.0, cy, lw - 20.0, 34.0);
        let tag = if Some(lap.index) == fastest && app.stopwatch.laps.len() > 1 {
            Some(("Fastest", pal.good))
        } else if Some(lap.index) == slowest && app.stopwatch.laps.len() > 1 {
            Some(("Slowest", pal.danger))
        } else {
            None
        };
        if tag.is_some() {
            p.rounded_rect(row, 8.0, pal.card_sel);
        }
        text.draw_bold(
            p,
            &lap.index.to_string(),
            lx + 20.0,
            cy + 23.0,
            14.0,
            pal.ink,
        );
        if let Some((label, color)) = tag {
            text.draw(p, label, lx + 52.0, cy + 23.0, 12.0, color);
        }
        text.draw_right(
            p,
            &format_duration_ms(lap.lap_ms, true),
            lx + lw * 0.62,
            cy + 23.0,
            14.0,
            pal.ink,
            false,
        );
        text.draw_right(
            p,
            &format_duration_ms(lap.total_ms, true),
            lx + lw - 20.0,
            cy + 23.0,
            14.0,
            pal.muted,
            false,
        );
        cy += 38.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_timer_tab(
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
    let now_ms = app.time.now_ms();
    chrome::heading(text, p, "Quick timers", x, y + 18.0, pal);
    let mut cx = x;
    for (i, (label, _)) in TIMER_PRESETS.iter().enumerate() {
        let bw = text.width(label, 13.5) + 30.0;
        let r = Rect::new(cx, y + 30.0, bw, 36.0);
        chrome::button(
            text,
            p,
            r,
            label,
            Btn::Normal,
            pal,
            r.contains(app.hover),
            13.5,
        );
        app.hits.push(r, format!("preset:{i}"));
        cx += bw + 10.0;
    }
    // Custom timer row.
    let cy = y + 82.0;
    text.draw(p, "Custom:", x, cy + 24.0, 14.0, pal.muted);
    let mut cx = x + 76.0;
    for (label, step) in [("-10", -10), ("-1", -1), ("+1", 1), ("+10", 10)] {
        let r = Rect::new(cx, cy, 52.0, 36.0);
        chrome::button(
            text,
            p,
            r,
            label,
            Btn::Normal,
            pal,
            r.contains(app.hover),
            13.5,
        );
        app.hits.push(r, format!("custom-step:{step}"));
        cx += 60.0;
    }
    let value = format!("{} min", app.custom_minutes);
    text.draw_bold(p, &value, cx + 6.0, cy + 24.0, 16.0, pal.ink);
    cx += text.width(&value, 16.0) + 26.0;
    let add_r = Rect::new(cx, cy, 110.0, 36.0);
    chrome::button(
        text,
        p,
        add_r,
        "Add timer",
        Btn::Accent,
        pal,
        add_r.contains(app.hover),
        13.5,
    );
    app.hits.push(add_r, "custom-add");

    // Timer cards grid.
    let gy = cy + 56.0;
    if app.timers.is_empty() {
        let lines = text.wrap(
            "No timers yet. Pick a quick timer above (it starts immediately) or add a custom one.",
            14.0,
            w - 32.0,
            3,
        );
        for (i, line) in lines.iter().enumerate() {
            text.draw(p, line, x, gy + 24.0 + i as f32 * 21.0, 14.0, pal.muted);
        }
        return;
    }
    let cols = 3;
    let gap = 14.0;
    let cw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
    let chh = 168.0;
    for (i, timer) in app.timers.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let r = Rect::new(
            x + col as f32 * (cw + gap),
            gy + row as f32 * (chh + gap),
            cw,
            chh,
        );
        if r.y() + chh > y + h {
            break;
        }
        chrome::card(p, r, pal, glass);
        if timer.state == TimerState::Finished {
            p.border(r, 10.0, 2.0, CRAB);
        }
        text.draw_bold(
            p,
            &text.fit(&timer.label, 15.0, cw - 90.0),
            r.x() + 16.0,
            r.y() + 30.0,
            15.0,
            pal.ink,
        );
        let state_label = match timer.state {
            TimerState::Idle => "Ready",
            TimerState::Running => "Running",
            TimerState::Paused => "Paused",
            TimerState::Finished => "Finished",
        };
        text.draw_right(
            p,
            state_label,
            r.x() + cw - 16.0,
            r.y() + 30.0,
            12.5,
            if timer.state == TimerState::Finished {
                CRAB
            } else {
                pal.muted
            },
            timer.state == TimerState::Finished,
        );
        let remaining = format_duration_ms(timer.remaining_ms(now_ms), false);
        text.draw_center(
            p,
            &remaining,
            r.x() + cw / 2.0,
            r.y() + 92.0,
            44.0,
            pal.ink,
            true,
        );
        // Progress bar.
        let bar = Rect::new(r.x() + 16.0, r.y() + 108.0, cw - 32.0, 8.0);
        p.rounded_rect(bar, 4.0, pal.chip);
        let frac = timer.progress(now_ms);
        if frac > 0.0 {
            p.rounded_rect(
                Rect::new(bar.x(), bar.y(), (bar.width() * frac).max(8.0), 8.0),
                4.0,
                CRAB,
            );
        }
        let bw = (cw - 32.0 - 16.0) / 3.0;
        let by = r.y() + chh - 48.0;
        let toggle_label = match timer.state {
            TimerState::Running => "Pause",
            TimerState::Paused => "Resume",
            TimerState::Finished => "Restart",
            TimerState::Idle => "Start",
        };
        for (j, (label, action, style)) in [
            (toggle_label, "toggle", Btn::Accent),
            ("Reset", "reset", Btn::Normal),
            ("Delete", "delete", Btn::Danger),
        ]
        .iter()
        .enumerate()
        {
            let br = Rect::new(r.x() + 16.0 + j as f32 * (bw + 8.0), by, bw, 34.0);
            chrome::button(
                text,
                p,
                br,
                label,
                *style,
                pal,
                br.contains(app.hover),
                13.0,
            );
            app.hits.push(br, format!("timer-{action}:{}", timer.id));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_alarms_tab(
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
    let now = app.time.now_unix();
    let editor_w = 360.0;
    let list_w = w - editor_w - 16.0;
    chrome::heading(text, p, "Alarms", x, y + 18.0, pal);
    text.draw_right(
        p,
        "Ring only while the app runs",
        x + list_w,
        y + 18.0,
        12.0,
        pal.faint,
        false,
    );
    if app.alarms.is_empty() {
        let lines = text.wrap(
            "No alarms yet. Set a time and repeat days in the editor, then press Add alarm.",
            14.0,
            list_w - 16.0,
            3,
        );
        for (i, line) in lines.iter().enumerate() {
            text.draw(p, line, x, y + 56.0 + i as f32 * 21.0, 14.0, pal.muted);
        }
    }
    let mut cy = y + 32.0;
    for alarm in app.alarms.clone() {
        let r = Rect::new(x, cy, list_w, 84.0);
        if cy + 84.0 > y + h {
            break;
        }
        chrome::card(p, r, pal, glass);
        if app.edit_id == Some(alarm.id) {
            p.border(r, 10.0, 1.6, CRAB);
        }
        let ink = if alarm.enabled { pal.ink } else { pal.faint };
        text.draw_bold(
            p,
            &alarm.time_label(),
            r.x() + 18.0,
            r.y() + 44.0,
            32.0,
            ink,
        );
        text.draw_bold(
            p,
            &text.fit(&alarm.label, 15.0, list_w - 320.0),
            r.x() + 140.0,
            r.y() + 34.0,
            15.0,
            ink,
        );
        let next = if alarm.enabled {
            match alarm.next_trigger(now, app.offset_min) {
                Some(t) => format!(
                    "{} · in {}",
                    alarm.repeat_label(),
                    format_remaining(t - now)
                ),
                None => alarm.repeat_label(),
            }
        } else {
            format!("{} · off", alarm.repeat_label())
        };
        text.draw(p, &next, r.x() + 140.0, r.y() + 58.0, 12.5, pal.muted);
        if alarm.snooze_until_unix.map(|s| s > now).unwrap_or(false) {
            let label = format!(
                "Snoozed until {}",
                format_time(
                    &civil_from_unix(alarm.snooze_until_unix.unwrap(), app.offset_min),
                    app.hour12,
                    false
                )
            );
            text.draw(p, &label, r.x() + 140.0, r.y() + 76.0, 12.0, CRAB);
        }
        // Toggle switch.
        let sw = Rect::new(r.x() + list_w - 176.0, r.y() + 26.0, 52.0, 30.0);
        p.rounded_rect(sw, 15.0, if alarm.enabled { CRAB } else { pal.chip });
        p.border(sw, 15.0, 1.0, pal.border);
        let knob_x = if alarm.enabled {
            sw.x() + sw.width() - 15.0
        } else {
            sw.x() + 15.0
        };
        p.circle(Point::new(knob_x, sw.y() + 15.0), 11.0, Color::WHITE);
        app.hits.push(sw, format!("alarm-toggle:{}", alarm.id));
        let edit_r = Rect::new(r.x() + list_w - 112.0, r.y() + 24.0, 52.0, 34.0);
        chrome::button(
            text,
            p,
            edit_r,
            "Edit",
            Btn::Normal,
            pal,
            edit_r.contains(app.hover),
            13.0,
        );
        app.hits.push(edit_r, format!("alarm-edit:{}", alarm.id));
        let del_r = Rect::new(r.x() + list_w - 52.0, r.y() + 24.0, 40.0, 34.0);
        chrome::button(
            text,
            p,
            del_r,
            "Del",
            Btn::Danger,
            pal,
            del_r.contains(app.hover),
            13.0,
        );
        app.hits.push(del_r, format!("alarm-delete:{}", alarm.id));
        cy += 96.0;
    }

    // Editor panel.
    let ex = x + list_w + 16.0;
    let panel = Rect::new(ex, y, editor_w, h);
    chrome::card(p, panel, pal, glass);
    chrome::heading(
        text,
        p,
        if app.edit_id.is_some() {
            "Edit alarm"
        } else {
            "New alarm"
        },
        ex + 18.0,
        y + 30.0,
        pal,
    );
    // Time steppers.
    let time_label = format!("{:02}:{:02}", app.edit_hour, app.edit_minute);
    text.draw_center(
        p,
        &time_label,
        ex + editor_w / 2.0,
        y + 104.0,
        52.0,
        pal.ink,
        true,
    );
    for (label, id, dx) in [
        ("+1 h", "edit-hour-up", -150.0),
        ("-1 h", "edit-hour-down", -150.0),
        ("+5 min", "edit-min-up", 86.0),
        ("-5 min", "edit-min-down", 86.0),
    ] {
        let dy = if id.ends_with("up") { 52.0 } else { 94.0 };
        let r = Rect::new(ex + editor_w / 2.0 + dx, y + dy, 64.0, 36.0);
        chrome::button(
            text,
            p,
            r,
            label,
            Btn::Normal,
            pal,
            r.contains(app.hover),
            13.0,
        );
        app.hits.push(r, id);
    }
    // Label field.
    text.draw(p, "Label", ex + 18.0, y + 168.0, 13.0, pal.muted);
    let field = Rect::new(ex + 18.0, y + 178.0, editor_w - 36.0, 40.0);
    p.rounded_rect(field, 9.0, pal.field);
    p.border(
        field,
        9.0,
        if app.focus_label { 1.8 } else { 1.0 },
        if app.focus_label { CRAB } else { pal.border },
    );
    let shown = if app.edit_label.is_empty() {
        "Alarm".to_string()
    } else {
        app.edit_label.clone()
    };
    let shown = text.fit(&shown, 15.0, editor_w - 64.0);
    text.draw(
        p,
        &shown,
        field.x() + 14.0,
        field.y() + 26.0,
        15.0,
        if app.edit_label.is_empty() {
            pal.faint
        } else {
            pal.ink
        },
    );
    app.hits.push(field, "edit-label");
    // Day toggles (Sunday first to match the model).
    text.draw(p, "Repeat", ex + 18.0, y + 250.0, 13.0, pal.muted);
    let day_labels = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
    let dw = (editor_w - 36.0 - 36.0) / 7.0;
    for (i, label) in day_labels.iter().enumerate() {
        let r = Rect::new(ex + 18.0 + i as f32 * (dw + 6.0), y + 262.0, dw, 40.0);
        let on = app.edit_days[i];
        chrome::button(
            text,
            p,
            r,
            label,
            if on { Btn::Accent } else { Btn::Normal },
            pal,
            r.contains(app.hover),
            13.5,
        );
        app.hits.push(r, format!("edit-day:{i}"));
    }
    let repeat_note = if app.edit_days.iter().all(|d| !d) {
        "One-shot: rings at the next occurrence, then turns off."
    } else {
        "Repeats on the selected days."
    };
    text.draw(p, repeat_note, ex + 18.0, y + 330.0, 12.5, pal.muted);
    let save_r = Rect::new(ex + 18.0, y + h - 104.0, editor_w - 36.0, 44.0);
    chrome::button(
        text,
        p,
        save_r,
        if app.edit_id.is_some() {
            "Save alarm"
        } else {
            "Add alarm"
        },
        Btn::Accent,
        pal,
        save_r.contains(app.hover),
        15.0,
    );
    app.hits.push(save_r, "edit-save");
    let new_r = Rect::new(ex + 18.0, y + h - 50.0, editor_w - 36.0, 36.0);
    chrome::button(
        text,
        p,
        new_r,
        "New alarm",
        Btn::Ghost,
        pal,
        new_r.contains(app.hover),
        13.5,
    );
    app.hits.push(new_r, "edit-new");
}

// ---------- args + main ----------

struct Args {
    theme: Option<ThemeKind>,
    render: Option<String>,
    demo: bool,
    help: bool,
    tab: Option<usize>,
    store: Option<PathBuf>,
    offset_min: Option<i32>,
    now: Option<i64>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        theme: None,
        render: None,
        demo: false,
        help: false,
        tab: None,
        store: None,
        offset_min: None,
        now: None,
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
            "--tab" => {
                let v = value(&mut it, "--tab")?;
                a.tab = Some(match v.to_ascii_lowercase().as_str() {
                    "clock" => 0,
                    "stopwatch" => 1,
                    "timer" => 2,
                    "alarms" => 3,
                    _ => return Err(format!("unknown tab {v:?}")),
                });
            }
            "--store" => a.store = Some(PathBuf::from(value(&mut it, "--store")?)),
            "--offset-min" => {
                let v = value(&mut it, "--offset-min")?;
                a.offset_min = Some(
                    v.parse()
                        .map_err(|_| format!("--offset-min needs minutes, got {v:?}"))?,
                );
            }
            "--now" => {
                let v = value(&mut it, "--now")?;
                a.now = Some(
                    v.parse()
                        .map_err(|_| format!("--now needs Unix seconds, got {v:?}"))?,
                );
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Clock — world clock, stopwatch, timers and alarms

Usage: crabby-clock [--theme light|dark|glass] [--demo]
                    [--store PATH] [--offset-min N] [--now UNIX]
                    [--tab clock|stopwatch|timer|alarms]
                    [--render out.png]

  --theme <name>   Start in Light, Dark or Glass (default: light;
                   env CRABBY_CLOCK_THEME works too)
  --demo           Frozen demo clock with seeded data (labelled)
  --store <path>   Persist alarms to this local file
                   (env CRABBY_CLOCK_STORE works too)
  --offset-min <n> Local UTC offset in minutes (default: env
                   CRABBY_TZ_OFFSET_SECS, else system date, else UTC)
  --now <unix>     Freeze the clock at this Unix time (QA)
  --render <path>  Render one frame headlessly to a PNG and exit
                   (demo state; env CRABBY_CLOCK_RENDER too)
  --help           This text

Honest limits: world-clock offsets are fixed standard-time
offsets (no DST database), and alarms ring only while Crabby
Clock is running.
";

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-clock: {e}");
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
            std::env::var("CRABBY_CLOCK_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_CLOCK_RENDER").ok());
    let demo = args.demo || render.is_some();
    let (offset_min, offset_source) = match args.offset_min {
        Some(n) => (n, OffsetSource::Explicit),
        None if demo => (-300, OffsetSource::Explicit),
        None => discover_offset_min(),
    };
    let store = if demo {
        None
    } else {
        args.store
            .clone()
            .or_else(|| std::env::var_os("CRABBY_CLOCK_STORE").map(PathBuf::from))
    };
    let mut app = App::new(kind, demo, offset_min, offset_source, store, args.now);
    if let Some(tab) = args.tab {
        app.tab = tab;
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
        title: "Crabby Clock".into(),
        width: 1180,
        height: 780,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-clock: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut dirty = true;
    loop {
        // Tick fast enough for centiseconds/second hand, slower idle.
        let active = app.stopwatch.is_running()
            || app.timers.iter().any(|t| t.state == TimerState::Running)
            || app.tab == 0
            || app.ringing.is_some();
        let timeout = if active { 50 } else { 250 };
        match window.next_event(Duration::from_millis(timeout)) {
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
                if app.focus_label && app.tab == 3 {
                    for c in s.chars() {
                        if !c.is_control() && app.edit_label.len() < 48 {
                            app.edit_label.push(c);
                        }
                    }
                    dirty = true;
                }
            }
            Some(Event::Key {
                key, pressed: true, ..
            }) => {
                match key {
                    PKey::Backspace if app.focus_label => {
                        app.edit_label.pop();
                    }
                    PKey::Enter if app.focus_label => {
                        app.focus_label = false;
                        app.save_edited_alarm();
                    }
                    PKey::Escape => {
                        app.focus_label = false;
                    }
                    PKey::Space if !app.focus_label => match app.tab {
                        1 => app.activate("sw-toggle"),
                        _ => {}
                    },
                    PKey::Char(c) if !app.focus_label => match (app.tab, c) {
                        (1, 'l') | (1, 'L') => app.activate("sw-lap"),
                        _ => {}
                    },
                    PKey::Tab => {
                        app.tab = (app.tab + 1) % TABS.len();
                    }
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        app.tick();
        // Clock/stopwatch/timer displays change with time.
        if active {
            dirty = true;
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

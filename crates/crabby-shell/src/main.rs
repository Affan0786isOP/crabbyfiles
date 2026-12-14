//! Crabby Shell v1 — taskbar, start-menu launcher, task manager,
//! control center and utility shortcuts, rendered with the Crabby
//! UI engine (own platform/render/text/theme crates, no frameworks).
//!
//! Linux-first: apps from `.desktop` files, processes from `/proc`.
//! Honest placeholders: running-window list needs a WM protocol
//! (taskbar shows pinned + launched-this-session), sound control is
//! not wired to PipeWire/ALSA yet.
//!
//! Env hooks for screenshots/tests:
//!   CRABBY_SHELL_VIEW=launcher|tasks|control|utilities
//!   CRABBY_SHELL_RENDER=/path/out.ppm  (headless render, then exit)

use std::cell::RefCell;
use std::collections::HashMap;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crabby_shell::*;
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::{Theme, ThemeKind};

// ---------- text ----------
struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
}
impl Text {
    fn load() -> Self {
        let mut font = None;
        for p in [
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ] {
            if let Ok(b) = std::fs::read(p) {
                if let Ok(f) = Font::load(b) {
                    font = Some(f);
                    break;
                }
            }
        }
        Self {
            font,
            cache: RefCell::new(HashMap::new()),
        }
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
    }
    fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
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
    fn fit(&self, s: &str, size: f32, max: f32) -> String {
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

// ---------- shell state ----------
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Desktop,
    Launcher,
    Tasks,
    Control,
    Utilities,
}

struct Shell {
    theme: Theme,
    view: View,
    apps: Vec<DesktopApp>,
    query: String,
    selected: usize,
    procs: Vec<ProcInfo>,
    prev_ticks: HashMap<u32, u64>,
    cpu_pct: HashMap<u32, f32>,
    proc_selected: Option<u32>,
    launched: Vec<String>,
    status: String,
    last_refresh: Instant,
    hover: Point,
}

const PINNED: &[(&str, &str)] = &[
    ("Files", "crabbyfiles"),
    ("Terminal", "xterm"),
    ("Browser", "firefox"),
    ("Tasks", "@tasks"),
    ("Control", "@control"),
];
const UTILITIES: &[(&str, &str, &str)] = &[
    ("File Manager", "CrabbyFiles", "crabbyfiles"),
    ("Terminal", "xterm", "xterm"),
    ("Web Browser", "Firefox", "firefox"),
    ("Task Manager", "Processes, CPU, memory", "@tasks"),
    ("Control Center", "Theme, network, system", "@control"),
    ("App Launcher", "All installed apps", "@launcher"),
];

impl Shell {
    fn new(view: View) -> Self {
        let mut s = Self {
            theme: Theme::glass(),
            view,
            apps: discover_apps(),
            query: String::new(),
            selected: 0,
            procs: Vec::new(),
            prev_ticks: HashMap::new(),
            cpu_pct: HashMap::new(),
            proc_selected: None,
            launched: Vec::new(),
            status: String::new(),
            last_refresh: Instant::now() - Duration::from_secs(10),
            hover: Point::new(-100.0, -100.0),
        };
        s.refresh_procs();
        s
    }
    fn refresh_procs(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_refresh).as_secs_f32().max(0.1);
        let procs = list_processes();
        self.cpu_pct.clear();
        for p in &procs {
            if let Some(prev) = self.prev_ticks.get(&p.pid) {
                // USER_HZ=100 on Linux x86_64/arm64.
                let pct = (p.ticks.saturating_sub(*prev) as f32 / 100.0) / dt * 100.0;
                self.cpu_pct.insert(p.pid, pct);
            }
        }
        self.prev_ticks = procs.iter().map(|p| (p.pid, p.ticks)).collect();
        self.procs = procs;
        self.last_refresh = now;
    }
    fn launch(&mut self, name: &str, exec: &str) {
        match exec {
            "@tasks" => self.view = View::Tasks,
            "@control" => self.view = View::Control,
            "@launcher" => self.view = View::Launcher,
            _ => {
                let argv = exec_argv(exec);
                if argv.is_empty() {
                    return;
                }
                match Command::new(&argv[0]).args(&argv[1..]).spawn() {
                    Ok(_) => {
                        if !self.launched.iter().any(|n| n == name) {
                            self.launched.push(name.into());
                        }
                        self.status = format!("Launched {name}");
                        self.view = View::Desktop;
                    }
                    Err(e) => self.status = format!("Could not launch {name}: {e}"),
                }
            }
        }
    }
    fn kill_selected(&mut self) {
        if let Some(pid) = self.proc_selected {
            if pid <= 1 || pid == std::process::id() {
                self.status = "Refusing to kill that process".into();
                return;
            }
            let ok = Command::new("kill")
                .arg(pid.to_string())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            self.status = if ok {
                format!("Sent SIGTERM to {pid}")
            } else {
                format!("Kill {pid} failed (permission?)")
            };
            self.refresh_procs();
        }
    }
}

// ---------- layout ----------
const BAR_H: f32 = 56.0;
fn start_rect(h: f32) -> Rect {
    Rect::new(10.0, h - BAR_H + 8.0, 104.0, 40.0)
}
fn pinned_rect(i: usize, h: f32) -> Rect {
    Rect::new(126.0 + i as f32 * 92.0, h - BAR_H + 8.0, 84.0, 40.0)
}
fn panel_rect(w: f32, h: f32) -> Rect {
    let pw = (w * 0.72).clamp(520.0, 860.0);
    let ph = (h - BAR_H - 48.0).clamp(320.0, 620.0);
    Rect::new((w - pw) / 2.0, (h - BAR_H - ph) / 2.0, pw, ph)
}

fn now_clock() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Local offset via `date +%z` once per call is wasteful; cache in env
    // is overkill — parse /etc/localtime is out of scope, use TZ offset
    // from CRABBY_TZ_OFFSET_SECS or fall back to UTC and label honestly
    // in control center. Distro session sets it from the system.
    let off: i64 = std::env::var("CRABBY_TZ_OFFSET_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            Command::new("date")
                .arg("+%z")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| {
                    let s = s.trim();
                    let sign = if s.starts_with('-') { -1 } else { 1 };
                    let hh: i64 = s.get(1..3)?.parse().ok()?;
                    let mm: i64 = s.get(3..5)?.parse().ok()?;
                    Some(sign * (hh * 3600 + mm * 60))
                })
                .unwrap_or(0)
        });
    (format_clock(secs, off), format_date(secs, off))
}

fn draw(shell: &Shell, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let t = &shell.theme;
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    // Desktop: deep-sea gradient + brand mark + clock widget.
    p.rounded_rect_gradient(
        Rect::new(0.0, 0.0, w, h),
        0.0,
        Color::rgb(0x1e, 0x3a, 0x5f),
        Color::rgb(0x12, 0x22, 0x38),
    );
    p.circle(
        Point::new(w * 0.82, h * 0.24),
        150.0,
        Color::rgb(0xf0, 0x64, 0x23).with_alpha(36),
    );
    p.circle(
        Point::new(w * 0.14, h * 0.72),
        110.0,
        Color::rgb(0x4c, 0xc2, 0xff).with_alpha(28),
    );
    let (clock, date) = now_clock();
    text.draw(&mut p, &clock, 36.0, 92.0, 54.0, Color::WHITE);
    text.draw(
        &mut p,
        &date,
        38.0,
        122.0,
        18.0,
        Color::WHITE.with_alpha(190),
    );
    text.draw(
        &mut p,
        "Crabby Shell",
        38.0,
        152.0,
        16.0,
        Color::rgb(0xf0, 0x64, 0x23),
    );
    if !shell.status.is_empty() {
        text.draw(
            &mut p,
            &shell.status,
            38.0,
            h - BAR_H - 18.0,
            14.0,
            Color::WHITE.with_alpha(210),
        );
    }

    if shell.view != View::Desktop {
        draw_panel(shell, text, &mut p, w, h);
    }

    // Taskbar.
    let bar = Rect::new(0.0, h - BAR_H, w, BAR_H);
    p.glass_panel(bar, 0.0, Color::rgb(0x12, 0x22, 0x38).with_alpha(215), 6.0);
    p.line(
        Point::new(0.0, h - BAR_H),
        Point::new(w, h - BAR_H),
        1.0,
        Color::WHITE.with_alpha(50),
    );
    let sr = start_rect(h);
    let active = shell.view == View::Launcher;
    p.rounded_rect(
        sr,
        10.0,
        if active {
            Color::rgb(0xf0, 0x64, 0x23)
        } else {
            Color::WHITE.with_alpha(36)
        },
    );
    p.circle(
        Point::new(sr.x() + 22.0, sr.center().y),
        9.0,
        Color::rgb(0xf0, 0x64, 0x23),
    );
    p.circle(
        Point::new(sr.x() + 18.0, sr.center().y - 3.0),
        2.2,
        Color::WHITE,
    );
    p.circle(
        Point::new(sr.x() + 26.0, sr.center().y - 3.0),
        2.2,
        Color::WHITE,
    );
    text.draw(
        &mut p,
        "Start",
        sr.x() + 38.0,
        sr.center().y + 6.0,
        16.0,
        Color::WHITE,
    );
    for (i, (name, _)) in PINNED.iter().enumerate() {
        let r = pinned_rect(i, h);
        let running = shell.launched.iter().any(|n| n == name);
        let hov = r.contains(shell.hover);
        p.rounded_rect(r, 10.0, Color::WHITE.with_alpha(if hov { 52 } else { 26 }));
        text.draw(
            &mut p,
            name,
            r.center().x - text.width(name, 14.0) / 2.0,
            r.center().y + 5.0,
            14.0,
            Color::WHITE,
        );
        if running {
            p.rounded_rect(
                Rect::new(r.center().x - 12.0, r.bottom() - 5.0, 24.0, 3.0),
                1.5,
                Color::rgb(0xf0, 0x64, 0x23),
            );
        }
    }
    // Clock + date right.
    let cw = text.width(&clock, 17.0);
    text.draw(
        &mut p,
        &clock,
        w - cw - 20.0,
        h - BAR_H + 24.0,
        17.0,
        Color::WHITE,
    );
    let dw = text.width(&date, 12.0);
    text.draw(
        &mut p,
        &date,
        w - dw - 20.0,
        h - BAR_H + 43.0,
        12.0,
        Color::WHITE.with_alpha(180),
    );
    let _ = t;
}

fn panel_title(view: View) -> &'static str {
    match view {
        View::Launcher => "Apps",
        View::Tasks => "Task Manager",
        View::Control => "Control Center",
        View::Utilities => "Utilities",
        View::Desktop => "",
    }
}

fn draw_panel(shell: &Shell, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let r = panel_rect(w, h);
    p.shadow(
        r,
        16.0,
        Point::new(0.0, 10.0),
        24.0,
        Color::BLACK.with_alpha(120),
    );
    p.glass_panel(r, 16.0, Color::rgb(0x16, 0x2c, 0x47).with_alpha(238), 8.0);
    p.border(r, 16.0, 1.0, Color::WHITE.with_alpha(56));
    text.draw(
        p,
        panel_title(shell.view),
        r.x() + 24.0,
        r.y() + 42.0,
        24.0,
        Color::WHITE,
    );
    // View tabs.
    for (i, (label, _)) in [
        ("Apps", View::Launcher),
        ("Tasks", View::Tasks),
        ("Control", View::Control),
        ("Utilities", View::Utilities),
    ]
    .iter()
    .enumerate()
    {
        let tr = Rect::new(
            r.right() - 400.0 + i as f32 * 96.0,
            r.y() + 16.0,
            88.0,
            34.0,
        );
        let on = panel_title(shell.view)
            == panel_title([View::Launcher, View::Tasks, View::Control, View::Utilities][i]);
        p.rounded_rect(
            tr,
            9.0,
            if on {
                Color::rgb(0xf0, 0x64, 0x23)
            } else {
                Color::WHITE.with_alpha(30)
            },
        );
        text.draw(
            p,
            label,
            tr.center().x - text.width(label, 14.0) / 2.0,
            tr.center().y + 5.0,
            14.0,
            Color::WHITE,
        );
    }
    let body = Rect::new(
        r.x() + 24.0,
        r.y() + 64.0,
        r.width() - 48.0,
        r.height() - 88.0,
    );
    match shell.view {
        View::Launcher => {
            let search = Rect::new(body.x(), body.y(), body.width(), 42.0);
            p.rounded_rect(search, 10.0, Color::WHITE.with_alpha(28));
            let q = if shell.query.is_empty() {
                "Search apps…"
            } else {
                &shell.query
            };
            text.draw(
                p,
                q,
                search.x() + 16.0,
                search.center().y + 6.0,
                16.0,
                if shell.query.is_empty() {
                    Color::WHITE.with_alpha(140)
                } else {
                    Color::WHITE
                },
            );
            let apps = filter_apps(&shell.apps, &shell.query);
            let cols = 4usize;
            let cw = body.width() / cols as f32;
            for (i, app) in apps.iter().take(cols * 6).enumerate() {
                let cell = Rect::new(
                    body.x() + (i % cols) as f32 * cw + 4.0,
                    body.y() + 58.0 + (i / cols) as f32 * 76.0,
                    cw - 8.0,
                    68.0,
                );
                let sel = i == shell.selected;
                p.rounded_rect(
                    cell,
                    12.0,
                    Color::WHITE.with_alpha(if sel {
                        64
                    } else if cell.contains(shell.hover) {
                        42
                    } else {
                        18
                    }),
                );
                p.circle(
                    Point::new(cell.center().x, cell.y() + 24.0),
                    14.0,
                    Color::rgb(0xf0, 0x64, 0x23).with_alpha(210),
                );
                let label = text.fit(&app.name, 13.0, cell.width() - 12.0);
                text.draw(
                    p,
                    &label,
                    cell.center().x - text.width(&label, 13.0) / 2.0,
                    cell.y() + 56.0,
                    13.0,
                    Color::WHITE,
                );
            }
            if apps.is_empty() {
                text.draw(
                    p,
                    "No apps found. Install .desktop apps or clear search.",
                    body.x(),
                    body.y() + 96.0,
                    15.0,
                    Color::WHITE.with_alpha(180),
                );
            } else {
                text.draw(
                    p,
                    &format!("{} apps · Enter launches · Esc closes", apps.len()),
                    body.x(),
                    r.bottom() - 14.0,
                    12.0,
                    Color::WHITE.with_alpha(150),
                );
            }
        }
        View::Tasks => {
            let info = sys_info();
            let used = info.mem_total_kb.saturating_sub(info.mem_avail_kb);
            text.draw(
                p,
                &format!(
                    "Memory {} / {}   ·   {} CPUs   ·   load {:.2}   ·   {} processes",
                    human_kb(used),
                    human_kb(info.mem_total_kb),
                    info.cpu_count,
                    info.load1,
                    shell.procs.len()
                ),
                body.x(),
                body.y() + 18.0,
                15.0,
                Color::WHITE.with_alpha(220),
            );
            // Memory bar.
            let frac = if info.mem_total_kb > 0 {
                used as f32 / info.mem_total_kb as f32
            } else {
                0.0
            };
            p.rounded_rect(
                Rect::new(body.x(), body.y() + 28.0, body.width(), 8.0),
                4.0,
                Color::WHITE.with_alpha(36),
            );
            p.rounded_rect(
                Rect::new(body.x(), body.y() + 28.0, body.width() * frac, 8.0),
                4.0,
                Color::rgb(0xf0, 0x64, 0x23),
            );
            text.draw(
                p,
                "Process",
                body.x() + 8.0,
                body.y() + 62.0,
                13.0,
                Color::WHITE.with_alpha(160),
            );
            text.draw(
                p,
                "PID",
                body.right() - 300.0,
                body.y() + 62.0,
                13.0,
                Color::WHITE.with_alpha(160),
            );
            text.draw(
                p,
                "CPU %",
                body.right() - 220.0,
                body.y() + 62.0,
                13.0,
                Color::WHITE.with_alpha(160),
            );
            text.draw(
                p,
                "Memory",
                body.right() - 120.0,
                body.y() + 62.0,
                13.0,
                Color::WHITE.with_alpha(160),
            );
            for (i, pr) in shell.procs.iter().take(14).enumerate() {
                let row = Rect::new(
                    body.x(),
                    body.y() + 72.0 + i as f32 * 30.0,
                    body.width(),
                    28.0,
                );
                if shell.proc_selected == Some(pr.pid) {
                    p.rounded_rect(row, 7.0, Color::rgb(0xf0, 0x64, 0x23).with_alpha(90));
                } else if row.contains(shell.hover) {
                    p.rounded_rect(row, 7.0, Color::WHITE.with_alpha(28));
                }
                text.draw(
                    p,
                    &text.fit(&pr.name, 14.0, 320.0),
                    row.x() + 8.0,
                    row.center().y + 5.0,
                    14.0,
                    Color::WHITE,
                );
                text.draw(
                    p,
                    &pr.pid.to_string(),
                    body.right() - 300.0,
                    row.center().y + 5.0,
                    14.0,
                    Color::WHITE.with_alpha(200),
                );
                text.draw(
                    p,
                    &format!("{:.1}", shell.cpu_pct.get(&pr.pid).copied().unwrap_or(0.0)),
                    body.right() - 220.0,
                    row.center().y + 5.0,
                    14.0,
                    Color::WHITE.with_alpha(200),
                );
                text.draw(
                    p,
                    &human_kb(pr.rss_kb),
                    body.right() - 120.0,
                    row.center().y + 5.0,
                    14.0,
                    Color::WHITE.with_alpha(200),
                );
            }
            let kr = Rect::new(body.right() - 150.0, r.bottom() - 52.0, 150.0, 36.0);
            p.rounded_rect(
                kr,
                9.0,
                Color::rgb(0xdc, 0x26, 0x26).with_alpha(if shell.proc_selected.is_some() {
                    255
                } else {
                    110
                }),
            );
            text.draw(
                p,
                "End task",
                kr.center().x - text.width("End task", 14.0) / 2.0,
                kr.center().y + 5.0,
                14.0,
                Color::WHITE,
            );
            text.draw(
                p,
                "Select a process, then End task (SIGTERM). Refreshes every 2s.",
                body.x(),
                r.bottom() - 28.0,
                12.0,
                Color::WHITE.with_alpha(150),
            );
        }
        View::Control => {
            let info = sys_info();
            let mut y = body.y() + 24.0;
            let line = |p: &mut Painter, k: &str, v: &str, y: &mut f32| {
                text.draw(p, k, body.x(), *y, 15.0, Color::WHITE.with_alpha(170));
                text.draw(
                    p,
                    &text.fit(v, 15.0, body.width() - 220.0),
                    body.x() + 200.0,
                    *y,
                    15.0,
                    Color::WHITE,
                );
                *y += 34.0;
            };
            line(p, "Device", &hostname(), &mut y);
            line(
                p,
                "Theme",
                match shell.theme.kind {
                    ThemeKind::Light => "Light",
                    ThemeKind::Dark => "Dark",
                    ThemeKind::Glass => "Glass",
                },
                &mut y,
            );
            for (i, label) in ["Light", "Dark", "Glass"].iter().enumerate() {
                let br = Rect::new(body.x() + 200.0 + i as f32 * 104.0, y - 26.0, 94.0, 34.0);
                p.rounded_rect(br, 9.0, Color::WHITE.with_alpha(34));
                text.draw(
                    p,
                    label,
                    br.center().x - text.width(label, 14.0) / 2.0,
                    br.center().y + 5.0,
                    14.0,
                    Color::WHITE,
                );
            }
            y += 18.0;
            let nets = net_interfaces();
            let net = if nets.is_empty() {
                "No network interfaces found".into()
            } else {
                nets.iter()
                    .map(|(n, s)| format!("{n} ({s})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            line(p, "Network", &net, &mut y);
            line(
                p,
                "Sound",
                "Not wired yet — PipeWire/ALSA control is planned",
                &mut y,
            );
            line(
                p,
                "Memory",
                &format!(
                    "{} available of {}",
                    human_kb(info.mem_avail_kb),
                    human_kb(info.mem_total_kb)
                ),
                &mut y,
            );
            line(
                p,
                "Processors",
                &format!("{} · load {:.2}", info.cpu_count, info.load1),
                &mut y,
            );
            line(p, "Apps installed", &shell.apps.len().to_string(), &mut y);
            line(
                p,
                "Session",
                "Crabby Shell v1 · Linux · X11 (Openbox WM underneath)",
                &mut y,
            );
        }
        View::Utilities => {
            for (i, (name, desc, _)) in UTILITIES.iter().enumerate() {
                let cell = Rect::new(
                    body.x() + (i % 3) as f32 * (body.width() / 3.0) + 4.0,
                    body.y() + (i / 3) as f32 * 120.0,
                    body.width() / 3.0 - 8.0,
                    108.0,
                );
                p.rounded_rect(
                    cell,
                    14.0,
                    Color::WHITE.with_alpha(if cell.contains(shell.hover) { 48 } else { 22 }),
                );
                p.circle(
                    Point::new(cell.x() + 34.0, cell.y() + 36.0),
                    16.0,
                    Color::rgb(0xf0, 0x64, 0x23).with_alpha(215),
                );
                text.draw(
                    p,
                    name,
                    cell.x() + 20.0,
                    cell.y() + 76.0,
                    16.0,
                    Color::WHITE,
                );
                text.draw(
                    p,
                    &text.fit(desc, 13.0, cell.width() - 32.0),
                    cell.x() + 20.0,
                    cell.y() + 96.0,
                    13.0,
                    Color::WHITE.with_alpha(170),
                );
            }
        }
        View::Desktop => {}
    }
}

fn click(shell: &mut Shell, x: f32, y: f32, w: f32, h: f32) {
    let pt = Point::new(x, y);
    if start_rect(h).contains(pt) {
        shell.view = if shell.view == View::Launcher {
            View::Desktop
        } else {
            View::Launcher
        };
        return;
    }
    for (i, (name, exec)) in PINNED.iter().enumerate() {
        if pinned_rect(i, h).contains(pt) {
            shell.launch(name, exec);
            return;
        }
    }
    if shell.view == View::Desktop {
        return;
    }
    let r = panel_rect(w, h);
    if !r.contains(pt) {
        shell.view = View::Desktop;
        return;
    }
    for (i, view) in [View::Launcher, View::Tasks, View::Control, View::Utilities]
        .iter()
        .enumerate()
    {
        let tr = Rect::new(
            r.right() - 400.0 + i as f32 * 96.0,
            r.y() + 16.0,
            88.0,
            34.0,
        );
        if tr.contains(pt) {
            shell.view = *view;
            if *view == View::Tasks {
                shell.refresh_procs();
            }
            return;
        }
    }
    let body = Rect::new(
        r.x() + 24.0,
        r.y() + 64.0,
        r.width() - 48.0,
        r.height() - 88.0,
    );
    match shell.view {
        View::Launcher => {
            let apps: Vec<DesktopApp> = filter_apps(&shell.apps, &shell.query)
                .into_iter()
                .cloned()
                .collect();
            let cols = 4usize;
            let cw = body.width() / cols as f32;
            for (i, app) in apps.iter().take(cols * 6).enumerate() {
                let cell = Rect::new(
                    body.x() + (i % cols) as f32 * cw + 4.0,
                    body.y() + 58.0 + (i / cols) as f32 * 76.0,
                    cw - 8.0,
                    68.0,
                );
                if cell.contains(pt) {
                    shell.selected = i;
                    let (n, e) = (app.name.clone(), app.exec.clone());
                    shell.launch(&n, &e);
                    return;
                }
            }
        }
        View::Tasks => {
            let kr = Rect::new(body.right() - 150.0, r.bottom() - 52.0, 150.0, 36.0);
            if kr.contains(pt) {
                shell.kill_selected();
                return;
            }
            for (i, pr) in shell.procs.iter().take(14).enumerate() {
                let row = Rect::new(
                    body.x(),
                    body.y() + 72.0 + i as f32 * 30.0,
                    body.width(),
                    28.0,
                );
                if row.contains(pt) {
                    shell.proc_selected = Some(pr.pid);
                    return;
                }
            }
        }
        View::Control => {
            // Theme buttons row (mirrors draw offsets).
            let y = body.y() + 24.0 + 34.0 + 8.0;
            for (i, kind) in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass]
                .iter()
                .enumerate()
            {
                let br = Rect::new(body.x() + 200.0 + i as f32 * 104.0, y - 26.0, 94.0, 34.0);
                if br.contains(pt) {
                    shell.theme = match kind {
                        ThemeKind::Light => Theme::light(),
                        ThemeKind::Dark => Theme::dark(),
                        ThemeKind::Glass => Theme::glass(),
                    };
                    shell.status = "Theme changed (applies to shell chrome)".into();
                    return;
                }
            }
        }
        View::Utilities => {
            for (i, (name, _, exec)) in UTILITIES.iter().enumerate() {
                let cell = Rect::new(
                    body.x() + (i % 3) as f32 * (body.width() / 3.0) + 4.0,
                    body.y() + (i / 3) as f32 * 120.0,
                    body.width() / 3.0 - 8.0,
                    108.0,
                );
                if cell.contains(pt) {
                    shell.launch(name, exec);
                    return;
                }
            }
        }
        View::Desktop => {}
    }
}

fn main() {
    let view = match std::env::var("CRABBY_SHELL_VIEW").as_deref() {
        Ok("launcher") => View::Launcher,
        Ok("tasks") => View::Tasks,
        Ok("control") => View::Control,
        Ok("utilities") => View::Utilities,
        _ => View::Desktop,
    };
    let mut shell = Shell::new(view);
    let text = Text::load();

    if let Ok(path) = std::env::var("CRABBY_SHELL_RENDER") {
        let (w, h) = (1280u32, 800u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&shell, &text, &mut fb, w as f32, h as f32, 1.0);
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for px in fb.pixels() {
            ppm.extend_from_slice(&[
                ((px >> 16) & 0xff) as u8,
                ((px >> 8) & 0xff) as u8,
                (px & 0xff) as u8,
            ]);
        }
        std::fs::write(&path, ppm).expect("write render");
        println!("rendered {path}");
        return;
    }

    let config = WindowConfig {
        title: "Crabby Shell".into(),
        width: 1280,
        height: 800,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-shell: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    loop {
        let mut dirty = true;
        match window.next_event(Duration::from_millis(500)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
            }
            Some(Event::MouseMove { x, y, .. }) => shell.hover = Point::new(x as f32, y as f32),
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => click(&mut shell, x as f32, y as f32, w as f32, h as f32),
            Some(Event::Text(s)) => {
                if shell.view == View::Launcher {
                    shell.query.push_str(&s);
                    shell.selected = 0;
                }
            }
            Some(Event::Key {
                key, pressed: true, ..
            }) => match key {
                Key::Escape => shell.view = View::Desktop,
                Key::Backspace if shell.view == View::Launcher => {
                    shell.query.pop();
                    shell.selected = 0;
                }
                Key::Enter if shell.view == View::Launcher => {
                    let apps: Vec<DesktopApp> = filter_apps(&shell.apps, &shell.query)
                        .into_iter()
                        .cloned()
                        .collect();
                    if let Some(app) = apps.get(shell.selected) {
                        let (n, e) = (app.name.clone(), app.exec.clone());
                        shell.launch(&n, &e);
                    }
                }
                Key::Down if shell.view == View::Launcher => shell.selected += 4,
                Key::Right if shell.view == View::Launcher => shell.selected += 1,
                Key::Left if shell.view == View::Launcher => {
                    shell.selected = shell.selected.saturating_sub(1)
                }
                Key::Up if shell.view == View::Launcher => {
                    shell.selected = shell.selected.saturating_sub(4)
                }
                _ => dirty = false,
            },
            _ => {}
        }
        if shell.view == View::Tasks && shell.last_refresh.elapsed() > Duration::from_secs(2) {
            shell.refresh_procs();
            dirty = true;
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&shell, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
        }
    }
}

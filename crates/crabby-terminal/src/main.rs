//! Crabby Terminal — standalone tabbed terminal on the Crabby UI
//! engine (own platform/render/text/theme crates, no frameworks).
//!
//! Tabs run PowerShell or bash on a real PTY (forkpty on Linux/
//! macOS, ConPTY on Windows) through the shared VT grid/parser.
//! A profile that is not installed opens an explanatory tab rather
//! than silently substituting another shell.
//!
//! Usage: crabby-terminal [--profile powershell|bash] [--cwd DIR]
//! Keys: Ctrl+Shift+T new tab · Ctrl+Shift+W close tab ·
//!       Ctrl+Tab / Ctrl+Shift+Tab cycle · Alt+1..9 jump ·
//!       Shift+PageUp/Down scrollback · wheel scrolls.
//! QA hooks: CRABBY_TERMINAL_RENDER=/path/out.ppm renders headless;
//! CRABBY_TERMINAL_THEME=light|dark|glass picks the chrome theme
//! and exits; CRABBY_TERMINAL_DEMO=1 first opens bash + PowerShell
//! tabs and runs a demo command in the active one.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crabby_suite_ui::chrome as suite;
use crabby_terminal::profiles::{resolve_current, Os, ProfileKind};
use crabby_terminal::session::TabSession;
use crabby_terminal::tabs::TabSet;
use crabby_terminal::{CELL_H, FONT_SIZE};
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::{Theme, ThemeKind};

// ---------- text (same pattern as crabby-shell / the explorer) ----------
struct Text {
    font: Option<Font>,
    mono: Option<Font>,
    cache: RefCell<HashMap<(char, u32, bool), AlphaBitmap>>,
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
            mono: crabby_text::load_mono_font(),
            cache: RefCell::new(HashMap::new()),
        }
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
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
    fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let Some(font) = &self.font else { return };
        let k = p.scale();
        let mut pen = x;
        for ch in s.chars() {
            let adv = font.advance(font.glyph_id(ch)) * size / font.units_per_em() as f32;
            self.glyph(p, font, ch, pen, baseline, size, color, false);
            pen += adv;
        }
        let _ = k;
    }
    fn mono_cell_w(&self, size: f32) -> f32 {
        self.mono
            .as_ref()
            .or(self.font.as_ref())
            .map(|f| f.advance(f.glyph_id('M')) * size / f.units_per_em() as f32)
            .unwrap_or(size * 0.6)
            .max(4.0)
    }
    fn draw_mono(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let Some(font) = self.mono.as_ref().or(self.font.as_ref()) else {
            return;
        };
        let cell = self.mono_cell_w(size);
        let mut pen = x;
        for ch in s.chars() {
            self.glyph(p, font, ch, pen, baseline, size, color, true);
            pen += cell;
        }
    }
    fn glyph(
        &self,
        p: &mut Painter,
        font: &Font,
        ch: char,
        x: f32,
        baseline: f32,
        size: f32,
        color: Color,
        mono: bool,
    ) {
        let k = p.scale();
        let ds = size * k;
        let key = (ch, (ds * 16.0).round() as u32, mono);
        let mut cache = self.cache.borrow_mut();
        if !cache.contains_key(&key) {
            cache.insert(key, font.rasterize(font.glyph_id(ch), ds));
        }
        let bmp = &cache[&key];
        p.glyph_at(
            bmp,
            x + bmp.left as f32 / k,
            baseline - bmp.top as f32 / k,
            color,
        );
    }
}

// ---------- app ----------
/// Density-scaled (was const 46.0 at 100%).
fn tab_bar_h() -> f32 {
    46.0 / 38.0 * crabby_suite_ui::density_metrics().tab_h
}
/// Density-scaled (was const 28.0 at 100%).
fn status_h() -> f32 {
    28.0 / 32.0 * crabby_suite_ui::density_metrics().status_h
}
const BODY_BG: Color = Color::rgb(13, 17, 23);
const ACCENT: Color = Color::rgb(0xf0, 0x64, 0x23);

struct App {
    theme: Theme,
    tabs: TabSet<TabSession>,
    cwd: PathBuf,
    hover: Point,
    blink_on: bool,
    last_blink: Instant,
}

impl App {
    fn new(cwd: PathBuf, initial: ProfileKind) -> Self {
        let mut app = Self {
            theme: suite::theme_for(match std::env::var("CRABBY_TERMINAL_THEME").as_deref() {
                Ok("light") => ThemeKind::Light,
                Ok("glass") => ThemeKind::Glass,
                _ => ThemeKind::Dark,
            }),
            tabs: TabSet::new(),
            cwd,
            hover: Point::new(-100.0, -100.0),
            blink_on: true,
            last_blink: Instant::now(),
        };
        app.open_tab(initial, 100, 30);
        app
    }
    fn open_tab(&mut self, kind: ProfileKind, cols: usize, rows: usize) {
        let tab = TabSession::spawn(kind, resolve_current(kind), &self.cwd, cols, rows);
        self.tabs.push(tab);
    }
    /// Close a tab; returns false when the last tab closed (quit).
    fn close_tab(&mut self, index: usize) -> bool {
        self.tabs.close(index);
        !self.tabs.is_empty()
    }
    fn poll_all(&mut self, cols: usize, rows: usize) -> bool {
        let mut dirty = false;
        // Only the active tab tracks window geometry; background
        // tabs keep draining so long-running output is not lost.
        let active = self.tabs.active_index();
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i == active {
                dirty |= tab.poll(cols, rows);
            } else {
                // Drain at its last size so output is not lost.
                let (c, r) = (tab.cols(), tab.rows());
                tab.poll(c, r);
            }
        }
        if self.last_blink.elapsed() > Duration::from_millis(530) {
            self.last_blink = Instant::now();
            self.blink_on = !self.blink_on;
            dirty = true;
        }
        dirty
    }
}

// ---------- layout ----------
fn tab_width(w: f32, count: usize) -> f32 {
    let avail = (w - 360.0).max(200.0);
    (avail / count.max(1) as f32).clamp(120.0, 220.0)
}
fn tab_rect(i: usize, w: f32, count: usize) -> Rect {
    Rect::new(
        10.0 + i as f32 * (tab_width(w, count) + 6.0),
        8.0,
        tab_width(w, count),
        32.0,
    )
}
fn tab_close_rect(i: usize, w: f32, count: usize) -> Rect {
    let r = tab_rect(i, w, count);
    Rect::new(r.right() - 28.0, r.y() + 6.0, 20.0, 20.0)
}
fn new_tab_rect(w: f32, count: usize) -> Rect {
    let x = 10.0 + count as f32 * (tab_width(w, count) + 6.0) + 2.0;
    Rect::new(x, 8.0, 34.0, 32.0)
}
fn profile_rect(i: usize, w: f32) -> Rect {
    // Right-aligned PowerShell / bash launchers.
    Rect::new(w - 252.0 + i as f32 * 122.0, 8.0, 114.0, 32.0)
}
fn grid_size(text: &Text, w: f32, h: f32) -> (usize, usize) {
    let cell_w = text.mono_cell_w(FONT_SIZE);
    let cols = (((w - 24.0) / cell_w).floor() as usize).max(10);
    let rows = (((h - tab_bar_h() - status_h() - 12.0) / CELL_H).floor() as usize).max(3);
    (cols, rows)
}

fn draw(app: &App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let t = &app.theme;
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    p.fill_rect(Rect::new(0.0, 0.0, w, h), BODY_BG);
    // Tab bar: navy chrome in every theme.
    suite::panel_gradient(
        &mut p,
        Rect::new(0.0, 0.0, w, tab_bar_h()),
        suite::palette(t.kind).chrome_top,
        suite::palette(t.kind).chrome_bottom,
        t.is_glass(),
    );
    p.fill_rect(
        Rect::new(0.0, tab_bar_h() - 1.0, w, 1.0),
        suite::palette(t.kind).accent,
    );
    let count = app.tabs.len();
    for (i, tab) in app.tabs.iter().enumerate() {
        let r = tab_rect(i, w, count);
        let active = i == app.tabs.active_index();
        let hov = r.contains(app.hover);
        if active {
            p.rounded_rect(r, 8.0, BODY_BG);
        } else {
            p.rounded_rect(r, 8.0, Color::WHITE.with_alpha(if hov { 52 } else { 26 }));
        }
        if active {
            p.fill_rect(
                Rect::new(r.x() + 10.0, r.bottom() - 3.0, r.width() - 20.0, 3.0),
                ACCENT,
            );
        }
        // Profile dot: orange PowerShell, green bash; hollow when exited.
        let dot = match tab.kind {
            ProfileKind::PowerShell => ACCENT,
            ProfileKind::Bash => Color::rgb(0x3f, 0xb9, 0x50),
        };
        if tab.exited {
            p.circle_border(
                Point::new(r.x() + 16.0, r.center().y),
                5.0,
                1.5,
                dot.with_alpha(140),
            );
        } else {
            p.circle(Point::new(r.x() + 16.0, r.center().y), 5.0, dot);
        }
        let label = text.fit(&tab.title(), 13.5, r.width() - 62.0);
        text.draw(
            &mut p,
            &label,
            r.x() + 28.0,
            r.center().y + 5.0,
            13.5,
            if active {
                Color::rgb(0xe6, 0xed, 0xf3)
            } else {
                Color::rgb(0xc9, 0xd6, 0xe6)
            },
        );
        let cr = tab_close_rect(i, w, count);
        if cr.contains(app.hover) {
            p.rounded_rect(cr, 5.0, t.surface_hover);
        }
        text.draw(
            &mut p,
            "×",
            cr.center().x - 4.0,
            cr.center().y + 5.0,
            15.0,
            Color::rgb(0x9d, 0xb0, 0xc6),
        );
    }
    // New-tab (+ = default profile) and profile launchers.
    let nr = new_tab_rect(w, count);
    if nr.right() < w - 262.0 {
        suite::button_surface(
            &mut p,
            nr,
            suite::Btn::Normal,
            &suite::palette(t.kind),
            suite::BtnState {
                hover: nr.contains(app.hover),
                ..Default::default()
            },
        );
        text.draw(
            &mut p,
            "+",
            nr.center().x - 5.0,
            nr.center().y + 6.0,
            18.0,
            t.text,
        );
    }
    for (i, kind) in ProfileKind::all().iter().enumerate() {
        let r = profile_rect(i, w);
        let installed = resolve_current(*kind).is_some();
        let style = if installed {
            suite::Btn::Normal
        } else {
            suite::Btn::Disabled
        };
        suite::button_surface(
            &mut p,
            r,
            style,
            &suite::palette(t.kind),
            suite::BtnState {
                hover: r.contains(app.hover) && installed,
                ..Default::default()
            },
        );
        let label = format!("+ {}", kind.label());
        let color = if installed {
            t.text
        } else {
            Color::rgb(0xb9, 0xc7, 0xda)
        };
        text.draw(
            &mut p,
            &label,
            r.center().x - text.width(&label, 13.5) / 2.0,
            r.center().y + 5.0,
            13.5,
            color,
        );
    }
    // Active grid.
    if let Some(tab) = app.tabs.active() {
        let cell_w = text.mono_cell_w(FONT_SIZE);
        let origin_x = 12.0;
        let origin_y = tab_bar_h() + 6.0;
        p.push_clip(Rect::new(0.0, tab_bar_h(), w, h - tab_bar_h() - status_h()));
        for row in 0..tab.rows() {
            let Some(line) = tab.visible_line(tab.scroll_offset, row) else {
                continue;
            };
            let y = origin_y + row as f32 * CELL_H;
            for (col, cell) in line.iter().enumerate() {
                let x = origin_x + col as f32 * cell_w;
                if x > w - 12.0 {
                    break;
                }
                if cell.bg.a != 0 {
                    p.fill_rect(Rect::new(x, y, cell_w + 0.5, CELL_H), cell.bg);
                }
                if cell.ch != ' ' {
                    let mut buf = [0u8; 4];
                    let s = cell.ch.encode_utf8(&mut buf);
                    text.draw_mono(&mut p, s, x, y + CELL_H - 4.0, FONT_SIZE, cell.fg);
                    if cell.bold {
                        text.draw_mono(&mut p, s, x + 0.7, y + CELL_H - 4.0, FONT_SIZE, cell.fg);
                    }
                }
            }
        }
        if app.blink_on && tab.scroll_offset == 0 && tab.cursor().2 && !tab.exited {
            let x = origin_x + tab.cursor().0 as f32 * cell_w;
            let y = origin_y + tab.cursor().1 as f32 * CELL_H;
            p.fill_rect(
                Rect::new(x, y, cell_w, CELL_H),
                Color::rgba(214, 222, 235, 200),
            );
            if let Some(cell) = tab
                .visible_line(0, tab.cursor().1)
                .and_then(|l| l.get(tab.cursor().0).copied())
            {
                if cell.ch != ' ' {
                    let mut buf = [0u8; 4];
                    text.draw_mono(
                        &mut p,
                        cell.ch.encode_utf8(&mut buf),
                        x,
                        y + CELL_H - 4.0,
                        FONT_SIZE,
                        BODY_BG,
                    );
                }
            }
        }
        p.pop_clip();
        // Scrollbar + scrollback badge.
        let total = tab.scrollback_len() + tab.rows();
        if total > tab.rows() {
            let track_h = h - tab_bar_h() - status_h() - 12.0;
            let thumb_h = (track_h * tab.rows() as f32 / total as f32).max(24.0);
            let frac = 1.0 - tab.scroll_offset as f32 / tab.scrollback_len().max(1) as f32;
            let thumb_y = tab_bar_h() + 6.0 + (track_h - thumb_h) * frac;
            p.rounded_rect(
                Rect::new(w - 8.0, thumb_y, 4.0, thumb_h),
                2.0,
                Color::rgba(171, 178, 191, 130),
            );
        }
        if tab.scroll_offset > 0 {
            let label = format!(
                "{} lines back — Shift+PageDown to return",
                tab.scroll_offset
            );
            let tw = text.width(&label, 11.5);
            p.rounded_rect(
                Rect::new(w - tw - 36.0, tab_bar_h() + 8.0, tw + 20.0, 22.0),
                6.0,
                t.surface_selected,
            );
            text.draw(
                &mut p,
                &label,
                w - tw - 26.0,
                tab_bar_h() + 23.0,
                11.5,
                t.text,
            );
        }
        // Status bar: navy chrome.
        suite::panel_gradient(
            &mut p,
            Rect::new(0.0, h - status_h(), w, status_h()),
            suite::palette(t.kind).chrome_top,
            suite::palette(t.kind).chrome_bottom,
            t.is_glass(),
        );
        p.fill_rect(
            Rect::new(0.0, h - status_h(), w, 1.0),
            suite::palette(t.kind).accent,
        );
        let status = text.fit(&tab.status, 12.0, (w - 430.0).max(80.0));
        text.draw(
            &mut p,
            &status,
            12.0,
            h - 9.0,
            12.0,
            Color::rgb(0xc9, 0xd6, 0xe6),
        );
        let right = format!(
            "{}×{} · Ctrl+Shift+T new · Ctrl+Shift+W close · Ctrl+Tab cycle",
            tab.cols(),
            tab.rows()
        );
        let rw = text.width(&right, 12.0);
        text.draw(
            &mut p,
            &right,
            w - rw - 18.0,
            h - 9.0,
            12.0,
            Color::rgb(0x9d, 0xb0, 0xc6),
        );
    }
}

fn click(app: &mut App, x: f32, y: f32, w: f32, cols: usize, rows: usize) -> bool {
    let pt = Point::new(x, y);
    let count = app.tabs.len();
    for i in 0..count {
        if tab_close_rect(i, w, count).contains(pt) {
            return app.close_tab(i);
        }
        if tab_rect(i, w, count).contains(pt) {
            app.tabs.activate(i);
            return true;
        }
    }
    if new_tab_rect(w, count).contains(pt) {
        app.open_tab(ProfileKind::default_for(Os::current()), cols, rows);
        return true;
    }
    for (i, kind) in ProfileKind::all().iter().enumerate() {
        if profile_rect(i, w).contains(pt) {
            app.open_tab(*kind, cols, rows);
            return true;
        }
    }
    true
}

fn parse_args() -> (ProfileKind, PathBuf) {
    let mut profile = ProfileKind::default_for(Os::current());
    let mut cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "Crabby Terminal — tabbed PowerShell/bash on the Crabby engine\n\
                     Usage: crabby-terminal [--profile powershell|bash] [--cwd DIR]"
                );
                std::process::exit(0);
            }
            "--profile" => {
                if let Some(v) = args.next() {
                    profile = ProfileKind::parse(&v).unwrap_or(profile);
                }
            }
            "--cwd" => {
                if let Some(v) = args.next() {
                    cwd = PathBuf::from(v);
                }
            }
            other if !other.starts_with('-') => cwd = PathBuf::from(other),
            _ => {}
        }
    }
    if !cwd.is_dir() {
        cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    }
    (profile, cwd)
}

fn main() {
    let (profile, cwd) = parse_args();
    let text = Text::load();
    let (w0, h0) = (1100u32, 700u32);
    let (cols, rows) = grid_size(&text, w0 as f32, h0 as f32);
    let mut app = App::new(cwd, profile);
    app.poll_all(cols, rows);

    if std::env::var_os("CRABBY_TERMINAL_DEMO").is_some() {
        // Screenshot QA: both profiles as tabs, real command output
        // in the active (default-profile) tab.
        let other = match profile {
            ProfileKind::PowerShell => ProfileKind::Bash,
            ProfileKind::Bash => ProfileKind::PowerShell,
        };
        app.open_tab(other, cols, rows);
        app.tabs.activate(0);
        // Let the shell print its prompt before typing, or the echo
        // interleaves with startup output.
        let warm = Instant::now() + Duration::from_millis(700);
        while Instant::now() < warm {
            app.poll_all(cols, rows);
            std::thread::sleep(Duration::from_millis(30));
        }
        if let Some(tab) = app.tabs.active_mut() {
            match tab.kind {
                ProfileKind::Bash => tab.send_text(
                    "clear; printf '\\033[1;32mCrabby Terminal\\033[0m - standalone, own engine, real PTY\\n'; pwd; ls -1 | head -6\r",
                ),
                ProfileKind::PowerShell => tab.send_text(
                    "Write-Host 'Crabby Terminal — standalone, own engine, real PTY' -ForegroundColor Green; Get-Location; Get-ChildItem | Select-Object -First 6 Name\r",
                ),
            }
        }
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            app.poll_all(cols, rows);
            std::thread::sleep(Duration::from_millis(30));
        }
        app.blink_on = true;
    }

    if let Ok(path) = std::env::var("CRABBY_TERMINAL_RENDER") {
        let (w, h) = (1280u32, 800u32);
        let (cols, rows) = grid_size(&text, w as f32, h as f32);
        app.poll_all(cols, rows);
        let mut fb = Framebuffer::new(w, h);
        draw(&app, &text, &mut fb, w as f32, h as f32, 1.0);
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
        title: "Crabby Terminal".into(),
        width: w0,
        height: h0,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-terminal: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    loop {
        let (cols, rows) = grid_size(&text, w as f32, h as f32);
        let mut dirty = app.poll_all(cols, rows);
        match window.next_event(Duration::from_millis(50)) {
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
                if !click(&mut app, x as f32, y as f32, w as f32, cols, rows) {
                    break;
                }
                dirty = true;
            }
            Some(Event::Wheel { delta_y, .. }) => {
                if let Some(tab) = app.tabs.active_mut() {
                    tab.scroll_by(delta_y.round() as isize);
                }
                dirty = true;
            }
            Some(Event::Text(s)) => {
                if let Some(tab) = app.tabs.active_mut() {
                    tab.send_text(&s);
                }
                dirty = true;
            }
            Some(Event::Key {
                key,
                pressed: true,
                modifiers,
            }) => {
                let shortcut = modifiers.ctrl && modifiers.shift;
                match key {
                    Key::Char(c) if shortcut && c.eq_ignore_ascii_case(&'t') => {
                        app.open_tab(ProfileKind::default_for(Os::current()), cols, rows);
                    }
                    Key::Char(c) if shortcut && c.eq_ignore_ascii_case(&'w') => {
                        if !app.close_tab(app.tabs.active_index()) {
                            break;
                        }
                    }
                    Key::Tab if modifiers.ctrl => {
                        app.tabs.cycle(if modifiers.shift { -1 } else { 1 });
                    }
                    Key::Char(c) if modifiers.alt && c.is_ascii_digit() && c != '0' => {
                        app.tabs.activate(c as usize - '1' as usize);
                    }
                    _ => {
                        if let Some(tab) = app.tabs.active_mut() {
                            tab.send_key(key, modifiers);
                        }
                    }
                }
                dirty = true;
            }
            _ => {}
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

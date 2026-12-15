//! Crabby Store / Updater — standalone app on the Crabby UI engine
//! (own platform/render/text/theme crates, no frameworks, no new
//! dependencies).
//!
//! Honest preview scope: the catalog is a local manifest of Crabby
//! suite apps (free, MIT; no purchases, no telemetry, no remote
//! store service). Install/update buttons drive the real state
//! machine in `crabby_store` with a clearly labeled simulated
//! download; signed-manifest verification is real Ed25519 (see
//! `--check-manifest`). Real artifact fetch/install lands with a
//! release server + pinned signing key, which do not exist yet.
//!
//!   crabby-store [--theme light|dark|glass]
//!   crabby-store --render out.png          (headless screenshot)
//!   crabby-store --once                    (text catalog, then exit)
//!   crabby-store --write-test-manifest m.txt
//!   crabby-store --check-manifest m.txt --pubkey <64 hex>

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crabby_store::*;
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::{Theme, ThemeKind};

const CRAB: Color = Color::rgb(0xf0, 0x64, 0x23);
const NAVY: Color = Color::rgb(0x12, 0x2a, 0x4a);
const NAVY_DEEP: Color = Color::rgb(0x0b, 0x1c, 0x33);
const PAPER: Color = Color::rgb(0xf7, 0xf3, 0xec);
/// Simulated artifact size for preview downloads (real sizes come
/// from the signed manifest; the catalog deliberately invents none).
const DEMO_TOTAL: u64 = 4_200_000;
const DEMO_RATE: f64 = 1_600_000.0; // bytes/sec, simulated

// ---------- text (same glyph-cache approach as the explorer/shell) ----------
struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
}
impl Text {
    fn load() -> Self {
        Self {
            font: crabby_text::load_ui_font(),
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
    fn draw_right(&self, p: &mut Painter, s: &str, right: f32, baseline: f32, size: f32, c: Color) {
        self.draw(p, s, right - self.width(s, size), baseline, size, c);
    }
    fn draw_center(&self, p: &mut Painter, s: &str, cx: f32, baseline: f32, size: f32, c: Color) {
        self.draw(p, s, cx - self.width(s, size) / 2.0, baseline, size, c);
    }
    /// Greedy word wrap to `max_w`; returns at most `max_lines` lines,
    /// ellipsizing the last one if text remains.
    fn wrap(&self, s: &str, size: f32, max_w: f32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        for word in s.split_whitespace() {
            let trial = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if self.width(&trial, size) <= max_w || cur.is_empty() {
                cur = trial;
            } else {
                lines.push(std::mem::take(&mut cur));
                cur = word.to_string();
                if lines.len() == max_lines {
                    break;
                }
            }
        }
        if lines.len() < max_lines && !cur.is_empty() {
            lines.push(cur);
        }
        if lines.len() == max_lines {
            let joined: usize = lines.iter().map(|l| l.len() + 1).sum();
            if joined < s.len() {
                let last = lines.last_mut().unwrap();
                while self.width(&format!("{last}…"), size) > max_w && last.pop().is_some() {}
                last.push('…');
            }
        }
        lines
    }
}

// ------------------------------------------------------------------- app

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    Updates,
    Library,
    Detail,
}

struct App {
    theme: Theme,
    catalog: Catalog,
    store: Store,
    view: View,
    selected: String,
    query: String,
    hover: Point,
    status: String,
    /// Seconds spent in Verifying/Installing per app (simulated).
    stage_secs: HashMap<String, f64>,
    download_secs: HashMap<String, f64>,
}

impl App {
    fn new(theme: Theme) -> Self {
        let catalog = builtin_catalog();
        let mut store = Store::new();
        // Preview seed state so every lifecycle chip is visible and
        // honest-labeled in the footer; not read from disk.
        let v = |s: &str| Version::parse(s).unwrap();
        store.set_installed("com.crabbyfiles.files", v("0.1.3"));
        store.set_installed("com.crabbyfiles.task-manager", v("0.1.2"));
        let _ = store.apply(
            "com.crabbyfiles.task-manager",
            StoreEvent::UpdateFound {
                available: v("0.1.3"),
            },
        );
        store.set_installed("com.crabbyfiles.shell", v("0.1.3"));
        store.set_installed("com.crabbyfiles.store", v("0.1.0"));
        let _ = store.apply(
            "com.crabbyfiles.terminal",
            StoreEvent::RequestInstall {
                target: v("0.1.3"),
                total_bytes: DEMO_TOTAL,
            },
        );
        let _ = store.apply("com.crabbyfiles.terminal", StoreEvent::DownloadStarted);
        let _ = store.apply(
            "com.crabbyfiles.terminal",
            StoreEvent::DownloadProgressed {
                downloaded: DEMO_TOTAL * 62 / 100,
            },
        );
        Self {
            theme,
            selected: "com.crabbyfiles.files".to_string(),
            catalog,
            store,
            view: View::Home,
            query: String::new(),
            hover: Point::new(-1.0, -1.0),
            status: "Local catalog · simulated downloads · no purchases, no telemetry".into(),
            stage_secs: HashMap::new(),
            download_secs: HashMap::new(),
        }
    }

    fn visible(&self) -> Vec<&AppEntry> {
        match self.view {
            View::Home | View::Detail => self.catalog.search(&self.query, None),
            View::Updates => self
                .catalog
                .apps
                .iter()
                .filter(|a| {
                    matches!(
                        self.store.state(&a.id),
                        InstallState::UpdateAvailable { .. }
                    )
                })
                .collect(),
            View::Library => self
                .catalog
                .apps
                .iter()
                .filter(|a| self.store.state(&a.id).installed_version().is_some())
                .collect(),
        }
    }

    /// Primary card/detail action for the app's current state.
    fn primary_action(&mut self, app_id: &str) {
        let Some(entry) = self.catalog.get(app_id).cloned() else {
            return;
        };
        let state = self.store.state(app_id);
        match &state {
            InstallState::NotInstalled
            | InstallState::UpdateAvailable { .. }
            | InstallState::Failed {
                retryable: true, ..
            } if entry.installable() => {
                let target = match &state {
                    InstallState::UpdateAvailable { available, .. } => available.clone(),
                    _ => entry.version.clone().unwrap(),
                };
                let _ = self.store.apply(
                    app_id,
                    StoreEvent::RequestInstall {
                        target: target.clone(),
                        total_bytes: DEMO_TOTAL,
                    },
                );
                let _ = self.store.apply(app_id, StoreEvent::DownloadStarted);
                self.download_secs.insert(app_id.to_string(), 0.0);
                self.status = format!(
                    "Simulated download of {} v{target} (preview: no network fetch)",
                    entry.name
                );
            }
            InstallState::Downloading { .. } | InstallState::Queued { .. } => {
                let _ = self.store.apply(app_id, StoreEvent::Cancelled);
                self.status = format!("Cancelled {}", entry.name);
            }
            InstallState::Failed { .. } => {
                let _ = self.store.apply(app_id, StoreEvent::DismissFailure);
            }
            _ => {
                self.selected = app_id.to_string();
                self.view = View::Detail;
            }
        }
    }

    fn uninstall(&mut self, app_id: &str) {
        if self
            .store
            .apply(app_id, StoreEvent::RequestUninstall)
            .is_ok()
        {
            let _ = self.store.apply(app_id, StoreEvent::UninstallFinished);
            if let Some(e) = self.catalog.get(app_id) {
                self.status = format!("Uninstalled {} (preview state only)", e.name);
            }
        }
    }

    /// Advance simulated downloads / verify / install stages.
    fn tick(&mut self, dt: f64) {
        let ids: Vec<String> = self.catalog.apps.iter().map(|a| a.id.clone()).collect();
        for id in ids {
            match self.store.state(&id) {
                InstallState::Downloading { progress, .. } => {
                    *self.download_secs.entry(id.clone()).or_insert(0.0) += dt;
                    let next = progress.downloaded + (DEMO_RATE * dt) as u64;
                    let _ = self
                        .store
                        .apply(&id, StoreEvent::DownloadProgressed { downloaded: next });
                    if next >= progress.total {
                        let _ = self.store.apply(&id, StoreEvent::DownloadFinished);
                        self.stage_secs.insert(id.clone(), 0.0);
                    }
                }
                InstallState::Verifying { .. } => {
                    let t = self.stage_secs.entry(id.clone()).or_insert(0.0);
                    *t += dt;
                    if *t >= 0.7 {
                        let _ = self.store.apply(&id, StoreEvent::VerificationPassed);
                        self.stage_secs.insert(id.clone(), 0.0);
                    }
                }
                InstallState::Installing { target, .. } => {
                    let t = self.stage_secs.entry(id.clone()).or_insert(0.0);
                    *t += dt;
                    if *t >= 0.7 {
                        let _ = self.store.apply(&id, StoreEvent::InstallFinished);
                        if let Some(e) = self.catalog.get(&id) {
                            self.status = format!("{} v{target} installed (preview state)", e.name);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn monogram(name: &str) -> String {
    match name {
        "CrabbyFiles" => "F".into(),
        "Crabby Terminal" => ">_".into(),
        "Crabby Shell" => "Sh".into(),
        "Crabby Store" => "St".into(),
        _ => name
            .split_whitespace()
            .filter(|w| *w != "Crabby")
            .filter_map(|w| w.chars().next())
            .take(2)
            .collect::<String>()
            .to_uppercase(),
    }
}

fn tile_color(cat: Category) -> Color {
    match cat {
        Category::Files => Color::rgb(0x1d, 0x4e, 0x89),
        Category::System => Color::rgb(0x2f, 0x6f, 0x5e),
        Category::Developer => Color::rgb(0x4a, 0x3a, 0x7a),
        Category::Productivity => Color::rgb(0x8a, 0x5a, 0x1d),
        Category::Suite => CRAB,
    }
}

/// Simple geometric crab mark (no emoji, drawn with the painter).
fn draw_crab(p: &mut Painter, cx: f32, cy: f32, s: f32, bg: Color) {
    // legs
    for i in 0..3 {
        let dy = (i as f32 - 1.0) * s * 0.22;
        p.line(
            Point::new(cx - s * 0.42, cy + dy),
            Point::new(cx - s * 0.78, cy + dy + s * 0.28),
            s * 0.09,
            CRAB,
        );
        p.line(
            Point::new(cx + s * 0.42, cy + dy),
            Point::new(cx + s * 0.78, cy + dy + s * 0.28),
            s * 0.09,
            CRAB,
        );
    }
    // claws, with a background-colored notch so they read as pincers
    p.circle(Point::new(cx - s * 0.66, cy - s * 0.42), s * 0.30, CRAB);
    p.circle(Point::new(cx + s * 0.66, cy - s * 0.42), s * 0.30, CRAB);
    p.circle(Point::new(cx - s * 0.80, cy - s * 0.58), s * 0.17, bg);
    p.circle(Point::new(cx + s * 0.80, cy - s * 0.58), s * 0.17, bg);
    // body
    p.rounded_rect(
        Rect::new(cx - s * 0.52, cy - s * 0.36, s * 1.04, s * 0.72),
        s * 0.34,
        CRAB,
    );
    // eyes
    for dx in [-0.18f32, 0.18] {
        p.circle(Point::new(cx + dx * s, cy - s * 0.14), s * 0.11, PAPER);
        p.circle(Point::new(cx + dx * s, cy - s * 0.14), s * 0.055, NAVY_DEEP);
    }
}

// ------------------------------------------------------------------ layout

const NAV_W: f32 = 204.0;
const TOP_H: f32 = 54.0;
const STATUS_H: f32 = 30.0;

struct Layout {
    nav_items: Vec<(View, Rect)>,
    search: Rect,
    cards: Vec<(String, Rect, Rect)>, // app id, card, action button
    back: Option<Rect>,
    detail_action: Option<Rect>,
    detail_uninstall: Option<Rect>,
}

fn layout(app: &App, w: f32, h: f32) -> Layout {
    let mut nav_items = Vec::new();
    for (i, view) in [View::Home, View::Updates, View::Library]
        .iter()
        .enumerate()
    {
        nav_items.push((
            *view,
            Rect::new(10.0, TOP_H + 14.0 + i as f32 * 42.0, NAV_W - 20.0, 36.0),
        ));
    }
    let search = Rect::new(w - 316.0, 11.0, 300.0, 32.0);
    let mut cards = Vec::new();
    let mut back = None;
    let mut detail_action = None;
    let mut detail_uninstall = None;
    let cx = NAV_W + 20.0;
    let cw = w - cx - 20.0;
    if app.view == View::Detail {
        back = Some(Rect::new(cx, TOP_H + 14.0, 86.0, 32.0));
        detail_action = Some(Rect::new(cx + 128.0, TOP_H + 158.0, 168.0, 38.0));
        detail_uninstall = Some(Rect::new(cx + 308.0, TOP_H + 158.0, 128.0, 38.0));
    } else if app.view == View::Home {
        let cols = 3usize;
        let gap = 14.0;
        let card_w = (cw - gap * (cols as f32 - 1.0)) / cols as f32;
        let card_h = 154.0;
        let top = TOP_H + 14.0 + 108.0 + 16.0;
        for (i, entry) in app.visible().iter().enumerate() {
            let x = cx + (i % cols) as f32 * (card_w + gap);
            let y = top + (i / cols) as f32 * (card_h + gap);
            if y + card_h > h - STATUS_H {
                break;
            }
            let card = Rect::new(x, y, card_w, card_h);
            let btn = Rect::new(x + card_w - 108.0, y + card_h - 42.0, 92.0, 30.0);
            cards.push((entry.id.clone(), card, btn));
        }
    } else {
        // Updates / Library: full-width rows.
        let top = TOP_H + 14.0 + 44.0;
        for (i, entry) in app.visible().iter().enumerate() {
            let y = top + i as f32 * 78.0;
            if y + 66.0 > h - STATUS_H {
                break;
            }
            let card = Rect::new(cx, y, cw, 66.0);
            let btn = Rect::new(cx + cw - 124.0, y + 18.0, 108.0, 32.0);
            cards.push((entry.id.clone(), card, btn));
        }
    }
    Layout {
        nav_items,
        search,
        cards,
        back,
        detail_action,
        detail_uninstall,
    }
}

fn action_label(state: &InstallState, entry: &AppEntry) -> (&'static str, bool) {
    // (label, primary-filled)
    match state {
        InstallState::NotInstalled if entry.installable() => ("Get", true),
        InstallState::NotInstalled => ("Planned", false),
        InstallState::UpdateAvailable { .. } => ("Update", true),
        InstallState::Downloading { .. } | InstallState::Queued { .. } => ("Cancel", false),
        InstallState::Failed {
            retryable: true, ..
        } => ("Retry", true),
        InstallState::Failed { .. } => ("Dismiss", false),
        InstallState::Installed { .. } => ("Installed", false),
        _ => ("Working…", false),
    }
}

fn draw_button(
    p: &mut Painter,
    text: &Text,
    theme: &Theme,
    rect: Rect,
    label: &str,
    primary: bool,
    hover: Point,
) {
    let hovered = rect.contains(hover);
    let (fill, fg) = if primary {
        (
            if hovered {
                theme.accent.lerp(Color::WHITE, 0.12)
            } else {
                theme.accent
            },
            theme.accent_text,
        )
    } else {
        (
            if hovered {
                theme.control_hover
            } else {
                theme.control
            },
            theme.text,
        )
    };
    p.rounded_rect(rect, 6.0, fill);
    if !primary {
        p.border(rect, 6.0, 1.0, theme.border);
    }
    text.draw_center(
        p,
        label,
        rect.origin.x + rect.size.width / 2.0,
        rect.origin.y + rect.size.height / 2.0 + 5.0,
        13.5,
        fg,
    );
}

fn draw_chip(
    p: &mut Painter,
    text: &Text,
    theme: &Theme,
    x: f32,
    y: f32,
    label: &str,
    accent: bool,
) -> f32 {
    let w = text.width(label, 11.5) + 16.0;
    let rect = Rect::new(x, y, w, 20.0);
    let fill = if accent {
        CRAB.with_alpha(38).blend_over(theme.content)
    } else {
        theme.surface_hover
    };
    p.rounded_rect(rect, 10.0, fill);
    text.draw_center(
        p,
        label,
        x + w / 2.0,
        y + 14.5,
        11.5,
        if accent { CRAB } else { theme.text_muted },
    );
    w
}

fn draw_progress(p: &mut Painter, theme: &Theme, rect: Rect, fraction: f64) {
    p.rounded_rect(rect, rect.size.height / 2.0, theme.surface_hover);
    let fw = (rect.size.width * fraction.clamp(0.0, 1.0) as f32).max(6.0);
    p.rounded_rect(
        Rect::new(rect.origin.x, rect.origin.y, fw, rect.size.height),
        rect.size.height / 2.0,
        theme.accent,
    );
}

fn draw(app: &App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let theme = &app.theme;
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    p.clear(if theme.is_glass() {
        NAVY_DEEP
    } else {
        theme.background
    });
    let lay = layout(app, w, h);

    // --- top bar (navy brand band, Windows-familiar chrome below)
    p.fill_rect(Rect::new(0.0, 0.0, w, TOP_H), NAVY);
    draw_crab(&mut p, 34.0, TOP_H / 2.0 + 2.0, 26.0, NAVY);
    text.draw(&mut p, "Crabby Store", 66.0, 35.0, 19.0, PAPER);
    text.draw(
        &mut p,
        "Suite apps & signed updates",
        66.0 + text.width("Crabby Store", 19.0) + 14.0,
        35.0,
        13.0,
        PAPER.with_alpha(170).blend_over(NAVY),
    );
    // search
    p.rounded_rect(lay.search, 6.0, PAPER.with_alpha(24).blend_over(NAVY));
    p.border(lay.search, 6.0, 1.0, PAPER.with_alpha(70).blend_over(NAVY));
    let query_label = if app.query.is_empty() {
        "Search suite apps".to_string()
    } else {
        format!("{}|", app.query)
    };
    text.draw(
        &mut p,
        &query_label,
        lay.search.origin.x + 12.0,
        lay.search.origin.y + 21.0,
        13.5,
        if app.query.is_empty() {
            PAPER.with_alpha(150).blend_over(NAVY)
        } else {
            PAPER
        },
    );

    // --- left nav
    p.fill_rect(
        Rect::new(0.0, TOP_H, NAV_W, h - TOP_H - STATUS_H),
        if theme.is_glass() {
            theme.surface
        } else {
            theme.surface
        },
    );
    p.fill_rect(
        Rect::new(NAV_W - 1.0, TOP_H, 1.0, h - TOP_H - STATUS_H),
        theme.border,
    );
    let nav_labels = [
        (View::Home, "Home"),
        (View::Updates, "Updates"),
        (View::Library, "Library"),
    ];
    for ((view, rect), (_, label)) in lay.nav_items.iter().zip(nav_labels.iter()) {
        let active = app.view == *view || (app.view == View::Detail && *view == View::Home);
        if active {
            p.rounded_rect(*rect, 6.0, theme.surface_selected);
            p.rounded_rect(
                Rect::new(rect.origin.x, rect.origin.y + 8.0, 3.0, 20.0),
                1.5,
                CRAB,
            );
        } else if rect.contains(app.hover) {
            p.rounded_rect(*rect, 6.0, theme.surface_hover);
        }
        text.draw(
            &mut p,
            label,
            rect.origin.x + 16.0,
            rect.origin.y + 23.0,
            14.0,
            theme.text,
        );
        if *view == View::Updates && app.store.updates_pending() > 0 {
            let n = app.store.updates_pending().to_string();
            let bx = rect.origin.x + rect.size.width - 30.0;
            p.circle(Point::new(bx, rect.origin.y + 18.0), 10.0, CRAB);
            text.draw_center(&mut p, &n, bx, rect.origin.y + 22.5, 11.5, Color::WHITE);
        }
    }
    // nav footer: honest source label
    let foot_y = h - STATUS_H - 74.0;
    for (i, line) in text
        .wrap(&app.catalog.source_label, 11.5, NAV_W - 28.0, 3)
        .iter()
        .enumerate()
    {
        text.draw(
            &mut p,
            line,
            14.0,
            foot_y + i as f32 * 15.0,
            11.5,
            theme.text_faint,
        );
    }

    // --- content
    let cx = NAV_W + 20.0;
    let cw = w - cx - 20.0;
    match app.view {
        View::Home => draw_home(app, text, &mut p, &lay, cx, cw),
        View::Updates | View::Library => draw_list(app, text, &mut p, &lay, cx, cw),
        View::Detail => draw_detail(app, text, &mut p, &lay, cx, cw, h),
    }

    // --- status bar
    p.fill_rect(Rect::new(0.0, h - STATUS_H, w, STATUS_H), theme.surface);
    p.fill_rect(Rect::new(0.0, h - STATUS_H, w, 1.0), theme.border);
    text.draw(&mut p, &app.status, 14.0, h - 10.0, 12.0, theme.text_muted);
    text.draw_right(
        &mut p,
        "Pre-release builds are unsigned · MIT · no telemetry",
        w - 14.0,
        h - 10.0,
        12.0,
        theme.text_faint,
    );
}

fn draw_home(app: &App, text: &Text, p: &mut Painter, lay: &Layout, cx: f32, cw: f32) {
    let theme = &app.theme;
    // hero band
    let hero = Rect::new(cx, TOP_H + 14.0, cw, 108.0);
    p.rounded_rect_gradient(hero, 10.0, NAVY, NAVY_DEEP);
    draw_crab(p, cx + cw - 74.0, hero.origin.y + 56.0, 54.0, NAVY);
    text.draw(
        p,
        "The Crabby suite",
        cx + 24.0,
        hero.origin.y + 40.0,
        24.0,
        PAPER,
    );
    let sub = "Free, open-source apps on one pure-Rust engine. Updates are verified against an Ed25519-signed manifest before install.";
    for (i, line) in text.wrap(sub, 13.5, cw - 190.0, 2).iter().enumerate() {
        text.draw(
            p,
            line,
            cx + 24.0,
            hero.origin.y + 64.0 + i as f32 * 18.0,
            13.5,
            PAPER.with_alpha(190).blend_over(NAVY),
        );
    }
    // cards
    for (id, card, btn) in &lay.cards {
        let Some(entry) = app.catalog.get(id) else {
            continue;
        };
        let state = app.store.state(id);
        let hovered = card.contains(app.hover);
        p.rounded_rect(*card, 10.0, theme.content);
        p.border(
            *card,
            10.0,
            1.0,
            if hovered { theme.accent } else { theme.border },
        );
        // icon tile
        let tile = Rect::new(card.origin.x + 16.0, card.origin.y + 16.0, 48.0, 48.0);
        p.rounded_rect(tile, 10.0, tile_color(entry.category));
        text.draw_center(
            p,
            &monogram(&entry.name),
            tile.origin.x + 24.0,
            tile.origin.y + 31.0,
            17.0,
            Color::WHITE,
        );
        let tx = card.origin.x + 76.0;
        text.draw(p, &entry.name, tx, card.origin.y + 34.0, 15.5, theme.text);
        text.draw(
            p,
            &format!(
                "{} · {} · {}",
                entry.category.label(),
                entry.version_label(),
                entry.availability.label()
            ),
            tx,
            card.origin.y + 54.0,
            12.0,
            theme.text_muted,
        );
        for (i, line) in text
            .wrap(&entry.tagline, 12.5, card.size.width - 32.0, 2)
            .iter()
            .enumerate()
        {
            text.draw(
                p,
                line,
                card.origin.x + 16.0,
                card.origin.y + 84.0 + i as f32 * 16.0,
                12.5,
                theme.text_muted,
            );
        }
        // footer: chip or progress + action
        if let InstallState::Downloading { progress, .. } = &state {
            draw_progress(
                p,
                theme,
                Rect::new(
                    card.origin.x + 16.0,
                    card.origin.y + card.size.height - 34.0,
                    card.size.width - 140.0,
                    6.0,
                ),
                progress.fraction(),
            );
            text.draw(
                p,
                &format!("{}%", progress.percent()),
                card.origin.x + 16.0,
                card.origin.y + card.size.height - 40.0,
                11.5,
                theme.text_muted,
            );
        } else {
            let accent = matches!(state, InstallState::UpdateAvailable { .. });
            draw_chip(
                p,
                text,
                theme,
                card.origin.x + 16.0,
                card.origin.y + card.size.height - 37.0,
                &state.chip_label(),
                accent,
            );
        }
        let (label, primary) = action_label(&state, entry);
        draw_button(p, text, theme, *btn, label, primary, app.hover);
    }
    if lay.cards.is_empty() {
        text.draw(
            p,
            "No suite apps match your search.",
            cx + 4.0,
            TOP_H + 170.0,
            14.0,
            theme.text_muted,
        );
    }
}

fn draw_list(app: &App, text: &Text, p: &mut Painter, lay: &Layout, cx: f32, cw: f32) {
    let theme = &app.theme;
    let (title, empty) = match app.view {
        View::Updates => (
            "Updates",
            "Everything is up to date. Update checks run against a signed local manifest.",
        ),
        _ => ("Library", "Nothing installed yet."),
    };
    text.draw(p, title, cx, TOP_H + 40.0, 22.0, theme.text);
    if lay.cards.is_empty() {
        text.draw(p, empty, cx, TOP_H + 84.0, 13.5, theme.text_muted);
    }
    for (id, card, btn) in &lay.cards {
        let Some(entry) = app.catalog.get(id) else {
            continue;
        };
        let state = app.store.state(id);
        p.rounded_rect(*card, 10.0, theme.content);
        p.border(*card, 10.0, 1.0, theme.border);
        let tile = Rect::new(card.origin.x + 12.0, card.origin.y + 11.0, 44.0, 44.0);
        p.rounded_rect(tile, 9.0, tile_color(entry.category));
        text.draw_center(
            p,
            &monogram(&entry.name),
            tile.origin.x + 22.0,
            tile.origin.y + 28.0,
            15.0,
            Color::WHITE,
        );
        text.draw(
            p,
            &entry.name,
            card.origin.x + 70.0,
            card.origin.y + 28.0,
            15.0,
            theme.text,
        );
        let detail = match &state {
            InstallState::UpdateAvailable {
                installed,
                available,
            } => format!("Installed v{installed}  →  v{available} available"),
            _ => format!("{} · {}", state.chip_label(), entry.category.label()),
        };
        text.draw(
            p,
            &detail,
            card.origin.x + 70.0,
            card.origin.y + 48.0,
            12.5,
            theme.text_muted,
        );
        let _ = cw;
        let (label, primary) = action_label(&state, entry);
        draw_button(p, text, theme, *btn, label, primary, app.hover);
    }
}

fn draw_detail(app: &App, text: &Text, p: &mut Painter, lay: &Layout, cx: f32, cw: f32, h: f32) {
    let theme = &app.theme;
    let Some(entry) = app.catalog.get(&app.selected) else {
        return;
    };
    let state = app.store.state(&entry.id);
    if let Some(back) = lay.back {
        draw_button(p, text, theme, back, "< Back", false, app.hover);
    }
    // header card (opaque even in Glass)
    let header = Rect::new(cx, TOP_H + 58.0, cw, 150.0);
    p.rounded_rect(header, 12.0, theme.dialog_card());
    p.border(header, 12.0, 1.0, theme.border);
    let tile = Rect::new(cx + 24.0, header.origin.y + 24.0, 80.0, 80.0);
    p.rounded_rect(tile, 16.0, tile_color(entry.category));
    text.draw_center(
        p,
        &monogram(&entry.name),
        tile.origin.x + 40.0,
        tile.origin.y + 51.0,
        28.0,
        Color::WHITE,
    );
    let tx = cx + 128.0;
    text.draw(p, &entry.name, tx, header.origin.y + 42.0, 24.0, theme.text);
    text.draw(
        p,
        &format!(
            "{} · {} · {} · {}",
            entry.publisher,
            entry.category.label(),
            entry.version_label(),
            entry.availability.label()
        ),
        tx,
        header.origin.y + 66.0,
        13.0,
        theme.text_muted,
    );
    draw_chip(
        p,
        text,
        theme,
        tx,
        header.origin.y + 74.0,
        &state.chip_label(),
        matches!(state, InstallState::UpdateAvailable { .. }),
    );
    if let Some(btn) = lay.detail_action {
        let (label, primary) = action_label(&state, entry);
        draw_button(p, text, theme, btn, label, primary, app.hover);
    }
    if state.installed_version().is_some() && !state.is_busy() {
        if let Some(btn) = lay.detail_uninstall {
            draw_button(p, text, theme, btn, "Uninstall", false, app.hover);
        }
    }
    if let InstallState::Downloading { progress, .. } = &state {
        let elapsed = app.download_secs.get(&entry.id).copied().unwrap_or(0.0);
        draw_progress(
            p,
            theme,
            Rect::new(tx, header.origin.y + 122.0, 320.0, 7.0),
            progress.fraction(),
        );
        text.draw(
            p,
            &progress.label(elapsed),
            tx + 332.0,
            header.origin.y + 129.0,
            12.0,
            theme.text_muted,
        );
    }

    // body: about + facts + release notes
    let mut y = header.origin.y + header.size.height + 30.0;
    text.draw(p, "About", cx, y, 16.0, theme.text);
    y += 22.0;
    for line in text.wrap(&entry.description, 13.5, cw - 280.0, 4) {
        text.draw(p, &line, cx, y, 13.5, theme.text_muted);
        y += 19.0;
    }
    y += 14.0;
    text.draw(p, "What's new", cx, y, 16.0, theme.text);
    y += 22.0;
    if entry.release_notes.is_empty() {
        text.draw(
            p,
            "No release notes in the local catalog for this app.",
            cx,
            y,
            13.0,
            theme.text_faint,
        );
    }
    for note in &entry.release_notes {
        let head = if note.date.is_empty() {
            format!("Version {}", note.version)
        } else {
            format!("Version {} · {}", note.version, note.date)
        };
        text.draw(p, &head, cx, y, 13.5, theme.text);
        y += 19.0;
        for hl in &note.highlights {
            for line in text.wrap(&format!("• {hl}"), 13.0, cw - 300.0, 2) {
                text.draw(p, &line, cx + 8.0, y, 13.0, theme.text_muted);
                y += 18.0;
            }
        }
    }
    // facts panel
    let facts = Rect::new(
        cx + cw - 252.0,
        header.origin.y + header.size.height + 16.0,
        252.0,
        240.0,
    );
    if facts.origin.y + facts.size.height < h - STATUS_H {
        p.rounded_rect(facts, 10.0, theme.dialog_card());
        p.border(facts, 10.0, 1.0, theme.border);
        let rows = [
            ("Version", entry.version_label()),
            ("Download size", entry.size_label()),
            ("License", entry.license.clone()),
            ("Platforms", entry.platforms.join(", ")),
            ("App ID", entry.id.clone()),
        ];
        let mut fy = facts.origin.y + 28.0;
        for (k, val) in rows {
            text.draw(p, k, facts.origin.x + 16.0, fy, 11.5, theme.text_faint);
            for line in text.wrap(&val, 12.5, 220.0, 2) {
                fy += 16.0;
                text.draw(p, &line, facts.origin.x + 16.0, fy, 12.5, theme.text);
            }
            fy += 24.0;
        }
    }
}

fn click(app: &mut App, x: f32, y: f32, w: f32, h: f32) {
    let lay = layout(app, w, h);
    let pt = Point::new(x, y);
    for (view, rect) in &lay.nav_items {
        if rect.contains(pt) {
            app.view = *view;
            return;
        }
    }
    if let Some(back) = lay.back {
        if back.contains(pt) {
            app.view = View::Home;
            return;
        }
    }
    if app.view == View::Detail {
        if let Some(btn) = lay.detail_action {
            if btn.contains(pt) {
                let id = app.selected.clone();
                app.primary_action(&id);
                return;
            }
        }
        if let Some(btn) = lay.detail_uninstall {
            if btn.contains(pt) {
                let id = app.selected.clone();
                app.uninstall(&id);
                return;
            }
        }
        return;
    }
    for (id, card, btn) in &lay.cards {
        if btn.contains(pt) {
            app.primary_action(id);
            return;
        }
        if card.contains(pt) {
            app.selected = id.clone();
            app.view = View::Detail;
            return;
        }
    }
}

// --------------------------------------------------------------------- CLI

const HELP: &str = "\
Crabby Store / Updater (preview: local catalog, simulated downloads)

Usage:
  crabby-store [--theme light|dark|glass]
  crabby-store --render out.png [--theme light|dark|glass] [--view home|updates|library|detail]
  crabby-store --once
  crabby-store --write-test-manifest <path>
  crabby-store --check-manifest <path> --pubkey <64 hex chars>

No purchases, no telemetry. Signed-manifest verification is real
Ed25519; the test manifest key is for local QA only, never releases.
";

/// TEST-ONLY seed for `--write-test-manifest`. A production release
/// key does not exist yet; when it does, its seed stays offline and
/// only the public half gets pinned in the binary.
const TEST_SEED: [u8; 32] = [7u8; 32];

fn demo_manifest() -> Manifest {
    let artifact = b"crabbyfiles-0.1.4-demo-artifact";
    Manifest {
        channel: "stable".into(),
        generated_at: "2026-12-15T00:00:00Z".into(),
        entries: vec![ManifestEntry {
            app_id: "com.crabbyfiles.files".into(),
            version: Version::parse("0.1.4").unwrap(),
            size_bytes: artifact.len() as u64,
            sha256_hex: hex_encode(&foundation::crypto::sha256(artifact)),
            url: "https://crabbyfiles.com/releases/crabbyfiles-0.1.4.zip".into(),
            release_notes: "Demo entry from the test manifest".into(),
        }],
    }
}

fn print_once() {
    let app = App::new(Theme::light());
    println!("Crabby Store — {}", app.catalog.source_label);
    for entry in &app.catalog.apps {
        let state = app.store.state(&entry.id);
        println!(
            "{:<24} {:<10} {:<18} {}",
            entry.name,
            entry.version_label(),
            state.chip_label(),
            entry.tagline
        );
    }
    println!("Free (MIT) · no purchases · no telemetry · downloads simulated in preview");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut theme_kind = ThemeKind::Light;
    let mut render: Option<String> = None;
    let mut start_view = View::Home;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                print!("{HELP}");
                return;
            }
            "--once" => {
                print_once();
                return;
            }
            "--theme" => {
                i += 1;
                theme_kind = match args.get(i).map(|s| s.as_str()) {
                    Some("light") => ThemeKind::Light,
                    Some("dark") => ThemeKind::Dark,
                    Some("glass") => ThemeKind::Glass,
                    other => {
                        eprintln!("crabby-store: unknown theme {other:?}");
                        std::process::exit(2);
                    }
                };
            }
            "--view" => {
                i += 1;
                start_view = match args.get(i).map(|s| s.as_str()) {
                    Some("home") => View::Home,
                    Some("updates") => View::Updates,
                    Some("library") => View::Library,
                    Some("detail") => View::Detail,
                    other => {
                        eprintln!("crabby-store: unknown view {other:?}");
                        std::process::exit(2);
                    }
                };
            }
            "--render" => {
                i += 1;
                render = args.get(i).cloned();
                if render.is_none() {
                    eprintln!("crabby-store: --render needs a path");
                    std::process::exit(2);
                }
            }
            "--write-test-manifest" => {
                i += 1;
                let Some(path) = args.get(i) else {
                    eprintln!("crabby-store: --write-test-manifest needs a path");
                    std::process::exit(2);
                };
                let signed = SignedManifest::sign(demo_manifest(), &TEST_SEED)
                    .expect("demo manifest is valid");
                std::fs::write(path, signed.to_text()).expect("write test manifest");
                let pubkey = foundation::verify::ed25519_public_key(&TEST_SEED);
                println!("wrote TEST manifest to {path}");
                println!("test public key: {}", hex_encode(&pubkey));
                println!("WARNING: test key only — never sign real releases with it.");
                return;
            }
            "--check-manifest" => {
                i += 1;
                let Some(path) = args.get(i).cloned() else {
                    eprintln!("crabby-store: --check-manifest needs a path");
                    std::process::exit(2);
                };
                let pubkey_hex = args
                    .windows(2)
                    .find(|w| w[0] == "--pubkey")
                    .map(|w| w[1].clone());
                let Some(pubkey) = pubkey_hex
                    .as_deref()
                    .and_then(hex_decode)
                    .and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
                else {
                    eprintln!("crabby-store: --check-manifest needs --pubkey <64 hex>");
                    std::process::exit(2);
                };
                match load_signed_manifest_file(std::path::Path::new(&path), &pubkey) {
                    Ok(manifest) => {
                        println!(
                            "manifest OK: channel={} generated-at={} entries={}",
                            manifest.channel,
                            manifest.generated_at,
                            manifest.entries.len()
                        );
                        let app = App::new(Theme::light());
                        let installed: Vec<(String, Version)> = app
                            .store
                            .installed()
                            .into_iter()
                            .map(|(id, v)| (id.clone(), v.clone()))
                            .collect();
                        let offers = check_updates(&installed, &manifest);
                        if offers.is_empty() {
                            println!("no updates for installed apps");
                        }
                        for o in offers {
                            println!(
                                "update: {} v{} -> v{} ({}) {}",
                                o.app_id,
                                o.installed,
                                o.available,
                                format_bytes(o.size_bytes),
                                o.release_notes
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!("crabby-store: {e}");
                        std::process::exit(1);
                    }
                }
                return;
            }
            other => {
                eprintln!("crabby-store: unknown argument {other:?}\n{HELP}");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    let theme = match theme_kind {
        ThemeKind::Light => Theme::light(),
        ThemeKind::Dark => Theme::dark(),
        ThemeKind::Glass => Theme::glass(),
    };
    let mut app = App::new(theme);
    app.view = start_view;
    let text = Text::load();

    if let Some(path) = render {
        let (w, h) = (1180u32, 760u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&app, &text, &mut fb, w as f32, h as f32, 1.0);
        let png = encode_png_argb(fb.pixels(), w, h);
        std::fs::write(&path, png).expect("write screenshot png");
        println!("rendered {path} ({w}x{h})");
        return;
    }

    let config = WindowConfig {
        title: "Crabby Store".into(),
        width: 1180,
        height: 760,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-store: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut last = Instant::now();
    loop {
        let mut dirty = true;
        match window.next_event(Duration::from_millis(50)) {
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
            }) => click(&mut app, x as f32, y as f32, w as f32, h as f32),
            Some(Event::Text(s)) => {
                if app.view == View::Home {
                    app.query.push_str(&s);
                }
            }
            Some(Event::Key {
                key, pressed: true, ..
            }) => match key {
                Key::Escape => {
                    if app.view == View::Detail {
                        app.view = View::Home;
                    } else {
                        app.query.clear();
                    }
                }
                Key::Backspace => {
                    app.query.pop();
                }
                _ => dirty = false,
            },
            _ => {}
        }
        let dt = last.elapsed().as_secs_f64();
        last = Instant::now();
        app.tick(dt.min(0.25));
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
        }
    }
}

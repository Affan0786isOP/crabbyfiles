//! Crabby WM — window-management preview on the Crabby UI
//! engine (own platform/render/text/theme crates, no frameworks,
//! no new dependencies, no emojis: icons are drawn vector shapes).
//!
//!   crabby-wm [--theme light|dark|glass]
//!             [--state desktop|alttab|tiled] [--render out.png]
//! Env equivalents: CRABBY_WM_THEME / CRABBY_WM_RENDER.
//!
//! This renders the window-management *model* (workspaces, MRU
//! Alt-Tab, tiling/snap geometry, focus policy) with sample
//! windows. It does not manage real OS windows; compositor /
//! window-server integration is future work (see README.md).

mod chrome;

use std::path::PathBuf;
use std::time::Duration;

use chrome::{Btn, Hits, Text, CRAB, STATUS_H, TITLE_H};
use crabby_wm::encode_png_argb;
use crabby_wm::model::{AltTabSession, FocusPolicy, RectI, SnapZone, WindowManager, WindowState};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

struct App {
    kind: ThemeKind,
    hover: Point,
    hits: Hits,
    status: String,
    wm: WindowManager,
    alt_tab: Option<AltTabSession>,
    next_window: u32,
}

impl App {
    fn new(kind: ThemeKind, state: &str) -> Self {
        let mut wm = WindowManager::new(
            RectI::new(0, 0, 1600, 900),
            &["Workspace 1", "Workspace 2", "Workspace 3", "Workspace 4"],
        );
        // Workspace 1: a snapped pair plus a floating window.
        let files = wm.add_window("Documents", "CrabbyFiles", RectI::new(120, 90, 760, 560));
        wm.snap(files, SnapZone::Left);
        let term = wm.add_window(
            "Terminal - crabby",
            "Crabby Terminal",
            RectI::new(300, 160, 760, 520),
        );
        wm.snap(term, SnapZone::Right);
        let notes = wm.add_window(
            "Release notes",
            "Crabby Notes",
            RectI::new(430, 210, 680, 460),
        );
        // Workspace 2: browser + mail; workspace 3: one window.
        wm.switch_workspace(1);
        wm.add_window(
            "crabbyfiles.com",
            "Crabby Browser",
            RectI::new(140, 80, 980, 640),
        );
        wm.add_window("Inbox", "Crabby Mail", RectI::new(360, 180, 820, 540));
        wm.switch_workspace(2);
        wm.add_window(
            "Task Manager",
            "Crabby Task Manager",
            RectI::new(240, 120, 900, 600),
        );
        wm.switch_workspace(0);
        wm.focus_window(notes);
        let mut app = Self {
            kind,
            hover: Point::new(-10.0, -10.0),
            hits: Hits::default(),
            status: "Preview model with sample windows. Click a window to focus it.".into(),
            wm,
            alt_tab: None,
            next_window: 1,
        };
        match state {
            "alttab" => {
                app.alt_tab = Some(app.wm.begin_alt_tab());
                app.status =
                    "Alt-Tab preview: selection moves over MRU order, Enter commits.".into();
            }
            "tiled" => {
                let n = app.wm.tile_active(0.55);
                app.status = format!("Tiled {n} windows (master-stack, preview model).");
            }
            _ => {}
        }
        app
    }

    fn focused_label(&self) -> String {
        self.wm
            .focus
            .and_then(|id| self.wm.get(id))
            .map(|w| format!("{} - {}", w.app, w.state.label()))
            .unwrap_or_else(|| "No window focused".into())
    }

    fn activate(&mut self, id: &str) {
        if let Some(name) = id.strip_prefix("theme:") {
            if let Some(k) = chrome::theme_from_str(name) {
                self.kind = k;
                self.status = format!("{} theme", chrome::theme_name(k));
            }
            return;
        }
        if let Some(n) = id.strip_prefix("workspace:") {
            if let Ok(i) = n.parse::<usize>() {
                self.alt_tab = None;
                if self.wm.switch_workspace(i) {
                    self.status =
                        format!("{} - {}", self.wm.workspaces[i].name, self.focused_label());
                }
            }
            return;
        }
        if let Some(n) = id.strip_prefix("window:") {
            if let Ok(wid) = n.parse::<u32>() {
                if self.wm.focus_window(wid) {
                    self.status = format!("Focused {}", self.focused_label());
                }
            }
            return;
        }
        if let Some(slug) = id.strip_prefix("snap:") {
            if let Some(zone) = SnapZone::ALL.iter().find(|z| z.slug() == slug) {
                if let Some(fid) = self.wm.focus {
                    self.wm.snap(fid, *zone);
                    self.status = format!("Snapped focused window: {}.", zone.label());
                } else {
                    self.status = "No focused window to snap.".into();
                }
            }
            return;
        }
        match id {
            "add-window" => {
                let n = self.next_window;
                self.next_window += 1;
                let rect = crabby_wm::cascade_rect(n as usize, self.wm.work_area, (820, 540));
                let id = self
                    .wm
                    .add_window(&format!("Untitled {n}"), "Crabby Text Editor", rect);
                self.status = format!("Opened sample window {id} on the active workspace.");
            }
            "close" => {
                if let Some(fid) = self.wm.focus {
                    self.wm.close_window(fid);
                    self.status = format!("Closed sample window. Now: {}", self.focused_label());
                }
            }
            "minimize" => {
                if let Some(fid) = self.wm.focus {
                    self.wm.minimize(fid);
                    self.status = format!("Minimized. Now: {}", self.focused_label());
                }
            }
            "maximize" => {
                if let Some(fid) = self.wm.focus {
                    self.wm.toggle_maximize(fid);
                    self.status = format!("Focused: {}", self.focused_label());
                }
            }
            "restore" => {
                if let Some(fid) = self.wm.focus {
                    self.wm.restore(fid);
                    self.status = "Restored floating geometry.".into();
                }
            }
            "tile" => {
                let n = self.wm.tile_active(0.55);
                self.status = format!("Tiled {n} windows (master-stack).");
            }
            "cascade" => {
                let n = self.wm.cascade_active();
                self.status = format!("Cascaded {n} windows.");
            }
            "policy" => {
                self.wm.focus_policy = self.wm.focus_policy.next();
                self.status = format!("Focus policy: {}.", self.wm.focus_policy.label());
            }
            "pin" => {
                if let Some(fid) = self.wm.focus {
                    self.wm.toggle_pinned(fid);
                    let pinned = self.wm.get(fid).map(|w| w.pinned).unwrap_or(false);
                    self.status = if pinned {
                        "Pinned: visible on every workspace.".into()
                    } else {
                        "Unpinned from all workspaces.".into()
                    };
                }
            }
            "move-next" => {
                if let Some(fid) = self.wm.focus {
                    let next = (self.wm.active_workspace + 1) % self.wm.workspaces.len();
                    self.wm.move_to_workspace(fid, next, true);
                    self.status =
                        format!("Moved focused window to {}.", self.wm.workspaces[next].name);
                }
            }
            "alttab" => {
                self.alt_tab = Some(self.wm.begin_alt_tab());
                self.status = "Alt-Tab: Tab/arrow keys move, Enter commits, Escape cancels.".into();
            }
            "alttab-commit" => {
                if let Some(session) = self.alt_tab.take() {
                    self.wm.commit_alt_tab(&session);
                    self.status = format!("Focused {}", self.focused_label());
                }
            }
            "alttab-cancel" => {
                if let Some(session) = self.alt_tab.take() {
                    self.wm.cancel_alt_tab(&session);
                    self.status = "Alt-Tab cancelled; focus unchanged.".into();
                }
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

fn scale_rect(model: RectI, preview: Rect, work: RectI) -> Rect {
    let sx = preview.width() / work.w as f32;
    let sy = preview.height() / work.h as f32;
    Rect::new(
        preview.x() + model.x as f32 * sx,
        preview.y() + model.y as f32 * sy,
        model.w as f32 * sx,
        model.h as f32 * sy,
    )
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
        "Crabby WM",
        "Window management preview - model only, no real windows managed",
        app.kind,
        &pal,
        &mut app.hits,
    );

    // Desktop preview (left) + control panel (right, opaque).
    let preview = Rect::new(
        16.0,
        TITLE_H + 16.0,
        w - 412.0,
        h - TITLE_H - STATUS_H - 32.0,
    );
    // Wallpaper inside the preview: deep-sea gradient in every
    // theme so the sample desktop reads as a desktop.
    p.push_clip(preview);
    p.rounded_rect_gradient(preview, 12.0, chrome::hex(0x1d3d63), chrome::hex(0x0a1626));
    p.circle(
        Point::new(preview.x() + preview.width() - 150.0, preview.y() + 150.0),
        105.0,
        CRAB.with_alpha(46),
    );
    p.circle(
        Point::new(preview.x() + 140.0, preview.y() + preview.height() - 140.0),
        115.0,
        Color::rgb(0x1f, 0x9d, 0x6b).with_alpha(38),
    );
    p.border(preview, 12.0, 1.0, pal.border);

    // Workspace strip over the preview.
    let strip = Rect::new(
        preview.x() + 12.0,
        preview.y() + 12.0,
        preview.width() - 24.0,
        40.0,
    );
    p.rounded_rect(strip, 10.0, Color::rgb(0x10, 0x24, 0x3e).with_alpha(215));
    let mut sx = strip.x() + 10.0;
    for (i, ws) in app.wm.workspaces.iter().enumerate() {
        let label = format!("{} ({})", i + 1, app.wm.window_count_on(i));
        let bw = text.width(&label, 13.0) + 34.0;
        let r = Rect::new(sx, strip.y() + 6.0, bw, 28.0);
        let active = i == app.wm.active_workspace;
        if active {
            p.rounded_rect(r, 7.0, CRAB);
        } else if r.contains(app.hover) {
            p.rounded_rect(r, 7.0, Color::WHITE.with_alpha(30));
        }
        text.draw_center(
            &mut p,
            &label,
            sx + bw / 2.0,
            strip.y() + 24.5,
            13.0,
            if active {
                Color::WHITE
            } else {
                Color::WHITE.with_alpha(190)
            },
            active,
        );
        let _ = ws;
        app.hits.push(r, format!("workspace:{i}"));
        sx += bw + 6.0;
    }
    text.draw_right(
        &mut p,
        &app.wm.workspaces[app.wm.active_workspace].name.clone(),
        strip.x() + strip.width() - 14.0,
        strip.y() + 25.0,
        13.0,
        Color::WHITE.with_alpha(200),
        true,
    );

    // Sample windows, bottom-to-top stacking order.
    let desk = Rect::new(
        preview.x() + 10.0,
        preview.y() + 62.0,
        preview.width() - 20.0,
        preview.height() - 118.0,
    );
    let visible: Vec<_> = app.wm.visible_windows().into_iter().cloned().collect();
    for win in &visible {
        let r = scale_rect(win.rect, desk, app.wm.work_area);
        let focused = app.wm.focus == Some(win.id);
        p.shadow(
            r,
            10.0,
            Point::new(0.0, 4.0),
            12.0,
            Color::BLACK.with_alpha(70),
        );
        // Window body: opaque paper in every theme.
        p.rounded_rect(r, 10.0, pal.paper);
        // Title bar.
        let title_h = 34.0;
        p.rounded_rect(
            Rect::new(r.x(), r.y(), r.width(), title_h + 10.0),
            10.0,
            if focused {
                chrome::hex(0x10243e)
            } else {
                pal.chip
            },
        );
        p.fill_rect(
            Rect::new(r.x(), r.y() + title_h, r.width(), 10.0),
            pal.paper,
        );
        if focused {
            p.fill_rect(
                Rect::new(r.x(), r.y() + title_h - 2.0, r.width(), 2.0),
                CRAB,
            );
        }
        chrome::crab_mark(&mut p, Point::new(r.x() + 20.0, r.y() + 18.0), 8.0, CRAB);
        text.draw_bold(
            &mut p,
            &text.fit(
                &format!("{} - {}", win.app, win.title),
                12.5,
                r.width() - 120.0,
            ),
            r.x() + 40.0,
            r.y() + 22.0,
            12.5,
            if focused { Color::WHITE } else { pal.muted },
        );
        // Window controls (drawn, decorative in the preview).
        for (i, glyph) in ["-", "□", "×"].iter().enumerate() {
            let cx = r.x() + r.width() - 78.0 + i as f32 * 26.0;
            text.draw_center(
                &mut p,
                glyph,
                cx,
                r.y() + 22.0,
                13.0,
                if focused {
                    Color::WHITE.with_alpha(200)
                } else {
                    pal.faint
                },
                false,
            );
        }
        // Body: faux content lines + state label.
        let mut ly = r.y() + title_h + 26.0;
        for i in 0..5 {
            if ly > r.y() + r.height() - 34.0 {
                break;
            }
            let lw = (r.width() - 48.0) * [0.92, 0.78, 0.86, 0.64, 0.8][i];
            p.rounded_rect(Rect::new(r.x() + 24.0, ly, lw, 9.0), 4.5, pal.chip);
            ly += 22.0;
        }
        let mut badges = vec![win.state.label().to_string()];
        if win.pinned {
            badges.push("Pinned".into());
        }
        if win.always_on_top {
            badges.push("Always on top".into());
        }
        text.draw(
            &mut p,
            &badges.join(" · "),
            r.x() + 24.0,
            r.y() + r.height() - 14.0,
            11.5,
            pal.faint,
        );
        p.border(
            r,
            10.0,
            if focused { 2.0 } else { 1.0 },
            if focused { CRAB } else { pal.border },
        );
        app.hits.push(r, format!("window:{}", win.id));
    }
    if visible.is_empty() {
        text.draw_center(
            &mut p,
            "No visible windows on this workspace",
            preview.x() + preview.width() / 2.0,
            preview.y() + preview.height() / 2.0,
            16.0,
            Color::WHITE.with_alpha(200),
            false,
        );
    }

    // Taskbar strip: minimized + all windows on this workspace.
    let bar = Rect::new(
        preview.x() + 12.0,
        preview.y() + preview.height() - 46.0,
        preview.width() - 24.0,
        34.0,
    );
    p.rounded_rect(bar, 9.0, Color::rgb(0x10, 0x24, 0x3e).with_alpha(220));
    let mut bx = bar.x() + 10.0;
    let task_windows: Vec<_> = app
        .wm
        .windows
        .iter()
        .filter(|win| win.pinned || win.workspace == app.wm.active_workspace)
        .cloned()
        .collect();
    for win in &task_windows {
        let label = text.fit(&win.app, 12.0, 130.0);
        let bw = text.width(&label, 12.0) + 30.0;
        if bx + bw > bar.x() + bar.width() - 8.0 {
            break;
        }
        let r = Rect::new(bx, bar.y() + 5.0, bw, 24.0);
        let focused = app.wm.focus == Some(win.id);
        let minimized = win.state == WindowState::Minimized;
        if focused {
            p.rounded_rect(r, 6.0, CRAB);
        } else {
            p.rounded_rect(
                r,
                6.0,
                Color::WHITE.with_alpha(if minimized { 14 } else { 28 }),
            );
        }
        text.draw_center(
            &mut p,
            &label,
            bx + bw / 2.0,
            bar.y() + 21.5,
            12.0,
            Color::WHITE.with_alpha(if minimized { 130 } else { 225 }),
            focused,
        );
        app.hits.push(r, format!("window:{}", win.id));
        bx += bw + 6.0;
    }

    // Alt-Tab overlay: opaque dialog over the preview.
    if let Some(session) = app.alt_tab.clone() {
        let order = session.order.clone();
        let ow = (order.len() as f32 * 150.0 + 32.0).min(preview.width() - 60.0);
        let overlay = Rect::new(
            preview.x() + (preview.width() - ow) / 2.0,
            preview.y() + preview.height() / 2.0 - 86.0,
            ow,
            172.0,
        );
        p.shadow(
            overlay,
            16.0,
            Point::new(0.0, 8.0),
            22.0,
            Color::BLACK.with_alpha(90),
        );
        p.rounded_rect(overlay, 16.0, chrome::hex(0x10243e));
        p.border(overlay, 16.0, 1.0, Color::WHITE.with_alpha(60));
        text.draw_center(
            &mut p,
            "Alt-Tab (MRU order)",
            overlay.x() + ow / 2.0,
            overlay.y() + 30.0,
            13.5,
            Color::WHITE.with_alpha(200),
            true,
        );
        let cell_w = (ow - 32.0) / order.len().max(1) as f32;
        for (i, id) in order.iter().enumerate() {
            let Some(win) = app.wm.get(*id).cloned() else {
                continue;
            };
            let r = Rect::new(
                overlay.x() + 16.0 + i as f32 * cell_w + 5.0,
                overlay.y() + 48.0,
                cell_w - 10.0,
                84.0,
            );
            let selected = session.selected() == Some(*id);
            if selected {
                p.rounded_rect(r, 12.0, CRAB.with_alpha(70));
                p.border(r, 12.0, 2.0, CRAB);
            } else {
                p.rounded_rect(r, 12.0, Color::WHITE.with_alpha(18));
            }
            chrome::crab_mark(
                &mut p,
                Point::new(r.x() + r.width() / 2.0, r.y() + 32.0),
                15.0,
                CRAB,
            );
            text.draw_center(
                &mut p,
                &text.fit(&win.app, 12.0, r.width() - 12.0),
                r.x() + r.width() / 2.0,
                r.y() + 66.0,
                12.0,
                Color::WHITE,
                selected,
            );
            if win.state == WindowState::Minimized {
                text.draw_center(
                    &mut p,
                    "minimized",
                    r.x() + r.width() / 2.0,
                    r.y() + 80.0,
                    10.5,
                    Color::WHITE.with_alpha(150),
                    false,
                );
            }
        }
        let commit = Rect::new(
            overlay.x() + ow / 2.0 - 150.0,
            overlay.y() + 140.0,
            140.0,
            24.0,
        );
        let cancel = Rect::new(
            overlay.x() + ow / 2.0 + 10.0,
            overlay.y() + 140.0,
            140.0,
            24.0,
        );
        text.draw_center(
            &mut p,
            "Enter: switch",
            commit.x() + 70.0,
            commit.y() + 16.0,
            12.0,
            Color::WHITE.with_alpha(210),
            false,
        );
        text.draw_center(
            &mut p,
            "Escape: cancel",
            cancel.x() + 70.0,
            cancel.y() + 16.0,
            12.0,
            Color::WHITE.with_alpha(210),
            false,
        );
        app.hits.push(commit, "alttab-commit");
        app.hits.push(cancel, "alttab-cancel");
    }

    p.pop_clip();

    // Right control panel (opaque reading surface in Glass).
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
    let rw = rail.width() - 40.0;
    chrome::heading(text, &mut p, "Focused window", rx, rail.y() + 34.0, &pal);
    text.draw(
        &mut p,
        &text.fit(&app.focused_label(), 13.5, rw),
        rx,
        rail.y() + 58.0,
        13.5,
        pal.muted,
    );
    let mut y = rail.y() + 74.0;
    let thirds = (rw - 16.0) / 3.0;
    for (i, (label, id)) in [
        ("Minimize", "minimize"),
        ("Maximize", "maximize"),
        ("Close", "close"),
    ]
    .iter()
    .enumerate()
    {
        let r = Rect::new(rx + i as f32 * (thirds + 8.0), y, thirds, 36.0);
        let style = if *id == "close" {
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
            12.5,
        );
        app.hits.push(r, *id);
    }
    y += 46.0;
    for (i, (label, id)) in [
        ("Restore", "restore"),
        ("Pin all ws", "pin"),
        ("Move next ws", "move-next"),
    ]
    .iter()
    .enumerate()
    {
        let r = Rect::new(rx + i as f32 * (thirds + 8.0), y, thirds, 36.0);
        chrome::button(
            text,
            &mut p,
            r,
            label,
            Btn::Normal,
            &pal,
            r.contains(app.hover),
            12.0,
        );
        app.hits.push(r, *id);
    }
    y += 62.0;
    chrome::heading(text, &mut p, "Snap focused window", rx, y + 14.0, &pal);
    y += 30.0;
    // 3x3 snap grid + maximize/center row.
    let zones = [
        SnapZone::TopLeft,
        SnapZone::Top,
        SnapZone::TopRight,
        SnapZone::Left,
        SnapZone::Center,
        SnapZone::Right,
        SnapZone::BottomLeft,
        SnapZone::Bottom,
        SnapZone::BottomRight,
    ];
    let cell = (rw - 16.0) / 3.0;
    for (i, zone) in zones.iter().enumerate() {
        let r = Rect::new(
            rx + (i % 3) as f32 * (cell + 8.0),
            y + (i / 3) as f32 * 44.0,
            cell,
            36.0,
        );
        let short = match zone {
            SnapZone::TopLeft => "Top-left",
            SnapZone::Top => "Top",
            SnapZone::TopRight => "Top-right",
            SnapZone::Left => "Left",
            SnapZone::Center => "Center",
            SnapZone::Right => "Right",
            SnapZone::BottomLeft => "Bottom-left",
            SnapZone::Bottom => "Bottom",
            SnapZone::BottomRight => "Bottom-right",
            SnapZone::Maximize => "Maximize",
        };
        chrome::button(
            text,
            &mut p,
            r,
            short,
            Btn::Op,
            &pal,
            r.contains(app.hover),
            11.5,
        );
        app.hits.push(r, format!("snap:{}", zone.slug()));
    }
    y += 3.0 * 44.0 + 16.0;
    chrome::heading(text, &mut p, "Layout and focus", rx, y + 14.0, &pal);
    y += 30.0;
    let halves = (rw - 8.0) / 2.0;
    for (i, (label, id)) in [("Tile (master-stack)", "tile"), ("Cascade", "cascade")]
        .iter()
        .enumerate()
    {
        let r = Rect::new(rx + i as f32 * (halves + 8.0), y, halves, 38.0);
        chrome::button(
            text,
            &mut p,
            r,
            label,
            Btn::Normal,
            &pal,
            r.contains(app.hover),
            12.5,
        );
        app.hits.push(r, *id);
    }
    y += 48.0;
    for (i, (label, id)) in [
        ("Alt-Tab switcher", "alttab"),
        ("New sample window", "add-window"),
    ]
    .iter()
    .enumerate()
    {
        let r = Rect::new(rx + i as f32 * (halves + 8.0), y, halves, 38.0);
        chrome::button(
            text,
            &mut p,
            r,
            label,
            Btn::Normal,
            &pal,
            r.contains(app.hover),
            12.5,
        );
        app.hits.push(r, *id);
    }
    y += 48.0;
    let policy_label = format!("Focus policy: {}", app.wm.focus_policy.label());
    let r = Rect::new(rx, y, rw, 38.0);
    chrome::button(
        text,
        &mut p,
        r,
        &policy_label,
        Btn::Op,
        &pal,
        r.contains(app.hover),
        12.5,
    );
    app.hits.push(r, "policy");
    y += 56.0;
    text.draw(
        &mut p,
        &format!(
            "{} windows total - {} visible - gap {}px",
            app.wm.windows.len(),
            app.wm.visible_windows().len(),
            app.wm.gap
        ),
        rx,
        y + 12.0,
        12.0,
        pal.faint,
    );
    let _ = FocusPolicy::ClickToFocus;

    chrome::draw_statusbar(
        text,
        &mut p,
        w,
        h,
        &app.status,
        "Crabby WM preview - model only",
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
        state: "desktop".into(),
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
                if !["desktop", "alttab", "tiled"].contains(&v.as_str()) {
                    return Err(format!("unknown state {v:?} (desktop|alttab|tiled)"));
                }
                a.state = v;
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby WM - window management preview (model only)

Usage: crabby-wm [--theme light|dark|glass]
                 [--state desktop|alttab|tiled] [--render out.png]

  --theme <name>   Light, Dark or Glass (env CRABBY_WM_THEME)
  --state <name>   Seed state for QA
  --render <path>  Render one frame headlessly to a PNG and exit
                   (env CRABBY_WM_RENDER works too)
  --help           This text

Keys: Tab starts/steps Alt-Tab, Enter commits, Escape cancels,
1-4 switch workspaces. This preview renders the WM model with
sample windows; it does not manage real OS windows.
";

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-wm: {e}");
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
            std::env::var("CRABBY_WM_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_WM_RENDER").ok());
    let mut app = App::new(kind, &args.state);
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
        title: "Crabby WM (preview)".into(),
        width: 1280,
        height: 820,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-wm: {e}");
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
            Some(Event::Key {
                key, pressed: true, ..
            }) => match key {
                PKey::Tab => match &mut app.alt_tab {
                    Some(session) => session.step(true),
                    None => app.activate("alttab"),
                },
                PKey::Right | PKey::Down => {
                    if let Some(session) = &mut app.alt_tab {
                        session.step(true);
                    }
                }
                PKey::Left | PKey::Up => {
                    if let Some(session) = &mut app.alt_tab {
                        session.step(false);
                    }
                }
                PKey::Enter => {
                    if app.alt_tab.is_some() {
                        app.activate("alttab-commit");
                    }
                }
                PKey::Escape => {
                    if app.alt_tab.is_some() {
                        app.activate("alttab-cancel");
                    }
                }
                PKey::Char(c @ '1'..='4') => {
                    let index = c as usize - '1' as usize;
                    app.activate(&format!("workspace:{index}"));
                }
                _ => {}
            },
            _ => {}
        }
        let scale = window.scale_factor();
        let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
        let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
        draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
        window.present(fb.pixels(), pw, ph);
    }
}

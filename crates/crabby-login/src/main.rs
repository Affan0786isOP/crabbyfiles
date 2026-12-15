//! Crabby Login — login-screen preview on the Crabby UI engine
//! (own platform/render/text/theme crates, no frameworks, no new
//! dependencies, no emojis: icons are drawn vector shapes).
//!
//!   crabby-login [--theme light|dark|glass] [--demo]
//!                [--state signin|entry|failed|lockout|signed-in]
//!                [--render out.png]
//! Env equivalents: CRABBY_LOGIN_THEME / CRABBY_LOGIN_RENDER.
//!
//! SECURITY: this is a preview window. It does not authenticate
//! anyone, start a session, or handle real credentials. Typed
//! characters are discarded; only entry length is tracked for
//! the masked dots. Without `--demo`, sign-in always fails
//! closed (no auth backend wired). With `--demo`, a labelled
//! demo stub accepts any entry so the flow can be previewed.
//! Power buttons are refused stubs. See README.md.

mod chrome;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrome::{Btn, Hits, Text, CRAB, STATUS_H, TITLE_H};
use crabby_login::encode_png_argb;
use crabby_login::model::{
    default_sessions, AccessibilitySettings, AccountKind, DemoAuthenticator, LoginController,
    LoginPhase, LoginUser, PowerAction, SubmitResult, UnavailableAuthenticator, KEYBOARD_LAYOUTS,
};
use crabby_login::time::{civil_from_unix, discover_offset_min, format_date_long, format_time};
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
    demo: bool,
    reject_demo: bool,
    controller: LoginController,
    a11y: AccessibilitySettings,
    layout_index: usize,
    offset_min: i32,
    frozen_now: Option<i64>,
    start: Instant,
    base_unix: i64,
}

impl App {
    fn new(kind: ThemeKind, demo: bool, state: &str) -> Self {
        let offset_min = if demo { -300 } else { discover_offset_min().0 };
        let base_unix = if demo {
            DEMO_NOW_UNIX
        } else {
            crabby_login::now_unix()
        };
        let mut users = vec![
            LoginUser::new(
                "roshan",
                "Roshan Kumar Singh",
                AccountKind::Administrator,
                "Last signed in today",
            ),
            LoginUser::new(
                "family",
                "Family",
                AccountKind::Standard,
                "Session still running",
            ),
            LoginUser::new("guest", "Guest", AccountKind::Guest, "Temporary session"),
        ];
        users[1].session_running = true;
        users[1].default_session = 1;
        users[2].default_session = 0;
        let mut app = Self {
            kind,
            hover: Point::new(-10.0, -10.0),
            hits: Hits::default(),
            status: if demo {
                "Demo stub: any entry is accepted. Nothing is verified.".into()
            } else {
                "Preview only: no auth backend wired, sign-in fails closed.".into()
            },
            demo,
            reject_demo: false,
            controller: LoginController::new(users, default_sessions()),
            a11y: AccessibilitySettings::default(),
            layout_index: 0,
            offset_min,
            frozen_now: demo.then_some(DEMO_NOW_UNIX),
            start: Instant::now(),
            base_unix,
        };
        app.seed(state);
        app
    }

    fn now_unix(&self) -> i64 {
        self.frozen_now
            .unwrap_or_else(|| self.base_unix + self.start.elapsed().as_secs() as i64)
    }

    fn seed(&mut self, state: &str) {
        let now = self.now_unix();
        match state {
            "entry" => {
                for c in "password".chars() {
                    self.controller.entry.push(c);
                }
                self.controller.announcement =
                    "Password entered (length only). Press Sign in.".into();
            }
            "failed" => {
                self.reject_demo = true;
                for c in "wrong".chars() {
                    self.controller.entry.push(c);
                }
                let mut auth = DemoAuthenticator { reject_all: true };
                self.controller.submit(&mut auth, now);
                self.status = "Demo stub rejected the entry, to preview failure.".into();
            }
            "lockout" => {
                self.reject_demo = true;
                let mut auth = DemoAuthenticator { reject_all: true };
                for i in 0..3 {
                    for c in "wrong".chars() {
                        self.controller.entry.push(c);
                    }
                    self.controller.submit(&mut auth, now - 2 + i);
                }
                self.status = "Preview lockout after repeated demo failures.".into();
            }
            "signed-in" => {
                for c in "password".chars() {
                    self.controller.entry.push(c);
                }
                let mut auth = DemoAuthenticator { reject_all: false };
                self.controller.submit(&mut auth, now);
                self.status = "Demo sign-in. No session was started.".into();
            }
            _ => {}
        }
    }

    fn submit(&mut self) {
        let now = self.now_unix();
        let result = if self.demo {
            let mut auth = DemoAuthenticator {
                reject_all: self.reject_demo,
            };
            self.controller.submit(&mut auth, now)
        } else {
            let mut auth = UnavailableAuthenticator;
            self.controller.submit(&mut auth, now)
        };
        self.status = match result {
            SubmitResult::AcceptedDemo => {
                "Demo sign-in accepted. Nothing was verified, no session started.".into()
            }
            SubmitResult::Rejected {
                failures,
                lockout_secs,
            } => {
                if lockout_secs > 0 {
                    format!("Incorrect entry ({failures} failures). Locked out for {lockout_secs}s (preview).")
                } else {
                    format!("Incorrect entry ({failures} failures). Try again.")
                }
            }
            SubmitResult::BackendUnavailable => {
                "Sign-in unavailable: no authentication backend is wired (stub).".into()
            }
            SubmitResult::LockedOut { remaining_secs } => {
                format!("Too many attempts. Try again in {remaining_secs}s.")
            }
            SubmitResult::EntryTooShort => "Enter a password first.".into(),
            SubmitResult::SessionUnavailable => {
                "That session is unavailable in this preview.".into()
            }
        };
    }

    fn activate(&mut self, id: &str) {
        if let Some(name) = id.strip_prefix("theme:") {
            if let Some(k) = chrome::theme_from_str(name) {
                self.kind = k;
                self.status = format!("{} theme", chrome::theme_name(k));
            }
            return;
        }
        if let Some(n) = id.strip_prefix("user:") {
            if let Ok(i) = n.parse::<usize>() {
                if self.controller.select_user(i) {
                    self.status = format!(
                        "Selected {}. Entry cleared; preview only.",
                        self.controller
                            .current_user()
                            .map(|u| u.display_name.as_str())
                            .unwrap_or("")
                    );
                }
            }
            return;
        }
        if let Some(n) = id.strip_prefix("session:") {
            if let Ok(i) = n.parse::<usize>() {
                match self.controller.select_session(i) {
                    Ok(()) => {
                        self.status = format!(
                            "Session: {}.",
                            self.controller
                                .current_session()
                                .map(|s| s.label)
                                .unwrap_or("")
                        )
                    }
                    Err(e) => self.status = e,
                }
            }
            return;
        }
        if let Some(n) = id.strip_prefix("power:") {
            if let Ok(i) = n.parse::<usize>() {
                if let Some(action) = PowerAction::ALL.get(i) {
                    // Always a refused stub in the preview.
                    self.status = action.perform_stub().unwrap_err();
                }
            }
            return;
        }
        match id {
            "sign-in" => self.submit(),
            "sign-out" => {
                self.controller.sign_out_demo();
                self.status = "Signed out of the preview. No session was running.".into();
            }
            "reject-toggle" => {
                self.reject_demo = !self.reject_demo;
                self.status = if self.reject_demo {
                    "Demo stub will reject entries, to preview failure/lockout.".into()
                } else {
                    "Demo stub will accept any entry. It verifies nothing.".into()
                };
            }
            "caps" => {
                self.controller.caps_lock_warning = !self.controller.caps_lock_warning;
                self.status = "Caps Lock warning simulated for preview.".into();
            }
            "layout" => {
                self.layout_index = (self.layout_index + 1) % KEYBOARD_LAYOUTS.len();
                self.status = format!(
                    "Keyboard layout label: {} (preview only, not applied).",
                    KEYBOARD_LAYOUTS[self.layout_index]
                );
            }
            "a11y-large" => self.a11y.large_text = !self.a11y.large_text,
            "a11y-contrast" => self.a11y.high_contrast = !self.a11y.high_contrast,
            "a11y-motion" => self.a11y.reduce_motion = !self.a11y.reduce_motion,
            "a11y-reader" => self.a11y.screen_reader = !self.a11y.screen_reader,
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

fn draw(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let mut pal = chrome::palette(app.kind);
    if app.a11y.high_contrast {
        pal.muted = pal.ink;
        pal.faint = pal.muted;
    }
    let glass = app.kind == ThemeKind::Glass;
    app.hits.clear();
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    chrome::draw_background(&mut p, w, h, app.kind, &pal);
    chrome::draw_titlebar(
        text,
        &mut p,
        w,
        "Crabby Login",
        "Login screen preview - not a greeter, nothing is verified",
        app.kind,
        &pal,
        &mut app.hits,
    );

    let now = app.now_unix();
    let civil = civil_from_unix(now, app.offset_min);
    let big = if app.a11y.large_text { 1.18 } else { 1.0 };

    // Preview banner: impossible to mistake for a real greeter.
    let banner = Rect::new(16.0, TITLE_H + 14.0, w - 32.0, 38.0);
    p.rounded_rect(banner, 9.0, pal.warn.with_alpha(38));
    p.border(banner, 9.0, 1.0, pal.warn.with_alpha(140));
    text.draw_center(
        &mut p,
        "PREVIEW ONLY - this window does not authenticate anyone or start a session",
        w / 2.0,
        banner.y() + 24.0,
        13.5,
        pal.warn,
        true,
    );

    // Clock line.
    text.draw_center(
        &mut p,
        &format_time(&civil, true, false),
        w / 2.0,
        TITLE_H + 104.0,
        40.0 * big,
        pal.ink,
        true,
    );
    text.draw_center(
        &mut p,
        &format_date_long(&civil),
        w / 2.0,
        TITLE_H + 130.0,
        14.5,
        pal.muted,
        false,
    );

    // Main dialog: opaque in every theme, including Glass.
    let dialog = Rect::new(
        w / 2.0 - 470.0,
        TITLE_H + 150.0,
        940.0,
        h - TITLE_H - STATUS_H - 226.0,
    );
    p.shadow(
        dialog,
        16.0,
        Point::new(0.0, 6.0),
        18.0,
        Color::BLACK.with_alpha(50),
    );
    p.rounded_rect(dialog, 16.0, pal.paper);
    p.border(dialog, 16.0, 1.0, pal.border);
    let dx = dialog.x();
    let dy = dialog.y();

    if app.controller.phase == LoginPhase::SignedInDemo {
        chrome::crab_mark(&mut p, Point::new(w / 2.0, dy + 110.0), 34.0, CRAB);
        text.draw_center(
            &mut p,
            "Demo sign-in complete",
            w / 2.0,
            dy + 190.0,
            26.0,
            pal.ink,
            true,
        );
        let user = app
            .controller
            .current_user()
            .map(|u| u.display_name.clone())
            .unwrap_or_default();
        let session = app
            .controller
            .current_session()
            .map(|s| s.label)
            .unwrap_or("");
        text.draw_center(
            &mut p,
            &format!("{user} - {session} (preview)"),
            w / 2.0,
            dy + 220.0,
            15.0,
            pal.muted,
            false,
        );
        text.draw_center(
            &mut p,
            "The demo stub accepted the entry without verifying anything.",
            w / 2.0,
            dy + 252.0,
            13.5,
            pal.muted,
            false,
        );
        text.draw_center(
            &mut p,
            "No session was started and no credential was stored.",
            w / 2.0,
            dy + 274.0,
            13.5,
            pal.muted,
            false,
        );
        let r = Rect::new(w / 2.0 - 90.0, dy + dialog.height() - 76.0, 180.0, 44.0);
        chrome::button(
            text,
            &mut p,
            r,
            "Sign out (preview)",
            Btn::Accent,
            &pal,
            r.contains(app.hover),
            14.0,
        );
        app.hits.push(r, "sign-out");
    } else {
        // Left: user list.
        chrome::heading(text, &mut p, "Users (sample)", dx + 28.0, dy + 38.0, &pal);
        let users = app.controller.users.clone();
        let mut uy = dy + 56.0;
        for (i, user) in users.iter().enumerate() {
            let r = Rect::new(dx + 24.0, uy, 300.0, 74.0);
            let selected = i == app.controller.selected;
            p.rounded_rect(r, 12.0, if selected { pal.card_sel } else { pal.chip });
            if selected {
                p.border(r, 12.0, 1.8, CRAB);
            }
            let ac = Point::new(dx + 62.0, uy + 37.0);
            p.circle(ac, 24.0, if selected { CRAB } else { pal.muted });
            text.draw_center(
                &mut p,
                &user.initials(),
                ac.x,
                ac.y + 6.0,
                16.0,
                Color::WHITE,
                true,
            );
            text.draw_bold(
                &mut p,
                &text.fit(&user.display_name, 15.0, 210.0),
                dx + 100.0,
                uy + 30.0,
                15.0,
                pal.ink,
            );
            text.draw(
                &mut p,
                user.kind.label(),
                dx + 100.0,
                uy + 50.0,
                12.0,
                pal.muted,
            );
            text.draw(
                &mut p,
                &text.fit(&user.hint, 11.5, 210.0),
                dx + 100.0,
                uy + 66.0,
                11.5,
                pal.faint,
            );
            if user.session_running {
                p.circle(Point::new(dx + 306.0, uy + 16.0), 5.0, pal.good);
            }
            app.hits.push(r, format!("user:{i}"));
            uy += 86.0;
        }
        text.draw(
            &mut p,
            "Green dot: session already running (sample).",
            dx + 28.0,
            uy + 16.0,
            11.5,
            pal.faint,
        );

        // Center: selected user, entry, sign-in.
        let cx = dx + 356.0;
        let cw = 330.0;
        let user = app.controller.current_user().cloned();
        if let Some(user) = &user {
            let ac = Point::new(cx + cw / 2.0, dy + 86.0);
            p.circle(ac, 40.0, CRAB);
            text.draw_center(
                &mut p,
                &user.initials(),
                ac.x,
                ac.y + 9.0,
                26.0,
                Color::WHITE,
                true,
            );
            text.draw_center(
                &mut p,
                &user.display_name,
                cx + cw / 2.0,
                dy + 156.0,
                20.0 * big,
                pal.ink,
                true,
            );
            text.draw_center(
                &mut p,
                user.kind.label(),
                cx + cw / 2.0,
                dy + 178.0,
                12.5,
                pal.muted,
                false,
            );
        }
        // Password field: masked dots only, length tracked.
        let field = Rect::new(cx, dy + 198.0, cw, 48.0);
        p.rounded_rect(field, 10.0, pal.field);
        p.border(field, 10.0, 1.4, CRAB);
        if app.controller.entry.is_empty() {
            text.draw(
                &mut p,
                "Password (preview - discarded)",
                cx + 16.0,
                dy + 228.0,
                13.5,
                pal.faint,
            );
        } else {
            let dots = app.controller.entry.masked();
            text.draw(
                &mut p,
                &text.fit(&dots, 18.0, cw - 32.0),
                cx + 16.0,
                dy + 230.0,
                18.0,
                pal.ink,
            );
        }
        if app.controller.caps_lock_warning {
            text.draw(
                &mut p,
                "Caps Lock is on (simulated)",
                cx,
                dy + 266.0,
                12.5,
                pal.warn,
            );
        }
        let remaining = app.controller.lockout_remaining(now);
        let sign_in = Rect::new(cx, dy + 282.0, cw, 48.0);
        let label = if remaining > 0 {
            format!("Locked out - {remaining}s (preview)")
        } else if app.demo {
            "Sign in (demo stub)".into()
        } else {
            "Sign in (fails closed)".into()
        };
        chrome::button(
            text,
            &mut p,
            sign_in,
            &label,
            if remaining > 0 {
                Btn::Disabled
            } else {
                Btn::Accent
            },
            &pal,
            sign_in.contains(app.hover),
            15.0,
        );
        app.hits.push(sign_in, "sign-in");
        let announcement = app.controller.announcement.clone();
        for (i, line) in text.wrap(&announcement, 12.5, cw, 3).iter().enumerate() {
            text.draw_center(
                &mut p,
                line,
                cx + cw / 2.0,
                dy + 356.0 + i as f32 * 18.0,
                12.5,
                pal.muted,
                false,
            );
        }
        if app.demo {
            let r = Rect::new(cx, dy + dialog.height() - 58.0, cw, 38.0);
            chrome::button(
                text,
                &mut p,
                r,
                if app.reject_demo {
                    "Demo stub: rejecting entries"
                } else {
                    "Demo stub: accepting entries"
                },
                Btn::Op,
                &pal,
                r.contains(app.hover),
                12.5,
            );
            app.hits.push(r, "reject-toggle");
        } else {
            text.draw_center(
                &mut p,
                "No auth backend wired: sign-in fails closed.",
                cx + cw / 2.0,
                dy + dialog.height() - 34.0,
                12.0,
                pal.faint,
                false,
            );
        }

        // Right: session picker + options.
        let rx = dx + 714.0;
        let rw = dialog.width() - 714.0 - 24.0;
        chrome::heading(text, &mut p, "Session", rx, dy + 38.0, &pal);
        let sessions = app.controller.sessions.clone();
        let mut sy = dy + 56.0;
        for (i, session) in sessions.iter().enumerate() {
            let r = Rect::new(rx, sy, rw, 56.0);
            let selected = i == app.controller.selected_session;
            p.rounded_rect(r, 10.0, if selected { pal.card_sel } else { pal.chip });
            if selected {
                p.border(r, 10.0, 1.6, CRAB);
            }
            text.draw_bold(
                &mut p,
                &text.fit(session.label, 13.5, rw - 20.0),
                rx + 12.0,
                sy + 22.0,
                13.5,
                if session.available {
                    pal.ink
                } else {
                    pal.faint
                },
            );
            let sub = if session.available {
                session.description.to_string()
            } else {
                format!(
                    "Unavailable: {}",
                    session.unavailable_reason.unwrap_or("not wired")
                )
            };
            text.draw(
                &mut p,
                &text.fit(&sub, 11.0, rw - 20.0),
                rx + 12.0,
                sy + 42.0,
                11.0,
                pal.muted,
            );
            app.hits.push(r, format!("session:{i}"));
            sy += 64.0;
        }
        sy += 4.0;
        let layout_r = Rect::new(rx, sy, rw, 36.0);
        chrome::button(
            text,
            &mut p,
            layout_r,
            &format!("Keyboard: {}", KEYBOARD_LAYOUTS[app.layout_index]),
            Btn::Op,
            &pal,
            layout_r.contains(app.hover),
            12.5,
        );
        app.hits.push(layout_r, "layout");
        sy += 44.0;
        let caps_r = Rect::new(rx, sy, rw, 36.0);
        chrome::button(
            text,
            &mut p,
            caps_r,
            "Simulate Caps Lock",
            Btn::Op,
            &pal,
            caps_r.contains(app.hover),
            12.5,
        );
        app.hits.push(caps_r, "caps");
    }

    // Bottom row inside dialog width: power stubs + a11y.
    let by = dialog.y() + dialog.height() + 14.0;
    let mut bx = dialog.x();
    for (i, action) in PowerAction::ALL.iter().enumerate() {
        let r = Rect::new(bx, by, 150.0, 38.0);
        chrome::button(
            text,
            &mut p,
            r,
            &format!("{} (stub)", action.label()),
            Btn::Normal,
            &pal,
            r.contains(app.hover),
            13.0,
        );
        app.hits.push(r, format!("power:{i}"));
        bx += 162.0;
    }
    // Accessibility toggles sit right of the power buttons as
    // chips; they are preview settings for this window only.
    let ax = dialog.x() + 500.0;
    let toggles = [
        ("Large text", app.a11y.large_text, "a11y-large"),
        ("Contrast", app.a11y.high_contrast, "a11y-contrast"),
        ("No motion", app.a11y.reduce_motion, "a11y-motion"),
        ("Reader", app.a11y.screen_reader, "a11y-reader"),
    ];
    for (i, (label, on, id)) in toggles.iter().enumerate() {
        let r = Rect::new(ax + i as f32 * 112.0, by, 104.0, 38.0);
        chrome::button(
            text,
            &mut p,
            r,
            label,
            if *on { Btn::Selected } else { Btn::Normal },
            &pal,
            r.contains(app.hover),
            12.0,
        );
        app.hits.push(r, *id);
    }
    let _ = glass;

    chrome::draw_statusbar(
        text,
        &mut p,
        w,
        h,
        &app.status,
        "Crabby Login preview - fails closed",
        app.kind,
        &pal,
    );
}

// ---------- args + main ----------

struct Args {
    theme: Option<ThemeKind>,
    render: Option<String>,
    demo: bool,
    state: String,
    help: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        theme: None,
        render: None,
        demo: false,
        state: "signin".into(),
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
            "--demo" => a.demo = true,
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
                if !["signin", "entry", "failed", "lockout", "signed-in"].contains(&v.as_str()) {
                    return Err(format!("unknown state {v:?}"));
                }
                a.state = v;
                a.demo = true;
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(a)
}

const HELP: &str = "\
Crabby Login - login screen preview (not a greeter)

Usage: crabby-login [--theme light|dark|glass] [--demo]
                    [--state signin|entry|failed|lockout|signed-in]
                    [--render out.png]

  --theme <name>   Light, Dark or Glass (env CRABBY_LOGIN_THEME)
  --demo           Frozen clock and labelled demo auth stub
                   (accepts any entry, verifies nothing)
  --state <name>   Seed a preview state (implies --demo)
  --render <path>  Render one frame headlessly to a PNG and exit
                   (env CRABBY_LOGIN_RENDER works too)
  --help           This text

Security: this window does not authenticate anyone, start a
session, or handle real credentials. Typed characters are
discarded; only entry length is tracked. Without --demo,
sign-in always fails closed. Power buttons are refused stubs.
";

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-login: {e}");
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
            std::env::var("CRABBY_LOGIN_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_LOGIN_RENDER").ok());
    let demo = args.demo || render.is_some();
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
        title: "Crabby Login (preview)".into(),
        width: 1280,
        height: 820,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-login: {e}");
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
                // Counted for the masked dots, then discarded.
                if app.controller.phase == LoginPhase::SigningIn {
                    for c in s.chars() {
                        app.controller.entry.push(c);
                    }
                }
            }
            Some(Event::Key {
                key, pressed: true, ..
            }) => match key {
                PKey::Backspace => app.controller.entry.backspace(),
                PKey::Enter => app.submit(),
                PKey::Escape => app.controller.entry.clear(),
                PKey::Tab => {
                    let next = (app.controller.selected + 1) % app.controller.users.len().max(1);
                    app.activate(&format!("user:{next}"));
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

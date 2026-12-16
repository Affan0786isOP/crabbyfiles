//! Crabby Agent Host — the GUI approval window for the Crabby
//! semantic action bus, hosting MCP over stdio on a side thread.
//!
//!   crabby-agent-host [--theme light|dark|glass] [--demo]
//!                     [--render out.png] [host options...]
//!
//! Host options are exactly `crabby-agent-mcp`'s (grants, roots,
//! audit, capability flags); see `--help`. Two differences:
//! live suite-app hosting is ON by default here (`--no-live`
//! opts out to demo/empty facades), and confirmation-gated
//! mutations defer to this window instead of expiring: the
//! agent gets a plan + single-use token, the human approves or
//! denies here, and the agent re-presents the token to execute
//! exactly once before expiry. The agent channel has no
//! approval verb; nothing in this window is agent-reachable.
//!
//! Stdout is MCP-protocol-only; diagnostics go to stderr.
//! Keyboard: A approve, D deny, Up/Down select request,
//! T cycle theme. Enter deliberately does nothing: approving
//! must be a deliberate key, not a reflex.

use std::io::{stdin, stdout, BufReader};
use std::path::PathBuf;
use std::time::Duration;

use chrome::{Btn, Hits, Pal, Text, CRAB, STATUS_H, TITLE_H};
use crabby_agent::live::SharedHost;
use crabby_agent::{default_audit_file, now_unix, usage, HostOptions};
use crabby_agent_host::{demo_requests, encode_png_argb, wrap_text, RequestView};
use crabby_suite_ui::chrome;
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

struct App {
    kind: ThemeKind,
    hover: Point,
    hits: Hits,
    status: String,
    demo: bool,
    live: bool,
    actor: String,
    grants: Vec<String>,
    action_count: usize,
    requests: Vec<RequestView>,
    selected: usize,
    audit: Vec<String>,
    shared: Option<SharedHost>,
}

impl App {
    fn refresh(&mut self) {
        let now = now_unix();
        if let Some(shared) = &self.shared {
            self.requests = shared
                .pending_requests(now)
                .iter()
                .map(RequestView::from_request)
                .collect();
            self.audit = shared.audit_tail(4);
            self.action_count = shared.action_count();
        }
        if self.selected >= self.requests.len() {
            self.selected = self.requests.len().saturating_sub(1);
        }
    }

    fn decide(&mut self, approve: bool) {
        let Some(request) = self.requests.get(self.selected).cloned() else {
            return;
        };
        if self.demo {
            self.requests.remove(self.selected);
            self.status = format!(
                "Demo: {} {} (nothing executed; demo requests are seeded)",
                if approve { "approved" } else { "denied" },
                request.action_id
            );
            self.selected = self.selected.min(self.requests.len().saturating_sub(1));
            return;
        }
        let Some(shared) = &self.shared else { return };
        let now = now_unix();
        let result = if approve {
            shared.approve(&request.token, now)
        } else {
            shared.deny(&request.token, now)
        };
        self.status = match result {
            Ok(()) if approve => format!(
                "Approved {}. The agent must re-present its token before expiry to execute once.",
                request.action_id
            ),
            Ok(()) => format!(
                "Denied {}. The token can no longer execute.",
                request.action_id
            ),
            Err(e) => format!(
                "Could not {} {}: {e}",
                if approve { "approve" } else { "deny" },
                request.action_id
            ),
        };
        self.refresh();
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
        if let Some(n) = id.strip_prefix("request:") {
            if let Ok(i) = n.parse::<usize>() {
                self.selected = i.min(self.requests.len().saturating_sub(1));
            }
            return;
        }
        match id {
            "approve" => self.decide(true),
            "deny" => self.decide(false),
            _ => {}
        }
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
        "Crabby Agent Host",
        "Approval window and MCP host for the semantic action bus",
        app.kind,
        &pal,
        &mut app.hits,
    );

    let margin = 16.0;
    let top = TITLE_H + 14.0;
    let audit_h = 92.0;
    let content_h = h - STATUS_H - top - audit_h - 26.0;
    let queue_w = 308.0;
    draw_queue(
        app, text, &mut p, margin, top, queue_w, content_h, &pal, glass,
    );
    let detail_x = margin + queue_w + 14.0;
    draw_detail(
        app,
        text,
        &mut p,
        detail_x,
        top,
        w - detail_x - margin,
        content_h,
        &pal,
        glass,
    );
    draw_audit(
        app,
        text,
        &mut p,
        margin,
        top + content_h + 12.0,
        w - margin * 2.0,
        audit_h,
        &pal,
        glass,
    );

    let right = if app.demo {
        "DEMO DATA - seeded requests, nothing executes".to_string()
    } else {
        format!(
            "{} actions - actor {} - {} - grants {}",
            app.action_count,
            app.actor,
            if app.live {
                "live app state"
            } else {
                "demo app state (--no-live)"
            },
            if app.grants.is_empty() {
                "none (deny by default)".to_string()
            } else {
                app.grants.join(", ")
            }
        )
    };
    chrome::draw_statusbar(
        text,
        &mut p,
        w,
        h,
        &app.status.clone(),
        &right,
        app.kind,
        &pal,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_queue(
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
    let r = Rect::new(x, y, w, h);
    chrome::card(p, r, pal, glass);
    chrome::heading(text, p, "Pending approvals", x + 16.0, y + 30.0, pal);
    let count = app.requests.len();
    let pill = format!("{count} waiting");
    let pw = text.width(&pill, 11.5) + 20.0;
    let pr = Rect::new(x + w - pw - 14.0, y + 14.0, pw, 24.0);
    p.rounded_rect(pr, 12.0, if count > 0 { CRAB } else { pal.chip });
    text.draw_center(
        p,
        &pill,
        pr.x() + pw / 2.0,
        y + 30.0,
        11.5,
        if count > 0 { Color::WHITE } else { pal.muted },
        true,
    );

    if count == 0 {
        let lines = text.wrap(
            "No agent is waiting for approval. Confirmation-gated mutations will appear here with their exact plan and arguments before anything executes.",
            13.0,
            w - 32.0,
            6,
        );
        for (i, line) in lines.iter().enumerate() {
            text.draw(
                p,
                line,
                x + 16.0,
                y + 66.0 + i as f32 * 20.0,
                13.0,
                pal.muted,
            );
        }
        let lines = text.wrap(
            "Connect an MCP client to this process over stdio. Grants are deny-by-default and come from launch flags only.",
            12.5,
            w - 32.0,
            5,
        );
        let base = y + 66.0 + 6.0 * 20.0 + 14.0;
        for (i, line) in lines.iter().enumerate() {
            text.draw(p, line, x + 16.0, base + i as f32 * 19.0, 12.5, pal.faint);
        }
        return;
    }

    let now = now_unix();
    let mut cy = y + 52.0;
    for (i, request) in app.requests.iter().enumerate() {
        if cy + 74.0 > y + h - 10.0 {
            text.draw(
                p,
                &format!("+ {} more waiting", count - i),
                x + 16.0,
                cy + 18.0,
                12.5,
                pal.muted,
            );
            break;
        }
        let row = Rect::new(x + 10.0, cy, w - 20.0, 68.0);
        let selected = i == app.selected;
        if selected {
            p.rounded_rect(row, 10.0, pal.card_sel);
            p.border(row, 10.0, 1.4, CRAB);
        } else if row.contains(app.hover) {
            p.rounded_rect(row, 10.0, pal.hover);
        }
        // Warning dot: a gated mutation is waiting on a human.
        p.rounded_rect(Rect::new(row.x() + 14.0, cy + 16.0, 10.0, 10.0), 5.0, CRAB);
        let title = text.fit(&request.action_id, 14.5, w - 110.0);
        text.draw_bold(p, &title, row.x() + 34.0, cy + 26.0, 14.5, pal.ink);
        let left = request.seconds_left(now);
        let expiry = format!("{left}s");
        text.draw_right(
            p,
            &expiry,
            row.right() - 14.0,
            cy + 26.0,
            12.5,
            if left <= 20 { pal.danger } else { pal.muted },
            left <= 20,
        );
        let sub = text.fit(
            &format!("{} - {}", request.actor, request.description),
            12.5,
            w - 64.0,
        );
        text.draw(p, &sub, row.x() + 34.0, cy + 48.0, 12.5, pal.muted);
        app.hits.push(row, format!("request:{i}"));
        cy += 76.0;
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
    let r = Rect::new(x, y, w, h);
    chrome::card(p, r, pal, glass);
    // Reading surface stays opaque even in Glass.
    let inner = Rect::new(x + 1.0, y + 1.0, w - 2.0, h - 2.0);
    if glass {
        p.rounded_rect(inner, 11.0, pal.paper);
    }

    let Some(request) = app.requests.get(app.selected).cloned() else {
        chrome::heading(text, p, "Nothing to approve", x + 20.0, y + 34.0, pal);
        let lines = text.wrap(
            "When an agent asks for a confirmation-gated mutation, this panel shows the exact actor, action, plan and arguments. Approving here does not execute anything by itself: it arms the agent's single-use, plan-bound token, and the agent must re-present it before expiry. Denying kills the token.",
            13.5,
            w - 40.0,
            8,
        );
        for (i, line) in lines.iter().enumerate() {
            text.draw(
                p,
                line,
                x + 20.0,
                y + 68.0 + i as f32 * 21.0,
                13.5,
                pal.muted,
            );
        }
        let lines = text.wrap(
            "Read-only and ungated granted actions run without a prompt and are recorded in the audit log below. Every mutation returns an undo token where an exact inverse exists.",
            13.0,
            w - 40.0,
            6,
        );
        let base = y + 68.0 + 8.0 * 21.0 + 16.0;
        for (i, line) in lines.iter().enumerate() {
            text.draw(p, line, x + 20.0, base + i as f32 * 20.0, 13.0, pal.faint);
        }
        return;
    };

    let now = now_unix();
    let left = request.seconds_left(now);
    chrome::heading(text, p, "Approval requested", x + 20.0, y + 34.0, pal);
    let expiry = format!("expires in {left}s");
    text.draw_right(
        p,
        &expiry,
        x + w - 20.0,
        y + 34.0,
        13.0,
        if left <= 20 { pal.danger } else { pal.muted },
        left <= 20,
    );

    let mut cy = y + 62.0;
    let field = |p: &mut Painter, label: &str, value: &str, cy: f32, bold: bool| {
        text.draw(p, label, x + 20.0, cy, 11.5, pal.faint);
        let shown = text.fit(value, 14.0, w - 150.0);
        if bold {
            text.draw_bold(p, &shown, x + 130.0, cy, 14.0, pal.ink);
        } else {
            text.draw(p, &shown, x + 130.0, cy, 14.0, pal.ink);
        }
    };
    field(p, "ACTOR", &request.actor, cy, false);
    cy += 26.0;
    field(p, "ACTION", &request.action_id, cy, true);
    cy += 26.0;
    field(
        p,
        "PLAN HASH",
        &format!("{}...", request.plan_hash_short),
        cy,
        false,
    );
    cy += 34.0;

    text.draw(p, "WHAT WILL HAPPEN", x + 20.0, cy, 11.5, pal.faint);
    cy += 22.0;
    for line in text.wrap(&request.description, 14.0, w - 40.0, 3) {
        text.draw(p, &line, x + 20.0, cy, 14.0, pal.ink);
        cy += 21.0;
    }
    cy += 8.0;
    text.draw(p, "PLAN", x + 20.0, cy, 11.5, pal.faint);
    cy += 22.0;
    for line in text.wrap(&request.plan, 13.5, w - 40.0, 3) {
        text.draw(p, &line, x + 20.0, cy, 13.5, pal.ink);
        cy += 20.0;
    }
    cy += 10.0;
    text.draw(
        p,
        if request.arguments_truncated {
            "ARGUMENTS (TRUNCATED - see label in text)"
        } else {
            "ARGUMENTS (EXACT)"
        },
        x + 20.0,
        cy,
        11.5,
        if request.arguments_truncated {
            pal.danger
        } else {
            pal.faint
        },
    );
    cy += 10.0;
    // Arguments box: opaque field surface, mono-feel via size.
    let btn_h = 48.0;
    let box_h = (y + h - btn_h - 28.0 - cy).max(60.0);
    let box_r = Rect::new(x + 20.0, cy, w - 40.0, box_h);
    p.rounded_rect(box_r, 9.0, pal.field);
    p.border(box_r, 9.0, 1.0, pal.border);
    let cols = ((w - 64.0) / 7.4) as usize;
    let max_lines = ((box_h - 20.0) / 19.0) as usize;
    let lines = wrap_text(&request.arguments, cols, max_lines);
    let shown_chars: usize = lines.iter().map(|l| l.chars().count()).sum();
    for (i, line) in lines.iter().enumerate() {
        text.draw(
            p,
            line,
            x + 32.0,
            cy + 26.0 + i as f32 * 19.0,
            13.0,
            pal.ink,
        );
    }
    if shown_chars + lines.len() < request.arguments.chars().count() {
        text.draw(
            p,
            "[more argument text below the fold - deny if you cannot verify it]",
            x + 32.0,
            cy + box_h - 10.0,
            11.5,
            pal.danger,
        );
    }

    // Approve / Deny with generous padding; deny is never the
    // accent-styled reflex target.
    let btn_y = y + h - btn_h - 16.0;
    let btn_w = ((w - 56.0) / 2.0).min(280.0);
    let deny_r = Rect::new(x + 20.0, btn_y, btn_w, btn_h);
    let approve_r = Rect::new(x + w - 20.0 - btn_w, btn_y, btn_w, btn_h);
    chrome::button(
        text,
        p,
        deny_r,
        "Deny  (D)",
        Btn::Danger,
        pal,
        deny_r.contains(app.hover),
        15.0,
    );
    chrome::button(
        text,
        p,
        approve_r,
        "Approve  (A)",
        Btn::Accent,
        pal,
        approve_r.contains(app.hover),
        15.0,
    );
    app.hits.push(deny_r, "deny");
    app.hits.push(approve_r, "approve");
}

#[allow(clippy::too_many_arguments)]
fn draw_audit(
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
    let r = Rect::new(x, y, w, h);
    chrome::card(p, r, pal, glass);
    if glass {
        p.rounded_rect(
            Rect::new(x + 1.0, y + 1.0, w - 2.0, h - 2.0),
            11.0,
            pal.paper,
        );
    }
    text.draw_bold(p, "Recent audit", x + 16.0, y + 26.0, 13.0, pal.ink);
    if app.audit.is_empty() {
        text.draw(
            p,
            if app.demo {
                "Demo mode: no host, no audit log."
            } else {
                "No agent activity yet this session. Attempts, approvals and denials are recorded here and in the persistent audit log."
            },
            x + 16.0,
            y + 52.0,
            12.5,
            pal.muted,
        );
        return;
    }
    for (i, line) in app.audit.iter().take(3).enumerate() {
        let shown = text.fit(line, 12.5, w - 32.0);
        text.draw(
            p,
            &shown,
            x + 16.0,
            y + 50.0 + i as f32 * 19.0,
            12.5,
            pal.muted,
        );
    }
}

struct GuiArgs {
    theme: Option<ThemeKind>,
    render: Option<String>,
    demo: bool,
    no_live: bool,
    help: bool,
    host_args: Vec<String>,
}

fn parse_gui_args(args: &[String]) -> Result<GuiArgs, String> {
    let mut out = GuiArgs {
        theme: None,
        render: None,
        demo: false,
        no_live: false,
        help: false,
        host_args: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        match key.as_str() {
            "--help" | "-h" => out.help = true,
            "--demo" => out.demo = true,
            "--no-live" => out.no_live = true,
            "--theme" => {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i).cloned().ok_or("--theme needs a value")?
                    }
                };
                out.theme = Some(
                    chrome::theme_from_str(&v)
                        .ok_or_else(|| format!("unknown theme {v:?} (light|dark|glass)"))?,
                );
            }
            "--render" => {
                out.render = Some(match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i).cloned().ok_or("--render needs a path")?
                    }
                });
            }
            _ => {
                // Host option: pass through verbatim (including
                // its value, which HostOptions::parse consumes).
                out.host_args.push(arg.clone());
            }
        }
        i += 1;
    }
    Ok(out)
}

fn help_text() -> String {
    format!(
        "Crabby Agent Host - GUI approval window + MCP stdio hosting\n\n\
         Usage: crabby-agent-host [--theme light|dark|glass] [--demo]\n\
         \x20                        [--render out.png] [--no-live] [host options]\n\n\
         \x20 --theme <name>  Start in Light, Dark or Glass (default light;\n\
         \x20                 env CRABBY_AGENT_HOST_THEME works too)\n\
         \x20 --demo          Seeded pending requests, labelled DEMO DATA;\n\
         \x20                 no host, no MCP, nothing executes\n\
         \x20 --render <path> Render one frame headlessly to a PNG and exit\n\
         \x20                 (demo state)\n\
         \x20 --no-live       Host demo/empty app facades instead of the\n\
         \x20                 real suite stores (live hosting is the\n\
         \x20                 default in this window; --live-dir still works)\n\n\
         Confirmation-gated mutations defer to this window: approve or\n\
         deny with the buttons or A/D keys; the agent then re-presents\n\
         its single-use token to execute once before expiry. Stdout is\n\
         MCP-protocol-only. --preapprove-confirmations is refused here:\n\
         with a window attached, the human is the approver (use\n\
         crabby-agent-mcp for unattended operation).\n\n{}",
        usage()
    )
}

fn main() {
    platform::enable_dpi_awareness();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let gui = match parse_gui_args(&raw) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("crabby-agent-host: {e}");
            std::process::exit(2);
        }
    };
    if gui.help {
        eprintln!("{}", help_text());
        return;
    }
    let kind = gui
        .theme
        .or_else(|| {
            std::env::var("CRABBY_AGENT_HOST_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let demo = gui.demo || gui.render.is_some();
    let text = Text::load();

    let mut app = App {
        kind,
        hover: Point::new(-10.0, -10.0),
        hits: Hits::default(),
        status: if demo {
            "Demo data: seeded approval requests. Approve/deny executes nothing.".into()
        } else {
            "Waiting for an MCP client on stdio. Grants are deny-by-default.".into()
        },
        demo,
        live: !gui.no_live,
        actor: "agent".into(),
        grants: Vec::new(),
        action_count: 0,
        requests: if demo {
            demo_requests(now_unix())
        } else {
            Vec::new()
        },
        selected: 0,
        audit: Vec::new(),
        shared: None,
    };

    if !demo {
        let mut opts = match HostOptions::parse(&gui.host_args) {
            Ok(opts) => opts,
            Err(e) => {
                eprintln!("crabby-agent-host: {e}");
                std::process::exit(2);
            }
        };
        if opts.preapprove_confirmations {
            eprintln!(
                "crabby-agent-host: --preapprove-confirmations is refused with the approval \
                 window attached; use crabby-agent-mcp for unattended operation"
            );
            std::process::exit(2);
        }
        if gui.no_live {
            opts.live = false;
            opts.live_dir = None;
        } else {
            opts.live = true;
        }
        app.live = opts.live;
        app.actor = opts.actor.clone();
        app.grants = opts.grants.clone();
        if opts.audit_file.is_none() && !opts.no_audit_file {
            match default_audit_file() {
                Some(path) => {
                    if let Some(parent) = path.parent() {
                        if let Err(e) = std::fs::create_dir_all(parent) {
                            eprintln!(
                                "crabby-agent-host: cannot create audit dir {}: {e} \
                                 (pass --audit-file or --no-audit-file)",
                                parent.display()
                            );
                            std::process::exit(2);
                        }
                    }
                    opts.audit_file = Some(path);
                }
                None => {
                    eprintln!(
                        "crabby-agent-host: no per-user data directory for the audit log \
                         (pass --audit-file or --no-audit-file)"
                    );
                    std::process::exit(2);
                }
            }
        }
        let host = match opts.build_host() {
            Ok(h) => h,
            Err(e) => {
                eprintln!("crabby-agent-host: {e}");
                std::process::exit(2);
            }
        };
        let shared = SharedHost::new(host);
        let session = match shared.open_session(opts.actor.clone(), opts.grants.clone()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("crabby-agent-host: {e}");
                std::process::exit(2);
            }
        };
        eprintln!(
            "crabby-agent-host: {} actions, actor={:?}, grants={:?} (deny by default), \
             live={}, audit={}",
            shared.action_count(),
            opts.actor,
            opts.grants,
            opts.live,
            opts.audit_file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "in-memory only (--no-audit-file)".to_string())
        );
        app.action_count = shared.action_count();
        let mcp_host = shared.clone();
        std::thread::spawn(move || {
            let input = BufReader::new(stdin());
            if let Err(e) = mcp_host.serve_mcp_stdio(&session, input, stdout(), &now_unix) {
                eprintln!("crabby-agent-host: MCP stdio ended: {e}");
            }
        });
        app.shared = Some(shared);
        app.refresh();
    }

    if let Some(path) = &gui.render {
        let (w, h) = (1280u32, 820u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&mut app, &text, &mut fb, w as f32, h as f32, 1.0);
        let png = encode_png_argb(fb.pixels(), w, h);
        if let Some(parent) = PathBuf::from(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(path, png).expect("write screenshot png");
        eprintln!("rendered {path} ({w}x{h})");
        return;
    }

    let config = WindowConfig {
        title: "Crabby Agent Host".into(),
        width: 1180,
        height: 780,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-agent-host: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut dirty = true;
    let mut last_refresh = std::time::Instant::now();
    loop {
        match window.next_event(Duration::from_millis(200)) {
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
            Some(Event::Key {
                key, pressed: true, ..
            }) => {
                match key {
                    PKey::Char(c) if c.eq_ignore_ascii_case(&'a') => app.decide(true),
                    PKey::Char(c) if c.eq_ignore_ascii_case(&'d') => app.decide(false),
                    PKey::Char(c) if c.eq_ignore_ascii_case(&'t') => {
                        app.kind = match app.kind {
                            ThemeKind::Light => ThemeKind::Dark,
                            ThemeKind::Dark => ThemeKind::Glass,
                            ThemeKind::Glass => ThemeKind::Light,
                        };
                        app.status = format!("{} theme", chrome::theme_name(app.kind));
                    }
                    PKey::Up => {
                        app.selected = app.selected.saturating_sub(1);
                    }
                    PKey::Down => {
                        if app.selected + 1 < app.requests.len() {
                            app.selected += 1;
                        }
                    }
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        if last_refresh.elapsed() >= Duration::from_millis(500) {
            last_refresh = std::time::Instant::now();
            let before = app.requests.len();
            app.refresh();
            if app.requests.len() != before && !app.requests.is_empty() {
                app.status = format!(
                    "{} approval request(s) waiting. Review the exact plan and arguments, then Approve (A) or Deny (D).",
                    app.requests.len()
                );
            }
            dirty = true; // countdowns tick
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
}

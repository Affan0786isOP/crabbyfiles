//! Crabby Shell v1 — taskbar, start-menu launcher, task manager,
//! control center and utility shortcuts, rendered with the Crabby
//! UI engine (own platform/render/text/theme crates, no frameworks).
//!
//! Linux-first: apps from `.desktop` files, processes from `/proc`.
//! Shell services (docs/SHELL_SERVICES.md): a real
//! org.freedesktop.Notifications D-Bus server, portal/X11
//! screenshots, persistent clipboard + notification history,
//! Alt-Tab/workspaces model, and Quick Settings wired to
//! nmcli/rfkill/wpctl/backlight where present. Honest limits:
//! the window list is launched-this-session until a WM feeds
//! EWMH client lists in; the shell is not the window manager.
//!
//! P0 basics: customizable taskbar/Start (config file, see
//! `ShellConfig`), crab mark drawn from the same geometry as the
//! generated SVG, notification center (with validated action
//! buttons), clipboard history (real platform clipboard,
//! sensitive entries masked in the panel), PNG screenshot
//! (shell framebuffer only today, not other windows; agent
//! access gated by a separate permission, see `agent`), and a
//! calculator. Agent API: `crabby_shell::agent` library facade
//! with permissions/confirmation/audit, not a network/MCP
//! endpoint.
//!
//! Suite registration: every Crabby app/tool is registered once in
//! `crabby_shell::suite::SUITE_APPS` and surfaces here in the Start
//! launcher (category chips + search), the taskbar pinned defaults
//! and the Suite category view, merged with discovered `.desktop`
//! apps (suite entries de-duplicate their packaged desktop files).
//! Launch resolves sibling binaries next to the shell executable
//! first, then `PATH`; Task Manager / Calculator / Clipboard fall
//! back to the built-in shell views when not installed yet.
//!
//! CLI: `crabby-shell [--view=<view>] [--list-suite]`
//! Env hooks for screenshots/tests:
//!   CRABBY_SHELL_VIEW=launcher|tasks|control|settings|utilities|suite|
//!                     notifications|clipboard|calculator
//!   CRABBY_SHELL_THEME=light|dark|glass   (QA override)
//!   CRABBY_SHELL_QUERY=<text>             (launcher search seed)
//!   CRABBY_SHELL_CATEGORY=<category|installed> (launcher chip seed)
//!   CRABBY_SHELL_RENDER=/path/out.ppm  (headless render, then exit;
//!                     seeds demo notifications/clipboard for QA)
//!   CRABBY_SHELL_CONFIG=/path/config   CRABBY_SCREENSHOT_DIR=/path
//!   CRABBY_SETTINGS_CATEGORY=display|sound|network|power|storage|
//!     bluetooth|printers|default-apps|startup|personalization|
//!     gaming|users|time|update|privacy|accessibility
//!   CRABBY_SETTINGS_FILE=/path/settings.toml (isolated preferences)
//!   CRABBY_SETTINGS_CONFIRM=<row-id>  (seed the confirmation dialog
//!                     for screenshot QA, e.g. storage.empty_trash)
//!   CRABBY_SETTINGS_QUERY=<text>  (seed Settings search)
//!   CRABBY_SETTINGS_SCROLL=<n>    (seed Settings scroll offset)
//!   CRABBY_SETTINGS_LINK=settings://<category>/<row-id> (deep-link)
//!   CRABBY_SHELL_RENDER=/path/out.ppm  (headless render, then exit)
//!
//! Semantic agent CLI (same row ids as the UI; writes need
//! Privacy > Agent access, consequential ones need --confirm):
//!   crabby-shell settings list [category] | get <id> |
//!     set <id> <value> [--confirm] |
//!     reset [id|category:Name] [--confirm] | --json

use std::cell::RefCell;
use std::collections::HashMap;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crabby_shell::capture::{capture_to_file, CaptureMode, CaptureOutcome};
use crabby_shell::quick;
use crabby_shell::services::{ServiceCommand, ServiceEvent};
use crabby_shell::settings::{
    self, Action, AgentApi, AgentPermissions, Category, Confirmation, Effect, RowKind, Settings,
    Snapshot,
};
use crabby_shell::settings_registry;
use crabby_shell::workspaces::{AltTabSession, WorkspaceManager};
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
        // Same discovery as the explorer (Arch layouts included),
        // embedded subset as last resort — never blank text.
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
    Notifications,
    Clipboard,
    Calculator,
    Quick,
}

struct Shell {
    theme: Theme,
    view: View,
    apps: Vec<LauncherApp>,
    query: String,
    filter: LauncherFilter,
    selected: usize,
    page: usize,
    procs: Vec<ProcInfo>,
    prev_ticks: HashMap<u32, u64>,
    cpu_pct: HashMap<u32, f32>,
    proc_selected: Option<u32>,
    launched: Vec<String>,
    config: ShellConfig,
    notifications: NotificationCenter,
    clipboard: ClipboardHistory,
    calc: Calculator,
    pending_clipboard_set: Option<String>,
    want_clipboard_read: bool,
    pending_screenshot: Option<CaptureMode>,
    workspaces: WorkspaceManager,
    alt_tab: Option<AltTabSession>,
    service_events: Option<std::sync::mpsc::Receiver<ServiceEvent>>,
    service_cmds: Option<std::sync::mpsc::Sender<ServiceCommand>>,
    toast: Option<(u64, Instant)>,
    capture_rx: Option<std::sync::mpsc::Receiver<Result<CaptureOutcome, String>>>,
    next_window_id: u64,
    settings: Settings,
    category: Category,
    snapshot: Snapshot,
    pending_confirm: Option<PendingConfirm>,
    /// Settings search text (empty = category browsing).
    settings_query: String,
    /// First visible Settings row index (scroll offset).
    settings_scroll: usize,
    status: String,
    last_refresh: Instant,
    hover: Point,
    /// Desktop icon selection (single click) + last click for
    /// double-click-to-launch, like a real desktop.
    desktop_selected: Option<usize>,
    desktop_last_click: Option<(usize, Instant)>,
    /// Start-menu power menu + pending power confirmation.
    power_menu: bool,
    power_confirm: Option<PowerAction>,
    /// Mouse-down point for pressed states (cleared on MouseUp).
    pressed: Option<Point>,
}

/// Session power actions offered by the Start menu. Every one is
/// confirmation-gated and runs a real system command; failures are
/// reported in the status pill, never faked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PowerAction {
    Sleep,
    Restart,
    ShutDown,
    SignOut,
}
impl PowerAction {
    const ALL: [PowerAction; 4] = [
        PowerAction::Sleep,
        PowerAction::Restart,
        PowerAction::ShutDown,
        PowerAction::SignOut,
    ];
    fn label(self) -> &'static str {
        match self {
            PowerAction::Sleep => "Sleep",
            PowerAction::Restart => "Restart",
            PowerAction::ShutDown => "Shut down",
            PowerAction::SignOut => "Sign out",
        }
    }
    fn detail(self) -> &'static str {
        match self {
            PowerAction::Sleep => "Suspend this session to RAM",
            PowerAction::Restart => "Close apps and restart the computer",
            PowerAction::ShutDown => "Close apps and power off",
            PowerAction::SignOut => "End this desktop session",
        }
    }
    /// (program, args); loginctl needs the session id at runtime.
    fn argv(self) -> Vec<String> {
        match self {
            PowerAction::Sleep => vec!["systemctl".into(), "suspend".into()],
            PowerAction::Restart => vec!["systemctl".into(), "reboot".into()],
            PowerAction::ShutDown => vec!["systemctl".into(), "poweroff".into()],
            PowerAction::SignOut => {
                let session = std::env::var("XDG_SESSION_ID").unwrap_or_default();
                if session.is_empty() {
                    vec!["loginctl".into(), "terminate-user".into(), session_user()]
                } else {
                    vec!["loginctl".into(), "terminate-session".into(), session]
                }
            }
        }
    }
}

/// Display name for the Start-menu footer: $USER, else the home
/// directory basename, else a neutral label.
fn session_user() -> String {
    if let Ok(u) = std::env::var("USER") {
        if !u.trim().is_empty() {
            return u;
        }
    }
    std::env::var("HOME")
        .ok()
        .and_then(|h| {
            h.rsplit('/')
                .find(|part| !part.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Crabby user".into())
}

/// A consequential Settings action waiting on the opaque
/// confirmation dialog. Nothing executes until Confirm is clicked.
struct PendingConfirm {
    id: String,
    action: Action,
    choice_value: Option<String>,
    confirmation: Confirmation,
    reset_category: Option<Category>,
    /// Extension-module row awaiting confirmation (stored write).
    ext_row: Option<settings::Row>,
}

/// Built-in shell tools shown under the Suite category cards.
/// (Suite apps themselves come from the registry, not this list.)
const SHELL_TOOLS: &[(&str, &str)] = &[
    ("Notifications", "@notifications"),
    ("Clipboard", "@clipboard"),
    ("Calculator", "@calculator"),
    ("Screenshot", "@screenshot"),
    ("All Apps", "@launcher"),
];

impl Shell {
    fn new(view: View) -> Self {
        let config = load_config();
        let clipboard =
            ClipboardHistory::load_from(&clipboard_history_path(), config.clipboard_history_max);
        let settings = Settings::load();
        let theme = match std::env::var("CRABBY_SHELL_THEME").as_deref() {
            Ok(name @ ("light" | "dark" | "glass")) => theme_for(name),
            _ => theme_for(&settings.theme),
        };
        let filter = match std::env::var("CRABBY_SHELL_CATEGORY").as_deref() {
            Ok("installed") => LauncherFilter::Installed,
            Ok(name) => SuiteCategory::from_name(name)
                .map(LauncherFilter::Category)
                .unwrap_or(LauncherFilter::All),
            _ => LauncherFilter::All,
        };
        let category = std::env::var("CRABBY_SETTINGS_CATEGORY")
            .ok()
            .and_then(|v| Category::from_name(&v))
            .unwrap_or(Category::Display);
        let mut s = Self {
            config,
            notifications: NotificationCenter::load_from(&notifications_path(), 50),
            clipboard,
            calc: Calculator::default(),
            pending_clipboard_set: None,
            want_clipboard_read: false,
            pending_screenshot: None,
            workspaces: WorkspaceManager::default(),
            alt_tab: None,
            service_events: None,
            service_cmds: None,
            toast: None,
            capture_rx: None,
            next_window_id: 1000,
            theme,
            settings,
            category,
            snapshot: settings::snapshot(),
            pending_confirm: None,
            view,
            apps: merge_launcher_apps(&discover_apps()),
            query: std::env::var("CRABBY_SHELL_QUERY").unwrap_or_default(),
            filter,
            selected: 0,
            page: 0,
            procs: Vec::new(),
            prev_ticks: HashMap::new(),
            cpu_pct: HashMap::new(),
            proc_selected: None,
            launched: Vec::new(),
            settings_query: std::env::var("CRABBY_SETTINGS_QUERY").unwrap_or_default(),
            settings_scroll: std::env::var("CRABBY_SETTINGS_SCROLL")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            status: String::new(),
            last_refresh: Instant::now() - Duration::from_secs(10),
            hover: Point::new(-100.0, -100.0),
            desktop_selected: None,
            desktop_last_click: None,
            power_menu: false,
            power_confirm: None,
            pressed: None,
        };
        s.refresh_procs();
        // Deep-link seed: settings://<category>/<row-id> (or a bare
        // row id) opens that category scrolled to the row.
        if let Ok(link) = std::env::var("CRABBY_SETTINGS_LINK") {
            s.open_settings_link(&link);
        }
        // Screenshot QA: seed the confirmation dialog for one row.
        if let Ok(id) = std::env::var("CRABBY_SETTINGS_CONFIRM") {
            let rows = settings_rows(&s);
            if let Some(row) = rows.iter().find(|r| r.id == id) {
                let action = match &row.kind {
                    RowKind::Toggle { .. } => Action::Toggle,
                    RowKind::Choice { .. } => Action::Choice(0),
                    RowKind::Stepper { .. } => Action::Step(1),
                    RowKind::Button { .. } | RowKind::Info(_) => Action::Press,
                };
                let confirmation =
                    settings::confirmation_for(&row.id, action, &s.settings, &s.snapshot).or_else(
                        || {
                            settings_registry::is_ext_id(&row.id)
                                .then(|| settings_registry::confirmation_for(row, action))
                        },
                    );
                if let Some(confirmation) = confirmation {
                    s.pending_confirm = Some(PendingConfirm {
                        id: row.id.clone(),
                        action,
                        choice_value: None,
                        confirmation,
                        reset_category: None,
                        ext_row: settings_registry::is_ext_id(&row.id).then(|| row.clone()),
                    });
                }
            }
        }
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
    fn persist_notifications(&self) {
        let _ = self.notifications.save_to(&notifications_path());
    }
    fn persist_clipboard(&self) {
        let _ = self.clipboard.save_to(&clipboard_history_path());
    }
    fn service_send(&self, cmd: ServiceCommand) {
        if let Some(tx) = &self.service_cmds {
            let _ = tx.send(cmd);
        }
    }
    fn notify(&mut self, title: &str, body: &str, urgency: Urgency) {
        if self.config.notifications_enabled {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let suppressed = self.settings.do_not_disturb && urgency != Urgency::Critical;
            let id = self
                .notifications
                .push("Crabby Shell", title, body, urgency, now);
            if suppressed {
                if let Some(n) = self.notifications.items().iter().find(|n| n.id == id) {
                    let mut n = n.clone();
                    n.read = true;
                    self.notifications.upsert(n);
                }
            } else {
                self.toast = Some((id, Instant::now()));
            }
            self.persist_notifications();
        }
    }
    fn launch_app(&mut self, app: &LauncherApp) {
        let (name, exec, fallback) = (app.name.clone(), app.exec.clone(), app.fallback);
        self.launch_inner(&name, &exec, fallback);
    }
    fn launch(&mut self, name: &str, exec: &str) {
        let fallback = suite_app_by_exec(exec).and_then(|a| a.fallback);
        self.launch_inner(name, exec, fallback);
    }
    fn launch_inner(&mut self, name: &str, exec: &str, fallback: Option<&str>) {
        match exec {
            "@tasks" => {
                self.view = View::Tasks;
                self.refresh_procs();
            }
            "@control" => self.view = View::Control,
            "@launcher" => self.view = View::Launcher,
            "@notifications" => {
                self.view = View::Notifications;
                self.notifications.mark_all_read();
            }
            "@clipboard" => {
                self.view = View::Clipboard;
                self.want_clipboard_read = true;
            }
            "@calculator" => self.view = View::Calculator,
            "@quick" => self.view = View::Quick,
            "@screenshot" => {
                self.pending_screenshot = Some(CaptureMode::FullScreen);
                self.view = View::Desktop;
            }
            "@screenshot-window" => {
                self.pending_screenshot = Some(CaptureMode::ActiveWindow);
                self.view = View::Desktop;
            }
            _ => {
                let argv = exec_argv(exec);
                if argv.is_empty() {
                    return;
                }
                let program = resolve_launch_program(&argv[0], exe_dir().as_deref());
                match Command::new(&program).args(&argv[1..]).spawn() {
                    Ok(_) => {
                        if !self.launched.iter().any(|n| n == name) {
                            self.launched.push(name.into());
                        }
                        let wid = self.next_window_id;
                        self.next_window_id += 1;
                        let ws = self.workspaces.current;
                        self.workspaces.add_window(wid, name, &argv[0], Some(ws));
                        self.status = format!("Launched {name}");
                        self.notify(&format!("Launched {name}"), "", Urgency::Low);
                        self.view = View::Desktop;
                    }
                    Err(e) => {
                        // Standalone suite binary not installed yet:
                        // open the built-in shell view instead of
                        // dead-ending (Task Manager, Calculator,
                        // Clipboard).
                        if let Some(fb) = fallback {
                            self.status =
                                format!("{name} is not installed yet; opened the built-in view");
                            let fb = fb.to_string();
                            self.launch_inner(name, &fb, None);
                        } else {
                            self.status = format!("Could not launch {name}: {e}");
                            let msg = self.status.clone();
                            self.notify("Launch failed", &msg, Urgency::Normal);
                        }
                    }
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

fn theme_for(name: &str) -> Theme {
    match name {
        "light" => Theme::light(),
        "dark" => Theme::dark(),
        _ => Theme::glass(),
    }
}
fn accent_color(s: &Settings) -> Color {
    match s.accent.as_str() {
        "blue" => Color::rgb(0x2f, 0x7d, 0xf6),
        "green" => Color::rgb(0x1f, 0xa8, 0x6b),
        "purple" => Color::rgb(0x8b, 0x5c, 0xf6),
        _ => Color::rgb(0xf0, 0x64, 0x23),
    }
}
fn wallpaper_colors(s: &Settings) -> (Color, Color) {
    match s.wallpaper.as_str() {
        "sunset" => (Color::rgb(0x5b, 0x2a, 0x4a), Color::rgb(0x2a, 0x14, 0x2e)),
        "forest" => (Color::rgb(0x1d, 0x42, 0x33), Color::rgb(0x0e, 0x24, 0x1c)),
        "mono" => (Color::rgb(0x2b, 0x2f, 0x36), Color::rgb(0x14, 0x16, 0x1a)),
        _ => (Color::rgb(0x1e, 0x3a, 0x5f), Color::rgb(0x12, 0x22, 0x38)),
    }
}

impl Shell {
    /// Entry point for a Settings interaction: consequential writes
    /// park in the confirmation dialog; everything else executes now.
    /// Extension-module interaction: every write is
    /// confirmation-gated and stored as an override.
    fn ext_settings_action(
        &mut self,
        row: &settings::Row,
        action: Action,
        choice_value: Option<String>,
    ) {
        self.pending_confirm = Some(PendingConfirm {
            id: row.id.clone(),
            action,
            choice_value,
            confirmation: settings_registry::confirmation_for(row, action),
            reset_category: None,
            ext_row: Some(row.clone()),
        });
    }

    /// Open a deep-link: switch category, clear search, scroll the
    /// row into view. Returns false when the row is unknown.
    fn open_settings_link(&mut self, link: &str) -> bool {
        let Some((cat, id)) = settings_registry::parse_deep_link(link) else {
            return false;
        };
        let cat = cat
            .or_else(|| settings_registry::category_for_ext_id(&id))
            .or_else(|| {
                Category::ALL.iter().copied().find(|c| {
                    settings::rows(*c, &self.settings, &self.snapshot)
                        .iter()
                        .any(|r| r.id == id)
                })
            });
        let Some(cat) = cat else { return false };
        self.category = cat;
        self.settings_query.clear();
        let rows = settings_rows(self);
        match rows.iter().position(|r| r.id == id) {
            Some(i) => {
                self.settings_scroll = i;
                self.status = settings_registry::deep_link(cat, &id);
                true
            }
            None => false,
        }
    }

    fn settings_action(&mut self, id: &str, action: Action, choice_value: Option<String>) {
        if let Some(confirmation) =
            settings::confirmation_for(id, action, &self.settings, &self.snapshot)
        {
            self.pending_confirm = Some(PendingConfirm {
                id: id.to_string(),
                action,
                choice_value,
                confirmation,
                reset_category: None,
                ext_row: None,
            });
            return;
        }
        self.execute_settings_action(id, action, choice_value);
    }

    fn confirm_pending(&mut self) {
        let Some(pending) = self.pending_confirm.take() else {
            return;
        };
        if let Some(row) = pending.ext_row {
            self.status = match settings_registry::apply_write(
                &row,
                pending.action,
                pending.choice_value.as_deref(),
            ) {
                Ok(s) => s,
                Err(e) => format!("Could not store setting: {e}"),
            };
            return;
        }
        if let Some(cat) = pending.reset_category {
            let n = settings::reset_category(&mut self.settings, cat);
            self.theme = theme_for(&self.settings.theme);
            self.status = format!("Reset {n} {} setting(s) to defaults", cat.label());
            if let Err(e) = self.settings.save() {
                self.status = format!("Could not save settings: {e}");
            }
            return;
        }
        self.execute_settings_action(&pending.id, pending.action, pending.choice_value);
    }

    /// Persist + apply one confirmed (or non-consequential) Settings
    /// interaction, honestly reporting whether a real backend took
    /// it or it is only stored.
    fn execute_settings_action(&mut self, id: &str, action: Action, choice_value: Option<String>) {
        let mut status: String;
        match (id, action) {
            ("storage.empty_trash", Action::Press) => {
                status = match settings::empty_trash() {
                    Ok((items, bytes)) => format!(
                        "Trash emptied: {items} item(s), {} freed",
                        settings::human_bytes(bytes)
                    ),
                    Err(e) => format!("Could not empty trash: {e}"),
                };
                self.snapshot = settings::snapshot();
            }
            ("storage.clear_thumbnails", Action::Press) => {
                status = match settings::clear_thumbnail_cache() {
                    Ok((items, bytes)) => format!(
                        "Thumbnail cache cleared: {items} file(s), {} freed",
                        settings::human_bytes(bytes)
                    ),
                    Err(e) => format!("Could not clear thumbnail cache: {e}"),
                };
                self.snapshot = settings::snapshot();
            }
            ("printers.test_page", Action::Press) => {
                status = match settings::test_page_path() {
                    Some(page) => {
                        let printer = if !self.settings.default_printer.is_empty() {
                            Some(self.settings.default_printer.clone())
                        } else {
                            self.snapshot.system_default_printer.clone()
                        };
                        let mut args: Vec<String> = Vec::new();
                        if let Some(pr) = &printer {
                            args.push("-d".into());
                            args.push(pr.clone());
                        }
                        args.push(page.to_string_lossy().into_owned());
                        let ok = Command::new("lp")
                            .args(&args)
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .status()
                            .map(|st| st.success())
                            .unwrap_or(false);
                        if ok {
                            "Test page sent to printer".into()
                        } else {
                            "Could not print test page (lp unavailable or no printer)".into()
                        }
                    }
                    None => "No CUPS test page found on this system".into(),
                };
            }
            ("default_apps.reset", Action::Press) => {
                status = match settings::reset_default_apps() {
                    Ok(()) => {
                        self.settings.default_browser.clear();
                        self.settings.default_mail.clear();
                        self.settings.default_files.clear();
                        "Default apps reset (mimeapps.list entries removed)".into()
                    }
                    Err(e) => format!("Could not reset default apps: {e}"),
                };
                self.snapshot = settings::snapshot();
            }
            ("privacy.reset_all", Action::Press) => {
                settings::reset_all(&mut self.settings);
                self.theme = theme_for(&self.settings.theme);
                status = "All settings reset to defaults".into();
            }
            ("startup.open_folder", Action::Press) => {
                let dir = settings::autostart_dir();
                let _ = std::fs::create_dir_all(&dir);
                status = match Command::new("crabbyfiles").arg(&dir).spawn() {
                    Ok(_) => format!("Opened {}", dir.display()),
                    Err(e) => format!("Could not open {}: {e}", dir.display()),
                };
            }
            ("update.check", Action::Press) => {
                self.snapshot = settings::snapshot();
                status = match &self.snapshot.package_sync {
                    Some(sync) => format!("Local check only: {sync}. No network check performed."),
                    None => {
                        "Local check only: no package metadata found. No network check performed."
                            .into()
                    }
                };
            }
            _ if id.starts_with("startup.entry:") => {
                let file = id.trim_start_matches("startup.entry:").to_string();
                let entry = self
                    .snapshot
                    .autostart
                    .iter()
                    .find(|e| e.file == file)
                    .cloned();
                status = match entry {
                    Some(entry) => match settings::set_startup_enabled(&file, !entry.enabled) {
                        Ok(()) => format!(
                            "{} {} at login",
                            entry.name,
                            if entry.enabled { "disabled" } else { "enabled" }
                        ),
                        Err(e) => format!("Could not update {file}: {e}"),
                    },
                    None => format!("Startup entry {file} no longer exists"),
                };
                self.snapshot = settings::snapshot();
            }
            _ if settings::is_dynamic_choice(id) => {
                let value = choice_value.unwrap_or_default();
                status = settings::apply_choice_value(&mut self.settings, id, &value);
                status.push_str(&self.dynamic_backend_status(id, &value));
                self.snapshot = settings::snapshot();
            }
            _ => {
                let (effect, applied_status) = settings::apply(&mut self.settings, id, action);
                status = applied_status;
                match effect {
                    Effect::Theme => self.theme = theme_for(&self.settings.theme),
                    Effect::Volume => {
                        if apply_volume(&self.settings) {
                            status.push_str(" (applied)");
                        } else {
                            status.push_str(" (stored; no wpctl/pactl backend)");
                        }
                    }
                    Effect::Brightness => {
                        if apply_brightness(self.settings.brightness_pct) {
                            status.push_str(" (applied)");
                            self.snapshot = settings::snapshot();
                        } else {
                            status.push_str(" (stored; backlight not writable)");
                        }
                    }
                    Effect::PowerPlan => {
                        if settings::apply_power_plan(&self.settings.power_plan) {
                            status.push_str(" (governor applied)");
                        } else {
                            status.push_str(" (stored; governor needs admin)");
                        }
                        self.snapshot = settings::snapshot();
                    }
                    Effect::DoNotDisturb => {
                        self.service_send(ServiceCommand::SetDoNotDisturb(
                            self.settings.do_not_disturb,
                        ));
                        status.push_str(" (notification server updated)");
                    }
                    Effect::Wifi => {
                        status.push_str(if run_plan(&quick::wifi_commands(self.settings.wifi)) {
                            " (applied via nmcli)"
                        } else {
                            " (stored; nmcli unavailable)"
                        });
                    }
                    Effect::Bluetooth => {
                        status.push_str(
                            if run_plan(&quick::bluetooth_commands(self.settings.bluetooth_enabled))
                            {
                                " (applied)"
                            } else {
                                " (stored; nmcli/rfkill unavailable)"
                            },
                        );
                    }
                    Effect::Airplane => {
                        status.push_str(
                            if run_plan(&quick::airplane_commands(self.settings.airplane_mode)) {
                                " (applied)"
                            } else {
                                " (stored; nmcli/rfkill unavailable)"
                            },
                        );
                    }
                    Effect::None => {}
                }
                if id == "bluetooth.enabled" {
                    let args = settings::rfkill_bluetooth_args(self.settings.bluetooth_enabled);
                    if run_ok(args[0], &args[1..]) {
                        status.push_str(" (applied via rfkill)");
                    } else {
                        status.push_str(" (stored; rfkill unavailable)");
                    }
                    self.snapshot = settings::snapshot();
                }
            }
        }
        if let Err(e) = self.settings.save() {
            status = format!("Could not save settings: {e}");
        }
        self.status = status;
    }

    /// System write behind a confirmed dynamic choice.
    fn dynamic_backend_status(&self, id: &str, value: &str) -> String {
        match id {
            "printers.default" => {
                let args = settings::lpoptions_default_args(value);
                if run_ok(args[0], &args[1..]) {
                    " (applied via lpoptions)".into()
                } else {
                    " (stored; lpoptions unavailable)".into()
                }
            }
            "default_apps.browser" | "default_apps.mail" | "default_apps.files" => {
                let mime = self
                    .snapshot
                    .default_apps
                    .iter()
                    .find(|r| format!("default_apps.{}", r.role) == id)
                    .map(|r| r.mime)
                    .unwrap_or("");
                match settings::set_default_app(mime, value) {
                    Ok(()) => " (written to mimeapps.list)".into(),
                    Err(e) => format!(" (stored; mimeapps write failed: {e})"),
                }
            }
            _ => String::new(),
        }
    }
}

/// Try argv plans in order until one exits successfully.
fn run_plan(plans: &[Vec<String>]) -> bool {
    plans.iter().any(|argv| {
        !argv.is_empty()
            && run_ok(
                &argv[0],
                &argv[1..].iter().map(String::as_str).collect::<Vec<_>>(),
            )
    })
}
fn run_ok(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
fn apply_volume(s: &Settings) -> bool {
    let pct = format!("{}%", s.volume_pct);
    let mute = if s.muted { "1" } else { "0" };
    run_ok("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", mute])
        && run_ok("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &pct])
        || run_ok("pactl", &["set-sink-mute", "@DEFAULT_SINK@", mute])
            && run_ok("pactl", &["set-sink-volume", "@DEFAULT_SINK@", &pct])
}
fn apply_brightness(pct: u8) -> bool {
    let Ok(rd) = std::fs::read_dir("/sys/class/backlight") else {
        return false;
    };
    for e in rd.flatten() {
        if let Ok(max) = std::fs::read_to_string(e.path().join("max_brightness")) {
            if let Ok(max) = max.trim().parse::<u64>() {
                let v = (max * pct as u64 + 50) / 100;
                return std::fs::write(e.path().join("brightness"), v.to_string()).is_ok();
            }
        }
    }
    false
}

// ---------- layout ----------
fn bar_h(shell: &Shell) -> f32 {
    shell.config.bar_height as f32
}
// ---------- taskbar geometry ----------
// Windows-familiar centered cluster (Start + pinned icon buttons)
// with Crabby identity: workspace chips on the left, tray + clock
// on the right, show-desktop sliver at the far edge. One geometry
// source shared by draw, click and tests.
const START_W: f32 = 112.0;
const PIN_SLOT: f32 = 52.0;
const BAR_BTN_H: f32 = 44.0;
fn cluster_x(w: f32, pin_count: usize) -> f32 {
    let cluster_w = START_W + 10.0 + pin_count as f32 * PIN_SLOT;
    // Centered, but never under the tray/clock block on narrow bars.
    let max_x = w - 348.0 - cluster_w;
    ((w - cluster_w) / 2.0).min(max_x).max(12.0)
}
fn start_rect(w: f32, h: f32, bh: f32, pin_count: usize) -> Rect {
    Rect::new(
        cluster_x(w, pin_count),
        h - bh + (bh - BAR_BTN_H) / 2.0,
        START_W,
        BAR_BTN_H,
    )
}
fn pinned_rect(i: usize, w: f32, h: f32, bh: f32, pin_count: usize) -> Rect {
    Rect::new(
        cluster_x(w, pin_count) + START_W + 10.0 + i as f32 * PIN_SLOT,
        h - bh + (bh - BAR_BTN_H) / 2.0,
        PIN_SLOT - 6.0,
        BAR_BTN_H,
    )
}
/// Clock/date block (click opens Quick Settings); 6px show-desktop
/// sliver sits to its right.
fn clock_rect(w: f32, h: f32, bh: f32) -> Rect {
    Rect::new(w - 146.0, h - bh + (bh - BAR_BTN_H) / 2.0, 134.0, BAR_BTN_H)
}
/// Tray buttons (notifications, clipboard, calculator, screenshot),
/// left of the clock block.
fn tray_rect(i: usize, w: f32, h: f32, bh: f32) -> Rect {
    Rect::new(
        clock_rect(w, h, bh).x() - 10.0 - (4 - i) as f32 * 46.0,
        h - bh + (bh - BAR_BTN_H) / 2.0,
        40.0,
        BAR_BTN_H,
    )
}
fn show_desktop_rect(w: f32, h: f32, bh: f32) -> Rect {
    Rect::new(w - 6.0, h - bh, 6.0, bh)
}

// ---------- desktop icon geometry ----------
// Left column grid like a real desktop; wraps into further columns.
const DESK_CELL_W: f32 = 100.0;
const DESK_CELL_H: f32 = 102.0;
fn desktop_rows(h: f32, bh: f32) -> usize {
    (((h - bh - 28.0) / DESK_CELL_H).floor() as i32).max(1) as usize
}
fn desktop_icon_rect(i: usize, h: f32, bh: f32) -> Rect {
    let rows = desktop_rows(h, bh);
    Rect::new(
        14.0 + (i / rows) as f32 * DESK_CELL_W,
        14.0 + (i % rows) as f32 * DESK_CELL_H,
        DESK_CELL_W - 8.0,
        DESK_CELL_H - 8.0,
    )
}
/// Desktop icons are the pinned apps plus All Apps — the same real
/// launch targets as the taskbar, never decorative shortcuts.
fn desktop_apps(shell: &Shell) -> Vec<(String, String)> {
    let mut apps = shell.config.pinned.clone();
    if !apps.iter().any(|(_, exec)| exec == "@launcher") {
        apps.push(("All Apps".into(), "@launcher".into()));
    }
    apps
}
fn accent(shell: &Shell) -> Color {
    Color::from_hex(&shell.config.accent).unwrap_or(Color::rgb(0xf0, 0x64, 0x23))
}
/// Theme foreground: dark text on Light, white on Dark/Glass.
/// All panel/taskbar text and translucent chips go through these
/// so the three themes are real, not a label.
fn fg(shell: &Shell) -> Color {
    shell.theme.text
}
fn fg_a(shell: &Shell, alpha: u8) -> Color {
    shell.theme.text.with_alpha(alpha)
}
fn panel_bg(shell: &Shell) -> Color {
    match shell.theme.kind {
        ThemeKind::Light => Color::rgb(0xf2, 0xf4, 0xf8).with_alpha(242),
        ThemeKind::Dark => Color::rgb(0x1b, 0x1e, 0x24).with_alpha(242),
        ThemeKind::Glass => Color::rgb(0x16, 0x2c, 0x47).with_alpha(222),
    }
}
/// Draw the crab mark with painter primitives, mirroring
/// `crab_svg` geometry/colors (customizable via config).
fn draw_crab(p: &mut Painter, cx: f32, cy: f32, r: f32, style: &CrabStyle) {
    let body = Color::from_hex(&style.body).unwrap_or(Color::rgb(0xf0, 0x64, 0x23));
    let dark = Color::from_hex(&style.dark).unwrap_or(Color::rgb(0xc7, 0x48, 0x18));
    let belly = Color::from_hex(&style.belly).unwrap_or(Color::rgb(0xff, 0xf3, 0xe0));
    let u = r / 66.0; // brand body rx=66 in a 256 viewBox
    let pt = |x: f32, y: f32| Point::new(cx + (x - 128.0) * u, cy + (y - 152.0) * u);
    for (x1, y1, x2, y2) in [
        (80.0, 146.0, 22.0, 182.0),
        (80.0, 166.0, 16.0, 208.0),
        (80.0, 186.0, 22.0, 228.0),
        (176.0, 146.0, 234.0, 182.0),
        (176.0, 166.0, 240.0, 208.0),
        (176.0, 186.0, 234.0, 228.0),
    ] {
        p.line(pt(x1, y1), pt(x2, y2), 15.0 * u, dark);
    }
    p.line(pt(76.0, 132.0), pt(50.0, 98.0), 24.0 * u, body);
    p.line(pt(180.0, 132.0), pt(206.0, 98.0), 24.0 * u, body);
    p.circle(pt(46.0, 84.0), 34.0 * u, body);
    p.circle(pt(210.0, 84.0), 34.0 * u, body);
    let ellipse = |p: &mut Painter, ex: f32, ey: f32, rx: f32, ry: f32, c: Color| {
        let pts: Vec<Point> = (0..28)
            .map(|i| {
                let a = i as f32 / 28.0 * std::f32::consts::TAU;
                pt(ex + rx * a.cos(), ey + ry * a.sin())
            })
            .collect();
        p.polygon(&pts, c);
    };
    ellipse(p, 128.0, 152.0, 66.0, 46.0, body);
    ellipse(p, 128.0, 168.0, 42.0, 26.0, belly);
    p.line(pt(102.0, 118.0), pt(102.0, 92.0), 11.0 * u, dark);
    p.line(pt(154.0, 118.0), pt(154.0, 92.0), 11.0 * u, dark);
    p.circle(pt(102.0, 84.0), 16.0 * u, belly);
    p.circle(pt(154.0, 84.0), 16.0 * u, belly);
    p.circle(pt(102.0, 86.0), 8.0 * u, Color::rgb(0x18, 0x20, 0x30));
    p.circle(pt(154.0, 86.0), 8.0 * u, Color::rgb(0x18, 0x20, 0x30));
}
fn panel_rect(w: f32, h: f32, bh: f32) -> Rect {
    let pw = (w * 0.72).clamp(520.0, 860.0);
    let ph = (h - bh - 48.0).clamp(320.0, 620.0);
    Rect::new((w - pw) / 2.0, (h - bh - ph) / 2.0, pw, ph)
}
/// Start menu anchors to the taskbar (bottom-center, floating with
/// a 12px gap) like a real OS launcher; other panels stay centered.
fn panel_rect_for(view: View, w: f32, h: f32, bh: f32) -> Rect {
    if view != View::Launcher {
        return panel_rect(w, h, bh);
    }
    let pw = (w - 32.0).clamp(520.0, 880.0);
    let ph = (h - bh - 24.0).clamp(360.0, 700.0);
    Rect::new((w - pw) / 2.0, h - bh - 12.0 - ph, pw, ph)
}
/// Panel content area; the launcher reserves a footer strip for the
/// user profile / Settings / Power row.
fn panel_body(view: View, r: Rect) -> Rect {
    if view == View::Launcher {
        Rect::new(
            r.x() + 28.0,
            r.y() + 66.0,
            r.width() - 56.0,
            r.height() - 66.0 - 62.0,
        )
    } else {
        Rect::new(
            r.x() + 24.0,
            r.y() + 64.0,
            r.width() - 48.0,
            r.height() - 88.0,
        )
    }
}
fn start_footer_rect(r: Rect) -> Rect {
    Rect::new(r.x(), r.bottom() - 62.0, r.width(), 62.0)
}
fn start_user_rect(r: Rect) -> Rect {
    Rect::new(r.x() + 20.0, r.bottom() - 54.0, 240.0, 46.0)
}
fn start_settings_btn_rect(r: Rect) -> Rect {
    Rect::new(r.right() - 128.0, r.bottom() - 54.0, 46.0, 46.0)
}
fn start_power_btn_rect(r: Rect) -> Rect {
    Rect::new(r.right() - 70.0, r.bottom() - 54.0, 46.0, 46.0)
}
/// Opaque power menu floating above the Start footer.
fn power_menu_rect(r: Rect) -> Rect {
    Rect::new(r.right() - 252.0, r.bottom() - 62.0 - 196.0, 232.0, 188.0)
}
fn power_menu_item_rect(menu: Rect, i: usize) -> Rect {
    Rect::new(
        menu.x() + 8.0,
        menu.y() + 8.0 + i as f32 * 44.0,
        menu.width() - 16.0,
        40.0,
    )
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
fn tz_offset() -> i64 {
    // Cached: spawning `date` per frame made renders take seconds.
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(tz_offset_uncached)
}
fn tz_offset_uncached() -> i64 {
    // Local offset via `date +%z` once per call is wasteful; cache in env
    // is overkill — parse /etc/localtime is out of scope, use TZ offset
    // from CRABBY_TZ_OFFSET_SECS or fall back to UTC and label honestly
    // in control center. Distro session sets it from the system.
    std::env::var("CRABBY_TZ_OFFSET_SECS")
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
        })
}
fn now_clock(shell: &Shell) -> (String, String) {
    let (secs, off) = (unix_now(), tz_offset());
    let clock = if shell.settings.time_format == "12h" {
        format_clock_12h(secs, off)
    } else {
        format_clock(secs, off)
    };
    (
        clock,
        format_date_style(secs, off, &shell.settings.date_format),
    )
}

// ---------- suite icons ----------
// Vector glyphs drawn with painter primitives on a coloured tile:
// no emoji, no icon font, no image assets. `r` is the glyph radius,
// `fg` the stroke colour (white on tiles), `bg` the tile colour
// used for cut-outs.
fn icon_arc(p: &mut Painter, c: Point, r: f32, a0: f32, a1: f32, w: f32, fg: Color) {
    let steps = 20;
    let mut prev = Point::new(c.x + r * a0.cos(), c.y + r * a0.sin());
    for i in 1..=steps {
        let a = a0 + (a1 - a0) * i as f32 / steps as f32;
        let pt = Point::new(c.x + r * a.cos(), c.y + r * a.sin());
        p.line(prev, pt, w, fg);
        prev = pt;
    }
}
fn icon_ellipse(p: &mut Painter, c: Point, rx: f32, ry: f32, w: f32, fg: Color) {
    let steps = 24;
    let mut prev = Point::new(c.x + rx, c.y);
    for i in 1..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::TAU;
        let pt = Point::new(c.x + rx * a.cos(), c.y + ry * a.sin());
        p.line(prev, pt, w, fg);
        prev = pt;
    }
}

fn draw_suite_icon(p: &mut Painter, icon: SuiteIcon, c: Point, r: f32, fg: Color, bg: Color) {
    let u = r / 14.0;
    let w = (r * 0.13).max(1.5);
    let pt = |x: f32, y: f32| Point::new(c.x + x * u, c.y + y * u);
    let line =
        |p: &mut Painter, x1: f32, y1: f32, x2: f32, y2: f32| p.line(pt(x1, y1), pt(x2, y2), w, fg);
    let rect = |p: &mut Painter, x: f32, y: f32, rw: f32, rh: f32| {
        p.border(
            Rect::new(c.x + x * u, c.y + y * u, rw * u, rh * u),
            2.5 * u,
            w,
            fg,
        )
    };
    match icon {
        SuiteIcon::Files => {
            p.polygon(
                &[
                    pt(-12.0, -7.0),
                    pt(-4.0, -7.0),
                    pt(-1.5, -3.5),
                    pt(12.0, -3.5),
                    pt(12.0, 9.0),
                    pt(-12.0, 9.0),
                ],
                fg,
            );
            p.line(pt(-12.0, -1.0), pt(12.0, -1.0), w * 0.7, bg);
        }
        SuiteIcon::Terminal => {
            rect(p, -12.0, -9.0, 24.0, 18.0);
            line(p, -7.0, -4.0, -2.5, 0.0);
            line(p, -2.5, 0.0, -7.0, 4.0);
            line(p, 1.0, 5.0, 7.0, 5.0);
        }
        SuiteIcon::Tasks => {
            icon_arc(
                p,
                pt(0.0, 3.0),
                11.0 * u,
                std::f32::consts::PI,
                std::f32::consts::TAU,
                w,
                fg,
            );
            line(p, -11.0, 3.0, 11.0, 3.0);
            line(p, 0.0, 3.0, 6.0, -4.0);
            p.circle(pt(0.0, 3.0), 2.2 * u, fg);
            line(p, -7.0, 8.5, 7.0, 8.5);
        }
        SuiteIcon::Editor => {
            rect(p, -8.0, -11.0, 16.0, 22.0);
            for (i, len) in [9.0, 9.0, 6.0].iter().enumerate() {
                let y = -5.0 + i as f32 * 5.0;
                line(p, -4.5, y, -4.5 + len, y);
            }
        }
        SuiteIcon::ImageViewer => {
            rect(p, -12.0, -9.0, 24.0, 18.0);
            p.circle(pt(6.0, -4.0), 2.6 * u, fg);
            p.polygon(
                &[
                    pt(-12.0, 9.0),
                    pt(-3.0, -1.0),
                    pt(3.0, 5.0),
                    pt(7.0, 1.0),
                    pt(12.0, 9.0),
                ],
                fg,
            );
        }
        SuiteIcon::Browser => {
            p.circle_border(c, 11.0 * u, w, fg);
            icon_ellipse(p, c, 5.0 * u, 11.0 * u, w * 0.8, fg);
            line(p, -11.0, 0.0, 11.0, 0.0);
        }
        SuiteIcon::Mail => {
            rect(p, -12.0, -8.0, 24.0, 16.0);
            line(p, -12.0, -7.0, 0.0, 2.0);
            line(p, 12.0, -7.0, 0.0, 2.0);
        }
        SuiteIcon::Calendar => {
            rect(p, -11.0, -9.0, 22.0, 19.0);
            line(p, -11.0, -3.5, 11.0, -3.5);
            line(p, -6.0, -12.0, -6.0, -6.0);
            line(p, 6.0, -12.0, 6.0, -6.0);
            for x in [-6.0, 0.0, 6.0] {
                for y in [1.5, 6.5] {
                    p.circle(pt(x, y), 1.5 * u, fg);
                }
            }
        }
        SuiteIcon::Notes => {
            rect(p, -8.0, -11.0, 16.0, 22.0);
            line(p, 3.0, -11.0, 3.0, -6.0);
            line(p, 3.0, -6.0, 8.0, -6.0);
            line(p, -4.5, 0.0, 4.5, 0.0);
            line(p, -4.5, 5.0, 1.5, 5.0);
        }
        SuiteIcon::Media => {
            p.circle_border(c, 11.5 * u, w, fg);
            p.polygon(&[pt(-3.5, -6.0), pt(-3.5, 6.0), pt(7.0, 0.0)], fg);
        }
        SuiteIcon::Pdf => {
            rect(p, -8.0, -11.0, 16.0, 22.0);
            line(p, 2.0, -11.0, 2.0, -5.0);
            line(p, 2.0, -5.0, 8.0, -5.0);
            p.rounded_rect(
                Rect::new(c.x - 8.0 * u, c.y + 2.0 * u, 16.0 * u, 4.5 * u),
                1.0,
                fg,
            );
            line(p, -4.5, -2.0, 0.5, -2.0);
        }
        SuiteIcon::Archive => {
            rect(p, -11.0, -6.0, 22.0, 15.0);
            line(p, -12.0, -6.0, 12.0, -6.0);
            line(p, -12.0, -10.0, 12.0, -10.0);
            line(p, -12.0, -10.0, -12.0, -6.0);
            line(p, 12.0, -10.0, 12.0, -6.0);
            for y in [-2.0, 2.0, 6.0] {
                p.circle(pt(0.0, y), 1.4 * u, fg);
            }
        }
        SuiteIcon::Backup => {
            icon_arc(p, c, 9.5 * u, -0.4, std::f32::consts::TAU - 1.1, w, fg);
            p.polygon(&[pt(3.0, -13.0), pt(11.0, -10.5), pt(5.5, -4.5)], fg);
            p.circle(c, 2.4 * u, fg);
        }
        SuiteIcon::Store => {
            line(p, -9.0, -4.0, 9.0, -4.0);
            line(p, -9.0, -4.0, -7.5, 11.0);
            line(p, 9.0, -4.0, 7.5, 11.0);
            line(p, -7.5, 11.0, 7.5, 11.0);
            icon_arc(
                p,
                pt(0.0, -4.0),
                5.0 * u,
                std::f32::consts::PI,
                std::f32::consts::TAU,
                w,
                fg,
            );
            p.circle(pt(0.0, 3.5), 2.0 * u, fg);
        }
        SuiteIcon::Calculator => {
            rect(p, -8.0, -11.0, 16.0, 22.0);
            line(p, -4.5, -6.0, 4.5, -6.0);
            for x in [-4.0, 0.0, 4.0] {
                for y in [-1.0, 3.5, 8.0] {
                    p.circle(pt(x, y), 1.4 * u, fg);
                }
            }
        }
        SuiteIcon::Clock => {
            p.circle_border(c, 11.5 * u, w, fg);
            line(p, 0.0, 0.0, 0.0, -7.0);
            line(p, 0.0, 0.0, 5.0, 2.5);
            p.circle(c, 1.8 * u, fg);
        }
        SuiteIcon::Paint => {
            p.circle_border(pt(-1.0, 0.0), 10.0 * u, w, fg);
            for (x, y) in [(-6.0, -4.0), (-1.0, -6.5), (3.5, -3.5), (-6.5, 2.0)] {
                p.circle(pt(x, y), 1.9 * u, fg);
            }
            line(p, 6.0, 6.0, 12.0, 12.0);
            p.circle(pt(5.0, 5.0), 2.4 * u, fg);
        }
        SuiteIcon::Clipboard => {
            rect(p, -8.5, -9.0, 17.0, 20.0);
            p.rounded_rect(
                Rect::new(c.x - 4.5 * u, c.y - 12.5 * u, 9.0 * u, 5.0 * u),
                2.0 * u,
                fg,
            );
            line(p, -4.5, 0.0, -1.5, 3.0);
            line(p, -1.5, 3.0, 4.5, -3.5);
            line(p, -4.5, 7.5, 4.5, 7.5);
        }
        SuiteIcon::Settings => {
            for i in 0..8 {
                let a = i as f32 / 8.0 * std::f32::consts::TAU;
                p.line(
                    Point::new(c.x + 7.5 * u * a.cos(), c.y + 7.5 * u * a.sin()),
                    Point::new(c.x + 11.5 * u * a.cos(), c.y + 11.5 * u * a.sin()),
                    w * 1.5,
                    fg,
                );
            }
            p.circle_border(c, 7.5 * u, w, fg);
            p.circle(c, 3.0 * u, fg);
        }
        SuiteIcon::Devices => {
            rect(p, -7.0, -7.0, 14.0, 14.0);
            rect(p, -3.0, -3.0, 6.0, 6.0);
            for t in [-5.0, 0.0, 5.0] {
                line(p, t, -11.5, t, -7.0);
                line(p, t, 7.0, t, 11.5);
                line(p, -11.5, t, -7.0, t);
                line(p, 7.0, t, 11.5, t);
            }
        }
        SuiteIcon::Disk => {
            for y in [-6.0, 0.0, 6.0] {
                icon_ellipse(p, pt(0.0, y), 11.0 * u, 4.2 * u, w, fg);
            }
            line(p, -11.0, -6.0, -11.0, 6.0);
            line(p, 11.0, -6.0, 11.0, 6.0);
            p.circle(pt(6.5, 6.0), 1.5 * u, fg);
        }
        SuiteIcon::Events => {
            rect(p, -9.0, -11.0, 18.0, 22.0);
            for (i, y) in [-6.0, -1.0, 4.0].iter().enumerate() {
                p.circle(pt(-5.0, *y), 1.5 * u, fg);
                line(p, -1.5, *y, if i == 1 { 3.0 } else { 5.5 }, *y);
            }
            line(p, -5.0, 8.5, 5.5, 8.5);
        }
        SuiteIcon::Services => {
            for (y, x) in [(-7.0, 3.0), (0.0, -4.0), (7.0, 5.0)] {
                line(p, -11.0, y, 11.0, y);
                p.circle(pt(x, y), 3.2 * u, bg);
                p.circle_border(pt(x, y), 3.2 * u, w, fg);
            }
        }
        SuiteIcon::Firewall => {
            rect(p, -12.0, -9.0, 24.0, 18.0);
            line(p, -12.0, -3.0, 12.0, -3.0);
            line(p, -12.0, 3.0, 12.0, 3.0);
            for x in [-4.0, 4.0] {
                line(p, x, -9.0, x, -3.0);
                line(p, x, 3.0, x, 9.0);
            }
            line(p, 0.0, -3.0, 0.0, 3.0);
            line(p, -8.0, -3.0, -8.0, 3.0);
            line(p, 8.0, -3.0, 8.0, 3.0);
        }
        SuiteIcon::Security => {
            let shield = [
                pt(0.0, -12.0),
                pt(9.0, -8.5),
                pt(9.0, 1.0),
                pt(0.0, 12.0),
                pt(-9.0, 1.0),
                pt(-9.0, -8.5),
            ];
            p.polygon(&shield, fg.with_alpha(70));
            for i in 0..shield.len() {
                p.line(shield[i], shield[(i + 1) % shield.len()], w, fg);
            }
            line(p, -4.5, 0.0, -1.0, 3.5);
            line(p, -1.0, 3.5, 5.0, -4.0);
        }
        SuiteIcon::Recovery => {
            p.circle_border(c, 11.0 * u, w * 1.6, fg);
            p.circle_border(c, 5.0 * u, w, fg);
            for a in [0.6f32, 2.2, 3.8, 5.4] {
                p.line(
                    Point::new(c.x + 5.0 * u * a.cos(), c.y + 5.0 * u * a.sin()),
                    Point::new(c.x + 11.0 * u * a.cos(), c.y + 11.0 * u * a.sin()),
                    w,
                    fg,
                );
            }
        }
        SuiteIcon::Generic => {
            p.circle_border(c, 10.5 * u, w, fg);
            p.circle(c, 2.2 * u, fg);
        }
    }
}

/// Coloured rounded tile + glyph (or initial letter for
/// third-party apps), centred at `c` with side `size`.
fn draw_app_tile(
    p: &mut Painter,
    text: &Text,
    icon: SuiteIcon,
    tile_rgb: u32,
    name: &str,
    c: Point,
    size: f32,
) {
    let tile = Rect::new(c.x - size / 2.0, c.y - size / 2.0, size, size);
    let bg = Color::rgb(
        (tile_rgb >> 16) as u8,
        (tile_rgb >> 8) as u8,
        tile_rgb as u8,
    );
    if size >= 40.0 {
        p.shadow(
            tile,
            size * 0.26,
            Point::new(0.0, 4.0),
            10.0,
            Color::BLACK.with_alpha(80),
        );
    }
    p.rounded_rect_gradient(
        tile,
        size * 0.26,
        mix(bg, Color::WHITE, 0.22),
        mix(bg, Color::BLACK, 0.10),
    );
    // Gloss highlight across the top half.
    p.rounded_rect(
        Rect::new(tile.x() + 2.0, tile.y() + 2.0, size - 4.0, size * 0.42),
        size * 0.22,
        Color::WHITE.with_alpha(30),
    );
    p.border(tile, size * 0.26, 1.0, Color::WHITE.with_alpha(56));
    if icon == SuiteIcon::Generic {
        let initial = name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        let fs = size * 0.46;
        text.draw(
            p,
            &initial,
            c.x - text.width(&initial, fs) / 2.0,
            c.y + fs * 0.36,
            fs,
            Color::WHITE,
        );
    } else {
        draw_suite_icon(p, icon, c, size * 0.36, Color::WHITE, bg);
    }
}

// ---------- theme palette ----------
// The panel is a dialog surface: opaque in every theme, including
// Glass (translucency is for the taskbar chrome only), so text
// never fights the wallpaper behind it.
struct Pal {
    panel: Color,
    card: Color,
    card_hover: Color,
    selected: Color,
    text: Color,
    muted: Color,
    faint: Color,
    border: Color,
    bar: Color,
    bar_text: Color,
    bar_muted: Color,
    bar_card: Color,
    bar_card_hover: Color,
}
fn palette(theme: &Theme) -> Pal {
    match theme.kind {
        ThemeKind::Light => Pal {
            panel: theme.dialog_surface(),
            card: Color::WHITE,
            card_hover: Color::rgb(0xee, 0xf2, 0xf7),
            selected: Color::rgb(0xdb, 0xea, 0xfe),
            text: theme.text,
            muted: theme.text_muted,
            faint: theme.text_faint,
            border: theme.border,
            bar: Color::rgb(0xf7, 0xf7, 0xf7).with_alpha(244),
            bar_text: theme.text,
            bar_muted: theme.text_muted,
            bar_card: Color::BLACK.with_alpha(16),
            bar_card_hover: Color::BLACK.with_alpha(30),
        },
        ThemeKind::Dark => Pal {
            panel: theme.dialog_surface(),
            card: Color::rgb(0x36, 0x36, 0x36),
            card_hover: Color::rgb(0x41, 0x41, 0x41),
            selected: Color::rgb(0x1e, 0x3a, 0x5f),
            text: theme.text,
            muted: theme.text_muted,
            faint: theme.text_faint,
            border: theme.border,
            bar: Color::rgb(0x1c, 0x1c, 0x1c).with_alpha(246),
            bar_text: theme.text,
            bar_muted: theme.text_muted,
            bar_card: Color::WHITE.with_alpha(22),
            bar_card_hover: Color::WHITE.with_alpha(40),
        },
        ThemeKind::Glass => Pal {
            panel: theme.dialog_surface(),
            card: theme.dialog_card(),
            card_hover: Color::rgb(0x2a, 0x4a, 0x75),
            selected: Color::rgb(0x2f, 0x5d, 0x8a),
            text: theme.text,
            muted: theme.text_muted,
            faint: theme.text_faint,
            border: Color::WHITE.with_alpha(64),
            bar: Color::rgb(0x12, 0x22, 0x38).with_alpha(218),
            bar_text: Color::WHITE,
            bar_muted: Color::WHITE.with_alpha(190),
            bar_card: Color::WHITE.with_alpha(28),
            bar_card_hover: Color::WHITE.with_alpha(50),
        },
    }
}

// ---------- desktop / taskbar rendering ----------
fn mix(a: Color, b: Color, t: f32) -> Color {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color::rgba(l(a.r, b.r), l(a.g, b.g), l(a.b, b.b), a.a)
}

/// Arc with segment count scaled to radius (icon_arc's fixed 20
/// steps turn large arcs into dotted lines).
fn draw_smooth_arc(p: &mut Painter, c: Point, r: f32, a0: f32, a1: f32, width: f32, color: Color) {
    let steps = ((r / 3.5) as usize).clamp(48, 240);
    let mut prev = Point::new(c.x + r * a0.cos(), c.y + r * a0.sin());
    for i in 1..=steps {
        let a = a0 + (a1 - a0) * i as f32 / steps as f32;
        let pt = Point::new(c.x + r * a.cos(), c.y + r * a.sin());
        p.line(prev, pt, width, color);
        prev = pt;
    }
}

/// Layered wallpaper: vertical gradient, soft ambient orbs with
/// concentric falloff, sweeping "tide" arcs (Crabby's shore motif),
/// a diagonal light band, horizon glow above the taskbar and a
/// bottom vignette. Presets come from Settings > Personalization;
/// Light theme lifts the palette so chrome and wallpaper agree.
fn draw_wallpaper(shell: &Shell, p: &mut Painter, w: f32, h: f32) {
    let (top, bottom) = wallpaper_colors(&shell.settings);
    let lift = if shell.theme.kind == ThemeKind::Light {
        0.34
    } else {
        0.0
    };
    let top = mix(top, Color::WHITE, lift);
    let bottom = mix(bottom, Color::WHITE, lift * 0.6);
    p.rounded_rect_gradient(Rect::new(0.0, 0.0, w, h), 0.0, top, bottom);
    let accent = accent_color(&shell.settings);
    let sea = Color::rgb(0x4c, 0xc2, 0xff);
    for (cx, cy, r, color, peak) in [
        (w * 0.84, h * 0.18, 320.0, accent, 26u8),
        (w * 0.10, h * 0.86, 280.0, sea, 24),
        (w * 0.55, h * 0.55, 400.0, sea, 11),
    ] {
        // Many faint rings: a smooth radial falloff, not a target.
        for i in (1..=16).rev() {
            let t = i as f32 / 16.0;
            let a = peak as f32 * (1.0 - t).powf(1.6) / 3.2;
            p.circle(
                Point::new(cx, cy),
                r * t,
                color.with_alpha(a.max(1.0) as u8),
            );
        }
    }
    p.polygon(
        &[
            Point::new(w * 0.30, 0.0),
            Point::new(w * 0.62, 0.0),
            Point::new(w * 0.34, h),
            Point::new(w * 0.02, h),
        ],
        Color::WHITE.with_alpha(9),
    );
    for (i, r) in [240.0, 340.0, 450.0, 570.0].iter().enumerate() {
        let color = if i % 2 == 0 { accent } else { sea };
        draw_smooth_arc(
            p,
            Point::new(w * 1.02, h * 1.04),
            *r,
            std::f32::consts::PI * 0.95,
            std::f32::consts::PI * 1.52,
            22.0 - i as f32 * 3.0,
            color.with_alpha(15 - i as u8 * 2),
        );
    }
    for i in 0..90u32 {
        let x = ((i.wrapping_mul(2654435761) >> 8) % 1000) as f32 / 1000.0 * w;
        let y = ((i.wrapping_mul(40503) >> 4) % 1000) as f32 / 1000.0 * h * 0.62;
        let a = 18 + (i % 4) * 12;
        p.circle(Point::new(x, y), 1.4, Color::WHITE.with_alpha(a as u8));
    }
    let bh = bar_h(shell);
    p.rounded_rect_gradient(
        Rect::new(0.0, h - bh - 120.0, w, 120.0),
        0.0,
        accent.with_alpha(0),
        accent.with_alpha(26),
    );
    p.rounded_rect_gradient(
        Rect::new(0.0, h - bh - 60.0, w, 60.0),
        0.0,
        Color::BLACK.with_alpha(0),
        Color::BLACK.with_alpha(70),
    );
}

/// Desktop icons: pinned apps + All Apps in a left column grid,
/// with hover, selection and pressed states and shadowed labels.
fn draw_desktop_icons(shell: &Shell, text: &Text, p: &mut Painter, h: f32) {
    let bh = bar_h(shell);
    for (i, (name, exec)) in desktop_apps(shell).iter().enumerate() {
        let cell = desktop_icon_rect(i, h, bh);
        let selected = shell.desktop_selected == Some(i);
        let hover = cell.contains(shell.hover) && shell.view == View::Desktop;
        let pressed = shell.pressed.is_some_and(|pt| cell.contains(pt));
        if selected || hover {
            p.rounded_rect(
                cell,
                14.0,
                Color::WHITE.with_alpha(if selected {
                    52
                } else if pressed {
                    44
                } else {
                    30
                }),
            );
            p.border(
                cell,
                14.0,
                1.0,
                Color::WHITE.with_alpha(if selected { 110 } else { 60 }),
            );
        }
        let center = Point::new(cell.center().x, cell.y() + 34.0);
        if exec == "@launcher" {
            let tile = Rect::new(center.x - 26.0, center.y - 26.0, 52.0, 52.0);
            p.shadow(
                tile,
                14.0,
                Point::new(0.0, 4.0),
                10.0,
                Color::BLACK.with_alpha(90),
            );
            p.rounded_rect_gradient(
                tile,
                14.0,
                mix(accent(shell), Color::WHITE, 0.18),
                accent(shell),
            );
            draw_crab(p, center.x, center.y + 2.0, 17.0, &shell.config.crab);
        } else {
            let (icon, tile) = suite_app_by_exec(exec)
                .map(|a| (a.icon, a.tile_rgb))
                .unwrap_or((SuiteIcon::Generic, 0x64748b));
            draw_app_tile(p, text, icon, tile, name, center, 52.0);
        }
        let label = text.fit(name, 13.0, cell.width() - 6.0);
        let lx = cell.center().x - text.width(&label, 13.0) / 2.0;
        text.draw(
            p,
            &label,
            lx + 1.0,
            cell.y() + 80.0,
            13.0,
            Color::BLACK.with_alpha(160),
        );
        text.draw(p, &label, lx, cell.y() + 79.0, 13.0, Color::WHITE);
    }
}

/// Small opaque tooltip above a taskbar button.
fn draw_tooltip(text: &Text, p: &mut Painter, pal: &Pal, anchor: Rect, label: &str, bar_top: f32) {
    let tw = text.width(label, 12.5) + 20.0;
    let r = Rect::new(
        (anchor.center().x - tw / 2.0).clamp(6.0, f32::MAX),
        bar_top - 40.0,
        tw,
        30.0,
    );
    p.shadow(
        r,
        8.0,
        Point::new(0.0, 4.0),
        10.0,
        Color::BLACK.with_alpha(90),
    );
    p.rounded_rect(r, 8.0, pal.panel);
    p.border(r, 8.0, 1.0, pal.border);
    text.draw(
        p,
        label,
        r.center().x - text.width(label, 12.5) / 2.0,
        r.center().y + 4.5,
        12.5,
        pal.text,
    );
}

/// Tray glyphs (bell, clipboard, calculator, camera) drawn with
/// primitives — no emoji, no icon font.
fn draw_tray_glyph(p: &mut Painter, i: usize, c: Point, color: Color) {
    match i {
        0 => {
            icon_arc(
                p,
                Point::new(c.x, c.y + 2.0),
                8.0,
                std::f32::consts::PI,
                std::f32::consts::TAU,
                2.2,
                color,
            );
            p.line(
                Point::new(c.x - 8.0, c.y + 2.0),
                Point::new(c.x - 10.0, c.y + 8.0),
                2.2,
                color,
            );
            p.line(
                Point::new(c.x + 8.0, c.y + 2.0),
                Point::new(c.x + 10.0, c.y + 8.0),
                2.2,
                color,
            );
            p.line(
                Point::new(c.x - 10.0, c.y + 8.0),
                Point::new(c.x + 10.0, c.y + 8.0),
                2.2,
                color,
            );
            p.circle(Point::new(c.x, c.y + 12.0), 2.4, color);
            p.circle(Point::new(c.x, c.y - 8.0), 2.0, color);
        }
        1 => {
            p.border(
                Rect::new(c.x - 8.0, c.y - 10.0, 16.0, 21.0),
                3.0,
                2.2,
                color,
            );
            p.rounded_rect(Rect::new(c.x - 4.5, c.y - 13.0, 9.0, 6.0), 2.0, color);
            for dy in [-2.0, 3.0, 8.0] {
                p.line(
                    Point::new(c.x - 4.5, c.y + dy),
                    Point::new(c.x + 4.5, c.y + dy),
                    2.0,
                    color,
                );
            }
        }
        2 => {
            p.border(
                Rect::new(c.x - 8.0, c.y - 11.0, 16.0, 22.0),
                3.0,
                2.2,
                color,
            );
            p.line(
                Point::new(c.x - 4.5, c.y - 6.0),
                Point::new(c.x + 4.5, c.y - 6.0),
                2.4,
                color,
            );
            for dy in [0.0, 5.5] {
                for dx in [-4.5, 0.0, 4.5] {
                    p.circle(Point::new(c.x + dx, c.y + dy), 1.6, color);
                }
            }
        }
        _ => {
            p.border(
                Rect::new(c.x - 11.0, c.y - 7.0, 22.0, 16.0),
                3.5,
                2.2,
                color,
            );
            p.rounded_rect(Rect::new(c.x - 5.0, c.y - 11.0, 10.0, 5.0), 2.0, color);
            p.circle_border(Point::new(c.x, c.y + 1.0), 4.6, 2.2, color);
        }
    }
}

fn draw(shell: &Shell, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    draw_wallpaper(shell, &mut p, w, h);
    let (clock, date) = now_clock(shell);
    // Clock widget, top-right, right-aligned with the brand line.
    let cw = text.width(&clock, 52.0);
    text.draw(
        &mut p,
        &clock,
        w - cw - 40.0,
        84.0,
        52.0,
        Color::WHITE.with_alpha(245),
    );
    let dw = text.width(&date, 17.0);
    text.draw(
        &mut p,
        &date,
        w - dw - 42.0,
        112.0,
        17.0,
        Color::WHITE.with_alpha(200),
    );
    let brand = "Crabby";
    let bw = text.width(brand, 15.0);
    draw_crab(&mut p, w - bw - 62.0, 132.0, 10.0, &shell.config.crab);
    text.draw(
        &mut p,
        brand,
        w - bw - 42.0,
        138.0,
        15.0,
        Color::WHITE.with_alpha(170),
    );
    draw_desktop_icons(shell, text, &mut p, h);
    // Status pill above the taskbar, bottom-left.
    if !shell.status.is_empty() {
        let label = text.fit(&shell.status, 13.0, w * 0.5);
        let pw = text.width(&label, 13.0) + 28.0;
        let pill = Rect::new(16.0, h - bar_h(shell) - 48.0, pw, 34.0);
        p.shadow(
            pill,
            17.0,
            Point::new(0.0, 4.0),
            12.0,
            Color::BLACK.with_alpha(90),
        );
        p.rounded_rect(pill, 17.0, Color::BLACK.with_alpha(120));
        p.border(pill, 17.0, 1.0, Color::WHITE.with_alpha(50));
        p.circle(
            Point::new(pill.x() + 16.0, pill.center().y),
            3.5,
            accent(shell),
        );
        text.draw(
            &mut p,
            &label,
            pill.x() + 27.0,
            pill.center().y + 4.5,
            13.0,
            Color::WHITE.with_alpha(235),
        );
    }
    if shell.view != View::Desktop {
        draw_panel(shell, text, &mut p, w, h);
    }
    if shell.pending_confirm.is_some() {
        draw_confirm(shell, text, &mut p, w, h);
    }
    if shell.power_confirm.is_some() {
        draw_power_confirm(shell, text, &mut p, w, h);
    }
    draw_taskbar(shell, text, &mut p, w, h, &clock, &date);
    draw_toast(shell, text, &mut p, w);
    if shell.alt_tab.is_some() {
        draw_alt_tab(shell, text, &mut p, w, h);
    }
}

fn draw_taskbar(
    shell: &Shell,
    text: &Text,
    p: &mut Painter,
    w: f32,
    h: f32,
    clock: &str,
    date: &str,
) {
    let pal = palette(&shell.theme);
    let bh = bar_h(shell);
    let bar = Rect::new(0.0, h - bh, w, bh);
    // Glass chrome in every theme; menus/modals above stay opaque.
    p.glass_panel(
        bar,
        0.0,
        pal.bar,
        if shell.theme.is_glass() { 8.0 } else { 4.0 },
    );
    p.line(
        Point::new(0.0, h - bh + 0.5),
        Point::new(w, h - bh + 0.5),
        1.0,
        Color::WHITE.with_alpha(if shell.theme.kind == ThemeKind::Light {
            160
        } else {
            56
        }),
    );
    p.line(
        Point::new(0.0, h - bh),
        Point::new(w, h - bh),
        1.0,
        pal.border,
    );
    let pins = shell.config.pinned.len();
    let mut tooltip: Option<(Rect, String)> = None;
    // Start button: crab mark + label, accent when open.
    let sr = start_rect(w, h, bh, pins);
    let active = shell.view == View::Launcher;
    if active {
        p.rounded_rect_gradient(
            sr,
            12.0,
            mix(accent(shell), Color::WHITE, 0.16),
            accent(shell),
        );
    } else if sr.contains(shell.hover) {
        p.rounded_rect(sr, 12.0, pal.bar_card_hover);
    } else {
        p.rounded_rect(sr, 12.0, pal.bar_card);
    }
    draw_crab(
        p,
        sr.x() + 29.0,
        sr.center().y + 2.0,
        12.0,
        &shell.config.crab,
    );
    text.draw(
        p,
        &text.fit(&shell.config.start_label, 15.5, sr.width() - 52.0),
        sr.x() + 50.0,
        sr.center().y + 5.5,
        15.5,
        if active { Color::WHITE } else { pal.bar_text },
    );
    // Pinned apps: icon buttons with running indicators + tooltips.
    for (i, (name, exec)) in shell.config.pinned.iter().enumerate() {
        let r = pinned_rect(i, w, h, bh, pins);
        if r.right() > tray_rect(0, w, h, bh).x() - 8.0 {
            break;
        }
        let running = shell.launched.iter().any(|n| n == name)
            || suite_app_by_exec(exec).is_some_and(|a| shell.launched.iter().any(|n| n == a.name));
        let hov = r.contains(shell.hover);
        let pressed = shell.pressed.is_some_and(|pt| r.contains(pt));
        if hov || running {
            p.rounded_rect(
                r,
                12.0,
                if hov && !pressed {
                    pal.bar_card_hover
                } else {
                    pal.bar_card
                },
            );
        }
        let (icon, tile) = suite_app_by_exec(exec)
            .map(|a| (a.icon, a.tile_rgb))
            .unwrap_or((SuiteIcon::Generic, 0x64748b));
        let lift = if hov && !pressed { 2.0 } else { 0.0 };
        draw_app_tile(
            p,
            text,
            icon,
            tile,
            name,
            Point::new(r.center().x, r.center().y - 2.0 - lift),
            if hov { 34.0 } else { 32.0 },
        );
        if running {
            p.rounded_rect(
                Rect::new(r.center().x - 9.0, r.bottom() - 4.0, 18.0, 3.5),
                1.75,
                accent(shell),
            );
        } else {
            p.circle(
                Point::new(r.center().x, r.bottom() - 2.5),
                1.6,
                pal.bar_muted.with_alpha(90),
            );
        }
        if hov {
            tooltip = Some((r, name.clone()));
        }
    }
    // Workspace chips, left (click to switch; dot = urgent window).
    for i in 0..shell.workspaces.count {
        let r = workspace_chip_rect(i, w, h, bh, shell.workspaces.count);
        let on = i == shell.workspaces.current;
        let hov = r.contains(shell.hover);
        p.rounded_rect(
            r,
            10.0,
            if on {
                accent(shell)
            } else if hov {
                pal.bar_card_hover
            } else {
                pal.bar_card
            },
        );
        let label = (i + 1).to_string();
        text.draw(
            p,
            &label,
            r.center().x - text.width(&label, 13.0) / 2.0,
            r.center().y + 5.0,
            13.0,
            if on { Color::WHITE } else { pal.bar_text },
        );
        if shell.workspaces.urgent_count(i) > 0 {
            p.circle(
                Point::new(r.right() - 6.0, r.y() + 6.0),
                4.0,
                Color::rgb(0xdc, 0x26, 0x26),
            );
        }
        if hov {
            tooltip = Some((r, format!("Workspace {}", i + 1)));
        }
    }
    // Tray: glyph buttons with tooltips; unread badge on alerts.
    for (i, label) in ["Notifications", "Clipboard", "Calculator", "Screenshot"]
        .iter()
        .enumerate()
    {
        let r = tray_rect(i, w, h, bh);
        let on = matches!(
            (i, shell.view),
            (0, View::Notifications) | (1, View::Clipboard) | (2, View::Calculator)
        );
        let hov = r.contains(shell.hover);
        if on {
            p.rounded_rect(r, 12.0, accent(shell));
        } else if hov {
            p.rounded_rect(r, 12.0, pal.bar_card_hover);
        }
        draw_tray_glyph(
            p,
            i,
            r.center(),
            if on { Color::WHITE } else { pal.bar_text },
        );
        if i == 0 && shell.notifications.unread() > 0 {
            let badge = Rect::new(r.right() - 17.0, r.y() + 1.0, 17.0, 17.0);
            p.rounded_rect(badge, 8.5, Color::rgb(0xdc, 0x26, 0x26));
            p.border(badge, 8.5, 1.5, pal.bar);
            let n = shell.notifications.unread().min(99).to_string();
            text.draw(
                p,
                &n,
                badge.center().x - text.width(&n, 10.0) / 2.0,
                badge.center().y + 3.5,
                10.0,
                Color::WHITE,
            );
        }
        if hov {
            tooltip = Some((r, label.to_string()));
        }
    }
    // Clock + date block (click: Quick Settings).
    if shell.config.show_clock && shell.settings.show_taskbar_clock {
        let cr = clock_rect(w, h, bh);
        let on = shell.view == View::Quick;
        if cr.contains(shell.hover) || on {
            p.rounded_rect(
                cr,
                12.0,
                if on {
                    accent(shell)
                } else {
                    pal.bar_card_hover
                },
            );
        }
        let cw = text.width(clock, 16.5);
        text.draw(
            p,
            clock,
            cr.right() - cw - 14.0,
            cr.center().y - 3.0,
            16.5,
            if on { Color::WHITE } else { pal.bar_text },
        );
        let dw = text.width(date, 11.5);
        text.draw(
            p,
            date,
            cr.right() - dw - 14.0,
            cr.center().y + 14.0,
            11.5,
            if on {
                Color::WHITE.with_alpha(210)
            } else {
                pal.bar_muted
            },
        );
        if cr.contains(shell.hover) {
            tooltip = Some((cr, "Quick Settings".into()));
        }
    }
    // Show-desktop sliver.
    let sd = show_desktop_rect(w, h, bh);
    if sd.contains(shell.hover) {
        p.fill_rect(sd, pal.bar_card_hover);
        tooltip = Some((sd, "Show desktop".into()));
    }
    if let Some((anchor, label)) = tooltip {
        draw_tooltip(text, p, &pal, anchor, &label, h - bh);
    }
}

/// Opaque confirmation for a power action (glass is chrome-only).
fn draw_power_confirm(shell: &Shell, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let Some(action) = shell.power_confirm else {
        return;
    };
    let pal = palette(&shell.theme);
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(110));
    let r = power_confirm_dialog_rect(w, h);
    p.shadow(
        r,
        18.0,
        Point::new(0.0, 12.0),
        28.0,
        Color::BLACK.with_alpha(140),
    );
    p.rounded_rect(r, 18.0, pal.panel);
    p.border(r, 18.0, 1.0, pal.border);
    text.draw(
        p,
        action.label(),
        r.x() + 28.0,
        r.y() + 48.0,
        22.0,
        pal.text,
    );
    text.draw(
        p,
        &text.fit(action.detail(), 14.5, r.width() - 56.0),
        r.x() + 28.0,
        r.y() + 78.0,
        14.5,
        pal.muted,
    );
    text.draw(
        p,
        "Unsaved work in open apps may be lost.",
        r.x() + 28.0,
        r.y() + 102.0,
        13.0,
        pal.faint,
    );
    let (cancel, confirm) = power_confirm_rects(r);
    for (btn, label, danger) in [(cancel, "Cancel", false), (confirm, action.label(), true)] {
        p.rounded_rect(
            btn,
            10.0,
            if danger {
                Color::rgb(0xdc, 0x26, 0x26)
            } else if btn.contains(shell.hover) {
                pal.card_hover
            } else {
                pal.card
            },
        );
        if !danger {
            p.border(btn, 10.0, 1.0, pal.border);
        }
        text.draw(
            p,
            label,
            btn.center().x - text.width(label, 14.0) / 2.0,
            btn.center().y + 5.0,
            14.0,
            if danger { Color::WHITE } else { pal.text },
        );
    }
}
fn power_confirm_rects(r: Rect) -> (Rect, Rect) {
    (
        Rect::new(r.right() - 268.0, r.bottom() - 62.0, 118.0, 40.0),
        Rect::new(r.right() - 140.0, r.bottom() - 62.0, 118.0, 40.0),
    )
}
fn power_confirm_dialog_rect(w: f32, h: f32) -> Rect {
    Rect::new((w - 420.0) / 2.0, (h - 210.0) / 2.0, 420.0, 210.0)
}

fn panel_title(view: View) -> &'static str {
    match view {
        View::Launcher => "Apps",
        View::Tasks => "Task Manager",
        View::Control => "Settings",
        View::Utilities => "Crabby Suite",
        View::Notifications => "Notifications",
        View::Clipboard => "Clipboard",
        View::Calculator => "Calculator",
        View::Quick => "Quick Settings",
        View::Desktop => "",
    }
}

fn clear_btn_rect(body: Rect) -> Rect {
    Rect::new(body.right() - 120.0, body.y(), 120.0, 36.0)
}
fn calc_buttons(body: Rect) -> Vec<(&'static str, Rect)> {
    let gw = body.width().min(440.0);
    let bw = (gw - 30.0) / 4.0;
    let rows: [&[&str]; 5] = [
        &["C", "Del", "%", "/"],
        &["7", "8", "9", "*"],
        &["4", "5", "6", "-"],
        &["1", "2", "3", "+"],
        &["0", ".", "="],
    ];
    let mut out = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        for (c, label) in row.iter().enumerate() {
            let span = if *label == "=" { 2.0 } else { 1.0 };
            out.push((
                *label,
                Rect::new(
                    body.x() + c as f32 * (bw + 10.0),
                    body.y() + 118.0 + r as f32 * 66.0,
                    bw * span + 10.0 * (span - 1.0),
                    56.0,
                ),
            ));
        }
    }
    out
}

// ---------- launcher / suite layout (shared by draw + click) ----------
fn launcher_cols(body: Rect) -> usize {
    if body.width() >= 760.0 {
        7
    } else if body.width() >= 620.0 {
        6
    } else if body.width() >= 500.0 {
        5
    } else {
        4
    }
}
/// Grid top: search (44) + gap + chips (32) + section label row.
fn launcher_grid_top(body: Rect) -> f32 {
    body.y() + 108.0
}
const LAUNCHER_CELL_H: f32 = 80.0;
const LAUNCHER_ROW_H: f32 = 84.0;
/// Rows that fit above the pager row and (when shown) the
/// Recommended strip.
fn launcher_rows(body: Rect, recommended: bool) -> usize {
    let reserve = if recommended { 84.0 } else { 4.0 };
    let avail = body.bottom() - launcher_grid_top(body) - reserve - 28.0;
    (((avail / LAUNCHER_ROW_H).floor() as i32).clamp(1, 6)) as usize
}
fn launcher_per_page(body: Rect, recommended: bool) -> usize {
    launcher_cols(body) * launcher_rows(body, recommended)
}
fn launcher_cell(body: Rect, i: usize) -> Rect {
    let cols = launcher_cols(body);
    let cw = body.width() / cols as f32;
    Rect::new(
        body.x() + (i % cols) as f32 * cw + 4.0,
        launcher_grid_top(body) + (i / cols) as f32 * LAUNCHER_ROW_H,
        cw - 8.0,
        LAUNCHER_CELL_H,
    )
}
/// Recommended (recently launched) strip below the grid.
fn recommended_top(body: Rect, recommended: bool) -> f32 {
    launcher_grid_top(body) + launcher_rows(body, recommended) as f32 * LAUNCHER_ROW_H + 4.0
}
fn recommended_card_rect(body: Rect, recommended: bool, i: usize) -> Rect {
    let cw = (body.width() - 36.0) / 4.0;
    Rect::new(
        body.x() + i as f32 * (cw + 12.0),
        recommended_top(body, recommended) + 22.0,
        cw,
        54.0,
    )
}
/// Show Recommended only for the unfiltered Start view with real
/// launch history and room for it — never placeholder content.
fn show_recommended(shell: &Shell, body: Rect) -> bool {
    shell.query.is_empty()
        && shell.filter == LauncherFilter::All
        && !shell.launched.is_empty()
        && body.height() >= 470.0
}
fn recommended_apps(shell: &Shell) -> Vec<LauncherApp> {
    let mut out: Vec<LauncherApp> = Vec::new();
    for name in shell.launched.iter().rev() {
        if out.iter().any(|a: &LauncherApp| &a.name == name) {
            continue;
        }
        if let Some(app) = shell.apps.iter().find(|a| &a.name == name) {
            out.push(app.clone());
        }
        if out.len() == 4 {
            break;
        }
    }
    out
}
fn chip_rects(body: Rect) -> Vec<Rect> {
    const WIDTHS: [f32; 8] = [52.0, 118.0, 86.0, 70.0, 88.0, 76.0, 84.0, 92.0];
    let total: f32 = WIDTHS.iter().sum::<f32>() + 7.0 * 8.0;
    let scale = (body.width() / total).min(1.0);
    let mut x = body.x();
    WIDTHS
        .iter()
        .map(|w| {
            let r = Rect::new(x, body.y() + 52.0, w * scale, 30.0);
            x += w * scale + 8.0 * scale;
            r
        })
        .collect()
}
fn page_btn_rects(body: Rect) -> (Rect, Rect) {
    (
        Rect::new(body.right() - 180.0, body.bottom() - 30.0, 84.0, 28.0),
        Rect::new(body.right() - 88.0, body.bottom() - 30.0, 84.0, 28.0),
    )
}
fn suite_card_rect(body: Rect, i: usize) -> Rect {
    let cw = (body.width() - 16.0) / 3.0;
    let ch = ((body.height() - 76.0) / 2.0).min(206.0);
    Rect::new(
        body.x() + (i % 3) as f32 * (cw + 8.0),
        body.y() + (i / 3) as f32 * (ch + 8.0),
        cw,
        ch,
    )
}
fn shell_tool_rect(body: Rect, i: usize) -> Rect {
    let card_bottom = suite_card_rect(body, 3).bottom();
    let tw = (body.width() - 32.0) / SHELL_TOOLS.len() as f32;
    Rect::new(
        body.x() + i as f32 * (tw + 8.0),
        card_bottom + 14.0,
        tw,
        40.0,
    )
}
fn workspace_chip_rect(i: usize, _w: f32, h: f32, bh: f32, _count: usize) -> Rect {
    Rect::new(
        12.0 + i as f32 * 38.0,
        h - bh + (bh - 34.0) / 2.0,
        32.0,
        34.0,
    )
}
fn toast_rect(w: f32) -> Rect {
    Rect::new(w - 396.0, 16.0, 380.0, 120.0)
}
fn toast_action_rects(r: Rect, n: usize) -> Vec<Rect> {
    (0..n.min(3))
        .map(|i| {
            Rect::new(
                r.x() + 16.0 + i as f32 * 118.0,
                r.bottom() - 40.0,
                110.0,
                30.0,
            )
        })
        .collect()
}
/// Notification toast (top-right) for the newest alert; action
/// buttons invoke the sender's actions over D-Bus.
fn draw_toast(shell: &Shell, text: &Text, p: &mut Painter, w: f32) {
    if shell.view == View::Notifications {
        return; // the panel itself is the notification surface
    }
    let Some((id, since)) = shell.toast else {
        return;
    };
    if since.elapsed() > Duration::from_secs(8) {
        return;
    }
    let Some(n) = shell.notifications.get(id) else {
        return;
    };
    let r = toast_rect(w);
    p.shadow(
        r,
        14.0,
        Point::new(0.0, 8.0),
        20.0,
        Color::BLACK.with_alpha(110),
    );
    p.glass_panel(r, 14.0, panel_bg(shell), 8.0);
    p.border(r, 14.0, 1.0, fg_a(shell, 56));
    if n.urgency == Urgency::Critical {
        p.rounded_rect(
            Rect::new(r.x(), r.y() + 12.0, 4.0, r.height() - 24.0),
            2.0,
            Color::rgb(0xdc, 0x26, 0x26),
        );
    }
    text.draw(
        p,
        &text.fit(&n.app, 12.0, r.width() - 32.0),
        r.x() + 16.0,
        r.y() + 22.0,
        12.0,
        fg_a(shell, 170),
    );
    text.draw(
        p,
        &text.fit(&n.title, 16.0, r.width() - 32.0),
        r.x() + 16.0,
        r.y() + 44.0,
        16.0,
        fg(shell),
    );
    if !n.body.is_empty() {
        text.draw(
            p,
            &text.fit(&n.body, 13.0, r.width() - 32.0),
            r.x() + 16.0,
            r.y() + 64.0,
            13.0,
            fg_a(shell, 190),
        );
    }
    for (i, action) in n.actions.iter().take(3).enumerate() {
        let br = toast_action_rects(r, n.actions.len())[i];
        let primary = action.id == "default";
        p.rounded_rect(
            br,
            8.0,
            if primary {
                accent(shell)
            } else {
                fg_a(shell, 34)
            },
        );
        let label = text.fit(&action.label, 13.0, br.width() - 12.0);
        text.draw(
            p,
            &label,
            br.center().x - text.width(&label, 13.0) / 2.0,
            br.center().y + 5.0,
            13.0,
            if primary { Color::WHITE } else { fg(shell) },
        );
    }
}
fn alt_tab_rect(w: f32, h: f32, count: usize) -> Rect {
    let pw = (w - 80.0).clamp(320.0, 760.0);
    let ph = 64.0 + count.min(8) as f32 * 52.0;
    Rect::new((w - pw) / 2.0, (h - ph) / 2.0, pw, ph)
}
fn draw_alt_tab(shell: &Shell, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let Some(session) = &shell.alt_tab else {
        return;
    };
    let r = alt_tab_rect(w, h, session.order.len());
    p.shadow(
        r,
        16.0,
        Point::new(0.0, 10.0),
        24.0,
        Color::BLACK.with_alpha(120),
    );
    p.glass_panel(r, 16.0, panel_bg(shell), 8.0);
    p.border(r, 16.0, 1.0, fg_a(shell, 56));
    text.draw(
        p,
        "Switch window",
        r.x() + 24.0,
        r.y() + 36.0,
        18.0,
        fg(shell),
    );
    text.draw(
        p,
        "Alt+Tab cycles · Enter switches · Esc cancels",
        r.right() - 24.0 - text.width("Alt+Tab cycles · Enter switches · Esc cancels", 12.0),
        r.y() + 36.0,
        12.0,
        fg_a(shell, 170),
    );
    for (i, id) in session.order.iter().take(8).enumerate() {
        let Some(win) = shell.workspaces.get(*id) else {
            continue;
        };
        let row = Rect::new(
            r.x() + 16.0,
            r.y() + 52.0 + i as f32 * 52.0,
            r.width() - 32.0,
            44.0,
        );
        let selected = i == session.index;
        p.rounded_rect(
            row,
            10.0,
            if selected {
                accent(shell)
            } else {
                fg_a(shell, 20)
            },
        );
        let fg_row = if selected { Color::WHITE } else { fg(shell) };
        text.draw(
            p,
            &text.fit(&win.title, 15.0, row.width() - 220.0),
            row.x() + 16.0,
            row.center().y + 5.0,
            15.0,
            fg_row,
        );
        let meta = format!(
            "{} · workspace {}",
            win.app,
            win.workspace
                .map(|ws| (ws + 1).to_string())
                .unwrap_or_else(|| "all".into())
        );
        text.draw(
            p,
            &meta,
            row.right() - 16.0 - text.width(&meta, 12.0),
            row.center().y + 4.0,
            12.0,
            if selected {
                Color::WHITE.with_alpha(210)
            } else {
                fg_a(shell, 170)
            },
        );
    }
}
fn quick_tile_rect(body: Rect, i: usize) -> Rect {
    let cw = body.width() / 3.0;
    Rect::new(
        body.x() + (i % 3) as f32 * cw + 5.0,
        body.y() + (i / 3) as f32 * 104.0,
        cw - 10.0,
        94.0,
    )
}
fn notif_action_rect(row: Rect) -> Rect {
    Rect::new(row.right() - 132.0, row.center().y - 16.0, 116.0, 32.0)
}

/// Start footer: user profile (left), Settings + Power (right),
/// and the opaque power menu when open.
fn draw_start_footer(shell: &Shell, text: &Text, p: &mut Painter, r: Rect, pal: &Pal) {
    let footer = start_footer_rect(r);
    p.fill_rect(
        Rect::new(
            footer.x() + 1.0,
            footer.y(),
            footer.width() - 2.0,
            footer.height() - 1.0,
        ),
        pal.card.with_alpha(120),
    );
    p.line(
        Point::new(footer.x() + 16.0, footer.y()),
        Point::new(footer.right() - 16.0, footer.y()),
        1.0,
        pal.border,
    );
    // User chip.
    let user = session_user();
    let ur = start_user_rect(r);
    if ur.contains(shell.hover) {
        p.rounded_rect(ur, 12.0, pal.card_hover);
    }
    let avatar = Point::new(ur.x() + 24.0, ur.center().y);
    p.circle(avatar, 17.0, accent(shell));
    p.circle(
        Point::new(avatar.x - 5.0, avatar.y - 6.0),
        9.0,
        Color::WHITE.with_alpha(52),
    );
    let initial = user
        .chars()
        .next()
        .unwrap_or('C')
        .to_uppercase()
        .to_string();
    text.draw(
        p,
        &initial,
        avatar.x - text.width(&initial, 16.0) / 2.0,
        avatar.y + 5.5,
        16.0,
        Color::WHITE,
    );
    text.draw(
        p,
        &text.fit(&user, 14.5, ur.width() - 58.0),
        ur.x() + 50.0,
        ur.center().y - 1.0,
        14.5,
        pal.text,
    );
    text.draw(
        p,
        "Crabby Shell",
        ur.x() + 50.0,
        ur.center().y + 16.0,
        11.5,
        pal.faint,
    );
    // Settings + Power buttons.
    let sb = start_settings_btn_rect(r);
    if sb.contains(shell.hover) {
        p.rounded_rect(sb, 12.0, pal.card_hover);
    }
    draw_suite_icon(
        p,
        SuiteIcon::Settings,
        sb.center(),
        13.0,
        pal.muted,
        pal.panel,
    );
    let pb = start_power_btn_rect(r);
    if shell.power_menu {
        p.rounded_rect(pb, 12.0, accent(shell));
    } else if pb.contains(shell.hover) {
        p.rounded_rect(pb, 12.0, pal.card_hover);
    }
    draw_power_glyph(
        p,
        pb.center(),
        if shell.power_menu {
            Color::WHITE
        } else {
            pal.muted
        },
    );
    if shell.power_menu {
        let menu = power_menu_rect(r);
        p.shadow(
            menu,
            14.0,
            Point::new(0.0, 8.0),
            20.0,
            Color::BLACK.with_alpha(120),
        );
        p.rounded_rect(menu, 14.0, pal.panel);
        p.border(menu, 14.0, 1.0, pal.border);
        for (i, action) in PowerAction::ALL.iter().enumerate() {
            let item = power_menu_item_rect(menu, i);
            if item.contains(shell.hover) {
                p.rounded_rect(item, 10.0, pal.card_hover);
            }
            draw_power_glyph(p, Point::new(item.x() + 22.0, item.center().y), pal.muted);
            text.draw(
                p,
                action.label(),
                item.x() + 42.0,
                item.center().y + 5.0,
                14.0,
                pal.text,
            );
        }
    }
}
fn draw_power_glyph(p: &mut Painter, c: Point, color: Color) {
    icon_arc(
        p,
        c,
        9.0,
        -std::f32::consts::FRAC_PI_2 + 0.65,
        -std::f32::consts::FRAC_PI_2 - 0.65 + std::f32::consts::TAU,
        2.4,
        color,
    );
    p.line(
        Point::new(c.x, c.y - 12.0),
        Point::new(c.x, c.y - 2.0),
        2.6,
        color,
    );
}

fn draw_panel(shell: &Shell, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let pal = palette(&shell.theme);
    let r = panel_rect_for(shell.view, w, h, bar_h(shell));
    let t = &shell.theme;
    let fg = t.text;
    p.shadow(
        r,
        20.0,
        Point::new(0.0, 14.0),
        32.0,
        Color::BLACK.with_alpha(140),
    );
    // Opaque dialog surface in every theme, Glass included: the
    // panel never lets the wallpaper bleed through its text.
    p.rounded_rect(r, 20.0, pal.panel);
    p.border(r, 20.0, 1.0, pal.border);
    if shell.view == View::Launcher {
        draw_crab(p, r.x() + 42.0, r.y() + 34.0, 15.0, &shell.config.crab);
        text.draw(p, "Start", r.x() + 68.0, r.y() + 41.0, 23.0, pal.text);
    } else {
        text.draw(
            p,
            panel_title(shell.view),
            r.x() + 24.0,
            r.y() + 42.0,
            24.0,
            pal.text,
        );
    }
    // View tabs in a segmented track.
    p.rounded_rect(
        Rect::new(r.right() - 404.0, r.y() + 13.0, 388.0, 40.0),
        12.0,
        pal.card,
    );
    p.border(
        Rect::new(r.right() - 404.0, r.y() + 13.0, 388.0, 40.0),
        12.0,
        1.0,
        pal.border,
    );
    for (i, (label, _)) in [
        ("Apps", View::Launcher),
        ("Tasks", View::Tasks),
        ("Settings", View::Control),
        ("Suite", View::Utilities),
    ]
    .iter()
    .enumerate()
    {
        let tr = Rect::new(
            r.right() - 400.0 + i as f32 * 96.0,
            r.y() + 16.0,
            92.0,
            34.0,
        );
        let on = panel_title(shell.view)
            == panel_title([View::Launcher, View::Tasks, View::Control, View::Utilities][i]);
        if on {
            p.rounded_rect_gradient(
                tr,
                9.0,
                mix(accent(shell), Color::WHITE, 0.14),
                accent(shell),
            );
        } else if tr.contains(shell.hover) {
            p.rounded_rect(tr, 9.0, pal.card_hover);
        }
        text.draw(
            p,
            label,
            tr.center().x - text.width(label, 14.0) / 2.0,
            tr.center().y + 5.0,
            14.0,
            if on { Color::WHITE } else { pal.muted },
        );
    }
    let body = panel_body(shell.view, r);
    match shell.view {
        View::Launcher => {
            // Search field with magnifier glyph + accent focus ring.
            let search = Rect::new(body.x(), body.y(), body.width(), 44.0);
            p.rounded_rect(search, 12.0, pal.card);
            p.border(search, 12.0, 1.5, accent(shell).with_alpha(170));
            let sc = Point::new(search.x() + 24.0, search.center().y - 1.0);
            p.circle_border(sc, 7.0, 2.2, pal.faint);
            p.line(
                Point::new(sc.x + 5.0, sc.y + 5.0),
                Point::new(sc.x + 11.0, sc.y + 11.0),
                2.4,
                pal.faint,
            );
            let q = if shell.query.is_empty() {
                "Search apps, settings and files"
            } else {
                &shell.query
            };
            text.draw(
                p,
                &text.fit(q, 15.5, search.width() - 64.0),
                search.x() + 46.0,
                search.center().y + 5.5,
                15.5,
                if shell.query.is_empty() {
                    pal.faint
                } else {
                    pal.text
                },
            );
            // Category chips (search always spans suite + installed).
            for (i, chip) in LauncherFilter::CHIPS.iter().enumerate() {
                let cr = chip_rects(body)[i];
                let on = shell.query.is_empty() && *chip == shell.filter;
                p.rounded_rect(
                    cr,
                    16.0,
                    if on {
                        accent(shell)
                    } else if cr.contains(shell.hover) {
                        pal.card_hover
                    } else {
                        pal.card
                    },
                );
                if !on {
                    p.border(cr, 16.0, 1.0, pal.border);
                }
                let label = text.fit(chip.label(), 13.0, cr.width() - 10.0);
                text.draw(
                    p,
                    &label,
                    cr.center().x - text.width(&label, 13.0) / 2.0,
                    cr.center().y + 4.5,
                    13.0,
                    if on { Color::WHITE } else { pal.muted },
                );
            }
            let apps = launcher_apps(&shell.apps, shell.filter, &shell.query);
            let recommended = show_recommended(shell, body);
            // Section label + count.
            let section = if !shell.query.is_empty() {
                "Results"
            } else {
                match shell.filter {
                    LauncherFilter::All => "Pinned",
                    LauncherFilter::Installed => "Installed apps",
                    LauncherFilter::Category(c) => c.label(),
                }
            };
            text.draw(p, section, body.x() + 2.0, body.y() + 100.0, 15.0, pal.text);
            let count = format!("{} apps", apps.len());
            text.draw(
                p,
                &count,
                body.right() - text.width(&count, 12.5) - 2.0,
                body.y() + 100.0,
                12.5,
                pal.faint,
            );
            let per_page = launcher_per_page(body, recommended);
            let pages = apps.len().div_ceil(per_page).max(1);
            let page = shell.page.min(pages - 1);
            for (i, app) in apps.iter().skip(page * per_page).take(per_page).enumerate() {
                let cell = launcher_cell(body, i);
                let sel = page * per_page + i == shell.selected;
                // Transparent at rest like a real launcher; card on
                // hover, accent tint + ring on keyboard selection.
                if sel {
                    p.rounded_rect(cell, 14.0, pal.selected);
                    p.border(cell, 14.0, 1.5, accent(shell));
                } else if cell.contains(shell.hover) {
                    p.rounded_rect(cell, 14.0, pal.card_hover);
                }
                draw_app_tile(
                    p,
                    text,
                    app.icon,
                    app.tile_rgb,
                    &app.name,
                    Point::new(cell.center().x, cell.y() + 27.0),
                    44.0,
                );
                let shown = if text.width(&app.name, 12.5) > cell.width() - 4.0 {
                    &app.short_name
                } else {
                    &app.name
                };
                let label = text.fit(shown, 12.5, cell.width() - 4.0);
                text.draw(
                    p,
                    &label,
                    cell.center().x - text.width(&label, 12.5) / 2.0,
                    cell.y() + 63.0,
                    12.5,
                    pal.text,
                );
                let cat = text.fit(&app.category_label, 11.0, cell.width() - 8.0);
                text.draw(
                    p,
                    &cat,
                    cell.center().x - text.width(&cat, 11.0) / 2.0,
                    cell.y() + 77.0,
                    11.0,
                    pal.faint,
                );
            }
            if apps.is_empty() {
                let msg = if !shell.query.is_empty() {
                    "No apps match your search. Try a name or keyword like zip, email or systemd."
                } else if shell.filter == LauncherFilter::Installed {
                    "No third-party apps found in the usual .desktop locations."
                } else {
                    "No apps in this category yet."
                };
                text.draw(
                    p,
                    &text.fit(msg, 15.0, body.width()),
                    body.x(),
                    launcher_grid_top(body) + 40.0,
                    15.0,
                    pal.muted,
                );
            }
            // Recommended: real recently-launched apps.
            if recommended {
                let top = recommended_top(body, recommended);
                text.draw(p, "Recommended", body.x() + 2.0, top + 15.0, 15.0, pal.text);
                text.draw(
                    p,
                    "Recently launched",
                    body.right() - text.width("Recently launched", 12.5) - 2.0,
                    top + 15.0,
                    12.5,
                    pal.faint,
                );
                for (i, app) in recommended_apps(shell).iter().enumerate() {
                    let card = recommended_card_rect(body, recommended, i);
                    p.rounded_rect(
                        card,
                        12.0,
                        if card.contains(shell.hover) {
                            pal.card_hover
                        } else {
                            pal.card
                        },
                    );
                    p.border(card, 12.0, 1.0, pal.border);
                    draw_app_tile(
                        p,
                        text,
                        app.icon,
                        app.tile_rgb,
                        &app.name,
                        Point::new(card.x() + 28.0, card.center().y),
                        36.0,
                    );
                    let name = text.fit(&app.name, 13.5, card.width() - 62.0);
                    text.draw(p, &name, card.x() + 54.0, card.y() + 24.0, 13.5, pal.text);
                    let sub = text.fit(&app.category_label, 11.5, card.width() - 62.0);
                    text.draw(p, &sub, card.x() + 54.0, card.y() + 42.0, 11.5, pal.faint);
                }
            }
            // Pager / hint row above the footer.
            let hint = if !shell.query.is_empty() {
                "Enter launches the highlighted app · Esc closes".to_string()
            } else {
                "Type to search · Tab switches category · Esc closes".to_string()
            };
            text.draw(
                p,
                &text.fit(&hint, 12.0, body.width() - 300.0),
                body.x() + 2.0,
                body.bottom() - 8.0,
                12.0,
                pal.faint,
            );
            if pages > 1 {
                let (prev, next) = page_btn_rects(body);
                for (btn, label, enabled) in [
                    (prev, "Previous", page > 0),
                    (next, "Next", page + 1 < pages),
                ] {
                    p.rounded_rect(
                        btn,
                        9.0,
                        if enabled && btn.contains(shell.hover) {
                            pal.card_hover
                        } else {
                            pal.card
                        },
                    );
                    p.border(btn, 9.0, 1.0, pal.border);
                    text.draw(
                        p,
                        label,
                        btn.center().x - text.width(label, 13.0) / 2.0,
                        btn.center().y + 4.5,
                        13.0,
                        if enabled { pal.text } else { pal.faint },
                    );
                }
                let ind = format!("Page {} of {}", page + 1, pages);
                text.draw(
                    p,
                    &ind,
                    prev.x() - text.width(&ind, 12.0) - 14.0,
                    body.bottom() - 8.0,
                    12.0,
                    pal.faint,
                );
            }
            draw_start_footer(shell, text, p, r, &pal);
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
                pal.muted,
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
                pal.card_hover,
            );
            p.rounded_rect(
                Rect::new(body.x(), body.y() + 28.0, body.width() * frac, 8.0),
                4.0,
                accent(shell),
            );
            text.draw(
                p,
                "Process",
                body.x() + 8.0,
                body.y() + 62.0,
                13.0,
                pal.faint,
            );
            text.draw(
                p,
                "PID",
                body.right() - 300.0,
                body.y() + 62.0,
                13.0,
                pal.faint,
            );
            text.draw(
                p,
                "CPU %",
                body.right() - 220.0,
                body.y() + 62.0,
                13.0,
                pal.faint,
            );
            text.draw(
                p,
                "Memory",
                body.right() - 120.0,
                body.y() + 62.0,
                13.0,
                pal.faint,
            );
            for (i, pr) in shell.procs.iter().take(14).enumerate() {
                let row = Rect::new(
                    body.x(),
                    body.y() + 72.0 + i as f32 * 30.0,
                    body.width(),
                    28.0,
                );
                if shell.proc_selected == Some(pr.pid) {
                    p.rounded_rect(row, 7.0, pal.selected);
                } else if row.contains(shell.hover) {
                    p.rounded_rect(row, 7.0, pal.card_hover);
                }
                text.draw(
                    p,
                    &text.fit(&pr.name, 14.0, 320.0),
                    row.x() + 8.0,
                    row.center().y + 5.0,
                    14.0,
                    pal.text,
                );
                text.draw(
                    p,
                    &pr.pid.to_string(),
                    body.right() - 300.0,
                    row.center().y + 5.0,
                    14.0,
                    pal.muted,
                );
                text.draw(
                    p,
                    &format!("{:.1}", shell.cpu_pct.get(&pr.pid).copied().unwrap_or(0.0)),
                    body.right() - 220.0,
                    row.center().y + 5.0,
                    14.0,
                    pal.muted,
                );
                text.draw(
                    p,
                    &human_kb(pr.rss_kb),
                    body.right() - 120.0,
                    row.center().y + 5.0,
                    14.0,
                    pal.muted,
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
                fg,
            );
            text.draw(
                p,
                "Select a process, then End task (SIGTERM). Refreshes every 2s.",
                body.x(),
                r.bottom() - 28.0,
                12.0,
                pal.faint,
            );
        }
        View::Control => draw_settings(shell, text, p, body, r),
        View::Utilities => {
            // Suite overview: one card per registry category with
            // its apps; clicking a card opens the launcher filtered
            // to that category. Built-in shell tools sit below.
            for (i, cat) in SuiteCategory::ALL.iter().enumerate() {
                let card = suite_card_rect(body, i);
                let apps: Vec<&SuiteApp> =
                    SUITE_APPS.iter().filter(|a| a.category == *cat).collect();
                p.rounded_rect(
                    card,
                    14.0,
                    if card.contains(shell.hover) {
                        pal.card_hover
                    } else {
                        pal.card
                    },
                );
                p.border(card, 14.0, 1.0, pal.border);
                text.draw(
                    p,
                    cat.label(),
                    card.x() + 16.0,
                    card.y() + 28.0,
                    17.0,
                    pal.text,
                );
                let count = format!("{} apps", apps.len());
                text.draw(
                    p,
                    &count,
                    card.right() - 16.0 - text.width(&count, 12.0),
                    card.y() + 27.0,
                    12.0,
                    pal.faint,
                );
                // Two-column app list with mini icon tiles.
                let col_w = (card.width() - 20.0) / 2.0;
                for (j, app) in apps.iter().enumerate() {
                    let x = card.x() + 10.0 + (j % 2) as f32 * col_w;
                    let y = card.y() + 58.0 + (j / 2) as f32 * 30.0;
                    if y + 10.0 > card.bottom() - 4.0 {
                        break;
                    }
                    draw_app_tile(
                        p,
                        text,
                        app.icon,
                        app.tile_rgb,
                        app.name,
                        Point::new(x + 11.0, y),
                        22.0,
                    );
                    // Long names fall back to the short label
                    // rather than truncating mid-word.
                    let shown = if text.width(app.name, 11.5) > col_w - 30.0 {
                        app.short_name
                    } else {
                        app.name
                    };
                    let label = text.fit(shown, 11.5, col_w - 30.0);
                    text.draw(p, &label, x + 27.0, y + 4.0, 11.5, pal.muted);
                }
            }
            for (i, (name, _)) in SHELL_TOOLS.iter().enumerate() {
                let tr = shell_tool_rect(body, i);
                p.rounded_rect(
                    tr,
                    10.0,
                    if tr.contains(shell.hover) {
                        pal.card_hover
                    } else {
                        pal.card
                    },
                );
                p.border(tr, 10.0, 1.0, pal.border);
                let label = text.fit(name, 13.0, tr.width() - 12.0);
                text.draw(
                    p,
                    &label,
                    tr.center().x - text.width(&label, 13.0) / 2.0,
                    tr.center().y + 4.5,
                    13.0,
                    pal.text,
                );
            }
            let hint = "Click a category to browse its apps in the launcher";
            text.draw(p, hint, body.x(), r.bottom() - 14.0, 12.0, pal.faint);
        }
        View::Notifications => {
            let cb = clear_btn_rect(body);
            p.rounded_rect(cb, 9.0, pal.card);
            text.draw(
                p,
                "Clear all",
                cb.center().x - text.width("Clear all", 14.0) / 2.0,
                cb.center().y + 5.0,
                14.0,
                pal.text,
            );
            text.draw(
                p,
                &format!(
                    "{} notifications · {} unread",
                    shell.notifications.items().len(),
                    shell.notifications.unread()
                ),
                body.x(),
                body.y() + 24.0,
                15.0,
                pal.muted,
            );
            if shell.notifications.items().is_empty() {
                text.draw(
                    p,
                    "No notifications. Launches and screenshots will appear here.",
                    body.x(),
                    body.y() + 80.0,
                    15.0,
                    pal.faint,
                );
            }
            for (i, n) in shell.notifications.items().iter().take(6).enumerate() {
                let row = Rect::new(
                    body.x(),
                    body.y() + 48.0 + i as f32 * 74.0,
                    body.width(),
                    66.0,
                );
                p.rounded_rect(row, 12.0, if n.read { pal.card } else { pal.card_hover });
                if !n.read {
                    p.circle(
                        Point::new(row.x() + 18.0, row.y() + 20.0),
                        5.0,
                        accent(shell),
                    );
                }
                text.draw(
                    p,
                    &text.fit(&n.title, 16.0, row.width() - 60.0),
                    row.x() + 34.0,
                    row.y() + 26.0,
                    16.0,
                    pal.text,
                );
                if let Some(action) = n
                    .actions
                    .iter()
                    .find(|a| a.id != "default")
                    .or_else(|| n.actions.first())
                {
                    let br = notif_action_rect(row);
                    p.rounded_rect(br, 8.0, accent(shell));
                    let label = text.fit(&action.label, 13.0, br.width() - 12.0);
                    text.draw(
                        p,
                        &label,
                        br.center().x - text.width(&label, 13.0) / 2.0,
                        br.center().y + 5.0,
                        13.0,
                        Color::WHITE,
                    );
                }
                let mut sub = if n.body.is_empty() {
                    n.app.clone()
                } else {
                    format!("{} · {}", n.app, n.body)
                };
                if !n.actions.is_empty() {
                    let labels: Vec<&str> = n.actions.iter().map(|a| a.label.as_str()).collect();
                    sub = format!("{sub}  [{}]", labels.join("] ["));
                }
                text.draw(
                    p,
                    &text.fit(&sub, 13.0, row.width() - 60.0),
                    row.x() + 34.0,
                    row.y() + 50.0,
                    13.0,
                    pal.faint,
                );
            }
        }
        View::Clipboard => {
            let cb = clear_btn_rect(body);
            p.rounded_rect(cb, 9.0, pal.card);
            text.draw(
                p,
                "Clear",
                cb.center().x - text.width("Clear", 14.0) / 2.0,
                cb.center().y + 5.0,
                14.0,
                pal.text,
            );
            text.draw(
                p,
                "Click an entry to copy it back. Secrets are masked.",
                body.x(),
                body.y() + 24.0,
                15.0,
                pal.muted,
            );
            if shell.clipboard.entries().is_empty() {
                text.draw(
                    p,
                    "Nothing copied yet. Copy text in any app, then reopen Clipboard.",
                    body.x(),
                    body.y() + 80.0,
                    15.0,
                    pal.faint,
                );
            }
            for (i, e) in shell.clipboard.entries().iter().take(8).enumerate() {
                let row = Rect::new(
                    body.x(),
                    body.y() + 48.0 + i as f32 * 52.0,
                    body.width(),
                    44.0,
                );
                p.rounded_rect(
                    row,
                    10.0,
                    if row.contains(shell.hover) {
                        pal.card_hover
                    } else {
                        pal.card
                    },
                );
                // Sensitive entries are masked in the panel too:
                // a copied token must not sit readable on screen.
                // Clicking still copies the real entry back.
                let one_line = clipboard_preview(e);
                text.draw(
                    p,
                    &text.fit(&one_line, 14.0, row.width() - 32.0),
                    row.x() + 16.0,
                    row.center().y + 5.0,
                    14.0,
                    pal.text,
                );
            }
        }
        View::Calculator => {
            let gw = body.width().min(440.0);
            let disp = Rect::new(body.x(), body.y(), gw, 92.0);
            p.rounded_rect(disp, 14.0, pal.card);
            p.border(disp, 14.0, 1.0, pal.border);
            let shown = if shell.calc.display.is_empty() {
                "0"
            } else {
                &shell.calc.display
            };
            let fitted = text.fit(shown, 34.0, gw - 32.0);
            text.draw(
                p,
                &fitted,
                disp.right() - 16.0 - text.width(&fitted, 34.0),
                disp.y() + 46.0,
                34.0,
                pal.text,
            );
            if let Some(err) = &shell.calc.error {
                text.draw(
                    p,
                    err,
                    disp.x() + 16.0,
                    disp.y() + 76.0,
                    14.0,
                    shell.theme.danger,
                );
            }
            for (label, r) in calc_buttons(body) {
                let is_op = matches!(label, "C" | "Del" | "%" | "/" | "*" | "-" | "+" | "=");
                p.rounded_rect(
                    r,
                    12.0,
                    if label == "=" {
                        accent(shell)
                    } else if r.contains(shell.hover) {
                        pal.card_hover
                    } else {
                        if is_op {
                            pal.card_hover
                        } else {
                            pal.card
                        }
                    },
                );
                text.draw(
                    p,
                    label,
                    r.center().x - text.width(label, 18.0) / 2.0,
                    r.center().y + 6.0,
                    18.0,
                    if label == "=" { Color::WHITE } else { pal.text },
                );
            }
            text.draw(
                p,
                "Keyboard: digits, + - * / %, Enter = equals.",
                body.x() + gw + 28.0,
                body.y() + 40.0,
                14.0,
                fg_a(shell, 170),
            );
        }
        View::Quick => {
            let interfaces_up = shell
                .snapshot
                .interfaces
                .iter()
                .filter(|(_, st)| st == "up")
                .count();
            for (i, tile) in quick::tiles(&shell.settings, interfaces_up)
                .iter()
                .enumerate()
            {
                let cell = quick_tile_rect(body, i);
                p.rounded_rect(
                    cell,
                    14.0,
                    if tile.on {
                        accent(shell)
                    } else if cell.contains(shell.hover) {
                        fg_a(shell, 44)
                    } else {
                        fg_a(shell, 20)
                    },
                );
                let fg_tile = if tile.on { Color::WHITE } else { fg };
                text.draw(
                    p,
                    tile.label,
                    cell.x() + 16.0,
                    cell.y() + 34.0,
                    16.0,
                    fg_tile,
                );
                text.draw(
                    p,
                    &text.fit(&tile.detail, 13.0, cell.width() - 32.0),
                    cell.x() + 16.0,
                    cell.y() + 58.0,
                    13.0,
                    if tile.on {
                        Color::WHITE.with_alpha(215)
                    } else {
                        fg_a(shell, 175)
                    },
                );
                text.draw(
                    p,
                    if tile.on { "On" } else { "Off" },
                    cell.x() + 16.0,
                    cell.y() + 80.0,
                    12.0,
                    if tile.on {
                        Color::WHITE.with_alpha(215)
                    } else {
                        fg_a(shell, 150)
                    },
                );
            }
            // Volume + brightness steppers.
            for (row_i, (label, pct)) in [
                ("Volume", shell.settings.volume_pct),
                ("Brightness", shell.settings.brightness_pct),
            ]
            .iter()
            .enumerate()
            {
                let y = body.y() + 232.0 + row_i as f32 * 64.0;
                text.draw(p, label, body.x() + 4.0, y + 24.0, 15.0, fg);
                let minus = Rect::new(body.x() + 150.0, y, 44.0, 40.0);
                let plus = Rect::new(body.right() - 48.0, y, 44.0, 40.0);
                for (btn, glyph) in [(minus, "-"), (plus, "+")] {
                    p.rounded_rect(btn, 9.0, fg_a(shell, 34));
                    text.draw(
                        p,
                        glyph,
                        btn.center().x - text.width(glyph, 18.0) / 2.0,
                        btn.center().y + 6.0,
                        18.0,
                        fg,
                    );
                }
                let bar = Rect::new(
                    minus.right() + 16.0,
                    y + 16.0,
                    plus.x() - minus.right() - 32.0,
                    8.0,
                );
                p.rounded_rect(bar, 4.0, fg_a(shell, 36));
                p.rounded_rect(
                    Rect::new(bar.x(), bar.y(), bar.width() * (*pct as f32 / 100.0), 8.0),
                    4.0,
                    accent(shell),
                );
                let pct_label = format!("{pct}%");
                text.draw(
                    p,
                    &pct_label,
                    bar.center().x - text.width(&pct_label, 13.0) / 2.0,
                    y + 12.0,
                    13.0,
                    fg_a(shell, 200),
                );
            }
            text.draw(
                p,
                "Tiles apply via nmcli/rfkill/wpctl/backlight when available; otherwise the preference is stored and labelled.",
                body.x() + 4.0,
                body.y() + 384.0,
                12.5,
                fg_a(shell, 165),
            );
        }
        View::Desktop => {}
    }
}

// ---------- Settings / Control Center ----------
/// Rows shown in the panel: core category rows plus the registered
/// extension-module pages for that category, or ranked search hits
/// across every category when a query is present.
fn settings_rows(shell: &Shell) -> Vec<settings::Row> {
    if shell.settings_query.trim().is_empty() {
        let mut rows = settings::rows(shell.category, &shell.settings, &shell.snapshot);
        rows.extend(settings_registry::category_rows(shell.category));
        rows
    } else {
        settings_search_hits(shell)
            .into_iter()
            .map(|hit| {
                let mut row = hit.row;
                row.desc = format!("{} - {}", hit.category.label(), row.desc);
                row
            })
            .collect()
    }
}

fn settings_search_hits(shell: &Shell) -> Vec<settings_registry::SearchHit> {
    let mut all: Vec<(Category, settings::Row)> = Vec::new();
    for cat in Category::ALL {
        for row in settings::rows(cat, &shell.settings, &shell.snapshot) {
            all.push((cat, row));
        }
        for row in settings_registry::category_rows(cat) {
            all.push((cat, row));
        }
    }
    settings_registry::search(&shell.settings_query, &all)
}

struct SettingsLayout {
    sidebar: Vec<Rect>,
    /// Rects for the visible window of rows only.
    rows: Vec<Rect>,
    detail_x: f32,
    search: Rect,
    /// Index of the first visible row (clamped scroll offset).
    first: usize,
    visible: usize,
    total: usize,
}
impl SettingsLayout {
    const ROW_H: f32 = 56.0;
    const GAP: f32 = 8.0;
    fn new(body: Rect, row_count: usize, scroll: usize) -> Self {
        // Sixteen categories share the body height.
        let side_h = (body.height() / Category::ALL.len() as f32 - 4.0).clamp(24.0, 46.0);
        let sidebar = (0..Category::ALL.len())
            .map(|i| {
                Rect::new(
                    body.x(),
                    body.y() + i as f32 * (side_h + 4.0),
                    196.0,
                    side_h,
                )
            })
            .collect();
        let detail_x = body.x() + 214.0;
        // Reserve 14px on the right for the scrollbar.
        let detail_w = body.right() - detail_x - 14.0;
        let search = Rect::new(detail_x, body.y(), detail_w, 40.0);
        let rows_y = body.y() + 52.0;
        // Footer hint line keeps the bottom 26px.
        let area_h = (body.bottom() - 26.0 - rows_y).max(Self::ROW_H);
        let visible = (((area_h + Self::GAP) / (Self::ROW_H + Self::GAP)).floor() as usize).max(1);
        let first = scroll.min(row_count.saturating_sub(visible));
        let shown = visible.min(row_count.saturating_sub(first));
        let rows = (0..shown)
            .map(|i| {
                Rect::new(
                    detail_x,
                    rows_y + i as f32 * (Self::ROW_H + Self::GAP),
                    detail_w,
                    Self::ROW_H,
                )
            })
            .collect();
        Self {
            sidebar,
            rows,
            detail_x,
            search,
            first,
            visible,
            total: row_count,
        }
    }
    fn toggle_rect(&self, row: Rect) -> Rect {
        Rect::new(row.right() - 68.0, row.center().y - 14.0, 52.0, 28.0)
    }
    fn choice_total(row: Rect, n: usize) -> f32 {
        match n {
            0 | 1 => 180.0,
            2 => 260.0,
            3 => (row.width() * 0.52).clamp(240.0, 320.0),
            4 => (row.width() * 0.58).clamp(280.0, 360.0),
            _ => (row.width() * 0.68).clamp(360.0, 440.0),
        }
    }
    fn choice_segments(&self, row: Rect, n: usize) -> Vec<Rect> {
        let total = Self::choice_total(row, n);
        let w = total / n.max(1) as f32;
        (0..n)
            .map(|i| {
                Rect::new(
                    row.right() - 16.0 - total + i as f32 * w,
                    row.center().y - 16.0,
                    w - 4.0,
                    32.0,
                )
            })
            .collect()
    }
    fn button_rect(&self, row: Rect) -> Rect {
        Rect::new(row.right() - 166.0, row.center().y - 17.0, 150.0, 34.0)
    }
    fn stepper_buttons(&self, row: Rect) -> (Rect, Rect) {
        (
            Rect::new(row.right() - 252.0, row.center().y - 16.0, 36.0, 32.0),
            Rect::new(row.right() - 52.0, row.center().y - 16.0, 36.0, 32.0),
        )
    }
}

fn draw_settings(shell: &Shell, text: &Text, p: &mut Painter, body: Rect, panel: Rect) {
    let pal = palette(&shell.theme);
    let s = &shell.settings;
    let fg = shell.theme.text;
    let accent = accent_color(s);
    let ts = (s.text_scale_pct as f32 / 100.0).clamp(1.0, 1.3);
    let rows = settings_rows(shell);
    let lay = SettingsLayout::new(body, rows.len(), shell.settings_scroll);
    // Search box (theme-aware card; typing filters every category).
    p.rounded_rect(lay.search, 10.0, pal.card);
    p.border(lay.search, 10.0, 1.0, pal.border);
    let searching = !shell.settings_query.trim().is_empty();
    let q = if searching {
        shell.settings_query.as_str()
    } else {
        "Search settings..."
    };
    text.draw(
        p,
        &text.fit(q, 15.0, lay.search.width() - 150.0),
        lay.search.x() + 16.0,
        lay.search.center().y + 5.0,
        15.0,
        if searching { pal.text } else { pal.faint },
    );
    let count = if searching {
        format!(
            "{} result{}",
            rows.len(),
            if rows.len() == 1 { "" } else { "s" }
        )
    } else {
        format!("{} settings", rows.len())
    };
    text.draw(
        p,
        &count,
        lay.search.right() - 16.0 - text.width(&count, 12.5),
        lay.search.center().y + 4.5,
        12.5,
        pal.muted,
    );
    if rows.is_empty() {
        text.draw(
            p,
            "No settings match your search.",
            lay.detail_x + 16.0,
            lay.search.bottom() + 44.0,
            15.0,
            pal.muted,
        );
    }
    // Sidebar.
    for (i, cat) in Category::ALL.iter().enumerate() {
        let r = lay.sidebar[i];
        let on = *cat == shell.category;
        p.rounded_rect(
            r,
            11.0,
            if on {
                accent
            } else if r.contains(shell.hover) {
                pal.card_hover
            } else {
                pal.card
            },
        );
        let compact = r.height() < 38.0;
        p.circle(
            Point::new(r.x() + 22.0, r.center().y),
            if compact { 10.0 } else { 13.0 },
            if on {
                fg_a(shell, 60)
            } else {
                accent.with_alpha(200)
            },
        );
        let initial = &cat.label()[..1];
        let initial_size = if compact { 11.0 } else { 14.0 };
        text.draw(
            p,
            initial,
            r.x() + 22.0 - text.width(initial, initial_size) / 2.0,
            r.center().y + initial_size * 0.36,
            initial_size,
            Color::WHITE,
        );
        let label_size = if compact { 13.0 } else { 14.5 };
        text.draw(
            p,
            cat.label(),
            r.x() + 42.0,
            r.center().y + label_size * 0.36,
            label_size,
            if on { Color::WHITE } else { pal.text },
        );
    }
    // Detail rows (visible window; scroll for the rest).
    for (i, row) in rows.iter().skip(lay.first).take(lay.visible).enumerate() {
        let r = lay.rows[i];
        if row.id.ends_with(".__header") {
            text.draw(
                p,
                &text.fit(&row.label, 17.0, r.width() - 32.0),
                r.x() + 4.0,
                r.y() + 30.0,
                17.0,
                accent,
            );
            text.draw(
                p,
                &text.fit(&row.desc, 12.0, r.width() - 32.0),
                r.x() + 4.0,
                r.y() + 50.0,
                12.0,
                pal.muted,
            );
            continue;
        }
        p.rounded_rect(r, 12.0, pal.card);
        p.border(
            r,
            12.0,
            1.0,
            if s.high_contrast {
                pal.muted
            } else {
                pal.border
            },
        );
        let control_w = match &row.kind {
            RowKind::Toggle { .. } => 84.0,
            RowKind::Choice { options, .. } => {
                SettingsLayout::choice_total(r, options.len()) + 24.0
            }
            RowKind::Stepper { .. } => 268.0,
            RowKind::Button { .. } => 182.0,
            RowKind::Info(_) => r.width() * 0.46,
        };
        let label_size = (15.0 * ts).min(r.height() * 0.36);
        let desc_size = (12.0 * ts).min(r.height() * 0.30);
        let label = text.fit(&row.label, label_size, r.width() - control_w - 28.0);
        text.draw(
            p,
            &label,
            r.x() + 16.0,
            r.y() + r.height() * 0.44,
            label_size,
            pal.text,
        );
        let desc = text.fit(&row.desc, desc_size, r.width() - control_w - 28.0);
        text.draw(
            p,
            &desc,
            r.x() + 16.0,
            r.y() + r.height() * 0.80,
            desc_size,
            if s.high_contrast { pal.text } else { pal.muted },
        );
        match &row.kind {
            RowKind::Info(value) => {
                let v = text.fit(value, 14.0 * ts, control_w - 16.0);
                text.draw(
                    p,
                    &v,
                    r.right() - 16.0 - text.width(&v, 14.0 * ts),
                    r.center().y + 5.0,
                    14.0 * ts,
                    pal.muted,
                );
            }
            RowKind::Toggle { on, locked } => {
                let tr = lay.toggle_rect(r);
                p.rounded_rect(
                    tr,
                    14.0,
                    if *on {
                        accent
                    } else {
                        if *locked {
                            pal.card
                        } else {
                            pal.card_hover
                        }
                    },
                );
                let kx = if *on {
                    tr.right() - 15.0
                } else {
                    tr.x() + 15.0
                };
                p.circle(Point::new(kx, tr.center().y), 11.5, fg.with_alpha(90));
                p.circle(Point::new(kx, tr.center().y), 11.0, Color::WHITE);
                if *locked {
                    text.draw(
                        p,
                        "Off",
                        tr.x() - 34.0,
                        tr.center().y + 5.0,
                        13.0,
                        pal.muted,
                    );
                }
            }
            RowKind::Choice { options, selected } => {
                for (j, seg) in lay.choice_segments(r, options.len()).iter().enumerate() {
                    p.rounded_rect(
                        *seg,
                        9.0,
                        if j == *selected {
                            accent
                        } else {
                            pal.card_hover
                        },
                    );
                    let display = options[j]
                        .rsplit('/')
                        .next()
                        .unwrap_or(&options[j])
                        .replace('_', " ");
                    // Shrink long choice labels before truncating.
                    let mut font = if options.len() >= 5 { 11.5 } else { 12.5 };
                    while font > 10.0 && text.width(&display, font) > seg.width() - 8.0 {
                        font -= 0.5;
                    }
                    let label = text.fit(&display, font, seg.width() - 8.0);
                    text.draw(
                        p,
                        &label,
                        seg.center().x - text.width(&label, font) / 2.0,
                        seg.center().y + font * 0.36,
                        font,
                        if j == *selected {
                            Color::WHITE
                        } else {
                            pal.text
                        },
                    );
                }
            }
            RowKind::Stepper { label, frac } => {
                let (minus, plus) = lay.stepper_buttons(r);
                for (btn, glyph) in [(minus, "-"), (plus, "+")] {
                    p.rounded_rect(btn, 9.0, pal.card_hover);
                    text.draw(
                        p,
                        glyph,
                        btn.center().x - text.width(glyph, 16.0) / 2.0,
                        btn.center().y + 6.0,
                        16.0,
                        pal.text,
                    );
                }
                let bar = Rect::new(
                    minus.right() + 12.0,
                    r.center().y - 4.0,
                    plus.x() - minus.right() - 24.0,
                    8.0,
                );
                p.rounded_rect(bar, 4.0, pal.card_hover);
                p.rounded_rect(
                    Rect::new(bar.x(), bar.y(), bar.width() * frac.clamp(0.0, 1.0), 8.0),
                    4.0,
                    accent,
                );
                text.draw(
                    p,
                    label,
                    bar.center().x - text.width(label, 13.0) / 2.0,
                    bar.y() - 8.0,
                    13.0,
                    fg,
                );
            }
            RowKind::Button { label, danger } => {
                let br = lay.button_rect(r);
                let (fill, text_color) = if *danger {
                    (shell.theme.danger.with_alpha(255), shell.theme.danger_text)
                } else {
                    (accent, Color::WHITE)
                };
                p.rounded_rect(br, 9.0, fill);
                let label = text.fit(label, 13.0, br.width() - 16.0);
                text.draw(
                    p,
                    &label,
                    br.center().x - text.width(&label, 13.0) / 2.0,
                    br.center().y + 4.5,
                    13.0,
                    text_color,
                );
            }
        }
    }
    // Scrollbar when rows overflow the visible window.
    if lay.total > lay.visible {
        let track = Rect::new(
            body.right() - 8.0,
            lay.search.bottom() + 12.0,
            5.0,
            (body.bottom() - 26.0) - (lay.search.bottom() + 12.0),
        );
        p.rounded_rect(track, 2.5, pal.card_hover);
        let thumb_h = (track.height() * lay.visible as f32 / lay.total as f32).max(28.0);
        let max_first = lay.total - lay.visible;
        let thumb_y =
            track.y() + (track.height() - thumb_h) * (lay.first as f32 / max_first.max(1) as f32);
        p.rounded_rect(Rect::new(track.x(), thumb_y, 5.0, thumb_h), 2.5, accent);
    }
    // Device summary fills the panel when every row fits.
    if lay.total <= lay.visible {
        if let Some(last) = lay.rows.last() {
            let card = Rect::new(
                lay.detail_x,
                last.bottom() + 14.0,
                body.right() - lay.detail_x,
                (panel.bottom() - 36.0 - (last.bottom() + 14.0)).clamp(0.0, 118.0),
            );
            if card.height() >= 64.0 {
                p.rounded_rect(card, 12.0, pal.card);
                p.circle(
                    Point::new(card.x() + 36.0, card.y() + 36.0),
                    20.0,
                    accent.with_alpha(215),
                );
                let initial = shell
                    .snapshot
                    .hostname
                    .chars()
                    .next()
                    .unwrap_or('C')
                    .to_uppercase()
                    .to_string();
                text.draw(
                    p,
                    &initial,
                    card.x() + 36.0 - text.width(&initial, 18.0) / 2.0,
                    card.y() + 42.0,
                    18.0,
                    Color::WHITE,
                );
                text.draw(
                    p,
                    &shell.snapshot.hostname,
                    card.x() + 68.0,
                    card.y() + 32.0,
                    17.0,
                    pal.text,
                );
                let summary = format!(
                    "Crabby Shell · {} processors · {} memory available of {}",
                    shell.snapshot.cpu_count,
                    human_kb(shell.snapshot.mem_avail_kb),
                    human_kb(shell.snapshot.mem_total_kb)
                );
                text.draw(
                    p,
                    &text.fit(&summary, 13.0, card.width() - 84.0),
                    card.x() + 68.0,
                    card.y() + 54.0,
                    13.0,
                    pal.muted,
                );
                if card.height() >= 100.0 {
                    text.draw(
                        p,
                        "Preferences: ~/.config/crabby/settings.toml (local only)",
                        card.x() + 68.0,
                        card.y() + 80.0,
                        12.5,
                        pal.faint,
                    );
                }
            }
        }
    }
    let hint = if shell.status.is_empty() {
        "Type to search - scroll or PgUp/PgDn - Up/Down category - R resets - saved locally"
            .to_string()
    } else {
        shell.status.clone()
    };
    text.draw(
        p,
        &text.fit(&hint, 12.5, panel.width() - 48.0),
        lay.detail_x,
        panel.bottom() - 14.0,
        12.5,
        pal.muted,
    );
}

// ---------- confirmation dialog (opaque in every theme) ----------
fn confirm_rect(w: f32, h: f32) -> Rect {
    let dw = (w * 0.44).clamp(380.0, 520.0);
    let dh = 248.0;
    Rect::new((w - dw) / 2.0, (h - dh) / 2.0 - 20.0, dw, dh)
}
fn confirm_buttons(w: f32, h: f32) -> (Rect, Rect) {
    let r = confirm_rect(w, h);
    (
        Rect::new(r.right() - 268.0, r.bottom() - 64.0, 120.0, 42.0),
        Rect::new(r.right() - 136.0, r.bottom() - 64.0, 120.0, 42.0),
    )
}
fn wrap_text(text: &Text, s: &str, size: f32, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if text.width(&candidate, size) > max_w && !line.is_empty() {
            lines.push(line);
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
fn draw_confirm(shell: &Shell, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let Some(pending) = &shell.pending_confirm else {
        return;
    };
    let t = &shell.theme;
    // Dim backdrop, then a fully opaque dialog surface.
    p.rounded_rect(Rect::new(0.0, 0.0, w, h), 0.0, Color::BLACK.with_alpha(120));
    let r = confirm_rect(w, h);
    p.shadow(
        r,
        16.0,
        Point::new(0.0, 12.0),
        28.0,
        Color::BLACK.with_alpha(140),
    );
    p.rounded_rect(r, 16.0, t.content.with_alpha(255));
    p.border(r, 16.0, 1.0, t.border.with_alpha(255));
    text.draw(
        p,
        &pending.confirmation.title,
        r.x() + 28.0,
        r.y() + 46.0,
        20.0,
        t.text,
    );
    for (i, line) in wrap_text(text, &pending.confirmation.body, 14.5, r.width() - 56.0)
        .iter()
        .take(5)
        .enumerate()
    {
        text.draw(
            p,
            line,
            r.x() + 28.0,
            r.y() + 82.0 + i as f32 * 22.0,
            14.5,
            t.text_muted,
        );
    }
    let (cancel, confirm) = confirm_buttons(w, h);
    let cancel_fill = palette(t).card.with_alpha(255);
    p.rounded_rect(cancel, 10.0, cancel_fill);
    p.border(cancel, 10.0, 1.0, t.border.with_alpha(255));
    text.draw(
        p,
        "Cancel",
        cancel.center().x - text.width("Cancel", 14.5) / 2.0,
        cancel.center().y + 5.0,
        14.5,
        t.text,
    );
    let (fill, text_color) = if pending.confirmation.danger {
        (t.danger.with_alpha(255), t.danger_text)
    } else {
        (accent_color(&shell.settings), Color::WHITE)
    };
    p.rounded_rect(confirm, 10.0, fill);
    let label = text.fit(
        &pending.confirmation.confirm_label,
        14.5,
        confirm.width() - 16.0,
    );
    text.draw(
        p,
        &label,
        confirm.center().x - text.width(&label, 14.5) / 2.0,
        confirm.center().y + 5.0,
        14.5,
        text_color,
    );
}

fn click(shell: &mut Shell, x: f32, y: f32, w: f32, h: f32) {
    let pt = Point::new(x, y);
    if let Some(action) = shell.power_confirm {
        let (cancel, confirm) = power_confirm_rects(power_confirm_dialog_rect(w, h));
        if confirm.contains(pt) {
            shell.power_confirm = None;
            shell.power_menu = false;
            let argv = action.argv();
            shell.status = match Command::new(&argv[0]).args(&argv[1..]).spawn() {
                Ok(_) => format!("{} requested", action.label()),
                Err(e) => format!("{} failed: {e}", action.label()),
            };
            shell.view = View::Desktop;
        } else if cancel.contains(pt) {
            shell.power_confirm = None;
            shell.status = "Cancelled".into();
        }
        return;
    }
    if shell.pending_confirm.is_some() {
        let (cancel, confirm) = confirm_buttons(w, h);
        if confirm.contains(pt) {
            shell.confirm_pending();
        } else if cancel.contains(pt) {
            shell.pending_confirm = None;
            shell.status = "Cancelled".into();
        }
        return;
    }
    let bh = bar_h(shell);
    // Toast: action buttons invoke, body click = default action
    // (or dismiss when the sender offered none).
    if let Some((id, since)) = shell.toast {
        if since.elapsed() <= Duration::from_secs(8) && toast_rect(w).contains(pt) {
            let actions = shell
                .notifications
                .get(id)
                .map(|n| n.actions.clone())
                .unwrap_or_default();
            let mut invoked = None;
            for (i, action) in actions.iter().take(3).enumerate() {
                if toast_action_rects(toast_rect(w), actions.len())[i].contains(pt) {
                    invoked = Some(action.id.clone());
                }
            }
            if invoked.is_none() {
                invoked = actions
                    .iter()
                    .find(|a| a.id == "default")
                    .map(|a| a.id.clone());
            }
            shell.toast = None;
            match invoked {
                Some(action) => {
                    shell.service_send(ServiceCommand::InvokeAction {
                        id: id as u32,
                        action,
                    });
                    // Local mirror: server Closed event also lands,
                    // but resident notifications stay.
                    if !shell.notifications.get(id).is_some_and(|n| n.resident) {
                        shell.notifications.dismiss(id);
                        shell.persist_notifications();
                    }
                    shell.status = "Notification action sent".into();
                }
                None => {
                    shell.service_send(ServiceCommand::Dismiss { id: id as u32 });
                    shell.notifications.dismiss(id);
                    shell.persist_notifications();
                }
            }
            return;
        }
    }
    // Alt-Tab overlay rows commit on click.
    if let Some(session) = shell.alt_tab.clone() {
        let r = alt_tab_rect(w, h, session.order.len());
        if r.contains(pt) {
            for (i, id) in session.order.iter().take(8).enumerate() {
                let row = Rect::new(
                    r.x() + 16.0,
                    r.y() + 52.0 + i as f32 * 52.0,
                    r.width() - 32.0,
                    44.0,
                );
                if row.contains(pt) {
                    shell.workspaces.focus(*id);
                    shell.alt_tab = None;
                    shell.status = format!(
                        "Workspace {} · {}",
                        shell.workspaces.current + 1,
                        shell
                            .workspaces
                            .get(*id)
                            .map(|win| win.title.clone())
                            .unwrap_or_default()
                    );
                    return;
                }
            }
            return;
        }
        shell.alt_tab = None;
        return;
    }
    for i in 0..shell.workspaces.count {
        if workspace_chip_rect(i, w, h, bh, shell.workspaces.count).contains(pt) {
            shell.workspaces.switch_workspace(i);
            shell.status = format!("Workspace {}", i + 1);
            return;
        }
    }
    if show_desktop_rect(w, h, bh).contains(pt) {
        shell.view = View::Desktop;
        shell.power_menu = false;
        return;
    }
    if start_rect(w, h, bh, shell.config.pinned.len()).contains(pt) {
        shell.view = if shell.view == View::Launcher {
            View::Desktop
        } else {
            View::Launcher
        };
        shell.power_menu = false;
        return;
    }
    if clock_rect(w, h, bh).contains(pt) && y >= h - bh {
        shell.view = if shell.view == View::Quick {
            View::Desktop
        } else {
            View::Quick
        };
        return;
    }
    for (i, exec) in ["@notifications", "@clipboard", "@calculator", "@screenshot"]
        .iter()
        .enumerate()
    {
        if tray_rect(i, w, h, bh).contains(pt) {
            if shell.view
                == [
                    View::Notifications,
                    View::Clipboard,
                    View::Calculator,
                    View::Desktop,
                ][i]
                && i < 3
            {
                shell.view = View::Desktop;
            } else {
                shell.launch("Tray", exec);
            }
            return;
        }
    }
    let pinned = shell.config.pinned.clone();
    for (i, (name, exec)) in pinned.iter().enumerate() {
        let r = pinned_rect(i, w, h, bh, pinned.len());
        if r.right() > tray_rect(0, w, h, bh).x() - 8.0 {
            break;
        }
        if r.contains(pt) {
            shell.launch(name, exec);
            return;
        }
    }
    if shell.view == View::Desktop {
        // Single click selects, double click launches.
        for (i, (name, exec)) in desktop_apps(shell).iter().enumerate() {
            if desktop_icon_rect(i, h, bh).contains(pt) {
                let now = Instant::now();
                let double = shell.desktop_last_click.is_some_and(|(j, t)| {
                    j == i && now.duration_since(t) < Duration::from_millis(450)
                });
                shell.desktop_selected = Some(i);
                shell.desktop_last_click = Some((i, now));
                if double {
                    let (name, exec) = (name.clone(), exec.clone());
                    shell.launch(&name, &exec);
                }
                return;
            }
        }
        shell.desktop_selected = None;
        return;
    }
    let r = panel_rect_for(shell.view, w, h, bh);
    if !r.contains(pt) {
        shell.view = View::Desktop;
        shell.power_menu = false;
        return;
    }
    for (i, view) in [View::Launcher, View::Tasks, View::Control, View::Utilities]
        .iter()
        .enumerate()
    {
        let tr = Rect::new(
            r.right() - 400.0 + i as f32 * 96.0,
            r.y() + 16.0,
            92.0,
            34.0,
        );
        if tr.contains(pt) {
            shell.view = *view;
            shell.power_menu = false;
            if *view == View::Tasks {
                shell.refresh_procs();
            }
            return;
        }
    }
    let body = panel_body(shell.view, r);
    match shell.view {
        View::Launcher => {
            // Power menu / footer first: they float above the grid.
            if shell.power_menu {
                let menu = power_menu_rect(r);
                for (i, action) in PowerAction::ALL.iter().enumerate() {
                    if power_menu_item_rect(menu, i).contains(pt) {
                        shell.power_confirm = Some(*action);
                        return;
                    }
                }
                if menu.contains(pt) {
                    return;
                }
                shell.power_menu = false;
                // fall through: the click still lands on the panel
            }
            if start_power_btn_rect(r).contains(pt) {
                shell.power_menu = !shell.power_menu;
                return;
            }
            if start_settings_btn_rect(r).contains(pt) || start_user_rect(r).contains(pt) {
                shell.view = View::Control;
                shell.power_menu = false;
                return;
            }
            if start_footer_rect(r).contains(pt) {
                return;
            }
            for (i, chip) in LauncherFilter::CHIPS.iter().enumerate() {
                if chip_rects(body)[i].contains(pt) {
                    shell.filter = *chip;
                    shell.query.clear();
                    shell.selected = 0;
                    shell.page = 0;
                    return;
                }
            }
            let apps: Vec<LauncherApp> = launcher_apps(&shell.apps, shell.filter, &shell.query)
                .into_iter()
                .cloned()
                .collect();
            let recommended = show_recommended(shell, body);
            let per_page = launcher_per_page(body, recommended);
            let pages = apps.len().div_ceil(per_page).max(1);
            let page = shell.page.min(pages - 1);
            if pages > 1 {
                let (prev, next) = page_btn_rects(body);
                if prev.contains(pt) && page > 0 {
                    shell.page = page - 1;
                    shell.selected = shell.page * per_page;
                    return;
                }
                if next.contains(pt) && page + 1 < pages {
                    shell.page = page + 1;
                    shell.selected = shell.page * per_page;
                    return;
                }
            }
            for (i, app) in apps.iter().skip(page * per_page).take(per_page).enumerate() {
                if launcher_cell(body, i).contains(pt) {
                    shell.selected = page * per_page + i;
                    let app = app.clone();
                    shell.launch_app(&app);
                    return;
                }
            }
            if recommended {
                for (i, app) in recommended_apps(shell).iter().enumerate() {
                    if recommended_card_rect(body, recommended, i).contains(pt) {
                        let app = app.clone();
                        shell.launch_app(&app);
                        return;
                    }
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
            let rows = settings_rows(shell);
            let lay = SettingsLayout::new(body, rows.len(), shell.settings_scroll);
            for (i, cat) in Category::ALL.iter().enumerate() {
                if lay.sidebar[i].contains(pt) {
                    shell.category = *cat;
                    shell.settings_query.clear();
                    shell.settings_scroll = 0;
                    shell.snapshot = settings::snapshot();
                    return;
                }
            }
            let searching = !shell.settings_query.trim().is_empty();
            for (i, row) in rows.iter().skip(lay.first).take(lay.visible).enumerate() {
                let rr = lay.rows[i];
                if !rr.contains(pt) || row.id.ends_with(".__header") {
                    continue;
                }
                // A search hit deep-links to its category and row.
                if searching {
                    if let Some(hit) = settings_search_hits(shell)
                        .iter()
                        .find(|h| h.row.id == row.id)
                    {
                        let link = settings_registry::deep_link(hit.category, &row.id);
                        shell.open_settings_link(&link);
                    }
                    return;
                }
                let ext = settings_registry::is_ext_id(&row.id);
                let act = |shell: &mut Shell, action: Action, value: Option<String>| {
                    if ext {
                        shell.ext_settings_action(row, action, value);
                    } else {
                        shell.settings_action(&row.id, action, value);
                    }
                };
                match &row.kind {
                    RowKind::Toggle { locked, .. } => {
                        if *locked {
                            shell.status = "This setting is locked".into();
                        } else {
                            act(shell, Action::Toggle, None);
                        }
                    }
                    RowKind::Choice { options, .. } => {
                        for (j, seg) in lay.choice_segments(rr, options.len()).iter().enumerate() {
                            if seg.contains(pt) {
                                let value = if ext || settings::is_dynamic_choice(&row.id) {
                                    Some(options[j].clone())
                                } else {
                                    None
                                };
                                act(shell, Action::Choice(j), value);
                                break;
                            }
                        }
                    }
                    RowKind::Stepper { .. } => {
                        let (minus, plus) = lay.stepper_buttons(rr);
                        if minus.contains(pt) {
                            act(shell, Action::Step(-1), None);
                        } else if plus.contains(pt) {
                            act(shell, Action::Step(1), None);
                        }
                    }
                    RowKind::Button { .. } => {
                        if lay.button_rect(rr).contains(pt) {
                            act(shell, Action::Press, None);
                        }
                    }
                    RowKind::Info(_) => {
                        if ext {
                            shell.status = settings_registry::deep_link(shell.category, &row.id);
                        }
                    }
                }
                return;
            }
        }
        View::Utilities => {
            for (i, cat) in SuiteCategory::ALL.iter().enumerate() {
                if suite_card_rect(body, i).contains(pt) {
                    shell.filter = LauncherFilter::Category(*cat);
                    shell.query.clear();
                    shell.selected = 0;
                    shell.page = 0;
                    shell.view = View::Launcher;
                    return;
                }
            }
            for (i, (name, exec)) in SHELL_TOOLS.iter().enumerate() {
                if shell_tool_rect(body, i).contains(pt) {
                    shell.launch(name, exec);
                    return;
                }
            }
        }
        View::Notifications => {
            if clear_btn_rect(body).contains(pt) {
                for n in shell.notifications.items() {
                    shell.service_send(ServiceCommand::Dismiss { id: n.id as u32 });
                }
                shell.notifications.clear();
                shell.toast = None;
                shell.persist_notifications();
                return;
            }
            let items: Vec<Notification> = shell
                .notifications
                .items()
                .iter()
                .take(6)
                .cloned()
                .collect();
            for (i, n) in items.iter().enumerate() {
                let row = Rect::new(
                    body.x(),
                    body.y() + 48.0 + i as f32 * 74.0,
                    body.width(),
                    66.0,
                );
                if row.contains(pt) {
                    // Action chip first, then default action, else dismiss.
                    let chip_action = n
                        .actions
                        .iter()
                        .find(|a| a.id != "default")
                        .or_else(|| n.actions.first());
                    if notif_action_rect(row).contains(pt) {
                        if let Some(action) = chip_action {
                            shell.service_send(ServiceCommand::InvokeAction {
                                id: n.id as u32,
                                action: action.id.clone(),
                            });
                            if !n.resident {
                                shell.notifications.dismiss(n.id);
                            }
                            shell.persist_notifications();
                            shell.status = "Notification action sent".into();
                            return;
                        }
                    }
                    if let Some(action) = n.actions.iter().find(|a| a.id == "default") {
                        shell.service_send(ServiceCommand::InvokeAction {
                            id: n.id as u32,
                            action: action.id.clone(),
                        });
                        if !n.resident {
                            shell.notifications.dismiss(n.id);
                        }
                        shell.status = "Notification opened".into();
                    } else {
                        shell.service_send(ServiceCommand::Dismiss { id: n.id as u32 });
                        shell.notifications.dismiss(n.id);
                        shell.status = "Notification dismissed".into();
                    }
                    shell.persist_notifications();
                    return;
                }
            }
        }
        View::Quick => {
            let interfaces_up = shell
                .snapshot
                .interfaces
                .iter()
                .filter(|(_, st)| st == "up")
                .count();
            for (i, tile) in quick::tiles(&shell.settings, interfaces_up)
                .iter()
                .enumerate()
            {
                if quick_tile_rect(body, i).contains(pt) {
                    shell.settings_action(tile.apply_id, Action::Toggle, None);
                    return;
                }
            }
            for (row_i, id) in ["sound.volume", "display.brightness"].iter().enumerate() {
                let y = body.y() + 232.0 + row_i as f32 * 64.0;
                let minus = Rect::new(body.x() + 150.0, y, 44.0, 40.0);
                let plus = Rect::new(body.right() - 48.0, y, 44.0, 40.0);
                if minus.contains(pt) {
                    shell.settings_action(id, Action::Step(-1), None);
                    return;
                }
                if plus.contains(pt) {
                    shell.settings_action(id, Action::Step(1), None);
                    return;
                }
            }
        }
        View::Clipboard => {
            if clear_btn_rect(body).contains(pt) {
                shell.clipboard.clear();
                shell.persist_clipboard();
                shell.status = "Clipboard history cleared".into();
                return;
            }
            let entries: Vec<String> = shell.clipboard.entries().iter().take(8).cloned().collect();
            for (i, e) in entries.iter().enumerate() {
                let row = Rect::new(
                    body.x(),
                    body.y() + 48.0 + i as f32 * 52.0,
                    body.width(),
                    44.0,
                );
                if row.contains(pt) {
                    shell.pending_clipboard_set = Some(e.clone());
                    shell.status = "Copied to clipboard".into();
                    shell.view = View::Desktop;
                    return;
                }
            }
        }
        View::Calculator => {
            for (label, r) in calc_buttons(body) {
                if r.contains(pt) {
                    shell.calc.press(label);
                    return;
                }
            }
        }
        View::Desktop => {}
    }
}

/// Semantic agent CLI: `crabby-shell settings list|get|set|reset|--json`.
/// Writes go through AgentApi, so Privacy > Agent access and
/// per-action confirmation apply exactly as for any other agent.
fn settings_cli(args: &[String]) -> i32 {
    let confirmed = args.iter().any(|a| a == "--confirm");
    let args: Vec<&str> = args
        .iter()
        .map(|a| a.as_str())
        .filter(|a| *a != "--confirm")
        .collect();
    let mut api = AgentApi::new(
        Settings::load(),
        settings::snapshot(),
        AgentPermissions {
            can_read: true,
            can_write: true,
            require_confirmation: true,
        },
    );
    let print_desc = |d: &settings::SettingDescriptor| {
        println!(
            "{}\t{}\t{}\t{}{}",
            d.id,
            d.kind,
            d.value,
            if d.writable { "" } else { "\t(read-only)" },
            if d.requires_confirmation {
                "\t(confirmation required)"
            } else {
                ""
            }
        );
    };
    match args.first().copied() {
        Some("--json") | Some("json") => {
            println!("{}", api.to_json());
            0
        }
        Some("list") => match api.list(args.get(1).copied()) {
            Ok(items) => {
                for d in &items {
                    print_desc(d);
                }
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        Some("get") => match args.get(1) {
            Some(id) => match api.get(id) {
                Ok(d) => {
                    print_desc(&d);
                    println!("{}\t{}", d.category, d.description);
                    if !d.options.is_empty() {
                        println!("options:\t{}", d.options.join(", "));
                    }
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            },
            None => {
                eprintln!("usage: crabby-shell settings get <id>");
                2
            }
        },
        Some("set") => match (args.get(1), args.get(2)) {
            (Some(id), Some(value)) => match api.set(id, value, confirmed) {
                Ok((_, status)) => match api.settings.save() {
                    Ok(()) => {
                        println!("{status}");
                        0
                    }
                    Err(e) => {
                        eprintln!("could not save settings: {e}");
                        1
                    }
                },
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            },
            _ => {
                eprintln!("usage: crabby-shell settings set <id> <value> [--confirm]");
                2
            }
        },
        Some("pages") => {
            for page in settings_registry::PAGES {
                println!(
                    "{}\t{}\t{}\t{} rows\tsettings://{}/ext.{}",
                    page.module,
                    page.title,
                    page.category.label(),
                    settings_registry::module_rows(page).len(),
                    page.category.label().to_ascii_lowercase().replace(' ', "-"),
                    page.module
                );
            }
            0
        }
        Some("search") => match args.get(1) {
            Some(query) => {
                let shell = Shell::new(View::Control);
                let mut shell = shell;
                shell.settings_query = query.to_string();
                for hit in settings_search_hits(&shell) {
                    println!(
                        "{}\t{}\t{}",
                        settings_registry::deep_link(hit.category, &hit.row.id),
                        hit.row.label,
                        hit.row.desc
                    );
                }
                0
            }
            None => {
                eprintln!("usage: crabby-shell settings search <query>");
                2
            }
        },
        Some("reset") => match api.reset(args.get(1).copied(), confirmed) {
            Ok(status) => match api.settings.save() {
                Ok(()) => {
                    println!("{status}");
                    0
                }
                Err(e) => {
                    eprintln!("could not save settings: {e}");
                    1
                }
            },
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        _ => {
            eprintln!(
                "usage: crabby-shell settings list [category] | get <id> | set <id> <value> [--confirm] | reset [id|category:Name] [--confirm] | pages | search <query> | --json"
            );
            2
        }
    }
}

#[cfg(unix)]
fn start_notification_server(shell: &mut Shell) {
    use crabby_shell::services::{spawn_notification_server, NotificationService};
    let (events_tx, events_rx) = std::sync::mpsc::channel();
    let (cmds_tx, cmds_rx) = std::sync::mpsc::channel();
    let mut service = NotificationService::new(shell.notifications.clone());
    service.do_not_disturb = shell.settings.do_not_disturb;
    let replace = std::env::var("CRABBY_NOTIFICATIONS_REPLACE").as_deref() == Ok("1");
    spawn_notification_server(service, events_tx, cmds_rx, replace);
    shell.service_events = Some(events_rx);
    shell.service_cmds = Some(cmds_tx);
}
#[cfg(not(unix))]
fn start_notification_server(_shell: &mut Shell) {}

/// Headless notification server: same D-Bus service, events
/// printed, history persisted. For distro sessions without the
/// shell window, and for integration tests.
fn serve_notifications_headless() {
    #[cfg(unix)]
    {
        use crabby_shell::services::{spawn_notification_server, NotificationService};
        let center = NotificationCenter::load_from(&notifications_path(), 50);
        let settings = Settings::load();
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        let (_cmds_tx, cmds_rx) = std::sync::mpsc::channel();
        let mut service = NotificationService::new(center.clone());
        service.do_not_disturb = settings.do_not_disturb;
        let replace = std::env::var("CRABBY_NOTIFICATIONS_REPLACE").as_deref() == Ok("1");
        spawn_notification_server(service, events_tx, cmds_rx, replace);
        let mut mirror = center;
        for event in events_rx {
            match event {
                ServiceEvent::Posted {
                    notification,
                    suppressed,
                } => {
                    println!(
                        "notification {} from {}: {}{}",
                        notification.id,
                        notification.app,
                        notification.title,
                        if suppressed { " (suppressed)" } else { "" }
                    );
                    mirror.upsert(notification);
                    let _ = mirror.save_to(&notifications_path());
                }
                ServiceEvent::Closed { id, reason } => {
                    println!("notification {id} closed (reason {reason})");
                    mirror.dismiss(u64::from(id));
                    let _ = mirror.save_to(&notifications_path());
                }
                ServiceEvent::Status(status) => {
                    println!("{status}");
                    if status.contains("another server owns") || status.contains("no session bus") {
                        std::process::exit(2);
                    }
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        eprintln!("notification server is Unix only");
        std::process::exit(1);
    }
}

fn print_help() {
    println!(
        "crabby-shell — Crabby Shell (taskbar, launcher, services)\n\
         Usage:\n  crabby-shell                     run the shell\n\
         \x20 crabby-shell --screenshot [full|window]\n\
         \x20 crabby-shell --serve-notifications   headless notification server\n\
         Env: CRABBY_SHELL_VIEW, CRABBY_SHELL_THEME=light|dark|glass,\n\
         \x20    CRABBY_NOTIFICATIONS_SERVER=0, CRABBY_NOTIFICATIONS_REPLACE=1,\n\
         \x20    CRABBY_SCREENSHOT_BACKEND=portal|x11|auto, CRABBY_SCREENSHOT_DIR"
    );
}

fn view_from_name(name: &str) -> Option<View> {
    Some(match name {
        "launcher" | "apps" => View::Launcher,
        "tasks" => View::Tasks,
        "control" | "settings" => View::Control,
        "utilities" | "suite" => View::Utilities,
        "notifications" => View::Notifications,
        "clipboard" => View::Clipboard,
        "calculator" => View::Calculator,
        "quick" => View::Quick,
        "desktop" => View::Desktop,
        _ => return None,
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }
    if args.first().map(String::as_str) == Some("--screenshot") {
        let mode = match args.get(1).map(String::as_str) {
            Some("window") => CaptureMode::ActiveWindow,
            _ => CaptureMode::FullScreen,
        };
        match capture_to_file(mode, &screenshot_dir(), unix_now(), tz_offset()) {
            Ok(out) => {
                println!(
                    "screenshot saved: {} ({}x{}, {:?})",
                    out.path.display(),
                    out.width,
                    out.height,
                    out.backend
                );
            }
            Err(e) => {
                eprintln!("screenshot failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.first().map(String::as_str) == Some("--serve-notifications") {
        serve_notifications_headless();
        return;
    }
    if args.first().map(String::as_str) == Some("settings") {
        std::process::exit(settings_cli(&args[1..]));
    }
    let mut arg_view: Option<View> = None;
    for arg in &args {
        match arg.as_str() {
            "--list-suite" => {
                print!("{}", suite_listing());
                return;
            }
            _ => {
                if let Some(name) = arg.strip_prefix("--view=") {
                    arg_view = view_from_name(name);
                }
            }
        }
    }
    let view = arg_view
        .or_else(|| {
            std::env::var("CRABBY_SHELL_VIEW")
                .ok()
                .and_then(|v| view_from_name(&v))
        })
        .unwrap_or(View::Desktop);
    let mut shell = Shell::new(view);
    let text = Text::load();

    if std::env::var("CRABBY_SHELL_RENDER").is_ok() {
        // QA seed (render mode only): show populated panels + badge.
        let now = unix_now();
        shell.notifications.push(
            "CrabbyFiles",
            "Copy complete",
            "12 files copied",
            Urgency::Normal,
            now,
        );
        shell.notifications.push_with_actions(
            "Crabby Shell",
            "Screenshot saved",
            "Pictures/crabby-screenshot.png",
            Urgency::Low,
            now,
            vec![
                NotificationAction::new("open", "Open").unwrap(),
                NotificationAction::new("dismiss", "Dismiss").unwrap(),
            ],
        );
        shell.clipboard.push("https://crabbyfiles.com");
        shell.clipboard.push("cargo test -p crabby-shell");
        shell.clipboard.push("Meeting notes: ship the shell basics");
        // Fake token: QA seed must show masking, never a real secret.
        shell.clipboard.push(&format!(
            "token is {}",
            ["ghp", "_1234567890abcdef"].concat()
        ));
        for k in ["1", "2", "8", "+", "6", "4", "*", "2"] {
            shell.calc.press(k);
        }
        // QA seed: workspaces + Alt-Tab + toast with actions.
        shell
            .workspaces
            .add_window(1, "Files - Documents", "crabbyfiles", Some(0));
        shell.workspaces.add_window(2, "Terminal", "xterm", Some(0));
        shell
            .workspaces
            .add_window(3, "Browser - CrabbyFiles", "firefox", Some(1));
        shell.workspaces.focus(1);
        shell.workspaces.set_urgent(3);
        if std::env::var("CRABBY_SHELL_VIEW").as_deref() == Ok("alttab") {
            shell.alt_tab = AltTabSession::begin(&shell.workspaces, false);
        }
        let mut toast = Notification::new(
            900,
            "CrabbyFiles",
            "Copy complete",
            "12 files copied to Documents",
            Urgency::Normal,
            now,
        );
        toast.actions = vec![
            NotificationAction::new("default", "Open folder").unwrap(),
            NotificationAction::new("undo", "Undo").unwrap(),
        ];
        shell.notifications.upsert(toast);
        if std::env::var("CRABBY_SHELL_TOAST").as_deref() != Ok("0") {
            shell.toast = Some((900, Instant::now()));
        }
        // QA seed: launch history drives running indicators and the
        // Start Recommended strip; selection shows desktop state.
        shell.launched = vec![
            "Files".into(),
            "Terminal".into(),
            "Browser".into(),
            "Text Editor".into(),
        ];
        shell.desktop_selected = Some(1);
        if std::env::var("CRABBY_SHELL_POWER_MENU").as_deref() == Ok("1") {
            shell.power_menu = true;
        }
    }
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

    // Notification server thread (real org.freedesktop.Notifications
    // unless another daemon owns the name or it is disabled).
    if std::env::var("CRABBY_NOTIFICATIONS_SERVER").as_deref() != Ok("0") {
        start_notification_server(&mut shell);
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
            Some(Event::Wheel { delta_y, .. }) if shell.view == View::Control => {
                let lines = delta_y.round() as i32;
                shell.settings_scroll = (shell.settings_scroll as i32 + lines).max(0) as usize;
            }
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => {
                shell.pressed = Some(Point::new(x as f32, y as f32));
                click(&mut shell, x as f32, y as f32, w as f32, h as f32);
            }
            Some(Event::MouseUp { .. }) => shell.pressed = None,
            Some(Event::PasteText(s)) => {
                if shell.clipboard.push(&s) {
                    shell.persist_clipboard();
                }
            }
            Some(Event::Text(s)) => {
                if shell.view == View::Launcher {
                    shell.query.push_str(&s);
                    shell.selected = 0;
                    shell.page = 0;
                } else if shell.view == View::Control {
                    shell.settings_query.push_str(&s);
                    shell.settings_scroll = 0;
                } else if shell.view == View::Calculator {
                    for ch in s.chars() {
                        shell.calc.press(&ch.to_string());
                    }
                }
            }
            Some(Event::Key {
                key,
                pressed: true,
                modifiers,
            }) => match key {
                // Alt-Tab / Super-Tab switcher.
                Key::Tab if modifiers.alt || modifiers.meta => match &mut shell.alt_tab {
                    Some(session) => session.cycle(modifiers.shift),
                    None => {
                        shell.alt_tab = AltTabSession::begin(&shell.workspaces, modifiers.shift);
                        if shell.alt_tab.is_none() {
                            shell.status = "No windows yet. Launch an app first.".into();
                        }
                    }
                },
                Key::Enter if shell.alt_tab.is_some() => {
                    if let Some(session) = shell.alt_tab.take() {
                        if let Some(id) = session.commit(&mut shell.workspaces) {
                            shell.status = format!(
                                "Workspace {} · {}",
                                shell.workspaces.current + 1,
                                shell
                                    .workspaces
                                    .get(id)
                                    .map(|win| win.title.clone())
                                    .unwrap_or_default()
                            );
                        }
                    }
                }
                Key::Escape if shell.alt_tab.is_some() => shell.alt_tab = None,
                Key::Left if modifiers.ctrl && modifiers.alt => {
                    shell.workspaces.switch_relative(-1);
                    shell.status = format!("Workspace {}", shell.workspaces.current + 1);
                }
                Key::Right if modifiers.ctrl && modifiers.alt => {
                    shell.workspaces.switch_relative(1);
                    shell.status = format!("Workspace {}", shell.workspaces.current + 1);
                }
                Key::Char(c @ '1'..='9') if modifiers.ctrl && modifiers.alt => {
                    shell.workspaces.switch_workspace((c as u8 - b'1') as usize);
                    shell.status = format!("Workspace {}", shell.workspaces.current + 1);
                }
                Key::Escape if shell.view == View::Control && !shell.settings_query.is_empty() => {
                    shell.settings_query.clear();
                    shell.settings_scroll = 0;
                }
                Key::Escape if shell.power_confirm.is_some() => shell.power_confirm = None,
                Key::Escape if shell.power_menu => shell.power_menu = false,
                Key::Escape => shell.view = View::Desktop,
                Key::Enter if shell.view == View::Desktop => {
                    if let Some(i) = shell.desktop_selected {
                        if let Some((name, exec)) = desktop_apps(&shell).get(i).cloned() {
                            shell.launch(&name, &exec);
                        }
                    }
                }
                Key::PageDown if shell.view == View::Control => {
                    shell.settings_scroll += 8;
                }
                Key::PageUp if shell.view == View::Control => {
                    shell.settings_scroll = shell.settings_scroll.saturating_sub(8);
                }
                Key::Down if shell.view == View::Control && shell.settings_query.is_empty() => {
                    shell.category = shell.category.shifted(1);
                    shell.settings_scroll = 0;
                    shell.snapshot = settings::snapshot();
                }
                Key::Up if shell.view == View::Control && shell.settings_query.is_empty() => {
                    shell.category = shell.category.shifted(-1);
                    shell.settings_scroll = 0;
                    shell.snapshot = settings::snapshot();
                }
                Key::Backspace if shell.view == View::Control => {
                    shell.settings_query.pop();
                    shell.settings_scroll = 0;
                }
                Key::Char('r' | 'R')
                    if shell.view == View::Control && shell.settings_query.is_empty() =>
                {
                    let cat = shell.category;
                    shell.pending_confirm = Some(PendingConfirm {
                        id: format!("category:{}", cat.label()),
                        action: Action::Press,
                        choice_value: None,
                        confirmation: Confirmation {
                            title: format!("Reset {} settings?", cat.label()),
                            body: format!(
                                "Stored {} preferences return to their defaults. System state is not changed.",
                                cat.label()
                            ),
                            confirm_label: "Reset".into(),
                            danger: false,
                        },
                        reset_category: Some(cat),
                        ext_row: None,
                    });
                }
                Key::Backspace if shell.view == View::Launcher => {
                    shell.query.pop();
                    shell.selected = 0;
                    shell.page = 0;
                }
                Key::Tab if shell.view == View::Launcher => {
                    let i = LauncherFilter::CHIPS
                        .iter()
                        .position(|c| *c == shell.filter)
                        .unwrap_or(0);
                    shell.filter = LauncherFilter::CHIPS[(i + 1) % LauncherFilter::CHIPS.len()];
                    shell.query.clear();
                    shell.selected = 0;
                    shell.page = 0;
                }
                Key::Backspace if shell.view == View::Calculator => shell.calc.press("⌫"),
                Key::Enter if shell.view == View::Calculator => shell.calc.press("="),
                Key::Enter if shell.view == View::Launcher => {
                    let apps: Vec<LauncherApp> =
                        launcher_apps(&shell.apps, shell.filter, &shell.query)
                            .into_iter()
                            .cloned()
                            .collect();
                    if let Some(app) = apps.get(shell.selected).or_else(|| apps.first()) {
                        let app = app.clone();
                        shell.launch_app(&app);
                    }
                }
                Key::Down | Key::Right | Key::Left | Key::Up | Key::PageDown | Key::PageUp
                    if shell.view == View::Launcher =>
                {
                    let body = panel_body(
                        View::Launcher,
                        panel_rect_for(View::Launcher, w as f32, h as f32, bar_h(&shell)),
                    );
                    let recommended = show_recommended(&shell, body);
                    let (cols, per_page) =
                        (launcher_cols(body), launcher_per_page(body, recommended));
                    let count = launcher_apps(&shell.apps, shell.filter, &shell.query).len();
                    if count > 0 {
                        let delta: i32 = match key {
                            Key::Down => cols as i32,
                            Key::Up => -(cols as i32),
                            Key::Right => 1,
                            Key::Left => -1,
                            Key::PageDown => per_page as i32,
                            _ => -(per_page as i32),
                        };
                        shell.selected =
                            (shell.selected as i32 + delta).clamp(0, count as i32 - 1) as usize;
                        shell.page = shell.selected / per_page;
                    }
                }
                _ => dirty = false,
            },
            _ => {}
        }
        // Drain notification-server events into the UI mirror.
        if let Some(rx) = &shell.service_events {
            while let Ok(event) = rx.try_recv() {
                match event {
                    ServiceEvent::Posted {
                        notification,
                        suppressed,
                    } => {
                        let id = notification.id;
                        shell.notifications.upsert(notification);
                        if !suppressed {
                            shell.toast = Some((id, Instant::now()));
                        }
                        shell.persist_notifications();
                        dirty = true;
                    }
                    ServiceEvent::Closed { id, .. } => {
                        shell.notifications.dismiss(u64::from(id));
                        if shell.toast.is_some_and(|(tid, _)| tid == u64::from(id)) {
                            shell.toast = None;
                        }
                        shell.persist_notifications();
                        dirty = true;
                    }
                    ServiceEvent::Status(status) => {
                        shell.status = status;
                        dirty = true;
                    }
                }
            }
        }
        // Screenshot result from the capture thread.
        if let Some(rx) = &shell.capture_rx {
            if let Ok(result) = rx.try_recv() {
                shell.capture_rx = None;
                match result {
                    Ok(out) => {
                        shell.status = format!(
                            "Screenshot saved: {} ({}x{}, {:?})",
                            out.path.display(),
                            out.width,
                            out.height,
                            out.backend
                        );
                        let msg = shell.status.clone();
                        shell.notify("Screenshot saved", &msg, Urgency::Low);
                    }
                    Err(e) => {
                        // Honest fallback: save our own framebuffer
                        // and label it, never pretend it is the
                        // whole desktop.
                        let scale = window.scale_factor();
                        let (pw, ph) = (
                            ((w as f32 * scale) as u32).max(1),
                            ((h as f32 * scale) as u32).max(1),
                        );
                        let mut fb = Framebuffer::new(pw, ph);
                        draw(&shell, &text, &mut fb, w as f32, h as f32, scale);
                        match save_screenshot_png(
                            &screenshot_dir(),
                            pw,
                            ph,
                            fb.pixels(),
                            unix_now(),
                            tz_offset(),
                        ) {
                            Ok(path) => {
                                shell.status = format!(
                                    "Screen capture unavailable ({e}); saved shell window instead: {}",
                                    path.display()
                                );
                                let msg = shell.status.clone();
                                shell.notify(
                                    "Screenshot saved (shell only)",
                                    &msg,
                                    Urgency::Normal,
                                );
                            }
                            Err(e2) => {
                                shell.status = format!("Screenshot failed: {e}; fallback: {e2}");
                                let msg = shell.status.clone();
                                shell.notify("Screenshot failed", &msg, Urgency::Normal);
                            }
                        }
                    }
                }
                dirty = true;
            }
        }
        // Pending platform actions queued by click/key handling.
        if shell.want_clipboard_read {
            shell.want_clipboard_read = false;
            window.request_clipboard_text();
        }
        if let Some(text_to_copy) = shell.pending_clipboard_set.take() {
            window.set_clipboard_text(text_to_copy);
        }
        if let Some(mode) = shell.pending_screenshot.take() {
            // Real capture on a thread (portal may show a picker);
            // the panel is already closed so we are not in the shot
            // more than the taskbar itself.
            let (tx, rx) = std::sync::mpsc::channel();
            shell.capture_rx = Some(rx);
            shell.status = "Capturing screenshot...".into();
            std::thread::spawn(move || {
                let _ = tx.send(capture_to_file(
                    mode,
                    &screenshot_dir(),
                    unix_now(),
                    tz_offset(),
                ));
            });
            dirty = true;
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

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn launcher_grid_chips_and_suite_cards_fit() {
        for (bw, bh) in [(824.0, 572.0), (560.0, 420.0), (472.0, 340.0)] {
            let body = Rect::new(24.0, 64.0, bw, bh);
            for recommended in [false, true] {
                // Whole suite fits one page at the default Start size,
                // with or without the Recommended strip.
                if bw >= 800.0 {
                    assert!(
                        launcher_per_page(body, recommended) >= SUITE_APPS.len(),
                        "suite must fit one Start page (recommended={recommended})"
                    );
                }
                for i in 0..launcher_per_page(body, recommended) {
                    let cell = launcher_cell(body, i);
                    assert!(cell.x() >= body.x() && cell.right() <= body.right() + 0.1);
                    assert!(
                        cell.bottom() <= body.bottom() - 30.0 + 0.1,
                        "cell {i} overflows pager row"
                    );
                }
                if recommended && bh >= 470.0 {
                    for i in 0..4 {
                        let card = recommended_card_rect(body, recommended, i);
                        assert!(card.right() <= body.right() + 0.1);
                        assert!(card.bottom() <= body.bottom() - 30.0 + 0.1);
                    }
                }
            }
            let chips = chip_rects(body);
            assert_eq!(chips.len(), LauncherFilter::CHIPS.len());
            for w in chips.windows(2) {
                assert!(w[0].right() <= w[1].x() + 0.1, "chips overlap");
            }
            assert!(chips.last().unwrap().right() <= body.right() + 0.1);
            for i in 0..SuiteCategory::ALL.len() {
                let card = suite_card_rect(body, i);
                assert!(card.right() <= body.right() + 0.1);
                assert!(card.bottom() <= body.bottom() + 0.1);
            }
            for i in 0..SHELL_TOOLS.len() {
                let tr = shell_tool_rect(body, i);
                assert!(tr.right() <= body.right() + 0.1);
                assert!(tr.y() >= suite_card_rect(body, 3).bottom());
            }
        }
    }

    #[test]
    fn taskbar_cluster_desktop_and_start_fit() {
        for (w, h) in [(1280.0, 800.0), (1920.0, 1080.0), (1024.0, 640.0)] {
            let bh = 56.0;
            let pins = pinned_defaults().len();
            let start = start_rect(w, h, bh, pins);
            // Centered cluster clears workspace chips and the tray.
            assert!(start.x() >= workspace_chip_rect(3, w, h, bh, 4).right());
            let last = pinned_rect(pins - 1, w, h, bh, pins);
            assert!(last.right() <= tray_rect(0, w, h, bh).x() - 8.0);
            assert!(tray_rect(3, w, h, bh).right() <= clock_rect(w, h, bh).x());
            assert!(clock_rect(w, h, bh).right() <= show_desktop_rect(w, h, bh).x());
            // Desktop icons stay above the taskbar and in columns.
            for i in 0..14 {
                let cell = desktop_icon_rect(i, h, bh);
                assert!(cell.bottom() <= h - bh, "desktop icon {i} under taskbar");
                assert!(cell.x() >= 0.0 && cell.y() >= 0.0);
            }
            // Start anchors above the taskbar; footer/menu inside it.
            let r = panel_rect_for(View::Launcher, w, h, bh);
            assert!(r.bottom() <= h - bh && r.x() >= 0.0 && r.right() <= w);
            let body = panel_body(View::Launcher, r);
            assert!(body.bottom() <= start_footer_rect(r).y() + 0.1);
            let menu = power_menu_rect(r);
            assert!(menu.x() >= r.x() && menu.right() <= r.right());
            assert!(menu.bottom() <= start_footer_rect(r).y() + 0.1);
            for i in 0..PowerAction::ALL.len() {
                let item = power_menu_item_rect(menu, i);
                assert!(item.bottom() <= menu.bottom());
            }
        }
    }

    #[test]
    fn view_names_roundtrip_for_desktop_entries() {
        assert_eq!(view_from_name("control"), Some(View::Control));
        assert_eq!(view_from_name("suite"), Some(View::Utilities));
        assert_eq!(view_from_name("nope"), None);
    }

    #[test]
    fn settings_layout_never_overlaps() {
        let body = Rect::new(24.0, 64.0, 812.0, 532.0);
        for n in 4..=8 {
            let lay = SettingsLayout::new(body, n, 0);
            assert_eq!(lay.sidebar.len(), 16);
            for w in lay.sidebar.windows(2) {
                assert!(w[0].bottom() <= w[1].y(), "sidebar rows overlap");
            }
            assert!(lay.sidebar.last().unwrap().bottom() <= body.bottom() + 0.1);
            for w in lay.rows.windows(2) {
                assert!(w[0].bottom() <= w[1].y(), "rows overlap");
            }
            for row in &lay.rows {
                assert!(row.right() <= body.right() + 0.1);
                for seg in lay.choice_segments(*row, 4) {
                    assert!(seg.x() >= row.x() && seg.right() <= row.right());
                }
                let (minus, plus) = lay.stepper_buttons(*row);
                assert!(minus.right() < plus.x() && plus.right() <= row.right());
                let tr = lay.toggle_rect(*row);
                assert!(tr.right() <= row.right());
                let br = lay.button_rect(*row);
                assert!(br.x() >= row.x() && br.right() <= row.right());
            }
        }
    }
}

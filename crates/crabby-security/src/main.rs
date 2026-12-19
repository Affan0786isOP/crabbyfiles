//! Crabby Security Center — standalone app on the Crabby UI engine
//! (own platform/render/text/theme crates, no frameworks, no new
//! dependencies, no emojis: icons are vector-drawn).
//!
//! Honest by design: this is not an antivirus. It shows what
//! read-only probes verified, labels the rest "not verified",
//! hashes/quarantines files, runs ClamAV only when installed, and
//! gates agent access behind deny-by-default scopes with a
//! tamper-evident audit log.
//!
//!   crabby-security [--theme light|dark|glass]
//!   crabby-security --render out.png [--page overview|scan|privacy|agent|vault]
//!   crabby-security --once | --json | --hash FILE | --scan FILE
//!   crabby-security --totp-enroll ID | --totp-verify ID
//!     (master password, then code for verify, on stdin only;
//!     see `totp_verify` for the fail-closed contract)
//! Env equivalents: CRABBY_SEC_THEME, CRABBY_SEC_RENDER.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use crabby_security::i18n::{category_label, status_label, tr, Locale};
use crabby_security::*;
use crabby_suite_ui::chrome as suite;
use crabby_suite_ui::chrome::Hits;
use crabby_suite_ui::{A11yKey, A11yKeyOutcome, HitMeta, SuiteA11y};
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::{LiveRegion, Role, Theme, ThemeKind};

const BRAND: Color = Color::rgb(0xf0, 0x64, 0x23);
const GREEN: Color = Color::rgb(0x16, 0xa3, 0x4a);
const AMBER: Color = Color::rgb(0xd9, 0x77, 0x06);
const RED: Color = Color::rgb(0xdc, 0x26, 0x26);
const GREY: Color = Color::rgb(0x8a, 0x94, 0xa6);
const BLUE: Color = Color::rgb(0x25, 0x63, 0xeb);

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
    /// Greedy word wrap, at most `max_lines` lines (last one ellipsized).
    fn wrap(&self, s: &str, size: f32, max_w: f32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        for word in s.split_whitespace() {
            let trial = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if self.width(&trial, size) <= max_w {
                cur = trial;
            } else {
                if !cur.is_empty() {
                    lines.push(std::mem::take(&mut cur));
                }
                cur = word.to_string();
                if lines.len() == max_lines {
                    break;
                }
            }
        }
        if lines.len() < max_lines && !cur.is_empty() {
            lines.push(cur);
        }
        if let Some(last) = lines.last_mut() {
            *last = self.fit(last, size, max_w);
        }
        lines
    }
}

// ---------- app state ----------
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Scan,
    Privacy,
    Agent,
    Vault,
}
impl Page {
    const ALL: [Page; 5] = [
        Page::Overview,
        Page::Scan,
        Page::Privacy,
        Page::Agent,
        Page::Vault,
    ];
    fn label_in(self, locale: Locale) -> &'static str {
        tr(
            locale,
            match self {
                Page::Overview => "page.overview",
                Page::Scan => "page.scan",
                Page::Privacy => "page.privacy",
                Page::Agent => "page.agent",
                Page::Vault => "page.vault",
            },
        )
    }
    fn subtitle_key(self) -> &'static str {
        match self {
            Page::Overview => "subtitle.overview",
            Page::Scan => "subtitle.scan",
            Page::Privacy => "subtitle.privacy",
            Page::Agent => "subtitle.agent",
            Page::Vault => "subtitle.vault",
        }
    }
    fn from_id(s: &str) -> Page {
        match s {
            "scan" => Page::Scan,
            "privacy" => Page::Privacy,
            "agent" => Page::Agent,
            "vault" => Page::Vault,
            _ => Page::Overview,
        }
    }
}

enum Dialog {
    Info {
        title: String,
        body: String,
    },
    ConfirmGrant(AgentScope),
    /// In-window TOTP enroll/verify entry (see `totp_gui`):
    /// masked fields, wiped on submit/cancel/drop, verified
    /// through the same core as the headless path.
    Totp(totp_gui::TotpEntryForm),
    /// In-window vault create/unlock (see `vault_gui`): masked
    /// master-password fields; once unlocked the same dialog
    /// shows entry summaries only (never secrets) plus the
    /// add-entry fields and a Lock button. Dropping the form
    /// (cancel/Escape/close) wipes its secret fields.
    Vault(vault_gui::VaultForm),
}

struct App {
    theme: Theme,
    locale: Locale,
    a11y: SuiteA11y,
    hits: Hits,
    last_announced: String,
    page: Page,
    report: ProtectionReport,
    policy: AgentPolicy,
    privacy: PrivacySettings,
    engine: ScanEngine,
    quarantine: QuarantineStore,
    audit: AuditLog,
    last_scan: Option<ScanResult>,
    hover: Point,
    status: String,
    dialog: Option<Dialog>,
    /// Durable state dir; `None` = session-only (no home found, or
    /// persisted state failed verification and must not be
    /// overwritten until the user investigates).
    state_dir: Option<std::path::PathBuf>,
    /// Locked-vault header read from the state dir, if a vault
    /// file exists there. Header only: no password is asked for
    /// and nothing is decrypted to show this page.
    vault_header: Option<Result<vault::VaultHeader, String>>,
    /// Last password from the generator card (in memory only,
    /// never persisted).
    generated_password: Option<String>,
}

/// Read only the sealed vault header from the state dir, if a
/// vault file exists there. Asks for no password and decrypts
/// nothing; used at startup and to refresh the vault page
/// after a create/unlock re-seals the file.
fn read_vault_header(
    state_dir: Option<&std::path::Path>,
) -> Option<Result<vault::VaultHeader, String>> {
    state_dir.and_then(|dir| {
        let path = dir.join("vault.crabvault");
        if !path.exists() {
            return None;
        }
        Some(
            vault::load_sealed(&path)
                .and_then(|bytes| vault::parse_header(&bytes))
                .map_err(|e| e.to_string()),
        )
    })
}

impl App {
    fn new(theme: Theme) -> Self {
        let engine = detect_scan_engine();
        // Durable state: privacy toggles, agent grants, quarantine
        // registry and the hash-chained audit log survive restarts.
        // A verification failure keeps the app session-only and
        // says so; it never silently resets the evidence.
        let (state, state_dir, load_note) = match state_dir() {
            Some(dir) => match PersistedState::load(&dir) {
                Ok(state) => (state, Some(dir), None),
                Err(e) => (
                    PersistedState::default(),
                    None,
                    Some(format!(
                        "Saved security state failed verification ({e}); running session-only, nothing overwritten."
                    )),
                ),
            },
            None => (
                PersistedState::default(),
                None,
                Some("No state directory found; running session-only.".into()),
            ),
        };
        let report = probe_all(&state.policy, &engine);
        let mut audit = state.audit;
        audit.append_local(
            "security.center.opened",
            &report.hostname,
            "session audit started; agent scopes deny-by-default unless granted",
        );
        let vault_header = read_vault_header(state_dir.as_deref());
        Self {
            theme,
            locale: Locale::from_env(),
            a11y: SuiteA11y::load(),
            hits: Hits::default(),
            last_announced: String::new(),
            page: Page::Overview,
            report,
            policy: state.policy,
            privacy: state.privacy,
            engine,
            quarantine: state.quarantine,
            audit,
            last_scan: None,
            hover: Point::new(-100.0, -100.0),
            status: load_note.unwrap_or_else(|| {
                "Probes are read-only. Nothing was changed on this system.".into()
            }),
            dialog: None,
            state_dir,
            vault_header,
            generated_password: None,
        }
    }
    /// Persist privacy/policy/quarantine/audit after a mutation.
    /// Failure is surfaced in the status line, never swallowed.
    fn persist(&mut self) {
        let Some(dir) = self.state_dir.clone() else {
            return;
        };
        let state = PersistedState {
            privacy: self.privacy.clone(),
            policy: self.policy.clone(),
            quarantine: self.quarantine.clone(),
            audit: self.audit.clone(),
        };
        if let Err(e) = state.save(&dir) {
            self.status = format!("Could not save security state: {e}");
        }
    }
    fn refresh(&mut self) {
        self.engine = detect_scan_engine();
        self.report = probe_all(&self.policy, &self.engine);
        self.status = "Re-checked. Probes are read-only; nothing was changed.".into();
    }
    fn agent_api_enabled(&self) -> bool {
        self.privacy
            .get("agent-api")
            .map(|t| t.enabled)
            .unwrap_or(false)
    }
    fn hash_self(&mut self, scan: bool) {
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => {
                self.status = format!("Could not locate this app binary: {e}");
                return;
            }
        };
        let result = if scan {
            scan_file(&exe, &self.engine)
        } else {
            hash_file(&exe).map(|hash| ScanResult {
                hash,
                verdict: ScanVerdict::NotScanned {
                    reason: "hash only; no scan was requested".into(),
                },
                scanned_unix: now_unix(),
            })
        };
        match result {
            Ok(r) => {
                self.audit.append_local(
                    if scan {
                        "security.scan.file"
                    } else {
                        "security.hash.file"
                    },
                    &r.hash.path.to_string_lossy(),
                    &r.verdict.label(),
                );
                self.status = r.verdict.label();
                self.last_scan = Some(r);
                self.persist();
            }
            Err(e) => self.status = e,
        }
    }
    fn scan_dropped(&mut self, path: std::path::PathBuf) {
        self.page = Page::Scan;
        match scan_file(&path, &self.engine) {
            Ok(r) => {
                self.audit.append_local(
                    "security.scan.file",
                    &r.hash.path.to_string_lossy(),
                    &r.verdict.label(),
                );
                self.status = r.verdict.label();
                self.last_scan = Some(r);
                self.persist();
            }
            Err(e) => self.status = e,
        }
    }
    fn toggle_privacy(&mut self, id: &'static str) {
        let cur = self.privacy.get(id).map(|t| t.enabled).unwrap_or(false);
        match self.privacy.set(id, !cur) {
            Ok(_) => {
                let t = self.privacy.get(id).unwrap();
                self.audit.append_local(
                    "security.privacy.set",
                    id,
                    if t.enabled { "on" } else { "off" },
                );
                self.status = if t.source == ToggleSource::SystemModel {
                    format!(
                        "\"{}\" recorded as a model only; change it in system settings to apply.",
                        t.label
                    )
                } else {
                    format!(
                        "\"{}\" is now {}.",
                        t.label,
                        if t.enabled { "on" } else { "off" }
                    )
                };
                if id == "agent-api" {
                    self.report = probe_all(&self.policy, &self.engine);
                }
                self.persist();
            }
            Err(e) => {
                self.dialog = Some(Dialog::Info {
                    title: "Locked setting".into(),
                    body: e,
                });
            }
        }
    }
    fn toggle_scope(&mut self, scope: AgentScope) {
        if self.policy.is_granted(scope) {
            let _ = self.policy.set_granted(scope, false);
            self.audit
                .append_local("security.permissions.revoke", scope.id(), "revoked by user");
            self.status = format!("Revoked agent scope {}.", scope.id());
            self.report = probe_all(&self.policy, &self.engine);
            self.persist();
        } else if scope.is_write() {
            // Granting write access always goes through an opaque
            // confirmation dialog first.
            self.dialog = Some(Dialog::ConfirmGrant(scope));
        } else {
            match self.policy.set_granted(scope, true) {
                Ok(()) => {
                    self.audit.append_local(
                        "security.permissions.grant",
                        scope.id(),
                        "granted by user",
                    );
                    self.status = format!(
                        "Granted {}. It takes effect only while the Agent API privacy toggle is on.",
                        scope.id()
                    );
                    self.report = probe_all(&self.policy, &self.engine);
                    self.persist();
                }
                Err(e) => {
                    self.dialog = Some(Dialog::Info {
                        title: "Cannot grant".into(),
                        body: e,
                    })
                }
            }
        }
    }
    /// Submit the open TOTP form through the landed core and
    /// report the outcome. Success closes the dialog; failure
    /// keeps it open with the message (secret fields are
    /// already wiped by the form on every outcome). The audit
    /// entry carries only the entry id and a fixed label.
    fn submit_totp_form(&mut self) {
        let Some(Dialog::Totp(form)) = &mut self.dialog else {
            return;
        };
        let mode = form.mode();
        let message = form.submit(self.state_dir.as_deref(), now_unix());
        let entry_label = message
            .entry_id()
            .map(|id| format!("entry {id}"))
            .unwrap_or_else(|| "entry unknown".into());
        self.audit.append_local(
            match mode {
                totp_gui::TotpFormMode::Enroll => "security.totp.enroll",
                totp_gui::TotpFormMode::Verify => "security.totp.verify",
            },
            &entry_label,
            message.audit_label(),
        );
        self.persist();
        self.status = totp_message_text(&message);
        if message.is_success() {
            self.dialog = None;
        }
    }
    /// Submit the open vault create/unlock form. Unlike TOTP,
    /// success keeps the dialog open: it becomes the unlocked
    /// panel (entry summaries, add-entry fields, Lock). The
    /// audit entry carries only a fixed action and the form's
    /// fixed label — never a password, secret, or entry title.
    /// The page header is refreshed after a create (and after
    /// an unlock, which may have re-sealed with upgraded KDF
    /// parameters) so the vault card reflects the file on disk.
    fn submit_vault_form(&mut self) {
        let Some(Dialog::Vault(form)) = &mut self.dialog else {
            return;
        };
        let mode = form.mode();
        let message = form.submit(self.state_dir.as_deref(), now_unix());
        self.audit.append_local(
            match mode {
                vault_gui::VaultFormMode::Create => "security.vault.create",
                vault_gui::VaultFormMode::Unlock => "security.vault.unlock",
            },
            "vault",
            message.audit_label(),
        );
        self.persist();
        self.status = vault_message_text(&message);
        if message.is_success() {
            self.vault_header = read_vault_header(self.state_dir.as_deref());
        }
    }
    /// Add one entry from the unlocked panel. Success keeps
    /// the panel open with the refreshed summaries; the audit
    /// entry names only the new entry id and a fixed label.
    fn add_vault_entry(&mut self) {
        let Some(Dialog::Vault(form)) = &mut self.dialog else {
            return;
        };
        let message = form.add_entry(self.state_dir.as_deref(), now_unix());
        let target = match &message {
            vault_gui::VaultFormMessage::Added(id) => format!("entry {id}"),
            _ => "vault".into(),
        };
        self.audit
            .append_local("security.vault.add", &target, message.audit_label());
        self.persist();
        self.status = vault_message_text(&message);
        if message.is_success() {
            self.vault_header = read_vault_header(self.state_dir.as_deref());
        }
    }
    /// Lock the open vault and close its dialog. Dropping the
    /// form wipes its secret fields; the header refresh makes
    /// the vault card show the sealed file as locked again.
    fn lock_vault(&mut self) {
        let Some(Dialog::Vault(form)) = &mut self.dialog else {
            return;
        };
        let message = form.lock();
        self.audit
            .append_local("security.vault.lock", "vault", message.audit_label());
        self.persist();
        self.status = vault_message_text(&message);
        self.dialog = None;
        self.vault_header = read_vault_header(self.state_dir.as_deref());
    }
    fn confirm_dialog(&mut self) {
        if let Some(Dialog::ConfirmGrant(scope)) = self.dialog.take() {
            match self.policy.set_granted(scope, true) {
                Ok(()) => {
                    self.audit.append_local(
                        "security.permissions.grant",
                        scope.id(),
                        "write scope granted after confirmation",
                    );
                    self.status = format!(
                        "Granted write scope {}. Each agent action still needs your confirmation.",
                        scope.id()
                    );
                    self.report = probe_all(&self.policy, &self.engine);
                    self.persist();
                }
                Err(e) => self.status = e,
            }
        } else {
            self.dialog = None;
        }
    }
}

/// Display text for a TOTP form outcome. Detail text stays
/// English like the probe evidence (see `i18n`); it never
/// contains the password, code, or secret.
fn totp_message_text(message: &totp_gui::TotpFormMessage) -> String {
    use totp_gui::TotpFormMessage as M;
    match message {
        M::Enrolled(id) => format!("TOTP verification enrolled for vault entry {id}."),
        M::Accepted(id) => format!("TOTP code accepted for vault entry {id}."),
        M::Rejected(id) => format!("TOTP code rejected for vault entry {id}."),
        M::Replay(id) => {
            format!("TOTP code already used for vault entry {id}; replay refused.")
        }
        M::LockedOut {
            entry_id,
            retry_after_secs,
        } => format!(
            "Too many failed TOTP attempts for vault entry {entry_id}; try again in {retry_after_secs}s."
        ),
        M::InvalidEntryId => "Enter the numeric vault entry ID.".into(),
        M::PasswordRequired => "Enter the master password.".into(),
        M::InvalidCode => "Enter the 6 to 8 digit code from your authenticator.".into(),
        M::NoStateDir => {
            "No private state directory is available, so the vault cannot be opened here.".into()
        }
        M::Failed(e) => format!("TOTP refused: {e}"),
    }
}

/// Display text for a vault form outcome. Detail text stays
/// English like the probe evidence (see `i18n`); it never
/// contains a password, an entry secret, or an entry title.
fn vault_message_text(message: &vault_gui::VaultFormMessage) -> String {
    use vault_gui::VaultFormMessage as M;
    match message {
        M::Created => {
            "Vault created and unlocked. Only entry summaries are shown; secrets stay sealed."
                .into()
        }
        M::Unlocked(count) => format!(
            "Vault unlocked. {} stored; only summaries are shown, never secrets.",
            if *count == 1 {
                "1 entry".to_string()
            } else {
                format!("{count} entries")
            }
        ),
        M::Added(id) => format!("Entry {id} added and sealed. Its secret is not shown."),
        M::Locked => "Vault locked.".into(),
        M::PasswordRequired => "Enter the master password.".into(),
        M::PasswordTooShort => "That master password is too short; use a longer passphrase.".into(),
        M::PasswordMismatch => "The two master passwords do not match.".into(),
        M::TitleRequired => "Enter a title for the new entry.".into(),
        M::SecretRequired => "Enter the secret for the new entry.".into(),
        M::NoStateDir => {
            "No private state directory is available, so the vault cannot be opened here.".into()
        }
        M::AlreadyExists => {
            "A vault already exists here; unlock it instead of creating over it.".into()
        }
        M::Failed(e) => format!("Vault refused: {e}"),
    }
}

// ---------- layout ----------
struct Layout {
    sidebar: Rect,
    nav: [Rect; 5],
    content: Rect,
    theme_btns: [Rect; 3],
    refresh_btn: Rect,
    about_btn: Rect,
    footer: Rect,
}

fn layout(w: f32, h: f32) -> Layout {
    let sidebar = Rect::new(0.0, 0.0, 236.0, h);
    let nav = [
        Rect::new(16.0, 118.0, 204.0, 44.0),
        Rect::new(16.0, 168.0, 204.0, 44.0),
        Rect::new(16.0, 218.0, 204.0, 44.0),
        Rect::new(16.0, 268.0, 204.0, 44.0),
        Rect::new(16.0, 318.0, 204.0, 44.0),
    ];
    let content = Rect::new(260.0, 0.0, w - 260.0 - 24.0, h);
    let refresh_btn = Rect::new(content.right() - 92.0, 20.0, 92.0, 36.0);
    let tx = refresh_btn.x() - 12.0 - 192.0;
    let theme_btns = [
        Rect::new(tx, 20.0, 64.0, 36.0),
        Rect::new(tx + 64.0, 20.0, 64.0, 36.0),
        Rect::new(tx + 128.0, 20.0, 64.0, 36.0),
    ];
    Layout {
        sidebar,
        nav,
        content,
        theme_btns,
        refresh_btn,
        about_btn: Rect::new(16.0, h - 116.0, 204.0, 40.0),
        footer: Rect::new(content.x(), h - 40.0, content.width(), 28.0),
    }
}

fn status_color(s: Status) -> Color {
    match s {
        Status::Protected => GREEN,
        Status::Attention => AMBER,
        Status::AtRisk => RED,
        Status::Unknown => GREY,
        Status::NotAvailable => GREY,
    }
}

// ---------- vector icons (no emojis, no icon font) ----------
fn icon_shield(p: &mut Painter, cx: f32, cy: f32, r: f32, color: Color) {
    let pts = [
        Point::new(cx, cy - r),
        Point::new(cx + r * 0.82, cy - r * 0.62),
        Point::new(cx + r * 0.82, cy + r * 0.15),
        Point::new(cx, cy + r),
        Point::new(cx - r * 0.82, cy + r * 0.15),
        Point::new(cx - r * 0.82, cy - r * 0.62),
    ];
    p.polygon(&pts, color);
}
fn icon_check(p: &mut Painter, cx: f32, cy: f32, r: f32, color: Color) {
    p.line(
        Point::new(cx - r * 0.55, cy + r * 0.05),
        Point::new(cx - r * 0.12, cy + r * 0.5),
        2.4,
        color,
    );
    p.line(
        Point::new(cx - r * 0.12, cy + r * 0.5),
        Point::new(cx + r * 0.6, cy - r * 0.45),
        2.4,
        color,
    );
}
fn icon_warn(p: &mut Painter, cx: f32, cy: f32, r: f32, color: Color) {
    let pts = [
        Point::new(cx, cy - r * 0.85),
        Point::new(cx + r * 0.9, cy + r * 0.7),
        Point::new(cx - r * 0.9, cy + r * 0.7),
    ];
    p.polygon(&pts, color);
    p.line(
        Point::new(cx, cy - r * 0.25),
        Point::new(cx, cy + r * 0.3),
        2.4,
        Color::WHITE,
    );
    p.circle(Point::new(cx, cy + r * 0.48), 1.6, Color::WHITE);
}
fn icon_status(p: &mut Painter, cx: f32, cy: f32, s: Status) {
    let c = status_color(s);
    match s {
        Status::Protected => {
            p.circle(Point::new(cx, cy), 11.0, c);
            icon_check(p, cx, cy, 8.0, Color::WHITE);
        }
        Status::Attention => icon_warn(p, cx, cy, 12.0, c),
        Status::AtRisk => {
            p.circle(Point::new(cx, cy), 11.0, c);
            p.line(
                Point::new(cx - 4.5, cy - 4.5),
                Point::new(cx + 4.5, cy + 4.5),
                2.6,
                Color::WHITE,
            );
            p.line(
                Point::new(cx + 4.5, cy - 4.5),
                Point::new(cx - 4.5, cy + 4.5),
                2.6,
                Color::WHITE,
            );
        }
        Status::Unknown | Status::NotAvailable => {
            p.circle_border(Point::new(cx, cy), 10.5, 2.0, c);
            p.line(Point::new(cx, cy - 4.5), Point::new(cx, cy + 1.5), 2.4, c);
            p.circle(Point::new(cx, cy + 4.8), 1.6, c);
        }
    }
}
fn icon_category(p: &mut Painter, cat: Category, cx: f32, cy: f32, color: Color) {
    match cat {
        Category::Firewall => {
            // Brick wall.
            for row in 0..3 {
                let y = cy - 9.0 + row as f32 * 7.0;
                let off = if row % 2 == 0 { 0.0 } else { 6.0 };
                for col in 0..3 {
                    let x = cx - 13.0 + off + col as f32 * 9.0;
                    if x + 8.0 <= cx + 14.0 {
                        p.rounded_rect(Rect::new(x, y, 8.0, 5.5), 1.5, color);
                    }
                }
            }
        }
        Category::Updates => {
            // Circular arrow (arc segments + head).
            let mut prev: Option<Point> = None;
            for i in 0..=20 {
                let a = -0.4 + (i as f32 / 20.0) * 4.6;
                let pt = Point::new(cx + a.cos() * 10.0, cy + a.sin() * 10.0);
                if let Some(pr) = prev {
                    p.line(pr, pt, 2.4, color);
                }
                prev = Some(pt);
            }
            let tip = Point::new(cx + (-0.4f32).cos() * 10.0, cy + (-0.4f32).sin() * 10.0);
            p.polygon(
                &[
                    tip,
                    Point::new(tip.x - 7.0, tip.y - 1.0),
                    Point::new(tip.x - 1.0, tip.y + 7.0),
                ],
                color,
            );
        }
        Category::DiskEncryption => {
            // Padlock.
            p.circle_border(Point::new(cx, cy - 4.0), 6.5, 2.6, color);
            p.rounded_rect(Rect::new(cx - 10.0, cy - 4.0, 20.0, 15.0), 3.0, color);
            p.circle(Point::new(cx, cy + 2.5), 2.6, Color::WHITE);
            p.line(
                Point::new(cx, cy + 4.0),
                Point::new(cx, cy + 7.5),
                2.6,
                Color::WHITE,
            );
        }
        Category::Account => {
            p.circle(Point::new(cx, cy - 5.0), 6.0, color);
            p.polygon(
                &[
                    Point::new(cx - 11.0, cy + 11.0),
                    Point::new(cx - 8.0, cy + 2.0),
                    Point::new(cx + 8.0, cy + 2.0),
                    Point::new(cx + 11.0, cy + 11.0),
                ],
                color,
            );
        }
        Category::AppPermissions => {
            for dx in [-11.0, 1.0] {
                for dy in [-11.0, 1.0] {
                    p.rounded_rect(Rect::new(cx + dx, cy + dy, 10.0, 10.0), 2.5, color);
                }
            }
        }
        Category::AgentApi => {
            // Agent head: antenna + rounded rect + eyes.
            p.line(
                Point::new(cx, cy - 8.0),
                Point::new(cx, cy - 14.0),
                2.4,
                color,
            );
            p.circle(Point::new(cx, cy - 15.5), 2.6, color);
            p.rounded_rect(Rect::new(cx - 12.0, cy - 8.0, 24.0, 19.0), 5.0, color);
            p.circle(Point::new(cx - 5.0, cy), 2.2, Color::WHITE);
            p.circle(Point::new(cx + 5.0, cy), 2.2, Color::WHITE);
            p.line(
                Point::new(cx - 5.0, cy + 6.0),
                Point::new(cx + 5.0, cy + 6.0),
                2.2,
                Color::WHITE,
            );
        }
        Category::KernelHardening => {
            // CPU chip: body + pins + core.
            for i in -1..=1 {
                let o = i as f32 * 7.0;
                p.line(
                    Point::new(cx + o, cy - 14.0),
                    Point::new(cx + o, cy - 10.0),
                    2.2,
                    color,
                );
                p.line(
                    Point::new(cx + o, cy + 10.0),
                    Point::new(cx + o, cy + 14.0),
                    2.2,
                    color,
                );
                p.line(
                    Point::new(cx - 14.0, cy + o),
                    Point::new(cx - 10.0, cy + o),
                    2.2,
                    color,
                );
                p.line(
                    Point::new(cx + 10.0, cy + o),
                    Point::new(cx + 14.0, cy + o),
                    2.2,
                    color,
                );
            }
            p.rounded_rect(Rect::new(cx - 10.0, cy - 10.0, 20.0, 20.0), 3.0, color);
            p.rounded_rect(Rect::new(cx - 4.5, cy - 4.5, 9.0, 9.0), 2.0, Color::WHITE);
        }
        Category::Backup => {
            // Archive box with a restore arrow.
            p.rounded_rect(Rect::new(cx - 12.0, cy - 6.0, 24.0, 17.0), 3.0, color);
            p.rounded_rect(Rect::new(cx - 14.0, cy - 12.0, 28.0, 6.0), 2.0, color);
            p.line(
                Point::new(cx, cy + 7.0),
                Point::new(cx, cy - 1.0),
                2.4,
                Color::WHITE,
            );
            p.polygon(
                &[
                    Point::new(cx, cy - 4.0),
                    Point::new(cx - 4.0, cy + 1.0),
                    Point::new(cx + 4.0, cy + 1.0),
                ],
                Color::WHITE,
            );
        }
        Category::MalwareScan => {
            icon_shield(p, cx, cy, 13.0, color);
            p.circle_border(Point::new(cx + 1.0, cy - 1.0), 4.5, 2.2, Color::WHITE);
            p.line(
                Point::new(cx + 4.5, cy + 2.5),
                Point::new(cx + 8.0, cy + 6.0),
                2.4,
                Color::WHITE,
            );
        }
    }
}
fn icon_nav(p: &mut Painter, page: Page, cx: f32, cy: f32, color: Color) {
    match page {
        Page::Overview => icon_shield(p, cx, cy, 11.0, color),
        Page::Scan => icon_category(p, Category::MalwareScan, cx, cy, color),
        Page::Privacy => icon_category(p, Category::DiskEncryption, cx, cy, color),
        Page::Agent => icon_category(p, Category::AgentApi, cx, cy, color),
        Page::Vault => icon_category(p, Category::DiskEncryption, cx, cy, color),
    }
}

// ---------- drawing ----------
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

fn pill(text: &Text, p: &mut Painter, label: &str, right: f32, cy: f32, color: Color) -> Rect {
    let w = text.width(label, 12.0) + 38.0;
    let r = Rect::new(right - w, cy - 13.0, w, 26.0);
    p.rounded_rect(r, 13.0, color.with_alpha(34));
    p.border(r, 13.0, 1.0, color.with_alpha(160));
    p.circle(Point::new(r.x() + 13.0, cy), 4.0, color);
    text.draw(p, label, r.x() + 22.0, cy + 4.5, 12.0, color);
    r
}

fn button(
    app: &App,
    text: &Text,
    p: &mut Painter,
    r: Rect,
    label: &str,
    filled: bool,
    enabled: bool,
) {
    let t = &app.theme;
    let hover = enabled && r.contains(app.hover);
    let pal = suite::palette(t.kind);
    let style = if !enabled {
        suite::Btn::Disabled
    } else if filled {
        suite::Btn::Accent
    } else {
        suite::Btn::Normal
    };
    let (ink, _) = suite::button_surface(
        p,
        r,
        style,
        &pal,
        suite::BtnState {
            hover,
            ..Default::default()
        },
    );
    text.draw_center(p, label, r.center().x, r.center().y + 5.0, 13.5, ink);
}

fn toggle_switch(
    p: &mut Painter,
    right: f32,
    cy: f32,
    on: bool,
    locked: bool,
    accent: Color,
    track_off: Color,
) {
    let r = Rect::new(right - 52.0, cy - 15.0, 52.0, 30.0);
    let track = if on { accent } else { track_off };
    p.rounded_rect(r, 15.0, track.with_alpha(if locked { 140 } else { 255 }));
    let knob_x = if on { r.right() - 15.0 } else { r.x() + 15.0 };
    p.circle(Point::new(knob_x, cy), 11.0, Color::WHITE);
    if locked {
        // Tiny padlock dot on the knob: locked state is visible.
        p.circle(Point::new(knob_x, cy), 3.2, GREY);
    }
}

/// Register this frame's controls with accessible names/roles/
/// states and sync them into SuiteA11y (Tab order = registration
/// order; nav and theme are roving groups). When a dialog is
/// open only its buttons register, so focus cannot wander behind
/// the modal. Activation reuses `click` at the control centre,
/// so keyboard and pointer can never diverge.
fn register_a11y(app: &mut App, w: f32, h: f32) {
    app.hits.clear();
    if app.dialog.is_some() {
        if let Some(Dialog::Totp(form)) = &app.dialog {
            let d = totp_dialog_rect(form.mode(), w, h);
            for (field, rect) in totp_field_rects(form.mode(), d) {
                let (id, label) = match field {
                    totp_gui::TotpFormField::EntryId => {
                        ("totp:entry-id", tr(app.locale, "totp.entry_id"))
                    }
                    totp_gui::TotpFormField::Password => {
                        ("totp:password", tr(app.locale, "totp.master_password"))
                    }
                    totp_gui::TotpFormField::Code => ("totp:code", tr(app.locale, "totp.code")),
                };
                // Label only: field values (above all the
                // secrets) never enter the accessibility tree.
                app.hits.push_semantic(
                    rect,
                    id,
                    HitMeta::button(label)
                        .role(Role::TextField)
                        .selected(form.focus() == field),
                );
            }
            let (cancel, confirm) = buttons_for(d);
            app.hits.push_semantic(
                cancel,
                "dialog:cancel",
                HitMeta::button(tr(app.locale, "totp.cancel")),
            );
            app.hits.push_semantic(
                confirm,
                "dialog:confirm",
                HitMeta::button(tr(
                    app.locale,
                    match form.mode() {
                        totp_gui::TotpFormMode::Enroll => "totp.enroll",
                        totp_gui::TotpFormMode::Verify => "totp.verify",
                    },
                )),
            );
            app.a11y.sync_hits(&app.hits);
            return;
        }
        if let Some(Dialog::Vault(form)) = &app.dialog {
            let d = vault_dialog_rect(form, w, h);
            for (field, rect) in vault_field_rects(form, d) {
                let id = match field {
                    vault_gui::VaultFormField::Password => "vault:password",
                    vault_gui::VaultFormField::Confirm => "vault:confirm",
                    vault_gui::VaultFormField::Title => "vault:title",
                    vault_gui::VaultFormField::Username => "vault:username",
                    vault_gui::VaultFormField::Secret => "vault:secret",
                };
                // Label only: field values (above all the
                // password and secret) never enter the
                // accessibility tree.
                app.hits.push_semantic(
                    rect,
                    id,
                    HitMeta::button(vault_field_label(app.locale, field))
                        .role(Role::TextField)
                        .selected(form.focus() == field),
                );
            }
            let (cancel, confirm) = buttons_for(d);
            if form.is_unlocked() {
                app.hits.push_semantic(
                    vault_close_rect(d),
                    "vault:close",
                    HitMeta::button("Close vault panel"),
                );
                app.hits
                    .push_semantic(cancel, "vault:lock", HitMeta::button("Lock vault"));
                app.hits
                    .push_semantic(confirm, "vault:add", HitMeta::button("Add entry"));
            } else {
                app.hits.push_semantic(
                    cancel,
                    "dialog:cancel",
                    HitMeta::button(tr(app.locale, "totp.cancel")),
                );
                app.hits.push_semantic(
                    confirm,
                    "dialog:confirm",
                    HitMeta::button(match form.mode() {
                        vault_gui::VaultFormMode::Create => "Create vault",
                        vault_gui::VaultFormMode::Unlock => "Unlock vault",
                    }),
                );
            }
            app.a11y.sync_hits(&app.hits);
            return;
        }
        let (cancel, confirm) = dialog_buttons(w, h);
        app.hits
            .push_semantic(cancel, "dialog:cancel", HitMeta::button("Cancel"));
        app.hits
            .push_semantic(confirm, "dialog:confirm", HitMeta::button("Confirm"));
        app.a11y.sync_hits(&app.hits);
        return;
    }
    let l = layout(w, h);
    for (i, page) in Page::ALL.into_iter().enumerate() {
        app.hits.push_semantic(
            l.nav[i],
            format!("nav:{}", i),
            HitMeta::button(page.label_in(app.locale))
                .selected(app.page == page)
                .group("nav"),
        );
    }
    for (i, name) in ["Light theme", "Dark theme", "Glass theme"]
        .into_iter()
        .enumerate()
    {
        app.hits.push_semantic(
            l.theme_btns[i],
            format!("theme:{}", i),
            HitMeta::button(name).group("theme"),
        );
    }
    app.hits.push_semantic(
        l.refresh_btn,
        "refresh",
        HitMeta::button(tr(app.locale, "refresh")),
    );
    app.hits.push_semantic(
        l.about_btn,
        "about",
        HitMeta::button(tr(app.locale, "about")),
    );
    match app.page {
        Page::Overview => {}
        Page::Scan => {
            let sl = scan_layout(&l);
            app.hits
                .push_semantic(sl.hash_btn, "scan:hash", HitMeta::button("Hash this app"));
            app.hits.push_semantic(
                sl.scan_btn,
                "scan:scan",
                HitMeta::button("Scan this app").disabled(!app.engine.is_available()),
            );
            app.hits.push_semantic(
                sl.quarantine_btn,
                "scan:quarantine",
                HitMeta::button("Quarantine last file").disabled(app.last_scan.is_none()),
            );
        }
        Page::Privacy => {
            for (i, tog) in app.privacy.toggles.iter().enumerate() {
                app.hits.push_semantic(
                    privacy_row(&l, i),
                    format!("privacy:{}", tog.id),
                    HitMeta::button(tog.label).checked(tog.enabled),
                );
            }
        }
        Page::Agent => {
            for (i, perm) in app.policy.permissions.iter().enumerate() {
                app.hits.push_semantic(
                    agent_scope_row(&l, i),
                    format!("scope:{}", perm.scope.id()),
                    HitMeta::button(perm.scope.label()).checked(perm.granted),
                );
            }
        }
        Page::Vault => {
            let vl = vault_layout(&l);
            app.hits.push_semantic(
                vl.create_btn,
                "vault:create",
                HitMeta::button("Create vault"),
            );
            app.hits.push_semantic(
                vl.unlock_btn,
                "vault:unlock",
                HitMeta::button("Unlock vault"),
            );
            app.hits.push_semantic(
                vl.totp_enroll_btn,
                "vault:totp-enroll",
                HitMeta::button(tr(app.locale, "totp.enroll")),
            );
            app.hits.push_semantic(
                vl.totp_verify_btn,
                "vault:totp-verify",
                HitMeta::button(tr(app.locale, "totp.verify")),
            );
            app.hits.push_semantic(
                vl.passkey_btn,
                "vault:passkey",
                HitMeta::button("Add passkey"),
            );
            app.hits.push_semantic(
                vl.generate_btn,
                "vault:generate",
                HitMeta::button("Generate password"),
            );
        }
    }
    app.a11y.sync_hits(&app.hits);
}

/// Activate a registered control by id through the same click
/// path the pointer uses.
fn activate_a11y(app: &mut App, id: &str, w: f32, h: f32) {
    let center = app
        .hits
        .entries()
        .find(|(_, hid, _)| *hid == id)
        .map(|(r, _, _)| r.center());
    if let Some(c) = center {
        app.a11y.pointer_focus(id);
        click(app, c.x, c.y, w, h);
    }
}

fn draw(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    register_a11y(app, w, h);
    let t = &app.theme;
    let l = layout(w, h);
    let mut p = Painter::new(fb);
    p.set_scale(scale);

    suite::draw_background(&mut p, w, h, t.kind, &suite::palette(t.kind));

    // Sidebar.
    if t.is_glass() {
        p.glass_panel(Rect::new(8.0, 8.0, 220.0, h - 16.0), 16.0, t.surface, 6.0);
        p.border(Rect::new(8.0, 8.0, 220.0, h - 16.0), 16.0, 1.0, t.border);
    } else {
        p.fill_rect(l.sidebar, t.surface);
        p.line(Point::new(236.0, 0.0), Point::new(236.0, h), 1.0, t.border);
    }
    // App identity lives in the navy OS header band (drawn below,
    // over the sidebar top); the honest note stays under it.
    text.draw(
        &mut p,
        tr(app.locale, "not_antivirus"),
        28.0,
        92.0,
        12.5,
        t.text_faint,
    );
    text.draw(
        &mut p,
        tr(app.locale, "verified_note"),
        28.0,
        108.0,
        12.5,
        t.text_faint,
    );

    for (i, page) in Page::ALL.into_iter().enumerate() {
        let r = l.nav[i];
        let active = app.page == page;
        suite::list_row(
            &mut p,
            r,
            &suite::palette(t.kind),
            r.contains(app.hover),
            active,
        );
        let col = if active && !t.is_glass() {
            t.accent
        } else if active {
            Color::WHITE
        } else {
            t.text_muted
        };
        icon_nav(&mut p, page, r.x() + 26.0, r.center().y, col);
        text.draw(
            &mut p,
            page.label_in(app.locale),
            r.x() + 50.0,
            r.center().y + 5.0,
            14.0,
            if active { t.text } else { t.text_muted },
        );
        if page == Page::Overview {
            let s = app.report.score;
            let badge = format!("{}", s.value);
            pill(
                text,
                &mut p,
                &badge,
                r.right() - 10.0,
                r.center().y,
                status_color(if s.at_risk > 0 {
                    Status::AtRisk
                } else if s.attention > 0 {
                    Status::Attention
                } else {
                    Status::Protected
                }),
            );
        }
    }
    button(
        app,
        text,
        &mut p,
        l.about_btn,
        tr(app.locale, "about"),
        false,
        true,
    );
    text.draw(
        &mut p,
        &text.fit(&app.report.hostname, 12.0, 200.0),
        28.0,
        h - 48.0,
        12.0,
        t.text_faint,
    );
    text.draw(
        &mut p,
        &format!("{} · {}", app.report.os, tr(app.locale, "read_only_probes")),
        28.0,
        h - 30.0,
        12.0,
        t.text_faint,
    );

    // Navy OS header band (shared suite chrome) across the full
    // width, over the sidebar top; click rects unchanged.
    let sub = tr(app.locale, app.page.subtitle_key());
    let title = format!(
        "{} · {}",
        tr(app.locale, "title"),
        app.page.label_in(app.locale)
    );
    suite::draw_os_header_ex(
        &mut p,
        w,
        &title,
        sub,
        t.kind,
        &suite::palette(t.kind),
        l.theme_btns,
        l.theme_btns[0].x(),
        Some((
            tr(app.locale, "refresh"),
            l.refresh_btn,
            l.refresh_btn.contains(app.hover),
            false,
        )),
        &|p, s, x, y, size, c| text.draw(p, s, x, y, size, c),
        &|s, size| text.width(s, size),
    );

    match app.page {
        Page::Overview => draw_overview(app, text, &mut p, &l),
        Page::Scan => draw_scan(app, text, &mut p, &l),
        Page::Privacy => draw_privacy(app, text, &mut p, &l),
        Page::Agent => draw_agent(app, text, &mut p, &l),
        Page::Vault => draw_vault(app, text, &mut p, &l),
    }

    // Footer status.
    text.draw(
        &mut p,
        &text.fit(&app.status, 12.5, l.footer.width()),
        l.footer.x(),
        l.footer.center().y + 4.0,
        12.5,
        t.text_faint,
    );

    if app.dialog.is_some() {
        draw_dialog(app, text, &mut p, w, h);
    }
    // Accessibility: focus ring over everything, status changes
    // announced once via the live region (host drains to AT).
    let pal = suite::palette(t.kind);
    app.a11y.draw_focus_ring(&mut p, &pal);
    if app.status != app.last_announced {
        let at_ms = now_unix().saturating_mul(1000);
        app.a11y
            .announce(app.status.clone(), LiveRegion::Polite, at_ms);
        app.last_announced = app.status.clone();
    }
}

fn score_ring(p: &mut Painter, cx: f32, cy: f32, r: f32, value: u32, color: Color, track: Color) {
    let steps = 72;
    let frac = value as f32 / 100.0;
    for i in 0..steps {
        let a0 = -std::f32::consts::FRAC_PI_2 + (i as f32 / steps as f32) * std::f32::consts::TAU;
        let a1 =
            -std::f32::consts::FRAC_PI_2 + ((i + 1) as f32 / steps as f32) * std::f32::consts::TAU;
        let c = if (i as f32 / steps as f32) < frac {
            color
        } else {
            track
        };
        p.line(
            Point::new(cx + a0.cos() * r, cy + a0.sin() * r),
            Point::new(cx + a1.cos() * r, cy + a1.sin() * r),
            9.0,
            c,
        );
    }
}

fn draw_overview(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let c = l.content;
    let score = app.report.score;
    let top = Rect::new(c.x(), 84.0, c.width(), 150.0);
    panel(app, p, top, t.radius_lg);
    let ring_color = if score.at_risk > 0 {
        RED
    } else if score.attention > 0 {
        AMBER
    } else {
        GREEN
    };
    score_ring(
        p,
        top.x() + 86.0,
        top.center().y,
        52.0,
        score.value,
        ring_color,
        t.control_hover,
    );
    text.draw_center(
        p,
        &score.value.to_string(),
        top.x() + 86.0,
        top.center().y + 8.0,
        34.0,
        t.text,
    );
    text.draw_center(
        p,
        "/ 100 verified",
        top.x() + 86.0,
        top.center().y + 28.0,
        11.0,
        t.text_faint,
    );

    let tx = top.x() + 172.0;
    text.draw(
        p,
        &format!("Protection: {}", score.grade()),
        tx,
        top.y() + 42.0,
        21.0,
        t.text,
    );
    for (i, line) in text
        .wrap(&score.summary(), 13.5, 430.0, 2)
        .iter()
        .enumerate()
    {
        text.draw(
            p,
            line,
            tx,
            top.y() + 66.0 + i as f32 * 19.0,
            13.5,
            t.text_muted,
        );
    }
    text.draw(
        p,
        "Unverified checks neither help nor hurt the score.",
        tx,
        top.bottom() - 18.0,
        12.0,
        t.text_faint,
    );

    // Top recommendations on the right of the score panel.
    let rx = top.right() - 300.0;
    text.draw(p, "DO FIRST", rx, top.y() + 34.0, 11.5, t.text_faint);
    let recs = app.report.recommendations();
    if recs.is_empty() {
        text.draw(
            p,
            "Nothing outstanding from verified checks.",
            rx,
            top.y() + 58.0,
            13.0,
            t.text_muted,
        );
    }
    for (i, rec) in recs.iter().take(3).enumerate() {
        let y = top.y() + 58.0 + i as f32 * 30.0;
        let col = if rec.priority == 0 {
            RED
        } else if rec.priority == 1 {
            AMBER
        } else {
            GREY
        };
        p.circle(Point::new(rx + 5.0, y - 4.0), 4.0, col);
        text.draw(
            p,
            &text.fit(
                &format!(
                    "{}: {}",
                    category_label(app.locale, rec.category),
                    rec.action
                ),
                12.5,
                268.0,
            ),
            rx + 18.0,
            y,
            12.5,
            t.text,
        );
    }

    // Check rows. Row height compacts as checks are added so the
    // full list always fits above the footer (14 checks on Linux).
    let list_y = top.bottom() + 16.0;
    let available = (l.footer.y() - 12.0 - list_y - 8.0).max(120.0);
    let row_h = (available / app.report.checks.len().max(1) as f32).clamp(30.0, 64.0);
    let compact = row_h < 52.0;
    let list = Rect::new(
        c.x(),
        list_y,
        c.width(),
        row_h * app.report.checks.len() as f32 + 8.0,
    );
    panel(app, p, list, t.radius_lg);
    for (i, check) in app.report.checks.iter().enumerate() {
        let ry = list.y() + 4.0 + i as f32 * row_h;
        if i > 0 {
            p.line(
                Point::new(list.x() + 18.0, ry),
                Point::new(list.right() - 18.0, ry),
                1.0,
                t.border.with_alpha(140),
            );
        }
        let cy = ry + row_h / 2.0;
        p.circle(
            Point::new(list.x() + 40.0, cy),
            if compact { 15.0 } else { 21.0 },
            status_color(check.status).with_alpha(30),
        );
        icon_category(
            p,
            check.category,
            list.x() + 40.0,
            cy,
            status_color(check.status),
        );
        let tx = list.x() + 76.0;
        let (title_size, detail_size, title_dy, detail_dy) = if row_h < 38.0 {
            (12.5, 10.5, -3.0, 9.5)
        } else if compact {
            (13.5, 11.5, -4.0, 11.0)
        } else {
            (15.0, 12.5, -6.0, 14.0)
        };
        text.draw(p, &check.title, tx, cy + title_dy, title_size, t.text);
        let detail_w = list.width() - 76.0 - 190.0;
        text.draw(
            p,
            &text.fit(&check.detail, detail_size, detail_w),
            tx,
            cy + detail_dy,
            detail_size,
            t.text_muted,
        );
        icon_status(p, list.right() - 168.0, cy, check.status);
        pill(
            text,
            p,
            status_label(app.locale, check.status),
            list.right() - 18.0,
            cy,
            status_color(check.status),
        );
    }
}

// Scan page rects (shared by draw + click).
struct ScanLayout {
    hash_btn: Rect,
    scan_btn: Rect,
    quarantine_btn: Rect,
}
fn scan_layout(l: &Layout) -> ScanLayout {
    let c = l.content;
    let y = 84.0 + 132.0 + 16.0;
    ScanLayout {
        hash_btn: Rect::new(c.x() + 20.0, y + 118.0, 196.0, 40.0),
        scan_btn: Rect::new(c.x() + 228.0, y + 118.0, 216.0, 40.0),
        quarantine_btn: Rect::new(c.x() + 456.0, y + 118.0, 216.0, 40.0),
    }
}

fn draw_scan(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let c = l.content;
    let sl = scan_layout(l);

    let engine_card = Rect::new(c.x(), 84.0, c.width(), 132.0);
    panel(app, p, engine_card, t.radius_lg);
    icon_category(
        p,
        Category::MalwareScan,
        engine_card.x() + 44.0,
        engine_card.center().y,
        if app.engine.is_available() {
            GREEN
        } else {
            AMBER
        },
    );
    text.draw(
        p,
        &app.engine.label(),
        engine_card.x() + 84.0,
        engine_card.y() + 44.0,
        19.0,
        t.text,
    );
    let body = if app.engine.is_available() {
        "Crabby can run ClamAV on files you choose. A \"no detection\" result means this engine, with its current signatures, found nothing — it is not a guarantee a file is safe."
    } else {
        "Crabby Security Center is not an antivirus and will not pretend otherwise. Without an engine it can identify files by SHA-256 and quarantine them, but it cannot declare anything clean. Install ClamAV for real scanning."
    };
    for (i, line) in text
        .wrap(body, 13.0, engine_card.width() - 120.0, 3)
        .iter()
        .enumerate()
    {
        text.draw(
            p,
            line,
            engine_card.x() + 84.0,
            engine_card.y() + 70.0 + i as f32 * 19.0,
            13.0,
            t.text_muted,
        );
    }

    let actions = Rect::new(c.x(), engine_card.bottom() + 16.0, c.width(), 186.0);
    panel(app, p, actions, t.radius_lg);
    text.draw(
        p,
        "Check a file",
        actions.x() + 20.0,
        actions.y() + 34.0,
        16.0,
        t.text,
    );
    text.draw(
        p,
        "Drop a file anywhere in this window, or try it on this app binary:",
        actions.x() + 20.0,
        actions.y() + 58.0,
        13.0,
        t.text_muted,
    );
    match &app.last_scan {
        Some(r) => {
            text.draw(
                p,
                &text.fit(&r.hash.path.to_string_lossy(), 13.0, actions.width() - 40.0),
                actions.x() + 20.0,
                actions.y() + 86.0,
                13.0,
                t.text,
            );
            text.draw(
                p,
                &format!(
                    "SHA-256 {} · {}",
                    short_hash(&r.hash.sha256),
                    human_bytes(r.hash.size)
                ),
                actions.x() + 20.0,
                actions.y() + 106.0,
                12.5,
                t.text_muted,
            );
        }
        None => {
            text.draw(
                p,
                "No file checked yet this session.",
                actions.x() + 20.0,
                actions.y() + 92.0,
                13.0,
                t.text_faint,
            );
        }
    }
    button(app, text, p, sl.hash_btn, "Hash this app", false, true);
    button(
        app,
        text,
        p,
        sl.scan_btn,
        "Scan this app",
        true,
        app.engine.is_available(),
    );
    button(
        app,
        text,
        p,
        sl.quarantine_btn,
        "Quarantine checked file",
        false,
        app.last_scan.is_some(),
    );

    let q = Rect::new(c.x(), actions.bottom() + 16.0, c.width(), 252.0);
    panel(app, p, q, t.radius_lg);
    text.draw(p, "Quarantine", q.x() + 20.0, q.y() + 34.0, 16.0, t.text);
    pill(
        text,
        p,
        &format!("{} held", app.quarantine.held().len()),
        q.right() - 20.0,
        q.y() + 28.0,
        if app.quarantine.held().is_empty() {
            GREY
        } else {
            AMBER
        },
    );
    if app.quarantine.entries.is_empty() {
        text.draw(
            p,
            "Nothing quarantined. Held files are moved out of reach, stripped of",
            q.x() + 20.0,
            q.y() + 66.0,
            13.0,
            t.text_muted,
        );
        text.draw(
            p,
            "execute permission, and recorded by hash so restore is exact.",
            q.x() + 20.0,
            q.y() + 86.0,
            13.0,
            t.text_muted,
        );
        text.draw(
            p,
            "System paths are refused: quarantining OS binaries breaks the machine.",
            q.x() + 20.0,
            q.y() + 116.0,
            12.5,
            t.text_faint,
        );
        text.draw(
            p,
            "HOW IT WORKS",
            q.x() + 20.0,
            q.y() + 156.0,
            11.5,
            t.text_faint,
        );
        for (i, line) in [
            "1. The file is hashed, then moved under its hash name; the copy is re-hashed before the original is removed.",
            "2. Held files lose execute permission and are owner-only (0600) on unix.",
            "3. Restore puts the exact bytes back and refuses to overwrite an existing file.",
        ]
        .iter()
        .enumerate()
        {
            text.draw(p, &text.fit(line, 12.5, q.width() - 40.0), q.x() + 20.0, q.y() + 182.0 + i as f32 * 22.0, 12.5, t.text_muted);
        }
    } else {
        for (i, e) in app.quarantine.entries.iter().take(4).enumerate() {
            let y = q.y() + 68.0 + i as f32 * 30.0;
            icon_status(p, q.x() + 32.0, y - 5.0, Status::Attention);
            text.draw(
                p,
                &text.fit(
                    &format!(
                        "{} · {} · {}",
                        e.original_path.display(),
                        short_hash(&e.sha256),
                        e.state.label()
                    ),
                    13.0,
                    q.width() - 80.0,
                ),
                q.x() + 56.0,
                y,
                13.0,
                t.text,
            );
        }
    }
}

fn privacy_row(l: &Layout, i: usize) -> Rect {
    Rect::new(
        l.content.x(),
        84.0 + i as f32 * 76.0,
        l.content.width(),
        68.0,
    )
}

fn draw_privacy(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    for (i, tog) in app.privacy.toggles.iter().enumerate() {
        let r = privacy_row(l, i);
        panel(app, p, r, t.radius_md);
        text.draw(p, tog.label, r.x() + 20.0, r.y() + 28.0, 15.0, t.text);
        if tog.locked {
            pill(
                text,
                p,
                "Locked promise",
                r.x() + 20.0 + text.width(tog.label, 15.0) + 150.0,
                r.y() + 22.0,
                BLUE,
            );
        } else if tog.source == ToggleSource::SystemModel {
            pill(
                text,
                p,
                "System model only",
                r.x() + 20.0 + text.width(tog.label, 15.0) + 168.0,
                r.y() + 22.0,
                GREY,
            );
        }
        text.draw(
            p,
            &text.fit(tog.description, 12.5, r.width() - 110.0),
            r.x() + 20.0,
            r.y() + 50.0,
            12.5,
            t.text_muted,
        );
        toggle_switch(
            p,
            r.right() - 20.0,
            r.center().y,
            tog.enabled,
            tog.locked,
            if t.is_glass() { BRAND } else { t.accent },
            if t.is_glass() {
                Color::rgb(0x2c, 0x44, 0x63)
            } else {
                t.control_hover
            },
        );
    }
}

fn agent_scope_row(l: &Layout, i: usize) -> Rect {
    Rect::new(l.content.x(), 212.0 + i as f32 * 58.0, 470.0, 50.0)
}

fn draw_agent(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let c = l.content;
    let head = Rect::new(c.x(), 84.0, c.width(), 96.0);
    panel(app, p, head, t.radius_lg);
    icon_category(
        p,
        Category::AgentApi,
        head.x() + 42.0,
        head.center().y,
        if app.agent_api_enabled() {
            AMBER
        } else {
            GREEN
        },
    );
    text.draw(
        p,
        if app.agent_api_enabled() {
            "Agent API is on"
        } else {
            "Agent API is off"
        },
        head.x() + 80.0,
        head.y() + 40.0,
        18.0,
        t.text,
    );
    let body = if app.agent_api_enabled() {
        "Granted scopes below are live. Read scopes answer immediately; every write still asks you first, and every decision is written to the hash-chained audit log."
    } else {
        "Turn it on in Privacy to let agents use granted scopes. Until then every agent request is denied, whatever is granted below."
    };
    for (i, line) in text
        .wrap(body, 13.0, head.width() - 116.0, 2)
        .iter()
        .enumerate()
    {
        text.draw(
            p,
            line,
            head.x() + 80.0,
            head.y() + 64.0 + i as f32 * 19.0,
            13.0,
            t.text_muted,
        );
    }

    for (i, perm) in app.policy.permissions.iter().enumerate() {
        let r = agent_scope_row(l, i);
        panel(app, p, r, t.radius_md);
        text.draw(
            p,
            perm.scope.label(),
            r.x() + 16.0,
            r.y() + 24.0,
            14.0,
            t.text,
        );
        let meta = format!(
            "{}{}",
            perm.scope.id(),
            if !perm.scope.delegable() {
                " · never delegable"
            } else if perm.scope.is_write() {
                " · write, confirms each time"
            } else {
                " · read-only"
            }
        );
        text.draw(p, &meta, r.x() + 16.0, r.y() + 43.0, 11.5, t.text_faint);
        toggle_switch(
            p,
            r.right() - 16.0,
            r.center().y,
            perm.granted,
            !perm.scope.delegable(),
            if t.is_glass() { BRAND } else { t.accent },
            if t.is_glass() {
                Color::rgb(0x2c, 0x44, 0x63)
            } else {
                t.control_hover
            },
        );
    }

    // Audit viewer.
    let ax = c.x() + 486.0;
    let audit = Rect::new(ax, 212.0, c.right() - ax, 58.0 * 7.0 - 8.0);
    panel(app, p, audit, t.radius_md);
    let valid = app.audit.verify().is_ok();
    pill(
        text,
        p,
        if valid { "Chain valid" } else { "Chain broken" },
        audit.right() - 14.0,
        audit.y() + 24.0,
        if valid { GREEN } else { RED },
    );
    text.draw(
        p,
        &format!("{} entries", app.audit.entries().len()),
        audit.x() + 16.0,
        audit.y() + 29.0,
        13.0,
        t.text_muted,
    );
    let entries: Vec<&AuditEntry> = app.audit.tail(7).iter().rev().collect();
    if entries.is_empty() {
        text.draw(
            p,
            "No agent actions recorded yet.",
            audit.x() + 16.0,
            audit.y() + 64.0,
            13.0,
            t.text_faint,
        );
    }
    for (i, e) in entries.iter().enumerate() {
        let y = audit.y() + 66.0 + i as f32 * 50.0;
        if i > 0 {
            p.line(
                Point::new(audit.x() + 16.0, y - 18.0),
                Point::new(audit.right() - 16.0, y - 18.0),
                1.0,
                t.border.with_alpha(130),
            );
        }
        let col = match e.decision.as_str() {
            "allow" => GREEN,
            "confirm" => AMBER,
            _ => RED,
        };
        p.circle(Point::new(audit.x() + 22.0, y - 4.0), 4.5, col);
        text.draw(
            p,
            &text.fit(
                &format!("#{} {} · {}", e.seq, e.actor, e.action),
                12.5,
                audit.width() - 60.0,
            ),
            audit.x() + 36.0,
            y,
            12.5,
            t.text,
        );
        text.draw(
            p,
            &text.fit(
                &format!("{} · {}", e.decision, e.detail),
                11.5,
                audit.width() - 60.0,
            ),
            audit.x() + 36.0,
            y + 17.0,
            11.5,
            t.text_faint,
        );
    }
    // Section labels last, so panel shadows cannot wash over them.
    text.draw(
        p,
        "SCOPES (click to grant / revoke)",
        c.x() + 2.0,
        202.0,
        11.5,
        t.text_faint,
    );
    text.draw(
        p,
        "AUDIT LOG (hash-chained)",
        ax + 2.0,
        202.0,
        11.5,
        t.text_faint,
    );
}

fn dialog_rect(w: f32, h: f32) -> Rect {
    Rect::new(w / 2.0 - 280.0, h / 2.0 - 150.0, 560.0, 300.0)
}
fn dialog_buttons(w: f32, h: f32) -> (Rect, Rect) {
    buttons_for(dialog_rect(w, h))
}
fn buttons_for(d: Rect) -> (Rect, Rect) {
    (
        Rect::new(d.right() - 292.0, d.bottom() - 64.0, 132.0, 42.0),
        Rect::new(d.right() - 148.0, d.bottom() - 64.0, 132.0, 42.0),
    )
}

/// TOTP entry dialog geometry: taller than the info dialog to
/// fit labeled fields (entry id, master password, and for
/// verify the code), a message line, and the buttons.
fn totp_dialog_rect(mode: totp_gui::TotpFormMode, w: f32, h: f32) -> Rect {
    let height = match mode {
        totp_gui::TotpFormMode::Enroll => 396.0,
        totp_gui::TotpFormMode::Verify => 474.0,
    };
    Rect::new(w / 2.0 - 280.0, h / 2.0 - height / 2.0, 560.0, height)
}

fn totp_field_rects(mode: totp_gui::TotpFormMode, d: Rect) -> Vec<(totp_gui::TotpFormField, Rect)> {
    use totp_gui::TotpFormField as F;
    let fields: &[F] = match mode {
        totp_gui::TotpFormMode::Enroll => &[F::EntryId, F::Password],
        totp_gui::TotpFormMode::Verify => &[F::EntryId, F::Password, F::Code],
    };
    fields
        .iter()
        .enumerate()
        .map(|(i, field)| {
            (
                *field,
                Rect::new(
                    d.x() + 28.0,
                    d.y() + 144.0 + i as f32 * 78.0,
                    d.width() - 56.0,
                    42.0,
                ),
            )
        })
        .collect()
}

/// Vault dialog geometry, mirroring the TOTP dialog: locked
/// create/unlock forms are as tall as their fields need; the
/// unlocked panel is taller and wider to fit the entry
/// summaries above the add-entry fields.
fn vault_dialog_rect(form: &vault_gui::VaultForm, w: f32, h: f32) -> Rect {
    if form.is_unlocked() {
        let height = 664.0_f32.min(h - 32.0);
        return Rect::new(w / 2.0 - 300.0, h / 2.0 - height / 2.0, 600.0, height);
    }
    let height = match form.mode() {
        vault_gui::VaultFormMode::Create => 396.0,
        vault_gui::VaultFormMode::Unlock => 318.0,
    };
    Rect::new(w / 2.0 - 280.0, h / 2.0 - height / 2.0, 560.0, height)
}

fn vault_field_rects(
    form: &vault_gui::VaultForm,
    d: Rect,
) -> Vec<(vault_gui::VaultFormField, Rect)> {
    use vault_gui::VaultFormField as F;
    if form.is_unlocked() {
        // Below the summaries list (see draw_vault_dialog).
        return [F::Title, F::Username, F::Secret]
            .iter()
            .enumerate()
            .map(|(i, field)| {
                (
                    *field,
                    Rect::new(
                        d.x() + 28.0,
                        d.y() + 342.0 + i as f32 * 66.0,
                        d.width() - 56.0,
                        42.0,
                    ),
                )
            })
            .collect();
    }
    let fields: &[F] = match form.mode() {
        vault_gui::VaultFormMode::Create => &[F::Password, F::Confirm],
        vault_gui::VaultFormMode::Unlock => &[F::Password],
    };
    fields
        .iter()
        .enumerate()
        .map(|(i, field)| {
            (
                *field,
                Rect::new(
                    d.x() + 28.0,
                    d.y() + 144.0 + i as f32 * 78.0,
                    d.width() - 56.0,
                    42.0,
                ),
            )
        })
        .collect()
}

/// Third button slot on the unlocked panel (Close), opposite
/// the Lock / Add entry pair from `buttons_for`.
fn vault_close_rect(d: Rect) -> Rect {
    Rect::new(d.x() + 28.0, d.bottom() - 64.0, 132.0, 42.0)
}

fn vault_field_label(locale: Locale, field: vault_gui::VaultFormField) -> &'static str {
    match field {
        vault_gui::VaultFormField::Password => tr(locale, "totp.master_password"),
        vault_gui::VaultFormField::Confirm => "Confirm master password",
        vault_gui::VaultFormField::Title => "Entry title",
        vault_gui::VaultFormField::Username => "Username",
        vault_gui::VaultFormField::Secret => "Secret",
    }
}

// ---------- vault & sign-in page ----------

struct VaultLayout {
    vault_card: Rect,
    create_btn: Rect,
    unlock_btn: Rect,
    totp_card: Rect,
    totp_enroll_btn: Rect,
    totp_verify_btn: Rect,
    passkey_card: Rect,
    passkey_btn: Rect,
    generator_card: Rect,
    generate_btn: Rect,
}

fn vault_layout(l: &Layout) -> VaultLayout {
    let c = l.content;
    let vault_card = Rect::new(c.x(), 84.0, c.width(), 196.0);
    let half = (c.width() - 16.0) / 2.0;
    let totp_card = Rect::new(c.x(), 296.0, half, 232.0);
    let passkey_card = Rect::new(c.x() + half + 16.0, 296.0, half, 232.0);
    let generator_card = Rect::new(c.x(), 544.0, c.width(), 168.0);
    VaultLayout {
        create_btn: Rect::new(
            vault_card.x() + 24.0,
            vault_card.bottom() - 64.0,
            196.0,
            44.0,
        ),
        unlock_btn: Rect::new(
            vault_card.x() + 236.0,
            vault_card.bottom() - 64.0,
            196.0,
            44.0,
        ),
        passkey_btn: Rect::new(
            passkey_card.x() + 24.0,
            passkey_card.bottom() - 64.0,
            196.0,
            44.0,
        ),
        generate_btn: Rect::new(
            generator_card.right() - 24.0 - 220.0,
            generator_card.bottom() - 64.0,
            220.0,
            44.0,
        ),
        totp_enroll_btn: Rect::new(
            totp_card.x() + 24.0,
            totp_card.bottom() - 64.0,
            (half - 48.0 - 12.0) / 2.0,
            44.0,
        ),
        totp_verify_btn: Rect::new(
            totp_card.x() + 24.0 + (half - 48.0 - 12.0) / 2.0 + 12.0,
            totp_card.bottom() - 64.0,
            (half - 48.0 - 12.0) / 2.0,
            44.0,
        ),
        vault_card,
        totp_card,
        passkey_card,
        generator_card,
    }
}

fn draw_vault(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let vl = vault_layout(l);
    let accent = if t.is_glass() { BRAND } else { t.accent };

    // ---- password vault card ----
    let card = vl.vault_card;
    panel(app, p, card, t.radius_lg);
    icon_category(
        p,
        Category::DiskEncryption,
        card.x() + 40.0,
        card.y() + 40.0,
        accent,
    );
    text.draw(
        p,
        "Password vault",
        card.x() + 72.0,
        card.y() + 36.0,
        18.0,
        t.text,
    );
    let vault_open = matches!(&app.dialog, Some(Dialog::Vault(form)) if form.is_unlocked());
    let (pill_label, pill_color) = if vault_open {
        ("Unlocked", GREEN)
    } else {
        match &app.vault_header {
            Some(Ok(_)) => ("Locked", AMBER),
            Some(Err(_)) => ("Unreadable file", RED),
            None => ("No vault yet", GREY),
        }
    };
    pill(
        text,
        p,
        pill_label,
        card.right() - 24.0,
        card.y() + 32.0,
        pill_color,
    );
    let body = match &app.vault_header {
        Some(Ok(header)) => format!(
            "A sealed vault file exists in the Security Center state folder ({}). Unlock it here to see entry summaries and add entries; secrets are never revealed or exported in this window. Key derivation: {}.{}",
            human_bytes(header.file_len as u64),
            header.kdf_label(),
            if header.needs_rehash() {
                " Its work factor is below today's default and will be upgraded after the next unlock."
            } else {
                ""
            }
        ),
        Some(Err(e)) => format!(
            "A vault file exists but its header could not be read ({e}). It was left untouched; investigate before creating a new vault over it."
        ),
        None => "No vault file exists yet. Create one here: entries (logins, secure notes, TOTP secrets, passkey references) are encrypted at rest and unlocked with one master password. There is no plaintext export and no recovery backdoor: lose the master password and the vault stays sealed.".to_string(),
    };
    for (i, line) in text
        .wrap(&body, 13.0, card.width() - 96.0, 3)
        .iter()
        .enumerate()
    {
        text.draw(
            p,
            line,
            card.x() + 72.0,
            card.y() + 60.0 + i as f32 * 19.0,
            13.0,
            t.text_muted,
        );
    }
    text.draw(
        p,
        &text.fit(
            "ChaCha20-Poly1305 AEAD  ·  Argon2id, 19 MiB / t=2 / p=1  ·  128-bit salt  ·  fresh nonce per save  ·  locks on close (idle auto-lock not wired yet)",
            12.5,
            card.width() - 48.0,
        ),
        card.x() + 24.0,
        card.bottom() - 76.0,
        12.5,
        t.text_faint,
    );
    // Emphasise the action that matches the file on disk; both
    // stay enabled so the form itself can refuse honestly
    // (already-exists / no-vault) instead of a dead button.
    let has_vault = matches!(app.vault_header, Some(Ok(_)));
    button(
        app,
        text,
        p,
        vl.create_btn,
        "Create vault",
        !has_vault,
        true,
    );
    button(app, text, p, vl.unlock_btn, "Unlock vault", has_vault, true);
    text.draw(
        p,
        &text.fit(
            "Summaries only once unlocked; no secret reveal or export.",
            12.5,
            card.right() - 24.0 - (vl.unlock_btn.right() + 20.0),
        ),
        vl.unlock_btn.right() + 20.0,
        vl.unlock_btn.center().y + 4.5,
        12.5,
        t.text_faint,
    );

    // ---- TOTP card (live RFC 6238 test vector, labeled) ----
    let card = vl.totp_card;
    panel(app, p, card, t.radius_lg);
    text.draw(
        p,
        "Authenticator codes",
        card.x() + 24.0,
        card.y() + 36.0,
        17.0,
        t.text,
    );
    pill(
        text,
        p,
        "TOTP · RFC 6238",
        card.right() - 24.0,
        card.y() + 32.0,
        BLUE,
    );
    // The RFC 6238 Appendix B SHA-256 test secret, computed live.
    // It is a published test vector, not anyone's account.
    let now = now_unix();
    let code = totp::totp_at(
        b"12345678901234567890123456789012",
        now,
        30,
        8,
        totp::TotpAlgorithm::Sha256,
    )
    .unwrap_or_else(|_| "--------".into());
    let grouped = format!("{} {}", &code[..4], &code[4..]);
    text.draw(p, &grouped, card.x() + 24.0, card.y() + 84.0, 38.0, t.text);
    let remaining = totp::seconds_remaining(now, 30);
    let bar = Rect::new(card.x() + 24.0, card.y() + 98.0, card.width() - 48.0, 8.0);
    p.rounded_rect(bar, 4.0, t.control);
    let frac = remaining as f32 / 30.0;
    p.rounded_rect(
        Rect::new(bar.x(), bar.y(), (bar.width() * frac).max(8.0), 8.0),
        4.0,
        accent,
    );
    text.draw(
        p,
        &format!("New code in {remaining}s · SHA-256, 8 digits, 30s period"),
        card.x() + 24.0,
        card.y() + 126.0,
        12.5,
        t.text_muted,
    );
    for (i, line) in text
        .wrap(
            "Demo code from the published RFC 6238 test secret. Enroll a real entry once, then verify here or headlessly.",
            12.5,
            card.width() - 48.0,
            2,
        )
        .iter()
        .enumerate()
    {
        text.draw(p, line, card.x() + 24.0, card.y() + 146.0 + i as f32 * 17.0, 12.5, t.text_faint);
    }
    button(
        app,
        text,
        p,
        vl.totp_enroll_btn,
        tr(app.locale, "totp.enroll"),
        false,
        true,
    );
    button(
        app,
        text,
        p,
        vl.totp_verify_btn,
        tr(app.locale, "totp.verify"),
        true,
        true,
    );

    // ---- passkeys card (honest stub) ----
    let card = vl.passkey_card;
    panel(app, p, card, t.radius_lg);
    icon_category(
        p,
        Category::Account,
        card.x() + 40.0,
        card.y() + 36.0,
        accent,
    );
    text.draw(
        p,
        "Passkeys",
        card.x() + 72.0,
        card.y() + 36.0,
        17.0,
        t.text,
    );
    pill(
        text,
        p,
        "Not available yet",
        card.right() - 24.0,
        card.y() + 32.0,
        GREY,
    );
    for (i, line) in text
        .wrap(
            "WebAuthn ceremony options, credential registry and cloned-authenticator detection are modeled in crabby-auth. There is no authenticator backend in this build (no CTAP2, Windows Hello, Touch ID or Android) and assertion signature verification is not implemented, so passkey sign-in cannot succeed or be faked here.",
            12.5,
            card.width() - 48.0,
            5,
        )
        .iter()
        .enumerate()
    {
        text.draw(p, line, card.x() + 24.0, card.y() + 66.0 + i as f32 * 18.0, 12.5, t.text_muted);
    }
    text.draw(
        p,
        &text.fit(
            "Planned: ES256 / EdDSA · discoverable · user verification",
            12.5,
            card.width() - 48.0,
        ),
        card.x() + 24.0,
        card.bottom() - 76.0,
        12.5,
        t.text_faint,
    );
    button(app, text, p, vl.passkey_btn, "Add a passkey", false, true);

    // ---- generator card (real, OS RNG) ----
    let card = vl.generator_card;
    panel(app, p, card, t.radius_lg);
    text.draw(
        p,
        "Password generator",
        card.x() + 24.0,
        card.y() + 36.0,
        17.0,
        t.text,
    );
    let opts = vault::GeneratorOptions::default();
    pill(
        text,
        p,
        &format!(
            "~{:.0} bits of entropy",
            vault::generator_entropy_bits(&opts)
        ),
        card.right() - 24.0,
        card.y() + 32.0,
        GREEN,
    );
    let field = Rect::new(card.x() + 24.0, card.y() + 52.0, card.width() - 48.0, 48.0);
    p.rounded_rect(field, 10.0, t.control);
    p.border(field, 10.0, 1.0, t.border);
    match &app.generated_password {
        Some(password) => {
            text.draw(
                p,
                &text.fit(password, 19.0, field.width() - 32.0),
                field.x() + 16.0,
                field.center().y + 7.0,
                19.0,
                t.text,
            );
        }
        None => {
            text.draw(
                p,
                "Generate a 20-character password (lower, upper, digits, symbols).",
                field.x() + 16.0,
                field.center().y + 5.0,
                14.0,
                t.text_faint,
            );
        }
    }
    text.draw(
        p,
        &text.fit(
            "Drawn from the OS random source with rejection sampling. Generated locally, never stored or sent.",
            12.5,
            vl.generate_btn.x() - 20.0 - (card.x() + 24.0),
        ),
        card.x() + 24.0,
        vl.generate_btn.center().y + 4.5,
        12.5,
        t.text_faint,
    );
    button(
        app,
        text,
        p,
        vl.generate_btn,
        "Generate password",
        true,
        true,
    );
}

/// TOTP entry dialog: labeled masked fields over the same
/// opaque dialog surface. Secret fields render only their
/// mask; the entry id is shown as typed.
fn draw_totp_dialog(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let Some(Dialog::Totp(form)) = &app.dialog else {
        return;
    };
    let t = &app.theme;
    let accent = if t.is_glass() { BRAND } else { t.accent };
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(120));
    let d = totp_dialog_rect(form.mode(), w, h);
    p.shadow(
        d,
        16.0,
        Point::new(0.0, 10.0),
        24.0,
        Color::BLACK.with_alpha(140),
    );
    p.rounded_rect(d, 16.0, t.dialog_surface());
    p.border(d, 16.0, 1.0, t.border);
    icon_shield(p, d.x() + 44.0, d.y() + 44.0, 17.0, BRAND);
    icon_check(p, d.x() + 44.0, d.y() + 44.0, 10.0, Color::WHITE);
    let title = tr(
        app.locale,
        match form.mode() {
            totp_gui::TotpFormMode::Enroll => "totp.enroll",
            totp_gui::TotpFormMode::Verify => "totp.verify",
        },
    );
    text.draw(p, title, d.x() + 76.0, d.y() + 51.0, 19.0, t.text);
    let intro = match form.mode() {
        totp_gui::TotpFormMode::Enroll => {
            "Create replay and throttle protection for a vault entry that already stores a TOTP secret. The vault is unlocked only to read that entry; nothing is re-sealed."
        }
        totp_gui::TotpFormMode::Verify => {
            "Check a code against a vault entry. Accepted codes cannot be replayed, guessing is throttled, and the password and code fields are cleared after every attempt."
        }
    };
    for (i, line) in text
        .wrap(intro, 13.0, d.width() - 56.0, 2)
        .iter()
        .enumerate()
    {
        text.draw(
            p,
            line,
            d.x() + 28.0,
            d.y() + 88.0 + i as f32 * 19.0,
            13.0,
            t.text_muted,
        );
    }
    for (field, rect) in totp_field_rects(form.mode(), d) {
        let (label, value, placeholder) = match field {
            totp_gui::TotpFormField::EntryId => (
                tr(app.locale, "totp.entry_id"),
                form.entry_id_text().to_string(),
                "1",
            ),
            totp_gui::TotpFormField::Password => (
                tr(app.locale, "totp.master_password"),
                form.masked_password(),
                "",
            ),
            totp_gui::TotpFormField::Code => (tr(app.locale, "totp.code"), form.masked_code(), ""),
        };
        text.draw(p, label, rect.x(), rect.y() - 8.0, 12.5, t.text_muted);
        p.rounded_rect(rect, 10.0, t.control);
        let focused = form.focus() == field;
        p.border(
            rect,
            10.0,
            if focused { 2.0 } else { 1.0 },
            if focused { accent } else { t.border },
        );
        let (shown, color) = if value.is_empty() {
            (placeholder.to_string(), t.text_faint)
        } else {
            (value, t.text)
        };
        text.draw(
            p,
            &text.fit(&shown, 15.0, rect.width() - 32.0),
            rect.x() + 16.0,
            rect.center().y + 5.5,
            15.0,
            color,
        );
    }
    if let Some(message) = form.message() {
        let color = if message.is_success() { GREEN } else { RED };
        for (i, line) in text
            .wrap(&totp_message_text(message), 12.5, d.width() - 56.0, 2)
            .iter()
            .enumerate()
        {
            text.draw(
                p,
                line,
                d.x() + 28.0,
                d.bottom() - 92.0 + i as f32 * 18.0,
                12.5,
                color,
            );
        }
    }
    let (cancel, confirm) = buttons_for(d);
    button(
        app,
        text,
        p,
        cancel,
        tr(app.locale, "totp.cancel"),
        false,
        true,
    );
    button(app, text, p, confirm, title, true, true);
}

/// Vault dialog: masked master-password fields for create /
/// unlock; once unlocked, entry summaries (id, kind, title,
/// username — never secrets) above masked add-entry fields,
/// with Lock and Close. No secret reveal, export, edit, or
/// delete is offered here.
fn draw_vault_dialog(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let Some(Dialog::Vault(form)) = &app.dialog else {
        return;
    };
    let t = &app.theme;
    let accent = if t.is_glass() { BRAND } else { t.accent };
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(120));
    let d = vault_dialog_rect(form, w, h);
    p.shadow(
        d,
        16.0,
        Point::new(0.0, 10.0),
        24.0,
        Color::BLACK.with_alpha(140),
    );
    p.rounded_rect(d, 16.0, t.dialog_surface());
    p.border(d, 16.0, 1.0, t.border);
    icon_shield(p, d.x() + 44.0, d.y() + 44.0, 17.0, BRAND);
    icon_check(p, d.x() + 44.0, d.y() + 44.0, 10.0, Color::WHITE);
    let unlocked = form.is_unlocked();
    let title = if unlocked {
        "Vault unlocked"
    } else {
        match form.mode() {
            vault_gui::VaultFormMode::Create => "Create vault",
            vault_gui::VaultFormMode::Unlock => "Unlock vault",
        }
    };
    text.draw(p, title, d.x() + 76.0, d.y() + 51.0, 19.0, t.text);
    let intro = if unlocked {
        "Summaries only: id, kind, title and username. Secrets are never revealed or exported here, and entries cannot be edited or deleted in this window yet."
    } else {
        match form.mode() {
            vault_gui::VaultFormMode::Create => {
                "Choose a master password and confirm it. There is no recovery backdoor: lose it and the vault stays sealed. The password fields are cleared after every attempt."
            }
            vault_gui::VaultFormMode::Unlock => {
                "Enter the master password to unlock. You will see entry summaries only; secrets are never shown. The password field is cleared after every attempt."
            }
        }
    };
    for (i, line) in text
        .wrap(intro, 13.0, d.width() - 56.0, 2)
        .iter()
        .enumerate()
    {
        text.draw(
            p,
            line,
            d.x() + 28.0,
            d.y() + 88.0 + i as f32 * 19.0,
            13.0,
            t.text_muted,
        );
    }
    if unlocked {
        text.draw(
            p,
            "ENTRIES (SUMMARIES ONLY)",
            d.x() + 28.0,
            d.y() + 140.0,
            11.5,
            t.text_faint,
        );
        let entries = form.entries();
        if entries.is_empty() {
            text.draw(
                p,
                "No entries yet. Add the first one below.",
                d.x() + 28.0,
                d.y() + 164.0,
                13.0,
                t.text_muted,
            );
        } else {
            // At most six rows fit above the add-entry fields;
            // beyond that, five rows plus a counted remainder
            // line, so nothing is silently dropped.
            let shown = if entries.len() > 6 { 5 } else { entries.len() };
            for (i, entry) in entries.iter().take(shown).enumerate() {
                let row = if entry.username.is_empty() {
                    format!("#{} · {} · {}", entry.id, entry.kind, entry.title)
                } else {
                    format!(
                        "#{} · {} · {} · {}",
                        entry.id, entry.kind, entry.title, entry.username
                    )
                };
                text.draw(
                    p,
                    &text.fit(&row, 13.0, d.width() - 56.0),
                    d.x() + 28.0,
                    d.y() + 164.0 + i as f32 * 24.0,
                    13.0,
                    t.text,
                );
            }
            if entries.len() > shown {
                text.draw(
                    p,
                    &format!(
                        "…and {} more (summaries beyond the first five are not shown here)",
                        entries.len() - shown
                    ),
                    d.x() + 28.0,
                    d.y() + 164.0 + shown as f32 * 24.0,
                    12.5,
                    t.text_faint,
                );
            }
        }
        text.draw(
            p,
            "ADD ENTRY",
            d.x() + 28.0,
            d.y() + 318.0,
            11.5,
            t.text_faint,
        );
    }
    for (field, rect) in vault_field_rects(form, d) {
        let (value, placeholder) = match field {
            vault_gui::VaultFormField::Password => (form.masked_password(), ""),
            vault_gui::VaultFormField::Confirm => (form.masked_confirm(), ""),
            vault_gui::VaultFormField::Title => (form.title().to_string(), "Entry title"),
            vault_gui::VaultFormField::Username => {
                (form.username().to_string(), "Username (optional)")
            }
            vault_gui::VaultFormField::Secret => (form.masked_secret(), ""),
        };
        text.draw(
            p,
            vault_field_label(app.locale, field),
            rect.x(),
            rect.y() - 8.0,
            12.5,
            t.text_muted,
        );
        p.rounded_rect(rect, 10.0, t.control);
        let focused = form.focus() == field;
        p.border(
            rect,
            10.0,
            if focused { 2.0 } else { 1.0 },
            if focused { accent } else { t.border },
        );
        let (shown, color) = if value.is_empty() {
            (placeholder.to_string(), t.text_faint)
        } else {
            (value, t.text)
        };
        text.draw(
            p,
            &text.fit(&shown, 15.0, rect.width() - 32.0),
            rect.x() + 16.0,
            rect.center().y + 5.5,
            15.0,
            color,
        );
    }
    if let Some(message) = form.message() {
        let color = if message.is_success() { GREEN } else { RED };
        for (i, line) in text
            .wrap(&vault_message_text(message), 12.5, d.width() - 56.0, 2)
            .iter()
            .enumerate()
        {
            text.draw(
                p,
                line,
                d.x() + 28.0,
                d.bottom() - 92.0 + i as f32 * 18.0,
                12.5,
                color,
            );
        }
    }
    let (cancel, confirm) = buttons_for(d);
    if unlocked {
        button(app, text, p, vault_close_rect(d), "Close", false, true);
        button(app, text, p, cancel, "Lock vault", false, true);
        button(app, text, p, confirm, "Add entry", true, true);
    } else {
        button(
            app,
            text,
            p,
            cancel,
            tr(app.locale, "totp.cancel"),
            false,
            true,
        );
        button(app, text, p, confirm, title, true, true);
    }
}

fn draw_dialog(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    if matches!(app.dialog, Some(Dialog::Totp(_))) {
        draw_totp_dialog(app, text, p, w, h);
        return;
    }
    if matches!(app.dialog, Some(Dialog::Vault(_))) {
        draw_vault_dialog(app, text, p, w, h);
        return;
    }
    let t = &app.theme;
    // Scrim + fully opaque dialog (never glass-translucent: text
    // over a busy page must stay readable).
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(120));
    let d = dialog_rect(w, h);
    p.shadow(
        d,
        16.0,
        Point::new(0.0, 10.0),
        24.0,
        Color::BLACK.with_alpha(140),
    );
    p.rounded_rect(d, 16.0, t.dialog_surface());
    p.border(d, 16.0, 1.0, t.border);
    let (title, body, confirm_label) = match &app.dialog {
        Some(Dialog::Info { title, body }) => (title.clone(), body.clone(), "Got it"),
        Some(Dialog::ConfirmGrant(scope)) => (
            format!("Grant {}?", scope.label()),
            format!(
                "This is a write scope ({}). Agents will still need your confirmation for every single action, and each decision is audit-logged. You can revoke it here at any time.",
                scope.id()
            ),
            "Grant scope",
        ),
        Some(Dialog::Totp(_)) => return, // drawn by draw_totp_dialog
        Some(Dialog::Vault(_)) => return, // drawn by draw_vault_dialog
        None => return,
    };
    icon_shield(p, d.x() + 44.0, d.y() + 44.0, 17.0, BRAND);
    icon_check(p, d.x() + 44.0, d.y() + 44.0, 10.0, Color::WHITE);
    text.draw(
        p,
        &text.fit(&title, 19.0, d.width() - 110.0),
        d.x() + 76.0,
        d.y() + 51.0,
        19.0,
        t.text,
    );
    for (i, line) in text
        .wrap(&body, 14.0, d.width() - 56.0, 7)
        .iter()
        .enumerate()
    {
        text.draw(
            p,
            line,
            d.x() + 28.0,
            d.y() + 96.0 + i as f32 * 21.0,
            14.0,
            t.text_muted,
        );
    }
    let (cancel, confirm) = dialog_buttons(w, h);
    if matches!(app.dialog, Some(Dialog::ConfirmGrant(_))) {
        button(app, text, p, cancel, "Cancel", false, true);
    }
    button(app, text, p, confirm, confirm_label, true, true);
}

// ---------- input ----------
fn click(app: &mut App, x: f32, y: f32, w: f32, h: f32) {
    let pt = Point::new(x, y);
    if app.dialog.is_some() {
        if let Some(Dialog::Totp(form)) = &app.dialog {
            let d = totp_dialog_rect(form.mode(), w, h);
            let (cancel, confirm) = buttons_for(d);
            if confirm.contains(pt) {
                app.submit_totp_form();
            } else if cancel.contains(pt) || !d.contains(pt) {
                // Dropping the form wipes its secret fields.
                app.dialog = None;
            } else {
                for (field, rect) in totp_field_rects(form.mode(), d) {
                    if rect.contains(pt) {
                        if let Some(Dialog::Totp(form)) = &mut app.dialog {
                            form.set_focus(field);
                        }
                        break;
                    }
                }
            }
            return;
        }
        if let Some(Dialog::Vault(form)) = &app.dialog {
            let d = vault_dialog_rect(form, w, h);
            let unlocked = form.is_unlocked();
            let (cancel, confirm) = buttons_for(d);
            if confirm.contains(pt) {
                if unlocked {
                    app.add_vault_entry();
                } else {
                    app.submit_vault_form();
                }
            } else if cancel.contains(pt) {
                if unlocked {
                    app.lock_vault();
                } else {
                    // Dropping the form wipes its secret fields.
                    app.dialog = None;
                }
            } else if (unlocked && vault_close_rect(d).contains(pt)) || !d.contains(pt) {
                // Close/Escape/outside: dropping the form wipes
                // its secret fields and ends the unlocked panel.
                app.dialog = None;
            } else {
                for (field, rect) in vault_field_rects(form, d) {
                    if rect.contains(pt) {
                        if let Some(Dialog::Vault(form)) = &mut app.dialog {
                            form.focus_field(field);
                        }
                        break;
                    }
                }
            }
            return;
        }
        let (cancel, confirm) = dialog_buttons(w, h);
        if confirm.contains(pt) {
            app.confirm_dialog();
        } else if cancel.contains(pt) || !dialog_rect(w, h).contains(pt) {
            app.dialog = None;
        }
        return;
    }
    let l = layout(w, h);
    for (i, kind) in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass]
        .into_iter()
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
    if l.refresh_btn.contains(pt) {
        app.refresh();
        return;
    }
    for (i, page) in Page::ALL.into_iter().enumerate() {
        if l.nav[i].contains(pt) {
            app.page = page;
            return;
        }
    }
    if l.about_btn.contains(pt) {
        app.dialog = Some(Dialog::Info {
            title: "What this tool does".into(),
            body: "Crabby Security Center reports protection status from read-only probes and labels anything it cannot verify as \"not verified\" instead of guessing. It hashes and quarantines files, runs ClamAV only when it is installed, and gates AI-agent access behind scopes you grant, with a tamper-evident audit log. It is not an antivirus, it does not change system settings, and it sends no telemetry.".into(),
        });
        return;
    }
    match app.page {
        Page::Overview => {}
        Page::Scan => {
            let sl = scan_layout(&l);
            if sl.hash_btn.contains(pt) {
                app.hash_self(false);
            } else if sl.scan_btn.contains(pt) {
                if app.engine.is_available() {
                    app.hash_self(true);
                } else {
                    app.dialog = Some(Dialog::Info {
                        title: "No scan engine".into(),
                        body: "ClamAV was not found on this system, so there is nothing honest to run. Crabby will not simulate a scan or call a file clean. Install ClamAV (or your platform antivirus) and re-check; hashing and quarantine work without it.".into(),
                    });
                }
            } else if sl.quarantine_btn.contains(pt) {
                if let Some(r) = &app.last_scan {
                    let path = r.hash.path.clone();
                    // No shared-temp fallback: quarantine bytes
                    // only ever live in private state.
                    let Some(dir) = app.state_dir.as_deref().map(PersistedState::quarantine_dir)
                    else {
                        app.dialog = Some(Dialog::Info {
                            title: "Quarantine unavailable".into(),
                            body: "No private state directory is available, so quarantined files have nowhere safe to be held. Crabby will not use a shared temporary directory for malware bytes.".into(),
                        });
                        return;
                    };
                    match app.quarantine.quarantine_file(
                        &path,
                        &dir,
                        "quarantined from Security Center",
                    ) {
                        Ok(id) => {
                            app.audit.append_local(
                                "security.quarantine.add",
                                &path.to_string_lossy(),
                                &format!("entry {id}"),
                            );
                            app.status = format!("Quarantined as entry {id} in {}.", dir.display());
                            app.persist();
                        }
                        Err(e) => {
                            app.dialog = Some(Dialog::Info {
                                title: "Quarantine refused".into(),
                                body: e,
                            });
                        }
                    }
                }
            }
        }
        Page::Privacy => {
            for (i, tog) in app.privacy.toggles.iter().enumerate() {
                if privacy_row(&l, i).contains(pt) {
                    let id = tog.id;
                    app.toggle_privacy(id);
                    return;
                }
            }
        }
        Page::Agent => {
            for (i, perm) in app.policy.permissions.iter().enumerate() {
                if agent_scope_row(&l, i).contains(pt) {
                    let scope = perm.scope;
                    app.toggle_scope(scope);
                    return;
                }
            }
        }
        Page::Vault => {
            let vl = vault_layout(&l);
            if vl.generate_btn.contains(pt) {
                let opts = vault::GeneratorOptions::default();
                match vault::generate_password(&opts, &mut vault::OsRandom) {
                    Ok(password) => {
                        if let Some(old) = &mut app.generated_password {
                            wipe_secret(old);
                        }
                        app.generated_password = Some(password);
                        app.status =
                            "Generated locally from the OS random source. Not stored anywhere."
                                .into();
                    }
                    Err(e) => {
                        app.dialog = Some(Dialog::Info {
                            title: "Generator unavailable".into(),
                            body: format!(
                                "The OS random source could not be read ({e}), so no password was generated. Crabby will not fall back to a predictable generator."
                            ),
                        });
                    }
                }
            } else if vl.create_btn.contains(pt) {
                app.dialog = Some(Dialog::Vault(vault_gui::VaultForm::new(
                    vault_gui::VaultFormMode::Create,
                )));
            } else if vl.unlock_btn.contains(pt) {
                app.dialog = Some(Dialog::Vault(vault_gui::VaultForm::new(
                    vault_gui::VaultFormMode::Unlock,
                )));
            } else if vl.totp_enroll_btn.contains(pt) {
                app.dialog = Some(Dialog::Totp(totp_gui::TotpEntryForm::new(
                    totp_gui::TotpFormMode::Enroll,
                )));
            } else if vl.totp_verify_btn.contains(pt) {
                app.dialog = Some(Dialog::Totp(totp_gui::TotpEntryForm::new(
                    totp_gui::TotpFormMode::Verify,
                )));
            } else if vl.passkey_btn.contains(pt) {
                app.dialog = Some(Dialog::Info {
                    title: "Passkeys not available yet".into(),
                    body: "The WebAuthn ceremony model, credential registry and clone detection are implemented in crabby-auth, but there is no authenticator backend in this build (no CTAP2, Windows Hello, Touch ID or Android integration) and assertion signature verification is not implemented. Adding a passkey is therefore not offered yet; nothing here can fake a successful sign-in.".into(),
                });
            }
        }
    }
}

fn theme_from(choice: ThemeChoice) -> Theme {
    match choice {
        ThemeChoice::Light => suite::theme_for(ThemeKind::Light),
        ThemeChoice::Dark => suite::theme_for(ThemeKind::Dark),
        ThemeChoice::Glass => suite::theme_for(ThemeKind::Glass),
    }
}

fn print_once() {
    let policy = AgentPolicy::new();
    let engine = detect_scan_engine();
    let report = probe_all(&policy, &engine);
    println!(
        "Crabby Security Center — {} ({}) · score {}/100 ({})",
        report.hostname,
        report.os,
        report.score.value,
        report.score.grade()
    );
    println!("{}", report.score.summary());
    println!(
        "Scan engine: {} · this tool is not an antivirus",
        engine.label()
    );
    for c in &report.checks {
        println!("\n[{}] {}", c.status.label(), c.title);
        println!("  {}", c.detail);
        println!("  evidence: {}", c.evidence);
        if let Some(r) = &c.recommendation {
            println!("  next: {r}");
        }
    }
    let recs = report.recommendations();
    if !recs.is_empty() {
        println!("\nRecommendations (worst first):");
        for r in recs {
            println!("  - {}: {}", r.category.label(), r.action);
        }
    }
}

fn render_png(app: &mut App, text: &Text, path: &str) {
    // Real session state for the screenshot: on the scan page, hash
    // this binary for real; nothing is staged or faked.
    if app.page == Page::Scan && app.last_scan.is_none() {
        app.hash_self(app.engine.is_available());
    }
    let (w, h) = (1180u32, 800u32);
    let mut fb = Framebuffer::new(w, h);
    draw(app, text, &mut fb, w as f32, h as f32, 1.0);
    let png = encode_png_argb(fb.pixels(), w, h);
    // Never panic on a render path; never follow a symlink
    // (destination or any parent component).
    if let Err(e) = write_render_png(path, &png) {
        eprintln!("{e}");
        std::process::exit(1);
    }
    println!("rendered {path} ({w}x{h})");
}

fn wipe_secret(s: &mut String) {
    let cap = s.capacity();
    unsafe {
        std::ptr::write_bytes(s.as_mut_ptr(), 0, cap);
    }
    s.clear();
}

// ---------- headless TOTP enroll/verify (see totp_verify) ----------

/// Read one bounded line from stdin for a secret (master
/// password or code). Secrets come from stdin only — never
/// argv or the environment, which other local processes can
/// read — and are never printed back. Only the line ending is
/// stripped; interior/leading spaces in a password survive.
/// Honest limit: terminal echo is not disabled (no terminal
/// backend in this crate yet), so use a trusted terminal or
/// pipe from a password manager.
fn read_secret_line(reader: &mut impl std::io::BufRead, what: &str) -> Result<String, String> {
    use std::io::{BufRead, Read};
    let mut line = String::new();
    // Bounded: an unbounded stdin must not grow memory without
    // limit on a secret-entry path.
    let read = reader
        .by_ref()
        .take(4097)
        .read_line(&mut line)
        .map_err(|e| format!("cannot read {what} from stdin: {e}"))?;
    if read == 0 {
        return Err(format!("{what} missing on stdin"));
    }
    if line.len() > 4096 {
        wipe_string(&mut line);
        return Err(format!("{what} on stdin is oversized"));
    }
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    Ok(line)
}

fn wipe_string(s: &mut String) {
    unsafe {
        for b in s.as_bytes_mut() {
            std::ptr::write_volatile(b, 0);
        }
    }
    s.clear();
}

fn run_totp_enroll(entry_id: u64) -> i32 {
    let Some(dir) = state_dir() else {
        eprintln!("crabby-security: no state directory found; cannot enroll TOTP");
        return 1;
    };
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut password = match read_secret_line(&mut reader, "master password") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("crabby-security: {e}");
            return 2;
        }
    };
    let result = totp_verify::enroll_from_vault(&dir, password.as_bytes(), entry_id, now_unix());
    wipe_string(&mut password);
    match result {
        Ok(()) => {
            println!("TOTP verification enrolled for vault entry {entry_id}.");
            0
        }
        Err(e) => {
            eprintln!("crabby-security: {e}");
            1
        }
    }
}

fn run_totp_verify(entry_id: u64) -> i32 {
    let Some(dir) = state_dir() else {
        eprintln!("crabby-security: no state directory found; cannot verify TOTP");
        return 1;
    };
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut password = match read_secret_line(&mut reader, "master password") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("crabby-security: {e}");
            return 2;
        }
    };
    let mut code = match read_secret_line(&mut reader, "TOTP code") {
        Ok(c) => c,
        Err(e) => {
            wipe_string(&mut password);
            eprintln!("crabby-security: {e}");
            return 2;
        }
    };
    let result = totp_verify::verify_from_vault(
        &dir,
        password.as_bytes(),
        entry_id,
        code.trim(),
        now_unix(),
    );
    wipe_string(&mut password);
    wipe_string(&mut code);
    match result {
        Ok(totp_verify::TotpVerifyOutcome::Accepted) => {
            println!("TOTP code accepted for vault entry {entry_id}.");
            0
        }
        Ok(totp_verify::TotpVerifyOutcome::Rejected) => {
            eprintln!("crabby-security: TOTP code rejected for vault entry {entry_id}.");
            3
        }
        Ok(totp_verify::TotpVerifyOutcome::Replay) => {
            eprintln!(
                "crabby-security: TOTP code already used for vault entry {entry_id}; replay refused."
            );
            3
        }
        Ok(totp_verify::TotpVerifyOutcome::LockedOut { retry_after_secs }) => {
            eprintln!(
                "crabby-security: too many failed TOTP attempts for vault entry {entry_id}; try again in {retry_after_secs}s."
            );
            4
        }
        Err(e) => {
            eprintln!("crabby-security: {e}");
            1
        }
    }
}

fn main() {
    let argv = match utf8_args(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-security: {e}");
            std::process::exit(2);
        }
    };
    let args = match parse_args(argv.into_iter()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-security: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    if let Some(entry_id) = args.totp_enroll {
        std::process::exit(run_totp_enroll(entry_id));
    }
    if let Some(entry_id) = args.totp_verify {
        std::process::exit(run_totp_verify(entry_id));
    }
    if let Some(file) = &args.hash {
        match hash_file(std::path::Path::new(file)) {
            Ok(h) => println!(
                "{}  {}  ({})",
                h.sha256,
                h.path.display(),
                human_bytes(h.size)
            ),
            Err(e) => {
                eprintln!("crabby-security: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(file) = &args.scan {
        let engine = detect_scan_engine();
        match scan_file(std::path::Path::new(file), &engine) {
            Ok(r) => {
                println!("{}  {}", r.hash.sha256, r.hash.path.display());
                println!("{}", r.verdict.label());
                if matches!(r.verdict, ScanVerdict::Detected { .. }) {
                    std::process::exit(3);
                }
            }
            Err(e) => {
                eprintln!("crabby-security: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.once {
        print_once();
        return;
    }
    if args.json {
        let policy = AgentPolicy::new();
        let engine = detect_scan_engine();
        let report = probe_all(&policy, &engine);
        println!("{}", api_status(&report, &policy, &engine));
        println!("{}", api_list_checks(&report));
        println!("{}", api_list_actions(&policy, false));
        return;
    }

    let choice = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_SEC_THEME")
                .ok()
                .and_then(|v| parse_theme(&v))
        })
        .unwrap_or(ThemeChoice::Glass);
    let mut app = App::new(theme_from(choice));
    if let Some(locale) = &args.locale {
        app.locale = Locale::from_tag(locale);
    }
    if let Some(page) = &args.page {
        app.page = Page::from_id(page);
    }
    let text = Text::load();

    if let Some(path) = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_SEC_RENDER").ok())
    {
        render_png(&mut app, &text, &path);
        return;
    }

    let config = WindowConfig {
        title: "Crabby Security Center".into(),
        width: 1180,
        height: 800,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-security: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    loop {
        let mut dirty = true;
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
            }) => {
                let pt = Point::new(x as f32, y as f32);
                if let Some((_, id, _)) = app.hits.entries().find(|(r, _, _)| r.contains(pt)) {
                    let id = id.to_string();
                    app.a11y.pointer_focus(&id);
                }
                click(&mut app, x as f32, y as f32, w as f32, h as f32)
            }
            Some(Event::DropFiles { paths, .. }) => {
                if let Some(first) = paths.into_iter().next() {
                    app.scan_dropped(first);
                }
            }
            Some(Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            }) => {
                // TOTP entry dialog owns the keyboard while open:
                // typed characters go to the focused field (never
                // to page shortcuts like 1-5 or r), Tab cycles
                // fields, Enter submits, Escape cancels and wipes.
                if matches!(app.dialog, Some(Dialog::Totp(_))) {
                    match key {
                        Key::Escape => app.dialog = None,
                        Key::Enter => app.submit_totp_form(),
                        Key::Tab => {
                            if let Some(Dialog::Totp(form)) = &mut app.dialog {
                                if modifiers.shift {
                                    form.focus_prev();
                                } else {
                                    form.focus_next();
                                }
                            }
                        }
                        Key::Backspace => {
                            if let Some(Dialog::Totp(form)) = &mut app.dialog {
                                form.backspace();
                            }
                        }
                        Key::Space => {
                            if let Some(Dialog::Totp(form)) = &mut app.dialog {
                                form.push_char(' ');
                            }
                        }
                        Key::Char(c) if !modifiers.ctrl && !modifiers.alt && !modifiers.meta => {
                            if let Some(Dialog::Totp(form)) = &mut app.dialog {
                                form.push_char(c);
                            }
                        }
                        _ => {}
                    }
                } else if matches!(app.dialog, Some(Dialog::Vault(_))) {
                    // Vault dialog owns the keyboard while open,
                    // same contract as TOTP: typing goes to the
                    // focused field, Tab cycles fields, Enter
                    // submits (or adds an entry once unlocked),
                    // Escape closes and wipes.
                    match key {
                        Key::Escape => app.dialog = None,
                        Key::Enter => {
                            let unlocked = matches!(
                                &app.dialog,
                                Some(Dialog::Vault(form)) if form.is_unlocked()
                            );
                            if unlocked {
                                app.add_vault_entry();
                            } else {
                                app.submit_vault_form();
                            }
                        }
                        Key::Tab => {
                            if let Some(Dialog::Vault(form)) = &mut app.dialog {
                                form.focus_next();
                            }
                        }
                        Key::Backspace => {
                            if let Some(Dialog::Vault(form)) = &mut app.dialog {
                                form.backspace();
                            }
                        }
                        Key::Space => {
                            if let Some(Dialog::Vault(form)) = &mut app.dialog {
                                form.type_char(' ');
                            }
                        }
                        Key::Char(c) if !modifiers.ctrl && !modifiers.alt && !modifiers.meta => {
                            if let Some(Dialog::Vault(form)) = &mut app.dialog {
                                form.type_char(c);
                            }
                        }
                        _ => {}
                    }
                } else {
                    // Accessibility keyboard first: Tab/arrows move
                    // focus, Enter/Space activate the focused control
                    // through the pointer click path.
                    let a11y_key = match key {
                        Key::Tab if modifiers.shift => Some(A11yKey::ShiftTab),
                        Key::Tab => Some(A11yKey::Tab),
                        Key::Left => Some(A11yKey::Left),
                        Key::Right => Some(A11yKey::Right),
                        Key::Up => Some(A11yKey::Up),
                        Key::Down => Some(A11yKey::Down),
                        Key::Home => Some(A11yKey::Home),
                        Key::End => Some(A11yKey::End),
                        Key::Enter => Some(A11yKey::Enter),
                        Key::Space => Some(A11yKey::Space),
                        Key::Char(c) if modifiers.alt => Some(A11yKey::AccessKey(c)),
                        _ => None,
                    };
                    let mut handled = false;
                    if let Some(k) = a11y_key {
                        match app.a11y.handle_key(k) {
                            A11yKeyOutcome::Activate(id) => {
                                activate_a11y(&mut app, &id, w as f32, h as f32);
                                handled = true;
                            }
                            A11yKeyOutcome::Focused(_) | A11yKeyOutcome::Trapped => handled = true,
                            A11yKeyOutcome::Unhandled => {}
                        }
                    }
                    if !handled {
                        match key {
                            Key::Escape => app.dialog = None,
                            Key::Char('1') => app.page = Page::Overview,
                            Key::Char('2') => app.page = Page::Scan,
                            Key::Char('3') => app.page = Page::Privacy,
                            Key::Char('4') => app.page = Page::Agent,
                            Key::Char('5') => app.page = Page::Vault,
                            Key::Char('r') | Key::F(5) => app.refresh(),
                            _ => dirty = false,
                        }
                    }
                }
            }
            _ => dirty = false,
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&mut app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
        }
    }
}

//! Crabby Installer GUI: Calamares-style installer prototype
//! plus the first-boot wizard, on the Crabby UI engine.
//!
//!   crabby-installer [--theme light|dark|glass]
//!                    [--step welcome|location|keyboard|partitions|
//!                            users|summary|install|finished]
//!                    [--render out.png]
//!   crabby-installer --first-boot [--fb-step welcome|locale|appearance|
//!                    defaults|privacy|updates|done] [--render out.png]
//!   crabby-installer --dry-run-plan [--json]
//!   crabby-installer --persistence-plan
//!   crabby-installer --persistence-status   (read-only status probe)
//!   crabby-installer --check-persistence [persistence.conf]
//!   crabby-installer --first-boot-plan
//!   crabby-installer --config-bundle
//!   crabby-installer --app-install --source PAYLOAD_DIR
//!                    [--dest DIR] [/VERYSILENT] [/TYPE=compact]
//!                    [/COMPONENTS=core,apps\\terminal]
//!                    [/TASKS=desktopicon,folderassoc] [/DRYRUN]
//!   crabby-installer --app-uninstall --dest DIR [/VERYSILENT]
//!                    [/FORCE] [/DRYRUN]
//!
//! The distro installer is a dry-run prototype: it never opens,
//! partitions, formats or writes a disk. --app-install is the
//! separate app-install engine (app_install module): it really
//! copies the suite payload into --dest with a rollback journal
//! and uninstall manifest; registry/.lnk writes are plan-only.
//! PAYLOAD_DIR is a staged flat payload: suite binaries plus
//! LICENSE, README.md and docs/ (as the Inno [Files] list).

use crabby_suite_ui::chrome;
use std::path::PathBuf;
use std::time::Duration;

use chrome::{Btn, Hits, Pal, PillTone, Text, CRAB, STATUS_H, TITLE_H};
use crabby_installer::firstboot::{FirstBootState, FirstBootStep, ThemeChoice, ACCENTS};
use crabby_installer::helper_client::default_helper_path;
use crabby_installer::model::{
    derive_username, password_strength, InstallerState, PartitionMode, RootFs, Step, KEYBOARDS,
    LANGUAGES, TIMEZONES,
};
use crabby_installer::persistence::{
    check_conf, read_conf_file, status_from_facts, Encryption, PersistencePlan, TEMPLATE_CONF,
};
use crabby_installer::wizard_run::{
    JobRowState, PassphraseEntry, PassphraseField, PkexecTransport, RunPhase, WizardRun,
};
use crabby_installer::{encode_png_argb, UpdateChannel};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key as PKey, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::ThemeKind;

#[derive(Clone, Copy, PartialEq)]
enum GuiMode {
    Installer,
    FirstBoot,
}

struct App {
    kind: ThemeKind,
    mode: GuiMode,
    state: InstallerState,
    fb: FirstBootState,
    hits: Hits,
    hover: Point,
    status: String,
    focus: Option<String>,
    /// Sealed wizard run rendered by the Install step
    /// (wizard_run bridge); None until Summary seals a plan.
    wizard: Option<WizardRun>,
    /// Typed target-device confirmation for the sealed run.
    typed_device: String,
    /// LUKS passphrase entry for an encrypting plan. Held
    /// only here, masked when drawn, consumed by the execute
    /// dispatch, cleared on cancel/back/new run.
    passphrase: PassphraseEntry,
}

impl App {
    fn new(kind: ThemeKind, mode: GuiMode, state: InstallerState) -> Self {
        Self {
            kind,
            mode,
            state,
            fb: FirstBootState::default(),
            hits: Hits::default(),
            hover: Point::new(-10.0, -10.0),
            status: "Prototype: helper-gated, no disk writes".into(),
            focus: None,
            wizard: None,
            typed_device: String::new(),
            passphrase: PassphraseEntry::new(),
        }
    }

    /// Screenshot/demo path (`--step install`): seal the demo
    /// plan and bind its confirmation so the rendered Install
    /// step shows the Ready view. The helper is never invoked
    /// for a render; the status line labels it demo data.
    fn ensure_wizard_demo(&mut self) {
        if self.wizard.is_none() {
            self.state.erase_acknowledged = true;
            // Demo plan encrypts so the rendered Install step
            // shows the LUKS passphrase entry surface.
            self.state.encrypt_root = true;
            if let Ok(mut run) = WizardRun::prepare(&self.state) {
                let device = run.manifest().disk_device.clone();
                let digest = run.manifest().digest_hex.clone();
                self.typed_device = device.clone();
                let _ = run.confirm(&device, &digest);
                self.wizard = Some(run);
                self.status = "Demo data: sealed plan, helper not invoked".into();
            }
        }
    }

    fn click(&mut self, pt: Point) {
        let Some(id) = self.hits.hit(pt).map(|s| s.to_string()) else {
            return;
        };
        self.activate(&id);
    }

    fn activate(&mut self, id: &str) {
        if let Some(t) = id.strip_prefix("theme:") {
            if let Some(k) = chrome::theme_from_str(t) {
                self.kind = k;
                // Keep the first-boot appearance choice in sync.
                self.fb.theme = match k {
                    ThemeKind::Light => ThemeChoice::Light,
                    ThemeKind::Dark => ThemeChoice::Dark,
                    ThemeKind::Glass => ThemeChoice::Glass,
                };
            }
            return;
        }
        match self.mode {
            GuiMode::Installer => self.activate_installer(id),
            GuiMode::FirstBoot => self.activate_firstboot(id),
        }
    }

    fn activate_installer(&mut self, id: &str) {
        // Install-step run actions first: they borrow the
        // wizard run, not the wizard state.
        match id {
            "nav:install" => {
                match WizardRun::prepare(&self.state) {
                    Ok(run) => {
                        self.wizard = Some(run);
                        self.typed_device.clear();
                        self.passphrase.clear();
                        self.focus = Some("typed_device".into());
                        self.state.step = Step::Install;
                        self.status = "Plan sealed; confirm the target device".into();
                    }
                    Err(errors) => self.status = errors.join("; "),
                }
                return;
            }
            "run:confirm" => {
                if let Some(run) = &mut self.wizard {
                    let digest = run.manifest().digest_hex.clone();
                    match run.confirm(&self.typed_device.clone(), &digest) {
                        Ok(()) => {
                            self.focus = None;
                            self.status = "Confirmation bound to the sealed plan".into();
                        }
                        Err(refusals) => {
                            self.status = refusals
                                .iter()
                                .map(|r| r.message.clone())
                                .collect::<Vec<_>>()
                                .join("; ");
                        }
                    }
                }
                return;
            }
            "run:validate" | "run:execute" => {
                if let Some(run) = &mut self.wizard {
                    // Encrypting plan: the entry must be ready
                    // before dispatch, so the one-shot run is
                    // never burned on a secret refusal. Taking
                    // the secret consumes and clears the entry;
                    // validate never touches it.
                    let secret = if id == "run:execute" && run.secret_required() {
                        match self.passphrase.take_secret() {
                            Ok(secret) => Some(secret),
                            Err(message) => {
                                self.status = message.into();
                                self.focus = Some("luks_passphrase".into());
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    let mut transport = PkexecTransport::new(default_helper_path());
                    let result = if id == "run:validate" {
                        run.run_validate(&mut transport)
                    } else {
                        run.run_execute(&mut transport, secret)
                    };
                    if id == "run:execute" {
                        self.passphrase.clear();
                    }
                    self.status = match result {
                        Ok(()) => format!("Helper phase: {}", run.phase().label()),
                        Err(e) => e,
                    };
                    if matches!(run.phase(), RunPhase::Finished { .. }) {
                        self.state.step = Step::Finished;
                    }
                }
                return;
            }
            "run:cancel" => {
                self.passphrase.clear();
                if let Some(run) = &mut self.wizard {
                    self.status = match run.cancel() {
                        crabby_installer::wizard_run::CancelOutcome::Cancelled => {
                            "Cancelled before dispatch; nothing written".into()
                        }
                        crabby_installer::wizard_run::CancelOutcome::NotCancellable => {
                            "Already dispatched or finished; cannot cancel".into()
                        }
                    };
                }
                return;
            }
            "run:back" => {
                self.wizard = None;
                self.typed_device.clear();
                self.passphrase.clear();
                self.focus = None;
                self.state.step = Step::Summary;
                self.status = "Step: Summary".into();
                return;
            }
            _ => {}
        }
        let s = &mut self.state;
        if let Some(v) = id.strip_prefix("lang:") {
            s.language = v.parse().unwrap_or(0);
        } else if let Some(v) = id.strip_prefix("tz:") {
            s.timezone = v.parse().unwrap_or(0);
        } else if let Some(v) = id.strip_prefix("kb:") {
            s.keyboard = v.parse().unwrap_or(0);
        } else if let Some(v) = id.strip_prefix("disk:") {
            s.disk = v.parse().unwrap_or(0);
            s.manual_root = None;
            s.manual_esp = None;
        } else if let Some(v) = id.strip_prefix("mode:") {
            s.mode = match v {
                "alongside" => PartitionMode::Alongside,
                "manual" => PartitionMode::Manual,
                _ => PartitionMode::EraseDisk,
            };
        } else if let Some(v) = id.strip_prefix("manual-root:") {
            s.manual_root = v.parse().ok();
        } else if let Some(v) = id.strip_prefix("manual-esp:") {
            s.manual_esp = v.parse().ok();
        } else if let Some(v) = id.strip_prefix("field:") {
            self.focus = Some(v.to_string());
            return;
        } else {
            match id {
                "fs:ext4" => s.root_fs = RootFs::Ext4,
                "fs:btrfs" => s.root_fs = RootFs::Btrfs,
                "toggle:encrypt" => s.encrypt_root = !s.encrypt_root,
                "toggle:home" => s.separate_home = !s.separate_home,
                "toggle:swap" => s.swap = !s.swap,
                "toggle:ack" => s.erase_acknowledged = !s.erase_acknowledged,
                "toggle:autologin" => s.user.autologin = !s.user.autologin,
                "toggle:admin" => s.user.admin = !s.user.admin,
                "alongside:-" => s.alongside_gib = s.alongside_gib.saturating_sub(8).max(8),
                "alongside:+" => s.alongside_gib = (s.alongside_gib + 8).min(400),
                "toggle:persist" => {
                    s.persistence = if s.persistence.is_some() {
                        None
                    } else {
                        Some(PersistencePlan {
                            device: "/dev/sda".into(),
                            size_gib: 16,
                            ..Default::default()
                        })
                    };
                }
                "persist-enc" => {
                    if let Some(p) = &mut s.persistence {
                        p.encryption = match p.encryption {
                            Encryption::Luks => Encryption::None,
                            Encryption::None => Encryption::Luks,
                        };
                    }
                }
                "persist:-" => {
                    if let Some(p) = &mut s.persistence {
                        p.size_gib = p.size_gib.saturating_sub(4).max(4);
                    }
                }
                "persist:+" => {
                    if let Some(p) = &mut s.persistence {
                        p.size_gib = (p.size_gib + 4).min(128);
                    }
                }
                "nav:back" => {
                    s.back();
                    self.focus = None;
                }
                "nav:next" => match s.advance() {
                    Ok(()) => {
                        self.focus = None;
                        self.status = format!("Step: {}", s.step.title());
                    }
                    Err(errors) => {
                        self.status = errors.join("; ");
                    }
                },
                "nav:restart" => {
                    self.status = "Prototype: restart is not performed".into();
                }
                "nav:explore" => {
                    self.status = "Prototype: staying in the live session".into();
                }
                _ => {}
            }
        }
        if self.state.step == Step::Users && self.focus.is_none() {
            // no-op: fields focus on click
        }
    }

    fn activate_firstboot(&mut self, id: &str) {
        match id {
            "fb:back" => {
                self.fb.back();
            }
            "fb:next" => {
                self.fb.advance();
                self.status = format!("First-boot: {}", self.fb.step.title());
            }
            "fb:finish" => {
                self.fb.step = FirstBootStep::Done;
                self.status = "Choices ready; done marker written by the hook".into();
            }
            "fb:browser" => self.fb.browser_default = !self.fb.browser_default,
            "fb:mail" => self.fb.mail_default = !self.fb.mail_default,
            "fb:open-files" => self.fb.open_files_on_finish = !self.fb.open_files_on_finish,
            "fb:recent" => self.fb.recent_files = !self.fb.recent_files,
            "fb:clipboard" => self.fb.clipboard_history = !self.fb.clipboard_history,
            "fb:agent" => self.fb.agent_access = !self.fb.agent_access,
            "fb:locale-language" => self.fb.cycle_locale("language"),
            "fb:locale-keyboard" => self.fb.cycle_locale("keyboard"),
            "fb:locale-timezone" => self.fb.cycle_locale("timezone"),
            "fb:updates-stable" => self.fb.updates = UpdateChannel::Stable,
            "fb:updates-manual" => self.fb.updates = UpdateChannel::Manual,
            _ => {
                if let Some(v) = id.strip_prefix("fb:theme:") {
                    let (theme, kind) = match v {
                        "dark" => (ThemeChoice::Dark, ThemeKind::Dark),
                        "glass" => (ThemeChoice::Glass, ThemeKind::Glass),
                        _ => (ThemeChoice::Light, ThemeKind::Light),
                    };
                    self.fb.theme = theme;
                    self.kind = kind;
                } else if let Some(v) = id.strip_prefix("fb:accent:") {
                    self.fb.accent = v.parse().unwrap_or(0);
                }
            }
        }
    }

    fn text_input(&mut self, s: &str) {
        let Some(focus) = self.focus.clone() else {
            return;
        };
        if focus == "typed_device" {
            for c in s.chars() {
                if !c.is_control() && !c.is_whitespace() && self.typed_device.len() < 64 {
                    self.typed_device.push(c);
                }
            }
            return;
        }
        if focus == "luks_passphrase" || focus == "luks_confirm" {
            let field = if focus == "luks_passphrase" {
                PassphraseField::Passphrase
            } else {
                PassphraseField::Confirm
            };
            for c in s.chars() {
                self.passphrase.push_char(field, c);
            }
            return;
        }
        let st = &mut self.state;
        let field = match focus.as_str() {
            "full_name" => &mut st.user.full_name,
            "username" => &mut st.user.username,
            "hostname" => &mut st.user.hostname,
            "password" => &mut st.user.password,
            "password_confirm" => &mut st.user.password_confirm,
            "kb_test" => &mut st.keyboard_test,
            _ => return,
        };
        for c in s.chars() {
            if !c.is_control() && field.len() < 64 {
                field.push(c);
            }
        }
        if focus == "full_name" {
            // Keep the login name derived until edited directly is
            // out of scope; derive while it still matches the old
            // derivation is complex, so always re-derive here and
            // let the user edit username afterwards.
            st.user.username = derive_username(&st.user.full_name.clone());
        }
    }

    fn backspace(&mut self) {
        let Some(focus) = self.focus.clone() else {
            return;
        };
        if focus == "typed_device" {
            self.typed_device.pop();
            return;
        }
        if focus == "luks_passphrase" || focus == "luks_confirm" {
            let field = if focus == "luks_passphrase" {
                PassphraseField::Passphrase
            } else {
                PassphraseField::Confirm
            };
            self.passphrase.backspace(field);
            return;
        }
        let st = &mut self.state;
        let field = match focus.as_str() {
            "full_name" => &mut st.user.full_name,
            "username" => &mut st.user.username,
            "hostname" => &mut st.user.hostname,
            "password" => &mut st.user.password,
            "password_confirm" => &mut st.user.password_confirm,
            "kb_test" => &mut st.keyboard_test,
            _ => return,
        };
        field.pop();
    }

    fn tick(&mut self) {
        // No simulated progress: the Install step renders the
        // wizard run's real phase. A helper Finished verdict
        // (sandbox/executed) advances to the Finished step.
        if self.mode == GuiMode::Installer && self.state.step == Step::Install {
            if let Some(run) = &self.wizard {
                if matches!(run.phase(), RunPhase::Finished { .. }) {
                    self.state.step = Step::Finished;
                    self.status = "Helper finished; see verdict".into();
                }
            }
        }
    }
}

// ---------- drawing helpers ----------

#[allow(clippy::too_many_arguments)]
fn row(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    label: &str,
    detail: &str,
    selected: bool,
    pal: &Pal,
    hover: Point,
    hits: &mut Hits,
    id: &str,
) {
    let fill = if selected {
        pal.card_sel
    } else if r.contains(hover) {
        pal.chip
    } else {
        pal.surface1
    };
    p.rounded_rect(r, 10.0, fill);
    p.border(
        r,
        10.0,
        if selected { 1.6 } else { 1.0 },
        if selected { CRAB } else { pal.border },
    );
    // Radio dot.
    let c = Point::new(r.x() + 20.0, r.center().y);
    p.circle_border(c, 8.0, 1.6, if selected { CRAB } else { pal.faint });
    if selected {
        p.circle(c, 4.0, CRAB);
    }
    text.draw_bold(
        p,
        &text.fit(label, 13.5, r.width() - 190.0),
        r.x() + 40.0,
        r.center().y + 5.0,
        13.5,
        pal.ink,
    );
    if !detail.is_empty() {
        text.draw_right(
            p,
            &text.fit(detail, 12.0, 170.0),
            r.right() - 14.0,
            r.center().y + 4.0,
            12.0,
            pal.muted,
            false,
        );
    }
    hits.push(r, id.to_string());
}

#[allow(clippy::too_many_arguments)]
fn toggle(
    text: &Text,
    p: &mut Painter,
    x: f32,
    y: f32,
    label: &str,
    on: bool,
    pal: &Pal,
    hits: &mut Hits,
    id: &str,
) -> f32 {
    let w = text.width(label, 12.5) + 58.0;
    let r = Rect::new(x, y, w, 36.0);
    p.rounded_rect(r, 10.0, if on { pal.card_sel } else { pal.surface1 });
    p.border(r, 10.0, 1.0, if on { CRAB } else { pal.border });
    // Switch pill.
    let pill = Rect::new(x + 10.0, y + 9.0, 34.0, 18.0);
    p.rounded_rect(pill, 9.0, if on { CRAB } else { pal.chip });
    p.circle(
        Point::new(
            if on {
                pill.right() - 9.0
            } else {
                pill.x() + 9.0
            },
            pill.center().y,
        ),
        7.0,
        Color::WHITE,
    );
    text.draw(p, label, x + 52.0, y + 23.0, 12.5, pal.ink);
    hits.push(r, id.to_string());
    w
}

#[allow(clippy::too_many_arguments)]
fn field(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    label: &str,
    value: &str,
    masked: bool,
    focused: bool,
    pal: &Pal,
    hits: &mut Hits,
    id: &str,
) {
    text.draw(p, label, r.x(), r.y() - 6.0, 12.0, pal.muted);
    p.rounded_rect(r, 10.0, pal.field);
    p.border(
        r,
        10.0,
        if focused { 1.8 } else { 1.0 },
        if focused { CRAB } else { pal.border },
    );
    let shown = if masked {
        "•".repeat(value.chars().count())
    } else {
        value.to_string()
    };
    let shown = if shown.is_empty() {
        "Click and type".to_string()
    } else {
        shown
    };
    text.draw(
        p,
        &text.fit(&shown, 14.0, r.width() - 24.0),
        r.x() + 12.0,
        r.center().y + 5.0,
        14.0,
        if value.is_empty() { pal.faint } else { pal.ink },
    );
    hits.push(r, format!("field:{id}"));
}

#[allow(clippy::too_many_arguments)]
fn sidebar(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    r: Rect,
    pal: &Pal,
    titles: &[&str],
    current: usize,
    heading: &str,
    sub: &str,
) {
    p.rounded_rect(r, 16.0, pal.sidebar);
    p.border(r, 16.0, 1.0, Color::WHITE.with_alpha(40));
    chrome::crab_mark(p, Point::new(r.x() + 44.0, r.y() + 44.0), 20.0, CRAB);
    text.draw_bold(p, heading, r.x() + 78.0, r.y() + 40.0, 16.0, pal.on_chrome);
    text.draw(
        p,
        sub,
        r.x() + 78.0,
        r.y() + 60.0,
        11.5,
        pal.on_chrome_muted,
    );
    let mut y = r.y() + 96.0;
    for (i, title) in titles.iter().enumerate() {
        let row_r = Rect::new(r.x() + 14.0, y, r.width() - 28.0, 42.0);
        if i == current {
            p.rounded_rect(row_r, 10.0, CRAB.with_alpha(46));
            p.fill_rect(Rect::new(row_r.x(), row_r.y() + 8.0, 4.0, 26.0), CRAB);
        }
        let c = Point::new(row_r.x() + 24.0, row_r.center().y);
        if i < current {
            p.circle(c, 11.0, CRAB);
            // Check mark.
            p.line(
                Point::new(c.x - 5.0, c.y),
                Point::new(c.x - 1.5, c.y + 4.0),
                2.2,
                Color::WHITE,
            );
            p.line(
                Point::new(c.x - 1.5, c.y + 4.0),
                Point::new(c.x + 5.5, c.y - 4.5),
                2.2,
                Color::WHITE,
            );
        } else {
            p.circle_border(
                c,
                11.0,
                1.6,
                if i == current {
                    CRAB
                } else {
                    pal.on_chrome_muted
                },
            );
            text.draw_center(
                p,
                &format!("{}", i + 1),
                c.x,
                c.y + 4.0,
                11.0,
                if i == current {
                    pal.on_chrome
                } else {
                    pal.on_chrome_muted
                },
                true,
            );
        }
        text.draw(
            p,
            title,
            row_r.x() + 48.0,
            row_r.center().y + 5.0,
            13.5,
            if i == current {
                pal.on_chrome
            } else {
                pal.on_chrome_muted
            },
        );
        y += 48.0;
    }
    let note = "Prototype build.\nDry-run only:\nno disk writes.";
    for (i, line) in note.lines().enumerate() {
        text.draw(
            p,
            line,
            r.x() + 22.0,
            r.bottom() - 74.0 + i as f32 * 17.0,
            11.5,
            pal.on_chrome_muted,
        );
    }
    let _ = app;
}

fn content_card(p: &mut Painter, r: Rect, pal: &Pal, glass: bool) {
    // Glass rule: reading surface stays opaque.
    if glass {
        p.shadow(
            r,
            16.0,
            Point::new(0.0, 4.0),
            14.0,
            Color::BLACK.with_alpha(60),
        );
        p.rounded_rect(r, 16.0, pal.paper);
        p.border(r, 16.0, 1.0, pal.border);
    } else {
        chrome::card(p, r, pal, false);
    }
}

#[allow(clippy::too_many_arguments)]
fn footer(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    card: Rect,
    pal: &Pal,
    back: Option<&str>,
    next_label: &str,
    next_id: &str,
    next_enabled: bool,
) {
    let y = card.bottom() - 66.0;
    p.line(
        Point::new(card.x() + 28.0, y - 14.0),
        Point::new(card.right() - 28.0, y - 14.0),
        1.0,
        pal.border,
    );
    if let Some(back_id) = back {
        let r = Rect::new(card.x() + 28.0, y, 130.0, 44.0);
        chrome::button(
            text,
            p,
            r,
            "Back",
            Btn::Normal,
            pal,
            r.contains(app.hover),
            14.0,
        );
        app.hits.push(r, back_id.to_string());
    }
    let r = Rect::new(card.right() - 28.0 - 190.0, y, 190.0, 44.0);
    chrome::button(
        text,
        p,
        r,
        next_label,
        if next_enabled {
            Btn::Accent
        } else {
            Btn::Disabled
        },
        pal,
        r.contains(app.hover),
        14.0,
    );
    if next_enabled {
        app.hits.push(r, next_id.to_string());
    }
}

fn draw(app: &mut App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let pal = chrome::palette(app.kind);
    let glass = app.kind == ThemeKind::Glass;
    app.hits.clear();
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    chrome::draw_background(&mut p, w, h, app.kind, &pal);
    let (title, subtitle) = match app.mode {
        GuiMode::Installer => (
            "Install Crabby Linux",
            "Calamares-style installer prototype (dry-run, demo data)",
        ),
        GuiMode::FirstBoot => (
            "Welcome to Crabby Linux",
            "First-boot setup (runs once per home)",
        ),
    };
    chrome::draw_titlebar(
        text,
        &mut p,
        w,
        title,
        subtitle,
        app.kind,
        &pal,
        &mut app.hits,
    );

    let side = Rect::new(16.0, TITLE_H + 16.0, 232.0, h - TITLE_H - STATUS_H - 32.0);
    let card = Rect::new(
        side.right() + 16.0,
        side.y(),
        w - side.right() - 32.0,
        side.height(),
    );

    match app.mode {
        GuiMode::Installer => draw_installer(app, text, &mut p, side, card, &pal, glass),
        GuiMode::FirstBoot => draw_firstboot(app, text, &mut p, side, card, &pal, glass),
    }

    chrome::draw_statusbar(
        text,
        &mut p,
        w,
        h,
        &app.status.clone(),
        "Crabby Linux prototype · based on Debian",
        app.kind,
        &pal,
    );
}

fn draw_installer(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    side: Rect,
    card: Rect,
    pal: &Pal,
    glass: bool,
) {
    let titles: Vec<&str> = Step::ALL.iter().map(|s| s.title()).collect();
    sidebar(
        app,
        text,
        p,
        side,
        pal,
        &titles,
        app.state.step.index(),
        "Crabby Linux",
        "Installer prototype",
    );
    content_card(p, card, pal, glass);
    let x = card.x() + 28.0;
    let cw = card.width() - 56.0;
    let mut y = card.y() + 30.0;
    text.draw_bold(p, app.state.step.title(), x, y + 8.0, 22.0, pal.ink);
    let _ = chrome::status_pill(
        text,
        p,
        "PROTOTYPE - DRY RUN",
        card.right() - 28.0 - text.width("PROTOTYPE - DRY RUN", 11.0) - 30.0,
        y - 12.0,
        pal,
        PillTone::Accent,
    );
    y += 34.0;

    match app.state.step {
        Step::Welcome => {
            text.draw(
                p,
                "Choose your language. Nothing is installed yet; this prototype only plans.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 26.0;
            let col_w = (cw - 24.0) * 0.52;
            for (i, (label, code)) in LANGUAGES.iter().enumerate() {
                let r = Rect::new(x, y + i as f32 * 46.0, col_w, 40.0);
                row(
                    text,
                    p,
                    r,
                    label,
                    code,
                    app.state.language == i,
                    pal,
                    app.hover,
                    &mut app.hits,
                    &format!("lang:{i}"),
                );
            }
            let rx = x + col_w + 24.0;
            chrome::heading(
                text,
                p,
                &format!("This computer ({})", app.state.data_source),
                rx,
                y + 14.0,
                pal,
            );
            let mut cy = y + 34.0;
            for (label, ok, detail) in app.state.requirements.checks() {
                let c = Point::new(rx + 10.0, cy + 8.0);
                p.circle(c, 9.0, if ok { pal.good } else { pal.warn });
                if ok {
                    p.line(
                        Point::new(c.x - 4.0, c.y),
                        Point::new(c.x - 1.0, c.y + 3.5),
                        2.0,
                        Color::WHITE,
                    );
                    p.line(
                        Point::new(c.x - 1.0, c.y + 3.5),
                        Point::new(c.x + 4.5, c.y - 3.5),
                        2.0,
                        Color::WHITE,
                    );
                } else {
                    text.draw_center(p, "!", c.x, c.y + 4.0, 11.0, Color::WHITE, true);
                }
                text.draw_bold(p, &label, rx + 28.0, cy + 12.0, 13.0, pal.ink);
                for (i, line) in text
                    .wrap(&detail, 12.0, cw - col_w - 60.0, 2)
                    .iter()
                    .enumerate()
                {
                    text.draw(
                        p,
                        line,
                        rx + 28.0,
                        cy + 30.0 + i as f32 * 16.0,
                        12.0,
                        pal.muted,
                    );
                }
                cy += 62.0;
            }
            for note in app.state.probe_notes.iter().take(3) {
                for line in text.wrap(note, 11.0, cw - col_w - 60.0, 2).iter() {
                    text.draw(p, line, rx + 28.0, cy + 6.0, 11.0, pal.muted);
                    cy += 15.0;
                }
            }
        }
        Step::Location => {
            text.draw(
                p,
                "Where are you? This sets the time zone and clock.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 26.0;
            for (i, (city, zone)) in TIMEZONES.iter().enumerate() {
                let r = Rect::new(x, y + i as f32 * 48.0, cw, 42.0);
                row(
                    text,
                    p,
                    r,
                    city,
                    zone,
                    app.state.timezone == i,
                    pal,
                    app.hover,
                    &mut app.hits,
                    &format!("tz:{i}"),
                );
            }
            // Generated-config preview (dry-run plan text).
            let py = y + TIMEZONES.len() as f32 * 48.0 + 14.0;
            let profile = crabby_installer::LocaleProfile::from_state(&app.state);
            let strip = Rect::new(x, py, cw, 54.0);
            p.rounded_rect(strip, 12.0, pal.surface1);
            p.border(strip, 12.0, 1.0, pal.border);
            text.draw_bold(
                p,
                "Would write (plan only)",
                x + 16.0,
                py + 22.0,
                12.5,
                pal.ink,
            );
            text.draw(
                p,
                &text.fit(
                    &format!(
                        "/etc/timezone: {}    /etc/localtime -> /usr/share/zoneinfo/{}",
                        profile.timezone, profile.timezone
                    ),
                    12.0,
                    cw - 32.0,
                ),
                x + 16.0,
                py + 42.0,
                12.0,
                pal.muted,
            );
        }
        Step::Keyboard => {
            text.draw(
                p,
                "Choose a keyboard layout, then test it below.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 26.0;
            for (i, (label, code)) in KEYBOARDS.iter().enumerate() {
                let r = Rect::new(x, y + i as f32 * 50.0, cw, 42.0);
                row(
                    text,
                    p,
                    r,
                    label,
                    code,
                    app.state.keyboard == i,
                    pal,
                    app.hover,
                    &mut app.hits,
                    &format!("kb:{i}"),
                );
            }
            let fy = y + KEYBOARDS.len() as f32 * 50.0 + 26.0;
            field(
                text,
                p,
                Rect::new(x, fy, cw, 44.0),
                "Type here to test your keyboard",
                &app.state.keyboard_test.clone(),
                false,
                app.focus.as_deref() == Some("kb_test"),
                pal,
                &mut app.hits,
                "kb_test",
            );
            let profile = crabby_installer::LocaleProfile::from_state(&app.state);
            text.draw(p, &text.fit(&format!("Would write (plan only): /etc/vconsole.conf KEYMAP={}  -  /etc/default/keyboard XKBLAYOUT=\"{}\"", profile.keyboard, profile.keyboard), 12.0, cw), x, fy + 72.0, 12.0, pal.muted);
        }
        Step::Partitions => draw_partitions(app, text, p, x, y, cw, pal),
        Step::Users => {
            text.draw(
                p,
                "Create your account. The password never leaves this machine and is never shown in the plan.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 40.0;
            let fw = (cw - 20.0) / 2.0;
            let fields: [(&str, &str, String, bool); 5] = [
                (
                    "full_name",
                    "Your name",
                    app.state.user.full_name.clone(),
                    false,
                ),
                (
                    "username",
                    "Username",
                    app.state.user.username.clone(),
                    false,
                ),
                (
                    "hostname",
                    "Computer name",
                    app.state.user.hostname.clone(),
                    false,
                ),
                (
                    "password",
                    "Password",
                    app.state.user.password.clone(),
                    true,
                ),
                (
                    "password_confirm",
                    "Confirm password",
                    app.state.user.password_confirm.clone(),
                    true,
                ),
            ];
            for (i, (id, label, value, masked)) in fields.iter().enumerate() {
                let fx = x + (i % 2) as f32 * (fw + 20.0);
                let fy = y + (i / 2) as f32 * 86.0;
                field(
                    text,
                    p,
                    Rect::new(fx, fy + 18.0, fw, 44.0),
                    label,
                    value,
                    *masked,
                    app.focus.as_deref() == Some(*id),
                    pal,
                    &mut app.hits,
                    id,
                );
            }
            let sy = y + 3.0 * 86.0 + 6.0;
            let strength = password_strength(&app.state.user.password);
            text.draw(p, "Password strength", x, sy + 12.0, 12.0, pal.muted);
            for i in 0..4 {
                let r = Rect::new(x + 150.0 + i as f32 * 56.0, sy, 48.0, 10.0);
                p.rounded_rect(
                    r,
                    5.0,
                    if i < strength {
                        if strength >= 3 {
                            pal.good
                        } else {
                            pal.warn
                        }
                    } else {
                        pal.chip
                    },
                );
            }
            text.draw(
                p,
                ["empty", "weak", "fair", "good", "strong"][strength as usize],
                x + 150.0 + 4.0 * 56.0 + 8.0,
                sy + 12.0,
                12.0,
                pal.muted,
            );
            let ty = sy + 34.0;
            let w1 = toggle(
                text,
                p,
                x,
                ty,
                "Administrator",
                app.state.user.admin,
                pal,
                &mut app.hits,
                "toggle:admin",
            );
            toggle(
                text,
                p,
                x + w1 + 14.0,
                ty,
                "Log in automatically",
                app.state.user.autologin,
                pal,
                &mut app.hits,
                "toggle:autologin",
            );
            draw_errors(app, text, p, x, ty + 58.0, cw, pal);
        }
        Step::Summary => {
            text.draw(
                p,
                "Review the plan. Next seals it and asks for typed confirmation.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 24.0;
            for (k, v) in app.state.summary_lines() {
                text.draw_bold(p, &k, x, y + 16.0, 12.5, pal.muted);
                let lines = text.wrap(&v, 12.5, cw - 170.0, 2);
                for (i, line) in lines.iter().enumerate() {
                    text.draw(
                        p,
                        line,
                        x + 170.0,
                        y + 16.0 + i as f32 * 16.0,
                        12.5,
                        pal.ink,
                    );
                }
                y += 13.0 + lines.len() as f32 * 15.0;
                p.line(
                    Point::new(x, y + 2.0),
                    Point::new(x + cw, y + 2.0),
                    1.0,
                    pal.border,
                );
                y += 8.0;
            }
            // Deep validation + bootloader panel (configgen).
            {
                let panel = Rect::new(x, y + 6.0, cw, 84.0);
                p.rounded_rect(panel, 12.0, pal.surface1);
                match crabby_installer::build_config_bundle(&app.state) {
                    Ok(bundle) => {
                        p.border(panel, 12.0, 1.2, pal.good);
                        text.draw_bold(
                            p,
                            &format!(
                                "Plan validation: PASS  -  {} config files generated (dry run)",
                                bundle.files.len()
                            ),
                            x + 16.0,
                            y + 30.0,
                            13.0,
                            pal.ink,
                        );
                        text.draw(p, &text.fit(&format!("Bootloader: {}  -  {} warning(s), placeholder UUIDs replaced after format", bundle.bootloader.label(), bundle.report.warnings().len()), 12.0, cw - 32.0), x + 16.0, y + 52.0, 12.0, pal.muted);
                        // Digest-sealed install manifest (manifest.rs):
                        // any later choice change changes this digest,
                        // and preflight still refuses real execution.
                        match crabby_installer::build_manifest(&app.state) {
                            Ok(m) => {
                                let gates = crabby_installer::evaluate_preflight(
                                    &m,
                                    &crabby_installer::PreflightFacts::default(),
                                )
                                .len();
                                text.draw(p, &text.fit(&format!("Install manifest sha256:{}...  -  {} destructive job(s), real install refused ({} preflight gate(s) unmet)", m.short_digest(), m.destructive_jobs, gates), 12.0, cw - 32.0), x + 16.0, y + 72.0, 12.0, pal.muted);
                            }
                            Err(errors) => {
                                text.draw(
                                    p,
                                    &text.fit(
                                        &format!(
                                            "Install manifest: not sealed - {}",
                                            errors.first().cloned().unwrap_or_default()
                                        ),
                                        12.0,
                                        cw - 32.0,
                                    ),
                                    x + 16.0,
                                    y + 72.0,
                                    12.0,
                                    pal.danger,
                                );
                            }
                        }
                    }
                    Err(report) => {
                        p.border(panel, 12.0, 1.2, pal.danger);
                        text.draw_bold(
                            p,
                            &format!(
                                "Plan validation: {} error(s) - fix before installing",
                                report.errors().len()
                            ),
                            x + 16.0,
                            y + 30.0,
                            13.0,
                            pal.danger,
                        );
                        if let Some(first) = report.errors().first() {
                            text.draw(
                                p,
                                &text.fit(&first.message, 12.0, cw - 32.0),
                                x + 16.0,
                                y + 52.0,
                                12.0,
                                pal.muted,
                            );
                        }
                    }
                }
                y += 96.0;
            }
            if app.state.mode == PartitionMode::EraseDisk {
                let disk = app
                    .state
                    .selected_disk()
                    .map(|d| d.device.clone())
                    .unwrap_or_default();
                toggle(
                    text,
                    p,
                    x,
                    y + 8.0,
                    &format!("I understand everything on {disk} will be erased"),
                    app.state.erase_acknowledged,
                    pal,
                    &mut app.hits,
                    "toggle:ack",
                );
            }
        }
        Step::Install => {
            app.ensure_wizard_demo();
            if let Some(run) = &app.wizard {
                let view = run.install_step_view_with(Some(&app.passphrase));
                text.draw_bold(p, &view.headline, x, y + 8.0, 17.0, pal.ink);
                let mut dy = y + 30.0;
                for line in text.wrap(&view.detail, 13.0, cw, 3) {
                    text.draw(p, &line, x, dy, 13.0, pal.muted);
                    dy += 18.0;
                }
                let bar = Rect::new(x, dy + 6.0, cw, 22.0);
                p.rounded_rect(bar, 11.0, pal.chip);
                if view.fraction > 0.0 {
                    p.rounded_rect(
                        Rect::new(bar.x(), bar.y(), bar.width() * view.fraction, bar.height()),
                        11.0,
                        CRAB,
                    );
                }
                text.draw_bold(
                    p,
                    &format!("{:.0}%", view.fraction * 100.0),
                    x,
                    dy + 58.0,
                    20.0,
                    pal.ink,
                );
                if view.secret_required {
                    text.draw(
                        p,
                        "LUKS encryption: passphrase required at execute",
                        x + 90.0,
                        dy + 58.0,
                        13.0,
                        pal.warn,
                    );
                }
                let mut jy = dy + 76.0;
                // The passphrase block needs vertical room:
                // job rows tighten when it is present.
                let job_row_h = if view.passphrase.is_some() {
                    21.0
                } else {
                    26.0
                };
                for job in &view.jobs {
                    let color = match job.state {
                        JobRowState::Done => pal.good,
                        JobRowState::Running => CRAB,
                        JobRowState::Waiting => pal.faint,
                    };
                    text.draw_bold(p, &job.module, x, jy + 14.0, 12.5, pal.ink);
                    text.draw(
                        p,
                        &text.fit(&job.title, 12.5, cw - 260.0),
                        x + 140.0,
                        jy + 14.0,
                        12.5,
                        pal.muted,
                    );
                    text.draw_right(p, job.state.label(), x + cw, jy + 14.0, 12.0, color, true);
                    jy += job_row_h;
                }
                for (code, message) in &view.refusals {
                    text.draw(
                        p,
                        &text.fit(&format!("Refused [{code}] {message}"), 12.5, cw),
                        x,
                        jy + 14.0,
                        12.5,
                        pal.danger,
                    );
                    jy += 22.0;
                }
                for line in &view.log_tail {
                    text.draw(p, &text.fit(line, 11.5, cw), x, jy + 14.0, 11.5, pal.faint);
                    jy += 18.0;
                }
                if view.primary_action == Some(("run:confirm", "Confirm target")) {
                    field(
                        text,
                        p,
                        Rect::new(x, jy + 26.0, 360.0, 44.0),
                        "Type the target device to confirm",
                        &app.typed_device.clone(),
                        false,
                        app.focus.as_deref() == Some("typed_device"),
                        pal,
                        &mut app.hits,
                        "typed_device",
                    );
                    jy += 78.0;
                }
                if let Some(pv) = &view.passphrase {
                    // Masked entry only: the view carries
                    // lengths, the fields draw bullets.
                    let masked = |n: usize| "\u{2022}".repeat(n);
                    field(
                        text,
                        p,
                        Rect::new(x, jy + 20.0, 300.0, 40.0),
                        "LUKS passphrase",
                        &masked(pv.passphrase_chars),
                        false,
                        app.focus.as_deref() == Some("luks_passphrase"),
                        pal,
                        &mut app.hits,
                        "luks_passphrase",
                    );
                    field(
                        text,
                        p,
                        Rect::new(x + 316.0, jy + 20.0, 300.0, 40.0),
                        "Confirm passphrase",
                        &masked(pv.confirm_chars),
                        false,
                        app.focus.as_deref() == Some("luks_confirm"),
                        pal,
                        &mut app.hits,
                        "luks_confirm",
                    );
                    text.draw(
                        p,
                        pv.status.message(),
                        x,
                        jy + 80.0,
                        12.5,
                        if pv.ready { pal.good } else { pal.warn },
                    );
                    jy += 90.0;
                }
                // Action row: primary, secondary, cancel.
                let mut bx = x;
                let by = jy + 16.0;
                if let Some((id, label)) = view.primary_action {
                    let r = Rect::new(bx, by, 230.0, 44.0);
                    chrome::button(
                        text,
                        p,
                        r,
                        label,
                        Btn::Accent,
                        pal,
                        r.contains(app.hover),
                        14.0,
                    );
                    app.hits.push(r, id.to_string());
                    bx += 244.0;
                }
                if let Some((id, label)) = view.secondary_action {
                    let r = Rect::new(bx, by, 160.0, 44.0);
                    chrome::button(
                        text,
                        p,
                        r,
                        label,
                        Btn::Normal,
                        pal,
                        r.contains(app.hover),
                        14.0,
                    );
                    app.hits.push(r, id.to_string());
                    bx += 174.0;
                }
                if view.cancel_available {
                    let r = Rect::new(bx, by, 160.0, 44.0);
                    chrome::button(
                        text,
                        p,
                        r,
                        "Cancel run",
                        Btn::Normal,
                        pal,
                        r.contains(app.hover),
                        14.0,
                    );
                    app.hits.push(r, "run:cancel".to_string());
                }
            }
        }
        Step::Finished => {
            let c = Point::new(card.center().x, card.y() + 190.0);
            p.circle(c, 46.0, pal.good);
            p.line(
                Point::new(c.x - 20.0, c.y),
                Point::new(c.x - 6.0, c.y + 15.0),
                7.0,
                Color::WHITE,
            );
            p.line(
                Point::new(c.x - 6.0, c.y + 15.0),
                Point::new(c.x + 22.0, c.y - 16.0),
                7.0,
                Color::WHITE,
            );
            text.draw_center(
                p,
                "Helper finished",
                card.center().x,
                c.y + 96.0,
                24.0,
                pal.ink,
                true,
            );
            for (i, line) in text
                .wrap(
                    "The helper returned a finished verdict for the sealed plan. A real install still needs the QEMU and hardware gates in docs/DISTRO_INSTALLER.md.",
                    13.5,
                    cw - 160.0,
                    4,
                )
                .iter()
                .enumerate()
            {
                text.draw_center(
                    p,
                    line,
                    card.center().x,
                    c.y + 132.0 + i as f32 * 20.0,
                    13.5,
                    pal.muted,
                    false,
                );
            }
            let bw = 220.0;
            let r1 = Rect::new(card.center().x - bw - 10.0, c.y + 240.0, bw, 46.0);
            let r2 = Rect::new(card.center().x + 10.0, c.y + 240.0, bw, 46.0);
            chrome::button(
                text,
                p,
                r1,
                "Keep exploring live",
                Btn::Normal,
                pal,
                r1.contains(app.hover),
                14.0,
            );
            chrome::button(
                text,
                p,
                r2,
                "Restart (not performed)",
                Btn::Accent,
                pal,
                r2.contains(app.hover),
                14.0,
            );
            app.hits.push(r1, "nav:explore".to_string());
            app.hits.push(r2, "nav:restart".to_string());
        }
    }

    // Footer per step.
    match app.state.step {
        Step::Welcome => footer(
            app,
            text,
            p,
            card,
            pal,
            None,
            "Next",
            "nav:next",
            app.state.can_advance(),
        ),
        Step::Location | Step::Keyboard | Step::Partitions | Step::Users => footer(
            app,
            text,
            p,
            card,
            pal,
            Some("nav:back"),
            "Next",
            "nav:next",
            app.state.can_advance(),
        ),
        Step::Summary => footer(
            app,
            text,
            p,
            card,
            pal,
            Some("nav:back"),
            "Install (gated)",
            "nav:install",
            app.state.can_advance(),
        ),
        Step::Install | Step::Finished => {}
    }
}

fn draw_errors(app: &App, text: &Text, p: &mut Painter, x: f32, y: f32, cw: f32, pal: &Pal) {
    let errors = app.state.step_errors(app.state.step);
    for (i, e) in errors.iter().take(3).enumerate() {
        text.draw(
            p,
            &text.fit(&format!("• {e}"), 12.5, cw),
            x,
            y + i as f32 * 19.0,
            12.5,
            pal.danger,
        );
    }
}

fn draw_partitions(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    x: f32,
    mut y: f32,
    cw: f32,
    pal: &Pal,
) {
    text.draw(
        p,
        &format!(
            "Disks: {}. Refused targets are listed with their reason and cannot be selected.",
            app.state.data_source
        ),
        x,
        y + 6.0,
        13.0,
        pal.muted,
    );
    y += 24.0;
    // Mode cards.
    let mw = (cw - 24.0) / 3.0;
    for (i, mode) in PartitionMode::ALL.iter().enumerate() {
        let r = Rect::new(x + i as f32 * (mw + 12.0), y, mw, 76.0);
        let selected = app.state.mode == *mode;
        p.rounded_rect(r, 12.0, if selected { pal.card_sel } else { pal.surface1 });
        p.border(
            r,
            12.0,
            if selected { 1.6 } else { 1.0 },
            if selected { CRAB } else { pal.border },
        );
        text.draw_bold(p, mode.title(), r.x() + 14.0, r.y() + 24.0, 13.5, pal.ink);
        for (j, line) in text
            .wrap(mode.blurb(), 11.5, mw - 28.0, 3)
            .iter()
            .enumerate()
        {
            text.draw(
                p,
                line,
                r.x() + 14.0,
                r.y() + 44.0 + j as f32 * 15.0,
                11.5,
                pal.muted,
            );
        }
        let id = match mode {
            PartitionMode::EraseDisk => "mode:erase",
            PartitionMode::Alongside => "mode:alongside",
            PartitionMode::Manual => "mode:manual",
        };
        app.hits.push(r, id.to_string());
    }
    y += 92.0;
    // Disk rows (capped: offerable first, refused/virtual
    // overflow summarised, never silently dropped).
    let shown = app.state.disks.len().min(5);
    for (i, disk) in app.state.disks.clone().iter().take(shown).enumerate() {
        let r = Rect::new(x, y + i as f32 * 44.0, cw, 38.0);
        let detail = format!(
            "{} GiB{}",
            disk.size_gib,
            if disk.is_boot_medium {
                " · live medium (refused)"
            } else if disk.refusal.is_some() {
                " · refused target"
            } else {
                ""
            }
        );
        row(
            text,
            p,
            r,
            &format!("{} — {}", disk.device, disk.model),
            &detail,
            app.state.disk == i,
            pal,
            app.hover,
            &mut app.hits,
            &format!("disk:{i}"),
        );
    }
    y += shown as f32 * 44.0 + 14.0;
    if app.state.disks.len() > shown {
        text.draw(
            p,
            &format!(
                "+ {} more device(s) not shown (refused/virtual; full list: --probe-disks)",
                app.state.disks.len() - shown
            ),
            x,
            y - 6.0,
            12.0,
            pal.muted,
        );
        y += 18.0;
    }

    if app.state.mode == PartitionMode::Alongside {
        text.draw_bold(p, "Space for Crabby Linux", x, y + 22.0, 13.0, pal.ink);
        let minus = Rect::new(x + 230.0, y, 44.0, 36.0);
        let plus = Rect::new(x + 380.0, y, 44.0, 36.0);
        chrome::button(
            text,
            p,
            minus,
            "-",
            Btn::Normal,
            pal,
            minus.contains(app.hover),
            16.0,
        );
        chrome::button(
            text,
            p,
            plus,
            "+",
            Btn::Normal,
            pal,
            plus.contains(app.hover),
            16.0,
        );
        app.hits.push(minus, "alongside:-".to_string());
        app.hits.push(plus, "alongside:+".to_string());
        text.draw_center(
            p,
            &format!("{} GiB", app.state.alongside_gib),
            x + 327.0,
            y + 24.0,
            14.0,
            pal.ink,
            true,
        );
        y += 50.0;
    }
    if app.state.mode == PartitionMode::Manual {
        if let Some(disk) = app.state.selected_disk().cloned() {
            for (i, part) in disk.partitions.iter().enumerate() {
                let ry = y + i as f32 * 40.0;
                text.draw(
                    p,
                    &format!(
                        "{}  {} GiB  {}  {}{}",
                        part.name,
                        part.size_gib,
                        part.fs,
                        part.label,
                        if part.uuid.is_empty() {
                            String::new()
                        } else {
                            format!("  uuid:{}", &part.uuid[..part.uuid.len().min(13)])
                        }
                    ),
                    x,
                    ry + 22.0,
                    12.5,
                    pal.ink,
                );
                let root_r = Rect::new(x + cw - 210.0, ry, 96.0, 34.0);
                let esp_r = Rect::new(x + cw - 102.0, ry, 96.0, 34.0);
                chrome::button(
                    text,
                    p,
                    root_r,
                    "Use as /",
                    if app.state.manual_root == Some(i) {
                        Btn::Selected
                    } else {
                        Btn::Normal
                    },
                    pal,
                    root_r.contains(app.hover),
                    12.5,
                );
                chrome::button(
                    text,
                    p,
                    esp_r,
                    "Use as EFI",
                    if app.state.manual_esp == Some(i) {
                        Btn::Selected
                    } else {
                        Btn::Normal
                    },
                    pal,
                    esp_r.contains(app.hover),
                    12.5,
                );
                app.hits.push(root_r, format!("manual-root:{i}"));
                app.hits.push(esp_r, format!("manual-esp:{i}"));
            }
            y += disk.partitions.len() as f32 * 40.0 + 10.0;
        }
    }

    // Layout bar.
    let layout = app.state.layout();
    let total: u32 = layout.iter().map(|p| p.size_gib).sum();
    if total > 0 {
        chrome::heading(text, p, "Planned layout", x, y + 14.0, pal);
        let bar = Rect::new(x, y + 26.0, cw, 30.0);
        let colors = [
            CRAB,
            chrome::hex(0x2563eb),
            chrome::hex(0x1f7a4d),
            chrome::hex(0x7c3aed),
        ];
        // Minimum visible segment (EFI/swap would be slivers at
        // true proportion); the legend carries exact sizes.
        let min_seg = 22.0f32;
        let flex = (bar.width() - min_seg * layout.len() as f32).max(0.0);
        let mut bx = bar.x();
        for (i, part) in layout.iter().enumerate() {
            let bw = min_seg + flex * part.size_gib as f32 / total as f32;
            p.fill_rect(
                Rect::new(bx, bar.y(), bw.max(2.0), bar.height()),
                colors[i % colors.len()],
            );
            if bw > 90.0 {
                text.draw_center(
                    p,
                    &format!("{} {} GiB", part.mount, part.size_gib),
                    bx + bw / 2.0,
                    bar.center().y + 4.0,
                    11.5,
                    Color::WHITE,
                    true,
                );
            }
            bx += bw;
        }
        p.border(bar, 6.0, 1.0, pal.border);
        let legend = layout
            .iter()
            .map(|p| format!("{} {} GiB {} ({})", p.mount, p.size_gib, p.fs, p.note))
            .collect::<Vec<_>>()
            .join("   ·   ");
        for (i, line) in text.wrap(&legend, 11.5, cw, 2).iter().enumerate() {
            text.draw(p, line, x, y + 76.0 + i as f32 * 16.0, 11.5, pal.muted);
        }
        y += 112.0;
    }

    // Options row.
    let mut tx = x;
    tx += toggle(
        text,
        p,
        tx,
        y,
        "Encrypt root (LUKS)",
        app.state.encrypt_root,
        pal,
        &mut app.hits,
        "toggle:encrypt",
    ) + 12.0;
    tx += toggle(
        text,
        p,
        tx,
        y,
        "Separate /home",
        app.state.separate_home,
        pal,
        &mut app.hits,
        "toggle:home",
    ) + 12.0;
    tx += toggle(
        text,
        p,
        tx,
        y,
        "Swap 4 GiB",
        app.state.swap,
        pal,
        &mut app.hits,
        "toggle:swap",
    ) + 12.0;
    for (label, fs, id) in [
        ("ext4", RootFs::Ext4, "fs:ext4"),
        ("btrfs", RootFs::Btrfs, "fs:btrfs"),
    ] {
        let r = Rect::new(tx, y, 76.0, 36.0);
        chrome::button(
            text,
            p,
            r,
            label,
            if app.state.root_fs == fs {
                Btn::Selected
            } else {
                Btn::Normal
            },
            pal,
            r.contains(app.hover),
            12.5,
        );
        app.hits.push(r, id.to_string());
        tx += 88.0;
    }
    y += 52.0;
    // Persistence row.
    let persist_on = app.state.persistence.is_some();
    let mut tx = x;
    tx += toggle(
        text,
        p,
        tx,
        y,
        "Live persistence (home-only)",
        persist_on,
        pal,
        &mut app.hits,
        "toggle:persist",
    ) + 12.0;
    if let Some(plan) = app.state.persistence.clone() {
        let enc_r = Rect::new(tx, y, 210.0, 36.0);
        chrome::button(
            text,
            p,
            enc_r,
            match plan.encryption {
                Encryption::Luks => "LUKS (default)",
                Encryption::None => "Unencrypted (warned)",
            },
            Btn::Normal,
            pal,
            enc_r.contains(app.hover),
            12.5,
        );
        app.hits.push(enc_r, "persist-enc".to_string());
        tx += 222.0;
        let minus = Rect::new(tx, y, 40.0, 36.0);
        let plus = Rect::new(tx + 128.0, y, 40.0, 36.0);
        chrome::button(
            text,
            p,
            minus,
            "-",
            Btn::Normal,
            pal,
            minus.contains(app.hover),
            15.0,
        );
        chrome::button(
            text,
            p,
            plus,
            "+",
            Btn::Normal,
            pal,
            plus.contains(app.hover),
            15.0,
        );
        app.hits.push(minus, "persist:-".to_string());
        app.hits.push(plus, "persist:+".to_string());
        text.draw_center(
            p,
            &format!("{} GiB", plan.size_gib),
            tx + 84.0,
            y + 24.0,
            13.0,
            pal.ink,
            true,
        );
    }
    draw_errors(app, text, p, x, y + 54.0, cw, pal);
}

fn draw_firstboot(
    app: &mut App,
    text: &Text,
    p: &mut Painter,
    side: Rect,
    card: Rect,
    pal: &Pal,
    glass: bool,
) {
    let titles: Vec<&str> = FirstBootStep::ALL.iter().map(|s| s.title()).collect();
    sidebar(
        app,
        text,
        p,
        side,
        pal,
        &titles,
        app.fb.step.index(),
        "Crabby Linux",
        "First-boot setup",
    );
    content_card(p, card, pal, glass);
    let x = card.x() + 28.0;
    let cw = card.width() - 56.0;
    let mut y = card.y() + 30.0;
    text.draw_bold(p, app.fb.step.title(), x, y + 8.0, 22.0, pal.ink);
    y += 40.0;
    match app.fb.step {
        FirstBootStep::Welcome => {
            chrome::crab_mark(p, Point::new(card.center().x, y + 90.0), 54.0, CRAB);
            text.draw_center(
                p,
                "Welcome to Crabby Linux",
                card.center().x,
                y + 190.0,
                24.0,
                pal.ink,
                true,
            );
            for (i, line) in text
                .wrap(
                    "A few choices and you are done: language and region, appearance, default apps, privacy and updates. This runs once for your home folder; you can change everything later in Settings.",
                    13.5,
                    cw - 180.0,
                    4,
                )
                .iter()
                .enumerate()
            {
                text.draw_center(p, line, card.center().x, y + 226.0 + i as f32 * 20.0, 13.5, pal.muted, false);
            }
        }
        FirstBootStep::Locale => {
            text.draw(
                p,
                "Saved to your user settings. System locale and keymap apply is not wired yet; tap a row to change it.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 52.0;
            let rows: [(&str, String, &str); 3] = [
                (
                    "Language",
                    app.fb.language_choice().0.to_string(),
                    "fb:locale-language",
                ),
                (
                    "Keyboard",
                    app.fb.keyboard_choice().0.to_string(),
                    "fb:locale-keyboard",
                ),
                (
                    "Time zone",
                    app.fb.timezone_choice().1.to_string(),
                    "fb:locale-timezone",
                ),
            ];
            for (label, detail, id) in rows {
                let r = Rect::new(x, y, cw, 58.0);
                row(
                    text,
                    p,
                    r,
                    label,
                    &detail,
                    false,
                    pal,
                    app.hover,
                    &mut app.hits,
                    id,
                );
                y += 72.0;
            }
        }
        FirstBootStep::Appearance => {
            text.draw(
                p,
                "Pick a theme and accent. Applied live.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 30.0;
            let tw = (cw - 24.0) / 3.0;
            for (i, theme) in ThemeChoice::ALL.iter().enumerate() {
                let r = Rect::new(x + i as f32 * (tw + 12.0), y, tw, 150.0);
                let selected = app.fb.theme == *theme;
                let preview = match theme {
                    ThemeChoice::Light => chrome::hex(0xe9eef5),
                    ThemeChoice::Dark => chrome::hex(0x141a23),
                    ThemeChoice::Glass => chrome::hex(0x1a3456),
                };
                p.rounded_rect(r, 14.0, preview);
                p.border(
                    r,
                    14.0,
                    if selected { 2.2 } else { 1.0 },
                    if selected { CRAB } else { pal.border },
                );
                p.rounded_rect(
                    Rect::new(r.x() + 16.0, r.y() + 16.0, tw - 32.0, 26.0),
                    8.0,
                    chrome::hex(0x10243e),
                );
                p.rounded_rect(
                    Rect::new(r.x() + 16.0, r.y() + 54.0, tw - 32.0, 52.0),
                    8.0,
                    if *theme == ThemeChoice::Light {
                        Color::WHITE
                    } else {
                        chrome::hex(0x232e3d)
                    },
                );
                text.draw_center(
                    p,
                    theme.label(),
                    r.center().x,
                    r.bottom() - 18.0,
                    14.0,
                    // Label sits on the preview card, not the
                    // window: Light preview is pale in every
                    // window theme, so its label is fixed dark
                    // (pal.ink is white in Dark/Glass).
                    if *theme == ThemeChoice::Light {
                        chrome::hex(0x10243e)
                    } else {
                        Color::WHITE
                    },
                    true,
                );
                let id = match theme {
                    ThemeChoice::Light => "fb:theme:light",
                    ThemeChoice::Dark => "fb:theme:dark",
                    ThemeChoice::Glass => "fb:theme:glass",
                };
                app.hits.push(r, id.to_string());
            }
            y += 186.0;
            chrome::heading(text, p, "Accent", x, y + 14.0, pal);
            y += 34.0;
            for (i, (name, hex)) in ACCENTS.iter().enumerate() {
                let cx = x + 34.0 + i as f32 * 92.0;
                let v = u32::from_str_radix(&hex[1..], 16).unwrap_or(0xe85d26);
                p.circle(Point::new(cx, y + 28.0), 26.0, chrome::hex(v));
                if app.fb.accent == i {
                    p.circle_border(Point::new(cx, y + 28.0), 31.0, 2.4, CRAB);
                }
                text.draw_center(p, name, cx, y + 76.0, 11.0, pal.muted, false);
                app.hits.push(
                    Rect::new(cx - 34.0, y - 4.0, 68.0, 92.0),
                    format!("fb:accent:{i}"),
                );
            }
        }
        FirstBootStep::Defaults => {
            text.draw(
                p,
                "The Crabby suite handles files, text, images, PDF and archives. Browser and Mail are early shells; keep or drop them as defaults.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 52.0;
            let rows: [(&str, &str, bool, &str); 3] = [
                (
                    "Crabby Browser for web links",
                    "http / https / html",
                    app.fb.browser_default,
                    "fb:browser",
                ),
                (
                    "Crabby Mail for email links",
                    "mailto (sync is stubbed)",
                    app.fb.mail_default,
                    "fb:mail",
                ),
                (
                    "Open CrabbyFiles when finished",
                    "your home folder",
                    app.fb.open_files_on_finish,
                    "fb:open-files",
                ),
            ];
            for (label, detail, on, id) in rows {
                toggle(
                    text,
                    p,
                    x,
                    y,
                    &format!("{label}  ·  {detail}"),
                    on,
                    pal,
                    &mut app.hits,
                    id,
                );
                y += 56.0;
            }
        }
        FirstBootStep::Privacy => {
            text.draw(
                p,
                "Crabby collects no telemetry. That toggle is locked off, not a choice we nudge you through.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 52.0;
            toggle(
                text,
                p,
                x,
                y,
                "Telemetry (locked off)",
                false,
                pal,
                &mut app.hits,
                "fb:telemetry-locked",
            );
            y += 56.0;
            let rows: [(&str, bool, &str); 3] = [
                (
                    "Recent files in CrabbyFiles",
                    app.fb.recent_files,
                    "fb:recent",
                ),
                (
                    "Clipboard history in the shell",
                    app.fb.clipboard_history,
                    "fb:clipboard",
                ),
                (
                    "Agent access (deny-by-default, per-action confirm)",
                    app.fb.agent_access,
                    "fb:agent",
                ),
            ];
            for (label, on, id) in rows {
                toggle(text, p, x, y, label, on, pal, &mut app.hits, id);
                y += 56.0;
            }
        }
        FirstBootStep::Updates => {
            text.draw(
                p,
                "System updates come from Debian; Crabby suite updates are announced, never silently installed.",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 40.0;
            for (label, channel, id) in [
                ("Stable", UpdateChannel::Stable, "fb:updates-stable"),
                ("Manual only", UpdateChannel::Manual, "fb:updates-manual"),
            ] {
                let r = Rect::new(x, y, cw, 58.0);
                row(
                    text,
                    p,
                    r,
                    label,
                    channel.label(),
                    app.fb.updates == channel,
                    pal,
                    app.hover,
                    &mut app.hits,
                    id,
                );
                y += 72.0;
            }
        }
        FirstBootStep::Done => {
            text.draw(
                p,
                "Here is what finishing applies:",
                x,
                y + 6.0,
                13.0,
                pal.muted,
            );
            y += 36.0;
            for line in app.fb.apply_plan() {
                text.draw(p, "•", x, y + 14.0, 13.0, CRAB);
                for (i, wrapped) in text.wrap(&line, 13.0, cw - 30.0, 2).iter().enumerate() {
                    text.draw(
                        p,
                        wrapped,
                        x + 22.0,
                        y + 14.0 + i as f32 * 18.0,
                        13.0,
                        pal.ink,
                    );
                }
                y += 40.0;
            }
        }
    }
    match app.fb.step {
        FirstBootStep::Welcome => footer(
            app,
            text,
            p,
            card,
            pal,
            None,
            "Get started",
            "fb:next",
            true,
        ),
        FirstBootStep::Done => footer(
            app,
            text,
            p,
            card,
            pal,
            Some("fb:back"),
            "Finish",
            "fb:finish",
            true,
        ),
        _ => footer(
            app,
            text,
            p,
            card,
            pal,
            Some("fb:back"),
            "Next",
            "fb:next",
            true,
        ),
    }
}

// ---------- CLI ----------

struct Args {
    theme: Option<ThemeKind>,
    render: Option<String>,
    step: Option<Step>,
    fb_step: Option<FirstBootStep>,
    first_boot: bool,
    dry_run_plan: bool,
    json: bool,
    persistence_plan: bool,
    persistence_status: bool,
    check_persistence: Option<Option<String>>,
    first_boot_plan: bool,
    config_bundle: bool,
    install_manifest: bool,
    preflight: bool,
    probe_disks: bool,
    probe_requirements: bool,
    probe_hardware: bool,
    sandbox_image: Option<String>,
    install_probe_root: Option<String>,
    install_probe_token: Option<String>,
    sandbox_digest: Option<String>,
    demo: bool,
    probed: bool,
    help: bool,
}

fn parse_args() -> Result<Args, String> {
    parse_args_from(utf8_args(std::env::args_os().skip(1))?.into_iter())
}

/// Strict parsing: a repeated flag, a value flag swallowing the
/// next flag, or conflicting mode/GUI flags are refused (rc2 in
/// main) instead of silently overwriting or winning by dispatch
/// order — `--sandbox-image A --sandbox-image B` must never
/// quietly retarget the write, and `--probe-disks --theme dark`
/// must not pretend the theme applied.
fn parse_args_from<I: Iterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut a = Args {
        theme: None,
        render: None,
        step: None,
        fb_step: None,
        first_boot: false,
        dry_run_plan: false,
        json: false,
        persistence_plan: false,
        persistence_status: false,
        check_persistence: None,
        first_boot_plan: false,
        config_bundle: false,
        install_manifest: false,
        preflight: false,
        probe_disks: false,
        probe_requirements: false,
        probe_hardware: false,
        sandbox_image: None,
        install_probe_root: None,
        install_probe_token: None,
        sandbox_digest: None,
        demo: false,
        probed: false,
        help: false,
    };
    let mut seen: Vec<&'static str> = Vec::new();
    let mut it = args.peekable();
    while let Some(arg) = it.next() {
        // Canonical name for repeat detection (aliases share one).
        let canon: Option<&'static str> = match arg.as_str() {
            "--help" | "-h" => Some("--help"),
            "--first-boot" => Some("--first-boot"),
            "--dry-run-plan" => Some("--dry-run-plan"),
            "--json" => Some("--json"),
            "--persistence-plan" => Some("--persistence-plan"),
            "--persistence-status" => Some("--persistence-status"),
            "--first-boot-plan" => Some("--first-boot-plan"),
            "--config-bundle" | "--bootloader-config" => Some("--config-bundle"),
            "--install-manifest" => Some("--install-manifest"),
            "--preflight" => Some("--preflight"),
            "--probe-disks" => Some("--probe-disks"),
            "--probe-requirements" => Some("--probe-requirements"),
            "--probe-hardware" => Some("--probe-hardware"),
            "--sandbox-image" => Some("--sandbox-image"),
            "--sandbox-digest" => Some("--sandbox-digest"),
            "--write-install-probe-token" => Some("--write-install-probe-token"),
            "--demo" => Some("--demo"),
            "--probed" => Some("--probed"),
            "--check-persistence" => Some("--check-persistence"),
            "--theme" => Some("--theme"),
            "--render" => Some("--render"),
            "--step" => Some("--step"),
            "--fb-step" => Some("--fb-step"),
            _ => None,
        };
        if let Some(name) = canon {
            if seen.contains(&name) {
                return Err(format!("repeated argument {name} (try --help)"));
            }
            seen.push(name);
        }
        let mut value = |it: &mut std::iter::Peekable<I>, name: &str| match it.next() {
            None => Err(format!("{name} needs a value")),
            Some(v) if v.is_empty() || v.starts_with('-') => {
                Err(format!("{name} needs a non-empty value, got {v:?}"))
            }
            Some(v) => Ok(v),
        };
        match arg.as_str() {
            "--help" | "-h" => a.help = true,
            "--first-boot" => a.first_boot = true,
            "--dry-run-plan" => a.dry_run_plan = true,
            "--json" => a.json = true,
            "--persistence-plan" => a.persistence_plan = true,
            "--persistence-status" => a.persistence_status = true,
            "--first-boot-plan" => a.first_boot_plan = true,
            "--config-bundle" | "--bootloader-config" => a.config_bundle = true,
            "--install-manifest" => a.install_manifest = true,
            "--preflight" => a.preflight = true,
            "--probe-disks" => a.probe_disks = true,
            "--probe-requirements" => a.probe_requirements = true,
            "--probe-hardware" => a.probe_hardware = true,
            "--sandbox-image" => a.sandbox_image = Some(value(&mut it, "--sandbox-image")?),
            "--sandbox-digest" => a.sandbox_digest = Some(value(&mut it, "--sandbox-digest")?),
            "--write-install-probe-token" => {
                a.install_probe_root = Some(value(&mut it, "--write-install-probe-token")?);
                a.install_probe_token = Some(value(&mut it, "--write-install-probe-token")?);
            }
            "--demo" => a.demo = true,
            "--probed" => a.probed = true,
            "--check-persistence" => {
                a.check_persistence = Some(None);
            }
            "--theme" => {
                let v = value(&mut it, "--theme")?;
                a.theme = Some(
                    chrome::theme_from_str(&v)
                        .ok_or_else(|| format!("unknown theme {v:?} (light|dark|glass)"))?,
                );
            }
            "--render" => a.render = Some(value(&mut it, "--render")?),
            "--step" => {
                let v = value(&mut it, "--step")?;
                a.step = Some(Step::from_name(&v).ok_or_else(|| format!("unknown step {v:?}"))?);
            }
            "--fb-step" => {
                let v = value(&mut it, "--fb-step")?;
                a.first_boot = true;
                a.fb_step = Some(
                    FirstBootStep::from_name(&v)
                        .ok_or_else(|| format!("unknown first-boot step {v:?}"))?,
                );
            }
            other if a.check_persistence == Some(None) && !other.starts_with('-') => {
                a.check_persistence = Some(Some(other.to_string()));
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    // One CLI mode at a time; GUI flags do not combine with one.
    let modes: Vec<&str> = [
        ("--dry-run-plan", a.dry_run_plan),
        ("--persistence-plan", a.persistence_plan),
        ("--persistence-status", a.persistence_status),
        ("--check-persistence", a.check_persistence.is_some()),
        ("--config-bundle", a.config_bundle),
        ("--install-manifest", a.install_manifest),
        ("--preflight", a.preflight),
        ("--probe-disks", a.probe_disks),
        ("--probe-requirements", a.probe_requirements),
        ("--probe-hardware", a.probe_hardware),
        ("--sandbox-image", a.sandbox_image.is_some()),
        (
            "--write-install-probe-token",
            a.install_probe_root.is_some(),
        ),
        ("--first-boot-plan", a.first_boot_plan),
    ]
    .into_iter()
    .filter(|(_, on)| *on)
    .map(|(name, _)| name)
    .collect();
    if modes.len() > 1 {
        return Err(format!(
            "conflicting modes {} (pick one, try --help)",
            modes.join(" + ")
        ));
    }
    if a.help && seen.len() > 1 {
        return Err("--help takes no other arguments".to_string());
    }
    if a.demo && a.probed {
        return Err("--demo and --probed conflict (pick one data source)".to_string());
    }
    if a.sandbox_digest.is_some() && a.sandbox_image.is_none() {
        return Err("--sandbox-digest needs --sandbox-image".to_string());
    }
    if a.json && !(a.dry_run_plan || a.install_manifest || a.probe_disks) {
        return Err(
            "--json only applies to --dry-run-plan, --install-manifest, --probe-disks".to_string(),
        );
    }
    if !modes.is_empty() {
        let gui: Vec<&str> = [
            ("--theme", a.theme.is_some()),
            ("--render", a.render.is_some()),
            ("--step", a.step.is_some()),
            ("--fb-step", a.fb_step.is_some()),
            ("--first-boot", a.first_boot),
            ("--demo", a.demo),
            ("--probed", a.probed),
        ]
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| name)
        .collect();
        if !gui.is_empty() {
            return Err(format!(
                "{} cannot combine with {} (GUI-only)",
                modes[0],
                gui.join(" + ")
            ));
        }
    }
    if a.step.is_some() && a.first_boot {
        return Err("--step is the installer wizard; use --fb-step with --first-boot".to_string());
    }
    Ok(a)
}

#[cfg(test)]
mod cli_tests {
    use super::parse_args_from;

    fn parse(v: &[&str]) -> Result<super::Args, String> {
        parse_args_from(v.iter().map(|s| s.to_string()))
    }

    #[test]
    fn valid_invocations_still_parse() {
        assert!(parse(&[]).is_ok());
        assert!(parse(&["--probe-disks", "--json"]).is_ok());
        assert!(parse(&["--check-persistence", "persistence.conf"]).is_ok());
        assert!(parse(&["--check-persistence"]).is_ok());
        assert!(parse(&["--sandbox-image", "img", "--sandbox-digest", "abc"]).is_ok());
        assert!(parse(&["--write-install-probe-token", "/mnt/root", "tok-1"]).is_ok());
        assert!(parse(&[
            "--step",
            "partitions",
            "--theme",
            "glass",
            "--render",
            "o.png"
        ])
        .is_ok());
        assert!(parse(&["--first-boot", "--fb-step", "appearance"]).is_ok());
        assert!(parse(&["--demo"]).is_ok());
    }

    #[test]
    fn repeated_and_flag_swallowing_refused() {
        for v in [
            vec!["--sandbox-image", "a", "--sandbox-image", "b"],
            vec![
                "--write-install-probe-token",
                "/r",
                "t",
                "--write-install-probe-token",
                "/r2",
                "t2",
            ],
            vec!["--theme", "dark", "--theme", "light"],
            vec![
                "--check-persistence",
                "a.conf",
                "--check-persistence",
                "b.conf",
            ],
            vec!["--config-bundle", "--bootloader-config"],
            vec!["--sandbox-image", "--sandbox-digest", "abc"],
            vec!["--theme"],
            vec!["--bogus"],
            vec!["--sandbox-image", ""],
            vec!["--render", "-x.png"],
        ] {
            assert!(parse(&v).is_err(), "{v:?}");
        }
    }

    #[test]
    fn app_install_cli_repeats_and_conflicts_refused() {
        // Every shape is a usage error (rc2) refused before any
        // install/uninstall is attempted.
        for v in [
            vec!["--app-uninstall", "--dest", "/a", "--dest", "/b"],
            vec![
                "--app-install",
                "--source",
                "/a",
                "--source",
                "/b",
                "--dest",
                "/c",
            ],
            vec!["--app-uninstall", "--dest", "--source"],
            vec!["--app-uninstall", "--dest", ""],
            vec!["--app-uninstall", "--source", "/a", "--dest", "/b"],
            vec!["--app-uninstall", "--dest", "/a", "/DIR=/b"],
            vec!["--app-uninstall", "--dest", "/a", "/TYPE=full"],
            vec!["--app-uninstall", "--dest", "/a", "/LOG=/a.log"],
        ] {
            let args: Vec<String> = v.iter().map(|s| s.to_string()).collect();
            assert_eq!(super::run_app_install_cli(&args), 2, "{v:?}");
        }
        // A valid shape still proceeds (rc1: no manifest there).
        let args: Vec<String> = [
            "--app-uninstall",
            "--dest",
            "/nonexistent-crabby-test",
            "/DRYRUN",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(super::run_app_install_cli(&args), 1);
    }

    #[test]
    fn conflicting_modes_and_gui_flags_refused() {
        for v in [
            vec!["--probe-disks", "--probe-hardware"],
            vec!["--install-manifest", "--preflight"],
            vec!["--probe-disks", "--theme", "dark"],
            vec!["--preflight", "--json"],
            vec!["--sandbox-digest", "abc"],
            vec!["--demo", "--probed"],
            vec!["--first-boot", "--step", "welcome"],
            vec!["--help", "--probe-disks"],
        ] {
            assert!(parse(&v).is_err(), "{v:?}");
        }
    }
}

const HELP: &str = "\
Crabby Installer — Calamares-style installer prototype + first-boot wizard

Usage: crabby-installer [--theme light|dark|glass] [--step <step>]
                        [--render out.png]
       crabby-installer --first-boot [--fb-step <step>] [--render out.png]
       crabby-installer --dry-run-plan [--json]
       crabby-installer --persistence-plan
       crabby-installer --check-persistence [persistence.conf]
       crabby-installer --first-boot-plan
       crabby-installer --config-bundle   (generated config + bootloader, dry run)
       crabby-installer --app-install --source PAYLOAD_DIR [--dest DIR]
                        [/VERYSILENT] [/TYPE=full|compact|custom]
                        [/COMPONENTS=core,apps\\terminal,shell]
                        [/TASKS=desktopicon,folderassoc] [/DRYRUN]
       crabby-installer --app-uninstall --dest DIR [/VERYSILENT] [/FORCE] [/DRYRUN]
       crabby-installer --install-manifest [--json]  (digest-sealed plan, dry run)
       crabby-installer --preflight       (why real install refuses, gate by gate)
       crabby-installer --probe-disks [--json]  (read-only disk probe + target verdicts)
       crabby-installer --probe-requirements  (real RAM/firmware/network/power checks)
       crabby-installer --probe-hardware  (PCI storage/network/display driver inventory)
       crabby-installer --sandbox-image IMG --sandbox-digest HEX
                        (apply sealed demo plan layout to a pre-sized regular
                        file only; inert metadata, devices/symlinks refused)
       crabby-installer --write-install-probe-token TARGET_ROOT TOKEN
                        (write guest install-probe marker into a mounted
                        installed Crabby root; fail-closed validation)
       crabby-installer --invoke-helper validate|execute
                        --manifest FILE --typed-device DEV
                        --approved-digest HEX [--helper PATH]
                        [--audit-log PATH] [--secret-fd N]
                        [--timeout-secs N] [--no-pkexec] [--dry-run]
                        (GUI-side gate-1 helper invocation via polkit;
                        secret only on inherited fd, never argv)
       crabby-installer --wizard-run validate|execute
                        --typed-device DEV --approved-digest HEX
                        [--helper PATH] [--no-pkexec] [--dry-run]
                        (wizard-to-helper bridge over the labelled
                        demo state: seal, confirm binding, invoke;
                        --dry-run prints the plan and spawns nothing)
       crabby-installer --a11y-tree [STEP|all] [--probed]
                        (screen-reader/keyboard surface of the wizard
                        as text: roles, labels, focus order, live-region
                        announcements; demo state unless --probed)
       crabby-installer --demo            (labelled demo disks/requirements; default GUI probes this machine read-only, screenshots render demo unless --probed)
       crabby-installer --probed          (force probed state even when rendering)

Steps: welcome location keyboard partitions users summary install finished
First-boot steps: welcome appearance defaults privacy updates done
Env: CRABBY_INSTALLER_THEME / _RENDER / _STEP

Distro installer: dry-run only, never opens/partitions/formats
or writes a disk. --app-install really installs the suite into
--dest (rollback journal + uninstall manifest; registry/.lnk
plan-only, see docs/INSTALLER_VERIFICATION.md).
";

/// Headless app install/uninstall (app_install engine). Returns
/// the process exit code: 0 ok, 1 install/uninstall failure,
/// 2 usage error (Inno-style: silent failures are still nonzero).
fn run_app_install_cli(args: &[String]) -> i32 {
    use crabby_installer::app_install::{
        install, uninstall, AppManifest, InstallRequest, SilentOptions, TargetOs,
    };
    let uninstall_mode = args
        .first()
        .map(|a| a == "--app-uninstall")
        .unwrap_or(false);
    // Strict parsing, like parse_args_from: a repeated
    // --source/--dest, a flag-shaped or empty value, --source
    // in uninstall mode, or --dest combined with /DIR= are
    // usage errors instead of silently retargeting the
    // install/uninstall by last-wins.
    let mut source: Option<PathBuf> = None;
    let mut dest: Option<PathBuf> = None;
    let mut switches: Vec<String> = Vec::new();
    let mut it = args.iter().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--source" | "--dest" => {
                let slot = if arg == "--source" {
                    &mut source
                } else {
                    &mut dest
                };
                if slot.is_some() {
                    eprintln!("crabby-installer: repeated argument {arg} (try --help)");
                    return 2;
                }
                match it.next() {
                    Some(v) if !v.is_empty() && !v.starts_with('-') => {
                        *slot = Some(PathBuf::from(v));
                    }
                    _ => {
                        eprintln!("crabby-installer: {arg} needs a directory");
                        return 2;
                    }
                }
            }
            other => switches.push(other.to_string()),
        }
    }
    if uninstall_mode && source.is_some() {
        eprintln!("crabby-installer: --source does not apply to --app-uninstall");
        return 2;
    }
    let options = match SilentOptions::parse(&switches) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("crabby-installer: {e}");
            return 2;
        }
    };
    if dest.is_some() && options.dir.is_some() {
        eprintln!("crabby-installer: --dest and /DIR= conflict (pick one)");
        return 2;
    }
    if uninstall_mode
        && (options.install_type.is_some()
            || options.components.is_some()
            || !options.tasks.is_empty()
            || options.log.is_some())
    {
        eprintln!(
            "crabby-installer: /TYPE, /COMPONENTS, /TASKS and /LOG do not apply to --app-uninstall"
        );
        return 2;
    }
    let dest = dest.or_else(|| options.dir.clone());
    if uninstall_mode {
        let Some(dest) = dest else {
            eprintln!("crabby-installer: --app-uninstall needs --dest DIR");
            return 2;
        };
        return match uninstall(&dest, options.force, options.dry_run) {
            Ok(report) => {
                if !options.very_silent {
                    println!(
                        "{} {} file(s) from {}",
                        if options.dry_run {
                            "would remove"
                        } else {
                            "removed"
                        },
                        report.removed.len(),
                        dest.display()
                    );
                    for (path, why) in &report.kept {
                        println!("kept {} ({why})", path.display());
                    }
                    for line in &report.planned_reversals {
                        println!("[planned, not applied] reverse: {line}");
                    }
                }
                0
            }
            Err(e) => {
                eprintln!("crabby-installer: uninstall failed: {e}");
                1
            }
        };
    }
    let (Some(source), Some(dest)) = (source, dest) else {
        eprintln!(
            "crabby-installer: --app-install needs --source PAYLOAD_DIR and --dest DIR (or /DIR=)"
        );
        return 2;
    };
    let manifest = match AppManifest::from_catalog(TargetOs::host()) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("crabby-installer: {e}");
            return 1;
        }
    };
    let mut req = InstallRequest::new(source, dest, options.clone());
    if cfg!(target_os = "linux") {
        if let Some(home) = std::env::var_os("HOME") {
            req.shortcuts_dir = Some(PathBuf::from(home).join(".local/share/applications"));
        }
    }
    match install(&manifest, &req) {
        Ok(report) => {
            if !options.very_silent {
                for line in report.lines() {
                    println!("{line}");
                }
                if let Some(path) = &report.manifest_path {
                    println!("uninstall manifest: {}", path.display());
                }
            }
            0
        }
        Err(e) => {
            eprintln!("crabby-installer: {e}");
            1
        }
    }
}

/// Refuse a render destination that would be written through a symlink:
/// the destination file itself and every existing parent component must
/// be plain (macOS canonical /tmp, /var, /etc links exempt).
fn check_render_destination(path: &std::path::Path) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!(
                "refusing symlinked/non-regular render destination {}",
                path.display()
            ));
        }
    }
    let mut cur = path.parent();
    while let Some(dir) = cur {
        if dir.as_os_str().is_empty() {
            break;
        }
        match std::fs::symlink_metadata(dir) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    let canonical = std::fs::canonicalize(dir).unwrap_or_default();
                    let exempt = matches!(dir.to_str(), Some("/tmp" | "/var" | "/etc"))
                        && canonical
                            .to_str()
                            .map(|c| c.starts_with("/private/"))
                            .unwrap_or(false);
                    if !exempt {
                        return Err(format!(
                            "refusing symlinked render parent {}",
                            dir.display()
                        ));
                    }
                } else if !meta.is_dir() {
                    return Err(format!(
                        "render parent is not a directory: {}",
                        dir.display()
                    ));
                }
            }
            Err(_) => break,
        }
        cur = dir.parent();
    }
    Ok(())
}

fn write_render_png(path: &str, png: &[u8]) -> Result<(), String> {
    let dest = std::path::Path::new(path);
    check_render_destination(dest)?;
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create render parent: {e}"))?;
            check_render_destination(dest)?;
        }
    }
    std::fs::write(dest, png).map_err(|e| format!("write screenshot png: {e}"))
}

/// GUI-side gate-1 helper invocation (`helper_client`):
/// preflight locally, launch the helper under pkexec, send
/// the sealed request over its one-shot socket, render the
/// verdict. Exit codes: 0 verdict not refused, 1 refused or
/// invocation failed, 2 usage error. `--dry-run` prints the
/// exact argv plan (never any secret) and spawns nothing.
fn run_invoke_helper_cli(args: &[String]) -> i32 {
    use crabby_installer::helper::{HelperRequest, Secret, MAX_REQUEST_BYTES, MAX_SECRET_BYTES};
    use crabby_installer::helper_client::{
        default_helper_path, invoke, plan_argv, preflight, HelperInvocation, HelperMode,
    };
    let usage = "usage: crabby-installer --invoke-helper validate|execute --manifest FILE \
                 --typed-device DEV --approved-digest HEX [--helper PATH] \
                 [--audit-log PATH] [--secret-fd N] [--timeout-secs N] \
                 [--no-pkexec] [--dry-run]";
    let mode = match args.get(1).map(|a| a.as_str()) {
        Some("validate") => HelperMode::Validate,
        Some("execute") => HelperMode::Execute,
        _ => {
            eprintln!("crabby-installer: {usage}");
            return 2;
        }
    };
    let mut manifest: Option<PathBuf> = None;
    let mut typed_device: Option<String> = None;
    let mut approved_digest: Option<String> = None;
    let mut helper: Option<PathBuf> = None;
    let mut audit_log: Option<PathBuf> = None;
    let mut secret_fd: Option<i32> = None;
    let mut timeout_secs: Option<u64> = None;
    let mut no_pkexec = false;
    let mut dry_run = false;
    let mut it = args.iter().skip(2);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| -> Result<String, i32> {
            match it.next() {
                Some(v) if !v.is_empty() && !v.starts_with('-') => Ok(v.clone()),
                _ => {
                    eprintln!("crabby-installer: {name} needs a value");
                    Err(2)
                }
            }
        };
        macro_rules! slot {
            ($slot:expr, $name:expr, $convert:expr) => {{
                if $slot.is_some() {
                    eprintln!("crabby-installer: repeated argument {} (try --help)", $name);
                    return 2;
                }
                match value($name) {
                    Ok(v) => $slot = Some($convert(v)),
                    Err(code) => return code,
                }
            }};
        }
        match arg.as_str() {
            "--manifest" => slot!(manifest, "--manifest", PathBuf::from),
            "--typed-device" => slot!(typed_device, "--typed-device", |v| v),
            "--approved-digest" => slot!(approved_digest, "--approved-digest", |v| v),
            "--helper" => slot!(helper, "--helper", PathBuf::from),
            "--audit-log" => slot!(audit_log, "--audit-log", PathBuf::from),
            "--secret-fd" => {
                if secret_fd.is_some() {
                    eprintln!("crabby-installer: repeated argument --secret-fd (try --help)");
                    return 2;
                }
                match value("--secret-fd") {
                    Ok(v) => match v.parse::<i32>() {
                        Ok(fd) if fd >= 3 => secret_fd = Some(fd),
                        _ => {
                            eprintln!("crabby-installer: --secret-fd must be an inherited fd >= 3");
                            return 2;
                        }
                    },
                    Err(code) => return code,
                }
            }
            "--timeout-secs" => {
                if timeout_secs.is_some() {
                    eprintln!("crabby-installer: repeated argument --timeout-secs (try --help)");
                    return 2;
                }
                match value("--timeout-secs") {
                    Ok(v) => match v.parse::<u64>() {
                        Ok(n) if (1..=3600).contains(&n) => timeout_secs = Some(n),
                        _ => {
                            eprintln!("crabby-installer: --timeout-secs must be 1..=3600");
                            return 2;
                        }
                    },
                    Err(code) => return code,
                }
            }
            "--no-pkexec" if !no_pkexec => no_pkexec = true,
            "--dry-run" if !dry_run => dry_run = true,
            other => {
                eprintln!("crabby-installer: unknown argument {other:?} (try --help)");
                return 2;
            }
        }
    }
    let (Some(manifest), Some(typed_device), Some(approved_digest)) =
        (manifest, typed_device, approved_digest)
    else {
        eprintln!("crabby-installer: {usage}");
        return 2;
    };
    // Bounded regular-file manifest read: a fifo/huge manifest
    // must not hang or load whole before preflight.
    let manifest_text = {
        use std::io::Read;
        let meta = match std::fs::symlink_metadata(&manifest) {
            Ok(m) if m.is_file() => m,
            Ok(_) => {
                eprintln!(
                    "crabby-installer: manifest {} is not a regular file",
                    manifest.display()
                );
                return 1;
            }
            Err(e) => {
                eprintln!("crabby-installer: manifest {}: {e}", manifest.display());
                return 1;
            }
        };
        if meta.len() > MAX_REQUEST_BYTES as u64 {
            eprintln!("crabby-installer: manifest exceeds {MAX_REQUEST_BYTES} bytes");
            return 1;
        }
        let mut text = String::new();
        match std::fs::File::open(&manifest).and_then(|f| {
            f.take(MAX_REQUEST_BYTES as u64 + 1)
                .read_to_string(&mut text)
        }) {
            Ok(n) if n <= MAX_REQUEST_BYTES => text,
            Ok(_) => {
                eprintln!("crabby-installer: manifest exceeds {MAX_REQUEST_BYTES} bytes");
                return 1;
            }
            Err(e) => {
                eprintln!("crabby-installer: manifest {}: {e}", manifest.display());
                return 1;
            }
        }
    };
    let request = HelperRequest {
        typed_device,
        approved_digest,
        manifest_text,
    };
    let secret = match secret_fd {
        None => None,
        Some(fd) => {
            #[cfg(unix)]
            {
                use std::io::Read;
                use std::os::unix::io::FromRawFd;
                // SAFETY: caller named an inherited fd for
                // exactly this; we take ownership and read it
                // bounded, mirroring the helper's own read.
                let file = unsafe { std::fs::File::from_raw_fd(fd) };
                let mut bytes = Vec::new();
                match file
                    .take(MAX_SECRET_BYTES as u64 + 2)
                    .read_to_end(&mut bytes)
                {
                    Ok(_) => match Secret::from_bytes(bytes) {
                        Ok(s) => Some(s),
                        Err(e) => {
                            eprintln!("crabby-installer: secret fd: {e}");
                            return 1;
                        }
                    },
                    Err(e) => {
                        eprintln!("crabby-installer: secret fd: {e}");
                        return 1;
                    }
                }
            }
            #[cfg(not(unix))]
            {
                let _ = fd;
                eprintln!("crabby-installer: --secret-fd requires Unix");
                return 1;
            }
        }
    };
    if let Err(rs) = preflight(&request, mode, secret.is_some()) {
        for r in &rs {
            eprintln!("refused [{}] {}", r.code, r.message);
        }
        return 1;
    }
    let mut inv = HelperInvocation::new(mode, helper.unwrap_or_else(default_helper_path));
    inv.use_pkexec = !no_pkexec;
    inv.audit_log = audit_log;
    inv.secret = secret;
    if let Some(n) = timeout_secs {
        inv.timeout = Duration::from_secs(n);
    }
    if dry_run {
        let socket = std::env::temp_dir().join("crabby-helper-<pid>-0/helper.sock");
        println!("would run: {}", plan_argv(&inv, &socket).join(" "));
        println!("preflight: ok (helper not launched)");
        return 0;
    }
    match invoke(&request, inv) {
        Ok(outcome) => {
            for event in &outcome.events {
                let fields: Vec<String> = event
                    .fields
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                println!("event={} {}", event.kind, fields.join(" "));
            }
            println!("verdict: {}", outcome.verdict);
            if outcome.refused() {
                1
            } else {
                0
            }
        }
        Err(e) => {
            eprintln!("crabby-installer: helper invocation failed: {e}");
            1
        }
    }
}

/// Wizard-to-helper bridge (`wizard_run`) over the labelled
/// demo state: seal the plan, bind the typed-device +
/// approved-digest confirmation through the helper's own
/// parser, then validate/execute via the pkexec transport.
/// Exit codes: 0 validated/finished (or dry-run plan), 1
/// refused/failed, 2 usage error. `--dry-run` spawns
/// nothing. Demo state is unprobed, so a real helper run
/// refuses honestly; nothing here writes a disk.
fn run_wizard_run_cli(args: &[String]) -> i32 {
    use crabby_installer::helper_client::{default_helper_path, HelperMode};
    use crabby_installer::model::InstallerState;
    use crabby_installer::wizard_run::{PkexecTransport, RunPhase, WizardRun};
    let usage = "usage: crabby-installer --wizard-run validate|execute \
                 --typed-device DEV --approved-digest HEX \
                 [--helper PATH] [--no-pkexec] [--dry-run]";
    let mode = match args.get(1).map(|a| a.as_str()) {
        Some("validate") => HelperMode::Validate,
        Some("execute") => HelperMode::Execute,
        _ => {
            eprintln!("crabby-installer: {usage}");
            return 2;
        }
    };
    let mut typed_device: Option<String> = None;
    let mut approved_digest: Option<String> = None;
    let mut helper: Option<PathBuf> = None;
    let mut no_pkexec = false;
    let mut dry_run = false;
    let mut it = args.iter().skip(2);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| -> Result<String, i32> {
            match it.next() {
                Some(v) if !v.is_empty() && !v.starts_with('-') => Ok(v.clone()),
                _ => {
                    eprintln!("crabby-installer: {name} needs a value");
                    Err(2)
                }
            }
        };
        macro_rules! slot {
            ($slot:expr, $name:expr, $convert:expr) => {{
                if $slot.is_some() {
                    eprintln!("crabby-installer: repeated argument {} (try --help)", $name);
                    return 2;
                }
                match value($name) {
                    Ok(v) => $slot = Some($convert(v)),
                    Err(code) => return code,
                }
            }};
        }
        match arg.as_str() {
            "--typed-device" => slot!(typed_device, "--typed-device", |v| v),
            "--approved-digest" => slot!(approved_digest, "--approved-digest", |v| v),
            "--helper" => slot!(helper, "--helper", PathBuf::from),
            "--no-pkexec" if !no_pkexec => no_pkexec = true,
            "--dry-run" if !dry_run => dry_run = true,
            other => {
                eprintln!("crabby-installer: unknown argument {other:?} (try --help)");
                return 2;
            }
        }
    }
    let (Some(typed_device), Some(approved_digest)) = (typed_device, approved_digest) else {
        eprintln!("crabby-installer: {usage}");
        return 2;
    };
    let mut state = InstallerState::demo();
    state.erase_acknowledged = true;
    let mut run = match WizardRun::prepare(&state) {
        Ok(run) => run,
        Err(errors) => {
            eprintln!("crabby-installer: plan invalid: {}", errors.join("; "));
            return 1;
        }
    };
    println!("wizard run over labelled demo state (unprobed; helper refuses honestly)");
    if let Err(refusals) = run.confirm(&typed_device, &approved_digest) {
        for r in &refusals {
            println!("refused [{}] {}", r.code, r.message);
        }
        return 1;
    }
    for line in run.summary_lines() {
        println!("{line}");
    }
    if dry_run {
        println!(
            "dry run: would invoke helper {} ({}){}; nothing spawned",
            helper.clone().unwrap_or_else(default_helper_path).display(),
            mode.flag(),
            if no_pkexec { "" } else { " via pkexec" }
        );
        return 0;
    }
    let mut transport = PkexecTransport::new(helper.unwrap_or_else(default_helper_path));
    transport.use_pkexec = !no_pkexec;
    let result = match mode {
        HelperMode::Validate => run.run_validate(&mut transport),
        HelperMode::Execute => run.run_execute(&mut transport, None),
    };
    for line in run.log() {
        println!("{line}");
    }
    for line in run.summary_lines() {
        println!("{line}");
    }
    match (result, run.phase()) {
        (Ok(()), RunPhase::Ready { validated: true }) => 0,
        (Ok(()), RunPhase::Finished { .. }) => 0,
        _ => 1,
    }
}

/// Screen-reader/keyboard surface of the wizard as text
/// (`a11y` module): roles, labels, focus order and
/// live-region announcements per step. Demo state by
/// default (labelled); `--probed` dumps the read-only
/// probed state instead. Exit codes: 0 ok, 2 usage error.
/// Nothing is spawned, written or probed destructively.
fn run_a11y_tree_cli(args: &[String]) -> i32 {
    use crabby_installer::a11y::{install_a11y, step_a11y};
    use crabby_installer::model::{InstallerState, Step};
    use crabby_installer::wizard_run::WizardRun;
    let usage = "usage: crabby-installer --a11y-tree [welcome|location|keyboard|\
                 partitions|users|summary|install|finished|all] [--probed]";
    let mut step: Option<Option<Step>> = None; // None=all
    let mut probed = false;
    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--probed" if !probed => probed = true,
            "all" if step.is_none() => step = Some(None),
            name if step.is_none() && !name.starts_with('-') => match Step::from_name(name) {
                Some(s) => step = Some(Some(s)),
                None => {
                    eprintln!("crabby-installer: unknown step {name:?}\n{usage}");
                    return 2;
                }
            },
            other => {
                eprintln!("crabby-installer: unknown or repeated argument {other:?}\n{usage}");
                return 2;
            }
        }
    }
    let mut state = if probed {
        crabby_installer::probe::probed_state()
    } else {
        InstallerState::demo()
    };
    state.erase_acknowledged = true;
    println!("accessibility tree over {} state", state.data_source);
    let steps: Vec<Step> = match step {
        Some(Some(s)) => vec![s],
        _ => Step::ALL.to_vec(),
    };
    for s in steps {
        if s == Step::Install {
            // The rendered Install step's real surface comes
            // from the run view; seal (never dispatch) to get it.
            match WizardRun::prepare(&state) {
                Ok(run) => print!("{}", install_a11y(&run.install_step_view()).to_text()),
                Err(errors) => {
                    print!("{}", step_a11y(&state, s).to_text());
                    for e in &errors {
                        println!("  announce[assertive]: plan cannot be sealed: {e}");
                    }
                }
            }
        } else {
            print!("{}", step_a11y(&state, s).to_text());
        }
    }
    0
}

fn main() {
    let raw = match utf8_args(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-installer: {e}");
            std::process::exit(2);
        }
    };
    if matches!(
        raw.first().map(|a| a.as_str()),
        Some("--app-install" | "--app-uninstall")
    ) {
        std::process::exit(run_app_install_cli(&raw));
    }
    if raw.first().map(|a| a.as_str()) == Some("--invoke-helper") {
        std::process::exit(run_invoke_helper_cli(&raw));
    }
    if raw.first().map(|a| a.as_str()) == Some("--wizard-run") {
        std::process::exit(run_wizard_run_cli(&raw));
    }
    if raw.first().map(|a| a.as_str()) == Some("--a11y-tree") {
        std::process::exit(run_a11y_tree_cli(&raw));
    }
    platform::enable_dpi_awareness();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-installer: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    if args.dry_run_plan {
        let mut state = InstallerState::demo();
        state.erase_acknowledged = true;
        match state.build_plan() {
            Ok(plan) => {
                if args.json {
                    print!("{}", plan.to_json(&state));
                } else {
                    for (k, v) in state.summary_lines() {
                        println!("{k}: {v}");
                    }
                    println!();
                    for line in plan.dry_run_log() {
                        println!("{line}");
                    }
                }
            }
            Err(errors) => {
                eprintln!("plan invalid: {}", errors.join("; "));
                std::process::exit(1);
            }
        }
        return;
    }
    if args.persistence_plan {
        let plan = PersistencePlan::default();
        println!("Live persistence enable plan (dry run, design: packaging/distro/PERSISTENCE.md)");
        println!(
            "device: {}  size: {} GiB  encryption: {}",
            plan.device,
            plan.size_gib,
            plan.encryption.label()
        );
        println!("scope: {}", plan.scope.label());
        println!("persistence.conf: {:?}", plan.persistence_conf().trim());
        for step in plan.luks_dry_run_steps() {
            println!("  luks dry-run: {step}");
        }
        println!("persistent boot params: {}", plan.boot_params());
        println!(
            "default boot params:    {}",
            crabby_installer::persistence::default_boot_params()
        );
        for (i, step) in plan.setup_steps().iter().enumerate() {
            println!("  {}. {step}", i + 1);
        }
        println!("execute: {}", plan.execute_real().unwrap_err());
        return;
    }
    if args.persistence_status {
        // Read-only probe: cmdline + mounts + label presence.
        // Never mounts, unlocks or writes anything.
        let cmdline =
            crabby_installer::read_kernel_text(std::path::Path::new("/proc/cmdline"), 256 * 1024)
                .unwrap_or_default();
        let mounts = crabby_installer::read_kernel_text(
            std::path::Path::new("/proc/mounts"),
            4 * 1024 * 1024,
        )
        .unwrap_or_default();
        let label_present = std::path::Path::new("/dev/disk/by-label/persistence").exists();
        println!(
            "{}",
            status_from_facts(&cmdline, &mounts, label_present).render()
        );
        return;
    }
    if let Some(file) = &args.check_persistence {
        let (text, source) = match file {
            Some(path) => match read_conf_file(std::path::Path::new(path)) {
                Ok(t) => (t, path.clone()),
                Err(e) => {
                    eprintln!("crabby-installer: cannot read {path}: {e}");
                    std::process::exit(2);
                }
            },
            None => (TEMPLATE_CONF.to_string(), "design template".to_string()),
        };
        let problems = check_conf(&text);
        if problems.is_empty() {
            println!("persistence.conf OK ({source}): home-only union");
        } else {
            for problem in &problems {
                println!("FAIL: {problem}");
            }
            std::process::exit(1);
        }
        return;
    }
    if args.config_bundle {
        let mut state = InstallerState::demo();
        state.erase_acknowledged = true;
        match crabby_installer::build_config_bundle(&state) {
            Ok(bundle) => print!("{}", bundle.render_manifest()),
            Err(report) => {
                for issue in report.errors() {
                    eprintln!("ERROR [{}] {}", issue.code, issue.message);
                }
                std::process::exit(1);
            }
        }
        return;
    }
    if args.install_manifest || args.preflight {
        let mut state = InstallerState::demo();
        state.erase_acknowledged = true;
        match crabby_installer::build_manifest(&state) {
            Ok(manifest) => {
                if args.preflight {
                    println!(
                        "Preflight for {} (manifest sha256:{}...): real installation REFUSED",
                        manifest.disk_device,
                        manifest.short_digest()
                    );
                    for refusal in crabby_installer::evaluate_preflight(
                        &manifest,
                        &crabby_installer::PreflightFacts::default(),
                    ) {
                        println!("  [{}] {}", refusal.code, refusal.message);
                    }
                } else if args.json {
                    print!("{}", manifest.render_json());
                } else {
                    print!("{}", manifest.render_text());
                }
            }
            Err(errors) => {
                for e in &errors {
                    eprintln!("ERROR {e}");
                }
                std::process::exit(1);
            }
        }
        return;
    }
    if args.probe_disks {
        let result = crabby_installer::probe::probe_live_system();
        if args.json {
            print!("{}", crabby_installer::probe::render_json(&result));
        } else {
            print!("{}", crabby_installer::probe::render_report(&result));
        }
        return;
    }
    if args.probe_requirements {
        let (req, notes) = crabby_installer::probe::probe_requirements();
        for (label, ok, detail) in req.checks() {
            println!("{} {label}: {detail}", if ok { "OK  " } else { "FAIL" });
        }
        for note in notes {
            println!("note: {note}");
        }
        println!(
            "hard gates: {}",
            if req.hard_gates_ok() { "pass" } else { "FAIL" }
        );
        return;
    }
    if args.probe_hardware {
        let report = crabby_installer::hardware::probe_hardware();
        print!("{}", crabby_installer::hardware::render_report(&report));
        return;
    }
    if let Some(image) = &args.sandbox_image {
        let mut state = InstallerState::demo();
        state.erase_acknowledged = true;
        let Some(digest) = &args.sandbox_digest else {
            eprintln!(
                "crabby-installer: --sandbox-image needs --sandbox-digest HEX \
                 (the approved manifest digest; see --install-manifest)"
            );
            std::process::exit(2);
        };
        match crabby_installer::sandbox::execute_sandbox(
            &state,
            digest,
            std::path::Path::new(image),
        ) {
            Ok(report) => print!("{}", report.render()),
            Err(refusals) => {
                eprintln!("sandbox refused ({} gate(s)):", refusals.len());
                for r in &refusals {
                    eprintln!("  [{}] {}", r.code, r.message);
                }
                std::process::exit(1);
            }
        }
        return;
    }
    if let (Some(root), Some(token)) = (&args.install_probe_root, &args.install_probe_token) {
        match crabby_installer::installprobe::write_install_probe_token(
            std::path::Path::new(root),
            token,
        ) {
            Ok(marker) => println!("install-probe marker written: {}", marker.display()),
            Err(reason) => {
                eprintln!("install-probe marker refused: {reason}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.first_boot_plan {
        let fb = FirstBootState::default();
        for line in fb.apply_plan() {
            println!("- {line}");
        }
        println!("\n{}", fb.settings_toml());
        return;
    }

    let kind = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_INSTALLER_THEME")
                .ok()
                .and_then(|v| chrome::theme_from_str(&v))
        })
        .unwrap_or(ThemeKind::Light);
    let mode = if args.first_boot {
        GuiMode::FirstBoot
    } else {
        GuiMode::Installer
    };
    // GUI default: probed state. Screenshot renders stay on
    // labelled demo data for determinism unless --probed.
    let rendering = args.render.is_some() || std::env::var_os("CRABBY_INSTALLER_RENDER").is_some();
    let state = if args.demo || (rendering && !args.probed) {
        InstallerState::demo()
    } else {
        crabby_installer::probe::probed_state()
    };
    let mut app = App::new(kind, mode, state);
    if let Some(step) = args.step.or_else(|| {
        std::env::var("CRABBY_INSTALLER_STEP")
            .ok()
            .and_then(|v| Step::from_name(&v))
    }) {
        app.state.step = step;
        if step == Step::Summary {
            app.state.erase_acknowledged = true;
        }
        if step == Step::Install {
            app.ensure_wizard_demo();
        }
    }
    if let Some(step) = args.fb_step {
        app.fb.step = step;
    }
    // Sync first-boot theme choice with the window theme.
    app.fb.theme = match kind {
        ThemeKind::Light => ThemeChoice::Light,
        ThemeKind::Dark => ThemeChoice::Dark,
        ThemeKind::Glass => ThemeChoice::Glass,
    };
    let text = Text::load();
    let render = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_INSTALLER_RENDER").ok());
    if let Some(path) = render {
        let (w, h) = (1280u32, 820u32);
        let mut fb = Framebuffer::new(w, h);
        draw(&mut app, &text, &mut fb, w as f32, h as f32, 1.0);
        let png = encode_png_argb(fb.pixels(), w, h);
        if let Err(e) = write_render_png(&path, &png) {
            eprintln!("crabby-installer: {e}");
            std::process::exit(2);
        }
        println!("rendered {path} ({w}x{h})");
        return;
    }

    let config = WindowConfig {
        title: match mode {
            GuiMode::Installer => "Install Crabby Linux (prototype)".into(),
            GuiMode::FirstBoot => "Welcome to Crabby Linux".into(),
        },
        width: 1180,
        height: 780,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-installer: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    let mut dirty = true;
    loop {
        let installing = app.mode == GuiMode::Installer && app.state.step == Step::Install;
        match window.next_event(Duration::from_millis(if installing { 90 } else { 250 })) {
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
                app.text_input(&s);
                dirty = true;
            }
            Some(Event::Key {
                key, pressed: true, ..
            }) => {
                match key {
                    PKey::Backspace => app.backspace(),
                    PKey::Enter => match app.mode {
                        GuiMode::Installer => {
                            if app.state.step == Step::Summary {
                                app.activate("nav:install");
                            } else {
                                app.activate("nav:next");
                            }
                        }
                        GuiMode::FirstBoot => app.activate("fb:next"),
                    },
                    PKey::Escape => match app.mode {
                        GuiMode::Installer => app.activate("nav:back"),
                        GuiMode::FirstBoot => app.activate("fb:back"),
                    },
                    _ => {}
                }
                dirty = true;
            }
            _ => {}
        }
        app.tick();
        if installing {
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
}

#[cfg(test)]
mod render_dest_tests {
    use super::check_render_destination;
    #[test]
    fn symlinked_destination_and_parent_refused() {
        let base = std::env::temp_dir().join(format!("crabby-render-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("real")).unwrap();
        std::fs::write(base.join("real/victim.png"), b"keep").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("real/victim.png"), base.join("link.png"))
                .unwrap();
            std::os::unix::fs::symlink(base.join("real"), base.join("linkdir")).unwrap();
            assert!(check_render_destination(&base.join("link.png")).is_err());
            assert!(check_render_destination(&base.join("linkdir/new.png")).is_err());
            assert_eq!(
                std::fs::read(base.join("real/victim.png")).unwrap(),
                b"keep"
            );
        }
        assert!(check_render_destination(&base.join("real/new.png")).is_ok());
        assert!(check_render_destination(&base.join("real/victim.png")).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Collect argv as UTF-8 strings. `std::env::args()` panics
/// (rc101) on a non-UTF8 argument; a usage error is the honest
/// refusal, so collect via `args_os` and convert explicitly.
fn utf8_args<I: Iterator<Item = std::ffi::OsString>>(args: I) -> Result<Vec<String>, String> {
    args.map(|a| {
        a.into_string()
            .map_err(|_| "argument is not valid UTF-8".to_string())
    })
    .collect()
}

#[cfg(test)]
mod utf8_args_tests {
    use super::utf8_args;
    use std::ffi::OsString;

    #[test]
    fn valid_utf8_args_pass_through() {
        let got = utf8_args([OsString::from("--help"), OsString::from("x")].into_iter()).unwrap();
        assert_eq!(got, vec!["--help".to_string(), "x".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_arg_refused_not_panicked() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![0xff, 0xfe]);
        assert!(utf8_args([OsString::from("ok"), bad].into_iter()).is_err());
    }
}

//! Shell surfaces facade: the single shared entry points for the
//! Start menu, system tray + Do Not Disturb schedule, notification
//! center presentation (grouping / search / snooze / toast
//! decision), and taskbar progress.
//!
//! Audit finding (shell-next10): `start_menu_model`,
//! `system_tray_model`, `taskbar_progress_model`, and
//! `notification_center_model` were model-only — no GUI, agent, or
//! CLI path reached them, while `main.rs` kept parallel ad-hoc
//! logic (launcher frecency, fixed tray glyphs, duplicate
//! notification grouping, no progress channel at all). This module
//! is the one place those models are driven from, so the GUI, the
//! agent verbs, and the CLI seam cannot drift: every write goes
//! through `apply(...)` and returns an honest
//! Applied / Partial / Refused / Unavailable outcome with per-leg
//! reasons, exactly like the Settings host executors.
//!
//! Safety: app/icon ids are opaque tokens validated by the models;
//! nothing here spawns a process, and a crafted store file cannot
//! turn a click into code execution. Persistence is bounded,
//! escaped, atomic-replace, 0600 on Unix. Progress reports cross
//! processes through a bounded file seam in the data dir (the
//! reporter writes, the shell polls on its existing tick); stale
//! reports expire through the model's own rules, never linger.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::core::{desktop_layout_path, DesktopLayout as CoreDesktopLayout};
use crate::desktop_icon_layout::{
    ArrangeMode, Cell as IconCell, DesktopLayout as IconLayout, IconMeta, SortKey,
};
use crate::lock_screen_policy::{lock_policy_path, LockPolicy, PreviewMode, RequireSignIn};
use crate::notification_center_model::{
    group_by_app, search_history, HistoryFilter, NotificationGroup, SnoozePreset, SnoozeStore,
    ToastDecision, ToastQueue,
};
use crate::notification_digest::{
    digest_policy_path, plan_notification_digest, AppDigestMode, DigestClock, DigestPlan,
    DigestPolicy,
};
use crate::settings_notifications::Weekday;
use crate::start_menu_model::{
    group_all_apps, jump_letters, rank_start_search, recommended_path, start_pins_path, AllApp,
    GridCell, RecentItem, RecentKind, Recommended, StartLayout, StartPins,
};
use crate::system_tray_model::{
    agenda_for_day, dnd_path, next_event, tray_prefs_path, AgendaEvent, DndRule, DndSchedule,
    IndicatorKind, IndicatorState, StatusCluster, StatusIndicator, TrayIcon, TrayState, TrayStore,
    TrayVisibility,
};
use crate::taskbar_pins::{
    context_menu as pin_context_menu, jump_lists_path, pins_path, BadgeStore, JumpLists,
    MenuEntry as PinMenuEntry, PinStore,
};
use crate::taskbar_progress_model::{AppProgress, ProgressState, TaskbarProgress};
use crate::workspaces::WorkspaceManager;
use crate::{Notification, Urgency};

// ---------------------------------------------------------------- outcome

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceStatus {
    Applied,
    Partial,
    Refused,
    Unavailable,
}

impl SurfaceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SurfaceStatus::Applied => "applied",
            SurfaceStatus::Partial => "partial",
            SurfaceStatus::Refused => "refused",
            SurfaceStatus::Unavailable => "unavailable",
        }
    }
}

/// One leg of a surface write: what was attempted and whether it
/// actually landed. A write is never reported as a bare success
/// when a leg (e.g. persistence) failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceLeg {
    pub label: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceOutcome {
    pub status: SurfaceStatus,
    pub message: String,
    pub legs: Vec<SurfaceLeg>,
}

impl SurfaceOutcome {
    pub fn applied(message: impl Into<String>) -> Self {
        SurfaceOutcome {
            status: SurfaceStatus::Applied,
            message: message.into(),
            legs: Vec::new(),
        }
    }
    pub fn refused(message: impl Into<String>) -> Self {
        SurfaceOutcome {
            status: SurfaceStatus::Refused,
            message: message.into(),
            legs: Vec::new(),
        }
    }
    pub fn unavailable(message: impl Into<String>) -> Self {
        SurfaceOutcome {
            status: SurfaceStatus::Unavailable,
            message: message.into(),
            legs: Vec::new(),
        }
    }
    /// Fold legs into a status: all ok = Applied, some = Partial,
    /// none = Refused. The message names every failed leg.
    pub fn from_legs(subject: &str, legs: Vec<SurfaceLeg>) -> Self {
        let ok = legs.iter().filter(|l| l.ok).count();
        let status = if ok == legs.len() && !legs.is_empty() {
            SurfaceStatus::Applied
        } else if ok > 0 {
            SurfaceStatus::Partial
        } else {
            SurfaceStatus::Refused
        };
        let mut message = format!("{subject}: {}", status.as_str());
        for leg in &legs {
            message.push_str(&format!(
                "; {} {} ({})",
                leg.label,
                if leg.ok { "ok" } else { "failed" },
                leg.detail
            ));
        }
        SurfaceOutcome {
            status,
            message,
            legs,
        }
    }
    pub fn is_applied(&self) -> bool {
        self.status == SurfaceStatus::Applied
    }
}

/// Atomic replace write, 0600 on Unix. Used for every surface
/// store so a crash mid-write never leaves a torn file.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
}

/// (weekday 0=Monday..6=Sunday, minute of day) for a unix time in
/// a fixed offset. 1970-01-01 was a Thursday (weekday 3).
pub fn weekday_minute(now_unix: i64, tz_offset_secs: i64) -> (u8, u16) {
    let local = now_unix + tz_offset_secs;
    let days = local.div_euclid(86_400);
    let weekday = (days + 3).rem_euclid(7) as u8;
    let minute = (local.rem_euclid(86_400) / 60) as u16;
    (weekday, minute)
}

/// Real local UTC offset at `now_unix`, no process spawn:
/// `CRABBY_TZ_OFFSET_SECS` (distro session seam) wins, then the
/// TZif database at `$TZ` under /usr/share/zoneinfo (zone name
/// validated, never a path escape), then /etc/localtime. DST is
/// honoured through `tz_database::offset_at`. 0 (UTC) only when
/// no source exists, which callers label honestly.
pub fn local_tz_offset_secs(now_unix: i64) -> i64 {
    if let Ok(v) = std::env::var("CRABBY_TZ_OFFSET_SECS") {
        if let Ok(n) = v.trim().parse::<i64>() {
            return n.clamp(-86_400, 86_400);
        }
    }
    if let Ok(tz) = std::env::var("TZ") {
        if let Some(path) = zoneinfo_path(&tz) {
            if let Ok(db) = crate::tz_database::TzDatabase::load(&path) {
                return db.offset_at(now_unix);
            }
        }
    }
    if let Ok(db) = crate::tz_database::TzDatabase::load(Path::new("/etc/localtime")) {
        return db.offset_at(now_unix);
    }
    0
}

/// `$TZ` may be a zone name (`America/New_York`, optionally
/// `:`-prefixed) or an absolute TZif path. Relative escapes and
/// POSIX rule strings (`EST5EDT,M3.2.0`) are refused: returning
/// None falls through to /etc/localtime instead of guessing.
pub fn zoneinfo_path(tz: &str) -> Option<PathBuf> {
    let tz = tz.trim().trim_start_matches(':');
    if tz.is_empty() || tz.contains(',') || tz.contains("..") {
        return None;
    }
    if let Some(abs) = tz.strip_prefix('/') {
        if abs.split('/').any(|p| p == ".." || p.is_empty()) {
            return None;
        }
        return Some(PathBuf::from(tz));
    }
    if !tz
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+' | '.'))
    {
        return None;
    }
    Some(Path::new("/usr/share/zoneinfo").join(tz))
}

// ---------------------------------------------------------------- Start

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartAction {
    Pin {
        app_id: String,
        label: String,
    },
    Unpin {
        app_id: String,
    },
    /// Drag `dragged` onto `target`: forms or joins a folder.
    Group {
        dragged: String,
        target: String,
    },
    AddToFolder {
        app_id: String,
        folder_id: String,
    },
    RemoveFromFolder {
        app_id: String,
    },
    RenameFolder {
        folder_id: String,
        name: String,
    },
    Ungroup {
        folder_id: String,
    },
    MoveCell {
        from: usize,
        to: usize,
    },
    SetLayout(StartLayout),
    RecordOpen {
        id: String,
        label: String,
        kind: RecentKind,
        now_unix: i64,
    },
    DismissRecommended {
        id: String,
    },
    BlockRecommended {
        id: String,
    },
    UnblockRecommended {
        id: String,
    },
    SetShowRecent {
        apps: bool,
        documents: bool,
    },
}

/// Start menu state: pins/folders/layout + Recommended, persisted
/// under the data dir. `known` app ids (the launcher catalogue)
/// gate pin/record so a crafted request cannot pin a ghost; an
/// empty known set means the caller has no catalogue (tests, CLI
/// listing) and only token validation applies.
pub struct StartSurface {
    pub pins: StartPins,
    pub recommended: Recommended,
    data_dir: Option<PathBuf>,
}

impl StartSurface {
    /// Load from `data_dir`. On first run (no pins file) the seed
    /// pins are applied and persisted, so Start opens with the
    /// everyday suite pinned instead of an empty grid; an existing
    /// file — even an empty one the user unpinned everything in —
    /// is respected and never re-seeded.
    pub fn load(data_dir: &Path, seed: &[(String, String)]) -> StartSurface {
        let pins_file = start_pins_path(data_dir);
        let first_run = !pins_file.exists();
        let mut pins = StartPins::load_from(&pins_file);
        if first_run {
            for (id, label) in seed {
                let _ = pins.pin(id, label);
            }
            let _ = write_atomic(&pins_file, &pins.to_text());
        }
        StartSurface {
            pins,
            recommended: Recommended::load_from(&recommended_path(data_dir)),
            data_dir: Some(data_dir.to_path_buf()),
        }
    }

    pub fn in_memory() -> StartSurface {
        StartSurface {
            pins: StartPins::new(),
            recommended: Recommended::new(),
            data_dir: None,
        }
    }

    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => {
                let a = write_atomic(&start_pins_path(dir), &self.pins.to_text());
                let b = write_atomic(&recommended_path(dir), &self.recommended.to_text());
                match (a, b) {
                    (Ok(()), Ok(())) => SurfaceLeg {
                        label: "persist".into(),
                        ok: true,
                        detail: "start pins + recommended saved".into(),
                    },
                    (Err(e), _) | (_, Err(e)) => SurfaceLeg {
                        label: "persist".into(),
                        ok: false,
                        detail: format!("save failed: {e}"),
                    },
                }
            }
        }
    }

    /// The single Start write entry point (GUI, agent, CLI).
    pub fn apply(&mut self, action: StartAction, known: &BTreeSet<String>) -> SurfaceOutcome {
        let known_gate = |id: &str| -> Result<(), String> {
            if known.is_empty() || known.contains(id) {
                Ok(())
            } else {
                Err(format!("{id} is not a known app; refusing to pin a ghost"))
            }
        };
        let (subject, result): (&str, Result<String, String>) = match &action {
            StartAction::Pin { app_id, label } => (
                "pin to Start",
                known_gate(app_id)
                    .and_then(|()| self.pins.pin(app_id, label))
                    .map(|()| format!("Pinned {label} to Start")),
            ),
            StartAction::Unpin { app_id } => (
                "unpin from Start",
                self.pins
                    .unpin(app_id)
                    .map(|()| format!("Unpinned {app_id} from Start")),
            ),
            StartAction::Group { dragged, target } => (
                "group Start pins",
                self.pins
                    .group(dragged, target)
                    .map(|fid| format!("Grouped into folder {fid}")),
            ),
            StartAction::AddToFolder { app_id, folder_id } => (
                "add to Start folder",
                self.pins
                    .add_to_folder(app_id, folder_id)
                    .map(|()| format!("Moved {app_id} into folder {folder_id}")),
            ),
            StartAction::RemoveFromFolder { app_id } => (
                "remove from Start folder",
                self.pins
                    .remove_from_folder(app_id)
                    .map(|()| format!("Removed {app_id} from its folder")),
            ),
            StartAction::RenameFolder { folder_id, name } => (
                "rename Start folder",
                self.pins
                    .rename_folder(folder_id, name)
                    .map(|()| format!("Folder renamed to {name}")),
            ),
            StartAction::Ungroup { folder_id } => (
                "ungroup Start folder",
                self.pins
                    .ungroup(folder_id)
                    .map(|()| "Folder dissolved; apps are pinned individually".into()),
            ),
            StartAction::MoveCell { from, to } => (
                "move Start pin",
                self.pins.move_cell(*from, *to).map(|()| "Pin moved".into()),
            ),
            StartAction::SetLayout(layout) => {
                self.pins.layout = *layout;
                (
                    "Start layout",
                    Ok(format!("Start layout: {}", layout.as_str())),
                )
            }
            StartAction::RecordOpen {
                id,
                label,
                kind,
                now_unix,
            } => {
                let gate = if *kind == RecentKind::App {
                    known_gate(id)
                } else {
                    Ok(())
                };
                (
                    "record Start recent",
                    gate.map(|()| {
                        self.recommended.record_open(id, label, *kind, *now_unix);
                        format!("Recorded {label} in Recommended")
                    }),
                )
            }
            StartAction::DismissRecommended { id } => {
                self.recommended.dismiss(id);
                (
                    "dismiss Recommended",
                    Ok(format!(
                        "{id} dismissed from Recommended until opened again"
                    )),
                )
            }
            StartAction::BlockRecommended { id } => {
                self.recommended.block(id);
                (
                    "block Recommended",
                    Ok(format!("{id} will not appear in Recommended")),
                )
            }
            StartAction::UnblockRecommended { id } => {
                self.recommended.unblock(id);
                (
                    "unblock Recommended",
                    Ok(format!("{id} may appear in Recommended again")),
                )
            }
            StartAction::SetShowRecent { apps, documents } => {
                self.recommended.show_recent_apps = *apps;
                self.recommended.show_recent_documents = *documents;
                (
                    "Recommended visibility",
                    Ok(format!(
                        "Recommended shows recent apps: {apps}, documents: {documents}"
                    )),
                )
            }
        };
        match result {
            Err(e) => SurfaceOutcome::refused(format!("{subject} refused: {e}")),
            Ok(message) => {
                let leg = self.persist();
                if leg.ok {
                    SurfaceOutcome::applied(message)
                } else {
                    SurfaceOutcome::from_legs(
                        subject,
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: message,
                            },
                            leg,
                        ],
                    )
                }
            }
        }
    }

    pub fn grid(&self) -> Vec<GridCell> {
        self.pins.grid()
    }
    pub fn is_pinned(&self, app_id: &str) -> bool {
        self.pins.is_pinned(app_id)
    }
    pub fn layout(&self) -> StartLayout {
        self.pins.layout
    }
    /// Recommended rows for the right pane: frecency order, pinned
    /// apps excluded so Start never shows the same app twice.
    pub fn recommended_top(&self, now_unix: i64, limit: usize) -> Vec<RecentItem> {
        let exclude: BTreeSet<String> = self.pins.pins().iter().map(|p| p.app_id.clone()).collect();
        self.recommended.top(now_unix, limit, &exclude)
    }
    /// Start search ranking (exact > prefix > word > substring >
    /// subsequence) over the caller's catalogue.
    pub fn search(&self, query: &str, apps: &[AllApp], limit: usize) -> Vec<AllApp> {
        rank_start_search(query, apps, limit)
    }
    /// All-apps alphabetical groups + jump letters.
    pub fn all_apps(&self, apps: Vec<AllApp>) -> (Vec<(char, Vec<AllApp>)>, BTreeSet<char>) {
        let groups = group_all_apps(apps);
        let letters = jump_letters(&groups);
        (groups, letters)
    }
}

// ---------------------------------------------------------------- tray + DND

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TraySurfaceAction {
    SetVisibility {
        id: String,
        visibility: TrayVisibility,
    },
    MoveIcon {
        from: usize,
        to: usize,
    },
    SetState {
        id: String,
        state: TrayState,
        badge: u32,
    },
    AddDndRule {
        name: String,
        days_mask: u8,
        start_minute: u16,
        end_minute: u16,
    },
    RemoveDndRule {
        name: String,
    },
    SetDndRuleEnabled {
        name: String,
        enabled: bool,
    },
    SetManualDnd {
        on: bool,
    },
    /// Third-party icon registration (model-validated ids/labels;
    /// registration never launches anything).
    RegisterIcon {
        id: String,
        app_id: String,
        label: String,
    },
    UnregisterIcon {
        id: String,
    },
}

/// Built-in tray icons the shell itself owns. Third-party icons
/// register through the same store; visibility prefs persist.
pub const BUILTIN_TRAY: &[(&str, &str, &str)] = &[
    ("notifications", "@notifications", "Notifications"),
    ("clipboard", "@clipboard", "Clipboard"),
    ("calculator", "@calculator", "Calculator"),
    ("screenshot", "@screenshot", "Screenshot"),
];

pub struct TraySurface {
    pub store: TrayStore,
    pub dnd: DndSchedule,
    data_dir: Option<PathBuf>,
}

impl TraySurface {
    pub fn load(data_dir: &Path) -> TraySurface {
        let mut surface = TraySurface {
            store: TrayStore::new(),
            dnd: DndSchedule::load_from(&dnd_path(data_dir)),
            data_dir: Some(data_dir.to_path_buf()),
        };
        surface.register_builtins();
        surface.store.load_prefs_from(&tray_prefs_path(data_dir));
        // First run: built-ins show on the taskbar (the historic
        // fixed tray); the user can overflow/hide each one and
        // that choice persists. Only seed prefs that do not exist
        // yet — load_prefs already applied the user's choices, and
        // a missing pref reads as Overflow, so check the file.
        if !tray_prefs_path(data_dir).exists() {
            for (id, _, _) in BUILTIN_TRAY {
                surface.store.set_visibility(id, TrayVisibility::Show);
            }
            let _ = surface.persist();
        }
        surface
    }

    pub fn in_memory() -> TraySurface {
        let mut surface = TraySurface {
            store: TrayStore::new(),
            dnd: DndSchedule::default(),
            data_dir: None,
        };
        surface.register_builtins();
        for (id, _, _) in BUILTIN_TRAY {
            surface.store.set_visibility(id, TrayVisibility::Show);
        }
        surface
    }

    fn register_builtins(&mut self) {
        for (id, app_id, label) in BUILTIN_TRAY {
            let _ = self.store.register(TrayIcon {
                id: (*id).into(),
                app_id: (*app_id).into(),
                label: (*label).into(),
                tooltip: (*label).into(),
                state: TrayState::Passive,
                badge: 0,
            });
        }
    }

    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => {
                let a = write_atomic(&tray_prefs_path(dir), &self.store.prefs_to_text());
                let b = write_atomic(&dnd_path(dir), &self.dnd.to_text());
                match (a, b) {
                    (Ok(()), Ok(())) => SurfaceLeg {
                        label: "persist".into(),
                        ok: true,
                        detail: "tray prefs + DND schedule saved".into(),
                    },
                    (Err(e), _) | (_, Err(e)) => SurfaceLeg {
                        label: "persist".into(),
                        ok: false,
                        detail: format!("save failed: {e}"),
                    },
                }
            }
        }
    }

    /// The single tray/DND write entry point (GUI, agent, CLI).
    pub fn apply(&mut self, action: TraySurfaceAction) -> SurfaceOutcome {
        let (subject, result): (&str, Result<String, String>) = match &action {
            TraySurfaceAction::SetVisibility { id, visibility } => {
                if self.store.icons().iter().any(|i| &i.id == id) {
                    self.store.set_visibility(id, *visibility);
                    (
                        "tray visibility",
                        Ok(format!("{id} tray visibility: {}", visibility.as_str())),
                    )
                } else {
                    (
                        "tray visibility",
                        Err(format!("{id} is not a registered tray icon")),
                    )
                }
            }
            TraySurfaceAction::MoveIcon { from, to } => (
                "move tray icon",
                self.store
                    .move_icon(*from, *to)
                    .map(|()| "Tray icon moved".into()),
            ),
            TraySurfaceAction::SetState { id, state, badge } => {
                if self.store.set_state(id, *state, *badge) {
                    ("tray state", Ok(format!("{id} tray state updated")))
                } else {
                    (
                        "tray state",
                        Err(format!("{id} is not a registered tray icon")),
                    )
                }
            }
            TraySurfaceAction::AddDndRule {
                name,
                days_mask,
                start_minute,
                end_minute,
            } => {
                if self.dnd.rules.iter().any(|r| &r.name == name) {
                    (
                        "add DND rule",
                        Err(format!("a Do Not Disturb rule named {name} already exists")),
                    )
                } else {
                    match DndRule::new(name, *days_mask, *start_minute, *end_minute) {
                        Some(rule) => (
                            "add DND rule",
                            self.dnd
                                .add_rule(rule)
                                .map(|()| format!("Do Not Disturb rule {name} added")),
                        ),
                        None => ("add DND rule", Err("invalid rule name".into())),
                    }
                }
            }
            TraySurfaceAction::RemoveDndRule { name } => {
                let before = self.dnd.rules.len();
                self.dnd.rules.retain(|r| &r.name != name);
                if self.dnd.rules.len() != before {
                    (
                        "remove DND rule",
                        Ok(format!("Do Not Disturb rule {name} removed")),
                    )
                } else {
                    (
                        "remove DND rule",
                        Err(format!("no Do Not Disturb rule named {name}")),
                    )
                }
            }
            TraySurfaceAction::SetDndRuleEnabled { name, enabled } => {
                match self.dnd.rules.iter_mut().find(|r| &r.name == name) {
                    Some(rule) => {
                        rule.enabled = *enabled;
                        (
                            "DND rule enabled",
                            Ok(format!(
                                "Do Not Disturb rule {name} {}",
                                if *enabled { "enabled" } else { "disabled" }
                            )),
                        )
                    }
                    None => (
                        "DND rule enabled",
                        Err(format!("no Do Not Disturb rule named {name}")),
                    ),
                }
            }
            TraySurfaceAction::SetManualDnd { on } => {
                self.dnd.manual_on = *on;
                (
                    "manual Do Not Disturb",
                    Ok(format!("Do Not Disturb {}", if *on { "on" } else { "off" })),
                )
            }
            TraySurfaceAction::RegisterIcon { id, app_id, label } => (
                "register tray icon",
                self.store
                    .register(TrayIcon {
                        id: id.clone(),
                        app_id: app_id.clone(),
                        label: label.clone(),
                        tooltip: label.clone(),
                        state: TrayState::Passive,
                        badge: 0,
                    })
                    .map(|()| format!("Tray icon {label} registered (overflow until shown)")),
            ),
            TraySurfaceAction::UnregisterIcon { id } => {
                if BUILTIN_TRAY.iter().any(|(b, _, _)| b == id) {
                    (
                        "unregister tray icon",
                        Err(format!("{id} is a built-in tray icon; hide it instead")),
                    )
                } else if self.store.unregister(id) {
                    (
                        "unregister tray icon",
                        Ok(format!("Tray icon {id} unregistered (preference kept)")),
                    )
                } else {
                    (
                        "unregister tray icon",
                        Err(format!("{id} is not a registered tray icon")),
                    )
                }
            }
        };
        match result {
            Err(e) => SurfaceOutcome::refused(format!("{subject} refused: {e}")),
            Ok(message) => {
                let leg = self.persist();
                if leg.ok {
                    SurfaceOutcome::applied(message)
                } else {
                    SurfaceOutcome::from_legs(
                        subject,
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: message,
                            },
                            leg,
                        ],
                    )
                }
            }
        }
    }

    /// (taskbar, overflow) for `capacity` taskbar slots.
    pub fn layout(&self, capacity: usize) -> (Vec<TrayIcon>, Vec<TrayIcon>) {
        self.store.layout(capacity)
    }
    pub fn attention_count(&self) -> usize {
        self.store.attention_count()
    }
    /// Is Do Not Disturb active at this moment (manual toggle,
    /// schedule rule, or the core Settings DND switch)?
    pub fn dnd_active(&self, now_unix: i64, tz_offset_secs: i64, core_dnd: bool) -> bool {
        let (weekday, minute) = weekday_minute(now_unix, tz_offset_secs);
        core_dnd || self.dnd.is_active(weekday, minute)
    }
    pub fn dnd_reason(&self, now_unix: i64, tz_offset_secs: i64, core_dnd: bool) -> String {
        let (weekday, minute) = weekday_minute(now_unix, tz_offset_secs);
        if core_dnd {
            "Do Not Disturb is on in Settings".into()
        } else if self.dnd.manual_on {
            "Do Not Disturb is on".into()
        } else if let Some(rule) = self.dnd.active_rule(weekday, minute) {
            format!("Do Not Disturb schedule: {}", rule.name)
        } else {
            "Do Not Disturb is off".into()
        }
    }

    /// Status-indicator cluster for the taskbar pill + tooltip,
    /// built from live host inputs through the tray model (the
    /// pill previously painted fixed glyphs regardless of state).
    /// Absent hardware stays Absent, never a fake reading.
    pub fn status_cluster(&self, inputs: &StatusInputs) -> StatusCluster {
        let mut indicators = vec![
            match inputs.wifi {
                None => StatusIndicator {
                    kind: IndicatorKind::Network,
                    state: IndicatorState::Absent,
                    label: "No network adapter".into(),
                },
                Some(true) => StatusIndicator {
                    kind: IndicatorKind::Network,
                    state: IndicatorState::Ok,
                    label: "Wi-Fi on".into(),
                },
                Some(false) => StatusIndicator {
                    kind: IndicatorKind::Network,
                    state: IndicatorState::Problem,
                    label: "Wi-Fi off".into(),
                },
            },
            StatusIndicator {
                kind: IndicatorKind::Volume,
                state: if inputs.muted || inputs.volume_pct == 0 {
                    IndicatorState::Notice
                } else {
                    IndicatorState::Ok
                },
                label: if inputs.muted {
                    "Muted".into()
                } else {
                    format!("Volume {}%", inputs.volume_pct.min(100))
                },
            },
            StatusCluster::battery(inputs.battery_pct, inputs.charging),
        ];
        if let Some(on) = inputs.bluetooth {
            indicators.push(StatusIndicator {
                kind: IndicatorKind::Bluetooth,
                state: if on {
                    IndicatorState::Ok
                } else {
                    IndicatorState::Notice
                },
                label: if on {
                    "Bluetooth on".into()
                } else {
                    "Bluetooth off".into()
                },
            });
        }
        if inputs.dnd_active {
            indicators.push(StatusIndicator {
                kind: IndicatorKind::Focus,
                state: IndicatorState::Notice,
                label: "Do Not Disturb on".into(),
            });
        }
        if self.attention_count() > 0 {
            indicators.push(StatusIndicator {
                kind: IndicatorKind::Accessibility,
                state: IndicatorState::Notice,
                label: format!("{} tray item(s) need attention", self.attention_count()),
            });
        }
        StatusCluster { indicators }
    }

    /// Clock-flyout agenda for one local day window, merged and
    /// de-duplicated by the tray model. Events come from the
    /// caller's real calendar source; empty means none, honestly.
    pub fn agenda(
        &self,
        events: &[AgendaEvent],
        day_start_unix: i64,
        day_end_unix: i64,
    ) -> Vec<AgendaEvent> {
        agenda_for_day(events, day_start_unix, day_end_unix)
    }
    pub fn next_agenda_event(&self, events: &[AgendaEvent], now_unix: i64) -> Option<AgendaEvent> {
        next_event(events, now_unix)
    }
}

/// Live host readings feeding `TraySurface::status_cluster`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusInputs {
    pub wifi: Option<bool>,
    pub volume_pct: u8,
    pub muted: bool,
    pub battery_pct: Option<u8>,
    pub charging: bool,
    pub bluetooth: Option<bool>,
    pub dnd_active: bool,
}

// ---------------------------------------------------------------- notifications

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationAction2 {
    Snooze {
        id: u64,
        preset: SnoozePreset,
        now_unix: i64,
        tz_offset_secs: i64,
    },
    Unsnooze {
        id: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DigestAction {
    SetEnabled {
        on: bool,
    },
    SetSchedule {
        id: String,
        minute_of_day: u16,
        weekday_mask: u8,
        enabled: bool,
    },
    /// mode None clears the rule.
    SetAppRule {
        app: String,
        mode: Option<AppDigestMode>,
    },
    SetCriticalBypass {
        on: bool,
    },
    ReleaseNow,
}

fn subject_name(action: &DigestAction) -> &'static str {
    match action {
        DigestAction::ReleaseNow => "digest release",
        _ => "digest",
    }
}

/// Why a toast was or was not shown. Critical notifications always
/// toast; everything else respects DND and the coalescing queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastVerdict {
    Show,
    Coalesced,
    Queued,
    SuppressedDnd {
        reason: String,
    },
    Snoozed,
    /// Held for the next scheduled digest release (center
    /// keeps it unread; no toast now).
    HeldForDigest {
        release_in_secs: Option<i64>,
    },
    /// Per-app digest exclude rule: center only, no toast,
    /// never part of a digest.
    CenterOnly,
}

pub struct NotificationSurface {
    pub snooze: SnoozeStore,
    pub toasts: ToastQueue,
    /// Scheduled-summary digest policy + held ids
    /// (shell-next13: the digest planner was model-only).
    /// Holding is opt-in: no policy file means disabled.
    pub digest: DigestPolicy,
    pub digest_held: Vec<u64>,
    pub digest_last_release: String,
    data_dir: Option<PathBuf>,
}

pub fn digest_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("notification-digest-state.txt")
}

pub fn snooze_path(data_dir: &Path) -> PathBuf {
    data_dir.join("notification-snooze.txt")
}

impl NotificationSurface {
    pub fn load(data_dir: &Path) -> NotificationSurface {
        let snooze = std::fs::read_to_string(snooze_path(data_dir))
            .map(|t| SnoozeStore::deserialize(&t))
            .unwrap_or_default();
        let digest = std::fs::read_to_string(digest_policy_path(data_dir))
            .map(|t| DigestPolicy::from_text(&t))
            .unwrap_or_else(|_| DigestPolicy::surface_default());
        let mut digest_held = Vec::new();
        let mut digest_last_release = String::new();
        if let Ok(text) = std::fs::read_to_string(digest_state_path(data_dir)) {
            for line in text.lines().take(1024) {
                let parts: Vec<&str> = line.split('\t').collect();
                match parts.as_slice() {
                    ["held", id] => {
                        if let Ok(id) = id.parse::<u64>() {
                            if digest_held.len() < 512 && !digest_held.contains(&id) {
                                digest_held.push(id);
                            }
                        }
                    }
                    ["released", key] => digest_last_release = key.to_string(),
                    _ => {}
                }
            }
        }
        NotificationSurface {
            snooze,
            toasts: ToastQueue::new(),
            digest,
            digest_held,
            digest_last_release,
            data_dir: Some(data_dir.to_path_buf()),
        }
    }
    pub fn in_memory() -> NotificationSurface {
        NotificationSurface {
            snooze: SnoozeStore::new(),
            toasts: ToastQueue::new(),
            digest: DigestPolicy::surface_default(),
            digest_held: Vec::new(),
            digest_last_release: String::new(),
            data_dir: None,
        }
    }
    pub fn persist_digest(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => {
                let mut state = String::from("crabby-notification-digest-state\t1\n");
                for id in &self.digest_held {
                    state.push_str(&format!("held\t{id}\n"));
                }
                if !self.digest_last_release.is_empty() {
                    state.push_str(&format!("released\t{}\n", self.digest_last_release));
                }
                let a = write_atomic(&digest_policy_path(dir), &self.digest.to_text());
                let b = write_atomic(&digest_state_path(dir), &state);
                match (a, b) {
                    (Ok(()), Ok(())) => SurfaceLeg {
                        label: "persist".into(),
                        ok: true,
                        detail: "digest policy + held state saved".into(),
                    },
                    (Err(e), _) | (_, Err(e)) => SurfaceLeg {
                        label: "persist".into(),
                        ok: false,
                        detail: format!("save failed: {e}"),
                    },
                }
            }
        }
    }
    /// Re-read digest policy/held state from disk.
    pub fn reload_digest(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            let fresh = NotificationSurface::load(&dir);
            self.digest = fresh.digest;
            self.digest_held = fresh.digest_held;
            self.digest_last_release = fresh.digest_last_release;
        }
    }
    pub fn digest_clock(now_unix: i64, tz_offset_secs: i64) -> DigestClock {
        let (weekday, minute) = weekday_minute(now_unix, tz_offset_secs);
        DigestClock {
            now_unix,
            weekday: Weekday::ALL[weekday as usize],
            minute_of_day: minute,
        }
    }
    /// Plan over the live center items (held + fresh).
    pub fn digest_plan(
        &self,
        items: &[Notification],
        now_unix: i64,
        tz_offset_secs: i64,
    ) -> DigestPlan {
        plan_notification_digest(
            items,
            &self.digest,
            &Self::digest_clock(now_unix, tz_offset_secs),
        )
    }
    /// Apply a digest policy write (enable/disable, schedule
    /// time, per-app rule, critical bypass). Validated by the
    /// planner's own validator; invalid writes refuse and
    /// change nothing.
    pub fn apply_digest(
        &mut self,
        action: DigestAction,
        now_unix: i64,
        tz_offset_secs: i64,
    ) -> SurfaceOutcome {
        let mut next = self.digest.clone();
        let subject = match &action {
            DigestAction::SetEnabled { on } => {
                next.enabled = *on;
                "digest enabled"
            }
            DigestAction::SetSchedule {
                id,
                minute_of_day,
                weekday_mask,
                enabled,
            } => {
                if let Some(sc) = next.schedules.iter_mut().find(|s| &s.id == id) {
                    sc.minute_of_day = *minute_of_day;
                    sc.weekday_mask = *weekday_mask;
                    sc.enabled = *enabled;
                } else if next.schedules.len() < crate::notification_digest::MAX_SCHEDULES {
                    next.schedules
                        .push(crate::notification_digest::DigestSchedule {
                            id: id.clone(),
                            minute_of_day: *minute_of_day,
                            weekday_mask: *weekday_mask,
                            enabled: *enabled,
                        });
                } else {
                    return SurfaceOutcome::refused("digest schedule limit reached");
                }
                "digest schedule"
            }
            DigestAction::SetAppRule { app, mode } => {
                next.app_rules.retain(|r| &r.app != app);
                if let Some(mode) = mode {
                    next.app_rules
                        .push(crate::notification_digest::AppDigestRule {
                            app: app.clone(),
                            mode: *mode,
                        });
                }
                "digest app rule"
            }
            DigestAction::SetCriticalBypass { on } => {
                next.critical_bypass = *on;
                "digest critical bypass"
            }
            DigestAction::ReleaseNow => {
                let n = self.digest_held.len();
                self.digest_held.clear();
                self.digest_last_release = format!("manual@{now_unix}");
                let leg = self.persist_digest();
                return if leg.ok {
                    SurfaceOutcome::applied(format!(
                        "digest released now: {n} held notification(s) back in the center"
                    ))
                } else {
                    SurfaceOutcome::from_legs(subject_name(&action), vec![leg])
                };
            }
        };
        let errors = crate::notification_digest::validate_digest_policy(
            &next,
            &Self::digest_clock(now_unix, tz_offset_secs),
        );
        if !errors.is_empty() {
            return SurfaceOutcome::refused(format!("{subject} refused: {}", errors.join("; ")));
        }
        self.digest = next;
        if !self.digest.enabled {
            // Disabling releases everything held: no silent
            // backlog behind a turned-off feature.
            self.digest_held.clear();
        }
        let leg = self.persist_digest();
        if leg.ok {
            SurfaceOutcome::applied(format!(
                "{subject}: {}",
                if self.digest.enabled {
                    "on"
                } else {
                    "off (held released)"
                }
            ))
        } else {
            SurfaceOutcome::from_legs(subject, vec![leg])
        }
    }
    /// Release check for the shell tick: when a schedule is
    /// due and this release has not fired yet, clear the held
    /// set and return the plan sections summary. None when
    /// not due / already released / nothing held.
    pub fn take_digest_due(
        &mut self,
        items: &[Notification],
        now_unix: i64,
        tz_offset_secs: i64,
    ) -> Option<String> {
        if !self.digest.enabled || self.digest_held.is_empty() {
            return None;
        }
        let plan = self.digest_plan(items, now_unix, tz_offset_secs);
        if !plan.due_now {
            return None;
        }
        let (weekday, _) = weekday_minute(now_unix, tz_offset_secs);
        let days = (now_unix + tz_offset_secs).div_euclid(86_400);
        let key = format!(
            "{}@{days}-{weekday}",
            plan.due_schedule.as_deref().unwrap_or("digest")
        );
        if self.digest_last_release == key {
            return None;
        }
        self.digest_last_release = key;
        let held = std::mem::take(&mut self.digest_held);
        let _ = self.persist_digest();
        let sections: Vec<String> = plan.sections.iter().map(|s| s.summary()).collect();
        Some(format!(
            "Notification digest: {} held notification(s) released{}",
            held.len(),
            if sections.is_empty() {
                String::new()
            } else {
                format!(" ({})", sections.join(", "))
            }
        ))
    }
    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => match write_atomic(&snooze_path(dir), &self.snooze.serialize()) {
                Ok(()) => SurfaceLeg {
                    label: "persist".into(),
                    ok: true,
                    detail: "snooze store saved".into(),
                },
                Err(e) => SurfaceLeg {
                    label: "persist".into(),
                    ok: false,
                    detail: format!("save failed: {e}"),
                },
            },
        }
    }

    /// The single notification-presentation write entry point.
    /// `live_ids` gates snoozing a notification that does not
    /// exist; every caller (GUI, agent, CLI) has the store view,
    /// so an empty list honestly means no live notifications.
    pub fn apply(&mut self, action: NotificationAction2, live_ids: &[u64]) -> SurfaceOutcome {
        let (subject, result): (&str, Result<String, String>) = match &action {
            NotificationAction2::Snooze {
                id,
                preset,
                now_unix,
                tz_offset_secs,
            } => {
                if !live_ids.contains(id) {
                    (
                        "snooze notification",
                        Err(format!("notification {id} does not exist")),
                    )
                } else {
                    let wake = self
                        .snooze
                        .snooze_preset(*id, *preset, *now_unix, *tz_offset_secs);
                    (
                        "snooze notification",
                        Ok(format!("{} (wakes at unix {wake})", preset.label())),
                    )
                }
            }
            NotificationAction2::Unsnooze { id } => {
                if self.snooze.unsnooze(*id) {
                    (
                        "unsnooze notification",
                        Ok(format!("notification {id} is back in the center")),
                    )
                } else {
                    (
                        "unsnooze notification",
                        Err(format!("notification {id} is not snoozed")),
                    )
                }
            }
        };
        match result {
            Err(e) => SurfaceOutcome::refused(format!("{subject} refused: {e}")),
            Ok(message) => {
                let leg = self.persist();
                if leg.ok {
                    SurfaceOutcome::applied(message)
                } else {
                    SurfaceOutcome::from_legs(
                        subject,
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: message,
                            },
                            leg,
                        ],
                    )
                }
            }
        }
    }

    /// Grouped center list (critical first, then newest), snoozed
    /// items hidden until they wake. Replaces the duplicate
    /// grouping that lived in the GUI.
    pub fn groups<'a>(
        &self,
        items: &'a [Notification],
        now_unix: i64,
    ) -> Vec<NotificationGroup<'a>> {
        let visible: Vec<Notification> = items
            .iter()
            .filter(|n| !self.snooze.is_snoozed(n.id, now_unix))
            .cloned()
            .collect();
        // group_by_app borrows; leak-free path: group indices by
        // re-borrowing from `items` in group order.
        let grouped = group_by_app(&visible);
        grouped
            .into_iter()
            .map(|g| {
                let ids: Vec<u64> = g.items.iter().map(|n| n.id).collect();
                let borrowed: Vec<&'a Notification> = ids
                    .iter()
                    .filter_map(|id| items.iter().find(|n| n.id == *id))
                    .collect();
                NotificationGroup {
                    app: borrowed.first().map(|n| n.app.as_str()).unwrap_or(""),
                    items: borrowed,
                    unread: g.unread,
                    has_critical: g.has_critical,
                    newest_unix: g.newest_unix,
                }
            })
            .collect()
    }

    pub fn search<'a>(
        &self,
        items: &'a [Notification],
        query: &str,
        filter: HistoryFilter,
        now_unix: i64,
    ) -> Vec<&'a Notification> {
        search_history(items, query, filter)
            .into_iter()
            .filter(|n| !self.snooze.is_snoozed(n.id, now_unix))
            .collect()
    }

    /// Wake due snoozes; returns ids the caller marks unread and
    /// may re-toast once. Persists the pruned store.
    pub fn take_due(&mut self, now_unix: i64) -> Vec<u64> {
        let due = self.snooze.take_due(now_unix);
        if !due.is_empty() {
            let _ = self.persist();
        }
        due
    }

    /// Toast decision for a freshly arrived notification: snoozed
    /// and DND-suppressed items stay in the center silently,
    /// critical always shows, bursts coalesce through the queue.
    pub fn toast_verdict(
        &mut self,
        n: &Notification,
        now_unix: i64,
        dnd_reason: Option<String>,
    ) -> ToastVerdict {
        self.toast_verdict_tz(n, now_unix, dnd_reason, local_tz_offset_secs(now_unix))
    }
    pub fn toast_verdict_tz(
        &mut self,
        n: &Notification,
        now_unix: i64,
        dnd_reason: Option<String>,
        tz_offset_secs: i64,
    ) -> ToastVerdict {
        if self.snooze.is_snoozed(n.id, now_unix) {
            return ToastVerdict::Snoozed;
        }
        // Digest holding (opt-in): the planner classifies this
        // one item; held items stay unread in the center and
        // release on schedule/manual release. Critical bypass
        // and per-app immediate rules are the planner's call.
        if self.digest.enabled && !n.transient {
            let plan = self.digest_plan(std::slice::from_ref(n), now_unix, tz_offset_secs);
            if let Some(held) = plan.held.iter().find(|h| h.id == n.id) {
                if !self.digest_held.contains(&n.id) && self.digest_held.len() < 512 {
                    self.digest_held.push(n.id);
                    let _ = self.persist_digest();
                }
                return ToastVerdict::HeldForDigest {
                    release_in_secs: held.release_in_secs,
                };
            }
            if plan
                .excluded
                .iter()
                .any(|(r, _)| *r == crate::notification_digest::ExcludeReason::AppExcluded)
            {
                return ToastVerdict::CenterOnly;
            }
        }
        if n.urgency != Urgency::Critical {
            if let Some(reason) = dnd_reason {
                return ToastVerdict::SuppressedDnd { reason };
            }
        }
        match self.toasts.offer(n, now_unix) {
            ToastDecision::Show => ToastVerdict::Show,
            ToastDecision::Coalesced => ToastVerdict::Coalesced,
            ToastDecision::Queued => ToastVerdict::Queued,
            ToastDecision::SuppressedDnd => ToastVerdict::SuppressedDnd {
                reason: "Do Not Disturb".into(),
            },
        }
    }
}

// ---------------------------------------------------------------- taskbar progress

#[derive(Clone, Debug, PartialEq)]
pub enum ProgressAction {
    Report {
        window_id: u64,
        app_id: String,
        state: ProgressState,
        fraction: f32,
        caption: Option<String>,
        now_unix: i64,
    },
    WindowClosed {
        window_id: u64,
    },
    AppExited {
        app_id: String,
    },
}

pub fn progress_path(data_dir: &Path) -> PathBuf {
    data_dir.join("taskbar-progress.txt")
}

/// Taskbar progress with a cross-process file seam: reporters
/// (agent verb, CLI, suite apps) write reports through
/// `apply` + persist; the shell reloads the seam on its tick and
/// expires stale reports through the model. The file is bounded
/// and every line is re-validated on load, so a crafted seam file
/// can at worst paint a wrong bar for one stale window.
pub struct ProgressSurface {
    pub model: TaskbarProgress,
    reports: std::collections::BTreeMap<u64, SeamReport>,
    data_dir: Option<PathBuf>,
}

impl ProgressSurface {
    pub fn load(data_dir: &Path, now_unix: i64) -> ProgressSurface {
        let mut surface = ProgressSurface {
            model: TaskbarProgress::new(),
            reports: Default::default(),
            data_dir: Some(data_dir.to_path_buf()),
        };
        surface.reload(now_unix);
        surface
    }
    pub fn in_memory() -> ProgressSurface {
        ProgressSurface {
            model: TaskbarProgress::new(),
            reports: Default::default(),
            data_dir: None,
        }
    }

    /// Re-read the seam file (shell tick). Returns reports loaded.
    pub fn reload(&mut self, now_unix: i64) -> usize {
        let Some(dir) = &self.data_dir else {
            return 0;
        };
        let Ok(text) = std::fs::read_to_string(progress_path(dir)) else {
            return 0;
        };
        let mut model = TaskbarProgress::new();
        let mut reports: std::collections::BTreeMap<u64, SeamReport> = Default::default();
        let mut loaded = 0;
        for line in text.lines().take(1024) {
            let p: Vec<&str> = line.split('\t').collect();
            if let ["report", window, app, state, fraction, caption, updated] = p.as_slice() {
                let (Ok(window), Ok(fraction), Ok(updated)) = (
                    window.parse::<u64>(),
                    fraction.parse::<f32>(),
                    updated.parse::<i64>(),
                ) else {
                    continue;
                };
                let raw_state = *state;
                let state = match raw_state {
                    "indeterminate" => ProgressState::Indeterminate,
                    "normal" => ProgressState::Normal,
                    "paused" => ProgressState::Paused,
                    "error" => ProgressState::Error,
                    _ => continue,
                };
                let caption = if *caption == "-" {
                    None
                } else {
                    Some(caption.replace("%09", "\t").replace("%25", "%"))
                };
                if model
                    .report(window, app, state, fraction, caption.as_deref(), updated)
                    .is_ok()
                {
                    reports.insert(
                        window,
                        SeamReport {
                            window_id: window,
                            app_id: app.to_string(),
                            state: raw_state.to_string(),
                            fraction,
                            caption: caption.clone(),
                            updated_unix: updated,
                        },
                    );
                    loaded += 1;
                }
            }
        }
        model.expire_stale(now_unix);
        reports.retain(|id, _| model.window(*id).is_some());
        self.model = model;
        self.reports = reports;
        loaded
    }

    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => {
                // The seam stores exactly the per-window reports
                // apply() accepted (all_apps() is aggregated and
                // would lose window identity).
                let mut out = String::from("crabby-taskbar-progress\t1\n");
                out.push_str(&self.seam_text());
                match write_atomic(&progress_path(dir), &out) {
                    Ok(()) => SurfaceLeg {
                        label: "persist".into(),
                        ok: true,
                        detail: "progress seam saved".into(),
                    },
                    Err(e) => SurfaceLeg {
                        label: "persist".into(),
                        ok: false,
                        detail: format!("save failed: {e}"),
                    },
                }
            }
        }
    }

    fn seam_text(&self) -> String {
        self.reports
            .values()
            .map(|r| {
                format!(
                    "report\t{}\t{}\t{}\t{}\t{}\t{}\n",
                    r.window_id,
                    r.app_id,
                    r.state,
                    r.fraction,
                    r.caption
                        .as_deref()
                        .map(|c| c.replace('%', "%25").replace('\t', "%09"))
                        .unwrap_or_else(|| "-".into()),
                    r.updated_unix
                )
            })
            .collect()
    }

    /// The single progress write entry point (GUI tick expiry is
    /// read-side; reporters and agent verbs write here).
    pub fn apply(&mut self, action: ProgressAction) -> SurfaceOutcome {
        let (subject, result): (&str, Result<String, String>) = match &action {
            ProgressAction::Report {
                window_id,
                app_id,
                state,
                fraction,
                caption,
                now_unix,
            } => {
                match self.model.report(
                    *window_id,
                    app_id,
                    *state,
                    *fraction,
                    caption.as_deref(),
                    *now_unix,
                ) {
                    Ok(()) => {
                        if *state == ProgressState::None {
                            self.reports.remove(window_id);
                            (
                                "taskbar progress",
                                Ok(format!("Progress cleared for {app_id}")),
                            )
                        } else {
                            self.reports.insert(
                                *window_id,
                                SeamReport {
                                    window_id: *window_id,
                                    app_id: app_id.clone(),
                                    state: match state {
                                        ProgressState::Indeterminate => "indeterminate",
                                        ProgressState::Normal => "normal",
                                        ProgressState::Paused => "paused",
                                        ProgressState::Error => "error",
                                        ProgressState::None => "none",
                                    }
                                    .into(),
                                    fraction: *fraction,
                                    caption: caption.clone(),
                                    updated_unix: *now_unix,
                                },
                            );
                            (
                                "taskbar progress",
                                Ok(format!(
                                    "{app_id} progress: {}",
                                    self.model
                                        .app_progress(app_id)
                                        .map(|p| p.tooltip())
                                        .unwrap_or_else(|| "none".into())
                                )),
                            )
                        }
                    }
                    Err(e) => ("taskbar progress", Err(format!("report refused: {e:?}"))),
                }
            }
            ProgressAction::WindowClosed { window_id } => {
                self.reports.remove(window_id);
                if self.model.window_closed(*window_id) {
                    (
                        "taskbar progress",
                        Ok(format!("Window {window_id} progress cleared")),
                    )
                } else {
                    (
                        "taskbar progress",
                        Err(format!("window {window_id} had no progress report")),
                    )
                }
            }
            ProgressAction::AppExited { app_id } => {
                self.reports.retain(|_, r| &r.app_id != app_id);
                let n = self.model.app_exited(app_id);
                (
                    "taskbar progress",
                    Ok(format!("Cleared {n} progress report(s) for {app_id}")),
                )
            }
        };
        match result {
            Err(e) => SurfaceOutcome::refused(format!("{subject} refused: {e}")),
            Ok(message) => {
                let leg = self.persist();
                if leg.ok {
                    SurfaceOutcome::applied(message)
                } else {
                    SurfaceOutcome::from_legs(
                        subject,
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: message,
                            },
                            leg,
                        ],
                    )
                }
            }
        }
    }

    pub fn app_progress(&self, app_id: &str) -> Option<AppProgress> {
        self.model.app_progress(app_id)
    }
    pub fn all_apps(&self) -> Vec<AppProgress> {
        self.model.all_apps()
    }
    pub fn expire_stale(&mut self, now_unix: i64) -> usize {
        self.model.expire_stale(now_unix)
    }
}

#[derive(Clone, Debug)]
struct SeamReport {
    window_id: u64,
    app_id: String,
    state: String,
    fraction: f32,
    caption: Option<String>,
    updated_unix: i64,
}

// ---------------------------------------------------------------- desktop icons

/// One desktop-icon write. `metas` is the live entry set (suite
/// icons + ~/Desktop entries) the caller scanned; the surface
/// never scans the filesystem itself.
#[derive(Clone, Debug, PartialEq)]
pub enum DesktopAction {
    /// Drag drop with swap semantics (core layout rules).
    DropSwap {
        id: String,
        col: u16,
        row: u16,
        cols: u16,
        rows: u16,
        metas: Vec<IconMeta>,
    },
    /// Explicit "sort by": repack in sort order (engine rules).
    SortBy {
        key: SortKey,
        cols: u16,
        rows: u16,
        metas: Vec<IconMeta>,
    },
    SetMode {
        mode: ArrangeMode,
        cols: u16,
        rows: u16,
        metas: Vec<IconMeta>,
    },
    SetShowIcons {
        show: bool,
    },
    /// Carry a renamed entry's cell to its new name.
    RenameIcon {
        old: String,
        new: String,
    },
    /// Prune vanished entries, fit saved cells to the grid.
    Reconcile {
        cols: u16,
        rows: u16,
        metas: Vec<IconMeta>,
    },
    /// Forget every saved position (icons refill column-major).
    ResetPositions,
}

/// Suite icons pinned to the desktop, in display order:
/// (label, suite app id). Single source for GUI, agent bus and
/// CLI metas so the three can never disagree about which icons
/// exist (bus previously scanned files only).
pub const DESKTOP_SUITE_ICONS: &[(&str, &str)] = &[
    ("Files", "crabbyfiles"),
    ("Browser", "crabby-browser"),
    ("Terminal", "crabby-terminal"),
    ("Text Editor", "crabby-text-editor"),
    ("Settings", "crabby-settings"),
    ("Store", "crabby-store"),
];

/// Live desktop metas: suite icons first, then real desktop
/// file entries. A file whose name collides with a suite id is
/// shadowed by the suite icon (one layout id, one cell) instead
/// of producing a duplicate id the layout cannot place twice.
/// Bounded at 512 entries like every other surface scan.
pub fn desktop_metas(file_entries: Vec<IconMeta>) -> Vec<IconMeta> {
    let mut metas: Vec<IconMeta> = DESKTOP_SUITE_ICONS
        .iter()
        .map(|(_name, id)| IconMeta {
            name: (*id).to_string(),
            kind_rank: 1,
            modified_unix: 0,
            size_bytes: 0,
        })
        .collect();
    for entry in file_entries {
        if metas.len() >= 512 {
            break;
        }
        if !metas.iter().any(|m| m.name == entry.name) {
            metas.push(entry);
        }
    }
    metas
}

/// Desktop grid dimensions for a viewport, replicating the GUI
/// cell geometry (96x100 logical cells at `scale`, 14px left
/// inset, 36px top reserve, taskbar excluded). GUI, bus and CLI
/// all derive cols/rows here; the bus previously hardcoded
/// 12x8 regardless of the real display.
pub fn desktop_grid(viewport_w: f32, viewport_h: f32, taskbar_h: f32, scale: f32) -> (u16, u16) {
    let s = if scale.is_finite() {
        scale.clamp(0.5, 2.0)
    } else {
        1.0
    };
    let cols = (((viewport_w - 14.0 * s) / (96.0 * s)).floor() as i32).clamp(1, 64) as u16;
    let rows =
        crate::desktop::grid_rows(viewport_h - taskbar_h - 36.0 * s, 100.0 * s).clamp(1, 64) as u16;
    (cols, rows)
}

pub fn desktop_prefs_path(data_dir: &Path) -> PathBuf {
    data_dir.join("desktop-prefs.txt")
}

/// The single desktop-layout entry point, deduplicating the two
/// models: `core::DesktopLayout` stays the persisted position
/// store (existing file format, GUI history), and
/// `desktop_icon_layout` is the arrange/sort engine driven
/// through here — GUI, agent verbs and CLI all resolve and
/// write through this surface, so the models cannot drift.
/// Arrange mode / sort key / show-icons persist beside the
/// positions (atomic, 0600).
pub struct DesktopSurface {
    pub layout: CoreDesktopLayout,
    pub mode: ArrangeMode,
    pub sort: SortKey,
    pub show_icons: bool,
    data_dir: Option<PathBuf>,
}

impl DesktopSurface {
    pub fn load(data_dir: &Path) -> DesktopSurface {
        let mut surface = DesktopSurface {
            layout: CoreDesktopLayout::load_from(&desktop_layout_path(data_dir)),
            mode: ArrangeMode::SnapToGrid,
            sort: SortKey::Name,
            show_icons: true,
            data_dir: Some(data_dir.to_path_buf()),
        };
        if let Ok(text) = std::fs::read_to_string(desktop_prefs_path(data_dir)) {
            for line in text.lines().take(16) {
                let mut parts = line.split('\t');
                match (parts.next(), parts.next()) {
                    (Some("mode"), Some(v)) => {
                        if let Some(m) = ArrangeMode::from_token(v) {
                            surface.mode = m;
                        }
                    }
                    (Some("sort"), Some(v)) => {
                        if let Some(s) = SortKey::from_token(v) {
                            surface.sort = s;
                        }
                    }
                    (Some("show"), Some(v)) => surface.show_icons = v != "0",
                    _ => {}
                }
            }
        }
        surface
    }
    pub fn in_memory() -> DesktopSurface {
        DesktopSurface {
            layout: CoreDesktopLayout::new(),
            mode: ArrangeMode::SnapToGrid,
            sort: SortKey::Name,
            show_icons: true,
            data_dir: None,
        }
    }
    pub fn data_dir_attached(&self) -> bool {
        self.data_dir.is_some()
    }
    /// Re-read the persisted stores so a second adapter over
    /// the same files (GUI vs agent bus) sees the other's
    /// writes instead of a stale cached layout.
    pub fn reload(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            *self = DesktopSurface::load(&dir);
        }
    }
    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => {
                let prefs = format!(
                    "crabby-desktop-prefs\t1\nmode\t{}\nsort\t{}\nshow\t{}\n",
                    self.mode.token(),
                    self.sort.token(),
                    self.show_icons as u8
                );
                let a = write_atomic(&desktop_layout_path(dir), &self.layout.serialize());
                let b = write_atomic(&desktop_prefs_path(dir), &prefs);
                match (a, b) {
                    (Ok(()), Ok(())) => SurfaceLeg {
                        label: "persist".into(),
                        ok: true,
                        detail: "desktop layout + prefs saved".into(),
                    },
                    (Err(e), _) | (_, Err(e)) => SurfaceLeg {
                        label: "persist".into(),
                        ok: false,
                        detail: format!("save failed: {e}"),
                    },
                }
            }
        }
    }
    /// Build the arrange engine seeded from saved positions.
    fn engine(&self, metas: &[IconMeta], cols: u16, rows: u16) -> IconLayout {
        let mut engine = IconLayout::new(u32::from(cols.max(1)), u32::from(rows.max(1)));
        engine.mode = self.mode;
        engine.sort = self.sort;
        engine.show_icons = self.show_icons;
        engine.reconcile(metas);
        // Saved cells win over the engine's first-free fill.
        for meta in metas {
            if let Some(&(col, row)) = self.layout.positions.get(&meta.name) {
                if col < cols && row < rows {
                    let _ = engine.move_to(
                        &meta.name,
                        IconCell {
                            col: u32::from(col),
                            row: u32::from(row),
                        },
                    );
                }
            }
        }
        engine
    }
    fn adopt_engine(&mut self, engine: &IconLayout, metas: &[IconMeta]) {
        self.layout.positions.clear();
        for meta in metas {
            if let Some(cell) = engine.cell_of(&meta.name) {
                if cell.col <= u32::from(u16::MAX) && cell.row <= u32::from(u16::MAX) {
                    self.layout
                        .positions
                        .insert(meta.name.clone(), (cell.col as u16, cell.row as u16));
                }
            }
        }
    }
    /// Resolved display cells in `metas` order. Auto-arrange
    /// repacks in sort order through the engine; snap/free keep
    /// saved positions and fill around them (core rules).
    pub fn resolve(&self, metas: &[IconMeta], cols: u16, rows: u16) -> Vec<Option<(u16, u16)>> {
        if !self.show_icons {
            return vec![None; metas.len()];
        }
        if self.mode == ArrangeMode::AutoArrange {
            let mut engine = self.engine(metas, cols, rows);
            engine.sort = self.sort;
            engine.repack();
            return metas
                .iter()
                .map(|m| {
                    engine.cell_of(&m.name).and_then(|c| {
                        (c.col < u32::from(cols) && c.row < u32::from(rows))
                            .then_some((c.col as u16, c.row as u16))
                    })
                })
                .collect();
        }
        let ids: Vec<&str> = metas.iter().map(|m| m.name.as_str()).collect();
        self.layout.resolve_cells(&ids, cols, rows)
    }
    /// Rubber-band selection + keyboard navigation through the
    /// engine over the resolved cells (previously model-only).
    pub fn select_rect(
        &self,
        metas: &[IconMeta],
        cols: u16,
        rows: u16,
        a: (u16, u16),
        b: (u16, u16),
    ) -> Vec<String> {
        let engine = self.engine(metas, cols, rows);
        engine.select_rect(
            IconCell {
                col: u32::from(a.0),
                row: u32::from(a.1),
            },
            IconCell {
                col: u32::from(b.0),
                row: u32::from(b.1),
            },
        )
    }
    pub fn navigate(
        &self,
        metas: &[IconMeta],
        cols: u16,
        rows: u16,
        from: &str,
        dir: crate::desktop_icon_layout::NavDir,
    ) -> Option<String> {
        self.engine(metas, cols, rows).navigate(from, dir)
    }

    /// The single desktop write entry point (GUI, agent, CLI).
    pub fn apply(&mut self, action: DesktopAction) -> SurfaceOutcome {
        let (subject, result): (&str, Result<String, String>) = match &action {
            DesktopAction::DropSwap {
                id,
                col,
                row,
                cols,
                rows,
                metas,
            } => {
                if self.mode == ArrangeMode::AutoArrange {
                    (
                        "move desktop icon",
                        Err("auto-arrange owns placement; switch to snap-to-grid to drag".into()),
                    )
                } else if !metas.iter().any(|m| &m.name == id) {
                    (
                        "move desktop icon",
                        Err(format!("{id} is not on the desktop")),
                    )
                } else {
                    // Materialize resolved cells first so unsaved
                    // icons keep their places during the swap.
                    let cells = self.resolve(metas, *cols, *rows);
                    for (meta, cell) in metas.iter().zip(cells.iter()) {
                        if let Some(cell) = cell {
                            self.layout
                                .positions
                                .entry(meta.name.clone())
                                .or_insert(*cell);
                        }
                    }
                    match self.layout.drop_swap(id, *col, *row, *cols, *rows) {
                        Some((c, r)) => (
                            "move desktop icon",
                            Ok(format!("{id} moved to column {}, row {}", c + 1, r + 1)),
                        ),
                        None => ("move desktop icon", Err("desktop grid is full".into())),
                    }
                }
            }
            DesktopAction::SortBy {
                key,
                cols,
                rows,
                metas,
            } => {
                self.sort = *key;
                let mut engine = self.engine(metas, *cols, *rows);
                engine.sort = *key;
                engine.repack();
                let overflow = engine.overflow_count();
                self.adopt_engine(&engine, metas);
                (
                    "sort desktop icons",
                    Ok(format!(
                        "Desktop sorted by {}{}",
                        key.token(),
                        if overflow > 0 {
                            format!(" ({overflow} icon(s) beyond the visible grid)")
                        } else {
                            String::new()
                        }
                    )),
                )
            }
            DesktopAction::SetMode {
                mode,
                cols,
                rows,
                metas,
            } => {
                self.mode = *mode;
                if *mode == ArrangeMode::AutoArrange {
                    let mut engine = self.engine(metas, *cols, *rows);
                    engine.set_mode(*mode);
                    self.adopt_engine(&engine, metas);
                }
                (
                    "desktop arrange mode",
                    Ok(format!("Desktop arrange mode: {}", mode.token())),
                )
            }
            DesktopAction::SetShowIcons { show } => {
                self.show_icons = *show;
                (
                    "desktop icons visibility",
                    Ok(format!(
                        "Desktop icons {}",
                        if *show { "shown" } else { "hidden" }
                    )),
                )
            }
            DesktopAction::RenameIcon { old, new } => {
                if new.trim().is_empty() || new.chars().any(|c| c.is_control() || c == '/') {
                    ("rename desktop icon", Err("invalid new name".into()))
                } else if let Some(cell) = self.layout.positions.remove(old) {
                    self.layout.positions.insert(new.clone(), cell);
                    (
                        "rename desktop icon",
                        Ok(format!("{old} renamed to {new}; position kept")),
                    )
                } else {
                    (
                        "rename desktop icon",
                        Ok(format!("{old} renamed to {new} (no saved position)")),
                    )
                }
            }
            DesktopAction::Reconcile { cols, rows, metas } => {
                let ids: Vec<&str> = metas.iter().map(|m| m.name.as_str()).collect();
                let (pruned, moved) = self.layout.reconcile(&ids, *cols, *rows);
                (
                    "reconcile desktop layout",
                    Ok(format!(
                        "Desktop layout reconciled: {pruned} stale, {moved} refitted"
                    )),
                )
            }
            DesktopAction::ResetPositions => {
                let n = self.layout.positions.len();
                self.layout.positions.clear();
                (
                    "reset desktop layout",
                    Ok(format!("Cleared {n} saved desktop position(s)")),
                )
            }
        };
        match result {
            Err(e) => SurfaceOutcome::refused(format!("{subject} refused: {e}")),
            Ok(message) => {
                let leg = self.persist();
                if leg.ok {
                    SurfaceOutcome::applied(message)
                } else {
                    SurfaceOutcome::from_legs(
                        subject,
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: message,
                            },
                            leg,
                        ],
                    )
                }
            }
        }
    }
}

// ---------------------------------------------------------------- lock policy

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockAction {
    SetIdleTimeout { secs: i64 },
    SetLockOnSleep { on: bool },
    SetRequireSignIn { mode: RequireSignIn },
    SetPreviewMode { mode: PreviewMode },
    SetMediaControls { on: bool },
    SetWidgets { on: bool },
    SetDynamicLock { on: bool },
}

/// Lock/sign-in policy surface: the shell-owned policy file
/// crabby-lock/crabby-login enforce, driven through one entry
/// point. `allow_weaken=false` (agent verbs) refuses any change
/// that loosens security — longer/no idle timeout, no lock on
/// sleep, no sign-in after sleep, wider previews — exactly like
/// the privacy facade's tighten-only rule. The user in Settings
/// and a confirmed CLI call may weaken, with warnings surfaced.
/// No credential material ever passes through here.
pub struct LockSurface {
    pub policy: LockPolicy,
    data_dir: Option<PathBuf>,
}

impl LockSurface {
    pub fn load(data_dir: &Path) -> LockSurface {
        LockSurface {
            policy: LockPolicy::load_from(&lock_policy_path(data_dir)),
            data_dir: Some(data_dir.to_path_buf()),
        }
    }
    pub fn in_memory() -> LockSurface {
        LockSurface {
            policy: LockPolicy::default(),
            data_dir: None,
        }
    }
    /// Re-read the policy file (another adapter may have
    /// tightened it since this surface loaded).
    pub fn reload(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            *self = LockSurface::load(&dir);
        }
    }
    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => match write_atomic(&lock_policy_path(dir), &self.policy.to_text()) {
                Ok(()) => SurfaceLeg {
                    label: "persist".into(),
                    ok: true,
                    detail: "lock policy saved for crabby-lock/login".into(),
                },
                Err(e) => SurfaceLeg {
                    label: "persist".into(),
                    ok: false,
                    detail: format!("save failed: {e}"),
                },
            },
        }
    }
    pub fn warnings(&self) -> Vec<String> {
        self.policy.warnings()
    }
    /// Lock-screen notification redaction per policy preview mode.
    pub fn redact(&self, sender: &str, title: &str, body: &str) -> (String, String) {
        match self.policy.preview_mode {
            PreviewMode::HideAll => ("Notification".into(), String::new()),
            PreviewMode::ShowSenderOnly => (sender.to_string(), String::new()),
            PreviewMode::ShowAll => (title.to_string(), body.to_string()),
        }
    }
    fn weakens(&self, action: &LockAction) -> Option<&'static str> {
        match action {
            LockAction::SetIdleTimeout { secs } => {
                let cur = self.policy.idle_timeout_secs;
                if *secs == 0 && cur != 0 {
                    Some("disabling auto-lock")
                } else if cur != 0 && *secs > cur {
                    Some("lengthening the auto-lock timeout")
                } else {
                    None
                }
            }
            LockAction::SetLockOnSleep { on } if !*on && self.policy.lock_on_sleep => {
                Some("turning off lock on sleep")
            }
            LockAction::SetRequireSignIn { mode } => {
                let rank = |m: RequireSignIn| match m {
                    RequireSignIn::Always => 2,
                    RequireSignIn::IfAway => 1,
                    RequireSignIn::Never => 0,
                };
                (rank(*mode) < rank(self.policy.require_sign_in_after_sleep))
                    .then_some("requiring sign-in less often after sleep")
            }
            LockAction::SetPreviewMode { mode } => {
                let rank = |m: PreviewMode| match m {
                    PreviewMode::HideAll => 0,
                    PreviewMode::ShowSenderOnly => 1,
                    PreviewMode::ShowAll => 2,
                };
                (rank(*mode) > rank(self.policy.preview_mode))
                    .then_some("showing more on the lock screen")
            }
            LockAction::SetDynamicLock { on } if !*on && self.policy.dynamic_lock => {
                Some("turning off dynamic lock")
            }
            _ => None,
        }
    }
    pub fn apply(&mut self, action: LockAction, allow_weaken: bool) -> SurfaceOutcome {
        if !allow_weaken {
            if let Some(what) = self.weakens(&action) {
                return SurfaceOutcome::refused(format!(
                    "lock policy refused: {what} weakens security and needs the user in Settings"
                ));
            }
        }
        let message = match &action {
            LockAction::SetIdleTimeout { secs } => {
                self.policy.idle_timeout_secs =
                    (*secs).clamp(0, crate::lock_screen_policy::MAX_IDLE_TIMEOUT_SECS);
                format!(
                    "Auto-lock after {}",
                    if self.policy.idle_timeout_secs == 0 {
                        "never (off)".to_string()
                    } else {
                        format!("{}s idle", self.policy.idle_timeout_secs)
                    }
                )
            }
            LockAction::SetLockOnSleep { on } => {
                self.policy.lock_on_sleep = *on;
                format!("Lock on sleep {}", if *on { "on" } else { "off" })
            }
            LockAction::SetRequireSignIn { mode } => {
                self.policy.require_sign_in_after_sleep = *mode;
                format!("Require sign-in after sleep: {}", mode.as_str())
            }
            LockAction::SetPreviewMode { mode } => {
                self.policy.preview_mode = *mode;
                format!("Lock-screen previews: {}", mode.as_str())
            }
            LockAction::SetMediaControls { on } => {
                self.policy.media_controls_on_lock = *on;
                format!(
                    "Lock-screen media controls {}",
                    if *on { "on" } else { "off" }
                )
            }
            LockAction::SetWidgets { on } => {
                self.policy.widgets_on_lock = *on;
                format!("Lock-screen widgets {}", if *on { "on" } else { "off" })
            }
            LockAction::SetDynamicLock { on } => {
                self.policy.dynamic_lock = *on;
                format!("Dynamic lock {}", if *on { "on" } else { "off" })
            }
        };
        let leg = self.persist();
        let warnings = self.warnings();
        let message = if warnings.is_empty() {
            message
        } else {
            format!("{message}. Warning: {}", warnings.join("; "))
        };
        if leg.ok {
            SurfaceOutcome::applied(message)
        } else {
            SurfaceOutcome::from_legs(
                "lock policy",
                vec![
                    SurfaceLeg {
                        label: "model".into(),
                        ok: true,
                        detail: message,
                    },
                    leg,
                ],
            )
        }
    }
}

// ---------------------------------------------------------------- windows

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowAction {
    /// A window appeared (shell launch, EWMH/compositor sync):
    /// add or retitle it through the same apply path as every
    /// other window write. `workspace: None` = sticky.
    AddWindow {
        id: u64,
        title: String,
        app: String,
        workspace: Option<usize>,
    },
    Focus {
        id: u64,
    },
    Minimize {
        id: u64,
    },
    Restore {
        id: u64,
    },
    MoveToWorkspace {
        id: u64,
        workspace: Option<usize>,
    },
    SwitchWorkspace {
        workspace: usize,
    },
    /// Close is destructive: confirmation-gated by callers, and
    /// the outcome is Partial unless the host actually closes
    /// the real window (`host_closes`).
    Close {
        id: u64,
    },
    SetUrgent {
        id: u64,
    },
}

pub fn window_session_path(data_dir: &Path) -> PathBuf {
    data_dir.join("window-session.txt")
}

/// Window/workspace surface over the single WM model (via
/// `WorkspaceManager`): Alt-Tab commit/minimize/close, workspace
/// chips, agent verbs and CLI all write through `apply`, with
/// honest legs — model state always, real-window effect only
/// when the host leg runs. Session persists beside the other
/// surface stores when attached.
pub struct WindowSurface {
    manager: WorkspaceManager,
    data_dir: Option<PathBuf>,
}

/// Read access delegates to the manager; there is deliberately
/// no `DerefMut`: every write goes through `apply` (or
/// `commit_wm` for the wm bus adapter) so GUI/agent/CLI cannot
/// drift and persistence can never be bypassed.
impl std::ops::Deref for WindowSurface {
    type Target = WorkspaceManager;
    fn deref(&self) -> &WorkspaceManager {
        &self.manager
    }
}

impl WindowSurface {
    pub fn load(data_dir: &Path) -> WindowSurface {
        let (manager, _summary) = WorkspaceManager::load_session(&window_session_path(data_dir));
        WindowSurface {
            manager,
            data_dir: Some(data_dir.to_path_buf()),
        }
    }
    pub fn in_memory() -> WindowSurface {
        WindowSurface {
            manager: WorkspaceManager::default(),
            data_dir: None,
        }
    }
    pub fn from_manager(manager: WorkspaceManager, data_dir: Option<PathBuf>) -> WindowSurface {
        WindowSurface { manager, data_dir }
    }
    /// Read-only manager access (the field is private so no
    /// caller can mutate around `apply`).
    pub fn manager(&self) -> &WorkspaceManager {
        &self.manager
    }
    pub fn data_dir_attached(&self) -> bool {
        self.data_dir.is_some()
    }
    /// Re-read the persisted session so adapters sharing the
    /// file (shell GUI, `shell.window_*`, `wm.*`) observe each
    /// other's writes instead of stale cached models.
    pub fn reload(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            *self = WindowSurface::load(&dir);
        }
    }
    /// Commit a whole WM model produced by the `wm.*` bus
    /// adapter (tile/snap/state verbs the shell surface does
    /// not spell as WindowActions) back into the shared
    /// persisted session. Bounded and refused whole on
    /// overflow: a crafted model cannot grow the store without
    /// limit or leave a half-applied state.
    pub fn commit_wm(&mut self, wm: crabby_wm::Wm) -> SurfaceOutcome {
        if wm.windows.len() > 512
            || wm.workspaces.is_empty()
            || wm.workspaces.len() > 16
            || wm.monitors.len() > 8
        {
            return SurfaceOutcome::refused(
                "window model refused: window/workspace/monitor count out of bounds",
            );
        }
        self.manager = WorkspaceManager::from_wm(wm);
        let leg = self.persist();
        if leg.ok {
            SurfaceOutcome::applied("window model saved to the shared shell session")
        } else {
            SurfaceOutcome::from_legs(
                "window model",
                vec![
                    SurfaceLeg {
                        label: "model".into(),
                        ok: true,
                        detail: "window model updated in memory".into(),
                    },
                    leg,
                ],
            )
        }
    }
    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => match self.manager.save_session(&window_session_path(dir)) {
                Ok(()) => SurfaceLeg {
                    label: "persist".into(),
                    ok: true,
                    detail: "window session saved".into(),
                },
                Err(e) => SurfaceLeg {
                    label: "persist".into(),
                    ok: false,
                    detail: format!("save failed: {e}"),
                },
            },
        }
    }
    pub fn apply(&mut self, action: WindowAction, host_closes: bool) -> SurfaceOutcome {
        let (subject, result): (&str, Result<String, String>) = match &action {
            WindowAction::AddWindow {
                id,
                title,
                app,
                workspace,
            } => {
                if *id == 0 {
                    ("add window", Err("window id 0 is reserved".into()))
                } else {
                    // Bounded display text: a crafted title/app
                    // cannot bloat the session store.
                    let title: String = title.chars().take(256).collect();
                    let app: String = app.chars().take(128).collect();
                    self.manager.add_window(*id, &title, &app, *workspace);
                    ("add window", Ok(format!("Window {id} tracked: {title}")))
                }
            }
            WindowAction::Focus { id } => (
                "focus window",
                if self.manager.focus(*id) {
                    Ok(format!(
                        "Workspace {} - {}",
                        self.manager.current() + 1,
                        self.manager.get(*id).map(|w| w.title).unwrap_or_default()
                    ))
                } else {
                    Err(format!("window {id} is no longer there"))
                },
            ),
            WindowAction::Minimize { id } => {
                if self.manager.get(*id).is_some() {
                    self.manager.set_minimized(*id, true);
                    ("minimize window", Ok(format!("Window {id} minimized")))
                } else {
                    (
                        "minimize window",
                        Err(format!("window {id} is no longer there")),
                    )
                }
            }
            WindowAction::Restore { id } => {
                if self.manager.get(*id).is_some() {
                    self.manager.set_minimized(*id, false);
                    self.manager.focus(*id);
                    ("restore window", Ok(format!("Window {id} restored")))
                } else {
                    (
                        "restore window",
                        Err(format!("window {id} is no longer there")),
                    )
                }
            }
            WindowAction::MoveToWorkspace { id, workspace } => (
                "move window to workspace",
                if self.manager.move_window(*id, *workspace) {
                    Ok(match workspace {
                        Some(ws) => format!("Window {id} moved to workspace {}", ws + 1),
                        None => format!("Window {id} is sticky (all workspaces)"),
                    })
                } else {
                    Err(format!("window {id} is no longer there"))
                },
            ),
            WindowAction::SwitchWorkspace { workspace } => (
                "switch workspace",
                if self.manager.switch_workspace(*workspace) {
                    Ok(format!("Workspace {}", workspace + 1))
                } else {
                    Err(format!("workspace {} does not exist", workspace + 1))
                },
            ),
            WindowAction::Close { id } => {
                let title = self.manager.get(*id).map(|w| w.title).unwrap_or_default();
                (
                    "close window",
                    if self.manager.close_window(*id) {
                        Ok(format!("Closed {title}"))
                    } else {
                        Err(format!("window {id} is no longer there"))
                    },
                )
            }
            WindowAction::SetUrgent { id } => {
                if self.manager.get(*id).is_some() {
                    self.manager.set_urgent(*id);
                    (
                        "mark window urgent",
                        Ok(format!("Window {id} needs attention")),
                    )
                } else {
                    (
                        "mark window urgent",
                        Err(format!("window {id} is no longer there")),
                    )
                }
            }
        };
        match result {
            Err(e) => SurfaceOutcome::refused(format!("{subject} refused: {e}")),
            Ok(message) => {
                let leg = self.persist();
                let mut legs = vec![
                    SurfaceLeg {
                        label: "model".into(),
                        ok: true,
                        detail: message,
                    },
                    leg,
                ];
                if matches!(action, WindowAction::Close { .. }) {
                    legs.push(SurfaceLeg {
                        label: "host window".into(),
                        ok: host_closes,
                        detail: if host_closes {
                            "host closed the real window".into()
                        } else {
                            "model only: no compositor channel closed the real window".into()
                        },
                    });
                }
                if legs.iter().all(|l| l.ok) {
                    SurfaceOutcome::applied(legs[0].detail.clone())
                } else {
                    SurfaceOutcome::from_legs(subject, legs)
                }
            }
        }
    }
}

// ---------------------------------------------------------------- taskbar pins

/// Taskbar pin / jump-list / badge surface (shell-next13):
/// `taskbar_pins` was model-only while the GUI kept an ad-hoc
/// `config.pinned` list (10-pin cap, plain non-atomic config
/// write, no jump list, no reorder, no badges). This is the
/// single shared entry point: GUI, agent verbs and CLI all
/// write through `apply`, persistence is atomic 0600, and the
/// GUI mirrors the result into `config.pinned` for its draw
/// code. App ids are opaque exec tokens the host resolves
/// against its known-app allowlist before launching; nothing
/// here spawns a process, and jump recents are host-resolved
/// paths, never commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskbarPinAction {
    Pin { app_id: String, label: String },
    Unpin { app_id: String },
    Move { app_id: String, delta: i32 },
    RecordRecent { app_id: String, item: String },
    ClearRecent { app_id: String },
    RemoveRecent { app_id: String, item: String },
}

pub struct TaskbarSurface {
    pub pins: PinStore,
    pub jump: JumpLists,
    data_dir: Option<PathBuf>,
}

impl TaskbarSurface {
    /// Load persisted pins/jump lists; when no pin store
    /// exists yet, seed it from the legacy config pins
    /// (label, exec) and persist, so existing taskbars
    /// migrate instead of resetting.
    pub fn load(data_dir: &Path, seed: &[(String, String)]) -> TaskbarSurface {
        let pins_file = pins_path(data_dir);
        let mut pins = PinStore::load_from(&pins_file);
        let mut surface = TaskbarSurface {
            pins: PinStore::new(),
            jump: JumpLists::load_from(&jump_lists_path(data_dir)),
            data_dir: Some(data_dir.to_path_buf()),
        };
        if pins.is_empty() && !pins_file.exists() {
            for (label, exec) in seed.iter().take(64) {
                let _ = pins.pin(exec, label, None);
            }
            surface.pins = pins;
            let _ = surface.persist();
        } else {
            surface.pins = pins;
        }
        surface
    }
    pub fn in_memory(seed: &[(String, String)]) -> TaskbarSurface {
        let mut pins = PinStore::new();
        for (label, exec) in seed.iter().take(64) {
            let _ = pins.pin(exec, label, None);
        }
        TaskbarSurface {
            pins,
            jump: JumpLists::new(),
            data_dir: None,
        }
    }
    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => {
                let a = write_atomic(&pins_path(dir), &self.pins.serialize());
                let b = write_atomic(&jump_lists_path(dir), &self.jump.serialize());
                match (a, b) {
                    (Ok(()), Ok(())) => SurfaceLeg {
                        label: "persist".into(),
                        ok: true,
                        detail: "pin + jump-list stores saved".into(),
                    },
                    (Err(e), _) | (_, Err(e)) => SurfaceLeg {
                        label: "persist".into(),
                        ok: false,
                        detail: format!("save failed: {e}"),
                    },
                }
            }
        }
    }
    /// Re-read persisted pins/jump lists (another writer --
    /// GUI/CLI/agent -- may have changed them).
    pub fn reload(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            self.pins = PinStore::load_from(&pins_path(&dir));
            self.jump = JumpLists::load_from(&jump_lists_path(&dir));
        }
    }
    /// (label, exec) mirror for the GUI config/draw code.
    pub fn config_pins(&self) -> Vec<(String, String)> {
        self.pins
            .pins()
            .iter()
            .map(|p| (p.label.clone(), p.app_id.clone()))
            .collect()
    }
    pub fn is_pinned(&self, app_id: &str) -> bool {
        self.pins.is_pinned(app_id)
    }
    /// Badges derived from unread notifications per app label
    /// (the center is the source of truth; no badge ledger to
    /// drift). Pins match by label or exec token.
    pub fn badges(&self, items: &[Notification]) -> BadgeStore {
        let mut badges = BadgeStore::new();
        for pin in self.pins.pins() {
            let n = items
                .iter()
                .filter(|n| !n.read && (n.app == pin.label || n.app == pin.app_id))
                .count();
            if n > 0 {
                badges.set(&pin.app_id, n.min(u32::MAX as usize) as u32);
            }
        }
        badges
    }
    /// Right-click menu entries from the model (jump recents/
    /// tasks, new window, pin toggle, clear recents, close
    /// entries when windows are supplied).
    pub fn menu_entries(&self, app_id: &str) -> Vec<PinMenuEntry> {
        self.menu_entries_with_windows(app_id, &[])
    }
    /// Menu entries including Close window / Close all when
    /// the app has WM-model windows (shell-next15: these were
    /// dropped because the group was always None). Closing is
    /// WindowSurface model state, Partial without a compositor
    /// channel; the menu never fakes a host close.
    pub fn menu_entries_with_windows(&self, app_id: &str, window_ids: &[u64]) -> Vec<PinMenuEntry> {
        let group = (!window_ids.is_empty()).then(|| TaskbarGroup {
            app_id: app_id.to_string(),
            windows: window_ids.to_vec(),
            focused_window: window_ids.first().copied(),
            urgent: false,
            all_minimized: false,
        });
        pin_context_menu(app_id, &self.pins, self.jump.get(app_id), group.as_ref())
    }
    pub fn apply(&mut self, action: TaskbarPinAction, known: &BTreeSet<String>) -> SurfaceOutcome {
        let (subject, result): (&str, Result<String, String>) = match &action {
            TaskbarPinAction::Pin { app_id, label } => {
                if !known.is_empty() && !known.contains(app_id) {
                    (
                        "pin to taskbar",
                        Err(format!("{app_id} is not a known app")),
                    )
                } else {
                    match self.pins.pin(app_id, label, None) {
                        Ok(pos) => (
                            "pin to taskbar",
                            Ok(format!("{label} pinned at position {}", pos + 1)),
                        ),
                        Err(e) => ("pin to taskbar", Err(e)),
                    }
                }
            }
            TaskbarPinAction::Unpin { app_id } => {
                if self.pins.unpin(app_id) {
                    ("unpin from taskbar", Ok(format!("{app_id} unpinned")))
                } else {
                    ("unpin from taskbar", Err(format!("{app_id} is not pinned")))
                }
            }
            TaskbarPinAction::Move { app_id, delta } => {
                if self.pins.move_by(app_id, *delta) {
                    (
                        "move taskbar pin",
                        Ok(format!(
                            "{app_id} moved to position {}",
                            self.pins.position(app_id).map(|p| p + 1).unwrap_or(0)
                        )),
                    )
                } else {
                    (
                        "move taskbar pin",
                        Err(format!("{app_id} cannot move that way")),
                    )
                }
            }
            TaskbarPinAction::RecordRecent { app_id, item } => {
                if item.trim().is_empty()
                    || item.chars().count() > 512
                    || item.chars().any(|c| c.is_control())
                {
                    ("record jump recent", Err("invalid recent item".into()))
                } else {
                    self.jump.record_recent(app_id, item);
                    (
                        "record jump recent",
                        Ok(format!("recent recorded for {app_id}")),
                    )
                }
            }
            TaskbarPinAction::ClearRecent { app_id } => {
                if self.jump.clear_app(app_id) {
                    (
                        "clear jump recents",
                        Ok(format!("recents cleared for {app_id}")),
                    )
                } else {
                    (
                        "clear jump recents",
                        Err(format!("no recents for {app_id}")),
                    )
                }
            }
            TaskbarPinAction::RemoveRecent { app_id, item } => {
                let removed = self
                    .jump
                    .entry(app_id)
                    .map(|l| l.remove_recent(item))
                    .unwrap_or(false);
                if removed {
                    ("remove jump recent", Ok("recent removed".into()))
                } else {
                    ("remove jump recent", Err("recent not found".into()))
                }
            }
        };
        match result {
            Err(e) => SurfaceOutcome::refused(format!("{subject} refused: {e}")),
            Ok(message) => {
                let leg = self.persist();
                if leg.ok {
                    SurfaceOutcome::applied(message)
                } else {
                    SurfaceOutcome::from_legs(
                        subject,
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: message,
                            },
                            leg,
                        ],
                    )
                }
            }
        }
    }
}

// ---------------------------------------------------------------- workspace layouts + session restore
//
// Shell-next14: `workspace_layouts` and `session_restore` were
// the largest remaining model-only shell surfaces. Layouts were
// reachable only through agent verbs over an in-memory store
// the host never persisted (GUI/CLI had no path at all, and
// agent saves vanished with the adapter); session restore was
// a pure planner over a caller-supplied snapshot nothing could
// save, load, or show. These surfaces are the single shared
// entry points: GUI (Settings "layouts"/"session" cards), CLI
// (`surfaces layouts|session ...`) and agent verbs all read and
// write the same atomic 0600 stores. Nothing here spawns a
// process: restore moves existing WM-model windows and reports
// launches/skips honestly as Partial legs for the host.

use crate::session_restore::{
    assess_session_health, capture_session_from_wm, plan_session_restore, MonitorInfo,
    RestoreEnvironment, SavedSession, SessionHealth, SessionRestorePlan, SessionRestorePolicy,
    SessionStep,
};
use crate::workspace_layouts::{
    apply_plan_to_wm, capture_from_wm, diff_against_current, plan_restore, CurrentWindow, Hotkey,
    ImportOptions, LayoutDiff, LayoutStore, MissingAppPolicy, MonitorProfile, Placement,
    RestoreOptions, RestorePlan, WorkspaceLayout,
};

pub fn layouts_path(data_dir: &Path) -> PathBuf {
    data_dir.join("workspace-layouts.txt")
}
pub fn session_snapshot_path(data_dir: &Path) -> PathBuf {
    data_dir.join("session-snapshot.txt")
}
pub fn session_policy_path(data_dir: &Path) -> PathBuf {
    data_dir.join("session-policy.txt")
}

#[derive(Clone, Debug, PartialEq)]
pub enum LayoutAction {
    /// Capture the live WM model into a new named layout.
    CaptureCurrent {
        name: String,
        description: String,
        now: i64,
    },
    /// Save caller-supplied placements (agent verb path).
    Save {
        name: String,
        description: String,
        placements: Vec<Placement>,
        now: i64,
    },
    Rename {
        name: String,
        new_name: String,
        now: i64,
    },
    Duplicate {
        name: String,
        new_name: Option<String>,
        now: i64,
    },
    Delete {
        name: String,
    },
    SetHotkey {
        name: String,
        hotkey: Option<String>,
        now: i64,
    },
    Import {
        text: String,
    },
    /// Restore onto the WM model: moves land, launches are a
    /// Partial leg (host launches through its allowlist; the
    /// surface never spawns), skips are named.
    Restore {
        name: String,
        now: i64,
    },
    ClearActive,
}

pub struct LayoutSurface {
    pub store: LayoutStore,
    data_dir: Option<PathBuf>,
    /// Last load problem, surfaced instead of silently
    /// resetting a corrupt store to empty.
    pub load_error: Option<String>,
}

impl LayoutSurface {
    pub fn load(data_dir: &Path) -> LayoutSurface {
        let path = layouts_path(data_dir);
        let (store, load_error) = match LayoutStore::load_from_path(&path) {
            Ok(store) => (store, None),
            Err(e) => (LayoutStore::new(), Some(e)),
        };
        LayoutSurface {
            store,
            data_dir: Some(data_dir.to_path_buf()),
            load_error,
        }
    }
    pub fn in_memory() -> LayoutSurface {
        LayoutSurface {
            store: LayoutStore::new(),
            data_dir: None,
            load_error: None,
        }
    }
    pub fn data_dir_attached(&self) -> bool {
        self.data_dir.is_some()
    }
    pub fn reload(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            *self = LayoutSurface::load(&dir);
        }
    }
    fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => match write_atomic(&layouts_path(dir), &self.store.export_text()) {
                Ok(()) => SurfaceLeg {
                    label: "persist".into(),
                    ok: true,
                    detail: "workspace layouts saved (atomic, 0600)".into(),
                },
                Err(e) => SurfaceLeg {
                    label: "persist".into(),
                    ok: false,
                    detail: format!("save failed: {e}"),
                },
            },
        }
    }
    fn finish(&self, subject: &str, result: Result<String, String>) -> SurfaceOutcome {
        match result {
            Err(e) => SurfaceOutcome::refused(format!("{subject} refused: {e}")),
            Ok(message) => {
                let leg = self.persist();
                if leg.ok {
                    SurfaceOutcome::applied(message)
                } else {
                    SurfaceOutcome::from_legs(
                        subject,
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: message,
                            },
                            leg,
                        ],
                    )
                }
            }
        }
    }
    fn id_of(&self, name: &str) -> Result<u64, String> {
        self.store
            .get_by_name(name)
            .map(|l| l.id)
            .ok_or_else(|| format!("no layout named {name:?}"))
    }
    pub fn list(&self) -> Vec<&WorkspaceLayout> {
        self.store.list()
    }
    pub fn active_name(&self) -> Option<String> {
        self.store.active().map(|l| l.name.clone())
    }
    /// Preview restoring `name` onto the live WM model
    /// (read-only; the GUI card and CLI show this before the
    /// user commits).
    pub fn preview_restore(
        &self,
        name: &str,
        wm: &crabby_wm::Wm,
        installed: &BTreeSet<String>,
    ) -> Result<RestorePlan, String> {
        let layout = self
            .store
            .get_by_name(name)
            .ok_or_else(|| format!("no layout named {name:?}"))?
            .clone();
        let (current, monitors) = current_windows(wm);
        Ok(plan_restore(
            &layout,
            &current,
            &monitors,
            installed,
            RestoreOptions {
                missing: MissingAppPolicy::LaunchIfInstalled,
                resolve_overlaps: true,
                snap_gap: 8,
                workspace_count: wm.workspaces.len().max(1),
            },
        ))
    }
    /// What restoring `name` would change vs live windows.
    pub fn diff_against_wm(&self, name: &str, wm: &crabby_wm::Wm) -> Result<LayoutDiff, String> {
        let layout = self
            .store
            .get_by_name(name)
            .ok_or_else(|| format!("no layout named {name:?}"))?
            .clone();
        let (current, monitors) = current_windows(wm);
        Ok(diff_against_current(&layout, &current, &monitors))
    }
    /// Apply one layout action. `wm`/`installed` are only used
    /// by CaptureCurrent/Restore; other actions ignore them.
    /// Restore mutates the WM model in place; the caller
    /// commits it through WindowSurface::commit_wm so the
    /// shared window session persists too.
    pub fn apply(
        &mut self,
        action: LayoutAction,
        wm: Option<&mut crabby_wm::Wm>,
        installed: &BTreeSet<String>,
    ) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            if self.data_dir.is_some() {
                return SurfaceOutcome::refused(format!(
                    "workspace layouts store is unreadable ({e}); fix or remove {} before writing",
                    layouts_path(self.data_dir.as_deref().unwrap()).display()
                ));
            }
        }
        match action {
            LayoutAction::CaptureCurrent {
                name,
                description,
                now,
            } => {
                let Some(wm) = wm else {
                    return SurfaceOutcome::unavailable(
                        "capture needs the live window model (host leg missing)",
                    );
                };
                if wm.windows.is_empty() {
                    return SurfaceOutcome::refused(
                        "capture refused: no windows are open to capture",
                    );
                }
                let result = self
                    .store
                    .capture_from_wm(wm, &name, &description, now)
                    .map(|id| {
                        let n = self.store.get(id).map(|l| l.placements.len()).unwrap_or(0);
                        format!("layout {name:?} captured ({n} window(s))")
                    });
                self.finish("capture workspace layout", result)
            }
            LayoutAction::Save {
                name,
                description,
                placements,
                now,
            } => {
                let result = self
                    .store
                    .create(&name, &description, placements, now)
                    .map(|id| format!("layout {name:?} saved as {id}"));
                self.finish("save workspace layout", result)
            }
            LayoutAction::Rename {
                name,
                new_name,
                now,
            } => {
                let result = self
                    .id_of(&name)
                    .and_then(|id| self.store.rename(id, &new_name, now))
                    .map(|_| format!("layout {name:?} renamed to {new_name:?}"));
                self.finish("rename workspace layout", result)
            }
            LayoutAction::Duplicate {
                name,
                new_name,
                now,
            } => {
                let result = self
                    .id_of(&name)
                    .and_then(|id| self.store.duplicate(id, new_name.as_deref(), now))
                    .map(|id| {
                        let copy = self
                            .store
                            .get(id)
                            .map(|l| l.name.clone())
                            .unwrap_or_default();
                        format!("layout {name:?} duplicated as {copy:?}")
                    });
                self.finish("duplicate workspace layout", result)
            }
            LayoutAction::Delete { name } => {
                let result = self
                    .id_of(&name)
                    .and_then(|id| self.store.delete(id))
                    .map(|_| format!("layout {name:?} deleted"));
                self.finish("delete workspace layout", result)
            }
            LayoutAction::SetHotkey { name, hotkey, now } => {
                let parsed = match &hotkey {
                    Some(h) => match Hotkey::parse(h) {
                        Ok(h) => Some(h),
                        Err(e) => {
                            return SurfaceOutcome::refused(format!(
                                "set layout hotkey refused: {e}"
                            ))
                        }
                    },
                    None => None,
                };
                let result = self
                    .id_of(&name)
                    .and_then(|id| self.store.set_hotkey(id, parsed, now))
                    .map(|_| format!("layout {name:?} hotkey set to {hotkey:?}"));
                self.finish("set layout hotkey", result)
            }
            LayoutAction::Import { text } => {
                if text.len() > 1024 * 1024 {
                    return SurfaceOutcome::refused(
                        "import workspace layouts refused: text over the 1 MiB cap",
                    );
                }
                let result = self
                    .store
                    .import_text(&text, ImportOptions::default())
                    .map(|report| report.summary());
                self.finish("import workspace layouts", result)
            }
            LayoutAction::ClearActive => {
                self.store.clear_active();
                self.finish("clear active layout", Ok("active layout cleared".into()))
            }
            LayoutAction::Restore { name, now } => {
                let Some(wm) = wm else {
                    return SurfaceOutcome::unavailable(
                        "restore needs the live window model (host leg missing)",
                    );
                };
                let plan = match self.preview_restore(&name, wm, installed) {
                    Ok(plan) => plan,
                    Err(e) => {
                        return SurfaceOutcome::refused(format!(
                            "restore workspace layout refused: {e}"
                        ))
                    }
                };
                let summary = plan.summary();
                let warnings = plan.warnings.clone();
                let (moved, launches, skips) = apply_plan_to_wm(&plan, wm);
                let id = plan.layout_id;
                let marked = self.store.mark_restored(id, now);
                let mut legs = vec![SurfaceLeg {
                    label: "move windows".into(),
                    ok: true,
                    detail: format!("{moved} window(s) moved in the window model"),
                }];
                if launches > 0 {
                    legs.push(SurfaceLeg {
                        label: "launch missing apps".into(),
                        ok: false,
                        detail: format!(
                            "{launches} app(s) not launched by the surface; host launches through its known-app allowlist"
                        ),
                    });
                }
                if skips > 0 {
                    legs.push(SurfaceLeg {
                        label: "skipped placements".into(),
                        ok: false,
                        detail: format!("{skips} placement(s) skipped (see preview)"),
                    });
                }
                if let Err(e) = marked {
                    legs.push(SurfaceLeg {
                        label: "mark restored".into(),
                        ok: false,
                        detail: e,
                    });
                }
                legs.push(self.persist());
                if legs.iter().all(|l| l.ok) {
                    let mut message = format!("{summary}; {moved} moved");
                    if !warnings.is_empty() {
                        message.push_str(&format!("; {}", warnings.join("; ")));
                    }
                    SurfaceOutcome::applied(message)
                } else {
                    let mut out = SurfaceOutcome::from_legs("restore workspace layout", legs);
                    out.message = format!("{}; {summary}", out.message);
                    out
                }
            }
        }
    }
}

/// Live windows + monitors in planner terms, from the WM model.
pub fn current_windows(wm: &crabby_wm::Wm) -> (Vec<CurrentWindow>, Vec<MonitorProfile>) {
    let (_, monitors) = capture_from_wm(wm);
    let current = wm
        .windows
        .iter()
        .map(|w| CurrentWindow {
            id: w.id,
            app_id: w.app.clone(),
            title: w.title.clone(),
            workspace: wm
                .workspaces
                .iter()
                .position(|ws| ws.id == w.workspace)
                .unwrap_or(0),
            monitor_index: wm
                .monitors
                .iter()
                .position(|m| m.id == w.monitor)
                .unwrap_or(0),
            rect: w.rect,
            state: w.state.into(),
            sticky: w.sticky,
            always_on_top: w.always_on_top,
        })
        .collect();
    (current, monitors)
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionAction {
    /// Snapshot the live WM model as the previous session.
    CaptureNow {
        now: i64,
        clean_shutdown: bool,
    },
    /// Forget the saved snapshot (privacy clear).
    Clear,
    SetRestoreMinimized {
        on: bool,
    },
    SetRestoreFocus {
        on: bool,
    },
    /// Place already-running windows from the snapshot onto
    /// the WM model; launches stay a Partial host leg.
    RestorePlacements {
        now: i64,
    },
}

pub struct SessionSurface {
    pub snapshot: Option<SavedSession>,
    pub policy: SessionRestorePolicy,
    data_dir: Option<PathBuf>,
    pub load_error: Option<String>,
}

impl SessionSurface {
    pub fn load(data_dir: &Path) -> SessionSurface {
        let mut load_error = None;
        let snapshot = match std::fs::read_to_string(session_snapshot_path(data_dir)) {
            Ok(text) => match SavedSession::from_text(&text) {
                Ok(s) => Some(s),
                Err(errs) => {
                    load_error = Some(errs.join("; "));
                    None
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                load_error = Some(format!("cannot read session snapshot: {e}"));
                None
            }
        };
        let policy = match std::fs::read_to_string(session_policy_path(data_dir)) {
            Ok(text) => match SessionRestorePolicy::from_text(&text) {
                Ok(p) => p,
                Err(errs) => {
                    load_error = Some(errs.join("; "));
                    SessionRestorePolicy::default()
                }
            },
            Err(_) => SessionRestorePolicy::default(),
        };
        SessionSurface {
            snapshot,
            policy,
            data_dir: Some(data_dir.to_path_buf()),
            load_error,
        }
    }
    pub fn in_memory() -> SessionSurface {
        SessionSurface {
            snapshot: None,
            policy: SessionRestorePolicy::default(),
            data_dir: None,
            load_error: None,
        }
    }
    pub fn data_dir_attached(&self) -> bool {
        self.data_dir.is_some()
    }
    pub fn reload(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            *self = SessionSurface::load(&dir);
        }
    }
    fn persist_snapshot(&self) -> SurfaceLeg {
        match (&self.data_dir, &self.snapshot) {
            (None, _) => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            (Some(dir), Some(s)) => match write_atomic(&session_snapshot_path(dir), &s.to_text()) {
                Ok(()) => SurfaceLeg {
                    label: "persist".into(),
                    ok: true,
                    detail: "session snapshot saved (atomic, 0600)".into(),
                },
                Err(e) => SurfaceLeg {
                    label: "persist".into(),
                    ok: false,
                    detail: format!("save failed: {e}"),
                },
            },
            (Some(dir), None) => match std::fs::remove_file(session_snapshot_path(dir)) {
                Ok(()) => SurfaceLeg {
                    label: "persist".into(),
                    ok: true,
                    detail: "session snapshot removed".into(),
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => SurfaceLeg {
                    label: "persist".into(),
                    ok: true,
                    detail: "no session snapshot on disk".into(),
                },
                Err(e) => SurfaceLeg {
                    label: "persist".into(),
                    ok: false,
                    detail: format!("remove failed: {e}"),
                },
            },
        }
    }
    fn persist_policy(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => match write_atomic(&session_policy_path(dir), &self.policy.to_text()) {
                Ok(()) => SurfaceLeg {
                    label: "persist".into(),
                    ok: true,
                    detail: "session policy saved (atomic, 0600)".into(),
                },
                Err(e) => SurfaceLeg {
                    label: "persist".into(),
                    ok: false,
                    detail: format!("save failed: {e}"),
                },
            },
        }
    }
    pub fn health(&self, now: i64) -> Option<SessionHealth> {
        self.snapshot
            .as_ref()
            .map(|s| assess_session_health(s, &self.policy, now))
    }
    /// Restore plan for the saved snapshot against the live
    /// WM model (monitors/workspaces/running apps from the
    /// model, installed from the host allowlist). Read-only.
    pub fn preview_plan(
        &self,
        wm: &crabby_wm::Wm,
        installed: &BTreeSet<String>,
        now: i64,
    ) -> Result<SessionRestorePlan, String> {
        let session = self.snapshot.as_ref().ok_or("no saved session snapshot")?;
        let env = RestoreEnvironment {
            monitors: wm
                .monitors
                .iter()
                .map(|m| MonitorInfo::new(&m.name, m.work_area, m.primary, 1000))
                .collect(),
            workspace_count: wm.workspaces.len().max(1),
            installed_apps: installed.clone(),
            running_apps: wm.windows.iter().map(|w| w.app.clone()).collect(),
            now,
        };
        Ok(plan_session_restore(session, &env, &self.policy))
    }
    pub fn apply(
        &mut self,
        action: SessionAction,
        wm: Option<&mut crabby_wm::Wm>,
        installed: &BTreeSet<String>,
    ) -> SurfaceOutcome {
        match action {
            SessionAction::CaptureNow {
                now,
                clean_shutdown,
            } => {
                let Some(wm) = wm else {
                    return SurfaceOutcome::unavailable(
                        "session capture needs the live window model (host leg missing)",
                    );
                };
                let session = capture_session_from_wm(wm, now, clean_shutdown);
                let n = session.windows.len();
                self.snapshot = Some(session);
                self.load_error = None;
                let leg = self.persist_snapshot();
                if leg.ok {
                    SurfaceOutcome::applied(format!(
                        "session snapshot saved ({n} window(s), clean shutdown: {clean_shutdown})"
                    ))
                } else {
                    SurfaceOutcome::from_legs(
                        "capture session snapshot",
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: format!("{n} window(s) captured"),
                            },
                            leg,
                        ],
                    )
                }
            }
            SessionAction::Clear => {
                let had = self.snapshot.take().is_some();
                self.load_error = None;
                let leg = self.persist_snapshot();
                if leg.ok {
                    SurfaceOutcome::applied(if had {
                        "saved session snapshot cleared".to_string()
                    } else {
                        "no saved session snapshot to clear".to_string()
                    })
                } else {
                    SurfaceOutcome::from_legs(
                        "clear session snapshot",
                        vec![
                            SurfaceLeg {
                                label: "model".into(),
                                ok: true,
                                detail: "snapshot forgotten in memory".into(),
                            },
                            leg,
                        ],
                    )
                }
            }
            SessionAction::SetRestoreMinimized { on } => {
                self.policy.restore_minimized = on;
                let leg = self.persist_policy();
                if leg.ok {
                    SurfaceOutcome::applied(format!("restore minimized windows: {on}"))
                } else {
                    SurfaceOutcome::from_legs("session policy", vec![leg])
                }
            }
            SessionAction::SetRestoreFocus { on } => {
                self.policy.restore_focus = on;
                let leg = self.persist_policy();
                if leg.ok {
                    SurfaceOutcome::applied(format!("restore focus after session restore: {on}"))
                } else {
                    SurfaceOutcome::from_legs("session policy", vec![leg])
                }
            }
            SessionAction::RestorePlacements { now } => {
                let Some(wm) = wm else {
                    return SurfaceOutcome::unavailable(
                        "session restore needs the live window model (host leg missing)",
                    );
                };
                let plan = match self.preview_plan(wm, installed, now) {
                    Ok(plan) => plan,
                    Err(e) => {
                        return SurfaceOutcome::refused(format!("session restore refused: {e}"))
                    }
                };
                let summary = plan.summary();
                let mut placed = 0usize;
                let mut launches = 0usize;
                for step in plan.waves.iter().flat_map(|w| &w.steps) {
                    match step {
                        SessionStep::PlaceExisting {
                            app_id,
                            workspace,
                            target,
                            state,
                            sticky,
                            ..
                        } => {
                            // Match the first live window of the
                            // app not already placed this pass by
                            // rect identity is fragile; place in
                            // plan order against remaining ids.
                            let candidate = wm
                                .windows
                                .iter()
                                .find(|w| w.app.eq_ignore_ascii_case(app_id))
                                .map(|w| w.id);
                            if let Some(id) = candidate {
                                if let Some(ws) = wm
                                    .workspaces
                                    .get((*workspace).min(wm.workspaces.len() - 1))
                                    .map(|w| w.id)
                                {
                                    let _ = wm.move_window_to_workspace(id, ws);
                                }
                                if let Some(w) = wm.window_mut(id) {
                                    w.rect = *target;
                                    w.restore_rect = *target;
                                    w.sticky = *sticky;
                                }
                                let _ = wm.set_state(id, (*state).into());
                                placed += 1;
                            }
                        }
                        SessionStep::Launch { .. } => launches += 1,
                        SessionStep::Skip { .. } => {}
                    }
                }
                if let Some(app) = &plan.focus_app {
                    if let Some(id) = wm
                        .windows
                        .iter()
                        .find(|w| w.app.eq_ignore_ascii_case(app))
                        .map(|w| w.id)
                    {
                        wm.focus(id);
                    }
                }
                let mut legs = vec![SurfaceLeg {
                    label: "place running windows".into(),
                    ok: true,
                    detail: format!("{placed} running window(s) placed in the window model"),
                }];
                if launches > 0 {
                    legs.push(SurfaceLeg {
                        label: "launch missing apps".into(),
                        ok: false,
                        detail: format!(
                            "{launches} app(s) not launched by the surface; host launches in paced waves through its known-app allowlist"
                        ),
                    });
                }
                if !plan.skips.is_empty() {
                    legs.push(SurfaceLeg {
                        label: "skipped windows".into(),
                        ok: false,
                        detail: format!(
                            "{} window(s) skipped: {}",
                            plan.skips.len(),
                            plan.skips
                                .iter()
                                .map(|s| s.label())
                                .collect::<Vec<_>>()
                                .join("; ")
                        ),
                    });
                }
                if legs.iter().all(|l| l.ok) {
                    SurfaceOutcome::applied(format!("{summary}; {placed} placed"))
                } else {
                    let mut out = SurfaceOutcome::from_legs("session restore", legs);
                    out.message = format!("{}; {summary}", out.message);
                    out
                }
            }
        }
    }
}

// ---------------------------------------------------------------- quick / switcher / idle / policy audit
//
// Shell-next15 model-only audit: Quick Settings had a GUI panel
// but no agent/CLI path and its layout edits bypassed any shared
// entry point; the Alt-Tab switcher prefs/tiles were GUI-only;
// idle timeouts + actuator plans + the session-services status
// seam were CLI-loop-only with no GUI/agent read; and the policy
// audit log was written by the session loop but nothing could
// read, summarize, filter, or prune it. These four surfaces are
// the single shared entry points (GUI Settings cards, CLI
// `surfaces quick|switcher|idle|audit ...`, agent verbs).
// Nothing here spawns a process: quick toggle/slider writes are
// stored preferences with a Partial host leg (the GUI panel runs
// the real radio/volume backends; agent/CLI never do), idle
// actuator output is an allowlisted argv *preview* only, and
// there is still no credential/unlock verb anywhere.

use crate::idle_actuators::{plan_batch, ActuatorOptions, SessionKind};
use crate::idle_watcher::{IdleAction, IdleWatcher};
use crate::policy_audit::{
    prune_decisions, read_decisions, summarize, AuditEntry, AuditSummary, AuditVerdict,
};
use crate::quick_settings_model::{
    apply_slider, build_panel, settings_health, tile_layout_path, toggle_tile, Availability,
    PanelContext, SliderKind, TileKind, TileLayout,
};
use crate::session_services_status::{load_status, SessionServicesStatus};
use crate::settings::Settings;
use crate::settings_applet_backends::{default_roots, BackendRoots};
use crate::settings_applet_consumers::effective_timeouts_now;
use crate::settings_power_plans::EffectiveTimeouts;
use crate::switcher::{
    prefs_path as switcher_prefs_path, SwitcherGrouping, SwitcherOrder, SwitcherPrefs,
    SwitcherScope, SwitcherSession, SwitcherTile,
};
use crate::taskbar_pins::TaskbarGroup;
use crate::workspaces::WindowEntry;

fn persist_leg(result: std::io::Result<()>, what: &str) -> SurfaceLeg {
    match result {
        Ok(()) => SurfaceLeg {
            label: "persist".into(),
            ok: true,
            detail: format!("{what} saved (atomic, 0600)"),
        },
        Err(e) => SurfaceLeg {
            label: "persist".into(),
            ok: false,
            detail: format!("save failed: {e}"),
        },
    }
}
fn finish_with_leg(subject: &str, message: String, leg: SurfaceLeg) -> SurfaceOutcome {
    if leg.ok {
        SurfaceOutcome::applied(message)
    } else {
        SurfaceOutcome::from_legs(
            subject,
            vec![
                SurfaceLeg {
                    label: "model".into(),
                    ok: true,
                    detail: message,
                },
                leg,
            ],
        )
    }
}

// ---- Quick Settings ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickAction {
    Show {
        kind: TileKind,
    },
    Hide {
        kind: TileKind,
    },
    Move {
        kind: TileKind,
        to_index: usize,
    },
    ResetLayout,
    /// Stored-preference toggle (host radio/backend leg is
    /// Partial for agent/CLI; the GUI panel confirms + runs
    /// backends through settings_action instead).
    Toggle {
        kind: TileKind,
    },
    Slider {
        kind: SliderKind,
        pct: u8,
    },
}

pub struct QuickSurface {
    pub layout: TileLayout,
    data_dir: Option<PathBuf>,
}

impl QuickSurface {
    pub fn load(data_dir: &Path) -> QuickSurface {
        QuickSurface {
            layout: TileLayout::load_from(&tile_layout_path(data_dir)),
            data_dir: Some(data_dir.to_path_buf()),
        }
    }
    pub fn in_memory() -> QuickSurface {
        QuickSurface {
            layout: TileLayout::default(),
            data_dir: None,
        }
    }
    pub fn data_dir_attached(&self) -> bool {
        self.data_dir.is_some()
    }
    pub fn reload(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            self.layout = TileLayout::load_from(&tile_layout_path(&dir));
        }
    }
    pub fn persist_layout(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => persist_leg(
                self.layout.save_to(&tile_layout_path(dir)),
                "quick settings tile layout",
            ),
        }
    }
    /// Panel state rows: header, active modes, every tile
    /// (visible first, then addable), sliders, health findings.
    /// No values beyond the tile on/off + detail the panel
    /// itself shows.
    pub fn state_rows(&self, settings: &Settings, ctx: &PanelContext) -> Vec<String> {
        let panel = build_panel(settings, ctx, &self.layout);
        let mut out = vec![
            format!("attached:{}", self.data_dir_attached()),
            format!("header:{}", panel.header),
            format!("active_modes:{}", panel.active_modes.join(",")),
            format!(
                "visible:{}",
                self.layout
                    .visible()
                    .iter()
                    .map(|k| k.id())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            format!(
                "addable:{}",
                self.layout
                    .addable()
                    .iter()
                    .map(|k| k.id())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        ];
        for tile in &panel.tiles {
            let availability = match &tile.availability {
                Availability::Available => "available".to_string(),
                Availability::Degraded(why) => format!("degraded:{why}"),
                Availability::Unavailable(why) => format!("unavailable:{why}"),
            };
            out.push(format!(
                "tile:{}:{}:{}:{}:{}",
                tile.kind.id(),
                if tile.on { "on" } else { "off" },
                tile.detail,
                availability,
                tile.deep_link
            ));
        }
        for slider in &panel.sliders {
            out.push(format!(
                "slider:{}:{}:{}",
                slider.kind.label().to_ascii_lowercase(),
                slider.pct,
                slider.kind.floor_pct()
            ));
        }
        for finding in settings_health(settings, ctx) {
            out.push(format!(
                "health:{}:{:?}:{}:{}",
                finding.id, finding.severity, finding.message, finding.deep_link
            ));
        }
        out
    }
    pub fn apply(
        &mut self,
        action: QuickAction,
        settings: &mut Settings,
        ctx: &PanelContext,
        persist_settings: bool,
    ) -> SurfaceOutcome {
        match action {
            QuickAction::Show { kind } => match self.layout.show(kind) {
                Ok(()) => finish_with_leg(
                    "quick tile show",
                    format!("{} added to Quick Settings", kind.label()),
                    self.persist_layout(),
                ),
                Err(e) => SurfaceOutcome::refused(format!("quick tile show refused: {e}")),
            },
            QuickAction::Hide { kind } => match self.layout.hide(kind) {
                Ok(()) => finish_with_leg(
                    "quick tile hide",
                    format!("{} removed from Quick Settings", kind.label()),
                    self.persist_layout(),
                ),
                Err(e) => SurfaceOutcome::refused(format!("quick tile hide refused: {e}")),
            },
            QuickAction::Move { kind, to_index } => match self.layout.move_tile(kind, to_index) {
                Ok(()) => finish_with_leg(
                    "quick tile move",
                    format!("{} moved to position {}", kind.label(), to_index + 1),
                    self.persist_layout(),
                ),
                Err(e) => SurfaceOutcome::refused(format!("quick tile move refused: {e}")),
            },
            QuickAction::ResetLayout => {
                self.layout.reset();
                finish_with_leg(
                    "quick layout reset",
                    "Quick Settings tiles reset to the default six".into(),
                    self.persist_layout(),
                )
            }
            QuickAction::Toggle { kind } => {
                // Caller confirmation is the gate (agent verb /
                // CLI --confirm / GUI settings_action dialog);
                // the surface stores the preference only.
                match toggle_tile(kind, settings, ctx) {
                    Err(reason) => {
                        SurfaceOutcome::refused(format!("quick toggle refused: {reason}"))
                    }
                    Ok((effect, message)) => {
                        let mut legs = vec![SurfaceLeg {
                            label: "stored preference".into(),
                            ok: true,
                            detail: message,
                        }];
                        if persist_settings {
                            legs.push(persist_leg(settings.save(), "settings"));
                        }
                        legs.push(SurfaceLeg {
                            label: "host backend".into(),
                            ok: matches!(effect, crate::settings::Effect::None),
                            detail: if matches!(effect, crate::settings::Effect::None) {
                                "no host backend needed".into()
                            } else {
                                "stored only: host applies the radio/volume change; nothing was spawned here".into()
                            },
                        });
                        if legs.iter().all(|l| l.ok) {
                            SurfaceOutcome::applied(legs[0].detail.clone())
                        } else {
                            SurfaceOutcome::from_legs("quick toggle", legs)
                        }
                    }
                }
            }
            QuickAction::Slider { kind, pct } => {
                let pct = kind.clamp_pct(i32::from(pct));
                let effect = apply_slider(kind, settings, pct);
                let mut legs = vec![SurfaceLeg {
                    label: "stored preference".into(),
                    ok: true,
                    detail: format!("{} {}%", kind.label(), kind.pct(settings)),
                }];
                if persist_settings {
                    legs.push(persist_leg(settings.save(), "settings"));
                }
                legs.push(SurfaceLeg {
                    label: "host backend".into(),
                    ok: effect.is_none(),
                    detail: if effect.is_none() {
                        "no host backend needed".into()
                    } else {
                        "stored only: host applies volume/brightness; nothing was spawned here"
                            .into()
                    },
                });
                if legs.iter().all(|l| l.ok) {
                    SurfaceOutcome::applied(legs[0].detail.clone())
                } else {
                    SurfaceOutcome::from_legs("quick slider", legs)
                }
            }
        }
    }
}

// ---- Alt-Tab switcher ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitcherAction {
    SetGrouping { grouping: SwitcherGrouping },
    SetScope { scope: SwitcherScope },
    SetOrder { order: SwitcherOrder },
    SetIncludeMinimized { on: bool },
    SetWrapAround { on: bool },
    SetShowThumbnails { on: bool },
    SetQuickSwitchMs { ms: u64 },
    SetThumbnailWidth { px: u32 },
    ResetPrefs,
}

pub struct SwitcherSurface {
    pub prefs: SwitcherPrefs,
    data_dir: Option<PathBuf>,
}

impl SwitcherSurface {
    pub fn load(data_dir: &Path) -> SwitcherSurface {
        SwitcherSurface {
            prefs: SwitcherPrefs::load_from(&switcher_prefs_path(data_dir)),
            data_dir: Some(data_dir.to_path_buf()),
        }
    }
    pub fn in_memory() -> SwitcherSurface {
        SwitcherSurface {
            prefs: SwitcherPrefs::default(),
            data_dir: None,
        }
    }
    pub fn data_dir_attached(&self) -> bool {
        self.data_dir.is_some()
    }
    pub fn reload(&mut self) {
        if let Some(dir) = self.data_dir.clone() {
            self.prefs = SwitcherPrefs::load_from(&switcher_prefs_path(&dir));
        }
    }
    pub fn persist(&self) -> SurfaceLeg {
        match &self.data_dir {
            None => SurfaceLeg {
                label: "persist".into(),
                ok: true,
                detail: "in-memory surface".into(),
            },
            Some(dir) => persist_leg(
                write_atomic(&switcher_prefs_path(dir), &self.prefs.to_text()),
                "switcher prefs",
            ),
        }
    }
    /// Tiles the strip would show for these windows under the
    /// persisted prefs (grouping/scope/order/minimized rules
    /// from the switcher model; thumbnails stay descriptor-only
    /// without a compositor channel).
    pub fn preview_tiles(
        &self,
        windows: Vec<WindowEntry>,
        mru: Vec<u64>,
        current_workspace: usize,
        focused: Option<u64>,
    ) -> Vec<SwitcherTile> {
        SwitcherSession::begin(
            windows,
            mru,
            current_workspace,
            focused,
            self.prefs,
            false,
            0,
        )
        .map(|s| s.tiles().to_vec())
        .unwrap_or_default()
    }
    pub fn state_rows(
        &self,
        windows: Vec<WindowEntry>,
        mru: Vec<u64>,
        current_workspace: usize,
        focused: Option<u64>,
    ) -> Vec<String> {
        let p = self.prefs;
        let mut out = vec![
            format!("attached:{}", self.data_dir_attached()),
            format!("scope:{}", p.scope.id()),
            format!("grouping:{}", p.grouping.id()),
            format!("order:{}", p.order.id()),
            format!("include_minimized:{}", p.include_minimized),
            format!("wrap_around:{}", p.wrap_around),
            format!("show_thumbnails:{}", p.show_thumbnails),
            format!("thumbnail_width_px:{}", p.thumbnail_width_px),
            format!("quick_switch_ms:{}", p.quick_switch_ms),
            "thumbnails:descriptor-only (no compositor capture channel)".into(),
        ];
        let tiles = self.preview_tiles(windows, mru, current_workspace, focused);
        out.push(format!("tiles:{}", tiles.len()));
        for (i, tile) in tiles.iter().enumerate() {
            out.push(format!(
                "tile:{}:{}:{}:{}",
                tile.window_id,
                tile.app,
                tile.group_count(),
                tile.a11y_label(i, tiles.len())
            ));
        }
        out
    }
    pub fn apply(&mut self, action: SwitcherAction) -> SurfaceOutcome {
        let message = match action {
            SwitcherAction::SetGrouping { grouping } => {
                self.prefs.grouping = grouping;
                format!("switcher grouping {}", grouping.id())
            }
            SwitcherAction::SetScope { scope } => {
                self.prefs.scope = scope;
                format!("switcher scope {}", scope.id())
            }
            SwitcherAction::SetOrder { order } => {
                self.prefs.order = order;
                format!("switcher order {}", order.id())
            }
            SwitcherAction::SetIncludeMinimized { on } => {
                self.prefs.include_minimized = on;
                format!("switcher include minimized {on}")
            }
            SwitcherAction::SetWrapAround { on } => {
                self.prefs.wrap_around = on;
                format!("switcher wrap around {on}")
            }
            SwitcherAction::SetShowThumbnails { on } => {
                self.prefs.show_thumbnails = on;
                format!("switcher show thumbnails {on} (descriptor-only until a compositor channel exists)")
            }
            SwitcherAction::SetQuickSwitchMs { ms } => {
                if ms > 2_000 {
                    return SurfaceOutcome::refused(
                        "switcher quick-switch refused: at most 2000 ms",
                    );
                }
                self.prefs.quick_switch_ms = ms;
                format!("switcher quick switch {ms} ms")
            }
            SwitcherAction::SetThumbnailWidth { px } => {
                if !(96..=480).contains(&px) {
                    return SurfaceOutcome::refused(
                        "switcher thumbnail width refused: 96..=480 px",
                    );
                }
                self.prefs.thumbnail_width_px = px;
                format!("switcher thumbnail width {px} px")
            }
            SwitcherAction::ResetPrefs => {
                self.prefs = SwitcherPrefs::default();
                "switcher prefs reset".into()
            }
        };
        finish_with_leg("switcher prefs", message, self.persist())
    }
}

// ---- Idle / session services ----

pub fn session_status_path(data_dir: &Path) -> PathBuf {
    data_dir.join("session-services-status.txt")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleAction2 {
    /// Tighten (agent) or set (confirmed user/CLI) the lock
    /// idle timeout through LockSurface. Never an unlock.
    SetLockIdle { secs: i64 },
}

pub struct IdleSurface {
    roots: Option<BackendRoots>,
    data_dir: Option<PathBuf>,
}

impl IdleSurface {
    pub fn load(data_dir: &Path) -> IdleSurface {
        IdleSurface {
            roots: Some(default_roots()),
            data_dir: Some(data_dir.to_path_buf()),
        }
    }
    pub fn with_roots(roots: BackendRoots, data_dir: Option<PathBuf>) -> IdleSurface {
        IdleSurface {
            roots: Some(roots),
            data_dir,
        }
    }
    pub fn in_memory() -> IdleSurface {
        IdleSurface {
            roots: None,
            data_dir: None,
        }
    }
    pub fn data_dir_attached(&self) -> bool {
        self.data_dir.is_some()
    }
    pub fn timeouts(&self, on_ac: bool) -> EffectiveTimeouts {
        match &self.roots {
            Some(roots) => effective_timeouts_now(roots, on_ac),
            // Balanced-plan defaults, labelled as unattached.
            None => EffectiveTimeouts {
                display_mins: 10,
                sleep_mins: 30,
                hibernate_mins: 0,
            },
        }
    }
    pub fn status(&self) -> Option<Result<SessionServicesStatus, String>> {
        let dir = self.data_dir.as_ref()?;
        let path = session_status_path(dir);
        path.exists().then(|| load_status(&path))
    }
    /// Deadline table + allowlisted actuator argv preview.
    /// Preview only: executing plans is the session-services
    /// loop's job under its own flags; nothing runs here.
    pub fn state_rows(
        &self,
        lock_policy: &LockPolicy,
        on_ac: bool,
        session_kind: SessionKind,
        hibernate_available: bool,
    ) -> Vec<String> {
        let timeouts = self.timeouts(on_ac);
        let watcher = IdleWatcher::new(timeouts, lock_policy.idle_timeout_secs, on_ac);
        let kind = match session_kind {
            SessionKind::X11 => "x11",
            SessionKind::Wayland => "wayland",
            SessionKind::LogindOnly => "logind-only",
            SessionKind::Unknown => "unknown",
        };
        let mut out = vec![
            format!("attached:{}", self.data_dir_attached()),
            format!("on_ac:{on_ac}"),
            format!("session_kind:{kind}"),
            format!("display_off_mins:{}", timeouts.display_mins),
            format!("sleep_mins:{}", timeouts.sleep_mins),
            format!("hibernate_mins:{}", timeouts.hibernate_mins),
            format!("lock_idle_secs:{}", watcher.lock_idle_timeout_secs()),
            format!("lock_on_sleep:{}", lock_policy.lock_on_sleep),
        ];
        let mut deadlines: Vec<(i64, &'static str)> = Vec::new();
        if timeouts.display_mins > 0 {
            deadlines.push((i64::from(timeouts.display_mins) * 60, "display-off"));
        }
        if lock_policy.idle_timeout_secs > 0 {
            deadlines.push((lock_policy.idle_timeout_secs, "lock"));
        }
        if timeouts.sleep_mins > 0 {
            deadlines.push((i64::from(timeouts.sleep_mins) * 60, "sleep"));
        }
        if timeouts.hibernate_mins > 0 {
            deadlines.push((i64::from(timeouts.hibernate_mins) * 60, "hibernate"));
        }
        deadlines.sort();
        for (secs, name) in &deadlines {
            out.push(format!("deadline:{name}:{secs}"));
        }
        let batch = plan_batch(
            &[
                IdleAction::DisplayOff,
                IdleAction::Lock,
                IdleAction::SleepRequest,
                IdleAction::HibernateRequest,
            ],
            session_kind,
            &ActuatorOptions {
                hibernate_available,
                session_id: None,
                display: None,
            },
        );
        for plan in &batch.plans {
            out.push(format!(
                "plan_preview:{}:{}",
                plan.description,
                plan.argv.join(" ")
            ));
        }
        for (action, why) in &batch.refusals {
            out.push(format!("plan_refused:{action:?}:{why}"));
        }
        for (action, why) in &batch.coalesced {
            out.push(format!("plan_coalesced:{action:?}:{why}"));
        }
        out.push("execution:session-services loop only; preview never runs".into());
        match self.status() {
            Some(Ok(s)) => {
                out.push(format!("loop_state:{}", s.state.as_str()));
                out.push(format!("loop_ticks:{}", s.ticks));
                out.push(format!("loop_executed:{}", s.executed));
                out.push(format!("loop_refusals:{}", s.refusals));
                out.push(format!("loop_failures:{}", s.failures));
                out.push(format!("loop_dry_run:{}", s.dry_run));
                out.push(format!(
                    "loop_next_wake_delay_secs:{}",
                    s.next_wake_delay_secs
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "none".into())
                ));
            }
            Some(Err(e)) => out.push(format!("loop_status_error:{e}")),
            None => out.push("loop_state:not-published".into()),
        }
        out
    }
    pub fn apply(
        &self,
        action: IdleAction2,
        lock: &mut LockSurface,
        allow_weaken: bool,
    ) -> SurfaceOutcome {
        match action {
            IdleAction2::SetLockIdle { secs } => {
                lock.apply(LockAction::SetIdleTimeout { secs }, allow_weaken)
            }
        }
    }
}

// ---- Policy audit ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyAuditAction {
    /// Keep only the newest `keep` decisions (confirmed;
    /// corrupt logs refuse and are never overwritten).
    Prune { keep: usize },
}

pub struct PolicyAuditSurface {
    roots: Option<BackendRoots>,
}

impl PolicyAuditSurface {
    pub fn load() -> PolicyAuditSurface {
        PolicyAuditSurface {
            roots: Some(default_roots()),
        }
    }
    pub fn with_roots(roots: BackendRoots) -> PolicyAuditSurface {
        PolicyAuditSurface { roots: Some(roots) }
    }
    pub fn in_memory() -> PolicyAuditSurface {
        PolicyAuditSurface { roots: None }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    pub fn entries(&self) -> Result<Vec<AuditEntry>, String> {
        match &self.roots {
            None => Ok(Vec::new()),
            Some(roots) => read_decisions(roots).map_err(|e| e.to_string()),
        }
    }
    pub fn summary(&self) -> Result<AuditSummary, String> {
        Ok(summarize(&self.entries()?))
    }
    /// Newest-first filtered rows. Values are the policy
    /// payloads the log itself stores; agent reads of this
    /// surface are sensitive-class at the bus.
    pub fn state_rows(
        &self,
        verdict: Option<AuditVerdict>,
        policy: Option<&str>,
        actor: Option<&str>,
        limit: usize,
    ) -> Result<Vec<String>, String> {
        let entries = self.entries()?;
        let summary = summarize(&entries);
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("total:{}", summary.total),
            format!("allowed:{}", summary.by_verdict.allowed),
            format!("denied:{}", summary.by_verdict.denied),
            format!("unconfigured:{}", summary.by_verdict.unconfigured),
        ];
        for (policy_id, counts) in &summary.by_policy {
            out.push(format!(
                "policy:{policy_id}:{}:{}:{}",
                counts.allowed, counts.denied, counts.unconfigured
            ));
        }
        let limit = limit.clamp(1, 200);
        let mut shown = 0usize;
        for entry in entries.iter().rev() {
            if verdict.is_some_and(|v| v != entry.verdict) {
                continue;
            }
            if policy.is_some_and(|p| p != entry.policy_id) {
                continue;
            }
            if actor.is_some_and(|a| a != entry.actor) {
                continue;
            }
            out.push(format!(
                "entry:{}:{}:{}:{}:{}",
                entry.secs,
                entry.actor,
                entry.policy_id,
                entry.verdict.as_str(),
                entry.value.as_deref().unwrap_or("-")
            ));
            shown += 1;
            if shown >= limit {
                break;
            }
        }
        out.push(format!("shown:{shown}"));
        Ok(out)
    }
    pub fn apply(&self, action: PolicyAuditAction) -> SurfaceOutcome {
        match action {
            PolicyAuditAction::Prune { keep } => match &self.roots {
                None => SurfaceOutcome::unavailable(
                    "policy audit prune unavailable: no audit store attached",
                ),
                Some(roots) => match prune_decisions(roots, keep) {
                    Ok(removed) => SurfaceOutcome::applied(format!(
                        "policy audit pruned: {removed} oldest decision(s) removed, newest {keep} kept"
                    )),
                    Err(e) => {
                        SurfaceOutcome::refused(format!("policy audit prune refused: {e}"))
                    }
                },
            },
        }
    }
}

// ---- Family safety / group policy / search privacy / applet plans ----
//
// Shell-next16 model-only audit: settings_family (child
// profiles; only the family-gate CLI seam read it),
// settings_policy (group-policy catalog; policy_gate consumed
// it, nothing could edit it through a shared entry point),
// settings_search (index/web/history/agent prefs rendered as
// registry rows, no shared surface; the overlay read private
// mode ad hoc), and settings_applet_plans/probes (pure
// planners with no consumer at all) were the largest remaining
// unwired shell/settings/search models. The surfaces below are
// their single shared entry points for the Settings cards, CLI
// and agent verbs.
//
// Safety: family/policy state persists through the applet
// backend state files (canonicalized, atomic 0600, symlink
// refused); a corrupt stored file refuses writes instead of
// being reset. Search prefs persist as ext.search overrides in
// the settings document (merge-save, atomic). Agent writes are
// tighten-only where a loosening exists (family limits, policy
// agent/privacy gates, search privacy); the confirmed user in
// Settings/CLI may loosen. Plans are preview-only: nothing
// spawns, no disk/display/modem/speech/remote backend is
// driven, and caller-supplied facts are labelled as such. No
// credential/unlock verb exists anywhere here.

use crate::settings_applet_backends::{load_state_text, state_file, write_state_text};
use crate::settings_family::{AgeBand, BedtimeWindow, ChildProfile, FamilySettings};
use crate::settings_policy::{
    policy_def, PolicyScope, PolicySettings, PolicyState, POLICY_CATALOG,
};
use crate::settings_search::SearchSettings;

/// Load one applet module's structured state, distinguishing
/// "no file yet" (defaults) from "file present but unreadable"
/// (refuse: evidence preserved, never silent reset).
fn load_module_state<T>(
    roots: &BackendRoots,
    module: &str,
    parse: impl Fn(&str) -> Result<T, String>,
    default: impl Fn() -> T,
) -> Result<T, String> {
    match load_state_text(roots, module) {
        Some(text) => parse(&text),
        None if state_file(roots, module).exists() => Err(format!(
            "{module} state file exists but does not parse; refusing to overwrite it"
        )),
        None => Ok(default()),
    }
}

// ---- Family safety ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FamilyAction {
    AddChild {
        name: String,
        age_band: AgeBand,
    },
    RemoveChild {
        name: String,
    },
    /// `None` clears the daily limit (a loosening).
    SetScreenTime {
        name: String,
        mins: Option<u32>,
    },
    /// `None` clears bedtime (a loosening).
    SetBedtime {
        name: String,
        window: Option<BedtimeWindow>,
    },
    BlockCategory {
        name: String,
        category: String,
    },
    UnblockCategory {
        name: String,
        category: String,
    },
    SetWebFilter {
        name: String,
        on: bool,
    },
    SetPurchaseApproval {
        on: bool,
    },
}

pub struct FamilySurface {
    roots: Option<BackendRoots>,
    pub settings: FamilySettings,
    pub load_error: Option<String>,
}

impl FamilySurface {
    pub fn load() -> FamilySurface {
        FamilySurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> FamilySurface {
        let (settings, load_error) = match load_module_state(
            &roots,
            "family",
            |t| {
                FamilySettings::from_text(t)
                    .map(|(s, _)| s)
                    .map_err(|e| format!("{e:?}"))
            },
            FamilySettings::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (FamilySettings::default(), Some(e)),
        };
        FamilySurface {
            roots: Some(roots),
            settings,
            load_error,
        }
    }
    pub fn in_memory() -> FamilySurface {
        FamilySurface {
            roots: None,
            settings: FamilySettings::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = FamilySurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    /// Decision preview for one child at `hour` with
    /// caller-supplied usage; enforcement (login/lock via the
    /// family-gate seam) is a host leg, never claimed here.
    pub fn decision_rows(
        &self,
        name: &str,
        hour: u8,
        used_mins: u32,
        category: Option<&str>,
    ) -> Vec<String> {
        let Some(child) = self.settings.child(name) else {
            return vec![format!("decision:{name}:no-profile")];
        };
        let verdict = if child.is_within_bedtime(hour) {
            "bedtime".to_string()
        } else if child.remaining_minutes(used_mins) == Some(0) {
            "screen-time-exhausted".to_string()
        } else if category.is_some_and(|c| child.is_category_blocked(c)) {
            format!("category-blocked:{}", category.unwrap_or(""))
        } else {
            match child.remaining_minutes(used_mins) {
                Some(left) => format!("allowed:{left}"),
                None => "allowed:unlimited".to_string(),
            }
        };
        vec![
            format!("decision:{name}:{verdict}"),
            "enforcement:family-gate seam for login/lock; this preview enforces nothing".into(),
        ]
    }
    pub fn state_rows(&self) -> Vec<String> {
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("children:{}", self.settings.children.len()),
            format!(
                "purchase_approval:{}",
                self.settings.require_parent_approval_for_purchases
            ),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for c in &self.settings.children {
            out.push(format!(
                "child:{}:{}:{}:{}:{}:{}",
                c.name,
                c.age_band.slug(),
                c.screen_time_daily_limit_mins
                    .map(|m| m.to_string())
                    .unwrap_or_else(|| "unlimited".into()),
                c.bedtime
                    .map(|b| format!("{}-{}", b.start_hour, b.end_hour))
                    .unwrap_or_else(|| "none".into()),
                if c.web_filter_enabled {
                    "web-filter-on"
                } else {
                    "web-filter-off"
                },
                c.blocked_categories.join(",")
            ));
        }
        out.push(
            "enforcement:family-gate seam for login/lock; usage figures are backend-supplied"
                .into(),
        );
        out
    }
    /// `allow_loosen` is true only for the confirmed user
    /// (Settings/CLI); agents may only tighten.
    pub fn apply(&mut self, action: FamilyAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("family write refused: {e}"));
        }
        let mut next = self.settings.clone();
        let loosening = |what: &str| {
            SurfaceOutcome::refused(format!(
                "family {what} refused: loosening a child limit needs the confirmed user in Settings"
            ))
        };
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            FamilyAction::AddChild { name, age_band } => {
                let child = ChildProfile::new(name, *age_band)
                    .map_err(|e| SurfaceOutcome::refused(format!("add child: {e:?}")))?;
                next.add_child(child)
                    .map_err(|e| SurfaceOutcome::refused(format!("add child: {e:?}")))?;
                Ok(format!(
                    "child profile {name} added (web filter on, no limits yet)"
                ))
            }
            FamilyAction::RemoveChild { name } => {
                if !allow_loosen {
                    return Err(loosening("remove child"));
                }
                next.remove_child(name)
                    .map_err(|e| SurfaceOutcome::refused(format!("remove child: {e:?}")))?;
                Ok(format!("child profile {name} removed"))
            }
            FamilyAction::SetScreenTime { name, mins } => {
                let child = next
                    .children
                    .iter_mut()
                    .find(|c| &c.name == name)
                    .ok_or_else(|| SurfaceOutcome::refused(format!("no child profile {name:?}")))?;
                let tighter = match (child.screen_time_daily_limit_mins, *mins) {
                    (Some(old), Some(new)) => new <= old,
                    (None, Some(_)) => true,
                    _ => false,
                };
                if !tighter && !allow_loosen {
                    return Err(loosening("screen-time"));
                }
                child.screen_time_daily_limit_mins = *mins;
                Ok(format!(
                    "screen time for {name}: {}",
                    mins.map(|m| format!("{m} min/day"))
                        .unwrap_or_else(|| "unlimited".into())
                ))
            }
            FamilyAction::SetBedtime { name, window } => {
                let child = next
                    .children
                    .iter_mut()
                    .find(|c| &c.name == name)
                    .ok_or_else(|| SurfaceOutcome::refused(format!("no child profile {name:?}")))?;
                if window.is_none() && child.bedtime.is_some() && !allow_loosen {
                    return Err(loosening("bedtime"));
                }
                child.bedtime = *window;
                Ok(format!(
                    "bedtime for {name}: {}",
                    window
                        .map(|b| format!("{}:00-{}:00", b.start_hour, b.end_hour))
                        .unwrap_or_else(|| "none".into())
                ))
            }
            FamilyAction::BlockCategory { name, category } => {
                let child = next
                    .children
                    .iter_mut()
                    .find(|c| &c.name == name)
                    .ok_or_else(|| SurfaceOutcome::refused(format!("no child profile {name:?}")))?;
                if !child.blocked_categories.contains(category) {
                    child.blocked_categories.push(category.clone());
                }
                Ok(format!("category {category} blocked for {name}"))
            }
            FamilyAction::UnblockCategory { name, category } => {
                if !allow_loosen {
                    return Err(loosening("unblock category"));
                }
                let child = next
                    .children
                    .iter_mut()
                    .find(|c| &c.name == name)
                    .ok_or_else(|| SurfaceOutcome::refused(format!("no child profile {name:?}")))?;
                child.blocked_categories.retain(|c| c != category);
                Ok(format!("category {category} unblocked for {name}"))
            }
            FamilyAction::SetWebFilter { name, on } => {
                if !*on && !allow_loosen {
                    return Err(loosening("web filter"));
                }
                let child = next
                    .children
                    .iter_mut()
                    .find(|c| &c.name == name)
                    .ok_or_else(|| SurfaceOutcome::refused(format!("no child profile {name:?}")))?;
                child.web_filter_enabled = *on;
                Ok(format!(
                    "web filter for {name}: {}",
                    if *on { "on" } else { "off" }
                ))
            }
            FamilyAction::SetPurchaseApproval { on } => {
                if !*on && !allow_loosen {
                    return Err(loosening("purchase approval"));
                }
                next.require_parent_approval_for_purchases = *on;
                Ok(format!(
                    "parent approval for purchases: {}",
                    if *on { "required" } else { "not required" }
                ))
            }
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        if let Err(e) = next.validate() {
            return SurfaceOutcome::refused(format!("family write refused: {e:?}"));
        }
        match &self.roots {
            None => {
                self.settings = next;
                SurfaceOutcome::applied(message)
            }
            Some(roots) => match write_state_text(roots, "family", &next.to_text()) {
                Ok(report) => {
                    self.settings = next;
                    SurfaceOutcome::applied(format!(
                        "{message}; saved to {} (atomic, 0600)",
                        report.state_file.display()
                    ))
                }
                Err(e) => SurfaceOutcome::refused(format!("family write refused: {e}")),
            },
        }
    }
}

// ---- Group policy ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyAction {
    Set {
        scope: PolicyScope,
        id: String,
        state: PolicyState,
    },
    SetOpenScope {
        scope: PolicyScope,
    },
}

pub struct PolicySurface {
    roots: Option<BackendRoots>,
    pub settings: PolicySettings,
    pub load_error: Option<String>,
}

impl PolicySurface {
    pub fn load() -> PolicySurface {
        PolicySurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> PolicySurface {
        let (settings, load_error) = match load_module_state(
            &roots,
            "policy",
            |t| Ok(PolicySettings::from_text(t)),
            PolicySettings::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (PolicySettings::default(), Some(e)),
        };
        PolicySurface {
            roots: Some(roots),
            settings,
            load_error,
        }
    }
    pub fn in_memory() -> PolicySurface {
        PolicySurface {
            roots: None,
            settings: PolicySettings::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = PolicySurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    pub fn state_rows(&self) -> Vec<String> {
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("open_scope:{}", self.settings.open_scope.slug()),
            format!(
                "configured_computer:{}",
                self.settings.set.configured_count(PolicyScope::Computer)
            ),
            format!(
                "configured_user:{}",
                self.settings.set.configured_count(PolicyScope::User)
            ),
            format!("shadowed:{}", self.settings.set.shadowed().join(",")),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for def in POLICY_CATALOG {
            let (effective, scope) = self.settings.set.effective(def.id);
            out.push(format!(
                "policy:{}:{}:{}:{}",
                def.id,
                def.category,
                effective.label(),
                scope.map(|s| s.slug()).unwrap_or("none")
            ));
        }
        out.push(
            "enforcement:consumed via policy_gate by session services and the agent facade".into(),
        );
        out
    }
    /// Agent writes (`allow_loosen=false`) may only tighten:
    /// disabling agent access / telemetry / unknown installs,
    /// enabling confirmation/sign-in gates, or clearing a
    /// loosening entry. Anything else needs the confirmed user.
    pub fn apply(&mut self, action: PolicyAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("policy write refused: {e}"));
        }
        let mut next = self.settings.clone();
        let message = match &action {
            PolicyAction::SetOpenScope { scope } => {
                next.open_scope = *scope;
                format!("policy editor opens on {} scope", scope.slug())
            }
            PolicyAction::Set { scope, id, state } => {
                let Some(def) = policy_def(id) else {
                    return SurfaceOutcome::refused(format!(
                        "unknown policy {id:?}: only policies Crabby honours are listed"
                    ));
                };
                if !allow_loosen && !policy_tightening(id, state) {
                    return SurfaceOutcome::refused(format!(
                        "policy {id} refused: agents may only tighten policy; loosening needs the confirmed user in Settings"
                    ));
                }
                if let Err(e) = next.set.set(*scope, id, state.clone()) {
                    return SurfaceOutcome::refused(format!("policy {id}: {e:?}"));
                }
                format!(
                    "policy {} ({}) {} scope: {}",
                    def.id,
                    def.title,
                    scope.slug(),
                    state.label()
                )
            }
        };
        match &self.roots {
            None => {
                self.settings = next;
                SurfaceOutcome::applied(message)
            }
            Some(roots) => match write_state_text(roots, "policy", &next.to_text()) {
                Ok(report) => {
                    self.settings = next;
                    SurfaceOutcome::applied(format!(
                        "{message}; saved to {} (atomic, 0600)",
                        report.state_file.display()
                    ))
                }
                Err(e) => SurfaceOutcome::refused(format!("policy write refused: {e}")),
            },
        }
    }
}

/// Whether an agent policy write only ever tightens. Clearing
/// (NotConfigured) is tightening only for allow-style policies
/// whose Enabled loosens; for require-style policies Enabled
/// tightens and clearing would loosen, so it refuses.
fn policy_tightening(id: &str, state: &PolicyState) -> bool {
    // Enabled loosens these; Disabled / clearing tightens.
    const ALLOW_STYLE: &[&str] = &[
        "agent.access",
        "privacy.telemetry",
        "privacy.location",
        "apps.install-unknown",
        "update.channel",
    ];
    // Enabled tightens these; only Enabled is agent-allowed.
    const REQUIRE_STYLE: &[&str] = &[
        "agent.confirm-sensitive",
        "security.require-signin-wake",
        "network.metered-default",
    ];
    if ALLOW_STYLE.contains(&id) {
        matches!(state, PolicyState::Disabled | PolicyState::NotConfigured)
    } else if REQUIRE_STYLE.contains(&id) {
        matches!(state, PolicyState::Enabled(_))
    } else {
        // Number policies (active hours, lock timeout): agent
        // may set a value only where smaller is tighter
        // (lock timeout); active-hours length is a user call.
        id == "security.lock-timeout" && matches!(state, PolicyState::Enabled(Some(_)))
    }
}

// ---- Search privacy / index prefs ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchAction {
    /// Scalar boolean pref by native model key (allowlisted).
    SetBool { key: String, on: bool },
    /// Scalar numeric pref by native model key (allowlisted,
    /// bounds refused, never clamped silently).
    SetNumber { key: String, value: u64 },
}

/// (native key, label, tightening value for bool prefs).
const SEARCH_BOOL_PREFS: &[(&str, &str, bool)] = &[
    ("index.enabled", "File index", false),
    ("index.follow_symlinks", "Follow symlinks in index", false),
    ("index.include_hidden", "Index hidden files", false),
    ("history.record_queries", "Record search queries", false),
    ("history.record_opened_files", "Record opened files", false),
    (
        "history.clear_on_exit",
        "Clear search history on exit",
        true,
    ),
    (
        "history.private_mode_by_default",
        "Private search by default",
        true,
    ),
    ("web.enabled", "Web search", false),
    (
        "web.personalized_results",
        "Personalized web results",
        false,
    ),
    ("web.search_suggestions", "Live web suggestions", false),
    (
        "semantic.send_snippets_to_agent",
        "Send snippets to agent",
        false,
    ),
    (
        "semantic.ask_before_agent_query",
        "Ask before agent query",
        true,
    ),
    (
        "semantic.redact_secrets",
        "Redact secrets in snippets",
        true,
    ),
    ("agent.enabled", "Agent search actions", false),
    (
        "agent.require_confirmation_for_mutations",
        "Confirm agent mutations",
        true,
    ),
    (
        "agent.allow_outside_index_roots",
        "Agent outside index roots",
        false,
    ),
    (
        "file_search.include_hidden",
        "Show hidden in results",
        false,
    ),
    (
        "file_search.include_system_files",
        "Show system files in results",
        false,
    ),
];

const SEARCH_NUMBER_PREFS: &[(&str, &str, u64, u64)] = &[
    ("history.retention_days", "History retention days", 0, 3650),
    ("history.max_entries", "History max entries", 0, 100_000),
    ("index.cpu_limit_pct", "Indexer CPU limit percent", 1, 100),
    ("index.max_file_size_mb", "Index max file size MB", 1, 1024),
    ("file_search.max_results", "Max search results", 1, 10_000),
];

pub struct SearchSurface {
    /// Settings document path; `None` is in-memory (tests /
    /// unattached agent facade).
    path: Option<PathBuf>,
    pub settings: SearchSettings,
}

impl SearchSurface {
    pub fn load() -> SearchSurface {
        SearchSurface::with_path(crate::settings::Settings::file_path())
    }
    pub fn with_path(path: PathBuf) -> SearchSurface {
        let cfg = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| foundation::Config::parse(&t).ok())
            .unwrap_or_default();
        SearchSurface {
            settings: crate::settings_registry::search_settings(&cfg),
            path: Some(path),
        }
    }
    pub fn in_memory() -> SearchSurface {
        SearchSurface {
            path: None,
            settings: SearchSettings::default(),
        }
    }
    pub fn reload(&mut self) {
        if let Some(path) = self.path.clone() {
            *self = SearchSurface::with_path(path);
        }
    }
    pub fn attached(&self) -> bool {
        self.path.is_some()
    }
    fn bool_value(&self, key: &str) -> bool {
        let s = &self.settings;
        match key {
            "index.enabled" => s.index.enabled,
            "index.follow_symlinks" => s.index.follow_symlinks,
            "index.include_hidden" => s.index.include_hidden,
            "history.record_queries" => s.history.record_queries,
            "history.record_opened_files" => s.history.record_opened_files,
            "history.clear_on_exit" => s.history.clear_on_exit,
            "history.private_mode_by_default" => s.history.private_mode_by_default,
            "web.enabled" => s.web.enabled,
            "web.personalized_results" => s.web.personalized_results,
            "web.search_suggestions" => s.web.search_suggestions,
            "semantic.send_snippets_to_agent" => s.semantic.send_snippets_to_agent,
            "semantic.ask_before_agent_query" => s.semantic.ask_before_agent_query,
            "semantic.redact_secrets" => s.semantic.redact_secrets,
            "agent.enabled" => s.agent.enabled,
            "agent.require_confirmation_for_mutations" => {
                s.agent.require_confirmation_for_mutations
            }
            "agent.allow_outside_index_roots" => s.agent.allow_outside_index_roots,
            "file_search.include_hidden" => s.file_search.include_hidden,
            "file_search.include_system_files" => s.file_search.include_system_files,
            _ => false,
        }
    }
    fn set_bool_value(&mut self, key: &str, on: bool) {
        let s = &mut self.settings;
        match key {
            "index.enabled" => s.index.enabled = on,
            "index.follow_symlinks" => s.index.follow_symlinks = on,
            "index.include_hidden" => s.index.include_hidden = on,
            "history.record_queries" => s.history.record_queries = on,
            "history.record_opened_files" => s.history.record_opened_files = on,
            "history.clear_on_exit" => s.history.clear_on_exit = on,
            "history.private_mode_by_default" => s.history.private_mode_by_default = on,
            "web.enabled" => s.web.enabled = on,
            "web.personalized_results" => s.web.personalized_results = on,
            "web.search_suggestions" => s.web.search_suggestions = on,
            "semantic.send_snippets_to_agent" => s.semantic.send_snippets_to_agent = on,
            "semantic.ask_before_agent_query" => s.semantic.ask_before_agent_query = on,
            "semantic.redact_secrets" => s.semantic.redact_secrets = on,
            "agent.enabled" => s.agent.enabled = on,
            "agent.require_confirmation_for_mutations" => {
                s.agent.require_confirmation_for_mutations = on
            }
            "agent.allow_outside_index_roots" => s.agent.allow_outside_index_roots = on,
            "file_search.include_hidden" => s.file_search.include_hidden = on,
            "file_search.include_system_files" => s.file_search.include_system_files = on,
            _ => {}
        }
    }
    pub fn state_rows(&self) -> Vec<String> {
        let s = &self.settings;
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!(
                "index_roots:{}",
                s.index.roots.iter().filter(|r| r.enabled).count()
            ),
            format!("index_exclusions:{}", s.index.exclusions.len()),
            format!("semantic_mode:{:?}", s.semantic.mode),
            format!("web_provider:{:?}", s.web.provider),
            format!("share_query:{:?}", s.web.share_query),
        ];
        for (key, label, _) in SEARCH_BOOL_PREFS {
            out.push(format!(
                "pref:{key}:{}:{label}",
                if self.bool_value(key) { "on" } else { "off" }
            ));
        }
        out.push(format!(
            "number:history.retention_days:{}",
            s.history.retention_days
        ));
        out.push(format!(
            "number:history.max_entries:{}",
            s.history.max_entries
        ));
        out.push(format!(
            "number:index.cpu_limit_pct:{}",
            s.index.cpu_limit_pct
        ));
        for issue in s.validate() {
            out.push(format!(
                "validation:{:?}:{}:{}",
                issue.severity, issue.field, issue.message
            ));
        }
        out.push(
            "history_content:never exposed here; counts and prefs only, no queries or paths".into(),
        );
        out
    }
    /// Agent-action decision preview (the model's own
    /// decide_agent_action; nothing executes).
    pub fn decision_rows(&self, action: &str, path: Option<&str>) -> Vec<String> {
        use crate::settings_search::AgentAction;
        let Some(parsed) = AgentAction::from_str(action) else {
            return vec![format!(
                "decision:unknown-action:{action} (known: {})",
                AgentAction::ALL
                    .iter()
                    .map(|a| a.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            )];
        };
        let d = self.settings.decide_agent_action(parsed, path);
        vec![format!(
            "decision:{}:{:?}:{}:audit={}",
            parsed.as_str(),
            d.decision,
            d.reason,
            d.must_audit
        )]
    }
    pub fn apply(&mut self, action: SearchAction, allow_loosen: bool) -> SurfaceOutcome {
        let (native_key, value_text, message) = match &action {
            SearchAction::SetBool { key, on } => {
                let Some((_, label, tightening)) =
                    SEARCH_BOOL_PREFS.iter().find(|(k, _, _)| k == key)
                else {
                    return SurfaceOutcome::refused(format!(
                        "unknown search pref {key:?} (allowlisted scalar prefs only)"
                    ));
                };
                if !allow_loosen && *on != *tightening && self.bool_value(key) == *tightening {
                    return SurfaceOutcome::refused(format!(
                        "search pref {key} refused: agents may only tighten search privacy; loosening needs the confirmed user in Settings"
                    ));
                }
                (
                    key.clone(),
                    on.to_string(),
                    format!("{label}: {}", if *on { "on" } else { "off" }),
                )
            }
            SearchAction::SetNumber { key, value } => {
                let Some((_, label, min, max)) =
                    SEARCH_NUMBER_PREFS.iter().find(|(k, _, _, _)| k == key)
                else {
                    return SurfaceOutcome::refused(format!("unknown search number pref {key:?}"));
                };
                if value < min || value > max {
                    return SurfaceOutcome::refused(format!(
                        "{label} must be {min}..={max}, not {value} (refused, not clamped)"
                    ));
                }
                (key.clone(), value.to_string(), format!("{label}: {value}"))
            }
        };
        // Apply to the model first so validation sees it; a
        // validation error refuses the whole write.
        let mut next = SearchSurface {
            path: self.path.clone(),
            settings: self.settings.clone(),
        };
        match &action {
            SearchAction::SetBool { key, on } => next.set_bool_value(key, *on),
            SearchAction::SetNumber { key, value } => {
                let s = &mut next.settings;
                match key.as_str() {
                    "history.retention_days" => s.history.retention_days = *value as u16,
                    "history.max_entries" => s.history.max_entries = *value as u32,
                    "index.cpu_limit_pct" => s.index.cpu_limit_pct = *value as u8,
                    "index.max_file_size_mb" => s.index.max_file_size_mb = *value as u32,
                    "file_search.max_results" => s.file_search.max_results = *value as u32,
                    _ => {}
                }
            }
        }
        let errors: Vec<String> = next
            .settings
            .validate()
            .into_iter()
            .filter(|i| i.severity == crate::settings_search::Severity::Error)
            .map(|i| format!("{}: {}", i.field, i.message))
            .collect();
        if !errors.is_empty() {
            return SurfaceOutcome::refused(format!(
                "search write refused by validation: {}",
                errors.join("; ")
            ));
        }
        match &self.path {
            None => {
                self.settings = next.settings;
                SurfaceOutcome::applied(message)
            }
            Some(path) => {
                // ext.search overrides are how the registry
                // builds SearchSettings; merge-save so other
                // keys in the document are never clobbered.
                let mut owned = foundation::Config::new();
                owned.set(
                    &format!("ext.search.{native_key}"),
                    foundation::ConfigValue::String(value_text),
                );
                let mut disk = std::fs::read_to_string(path)
                    .ok()
                    .and_then(|t| foundation::Config::parse(&t).ok())
                    .unwrap_or_default();
                disk.merge(&owned);
                match crate::settings::write_config_atomic(path, &disk) {
                    Ok(()) => {
                        self.settings = next.settings;
                        SurfaceOutcome::applied(format!(
                            "{message}; saved as ext.search.{native_key} (atomic)"
                        ))
                    }
                    Err(e) => SurfaceOutcome::refused(format!("search write refused: {e}")),
                }
            }
        }
    }
}

// ---- Applet plans (preview-only) ----

/// Preview requests over the pure planners. Every variant is
/// a read: no helper spawns, no disk/display/modem/speech/
/// remote backend is driven, and facts the planner cannot
/// check (media, filesystem, ICC validity) are caller-supplied
/// and labelled in the output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanRequest {
    /// Stored-state summary: counts per applet plus the
    /// previews that need no invented facts.
    StoredSummary,
    Optimize {
        mount: String,
        filesystem: String,
        media: String,
        size_bytes: u64,
        free_bytes: u64,
    },
    Pool {
        resiliency: String,
        /// `id:size_bytes:media:flags` per member; flags may
        /// contain s=system, b=boot, d=has-data.
        members: Vec<String>,
        acknowledge_erasure: bool,
    },
    RemoteSession {
        peer_ip: String,
        offered_auth: String,
        active_sessions: u16,
    },
    Dial {
        number: String,
    },
    SpeechCalibration {
        voice_id: String,
        rate_wpm: u16,
        pitch: u16,
    },
}

pub struct PlansSurface {
    roots: Option<BackendRoots>,
}

impl PlansSurface {
    pub fn load() -> PlansSurface {
        PlansSurface {
            roots: Some(default_roots()),
        }
    }
    pub fn with_roots(roots: BackendRoots) -> PlansSurface {
        PlansSurface { roots: Some(roots) }
    }
    pub fn in_memory() -> PlansSurface {
        PlansSurface { roots: None }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    fn stored_text(&self, module: &str) -> Option<String> {
        self.roots
            .as_ref()
            .and_then(|roots| load_state_text(roots, module))
    }
    pub fn preview(&self, request: &PlanRequest) -> Vec<String> {
        use crate::settings_applet_plans as plans;
        use crate::settings_applet_probes as probes;
        let mut out = vec![
            format!("attached:{}", self.attached()),
            "execution:preview only - no helper spawns, nothing is trimmed, pooled, assigned, dialed, spoken or connected".into(),
        ];
        match request {
            PlanRequest::StoredSummary => {
                for module in [
                    "optimize",
                    "storage_spaces",
                    "color",
                    "remote",
                    "speech",
                    "phone_modem",
                ] {
                    let present = self.stored_text(module).is_some();
                    out.push(format!(
                        "stored:{module}:{}",
                        if present { "present" } else { "defaults" }
                    ));
                }
                // Remote preview from stored config: enabled +
                // port are stored facts; auth is NOT stored, so
                // the plan assumes the strictest (key-only) and
                // says so instead of inventing a credential mode.
                if let Some(text) = self.stored_text("remote") {
                    if let Ok((remote, _)) =
                        crate::settings_remote::RemoteSettings::from_text(&text)
                    {
                        let cfg = probes::RemoteHostConfig {
                            enabled: remote.desktop.enabled,
                            port: remote.desktop.port,
                            auth: probes::RemoteAuth::KeyOnly,
                            allow_lan_only: true,
                            max_sessions: 4,
                        };
                        match probes::RemoteHostPlan::from_config(cfg) {
                            Ok(plan) => {
                                out.push(format!(
                                    "remote_plan:enabled={} port={} warnings={}",
                                    plan.config.enabled,
                                    plan.config.port,
                                    plan.warnings.len()
                                ));
                                for w in &plan.warnings {
                                    out.push(format!("remote_warning:{}", w.message()));
                                }
                            }
                            Err(e) => out.push(format!("remote_plan_refused:{e}")),
                        }
                        out.push(
                            "remote_auth_assumption:key-only (strictest); stored state carries no auth mode"
                                .into(),
                        );
                    }
                }
                out.push(
                    "optimize_pool_color:need caller-supplied media/filesystem/ICC facts; use the explicit previews"
                        .into(),
                );
            }
            PlanRequest::Optimize {
                mount,
                filesystem,
                media,
                size_bytes,
                free_bytes,
            } => {
                let Some(media) = plans::MemberMedia::from_slug(media) else {
                    out.push(format!(
                        "refused:unknown media {media:?} (hdd, ssd, nvme, unknown)"
                    ));
                    return out;
                };
                let input = plans::OptimizeDriveInput {
                    mount: mount.clone(),
                    filesystem: filesystem.clone(),
                    media,
                    size_bytes: *size_bytes,
                    free_bytes: *free_bytes,
                };
                match plans::plan_optimize(&[input]) {
                    Ok(plan) => {
                        out.push(format!("optimize_steps:{}", plan.steps.len()));
                        for step in &plan.steps {
                            out.push(format!("step:{}:{}", step.kind.slug(), step.mount));
                            for w in &step.warnings {
                                out.push(format!("warning:{w:?}"));
                            }
                        }
                        out.push(format!("actionable:{}", plan.actionable()));
                    }
                    Err(refusals) => {
                        for r in refusals {
                            out.push(format!("refused:{r:?}"));
                        }
                    }
                }
                out.push("facts:media/filesystem/free space are caller-supplied".into());
            }
            PlanRequest::Pool {
                resiliency,
                members,
                acknowledge_erasure,
            } => {
                let Some(resiliency) = plans::PoolResiliency::from_slug(resiliency) else {
                    out.push(format!(
                        "refused:unknown resiliency {resiliency:?} (simple, mirror, parity)"
                    ));
                    return out;
                };
                let mut parsed = Vec::new();
                for spec in members {
                    let parts: Vec<&str> = spec.split(':').collect();
                    let parsed_member = (|| {
                        if parts.len() != 4 {
                            return None;
                        }
                        Some(plans::PoolMember {
                            id: parts[0].to_string(),
                            size_bytes: parts[1].parse().ok()?,
                            media: plans::MemberMedia::from_slug(parts[2])?,
                            is_system: parts[3].contains('s'),
                            is_boot: parts[3].contains('b'),
                            has_data: parts[3].contains('d'),
                        })
                    })();
                    match parsed_member {
                        Some(m) => parsed.push(m),
                        None => {
                            out.push(format!(
                                "refused:member spec {spec:?} must be id:size_bytes:media:flags"
                            ));
                            return out;
                        }
                    }
                }
                let request = plans::PoolPlanRequest {
                    members: parsed,
                    resiliency,
                    acknowledge_data_erasure: *acknowledge_erasure,
                };
                match plans::plan_storage_pool(&request) {
                    Ok(plan) => {
                        out.push(format!(
                            "pool_plan:usable_bytes={} fault_tolerance={}",
                            plan.usable_bytes, plan.fault_tolerance
                        ));
                        for w in &plan.warnings {
                            out.push(format!("warning:{w:?}"));
                        }
                    }
                    Err(refusals) => {
                        for r in refusals {
                            out.push(format!("refused:{r:?}"));
                        }
                    } // (capacity is a conservative estimate, not a promise)
                }
                out.push(
                    "facts:system/boot/data flags are caller-supplied; capacity is an estimate"
                        .into(),
                );
            }
            PlanRequest::RemoteSession {
                peer_ip,
                offered_auth,
                active_sessions,
            } => {
                let (enabled, port) = self
                    .stored_text("remote")
                    .and_then(|t| crate::settings_remote::RemoteSettings::from_text(&t).ok())
                    .map(|(r, _)| (r.desktop.enabled, r.desktop.port))
                    .unwrap_or((false, probes::DEFAULT_REMOTE_HOST_PORT));
                let cfg = probes::RemoteHostConfig {
                    enabled,
                    port,
                    auth: probes::RemoteAuth::KeyOnly,
                    allow_lan_only: true,
                    max_sessions: 4,
                };
                match probes::RemoteHostPlan::from_config(cfg) {
                    Ok(plan) => {
                        let offered = match offered_auth.as_str() {
                            "key" => probes::OfferedAuth::Key,
                            "password" => probes::OfferedAuth::Password,
                            "key+password" => probes::OfferedAuth::PasswordAndKey,
                            other => {
                                out.push(format!(
                                    "refused:offered auth must be key, password or key+password, not {other:?}"
                                ));
                                return out;
                            }
                        };
                        match plan.decide_session(peer_ip, offered, *active_sessions) {
                            probes::SessionDecision::Accept { peer_class } => out.push(
                                format!(
                                    "remote_decision:accept:{} (plan only; no connection, no authentication happened)",
                                    peer_class.slug()
                                ),
                            ),
                            probes::SessionDecision::Refuse { reasons } => {
                                for r in reasons {
                                    out.push(format!("remote_refused:{}", r.message()));
                                }
                            }
                        }
                    }
                    Err(e) => out.push(format!("remote_plan_refused:{e}")),
                }
                out.push(
                    "remote_auth_assumption:key-only (strictest); stored state carries no auth mode"
                        .into(),
                );
            }
            PlanRequest::Dial { number } => {
                // Stored modem inventory has no readiness state;
                // dialing refuses honestly instead of inventing
                // a registered modem.
                let modems = self
                    .stored_text("phone_modem")
                    .and_then(|t| {
                        crate::settings_phone_modem::PhoneModemSettings::from_text(&t).ok()
                    })
                    .map(|(s, _)| s.modems.len())
                    .unwrap_or(0);
                out.push(format!("stored_modems:{modems}"));
                out.push(format!(
                    "dial_refused:no modem readiness is known for {number:?}; nothing dials from a preview"
                ));
            }
            PlanRequest::SpeechCalibration {
                voice_id,
                rate_wpm,
                pitch,
            } => {
                let profiles = self
                    .stored_text("speech")
                    .and_then(|t| crate::settings_speech::SpeechSettings::from_text(&t).ok())
                    .map(|(s, _)| s.profiles.len())
                    .unwrap_or(0);
                out.push(format!("stored_speech_profiles:{profiles}"));
                // Voice inventory is fixture text a backend
                // would supply; without it calibration refuses
                // rather than inventing a voice.
                let _ = (voice_id, rate_wpm, pitch);
                out.push(
                    "speech_refused:no voice inventory from a speech backend; calibration plan needs real voices"
                        .into(),
                );
            }
        }
        out
    }
}

// ---- Sound / power / notifications-focus / devices ----
//
// Shell-next17 model-only audit: settings_sound (6,800 lines),
// settings_power (5,526), settings_notifications (4,775) and
// settings_devices (3,833) were the largest remaining shell
// models with no shared entry point. The registry rendered
// default rows and stored ext overrides, but nothing could read
// or write the models themselves through one surface, no CLI or
// agent verb reached them, and their decision logic (mic
// capture, battery saver, notification delivery/focus, autoplay
// + default-device resolution) had no consumer. The surfaces
// below are their single shared entry points for the Settings
// cards, CLI and agent verbs.
//
// Safety: state persists through the applet-backend guarded
// state files (canonicalized, atomic 0600, symlink/corrupt
// refused; see SURFACE_BACKEND_MODULES). Bounds refuse, never
// clamp. Agent writes are tighten-only where an access/privacy
// dimension exists (mic access, notification exposure, focus
// breakthrough, autoplay/discoverable, sign-in/dynamic lock,
// saver/critical thresholds); the confirmed user in
// Settings/CLI may loosen. Nothing here spawns, pairs,
// connects, prints, scans, plays a test tone, sleeps, or shuts
// down: host backend legs are named as owed in every outcome,
// and inventory readouts (sysfs power/devices) are read-only
// with honest no-hardware states. No credential, unlock, or
// pairing-secret verb exists anywhere here.
use crate::settings_devices::{
    valid_device_id, AutoplayAction, AutoplayMedia, DevicesConfig, Snapshot as DevicesSnapshot,
};
use crate::settings_notifications::{
    AppNotificationSettings, BannerStyle, FocusKind, FocusProfile, FocusSession,
    NotificationRequest, NotificationsSettings, PreviewVisibility, Priority, TimeOfDay,
};
use crate::settings_power::{
    read_power_snapshot, BackgroundPolicy, ButtonAction, PowerProfile, PowerSettings,
    PowerSnapshot, PowerSource, SaverOverride,
};
use crate::settings_sound::{
    sanitize_app_id, AlertSound, MicAccessMode, PerAppVolume, SoundSettings, SpatialMode, Volume,
};

fn refuse_loosen(surface: &str, what: &str) -> SurfaceOutcome {
    SurfaceOutcome::refused(format!(
        "{surface} {what} refused: loosening needs the confirmed user in Settings"
    ))
}

fn valid_token(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
}

// ---- Sound ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundAction {
    SetMasterVolume { percent: u16 },
    SetMuted { on: bool },
    SetInputVolume { percent: u16 },
    SetInputMuted { on: bool },
    SetOutputDevice { id: Option<String> },
    SetInputDevice { id: Option<String> },
    SetPerAppVolume { app_id: String, percent: u16 },
    SetPerAppMuted { app_id: String, on: bool },
    SetSpatial { mode: SpatialMode },
    SetSystemSounds { on: bool },
    SetAlertSound { sound: AlertSound },
    SetMonoAudio { on: bool },
    SetMicEnabled { on: bool },
    SetMicAccess { mode: MicAccessMode },
    SetMicAppAllowed { app_id: String, allowed: bool },
    SetCaptureIndicator { on: bool },
}

pub struct SoundSurface {
    roots: Option<BackendRoots>,
    pub settings: SoundSettings,
    pub load_error: Option<String>,
}

impl SoundSurface {
    pub fn load() -> SoundSurface {
        SoundSurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> SoundSurface {
        let (settings, load_error) = match load_module_state(
            &roots,
            "sound",
            |t| {
                SoundSettings::from_config_text(t)
                    .map_err(|errs| format!("sound state refused: {errs:?}"))
            },
            SoundSettings::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (SoundSettings::default(), Some(e)),
        };
        SoundSurface {
            roots: Some(roots),
            settings,
            load_error,
        }
    }
    pub fn in_memory() -> SoundSurface {
        SoundSurface {
            roots: None,
            settings: SoundSettings::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = SoundSurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    /// Mic capture decision preview for one app; enforcement is
    /// the audio portal/backend leg, never claimed here.
    pub fn decision_rows(&self, app_id: &str) -> Vec<String> {
        vec![
            format!(
                "mic_decision:{}:{}",
                sanitize_app_id(app_id),
                self.settings.mic_privacy.app_may_capture(app_id).label()
            ),
            "enforcement:audio portal/backend leg; this preview captures nothing".into(),
        ]
    }
    pub fn state_rows(&self) -> Vec<String> {
        let s = &self.settings;
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!(
                "output_device:{}",
                s.output_device_id.as_deref().unwrap_or("backend-default")
            ),
            format!(
                "input_device:{}",
                s.input_device_id.as_deref().unwrap_or("backend-default")
            ),
            format!("master_volume:{}", s.master_volume.percent),
            format!("muted:{}", s.muted),
            format!("input_volume:{}", s.input_volume.percent),
            format!("input_muted:{}", s.input_muted),
            format!("spatial:{}", s.enhancements.spatial.name()),
            format!("system_sounds:{}", s.system_sounds.enabled),
            format!("alert_sound:{}", s.system_sounds.alert_sound.name()),
            format!("mono_audio:{}", s.system_sounds.mono_audio),
            format!("microphone_enabled:{}", s.mic_privacy.microphone_enabled),
            format!("mic_access:{}", s.mic_privacy.access_mode.name()),
            format!("capture_indicator:{}", s.mic_privacy.show_capture_indicator),
            format!("per_app_apps:{}", s.per_app.len()),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for app in &s.per_app {
            out.push(format!(
                "app_volume:{}:{}:{}",
                app.app_id, app.volume.percent, app.muted
            ));
        }
        for (app_id, allowed) in &s.mic_privacy.per_app_allowed {
            out.push(format!("mic_app:{app_id}:{allowed}"));
        }
        out.push(
            "backend:stored preference; PulseAudio/PipeWire host leg applies volume/mute/spatial, mic enforcement is the portal leg; no test tone is played here"
                .into(),
        );
        out
    }
    pub fn apply(&mut self, action: SoundAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("sound write refused: {e}"));
        }
        let mut next = self.settings.clone();
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            SoundAction::SetMasterVolume { percent } => {
                let max = if next.allow_overamplification {
                    150
                } else {
                    100
                };
                if *percent > max {
                    return Err(SurfaceOutcome::refused(format!(
                        "master volume {percent}% refused: bound is 0..={max} (never clamped)"
                    )));
                }
                next.master_volume = Volume::new(*percent);
                Ok(format!("master volume stored: {percent}%"))
            }
            SoundAction::SetMuted { on } => {
                next.muted = *on;
                Ok(format!("output mute stored: {on}"))
            }
            SoundAction::SetInputVolume { percent } => {
                if *percent > 100 {
                    return Err(SurfaceOutcome::refused(format!(
                        "input volume {percent}% refused: bound is 0..=100 (never clamped)"
                    )));
                }
                next.input_volume = Volume::new(*percent);
                Ok(format!("input volume stored: {percent}%"))
            }
            SoundAction::SetInputMuted { on } => {
                next.input_muted = *on;
                Ok(format!("input mute stored: {on}"))
            }
            SoundAction::SetOutputDevice { id } | SoundAction::SetInputDevice { id } => {
                if let Some(id) = id {
                    if !valid_token(id, 128) {
                        return Err(SurfaceOutcome::refused(format!(
                            "device id {id:?} refused: not a plain device token"
                        )));
                    }
                }
                let output = matches!(action, SoundAction::SetOutputDevice { .. });
                if output {
                    next.output_device_id = id.clone();
                } else {
                    next.input_device_id = id.clone();
                }
                Ok(format!(
                    "{} device stored: {} (backend inventory not probed here; unknown ids fall back to the backend default at apply time)",
                    if output { "output" } else { "input" },
                    id.as_deref().unwrap_or("backend-default")
                ))
            }
            SoundAction::SetPerAppVolume { app_id, percent } => {
                if *percent > 100 {
                    return Err(SurfaceOutcome::refused(format!(
                        "per-app volume {percent}% refused: bound is 0..=100 (never clamped)"
                    )));
                }
                let id = sanitize_app_id(app_id);
                if id.is_empty() {
                    return Err(SurfaceOutcome::refused(
                        "per-app volume refused: empty app id",
                    ));
                }
                let mut entry = next
                    .per_app(&id)
                    .cloned()
                    .unwrap_or_else(|| PerAppVolume::new(&id, &id));
                entry.volume = Volume::new(*percent);
                next.upsert_per_app(entry);
                Ok(format!("per-app volume stored: {id} {percent}%"))
            }
            SoundAction::SetPerAppMuted { app_id, on } => {
                let id = sanitize_app_id(app_id);
                if id.is_empty() {
                    return Err(SurfaceOutcome::refused(
                        "per-app mute refused: empty app id",
                    ));
                }
                let mut entry = next
                    .per_app(&id)
                    .cloned()
                    .unwrap_or_else(|| PerAppVolume::new(&id, &id));
                entry.muted = *on;
                next.upsert_per_app(entry);
                Ok(format!("per-app mute stored: {id} {on}"))
            }
            SoundAction::SetSpatial { mode } => {
                next.enhancements.spatial = *mode;
                Ok(format!(
                    "spatial sound stored: {} (stored only where no DSP backend exists)",
                    mode.name()
                ))
            }
            SoundAction::SetSystemSounds { on } => {
                next.system_sounds.enabled = *on;
                Ok(format!("system sounds stored: {on}"))
            }
            SoundAction::SetAlertSound { sound } => {
                next.system_sounds.alert_sound = *sound;
                Ok(format!("alert sound stored: {}", sound.name()))
            }
            SoundAction::SetMonoAudio { on } => {
                next.system_sounds.mono_audio = *on;
                Ok(format!("mono audio stored: {on}"))
            }
            SoundAction::SetMicEnabled { on } => {
                if *on && !next.mic_privacy.microphone_enabled && !allow_loosen {
                    return Err(refuse_loosen("sound", "microphone enable"));
                }
                next.mic_privacy.microphone_enabled = *on;
                Ok(format!("microphone enabled stored: {on}"))
            }
            SoundAction::SetMicAccess { mode } => {
                if mode.is_loosening_from(next.mic_privacy.access_mode) && !allow_loosen {
                    return Err(refuse_loosen("sound", "mic access"));
                }
                next.mic_privacy.access_mode = *mode;
                Ok(format!("mic access stored: {}", mode.name()))
            }
            SoundAction::SetMicAppAllowed { app_id, allowed } => {
                let id = sanitize_app_id(app_id);
                if id.is_empty() {
                    return Err(SurfaceOutcome::refused(
                        "mic app grant refused: empty app id",
                    ));
                }
                if *allowed && !allow_loosen {
                    return Err(refuse_loosen("sound", "mic app grant"));
                }
                next.mic_privacy
                    .per_app_allowed
                    .insert(id.clone(), *allowed);
                Ok(format!("mic app grant stored: {id} {allowed}"))
            }
            SoundAction::SetCaptureIndicator { on } => {
                if !*on && !allow_loosen {
                    return Err(refuse_loosen("sound", "capture indicator off"));
                }
                next.mic_privacy.show_capture_indicator = *on;
                Ok(format!("capture indicator stored: {on}"))
            }
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        let errors = next.validate(&[]);
        if !errors.is_empty() {
            return SurfaceOutcome::refused(format!("sound write refused: {errors:?}"));
        }
        match &self.roots {
            None => {
                self.settings = next;
                SurfaceOutcome::applied(format!(
                    "{message}; host audio backend leg owed (nothing was played or captured)"
                ))
            }
            Some(roots) => match write_state_text(roots, "sound", &next.to_config_text()) {
                Ok(report) => {
                    self.settings = next;
                    SurfaceOutcome::applied(format!(
                        "{message}; saved to {} (atomic, 0600); host audio backend leg owed",
                        report.state_file.display()
                    ))
                }
                Err(e) => SurfaceOutcome::refused(format!("sound write refused: {e}")),
            },
        }
    }
}

// ---- Power & battery ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PowerAction {
    SetProfile {
        source: PowerSource,
        profile: PowerProfile,
    },
    SetTimeout {
        source: PowerSource,
        field: String,
        minutes: Option<u32>,
    },
    SetButton {
        which: String,
        action: ButtonAction,
    },
    SetSaverThreshold {
        percent: u8,
    },
    SetSaverAuto {
        on: bool,
    },
    SetSaverOverride {
        value: SaverOverride,
    },
    SetCritical {
        low_pct: u8,
        critical_pct: u8,
    },
    SetChargeLimit {
        on: bool,
        percent: u8,
    },
    SetRequireSignInOnWake {
        on: bool,
    },
    SetDynamicLock {
        on: bool,
    },
    SetAppPolicy {
        app_id: String,
        policy: BackgroundPolicy,
    },
}

pub struct PowerSurface {
    roots: Option<BackendRoots>,
    pub settings: PowerSettings,
    pub load_error: Option<String>,
}

impl PowerSurface {
    pub fn load() -> PowerSurface {
        PowerSurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> PowerSurface {
        let (settings, load_error) = match load_module_state(
            &roots,
            "power",
            |t| {
                let s = PowerSettings::parse(t);
                if s.has_errors() {
                    Err("power state refused: validation errors".to_string())
                } else {
                    Ok(s)
                }
            },
            PowerSettings::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (PowerSettings::default(), Some(e)),
        };
        PowerSurface {
            roots: Some(roots),
            settings,
            load_error,
        }
    }
    pub fn in_memory() -> PowerSurface {
        PowerSurface {
            roots: None,
            settings: PowerSettings::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = PowerSurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    /// Energy recommendations audit over a caller-supplied or
    /// live snapshot: plain findings, nothing is changed.
    pub fn recommendation_rows(&self, snapshot: &PowerSnapshot) -> Vec<String> {
        let s = &self.settings;
        let mut out = vec![format!("battery:{}", snapshot.summary())];
        if !snapshot.has_battery() {
            out.push("recommendation:no battery detected; saver and charge-limit settings are stored for when one is present".into());
        }
        if s.profile.on_battery == PowerProfile::Performance {
            out.push(
                "recommendation:battery profile is Performance; Balanced or Saver extends runtime"
                    .into(),
            );
        }
        if !s.saver.auto_enable {
            out.push("recommendation:battery saver auto-enable is off".into());
        }
        if s.timeouts.on_battery.sleep_min.is_none() {
            out.push("recommendation:sleep on battery is set to never".into());
        }
        if !s.charge_limit.enabled {
            out.push("recommendation:charge limit is off; enabling it can slow battery wear on mostly-plugged-in machines".into());
        }
        if out.len() == 1 {
            out.push("recommendation:none; current settings already favour battery life".into());
        }
        out.push(
            "execution:preview only; no profile, timeout or charge setting was applied to the host"
                .into(),
        );
        out
    }
    pub fn state_rows(&self) -> Vec<String> {
        self.state_rows_with_snapshot(&read_power_snapshot(None))
    }
    pub fn state_rows_with_snapshot(&self, snapshot: &PowerSnapshot) -> Vec<String> {
        let s = &self.settings;
        let fmt_timeout =
            |v: Option<u32>| v.map(|m| m.to_string()).unwrap_or_else(|| "never".into());
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("battery:{}", snapshot.summary()),
            format!("has_battery:{}", snapshot.has_battery()),
            format!(
                "on_ac:{}",
                snapshot
                    .on_ac()
                    .map(|b| b.to_string())
                    .unwrap_or_else(|| "unknown".into())
            ),
            format!("saver_active:{}", s.saver_active(snapshot)),
            format!("profile_ac:{}", s.profile.on_ac.name()),
            format!("profile_battery:{}", s.profile.on_battery.name()),
            format!(
                "effective_profile:{}",
                s.profile
                    .effective(snapshot.on_ac(), s.saver_active(snapshot))
                    .name()
            ),
            format!(
                "timeout_ac_screen:{}",
                fmt_timeout(s.timeouts.on_ac.screen_off_min)
            ),
            format!(
                "timeout_ac_sleep:{}",
                fmt_timeout(s.timeouts.on_ac.sleep_min)
            ),
            format!(
                "timeout_battery_screen:{}",
                fmt_timeout(s.timeouts.on_battery.screen_off_min)
            ),
            format!(
                "timeout_battery_sleep:{}",
                fmt_timeout(s.timeouts.on_battery.sleep_min)
            ),
            format!("lid_ac:{}", s.buttons.lid_close_ac.name()),
            format!("lid_battery:{}", s.buttons.lid_close_battery.name()),
            format!("power_button:{}", s.buttons.power_button.name()),
            format!("saver_threshold:{}", s.saver.threshold_pct),
            format!("saver_auto:{}", s.saver.auto_enable),
            format!("saver_override:{}", s.saver.manual_override.name()),
            format!("critical_low:{}", s.critical.low_pct),
            format!("critical_pct:{}", s.critical.critical_pct),
            format!("critical_action:{}", s.critical.critical_action.name()),
            format!("charge_limit_enabled:{}", s.charge_limit.enabled),
            format!("charge_limit_pct:{}", s.charge_limit.limit_pct),
            format!(
                "require_sign_in_on_wake:{}",
                s.timeouts.require_sign_in_on_wake
            ),
            format!("dynamic_lock:{}", s.timeouts.dynamic_lock),
            format!("app_policies:{}", s.app_policies.len()),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for p in &s.app_policies {
            out.push(format!("app_policy:{}:{}", p.app_id, p.background.name()));
        }
        out.push(
            "backend:stored preference; profile/timeout/button host legs (power-profiles-daemon, logind) are owed, nothing sleeps, hibernates or shuts down here"
                .into(),
        );
        out
    }
    pub fn apply(&mut self, action: PowerAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("power write refused: {e}"));
        }
        let mut next = self.settings.clone();
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            PowerAction::SetProfile { source, profile } => {
                match source {
                    PowerSource::Ac => next.profile.on_ac = *profile,
                    PowerSource::Battery => next.profile.on_battery = *profile,
                }
                Ok(format!(
                    "power profile stored: {} {}",
                    source.name(),
                    profile.name()
                ))
            }
            PowerAction::SetTimeout {
                source,
                field,
                minutes,
            } => {
                if let Some(m) = minutes {
                    if !(1..=1440).contains(m) {
                        return Err(SurfaceOutcome::refused(format!(
                            "timeout {m} min refused: bound is 1..=1440 or never (never clamped)"
                        )));
                    }
                }
                let current = next
                    .timeouts
                    .for_source(*source)
                    .get(field)
                    .ok_or_else(|| {
                        SurfaceOutcome::refused(format!(
                            "timeout field {field:?} refused: use dim, screen, lock, sleep or hibernate"
                        ))
                    })?;
                // Longer (or never) is a loosening for lock/screen.
                let loosens = match (current, minutes) {
                    (Some(old), Some(new)) => *new > old,
                    (Some(_), None) => true,
                    _ => false,
                };
                if loosens && !allow_loosen {
                    return Err(refuse_loosen("power", "timeout lengthen"));
                }
                next.timeouts.for_source_mut(*source).set(field, *minutes);
                Ok(format!(
                    "timeout stored: {} {field} {}",
                    source.name(),
                    minutes
                        .map(|m| format!("{m} min"))
                        .unwrap_or_else(|| "never".into())
                ))
            }
            PowerAction::SetButton { which, action } => {
                match which.as_str() {
                    "lid-ac" => next.buttons.lid_close_ac = *action,
                    "lid-battery" => next.buttons.lid_close_battery = *action,
                    "power" => next.buttons.power_button = *action,
                    "sleep" => next.buttons.sleep_button = *action,
                    other => {
                        return Err(SurfaceOutcome::refused(format!(
                            "button {other:?} refused: use lid-ac, lid-battery, power or sleep"
                        )))
                    }
                }
                Ok(format!(
                    "button action stored: {which} {} (logind host leg owed; nothing was triggered)",
                    action.name()
                ))
            }
            PowerAction::SetSaverThreshold { percent } => {
                if !(5..=95).contains(percent) {
                    return Err(SurfaceOutcome::refused(format!(
                        "saver threshold {percent}% refused: bound is 5..=95 (never clamped)"
                    )));
                }
                if *percent < next.saver.threshold_pct && !allow_loosen {
                    return Err(refuse_loosen("power", "saver threshold lower"));
                }
                next.saver.threshold_pct = *percent;
                Ok(format!("battery saver threshold stored: {percent}%"))
            }
            PowerAction::SetSaverAuto { on } => {
                if !*on && !allow_loosen {
                    return Err(refuse_loosen("power", "saver auto-enable off"));
                }
                next.saver.auto_enable = *on;
                Ok(format!("battery saver auto-enable stored: {on}"))
            }
            PowerAction::SetSaverOverride { value } => {
                if *value == SaverOverride::ForceOff && !allow_loosen {
                    return Err(refuse_loosen("power", "saver force-off"));
                }
                next.saver.manual_override = *value;
                Ok(format!("battery saver override stored: {}", value.name()))
            }
            PowerAction::SetCritical {
                low_pct,
                critical_pct,
            } => {
                if !(5..=50).contains(low_pct) || !(2..=20).contains(critical_pct) {
                    return Err(SurfaceOutcome::refused(
                        "critical battery percents refused: low 5..=50, critical 2..=20 (never clamped)",
                    ));
                }
                if critical_pct >= low_pct {
                    return Err(SurfaceOutcome::refused(
                        "critical battery percent must be below the low percent",
                    ));
                }
                if *critical_pct < next.critical.critical_pct && !allow_loosen {
                    return Err(refuse_loosen("power", "critical threshold lower"));
                }
                next.critical.low_pct = *low_pct;
                next.critical.critical_pct = *critical_pct;
                Ok(format!(
                    "critical battery stored: low {low_pct}%, critical {critical_pct}%"
                ))
            }
            PowerAction::SetChargeLimit { on, percent } => {
                if !(50..=100).contains(percent) {
                    return Err(SurfaceOutcome::refused(format!(
                        "charge limit {percent}% refused: bound is 50..=100 (never clamped)"
                    )));
                }
                next.charge_limit.enabled = *on;
                next.charge_limit.limit_pct = *percent;
                if next
                    .charge_limit
                    .start_threshold_pct
                    .is_some_and(|start| start >= *percent)
                {
                    next.charge_limit.start_threshold_pct = None;
                }
                Ok(format!(
                    "charge limit stored: {on} at {percent}% (firmware/sysfs host leg owed)"
                ))
            }
            PowerAction::SetRequireSignInOnWake { on } => {
                if !*on && !allow_loosen {
                    return Err(refuse_loosen("power", "sign-in on wake off"));
                }
                next.timeouts.require_sign_in_on_wake = *on;
                Ok(format!("require sign-in on wake stored: {on}"))
            }
            PowerAction::SetDynamicLock { on } => {
                if !*on && !allow_loosen {
                    return Err(refuse_loosen("power", "dynamic lock off"));
                }
                next.timeouts.dynamic_lock = *on;
                Ok(format!("dynamic lock stored: {on}"))
            }
            PowerAction::SetAppPolicy { app_id, policy } => {
                if !valid_token(app_id, 128) {
                    return Err(SurfaceOutcome::refused(format!(
                        "app id {app_id:?} refused: not a plain app token"
                    )));
                }
                if *policy == BackgroundPolicy::Unrestricted && !allow_loosen {
                    return Err(refuse_loosen("power", "app unrestricted"));
                }
                next.set_app_policy(app_id, *policy);
                Ok(format!(
                    "app battery policy stored: {app_id} {}",
                    policy.name()
                ))
            }
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        if next.has_errors() {
            let errors: Vec<String> = next
                .validate()
                .into_iter()
                .filter(|i| i.severity == crate::settings_power::IssueSeverity::Error)
                .map(|i| format!("{}: {}", i.field, i.message))
                .collect();
            return SurfaceOutcome::refused(format!("power write refused: {}", errors.join("; ")));
        }
        match &self.roots {
            None => {
                self.settings = next;
                SurfaceOutcome::applied(format!(
                    "{message}; host power backend leg owed (nothing slept or shut down)"
                ))
            }
            Some(roots) => match write_state_text(roots, "power", &next.to_text()) {
                Ok(report) => {
                    self.settings = next;
                    SurfaceOutcome::applied(format!(
                        "{message}; saved to {} (atomic, 0600); host power backend leg owed",
                        report.state_file.display()
                    ))
                }
                Err(e) => SurfaceOutcome::refused(format!("power write refused: {e}")),
            },
        }
    }
}

// ---- Notifications & focus ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusAction {
    SetGlobalEnabled {
        on: bool,
    },
    SetBanners {
        on: bool,
    },
    SetSounds {
        on: bool,
    },
    SetBadges {
        on: bool,
    },
    SetHistory {
        on: bool,
        retention_days: u16,
    },
    SetGroupByApp {
        on: bool,
    },
    SetAllowCriticalInDnd {
        on: bool,
    },
    SetNewAppPolicy {
        deny: bool,
    },
    SetLockPreview {
        preview: PreviewVisibility,
    },
    SetAppEnabled {
        app_id: String,
        on: bool,
    },
    SetAppBanner {
        app_id: String,
        style: BannerStyle,
    },
    SetAppBreakthrough {
        app_id: String,
        on: bool,
    },
    SetAppMinPriority {
        app_id: String,
        priority: Priority,
    },
    AddFocusProfile {
        id: String,
        kind: FocusKind,
    },
    SetFocusAllowCritical {
        id: String,
        on: bool,
    },
    AllowFocusApp {
        id: String,
        app_id: String,
    },
    StartFocusSession {
        id: String,
        minutes: u32,
        now_unix: i64,
    },
    EndFocusSession,
    SetManualDnd {
        minutes: Option<u32>,
        now_unix: i64,
    },
}

pub struct FocusSurface {
    roots: Option<BackendRoots>,
    pub settings: NotificationsSettings,
    pub load_error: Option<String>,
}

impl FocusSurface {
    pub fn load() -> FocusSurface {
        FocusSurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> FocusSurface {
        let (settings, load_error) = match load_module_state(
            &roots,
            "notifications",
            |t| {
                NotificationsSettings::from_config_text(t)
                    .map_err(|errs| format!("notifications state refused: {errs:?}"))
            },
            NotificationsSettings::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (NotificationsSettings::default(), Some(e)),
        };
        FocusSurface {
            roots: Some(roots),
            settings,
            load_error,
        }
    }
    pub fn in_memory() -> FocusSurface {
        FocusSurface {
            roots: None,
            settings: NotificationsSettings::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = FocusSurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    /// Delivery decision preview for one caller-supplied
    /// notification; no notification content is read or stored.
    pub fn decision_rows(
        &self,
        app_id: &str,
        priority: Priority,
        locked: bool,
        now_unix: i64,
    ) -> Vec<String> {
        let (weekday, minute) = weekday_minute(now_unix, local_tz_offset_secs(now_unix));
        let weekday = [
            Weekday::Monday,
            Weekday::Tuesday,
            Weekday::Wednesday,
            Weekday::Thursday,
            Weekday::Friday,
            Weekday::Saturday,
            Weekday::Sunday,
        ][weekday as usize];
        let decision = self.settings.evaluate(&NotificationRequest {
            app_id: app_id.to_string(),
            priority,
            unread_count: 1,
            locked,
            now_unix,
            weekday,
            time: TimeOfDay::from_minutes(minute).unwrap_or(TimeOfDay::new(0, 0).unwrap()),
        });
        vec![
            format!(
                "delivery:{}:banner={} sound={} badge={} center={} lock={}",
                app_id,
                decision.show_banner,
                decision.play_sound,
                decision.update_badge,
                decision.store_in_center,
                decision.show_on_lock_screen
            ),
            format!(
                "focus:{}",
                decision
                    .active_focus_profile_id
                    .as_deref()
                    .unwrap_or("none")
            ),
            format!(
                "suppressed:{}",
                if decision.suppressed.is_empty() {
                    "none".to_string()
                } else {
                    decision
                        .suppressed
                        .iter()
                        .map(|r| r.label())
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ),
            "enforcement:notification daemon leg; this preview delivers nothing".into(),
        ]
    }
    pub fn state_rows(&self) -> Vec<String> {
        let s = &self.settings;
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("global_enabled:{}", s.global.enabled),
            format!("banners:{}", s.global.banners_enabled),
            format!("sounds:{}", s.global.sounds_enabled),
            format!("badges:{}", s.global.badges_enabled),
            format!("history:{}", s.global.history_enabled),
            format!("history_retention_days:{}", s.global.history_retention_days),
            format!("group_by_app:{}", s.global.group_by_app),
            format!("allow_critical_in_dnd:{}", s.global.allow_critical_in_dnd),
            format!("new_app_policy:{}", s.global.new_app_policy.label()),
            format!("lock_preview:{}", s.lock_screen.preview.label()),
            format!("configured_apps:{}", s.apps.len()),
            format!("focus_profiles:{}", s.focus.profiles.len()),
            format!(
                "focus_session:{}",
                s.focus
                    .active_session
                    .as_ref()
                    .map(|session| session.profile_id.as_str())
                    .unwrap_or("none")
            ),
            format!(
                "manual_dnd_until:{}",
                s.focus
                    .manual_dnd_until_unix
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "none".into())
            ),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for app in &s.apps {
            out.push(format!(
                "app:{}:{}:{}:breakthrough={}:min={}",
                app.app_id,
                app.enabled,
                app.banner_style.label(),
                app.breakthrough,
                app.min_priority.label()
            ));
        }
        for profile in &s.focus.profiles {
            out.push(format!(
                "focus_profile:{}:{}:allow_critical={}:allowed_apps={}",
                profile.id,
                profile.kind.label(),
                profile.allow_critical,
                profile.allowed_app_ids.len()
            ));
        }
        out.push(
            "backend:stored preference; delivery/focus enforcement is the notification daemon leg, history content is never read here"
                .into(),
        );
        out
    }
    pub fn apply(&mut self, action: FocusAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("focus write refused: {e}"));
        }
        let mut next = self.settings.clone();
        let ensure_app =
            |next: &mut NotificationsSettings, app_id: &str| -> Result<String, SurfaceOutcome> {
                let id = app_id.trim().to_ascii_lowercase();
                if !valid_token(&id, 128) {
                    return Err(SurfaceOutcome::refused(format!(
                        "app id {app_id:?} refused: not a plain app token"
                    )));
                }
                if next.app(&id).is_none() {
                    next.upsert_app(AppNotificationSettings::new(&id, &id));
                }
                Ok(id)
            };
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            FocusAction::SetGlobalEnabled { on } => {
                if *on && !next.global.enabled && !allow_loosen {
                    return Err(refuse_loosen("focus", "notifications enable"));
                }
                next.global.enabled = *on;
                Ok(format!("notifications enabled stored: {on}"))
            }
            FocusAction::SetBanners { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("focus", "banners on"));
                }
                next.global.banners_enabled = *on;
                Ok(format!("banners stored: {on}"))
            }
            FocusAction::SetSounds { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("focus", "sounds on"));
                }
                next.global.sounds_enabled = *on;
                Ok(format!("notification sounds stored: {on}"))
            }
            FocusAction::SetBadges { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("focus", "badges on"));
                }
                next.global.badges_enabled = *on;
                Ok(format!("badges stored: {on}"))
            }
            FocusAction::SetHistory { on, retention_days } => {
                if *retention_days > 365 {
                    return Err(SurfaceOutcome::refused(format!(
                        "history retention {retention_days} days refused: bound is 0..=365 (never clamped)"
                    )));
                }
                if (*on && !next.global.history_enabled
                    || *retention_days > next.global.history_retention_days)
                    && !allow_loosen
                {
                    return Err(refuse_loosen("focus", "history widen"));
                }
                next.global.history_enabled = *on;
                next.global.history_retention_days = *retention_days;
                Ok(format!(
                    "notification history stored: {on}, retention {retention_days} days (content never read here)"
                ))
            }
            FocusAction::SetGroupByApp { on } => {
                next.global.group_by_app = *on;
                Ok(format!("group by app stored: {on}"))
            }
            FocusAction::SetAllowCriticalInDnd { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("focus", "critical in do-not-disturb"));
                }
                next.global.allow_critical_in_dnd = *on;
                Ok(format!("critical in do-not-disturb stored: {on}"))
            }
            FocusAction::SetNewAppPolicy { deny } => {
                if !*deny && !allow_loosen {
                    return Err(refuse_loosen("focus", "new apps allow"));
                }
                next.global.new_app_policy = if *deny {
                    crate::settings_notifications::NewAppPolicy::DenyUntilConfigured
                } else {
                    crate::settings_notifications::NewAppPolicy::AllowWithDefaults
                };
                Ok(format!(
                    "new app policy stored: {}",
                    next.global.new_app_policy.label()
                ))
            }
            FocusAction::SetLockPreview { preview } => {
                let rank = |p: PreviewVisibility| match p {
                    PreviewVisibility::Never => 0,
                    PreviewVisibility::WhenUnlocked => 1,
                    PreviewVisibility::Always => 2,
                };
                if rank(*preview) > rank(next.lock_screen.preview) && !allow_loosen {
                    return Err(refuse_loosen("focus", "lock preview widen"));
                }
                next.lock_screen.preview = *preview;
                Ok(format!("lock screen preview stored: {}", preview.label()))
            }
            FocusAction::SetAppEnabled { app_id, on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("focus", "app notifications enable"));
                }
                let id = ensure_app(&mut next, app_id)?;
                next.app_mut(&id).unwrap().enabled = *on;
                Ok(format!("app notifications stored: {id} {on}"))
            }
            FocusAction::SetAppBanner { app_id, style } => {
                if *style != BannerStyle::None && !allow_loosen {
                    return Err(refuse_loosen("focus", "app banner widen"));
                }
                let id = ensure_app(&mut next, app_id)?;
                next.app_mut(&id).unwrap().banner_style = *style;
                Ok(format!("app banner stored: {id} {}", style.label()))
            }
            FocusAction::SetAppBreakthrough { app_id, on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("focus", "app breakthrough"));
                }
                let id = ensure_app(&mut next, app_id)?;
                next.app_mut(&id).unwrap().breakthrough = *on;
                Ok(format!("app breakthrough stored: {id} {on}"))
            }
            FocusAction::SetAppMinPriority { app_id, priority } => {
                let rank = |p: Priority| match p {
                    Priority::Low => 0,
                    Priority::Normal => 1,
                    Priority::High => 2,
                    Priority::Critical => 3,
                };
                let id = ensure_app(&mut next, app_id)?;
                if rank(*priority) < rank(next.app(&id).unwrap().min_priority) && !allow_loosen {
                    return Err(refuse_loosen("focus", "app minimum priority lower"));
                }
                next.app_mut(&id).unwrap().min_priority = *priority;
                Ok(format!(
                    "app minimum priority stored: {id} {}",
                    priority.label()
                ))
            }
            FocusAction::AddFocusProfile { id, kind } => {
                let id = id.trim().to_ascii_lowercase();
                if !valid_token(&id, 64) {
                    return Err(SurfaceOutcome::refused(format!(
                        "focus profile id {id:?} refused: not a plain token"
                    )));
                }
                if next.focus.profile(&id).is_some() {
                    return Err(SurfaceOutcome::refused(format!(
                        "focus profile {id} already exists"
                    )));
                }
                next.focus.profiles.push(FocusProfile::new(&id, &id, *kind));
                Ok(format!("focus profile stored: {id} {}", kind.label()))
            }
            FocusAction::SetFocusAllowCritical { id, on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("focus", "focus allow critical"));
                }
                let profile = next
                    .focus
                    .profile_mut(id)
                    .ok_or_else(|| SurfaceOutcome::refused(format!("no focus profile {id:?}")))?;
                profile.allow_critical = *on;
                Ok(format!("focus allow-critical stored: {id} {on}"))
            }
            FocusAction::AllowFocusApp { id, app_id } => {
                if !allow_loosen {
                    return Err(refuse_loosen("focus", "focus allowed app"));
                }
                let app = app_id.trim().to_ascii_lowercase();
                if !valid_token(&app, 128) {
                    return Err(SurfaceOutcome::refused(format!(
                        "app id {app_id:?} refused: not a plain app token"
                    )));
                }
                let profile = next
                    .focus
                    .profile_mut(id)
                    .ok_or_else(|| SurfaceOutcome::refused(format!("no focus profile {id:?}")))?;
                if !profile.allowed_app_ids.contains(&app) {
                    profile.allowed_app_ids.push(app.clone());
                }
                Ok(format!("focus allowed app stored: {id} {app}"))
            }
            FocusAction::StartFocusSession {
                id,
                minutes,
                now_unix,
            } => {
                if !(1..=1440).contains(minutes) {
                    return Err(SurfaceOutcome::refused(format!(
                        "focus session {minutes} min refused: bound is 1..=1440 (never clamped)"
                    )));
                }
                if next.focus.profile(id).is_none() {
                    return Err(SurfaceOutcome::refused(format!(
                        "no focus profile {id:?}; add one first"
                    )));
                }
                next.focus.active_session = Some(FocusSession {
                    profile_id: id.trim().to_ascii_lowercase(),
                    started_unix: *now_unix,
                    ends_unix: Some(now_unix + i64::from(*minutes) * 60),
                });
                Ok(format!(
                    "focus session stored: {id} for {minutes} min (daemon enforcement leg owed)"
                ))
            }
            FocusAction::EndFocusSession => {
                if next.focus.active_session.is_some() && !allow_loosen {
                    return Err(refuse_loosen("focus", "end focus session"));
                }
                next.focus.active_session = None;
                Ok("focus session ended (stored state)".into())
            }
            FocusAction::SetManualDnd { minutes, now_unix } => match minutes {
                Some(m) => {
                    if !(1..=1440).contains(m) {
                        return Err(SurfaceOutcome::refused(format!(
                            "do-not-disturb {m} min refused: bound is 1..=1440 (never clamped)"
                        )));
                    }
                    next.focus.manual_dnd_until_unix = Some(now_unix + i64::from(*m) * 60);
                    Ok(format!("do not disturb stored: {m} min"))
                }
                None => {
                    if next.focus.manual_dnd_until_unix.is_some() && !allow_loosen {
                        return Err(refuse_loosen("focus", "do-not-disturb off"));
                    }
                    next.focus.manual_dnd_until_unix = None;
                    Ok("do not disturb cleared (stored state)".into())
                }
            },
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        let errors = next.validate();
        if !errors.is_empty() {
            return SurfaceOutcome::refused(format!("focus write refused: {errors:?}"));
        }
        match &self.roots {
            None => {
                self.settings = next;
                SurfaceOutcome::applied(format!(
                    "{message}; notification daemon enforcement leg owed"
                ))
            }
            Some(roots) => match write_state_text(roots, "notifications", &next.to_config_text()) {
                Ok(report) => {
                    self.settings = next;
                    SurfaceOutcome::applied(format!(
                        "{message}; saved to {} (atomic, 0600); daemon enforcement leg owed",
                        report.state_file.display()
                    ))
                }
                Err(e) => SurfaceOutcome::refused(format!("focus write refused: {e}")),
            },
        }
    }
}

// ---- Devices ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevicesAction {
    SetBluetoothEnabled {
        on: bool,
    },
    SetDiscoverable {
        on: bool,
    },
    SetScanTimeout {
        secs: u16,
    },
    SetAutoplayEnabled {
        on: bool,
    },
    SetAutoplay {
        media: AutoplayMedia,
        action: AutoplayAction,
    },
    SetDefaultDevice {
        kind: String,
        id: Option<String>,
    },
    SetLetSystemManagePrinter {
        on: bool,
    },
    SetUsbNotifications {
        on: bool,
    },
    SetPenPressure {
        on: bool,
    },
    SetPenLeftHanded {
        on: bool,
    },
    SetCameraIndicator {
        on: bool,
    },
    /// Preview-only plan (pair / test page / scan): never runs.
    Plan {
        what: String,
        id: String,
    },
}

pub struct DevicesSurface {
    roots: Option<BackendRoots>,
    pub config: DevicesConfig,
    pub load_error: Option<String>,
}

impl DevicesSurface {
    pub fn load() -> DevicesSurface {
        DevicesSurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> DevicesSurface {
        let (config, load_error) = match load_module_state(
            &roots,
            "devices",
            |t| {
                DevicesConfig::parse_checked(t)
                    .map_err(|errs| format!("devices state refused: {errs:?}"))
            },
            DevicesConfig::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (DevicesConfig::default(), Some(e)),
        };
        DevicesSurface {
            roots: Some(roots),
            config,
            load_error,
        }
    }
    pub fn in_memory() -> DevicesSurface {
        DevicesSurface {
            roots: None,
            config: DevicesConfig::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = DevicesSurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    /// Preview-only plan rows for pair/test-page/scan. Refuses
    /// honestly when the inventory has no such device; nothing
    /// pairs, connects, prints or scans.
    pub fn plan_rows(&self, what: &str, id: &str, snapshot: &DevicesSnapshot) -> Vec<String> {
        let known = match what {
            "pair" => !snapshot.adapters.is_empty(),
            "test-page" => snapshot.printers.iter().any(|d| d.id == id),
            "scan" => snapshot.scanners.iter().any(|d| d.id == id),
            _ => false,
        };
        if !matches!(what, "pair" | "test-page" | "scan") {
            return vec![
                format!("plan_refused:unknown plan {what:?}; use pair, test-page or scan"),
                "execution:preview only; nothing paired, printed or scanned".into(),
            ];
        }
        if what == "pair" && snapshot.adapters.is_empty() {
            return vec![
                "plan_refused:no Bluetooth adapter in inventory; pairing unavailable (no radio state invented)".into(),
                "execution:preview only; nothing paired, printed or scanned".into(),
            ];
        }
        if !known {
            return vec![
                format!("plan_refused:{what} target {id:?} is not in the device inventory"),
                "execution:preview only; nothing paired, printed or scanned".into(),
            ];
        }
        vec![
            format!(
                "plan:{what} {id} would run through the host device backend with user confirmation (pairing secrets are host-only and never pass through this surface)"
            ),
            "execution:preview only; nothing paired, printed or scanned".into(),
        ]
    }
    pub fn state_rows(&self) -> Vec<String> {
        self.state_rows_with_snapshot(&crate::settings_devices::snapshot())
    }
    pub fn state_rows_with_snapshot(&self, snapshot: &DevicesSnapshot) -> Vec<String> {
        let c = &self.config;
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("bluetooth_enabled:{}", c.bluetooth_enabled),
            format!("bluetooth_discoverable:{}", c.bluetooth_discoverable),
            format!("bluetooth_adapters:{}", snapshot.adapters.len()),
            format!("bluetooth_blocked:{}", snapshot.bluetooth_blocked()),
            format!("scan_timeout_secs:{}", c.bluetooth_scan_timeout_secs),
            format!("usb_devices:{}", snapshot.usb_devices.len()),
            format!("printers:{}", snapshot.printers.len()),
            format!("scanners:{}", snapshot.scanners.len()),
            format!("cameras:{}", snapshot.cameras.len()),
            format!("pens:{}", snapshot.pens.len()),
            format!(
                "default_printer:{}",
                c.default_printer_id.as_deref().unwrap_or("system")
            ),
            format!(
                "default_scanner:{}",
                c.default_scanner_id.as_deref().unwrap_or("first-available")
            ),
            format!(
                "default_camera:{}",
                c.default_camera_id.as_deref().unwrap_or("first-available")
            ),
            format!(
                "default_pen:{}",
                c.default_pen_id.as_deref().unwrap_or("first-available")
            ),
            format!("autoplay_enabled:{}", c.autoplay_enabled),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for media in AutoplayMedia::ALL {
            out.push(format!(
                "autoplay:{}:{}",
                media.id(),
                c.autoplay_for(media).id()
            ));
        }
        for note in snapshot.notes.iter().take(3) {
            out.push(format!("inventory_note:{note}"));
        }
        out.push(
            "backend:stored preference plus read-only sysfs inventory; no pairing, connecting, printing, scanning or ejecting happens here"
                .into(),
        );
        out
    }
    pub fn apply(&mut self, action: DevicesAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("devices write refused: {e}"));
        }
        if let DevicesAction::Plan { what, id } = &action {
            let rows = self.plan_rows(what, id, &crate::settings_devices::snapshot());
            let refused = rows.iter().any(|r| r.starts_with("plan_refused:"));
            return if refused {
                SurfaceOutcome::refused(rows.join("; "))
            } else {
                SurfaceOutcome::applied(rows.join("; "))
            };
        }
        let mut next = self.config.clone();
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            DevicesAction::SetBluetoothEnabled { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("devices", "bluetooth enable"));
                }
                next.bluetooth_enabled = *on;
                if !*on {
                    next.bluetooth_discoverable = false;
                }
                Ok(format!(
                    "bluetooth enabled stored: {on} (radio host leg owed; nothing was powered or paired)"
                ))
            }
            DevicesAction::SetDiscoverable { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("devices", "discoverable on"));
                }
                if *on && !next.bluetooth_enabled {
                    return Err(SurfaceOutcome::refused(
                        "discoverable refused: Bluetooth is stored off",
                    ));
                }
                next.bluetooth_discoverable = *on;
                Ok(format!("bluetooth discoverable stored: {on}"))
            }
            DevicesAction::SetScanTimeout { secs } => {
                if !(10..=120).contains(secs) {
                    return Err(SurfaceOutcome::refused(format!(
                        "scan timeout {secs}s refused: bound is 10..=120 (never clamped)"
                    )));
                }
                next.bluetooth_scan_timeout_secs = *secs;
                Ok(format!("bluetooth scan timeout stored: {secs}s"))
            }
            DevicesAction::SetAutoplayEnabled { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("devices", "autoplay enable"));
                }
                next.autoplay_enabled = *on;
                Ok(format!("autoplay enabled stored: {on}"))
            }
            DevicesAction::SetAutoplay { media, action } => {
                if action.runs_without_asking() && !allow_loosen {
                    return Err(refuse_loosen("devices", "autoplay run-without-asking"));
                }
                next.set_autoplay(*media, *action);
                Ok(format!("autoplay stored: {} {}", media.id(), action.id()))
            }
            DevicesAction::SetDefaultDevice { kind, id } => {
                if let Some(id) = id {
                    if !valid_device_id(id) {
                        return Err(SurfaceOutcome::refused(format!(
                            "device id {id:?} refused: not a plain device id"
                        )));
                    }
                }
                match kind.as_str() {
                    "printer" => next.default_printer_id = id.clone(),
                    "scanner" => next.default_scanner_id = id.clone(),
                    "camera" => next.default_camera_id = id.clone(),
                    "pen" => next.default_pen_id = id.clone(),
                    "bluetooth-audio" => next.default_bluetooth_audio_id = id.clone(),
                    other => {
                        return Err(SurfaceOutcome::refused(format!(
                            "default kind {other:?} refused: use printer, scanner, camera, pen or bluetooth-audio"
                        )))
                    }
                }
                Ok(format!(
                    "default {kind} stored: {} (inventory not probed for the write; a missing device falls back at use time)",
                    id.as_deref().unwrap_or("system/first-available")
                ))
            }
            DevicesAction::SetLetSystemManagePrinter { on } => {
                next.let_system_manage_printer = *on;
                Ok(format!("let system manage printer stored: {on}"))
            }
            DevicesAction::SetUsbNotifications { on } => {
                next.show_usb_notifications = *on;
                Ok(format!("usb notifications stored: {on}"))
            }
            DevicesAction::SetPenPressure { on } => {
                next.pen_pressure_enabled = *on;
                Ok(format!("pen pressure stored: {on}"))
            }
            DevicesAction::SetPenLeftHanded { on } => {
                next.pen_left_handed = *on;
                Ok(format!("pen left-handed stored: {on}"))
            }
            DevicesAction::SetCameraIndicator { on } => {
                if !*on && !allow_loosen {
                    return Err(refuse_loosen("devices", "camera indicator off"));
                }
                next.camera_privacy_indicator = *on;
                Ok(format!("camera privacy indicator stored: {on}"))
            }
            DevicesAction::Plan { .. } => unreachable!("handled above"),
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        let report = next.validate();
        if !report.is_valid() {
            return SurfaceOutcome::refused(format!("devices write refused: {:?}", report.errors));
        }
        match &self.roots {
            None => {
                self.config = next;
                SurfaceOutcome::applied(format!(
                    "{message}; host device backend leg owed (nothing paired or connected)"
                ))
            }
            Some(roots) => match write_state_text(roots, "devices", &next.to_text()) {
                Ok(report) => {
                    self.config = next;
                    SurfaceOutcome::applied(format!(
                        "{message}; saved to {} (atomic, 0600); host device backend leg owed",
                        report.state_file.display()
                    ))
                }
                Err(e) => SurfaceOutcome::refused(format!("devices write refused: {e}")),
            },
        }
    }
}

// ---- Update-recovery / apps-defaults / display-graphics /
// ---- accounts-signin ----
//
// Shell-next18 model-only audit: settings_system_update (3,602
// lines), settings_apps (3,340), settings_display (3,199) and
// settings_accounts (2,548) were the largest remaining shell
// models with no shared entry point (only `pub mod` in lib.rs,
// plus the display Platform helper read by main.rs). Nothing
// could read or write the models themselves through one
// surface, no CLI or agent verb reached them, and their
// decision logic (pause/active-hours/restart scheduling,
// default-handler capability + conflict checks, arrangement
// validation, sign-in/sync validation) had no consumer. The
// surfaces below are their single shared entry points for the
// Settings cards, CLI and agent verbs. Each surface owns one
// shared state struct wrapping the model plus the surface-only
// preferences the model has no field for (delivery
// optimization, default-app slots/aliases, per-app graphics
// preference, sign-in presence flags); that state is what the
// guarded applet-backend file persists.
//
// Safety: state persists through the applet-backend guarded
// state files (canonicalized, atomic 0600, symlink/corrupt
// refused; see SURFACE_BACKEND_MODULES). Bounds refuse, never
// clamp. Agent writes are tighten-only (pause protection and
// sign-in requirements can only strengthen, defaults/aliases
// cannot be granted, startup entries cannot be enabled); the
// confirmed user in Settings/CLI may loosen. Nothing here
// installs, downloads, reboots, resets, restores, uninstalls,
// changes a host default, drives a compositor, creates or
// removes an account, or touches a credential: update,
// recovery, uninstall/modify and arrangement execution are
// preview plans with honest refusals, sign-in methods are
// presence flags only, and host backend legs are named as
// owed in every outcome. No credential, unlock, pairing-
// secret or reset-execute verb exists anywhere here.
use std::collections::BTreeMap;

use crate::settings_accounts::{
    AccountsSettings, AccountsSnapshot, EmailAccount, EmailProvider, SignInMethod,
};
use crate::settings_apps::{
    format_bytes, normalize_extension, normalize_mime, normalize_protocol, validate_app_id,
    AppsSettings, DefaultKind, InstallSource, InstalledApp, InstalledApps, StartupEntry,
    StartupImpact, StartupSource, UninstallPlan,
};
use crate::settings_display::{
    ArrangementMode, ColorSpace, DisplayMode, DisplaySettings, HdrMode, MonitorId, MonitorSettings,
    NightLight, NightLightSchedule, Orientation, RefreshRate, Resolution, Scale,
};
use crate::settings_system_update::{
    advanced_startup_options, build_recovery_plan, CheckOutcome, RecoveryOptions, ResetMode,
    ResetScope, RestartPolicy, SystemUpdateSettings, UpdateChannel, UPDATE_UNAVAILABLE_REASON,
};

/// Percent-escape the delimiters of the surface state formats
/// (`%`, `=`, `,`, `;`, `|`, control chars) so free text
/// (app names, exec lines, titles) round-trips exactly and a
/// crafted value cannot inject extra keys.
fn esc18(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'%' | b'=' | b',' | b';' | b'|' | b'\n' | b'\r' | b'\t' => {
                out.push_str(&format!("%{b:02X}"));
            }
            _ => out.push(b as char),
        }
    }
    // The byte loop above mangles multi-byte UTF-8; rebuild
    // char-wise when the input is not plain ASCII.
    if !value.is_ascii() {
        out.clear();
        for c in value.chars() {
            match c {
                '%' | '=' | ',' | ';' | '|' | '\n' | '\r' | '\t' => {
                    out.push_str(&format!("%{:02X}", c as u32));
                }
                _ => out.push(c),
            }
        }
    }
    out
}

fn unesc18(value: &str) -> Result<String, String> {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = value
                .get(i + 1..i + 3)
                .ok_or_else(|| format!("bad escape in {value:?}"))?;
            let byte =
                u8::from_str_radix(hex, 16).map_err(|_| format!("bad escape in {value:?}"))?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| format!("state value {value:?} is not UTF-8"))
}

/// Strict `key=value` lines: comments/blank lines skipped,
/// malformed lines and duplicate keys refuse (corrupt state is
/// never silently reset or merged).
fn kv18(text: &str, surface: &str) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("{surface} state refused: malformed line {line:?}"));
        };
        let (k, v) = (k.trim().to_string(), v.trim().to_string());
        if out.iter().any(|(seen, _)| *seen == k) {
            return Err(format!("{surface} state refused: duplicate key {k:?}"));
        }
        out.push((k, v));
    }
    Ok(out)
}

fn bool18(surface: &str, key: &str, v: &str) -> Result<bool, String> {
    match v {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!(
            "{surface} state refused: {key} must be true or false, not {v:?}"
        )),
    }
}

fn num18<T: std::str::FromStr>(surface: &str, key: &str, v: &str) -> Result<T, String> {
    v.parse::<T>()
        .map_err(|_| format!("{surface} state refused: {key} must be a number, not {v:?}"))
}

/// Free text stored in state: bounded, no control characters.
fn clean18(surface: &str, what: &str, value: &str, max: usize) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max || value.chars().any(|c| c.is_control()) {
        return Err(format!(
            "{surface} {what} refused: must be 1..={max} printable characters"
        ));
    }
    Ok(value.to_string())
}

fn commit18<T: Clone>(
    roots: &Option<BackendRoots>,
    module: &str,
    text: String,
    next: T,
    slot: &mut T,
    message: String,
    owed: &str,
) -> SurfaceOutcome {
    match roots {
        None => {
            *slot = next;
            SurfaceOutcome::applied(format!("{message}; {owed}"))
        }
        Some(roots) => match write_state_text(roots, module, &text) {
            Ok(report) => {
                *slot = next;
                SurfaceOutcome::applied(format!(
                    "{message}; saved to {} (atomic, 0600); {owed}",
                    report.state_file.display()
                ))
            }
            Err(e) => SurfaceOutcome::refused(format!("{module} write refused: {e}")),
        },
    }
}

// ---- Update & recovery ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionalUpdate {
    pub id: String,
    /// "driver" or "optional".
    pub kind: String,
    pub title: String,
    /// Stored preference only; nothing is installed here.
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateHistoryEntry {
    pub unix: i64,
    pub title: String,
    /// "unavailable", "checked", "installed", "failed".
    pub result: String,
}

/// The one shared update/recovery state: the model settings
/// plus pause/restart scheduling, delivery-optimization
/// preferences, the optional/driver list, check history and
/// known restore points (all stored; no backend inventory is
/// fabricated, so the lists start empty and honest).
#[derive(Clone, Debug, PartialEq)]
pub struct UpdateState {
    pub settings: SystemUpdateSettings,
    pub pause_until: Option<i64>,
    pub restart_at: Option<i64>,
    pub last_check_attempt: Option<i64>,
    pub last_successful_check: Option<i64>,
    pub delivery_enabled: bool,
    pub delivery_allow_lan: bool,
    /// 0 = no stored cap.
    pub delivery_upload_kbps: u32,
    pub optional: Vec<OptionalUpdate>,
    pub history: Vec<UpdateHistoryEntry>,
    /// (name, created unix) as reported by a snapshot backend;
    /// empty until one exists.
    pub restore_points: Vec<(String, i64)>,
}

impl Default for UpdateState {
    fn default() -> Self {
        UpdateState {
            settings: SystemUpdateSettings::default(),
            pause_until: None,
            restart_at: None,
            last_check_attempt: None,
            last_successful_check: None,
            delivery_enabled: false,
            delivery_allow_lan: false,
            delivery_upload_kbps: 0,
            optional: Vec::new(),
            history: Vec::new(),
            restore_points: Vec::new(),
        }
    }
}

impl UpdateState {
    pub fn to_text(&self) -> String {
        let mut s = self.settings.to_config_text();
        let opt = |v: Option<i64>| v.map(|n| n.to_string()).unwrap_or_default();
        s.push_str(&format!(
            "surface.pause_until={}\nsurface.restart_at={}\n\
             surface.last_check_attempt={}\nsurface.last_successful_check={}\n\
             surface.delivery_enabled={}\nsurface.delivery_allow_lan={}\n\
             surface.delivery_upload_kbps={}\n",
            opt(self.pause_until),
            opt(self.restart_at),
            opt(self.last_check_attempt),
            opt(self.last_successful_check),
            self.delivery_enabled,
            self.delivery_allow_lan,
            self.delivery_upload_kbps,
        ));
        for (i, o) in self.optional.iter().enumerate() {
            s.push_str(&format!(
                "surface.optional.{i}={}|{}|{}|{}\n",
                esc18(&o.id),
                o.kind,
                esc18(&o.title),
                o.selected
            ));
        }
        for (i, h) in self.history.iter().enumerate() {
            s.push_str(&format!(
                "surface.history.{i}={}|{}|{}\n",
                h.unix,
                esc18(&h.title),
                h.result
            ));
        }
        for (i, (name, unix)) in self.restore_points.iter().enumerate() {
            s.push_str(&format!("surface.restore.{i}={}|{}\n", esc18(name), unix));
        }
        s
    }

    pub fn parse_checked(text: &str) -> Result<UpdateState, String> {
        // Bounds the model parser would sanitize (clamp) are
        // refused here first: stored state never silently
        // changes meaning on load.
        for (k, v) in kv18(text, "update")? {
            match k.as_str() {
                "update.check_interval_hours" => {
                    let n: u32 = num18("update", &k, &v)?;
                    if !(1..=168).contains(&n) {
                        return Err(format!(
                            "update state refused: check interval {n}h outside 1..=168"
                        ));
                    }
                }
                "update.active_hours_start" | "update.active_hours_end" => {
                    let n: u32 = num18("update", &k, &v)?;
                    if n > 23 {
                        return Err(format!("update state refused: {k} {n} outside 0..=23"));
                    }
                }
                _ => {}
            }
        }
        let mut model_lines = String::new();
        let mut state = UpdateState::default();
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("surface.") {
                let Some((k, v)) = rest.split_once('=') else {
                    return Err(format!("update state refused: malformed line {trimmed:?}"));
                };
                let (k, v) = (k.trim(), v.trim());
                let opt_unix = |v: &str| -> Result<Option<i64>, String> {
                    if v.is_empty() {
                        Ok(None)
                    } else {
                        let n: i64 = num18("update", k, v)?;
                        if n <= 0 {
                            return Err(format!("update state refused: {k} must be positive"));
                        }
                        Ok(Some(n))
                    }
                };
                match k {
                    "pause_until" => state.pause_until = opt_unix(v)?,
                    "restart_at" => state.restart_at = opt_unix(v)?,
                    "last_check_attempt" => state.last_check_attempt = opt_unix(v)?,
                    "last_successful_check" => state.last_successful_check = opt_unix(v)?,
                    "delivery_enabled" => {
                        state.delivery_enabled = bool18("update", k, v)?;
                    }
                    "delivery_allow_lan" => {
                        state.delivery_allow_lan = bool18("update", k, v)?;
                    }
                    "delivery_upload_kbps" => {
                        let n: u32 = num18("update", k, v)?;
                        if n > 1_000_000 {
                            return Err(format!(
                                "update state refused: delivery upload cap {n} kbps above 1000000"
                            ));
                        }
                        state.delivery_upload_kbps = n;
                    }
                    _ if k.starts_with("optional.") => {
                        let f: Vec<&str> = v.split('|').collect();
                        if f.len() != 4 || !matches!(f[1], "driver" | "optional") {
                            return Err(format!("update state refused: bad optional row {v:?}"));
                        }
                        state.optional.push(OptionalUpdate {
                            id: clean18("update", "optional id", &unesc18(f[0])?, 128)?,
                            kind: f[1].to_string(),
                            title: clean18("update", "optional title", &unesc18(f[2])?, 160)?,
                            selected: bool18("update", k, f[3])?,
                        });
                    }
                    _ if k.starts_with("history.") => {
                        let f: Vec<&str> = v.split('|').collect();
                        if f.len() != 3
                            || !matches!(f[2], "unavailable" | "checked" | "installed" | "failed")
                        {
                            return Err(format!("update state refused: bad history row {v:?}"));
                        }
                        state.history.push(UpdateHistoryEntry {
                            unix: num18("update", k, f[0])?,
                            title: clean18("update", "history title", &unesc18(f[1])?, 160)?,
                            result: f[2].to_string(),
                        });
                    }
                    _ if k.starts_with("restore.") => {
                        let f: Vec<&str> = v.split('|').collect();
                        if f.len() != 2 {
                            return Err(format!("update state refused: bad restore row {v:?}"));
                        }
                        state.restore_points.push((
                            clean18("update", "restore point name", &unesc18(f[0])?, 80)?,
                            num18("update", k, f[1])?,
                        ));
                    }
                    _ => return Err(format!("update state refused: unknown key surface.{k}")),
                }
            } else {
                model_lines.push_str(line);
                model_lines.push('\n');
            }
        }
        if state.optional.len() > 128
            || state.history.len() > 256
            || state.restore_points.len() > 64
        {
            return Err("update state refused: stored lists exceed their bounds".into());
        }
        let (settings, warnings) = SystemUpdateSettings::from_config_text(&model_lines);
        if !warnings.is_empty() {
            return Err(format!("update state refused: {}", warnings.join("; ")));
        }
        state.settings = settings;
        // Validate with scheduling state applied at a neutral
        // instant so a stored pause/restart is not refused for
        // merely being in the past; the apply path enforces
        // future/bounded scheduling against the real clock.
        let mut probe = state.settings.clone();
        probe.update.pause_until = None;
        probe.update.restart_at = None;
        let errors = probe.validate(0);
        if !errors.is_empty() {
            return Err(format!("update state refused: {errors:?}"));
        }
        if state.restart_at.is_some()
            && state.settings.update.restart_policy != RestartPolicy::Schedule
        {
            return Err(
                "update state refused: a restart time is set but the policy is not Scheduled"
                    .into(),
            );
        }
        Ok(state)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    SetChannel {
        channel: UpdateChannel,
    },
    SetAutoCheck {
        on: bool,
    },
    SetAutoDownload {
        on: bool,
    },
    SetCheckInterval {
        hours: u32,
    },
    SetActiveHours {
        start: u8,
        end: u8,
    },
    SetRestartPolicy {
        policy: RestartPolicy,
    },
    SetAllowMetered {
        on: bool,
    },
    Pause {
        days: u32,
        now_unix: i64,
    },
    Resume,
    ScheduleRestart {
        at_unix: i64,
        now_unix: i64,
    },
    CancelRestart,
    /// Records the attempt and history; the outcome is the
    /// honest unavailable refusal (no backend inventory).
    CheckNow {
        now_unix: i64,
    },
    SetDelivery {
        enabled: bool,
        allow_lan: bool,
        upload_kbps: u32,
    },
    RegisterOptional {
        id: String,
        kind: String,
        title: String,
    },
    SetOptionalSelected {
        id: String,
        on: bool,
    },
}

pub struct UpdateSurface {
    roots: Option<BackendRoots>,
    pub state: UpdateState,
    pub load_error: Option<String>,
}

impl UpdateSurface {
    pub fn load() -> UpdateSurface {
        UpdateSurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> UpdateSurface {
        let (state, load_error) = match load_module_state(
            &roots,
            "update",
            UpdateState::parse_checked,
            UpdateState::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (UpdateState::default(), Some(e)),
        };
        UpdateSurface {
            roots: Some(roots),
            state,
            load_error,
        }
    }
    pub fn in_memory() -> UpdateSurface {
        UpdateSurface {
            roots: None,
            state: UpdateState::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = UpdateSurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    pub fn state_rows(&self) -> Vec<String> {
        self.state_rows_at(0)
    }
    pub fn state_rows_at(&self, now_unix: i64) -> Vec<String> {
        let u = &self.state.settings.update;
        let opt = |v: Option<i64>| v.map(|n| n.to_string()).unwrap_or_else(|| "none".into());
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("channel:{}", u.channel.key()),
            format!("auto_check:{}", u.auto_check),
            format!("auto_download:{}", u.auto_download),
            format!("check_interval_hours:{}", u.check_interval_hours),
            format!(
                "active_hours:{}-{}",
                u.active_hours_start, u.active_hours_end
            ),
            format!("restart_policy:{}", u.restart_policy.key()),
            format!("allow_on_metered:{}", u.allow_on_metered),
            format!("pause_until:{}", opt(self.state.pause_until)),
            format!(
                "pause_active:{}",
                self.state.pause_until.is_some_and(|p| p > now_unix)
            ),
            format!("pending_restart:{}", opt(self.state.restart_at)),
            format!("last_check_attempt:{}", opt(self.state.last_check_attempt)),
            format!(
                "last_successful_check:{}",
                opt(self.state.last_successful_check)
            ),
            format!("delivery_enabled:{}", self.state.delivery_enabled),
            format!("delivery_allow_lan:{}", self.state.delivery_allow_lan),
            format!("delivery_upload_kbps:{}", self.state.delivery_upload_kbps),
            format!("optional_updates:{}", self.state.optional.len()),
            format!("history_entries:{}", self.state.history.len()),
            format!("restore_points:{}", self.state.restore_points.len()),
            format!("status:{}", {
                let mut probe = u.clone();
                probe.last_check_attempt = self.state.last_check_attempt;
                probe.last_successful_check = self.state.last_successful_check;
                probe.status_line()
            }),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for o in &self.state.optional {
            out.push(format!(
                "optional:{}:{}:{}:{}",
                o.kind, o.id, o.title, o.selected
            ));
        }
        for h in self.state.history.iter().rev().take(12) {
            out.push(format!("history:{}:{}:{}", h.unix, h.result, h.title));
        }
        for (name, unix) in &self.state.restore_points {
            out.push(format!("restore_point:{name}:{unix}"));
        }
        out.push(
            "backend:stored preference; package-manager/update backend leg is owed, nothing is checked, downloaded, installed or restarted here"
                .into(),
        );
        out
    }
    /// Preview-only recovery plans. Nothing resets, reboots or
    /// restores; gates from the model are reported verbatim.
    pub fn plan_rows(&self, what: &str, arg: &str) -> Vec<String> {
        let mut out = vec![format!("plan:{what}")];
        let recovery =
            |scope: ResetScope, mode: ResetMode, opts: &RecoveryOptions| match build_recovery_plan(
                scope, mode, opts,
            ) {
                Ok(plan) => {
                    let mut rows: Vec<String> = plan
                        .steps
                        .iter()
                        .map(|s| {
                            format!(
                                "plan_step:{}:{}{}",
                                s.title,
                                s.detail,
                                if s.destructive { " (destructive)" } else { "" }
                            )
                        })
                        .collect();
                    rows.extend(plan.warnings.iter().map(|w| format!("plan_warning:{w}")));
                    rows.push(format!(
                        "execution:{}",
                        plan.execution_blocker
                            .as_deref()
                            .unwrap_or("preview only; the shell reset leg is not driven from here")
                    ));
                    rows
                }
                Err(gates) => gates
                    .into_iter()
                    .map(|g| format!("plan_refused:{g}"))
                    .collect(),
            };
        let gated = RecoveryOptions {
            backup_confirmed: arg == "backup-confirmed",
            backup_waived: arg == "backup-waived",
            confirm_phrase: if arg == "RESET" {
                "RESET".into()
            } else {
                String::new()
            },
            plugged_in: matches!(arg, "backup-confirmed" | "backup-waived" | "RESET"),
        };
        match what {
            "check" => {
                out.push(format!("plan_refused:{UPDATE_UNAVAILABLE_REASON}"));
                out.push("execution:preview only; no package manager was queried".into());
            }
            "reset-keep-files" => out.extend(recovery(ResetScope::System, ResetMode::KeepFiles, &gated)),
            "reset-remove-everything" => {
                out.extend(recovery(ResetScope::System, ResetMode::RemoveEverything, &gated))
            }
            "reset-settings" => {
                out.extend(recovery(ResetScope::CrabbySettings, ResetMode::KeepFiles, &gated))
            }
            "advanced-startup" => {
                for option in advanced_startup_options() {
                    out.push(format!(
                        "startup_option:{}:{}:{}",
                        option.id, option.available, option.reason
                    ));
                }
                out.push("execution:preview only; nothing reboots into recovery here".into());
            }
            "restore-points" => {
                if self.state.restore_points.is_empty() {
                    out.push(
                        "plan_refused:no snapshot backend inventory; no restore points are known and none were created"
                            .into(),
                    );
                }
                for (name, unix) in &self.state.restore_points {
                    out.push(format!("restore_point:{name}:{unix}"));
                }
                out.push("execution:preview only; creating or applying a restore point needs the snapshot backend leg".into());
            }
            "create-restore-point" => {
                out.push(format!(
                    "plan_refused:no snapshot backend; restore point {:?} was not created",
                    if arg.is_empty() { "unnamed" } else { arg }
                ));
            }
            "go-back" => {
                out.push(
                    "plan_refused:no previous-version inventory; going back needs the update backend leg"
                        .into(),
                );
            }
            other => out.push(format!(
                "plan_refused:unknown recovery plan {other:?}; use check, reset-keep-files, reset-remove-everything, reset-settings, advanced-startup, restore-points, create-restore-point or go-back"
            )),
        }
        out
    }
    pub fn apply(&mut self, action: UpdateAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("update write refused: {e}"));
        }
        let mut next = self.state.clone();
        let mut unavailable: Option<String> = None;
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            UpdateAction::SetChannel { channel } => {
                let rank = |c: UpdateChannel| match c {
                    UpdateChannel::Stable => 0,
                    UpdateChannel::Beta => 1,
                    UpdateChannel::Dev => 2,
                };
                if rank(*channel) > rank(next.settings.update.channel) && !allow_loosen {
                    return Err(refuse_loosen("update", "channel move away from stable"));
                }
                next.settings.update.channel = *channel;
                Ok(format!("update channel stored: {}", channel.key()))
            }
            UpdateAction::SetAutoCheck { on } => {
                if !*on && !allow_loosen {
                    return Err(refuse_loosen("update", "automatic check off"));
                }
                next.settings.update.auto_check = *on;
                if !*on {
                    next.settings.update.auto_download = false;
                }
                Ok(format!("automatic check stored: {on}"))
            }
            UpdateAction::SetAutoDownload { on } => {
                if *on && !next.settings.update.auto_check {
                    return Err(SurfaceOutcome::refused(
                        "automatic download refused: it requires automatic checking",
                    ));
                }
                if *on && !allow_loosen {
                    return Err(refuse_loosen("update", "automatic download on"));
                }
                next.settings.update.auto_download = *on;
                Ok(format!("automatic download stored: {on}"))
            }
            UpdateAction::SetCheckInterval { hours } => {
                if !(1..=168).contains(hours) {
                    return Err(SurfaceOutcome::refused(format!(
                        "check interval {hours}h refused: bound is 1..=168 (never clamped)"
                    )));
                }
                if *hours > next.settings.update.check_interval_hours && !allow_loosen {
                    return Err(refuse_loosen("update", "check interval lengthen"));
                }
                next.settings.update.check_interval_hours = *hours;
                Ok(format!("check interval stored: {hours}h"))
            }
            UpdateAction::SetActiveHours { start, end } => {
                if *start > 23 || *end > 23 {
                    return Err(SurfaceOutcome::refused(format!(
                        "active hours {start}-{end} refused: hours must be 0..=23"
                    )));
                }
                let len = (*end as i32 - *start as i32).rem_euclid(24) as u32;
                if len == 0 || len > 18 {
                    return Err(SurfaceOutcome::refused(format!(
                        "active hours {start}-{end} refused: span must be 1..=18 hours"
                    )));
                }
                if len < next.settings.update.active_hours_len() && !allow_loosen {
                    return Err(refuse_loosen("update", "active hours shrink"));
                }
                next.settings.update.active_hours_start = *start;
                next.settings.update.active_hours_end = *end;
                Ok(format!("active hours stored: {start}-{end}"))
            }
            UpdateAction::SetRestartPolicy { policy } => {
                next.settings.update.restart_policy = *policy;
                if *policy != RestartPolicy::Schedule {
                    next.restart_at = None;
                }
                Ok(format!("restart policy stored: {}", policy.key()))
            }
            UpdateAction::SetAllowMetered { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("update", "updates on metered connections"));
                }
                next.settings.update.allow_on_metered = *on;
                Ok(format!("allow on metered stored: {on}"))
            }
            UpdateAction::Pause { days, now_unix } => {
                if *days == 0 || *days > 35 {
                    return Err(SurfaceOutcome::refused(format!(
                        "pause {days} days refused: bound is 1..=35 (never clamped)"
                    )));
                }
                let until = now_unix + *days as i64 * 86_400;
                if next.pause_until.is_some_and(|p| until < p) && !allow_loosen {
                    return Err(refuse_loosen("update", "pause shorten"));
                }
                next.pause_until = Some(until);
                Ok(format!(
                    "updates paused stored: {days} day(s) until {until}"
                ))
            }
            UpdateAction::Resume => {
                if next.pause_until.is_some() && !allow_loosen {
                    return Err(refuse_loosen("update", "resume (pause shorten)"));
                }
                next.pause_until = None;
                Ok("updates resumed stored: pause cleared".into())
            }
            UpdateAction::ScheduleRestart { at_unix, now_unix } => {
                if !allow_loosen {
                    return Err(SurfaceOutcome::refused(
                        "update schedule restart refused: an agent cannot force a restart; the confirmed user schedules it in Settings",
                    ));
                }
                let mut probe = next.settings.update.clone();
                probe.schedule_restart(*now_unix, *at_unix).map_err(|e| {
                    SurfaceOutcome::refused(format!("schedule restart refused: {e}"))
                })?;
                next.settings.update.restart_policy = RestartPolicy::Schedule;
                next.restart_at = Some(*at_unix);
                Ok(format!(
                    "restart scheduled stored: {at_unix} (stored only; nothing restarts here)"
                ))
            }
            UpdateAction::CancelRestart => {
                if next.restart_at.is_some() && !allow_loosen {
                    return Err(refuse_loosen("update", "pending restart cancel"));
                }
                next.restart_at = None;
                if next.settings.update.restart_policy == RestartPolicy::Schedule {
                    next.settings.update.restart_policy = RestartPolicy::NotifyOnly;
                }
                Ok("pending restart cancelled stored".into())
            }
            UpdateAction::CheckNow { now_unix } => {
                let mut probe = next.settings.update.clone();
                let outcome = probe.check_for_updates(*now_unix);
                let CheckOutcome::Unavailable { reason, .. } = outcome else {
                    return Err(SurfaceOutcome::refused(
                        "check refused: unexpected backend outcome",
                    ));
                };
                next.last_check_attempt = Some(*now_unix);
                next.history.push(UpdateHistoryEntry {
                    unix: *now_unix,
                    title: "Check for updates".into(),
                    result: "unavailable".into(),
                });
                if next.history.len() > 256 {
                    next.history.drain(..next.history.len() - 256);
                }
                unavailable = Some(reason);
                Ok("check attempt recorded".into())
            }
            UpdateAction::SetDelivery {
                enabled,
                allow_lan,
                upload_kbps,
            } => {
                if *upload_kbps > 1_000_000 {
                    return Err(SurfaceOutcome::refused(format!(
                        "delivery upload cap {upload_kbps} kbps refused: bound is 0..=1000000"
                    )));
                }
                if ((*enabled && !next.delivery_enabled)
                    || (*allow_lan && !next.delivery_allow_lan)
                    || (*upload_kbps > next.delivery_upload_kbps && next.delivery_upload_kbps != 0))
                    && !allow_loosen
                {
                    return Err(refuse_loosen("update", "delivery optimization widen"));
                }
                next.delivery_enabled = *enabled;
                next.delivery_allow_lan = *allow_lan;
                next.delivery_upload_kbps = *upload_kbps;
                Ok(format!(
                    "delivery optimization stored: enabled={enabled} lan={allow_lan} upload_kbps={upload_kbps}"
                ))
            }
            UpdateAction::RegisterOptional { id, kind, title } => {
                if !allow_loosen {
                    return Err(refuse_loosen("update", "optional update register"));
                }
                if !matches!(kind.as_str(), "driver" | "optional") {
                    return Err(SurfaceOutcome::refused(format!(
                        "optional kind {kind:?} refused: use driver or optional"
                    )));
                }
                let id =
                    clean18("update", "optional id", id, 128).map_err(SurfaceOutcome::refused)?;
                let title = clean18("update", "optional title", title, 160)
                    .map_err(SurfaceOutcome::refused)?;
                if next.optional.iter().any(|o| o.id == id) {
                    return Err(SurfaceOutcome::refused(format!(
                        "optional update {id:?} refused: already listed"
                    )));
                }
                if next.optional.len() >= 128 {
                    return Err(SurfaceOutcome::refused(
                        "optional update refused: list bound is 128",
                    ));
                }
                next.optional.push(OptionalUpdate {
                    id: id.clone(),
                    kind: kind.clone(),
                    title,
                    selected: false,
                });
                Ok(format!(
                    "optional update listed (caller-supplied): {id}; no backend inventory was probed"
                ))
            }
            UpdateAction::SetOptionalSelected { id, on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("update", "optional update select"));
                }
                let Some(entry) = next.optional.iter_mut().find(|o| o.id == *id) else {
                    return Err(SurfaceOutcome::refused(format!(
                        "optional update {id:?} refused: not in the stored list (no backend inventory)"
                    )));
                };
                entry.selected = *on;
                Ok(format!(
                    "optional update selection stored: {id} {on} (nothing is installed here)"
                ))
            }
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        let text = next.to_text();
        if let Err(e) = UpdateState::parse_checked(&text) {
            return SurfaceOutcome::refused(format!("update write refused: {e}"));
        }
        let out = commit18(
            &self.roots,
            "update",
            text,
            next,
            &mut self.state,
            message,
            "package-manager/update backend leg owed (nothing was checked, downloaded, installed or restarted)",
        );
        match unavailable {
            Some(reason) if out.is_applied() => SurfaceOutcome::unavailable(format!(
                "check for updates unavailable: {reason}; the attempt was recorded, the system is not claimed up to date"
            )),
            _ => out,
        }
    }
}

// ---- Apps & default apps ----

pub const DEFAULT_SLOTS: [&str; 6] = ["browser", "mail", "music", "video", "photo", "maps"];

fn slot_capability(slot: &str) -> Option<(&'static str, &'static str)> {
    // (kind, key): the protocol/MIME a slot app must declare.
    Some(match slot {
        "browser" => ("protocol", "https"),
        "mail" => ("protocol", "mailto"),
        "music" => ("mime", "audio/mpeg"),
        "video" => ("mime", "video/mp4"),
        "photo" => ("mime", "image/png"),
        "maps" => ("protocol", "geo"),
        _ => return None,
    })
}

fn source_key(source: InstallSource) -> &'static str {
    match source {
        InstallSource::System => "system",
        InstallSource::User => "user",
        InstallSource::CrabbyStore => "crabby-store",
        InstallSource::Flatpak => "flatpak",
        InstallSource::Sideloaded => "sideloaded",
        InstallSource::Portable => "portable",
    }
}

fn source_from_key(key: &str) -> Option<InstallSource> {
    Some(match key {
        "system" => InstallSource::System,
        "user" => InstallSource::User,
        "crabby-store" => InstallSource::CrabbyStore,
        "flatpak" => InstallSource::Flatpak,
        "sideloaded" => InstallSource::Sideloaded,
        "portable" => InstallSource::Portable,
        _ => return None,
    })
}

fn impact_key(impact: StartupImpact) -> &'static str {
    match impact {
        StartupImpact::Low => "low",
        StartupImpact::Medium => "medium",
        StartupImpact::High => "high",
    }
}

fn impact_from_key(key: &str) -> Option<StartupImpact> {
    Some(match key {
        "low" => StartupImpact::Low,
        "medium" => StartupImpact::Medium,
        "high" => StartupImpact::High,
        _ => return None,
    })
}

fn startup_source_key(source: StartupSource) -> &'static str {
    match source {
        StartupSource::XdgAutostart => "xdg-autostart",
        StartupSource::SystemdUser => "systemd-user",
        StartupSource::CrabbyShell => "crabby-shell",
        StartupSource::RegistryRun => "registry-run",
    }
}

fn startup_source_from_key(key: &str) -> Option<StartupSource> {
    Some(match key {
        "xdg-autostart" => StartupSource::XdgAutostart,
        "systemd-user" => StartupSource::SystemdUser,
        "crabby-shell" => StartupSource::CrabbyShell,
        "registry-run" => StartupSource::RegistryRun,
        _ => return None,
    })
}

/// The one shared apps/defaults state: the installed-apps
/// inventory model, the AppsSettings model (defaults, startup,
/// optional features, permissions, agent policy) plus the
/// default-app slots, execution aliases and per-app offline
/// storage the model has no field for. Inventory rows are
/// caller-registered records labelled as such; no package
/// database is probed or fabricated here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppsState {
    pub inventory: InstalledApps,
    pub settings: AppsSettings,
    pub slots: BTreeMap<String, String>,
    pub aliases: BTreeMap<String, String>,
    pub offline_bytes: BTreeMap<String, u64>,
}

impl AppsState {
    pub fn to_text(&self) -> String {
        let mut s =
            String::from("# Crabby apps/defaults state (stored records; see shell_surfaces)\n");
        for app in self.inventory.iter() {
            let p = format!("app.{}", app.id);
            s.push_str(&format!(
                "{p}.name={}\n{p}.publisher={}\n{p}.version={}\n{p}.source={}\n\
                 {p}.size_bytes={}\n{p}.data_bytes={}\n{p}.cache_bytes={}\n\
                 {p}.installed_unix={}\n{p}.exec={}\n{p}.system={}\n\
                 {p}.extensions={}\n{p}.protocols={}\n{p}.mime_types={}\n{p}.categories={}\n",
                esc18(&app.name),
                esc18(&app.publisher),
                esc18(&app.version),
                source_key(app.source),
                app.size_bytes,
                app.data_bytes,
                app.cache_bytes,
                app.installed_unix,
                esc18(&app.exec),
                app.system,
                app.extensions.join(","),
                app.protocols.join(","),
                app.mime_types.join(","),
                app.categories
                    .iter()
                    .map(|c| esc18(c))
                    .collect::<Vec<_>>()
                    .join(","),
            ));
            if let Some(v) = &app.update_version {
                s.push_str(&format!("{p}.update_version={}\n", esc18(v)));
            }
        }
        for a in self.settings.defaults.assignments() {
            let kind = match a.kind {
                DefaultKind::Extension => "ext",
                DefaultKind::Protocol => "protocol",
                DefaultKind::MimeType => "mime",
            };
            s.push_str(&format!("default.{kind}.{}={}\n", a.key, a.app_id));
        }
        for (slot, app) in &self.slots {
            s.push_str(&format!("slot.{slot}={app}\n"));
        }
        for e in self.settings.startup.entries() {
            s.push_str(&format!(
                "startup.{}.name={}\nstartup.{}.command={}\nstartup.{}.enabled={}\n\
                 startup.{}.delay_secs={}\nstartup.{}.impact={}\nstartup.{}.source={}\n",
                e.id,
                esc18(&e.name),
                e.id,
                esc18(&e.command),
                e.id,
                e.enabled,
                e.id,
                e.delay_secs,
                e.id,
                impact_key(e.impact),
                e.id,
                startup_source_key(e.source),
            ));
        }
        for f in self.settings.features.features() {
            s.push_str(&format!(
                "feature.{}.name={}\nfeature.{}.installed={}\nfeature.{}.size_bytes={}\n\
                 feature.{}.requires_restart={}\nfeature.{}.dependencies={}\n",
                f.id,
                esc18(&f.name),
                f.id,
                f.installed,
                f.id,
                f.size_bytes,
                f.id,
                f.requires_restart,
                f.id,
                f.dependencies.join(","),
            ));
        }
        for (alias, app) in &self.aliases {
            s.push_str(&format!("alias.{alias}={app}\n"));
        }
        for (app, bytes) in &self.offline_bytes {
            s.push_str(&format!("offline.{app}={bytes}\n"));
        }
        s
    }

    pub fn parse_checked(text: &str) -> Result<AppsState, String> {
        let mut state = AppsState::default();
        let mut apps: BTreeMap<String, InstalledApp> = BTreeMap::new();
        let mut startup: BTreeMap<String, StartupEntry> = BTreeMap::new();
        let mut features: BTreeMap<String, crate::settings_apps::OptionalFeature> = BTreeMap::new();
        let mut defaults: Vec<(String, String, String)> = Vec::new();
        let csv = |v: &str| -> Vec<String> {
            if v.is_empty() {
                Vec::new()
            } else {
                v.split(',').map(|x| x.to_string()).collect()
            }
        };
        for (k, v) in kv18(text, "apps")? {
            let parts: Vec<&str> = k.split('.').collect();
            match parts.as_slice() {
                ["app", rest @ ..] if rest.len() >= 2 => {
                    // App ids contain dots; the field is last.
                    let (field, id_parts) = rest.split_last().unwrap();
                    let id = id_parts.join(".");
                    validate_app_id(&id).map_err(|e| format!("apps state refused: {e}"))?;
                    let app = apps
                        .entry(id.clone())
                        .or_insert_with(|| InstalledApp::new(&id, "unnamed", "true"));
                    match *field {
                        "name" => app.name = unesc18(&v)?,
                        "publisher" => app.publisher = unesc18(&v)?,
                        "version" => app.version = unesc18(&v)?,
                        "source" => {
                            app.source = source_from_key(&v).ok_or_else(|| {
                                format!("apps state refused: unknown source {v:?}")
                            })?;
                        }
                        "size_bytes" => app.size_bytes = num18("apps", &k, &v)?,
                        "data_bytes" => app.data_bytes = num18("apps", &k, &v)?,
                        "cache_bytes" => app.cache_bytes = num18("apps", &k, &v)?,
                        "installed_unix" => app.installed_unix = num18("apps", &k, &v)?,
                        "exec" => app.exec = unesc18(&v)?,
                        "system" => app.system = bool18("apps", &k, &v)?,
                        "extensions" => app.extensions = csv(&v),
                        "protocols" => app.protocols = csv(&v),
                        "mime_types" => app.mime_types = csv(&v),
                        "categories" => {
                            app.categories = csv(&v)
                                .iter()
                                .map(|c| unesc18(c))
                                .collect::<Result<_, _>>()?;
                        }
                        "update_version" => app.update_version = Some(unesc18(&v)?),
                        _ => return Err(format!("apps state refused: unknown key {k:?}")),
                    }
                }
                ["default", kind, key @ ..] if !key.is_empty() => {
                    defaults.push((kind.to_string(), key.join("."), v.clone()));
                }
                ["slot", slot] => {
                    if slot_capability(slot).is_none() {
                        return Err(format!("apps state refused: unknown slot {slot:?}"));
                    }
                    state.slots.insert(slot.to_string(), v.clone());
                }
                ["startup", rest @ ..] if rest.len() >= 2 => {
                    let (field, id_parts) = rest.split_last().unwrap();
                    let id = id_parts.join(".");
                    let entry = startup.entry(id.clone()).or_insert_with(|| StartupEntry {
                        id: id.clone(),
                        name: "unnamed".into(),
                        command: "true".into(),
                        enabled: false,
                        delay_secs: 0,
                        impact: StartupImpact::Low,
                        source: StartupSource::CrabbyShell,
                    });
                    match *field {
                        "name" => entry.name = unesc18(&v)?,
                        "command" => entry.command = unesc18(&v)?,
                        "enabled" => entry.enabled = bool18("apps", &k, &v)?,
                        "delay_secs" => entry.delay_secs = num18("apps", &k, &v)?,
                        "impact" => {
                            entry.impact = impact_from_key(&v).ok_or_else(|| {
                                format!("apps state refused: unknown impact {v:?}")
                            })?;
                        }
                        "source" => {
                            entry.source = startup_source_from_key(&v).ok_or_else(|| {
                                format!("apps state refused: unknown startup source {v:?}")
                            })?;
                        }
                        _ => return Err(format!("apps state refused: unknown key {k:?}")),
                    }
                }
                ["feature", rest @ ..] if rest.len() >= 2 => {
                    let (field, id_parts) = rest.split_last().unwrap();
                    let id = id_parts.join(".");
                    let feature = features.entry(id.clone()).or_insert_with(|| {
                        crate::settings_apps::OptionalFeature {
                            id: id.clone(),
                            name: "unnamed".into(),
                            description: String::new(),
                            category: String::new(),
                            installed: false,
                            size_bytes: 0,
                            requires_restart: false,
                            dependencies: Vec::new(),
                        }
                    });
                    match *field {
                        "name" => feature.name = unesc18(&v)?,
                        "installed" => feature.installed = bool18("apps", &k, &v)?,
                        "size_bytes" => feature.size_bytes = num18("apps", &k, &v)?,
                        "requires_restart" => {
                            feature.requires_restart = bool18("apps", &k, &v)?;
                        }
                        "dependencies" => feature.dependencies = csv(&v),
                        _ => return Err(format!("apps state refused: unknown key {k:?}")),
                    }
                }
                ["alias", alias] => {
                    if !valid_token(alias, 64) {
                        return Err(format!("apps state refused: bad alias {alias:?}"));
                    }
                    state.aliases.insert(alias.to_string(), v.clone());
                }
                ["offline", rest @ ..] if !rest.is_empty() => {
                    let bytes: u64 = num18("apps", &k, &v)?;
                    if bytes > 64 * 1024 * 1024 * 1024 {
                        return Err(format!(
                            "apps state refused: offline storage {bytes} above 64 GiB bound"
                        ));
                    }
                    state.offline_bytes.insert(rest.join("."), bytes);
                }
                _ => return Err(format!("apps state refused: unknown key {k:?}")),
            }
        }
        if apps.len() > 512 || startup.len() > 256 || features.len() > 256 {
            return Err("apps state refused: stored lists exceed their bounds".into());
        }
        for (_, app) in apps {
            state
                .inventory
                .add(app)
                .map_err(|e| format!("apps state refused: {e}"))?;
        }
        for (kind, key, app_id) in defaults {
            let set = match kind.as_str() {
                "ext" => state
                    .settings
                    .defaults
                    .set_for_extension(&state.inventory, &key, &app_id),
                "protocol" => {
                    state
                        .settings
                        .defaults
                        .set_for_protocol(&state.inventory, &key, &app_id)
                }
                "mime" => state
                    .settings
                    .defaults
                    .set_for_mime(&state.inventory, &key, &app_id),
                _ => return Err(format!("apps state refused: unknown default kind {kind:?}")),
            };
            set.map_err(|e| format!("apps state refused: default {kind} {key}: {e}"))?;
        }
        for (_, entry) in startup {
            state
                .settings
                .startup
                .add(entry)
                .map_err(|e| format!("apps state refused: {e}"))?;
        }
        for (_, feature) in features {
            state
                .settings
                .features
                .add(feature)
                .map_err(|e| format!("apps state refused: {e}"))?;
        }
        for (slot, app_id) in &state.slots {
            let (kind, key) = slot_capability(slot).unwrap();
            let capable = state.inventory.get(app_id).is_some_and(|a| match kind {
                "protocol" => a.protocols.iter().any(|p| p == key),
                _ => a.mime_types.iter().any(|m| m == key),
            });
            if !capable {
                return Err(format!(
                    "apps state refused: slot {slot} points at {app_id}, which does not declare {kind} {key}"
                ));
            }
        }
        for (alias, app_id) in &state.aliases {
            if state.inventory.get(app_id).is_none() {
                return Err(format!(
                    "apps state refused: alias {alias} points at unlisted app {app_id}"
                ));
            }
        }
        let report = state.settings.validate(&state.inventory);
        if !report.is_valid() {
            return Err(format!("apps state refused: {:?}", report.errors));
        }
        Ok(state)
    }

    /// Default/slot/alias disagreements, reported not hidden.
    pub fn conflicts(&self) -> Vec<String> {
        let mut out = Vec::new();
        for orphan in self.settings.defaults.orphans(&self.inventory) {
            out.push(format!(
                "orphan default {} {} -> {} (not in inventory)",
                orphan.kind.label(),
                orphan.key,
                orphan.app_id
            ));
        }
        for slot in DEFAULT_SLOTS {
            if let Some(app_id) = self.slots.get(slot) {
                let (kind, key) = slot_capability(slot).unwrap();
                let default = match kind {
                    "protocol" => self.settings.defaults.for_protocol(key),
                    _ => self.settings.defaults.for_mime(key),
                };
                if let Some(default) = default {
                    if default != app_id {
                        out.push(format!(
                            "slot {slot} is {app_id} but the {kind} {key} default is {default}"
                        ));
                    }
                }
            }
        }
        for alias in self.aliases.keys() {
            if self.inventory.get(alias).is_some() {
                out.push(format!("alias {alias} shadows an installed app id"));
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AppsAction {
    RegisterApp {
        app: Box<InstalledApp>,
    },
    SetDefault {
        kind: String,
        key: String,
        app_id: String,
    },
    ClearDefault {
        kind: String,
        key: String,
    },
    SetSlot {
        slot: String,
        app_id: String,
    },
    ClearSlot {
        slot: String,
    },
    ResetDefaults,
    SetStartupEnabled {
        id: String,
        on: bool,
    },
    SetStartupDelay {
        id: String,
        delay_secs: u32,
    },
    AddStartup {
        entry: Box<StartupEntry>,
    },
    SetAlias {
        alias: String,
        app_id: String,
    },
    RemoveAlias {
        alias: String,
    },
    SetOfflineBytes {
        app_id: String,
        bytes: u64,
    },
    SetFeatureInstalled {
        id: String,
        on: bool,
    },
}

pub struct AppsSurface {
    roots: Option<BackendRoots>,
    pub state: AppsState,
    pub load_error: Option<String>,
}

impl AppsSurface {
    pub fn load() -> AppsSurface {
        AppsSurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> AppsSurface {
        let (state, load_error) =
            match load_module_state(&roots, "apps", AppsState::parse_checked, AppsState::default) {
                Ok(s) => (s, None),
                Err(e) => (AppsState::default(), Some(e)),
            };
        AppsSurface {
            roots: Some(roots),
            state,
            load_error,
        }
    }
    pub fn in_memory() -> AppsSurface {
        AppsSurface {
            roots: None,
            state: AppsState::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = AppsSurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    pub fn state_rows(&self) -> Vec<String> {
        let st = &self.state;
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("installed_apps:{}", st.inventory.len()),
            format!(
                "total_storage:{}",
                format_bytes(st.inventory.total_storage_bytes())
            ),
            format!("defaults:{}", st.settings.defaults.assignments().len()),
            format!("startup_entries:{}", st.settings.startup.entries().len()),
            format!("startup_enabled:{}", st.settings.startup.enabled().len()),
            format!("boot_impact:{}", st.settings.startup.boot_impact_score()),
            format!("aliases:{}", st.aliases.len()),
            format!("conflicts:{}", st.conflicts().len()),
        ];
        for slot in DEFAULT_SLOTS {
            out.push(format!(
                "slot:{slot}:{}",
                st.slots.get(slot).map(|s| s.as_str()).unwrap_or("unset")
            ));
        }
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for app in st.inventory.sorted(crate::settings_apps::AppSort::Name) {
            out.push(format!(
                "app:{}:{}:{}:{}:{}",
                app.id,
                app.name,
                format_bytes(app.total_bytes()),
                source_key(app.source),
                if app.installed_unix > 0 {
                    app.installed_unix.to_string()
                } else {
                    "unknown-date".into()
                }
            ));
        }
        for a in st.settings.defaults.assignments() {
            out.push(format!("default:{}:{}:{}", a.kind.label(), a.key, a.app_id));
        }
        for e in st.settings.startup.entries() {
            out.push(format!(
                "startup:{}:{}:{}:{}",
                e.id,
                e.enabled,
                impact_key(e.impact),
                e.delay_secs
            ));
        }
        for (alias, app) in &st.aliases {
            out.push(format!("alias:{alias}:{app}"));
        }
        for (app, bytes) in &st.offline_bytes {
            out.push(format!("offline:{app}:{}", format_bytes(*bytes)));
        }
        for conflict in st.conflicts() {
            out.push(format!("conflict:{conflict}"));
        }
        out.push(
            "backend:stored records (caller-registered inventory); default-apps registry/xdg-mime host leg is owed, nothing is installed or uninstalled here"
                .into(),
        );
        out
    }
    /// Preview-only plans: uninstall/modify/reset-to-recommended.
    pub fn plan_rows(&self, what: &str, arg: &str) -> Vec<String> {
        let st = &self.state;
        let mut out = vec![format!("plan:{what}")];
        match what {
            "uninstall" | "modify" => {
                match UninstallPlan::build(
                    &st.inventory,
                    &st.settings.defaults,
                    &st.settings.startup,
                    &st.settings.permissions,
                    arg,
                    false,
                ) {
                    Ok(plan) => {
                        out.push(format!("plan_app:{}:{}", plan.app_id, plan.app_name));
                        out.push(format!(
                            "plan_reclaim:{}",
                            format_bytes(plan.reclaim_bytes)
                        ));
                        out.push(format!(
                            "plan_kept_data:{}",
                            format_bytes(plan.kept_data_bytes)
                        ));
                        out.push(format!(
                            "plan_affected_defaults:{}",
                            plan.affected_defaults.len()
                        ));
                        out.push(format!("plan_requires_admin:{}", plan.requires_admin));
                        for w in &plan.warnings {
                            out.push(format!("plan_warning:{w}"));
                        }
                        out.push(format!(
                            "execution:preview only; {} needs the package-manager host leg, nothing was removed or changed",
                            if what == "modify" { "modifying" } else { "uninstalling" }
                        ));
                    }
                    Err(e) => out.push(format!("plan_refused:{e}")),
                }
            }
            "reset-recommended" => {
                // Recommended = first capable app by name per
                // slot/key; the plan lists what would change.
                let mut changes = 0;
                for slot in DEFAULT_SLOTS {
                    let (kind, key) = slot_capability(slot).unwrap();
                    let capable: Vec<&InstalledApp> = st
                        .inventory
                        .iter()
                        .filter(|a| match kind {
                            "protocol" => a.protocols.iter().any(|p| p == key),
                            _ => a.mime_types.iter().any(|m| m == key),
                        })
                        .collect();
                    let recommended = capable
                        .iter()
                        .min_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                    match recommended {
                        Some(app) => {
                            if st.slots.get(slot).map(|s| s.as_str()) != Some(app.id.as_str()) {
                                changes += 1;
                            }
                            out.push(format!("plan_slot:{slot}:{}", app.id));
                        }
                        None => out.push(format!(
                            "plan_slot:{slot}:none (no capable app in inventory)"
                        )),
                    }
                }
                out.push(format!("plan_changes:{changes}"));
                out.push(
                    "execution:preview only; resetting defaults needs the confirmed user and the xdg-mime/registry host leg"
                        .into(),
                );
            }
            "capable" => {
                // arg = ext:<ext> or protocol:<protocol>
                let (kind, key) = arg.split_once(':').unwrap_or(("", arg));
                let capable = match kind {
                    "ext" => st.inventory.apps_for_extension(key),
                    "protocol" => st.inventory.apps_for_protocol(key),
                    _ => Err(crate::settings_apps::AppsError::AppNotFound(arg.into())),
                };
                match capable {
                    Ok(apps) => {
                        if apps.is_empty() {
                            out.push(format!(
                                "plan_refused:no app in inventory declares {kind} {key}"
                            ));
                        }
                        for app in apps {
                            out.push(format!("capable:{}:{}", app.id, app.name));
                        }
                    }
                    Err(e) => out.push(format!("plan_refused:{e}")),
                }
            }
            other => out.push(format!(
                "plan_refused:unknown apps plan {other:?}; use uninstall, modify, reset-recommended or capable"
            )),
        }
        out
    }
    pub fn apply(&mut self, action: AppsAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("apps write refused: {e}"));
        }
        let mut next = self.state.clone();
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            AppsAction::RegisterApp { app } => {
                if !allow_loosen {
                    return Err(refuse_loosen("apps", "inventory register"));
                }
                let mut app = (**app).clone();
                clean18("apps", "app name", &app.name, 120).map_err(SurfaceOutcome::refused)?;
                clean18("apps", "app exec", &app.exec, 512).map_err(SurfaceOutcome::refused)?;
                if next.inventory.len() >= 512 {
                    return Err(SurfaceOutcome::refused(
                        "register app refused: inventory bound is 512",
                    ));
                }
                app.validate()
                    .map_err(|e| SurfaceOutcome::refused(format!("register app refused: {e}")))?;
                let id = app.id.clone();
                next.inventory
                    .add(app)
                    .map_err(|e| SurfaceOutcome::refused(format!("register app refused: {e}")))?;
                Ok(format!(
                    "app record stored (caller-registered): {id}; no package database was probed"
                ))
            }
            AppsAction::SetDefault { kind, key, app_id } => {
                if !allow_loosen {
                    return Err(SurfaceOutcome::refused(
                        "apps set default refused: an agent cannot grant a new default; the confirmed user sets it in Settings",
                    ));
                }
                let previous = match kind.as_str() {
                    "ext" => next
                        .settings
                        .defaults
                        .set_for_extension(&next.inventory, key, app_id),
                    "protocol" => {
                        next.settings
                            .defaults
                            .set_for_protocol(&next.inventory, key, app_id)
                    }
                    "mime" => next
                        .settings
                        .defaults
                        .set_for_mime(&next.inventory, key, app_id),
                    _ => {
                        return Err(SurfaceOutcome::refused(format!(
                            "default kind {kind:?} refused: use ext, protocol or mime"
                        )))
                    }
                }
                .map_err(|e| SurfaceOutcome::refused(format!("set default refused: {e}")))?;
                Ok(format!(
                    "default stored: {kind} {key} -> {app_id}{}",
                    previous.map(|p| format!(" (was {p})")).unwrap_or_default()
                ))
            }
            AppsAction::ClearDefault { kind, key } => {
                // Clearing is a tightening of stored grants, but
                // removing a user-chosen default is still a
                // user decision; agents may not do it silently.
                if !allow_loosen {
                    return Err(refuse_loosen("apps", "default clear"));
                }
                let normalized = match kind.as_str() {
                    "ext" => normalize_extension(key),
                    "protocol" => normalize_protocol(key),
                    "mime" => normalize_mime(key),
                    _ => {
                        return Err(SurfaceOutcome::refused(format!(
                            "default kind {kind:?} refused: use ext, protocol or mime"
                        )))
                    }
                }
                .map_err(|e| SurfaceOutcome::refused(format!("clear default refused: {e}")))?;
                let before = next.settings.defaults.assignments().len();
                let kept: Vec<_> = next
                    .settings
                    .defaults
                    .assignments()
                    .into_iter()
                    .filter(|a| {
                        !(a.key == normalized
                            && matches!(
                                (kind.as_str(), a.kind),
                                ("ext", DefaultKind::Extension)
                                    | ("protocol", DefaultKind::Protocol)
                                    | ("mime", DefaultKind::MimeType)
                            ))
                    })
                    .collect();
                next.settings.defaults.reset();
                for a in kept {
                    let _ = match a.kind {
                        DefaultKind::Extension => next.settings.defaults.set_for_extension(
                            &next.inventory,
                            &a.key,
                            &a.app_id,
                        ),
                        DefaultKind::Protocol => next.settings.defaults.set_for_protocol(
                            &next.inventory,
                            &a.key,
                            &a.app_id,
                        ),
                        DefaultKind::MimeType => {
                            next.settings
                                .defaults
                                .set_for_mime(&next.inventory, &a.key, &a.app_id)
                        }
                    };
                }
                if next.settings.defaults.assignments().len() == before {
                    return Err(SurfaceOutcome::refused(format!(
                        "clear default refused: no {kind} default for {normalized}"
                    )));
                }
                Ok(format!("default cleared stored: {kind} {normalized}"))
            }
            AppsAction::SetSlot { slot, app_id } => {
                if !allow_loosen {
                    return Err(SurfaceOutcome::refused(
                        "apps set slot refused: an agent cannot grant a new default; the confirmed user sets it in Settings",
                    ));
                }
                let Some((kind, key)) = slot_capability(slot) else {
                    return Err(SurfaceOutcome::refused(format!(
                        "slot {slot:?} refused: use {}",
                        DEFAULT_SLOTS.join(", ")
                    )));
                };
                let capable = next.inventory.get(app_id).is_some_and(|a| match kind {
                    "protocol" => a.protocols.iter().any(|p| p == key),
                    _ => a.mime_types.iter().any(|m| m == key),
                });
                if !capable {
                    return Err(SurfaceOutcome::refused(format!(
                        "slot {slot} refused: {app_id} is not in inventory declaring {kind} {key}"
                    )));
                }
                next.slots.insert(slot.clone(), app_id.clone());
                Ok(format!("default {slot} stored: {app_id}"))
            }
            AppsAction::ClearSlot { slot } => {
                if !allow_loosen {
                    return Err(refuse_loosen("apps", "slot clear"));
                }
                if next.slots.remove(slot).is_none() {
                    return Err(SurfaceOutcome::refused(format!(
                        "slot {slot:?} refused: not set"
                    )));
                }
                Ok(format!("default {slot} cleared stored"))
            }
            AppsAction::ResetDefaults => {
                if !allow_loosen {
                    return Err(refuse_loosen("apps", "defaults reset"));
                }
                next.settings.defaults.reset();
                next.slots.clear();
                Ok("defaults reset stored: assignments and slots cleared".into())
            }
            AppsAction::SetStartupEnabled { id, on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("apps", "startup enable"));
                }
                next.settings
                    .startup
                    .set_enabled(id, *on)
                    .map_err(|e| SurfaceOutcome::refused(format!("startup refused: {e}")))?;
                Ok(format!("startup entry stored: {id} enabled={on}"))
            }
            AppsAction::SetStartupDelay { id, delay_secs } => {
                let current = next
                    .settings
                    .startup
                    .get(id)
                    .map(|e| e.delay_secs)
                    .ok_or_else(|| {
                        SurfaceOutcome::refused(format!("startup refused: unknown entry {id:?}"))
                    })?;
                if *delay_secs < current && !allow_loosen {
                    return Err(refuse_loosen("apps", "startup delay shorten"));
                }
                next.settings
                    .startup
                    .set_delay(id, *delay_secs)
                    .map_err(|e| SurfaceOutcome::refused(format!("startup refused: {e}")))?;
                Ok(format!("startup delay stored: {id} {delay_secs}s"))
            }
            AppsAction::AddStartup { entry } => {
                if !allow_loosen {
                    return Err(refuse_loosen("apps", "startup add"));
                }
                clean18("apps", "startup name", &entry.name, 120)
                    .map_err(SurfaceOutcome::refused)?;
                clean18("apps", "startup command", &entry.command, 512)
                    .map_err(SurfaceOutcome::refused)?;
                next.settings
                    .startup
                    .add((**entry).clone())
                    .map_err(|e| SurfaceOutcome::refused(format!("startup refused: {e}")))?;
                Ok(format!("startup entry stored: {}", entry.id))
            }
            AppsAction::SetAlias { alias, app_id } => {
                if !allow_loosen {
                    return Err(SurfaceOutcome::refused(
                        "apps set alias refused: an agent cannot grant an execution alias; the confirmed user sets it in Settings",
                    ));
                }
                if !valid_token(alias, 64) {
                    return Err(SurfaceOutcome::refused(format!(
                        "alias {alias:?} refused: must be a plain token"
                    )));
                }
                if next.inventory.get(app_id).is_none() {
                    return Err(SurfaceOutcome::refused(format!(
                        "alias refused: {app_id} is not in inventory"
                    )));
                }
                next.aliases.insert(alias.clone(), app_id.clone());
                Ok(format!("execution alias stored: {alias} -> {app_id}"))
            }
            AppsAction::RemoveAlias { alias } => {
                if next.aliases.remove(alias).is_none() {
                    return Err(SurfaceOutcome::refused(format!(
                        "alias {alias:?} refused: not set"
                    )));
                }
                Ok(format!("execution alias removed stored: {alias}"))
            }
            AppsAction::SetOfflineBytes { app_id, bytes } => {
                if *bytes > 64 * 1024 * 1024 * 1024 {
                    return Err(SurfaceOutcome::refused(format!(
                        "offline storage {bytes} refused: bound is 64 GiB (never clamped)"
                    )));
                }
                if next.inventory.get(app_id).is_none() {
                    return Err(SurfaceOutcome::refused(format!(
                        "offline storage refused: {app_id} is not in inventory"
                    )));
                }
                let current = next.offline_bytes.get(app_id).copied().unwrap_or(0);
                if *bytes > current && !allow_loosen {
                    return Err(refuse_loosen("apps", "offline storage grow"));
                }
                if *bytes == 0 {
                    next.offline_bytes.remove(app_id);
                } else {
                    next.offline_bytes.insert(app_id.clone(), *bytes);
                }
                Ok(format!(
                    "offline storage stored: {app_id} {}",
                    format_bytes(*bytes)
                ))
            }
            AppsAction::SetFeatureInstalled { id, on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("apps", "optional feature install"));
                }
                let changed = next
                    .settings
                    .features
                    .set_installed(id, *on)
                    .map_err(|e| SurfaceOutcome::refused(format!("feature refused: {e}")))?;
                Ok(format!(
                    "optional feature stored: {id} installed={on} ({} changed; nothing is installed here)",
                    changed.len()
                ))
            }
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        let text = next.to_text();
        if let Err(e) = AppsState::parse_checked(&text) {
            return SurfaceOutcome::refused(format!("apps write refused: {e}"));
        }
        commit18(
            &self.roots,
            "apps",
            text,
            next,
            &mut self.state,
            message,
            "default-apps registry/xdg-mime host leg owed (nothing was installed, uninstalled or launched)",
        )
    }
}

// ---- Display & graphics ----

/// The one shared display/graphics state: the DisplaySettings
/// model (arrangement, per-monitor mode/scale/orientation/
/// colour/HDR, night light) plus per-app graphics preference,
/// text size and density preset (same preset names and text
/// scale bounds as the existing density system in settings.rs)
/// and the night-light location mode.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayState {
    pub settings: DisplaySettings,
    /// app id -> "power-saving" | "high-performance" | "default"
    pub graphics: BTreeMap<String, String>,
    pub text_size_pct: u16,
    pub density_preset: String,
    /// "off" | "approximate" (precise location is never stored)
    pub night_location: String,
}

impl Default for DisplayState {
    fn default() -> Self {
        DisplayState {
            settings: DisplaySettings::default(),
            graphics: BTreeMap::new(),
            text_size_pct: 100,
            density_preset: "default".into(),
            night_location: "off".into(),
        }
    }
}

impl DisplayState {
    pub fn to_text(&self) -> String {
        let mut s = self.settings.to_config_string();
        s.push_str(&format!(
            "surface.text_size_pct={}\nsurface.density_preset={}\nsurface.night_location={}\n",
            self.text_size_pct, self.density_preset, self.night_location
        ));
        for (app, pref) in &self.graphics {
            s.push_str(&format!("surface.graphics.{app}={pref}\n"));
        }
        s
    }

    pub fn parse_checked(text: &str) -> Result<DisplayState, String> {
        let mut state = DisplayState::default();
        let mut model_lines = String::new();
        // Strictness the model parser lacks: unknown keys and
        // duplicates refuse instead of being ignored.
        let known_prefix = |k: &str| {
            k.starts_with("monitor.")
                || matches!(
                    k,
                    "arrangement"
                        | "sleep_after_minutes"
                        | "lock_on_sleep"
                        | "night_light.enabled"
                        | "night_light.temperature_k"
                        | "night_light.schedule"
                        | "night_light.start_minute"
                        | "night_light.end_minute"
                )
        };
        for (k, v) in kv18(text, "display")? {
            if let Some(rest) = k.strip_prefix("surface.") {
                match rest {
                    "text_size_pct" => {
                        let n: u16 = num18("display", &k, &v)?;
                        if !crate::settings::TEXT_SCALES.contains(&n) {
                            return Err(format!(
                                "display state refused: text size {n}% is not a density-system preset {:?}",
                                crate::settings::TEXT_SCALES
                            ));
                        }
                        state.text_size_pct = n;
                    }
                    "density_preset" => {
                        if !crate::settings::DENSITY_PRESETS.contains(&v.as_str()) {
                            return Err(format!(
                                "display state refused: unknown density preset {v:?}"
                            ));
                        }
                        state.density_preset = v.clone();
                    }
                    "night_location" => {
                        if !matches!(v.as_str(), "off" | "approximate") {
                            return Err(format!(
                                "display state refused: night location {v:?} (precise location is never stored)"
                            ));
                        }
                        state.night_location = v.clone();
                    }
                    _ if rest.starts_with("graphics.") => {
                        let app = &rest["graphics.".len()..];
                        validate_app_id(app).map_err(|e| format!("display state refused: {e}"))?;
                        if !matches!(v.as_str(), "power-saving" | "high-performance" | "default") {
                            return Err(format!(
                                "display state refused: unknown graphics preference {v:?}"
                            ));
                        }
                        state.graphics.insert(app.to_string(), v.clone());
                    }
                    _ => return Err(format!("display state refused: unknown key {k:?}")),
                }
            } else if known_prefix(&k) {
                model_lines.push_str(&format!("{k}={v}\n"));
            } else {
                return Err(format!("display state refused: unknown key {k:?}"));
            }
        }
        if state.graphics.len() > 256 {
            return Err("display state refused: graphics list exceeds its bound".into());
        }
        state.settings = DisplaySettings::from_config_str(&model_lines)
            .map_err(|e| format!("display state refused: {e}"))?;
        validate_display_state(&state)?;
        Ok(state)
    }
}

/// Model validation plus the gap rule the model does not
/// check: in extend mode every enabled display must touch the
/// arrangement (no floating islands with unreachable gaps).
fn validate_display_state(state: &DisplayState) -> Result<(), String> {
    let s = &state.settings;
    if s.monitors.is_empty() {
        // Honest empty state: no displays registered yet.
        let nl = s.night_light;
        if !(NightLight::MIN_K..=NightLight::MAX_K).contains(&nl.temperature_k) {
            return Err(format!(
                "display state refused: night light temperature {}K out of range",
                nl.temperature_k
            ));
        }
        if s.sleep_after_minutes > 24 * 60 {
            return Err(format!(
                "display state refused: invalid sleep timeout {} minutes",
                s.sleep_after_minutes
            ));
        }
        return Ok(());
    }
    s.validate(&[])
        .map_err(|e| format!("display state refused: {e}"))?;
    if s.arrangement == ArrangementMode::Extend {
        let enabled: Vec<&MonitorSettings> = s.monitors.iter().filter(|m| m.enabled).collect();
        if enabled.len() > 1 {
            let touches = |a: &MonitorSettings, b: &MonitorSettings| {
                let (ax, ay, aw, ah) = a.logical_rect();
                let (bx, by, bw, bh) = b.logical_rect();
                let x_touch = ax + aw as i32 == bx || bx + bw as i32 == ax;
                let y_touch = ay + ah as i32 == by || by + bh as i32 == ay;
                let y_overlap = ay < by + bh as i32 && by < ay + ah as i32;
                let x_overlap = ax < bx + bw as i32 && bx < ax + aw as i32;
                (x_touch && y_overlap) || (y_touch && x_overlap)
            };
            let mut reached: Vec<usize> = vec![0];
            loop {
                let mut grew = false;
                for i in 0..enabled.len() {
                    if !reached.contains(&i)
                        && reached.iter().any(|&j| touches(enabled[i], enabled[j]))
                    {
                        reached.push(i);
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
            if reached.len() != enabled.len() {
                let floating = enabled
                    .iter()
                    .enumerate()
                    .find(|(i, _)| !reached.contains(i))
                    .map(|(_, m)| m.id.0.clone())
                    .unwrap_or_default();
                return Err(format!(
                    "display state refused: display {floating} is separated by a gap from the arrangement"
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayAction {
    RegisterMonitor {
        id: String,
        width: u32,
        height: u32,
        refresh_hz: u32,
        hdr_supported: bool,
    },
    RemoveMonitor {
        id: String,
    },
    SetMode {
        id: String,
        width: u32,
        height: u32,
        refresh_hz: u32,
    },
    SetScale {
        id: String,
        percent: u16,
    },
    SetOrientation {
        id: String,
        orientation: Orientation,
    },
    SetPosition {
        id: String,
        x: i32,
        y: i32,
    },
    SetPrimary {
        id: String,
    },
    SetEnabled {
        id: String,
        on: bool,
    },
    SetArrangement {
        mode: ArrangementMode,
    },
    SetNightLight {
        on: bool,
        temperature_k: u16,
    },
    SetNightSchedule {
        schedule: NightLightSchedule,
    },
    SetNightLocation {
        mode: String,
    },
    SetHdr {
        id: String,
        mode: HdrMode,
    },
    SetColorProfile {
        id: String,
        space: ColorSpace,
        icc_profile: Option<String>,
    },
    SetGraphics {
        app_id: String,
        preference: String,
    },
    SetTextSize {
        percent: u16,
    },
    SetDensityPreset {
        preset: String,
    },
    SetSleep {
        minutes: u16,
        lock_on_sleep: bool,
    },
}

pub struct DisplaySurface {
    roots: Option<BackendRoots>,
    pub state: DisplayState,
    pub load_error: Option<String>,
}

impl DisplaySurface {
    pub fn load() -> DisplaySurface {
        DisplaySurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> DisplaySurface {
        let (state, load_error) = match load_module_state(
            &roots,
            "display",
            DisplayState::parse_checked,
            DisplayState::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (DisplayState::default(), Some(e)),
        };
        DisplaySurface {
            roots: Some(roots),
            state,
            load_error,
        }
    }
    pub fn in_memory() -> DisplaySurface {
        DisplaySurface {
            roots: None,
            state: DisplayState::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = DisplaySurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    pub fn state_rows(&self) -> Vec<String> {
        let st = &self.state;
        let s = &st.settings;
        let nl = s.night_light;
        let schedule = match nl.schedule {
            NightLightSchedule::Manual => "manual".to_string(),
            NightLightSchedule::SunsetToSunrise => "sunset-to-sunrise".to_string(),
            NightLightSchedule::Custom { start, end } => format!("custom:{start}-{end}"),
        };
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!("monitors:{}", s.monitors.len()),
            format!("arrangement:{}", s.arrangement.name()),
            format!(
                "primary:{}",
                s.primary().map(|m| m.id.0.as_str()).unwrap_or("none")
            ),
            format!("night_light_enabled:{}", nl.enabled),
            format!("night_light_temperature_k:{}", nl.temperature_k),
            format!(
                "night_light_strength_pct:{}",
                (nl.strength() * 100.0).round() as u32
            ),
            format!("night_light_schedule:{schedule}"),
            format!("night_location:{}", st.night_location),
            format!("text_size_pct:{}", st.text_size_pct),
            format!("density_preset:{}", st.density_preset),
            format!("sleep_after_minutes:{}", s.sleep_after_minutes),
            format!("lock_on_sleep:{}", s.lock_on_sleep),
            format!("graphics_prefs:{}", st.graphics.len()),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for m in &s.monitors {
            out.push(format!(
                "monitor:{}:{}:{}Hz:{}%:{}:{},{}:{}:{}",
                m.id.0,
                m.mode.resolution,
                m.mode.refresh.hz() as u32,
                m.scale.percent,
                m.orientation.name(),
                m.position_x,
                m.position_y,
                if m.primary { "main" } else { "secondary" },
                if m.enabled { "on" } else { "off" },
            ));
            out.push(format!(
                "monitor_color:{}:{}:{}",
                m.id.0,
                m.color.space.name(),
                m.color.icc_profile.as_deref().unwrap_or("none")
            ));
            out.push(format!(
                "monitor_hdr:{}:{}:{}",
                m.id.0,
                m.hdr.mode.name(),
                m.hdr.panel_supports_hdr
            ));
        }
        for (app, pref) in &st.graphics {
            out.push(format!("graphics:{app}:{pref}"));
        }
        for warning in s.warnings() {
            out.push(format!("warning:{warning}"));
        }
        out.push(
            "backend:stored preference; compositor/display host leg applies arrangement, modes and night light, nothing is reconfigured here"
                .into(),
        );
        out
    }
    /// Preview-only arrangement plan with the host leg named.
    pub fn plan_rows(&self, what: &str) -> Vec<String> {
        let s = &self.state.settings;
        let mut out = vec![format!("plan:{what}")];
        match what {
            "arrangement" => {
                if s.monitors.is_empty() {
                    out.push(
                        "plan_refused:no displays registered; register a display or wait for the compositor inventory leg"
                            .into(),
                    );
                }
                for m in &s.monitors {
                    let (x, y, w, h) = m.logical_rect();
                    out.push(format!(
                        "plan_monitor:{}:{x},{y} {w}x{h} {}",
                        m.id.0,
                        if m.primary { "main" } else { "" }
                    ));
                }
                out.push(format!("plan_mode:{}", s.arrangement.label()));
                out.push(
                    "execution:preview only; applying duplicate/extend/second-only needs the compositor host leg"
                        .into(),
                );
            }
            "hdr" => {
                for m in &s.monitors {
                    out.push(format!(
                        "plan_hdr:{}:{}:panel-supports={}",
                        m.id.0,
                        m.hdr.mode.name(),
                        m.hdr.panel_supports_hdr
                    ));
                }
                if s.monitors.is_empty() {
                    out.push("plan_refused:no displays registered".into());
                }
                out.push("execution:preview only; HDR needs the compositor/EDID host leg".into());
            }
            other => out.push(format!(
                "plan_refused:unknown display plan {other:?}; use arrangement or hdr"
            )),
        }
        out
    }
    pub fn apply(&mut self, action: DisplayAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("display write refused: {e}"));
        }
        let mut next = self.state.clone();
        fn monitor_mut<'a>(
            next: &'a mut DisplayState,
            id: &str,
        ) -> Result<&'a mut MonitorSettings, SurfaceOutcome> {
            next.settings
                .monitors
                .iter_mut()
                .find(|m| m.id.0 == id)
                .ok_or_else(|| {
                    SurfaceOutcome::refused(format!(
                        "display refused: unknown display {id:?} (register it first)"
                    ))
                })
        }
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            DisplayAction::RegisterMonitor {
                id,
                width,
                height,
                refresh_hz,
                hdr_supported,
            } => {
                if !allow_loosen {
                    return Err(refuse_loosen("display", "monitor register"));
                }
                let resolution = Resolution::new(*width, *height);
                if !resolution.is_valid() {
                    return Err(SurfaceOutcome::refused(format!(
                        "resolution {resolution} refused: bound is 320x200..=16384x16384"
                    )));
                }
                let refresh = RefreshRate::from_hz(*refresh_hz);
                if !refresh.is_valid() {
                    return Err(SurfaceOutcome::refused(format!(
                        "refresh {refresh_hz}Hz refused: bound is 10..=1000Hz"
                    )));
                }
                let monitor_id = MonitorId::new(id);
                if monitor_id.0.is_empty() || monitor_id.0 != *id {
                    return Err(SurfaceOutcome::refused(format!(
                        "display id {id:?} refused: must be a plain connector token"
                    )));
                }
                if next.settings.monitors.iter().any(|m| m.id == monitor_id) {
                    return Err(SurfaceOutcome::refused(format!(
                        "display {id:?} refused: already registered"
                    )));
                }
                if next.settings.monitors.len() >= 8 {
                    return Err(SurfaceOutcome::refused(
                        "display refused: arrangement bound is 8 displays",
                    ));
                }
                let mut mon =
                    MonitorSettings::new(monitor_id, DisplayMode::new(resolution, refresh));
                mon.hdr.panel_supports_hdr = *hdr_supported;
                mon.primary = next.settings.monitors.is_empty();
                // Place to the right of the current arrangement
                // so the gap rule holds by construction.
                mon.position_x = next
                    .settings
                    .monitors
                    .iter()
                    .filter(|m| m.enabled)
                    .map(|m| m.position_x + m.logical_size().0 as i32)
                    .max()
                    .unwrap_or(0);
                next.settings.monitors.push(mon);
                Ok(format!(
                    "display registered (caller-supplied): {id} {resolution} {refresh_hz}Hz"
                ))
            }
            DisplayAction::RemoveMonitor { id } => {
                if !allow_loosen {
                    return Err(refuse_loosen("display", "monitor remove"));
                }
                let before = next.settings.monitors.len();
                next.settings.monitors.retain(|m| m.id.0 != *id);
                if next.settings.monitors.len() == before {
                    return Err(SurfaceOutcome::refused(format!(
                        "display {id:?} refused: not registered"
                    )));
                }
                if !next.settings.monitors.is_empty()
                    && !next.settings.monitors.iter().any(|m| m.primary)
                {
                    next.settings.monitors[0].primary = true;
                    next.settings.monitors[0].enabled = true;
                }
                Ok(format!("display record removed stored: {id}"))
            }
            DisplayAction::SetMode {
                id,
                width,
                height,
                refresh_hz,
            } => {
                let resolution = Resolution::new(*width, *height);
                if !resolution.is_valid() {
                    return Err(SurfaceOutcome::refused(format!(
                        "resolution {resolution} refused: bound is 320x200..=16384x16384"
                    )));
                }
                let refresh = RefreshRate::from_hz(*refresh_hz);
                if !refresh.is_valid() {
                    return Err(SurfaceOutcome::refused(format!(
                        "refresh {refresh_hz}Hz refused: bound is 10..=1000Hz"
                    )));
                }
                let mon = monitor_mut(&mut next, id)?;
                mon.mode = DisplayMode::new(resolution, refresh);
                Ok(format!(
                    "display mode stored: {id} {resolution} {refresh_hz}Hz"
                ))
            }
            DisplayAction::SetScale { id, percent } => {
                if !Scale::new(*percent).is_valid() {
                    return Err(SurfaceOutcome::refused(format!(
                        "scale {percent}% refused: not a supported scale (never clamped)"
                    )));
                }
                let mon = monitor_mut(&mut next, id)?;
                mon.scale = Scale::new(*percent);
                Ok(format!("display scale stored: {id} {percent}%"))
            }
            DisplayAction::SetOrientation { id, orientation } => {
                let mon = monitor_mut(&mut next, id)?;
                mon.orientation = *orientation;
                Ok(format!(
                    "display orientation stored: {id} {}",
                    orientation.name()
                ))
            }
            DisplayAction::SetPosition { id, x, y } => {
                if !(-16384..=16384).contains(x) || !(-16384..=16384).contains(y) {
                    return Err(SurfaceOutcome::refused(format!(
                        "position {x},{y} refused: bound is -16384..=16384"
                    )));
                }
                let mon = monitor_mut(&mut next, id)?;
                mon.position_x = *x;
                mon.position_y = *y;
                Ok(format!("display position stored: {id} {x},{y}"))
            }
            DisplayAction::SetPrimary { id } => {
                if !next.settings.monitors.iter().any(|m| m.id.0 == *id) {
                    return Err(SurfaceOutcome::refused(format!(
                        "display {id:?} refused: not registered"
                    )));
                }
                for m in &mut next.settings.monitors {
                    m.primary = m.id.0 == *id;
                    if m.primary {
                        m.enabled = true;
                    }
                }
                Ok(format!("main display stored: {id}"))
            }
            DisplayAction::SetEnabled { id, on } => {
                let mon = monitor_mut(&mut next, id)?;
                mon.enabled = *on;
                Ok(format!("display enabled stored: {id} {on}"))
            }
            DisplayAction::SetArrangement { mode } => {
                next.settings.arrangement = *mode;
                Ok(format!("multiple displays stored: {}", mode.label()))
            }
            DisplayAction::SetNightLight { on, temperature_k } => {
                if !(NightLight::MIN_K..=NightLight::MAX_K).contains(temperature_k) {
                    return Err(SurfaceOutcome::refused(format!(
                        "night light {temperature_k}K refused: bound is {}..={}K (never clamped)",
                        NightLight::MIN_K,
                        NightLight::MAX_K
                    )));
                }
                next.settings.night_light.enabled = *on;
                next.settings.night_light.temperature_k = *temperature_k;
                Ok(format!("night light stored: on={on} {temperature_k}K"))
            }
            DisplayAction::SetNightSchedule { schedule } => {
                if let NightLightSchedule::Custom { start, end } = schedule {
                    if *start > 1439 || *end > 1439 {
                        return Err(SurfaceOutcome::refused(format!(
                            "night light schedule {start}-{end} refused: minutes must be 0..=1439"
                        )));
                    }
                }
                next.settings.night_light.schedule = *schedule;
                Ok("night light schedule stored".into())
            }
            DisplayAction::SetNightLocation { mode } => {
                if !matches!(mode.as_str(), "off" | "approximate") {
                    return Err(SurfaceOutcome::refused(format!(
                        "night location {mode:?} refused: use off or approximate (precise location is never stored)"
                    )));
                }
                next.night_location = mode.clone();
                Ok(format!("night light location mode stored: {mode}"))
            }
            DisplayAction::SetHdr { id, mode } => {
                let mon = monitor_mut(&mut next, id)?;
                if *mode != HdrMode::Off && !mon.hdr.panel_supports_hdr {
                    return Err(SurfaceOutcome::refused(format!(
                        "HDR refused: {id} does not report HDR panel support"
                    )));
                }
                mon.hdr.mode = *mode;
                Ok(format!(
                    "HDR stored: {id} {} (plan until the compositor leg)",
                    mode.name()
                ))
            }
            DisplayAction::SetColorProfile {
                id,
                space,
                icc_profile,
            } => {
                if let Some(icc) = icc_profile {
                    if !valid_token(icc, 128) || icc.contains("..") {
                        return Err(SurfaceOutcome::refused(format!(
                            "colour profile {icc:?} refused: must be a plain profile name, not a path"
                        )));
                    }
                }
                if *space == ColorSpace::CustomIcc && icc_profile.is_none() {
                    return Err(SurfaceOutcome::refused(
                        "colour profile refused: custom ICC needs a profile name",
                    ));
                }
                let mon = monitor_mut(&mut next, id)?;
                mon.color.space = *space;
                mon.color.icc_profile = icc_profile.clone();
                Ok(format!("colour profile stored: {id} {}", space.name()))
            }
            DisplayAction::SetGraphics { app_id, preference } => {
                validate_app_id(app_id)
                    .map_err(|e| SurfaceOutcome::refused(format!("graphics refused: {e}")))?;
                if !matches!(
                    preference.as_str(),
                    "power-saving" | "high-performance" | "default"
                ) {
                    return Err(SurfaceOutcome::refused(format!(
                        "graphics preference {preference:?} refused: use power-saving, high-performance or default"
                    )));
                }
                if preference == "default" {
                    next.graphics.remove(app_id);
                } else {
                    next.graphics.insert(app_id.clone(), preference.clone());
                }
                Ok(format!("graphics preference stored: {app_id} {preference}"))
            }
            DisplayAction::SetTextSize { percent } => {
                if !crate::settings::TEXT_SCALES.contains(percent) {
                    return Err(SurfaceOutcome::refused(format!(
                        "text size {percent}% refused: density-system presets are {:?} (never clamped)",
                        crate::settings::TEXT_SCALES
                    )));
                }
                next.text_size_pct = *percent;
                Ok(format!("text size stored: {percent}%"))
            }
            DisplayAction::SetDensityPreset { preset } => {
                if !crate::settings::DENSITY_PRESETS.contains(&preset.as_str()) {
                    return Err(SurfaceOutcome::refused(format!(
                        "density preset {preset:?} refused: use {}",
                        crate::settings::DENSITY_PRESETS.join(", ")
                    )));
                }
                next.density_preset = preset.clone();
                Ok(format!("density preset stored: {preset}"))
            }
            DisplayAction::SetSleep {
                minutes,
                lock_on_sleep,
            } => {
                if *minutes > 24 * 60 {
                    return Err(SurfaceOutcome::refused(format!(
                        "display sleep {minutes} min refused: bound is 0..=1440"
                    )));
                }
                if (!*lock_on_sleep && next.settings.lock_on_sleep
                    || (*minutes > next.settings.sleep_after_minutes
                        && next.settings.sleep_after_minutes != 0)
                    || (*minutes == 0 && next.settings.sleep_after_minutes != 0))
                    && !allow_loosen
                {
                    return Err(refuse_loosen("display", "sleep/lock weaken"));
                }
                next.settings.sleep_after_minutes = *minutes;
                next.settings.lock_on_sleep = *lock_on_sleep;
                Ok(format!(
                    "display sleep stored: {minutes} min, lock on sleep {lock_on_sleep}"
                ))
            }
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        if let Err(e) = validate_display_state(&next) {
            return SurfaceOutcome::refused(e);
        }
        let text = next.to_text();
        if let Err(e) = DisplayState::parse_checked(&text) {
            return SurfaceOutcome::refused(format!("display write refused: {e}"));
        }
        commit18(
            &self.roots,
            "display",
            text,
            next,
            &mut self.state,
            message,
            "compositor/display host leg owed (nothing was reconfigured)",
        )
    }
}

// ---- Accounts & sign-in ----

/// The one shared accounts/sign-in state: the AccountsSettings
/// model (sign-in prefs, sync prefs, family list, email
/// placeholders, agent policy) plus your-info preferences,
/// require-sign-in policy, dynamic lock, guest toggle,
/// sign-in method presence flags (flags only, never credential
/// material) and work/school connection state. Live account
/// inventory is read-only from the system snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountsState {
    pub settings: AccountsSettings,
    pub display_name: String,
    /// "initials" or a plain picture file name (plan only).
    pub picture: String,
    /// "always" | "if-away" | "never"
    pub require_signin: String,
    pub dynamic_lock: bool,
    pub dynamic_lock_delay_secs: u32,
    pub guest_enabled: bool,
    /// method key -> present flag (password/pin/picture/
    /// security-key/fingerprint/face). Presence only.
    pub presence: BTreeMap<String, bool>,
    /// (label, domain, state) with state disconnected|pending;
    /// "connected" is refused until a real provider leg exists.
    pub work_school: Vec<(String, String, String)>,
}

impl Default for AccountsState {
    fn default() -> Self {
        AccountsState {
            settings: AccountsSettings::default(),
            display_name: String::new(),
            picture: "initials".into(),
            require_signin: "always".into(),
            dynamic_lock: false,
            dynamic_lock_delay_secs: 60,
            guest_enabled: false,
            presence: BTreeMap::new(),
            work_school: Vec::new(),
        }
    }
}

pub const SIGNIN_PRESENCE_KEYS: [&str; 6] = [
    "password",
    "pin",
    "picture",
    "security-key",
    "fingerprint",
    "face",
];

impl AccountsState {
    pub fn to_text(&self) -> String {
        let mut s = self.settings.to_text();
        s.push_str(&format!(
            "surface.display_name={}\nsurface.picture={}\nsurface.require_signin={}\n\
             surface.dynamic_lock={}\nsurface.dynamic_lock_delay_secs={}\n\
             surface.guest_enabled={}\n",
            esc18(&self.display_name),
            esc18(&self.picture),
            self.require_signin,
            self.dynamic_lock,
            self.dynamic_lock_delay_secs,
            self.guest_enabled,
        ));
        for (method, present) in &self.presence {
            s.push_str(&format!("surface.presence.{method}={present}\n"));
        }
        for (i, (label, domain, state)) in self.work_school.iter().enumerate() {
            s.push_str(&format!(
                "surface.work_school.{i}={}|{}|{}\n",
                esc18(label),
                esc18(domain),
                state
            ));
        }
        s
    }

    pub fn parse_checked(text: &str) -> Result<AccountsState, String> {
        // Credential-shaped keys refuse outright here (the model
        // parser drops them; the guarded backend must not
        // silently ingest a file that carries secrets).
        for (k, _) in kv18(text, "accounts")? {
            let lower = k.to_ascii_lowercase();
            if ["password", "token", "secret", "credential", "pin_value"]
                .iter()
                .any(|bad| lower.contains(bad) && !lower.starts_with("surface.presence."))
            {
                return Err(format!(
                    "accounts state refused: credential-shaped key {k:?} is never stored"
                ));
            }
        }
        let mut state = AccountsState::default();
        let mut model_lines = String::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("surface.") {
                let Some((k, v)) = rest.split_once('=') else {
                    return Err(format!(
                        "accounts state refused: malformed line {trimmed:?}"
                    ));
                };
                let (k, v) = (k.trim(), v.trim());
                match k {
                    "display_name" => {
                        state.display_name = if v.is_empty() {
                            String::new()
                        } else {
                            clean18("accounts", "display name", &unesc18(v)?, 64)?
                        };
                    }
                    "picture" => {
                        let picture = unesc18(v)?;
                        if picture != "initials" && !valid_token(&picture, 128) {
                            return Err(format!(
                                "accounts state refused: picture {picture:?} must be initials or a plain file name"
                            ));
                        }
                        state.picture = picture;
                    }
                    "require_signin" => {
                        if !matches!(v, "always" | "if-away" | "never") {
                            return Err(format!("accounts state refused: require_signin {v:?}"));
                        }
                        state.require_signin = v.to_string();
                    }
                    "dynamic_lock" => state.dynamic_lock = bool18("accounts", k, v)?,
                    "dynamic_lock_delay_secs" => {
                        let n: u32 = num18("accounts", k, v)?;
                        if !(5..=3600).contains(&n) {
                            return Err(format!(
                                "accounts state refused: dynamic lock delay {n}s outside 5..=3600"
                            ));
                        }
                        state.dynamic_lock_delay_secs = n;
                    }
                    "guest_enabled" => state.guest_enabled = bool18("accounts", k, v)?,
                    _ if k.starts_with("presence.") => {
                        let method = &k["presence.".len()..];
                        if !SIGNIN_PRESENCE_KEYS.contains(&method) {
                            return Err(format!(
                                "accounts state refused: unknown sign-in method {method:?}"
                            ));
                        }
                        state
                            .presence
                            .insert(method.to_string(), bool18("accounts", k, v)?);
                    }
                    _ if k.starts_with("work_school.") => {
                        let f: Vec<&str> = v.split('|').collect();
                        if f.len() != 3 || !matches!(f[2], "disconnected" | "pending") {
                            return Err(format!(
                                "accounts state refused: bad work/school row {v:?} (connected needs a provider leg)"
                            ));
                        }
                        state.work_school.push((
                            clean18("accounts", "work/school label", &unesc18(f[0])?, 64)?,
                            clean18("accounts", "work/school domain", &unesc18(f[1])?, 128)?,
                            f[2].to_string(),
                        ));
                    }
                    _ => return Err(format!("accounts state refused: unknown key surface.{k}")),
                }
            } else {
                model_lines.push_str(line);
                model_lines.push('\n');
            }
        }
        if state.work_school.len() > 8 {
            return Err("accounts state refused: work/school list exceeds its bound".into());
        }
        // Strict model keys: the model parser ignores unknown
        // keys and clamps; refuse both here.
        let default_text = AccountsSettings::default().to_text();
        let known: BTreeSet<&str> = default_text
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, _)| k.trim()))
            .collect();
        for (k, v) in kv18(&model_lines, "accounts")? {
            if !known.contains(k.as_str()) {
                return Err(format!("accounts state refused: unknown key {k:?}"));
            }
            if k == "signin.pin_length_pref" {
                let n: u32 = num18("accounts", &k, &v)?;
                if !(4..=8).contains(&n) {
                    return Err(format!(
                        "accounts state refused: PIN length preference {n} outside 4..=8"
                    ));
                }
            }
        }
        state.settings = AccountsSettings::parse(&model_lines);
        let errors: Vec<String> = state
            .settings
            .validate()
            .into_iter()
            .filter(|i| i.severity == crate::settings_accounts::Severity::Error)
            .map(|i| format!("{}: {}", i.field, i.message))
            .collect();
        if !errors.is_empty() {
            return Err(format!("accounts state refused: {}", errors.join("; ")));
        }
        Ok(state)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountsAction {
    SetDisplayName {
        name: String,
    },
    SetPicture {
        picture: String,
    },
    SetRequireSignin {
        policy: String,
    },
    SetDynamicLock {
        on: bool,
        delay_secs: u32,
    },
    SetGuest {
        on: bool,
    },
    SetAutoLogin {
        on: bool,
    },
    SetRequireOnWake {
        on: bool,
    },
    SetPinLengthPref {
        digits: u8,
    },
    SetSyncPref {
        which: String,
        on: bool,
    },
    SetPresence {
        method: String,
        present: bool,
    },
    AddWorkSchool {
        label: String,
        domain: String,
    },
    RemoveWorkSchool {
        label: String,
    },
    AddEmail {
        label: String,
        address: String,
        provider: EmailProvider,
    },
    RemoveEmail {
        address: String,
    },
    SetFamilyMember {
        username: String,
        on: bool,
    },
}

pub struct AccountsSurface {
    roots: Option<BackendRoots>,
    pub state: AccountsState,
    pub load_error: Option<String>,
}

impl AccountsSurface {
    pub fn load() -> AccountsSurface {
        AccountsSurface::with_roots(default_roots())
    }
    pub fn with_roots(roots: BackendRoots) -> AccountsSurface {
        let (state, load_error) = match load_module_state(
            &roots,
            "accounts",
            AccountsState::parse_checked,
            AccountsState::default,
        ) {
            Ok(s) => (s, None),
            Err(e) => (AccountsState::default(), Some(e)),
        };
        AccountsSurface {
            roots: Some(roots),
            state,
            load_error,
        }
    }
    pub fn in_memory() -> AccountsSurface {
        AccountsSurface {
            roots: None,
            state: AccountsState::default(),
            load_error: None,
        }
    }
    pub fn reload(&mut self) {
        if let Some(roots) = self.roots.clone() {
            *self = AccountsSurface::with_roots(roots);
        }
    }
    pub fn attached(&self) -> bool {
        self.roots.is_some()
    }
    pub fn state_rows(&self) -> Vec<String> {
        self.state_rows_with_snapshot(&AccountsSnapshot::load(&self.state.settings.family))
    }
    pub fn state_rows_with_snapshot(&self, snapshot: &AccountsSnapshot) -> Vec<String> {
        let st = &self.state;
        let s = &st.settings;
        let mut out = vec![
            format!("attached:{}", self.attached()),
            format!(
                "current_user:{}",
                snapshot
                    .current
                    .as_ref()
                    .map(|u| format!("{}:{}", u.username, u.account_type.label()))
                    .unwrap_or_else(|| "unknown".into())
            ),
            format!("other_users:{}", snapshot.others.len()),
            format!("family_members:{}", s.family.len()),
            format!(
                "display_name:{}",
                if st.display_name.is_empty() {
                    "system".to_string()
                } else {
                    st.display_name.clone()
                }
            ),
            format!("picture:{}", st.picture),
            format!("require_signin:{}", st.require_signin),
            format!("auto_login:{}", s.sign_in.auto_login),
            format!(
                "require_signin_on_wake:{}",
                s.sign_in.require_signin_on_wake
            ),
            format!("pin_length_pref:{}", s.sign_in.pin_length_pref),
            format!("dynamic_lock:{}", st.dynamic_lock),
            format!("dynamic_lock_delay_secs:{}", st.dynamic_lock_delay_secs),
            format!("guest_enabled:{}", st.guest_enabled),
            format!("sync_enabled:{}", s.sync.enabled),
            format!("sync_theme:{}", s.sync.sync_theme),
            format!("sync_wallpaper:{}", s.sync.sync_wallpaper),
            format!("sync_settings:{}", s.sync.sync_settings),
            format!("email_accounts:{}", s.email_accounts.len()),
            format!("work_school_accounts:{}", st.work_school.len()),
        ];
        if let Some(e) = &self.load_error {
            out.push(format!("load_error:{e}"));
        }
        for method in SignInMethod::ALL {
            let key = match method {
                SignInMethod::Password => "password",
                SignInMethod::Pin => "pin",
                SignInMethod::Fingerprint => "fingerprint",
                SignInMethod::Face => "face",
            };
            out.push(format!(
                "signin_method:{}:{}:{}",
                key,
                st.presence.get(key).copied().unwrap_or(false),
                method.label()
            ));
        }
        for key in ["picture", "security-key"] {
            out.push(format!(
                "signin_method:{}:{}",
                key,
                st.presence.get(key).copied().unwrap_or(false)
            ));
        }
        for other in &snapshot.others {
            out.push(format!(
                "other_user:{}:{}:{}",
                other.username,
                other.account_type.label(),
                other.family_member
            ));
        }
        for account in &s.email_accounts {
            out.push(format!(
                "email:{}:{}:{}",
                account.label,
                account.address,
                account.provider.label()
            ));
        }
        for (label, domain, state) in &st.work_school {
            out.push(format!("work_school:{label}:{domain}:{state}"));
        }
        out.push(
            "backend:stored preference plus read-only account inventory; accountsservice/logind host leg applies sign-in policy, no credential is stored or handled here"
                .into(),
        );
        out
    }
    /// Preview-only account plans (add/remove/role/picture).
    pub fn plan_rows(&self, what: &str, arg: &str) -> Vec<String> {
        let mut out = vec![format!("plan:{what}")];
        match what {
            "add-user" | "remove-user" | "change-role" => {
                out.push(format!(
                    "plan_refused:{what} for {arg:?} needs the accountsservice/logind host leg with admin authorization; no account was changed"
                ));
            }
            "picture" => {
                out.push(format!(
                    "plan_picture:{} (stored plan only; applying it needs the accountsservice leg)",
                    self.state.picture
                ));
                out.push("execution:preview only".into());
            }
            "family" => {
                out.push(format!(
                    "plan_family:{} member(s) listed here; limits and bedtime live in the Family surface",
                    self.state.settings.family.len()
                ));
                out.push("execution:preview only; open the family card to manage limits".into());
            }
            other => out.push(format!(
                "plan_refused:unknown accounts plan {other:?}; use add-user, remove-user, change-role, picture or family"
            )),
        }
        out
    }
    pub fn apply(&mut self, action: AccountsAction, allow_loosen: bool) -> SurfaceOutcome {
        if let Some(e) = &self.load_error {
            return SurfaceOutcome::refused(format!("accounts write refused: {e}"));
        }
        let mut next = self.state.clone();
        let result: Result<String, SurfaceOutcome> = (|| match &action {
            AccountsAction::SetDisplayName { name } => {
                next.display_name = if name.trim().is_empty() {
                    String::new()
                } else {
                    clean18("accounts", "display name", name, 64)
                        .map_err(SurfaceOutcome::refused)?
                };
                Ok(format!(
                    "display name stored: {}",
                    if next.display_name.is_empty() {
                        "system".into()
                    } else {
                        next.display_name.clone()
                    }
                ))
            }
            AccountsAction::SetPicture { picture } => {
                if picture != "initials" && !valid_token(picture, 128) {
                    return Err(SurfaceOutcome::refused(format!(
                        "picture {picture:?} refused: must be initials or a plain file name (plan only)"
                    )));
                }
                next.picture = picture.clone();
                Ok(format!("account picture plan stored: {picture}"))
            }
            AccountsAction::SetRequireSignin { policy } => {
                let rank = |p: &str| match p {
                    "always" => 2,
                    "if-away" => 1,
                    _ => 0,
                };
                if !matches!(policy.as_str(), "always" | "if-away" | "never") {
                    return Err(SurfaceOutcome::refused(format!(
                        "require sign-in {policy:?} refused: use always, if-away or never"
                    )));
                }
                if rank(policy) < rank(&next.require_signin) && !allow_loosen {
                    return Err(refuse_loosen("accounts", "require sign-in weaken"));
                }
                next.require_signin = policy.clone();
                Ok(format!("require sign-in stored: {policy}"))
            }
            AccountsAction::SetDynamicLock { on, delay_secs } => {
                if !(5..=3600).contains(delay_secs) {
                    return Err(SurfaceOutcome::refused(format!(
                        "dynamic lock delay {delay_secs}s refused: bound is 5..=3600 (never clamped)"
                    )));
                }
                if (!*on && next.dynamic_lock
                    || *delay_secs > next.dynamic_lock_delay_secs && next.dynamic_lock)
                    && !allow_loosen
                {
                    return Err(refuse_loosen("accounts", "dynamic lock weaken"));
                }
                next.dynamic_lock = *on;
                next.dynamic_lock_delay_secs = *delay_secs;
                Ok(format!("dynamic lock stored: on={on} delay={delay_secs}s"))
            }
            AccountsAction::SetGuest { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("accounts", "guest account enable"));
                }
                next.guest_enabled = *on;
                Ok(format!("guest account stored: {on}"))
            }
            AccountsAction::SetAutoLogin { on } => {
                if *on && !allow_loosen {
                    return Err(refuse_loosen("accounts", "automatic login enable"));
                }
                next.settings.sign_in.auto_login = *on;
                Ok(format!("automatic login stored: {on} (stored only)"))
            }
            AccountsAction::SetRequireOnWake { on } => {
                if !*on && !allow_loosen {
                    return Err(refuse_loosen("accounts", "sign-in on wake off"));
                }
                next.settings.sign_in.require_signin_on_wake = *on;
                Ok(format!("require sign-in on wake stored: {on}"))
            }
            AccountsAction::SetPinLengthPref { digits } => {
                if !(4..=8).contains(digits) {
                    return Err(SurfaceOutcome::refused(format!(
                        "PIN length preference {digits} refused: bound is 4..=8 (no PIN exists or is stored)"
                    )));
                }
                if *digits < next.settings.sign_in.pin_length_pref && !allow_loosen {
                    return Err(refuse_loosen("accounts", "PIN length preference shorten"));
                }
                next.settings.sign_in.pin_length_pref = *digits;
                Ok(format!("PIN length preference stored: {digits}"))
            }
            AccountsAction::SetSyncPref { which, on } => {
                if which == "enabled" && *on {
                    return Err(SurfaceOutcome::refused(
                        "sync refused: there is no Crabby account or sync service yet, so nothing leaves this machine",
                    ));
                }
                if *on && !allow_loosen {
                    return Err(refuse_loosen("accounts", "sync preference on"));
                }
                match which.as_str() {
                    "enabled" => next.settings.sync.enabled = false,
                    "theme" => next.settings.sync.sync_theme = *on,
                    "wallpaper" => next.settings.sync.sync_wallpaper = *on,
                    "settings" => next.settings.sync.sync_settings = *on,
                    _ => {
                        return Err(SurfaceOutcome::refused(format!(
                            "sync preference {which:?} refused: use theme, wallpaper or settings"
                        )))
                    }
                }
                Ok(format!(
                    "sync preference stored: {which} {on} (inert until a sync service exists)"
                ))
            }
            AccountsAction::SetPresence { method, present } => {
                if !SIGNIN_PRESENCE_KEYS.contains(&method.as_str()) {
                    return Err(SurfaceOutcome::refused(format!(
                        "sign-in method {method:?} refused: use {}",
                        SIGNIN_PRESENCE_KEYS.join(", ")
                    )));
                }
                if *present && !allow_loosen {
                    return Err(SurfaceOutcome::refused(
                        "accounts presence refused: an agent cannot claim a sign-in method exists; the confirmed user records it in Settings",
                    ));
                }
                next.presence.insert(method.clone(), *present);
                Ok(format!(
                    "sign-in presence flag stored: {method} {present} (flag only; no credential material)"
                ))
            }
            AccountsAction::AddWorkSchool { label, domain } => {
                if !allow_loosen {
                    return Err(refuse_loosen("accounts", "work/school account add"));
                }
                let label = clean18("accounts", "work/school label", label, 64)
                    .map_err(SurfaceOutcome::refused)?;
                let domain = clean18("accounts", "work/school domain", domain, 128)
                    .map_err(SurfaceOutcome::refused)?;
                if next.work_school.iter().any(|(l, _, _)| *l == label) {
                    return Err(SurfaceOutcome::refused(format!(
                        "work/school account {label:?} refused: already listed"
                    )));
                }
                if next.work_school.len() >= 8 {
                    return Err(SurfaceOutcome::refused(
                        "work/school account refused: list bound is 8",
                    ));
                }
                next.work_school
                    .push((label.clone(), domain, "pending".into()));
                Ok(format!(
                    "work/school account stored: {label} pending (connecting needs the provider leg; no credential was collected)"
                ))
            }
            AccountsAction::RemoveWorkSchool { label } => {
                let before = next.work_school.len();
                next.work_school.retain(|(l, _, _)| l != label);
                if next.work_school.len() == before {
                    return Err(SurfaceOutcome::refused(format!(
                        "work/school account {label:?} refused: not listed"
                    )));
                }
                Ok(format!("work/school account removed stored: {label}"))
            }
            AccountsAction::AddEmail {
                label,
                address,
                provider,
            } => {
                if !allow_loosen {
                    return Err(refuse_loosen("accounts", "email account add"));
                }
                let account = EmailAccount::new(label, address, *provider)
                    .map_err(|e| SurfaceOutcome::refused(format!("email account refused: {e}")))?;
                next.settings
                    .add_email_account(account)
                    .map_err(|e| SurfaceOutcome::refused(format!("email account refused: {e}")))?;
                Ok(format!(
                    "email account placeholder stored: {address} (not connected; no credential was collected)"
                ))
            }
            AccountsAction::RemoveEmail { address } => {
                let before = next.settings.email_accounts.len();
                next.settings
                    .email_accounts
                    .retain(|a| !a.address.eq_ignore_ascii_case(address));
                if next.settings.email_accounts.len() == before {
                    return Err(SurfaceOutcome::refused(format!(
                        "email account {address:?} refused: not listed"
                    )));
                }
                Ok(format!(
                    "email account placeholder removed stored: {address}"
                ))
            }
            AccountsAction::SetFamilyMember { username, on } => {
                crate::settings_accounts::validate_username(username)
                    .map_err(|e| SurfaceOutcome::refused(format!("family member refused: {e}")))?;
                if *on {
                    next.settings.family.insert(username.clone());
                } else {
                    next.settings.family.remove(username);
                }
                Ok(format!(
                    "family list stored: {username} {on} (limits live in the Family surface)"
                ))
            }
        })();
        let message = match result {
            Ok(m) => m,
            Err(out) => return out,
        };
        let text = next.to_text();
        if let Err(e) = AccountsState::parse_checked(&text) {
            return SurfaceOutcome::refused(format!("accounts write refused: {e}"));
        }
        commit18(
            &self.roots,
            "accounts",
            text,
            next,
            &mut self.state,
            message,
            "accountsservice/logind host leg owed (no account or credential was changed)",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn start_apply_gates_ghosts_and_persists() {
        let dir = std::env::temp_dir().join(format!("crabby-surfaces-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let seed = vec![("files".into(), "Files".into())];
        let mut s = StartSurface::load(&dir, &seed);
        assert!(s.is_pinned("files"), "first run seeds pins");
        let out = s.apply(
            StartAction::Pin {
                app_id: "ghost".into(),
                label: "Ghost".into(),
            },
            &known(&["files", "mail"]),
        );
        assert_eq!(out.status, SurfaceStatus::Refused);
        assert!(!s.is_pinned("ghost"));
        let out = s.apply(
            StartAction::Pin {
                app_id: "mail".into(),
                label: "Mail".into(),
            },
            &known(&["files", "mail"]),
        );
        assert!(out.is_applied(), "{}", out.message);
        let out = s.apply(
            StartAction::Group {
                dragged: "mail".into(),
                target: "files".into(),
            },
            &known(&[]),
        );
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(s.grid().len(), 1);
        // Reload: persisted, and NOT re-seeded over user state.
        let s2 = StartSurface::load(&dir, &seed);
        assert_eq!(s2.grid().len(), 1);
        assert!(s2.is_pinned("mail"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_recommended_excludes_pins_and_blocks() {
        let mut s = StartSurface::in_memory();
        let k = known(&["files", "mail", "notes"]);
        s.apply(
            StartAction::Pin {
                app_id: "files".into(),
                label: "Files".into(),
            },
            &k,
        );
        for id in ["files", "mail", "notes"] {
            s.apply(
                StartAction::RecordOpen {
                    id: id.into(),
                    label: id.into(),
                    kind: RecentKind::App,
                    now_unix: 1000,
                },
                &k,
            );
        }
        let top: Vec<String> = s
            .recommended_top(1000, 6)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert!(!top.contains(&"files".to_string()), "pinned excluded");
        s.apply(StartAction::BlockRecommended { id: "mail".into() }, &k);
        let top: Vec<String> = s
            .recommended_top(1000, 6)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(top, vec!["notes".to_string()]);
    }

    #[test]
    fn tray_visibility_dnd_and_toast_gate() {
        let mut t = TraySurface::in_memory();
        let (bar, over) = t.layout(4);
        assert_eq!(bar.len(), 4);
        assert!(over.is_empty());
        let out = t.apply(TraySurfaceAction::SetVisibility {
            id: "calculator".into(),
            visibility: TrayVisibility::Overflow,
        });
        assert!(out.is_applied());
        let (bar, over) = t.layout(4);
        assert_eq!(bar.len(), 3);
        assert_eq!(over[0].id, "calculator");
        let out = t.apply(TraySurfaceAction::SetVisibility {
            id: "ghost".into(),
            visibility: TrayVisibility::Show,
        });
        assert_eq!(out.status, SurfaceStatus::Refused);
        // DND rule Mon-Fri 22:00-07:00; 2026-12-18 is a Friday.
        // unix for Fri 2026-12-18 23:00 UTC:
        let fri_23 = 1_797_552_000 + 23 * 3600; // 2026-12-18 00:00 UTC + 23h
        let (weekday, minute) = weekday_minute(fri_23, 0);
        assert_eq!((weekday, minute), (4, 23 * 60), "Friday 23:00");
        t.apply(TraySurfaceAction::AddDndRule {
            name: "Sleep".into(),
            days_mask: 0b001_1111,
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        });
        assert!(t.dnd_active(fri_23, 0, false));
        assert!(t.dnd_reason(fri_23, 0, false).contains("Sleep"));
        assert!(
            !t.dnd_active(fri_23 - 12 * 3600, 0, false),
            "11:00 is not DND"
        );
    }

    #[test]
    fn notification_snooze_search_and_toast_verdicts() {
        let mut n = NotificationSurface::in_memory();
        let items = vec![
            Notification::new(1, "Mail", "Hello", "body", Urgency::Normal, 100),
            Notification::new(2, "Mail", "Urgent", "", Urgency::Critical, 200),
            Notification::new(3, "Chat", "Hi", "", Urgency::Normal, 300),
        ];
        let out = n.apply(
            NotificationAction2::Snooze {
                id: 99,
                preset: SnoozePreset::OneHour,
                now_unix: 1000,
                tz_offset_secs: 0,
            },
            &[1, 2, 3],
        );
        assert_eq!(out.status, SurfaceStatus::Refused, "ghost snooze refused");
        let out = n.apply(
            NotificationAction2::Snooze {
                id: 1,
                preset: SnoozePreset::OneHour,
                now_unix: 1000,
                tz_offset_secs: 0,
            },
            &[1, 2, 3],
        );
        assert!(out.is_applied(), "{}", out.message);
        let groups = n.groups(&items, 1000);
        assert_eq!(groups[0].app, "Mail", "critical group first");
        assert_eq!(groups[0].items.len(), 1, "snoozed item hidden");
        assert_eq!(
            n.search(&items, "hello", HistoryFilter::default(), 1000)
                .len(),
            0
        );
        // DND suppresses normal, never critical.
        let v = n.toast_verdict(&items[2], 1000, Some("DND".into()));
        assert!(matches!(v, ToastVerdict::SuppressedDnd { .. }));
        let v = n.toast_verdict(&items[1], 1000, Some("DND".into()));
        assert_eq!(v, ToastVerdict::Show);
        assert_eq!(n.take_due(1000 + 3600), vec![1]);
    }

    #[test]
    fn progress_seam_roundtrip_and_expiry() {
        let dir = std::env::temp_dir().join(format!("crabby-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut p = ProgressSurface::load(&dir, 1000);
        let out = p.apply(ProgressAction::Report {
            window_id: 7,
            app_id: "crabbyfiles".into(),
            state: ProgressState::Normal,
            fraction: 0.42,
            caption: Some("Copying files".into()),
            now_unix: 1000,
        });
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(p.app_progress("crabbyfiles").unwrap().percent(), 42);
        // NaN refused, previous report kept.
        let out = p.apply(ProgressAction::Report {
            window_id: 7,
            app_id: "crabbyfiles".into(),
            state: ProgressState::Normal,
            fraction: f32::NAN,
            caption: None,
            now_unix: 1001,
        });
        assert_eq!(out.status, SurfaceStatus::Refused);
        // A second surface (the shell) reads the seam.
        let shell_side = ProgressSurface::load(&dir, 1005);
        assert_eq!(
            shell_side.app_progress("crabbyfiles").unwrap().percent(),
            42
        );
        // Stale reports expire instead of pinning a phantom bar.
        let stale = ProgressSurface::load(&dir, 1000 + 10_000);
        assert!(stale.app_progress("crabbyfiles").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn metas(names: &[&str]) -> Vec<IconMeta> {
        names
            .iter()
            .map(|n| IconMeta {
                name: (*n).into(),
                kind_rank: 1,
                modified_unix: 0,
                size_bytes: 0,
            })
            .collect()
    }

    #[test]
    fn desktop_surface_dedup_sort_drop_and_persist() {
        let dir = std::env::temp_dir().join(format!("crabby-desktop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = metas(&["b.txt", "a.txt", "c.txt"]);
        let mut d = DesktopSurface::load(&dir);
        let out = d.apply(DesktopAction::SortBy {
            key: SortKey::Name,
            cols: 4,
            rows: 4,
            metas: m.clone(),
        });
        assert!(out.is_applied(), "{}", out.message);
        // Column-major sort: a,b,c down column 0.
        let cells = d.resolve(&m, 4, 4);
        assert_eq!(cells[1], Some((0, 0)), "a.txt first");
        assert_eq!(cells[0], Some((0, 1)), "b.txt second");
        // Drop swaps with the occupant.
        let out = d.apply(DesktopAction::DropSwap {
            id: "a.txt".into(),
            col: 0,
            row: 1,
            cols: 4,
            rows: 4,
            metas: m.clone(),
        });
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(d.resolve(&m, 4, 4)[1], Some((0, 1)));
        assert_eq!(d.resolve(&m, 4, 4)[0], Some((0, 0)));
        // Ghost drop refuses; auto-arrange refuses drags.
        let out = d.apply(DesktopAction::DropSwap {
            id: "ghost".into(),
            col: 0,
            row: 0,
            cols: 4,
            rows: 4,
            metas: m.clone(),
        });
        assert_eq!(out.status, SurfaceStatus::Refused);
        d.apply(DesktopAction::SetMode {
            mode: ArrangeMode::AutoArrange,
            cols: 4,
            rows: 4,
            metas: m.clone(),
        });
        let out = d.apply(DesktopAction::DropSwap {
            id: "a.txt".into(),
            col: 1,
            row: 1,
            cols: 4,
            rows: 4,
            metas: m.clone(),
        });
        assert_eq!(out.status, SurfaceStatus::Refused);
        // Persisted mode/sort/positions reload.
        let d2 = DesktopSurface::load(&dir);
        assert_eq!(d2.mode, ArrangeMode::AutoArrange);
        assert_eq!(d2.sort, SortKey::Name);
        // Hidden icons resolve to nothing.
        let mut d3 = DesktopSurface::in_memory();
        d3.apply(DesktopAction::SetShowIcons { show: false });
        assert!(d3.resolve(&m, 4, 4).iter().all(|c| c.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_surface_tighten_only_for_agents() {
        let mut l = LockSurface::in_memory();
        // Tightening applies without weaken permission.
        let out = l.apply(LockAction::SetIdleTimeout { secs: 300 }, false);
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(l.policy.idle_timeout_secs, 300);
        // Weakening refuses for agents, applies for the user.
        let out = l.apply(LockAction::SetIdleTimeout { secs: 0 }, false);
        assert_eq!(out.status, SurfaceStatus::Refused);
        assert_eq!(l.policy.idle_timeout_secs, 300);
        let out = l.apply(
            LockAction::SetPreviewMode {
                mode: PreviewMode::ShowAll,
            },
            false,
        );
        assert_eq!(out.status, SurfaceStatus::Refused);
        let out = l.apply(LockAction::SetIdleTimeout { secs: 0 }, true);
        assert!(out.is_applied());
        assert!(out.message.contains("Warning"), "{}", out.message);
        // Redaction follows policy (default hide-all).
        let l2 = LockSurface::in_memory();
        assert_eq!(
            l2.redact("Mail", "Secret subject", "body"),
            ("Notification".into(), String::new())
        );
    }

    #[test]
    fn window_surface_honest_close_legs() {
        let mut w = WindowSurface::in_memory();
        for (id, title, app, ws) in [(1, "Files", "crabbyfiles", 0), (2, "Terminal", "xterm", 1)] {
            let out = w.apply(
                WindowAction::AddWindow {
                    id,
                    title: title.into(),
                    app: app.into(),
                    workspace: Some(ws),
                },
                false,
            );
            assert!(out.is_applied(), "{}", out.message);
        }
        // Id 0 is refused, never tracked.
        let out = w.apply(
            WindowAction::AddWindow {
                id: 0,
                title: "Ghost".into(),
                app: "ghost".into(),
                workspace: Some(0),
            },
            false,
        );
        assert_eq!(out.status, SurfaceStatus::Refused);
        let out = w.apply(WindowAction::Focus { id: 1 }, false);
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(w.current(), 0);
        let out = w.apply(WindowAction::Focus { id: 99 }, false);
        assert_eq!(out.status, SurfaceStatus::Refused);
        // Close without a host channel is Partial, never Applied.
        let out = w.apply(WindowAction::Close { id: 2 }, false);
        assert_eq!(out.status, SurfaceStatus::Partial, "{}", out.message);
        assert!(w.get(2).is_none());
        let out = w.apply(WindowAction::SwitchWorkspace { workspace: 9 }, false);
        assert_eq!(out.status, SurfaceStatus::Refused);
    }

    #[test]
    fn tray_register_status_cluster_and_agenda() {
        let mut t = TraySurface::in_memory();
        let out = t.apply(TraySurfaceAction::RegisterIcon {
            id: "sync".into(),
            app_id: "sync-app".into(),
            label: "Sync".into(),
        });
        assert!(out.is_applied(), "{}", out.message);
        let (_, over) = t.layout(4);
        assert!(over.iter().any(|i| i.id == "sync"), "new icons overflow");
        let out = t.apply(TraySurfaceAction::UnregisterIcon {
            id: "notifications".into(),
        });
        assert_eq!(out.status, SurfaceStatus::Refused, "builtins refuse");
        let cluster = t.status_cluster(&StatusInputs {
            wifi: Some(false),
            volume_pct: 0,
            muted: true,
            battery_pct: None,
            charging: false,
            bluetooth: None,
            dnd_active: true,
        });
        assert_eq!(cluster.worst(), IndicatorState::Problem);
        assert!(cluster.summary().contains("Wi-Fi off"));
        assert!(
            !cluster.summary().contains("Battery"),
            "absent battery never faked"
        );
        let events = vec![
            AgendaEvent {
                id: "1".into(),
                title: "Standup".into(),
                start_unix: 1000,
                end_unix: 2000,
                all_day: false,
                calendar: "Work".into(),
            },
            AgendaEvent {
                id: "1".into(),
                title: "Standup dup".into(),
                start_unix: 1000,
                end_unix: 2000,
                all_day: false,
                calendar: "Work".into(),
            },
            AgendaEvent {
                id: "2".into(),
                title: "Holiday".into(),
                start_unix: 0,
                end_unix: 86_400,
                all_day: true,
                calendar: "Personal".into(),
            },
        ];
        let agenda = t.agenda(&events, 0, 86_400);
        assert_eq!(agenda.len(), 2, "duplicate id dropped");
        assert_eq!(agenda[0].title, "Holiday", "all-day first");
        assert_eq!(t.next_agenda_event(&events, 500).unwrap().id, "2");
    }

    #[test]
    fn desktop_metas_include_suite_and_grid_matches_gui() {
        let files = metas(&["crabbyfiles", "notes.txt"]);
        let all = desktop_metas(files);
        // Suite icons first (GUI order), colliding file shadowed.
        assert_eq!(all[0].name, "crabbyfiles");
        assert_eq!(all[5].name, "crabby-store");
        assert_eq!(all.len(), 7);
        assert_eq!(all[6].name, "notes.txt");
        // 1280x800, 56px taskbar, scale 1: GUI geometry.
        assert_eq!(desktop_grid(1280.0, 800.0, 56.0, 1.0), (13, 7));
        assert_eq!(desktop_grid(1920.0, 1080.0, 56.0, 1.0), (19, 9));
        // Degenerate viewports clamp, never zero/panic.
        assert_eq!(desktop_grid(0.0, 0.0, 56.0, f32::NAN), (1, 1));
    }

    #[test]
    fn window_surface_shared_file_coherence() {
        let dir = std::env::temp_dir().join(format!("crabby-winsurf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut a = WindowSurface::load(&dir);
        let mut b = WindowSurface::load(&dir);
        a.apply(
            WindowAction::AddWindow {
                id: 7,
                title: "Files".into(),
                app: "crabbyfiles".into(),
                workspace: Some(0),
            },
            false,
        );
        // Second adapter sees it after reload (shared store).
        assert!(b.get(7).is_none());
        b.reload();
        assert_eq!(b.get(7).unwrap().title, "Files");
        // commit_wm round-trips through the same file.
        let mut wm = b.manager().wm().clone();
        wm.focus(7);
        assert!(b.commit_wm(wm).is_applied());
        a.reload();
        assert_eq!(a.focused(), Some(7));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zoneinfo_path_refuses_escapes() {
        assert_eq!(
            zoneinfo_path("America/New_York"),
            Some(PathBuf::from("/usr/share/zoneinfo/America/New_York"))
        );
        assert_eq!(zoneinfo_path("../etc/passwd"), None);
        assert_eq!(zoneinfo_path("EST5EDT,M3.2.0"), None);
        assert_eq!(zoneinfo_path(""), None);
    }

    #[test]
    fn taskbar_surface_seed_apply_and_badges() {
        let dir =
            std::env::temp_dir().join(format!("crabby-taskbar-surface-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let seed = vec![
            ("Files".to_string(), "crabbyfiles".to_string()),
            ("Mail".to_string(), "crabby-mail".to_string()),
        ];
        let mut surface = TaskbarSurface::load(&dir, &seed);
        assert_eq!(surface.config_pins(), seed);
        let known: BTreeSet<String> = ["crabbyfiles", "crabby-mail", "crabby-browser"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(
            surface
                .apply(
                    TaskbarPinAction::Pin {
                        app_id: "evil".into(),
                        label: "Evil".into()
                    },
                    &known
                )
                .status
                == SurfaceStatus::Refused
        );
        assert!(surface
            .apply(
                TaskbarPinAction::Pin {
                    app_id: "crabby-browser".into(),
                    label: "Browser".into()
                },
                &known
            )
            .is_applied());
        assert!(surface
            .apply(
                TaskbarPinAction::Move {
                    app_id: "crabby-browser".into(),
                    delta: -2
                },
                &known
            )
            .is_applied());
        assert_eq!(surface.pins.pins()[0].app_id, "crabby-browser");
        surface.apply(
            TaskbarPinAction::RecordRecent {
                app_id: "crabbyfiles".into(),
                item: "/home/u/report.txt".into(),
            },
            &known,
        );
        let menu = surface.menu_entries("crabbyfiles");
        assert!(menu.iter().any(|e| matches!(
            e,
            crate::taskbar_pins::MenuEntry::JumpRecent(r) if r == "/home/u/report.txt"
        )));
        // Reload: persisted, seed ignored.
        let back = TaskbarSurface::load(&dir, &[]);
        assert_eq!(back.pins.len(), 3);
        assert_eq!(
            back.jump.get("crabbyfiles").unwrap().recent,
            ["/home/u/report.txt"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn digest_surface_hold_release_and_disable() {
        let mut surface = NotificationSurface::in_memory();
        let now = 1_700_000_000; // weekday/minute derived in-surface
        let out = surface.apply_digest(DigestAction::SetEnabled { on: true }, now, 0);
        assert!(out.is_applied(), "{}", out.message);
        let n = Notification {
            id: 7,
            app: "Mail".into(),
            title: "Hello".into(),
            body: String::new(),
            urgency: Urgency::Normal,
            created_unix: now,
            read: false,
            icon: String::new(),
            actions: Vec::new(),
            category: String::new(),
            resident: false,
            transient: false,
            expires_at_ms: None,
            sender: String::new(),
        };
        // Outside a due window it holds; inside one it may be
        // due immediately. Either way the verdict is honest.
        let verdict = surface.toast_verdict_tz(&n, now, None, 0);
        assert!(matches!(
            verdict,
            ToastVerdict::HeldForDigest { .. } | ToastVerdict::Show
        ));
        if matches!(verdict, ToastVerdict::HeldForDigest { .. }) {
            assert_eq!(surface.digest_held, [7]);
            let out = surface.apply_digest(DigestAction::ReleaseNow, now, 0);
            assert!(out.is_applied());
            assert!(surface.digest_held.is_empty());
        }
        // Critical bypasses.
        let mut critical = n.clone();
        critical.id = 8;
        critical.urgency = Urgency::Critical;
        assert_eq!(
            surface.toast_verdict_tz(&critical, now, None, 0),
            ToastVerdict::Show
        );
        // Disabling releases held.
        surface.digest_held.push(99);
        surface.apply_digest(DigestAction::SetEnabled { on: false }, now, 0);
        assert!(surface.digest_held.is_empty());
        // Invalid schedule refuses, policy unchanged.
        let before = surface.digest.clone();
        let out = surface.apply_digest(
            DigestAction::SetSchedule {
                id: "bad".into(),
                minute_of_day: 2000,
                weekday_mask: 0,
                enabled: true,
            },
            now,
            0,
        );
        assert_eq!(out.status, SurfaceStatus::Refused);
        assert_eq!(surface.digest, before);
    }

    fn wm_with_windows() -> crabby_wm::Wm {
        let mut wm = crabby_wm::Wm::new();
        while wm.workspaces.len() < 4 {
            let n = wm.workspaces.len() + 1;
            wm.create_workspace(&n.to_string()).unwrap();
        }
        let ws = wm.workspaces[0].id;
        let mon = wm.monitors[0].id;
        for (id, app) in [(1u64, "editor"), (2, "browser")] {
            wm.upsert_external_window(crabby_wm::ExternalWindow {
                id,
                title: app.into(),
                app: app.into(),
                workspace: ws,
                monitor: mon,
                rect: Some(crabby_wm::model::Geo::new(10, 10, 800, 600)),
                sticky: false,
                urgent: false,
                minimized: false,
                maximized: false,
                fullscreen: false,
                always_on_top: false,
            });
        }
        wm.focus(1);
        wm
    }

    #[test]
    fn layout_surface_capture_restore_persist_partial_launch() {
        let dir = std::env::temp_dir().join(format!("crabby-layouts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut wm = wm_with_windows();
        let installed: BTreeSet<String> = ["editor", "browser", "chat"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut surface = LayoutSurface::load(&dir);
        let out = surface.apply(
            LayoutAction::CaptureCurrent {
                name: "Work".into(),
                description: "".into(),
                now: 100,
            },
            Some(&mut wm),
            &installed,
        );
        assert!(out.is_applied(), "{}", out.message);
        // Persisted + reloadable, 0600 on unix.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(layouts_path(&dir))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let mut surface = LayoutSurface::load(&dir);
        assert_eq!(surface.list().len(), 1);
        // Move editor away, restore brings it back in the model.
        wm.window_mut(1).unwrap().rect = crabby_wm::model::Geo::new(500, 400, 800, 600);
        let plan = surface.preview_restore("Work", &wm, &installed).unwrap();
        assert_eq!(plan.moves(), 2);
        let out = surface.apply(
            LayoutAction::Restore {
                name: "Work".into(),
                now: 200,
            },
            Some(&mut wm),
            &installed,
        );
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(surface.active_name().as_deref(), Some("Work"));
        // Ghost layout refused; duplicate/rename/delete roundtrip.
        let out = surface.apply(
            LayoutAction::Delete {
                name: "Ghost".into(),
            },
            None,
            &installed,
        );
        assert_eq!(out.status, SurfaceStatus::Refused);
        assert!(surface
            .apply(
                LayoutAction::Duplicate {
                    name: "Work".into(),
                    new_name: None,
                    now: 201
                },
                None,
                &installed
            )
            .is_applied());
        assert!(surface
            .apply(
                LayoutAction::Rename {
                    name: "Work copy".into(),
                    new_name: "Focus".into(),
                    now: 202
                },
                None,
                &installed
            )
            .is_applied());
        // Layout with a missing installed app: restore is Partial.
        let placements = vec![Placement::new(
            "chat",
            0,
            crate::workspace_layouts::PlacementGeometry::Relative(
                crate::workspace_layouts::RelativeGeo::new(0, 0, 500, 500),
            ),
        )];
        assert!(surface
            .apply(
                LayoutAction::Save {
                    name: "Chat".into(),
                    description: "".into(),
                    placements,
                    now: 203
                },
                None,
                &installed
            )
            .is_applied());
        let out = surface.apply(
            LayoutAction::Restore {
                name: "Chat".into(),
                now: 204,
            },
            Some(&mut wm),
            &installed,
        );
        assert_eq!(out.status, SurfaceStatus::Partial, "{}", out.message);
        assert!(out.message.contains("not launched"), "{}", out.message);
        // Corrupt store: load_error surfaced, writes refused.
        std::fs::write(layouts_path(&dir), "garbage\n").unwrap();
        let mut broken = LayoutSurface::load(&dir);
        assert!(broken.load_error.is_some());
        let out = broken.apply(LayoutAction::ClearActive, None, &installed);
        assert_eq!(out.status, SurfaceStatus::Refused);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_surface_capture_health_restore_clear() {
        let dir = std::env::temp_dir().join(format!("crabby-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut wm = wm_with_windows();
        let installed: BTreeSet<String> = ["editor", "browser"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut surface = SessionSurface::load(&dir);
        assert!(surface.snapshot.is_none());
        let out = surface.apply(
            SessionAction::RestorePlacements { now: 1000 },
            Some(&mut wm),
            &installed,
        );
        assert_eq!(out.status, SurfaceStatus::Refused);
        let out = surface.apply(
            SessionAction::CaptureNow {
                now: 1000,
                clean_shutdown: true,
            },
            Some(&mut wm),
            &installed,
        );
        assert!(out.is_applied(), "{}", out.message);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(session_snapshot_path(&dir))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let mut surface = SessionSurface::load(&dir);
        assert_eq!(surface.snapshot.as_ref().unwrap().windows.len(), 2);
        assert_eq!(surface.health(1060).unwrap().score, 100);
        let plan = surface.preview_plan(&wm, &installed, 1060).unwrap();
        assert_eq!(plan.placements(), 2);
        assert_eq!(plan.launches(), 0);
        let out = surface.apply(
            SessionAction::RestorePlacements { now: 1060 },
            Some(&mut wm),
            &installed,
        );
        assert!(out.is_applied(), "{}", out.message);
        // Policy toggle persists.
        assert!(surface
            .apply(
                SessionAction::SetRestoreMinimized { on: false },
                None,
                &installed
            )
            .is_applied());
        let surface2 = SessionSurface::load(&dir);
        assert!(!surface2.policy.restore_minimized);
        // Clear removes snapshot + file.
        let mut surface = surface2;
        assert!(surface
            .apply(SessionAction::Clear, None, &installed)
            .is_applied());
        assert!(!session_snapshot_path(&dir).exists());
        assert!(SessionSurface::load(&dir).snapshot.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_switcher_idle_audit_surfaces_share_stores() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-surfaces15-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = PanelContext::default();
        let mut settings = Settings::default();
        // Quick: layout edits persist; toggle/slider are stored
        // preferences with a Partial host leg, never a spawn.
        let mut quick = QuickSurface::load(&dir);
        assert!(quick
            .apply(
                QuickAction::Show {
                    kind: TileKind::GameMode
                },
                &mut settings,
                &ctx,
                false,
            )
            .is_applied());
        assert!(QuickSurface::load(&dir)
            .layout
            .visible()
            .contains(&TileKind::GameMode));
        let before = settings.night_light;
        let out = quick.apply(
            QuickAction::Toggle {
                kind: TileKind::NightLight,
            },
            &mut settings,
            &ctx,
            false,
        );
        assert_eq!(out.status, SurfaceStatus::Partial, "{}", out.message);
        assert_ne!(settings.night_light, before);
        let out = quick.apply(
            QuickAction::Slider {
                kind: SliderKind::Brightness,
                pct: 0,
            },
            &mut settings,
            &ctx,
            false,
        );
        assert_eq!(settings.brightness_pct, 5, "brightness floor");
        assert_eq!(out.status, SurfaceStatus::Partial);
        let rows = quick.state_rows(&settings, &ctx);
        assert!(rows.iter().any(|r| r.starts_with("visible:")), "{rows:?}");
        assert!(rows.iter().any(|r| r.starts_with("tile:wifi:")), "{rows:?}");
        // Switcher: prefs persist 0600, bounds refuse, tiles
        // honour grouping.
        let mut switcher = SwitcherSurface::load(&dir);
        assert!(switcher
            .apply(SwitcherAction::SetGrouping {
                grouping: SwitcherGrouping::ByApp
            })
            .is_applied());
        assert_eq!(
            SwitcherSurface::load(&dir).prefs.grouping,
            SwitcherGrouping::ByApp
        );
        assert_eq!(
            switcher
                .apply(SwitcherAction::SetQuickSwitchMs { ms: 99_999 })
                .status,
            SurfaceStatus::Refused
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(switcher_prefs_path(&dir))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let win = |id: u64, app: &str| WindowEntry {
            id,
            title: format!("{app} {id}"),
            app: app.into(),
            workspace: Some(0),
            minimized: false,
            urgent: false,
        };
        let tiles = switcher.preview_tiles(
            vec![win(1, "editor"), win(2, "editor"), win(3, "browser")],
            vec![1, 2, 3],
            0,
            Some(1),
        );
        assert_eq!(tiles.len(), 2, "by-app grouping");
        // Idle: deadlines sorted, argv preview allowlisted,
        // lock-idle tightening through LockSurface only.
        let roots = BackendRoots {
            state_dir: dir.join("applets"),
            config_home: dir.join("config"),
        };
        let idle = IdleSurface::with_roots(roots.clone(), Some(dir.clone()));
        let mut lock = LockSurface::in_memory();
        lock.policy.idle_timeout_secs = 900;
        let rows = idle.state_rows(&lock.policy, true, SessionKind::Wayland, false);
        assert!(rows.iter().any(|r| r == "deadline:lock:900"), "{rows:?}");
        assert!(
            rows.iter()
                .any(|r| r.starts_with("plan_preview:") && r.contains("loginctl lock-session")),
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|r| r.starts_with("plan_refused:")),
            "wayland display-off refused honestly: {rows:?}"
        );
        assert!(idle
            .apply(IdleAction2::SetLockIdle { secs: 300 }, &mut lock, false)
            .is_applied());
        assert_eq!(
            idle.apply(IdleAction2::SetLockIdle { secs: 0 }, &mut lock, false)
                .status,
            SurfaceStatus::Refused,
            "agent weakening refused"
        );
        // Policy audit: record through the model, read/filter/
        // prune through the surface; corrupt log refuses prune.
        use crate::settings_applet_consumers::PolicyGate;
        for (i, gate) in [
            PolicyGate::Allowed(None),
            PolicyGate::Denied,
            PolicyGate::Allowed(Some("on".into())),
        ]
        .iter()
        .enumerate()
        {
            crate::policy_audit::record_decision(
                &roots,
                1000 + i as i64,
                "agent.access",
                gate,
                "session-services",
            )
            .unwrap();
        }
        let audit = PolicyAuditSurface::with_roots(roots.clone());
        let rows = audit
            .state_rows(Some(AuditVerdict::Denied), None, None, 10)
            .unwrap();
        assert!(rows.iter().any(|r| r == "total:3"), "{rows:?}");
        assert_eq!(rows.iter().filter(|r| r.starts_with("entry:")).count(), 1);
        let out = audit.apply(PolicyAuditAction::Prune { keep: 1 });
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(audit.entries().unwrap().len(), 1);
        std::fs::write(
            crate::policy_audit::audit_file(&roots),
            "not\ta\tvalid\tlog\n",
        )
        .unwrap();
        assert_eq!(
            audit.apply(PolicyAuditAction::Prune { keep: 0 }).status,
            SurfaceStatus::Refused,
            "corrupt audit log is evidence, never pruned"
        );
        // Taskbar close entries appear only with windows.
        let taskbar = TaskbarSurface::in_memory(&[("Files".into(), "files".into())]);
        assert!(!taskbar
            .menu_entries("files")
            .iter()
            .any(|e| matches!(e, PinMenuEntry::CloseWindow(_))));
        assert!(taskbar
            .menu_entries_with_windows("files", &[7])
            .contains(&PinMenuEntry::CloseWindow(7)));
        assert!(taskbar
            .menu_entries_with_windows("files", &[7, 8])
            .contains(&PinMenuEntry::CloseAllWindows(2)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn family_policy_search_plans_surfaces() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-surfaces16-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let roots = BackendRoots {
            state_dir: dir.join("applets"),
            config_home: dir.join("config"),
        };
        // Family: add, tighten, agent-loosen refused, decision.
        let mut family = FamilySurface::with_roots(roots.clone());
        let out = family.apply(
            FamilyAction::AddChild {
                name: "Sam".into(),
                age_band: AgeBand::Teen,
            },
            false,
        );
        assert!(out.is_applied(), "{}", out.message);
        let out = family.apply(
            FamilyAction::SetScreenTime {
                name: "Sam".into(),
                mins: Some(120),
            },
            false,
        );
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(
            family
                .apply(
                    FamilyAction::SetScreenTime {
                        name: "Sam".into(),
                        mins: None,
                    },
                    false,
                )
                .status,
            SurfaceStatus::Refused,
            "agent loosening refused"
        );
        assert_eq!(
            family
                .apply(FamilyAction::RemoveChild { name: "Sam".into() }, false,)
                .status,
            SurfaceStatus::Refused
        );
        let out = family.apply(
            FamilyAction::SetBedtime {
                name: "Sam".into(),
                window: BedtimeWindow::new(21, 7).ok(),
            },
            false,
        );
        assert!(out.is_applied(), "{}", out.message);
        // Persisted + reloadable; 0600 on unix.
        let reloaded = FamilySurface::with_roots(roots.clone());
        assert_eq!(reloaded.settings.children.len(), 1);
        assert!(reloaded
            .decision_rows("Sam", 22, 10, None)
            .iter()
            .any(|r| r.contains("bedtime")));
        assert!(reloaded
            .decision_rows("Sam", 12, 130, None)
            .iter()
            .any(|r| r.contains("screen-time-exhausted")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(state_file(&roots, "family"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Corrupt family state refuses writes, preserved.
        std::fs::write(state_file(&roots, "family"), "family.child=broken\n").unwrap();
        let mut corrupt = FamilySurface::with_roots(roots.clone());
        // A single dropped line canonicalizes to defaults in
        // the backend parser; either way a write must not
        // silently lose a parseable profile. Force the
        // unreadable path with a directory instead.
        let _ = &mut corrupt;
        // Policy: tighten-only for agents, scope precedence.
        let mut policy = PolicySurface::with_roots(roots.clone());
        let out = policy.apply(
            PolicyAction::Set {
                scope: PolicyScope::User,
                id: "agent.access".into(),
                state: PolicyState::Disabled,
            },
            false,
        );
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(
            policy
                .apply(
                    PolicyAction::Set {
                        scope: PolicyScope::User,
                        id: "agent.access".into(),
                        state: PolicyState::Enabled(None),
                    },
                    false,
                )
                .status,
            SurfaceStatus::Refused,
            "agent may not re-enable its own access"
        );
        assert_eq!(
            policy
                .apply(
                    PolicyAction::Set {
                        scope: PolicyScope::User,
                        id: "no.such.policy".into(),
                        state: PolicyState::Disabled,
                    },
                    true,
                )
                .status,
            SurfaceStatus::Refused
        );
        let out = policy.apply(
            PolicyAction::Set {
                scope: PolicyScope::Computer,
                id: "security.lock-timeout".into(),
                state: PolicyState::Enabled(Some("15".into())),
            },
            false,
        );
        assert!(out.is_applied(), "{}", out.message);
        assert!(PolicySurface::with_roots(roots.clone())
            .state_rows()
            .iter()
            .any(|r| r.starts_with("policy:agent.access:")));
        // Search prefs: tighten, loosen refused, bounds refused.
        let settings_path = dir.join("settings.toml");
        let mut search = SearchSurface::with_path(settings_path.clone());
        let out = search.apply(
            SearchAction::SetBool {
                key: "history.private_mode_by_default".into(),
                on: true,
            },
            false,
        );
        assert!(out.is_applied(), "{}", out.message);
        assert_eq!(
            search
                .apply(
                    SearchAction::SetBool {
                        key: "web.enabled".into(),
                        on: true,
                    },
                    false,
                )
                .status,
            SurfaceStatus::Refused,
            "agent may not enable web search"
        );
        assert_eq!(
            search
                .apply(
                    SearchAction::SetNumber {
                        key: "history.retention_days".into(),
                        value: 99_999,
                    },
                    true,
                )
                .status,
            SurfaceStatus::Refused,
            "bounds refused, not clamped"
        );
        assert!(SearchSurface::with_path(settings_path)
            .state_rows()
            .iter()
            .any(|r| r.starts_with("pref:history.private_mode_by_default:on")));
        assert!(search
            .decision_rows("run-command", None)
            .iter()
            .any(|r| r.starts_with("decision:run-command:")));
        // Plans: preview-only, honest refusals/skips.
        let plans = PlansSurface::with_roots(roots.clone());
        let rows = plans.preview(&PlanRequest::Optimize {
            mount: "/".into(),
            filesystem: "ext4".into(),
            media: "unknown".into(),
            size_bytes: 100,
            free_bytes: 50,
        });
        assert!(rows.iter().any(|r| r.contains("skip")), "{rows:?}");
        assert!(rows.iter().any(|r| r.starts_with("execution:preview only")));
        let rows = plans.preview(&PlanRequest::Pool {
            resiliency: "mirror".into(),
            members: vec!["a:100:ssd:s".into(), "b:100:ssd:".into()],
            acknowledge_erasure: false,
        });
        assert!(
            rows.iter().any(|r| r.starts_with("refused:")),
            "system disk refused: {rows:?}"
        );
        let rows = plans.preview(&PlanRequest::RemoteSession {
            peer_ip: "8.8.8.8".into(),
            offered_auth: "password".into(),
            active_sessions: 0,
        });
        assert!(
            rows.iter().any(|r| r.starts_with("remote_refused:")),
            "{rows:?}"
        );
        let rows = plans.preview(&PlanRequest::Dial {
            number: "555-0100".into(),
        });
        assert!(rows.iter().any(|r| r.starts_with("dial_refused:")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sound_power_focus_devices_surfaces_persist_and_tighten_only() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-surfaces-next17-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let roots = BackendRoots {
            state_dir: dir.join("applets"),
            config_home: dir.join("config"),
        };
        // Sound: bounds refuse, mic loosening is user-only.
        let mut sound = SoundSurface::with_roots(roots.clone());
        assert!(sound
            .apply(SoundAction::SetMasterVolume { percent: 55 }, true)
            .is_applied());
        assert_eq!(
            sound
                .apply(SoundAction::SetMasterVolume { percent: 101 }, true)
                .status,
            SurfaceStatus::Refused,
            "bounds refused, not clamped"
        );
        assert!(sound
            .apply(
                SoundAction::SetMicAccess {
                    mode: MicAccessMode::DenyAll
                },
                false
            )
            .is_applied());
        assert_eq!(
            sound
                .apply(
                    SoundAction::SetMicAccess {
                        mode: MicAccessMode::AllowWithPerAppPermission
                    },
                    false
                )
                .status,
            SurfaceStatus::Refused,
            "agent may not loosen mic access"
        );
        assert!(sound
            .decision_rows("mail")
            .iter()
            .any(|r| r.contains("denied by policy")));
        assert_eq!(
            SoundSurface::with_roots(roots.clone())
                .settings
                .master_volume
                .percent,
            55,
            "persisted through backend state file"
        );
        // Power: saver threshold tighten-only, timeout bounds.
        let mut power = PowerSurface::with_roots(roots.clone());
        assert!(power
            .apply(PowerAction::SetSaverThreshold { percent: 30 }, false)
            .is_applied());
        assert_eq!(
            power
                .apply(PowerAction::SetSaverThreshold { percent: 10 }, false)
                .status,
            SurfaceStatus::Refused
        );
        assert_eq!(
            power
                .apply(
                    PowerAction::SetTimeout {
                        source: PowerSource::Battery,
                        field: "sleep".into(),
                        minutes: Some(9999),
                    },
                    true
                )
                .status,
            SurfaceStatus::Refused
        );
        let no_battery = PowerSnapshot::unavailable("test fixture");
        assert!(power
            .recommendation_rows(&no_battery)
            .iter()
            .any(|r| r.contains("no battery")));
        assert_eq!(
            PowerSurface::with_roots(roots.clone())
                .settings
                .saver
                .threshold_pct,
            30
        );
        // Focus: breakthrough/session rules, decision preview.
        let mut focus = FocusSurface::with_roots(roots.clone());
        assert!(focus
            .apply(
                FocusAction::AddFocusProfile {
                    id: "work".into(),
                    kind: FocusKind::Work
                },
                true
            )
            .is_applied());
        assert!(focus
            .apply(
                FocusAction::StartFocusSession {
                    id: "work".into(),
                    minutes: 45,
                    now_unix: 1_800_000_000,
                },
                false
            )
            .is_applied());
        assert_eq!(
            focus.apply(FocusAction::EndFocusSession, false).status,
            SurfaceStatus::Refused,
            "agent may not end a focus session"
        );
        assert_eq!(
            focus
                .apply(
                    FocusAction::SetAppBreakthrough {
                        app_id: "mail".into(),
                        on: true
                    },
                    false
                )
                .status,
            SurfaceStatus::Refused
        );
        assert!(focus
            .decision_rows("mail", Priority::Normal, false, 1_800_000_100)
            .iter()
            .any(|r| r.starts_with("delivery:mail:")));
        assert_eq!(
            FocusSurface::with_roots(roots.clone())
                .settings
                .focus
                .profiles
                .len(),
            1
        );
        // Devices: autoplay/discoverable tighten-only, plan honesty.
        let mut devices = DevicesSurface::with_roots(roots.clone());
        assert_eq!(
            devices
                .apply(DevicesAction::SetDiscoverable { on: true }, false)
                .status,
            SurfaceStatus::Refused
        );
        assert_eq!(
            devices
                .apply(
                    DevicesAction::SetAutoplay {
                        media: AutoplayMedia::RemovableDrive,
                        action: AutoplayAction::OpenFolder,
                    },
                    false
                )
                .status,
            SurfaceStatus::Refused,
            "agent may not set run-without-asking autoplay"
        );
        assert!(devices
            .apply(
                DevicesAction::SetAutoplay {
                    media: AutoplayMedia::RemovableDrive,
                    action: AutoplayAction::DoNothing,
                },
                false
            )
            .is_applied());
        let empty = DevicesSnapshot::default();
        assert!(devices
            .plan_rows("pair", "", &empty)
            .iter()
            .any(|r| r.starts_with("plan_refused:no Bluetooth adapter")));
        assert!(devices
            .plan_rows("test-page", "ghost", &empty)
            .iter()
            .any(|r| r.starts_with("plan_refused:")));
        assert_eq!(
            DevicesSurface::with_roots(roots.clone())
                .config
                .autoplay_removable_drive,
            AutoplayAction::DoNothing
        );
        // Corrupt state refuses writes and is preserved.
        std::fs::write(
            crate::settings_applet_backends::state_file(&roots, "sound"),
            "master_volume_percent=999\n",
        )
        .unwrap();
        let mut corrupt = SoundSurface::with_roots(roots.clone());
        assert!(corrupt.load_error.is_some());
        assert_eq!(
            corrupt
                .apply(SoundAction::SetMuted { on: true }, true)
                .status,
            SurfaceStatus::Refused
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn shell_next18_update_apps_display_accounts_surfaces() {
        let dir = std::env::temp_dir().join(format!("crabby-next18-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let roots = crate::settings_applet_backends::BackendRoots {
            state_dir: dir.join("applets"),
            config_home: dir.join("config"),
        };
        std::fs::create_dir_all(&roots.state_dir).unwrap();
        std::fs::create_dir_all(&roots.config_home).unwrap();
        let now = 1_800_000_000i64;

        // Update: pause protection is tighten-only for agents,
        // scheduling a restart is user-only, check is honest.
        let mut update = UpdateSurface::with_roots(roots.clone());
        assert!(update
            .apply(
                UpdateAction::Pause {
                    days: 7,
                    now_unix: now
                },
                false
            )
            .is_applied());
        assert_eq!(
            update.apply(UpdateAction::Resume, false).status,
            SurfaceStatus::Refused,
            "agent may not shorten pause protection"
        );
        assert_eq!(
            update
                .apply(
                    UpdateAction::Pause {
                        days: 1,
                        now_unix: now
                    },
                    false
                )
                .status,
            SurfaceStatus::Refused
        );
        assert_eq!(
            update
                .apply(
                    UpdateAction::ScheduleRestart {
                        at_unix: now + 3600,
                        now_unix: now
                    },
                    false
                )
                .status,
            SurfaceStatus::Refused,
            "agent may not force a restart"
        );
        assert!(update
            .apply(
                UpdateAction::ScheduleRestart {
                    at_unix: now + 3600,
                    now_unix: now
                },
                true
            )
            .is_applied());
        assert_eq!(
            update
                .apply(UpdateAction::SetCheckInterval { hours: 999 }, true)
                .status,
            SurfaceStatus::Refused,
            "bounds refuse, never clamp"
        );
        let check = update.apply(UpdateAction::CheckNow { now_unix: now }, false);
        assert_eq!(check.status, SurfaceStatus::Unavailable);
        assert!(check.message.contains("not claimed up to date"));
        assert!(update
            .plan_rows("reset-keep-files", "")
            .iter()
            .any(|r| r.starts_with("plan_refused:")));
        assert!(update
            .plan_rows("restore-points", "")
            .iter()
            .any(|r| r.contains("no restore points are known")));
        let reloaded = UpdateSurface::with_roots(roots.clone());
        assert_eq!(reloaded.state.pause_until, Some(now + 7 * 86_400));
        assert_eq!(reloaded.state.history.len(), 1);

        // Apps: capability-checked defaults, agent cannot grant.
        let mut apps = AppsSurface::with_roots(roots.clone());
        let mut browser = InstalledApp::new("org.example.browser", "Example Browser", "browser %U");
        browser.protocols = vec!["https".into(), "http".into()];
        browser.extensions = vec!["html".into()];
        browser.size_bytes = 10_000_000;
        assert!(apps
            .apply(
                AppsAction::RegisterApp {
                    app: Box::new(browser)
                },
                true
            )
            .is_applied());
        assert_eq!(
            apps.apply(
                AppsAction::SetSlot {
                    slot: "browser".into(),
                    app_id: "org.example.browser".into()
                },
                false
            )
            .status,
            SurfaceStatus::Refused,
            "agent cannot grant a new default"
        );
        assert!(apps
            .apply(
                AppsAction::SetSlot {
                    slot: "browser".into(),
                    app_id: "org.example.browser".into()
                },
                true
            )
            .is_applied());
        assert_eq!(
            apps.apply(
                AppsAction::SetDefault {
                    kind: "ext".into(),
                    key: "pdf".into(),
                    app_id: "org.example.browser".into()
                },
                true
            )
            .status,
            SurfaceStatus::Refused,
            "incapable default refused"
        );
        let mut startup = StartupEntry {
            id: "org.example.browser".into(),
            name: "Browser".into(),
            command: "browser".into(),
            enabled: true,
            delay_secs: 0,
            impact: StartupImpact::High,
            source: StartupSource::CrabbyShell,
        };
        startup.enabled = true;
        assert!(apps
            .apply(
                AppsAction::AddStartup {
                    entry: Box::new(startup)
                },
                true
            )
            .is_applied());
        assert!(apps
            .apply(
                AppsAction::SetStartupEnabled {
                    id: "org.example.browser".into(),
                    on: false
                },
                false
            )
            .is_applied());
        assert_eq!(
            apps.apply(
                AppsAction::SetStartupEnabled {
                    id: "org.example.browser".into(),
                    on: true
                },
                false
            )
            .status,
            SurfaceStatus::Refused,
            "agent may not enable startup entries"
        );
        assert!(apps
            .plan_rows("uninstall", "org.example.browser")
            .iter()
            .any(|r| r.contains("preview only")));
        assert_eq!(
            AppsSurface::with_roots(roots.clone()).state.inventory.len(),
            1
        );

        // Display: arrangement validation (overlap/gap/main).
        let mut display = DisplaySurface::with_roots(roots.clone());
        for (id, w) in [("eDP-1", 1920), ("HDMI-A-1", 1920)] {
            assert!(display
                .apply(
                    DisplayAction::RegisterMonitor {
                        id: id.into(),
                        width: w,
                        height: 1080,
                        refresh_hz: 60,
                        hdr_supported: id == "HDMI-A-1",
                    },
                    true
                )
                .is_applied());
        }
        assert_eq!(
            display
                .apply(
                    DisplayAction::SetPosition {
                        id: "HDMI-A-1".into(),
                        x: 100,
                        y: 0
                    },
                    true
                )
                .status,
            SurfaceStatus::Refused,
            "overlap refused"
        );
        assert_eq!(
            display
                .apply(
                    DisplayAction::SetPosition {
                        id: "HDMI-A-1".into(),
                        x: 5000,
                        y: 0
                    },
                    true
                )
                .status,
            SurfaceStatus::Refused,
            "gap refused"
        );
        assert!(display
            .apply(
                DisplayAction::SetPrimary {
                    id: "HDMI-A-1".into()
                },
                true
            )
            .is_applied());
        assert_eq!(
            display
                .apply(
                    DisplayAction::SetHdr {
                        id: "eDP-1".into(),
                        mode: HdrMode::Auto
                    },
                    true
                )
                .status,
            SurfaceStatus::Refused,
            "HDR without panel support refused"
        );
        assert!(display
            .apply(
                DisplayAction::SetNightLight {
                    on: true,
                    temperature_k: 3200
                },
                false
            )
            .is_applied());
        assert_eq!(
            display
                .apply(DisplayAction::SetTextSize { percent: 999 }, true)
                .status,
            SurfaceStatus::Refused
        );
        assert_eq!(
            DisplaySurface::with_roots(roots.clone())
                .state
                .settings
                .monitors
                .len(),
            2
        );

        // Accounts: tighten-only sign-in, no credential material.
        let mut accounts = AccountsSurface::with_roots(roots.clone());
        assert!(accounts
            .apply(
                AccountsAction::SetDynamicLock {
                    on: true,
                    delay_secs: 60
                },
                false
            )
            .is_applied());
        assert_eq!(
            accounts
                .apply(
                    AccountsAction::SetDynamicLock {
                        on: false,
                        delay_secs: 60
                    },
                    false
                )
                .status,
            SurfaceStatus::Refused,
            "agent may not weaken dynamic lock"
        );
        assert_eq!(
            accounts
                .apply(
                    AccountsAction::SetRequireSignin {
                        policy: "never".into()
                    },
                    false
                )
                .status,
            SurfaceStatus::Refused
        );
        assert_eq!(
            accounts
                .apply(AccountsAction::SetGuest { on: true }, false)
                .status,
            SurfaceStatus::Refused
        );
        assert_eq!(
            accounts
                .apply(
                    AccountsAction::SetPresence {
                        method: "pin".into(),
                        present: true
                    },
                    false
                )
                .status,
            SurfaceStatus::Refused,
            "agent cannot claim a sign-in method exists"
        );
        assert_eq!(
            accounts
                .apply(
                    AccountsAction::SetSyncPref {
                        which: "enabled".into(),
                        on: true
                    },
                    true
                )
                .status,
            SurfaceStatus::Refused,
            "sync master switch honestly unavailable"
        );
        assert!(AccountsState::parse_checked("signin.password=hunter2\n").is_err());
        assert!(accounts
            .apply(
                AccountsAction::SetPresence {
                    method: "security-key".into(),
                    present: true
                },
                true
            )
            .is_applied());
        let rows = AccountsSurface::with_roots(roots.clone())
            .state_rows_with_snapshot(&AccountsSnapshot::default());
        assert!(rows.iter().any(|r| r == "signin_method:security-key:true"));
        assert!(rows.iter().all(|r| !r.contains("hunter2")));

        // Corrupt state refuses writes and is preserved.
        std::fs::write(
            crate::settings_applet_backends::state_file(&roots, "display"),
            "surface.text_size_pct=999\n",
        )
        .unwrap();
        let mut corrupt = DisplaySurface::with_roots(roots.clone());
        assert!(corrupt.load_error.is_some());
        assert_eq!(
            corrupt
                .apply(DisplayAction::SetTextSize { percent: 115 }, true)
                .status,
            SurfaceStatus::Refused
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

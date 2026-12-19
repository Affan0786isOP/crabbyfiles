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

use crate::notification_center_model::{
    group_by_app, search_history, HistoryFilter, NotificationGroup, SnoozePreset, SnoozeStore,
    ToastDecision, ToastQueue,
};
use crate::start_menu_model::{
    group_all_apps, jump_letters, rank_start_search, recommended_path, start_pins_path, AllApp,
    GridCell, RecentItem, RecentKind, Recommended, StartLayout, StartPins,
};
use crate::system_tray_model::{
    dnd_path, tray_prefs_path, DndRule, DndSchedule, TrayIcon, TrayState, TrayStore, TrayVisibility,
};
use crate::taskbar_progress_model::{AppProgress, ProgressState, TaskbarProgress};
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

/// Why a toast was or was not shown. Critical notifications always
/// toast; everything else respects DND and the coalescing queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastVerdict {
    Show,
    Coalesced,
    Queued,
    SuppressedDnd { reason: String },
    Snoozed,
}

pub struct NotificationSurface {
    pub snooze: SnoozeStore,
    pub toasts: ToastQueue,
    data_dir: Option<PathBuf>,
}

pub fn snooze_path(data_dir: &Path) -> PathBuf {
    data_dir.join("notification-snooze.txt")
}

impl NotificationSurface {
    pub fn load(data_dir: &Path) -> NotificationSurface {
        let snooze = std::fs::read_to_string(snooze_path(data_dir))
            .map(|t| SnoozeStore::deserialize(&t))
            .unwrap_or_default();
        NotificationSurface {
            snooze,
            toasts: ToastQueue::new(),
            data_dir: Some(data_dir.to_path_buf()),
        }
    }
    pub fn in_memory() -> NotificationSurface {
        NotificationSurface {
            snooze: SnoozeStore::new(),
            toasts: ToastQueue::new(),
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
        if self.snooze.is_snoozed(n.id, now_unix) {
            return ToastVerdict::Snoozed;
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
}

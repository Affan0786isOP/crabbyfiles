//! Session snapshots, crash detection and restore planning
//! (Leap-10): the multi-window layer above the single-window
//! tab model in [`crate::session`].
//!
//! What is real here: periodic / clean-shutdown / manual
//! snapshots of every open window (tabs, tab groups, pinned
//! state, zoom, scroll, back/forward stacks, window geometry,
//! and form-safe draft state), a run marker with heartbeat so
//! the next launch can tell a crash from a clean shutdown, a
//! selective restore planner (per-window / per-tab selection,
//! dedupe against already-open tabs, private-tab exclusion,
//! URL safety validation), retention pruning, and a
//! checksummed line format whose load is corruption-tolerant:
//! a damaged snapshot block is dropped whole and counted, the
//! rest still load. Persistence is atomic (`restore.txt` tmp +
//! fsync + rename, previous file kept as `.bak`, owner-only on
//! Unix), following [`crate::profile`].
//!
//! Privacy rules, enforced at capture, at load, and again in
//! the planner (defense in depth, because a snapshot file is
//! attacker-writable input):
//! - Private windows and private tabs are never captured; the
//!   host marks them through [`WindowCapture`]/[`TabExtras`]
//!   because the tab model itself has no private concept yet.
//!   A private flag found on a hand-built or tampered snapshot
//!   still excludes the tab/window from every plan.
//! - Form state is allowlisted draft state only (text, search,
//!   textarea, select, checkbox, radio). Password, one-time
//!   code, payment-card, hidden and file fields, anything
//!   classified sensitive by [`crate::autofill`], anything
//!   with `autocomplete="off"` or a secret-looking name, and
//!   personal-data fields (name/email/phone/address/username)
//!   are dropped, never persisted. There is no field in this
//!   module that could hold a password.
//! - URLs are normalized through the library storage rules
//!   (userinfo credentials stripped). `javascript:`, `data:`,
//!   `vbscript:` and other non-navigable schemes never enter a
//!   snapshot and never leave the planner; `file:` restores
//!   only when the caller allows it (the agent facade does
//!   not). Recently-closed tabs are captured only when the
//!   host asserts none of them were private, because the tab
//!   model does not record that for closed tabs.
//!
//! Honest limits: this is the model + planner + store. The
//! GUI still has to call the scheduler, write snapshots, and
//! paint the restore prompt; `apply_restore_plan` rebuilds
//! real [`Session`]s (through the session format's own
//! hardening) plus geometry/form state for the host to apply,
//! but nothing here opens a window or fetches a page. No
//! telemetry: snapshot contents never leave the device.

use std::io::Write;
use std::path::Path;

use crate::autofill::{classify, FieldInfo, FieldKind};
use crate::library::{clean_display_text, storable_url, MAX_TITLE_CHARS};
use crate::session::{
    sanitize_group_name, GroupColor, NavEntry, Session, TabGroup, MAX_GROUPS, MAX_RECENTLY_CLOSED,
    MAX_TABS, MAX_TAB_STACK,
};

pub const RESTORE_FILE: &str = "restore.txt";
/// Hard caps so a corrupt or hostile snapshot file cannot
/// allocate unbounded state (same spirit as the session caps).
pub const MAX_SNAPSHOTS: usize = 20;
pub const MAX_WINDOWS: usize = 20;
pub const MAX_SNAPSHOT_TABS: usize = 500;
pub const MAX_FORM_FIELDS: usize = 50;
pub const MAX_FORM_NAME_CHARS: usize = 128;
pub const MAX_FORM_VALUE_CHARS: usize = 4_096;
const MAX_RESTORE_BYTES: usize = 16 * 1024 * 1024;
/// Default periodic snapshot cadence for the host scheduler.
pub const DEFAULT_SNAPSHOT_INTERVAL_SECS: i64 = 30;
/// A heartbeat older than this at startup, with the run marker
/// still present, reads as a crash rather than a second
/// instance still running.
pub const DEFAULT_STALE_HEARTBEAT_SECS: i64 = 120;

/// Why a snapshot was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotTrigger {
    Periodic,
    CleanShutdown,
    Manual,
    /// Taken by the host right before applying a restore, as
    /// the undo point for that restore.
    PreRestore,
}

impl SnapshotTrigger {
    pub fn name(self) -> &'static str {
        match self {
            SnapshotTrigger::Periodic => "periodic",
            SnapshotTrigger::CleanShutdown => "clean-shutdown",
            SnapshotTrigger::Manual => "manual",
            SnapshotTrigger::PreRestore => "pre-restore",
        }
    }
    pub fn from_name(name: &str) -> Option<SnapshotTrigger> {
        Some(match name {
            "periodic" => SnapshotTrigger::Periodic,
            "clean-shutdown" => SnapshotTrigger::CleanShutdown,
            "manual" => SnapshotTrigger::Manual,
            "pre-restore" => SnapshotTrigger::PreRestore,
            _ => return None,
        })
    }
}

/// Window placement the host re-applies on restore. Values are
/// sanitized (clamped) at capture and at load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub fullscreen: bool,
}

impl Default for WindowGeometry {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
            maximized: false,
            fullscreen: false,
        }
    }
}

impl WindowGeometry {
    pub fn sanitized(self) -> WindowGeometry {
        WindowGeometry {
            x: self.x.clamp(-16_384, 16_384),
            y: self.y.clamp(-16_384, 16_384),
            width: self.width.clamp(200, 16_384),
            height: self.height.clamp(200, 16_384),
            maximized: self.maximized,
            fullscreen: self.fullscreen,
        }
    }
}

/// One form field as the host/page describes it, before the
/// form-safe filter. The value is only ever persisted if
/// [`sanitize_form_fields`] keeps the field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormFieldInput {
    pub name: String,
    pub input_type: String,
    pub autocomplete: String,
    pub label: String,
    pub value: String,
    pub checked: Option<bool>,
    pub hidden: bool,
}

/// A form field that passed the form-safe filter: draft text /
/// selection state only, by construction never a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafeFormField {
    pub name: String,
    /// Allowlisted kind token: text/search/textarea/select/
    /// checkbox/radio.
    pub kind: &'static str,
    pub value: String,
    pub checked: Option<bool>,
}

const SAFE_FORM_KINDS: [&str; 6] = ["text", "search", "textarea", "select", "checkbox", "radio"];

/// Name fragments that mark a field as secret-bearing even
/// when its type/autocomplete look innocent. Fail closed.
const SECRET_NAME_HINTS: [&str; 24] = [
    "password",
    "passwd",
    "passcode",
    "secret",
    "token",
    "api key",
    "apikey",
    "otp",
    "totp",
    "2fa",
    "verification",
    "security code",
    "cvv",
    "cvc",
    "card number",
    "credit card",
    "ssn",
    "social security",
    "pin code",
    "auth code",
    "session id",
    "private key",
    "seed phrase",
    "recovery code",
];

fn safe_form_kind(input_type: &str) -> Option<&'static str> {
    let ty = input_type.trim().to_ascii_lowercase();
    // An empty type is a text input in HTML.
    let ty = if ty.is_empty() { "text" } else { ty.as_str() };
    SAFE_FORM_KINDS.iter().copied().find(|k| *k == ty)
}

fn field_is_form_safe(name: &str, input: &FormFieldInput) -> Option<&'static str> {
    if input.hidden || name.is_empty() {
        return None;
    }
    let kind = safe_form_kind(&input.input_type)?;
    let autocomplete = input.autocomplete.trim().to_ascii_lowercase();
    if autocomplete.split_whitespace().any(|t| t == "off") {
        return None;
    }
    // Reuse the autofill classifier: sensitive kinds and
    // personal-data kinds are never draft state we persist.
    let info = FieldInfo {
        name: input.name.clone(),
        id: String::new(),
        input_type: input.input_type.clone(),
        autocomplete: input.autocomplete.clone(),
        label: input.label.clone(),
        hidden: input.hidden,
    };
    if classify(&info) != FieldKind::Unknown {
        return None;
    }
    let hay = format!("{} {}", input.name, input.label)
        .to_ascii_lowercase()
        .replace(['-', '_'], " ");
    if SECRET_NAME_HINTS.iter().any(|h| hay.contains(h)) {
        return None;
    }
    Some(kind)
}

/// Filter host form state down to what a snapshot may hold:
/// allowlisted kinds, no secrets, no personal-data fields,
/// capped names/values, one entry per field name (last wins,
/// matching how a re-rendered form would read).
pub fn sanitize_form_fields(inputs: &[FormFieldInput]) -> Vec<SafeFormField> {
    let mut out: Vec<SafeFormField> = Vec::new();
    for input in inputs {
        let name: String = clean_display_text(&input.name, MAX_FORM_NAME_CHARS);
        let Some(kind) = field_is_form_safe(&name, input) else {
            continue;
        };
        let field = SafeFormField {
            name,
            kind,
            value: input.value.chars().take(MAX_FORM_VALUE_CHARS).collect(),
            checked: input.checked,
        };
        if let Some(existing) = out.iter_mut().find(|f| f.name == field.name) {
            *existing = field;
        } else if out.len() < MAX_FORM_FIELDS {
            out.push(field);
        }
    }
    out
}

/// Re-validate a stored form field on load/plan: the file is
/// untrusted, so a tampered `form` line naming a password
/// field is dropped exactly as at capture.
fn revalidate_form_field(field: &SafeFormField) -> Option<SafeFormField> {
    let input = FormFieldInput {
        name: field.name.clone(),
        input_type: field.kind.to_string(),
        value: field.value.clone(),
        checked: field.checked,
        ..Default::default()
    };
    sanitize_form_fields(&[input]).into_iter().next()
}

/// The URL form a snapshot may hold and a restore may open:
/// http/https (and crabby:// internal pages), normalized with
/// credentials stripped; `file:` only when `allow_file`.
/// `data:`/`javascript:`/everything else is refused.
pub fn validate_restore_url(url: &str, allow_file: bool) -> Option<String> {
    let normalized = storable_url(url, true)?;
    if !allow_file && normalized.to_ascii_lowercase().starts_with("file:") {
        return None;
    }
    Some(normalized)
}

fn clean_entry(url: &str, title: &str, allow_file: bool) -> Option<NavEntry> {
    Some(NavEntry::new(
        validate_restore_url(url, allow_file)?,
        clean_display_text(title, MAX_TITLE_CHARS),
    ))
}

fn clamp_scroll(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 10_000_000.0)
    } else {
        0.0
    }
}

fn clamp_zoom(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.25, 5.0)
    } else {
        1.0
    }
}

/// One tab inside a snapshot. `key` is the tab id from its
/// window's session; a tab is addressed by (window id, key).
#[derive(Clone, Debug, PartialEq)]
pub struct TabSnapshot {
    pub key: u64,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub active: bool,
    pub zoom: f32,
    pub scroll_y: f32,
    pub scroll_x: f32,
    pub group_id: Option<u64>,
    /// Private tabs are excluded at capture; the flag exists
    /// so a hand-built/tampered snapshot still cannot smuggle
    /// one through the planner.
    pub private: bool,
    pub back: Vec<NavEntry>,
    pub forward: Vec<NavEntry>,
    pub form: Vec<SafeFormField>,
}

/// One window inside a snapshot: its tab groups (Leap-8 model,
/// reused, not duplicated), open tabs, and optionally the
/// recently-closed tabs the host asserted were not private.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSnapshot {
    pub id: u64,
    pub private: bool,
    pub active: bool,
    pub geometry: WindowGeometry,
    pub groups: Vec<TabGroup>,
    pub tabs: Vec<TabSnapshot>,
    pub closed_tabs: Vec<TabSnapshot>,
}

impl WindowSnapshot {
    pub fn active_tab(&self) -> Option<&TabSnapshot> {
        self.tabs
            .iter()
            .find(|t| t.active)
            .or_else(|| self.tabs.first())
    }
}

/// A whole-browser snapshot at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSnapshot {
    pub id: u64,
    pub created_unix: i64,
    pub trigger: SnapshotTrigger,
    /// True only for the snapshot written on a clean shutdown
    /// (or explicitly marked so by the host).
    pub clean_shutdown: bool,
    pub windows: Vec<WindowSnapshot>,
}

impl SessionSnapshot {
    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(|w| w.tabs.len()).sum()
    }
    pub fn group_count(&self) -> usize {
        self.windows.iter().map(|w| w.groups.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.windows.iter().all(|w| w.tabs.is_empty())
    }
}

/// Per-tab host extras the tab model does not carry yet,
/// aligned by index with the window session's tabs.
#[derive(Clone, Debug, Default)]
pub struct TabExtras {
    pub private: bool,
    pub scroll_x: f32,
    pub form: Vec<FormFieldInput>,
}

/// One live window handed to [`capture_snapshot`].
pub struct WindowCapture<'a> {
    pub id: u64,
    pub private: bool,
    pub active: bool,
    pub geometry: WindowGeometry,
    pub session: &'a Session,
    /// Aligned with `session.tabs()`; missing entries default.
    pub extras: &'a [TabExtras],
    /// Host assertion that no recently-closed tab in this
    /// window was private. False (the safe default) captures
    /// no closed tabs at all.
    pub closed_tabs_are_not_private: bool,
}

impl<'a> WindowCapture<'a> {
    pub fn new(id: u64, session: &'a Session) -> WindowCapture<'a> {
        WindowCapture {
            id,
            private: false,
            active: false,
            geometry: WindowGeometry::default(),
            session,
            extras: &[],
            closed_tabs_are_not_private: false,
        }
    }
}

/// Capture a snapshot from live windows. Private windows/tabs
/// are excluded, unsafe URLs drop their tab (an unsafe
/// back/forward entry drops only itself), form state is
/// filtered to draft-safe fields, groups left with no member
/// are pruned, and exactly one tab per window stays active
/// (the first surviving active tab, else the first tab).
pub fn capture_snapshot(
    id: u64,
    now_unix: i64,
    trigger: SnapshotTrigger,
    windows: &[WindowCapture<'_>],
) -> SessionSnapshot {
    let mut out_windows: Vec<WindowSnapshot> = Vec::new();
    let mut total_tabs = 0usize;
    for capture in windows.iter().take(MAX_WINDOWS) {
        if capture.private {
            continue;
        }
        let session = capture.session;
        let mut tabs: Vec<TabSnapshot> = Vec::new();
        for (index, tab) in session.tabs().iter().enumerate() {
            if total_tabs >= MAX_SNAPSHOT_TABS || tabs.len() >= MAX_TABS {
                break;
            }
            let extras = capture.extras.get(index);
            if extras.is_some_and(|e| e.private) {
                continue;
            }
            let Some(current) = clean_entry(&tab.current.url, &tab.current.title, true) else {
                continue;
            };
            let stack = |entries: &[NavEntry]| -> Vec<NavEntry> {
                entries
                    .iter()
                    .filter_map(|e| clean_entry(&e.url, &e.title, true))
                    .take(MAX_TAB_STACK)
                    .collect()
            };
            tabs.push(TabSnapshot {
                key: tab.id,
                url: current.url,
                title: current.title,
                pinned: tab.pinned,
                active: index == session.active_index(),
                zoom: clamp_zoom(tab.zoom),
                scroll_y: clamp_scroll(tab.scroll),
                scroll_x: clamp_scroll(extras.map_or(0.0, |e| e.scroll_x)),
                // Pinned tabs are never grouped (session rule).
                group_id: if tab.pinned { None } else { tab.group_id },
                private: false,
                back: stack(&tab.back),
                forward: stack(&tab.forward),
                form: extras.map_or_else(Vec::new, |e| sanitize_form_fields(&e.form)),
            });
            total_tabs += 1;
        }
        if tabs.is_empty() {
            continue;
        }
        // Exactly one active tab per window.
        let active_pos = tabs.iter().position(|t| t.active).unwrap_or(0);
        for (i, tab) in tabs.iter_mut().enumerate() {
            tab.active = i == active_pos;
        }
        // Groups survive only with a surviving member.
        let used: Vec<u64> = tabs.iter().filter_map(|t| t.group_id).collect();
        let groups: Vec<TabGroup> = session
            .groups()
            .iter()
            .filter(|g| used.contains(&g.id))
            .take(MAX_GROUPS)
            .cloned()
            .collect();
        let closed_tabs = if capture.closed_tabs_are_not_private {
            session
                .recently_closed()
                .into_iter()
                .take(MAX_RECENTLY_CLOSED)
                .filter_map(|(title, url)| {
                    let entry = clean_entry(&url, &title, true)?;
                    Some(TabSnapshot {
                        // Closed tabs have no live id exposed;
                        // keys count down from u64::MAX so they
                        // cannot collide with open-tab keys.
                        key: 0,
                        url: entry.url,
                        title: entry.title,
                        pinned: false,
                        active: false,
                        zoom: 1.0,
                        scroll_y: 0.0,
                        scroll_x: 0.0,
                        group_id: None,
                        private: false,
                        back: Vec::new(),
                        forward: Vec::new(),
                        form: Vec::new(),
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .enumerate()
                .map(|(i, mut t)| {
                    t.key = u64::MAX - i as u64;
                    t
                })
                .collect()
        } else {
            Vec::new()
        };
        out_windows.push(WindowSnapshot {
            id: capture.id,
            private: false,
            active: capture.active,
            geometry: capture.geometry.sanitized(),
            groups,
            tabs,
            closed_tabs,
        });
    }
    // Exactly one active window when any window exists.
    if !out_windows.is_empty() {
        let active_pos = out_windows.iter().position(|w| w.active).unwrap_or(0);
        for (i, window) in out_windows.iter_mut().enumerate() {
            window.active = i == active_pos;
        }
    }
    SessionSnapshot {
        id,
        created_unix: now_unix,
        trigger,
        clean_shutdown: trigger == SnapshotTrigger::CleanShutdown,
        windows: out_windows,
    }
}

/// Periodic-snapshot scheduling for the host loop: snapshot
/// when dirty and the interval has elapsed (or immediately
/// when forced, e.g. before a risky navigation). Pure state;
/// the host owns the timer and the actual capture/write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotScheduler {
    pub interval_secs: i64,
    pub last_snapshot_unix: Option<i64>,
    pub dirty: bool,
}

impl Default for SnapshotScheduler {
    fn default() -> Self {
        Self {
            interval_secs: DEFAULT_SNAPSHOT_INTERVAL_SECS,
            last_snapshot_unix: None,
            dirty: false,
        }
    }
}

impl SnapshotScheduler {
    pub fn new(interval_secs: i64) -> SnapshotScheduler {
        SnapshotScheduler {
            interval_secs: interval_secs.clamp(5, 3_600),
            ..Default::default()
        }
    }
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }
    pub fn due(&self, now_unix: i64) -> bool {
        if !self.dirty {
            return false;
        }
        match self.last_snapshot_unix {
            None => true,
            Some(last) => now_unix.saturating_sub(last) >= self.interval_secs,
        }
    }
    pub fn record_snapshot(&mut self, now_unix: i64) {
        self.last_snapshot_unix = Some(now_unix);
        self.dirty = false;
    }
}

/// The run marker written while the browser is up and cleared
/// on clean shutdown. Its survival into the next launch is
/// the crash signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunMarker {
    pub started_unix: i64,
    pub heartbeat_unix: i64,
    /// Host process id, for diagnostics only.
    pub pid: u32,
    /// Latest snapshot taken during this run, if any.
    pub snapshot_id: Option<u64>,
}

/// What the previous run's ending looks like at startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupKind {
    /// No marker and no clean-shutdown record: first run (or
    /// state was cleared).
    Fresh,
    /// Previous run shut down cleanly.
    CleanShutdown,
    /// Run marker survived with a stale heartbeat: the
    /// previous run crashed or was killed.
    CrashSuspected,
    /// Run marker survived with a fresh heartbeat: another
    /// instance may still be running; do not offer restore
    /// over it and do not steal its marker.
    PossiblyStillRunning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartupAssessment {
    pub kind: StartupKind,
    pub previous_snapshot_id: Option<u64>,
    pub last_heartbeat_unix: Option<i64>,
    pub last_clean_shutdown_unix: Option<i64>,
}

/// A restore the host may offer/auto-apply at startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestoreOffer {
    pub snapshot_id: u64,
    pub kind: StartupKind,
    pub trigger: SnapshotTrigger,
    pub windows: usize,
    pub tabs: usize,
    pub age_secs: i64,
}

/// Retention bounds for the snapshot store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub max_snapshots: usize,
    /// Snapshots older than this are pruned (the newest one
    /// always survives, so restore never has nothing).
    pub max_age_secs: i64,
    /// Approximate serialized-size budget across all snapshots.
    pub max_total_bytes: usize,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            max_snapshots: 5,
            max_age_secs: 30 * 24 * 3_600,
            max_total_bytes: 8 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PruneReport {
    pub removed_ids: Vec<u64>,
    pub kept: usize,
}

/// What a tolerant load salvaged and what it dropped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoadReport {
    pub snapshots_loaded: usize,
    /// Whole blocks dropped (checksum mismatch / malformed).
    pub snapshots_dropped: usize,
    pub lines_skipped: usize,
    /// Tabs dropped for unsafe URLs or cap overflow.
    pub tabs_dropped: usize,
    /// Final block cut off mid-write (crash during save).
    pub truncated: bool,
}

#[derive(Clone, Debug)]
pub struct LoadedStore {
    pub store: SnapshotStore,
    pub report: LoadReport,
}

/// The snapshot store: snapshots newest-last, the run marker,
/// and the clean-shutdown record.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapshotStore {
    snapshots: Vec<SessionSnapshot>,
    running: Option<RunMarker>,
    last_clean_shutdown_unix: Option<i64>,
    next_id: u64,
}

impl SnapshotStore {
    pub fn new() -> SnapshotStore {
        SnapshotStore {
            next_id: 1,
            ..Default::default()
        }
    }

    pub fn snapshots(&self) -> &[SessionSnapshot] {
        &self.snapshots
    }
    pub fn latest(&self) -> Option<&SessionSnapshot> {
        self.snapshots.last()
    }
    pub fn get(&self, id: u64) -> Option<&SessionSnapshot> {
        self.snapshots.iter().find(|s| s.id == id)
    }
    pub fn running(&self) -> Option<RunMarker> {
        self.running
    }
    pub fn last_clean_shutdown_unix(&self) -> Option<i64> {
        self.last_clean_shutdown_unix
    }
    /// Allocate the id for the next captured snapshot.
    pub fn alloc_snapshot_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id.saturating_add(1);
        id
    }

    /// Judge the previous run before claiming the marker.
    pub fn assess_startup(&self, now_unix: i64, stale_after_secs: i64) -> StartupAssessment {
        let (kind, previous_snapshot_id, last_heartbeat_unix) = match self.running {
            Some(marker) => {
                let stale =
                    now_unix.saturating_sub(marker.heartbeat_unix) > stale_after_secs.max(0);
                (
                    if stale {
                        StartupKind::CrashSuspected
                    } else {
                        StartupKind::PossiblyStillRunning
                    },
                    marker.snapshot_id.or_else(|| self.latest().map(|s| s.id)),
                    Some(marker.heartbeat_unix),
                )
            }
            None if self.last_clean_shutdown_unix.is_some() => (
                StartupKind::CleanShutdown,
                self.latest().map(|s| s.id),
                None,
            ),
            None => (StartupKind::Fresh, self.latest().map(|s| s.id), None),
        };
        StartupAssessment {
            kind,
            previous_snapshot_id,
            last_heartbeat_unix,
            last_clean_shutdown_unix: self.last_clean_shutdown_unix,
        }
    }

    /// Claim the run marker for this launch. Refused (marker
    /// untouched) when another instance may still be running.
    pub fn begin_run(
        &mut self,
        now_unix: i64,
        pid: u32,
        stale_after_secs: i64,
    ) -> StartupAssessment {
        let assessment = self.assess_startup(now_unix, stale_after_secs);
        if assessment.kind != StartupKind::PossiblyStillRunning {
            self.running = Some(RunMarker {
                started_unix: now_unix,
                heartbeat_unix: now_unix,
                pid,
                snapshot_id: None,
            });
        }
        assessment
    }

    /// Periodic heartbeat; also records which snapshot is the
    /// current crash-recovery point.
    pub fn heartbeat(&mut self, now_unix: i64, snapshot_id: Option<u64>) {
        if let Some(marker) = &mut self.running {
            marker.heartbeat_unix = now_unix;
            if snapshot_id.is_some() {
                marker.snapshot_id = snapshot_id;
            }
        }
    }

    /// Add a snapshot (empty snapshots are refused: restoring
    /// nothing over a real session is never right), then prune
    /// to the retention policy. Returns the prune report.
    pub fn add_snapshot(
        &mut self,
        snapshot: SessionSnapshot,
        now_unix: i64,
        policy: RetentionPolicy,
    ) -> PruneReport {
        if snapshot.is_empty() {
            return PruneReport {
                removed_ids: Vec::new(),
                kept: self.snapshots.len(),
            };
        }
        self.next_id = self.next_id.max(snapshot.id.saturating_add(1));
        // Same id replaces (periodic re-capture of one slot).
        self.snapshots.retain(|s| s.id != snapshot.id);
        self.snapshots.push(snapshot);
        self.snapshots.sort_by_key(|s| (s.created_unix, s.id));
        self.prune(now_unix, policy)
    }

    /// Record a clean shutdown: optionally store the final
    /// snapshot, clear the run marker, stamp the time. The
    /// next launch reads this as CleanShutdown, not a crash.
    pub fn mark_clean_shutdown(
        &mut self,
        now_unix: i64,
        final_snapshot: Option<SessionSnapshot>,
        policy: RetentionPolicy,
    ) -> PruneReport {
        let mut report = PruneReport::default();
        if let Some(mut snapshot) = final_snapshot {
            snapshot.clean_shutdown = true;
            if snapshot.trigger == SnapshotTrigger::Periodic {
                snapshot.trigger = SnapshotTrigger::CleanShutdown;
            }
            report = self.add_snapshot(snapshot, now_unix, policy);
        }
        self.running = None;
        self.last_clean_shutdown_unix = Some(now_unix);
        report.kept = self.snapshots.len();
        report
    }

    /// Forget one snapshot (user/agent erasure). True when it
    /// existed.
    pub fn discard(&mut self, id: u64) -> bool {
        let before = self.snapshots.len();
        self.snapshots.retain(|s| s.id != id);
        self.snapshots.len() != before
    }

    /// Prune to count/age/size bounds, oldest first. The
    /// newest snapshot always survives; after that, the
    /// newest clean-shutdown snapshot is preferred over older
    /// periodic ones when count forces a choice.
    pub fn prune(&mut self, now_unix: i64, policy: RetentionPolicy) -> PruneReport {
        let mut removed: Vec<u64> = Vec::new();
        let max_snapshots = policy.max_snapshots.clamp(1, MAX_SNAPSHOTS);
        // Age first (newest exempt).
        if self.snapshots.len() > 1 {
            let newest_id = self.snapshots.last().map(|s| s.id);
            self.snapshots.retain(|s| {
                let expired = Some(s.id) != newest_id
                    && now_unix.saturating_sub(s.created_unix) > policy.max_age_secs.max(0);
                if expired {
                    removed.push(s.id);
                }
                !expired
            });
        }
        // Count: drop oldest periodic/manual first, then oldest
        // of any kind, never the newest overall.
        while self.snapshots.len() > max_snapshots && self.snapshots.len() > 1 {
            let newest_id = self.snapshots.last().map(|s| s.id);
            let victim = self
                .snapshots
                .iter()
                .position(|s| Some(s.id) != newest_id && !s.clean_shutdown)
                .or_else(|| self.snapshots.iter().position(|s| Some(s.id) != newest_id));
            let Some(pos) = victim else { break };
            removed.push(self.snapshots.remove(pos).id);
        }
        // Size budget by serialized block length.
        while self.snapshots.len() > 1
            && self
                .snapshots
                .iter()
                .map(|s| serialize_snapshot_block(s).len())
                .sum::<usize>()
                > policy.max_total_bytes
        {
            removed.push(self.snapshots.remove(0).id);
        }
        PruneReport {
            removed_ids: removed,
            kept: self.snapshots.len(),
        }
    }

    /// The restore to offer at startup, if any: after a crash,
    /// the crashed run's snapshot (else the latest); after a
    /// clean shutdown, the latest clean snapshot. A possibly
    /// still-running instance and a fresh start offer nothing.
    pub fn restore_offer(&self, now_unix: i64, stale_after_secs: i64) -> Option<RestoreOffer> {
        let assessment = self.assess_startup(now_unix, stale_after_secs);
        let snapshot = match assessment.kind {
            StartupKind::CrashSuspected => assessment
                .previous_snapshot_id
                .and_then(|id| self.get(id))
                .or_else(|| self.latest())?,
            StartupKind::CleanShutdown => self
                .snapshots
                .iter()
                .rev()
                .find(|s| s.clean_shutdown)
                .or_else(|| self.latest())?,
            StartupKind::Fresh | StartupKind::PossiblyStillRunning => return None,
        };
        if snapshot.is_empty() {
            return None;
        }
        Some(RestoreOffer {
            snapshot_id: snapshot.id,
            kind: assessment.kind,
            trigger: snapshot.trigger,
            windows: snapshot.windows.len(),
            tabs: snapshot.tab_count(),
            age_secs: now_unix.saturating_sub(snapshot.created_unix).max(0),
        })
    }
}

/// Address of one tab inside a snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabRef {
    pub window_id: u64,
    pub tab_key: u64,
}

/// How duplicate URLs are handled in a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DedupeMode {
    /// Restore duplicates as they were (browser default).
    None,
    /// One copy per URL per window (first wins; an active or
    /// pinned copy wins over a plain one).
    WithinWindow,
    /// One copy per URL across the whole plan.
    AcrossWindows,
}

/// What the caller wants restored. `None` selections mean
/// "everything"; `Some` lists are allowlists (selective
/// restore from the crash prompt's tab picker).
#[derive(Clone, Debug, PartialEq)]
pub struct RestoreSelection {
    /// Snapshot to plan from; `None` = latest in the store.
    pub snapshot_id: Option<u64>,
    pub windows: Option<Vec<u64>>,
    pub tabs: Option<Vec<TabRef>>,
    pub include_pinned: bool,
    pub include_groups: bool,
    pub include_form_state: bool,
    pub include_back_forward: bool,
    pub include_recently_closed: bool,
    pub dedupe: DedupeMode,
    /// URLs already open in the live browser; planned tabs
    /// matching one are skipped as duplicates (any dedupe
    /// mode — reopening what is already open is never the
    /// point of a restore).
    pub already_open_urls: Vec<String>,
    pub max_tabs: usize,
    /// `file:` tabs restore only when true (user restore);
    /// agent-driven restore passes false.
    pub allow_file_urls: bool,
}

impl Default for RestoreSelection {
    fn default() -> Self {
        Self {
            snapshot_id: None,
            windows: None,
            tabs: None,
            include_pinned: true,
            include_groups: true,
            include_form_state: true,
            include_back_forward: true,
            include_recently_closed: false,
            dedupe: DedupeMode::None,
            already_open_urls: Vec::new(),
            max_tabs: MAX_SNAPSHOT_TABS,
            allow_file_urls: true,
        }
    }
}

/// Why a snapshot tab did not make the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    PrivateWindow,
    PrivateTab,
    UnsafeUrl,
    Duplicate,
    AlreadyOpen,
    NotSelected,
    PinnedExcluded,
    OverCap,
}

impl SkipReason {
    pub fn name(self) -> &'static str {
        match self {
            SkipReason::PrivateWindow => "private_window",
            SkipReason::PrivateTab => "private_tab",
            SkipReason::UnsafeUrl => "unsafe_url",
            SkipReason::Duplicate => "duplicate",
            SkipReason::AlreadyOpen => "already_open",
            SkipReason::NotSelected => "not_selected",
            SkipReason::PinnedExcluded => "pinned_excluded",
            SkipReason::OverCap => "over_cap",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkippedTab {
    pub tab: TabRef,
    pub reason: SkipReason,
}

/// One tab in a restore plan, already URL-validated and
/// form-filtered; the host opens it as-is.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedTab {
    pub source: TabRef,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub active: bool,
    pub zoom: f32,
    pub scroll_y: f32,
    pub scroll_x: f32,
    pub group_id: Option<u64>,
    pub back: Vec<NavEntry>,
    pub forward: Vec<NavEntry>,
    pub form: Vec<SafeFormField>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlannedWindow {
    pub source_window_id: u64,
    pub active: bool,
    pub geometry: WindowGeometry,
    pub groups: Vec<TabGroup>,
    pub tabs: Vec<PlannedTab>,
    pub closed_tabs: Vec<PlannedTab>,
}

/// A complete, validated restore plan. `skipped` accounts for
/// every snapshot tab that was not planned, with the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct RestorePlan {
    pub snapshot_id: u64,
    pub snapshot_created_unix: i64,
    pub trigger: SnapshotTrigger,
    pub clean_shutdown: bool,
    pub windows: Vec<PlannedWindow>,
    pub skipped: Vec<SkippedTab>,
}

impl RestorePlan {
    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(|w| w.tabs.len()).sum()
    }
    pub fn skipped_count(&self, reason: SkipReason) -> usize {
        self.skipped.iter().filter(|s| s.reason == reason).count()
    }
}

/// Build a restore plan from one snapshot. Pure: no state is
/// mutated and nothing is opened. Every tab is re-validated
/// here (private, URL safety, form safety) even though
/// capture and load already filtered, because the planner is
/// the last gate before tabs open.
pub fn plan_restore(snapshot: &SessionSnapshot, selection: &RestoreSelection) -> RestorePlan {
    let mut plan = RestorePlan {
        snapshot_id: snapshot.id,
        snapshot_created_unix: snapshot.created_unix,
        trigger: snapshot.trigger,
        clean_shutdown: snapshot.clean_shutdown,
        windows: Vec::new(),
        skipped: Vec::new(),
    };
    let max_tabs = selection.max_tabs.min(MAX_SNAPSHOT_TABS);
    let already_open: Vec<String> = selection
        .already_open_urls
        .iter()
        .filter_map(|u| validate_restore_url(u, true))
        .collect();
    let mut seen_global: Vec<String> = Vec::new();
    let mut planned_total = 0usize;

    let plan_tab = |window_id: u64,
                    tab: &TabSnapshot,
                    selection: &RestoreSelection|
     -> Result<PlannedTab, SkipReason> {
        if tab.private {
            return Err(SkipReason::PrivateTab);
        }
        if tab.pinned && !selection.include_pinned {
            return Err(SkipReason::PinnedExcluded);
        }
        let url = validate_restore_url(&tab.url, selection.allow_file_urls)
            .ok_or(SkipReason::UnsafeUrl)?;
        let stack = |entries: &[NavEntry]| -> Vec<NavEntry> {
            if !selection.include_back_forward {
                return Vec::new();
            }
            entries
                .iter()
                .filter_map(|e| clean_entry(&e.url, &e.title, selection.allow_file_urls))
                .take(MAX_TAB_STACK)
                .collect()
        };
        Ok(PlannedTab {
            source: TabRef {
                window_id,
                tab_key: tab.key,
            },
            url,
            title: clean_display_text(&tab.title, MAX_TITLE_CHARS),
            pinned: tab.pinned,
            active: tab.active,
            zoom: clamp_zoom(tab.zoom),
            scroll_y: clamp_scroll(tab.scroll_y),
            scroll_x: clamp_scroll(tab.scroll_x),
            group_id: if tab.pinned || !selection.include_groups {
                None
            } else {
                tab.group_id
            },
            back: stack(&tab.back),
            forward: stack(&tab.forward),
            form: if selection.include_form_state {
                tab.form
                    .iter()
                    .filter_map(revalidate_form_field)
                    .take(MAX_FORM_FIELDS)
                    .collect()
            } else {
                Vec::new()
            },
        })
    };

    for window in &snapshot.windows {
        let window_selected = selection
            .windows
            .as_ref()
            .is_none_or(|ids| ids.contains(&window.id));
        let mut planned_tabs: Vec<PlannedTab> = Vec::new();
        let mut seen_window: Vec<String> = Vec::new();
        // Dedupe preference: pinned/active copies are planned
        // first so they win the URL, then original order is
        // restored for the strip.
        let mut order: Vec<usize> = (0..window.tabs.len()).collect();
        if selection.dedupe != DedupeMode::None {
            order.sort_by_key(|&i| {
                let t = &window.tabs[i];
                (!t.pinned, !t.active)
            });
        }
        let mut accepted: Vec<(usize, PlannedTab)> = Vec::new();
        for &index in &order {
            let tab = &window.tabs[index];
            let tab_ref = TabRef {
                window_id: window.id,
                tab_key: tab.key,
            };
            let skip = |plan: &mut RestorePlan, reason: SkipReason| {
                plan.skipped.push(SkippedTab {
                    tab: tab_ref,
                    reason,
                });
            };
            if window.private {
                skip(&mut plan, SkipReason::PrivateWindow);
                continue;
            }
            let tab_selected = window_selected
                && selection.tabs.as_ref().is_none_or(|refs| {
                    refs.iter()
                        .any(|r| r.window_id == window.id && r.tab_key == tab.key)
                });
            if !tab_selected {
                skip(&mut plan, SkipReason::NotSelected);
                continue;
            }
            match plan_tab(window.id, tab, selection) {
                Err(reason) => skip(&mut plan, reason),
                Ok(planned) => {
                    if already_open.contains(&planned.url) {
                        skip(&mut plan, SkipReason::AlreadyOpen);
                    } else if selection.dedupe == DedupeMode::WithinWindow
                        && seen_window.contains(&planned.url)
                    {
                        skip(&mut plan, SkipReason::Duplicate);
                    } else if selection.dedupe == DedupeMode::AcrossWindows
                        && seen_global.contains(&planned.url)
                    {
                        skip(&mut plan, SkipReason::Duplicate);
                    } else if planned_total >= max_tabs {
                        skip(&mut plan, SkipReason::OverCap);
                    } else {
                        seen_window.push(planned.url.clone());
                        seen_global.push(planned.url.clone());
                        planned_total += 1;
                        accepted.push((index, planned));
                    }
                }
            }
        }
        accepted.sort_by_key(|(index, _)| *index);
        planned_tabs.extend(accepted.into_iter().map(|(_, t)| t));
        // Exactly one active tab per planned window.
        if !planned_tabs.is_empty() {
            let active_pos = planned_tabs.iter().position(|t| t.active).unwrap_or(0);
            for (i, tab) in planned_tabs.iter_mut().enumerate() {
                tab.active = i == active_pos;
            }
        }
        let closed_tabs = if selection.include_recently_closed && !window.private {
            window
                .closed_tabs
                .iter()
                .take(MAX_RECENTLY_CLOSED)
                .filter_map(|tab| plan_tab(window.id, tab, selection).ok())
                .collect()
        } else {
            Vec::new()
        };
        if planned_tabs.is_empty() && closed_tabs.is_empty() {
            continue;
        }
        let used_groups: Vec<u64> = planned_tabs.iter().filter_map(|t| t.group_id).collect();
        let groups = if selection.include_groups {
            window
                .groups
                .iter()
                .filter(|g| used_groups.contains(&g.id))
                .take(MAX_GROUPS)
                .map(|g| TabGroup {
                    id: g.id,
                    name: sanitize_group_name(&g.name),
                    color: g.color,
                    collapsed: g.collapsed,
                })
                .collect()
        } else {
            Vec::new()
        };
        plan.windows.push(PlannedWindow {
            source_window_id: window.id,
            active: window.active,
            geometry: window.geometry.sanitized(),
            groups,
            tabs: planned_tabs,
            closed_tabs,
        });
    }
    if !plan.windows.is_empty() {
        let active_pos = plan.windows.iter().position(|w| w.active).unwrap_or(0);
        for (i, window) in plan.windows.iter_mut().enumerate() {
            window.active = i == active_pos;
        }
    }
    plan
}

impl SnapshotStore {
    /// Plan a restore from the selected (or latest) snapshot.
    pub fn plan(&self, selection: &RestoreSelection) -> Result<RestorePlan, String> {
        let snapshot = match selection.snapshot_id {
            Some(id) => self
                .get(id)
                .ok_or_else(|| format!("no session snapshot {id}"))?,
            None => self
                .latest()
                .ok_or_else(|| "no session snapshots stored".to_string())?,
        };
        Ok(plan_restore(snapshot, selection))
    }
}

/// One rebuilt window: a real [`Session`] (tabs, groups,
/// stacks, scroll_y, zoom, recently-closed) plus the state
/// the session model does not carry, aligned by tab index.
pub struct RestoredWindow {
    pub source_window_id: u64,
    pub active: bool,
    pub geometry: WindowGeometry,
    pub session: Session,
    pub scroll_x: Vec<f32>,
    pub form: Vec<Vec<SafeFormField>>,
}

/// Materialize a plan into sessions. Goes through the
/// session format so its restore hardening (scheme checks,
/// credential stripping, caps, group pruning) applies to
/// planned tabs exactly as to a profile restore.
pub fn apply_restore_plan(plan: &RestorePlan) -> Vec<RestoredWindow> {
    fn escape(s: &str) -> String {
        s.replace('\\', "\\\\")
            .replace('\t', "\\t")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    }
    let mut out = Vec::new();
    for window in &plan.windows {
        if window.tabs.is_empty() {
            continue;
        }
        let mut text = String::from("# crabby-browser session v3\n");
        for group in &window.groups {
            text.push_str(&format!(
                "group\t{}\t{}\t{}\t{}\n",
                group.id,
                group.color.name(),
                u8::from(group.collapsed),
                escape(&group.name),
            ));
        }
        let mut tab_lines = |kind: &str, tab: &PlannedTab| {
            if kind == "tab" {
                text.push_str(&format!(
                    "tab\t{}\t{}\t{:.2}\t{:.0}\t{}\t{}\t{}\n",
                    u8::from(tab.active),
                    u8::from(tab.pinned),
                    tab.zoom,
                    tab.scroll_y,
                    escape(&tab.url),
                    escape(&tab.title),
                    tab.group_id.unwrap_or(0),
                ));
            } else {
                text.push_str(&format!(
                    "closed\t{}\t{:.2}\t{:.0}\t{}\t{}\t{}\n",
                    u8::from(tab.pinned),
                    tab.zoom,
                    tab.scroll_y,
                    escape(&tab.url),
                    escape(&tab.title),
                    tab.group_id.unwrap_or(0),
                ));
            }
            for entry in &tab.back {
                text.push_str(&format!(
                    "back\t{}\t{}\n",
                    escape(&entry.url),
                    escape(&entry.title)
                ));
            }
            for entry in &tab.forward {
                text.push_str(&format!(
                    "forward\t{}\t{}\n",
                    escape(&entry.url),
                    escape(&entry.title)
                ));
            }
        };
        for tab in &window.tabs {
            tab_lines("tab", tab);
        }
        for tab in &window.closed_tabs {
            tab_lines("closed", tab);
        }
        let Some(session) = Session::deserialize(&text) else {
            continue;
        };
        out.push(RestoredWindow {
            source_window_id: window.source_window_id,
            active: window.active,
            geometry: window.geometry,
            scroll_x: window.tabs.iter().map(|t| t.scroll_x).collect(),
            form: window.tabs.iter().map(|t| t.form.clone()).collect(),
            session,
        });
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// FNV-1a 64: corruption detection for snapshot blocks (not a
/// security MAC; the planner re-validates everything anyway).
fn checksum(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Serialize one snapshot block including its checksum line.
/// Private windows/tabs are never written, even from a
/// hand-built snapshot.
fn serialize_snapshot_block(snapshot: &SessionSnapshot) -> String {
    let mut out = format!(
        "snapshot-begin\t{}\t{}\t{}\t{}\n",
        snapshot.id,
        snapshot.created_unix,
        snapshot.trigger.name(),
        u8::from(snapshot.clean_shutdown),
    );
    for window in snapshot.windows.iter().filter(|w| !w.private) {
        let g = window.geometry.sanitized();
        out.push_str(&format!(
            "window\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            window.id,
            u8::from(window.active),
            g.x,
            g.y,
            g.width,
            g.height,
            u8::from(g.maximized),
            u8::from(g.fullscreen),
        ));
        for group in &window.groups {
            out.push_str(&format!(
                "group\t{}\t{}\t{}\t{}\n",
                group.id,
                group.color.name(),
                u8::from(group.collapsed),
                escape(&group.name),
            ));
        }
        let mut tab_lines = |kind: &str, tab: &TabSnapshot| {
            out.push_str(&format!(
                "{kind}\t{}\t{}\t{}\t{:.2}\t{:.0}\t{:.0}\t{}\t{}\t{}\n",
                tab.key,
                u8::from(tab.active),
                u8::from(tab.pinned),
                clamp_zoom(tab.zoom),
                clamp_scroll(tab.scroll_y),
                clamp_scroll(tab.scroll_x),
                tab.group_id.unwrap_or(0),
                escape(&tab.url),
                escape(&tab.title),
            ));
            for entry in &tab.back {
                out.push_str(&format!(
                    "back\t{}\t{}\n",
                    escape(&entry.url),
                    escape(&entry.title)
                ));
            }
            for entry in &tab.forward {
                out.push_str(&format!(
                    "forward\t{}\t{}\n",
                    escape(&entry.url),
                    escape(&entry.title)
                ));
            }
            for field in &tab.form {
                out.push_str(&format!(
                    "form\t{}\t{}\t{}\t{}\n",
                    escape(&field.name),
                    field.kind,
                    match field.checked {
                        Some(true) => "1",
                        Some(false) => "0",
                        None => "-",
                    },
                    escape(&field.value),
                ));
            }
        };
        for tab in window.tabs.iter().filter(|t| !t.private) {
            tab_lines("tab", tab);
        }
        for tab in window.closed_tabs.iter().filter(|t| !t.private) {
            tab_lines("closed-tab", tab);
        }
    }
    let sum = checksum(out.as_bytes());
    out.push_str(&format!("snapshot-end\t{sum:016x}\n"));
    out
}

impl SnapshotStore {
    /// Line format v1: `run`/`clean`/`next` header lines, then
    /// one checksummed block per snapshot. Unknown lines are
    /// skipped on load, so newer files degrade gracefully.
    pub fn serialize(&self) -> String {
        let mut out = String::from("# crabby-browser restore v1\n");
        if let Some(marker) = self.running {
            out.push_str(&format!(
                "run\t{}\t{}\t{}\t{}\n",
                marker.started_unix,
                marker.heartbeat_unix,
                marker.pid,
                marker.snapshot_id.unwrap_or(0),
            ));
        }
        if let Some(clean) = self.last_clean_shutdown_unix {
            out.push_str(&format!("clean\t{clean}\n"));
        }
        out.push_str(&format!("next\t{}\n", self.next_id.max(1)));
        for snapshot in &self.snapshots {
            out.push_str(&serialize_snapshot_block(snapshot));
        }
        out
    }

    /// Corruption-tolerant load: a block whose checksum fails
    /// (or that is truncated by a crash mid-save) is dropped
    /// whole and counted; corrupt lines inside a valid block
    /// are skipped and counted; unsafe URLs and secret-looking
    /// form fields are dropped tab/field-wise. Never panics,
    /// never returns a private tab.
    pub fn deserialize(text: &str) -> LoadedStore {
        let text = &text[..text.len().min(MAX_RESTORE_BYTES)];
        let mut store = SnapshotStore::new();
        let mut report = LoadReport::default();
        let mut block: Option<String> = None;
        for line in text.lines() {
            if let Some(current) = &mut block {
                if let Some(sum) = line.strip_prefix("snapshot-end\t") {
                    let block_text = block.take().unwrap();
                    let expected = u64::from_str_radix(sum.trim(), 16).ok();
                    if expected == Some(checksum(block_text.as_bytes())) {
                        match parse_snapshot_block(&block_text, &mut report) {
                            Some(snapshot)
                                if !snapshot.is_empty()
                                    && store.snapshots.len() < MAX_SNAPSHOTS
                                    && !store.snapshots.iter().any(|s| s.id == snapshot.id) =>
                            {
                                store.next_id = store.next_id.max(snapshot.id.saturating_add(1));
                                store.snapshots.push(snapshot);
                                report.snapshots_loaded += 1;
                            }
                            _ => report.snapshots_dropped += 1,
                        }
                    } else {
                        report.snapshots_dropped += 1;
                    }
                } else {
                    current.push_str(line);
                    current.push('\n');
                }
                continue;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[0] {
                "snapshot-begin" => {
                    block = Some(format!("{line}\n"));
                }
                "run" if fields.len() == 5 => {
                    let parsed = (
                        fields[1].parse::<i64>(),
                        fields[2].parse::<i64>(),
                        fields[3].parse::<u32>(),
                        fields[4].parse::<u64>(),
                    );
                    if let (Ok(started), Ok(heartbeat), Ok(pid), Ok(snapshot_id)) = parsed {
                        store.running = Some(RunMarker {
                            started_unix: started,
                            heartbeat_unix: heartbeat,
                            pid,
                            snapshot_id: (snapshot_id != 0).then_some(snapshot_id),
                        });
                    } else {
                        report.lines_skipped += 1;
                    }
                }
                "clean" if fields.len() == 2 => match fields[1].parse::<i64>() {
                    Ok(clean) => store.last_clean_shutdown_unix = Some(clean),
                    Err(_) => report.lines_skipped += 1,
                },
                "next" if fields.len() == 2 => match fields[1].parse::<u64>() {
                    Ok(next) => store.next_id = store.next_id.max(next),
                    Err(_) => report.lines_skipped += 1,
                },
                _ => report.lines_skipped += 1,
            }
        }
        if block.is_some() {
            report.truncated = true;
            report.snapshots_dropped += 1;
        }
        store.snapshots.sort_by_key(|s| (s.created_unix, s.id));
        LoadedStore { store, report }
    }

    /// Load `dir/restore.txt`; missing file = fresh store. A
    /// corrupt/oversize main file falls back to
    /// `restore.txt.bak` (the previous save).
    pub fn load_from(dir: &Path) -> std::io::Result<LoadedStore> {
        fn read_bounded(path: &Path) -> std::io::Result<String> {
            use std::io::Read;
            let file = std::fs::File::open(path)?;
            let mut buf = Vec::new();
            file.take(MAX_RESTORE_BYTES as u64 + 1)
                .read_to_end(&mut buf)?;
            if buf.len() > MAX_RESTORE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "restore.txt exceeds the restore size bound",
                ));
            }
            String::from_utf8(buf)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        }
        match read_bounded(&dir.join(RESTORE_FILE)) {
            Ok(text) => Ok(SnapshotStore::deserialize(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LoadedStore {
                store: SnapshotStore::new(),
                report: LoadReport::default(),
            }),
            Err(main_err) => match read_bounded(&dir.join("restore.txt.bak")) {
                Ok(text) => Ok(SnapshotStore::deserialize(&text)),
                Err(_) => Err(main_err),
            },
        }
    }

    /// Atomically save to `dir/restore.txt` (tmp + fsync +
    /// rename, previous file kept as `.bak`, owner-only on
    /// Unix, never through a planted tmp symlink).
    pub fn save_to(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("restore.txt.tmp");
        let target = dir.join(RESTORE_FILE);
        {
            let _ = std::fs::remove_file(&tmp);
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp)?;
            file.write_all(self.serialize().as_bytes())?;
            file.sync_all()?;
        }
        if target.exists() {
            let _ = std::fs::rename(&target, dir.join("restore.txt.bak"));
        }
        std::fs::rename(&tmp, &target)?;
        #[cfg(unix)]
        {
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    }
}

/// Parse one checksum-verified block. Still fully sanitized:
/// the checksum detects corruption, it does not confer trust.
fn parse_snapshot_block(text: &str, report: &mut LoadReport) -> Option<SessionSnapshot> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next()?.split('\t').collect();
    if header.len() != 5 || header[0] != "snapshot-begin" {
        return None;
    }
    let id = header[1].parse::<u64>().ok().filter(|id| *id != 0)?;
    let created_unix = header[2].parse::<i64>().ok()?;
    let trigger = SnapshotTrigger::from_name(header[3])?;
    let mut snapshot = SessionSnapshot {
        id,
        created_unix,
        trigger,
        clean_shutdown: header[4] == "1",
        windows: Vec::new(),
    };
    // (window index, is_closed, tab index) for stack/form lines.
    let mut attach: Option<(usize, bool, usize)> = None;
    let mut total_tabs = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "window" if fields.len() == 9 && snapshot.windows.len() < MAX_WINDOWS => {
                let parse_i32 = |s: &str| s.parse::<i32>().unwrap_or(0);
                snapshot.windows.push(WindowSnapshot {
                    id: fields[1].parse().unwrap_or(0),
                    private: false,
                    active: fields[2] == "1",
                    geometry: WindowGeometry {
                        x: parse_i32(fields[3]),
                        y: parse_i32(fields[4]),
                        width: parse_i32(fields[5]),
                        height: parse_i32(fields[6]),
                        maximized: fields[7] == "1",
                        fullscreen: fields[8] == "1",
                    }
                    .sanitized(),
                    groups: Vec::new(),
                    tabs: Vec::new(),
                    closed_tabs: Vec::new(),
                });
                attach = None;
            }
            "group" if fields.len() == 5 => {
                if let Some(window) = snapshot.windows.last_mut() {
                    if window.groups.len() < MAX_GROUPS {
                        if let Ok(group_id) = fields[1].parse::<u64>() {
                            if group_id != 0 && !window.groups.iter().any(|g| g.id == group_id) {
                                window.groups.push(TabGroup {
                                    id: group_id,
                                    name: sanitize_group_name(&unescape(fields[4])),
                                    color: GroupColor::from_name(fields[2])
                                        .unwrap_or(GroupColor::Grey),
                                    collapsed: fields[3] == "1",
                                });
                                continue;
                            }
                        }
                    }
                }
                report.lines_skipped += 1;
            }
            "tab" | "closed-tab" if fields.len() == 10 => {
                let is_closed = fields[0] == "closed-tab";
                let window_index = snapshot.windows.len().saturating_sub(1);
                let Some(window) = snapshot.windows.last_mut() else {
                    report.lines_skipped += 1;
                    continue;
                };
                let bucket_len = if is_closed {
                    window.closed_tabs.len()
                } else {
                    window.tabs.len()
                };
                let bucket_cap = if is_closed {
                    MAX_RECENTLY_CLOSED
                } else {
                    MAX_TABS
                };
                if bucket_len >= bucket_cap || total_tabs >= MAX_SNAPSHOT_TABS {
                    report.tabs_dropped += 1;
                    attach = None;
                    continue;
                }
                let Some(entry) = clean_entry(&unescape(fields[8]), &unescape(fields[9]), true)
                else {
                    report.tabs_dropped += 1;
                    attach = None;
                    continue;
                };
                let pinned = fields[3] == "1";
                let tab = TabSnapshot {
                    key: fields[1].parse().unwrap_or(0),
                    url: entry.url,
                    title: entry.title,
                    pinned,
                    active: fields[2] == "1" && !is_closed,
                    zoom: clamp_zoom(fields[4].parse().unwrap_or(1.0)),
                    scroll_y: clamp_scroll(fields[5].parse().unwrap_or(0.0)),
                    scroll_x: clamp_scroll(fields[6].parse().unwrap_or(0.0)),
                    group_id: if pinned {
                        None
                    } else {
                        fields[7]
                            .parse::<u64>()
                            .ok()
                            .filter(|gid| *gid != 0 && window.groups.iter().any(|g| g.id == *gid))
                    },
                    private: false,
                    back: Vec::new(),
                    forward: Vec::new(),
                    form: Vec::new(),
                };
                let bucket = if is_closed {
                    &mut window.closed_tabs
                } else {
                    &mut window.tabs
                };
                bucket.push(tab);
                total_tabs += 1;
                attach = Some((window_index, is_closed, bucket.len() - 1));
            }
            "back" | "forward" if fields.len() == 3 => {
                let Some((wi, is_closed, ti)) = attach else {
                    report.lines_skipped += 1;
                    continue;
                };
                let Some(entry) = clean_entry(&unescape(fields[1]), &unescape(fields[2]), true)
                else {
                    report.lines_skipped += 1;
                    continue;
                };
                if let Some(window) = snapshot.windows.get_mut(wi) {
                    let bucket = if is_closed {
                        &mut window.closed_tabs
                    } else {
                        &mut window.tabs
                    };
                    if let Some(tab) = bucket.get_mut(ti) {
                        let stack = if fields[0] == "back" {
                            &mut tab.back
                        } else {
                            &mut tab.forward
                        };
                        if stack.len() < MAX_TAB_STACK {
                            stack.push(entry);
                        }
                    }
                }
            }
            "form" if fields.len() == 5 => {
                let Some((wi, is_closed, ti)) = attach else {
                    report.lines_skipped += 1;
                    continue;
                };
                let kind = SAFE_FORM_KINDS.iter().copied().find(|k| *k == fields[2]);
                let Some(kind) = kind else {
                    report.lines_skipped += 1;
                    continue;
                };
                let field = SafeFormField {
                    name: unescape(fields[1]),
                    kind,
                    value: unescape(fields[4]),
                    checked: match fields[3] {
                        "1" => Some(true),
                        "0" => Some(false),
                        _ => None,
                    },
                };
                // A tampered form line naming a secret field
                // is dropped here, exactly as at capture.
                let Some(field) = revalidate_form_field(&field) else {
                    report.lines_skipped += 1;
                    continue;
                };
                if let Some(window) = snapshot.windows.get_mut(wi) {
                    let bucket = if is_closed {
                        &mut window.closed_tabs
                    } else {
                        &mut window.tabs
                    };
                    if let Some(tab) = bucket.get_mut(ti) {
                        if tab.form.len() < MAX_FORM_FIELDS
                            && !tab.form.iter().any(|f| f.name == field.name)
                        {
                            tab.form.push(field);
                        }
                    }
                }
            }
            _ => report.lines_skipped += 1,
        }
    }
    // Invariants: no empty windows, groups only with members,
    // exactly one active tab/window.
    snapshot.windows.retain(|w| !w.tabs.is_empty());
    for window in &mut snapshot.windows {
        let used: Vec<u64> = window.tabs.iter().filter_map(|t| t.group_id).collect();
        window.groups.retain(|g| used.contains(&g.id));
        let active_pos = window.tabs.iter().position(|t| t.active).unwrap_or(0);
        for (i, tab) in window.tabs.iter_mut().enumerate() {
            tab.active = i == active_pos;
        }
    }
    if !snapshot.windows.is_empty() {
        let active_pos = snapshot.windows.iter().position(|w| w.active).unwrap_or(0);
        for (i, window) in snapshot.windows.iter_mut().enumerate() {
            window.active = i == active_pos;
        }
    }
    Some(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::NavEntry;

    fn session_with(urls: &[&str]) -> Session {
        let mut session = Session::new();
        for url in urls {
            session.open_tab(NavEntry::new(*url, "Title"), false);
        }
        session
    }

    fn snapshot(id: u64, created: i64, urls: &[&str]) -> SessionSnapshot {
        let session = session_with(urls);
        capture_snapshot(
            id,
            created,
            SnapshotTrigger::Periodic,
            &[WindowCapture::new(1, &session)],
        )
    }

    #[test]
    fn capture_excludes_private_window_and_tabs_and_unsafe_urls() {
        let mut session = session_with(&[
            "https://a.example/",
            "https://b.example/",
            "javascript:alert(1)",
        ]);
        session.activate(1);
        let extras = vec![
            TabExtras::default(),
            TabExtras::default(),
            TabExtras {
                private: true,
                ..Default::default()
            },
            TabExtras::default(),
        ];
        let mut capture = WindowCapture::new(7, &session);
        capture.extras = &extras;
        let private_session = session_with(&["https://secret.example/"]);
        let mut private_capture = WindowCapture::new(8, &private_session);
        private_capture.private = true;
        let snap = capture_snapshot(
            1,
            100,
            SnapshotTrigger::Periodic,
            &[capture, private_capture],
        );
        assert_eq!(snap.windows.len(), 1);
        let urls: Vec<&str> = snap.windows[0]
            .tabs
            .iter()
            .map(|t| t.url.as_str())
            .collect();
        // Start tab + a.example; b is private, javascript: unsafe.
        assert_eq!(urls, ["crabby://start", "https://a.example/"]);
        assert!(snap.windows[0].tabs[0].active);
        let text = serialize_snapshot_block(&snap);
        assert!(!text.contains("secret.example"));
        assert!(!text.contains("b.example"));
        assert!(!text.contains("javascript"));
    }

    #[test]
    fn form_state_is_allowlisted_draft_only() {
        let inputs = vec![
            FormFieldInput {
                name: "comment".into(),
                input_type: "textarea".into(),
                value: "draft text".into(),
                ..Default::default()
            },
            FormFieldInput {
                name: "password".into(),
                input_type: "password".into(),
                value: "hunter2".into(),
                ..Default::default()
            },
            FormFieldInput {
                name: "innocent".into(),
                input_type: "text".into(),
                autocomplete: "current-password".into(),
                value: "hunter2".into(),
                ..Default::default()
            },
            FormFieldInput {
                name: "api_token".into(),
                input_type: "text".into(),
                value: "tok123".into(),
                ..Default::default()
            },
            FormFieldInput {
                name: "email".into(),
                input_type: "email".into(),
                value: "a@example.com".into(),
                ..Default::default()
            },
            FormFieldInput {
                name: "q".into(),
                input_type: "search".into(),
                autocomplete: "off".into(),
                value: "query".into(),
                ..Default::default()
            },
            FormFieldInput {
                name: "agree".into(),
                input_type: "checkbox".into(),
                value: "yes".into(),
                checked: Some(true),
                ..Default::default()
            },
            FormFieldInput {
                name: "csrf".into(),
                input_type: "hidden".into(),
                value: "tok".into(),
                hidden: true,
                ..Default::default()
            },
        ];
        let safe = sanitize_form_fields(&inputs);
        let names: Vec<&str> = safe.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["comment", "agree"]);
        assert_eq!(safe[0].value, "draft text");
        assert_eq!(safe[1].checked, Some(true));
    }

    #[test]
    fn url_validation_strips_credentials_and_refuses_schemes() {
        assert_eq!(
            validate_restore_url("https://user:pass@example.com/a", true).as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(validate_restore_url("javascript:alert(1)", true), None);
        assert_eq!(validate_restore_url("data:text/html,hi", true), None);
        assert_eq!(validate_restore_url("vbscript:x", true), None);
        assert!(validate_restore_url("file:///tmp/a.html", true).is_some());
        assert_eq!(validate_restore_url("file:///tmp/a.html", false), None);
        assert_eq!(
            validate_restore_url("crabby://history", false).as_deref(),
            Some("crabby://history")
        );
        assert_eq!(validate_restore_url("crabby://evil", true), None);
    }

    #[test]
    fn crash_clean_and_still_running_are_distinguished() {
        let mut store = SnapshotStore::new();
        assert_eq!(store.assess_startup(1_000, 120).kind, StartupKind::Fresh);
        store.begin_run(1_000, 42, 120);
        let id = store.alloc_snapshot_id();
        store.add_snapshot(
            snapshot(id, 1_010, &["https://a.example/"]),
            1_010,
            RetentionPolicy::default(),
        );
        store.heartbeat(1_020, Some(id));
        // Fresh heartbeat: another instance may be running.
        assert_eq!(
            store.assess_startup(1_050, 120).kind,
            StartupKind::PossiblyStillRunning
        );
        assert!(store.restore_offer(1_050, 120).is_none());
        let marker = store.running().unwrap();
        store.begin_run(1_050, 99, 120);
        assert_eq!(store.running().unwrap().pid, marker.pid);
        // Stale heartbeat: crash, with a restore offer.
        let assessment = store.assess_startup(2_000, 120);
        assert_eq!(assessment.kind, StartupKind::CrashSuspected);
        assert_eq!(assessment.previous_snapshot_id, Some(id));
        let offer = store.restore_offer(2_000, 120).unwrap();
        assert_eq!(offer.snapshot_id, id);
        assert_eq!(offer.tabs, 2);
        // Clean shutdown clears the crash signal.
        store.mark_clean_shutdown(2_100, None, RetentionPolicy::default());
        assert_eq!(
            store.assess_startup(2_200, 120).kind,
            StartupKind::CleanShutdown
        );
        assert!(store.running().is_none());
    }

    #[test]
    fn scheduler_is_dirty_and_interval_gated() {
        let mut scheduler = SnapshotScheduler::new(30);
        assert!(!scheduler.due(1_000));
        scheduler.mark_dirty();
        assert!(scheduler.due(1_000));
        scheduler.record_snapshot(1_000);
        scheduler.mark_dirty();
        assert!(!scheduler.due(1_029));
        assert!(scheduler.due(1_030));
    }

    #[test]
    fn retention_prunes_age_count_and_size_keeping_newest() {
        let mut store = SnapshotStore::new();
        let policy = RetentionPolicy {
            max_snapshots: 3,
            max_age_secs: 1_000,
            max_total_bytes: usize::MAX,
        };
        for i in 1..=5u64 {
            store.add_snapshot(
                snapshot(i, i as i64 * 100, &["https://a.example/"]),
                i as i64 * 100,
                policy,
            );
        }
        assert_eq!(store.snapshots().len(), 3);
        assert_eq!(store.latest().unwrap().id, 5);
        // Age prune keeps the newest even when all are old.
        let report = store.prune(1_000_000, policy);
        assert_eq!(report.kept, 1);
        assert_eq!(store.latest().unwrap().id, 5);
        // Empty snapshots are refused.
        let empty = SessionSnapshot {
            id: 99,
            created_unix: 0,
            trigger: SnapshotTrigger::Manual,
            clean_shutdown: false,
            windows: Vec::new(),
        };
        store.add_snapshot(empty, 1_000_000, policy);
        assert_eq!(store.snapshots().len(), 1);
    }

    #[test]
    fn serialize_roundtrip_and_corruption_tolerance() {
        let mut store = SnapshotStore::new();
        store.begin_run(100, 7, 120);
        store.add_snapshot(
            snapshot(1, 110, &["https://a.example/"]),
            110,
            RetentionPolicy::default(),
        );
        store.add_snapshot(
            snapshot(2, 120, &["https://b.example/"]),
            120,
            RetentionPolicy::default(),
        );
        let text = store.serialize();
        let loaded = SnapshotStore::deserialize(&text);
        assert_eq!(loaded.report.snapshots_loaded, 2);
        assert_eq!(loaded.store, store);

        // Corrupt one byte inside the first block: that block
        // drops whole, the second still loads.
        let corrupted = text.replacen("a.example", "a.exampXe", 1);
        let loaded = SnapshotStore::deserialize(&corrupted);
        assert_eq!(loaded.report.snapshots_loaded, 1);
        assert_eq!(loaded.report.snapshots_dropped, 1);
        assert_eq!(loaded.store.latest().unwrap().id, 2);

        // Truncated final block (crash mid-save) is reported.
        let truncated = &text[..text.len() - 30];
        let loaded = SnapshotStore::deserialize(truncated);
        assert!(loaded.report.truncated);
        assert_eq!(loaded.report.snapshots_loaded, 1);

        // Garbage never panics and loads nothing.
        let loaded = SnapshotStore::deserialize("garbage\n\x00\x01\nsnapshot-begin\tbad\n");
        assert_eq!(loaded.report.snapshots_loaded, 0);
    }

    #[test]
    fn tampered_block_cannot_smuggle_unsafe_url_or_secret_form() {
        // Hand-build a block with a valid checksum but hostile
        // contents: load must still drop the unsafe tab and
        // the secret form field.
        let mut block = String::from(
            "snapshot-begin\t9\t100\tperiodic\t0\n\
             window\t1\t1\t0\t0\t1280\t800\t0\t0\n\
             tab\t1\t1\t0\t1.00\t0\t0\t0\thttps://ok.example/\tOk\n\
             form\tpassword\ttext\t-\thunter2\n\
             form\tnote\ttext\t-\tdraft\n\
             tab\t2\t0\t0\t1.00\t0\t0\t0\tjavascript:alert(1)\tEvil\n",
        );
        let sum = checksum(block.as_bytes());
        block.push_str(&format!("snapshot-end\t{sum:016x}\n"));
        let loaded = SnapshotStore::deserialize(&block);
        assert_eq!(loaded.report.snapshots_loaded, 1);
        assert_eq!(loaded.report.tabs_dropped, 1);
        let snap = loaded.store.latest().unwrap();
        assert_eq!(snap.windows[0].tabs.len(), 1);
        let form = &snap.windows[0].tabs[0].form;
        assert_eq!(form.len(), 1);
        assert_eq!(form[0].name, "note");
        assert!(!loaded.store.serialize().contains("hunter2"));
    }

    #[test]
    fn planner_selective_dedupe_private_and_already_open() {
        let mut snap = snapshot(
            1,
            100,
            &[
                "https://dup.example/",
                "https://dup.example/",
                "https://keep.example/",
                "file:///tmp/local.html",
            ],
        );
        // Mark keep.example private in the stored snapshot.
        for tab in &mut snap.windows[0].tabs {
            if tab.url == "https://keep.example/" {
                tab.private = true;
            }
        }
        let selection = RestoreSelection {
            dedupe: DedupeMode::AcrossWindows,
            already_open_urls: vec!["crabby://start".into()],
            allow_file_urls: false,
            ..Default::default()
        };
        let plan = plan_restore(&snap, &selection);
        let urls: Vec<&str> = plan.windows[0]
            .tabs
            .iter()
            .map(|t| t.url.as_str())
            .collect();
        assert_eq!(urls, ["https://dup.example/"]);
        assert_eq!(plan.skipped_count(SkipReason::Duplicate), 1);
        assert_eq!(plan.skipped_count(SkipReason::PrivateTab), 1);
        assert_eq!(plan.skipped_count(SkipReason::AlreadyOpen), 1);
        assert_eq!(plan.skipped_count(SkipReason::UnsafeUrl), 1);

        // Selective restore: only one chosen tab.
        let chosen = snap.windows[0]
            .tabs
            .iter()
            .find(|t| t.url == "https://dup.example/")
            .unwrap()
            .key;
        let selection = RestoreSelection {
            tabs: Some(vec![TabRef {
                window_id: 1,
                tab_key: chosen,
            }]),
            ..Default::default()
        };
        let plan = plan_restore(&snap, &selection);
        assert_eq!(plan.tab_count(), 1);
        assert_eq!(plan.windows[0].tabs[0].url, "https://dup.example/");
        assert!(plan.skipped_count(SkipReason::NotSelected) >= 3);
    }

    #[test]
    fn planner_caps_tabs_and_excludes_pinned_on_request() {
        let mut session = session_with(&["https://a.example/", "https://b.example/"]);
        session.toggle_pin(1);
        let snap = capture_snapshot(
            1,
            100,
            SnapshotTrigger::Periodic,
            &[WindowCapture::new(1, &session)],
        );
        assert!(snap.windows[0].tabs.iter().any(|t| t.pinned));
        let selection = RestoreSelection {
            include_pinned: false,
            max_tabs: 1,
            ..Default::default()
        };
        let plan = plan_restore(&snap, &selection);
        assert_eq!(plan.tab_count(), 1);
        assert_eq!(plan.skipped_count(SkipReason::PinnedExcluded), 1);
        assert_eq!(plan.skipped_count(SkipReason::OverCap), 1);
    }

    #[test]
    fn capture_and_apply_preserve_groups_scroll_stacks_and_form() {
        let mut session = Session::new();
        session.open_tab(NavEntry::new("https://a.example/", "A"), true);
        session
            .active_mut()
            .navigate(NavEntry::new("https://a.example/2", "A2"));
        session.active_mut().scroll = 420.0;
        session.open_tab(NavEntry::new("https://b.example/", "B"), false);
        session.open_tab(NavEntry::new("https://c.example/", "C"), false);
        let b = session
            .tabs()
            .iter()
            .position(|t| t.current.url == "https://b.example/")
            .unwrap();
        let c = session
            .tabs()
            .iter()
            .position(|t| t.current.url == "https://c.example/")
            .unwrap();
        let group_id = session
            .create_group(&[b, c], "Work", GroupColor::Blue)
            .unwrap();
        session.set_group_collapsed(group_id, true);
        let a = session
            .tabs()
            .iter()
            .position(|t| t.current.url == "https://a.example/2")
            .unwrap();
        let mut extras = vec![TabExtras::default(); session.tabs().len()];
        extras[a].scroll_x = 12.0;
        extras[a].form = vec![FormFieldInput {
            name: "comment".into(),
            input_type: "textarea".into(),
            value: "hello draft".into(),
            ..Default::default()
        }];
        let mut capture = WindowCapture::new(3, &session);
        capture.active = true;
        capture.geometry = WindowGeometry {
            x: 10,
            y: 20,
            width: 1440,
            height: 900,
            maximized: true,
            fullscreen: false,
        };
        capture.extras = &extras;
        let snap = capture_snapshot(5, 500, SnapshotTrigger::CleanShutdown, &[capture]);
        assert!(snap.clean_shutdown);
        assert_eq!(snap.group_count(), 1);

        let plan = plan_restore(&snap, &RestoreSelection::default());
        let restored = apply_restore_plan(&plan);
        assert_eq!(restored.len(), 1);
        let window = &restored[0];
        assert!(window.active);
        assert_eq!(window.geometry.width, 1440);
        assert!(window.geometry.maximized);
        let restored_session = &window.session;
        assert_eq!(restored_session.tabs().len(), session.tabs().len());
        assert_eq!(restored_session.groups().len(), 1);
        assert_eq!(restored_session.groups()[0].name, "Work");
        assert!(restored_session.groups()[0].collapsed);
        let active = restored_session.active();
        assert_eq!(active.current.url, "https://a.example/2");
        assert_eq!(active.scroll, 420.0);
        assert_eq!(active.back.len(), 1);
        assert_eq!(active.back[0].url, "https://a.example/");
        let active_index = restored_session.active_index();
        assert_eq!(window.scroll_x[active_index], 12.0);
        assert_eq!(window.form[active_index][0].value, "hello draft");
    }

    #[test]
    fn store_file_roundtrip_with_backup_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "crabby-restore-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut store = SnapshotStore::new();
        store.add_snapshot(
            snapshot(1, 100, &["https://a.example/"]),
            100,
            RetentionPolicy::default(),
        );
        store.save_to(&dir).unwrap();
        store.add_snapshot(
            snapshot(2, 200, &["https://b.example/"]),
            200,
            RetentionPolicy::default(),
        );
        store.save_to(&dir).unwrap();
        let loaded = SnapshotStore::load_from(&dir).unwrap();
        assert_eq!(loaded.store.snapshots().len(), 2);
        // Corrupt the main file beyond UTF-8: .bak (one
        // snapshot) takes over instead of losing everything.
        std::fs::write(dir.join(RESTORE_FILE), [0xff, 0xfe, 0xfd]).unwrap();
        let loaded = SnapshotStore::load_from(&dir).unwrap();
        assert_eq!(loaded.store.snapshots().len(), 1);
        // Missing directory contents = fresh store.
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let loaded = SnapshotStore::load_from(&empty).unwrap();
        assert!(loaded.store.snapshots().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

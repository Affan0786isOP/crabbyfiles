//! Crabby Quick Settings + System Tray core: quick toggles
//! (Wi-Fi, Bluetooth, airplane, Do Not Disturb, night light,
//! dark mode), brightness/volume sliders, battery and power
//! profile, a StatusNotifierItem tray registry model, the
//! calendar/clock flyout date math, real Linux /proc + /sys
//! readouts, and a semantic agent API with permissions, audit
//! and undo. Toggle groups, quantized slider stepping, daily
//! night-light/DND schedules (planning only), an accessibility /
//! focus-order model, tray pinning/search with hostile-input
//! sanitization, and persistence recovery (duplicate/malformed
//! records, v0 migration, non-UTF-8 damage) round out the shell
//! surface.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a three-tab window (Quick Settings / Tray / Calendar) on
//! the shared Crabby UI engine.
//!
//! Honest limits: readouts are real where /proc and /sys expose
//! them and labelled unavailable where they do not (volume,
//! and battery/backlight/Bluetooth in most VMs). System
//! mutations are plan + confirm into the real backend executor
//! (`backend`): allowlisted unprivileged argv only, never sudo,
//! sysfs brightness, and the model updates only when the
//! backend actually applied (dry-run and failure are reported
//! honestly, hardware untouched). The tray is the SNI registry model;
//! the D-Bus watcher/host transport is crabby-shell integration.

pub mod agent;
pub mod backend;
pub mod model;
pub mod persist;
pub use crabby_suite_ui::png;
pub mod probe;
pub mod reconcile;
pub mod tray;

pub use agent::{
    ActionInfo, AgentApi, AgentPermissions, AuditEntry, StateSnapshot, MAX_AUDIT_ENTRIES,
    MAX_UNDO_ENTRIES,
};
pub use backend::{
    argv_for_change, brightness_value, execute_and_apply, execute_plan, find_backlight,
    write_brightness, BackendOutcome, CommandRunner, RunnerError, SystemRunner, ALLOWED_PROGRAMS,
};
pub use model::{
    add_months, civil_from_unix, days_in_month, month_grid, next_focus, weekday, AccessNode,
    AccessRole, Battery, CalCell, Change, Civil, DaySchedule, GroupState, MutationPlan,
    PowerProfile, QuickState, ScheduleStatus, Slider, Toggle, ToggleGroup, MINUTES_PER_DAY, MONTHS,
    WEEKDAYS, WEEKDAYS_SHORT,
};
pub use persist::{
    deserialize as deserialize_state, deserialize_bytes as deserialize_state_bytes, load_state,
    save_state, serialize as serialize_state, MAX_LINE_CHARS, MAX_STORE_BYTES, MAX_STORE_LINES,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use probe::{probe_linux, Probe, Readout};
pub use tray::{
    demo_registry, TrayCategory, TrayItem, TrayRegistry, TrayStatus, ITEM_INTERFACE, MAX_ID_CHARS,
    MAX_MENU_ITEMS, MAX_MENU_ITEM_CHARS, MAX_TITLE_CHARS, MAX_TOOLTIP_CHARS, MENU_INTERFACE,
    WATCHER_PATH, WATCHER_SERVICE,
};

pub use reconcile::{
    can_turn_on, desired_observations, desired_slider_observations, project_state, reconcile,
    DisplayState, ObservedState, ReconcileAction, ReconcileConfig, ReconcilePlan,
    SliderObservation, TileObservation, TileReconciliation, TileSource, DEFAULT_SLIDER_TOLERANCE,
    DEFAULT_STALE_AFTER_SECS, MAX_TILE_OBSERVATIONS,
};

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Local UTC offset in minutes: env CRABBY_TZ_OFFSET_SECS, else
/// the system `date +%z`, else UTC. (Same approach as
/// crabby-clock; no timezone database, fixed offset only.)
pub fn discover_offset_min() -> i32 {
    if let Ok(v) = std::env::var("CRABBY_TZ_OFFSET_SECS") {
        if let Ok(secs) = v.parse::<i32>() {
            return secs / 60;
        }
    }
    if let Ok(out) = std::process::Command::new("date").arg("+%z").output() {
        let s = String::from_utf8_lossy(&out.stdout);
        let s = s.trim();
        if s.len() == 5 {
            let sign = if s.starts_with('-') { -1 } else { 1 };
            if let (Ok(h), Ok(m)) = (s[1..3].parse::<i32>(), s[3..5].parse::<i32>()) {
                return sign * (h * 60 + m);
            }
        }
    }
    0
}

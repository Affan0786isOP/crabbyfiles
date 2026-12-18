//! Crabby Widgets core: the widget board model (clock,
//! calendar, weather, system, notes/to-do, media, battery,
//! network), grid packing, shell focus/accessibility/layout
//! diagnostics, JSON persistence, real Linux
//! `/proc` + `/sys` readouts, honest stub providers for
//! weather and media, and a semantic agent API with
//! deny-by-default permissions, confirmation and audit.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a widget board window on the shared Crabby UI engine.
//!
//! Honest limits: weather and media have no provider/session
//! backend connected yet and say so in-product rather than
//! showing invented data; system/battery/network readouts are
//! real on Linux and labelled unavailable elsewhere; times
//! use a fixed UTC offset (no timezone database / DST); the
//! agent API is a library facade, not a network endpoint.

pub mod agent;
pub mod board_geometry;
pub mod board_history;
pub mod media;
pub mod model;
pub mod persist;
pub mod scheduler;
pub mod shell;
pub mod source_policy;
pub use crabby_suite_ui::png;
pub mod suite_data;
pub mod system;
pub mod time;
pub mod weather;

pub use agent::{
    ActionInfo, AgentApi, AgentPermissions, AuditEntry, ConfigPatch, MAX_AUDIT_ENTRIES,
};
pub use board_geometry::{
    best_columns, drag_insertion_index, geometric_neighbour, hit_test, hole_report,
    layout_equivalent, size_for_drag, BoardGeometry, CardRect, GridDirection, HoleReport,
    PointerHit, ScrollMetrics,
};
pub use board_history::{
    diff_boards, repair_selection_after_restore, replace_with_preset, BoardDiff, BoardHistory,
    BoardPreset, MAX_HISTORY_DEPTH,
};
pub use media::{
    format_track_time, MediaProvider, MediaSession, MediaState, PlaybackState, StubMediaProvider,
};
pub use model::{
    Board, Placement, RefreshState, TodoItem, WidgetConfig, WidgetInstance, WidgetKind, WidgetSize,
    BOARD_COLUMNS, MAX_BOARD_COLUMNS, MAX_LOCATION_CHARS, MAX_NOTE_CHARS, MAX_TITLE_CHARS,
    MAX_TODOS, MAX_TODO_CHARS, MAX_WIDGETS, MAX_WIDGET_ID,
};
pub use persist::{
    default_store_path, default_store_path_from, deserialize_board, load_board,
    load_board_or_recover, save_board, serialize_board, BoardLoad, MAX_STORE_BYTES,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use scheduler::{Freshness, RefreshScheduler, MAX_ERROR_CHARS};
pub use shell::{
    access_descriptors, board_health, compaction_suggestion, focus_order, layout_report,
    move_focus, repair_selection, scroll_offset_for_row, validate_placements, BoardHealth,
    FocusDirection, LayoutReport, WidgetAccess,
};
pub use source_policy::{
    age_label, classify_failure, display_policy, source_class, source_health, BreakerState,
    DisplayPolicy, FailureClass, SourceClass, SourceGuard, SourceGuards, SourceHealth,
};
pub use suite_data::{
    load_suite_data, parse_calendar_ics, parse_clock_alarms, parse_notes_store, CalendarSummary,
    ClockSummary, NextAlarm, NotesSummary, Source, SuiteData, SuitePaths, UpcomingEvent,
};
pub use system::{
    cpu_busy_percent, format_bytes, parse_battery, parse_cpu_count, parse_cpu_times, parse_loadavg,
    parse_meminfo, parse_net_dev, parse_uptime, primary_interface, read_snapshot, BatteryInfo,
    CpuTimes, MemoryInfo, NetInterface, SystemSnapshot,
};
pub use time::{
    civil_from_unix, days_in_month, discover_offset_min, first_weekday_of_month, format_date_long,
    format_date_short, format_duration_secs, format_month_year, format_offset, format_time,
    unix_from_civil, Civil, OffsetSource,
};
pub use weather::{
    format_temp, StubWeatherProvider, WeatherProvider, WeatherReading, WeatherState,
};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

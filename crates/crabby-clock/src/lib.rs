//! Crabby Clock core: civil time conversion, DST rule engine
//! for world-clock cities, stopwatch with laps, countdown
//! timers, focus (pomodoro) cycles, repeating alarms with
//! snooze, alarm/timer/focus persistence, and a semantic
//! agent API with permissions and audit.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a tabbed clock window on the shared Crabby UI engine.
//!
//! Leap-2 adds schedule planning: multi-occurrence alarm
//! previews, timer finish projection across repeat cycles,
//! a back-to-back focus plan, DST transition lists, and
//! civil dawn/dusk plus solar noon in the daylight summary.
//!
//! Leap-3 adds insight and interchange: stopwatch lap
//! insights (median/p90/consistency/trend, rankings,
//! projected finish range), a snooze-escalation policy,
//! alarm collision detection, named interval programs,
//! daily focus-goal progress, iCalendar alarm export, a
//! multi-day meeting-overlap finder, an hour-by-hour
//! conversion table, and offset-difference labels — all
//! read-gated through the agent facade.
//!
//! Honest limits: DST is a current-rules engine, not a full
//! timezone database (see `dst`), alarms ring only while the
//! app runs, a focus phase that ends while the app is closed
//! completes only that one phase (no cascading breaks), and
//! the agent API is a library facade, not a network endpoint.

pub mod agent;
pub mod dst;
pub mod model;
pub mod persist;
pub mod solar;
pub mod strings;
pub use crabby_suite_ui::png;
pub mod time;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, CityDetail, HealthInfo};
pub use dst::{
    business_overlap, cities_by_offset, conversion_table, effective_offset, is_dst,
    minutes_until_transition, next_business_overlap, next_transition, next_transitions,
    offset_difference_label, offset_difference_min, resolve_local, rule_for_city,
    transitions_between, ConversionRow, DstRule, LocalResolution,
};
pub use model::{
    alarm_collisions, alarm_ics, alarms_ics, day_part, fold_search_text, missed_alarms,
    parse_duration, pinned_first, relative_day_label, search_cities, upcoming_alarms, Alarm,
    AlarmCollision, CountdownTimer, DayPart, FocusGoalProgress, FocusPhase, FocusPlanEntry,
    FocusSession, IntervalProgram, IntervalSegment, Lap, LapInsights, SnoozePolicy, Stopwatch,
    TimerState, WorldCity, MAX_INTERVAL_SEGMENTS, MAX_PLAN_ENTRIES, TIMER_PRESETS, WORLD_CITIES,
};
pub use persist::{
    backup_path, deserialize_alarms, deserialize_store, deserialize_store_at, load_alarms,
    load_store, load_store_at, save_alarms, save_store, save_store_full, serialize_alarms,
    serialize_store, serialize_store_full, ClockPrefs, Store, MAX_STORE_BYTES,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use solar::{
    daylight_summary, daylight_summary_at, format_sun_minute, sun_times, sun_times_at,
    DaylightSummary, SunTimes,
};
pub use strings::{Locale, Strings};
pub use time::{
    civil_from_unix, discover_offset_min, format_date_long, format_duration_ms, format_offset,
    format_relative_secs, format_remaining, format_time, parse_hhmm, unix_from_civil, Civil,
    OffsetSource,
};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Wall-clock Unix milliseconds.
pub fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

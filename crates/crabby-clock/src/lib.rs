//! Crabby Clock core: civil time conversion with fixed UTC
//! offsets, stopwatch with laps, countdown timers, repeating
//! alarms with snooze, a world-clock city list, alarm
//! persistence, and a semantic agent API with permissions and
//! audit.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! is a tabbed clock window on the shared Crabby UI engine.
//!
//! Honest limits: no timezone database (fixed standard-time
//! offsets, DST not applied), alarms ring only while the app
//! runs, and the agent API is a library facade, not a network
//! endpoint.

pub mod agent;
pub mod model;
pub mod persist;
pub use crabby_suite_ui::png;
pub mod time;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry};
pub use model::{
    day_part, relative_day_label, Alarm, CountdownTimer, DayPart, Lap, Stopwatch, TimerState,
    WorldCity, TIMER_PRESETS, WORLD_CITIES,
};
pub use persist::{deserialize_alarms, load_alarms, save_alarms, serialize_alarms};
pub use png::{encode_png_argb, encode_png_rgba};
pub use time::{
    civil_from_unix, discover_offset_min, format_date_long, format_duration_ms, format_offset,
    format_remaining, format_time, parse_hhmm, unix_from_civil, Civil, OffsetSource,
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

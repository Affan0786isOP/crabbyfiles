//! Crabby Widgets core: desktop widget board placement plus
//! clock, calendar, weather-stub, system-stats and notes widget
//! models, and a deny-by-default semantic agent API.
//!
//! Pure Rust, no new dependencies. The GUI binary (`main.rs`)
//! renders the board on the shared Crabby UI engine.
//!
//! Honest labels: weather is fixed sample data (no weather
//! service is wired) and says so on the widget face; system
//! stats are real memory/uptime from Linux `/proc` when readable
//! and labelled sample data otherwise; the note is local only,
//! not synced anywhere.

pub mod agent;
pub mod model;
pub mod png;
pub mod time;

pub use agent::{ActionInfo, AgentApi, AgentPermissions, AuditEntry, WidgetsSnapshot};
pub use model::{
    days_in_month, format_uptime, month_grid, parse_meminfo, parse_uptime, Board, CalendarWidget,
    ClockWidget, Condition, DayForecast, NotesWidget, StatsHistory, StatsSample, WeatherWidget,
    WidgetInstance, WidgetKind, WidgetSize, NOTE_MAX_CHARS,
};
pub use png::{encode_png_argb, encode_png_rgba};
pub use time::{
    civil_from_unix, discover_offset_min, format_date_long, format_time, Civil, OffsetSource,
};

/// Wall-clock Unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

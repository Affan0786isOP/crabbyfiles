//! Crabby Calendar core: event model, recurrence expansion,
//! month/week/day/agenda view models, reminders, multiple coloured
//! calendars, search, ICS import/export, CalDAV protocol +
//! sync planner (`caldav`, transport supplied by host), local persistence
//! (`persist`: atomic, lossless store file), and a semantic agent
//! facade (`agent`: permissions, confirmation, audit).
//!
//! Pure std (no new dependencies); the binary (`main.rs`) renders
//! this with the Crabby UI engine (own platform/render/text/theme
//! crates, no frameworks, no webview).
//!
//! Timezone model is deliberately honest: UTC, fixed offsets, and
//! floating wall time are exact; named IANA zones imported from ICS
//! are preserved but labelled offset-unresolved until a tz database
//! lands (see [`datetime::TimeZone`]).

pub mod agent;
pub mod caldav;
pub mod datetime;
pub mod demo;
pub mod exceptions;
pub mod ics;
pub mod model;
pub mod persist;
pub use crabby_suite_ui::png;
pub mod views;

pub use agent::{
    ActionInfo as AgentActionInfo, AgentApi, AgentPermissions, AuditEntry as AgentAuditEntry,
    EventSummary,
};
pub use caldav::{
    calendar_list_request, calendar_multiget_request, calendar_query_request, classify_status,
    parse_multistatus, plan_sync, CalDavRequest, LocalState, MultiStatus, RemoteResource,
    ResponseClass, ServerUrl, SyncAction,
};
pub use exceptions::{
    cancel_occurrence, detach_occurrence, excluded_occurrences, recurrence_summary,
    restore_occurrence, DetachedOccurrence, ExceptionError, OccurrenceEdit, RecurrenceSummary,
};
pub use datetime::{Date, DateTime, TimeOfDay, TimeZone, TzKind, Weekday};
pub use ics::{parse_ics, write_ics, IcsError, IcsImport};
pub use model::{
    Calendar, CalendarStore, Event, EventStatus, Frequency, Occurrence, RecurrenceRule, Reminder,
    ReminderAction, ReminderDue, WeekdayRule,
};
pub use persist::{deserialize_store, load_store, save_store, serialize_store, StoreError};
pub use png::encode_png_argb;
pub use views::{agenda_view, day_view, month_view, week_view, ViewKind};

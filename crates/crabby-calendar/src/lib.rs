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
//! floating wall time are exact; common named IANA zones convert
//! with embedded DST rules ([`tz`]); a `VTIMEZONE` definition in
//! an imported document resolves its `TZID` from its own
//! observance rules ([`vtimezone`]); and named zones with neither
//! are preserved but labelled offset-unresolved (see
//! [`datetime::TimeZone`]). Reminder delivery state lives in
//! [`reminders`]; CalDAV sync-session bookkeeping in
//! [`sync_session`].

pub mod agent;
pub mod availability;
pub use availability::{
    availability_events_from_store_assuming_utc, merge_time_spans, plan_availability,
    AvailabilityConfig, AvailabilityError, AvailabilityEvent, AvailabilityPlan, AvailabilityReport,
    AvailabilitySlot, AvailabilityStatus, DailyWindow, SlotRank, TimeSpan,
    MAX_AVAILABILITY_BUFFER_MINUTES, MAX_AVAILABILITY_CANDIDATES,
    MAX_AVAILABILITY_DURATION_MINUTES, MAX_AVAILABILITY_EVENTS, MAX_AVAILABILITY_HORIZON_DAYS,
    MAX_AVAILABILITY_SLOTS, MAX_DAILY_WINDOWS,
};
pub mod caldav;
pub mod caldav_sync;
pub mod conflict_planner;
pub use conflict_planner::{
    apply_resolution, audit_conflicts, day_loads, planner_events_from_store, suggest_resolutions,
    CalendarLoad, ConflictAudit, ConflictCluster, ConflictPlannerConfig, ConflictSeverity, DayLoad,
    OverlapPair, PlannerEvent, ResolutionKind, ResolutionSuggestion, MAX_ALTERNATIVES,
    MAX_PLANNER_EVENTS,
};
pub mod datetime;
pub mod demo;
pub mod exceptions;
pub mod i18n;
pub mod ics;
pub mod itip;
pub use itip::{
    accept_counter, apply_itip, apply_proposal, build_add, build_cancel, build_cancel_document,
    build_counter, build_decline_counter, build_imip_body, build_publish, build_refresh,
    build_refresh_request, build_request, event_changes, extract_imip, extract_method,
    imip_subject, parse_itip, plan_itip, ItipAction, ItipMessage, ItipMethod, ItipOutcome,
    ItipProposal, ProposalKind as ItipProposalKind, MAX_ITIP_BYTES, MAX_ITIP_EVENTS,
};
pub mod outbound;
pub use outbound::{
    attendee_line_with_scheduling, build_add_document, build_cancel_occurrence_document,
    build_counter_document, build_decline_counter_document, build_outbound_document,
    build_publish_document, classify_change, documents_for_plan, freebusy_from_schedule_response,
    freebusy_query_request, inbox_query_request, is_plausible_address, known_status_description,
    normalize_outbound_address, parse_attendee_scheduling, parse_request_status,
    parse_schedule_response, parse_scheduling_discovery, parse_valarm_details, partition_addresses,
    plan_email_alarms, plan_outbound, safe_attach_uri, schedule_post_request, schedule_tag_header,
    scheduling_discovery_request, validate_alarm_detail, AlarmDetail, AttendeeScheduling,
    ChangeKind, EmailAlarmDraft, EmailAlarmPlan, OutboundAction, OutboundPlan, RecipientPlan,
    RequestStatus, ScheduleAgent, ScheduleRecipientResult, SchedulingEndpoints,
    MAX_EMAIL_ALARM_DRAFTS, MAX_OUTBOUND_RECIPIENTS, MAX_SCHEDULE_RESPONSE_BYTES,
    MAX_SCHEDULE_RESULTS, MAX_VALARM_DETAILS,
};
pub mod journal;
pub use journal::{
    journal_between, journal_category_counts, journal_on, journal_streak_days, parse_journal,
    search_journal, sorted_journal, write_journal_ics, JournalEntry, JournalStatus,
};
pub mod model;
pub mod persist;
pub mod presence;
pub use presence::{
    audit_focus, countdown_label, day_brief, focus_blocks_between, next_focus_block, next_up,
    ooo_conflicts, parse_presence, plan_invite_during_ooo, serialize_presence, DayBrief,
    FocusAudit, FocusBlock, FocusIntrusion, FocusWindow, InviteDecision, InvitePlan,
    LocationCounts, LocationSchedule, OooDeclinePolicy, OutOfOffice, PresenceProfile,
    WorkingLocation, MAX_FOCUS_WINDOWS, MAX_LOCATION_OVERRIDES, MAX_OOO_BLOCKS,
};
pub mod reminders;
pub mod scheduling;
pub use scheduling::{
    availability_from_freebusy, availability_from_store_assuming_utc, explain_slot,
    find_meeting_slots, merge_busy_periods, parse_freebusy, write_freebusy_document,
    zone_supports_scheduling, AttendeeAvailability, AttendeeState, AttendeeVerdict, BusyPeriod,
    FbType, FreeBusyDocument, HoldBook, HoldStatus, SchedulingAssistantModel, SchedulingRequest,
    SchedulingRow, SlotCandidate, TentativeHold, MAX_ATTENDEES, MAX_BUSY_PERIODS_PER_ATTENDEE,
    MAX_CANDIDATES_EVALUATED, MAX_FREEBUSY_BYTES, MAX_FREEBUSY_COMPONENTS, MAX_FREEBUSY_PERIODS,
    MAX_HOLDS, MAX_SCHEDULING_WINDOW_DAYS, MAX_SLOTS_RETURNED,
};
pub mod series_split;
pub use series_split::{
    plan_series_split, split_series, SeriesSplit, SeriesSplitPlan, SplitError, SplitResult,
    MAX_SPLIT_COUNTED_OCCURRENCES, MAX_SPLIT_ID_BYTES, MAX_SPLIT_MIGRATED,
};
pub mod sharing;
pub use sharing::{
    apply_rsvp, attendees_of, build_rsvp_reply, find_conflicts, parse_attendee_line, redact_event,
    rsvp_tally, store_attendee_states, write_freebusy, Attendee, AttendeeRole, Conflict, CutType,
    PartStat, RsvpTally, ShareGrant, ShareList, SharePermission,
};
pub mod sync_session;
pub mod tasks;
pub use tasks::{
    busy_minutes_in_working_hours, find_free_slots, overdue_tasks, parse_tasks, plan_task_sync,
    ready_tasks, sorted_tasks, task_blocked_by, task_content_hash, task_dependency_cycles,
    task_resource_href, tasks_due_between, tasks_due_on, write_tasks_ics, FreeSlot,
    RemoteTaskResource, Task, TaskRelType, TaskRelation, TaskStatus, TaskSyncAction, WorkingHours,
    MAX_TASK_RECURRENCE_DATES, MAX_TASK_RELATIONS,
};
pub mod transition_planner;
pub use transition_planner::{
    classify_location, normalize_location, plan_transitions, transition_events_from_store,
    validate_transition_config, BufferBlock, BufferKind, ClassifiedLocation, LegSeverity,
    LocationKind, ProposalKind, TransitionConfig, TransitionDiagnostic, TransitionEvent,
    TransitionLeg, TransitionPlan, TransitionProposal, TransitionReport, TransitionSeverity,
    TravelOverride, TravelSource, MAX_LOCATION_CHARS, MAX_PREP_MINUTES, MAX_TRANSITION_EVENTS,
    MAX_TRANSITION_GAP_MINUTES, MAX_TRAVEL_MINUTES, MAX_TRAVEL_MODE_CHARS, MAX_TRAVEL_OVERRIDES,
};
pub mod tz;
pub mod vavailability;
pub use vavailability::{
    combined_free_spans, parse_vavailability, write_vavailability_ics, AvailabilityDoc,
    AvailablePeriod, BusyType, MAX_AVAILABLE_PERIODS, MAX_AVAILABILITY_DOCS,
};
pub mod vtimezone;
pub use crabby_suite_ui::png;
pub mod views;

pub use agent::{
    ActionInfo as AgentActionInfo, AgentApi, AgentPermissions, AuditEntry as AgentAuditEntry,
    AvailabilitySummary, EventSummary, FreeBusySummary, Invitation, JournalSummary,
    TaskDependencySummary, TaskOccurrenceSummary,
};
pub use caldav::{
    calendar_list_request, calendar_multiget_request, calendar_query_request,
    calendar_sync_token_request, classify_status, parse_multistatus, plan_sync,
    sync_collection_request, CalDavRequest, LocalState, MultiStatus, RemoteResource, ResponseClass,
    ServerUrl, SyncAction,
};
pub use caldav_sync::{
    event_content_hash, events_content_hash, parse_http_response, sync_once as caldav_sync_once,
    CalDavResponse, CalDavTransport, HttpsTransport, SyncReport as CalDavSyncReport,
};
pub use datetime::{
    Date, DateTime, GapPolicy, OverlapPolicy, TimeOfDay, TimeZone, TzKind, Weekday,
};
pub use exceptions::{
    cancel_occurrence, detach_occurrence, excluded_occurrences, recurrence_summary,
    restore_occurrence, DetachedOccurrence, ExceptionError, OccurrenceEdit, RecurrenceSummary,
};
pub use i18n::LocaleNames;
pub use ics::{
    merge_import, parse_ics, parse_vtimezone, write_ics, write_invitation_ics, write_vtimezone,
    IcsError, IcsImport, MergeReport, MAX_ICS_BYTES, MAX_ICS_EVENTS,
};
pub use model::{
    format_interval_seconds, Calendar, CalendarStore, Event, EventStatus, Frequency, Occurrence,
    RecurrenceRule, Reminder, ReminderAction, ReminderDue, ReminderRepeat, ReminderTrigger,
    WeekdayRule, MAX_OCCURRENCES_PER_EVENT_QUERY, MAX_REMINDER_LEAD_MINUTES, MAX_REMINDER_REPEATS,
    MAX_REMINDER_REPEAT_INTERVAL_SECONDS,
};
pub use persist::{
    app_data_dir, default_store_path, deserialize_store, deserialize_store_with_meta, load_store,
    load_store_with_meta, resolve_app_data_dir, save_store, save_store_with_meta, serialize_store,
    serialize_store_with_meta, CalDavMeta, StoreError, StoreMeta,
};
pub use png::encode_png_argb;
pub use reminders::{ReminderEngine, ReminderKey, ReminderState, SnoozePreset};
pub use sync_session::{ConflictChoice, SyncOutcome, SyncSession};
pub use tz::{known_zone_ids, WallResolution, ZoneOffset};
pub use views::{agenda_view, day_view, month_view, week_view, year_view, ViewKind, YearView};
pub use vtimezone::{
    format_utc_offset, parse_utc_offset, Observance, ObservanceKind, VTimeZone, VtzOffset,
    VtzTransition, VtzWallResolution,
};

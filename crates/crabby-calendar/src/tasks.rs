//! Calendar Leap-3: tasks (RFC 5545 `VTODO`) and free-slot
//! planning.
//!
//! Until now `VTODO` components arriving over CalDAV or in an
//! imported `.ics` were skipped (handled, not failures — but
//! also not shown). This module gives them a real model:
//! bounded parse/write of `VTODO` inside a `VCALENDAR`, status /
//! priority / percent-complete, due-date queries (overdue,
//! due today, upcoming), and completion transitions. Unknown
//! properties are preserved verbatim in `extra` so a round-trip
//! never silently drops server data; nested `VALARM`s are
//! counted and preserved as raw lines for the same reason.
//!
//! Leap-5: `VTODO` recurrence. An `RRULE` on a task is modelled
//! (it previously round-tripped unmodelled inside `extra`):
//! parse/write through the same RRULE text as events, next-
//! occurrence queries, and complete-and-advance (completing one
//! instance yields the next instance with DTSTART/DUE shifted
//! and COUNT decremented, per RFC 5545 recurring-VTODO
//! practice). Honest limits: library model only, like the rest
//! of this module — no GUI surface and no CalDAV task-collection
//! wiring yet; EXDATE/RDATE on tasks are not modelled and stay
//! in `extra` verbatim.
//!
//! Free-slot planning answers "when can we meet for N minutes
//! inside working hours?" from the store's merged free/busy
//! spans — deterministic, bounded, and honest about the frame:
//! all times are wall-clock in the caller's frame, matching
//! [`crate::model::CalendarStore::free_busy`].

use crate::datetime::{Date, DateTime, Weekday};
use crate::ics::{escape_text, format_rrule, parse_rrule, unescape_text};
use crate::model::{CalendarStore, Event, RecurrenceRule};

/// Bounds (Leap-2 discipline): a hostile `.ics` cannot grow
/// memory without limit through the task path either.
pub const MAX_TASKS: usize = 4096;
pub const MAX_TASK_TEXT: usize = 8192;
pub const MAX_TASK_EXTRA_LINES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    NeedsAction,
    InProcess,
    Completed,
    Cancelled,
}

impl TaskStatus {
    pub fn ics_name(self) -> &'static str {
        match self {
            TaskStatus::NeedsAction => "NEEDS-ACTION",
            TaskStatus::InProcess => "IN-PROCESS",
            TaskStatus::Completed => "COMPLETED",
            TaskStatus::Cancelled => "CANCELLED",
        }
    }
    pub fn from_ics_name(s: &str) -> Option<TaskStatus> {
        match s.trim().to_ascii_uppercase().as_str() {
            "NEEDS-ACTION" => Some(TaskStatus::NeedsAction),
            "IN-PROCESS" => Some(TaskStatus::InProcess),
            "COMPLETED" => Some(TaskStatus::Completed),
            "CANCELLED" => Some(TaskStatus::Cancelled),
            _ => None,
        }
    }
    pub fn is_open(self) -> bool {
        matches!(self, TaskStatus::NeedsAction | TaskStatus::InProcess)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub uid: String,
    pub calendar_id: String,
    pub summary: String,
    pub description: String,
    pub location: String,
    pub status: TaskStatus,
    /// RFC 5545 priority 0 (undefined) ..= 9 (lowest); 1 highest.
    pub priority: u8,
    /// 0..=100.
    pub percent_complete: u8,
    pub due: Option<DateTime>,
    pub due_all_day: bool,
    pub starts: Option<DateTime>,
    pub completed_at: Option<DateTime>,
    pub categories: Vec<String>,
    /// RFC 5545 `RRULE` (Leap-5). The recurrence set is
    /// anchored at `starts` when present, else at `due`;
    /// completing an instance advances both by the occurrence
    /// delta (see [`Task::complete_recurring`]).
    pub recurrence: Option<RecurrenceRule>,
    /// Unknown properties / nested components, verbatim lines,
    /// re-emitted on write (bounded).
    pub extra: Vec<String>,
}

impl Task {
    pub fn new(
        uid: impl Into<String>,
        calendar_id: impl Into<String>,
        summary: impl Into<String>,
    ) -> Task {
        Task {
            uid: uid.into(),
            calendar_id: calendar_id.into(),
            summary: summary.into(),
            description: String::new(),
            location: String::new(),
            status: TaskStatus::NeedsAction,
            priority: 0,
            percent_complete: 0,
            due: None,
            due_all_day: false,
            starts: None,
            completed_at: None,
            categories: Vec::new(),
            recurrence: None,
            extra: Vec::new(),
        }
    }

    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.uid.trim().is_empty() {
            problems.push("task uid is empty".into());
        }
        if self.summary.trim().is_empty() {
            problems.push("task summary is empty".into());
        }
        if self.priority > 9 {
            problems.push(format!("priority {} out of range 0..=9", self.priority));
        }
        if self.percent_complete > 100 {
            problems.push(format!(
                "percent-complete {} out of range 0..=100",
                self.percent_complete
            ));
        }
        if self.status == TaskStatus::Completed && self.percent_complete != 100 {
            problems.push("completed task should be 100% complete".into());
        }
        if let (Some(start), Some(due)) = (self.starts, self.due) {
            if due < start {
                problems.push("task due before its start".into());
            }
        }
        if self.recurrence.is_some() && self.starts.is_none() && self.due.is_none() {
            problems.push("recurring task needs a DTSTART or DUE to anchor the RRULE".into());
        }
        if let Some(rule) = &self.recurrence {
            if rule.interval == 0 {
                problems.push("task recurrence interval must be >= 1".into());
            }
            if rule.count == Some(0) {
                problems.push("task recurrence count must be >= 1".into());
            }
            if rule.count.is_some() && rule.until.is_some() {
                problems.push("task recurrence must not carry both COUNT and UNTIL".into());
            }
        }
        problems
    }

    /// Anchor the recurrence set hangs from: DTSTART when
    /// present, else DUE (RFC 5545 recurring VTODOs anchor at
    /// DTSTART; a DUE-only task is the common client shape).
    pub fn recurrence_anchor(&self) -> Option<DateTime> {
        self.starts.or(self.due)
    }

    /// Occurrence anchors of the recurrence set in
    /// `[from, to)`, chronological. Empty for a non-recurring
    /// or unanchored task. Bounded by the same per-event
    /// expansion cap as events.
    pub fn occurrence_anchors_between(&self, from: DateTime, to: DateTime) -> Vec<DateTime> {
        let (Some(rule), Some(anchor)) = (&self.recurrence, self.recurrence_anchor()) else {
            return Vec::new();
        };
        let mut probe = Event::new(&self.uid, &self.calendar_id, &self.summary, anchor, anchor);
        probe.recurrence = Some(rule.clone());
        probe
            .generated_starts_until(to)
            .into_iter()
            .filter(|start| *start >= from && *start < to)
            .collect()
    }

    /// First occurrence anchor strictly after `after`, or
    /// `None` when the series is exhausted (COUNT/UNTIL) or
    /// the next occurrence lies beyond the search horizon
    /// (five years past `after`, or the expansion cap for
    /// very dense rules — stated, not hidden).
    pub fn next_occurrence_after(&self, after: DateTime) -> Option<DateTime> {
        let horizon = after.add_seconds(5 * 366 * 86_400);
        self.occurrence_anchors_between(after.add_seconds(1), horizon)
            .into_iter()
            .next()
    }

    /// Complete the current instance of a recurring task and
    /// return the next instance, or `None` when there is no
    /// next instance (non-recurring, unanchored, or the series
    /// is exhausted). The returned task keeps the series UID,
    /// resets status/percent/completed stamp, shifts DTSTART
    /// and DUE by the occurrence delta, and decrements COUNT
    /// when present. The caller replaces this task with the
    /// returned one (or keeps both as history + next); this
    /// task itself is not mutated. When the next occurrence
    /// is already in the past (completed late), the next
    /// instance is still the immediate successor occurrence,
    /// matching RFC 5545 recurring-VTODO practice — it will
    /// simply read as overdue until completed again.
    pub fn complete_recurring(&self, _now: DateTime) -> Option<Task> {
        let rule = self.recurrence.as_ref()?;
        let anchor = self.recurrence_anchor()?;
        if rule.count == Some(0) {
            return None;
        }
        let next_anchor = self.next_occurrence_after(anchor)?;
        let delta = anchor.seconds_until(next_anchor);
        let mut next = self.clone();
        next.status = TaskStatus::NeedsAction;
        next.percent_complete = 0;
        next.completed_at = None;
        next.starts = self.starts.map(|s| s.add_seconds(delta));
        next.due = self.due.map(|d| d.add_seconds(delta));
        if let Some(next_rule) = &mut next.recurrence {
            if let Some(count) = next_rule.count {
                next_rule.count = Some(count.saturating_sub(1));
                if next_rule.count == Some(0) {
                    // That was the final instance; the one just
                    // completed exhausted the series. (COUNT=1
                    // never reaches here: no successor exists.)
                    return None;
                }
            }
        }
        Some(next)
    }

    /// Mark complete at `now` (status + 100% + COMPLETED stamp).
    pub fn complete(&mut self, now: DateTime) {
        self.status = TaskStatus::Completed;
        self.percent_complete = 100;
        self.completed_at = Some(now);
    }

    /// Reopen a completed/cancelled task.
    pub fn reopen(&mut self) {
        self.status = TaskStatus::NeedsAction;
        self.percent_complete = 0;
        self.completed_at = None;
    }

    /// Set progress; 100% completes (without a stamp unless
    /// `now` is given), 1..99 implies in-process, 0 keeps status
    /// unless it was completed.
    pub fn set_percent(&mut self, percent: u8, now: Option<DateTime>) {
        self.percent_complete = percent.min(100);
        match self.percent_complete {
            100 => {
                self.status = TaskStatus::Completed;
                if self.completed_at.is_none() {
                    self.completed_at = now;
                }
            }
            1..=99 => {
                if self.status != TaskStatus::Cancelled {
                    self.status = TaskStatus::InProcess;
                }
                self.completed_at = None;
            }
            _ => {
                if self.status == TaskStatus::Completed {
                    self.status = TaskStatus::NeedsAction;
                }
                self.completed_at = None;
            }
        }
    }

    pub fn is_overdue(&self, now: DateTime) -> bool {
        self.status.is_open() && self.due.map(|d| d < now).unwrap_or(false)
    }

    /// Sort key for task lists: open before closed, overdue
    /// first, then priority (1 highest, 0 undefined last),
    /// then due date (none last), then summary.
    fn sort_key(&self, now: DateTime) -> (u8, u8, u8, i64, String) {
        (
            if self.status.is_open() { 0 } else { 1 },
            if self.is_overdue(now) { 0 } else { 1 },
            if self.priority == 0 {
                10
            } else {
                self.priority
            },
            self.due
                .map(|d| d.epoch_seconds_as_utc())
                .unwrap_or(i64::MAX),
            self.summary.to_lowercase(),
        )
    }
}

/// Sorted copy of task references for display.
pub fn sorted_tasks<'a>(tasks: &'a [Task], now: DateTime) -> Vec<&'a Task> {
    let mut out: Vec<&Task> = tasks.iter().collect();
    out.sort_by(|a, b| a.sort_key(now).cmp(&b.sort_key(now)));
    out
}

pub fn overdue_tasks<'a>(tasks: &'a [Task], now: DateTime) -> Vec<&'a Task> {
    sorted_tasks(tasks, now)
        .into_iter()
        .filter(|t| t.is_overdue(now))
        .collect()
}

/// Open tasks due on `date` (all-day dues match their date).
pub fn tasks_due_on<'a>(tasks: &'a [Task], date: Date) -> Vec<&'a Task> {
    let now = DateTime::midnight(date);
    sorted_tasks(tasks, now)
        .into_iter()
        .filter(|t| t.status.is_open() && t.due.map(|d| d.date == date).unwrap_or(false))
        .collect()
}

/// Open tasks due in `[from, to)`.
pub fn tasks_due_between<'a>(tasks: &'a [Task], from: DateTime, to: DateTime) -> Vec<&'a Task> {
    sorted_tasks(tasks, from)
        .into_iter()
        .filter(|t| t.status.is_open() && t.due.map(|d| d >= from && d < to).unwrap_or(false))
        .collect()
}

// ---------------- VTODO parse / write ----------------

fn parse_ics_datetime(value: &str) -> Option<(DateTime, bool)> {
    let v = value.trim().trim_end_matches('Z');
    if v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit()) {
        let date = Date::new(
            v[0..4].parse().ok()?,
            v[4..6].parse().ok()?,
            v[6..8].parse().ok()?,
        )?;
        return Some((DateTime::midnight(date), true));
    }
    if v.len() == 15 && v.as_bytes()[8] == b'T' {
        let date = Date::new(
            v[0..4].parse().ok()?,
            v[4..6].parse().ok()?,
            v[6..8].parse().ok()?,
        )?;
        let (h, m, s) = (
            v[9..11].parse::<u32>().ok()?,
            v[11..13].parse::<u32>().ok()?,
            v[13..15].parse::<u32>().ok()?,
        );
        if h > 23 || m > 59 || s > 60 {
            return None;
        }
        return Some((
            DateTime::new(
                date,
                crate::datetime::TimeOfDay {
                    hour: h,
                    minute: m,
                    second: s.min(59),
                },
            ),
            false,
        ));
    }
    None
}

fn format_ics_datetime(dt: DateTime, all_day: bool) -> String {
    if all_day {
        format!("{:04}{:02}{:02}", dt.date.year, dt.date.month, dt.date.day)
    } else {
        format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}",
            dt.date.year, dt.date.month, dt.date.day, dt.time.hour, dt.time.minute, dt.time.second
        )
    }
}

/// Unfold RFC 5545 continuation lines (CRLF/LF + space/tab).
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            let last = lines.last_mut().unwrap();
            if last.len() < MAX_TASK_TEXT * 2 {
                last.push_str(&raw[1..]);
            }
        } else {
            lines.push(raw.trim_end_matches('\r').to_string());
        }
    }
    lines
}

/// Parse every `VTODO` in a `VCALENDAR` document (or a bare
/// `VTODO`). Bounded; malformed tasks without UID+SUMMARY are
/// skipped, never half-imported. `calendar_id` is stamped on
/// each task (the document itself carries none).
pub fn parse_tasks(text: &str, calendar_id: &str) -> Vec<Task> {
    let mut tasks = Vec::new();
    let mut current: Option<Task> = None;
    let mut nested_depth = 0usize;
    for line in unfold(text) {
        let upper = line.to_ascii_uppercase();
        if upper == "BEGIN:VTODO" {
            current = Some(Task::new("", calendar_id, ""));
            nested_depth = 0;
            continue;
        }
        if upper == "END:VTODO" {
            if let Some(task) = current.take() {
                if !task.uid.trim().is_empty() && !task.summary.trim().is_empty() {
                    tasks.push(task);
                    if tasks.len() >= MAX_TASKS {
                        break;
                    }
                }
            }
            continue;
        }
        let Some(task) = current.as_mut() else {
            continue;
        };
        if upper.starts_with("BEGIN:") {
            nested_depth += 1;
            push_extra(task, &line);
            continue;
        }
        if upper.starts_with("END:") {
            nested_depth = nested_depth.saturating_sub(1);
            push_extra(task, &line);
            continue;
        }
        if nested_depth > 0 {
            push_extra(task, &line);
            continue;
        }
        let Some((name_params, value)) = line.split_once(':') else {
            continue;
        };
        let name = name_params
            .split(';')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        let value = value.trim();
        match name.as_str() {
            "UID" => task.uid = bounded(value),
            "SUMMARY" => task.summary = bounded(&unescape_text(value)),
            "DESCRIPTION" => task.description = bounded(&unescape_text(value)),
            "LOCATION" => task.location = bounded(&unescape_text(value)),
            "STATUS" => {
                if let Some(s) = TaskStatus::from_ics_name(value) {
                    task.status = s;
                }
            }
            "PRIORITY" => {
                if let Ok(p) = value.parse::<u8>() {
                    task.priority = p.min(9);
                }
            }
            "PERCENT-COMPLETE" => {
                if let Ok(p) = value.parse::<u8>() {
                    task.percent_complete = p.min(100);
                }
            }
            "DUE" => {
                if let Some((dt, all_day)) = parse_ics_datetime(value) {
                    task.due = Some(dt);
                    task.due_all_day = all_day;
                }
            }
            "DTSTART" => {
                if let Some((dt, _)) = parse_ics_datetime(value) {
                    task.starts = Some(dt);
                }
            }
            "COMPLETED" => {
                if let Some((dt, _)) = parse_ics_datetime(value) {
                    task.completed_at = Some(dt);
                }
            }
            "CATEGORIES" => {
                task.categories = value
                    .split(',')
                    .map(|c| bounded(&unescape_text(c.trim())))
                    .filter(|c| !c.is_empty())
                    .take(32)
                    .collect();
            }
            // Leap-5: modelled, not parked in `extra`. A rule
            // this client cannot parse exactly stays verbatim
            // in `extra` (round-trips, never half-modelled),
            // and a second RRULE does the same rather than
            // silently replacing the first.
            "RRULE" => match parse_rrule(value, 0) {
                Ok(rule) if task.recurrence.is_none() => task.recurrence = Some(rule),
                _ => push_extra(task, &line),
            },
            _ => push_extra(task, &line),
        }
    }
    tasks
}

fn bounded(s: &str) -> String {
    s.chars().take(MAX_TASK_TEXT).collect()
}

fn push_extra(task: &mut Task, line: &str) {
    if task.extra.len() < MAX_TASK_EXTRA_LINES {
        task.extra.push(bounded(line));
    }
}

/// Serialize tasks as a `VCALENDAR` of `VTODO`s (CRLF, escaped
/// text, unknown properties re-emitted verbatim).
pub fn write_tasks_ics(tasks: &[Task]) -> String {
    let mut out =
        String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//CrabbyFiles//Calendar//EN\r\n");
    for task in tasks.iter().take(MAX_TASKS) {
        out.push_str("BEGIN:VTODO\r\n");
        out.push_str(&format!("UID:{}\r\n", escape_text(&task.uid)));
        out.push_str(&format!("SUMMARY:{}\r\n", escape_text(&task.summary)));
        if !task.description.is_empty() {
            out.push_str(&format!(
                "DESCRIPTION:{}\r\n",
                escape_text(&task.description)
            ));
        }
        if !task.location.is_empty() {
            out.push_str(&format!("LOCATION:{}\r\n", escape_text(&task.location)));
        }
        out.push_str(&format!("STATUS:{}\r\n", task.status.ics_name()));
        if task.priority > 0 {
            out.push_str(&format!("PRIORITY:{}\r\n", task.priority.min(9)));
        }
        if task.percent_complete > 0 {
            out.push_str(&format!(
                "PERCENT-COMPLETE:{}\r\n",
                task.percent_complete.min(100)
            ));
        }
        if let Some(start) = task.starts {
            out.push_str(&format!(
                "DTSTART:{}\r\n",
                format_ics_datetime(start, false)
            ));
        }
        if let Some(due) = task.due {
            if task.due_all_day {
                out.push_str(&format!(
                    "DUE;VALUE=DATE:{}\r\n",
                    format_ics_datetime(due, true)
                ));
            } else {
                out.push_str(&format!("DUE:{}\r\n", format_ics_datetime(due, false)));
            }
        }
        if let Some(done) = task.completed_at {
            out.push_str(&format!(
                "COMPLETED:{}\r\n",
                format_ics_datetime(done, false)
            ));
        }
        if !task.categories.is_empty() {
            let cats: Vec<String> = task
                .categories
                .iter()
                .take(32)
                .map(|c| escape_text(c))
                .collect();
            out.push_str(&format!("CATEGORIES:{}\r\n", cats.join(",")));
        }
        if let Some(rule) = &task.recurrence {
            out.push_str(&format!("RRULE:{}\r\n", format_rrule(rule)));
        }
        for line in task.extra.iter().take(MAX_TASK_EXTRA_LINES) {
            // Verbatim, but never let a stored line inject a
            // component boundary the parser did not see.
            let clean: String = line.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
            out.push_str(&clean);
            out.push_str("\r\n");
        }
        out.push_str("END:VTODO\r\n");
    }
    out.push_str("END:VCALENDAR\r\n");
    out
}

// ---------------- free-slot planning ----------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkingHours {
    /// Minutes since midnight, start < end, same day.
    pub start_minute: u32,
    pub end_minute: u32,
    /// Monday-first flags.
    pub weekdays: [bool; 7],
}

impl Default for WorkingHours {
    fn default() -> Self {
        WorkingHours {
            start_minute: 9 * 60,
            end_minute: 17 * 60,
            weekdays: [true, true, true, true, true, false, false],
        }
    }
}

impl WorkingHours {
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.start_minute >= self.end_minute {
            problems.push("working hours start must be before end".into());
        }
        if self.end_minute > 24 * 60 {
            problems.push("working hours end past midnight".into());
        }
        if !self.weekdays.iter().any(|d| *d) {
            problems.push("no working weekdays selected".into());
        }
        problems
    }

    fn includes(&self, date: Date) -> bool {
        // Weekday::index: check convention via from_index round
        // trip in tests; Monday-first array here.
        let idx = match date.weekday() {
            Weekday::Mon => 0,
            Weekday::Tue => 1,
            Weekday::Wed => 2,
            Weekday::Thu => 3,
            Weekday::Fri => 4,
            Weekday::Sat => 5,
            Weekday::Sun => 6,
        };
        self.weekdays[idx]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreeSlot {
    pub start: DateTime,
    pub end: DateTime,
}

impl FreeSlot {
    pub fn minutes(&self) -> i64 {
        self.start.seconds_until(self.end) / 60
    }
}

/// Find up to `limit` free slots of at least `duration_minutes`
/// inside working hours between `from` and `to`, against the
/// store's busy spans. Slots are maximal gaps (clipped to the
/// working window and to `from`), earliest first; a gap longer
/// than the duration is returned whole so the caller can offer
/// start-time choices. Bounded scan: at most 366 days.
pub fn find_free_slots(
    store: &CalendarStore,
    from: DateTime,
    to: DateTime,
    duration_minutes: u32,
    hours: WorkingHours,
    limit: usize,
) -> Vec<FreeSlot> {
    if duration_minutes == 0 || limit == 0 || to <= from || !hours.validate().is_empty() {
        return Vec::new();
    }
    let busy = store.free_busy(from, to);
    let mut slots = Vec::new();
    let mut date = from.date;
    for _ in 0..366 {
        if date > to.date || slots.len() >= limit {
            break;
        }
        if hours.includes(date) {
            let win_start = DateTime::midnight(date)
                .add_minutes(i64::from(hours.start_minute))
                .max(from);
            let win_end = DateTime::midnight(date)
                .add_minutes(i64::from(hours.end_minute))
                .min(to);
            if win_end > win_start {
                let mut cursor = win_start;
                for (bs, be) in busy.iter().filter(|(s, e)| *e > win_start && *s < win_end) {
                    let gap_end = (*bs).min(win_end);
                    if gap_end > cursor
                        && cursor.seconds_until(gap_end) >= i64::from(duration_minutes) * 60
                    {
                        slots.push(FreeSlot {
                            start: cursor,
                            end: gap_end,
                        });
                        if slots.len() >= limit {
                            return slots;
                        }
                    }
                    if *be > cursor {
                        cursor = (*be).min(win_end);
                    }
                }
                if win_end > cursor
                    && cursor.seconds_until(win_end) >= i64::from(duration_minutes) * 60
                {
                    slots.push(FreeSlot {
                        start: cursor,
                        end: win_end,
                    });
                }
            }
        }
        date = date.add_days(1);
    }
    slots.truncate(limit);
    slots
}

/// Total busy minutes inside working hours in `[from, to)` —
/// the honest denominator for "how full is this week?".
pub fn busy_minutes_in_working_hours(
    store: &CalendarStore,
    from: DateTime,
    to: DateTime,
    hours: WorkingHours,
) -> i64 {
    if to <= from || !hours.validate().is_empty() {
        return 0;
    }
    let busy = store.free_busy(from, to);
    let mut total = 0i64;
    let mut date = from.date;
    for _ in 0..366 {
        if date > to.date {
            break;
        }
        if hours.includes(date) {
            let win_start = DateTime::midnight(date)
                .add_minutes(i64::from(hours.start_minute))
                .max(from);
            let win_end = DateTime::midnight(date)
                .add_minutes(i64::from(hours.end_minute))
                .min(to);
            for (bs, be) in &busy {
                let s = (*bs).max(win_start);
                let e = (*be).min(win_end);
                if e > s {
                    total += s.seconds_until(e) / 60;
                }
            }
        }
        date = date.add_days(1);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Calendar, Event};

    fn dt(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime {
        DateTime::at(Date::new(y, m, d).unwrap(), h, min)
    }

    #[test]
    fn vtodo_round_trip_preserves_fields_and_unknowns() {
        let doc = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:task-1\r\nSUMMARY:Buy milk\\, eggs\r\nSTATUS:IN-PROCESS\r\nPRIORITY:1\r\nPERCENT-COMPLETE:40\r\nDUE;VALUE=DATE:20261220\r\nCATEGORIES:Home,Errands\r\nX-CUSTOM-THING:keep-me\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VTODO\r\nBEGIN:VEVENT\r\nUID:ev-1\r\nSUMMARY:Not a task\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let tasks = parse_tasks(doc, "cal-1");
        assert_eq!(tasks.len(), 1);
        let t = &tasks[0];
        assert_eq!(t.summary, "Buy milk, eggs");
        assert_eq!(t.status, TaskStatus::InProcess);
        assert_eq!(t.priority, 1);
        assert_eq!(t.percent_complete, 40);
        assert!(t.due_all_day);
        assert_eq!(
            t.categories,
            vec!["Home".to_string(), "Errands".to_string()]
        );
        assert!(t.extra.iter().any(|l| l.contains("X-CUSTOM-THING")));
        assert!(t.extra.iter().any(|l| l.contains("VALARM")));
        let written = write_tasks_ics(&tasks);
        let reparsed = parse_tasks(&written, "cal-1");
        assert_eq!(reparsed.len(), 1);
        assert_eq!(reparsed[0].summary, t.summary);
        assert_eq!(reparsed[0].due, t.due);
        assert!(written.contains("X-CUSTOM-THING:keep-me"));
        // No UID/summary: skipped, not half-imported.
        assert!(parse_tasks("BEGIN:VTODO\r\nSUMMARY:No uid\r\nEND:VTODO\r\n", "c").is_empty());
    }

    #[test]
    fn task_lifecycle_and_queries() {
        let now = dt(2026, 12, 18, 12, 0);
        let mut overdue = Task::new("t1", "c", "Overdue high");
        overdue.priority = 1;
        overdue.due = Some(dt(2026, 12, 17, 9, 0));
        let mut today = Task::new("t2", "c", "Due today");
        today.due = Some(dt(2026, 12, 18, 17, 0));
        let mut done = Task::new("t3", "c", "Done");
        done.due = Some(dt(2026, 12, 17, 9, 0));
        done.complete(now);
        assert_eq!(done.percent_complete, 100);
        assert!(done.completed_at.is_some());
        let tasks = vec![today.clone(), done, overdue];
        assert_eq!(overdue_tasks(&tasks, now).len(), 1);
        assert_eq!(
            tasks_due_on(&tasks, Date::new(2026, 12, 18).unwrap()).len(),
            1
        );
        let sorted = sorted_tasks(&tasks, now);
        assert_eq!(sorted[0].uid, "t1", "overdue open first");
        assert_eq!(sorted[2].uid, "t3", "closed last");
        let mut t = today;
        t.set_percent(50, None);
        assert_eq!(t.status, TaskStatus::InProcess);
        t.set_percent(100, Some(now));
        assert_eq!(t.status, TaskStatus::Completed);
        t.reopen();
        assert_eq!(t.status, TaskStatus::NeedsAction);
        assert_eq!(t.percent_complete, 0);
    }

    #[test]
    fn free_slots_respect_working_hours_and_busy() {
        // 2026-12-21 is a Monday.
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("c1", "Work", "#3366cc"));
        let mut ev = Event::new(
            "e1",
            "c1",
            "Standup block",
            dt(2026, 12, 21, 9, 0),
            dt(2026, 12, 21, 10, 30),
        );
        ev.busy = true;
        store.add_event(ev);
        let slots = find_free_slots(
            &store,
            dt(2026, 12, 21, 0, 0),
            dt(2026, 12, 23, 0, 0),
            60,
            WorkingHours::default(),
            10,
        );
        // Mon: 10:30-17:00; Tue: 9:00-17:00. Weekend excluded.
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].start, dt(2026, 12, 21, 10, 30));
        assert_eq!(slots[0].minutes(), 390);
        assert_eq!(slots[1].start, dt(2026, 12, 22, 9, 0));
        assert_eq!(
            busy_minutes_in_working_hours(
                &store,
                dt(2026, 12, 21, 0, 0),
                dt(2026, 12, 23, 0, 0),
                WorkingHours::default()
            ),
            90
        );
        // Too-long duration finds nothing; invalid hours refuse.
        assert!(find_free_slots(
            &store,
            dt(2026, 12, 21, 0, 0),
            dt(2026, 12, 22, 0, 0),
            600,
            WorkingHours::default(),
            10
        )
        .is_empty());
        let bad = WorkingHours {
            start_minute: 17 * 60,
            end_minute: 9 * 60,
            ..WorkingHours::default()
        };
        assert!(!bad.validate().is_empty());
    }

    #[test]
    fn recurring_task_parse_write_and_complete_advances() {
        // Leap-5: RRULE is modelled, not parked in `extra`.
        let doc = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:water\r\nSUMMARY:Water plants\r\nDTSTART:20261201T090000\r\nDUE:20261201T180000\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let tasks = parse_tasks(doc, "cal-1");
        assert_eq!(tasks.len(), 1);
        let t = &tasks[0];
        let rule = t.recurrence.as_ref().expect("RRULE modelled");
        assert_eq!(rule.count, Some(3));
        assert!(!t.extra.iter().any(|l| l.starts_with("RRULE")));
        let written = write_tasks_ics(&tasks);
        assert!(written.contains("RRULE:FREQ=WEEKLY;COUNT=3"), "{written}");
        let reparsed = parse_tasks(&written, "cal-1");
        assert_eq!(reparsed[0].recurrence, t.recurrence);
        // Occurrence anchors and complete-and-advance.
        assert_eq!(
            t.occurrence_anchors_between(dt(2026, 12, 1, 0, 0), dt(2027, 1, 1, 0, 0)),
            vec![
                dt(2026, 12, 1, 9, 0),
                dt(2026, 12, 8, 9, 0),
                dt(2026, 12, 15, 9, 0)
            ]
        );
        let next = t
            .complete_recurring(dt(2026, 12, 1, 12, 0))
            .expect("second instance");
        assert_eq!(next.starts, Some(dt(2026, 12, 8, 9, 0)));
        assert_eq!(next.due, Some(dt(2026, 12, 8, 18, 0)));
        assert_eq!(next.status, TaskStatus::NeedsAction);
        assert_eq!(next.recurrence.as_ref().unwrap().count, Some(2));
        let third = next
            .complete_recurring(dt(2026, 12, 9, 12, 0))
            .expect("third instance");
        assert_eq!(third.starts, Some(dt(2026, 12, 15, 9, 0)));
        assert_eq!(third.recurrence.as_ref().unwrap().count, Some(1));
        // Series exhausted: no fourth instance.
        assert!(third.complete_recurring(dt(2026, 12, 15, 12, 0)).is_none());
        // DUE-only anchor (no DTSTART) advances the due date.
        let mut due_only = Task::new("rent", "cal-1", "Pay rent");
        due_only.due = Some(dt(2027, 1, 1, 9, 0));
        due_only.recurrence = Some(crate::model::RecurrenceRule::new(
            crate::model::Frequency::Monthly,
        ));
        let advanced = due_only
            .complete_recurring(dt(2027, 1, 1, 10, 0))
            .expect("monthly successor");
        assert_eq!(advanced.due, Some(dt(2027, 2, 1, 9, 0)));
        // Unparseable RRULE stays verbatim in extra; recurring
        // without an anchor is flagged, never guessed.
        let bad = parse_tasks(
            "BEGIN:VTODO\r\nUID:x\r\nSUMMARY:X\r\nRRULE:FREQ=DAILY;BYEASTER=1\r\nEND:VTODO\r\n",
            "cal-1",
        );
        assert!(bad[0].recurrence.is_none());
        assert!(bad[0].extra.iter().any(|l| l.starts_with("RRULE")));
        let mut unanchored = Task::new("u", "cal-1", "U");
        unanchored.recurrence = Some(crate::model::RecurrenceRule::new(
            crate::model::Frequency::Daily,
        ));
        assert!(unanchored
            .validate()
            .iter()
            .any(|p| p.contains("anchor the RRULE")));
        assert!(unanchored
            .complete_recurring(dt(2027, 1, 1, 0, 0))
            .is_none());
    }
}

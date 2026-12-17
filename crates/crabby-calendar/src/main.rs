//! Crabby Calendar — standalone app on the Crabby UI engine (own
//! platform/render/text/theme crates, no frameworks, no new
//! dependencies, no emojis: icons are drawn vector shapes).
//!
//! Month / week / day / agenda views over multiple coloured
//! calendars, recurrence, reminders, search, new-event and
//! event-detail dialogs (opaque overlays even in the Glass theme,
//! where only the chrome is translucent), and ICS import/export.
//! By default it opens the persistent local store (per-OS app
//! data dir, CRABBY_CAL_DATA_DIR overrides) and autosaves;
//! `--demo` opens clearly-labelled sample data, `--ics` alone
//! imports in memory, `--ics` + `--store` merges into the store.
//! The sidebar Sync card configures live CalDAV sync (password
//! session-only); due reminders surface in an in-app banner.
//!
//!   crabby-calendar [--theme light|dark|glass] [--view month|week|day|agenda]
//!                   [--date YYYY-MM-DD] [--ics file.ics] [--store store.crabby]
//!   crabby-calendar --render out.png    (headless screenshot)
//!   crabby-calendar --once              (agenda text, then exit)
//!   crabby-calendar --export-ics out.ics
//! Env equivalents: CRABBY_CAL_THEME, CRABBY_CAL_RENDER, CRABBY_CAL_VIEW.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use crabby_calendar::datetime::{now_utc, today_utc};
use crabby_calendar::demo::{demo_store, DEMO_BADGE};
use crabby_calendar::views::{agenda_view, day_view, month_view, week_view, DayColumn};
use crabby_calendar::*;
use crabby_suite_ui::chrome as suite;
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event as WindowEvent, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::{Theme, ThemeKind};

const BRAND: Color = Color::rgb(0xf0, 0x64, 0x23); // crab orange
const NAVY: Color = Color::rgb(0x12, 0x22, 0x38);
const NAVY_2: Color = Color::rgb(0x1e, 0x3a, 0x5f);
const DAY_START_HOUR: i64 = 6;
const DAY_END_HOUR: i64 = 22;

// ---------- text (same glyph-cache approach as the explorer/shell) ----------
struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
}
impl Text {
    fn load() -> Self {
        // Shared density/scale/text settings (Shell/Explorer
        // Settings) drive this app's text, buttons and rows.
        static DENSITY_ONCE: std::sync::Once = std::sync::Once::new();
        DENSITY_ONCE.call_once(|| {
            crabby_suite_ui::load_and_publish_density();
        });
        Self {
            font: crabby_text::load_ui_font(),
            cache: RefCell::new(HashMap::new()),
        }
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        let size = size * crabby_suite_ui::current_density().text();
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
    }
    fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let size = size * crabby_suite_ui::current_density().text();
        let Some(font) = &self.font else { return };
        let k = p.scale();
        let ds = size * k;
        let mut pen = x;
        for ch in s.chars() {
            let key = (ch, (ds * 16.0).round() as u32);
            let mut cache = self.cache.borrow_mut();
            if !cache.contains_key(&key) {
                let gid = font.glyph_id(ch);
                let adv = font.advance(gid) * size / font.units_per_em() as f32;
                cache.insert(key, (font.rasterize(gid, ds), adv));
            }
            let (bmp, adv) = &cache[&key];
            let adv = *adv;
            p.glyph_at(
                bmp,
                pen + bmp.left as f32 / k,
                baseline - bmp.top as f32 / k,
                color,
            );
            drop(cache);
            pen += adv;
        }
    }
    fn draw_right(
        &self,
        p: &mut Painter,
        s: &str,
        right: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        self.draw(p, s, right - self.width(s, size), baseline, size, color);
    }
    fn draw_center(
        &self,
        p: &mut Painter,
        s: &str,
        cx: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        self.draw(p, s, cx - self.width(s, size) / 2.0, baseline, size, color);
    }
    fn fit(&self, s: &str, size: f32, max: f32) -> String {
        if max <= 0.0 {
            return String::new();
        }
        if self.width(s, size) <= max {
            return s.into();
        }
        let mut out = String::new();
        for ch in s.chars() {
            if self.width(&out, size) + self.width("…", size) > max {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }
}

// ---------- app state ----------
#[derive(Clone, Copy, PartialEq)]
enum ThemeChoice {
    Light,
    Dark,
    Glass,
}

struct NewEventForm {
    title: String,
    date: Date,
    start_hour: u32,
    start_minute: u32,
    duration_minutes: i64,
    calendar_idx: usize,
    reminder_minutes: Option<i64>,
    /// VALARM `REPEAT` count as typed: blank = no repeat
    /// schedule (clears an imported one), `0` keeps an imported
    /// `REPEAT:0` round-tripping. Validated against
    /// `MAX_REMINDER_REPEATS` on save (and live in the hint line).
    repeat_count: String,
    /// VALARM `DURATION` interval amount as typed, in
    /// `repeat_interval_unit`. Only used when `repeat_count` is
    /// non-blank; validated positive and within
    /// `MAX_REMINDER_REPEAT_INTERVAL_SECONDS`.
    repeat_interval_amount: String,
    repeat_interval_unit: RepeatUnit,
    /// Absolute (single-instant) reminder as typed wall time
    /// `YYYY-MM-DD HH:MM` (optional `:SS` when an imported
    /// trigger carries seconds, so editing never truncates it);
    /// blank = no absolute reminder (clearing the text clears
    /// the alarm on save). The instant is read in
    /// `abs_timezone`, preserved exactly as imported (UTC /
    /// `TZID=` / floating) — the form edits the wall time, never
    /// silently re-zones it.
    abs_at: String,
    abs_timezone: TimeZone,
    /// VALARM actions of the edited relative / absolute
    /// reminders, preserved across edits and conversions.
    rel_action: ReminderAction,
    abs_action: ReminderAction,
    /// Absolute reminder's VALARM `REPEAT`/`DURATION` buffers,
    /// same blank/cap semantics as the relative pair above.
    abs_repeat_count: String,
    abs_repeat_interval_amount: String,
    abs_repeat_interval_unit: RepeatUnit,
    /// Event timezone (not form-editable): a relative ->
    /// absolute conversion names the instant in this zone, and
    /// absolute -> relative must relate the instant to it.
    event_timezone: TimeZone,
    /// Outcome of the last Convert-row click (success or why
    /// conversion is not model-clean), shown in the hint line.
    convert_note: String,
    /// Keyboard focus: 0 = title, 1 = repeat count,
    /// 2 = repeat interval amount, 3 = absolute instant,
    /// 4 = absolute repeat count, 5 = absolute interval amount.
    /// Click a row (or Tab) to move.
    field: usize,
    /// `Some(id)` when editing an existing series/event.
    editing_id: Option<String>,
}

/// Unit for the repeat-interval amount in the event form. The
/// core model stores plain seconds; the form decomposes an
/// imported interval into the largest unit that divides it
/// evenly, so editing never silently changes the schedule.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RepeatUnit {
    Seconds,
    Minutes,
    Hours,
    Days,
    Weeks,
}

impl RepeatUnit {
    fn seconds(self) -> i64 {
        match self {
            RepeatUnit::Seconds => 1,
            RepeatUnit::Minutes => 60,
            RepeatUnit::Hours => 3_600,
            RepeatUnit::Days => 86_400,
            RepeatUnit::Weeks => 604_800,
        }
    }
    fn label(self, amount: i64) -> &'static str {
        match (self, amount == 1) {
            (RepeatUnit::Seconds, true) => "second",
            (RepeatUnit::Seconds, false) => "seconds",
            (RepeatUnit::Minutes, true) => "minute",
            (RepeatUnit::Minutes, false) => "minutes",
            (RepeatUnit::Hours, true) => "hour",
            (RepeatUnit::Hours, false) => "hours",
            (RepeatUnit::Days, true) => "day",
            (RepeatUnit::Days, false) => "days",
            (RepeatUnit::Weeks, true) => "week",
            (RepeatUnit::Weeks, false) => "weeks",
        }
    }
    fn next(self) -> RepeatUnit {
        match self {
            RepeatUnit::Minutes => RepeatUnit::Hours,
            RepeatUnit::Hours => RepeatUnit::Days,
            RepeatUnit::Days => RepeatUnit::Weeks,
            RepeatUnit::Weeks => RepeatUnit::Seconds,
            RepeatUnit::Seconds => RepeatUnit::Minutes,
        }
    }
}

/// Form buffers for an existing repeat schedule (blank count,
/// 5 minutes when there is none, ready to create one).
fn repeat_form_fields(repeat: Option<ReminderRepeat>) -> (String, String, RepeatUnit) {
    let Some(repeat) = repeat else {
        return (String::new(), "5".into(), RepeatUnit::Minutes);
    };
    let interval = repeat.interval_seconds.max(1);
    let unit = [
        RepeatUnit::Weeks,
        RepeatUnit::Days,
        RepeatUnit::Hours,
        RepeatUnit::Minutes,
    ]
    .into_iter()
    .find(|u| interval % u.seconds() == 0)
    .unwrap_or(RepeatUnit::Seconds);
    (
        repeat.count.to_string(),
        (interval / unit.seconds()).to_string(),
        unit,
    )
}

/// Parse one VALARM `REPEAT`/`DURATION` buffer pair. Blank
/// count = no repeat schedule; otherwise the count and a
/// positive interval must sit within the core caps, or the
/// error is shown in the dialog and the save is refused rather
/// than guessing a schedule. Shared by the relative and
/// absolute reminder rows so both enforce identical caps.
fn parse_repeat_schedule(
    repeat_count: &str,
    repeat_interval_amount: &str,
    repeat_interval_unit: RepeatUnit,
) -> Result<Option<ReminderRepeat>, String> {
    let count_text = repeat_count.trim();
    if count_text.is_empty() {
        return Ok(None);
    }
    let count: u32 = count_text
        .parse()
        .map_err(|_| "Repeat count must be a whole number.".to_string())?;
    if count > MAX_REMINDER_REPEATS {
        return Err(format!(
            "Repeat count is at most {MAX_REMINDER_REPEATS} more times."
        ));
    }
    let amount: i64 = repeat_interval_amount
        .trim()
        .parse()
        .map_err(|_| "Repeat interval must be a whole number.".to_string())?;
    if amount <= 0 {
        return Err("Repeat interval must be at least 1.".into());
    }
    let interval_seconds = amount
        .checked_mul(repeat_interval_unit.seconds())
        .filter(|secs| *secs <= MAX_REMINDER_REPEAT_INTERVAL_SECONDS)
        .ok_or_else(|| "Repeat interval is at most 10 years.".to_string())?;
    ReminderRepeat::new(count, interval_seconds)
        .map(Some)
        .ok_or_else(|| "That repeat schedule is out of range.".to_string())
}

/// Build the form's relative reminder (with its VALARM
/// `REPEAT`/`DURATION` schedule) from the typed buffers.
/// Blank count = single firing / cleared schedule; a count
/// needs a reminder to repeat.
fn form_reminder(
    reminder_minutes: Option<i64>,
    repeat_count: &str,
    repeat_interval_amount: &str,
    repeat_interval_unit: RepeatUnit,
) -> Result<Option<Reminder>, String> {
    let repeat = parse_repeat_schedule(repeat_count, repeat_interval_amount, repeat_interval_unit)?;
    let Some(minutes) = reminder_minutes else {
        if repeat.is_some() {
            return Err("Set a reminder before adding repeat firings.".into());
        }
        return Ok(None);
    };
    let mut reminder = Reminder::display(minutes);
    reminder.repeat = repeat;
    Ok(Some(reminder))
}

/// Absolute-instant buffer text for a stored trigger: seconds
/// are shown only when present, so an imported `:30` trigger
/// round-trips through the form untruncated.
fn format_absolute_at(at: DateTime) -> String {
    if at.time.second == 0 {
        at.iso()
    } else {
        format!("{}:{:02}", at.iso(), at.time.second)
    }
}

/// Parse the absolute-instant buffer (`YYYY-MM-DD HH:MM`,
/// optional `:SS`; `T` also accepted as the separator). Blank
/// = no absolute reminder. Anything else malformed — bad
/// month/day (including Feb 30), hour 24, missing time — is
/// refused with the reason, never clamped or guessed.
fn parse_absolute_at(text: &str) -> Result<Option<DateTime>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let bad = || "Absolute reminder must be YYYY-MM-DD HH:MM (blank for none).".to_string();
    let (date_text, time_text) = text.split_once([' ', 'T']).ok_or_else(bad)?;
    let mut d = date_text.split('-');
    let (year, month, day) = (
        d.next().and_then(|v| v.parse::<i32>().ok()),
        d.next().and_then(|v| v.parse::<u32>().ok()),
        d.next().and_then(|v| v.parse::<u32>().ok()),
    );
    if d.next().is_some() {
        return Err(bad());
    }
    let date = Date::new(
        year.ok_or_else(bad)?,
        month.ok_or_else(bad)?,
        day.ok_or_else(bad)?,
    )
    .ok_or_else(|| "Absolute reminder date does not exist.".to_string())?;
    let mut t = time_text.trim().split(':');
    let hour: u32 = t.next().and_then(|v| v.parse().ok()).ok_or_else(bad)?;
    let minute: u32 = t.next().and_then(|v| v.parse().ok()).ok_or_else(bad)?;
    let second: u32 = match t.next() {
        Some(v) => v.parse().map_err(|_| bad())?,
        None => 0,
    };
    if t.next().is_some() {
        return Err(bad());
    }
    let time = TimeOfDay::new(hour, minute, second)
        .ok_or_else(|| "Absolute reminder time must be 00:00-23:59.".to_string())?;
    Ok(Some(DateTime::new(date, time)))
}

/// Build the form's absolute reminder from the typed instant
/// (read in the preserved `timezone` form) plus its VALARM
/// `REPEAT`/`DURATION` buffers, validated with exactly the
/// relative rows' caps. Blank instant clears the alarm; a
/// repeat schedule without an instant is refused.
fn form_absolute_reminder(
    abs_at: &str,
    timezone: &TimeZone,
    repeat_count: &str,
    repeat_interval_amount: &str,
    repeat_interval_unit: RepeatUnit,
) -> Result<Option<Reminder>, String> {
    let repeat = parse_repeat_schedule(repeat_count, repeat_interval_amount, repeat_interval_unit)?;
    let Some(at) = parse_absolute_at(abs_at)? else {
        if repeat.is_some() {
            return Err("Set an absolute time before adding repeat firings.".into());
        }
        return Ok(None);
    };
    let mut reminder = Reminder::display_at(at, timezone.clone());
    reminder.repeat = repeat;
    Ok(Some(reminder))
}

/// Short zone suffix for the absolute row: the stored form
/// (`UTC`, a `TZID` name, a fixed offset) or `local time` for
/// floating, matching `Reminder::label`.
fn absolute_zone_suffix(timezone: &TimeZone) -> String {
    match timezone.kind {
        TzKind::Floating => "local time".into(),
        _ => timezone.id.clone(),
    }
}

/// Convert the form's one reminder between relative and
/// absolute, carrying its repeat schedule and action over.
/// Only model-clean conversions happen; anything that would
/// guess is refused with the reason (shown in the hint line):
/// both reminders present (converting would overwrite one),
/// an absolute instant that cannot be related to the event
/// zone, or an offset that is not a whole number of minutes
/// (the relative model stores whole minutes). Note the
/// semantic change is the point of the action and is labelled
/// on the row: relative fires before every occurrence,
/// absolute fires once at the named instant.
fn convert_form_reminder(form: &mut NewEventForm) -> Result<String, String> {
    let start = DateTime::at(form.date, form.start_hour, form.start_minute);
    let has_relative = form.reminder_minutes.is_some();
    let has_absolute = !form.abs_at.trim().is_empty();
    match (has_relative, has_absolute) {
        (true, true) => Err("Both reminders are set - clear one before converting.".into()),
        (false, false) => Err("Set a reminder before converting it.".into()),
        (true, false) => {
            // Validate the source schedule before moving it.
            form_reminder(
                form.reminder_minutes,
                &form.repeat_count,
                &form.repeat_interval_amount,
                form.repeat_interval_unit,
            )?;
            let minutes = form.reminder_minutes.unwrap_or(0);
            form.abs_at = format_absolute_at(start.add_minutes(-minutes));
            form.abs_timezone = form.event_timezone.clone();
            form.abs_action = form.rel_action;
            form.abs_repeat_count = std::mem::take(&mut form.repeat_count);
            form.abs_repeat_interval_amount = std::mem::take(&mut form.repeat_interval_amount);
            form.abs_repeat_interval_unit = form.repeat_interval_unit;
            form.reminder_minutes = None;
            form.repeat_interval_amount = "5".into();
            form.repeat_interval_unit = RepeatUnit::Minutes;
            Ok(format!(
                "Converted to an absolute reminder: fires once at {} {}.",
                form.abs_at,
                absolute_zone_suffix(&form.abs_timezone)
            ))
        }
        (false, true) => {
            let absolute = form_absolute_reminder(
                &form.abs_at,
                &form.abs_timezone,
                &form.abs_repeat_count,
                &form.abs_repeat_interval_amount,
                form.abs_repeat_interval_unit,
            )?
            .ok_or_else(|| "Set a reminder before converting it.".to_string())?;
            let wall = absolute
                .trigger_for(start, &form.event_timezone)
                .ok_or_else(|| {
                    format!(
                        "Cannot convert: {} cannot be related to the event timezone {}.",
                        absolute_zone_suffix(&form.abs_timezone),
                        absolute_zone_suffix(&form.event_timezone)
                    )
                })?;
            let seconds_before = wall.seconds_until(start);
            if seconds_before % 60 != 0 {
                return Err(
                    "Cannot convert: the absolute time is not a whole number of minutes from the start."
                        .into(),
                );
            }
            form.reminder_minutes = Some(seconds_before / 60);
            form.rel_action = form.abs_action;
            form.repeat_count = std::mem::take(&mut form.abs_repeat_count);
            form.repeat_interval_amount = std::mem::take(&mut form.abs_repeat_interval_amount);
            form.repeat_interval_unit = form.abs_repeat_interval_unit;
            form.abs_at.clear();
            form.abs_repeat_interval_amount = "5".into();
            form.abs_repeat_interval_unit = RepeatUnit::Minutes;
            Ok(format!(
                "Converted to a relative reminder: {} (every occurrence).",
                Reminder::display(seconds_before / 60).label()
            ))
        }
    }
}

/// Splice the form's edited relative / absolute reminders into
/// an event's reminder list: each replaces the first existing
/// reminder of its kind in place (or is dropped when cleared,
/// or appended when the event had none of that kind). Any
/// further reminders — extra relative or absolute alarms the
/// form does not edit — are preserved untouched.
fn merge_form_reminders(
    existing: &[Reminder],
    edited_relative: Option<Reminder>,
    edited_absolute: Option<Reminder>,
) -> Vec<Reminder> {
    let mut relative = edited_relative;
    let mut absolute = edited_absolute;
    let mut seen_relative = false;
    let mut seen_absolute = false;
    let mut out = Vec::with_capacity(existing.len() + 2);
    for reminder in existing {
        if reminder.is_absolute() {
            if seen_absolute {
                out.push(reminder.clone());
            } else {
                seen_absolute = true;
                if let Some(edited) = absolute.take() {
                    out.push(edited);
                }
            }
        } else if seen_relative {
            out.push(reminder.clone());
        } else {
            seen_relative = true;
            if let Some(edited) = relative.take() {
                out.push(edited);
            }
        }
    }
    if let Some(edited) = relative {
        out.push(edited);
    }
    if let Some(edited) = absolute {
        out.push(edited);
    }
    out
}

/// One-line summary / validation message under the form rows,
/// covering both reminders (first error wins).
fn repeat_hint(form: &NewEventForm) -> (String, bool) {
    let relative = form_reminder(
        form.reminder_minutes,
        &form.repeat_count,
        &form.repeat_interval_amount,
        form.repeat_interval_unit,
    );
    if let Err(e) = &relative {
        return (e.clone(), true);
    }
    let absolute = form_absolute_reminder(
        &form.abs_at,
        &form.abs_timezone,
        &form.abs_repeat_count,
        &form.abs_repeat_interval_amount,
        form.abs_repeat_interval_unit,
    );
    if let Err(e) = &absolute {
        return (e.clone(), true);
    }
    if !form.convert_note.is_empty() {
        return (form.convert_note.clone(), false);
    }
    let mut parts: Vec<String> = Vec::new();
    if let Ok(Some(reminder)) = &relative {
        parts.push(match reminder.repeat {
            Some(r) if r.count > 0 => format!(
                "Relative fires {} times in total, {} apart.",
                r.count + 1,
                format_interval_seconds(r.interval_seconds)
            ),
            Some(_) => "Relative repeat count 0: fires once.".into(),
            None => "Relative reminder fires before each occurrence.".into(),
        });
    }
    if let Ok(Some(reminder)) = &absolute {
        parts.push(match reminder.repeat {
            Some(r) if r.count > 0 => format!(
                "Absolute fires {} times from {} {}.",
                r.count + 1,
                form.abs_at.trim(),
                absolute_zone_suffix(&form.abs_timezone)
            ),
            _ => format!(
                "Absolute fires once at {} {}.",
                form.abs_at.trim(),
                absolute_zone_suffix(&form.abs_timezone)
            ),
        });
    }
    if parts.is_empty() {
        ("No reminder set for this event.".into(), false)
    } else {
        (parts.join(" "), false)
    }
}

struct CalDavForm {
    server_url: String,
    username: String,
    password: String,
    /// 0 = server, 1 = username, 2 = password.
    field: usize,
    local_calendar_idx: usize,
}

enum Dialog {
    New(Box<NewEventForm>),
    Detail {
        event_id: String,
        occurrence_start: DateTime,
    },
    CalDav(CalDavForm),
}

struct App {
    theme: Theme,
    store: CalendarStore,
    view: ViewKind,
    focus: Date, // selected day; its month/week is what is shown
    today: Date,
    query: String,
    hover: Point,
    dialog: Option<Dialog>,
    status: String,
    demo: bool,
    next_id: u32,
    /// Local store file to autosave to; `None` for demo /
    /// ICS-only sessions, which stay in memory.
    store_path: Option<std::path::PathBuf>,
    meta: StoreMeta,
    reminder_engine: ReminderEngine,
    /// Reminders currently shown in the banner (first is live).
    due_reminders: Vec<ReminderDue>,
    caldav_session: SyncSession,
    /// Session-only CalDAV password (never persisted).
    caldav_password: String,
    sync_rx: Option<
        std::sync::mpsc::Receiver<(
            CalendarStore,
            StoreMeta,
            SyncSession,
            Result<String, String>,
        )>,
    >,
}

impl App {
    fn period_title(&self) -> String {
        match self.view {
            ViewKind::Month => format!("{} {}", self.focus.month_name(), self.focus.year),
            ViewKind::Week => {
                week_view(&self.store, self.focus, self.meta.week_start, self.today).title()
            }
            ViewKind::Day => format!(
                "{}, {} {} {}",
                self.focus.weekday().long(),
                self.focus.month_name(),
                self.focus.day,
                self.focus.year
            ),
            ViewKind::Agenda => format!("From {}", self.focus.pretty()),
        }
    }

    fn step_period(&mut self, dir: i64) {
        self.focus = match self.view {
            ViewKind::Month => self.focus.add_months_clamped(dir),
            ViewKind::Week | ViewKind::Agenda => self.focus.add_days(dir * 7),
            ViewKind::Day => self.focus.add_days(dir),
        };
    }

    fn calendar_color(&self, calendar_id: &str) -> Color {
        self.store
            .calendar(calendar_id)
            .and_then(|c| Color::from_hex(&c.color_hex))
            .unwrap_or(BRAND)
    }

    fn search_hits(&self) -> Vec<(String, String, Option<DateTime>)> {
        // (event_id, label, next occurrence start)
        let from = DateTime::midnight(self.today);
        self.store
            .search(&self.query, from)
            .iter()
            .take(8)
            .map(|e| {
                let next = e.next_occurrence(from).map(|o| o.start);
                let when = next
                    .map(|s| {
                        format!(
                            "{} {} · {}",
                            s.date.weekday().short(),
                            s.date.day,
                            s.time.pretty12()
                        )
                    })
                    .unwrap_or_else(|| "no upcoming".into());
                (e.id.clone(), format!("{}  ·  {}", e.title, when), next)
            })
            .collect()
    }

    fn week_start(&self) -> Weekday {
        self.meta.week_start
    }

    fn is_syncing(&self) -> bool {
        self.sync_rx.is_some()
    }

    /// True when the next CalDAV round will be an RFC 6578
    /// incremental sync-collection (a token is stored and the
    /// server has not refused the report).
    fn incremental_sync(&self) -> bool {
        self.caldav_session.sync_token.is_some() && !self.caldav_session.sync_unsupported
    }

    fn sync_label(&self) -> String {
        if self.is_syncing() {
            return "CalDAV syncing...".into();
        }
        match &self.meta.caldav {
            None => "Local only - CalDAV not configured".into(),
            Some(c) if !c.last_error.is_empty() => {
                format!("CalDAV error: {}", c.last_error)
            }
            Some(c) => match c.last_sync_unix {
                Some(t) => format!(
                    "CalDAV {} synced {} UTC",
                    if c.calendar_name.is_empty() {
                        "calendar"
                    } else {
                        &c.calendar_name
                    },
                    DateTime::from_epoch_seconds_utc(t).time.hhmm()
                ),
                None => "CalDAV configured - not synced yet".into(),
            },
        }
    }

    fn open_new_event(&mut self) {
        self.dialog = Some(Dialog::New(Box::new(NewEventForm {
            title: String::new(),
            date: self.focus,
            start_hour: 9,
            start_minute: 0,
            duration_minutes: 60,
            calendar_idx: 0,
            reminder_minutes: Some(15),
            repeat_count: String::new(),
            repeat_interval_amount: "5".into(),
            repeat_interval_unit: RepeatUnit::Minutes,
            abs_at: String::new(),
            // New events are created in this fixed zone (see
            // save_new_event); an absolute reminder typed here
            // names its instant in the same zone.
            abs_timezone: TimeZone::fixed(-300),
            rel_action: ReminderAction::Display,
            abs_action: ReminderAction::Display,
            abs_repeat_count: String::new(),
            abs_repeat_interval_amount: "5".into(),
            abs_repeat_interval_unit: RepeatUnit::Minutes,
            event_timezone: TimeZone::fixed(-300),
            convert_note: String::new(),
            field: 0,
            editing_id: None,
        })));
    }

    fn open_edit_event(&mut self, event_id: &str) {
        let Some(event) = self.store.event(event_id).cloned() else {
            return;
        };
        let calendar_idx = self
            .store
            .calendars
            .iter()
            .position(|c| c.id == event.calendar_id)
            .unwrap_or(0);
        let relative = event.reminders.iter().find(|r| !r.is_absolute());
        let (repeat_count, repeat_interval_amount, repeat_interval_unit) =
            repeat_form_fields(relative.and_then(|r| r.repeat));
        // The first absolute reminder is form-editable too
        // (instant in its preserved zone form + its repeat
        // schedule); any further reminders of either kind are
        // preserved untouched on save.
        let absolute = event.reminders.iter().find(|r| r.is_absolute());
        let (abs_at, abs_timezone, abs_action) = match absolute {
            Some(Reminder {
                trigger: ReminderTrigger::Absolute { at, timezone },
                action,
                ..
            }) => (format_absolute_at(*at), timezone.clone(), *action),
            _ => (
                String::new(),
                event.timezone.clone(),
                ReminderAction::Display,
            ),
        };
        let (abs_repeat_count, abs_repeat_interval_amount, abs_repeat_interval_unit) =
            repeat_form_fields(absolute.and_then(|r| r.repeat));
        self.dialog = Some(Dialog::New(Box::new(NewEventForm {
            title: event.title.clone(),
            date: event.start.date,
            start_hour: event.start.time.hour,
            start_minute: event.start.time.minute,
            duration_minutes: (event.duration_seconds() / 60).max(15),
            calendar_idx,
            reminder_minutes: event.reminders.iter().find_map(|r| r.minutes_before()),
            repeat_count,
            repeat_interval_amount,
            repeat_interval_unit,
            abs_at,
            abs_timezone,
            rel_action: relative
                .map(|r| r.action)
                .unwrap_or(ReminderAction::Display),
            abs_action,
            abs_repeat_count,
            abs_repeat_interval_amount,
            abs_repeat_interval_unit,
            event_timezone: event.timezone.clone(),
            convert_note: String::new(),
            field: 0,
            editing_id: Some(event.id.clone()),
        })));
    }

    fn open_caldav(&mut self) {
        let (server_url, username, local_calendar_idx) = match &self.meta.caldav {
            Some(c) => (
                c.server_url.clone(),
                c.username.clone(),
                self.store
                    .calendars
                    .iter()
                    .position(|cal| cal.id == c.local_calendar_id)
                    .unwrap_or(0),
            ),
            None => (String::new(), String::new(), 0),
        };
        self.dialog = Some(Dialog::CalDav(CalDavForm {
            server_url,
            username,
            password: self.caldav_password.clone(),
            field: 0,
            local_calendar_idx,
        }));
    }

    fn save_caldav_form(&mut self) -> bool {
        let Some(Dialog::CalDav(form)) = &self.dialog else {
            return false;
        };
        let server_url = form.server_url.trim().to_string();
        let username = form.username.trim().to_string();
        if server_url.is_empty() || username.is_empty() {
            self.status = "CalDAV needs a server URL and username".into();
            return false;
        }
        if let Err(e) = ServerUrl::parse(&server_url) {
            self.status = format!("CalDAV server URL: {e}");
            return false;
        }
        let local_calendar_id = self
            .store
            .calendars
            .get(form.local_calendar_idx % self.store.calendars.len().max(1))
            .map(|c| c.id.clone())
            .unwrap_or_default();
        self.caldav_password = form.password.clone();
        let previous = self.meta.caldav.clone().unwrap_or_default();
        // Changing server/account invalidates the discovered
        // collection and sync state; keeping them would sync
        // against the wrong calendar.
        let same_account = previous.server_url == server_url && previous.username == username;
        self.meta.caldav = Some(CalDavMeta {
            server_url,
            username,
            calendar_url: if same_account {
                previous.calendar_url
            } else {
                String::new()
            },
            calendar_name: if same_account {
                previous.calendar_name
            } else {
                String::new()
            },
            local_calendar_id,
            last_sync_unix: if same_account {
                previous.last_sync_unix
            } else {
                None
            },
            last_error: String::new(),
            sync_session: if same_account {
                previous.sync_session
            } else {
                String::new()
            },
        });
        if !same_account {
            self.caldav_session = SyncSession::new();
        }
        self.status = "CalDAV saved - password held for this session only, never stored".into();
        self.persist();
        true
    }

    fn start_caldav_sync(&mut self) {
        if self.is_syncing() {
            self.status = "CalDAV sync already running...".into();
            return;
        }
        if self.meta.caldav.is_none() {
            self.open_caldav();
            self.status = "Configure CalDAV first".into();
            return;
        }
        if self.caldav_password.is_empty() {
            self.open_caldav();
            self.status = "Enter the CalDAV password (session only)".into();
            return;
        }
        let mut store = self.store.clone();
        let mut meta = self.meta.clone();
        let mut session = self.caldav_session.clone();
        let password = self.caldav_password.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.sync_rx = Some(rx);
        self.status = "CalDAV syncing...".into();
        std::thread::spawn(move || {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let result = match meta.caldav.as_mut() {
                Some(caldav_meta) => caldav_sync_once(
                    &HttpsTransport,
                    &mut store,
                    caldav_meta,
                    &mut session,
                    &password,
                    now,
                )
                .map(|report| {
                    let mut summary = report.summary();
                    if !report.warnings.is_empty() {
                        summary.push_str(&format!("; {}", report.warnings.join("; ")));
                    }
                    summary
                }),
                None => Err("CalDAV is not configured".into()),
            };
            let _ = tx.send((store, meta, session, result));
        });
    }

    fn poll_caldav_sync(&mut self) -> bool {
        let Some(rx) = &self.sync_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok((store, meta, session, result)) => {
                self.sync_rx = None;
                self.store = store;
                self.meta = meta;
                self.caldav_session = session;
                self.status = match result {
                    Ok(summary) => summary,
                    Err(e) => format!("CalDAV sync failed: {e}"),
                };
                self.persist();
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.sync_rx = None;
                self.status = "CalDAV sync worker stopped unexpectedly".into();
                true
            }
        }
    }

    fn resolve_first_conflict(&mut self, choice: ConflictChoice) {
        let Some(conflict) = self.caldav_session.conflicts.first().cloned() else {
            return;
        };
        let uid = conflict.uid.clone();
        let new_uid = format!("crabby-{}@crabby-calendar", {
            self.next_id += 1;
            self.next_id
        });
        if choice == ConflictChoice::KeepBoth {
            if let Some(event) = self.store.event(&uid).cloned() {
                let mut copy = event;
                copy.id = new_uid.clone();
                copy.title = format!("{} (local copy)", copy.title);
                self.store.add_event(copy);
            }
        }
        let _ = self
            .caldav_session
            .resolve_conflict(&uid, choice, Some(&new_uid));
        // Make the next round do what the choice says: the
        // hash-based dirty detector must not re-flag a
        // keep-remote event, and keep-local must upload
        // conditional on the newest remote ETag.
        if let Some(calendar) = self
            .meta
            .caldav
            .as_ref()
            .and_then(|c| self.store.calendar(&c.local_calendar_id).cloned())
        {
            if let Some(event) = self.store.event(&uid).cloned() {
                self.caldav_session
                    .hashes
                    .insert(uid.clone(), event_content_hash(&calendar, &event));
            }
        }
        if choice == ConflictChoice::KeepLocal {
            if let Some(state) = self.caldav_session.local.get_mut(&uid) {
                if conflict.remote_etag.is_some() {
                    state.etag = conflict.remote_etag.clone();
                }
                state.dirty = true;
            }
            // Hash must differ or the edit looks clean.
            self.caldav_session
                .hashes
                .insert(uid.clone(), "keep-local".into());
        }
        self.status = match choice {
            ConflictChoice::KeepLocal => "Conflict: keeping your copy - sync to upload it".into(),
            ConflictChoice::KeepRemote => {
                "Conflict: keeping the server copy - sync to download it".into()
            }
            ConflictChoice::KeepBoth => {
                "Conflict: keeping both - sync to upload the local copy".into()
            }
        };
        self.persist();
    }

    /// Poll reminder delivery; newly due reminders join the
    /// banner queue and the engine state persists.
    fn poll_reminders(&mut self) -> bool {
        if self.is_syncing() {
            return false;
        }
        let now = now_utc();
        let due = crabby_calendar::reminders::display_only(
            &crabby_calendar::reminders::poll_store(&mut self.reminder_engine, &self.store, now),
        );
        if due.is_empty() {
            return false;
        }
        for item in due {
            if !self
                .due_reminders
                .iter()
                .any(|d| d.event_id == item.event_id && d.occurrence_start == item.occurrence_start)
            {
                self.due_reminders.push(item);
            }
        }
        self.persist();
        true
    }

    fn act_on_due_reminder(&mut self, snooze: bool) {
        if self.due_reminders.is_empty() {
            return;
        }
        let due = self.due_reminders.remove(0);
        let key = ReminderKey::of(&due);
        if snooze {
            let until = self.reminder_engine.snooze(
                &key,
                crabby_calendar::reminders::SnoozePreset::TenMinutes,
                now_utc(),
            );
            self.status = match until {
                Some(until) => format!("Reminder snoozed until {} UTC", until.time.hhmm()),
                None => "Reminder already dismissed".into(),
            };
        } else {
            self.reminder_engine.dismiss(&key);
            self.status = format!("Reminder dismissed: {}", due.title);
        }
        self.persist();
    }

    /// Autosave after a mutation when running on a `--store` file.
    /// A failed save is surfaced in the status line, never silent:
    /// the in-memory change stands but the user knows it is not on
    /// disk yet.
    fn persist(&mut self) {
        self.meta.reminder_state = self.reminder_engine.serialize();
        if let Some(caldav) = &mut self.meta.caldav {
            caldav.sync_session = self.caldav_session.serialize();
        }
        if let Some(path) = &self.store_path {
            if let Err(e) = save_store_with_meta(&self.store, &self.meta, path) {
                self.status = format!("Could not save {}: {e}", path.display());
            }
        }
    }

    fn save_new_event(&mut self) {
        let Some(Dialog::New(form)) = &self.dialog else {
            return;
        };
        if self.store.calendars.is_empty() {
            self.status = "No calendar to save into".into();
            return;
        }
        let cal = &self.store.calendars[form.calendar_idx % self.store.calendars.len()];
        let title = if form.title.trim().is_empty() {
            "Untitled event".to_string()
        } else {
            form.title.trim().to_string()
        };
        let start = DateTime::at(form.date, form.start_hour, form.start_minute);
        let date = form.date;
        let editing_id = form.editing_id.clone();
        // Validate the repeat schedule before touching the
        // store; an invalid one keeps the dialog open with the
        // reason in its hint line instead of saving a guess.
        let reminder = match form_reminder(
            form.reminder_minutes,
            &form.repeat_count,
            &form.repeat_interval_amount,
            form.repeat_interval_unit,
        ) {
            Ok(reminder) => reminder.map(|mut r| {
                r.action = form.rel_action;
                r
            }),
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let absolute_reminder = match form_absolute_reminder(
            &form.abs_at,
            &form.abs_timezone,
            &form.abs_repeat_count,
            &form.abs_repeat_interval_amount,
            form.abs_repeat_interval_unit,
        ) {
            Ok(reminder) => reminder.map(|mut r| {
                r.action = form.abs_action;
                r
            }),
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let duration = form.duration_minutes;
        let calendar_id = cal.id.clone();

        let problems = if let Some(id) = &editing_id {
            let Some(mut event) = self.store.event(id).cloned() else {
                self.status = "That event no longer exists".into();
                self.dialog = None;
                return;
            };
            // Shift exceptions with the series so cancelled /
            // detached occurrences stay aligned.
            let delta = start.epoch_seconds_as_utc() - event.start.epoch_seconds_as_utc();
            if delta != 0 {
                for ex in &mut event.exdates {
                    *ex = ex.add_seconds(delta);
                }
                for rd in &mut event.rdates {
                    *rd = rd.add_seconds(delta);
                }
            }
            event.title = title.clone();
            event.calendar_id = calendar_id;
            event.start = start;
            event.end = start.add_minutes(duration);
            // Replace the first relative and first absolute
            // reminder from the form (blanking a repeat count
            // clears its schedule; blanking the absolute
            // instant clears that alarm). The absolute instant
            // is a named point in time: it does not shift when
            // the event start moves. Further reminders of
            // either kind are preserved untouched.
            event.reminders = merge_form_reminders(&event.reminders, reminder, absolute_reminder);
            self.store.add_event(event)
        } else {
            self.next_id += 1;
            let mut event = Event::new(
                format!("crabby-{}@crabby-calendar", self.next_id),
                calendar_id,
                title.clone(),
                start,
                start.add_minutes(duration),
            );
            event.timezone = TimeZone::fixed(-300);
            event.reminders = merge_form_reminders(&[], reminder, absolute_reminder);
            self.store.add_event(event)
        };
        self.focus = date;
        self.dialog = None;
        self.status = if problems.is_empty() {
            if editing_id.is_some() {
                format!("Saved \"{title}\"")
            } else {
                format!("Added \"{title}\" on {}", date.pretty())
            }
        } else {
            format!("Saved with warnings: {}", problems.join(", "))
        };
        self.persist();
    }

    fn cancel_occurrence_action(&mut self, event_id: &str, occurrence_start: DateTime) {
        match cancel_occurrence(&mut self.store, event_id, occurrence_start) {
            Ok(()) => {
                self.status = format!(
                    "Cancelled the {} occurrence - the series continues",
                    occurrence_start.date.pretty()
                );
                self.dialog = None;
                self.persist();
            }
            Err(e) => self.status = format!("Could not cancel occurrence: {e}"),
        }
    }

    fn detach_occurrence_action(&mut self, event_id: &str, occurrence_start: DateTime) {
        self.next_id += 1;
        let new_id = format!("crabby-{}@crabby-calendar", self.next_id);
        match detach_occurrence(
            &mut self.store,
            event_id,
            occurrence_start,
            &new_id,
            OccurrenceEdit::default(),
        ) {
            Ok(detached) => {
                self.status = "Detached this occurrence - editing the standalone copy".into();
                self.persist();
                self.open_edit_event(&detached.event_id);
            }
            Err(e) => self.status = format!("Could not detach occurrence: {e}"),
        }
    }

    fn restore_excluded_action(&mut self, event_id: &str) {
        let excluded = excluded_occurrences(&self.store, event_id).unwrap_or_default();
        let Some(last) = excluded.last().copied() else {
            self.status = "No excluded occurrences to restore".into();
            return;
        };
        match restore_occurrence(&mut self.store, event_id, last) {
            Ok(()) => {
                self.status = format!("Restored the {} occurrence", last.date.pretty());
                self.dialog = None;
                self.persist();
            }
            Err(e) => self.status = format!("Could not restore occurrence: {e}"),
        }
    }
}

// ---------- layout ----------
struct Layout {
    search: Rect,
    theme_btns: [Rect; 3],
    today_btn: Rect,
    prev_btn: Rect,
    next_btn: Rect,
    view_btns: [Rect; 4],
    new_btn: Rect,
    sidebar: Rect,
    main: Rect,
}

fn layout(w: f32, h: f32) -> Layout {
    let pad = 20.0;
    let theme_w = 64.0 * 3.0;
    let search = Rect::new(w - pad - theme_w - 12.0 - 272.0, 20.0, 272.0, 36.0);
    let tx = w - pad - theme_w;
    let theme_btns = [
        Rect::new(tx, 20.0, 64.0, 36.0),
        Rect::new(tx + 64.0, 20.0, 64.0, 36.0),
        Rect::new(tx + 128.0, 20.0, 64.0, 36.0),
    ];
    let bar_y = 72.0;
    let today_btn = Rect::new(pad, bar_y, 76.0, 36.0);
    let prev_btn = Rect::new(pad + 84.0, bar_y, 36.0, 36.0);
    let next_btn = Rect::new(pad + 124.0, bar_y, 36.0, 36.0);
    let new_btn = Rect::new(w - pad - 132.0, bar_y, 132.0, 36.0);
    let view_w = 76.0 * 4.0;
    let vx = new_btn.x() - 12.0 - view_w;
    let view_btns = [
        Rect::new(vx, bar_y, 76.0, 36.0),
        Rect::new(vx + 76.0, bar_y, 76.0, 36.0),
        Rect::new(vx + 152.0, bar_y, 76.0, 36.0),
        Rect::new(vx + 228.0, bar_y, 76.0, 36.0),
    ];
    let body_y = bar_y + 48.0;
    let sidebar = Rect::new(pad, body_y, 248.0, h - body_y - pad);
    let main = Rect::new(
        pad + 248.0 + 16.0,
        body_y,
        w - pad - (pad + 248.0 + 16.0),
        h - body_y - pad,
    );
    Layout {
        search,
        theme_btns,
        today_btn,
        prev_btn,
        next_btn,
        view_btns,
        new_btn,
        sidebar,
        main,
    }
}

/// Sidebar sub-geometry shared by draw + click.
struct SidebarGeom {
    mini_title_y: f32,
    mini_grid: Rect,  // 7x6 cells
    calendars_y: f32, // first calendar row top
    reminders_y: f32,
}
fn sidebar_geom(sidebar: Rect, calendar_count: usize) -> SidebarGeom {
    let mini_title_y = sidebar.y() + 32.0;
    let mini_grid = Rect::new(
        sidebar.x() + 14.0,
        mini_title_y + 28.0,
        sidebar.width() - 28.0,
        6.0 * 25.0,
    );
    let calendars_y = mini_grid.bottom() + 38.0;
    let reminders_y = calendars_y + calendar_count as f32 * 30.0 + 34.0;
    SidebarGeom {
        mini_title_y,
        mini_grid,
        calendars_y,
        reminders_y,
    }
}

fn cal_row_rect(sidebar: Rect, geom: &SidebarGeom, i: usize) -> Rect {
    Rect::new(
        sidebar.x() + 10.0,
        geom.calendars_y + i as f32 * 30.0,
        sidebar.width() - 20.0,
        28.0,
    )
}

fn month_grid_rect(main: Rect) -> Rect {
    // Below the weekday header inside the main panel.
    Rect::new(
        main.x() + 10.0,
        main.y() + 40.0,
        main.width() - 20.0,
        main.height() - 52.0,
    )
}

fn search_results_rect(l: &Layout, count: usize) -> Rect {
    Rect::new(
        l.search.x(),
        l.search.bottom() + 6.0,
        l.search.width(),
        12.0 + count.max(1) as f32 * 34.0,
    )
}

fn dialog_rect(w: f32, h: f32, app: &App) -> Rect {
    let (dw, dh) = match app.dialog {
        Some(Dialog::New(_)) => (520.0, 696.0),
        Some(Dialog::CalDav(_)) => (560.0, 540.0),
        _ => (500.0, 440.0),
    };
    Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh)
}

fn sync_card_rect(sb: Rect) -> Rect {
    Rect::new(sb.x() + 12.0, sb.bottom() - 176.0, sb.width() - 24.0, 64.0)
}

fn week_toggle_rect(sb: Rect) -> Rect {
    let card = sync_card_rect(sb);
    Rect::new(card.right() - 108.0, card.y() + 7.0, 94.0, 22.0)
}

/// Reminder banner: (card, snooze, dismiss).
fn reminder_banner_rects(w: f32) -> (Rect, Rect, Rect) {
    let card = Rect::new(w / 2.0 - 300.0, 124.0, 600.0, 58.0);
    let dismiss = Rect::new(card.right() - 16.0 - 96.0, card.y() + 12.0, 96.0, 34.0);
    let snooze = Rect::new(dismiss.x() - 10.0 - 116.0, card.y() + 12.0, 116.0, 34.0);
    (card, snooze, dismiss)
}

/// Detail-dialog action buttons, shared by draw + click.
/// Actions: delete, edit, close, cancel-occ, detach, restore.
fn detail_button_rects(
    r: Rect,
    recurring: bool,
    has_excluded: bool,
) -> Vec<(Rect, &'static str, String)> {
    let y = r.bottom() - 58.0;
    let mut out = vec![
        (
            Rect::new(r.x() + 24.0, y, 116.0, 38.0),
            "delete",
            "Delete series".to_string(),
        ),
        (
            Rect::new(r.right() - 24.0 - 116.0 - 10.0 - 104.0, y, 104.0, 38.0),
            "edit",
            "Edit".to_string(),
        ),
        (
            Rect::new(r.right() - 24.0 - 116.0, y, 116.0, 38.0),
            "close",
            "Close".to_string(),
        ),
    ];
    if recurring || has_excluded {
        let y2 = y - 48.0;
        let mut x = r.x() + 24.0;
        if recurring {
            out.push((
                Rect::new(x, y2, 150.0, 38.0),
                "cancel-occ",
                "Cancel occurrence".to_string(),
            ));
            x += 160.0;
            out.push((
                Rect::new(x, y2, 140.0, 38.0),
                "detach",
                "Detach & edit".to_string(),
            ));
            x += 150.0;
        }
        if has_excluded {
            out.push((
                Rect::new(x, y2, 130.0, 38.0),
                "restore",
                "Restore excluded".to_string(),
            ));
        }
    }
    out
}

/// CalDAV dialog geometry: fields (server, username,
/// password, local calendar) + buttons (cancel, save, sync)
/// + conflict buttons (keep mine, keep server, keep both).
fn caldav_rects(r: Rect) -> ([Rect; 4], [Rect; 3], [Rect; 3]) {
    let x = r.x() + 28.0;
    let w = r.width() - 56.0;
    let fields = [
        Rect::new(x, r.y() + 96.0, w, 40.0),
        Rect::new(x, r.y() + 160.0, w, 40.0),
        Rect::new(x, r.y() + 224.0, w, 40.0),
        Rect::new(x, r.y() + 288.0, w, 40.0),
    ];
    let y = r.bottom() - 58.0;
    let buttons = [
        Rect::new(x, y, 104.0, 38.0),
        Rect::new(r.right() - 28.0 - 150.0 - 12.0 - 104.0, y, 104.0, 38.0),
        Rect::new(r.right() - 28.0 - 150.0, y, 150.0, 38.0),
    ];
    let cy = r.y() + 404.0;
    let bw = (w - 20.0) / 3.0;
    let conflicts = [
        Rect::new(x, cy, bw, 36.0),
        Rect::new(x + bw + 10.0, cy, bw, 36.0),
        Rect::new(x + 2.0 * (bw + 10.0), cy, bw, 36.0),
    ];
    (fields, buttons, conflicts)
}

// ---------- drawing helpers ----------
fn panel(app: &App, p: &mut Painter, r: Rect, radius: f32) {
    let t = &app.theme;
    if t.is_glass() {
        p.shadow(
            r,
            radius,
            Point::new(0.0, 6.0),
            18.0,
            Color::BLACK.with_alpha(90),
        );
        p.glass_panel(r, radius, t.content, 6.0);
    } else {
        p.rounded_rect(r, radius, t.content);
    }
    p.border(r, radius, 1.0, t.border);
}

fn button(app: &App, text: &Text, p: &mut Painter, r: Rect, label: &str, primary: bool) {
    let t = &app.theme;
    let hovered = r.contains(app.hover);
    let pal = suite::palette(t.kind);
    let style = if primary {
        suite::Btn::Accent
    } else {
        suite::Btn::Normal
    };
    suite::button_surface(
        p,
        r,
        style,
        &pal,
        suite::BtnState {
            hover: hovered,
            ..Default::default()
        },
    );
    let col = if primary { Color::WHITE } else { t.text };
    text.draw_center(p, label, r.center().x, r.center().y + 5.0, 13.5, col);
}

fn segmented(
    app: &App,
    text: &Text,
    p: &mut Painter,
    btns: &[Rect],
    labels: &[&str],
    selected: usize,
) {
    let t = &app.theme;
    let track = Rect::new(
        btns[0].x(),
        btns[0].y(),
        btns.iter().map(|b| b.width()).sum(),
        btns[0].height(),
    );
    p.rounded_rect(track, 10.0, t.control);
    p.border(track, 10.0, 1.0, t.border);
    for (i, r) in btns.iter().enumerate() {
        if i == selected {
            suite::button_surface(
                p,
                Rect::new(r.x() + 3.0, r.y() + 3.0, r.width() - 6.0, r.height() - 6.0),
                suite::Btn::Accent,
                &suite::palette(t.kind),
                suite::BtnState::default(),
            );
        }
        let col = if i == selected {
            Color::WHITE
        } else if t.is_glass() {
            Color::WHITE.with_alpha(200)
        } else {
            t.text_muted
        };
        text.draw_center(p, labels[i], r.center().x, r.center().y + 5.0, 13.0, col);
    }
}

fn chevron(p: &mut Painter, cx: f32, cy: f32, dir: f32, color: Color) {
    p.line(
        Point::new(cx - dir * 3.0, cy - 6.0),
        Point::new(cx + dir * 3.0, cy),
        2.0,
        color,
    );
    p.line(
        Point::new(cx + dir * 3.0, cy),
        Point::new(cx - dir * 3.0, cy + 6.0),
        2.0,
        color,
    );
}

fn bell_icon(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.polygon(
        &[
            Point::new(cx - 6.0, cy + 5.0),
            Point::new(cx - 4.5, cy - 2.0),
            Point::new(cx - 2.0, cy - 6.0),
            Point::new(cx + 2.0, cy - 6.0),
            Point::new(cx + 4.5, cy - 2.0),
            Point::new(cx + 6.0, cy + 5.0),
        ],
        color,
    );
    p.circle(Point::new(cx, cy + 8.0), 2.0, color);
}

fn chip(app: &App, text: &Text, p: &mut Painter, r: Rect, occ: &Occurrence, show_time: bool) {
    let color = app.calendar_color(&occ.calendar_id);
    let fill = if app.theme.is_glass() {
        color.with_alpha(215)
    } else {
        color
    };
    p.rounded_rect(r, 4.5, fill);
    let label = if occ.all_day || !show_time {
        occ.title.clone()
    } else {
        format!("{} {}", occ.start.time.hhmm(), occ.title)
    };
    let fitted = text.fit(&label, 11.0, r.width() - 10.0);
    text.draw(
        p,
        &fitted,
        r.x() + 5.0,
        r.center().y + 4.0,
        11.0,
        Color::WHITE,
    );
}

// ---------- main draw ----------
fn draw(app: &App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let t = &app.theme;
    let l = layout(w, h);
    let mut p = Painter::new(fb);
    p.set_scale(scale);

    suite::draw_background(&mut p, w, h, t.kind, &suite::palette(t.kind));

    let sub = format!(
        "{}  ·  {} calendars  ·  {} events{}  ·  {}",
        app.period_title(),
        app.store.calendars.len(),
        app.store.events.len(),
        if app.demo {
            "  ·  sample events, not your data"
        } else {
            ""
        },
        app.sync_label()
    );
    // Navy OS header band (shared suite chrome); the search field
    // sits on the band, so title fitting stops at its left edge.
    suite::draw_os_header_ex(
        &mut p,
        w,
        "Crabby Calendar",
        &sub,
        t.kind,
        &suite::palette(t.kind),
        l.theme_btns,
        l.search.x() - 12.0,
        None,
        &|p, s, x, y, size, c| text.draw(p, s, x, y, size, c),
        &|s, size| text.width(s, size),
    );
    if app.demo {
        let badge = Rect::new(
            76.0 + text.width("Crabby Calendar", 20.0) + 12.0,
            16.0,
            text.width(DEMO_BADGE, 11.5) + 18.0,
            22.0,
        );
        p.rounded_rect(badge, 11.0, BRAND);
        text.draw_center(
            &mut p,
            DEMO_BADGE,
            badge.center().x,
            badge.center().y + 4.0,
            11.5,
            Color::WHITE,
        );
    }

    // Search box.
    let s = l.search;
    suite::field_surface(&mut p, s, &suite::palette(t.kind), false);
    p.circle_border(
        Point::new(s.x() + 20.0, s.center().y - 2.0),
        6.0,
        1.8,
        t.text_faint,
    );
    p.line(
        Point::new(s.x() + 24.5, s.center().y + 2.5),
        Point::new(s.x() + 29.0, s.center().y + 7.0),
        1.8,
        t.text_faint,
    );
    if app.query.is_empty() {
        text.draw(
            &mut p,
            "Search events…",
            s.x() + 38.0,
            s.center().y + 5.0,
            14.0,
            t.text_faint,
        );
    } else {
        text.draw(
            &mut p,
            &text.fit(&app.query, 14.0, s.width() - 52.0),
            s.x() + 38.0,
            s.center().y + 5.0,
            14.0,
            t.text,
        );
    }

    // Toolbar: Today / prev / next / period / views / New event.
    button(app, text, &mut p, l.today_btn, "Today", false);
    for (btn, dir) in [(l.prev_btn, -1.0), (l.next_btn, 1.0)] {
        p.rounded_rect(
            btn,
            9.0,
            if btn.contains(app.hover) {
                t.control_hover
            } else {
                t.control
            },
        );
        p.border(btn, 9.0, 1.0, t.border);
        chevron(&mut p, btn.center().x, btn.center().y, dir, t.text_muted);
    }
    let period_x = l.next_btn.right() + 16.0;
    let period = app.period_title();
    text.draw(
        &mut p,
        &text.fit(&period, 19.0, l.view_btns[0].x() - period_x - 10.0),
        period_x,
        l.today_btn.center().y + 7.0,
        19.0,
        t.text,
    );
    let view_idx = ViewKind::ALL
        .iter()
        .position(|v| *v == app.view)
        .unwrap_or(0);
    segmented(
        app,
        text,
        &mut p,
        &l.view_btns,
        &["Month", "Week", "Day", "Agenda"],
        view_idx,
    );
    // New event (brand) with a drawn plus.
    let nb = l.new_btn;
    p.rounded_rect(
        nb,
        9.0,
        if nb.contains(app.hover) {
            BRAND.lerp(Color::WHITE, 0.12)
        } else {
            BRAND
        },
    );
    p.line(
        Point::new(nb.x() + 22.0, nb.center().y - 6.0),
        Point::new(nb.x() + 22.0, nb.center().y + 6.0),
        2.2,
        Color::WHITE,
    );
    p.line(
        Point::new(nb.x() + 16.0, nb.center().y),
        Point::new(nb.x() + 28.0, nb.center().y),
        2.2,
        Color::WHITE,
    );
    text.draw(
        &mut p,
        "New event",
        nb.x() + 38.0,
        nb.center().y + 5.0,
        13.5,
        Color::WHITE,
    );

    draw_sidebar(app, text, &mut p, &l);
    panel(app, &mut p, l.main, t.radius_lg);
    match app.view {
        ViewKind::Month => draw_month(app, text, &mut p, &l),
        ViewKind::Week => draw_week(app, text, &mut p, &l),
        ViewKind::Day => draw_day(app, text, &mut p, &l),
        ViewKind::Agenda => draw_agenda(app, text, &mut p, &l),
    }

    // Search results: opaque card over everything below the search box.
    if !app.query.is_empty() && app.dialog.is_none() {
        draw_search_results(app, text, &mut p, &l);
    }
    if !app.due_reminders.is_empty() && app.dialog.is_none() {
        draw_reminder_banner(app, text, &mut p, w);
    }
    if app.dialog.is_some() {
        draw_dialog(app, text, &mut p, w, h);
    }
}

fn draw_reminder_banner(app: &App, text: &Text, p: &mut Painter, w: f32) {
    let Some(due) = app.due_reminders.first() else {
        return;
    };
    let (card, snooze, dismiss) = reminder_banner_rects(w);
    p.shadow(
        card,
        14.0,
        Point::new(0.0, 8.0),
        22.0,
        Color::BLACK.with_alpha(120),
    );
    p.rounded_rect(card, 14.0, NAVY);
    p.border(card, 14.0, 1.0, Color::WHITE.with_alpha(48));
    bell_icon(p, card.x() + 28.0, card.center().y, BRAND);
    text.draw(
        p,
        &text.fit(&due.title, 15.0, snooze.x() - card.x() - 70.0),
        card.x() + 50.0,
        card.center().y - 2.0,
        15.0,
        Color::WHITE,
    );
    let when = format!(
        "Starts {} {} UTC{}{}",
        due.occurrence_start.date.weekday().short(),
        due.occurrence_start.time.hhmm(),
        // A repeating alarm's banner says which firing this is,
        // so a repeat is not mistaken for a duplicate alert.
        if due.repeat_count > 0 {
            format!(
                "  ·  firing {} of {}",
                due.repeat_index + 1,
                due.repeat_count + 1
            )
        } else {
            String::new()
        },
        if app.due_reminders.len() > 1 {
            format!("  ·  +{} more", app.due_reminders.len() - 1)
        } else {
            String::new()
        }
    );
    text.draw(
        p,
        &when,
        card.x() + 50.0,
        card.center().y + 17.0,
        12.0,
        Color::rgb(0xa8, 0xbd, 0xd6),
    );
    button(app, text, p, snooze, "Snooze 10 min", false);
    button(app, text, p, dismiss, "Dismiss", true);
}

fn sidebar_colors(app: &App) -> (Color, Color, Color) {
    // (text, muted, faint) on the sidebar surface.
    if app.theme.kind == ThemeKind::Light {
        (
            Color::WHITE,
            Color::rgb(0xb9, 0xc8, 0xdd),
            Color::rgb(0x8f, 0xa5, 0xbf),
        )
    } else {
        (app.theme.text, app.theme.text_muted, app.theme.text_faint)
    }
}

fn draw_sidebar(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let sb = l.sidebar;
    if t.is_glass() {
        p.shadow(
            sb,
            t.radius_lg,
            Point::new(0.0, 6.0),
            18.0,
            Color::BLACK.with_alpha(90),
        );
        p.glass_panel(sb, t.radius_lg, NAVY_2.with_alpha(170), 6.0);
    } else if t.kind == ThemeKind::Light {
        p.rounded_rect(sb, t.radius_lg, NAVY);
    } else {
        p.rounded_rect(sb, t.radius_lg, t.surface);
    }
    p.border(sb, t.radius_lg, 1.0, t.border);
    let (fg, muted, faint) = sidebar_colors(app);
    let geom = sidebar_geom(sb, app.store.calendars.len());

    // Mini month.
    let mini_title = format!("{} {}", app.focus.month_name(), app.focus.year);
    text.draw(p, &mini_title, sb.x() + 16.0, geom.mini_title_y, 15.0, fg);
    let cell_w = geom.mini_grid.width() / 7.0;
    let cell_h = geom.mini_grid.height() / 6.0;
    for i in 0..7 {
        let wd = Weekday::from_index(app.week_start().index() + i);
        text.draw_center(
            p,
            &wd.short()[..1],
            geom.mini_grid.x() + cell_w * (i as f32 + 0.5),
            geom.mini_grid.y() - 6.0,
            11.0,
            faint,
        );
    }
    let mv = month_view(
        &app.store,
        app.focus.year,
        app.focus.month,
        app.week_start(),
        app.today,
        app.focus,
    );
    for (row_i, row) in mv.weeks.iter().enumerate() {
        for (col_i, cell) in row.iter().enumerate() {
            let cx = geom.mini_grid.x() + cell_w * (col_i as f32 + 0.5);
            let cy = geom.mini_grid.y() + cell_h * (row_i as f32 + 0.5);
            if cell.is_today {
                p.circle(Point::new(cx, cy), 11.0, BRAND);
            } else if cell.is_selected {
                p.circle_border(Point::new(cx, cy), 11.0, 1.6, fg);
            }
            let col = if cell.is_today {
                Color::WHITE
            } else if cell.in_month {
                fg
            } else {
                faint
            };
            text.draw_center(p, &cell.date.day.to_string(), cx, cy + 4.5, 12.5, col);
            if !cell.occurrences.is_empty() && !cell.is_today {
                p.circle(Point::new(cx, cy + 9.0), 1.8, BRAND);
            }
        }
    }

    // Calendars with visibility toggles.
    text.draw(
        p,
        "MY CALENDARS",
        sb.x() + 16.0,
        geom.calendars_y - 12.0,
        11.5,
        faint,
    );
    for (i, cal) in app.store.calendars.iter().enumerate() {
        let r = cal_row_rect(sb, &geom, i);
        if r.contains(app.hover) {
            p.rounded_rect(r, 7.0, Color::WHITE.with_alpha(18));
        }
        let color = app.calendar_color(&cal.id);
        let box_r = Rect::new(r.x() + 6.0, r.center().y - 8.0, 16.0, 16.0);
        if cal.visible {
            p.rounded_rect(box_r, 4.5, color);
            // Check mark.
            p.line(
                Point::new(box_r.x() + 3.5, box_r.center().y),
                Point::new(box_r.x() + 6.5, box_r.center().y + 3.5),
                2.0,
                Color::WHITE,
            );
            p.line(
                Point::new(box_r.x() + 6.5, box_r.center().y + 3.5),
                Point::new(box_r.x() + 12.5, box_r.center().y - 4.0),
                2.0,
                Color::WHITE,
            );
        } else {
            p.border(box_r, 4.5, 1.6, color);
        }
        let count = app
            .store
            .events
            .iter()
            .filter(|e| e.calendar_id == cal.id)
            .count();
        text.draw(
            p,
            &text.fit(&cal.name, 13.5, r.width() - 70.0),
            box_r.right() + 10.0,
            r.center().y + 5.0,
            13.5,
            if cal.visible { fg } else { faint },
        );
        text.draw_right(
            p,
            &count.to_string(),
            r.right() - 8.0,
            r.center().y + 5.0,
            12.0,
            faint,
        );
    }

    // Upcoming reminders (next 7 days from the focus day).
    let ry = geom.reminders_y;
    bell_icon(p, sb.x() + 22.0, ry - 16.0, BRAND);
    text.draw(
        p,
        "UPCOMING REMINDERS",
        sb.x() + 36.0,
        ry - 12.0,
        11.5,
        faint,
    );
    let from = DateTime::midnight(app.focus);
    let due = app.store.reminders_between(from, from.add_days(7));
    if due.is_empty() {
        text.draw(
            p,
            "None in the next 7 days",
            sb.x() + 16.0,
            ry + 14.0,
            12.5,
            muted,
        );
    } else {
        for (i, r) in due.iter().take(4).enumerate() {
            let y = ry + 14.0 + i as f32 * 36.0;
            if y + 30.0 > sb.bottom() - 190.0 {
                break;
            }
            // A relative repeating firing carries its place in
            // the schedule on the title line ("Design review
            // (1/3)"): the when-line below has no room for it
            // next to the offset without truncating.
            let title = if !r.absolute && r.repeat_count > 0 {
                format!(
                    "{} ({}/{})",
                    r.title,
                    r.repeat_index + 1,
                    r.repeat_count + 1
                )
            } else {
                r.title.clone()
            };
            text.draw(
                p,
                &text.fit(&title, 13.0, sb.width() - 32.0),
                sb.x() + 16.0,
                y,
                13.0,
                fg,
            );
            // Compact lead for the narrow sidebar (the full
            // ReminderDue::label would truncate): the line
            // already shows the trigger weekday/day/time, so an
            // absolute firing only needs "once" — or its place
            // in a REPEAT/DURATION schedule, "firing 1/3" — and
            // never implies it repeats with the series.
            let lead = if r.absolute {
                if r.repeat_count == 0 {
                    "once".to_string()
                } else {
                    format!("firing {}/{}", r.repeat_index + 1, r.repeat_count + 1)
                }
            } else if r.repeat_count == 0 {
                r.label().to_lowercase()
            } else {
                let full = r.label().to_lowercase();
                full.rsplit_once(" (firing ")
                    .map(|(base, _)| base.to_string())
                    .unwrap_or(full)
            };
            let when = format!(
                "{} {} · {} · {}",
                r.trigger.date.weekday().short(),
                r.trigger.date.day,
                r.trigger.time.pretty12(),
                lead
            );
            text.draw(
                p,
                &text.fit(&when, 11.5, sb.width() - 32.0),
                sb.x() + 16.0,
                y + 16.0,
                11.5,
                muted,
            );
        }
    }

    // Sync card: honest CalDAV state + week-start toggle.
    {
        let card = sync_card_rect(sb);
        p.rounded_rect(
            card,
            10.0,
            if card.contains(app.hover) {
                Color::WHITE.with_alpha(24)
            } else {
                Color::WHITE.with_alpha(16)
            },
        );
        p.border(card, 10.0, 1.0, Color::WHITE.with_alpha(36));
        text.draw(p, "SYNC", card.x() + 14.0, card.y() + 22.0, 11.0, faint);
        text.draw(
            p,
            &text.fit(&app.sync_label(), 12.0, card.width() - 28.0),
            card.x() + 14.0,
            card.y() + 40.0,
            12.0,
            fg,
        );
        text.draw(
            p,
            if app.incremental_sync() {
                "Incremental \u{b7} click to configure"
            } else {
                "Click to configure CalDAV"
            },
            card.x() + 14.0,
            card.y() + 56.0,
            11.0,
            muted,
        );
        let toggle = week_toggle_rect(sb);
        p.rounded_rect(toggle, 8.0, Color::WHITE.with_alpha(20));
        p.border(toggle, 8.0, 1.0, Color::WHITE.with_alpha(36));
        text.draw_center(
            p,
            &format!("Week: {}", app.week_start().short()),
            toggle.center().x,
            toggle.center().y + 4.5,
            11.5,
            fg,
        );
    }

    // Recurrence summary card: series + exception counts from the
    // exceptions model (detach/cancel/restore single occurrences).
    {
        let summary = recurrence_summary(&app.store);
        let card = Rect::new(sb.x() + 12.0, sb.bottom() - 104.0, sb.width() - 24.0, 66.0);
        p.rounded_rect(card, 10.0, Color::WHITE.with_alpha(16));
        p.border(card, 10.0, 1.0, Color::WHITE.with_alpha(36));
        p.fill_rect(
            Rect::new(card.x(), card.y() + 10.0, 3.0, card.height() - 20.0),
            BRAND,
        );
        text.draw(
            p,
            "RECURRENCE",
            card.x() + 14.0,
            card.y() + 22.0,
            11.0,
            faint,
        );
        let line = format!(
            "{} recurring series · {} exception{}",
            summary.recurring_series,
            summary.excluded_occurrences,
            if summary.excluded_occurrences == 1 {
                ""
            } else {
                "s"
            }
        );
        text.draw(
            p,
            &text.fit(&line, 12.5, card.width() - 28.0),
            card.x() + 14.0,
            card.y() + 42.0,
            12.5,
            fg,
        );
        text.draw(
            p,
            &text.fit("Detach or cancel one at a time", 11.0, card.width() - 28.0),
            card.x() + 14.0,
            card.y() + 58.0,
            11.0,
            muted,
        );
    }

    // Status line pinned to the sidebar bottom.
    if !app.status.is_empty() {
        text.draw(
            p,
            &text.fit(&app.status, 11.5, sb.width() - 32.0),
            sb.x() + 16.0,
            sb.bottom() - 14.0,
            11.5,
            muted,
        );
    }
}

fn draw_month(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let main = l.main;
    let grid = month_grid_rect(main);
    let cell_w = grid.width() / 7.0;
    let cell_h = grid.height() / 6.0;
    for i in 0..7 {
        let wd = Weekday::from_index(app.week_start().index() + i);
        text.draw(
            p,
            wd.short(),
            grid.x() + cell_w * i as f32 + 8.0,
            main.y() + 28.0,
            12.5,
            t.text_muted,
        );
    }
    let mv = month_view(
        &app.store,
        app.focus.year,
        app.focus.month,
        app.week_start(),
        app.today,
        app.focus,
    );
    for (row_i, row) in mv.weeks.iter().enumerate() {
        for (col_i, cell) in row.iter().enumerate() {
            let r = Rect::new(
                grid.x() + cell_w * col_i as f32,
                grid.y() + cell_h * row_i as f32,
                cell_w,
                cell_h,
            );
            let weekend = matches!(cell.date.weekday(), Weekday::Sat | Weekday::Sun);
            if !cell.in_month {
                p.fill_rect(
                    r,
                    t.surface_hover
                        .with_alpha(if t.is_glass() { 40 } else { 90 }),
                );
            } else if weekend {
                p.fill_rect(
                    r,
                    t.surface_hover
                        .with_alpha(if t.is_glass() { 26 } else { 55 }),
                );
            }
            if r.contains(app.hover) && app.dialog.is_none() {
                p.fill_rect(r, t.surface_hover.with_alpha(70));
            }
            p.border(
                r,
                0.0,
                1.0,
                t.border.with_alpha(if t.is_glass() { 70 } else { 160 }),
            );
            // Day number; today gets a brand disc.
            let num_c = Point::new(r.x() + 16.0, r.y() + 16.0);
            if cell.is_today {
                p.circle(num_c, 11.5, BRAND);
                text.draw_center(
                    p,
                    &cell.date.day.to_string(),
                    num_c.x,
                    num_c.y + 4.5,
                    13.0,
                    Color::WHITE,
                );
            } else {
                text.draw_center(
                    p,
                    &cell.date.day.to_string(),
                    num_c.x,
                    num_c.y + 4.5,
                    13.0,
                    if cell.in_month { t.text } else { t.text_faint },
                );
            }
            if cell.is_selected && !cell.is_today {
                p.border(
                    Rect::new(r.x() + 1.5, r.y() + 1.5, r.width() - 3.0, r.height() - 3.0),
                    6.0,
                    2.0,
                    BRAND,
                );
            } else if cell.is_selected && cell.is_today {
                p.border(
                    Rect::new(r.x() + 1.5, r.y() + 1.5, r.width() - 3.0, r.height() - 3.0),
                    6.0,
                    2.0,
                    BRAND.with_alpha(160),
                );
            }
            // Event chips.
            let max_chips = (((cell_h - 34.0) / 21.0).floor() as usize).clamp(1, 4);
            let (shown, more) = cell.visible_chips(max_chips);
            for (i, occ) in shown.iter().enumerate() {
                let cr = Rect::new(
                    r.x() + 5.0,
                    r.y() + 30.0 + i as f32 * 21.0,
                    r.width() - 10.0,
                    18.0,
                );
                chip(app, text, p, cr, occ, true);
            }
            if more > 0 {
                text.draw(
                    p,
                    &format!("+{more} more"),
                    r.x() + 8.0,
                    r.y() + 30.0 + shown.len() as f32 * 21.0 + 13.0,
                    11.0,
                    t.text_muted,
                );
            }
        }
    }
}

/// Shared week/day timeline. `columns` is 7 for week, 1 for day.
fn draw_timeline(app: &App, text: &Text, p: &mut Painter, l: &Layout, days: &[DayColumn]) {
    let t = &app.theme;
    let main = l.main;
    let gutter = 58.0;
    let area = Rect::new(
        main.x() + 10.0,
        main.y() + 10.0,
        main.width() - 20.0,
        main.height() - 20.0,
    );
    let col_w = (area.width() - gutter) / days.len() as f32;
    let header_h = 46.0;
    let allday_h = 30.0;
    let grid_y = area.y() + header_h + allday_h;
    let grid_h = area.bottom() - grid_y;
    let hours = (DAY_END_HOUR - DAY_START_HOUR) as f32;
    let hour_h = grid_h / hours;
    let y_for = |minute: i64| grid_y + ((minute - DAY_START_HOUR * 60) as f32 / 60.0) * hour_h;

    // Day headers + all-day chips.
    for (i, day) in days.iter().enumerate() {
        let x = area.x() + gutter + col_w * i as f32;
        text.draw_center(
            p,
            day.date.weekday().short(),
            x + col_w / 2.0,
            area.y() + 18.0,
            12.0,
            t.text_muted,
        );
        let num_c = Point::new(x + col_w / 2.0, area.y() + 34.0);
        if day.is_today {
            p.circle(num_c, 11.5, BRAND);
            text.draw_center(
                p,
                &day.date.day.to_string(),
                num_c.x,
                num_c.y + 4.5,
                13.0,
                Color::WHITE,
            );
        } else {
            text.draw_center(
                p,
                &day.date.day.to_string(),
                num_c.x,
                num_c.y + 4.5,
                14.0,
                t.text,
            );
        }
        if day.date == app.focus && days.len() > 1 {
            p.border(
                Rect::new(
                    x + 1.0,
                    area.y() + 2.0,
                    col_w - 2.0,
                    header_h + allday_h - 2.0,
                ),
                7.0,
                1.6,
                BRAND.with_alpha(170),
            );
        }
        for (j, occ) in day.all_day.iter().take(1).enumerate() {
            let cr = Rect::new(
                x + 4.0,
                area.y() + header_h + 4.0 + j as f32 * 21.0,
                col_w - 8.0,
                19.0,
            );
            chip(app, text, p, cr, occ, false);
        }
        if day.all_day.len() > 1 {
            text.draw_right(
                p,
                &format!("+{}", day.all_day.len() - 1),
                x + col_w - 6.0,
                area.y() + header_h + 18.0,
                11.0,
                t.text_muted,
            );
        }
    }
    text.draw_right(
        p,
        "All day",
        area.x() + gutter - 8.0,
        area.y() + header_h + 18.0,
        11.0,
        t.text_faint,
    );

    // Hour grid.
    for h in DAY_START_HOUR..=DAY_END_HOUR {
        let y = y_for(h * 60);
        p.line(
            Point::new(area.x() + gutter, y),
            Point::new(area.right(), y),
            1.0,
            t.border.with_alpha(if t.is_glass() { 60 } else { 140 }),
        );
        if h < DAY_END_HOUR {
            let label = TimeOfDay::hm(h as u32, 0).pretty12();
            text.draw_right(
                p,
                &label,
                area.x() + gutter - 8.0,
                y + 13.0,
                11.0,
                t.text_faint,
            );
        }
    }
    for i in 0..=days.len() {
        let x = area.x() + gutter + col_w * i as f32;
        p.line(
            Point::new(x, grid_y),
            Point::new(x, area.bottom()),
            1.0,
            t.border.with_alpha(if t.is_glass() { 60 } else { 140 }),
        );
    }

    // Timed blocks.
    for (i, day) in days.iter().enumerate() {
        let x0 = area.x() + gutter + col_w * i as f32;
        for block in &day.blocks {
            if block.end_minute <= DAY_START_HOUR * 60 || block.start_minute >= DAY_END_HOUR * 60 {
                continue;
            }
            let bw = (col_w - 8.0) / block.columns as f32;
            let bx = x0 + 4.0 + bw * block.column as f32;
            let by = y_for(block.start_minute.max(DAY_START_HOUR * 60));
            let bh = (y_for(block.end_minute.min(DAY_END_HOUR * 60)) - by).max(18.0);
            let r = Rect::new(bx, by + 1.0, bw - 3.0, bh - 2.0);
            let color = app.calendar_color(&block.occurrence.calendar_id);
            p.rounded_rect(
                r,
                6.0,
                color.with_alpha(if t.is_glass() { 220 } else { 255 }),
            );
            if bh < 26.0 {
                // Short block (e.g. 15-minute standup): one centred line.
                let title = text.fit(&block.occurrence.title, 11.0, r.width() - 10.0);
                text.draw(
                    p,
                    &title,
                    r.x() + 5.0,
                    r.center().y + 4.0,
                    11.0,
                    Color::WHITE,
                );
                continue;
            }
            let title = text.fit(&block.occurrence.title, 12.0, r.width() - 12.0);
            text.draw(p, &title, r.x() + 6.0, r.y() + 16.0, 12.0, Color::WHITE);
            if bh >= 38.0 {
                let when = if r.width() < 140.0 {
                    block.occurrence.start.time.pretty12()
                } else {
                    format!(
                        "{} – {}",
                        block.occurrence.start.time.pretty12(),
                        block.occurrence.end.time.pretty12()
                    )
                };
                text.draw(
                    p,
                    &text.fit(&when, 11.0, r.width() - 12.0),
                    r.x() + 6.0,
                    r.y() + 32.0,
                    11.0,
                    Color::WHITE.with_alpha(215),
                );
            }
            if bh >= 56.0 && !block.occurrence.location.is_empty() {
                text.draw(
                    p,
                    &text.fit(&block.occurrence.location, 11.0, r.width() - 12.0),
                    r.x() + 6.0,
                    r.y() + 48.0,
                    11.0,
                    Color::WHITE.with_alpha(190),
                );
            }
        }
    }
}

fn draw_week(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let wv = week_view(&app.store, app.focus, app.week_start(), app.today);
    draw_timeline(app, text, p, l, &wv.days);
}

fn draw_day(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let dv = day_view(&app.store, app.focus, app.today);
    // Day view: timeline on the left 62%, agenda-style list right.
    let mut l2 = layout(l.main.right() + 20.0, l.main.bottom() + 20.0);
    l2.main = Rect::new(
        l.main.x(),
        l.main.y(),
        l.main.width() * 0.62,
        l.main.height(),
    );
    draw_timeline(app, text, p, &l2, std::slice::from_ref(&dv));

    let t = &app.theme;
    let side = Rect::new(
        l.main.x() + l.main.width() * 0.62 + 14.0,
        l.main.y() + 16.0,
        l.main.width() * 0.38 - 30.0,
        l.main.height() - 32.0,
    );
    text.draw(p, "SCHEDULE", side.x(), side.y() + 14.0, 11.5, t.text_faint);
    let mut y = side.y() + 30.0;
    let mut rows: Vec<&Occurrence> = dv.all_day.iter().collect();
    rows.extend(dv.blocks.iter().map(|b| &b.occurrence));
    if rows.is_empty() {
        text.draw(
            p,
            "Nothing scheduled",
            side.x(),
            y + 16.0,
            13.5,
            t.text_muted,
        );
        text.draw(
            p,
            "Use New event to add one.",
            side.x(),
            y + 38.0,
            12.5,
            t.text_faint,
        );
    }
    for occ in rows {
        if y + 52.0 > side.bottom() {
            break;
        }
        let color = app.calendar_color(&occ.calendar_id);
        p.rounded_rect(Rect::new(side.x(), y, 5.0, 44.0), 2.5, color);
        text.draw(
            p,
            &text.fit(&occ.title, 14.0, side.width() - 18.0),
            side.x() + 14.0,
            y + 16.0,
            14.0,
            t.text,
        );
        let when = if occ.all_day {
            "All day".to_string()
        } else {
            format!(
                "{} – {}",
                occ.start.time.pretty12(),
                occ.end.time.pretty12()
            )
        };
        let detail = if occ.location.is_empty() {
            when
        } else {
            format!("{when}  ·  {}", occ.location)
        };
        text.draw(
            p,
            &text.fit(&detail, 12.0, side.width() - 18.0),
            side.x() + 14.0,
            y + 36.0,
            12.0,
            t.text_muted,
        );
        y += 56.0;
    }
}

fn draw_agenda(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let main = l.main;
    let agenda = agenda_view(&app.store, app.focus, 30, app.today);
    let mut y = main.y() + 18.0;
    if agenda.is_empty() {
        text.draw(
            p,
            "Nothing in the next 30 days",
            main.x() + 24.0,
            y + 20.0,
            15.0,
            t.text_muted,
        );
        return;
    }
    for day in &agenda {
        if y + 40.0 > main.bottom() - 10.0 {
            break;
        }
        let label = if day.is_today {
            format!("Today · {}", day.date.pretty())
        } else {
            format!(
                "{} · {} {} {}",
                day.date.weekday().long(),
                day.date.day,
                &day.date.month_name()[..3],
                day.date.year
            )
        };
        if day.is_today {
            p.circle(Point::new(main.x() + 30.0, y + 8.0), 5.0, BRAND);
        }
        text.draw(
            p,
            &label,
            main.x() + 44.0,
            y + 14.0,
            14.5,
            if day.is_today { BRAND } else { t.text },
        );
        y += 26.0;
        for occ in &day.occurrences {
            if y + 40.0 > main.bottom() - 8.0 {
                break;
            }
            let row = Rect::new(main.x() + 44.0, y, main.width() - 68.0, 38.0);
            suite::list_row(
                p,
                row,
                &suite::palette(t.kind),
                row.contains(app.hover) && app.dialog.is_none(),
                false,
            );
            let color = app.calendar_color(&occ.calendar_id);
            p.rounded_rect(Rect::new(row.x(), row.y() + 5.0, 5.0, 28.0), 2.5, color);
            let when = if occ.all_day {
                "All day".to_string()
            } else {
                format!(
                    "{} – {}",
                    occ.start.time.pretty12(),
                    occ.end.time.pretty12()
                )
            };
            text.draw(
                p,
                &when,
                row.x() + 16.0,
                row.center().y + 5.0,
                12.5,
                t.text_muted,
            );
            text.draw(
                p,
                &text.fit(&occ.title, 14.0, row.width() * 0.48),
                row.x() + 168.0,
                row.center().y + 5.0,
                14.0,
                t.text,
            );
            if !occ.location.is_empty() {
                text.draw_right(
                    p,
                    &text.fit(&occ.location, 12.5, row.width() * 0.3),
                    row.right() - 12.0,
                    row.center().y + 5.0,
                    12.5,
                    t.text_faint,
                );
            }
            y += 42.0;
        }
        y += 12.0;
    }
}

fn draw_search_results(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    let hits = app.search_hits();
    let r = search_results_rect(l, hits.len());
    // Opaque overlay card (never glass) for readability.
    p.shadow(
        r,
        12.0,
        Point::new(0.0, 8.0),
        20.0,
        Color::BLACK.with_alpha(110),
    );
    p.rounded_rect(r, 12.0, t.dialog_surface());
    p.border(r, 12.0, 1.0, t.border);
    if hits.is_empty() {
        text.draw(
            p,
            "No matching events",
            r.x() + 16.0,
            r.y() + 28.0,
            13.0,
            t.text_muted,
        );
        return;
    }
    for (i, (_, label, _)) in hits.iter().enumerate() {
        let row = Rect::new(
            r.x() + 6.0,
            r.y() + 6.0 + i as f32 * 34.0,
            r.width() - 12.0,
            32.0,
        );
        suite::list_row(
            p,
            row,
            &suite::palette(t.kind),
            row.contains(app.hover),
            false,
        );
        text.draw(
            p,
            &text.fit(label, 13.0, row.width() - 20.0),
            row.x() + 10.0,
            row.center().y + 5.0,
            13.0,
            t.text,
        );
    }
}

// ---------- dialogs (opaque overlays, including in Glass) ----------
fn dialog_field_rects(r: Rect) -> Vec<Rect> {
    // Title input + 11 option rows (relative reminder + its
    // repeat pair, absolute reminder + its repeat pair, and
    // the convert row).
    (0..12)
        .map(|i| {
            Rect::new(
                r.x() + 24.0,
                r.y() + 78.0 + i as f32 * 44.0,
                r.width() - 48.0,
                36.0,
            )
        })
        .collect()
}
fn dialog_button_rects(r: Rect) -> (Rect, Rect) {
    // (cancel/close, primary)
    let y = r.bottom() - 58.0;
    (
        Rect::new(r.right() - 24.0 - 116.0 - 10.0 - 104.0, y, 104.0, 38.0),
        Rect::new(r.right() - 24.0 - 116.0, y, 116.0, 38.0),
    )
}

fn draw_dialog(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let t = &app.theme;
    // Scrim + opaque card. Glass applies to chrome only; dialog
    // content never lets the calendar bleed through.
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(120));
    let r = dialog_rect(w, h, app);
    p.shadow(
        r,
        16.0,
        Point::new(0.0, 14.0),
        30.0,
        Color::BLACK.with_alpha(140),
    );
    p.rounded_rect(r, 16.0, t.dialog_surface());
    p.border(r, 16.0, 1.0, t.border);
    let (cancel, primary) = dialog_button_rects(r);

    match &app.dialog {
        Some(Dialog::New(form)) => {
            text.draw(
                p,
                if form.editing_id.is_some() {
                    "Edit event"
                } else {
                    "New event"
                },
                r.x() + 24.0,
                r.y() + 40.0,
                20.0,
                t.text,
            );
            text.draw(
                p,
                if form.editing_id.is_some() {
                    "Editing the series; recurrence and attendees are kept."
                } else {
                    "Click a row to change it. Type title, repeats, or absolute time."
                },
                r.x() + 24.0,
                r.y() + 62.0,
                12.5,
                t.text_muted,
            );
            let fields = dialog_field_rects(r);
            let cal_name = app
                .store
                .calendars
                .get(form.calendar_idx % app.store.calendars.len().max(1))
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "(none)".into());
            let rows: Vec<(String, String)> = vec![
                (
                    "Title".into(),
                    if form.title.is_empty() {
                        "Untitled event".into()
                    } else {
                        form.title.clone()
                    },
                ),
                ("Date".into(), form.date.pretty()),
                (
                    "Starts".into(),
                    TimeOfDay::hm(form.start_hour, form.start_minute).pretty12(),
                ),
                (
                    "Duration".into(),
                    match form.duration_minutes {
                        30 => "30 minutes".into(),
                        60 => "1 hour".into(),
                        120 => "2 hours".into(),
                        m => format!("{m} minutes"),
                    },
                ),
                ("Calendar".into(), cal_name),
                (
                    "Reminder".into(),
                    form.reminder_minutes
                        .map(|m| Reminder::display(m).label())
                        .unwrap_or_else(|| "None".into()),
                ),
                (
                    "Repeat".into(),
                    if form.repeat_count.trim().is_empty() {
                        "Off".into()
                    } else {
                        match form.repeat_count.trim().parse::<u32>() {
                            Ok(1) => "1 more time".into(),
                            Ok(n) => format!("{n} more times"),
                            Err(_) => form.repeat_count.clone(),
                        }
                    },
                ),
                ("Repeat every".into(), {
                    let amount = form.repeat_interval_amount.trim();
                    if amount.is_empty() {
                        format!("— {}", form.repeat_interval_unit.label(2))
                    } else {
                        let n: i64 = amount.parse().unwrap_or(2);
                        format!("{amount} {}", form.repeat_interval_unit.label(n))
                    }
                }),
                (
                    "At (absolute)".into(),
                    if form.abs_at.trim().is_empty() {
                        "None - type YYYY-MM-DD HH:MM".into()
                    } else {
                        format!(
                            "{} {}",
                            form.abs_at.trim(),
                            absolute_zone_suffix(&form.abs_timezone)
                        )
                    },
                ),
                (
                    "At repeat".into(),
                    if form.abs_repeat_count.trim().is_empty() {
                        "Off".into()
                    } else {
                        match form.abs_repeat_count.trim().parse::<u32>() {
                            Ok(1) => "1 more time".into(),
                            Ok(n) => format!("{n} more times"),
                            Err(_) => form.abs_repeat_count.clone(),
                        }
                    },
                ),
                ("At repeat every".into(), {
                    let amount = form.abs_repeat_interval_amount.trim();
                    if amount.is_empty() {
                        format!("— {}", form.abs_repeat_interval_unit.label(2))
                    } else {
                        let n: i64 = amount.parse().unwrap_or(2);
                        format!("{amount} {}", form.abs_repeat_interval_unit.label(n))
                    }
                }),
                (
                    "Convert".into(),
                    match (
                        form.reminder_minutes.is_some(),
                        !form.abs_at.trim().is_empty(),
                    ) {
                        (true, true) => "Clear one reminder first".into(),
                        (true, false) => "Relative -> Absolute (fires once)".into(),
                        (false, true) => "Absolute -> Relative (each occurrence)".into(),
                        (false, false) => "Set a reminder first".into(),
                    },
                ),
            ];
            // Keyboard focus: title 0, repeat count 6, repeat
            // interval 7, absolute instant 8, absolute repeat
            // count 9, absolute interval 10.
            let focused_row = [0usize, 6, 7, 8, 9, 10][form.field.min(5)];
            for (i, ((label, value), fr)) in rows.iter().zip(&fields).enumerate() {
                p.rounded_rect(*fr, 9.0, t.dialog_card());
                p.border(
                    *fr,
                    9.0,
                    if i == focused_row { 1.6 } else { 1.0 },
                    if i == focused_row { BRAND } else { t.border },
                );
                text.draw(
                    p,
                    label,
                    fr.x() + 14.0,
                    fr.center().y + 5.0,
                    12.5,
                    t.text_muted,
                );
                let vx = fr.x() + 118.0;
                // Repeat rows dim when they cannot take effect
                // (no reminder, or repeat off for the interval);
                // they stay editable and the hint line explains.
                let dimmed = (i == 6 && form.reminder_minutes.is_none())
                    || (i == 7
                        && (form.reminder_minutes.is_none()
                            || form.repeat_count.trim().is_empty()))
                    || (i == 9 && form.abs_at.trim().is_empty())
                    || (i == 10
                        && (form.abs_at.trim().is_empty()
                            || form.abs_repeat_count.trim().is_empty()))
                    || (i == 11
                        && form.reminder_minutes.is_some() == !form.abs_at.trim().is_empty());
                let vcol = if (i == 0 && form.title.is_empty())
                    || (i == 6 && form.repeat_count.trim().is_empty())
                    || (i == 8 && form.abs_at.trim().is_empty())
                    || (i == 9 && form.abs_repeat_count.trim().is_empty())
                    || dimmed
                {
                    t.text_faint
                } else {
                    t.text
                };
                text.draw(
                    p,
                    &text.fit(value, 14.0, fr.right() - vx - 34.0),
                    vx,
                    fr.center().y + 5.0,
                    14.0,
                    vcol,
                );
                if i == 1 || i == 6 || i == 9 {
                    // Date / repeat counts: step down / up.
                    chevron(p, fr.right() - 42.0, fr.center().y, -1.0, t.text_faint);
                    chevron(p, fr.right() - 18.0, fr.center().y, 1.0, t.text_faint);
                } else if i > 0 && i != 8 {
                    // Others cycle; on Repeat every the chevron
                    // cycles the unit (minutes/hours/days/...).
                    // Row 8 is typed text, no chevron.
                    chevron(p, fr.right() - 18.0, fr.center().y, 1.0, t.text_faint);
                }
            }
            let (hint, hint_is_error) = repeat_hint(form);
            text.draw(
                p,
                &text.fit(&hint, 12.5, r.width() - 48.0),
                r.x() + 24.0,
                r.y() + 616.0,
                12.5,
                if hint_is_error {
                    t.danger
                } else {
                    t.text_muted
                },
            );
            button(app, text, p, cancel, "Cancel", false);
            button(
                app,
                text,
                p,
                primary,
                if form.editing_id.is_some() {
                    "Save changes"
                } else {
                    "Save event"
                },
                true,
            );
        }
        Some(Dialog::Detail {
            event_id,
            occurrence_start,
        }) => {
            let Some(event) = app.store.event(event_id) else {
                text.draw(
                    p,
                    "Event no longer exists",
                    r.x() + 24.0,
                    r.y() + 48.0,
                    16.0,
                    t.text,
                );
                button(app, text, p, primary, "Close", true);
                return;
            };
            let color = app.calendar_color(&event.calendar_id);
            p.rounded_rect(Rect::new(r.x() + 24.0, r.y() + 26.0, 6.0, 34.0), 3.0, color);
            text.draw(
                p,
                &text.fit(&event.title, 20.0, r.width() - 72.0),
                r.x() + 44.0,
                r.y() + 50.0,
                20.0,
                t.text,
            );
            let cal_name = app
                .store
                .calendar(&event.calendar_id)
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let end = occurrence_start.add_seconds(event.duration_seconds());
            let when = if event.all_day {
                format!("{} · All day", occurrence_start.date.pretty())
            } else {
                format!(
                    "{} · {} – {}",
                    occurrence_start.date.pretty(),
                    occurrence_start.time.pretty12(),
                    end.time.pretty12()
                )
            };
            let mut rows: Vec<(String, String)> = vec![
                ("When".into(), when),
                ("Calendar".into(), cal_name),
                ("Timezone".into(), event.timezone.label()),
            ];
            if !event.location.is_empty() {
                rows.push(("Location".into(), event.location.clone()));
            }
            if let Some(rule) = &event.recurrence {
                rows.push(("Repeats".into(), rule.describe()));
            }
            if !event.reminders.is_empty() {
                rows.push((
                    "Reminders".into(),
                    event
                        .reminders
                        .iter()
                        .map(|r| r.label())
                        .collect::<Vec<_>>()
                        .join(", "),
                ));
            }
            if !event.attendees.is_empty() {
                rows.push(("Attendees".into(), event.attendees.join(", ")));
            }
            if !event.description.is_empty() {
                rows.push(("Notes".into(), event.description.clone()));
            }
            let mut y = r.y() + 92.0;
            for (label, value) in &rows {
                if y + 22.0 > cancel.y() - 56.0 {
                    break;
                }
                text.draw(p, label, r.x() + 24.0, y, 12.5, t.text_muted);
                text.draw(
                    p,
                    &text.fit(value, 13.5, r.width() - 140.0),
                    r.x() + 116.0,
                    y,
                    13.5,
                    t.text,
                );
                y += 30.0;
            }
            let _ = (cancel, primary);
            for (rect, action, label) in
                detail_button_rects(r, event.recurrence.is_some(), !event.exdates.is_empty())
            {
                button(
                    app,
                    text,
                    p,
                    rect,
                    &label,
                    action == "close" || action == "edit",
                );
            }
        }
        Some(Dialog::CalDav(form)) => {
            text.draw(p, "CalDAV sync", r.x() + 28.0, r.y() + 44.0, 20.0, t.text);
            text.draw(
                p,
                "HTTPS only. Password is held for this session, never stored.",
                r.x() + 28.0,
                r.y() + 66.0,
                12.5,
                t.text_muted,
            );
            let (fields, buttons, conflict_btns) = caldav_rects(r);
            let cal_name = app
                .store
                .calendars
                .get(form.local_calendar_idx % app.store.calendars.len().max(1))
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "(none)".into());
            let rows: Vec<(&str, String, &str)> = vec![
                (
                    "Server",
                    form.server_url.clone(),
                    "https://dav.example.com/",
                ),
                ("Username", form.username.clone(), "you@example.com"),
                (
                    "Password",
                    "\u{2022}".repeat(form.password.chars().count()),
                    "App password (session only)",
                ),
                ("Local calendar", cal_name, ""),
            ];
            for (i, ((label, value, placeholder), fr)) in rows.iter().zip(&fields).enumerate() {
                text.draw(p, label, fr.x(), fr.y() - 8.0, 12.0, t.text_muted);
                p.rounded_rect(*fr, 9.0, t.dialog_card());
                p.border(
                    *fr,
                    9.0,
                    if form.field == i { 1.6 } else { 1.0 },
                    if form.field == i { BRAND } else { t.border },
                );
                if value.is_empty() {
                    text.draw(
                        p,
                        placeholder,
                        fr.x() + 14.0,
                        fr.center().y + 5.0,
                        13.5,
                        t.text_faint,
                    );
                } else {
                    text.draw(
                        p,
                        &text.fit(value, 13.5, fr.width() - 44.0),
                        fr.x() + 14.0,
                        fr.center().y + 5.0,
                        13.5,
                        t.text,
                    );
                }
                if i == 3 {
                    chevron(p, fr.right() - 18.0, fr.center().y, 1.0, t.text_faint);
                }
            }
            let state_line = if app.is_syncing() {
                "Syncing...".to_string()
            } else if app.incremental_sync() {
                format!("{} \u{b7} incremental sync on", app.sync_label())
            } else {
                app.sync_label()
            };
            text.draw(
                p,
                &text.fit(&state_line, 12.5, r.width() - 56.0),
                r.x() + 28.0,
                r.y() + 356.0,
                12.5,
                t.text_muted,
            );
            if let Some(conflict) = app.caldav_session.conflicts.first() {
                text.draw(
                    p,
                    &text.fit(
                        &format!("Conflict on {} - both sides changed. Choose:", conflict.uid),
                        12.5,
                        r.width() - 56.0,
                    ),
                    r.x() + 28.0,
                    r.y() + 384.0,
                    12.5,
                    t.danger,
                );
                for (rect, label) in
                    conflict_btns
                        .iter()
                        .zip(["Keep mine", "Keep server", "Keep both"])
                {
                    button(app, text, p, *rect, label, false);
                }
            } else {
                text.draw(
                    p,
                    "Discovery picks the first server calendar (name match preferred).",
                    r.x() + 28.0,
                    r.y() + 384.0,
                    12.0,
                    t.text_muted,
                );
                text.draw(
                    p,
                    "Conflicts are never overwritten silently; you choose here.",
                    r.x() + 28.0,
                    r.y() + 404.0,
                    12.0,
                    t.text_muted,
                );
            }
            if !app.status.is_empty() {
                text.draw(
                    p,
                    &text.fit(&app.status, 12.0, r.width() - 56.0),
                    r.x() + 28.0,
                    r.bottom() - 76.0,
                    12.0,
                    t.text_muted,
                );
            }
            button(app, text, p, buttons[0], "Cancel", false);
            button(app, text, p, buttons[1], "Save", false);
            button(
                app,
                text,
                p,
                buttons[2],
                if app.is_syncing() {
                    "Syncing..."
                } else {
                    "Sync now"
                },
                true,
            );
        }
        None => {}
    }
}

// ---------- interaction ----------
fn click(app: &mut App, x: f32, y: f32, w: f32, h: f32) {
    let pt = Point::new(x, y);
    let l = layout(w, h);

    if app.is_syncing() {
        // Store swap on completion must not lose edits.
        for (i, kind) in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass]
            .iter()
            .enumerate()
        {
            if l.theme_btns[i].contains(pt) {
                app.theme = theme_from(match kind {
                    ThemeKind::Light => ThemeChoice::Light,
                    ThemeKind::Dark => ThemeChoice::Dark,
                    ThemeKind::Glass => ThemeChoice::Glass,
                });
                return;
            }
        }
        app.status = "CalDAV syncing...".into();
        return;
    }
    if app.dialog.is_some() {
        click_dialog(app, pt, w, h);
        return;
    }
    if !app.due_reminders.is_empty() {
        let (_card, snooze, dismiss) = reminder_banner_rects(w);
        if snooze.contains(pt) {
            app.act_on_due_reminder(true);
            return;
        }
        if dismiss.contains(pt) {
            app.act_on_due_reminder(false);
            return;
        }
    }
    // Search results first (they overlay the toolbar/sidebar).
    if !app.query.is_empty() {
        let hits = app.search_hits();
        let r = search_results_rect(&l, hits.len());
        if r.contains(pt) {
            let idx = ((y - r.y() - 6.0) / 34.0).floor() as usize;
            if let Some((_, _, next)) = hits.get(idx) {
                if let Some(start) = next {
                    app.focus = start.date;
                    app.view = ViewKind::Day;
                    app.status = format!("Jumped to {}", start.date.pretty());
                }
                app.query.clear();
            }
            return;
        }
    }
    for (i, kind) in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass]
        .iter()
        .enumerate()
    {
        if l.theme_btns[i].contains(pt) {
            app.theme = match kind {
                ThemeKind::Light => suite::theme_for(ThemeKind::Light),
                ThemeKind::Dark => suite::theme_for(ThemeKind::Dark),
                ThemeKind::Glass => suite::theme_for(ThemeKind::Glass),
            };
            return;
        }
    }
    for (i, view) in ViewKind::ALL.iter().enumerate() {
        if l.view_btns[i].contains(pt) {
            app.view = *view;
            return;
        }
    }
    if l.today_btn.contains(pt) {
        app.focus = app.today;
        return;
    }
    if l.prev_btn.contains(pt) {
        app.step_period(-1);
        return;
    }
    if l.next_btn.contains(pt) {
        app.step_period(1);
        return;
    }
    if l.new_btn.contains(pt) {
        app.open_new_event();
        return;
    }
    // Sidebar: mini month + calendar toggles.
    let geom = sidebar_geom(l.sidebar, app.store.calendars.len());
    if geom.mini_grid.contains(pt) {
        let col = ((x - geom.mini_grid.x()) / (geom.mini_grid.width() / 7.0)).floor() as i64;
        let row = ((y - geom.mini_grid.y()) / (geom.mini_grid.height() / 6.0)).floor() as i64;
        let first = app.focus.first_of_month().start_of_week(app.week_start());
        app.focus = first.add_days(row * 7 + col);
        return;
    }
    for i in 0..app.store.calendars.len() {
        if cal_row_rect(l.sidebar, &geom, i).contains(pt) {
            let cal = &mut app.store.calendars[i];
            cal.visible = !cal.visible;
            app.status = format!(
                "{} {}",
                cal.name,
                if cal.visible { "shown" } else { "hidden" }
            );
            app.persist();
            return;
        }
    }
    if week_toggle_rect(l.sidebar).contains(pt) {
        app.meta.week_start = if app.meta.week_start == Weekday::Mon {
            Weekday::Sun
        } else {
            Weekday::Mon
        };
        app.status = format!("Week starts on {}", app.meta.week_start.long());
        app.persist();
        return;
    }
    if sync_card_rect(l.sidebar).contains(pt) {
        app.open_caldav();
        return;
    }
    // Main area per view.
    if !l.main.contains(pt) {
        return;
    }
    match app.view {
        ViewKind::Month => click_month(app, pt, &l),
        ViewKind::Week => {
            let wv = week_view(&app.store, app.focus, app.week_start(), app.today);
            click_timeline(app, pt, &l, &wv.days);
        }
        ViewKind::Day => {
            let dv = day_view(&app.store, app.focus, app.today);
            let mut l2 = layout(w, h);
            l2.main = Rect::new(
                l.main.x(),
                l.main.y(),
                l.main.width() * 0.62,
                l.main.height(),
            );
            if pt.x < l2.main.right() {
                click_timeline(app, pt, &l2, std::slice::from_ref(&dv));
            } else {
                // Schedule list rows.
                let side_y = l.main.y() + 16.0 + 30.0;
                let idx = ((y - side_y) / 56.0).floor();
                let mut rows: Vec<&Occurrence> = dv.all_day.iter().collect();
                rows.extend(dv.blocks.iter().map(|b| &b.occurrence));
                if idx >= 0.0 {
                    if let Some(occ) = rows.get(idx as usize) {
                        app.dialog = Some(Dialog::Detail {
                            event_id: occ.event_id.clone(),
                            occurrence_start: occ.start,
                        });
                    }
                }
            }
        }
        ViewKind::Agenda => click_agenda(app, pt, &l),
    }
}

fn click_month(app: &mut App, pt: Point, l: &Layout) {
    let grid = month_grid_rect(l.main);
    if !grid.contains(pt) {
        return;
    }
    let cell_w = grid.width() / 7.0;
    let cell_h = grid.height() / 6.0;
    let col = ((pt.x - grid.x()) / cell_w).floor() as usize;
    let row = ((pt.y - grid.y()) / cell_h).floor() as usize;
    let mv = month_view(
        &app.store,
        app.focus.year,
        app.focus.month,
        app.week_start(),
        app.today,
        app.focus,
    );
    let Some(cell) = mv.weeks.get(row).and_then(|r| r.get(col)) else {
        return;
    };
    let cell_rect = Rect::new(
        grid.x() + cell_w * col as f32,
        grid.y() + cell_h * row as f32,
        cell_w,
        cell_h,
    );
    // Chip hit?
    let max_chips = (((cell_h - 34.0) / 21.0).floor() as usize).clamp(1, 4);
    let (shown, _) = cell.visible_chips(max_chips);
    for (i, occ) in shown.iter().enumerate() {
        let cr = Rect::new(
            cell_rect.x() + 5.0,
            cell_rect.y() + 30.0 + i as f32 * 21.0,
            cell_rect.width() - 10.0,
            18.0,
        );
        if cr.contains(pt) {
            app.focus = cell.date;
            app.dialog = Some(Dialog::Detail {
                event_id: occ.event_id.clone(),
                occurrence_start: occ.start,
            });
            return;
        }
    }
    app.focus = cell.date;
}

fn click_timeline(app: &mut App, pt: Point, l: &Layout, days: &[DayColumn]) {
    let main = l.main;
    let gutter = 58.0;
    let area = Rect::new(
        main.x() + 10.0,
        main.y() + 10.0,
        main.width() - 20.0,
        main.height() - 20.0,
    );
    let col_w = (area.width() - gutter) / days.len() as f32;
    let grid_y = area.y() + 46.0 + 30.0;
    let hour_h = (area.bottom() - grid_y) / (DAY_END_HOUR - DAY_START_HOUR) as f32;
    let y_for = |minute: i64| grid_y + ((minute - DAY_START_HOUR * 60) as f32 / 60.0) * hour_h;
    for (i, day) in days.iter().enumerate() {
        let x0 = area.x() + gutter + col_w * i as f32;
        if pt.x < x0 || pt.x >= x0 + col_w {
            continue;
        }
        for occ in day.all_day.iter().take(1) {
            let cr = Rect::new(x0 + 4.0, area.y() + 50.0, col_w - 8.0, 19.0);
            if cr.contains(pt) {
                app.focus = day.date;
                app.dialog = Some(Dialog::Detail {
                    event_id: occ.event_id.clone(),
                    occurrence_start: occ.start,
                });
                return;
            }
        }
        for block in &day.blocks {
            let bw = (col_w - 8.0) / block.columns as f32;
            let bx = x0 + 4.0 + bw * block.column as f32;
            let by = y_for(block.start_minute.max(DAY_START_HOUR * 60));
            let bh = (y_for(block.end_minute.min(DAY_END_HOUR * 60)) - by).max(18.0);
            if Rect::new(bx, by + 1.0, bw - 3.0, bh - 2.0).contains(pt) {
                app.focus = day.date;
                app.dialog = Some(Dialog::Detail {
                    event_id: block.occurrence.event_id.clone(),
                    occurrence_start: block.occurrence.start,
                });
                return;
            }
        }
        app.focus = day.date;
        return;
    }
}

fn click_agenda(app: &mut App, pt: Point, l: &Layout) {
    let main = l.main;
    let agenda = agenda_view(&app.store, app.focus, 30, app.today);
    let mut y = main.y() + 18.0;
    for day in &agenda {
        if y + 40.0 > main.bottom() - 10.0 {
            break;
        }
        y += 26.0;
        for occ in &day.occurrences {
            if y + 40.0 > main.bottom() - 8.0 {
                break;
            }
            let row = Rect::new(main.x() + 44.0, y, main.width() - 68.0, 38.0);
            if row.contains(pt) {
                app.focus = day.date;
                app.dialog = Some(Dialog::Detail {
                    event_id: occ.event_id.clone(),
                    occurrence_start: occ.start,
                });
                return;
            }
            y += 42.0;
        }
        y += 12.0;
    }
}

fn click_dialog(app: &mut App, pt: Point, w: f32, h: f32) {
    let r = dialog_rect(w, h, app);
    let (cancel, primary) = dialog_button_rects(r);
    match &mut app.dialog {
        Some(Dialog::New(form)) => {
            if primary.contains(pt) {
                app.save_new_event();
                return;
            }
            if cancel.contains(pt) || !r.contains(pt) {
                app.dialog = None;
                return;
            }
            let fields = dialog_field_rects(r);
            for (i, fr) in fields.iter().enumerate() {
                if !fr.contains(pt) {
                    continue;
                }
                match i {
                    0 => form.field = 0,
                    1 => {
                        form.field = 0;
                        // Date: left chevron = previous day, else next.
                        if pt.x > fr.right() - 54.0 && pt.x < fr.right() - 30.0 {
                            form.date = form.date.add_days(-1);
                        } else {
                            form.date = form.date.add_days(1);
                        }
                    }
                    2 => {
                        form.field = 0;
                        // Cycle start in 15-minute steps.
                        let total = (form.start_hour * 60 + form.start_minute + 15) % (24 * 60);
                        form.start_hour = total / 60;
                        form.start_minute = total % 60;
                    }
                    3 => {
                        form.field = 0;
                        form.duration_minutes = match form.duration_minutes {
                            30 => 60,
                            60 => 120,
                            _ => 30,
                        }
                    }
                    4 => {
                        form.field = 0;
                        let n = app.store.calendars.len().max(1);
                        form.calendar_idx = (form.calendar_idx + 1) % n;
                    }
                    5 => {
                        form.field = 0;
                        form.reminder_minutes = match form.reminder_minutes {
                            None => Some(10),
                            Some(10) => Some(15),
                            Some(15) => Some(30),
                            Some(30) => Some(60),
                            Some(60) => Some(1440),
                            _ => None,
                        }
                    }
                    6 => {
                        // Repeat count: chevrons step (blank =
                        // Off, stepping down past 0 clears),
                        // clicking the value focuses typing.
                        form.field = 1;
                        let current: Option<u32> = form.repeat_count.trim().parse().ok();
                        if pt.x > fr.right() - 30.0 {
                            let next = current.unwrap_or(0).saturating_add(1);
                            form.repeat_count = next.min(MAX_REMINDER_REPEATS).to_string();
                        } else if pt.x > fr.right() - 54.0 {
                            form.repeat_count = match current {
                                None | Some(0) => String::new(),
                                Some(n) => (n - 1).to_string(),
                            };
                        }
                    }
                    7 => {
                        // Repeat interval: chevron cycles the
                        // unit, clicking the value focuses the
                        // amount for typing.
                        form.field = 2;
                        if pt.x > fr.right() - 30.0 {
                            form.repeat_interval_unit = form.repeat_interval_unit.next();
                        }
                    }
                    8 => {
                        // Absolute instant: typed wall time in
                        // the preserved zone; blank clears it.
                        form.field = 3;
                    }
                    9 => {
                        form.field = 4;
                        let current: Option<u32> = form.abs_repeat_count.trim().parse().ok();
                        if pt.x > fr.right() - 30.0 {
                            let next = current.unwrap_or(0).saturating_add(1);
                            form.abs_repeat_count = next.min(MAX_REMINDER_REPEATS).to_string();
                        } else if pt.x > fr.right() - 54.0 {
                            form.abs_repeat_count = match current {
                                None | Some(0) => String::new(),
                                Some(n) => (n - 1).to_string(),
                            };
                        }
                    }
                    10 => {
                        form.field = 5;
                        if pt.x > fr.right() - 30.0 {
                            form.abs_repeat_interval_unit = form.abs_repeat_interval_unit.next();
                        }
                    }
                    11 => {
                        // Convert relative <-> absolute; the
                        // outcome (or why it is not model-clean)
                        // lands in the hint line.
                        form.convert_note = match convert_form_reminder(form) {
                            Ok(note) | Err(note) => note,
                        };
                    }
                    _ => {}
                }
                return;
            }
        }
        Some(Dialog::Detail {
            event_id,
            occurrence_start,
        }) => {
            let id = event_id.clone();
            let start = *occurrence_start;
            let (recurring, has_excluded) = app
                .store
                .event(&id)
                .map(|e| (e.recurrence.is_some(), !e.exdates.is_empty()))
                .unwrap_or((false, false));
            let _ = (cancel, primary);
            for (rect, action, _label) in detail_button_rects(r, recurring, has_excluded) {
                if !rect.contains(pt) {
                    continue;
                }
                match action {
                    "close" => app.dialog = None,
                    "edit" => app.open_edit_event(&id),
                    "delete" => {
                        if app.store.remove_event(&id) {
                            app.reminder_engine.dismiss_event(&id);
                            app.status = "Event series deleted".into();
                            app.persist();
                        }
                        app.dialog = None;
                    }
                    "cancel-occ" => app.cancel_occurrence_action(&id, start),
                    "detach" => app.detach_occurrence_action(&id, start),
                    "restore" => app.restore_excluded_action(&id),
                    _ => {}
                }
                return;
            }
            if !r.contains(pt) {
                app.dialog = None;
            }
        }
        Some(Dialog::CalDav(form)) => {
            let (fields, buttons, conflict_btns) = caldav_rects(r);
            for (i, fr) in fields.iter().enumerate() {
                if fr.contains(pt) {
                    if i == 3 {
                        let n = app.store.calendars.len().max(1);
                        form.local_calendar_idx = (form.local_calendar_idx + 1) % n;
                    } else {
                        form.field = i;
                    }
                    return;
                }
            }
            if !app.caldav_session.conflicts.is_empty() {
                for (i, rect) in conflict_btns.iter().enumerate() {
                    if rect.contains(pt) {
                        let choice = [
                            ConflictChoice::KeepLocal,
                            ConflictChoice::KeepRemote,
                            ConflictChoice::KeepBoth,
                        ][i];
                        app.resolve_first_conflict(choice);
                        return;
                    }
                }
            }
            if buttons[0].contains(pt) || !r.contains(pt) {
                app.dialog = None;
            } else if buttons[1].contains(pt) {
                if app.save_caldav_form() {
                    app.dialog = None;
                }
            } else if buttons[2].contains(pt) {
                if app.save_caldav_form() {
                    app.dialog = None;
                    app.start_caldav_sync();
                }
            }
        }
        None => {}
    }
}

// ---------- CLI ----------
const HELP: &str = "\
Crabby Calendar — month/week/day/agenda calendar on the Crabby UI engine

USAGE:
  crabby-calendar [--theme light|dark|glass] [--view month|week|day|agenda]
                  [--date YYYY-MM-DD] [--ics file.ics] [--store store.crabby]
                  [--demo] [--week-start mon|sun]
  crabby-calendar --render out.png     headless screenshot, then exit
  crabby-calendar --once               print the next 14 days, then exit
  crabby-calendar --export-ics out.ics export calendars to ICS, then exit

By default the app opens your persistent local store
(CRABBY_CAL_DATA_DIR or the per-OS app data dir) and autosaves
every change; a first run creates it with one Personal
calendar. --demo opens clearly-labelled sample data instead
(--render also uses demo data unless --store/--ics is given,
so screenshots never show your events). With --ics alone it
imports that calendar in memory; with --ics and --store (or
the default store via --store) the import merges into the
store, de-duplicated by UID, and persists. CalDAV sync is
configured in the window (Sync card); the password is held
for the session only, or read from CRABBY_CALDAV_PASSWORD.
Multiple calendars export as out-<calendar-id>.ics files.
Env: CRABBY_CAL_THEME, CRABBY_CAL_RENDER, CRABBY_CAL_VIEW.
Keys: arrows move the selected day, PgUp/PgDn change period,
Home = today, type to search, Ctrl+N = new event, Esc closes.
";

struct Args {
    theme: Option<ThemeChoice>,
    view: Option<ViewKind>,
    date: Option<Date>,
    ics: Option<String>,
    store: Option<String>,
    demo: bool,
    week_start: Option<Weekday>,
    render: Option<String>,
    export_ics: Option<String>,
    once: bool,
    help: bool,
    dialog: Option<String>,
    search: Option<String>,
}

fn parse_theme(s: &str) -> Option<ThemeChoice> {
    match s.to_ascii_lowercase().as_str() {
        "light" => Some(ThemeChoice::Light),
        "dark" => Some(ThemeChoice::Dark),
        "glass" => Some(ThemeChoice::Glass),
        _ => None,
    }
}
fn parse_view(s: &str) -> Option<ViewKind> {
    match s.to_ascii_lowercase().as_str() {
        "month" => Some(ViewKind::Month),
        "week" => Some(ViewKind::Week),
        "day" => Some(ViewKind::Day),
        "agenda" => Some(ViewKind::Agenda),
        _ => None,
    }
}
fn parse_date(s: &str) -> Option<Date> {
    let mut it = s.split('-');
    Date::new(
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    )
}

fn parse_args<I: Iterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut out = Args {
        theme: None,
        view: None,
        date: None,
        ics: None,
        store: None,
        demo: false,
        week_start: None,
        render: None,
        export_ics: None,
        once: false,
        help: false,
        dialog: None,
        search: None,
    };
    let mut it = args.peekable();
    while let Some(arg) = it.next() {
        let mut value = |name: &str, inline: Option<String>| -> Result<String, String> {
            match inline {
                Some(v) => Ok(v),
                None => it.next().ok_or_else(|| format!("{name} needs a value")),
            }
        };
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        match flag.as_str() {
            "--help" | "-h" => out.help = true,
            "--once" => out.once = true,
            "--theme" => {
                let v = value("--theme", inline)?;
                out.theme = Some(parse_theme(&v).ok_or_else(|| format!("unknown theme {v:?}"))?);
            }
            "--view" => {
                let v = value("--view", inline)?;
                out.view = Some(parse_view(&v).ok_or_else(|| format!("unknown view {v:?}"))?);
            }
            "--date" => {
                let v = value("--date", inline)?;
                out.date = Some(
                    parse_date(&v).ok_or_else(|| format!("bad date {v:?} (want YYYY-MM-DD)"))?,
                );
            }
            "--ics" => out.ics = Some(value("--ics", inline)?),
            "--store" => out.store = Some(value("--store", inline)?),
            "--demo" => out.demo = true,
            "--week-start" => {
                let v = value("--week-start", inline)?;
                out.week_start = Some(match v.to_ascii_lowercase().as_str() {
                    "mon" | "monday" => Weekday::Mon,
                    "sun" | "sunday" => Weekday::Sun,
                    _ => return Err(format!("unknown week start {v:?} (want mon|sun)")),
                });
            }
            // Screenshot-QA helpers: open a dialog / prefill search.
            "--dialog" => out.dialog = Some(value("--dialog", inline)?),
            "--search" => out.search = Some(value("--search", inline)?),
            "--render" => out.render = Some(value("--render", inline)?),
            "--export-ics" => out.export_ics = Some(value("--export-ics", inline)?),
            other => return Err(format!("unknown argument {other:?} (see --help)")),
        }
    }
    Ok(out)
}

fn theme_from(choice: ThemeChoice) -> Theme {
    match choice {
        ThemeChoice::Light => suite::theme_for(ThemeKind::Light),
        ThemeChoice::Dark => suite::theme_for(ThemeKind::Dark),
        ThemeChoice::Glass => suite::theme_for(ThemeKind::Glass),
    }
}

fn build_app(args: &Args) -> Result<App, String> {
    let today = args.date.unwrap_or_else(today_utc);
    // --render is deterministic demo data unless the caller
    // explicitly names a store/import, so screenshots never
    // show the user's real events.
    let render_demo = args.render.is_some() && args.store.is_none() && args.ics.is_none();
    let use_demo = args.demo || render_demo;
    if use_demo && (args.store.is_some() || args.ics.is_some()) {
        return Err("--demo cannot combine with --store/--ics".into());
    }
    let store_path: Option<std::path::PathBuf> = if use_demo {
        None
    } else if let Some(path) = &args.store {
        Some(std::path::PathBuf::from(path))
    } else if args.ics.is_some() {
        None // ICS-only session stays in memory, labelled below.
    } else {
        Some(default_store_path())
    };

    let (mut store, mut meta, demo, mut status) = if use_demo {
        (demo_store(today), StoreMeta::default(), true, String::new())
    } else if let Some(path) = &store_path {
        if path.exists() {
            let (store, meta) = load_store_with_meta(path)
                .map_err(|e| format!("cannot load store {}: {e}", path.display()))?;
            let n = store.events.len();
            (
                store,
                meta,
                false,
                format!("Loaded {n} events from {}", path.display()),
            )
        } else {
            let mut store = CalendarStore::new();
            store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
            save_store_with_meta(&store, &StoreMeta::default(), path)
                .map_err(|e| format!("cannot create store {}: {e}", path.display()))?;
            (
                store,
                StoreMeta::default(),
                false,
                format!(
                    "New calendar store at {} - click New event to start",
                    path.display()
                ),
            )
        }
    } else {
        (
            CalendarStore::new(),
            StoreMeta::default(),
            false,
            String::new(),
        )
    };

    if let Some(path) = &args.ics {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        let imp = parse_ics(&text, "imported", "Imported", "#2563EB")
            .map_err(|e| format!("{path}: {e}"))?;
        if store_path.is_some() {
            let report = merge_import(&mut store, imp);
            for warning in &report.warnings {
                eprintln!("crabby-calendar: {warning}");
            }
            status = format!(
                "Imported into store: {} added, {} updated{}",
                report.added,
                report.updated,
                if report.warnings.is_empty() {
                    String::new()
                } else {
                    format!("; {}", report.warnings.join("; "))
                }
            );
            if let Some(path) = &store_path {
                save_store_with_meta(&store, &meta, path)
                    .map_err(|e| format!("cannot save store {}: {e}", path.display()))?;
            }
        } else {
            for warning in &imp.warnings {
                eprintln!("crabby-calendar: {warning}");
            }
            let name = imp.calendar.name.clone();
            let n = imp.events.len();
            store.add_calendar(imp.calendar);
            for event in imp.events {
                store.add_event(event);
            }
            status = format!(
                "Imported {n} events from {name} (in memory only - add --store to keep them)"
            );
        }
    }

    if let Some(week_start) = args.week_start {
        meta.week_start = week_start;
    }
    let reminder_engine = if meta.reminder_state.is_empty() {
        ReminderEngine::new()
    } else {
        ReminderEngine::deserialize(&meta.reminder_state).unwrap_or_default()
    };
    let caldav_session = meta
        .caldav
        .as_ref()
        .filter(|c| !c.sync_session.is_empty())
        .and_then(|c| SyncSession::deserialize(&c.sync_session).ok())
        .unwrap_or_default();
    let caldav_password = std::env::var("CRABBY_CALDAV_PASSWORD").unwrap_or_default();

    let choice = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_CAL_THEME")
                .ok()
                .and_then(|v| parse_theme(&v))
        })
        .unwrap_or(ThemeChoice::Light);
    let view = args
        .view
        .or_else(|| {
            std::env::var("CRABBY_CAL_VIEW")
                .ok()
                .and_then(|v| parse_view(&v))
        })
        .unwrap_or(ViewKind::Month);
    let next_id = store
        .events
        .iter()
        .filter_map(|e| {
            e.id.strip_prefix("crabby-")?
                .split('@')
                .next()?
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(1000)
        .max(1000);
    let mut app = App {
        theme: theme_from(choice),
        store,
        view,
        focus: today,
        today,
        query: String::new(),
        hover: Point::new(-100.0, -100.0),
        dialog: None,
        status,
        demo,
        next_id,
        store_path,
        meta,
        reminder_engine,
        due_reminders: Vec::new(),
        caldav_session,
        caldav_password,
        sync_rx: None,
    };
    if let Some(q) = &args.search {
        app.query = q.clone();
    }
    match args.dialog.as_deref() {
        Some("new") => app.open_new_event(),
        Some("caldav") => app.open_caldav(),
        Some("reminder") => {
            // Screenshot QA: surface the next upcoming reminder.
            let from = DateTime::midnight(app.focus);
            if let Some(due) = app
                .store
                .reminders_between(from, from.add_days(7))
                .into_iter()
                .next()
            {
                app.due_reminders = vec![due];
            }
        }
        Some("repeat") => {
            // Screenshot QA: edit form with a populated VALARM
            // REPEAT/DURATION schedule (2 more times, 5 minutes
            // apart) on the first timed event of the focus day.
            let from = DateTime::midnight(app.focus);
            if let Some(occ) = app
                .store
                .occurrences_between(from, from.add_days(1))
                .into_iter()
                .find(|o| !o.all_day)
            {
                app.open_edit_event(&occ.event_id);
                if let Some(Dialog::New(form)) = &mut app.dialog {
                    if form.repeat_count.trim().is_empty() {
                        form.reminder_minutes = Some(15);
                        form.repeat_count = "2".into();
                        form.repeat_interval_amount = "5".into();
                        form.repeat_interval_unit = RepeatUnit::Minutes;
                    }
                    form.field = 1;
                }
            }
        }
        Some("absolute") => {
            // Screenshot QA: edit form for an event carrying an
            // absolute (single-instant) reminder with a repeat
            // schedule, in UTC form. The first timed demo event
            // of the focus day (in a UTC-05:00 fixed zone) gains
            // an alarm 30 minutes before its start in UTC,
            // repeating twice more
            // every 5 minutes; Upcoming Reminders shows the
            // firings behind the dialog.
            let from = DateTime::midnight(app.focus);
            if let Some(occ) = app
                .store
                .occurrences_between(from, from.add_days(1))
                .into_iter()
                .find(|o| !o.all_day)
            {
                if let Some(event) = app.store.events.iter_mut().find(|e| e.id == occ.event_id) {
                    let at = occ.start.add_minutes(5 * 60 - 30);
                    event
                        .reminders
                        .push(Reminder::display_at(at, TimeZone::utc()).with_repeat(2, 300));
                }
                app.open_edit_event(&occ.event_id);
                if let Some(Dialog::New(form)) = &mut app.dialog {
                    form.field = 3;
                }
            }
        }
        Some("detail") | Some("edit") => {
            let from = DateTime::midnight(app.focus);
            if let Some(occ) = app
                .store
                .occurrences_between(from, from.add_days(1))
                .into_iter()
                .find(|o| !o.all_day)
            {
                if args.dialog.as_deref() == Some("edit") {
                    app.open_edit_event(&occ.event_id);
                } else {
                    app.dialog = Some(Dialog::Detail {
                        event_id: occ.event_id,
                        occurrence_start: occ.start,
                    });
                }
            }
        }
        Some(other) => {
            return Err(format!(
                "unknown --dialog {other:?} (want new|detail|edit|repeat|absolute|caldav|reminder)"
            ))
        }
        None => {}
    }
    Ok(app)
}

fn print_once(app: &App) {
    println!(
        "Crabby Calendar — {}{}",
        app.period_title(),
        if app.demo { " (demo data)" } else { "" }
    );
    for day in agenda_view(&app.store, app.focus, 14, app.today) {
        println!(
            "\n{} {} {} {}",
            day.date.weekday().long(),
            day.date.day,
            &day.date.month_name()[..3],
            day.date.year
        );
        for occ in &day.occurrences {
            let when = if occ.all_day {
                "All day".to_string()
            } else {
                format!("{} – {}", occ.start.time.hhmm(), occ.end.time.hhmm())
            };
            let loc = if occ.location.is_empty() {
                String::new()
            } else {
                format!("  @ {}", occ.location)
            };
            println!("  {when:<15} {}{loc}", occ.title);
        }
    }
    let from = DateTime::midnight(app.focus);
    let due = app.store.reminders_between(from, from.add_days(7));
    if !due.is_empty() {
        println!("\nReminders (next 7 days):");
        for r in &due {
            println!(
                "  {} {}  {} ({})",
                r.trigger.date.iso(),
                r.trigger.time.hhmm(),
                r.title,
                r.label()
            );
        }
    }
}

fn export_ics(app: &App, path: &str) -> Result<(), String> {
    let stamp = now_utc();
    if app.store.calendars.len() == 1 {
        let cal = &app.store.calendars[0];
        std::fs::write(path, write_ics(cal, &app.store.events, stamp))
            .map_err(|e| format!("cannot write {path}: {e}"))?;
        println!("exported {} to {path}", cal.name);
        return Ok(());
    }
    let (stem, ext) = match path.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (path.to_string(), ".ics".to_string()),
    };
    for cal in &app.store.calendars {
        let file = format!("{stem}-{}{ext}", cal.id);
        std::fs::write(&file, write_ics(cal, &app.store.events, stamp))
            .map_err(|e| format!("cannot write {file}: {e}"))?;
        println!("exported {} to {file}", cal.name);
    }
    Ok(())
}

fn render_png(app: &App, text: &Text, path: &str) {
    let (w, h) = (1280u32, 800u32);
    let mut fb = Framebuffer::new(w, h);
    draw(app, text, &mut fb, w as f32, h as f32, 1.0);
    let png = encode_png_argb(fb.pixels(), w, h);
    std::fs::write(path, png).expect("write screenshot png");
    println!("rendered {path} ({w}x{h})");
}

fn main() {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-calendar: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    let mut app = match build_app(&args) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("crabby-calendar: {e}");
            std::process::exit(1);
        }
    };
    if args.once {
        print_once(&app);
        return;
    }
    if let Some(path) = &args.export_ics {
        if let Err(e) = export_ics(&app, path) {
            eprintln!("crabby-calendar: {e}");
            std::process::exit(1);
        }
        return;
    }
    let text = Text::load();
    if let Some(path) = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_CAL_RENDER").ok())
    {
        render_png(&app, &text, &path);
        return;
    }

    let config = WindowConfig {
        title: "Crabby Calendar".into(),
        width: 1280,
        height: 800,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-calendar: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    loop {
        let mut dirty = app.poll_caldav_sync() || app.poll_reminders() || app.is_syncing();
        let event = window.next_event(Duration::from_millis(250));
        if event.is_some() {
            dirty = true;
        }
        match event {
            Some(WindowEvent::Close) => break,
            Some(WindowEvent::Resize { width, height }) => {
                w = width;
                h = height;
            }
            Some(WindowEvent::MouseMove { x, y, .. }) => app.hover = Point::new(x as f32, y as f32),
            Some(WindowEvent::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => click(&mut app, x as f32, y as f32, w as f32, h as f32),
            Some(WindowEvent::Wheel { delta_y, .. }) => {
                if app.dialog.is_none() {
                    app.step_period(if delta_y > 0.0 { 1 } else { -1 });
                }
            }
            Some(WindowEvent::Text(s)) => match &mut app.dialog {
                Some(Dialog::New(form)) => match form.field {
                    // Repeat count / interval amount: digits
                    // only, length-capped; range validation is
                    // live in the dialog hint and enforced on
                    // save against the core caps.
                    1 => {
                        for c in s.chars().filter(|c| c.is_ascii_digit()) {
                            if form.repeat_count.len() < 4 {
                                form.repeat_count.push(c);
                            }
                        }
                    }
                    2 => {
                        for c in s.chars().filter(|c| c.is_ascii_digit()) {
                            if form.repeat_interval_amount.len() < 7 {
                                form.repeat_interval_amount.push(c);
                            }
                        }
                    }
                    3 => {
                        // Absolute instant: digits and the
                        // date/time separators only.
                        for c in s
                            .chars()
                            .filter(|c| c.is_ascii_digit() || matches!(c, '-' | ' ' | ':'))
                        {
                            if form.abs_at.len() < 19 {
                                form.abs_at.push(c);
                            }
                        }
                        form.convert_note.clear();
                    }
                    4 => {
                        for c in s.chars().filter(|c| c.is_ascii_digit()) {
                            if form.abs_repeat_count.len() < 4 {
                                form.abs_repeat_count.push(c);
                            }
                        }
                    }
                    5 => {
                        for c in s.chars().filter(|c| c.is_ascii_digit()) {
                            if form.abs_repeat_interval_amount.len() < 7 {
                                form.abs_repeat_interval_amount.push(c);
                            }
                        }
                    }
                    _ => form.title.push_str(&s),
                },
                Some(Dialog::Detail { .. }) => {}
                Some(Dialog::CalDav(form)) => {
                    let filtered: String = s.chars().filter(|c| !c.is_control()).collect();
                    match form.field {
                        0 => form.server_url.push_str(&filtered),
                        1 => form.username.push_str(&filtered),
                        _ => form.password.push_str(&filtered),
                    }
                }
                None => app.query.push_str(&s),
            },
            Some(WindowEvent::Key {
                key,
                pressed: true,
                modifiers,
            }) => match key {
                Key::Escape => {
                    if app.dialog.is_some() {
                        app.dialog = None;
                    } else {
                        app.query.clear();
                    }
                }
                Key::Backspace => match &mut app.dialog {
                    Some(Dialog::New(form)) => match form.field {
                        1 => {
                            form.repeat_count.pop();
                        }
                        2 => {
                            form.repeat_interval_amount.pop();
                        }
                        3 => {
                            form.abs_at.pop();
                            form.convert_note.clear();
                        }
                        4 => {
                            form.abs_repeat_count.pop();
                        }
                        5 => {
                            form.abs_repeat_interval_amount.pop();
                        }
                        _ => {
                            form.title.pop();
                        }
                    },
                    Some(Dialog::Detail { .. }) => {}
                    Some(Dialog::CalDav(form)) => match form.field {
                        0 => {
                            form.server_url.pop();
                        }
                        1 => {
                            form.username.pop();
                        }
                        _ => {
                            form.password.pop();
                        }
                    },
                    None => {
                        app.query.pop();
                    }
                },
                Key::Tab => match &mut app.dialog {
                    Some(Dialog::New(form)) => {
                        form.field = (form.field + 1) % 6;
                    }
                    Some(Dialog::CalDav(form)) => {
                        form.field = (form.field + 1) % 3;
                    }
                    _ => dirty = false,
                },
                Key::Enter => {
                    if matches!(app.dialog, Some(Dialog::New(_))) {
                        app.save_new_event();
                    } else if matches!(app.dialog, Some(Dialog::CalDav(_))) {
                        if app.save_caldav_form() {
                            app.dialog = None;
                            app.start_caldav_sync();
                        }
                    } else if app.dialog.is_some() {
                        app.dialog = None;
                    } else if let Some((_, _, Some(start))) = app.search_hits().into_iter().next() {
                        app.focus = start.date;
                        app.view = ViewKind::Day;
                        app.query.clear();
                    }
                }
                Key::Left if app.dialog.is_none() => app.focus = app.focus.add_days(-1),
                Key::Right if app.dialog.is_none() => app.focus = app.focus.add_days(1),
                Key::Up if app.dialog.is_none() => app.focus = app.focus.add_days(-7),
                Key::Down if app.dialog.is_none() => app.focus = app.focus.add_days(7),
                Key::PageUp if app.dialog.is_none() => app.step_period(-1),
                Key::PageDown if app.dialog.is_none() => app.step_period(1),
                Key::Home if app.dialog.is_none() => app.focus = app.today,
                Key::Char('n') if modifiers.primary() && app.dialog.is_none() => {
                    app.open_new_event()
                }
                _ => dirty = false,
            },
            _ => dirty = false,
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
        }
    }
}

#[cfg(test)]
mod repeat_form_tests {
    use super::*;

    #[test]
    fn blank_count_is_single_reminder_and_clears_schedule() {
        let r = form_reminder(Some(15), "", "5", RepeatUnit::Minutes)
            .unwrap()
            .unwrap();
        assert_eq!(r.repeat, None);
        assert_eq!(r.minutes_before(), Some(15));
        // No reminder + blank count stays no reminder.
        assert_eq!(
            form_reminder(None, "  ", "5", RepeatUnit::Minutes).unwrap(),
            None
        );
    }

    #[test]
    fn creates_repeat_schedule_in_each_unit() {
        for (amount, unit, secs) in [
            ("90", RepeatUnit::Seconds, 90),
            ("5", RepeatUnit::Minutes, 300),
            ("2", RepeatUnit::Hours, 7_200),
            ("1", RepeatUnit::Days, 86_400),
            ("2", RepeatUnit::Weeks, 1_209_600),
        ] {
            let r = form_reminder(Some(15), "2", amount, unit).unwrap().unwrap();
            assert_eq!(
                r.repeat,
                Some(ReminderRepeat {
                    count: 2,
                    interval_seconds: secs
                })
            );
            assert_eq!(r.repeat_count(), 2);
        }
        // REPEAT:0 stays representable (ICS round-trip).
        let r = form_reminder(Some(15), "0", "5", RepeatUnit::Minutes)
            .unwrap()
            .unwrap();
        assert_eq!(r.repeat.map(|x| x.count), Some(0));
    }

    #[test]
    fn validation_matches_core_caps() {
        // Count cap: 1000 ok, 1001 refused.
        assert!(form_reminder(Some(15), "1000", "5", RepeatUnit::Minutes).is_ok());
        assert!(form_reminder(Some(15), "1001", "5", RepeatUnit::Minutes).is_err());
        // Interval cap: exactly 10 leap-years ok, beyond refused
        // (including via a unit multiplier, without overflow).
        let cap = MAX_REMINDER_REPEAT_INTERVAL_SECONDS.to_string();
        assert!(form_reminder(Some(15), "1", &cap, RepeatUnit::Seconds).is_ok());
        let over = (MAX_REMINDER_REPEAT_INTERVAL_SECONDS + 1).to_string();
        assert!(form_reminder(Some(15), "1", &over, RepeatUnit::Seconds).is_err());
        assert!(form_reminder(Some(15), "1", "9999999", RepeatUnit::Weeks).is_err());
        // Zero / blank / non-numeric interval and count refused.
        assert!(form_reminder(Some(15), "1", "0", RepeatUnit::Minutes).is_err());
        assert!(form_reminder(Some(15), "1", "", RepeatUnit::Minutes).is_err());
        assert!(form_reminder(Some(15), "x", "5", RepeatUnit::Minutes).is_err());
        // A repeat schedule needs a reminder to repeat.
        assert!(form_reminder(None, "2", "5", RepeatUnit::Minutes).is_err());
    }

    #[test]
    fn imported_schedule_decomposes_without_changing_it() {
        for (count, secs) in [
            (2, 300),
            (1, 90),
            (3, 7_200),
            (1, 172_800),
            (1, 1_209_600),
            (0, 300),
            (5, 5_400), // 90 minutes: no larger unit divides it
        ] {
            let (count_text, amount, unit) = repeat_form_fields(ReminderRepeat::new(count, secs));
            let back = form_reminder(Some(15), &count_text, &amount, unit)
                .unwrap()
                .unwrap();
            assert_eq!(
                back.repeat,
                Some(ReminderRepeat {
                    count,
                    interval_seconds: secs
                }),
                "{count} every {secs}s via {amount} {unit:?}",
                unit = unit.label(2)
            );
        }
        // No schedule: blank count, ready-to-create defaults.
        let (count_text, amount, unit) = repeat_form_fields(None);
        assert_eq!(count_text, "");
        assert_eq!((amount.as_str(), unit), ("5", RepeatUnit::Minutes));
    }

    #[test]
    fn gui_created_schedule_round_trips_persistence_and_ics() {
        let reminder = form_reminder(Some(15), "2", "5", RepeatUnit::Minutes)
            .unwrap()
            .unwrap();
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("work", "Work", "#2563EB"));
        let start = DateTime::at(Date::new(2026, 12, 16).unwrap(), 10, 0);
        let mut event = Event::new(
            "gui-repeat@test",
            "work",
            "Design review",
            start,
            start.add_minutes(60),
        );
        event.timezone = TimeZone::fixed(-300);
        event.reminders = vec![reminder];
        store.add_event(event);

        // Persistence round-trip.
        let restored = deserialize_store(&serialize_store(&store)).unwrap();
        assert_eq!(
            restored.event("gui-repeat@test").unwrap().reminders[0].repeat,
            Some(ReminderRepeat {
                count: 2,
                interval_seconds: 300
            })
        );

        // ICS export carries REPEAT/DURATION and re-imports equal.
        let ics = write_ics(&store.calendars[0], &store.events, start);
        assert!(ics.contains("REPEAT:2"), "{ics}");
        assert!(ics.contains("DURATION:PT5M"), "{ics}");
        let imported = parse_ics(&ics, "work", "Work", "#2563EB").unwrap();
        assert_eq!(
            imported.events[0].reminders[0].repeat,
            Some(ReminderRepeat {
                count: 2,
                interval_seconds: 300
            })
        );
    }

    fn test_form() -> NewEventForm {
        NewEventForm {
            title: "Design review".into(),
            date: Date::new(2026, 12, 16).unwrap(),
            start_hour: 10,
            start_minute: 0,
            duration_minutes: 60,
            calendar_idx: 0,
            reminder_minutes: None,
            repeat_count: String::new(),
            repeat_interval_amount: "5".into(),
            repeat_interval_unit: RepeatUnit::Minutes,
            abs_at: String::new(),
            abs_timezone: TimeZone::utc(),
            rel_action: ReminderAction::Display,
            abs_action: ReminderAction::Display,
            abs_repeat_count: String::new(),
            abs_repeat_interval_amount: "5".into(),
            abs_repeat_interval_unit: RepeatUnit::Minutes,
            event_timezone: TimeZone::fixed(-300),
            convert_note: String::new(),
            field: 0,
            editing_id: Some("evt@test".into()),
        }
    }

    #[test]
    fn absolute_edit_clear_and_zone_forms_preserved() {
        // UTC form with a repeat schedule.
        let r = form_absolute_reminder(
            "2026-12-16 14:30",
            &TimeZone::utc(),
            "2",
            "5",
            RepeatUnit::Minutes,
        )
        .unwrap()
        .unwrap();
        assert!(r.is_absolute());
        assert_eq!(
            r.label(),
            "At Wed 16 Dec 2026 2:30 PM UTC, repeats 2 more times every 5 minutes"
        );
        assert_eq!(r.repeat_count(), 2);
        // TZID form: zone carried verbatim, never re-zoned.
        let named = TimeZone::named("America/New_York");
        let r = form_absolute_reminder("2026-12-16 09:30", &named, "", "5", RepeatUnit::Minutes)
            .unwrap()
            .unwrap();
        match &r.trigger {
            ReminderTrigger::Absolute { at, timezone } => {
                assert_eq!(at.iso(), "2026-12-16 09:30");
                assert_eq!(timezone.id, "America/New_York");
            }
            other => panic!("{other:?}"),
        }
        // Floating form.
        let r = form_absolute_reminder(
            "2026-12-16 09:30",
            &TimeZone::floating(),
            "",
            "5",
            RepeatUnit::Minutes,
        )
        .unwrap()
        .unwrap();
        assert_eq!(r.label(), "At Wed 16 Dec 2026 9:30 AM local time");
        // Blank clears; blank + repeat schedule is refused.
        assert_eq!(
            form_absolute_reminder("  ", &TimeZone::utc(), "", "5", RepeatUnit::Minutes).unwrap(),
            None
        );
        assert!(
            form_absolute_reminder("", &TimeZone::utc(), "2", "5", RepeatUnit::Minutes).is_err()
        );
        // Seconds survive the buffer round-trip untruncated.
        let at = parse_absolute_at("2026-12-16 14:30:45").unwrap().unwrap();
        assert_eq!(format_absolute_at(at), "2026-12-16 14:30:45");
        assert_eq!(
            parse_absolute_at(&format_absolute_at(at)).unwrap(),
            Some(at)
        );
    }

    #[test]
    fn absolute_invalid_and_caps_match_relative() {
        for bad in [
            "2026-02-30 09:00", // nonexistent day
            "2026-13-01 09:00",
            "2026-12-16 24:00",
            "2026-12-16 09:60",
            "2026-12-16", // no time of day
            "16 Dec 2026 09:00",
            "2026-12-16 09:00:99",
        ] {
            assert!(
                form_absolute_reminder(bad, &TimeZone::utc(), "", "5", RepeatUnit::Minutes)
                    .is_err(),
                "{bad}"
            );
        }
        // Same REPEAT/DURATION caps as the relative rows.
        assert!(form_absolute_reminder(
            "2026-12-16 14:30",
            &TimeZone::utc(),
            "1000",
            "5",
            RepeatUnit::Minutes
        )
        .is_ok());
        assert!(form_absolute_reminder(
            "2026-12-16 14:30",
            &TimeZone::utc(),
            "1001",
            "5",
            RepeatUnit::Minutes
        )
        .is_err());
        let over = (MAX_REMINDER_REPEAT_INTERVAL_SECONDS + 1).to_string();
        assert!(form_absolute_reminder(
            "2026-12-16 14:30",
            &TimeZone::utc(),
            "1",
            &over,
            RepeatUnit::Seconds
        )
        .is_err());
        assert!(form_absolute_reminder(
            "2026-12-16 14:30",
            &TimeZone::utc(),
            "1",
            "0",
            RepeatUnit::Minutes
        )
        .is_err());
        // REPEAT:0 kept for ICS round-trip.
        let r = form_absolute_reminder(
            "2026-12-16 14:30",
            &TimeZone::utc(),
            "0",
            "5",
            RepeatUnit::Minutes,
        )
        .unwrap()
        .unwrap();
        assert_eq!(r.repeat.map(|x| x.count), Some(0));
    }

    #[test]
    fn convert_relative_absolute_both_ways_and_refusals() {
        // Relative (15 min before 10:00 UTC-05:00, repeats) ->
        // absolute once at 09:45 in the event zone, schedule
        // and action carried over.
        let mut form = test_form();
        form.reminder_minutes = Some(15);
        form.repeat_count = "2".into();
        form.rel_action = ReminderAction::Email;
        let note = convert_form_reminder(&mut form).unwrap();
        assert!(note.contains("fires once"), "{note}");
        assert_eq!(form.reminder_minutes, None);
        assert_eq!(form.abs_at, "2026-12-16 09:45");
        assert_eq!(form.abs_timezone, TimeZone::fixed(-300));
        assert_eq!(form.abs_repeat_count, "2");
        assert_eq!(form.abs_action, ReminderAction::Email);
        // And back: whole minutes from the start.
        let note = convert_form_reminder(&mut form).unwrap();
        assert!(note.contains("every occurrence"), "{note}");
        assert_eq!(form.reminder_minutes, Some(15));
        assert_eq!(form.abs_at, "");
        assert_eq!(form.repeat_count, "2");
        assert_eq!(form.rel_action, ReminderAction::Email);

        // Absolute in another zone converts through UTC:
        // 14:30 UTC = 09:30 at UTC-05:00 = 30 min before.
        let mut form = test_form();
        form.abs_at = "2026-12-16 14:30".into();
        form.abs_timezone = TimeZone::utc();
        convert_form_reminder(&mut form).unwrap();
        assert_eq!(form.reminder_minutes, Some(30));

        // Both set: refused, nothing changes.
        let mut form = test_form();
        form.reminder_minutes = Some(15);
        form.abs_at = "2026-12-16 14:30".into();
        assert!(convert_form_reminder(&mut form).is_err());
        assert_eq!(form.reminder_minutes, Some(15));
        assert_eq!(form.abs_at, "2026-12-16 14:30");
        // Neither set: refused.
        assert!(convert_form_reminder(&mut test_form()).is_err());
        // Unrelatable: UTC instant against a floating event.
        let mut form = test_form();
        form.event_timezone = TimeZone::floating();
        form.abs_at = "2026-12-16 14:30".into();
        form.abs_timezone = TimeZone::utc();
        let err = convert_form_reminder(&mut form).unwrap_err();
        assert!(err.contains("cannot be related"), "{err}");
        // Not a whole number of minutes: refused, not rounded.
        let mut form = test_form();
        form.abs_at = "2026-12-16 09:45:30".into();
        form.abs_timezone = TimeZone::fixed(-300);
        let err = convert_form_reminder(&mut form).unwrap_err();
        assert!(err.contains("whole number of minutes"), "{err}");
    }

    #[test]
    fn merge_replaces_first_of_each_kind_and_preserves_extras() {
        let start = DateTime::at(Date::new(2026, 12, 16).unwrap(), 10, 0);
        let extra_abs =
            Reminder::display_at(start.add_days(1), TimeZone::utc()).with_repeat(1, 600);
        let existing = vec![
            Reminder::display(15),
            Reminder::display_at(start.add_minutes(-30), TimeZone::utc()),
            Reminder::display(60),
            extra_abs.clone(),
        ];
        // Edit both firsts.
        let edited_abs = form_absolute_reminder(
            "2026-12-16 14:45",
            &TimeZone::utc(),
            "2",
            "5",
            RepeatUnit::Minutes,
        )
        .unwrap();
        let merged = merge_form_reminders(&existing, Some(Reminder::display(10)), edited_abs);
        assert_eq!(merged.len(), 4);
        assert_eq!(merged[0].minutes_before(), Some(10));
        assert_eq!(
            merged[1].label(),
            "At Wed 16 Dec 2026 2:45 PM UTC, repeats 2 more times every 5 minutes"
        );
        assert_eq!(merged[2].minutes_before(), Some(60), "extra relative kept");
        assert_eq!(merged[3], extra_abs, "extra absolute kept untouched");
        // Clear both firsts: extras remain.
        let merged = merge_form_reminders(&existing, None, None);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].minutes_before(), Some(60));
        assert_eq!(merged[1], extra_abs);
        // New event: both appended.
        let merged = merge_form_reminders(
            &[],
            Some(Reminder::display(15)),
            form_absolute_reminder(
                "2026-12-16 14:30",
                &TimeZone::utc(),
                "",
                "5",
                RepeatUnit::Minutes,
            )
            .unwrap(),
        );
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn absolute_edit_round_trips_persistence_ics_and_upcoming() {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("work", "Work", "#2563EB"));
        let start = DateTime::at(Date::new(2026, 12, 16).unwrap(), 10, 0);
        let mut event = Event::new(
            "gui-absolute@test",
            "work",
            "Design review",
            start,
            start.add_minutes(60),
        );
        event.timezone = TimeZone::fixed(-300);
        // GUI-edited absolute: 14:30 UTC (09:30 wall), repeats.
        let edited = form_absolute_reminder(
            "2026-12-16 14:30",
            &TimeZone::utc(),
            "2",
            "5",
            RepeatUnit::Minutes,
        )
        .unwrap();
        event.reminders = merge_form_reminders(&event.reminders, None, edited);
        store.add_event(event);

        // Upcoming Reminders reflects the edit: 3 firings from
        // 09:30 wall, all absolute.
        let from = DateTime::midnight(start.date);
        let due = store.reminders_between(from, from.add_days(7));
        assert_eq!(due.len(), 3, "{due:?}");
        assert!(due.iter().all(|r| r.absolute));
        assert_eq!(due[0].trigger.iso(), "2026-12-16 09:30");
        assert_eq!(due[2].trigger.iso(), "2026-12-16 09:40");

        // Persistence round-trip keeps trigger + repeat exact.
        let restored = deserialize_store(&serialize_store(&store)).unwrap();
        assert_eq!(
            restored.event("gui-absolute@test").unwrap().reminders,
            store.event("gui-absolute@test").unwrap().reminders
        );

        // ICS export keeps the absolute form + pair; re-import
        // is the same single-instant alarm.
        let ics = write_ics(&store.calendars[0], &store.events, start);
        assert!(
            ics.contains("TRIGGER;VALUE=DATE-TIME:20261216T143000Z"),
            "{ics}"
        );
        assert!(ics.contains("REPEAT:2"), "{ics}");
        assert!(ics.contains("DURATION:PT5M"), "{ics}");
        let imported = parse_ics(&ics, "work", "Work", "#2563EB").unwrap();
        assert_eq!(
            imported.events[0].reminders,
            store.event("gui-absolute@test").unwrap().reminders
        );

        // TZID form exports as TZID and round-trips.
        let mut store2 = CalendarStore::new();
        store2.add_calendar(Calendar::new("work", "Work", "#2563EB"));
        let mut event2 = Event::new(
            "gui-absolute-tzid@test",
            "work",
            "Design review",
            start,
            start.add_minutes(60),
        );
        event2.timezone = TimeZone::named("America/New_York");
        event2.reminders = vec![form_absolute_reminder(
            "2026-12-16 09:30",
            &TimeZone::named("America/New_York"),
            "1",
            "10",
            RepeatUnit::Minutes,
        )
        .unwrap()
        .unwrap()];
        let expected = event2.reminders.clone();
        store2.add_event(event2);
        let ics = write_ics(&store2.calendars[0], &store2.events, start);
        assert!(
            ics.contains("TRIGGER;VALUE=DATE-TIME;TZID=America/New_York:20261216T093000"),
            "{ics}"
        );
        let imported = parse_ics(&ics, "work", "Work", "#2563EB").unwrap();
        assert_eq!(imported.events[0].reminders, expected);
        let restored = deserialize_store(&serialize_store(&store2)).unwrap();
        assert_eq!(
            restored.event("gui-absolute-tzid@test").unwrap().reminders,
            expected
        );
    }
}

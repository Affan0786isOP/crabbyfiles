//! Outbound iTIP (RFC 5546), CalDAV scheduling (RFC 6638), and
//! VALARM email/audio depth.
//!
//! Inbound processing lives in [`crate::itip`]; a plain
//! `METHOD:REQUEST` invitation and an RSVP `METHOD:REPLY` already
//! existed. What was missing was everything an organizer (or a
//! counter-proposing attendee) actually needs before anything is
//! sent:
//!
//! - change classification: which edits are *significant* (time,
//!   location, title, recurrence, status) and therefore bump
//!   `SEQUENCE` and re-notify kept attendees, versus minor edits
//!   (description, categories, URL, reminders) that must not spam
//!   every attendee;
//! - per-recipient planning: added attendees get an invitation,
//!   removed attendees get a cancellation, kept attendees get an
//!   update only on a significant change, and name-only or invalid
//!   addresses are reported instead of silently dropped;
//! - document builders for `PUBLISH`, `ADD` (one new occurrence),
//!   `COUNTER` (attendee proposes a new time), `DECLINECOUNTER`,
//!   and occurrence-scoped `CANCEL`, all reusing the ICS writer so
//!   timezones/recurrence serialize exactly as everywhere else;
//! - `REQUEST-STATUS` codes (RFC 5546 §3.6) build/parse with the
//!   known-code table;
//! - CalDAV scheduling: discovery of schedule inbox/outbox and
//!   calendar-user addresses, `free-busy-query` and scheduling
//!   `POST` requests to the outbox, schedule-response parsing
//!   (per-recipient request-status + returned VFREEBUSY), inbox
//!   query, schedule-tag conditional headers, and the
//!   `SCHEDULE-AGENT` / `SCHEDULE-STATUS` / `SCHEDULE-FORCE-SEND`
//!   attendee parameters;
//! - VALARM depth the model does not persist: `SUMMARY`,
//!   `DESCRIPTION`, `ATTENDEE`, and `ATTACH` inside `VALARM` are
//!   parsed from a document, validated per action (an EMAIL alarm
//!   with no attendee can never be delivered; an AUDIO alarm
//!   pointing at a script scheme must never be followed), and due
//!   EMAIL alarms plan into explicit drafts with deduplication and
//!   cancelled-event suppression.
//!
//! Honest limits: planning and document building only. Nothing
//! here sends mail, posts to a CalDAV outbox, or plays a sound;
//! the host executes the returned requests/drafts after user
//! confirmation. No real CalDAV scheduling server has been talked
//! to by this code; fixtures are local and offline.

use crate::caldav::{CalDavRequest, ServerUrl};
use crate::datetime::DateTime;
use crate::ics::{escape_text, format_rrule, unescape_text, write_ics};
use crate::itip::ItipMethod;
use crate::model::{Calendar, Event, EventStatus, ReminderAction, ReminderDue};
use crate::scheduling::{parse_freebusy, FreeBusyDocument};
use crate::sharing::Attendee;

/// Most recipients one outbound plan / scheduling POST may name.
pub const MAX_OUTBOUND_RECIPIENTS: usize = 1_000;
/// Largest scheduling XML response parsed (bytes).
pub const MAX_SCHEDULE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Most recipient results read from one schedule response.
pub const MAX_SCHEDULE_RESULTS: usize = 1_000;
/// Most VALARM components read from one document.
pub const MAX_VALARM_DETAILS: usize = 256;
/// Most email-alarm drafts one planning pass produces.
pub const MAX_EMAIL_ALARM_DRAFTS: usize = 256;
const MAX_COMMENT_CHARS: usize = 2_000;
const MAX_TEXT_CHARS: usize = 2_000;

// ------------------------------------------------------------- addresses

/// Canonical address form: `mailto:` stripped, trimmed, lowercased.
pub fn normalize_outbound_address(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("mailto:")
        .or_else(|| trimmed.strip_prefix("MAILTO:"))
        .unwrap_or(trimmed);
    stripped.trim().to_ascii_lowercase()
}

/// Plausible mail address for outbound use. Deliberately stricter
/// than "contains @": no whitespace/controls or header/ICS
/// metacharacters, exactly one `@`, non-empty local and domain
/// parts, domain not starting/ending with a dot or hyphen.
pub fn is_plausible_address(raw: &str) -> bool {
    let addr = normalize_outbound_address(raw);
    if addr.is_empty() || addr.len() > 320 {
        return false;
    }
    if addr.chars().any(|c| {
        c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | ';' | ':' | ',' | '\\')
    }) {
        return false;
    }
    let mut parts = addr.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !domain.starts_with(['.', '-'])
        && !domain.ends_with(['.', '-'])
        && !domain.contains("..")
}

/// Deduplicated, plausible addresses in first-seen order, plus the
/// rejected entries (name-only attendees, malformed addresses) so
/// the caller can surface them instead of losing people silently.
pub fn partition_addresses(raw: &[String]) -> (Vec<String>, Vec<String>) {
    let mut good: Vec<String> = Vec::new();
    let mut rejected: Vec<String> = Vec::new();
    for entry in raw {
        let addr = normalize_outbound_address(entry);
        if is_plausible_address(&addr) {
            if !good.contains(&addr) && good.len() < MAX_OUTBOUND_RECIPIENTS {
                good.push(addr);
            }
        } else if !entry.trim().is_empty() && !rejected.contains(entry) {
            rejected.push(entry.clone());
        }
    }
    (good, rejected)
}

// ------------------------------------------------------- change planning

/// One field-level difference between the previously sent event
/// and the edited event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Title,
    Description,
    Location,
    Start,
    End,
    AllDay,
    Timezone,
    Recurrence,
    Exceptions,
    Status,
    Organizer,
    Attendees,
    Categories,
    Url,
    Transparency,
    Reminders,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            ChangeKind::Title => "title",
            ChangeKind::Description => "description",
            ChangeKind::Location => "location",
            ChangeKind::Start => "start time",
            ChangeKind::End => "end time",
            ChangeKind::AllDay => "all-day setting",
            ChangeKind::Timezone => "timezone",
            ChangeKind::Recurrence => "recurrence",
            ChangeKind::Exceptions => "occurrence exceptions",
            ChangeKind::Status => "status",
            ChangeKind::Organizer => "organizer",
            ChangeKind::Attendees => "attendee list",
            ChangeKind::Categories => "categories",
            ChangeKind::Url => "URL",
            ChangeKind::Transparency => "free/busy transparency",
            ChangeKind::Reminders => "reminders",
        }
    }

    /// Significant changes (RFC 5546 §2.1.5 spirit) bump SEQUENCE
    /// and re-notify kept attendees. Description/categories/URL/
    /// transparency/reminder edits do neither: attendees' copies
    /// still describe the same meeting, and notifying on every
    /// note edit trains people to ignore invitations.
    pub fn is_significant(self) -> bool {
        matches!(
            self,
            ChangeKind::Title
                | ChangeKind::Location
                | ChangeKind::Start
                | ChangeKind::End
                | ChangeKind::AllDay
                | ChangeKind::Timezone
                | ChangeKind::Recurrence
                | ChangeKind::Exceptions
                | ChangeKind::Status
                | ChangeKind::Organizer
        )
    }
}

/// Field-level diff between two versions of one event (same UID
/// expected; a UID change is the caller's error, see
/// [`plan_outbound`]).
pub fn classify_change(old: &Event, new: &Event) -> Vec<ChangeKind> {
    let mut changes = Vec::new();
    if old.title != new.title {
        changes.push(ChangeKind::Title);
    }
    if old.description != new.description {
        changes.push(ChangeKind::Description);
    }
    if old.location != new.location {
        changes.push(ChangeKind::Location);
    }
    if old.start != new.start {
        changes.push(ChangeKind::Start);
    }
    if old.end != new.end {
        changes.push(ChangeKind::End);
    }
    if old.all_day != new.all_day {
        changes.push(ChangeKind::AllDay);
    }
    if old.timezone.id != new.timezone.id || old.timezone.kind != new.timezone.kind {
        changes.push(ChangeKind::Timezone);
    }
    let old_rule = old.recurrence.as_ref().map(format_rrule);
    let new_rule = new.recurrence.as_ref().map(format_rrule);
    if old_rule != new_rule {
        changes.push(ChangeKind::Recurrence);
    }
    let mut old_ex = old.exdates.clone();
    let mut new_ex = new.exdates.clone();
    old_ex.sort();
    new_ex.sort();
    let mut old_rd = old.rdates.clone();
    let mut new_rd = new.rdates.clone();
    old_rd.sort();
    new_rd.sort();
    if old_ex != new_ex || old_rd != new_rd {
        changes.push(ChangeKind::Exceptions);
    }
    if old.status != new.status {
        changes.push(ChangeKind::Status);
    }
    if normalize_outbound_address(&old.organizer) != normalize_outbound_address(&new.organizer) {
        changes.push(ChangeKind::Organizer);
    }
    let (old_att, _) = partition_addresses(&old.attendees);
    let (new_att, _) = partition_addresses(&new.attendees);
    if old_att != new_att {
        changes.push(ChangeKind::Attendees);
    }
    if old.categories != new.categories {
        changes.push(ChangeKind::Categories);
    }
    if old.url != new.url {
        changes.push(ChangeKind::Url);
    }
    if old.busy != new.busy {
        changes.push(ChangeKind::Transparency);
    }
    if old.reminders != new.reminders {
        changes.push(ChangeKind::Reminders);
    }
    changes
}

/// What one recipient should receive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboundAction {
    /// New attendee (or first send): `METHOD:REQUEST`.
    Invite,
    /// Kept attendee after a significant change: `METHOD:REQUEST`
    /// with the bumped SEQUENCE.
    Update,
    /// Removed attendee, or the event was cancelled:
    /// `METHOD:CANCEL`.
    Cancel,
    /// Kept attendee, nothing significant changed: send nothing.
    NoSend,
}

impl OutboundAction {
    pub fn method(self) -> Option<ItipMethod> {
        match self {
            OutboundAction::Invite | OutboundAction::Update => Some(ItipMethod::Request),
            OutboundAction::Cancel => Some(ItipMethod::Cancel),
            OutboundAction::NoSend => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            OutboundAction::Invite => "invite",
            OutboundAction::Update => "update",
            OutboundAction::Cancel => "cancel",
            OutboundAction::NoSend => "no message",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipientPlan {
    pub address: String,
    pub action: OutboundAction,
    pub reason: String,
}

/// The full outbound decision for one edit. `sequence` is the
/// SEQUENCE to stamp on every document built from this plan (and
/// to store back on the event once sent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboundPlan {
    pub sequence: u32,
    pub significant: bool,
    pub changes: Vec<ChangeKind>,
    pub recipients: Vec<RecipientPlan>,
    pub warnings: Vec<String>,
}

impl OutboundPlan {
    pub fn to_send(&self) -> Vec<&RecipientPlan> {
        self.recipients
            .iter()
            .filter(|r| r.action != OutboundAction::NoSend)
            .collect()
    }
    pub fn summary(&self) -> String {
        let send = self.to_send().len();
        format!(
            "{} recipient(s), {} message(s) to send, SEQUENCE {}",
            self.recipients.len(),
            send,
            self.sequence
        )
    }
}

/// Plan outbound iTIP for `new` given the previously sent `old`
/// (`None` = never sent). `organizer` is the sending identity;
/// it must match the event's ORGANIZER when one is set, because
/// attendees' clients reject updates from a non-organizer.
pub fn plan_outbound(
    old: Option<&Event>,
    new: &Event,
    organizer: &str,
) -> Result<OutboundPlan, String> {
    let organizer = normalize_outbound_address(organizer);
    if !is_plausible_address(&organizer) {
        return Err(format!("organizer {organizer:?} is not a mail address"));
    }
    if !new.organizer.trim().is_empty() && normalize_outbound_address(&new.organizer) != organizer {
        return Err(format!(
            "event organizer {:?} does not match sending identity {organizer:?}; \
             only the organizer may send updates",
            new.organizer
        ));
    }
    if let Some(old) = old {
        if old.uid() != new.uid() {
            return Err(format!(
                "UID changed ({:?} -> {:?}); that is a new event, not an update",
                old.uid(),
                new.uid()
            ));
        }
    }
    let mut warnings = Vec::new();
    let (new_attendees, rejected_new) = partition_addresses(&new.attendees);
    for bad in &rejected_new {
        warnings.push(format!(
            "attendee {bad:?} has no usable mail address and will not be notified"
        ));
    }
    let cancelled_now = new.status == EventStatus::Cancelled;
    let was_cancelled = old.is_some_and(|o| o.status == EventStatus::Cancelled);
    if cancelled_now && was_cancelled {
        warnings.push("event was already cancelled; no further cancellation is sent".into());
    }

    let (changes, significant, sequence) = match old {
        None => (Vec::new(), true, new.sequence),
        Some(old) => {
            let changes = classify_change(old, new);
            let significant = changes.iter().any(|c| c.is_significant());
            let attendee_change = changes.contains(&ChangeKind::Attendees);
            let bump = significant || attendee_change;
            let sequence = if bump {
                old.sequence
                    .checked_add(1)
                    .ok_or("SEQUENCE overflow; the event must be recreated with a new UID")?
            } else {
                old.sequence
            };
            (changes, significant, sequence)
        }
    };

    let old_attendees: Vec<String> = match old {
        Some(old) => partition_addresses(&old.attendees).0,
        None => Vec::new(),
    };
    let mut recipients: Vec<RecipientPlan> = Vec::new();
    let mut push = |address: &str, action: OutboundAction, reason: &str| {
        if address == organizer {
            return;
        }
        if recipients
            .iter()
            .any(|r: &RecipientPlan| r.address == address)
        {
            return;
        }
        recipients.push(RecipientPlan {
            address: address.to_string(),
            action,
            reason: reason.to_string(),
        });
    };
    if cancelled_now && !was_cancelled {
        // Everyone who ever held a copy hears about the cancel:
        // current attendees plus anyone removed in the same edit.
        for addr in new_attendees.iter().chain(old_attendees.iter()) {
            push(addr, OutboundAction::Cancel, "event cancelled");
        }
    } else if cancelled_now && was_cancelled {
        for addr in &new_attendees {
            push(addr, OutboundAction::NoSend, "already cancelled");
        }
    } else {
        for addr in &new_attendees {
            if old.is_none() {
                push(addr, OutboundAction::Invite, "first invitation");
            } else if !old_attendees.contains(addr) {
                push(addr, OutboundAction::Invite, "newly added attendee");
            } else if significant {
                let what: Vec<&str> = changes
                    .iter()
                    .filter(|c| c.is_significant())
                    .map(|c| c.label())
                    .collect();
                push(
                    addr,
                    OutboundAction::Update,
                    &format!("significant change: {}", what.join(", ")),
                );
            } else {
                push(addr, OutboundAction::NoSend, "no significant change");
            }
        }
        for addr in &old_attendees {
            if !new_attendees.contains(addr) {
                push(addr, OutboundAction::Cancel, "removed from attendee list");
            }
        }
    }
    if recipients
        .iter()
        .all(|r| r.action == OutboundAction::NoSend)
        && old.is_some()
    {
        warnings.push("nothing to send for this edit".into());
    }
    Ok(OutboundPlan {
        sequence,
        significant,
        changes,
        recipients,
        warnings,
    })
}

// ------------------------------------------------------ document builders

fn fold_line(line: &str, out: &mut String) {
    let mut rest = line;
    let mut first = true;
    loop {
        let budget = if first { 75 } else { 74 };
        if rest.len() <= budget {
            if !first {
                out.push(' ');
            }
            out.push_str(rest);
            out.push_str("\r\n");
            return;
        }
        let mut cut = budget;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if !first {
            out.push(' ');
        }
        out.push_str(&rest[..cut]);
        out.push_str("\r\n");
        rest = &rest[cut..];
        first = false;
    }
}

/// Build one outbound iTIP document. The event body is serialized
/// by the shared ICS writer (timezones, recurrence, exceptions
/// exactly as in export); this layer stamps METHOD, SEQUENCE,
/// rich ATTENDEE lines, an optional COMMENT, and optionally
/// strips VALARMs. Organizer alarms are stripped by default in
/// the convenience builders: an organizer's EMAIL alarm must not
/// become every attendee's alarm.
#[allow(clippy::too_many_arguments)]
pub fn build_outbound_document(
    calendar: &Calendar,
    event: &Event,
    method: ItipMethod,
    attendees: &[Attendee],
    sequence: u32,
    comment: Option<&str>,
    include_alarms: bool,
    dtstamp_utc: DateTime,
) -> Result<String, String> {
    match method {
        ItipMethod::Request
        | ItipMethod::Publish
        | ItipMethod::Add
        | ItipMethod::Cancel
        | ItipMethod::Counter
        | ItipMethod::DeclineCounter => {}
        ItipMethod::Reply | ItipMethod::Refresh => {
            return Err(format!(
                "METHOD:{} is built by the reply/refresh builders, not the outbound planner",
                method.ics_name()
            ));
        }
    }
    if method != ItipMethod::Publish && !is_plausible_address(&event.organizer) {
        return Err(format!(
            "METHOD:{} needs an organizer mail address, event has {:?}",
            method.ics_name(),
            event.organizer
        ));
    }
    if attendees.len() > MAX_OUTBOUND_RECIPIENTS {
        return Err(format!(
            "too many attendees ({} > {MAX_OUTBOUND_RECIPIENTS})",
            attendees.len()
        ));
    }
    let mut shaped = event.clone();
    shaped.sequence = sequence;
    shaped.attendees = Vec::new();
    if !include_alarms {
        shaped.reminders = Vec::new();
    }
    if method == ItipMethod::Cancel {
        shaped.status = EventStatus::Cancelled;
    }
    let mut cal = calendar.clone();
    cal.id = shaped.calendar_id.clone();
    let base = write_ics(&cal, std::slice::from_ref(&shaped), dtstamp_utc);
    if !base.contains("BEGIN:VEVENT") {
        return Err("event did not serialize (calendar mismatch)".into());
    }
    // Insert METHOD after PRODID, attendee/comment lines before
    // END:VEVENT. Both anchors are single unfolded lines emitted
    // by write_ics.
    let mut out = String::with_capacity(base.len() + 512);
    for line in base.split_inclusive("\r\n") {
        if line.starts_with("END:VEVENT") {
            for attendee in attendees {
                fold_line(&attendee.to_ics_line(), &mut out);
            }
            if let Some(comment) = comment.filter(|c| !c.trim().is_empty()) {
                let capped: String = comment.chars().take(MAX_COMMENT_CHARS).collect();
                fold_line(&format!("COMMENT:{}", escape_text(&capped)), &mut out);
            }
        }
        out.push_str(line);
        if line.starts_with("PRODID:") {
            fold_line(&format!("METHOD:{}", method.ics_name()), &mut out);
        }
    }
    Ok(out)
}

fn rich_attendees(addresses: &[String]) -> Vec<Attendee> {
    addresses.iter().map(|a| Attendee::new(a.clone())).collect()
}

/// `METHOD:PUBLISH`: one-way announcement, no RSVP expected.
/// Attendees are listed with RSVP off.
pub fn build_publish_document(
    calendar: &Calendar,
    event: &Event,
    dtstamp_utc: DateTime,
) -> Result<String, String> {
    let (addresses, _) = partition_addresses(&event.attendees);
    let mut attendees = rich_attendees(&addresses);
    for a in &mut attendees {
        a.rsvp_requested = false;
    }
    build_outbound_document(
        calendar,
        event,
        ItipMethod::Publish,
        &attendees,
        event.sequence,
        None,
        false,
        dtstamp_utc,
    )
}

/// `METHOD:ADD`: one new occurrence instance of a recurring
/// series. `occurrence` must carry the RECURRENCE-ID of the added
/// instance and the same UID as the series.
pub fn build_add_document(
    calendar: &Calendar,
    occurrence: &Event,
    dtstamp_utc: DateTime,
) -> Result<String, String> {
    if occurrence.recurrence_id.is_none() {
        return Err("METHOD:ADD needs an occurrence with RECURRENCE-ID".into());
    }
    if occurrence.recurrence.is_some() {
        return Err("an ADD occurrence must not carry its own RRULE".into());
    }
    let (addresses, _) = partition_addresses(&occurrence.attendees);
    build_outbound_document(
        calendar,
        occurrence,
        ItipMethod::Add,
        &rich_attendees(&addresses),
        occurrence.sequence,
        None,
        false,
        dtstamp_utc,
    )
}

/// `METHOD:COUNTER`: an attendee proposes a different time. The
/// SEQUENCE stays the organizer's current one (only the organizer
/// bumps it, if they accept and re-issue a REQUEST).
pub fn build_counter_document(
    calendar: &Calendar,
    event: &Event,
    attendee: &Attendee,
    proposed_start: DateTime,
    proposed_end: DateTime,
    comment: Option<&str>,
    dtstamp_utc: DateTime,
) -> Result<String, String> {
    if !is_plausible_address(&attendee.address) {
        return Err("counter-proposing attendee needs a mail address".into());
    }
    if proposed_end <= proposed_start {
        return Err("proposed end must be after proposed start".into());
    }
    if proposed_start == event.start && proposed_end == event.end {
        return Err("counter-proposal is identical to the current time".into());
    }
    let mut proposed = event.clone();
    proposed.start = proposed_start;
    proposed.end = proposed_end;
    proposed.recurrence = None;
    build_outbound_document(
        calendar,
        &proposed,
        ItipMethod::Counter,
        std::slice::from_ref(attendee),
        event.sequence,
        comment,
        false,
        dtstamp_utc,
    )
}

/// `METHOD:DECLINECOUNTER`: the organizer rejects a counter. The
/// document restates the organizer's current event so the
/// attendee's copy stays authoritative.
pub fn build_decline_counter_document(
    calendar: &Calendar,
    event: &Event,
    attendee: &Attendee,
    comment: Option<&str>,
    dtstamp_utc: DateTime,
) -> Result<String, String> {
    build_outbound_document(
        calendar,
        event,
        ItipMethod::DeclineCounter,
        std::slice::from_ref(attendee),
        event.sequence,
        comment,
        false,
        dtstamp_utc,
    )
}

/// Occurrence-scoped `METHOD:CANCEL`: one instance of a series is
/// cancelled (RECURRENCE-ID set, SEQUENCE bumped), the series
/// itself lives on.
pub fn build_cancel_occurrence_document(
    calendar: &Calendar,
    event: &Event,
    recurrence_id: DateTime,
    dtstamp_utc: DateTime,
) -> Result<String, String> {
    if event.recurrence.is_none() && event.recurrence_id.is_none() {
        return Err("occurrence cancel needs a recurring series".into());
    }
    let duration = event.duration_seconds();
    let mut occurrence = event.clone();
    occurrence.recurrence = None;
    occurrence.recurrence_id = Some(recurrence_id);
    occurrence.recurrence_id_timezone = event.timezone.clone();
    occurrence.start = recurrence_id;
    occurrence.end = recurrence_id.add_seconds(duration.max(0));
    occurrence.status = EventStatus::Cancelled;
    let sequence = event
        .sequence
        .checked_add(1)
        .ok_or("SEQUENCE overflow; the event must be recreated with a new UID")?;
    let (addresses, _) = partition_addresses(&event.attendees);
    build_outbound_document(
        calendar,
        &occurrence,
        ItipMethod::Cancel,
        &rich_attendees(&addresses),
        sequence,
        None,
        false,
        dtstamp_utc,
    )
}

/// Documents for every recipient in a plan who should receive
/// one, keyed by address. Invite/Update recipients share one
/// REQUEST document; removed/cancelled recipients share one
/// CANCEL document.
pub fn documents_for_plan(
    calendar: &Calendar,
    event: &Event,
    plan: &OutboundPlan,
    dtstamp_utc: DateTime,
) -> Result<Vec<(String, ItipMethod, String)>, String> {
    let mut shaped = event.clone();
    if shaped.organizer.trim().is_empty() {
        return Err("event has no organizer; set one before building documents".into());
    }
    shaped.sequence = plan.sequence;
    let (current, _) = partition_addresses(&event.attendees);
    let attendees = rich_attendees(&current);
    let mut request_doc: Option<String> = None;
    let mut cancel_doc: Option<String> = None;
    let mut out = Vec::new();
    for recipient in plan.to_send() {
        let method = recipient.action.method().expect("to_send has a method");
        let doc = match method {
            ItipMethod::Request => match &request_doc {
                Some(d) => d.clone(),
                None => {
                    let d = build_outbound_document(
                        calendar,
                        &shaped,
                        ItipMethod::Request,
                        &attendees,
                        plan.sequence,
                        None,
                        false,
                        dtstamp_utc,
                    )?;
                    request_doc = Some(d.clone());
                    d
                }
            },
            ItipMethod::Cancel => match &cancel_doc {
                Some(d) => d.clone(),
                None => {
                    // The cancel document names everyone who held
                    // a copy, including removed attendees.
                    let mut names: Vec<String> = current.clone();
                    for r in plan
                        .recipients
                        .iter()
                        .filter(|r| r.action == OutboundAction::Cancel)
                    {
                        if !names.contains(&r.address) {
                            names.push(r.address.clone());
                        }
                    }
                    let d = build_outbound_document(
                        calendar,
                        &shaped,
                        ItipMethod::Cancel,
                        &rich_attendees(&names),
                        plan.sequence,
                        None,
                        false,
                        dtstamp_utc,
                    )?;
                    cancel_doc = Some(d.clone());
                    d
                }
            },
            _ => unreachable!("plan only yields REQUEST/CANCEL"),
        };
        out.push((recipient.address.clone(), method, doc));
    }
    Ok(out)
}

// --------------------------------------------------------- REQUEST-STATUS

/// RFC 5546 §3.6 `REQUEST-STATUS`: `code;description[;extdata]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestStatus {
    /// e.g. `2.0`, `3.7`, `5.3`.
    pub code: String,
    pub description: String,
    pub extdata: Option<String>,
}

impl RequestStatus {
    pub fn new(code: &str, description: Option<&str>) -> Option<RequestStatus> {
        if !valid_status_code(code) {
            return None;
        }
        Some(RequestStatus {
            code: code.to_string(),
            description: description
                .map(|d| d.chars().take(MAX_TEXT_CHARS).collect())
                .unwrap_or_else(|| known_status_description(code).unwrap_or("").to_string()),
            extdata: None,
        })
    }
    pub fn success() -> RequestStatus {
        RequestStatus::new("2.0", None).expect("2.0 is valid")
    }
    pub fn is_success(&self) -> bool {
        self.code.starts_with("2.")
    }
    pub fn is_client_error(&self) -> bool {
        self.code.starts_with("3.")
    }
    pub fn is_server_error(&self) -> bool {
        self.code.starts_with("5.")
    }
    /// One unfolded content line.
    pub fn to_ics_line(&self) -> String {
        let mut line = format!(
            "REQUEST-STATUS:{};{}",
            self.code,
            escape_text(&self.description)
        );
        if let Some(ext) = &self.extdata {
            line.push(';');
            line.push_str(&escape_text(ext));
        }
        line
    }
}

fn valid_status_code(code: &str) -> bool {
    let mut parts = code.split('.');
    let (Some(major), Some(minor), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    matches!(major, "2" | "3" | "5")
        && !minor.is_empty()
        && minor.len() <= 3
        && minor.bytes().all(|b| b.is_ascii_digit())
}

/// The RFC 5546 status-code table (plus the RFC 6638 scheduling
/// additions 3.7/3.8 as used by CalDAV servers).
pub fn known_status_description(code: &str) -> Option<&'static str> {
    Some(match code {
        "2.0" => "Success",
        "2.1" => "Success; fallback taken on one or more property values",
        "2.2" => "Success; invalid property ignored",
        "2.3" => "Success; invalid property parameter ignored",
        "2.4" => "Success; unknown non-standard property ignored",
        "2.5" => "Success; unknown non-standard property value ignored",
        "2.6" => "Success; invalid calendar component ignored",
        "2.7" => "Success; request forwarded to Calendar User",
        "2.8" => "Success; repeating event ignored; scheduled as a single event",
        "2.9" => "Success; truncated end date/time to date boundary",
        "3.0" => "Invalid property name",
        "3.1" => "Invalid property value",
        "3.2" => "Invalid property parameter",
        "3.3" => "Invalid property parameter value",
        "3.4" => "Invalid calendar component",
        "3.5" => "Invalid date/time",
        "3.6" => "Invalid rule",
        "3.7" => "Invalid Calendar User",
        "3.8" => "No authority",
        "3.9" => "Unsupported version",
        "3.10" => "Request too large",
        "3.11" => "Required component or property missing",
        "3.12" => "Unknown component or property found",
        "3.13" => "Unsupported component or property found",
        "3.14" => "Unsupported capability",
        "5.0" => "Request not supported",
        "5.1" => "Service unavailable",
        "5.2" => "Invalid calendar service",
        "5.3" => "No scheduling support for user",
        _ => return None,
    })
}

/// Parse a `REQUEST-STATUS` value (after the colon). The
/// description/extdata are ICS-escaped text and may contain
/// escaped semicolons.
pub fn parse_request_status(value: &str) -> Option<RequestStatus> {
    let mut fields: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ';' => fields.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    fields.push(current);
    let code = fields.first()?.trim().to_string();
    if !valid_status_code(&code) {
        return None;
    }
    Some(RequestStatus {
        description: fields
            .get(1)
            .map(|d| unescape_text(d.trim()))
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| known_status_description(&code).unwrap_or("").to_string()),
        extdata: fields.get(2).map(|e| unescape_text(e.trim())),
        code,
    })
}

// ----------------------------------------------------- CalDAV scheduling

fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        let tail = &rest[idx..];
        let Some(semi) = tail.find(';').filter(|&i| i <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                if let Some(num) = entity
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse::<u32>().ok()))
                {
                    if let Some(c) = char::from_u32(num) {
                        out.push(c);
                    }
                } else {
                    out.push_str(&tail[..=semi]);
                }
            }
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// Inner XML of every element with the given local name (any
/// namespace prefix), bounded. This is a deliberately small
/// extractor for the fixed scheduling response shapes, not a
/// general XML parser: it handles CDATA, self-closing tags, and
/// nested same-name elements by depth counting.
fn xml_elements(xml: &str, local_name: &str) -> Vec<String> {
    let mut out = Vec::new();
    if xml.len() > MAX_SCHEDULE_RESPONSE_BYTES {
        return out;
    }
    let bytes = xml.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && out.len() < MAX_SCHEDULE_RESULTS {
        let Some(open) = xml[i..].find('<').map(|p| i + p) else {
            break;
        };
        let Some(close) = xml[open..].find('>').map(|p| open + p) else {
            break;
        };
        let tag = &xml[open + 1..close];
        if tag.starts_with(['!', '?', '/']) {
            i = close + 1;
            continue;
        }
        let self_closing = tag.ends_with('/');
        let name = tag
            .trim_end_matches('/')
            .split([' ', '\t', '\r', '\n'])
            .next()
            .unwrap_or("");
        let local = name.rsplit(':').next().unwrap_or(name);
        if local != local_name {
            i = close + 1;
            continue;
        }
        if self_closing {
            out.push(String::new());
            i = close + 1;
            continue;
        }
        // Find the matching close tag, counting nested same-name.
        let mut depth = 1usize;
        let mut j = close + 1;
        let mut inner_end = None;
        while j < bytes.len() {
            let Some(next_open) = xml[j..].find('<').map(|p| j + p) else {
                break;
            };
            if xml[next_open..].starts_with("<![CDATA[") {
                let Some(end) = xml[next_open..].find("]]>").map(|p| next_open + p + 3) else {
                    break;
                };
                j = end;
                continue;
            }
            let Some(next_close) = xml[next_open..].find('>').map(|p| next_open + p) else {
                break;
            };
            let inner_tag = &xml[next_open + 1..next_close];
            let closing = inner_tag.starts_with('/');
            let inner_name = inner_tag
                .trim_start_matches('/')
                .trim_end_matches('/')
                .split([' ', '\t', '\r', '\n'])
                .next()
                .unwrap_or("");
            let inner_local = inner_name.rsplit(':').next().unwrap_or(inner_name);
            if inner_local == local_name {
                if closing {
                    depth -= 1;
                    if depth == 0 {
                        inner_end = Some((next_open, next_close + 1));
                        break;
                    }
                } else if !inner_tag.ends_with('/') {
                    depth += 1;
                }
            }
            j = next_close + 1;
        }
        match inner_end {
            Some((end, after)) => {
                out.push(xml[close + 1..end].to_string());
                i = after;
            }
            None => break,
        }
    }
    out
}

/// Text content of an XML fragment: CDATA unwrapped, tags
/// stripped, entities decoded, trimmed.
fn xml_text(fragment: &str) -> String {
    let mut out = String::new();
    let mut rest = fragment;
    loop {
        if let Some(start) = rest.find("<![CDATA[") {
            out.push_str(&strip_tags(&rest[..start]));
            let after = &rest[start + 9..];
            match after.find("]]>") {
                Some(end) => {
                    out.push_str(&after[..end]);
                    rest = &after[end + 3..];
                }
                None => {
                    out.push_str(after);
                    break;
                }
            }
        } else {
            out.push_str(&strip_tags(rest));
            break;
        }
    }
    xml_unescape(&out).trim().to_string()
}

fn strip_tags(fragment: &str) -> String {
    let mut out = String::with_capacity(fragment.len());
    let mut in_tag = false;
    for c in fragment.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn first_href_text(fragment: &str) -> Option<String> {
    xml_elements(fragment, "href")
        .first()
        .map(|h| xml_text(h))
        .filter(|h| !h.is_empty())
}

/// RFC 6638 scheduling endpoints discovered on a principal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchedulingEndpoints {
    pub inbox_url: Option<String>,
    pub outbox_url: Option<String>,
    pub default_calendar_url: Option<String>,
    /// `calendar-user-address-set` mail addresses.
    pub user_addresses: Vec<String>,
    /// `calendar-user-type` (INDIVIDUAL, GROUP, RESOURCE, ...).
    pub user_type: Option<String>,
}

impl SchedulingEndpoints {
    pub fn can_schedule(&self) -> bool {
        self.outbox_url.is_some()
    }
    pub fn summary(&self) -> String {
        format!(
            "inbox {}, outbox {}, {} user address(es)",
            if self.inbox_url.is_some() {
                "found"
            } else {
                "missing"
            },
            if self.outbox_url.is_some() {
                "found"
            } else {
                "missing"
            },
            self.user_addresses.len()
        )
    }
}

/// PROPFIND for the RFC 6638 scheduling properties on a principal.
pub fn scheduling_discovery_request(principal_url: String) -> CalDavRequest {
    CalDavRequest {
        method: "PROPFIND",
        url: principal_url,
        headers: vec![
            (
                "Content-Type".into(),
                "application/xml; charset=utf-8".into(),
            ),
            ("Depth".into(), "0".into()),
        ],
        body: "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
               <d:propfind xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
               <d:prop><c:schedule-inbox-URL/><c:schedule-outbox-URL/>\
               <c:calendar-user-address-set/><c:calendar-user-type/>\
               <c:schedule-default-calendar-URL/></d:prop></d:propfind>"
            .into(),
    }
}

/// Parse a scheduling-discovery multistatus. Hrefs are resolved
/// against `base` and foreign origins are rejected (the
/// authenticated client must not be redirected elsewhere).
pub fn parse_scheduling_discovery(
    xml: &str,
    base: &ServerUrl,
) -> Result<SchedulingEndpoints, String> {
    if xml.len() > MAX_SCHEDULE_RESPONSE_BYTES {
        return Err("scheduling discovery response too large".into());
    }
    let resolve = |local: &str| -> Option<String> {
        let fragment = xml_elements(xml, local).into_iter().next()?;
        let href = first_href_text(&fragment)?;
        base.resolve_href(&href).ok()
    };
    let mut addresses = Vec::new();
    for fragment in xml_elements(xml, "calendar-user-address-set") {
        for href in xml_elements(&fragment, "href") {
            let addr = normalize_outbound_address(&xml_text(&href));
            if is_plausible_address(&addr) && !addresses.contains(&addr) {
                addresses.push(addr);
            }
        }
    }
    Ok(SchedulingEndpoints {
        inbox_url: resolve("schedule-inbox-URL"),
        outbox_url: resolve("schedule-outbox-URL"),
        default_calendar_url: resolve("schedule-default-calendar-URL"),
        user_addresses: addresses,
        user_type: xml_elements(xml, "calendar-user-type")
            .first()
            .map(|f| xml_text(f))
            .filter(|t| !t.is_empty()),
    })
}

fn utc_stamp(dt: DateTime) -> String {
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        dt.date.year, dt.date.month, dt.date.day, dt.time.hour, dt.time.minute, dt.time.second
    )
}

/// RFC 6638 §6.1 free-busy-query: REPORT to the schedule outbox
/// carrying a `METHOD:REQUEST` VFREEBUSY, with Originator and
/// Recipient headers. `range` is UTC.
pub fn freebusy_query_request(
    outbox_url: String,
    originator: &str,
    recipients: &[String],
    range_start_utc: DateTime,
    range_end_utc: DateTime,
    dtstamp_utc: DateTime,
) -> Result<CalDavRequest, String> {
    let originator = normalize_outbound_address(originator);
    if !is_plausible_address(&originator) {
        return Err("free-busy originator is not a mail address".into());
    }
    let (recipients, rejected) = partition_addresses(recipients);
    if recipients.is_empty() {
        return Err("free-busy query needs at least one recipient".into());
    }
    if !rejected.is_empty() {
        return Err(format!(
            "invalid free-busy recipient(s): {}",
            rejected.join(", ")
        ));
    }
    if range_end_utc <= range_start_utc {
        return Err("free-busy range end must be after start".into());
    }
    let mut body = String::new();
    for line in [
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".into(),
        "PRODID:-//Crabby Calendar//EN".into(),
        "METHOD:REQUEST".into(),
        "BEGIN:VFREEBUSY".into(),
        format!("DTSTAMP:{}", utc_stamp(dtstamp_utc)),
        format!("DTSTART:{}", utc_stamp(range_start_utc)),
        format!("DTEND:{}", utc_stamp(range_end_utc)),
        format!("ORGANIZER:mailto:{originator}"),
    ] {
        fold_line(&line, &mut body);
    }
    for recipient in &recipients {
        fold_line(&format!("ATTENDEE:mailto:{recipient}"), &mut body);
    }
    fold_line("END:VFREEBUSY", &mut body);
    fold_line("END:VCALENDAR", &mut body);
    Ok(CalDavRequest {
        method: "REPORT",
        url: outbox_url,
        headers: vec![
            ("Content-Type".into(), "text/calendar; charset=utf-8".into()),
            ("Originator".into(), format!("mailto:{originator}")),
            (
                "Recipient".into(),
                recipients
                    .iter()
                    .map(|r| format!("mailto:{r}"))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        ],
        body,
    })
}

/// RFC 6638 §5.2 scheduling POST to the outbox: deliver one iTIP
/// document to the named recipients through the server instead of
/// mail. The document must already carry a METHOD.
pub fn schedule_post_request(
    outbox_url: String,
    originator: &str,
    recipients: &[String],
    ics: &str,
) -> Result<CalDavRequest, String> {
    let originator = normalize_outbound_address(originator);
    if !is_plausible_address(&originator) {
        return Err("scheduling originator is not a mail address".into());
    }
    let (recipients, rejected) = partition_addresses(recipients);
    if recipients.is_empty() {
        return Err("scheduling POST needs at least one recipient".into());
    }
    if !rejected.is_empty() {
        return Err(format!(
            "invalid scheduling recipient(s): {}",
            rejected.join(", ")
        ));
    }
    if ics.len() > MAX_SCHEDULE_RESPONSE_BYTES {
        return Err("iTIP document too large to post".into());
    }
    let has_method = ics.lines().any(|l| {
        l.trim_end_matches('\r')
            .to_ascii_uppercase()
            .starts_with("METHOD:")
    });
    if !ics.contains("BEGIN:VCALENDAR") || !has_method {
        return Err("scheduling POST body must be an iTIP document with METHOD".into());
    }
    Ok(CalDavRequest {
        method: "POST",
        url: outbox_url,
        headers: vec![
            ("Content-Type".into(), "text/calendar; charset=utf-8".into()),
            ("Originator".into(), format!("mailto:{originator}")),
            (
                "Recipient".into(),
                recipients
                    .iter()
                    .map(|r| format!("mailto:{r}"))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        ],
        body: ics.to_string(),
    })
}

/// One recipient's outcome in a schedule response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleRecipientResult {
    pub recipient: String,
    pub request_status: Option<RequestStatus>,
    /// Returned calendar data (VFREEBUSY for free-busy queries).
    pub calendar_data: Option<String>,
    pub error: Option<String>,
    pub description: Option<String>,
}

impl ScheduleRecipientResult {
    pub fn delivered(&self) -> bool {
        self.request_status.as_ref().is_some_and(|s| s.is_success())
    }
}

/// Parse an RFC 6638 schedule-response (also the free-busy-query
/// response shape).
pub fn parse_schedule_response(xml: &str) -> Result<Vec<ScheduleRecipientResult>, String> {
    if xml.len() > MAX_SCHEDULE_RESPONSE_BYTES {
        return Err("schedule response too large".into());
    }
    let mut out = Vec::new();
    for response in xml_elements(xml, "response") {
        let recipient = xml_elements(&response, "recipient")
            .first()
            .and_then(|f| first_href_text(f).or_else(|| Some(xml_text(f))))
            .map(|r| normalize_outbound_address(&r))
            .unwrap_or_default();
        let request_status = xml_elements(&response, "request-status")
            .first()
            .and_then(|f| parse_request_status(&xml_text(f)));
        let calendar_data = xml_elements(&response, "calendar-data")
            .first()
            .map(|f| xml_text(f))
            .filter(|d| !d.is_empty());
        let error = xml_elements(&response, "error")
            .first()
            .map(|f| {
                let text = xml_text(f);
                if text.is_empty() {
                    // Error is usually an empty precondition element;
                    // name it from the raw fragment.
                    let raw = f.trim().trim_start_matches('<');
                    raw.split([' ', '/', '>'])
                        .next()
                        .unwrap_or("error")
                        .rsplit(':')
                        .next()
                        .unwrap_or("error")
                        .to_string()
                } else {
                    text
                }
            })
            .filter(|e| !e.is_empty());
        let description = xml_elements(&response, "responsedescription")
            .first()
            .map(|f| xml_text(f))
            .filter(|d| !d.is_empty());
        if recipient.is_empty() && request_status.is_none() && calendar_data.is_none() {
            continue;
        }
        out.push(ScheduleRecipientResult {
            recipient,
            request_status,
            calendar_data,
            error,
            description,
        });
        if out.len() >= MAX_SCHEDULE_RESULTS {
            break;
        }
    }
    Ok(out)
}

/// Free/busy documents carried by a schedule response, paired
/// with the recipient they describe. Unparseable payloads are
/// skipped with the recipient named in the error list.
pub fn freebusy_from_schedule_response(
    results: &[ScheduleRecipientResult],
) -> (Vec<(String, FreeBusyDocument)>, Vec<String>) {
    let mut docs = Vec::new();
    let mut errors = Vec::new();
    for result in results {
        let Some(data) = &result.calendar_data else {
            continue;
        };
        match parse_freebusy(data) {
            Ok(parsed) => {
                for doc in parsed {
                    docs.push((result.recipient.clone(), doc));
                }
            }
            Err(e) => errors.push(format!("{}: {e}", result.recipient)),
        }
    }
    (docs, errors)
}

/// REPORT listing the schedule inbox: scheduling objects waiting
/// for this user, with their schedule tags.
pub fn inbox_query_request(inbox_url: String) -> CalDavRequest {
    CalDavRequest {
        method: "REPORT",
        url: inbox_url,
        headers: vec![
            (
                "Content-Type".into(),
                "application/xml; charset=utf-8".into(),
            ),
            ("Depth".into(), "1".into()),
        ],
        body: "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
               <c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\" \
               xmlns:cs=\"http://calendarserver.org/ns/\">\
               <d:prop><d:getetag/><cs:schedule-tag/><c:calendar-data/></d:prop>\
               <c:filter><c:comp-filter name=\"VCALENDAR\"/></c:filter></c:calendar-query>"
            .into(),
    }
}

/// `If-Schedule-Tag-Match` conditional header for updating a
/// scheduling object only if the server copy is the one we saw.
/// Tags with header-breaking characters are refused.
pub fn schedule_tag_header(tag: &str) -> Result<(String, String), String> {
    let tag = tag.trim();
    if tag.is_empty() || tag.len() > 512 || tag.chars().any(|c| c.is_control() || c == '"') {
        return Err("invalid schedule tag".into());
    }
    Ok((
        "If-Schedule-Tag-Match".into(),
        format!("\"{}\"", tag.trim_matches('"')),
    ))
}

/// RFC 6638 `SCHEDULE-AGENT` attendee parameter: who delivers
/// scheduling messages for this attendee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleAgent {
    Server,
    Client,
    None,
}

impl ScheduleAgent {
    pub fn ics_name(self) -> &'static str {
        match self {
            ScheduleAgent::Server => "SERVER",
            ScheduleAgent::Client => "CLIENT",
            ScheduleAgent::None => "NONE",
        }
    }
    pub fn from_ics(value: &str) -> Option<ScheduleAgent> {
        match value.trim().to_ascii_uppercase().as_str() {
            "SERVER" => Some(ScheduleAgent::Server),
            "CLIENT" => Some(ScheduleAgent::Client),
            "NONE" => Some(ScheduleAgent::None),
            _ => None,
        }
    }
}

/// Scheduling parameters carried on one ATTENDEE line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttendeeScheduling {
    pub agent: Option<ScheduleAgent>,
    pub status: Option<RequestStatus>,
    pub force_send: bool,
}

/// Read `SCHEDULE-AGENT` / `SCHEDULE-STATUS` /
/// `SCHEDULE-FORCE-SEND` from an unfolded ATTENDEE line.
pub fn parse_attendee_scheduling(line: &str) -> AttendeeScheduling {
    let mut out = AttendeeScheduling::default();
    let head = line.split(':').next().unwrap_or(line);
    for param in head.split(';').skip(1) {
        let Some((key, value)) = param.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        match key.trim().to_ascii_uppercase().as_str() {
            "SCHEDULE-AGENT" => out.agent = ScheduleAgent::from_ics(value),
            "SCHEDULE-STATUS" => out.status = parse_request_status(value),
            "SCHEDULE-FORCE-SEND" => {
                out.force_send =
                    value.eq_ignore_ascii_case("REQUEST") || value.eq_ignore_ascii_case("REPLY");
            }
            _ => {}
        }
    }
    out
}

/// An ATTENDEE line with scheduling parameters appended. With
/// `SCHEDULE-AGENT=CLIENT` the client (us) must deliver; with
/// `SERVER` the CalDAV server does; `NONE` means nobody does —
/// the caller must surface that instead of assuming delivery.
pub fn attendee_line_with_scheduling(
    attendee: &Attendee,
    scheduling: &AttendeeScheduling,
) -> String {
    let base = attendee.to_ics_line();
    let mut params = String::new();
    if let Some(agent) = scheduling.agent {
        params.push_str(&format!(";SCHEDULE-AGENT={}", agent.ics_name()));
    }
    if let Some(status) = &scheduling.status {
        params.push_str(&format!(
            ";SCHEDULE-STATUS=\"{};{}\"",
            status.code,
            status.description.replace('"', "'")
        ));
    }
    if scheduling.force_send {
        params.push_str(";SCHEDULE-FORCE-SEND=REQUEST");
    }
    if params.is_empty() {
        return base;
    }
    // Insert before the value colon (the first colon outside a
    // quoted parameter), not the colon inside mailto:.
    let mut in_quotes = false;
    let mut value_colon = None;
    for (idx, c) in base.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                value_colon = Some(idx);
                break;
            }
            _ => {}
        }
    }
    match value_colon {
        Some(idx) => format!("{}{}{}", &base[..idx], params, &base[idx..]),
        None => format!("{base}{params}"),
    }
}

// ------------------------------------------------------------ VALARM depth

/// The VALARM properties the reminder model does not persist.
/// Parsed from a document so EMAIL/AUDIO alarms keep their
/// recipients, text, and attachment instead of being silently
/// flattened to a display reminder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlarmDetail {
    pub action: Option<ReminderAction>,
    /// Raw TRIGGER value as written (duration or date-time).
    pub trigger: String,
    pub summary: Option<String>,
    pub description: Option<String>,
    /// EMAIL alarm recipients (mailto stripped, normalized).
    pub attendees: Vec<String>,
    /// AUDIO alarm sound / EMAIL attachment URI.
    pub attach: Option<String>,
    pub repeat: Option<String>,
    pub duration: Option<String>,
}

/// Parse every VALARM component in a document (bounded, unfolding
/// applied). Unknown properties are ignored; malformed lines
/// inside a VALARM are skipped, never fatal.
pub fn parse_valarm_details(ics: &str) -> Vec<AlarmDetail> {
    let mut lines: Vec<String> = Vec::new();
    for raw in ics.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = line.strip_prefix([' ', '\t']) {
            if let Some(last) = lines.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        lines.push(line.to_string());
    }
    let mut out: Vec<AlarmDetail> = Vec::new();
    let mut current: Option<AlarmDetail> = None;
    for line in &lines {
        let upper = line.to_ascii_uppercase();
        if upper == "BEGIN:VALARM" {
            current = Some(AlarmDetail::default());
            continue;
        }
        if upper == "END:VALARM" {
            if let Some(detail) = current.take() {
                if out.len() < MAX_VALARM_DETAILS {
                    out.push(detail);
                }
            }
            continue;
        }
        let Some(detail) = current.as_mut() else {
            continue;
        };
        let Some(colon) = line.find(':') else {
            continue;
        };
        let name = line[..colon]
            .split(';')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        let value = &line[colon + 1..];
        match name.as_str() {
            "ACTION" => detail.action = Some(ReminderAction::from_ics_name(value)),
            "TRIGGER" => detail.trigger = value.trim().to_string(),
            "SUMMARY" => {
                detail.summary = Some(unescape_text(value).chars().take(MAX_TEXT_CHARS).collect())
            }
            "DESCRIPTION" => {
                detail.description =
                    Some(unescape_text(value).chars().take(MAX_TEXT_CHARS).collect())
            }
            "ATTENDEE" => {
                let addr = normalize_outbound_address(value);
                if is_plausible_address(&addr)
                    && !detail.attendees.contains(&addr)
                    && detail.attendees.len() < MAX_OUTBOUND_RECIPIENTS
                {
                    detail.attendees.push(addr);
                }
            }
            "ATTACH" => detail.attach = Some(value.trim().chars().take(MAX_TEXT_CHARS).collect()),
            "REPEAT" => detail.repeat = Some(value.trim().to_string()),
            "DURATION" => detail.duration = Some(value.trim().to_string()),
            _ => {}
        }
    }
    out
}

/// Problems that make an alarm undeliverable or unsafe, empty
/// when it can fire as written.
pub fn validate_alarm_detail(action: ReminderAction, detail: &AlarmDetail) -> Vec<String> {
    let mut problems = Vec::new();
    match action {
        ReminderAction::Email => {
            if detail.attendees.is_empty() {
                problems.push(
                    "EMAIL alarm has no ATTENDEE recipient and can never be delivered".into(),
                );
            }
            if detail
                .summary
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
                && detail
                    .description
                    .as_deref()
                    .is_none_or(|d| d.trim().is_empty())
            {
                problems.push("EMAIL alarm has neither SUMMARY nor DESCRIPTION".into());
            }
        }
        ReminderAction::Audio => {
            if let Some(attach) = &detail.attach {
                if !safe_attach_uri(attach) {
                    problems.push(format!(
                        "AUDIO alarm ATTACH {attach:?} is not an http(s)/file URI and will not be followed"
                    ));
                }
            }
        }
        ReminderAction::Display => {}
    }
    if let Some(attach) = &detail.attach {
        if action != ReminderAction::Audio && !safe_attach_uri(attach) {
            problems.push(format!(
                "alarm ATTACH {attach:?} is not an http(s)/file URI and will not be followed"
            ));
        }
    }
    problems
}

/// Only http(s) and file URIs may be followed for alarm sounds /
/// attachments. Script, data, and other schemes are refused: an
/// imported calendar must not become a code/data execution path.
pub fn safe_attach_uri(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("file:"))
        && !uri.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// One planned email-alarm message (a draft for the host to queue
/// after confirmation; nothing is sent here).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmailAlarmDraft {
    pub to: Vec<String>,
    pub subject: String,
    pub body: String,
    pub event_uid: String,
    pub occurrence_start: DateTime,
    pub trigger: DateTime,
    pub repeat_index: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EmailAlarmPlan {
    pub drafts: Vec<EmailAlarmDraft>,
    pub warnings: Vec<String>,
    /// Due firings suppressed (cancelled event, duplicates, cap).
    pub suppressed: usize,
}

/// Plan EMAIL-alarm drafts for due firings of one event.
/// `details` aligns by index with `event.reminders` when the
/// lengths match (the imported-document case); otherwise the
/// organizer is the only recipient and that fallback is warned
/// about, never silent. Cancelled events never alarm, and the
/// same (occurrence, trigger, repeat) firing plans once.
pub fn plan_email_alarms(
    event: &Event,
    details: &[AlarmDetail],
    due: &[ReminderDue],
    organizer: &str,
) -> EmailAlarmPlan {
    let mut plan = EmailAlarmPlan::default();
    let organizer = normalize_outbound_address(organizer);
    let aligned = details.len() == event.reminders.len();
    if !aligned && !details.is_empty() {
        plan.warnings.push(format!(
            "VALARM detail count ({}) does not match reminder count ({}); \
             email alarms fall back to the organizer",
            details.len(),
            event.reminders.len()
        ));
    }
    if event.status == EventStatus::Cancelled {
        plan.suppressed = due
            .iter()
            .filter(|d| d.action == ReminderAction::Email)
            .count();
        if plan.suppressed > 0 {
            plan.warnings
                .push("cancelled event: email alarms suppressed".into());
        }
        return plan;
    }
    // Map each due firing back to its reminder index by trigger
    // shape: firings carry minutes_before + action; the first
    // matching reminder wins, which is exact for distinct alarms
    // and harmless for identical ones (same recipients/text).
    let mut seen: Vec<(DateTime, DateTime, u32)> = Vec::new();
    for firing in due.iter().filter(|d| d.action == ReminderAction::Email) {
        let key = (firing.occurrence_start, firing.trigger, firing.repeat_index);
        if seen.contains(&key) {
            plan.suppressed += 1;
            continue;
        }
        seen.push(key);
        if plan.drafts.len() >= MAX_EMAIL_ALARM_DRAFTS {
            plan.suppressed += 1;
            continue;
        }
        let reminder_idx = event.reminders.iter().position(|r| {
            r.action == ReminderAction::Email
                && r.minutes_before()
                    .is_some_and(|m| m == firing.minutes_before)
        });
        let detail = if aligned {
            reminder_idx.and_then(|i| details.get(i))
        } else {
            None
        };
        let (to, subject, body) = match detail {
            Some(detail) if !detail.attendees.is_empty() => (
                detail.attendees.clone(),
                detail
                    .summary
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("Reminder: {}", event.title)),
                detail
                    .description
                    .clone()
                    .filter(|d| !d.trim().is_empty())
                    .unwrap_or_else(|| alarm_body(event, firing)),
            ),
            _ => {
                if !is_plausible_address(&organizer) {
                    plan.suppressed += 1;
                    plan.warnings.push(
                        "EMAIL alarm has no recipients and no organizer fallback; suppressed"
                            .into(),
                    );
                    continue;
                }
                plan.warnings.push(
                    "EMAIL alarm has no ATTENDEE recipients; draft addressed to the organizer"
                        .into(),
                );
                (
                    vec![organizer.clone()],
                    format!("Reminder: {}", event.title),
                    alarm_body(event, firing),
                )
            }
        };
        plan.drafts.push(EmailAlarmDraft {
            to,
            subject: subject.chars().take(200).collect(),
            body,
            event_uid: event.uid().to_string(),
            occurrence_start: firing.occurrence_start,
            trigger: firing.trigger,
            repeat_index: firing.repeat_index,
        });
    }
    plan
}

fn alarm_body(event: &Event, firing: &ReminderDue) -> String {
    let mut body = format!(
        "Reminder: {}\nStarts: {} {}\n",
        event.title,
        firing.occurrence_start.date.pretty(),
        firing.occurrence_start.time.pretty12()
    );
    if !event.location.is_empty() {
        body.push_str(&format!("Location: {}\n", event.location));
    }
    if !event.description.is_empty() {
        body.push_str(&format!("\n{}\n", event.description));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::{Date, TimeZone};
    use crate::itip::parse_itip;
    use crate::model::Reminder;

    fn dt(day: u32, hour: u32) -> DateTime {
        DateTime::at(Date::new(2026, 12, day).unwrap(), hour, 0)
    }

    fn event() -> Event {
        let mut e = Event::new(
            "uid-1@example.com",
            "cal",
            "Planning",
            dt(20, 9),
            dt(20, 10),
        );
        e.timezone = TimeZone::utc();
        e.organizer = "me@example.com".into();
        e.attendees = vec!["jane@example.com".into(), "bob@example.com".into()];
        e.sequence = 2;
        e
    }

    fn calendar() -> Calendar {
        Calendar::new("cal", "Work", "#3366cc")
    }

    #[test]
    fn address_partition_reports_name_only_attendees() {
        let (good, bad) = partition_addresses(&[
            "Jane@Example.com".into(),
            "mailto:jane@example.com".into(),
            "Front Desk".into(),
            "not-an-address".into(),
            "a@b@c.example".into(),
        ]);
        assert_eq!(good, vec!["jane@example.com"]);
        assert_eq!(bad.len(), 3);
        assert!(is_plausible_address("a.b+tag@sub.example.com"));
        assert!(!is_plausible_address("a@.example.com"));
        assert!(!is_plausible_address("a b@example.com"));
    }

    #[test]
    fn minor_edit_sends_nothing_and_keeps_sequence() {
        let old = event();
        let mut new = old.clone();
        new.description = "bring notes".into();
        new.reminders = vec![Reminder::display(15)];
        let plan = plan_outbound(Some(&old), &new, "me@example.com").unwrap();
        assert!(!plan.significant);
        assert_eq!(plan.sequence, 2);
        assert!(plan.to_send().is_empty());
        assert!(plan
            .recipients
            .iter()
            .all(|r| r.action == OutboundAction::NoSend));
    }

    #[test]
    fn significant_edit_updates_kept_invites_added_cancels_removed() {
        let old = event();
        let mut new = old.clone();
        new.start = dt(20, 11);
        new.end = dt(20, 12);
        new.attendees = vec!["jane@example.com".into(), "kim@example.com".into()];
        let plan = plan_outbound(Some(&old), &new, "me@example.com").unwrap();
        assert!(plan.significant);
        assert_eq!(plan.sequence, 3);
        let by = |a: &str| {
            plan.recipients
                .iter()
                .find(|r| r.address == a)
                .map(|r| r.action)
        };
        assert_eq!(by("jane@example.com"), Some(OutboundAction::Update));
        assert_eq!(by("kim@example.com"), Some(OutboundAction::Invite));
        assert_eq!(by("bob@example.com"), Some(OutboundAction::Cancel));
        let docs = documents_for_plan(&calendar(), &new, &plan, dt(18, 12)).unwrap();
        assert_eq!(docs.len(), 3);
        let cancel = docs.iter().find(|d| d.0 == "bob@example.com").unwrap();
        assert_eq!(cancel.1, ItipMethod::Cancel);
        assert!(cancel.2.contains("METHOD:CANCEL"));
        assert!(cancel.2.contains("SEQUENCE:3"));
        assert!(cancel.2.contains("STATUS:CANCELLED"));
        // The cancel names the removed attendee too.
        assert!(cancel.2.contains("bob@example.com"));
        let request = docs.iter().find(|d| d.0 == "jane@example.com").unwrap();
        assert!(request.2.contains("METHOD:REQUEST"));
        assert!(request.2.contains("PARTSTAT=NEEDS-ACTION"));
        // Our own REQUEST parses back through inbound iTIP.
        let msg = parse_itip(&request.2, "cal").unwrap();
        assert_eq!(msg.method, Some(ItipMethod::Request));
    }

    #[test]
    fn first_send_and_cancellation_plans() {
        let e = event();
        let plan = plan_outbound(None, &e, "me@example.com").unwrap();
        assert_eq!(plan.sequence, 2);
        assert!(plan
            .recipients
            .iter()
            .all(|r| r.action == OutboundAction::Invite));
        let mut cancelled = e.clone();
        cancelled.status = EventStatus::Cancelled;
        cancelled.attendees = vec!["jane@example.com".into()];
        let plan = plan_outbound(Some(&e), &cancelled, "me@example.com").unwrap();
        assert_eq!(plan.sequence, 3);
        // Bob was removed in the same edit; he still hears.
        assert_eq!(plan.to_send().len(), 2);
        assert!(plan
            .to_send()
            .iter()
            .all(|r| r.action == OutboundAction::Cancel));
        // Non-organizer cannot send updates.
        assert!(plan_outbound(Some(&e), &cancelled, "mallory@example.net").is_err());
    }

    #[test]
    fn counter_decline_add_publish_documents() {
        let e = event();
        let attendee = Attendee::new("jane@example.com");
        let counter = build_counter_document(
            &calendar(),
            &e,
            &attendee,
            dt(20, 13),
            dt(20, 14),
            Some("afternoon works better"),
            dt(18, 12),
        )
        .unwrap();
        assert!(counter.contains("METHOD:COUNTER"));
        assert!(counter.contains("SEQUENCE:2"));
        assert!(counter.contains("COMMENT:afternoon works better"));
        assert!(counter.contains("20261220T130000"));
        // Identical time is not a counter.
        assert!(build_counter_document(
            &calendar(),
            &e,
            &attendee,
            e.start,
            e.end,
            None,
            dt(18, 12)
        )
        .is_err());
        let decline =
            build_decline_counter_document(&calendar(), &e, &attendee, Some("no"), dt(18, 12))
                .unwrap();
        assert!(decline.contains("METHOD:DECLINECOUNTER"));
        let publish = build_publish_document(&calendar(), &e, dt(18, 12)).unwrap();
        assert!(publish.contains("METHOD:PUBLISH"));
        assert!(!publish.contains("RSVP=TRUE"));
        let mut occurrence = e.clone();
        occurrence.recurrence_id = Some(dt(21, 9));
        occurrence.start = dt(21, 9);
        occurrence.end = dt(21, 10);
        let add = build_add_document(&calendar(), &occurrence, dt(18, 12)).unwrap();
        assert!(add.contains("METHOD:ADD"));
        assert!(add.contains("RECURRENCE-ID"));
        assert!(build_add_document(&calendar(), &e, dt(18, 12)).is_err());
    }

    #[test]
    fn cancel_one_occurrence_keeps_series() {
        let mut e = event();
        e.recurrence = Some(crate::model::RecurrenceRule::new(
            crate::model::Frequency::Weekly,
        ));
        let doc = build_cancel_occurrence_document(&calendar(), &e, dt(27, 9), dt(18, 12)).unwrap();
        assert!(doc.contains("METHOD:CANCEL"));
        assert!(doc.contains("RECURRENCE-ID"));
        assert!(doc.contains("SEQUENCE:3"));
        assert!(doc.contains("STATUS:CANCELLED"));
        assert!(!doc.contains("RRULE"));
    }

    #[test]
    fn request_status_round_trip_and_table() {
        let status = parse_request_status("3.7;Invalid Calendar User").unwrap();
        assert!(status.is_client_error());
        assert_eq!(status.description, "Invalid Calendar User");
        let built = RequestStatus::new("2.0", None).unwrap();
        assert_eq!(built.to_ics_line(), "REQUEST-STATUS:2.0;Success");
        assert!(parse_request_status("9.9;nope").is_none());
        assert!(parse_request_status("2;nope").is_none());
        let escaped = parse_request_status("5.1;Service unavailable\\; retry").unwrap();
        assert_eq!(escaped.description, "Service unavailable; retry");
        assert_eq!(
            known_status_description("3.14"),
            Some("Unsupported capability")
        );
    }

    #[test]
    fn scheduling_discovery_parse_same_origin_only() {
        let base = ServerUrl::parse("https://dav.example.com/cal/").unwrap();
        let req = scheduling_discovery_request("https://dav.example.com/principals/me/".into());
        assert!(req.body.contains("schedule-outbox-URL"));
        let xml = r#"<?xml version="1.0"?>
        <d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
        <d:response><d:href>/principals/me/</d:href><d:propstat><d:prop>
        <c:schedule-inbox-URL><d:href>/inbox/me/</d:href></c:schedule-inbox-URL>
        <c:schedule-outbox-URL><d:href>https://evil.example.net/outbox/</d:href></c:schedule-outbox-URL>
        <c:calendar-user-address-set><d:href>mailto:me@example.com</d:href></c:calendar-user-address-set>
        <c:calendar-user-type>INDIVIDUAL</c:calendar-user-type>
        </d:prop></d:propstat></d:response></d:multistatus>"#;
        let endpoints = parse_scheduling_discovery(xml, &base).unwrap();
        assert_eq!(
            endpoints.inbox_url.as_deref(),
            Some("https://dav.example.com/inbox/me/")
        );
        // Foreign-origin outbox refused.
        assert!(endpoints.outbox_url.is_none());
        assert_eq!(endpoints.user_addresses, vec!["me@example.com"]);
        assert_eq!(endpoints.user_type.as_deref(), Some("INDIVIDUAL"));
    }

    #[test]
    fn freebusy_query_and_schedule_post_requests() {
        let req = freebusy_query_request(
            "https://dav.example.com/outbox/".into(),
            "me@example.com",
            &["jane@example.com".into()],
            dt(20, 0),
            dt(21, 0),
            dt(18, 12),
        )
        .unwrap();
        assert_eq!(req.method, "REPORT");
        assert!(req.body.contains("METHOD:REQUEST"));
        assert!(req.body.contains("BEGIN:VFREEBUSY"));
        assert!(req
            .headers
            .iter()
            .any(|(k, v)| k == "Recipient" && v == "mailto:jane@example.com"));
        assert!(freebusy_query_request(
            "https://dav.example.com/outbox/".into(),
            "me@example.com",
            &["nope".into()],
            dt(20, 0),
            dt(21, 0),
            dt(18, 12)
        )
        .is_err());
        let ics = build_publish_document(&calendar(), &event(), dt(18, 12)).unwrap();
        let post = schedule_post_request(
            "https://dav.example.com/outbox/".into(),
            "me@example.com",
            &["jane@example.com".into()],
            &ics,
        )
        .unwrap();
        assert_eq!(post.method, "POST");
        assert!(schedule_post_request(
            "https://dav.example.com/outbox/".into(),
            "me@example.com",
            &["jane@example.com".into()],
            "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"
        )
        .is_err());
    }

    #[test]
    fn schedule_response_with_freebusy_payload() {
        let xml = r#"<c:schedule-response xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
        <c:response><c:recipient><d:href>mailto:jane@example.com</d:href></c:recipient>
        <c:request-status>2.0;Success</c:request-status>
        <c:calendar-data>BEGIN:VCALENDAR&#13;
VERSION:2.0&#13;
METHOD:REPLY&#13;
BEGIN:VFREEBUSY&#13;
DTSTAMP:20261218T120000Z&#13;
DTSTART:20261220T000000Z&#13;
DTEND:20261221T000000Z&#13;
ATTENDEE:mailto:jane@example.com&#13;
FREEBUSY;FBTYPE=BUSY:20261220T090000Z/20261220T100000Z&#13;
END:VFREEBUSY&#13;
END:VCALENDAR&#13;
</c:calendar-data></c:response>
        <c:response><c:recipient><d:href>mailto:bob@example.com</d:href></c:recipient>
        <c:request-status>3.7;Invalid Calendar User</c:request-status>
        <d:responsedescription>No such user</d:responsedescription></c:response>
        </c:schedule-response>"#;
        let results = parse_schedule_response(xml).unwrap();
        assert_eq!(results.len(), 2);
        assert!(results[0].delivered());
        assert!(!results[1].delivered());
        assert_eq!(results[1].description.as_deref(), Some("No such user"));
        let (docs, errors) = freebusy_from_schedule_response(&results);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].0, "jane@example.com");
        assert_eq!(docs[0].1.periods.len(), 1);
    }

    #[test]
    fn attendee_scheduling_params_round_trip() {
        let attendee = Attendee::new("jane@example.com");
        let scheduling = AttendeeScheduling {
            agent: Some(ScheduleAgent::Client),
            status: RequestStatus::new("2.0", None),
            force_send: true,
        };
        let line = attendee_line_with_scheduling(&attendee, &scheduling);
        assert!(line.contains("SCHEDULE-AGENT=CLIENT"), "{line}");
        assert!(line.ends_with(":mailto:jane@example.com"), "{line}");
        let parsed = parse_attendee_scheduling(&line);
        assert_eq!(parsed.agent, Some(ScheduleAgent::Client));
        assert!(parsed.force_send);
        assert!(schedule_tag_header("abc123").is_ok());
        assert!(schedule_tag_header("bad\r\nInjected: x").is_err());
    }

    #[test]
    fn valarm_details_parse_and_validate() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u1\r\n\
                   BEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-PT15M\r\n\
                   SUMMARY:Soon\\, soon\r\nDESCRIPTION:Bring notes\r\n\
                   ATTENDEE:mailto:jane@example.com\r\nATTENDEE:mailto:bob@example.com\r\n\
                   END:VALARM\r\n\
                   BEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER:-PT5M\r\n\
                   ATTACH:javascript:alert(1)\r\nEND:VALARM\r\n\
                   END:VEVENT\r\nEND:VCALENDAR\r\n";
        let details = parse_valarm_details(ics);
        assert_eq!(details.len(), 2);
        assert_eq!(details[0].attendees.len(), 2);
        assert_eq!(details[0].summary.as_deref(), Some("Soon, soon"));
        assert!(validate_alarm_detail(ReminderAction::Email, &details[0]).is_empty());
        assert_eq!(
            validate_alarm_detail(ReminderAction::Audio, &details[1]).len(),
            1
        );
        let orphan = AlarmDetail {
            action: Some(ReminderAction::Email),
            ..AlarmDetail::default()
        };
        assert_eq!(
            validate_alarm_detail(ReminderAction::Email, &orphan).len(),
            2
        );
        assert!(safe_attach_uri("https://example.com/bell.mp3"));
        assert!(!safe_attach_uri("data:audio/mp3;base64,AAAA"));
    }

    #[test]
    fn email_alarm_plan_dedupes_and_suppresses_cancelled() {
        let mut e = event();
        e.reminders = vec![Reminder {
            trigger: crate::model::ReminderTrigger::Relative { minutes_before: 15 },
            action: ReminderAction::Email,
            repeat: None,
        }];
        let detail = AlarmDetail {
            action: Some(ReminderAction::Email),
            trigger: "-PT15M".into(),
            summary: Some("Planning soon".into()),
            description: None,
            attendees: vec!["jane@example.com".into()],
            attach: None,
            repeat: None,
            duration: None,
        };
        let due = ReminderDue {
            event_id: e.id.clone(),
            title: e.title.clone(),
            occurrence_start: dt(20, 9),
            trigger: dt(20, 8).add_minutes(45),
            minutes_before: 15,
            absolute: false,
            action: ReminderAction::Email,
            repeat_index: 0,
            repeat_count: 0,
        };
        let plan = plan_email_alarms(
            &e,
            std::slice::from_ref(&detail),
            &[due.clone(), due.clone()],
            "me@example.com",
        );
        assert_eq!(plan.drafts.len(), 1);
        assert_eq!(plan.suppressed, 1);
        assert_eq!(plan.drafts[0].subject, "Planning soon");
        assert_eq!(plan.drafts[0].to, vec!["jane@example.com"]);
        e.status = EventStatus::Cancelled;
        let plan = plan_email_alarms(&e, &[detail], &[due], "me@example.com");
        assert!(plan.drafts.is_empty());
        assert_eq!(plan.suppressed, 1);
    }
}

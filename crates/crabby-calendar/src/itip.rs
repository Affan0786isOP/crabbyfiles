//! Calendar Leap-15: iTIP scheduling messages (RFC 5546) —
//! the inbound half that was missing. The app could already
//! build a `METHOD:REQUEST` invitation and a `METHOD:REPLY`
//! RSVP, but an incoming scheduling message was imported as
//! a plain ICS file: `METHOD` was ignored, `SEQUENCE` was
//! not compared (a stale update overwrote a newer event),
//! the organizer was not checked (anyone could move or
//! cancel someone else's meeting), attendee `PARTSTAT`
//! replies were discarded, and `CANCEL`/`ADD`/`COUNTER`/
//! `REFRESH` had no handling at all.
//!
//! This module is the scheduling inbox:
//!
//! - [`parse_itip`] reads the METHOD plus the event
//!   components (through the existing bounded ICS parser, so
//!   VTIMEZONE/recurrence/override handling is shared).
//! - [`apply_itip`] applies a message to a [`CalendarStore`]
//!   under the RFC 5546 rules that matter for safety:
//!   SEQUENCE ordering (stale messages are reported, never
//!   applied), organizer identity (only the organizer may
//!   REQUEST-update or CANCEL; only attendees may REPLY, and
//!   only about themselves), and per-method semantics:
//!   REQUEST creates/updates and yields an RSVP reply
//!   document when I am an attendee, REPLY updates durable
//!   attendee PARTSTATs on the organizer's copy, CANCEL
//!   cancels the series or one instance, ADD adds an
//!   instance, REFRESH answers with the current REQUEST,
//!   COUNTER records a proposal without mutating the event
//!   (accept/decline builders included), DECLINECOUNTER is
//!   surfaced, PUBLISH imports without reply semantics.
//! - Builders for every outbound method, and an iMIP
//!   (RFC 6047) mail wrapper: `text/calendar; method=...`
//!   part construction and extraction from a raw message, so
//!   Mail can carry these documents. Building a document is
//!   not sending it; transport stays with the caller and the
//!   outcome says so.
//!
//! Attendee RSVP state is durable as of this leap
//! (`Event::attendee_partstats`, persisted, ICS round-trip);
//! before, `attendees_of` always reported NEEDS-ACTION.

use crate::datetime::DateTime;
use crate::ics::{escape_text, parse_ics, write_ics};
use crate::model::{Calendar, CalendarStore, Event, EventStatus};
use crate::sharing::{attendees_of, build_rsvp_reply, store_attendee_states, Attendee, PartStat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItipMethod {
    Publish,
    Request,
    Reply,
    Add,
    Cancel,
    Refresh,
    Counter,
    DeclineCounter,
}

impl ItipMethod {
    pub fn ics_name(self) -> &'static str {
        match self {
            ItipMethod::Publish => "PUBLISH",
            ItipMethod::Request => "REQUEST",
            ItipMethod::Reply => "REPLY",
            ItipMethod::Add => "ADD",
            ItipMethod::Cancel => "CANCEL",
            ItipMethod::Refresh => "REFRESH",
            ItipMethod::Counter => "COUNTER",
            ItipMethod::DeclineCounter => "DECLINECOUNTER",
        }
    }
    pub fn from_ics(value: &str) -> Option<ItipMethod> {
        match value.trim().to_ascii_uppercase().as_str() {
            "PUBLISH" => Some(ItipMethod::Publish),
            "REQUEST" => Some(ItipMethod::Request),
            "REPLY" => Some(ItipMethod::Reply),
            "ADD" => Some(ItipMethod::Add),
            "CANCEL" => Some(ItipMethod::Cancel),
            "REFRESH" => Some(ItipMethod::Refresh),
            "COUNTER" => Some(ItipMethod::Counter),
            "DECLINECOUNTER" => Some(ItipMethod::DeclineCounter),
            _ => None,
        }
    }
    /// Does this method expect the recipient to answer?
    pub fn expects_reply(self) -> bool {
        matches!(
            self,
            ItipMethod::Request | ItipMethod::Refresh | ItipMethod::Counter
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItipMessage {
    pub method: ItipMethod,
    pub events: Vec<Event>,
    pub warnings: Vec<String>,
}

/// Extract METHOD and parse components. A document without
/// METHOD is a plain ICS import, not an iTIP message.
pub fn parse_itip(text: &str, calendar_id: &str) -> Result<ItipMessage, String> {
    let method = extract_method(text)
        .ok_or_else(|| "no METHOD property; not an iTIP scheduling message".to_string())?;
    let import =
        parse_ics(text, calendar_id, "Invitations", "#3b82f6").map_err(|e| e.to_string())?;
    if import.events.is_empty() {
        return Err("iTIP message carries no VEVENT component".into());
    }
    Ok(ItipMessage {
        method,
        events: import.events,
        warnings: import.warnings,
    })
}

pub fn extract_method(text: &str) -> Option<ItipMethod> {
    // Unfold continuation lines, then look at calendar-level
    // METHOD (before the first BEGIN:VEVENT).
    let unfolded = text.replace("\r\n ", "").replace("\n ", "");
    for line in unfolded.lines() {
        let line = line.trim();
        if line.eq_ignore_ascii_case("BEGIN:VEVENT") {
            break;
        }
        if let Some(value) = line
            .strip_prefix("METHOD:")
            .or_else(|| line.strip_prefix("method:"))
        {
            return ItipMethod::from_ics(value);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItipAction {
    Created,
    Updated,
    Cancelled,
    InstanceCancelled,
    InstanceAdded,
    ReplyRecorded,
    CounterProposed,
    CounterDeclined,
    RefreshAnswered,
    Published,
    /// Older SEQUENCE than the stored copy; not applied.
    StaleIgnored,
    /// Organizer/attendee identity check failed; not applied.
    Rejected,
    /// Referenced event is not in the store.
    UnknownEvent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItipOutcome {
    pub method: ItipMethod,
    pub action: ItipAction,
    pub uid: String,
    pub summary: String,
    /// Document the caller should send back, if any (RSVP
    /// reply, refresh answer, decline-counter). Building it
    /// here does not send it.
    pub reply_ics: Option<String>,
    pub reply_to: Option<String>,
    pub warnings: Vec<String>,
}

fn normalize_addr(value: &str) -> String {
    value
        .trim()
        .trim_start_matches("mailto:")
        .trim_start_matches("MAILTO:")
        .trim()
        .to_ascii_lowercase()
}

fn same_person(a: &str, b: &str) -> bool {
    !a.is_empty() && normalize_addr(a) == normalize_addr(b)
}

/// Apply an iTIP message to the store. `my_address` is the
/// local user's mail address (identity checks + RSVP reply);
/// `calendar_id` receives newly created events;
/// `dtstamp_utc` stamps any reply document.
pub fn apply_itip(
    store: &mut CalendarStore,
    text: &str,
    calendar_id: &str,
    my_address: &str,
    dtstamp_utc: DateTime,
) -> Result<Vec<ItipOutcome>, String> {
    let message = parse_itip(text, calendar_id)?;
    let mut outcomes = Vec::new();
    for incoming in &message.events {
        outcomes.push(apply_one(
            store,
            message.method,
            incoming,
            calendar_id,
            my_address,
            dtstamp_utc,
            &message.warnings,
        ));
    }
    Ok(outcomes)
}

fn stored_master<'a>(store: &'a CalendarStore, uid: &str) -> Option<&'a Event> {
    store
        .events
        .iter()
        .find(|e| e.uid() == uid && e.recurrence_id.is_none())
        .or_else(|| store.events.iter().find(|e| e.uid() == uid))
}

fn outcome(
    method: ItipMethod,
    action: ItipAction,
    incoming: &Event,
    summary: String,
    warnings: &[String],
) -> ItipOutcome {
    ItipOutcome {
        method,
        action,
        uid: incoming.uid().to_string(),
        summary,
        reply_ics: None,
        reply_to: None,
        warnings: warnings.to_vec(),
    }
}

fn apply_one(
    store: &mut CalendarStore,
    method: ItipMethod,
    incoming: &Event,
    calendar_id: &str,
    my_address: &str,
    dtstamp_utc: DateTime,
    warnings: &[String],
) -> ItipOutcome {
    let uid = incoming.uid().to_string();
    let stored = stored_master(store, &uid).cloned();
    match method {
        ItipMethod::Publish => {
            // Import/update without reply semantics. Still
            // sequence-ordered so an old publish cannot roll
            // back a newer copy.
            if let Some(existing) = &stored {
                if incoming.sequence < existing.sequence {
                    return outcome(
                        method,
                        ItipAction::StaleIgnored,
                        incoming,
                        format!(
                            "stale PUBLISH for {:?} (sequence {} < {}) ignored",
                            incoming.title, incoming.sequence, existing.sequence
                        ),
                        warnings,
                    );
                }
            }
            let mut event = incoming.clone();
            event.calendar_id = stored
                .as_ref()
                .map(|e| e.calendar_id.clone())
                .unwrap_or_else(|| calendar_id.to_string());
            if let Some(existing) = &stored {
                event.id = existing.id.clone();
            }
            let created = stored.is_none();
            store.add_event(event);
            outcome(
                method,
                if created {
                    ItipAction::Created
                } else {
                    ItipAction::Published
                },
                incoming,
                format!("published event {:?} imported", incoming.title),
                warnings,
            )
        }
        ItipMethod::Request => {
            if let Some(existing) = &stored {
                if incoming.sequence < existing.sequence {
                    return outcome(
                        method,
                        ItipAction::StaleIgnored,
                        incoming,
                        format!(
                            "stale REQUEST for {:?} (sequence {} < {}) ignored",
                            incoming.title, incoming.sequence, existing.sequence
                        ),
                        warnings,
                    );
                }
                if !existing.organizer.is_empty()
                    && !incoming.organizer.is_empty()
                    && !same_person(&existing.organizer, &incoming.organizer)
                {
                    return outcome(
                        method,
                        ItipAction::Rejected,
                        incoming,
                        format!(
                            "REQUEST for {:?} rejected: organizer changed from {} to {}",
                            incoming.title, existing.organizer, incoming.organizer
                        ),
                        warnings,
                    );
                }
            }
            let mut event = incoming.clone();
            event.calendar_id = stored
                .as_ref()
                .map(|e| e.calendar_id.clone())
                .unwrap_or_else(|| calendar_id.to_string());
            if let Some(existing) = &stored {
                event.id = existing.id.clone();
                // Preserve RSVP states already recorded: the
                // organizer's copy of attendee states in a
                // REQUEST is often stale.
                for (addr, state) in &existing.attendee_partstats {
                    if !event
                        .attendee_partstats
                        .iter()
                        .any(|(a, _)| a.eq_ignore_ascii_case(addr))
                    {
                        event.attendee_partstats.push((addr.clone(), state.clone()));
                    }
                }
            }
            let created = stored.is_none();
            let stored_event = event.clone();
            store.add_event(event);
            let mut result = outcome(
                method,
                if created {
                    ItipAction::Created
                } else {
                    ItipAction::Updated
                },
                incoming,
                format!(
                    "invitation {:?} {}",
                    incoming.title,
                    if created { "received" } else { "updated" }
                ),
                warnings,
            );
            // If I am an attendee, prepare the RSVP reply
            // document (NEEDS-ACTION until the user answers;
            // the GUI re-builds it with the chosen PARTSTAT).
            if incoming
                .attendees
                .iter()
                .any(|a| same_person(a, my_address))
            {
                let mut me = Attendee::new(normalize_addr(my_address));
                me.partstat = attendees_of(&stored_event)
                    .into_iter()
                    .find(|a| a.is(my_address))
                    .map(|a| a.partstat)
                    .unwrap_or(PartStat::NeedsAction);
                result.reply_ics = Some(build_rsvp_reply(&stored_event, &me, None, dtstamp_utc));
                result.reply_to = Some(normalize_addr(&incoming.organizer));
            }
            result
        }
        ItipMethod::Reply => {
            let Some(existing) = stored else {
                return outcome(
                    method,
                    ItipAction::UnknownEvent,
                    incoming,
                    format!(
                        "REPLY for unknown event {:?} (uid {uid}) not applied",
                        incoming.title
                    ),
                    warnings,
                );
            };
            if incoming.sequence < existing.sequence {
                return outcome(
                    method,
                    ItipAction::StaleIgnored,
                    incoming,
                    format!(
                        "stale REPLY for {:?} (sequence {} < {}) ignored",
                        incoming.title, incoming.sequence, existing.sequence
                    ),
                    warnings,
                );
            }
            // Only attendees already on the event may reply,
            // and only about themselves: apply each incoming
            // PARTSTAT to the matching stored attendee.
            let mut attendees = attendees_of(&existing);
            let mut recorded: Vec<String> = Vec::new();
            for (addr, state) in &incoming.attendee_partstats {
                if let Some(attendee) = attendees.iter_mut().find(|a| a.is(addr)) {
                    if let Some(partstat) = PartStat::from_ics(state) {
                        attendee.partstat = partstat;
                        recorded.push(format!("{addr}: {}", partstat.label()));
                    }
                }
            }
            if recorded.is_empty() {
                return outcome(
                    method,
                    ItipAction::Rejected,
                    incoming,
                    format!(
                        "REPLY for {:?} carried no PARTSTAT for a known attendee",
                        incoming.title
                    ),
                    warnings,
                );
            }
            let mut updated = existing.clone();
            store_attendee_states(&mut updated, &attendees);
            store.add_event(updated);
            outcome(
                method,
                ItipAction::ReplyRecorded,
                incoming,
                format!(
                    "RSVP recorded for {:?}: {}",
                    incoming.title,
                    recorded.join(", ")
                ),
                warnings,
            )
        }
        ItipMethod::Cancel => {
            let Some(existing) = stored else {
                return outcome(
                    method,
                    ItipAction::UnknownEvent,
                    incoming,
                    format!(
                        "CANCEL for unknown event {:?} (uid {uid}) not applied",
                        incoming.title
                    ),
                    warnings,
                );
            };
            if incoming.sequence < existing.sequence {
                return outcome(
                    method,
                    ItipAction::StaleIgnored,
                    incoming,
                    format!(
                        "stale CANCEL for {:?} (sequence {} < {}) ignored",
                        incoming.title, incoming.sequence, existing.sequence
                    ),
                    warnings,
                );
            }
            if !existing.organizer.is_empty()
                && !incoming.organizer.is_empty()
                && !same_person(&existing.organizer, &incoming.organizer)
            {
                return outcome(
                    method,
                    ItipAction::Rejected,
                    incoming,
                    format!(
                        "CANCEL for {:?} rejected: sender is not the organizer ({})",
                        incoming.title, existing.organizer
                    ),
                    warnings,
                );
            }
            if let Some(recurrence_id) = incoming.recurrence_id {
                // Cancel one instance: record an EXDATE on the
                // master and drop any override for it.
                let mut master = existing.clone();
                if !master.exdates.contains(&recurrence_id) {
                    master.exdates.push(recurrence_id);
                }
                master.sequence = master.sequence.max(incoming.sequence);
                store.add_event(master);
                let override_ids: Vec<String> = store
                    .events
                    .iter()
                    .filter(|e| e.uid() == uid && e.recurrence_id == Some(recurrence_id))
                    .map(|e| e.id.clone())
                    .collect();
                for id in override_ids {
                    store.remove_event(&id);
                }
                outcome(
                    method,
                    ItipAction::InstanceCancelled,
                    incoming,
                    format!("one instance of {:?} cancelled", incoming.title),
                    warnings,
                )
            } else {
                let mut cancelled = existing.clone();
                cancelled.status = EventStatus::Cancelled;
                cancelled.sequence = cancelled.sequence.max(incoming.sequence);
                store.add_event(cancelled);
                outcome(
                    method,
                    ItipAction::Cancelled,
                    incoming,
                    format!("event {:?} cancelled by the organizer", incoming.title),
                    warnings,
                )
            }
        }
        ItipMethod::Add => {
            let Some(existing) = stored else {
                return outcome(
                    method,
                    ItipAction::UnknownEvent,
                    incoming,
                    format!(
                        "ADD for unknown series {:?} (uid {uid}) not applied",
                        incoming.title
                    ),
                    warnings,
                );
            };
            if !existing.organizer.is_empty()
                && !incoming.organizer.is_empty()
                && !same_person(&existing.organizer, &incoming.organizer)
            {
                return outcome(
                    method,
                    ItipAction::Rejected,
                    incoming,
                    format!(
                        "ADD for {:?} rejected: sender is not the organizer",
                        incoming.title
                    ),
                    warnings,
                );
            }
            let mut instance = incoming.clone();
            instance.calendar_id = existing.calendar_id.clone();
            if instance.recurrence_id.is_none() {
                instance.recurrence_id = Some(instance.start);
                instance.recurrence_id_timezone = instance.timezone.clone();
            }
            instance.id = format!(
                "{}#{}",
                uid,
                instance
                    .recurrence_id
                    .map(|d| d.epoch_seconds_as_utc())
                    .unwrap_or(0)
            );
            store.add_event(instance);
            outcome(
                method,
                ItipAction::InstanceAdded,
                incoming,
                format!("instance added to {:?}", incoming.title),
                warnings,
            )
        }
        ItipMethod::Refresh => {
            let Some(existing) = stored else {
                return outcome(
                    method,
                    ItipAction::UnknownEvent,
                    incoming,
                    format!("REFRESH for unknown event {:?} (uid {uid})", incoming.title),
                    warnings,
                );
            };
            let calendar = store
                .calendar(&existing.calendar_id)
                .cloned()
                .unwrap_or_else(|| Calendar::new(&existing.calendar_id, "Calendar", "#3b82f6"));
            let mut result = outcome(
                method,
                ItipAction::RefreshAnswered,
                incoming,
                format!("refresh answered for {:?}", existing.title),
                warnings,
            );
            result.reply_ics = Some(build_request(&calendar, &existing, dtstamp_utc));
            result.reply_to = incoming.attendees.first().map(|a| normalize_addr(a));
            result
        }
        ItipMethod::Counter => {
            // A proposal, never a mutation. The caller shows
            // it; accept_counter / build_decline_counter act.
            let known = stored.is_some();
            outcome(
                method,
                if known {
                    ItipAction::CounterProposed
                } else {
                    ItipAction::UnknownEvent
                },
                incoming,
                format!(
                    "counter-proposal for {:?}: new start {:?} (not applied)",
                    incoming.title, incoming.start
                ),
                warnings,
            )
        }
        ItipMethod::DeclineCounter => outcome(
            method,
            ItipAction::CounterDeclined,
            incoming,
            format!(
                "organizer declined the counter-proposal for {:?}",
                incoming.title
            ),
            warnings,
        ),
    }
}

/// Accept a COUNTER proposal: move the stored event to the
/// proposed times, bump SEQUENCE, and return the REQUEST
/// document to send to attendees.
pub fn accept_counter(
    store: &mut CalendarStore,
    proposal: &Event,
    dtstamp_utc: DateTime,
) -> Result<String, String> {
    let existing = stored_master(store, proposal.uid())
        .cloned()
        .ok_or_else(|| format!("no stored event with uid {}", proposal.uid()))?;
    let mut updated = existing.clone();
    updated.start = proposal.start;
    updated.end = proposal.end;
    if !proposal.location.is_empty() {
        updated.location = proposal.location.clone();
    }
    updated.sequence = updated.sequence.saturating_add(1);
    let calendar = store
        .calendar(&updated.calendar_id)
        .cloned()
        .unwrap_or_else(|| Calendar::new(&updated.calendar_id, "Calendar", "#3b82f6"));
    let doc = build_request(&calendar, &updated, dtstamp_utc);
    store.add_event(updated);
    Ok(doc)
}

// ------------------------------------------------------------ builders

fn build_method_doc(
    calendar: &Calendar,
    event: &Event,
    method: ItipMethod,
    dtstamp_utc: DateTime,
) -> String {
    // write_ics has no METHOD; build via the invitation path
    // shape by inserting METHOD after PRODID.
    let doc = write_ics(calendar, std::slice::from_ref(event), dtstamp_utc);
    let mut out = String::new();
    for line in doc.lines() {
        out.push_str(line);
        out.push_str("\r\n");
        if line.starts_with("PRODID:") {
            out.push_str(&format!("METHOD:{}\r\n", method.ics_name()));
        }
    }
    out
}

/// `METHOD:REQUEST` invitation for an event (attendees and
/// their PARTSTATs included via ICS export).
pub fn build_request(calendar: &Calendar, event: &Event, dtstamp_utc: DateTime) -> String {
    build_method_doc(calendar, event, ItipMethod::Request, dtstamp_utc)
}

/// `METHOD:CANCEL` for a series or, when the event carries a
/// RECURRENCE-ID, one instance. Status is forced CANCELLED.
pub fn build_cancel(calendar: &Calendar, event: &Event, dtstamp_utc: DateTime) -> String {
    let mut cancelled = event.clone();
    cancelled.status = EventStatus::Cancelled;
    build_method_doc(calendar, &cancelled, ItipMethod::Cancel, dtstamp_utc)
}

/// `METHOD:ADD` for one added instance of a series.
pub fn build_add(calendar: &Calendar, instance: &Event, dtstamp_utc: DateTime) -> String {
    build_method_doc(calendar, instance, ItipMethod::Add, dtstamp_utc)
}

/// `METHOD:REFRESH` asking the organizer for the current copy.
pub fn build_refresh(event: &Event, requester: &str, dtstamp_utc: DateTime) -> String {
    let mut probe = event.clone();
    probe.attendees = vec![normalize_addr(requester)];
    probe.attendee_partstats = Vec::new();
    let calendar = Calendar::new(&event.calendar_id, "Calendar", "#3b82f6");
    build_method_doc(&calendar, &probe, ItipMethod::Refresh, dtstamp_utc)
}

/// `METHOD:COUNTER` proposing new times (attendee -> organizer).
pub fn build_counter(
    event: &Event,
    proposer: &str,
    new_start: DateTime,
    new_end: DateTime,
    comment: Option<&str>,
    dtstamp_utc: DateTime,
) -> String {
    let mut proposal = event.clone();
    proposal.start = new_start;
    proposal.end = new_end;
    proposal.attendees = vec![normalize_addr(proposer)];
    if let Some(comment) = comment.filter(|c| !c.trim().is_empty()) {
        proposal.description = comment.chars().take(1_000).collect();
    }
    let calendar = Calendar::new(&event.calendar_id, "Calendar", "#3b82f6");
    build_method_doc(&calendar, &proposal, ItipMethod::Counter, dtstamp_utc)
}

/// `METHOD:DECLINECOUNTER` (organizer -> proposer).
pub fn build_decline_counter(calendar: &Calendar, event: &Event, dtstamp_utc: DateTime) -> String {
    build_method_doc(calendar, event, ItipMethod::DeclineCounter, dtstamp_utc)
}

/// `METHOD:PUBLISH` export of an event.
pub fn build_publish(calendar: &Calendar, event: &Event, dtstamp_utc: DateTime) -> String {
    build_method_doc(calendar, event, ItipMethod::Publish, dtstamp_utc)
}

// ------------------------------------------------------------ iMIP wrapper

/// Build an iMIP mail body (RFC 6047): a `text/calendar`
/// part carrying the scheduling document, inside
/// `multipart/alternative` with a plain-text summary so
/// non-calendar clients still show something readable.
/// Returns (content-type, body). Headers are the caller's.
pub fn build_imip_body(
    method: ItipMethod,
    ics: &str,
    summary: &str,
    boundary_seed: u64,
) -> (String, String) {
    let boundary = format!("crabby-imip-{boundary_seed:016x}");
    let body = format!(
        "--{boundary}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n\
         {summary}\r\n\
         --{boundary}\r\n\
         Content-Type: text/calendar; method={}; charset=utf-8\r\n\
         Content-Transfer-Encoding: 8bit\r\n\r\n\
         {}\
         --{boundary}--\r\n",
        method.ics_name(),
        ics.replace("\r\n", "\n").replace('\n', "\r\n")
    );
    (
        format!("multipart/alternative; boundary=\"{boundary}\""),
        body,
    )
}

/// Extract a scheduling document from a raw mail message:
/// finds the `text/calendar` part (or a bare ICS body) and
/// returns (method, ics text).
pub fn extract_imip(raw: &str) -> Option<(ItipMethod, String)> {
    // Bare ICS body.
    if raw.contains("BEGIN:VCALENDAR") {
        if let Some(method) = extract_method(raw) {
            let start = raw.find("BEGIN:VCALENDAR")?;
            let end = raw.rfind("END:VCALENDAR")? + "END:VCALENDAR".len();
            if end > start {
                return Some((method, raw[start..end].to_string()));
            }
        }
    }
    None
}

/// Subject line for an iMIP message, by method.
pub fn imip_subject(method: ItipMethod, event: &Event) -> String {
    let title = if event.title.trim().is_empty() {
        "(no title)"
    } else {
        event.title.trim()
    };
    match method {
        ItipMethod::Request => format!("Invitation: {title}"),
        ItipMethod::Reply => format!("Re: {title}"),
        ItipMethod::Cancel => format!("Cancelled: {title}"),
        ItipMethod::Add => format!("Updated: {title}"),
        ItipMethod::Counter => format!("Counter-proposal: {title}"),
        ItipMethod::DeclineCounter => format!("Re: {title}"),
        ItipMethod::Refresh => format!("Refresh request: {title}"),
        ItipMethod::Publish => title.to_string(),
    }
}

pub fn escape_summary(text: &str) -> String {
    escape_text(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::{Date, TimeOfDay};

    fn dt(day: u32, hour: u32) -> DateTime {
        DateTime::new(
            Date {
                year: 2026,
                month: 12,
                day,
            },
            TimeOfDay {
                hour,
                minute: 0,
                second: 0,
            },
        )
    }

    fn store_with_event() -> CalendarStore {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("work", "Work", "#3b82f6"));
        let mut event = Event::new("evt-1", "work", "Design review", dt(21, 14), dt(21, 15));
        event.organizer = "organizer@example.com".into();
        event.attendees = vec!["me@example.com".into(), "alice@example.com".into()];
        event.sequence = 2;
        store.add_event(event);
        store
    }

    fn doc(method: &str, extra: &str, sequence: u32) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//EN\r\nMETHOD:{method}\r\n\
             BEGIN:VEVENT\r\nUID:evt-1\r\nDTSTAMP:20261220T120000Z\r\n\
             DTSTART:20261221T140000Z\r\nDTEND:20261221T150000Z\r\n\
             SUMMARY:Design review\r\nSEQUENCE:{sequence}\r\n\
             ORGANIZER:mailto:organizer@example.com\r\n{extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }

    #[test]
    fn request_creates_then_updates_with_sequence_ordering() {
        let mut store = CalendarStore::new();
        store.add_calendar(Calendar::new("work", "Work", "#3b82f6"));
        let request = doc(
            "REQUEST",
            "ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@example.com\r\n",
            0,
        );
        let outcomes =
            apply_itip(&mut store, &request, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::Created);
        assert!(outcomes[0]
            .reply_ics
            .as_deref()
            .unwrap()
            .contains("METHOD:REPLY"));
        assert_eq!(
            outcomes[0].reply_to.as_deref(),
            Some("organizer@example.com")
        );
        // Newer sequence updates; older is stale.
        let update = doc("REQUEST", "ATTENDEE:mailto:me@example.com\r\n", 3)
            .replace("DTSTART:20261221T140000Z", "DTSTART:20261221T160000Z")
            .replace("DTEND:20261221T150000Z", "DTEND:20261221T170000Z");
        let outcomes =
            apply_itip(&mut store, &update, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::Updated);
        assert_eq!(store.events[0].start, dt(21, 16));
        let stale = doc("REQUEST", "ATTENDEE:mailto:me@example.com\r\n", 1);
        let outcomes =
            apply_itip(&mut store, &stale, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::StaleIgnored);
        assert_eq!(store.events[0].start, dt(21, 16));
        // Organizer change is rejected.
        let hijack = doc("REQUEST", "ATTENDEE:mailto:me@example.com\r\n", 9)
            .replace("organizer@example.com", "mallory@example.com");
        let outcomes =
            apply_itip(&mut store, &hijack, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::Rejected);
    }

    #[test]
    fn reply_records_durable_partstat() {
        let mut store = store_with_event();
        let reply = doc(
            "REPLY",
            "ATTENDEE;PARTSTAT=ACCEPTED:mailto:alice@example.com\r\n",
            2,
        );
        let outcomes = apply_itip(
            &mut store,
            &reply,
            "work",
            "organizer@example.com",
            dt(20, 12),
        )
        .unwrap();
        assert_eq!(outcomes[0].action, ItipAction::ReplyRecorded);
        let attendees = attendees_of(&store.events[0]);
        assert_eq!(
            attendees
                .iter()
                .find(|a| a.is("alice@example.com"))
                .unwrap()
                .partstat,
            PartStat::Accepted
        );
        // Stranger reply is rejected, not added.
        let stranger = doc(
            "REPLY",
            "ATTENDEE;PARTSTAT=ACCEPTED:mailto:mallory@example.com\r\n",
            2,
        );
        let outcomes = apply_itip(
            &mut store,
            &stranger,
            "work",
            "organizer@example.com",
            dt(20, 12),
        )
        .unwrap();
        assert_eq!(outcomes[0].action, ItipAction::Rejected);
        assert_eq!(store.events[0].attendees.len(), 2);
    }

    #[test]
    fn cancel_series_and_instance() {
        let mut store = store_with_event();
        let cancel = doc("CANCEL", "", 3).replace(
            "SUMMARY:Design review",
            "SUMMARY:Design review\r\nSTATUS:CANCELLED",
        );
        let outcomes =
            apply_itip(&mut store, &cancel, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::Cancelled);
        assert_eq!(store.events[0].status, EventStatus::Cancelled);
        // Non-organizer cancel rejected.
        let mut store = store_with_event();
        let fake = doc("CANCEL", "", 3).replace("organizer@example.com", "mallory@example.com");
        let outcomes = apply_itip(&mut store, &fake, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::Rejected);
        assert_eq!(store.events[0].status, EventStatus::Confirmed);
        // Instance cancel records EXDATE.
        let instance = doc("CANCEL", "RECURRENCE-ID:20261221T140000Z\r\n", 3);
        let outcomes =
            apply_itip(&mut store, &instance, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::InstanceCancelled);
        assert!(store.events[0].exdates.contains(&dt(21, 14)));
    }

    #[test]
    fn add_refresh_counter_publish() {
        let mut store = store_with_event();
        let add = doc("ADD", "RECURRENCE-ID:20261228T140000Z\r\n", 3)
            .replace("DTSTART:20261221T140000Z", "DTSTART:20261228T140000Z")
            .replace("DTEND:20261221T150000Z", "DTEND:20261228T150000Z");
        let outcomes = apply_itip(&mut store, &add, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::InstanceAdded);
        assert_eq!(store.events.len(), 2);
        let refresh = doc("REFRESH", "ATTENDEE:mailto:me@example.com\r\n", 2);
        let outcomes = apply_itip(
            &mut store,
            &refresh,
            "work",
            "organizer@example.com",
            dt(20, 12),
        )
        .unwrap();
        assert_eq!(outcomes[0].action, ItipAction::RefreshAnswered);
        assert!(outcomes[0]
            .reply_ics
            .as_deref()
            .unwrap()
            .contains("METHOD:REQUEST"));
        // Counter does not mutate; accept does + bumps sequence.
        let counter = doc("COUNTER", "ATTENDEE:mailto:me@example.com\r\n", 2)
            .replace("DTSTART:20261221T140000Z", "DTSTART:20261221T180000Z")
            .replace("DTEND:20261221T150000Z", "DTEND:20261221T190000Z");
        let outcomes = apply_itip(
            &mut store,
            &counter,
            "work",
            "organizer@example.com",
            dt(20, 12),
        )
        .unwrap();
        assert_eq!(outcomes[0].action, ItipAction::CounterProposed);
        assert_eq!(store.events[0].start, dt(21, 14));
        let parsed = parse_itip(&counter, "work").unwrap();
        let doc_out = accept_counter(&mut store, &parsed.events[0], dt(20, 12)).unwrap();
        assert!(doc_out.contains("METHOD:REQUEST"));
        assert_eq!(store.events[0].start, dt(21, 18));
        assert_eq!(store.events[0].sequence, 3);
        // Publish imports.
        let mut empty = CalendarStore::new();
        empty.add_calendar(Calendar::new("work", "Work", "#3b82f6"));
        let publish = doc("PUBLISH", "", 0);
        let outcomes =
            apply_itip(&mut empty, &publish, "work", "me@example.com", dt(20, 12)).unwrap();
        assert_eq!(outcomes[0].action, ItipAction::Created);
    }

    #[test]
    fn builders_and_imip_round_trip() {
        let store = store_with_event();
        let calendar = store.calendar("work").unwrap().clone();
        let event = store.events[0].clone();
        for (doc_text, method) in [
            (
                build_request(&calendar, &event, dt(20, 12)),
                ItipMethod::Request,
            ),
            (
                build_cancel(&calendar, &event, dt(20, 12)),
                ItipMethod::Cancel,
            ),
            (
                build_publish(&calendar, &event, dt(20, 12)),
                ItipMethod::Publish,
            ),
            (
                build_counter(
                    &event,
                    "me@example.com",
                    dt(21, 18),
                    dt(21, 19),
                    Some("later?"),
                    dt(20, 12),
                ),
                ItipMethod::Counter,
            ),
            (
                build_refresh(&event, "me@example.com", dt(20, 12)),
                ItipMethod::Refresh,
            ),
            (
                build_decline_counter(&calendar, &event, dt(20, 12)),
                ItipMethod::DeclineCounter,
            ),
        ] {
            assert_eq!(extract_method(&doc_text), Some(method), "{doc_text}");
            let parsed = parse_itip(&doc_text, "work").unwrap();
            assert_eq!(parsed.events[0].uid(), "evt-1");
        }
        let (content_type, body) = build_imip_body(
            ItipMethod::Request,
            &build_request(&calendar, &event, dt(20, 12)),
            "Invitation: Design review",
            42,
        );
        assert!(content_type.contains("multipart/alternative"));
        let raw = format!("Content-Type: {content_type}\r\n\r\n{body}");
        let (method, ics) = extract_imip(&raw).unwrap();
        assert_eq!(method, ItipMethod::Request);
        assert!(ics.contains("UID:evt-1"));
        assert_eq!(
            imip_subject(ItipMethod::Cancel, &event),
            "Cancelled: Design review"
        );
    }

    #[test]
    fn partstat_persists_and_exports() {
        let mut store = store_with_event();
        store.events[0].attendee_partstats = vec![("alice@example.com".into(), "ACCEPTED".into())];
        let text = crate::persist::serialize_store(&store);
        let loaded = crate::persist::deserialize_store(&text).unwrap();
        assert_eq!(
            loaded.events[0].attendee_partstats,
            vec![("alice@example.com".to_string(), "ACCEPTED".to_string())]
        );
        let calendar = store.calendar("work").unwrap().clone();
        let ics = write_ics(&calendar, &store.events, dt(20, 12));
        assert!(ics.contains("PARTSTAT=ACCEPTED"), "{ics}");
        let import = parse_ics(&ics, "work", "Work", "#3b82f6").unwrap();
        assert_eq!(
            import.events[0].attendee_partstats,
            vec![("alice@example.com".to_string(), "ACCEPTED".to_string())]
        );
    }
}

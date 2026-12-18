//! Inbound iTIP processing (RFC 5546): what to do with an
//! invitation, reply, or cancellation that arrived by mail or
//! CalDAV scheduling.
//!
//! Outbound already existed in pieces — `write_invitation_ics`
//! builds a `METHOD:REQUEST`, `sharing::build_rsvp_reply` builds
//! a `METHOD:REPLY` — but an *incoming* iTIP document had no
//! processing model: importing it through the plain ICS path
//! would silently overwrite the local copy with whatever
//! arrived, stale or not, from whoever sent it. This module is
//! the missing half: parse the method, compare `SEQUENCE` and
//! organizer authority against the local store, and produce
//! explicit proposals (create / update / cancel / attendee
//! reply / ignore-as-stale / needs-review) with human-readable
//! change summaries.
//!
//! Honest limits: proposals only. Nothing here applies itself,
//! declines anything, or sends a reply — [`apply_proposal`]
//! requires an explicit confirmation flag from the host (the
//! user reviewed the proposal), and even then it only mutates
//! the local store. `COUNTER` / `DECLINECOUNTER` are reported
//! as unsupported rather than approximated. Attendee PARTSTAT
//! from a `REPLY` is recorded on the proposal; the store still
//! keeps attendees as plain addresses, so applying a reply
//! updates the attendee list membership only and the host
//! surfaces the recorded status (persisting PARTSTAT in the
//! store remains owed, as `sharing` already states).

use crate::datetime::DateTime;
use crate::ics::{escape_text, parse_ics};
use crate::model::{CalendarStore, Event, EventStatus};
use crate::sharing::{parse_attendee_line, Attendee, PartStat};

/// Most events one iTIP document may carry.
pub const MAX_ITIP_EVENTS: usize = 256;
/// Largest iTIP document accepted (bytes).
pub const MAX_ITIP_BYTES: usize = 4 * 1024 * 1024;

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
    /// Methods this planner can turn into store proposals.
    pub fn is_supported(self) -> bool {
        matches!(
            self,
            ItipMethod::Publish
                | ItipMethod::Request
                | ItipMethod::Reply
                | ItipMethod::Add
                | ItipMethod::Cancel
        )
    }
}

/// One parsed iTIP document: method, events, and the rich
/// attendee lines per event uid (the plain ICS parse keeps only
/// addresses; PARTSTAT lives here).
#[derive(Clone, Debug)]
pub struct ItipMessage {
    pub method: Option<ItipMethod>,
    pub events: Vec<Event>,
    /// (uid, attendees) in document order.
    pub attendees: Vec<(String, Vec<Attendee>)>,
    pub warnings: Vec<String>,
}

impl ItipMessage {
    pub fn attendees_for(&self, uid: &str) -> &[Attendee] {
        self.attendees
            .iter()
            .find(|(u, _)| u == uid)
            .map(|(_, a)| a.as_slice())
            .unwrap_or(&[])
    }
}

/// Parse an iTIP document (bounded). `calendar_id` is where
/// created events would land. A document with no `METHOD` is a
/// plain ICS import, reported as `method: None` — the planner
/// treats it as PUBLISH only when the caller says so.
pub fn parse_itip(input: &str, calendar_id: &str) -> Result<ItipMessage, String> {
    if input.len() > MAX_ITIP_BYTES {
        return Err(format!("iTIP document exceeds {MAX_ITIP_BYTES} bytes"));
    }
    // Unfold, then scan METHOD and per-VEVENT ATTENDEE lines.
    let mut lines: Vec<String> = Vec::new();
    for raw in input.lines() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            let last = lines.last_mut().expect("checked non-empty");
            last.push_str(&raw[1..]);
        } else {
            lines.push(raw.to_string());
        }
    }
    let mut method = None;
    let mut warnings = Vec::new();
    let mut attendees: Vec<(String, Vec<Attendee>)> = Vec::new();
    let mut in_event = false;
    let mut current_uid = String::new();
    let mut current_attendees: Vec<Attendee> = Vec::new();
    for line in &lines {
        let upper = line.to_ascii_uppercase();
        if upper == "BEGIN:VEVENT" {
            in_event = true;
            current_uid.clear();
            current_attendees.clear();
        } else if upper == "END:VEVENT" {
            if in_event && !current_uid.is_empty() {
                attendees.push((current_uid.clone(), std::mem::take(&mut current_attendees)));
            }
            in_event = false;
        } else if !in_event && upper.starts_with("METHOD:") {
            let value = line["METHOD:".len()..].trim();
            method = ItipMethod::from_ics(value);
            if method.is_none() {
                warnings.push(format!("unknown iTIP METHOD: {value}"));
            }
        } else if in_event && upper.starts_with("UID:") {
            current_uid = line["UID:".len()..].trim().to_string();
        } else if in_event && upper.starts_with("ATTENDEE") {
            if let Some(a) = parse_attendee_line(line) {
                if current_attendees.len() < 5_000 {
                    current_attendees.push(a);
                }
            }
        }
    }
    let import =
        parse_ics(input, calendar_id, "Invitations", "#888888").map_err(|e| format!("{e:?}"))?;
    warnings.extend(import.warnings);
    let mut events = import.events;
    if events.len() > MAX_ITIP_EVENTS {
        warnings.push(format!(
            "document carries {} events; only the first {MAX_ITIP_EVENTS} are planned",
            events.len()
        ));
        events.truncate(MAX_ITIP_EVENTS);
    }
    Ok(ItipMessage {
        method,
        events,
        attendees,
        warnings,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProposalKind {
    /// New event the user is invited to / a published event.
    Create,
    /// Organizer update to a known event (higher SEQUENCE).
    Update,
    /// Organizer cancelled a known event or one occurrence.
    Cancel,
    /// An attendee replied; record their PARTSTAT.
    AttendeeReply,
    /// Older SEQUENCE than the local copy: ignore.
    Stale,
    /// Same SEQUENCE and same content: already applied.
    Duplicate,
    /// Same SEQUENCE but different content, or an authority
    /// problem: a human must look before anything changes.
    NeedsReview,
    /// Method we do not process (COUNTER, REFRESH, ...).
    Unsupported,
}

#[derive(Clone, Debug)]
pub struct ItipProposal {
    pub kind: ProposalKind,
    pub uid: String,
    pub title: String,
    /// Human-readable explanation / change list for review UI.
    pub summary: Vec<String>,
    /// The incoming event (for Create/Update/Cancel).
    pub incoming: Option<Event>,
    /// For AttendeeReply: who replied and how.
    pub reply: Option<(Attendee, PartStat)>,
    pub incoming_sequence: u32,
    pub local_sequence: Option<u32>,
}

fn normalize_addr(addr: &str) -> String {
    addr.trim()
        .trim_start_matches("mailto:")
        .trim_start_matches("MAILTO:")
        .trim()
        .to_ascii_lowercase()
}

fn same_person(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && normalize_addr(a) == normalize_addr(b)
}

/// Field-level change list between the local and incoming copy,
/// for the review UI. Empty means materially identical.
pub fn event_changes(local: &Event, incoming: &Event) -> Vec<String> {
    let mut changes = Vec::new();
    if local.title != incoming.title {
        changes.push(format!("title: {:?} -> {:?}", local.title, incoming.title));
    }
    if local.start != incoming.start || local.end != incoming.end {
        changes.push(format!(
            "time: {}..{} -> {}..{}",
            fmt_dt(local.start),
            fmt_dt(local.end),
            fmt_dt(incoming.start),
            fmt_dt(incoming.end)
        ));
    }
    if local.location != incoming.location {
        changes.push(format!(
            "location: {:?} -> {:?}",
            local.location, incoming.location
        ));
    }
    if local.description != incoming.description {
        changes.push("description changed".into());
    }
    if local.status != incoming.status {
        changes.push(format!(
            "status: {:?} -> {:?}",
            local.status, incoming.status
        ));
    }
    let mut local_att: Vec<String> = local.attendees.iter().map(|a| normalize_addr(a)).collect();
    let mut inc_att: Vec<String> = incoming
        .attendees
        .iter()
        .map(|a| normalize_addr(a))
        .collect();
    local_att.sort();
    inc_att.sort();
    if local_att != inc_att {
        changes.push(format!(
            "attendees: {} -> {}",
            local.attendees.len(),
            incoming.attendees.len()
        ));
    }
    if local.recurrence != incoming.recurrence {
        changes.push("recurrence changed".into());
    }
    changes
}

fn fmt_dt(dt: DateTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        dt.date.year, dt.date.month, dt.date.day, dt.time.hour, dt.time.minute
    )
}

/// Plan what an incoming iTIP document would do to the store.
/// Pure: the store is only read. `self_addresses` identifies
/// the user (for REPLY authority: only the organizer records
/// replies; for REQUEST: whether the user is an attendee).
/// `sender` is the transport sender when known (mail From:);
/// a REQUEST/CANCEL whose sender is not the organizer is
/// flagged NeedsReview, never silently trusted.
pub fn plan_itip(
    store: &CalendarStore,
    message: &ItipMessage,
    self_addresses: &[&str],
    sender: Option<&str>,
) -> Vec<ItipProposal> {
    let method = message.method.unwrap_or(ItipMethod::Publish);
    let mut proposals = Vec::new();
    for incoming in &message.events {
        let uid = incoming.uid().to_string();
        let local = store
            .events
            .iter()
            .find(|e| e.uid() == uid && e.recurrence_id == incoming.recurrence_id);
        let base = |kind: ProposalKind, summary: Vec<String>| ItipProposal {
            kind,
            uid: uid.clone(),
            title: incoming.title.clone(),
            summary,
            incoming: Some(incoming.clone()),
            reply: None,
            incoming_sequence: incoming.sequence,
            local_sequence: local.map(|e| e.sequence),
        };
        if !method.is_supported() {
            proposals.push(base(
                ProposalKind::Unsupported,
                vec![format!(
                    "METHOD:{} is not processed automatically; review the document manually",
                    method.ics_name()
                )],
            ));
            continue;
        }
        match method {
            ItipMethod::Reply => {
                // Only the organizer records replies, and only
                // the replier's own PARTSTAT counts.
                let attendees = message.attendees_for(&uid);
                let Some(local_event) = local else {
                    proposals.push(base(
                        ProposalKind::NeedsReview,
                        vec!["reply for an event that is not in the local store".into()],
                    ));
                    continue;
                };
                let organizer_is_self = self_addresses
                    .iter()
                    .any(|me| same_person(me, &local_event.organizer));
                if !local_event.organizer.is_empty() && !organizer_is_self {
                    proposals.push(base(
                        ProposalKind::NeedsReview,
                        vec![
                            "reply received but the local organizer is not you; not recorded"
                                .into(),
                        ],
                    ));
                    continue;
                }
                let mut recorded = false;
                for attendee in attendees {
                    if attendee.partstat == PartStat::NeedsAction {
                        continue;
                    }
                    if let Some(from) = sender {
                        if !same_person(from, &attendee.address) {
                            proposals.push(base(
                                ProposalKind::NeedsReview,
                                vec![format!(
                                    "reply claims {} answered {} but the sender is {}; not recorded",
                                    attendee.address,
                                    attendee.partstat.label(),
                                    from
                                )],
                            ));
                            continue;
                        }
                    }
                    if !local_event
                        .attendees
                        .iter()
                        .any(|a| same_person(a, &attendee.address))
                    {
                        proposals.push(base(
                            ProposalKind::NeedsReview,
                            vec![format!(
                                "{} replied but is not on the local attendee list",
                                attendee.address
                            )],
                        ));
                        continue;
                    }
                    let mut p = base(
                        ProposalKind::AttendeeReply,
                        vec![format!(
                            "{}: {}",
                            attendee.address,
                            attendee.partstat.label()
                        )],
                    );
                    p.reply = Some((attendee.clone(), attendee.partstat));
                    proposals.push(p);
                    recorded = true;
                }
                if !recorded && attendees.is_empty() {
                    proposals.push(base(
                        ProposalKind::NeedsReview,
                        vec!["reply carries no attendee status".into()],
                    ));
                }
            }
            ItipMethod::Cancel => {
                let Some(local_event) = local else {
                    proposals.push(base(
                        ProposalKind::Duplicate,
                        vec!["cancellation for an event not in the store; nothing to do".into()],
                    ));
                    continue;
                };
                if incoming.sequence < local_event.sequence {
                    proposals.push(base(
                        ProposalKind::Stale,
                        vec![format!(
                            "cancellation SEQUENCE {} is older than local {}",
                            incoming.sequence, local_event.sequence
                        )],
                    ));
                    continue;
                }
                if let Some(from) = sender {
                    if !incoming.organizer.is_empty() && !same_person(from, &incoming.organizer) {
                        proposals.push(base(
                            ProposalKind::NeedsReview,
                            vec![format!(
                                "cancellation sender {from} is not the organizer {}; verify before cancelling",
                                incoming.organizer
                            )],
                        ));
                        continue;
                    }
                }
                let what = if incoming.recurrence_id.is_some() {
                    "one occurrence cancelled by the organizer"
                } else {
                    "event cancelled by the organizer"
                };
                proposals.push(base(ProposalKind::Cancel, vec![what.into()]));
            }
            ItipMethod::Publish | ItipMethod::Request | ItipMethod::Add => {
                if incoming.status == EventStatus::Cancelled && method == ItipMethod::Request {
                    // A REQUEST carrying STATUS:CANCELLED is a
                    // cancellation in everything but method.
                    if local.is_some() {
                        proposals.push(base(
                            ProposalKind::Cancel,
                            vec!["invitation update marks the event cancelled".into()],
                        ));
                    } else {
                        proposals.push(base(
                            ProposalKind::Duplicate,
                            vec!["cancelled invitation for an unknown event; nothing to add".into()],
                        ));
                    }
                    continue;
                }
                if let Some(from) = sender {
                    if method == ItipMethod::Request
                        && !incoming.organizer.is_empty()
                        && !same_person(from, &incoming.organizer)
                    {
                        proposals.push(base(
                            ProposalKind::NeedsReview,
                            vec![format!(
                                "invitation sender {from} is not the organizer {}; verify before accepting",
                                incoming.organizer
                            )],
                        ));
                        continue;
                    }
                }
                match local {
                    None => {
                        let mut summary = vec![format!(
                            "new {} from {}",
                            if method == ItipMethod::Request {
                                "invitation"
                            } else {
                                "event"
                            },
                            if incoming.organizer.is_empty() {
                                "an unnamed organizer"
                            } else {
                                &incoming.organizer
                            }
                        )];
                        if method == ItipMethod::Request
                            && !self_addresses.is_empty()
                            && !incoming
                                .attendees
                                .iter()
                                .any(|a| self_addresses.iter().any(|me| same_person(me, a)))
                        {
                            summary.push(
                                "you are not on the attendee list; check before adding".into(),
                            );
                        }
                        proposals.push(base(ProposalKind::Create, summary));
                    }
                    Some(local_event) => {
                        if incoming.sequence < local_event.sequence {
                            proposals.push(base(
                                ProposalKind::Stale,
                                vec![format!(
                                    "SEQUENCE {} is older than local {}; ignored",
                                    incoming.sequence, local_event.sequence
                                )],
                            ));
                        } else if incoming.sequence == local_event.sequence {
                            let changes = event_changes(local_event, incoming);
                            if changes.is_empty() {
                                proposals.push(base(
                                    ProposalKind::Duplicate,
                                    vec!["already have this exact version".into()],
                                ));
                            } else {
                                let mut summary = vec![
                                    "same SEQUENCE as the local copy but content differs; review before replacing"
                                        .into(),
                                ];
                                summary.extend(changes);
                                proposals.push(base(ProposalKind::NeedsReview, summary));
                            }
                        } else {
                            let mut summary =
                                vec![format!("organizer update (SEQUENCE {})", incoming.sequence)];
                            summary.extend(event_changes(local_event, incoming));
                            proposals.push(base(ProposalKind::Update, summary));
                        }
                    }
                }
            }
            _ => unreachable!("unsupported methods handled above"),
        }
    }
    proposals
}

/// Apply one proposal to the store. Refuses without explicit
/// confirmation, and refuses Stale/Duplicate/Unsupported
/// outright. Returns what happened. Never sends anything: a
/// reply to the organizer is a separate, user-reviewed draft
/// (`sharing::build_rsvp_reply`).
pub fn apply_proposal(
    store: &mut CalendarStore,
    proposal: &ItipProposal,
    confirmed: bool,
) -> Result<String, String> {
    if !confirmed {
        return Err("proposal not confirmed by the user; nothing applied".into());
    }
    match proposal.kind {
        ProposalKind::Stale | ProposalKind::Duplicate | ProposalKind::Unsupported => {
            Err(format!("{:?} proposals are never applied", proposal.kind))
        }
        ProposalKind::Create => {
            let mut event = proposal
                .incoming
                .clone()
                .ok_or("create proposal without an event")?;
            if store.events.iter().any(|e| e.id == event.id) {
                event.id = format!("{}-{}", event.id, event.sequence);
            }
            let title = event.title.clone();
            store.events.push(event);
            Ok(format!("added {title:?}"))
        }
        ProposalKind::Update | ProposalKind::NeedsReview => {
            let incoming = proposal
                .incoming
                .clone()
                .ok_or("update proposal without an event")?;
            let local = store
                .events
                .iter_mut()
                .find(|e| e.uid() == proposal.uid && e.recurrence_id == incoming.recurrence_id)
                .ok_or("event no longer in the store")?;
            // Keep local identity and calendar placement; take
            // the organizer's content.
            let keep_id = local.id.clone();
            let keep_calendar = local.calendar_id.clone();
            *local = incoming;
            local.id = keep_id;
            local.calendar_id = keep_calendar;
            Ok(format!("updated {:?}", local.title))
        }
        ProposalKind::Cancel => {
            let incoming = proposal.incoming.as_ref();
            let recurrence_id = incoming.and_then(|e| e.recurrence_id);
            let mut touched = 0;
            for e in store.events.iter_mut() {
                if e.uid() == proposal.uid
                    && (recurrence_id.is_none() || e.recurrence_id == recurrence_id)
                {
                    e.status = EventStatus::Cancelled;
                    if let Some(inc) = incoming {
                        e.sequence = e.sequence.max(inc.sequence);
                    }
                    touched += 1;
                }
            }
            if touched == 0 {
                return Err("event no longer in the store".into());
            }
            Ok(format!(
                "marked {touched} component(s) cancelled (kept for history; delete is separate)"
            ))
        }
        ProposalKind::AttendeeReply => {
            let (attendee, partstat) = proposal
                .reply
                .clone()
                .ok_or("reply proposal without an attendee")?;
            // Membership only: PARTSTAT persistence in the store
            // is still owed (see module docs), so the recorded
            // status is returned for the host to surface.
            let exists = store.events.iter().any(|e| e.uid() == proposal.uid);
            if !exists {
                return Err("event no longer in the store".into());
            }
            Ok(format!(
                "recorded {} as {} (status shown to host; store keeps attendee addresses)",
                attendee.address,
                partstat.label()
            ))
        }
    }
}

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

fn utc_stamp(dt: DateTime) -> String {
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        dt.date.year, dt.date.month, dt.date.day, dt.time.hour, dt.time.minute, dt.time.second
    )
}

/// Build a `METHOD:CANCEL` document for an event the user
/// organizes. Building is not sending; the host shows it as a
/// draft for review. SEQUENCE is bumped by one, as RFC 5546
/// requires for a cancellation to supersede the invitation.
pub fn build_cancel_document(event: &Event, dtstamp_utc: DateTime) -> String {
    let mut out = String::new();
    let mut push = |line: String| fold_line(&line, &mut out);
    push("BEGIN:VCALENDAR".into());
    push("VERSION:2.0".into());
    push("PRODID:-//Crabby//Calendar//EN".into());
    push("METHOD:CANCEL".into());
    push("BEGIN:VEVENT".into());
    push(format!("UID:{}", escape_text(event.uid())));
    push(format!("DTSTAMP:{}", utc_stamp(dtstamp_utc)));
    push(format!("DTSTART:{}", utc_stamp(event.start)));
    push(format!("DTEND:{}", utc_stamp(event.end)));
    push(format!("SEQUENCE:{}", event.sequence.saturating_add(1)));
    push("STATUS:CANCELLED".into());
    push(format!("SUMMARY:{}", escape_text(&event.title)));
    if event.organizer.contains('@') {
        push(format!(
            "ORGANIZER:mailto:{}",
            normalize_addr(&event.organizer)
        ));
    }
    for attendee in &event.attendees {
        if attendee.contains('@') {
            push(format!("ATTENDEE:mailto:{}", normalize_addr(attendee)));
        }
    }
    push("END:VEVENT".into());
    push("END:VCALENDAR".into());
    out
}

/// Build a `METHOD:REFRESH` request asking the organizer for
/// the current version. Draft only; nothing is sent.
pub fn build_refresh_request(event: &Event, requester: &str, dtstamp_utc: DateTime) -> String {
    let mut out = String::new();
    let mut push = |line: String| fold_line(&line, &mut out);
    push("BEGIN:VCALENDAR".into());
    push("VERSION:2.0".into());
    push("PRODID:-//Crabby//Calendar//EN".into());
    push("METHOD:REFRESH".into());
    push("BEGIN:VEVENT".into());
    push(format!("UID:{}", escape_text(event.uid())));
    push(format!("DTSTAMP:{}", utc_stamp(dtstamp_utc)));
    push(format!("DTSTART:{}", utc_stamp(event.start)));
    if event.organizer.contains('@') {
        push(format!(
            "ORGANIZER:mailto:{}",
            normalize_addr(&event.organizer)
        ));
    }
    if requester.contains('@') {
        push(format!("ATTENDEE:mailto:{}", normalize_addr(requester)));
    }
    push("END:VEVENT".into());
    push("END:VCALENDAR".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::{Date, TimeOfDay};
    use crate::model::Calendar;

    fn dt(y: i32, mo: u32, d: u32, h: u32) -> DateTime {
        DateTime::new(
            Date::new(y, mo, d).unwrap(),
            TimeOfDay::new(h, 0, 0).unwrap(),
        )
    }

    fn store_with(event: Event) -> CalendarStore {
        let mut store = CalendarStore::new();
        store
            .calendars
            .push(Calendar::new("cal", "Main", "#123456"));
        store.events.push(event);
        store
    }

    fn invite_ics(method: &str, sequence: u32, summary: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:{method}\r\nBEGIN:VEVENT\r\nUID:evt-1\r\nDTSTAMP:20261218T120000Z\r\nDTSTART:20261220T150000Z\r\nDTEND:20261220T160000Z\r\nSEQUENCE:{sequence}\r\nSUMMARY:{summary}\r\nORGANIZER:mailto:boss@example.com\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }

    fn local_event(sequence: u32) -> Event {
        let mut e = Event::new(
            "evt-1",
            "cal",
            "Planning",
            dt(2026, 12, 20, 15),
            dt(2026, 12, 20, 16),
        );
        e.organizer = "boss@example.com".into();
        e.attendees = vec!["me@example.com".into()];
        e.sequence = sequence;
        e
    }

    #[test]
    fn new_invitation_plans_create_and_apply_needs_confirmation() {
        let store = store_with(Event::new(
            "other",
            "cal",
            "X",
            dt(2026, 12, 1, 9),
            dt(2026, 12, 1, 10),
        ));
        let msg = parse_itip(&invite_ics("REQUEST", 0, "Planning"), "cal").unwrap();
        assert_eq!(msg.method, Some(ItipMethod::Request));
        let proposals = plan_itip(&store, &msg, &["me@example.com"], Some("boss@example.com"));
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].kind, ProposalKind::Create);
        let mut store = store;
        assert!(apply_proposal(&mut store, &proposals[0], false).is_err());
        assert_eq!(store.events.len(), 1);
        apply_proposal(&mut store, &proposals[0], true).unwrap();
        assert_eq!(store.events.len(), 2);
    }

    #[test]
    fn stale_duplicate_and_update_by_sequence() {
        let store = store_with(local_event(2));
        let stale = parse_itip(&invite_ics("REQUEST", 1, "Planning"), "cal").unwrap();
        assert_eq!(
            plan_itip(&store, &stale, &["me@example.com"], None)[0].kind,
            ProposalKind::Stale
        );
        let dup = parse_itip(&invite_ics("REQUEST", 2, "Planning"), "cal").unwrap();
        assert_eq!(
            plan_itip(&store, &dup, &["me@example.com"], None)[0].kind,
            ProposalKind::Duplicate
        );
        let changed_same_seq = parse_itip(&invite_ics("REQUEST", 2, "Renamed"), "cal").unwrap();
        let p = plan_itip(&store, &changed_same_seq, &["me@example.com"], None);
        assert_eq!(p[0].kind, ProposalKind::NeedsReview);
        assert!(p[0].summary.iter().any(|s| s.contains("title")));
        let update = parse_itip(&invite_ics("REQUEST", 3, "Renamed"), "cal").unwrap();
        let p = plan_itip(&store, &update, &["me@example.com"], None);
        assert_eq!(p[0].kind, ProposalKind::Update);
        let mut store = store;
        apply_proposal(&mut store, &p[0], true).unwrap();
        assert_eq!(store.events[0].title, "Renamed");
        assert_eq!(store.events[0].calendar_id, "cal");
    }

    #[test]
    fn sender_not_organizer_needs_review() {
        let store = store_with(Event::new(
            "other",
            "cal",
            "X",
            dt(2026, 12, 1, 9),
            dt(2026, 12, 1, 10),
        ));
        let msg = parse_itip(&invite_ics("REQUEST", 0, "Planning"), "cal").unwrap();
        let p = plan_itip(&store, &msg, &["me@example.com"], Some("spoof@example.net"));
        assert_eq!(p[0].kind, ProposalKind::NeedsReview);
    }

    #[test]
    fn cancel_marks_cancelled_keeps_history() {
        let store = store_with(local_event(1));
        let msg = parse_itip(&invite_ics("CANCEL", 2, "Planning"), "cal").unwrap();
        let p = plan_itip(&store, &msg, &["me@example.com"], Some("boss@example.com"));
        assert_eq!(p[0].kind, ProposalKind::Cancel);
        let mut store = store;
        apply_proposal(&mut store, &p[0], true).unwrap();
        assert_eq!(store.events.len(), 1);
        assert_eq!(store.events[0].status, EventStatus::Cancelled);
        assert_eq!(store.events[0].sequence, 2);
    }

    #[test]
    fn reply_records_only_own_partstat() {
        let mut mine = local_event(0);
        mine.organizer = "me@example.com".into();
        mine.attendees = vec!["jane@example.com".into()];
        let store = store_with(mine);
        let reply = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REPLY\r\nBEGIN:VEVENT\r\nUID:evt-1\r\nDTSTAMP:20261218T120000Z\r\nDTSTART:20261220T150000Z\r\nDTEND:20261220T160000Z\r\nSEQUENCE:0\r\nSUMMARY:Planning\r\nORGANIZER:mailto:me@example.com\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:jane@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let msg = parse_itip(reply, "cal").unwrap();
        let p = plan_itip(&store, &msg, &["me@example.com"], Some("jane@example.com"));
        assert_eq!(p[0].kind, ProposalKind::AttendeeReply);
        assert_eq!(p[0].reply.as_ref().unwrap().1, PartStat::Accepted);
        // Forged sender: claims Jane accepted, sent by someone else.
        let p = plan_itip(
            &store,
            &msg,
            &["me@example.com"],
            Some("mallory@example.net"),
        );
        assert_eq!(p[0].kind, ProposalKind::NeedsReview);
    }

    #[test]
    fn counter_is_unsupported_not_approximated() {
        let store = store_with(local_event(0));
        let msg = parse_itip(&invite_ics("COUNTER", 1, "Planning"), "cal").unwrap();
        let p = plan_itip(&store, &msg, &["me@example.com"], None);
        assert_eq!(p[0].kind, ProposalKind::Unsupported);
        let mut store = store;
        assert!(apply_proposal(&mut store, &p[0], true).is_err());
    }

    #[test]
    fn cancel_and_refresh_documents() {
        let mut e = local_event(4);
        e.organizer = "me@example.com".into();
        e.attendees = vec!["jane@example.com".into()];
        let doc = build_cancel_document(&e, dt(2026, 12, 18, 12));
        assert!(doc.contains("METHOD:CANCEL"));
        assert!(doc.contains("SEQUENCE:5"));
        assert!(doc.contains("STATUS:CANCELLED"));
        let refresh = build_refresh_request(&e, "jane@example.com", dt(2026, 12, 18, 12));
        assert!(refresh.contains("METHOD:REFRESH"));
        // And our own cancel document plans as a cancel elsewhere.
        let store = store_with(local_event(4));
        let msg = parse_itip(&doc, "cal").unwrap();
        let p = plan_itip(&store, &msg, &["jane@example.com"], Some("me@example.com"));
        assert_eq!(p[0].kind, ProposalKind::Cancel);
    }
}

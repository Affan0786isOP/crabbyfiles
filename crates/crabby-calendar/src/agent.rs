//! Semantic agent API: a UI-free facade over calendars and
//! events for agents and automation, following the suite
//! pattern (crabby-clock / crabby-clipboard): explicit
//! permissions, confirmation for state-changing control
//! actions, and an audit entry for every control attempt and
//! every sensitive read, allowed or refused.
//!
//! Privacy: titles, times and locations are the scheduling
//! surface an agent needs; descriptions and attendee addresses
//! are the sensitive surface. They are withheld from summaries
//! and search results unless the caller holds the separate
//! `can_read_details` permission, and reading them (including
//! a whole-calendar ICS export) is always audited.
//!
//! Deletion: the calendar has no trash, so deleting an event
//! series is destructive and always requires explicit
//! confirmation, even when the host disabled confirmation for
//! ordinary control actions; the audit entry records enough of
//! the series (title, calendar, start/end, recurrence) to
//! recreate it by hand. There is no bulk delete and no
//! calendar deletion. `import_ics` is additive and bounded
//! (in-band ICS text, capped size/events, existing ids are
//! skipped never overwritten, always confirms) — it is not
//! bulk state replacement and never touches the filesystem.
//! Creating an event never overwrites an existing one: ids are
//! allocated here and collisions are refused, unlike the raw
//! store insert-or-replace. `send_invitation` builds the
//! iTIP `METHOD:REQUEST` invitation ICS for an event's
//! attendees and returns it in-band, explicitly `sent: false`
//! — there is no mail transport or organizer identity here,
//! so nothing is ever actually sent by this facade, and
//! attendees cannot be set through this API. Library facade
//! only, not a network service or
//! MCP endpoint; see README.

use crate::datetime::DateTime;
use crate::ics::{parse_ics, write_ics, write_invitation_ics};
use crate::model::{Calendar, CalendarStore, Event, Occurrence};

/// Cap on rows returned by one read.
pub const MAX_RESULTS: usize = 500;
/// Widest occurrence window one read may expand (days), so a
/// single call cannot expand years of recurrence.
pub const MAX_WINDOW_DAYS: i64 = 366;
/// Caps on one `import_ics` call: input size and events added.
pub const MAX_IMPORT_BYTES: usize = 1024 * 1024;
pub const MAX_IMPORT_EVENTS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentPermissions {
    /// Calendars, occurrences, event summaries, search.
    pub can_read: bool,
    /// Descriptions and attendee addresses, ICS export.
    /// Separate from `can_read` on purpose; audited.
    pub can_read_details: bool,
    pub can_control: bool,
    pub require_confirmation: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self {
            can_read: true,
            can_read_details: false,
            can_control: false,
            require_confirmation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub at_unix: i64,
    pub action: String,
    pub detail: String,
    pub ok: bool,
    pub undo_note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: bool,
    pub requires_confirmation: bool,
    pub reason: String,
}

/// Event series without description/attendees.
#[derive(Clone, Debug, PartialEq)]
pub struct EventSummary {
    pub id: String,
    pub calendar_id: String,
    pub title: String,
    pub location: String,
    pub start: DateTime,
    pub end: DateTime,
    pub all_day: bool,
    pub recurring: bool,
    pub recurrence: Option<String>,
}

/// A prepared event invitation. `sent` is always `false`:
/// this facade has no transport and no organizer identity, so
/// the ICS is returned for the host/user to send themselves.
#[derive(Clone, Debug, PartialEq)]
pub struct Invitation {
    pub event_id: String,
    pub attendees: Vec<String>,
    pub ics: String,
    pub sent: bool,
    pub warnings: Vec<String>,
}

pub struct AgentApi {
    pub store: CalendarStore,
    pub permissions: AgentPermissions,
    next_id: u64,
    audit: Vec<AuditEntry>,
}

impl AgentApi {
    pub fn new(store: CalendarStore, permissions: AgentPermissions) -> Self {
        Self {
            store,
            permissions,
            next_id: 1,
            audit: Vec::new(),
        }
    }

    fn log(&mut self, now: i64, action: &str, detail: String, ok: bool, undo: &str) {
        self.audit.push(AuditEntry {
            at_unix: now,
            action: action.to_string(),
            detail,
            ok,
            undo_note: undo.to_string(),
        });
    }

    fn read_gate(&self) -> Result<(), String> {
        if self.permissions.can_read {
            Ok(())
        } else {
            Err("permission denied: agent may not read the calendar".into())
        }
    }

    fn summary(e: &Event) -> EventSummary {
        EventSummary {
            id: e.id.clone(),
            calendar_id: e.calendar_id.clone(),
            title: e.title.clone(),
            location: e.location.clone(),
            start: e.start,
            end: e.end,
            all_day: e.all_day,
            recurring: e.recurrence.is_some(),
            recurrence: e.recurrence.as_ref().map(|r| r.describe()),
        }
    }

    pub fn list_calendars(&self) -> Result<Vec<Calendar>, String> {
        self.read_gate()?;
        Ok(self.store.calendars.clone())
    }

    /// Occurrences overlapping `[start, end)`. The window is
    /// capped so recurrence expansion stays bounded.
    pub fn occurrences_between(
        &self,
        start: DateTime,
        end: DateTime,
    ) -> Result<Vec<Occurrence>, String> {
        self.read_gate()?;
        if end < start {
            return Err("end is before start".into());
        }
        if start.seconds_until(end) > MAX_WINDOW_DAYS * 86_400 {
            return Err(format!(
                "window wider than {MAX_WINDOW_DAYS} days; query in slices"
            ));
        }
        let mut out = self.store.occurrences_between(start, end);
        out.truncate(MAX_RESULTS);
        Ok(out)
    }

    /// Merged busy intervals in `[start, end)` (visible
    /// calendars, TRANSPARENT/cancelled excluded). Read-only,
    /// same window cap as occurrences; titles are not exposed.
    pub fn free_busy(
        &self,
        start: DateTime,
        end: DateTime,
    ) -> Result<Vec<(DateTime, DateTime)>, String> {
        self.read_gate()?;
        if end < start {
            return Err("end is before start".into());
        }
        if start.seconds_until(end) > MAX_WINDOW_DAYS * 86_400 {
            return Err(format!(
                "window wider than {MAX_WINDOW_DAYS} days; query in slices"
            ));
        }
        let mut out = self.store.free_busy(start, end);
        out.truncate(MAX_RESULTS);
        Ok(out)
    }

    /// Search event series by title/location/calendar name.
    /// Descriptions are matched only with `can_read_details`
    /// (and then the search is audited), so search cannot be
    /// used as an oracle for description contents.
    pub fn search_events(
        &mut self,
        query: &str,
        from: DateTime,
        now: i64,
    ) -> Result<Vec<EventSummary>, String> {
        if !self.permissions.can_read {
            self.log(
                now,
                "search_events",
                "refused: no read permission".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not read the calendar".into());
        }
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let details = self.permissions.can_read_details;
        let mut hits: Vec<&Event> = self
            .store
            .events
            .iter()
            .filter(|e| {
                e.title.to_lowercase().contains(&q)
                    || e.location.to_lowercase().contains(&q)
                    || (details && e.description.to_lowercase().contains(&q))
                    || self
                        .store
                        .calendar(&e.calendar_id)
                        .is_some_and(|c| c.name.to_lowercase().contains(&q))
            })
            .collect();
        hits.sort_by(|a, b| {
            let ka = a.next_occurrence(from).map(|o| o.start);
            let kb = b.next_occurrence(from).map(|o| o.start);
            (ka.is_none(), ka)
                .cmp(&(kb.is_none(), kb))
                .then_with(|| a.title.cmp(&b.title))
        });
        hits.truncate(MAX_RESULTS);
        let out: Vec<EventSummary> = hits.iter().map(|e| Self::summary(e)).collect();
        if details {
            self.log(
                now,
                "search_events",
                format!(
                    "description-inclusive search {query:?}: {} events returned",
                    out.len()
                ),
                true,
                "read-only",
            );
        }
        Ok(out)
    }

    /// Full event including description and attendees.
    /// Sensitive: needs `can_read_details`, audited either way.
    pub fn get_event(&mut self, id: &str, now: i64) -> Result<Event, String> {
        if !self.permissions.can_read_details {
            self.log(
                now,
                "get_event",
                format!("refused details read of {id}: no details permission"),
                false,
                "no state changed",
            );
            return Err(
                "permission denied: agent may not read event descriptions/attendees".into(),
            );
        }
        match self.store.event(id) {
            Some(e) => {
                let event = e.clone();
                self.log(
                    now,
                    "get_event",
                    format!("read details of {id} {:?}", event.title),
                    true,
                    "read-only",
                );
                Ok(event)
            }
            None => {
                self.log(
                    now,
                    "get_event",
                    format!("no event {id}"),
                    false,
                    "no state changed",
                );
                Err(format!("no event with id {id}"))
            }
        }
    }

    /// Whole-calendar ICS export is a bulk details read: same
    /// gate and audit as [`Self::get_event`].
    pub fn export_ics(
        &mut self,
        calendar_id: &str,
        dtstamp_utc: DateTime,
        now: i64,
    ) -> Result<String, String> {
        if !self.permissions.can_read_details {
            self.log(
                now,
                "export_ics",
                format!("refused export of {calendar_id}: no details permission"),
                false,
                "no state changed",
            );
            return Err("permission denied: agent may not export calendar details".into());
        }
        let Some(calendar) = self.store.calendar(calendar_id).cloned() else {
            self.log(
                now,
                "export_ics",
                format!("no calendar {calendar_id}"),
                false,
                "no state changed",
            );
            return Err(format!("no calendar with id {calendar_id}"));
        };
        let events: Vec<Event> = self
            .store
            .events
            .iter()
            .filter(|e| e.calendar_id == calendar_id)
            .cloned()
            .collect();
        let ics = write_ics(&calendar, &events, dtstamp_utc);
        self.log(
            now,
            "export_ics",
            format!("exported calendar {calendar_id}: {} events", events.len()),
            true,
            "read-only",
        );
        Ok(ics)
    }

    /// Prepare an invitation for one event: builds the iTIP
    /// `METHOD:REQUEST` ICS with the event's attendees and
    /// returns it in-band with `sent: false`. Nothing is sent
    /// (no transport, no organizer identity in this facade);
    /// the host/user sends it themselves. Needs both the
    /// details grant (attendee addresses) and control, and
    /// always confirms. Audit carries the event id and
    /// attendee count, never addresses.
    pub fn send_invitation(
        &mut self,
        id: &str,
        dtstamp_utc: DateTime,
        confirmed: bool,
        now: i64,
    ) -> Result<Invitation, String> {
        let refuse = |api: &mut Self, detail: String, err: String| {
            api.log(now, "send_invitation", detail, false, "no state changed");
            err
        };
        if !self.permissions.can_read_details {
            return Err(refuse(
                self,
                format!("refused invitation for {id}: no details permission"),
                "permission denied: agent may not read attendee addresses".into(),
            ));
        }
        if !self.permissions.can_control {
            return Err(refuse(
                self,
                format!("refused invitation for {id}: read-only"),
                "permission denied: agent has read-only access".into(),
            ));
        }
        if !confirmed {
            return Err(refuse(
                self,
                format!("refused invitation for {id}: confirmation required"),
                "confirmation required for this action".into(),
            ));
        }
        let Some(event) = self.store.event(id).cloned() else {
            return Err(refuse(
                self,
                format!("no event {id}"),
                format!("no event with id {id}"),
            ));
        };
        if event.attendees.is_empty() {
            return Err(refuse(
                self,
                format!("refused invitation for {id}: no attendees"),
                format!("event {id} has no attendees to invite"),
            ));
        }
        let Some(calendar) = self.store.calendar(&event.calendar_id).cloned() else {
            return Err(refuse(
                self,
                format!("no calendar {} for event {id}", event.calendar_id),
                format!("no calendar with id {}", event.calendar_id),
            ));
        };
        let ics = write_invitation_ics(&calendar, &event, dtstamp_utc);
        self.log(
            now,
            "send_invitation",
            format!(
                "prepared invitation ICS for {id} ({} attendee(s), not sent)",
                event.attendees.len()
            ),
            true,
            "nothing was sent; nothing to undo",
        );
        Ok(Invitation {
            event_id: event.id.clone(),
            attendees: event.attendees.clone(),
            ics,
            sent: false,
            warnings: vec![
                "not sent: no mail transport in this facade; send the ICS yourself".into(),
                "no ORGANIZER identity configured; add one before sending".into(),
            ],
        })
    }

    pub fn actions(&self) -> Vec<ActionInfo> {
        let p = self.permissions;
        let read_reason = if p.can_read {
            "allowed".to_string()
        } else {
            "permission denied: agent may not read".to_string()
        };
        let details_reason = if p.can_read_details {
            "allowed; every details read is audited".to_string()
        } else {
            "permission denied: descriptions/attendees need their own grant".to_string()
        };
        let control_reason = if !p.can_control {
            "permission denied: agent has read-only access".to_string()
        } else if p.require_confirmation {
            "allowed with explicit confirmation".to_string()
        } else {
            "allowed".to_string()
        };
        let delete_reason = if p.can_control {
            "allowed only with explicit confirmation (always required; no trash)".to_string()
        } else {
            "permission denied: agent has read-only access".to_string()
        };
        let info = |name, description, allowed, requires_confirmation, reason: String| ActionInfo {
            name,
            description,
            allowed,
            requires_confirmation,
            reason,
        };
        vec![
            info(
                "list_calendars",
                "List calendars",
                p.can_read,
                false,
                read_reason.clone(),
            ),
            info(
                "occurrences_between",
                "Occurrences in a window (max 366 days)",
                p.can_read,
                false,
                read_reason.clone(),
            ),
            info(
                "free_busy",
                "Merged busy intervals in a window (max 366 days, no titles)",
                p.can_read,
                false,
                read_reason.clone(),
            ),
            info(
                "search_events",
                "Search series by title/location (descriptions too, audited, with details grant)",
                p.can_read,
                false,
                read_reason,
            ),
            info(
                "get_event",
                "Read one event with description/attendees (audited)",
                p.can_read_details,
                false,
                details_reason.clone(),
            ),
            info(
                "export_ics",
                "Export a calendar as ICS (audited)",
                p.can_read_details,
                false,
                details_reason,
            ),
            info(
                "create_event",
                "Create an event (never overwrites)",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "update_event",
                "Change title/location/description/start/end of an event",
                p.can_control,
                p.require_confirmation,
                control_reason.clone(),
            ),
            info(
                "delete_event",
                "Delete an event series",
                p.can_control,
                true,
                delete_reason,
            ),
            info(
                "import_ics",
                "Import ICS text additively into a calendar (bounded, never overwrites)",
                p.can_control,
                true,
                if p.can_control {
                    "allowed with explicit confirmation on every call".into()
                } else {
                    control_reason.clone()
                },
            ),
            info(
                "send_invitation",
                "Prepare an invitation ICS (METHOD:REQUEST) for an event's attendees; returned in-band, never sent (no transport)",
                p.can_read_details && p.can_control,
                true,
                if p.can_read_details && p.can_control {
                    "allowed with explicit confirmation on every call; result is sent=false".into()
                } else {
                    "permission denied: needs details and control grants".into()
                },
            ),
        ]
    }

    fn gate(&mut self, action: &str, confirmed: bool, now: i64) -> Result<(), String> {
        self.gate_inner(
            action,
            confirmed,
            now,
            self.permissions.require_confirmation,
        )
    }

    fn gate_inner(
        &mut self,
        action: &str,
        confirmed: bool,
        now: i64,
        need_confirmation: bool,
    ) -> Result<(), String> {
        if !self.permissions.can_control {
            self.log(
                now,
                action,
                "refused: read-only".into(),
                false,
                "no state changed",
            );
            return Err("permission denied: agent has read-only access".into());
        }
        if need_confirmation && !confirmed {
            self.log(
                now,
                action,
                "refused: confirmation required".into(),
                false,
                "no state changed",
            );
            return Err("confirmation required for this action".into());
        }
        Ok(())
    }

    /// Additive ICS import from in-band text (never a path):
    /// parses with the app's own ICS parser, adds events to an
    /// existing calendar, skips ids that already exist (never
    /// overwrites), and caps input size and event count.
    /// Always confirms. Returns `(imported_ids, skipped,
    /// warnings)` so the host can undo by deleting exactly the
    /// imported ids. Attendees in the ICS are kept as data on
    /// the event; no invitation is ever sent.
    pub fn import_ics(
        &mut self,
        calendar_id: &str,
        ics_text: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<(Vec<String>, usize, Vec<String>), String> {
        self.gate_inner("import_ics", confirmed, now, true)?;
        let refuse = |api: &mut Self, detail: String, err: String| {
            api.log(now, "import_ics", detail, false, "no state changed");
            err
        };
        if ics_text.len() > MAX_IMPORT_BYTES {
            return Err(refuse(
                self,
                format!("refused import into {calendar_id}: input too large"),
                format!("ICS input too large (max {MAX_IMPORT_BYTES} bytes)"),
            ));
        }
        let Some(calendar) = self.store.calendar(calendar_id).cloned() else {
            return Err(refuse(
                self,
                format!("no calendar {calendar_id}"),
                format!("no calendar with id {calendar_id}"),
            ));
        };
        let parsed = match parse_ics(ics_text, calendar_id, &calendar.name, &calendar.color_hex) {
            Ok(parsed) => parsed,
            Err(e) => {
                return Err(refuse(
                    self,
                    format!("refused import into {calendar_id}: unparseable ICS"),
                    format!("cannot parse ICS: {e:?}"),
                ))
            }
        };
        if parsed.events.len() > MAX_IMPORT_EVENTS {
            return Err(refuse(
                self,
                format!(
                    "refused import into {calendar_id}: {} events over cap",
                    parsed.events.len()
                ),
                format!("ICS has too many events (max {MAX_IMPORT_EVENTS} per import)"),
            ));
        }
        let mut imported: Vec<String> = Vec::new();
        let mut skipped = 0usize;
        for mut event in parsed.events {
            event.calendar_id = calendar_id.to_string();
            if event.id.is_empty() || self.store.event(&event.id).is_some() {
                skipped += 1;
                continue;
            }
            let id = event.id.clone();
            self.store.add_event(event);
            imported.push(id);
        }
        self.log(
            now,
            "import_ics",
            format!(
                "imported {} events into {calendar_id} ({skipped} skipped as duplicates)",
                imported.len()
            ),
            true,
            "delete the imported events to undo",
        );
        Ok((imported, skipped, parsed.warnings))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_event(
        &mut self,
        calendar_id: &str,
        title: &str,
        start: DateTime,
        end: DateTime,
        location: &str,
        description: &str,
        confirmed: bool,
        now: i64,
    ) -> Result<String, String> {
        self.gate("create_event", confirmed, now)?;
        if self.store.calendar(calendar_id).is_none() {
            self.log(
                now,
                "create_event",
                format!("no calendar {calendar_id}"),
                false,
                "no state changed",
            );
            return Err(format!("no calendar with id {calendar_id}"));
        }
        // Allocate an id that cannot collide with an existing
        // series: the raw store replaces by id, and an agent
        // create must never silently overwrite the user's event.
        let id = loop {
            let candidate = format!("agent-event-{}", self.next_id);
            self.next_id += 1;
            if self.store.event(&candidate).is_none() {
                break candidate;
            }
        };
        let mut event = Event::new(&id, calendar_id, title, start, end);
        event.location = location.to_string();
        event.description = description.to_string();
        let problems = event.validate();
        if !problems.is_empty() {
            self.log(
                now,
                "create_event",
                format!("invalid event {title:?}: {}", problems.join("; ")),
                false,
                "no state changed",
            );
            return Err(format!("invalid event: {}", problems.join("; ")));
        }
        self.store.add_event(event);
        self.log(
            now,
            "create_event",
            format!(
                "event {id} {title:?} on {calendar_id} {}..{}",
                start.iso(),
                end.iso()
            ),
            true,
            "delete the event to undo",
        );
        Ok(id)
    }

    /// Change the plain fields of an existing series. Recurrence,
    /// reminders, attendees and timezone are not agent-editable;
    /// they are preserved untouched.
    #[allow(clippy::too_many_arguments)]
    pub fn update_event(
        &mut self,
        id: &str,
        title: Option<&str>,
        location: Option<&str>,
        description: Option<&str>,
        start: Option<DateTime>,
        end: Option<DateTime>,
        confirmed: bool,
        now: i64,
    ) -> Result<(), String> {
        self.gate("update_event", confirmed, now)?;
        let Some(before) = self.store.event(id).cloned() else {
            self.log(
                now,
                "update_event",
                format!("no event {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no event with id {id}"));
        };
        let mut event = before.clone();
        if let Some(t) = title {
            event.title = t.to_string();
        }
        if let Some(l) = location {
            event.location = l.to_string();
        }
        if let Some(d) = description {
            event.description = d.to_string();
        }
        if let Some(s) = start {
            event.start = s;
        }
        if let Some(e) = end {
            event.end = e;
        }
        let problems = event.validate();
        if !problems.is_empty() {
            self.log(
                now,
                "update_event",
                format!("invalid update for {id}: {}", problems.join("; ")),
                false,
                "no state changed",
            );
            return Err(format!("invalid event: {}", problems.join("; ")));
        }
        self.store.add_event(event);
        self.log(
            now,
            "update_event",
            format!(
                "event {id} {:?} {}..{} -> {:?} {}..{}",
                before.title,
                before.start.iso(),
                before.end.iso(),
                title.unwrap_or(&before.title),
                start.unwrap_or(before.start).iso(),
                end.unwrap_or(before.end).iso()
            ),
            true,
            "update it back to the recorded values to undo",
        );
        Ok(())
    }

    pub fn delete_event(&mut self, id: &str, confirmed: bool, now: i64) -> Result<(), String> {
        // No trash in the calendar: confirmation always required.
        self.gate_inner("delete_event", confirmed, now, true)?;
        let Some(event) = self.store.event(id).cloned() else {
            self.log(
                now,
                "delete_event",
                format!("no event {id}"),
                false,
                "no state changed",
            );
            return Err(format!("no event with id {id}"));
        };
        // Deleting a master deletes its overrides too; deleting
        // an override component deletes only that component.
        let removed = if event.is_override() {
            self.store.remove_event(id);
            1
        } else {
            self.store.remove_series(event.uid())
        };
        let recurrence = event
            .recurrence
            .as_ref()
            .map(|r| format!(", {}", r.describe()))
            .unwrap_or_default();
        self.log(
            now,
            "delete_event",
            format!(
                "deleted event {id} {:?} on {} {}..{}{} ({removed} component(s))",
                event.title,
                event.calendar_id,
                event.start.iso(),
                event.end.iso(),
                recurrence
            ),
            true,
            "no trash: recreate the event from this audit entry to undo",
        );
        Ok(())
    }

    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::Date;
    use crate::demo::demo_store;

    fn demo_api(perms: AgentPermissions) -> AgentApi {
        let focus = Date::new(2026, 12, 15).unwrap();
        AgentApi::new(demo_store(focus), perms)
    }

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime {
        DateTime::at(Date::new(y, mo, d).unwrap(), h, mi)
    }

    #[test]
    fn default_grant_reads_summaries_not_details() {
        let mut api = demo_api(AgentPermissions::default());
        let now = 1_700_000_100;
        assert!(!api.list_calendars().unwrap().is_empty());
        let occ = api
            .occurrences_between(at(2026, 12, 1, 0, 0), at(2027, 1, 1, 0, 0))
            .unwrap();
        assert!(!occ.is_empty());
        // Window cap and inverted window refused.
        assert!(api
            .occurrences_between(at(2026, 1, 1, 0, 0), at(2028, 1, 1, 0, 0))
            .is_err());
        assert!(api
            .occurrences_between(at(2027, 1, 1, 0, 0), at(2026, 1, 1, 0, 0))
            .is_err());
        let id = api.store.events[0].id.clone();
        assert!(api.get_event(&id, now).is_err());
        assert!(api.export_ics("work", at(2026, 12, 15, 0, 0), now).is_err());
        assert!(api
            .create_event(
                "work",
                "Nope",
                at(2026, 12, 16, 9, 0),
                at(2026, 12, 16, 10, 0),
                "",
                "",
                true,
                now
            )
            .is_err());
        assert!(api.delete_event(&id, true, now).is_err());
        assert_eq!(api.audit().len(), 4);
        assert!(api.audit().iter().all(|e| !e.ok));
    }

    #[test]
    fn details_reads_and_export_audited() {
        let perms = AgentPermissions {
            can_read_details: true,
            ..AgentPermissions::default()
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_100;
        let id = api.store.events[0].id.clone();
        let event = api.get_event(&id, now).unwrap();
        assert_eq!(event.id, id);
        let ics = api.export_ics("work", at(2026, 12, 15, 0, 0), now).unwrap();
        assert!(ics.contains("BEGIN:VCALENDAR"));
        assert_eq!(api.audit().len(), 2);
        assert!(api.audit().iter().all(|e| e.ok));
    }

    #[test]
    fn create_update_delete_flow_never_overwrites() {
        let perms = AgentPermissions {
            can_read: true,
            can_read_details: false,
            can_control: true,
            require_confirmation: false,
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_100;
        let before = api.store.events.len();
        // Unknown calendar and invalid ranges refused, not stored.
        assert!(api
            .create_event(
                "nope",
                "X",
                at(2026, 12, 16, 9, 0),
                at(2026, 12, 16, 10, 0),
                "",
                "",
                false,
                now
            )
            .is_err());
        assert!(api
            .create_event(
                "work",
                "X",
                at(2026, 12, 16, 10, 0),
                at(2026, 12, 16, 9, 0),
                "",
                "",
                false,
                now
            )
            .is_err());
        assert_eq!(api.store.events.len(), before);
        let id = api
            .create_event(
                "work",
                "Agent sync",
                at(2026, 12, 16, 9, 0),
                at(2026, 12, 16, 10, 0),
                "Room 1",
                "notes",
                false,
                now,
            )
            .unwrap();
        assert_eq!(api.store.events.len(), before + 1);
        api.update_event(
            &id,
            Some("Agent sync v2"),
            None,
            None,
            None,
            None,
            false,
            now,
        )
        .unwrap();
        assert_eq!(api.store.event(&id).unwrap().title, "Agent sync v2");
        // Delete always needs confirmation even with it disabled
        // for ordinary control.
        assert!(api.delete_event(&id, false, now).is_err());
        assert!(api.store.event(&id).is_some());
        api.delete_event(&id, true, now).unwrap();
        assert!(api.store.event(&id).is_none());
        let last = api.audit().last().unwrap();
        assert!(last.detail.contains("Agent sync v2"));
        assert!(api.delete_event(&id, true, now).is_err());
    }

    #[test]
    fn search_cannot_probe_descriptions_without_details_grant() {
        let mut api = demo_api(AgentPermissions::default());
        let now = 1_700_000_100;
        // Plant a description-only word on a copy of the store.
        let id = api.store.events[0].id.clone();
        api.store
            .events
            .iter_mut()
            .find(|e| e.id == id)
            .unwrap()
            .description = "zebraunicorn secret plan".into();
        let hits = api
            .search_events("zebraunicorn", at(2026, 12, 15, 0, 0), now)
            .unwrap();
        assert!(hits.is_empty());
        api.permissions.can_read_details = true;
        let hits = api
            .search_events("zebraunicorn", at(2026, 12, 15, 0, 0), now)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(api
            .audit()
            .iter()
            .any(|e| e.action == "search_events" && e.ok));
    }

    #[test]
    fn actions_catalog_marks_unavailable_verbs() {
        let api = demo_api(AgentPermissions::default());
        let actions = api.actions();
        let find = |name: &str| actions.iter().find(|a| a.name == name).unwrap();
        assert!(!find("get_event").allowed);
        assert!(find("delete_event").requires_confirmation);
        assert!(!find("import_ics").allowed);
        assert!(!find("send_invitation").allowed && find("send_invitation").requires_confirmation);
    }

    #[test]
    fn import_ics_is_additive_bounded_and_never_overwrites() {
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:imported-1@example\r\nDTSTART:20261220T090000Z\r\nDTEND:20261220T100000Z\r\nSUMMARY:Imported one\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:imported-2@example\r\nDTSTART:20261221T090000Z\r\nDTEND:20261221T100000Z\r\nSUMMARY:Imported two\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let now = 1_700_000_100;
        // Default grant cannot import; unconfirmed cannot either.
        let mut denied = demo_api(AgentPermissions::default());
        assert!(denied.import_ics("work", ics, true, now).is_err());
        let perms = AgentPermissions {
            can_control: true,
            require_confirmation: false,
            ..AgentPermissions::default()
        };
        let mut api = demo_api(perms);
        let before = api.store.events.len();
        assert!(api.import_ics("work", ics, false, now).is_err());
        assert!(api.import_ics("nope", ics, true, now).is_err());
        assert!(api.import_ics("work", "not ics at all", true, now).is_err());
        assert_eq!(api.store.events.len(), before);
        let (imported, skipped, _warnings) = api.import_ics("work", ics, true, now).unwrap();
        assert_eq!(imported.len(), 2);
        assert_eq!(skipped, 0);
        assert_eq!(api.store.events.len(), before + 2);
        assert!(api
            .store
            .events
            .iter()
            .filter(|e| imported.contains(&e.id))
            .all(|e| e.calendar_id == "work"));
        // Re-import skips duplicates instead of overwriting.
        let (again, skipped, _) = api.import_ics("work", ics, true, now).unwrap();
        assert!(again.is_empty());
        assert_eq!(skipped, 2);
        assert_eq!(api.store.events.len(), before + 2);
    }

    #[test]
    fn send_invitation_prepares_ics_never_sends() {
        let perms = AgentPermissions {
            can_read: true,
            can_read_details: true,
            can_control: true,
            require_confirmation: false, // invitation must still confirm
        };
        let mut api = demo_api(perms);
        let now = 1_700_000_100;
        // Give the first event attendees (facade cannot set them).
        let id = api.store.events[0].id.clone();
        api.store.events[0].attendees = vec!["sam@example.com".into()];
        assert!(api
            .send_invitation(&id, at(2026, 12, 15, 0, 0), false, now)
            .is_err());
        assert!(api
            .send_invitation("ghost", at(2026, 12, 15, 0, 0), true, now)
            .is_err());
        let inv = api
            .send_invitation(&id, at(2026, 12, 15, 0, 0), true, now)
            .unwrap();
        assert!(!inv.sent);
        assert_eq!(inv.attendees, vec!["sam@example.com".to_string()]);
        assert!(inv.ics.contains("METHOD:REQUEST"), "{}", inv.ics);
        assert!(inv.ics.contains("ATTENDEE"));
        assert!(inv.warnings.iter().any(|w| w.contains("not sent")));
        // Audit carries counts, never attendee addresses.
        assert!(api
            .audit()
            .iter()
            .all(|e| !e.detail.contains("sam@example.com")));
        // No attendees -> refused; missing grants -> refused.
        let bare = api
            .store
            .events
            .iter()
            .find(|e| e.attendees.is_empty())
            .unwrap()
            .id
            .clone();
        assert!(api
            .send_invitation(&bare, at(2026, 12, 15, 0, 0), true, now)
            .is_err());
        let mut denied = demo_api(AgentPermissions::default());
        assert!(denied
            .send_invitation(&id, at(2026, 12, 15, 0, 0), true, now)
            .is_err());
    }
}

# Crabby Calendar

Month/week/day/agenda/year views, recurrence with exceptions,
reminders, ICS import/export (events, tasks, journal,
free/busy), CalDAV protocol and sync (auth negotiation:
Auto/Basic/Digest RFC 7616/Bearer RFC 6750 in
`src/dav_auth.rs`, plus RFC 6764 `/.well-known/caldav`
discovery; Bearer tokens mint/refresh from the shared OAuth
vault in `src/oauth_vault.rs` — blank token in the dialog
mints calendar-scoped tokens from the Crabby Mail sign-in
grant read directly from the shared OS keychain
(`src/keychain.rs`, Leap-21, identical addressing/backend to
Mail; rotation written back, revoked grants deleted, env
refresh token only as session fallback), cached with
rotation tracking; Microsoft accounts sync over Microsoft
Graph instead (`src/graph.rs`: no CalDAV endpoint exists for
Microsoft 365; Leap-22 delta sync persists the
`@odata.deltaLink` bound to account + Graph calendar +
local calendar + window, spends it host-pinned for
changes/`@removed` tombstones only, and falls back to an
honest full resync with in-window pruning on token expiry
(410/`syncStateNotFound`), window roll, or binding
mismatch; GUI create/edit/delete in the Microsoft-mapped
calendar queues persisted pending writes — delete needs a
confirming second click — replayed in order at the start
of a sync round, re-keying created events to `graph:<id>`,
keeping the queue intact on 401/403/429/5xx/transport
failure with the server delay surfaced, and dropping
already-gone 404 writes with a warning; a write is only
reported sent after Graph accepts it); mock-tested, no
live provider proof yet),
scheduling
assistant, availability and conflict planning, sharing/RSVP,
and a semantic agent facade. Pure Rust; the binary renders
with the Crabby UI engine.

## Presence (`src/presence.rs`)

- **Working location**: weekly pattern (home/office/custom/off)
  with per-date overrides, plan windows, and hybrid counts.
- **Out of office**: blocks with decline-new / decline-all /
  notify-only policy, invitation planning, existing-meeting
  conflict listing, and an auto-reply draft. Nothing declines
  an invitation or sends a reply automatically; the user
  confirms.
- **Focus time**: weekly focus windows expanded to concrete
  blocks and audited against real occurrences (planned vs
  intruded minutes, merged overlaps, protected percent, next
  focus block). All-day and cancelled events never intrude.
- **Day brief / next up**: location, away state, merged busy
  minutes, longest gap, planned focus, and a human countdown
  to the next occurrence.
- Profile serialization is a versioned, bounded, strict local
  text format (`crabby-presence 1`); unknown lines are an
  error, never silently dropped.
- Agent facade: `presence_day_brief`, `presence_focus_audit`,
  `presence_ooo_conflicts`, `presence_next_up` (read-only,
  audited). GUI surfaces for presence settings and the day
  brief, plus store persistence of the profile, are owed.

## Availability documents (`src/vavailability.rs`, Leap-15)

- RFC 7953 `VAVAILABILITY` with nested `AVAILABLE` periods:
  bounded parse/write (`BUSYTYPE`, `PRIORITY`, organizer,
  categories, TZID preserved as written, unknown properties
  verbatim), recurrence via the same RRULE text/expansion as
  events with EXDATE/RDATE applied.
- Merged free-span expansion clipped to the document window,
  busy complement, `is_available_at`/next-available, and
  validation diagnostics (inverted/overlapping/out-of-window
  periods). No periods means available for the whole window;
  neither means empty, never invented.
- `parse_ics` surfaces documents on `IcsImport::availability`;
  `--ics` import persists them in the store file
  (`meta-availability`, dedupe by UID). Agent facade:
  `preview_availability` (stateless ICS preview, audited;
  bus catalog wiring owed outside this crate).
- Honest limits: wall-clock frame as written (TZID not
  converted, like tasks/journal), no GUI surface, no CalDAV
  availability-collection wiring, no real-server proof.

## Calendar metadata + conference links (`src/calendar_meta.rs`)

- RFC 7986 VCALENDAR metadata: bounded parse/write of
  NAME/DESCRIPTION (LANGUAGE kept), UID, LAST-MODIFIED, URL,
  SOURCE, REFRESH-INTERVAL, COLOR, CATEGORIES, IMAGE;
  X-WR-CALNAME/CALDESC are read fallbacks only, unknown
  properties preserved verbatim.
- COLOR normalisation (hex + common CSS-name subset) and
  apply-to-local-calendar; subscription planning (webcal ->
  https, credential/non-web sources refused, refresh clamped
  5m..7d with failure backoff; plan only, no fetch); IMAGE
  display plans (remote never fetched here, inline capped).
- Per-event CONFERENCE with FEATURE/LABEL, URI safety
  (script/data/file refused; credentials/plaintext cautioned)
  and a safest/video-first join planner whose labels never
  leak the raw URI. No GUI join button, fetcher or image
  loading yet.

PARTICIPANT: `crates/crabby-calendar/src/participant.rs` parses/writes RFC 9073 PARTICIPANT components (unknown types/properties preserved) and plans a de-duplicated roster against ATTENDEE lines. Library/planner only; GUI roster and CalDAV server proof owed.

VALARM extensions: `crates/crabby-calendar/src/alarm_ext.rs` parses/writes RFC 9074 ACKNOWLEDGED, PROXIMITY and RELATED-TO (snooze) alarms and plans delivery (acknowledged never re-fires, proximity never fires on time alone, snooze cycles invalid). Library/planner only; no location source, OS notification, GUI surface, or CalDAV server proof yet.

JSCalendar: `crates/crabby-calendar/src/jscalendar.rs` converts RFC 8984 Event/Task/Group JSON to and from the local event model (recurrence rules/overrides, participants with participation status, locations, links, keywords, alerts, free/busy, all-day), with an explicit loss list for fields with no local equivalent (privacy, color, relatedTo, rscale/skip, task progress, extra locations/rules) and a top-level patch planner for JMAP-for-Calendars style updates. Leap-22 surfaces it: `--jscalendar in.json` imports (bounded, dedupe by id, losses printed; merges+persist with `--store`, in-memory alone), `--export-jscalendar out.json` exports per-calendar Groups, and the agent facade gains gated `import_jscalendar` (always confirms, additive, losses as warnings) / `export_jscalendar` (details grant, audited) verbs. Still no JMAP transport or real-server proof.

Timeline drag (Leap-24): week/day timed blocks drag to
move (including across days) and bottom-edge drag
resizes the end, with 15-minute snapping, clamping to
the visible 06:00-22:00 window, and a ghost preview
showing the drop time. A press that does not move stays
a click and opens the event; Escape cancels. Drops go
through the editor save path (persist + Microsoft
pending-write queue mirror). Recurring occurrences and
all-day events are refused by name and point at the
editor, which owns series/exception semantics; keyboard
users keep the editor path. Pure planner in
`src/views.rs` (`plan_drag`); real-desktop pointer proof
owed (TESTING_BACKLOG Calendar section).

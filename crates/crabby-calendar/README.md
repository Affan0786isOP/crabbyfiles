# Crabby Calendar

Month / week / day / agenda calendar on the Crabby UI engine (own
platform/render/text/theme crates, pure Rust, no frameworks, no
webview, no new dependencies, no emojis — icons are drawn shapes).
Light / Dark / Glass themes; glass is chrome-only, dialogs and the
search card are opaque overlays.

## Run

```sh
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --theme light
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --ics my.ics
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --store ~/calendar.crabby
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --render out.png
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --once
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --export-ics out.ics
```

Without `--ics`/`--store` it opens clearly-labelled demo data
(badge in the header) anchored to `--date` (default today, UTC).
With `--store PATH` calendars and events persist to that local
file (atomic save on every create/delete/visibility change; a
missing file starts a fresh store with one Personal calendar).
`--ics` and `--store` are mutually exclusive for now.

## Core (`src/lib.rs`, pure std)

- `datetime` + `tz` — civil date/time math; timezone model: UTC,
  fixed offsets, floating wall time are exact; common named IANA
  zones (50+ in the embedded table) convert with real DST rules,
  including spring-forward gaps and fall-back overlaps; named
  zones outside the table are preserved but labelled **offset
  unresolved** (nothing fakes a conversion). Historical rule
  changes are not modelled — current rules only.
- `reminders` — delivery state machine over the computed
  triggers: fire-once dedupe per occurrence, snooze presets
  (incl. tomorrow 9 AM), dismiss, missed-after-grace handling,
  persisted state.
- `sync_session` — CalDAV round bookkeeping: ETag/dirty state
  transitions (edit-during-upload safe), conflict recording and
  keep-local/keep-remote/keep-both resolution, sync-token
  advance only on full success, exponential backoff, persisted.
- `model` — calendars with colours/visibility, events, reminders,
  recurrence (DAILY/WEEKLY/MONTHLY/YEARLY, INTERVAL, COUNT, UNTIL,
  BYDAY incl. ordinal `2TU`/`-1FR`, BYMONTHDAY incl. `-1`, BYMONTH,
  EXDATE/RDATE), search, reminder scheduling, conflict detection.
- `views` — month (6x7 grid, chip overflow), week/day timelines
  with overlap columns, agenda grouping.
- `ics` — RFC 5545 import/export basics: unfolding, escaping,
  DATE/floating/UTC/TZID times, DURATION, RRULE, EXDATE/RDATE,
  VALARM relative triggers, 75-octet folding. Unsupported RRULE
  parts (BYSETPOS, BYYEARDAY, ...) import the event without
  recurrence plus a warning instead of failing.
- `agent` — semantic facade: occurrence/summary reads, audited
  details reads, create/update/delete behind permissions +
  confirmation.
- `persist` — lossless local store file (`crabby-calendar-store
  v1`, line-oriented, strict load, atomic write-temp-fsync-rename):
  every calendar/event field round-trips, including recurrence,
  EXDATE/RDATE, reminders, attendees, status and timezone kind
  (named zones round-trip; legacy `named` records re-resolve
  against the embedded tz table on load).
- `demo` — labelled sample data; `png` — headless screenshot writer.
- `exceptions` — detach/cancel/restore a single recurring occurrence
  (EXDATE + standalone edited copy, atomic validation, reminders/
  attendees/timezone preserved); recurrence summary in the sidebar.
  No persisted series-to-detached linkage field yet.

## Not yet (honest stubs)

- Demo and `--ics` sessions are in-memory only (use `--store` to
  persist, `--export-ics` to export); importing ICS *into* a store
  is not wired yet. CalDAV: the protocol layer (`src/caldav.rs`:
  discovery, calendar-query/sync-collection/multiget REPORTs,
  conditional PUT/DELETE, multistatus parsing, sync planner with
  conflict detection) is implemented and unit-tested; the HTTPS
  transport + credential vault wiring is the host's next step, so
  no live server sync is claimed yet. No Google sync, no invitations
  sending, no OS notifications for reminders (the delivery engine
  decides what is due; posting is the host's job), no full IANA
  database (embedded common-zone rules only), no event editing beyond
  create/delete-series, week start fixed to Monday in the GUI
  (the view models accept any start day).

## Agent API

`src/agent.rs` is a semantic facade for agents/automation,
following the suite pattern: explicit permissions, confirmation
for control actions, and an audit entry for every control attempt
and sensitive read. Descriptions and attendee addresses need
their own `can_read_details` grant (default off; withheld from
summaries/search and audited when read, including ICS export).
Deleting an event series always requires explicit confirmation
(there is no trash; the audit entry records enough to recreate
it). Create never overwrites an existing series; there is no ICS
import or invitation verb. Library facade only, not a network
service or MCP endpoint, until a suite agent bus with caller
authentication exists.

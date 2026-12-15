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
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --render out.png
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --once
cargo run --manifest-path crates/crabby-calendar/Cargo.toml -- --export-ics out.ics
```

Without `--ics` it opens clearly-labelled demo data (badge in the
header) anchored to `--date` (default today, UTC).

## Core (`src/lib.rs`, pure std)

- `datetime` — civil date/time math; timezone model: UTC, fixed
  offsets, floating wall time are exact; named IANA zones imported
  from ICS are preserved but labelled **offset unresolved** (no tz
  database / DST rules yet — nothing fakes a conversion).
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
- `demo` — labelled sample data; `png` — headless screenshot writer.

## Not yet (honest stubs)

- No persistence: new/deleted events live in memory; use
  `--export-ics` to save. No CalDAV/Google sync, no invitations
  sending, no OS notifications for reminders (they are computed and
  listed in the sidebar), no tz database, no event editing beyond
  create/delete-series, week start fixed to Monday in the GUI
  (the view models accept any start day).

## Coordinator merge note

Built in isolation: this crate is **not** in the root workspace yet.
Its `Cargo.toml` carries an empty `[workspace]` table so it builds
standalone. To merge: add `"crates/crabby-calendar"` to the root
workspace members, delete that table and this crate's `Cargo.lock`
and `target/`.

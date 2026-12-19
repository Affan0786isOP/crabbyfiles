# Crabby Clock

Standalone clock app for the Crabby suite: analog + digital
world clock with DST rules, stopwatch with laps, multiple
countdown timers, repeating alarms with snooze, and focus
(pomodoro) cycles — on the shared Crabby UI
engine (own platform/render/text/theme crates, pure Rust, no
frameworks, no webview, no new dependencies, no emojis).

The crate is a member of the root workspace and builds with
`cargo test -p crabby-clock` (or by manifest path).

## Run

```sh
cargo run --manifest-path crates/crabby-clock/Cargo.toml
cargo run --manifest-path crates/crabby-clock/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-clock/Cargo.toml -- --store ~/alarms.crabby
cargo run --manifest-path crates/crabby-clock/Cargo.toml -- --theme glass --tab alarms --render out.png
```

Screenshot QA states render headlessly with
`CRABBY_CLOCK_RENDER_STATE=<state> --render out.png` (frozen
demo data, real activation paths), including `alarm-new`,
`focus-paused`, `24-hour`, `spanish`, `locale-fr`, `world-page2`,
`timer-custom` and `clock-no-seconds`; unknown names leave the demo
untouched.

Alarms, timers, focus, stopwatch, pins and preferences
persist only with `--store PATH` (durable atomic
write-temp-then-rename, owner-only on Unix; the v5 store
adds timer repeat cycles, focus daily totals and
locale/seconds preferences, and v2/v3/v4 stores
and legacy v1 alarm files still load). Every save also
writes a last-good backup (`PATH.bak`); a primary store
that is missing, oversized or corrupt recovers from that
backup, labelled in the status line, and a store where
neither copy parses is left untouched instead of being
overwritten (deleting Clock state means deleting both
files). A store written by a newer Clock version is
refused outright rather than recovered from the older
backup, so it is never overwritten by this build; record
counts, ids, labels and instants are capped/range-checked
on load, and a save that would write unloadable state is
refused before either file is touched. A running timer or focus phase records
its absolute end, so it keeps counting across a restart; one
that expired while the app was closed restores as Finished
(timer) or completes exactly that one phase and arms the
next, labelled (focus). A paused focus phase keeps its
remaining time. The store parser is strict about corruption:
duplicate alarm/timer ids or singleton records, timer/focus
state-remaining-end inconsistencies, out-of-range durations
or totals, and oversized files are refused with the line
named rather than silently clamped or repaired; model
arithmetic saturates instead of wrapping at extreme
timestamps/durations.

## Window

Light, Dark and Glass themes, in English, Spanish, German,
French or Portuguese (`--locale fr`, legacy `--lang`,
`CRABBY_CLOCK_LOCALE`, `CRABBY_CLOCK_LANG`, `CRABBY_LOCALE`,
the persisted preference, `LC_ALL`/`LANG`; unsupported
`--locale` exits 2, regional tags reduce to the language;
chrome, headings, primary buttons, empty states and the
long date are localised, status sentences with embedded
labels remain English; the 12/24-hour choice defaults from
the locale only until a preference is saved, after which
`--locale` does not change it). Tabs: Clock (analog
face with optional seconds hand, digital time, next-alarm
countdown, 88-city world clock paged two columns at a time
with solar day/night markers, DST badges, and a selected
city's next DST transition, 9-17 overlap and approximate
sunrise/sunset), Stopwatch (laps with fastest/slowest
highlighting, average and CSV/text export in the core),
Timer (presets, stepper or typed custom durations like
`1h30m`/`1:30` with an optional label, repeat cycles,
progress bars), Alarms (editor with repeat days, toggle
switches, snooze / dismiss banner when ringing), Focus
(pomodoro cycles with progress ring, cycle dots,
configurable durations, lifetime and today totals). The
world clock filters by accent-insensitive city/country/
alias search (`sao paulo`, `nyc`, `uk`; Enter selects the
first match); stopwatch laps show the gap to the fastest lap with
spread and a projected 10-lap total; the alarm editor lists
the next-up schedule as merged occurrences across alarms (a
repeating alarm appears once per occurrence, snooze first)
and a ringing alarm snoozes 5, 10 or 30 minutes. Planning
depth (Leap-2): the selected city also shows the DST
transition after next plus civil dawn/dusk and solar noon
(white nights report no dusk rather than inventing one);
timer cards show the projected finish across all remaining
repeat cycles, labelled as a resume/start-now projection
when not running; the focus tab plans the coming phases
back to back with the set-finish time (an earliest-finish
projection, since real phases wait to be started).
Insight depth (Leap-3): the stopwatch also shows lap
median, a consistency score and first/second-half trend
(negative split called out), with lap rankings and a
projected finish range in the core; the focus tab tracks
a daily goal of two full sets with percent and
earliest-finish ETA; the alarm editor warns when two
alarms ring within 10 minutes of each other in the next
day. The core also carries a snooze-escalation policy
(shrinking intervals, then no more snoozes), named
interval programs (work/rest rounds), iCalendar export of
enabled alarms (UTC-anchored `alarms_ics`, plus
`alarms_ics_tz`, which anchors to a named city's wall time
with an explicit-transition `VTIMEZONE` so a weekly rule
keeps its local time across DST; both fold lines at 75
octets), a multi-day meeting-overlap finder, an
hour-by-hour conversion table with date-line shifts, and
offset-difference labels, all read-gated in the agent
facade. Calendar/speech depth (Leap-6, core + agent facade; no
new GUI surface yet): Easter computus and movable feasts,
fiscal and 4-4-5 retail calendars, RFC 5545 RRULE-subset
expansion with exclusions, interval algebra, drift
estimation, twilight bands and solar position, spoken
time with an announcement queue, and milestones.
Planning depth (Leap-4, core + agent facade; no new
GUI surface yet): calendar recurrence (daily/weekly/monthly/
yearly with clamp-or-skip month-end policies) and
business-day arithmetic with caller-supplied holidays,
natural-language "when" parsing (`tomorrow 7am`, `in 2
hours`, `next friday 18:00`, `25 dec 2026`; fixed-offset
only, so a wall time in a DST gap/fold still needs the
city-aware resolver), sleep-cycle bedtime/wake options and
nightly sleep summaries (a planning heuristic, not medical
advice), daylight-year analytics (longest/shortest day,
sunrise/sunset extremes, polar counts) and DST-year
summaries with offset timelines, alarm DST gap/fold impact
(the dates a daily 02:30 alarm never rings or rings twice
in a given city), a multi-timer finish timeline across
repeat cycles, and stopwatch pace plans (even, negative-
and positive-split targets with required remaining pace).
All new agent reads are read-gated like the Leap-3 reads. Space
starts/pauses the stopwatch or focus phase, L records a lap
(only while running). Alarms that come due while another is
ringing queue and ring next after snooze/dismiss, including
multiple alarms missed while closed. The GUI caps alarms and
timers at 200 each (matching the agent facade), laps at
1,000, and timer extension at 7 days, refusing with a status
note instead of growing without bound; list panels name how
many entries are not shown when they overflow. Stored labels
are sanitised (controls/bidi/zero-width stripped, length
capped) before they reach the status line, banners, cards or
accessible names, and duplicate/invalid store ids are
repaired on load and reported.

Local offset discovery follows the Crabby Shell precedent:
`--offset-min`, else `CRABBY_TZ_OFFSET_SECS`, else
`date +%z` on Unix, else UTC — and the window labels which
source was used. An env value that is not a real whole-minute
offset (UTC-12:00..UTC+14:00) is ignored and discovery falls
through instead of truncating or wrapping it.

## Honest limits

- DST is an era-aware rule engine (US/Canada from 1987,
  EU/UK from 1996, Sydney/Auckland from their 2007
  seasons, Egypt from 2015 incl. the 2015-2022 abolition,
  Mexico 1996-2022 and Brazil 2015-2019 before their
  abolitions, Israel from 2013, Chile from 2020, Cuba from
  2024, Ukraine from 1997, Paraguay 2016-2024 then
  permanent -03, Greenland from its 2023 standard-offset
  change with EU-instant DST from 2024), not a full
  timezone database: instants
  before a family's modelled era, one-off decree changes
  outside those eras, and historical standard-offset
  changes are not modelled, and the checked DST helpers
  return None there instead of guessing. Future years
  extrapolate current rules. Zones whose rules are
  decree-driven (Morocco/Casablanca, whose Ramadan
  negative-DST dates are set annually) are not listed.
  The world clock labels this.
- Sunrise/sunset is a NOAA approximation from city-centre
  coordinates (a few minutes); it is labelled approximate
  and is not an almanac.
- Alarms ring only while Crabby Clock is running; there is
  no system alarm service wired up yet.
- The agent API is a library facade with permissions,
  confirmation and audit; it is not a network endpoint until
  a suite agent bus with caller authentication exists.
- Civil time is proleptic Gregorian with astronomical year
  numbering (year 0 is 1 BC) and 86,400-second days: leap
  seconds are not modelled, so a `:60` second is rejected by
  the parsers rather than mapped onto a Unix timestamp.

## Core (`src/lib.rs`)

- `time` — civil date/time conversion (Hinnant algorithms,
  saturating at `i64` extremes, with `checked_*` variants
  that reject invalid dates/times instead of normalising
  them), leap-year/month-length/day-of-year/ISO-week
  helpers, strict offset and time-of-day parsing, ISO
  date/datetime format and parse, fixed-offset formatting,
  offset discovery, durations.
- `model` — stopwatch (laps, stats, CSV/text export),
  countdown timers (incl. repeat cycles without drift and
  finish projection across cycles), alarms (next trigger,
  multi-occurrence previews, repeat days, snooze,
  triggered-between window), focus cycles (lifetime and
  daily totals, back-to-back phase plan and set finish),
  88 world cities with coordinates and search aliases. All
  state machines take `now` as a parameter for
  deterministic tests; previews are capped at 64 entries.
- `solar` — NOAA sunrise/sunset estimate and daylight
  test for world cities, with polar day/night reported
  honestly; `daylight_summary` adds civil dawn/dusk and
  solar noon, refusing invalid dates/coordinates/offsets
  instead of extrapolating.
- `strings` — UI chrome strings and long-date formatting
  for en/es/de/fr/pt, locale detection and hour-format
  defaults. Self-contained until a shared suite strings
  module exists.
- `dst` — era-aware DST rule families, effective offset,
  next transition and bounded transition lists
  (`next_transitions`, `transitions_between`), local-time
  gap/repeat resolution, and checked variants that refuse
  pre-era instants.
- `persist` — strict line-oriented v5 store (alarms, timers
  incl. repeat cycles, focus incl. running/paused phase and
  daily totals, stopwatch, pins, prefs incl. locale and
  seconds hand), durable atomic save with last-good `.bak`
  recovery; v2/v3/v4 stores and legacy v1 alarm files load,
  and older builds refuse v5 as a future version instead of
  dropping the new fields.
- `agent` — semantic facade: list/next-alarm/next-timer/
  upcoming-alarms/world-clock/city-search/city-detail
  (incl. dawn/dusk/solar noon)/city-transitions/focus/
  focus-plan/stopwatch/planning (parse-when, sleep options,
daylight/DST year, offset timeline, alarm DST impact,
timer timeline, pace plan) reads, add/update/enable/snooze/delete alarm, timer
  add/start/pause/reset/delete/extend/set-cycles, focus
  start/pause/reset/skip/configure and stopwatch
  start/pause/lap/reset behind permissions + confirmation
  (gate before id lookup,
  so refused callers cannot probe ids), bounded audit trail
  with a dropped-entry count. Labels are trimmed and blank,
  control-character or overlong labels are refused rather
  than silently changing across a store roundtrip; timer and
  focus control takes Unix seconds, so starts/pauses land on
  a whole-second boundary. Read denials are not audited by
  the facade itself (host bus audit covers calls).
- `planner` — Leap-4 planning: `CivilDate` arithmetic,
  recurrence rules and business days, clock-time and
  natural "when" parsing, sleep-cycle options/summaries,
  daylight-year and DST-year analytics, offset timelines,
  alarm DST gap/fold impact, timer finish timeline and
  stopwatch pace plans. Pure, capped, hostile-input safe.
- `leap8` — Leap-8 depth (core + agent facade; no new GUI
  surface yet): world-calendar conversion (Julian, Coptic,
  Ethiopic, tabular Islamic, Hebrew with postponement
  rules, 33-year-cycle arithmetic Jalali, Maya Long Count /
  Calendar Round, Chinese sexagenary years — tabular and
  arithmetic variants are labelled as such and can differ
  a day from observed/official calendars), computing-epoch
  interchange (FILETIME, .NET ticks, WebKit microseconds,
  Cocoa, Excel 1900/1904 serials with the fictitious
  1900-02-29 refused, OLE Automation dates, classic Mac
  seconds with era wrap, checked Unix sub-second scales),
  a quiet-hours alarm policy (wrap-midnight windows with
  start-day masks, defer/suppress/exempt, batch staggering
  so deferred alarms do not pile up, snooze-through-quiet,
  overlap minutes), analog hand geometry (angles, next
  coincidence/opposition/right-angle, mirror readings,
  swapped-hand validity) and SMPTE timecode (29.97/59.94
  drop-frame labelling, strict parsing), and ISO 8601
  time-interval / repeating-interval parsing and bounded
  expansion. Pure, capped, hostile-input safe; read-gated
  in the agent facade (`world_calendar`, `epoch_readings`,
  `quiet_check`, `timecode`).
- `leap6` — Leap-6 calendar/speech depth: Easter computus
  (Western and Orthodox) and movable feasts, fiscal and
  4-4-5 retail calendars, an RFC 5545 RRULE subset
  (FREQ/INTERVAL/COUNT/UNTIL/BYDAY/BYMONTHDAY/BYMONTH/
  BYSETPOS/WKST) with EXDATE exclusions at a fixed offset,
  interval algebra with gap/slot finding, clock drift/skew
  estimation with outlier rejection, civil/nautical/
  astronomical twilight bands, solar elevation/azimuth and
  generic depression-angle / shadow-factor times,
  spoken-time phrasing with a coalescing accessibility
  announcement queue and countdown announcement schedule,
  and countdown/anniversary milestones. Pure, capped,
  hostile-input safe; read-gated in the agent facade.

- `leap7`..`leap23` — successive depth bundles, each pure,
  capped and hostile-input safe, documented at the top of
  its module and summarised in `src/lib.rs`: sidereal time
  and cron (7), world calendars and epoch interchange (8),
  TZif/POSIX-TZ and iCalendar import (9), prayer times and
  roster fatigue (10), historical chronology and
  accessibility announcements (11), full RFC 5545 recurrence
  and scheduling optimisation (12), clock synchronisation
  and holiday rules (13), TZif writing and leap-second data
  (14), PTP/metrology/TLE and `OnCalendar` (15), NTP/NMEA
  wire formats and Quartz cron (16), longwave radio time
  codes and logical clocks (17), horology and Aztec/Pawukon
  calendars (18), OSM `opening_hours`, GTFS and GNSS time
  (19), relativistic and geochronology timing (20), pulsar/
  cosmology/queueing/reliability timing (21),
  pharmacokinetic, thermal, battery, acoustic, radar/sonar
  and control timing (22/22b), and fluid, diffusion,
  kinetics, population, astrophysical and geophysical
  timescales (23). The agent facade exposes read-gated
  representative verbs for every bundle through Leap-23.

## Tests

```sh
cargo test --manifest-path crates/crabby-clock/Cargo.toml
```

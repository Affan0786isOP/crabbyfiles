# Crabby Clock

Standalone clock app for the Crabby suite: analog + digital
world clock with DST rules, stopwatch with laps, multiple
countdown timers, repeating alarms with snooze, and focus
(pomodoro) cycles — on the shared Crabby UI
engine (own platform/render/text/theme crates, pure Rust, no
frameworks, no webview, no new dependencies, no emojis).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching
the root workspace. Suite integration only needs to add
`crates/crabby-clock` to the root members list (and drop that
table and this crate's `Cargo.lock`).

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
`focus-paused` and `24-hour`; unknown names leave the demo
untouched.

Alarms, timers, focus, stopwatch, pins and preferences
persist only with `--store PATH` (durable atomic
write-temp-then-rename, owner-only on Unix; v2/v3 stores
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

Light, Dark and Glass themes. Tabs: Clock (analog face,
digital time, next-alarm countdown, 22-city world clock with
day/night icons and DST badges), Stopwatch (laps with
fastest/slowest highlighting and average), Timer (presets,
custom durations, progress bars), Alarms (editor with repeat
days, toggle switches, snooze / dismiss banner when
ringing), Focus (pomodoro cycles with progress ring, cycle
dots, configurable durations and totals). The world clock
filters by city/country search (Enter selects the first
match); stopwatch laps show the gap to the fastest lap with
spread and a projected 10-lap total; the alarm editor lists
the next-up schedule and a ringing alarm snoozes 5, 10 or
30 minutes. Space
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
  abolitions), not a full timezone database: instants
  before a family's modelled era, one-off decree changes
  outside those eras, and historical standard-offset
  changes are not modelled, and the checked DST helpers
  return None there instead of guessing. Future years
  extrapolate current rules. The world clock labels this.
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
- `model` — stopwatch, countdown timers, alarms (next
  trigger, repeat days, snooze, triggered-between window),
  focus cycles, world cities. All state machines take `now`
  as a parameter for deterministic tests.
- `dst` — era-aware DST rule families, effective offset,
  next transition, local-time gap/repeat resolution, and
  checked variants that refuse pre-era instants.
- `persist` — strict line-oriented v4 store (alarms, timers,
  focus incl. running/paused phase, stopwatch, pins, prefs),
  durable atomic save with last-good `.bak` recovery,
  v2/v3 stores and legacy v1 alarm files load.
- `agent` — semantic facade: list/next-alarm/world-clock/
  focus reads, add/update/enable/snooze/delete alarm, timer
  add/start/pause/reset/delete and focus start/pause/reset
  behind permissions + confirmation (gate before id lookup,
  so refused callers cannot probe ids), bounded audit trail
  with a dropped-entry count. Labels are trimmed and blank,
  control-character or overlong labels are refused rather
  than silently changing across a store roundtrip; timer and
  focus control takes Unix seconds, so starts/pauses land on
  a whole-second boundary. Read denials are not audited by
  the facade itself (host bus audit covers calls).
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-clock/Cargo.toml
```

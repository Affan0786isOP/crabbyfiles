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

Alarms, timers, focus, stopwatch, pins and preferences
persist only with `--store PATH` (atomic
write-temp-then-rename; v2/v3 stores and legacy v1 alarm
files still load). A running timer or focus phase records
its absolute end, so it keeps counting across a restart; one
that expired while the app was closed restores as Finished
(timer) or completes exactly that one phase and arms the
next, labelled (focus). A paused focus phase keeps its
remaining time.

## Window

Light, Dark and Glass themes. Tabs: Clock (analog face,
digital time, next-alarm countdown, 16-city world clock with
day/night icons and DST badges), Stopwatch (laps with
fastest/slowest highlighting and average), Timer (presets,
custom durations, progress bars), Alarms (editor with repeat
days, toggle switches, snooze / dismiss banner when
ringing), Focus (pomodoro cycles with progress ring, cycle
dots, configurable durations and totals). Spacedots, configurable durations and totals). The world clock
filters by city/country search (Enter selects the first
match); stopwatch laps show the gap to the fastest lap with
spread and a projected 10-lap total; the alarm editor lists
the next-up schedule and a ringing alarm snoozes 5, 10 or
30 minutes. Space
starts/pauses the stopwatch or focus phase, L records a lap.

Local offset discovery follows the Crabby Shell precedent:
`--offset-min`, else `CRABBY_TZ_OFFSET_SECS`, else
`date +%z` on Unix, else UTC — and the window labels which
source was used. An env value that is not a real whole-minute
offset (UTC-12:00..UTC+14:00) is ignored and discovery falls
through instead of truncating or wrapping it.

## Honest limits

- DST is a current-rules engine (US/EU/Australia/New
  Zealand families), not a full timezone database:
  historical rule changes are not modelled, and Cairo's
  Friday-based DST is not encoded, so it may be an hour off
  in its DST season. The world clock labels this.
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
- `dst` — DST rule families, effective offset and next
  transition per city.
- `persist` — strict line-oriented v4 store (alarms, timers,
  focus incl. running/paused phase, stopwatch, pins, prefs),
  atomic save, v2/v3 stores and legacy v1 alarm files load.
- `agent` — semantic facade: list/next-alarm/world-clock/
  focus reads, add/enable/delete alarm and add timer behind
  permissions + confirmation, audit trail.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-clock/Cargo.toml
```

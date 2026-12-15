# Crabby Clock

Standalone clock app for the Crabby suite: analog + digital
world clock, stopwatch with laps, multiple countdown timers,
and repeating alarms with snooze — on the shared Crabby UI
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

Alarms persist only with `--store PATH` (atomic
write-temp-then-rename). Stopwatch and timers are session
state by design.

## Window

Light, Dark and Glass themes. Tabs: Clock (analog face,
digital time, 16-city world clock with day/night icons),
Stopwatch (laps with fastest/slowest highlighting and
average), Timer (presets, custom durations, progress bars),
Alarms (editor with repeat days, toggle switches, snooze /
dismiss banner when ringing). Space starts/pauses the
stopwatch, L records a lap.

Local offset discovery follows the Crabby Shell precedent:
`--offset-min`, else `CRABBY_TZ_OFFSET_SECS`, else
`date +%z` on Unix, else UTC — and the window labels which
source was used.

## Honest limits

- No timezone database: offsets are fixed standard-time
  offsets, so daylight-saving transitions are **not**
  applied. The world clock labels this.
- Alarms ring only while Crabby Clock is running; there is
  no system alarm service wired up yet.
- The agent API is a library facade with permissions,
  confirmation and audit; it is not a network endpoint until
  a suite agent bus with caller authentication exists.

## Core (`src/lib.rs`)

- `time` — civil date/time conversion (Hinnant algorithms),
  fixed-offset formatting, offset discovery, durations.
- `model` — stopwatch, countdown timers, alarms (next
  trigger, repeat days, snooze, triggered-between window),
  world cities. All state machines take `now` as a parameter
  for deterministic tests.
- `persist` — strict line-oriented alarm store, atomic save.
- `agent` — semantic facade: list/next-alarm reads,
  add/enable/delete alarm and add timer behind permissions +
  confirmation, audit trail.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-clock/Cargo.toml
```

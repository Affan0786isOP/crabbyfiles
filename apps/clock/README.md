# Crabby Clock

World clock, stopwatch, countdown timers, alarms and focus
cycles in one small app on Crabby's own UI engine — pure
Rust, no webview, no telemetry. Tier 3 companion app;
manifest: `apps/clock/app.toml` (schema:
`docs/APP_MANIFEST.md`), crate: `crates/crabby-clock`,
binary/package id: `crabby-clock`.

## What it does

- 85-city world clock with current US/EU/AU/NZ/Egypt/
  Israel/Chile/Cuba DST rule families, solar day/night
  markers, next-transition and approximate sunrise/sunset
  for the selected city. A rules engine, not a full
  timezone database.
- Stopwatch with laps, countdown timers (presets, typed
  durations, repeat cycles), weekday-repeating alarms
  with snooze, and focus (pomodoro) cycles with daily
  totals.
- State persists only with an explicit `--store PATH`:
  owner-only atomic writes with a last-good `.bak`; a
  corrupt primary recovers from the backup and is left
  untouched, and a newer-format store is refused rather
  than overwritten. Running timers/focus keep counting
  across a restart from their recorded end.
- Chrome localized en/es/de/fr/pt (`--locale`, legacy
  `--lang`, `CRABBY_CLOCK_LOCALE`, `CRABBY_CLOCK_LANG`,
  `CRABBY_LOCALE`, persisted pref, `LC_ALL`/`LANG`;
  unsupported `--locale` exits 2). Status sentences with
  embedded labels and city names stay as written.
- Agent verbs: `clock.health` is read-gated counts only
  (no labels or location); alarm/timer reads are
  read-gated, and every mutation needs explicit
  confirmation and is audited.

## Honest limits

- Alarms ring only while Crabby Clock is running; real
  Windows/Mac notification delivery still owed. No
  real-Windows or Mac claims from VM/CI evidence.
- Not yet released as a standalone download; no signing
  or store submission claimed. Associations are
  proposed-owner-confirm with `default_for = []`: a clock
  claims no file types.
- Screen-reader proof with a real AT still owed;
  native-speaker review of es/de/fr/pt chrome still owed.

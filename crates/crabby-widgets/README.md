# Crabby Widgets

Desktop widget board for the Crabby suite: clock (analog +
digital), calendar month grid, weather, system stats and a
notes widget on a first-fit placement board — on the shared
Crabby UI engine (own platform/render/text/theme crates, pure
Rust, no frameworks, no webview, no new dependencies, no
emojis; icons are drawn vector shapes).

> **Honest data labels.** Weather is fixed **sample data** —
> no weather service is wired — and the widget face says so.
> System stats use real memory/uptime from Linux `/proc` when
> readable (CPU/disk/battery then show `n/a`, never invented
> numbers); otherwise they are labelled sample data. The note
> is local only, not synced.

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching the
root workspace. Suite integration only needs to add
`crates/crabby-widgets` to the root members list (and drop that
table and this crate's `Cargo.lock`).

## Run

```sh
cargo run --manifest-path crates/crabby-widgets/Cargo.toml
cargo run --manifest-path crates/crabby-widgets/Cargo.toml -- --theme glass --render out.png
```

States for QA: `board`, `notes` (notes widget selected).

## Window

Light, Dark and Glass themes (the control rail stays opaque in
Glass). Left: the 4x3 widget board — click a widget to select
it, calendar arrows change month, the notes widget is editable
by typing when selected. Right: widget catalog (add, first-fit,
refused when the board is full), selected-widget resize/pin/
remove (pinned widgets refuse removal), and options (12/24-hour
clock, weather units, stats source sample vs `/proc`).

## Honest limits

- Weather is a labelled stub; a real provider (and location
  permission) is integration work.
- Stats: only Linux `/proc` memory/uptime are real; CPU needs
  a delta sampler, disk/battery need platform APIs.
- Board layout serializes to a line format in the model but is
  not yet persisted to disk by the GUI; notes are not saved.
- The agent API is a library facade, not a network endpoint:
  read by default, control only with an explicit grant, note
  body never exposed (word count only).
- No timezone database: fixed offsets, DST not applied.

## Core (`src/lib.rs`)

- `model` — board placement (first-fit, move/resize/pin,
  serialize/deserialize with overlap validation), clock hands,
  calendar grid, weather stub with staleness, stats sample +
  `/proc` parsers + sparkline history, notes with a size cap.
- `agent` — deny-by-default semantic facade with action
  catalogue and audit trail.
- `time` — civil date/time conversion and offset discovery
  (suite copy).
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-widgets/Cargo.toml
```

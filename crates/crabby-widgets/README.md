# Crabby Widgets

Standalone widget board/dashboard for the Crabby suite: clock,
mini calendar, weather, system stats, notes/to-do, media,
battery and network widgets on a reorderable, resizable grid —
on the shared Crabby UI engine (own platform/render/text/theme
crates, pure Rust, no frameworks, no webview, no new
dependencies, no emojis; icons are drawn vector shapes).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching
the root workspace. Suite integration only needs to add
`crates/crabby-widgets` to the root members list (and drop
that table and this crate's `Cargo.lock`). See
`docs/WIDGETS.md` for the full design and integration steps.

## Run

```sh
cargo run --manifest-path crates/crabby-widgets/Cargo.toml
cargo run --manifest-path crates/crabby-widgets/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-widgets/Cargo.toml -- --store ~/board.json
cargo run --manifest-path crates/crabby-widgets/Cargo.toml -- --theme glass --render out.png
```

The board persists only with `--store PATH` (JSON, atomic
write-temp-then-rename). Without it, changes are session-only
and the status bar says so.

## Window

Light, Dark and Glass themes (glass chrome only; dialogs are
opaque in every theme). The board is a 4-column grid; each
widget is Small (1x1), Medium (2x1), Large (2x2) or Wide
(4x1) and packs first-fit in board order, so reordering is
the layout control and cards never overlap. **Edit board**
reveals per-card move/size/edit/remove controls (remove asks
for confirmation in an opaque dialog); **Add widget** opens
the catalog picker. Clicking a card selects it; to-do
checkboxes toggle in place; the calendar navigates by month.
Keys: `e` edit mode, `a` add widget, `Esc` closes dialogs.

Local offset discovery follows the Crabby Shell precedent:
`--offset-min`, else `CRABBY_TZ_OFFSET_SECS`, else
`date +%z` on Unix, else UTC — and the clock card labels
which source was used.

## Real data, honest stubs

| Widget | Source today |
|---|---|
| Clock | Live local time at a fixed UTC offset (labelled) |
| Calendar | Live local date, mini month grid |
| Weather | **No provider connected** — place/units stored, no forecast invented |
| System | Live Linux `/proc/stat`, `/proc/meminfo`, `/proc/loadavg`, `/proc/uptime` |
| Notes | Stored on the board (note + checkable to-dos) |
| Media | **No media session connected** — not-connected state, disabled controls |
| Battery | Live Linux `/sys/class/power_supply/*`; absent battery labelled |
| Network | Live Linux `/proc/net/dev` totals since boot (not a rate) |

Every card footer names its data source. On Windows/macOS
the system/battery/network cards label the readout
unavailable (Linux backend only) instead of showing numbers.

## Honest limits

- Weather has no provider yet (no API key, no network call).
  The model requires source attribution and staleness
  labelling for any future reading.
- Media has no session backend yet (MPRIS / SMTC /
  MediaRemote). Transport controls are visibly disabled.
- No timezone database: fixed offsets, DST not applied.
- The agent API is a library facade with deny-by-default
  permissions, confirmation and audit; it is not a network
  endpoint until a suite agent bus with caller authentication
  exists.

## Core (`src/lib.rs`)

- `model` — widget catalog, board add/remove/move/resize/
  configure, first-fit grid packing.
- `system` — pure `/proc` + `/sys` parsers (fixture-tested)
  plus the live Linux snapshot reader.
- `weather` / `media` — provider seams with honest stub
  providers; readings/sessions require attribution.
- `persist` — hand-written JSON serializer + strict parser
  (no serde), atomic save, corrupt stores rejected.
- `agent` — semantic facade: list/get/catalog reads,
  add/remove/move/resize/configure behind permissions +
  confirmation, audit trail for every attempt.
- `time` — civil date/time conversion (Hinnant algorithms),
  fixed-offset formatting, offset discovery.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-widgets/Cargo.toml
```

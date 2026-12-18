# Crabby Widgets

Standalone widget board/dashboard for the Crabby suite: clock,
mini calendar, weather, system stats, notes/to-do, media,
battery and network widgets on a reorderable, resizable grid —
on the shared Crabby UI engine (own platform/render/text/theme
crates, pure Rust, no frameworks, no webview, no new
dependencies, no emojis; icons are drawn vector shapes).

Integrated into the suite: root workspace member, Crabby
Launcher and Crabby Shell registries (search, launcher grid,
Suite category), a Widgets card on the shell desktop surface,
and the packaging catalogs (Linux `.desktop`, Windows
installer component, distro ISO app list). See
`docs/WIDGETS.md` for the full design.

## Run

```sh
cargo run --manifest-path crates/crabby-widgets/Cargo.toml
cargo run --manifest-path crates/crabby-widgets/Cargo.toml -- --demo
cargo run -p crabby-widgets -- --notes-store ~/notes.txt --clock-store ~/alarms.txt --calendar-ics ~/calendar.ics
cargo run --manifest-path crates/crabby-widgets/Cargo.toml -- --theme glass --render out.png
```

The board persists to the Crabby config directory by default
(`$XDG_CONFIG_HOME/crabby/widgets-board.json` or
`~/.config/crabby/...` on Linux, Application Support on
macOS, `%APPDATA%\Crabby` on Windows), so the shell desktop,
launcher and a bare binary open the same board. `--store
PATH` overrides, `--session-only` disables persistence.
Saves are atomic (unique temp, fsync, rename), private
(0600; 0700 for a created directory), loads are size-capped
and refuse symlinks, and a corrupt store is quarantined to
`<name>.corrupt-<unix>` and restarted fresh — never silently
overwritten. Demo/render never touch the store.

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
| Clock | Live local time at a fixed UTC offset (labelled); next Crabby Clock alarm with `--clock-store` |
| Calendar | Live local date, mini month grid; next events with `--calendar-ics` (recurring counted, not expanded) |
| Weather | **No provider connected** — place/units stored, no forecast invented |
| System | Live Linux `/proc/stat`, `/proc/meminfo`, `/proc/loadavg`, `/proc/uptime` |
| Notes | Board note + to-dos; recent Crabby Notes titles with `--notes-store` (read-only) |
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
  (no serde; duplicate keys, non-JSON numbers, wrong-typed
  known fields and out-of-range ids are rejected, never
  reinterpreted), hardened atomic save (refuses a board the
  loader would reject), capped TOCTOU-safe load,
  corrupt-store quarantine and recovery, default
  config-directory path.
- `suite_data` — read-only parsers for the Crabby Notes
  store, Crabby Clock alarms and calendar ICS exports.
- `agent` — semantic facade: list/get/catalog/summary/
  layout/accessibility reads, add/remove/move/resize/
  configure/duplicate and to-do verbs behind permissions +
  confirmation, bounded audit trail for every attempt.
- `shell` — shell-facing depth: reading/focus order and
  spatial arrow navigation over the packed grid, per-card
  accessibility descriptors, layout diagnostics (holes,
  utilisation, viewport overflow), placement validation,
  compaction suggestions, board health, scroll-follow math.
- `scheduler` — per-widget refresh scheduling with error
  backoff, visibility pausing, manual force-due and honest
  freshness counts.
- `time` — civil date/time conversion (Hinnant algorithms),
  fixed-offset formatting, offset discovery.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-widgets/Cargo.toml
```

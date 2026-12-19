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
checkboxes toggle in place; the calendar navigates by month;
the weather card has units/place/refresh chips; the media
card has transport controls (previous, -10s, play/pause,
+10s, next, stop) and a click-to-seek progress bar, enabled
per the player's advertised MPRIS capabilities.
Keys: `e` edit mode, `a` add widget, `Esc` closes dialogs;
with the media card selected, `Space` play/pause,
`Left`/`Right` seek 10s, `n` next, `p` previous, `s` stop.

Local offset discovery follows the Crabby Shell precedent:
`--offset-min`, else `CRABBY_TZ_OFFSET_SECS`, else
`date +%z` on Unix, else UTC — and the clock card labels
which source was used.

## Real data, honest labels

| Widget | Source today |
|---|---|
| Clock | Live local time at a fixed UTC offset (labelled); next Crabby Clock alarm with `--clock-store` |
| Calendar | Live local date, mini month grid; next events with `--calendar-ics` (recurring counted, not expanded) |
| Weather | **Open-Meteo** current conditions (no API key): place geocoded, then temperature/condition/humidity/wind every 30m; failed refresh serves the cached reading labelled stale |
| System | Live Linux `/proc/stat`, `/proc/meminfo`, `/proc/loadavg`, `/proc/uptime` |
| Notes | Board note + to-dos; recent Crabby Notes titles with `--notes-store` (read-only) |
| Media | **MPRIS** players on the D-Bus session bus (Linux), polled every 2s; Playing > Paused > Stopped; transport controls gated on `Can*` capabilities |
| Battery | Live Linux `/sys/class/power_supply/*`; absent battery labelled |
| Network | Live Linux `/proc/net/dev` totals since boot (not a rate) |

Every card footer names its data source and its scheduler
freshness (up to date / stale / update failed / reading
age). Weather and media refresh on worker threads via the
refresh scheduler, so network/D-Bus latency never blocks
the window. Demo/render never fetches weather or touches
the session bus; both cards label themselves not-fetched /
not-read. On Windows/macOS the system/battery/network
cards label the readout unavailable (Linux backend only)
instead of showing numbers.

## Honest limits

- Weather is current conditions only: hourly forecast and
  severe-weather alerts are not fetched, and the card says
  so. An empty place makes no network call; a failed fetch
  shows the reason (or the stale-labelled cache, up to 24h
  old), never invented numbers. Redirects are followed
  only to the same Open-Meteo host.
- Media is MPRIS on Linux only. Windows SMTC and macOS
  MediaRemote are not implemented and the card labels that
  instead of showing a session. Album art URLs are not
  fetched (drawn disc placeholder).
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
- `weather` — Open-Meteo provider: bounded hand-written
  HTTP/1.1 (content-length + chunked, size caps, same-host
  redirects) over the foundation TLS client, bounded JSON
  parsers, WMO condition mapping, stale-labelled cache.
- `media` — MPRIS provider over `platform::dbus_client`:
  ListNames, per-player `Properties.GetAll`, Identity
  attribution, capability-gated PlayPause/Next/Previous/
  Stop/Seek/SetPosition; hostile metadata sanitized/capped.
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

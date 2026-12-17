# Crabby Widgets

Crate: `crates/crabby-widgets/`, a root-workspace member
(path dependencies only, zero new external dependencies),
registered in the Crabby Launcher and Crabby Shell suite
registries, on the shell desktop surface (Widgets card),
and in the packaging catalogs (see "Integration" below).

Binary: `crabby-widgets [--theme light|dark|glass] [--demo]
[--store PATH] [--session-only] [--notes-store PATH]
[--clock-store PATH] [--calendar-ics PATH] [--offset-min N]
[--now UNIX] [--edit] [--view board|add|configure|confirm]
[--render out.png]`
(env: `CRABBY_WIDGETS_THEME`, `CRABBY_WIDGETS_RENDER`,
`CRABBY_WIDGETS_STORE`, `CRABBY_WIDGETS_NOTES_STORE`,
`CRABBY_WIDGETS_CLOCK_STORE`, `CRABBY_WIDGETS_CALENDAR_ICS`).

## What it is

A widget board/dashboard on the Crabby UI engine (own
platform/render/text/theme, navy/crab/paper, Light/Dark/Glass
with glass chrome only and opaque dialogs, drawn vector icons,
no emojis). Eight widget kinds ship in the catalog:

| Kind | Size default | Content | Data source today |
|---|---|---|---|
| Clock | Large 2x2 | Analog face + digital time, long date, offset label, next alarm | Live local time, fixed UTC offset; Crabby Clock alarms file with `--clock-store` |
| Calendar | Medium 2x1 | Mini month grid, today highlighted, prev/Today/next, next-event strip | Live local date; calendar ICS with `--calendar-ics` |
| Weather | Medium 2x1 | Place, units, not-connected state | **No provider connected** |
| System | Medium 2x1 | CPU % meter, memory meter, cores/load/uptime | Live Linux `/proc` |
| Notes | Medium 2x1 | Note text + checkable to-do list, recent suite notes | Board config; Crabby Notes store with `--notes-store` (read-only) |
| Media | Medium 2x1 | Disc mark, not-connected state, disabled transport | **No media session connected** |
| Battery | Small 1x1 | Charge %, state, bar — or "No battery found" | Live Linux `/sys` |
| Network | Small 1x1 | Primary interface, received/sent totals | Live Linux `/proc/net/dev` |

Every card footer names its data source, so a stub can never
pass as live data.

## Board model

- The board is an ordered list of widget instances (unique ids,
  kind, size, config). Sizes are grid spans on a 4-column grid:
  Small 1x1, Medium 2x1, Large 2x2, Wide 4x1.
- Layout is first-fit row-major packing in board order
  (`Board::layout`): placements never overlap, and reordering
  is the layout control — there are no free-floating positions.
- Operations: `add` (duplicates of a kind allowed, cap 24),
  `remove`, `move_by` / `move_to` (clamped), `resize`,
  `configure` (config sanitised: trimmed, length-capped,
  to-do list capped). The starter board is one of every kind
  and packs to exactly 4x4.
- GUI: **Edit board** reveals per-card Earlier/Later, size
  cycle, Edit (configure dialog) and Remove (opaque
  confirmation dialog). **Add widget** opens the catalog
  picker with per-kind descriptions and data-source labels.
  The board scrolls (wheel + scrollbar) when it outgrows the
  window; card hit areas are clipped to the board viewport.
- Configure dialogs are kind-aware: title for all; 12/24-hour
  and seconds for clock; place and units for weather; note
  and to-do entry for notes; an honest explanation for the
  read-only/stub kinds.

## Real readouts (Linux, /proc + /sys, read-only)

`src/system.rs` parsers are pure functions over file contents
and fixture-tested; `read_snapshot()` is a thin file read on
Linux and returns a labelled-unavailable snapshot elsewhere.

| Readout | Source |
|---|---|
| CPU busy % | `/proc/stat` aggregate times, delta between 1 s samples (two samples at startup; "sampling…" until a delta exists, never a guessed number) |
| CPU cores | `cpuN` lines in `/proc/stat` |
| Memory used/total | `/proc/meminfo` `MemTotal` / `MemAvailable` |
| Load average | `/proc/loadavg` |
| Uptime | `/proc/uptime` |
| Network totals | `/proc/net/dev`; primary = busiest non-loopback interface; labelled "totals since boot, not a live rate" |
| Battery % / status | `/sys/class/power_supply/*/capacity`, `status`, gated on `type == Battery` (mains adapters excluded) |

Absent hardware is labelled, never invented: a VM/desktop
with no battery shows "No battery found" and why. On
Windows/macOS the system, battery and network cards say the
readout is not wired up on that platform yet.

## Honest stubs: weather and media

- **Weather** (`src/weather.rs`): `StubWeatherProvider` is
  the only provider. It returns `NotConnected` for the
  configured place; the card shows the place, a units toggle
  (stored preference) and "Crabby Widgets will not invent a
  forecast." The `WeatherReading` type a real provider will
  fill requires source attribution, validates plausibility,
  and labels readings older than an hour stale. A future
  backend (e.g. Open-Meteo, no key; keyed providers via the
  secure vault) implements `WeatherProvider` and must return
  `Unavailable` with the error on fetch failure rather than
  presenting old numbers as fresh.
- **Media** (`src/media.rs`): `StubMediaProvider` returns
  `NotConnected`; the card shows a drawn disc, the
  not-connected explanation, and visibly disabled transport
  controls with no hit areas. `MediaSession` requires source
  attribution. Future backends: MPRIS over D-Bus (Linux),
  System Media Transport Controls (Windows), MediaRemote
  (macOS).

## Persistence

JSON board file, hand-written serializer + strict
recursive-descent parser (no serde; nesting-capped, surrogate
pairs handled, trailing garbage rejected). Format v1:
`{"format":"crabby-widgets-board","version":1,"next_id":N,
"widgets":[{"id","kind","size","config":{...}}]}`. Unknown
fields are ignored and missing config fields default
(forward compatibility), but a wrong format tag, unsupported
version, unknown kind/size, duplicate ids or an over-cap
board are hard errors. `next_id` is repaired above the max
existing id so hand-edited files cannot cause id reuse.
Saves are atomic (unique temp in the same directory, fsync,
rename, directory fsync on Unix), private (0600 file, 0700
for a directory the app creates), and happen on every
mutation. The default store is the Crabby config directory
(`persist::default_store_path`: XDG/`~/.config/crabby` on
Linux, Application Support on macOS, `%APPDATA%\Crabby` on
Windows) so shell desktop, launcher and bare binary share
one board; `--store PATH` overrides and `--session-only`
disables persistence. Loads are size-capped (1 MiB) and
refuse symlinks/non-regular files; saving over a symlink is
refused too. A corrupt store is quarantined aside to
`<name>.corrupt-<unix>` untouched and the board restarts
from the starter layout with the recovery in the status
line — it is never treated as "no store yet" and overwritten.
Demo/render never read or write the default store.

## Suite data (read-only)

`src/suite_data.rs` reads sibling suite files when a path is
given (the sibling apps have no shared default store to
discover, so nothing is guessed): Crabby Notes store
(active count, pinned, recent titles; bodies never shown),
Crabby Clock alarms (next enabled alarm at the board
offset), and a calendar ICS export (next non-recurring
events; RRULE series and named-TZID events are counted and
labelled, never expanded or guessed — that is
crabby-calendar's job). Reads are capped at 8 MiB, refreshed
every 30 s, and a configured-but-unreadable source is
labelled on the card and in its footer. Crabby Media keeps
no session store on disk, so media stays not-connected.

## Agent API

`src/agent.rs` follows the suite pattern with stricter
defaults: **deny by default** — `AgentPermissions::default()`
grants neither read nor control, and confirmation is required
for control actions. Actions: `list_widgets`, `get_widget`,
`list_catalog` (reads; catalog carries the honest data-source
labels), `add_widget`, `remove_widget`, `move_widget`,
`resize_widget`, `configure_widget` (partial `ConfigPatch`).
`actions()` is permission-free discoverability that explains
each denial. Every attempt — reads, refusals and successes —
lands in the audit trail with an undo note. It is a library
facade, not a network endpoint; a future suite agent bus
must authenticate callers before granting any bit.

## Themes and QA

Light/Dark/Glass via the shared suite chrome copy
(`src/chrome.rs`, copied from crabby-clock per suite
convention). Glass is chrome-only: cards use glass panels,
dialogs and the status bar stay opaque. `--render` writes a
1280x880 PNG headlessly (demo board: frozen clock, seeded
notes, live system readout); `--view add|configure|confirm`
and `--edit` render those states for screenshot QA, and
`CRABBY_WIDGETS_RENDER_STATE=empty|calendar-next-month|configure-notes`
(with `--render`) drives the demo board into the empty-board,
calendar-next-month and Configure Notes screenshot states
through the tested `apply_render_state` dispatch.

## Integration

Done: root workspace member; Crabby Launcher registry entry
(Utilities, drawn tile glyph, completeness test); Crabby
Shell suite registry entry (Utilities, `SuiteIcon::Widgets`
glyph, generated `.desktop` checked in), Suite-category
tools row, settings launch-plan allowlist, and a Widgets
card on the shell desktop surface that opens the board;
packaging catalogs (`packaging/suite-apps.tsv` apps group,
Windows installer component/file/shortcut/removal, distro
ISO list as a visible app). Linux/macOS installers and the
distro ISO read those catalogs, and CI tests the whole
workspace, so no per-app CI matrix entry is needed. No new
dependencies enter the lockfile (path deps on
foundation/platform/render/text/ui only; sibling suite data
is parsed read-only, not linked).

Future backends, in honesty order: weather provider
(Open-Meteo), media session (MPRIS first), Windows/macOS
system readouts, agent-bus exposure with authentication,
and a shared suite config directory so notes/clock/calendar
paths need no flags.

## Honest gaps

- Weather: no provider, no network call, no forecast.
- Media: no session backend, controls disabled.
- System/battery/network: Linux only; other platforms label
  unavailable. Network shows since-boot totals, not rates.
- Clock/calendar: fixed UTC offset, no timezone database or
  DST; offset source labelled on the card.
- No drag-to-reorder (Earlier/Later buttons instead), no
  per-widget calendar month state (one shared offset), no
  widget kinds beyond the eight in the catalog.
- Agent API is a library facade only.

# Crabby Widgets

Standalone crate: `crates/crabby-widgets/` (empty `[workspace]`,
path dependencies only, zero new external dependencies). Not yet
a member of the root workspace; the coordinator integrates it
(see "Integration" below).

Binary: `crabby-widgets [--theme light|dark|glass] [--demo]
[--store PATH] [--offset-min N] [--now UNIX] [--edit]
[--view board|add|configure|confirm] [--render out.png]`
(env: `CRABBY_WIDGETS_THEME`, `CRABBY_WIDGETS_RENDER`,
`CRABBY_WIDGETS_STORE`).

## What it is

A widget board/dashboard on the Crabby UI engine (own
platform/render/text/theme, navy/crab/paper, Light/Dark/Glass
with glass chrome only and opaque dialogs, drawn vector icons,
no emojis). Eight widget kinds ship in the catalog:

| Kind | Size default | Content | Data source today |
|---|---|---|---|
| Clock | Large 2x2 | Analog face + digital time, long date, offset label | Live local time, fixed UTC offset |
| Calendar | Medium 2x1 | Mini month grid, today highlighted, prev/Today/next | Live local date |
| Weather | Medium 2x1 | Place, units, not-connected state | **No provider connected** |
| System | Medium 2x1 | CPU % meter, memory meter, cores/load/uptime | Live Linux `/proc` |
| Notes | Medium 2x1 | Note text + checkable to-do list | Stored on the board |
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
Saves are atomic (write temp, then rename) and happen on
every mutation when `--store PATH` is given; without it the
board is session-only and the status bar says so. Demo mode
never writes a store.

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
and `--edit` render those states for screenshot QA.

## Integration (coordinator)

1. Add `"crates/crabby-widgets"` to the root `Cargo.toml`
   workspace members.
2. Delete the empty `[workspace]` table (and its comment)
   from `crates/crabby-widgets/Cargo.toml` and remove the
   crate-local `Cargo.lock` / `target/` if present.
3. Add the binary to packaging/CI matrices alongside the
   other suite apps; no new dependencies enter the lockfile
   (path deps on foundation/platform/render/text/ui only).
4. Optional shell wiring: a Widgets entry in crabby-shell /
   crabby-launcher, and a board store path under the user's
   Crabby config directory passed via `--store`.
5. Future backends, in honesty order: weather provider
   (Open-Meteo), media session (MPRIS first), Windows/macOS
   system readouts, agent-bus exposure with authentication.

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

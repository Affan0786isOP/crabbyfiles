# Crabby Quick Settings + System Tray

Crate: `crates/crabby-quicksettings/` (root workspace member,
path dependencies only, zero new external dependencies).
Flyouts still need wiring into `crabby-shell`'s taskbar.

Binary: `crabby-quicksettings [--theme light|dark|glass] [--demo]
[--view quick|tray|calendar|confirm|overflow] [--render out.png]`
(env: `CRABBY_QS_THEME`, `CRABBY_QS_RENDER`).

## What it is

Three tabs on the Crabby UI engine (own platform/render/text/theme,
navy/crab/paper, Light/Dark/Glass, opaque dialogs, drawn vector
icons, no emojis):

1. **Quick Settings** — toggle tiles for Wi-Fi, Bluetooth, airplane
   mode, Do Not Disturb, night light and dark mode; brightness and
   volume sliders (drag, then confirm; brightness floors at 5% so
   the panel never goes black; mute is explicit); battery readout
   with charge bar; power-profile segmented control (Power saver /
   Balanced / Performance); a live system-readout card; and a
   changes/audit/undo card.
2. **System Tray** — a Crabby Shell taskbar preview strip with
   visible tray icons, attention badges, an overflow chevron and
   flyout, the clock; the full tray registry list; a selected-item
   detail panel (service, path, category, status, dbusmenu items)
   with Activate / Context menu / Toggle attention / Unregister
   simulation actions; and the StatusNotifierItem design notes.
3. **Calendar** — the clock flyout: big time, long date, 12/24-hour
   toggle, month grid with today highlighted and prev/Today/next
   navigation, selected-day agenda, and clock details.

## Real readouts (Linux, /proc + /sys, read-only)

`src/probe.rs` reads, with per-row source labels in the UI:

| Readout | Source |
|---|---|
| Battery % / status / time estimate | `/sys/class/power_supply/BAT*/capacity`, `status`, `energy_now`/`power_now` (or `charge_now`/`current_now`) |
| Brightness % | `/sys/class/backlight/*/actual_brightness` / `max_brightness` |
| Wi-Fi presence + up/down | `/sys/class/net/*` (`wireless`/`phy80211` marker, `operstate`) |
| Bluetooth adapter | `/sys/class/bluetooth/*` |
| Airplane derivation | `/sys/class/rfkill/*/state` (blocked only if every radio is) |
| CPU governor (profile hint) | `/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor` |
| Load average | `/proc/loadavg` |
| Volume | **No /proc or /sys readout exists** — labelled unavailable; needs PipeWire/WirePlumber (`wpctl`) |

Absent hardware is labelled, never invented: in a VM there is
typically no battery, backlight, Bluetooth adapter or rfkill radio,
and the UI says exactly that. Parsers are pure functions over file
contents and unit-tested.

## Mutations: plan + confirm, stub executor, never sudo

System changes (Wi-Fi, Bluetooth, airplane, brightness, volume,
mute, power profile) never run directly. They produce a
`MutationPlan` shown in an opaque modal: title, current state,
steps, the exact unprivileged command a real backend would run,
and the undo story. Confirming lands in a **labelled stub
executor**: the model and audit update, hardware is not touched.

Planned real backends (all unprivileged for the seat user):

| Change | Backend | Shown command |
|---|---|---|
| Wi-Fi radio | NetworkManager | `nmcli radio wifi on/off` |
| Bluetooth power | BlueZ | `bluetoothctl power on/off` |
| Airplane mode | rfkill (logind) | `rfkill block/unblock all` |
| Brightness | logind `SetBrightness` | `brightnessctl set N%` (via logind) |
| Volume / mute | PipeWire/WirePlumber | `wpctl set-volume/set-mute @DEFAULT_AUDIO_SINK@ …` |
| Power profile | power-profiles-daemon | `powerprofilesctl set …` |

Crabby-local preferences (Do Not Disturb, night light, dark mode)
apply immediately; dark mode really switches this window's theme.
Airplane mode remembers Wi-Fi/Bluetooth state and restores it when
turned off; turning a radio on exits airplane mode. Every applied
change pushes an inverse onto the undo stack (Undo button / `u`).

## System tray: StatusNotifierItem design

`src/tray.rs` is the registry model around the freedesktop
StatusNotifierItem / AppIndicator protocol:

- **Watcher** owns `org.kde.StatusNotifierWatcher`
  (`/StatusNotifierWatcher`) on the session bus; apps call
  `RegisterStatusNotifierItem(service)`.
- **Host** (Crabby Shell taskbar) calls
  `RegisterStatusNotifierHost`, reads
  `RegisteredStatusNotifierItems`, renders one icon per item.
- **Item** implements `org.kde.StatusNotifierItem`: `Id`, `Title`,
  `Category` (ApplicationStatus/Communications/SystemServices/
  Hardware), `Status` (Passive/Active/NeedsAttention), `IconName`
  or `IconPixmap`, `ToolTip`, `Menu` (a `com.canonical.dbusmenu`
  path); methods `Activate`, `SecondaryActivate`, `ContextMenu`,
  `Scroll`.
- Registry semantics implemented and tested: re-registration of the
  same service+path replaces; a vanishing bus name unregisters all
  its items; display order is NeedsAttention → Active → Passive
  (registration order inside a band); **attention items are never
  hidden in overflow** — visible capacity grows to fit them.
- Legacy XEmbed tray icons are explicitly out of scope.

**Stub boundary:** the D-Bus watcher/host transport is not in this
crate. The GUI ships labelled demo items and simulated signals
(activate, attention toggle, unregister/re-register). Integration
step: implement the watcher/host in `crabby-shell` on the platform
crate's existing D-Bus client, feeding this registry.

## Calendar/clock flyout

Proleptic Gregorian date math in `src/model.rs` (civil conversion,
weekday, month grid with neighbouring-month cells, month
navigation), fixed UTC offset only (env `CRABBY_TZ_OFFSET_SECS`,
else system `date +%z`, else UTC) — no timezone database, DST not
modelled, and the UI says so. The agenda shows labelled demo
events in `--demo`; live mode shows an honest "no calendar source
connected" message until Crabby Calendar feeds the flyout.

## Agent API

`src/agent.rs` — semantic get/set facade (library only, not a
network endpoint), suite pattern:

- Permissions: `can_read` (default on), `can_control` (default
  off), `require_confirmation` (default on).
- `get_state` snapshot, `plan_change` preview (read-only),
  `set_toggle` / `set_slider` / `set_muted` / `set_power_profile`
  (system changes refused unconfirmed, with the plan + command in
  the error), `tray_list`, `undo`.
- Every control attempt, allowed or refused, appends an audit
  entry with an undo note.

## Tests

`cargo test` in the crate: toggle/airplane cascade, plan
no-op-awareness and no-sudo invariant, slider clamping/unmute,
undo inverses, battery labels, calendar math (Dec 2026 grid, leap
years), probe parsers, tray dedupe/vanish/ordering/overflow,
agent permissions/confirmation/audit/undo, PNG roundtrip.

## Screenshots

`~/workspace/crabbyfiles-marketing/batchc-quicksettings/` —
Light/Dark/Glass quick settings, plan-confirm modal, tray +
overflow flyout, calendar flyout (all `--demo --render`, labelled
demo data in-window).

## Integration checklist for the coordinator

1. Add `crates/crabby-quicksettings` to root workspace members;
   remove the crate-local `[workspace]` table.
2. Crabby Shell: taskbar tray area + clock click open these
   flyouts; implement the SNI watcher/host transport on the
   platform D-Bus client feeding `TrayRegistry`.
3. Real mutation backends behind the existing plan/confirm modal
   (NetworkManager, BlueZ, rfkill/logind, logind brightness,
   PipeWire volume, power-profiles-daemon) replacing the stub
   executor; keep the audit/undo path.
4. Persist Crabby-local preferences (DND, night light, dark mode)
   with the suite settings store; feed the agenda from Crabby
   Calendar.
5. Extract the duplicated `chrome.rs`/`png.rs` into a shared
   suite-ui crate (same note as the other suite apps).

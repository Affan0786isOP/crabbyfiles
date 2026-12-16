# Crabby Settings: Power & Battery

Module: `crates/crabby-shell/src/settings_power.rs` (pure std, no new
dependencies, no C/frameworks/webview). This document is the contract
for wiring it into the shell; the module itself is self-contained and
not yet referenced from `lib.rs` / `settings.rs` / `main.rs`.

## Honesty and safety rules

- **Readout is real, read-only.** On Linux the module reads
  `/sys/class/power_supply` (whitelisted files only, 4 KiB cap per
  file): `capacity`, `status`, `health`, `cycle_count`,
  `voltage_now`, energy/charge full + design, `power_now`,
  `temp`, `technology`, charge-control thresholds, and AC adapter
  `online`. It never writes sysfs. Battery serial numbers are
  detected (`has_serial`) but the value is never stored or shown.
- **No battery is a normal result.** Desktops and VMs report
  "No battery detected (desktop or virtual machine)" — never a fake
  percentage. Missing fields render as "Not reported", not zero.
  Windows/macOS readout is an explicit unavailable stub.
- **Nothing executes.** Profile, charge-limit, wake-timer, and
  session changes are `PlannedCommand`s (argv + `Privilege`:
  user session / polkit / root). `EXECUTION_ENABLED` is `false`,
  there is no spawn path, and `execute_plan` /
  `ConfirmedPlan::execute` always return
  `StubError::ExecutionDisabled`. A reviewed privileged backend
  (polkit helper) is the only thing that may run a plan — never
  unprivileged, never silently.
- **Shutdown/restart need a typed phrase** (`SHUTDOWN` / `RESTART`,
  exact, case-sensitive) on top of permission and confirmation,
  including for agents. Hibernate/sign-out need click confirmation.
  Inhibitors (unsaved work etc.) block a plan unless `force` is
  explicitly acknowledged.
- Every row description says whether it is a **live readout**, a
  **stored preference**, or **plan only**.

## What is modeled

| Area | Model |
| --- | --- |
| Battery | `BatteryInfo` (capacity/status/health/cycles/voltage/energy/power/temp/thresholds), `health_pct()` wear estimate, `time_remaining_min()` labelled estimate |
| AC adapter | `AcAdapter { online: Option<bool> }`, `PowerSnapshot::on_ac()` tri-state |
| Power profiles | `PowerProfile` Saver/Balanced/Performance per source (AC vs battery), auto-switch, saver override, `plan_profile_commands` (powerprofilesctl via polkit, cpupower governor fallback via root) |
| Timeouts | dim / screen-off / lock / sleep / hibernate, separate AC and battery sets, `None` = never, picker choices + cycling |
| Lid & buttons | lid close per source, ignore-when-docked, power/sleep button actions, logind drop-in text for review |
| Battery saver | auto threshold, disable-when-charging, manual override, brightness cap, background/update limits; unknown charge never auto-enables |
| Critical battery | low % warning, critical % + action (sleep/hibernate/shutdown/nothing), notifications |
| Per-app | `AppBatteryUsage` ranking/share, `BackgroundPolicy` Optimized/Restricted/Unrestricted per app (max 128) |
| Charge limit | enable, limit %, start threshold %, charge-to-full-once; root sysfs-write plan, battery name validated before entering any path |
| Wake timers | once/daily/weekly (Mon..Sun mask), wake from sleep/hibernate/both, max 32, `rtcwake`/scheduler arming plan |
| Session actions | sleep/hibernate/restart/shutdown/lock/sign-out plans with delay, save-session, inhibitors, typed/click confirmation; execution disabled |
| Energy report | sample integration (gaps > 1 h and AC-transition intervals skipped, not extrapolated), consumed/charged Wh, cycle equivalents, CO2 with caller-supplied factor, per-app breakdown |
| Indicator | tray visibility, icon/percent/time style, lock-screen visibility |
| Agent access | see below |

## Validation ranges

Enforced by `PowerSettings::validate()` (errors + warnings) and
clamped by `sanitized()` / `parse()`, so a hand-edited config cannot
produce an unsafe state:

- timeouts 1..=1440 min or never; ordering dim ≤ screen ≤ sleep ≤
  hibernate warned when inverted
- saver threshold 5..=95%, brightness cap 10..=100%
- low battery 5..=50%, critical 2..=20% and below low
- charge limit 50..=100%, start threshold below limit (gap < 3%
  warned for charge cycling)
- session delay 0..=3600 s; wake timers ≤ 32, minute-of-day
  0..=1439, weekday mask 1..=7 days; app policies ≤ 128, app ids
  `[A-Za-z0-9._-]{1,128}`; audit entries 1..=10000

Persistence is `key=value` text (`to_text` / `parse`, unknown keys
ignored, invalid values fall back/clamp, wake timers and app
policies as `|`-joined lines with label sanitizing).

## Agent API (semantic get/set)

`AgentAction` (14): view-power, view-battery-health,
view-energy-report, set-profile, set-timeouts, set-battery-saver,
set-charge-limit, set-button-actions, set-app-battery-policy,
manage-wake-timers, request-sleep, request-hibernate,
request-restart, request-shutdown.

- Permissions `Deny`/`Ask`/`Allow` per action; agent access off by
  default. View actions default `Allow` (once enabled), setters
  `Ask`, restart/shutdown `Deny`.
- **Hard cap:** session actions are capped at `Ask` whatever the
  table or config file says; restart/shutdown additionally require
  the typed phrase via `AgentContext::typed_confirmation`.
- `agent_get(settings, snapshot, key, ctx, audit)` over
  `AGENT_GET_KEYS` (battery.summary, battery.capacity_pct,
  battery.status, battery.health_pct, battery.cycle_count,
  battery.voltage_mv, ac.online, profile.*, saver.*,
  charge_limit.*, timeouts.*, lid.*, wake_timers.count). Battery
  keys answer `unavailable: no battery detected` instead of
  erroring. There is deliberately no serial-number key.
- `agent_apply(settings, mutation, ctx, audit)` with typed
  `AgentMutation`s; range-checked on apply; session requests return
  an inert `ConfirmedPlan`, never an execution.
- Every attempt (allow/ask/deny/invalid) is audited in `AuditLog`
  (ring buffer, path redaction, 200-char detail cap). Mutations are
  denied while audit is off if `require_audit_for_mutations` is set;
  `sanitized()` forces audit on while any mutation is `Allow`.
  Per-session action cap supported.

## Rows

`rows(section, settings, snapshot) -> Vec<Row>` and
`apply(settings, id, RowAction) -> (Effect, String)` follow the
other `settings_*.rs` modules. `Effect` is `StoredOnly`,
`PlanOnly(Vec<PlannedCommand>)`, or
`NeedsConfirmation(SessionActionPlan)` — session rows never act
directly.

| Section | Row ids |
| --- | --- |
| Battery | `power.battery.summary`, `.none` / `.capacity`, `.status`, `.health`, `.cycles`, `.voltage`, `.technology`, `.time_remaining`, `power.ac.online` |
| Power mode | `power.profile.ac`, `.battery`, `.auto_switch`, `.effective` |
| Screen & sleep | `power.timeouts.{ac,battery}.{dim,screen,sleep,hibernate}`, `.require_sign_in_on_wake`, `.dynamic_lock` |
| Lid & buttons | `power.buttons.lid_ac`, `.lid_battery`, `.ignore_lid_when_docked`, `.power`, `.sleep` |
| Battery saver | `power.saver.auto_enable`, `.threshold`, `.override`, `.active`, `.reduce_brightness`, `.brightness_cap`, `.limit_background`, `.defer_updates`, `power.critical.low`, `.critical`, `.action` |
| Charge limit | `power.charge_limit.enabled`, `.limit`, `.firmware`, `.full_once` |
| Wake timers | `power.wake_timers.empty` / `.item` |
| Energy report | `power.energy.summary`, `power.indicator.show_in_tray`, `.style` |
| Session | `power.session.{sleep,hibernate,restart,shutdown,lock,logout}` |
| Agent access | `power.agent.enabled`, `.audit`, `.permission` (one per action) |

## Wiring (not done here, by design)

1. `crates/crabby-shell/src/lib.rs`: add
   `pub mod settings_power;` (alphabetically after
   `settings_notifications`, before `settings_privacy_security`).
2. `settings.rs`: `Category::Power` already exists with stub rows
   (`power.battery`, `power.plan`, `power.battery_saver`,
   `power.screen_off`, `power.sleep`, `power.lid_action`,
   `power.uptime`). Replace/augment that arm with
   `settings_power::rows(Section::ALL…)`, route row ids through
   `settings_power::apply`, persist `PowerSettings::to_text()`
   beside the shell config, and migrate legacy keys
   (`power.plan` → `profile.ac`/`profile.battery`,
   `power.screen_off_min`/`power.sleep_min` → AC timeouts,
   `power.lid_action` → `buttons.lid_*`). Keep the legacy ids as
   agent-API aliases if external callers use them.
3. Refresh the snapshot on page open and on AC/battery change
   events (poll or udev later); pass `read_at_unix` from the shell
   clock. Render `Effect::NeedsConfirmation` as the typed-phrase
   dialog and `Effect::PlanOnly` as a "requires admin backend"
   notice showing the planned argv + privilege.
4. `main.rs`: no change needed unless a tray battery indicator is
   added, which should read `IndicatorSettings` + snapshot summary.

## Screenshot QA matrix

Capture each state at the standard settings window size, light and
dark, and check: no overlapping/clipped text, honest unavailable
copy, destructive rows visually distinct, typed-phrase dialog
cannot be confirmed with wrong/lowercase phrase.

| # | State | How to reach | Must show |
| --- | --- | --- | --- |
| 1 | Battery, no battery (VM/desktop) | this VM / fixture empty snapshot | "No battery detected (desktop or virtual machine)", AC row honest |
| 2 | Battery, discharging laptop | fixture `BAT0` 73% discharging | 73%, health % of design, cycles, voltage, time-remaining estimate |
| 3 | Battery, charging + AC online | fixture charging | Charging status, "Plugged in" |
| 4 | Battery, fields missing | fixture status-only battery | "Not reported" rows, no zeros |
| 5 | Power mode | default settings | AC/battery choices, effective mode line, plan-only desc |
| 6 | Screen & sleep | default; cycle a timeout to Never | AC vs battery sets, "Never" renders, stored-only desc |
| 7 | Lid & buttons | default | lid per source, docked toggle, power button "Ask me" |
| 8 | Battery saver | threshold stepper, saver forced on | active = On, critical rows, ranges clamp at ends |
| 9 | Charge limit | enabled, firmware threshold absent | plan-only desc, "Not reported by firmware" |
| 10 | Wake timers | empty, then one weekly timer | empty state; timer label/schedule/enabled line |
| 11 | Energy report | no data; then fixture report | "No data collected yet"; estimate-labelled summary |
| 12 | Session | open section; activate Shut down | typed `SHUTDOWN` dialog, wrong phrase refused, no action taken |
| 13 | Session inhibitors | plan with inhibitor, no force | blocked message naming the inhibitor |
| 14 | Agent access | default (off), then enabled | permission rows, sensitive rows show Ask cap note |
| 15 | Narrow window / large text | resize + scale up | rows wrap, steppers/choices remain usable |

## Verification

```sh
PATH=$HOME/.cargo/bin:$PATH TMPDIR=~/workspace/.tmp-crabby \
  rustc --edition 2021 --test -D warnings \
  crates/crabby-shell/src/settings_power.rs -o /tmp/settings_power_test
/tmp/settings_power_test   # 31 tests
```

Fixture coverage includes sysfs file parsing, `uevent` parsing, a
temp-dir sysfs tree read through `read_power_supplies_from`,
missing-field honesty, profile/charge-limit/wake plans and
privilege, typed confirmation, inhibitors, energy integration,
agent permission/confirmation/audit paths, persistence roundtrip,
and row apply. Live check on the dev VM (empty
`/sys/class/power_supply`): 0 batteries, 0 adapters, summary
"No battery detected (desktop or virtual machine)".

## Gaps / future backend work

- No execution backend yet: power-profiles-daemon/polkit helper,
  logind drop-in installation, charge-threshold writes, RTC arming,
  and session actions are plans only.
- No Windows/macOS battery readout (explicit stub), no UPower
  D-Bus source, no change notifications (caller polls).
- Per-app usage and energy samples need an accounting backend
  (cgroup/PSI sampling or UPower history); the model only ranks
  and integrates what it is given.
- Hibernate availability (swap size, Secure Boot lockdown) is not
  probed; a backend must check before offering it.
- Audit log is in-memory; persistence/retention enforcement is a
  backend responsibility honoring `AuditConfig`.

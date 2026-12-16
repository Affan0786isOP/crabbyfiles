# Settings backends (Linux apply layer)

Code: `crates/crabby-shell/src/settings_backends.rs`, wired from
`settings.rs` (rows, `apply`, `confirmation_for`, `AgentApi`,
`snapshot()` live readouts). Pure Rust, argv-only platform tools,
no telemetry, no network access.

## Contract

- **Plan/apply separated.** `plan_*` functions build a
  `BackendPlan` (ordered backend alternatives, each a sequence of
  argv steps) and execute nothing. `execute_plan` runs it.
- **Confirmation gate.** Radio toggles, display mode set, default
  app set, and time-zone set are `confirmation_required`; the
  executor refuses unconfirmed plans (`NeedsConfirmation`) and the
  UI/agent gates (`settings::confirmation_for`,
  `id_requires_confirmation`) ask first.
- **Honest outcomes.** `Applied { via }` only when every argv step
  of an alternative exited successfully. Absent tool, spawn
  failure, nonzero exit, or unwritable sysfs yields
  `StoredOnly { reason }`; status suffixes say which happened.
- **No shell strings.** Values entering argv (desktop ids, output
  names, modes, rates, time zones, MIME types) are validated /
  allowlisted at plan time.
- **Timeouts.** `SystemRunner` kills a hung tool (1.5 s default,
  700 ms for snapshot readouts) and caps captured output.

## Slices

| Area | Read | Write | Fallback / absent behavior |
|---|---|---|---|
| Volume/mute | `wpctl get-volume`, `pactl get-sink-volume/mute`, `amixer sget Master` parsers; live label in Sound row | `plan_volume`: wpctl -> pactl -> amixer (only tools present in `Capabilities`) | Empty plan -> stored-only |
| Brightness | `/sys/class/backlight` (fixture root in tests) | sysfs write + read-back verify; 0% maps to dimmest nonzero raw step, never a black panel | No device / not writable -> stored-only with reason |
| Wi-Fi / airplane / Bluetooth | `nmcli radio`, `rfkill list`, `ip -brief addr` parsers; live radio label in Network row | `plan_wifi` / `plan_airplane` / `plan_bluetooth`: nmcli -> rfkill, confirmation-gated | Stored-only naming last backend |
| Battery | power_supply sysfs detail (health %, cycle count, AC) + `upower -i` text parser; detail label in Power row | none (read-only) | Row keeps basic sysfs readout |
| Display modes | `xrandr --query` / `wlr-randr` parsers (mode + refresh); live label in Display row, gated on `DISPLAY`/`WAYLAND_DISPLAY` | `plan_display_mode` (xrandr), confirmation-gated, mode must be advertised when known | No session/tool -> DRM sysfs readout |
| Default apps | `xdg-mime query default` | `plan_default_app` via `xdg-mime default`, MIME allowlist, confirmation-gated | Existing mimeapps.list write path unchanged |
| Time zone / locale | `timedatectl show`, `localectl status` parsers; live label in Time row | `plan_set_timezone` via timedatectl (polkit-mediated), confirmation-gated, IANA-shape validation | Choice stays stored; admin applies |

## What changed for users

- Settings > Network **Wi-Fi** and **Airplane mode** toggles were
  stored-only; they now return `Effect::Wifi` / `Effect::Airplane`
  (the same backend path as Quick Settings tiles), ask for
  confirmation first, and report applied vs stored honestly.
  Turning Wi-Fi on clears airplane mode; airplane on clears
  Wi-Fi + Bluetooth preferences.
- Sound, Display, Network, Power, and Time rows show live backend
  readouts when the platform tool answers.
- Agent API: confirmed Wi-Fi/airplane sets and volume/brightness
  steppers execute the backend plan (when `apply_system_writes`)
  and append the honest outcome suffix.

## Known gaps / next integration step

- The shell binary (`main.rs`, outside this slice's file scope)
  still applies volume via its own wpctl/pactl helper without the
  amixer fallback; switching it to `plan_volume` + `execute_plan`
  is a small follow-up. Agent API already uses the plan.
- Display mode set, default-app xdg-mime set, and time-zone set
  are planned/gated/tested but not yet bound to a UI row action;
  their rows remain stored/admin-applied and say so.
- No UPower D-Bus, BlueZ, or NetworkManager D-Bus client yet;
  reads use sysfs + tool text only.
- Windows/macOS: no backends; rows keep the existing
  "not available on <platform> yet" / stored labeling.

## Tests

`settings_backends` unit tests use `MockRunner` (exact argv ->
canned output, call recording) and fixture sysfs trees:
parsers for every tool above, fallback order, confirmation
refusal executing nothing, brightness round-trip + floor,
validation refusals (injection-shaped names, unadvertised modes,
non-allowlisted MIME, bad zones), PATH tool detection.

# Crabby Settings — Sound

`crates/crabby-shell/src/settings_sound.rs` is the Sound completeness
model, following the exact pattern of the other `settings_*.rs`
modules: pure `std`, no new dependencies, no C/frameworks/webview,
semantic agent actions with permissions + confirmation + audit, strict
`key=value` persistence, and honest `Support` labelling
(`Available` / `StoredOnly(reason)` / `Unavailable(reason)` /
`NotImplemented(reason)`).

It is currently **isolated**: `lib.rs`, `settings.rs`, and `main.rs`
were deliberately not edited (parallel agents). Wiring instructions
for the parent integrator are at the bottom.

## Honesty contract

- Linux readout only **reads** `/proc/asound` and `/sys/class/sound`.
  It never writes procfs/sysfs and never executes `pactl` / `wpctl` /
  `amixer`. Tools are detected (executable lookup on a caller-supplied
  `PATH`) and their output is parsed from text the caller captured
  with the read-only commands in `recommended_readonly_commands()`.
- Spatial audio, enhancements, the equalizer, Bluetooth codec/profile
  choice, exclusive mode, sample-format preference, mic-privacy
  enforcement, and the level meter are **stored-only** until a backend
  applies them. Rows and `backend_capabilities()` say so; the UI must
  render that label, not imply live processing.
- A test sound is only ever a **plan** (`TestSoundPlan`). Building one
  requires `explicit_user_action = true` plus dispatch confirmation,
  frequency 40–12,000 Hz, ≤3,000 ms/step, volume cap ≤60%. Nothing in
  the module can emit audio, open a microphone, or capture samples.
  The level meter (`LevelMeter`) is a display model fed by a backend.
- Agent mutations are audited as `applied-model-only` until a real
  backend confirms on hardware.
- On a host with no ALSA and no audio tools (including the current
  dev VM: no `/proc/asound`, no `/sys/class/sound`, no
  pactl/wpctl/amixer), the snapshot reports `AudioBackendKind::None`
  with explicit `unavailable_reasons`, and rows say
  "No audio device detected" instead of hiding the page.
- Windows (WASAPI/MMDevice) and macOS (CoreAudio) are explicit
  `NotImplemented` capability stubs.

## Model map

| Area | Types |
|---|---|
| Volume | `Volume` (0–100%, 101–150% only with over-amplification; gain + dB), `Balance` (−100…+100, `gains()`) |
| Devices | `AudioDevice`, `DeviceKind` (speakers/headphones/headset/earbuds/HDMI/USB/Bluetooth/line/mic/webcam/monitor/virtual), `Direction`, availability, default flag, channels, sample rates, Bluetooth battery/address |
| Format | `SampleRate` (8–384 kHz, common list), `SampleFormat` (s16/s24/s32/f32/f64/u8), `ChannelLayout` (mono…7.1, speaker names), `AudioFormat` (follow-backend, exclusive stored-only, buffer 5–500 ms) |
| Enhancements | `SpatialMode` (off/spatial/head-tracking), loudness EQ, bass boost, virtual surround, noise suppression, echo cancellation, auto-gain, 10-band `Equalizer` (±12 dB, presets) — all stored-only |
| Microphone | `MicPrivacy` (global on/off, `MicAccessMode` allow-per-app/ask/deny-all, capture indicator/alert, per-app grants), `app_may_capture()` decision model, `LevelMeter` (peak/RMS dBFS, clipping, decay, classification) |
| Per-app | `PerAppVolume` (relative volume, mute, output-routing override); `effective_gain()` = master × per-app, 0 when either muted |
| System sounds | enable, relative volume, theme, alert sound, mono audio, visual alerts |
| Bluetooth | `BluetoothAudio` (codec auto/SBC/AAC/aptX/aptX HD/LDAC/LC3, profile A2DP/HFP/auto, auto-switch, low-battery alert, multipoint) — stored-only; pairing stays in Devices |
| Test sound | `TestSoundPlan` / `TestToneStep` (per-speaker steps, subwoofer ≤80 Hz) |
| Settings | `SoundSettings` (+ `validate()` collecting all errors, `warnings()`, `normalized()` clamping without loosening mic privacy) |

Defaults match the basic rows already in `settings.rs` (volume 60%,
unmuted, system sounds on). `SoundSettings::from_legacy_basic(pct,
muted, system_sounds)` / `to_legacy_basic()` migrate
`sound.volume_pct` / `sound.muted` / `sound.system_sounds` losslessly.

Validation ranges enforced: master ≤100% (≤150% only if
over-amplification enabled), input/per-app/system ≤100%, balance
−100…+100, sample rate 8,000–384,000 Hz, buffer 5–500 ms, EQ bands
−12…+12 dB, low-battery threshold 0–100, no duplicate per-app ids,
selected devices must exist and match direction when an enumeration
is supplied (unavailable-but-known devices are warnings, not errors).

## Linux readout & parsers

- `read_linux_sound(proc_asound, sys_sound, path_env)` /
  `read_system_sound()` → `SoundSnapshot { cards, pcm_devices,
  sys_pcm_entries, tools, unavailable_reasons }`. Roots are
  parameters so tests use fixtures, never the host.
- `parse_asound_cards` (`/proc/asound/cards`), `parse_asound_pcm`
  (`/proc/asound/pcm`, one entry per playback/capture direction),
  `parse_sys_sound_entry` (`card0`, `controlC0`, `pcmC0D0p/c`, …).
- `detect_audio_tools(path_env)` → pactl/wpctl/amixer/aplay/arecord;
  `AudioTools::preferred_backend()`: PipeWire > PulseAudio >
  ALSA-only > None.
- Text parsers for caller-captured output: `parse_pactl_info`,
  `parse_pactl_list` (sinks/sources long form), `parse_pactl_short`,
  `parse_wpctl_status` (Sinks/Sources, `*` default, `[vol: 0.60
  MUTED]`), `parse_wpctl_get_volume`, `parse_amixer_sget`,
  `parse_aplay_list`. `devices_from_readings()` and
  `SoundSnapshot::alsa_devices()` build picker devices.
- `recommended_readonly_commands(tools)` lists the exact read-only
  commands a backend may run (`pactl list sinks`, `wpctl status`,
  `amixer sget Master`, …). This module runs none of them.

## Settings UI rows / pages

`SoundSettings::rows(devices, snapshot)` / `rows_for_page(...)` emit
generic `Row { id, page, label, desc, kind, value_label, support }`
(`Info/Toggle/Slider/BalanceSlider/Choice/Action/Link`). Legacy row
ids `sound.output`, `sound.volume`, `sound.muted`,
`sound.system_sounds` are preserved for the existing renderer.

| Page | Rows (ids) |
|---|---|
| Overview (`Sound`) | `sound.backend` (info), `sound.output` (choice or "No audio device detected"), `sound.volume` (slider), `sound.muted`, `sound.system_sounds`, links to every sub-page |
| Output | one choice row per output device (`sound.output_device.<id>`, unavailable greyed with reason), `sound.balance`, `sound.allow_overamplification`, `sound.output_format`, `sound.test` (action, explicit press only) |
| Input | `sound.input` (choice or "No microphone detected"), per-device rows, `sound.input_volume`, `sound.input_muted`, `sound.input_level` (meter, stored-only until fed), `sound.input_format` |
| Volume mixer | one slider per app (`sound.per_app.<app_id>`), or an honest empty-state row |
| Enhancements | `sound.spatial`, loudness/bass/virtual-surround/noise-suppression/echo/auto-gain toggles, `sound.equalizer` — every row `StoredOnly` |
| Microphone privacy | `sound.mic_enabled` (confirmation on enable), `sound.mic_access_mode`, `sound.mic_indicator`, per-app grant toggles |
| Bluetooth audio | `sound.bluetooth_codec`, `sound.bluetooth_profile`, `sound.bluetooth_auto_switch`, `sound.bluetooth_low_battery` — stored-only |
| Advanced | `sound.system_sounds_volume`, `sound.mono_audio`, `sound.visual_alerts`, `sound.reset` (action, confirmation) |

## Agent actions, permissions, confirmation, audit

`dispatch(settings, audit, devices, actor, permission, action,
confirmed, now_unix)` — same contract as the other modules:
deny-by-default (`agent.enabled = false`, max permission read-only),
presented permission capped by `agent.max_permission`, separate gates
`allow_microphone_changes` and `allow_test_sound`, optional
confirmation for all agent mutations, whole-model validation with
rollback on error, append-only bounded `AuditLog` (no clear/edit
action; denied/confirmation attempts recorded per audit config;
targets optionally redacted).

- **ReadOnly:** `ListDevices`, `GetSettings`, `GetMicrophoneState`,
  `ExportConfig`.
- **Operator:** master/input/per-app volume + mute + step (step-up
  unmutes, matching `settings.rs`), device choice, balance, format,
  spatial/enhancements/EQ, system sounds, Bluetooth preferences.
- **Admin:** microphone enable/access-mode/per-app grants, test-sound
  plan, section/full reset, config import.
- **Always confirmation (human or agent):** turning the microphone
  **on**, loosening mic access mode, granting an app mic permission,
  planning a test sound, resets, import, master volume >90%,
  enabling over-amplification. Turning the mic off / tightening
  access never needs confirmation.
- Reset and import preserve `agent` + `audit` gates — neither can
  silently widen who may act (tested).

Persistence: `to_config_text()` / `from_config_text()` strict
`key=value` (unknown/duplicate/bad values all reported). Per-app and
mic-grant entries use indexed keys (`app.<n>.*`, `micapp.<n>.*`) so
reverse-DNS app ids with dots round-trip unambiguously.

## Screenshot QA matrix (for when the page is rendered)

No GUI render is part of this module; when the parent wires rows into
Settings, capture at minimum:

| # | State | Expect |
|---|---|---|
| 1 | No devices (VM/container) | Overview shows backend "No audio backend detected", output "No audio device detected", page still navigable |
| 2 | ALSA only, no pactl/wpctl/amixer | Devices listed, volume rows labelled unavailable with reason |
| 3 | PipeWire, speakers + HDMI + BT headset | Default marked, BT battery shown, unavailable device greyed not hidden |
| 4 | Master 60% / muted / 120% over-amplified | dB label correct, muted shows stored %, over-amp warning visible |
| 5 | Balance −50 / centre / +50 | Labels "50% left" / "Centre" / "50% right" |
| 6 | Per-app mixer: 0, 1, many apps; one muted | Empty state honest; muted app shows stored % |
| 7 | Input: no mic; mic + level meter silent/good/clipping | "No microphone detected"; meter classes + clipping warning |
| 8 | Mic off → toggle on | Confirmation dialog; cancelling leaves mic off; audit entry written |
| 9 | Enhancements page, spatial + EQ on | Every row visibly "stored only" |
| 10 | Test speakers (stereo + 5.1) | Only after explicit press + confirmation; cap ≤60% shown; no sound on page open |
| 11 | Bluetooth page | Codec/profile rows stored-only; low-battery threshold slider |
| 12 | Narrow window / 200% scale / dark + light | No overlapping text, sliders and value labels fully visible |
| 13 | Keyboard-only + screen reader labels | Every row reachable, value + support label announced |
| 14 | Reset section / reset all | Confirmation; agent/audit gates unchanged afterwards |

## Wiring instructions (parent integrator)

1. `crates/crabby-shell/src/lib.rs`: add one line, alphabetically
   between `settings_search` and `settings_storage`:
   ```rust
   pub mod settings_sound;
   ```
2. `settings.rs`: replace the basic Sound rows with
   `SoundSettings::rows(...)`, seeding state via
   `SoundSettings::from_legacy_basic(volume_pct, muted,
   system_sounds)` and writing back `to_legacy_basic()` until the
   config migration lands. Keep row ids (already preserved).
3. Probe once off the UI thread: `read_system_sound()` for the
   snapshot; optionally run `recommended_readonly_commands()` in the
   backend and merge `devices_from_readings(parse_pactl_list(..))` /
   `parse_wpctl_status(..)` for friendly names/defaults/volumes.
4. Route row interactions through `dispatch(...)` with
   `Actor::Human` (and the agent API through `Actor::Agent`), surface
   `ConfirmationRequired` as a dialog, persist `to_config_text()`,
   and append audit entries to the shell audit log.
5. Backend apply step (future work, not in this module): apply
   model changes via PipeWire/PulseAudio/ALSA and only then upgrade
   audit outcomes from `applied-model-only`; feed `LevelMeter` from
   capture peaks; play `TestSoundPlan` steps only from the explicit
   test button.

## Tests

Standalone, self-contained (no crate wiring needed):

```sh
PATH=$HOME/.cargo/bin:$PATH TMPDIR=~/workspace/.tmp-crabby \
  rustc --edition 2021 --test -D warnings \
  crates/crabby-shell/src/settings_sound.rs -o /tmp/settings_sound_test
/tmp/settings_sound_test   # 28 passed
```

Coverage: legacy migration, volume/dB/over-amplification, balance,
effective gain, collect-all validation + normalization, strict
config round-trip/rejection, all parsers (asound cards/pcm, sysfs
entries, pactl info/list/short, wpctl status/get-volume, amixer,
aplay), fixture-root Linux readout, honest missing-host snapshot,
mic-privacy decisions, level meter, test-plan refusal/caps, agent
gates/permission ceiling, mic-enable confirmation (agent + human),
rollback, reset/import gate preservation, audit bounding/pruning,
stored-only/unavailable row labelling.

## Gaps / not done

- No live backend: nothing applies volume/device/format changes to
  PipeWire/PulseAudio/ALSA yet, and no tool is ever executed here.
- No real-hardware verification (dev VM has no audio device/tools);
  parsers are fixture-tested against documented output shapes.
- Mic-privacy enforcement, capture indicator, level-meter feed, DSP
  enhancements, Bluetooth codec/profile application, and test-tone
  playback all need backend/portal work; the model + labels are ready.
- Per-app stream discovery (sink-inputs) is modelled as stored
  entries only; live stream enumeration is backend work.
- Not wired into `lib.rs`/`settings.rs`/`main.rs` by design (above).

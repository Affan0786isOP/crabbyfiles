# Crabby Device Manager

Standalone system tool in the Crabby suite, built on the same pure-Rust
UI engine as CrabbyFiles (own platform/render/text/theme crates, no
frameworks, no webview, no new dependencies).

- Crate: `crates/crabby-devmgr` (library + `crabby-devmgr` binary)
- Integration note: the crate currently carries an empty `[workspace]`
  table so it builds/tests standalone without touching the shared
  workspace `Cargo.toml` while sibling suite crates are in flight.
  To integrate: add `"crates/crabby-devmgr"` to the workspace members
  delete that `[workspace]` table from the crate manifest, and delete
  the crate-local `Cargo.lock` (the workspace lockfile then governs).

## What it does

- Category sidebar (Processors, Display, Network, Storage, USB, Input,
  Audio, Power, System, Firmware, Other) with live counts, in the
  Windows Device Manager tradition.
- Searchable device list (name, driver, vendor, IDs, properties) with
  status pills: Working / No driver / Disabled / Unknown.
- Properties pane: manufacturer, driver, location, device ID, and the
  raw detail rows collected for that device.
- Actions, all confirmation-gated where destructive:
  - Enable / Disable device
  - Uninstall device (administrator only)
  - Scan for hardware changes (bus rescan)
  - Update driver — honestly reports not-implemented (no driver-store
    backend exists yet; use the OS package manager)
  - Undo (Ctrl+Z): disable→enable, enable→disable, uninstall→rescan
- Light / Dark / Glass themes; glass chrome with fully opaque dialogs;
  vector category icons drawn by the painter (no emojis, no assets).
- Headless modes for agents and screenshots:
  - `crabby-devmgr --once` — grouped text table
  - `crabby-devmgr --once --json [--search q] [--category network]`
  - `crabby-devmgr --render out.png --theme light|dark|glass`
  - `crabby-devmgr --once --problems` / `--export csv|text`
  - `--locale en|fr|de|es` (chrome labels; device names untranslated)
- Preferences persist to `$XDG_CONFIG_HOME/crabby/devmgr.conf`
  (theme/locale/category/problems-only; `CRABBY_DEVMGR_PREFS` overrides).
- Ctrl+P problems-only filter, Ctrl+E CSV inventory export to
  `~/devmgr-inventory.csv`. Bluetooth adapters (`/sys/class/bluetooth`)
  and bound-driver module versions are enumerated where sysfs exposes
  them. Agent verbs add health/categories/diagnose/export/
  accessibility_tree. i18n is chrome-labels only.

## Platform backends (honest status)

| Platform | Enumeration | Actions |
| --- | --- | --- |
| Linux | Real: `/sys` PCI, USB, net, block, input, DRM, sound, power, thermal, DMI + `/proc/cpuinfo` and ALSA cards | Real sysfs writes: PCI `enable`/`remove`, USB `authorized`/`remove`, PCI `rescan`. OS errors (e.g. permission denied when not root) are surfaced verbatim. |
| Windows | SetupAPI/CfgMgr32 FFI (present devices, class, manufacturer, hardware IDs, problem codes) | Enable/disable/remove via `SetupDiCallClassInstaller`, rescan via `CM_Reenumerate_DevNode`. Cross-checked, **unverified on hardware** |
| macOS | `system_profiler` parsing (hardware/display/USB/network/storage/audio/power/Bluetooth/camera/Thunderbolt) | Not implemented (no IOKit mutation), reported as such |

Notes:

- Loop/ram/dm block devices and partitions are excluded from Disk
  drives (virtual devices / volumes, not physical disks).
- DMI product serial numbers are deliberately not read into the UI,
  screenshots, or agent output.
- The GUI runs as *operator*, or *administrator* when euid is 0 on
  Linux. Uninstall requires administrator; the agent API enforces this
  regardless of what the UI shows.

## Semantic agent API (library crate)

`crabby_devmgr::DeviceManager` is the agent-facing surface:

```rust
let mut mgr = DeviceManager::system();
let nics = mgr.search("virtio network");
let dev  = mgr.get_device("pci:0000:00:03.0");
let list = mgr.list_devices(&DeviceFilter {
    category: Some(Category::Network),
    status: None,
    query: String::new(),
});
let outcome = mgr.perform_action(
    "agent", Permission::Operator,
    Some("pci:0000:00:03.0"), Action::Disable,
    true, // confirmed
)?;
mgr.undo_last("agent", Permission::Operator)?;
let audit = mgr.audit_log(); // every attempt, including denied ones
```

Guarantees:

- Permission levels `ReadOnly < Operator < Admin`; enable/disable/
  rescan need operator, uninstall/update-driver need admin.
- Disable/uninstall/update-driver require explicit confirmation.
- Applicability is checked before execution (e.g. processors, firmware
  and system devices cannot be disabled; uninstall is PCI/USB only).
- Every attempt — success, denial, or failure — is appended to the
  audit log with actor, permission, action, device, and result.
- Undo is available where an inverse exists (see above); a failed undo
  keeps its record so it can be retried.
- The executor is injectable (`ActionExecutor` trait) so agents and
  tests can run the full gating/audit/undo logic without touching
  hardware. `SystemExecutor` is the real backend.
- `devices_to_json` / `device_to_json` serialize devices for agents
  without a serde dependency.

## Tests

`cargo test --offline` in the crate covers PCI class/vendor/virtio
decoding, `/proc/cpuinfo` and ALSA card parsing, search/filter/counts,
permission + confirmation gating, audit logging, undo, applicability
rules, JSON escaping, CLI parsing, PNG encoding, and enumeration
against a synthetic `/sys` + `/proc` fixture tree.

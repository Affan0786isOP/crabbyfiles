# Windows / macOS system-tool backends

Status: **implemented, cross-checked, parser-tested — not yet run on
real Windows or macOS hardware.** Every backend below either talks to
the OS through direct FFI declarations (pure Rust, no `windows` /
`core-foundation` crates, no C compiled — the platform crate's
approach) or drives the platform's own tool with an argument vector
(never a shell), mirroring how the Linux backends drive `systemctl`,
`ufw`, `journalctl`, etc. OS errors surface verbatim; nothing is
invented when a tool refuses (missing elevation, Full Disk Access,
localized output).

Verification so far:

- `cargo check` for `x86_64-pc-windows-gnu` and `aarch64-apple-darwin`
  on all seven crates (lib + bin).
- Parser/mapping unit tests with recorded-format fixtures, run on
  Linux (`src/winmac.rs` in each crate).
- **Not** verified: running on Windows/macOS, linking against real
  `advapi32`/`setupapi`/`wevtapi` import libraries on a Windows host,
  localized (non-English) tool output, elevation prompts.

## Per tool

| Tool | Windows | macOS |
|---|---|---|
| Services | SCM FFI: `EnumServicesStatusExW` + `QueryServiceConfigW` enumeration (state, PID, start type); `StartServiceW` / `ControlService` / `ChangeServiceConfigW` control; token-elevation check | `launchctl list` enumeration; `launchctl print` detail (system, then gui domain); `kickstart`/`kill`/`enable`/`disable` control. Enablement is not reported by `launchctl list`, so startup stays Unknown |
| Firewall | `netsh advfirewall show allprofiles` + `firewall show rule name=all` (duplicate names de-duplicated); create/delete/enable plans already existed and now execute against a real snapshot | `socketfilterfw --getglobalstate/--listapps` + `pfctl -s info`/`-sr` (pf usually needs root; failure is a warning, app-firewall data still shown); app-rule create/delete and global on/off via `socketfilterfw`; pf port-rule creation still refused (needs anchor file + root reload) |
| Device Manager | SetupAPI FFI: `SetupDiGetClassDevsW` (present, all classes), registry properties (friendly name, class, manufacturer, service, hardware IDs, location), `CM_Get_DevNode_Status` problem codes; enable/disable/remove via `SetupDiCallClassInstaller`, rescan via `CM_Reenumerate_DevNode` | `system_profiler` (hardware, displays, USB, network, NVMe/SATA/storage, audio, power, Bluetooth, camera, Thunderbolt) parsed into categories; processor derived from Hardware Overview. Actions not implemented (no IOKit mutation) and say so |
| Disk Management | Drive-letter volumes via kernel32 FFI (`GetLogicalDrives`, `GetDriveTypeW`, `GetVolumeInformationW`, `GetDiskFreeSpaceExW`). This is a volume view, **not** a physical partition layout (`IOCTL_DISK_GET_DRIVE_LAYOUT` needs an elevated `\\.\PhysicalDriveN` handle) — the snapshot note says so. System drive (`%SystemRoot%`) is protected from unmount actions | `diskutil list` + per-device `diskutil info` (exact byte counts, mount points, APFS volumes); `/` and `/System/Volumes/Data` protected |
| Event Viewer | wevtapi FFI: `EvtQuery` (reverse direction) / `EvtNext` / `EvtRender` (`EvtRenderEventXml`), event XML parsed (provider, ID, level, time, PID, EventData). The localized human message needs publisher-metadata rendering; message is assembled from `RenderingInfo`/`EventData`, raw XML kept. Security channel usually needs elevation | `log show --style ndjson --last 10m --info` parsed (messageType, subsystem, PID). No count limit exists in `log show`, so the window is time-bounded and trimmed to the newest N |
| Security Center | Firewall (netsh profiles), Defender (`Get-MpComputerStatus`: antivirus/real-time/signature age — reports Defender's own state, never "clean"), BitLocker (`manage-bde -status`, needs elevation), updates (`Get-HotFix` recency) | Application Firewall (`socketfilterfw`), FileVault (`fdesetup`), SIP (`csrutil`), Gatekeeper (`spctl`), updates (`softwareupdate --history` recency; pending-update check would need a network query and is not claimed). XProtect state is reported unverified |
| Recovery | `vssadmin list shadows` (needs elevation; restore-point descriptions are not exposed by vssadmin, so labels are volume + creation time) + `reagentc /info` WinRE status. Applying points stays in WinRE | `tmutil destinationinfo` / `listbackups` (may need Full Disk Access) / `status`. Restoring stays in macOS Recovery / Migration Assistant |

## Known gaps / next steps

1. **Real-hardware runs** on Windows and macOS (the big one): FFI
   struct layouts follow the documented Win32 ABI, but only a real
   run proves enumeration, control actions and error paths.
2. Windows physical-disk layout via `IOCTL_DISK_GET_DRIVE_LAYOUT_EX`
   + `IOCTL_STORAGE_QUERY_PROPERTY` (model/serial/rotational).
3. Localized `netsh`/`vssadmin`/`manage-bde` output (field labels are
   English-only parsers; unparsed output is reported, not guessed).
4. Event Viewer localized messages via `EvtRender` with publisher
   metadata (`EvtFormatMessage`).
5. macOS device actions via IOKit, and launchd enablement via
   `launchctl print-disabled`.
6. SMART/NVMe health on all platforms (still honestly Unknown).

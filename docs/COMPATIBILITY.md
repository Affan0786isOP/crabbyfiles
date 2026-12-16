# Compatibility: Proton/Wine detection, seamless VM, failure learning

Crate: `crates/crabby-compat` (pure std, no dependencies). CLI:
`crabby-compat detect | plan <program> | vm-plan [name] | classify <code> <stderr...>`.

## What is real

- **Runtime detection** probes the filesystem and only reports
  runtimes whose executable exists: Steam
  (`steamapps/common/Proton*/proton`), Steam
  `compatibilitytools.d/*/proton` (GE-Proton), Bottles and Lutris
  runners (`<runner>/bin/wine`), Heroic tools, and system PATH
  (`wine-staging`, `wine64`, `wine`). Flatpak/Snap Steam roots are
  included. Results are deduplicated by canonical path (the
  `~/.steam/steam` symlink case) and sorted Proton-first, newest
  version first. Roots are injectable (`ProbeRoots`) so tests run
  against fixture trees. Detection never executes a candidate
  binary; version labels come from directory names.
- **PE inspection** is structural: MZ stub, `PE\0\0` signature at
  `e_lfanew`, COFF machine type (x86 / x86_64 / arm64). MSI is
  checked for the OLE2 magic; `.bat`/`.cmd` are batch scripts. A
  renamed text file is not offered a Wine launch.
- **Launch plans** are argv + env + warnings built from a detected
  runtime. Proton plans carry `STEAM_COMPAT_DATA_PATH` and
  `STEAM_COMPAT_CLIENT_INSTALL_PATH` with the `run` verb; Wine
  plans carry `WINEPREFIX` and route MSI/batch through
  `msiexec`/`cmd` (Proton refuses those honestly instead of
  producing a plan that cannot work). Extra env is allowlisted —
  `LD_*`/`DYLD_*` loader-injection keys are dropped with a warning.
- **Failure learning** classifies exit code + stderr tail
  (missing DLL, graphics init, anti-cheat/kernel driver, corrupt
  prefix, runtime missing, timeout, crash), stores a normalized
  signature (paths/hex/numbers collapsed, max 512 records, local
  text format), and recommends the next runtime with the counts
  shown. A runtime with 2+ same-kind failures and no success is
  avoided while an alternative exists. Kernel anti-cheat history
  produces a seamless-VM/native-Windows suggestion, because
  Proton/Wine cannot load a Windows kernel driver by design.
- **Seamless VM subset**: spec validation against host caps
  (KVM, RAM, CPUs, QEMU presence), a QEMU dry-run argv (q35,
  KVM or honest TCG downgrade with warning, QXL + SPICE display,
  vdagent channel `com.redhat.spice.0`, virtio disk/net, 9p
  shared folders with read-only support and writable-share
  warnings), ordered bring-up steps including guest-side ones,
  and a state machine where `SeamlessReady` is only reachable
  after the guest agent connects — never assumed at boot.

## What is not done (honest limits)

- Nothing executes Wine, Proton, or QEMU. Plans are dry runs; a
  future backend may execute one after explicit user confirmation.
- No disk-image creation, ISO download, Windows licensing, or
  guest-agent communication. Seamless windows/clipboard/
  drag-and-drop need SPICE guest tools (Windows) or spice-vdagent
  (Linux) installed inside the guest.
- Shared folders use 9p in this subset; virtiofs (needs
  virtiofsd) is a later step. No GPU passthrough/VFIO, no
  Looking Glass, no snapshot management.
- Failure learning is counts, not a model, and only as good as
  the recorded history. Signatures are stored locally only.
- The Settings gaming profiles (`settings_gaming.rs`) are not yet
  wired to this crate; that integration is a separate step.

## Screenshots

`screenshots/compatibility/{light,dark,glass}.png`, rendered by
`tools/render-compat-screenshots.py` from the real fixture report
(`cargo run -p crabby-compat --example compat_report`): fixture
Steam/Bottles/PATH tree → detection → learned recommendation →
launch plan → VM plan. The page layout is a preview rendering of
that computed data, not a shipped GUI surface.

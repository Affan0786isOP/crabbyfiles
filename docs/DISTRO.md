# Crabby Linux — distro spin plan & prototype

Status: **prototype / feasibility**. Not a released distro.
No ISO is published yet; nothing here is a support commitment.

<!-- current-state:start -->
## Current state (2026-12-16)

This block is the current truth; the dated sections below are a
build log whose counts and claims were true when written.
`packaging/distro/check-doc-drift.py` (run by
`validate-distro.sh`) fails if this block, the distro README,
`PERSISTENCE.md` or the `build-iso.sh` header drift from the
tree (catalog count, installer test count, hook/probe/harness
markers, workflow, package list).

- Debian trixie live-build profile shipping the full suite:
  `packaging/suite-apps.tsv` is the single catalog, 40 binaries,
  staged by `stage-suite.sh` with generated desktop entries and
  a suite manifest (`/usr/share/crabby/suite-manifest`) that
  `crabby-boot-smoke` verifies in-guest; LightDM
  (`lightdm-gtk-greeter` pinned) autologins the live user into
  the Crabby xsessions entry, Openbox is the WM underneath,
  Crabby Shell is the desktop, and `lxpolkit` runs as the
  session polkit authentication agent. No xterm/Firefox in the image; Crabby Terminal and
  Browser are the defaults.
- Installer: `crabby-installer`, a Calamares-style prototype,
  **dry-run only** — it never writes a disk
  (`docs/DISTRO_INSTALLER.md`). First-boot is the OS-level
  `crabby-installer --first-boot` wizard, once per home.
- Persistence: opt-in home-only LUKS boot entry derived by the
  boot-menu hook, default entry non-persistent; destructive
  setup refused (no `--yes`). The three-boot QEMU harness
  `packaging/distro/qemu-persistence-test.sh` (write/check/
  absent, labelled ext4 fixture image from
  `packaging/distro/fixtures/`) is implemented and its guest
  probe and dry-run image construction are validator-tested;
  a green run against a built ISO, the LUKS variant and
  real-USB proof are still owed (`packaging/distro/PERSISTENCE.md`).
- CI: `.github/workflows/distro-iso.yml` is manual-dispatch
  only; it validates, builds the ISO in a Debian trixie
  container and QEMU-boot-tests it, with the persistence
  three-boot test behind the explicit `run_persistence`
  dispatch input. A green run of this exact profile has not
  been observed yet.
- Still honest gaps: no real install, no Crabby update
  channel, no secure lock/greeter (login/lock/WM are NoDisplay
  previews), per-app suite icons where an SVG exists (shared
  icon fallback), GRUB theme rendering on
  real UEFI firmware unverified, snapshot rollback only staged
  (`crabby-snapshot-setup` writes the snapper root config on an
  installed btrfs root and creates/converts `/.snapshots` as a
  btrfs subvolume when the `btrfs` binary is present, staged
  automatically at boot by `crabby-snapshot-setup.service`;
  first real snapper run and real snapshot/rollback proof
  still owed).
<!-- current-state:end -->

## Why a spin

Roadmap Phase 3: packaging ladder (AUR → Nix → Fedora → Debian), then a
Crabby spin — a major-distro base with CrabbyFiles (later the Crabby suite
and shell layer) as the default session. A spin is a packaging/curation
project, not a kernel fork. COSMIC/Pop!_OS is the precedent: distro
channel + app suite compounds reputation.

An early live ISO also serves marketing honestly: "try CrabbyFiles as the
default file manager in a live session, no install" — if it boots.

## Base choice

| Base | Tooling | Pros | Cons | Verdict |
|---|---|---|---|---|
| **Debian** (live-build) | `live-build`, Calamares in archive | Stable, huge archive, reproducible-ish, live-build scriptable in CI, security team | Older packages, Rust toolchain floor, branding is ours to do | **Prototype base** |
| Arch (archiso) | `archiso` profile | Rolling, Rust-friendly audience, AUR synergy, current kernel | archiso needs Arch host/container, rolling = support churn, installer story weaker | Revisit for spin v2 |
| Fedora (livemedia-creator / kiwi) | `livemedia-creator`, Anaconda | COSMIC-spin precedent, atomic variants, quality signal | Heavier tooling, Fedora review/trademark rules for "spin", slower iteration | Revisit at Phase 3 gate |
| NixOS | Nix module + ISO image | Declarative, reproducible, we already ship a flake | Small desktop-user audience, steep contributor curve | Keep as package channel |

Prototype decision: **Debian stable (trixie, glibc 2.41 — bookworm 2.36 is too old for binaries built on current Ubuntu) + live-build**, minimal
X11 session (Openbox) because CrabbyFiles' Linux backend is X11-first
(Wayland client exists but real-compositor verification is pending).
XFCE/GNOME would bury the point and add ~500 MB; Openbox as the
WM underneath Crabby Shell keeps the ISO small and the suite
front-and-center. (The shell layer now exists and is the
session desktop; Openbox remains only the WM.)

## Prototype profile (`packaging/distro/`)

- `build-iso.sh` — builds every catalog package, stages the suite
  into the live-build tree via `stage-suite.sh`, runs `lb config`
  + `lb build`, prints ISO size/sha256.
- `live-build/config/package-lists/crabby.list.chroot` — minimal
  packages: Xorg, Openbox, LightDM (autologin live user),
  NetworkManager, fonts, `libx11-6`, `live-boot`, firmware/
  microcode plus Wi-Fi/Bluetooth/audio userspace, and the
  runtime tools the suite/installer/update paths invoke by
  name (`polkitd`/`pkexec` for the staged helper policy,
  `cryptsetup`, `efibootmgr`, GRUB/systemd-boot packages for
  the installer's bootloader choices, ESP/root filesystem
  tools, `snapper`/`timeshift` for the update snapshot gate,
  `pactl`/`udisksctl`/`upower`/`rfkill`/`brightnessctl`
  userspace, locale/keyboard/tzdata). Validator-pinned for
  presence only; a first real snapper run, a real polkit run
  and hardware function remain owed. No xterm and no Firefox:
  Crabby Terminal/Browser are the defaults.
- `includes.chroot/` — suite binaries + generated `.desktop`
  entries, skel `mimeapps.list` defaults, Crabby xsessions
  entry, Openbox autostart launching Crabby Shell and the
  first-boot hook, boot-smoke/persistence-setup/snapshot-setup/
  update wrappers, the snapshot-setup systemd oneshot, branding
  (hostname `crabby`, os-release
  overlay hook). `crabby-snapshot-setup` (`--status`/`--plan`/
  `--apply`/`--boot-apply`/`--convert-subvolume`) stages the
  snapper `root` config and `/.snapshots` on an installed btrfs
  root with snapper present, refusing (writing nothing) a live
  session, a non-btrfs root, absent snapper, an existing
  config, or symlinked paths; timeshift is reported only,
  since configuring it needs a backup-device choice. When the
  `btrfs` binary is present, `--apply` creates `/.snapshots`
  directly as a btrfs subvolume (0750); if creation fails or
  `btrfs` is absent it falls back to a plain directory, notes
  the conversion still owed, and still succeeds.
  `--convert-subvolume` converts an empty plain `/.snapshots`
  directory to a subvolume (an existing subvolume is reported
  as such, exit 0) and refuses a non-empty plain directory —
  snapshot data is never moved, so that conversion stays
  manual — as well as a symlink, a missing or non-directory
  `/.snapshots`, no snapper config, or absent `btrfs`; a
  create failure after removing the empty directory restores
  a plain 0750 directory. `--status` names the state
  (subvolume, plain directory with conversion owed, or
  non-empty plain directory needing manual conversion)
  without changing its ready/exit semantics, and `--plan` is
  state-aware about subvolume creation/conversion owed.
  `crabby-snapshot-setup.service` runs `--boot-apply` every
  boot (gated off recovery/smoke boots): not-applicable
  systems log a skip and exit 0, an installed btrfs root is
  staged once, later boots are idempotent, an interrupted
  staging (config present, `/.snapshots` missing) is completed
  without touching the config (as a subvolume when `btrfs` is
  present), and an already-ready system with an empty plain
  `/.snapshots` has it converted; a non-empty directory or
  absent `btrfs` logs the conversion still owed and exits 0,
  never failing the boot. Staging, boot wiring and subvolume
  creation/conversion are fixture-tested with a fake `btrfs`
  binary; a first real snapper run and proving
  snapshot/rollback on a real installed system are still
  owed, and no real-hardware result is claimed.
- Boot: BIOS + UEFI (live-build default), live user `crabby`
  autologin; isolinux splash + GRUB theme wired by the guarded
  0910 hook, which also derives the opt-in persistent entry
  and a prototype recovery entry (`crabby.recovery=1`, never
  persistence params). The recovery session tooling is the
  read-only `crabby-recovery-status` wrapper (delegating to
  `crabby-recovery --boot-status`): it classifies the boot from
  the kernel command line, prints the safe recovery plan and the
  refusals, and exits 3 on inconsistent/unknown parameters
  (recovery+persistence, conflicting flags, unreadable cmdline).
  Restore/reset execution is still disabled and helper-gated.
- Installer: `crabby-installer`, Calamares-style and dry-run
  only (not Calamares itself; see `docs/DISTRO_INSTALLER.md`
  for why). Real install is gated on the helper/QEMU/hardware
  proofs listed there.

## Size estimate

Minimal Debian live + Xorg/Openbox/LightDM/NetworkManager ≈ 700 MB–1 GB
ISO; the suite itself is tens of MB. Target < 1.2 GB for the
prototype, < 2 GB with a real installer + suite.

## CI

`.github/workflows/distro-iso.yml` exists: manual
`workflow_dispatch` only (ISO artifacts are large, 7-day
retention). It validates the profile, builds the suite, builds
the ISO in a Debian trixie container (Ubuntu's live-build is
too old for trixie), QEMU-boot-tests it headless asserting
`CRABBY_BOOT_OK`, and runs the persistence three-boot test
only when the dispatcher sets `run_persistence`. A green run
of this exact profile has not been observed yet.

## Gates before publishing an ISO on crabbyfiles.com

1. Boots BIOS + UEFI in VM and on one real machine; live session reaches
   CrabbyFiles without manual steps.
2. Installer installs to disk (real helper behind the dry-run
   prototype), installed system boots,
   updates work (`apt upgrade` from Debian + our repo/PPA for Crabby).
3. Security update story documented; base release EOL tracked.
4. Trademark/branding check: "Crabby Linux" name, Debian trademark
   policy compliance (we are not Debian, say so).
5. Support load accepted: ISO users file distro bugs, not just app bugs.

## Honest limits

- Prototype ≠ distro. No own package repo and installer is
  dry-run only; the Debian base update channel is wired with a
  gated plan/download/apply flow plus read-only status/rollback-plan
  and a guarded apply journal (`crabby-update`), but there is
  no Crabby suite update channel inside the image yet, and
  update rollback is staged only (`crabby-snapshot-setup`
  snapper config plus `/.snapshots` subvolume
  creation/conversion on btrfs when the `btrfs` binary is
  present, with non-empty plain-directory conversion left
  manual; first real snapper run and real snapshot/rollback
  proof owed, timeshift device choice not automated).
- X11 session only; Wayland session waits on real-compositor proof.
- Signing: ISO checksums published; Secure Boot shim signing is Debian's
  (inherited), our binary inside is unsigned like other downloads.

## Prototype attempt log (2026-12-14)

Attempted in Muse VM (Ubuntu 24.04 container): installed live-build/
xorriso/squashfs-tools/debian-archive-keyring, fixed mirror config
(`--mode debian`, deb.debian.org) and base (trixie for glibc), staged
profile, debootstrap downloaded/extracted Debian base successfully.
**Blocked:** sandbox lacks CAP_CHOWN/CAP_SYS_ADMIN, so chroot package
configuration fails (`chown /var/mail: Operation not permitted`) and
live-build cannot mount proc/dev. User-namespace workaround also denied.
Conclusion: ISO build needs a real VM/CI runner (GitHub Actions ubuntu
runner has the needed privileges) — see
`packaging/distro/README.md` for the CI that now exists. Scripts
were validated to the
debootstrap stage; bootability is **unproven**.

## Crabby Shell v1 (2026-12-14)

`crates/crabby-shell` ships in the ISO and autostarts as the session
(Openbox remains only the WM underneath): taskbar with Start button,
pinned apps, running indicators (launched-this-session; real window
list needs a WM protocol), clock/date; start-menu launcher searching
`.desktop` apps with keyboard navigation; task manager from `/proc`
(CPU% deltas, RSS, SIGTERM end-task); control center (theme switch,
network interfaces, system info; sound honestly not wired yet);
utilities grid. Rendered with the own UI engine (platform/render/
text/theme). Screenshots: `docs/screenshot-crabby-shell.png`,
`docs/screenshot-crabby-shell-tasks.png`.

## Crabby Shell P0 basics (2026-12-15)

Taskbar/Start are customizable via `~/.config/crabby-shell/config`
(`key=value`; `CRABBY_SHELL_CONFIG` overrides the path): `start_label`,
`accent`, `crab_body`/`crab_dark`/`crab_belly`/`crab_background`
(hex), `crab_plate`, `bar_height` (44-72), `show_clock`,
`notifications`, `clipboard_history_max`, and
`pinned=Files:crabbyfiles;Terminal:xterm;Tasks:@tasks` (internal
targets: `@launcher @tasks @control @notifications @clipboard
@calculator @screenshot`). The Start crab is drawn from the same
geometry as the customizable SVG generated by `crab_svg()` in
`crates/crabby-shell/src/lib.rs` (colors validated, injection-safe).

Tray (right of pinned apps): **Alerts** notification center (unread
badge, dismiss/clear; launches and screenshots post here), **Clip**
clipboard history (reads the real platform clipboard on open, click
an entry to copy it back, deduped/capped), **Calc** calculator
(buttons + keyboard, `+ - * / %`, parentheses), **Shot** screenshot
(saves a PNG to `~/Pictures`, `CRABBY_SCREENSHOT_DIR` overrides;
never overwrites). The same four are in the Utilities grid.
Screenshot scope is honest: it captures the Crabby Shell desktop
surface, not other apps' windows (that needs a compositor/WM
capture protocol). Notifications are shell-internal for now (no
D-Bus `org.freedesktop.Notifications` server yet).

QA renders: `CRABBY_SHELL_VIEW=desktop|launcher|tasks|control|
utilities|notifications|clipboard|calculator` with
`CRABBY_SHELL_RENDER=/path/out.ppm` (render mode seeds demo
notifications/clipboard so panels are not empty).
(CPU% deltas, RSS, SIGTERM end-task); Settings / Control Center
(`crates/crabby-shell/src/settings.rs`) with sixteen categories:
Display, Sound, Network, Power, Storage, Bluetooth, Printers,
Default Apps, Startup, Personalization, Gaming, Users,
Time & Language, Update, Privacy and Accessibility. Real Linux
readouts where the system exposes them (DRM displays, backlight,
`/proc/asound/cards`, interfaces/gateway/DNS, battery/AC and CPU
governor, statvfs drive usage, trash/thumbnail-cache/temp sizes,
Bluetooth adapters + rfkill state, CUPS printers, mimeapps.list
defaults, autostart entries, GPU driver, controllers, timezone/
locale/keymap, package-metadata freshness, `/etc/passwd` + groups);
on Windows/macOS those rows say "not available yet" instead of
inventing values. Safe user-scoped writes land for real after an
opaque confirmation dialog (empty trash, clear thumbnail cache,
Bluetooth radio via rfkill, default printer via lpoptions, default
apps via mimeapps.list, startup enable/disable, power-plan governor
attempt, test page, reset); volume/brightness apply via
wpctl/pactl/backlight when available; theme/accent/wallpaper,
taskbar clock, time/date format and accessibility text
size/contrast apply live; everything else is an honestly-labelled
stored preference in `~/.config/crabby/settings.toml`. Telemetry is
locked off (Crabby collects none). Up/Down switches category, R
resets the category (with confirmation). Semantic agent API:
`crabby-shell settings list|get <id>|set <id> <value> [--confirm]|
reset [id|category:Name] [--confirm]|--json`, gated by
Privacy > Agent access with per-action confirmation and an audit
trail in the library API. Utilities grid. Rendered with the own UI
engine (platform/render/text/theme); the Settings panel and
confirmation dialog are opaque in Light, Dark and Glass. Screenshots:
`docs/screenshot-crabby-shell.png`,
`docs/screenshot-crabby-shell-tasks.png`,
`docs/screenshot-crabby-settings.png`,
`docs/screenshot-crabby-settings-power-light.png`,
`docs/screenshot-crabby-settings-storage-dark.png`,
`docs/screenshot-crabby-settings-bluetooth-glass.png`,
`docs/screenshot-crabby-settings-confirm-glass.png`.

## Suite integration (2026-12-15)

The ISO profile now ships the full suite, not just CrabbyFiles +
Shell: `packaging/suite-apps.tsv` (38 binaries; the single catalog
every installer reads, no distro-local manifest) drives the cargo
build, binary install, and generated `.desktop` launcher registration
in `build-iso.sh`; `validate-distro.sh` fails if a `crabby-*` binary
binary target is missing from the catalog. Session is a registered `Crabby`
xsessions entry (LightDM autologin, Openbox WM underneath, Crabby
Shell autostart with suite-pinned taskbar). Defaults via
`mimeapps.list` (files/text/images/PDF/archives/media/calendar/
http/mailto → suite apps). First-boot hook `crabby-first-boot` opens
the CrabbyFiles welcome wizard once per home. Boot branding:
isolinux splash + guarded menu-title rewrite hook (no custom
bootloader templates). Still prototype: no installer, no update
channel, per-app suite icons where an SVG exists (shared icon
fallback), Browser/Mail defaults despite
shell/stub limits, GRUB splash unthemed. Detail + gaps:
`packaging/distro/README.md`.

## Distro integration pass (2026-12-15)

The single catalog now covers **every** workspace binary target
exactly — including `crabby-agent`/`crabby-agent-mcp` (previously
excluded from the installer catalog; now `tools`/`nodisplay`/
`terminal` rows built by the `crabby-agent` package) and the
shell-layer/preview apps (Launcher, Notifications, Quick Settings,
Search, Widgets, Login, Lock, Window Management, all `NoDisplay`).
Staging is extracted to `packaging/distro/stage-suite.sh`, shared by
`build-iso.sh` and the validator's dry-run staging test (stub
binaries in, 38 binaries + desktop entries + mirrored mimeapps out;
a missing binary fails loudly). The validator also checks every
claimed MimeType has a suite default (editor source types added),
no xterm/Firefox in the package list (xterm removed — Crabby
Terminal is the session terminal), preview login/lock/wm are not
wired as session components, and the first-boot hook runs once per
home with `CRABBY_FIRST_BOOT=0` honored. Still honest gaps: no
installer, no persistence, no secure lock/greeter (LightDM
autologin only), Openbox WM underneath, GRUB splash unthemed, and a
QEMU boot of this exact profile still needs a privileged host/CI
run.

## Installer/distro next pass (2026-12-16, branch work)

- **Windows ISCC in CI**: `packaging.yml` gains a
  `windows-installer` job (ISCC compile against stub binaries +
  silent Compact/components/sweep/uninstall smoke via
  `packaging/windows/build-installer.ps1`) on every
  packaging-path change, and a manual `full_installer` dispatch
  that builds the whole suite and compiles the real (unsigned)
  installer as an artifact. Publishing `setup.exe` + SHA256SUMS
  and real Windows 10/11 hardware smoke remain human steps.
- **Packaging path filter fixed**: the workflow now also triggers
  on `crates/*/src/main.rs`, `crates/*/src/bin/**` (catalog
  sources), `assets/**` (shipped icons), `Cargo.toml`, `LICENSE`,
  `README.md`, and the two docs the `.iss` ships — previously a
  new binary target or icon change could drift the catalog
  without running the checker. `test-packaging.py` asserts the
  push/PR lists stay identical and complete.
- **QEMU boot test in CI**: `distro-iso.yml` boots the built ISO
  headless (`packaging/distro/qemu-boot-test.sh`, direct kernel
  boot + serial log) and asserts `CRABBY_BOOT_OK` from
  `crabby-boot-smoke.service`, which runs only under
  `crabby.smoke=1`. Menu rendering/LightDM login still manual.
  The same script carries a fail-closed guest install probe
  (`crabby.installprobe=verify` + install token: refuses
  live/persistence boots and overlay/loop roots, checks fstab
  root UUID, token marker, and suite binaries, emits
  `CRABBY_INSTALL_OK`/`CRABBY_INSTALL_FAIL`) for the QEMU
  install harness; fixture-tested in the validator, green
  install-to-disk run still owed (no real install yet).
- **GRUB theme**: `includes.binary/boot/grub/themes/crabby/`
  (background + menu colours, no custom fonts), wired by the
  guarded/idempotent 0910 hook only when present in the tree;
  fixture-tested in `validate-distro.sh`. Real UEFI rendering
  unverified.
- **Persistence**: design only (`packaging/distro/PERSISTENCE.md`:
  opt-in boot entry, home-only union, LUKS default because of
  autologin, gated destructive setup tool) with a read-only
  `check-persistence.py` enforcing the conf rules in the
  validator. Not enabled in the ISO.
- **Settings UI binding**: Display rows now bind to the display
  model (connected monitors, real DRM resolutions, orientation,
  expanded scale steps; xrandr apply attempt, confirmation-gated;
  refresh deliberately not offered — sysfs carries no rate).
  Default Apps writes every role key (browser http+https+
  text/html in one write), shows the system default and names
  split/stored divergence, validates desktop ids. Time zone uses
  the `settings_time_language` catalog (21 zones + fixed offsets)
  with a confirmed `timedatectl` apply attempt. Choice rows keep
  full option lists; the segmented UI renders a sliding
  4-window (`choice_window`) instead of truncating candidates.

## Installer / persistence / first-boot prototype (2026-12-16, branch)

`crates/crabby-installer` (catalog row `installer`, tools/
NoDisplay; suite 37 -> 38 binaries) is a Calamares-style GUI
installer prototype on the own UI engine: Welcome/language +
requirements, Location, Keyboard, Partitions (erase/alongside/
manual, layout computation, boot-medium refusal, LUKS/separate
home/swap options), Users (validation, password strength,
autologin guard), Summary (erase acknowledgement), Install
(Calamares-named job plan, destructive jobs flagged, progress
simulation), Finished. **Dry-run only**: `execute_real` refuses;
demo disks/requirements are labelled. The live session shows an
"Install Crabby Linux (prototype)" entry.

Persistence enable design is implemented as code + boot wiring,
still not destructive: the boot-menu hook derives an opt-in
"Crabby Linux (persistent, home-only, LUKS)" GRUB/isolinux entry
(default entry unchanged, idempotent, fixture-tested);
`crabby-persistence-setup` prints the gated plan and refuses
setup (no `--yes`); the Rust conf checker twins
`check-persistence.py`. First-boot is now the OS-level OOBE
(`crabby-installer --first-boot`: appearance, defaults, privacy
with telemetry locked off and agent access deny-by-default,
updates), preferred by the `crabby-first-boot` hook with the
CrabbyFiles wizard as fallback, once per home as before. The
hook skips recovery/smoke boots without consuming the marker,
holds its lock for the whole wizard run, and writes the done
marker only after the wizard exits successfully, so a crash
retries on the next login. Branding hook also writes
`/etc/hostname`, `/etc/issue.net`, and `/etc/motd` alongside
os-release and LightDM autologin (no greeter theme yet: no
greeter package is pinned, autologin only).
Detail, screenshots, tests and real-install gates:
`docs/DISTRO_INSTALLER.md`.

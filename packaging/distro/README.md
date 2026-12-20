# Crabby Linux prototype ISO

Debian (trixie) live-build profile: the full Crabby suite in a minimal
Openbox session with Crabby Shell as the desktop. Plan + gates:
`docs/DISTRO.md`. **Prototype only — not a public distro, installer is a
dry-run Calamares-style prototype (see
`docs/DISTRO_INSTALLER.md`); Debian base updates via the gated
`crabby-update` flow, no Crabby suite update channel yet.**

## What is in the image

- **Full suite** (`packaging/suite-apps.tsv` is the single source
  of truth for every installer, 40 binaries): CrabbyFiles core,
  the 15 everyday apps, the 15 system tools (including the
  headless `crabby-agent`/`crabby-agent-mcp` CLI/MCP rows,
  `NoDisplay`/`Terminal=true`), and the 9-row shell
  layer (Crabby Shell plus launcher, notifications, quick
  settings, search, widgets, window management, lock and login
  surfaces, all `NoDisplay`). There is no distro-local manifest
  anymore. `build-iso.sh` builds every package (deduplicated:
  `crabby-agent` ships two binaries) and `stage-suite.sh` installs
  binaries to `/usr/local/bin` and generates a `.desktop` entry per
  binary in `/usr/share/applications`, so the Crabby Shell launcher
  (which discovers `.desktop` files) and any other freedesktop
  launcher see the whole suite. Crabby Shell's own entry is
  `NoDisplay` (it is the session, not a launchable app).
  Login/Lock/WM are previews only — not the greeter, not a secure
  lock, not the session WM (Openbox still is) — and the validator
  fails if anything wires them up as such.
- **Session**: LightDM (with `lightdm-gtk-greeter` pinned) autologins
  the live user into the registered `Crabby` xsessions entry
  (`openbox-session`; Openbox is only the WM underneath). The skel
  Openbox autostart starts `crabby-shell` and the `lxpolkit` polkit
  authentication agent (both double-start guarded; without an agent
  `auth_admin` prompts could never appear), with a system-wide
  `/etc/xdg/openbox/autostart` fallback mirroring it for homes
  created without skel. Suite-pinned taskbar defaults live in
  `~/.config/crabby-shell/config` (Files/Terminal/Browser/Editor/
  Tasks/Settings — no xterm/Firefox pins; neither is in the image).
- **Default apps**: checked-in skel `mimeapps.list`, mirrored to
  `/usr/share/applications/mimeapps.list`: directories/files →
  CrabbyFiles, text → Text Editor, images → Image Viewer, PDF → PDF,
  archives → Archive, audio/video → Media, calendar → Calendar,
  http/https/html → Browser, mailto → Mail.
- **Installer prototype**: `crabby-installer` (catalog tools/
  NoDisplay) with a visible live-session "Install Crabby Linux
  (prototype)" entry. Calamares-style steps and job plan,
  **dry-run only** — it never writes a disk; demo data labelled.
- **First-boot wizard hook**: `crabby-first-boot` (Openbox autostart +
  `/etc/xdg/autostart` entry, idempotent via lock + done marker under
  `~/.config/crabby/`) opens the OS-level first-boot wizard
  (`crabby-installer --first-boot`: appearance, defaults, privacy,
  updates) once per home, falling back to the CrabbyFiles
  migration wizard (`CRABBY_WIZARD=1`) if the installer is absent.
  Opt out: `CRABBY_FIRST_BOOT=0`. The non-persistent live session is
  a first boot every time, so the wizard shows on each live boot —
  intentional for the try-it demo.
- **Boot branding**: 640×480 isolinux splash
  (`includes.binary/isolinux/splash.png`), a GRUB theme
  (`includes.binary/boot/grub/themes/crabby/`: 1024×768 background,
  title/menu colours, no custom fonts), plus a guarded, idempotent
  binary hook that rewrites generated boot-menu titles to "Crabby
  Linux (prototype, based on Debian)" and wires `theme=` only when
  the theme file landed in the ISO tree. No custom bootloader
  templates: replacing live-build's theme wholesale risks breaking
  boot.
- **Boot smoke (CI)**: `crabby-boot-smoke.service` runs only when
  the kernel command line carries `crabby.smoke=1` (never on a
  normal boot), verifies the staged suite/session payload against
  the suite manifest `stage-suite.sh` writes into the image
  (`/usr/share/crabby/suite-manifest`: every binary, desktop entry,
  helper, policy and wrapper), writes
  `CRABBY_BOOT_OK`/`CRABBY_BOOT_FAIL` to the serial console, and
  powers off. `qemu-boot-test.sh` boots the ISO headless in QEMU
  (direct kernel boot, ISO as CD-ROM) and asserts the marker;
  `distro-iso.yml` runs it after every ISO build. It does not
  prove isolinux/GRUB menu rendering or LightDM graphical login.
- **Persistence**: enable design implemented, destructive setup
  refused — opt-in persistent boot entry (home-only, LUKS)
  derived by the boot-menu hook, default entry unchanged;
  `crabby-persistence-setup` prints the gated plan only.
  `qemu-persistence-test.sh` is the three-boot QEMU harness
  (write/check/absent against a labelled ext4 fixture image
  built from `fixtures/persistence/`; `--dry-run` proves image
  construction without an ISO; `--luks <iso>` is the LUKS
  variant — host-built LUKS2 image, serial-console passphrase
  entry, wrong-passphrase boot must fail closed). Green
  three-boot runs (plain and LUKS) against a built ISO are
  still owed. See `PERSISTENCE.md` and
  `check-persistence.py`.

## Build / validate / test

```sh
packaging/distro/validate-distro.sh   # no root: catalog vs every
                                      # binary target, mime/pinned refs,
                                      # dry-run staging, first-boot test,
                                      # persistence fixtures/probe,
                                      # harness dry-run, doc-drift check
packaging/distro/qemu-persistence-test.sh --dry-run
                                      # labelled fixture image only,
                                      # no ISO boot
packaging/distro/qemu-install-test.sh --dry-run
                                      # plan + virtual disk only,
                                      # execute_real/green run owed
packaging/distro/qemu-install-test.sh --fixture-verify
                                      # guest verify-probe/token
                                      # contract on a fixture root
apt install live-build xorriso squashfs-tools debootstrap
sudo packaging/distro/build-iso.sh    # ISO in target/distro-build/*.iso
qemu-system-x86_64 -m 2048 -cdrom target/distro-build/*.iso
packaging/distro/qemu-persistence-test.sh target/distro-build/*.iso
                                      # three-boot persistence proof
```

CI: `.github/workflows/distro-iso.yml` (manual dispatch) validates the
profile, builds the suite from the manifest, builds the ISO in a
Debian trixie container, then QEMU-boot-tests it (serial
`CRABBY_BOOT_OK` asserted, log uploaded either way). The
persistence three-boot test runs in CI only when the dispatcher
sets the `run_persistence` input. Locally:
`packaging/distro/qemu-boot-test.sh <iso>` and
`packaging/distro/qemu-persistence-test.sh <iso>` (need
qemu-system-x86_64 + xorriso + e2fsprogs).

## Honest gaps

- Installer is dry-run only (no real install), persistence setup
  is refused, the persistence QEMU harness has not yet run
  green against a built ISO (LUKS variant implemented but
  likewise unrun, real-USB proof owed), no Crabby update
  channel inside the
  image. Login/lock/WM ship as NoDisplay previews only: live
  autologin via LightDM is still the only login path, there is no
  secure session lock, and Openbox is still the session WM.
- Per-app icons ship where a suite SVG exists in
  `assets/icons/suite/` (staged under the binary name); entries
  without one use the shared CrabbyFiles icon.
- Crabby Browser is a browser shell (own web engine is long-term) and
  Crabby Mail sync is stubbed, yet they are the http/mailto defaults
  for suite coherence — expect limits there.
- GRUB theme is wired by hook and fixture-tested; its on-screen
  rendering on real UEFI firmware is still unverified.
- Suite integration is validated at staging level (manifest, desktop
  generation, hooks, first-boot idempotency, GRUB hook fixtures,
  persistence checker/probe/harness dry-run, doc-drift check);
  a full ISO build + QEMU boot of this exact profile still needs
  a privileged host/CI run (the workflow does both, but a green
  run has not been observed yet), and the persistence three-boot
  run needs that same built ISO.

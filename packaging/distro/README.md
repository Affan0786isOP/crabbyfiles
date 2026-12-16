# Crabby Linux prototype ISO

Debian (trixie) live-build profile: the full Crabby suite in a minimal
Openbox session with Crabby Shell as the desktop. Plan + gates:
`docs/DISTRO.md`. **Prototype only — not a public distro, no installer
yet (Calamares is step 2), no update channel.**

## What is in the image

- **Full suite** (`suite-apps.tsv` is the single source of truth, 36
  binaries = every workspace binary target): CrabbyFiles, Crabby
  Shell, Terminal, Text Editor, Image Viewer, Task Manager, Archive,
  Backup, Browser, Calculator, Calendar, Clipboard, Clock, Device
  Manager, Disk Management, Event Viewer, Firewall, Mail, Media,
  Notes, Paint, PDF, Recovery, Security Center, Services, Store,
  plus the shell-layer apps (Launcher, Notifications, Quick Settings,
  Search, Widgets) and previews (Login, Lock, Window Management),
  plus the `crabby-agent` / `crabby-agent-mcp` CLIs. `build-iso.sh`
  builds every package (deduplicated: one package can ship two
  binaries) and `stage-suite.sh` installs binaries to
  `/usr/local/bin` and generates a `.desktop` entry per binary in
  `/usr/share/applications`, so the Crabby Shell launcher (which
  discovers `.desktop` files) and any other freedesktop launcher see
  the whole suite. Shell/session/preview/CLI entries are `NoDisplay`
  (the agent CLIs also get `Terminal=true`); Login/Lock/WM are
  previews only — not the greeter, not a secure lock, not the
  session WM (Openbox still is), and the validator fails if anything
  wires them up as such.
- **Session**: LightDM autologins the live user into the registered
  `Crabby` xsessions entry (`openbox-session`; Openbox is only the WM
  underneath). The skel Openbox autostart starts `crabby-shell`
  (double-start guarded) with suite-pinned taskbar defaults in
  `~/.config/crabby-shell/config` (Files/Terminal/Browser/Editor/
  Tasks/Settings — no xterm/Firefox pins; neither is in the image).
- **Default apps**: checked-in skel `mimeapps.list`, mirrored to
  `/usr/share/applications/mimeapps.list`: directories/files →
  CrabbyFiles, text → Text Editor, images → Image Viewer, PDF → PDF,
  archives → Archive, audio/video → Media, calendar → Calendar,
  http/https/html → Browser, mailto → Mail.
- **First-boot wizard hook**: `crabby-first-boot` (Openbox autostart +
  `/etc/xdg/autostart` entry, idempotent via lock + done marker under
  `~/.config/crabby/`) opens CrabbyFiles with its first-run
  welcome/migration wizard (`CRABBY_WIZARD=1`) once per home.
  Opt out: `CRABBY_FIRST_BOOT=0`. The non-persistent live session is
  a first boot every time, so the wizard shows on each live boot —
  intentional for the try-it demo.
- **Boot branding**: 640×480 isolinux splash
  (`includes.binary/isolinux/splash.png`) plus a guarded binary hook
  that rewrites generated boot-menu titles to "Crabby Linux
  (prototype, based on Debian)". No custom bootloader templates:
  replacing live-build's theme wholesale risks breaking boot.

## Build / validate / test

```sh
packaging/distro/validate-distro.sh   # no root: manifest vs every
                                      # binary target, mime/pinned refs,
                                      # dry-run staging, first-boot test
apt install live-build xorriso squashfs-tools debootstrap
sudo packaging/distro/build-iso.sh    # ISO in target/distro-build/*.iso
qemu-system-x86_64 -m 2048 -cdrom target/distro-build/*.iso
```

CI: `.github/workflows/distro-iso.yml` (manual dispatch) validates the
profile, builds the suite from the manifest, then builds the ISO in a
Debian trixie container.

## Honest gaps

- No installer, no persistence setup, no Crabby update channel inside
  the image. Login/lock/WM ship as NoDisplay previews only: live
  autologin via LightDM is still the only login path, there is no
  secure session lock, and Openbox is still the session WM.
- Per-app icons do not exist yet: every desktop entry uses the shared
  CrabbyFiles icon.
- Crabby Browser is a browser shell (own web engine is long-term) and
  Crabby Mail sync is stubbed, yet they are the http/mailto defaults
  for suite coherence — expect limits there.
- GRUB (UEFI) boot-menu splash is not themed (isolinux/BIOS only);
  menu titles are rewritten by hook, entry structure is live-build's.
- Suite integration is validated at staging level (manifest, desktop
  generation, hooks, first-boot idempotency); a full ISO build + QEMU
  boot of this exact profile still needs a privileged host/CI run.

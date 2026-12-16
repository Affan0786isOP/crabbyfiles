# Crabby Linux prototype ISO

Debian (trixie) live-build profile: the full Crabby suite in a minimal
Openbox session with Crabby Shell as the desktop. Plan + gates:
`docs/DISTRO.md`. **Prototype only — not a public distro, no installer
yet (Calamares is step 2), no update channel.**

## What is in the image

- **Full suite** (`packaging/suite-apps.tsv` is the single source
  of truth for every installer, 36 binaries): CrabbyFiles core,
  the 14 everyday apps, the 12 system tools (including the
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
packaging/distro/validate-distro.sh   # no root: catalog vs every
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

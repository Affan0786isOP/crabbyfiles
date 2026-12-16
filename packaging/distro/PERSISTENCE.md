# Crabby Linux live persistence — design (not yet enabled)

Status: **enable design implemented in prototype; destructive
setup still design only / refused.** The default boot entry is
non-persistent. The boot-menu hook now derives the opt-in
"Crabby Linux (persistent, home-only, LUKS)" GRUB/isolinux entry
below (guarded, idempotent, fixture-tested in
`validate-distro.sh`), and the plan/validation logic lives in
`crates/crabby-installer/src/persistence.rs` with
`crabby-persistence-setup` in the ISO printing the plan and
refusing setup (no `--yes`). Creating/formatting the partition
remains disabled until the test plan at the bottom passes; the
boot menu must not claim persistence works before a
`persistence` partition actually exists. The read-only checker
`packaging/distro/check-persistence.py` (and its Rust twin
`crabby-installer --check-persistence`) validates a proposed
`persistence.conf` against the rules below.

## Mechanism: Debian live-boot persistence

Use the mechanism the base already ships (`live-boot` is in the
package list): a filesystem labelled `persistence` containing
`persistence.conf`, activated by adding `persistence` to the live
boot parameters. No custom overlay code in Crabby.

- **Opt-in only.** The default boot entry stays non-persistent.
  A separate boot-menu entry ("Crabby Linux (persistent)") adds
  `persistence persistence-encryption=none|luks` (see below).
  Auto-enabling persistence because a labelled partition happens
  to exist would silently save a "try it, nothing is kept"
  session — the opposite of the live promise.
- **Home-only by default.** `persistence.conf` contains exactly:
  ```
  /home/crabby union
  ```
  That persists user files, Crabby settings
  (`~/.config/crabby/settings.toml`), mimeapps defaults, shell
  config, and the first-boot done-marker (so the wizard runs
  once, as designed) — without persisting system state that can
  break the next ISO version (dpkg state, `/etc`, kernel modules
  for a kernel that is no longer booted).
- **Full-union (`/ union`) is a later, explicit choice**, only
  with an update/rollback story: a full overlay pinned to one
  ISO build rots when the ISO updates. If offered, it needs a
  version stamp in the overlay and a boot-time check that warns
  (not silently merges) on ISO version mismatch.
- **No persistence file on the ISO filesystem itself.** A
  loopback `persistence` file inside a FAT32 ESP/ISO partition
  caps at 4 GB and corrupts easily on unclean shutdown; a real
  partition (ext4, or LUKS+ext4) is the supported shape. Minimum
  recommended size 8 GB, setup tool warns below 4 GB.

## Encryption and the autologin problem

The live session autologins `crabby` with no password. Combined
with unencrypted persistence, anyone holding the USB stick owns
the saved home. Therefore:

- The setup flow **defaults to LUKS** (`persistence-encryption=luks`,
  passphrase asked at boot by live-boot) and presents unencrypted
  as the explicit "anyone with this stick can read your files"
  choice, never the silent default.
- Persistence must not be marketed as an installed system: no
  secure lock/greeter exists yet (login/lock are previews), so a
  persistent session is still not a private multi-user machine.
- Swap: none on the persistence partition (hibernation with a
  live overlay is out of scope); zram only if added later.

## Setup tool (destructive — gated, refused in prototype)

Creating the partition is destructive, so it is a separate,
explicit tool, not a first-boot side effect:

1. Runs only from a booted live session, lists candidate disks
   with model/size/serial, and requires typing the device name
   to confirm. Never auto-selects a disk; never touches the
   boot medium's ISO partition.
2. Creates the `persistence` partition in free space or on a
   dedicated device, formats ext4 or LUKS+ext4, writes
   `persistence.conf` (home-only line above), and verifies by
   re-reading the label + conf before reporting success.
3. Refuses when the target already contains a filesystem with
   data unless the user confirms the exact device again after a
   "this erases …" summary. No `--yes` flag in v1.
4. Until that tool exists and is tested on real hardware,
   persistence is documented as manual/advanced only.

## Interaction with existing pieces

- **First-boot wizard:** done-marker under `~/.config/crabby/`
  persists with home, so the wizard shows on the first
  persistent boot only. `CRABBY_FIRST_BOOT=0` still opts out.
- **Settings/default apps:** `settings.toml` and
  `~/.config/mimeapps.list` persist; system mimeapps from the
  ISO remains the fallback for a fresh home.
- **Boot smoke test:** `crabby.smoke=1` must never enable
  persistence; the QEMU test boots the plain live entry.
- **Updates:** replacing the ISO on the stick keeps the
  persistence partition. Home-only overlay makes this safe;
  settings files are version-tolerant (unknown keys ignored).

## Test plan before enabling

1. `check-persistence.py` passes the shipped `persistence.conf`
   template and rejects `/ union`, bind mounts outside home,
   and malformed lines (validator tests, no root).
2. QEMU two-boot test: boot with a blank persistence image,
   write a marker into `/home/crabby`, power off, boot again,
   assert the marker and the first-boot done-state survived;
   boot without `persistence` and assert they are absent.
3. LUKS variant of (2) with a test passphrase; wrong passphrase
   falls back to a non-persistent session with a clear message,
   never a half-mounted home.
4. Real USB stick on real hardware, BIOS + UEFI, including
   unclean-shutdown recovery (ext4 journal replay) before any
   public claim.

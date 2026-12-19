# Crabby Linux live persistence — opt-in entry + QEMU harness, setup still refused

Status: **enable design implemented in prototype; destructive
setup still refused.** The default boot entry is
non-persistent. The boot-menu hook derives the opt-in
"Crabby Linux (persistent, home-only, LUKS)" GRUB/isolinux entry
below (guarded, idempotent, fixture-tested in
`validate-distro.sh` over `fixtures/boot-menu/`), and the
plan/validation logic lives in
`crates/crabby-installer/src/persistence.rs` with
`crabby-persistence-setup` in the ISO printing the plan and
refusing setup (no `--yes`). The QEMU three-boot harness
(`qemu-persistence-test.sh`, test plan item 2) is implemented;
running it green against a built ISO, the LUKS variant, and
real-USB proof are still owed, so creating/formatting the
partition remains disabled and the boot menu must not claim
persistence works before a `persistence` partition actually
exists. The read-only checker
`packaging/distro/check-persistence.py` (and its Rust twin
`crabby-installer --check-persistence`) validates a proposed
`persistence.conf` against the rules below; the good and bad
cases are checked in under `fixtures/persistence/`.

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
  (not silently merges) on ISO version mismatch. Groundwork in
  the plan model: `Scope::FullUnion` requires a separate
  explicit acknowledgement and the scoped checker
  (`check_conf_scoped` / `check-persistence.py --full-union`)
  accepts exactly `/ union` and rejects home-only/mixed confs;
  no boot entry or setup path offers it yet. A read-only
  status probe (`crabby-installer --persistence-status`) reports
  not-active / available-not-opted-in / active / inconsistent
  (incl. recovery boot carrying persistence params) from
  cmdline+mounts+label facts without mounting anything.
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
   persistence is documented as manual/advanced only. The
   QEMU harness below creates its own throwaway labelled
   image; it is not this setup tool and never touches a
   real disk.

## Interaction with existing pieces

- **First-boot wizard:** done-marker under `~/.config/crabby/`
  persists with home, so the wizard shows on the first
  persistent boot only. `CRABBY_FIRST_BOOT=0` still opts out.
- **Settings/default apps:** `settings.toml` and
  `~/.config/mimeapps.list` persist; system mimeapps from the
  ISO remains the fallback for a fresh home.
- **Boot smoke test:** `crabby.smoke=1` alone must never
  enable persistence; the QEMU boot test boots the plain
  live entry. The persistence harness adds the explicit
  `persistence` parameter itself, and the guest probe
  (`crabby.persistprobe=write|check|absent` in
  `crabby-boot-smoke`) fails write/check without that
  parameter and fails the absent boot with it.
- **Updates:** replacing the ISO on the stick keeps the
  persistence partition. Home-only overlay makes this safe;
  settings files are version-tolerant (unknown keys ignored).

## Test plan before enabling

1. **Done (validator, no root).** `check-persistence.py`
   passes `fixtures/persistence/persistence.conf` and rejects
   the checked-in bad fixtures: `/ union`, bind, outside-home,
   mixed-scope,
   duplicate, malformed, empty and `..` traversal confs.
2. **Harness implemented; green run against a built ISO
   still owed.** `qemu-persistence-test.sh <iso> [log-dir]`
   builds a blank ext4 image labelled `persistence` from the
   fixture conf (no root, `mke2fs -d`), attaches it beside
   the ISO, and boots three times by direct kernel boot:
   write (marker + first-boot done-marker into
   `/home/crabby`, `CRABBY_PERSIST_WRITE_OK`), check (both
   survived, `CRABBY_PERSIST_CHECK_OK`), and absent (image
   attached but no `persistence` parameter, both absent,
   `CRABBY_PERSIST_ABSENT_OK` — proving opt-in). The guest
   probe is fixture-tested in `validate-distro.sh`, and
   `--dry-run` proves image construction without an ISO;
   neither is a substitute for the three-boot run. CI runs
   it only behind the manual `run_persistence` dispatch
   input on `distro-iso.yml`.
3. **Harness implemented; green run against a built ISO still owed.** `qemu-persistence-test.sh --luks <iso>`
   builds a LUKS2 image host-side (regular file only;
   cryptsetup + device-mapper, so root is required and the
   harness refuses honestly without them; per-run passphrase
   fed via stdin/fd only, never argv/env/cmdline, never
   logged), then boots write/check with
   `persistence persistence-encryption=luks`, answering the
   guest-console passphrase prompt over the serial line via
   `qemu-serial-driver.py`. A wrong-passphrase boot must
   fail closed: prompt answered, `CRABBY_PERSIST_CHECK_OK`
   never appears, no half-mounted home. The absent boot is
   unchanged. The serial driver is fixture-tested in
   `validate-distro.sh` (fake guest console: correct entry
   reaches the marker, wrong entry fails closed, passphrase
   absent from the log); that is not a substitute for the
   encrypted three-boot run. `--luks-dry-run` remains the
   plan-only groundwork: it validates the fixture, builds
   the plain labelled image, and writes the exact LUKS plan
   without running cryptsetup or encrypting anything.
4. Real USB stick on real hardware, BIOS + UEFI, including
   unclean-shutdown recovery (ext4 journal replay) before any
   public claim.

# Distro validator / QEMU fixtures

Checked-in inputs for `validate-distro.sh` and
`qemu-persistence-test.sh`, so the cases under test are reviewable
files instead of printf strings buried in shell.

- `persistence/persistence.conf` — the one good conf: the exact
  home-only union line `PERSISTENCE.md` ships. The QEMU harness
  copies only this file into the root of the ext4 image it labels
  `persistence`; `check-persistence.py` must accept it.
- `persistence/root-union.conf`, `bind.conf`, `outside-home.conf`,
  `duplicate.conf`, `malformed.conf`, `empty.conf`,
  `traversal.conf`, `mixed.conf` — confs `check-persistence.py`
  must reject (full-root overlay, bind mount, path outside the
  live home, duplicate path, missing option, no entries, `..`
  traversal, mixed home-only + full-union scope). The mixed conf
  is also rejected under `--full-union`, which accepts exactly
  the root-union conf.
- `install/plan.conf`, `install/plan-luks.conf` — the good QEMU
  install-harness plan fixtures (virtual disk only, no device
  named) `check-install-plan.py` must accept; the other
  `install/*.conf` files (device target, tiny disk, bad layout,
  bad token, unknown key, negative size, path name, underscore
  integer) must be rejected.
- `boot-menu/grub.cfg`, `boot-menu/isolinux-live.cfg` — minimal
  live-build-shaped boot menus (one plain live entry each, no
  persistence, no Crabby branding yet). The validator runs the
  0910 boot-menu hook over copies of these twice and asserts the
  theme wiring, rebrand, exactly one opt-in persistent
  (home-only, LUKS) entry and exactly one recovery entry
  (`crabby.recovery=1`, never any persistence params) per menu,
  with the default entry left non-persistent.

These fixtures are test inputs only; nothing here is staged into
the ISO.

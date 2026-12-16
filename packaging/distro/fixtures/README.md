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
  `traversal.conf` — confs `check-persistence.py` must reject
  (full-root overlay, bind mount, path outside the live home,
  duplicate path, missing option, no entries, `..` traversal).
- `boot-menu/grub.cfg`, `boot-menu/isolinux-live.cfg` — minimal
  live-build-shaped boot menus (one plain live entry each, no
  persistence, no Crabby branding yet). The validator runs the
  0910 boot-menu hook over copies of these twice and asserts the
  theme wiring, rebrand, and exactly one opt-in persistent
  (home-only, LUKS) entry per menu, with the default entry left
  non-persistent.

These fixtures are test inputs only; nothing here is staged into
the ISO.

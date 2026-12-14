# Crabby Linux prototype ISO

Debian (trixie) live-build profile with CrabbyFiles as default file
manager in a minimal Openbox session. Plan + gates: `docs/DISTRO.md`.

Build (Debian/Ubuntu host, root):

```sh
apt install live-build xorriso squashfs-tools debootstrap
sudo packaging/distro/build-iso.sh
# ISO lands in target/distro-build/*.iso
```

Test: `qemu-system-x86_64 -m 2048 -cdrom target/distro-build/*.iso`
Prototype only — no installer yet (Calamares is step 2).

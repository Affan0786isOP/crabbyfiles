#!/bin/sh
# Build the Crabby Linux prototype live ISO (Debian + live-build).
# Requires: live-build, xorriso, squashfs-tools, debootstrap; root (lb build).
# Usage: packaging/distro/build-iso.sh [workdir]
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="${1:-$ROOT/target/distro-build}"
PROFILE="$ROOT/packaging/distro/live-build"

command -v lb >/dev/null || { echo "live-build not installed (apt install live-build xorriso squashfs-tools)"; exit 1; }

if [ "${SKIP_CARGO:-}" != "1" ]; then
  echo "== building CrabbyFiles (release) =="
  (cd "$ROOT" && cargo build --release -p crabbyfiles -p crabby-shell)
fi

echo "== staging profile in $WORK =="
mkdir -p "$WORK"
cp -r "$PROFILE/config" "$WORK/"
INC="$WORK/config/includes.chroot"
mkdir -p "$INC/usr/local/bin" "$INC/usr/share/applications" \
         "$INC/usr/share/icons/hicolor/256x256/apps" \
         "$INC/etc/skel/.config"
install -m755 "$ROOT/target/release/crabbyfiles" "$INC/usr/local/bin/crabbyfiles"
install -m755 "$ROOT/target/release/crabby-shell" "$INC/usr/local/bin/crabby-shell"
install -m644 "$ROOT/packaging/linux/crabbyfiles.desktop" "$INC/usr/share/applications/"
install -m644 "$ROOT/packaging/linux/crabby-shell.desktop" "$INC/usr/share/applications/"
install -m644 "$ROOT/assets/icons/crabbyfiles-256.png" \
        "$INC/usr/share/icons/hicolor/256x256/apps/crabbyfiles.png"
# Default file manager for directories
cat > "$INC/etc/skel/.config/mimeapps.list" <<'EOF'
[Default Applications]
inode/directory=crabbyfiles.desktop
x-scheme-handler/file=crabbyfiles.desktop
EOF

cd "$WORK"
lb config \
  --mode debian \
  --mirror-bootstrap http://deb.debian.org/debian \
  --mirror-binary http://deb.debian.org/debian \
  --distribution trixie \
  --architectures amd64 \
  --binary-images iso-hybrid \
  --debian-installer none \
  --archive-areas "main contrib non-free-firmware" \
  --security false \
  --iso-application "Crabby Linux (prototype)" \
  --iso-publisher "CrabbyFiles; https://crabbyfiles.com" \
  --iso-volume "CRABBY_LIVE" \
  --bootappend-live "boot=live components hostname=crabby username=crabby"
lb build
ls -lh ./*.iso
sha256sum ./*.iso

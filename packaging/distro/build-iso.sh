#!/bin/sh
# Build the Crabby Linux prototype live ISO (Debian + live-build).
# Requires: live-build, xorriso, squashfs-tools, debootstrap; root (lb build).
# Usage: packaging/distro/build-iso.sh [workdir]
# Env: SKIP_CARGO=1 reuses target/release binaries (CI builds them first,
#      outside the Debian container); every suite binary must exist.
# The full Crabby suite (suite-apps.tsv) is built, installed to
# /usr/local/bin, and registered with generated .desktop entries so the
# Crabby Shell launcher discovers all of it. Default apps come from the
# checked-in skel mimeapps.list, also installed system-wide.
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="${1:-$ROOT/target/distro-build}"
PROFILE="$ROOT/packaging/distro/live-build"
MANIFEST="$ROOT/packaging/distro/suite-apps.tsv"

command -v lb >/dev/null || { echo "live-build not installed (apt install live-build xorriso squashfs-tools)"; exit 1; }
[ -f "$MANIFEST" ] || { echo "missing $MANIFEST"; exit 1; }

# Package list for cargo, binary list for staging: from the manifest.
PKGS=""
while IFS="|" read -r pkg bin _rest; do
  case "$pkg" in ''|'#'*) continue ;; esac
  case " $PKGS " in *" -p $pkg "*) ;; *) PKGS="$PKGS -p $pkg" ;; esac
done < "$MANIFEST"

if [ "${SKIP_CARGO:-}" != "1" ]; then
  echo "== building Crabby suite (release):$PKGS =="
  # shellcheck disable=SC2086
  (cd "$ROOT" && cargo build --release $PKGS)
fi

echo "== staging profile in $WORK =="
mkdir -p "$WORK"
cp -r "$PROFILE/config" "$WORK/"
INC="$WORK/config/includes.chroot"
if ! sh "$ROOT/packaging/distro/stage-suite.sh" "$ROOT/target/release" "$INC"; then
  echo "build them first (cargo build --release$PKGS) or unset SKIP_CARGO" >&2
  exit 1
fi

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
  --iso-application "Crabby Linux (prototype, based on Debian)" \
  --iso-publisher "CrabbyFiles; https://crabbyfiles.com" \
  --iso-volume "CRABBY_LIVE" \
  --bootappend-live "boot=live components hostname=crabby username=crabby"
lb build
ls -lh ./*.iso
sha256sum ./*.iso

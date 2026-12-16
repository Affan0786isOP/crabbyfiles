#!/bin/sh
# Build the Crabby Linux prototype live ISO (Debian + live-build).
# Requires: live-build, xorriso, squashfs-tools, debootstrap; root (lb build).
# Usage: packaging/distro/build-iso.sh [workdir]
# Env: SKIP_CARGO=1 reuses target/release binaries (CI builds them first,
#      outside the Debian container); every suite binary must exist.
# The full Crabby suite (packaging/suite-apps.tsv, the single
# catalog every installer reads) is built, installed to
# /usr/local/bin, and registered with generated .desktop entries so the
# Crabby Shell launcher discovers all of it. Default apps come from the
# checked-in skel mimeapps.list, also installed system-wide.
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="${1:-$ROOT/target/distro-build}"
PROFILE="$ROOT/packaging/distro/live-build"
MANIFEST="$ROOT/packaging/suite-apps.tsv"

command -v lb >/dev/null || { echo "live-build not installed (apt install live-build xorriso squashfs-tools)"; exit 1; }
[ -f "$MANIFEST" ] || { echo "missing $MANIFEST"; exit 1; }

# Package list for cargo, binary list for staging: from the
# catalog's package column (crabby-agent builds both the
# crabby-agent and crabby-agent-mcp binaries; dedupe packages).
PKGS=""
while IFS="$(printf '\037')" read -r id bin _display _group _cats \
    _comment _nodisplay _generic _mime _keywords _args pkg _terminal; do
  case "$id" in ''|'#'*|id) continue ;; esac
  case " $PKGS " in *" -p $pkg "*) ;; *) PKGS="$PKGS -p $pkg" ;; esac
done <<EOF
$(tr '\t' '\037' < "$MANIFEST")
EOF

if [ "${SKIP_CARGO:-}" != "1" ]; then
  echo "== building Crabby suite (release):$PKGS =="
  # shellcheck disable=SC2086
  (cd "$ROOT" && cargo build --release $PKGS)
fi

echo "== staging profile in $WORK =="
mkdir -p "$WORK"
cp -r "$PROFILE/config" "$WORK/"
INC="$WORK/config/includes.chroot"
mkdir -p "$INC/usr/local/bin" "$INC/usr/share/applications" \
         "$INC/usr/share/icons/hicolor/256x256/apps" \
         "$INC/etc/skel/.config"

MISSING=""
# \037 separator: tab is IFS whitespace and would collapse the
# catalog's empty MimeType/ExecArgs fields.
while IFS="$(printf '\037')" read -r id bin name group cats comment \
    nodisplay generic mime keywords args _pkg terminal; do
  case "$id" in ''|'#'*|id) continue ;; esac
  # In the ISO crabby-shell is the session, not a launchable app,
  # so it is hidden here even though user installs show it.
  [ "$bin" = crabby-shell ] && nodisplay=true
  if [ ! -x "$ROOT/target/release/$bin" ]; then
    MISSING="$MISSING $bin"
    continue
  fi
  install -m755 "$ROOT/target/release/$bin" "$INC/usr/local/bin/$bin"
  # Generated desktop entry: launcher registration for the whole suite.
  {
    echo "[Desktop Entry]"
    echo "Type=Application"
    echo "Version=1.0"
    echo "Name=$name"
    echo "GenericName=$generic"
    echo "Comment=$comment"
    if [ -n "$args" ]; then echo "Exec=$bin $args"; else echo "Exec=$bin"; fi
    echo "Icon=crabbyfiles"
    echo "Terminal=$terminal"
    echo "Categories=$cats"
    [ -n "$mime" ] && echo "MimeType=$mime"
    [ -n "$keywords" ] && echo "Keywords=crabby;$keywords"
    echo "StartupNotify=true"
    echo "StartupWMClass=$bin"
    [ "$nodisplay" = "true" ] && echo "NoDisplay=true"
  } > "$INC/usr/share/applications/$bin.desktop"
  chmod 644 "$INC/usr/share/applications/$bin.desktop"
done < "$MANIFEST"
if [ -n "$MISSING" ]; then
  echo "missing suite binaries in target/release:$MISSING" >&2
  echo "build them first (cargo build --release$PKGS) or unset SKIP_CARGO" >&2
  exit 1
fi

install -m644 "$ROOT/assets/icons/crabbyfiles-256.png" \
        "$INC/usr/share/icons/hicolor/256x256/apps/crabbyfiles.png"
# Default applications: checked-in skel mimeapps.list is the source;
# mirror it system-wide so defaults hold for any user, not just skel.
install -m644 "$INC/etc/skel/.config/mimeapps.list" \
        "$INC/usr/share/applications/mimeapps.list"
chmod 755 "$INC/usr/local/bin/crabby-first-boot" \
          "$INC/etc/skel/.config/openbox/autostart"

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

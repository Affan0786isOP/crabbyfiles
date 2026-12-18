#!/bin/sh
# Stage the Crabby suite into a live-build includes.chroot tree:
# install every catalog binary to usr/local/bin and generate its
# .desktop entry in usr/share/applications, install the shared icon,
# and mirror the skel mimeapps.list system-wide.
# Usage: stage-suite.sh <release-bin-dir> <includes.chroot-dir>
# Used by build-iso.sh (real binaries) and validate-distro.sh
# (stub binaries, dry-run staging test) so both stage identically.
# The catalog is packaging/suite-apps.tsv, the single list every
# installer reads (40 binaries, incl. the headless crabby-agent /
# crabby-agent-mcp NoDisplay/Terminal rows). There is no
# distro-local manifest.
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
MANIFEST="$ROOT/packaging/suite-apps.tsv"
BIN_DIR="${1:?usage: stage-suite.sh <release-bin-dir> <includes.chroot-dir>}"
INC="${2:?usage: stage-suite.sh <release-bin-dir> <includes.chroot-dir>}"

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
  if [ ! -x "$BIN_DIR/$bin" ]; then
    MISSING="$MISSING $bin"
    continue
  fi
  install -m755 "$BIN_DIR/$bin" "$INC/usr/local/bin/$bin"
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
done <<EOF
$(tr '\t' '\037' < "$MANIFEST")
EOF
if [ -n "$MISSING" ]; then
  echo "missing suite binaries in $BIN_DIR:$MISSING" >&2
  exit 1
fi

install -m644 "$ROOT/assets/icons/crabbyfiles-256.png" \
        "$INC/usr/share/icons/hicolor/256x256/apps/crabbyfiles.png"
# Default applications: checked-in skel mimeapps.list is the source;
# mirror it system-wide so defaults hold for any user, not just skel.
install -m644 "$INC/etc/skel/.config/mimeapps.list" \
        "$INC/usr/share/applications/mimeapps.list"
[ -f "$INC/usr/local/bin/crabby-first-boot" ] && \
  chmod 755 "$INC/usr/local/bin/crabby-first-boot"
[ -f "$INC/usr/local/bin/crabby-persistence-setup" ] && \
  chmod 755 "$INC/usr/local/bin/crabby-persistence-setup"
[ -f "$INC/usr/local/bin/crabby-update-check" ] && \
  chmod 755 "$INC/usr/local/bin/crabby-update-check"
[ -f "$INC/etc/skel/.config/openbox/autostart" ] && \
  chmod 755 "$INC/etc/skel/.config/openbox/autostart"
exit 0

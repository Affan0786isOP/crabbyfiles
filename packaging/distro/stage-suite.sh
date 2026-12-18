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
if [ $# -ne 2 ]; then
  echo "usage: stage-suite.sh <release-bin-dir> <includes.chroot-dir>" >&2; exit 2
fi
BIN_DIR="$1"
INC="$2"
[ -d "$BIN_DIR" ] || { echo "FAIL: release bin dir not found: $BIN_DIR" >&2; exit 1; }
# The includes dir receives usr/local/bin, usr/share, etc/skel
# trees. An empty value would resolve those to the live system's
# /usr and /etc; a system dir (or child) would stage straight
# into the host. Refuse before any mkdir. Dot components are
# refused rather than canonicalized so the staged tree is always
# exactly where the caller spelled it.
case "$INC" in
  ''|-*|.|..|*/.|*/..|./*|../*|*/./*|*/../*|*//*)
    echo "FAIL: unsafe includes.chroot dir: '$INC'" >&2; exit 2 ;;
esac
INC_TRIM=${INC%/}
case "$INC_TRIM" in
  ''|/|/usr|/usr/*|/etc|/etc/*|/bin|/bin/*|/sbin|/sbin/*|\
  /lib|/lib/*|/lib64|/lib64/*|/var|/var/*|/opt|/opt/*|/home|/root|/root/*|/boot|/boot/*)
    echo "FAIL: refusing to stage into system dir: '$INC'" >&2; exit 2 ;;
esac
# The spelled-path guard above is defeated by symlinks: a linked
# includes dir, or a linked component inside it (usr -> /usr),
# stages straight through the link into the target. Refuse any
# symlinked component of the tree this script creates or writes,
# before mkdir. (Unrelated links elsewhere in the tree, e.g. the
# systemd wants symlink, are not touched and stay allowed.)
check_no_symlink() { # path
  if [ -L "$1" ]; then
    echo "FAIL: refusing to stage through symlink: '$1'" >&2; exit 2
  fi
}
# The same applies to the spelled parents of both arguments:
# staging into /tmp/link/includes where link is a symlink writes
# into the link target, and a symlinked release dir ships whatever
# binaries the target holds under the catalog names. Walk every
# spelled component of each path and refuse a linked one.
check_path_components() { # path
  _rest=${1%/}
  case "$_rest" in
    /*) _acc="" ;;
    *) _acc="." ;;
  esac
  while [ -n "$_rest" ]; do
    case "$_rest" in
      */*) _comp=${_rest%%/*}; _rest=${_rest#*/} ;;
      *) _comp=$_rest; _rest="" ;;
    esac
    case "$_comp" in ''|.) continue ;; esac
    if [ "$_acc" = "." ]; then _acc=$_comp; else _acc="$_acc/$_comp"; fi
    check_no_symlink "$_acc"
  done
}
check_path_components "$INC"
check_path_components "$BIN_DIR"
for comp in "" usr usr/local usr/local/bin usr/share \
            usr/share/applications usr/share/icons \
            usr/share/icons/hicolor \
            usr/share/icons/hicolor/256x256 \
            usr/share/icons/hicolor/256x256/apps \
            usr/share/icons/hicolor/scalable \
            usr/share/icons/hicolor/scalable/apps \
            etc etc/skel etc/skel/.config etc/skel/.config/openbox; do
  check_no_symlink "$INC${comp:+/$comp}"
done
icon_asset_for() { # binary -> suite SVG basename (no ext), or empty
  # Same mapping as packaging/linux/install.sh: per-app icons live
  # in assets/icons/suite/, a few asset names differ from the
  # binary/desktop Icon name they serve.
  case "$1" in
    crabby-devmgr) asset=crabby-device-manager ;;
    crabby-diskmgr) asset=crabby-disk-management ;;
    crabby-eventviewer) asset=crabby-event-viewer ;;
    crabby-wm) asset=crabby-window-management ;;
    *) asset="$1" ;;
  esac
  [ -f "$ROOT/assets/icons/suite/$asset.svg" ] && echo "$asset"
  return 0
}

# Preflight every catalog binary before staging anything, so a
# missing or linked binary never leaves a partial suite behind.
# A symlinked release binary would be copied by content: whatever
# it points at would ship in the ISO under the catalog name. The
# same holds for icon sources: a linked suite SVG or shared PNG
# would ship outside content under the catalog icon name.
check_no_symlink "$ROOT/assets/icons/crabbyfiles-256.png"
MISSING=""
while IFS="$(printf '\037')" read -r id bin _rest; do
  case "$id" in ''|'#'*|id) continue ;; esac
  if [ -L "$BIN_DIR/$bin" ] || [ ! -f "$BIN_DIR/$bin" ] \
     || [ ! -x "$BIN_DIR/$bin" ]; then
    MISSING="$MISSING $bin"
  fi
  icon_asset="$(icon_asset_for "$bin")"
  if [ -n "$icon_asset" ]; then
    check_no_symlink "$ROOT/assets/icons/suite/$icon_asset.svg"
  fi
done <<EOF
$(tr '\t' '\037' < "$MANIFEST")
EOF
if [ -n "$MISSING" ]; then
  echo "missing suite binaries in $BIN_DIR:$MISSING" >&2
  exit 1
fi

mkdir -p "$INC/usr/local/bin" "$INC/usr/share/applications" \
         "$INC/usr/share/icons/hicolor/256x256/apps" \
         "$INC/usr/share/icons/hicolor/scalable/apps" \
         "$INC/etc/skel/.config"

# \037 separator: tab is IFS whitespace and would collapse the
# catalog's empty MimeType/ExecArgs fields.
while IFS="$(printf '\037')" read -r id bin name group cats comment \
    nodisplay generic mime keywords args _pkg terminal; do
  case "$id" in ''|'#'*|id) continue ;; esac
  # In the ISO crabby-shell is the session, not a launchable app,
  # so it is hidden here even though user installs show it.
  [ "$bin" = crabby-shell ] && nodisplay=true
  # A pre-existing symlinked destination must never be written
  # through (the desktop entry redirect truncates its target).
  check_no_symlink "$INC/usr/local/bin/$bin"
  check_no_symlink "$INC/usr/share/applications/$bin.desktop"
  check_no_symlink "$INC/usr/share/icons/hicolor/scalable/apps/$bin.svg"
  install -m755 "$BIN_DIR/$bin" "$INC/usr/local/bin/$bin"
  # Per-app icon when a suite SVG exists, installed under the
  # binary name the desktop entry uses; otherwise the shared icon.
  icon_asset="$(icon_asset_for "$bin")"
  icon_name=crabbyfiles
  if [ -n "$icon_asset" ]; then
    install -m644 "$ROOT/assets/icons/suite/$icon_asset.svg" \
      "$INC/usr/share/icons/hicolor/scalable/apps/$bin.svg"
    icon_name="$bin"
  fi
  # Generated desktop entry: launcher registration for the whole suite.
  {
    echo "[Desktop Entry]"
    echo "Type=Application"
    echo "Version=1.0"
    echo "Name=$name"
    echo "GenericName=$generic"
    echo "Comment=$comment"
    if [ -n "$args" ]; then echo "Exec=$bin $args"; else echo "Exec=$bin"; fi
    echo "Icon=$icon_name"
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

check_no_symlink "$INC/usr/share/icons/hicolor/256x256/apps/crabbyfiles.png"
install -m644 "$ROOT/assets/icons/crabbyfiles-256.png" \
        "$INC/usr/share/icons/hicolor/256x256/apps/crabbyfiles.png"
# Default applications: checked-in skel mimeapps.list is the source;
# mirror it system-wide so defaults hold for any user, not just skel.
# A symlinked source would copy an outside file into the ISO.
check_no_symlink "$INC/etc/skel/.config/mimeapps.list"
check_no_symlink "$INC/usr/share/applications/mimeapps.list"
install -m644 "$INC/etc/skel/.config/mimeapps.list" \
        "$INC/usr/share/applications/mimeapps.list"
# chmod follows symlinks, and a linked helper would ship in the
# ISO pointing outside the tree: refuse, never chmod through.
for helper in crabby-first-boot crabby-persistence-setup \
              crabby-update-check; do
  check_no_symlink "$INC/usr/local/bin/$helper"
  [ -f "$INC/usr/local/bin/$helper" ] && \
    chmod 755 "$INC/usr/local/bin/$helper"
done
check_no_symlink "$INC/etc/skel/.config/openbox/autostart"
[ -f "$INC/etc/skel/.config/openbox/autostart" ] && \
  chmod 755 "$INC/etc/skel/.config/openbox/autostart"
exit 0

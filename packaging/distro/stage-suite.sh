#!/bin/sh
# Stage the Crabby suite into a live-build includes.chroot tree:
# install every catalog binary to usr/local/bin and generate its
# .desktop entry in usr/share/applications, install the shared icon,
# mirror the skel mimeapps.list system-wide, and write the suite
# manifest (usr/share/crabby/suite-manifest: one exec|file line per
# binary, desktop entry, helper, polkit policy and shipped wrapper)
# that crabby-boot-smoke verifies in-guest.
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
# The includes dir's own ancestors must not be symlinks either:
# INC=link/includes.chroot stages through link/ even though the
# final component is a plain directory.
case "$INC" in
  /*) _acc="" ;;
  *) _acc="." ;;
esac
_rest=$INC
while [ -n "$_rest" ]; do
  case "$_rest" in
    */*) _comp=${_rest%%/*}; _rest=${_rest#*/} ;;
    *) _comp=$_rest; _rest="" ;;
  esac
  [ -n "$_comp" ] || continue
  _acc="$_acc/$_comp"
  check_no_symlink "$_acc"
done
for comp in "" usr usr/local usr/local/bin usr/share \
            usr/share/applications usr/share/icons \
            usr/share/icons/hicolor \
            usr/share/icons/hicolor/256x256 \
            usr/share/icons/hicolor/256x256/apps \
            usr/share/icons/hicolor/scalable \
            usr/share/icons/hicolor/scalable/apps usr/share/crabby \
            etc etc/skel etc/skel/.config etc/skel/.config/openbox \
            etc/xdg etc/xdg/openbox; do
  check_no_symlink "$INC${comp:+/$comp}"
done
# Bounded regular-file read: a fifo catalog would hang the
# staging forever and a huge one would load whole (twice, once
# per loop below). Oversize refuses whole, never a truncated
# prefix that could silently drop catalog rows. Same shape as
# the other packaging scripts' catalog loads.
bounded_read() { # path cap -> stdout; rc1 unusable/oversize
  # Refuse symlinks/non-regular, then read cap+1 bytes: a file
  # that grows (or lies about its size) after a wc check must
  # refuse whole, never truncate silently into a partial catalog.
  [ -f "$1" ] && [ ! -L "$1" ] || return 1
  _size=$(wc -c < "$1" 2>/dev/null | tr -d ' \t')
  case "$_size" in ''|*[!0-9]*) return 1 ;; esac
  [ "$_size" -le "$2" ] || return 1
  _data=$(head -c "$(($2 + 1))" "$1" 2>/dev/null) || return 1
  [ "${#_data}" -le "$2" ] || return 1
  printf '%s' "$_data"
}
CATALOG_TEXT=$(bounded_read "$MANIFEST" 262144) || {
  echo "FAIL: cannot read catalog '$MANIFEST' (missing, not a regular file, or over 262144 bytes)" >&2
  exit 1
}
# The shared icon and the skel mimeapps.list are install-copied
# after the suite loop: a fifo/missing source there would hang
# or fail with a partial suite already staged. Preflight both
# as regular files before staging anything. (A symlinked
# mimeapps source is refused below as before; symlink-to-regular
# shared icon is still followed, as before.)
[ -f "$ROOT/assets/icons/crabbyfiles-256.png" ] || {
  echo "FAIL: shared icon is not a regular file: $ROOT/assets/icons/crabbyfiles-256.png" >&2
  exit 1
}
check_no_symlink "$INC/etc/skel/.config/mimeapps.list"
[ -f "$INC/etc/skel/.config/mimeapps.list" ] || {
  echo "FAIL: skel mimeapps.list is not a regular file: $INC/etc/skel/.config/mimeapps.list" >&2
  exit 1
}
# Preflight every catalog binary before staging anything, so a
# missing or linked binary never leaves a partial suite behind.
# A symlinked release binary would be copied by content: whatever
# it points at would ship in the ISO under the catalog name.
MISSING=""
ROWS=0
while IFS="$(printf '\037')" read -r id bin _rest; do
  case "$id" in ''|'#'*|id) continue ;; esac
  ROWS=$((ROWS + 1))
  # Binary names become paths under BIN_DIR and INC and Exec=
  # lines: a traversal/flag-shaped name must never stage.
  case "$bin" in
    ''|*[!A-Za-z0-9_-]*|-*)
      echo "FAIL: catalog binary field is not a plain slug: $bin" >&2; exit 1 ;;
  esac
  if [ -L "$BIN_DIR/$bin" ] || [ ! -f "$BIN_DIR/$bin" ] \
     || [ ! -x "$BIN_DIR/$bin" ]; then
    MISSING="$MISSING $bin"
  fi
done <<EOF
$(printf '%s\n' "$CATALOG_TEXT" | tr '\t' '\037')
EOF
# The privileged installer helper is not a catalog app (no
# desktop entry; invoked via polkit), but the live image must
# ship it beside the installer, with the same preflight: a
# missing or linked helper never leaves a partial suite behind.
if [ -L "$BIN_DIR/crabby-installer-helper" ] \
   || [ ! -f "$BIN_DIR/crabby-installer-helper" ] \
   || [ ! -x "$BIN_DIR/crabby-installer-helper" ]; then
  MISSING="$MISSING crabby-installer-helper"
fi
if [ "$ROWS" -eq 0 ]; then
  echo "FAIL: catalog '$MANIFEST' has no app rows" >&2
  exit 1
fi
if [ -n "$MISSING" ]; then
  echo "missing suite binaries in $BIN_DIR:$MISSING" >&2
  exit 1
fi

mkdir -p "$INC/usr/local/bin" "$INC/usr/share/applications" \
         "$INC/usr/share/icons/hicolor/256x256/apps" \
         "$INC/usr/share/icons/hicolor/scalable/apps" \
         "$INC/usr/share/crabby" \
         "$INC/etc/skel/.config"
# Suite manifest accumulates one line per staged payload file;
# written at the end (never through a symlink) for boot-smoke.
MANIFEST_LINES=""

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

# \037 separator: tab is IFS whitespace and would collapse the
# catalog's empty MimeType/ExecArgs fields.
while IFS="$(printf '\037')" read -r id bin name group cats comment \
    nodisplay generic mime keywords args _pkg terminal; do
  case "$id" in ''|'#'*|id) continue ;; esac
  # In the ISO crabby-shell is the session, not a launchable app,
  # so it is hidden here even though user installs show it.
  [ "$bin" = crabby-shell ] && nodisplay=true
  case "$args" in ''|%F|%U) ;; *)
    echo "FAIL: catalog Exec args not allowlisted for $bin: $args" >&2; exit 1 ;;
  esac
  case "$terminal" in true|false) ;; *)
    echo "FAIL: catalog Terminal not boolean for $bin: $terminal" >&2; exit 1 ;;
  esac
  case "$nodisplay" in true|false) ;; *)
    echo "FAIL: catalog NoDisplay not boolean for $bin: $nodisplay" >&2; exit 1 ;;
  esac
  # A pre-existing symlinked destination must never be written
  # through (the desktop entry redirect truncates its target).
  check_no_symlink "$INC/usr/local/bin/$bin"
  check_no_symlink "$INC/usr/share/applications/$bin.desktop"
  check_no_symlink "$INC/usr/share/icons/hicolor/scalable/apps/$bin.svg"
  install -m755 "$BIN_DIR/$bin" "$INC/usr/local/bin/$bin"
  MANIFEST_LINES="$MANIFEST_LINES
exec usr/local/bin/$bin
file usr/share/applications/$bin.desktop"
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
$(printf '%s\n' "$CATALOG_TEXT" | tr '\t' '\037')
EOF

check_no_symlink "$INC/usr/local/bin/crabby-installer-helper"
install -m755 "$BIN_DIR/crabby-installer-helper" \
        "$INC/usr/local/bin/crabby-installer-helper"
MANIFEST_LINES="$MANIFEST_LINES
exec usr/local/bin/crabby-installer-helper"
# Polkit policy + xsessions entry ship in the profile (not staged
# here); list them when present so boot-smoke verifies them too.
for payload in \
  "file usr/share/polkit-1/actions/org.crabbyfiles.installer.policy" \
  "file usr/share/xsessions/crabby.desktop" \
  "file usr/share/applications/crabby-installer-live.desktop"; do
  _rel=${payload#file }
  if [ -f "$INC/$_rel" ] && [ ! -L "$INC/$_rel" ]; then
    MANIFEST_LINES="$MANIFEST_LINES
$payload"
  else
    echo "FAIL: profile payload missing or symlinked: $_rel" >&2; exit 1
  fi
done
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
# chmod follows symlinks, and a linked wrapper would ship in the
# ISO pointing outside the tree: refuse, never chmod through.
# ALL shipped wrappers get exec bits here (profile copies do not
# reliably preserve them), and each present wrapper joins the
# suite manifest so boot-smoke verifies it in-guest.
for helper in crabby-boot-smoke crabby-first-boot \
              crabby-persistence-setup crabby-recovery-status \
              crabby-snapshot-setup crabby-update \
              crabby-update-check; do
  check_no_symlink "$INC/usr/local/bin/$helper"
  if [ -f "$INC/usr/local/bin/$helper" ]; then
    chmod 755 "$INC/usr/local/bin/$helper"
    MANIFEST_LINES="$MANIFEST_LINES
exec usr/local/bin/$helper"
  else
    echo "FAIL: shipped wrapper missing: $helper" >&2; exit 1
  fi
done
for autostart in etc/skel/.config/openbox/autostart \
                 etc/xdg/openbox/autostart; do
  check_no_symlink "$INC/$autostart"
  [ -f "$INC/$autostart" ] && chmod 755 "$INC/$autostart"
done
# Write the manifest last, never through a symlink, mode 644.
check_no_symlink "$INC/usr/share/crabby/suite-manifest"
printf '%s\n' "# crabby suite manifest v1 (stage-suite.sh; verified by crabby-boot-smoke)$MANIFEST_LINES" \
  > "$INC/usr/share/crabby/suite-manifest"
chmod 644 "$INC/usr/share/crabby/suite-manifest"
exit 0

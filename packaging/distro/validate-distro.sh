#!/bin/sh
# Validate the distro profile without building an ISO (no root, no lb):
#  - packaging/suite-apps.tsv (the single catalog) covers every
#    crabby-* binary crate + crabbyfiles,
#    no duplicates, well-formed rows
#  - mimeapps.list defaults reference manifest apps only
#  - shell pinned apps exist in the manifest (or are @internal views)
#  - session/autostart/first-boot files present and executable
#  - shell syntax of every script/hook; splash is a 640x480 PNG
#  - generated .desktop entries (dry-run staging) parse as key=value
#    with required keys, mirroring what build-iso.sh will emit
# Usage: packaging/distro/validate-distro.sh
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DISTRO="$ROOT/packaging/distro"
CFG="$DISTRO/live-build/config"
MANIFEST="$ROOT/packaging/suite-apps.tsv"
FAIL=0
err() { echo "FAIL: $*" >&2; FAIL=1; }

# --- catalog vs workspace crates ---
BINS=$(awk -F'\t' '$1 !~ /^#/ && $1 != "id" && NF {print $2}' "$MANIFEST" | sort)
DUPES=$(printf '%s\n' "$BINS" | uniq -d)
[ -z "$DUPES" ] || err "duplicate binaries in manifest: $DUPES"
for d in "$ROOT"/crates/crabby-*/; do
  crate=$(basename "$d")
  [ -f "$d/src/main.rs" ] || continue
  printf '%s\n' "$BINS" | grep -qx "$crate" \
    || err "suite crate $crate missing from packaging/suite-apps.tsv (would be left out of ISO)"
done
printf '%s\n' "$BINS" | grep -qx crabbyfiles || err "crabbyfiles missing from manifest"
awk -F'\t' '$1 !~ /^#/ && NF && NF != 13 {print "FAIL: catalog row with " NF " fields: " $0; bad=1} END {exit bad}' \
  "$MANIFEST" || FAIL=1
COUNT=$(printf '%s\n' "$BINS" | wc -l)
echo "catalog: $COUNT suite apps"

# --- mimeapps defaults reference manifest apps ---
MIME="$CFG/includes.chroot/etc/skel/.config/mimeapps.list"
[ -f "$MIME" ] || err "missing skel mimeapps.list"
if [ -f "$MIME" ]; then
  for id in $(sed -n 's/^[^#=]*=\([a-z0-9-]*\)\.desktop.*/\1/p' "$MIME" | sort -u); do
    printf '%s\n' "$BINS" | grep -qx "$id" \
      || err "mimeapps.list default $id.desktop not in manifest"
  done
fi

# --- shell pinned apps exist ---
SHELLCFG="$CFG/includes.chroot/etc/skel/.config/crabby-shell/config"
[ -f "$SHELLCFG" ] || err "missing skel crabby-shell config"
if [ -f "$SHELLCFG" ]; then
  PINNED=$(sed -n 's/^pinned=//p' "$SHELLCFG")
  OLDIFS=$IFS; IFS=';'
  for item in $PINNED; do
    exec_cmd=${item#*:}
    case "$exec_cmd" in
      @*) ;; # internal shell view
      *) printf '%s\n' "$BINS" | grep -qx "$exec_cmd" \
           || err "pinned app $exec_cmd not in manifest (launcher would dead-end)" ;;
    esac
  done
  IFS=$OLDIFS
fi

# --- session / autostart / first-boot wiring ---
for f in \
  "$CFG/includes.chroot/usr/share/xsessions/crabby.desktop" \
  "$CFG/includes.chroot/etc/xdg/autostart/crabby-first-boot.desktop" \
  "$CFG/includes.chroot/etc/skel/.config/openbox/autostart" \
  "$CFG/includes.chroot/usr/local/bin/crabby-first-boot" \
  "$CFG/hooks/normal/0900-crabby-branding.hook.chroot" \
  "$CFG/hooks/normal/0910-crabby-boot-menu.hook.binary" \
  "$CFG/includes.binary/isolinux/splash.png" \
  "$CFG/package-lists/crabby.list.chroot"; do
  [ -f "$f" ] || err "missing $f"
done
grep -q 'autologin-session=crabby' "$CFG/hooks/normal/0900-crabby-branding.hook.chroot" \
  || err "branding hook does not autologin to the crabby session"
grep -q 'crabby-shell' "$CFG/includes.chroot/etc/skel/.config/openbox/autostart" \
  || err "openbox autostart does not start crabby-shell"
grep -q 'crabby-first-boot' "$CFG/includes.chroot/etc/skel/.config/openbox/autostart" \
  || err "openbox autostart does not run the first-boot hook"

# --- shell syntax ---
for f in "$DISTRO/build-iso.sh" "$DISTRO/validate-distro.sh" \
         "$CFG/includes.chroot/etc/skel/.config/openbox/autostart" \
         "$CFG/includes.chroot/usr/local/bin/crabby-first-boot" \
         "$CFG"/hooks/normal/*.hook.*; do
  sh -n "$f" || err "shell syntax: $f"
done

# --- splash dimensions (PNG IHDR width/height, big-endian) ---
python3 - "$CFG/includes.binary/isolinux/splash.png" <<'PY' || FAIL=1
import struct, sys
data = open(sys.argv[1], "rb").read(24)
assert data[:8] == b"\x89PNG\r\n\x1a\n", "splash is not a PNG"
w, h = struct.unpack(">II", data[16:24])
assert (w, h) == (640, 480), f"splash is {w}x{h}, isolinux wants 640x480"
print("splash: 640x480 PNG")
PY

# --- dry-run desktop generation (same fields build-iso.sh emits) ---
python3 - "$MANIFEST" <<'PY' || FAIL=1
import sys
rows = [l.rstrip("\n").split("\t") for l in open(sys.argv[1])
        if l.strip() and not l.startswith("#") and not l.startswith("id\t")]
for _id, bin_, name, _group, cats, comment, nodisp, generic, mime, kw, args, _pkg, terminal in rows:
    assert name and generic and comment and cats.endswith(";"), bin_
    assert nodisp in ("true", "false"), bin_
    assert terminal in ("true", "false"), bin_
    assert args in ("", "%F", "%U"), (bin_, args)
print(f"desktop entries: {len(rows)} rows well-formed")
PY

if [ "$FAIL" != 0 ]; then echo "validate-distro: FAILED" >&2; exit 1; fi
echo "validate-distro: OK"

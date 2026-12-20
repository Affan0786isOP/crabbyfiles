#!/bin/sh
# Build the Crabby Linux prototype live ISO (Debian + live-build).
# Requires: live-build, xorriso, squashfs-tools, debootstrap; root (lb build).
# Usage: packaging/distro/build-iso.sh [workdir]
# Env: SKIP_CARGO=1 reuses target/release binaries (CI builds them first,
#      outside the Debian container); every suite binary must exist.
# The full Crabby suite (packaging/suite-apps.tsv, the single
# catalog every installer reads: 40 binaries incl. crabby-agent
# and crabby-agent-mcp) is built, installed to /usr/local/bin by
# stage-suite.sh, and registered with generated .desktop entries
# so the Crabby Shell launcher discovers all of it. Default apps
# come from the checked-in skel mimeapps.list, also installed
# system-wide. Prototype live ISO only: installer is dry-run
# only (docs/DISTRO_INSTALLER.md), persistence setup refused.
set -eu
[ $# -le 1 ] || { echo "usage: $0 [workdir]" >&2; exit 2; }
case "${SKIP_CARGO:-}" in
  ''|0|1) ;;
  *) echo "SKIP_CARGO must be unset, 0, or 1 (got: $SKIP_CARGO)" >&2; exit 2 ;;
esac
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="${1:-$ROOT/target/distro-build}"
# The workdir gets mkdir -p, a profile copy, and `lb build` run
# inside it (as root in CI): never a system directory, and never
# reached through a spelling or a symlink that hides where the
# writes actually land. Doubled slashes and dot components are
# refused outright (//etc/... spelled past the check below);
# relative workdirs are absolutized before the checks so they
# are judged by where they resolve, not how they were typed.
case "$WORK" in
  *//*|.|..|./*|../*|*/.|*/..|*/./*|*/../*)
    echo "refusing workdir with doubled-slash/dot components: $WORK" >&2; exit 2 ;;
esac
case "$WORK" in
  /*) ;;
  *) WORK="$PWD/$WORK" ;;
esac
case "$WORK" in
  /|/bin|/bin/*|/boot|/boot/*|/dev|/dev/*|/etc|/etc/*|/lib|/lib/*|\
  /lib64|/lib64/*|/proc|/proc/*|/root|/root/*|/sbin|/sbin/*|\
  /sys|/sys/*|/usr|/usr/*|/var|/var/*)
    echo "refusing system directory as build workdir: $WORK" >&2; exit 2 ;;
esac
# No existing component of the workdir path may be a symlink:
# mkdir -p/cp/lb would follow it and write into its target.
# The profile copy target ($WORK/config) is checked too, since
# cp -r merges through a symlinked destination directory.
_p=""
_rest=${WORK#/}
while [ -n "$_rest" ]; do
  case "$_rest" in
    */*) _comp=${_rest%%/*}; _rest=${_rest#*/} ;;
    *) _comp=$_rest; _rest="" ;;
  esac
  [ -n "$_comp" ] || continue
  _p="$_p/$_comp"
  if [ -L "$_p" ]; then
    echo "refusing symlinked workdir component: $_p" >&2; exit 2
  fi
done
if [ -L "$WORK/config" ]; then
  echo "refusing symlinked profile destination: $WORK/config" >&2; exit 2
fi
if [ -e "$WORK" ] && [ ! -d "$WORK" ]; then
  echo "build workdir exists and is not a directory: $WORK" >&2; exit 2
fi
PROFILE="$ROOT/packaging/distro/live-build"
MANIFEST="$ROOT/packaging/suite-apps.tsv"

# Bounded regular-file catalog load, before the lb check and
# before anything is built or staged: a fifo catalog would hang
# the ISO build forever and a huge one would load whole.
# Oversize refuses whole, never a truncated prefix that could
# silently drop packages from the build. Same shape as the
# other packaging scripts' catalog loads.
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
  echo "cannot read catalog '$MANIFEST' (missing, not a regular file, or over 262144 bytes)" >&2
  exit 1
}

command -v lb >/dev/null || { echo "live-build not installed (apt install live-build xorriso squashfs-tools)"; exit 1; }

# Package list for cargo from the catalog's package column
# (crabby-agent builds both agent binaries; dedupe packages).
PKGS=""
ROWS=0
while IFS="$(printf '\037')" read -r id _bin _display _group _cats \
    _comment _nodisplay _generic _mime _keywords _args pkg _terminal; do
  case "$id" in ''|'#'*|id) continue ;; esac
  ROWS=$((ROWS + 1))
  # $PKGS is word-split into the cargo command line: a catalog
  # package field carrying spaces/flags would inject cargo
  # options (e.g. --config rustc-wrapper). Slugs only.
  case "$pkg" in
    ''|*[!A-Za-z0-9_-]*|-*)
      echo "catalog package field is not a plain slug: $pkg" >&2; exit 1 ;;
  esac
  case "$_bin" in
    ''|*[!A-Za-z0-9_-]*|-*)
      echo "catalog binary field is not a plain slug: $_bin" >&2; exit 1 ;;
  esac
  case " $PKGS " in *" -p $pkg "*) ;; *) PKGS="$PKGS -p $pkg" ;; esac
done <<EOF
$(printf '%s\n' "$CATALOG_TEXT" | tr '\t' '\037')
EOF
if [ "$ROWS" -eq 0 ]; then
  echo "catalog '$MANIFEST' has no app rows" >&2
  exit 1
fi

if [ "${SKIP_CARGO:-}" != "1" ]; then
  echo "== building Crabby suite (release):$PKGS =="
  # shellcheck disable=SC2086
  (cd "$ROOT" && cargo build --release $PKGS)
fi

echo "== staging profile in $WORK =="
mkdir -p "$WORK"
# Fresh-config swap: cp -r into an existing $WORK/config merges,
# so a payload file removed from the profile would keep shipping
# from the stale tree. Stage into a fresh sibling and swap it in
# only once staging succeeds; the old config is then removed
# whole (rm -rf never follows symlinks inside it, and the config
# dir itself was refused above if it is a symlink). A failed
# stage leaves the previous config untouched.
STAGE_DIR="$WORK/.config-staging.$$"
if [ -e "$STAGE_DIR" ] || [ -L "$STAGE_DIR" ]; then
  echo "refusing pre-existing staging dir: $STAGE_DIR" >&2; exit 2
fi
trap 'rm -rf "$STAGE_DIR"' EXIT INT TERM
cp -r "$PROFILE/config" "$STAGE_DIR"
INC="$STAGE_DIR/includes.chroot"
if ! sh "$ROOT/packaging/distro/stage-suite.sh" "$ROOT/target/release" "$INC"; then
  echo "build them first (cargo build --release$PKGS) or unset SKIP_CARGO" >&2
  exit 1
fi
rm -rf "$WORK/config"
mv "$STAGE_DIR" "$WORK/config"
trap - EXIT INT TERM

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
  --security true \
  --iso-application "Crabby Linux (prototype, based on Debian)" \
  --iso-publisher "CrabbyFiles; https://crabbyfiles.com" \
  --iso-volume "CRABBY_LIVE" \
  --bootappend-live "boot=live components hostname=crabby username=crabby"
lb build
ls -lh ./*.iso
sha256sum ./*.iso

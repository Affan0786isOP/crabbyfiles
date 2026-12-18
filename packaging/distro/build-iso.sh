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
PROFILE="$ROOT/packaging/distro/live-build"
MANIFEST="$ROOT/packaging/suite-apps.tsv"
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
  # pwd -P, not $PWD: a stale or logical PWD would judge (and
  # create) the workdir somewhere other than where it resolves.
  *) WORK="$(pwd -P)/$WORK" ;;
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
# cp -r merges into a pre-existing $WORK/config tree: a symlinked
# subcomponent at any path the profile copy descends into or
# overwrites (config/hooks -> /etc/...) would be written through.
# Refuse a symlinked counterpart for every profile dir/regular
# file. The profile's own symlink (systemd wants) is exempt, so
# re-running into the same workdir still works.
if [ -d "$WORK/config" ]; then
  _bad="$(find "$PROFILE/config" \( -type d -o -type f \) -print |
    while IFS= read -r _src; do
      _rel=${_src#"$PROFILE/config"}
      if [ -L "$WORK/config$_rel" ]; then
        echo "$WORK/config$_rel"
      fi
    done)"
  if [ -n "$_bad" ]; then
    echo "refusing symlinked profile merge target: $_bad" >&2; exit 2
  fi
fi
if [ -e "$WORK" ] && [ ! -d "$WORK" ]; then
  echo "build workdir exists and is not a directory: $WORK" >&2; exit 2
fi

command -v lb >/dev/null || { echo "live-build not installed (apt install live-build xorriso squashfs-tools)"; exit 1; }
[ -f "$MANIFEST" ] || { echo "missing $MANIFEST"; exit 1; }

# Package list for cargo from the catalog's package column
# (crabby-agent builds both agent binaries; dedupe packages).
PKGS=""
while IFS="$(printf '\037')" read -r id _bin _display _group _cats \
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
  --security true \
  --iso-application "Crabby Linux (prototype, based on Debian)" \
  --iso-publisher "CrabbyFiles; https://crabbyfiles.com" \
  --iso-volume "CRABBY_LIVE" \
  --bootappend-live "boot=live components hostname=crabby username=crabby"
lb build
ls -lh ./*.iso
sha256sum ./*.iso

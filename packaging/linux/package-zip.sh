#!/bin/sh
# Package the Linux distribution zip: the core `crabbyfiles`
# binary + LICENSE + README.md, and print its SHA-256 line in
# SHA256SUMS.txt format for the GitHub release. This is the
# `crabbyfiles-linux-x86_64.zip` asset in the v0.2.0 release
# notes; the full suite installs from a checkout via
# packaging/linux/install.sh --suite.
#
# Usage:
#   packaging/linux/package-zip.sh [path-to-binary] [arch]
#
# Defaults: target/release/crabbyfiles, arch from `uname -m`
# (x86_64 or aarch64; pass it explicitly when repackaging a CI
# binary built for another arch). Output:
#   dist/crabbyfiles-linux-<arch>.zip
# Unsigned: there is no Linux code-signing step; integrity is
# the release SHA256SUMS.txt.
# Env: CRABBY_ALLOW_STUB_BINARIES=1 (dry-run/tests ONLY) skips
# the ELF magic/e_machine arch gate below; without it a binary
# that is not a 64-bit little-endian ELF for the named arch
# refuses, so a stub or wrong-arch binary cannot ship under
# this arch label.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd -P)
BIN="" ARCH=""
# Strict args: --help mixed with other args, unknown options
# and extra positionals refuse (rc2) before anything is staged.
for arg in "$@"; do
    case "$arg" in
        --help|-h) [ "$#" -eq 1 ] || { echo "error: --help takes no other arguments" >&2; exit 2; }
            sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        --*) echo "error: unknown option $arg (see --help)" >&2; exit 2 ;;
        *) if [ -z "$BIN" ]; then BIN=$arg
           elif [ -z "$ARCH" ]; then ARCH=$arg
           else echo "error: unexpected argument $arg" >&2; exit 2; fi ;;
    esac
done
case "${CRABBY_ALLOW_STUB_BINARIES:-0}" in
    0|1) ;;
    *) echo "error: CRABBY_ALLOW_STUB_BINARIES must be unset, 0, or 1" >&2; exit 2 ;;
esac
ALLOW_STUB="${CRABBY_ALLOW_STUB_BINARIES:-0}"
BIN=${BIN:-"$ROOT/target/release/crabbyfiles"}
ARCH=${ARCH:-$(uname -m)}
case "$ARCH" in
    x86_64|amd64) ARCH=x86_64 ;;
    aarch64|arm64) ARCH=aarch64 ;;
    *) echo "unsupported arch: $ARCH (expected x86_64 or aarch64; pass it explicitly when repackaging a CI binary)" >&2; exit 1 ;;
esac
NAME="crabbyfiles-linux-$ARCH"
DIST="$ROOT/dist"

# The stage dir under dist/ is rm -rf-deleted and rewritten:
# a planted dist/ symlink in a checkout would delete the
# same-named stage dir inside its target. Same output-dir
# guard as the macOS package-zip.sh: no system directories,
# no symlinked components (the macOS /tmp, /var, /etc links
# to private/* excepted, with the resolved path re-checked).
check_system_out() { # $1 = absolute output dir
    case "$1" in
        /|/bin|/bin/*|/boot|/boot/*|/dev|/dev/*|/etc|/etc/*|\
        /home|/lib|/lib/*|/lib64|/lib64/*|/opt|/opt/*|/private|\
        /private/etc|/private/etc/*|/private/root|/private/root/*|\
        /private/tmp|/private/var|/proc|/proc/*|/root|/root/*|\
        /sbin|/sbin/*|/sys|/sys/*|/tmp|/usr|/usr/*|/Users|/var|\
        /System|/System/*|/Library|/Library/*)
            echo "error: refusing system directory as output dir: $1" >&2
            exit 2 ;;
    esac
}
guard_out_dir() { # $1 = output dir; sets GUARDED_OUT
    _out=$1
    case "$_out" in
        ''|-*|*//*|.|..|./*|../*|*/.|*/..|*/./*|*/../*)
            echo "error: refusing unsafe output dir: '$_out'" >&2; exit 2 ;;
    esac
    [ "$_out" = / ] || _out=${_out%/}
    case "$_out" in
        /*) ;;
        *) _out="$(pwd -P)/$_out" ;;
    esac
    check_system_out "$_out"
    _p=""; _rest=${_out#/}
    while [ -n "$_rest" ]; do
        case "$_rest" in
            */*) _comp=${_rest%%/*}; _rest=${_rest#*/} ;;
            *) _comp=$_rest; _rest="" ;;
        esac
        [ -n "$_comp" ] || continue
        _p="$_p/$_comp"
        if [ -L "$_p" ]; then
            case "$_p:$(readlink "$_p")" in
                /tmp:private/tmp|/var:private/var|/etc:private/etc) ;;
                *) echo "error: refusing symlinked output dir component: $_p" >&2
                   exit 2 ;;
            esac
        fi
    done
    _exist=$_out
    while [ ! -d "$_exist" ]; do _exist=$(dirname "$_exist"); done
    _resolved=$(cd "$_exist" 2>/dev/null && pwd -P) || {
        echo "error: cannot resolve output dir: $_out" >&2; exit 2; }
    check_system_out "$_resolved${_out#"$_exist"}"
    if [ -e "$_out" ] && [ ! -d "$_out" ]; then
        echo "error: output dir exists and is not a directory: $_out" >&2
        exit 2
    fi
    GUARDED_OUT=$_out
}
guard_out_dir "$DIST"
DIST=$GUARDED_OUT
STAGE="$DIST/$NAME"

# Binary and staged docs must be regular files before anything
# is built or removed: cp of a fifo would hang the packager
# forever, after the stage dir was already rm -rf'd (same
# preflight as the macOS/Windows package-zip.sh).
# Symlink-to-regular is followed, as before.
[ -f "$BIN" ] || {
    echo "error: binary missing or not a regular file: $BIN" >&2; exit 1; }
[ -x "$BIN" ] || {
    echo "error: binary is not executable: $BIN" >&2; exit 1; }
for doc in "$ROOT/LICENSE" "$ROOT/README.md"; do
    [ -f "$doc" ] || {
        echo "error: missing or not a regular file: $doc" >&2; exit 1; }
done

# ELF arch gate: magic, ELFCLASS64, little-endian, and
# e_machine matching the arch label (x86_64=62, aarch64=183).
# Bounded 20-byte header read. Skipped only under the stub
# escape documented in the header.
check_elf_arch() { # path arch
    _path=$1
    case "$2" in x86_64) _want=62 ;; aarch64) _want=183 ;; *) return 1 ;; esac
    _hdr=$(od -An -v -tu1 -N 20 "$_path" 2>/dev/null) || return 1
    # shellcheck disable=SC2086
    set -- $_hdr
    [ "$#" -ge 20 ] || return 1
    [ "$1" = 127 ] && [ "$2" = 69 ] && [ "$3" = 76 ] && [ "$4" = 70 ] || return 1
    [ "$5" = 2 ] && [ "$6" = 1 ] || return 1
    eval "_m1=\${19} _m2=\${20}"
    [ "$_m1" = "$_want" ] && [ "$_m2" = 0 ]
}
if [ "$ALLOW_STUB" = 1 ]; then
    echo "warning: CRABBY_ALLOW_STUB_BINARIES=1: ELF arch check skipped; this zip is NOT a release" >&2
elif ! check_elf_arch "$BIN" "$ARCH"; then
    echo "error: refusing to package: $BIN is not a 64-bit little-endian ELF binary for $ARCH (stub or wrong-arch binary?)" >&2
    exit 1
fi

command -v zip >/dev/null 2>&1 || { echo "zip not found in PATH" >&2; exit 1; }

# Stage cleanup on failure (see windows package-zip.sh): armed
# only after our own rm -rf, so preflight refusals leave a
# pre-existing stage dir untouched.
STAGE_CREATED=0
cleanup_stage() {
    _rc=$?
    if [ "$STAGE_CREATED" = 1 ]; then rm -rf "$STAGE"; fi
    exit "$_rc"
}
trap cleanup_stage EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
rm -rf "$STAGE"
STAGE_CREATED=1
mkdir -p "$STAGE"
cp "$BIN" "$STAGE/crabbyfiles"
chmod 755 "$STAGE/crabbyfiles"
cp "$ROOT/LICENSE" "$STAGE/"
cp "$ROOT/README.md" "$STAGE/"

chmod -R a+rX "$STAGE"
ZIP="$DIST/$NAME.zip"
rm -f "$ZIP"
# -X: no extra host attributes; the exec bit on the binary is
# stored in the entry permissions and restored by unzip.
(cd "$STAGE" && zip -qrX "$ZIP" crabbyfiles LICENSE README.md)
rm -rf "$STAGE"
STAGE_CREATED=0

echo "Wrote $ZIP"
if command -v sha256sum >/dev/null 2>&1; then
    (cd "$DIST" && sha256sum "$NAME.zip")
elif command -v shasum >/dev/null 2>&1; then
    (cd "$DIST" && shasum -a 256 "$NAME.zip")
fi
echo "Add that line to the release SHA256SUMS.txt."

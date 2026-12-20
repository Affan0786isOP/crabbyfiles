#!/bin/sh
# Package the macOS distribution zip: CrabbyFiles.app (plus, with
# --suite, one .app per selected Crabby suite app) +
# INSTALL-MACOS.md + LICENSE, and print its SHA-256 line in
# SHA256SUMS.txt format for the GitHub release.
#
# Usage:
#   packaging/macos/package-zip.sh [path-to-binary] [arch]
#   packaging/macos/package-zip.sh --suite[=full|all|apps|tools|shell]
#                                  [path-to-binary] [arch]
#   packaging/macos/package-zip.sh --apps=terminal,text-editor
#                                  [path-to-binary] [arch]
#
# Defaults: target/release/crabbyfiles, arch from `uname -m`
# (arm64 on Apple Silicon / macos CI runners, x86_64 on Intel).
# Suite binaries are looked up beside the core binary. The
# binary may be a native build or the crabbyfiles-macos CI
# artifact repackaged from Linux. Output:
#   dist/crabbyfiles-macos-<arch>.zip        (core only)
#   dist/crabby-suite-macos-<arch>.zip       (--suite/--apps)
# Unsigned/unnotarized until Developer ID signing exists; there
# is no .pkg installer with a component-choice page yet, users
# drag the bundles they want to /Applications.
# Env: CRABBY_ALLOW_STUB_BINARIES=1 (dry-run/tests ONLY) skips
# the Mach-O magic/CPU arch gate in make-app.sh; without it a
# binary that is not a Mach-O for the named arch refuses, so a
# stub or wrong-arch binary cannot ship under this arch label.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd -P)
BIN="" ARCH="" SUITE_ARG=""
# Strict args: a repeated suite/apps selection, an empty
# --apps= value, or --help mixed with other args must refuse
# (rc2) before anything is staged, never silently last-win.
for arg in "$@"; do
    case "$arg" in
        --suite|--suite=full|--suite=all|--suite=apps|--suite=tools|--suite=shell|--apps=*)
            [ -z "$SUITE_ARG" ] || { echo "error: repeated suite/apps selection (see --help)" >&2; exit 2; }
            case "$arg" in
                --apps=) echo "error: --apps needs a value" >&2; exit 2 ;;
                --suite|--suite=full) SUITE_ARG=--suite ;;
                *) SUITE_ARG=$arg ;;
            esac ;;
        --help|-h) [ "$#" -eq 1 ] || { echo "error: --help takes no other arguments" >&2; exit 2; }
            sed -n '2,27p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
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
BIN=${BIN:-"$ROOT/target/release/crabbyfiles"}
ARCH=${ARCH:-$(uname -m)}
case "$ARCH" in
    arm64|x86_64) ;;
    *) echo "unsupported arch: $ARCH (expected arm64 or x86_64; pass it explicitly when repackaging a CI binary)" >&2; exit 1 ;;
esac
if [ -n "$SUITE_ARG" ]; then
    NAME="crabby-suite-macos-$ARCH"
else
    NAME="crabbyfiles-macos-$ARCH"
fi
DIST="$ROOT/dist"

# The stage dir under dist/ is rm -rf-deleted and rewritten:
# a planted dist/ symlink in a checkout would delete the
# same-named stage dir inside its target. Same output-dir
# guard as make-app.sh: no system directories, no
# doubled-slash/dot spellings, no symlinked components (the
# macOS /tmp, /var, /etc links to private/* excepted, with
# the resolved path re-checked).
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

# Staged docs must be regular files before anything is built
# or removed: cp of a fifo INSTALL-MACOS.md/LICENSE would hang
# the packager forever, after the stage dir was already
# rm -rf'd and the bundles staged (same preflight as the
# windows package-zip.sh). Symlink-to-regular is followed,
# as before.
for doc in "$ROOT/packaging/macos/INSTALL-MACOS.md" "$ROOT/LICENSE"; do
    [ -f "$doc" ] || {
        echo "error: missing or not a regular file: $doc" >&2; exit 1; }
done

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
# CRABBY_MACHO_ARCH pins make-app.sh's Mach-O CPU check to the
# arch this zip is labelled with (core and every suite binary).
if [ -n "$SUITE_ARG" ]; then
    CRABBY_MACHO_ARCH="$ARCH" "$ROOT/packaging/macos/make-app.sh" "$SUITE_ARG" \
        --bin-dir="$(dirname "$BIN")" --out="$STAGE" "$BIN"
else
    CRABBY_MACHO_ARCH="$ARCH" "$ROOT/packaging/macos/make-app.sh" "$BIN" "$STAGE"
fi
cp "$ROOT/packaging/macos/INSTALL-MACOS.md" "$STAGE/"
cp "$ROOT/LICENSE" "$STAGE/"

chmod -R a+rX "$STAGE"
ZIP="$DIST/$NAME.zip"
rm -f "$ZIP"
# -X: no extra host attributes; unix exec bit on the app binaries
# is stored in the entry permissions and restored by unzip/Finder.
(cd "$STAGE" && zip -qrX "$ZIP" ./*.app INSTALL-MACOS.md LICENSE)
rm -rf "$STAGE"
STAGE_CREATED=0

echo "Wrote $ZIP"
if command -v sha256sum >/dev/null 2>&1; then
    (cd "$DIST" && sha256sum "$NAME.zip")
elif command -v shasum >/dev/null 2>&1; then
    (cd "$DIST" && shasum -a 256 "$NAME.zip")
fi
echo "Add that line to the release SHA256SUMS.txt."

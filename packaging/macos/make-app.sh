#!/bin/sh
# Build "CrabbyFiles.app" (and optionally Crabby suite .app
# bundles) from release binaries.
#
# Usage:
#   packaging/macos/make-app.sh [path-to-binary] [output-dir]
#   packaging/macos/make-app.sh --suite[=full|all|apps|tools|shell]
#                               [--bin-dir=DIR] [--out=DIR]
#   packaging/macos/make-app.sh --apps=terminal,text-editor
#                               [--bin-dir=DIR] [--out=DIR]
#
# Defaults: target/release/crabbyfiles, output ./dist. Core is
# always built; --suite (full) adds everyday apps + system
# tools, and the Crabby Shell layer is only in --suite=all /
# --suite=shell / --apps=shell (opt-in, as on Windows/Linux).
# The app list is packaging/suite-apps.tsv (the single catalog
# for every platform); each selected app becomes
# "<Display Name>.app" beside CrabbyFiles.app. The shell layer
# (--suite=all/shell) also bundles its surfaces (launcher,
# notifications, quicksettings, search, widgets, wm, lock,
# login) as their own .app bundles: macOS has no NoDisplay, so
# simply do not drag the ones you do not want to /Applications.
# There is no .pkg installer yet: users drag the bundles they want to
# /Applications (see INSTALL-MACOS.md). A signed/notarized .pkg
# with a component-choice page needs a Developer ID account.
#
# Works on macOS (iconutil) and on Linux (python3 fallback builds
# the .icns from the same PNGs), so a CI macOS binary can be
# repackaged into an .app from the Linux dev VM. The bundles are
# NOT Developer ID signed or notarized: Gatekeeper will warn
# until that exists. See packaging/macos/INSTALL-MACOS.md.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd -P)
CATALOG="$ROOT/packaging/suite-apps.tsv"

BIN="" OUT="" BIN_DIR="" SUITE="" APPS=""
# Strict args: a repeated flag, an empty =value, a positional
# output dir conflicting with --out, or --help mixed with other
# args must refuse (rc2) before any bundle is written, never
# silently last-win or fall through to a default.
seen=""
claim() { case " $seen " in *" $1 "*) echo "error: repeated option $1 (see --help)" >&2; exit 2 ;; esac; seen="$seen $1"; }
for arg in "$@"; do
    case "$arg" in
        --suite|--suite=full) claim --suite; SUITE=full ;;
        --suite=all|--suite=apps|--suite=tools|--suite=shell)
            claim --suite; SUITE=${arg#--suite=} ;;
        --apps=*) claim --apps; APPS=${arg#--apps=}
            [ -n "$APPS" ] || { echo "error: --apps needs a value" >&2; exit 2; } ;;
        --bin-dir=*) claim --bin-dir; BIN_DIR=${arg#--bin-dir=}
            [ -n "$BIN_DIR" ] || { echo "error: --bin-dir needs a value" >&2; exit 2; } ;;
        --out=*) claim --out; OUT=${arg#--out=}
            [ -n "$OUT" ] || { echo "error: --out needs a value" >&2; exit 2; } ;;
        --help|-h) [ "$#" -eq 1 ] || { echo "error: --help takes no other arguments" >&2; exit 2; }
            sed -n '2,27p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        --*) echo "error: unknown option $arg (see --help)" >&2; exit 2 ;;
        *) if [ -z "$BIN" ]; then BIN=$arg
           elif [ -z "$OUT" ]; then claim --out; OUT=$arg
           else echo "error: unexpected argument $arg" >&2; exit 2; fi ;;
    esac
done
BIN=${BIN:-"$ROOT/target/release/crabbyfiles"}
OUT=${OUT:-"$ROOT/dist"}

# Bounded regular-file read into BOUNDED_TEXT: a fifo or other
# non-regular file in the tree must refuse, never hang the
# packager, and an oversize file must refuse whole rather than
# parse a truncated prefix (a catalog row or version line past
# the cap must not silently disappear). Reads cap+1 bytes as
# the oversize proof. Symlink to a regular file still followed,
# as before. Loaded after arg parsing so --help never touches
# the tree.
bounded_read() { # $1 = path, $2 = cap bytes; sets BOUNDED_TEXT
    if [ ! -f "$1" ]; then
        echo "error: not a regular file: $1" >&2; exit 1
    fi
    BOUNDED_TEXT=$(head -c "$(($2 + 1))" "$1") || {
        echo "error: cannot read: $1" >&2; exit 1; }
    _bytes=$(printf '%s' "$BOUNDED_TEXT" | wc -c)
    if [ "$_bytes" -gt "$2" ]; then
        echo "error: file exceeds $2 bytes, refusing: $1" >&2; exit 1
    fi
}
bounded_read "$ROOT/crates/app/Cargo.toml" 65536
VERSION=$(printf '%s\n' "$BOUNDED_TEXT" | sed -n \
    's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
[ -n "$VERSION" ] || VERSION=0.2.0
bounded_read "$CATALOG" 262144
CATALOG_TEXT=$BOUNDED_TEXT
[ -n "$OUT" ] || { echo "output dir must not be empty" >&2; exit 1; }
if [ -z "$BIN_DIR" ]; then BIN_DIR=$(dirname "$BIN"); fi

# The output dir receives rm -rf of each "<Display>.app" bundle
# plus mkdir/cp writes: never a system directory, and never
# reached through a spelling or symlink that hides where the
# deletion lands (a planted dist/ link in a checkout would
# delete a same-named bundle inside its target). Doubled
# slashes and dot components are refused outright; relative
# dirs are absolutized before the checks. The one exemption is
# macOS's own /tmp, /var, /etc links to private/*, so mktemp
# output dirs keep working; the resolved path is then checked
# against the system list again (/etc/... resolves to
# /private/etc/... and still refuses).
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
guard_out_dir "$OUT"
OUT=$GUARDED_OUT

# Is catalog row ($1=id, $2=group) in the requested selection?
selected() {
    case ",$APPS," in *",$1,"*) return 0 ;; esac
    case "$SUITE:$2" in
        full:apps|full:tools|all:apps|all:tools|all:shell) return 0 ;;
        apps:apps|tools:tools|shell:shell) return 0 ;;
    esac
    return 1
}

# Validate --apps ids and preflight every selected binary, so a
# suite build never leaves a half-written set of bundles.
if [ -n "$APPS" ]; then
    old_ifs=$IFS; IFS=,
    for id in $APPS; do
        printf '%s\n' "$CATALOG_TEXT" | awk -F '\t' -v id="$id" \
            '$1 == id { found=1 } END { exit !found }' \
            || { echo "error: unknown app id '$id'" >&2; exit 1; }
    done
    IFS=$old_ifs
fi
missing=""
[ -f "$BIN" ] || missing="$missing crabbyfiles($BIN)"
# \037 separator: tab is IFS whitespace and would collapse the
# catalog's empty MimeType/ExecArgs fields.
while IFS="$(printf '\037')" read -r id binary display group categories \
        comment nodisplay generic mimetype keywords execargs package terminal; do
    case "$id" in ''|'#'*|id|files) continue ;; esac
    if selected "$id" "$group" && [ ! -f "$BIN_DIR/$binary" ]; then
        missing="$missing $binary($BIN_DIR/$binary)"
    fi
done <<EOF
$(printf '%s\n' "$CATALOG_TEXT" | tr '\t' '\037')
EOF
if [ -n "$missing" ]; then
    echo "error: missing binaries, no bundles written:$missing" >&2
    echo "build them first: cargo build --release" >&2
    exit 1
fi

# Icon: .icns from the generated PNGs. Prefer iconutil on a Mac;
# elsewhere assemble the (simple, documented) icns container with
# python3. Type codes map to pixel sizes; @2x variants reuse the
# double-size PNG. Shared by every bundle until per-app icons exist.
make_icns() { # $1 = destination .icns path
    if command -v iconutil >/dev/null 2>&1; then
        ICONSET=$(mktemp -d)/crabbyfiles.iconset
        mkdir -p "$ICONSET"
        for size in 16 32 128 256 512; do
            src="$ROOT/assets/icons/crabbyfiles-$size.png"
            [ -f "$src" ] && cp "$src" "$ICONSET/icon_${size}x${size}.png"
            double=$((size * 2))
            src2="$ROOT/assets/icons/crabbyfiles-$double.png"
            [ -f "$src2" ] && cp "$src2" "$ICONSET/icon_${size}x${size}@2x.png"
        done
        src="$ROOT/brand/logo/crabbyfiles-icon-1024.png"
        [ -f "$src" ] && cp "$src" "$ICONSET/icon_512x512@2x.png"
        iconutil -c icns "$ICONSET" -o "$1"
        rm -rf "$(dirname "$ICONSET")"
    elif command -v python3 >/dev/null 2>&1; then
        ROOT="$ROOT" ICNS="$1" python3 - <<'PY'
import os, stat, struct, sys
root, out = os.environ["ROOT"], os.environ["ICNS"]
def read_icon(path):
    # Non-blocking open + fstat: a fifo swapped in after the
    # lexists check must refuse, never hang; cap+1 proves size.
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            sys.exit("error: icon is not a regular file: " + path)
        data = b""
        while len(data) <= 4194304:
            chunk = os.read(fd, 4194305 - len(data))
            if not chunk:
                break
            data += chunk
    finally:
        os.close(fd)
    if len(data) > 4194304:
        sys.exit("error: icon exceeds 4194304 bytes: " + path)
    return data
entries = [
    (b"icp4", "assets/icons/crabbyfiles-16.png"),
    (b"icp5", "assets/icons/crabbyfiles-32.png"),
    (b"ic11", "assets/icons/crabbyfiles-32.png"),
    (b"ic12", "assets/icons/crabbyfiles-64.png"),
    (b"ic07", "assets/icons/crabbyfiles-128.png"),
    (b"ic13", "assets/icons/crabbyfiles-256.png"),
    (b"ic08", "assets/icons/crabbyfiles-256.png"),
    (b"ic14", "assets/icons/crabbyfiles-512.png"),
    (b"ic09", "assets/icons/crabbyfiles-512.png"),
    (b"ic10", "brand/logo/crabbyfiles-icon-1024.png"),
]
body = b""
for typ, rel in entries:
    path = os.path.join(root, rel)
    if not os.path.lexists(path):
        continue
    data = read_icon(path)
    assert data[:8] == b"\x89PNG\r\n\x1a\n", rel
    body += typ + struct.pack(">I", len(data) + 8) + data
assert body, "no icon PNGs found"
fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC
             | getattr(os, "O_NOFOLLOW", 0), 0o644)
with os.fdopen(fd, "wb") as handle:
    handle.write(b"icns" + struct.pack(">I", len(body) + 8) + body)
PY
    else
        echo "warning: no iconutil or python3; bundle has no icon" >&2
    fi
}

make_bundle() { # $1=id $2=binary $3=display $4=source binary path
    app="$OUT/$3.app"
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    cp "$4" "$app/Contents/MacOS/$2"
    chmod 755 "$app/Contents/MacOS/$2"
    if [ "$1" = files ]; then
        sed -e "s/__VERSION__/$VERSION/g" \
            "$ROOT/packaging/macos/Info.plist" \
            > "$app/Contents/Info.plist"
    else
        bundle_id="com.crabbyfiles.$(printf '%s' "$1" | tr -d '-')"
        sed -e "s/__DISPLAY__/$3/g" -e "s/__BINARY__/$2/g" \
            -e "s/__BUNDLE_ID__/$bundle_id/g" \
            -e "s/__VERSION__/$VERSION/g" \
            "$ROOT/packaging/macos/Info-suite.plist.in" \
            > "$app/Contents/Info.plist"
    fi
    cp "$ROOT/LICENSE" "$app/Contents/Resources/LICENSE"
    make_icns "$app/Contents/Resources/crabbyfiles.icns"
    echo "created $app"
}

mkdir -p "$OUT"
make_bundle files crabbyfiles CrabbyFiles "$BIN"
while IFS="$(printf '\037')" read -r id binary display group categories \
        comment nodisplay generic mimetype keywords execargs package terminal; do
    case "$id" in ''|'#'*|id|files) continue ;; esac
    if selected "$id" "$group"; then
        make_bundle "$id" "$binary" "$display" "$BIN_DIR/$binary"
    fi
done <<EOF
$(printf '%s\n' "$CATALOG_TEXT" | tr '\t' '\037')
EOF

echo "note: unsigned/unnotarized. For distribution: codesign --deep --options runtime \\"
echo "  --sign 'Developer ID Application: ...' <each .app> && notarize."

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
# Env: CRABBY_ALLOW_STUB_BINARIES=1 (dry-run/tests ONLY) skips
# the Mach-O magic/CPU gate; without it every bundled binary
# must be a Mach-O (thin or fat) for arm64/x86_64, and for
# CRABBY_MACHO_ARCH when set (package-zip.sh sets it from the
# zip's arch label). CRABBY_ALLOW_ICONLESS=1 permits bundles
# without an icon when neither iconutil nor python3 exists;
# without it missing icon tooling fails instead of silently
# shipping iconless bundles.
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
            sed -n '2,35p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        --*) echo "error: unknown option $arg (see --help)" >&2; exit 2 ;;
        *) if [ -z "$BIN" ]; then BIN=$arg
           elif [ -z "$OUT" ]; then claim --out; OUT=$arg
           else echo "error: unexpected argument $arg" >&2; exit 2; fi ;;
    esac
done
# --suite and --apps are two spellings of the selection;
# combining them would silently union two selections the
# caller may not have meant (package-zip.sh refuses this too).
if [ -n "$SUITE" ] && [ -n "$APPS" ]; then
    echo "error: give only one of --suite/--apps (see --help)" >&2; exit 2
fi
case "${CRABBY_ALLOW_STUB_BINARIES:-0}" in
    0|1) ;;
    *) echo "error: CRABBY_ALLOW_STUB_BINARIES must be unset, 0, or 1" >&2; exit 2 ;;
esac
ALLOW_STUB="${CRABBY_ALLOW_STUB_BINARIES:-0}"
case "${CRABBY_ALLOW_ICONLESS:-0}" in
    0|1) ;;
    *) echo "error: CRABBY_ALLOW_ICONLESS must be unset, 0, or 1" >&2; exit 2 ;;
esac
ALLOW_ICONLESS="${CRABBY_ALLOW_ICONLESS:-0}"
MACHO_ARCH="${CRABBY_MACHO_ARCH:-}"
case "$MACHO_ARCH" in
    ''|arm64|x86_64) ;;
    *) echo "error: CRABBY_MACHO_ARCH must be arm64 or x86_64" >&2; exit 2 ;;
esac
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
    # Measure before reading (windows/linux twins): command
    # substitution strips trailing newlines, so measuring the
    # captured text under-counts and an oversize file whose
    # excess is newlines would slip past the cap.
    _bytes=$(wc -c < "$1" 2>/dev/null | tr -d ' \t')
    case "$_bytes" in ''|*[!0-9]*)
        echo "error: cannot read: $1" >&2; exit 1 ;; esac
    if [ "$_bytes" -gt "$2" ]; then
        echo "error: file exceeds $2 bytes, refusing: $1" >&2; exit 1
    fi
    BOUNDED_TEXT=$(head -c "$2" "$1") || {
        echo "error: cannot read: $1" >&2; exit 1; }
}
bounded_read "$ROOT/crates/app/Cargo.toml" 65536
VERSION=$(printf '%s\n' "$BOUNDED_TEXT" | sed -n \
    's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
# No silent fallback: a bundle stamped with a guessed version
# is a false claim in every Info.plist. Refuse instead.
if [ -z "$VERSION" ]; then
    echo "error: could not parse version from crates/app/Cargo.toml, refusing to guess" >&2
    exit 1
fi
if ! printf '%s' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-.+][0-9A-Za-z.-]+)?$' \
        || [ "${#VERSION}" -gt 64 ]; then
    echo "error: invalid version '$VERSION' in crates/app/Cargo.toml" >&2
    exit 1
fi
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
    # Empty elements (leading/trailing/doubled commas) and
    # duplicates refuse: silently dropping or double-building
    # an app hides a caller typo.
    case ",$APPS," in
        *,,*) echo "error: empty app id in --apps list" >&2; exit 2 ;;
    esac
    seen_ids=""
    old_ifs=$IFS; IFS=,
    for id in $APPS; do
        case " $seen_ids " in
            *" $id "*) echo "error: duplicate app id '$id' in --apps" >&2; exit 2 ;;
        esac
        seen_ids="$seen_ids $id"
        printf '%s\n' "$CATALOG_TEXT" | awk -F '\t' -v id="$id" \
            '$1 == id { found=1 } END { exit !found }' \
            || { echo "error: unknown app id '$id'" >&2; exit 1; }
    done
    IFS=$old_ifs
fi

# Mach-O gate: thin (32/64-bit, either byte order) or fat
# (CAFEBABE/CAFEBABF) magic, and a CPU type matching
# CRABBY_MACHO_ARCH when set, else arm64 or x86_64. CPU types:
# arm64 = 0x0100000C, x86_64 = 0x01000007. Bounded 4 KiB
# header read parsed by awk; skipped only under the stub
# escape documented in the header.
check_macho() { # path
    [ "$ALLOW_STUB" = 1 ] && return 0
    od -An -v -tu1 -N 4096 "$1" 2>/dev/null | awk -v want="$MACHO_ARCH" '
        { for (i = 1; i <= NF; i++) b[++n] = $i }
        function u32be(o) { return b[o+1]*16777216 + b[o+2]*65536 + b[o+3]*256 + b[o+4] }
        function u32le(o) { return b[o+1] + b[o+2]*256 + b[o+3]*65536 + b[o+4]*16777216 }
        function cpu_ok(c) {
            if (want == "arm64") return c == 16777228
            if (want == "x86_64") return c == 16777223
            return c == 16777228 || c == 16777223
        }
        END {
            if (n < 8) exit 1
            magic = u32be(0)
            if (magic == 4277009102 || magic == 4277009103)
                exit (cpu_ok(u32be(4)) ? 0 : 1)
            if (magic == 3489328638 || magic == 3472551422)
                exit (cpu_ok(u32le(4)) ? 0 : 1)
            if (magic == 3405691582 || magic == 3405691583) {
                step = (magic == 3405691583) ? 32 : 20
                count = u32be(4)
                if (count < 1 || count > 32) exit 1
                for (k = 0; k < count; k++) {
                    o = 8 + k * step
                    if (o + 4 > n) exit 1
                    if (cpu_ok(u32be(o))) exit 0
                }
                exit 1
            }
            exit 1
        }'
}
# Catalog fields become paths ("$OUT/<display>.app",
# "$BIN_DIR/<binary>", Contents/MacOS/<binary>): a row with a
# slash or dot component would aim the bundle rm -rf/cp
# outside the output/bin dirs. Refuse such rows outright.
check_catalog_paths() { # id binary display
    case "$1" in ''|*[!A-Za-z0-9_-]*)
        echo "error: catalog id '$1' is not a plain identifier, refusing" >&2; exit 1 ;;
    esac
    case "$2" in ''|.|..|*/*|*[!A-Za-z0-9._-]*)
        echo "error: catalog binary '$2' is not a plain file name, refusing" >&2; exit 1 ;;
    esac
    case "$3" in ''|.|..|*/*)
        echo "error: catalog display name '$3' is not a plain bundle name, refusing" >&2; exit 1 ;;
    esac
}
check_binary() { # path label; appends to missing / refuses bad format
    if [ ! -f "$1" ] || [ ! -x "$1" ]; then
        missing="$missing $2($1)"
        return 0
    fi
    if ! check_macho "$1"; then
        echo "error: refusing to bundle: $1 is not a Mach-O binary${MACHO_ARCH:+ for $MACHO_ARCH} (stub or wrong-arch binary?)" >&2
        exit 1
    fi
}
if [ "$ALLOW_STUB" = 1 ]; then
    echo "warning: CRABBY_ALLOW_STUB_BINARIES=1: Mach-O checks skipped; these bundles are NOT a release" >&2
fi
missing=""
check_binary "$BIN" crabbyfiles
# \037 separator: tab is IFS whitespace and would collapse the
# catalog's empty MimeType/ExecArgs fields.
while IFS="$(printf '\037')" read -r id binary display group categories \
        comment nodisplay generic mimetype keywords execargs package terminal; do
    case "$id" in ''|'#'*|id|files) continue ;; esac
    if selected "$id" "$group"; then
        check_catalog_paths "$id" "$binary" "$display"
        check_binary "$BIN_DIR/$binary" "$binary"
    fi
done <<EOF
$(printf '%s\n' "$CATALOG_TEXT" | tr '\t' '\037')
EOF
if [ -n "$missing" ]; then
    echo "error: missing or non-executable binaries, no bundles written:$missing" >&2
    echo "build them first: cargo build --release" >&2
    exit 1
fi

# Preflight every non-binary input before the first bundle
# rm -rf: plist templates and LICENSE must be regular files
# (a fifo would hang cp/sed mid-build, after bundles were
# already deleted), icon sources that exist must be regular
# files, at least one icon source must exist, and icon
# tooling must be present unless iconless was opted into.
for input in "$ROOT/packaging/macos/Info.plist" \
        "$ROOT/packaging/macos/Info-suite.plist.in" \
        "$ROOT/LICENSE"; do
    if [ ! -f "$input" ]; then
        echo "error: not a regular file: $input" >&2; exit 1
    fi
done
icon_sources=""
for size in 16 32 64 128 256 512 1024; do
    icon_sources="$icon_sources $ROOT/assets/icons/crabbyfiles-$size.png"
done
icon_sources="$icon_sources $ROOT/brand/logo/crabbyfiles-icon-1024.png"
icon_found=0
for icon in $icon_sources; do
    if [ -e "$icon" ] || [ -L "$icon" ]; then
        if [ ! -f "$icon" ]; then
            echo "error: icon is not a regular file: $icon" >&2; exit 1
        fi
        icon_found=1
    fi
done
if [ "$icon_found" != 1 ] && [ "$ALLOW_ICONLESS" != 1 ]; then
    echo "error: no icon PNGs found under assets/icons or brand/logo (set CRABBY_ALLOW_ICONLESS=1 to bundle without an icon)" >&2
    exit 1
fi
if ! command -v iconutil >/dev/null 2>&1 \
        && ! command -v python3 >/dev/null 2>&1 \
        && [ "$ALLOW_ICONLESS" != 1 ]; then
    echo "error: no iconutil or python3 to build the .icns (set CRABBY_ALLOW_ICONLESS=1 to bundle without an icon)" >&2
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
    elif [ "$ALLOW_ICONLESS" = 1 ]; then
        echo "warning: CRABBY_ALLOW_ICONLESS=1: bundle has no icon" >&2
    else
        echo "error: no iconutil or python3 to build the .icns (set CRABBY_ALLOW_ICONLESS=1 to bundle without an icon)" >&2
        exit 1
    fi
}

# Escape a value for XML text content, then for a sed
# replacement with / delimiter: a display name carrying &
# would otherwise splice the matched token into the plist
# (sed) and break its XML (& < >).
xml_escape() { # string -> XML-escaped
    printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'
}
sed_escape() { # string -> sed-replacement-escaped
    printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/&/\\&/g' -e 's|/|\\/|g'
}
plist_value() { sed_escape "$(xml_escape "$1")"; }

# Catalog MimeType -> macOS handler types. The catalog is the
# single source (Linux .desktop MimeType, Windows OpenWithProgids
# checked by check-suite-catalog.py); this table only translates
# each MIME type to its UTI + extensions. An unmapped MIME type
# refuses the bundle build: adding a catalog association without
# its macOS translation must fail loudly, never ship a bundle
# that silently cannot open the files its row claims.
mime_uti_exts() { # mime -> "uti ext..."
    case "$1" in
        application/zip) printf '%s %s\n' "public.zip-archive" "zip" ;;
        application/x-tar) printf '%s %s\n' "public.tar-archive" "tar" ;;
        application/gzip) printf '%s %s\n' "org.gnu.gnu-zip-archive" "gz tgz" ;;
        application/x-xz) printf '%s %s\n' "org.tukaani.xz-archive" "xz" ;;
        application/x-bzip2) printf '%s %s\n' "org.bzip.bzip2-archive" "bz2" ;;
        application/zstd) printf '%s %s\n' "com.github.facebook.zstd" "zst" ;;
        application/x-7z-compressed) printf '%s %s\n' "org.7-zip.7-zip-archive" "7z" ;;
        application/vnd.rar) printf '%s %s\n' "com.rarlab.rar-archive" "rar" ;;
        text/html) printf '%s %s\n' "public.html" "html htm" ;;
        text/calendar) printf '%s %s\n' "com.apple.ical.ics" "ics" ;;
        image/png) printf '%s %s\n' "public.png" "png" ;;
        image/jpeg) printf '%s %s\n' "public.jpeg" "jpg jpeg" ;;
        image/gif) printf '%s %s\n' "com.compuserve.gif" "gif" ;;
        image/webp) printf '%s %s\n' "org.webmproject.webp" "webp" ;;
        image/bmp) printf '%s %s\n' "com.microsoft.bmp" "bmp" ;;
        image/svg+xml) printf '%s %s\n' "public.svg-image" "svg" ;;
        audio/mpeg) printf '%s %s\n' "public.mp3" "mp3" ;;
        audio/flac) printf '%s %s\n' "org.xiph.flac" "flac" ;;
        audio/ogg) printf '%s %s\n' "org.xiph.ogg-audio" "ogg oga" ;;
        audio/wav) printf '%s %s\n' "com.microsoft.waveform-audio" "wav" ;;
        video/mp4) printf '%s %s\n' "public.mpeg-4" "mp4 m4v" ;;
        video/webm) printf '%s %s\n' "org.webmproject.webm" "webm" ;;
        video/x-matroska) printf '%s %s\n' "org.matroska.mkv" "mkv" ;;
        application/pdf) printf '%s %s\n' "com.adobe.pdf" "pdf" ;;
        text/plain) printf '%s %s\n' "public.plain-text" "txt text log" ;;
        text/markdown) printf '%s %s\n' "net.daringfireball.markdown" "md markdown" ;;
        text/x-rust) printf '%s %s\n' "org.rust-lang.rust" "rs" ;;
        text/x-python) printf '%s %s\n' "public.python-script" "py" ;;
        text/x-csrc) printf '%s %s\n' "public.c-source" "c h" ;;
        text/x-shellscript) printf '%s %s\n' "public.shell-script" "sh" ;;
        application/json) printf '%s %s\n' "public.json" "json" ;;
        *) return 1 ;;
    esac
}
# freedesktop Categories -> LSApplicationCategoryType. Order
# matters: the specific category wins over generic Utility/System.
app_category() { # categories
    case "$1" in
        *Photography*) echo public.app-category.photography ;;
        *RasterGraphics*) echo public.app-category.graphics-design ;;
        *Graphics*) echo public.app-category.graphics-design ;;
        *AudioVideo*) echo public.app-category.entertainment ;;
        *Development*) echo public.app-category.developer-tools ;;
        *Office*) echo public.app-category.productivity ;;
        *) echo public.app-category.utilities ;;
    esac
}
# Handler fragment for one catalog row: CFBundleDocumentTypes
# (Alternate role) for file MIME types, CFBundleURLTypes for
# x-scheme-handler/* rows. Empty when the row claims neither.
# Sets HANDLER_FRAGMENT (plist XML, no trailing newline needed).
handler_fragment() { # display mimetype
    HANDLER_FRAGMENT=""
    _docs="" _urls="" _rest=$2
    while [ -n "$_rest" ]; do
        case "$_rest" in
            *';'*) _mime=${_rest%%;*}; _rest=${_rest#*;} ;;
            *) _mime=$_rest; _rest="" ;;
        esac
        [ -n "$_mime" ] || continue
        case "$_mime" in
            x-scheme-handler/*)
                _scheme=${_mime#x-scheme-handler/}
                case "$_scheme" in ''|*[!a-z0-9+.-]*)
                    echo "error: bad URL scheme in catalog: $_mime" >&2; exit 1 ;;
                esac
                _urls="$_urls\t\t\t<string>$(xml_escape "$_scheme")</string>\n"
                ;;
            inode/directory)
                echo "error: inode/directory is core-only, not a suite row" >&2; exit 1 ;;
            *)
                _mapped=$(mime_uti_exts "$_mime") || {
                    echo "error: no macOS UTI mapping for catalog MIME type $_mime; extend mime_uti_exts in make-app.sh" >&2
                    exit 1; }
                _uti=${_mapped%% *}; _exts=${_mapped#* }
                _docs="$_docs\t\t<dict>\n"
                _docs="$_docs\t\t\t<key>CFBundleTypeName</key>\n\t\t\t<string>$(xml_escape "$1") document</string>\n"
                _docs="$_docs\t\t\t<key>CFBundleTypeRole</key>\n\t\t\t<string>Alternate</string>\n"
                _docs="$_docs\t\t\t<key>LSHandlerRank</key>\n\t\t\t<string>Alternate</string>\n"
                _docs="$_docs\t\t\t<key>LSItemContentTypes</key>\n\t\t\t<array>\n\t\t\t\t<string>$_uti</string>\n\t\t\t</array>\n"
                _docs="$_docs\t\t\t<key>CFBundleTypeExtensions</key>\n\t\t\t<array>\n"
                for _ext in $_exts; do
                    _docs="$_docs\t\t\t\t<string>$_ext</string>\n"
                done
                _docs="$_docs\t\t\t</array>\n\t\t</dict>\n"
                ;;
        esac
    done
    if [ -n "$_docs" ]; then
        HANDLER_FRAGMENT="\t<key>CFBundleDocumentTypes</key>\n\t<array>\n${_docs}\t</array>\n"
    fi
    if [ -n "$_urls" ]; then
        HANDLER_FRAGMENT="${HANDLER_FRAGMENT}\t<key>CFBundleURLTypes</key>\n\t<array>\n\t\t<dict>\n\t\t\t<key>CFBundleURLName</key>\n\t\t\t<string>$(xml_escape "$1")</string>\n\t\t\t<key>CFBundleURLSchemes</key>\n\t\t\t<array>\n${_urls}\t\t\t</array>\n\t\t</dict>\n\t</array>\n"
    fi
}


make_bundle() { # $1=id $2=binary $3=display $4=source $5=categories $6=mimetype
    app="$OUT/$3.app"
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    cp "$4" "$app/Contents/MacOS/$2"
    chmod 755 "$app/Contents/MacOS/$2"
    if [ "$1" = files ]; then
        sed -e "s/__VERSION__/$(plist_value "$VERSION")/g" \
            "$ROOT/packaging/macos/Info.plist" \
            > "$app/Contents/Info.plist"
    else
        bundle_id="com.crabbyfiles.$(printf '%s' "$1" | tr -d '-')"
        handler_fragment "$3" "$6"
        # Splice the handler fragment over its token line with
        # awk (sed cannot insert multiline text portably); the
        # fragment travels via the environment, never argv, and
        # printf %b expands only the \t/\n escapes built above
        # (catalog values were XML-escaped / validated already).
        HANDLER_FRAGMENT=$(printf '%b' "$HANDLER_FRAGMENT")
        export HANDLER_FRAGMENT
        sed -e "s/__DISPLAY__/$(plist_value "$3")/g" \
            -e "s/__BINARY__/$(plist_value "$2")/g" \
            -e "s/__BUNDLE_ID__/$(plist_value "$bundle_id")/g" \
            -e "s/__CATEGORY__/$(app_category "$5")/g" \
            -e "s/__VERSION__/$(plist_value "$VERSION")/g" \
            "$ROOT/packaging/macos/Info-suite.plist.in" \
            | awk 'BEGIN { frag = ENVIRON["HANDLER_FRAGMENT"] }
                   /^__HANDLER_TYPES__/ { printf "%s", frag; next }
                   { print }' \
            > "$app/Contents/Info.plist"
        if grep -q '__[A-Z_]*__' "$app/Contents/Info.plist"; then
            echo "error: unsubstituted token in $3 Info.plist" >&2; exit 1
        fi
    fi
    cp "$ROOT/LICENSE" "$app/Contents/Resources/LICENSE"
    make_icns "$app/Contents/Resources/crabbyfiles.icns"
    echo "created $app"
}

# Handler-mapping preflight: an unmapped catalog MIME type must
# refuse before the first bundle rm -rf, not mid-suite.
while IFS="$(printf '\037')" read -r id binary display group categories \
        comment nodisplay generic mimetype keywords execargs package terminal; do
    case "$id" in ''|'#'*|id|files) continue ;; esac
    if selected "$id" "$group"; then
        handler_fragment "$display" "$mimetype"
    fi
done <<EOF
$(printf '%s\n' "$CATALOG_TEXT" | tr '\t' '\037')
EOF

mkdir -p "$OUT"
make_bundle files crabbyfiles CrabbyFiles "$BIN" "" ""
while IFS="$(printf '\037')" read -r id binary display group categories \
        comment nodisplay generic mimetype keywords execargs package terminal; do
    case "$id" in ''|'#'*|id|files) continue ;; esac
    if selected "$id" "$group"; then
        make_bundle "$id" "$binary" "$display" "$BIN_DIR/$binary" "$categories" "$mimetype"
    fi
done <<EOF
$(printf '%s\n' "$CATALOG_TEXT" | tr '\t' '\037')
EOF

echo "note: unsigned/unnotarized. For distribution: codesign --deep --options runtime \\"
echo "  --sign 'Developer ID Application: ...' <each .app> && notarize."

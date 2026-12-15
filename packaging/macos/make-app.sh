#!/bin/sh
# Build "CrabbyFiles.app" from a release binary.
#
# Usage:
#   packaging/macos/make-app.sh [path-to-binary] [output-dir]
#
# Defaults: target/release/crabbyfiles, output ./dist
# Works on macOS (iconutil) and on Linux (python3 fallback builds
# the .icns from the same PNGs), so a CI macOS binary can be
# repackaged into an .app from the Linux dev VM. The bundle is
# NOT Developer ID signed or notarized: Gatekeeper will warn
# until that exists. See packaging/macos/INSTALL-MACOS.md.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${1:-"$ROOT/target/release/crabbyfiles"}
OUT=${2:-"$ROOT/dist"}
[ -n "$OUT" ] || { echo "output dir must not be empty" >&2; exit 1; }
APP="$OUT/CrabbyFiles.app"

if [ ! -f "$BIN" ]; then
    echo "binary not found: $BIN" >&2
    echo "build it first: cargo build --release" >&2
    exit 1
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/crabbyfiles"
chmod 755 "$APP/Contents/MacOS/crabbyfiles"
cp "$ROOT/packaging/macos/Info.plist" "$APP/Contents/Info.plist"
cp "$ROOT/LICENSE" "$APP/Contents/Resources/LICENSE"

# Icon: .icns from the generated PNGs. Prefer iconutil on a Mac;
# elsewhere assemble the (simple, documented) icns container with
# python3. Type codes map to pixel sizes; @2x variants reuse the
# double-size PNG.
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
    iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/crabbyfiles.icns"
    rm -rf "$(dirname "$ICONSET")"
elif command -v python3 >/dev/null 2>&1; then
    ROOT="$ROOT" APP="$APP" python3 - <<'PY'
import os, struct
root, app = os.environ["ROOT"], os.environ["APP"]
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
    if not os.path.isfile(path):
        continue
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", rel
    body += typ + struct.pack(">I", len(data) + 8) + data
assert body, "no icon PNGs found"
out = os.path.join(app, "Contents/Resources/crabbyfiles.icns")
open(out, "wb").write(b"icns" + struct.pack(">I", len(body) + 8) + body)
print("wrote", out)
PY
else
    echo "warning: no iconutil or python3; bundle has no icon" >&2
fi

echo "created $APP"
echo "note: unsigned/unnotarized. For distribution: codesign --deep --options runtime \\"
echo "  --sign 'Developer ID Application: ...' \"$APP\" && notarize."

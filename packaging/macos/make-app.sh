#!/bin/sh
# Build "Unify Explorer.app" from a release binary.
#
# Usage:
#   packaging/macos/make-app.sh [path-to-binary] [output-dir]
#
# Defaults: target/release/unify-explorer, output ./dist
# Run on a Mac (needs iconutil for the .icns; without it the bundle
# is still created, just with a generic icon). The result is
# unsigned: for distribution it still needs codesign + notarization
# with a Developer ID, otherwise Gatekeeper will warn.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${1:-"$ROOT/target/release/unify-explorer"}
OUT=${2:-"$ROOT/dist"}
APP="$OUT/Unify Explorer.app"

if [ ! -x "$BIN" ]; then
    echo "binary not found: $BIN" >&2
    echo "build it first: cargo build --release" >&2
    exit 1
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/unify-explorer"
cp "$ROOT/packaging/macos/Info.plist" "$APP/Contents/Info.plist"

# Icon: build an .iconset from the generated PNGs, then iconutil.
ICONSET=$(mktemp -d)/unify-explorer.iconset
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
    src="$ROOT/assets/icons/unify-explorer-$size.png"
    [ -f "$src" ] && cp "$src" "$ICONSET/icon_${size}x${size}.png"
    double=$((size * 2))
    src2="$ROOT/assets/icons/unify-explorer-$double.png"
    [ -f "$src2" ] && cp "$src2" "$ICONSET/icon_${size}x${size}@2x.png"
done
if command -v iconutil >/dev/null 2>&1; then
    iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/unify-explorer.icns"
else
    echo "warning: iconutil not found (not on macOS?); bundle has no icon" >&2
fi
rm -rf "$(dirname "$ICONSET")"

echo "created $APP"
echo "note: unsigned. For distribution: codesign --deep --options runtime \\"
echo "  --sign 'Developer ID Application: ...' \"$APP\" && notarize."

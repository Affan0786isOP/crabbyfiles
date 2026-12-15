#!/bin/sh
# Package the macOS distribution zip: CrabbyFiles.app +
# INSTALL-MACOS.md + LICENSE, and print its SHA-256 line in
# SHA256SUMS.txt format for the GitHub release.
#
# Usage:
#   packaging/macos/package-zip.sh [path-to-binary] [arch]
#
# Defaults: target/release/crabbyfiles, arch from `uname -m`
# (arm64 on Apple Silicon / macos CI runners, x86_64 on Intel).
# The binary may be a native build or the crabbyfiles-macos CI
# artifact repackaged from Linux. Output:
#   dist/crabbyfiles-macos-<arch>.zip
# Unsigned/unnotarized until Developer ID signing exists.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${1:-"$ROOT/target/release/crabbyfiles"}
ARCH=${2:-$(uname -m)}
case "$ARCH" in
    arm64|x86_64) ;;
    *) echo "unsupported arch: $ARCH (expected arm64 or x86_64; pass it explicitly when repackaging a CI binary)" >&2; exit 1 ;;
esac
DIST="$ROOT/dist"
STAGE="$DIST/crabbyfiles-macos-$ARCH"

command -v zip >/dev/null 2>&1 || { echo "zip not found in PATH" >&2; exit 1; }

rm -rf "$STAGE"
mkdir -p "$STAGE"
"$ROOT/packaging/macos/make-app.sh" "$BIN" "$STAGE"
cp "$ROOT/packaging/macos/INSTALL-MACOS.md" "$STAGE/"
cp "$ROOT/LICENSE" "$STAGE/"

chmod -R a+rX "$STAGE"
ZIP="$DIST/crabbyfiles-macos-$ARCH.zip"
rm -f "$ZIP"
# -X: no extra host attributes; unix exec bit on the app binary
# is stored in the entry permissions and restored by unzip/Finder.
(cd "$STAGE" && zip -qrX "$ZIP" CrabbyFiles.app INSTALL-MACOS.md LICENSE)
rm -rf "$STAGE"

echo "Wrote $ZIP"
if command -v sha256sum >/dev/null 2>&1; then
    (cd "$DIST" && sha256sum "crabbyfiles-macos-$ARCH.zip")
elif command -v shasum >/dev/null 2>&1; then
    (cd "$DIST" && shasum -a 256 "crabbyfiles-macos-$ARCH.zip")
fi
echo "Add that line to the release SHA256SUMS.txt."

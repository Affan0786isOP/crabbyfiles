#!/usr/bin/env bash
# Build CrabbyFiles for Windows (cross from Linux) and zip the
# portable distribution: crabbyfiles.exe + crabby_shell.dll side
# by side (the DLL is the Explorer thumbnail-provider COM
# server; without it beside the exe the Settings thumbnail
# toggle stays disabled), plus README and docs.
#
# Output: dist/crabbyfiles-<version>-windows-x64.zip
# Requires: cargo with the x86_64-pc-windows-gnu target and a
# mingw-w64 linker (x86_64-w64-mingw32-gcc), plus `zip`.
# On Windows itself, use package-zip.ps1 instead.
#
# Env: VERSION overrides the version in crates/app/Cargo.toml;
#      SKIP_BUILD=1 packages existing build outputs.
set -euo pipefail

if [ "$#" -ne 0 ]; then
    echo "usage: package-zip.sh  (no arguments; env: VERSION, SKIP_BUILD)" >&2
    exit 2
fi
case "${SKIP_BUILD:-0}" in
    0|1) ;;
    *) echo "SKIP_BUILD must be unset, 0, or 1" >&2; exit 2 ;;
esac

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
target="x86_64-pc-windows-gnu"
release_dir="$repo_root/target/$target/release"
dist_dir="$repo_root/dist"

# Bounded, regular-file-only read: a fifo Cargo.toml would
# hang the packager forever and a huge one would load whole.
# Oversize refuses outright instead of parsing a truncated
# prefix. Symlink-to-regular is followed, as before.
bounded_read() { # path cap -> stdout; rc1 unusable/oversize
    [ -f "$1" ] || return 1
    _size=$(wc -c < "$1" 2>/dev/null | tr -d ' \t')
    case "$_size" in ''|*[!0-9]*) return 1 ;; esac
    [ "$_size" -le "$2" ] || return 1
    head -c "$2" "$1" 2>/dev/null
}
version="${VERSION:-}"
if [ -z "$version" ]; then
    cargo_text="$(bounded_read "$repo_root/crates/app/Cargo.toml" 65536)" || {
        echo "could not read crates/app/Cargo.toml (missing, not a regular file, or over 65536 bytes); set VERSION" >&2
        exit 1
    }
    version="$(printf '%s\n' "$cargo_text" \
        | sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' \
        | head -n 1)"
fi
[ -n "$version" ] || { echo "could not parse version from crates/app/Cargo.toml; set VERSION" >&2; exit 1; }
# The version names the stage dir that is rm -rf'd below, so it
# must be a plain version, never a path.
if ! printf '%s' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-.+][0-9A-Za-z.-]+)?$' \
        || [ "${#version}" -gt 64 ]; then
    echo "invalid version '$version' (want e.g. 0.2.0 or 0.2.0-rc1)" >&2
    exit 2
fi

# The stage dir under dist/ is rm -rf-deleted and rewritten:
# a planted dist/ symlink in a checkout would delete the
# same-named stage dir inside its target and write the zip
# there. Refuse a symlinked/non-directory dist/ and a
# symlinked stage dir before anything is built or removed
# (same guard as packaging/macos/package-zip.sh).
stage_name="crabbyfiles-$version-windows-x64"
if [ -L "$dist_dir" ] || { [ -e "$dist_dir" ] && [ ! -d "$dist_dir" ]; }; then
    echo "refusing to package into $dist_dir: not a plain directory" >&2
    exit 2
fi
if [ -L "$dist_dir/$stage_name" ]; then
    echo "refusing to package into $dist_dir/$stage_name: symlink" >&2
    exit 2
fi

# Staged text inputs must be regular files before anything is
# built or removed: cp of a fifo LICENSE/README/doc would hang
# the packager forever, after the stage dir was already rm -rf'd.
for file in LICENSE README.md docs/USER_GUIDE.md \
        docs/SHELL_INTEGRATION.md; do
    if [ ! -f "$repo_root/$file" ]; then
        echo "missing or not a regular file: $repo_root/$file" >&2
        exit 1
    fi
done

if [ "${SKIP_BUILD:-0}" != "1" ]; then
    (cd "$repo_root" && cargo build --release --target "$target" \
        -p crabbyfiles -p crabby-shell-dll)
fi

for file in crabbyfiles.exe crabby_shell.dll; do
    if [ ! -f "$release_dir/$file" ]; then
        echo "missing $release_dir/$file" >&2
        echo "build first: cargo build --release --target $target -p crabbyfiles -p crabby-shell-dll" >&2
        exit 1
    fi
done
command -v zip >/dev/null || { echo "zip not found in PATH" >&2; exit 1; }

stage_dir="$dist_dir/$stage_name"
rm -rf "$stage_dir"
mkdir -p "$stage_dir/docs"

cp "$release_dir/crabbyfiles.exe" "$stage_dir/"
cp "$release_dir/crabby_shell.dll" "$stage_dir/"
cp "$repo_root/LICENSE" "$stage_dir/"
cp "$repo_root/README.md" "$stage_dir/"
cp "$repo_root/docs/USER_GUIDE.md" "$stage_dir/docs/"
cp "$repo_root/docs/SHELL_INTEGRATION.md" "$stage_dir/docs/"

zip_path="$dist_dir/$stage_name.zip"
rm -f "$zip_path"
(cd "$dist_dir" && zip -qr "$zip_path" "$stage_name")
# Remove the stage dir like the linux/macos twins: dist/ is
# the release directory verify-release.sh checks, and a
# leftover stage dir reads as an unlisted asset there.
rm -rf "$stage_dir"

echo "Wrote $zip_path"
echo "Contents: crabbyfiles.exe, crabby_shell.dll (keep them side by side), LICENSE, README.md, docs/"
if command -v sha256sum >/dev/null; then
    (cd "$dist_dir" && sha256sum "$stage_name.zip")
    echo "Add that line to the release SHA256SUMS.txt."
fi

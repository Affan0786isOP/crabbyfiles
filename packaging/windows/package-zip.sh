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
#      SKIP_BUILD=1 packages existing build outputs;
#      CRABBY_ALLOW_STUB_BINARIES=1 (dry-run/tests ONLY) permits
#      packaging stub binaries: without it a
#      .crabby-stub-binaries marker in the release dir, or an
#      exe/DLL that is not a PE32+ x86-64 image, refuses.
set -euo pipefail

if [ "$#" -ne 0 ]; then
    echo "usage: package-zip.sh  (no arguments; env: VERSION, SKIP_BUILD, CRABBY_ALLOW_STUB_BINARIES)" >&2
    exit 2
fi
case "${SKIP_BUILD:-0}" in
    0|1) ;;
    *) echo "SKIP_BUILD must be unset, 0, or 1" >&2; exit 2 ;;
esac
case "${CRABBY_ALLOW_STUB_BINARIES:-0}" in
    0|1) ;;
    *) echo "CRABBY_ALLOW_STUB_BINARIES must be unset, 0, or 1" >&2; exit 2 ;;
esac
ALLOW_STUB="${CRABBY_ALLOW_STUB_BINARIES:-0}"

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

# A .crabby-stub-binaries marker (build-installer.ps1 stub mode)
# means the release dir holds where.exe copies: zipping those as
# a release would ship stubs under a publishable name. Refuse
# unless the caller explicitly opted into stub packaging
# (release dry-run / tests). Checked before building.
if [ "$ALLOW_STUB" != "1" ] && [ -e "$release_dir/.crabby-stub-binaries" ]; then
    echo "refusing to package: $release_dir/.crabby-stub-binaries exists (stub binaries, not a release; rebuild real binaries and delete the marker, or set CRABBY_ALLOW_STUB_BINARIES=1 for a dry-run)" >&2
    exit 1
fi
if [ "$ALLOW_STUB" = "1" ]; then
    echo "warning: CRABBY_ALLOW_STUB_BINARIES=1: stub/format checks skipped; this zip is NOT a release" >&2
fi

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
# PE32+ x86-64 gate: MZ magic, PE signature at e_lfanew, and
# COFF machine 0x8664. A text/script/ARM/wrong-format file named
# .exe/.dll must not ship in a windows-x64 zip. Bounded header
# reads only. Skipped only under the stub escape above.
check_pe_x64() { # path
    _path=$1
    _hdr=$(od -An -v -tu1 -N 64 "$_path" 2>/dev/null) || return 1
    # shellcheck disable=SC2086
    set -- $_hdr
    [ "$#" -ge 64 ] || return 1
    [ "$1" = 77 ] && [ "$2" = 90 ] || return 1
    eval "_b1=\${61} _b2=\${62} _b3=\${63} _b4=\${64}"
    _off=$((_b1 + _b2 * 256 + _b3 * 65536 + _b4 * 16777216))
    [ "$_off" -ge 64 ] && [ "$_off" -le 1048576 ] || return 1
    _pe=$(dd if="$_path" bs=1 skip="$_off" count=6 2>/dev/null \
        | od -An -v -tu1) || return 1
    # shellcheck disable=SC2086
    set -- $_pe
    [ "$#" -eq 6 ] || return 1
    [ "$1" = 80 ] && [ "$2" = 69 ] && [ "$3" = 0 ] && [ "$4" = 0 ] || return 1
    [ "$5" = 100 ] && [ "$6" = 134 ]
}
if [ "$ALLOW_STUB" != "1" ]; then
    for file in crabbyfiles.exe crabby_shell.dll; do
        if ! check_pe_x64 "$release_dir/$file"; then
            echo "refusing to package: $release_dir/$file is not a PE32+ x86-64 image (stub or wrong-arch binary?)" >&2
            exit 1
        fi
    done
fi
command -v zip >/dev/null || { echo "zip not found in PATH" >&2; exit 1; }

stage_dir="$dist_dir/$stage_name"
# Stage cleanup on failure: once this run has removed/recreated
# the stage dir, any later failure (cp, zip, signal) must not
# leave it in dist/, where verify-release.sh reads it as an
# unlisted asset. Armed only after our own rm -rf so preflight
# refusals leave a pre-existing stage dir untouched.
stage_created=0
cleanup_stage() {
    _rc=$?
    if [ "$stage_created" = 1 ]; then rm -rf "$stage_dir"; fi
    exit "$_rc"
}
trap cleanup_stage EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
rm -rf "$stage_dir"
stage_created=1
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
stage_created=0

echo "Wrote $zip_path"
echo "Contents: crabbyfiles.exe, crabby_shell.dll (keep them side by side), LICENSE, README.md, docs/"
if command -v sha256sum >/dev/null; then
    (cd "$dist_dir" && sha256sum "$stage_name.zip")
    echo "Add that line to the release SHA256SUMS.txt."
fi

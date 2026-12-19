#!/usr/bin/env bash
# Regenerate the checked-in ring-3 init ELFs from assembly source.
#
# The .elf files are checked in (and embedded into BOOTX64.EFI via
# include_bytes!) so the QEMU smoke test needs no assembler; this
# script is how they were made and how to remake them after editing
# user/*.S. Requires GNU as/ld (binutils). Output is deterministic
# (--build-id=none); re-running on unchanged sources must produce
# identical bytes — verify with `git diff --stat` afterwards.
#
# Takes no arguments. Each ELF is linked to a temp file in the user
# directory and renamed over the checked-in file only on success, so
# a failed build never truncates the checked-in ELF, and a symlinked
# output path is replaced itself rather than followed.
set -eu
set -o pipefail

if [ "$#" -ne 0 ]; then
    echo "usage: $0  (no arguments)" >&2
    exit 2
fi
for tool in as ld; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: GNU $tool not found (install binutils)" >&2
        exit 2
    fi
done

# Resolve symlinks so invoking through a link still rebuilds the
# ELFs next to the real script, not whatever tree the link sits in.
SCRIPT_PATH="$0"
if command -v readlink >/dev/null 2>&1; then
    resolved="$(readlink -f "$0" 2>/dev/null || true)"
    [ -n "$resolved" ] && SCRIPT_PATH="$resolved"
fi
cd "$(dirname "$SCRIPT_PATH")/../crates/crabby-boot-uefi/user"

TMP_DIRS=""
cleanup() {
    # Only ever removes temp dirs this script created via mktemp.
    for d in $TMP_DIRS; do
        rm -rf "$d"
    done
}
trap cleanup EXIT

build() {
    # $1 = output, $2 = source, rest = extra as flags
    out="$1"; src="$2"; shift 2
    if [ ! -f "$src" ] || [ -L "$src" ]; then
        echo "error: source $src missing or a symlink; refusing" >&2
        exit 1
    fi
    # Canonical object/output names inside a temp dir: ld embeds
    # the object basename in .strtab, so a randomized temp filename
    # would change the ELF bytes and break the determinism claim
    # above (verified: temp-dir + canonical names is byte-identical
    # to the checked-in ELFs; randomized names are not).
    tmpdir="$(mktemp -d "./.${out%.elf}-build.XXXXXX")"
    TMP_DIRS="$TMP_DIRS $tmpdir"
    as --64 "$@" -o "$tmpdir/${out%.elf}.o" "$src"
    ld -nostdlib -static -z noexecstack --build-id=none \
        -T user.ld -o "$tmpdir/$out" "$tmpdir/${out%.elf}.o"
    chmod 755 "$tmpdir/$out"
    mv -f "$tmpdir/$out" "$out"
    rm -rf "$tmpdir"
    echo "built $out ($(stat -c%s "$out") bytes)"
}

build init-a.elf init.S --defsym CHAR=65 --defsym EXIT_CODE=11
build init-b.elf init.S --defsym CHAR=66 --defsym EXIT_CODE=22
build rogue.elf rogue.S

#!/usr/bin/env bash
# Regenerate the checked-in ring-3 init ELFs from assembly source.
#
# The .elf files are checked in (and embedded into BOOTX64.EFI via
# include_bytes!) so the QEMU smoke test needs no assembler; this
# script is how they were made and how to remake them after editing
# user/*.S. Requires GNU as/ld (binutils). Output is deterministic
# for a given binutils version (--build-id=none, canonical object
# names); re-running on unchanged sources must produce identical
# bytes — verify with `git diff --stat` afterwards. A binutils
# upgrade may legitimately change the bytes; that diff is then the
# review surface, not a silent drift.
#
# Takes no arguments (exit 2 on arguments or missing/non-GNU
# tools; exit 1 on a build/input failure). All inputs are checked
# before anything is built, all three ELFs are staged in temp
# dirs and sanity-checked (ELF magic, size cap), and only then
# renamed over the checked-in files — so a failure partway never
# leaves a mixed set (new init-a beside stale rogue), a failed
# build never truncates a checked-in ELF, a symlinked output file
# is replaced itself rather than followed, and an output that is
# a directory or a symlink to a directory is refused (plain
# `mv file dir` would move the ELF *inside* it and still claim
# success). Offline regression tests: scripts/test-scripts.sh.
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
    # A non-GNU as/ld (e.g. LLVM's) accepts different flags and
    # emits different bytes; refuse up front instead of producing
    # a silently different checked-in ELF.
    if ! "$tool" --version 2>/dev/null | head -n 1 | grep -q 'GNU'; then
        echo "error: $tool is not GNU binutils (install binutils)" >&2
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
KERNEL_DIR="$(dirname "$SCRIPT_PATH")/.."
# The directories below the (already symlink-resolved) script must
# be real directories: a symlinked crates/ or user/ would redirect
# the checked-in ELF writes outside this tree.
for d in "$KERNEL_DIR/crates" "$KERNEL_DIR/crates/crabby-boot-uefi" \
         "$KERNEL_DIR/crates/crabby-boot-uefi/user"; do
    if [ ! -d "$d" ] || [ -L "$d" ]; then
        echo "error: $d missing or a symlink; refusing" >&2
        exit 1
    fi
done
cd "$KERNEL_DIR/crates/crabby-boot-uefi/user"

# Preflight every input and output before building anything.
for src in init.S rogue.S user.ld; do
    if [ ! -f "$src" ] || [ -L "$src" ]; then
        echo "error: source $src missing or a symlink; refusing" >&2
        exit 1
    fi
done
for out in init-a.elf init-b.elf rogue.elf; do
    # -d follows symlinks, so this also catches symlink-to-dir.
    if [ -d "$out" ]; then
        echo "error: output $out is a directory; refusing" >&2
        exit 1
    fi
done

TMP_DIRS=""
cleanup() {
    # Only ever removes temp dirs this script created via mktemp
    # (fixed-shape relative names, no spaces, so word splitting
    # the list is safe). rm -rf on a path swapped for a symlink
    # removes the link, not its target.
    for d in $TMP_DIRS; do
        rm -rf "$d"
    done
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

# Stage one ELF in its temp dir; sets STAGED_PATH. Renaming
# happens only after all three stage successfully (below). Not
# run in a command substitution: that subshell would lose the
# TMP_DIRS updates the cleanup trap relies on.
stage() {
    # $1 = output, $2 = source, rest = extra as flags
    out="$1"; src="$2"; shift 2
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
    # Sanity before this can replace a checked-in file: ELF magic
    # and a size cap (the real images are ~5 KiB; 1 MiB is generous
    # headroom). A truncated or wrong-format artifact must fail
    # here, not at include_bytes!/boot time.
    magic="$(head -c 4 "$tmpdir/$out" | od -An -tx1 | tr -d ' \n')"
    if [ "$magic" != "7f454c46" ]; then
        echo "error: staged $out is not an ELF file (magic $magic)" >&2
        exit 1
    fi
    size="$(wc -c < "$tmpdir/$out" | tr -d ' ')"
    if [ "$size" -eq 0 ] || [ "$size" -gt 1048576 ]; then
        echo "error: staged $out is $size bytes (allowed 1..1048576)" >&2
        exit 1
    fi
    chmod 755 "$tmpdir/$out"
    STAGED_PATH="$tmpdir/$out"
}

stage init-a.elf init.S --defsym CHAR=65 --defsym EXIT_CODE=11; STAGED_A="$STAGED_PATH"
stage init-b.elf init.S --defsym CHAR=66 --defsym EXIT_CODE=22; STAGED_B="$STAGED_PATH"
stage rogue.elf rogue.S; STAGED_R="$STAGED_PATH"

# All three staged and checked: now rename them into place. Each
# rename is same-directory (atomic); a crash between renames can
# still mix versions, but no build failure can.
for staged in "$STAGED_A" "$STAGED_B" "$STAGED_R"; do
    out="$(basename "$staged")"
    mv -f "$staged" "$out"
    echo "built $out ($(wc -c < "$out" | tr -d ' ') bytes)"
done

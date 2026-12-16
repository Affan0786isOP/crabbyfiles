#!/usr/bin/env bash
# Regenerate the checked-in ring-3 init ELFs from assembly source.
#
# The .elf files are checked in (and embedded into BOOTX64.EFI via
# include_bytes!) so the QEMU smoke test needs no assembler; this
# script is how they were made and how to remake them after editing
# user/*.S. Requires GNU as/ld (binutils). Output is deterministic
# (--build-id=none); re-running on unchanged sources must produce
# identical bytes — verify with `git diff --stat` afterwards.
set -eu
cd "$(dirname "$0")/../crates/crabby-boot-uefi/user"

build() {
    # $1 = output, $2 = source, rest = extra as flags
    out="$1"; src="$2"; shift 2
    as --64 "$@" -o "${out%.elf}.o" "$src"
    ld -nostdlib -static -z noexecstack --build-id=none \
        -T user.ld -o "$out" "${out%.elf}.o"
    rm -f "${out%.elf}.o"
    echo "built $out ($(stat -c%s "$out") bytes)"
}

build init-a.elf init.S --defsym CHAR=65 --defsym EXIT_CODE=11
build init-b.elf init.S --defsym CHAR=66 --defsym EXIT_CODE=22
build rogue.elf rogue.S

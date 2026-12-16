#!/usr/bin/env bash
# QEMU/OVMF boot smoke test for the Crabby kernel prototype.
#
# Builds BOOTX64.EFI, stages it on a FAT ESP directory, boots it
# under QEMU with OVMF firmware, captures the serial log, and
# passes only if the kernel reaches CRABBY-KERNEL-HELLO-OK.
# The kernel halts forever by design, so QEMU is killed by timeout;
# the serial marker, not QEMU's exit code, is the verdict.
#
# Requirements: cargo + x86_64-unknown-uefi target
#   (rustup target add x86_64-unknown-uefi),
# qemu-system-x86_64, OVMF firmware (Debian/Ubuntu: apt install
# qemu-system-x86 ovmf). Override firmware paths with OVMF_CODE /
# OVMF_VARS if your distro puts them elsewhere.
set -u
cd "$(dirname "$0")/.."

export PATH="$HOME/.cargo/bin:$PATH"

if ! command -v qemu-system-x86_64 >/dev/null 2>&1; then
    echo "SKIP-FAIL: qemu-system-x86_64 not found (apt install qemu-system-x86 ovmf)" >&2
    exit 2
fi

OVMF_CODE="${OVMF_CODE:-}"
for candidate in \
    /usr/share/OVMF/OVMF_CODE_4M.fd \
    /usr/share/OVMF/OVMF_CODE.fd \
    /usr/share/qemu/OVMF.fd \
    /usr/share/edk2/x64/OVMF_CODE.fd; do
    if [ -z "$OVMF_CODE" ] && [ -f "$candidate" ]; then
        OVMF_CODE="$candidate"
    fi
done
if [ -z "$OVMF_CODE" ]; then
    echo "SKIP-FAIL: OVMF firmware not found; set OVMF_CODE=/path/to/OVMF_CODE.fd" >&2
    exit 2
fi

echo "== building BOOTX64.EFI =="
cargo build --release -p crabby-boot-uefi --target x86_64-unknown-uefi || exit 1

ESP_DIR="$(mktemp -d)"
LOG="$(mktemp)"
trap 'rm -rf "$ESP_DIR" "$LOG"' EXIT
mkdir -p "$ESP_DIR/EFI/BOOT"
cp target/x86_64-unknown-uefi/release/crabby-boot-uefi.efi "$ESP_DIR/EFI/BOOT/BOOTX64.EFI"

echo "== booting under QEMU/OVMF (serial log follows) =="
# OVMF as pflash (split CODE/VARS; the 4M images do not load via
# -bios). VARS is copied so the test never mutates the system copy.
# The fallback \EFI\BOOT\BOOTX64.EFI path is booted automatically.
# The FAT drive is QEMU's virtual VFAT ESP.
OVMF_VARS_SRC="${OVMF_VARS:-$(dirname "$OVMF_CODE")/$(basename "$OVMF_CODE" | sed 's/CODE/VARS/')}"
cp "$OVMF_VARS_SRC" "$ESP_DIR/OVMF_VARS.fd"
timeout 30 qemu-system-x86_64 \
    -machine q35 \
    -m 256M \
    -drive "if=pflash,format=raw,readonly=on,file=$OVMF_CODE" \
    -drive "if=pflash,format=raw,file=$ESP_DIR/OVMF_VARS.fd" \
    -drive "format=raw,file=fat:rw:$ESP_DIR" \
    -serial "file:$LOG" \
    -debugcon "file:$LOG.debugcon" \
    -global isa-debugcon.iobase=0xE9 \
    -display none \
    -no-reboot || true
cat "$LOG"
rm -f "$LOG.debugcon"

if grep -q "CRABBY-KERNEL-HELLO-OK" "$LOG"; then
    echo "PASS: kernel hello reached (CRABBY-KERNEL-HELLO-OK)"
    exit 0
fi
echo "FAIL: CRABBY-KERNEL-HELLO-OK not seen in serial log" >&2
exit 1

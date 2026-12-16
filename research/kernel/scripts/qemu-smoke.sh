#!/usr/bin/env bash
# QEMU/OVMF boot smoke test for the Crabby kernel prototype.
#
# Builds BOOTX64.EFI, stages it on a FAT ESP directory, boots it
# under QEMU with OVMF firmware (q35 + virtio-blk + virtio-net +
# NVMe devices attached), captures the serial log, and passes
# only if the kernel reaches every marker: PCI-OK (enumeration),
# VIRTIO-PROBE-OK, NVME-PROBE-OK, HEAP-OK, SCHED-OK (cooperative
# tasks), USER-OK/ELF-OK/SYSCALL-OK/PREEMPT-OK (ring-3 ELF
# processes, int 0x80 syscalls, timer preemption, rogue kill),
# CPU-IRQ-OK (own GDT/IDT/TSS, paging + guarded stack,
# exception self-tests, APIC timer, PS/2 keyboard IRQ decoded),
# and HELLO-OK. The virtio/NVMe devices are probe targets only;
# the kernel does not operate them (no DMA policy grant).
# The key press is injected through the QEMU monitor (sendkey)
# after the kernel prints CRABBY-KERNEL-IRQ-READY. The kernel halts
# forever by design, so QEMU is killed once the verdict marker is
# seen (or on timeout); the serial markers, not QEMU's exit code,
# are the verdict.
#
# Requirements: cargo + x86_64-unknown-uefi target
#   (rustup target add x86_64-unknown-uefi),
# qemu-system-x86_64, OVMF firmware (Debian/Ubuntu: apt install
# qemu-system-x86 ovmf), python3 (monitor key injection).
# Override firmware paths with OVMF_CODE / OVMF_VARS if your distro
# puts them elsewhere.
set -u
cd "$(dirname "$0")/.."

export PATH="$HOME/.cargo/bin:$PATH"

if ! command -v qemu-system-x86_64 >/dev/null 2>&1; then
    echo "SKIP-FAIL: qemu-system-x86_64 not found (apt install qemu-system-x86 ovmf)" >&2
    exit 2
fi
if ! command -v python3 >/dev/null 2>&1; then
    echo "SKIP-FAIL: python3 not found (needed for monitor sendkey)" >&2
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
IMG_DIR="$(mktemp -d)"
LOG="$(mktemp)"
MON="$ESP_DIR/monitor.sock"
QEMU_PID=""
cleanup() {
    if [ -n "$QEMU_PID" ]; then
        kill "$QEMU_PID" 2>/dev/null || true
        wait "$QEMU_PID" 2>/dev/null || true
    fi
    rm -rf "$ESP_DIR" "$IMG_DIR" "$LOG" "$LOG.debugcon"
}
trap cleanup EXIT
mkdir -p "$ESP_DIR/EFI/BOOT"
cp target/x86_64-unknown-uefi/release/crabby-boot-uefi.efi "$ESP_DIR/EFI/BOOT/BOOTX64.EFI" || exit 1

echo "== booting under QEMU/OVMF (serial log follows) =="
# OVMF as pflash (split CODE/VARS; the 4M images do not load via
# -bios). VARS is copied so the test never mutates the system copy.
# The fallback \EFI\BOOT\BOOTX64.EFI path is booted automatically.
# The FAT drive is QEMU's virtual VFAT ESP. The monitor socket is
# how the smoke test presses a key on the emulated PS/2 keyboard.
OVMF_VARS_SRC="${OVMF_VARS:-$(dirname "$OVMF_CODE")/$(basename "$OVMF_CODE" | sed 's/CODE/VARS/')}"
cp "$OVMF_VARS_SRC" "$ESP_DIR/OVMF_VARS.fd" || exit 1
# Probe-target device images (contents never read by the kernel;
# probe is register-level only). Kept outside the ESP so firmware
# does not see them as filesystems.
truncate -s 16M "$IMG_DIR/virtio-blk.img" || exit 1
truncate -s 16M "$IMG_DIR/nvme.img" || exit 1
qemu-system-x86_64 \
    -machine q35 \
    -m 256M \
    -drive "file=$IMG_DIR/virtio-blk.img,format=raw,if=none,id=vd0" \
    -device virtio-blk-pci,drive=vd0 \
    -netdev user,id=net0 \
    -device virtio-net-pci,netdev=net0 \
    -drive "file=$IMG_DIR/nvme.img,format=raw,if=none,id=nv0" \
    -device nvme,drive=nv0,serial=crabby-nvme0 \
    -drive "if=pflash,format=raw,readonly=on,file=$OVMF_CODE" \
    -drive "if=pflash,format=raw,file=$ESP_DIR/OVMF_VARS.fd" \
    -drive "format=raw,file=fat:rw:$ESP_DIR" \
    -serial "file:$LOG" \
    -debugcon "file:$LOG.debugcon" \
    -global isa-debugcon.iobase=0xE9 \
    -monitor "unix:$MON,server,nowait" \
    -display none \
    -no-reboot &
QEMU_PID=$!

# Wait for IRQ-READY, then sendkey 'a' every 1.5 s until the kernel
# reports CPU-IRQ-OK (or a FAIL marker / overall timeout).
python3 - "$LOG" "$MON" <<'PYEOF'
import socket, sys, time

log_path, mon_path = sys.argv[1], sys.argv[2]
# Generous deadline: TCG on a loaded host can take over a minute
# just to get through OVMF; the loop exits as soon as the marker
# appears, so this only bounds genuine hangs.
deadline = time.time() + 180
sock = None
last_send = 0.0

def log_text():
    try:
        with open(log_path, "rb") as f:
            return f.read().decode("utf-8", "replace")
    except OSError:
        return ""

while time.time() < deadline:
    text = log_text()
    if "CRABBY-KERNEL-CPU-IRQ-OK" in text:
        sys.exit(0)
    if "CRABBY-KERNEL-FAIL" in text or "CRABBY-KERNEL-EXCEPTION" in text \
            or "CRABBY-KERNEL-PANIC" in text:
        sys.exit(1)
    if "CRABBY-KERNEL-IRQ-READY" in text and time.time() - last_send >= 1.5:
        try:
            if sock is None:
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                sock.settimeout(2)
                sock.connect(mon_path)
                sock.recv(4096)  # monitor banner/prompt
            sock.sendall(b"sendkey a\n")
            last_send = time.time()
        except OSError:
            sock = None
    time.sleep(0.2)
sys.exit(1)
PYEOF
INJECT_STATUS=$?

kill "$QEMU_PID" 2>/dev/null || true
wait "$QEMU_PID" 2>/dev/null || true
QEMU_PID=""
cat "$LOG"

MISSING=""
for marker in CRABBY-KERNEL-PCI-OK CRABBY-KERNEL-VIRTIO-PROBE-OK \
              CRABBY-KERNEL-NVME-PROBE-OK CRABBY-KERNEL-HEAP-OK \
              CRABBY-KERNEL-SCHED-OK CRABBY-KERNEL-USER-OK \
              CRABBY-KERNEL-ELF-OK CRABBY-KERNEL-SYSCALL-OK \
              CRABBY-KERNEL-PREEMPT-OK CRABBY-KERNEL-CPU-IRQ-OK \
              CRABBY-KERNEL-HELLO-OK; do
    grep -q "$marker" "$LOG" || MISSING="$MISSING $marker"
done
if [ -z "$MISSING" ]; then
    echo "PASS: PCI enum + virtio/NVMe probe + heap + sched + userspace ELF/syscall/preempt + GDT/IDT/paging/stack + APIC timer + PS/2 IRQ verified"
    exit 0
fi
echo "FAIL: missing markers:$MISSING (injector status $INJECT_STATUS)" >&2
exit 1

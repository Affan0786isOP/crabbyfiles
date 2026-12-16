#!/usr/bin/env bash
# QEMU/OVMF boot smoke test for the Crabby kernel prototype.
#
# Builds BOOTX64.EFI, stages it on a FAT ESP directory, boots it
# under QEMU with OVMF firmware, captures the serial log, and
# passes only if the kernel reaches CRABBY-KERNEL-CPU-IRQ-OK:
# own GDT/IDT/TSS, own paging + guarded stack, exception
# self-tests, APIC timer ticking, and a PS/2 keyboard IRQ decoded.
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
LOG="$(mktemp)"
MON="$ESP_DIR/monitor.sock"
QEMU_PID=""
cleanup() {
    if [ -n "$QEMU_PID" ]; then
        kill "$QEMU_PID" 2>/dev/null || true
        wait "$QEMU_PID" 2>/dev/null || true
    fi
    rm -rf "$ESP_DIR" "$LOG" "$LOG.debugcon"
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
qemu-system-x86_64 \
    -machine q35 \
    -m 256M \
    -nic none \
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

if grep -q "CRABBY-KERNEL-CPU-IRQ-OK" "$LOG" && grep -q "CRABBY-KERNEL-HELLO-OK" "$LOG"; then
    echo "PASS: own GDT/IDT/paging/stack + APIC timer + PS/2 IRQ verified (CRABBY-KERNEL-CPU-IRQ-OK)"
    exit 0
fi
echo "FAIL: CRABBY-KERNEL-CPU-IRQ-OK not seen in serial log (injector status $INJECT_STATUS)" >&2
exit 1

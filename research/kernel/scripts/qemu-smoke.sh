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
# puts them elsewhere. Takes no arguments. Exit 2 = a requirement
# is missing or an input path is unusable (nothing was tested);
# exit 1 = built/booted but the verdict failed (a required marker
# missing, duplicated, or out of kernel-emission order as an exact
# serial line, an oversize/unmeasurable serial log, or a
# FAIL/PANIC/EXCEPTION/NO-KEY marker present even if every OK
# marker also appeared);
# exit 0 = PASS. Firmware/EFI inputs and the serial log are size-
# capped: a hostile or runaway image/log must fail the test, not
# fill the disk or memory. Offline regression tests for this
# script's verdict logic: scripts/test-scripts.sh (stubbed
# cargo/QEMU; it does not boot anything and proves nothing about
# the kernel).
#
# Deliberately not `set -e`: the verdict flow must survive a
# nonzero injector/QEMU status to print the serial log and the
# missing-marker list. Every step whose failure would corrupt the
# verdict is checked explicitly instead.
set -u
set -o pipefail

if [ "$#" -ne 0 ]; then
    echo "usage: $0  (no arguments; OVMF_CODE/OVMF_VARS override firmware)" >&2
    exit 2
fi

# Resolve symlinks so invoking through a link still builds the
# workspace next to the real script.
SCRIPT_PATH="$0"
if command -v readlink >/dev/null 2>&1; then
    resolved="$(readlink -f "$0" 2>/dev/null || true)"
    [ -n "$resolved" ] && SCRIPT_PATH="$resolved"
fi
cd "$(dirname "$SCRIPT_PATH")/.." || exit 2
if [ ! -f Cargo.toml ] || [ ! -d crates/crabby-boot-uefi ]; then
    echo "SKIP-FAIL: not in the research/kernel workspace" >&2
    exit 2
fi

if [ -n "${HOME:-}" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi

for tool in qemu-system-x86_64 python3 cargo; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "SKIP-FAIL: $tool not found (apt install qemu-system-x86 ovmf; cargo via rustup)" >&2
        exit 2
    fi
done

# A missing UEFI target is a missing requirement (exit 2), not a
# build failure (exit 1): check before cargo gets a chance to fail
# with a less clear error. `rustc --print target-libdir` prints the
# would-be path even when the target is not installed, so test the
# directory. Skipped if rustc itself is absent (cargo will fail).
if command -v rustc >/dev/null 2>&1; then
    uefi_libdir="$(rustc --print target-libdir --target x86_64-unknown-uefi 2>/dev/null || true)"
    if [ -z "$uefi_libdir" ] || [ ! -d "$uefi_libdir" ]; then
        echo "SKIP-FAIL: x86_64-unknown-uefi target not installed (rustup target add x86_64-unknown-uefi)" >&2
        exit 2
    fi
fi

# Byte size of a regular file, following symlinks (firmware is
# commonly a symlink into /usr/share). GNU stat, BSD stat fallback;
# prints nothing on failure. Never `wc -c < file`: that reads the
# whole file, which is exactly the unbounded read the caps exist
# to prevent on a hostile multi-GiB input.
file_size() {
    stat -c%s "$1" 2>/dev/null || stat -f%z "$1" 2>/dev/null || true
}

# Refuse oversized inputs before copying/booting them. Real OVMF
# split images are 2-16 MiB and BOOTX64.EFI is ~142 KiB; 64 MiB is
# generous headroom, not a tight fit.
MAX_INPUT_BYTES=67108864
check_input_size() {
    # $1 = path, $2 = label, $3 = exit code on refusal
    size="$(file_size "$1")"
    case "$size" in
        ''|*[!0-9]*)
            echo "FAIL: cannot determine size of $2: $1" >&2
            exit "$3"
            ;;
    esac
    if [ "$size" -eq 0 ] || [ "$size" -gt "$MAX_INPUT_BYTES" ]; then
        echo "FAIL: $2 is $size bytes (allowed 1..$MAX_INPUT_BYTES): $1" >&2
        exit "$3"
    fi
}

# Split CODE/VARS pflash images only. A unified OVMF.fd (e.g.
# /usr/share/qemu/OVMF.fd) is a -bios image: deriving VARS from it
# by name substitution yields the same file, and booting it as
# split pflash does not work, so it is not a candidate.
OVMF_CODE="${OVMF_CODE:-}"
if [ -z "$OVMF_CODE" ]; then
    for candidate in \
        /usr/share/OVMF/OVMF_CODE_4M.fd \
        /usr/share/OVMF/OVMF_CODE.fd \
        /usr/share/edk2/x64/OVMF_CODE.fd; do
        if [ -f "$candidate" ]; then
            OVMF_CODE="$candidate"
            break
        fi
    done
fi
if [ -z "$OVMF_CODE" ] || [ ! -f "$OVMF_CODE" ] || [ ! -r "$OVMF_CODE" ]; then
    echo "SKIP-FAIL: OVMF CODE firmware not found/readable; set OVMF_CODE=/path/to/OVMF_CODE.fd" >&2
    exit 2
fi
OVMF_VARS_SRC="${OVMF_VARS:-}"
if [ -z "$OVMF_VARS_SRC" ]; then
    case "$(basename "$OVMF_CODE")" in
        *CODE*) OVMF_VARS_SRC="$(dirname "$OVMF_CODE")/$(basename "$OVMF_CODE" | sed 's/CODE/VARS/')" ;;
        *)
            echo "SKIP-FAIL: cannot derive OVMF_VARS from $OVMF_CODE; set OVMF_VARS explicitly" >&2
            exit 2
            ;;
    esac
fi
if [ ! -f "$OVMF_VARS_SRC" ] || [ ! -r "$OVMF_VARS_SRC" ]; then
    echo "SKIP-FAIL: OVMF VARS firmware not found/readable: $OVMF_VARS_SRC" >&2
    exit 2
fi
# String equality is not enough: a symlink or hardlink alias of
# CODE as VARS is the same wrong image. -ef compares device+inode.
if [ "$OVMF_VARS_SRC" = "$OVMF_CODE" ] || [ "$OVMF_VARS_SRC" -ef "$OVMF_CODE" ]; then
    echo "SKIP-FAIL: OVMF_CODE and OVMF_VARS are the same file; split images required" >&2
    exit 2
fi
check_input_size "$OVMF_CODE" "OVMF CODE firmware" 2
check_input_size "$OVMF_VARS_SRC" "OVMF VARS firmware" 2

echo "== building BOOTX64.EFI =="
cargo build --release -p crabby-boot-uefi --target x86_64-unknown-uefi || exit 1
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
EFI="$TARGET_DIR/x86_64-unknown-uefi/release/crabby-boot-uefi.efi"
if [ ! -f "$EFI" ]; then
    echo "FAIL: built image not found at $EFI" >&2
    exit 1
fi
# CARGO_TARGET_DIR is caller-controlled; whatever cargo left there
# (or a symlink planted there) is copied onto the ESP next, so cap
# it before the copy.
check_input_size "$EFI" "built BOOTX64.EFI" 1

ESP_DIR="$(mktemp -d)" || exit 1
IMG_DIR="$(mktemp -d)" || { rm -rf "$ESP_DIR"; exit 1; }
LOG="$(mktemp)" || { rm -rf "$ESP_DIR" "$IMG_DIR"; exit 1; }
MON="$ESP_DIR/monitor.sock"
QEMU_PID=""

# Paths interpolated into QEMU -drive/-serial/-monitor options are
# comma-separated option strings: a comma (or newline) in any of
# them (via TMPDIR or the firmware env overrides) would inject
# extra QEMU options. Refuse rather than quote-and-hope. Nothing
# has booted yet, so this is exit 2 (unusable input), not a verdict.
for p in "$ESP_DIR" "$IMG_DIR" "$LOG" "$OVMF_CODE"; do
    case "$p" in
        *,*|*"
"*)
            echo "SKIP-FAIL: path contains a comma/newline, cannot pass safely to QEMU: $p" >&2
            rm -rf "$ESP_DIR" "$IMG_DIR" "$LOG"
            exit 2
            ;;
    esac
done
# Unix socket paths are capped (~107 bytes); a deep TMPDIR would
# make sendkey silently never connect and burn the full timeout.
if [ "${#MON}" -gt 100 ]; then
    echo "SKIP-FAIL: monitor socket path too long (${#MON} chars); set a shorter TMPDIR" >&2
    rm -rf "$ESP_DIR" "$IMG_DIR" "$LOG"
    exit 2
fi

stop_qemu() {
    if [ -n "$QEMU_PID" ]; then
        kill "$QEMU_PID" 2>/dev/null || true
        # Bounded wait, then SIGKILL: a wedged QEMU must not hang
        # the smoke test (or its cleanup trap) forever.
        for _ in 1 2 3 4 5 6 7 8 9 10; do
            kill -0 "$QEMU_PID" 2>/dev/null || break
            sleep 0.5
        done
        kill -9 "$QEMU_PID" 2>/dev/null || true
        wait "$QEMU_PID" 2>/dev/null || true
        QEMU_PID=""
    fi
}
cleanup() {
    stop_qemu
    # ESP_DIR/IMG_DIR/LOG are mktemp-created above and verified
    # non-empty by construction; never rm -rf anything else.
    rm -rf "$ESP_DIR" "$IMG_DIR" "$LOG" "$LOG.debugcon"
}
trap cleanup EXIT
# Ctrl-C / SIGTERM must not orphan QEMU holding the ESP/monitor:
# run the same cleanup, then exit with the conventional codes.
# (cleanup is idempotent: QEMU_PID is cleared, rm -rf of already
# removed mktemp paths is a no-op; the EXIT trap re-running it is
# harmless.)
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

mkdir -p "$ESP_DIR/EFI/BOOT" || exit 1
cp "$EFI" "$ESP_DIR/EFI/BOOT/BOOTX64.EFI" || exit 1

echo "== booting under QEMU/OVMF (serial log follows) =="
# OVMF as pflash (split CODE/VARS; the 4M images do not load via
# -bios). VARS is copied so the test never mutates the system copy.
# The fallback \EFI\BOOT\BOOTX64.EFI path is booted automatically.
# The FAT drive is QEMU's virtual VFAT ESP. The monitor socket is
# how the smoke test presses a key on the emulated PS/2 keyboard.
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
# reports CPU-IRQ-OK (or a FAIL marker / QEMU exit / timeout).
python3 - "$LOG" "$MON" "$QEMU_PID" <<'PYEOF'
import os, socket, sys, time

log_path, mon_path, qemu_pid = sys.argv[1], sys.argv[2], int(sys.argv[3])
# Generous deadline: TCG on a loaded host can take over a minute
# just to get through OVMF; the loop exits as soon as the marker
# appears, so this only bounds genuine hangs. Monotonic clock: a
# wall-clock jump must not extend or shorten the bound.
deadline = time.monotonic() + 180
sock = None
last_send = 0.0

# Bounded, incremental log reading. The serial log is guest-
# controlled output: re-reading the whole file every poll is
# O(n^2) and unbounded in memory if the kernel spews. Read only
# new bytes (capped per poll), keep a small tail for marker
# search (markers are short; the tail overlaps polls so a marker
# split across reads is still seen), and fail outright past a
# total cap no honest boot log approaches.
MAX_LOG_BYTES = 16 * 1024 * 1024
offset = 0
tail = ""

def poll_log():
    global offset, tail
    try:
        size = os.path.getsize(log_path)
    except OSError:
        return tail
    if size > MAX_LOG_BYTES:
        print("FAIL: serial log exceeds %d bytes; refusing to "
              "keep reading a spewing guest" % MAX_LOG_BYTES,
              file=sys.stderr)
        sys.exit(1)
    if size < offset:  # truncated/rotated under us: start over
        offset = 0
        tail = ""
    if size > offset:
        try:
            with open(log_path, "rb") as f:
                f.seek(offset)
                chunk = f.read(min(size - offset, 262144))
        except OSError:
            return tail
        offset += len(chunk)
        tail = (tail + chunk.decode("utf-8", "replace"))[-65536:]
    return tail

def qemu_alive():
    try:
        os.kill(qemu_pid, 0)
    except OSError:
        return False
    return True

while time.monotonic() < deadline:
    text = poll_log()
    if "CRABBY-KERNEL-CPU-IRQ-OK" in text:
        sys.exit(0)
    if "CRABBY-KERNEL-FAIL" in text or "CRABBY-KERNEL-EXCEPTION" in text \
            or "CRABBY-KERNEL-PANIC" in text:
        sys.exit(1)
    if not qemu_alive():
        # QEMU died (bad firmware/device config): fail now with the
        # log instead of burning the whole deadline.
        sys.exit(1)
    if "CRABBY-KERNEL-IRQ-READY" in text and time.monotonic() - last_send >= 1.5:
        try:
            if sock is None:
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                sock.settimeout(2)
                sock.connect(mon_path)
                sock.recv(4096)  # monitor banner/prompt
            sock.sendall(b"sendkey a\n")
            last_send = time.monotonic()
        except OSError:
            if sock is not None:
                try:
                    sock.close()
                except OSError:
                    pass
            sock = None
    time.sleep(0.2)
sys.exit(1)
PYEOF
INJECT_STATUS=$?

stop_qemu
# Bounded log display: the log is guest-controlled and may be
# arbitrarily large (the injector caps its own reading, but QEMU
# keeps writing until stopped). Show head+tail past 1 MiB instead
# of cat-ing without limit.
LOG_SIZE="$(file_size "$LOG")"
LOG_SIZE_KNOWN=1
case "$LOG_SIZE" in
    ''|*[!0-9]*)
        LOG_SIZE=0
        LOG_SIZE_KNOWN=0
        ;;
esac
if [ "$LOG_SIZE_KNOWN" -eq 1 ] && [ "$LOG_SIZE" -le 1048576 ]; then
    cat "$LOG"
else
    if [ "$LOG_SIZE_KNOWN" -eq 1 ]; then
        echo "(serial log is $LOG_SIZE bytes; showing first/last 64 KiB)" >&2
    else
        echo "(serial log size unknown; showing first/last 64 KiB)" >&2
    fi
    head -c 65536 "$LOG"
    echo
    echo "(... truncated ...)"
    tail -c 65536 "$LOG"
    echo
fi

# Verdict. Markers must appear exactly once, in kernel-emission
# order, as exact serial lines (the kernel prints each OK marker
# alone on a CRLF line): a substring match would also accept
# CRABBY-KERNEL-PCI-OKAY, NOT-CRABBY-KERNEL-PCI-OK, or a marker
# quoted inside some other line, while presence-only matching
# would accept a forged/replayed log with markers duplicated or
# reversed. Marker names contain only [A-Z-], so they are safe as
# literal regex text. Do not grep an oversize or unmeasurable log
# at all: the cap is a verdict failure, not a reason to scan an
# unbounded guest-controlled file.
CR="$(printf '\r')"
MISSING=""
BAD=""
if [ "$LOG_SIZE_KNOWN" -ne 1 ]; then
    BAD="serial log size cannot be determined"
elif [ "$LOG_SIZE" -gt 16777216 ]; then
    BAD="serial log exceeds 16 MiB cap"
else
    previous_line=0
    for marker in CRABBY-KERNEL-PCI-OK CRABBY-KERNEL-VIRTIO-PROBE-OK \
                  CRABBY-KERNEL-NVME-PROBE-OK CRABBY-KERNEL-HEAP-OK \
                  CRABBY-KERNEL-SCHED-OK CRABBY-KERNEL-USER-OK \
                  CRABBY-KERNEL-ELF-OK CRABBY-KERNEL-SYSCALL-OK \
                  CRABBY-KERNEL-PREEMPT-OK CRABBY-KERNEL-CPU-IRQ-OK \
                  CRABBY-KERNEL-HELLO-OK; do
        count="$(grep -acE "^${marker}${CR}?$" "$LOG" || true)"
        case "$count" in
            ''|*[!0-9]*)
                BAD="${BAD:+$BAD; }cannot count marker $marker"
                continue
                ;;
        esac
        if [ "$count" -eq 0 ]; then
            MISSING="$MISSING $marker"
            continue
        fi
        if [ "$count" -ne 1 ]; then
            BAD="${BAD:+$BAD; }duplicate marker $marker ($count occurrences)"
        fi
        line="$(grep -anE "^${marker}${CR}?$" "$LOG" | head -n 1 | cut -d: -f1)"
        case "$line" in
            ''|*[!0-9]*)
                BAD="${BAD:+$BAD; }cannot locate marker $marker"
                continue
                ;;
        esac
        if [ "$line" -le "$previous_line" ]; then
            BAD="${BAD:+$BAD; }marker $marker out of order"
        else
            previous_line="$line"
        fi
    done
    # A failure marker anywhere in the log fails the run even if
    # every OK marker also appeared (e.g. panic after HELLO-OK, or
    # a FAIL line the injector saw but the old verdict ignored).
    # CPU-OK-NO-KEY alongside CPU-IRQ-OK is a contradictory log,
    # not a pass.
    if grep -aqE "^CRABBY-KERNEL-(FAIL|PANIC|EXCEPTION)([ :].*)?${CR}?$" "$LOG"; then
        BAD="${BAD:+$BAD; }failure marker (FAIL/PANIC/EXCEPTION) present"
    fi
    if grep -aqE "^CRABBY-KERNEL-CPU-OK-NO-KEY( .*)?${CR}?$" "$LOG"; then
        BAD="${BAD:+$BAD; }CPU-OK-NO-KEY present (keyboard IRQ not proven)"
    fi
fi
if [ -z "$MISSING" ] && [ -z "$BAD" ]; then
    echo "PASS: PCI enum + virtio/NVMe probe + heap + sched + userspace ELF/syscall/preempt + GDT/IDT/paging/stack + APIC timer + PS/2 IRQ verified"
    exit 0
fi
[ -n "$MISSING" ] && echo "FAIL: missing markers:$MISSING (injector status $INJECT_STATUS)" >&2
[ -n "$BAD" ] && echo "FAIL: $BAD (injector status $INJECT_STATUS)" >&2
exit 1

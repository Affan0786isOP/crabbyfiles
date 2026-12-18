#!/bin/sh
# QEMU install-to-virtual-disk harness groundwork (Leap 6, gate 3
# in docs/DISTRO_INSTALLER.md).
#
# Intended proof, once the guest side exists: boot the ISO with a
# blank virtual disk attached, the installer executes the checked
# plan against that disk only (crabby.installprobe=install +
# crabby.installtoken=<token> on the kernel line, gated like
# crabby.smoke=1), serial asserts CRABBY_INSTALL_OK; then boot the
# installed disk alone and assert CRABBY_INSTALLED_BOOT_OK with the
# first-boot wizard having run exactly once.
#
# Honest state today: the guest install probe and installer
# execute_real do NOT exist yet, and a green ISO run is still owed
# (TESTING_BACKLOG). So this harness:
#   --dry-run   validates the plan fixture, builds the sparse
#               virtual-disk image + plan manifest, prints both
#               boot command lines. Proves plan/image plumbing
#               offline; proves NOTHING about installing.
#   <iso>       refuses clearly (exit 2) unless
#               CRABBY_INSTALL_HARNESS_ACK=guest-probe-owed is set,
#               because without the guest probe the run can only
#               time out -- a timeout is not evidence. With the
#               ack it really boots and asserts the markers, for
#               the day the guest side lands.
# Missing qemu/xorriso/ISO is a clear FAIL, never a silent skip
# that looks green.
#
# Usage:
#   packaging/distro/qemu-install-test.sh --dry-run [work-dir] [plan]
#   packaging/distro/qemu-install-test.sh --check-plan <plan>
#   packaging/distro/qemu-install-test.sh <iso> [log-dir] [plan]
# Env: QEMU_TIMEOUT_SECS (420/boot), QEMU_MEMORY_MB (2048),
#      KEEP_WORK=1 keeps temp dir.
set -eu
DISTRO="$(cd "$(dirname "$0")" && pwd)"
DEFAULT_PLAN="$DISTRO/fixtures/install/plan.conf"
TIMEOUT="${QEMU_TIMEOUT_SECS:-420}"
MEMORY="${QEMU_MEMORY_MB:-2048}"

die() { echo "FAIL: $*" >&2; exit 1; }

plan_value() { # plan key
  sed -n "s/^$2=//p" "$1" | head -n 1
}

check_plan() { # plan
  [ -f "$1" ] || die "plan not found: $1"
  python3 "$DISTRO/check-install-plan.py" "$1" >/dev/null \
    || die "install plan rejected: $1 (run check-install-plan.py for detail)"
}

make_disk() { # plan dest: sparse regular file, never a device
  plan="$1"; dest="$2"
  case "$dest" in
    /dev/*|/proc/*|/sys/*) die "refusing device/system path as virtual disk: $dest" ;;
  esac
  [ ! -L "$dest" ] || die "refusing symlink as virtual disk: $dest"
  gib=$(plan_value "$plan" disk_size_gib)
  truncate -s "${gib}G" "$dest" 2>/dev/null \
    || dd if=/dev/zero of="$dest" bs=1M count=$((gib * 1024)) 2>/dev/null
  [ -f "$dest" ] || die "virtual disk not created: $dest"
  echo "virtual disk OK: $dest (${gib}GiB sparse regular file)"
}

write_manifest() { # plan disk dest
  {
    echo "plan=$1"
    echo "disk=$2"
    echo "disk_size_gib=$(plan_value "$1" disk_size_gib)"
    echo "layout=$(plan_value "$1" layout)"
    echo "encryption=$(plan_value "$1" encryption)"
    echo "token=$(plan_value "$1" token)"
    echo "expect_install=CRABBY_INSTALL_OK"
    echo "expect_boot=CRABBY_INSTALLED_BOOT_OK"
    echo "guest_probe=owed-not-implemented"
  } > "$3"
}

install_cmdline() { # token
  printf 'boot=live components hostname=crabby username=crabby console=ttyS0,115200 crabby.smoke=1 crabby.installprobe=install crabby.installtoken=%s' "$1"
}
boot_cmdline() { # token
  printf 'console=ttyS0,115200 crabby.smoke=1 crabby.installprobe=verify crabby.installtoken=%s' "$1"
}

case "${1:-}" in
  --check-plan)
    [ -n "${2:-}" ] || die "usage: qemu-install-test.sh --check-plan <plan>"
    check_plan "$2"; echo "install plan OK: $2"; exit 0 ;;
  --dry-run)
    WORK="${2:-$(mktemp -d)}"; PLAN="${3:-$DEFAULT_PLAN}"
    mkdir -p "$WORK"
    check_plan "$PLAN"
    make_disk "$PLAN" "$WORK/install-disk.img"
    write_manifest "$PLAN" "$WORK/install-disk.img" "$WORK/install-manifest.txt"
    TOKEN=$(plan_value "$PLAN" token)
    echo "dry-run: no ISO booted, nothing installed; the boots would be:"
    echo "  install: $(install_cmdline "$TOKEN")  [ISO cdrom + install-disk.img ide index=1, expect CRABBY_INSTALL_OK]"
    echo "  verify:  $(boot_cmdline "$TOKEN")  [install-disk.img only, expect CRABBY_INSTALLED_BOOT_OK]"
    echo "qemu-install-test: DRY-RUN OK (plan + virtual disk plumbing only; guest probe + green ISO run still owed)"
    exit 0 ;;
esac

ISO="${1:?usage: qemu-install-test.sh <iso> [log-dir] [plan]}"
LOG_DIR="${2:-}"; PLAN="${3:-$DEFAULT_PLAN}"
[ -f "$ISO" ] || die "ISO not found: $ISO"
command -v qemu-system-x86_64 >/dev/null \
  || die "qemu-system-x86_64 not installed (install harness cannot run; not a pass)"
command -v xorriso >/dev/null \
  || die "xorriso not installed (needed to extract kernel/initrd; not a pass)"
check_plan "$PLAN"
if [ "${CRABBY_INSTALL_HARNESS_ACK:-}" != "guest-probe-owed" ]; then
  echo "FAIL: guest install probe is not implemented yet" >&2
  echo "The image has no crabby.installprobe handler and installer" >&2
  echo "execute_real still refuses, so this run could only time out." >&2
  echo "Set CRABBY_INSTALL_HARNESS_ACK=guest-probe-owed to boot and" >&2
  echo "assert CRABBY_INSTALL_OK anyway (expected red until gate 3" >&2
  echo "guest work lands). Refusing to fake a green install proof." >&2
  exit 2
fi

WORK=$(mktemp -d)
if [ "${KEEP_WORK:-0}" = "1" ]; then echo "work dir kept: $WORK";
else trap 'rm -rf "$WORK"' EXIT INT TERM; fi
[ -n "$LOG_DIR" ] && mkdir -p "$LOG_DIR"
extract() { xorriso -osirrox on -indev "$ISO" -extract "$1" "$2" >/dev/null 2>&1; }
KERNEL=""; INITRD=""
for cand in /live/vmlinuz /live/vmlinuz-*; do
  if extract "$cand" "$WORK/vmlinuz" && [ -s "$WORK/vmlinuz" ]; then KERNEL="$cand"; break; fi
done
for cand in /live/initrd.img /live/initrd.img-* /live/initrd.gz; do
  if extract "$cand" "$WORK/initrd" && [ -s "$WORK/initrd" ]; then INITRD="$cand"; break; fi
done
[ -n "$KERNEL" ] && [ -n "$INITRD" ] \
  || die "could not extract kernel/initrd from ISO (kernel=$KERNEL initrd=$INITRD)"
make_disk "$PLAN" "$WORK/install-disk.img"
TOKEN=$(plan_value "$PLAN" token)
ACCEL="tcg"; CPU="qemu64"
if [ -w /dev/kvm ]; then ACCEL="kvm:tcg"; CPU="host"; fi
echo "accel: $ACCEL  memory: ${MEMORY}MB  timeout/boot: ${TIMEOUT}s  token: $TOKEN"

boot_once() { # mode expect cmdline extra-qemu-args...
  mode="$1"; expect="$2"; cmdline="$3"; shift 3
  log="$WORK/serial-$mode.log"
  echo "--- boot: $mode (expect $expect) ---"
  set +e
  timeout --foreground "$TIMEOUT" qemu-system-x86_64 \
    -machine "accel=$ACCEL" -cpu "$CPU" -smp 2 -m "$MEMORY" \
    -kernel "$WORK/vmlinuz" -initrd "$WORK/initrd" \
    -append "$cmdline" "$@" \
    -display none -serial "file:$log" -monitor none -no-reboot
  rc=$?
  set -e
  [ -n "$LOG_DIR" ] && cp "$log" "$LOG_DIR/serial-$mode.log" 2>/dev/null || true
  tail -n 30 "$log" 2>/dev/null || echo "(no serial log)"
  if grep -q "CRABBY_INSTALL_FAIL" "$log" 2>/dev/null; then
    die "guest install probe reported failure on $mode boot (see $log)"
  fi
  grep -q "$expect" "$log" 2>/dev/null \
    || die "$mode boot: $expect not in serial log (qemu rc=$rc; see $log)"
  echo "boot $mode: OK ($expect)"
}

boot_once install CRABBY_INSTALL_OK "$(install_cmdline "$TOKEN")" \
  -cdrom "$ISO" -boot d \
  -drive "file=$WORK/install-disk.img,format=raw,if=ide,index=1,media=disk"
boot_once verify CRABBY_INSTALLED_BOOT_OK "$(boot_cmdline "$TOKEN")" \
  -drive "file=$WORK/install-disk.img,format=raw,if=ide,index=0,media=disk" -boot c
echo "qemu-install-test: OK (installed to virtual disk and booted it)"

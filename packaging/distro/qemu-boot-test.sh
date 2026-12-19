#!/bin/sh
# QEMU boot test for the Crabby Linux prototype ISO.
#
# Boots the ISO's kernel/initrd directly (extracted with xorriso)
# with the ISO attached as CD-ROM and `crabby.smoke=1` on the
# kernel command line. That flag -- and only that flag -- enables
# crabby-boot-smoke.service in the image, which verifies the
# session payload (suite binaries, desktop entries, mimeapps,
# xsessions entry, os-release), writes CRABBY_BOOT_OK (or
# CRABBY_BOOT_FAIL with reasons) to the serial console, and powers
# the VM off. Normal boots never run it and never power off.
#
# Direct kernel boot is used instead of BIOS/UEFI menu automation
# because it is deterministic in CI: no sendkey timing, and the
# serial log is the assertion channel. It still proves the live
# filesystem mounts (live-boot finds /live/filesystem.squashfs on
# the CD), systemd reaches multi-user, and the staged suite is
# present. It does NOT prove isolinux/GRUB menu rendering or
# LightDM graphical login; those stay manual/VM checks (README).
#
# Usage: packaging/distro/qemu-boot-test.sh <iso> [serial-log]
# Env:   QEMU_TIMEOUT_SECS (default 420), QEMU_MEMORY_MB (2048)
set -eu
if [ $# -lt 1 ] || [ $# -gt 2 ]; then
  echo "usage: qemu-boot-test.sh <iso> [serial-log]" >&2; exit 2
fi
ISO="$1"
LOG="${2:-qemu-serial.log}"
TIMEOUT="${QEMU_TIMEOUT_SECS:-420}"
MEMORY="${QEMU_MEMORY_MB:-2048}"
# Env knobs reach `timeout` and qemu -m verbatim; reject anything
# that is not a plain positive integer (no sign/space/suffix) and
# bound them so a typo cannot hang CI or starve/overcommit the VM.
case "$TIMEOUT" in ''|*[!0-9]*)
  echo "FAIL: QEMU_TIMEOUT_SECS must be a positive integer: $TIMEOUT" >&2; exit 2 ;;
esac
case "$MEMORY" in ''|*[!0-9]*)
  echo "FAIL: QEMU_MEMORY_MB must be a positive integer: $MEMORY" >&2; exit 2 ;;
esac
if [ "${#TIMEOUT}" -gt 6 ] || [ "$TIMEOUT" -lt 10 ] || [ "$TIMEOUT" -gt 7200 ]; then
  echo "FAIL: QEMU_TIMEOUT_SECS out of range 10..7200: $TIMEOUT" >&2; exit 2
fi
if [ "${#MEMORY}" -gt 6 ] || [ "$MEMORY" -lt 256 ] || [ "$MEMORY" -gt 65536 ]; then
  echo "FAIL: QEMU_MEMORY_MB out of range 256..65536: $MEMORY" >&2; exit 2
fi

# The serial log reaches qemu as `-serial file:$LOG`, which
# truncates and writes it; a comma in the path would be parsed as
# chardev options. Refuse anything that is not a plain log file
# spelled exactly: no comma/control chars, no dot or doubled-slash
# spellings, no system path, no symlinked log or parent component
# (the write must never land through a link), and an existing log
# must be a regular file (overwritten -- intended). Checked before
# ISO/tool checks so a bad log never starts a boot.
case "$LOG" in
  ''|-*|.|..|*/.|*/..|./*|../*|*/./*|*/../*|*//*)
    echo "FAIL: unsafe serial log path: '$LOG'" >&2; exit 2 ;;
esac
if printf '%s' "$LOG" | LC_ALL=C grep -q '[[:cntrl:],]'; then
  echo "FAIL: serial log path must not contain commas or control characters: '$LOG'" >&2
  exit 2
fi
case "$LOG" in
  /*) LOG_ABS="$LOG" ;;
  *) LOG_ABS="$PWD/$LOG" ;;
esac
case "$LOG_ABS" in
  /bin/*|/boot/*|/dev/*|/etc/*|/lib/*|/lib64/*|/proc/*|/root/*|\
  /sbin/*|/sys/*|/usr/*|/var/*)
    echo "FAIL: refusing system path as serial log: $LOG" >&2; exit 2 ;;
esac
LOG_DIR=${LOG%/*}
[ "$LOG_DIR" = "$LOG" ] && LOG_DIR=.
# Walk the spelled parent components: none may be a symlink.
case "$LOG_DIR" in
  /*) LOG_PREFIX="" ;;
  *) LOG_PREFIX="." ;;
esac
LOG_REST=${LOG_DIR#/}
while [ -n "$LOG_REST" ]; do
  case "$LOG_REST" in
    */*) LOG_PART=${LOG_REST%%/*}; LOG_REST=${LOG_REST#*/} ;;
    *) LOG_PART=$LOG_REST; LOG_REST="" ;;
  esac
  [ "$LOG_PART" = "." ] && continue
  LOG_PREFIX="$LOG_PREFIX/$LOG_PART"
  if [ -L "$LOG_PREFIX" ]; then
    echo "FAIL: refusing symlinked serial log directory component: $LOG_PREFIX" >&2
    exit 2
  fi
done
[ -d "$LOG_DIR" ] || {
  echo "FAIL: serial log directory not found: $LOG_DIR" >&2; exit 2; }
if [ -L "$LOG" ]; then
  echo "FAIL: refusing symlinked serial log: $LOG" >&2; exit 2
fi
if [ -e "$LOG" ] && [ ! -f "$LOG" ]; then
  echo "FAIL: serial log exists and is not a regular file: $LOG" >&2; exit 2
fi

# ISO path injection guard: a leading dash would be parsed as a
# qemu option value shape and a comma/control char breaks the
# -drive/-serial option grammar the path is interpolated near.
# Refuse both (rc2) before any tool or boot work.
check_iso_path() { # iso
  case "$1" in
    ''|-*|*,*)
      echo "FAIL: unsafe ISO path (empty, leading dash or comma): $1" >&2
      exit 2 ;;
  esac
  if printf '%s' "$1" | LC_ALL=C grep -q '[[:cntrl:]]'; then
    echo "FAIL: ISO path contains control characters: $1" >&2; exit 2
  fi
}
check_iso_path "$ISO"
[ -f "$ISO" ] || { echo "FAIL: ISO not found: $ISO" >&2; exit 1; }
command -v qemu-system-x86_64 >/dev/null || {
  echo "FAIL: qemu-system-x86_64 not installed" >&2; exit 1; }
command -v xorriso >/dev/null || {
  echo "FAIL: xorriso not installed (needed to extract kernel/initrd)" >&2; exit 1; }

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT INT TERM

# live-build layout: /live/vmlinuz + /live/initrd.img (symlinks to
# versioned names on some profiles). Extract the first that exists;
# on failure list the ISO so the layout drift is diagnosable.
extract() { # iso-path dest
  xorriso -osirrox on -indev "$ISO" -extract "$1" "$2" >/dev/null 2>&1
}
KERNEL=""
for cand in /live/vmlinuz /live/vmlinuz-*; do
  # shellcheck disable=SC2086
  if extract "$cand" "$WORK/vmlinuz" && [ -s "$WORK/vmlinuz" ]; then
    KERNEL="$cand"; break
  fi
done
INITRD=""
for cand in /live/initrd.img /live/initrd.img-* /live/initrd.gz; do
  if extract "$cand" "$WORK/initrd" && [ -s "$WORK/initrd" ]; then
    INITRD="$cand"; break
  fi
done
if [ -z "$KERNEL" ] || [ -z "$INITRD" ]; then
  echo "FAIL: could not extract kernel/initrd from ISO (kernel=$KERNEL initrd=$INITRD)" >&2
  xorriso -indev "$ISO" -find /live -maxdepth 1 -print 2>/dev/null >&2 || true
  exit 1
fi
echo "kernel: $KERNEL  initrd: $INITRD"

# KVM when the runner exposes it, TCG otherwise (slower; the
# timeout is sized for TCG).
ACCEL="tcg"
CPU="qemu64"
if [ -w /dev/kvm ]; then
  ACCEL="kvm:tcg"
  CPU="host"
fi
echo "accel: $ACCEL  memory: ${MEMORY}MB  timeout: ${TIMEOUT}s"

# boot=live + components mirrors build-iso.sh --bootappend-live;
# hostname/username match the profile so first-boot/session paths
# are the real ones. console=ttyS0 puts kernel+systemd+smoke
# output on the serial log.
set +e
timeout --foreground "$TIMEOUT" qemu-system-x86_64 \
  -machine "accel=$ACCEL" -cpu "$CPU" -smp 2 -m "$MEMORY" \
  -kernel "$WORK/vmlinuz" -initrd "$WORK/initrd" \
  -append "boot=live components hostname=crabby username=crabby console=ttyS0,115200 crabby.smoke=1" \
  -cdrom "$ISO" -boot d \
  -display none -serial "file:$LOG" -monitor none \
  -no-reboot
QEMU_RC=$?
set -e

echo "--- serial log tail ---"
tail -n 60 "$LOG" 2>/dev/null || echo "(no serial log)"
echo "-----------------------"

if grep -q "CRABBY_BOOT_FAIL" "$LOG" 2>/dev/null; then
  echo "FAIL: boot smoke reported failure (see CRABBY_BOOT_FAIL in $LOG)" >&2
  exit 1
fi
if grep -q "CRABBY_BOOT_OK" "$LOG" 2>/dev/null; then
  echo "qemu-boot-test: OK (CRABBY_BOOT_OK in $LOG)"
  exit 0
fi
if [ "$QEMU_RC" = 124 ]; then
  echo "FAIL: QEMU timed out after ${TIMEOUT}s without CRABBY_BOOT_OK" >&2
else
  echo "FAIL: QEMU exited rc=$QEMU_RC without CRABBY_BOOT_OK" >&2
fi
exit 1

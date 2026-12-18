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
# Honest state today: the guest install probe verify mode
# (crabby-boot-smoke, PR #289) and the installer token marker
# writer (--write-install-probe-token, PR #290) are landing as
# separate slices; installer execute_real does NOT exist yet,
# and a green ISO run is still owed
# (TESTING_BACKLOG). So this harness:
#   --dry-run   validates the plan fixture, builds the sparse
#               virtual-disk image + plan manifest, prints both
#               boot command lines. Proves plan/image plumbing
#               offline; proves NOTHING about installing.
#   --fixture-verify [work-dir] [plan]
#               builds a fixture installed root, writes the
#               token marker into it, and runs the guest probe
#               verify mode against it offline. If the probe is
#               not in this tree yet it says so and exits 2 --
#               never a fake green. Proves the probe/token
#               contract only; proves NOTHING about installing.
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

# Env knobs reach `timeout`, qemu -m and truncate/dd verbatim;
# reject anything that is not a plain bounded integer (no
# sign/space/suffix, length-capped so the shell test builtin
# cannot overflow) before any tool or image work starts.
check_int_env() { # name value min max
  case "$2" in ''|*[!0-9]*)
    echo "FAIL: $1 must be a positive integer: $2" >&2; exit 2 ;;
  esac
  if [ "${#2}" -gt 6 ] || [ "$2" -lt "$3" ] || [ "$2" -gt "$4" ]; then
    echo "FAIL: $1 out of range $3..$4: $2" >&2; exit 2
  fi
}
check_int_env QEMU_TIMEOUT_SECS "$TIMEOUT" 10 7200
check_int_env QEMU_MEMORY_MB "$MEMORY" 256 65536
case "${KEEP_WORK:-}" in ''|0|1) ;;
  *) echo "FAIL: KEEP_WORK must be unset, 0 or 1: $KEEP_WORK" >&2; exit 2 ;;
esac
usage_die() { echo "FAIL: usage: $*" >&2; exit 2; }

die() { echo "FAIL: $*" >&2; exit 1; }

# Refuse a path with any symlinked component: harness outputs
# (disk image, manifest, fixture root) must land where the
# spelled path says, never through a link planted in a work
# dir. The final component is checked too.
refuse_symlink_components() { # path
  _rest="$1"; _acc=""
  case "$_rest" in
    /*) _acc="/"; _rest="${_rest#/}" ;;
  esac
  while [ -n "$_rest" ]; do
    case "$_rest" in
      */*) _comp="${_rest%%/*}"; _rest="${_rest#*/}" ;;
      *) _comp="$_rest"; _rest="" ;;
    esac
    case "$_comp" in ''|.) continue ;; esac
    if [ "$_acc" = "/" ]; then _acc="/$_comp"
    elif [ -n "$_acc" ]; then _acc="$_acc/$_comp"
    else _acc="$_comp"; fi
    [ ! -L "$_acc" ] \
      || die "refusing symlinked path component: $_acc (in $1)"
  done
}

# The virtual disk is truncated to plan size, so it gets the
# persistence-image treatment: never an existing file (a
# planted or leftover install-disk.img must not be destroyed;
# re-running --dry-run into the same dir refuses, deliberate),
# never a symlink or symlinked parent, never a system path,
# never a spelled-around path.
check_disk_dest() { # dest
  case "$1" in
    /dev|/dev/*|/proc|/proc/*|/sys|/sys/*)
      die "refusing system path as virtual disk: $1" ;;
    *//*|..|../*|*/..|*/../*)
      die "refusing spelled path as virtual disk: $1" ;;
  esac
  [ ! -e "$1" ] && [ ! -L "$1" ] \
    || die "virtual disk target already exists (refusing to overwrite): $1"
  refuse_symlink_components "$1"
}

# A caller-supplied work dir receives the disk image/manifest
# or the fixture root; refuse system/spelled paths and
# symlinked components before mkdir creates anything through
# a link.
check_work_dir() { # work-dir
  case "$1" in
    /dev|/dev/*|/proc|/proc/*|/sys|/sys/*)
      die "refusing system path for work dir: $1" ;;
    *//*|..|../*|*/..|*/../*)
      die "refusing spelled path for work dir: $1" ;;
  esac
  refuse_symlink_components "$1"
  if [ -e "$1" ] && [ ! -d "$1" ]; then
    die "work dir is not a directory: $1"
  fi
}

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
  check_disk_dest "$dest"
  gib=$(plan_value "$plan" disk_size_gib)
  truncate -s "${gib}G" "$dest" 2>/dev/null \
    || dd if=/dev/zero of="$dest" bs=1M count=$((gib * 1024)) 2>/dev/null
  [ -f "$dest" ] || die "virtual disk not created: $dest"
  echo "virtual disk OK: $dest (${gib}GiB sparse regular file)"
}

write_manifest() { # plan disk dest
  refuse_symlink_components "$3"
  {
    echo "plan=$1"
    echo "disk=$2"
    echo "disk_size_gib=$(plan_value "$1" disk_size_gib)"
    echo "layout=$(plan_value "$1" layout)"
    echo "encryption=$(plan_value "$1" encryption)"
    echo "token=$(plan_value "$1" token)"
    echo "expect_install=CRABBY_INSTALL_OK"
    echo "expect_boot=CRABBY_INSTALLED_BOOT_OK"
    echo "guest_probe=verify-mode-crabby-boot-smoke"
    echo "token_marker=/var/lib/crabby/install-probe-token"
    echo "token_writer=crabby-installer --write-install-probe-token"
    echo "execute_real=owed-not-implemented"
    echo "green_iso_run=owed"
  } > "$3"
}

install_cmdline() { # token
  printf 'boot=live components hostname=crabby username=crabby console=ttyS0,115200 crabby.smoke=1 crabby.installprobe=install crabby.installtoken=%s' "$1"
}
boot_cmdline() { # token root-uuid
  # The guest probe is fail-closed on root=UUID matching fstab,
  # so the verify boot must carry the installed root UUID
  # (from the install step / GRUB), never a guess.
  printf 'root=UUID=%s ro console=ttyS0,115200 crabby.smoke=1 crabby.installprobe=verify crabby.installtoken=%s' "$2" "$1"
}

case "${1:-}" in
  --check-plan)
    [ "$#" = 2 ] || usage_die "qemu-install-test.sh --check-plan <plan>"
    check_plan "$2"; echo "install plan OK: $2"; exit 0 ;;
  --dry-run)
    [ "$#" -le 3 ] || usage_die "qemu-install-test.sh --dry-run [work-dir] [plan]"
    WORK="${2:-$(mktemp -d)}"; PLAN="${3:-$DEFAULT_PLAN}"
    [ "$#" -ge 2 ] && check_work_dir "$WORK"
    mkdir -p "$WORK"
    check_plan "$PLAN"
    make_disk "$PLAN" "$WORK/install-disk.img"
    write_manifest "$PLAN" "$WORK/install-disk.img" "$WORK/install-manifest.txt"
    TOKEN=$(plan_value "$PLAN" token)
    echo "dry-run: no ISO booted, nothing installed; the boots would be:"
    echo "  install: $(install_cmdline "$TOKEN")  [ISO cdrom + install-disk.img ide index=1, expect CRABBY_INSTALL_OK]"
    echo "  verify:  $(boot_cmdline "$TOKEN" '<installed-root-uuid>')  [install-disk.img only, expect CRABBY_INSTALLED_BOOT_OK]"
    echo "qemu-install-test: DRY-RUN OK (plan + virtual disk plumbing only; execute_real + green ISO run still owed)"
    exit 0 ;;
  --fixture-verify)
    [ "$#" -le 3 ] || usage_die "qemu-install-test.sh --fixture-verify [work-dir] [plan]"
    WORK="${2:-$(mktemp -d)}"; PLAN="${3:-$DEFAULT_PLAN}"
    [ "$#" -ge 2 ] && check_work_dir "$WORK"
    mkdir -p "$WORK"
    check_plan "$PLAN"
    TOKEN=$(plan_value "$PLAN" token)
    SMOKE="$DISTRO/live-build/config/includes.chroot/usr/local/bin/crabby-boot-smoke"
    if ! grep -q 'crabby.installprobe' "$SMOKE" 2>/dev/null; then
      echo "FAIL: guest install probe not in this tree yet (PR #289)" >&2
      echo "fixture-verify cannot run; refusing to fake a green probe proof." >&2
      exit 2
    fi
    ROOT="$WORK/fixture-root"
    # Fixture writes must not follow links planted in the work
    # dir: refuse any symlinked component of every destination
    # (dirs and files) before mkdir or redirection touches it.
    for _dest in "$ROOT/etc/os-release" "$ROOT/etc/fstab" \
        "$ROOT/var/lib/crabby/install-probe-token" \
        "$ROOT/usr/local/bin/crabbyfiles" \
        "$ROOT/usr/local/bin/crabby-shell" \
        "$WORK/mounts" "$WORK/cmdline" "$WORK/serial"; do
      refuse_symlink_components "$_dest"
    done
    mkdir -p "$ROOT/etc" "$ROOT/var/lib/crabby" "$ROOT/usr/local/bin"
    printf 'ID=crabby\n' > "$ROOT/etc/os-release"
    printf 'UUID=1111-2222 / ext4 defaults 0 1\n' > "$ROOT/etc/fstab"
    # Token marker: same path/content contract the installer
    # writer (--write-install-probe-token, PR #290) produces.
    printf '%s\n' "$TOKEN" > "$ROOT/var/lib/crabby/install-probe-token"
    for b in crabbyfiles crabby-shell; do
      printf '#!/bin/sh\n' > "$ROOT/usr/local/bin/$b"; chmod +x "$ROOT/usr/local/bin/$b"
    done
    printf '/dev/vda2 / ext4 rw 0 0\n' > "$WORK/mounts"
    printf 'root=UUID=1111-2222 ro crabby.smoke=1 crabby.installprobe=verify crabby.installtoken=%s\n' "$TOKEN" > "$WORK/cmdline"
    OUT=$(CRABBY_SMOKE_CMDLINE_FILE="$WORK/cmdline" \
      CRABBY_INSTALL_ROOT="$ROOT" \
      CRABBY_SMOKE_MOUNTS_FILE="$WORK/mounts" \
      CRABBY_SMOKE_SERIAL="$WORK/serial" \
      CRABBY_SMOKE_NO_POWEROFF=1 \
      sh "$SMOKE" 2>/dev/null) || OUT=""
    [ "$OUT" = "CRABBY_INSTALL_OK" ] || die "fixture-verify: guest probe did not report CRABBY_INSTALL_OK (got: $OUT)"
    echo "qemu-install-test: FIXTURE-VERIFY OK (probe/token contract only; execute_real + green ISO run still owed)"
    exit 0 ;;
esac

[ "$#" -ge 1 ] && [ "$#" -le 3 ] \
  || usage_die "qemu-install-test.sh <iso> [log-dir] [plan]"
case "$1" in --*) usage_die "qemu-install-test.sh <iso> [log-dir] [plan]" ;; esac
ISO="$1"
LOG_DIR="${2:-}"; PLAN="${3:-$DEFAULT_PLAN}"
[ -f "$ISO" ] || die "ISO not found: $ISO"
command -v qemu-system-x86_64 >/dev/null \
  || die "qemu-system-x86_64 not installed (install harness cannot run; not a pass)"
command -v xorriso >/dev/null \
  || die "xorriso not installed (needed to extract kernel/initrd; not a pass)"
check_plan "$PLAN"
if [ "${CRABBY_INSTALL_HARNESS_ACK:-}" != "execute-real-owed" ]; then
  echo "FAIL: installer execute_real is not implemented yet" >&2
  echo "The guest probe verify mode exists, but nothing installs" >&2
  echo "to the virtual disk yet, so this run could only time out." >&2
  echo "Set CRABBY_INSTALL_HARNESS_ACK=execute-real-owed to boot and" >&2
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
[ -n "${CRABBY_INSTALL_ROOT_UUID:-}" ] \
  || die "CRABBY_INSTALL_ROOT_UUID unset: verify boot needs the installed root UUID (probe is fail-closed on root=UUID vs fstab)"
boot_once verify CRABBY_INSTALLED_BOOT_OK "$(boot_cmdline "$TOKEN" "$CRABBY_INSTALL_ROOT_UUID")" \
  -drive "file=$WORK/install-disk.img,format=raw,if=ide,index=0,media=disk" -boot c
echo "qemu-install-test: OK (installed to virtual disk and booted it)"

#!/bin/sh
# QEMU three-boot persistence test for the Crabby Linux prototype
# ISO (packaging/distro/PERSISTENCE.md, test plan item 2).
#
# Builds a blank ext4 image labelled `persistence` containing
# only the fixture persistence.conf (home-only union), attaches
# it as an IDE disk next to the ISO, and boots three times via
# direct kernel boot (same determinism argument as
# qemu-boot-test.sh: no boot-menu sendkey timing; the serial log
# is the assertion channel):
#
#   1. write   persistence persistence-encryption=none
#              + crabby.persistprobe=write
#              guest writes a token marker and the first-boot
#              done-marker into /home/crabby, powers off
#              -> CRABBY_PERSIST_WRITE_OK
#   2. check   same persistence params, probe=check
#              marker + done-marker must have survived
#              -> CRABBY_PERSIST_CHECK_OK
#   3. absent  NO persistence params (image still attached),
#              probe=absent: a labelled partition next to a
#              plain boot must not be activated (opt-in only)
#              -> CRABBY_PERSIST_ABSENT_OK
#
# The guest side is crabby-boot-smoke's probe mode, gated on
# crabby.smoke=1 like the boot smoke; crabby.smoke=1 alone never
# enables persistence (write/check fail in-guest without the
# explicit `persistence` parameter, absent fails with it).
#
# The LUKS variant (test plan item 3, --luks) builds a LUKS2
# image host-side (cryptsetup + device-mapper, root required,
# honest refusal without them) and answers the guest-console
# passphrase prompt over the serial line via
# qemu-serial-driver.py: write/check with
# persistence-encryption=luks, a wrong-passphrase boot that
# must fail closed (prompt answered, check marker never
# appears), then the absent boot unchanged. The passphrase is
# generated per run and passed only via stdin/fd -- never argv,
# env, or the kernel command line -- and never logged.
# Real-USB/unclean-shutdown proof (item 4) is still owed, and
# a green LUKS run against a built ISO is owed until CI/manual
# dispatch produces one; nothing here fakes that pass.
#
# Usage:
#   packaging/distro/qemu-persistence-test.sh <iso> [log-dir]
#   packaging/distro/qemu-persistence-test.sh --luks <iso> [log-dir]
#     LUKS variant above; needs cryptsetup, root (device-mapper
#     open for image construction), qemu and xorriso.
#   packaging/distro/qemu-persistence-test.sh --dry-run [work-dir]
#     Build + verify the persistence fixture image and print the
#     three boot command lines, without an ISO or QEMU boot.
#     The validator runs this; it proves image construction,
#     not that a built ISO actually persists.
#   packaging/distro/qemu-persistence-test.sh --make-image <path>
#     Build only the labelled persistence image at <path>.
#     The target must not already exist (image construction
#     truncates+formats; refusing to overwrite is deliberate,
#     same as the LUKS image), and symlinked/system/spelled
#     paths are refused.
# Env: QEMU_TIMEOUT_SECS (default 420, per boot),
#      QEMU_MEMORY_MB (2048), PERSIST_IMAGE_MB (512),
#      PERSIST_TOKEN ([A-Za-z0-9-], default generated),
#      KEEP_WORK=1 keeps the temp dir (image + logs) on failure
#      and success; log-dir, when given, always receives logs.
set -eu
DISTRO="$(cd "$(dirname "$0")" && pwd)"
FIXTURE_CONF="$DISTRO/fixtures/persistence/persistence.conf"
TIMEOUT="${QEMU_TIMEOUT_SECS:-420}"
MEMORY="${QEMU_MEMORY_MB:-2048}"
IMAGE_MB="${PERSIST_IMAGE_MB:-512}"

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
check_int_env PERSIST_IMAGE_MB "$IMAGE_MB" 64 65536

die() { echo "FAIL: $*" >&2; exit 1; }

# Refuse a path with any symlinked component: harness outputs
# (images, plans) must land where the spelled path says, never
# through a link planted in a work dir. The final component is
# checked too; callers that allow overwriting a regular file
# check it separately before calling this on the parent.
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

# Image destinations are truncated and formatted, so they get
# the make_luks_image treatment: never an existing file (a
# typoed --make-image path or a planted persistence.img must
# not destroy data), never a symlink or a symlinked parent,
# never a system path, never a spelled-around path.
check_image_dest() { # dest
  case "$1" in
    /dev|/dev/*|/proc|/proc/*|/sys|/sys/*)
      die "refusing system path for persistence image: $1" ;;
    *//*|..|../*|*/..|*/../*)
      die "refusing spelled path for persistence image: $1" ;;
  esac
  [ ! -e "$1" ] && [ ! -L "$1" ] \
    || die "persistence image target already exists (refusing to overwrite): $1"
  refuse_symlink_components "$1"
}

# A caller-supplied dry-run work dir receives the image (and
# the LUKS plan); refuse system/spelled paths and symlinked
# components before mkdir creates anything through a link.
check_work_dir() { # work-dir (refusals are usage-class rc2)
  case "$1" in
    /dev|/dev/*|/proc|/proc/*|/sys|/sys/*)
      echo "FAIL: refusing system path for dry-run work dir: $1" >&2; exit 2 ;;
    *//*|..|../*|*/..|*/../*)
      echo "FAIL: refusing spelled path for dry-run work dir: $1" >&2; exit 2 ;;
  esac
  # Symlinked components refuse rc2 too (not die rc1): log/work
  # dir spelling is caller input, same class as ISO injection.
  _rest="$1"; _acc=""
  case "$_rest" in /*) _acc="/"; _rest="${_rest#/}" ;; esac
  while [ -n "$_rest" ]; do
    case "$_rest" in
      */*) _comp="${_rest%%/*}"; _rest="${_rest#*/}" ;;
      *) _comp="$_rest"; _rest="" ;;
    esac
    case "$_comp" in ''|.) continue ;; esac
    if [ "$_acc" = "/" ]; then _acc="/$_comp"
    elif [ -n "$_acc" ]; then _acc="$_acc/$_comp"
    else _acc="$_comp"; fi
    if [ -L "$_acc" ]; then
      echo "FAIL: refusing symlinked path component: $_acc (in $1)" >&2
      exit 2
    fi
  done
  if [ -e "$1" ] && [ ! -d "$1" ]; then
    echo "FAIL: dry-run work dir is not a directory: $1" >&2; exit 2
  fi
}

make_image() { # dest
  dest="$1"
  check_image_dest "$dest"
  [ -f "$FIXTURE_CONF" ] || die "fixture conf missing: $FIXTURE_CONF"
  command -v mke2fs >/dev/null \
    || die "mke2fs not installed (apt install e2fsprogs)"
  # The shipped conf must pass the read-only checker before it
  # is baked into an image anyone boots.
  python3 "$DISTRO/check-persistence.py" "$FIXTURE_CONF" >/dev/null \
    || die "fixture persistence.conf rejected by check-persistence.py"
  stage=$(mktemp -d)
  cp "$FIXTURE_CONF" "$stage/persistence.conf"
  # Sparse raw image; mke2fs -d populates it without mounting
  # (no root, no loop device), -L sets the label live-boot
  # scans for. Exactly one file lands in the filesystem root.
  truncate -s "${IMAGE_MB}M" "$dest" 2>/dev/null \
    || dd if=/dev/zero of="$dest" bs=1M count="$IMAGE_MB" 2>/dev/null
  if ! mke2fs -q -t ext4 -L persistence -d "$stage" -F "$dest" 2>/dev/null; then
    rm -rf "$stage"
    die "mke2fs failed building persistence image $dest"
  fi
  rm -rf "$stage"
  verify_image "$dest"
}

verify_image() { # image: label + conf read back; tools required
  img="$1"
  # Missing verification tools FAIL, never skip: an unverified
  # image must not report OK (dumpe2fs/debugfs ship with the
  # e2fsprogs that provides mke2fs, already required above).
  command -v dumpe2fs >/dev/null \
    || die "dumpe2fs not installed (cannot verify persistence image label; not a pass)"
  command -v debugfs >/dev/null \
    || die "debugfs not installed (cannot verify persistence.conf in image; not a pass)"
  label=$(dumpe2fs -h "$img" 2>/dev/null \
    | sed -n 's/^Filesystem volume name:[[:space:]]*//p')
  [ "$label" = "persistence" ] \
    || die "persistence image label is '$label', want 'persistence'"
  conf=$(debugfs -R 'cat persistence.conf' "$img" 2>/dev/null)
  [ "$conf" = "/home/crabby union" ] \
    || die "persistence.conf in image is '$conf', want '/home/crabby union'"
  echo "persistence image OK: $img (${IMAGE_MB}MB ext4, label persistence, home-only conf)"
}

# LUKS construction cleanup: a failure/signal between cryptsetup
# open and close must not leave the mapper open or the stage dir
# behind. Globals are registered as construction proceeds; the
# trap chains the real-mode work-dir cleanup.
LUKS_MAPPER=""; LUKS_STAGE=""; WORK_DIR=""
cleanup_all() {
  if [ -n "$LUKS_MAPPER" ]; then
    cryptsetup close "$LUKS_MAPPER" 2>/dev/null || true
    LUKS_MAPPER=""
  fi
  if [ -n "$LUKS_STAGE" ]; then rm -rf "$LUKS_STAGE"; LUKS_STAGE=""; fi
  if [ "${KEEP_WORK:-0}" != "1" ] && [ -n "$WORK_DIR" ]; then
    rm -rf "$WORK_DIR"
  fi
}

make_luks_image() { # dest passphrase: LUKS2 container, ext4 inside
  dest="$1"; pass="$2"
  trap cleanup_all EXIT
  trap 'cleanup_all; exit 130' INT TERM
  check_image_dest "$dest"
  [ -f "$FIXTURE_CONF" ] || die "fixture conf missing: $FIXTURE_CONF"
  python3 "$DISTRO/check-persistence.py" "$FIXTURE_CONF" >/dev/null \
    || die "fixture persistence.conf rejected by check-persistence.py"
  stage=$(mktemp -d); LUKS_STAGE="$stage"
  cp "$FIXTURE_CONF" "$stage/persistence.conf"
  truncate -s "${IMAGE_MB}M" "$dest" 2>/dev/null \
    || dd if=/dev/zero of="$dest" bs=1M count="$IMAGE_MB" 2>/dev/null
  # Passphrase via stdin only (--key-file -), never argv.
  printf '%s' "$pass" | cryptsetup luksFormat --type luks2 \
      --batch-mode --key-file - "$dest" \
    || { rm -rf "$stage"; die "cryptsetup luksFormat failed on $dest"; }
  cryptsetup isLuks "$dest" \
    || { rm -rf "$stage"; die "$dest is not a LUKS container after luksFormat"; }
  mapper="crabby-persistence-$$"; LUKS_MAPPER="$mapper"
  printf '%s' "$pass" | cryptsetup open --key-file - "$dest" "$mapper" \
    || { rm -rf "$stage"; die "cryptsetup open failed on $dest"; }
  if ! mke2fs -q -t ext4 -L persistence -d "$stage" -F \
      "/dev/mapper/$mapper" 2>/dev/null; then
    cryptsetup close "$mapper" || true
    rm -rf "$stage"
    die "mke2fs failed inside LUKS container $dest"
  fi
  verify_image "/dev/mapper/$mapper"
  cryptsetup close "$mapper" \
    || die "cryptsetup close failed for $mapper (mapper left open)"
  LUKS_MAPPER=""
  rm -rf "$stage"; LUKS_STAGE=""
  echo "LUKS persistence image OK: $dest (${IMAGE_MB}MB LUKS2, ext4 label persistence inside)"
}

boot_cmdline() { # mode token [persistence-params]
  printf 'boot=live components hostname=crabby username=crabby console=ttyS0,115200 crabby.smoke=1 crabby.persistprobe=%s crabby.persisttoken=%s%s' \
    "$1" "$2" "${3:-}"
}

case "${1:-}" in
  --luks-dry-run)
    [ "$#" -le 2 ] || usage_die "qemu-persistence-test.sh --luks-dry-run [work-dir]"
    # Groundwork only: validate the fixture conf, build the plain
    # labelled image, and print the exact LUKS plan that a future
    # run would execute against that regular file. cryptsetup is
    # never run here, no passphrase exists, nothing is encrypted,
    # and no device path is ever accepted. The real variant is
    # --luks <iso> (guest-console passphrase entry included);
    # its green run against a built ISO is still owed.
    WORK="${2:-$(mktemp -d)}"
    [ "$#" = 2 ] && check_work_dir "$WORK"
    mkdir -p "$WORK"
    make_image "$WORK/persistence.img"
    [ -f "$WORK/persistence.img" ] && [ ! -L "$WORK/persistence.img" ] \
      || die "LUKS dry-run target is not a regular file"
    TOKEN="${PERSIST_TOKEN:-dry-run-token}"
    [ ! -L "$WORK/luks-plan.txt" ] \
      || die "refusing symlinked LUKS plan path: $WORK/luks-plan.txt"
    {
      echo "target=$WORK/persistence.img (regular file only, never a device)"
      echo "label=persistence"
      echo "conf=/home/crabby union"
      echo "encryption=luks"
      echo "passphrase_source=guest console prompt only; never argv, env, cmdline, or fixture"
      echo "planned_steps=cryptsetup luksFormat --type luks2 <file>; cryptsetup open <file> crabby-persistence; mke2fs -t ext4 -L persistence /dev/mapper/crabby-persistence; install persistence.conf; cryptsetup close"
      echo "boots=write/check with 'persistence persistence-encryption=luks', wrong-passphrase boot must fail closed, absent boot unchanged"
      echo "status=plan only; cryptsetup not run in dry-run; real --luks harness implemented, green ISO run owed"
    } > "$WORK/luks-plan.txt"
    echo "luks dry-run: plan written to $WORK/luks-plan.txt"
    echo "  write:  $(boot_cmdline write "$TOKEN" ' persistence persistence-encryption=luks')"
    echo "  check:  $(boot_cmdline check "$TOKEN" ' persistence persistence-encryption=luks')"
    echo "  wrong-passphrase: guest console entry must fail closed (no marker)"
    echo "qemu-persistence-test: LUKS DRY-RUN OK (plan + fixture only; nothing encrypted)"
    exit 0
    ;;
  --make-image)
    [ "$#" = 2 ] || usage_die "qemu-persistence-test.sh --make-image <path>"
    make_image "$2"
    exit 0
    ;;
  --dry-run)
    [ "$#" -le 2 ] || usage_die "qemu-persistence-test.sh --dry-run [work-dir]"
    WORK="${2:-$(mktemp -d)}"
    [ "$#" = 2 ] && check_work_dir "$WORK"
    mkdir -p "$WORK"
    make_image "$WORK/persistence.img"
    TOKEN="${PERSIST_TOKEN:-dry-run-token}"
    echo "dry-run: no ISO booted; the three boots would be:"
    echo "  write:  $(boot_cmdline write "$TOKEN" ' persistence persistence-encryption=none')"
    echo "  check:  $(boot_cmdline check "$TOKEN" ' persistence persistence-encryption=none')"
    echo "  absent: $(boot_cmdline absent "$TOKEN")"
    echo "qemu-persistence-test: DRY-RUN OK (image construction only)"
    exit 0
    ;;
esac

LUKS=0
if [ "${1:-}" = "--luks" ]; then LUKS=1; shift; fi
[ "$#" -ge 1 ] && [ "$#" -le 2 ] \
  || usage_die "qemu-persistence-test.sh [--luks] <iso> [log-dir]"
case "$1" in --*) usage_die "qemu-persistence-test.sh [--luks] <iso> [log-dir]" ;; esac
ISO="$1"
LOG_DIR="${2:-}"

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
# Log dir gets the work-dir treatment (mirror powerloss).
[ -z "$LOG_DIR" ] || check_work_dir "$LOG_DIR"
[ -f "$ISO" ] || die "ISO not found: $ISO"
command -v qemu-system-x86_64 >/dev/null \
  || die "qemu-system-x86_64 not installed"
command -v xorriso >/dev/null \
  || die "xorriso not installed (needed to extract kernel/initrd)"
if [ "$LUKS" = "1" ]; then
  command -v cryptsetup >/dev/null \
    || die "cryptsetup not installed (needed for --luks image construction)"
  [ "$(id -u)" = "0" ] \
    || die "--luks needs root for device-mapper open during image construction (re-run with sudo)"
fi

TOKEN="${PERSIST_TOKEN:-persist-$(date +%s)-$$}"
case "$TOKEN" in
  ''|*[!A-Za-z0-9-]*) die "PERSIST_TOKEN must match [A-Za-z0-9-]+" ;;
esac

WORK=$(mktemp -d); WORK_DIR="$WORK"
if [ "${KEEP_WORK:-0}" = "1" ]; then
  echo "work dir kept: $WORK"
fi
# One cleanup trap: LUKS mapper/stage + work dir (unless kept).
trap cleanup_all EXIT
trap 'cleanup_all; exit 130' INT TERM
[ -n "$LOG_DIR" ] && mkdir -p "$LOG_DIR"

# Extract kernel/initrd exactly as qemu-boot-test.sh does.
extract() { xorriso -osirrox on -indev "$ISO" -extract "$1" "$2" >/dev/null 2>&1; }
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
[ -n "$KERNEL" ] && [ -n "$INITRD" ] \
  || die "could not extract kernel/initrd from ISO (kernel=$KERNEL initrd=$INITRD)"
echo "kernel: $KERNEL  initrd: $INITRD  token: $TOKEN"

if [ "$LUKS" = "1" ]; then
  # Per-run test passphrase: generated here, held only in this
  # shell variable, fed to cryptsetup/driver via stdin/fd.
  LUKS_PASS=$(tr -dc 'A-Za-z0-9' < /dev/urandom | head -c 32)
  [ "${#LUKS_PASS}" = "32" ] || die "could not generate LUKS test passphrase"
  make_luks_image "$WORK/persistence.img" "$LUKS_PASS"
else
  make_image "$WORK/persistence.img"
fi

ACCEL="tcg"; CPU="qemu64"
if [ -w /dev/kvm ]; then ACCEL="kvm:tcg"; CPU="host"; fi
echo "accel: $ACCEL  memory: ${MEMORY}MB  timeout/boot: ${TIMEOUT}s"

boot_once() { # mode expect-marker [persistence-params]
  mode="$1"; expect="$2"; params="${3:-}"
  log="$WORK/serial-$mode.log"
  echo "--- boot: $mode (expect $expect) ---"
  set +e
  # IDE disk (index 1, beside the CD-ROM): the most conservative
  # attachment, since the CD-ROM already proves the IDE path in
  # the initrd; live-boot scans block devices for the
  # `persistence` label. format=raw is explicit so QEMU does
  # not probe (and restrict writes on) the image.
  timeout --foreground "$TIMEOUT" qemu-system-x86_64 \
    -machine "accel=$ACCEL" -cpu "$CPU" -smp 2 -m "$MEMORY" \
    -kernel "$WORK/vmlinuz" -initrd "$WORK/initrd" \
    -append "$(boot_cmdline "$mode" "$TOKEN" "$params")" \
    -cdrom "$ISO" -boot d \
    -drive "file=$WORK/persistence.img,format=raw,if=ide,index=1,media=disk" \
    -display none -serial "file:$log" -monitor none \
    -no-reboot
  rc=$?
  set -e
  [ -n "$LOG_DIR" ] && cp "$log" "$LOG_DIR/serial-$mode.log" 2>/dev/null || true
  tail -n 30 "$log" 2>/dev/null || echo "(no serial log)"
  if grep -q "CRABBY_PERSIST_FAIL" "$log" 2>/dev/null; then
    grep "CRABBY_PERSIST_FAIL" "$log" >&2 || true
    die "guest probe reported failure on $mode boot (see $log)"
  fi
  grep -q "$expect" "$log" 2>/dev/null \
    || die "$mode boot: $expect not in serial log (qemu rc=$rc; see $log)"
  echo "boot $mode: OK ($expect)"
}

boot_luks() { # mode expect-marker passphrase [fail-closed]
  mode="$1"; expect="$2"; pass="$3"; fail_closed="${4:-}"
  log="$WORK/serial-$mode.log"
  echo "--- boot: $mode (expect $expect) ---"
  set +e
  if [ -n "$fail_closed" ]; then
    printf '%s\n' "$pass" | python3 "$DISTRO/qemu-serial-driver.py" \
      --log "$log" --timeout "$TIMEOUT" --fail-closed \
      --expect-absent "$expect" --passphrase-fd 3 \
      -- qemu-system-x86_64 \
        -machine "accel=$ACCEL" -cpu "$CPU" -smp 2 -m "$MEMORY" \
        -kernel "$WORK/vmlinuz" -initrd "$WORK/initrd" \
        -append "$(boot_cmdline check "$TOKEN" ' persistence persistence-encryption=luks')" \
        -cdrom "$ISO" -boot d \
        -drive "file=$WORK/persistence.img,format=raw,if=ide,index=1,media=disk" \
        -display none -serial stdio -monitor none -no-reboot 3<&0
  else
    printf '%s\n' "$pass" | python3 "$DISTRO/qemu-serial-driver.py" \
      --log "$log" --timeout "$TIMEOUT" --expect "$expect" \
      --expect-absent CRABBY_PERSIST_FAIL --passphrase-fd 3 \
      -- qemu-system-x86_64 \
        -machine "accel=$ACCEL" -cpu "$CPU" -smp 2 -m "$MEMORY" \
        -kernel "$WORK/vmlinuz" -initrd "$WORK/initrd" \
        -append "$(boot_cmdline "$mode" "$TOKEN" ' persistence persistence-encryption=luks')" \
        -cdrom "$ISO" -boot d \
        -drive "file=$WORK/persistence.img,format=raw,if=ide,index=1,media=disk" \
        -display none -serial stdio -monitor none -no-reboot 3<&0
  fi
  rc=$?
  set -e
  [ -n "$LOG_DIR" ] && cp "$log" "$LOG_DIR/serial-$mode.log" 2>/dev/null || true
  tail -n 30 "$log" 2>/dev/null || echo "(no serial log)"
  [ "$rc" = "0" ] \
    || die "$mode boot failed (driver rc=$rc; see $log)"
  echo "boot $mode: OK ($expect)"
}

if [ "$LUKS" = "1" ]; then
  boot_luks write CRABBY_PERSIST_WRITE_OK "$LUKS_PASS"
  boot_luks check CRABBY_PERSIST_CHECK_OK "$LUKS_PASS"
  # Wrong passphrase must fail closed: prompt answered, check
  # marker never appears, no half-mounted home.
  boot_luks wrong CRABBY_PERSIST_CHECK_OK "wrong-$LUKS_PASS" fail-closed
  boot_once absent CRABBY_PERSIST_ABSENT_OK ""
  echo "qemu-persistence-test: LUKS OK (write+check persisted encrypted, wrong passphrase failed closed, plain boot stayed non-persistent)"
else
  PERSIST_PARAMS=" persistence persistence-encryption=none"
  boot_once write CRABBY_PERSIST_WRITE_OK "$PERSIST_PARAMS"
  boot_once check CRABBY_PERSIST_CHECK_OK "$PERSIST_PARAMS"
  boot_once absent CRABBY_PERSIST_ABSENT_OK ""
  echo "qemu-persistence-test: OK (write+check persisted, plain boot stayed non-persistent)"
fi

#!/bin/sh
# QEMU power-loss / recovery harness groundwork (Leap 6,
# gate 3 in docs/DISTRO_INSTALLER.md).
#
# Intended proof, once the guest side exists: boot the ISO
# with a blank virtual disk attached, the installer executes
# the checked plan (crabby.installprobe=install +
# crabby.installtoken=<token> on the kernel line, gated like
# crabby.smoke=1) writing its crash-recovery journal as it
# goes, this harness kills QEMU mid-install (simulated power
# loss: SIGKILL to the whole process group, no guest
# shutdown), then reboots and the recovery surface must
# classify the journal correctly for the scenario and print
# CRABBY_RECOVERY_<SCENARIO> on serial.
#
# Honest state today: installer execute_real does NOT exist
# yet and the guest does not write an install journal during a
# real install. The recovery probe surface exists
# (crabby-boot-smoke recovery mode classifies the canonical
# journal via crabby-installer --journal-status and emits
# CRABBY_RECOVERY_<SCENARIO> only on a matching verdict), but
# with no guest journal writing it fails closed in a real run.
# A green QEMU power-loss run is still owed
# (TESTING_BACKLOG). So this harness:
#   --dry-run   writes the scenario journal fixture +
#               manifest and prints the install boot,
#               power-loss kill, and recovery boot steps
#               that would run. Proves fixture/plumbing
#               only; proves NOTHING about power loss.
#   --fixture-classify
#               writes all five scenario journal fixtures
#               and asserts the real installer binary's
#               --journal-status verdicts against them.
#               Proves the classifier contract only;
#               proves NOTHING about power loss. Without
#               CRABBY_INSTALLER_BIN it exits 2 -- never a
#               fake green.
#   <iso>       refuses clearly (exit 2) unless
#               CRABBY_POWERLOSS_HARNESS_ACK=execute-real-owed
#               is set, because without execute_real + guest
#               journal writing the run can only time out --
#               a timeout is not evidence. With the ack it
#               really boots, kills QEMU mid-install, and
#               asserts the recovery marker; that run is
#               expected red until the guest work lands.
# Missing qemu/xorriso/ISO is a clear FAIL, never a silent
# skip that looks green.
#
# Scenarios (journal state at the moment of power loss):
#   resume             destructive job done, transient job
#                      started -> resume from that job
#   manual-destructive destructive job started -> manual
#                      intervention required
#   not-started        validated, nothing dispatched ->
#                      not started
#   completed          every job done, phase completed ->
#                      completed
#   corrupt            truncated/garbage journal -> load
#                      refuses (rc1)
#
# Usage:
#   packaging/distro/qemu-powerloss-test.sh --dry-run [work-dir] [scenario]
#   packaging/distro/qemu-powerloss-test.sh --fixture-classify [work-dir]
#   packaging/distro/qemu-powerloss-test.sh <iso> [log-dir] [scenario]
# Env: QEMU_TIMEOUT_SECS (420/boot), QEMU_MEMORY_MB (2048),
#      KEEP_WORK=1 keeps temp dir,
#      CRABBY_INSTALLER_BIN (fixture-classify only).
set -eu
TIMEOUT="${QEMU_TIMEOUT_SECS:-420}"
MEMORY="${QEMU_MEMORY_MB:-2048}"
TOKEN="crabby-powerloss-fixture"
# Fixed fake manifest digest: 64 lowercase hex chars, the
# shape valid_digest in install_journal.rs requires. It
# seals no real manifest; fixtures only.
DIGEST="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

# Env knobs reach `timeout`, qemu -m and the poll loop
# verbatim; reject anything that is not a plain bounded
# integer (no sign/space/suffix, length-capped so the shell
# test builtin cannot overflow) before any work starts.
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

check_scenario() { # scenario
  case "$1" in
    resume|manual-destructive|not-started|completed|corrupt) ;;
    *) usage_die "unknown scenario: $1 (expected resume, manual-destructive, not-started, completed or corrupt)" ;;
  esac
}

# Expected --journal-status verdict line prefix per scenario
# (verdict_summary in install_journal.rs). Corrupt has no
# verdict line: load refuses with rc1.
expect_verdict() { # scenario
  case "$1" in
    resume) printf '%s' 'verdict: resume: continue the install from job' ;;
    manual-destructive) printf '%s' 'verdict: manual intervention required:' ;;
    not-started) printf '%s' 'verdict: not started:' ;;
    completed) printf '%s' 'verdict: completed:' ;;
    corrupt) printf '%s' 'load-refusal (rc1, no verdict line)' ;;
  esac
}

expect_rc() { # scenario
  case "$1" in
    corrupt) printf '%s' '1' ;;
    *) printf '%s' '0' ;;
  esac
}

recovery_marker() { # scenario
  printf 'CRABBY_RECOVERY_%s' "$(printf '%s' "$1" | tr 'a-z-' 'A-Z_')"
}

# Refuse a path with any symlinked component: harness
# outputs (journal fixtures, manifest, disk image) must
# land where the spelled path says, never through a link
# planted in a work dir. The final component is checked
# too.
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

# A caller-supplied work dir receives the journal fixture,
# manifest or logs; refuse system/spelled paths and
# symlinked components before mkdir creates anything
# through a link.
check_work_dir() { # work-dir (refusals are usage-class rc2)
  case "$1" in
    /dev|/dev/*|/proc|/proc/*|/sys|/sys/*)
      echo "FAIL: refusing system path for work dir: $1" >&2; exit 2 ;;
    *//*|..|../*|*/..|*/../*)
      echo "FAIL: refusing spelled path for work dir: $1" >&2; exit 2 ;;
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
    echo "FAIL: work dir is not a directory: $1" >&2; exit 2
  fi
}

# The virtual disk is truncated to size, so it gets the
# persistence-image treatment: never an existing file,
# never a symlink or symlinked parent, never a system
# path, never a spelled-around path.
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

# Fixture/manifest destinations are never overwritten: a
# planted or leftover file must not be destroyed, and
# re-running into the same dir refuses, deliberate.
check_new_file() { # dest
  refuse_symlink_components "$1"
  [ ! -e "$1" ] && [ ! -L "$1" ] \
    || die "refusing to overwrite existing file: $1"
}

# Canonical journal fixture for a scenario, in the exact
# render() form of install_journal.rs: header, fixed-order
# identity lines, one job= line per job, exactly one
# trailing newline. Job set is partition (destructive
# class by module name, whatever the flag says), mount
# (transient) and unpackfs (restartable), so classify()
# yields the scenario verdicts:
#   resume:  partition done, mount started -> Resume
#   manual:  partition started -> destructive-job-
#            interrupted, manual intervention
#   not-started: phase validated -> NotStarted
#   completed: phase completed, all done -> Completed
#   corrupt: header + garbage line -> parse refuses
write_journal() { # scenario dest
  check_new_file "$2"
  case "$1" in
    resume) _phase=running; _p=done; _m=started; _u=pending ;;
    manual-destructive) _phase=running; _p=started; _m=pending; _u=pending ;;
    not-started) _phase=validated; _p=pending; _m=pending; _u=pending ;;
    completed) _phase=completed; _p=done; _m=done; _u=done ;;
    corrupt)
      printf '%s\n' 'crabby-install-journal v1' 'garbage=truncated' > "$2"
      return 0 ;;
  esac
  {
    printf '%s\n' 'crabby-install-journal v1'
    printf 'manifest_digest=%s\n' "$DIGEST"
    printf '%s\n' 'disk_device=/dev/vda'
    printf '%s\n' 'disk_serial=WD-WCC4N1234567'
    printf '%s\n' 'mode=erase-disk'
    printf 'phase=%s\n' "$_phase"
    printf '%s\n' 'failure_code='
    printf 'job=partition destructive=true phase=%s\n' "$_p"
    printf 'job=mount destructive=false phase=%s\n' "$_m"
    printf 'job=unpackfs destructive=false phase=%s\n' "$_u"
  } > "$2"
}

write_manifest() { # scenario dest
  check_new_file "$2"
  {
    echo "scenario=$1"
    echo "expect_verdict=$(expect_verdict "$1")"
    echo "expect_rc=$(expect_rc "$1")"
    echo "expect_recovery_marker=$(recovery_marker "$1")"
    echo "journal=install-journal.txt"
    echo "execute_real=owed-not-implemented"
    echo "guest_journal_writing=owed-not-implemented"
    echo "recovery_probe=implemented-journal-classifier-surface"
    echo "green_powerloss_run=owed"
  } > "$2"
}

install_cmdline() { # scenario
  # crabby.powerlossscenario tells the (owed) guest install
  # probe which journal state to reach before the harness
  # cuts power; today nothing in the guest reads it.
  printf 'boot=live components hostname=crabby username=crabby console=ttyS0,115200 crabby.smoke=1 crabby.installprobe=install crabby.installtoken=%s crabby.powerlossscenario=%s' "$TOKEN" "$1"
}
recovery_cmdline() { # scenario
  # The recovery probe mode is owed guest work; this is the
  # command line it will be asked to honour.
  printf 'boot=live components hostname=crabby username=crabby console=ttyS0,115200 crabby.smoke=1 crabby.installprobe=recovery crabby.installtoken=%s crabby.powerlossscenario=%s' "$TOKEN" "$1"
}

case "${1:-}" in
  --dry-run)
    [ "$#" -le 3 ] || usage_die "qemu-powerloss-test.sh --dry-run [work-dir] [scenario]"
    WORK="${2:-$(mktemp -d)}"; SCENARIO="${3:-resume}"
    check_scenario "$SCENARIO"
    [ "$#" -ge 2 ] && check_work_dir "$WORK"
    mkdir -p "$WORK"
    # Preflight both destinations before writing either,
    # so a refused manifest cannot leave a lone journal.
    check_new_file "$WORK/install-journal.txt"
    check_new_file "$WORK/powerloss-manifest.txt"
    write_journal "$SCENARIO" "$WORK/install-journal.txt"
    write_manifest "$SCENARIO" "$WORK/powerloss-manifest.txt"
    echo "dry-run: no ISO booted, no power cut; scenario=$SCENARIO journal fixture: $WORK/install-journal.txt"
    echo "  install boot: qemu-system-x86_64 -m $MEMORY -kernel <extracted-vmlinuz> -initrd <extracted-initrd> -append \"$(install_cmdline "$SCENARIO")\" -cdrom <iso> -boot d -drive file=$WORK/install-disk.img,format=raw,if=ide,index=1,media=disk -display none -serial file:$WORK/serial-install.log -monitor none -no-reboot  [expect CRABBY_INSTALL_STARTED on serial]"
    echo "  power loss:   kill -KILL -<qemu-process-group> once CRABBY_INSTALL_STARTED is seen (simulated power loss; no guest shutdown, journal left exactly as last synced)"
    echo "  recovery boot: qemu-system-x86_64 -m $MEMORY -kernel <extracted-vmlinuz> -initrd <extracted-initrd> -append \"$(recovery_cmdline "$SCENARIO")\" -cdrom <iso> -boot d -drive file=$WORK/install-disk.img,format=raw,if=ide,index=1,media=disk -display none -serial file:$WORK/serial-recovery.log -monitor none -no-reboot  [expect $(recovery_marker "$SCENARIO") on serial; journal verdict: $(expect_verdict "$SCENARIO")]"
    echo "qemu-powerloss-test: DRY-RUN OK (fixture/plumbing only; execute_real + guest journal writing + green power-loss run still owed)"
    exit 0 ;;
  --fixture-classify)
    [ "$#" -le 2 ] || usage_die "qemu-powerloss-test.sh --fixture-classify [work-dir]"
    # The whole point is asserting the real classifier;
    # without the real binary there is nothing to assert.
    if [ -z "${CRABBY_INSTALLER_BIN:-}" ]; then
      echo "FAIL: CRABBY_INSTALLER_BIN is unset" >&2
      echo "fixture-classify needs the real crabby-installer binary to assert" >&2
      echo "--journal-status verdicts; refusing to fake a green classifier proof." >&2
      exit 2
    fi
    if [ -L "$CRABBY_INSTALLER_BIN" ] || [ ! -f "$CRABBY_INSTALLER_BIN" ] \
        || [ ! -x "$CRABBY_INSTALLER_BIN" ]; then
      echo "FAIL: CRABBY_INSTALLER_BIN is not an executable regular file (symlinks refused): $CRABBY_INSTALLER_BIN" >&2
      echo "fixture-classify needs the real crabby-installer binary to assert" >&2
      echo "--journal-status verdicts; refusing to fake a green classifier proof." >&2
      exit 2
    fi
    WORK="${2:-$(mktemp -d)}"
    [ "$#" -ge 2 ] && check_work_dir "$WORK"
    mkdir -p "$WORK"
    for SCENARIO in resume manual-destructive not-started completed corrupt; do
      DIR="$WORK/$SCENARIO"
      refuse_symlink_components "$DIR/install-journal.txt"
      if [ -e "$DIR" ] && [ ! -d "$DIR" ]; then
        die "scenario dir is not a directory: $DIR"
      fi
      mkdir -p "$DIR"
      write_journal "$SCENARIO" "$DIR/install-journal.txt"
      set +e
      OUT=$("$CRABBY_INSTALLER_BIN" --journal-status "$DIR/install-journal.txt" 2>&1)
      RC=$?
      set -e
      WANT_RC=$(expect_rc "$SCENARIO")
      if [ "$SCENARIO" = corrupt ]; then
        # Load refusal: rc1 and no verdict line at all.
        if [ "$RC" != "$WANT_RC" ] \
            || printf '%s\n' "$OUT" | grep -q '^verdict:'; then
          echo "FAIL: fixture-classify corrupt: expected rc=$WANT_RC load refusal with no verdict line, got rc=$RC:" >&2
          printf '%s\n' "$OUT" >&2
          exit 1
        fi
      else
        WANT_PREFIX=$(expect_verdict "$SCENARIO")
        if [ "$RC" != "$WANT_RC" ] \
            || ! printf '%s\n' "$OUT" | EXPECTED="$WANT_PREFIX" awk \
                 'BEGIN { p = ENVIRON["EXPECTED"] }
                  index($0, p) == 1 { found = 1 }
                  END { exit !found }'; then
          echo "FAIL: fixture-classify $SCENARIO: expected rc=$WANT_RC and a line starting '$WANT_PREFIX', got rc=$RC:" >&2
          printf '%s\n' "$OUT" >&2
          exit 1
        fi
      fi
      echo "fixture-classify $SCENARIO: OK (rc=$RC, $(expect_verdict "$SCENARIO"))"
    done
    echo "qemu-powerloss-test: FIXTURE-CLASSIFY OK (classifier contract only; execute_real + guest journal writing + green power-loss run still owed)"
    exit 0 ;;
esac

[ "$#" -ge 1 ] && [ "$#" -le 3 ] \
  || usage_die "qemu-powerloss-test.sh <iso> [log-dir] [scenario]"
case "$1" in --*) usage_die "qemu-powerloss-test.sh <iso> [log-dir] [scenario]" ;; esac
ISO="$1"
LOG_DIR="${2:-}"; SCENARIO="${3:-resume}"
check_scenario "$SCENARIO"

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
[ -f "$ISO" ] || die "ISO not found: $ISO"
command -v qemu-system-x86_64 >/dev/null \
  || die "qemu-system-x86_64 not installed (power-loss harness cannot run; not a pass)"
command -v xorriso >/dev/null \
  || die "xorriso not installed (needed to extract kernel/initrd; not a pass)"
[ -z "$LOG_DIR" ] || check_work_dir "$LOG_DIR"
if [ "${CRABBY_POWERLOSS_HARNESS_ACK:-}" != "execute-real-owed" ]; then
  echo "FAIL: installer execute_real and guest journal writing are not implemented yet" >&2
  echo "Nothing installs to the virtual disk or writes an install journal" >&2
  echo "in the guest yet, so a power-loss run could only time out waiting" >&2
  echo "for CRABBY_INSTALL_STARTED -- a timeout is not evidence." >&2
  echo "Set CRABBY_POWERLOSS_HARNESS_ACK=execute-real-owed to boot, cut" >&2
  echo "power mid-install and assert $(recovery_marker "$SCENARIO") anyway" >&2
  echo "(expected red until gate 3 guest work lands)." >&2
  echo "Refusing to fake a green power-loss proof." >&2
  exit 2
fi

# Real sequence skeleton. Expected red until execute_real,
# guest journal writing and the recovery probe land: the
# install boot will not print CRABBY_INSTALL_STARTED, and
# this harness will say so plainly instead of passing.
WORK=$(mktemp -d)
QPID=""
cleanup() {
  if [ -n "$QPID" ]; then
    kill -KILL -- "-$QPID" 2>/dev/null || kill -KILL "$QPID" 2>/dev/null || true
  fi
  if [ "${KEEP_WORK:-0}" != "1" ]; then rm -rf "$WORK"; fi
}
trap cleanup EXIT INT TERM
if [ "${KEEP_WORK:-0}" = "1" ]; then echo "work dir kept: $WORK"; fi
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
check_disk_dest "$WORK/install-disk.img"
truncate -s 8G "$WORK/install-disk.img" 2>/dev/null \
  || dd if=/dev/zero of="$WORK/install-disk.img" bs=1M count=8192 2>/dev/null
[ -f "$WORK/install-disk.img" ] || die "virtual disk not created: $WORK/install-disk.img"
echo "virtual disk OK: $WORK/install-disk.img (8GiB sparse regular file)"
ACCEL="tcg"; CPU="qemu64"
if [ -w /dev/kvm ]; then ACCEL="kvm:tcg"; CPU="host"; fi
MARKER=$(recovery_marker "$SCENARIO")
echo "accel: $ACCEL  memory: ${MEMORY}MB  timeout/boot: ${TIMEOUT}s  scenario: $SCENARIO  expect: $MARKER"

# Install boot, in its own session/process group (setsid)
# so the power-loss step can SIGKILL the whole group --
# QEMU and anything it spawned -- with no guest shutdown.
INSTALL_LOG="$WORK/serial-install.log"
echo "--- boot: install (expect CRABBY_INSTALL_STARTED, then power loss) ---"
setsid qemu-system-x86_64 \
  -machine "accel=$ACCEL" -cpu "$CPU" -smp 2 -m "$MEMORY" \
  -kernel "$WORK/vmlinuz" -initrd "$WORK/initrd" \
  -append "$(install_cmdline "$SCENARIO")" \
  -cdrom "$ISO" -boot d \
  -drive "file=$WORK/install-disk.img,format=raw,if=ide,index=1,media=disk" \
  -display none -serial "file:$INSTALL_LOG" -monitor none -no-reboot &
QPID=$!
ELAPSED=0
while :; do
  if grep -q 'CRABBY_INSTALL_STARTED' "$INSTALL_LOG" 2>/dev/null; then
    break
  fi
  if grep -q 'CRABBY_INSTALL_FAIL' "$INSTALL_LOG" 2>/dev/null; then
    tail -n 30 "$INSTALL_LOG" 2>/dev/null || true
    die "guest install probe reported CRABBY_INSTALL_FAIL before power loss (see $INSTALL_LOG)"
  fi
  if ! kill -0 "$QPID" 2>/dev/null; then
    set +e; wait "$QPID"; QRC=$?; set -e; QPID=""
    [ -n "$LOG_DIR" ] && cp "$INSTALL_LOG" "$LOG_DIR/serial-install.log" 2>/dev/null || true
    tail -n 30 "$INSTALL_LOG" 2>/dev/null || echo "(no serial log)"
    die "install boot: QEMU exited (rc=$QRC) before CRABBY_INSTALL_STARTED; execute_real/guest journal writing owed (see $INSTALL_LOG)"
  fi
  if [ "$ELAPSED" -ge "$TIMEOUT" ]; then
    [ -n "$LOG_DIR" ] && cp "$INSTALL_LOG" "$LOG_DIR/serial-install.log" 2>/dev/null || true
    tail -n 30 "$INSTALL_LOG" 2>/dev/null || echo "(no serial log)"
    die "install boot: CRABBY_INSTALL_STARTED not in serial log after ${TIMEOUT}s; execute_real/guest journal writing owed (see $INSTALL_LOG)"
  fi
  sleep 1
  ELAPSED=$((ELAPSED + 1))
done
if ! kill -0 "$QPID" 2>/dev/null; then
  set +e; wait "$QPID"; QRC=$?; set -e; QPID=""
  [ -n "$LOG_DIR" ] && cp "$INSTALL_LOG" "$LOG_DIR/serial-install.log" 2>/dev/null || true
  die "install boot: guest powered off after CRABBY_INSTALL_STARTED (rc=$QRC) instead of installing; execute_real/guest journal writing owed, no power loss was simulated (see $INSTALL_LOG)"
fi
echo "install started after ~${ELAPSED}s; cutting power (SIGKILL to QEMU process group $QPID)"
kill -KILL -- "-$QPID" 2>/dev/null || kill -KILL "$QPID" 2>/dev/null \
  || die "power-loss step: could not kill QEMU process group $QPID"
set +e; wait "$QPID"; QRC=$?; set -e; QPID=""
echo "power loss done: QEMU reaped (rc=$QRC); journal left exactly as last synced"
[ -n "$LOG_DIR" ] && cp "$INSTALL_LOG" "$LOG_DIR/serial-install.log" 2>/dev/null || true

# Recovery boot: same ISO + disk, recovery probe must
# classify the journal left by the power loss and print
# the scenario marker.
RECOVERY_LOG="$WORK/serial-recovery.log"
echo "--- boot: recovery (expect $MARKER) ---"
set +e
timeout --foreground "$TIMEOUT" qemu-system-x86_64 \
  -machine "accel=$ACCEL" -cpu "$CPU" -smp 2 -m "$MEMORY" \
  -kernel "$WORK/vmlinuz" -initrd "$WORK/initrd" \
  -append "$(recovery_cmdline "$SCENARIO")" \
  -cdrom "$ISO" -boot d \
  -drive "file=$WORK/install-disk.img,format=raw,if=ide,index=1,media=disk" \
  -display none -serial "file:$RECOVERY_LOG" -monitor none -no-reboot
QRC=$?
set -e
[ -n "$LOG_DIR" ] && cp "$RECOVERY_LOG" "$LOG_DIR/serial-recovery.log" 2>/dev/null || true
tail -n 30 "$RECOVERY_LOG" 2>/dev/null || echo "(no serial log)"
if grep -q 'CRABBY_RECOVERY_FAIL' "$RECOVERY_LOG" 2>/dev/null; then
  die "guest recovery probe reported CRABBY_RECOVERY_FAIL for scenario $SCENARIO (see $RECOVERY_LOG)"
fi
grep -q "$MARKER" "$RECOVERY_LOG" 2>/dev/null \
  || die "recovery boot: $MARKER not in serial log (qemu rc=$QRC; recovery surface owed; see $RECOVERY_LOG)"
echo "qemu-powerloss-test: OK (power cut mid-install; recovery classified scenario $SCENARIO as $MARKER)"

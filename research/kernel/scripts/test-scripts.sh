#!/usr/bin/env bash
# Offline regression tests for qemu-smoke.sh and build-user-elfs.sh.
#
# What this proves: the scripts' argument/input validation, exit
# codes, and (for qemu-smoke) verdict logic against stubbed
# cargo/QEMU/rustc, plus build-user-elfs staging/atomicity in a
# fixture tree with the real GNU as/ld.
#
# What this does NOT prove: anything about the kernel. No QEMU is
# run, no UEFI image is built, no boot happens. The real smoke
# test remains scripts/qemu-smoke.sh on a host with qemu + OVMF +
# the x86_64-unknown-uefi target; real-hardware boot remains
# untested. Do not cite a pass here as boot evidence.
#
# Takes no arguments. Exit 0 = all cases passed, 1 = a case
# failed, 2 = usage/requirement error. Needs bash, python3, GNU
# as/ld (for the build-user-elfs fixture cases).
set -u
set -o pipefail

if [ "$#" -ne 0 ]; then
    echo "usage: $0  (no arguments)" >&2
    exit 2
fi
for tool in python3 as ld; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: $tool not found; cannot run script tests" >&2
        exit 2
    fi
done

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d)" || exit 2
trap 'rm -rf "$WORK"' EXIT
trap 'rm -rf "$WORK"; exit 130' INT
trap 'rm -rf "$WORK"; exit 143' TERM

PASS=0
FAIL=0
OUT="$WORK/last-output.txt"

# run_case <name> <expected-exit> <command...>
run_case() {
    name="$1"; want="$2"; shift 2
    "$@" >"$OUT" 2>&1
    got=$?
    if [ "$got" -eq "$want" ]; then
        PASS=$((PASS + 1))
        echo "ok   $name (exit $got)"
    else
        FAIL=$((FAIL + 1))
        echo "FAIL $name: exit $got, want $want; output:" >&2
        head -c 4096 "$OUT" >&2
        echo >&2
    fi
}

# check <name> <command...> : passes if the command exits 0.
check() {
    name="$1"; shift
    if "$@" >"$OUT" 2>&1; then
        PASS=$((PASS + 1))
        echo "ok   $name"
    else
        FAIL=$((FAIL + 1))
        echo "FAIL $name" >&2
        head -c 4096 "$OUT" >&2
        echo >&2
    fi
}

# ---------- qemu-smoke.sh fixture (stubbed cargo/qemu/rustc) ----------
QFIX="$WORK/kernel"
mkdir -p "$QFIX/scripts" "$QFIX/crates/crabby-boot-uefi" "$WORK/stubbin" "$WORK/home"
cp "$SCRIPT_DIR/qemu-smoke.sh" "$QFIX/scripts/"
echo '[workspace]' > "$QFIX/Cargo.toml"

cat > "$WORK/stubbin/cargo" <<'EOF'
#!/usr/bin/env bash
# Stub: pretend the UEFI build succeeded.
mkdir -p "${CARGO_TARGET_DIR:-target}/x86_64-unknown-uefi/release"
printf 'MZ-stub-efi' > "${CARGO_TARGET_DIR:-target}/x86_64-unknown-uefi/release/crabby-boot-uefi.efi"
EOF
cat > "$WORK/stubbin/rustc" <<EOF
#!/usr/bin/env bash
# Stub: report an existing target-libdir so the target check passes.
echo "$WORK"
EOF
cat > "$WORK/stubbin/qemu-system-x86_64" <<'EOF'
#!/usr/bin/env bash
# Stub QEMU: write the canned serial log to the -serial file, then
# hang like the real kernel does, until the script kills us.
log=""
prev=""
for arg in "$@"; do
    if [ "$prev" = "-serial" ]; then
        log="${arg#file:}"
    fi
    prev="$arg"
done
[ -n "$log" ] && cp "$STUB_SERIAL_LOG" "$log"
exec sleep 30
EOF
chmod +x "$WORK/stubbin/cargo" "$WORK/stubbin/rustc" "$WORK/stubbin/qemu-system-x86_64"

printf 'code' > "$WORK/OVMF_CODE.fd"
printf 'vars' > "$WORK/OVMF_VARS.fd"

MARKERS="CRABBY-KERNEL-PCI-OK
CRABBY-KERNEL-VIRTIO-PROBE-OK
CRABBY-KERNEL-NVME-PROBE-OK
CRABBY-KERNEL-HEAP-OK
CRABBY-KERNEL-SCHED-OK
CRABBY-KERNEL-USER-OK
CRABBY-KERNEL-ELF-OK
CRABBY-KERNEL-SYSCALL-OK
CRABBY-KERNEL-PREEMPT-OK
CRABBY-KERNEL-CPU-IRQ-OK
CRABBY-KERNEL-HELLO-OK"

# Serial lines are CRLF (the kernel's Serial writer adds \r).
write_log() { printf '%s\n' "$1" | sed 's/$/\r/' > "$WORK/serial.log"; }

run_smoke() {
    env -i HOME="$WORK/home" PATH="$WORK/stubbin:/usr/bin:/bin" \
        TMPDIR="$WORK" STUB_SERIAL_LOG="$WORK/serial.log" \
        OVMF_CODE="${OVMF_CODE_OVERRIDE:-$WORK/OVMF_CODE.fd}" \
        OVMF_VARS="${OVMF_VARS_OVERRIDE:-$WORK/OVMF_VARS.fd}" \
        bash "$QFIX/scripts/qemu-smoke.sh" "$@"
}

write_log "$MARKERS"
run_case "qemu: all exact markers pass" 0 run_smoke

write_log "$MARKERS
CRABBY-KERNEL-PANIC: late panic after HELLO-OK"
run_case "qemu: PANIC after all markers fails" 1 run_smoke

write_log "$MARKERS
CRABBY-KERNEL-FAIL heap self-test"
run_case "qemu: FAIL line alongside markers fails" 1 run_smoke

write_log "$(printf '%s\n' "$MARKERS" | sed 's/-OK$/-OKAY/')"
run_case "qemu: substring markers (…-OKAY) do not pass" 1 run_smoke

write_log "$(printf '%s\n' "$MARKERS" | sed 's/^/NOT-/')"
run_case "qemu: prefixed markers do not pass" 1 run_smoke

write_log "$MARKERS
CRABBY-KERNEL-CPU-OK-NO-KEY (timer ok; no keyboard IRQ seen)"
run_case "qemu: CPU-OK-NO-KEY alongside IRQ-OK fails" 1 run_smoke

write_log "$(printf '%s\n' "$MARKERS" | grep -v HELLO)"
run_case "qemu: one missing marker fails" 1 run_smoke

write_log "$(printf '%s\n' "$MARKERS" | tac)"
run_case "qemu: reversed marker order fails" 1 run_smoke

write_log "$MARKERS
CRABBY-KERNEL-HELLO-OK"
run_case "qemu: duplicate marker fails" 1 run_smoke

run_case "qemu: unknown argument" 2 run_smoke --bogus

OVMF_CODE_OVERRIDE="$WORK/nope.fd" run_case "qemu: missing firmware" 2 run_smoke; unset OVMF_CODE_OVERRIDE

mkdir -p "$WORK/comma,dir"
printf 'code' > "$WORK/comma,dir/OVMF_CODE.fd"
OVMF_CODE_OVERRIDE="$WORK/comma,dir/OVMF_CODE.fd" \
    run_case "qemu: comma in firmware path refused" 2 run_smoke; unset OVMF_CODE_OVERRIDE

truncate -s 65M "$WORK/OVMF_VARS_BIG.fd"
OVMF_VARS_OVERRIDE="$WORK/OVMF_VARS_BIG.fd" \
    run_case "qemu: oversize VARS refused before copy" 2 run_smoke; unset OVMF_VARS_OVERRIDE

ln -s "$WORK/OVMF_CODE.fd" "$WORK/OVMF_VARS_ALIAS.fd"
OVMF_VARS_OVERRIDE="$WORK/OVMF_VARS_ALIAS.fd" \
    run_case "qemu: VARS symlink-alias of CODE refused" 2 run_smoke; unset OVMF_VARS_OVERRIDE

# ---------- build-user-elfs.sh fixture (real as/ld) ----------
USER_SRC="$SCRIPT_DIR/../crates/crabby-boot-uefi/user"

make_build_fixture() {
    # $1 = fixture root; fresh copy each time.
    rm -rf "$1"
    mkdir -p "$1/scripts" "$1/crates/crabby-boot-uefi/user"
    cp "$SCRIPT_DIR/build-user-elfs.sh" "$1/scripts/"
    cp "$USER_SRC/init.S" "$USER_SRC/rogue.S" "$USER_SRC/user.ld" \
        "$1/crates/crabby-boot-uefi/user/"
    for elf in init-a.elf init-b.elf rogue.elf; do
        printf 'stale-%s' "$elf" > "$1/crates/crabby-boot-uefi/user/$elf"
    done
}

BFIX="$WORK/buildfix"
make_build_fixture "$BFIX"
run_case "build: rebuilds all three ELFs" 0 bash "$BFIX/scripts/build-user-elfs.sh"
check "build: init-a.elf has ELF magic" \
    bash -c "[ \"\$(head -c 4 '$BFIX/crates/crabby-boot-uefi/user/init-a.elf' | od -An -tx1 | tr -d ' \\n')\" = 7f454c46 ]"
check "build: no temp dirs left behind" \
    bash -c "ls -a '$BFIX/crates/crabby-boot-uefi/user' | grep -qv build\\. || ! ls -a '$BFIX/crates/crabby-boot-uefi/user' | grep -q -- '-build\\.'"

# A broken rogue.S must not leave a mixed set: staging is all-or-
# nothing, so the stale ELFs survive byte-for-byte.
make_build_fixture "$BFIX"
echo 'this is not assembly @@@' >> "$BFIX/crates/crabby-boot-uefi/user/rogue.S"
run_case "build: broken rogue.S fails" 1 bash "$BFIX/scripts/build-user-elfs.sh"
check "build: failed build leaves all ELFs untouched" \
    bash -c "grep -qx 'stale-init-a.elf' '$BFIX/crates/crabby-boot-uefi/user/init-a.elf' && grep -qx 'stale-init-b.elf' '$BFIX/crates/crabby-boot-uefi/user/init-b.elf' && grep -qx 'stale-rogue.elf' '$BFIX/crates/crabby-boot-uefi/user/rogue.elf'"

# Output as symlink-to-directory: plain mv would move the ELF
# inside it and claim success; must refuse, dir stays empty.
make_build_fixture "$BFIX"
mkdir -p "$WORK/elfdir"
rm "$BFIX/crates/crabby-boot-uefi/user/init-a.elf"
ln -s "$WORK/elfdir" "$BFIX/crates/crabby-boot-uefi/user/init-a.elf"
run_case "build: output symlink-to-dir refused" 1 bash "$BFIX/scripts/build-user-elfs.sh"
check "build: symlink target dir untouched" \
    bash -c "[ -z \"\$(ls -A '$WORK/elfdir')\" ] && [ -L '$BFIX/crates/crabby-boot-uefi/user/init-a.elf' ]"

# Output as symlink-to-file: the link itself is replaced, the
# target file is not written through.
make_build_fixture "$BFIX"
printf 'victim' > "$WORK/victim.bin"
rm "$BFIX/crates/crabby-boot-uefi/user/init-a.elf"
ln -s "$WORK/victim.bin" "$BFIX/crates/crabby-boot-uefi/user/init-a.elf"
run_case "build: output symlink-to-file replaced itself" 0 bash "$BFIX/scripts/build-user-elfs.sh"
check "build: symlink target not written through" \
    bash -c "grep -qx victim '$WORK/victim.bin' && [ ! -L '$BFIX/crates/crabby-boot-uefi/user/init-a.elf' ]"

# Symlinked source and symlinked user/ dir are refused.
make_build_fixture "$BFIX"
rm "$BFIX/crates/crabby-boot-uefi/user/init.S"
ln -s "$USER_SRC/init.S" "$BFIX/crates/crabby-boot-uefi/user/init.S"
run_case "build: symlinked source refused" 1 bash "$BFIX/scripts/build-user-elfs.sh"

make_build_fixture "$BFIX"
mv "$BFIX/crates/crabby-boot-uefi/user" "$BFIX/real-user"
ln -s "$BFIX/real-user" "$BFIX/crates/crabby-boot-uefi/user"
run_case "build: symlinked user/ dir refused" 1 bash "$BFIX/scripts/build-user-elfs.sh"

run_case "build: unknown argument" 2 bash "$BFIX/scripts/build-user-elfs.sh" --bogus

echo
echo "script tests: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]

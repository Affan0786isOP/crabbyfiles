#!/usr/bin/env bash
# CrabbyFiles macOS GUI smoke for GitHub Actions (macos-latest, arm64).
# Hard asserts: process alive, single instance. Window title / screenshot
# are best-effort: runner sessions often deny Accessibility/Screen
# Recording, so failures there are reported, not fatal.
set -u
# Strict args: extra arguments were silently ignored, and an
# empty/flag-shaped EXE or OUT fell through to the defaults and
# still created directories / launched a process. Refuse rc2
# before any mkdir or launch.
if [ "$#" -gt 2 ]; then
  echo "usage: macos-smoke.sh [EXE [OUT_DIR]]" >&2; exit 2
fi
for arg in "$@"; do
  case "$arg" in
    ""|-*) echo "usage: macos-smoke.sh [EXE [OUT_DIR]]" >&2; exit 2 ;;
  esac
done
EXE="${1:-target/release/crabbyfiles}"
OUT="${2:-smoke-out}"
# Output guard: logs/screenshots were appended/written through a
# symlinked OUT dir or symlinked log destination into its target.
# Refuse rc2 before any mkdir or launch, mirroring the packaging
# output guards. macOS's own /tmp, /var, /etc links to private/*
# are exempt so runner temp dirs keep working; the resolved path
# is re-checked against the system list.
check_system_out() { # $1 = absolute output dir
  case "$1" in
    /|/bin|/bin/*|/boot|/boot/*|/dev|/dev/*|/etc|/etc/*|\
    /home|/lib|/lib/*|/lib64|/lib64/*|/opt|/opt/*|/private|\
    /private/etc|/private/etc/*|/private/root|/private/root/*|\
    /private/tmp|/private/var|/proc|/proc/*|/root|/root/*|\
    /sbin|/sbin/*|/sys|/sys/*|/tmp|/usr|/usr/*|/Users|/var|\
    /System|/System/*|/Library|/Library/*)
      echo "error: refusing system directory as output dir: $1" >&2
      exit 2 ;;
  esac
}
case "$OUT" in
  ''|-*|*//*|.|..|./*|../*|*/.|*/..|*/./*|*/../*)
    echo "error: refusing unsafe output dir: '$OUT'" >&2; exit 2 ;;
esac
[ "$OUT" = / ] || OUT=${OUT%/}
case "$OUT" in
  /*) ;;
  *) OUT="$(pwd -P)/$OUT" ;;
esac
check_system_out "$OUT"
_p=
_rest=${OUT#/}
while [ -n "$_rest" ]; do
  case "$_rest" in
    */*) _comp=${_rest%%/*}; _rest=${_rest#*/} ;;
    *) _comp=$_rest; _rest= ;;
  esac
  _p="$_p/$_comp"
  if [ -L "$_p" ]; then
    case "$_p" in
      /tmp|/var|/etc) ;;
      *) echo "error: refusing symlinked output dir component: $_p" >&2
         exit 2 ;;
    esac
  elif [ -e "$_p" ] && [ ! -d "$_p" ]; then
    echo "error: output dir component is not a directory: $_p" >&2
    exit 2
  fi
done
_exist=$OUT
while [ ! -d "$_exist" ]; do _exist=$(dirname "$_exist"); done
_resolved=$(cd "$_exist" 2>/dev/null && pwd -P) || {
  echo "error: cannot resolve output dir: $OUT" >&2; exit 2; }
check_system_out "$_resolved${OUT#"$_exist"}"
for _dest in macos-smoke.log app-stdout.log app-stderr.log lldb.log \
             01-launch.png 02-single-instance.png; do
  if [ -L "$OUT/$_dest" ] || { [ -e "$OUT/$_dest" ] && [ ! -f "$OUT/$_dest" ]; }; then
    echo "error: refusing symlinked/non-regular output file: $OUT/$_dest" >&2
    exit 2
  fi
done
mkdir -p "$OUT"
LOG="$OUT/macos-smoke.log"
log() { echo "[$(date +%H:%M:%S)] $*" | tee -a "$LOG"; }
FAIL=0
check() { if [ "$2" = 0 ]; then log "PASS $1 $3"; else log "FAIL $1 $3"; FAIL=1; fi; }

ROOT="${RUNNER_TEMP:-/tmp}/crabby-smoke"
FIXTURE="$ROOT/Fixture"
mkdir -p "$FIXTURE/AlphaFolder" "$FIXTURE/BetaFolder" "$ROOT/profile"
echo hello > "$FIXTURE/AlphaFolder/note.txt"
export CRABBY_SETTINGS_FILE="$ROOT/profile/settings.toml"
printf '[migration]\nwizard_done = true\n[nearby]\nvisibility = "hidden"\n' > "$CRABBY_SETTINGS_FILE"
export HOME="$ROOT"

log "arch=$(uname -m) exe=$EXE"
"$EXE" "$FIXTURE" >"$OUT/app-stdout.log" 2>"$OUT/app-stderr.log" &
PID=$!
log "launched pid=$PID"
sleep 5
kill -0 "$PID" 2>/dev/null; check process-alive $? "pid=$PID"
if ! kill -0 "$PID" 2>/dev/null; then
  wait "$PID"; log "app exit code: $?"
  log "stderr:"; cat "$OUT/app-stderr.log" | tee -a "$LOG"
  ls -lt /Users/runner/Library/Logs/DiagnosticReports 2>/dev/null | head -5 | tee -a "$LOG"
  cp /Users/runner/Library/Logs/DiagnosticReports/crabbyfiles*.ips "$OUT/" 2>/dev/null || true
  for f in "$OUT"/*.ips; do [ -f "$f" ] && head -c 4000 "$f" | tee -a "$LOG"; done
  log "lldb backtrace attempt:"
  python3 -c "import subprocess,sys; subprocess.run(['lldb','-b','-o','run','-o','bt all','-o','quit','--',sys.argv[1],sys.argv[2]],timeout=90)" "$EXE" "$FIXTURE" >"$OUT/lldb.log" 2>&1 || true
  tail -60 "$OUT/lldb.log" | tee -a "$LOG"
  ls -R "$ROOT" 2>/dev/null | head -30 | tee -a "$LOG"
fi
ram() { ps -o rss=,pcpu= -p "$PID" 2>/dev/null | awk -v l="$1" '{printf "RAM %s rss=%.1fMB cpu=%s%%\n", l, $1/1024, $2}'; }
ram "t~5s" | tee -a "$LOG"

# Window check via System Events (needs Accessibility; soft)
TITLE=$(osascript -e 'tell application "System Events" to get name of first window of (first process whose unix id is '"$PID"')' 2>>"$LOG" || echo "")
log "window title via System Events: '${TITLE:-<unavailable>}' (soft check)"

# Screenshot (needs Screen Recording; soft)
if screencapture -x "$OUT/01-launch.png" 2>>"$LOG"; then
  log "screenshot 01-launch.png $(stat -f%z "$OUT/01-launch.png" 2>/dev/null) bytes"
else
  log "screenshot FAILED (headless/permission) - soft check"
fi

sleep 25
kill -0 "$PID" 2>/dev/null; check alive-30s $? ""
ram "t=30s" | tee -a "$LOG"

# Single instance: second launch should forward + exit
"$EXE" "$FIXTURE/BetaFolder" >>"$OUT/app-stdout.log" 2>>"$OUT/app-stderr.log" &
PID2=$!
sleep 4
COUNT=$(pgrep -x crabbyfiles | wc -l | tr -d ' ')
[ "$COUNT" = 1 ]; check single-instance $? "crabbyfiles processes=$COUNT (second pid=$PID2)"
screencapture -x "$OUT/02-single-instance.png" 2>/dev/null && log "screenshot 02 ok" || log "screenshot 02 failed (soft)"

sleep 25
kill -0 "$PID" 2>/dev/null; check alive-60s $? ""
ram "t=60s" | tee -a "$LOG"

kill "$PID" 2>/dev/null; sleep 2
kill -9 "$PID" 2>/dev/null
log "app stderr tail:"; tail -5 "$OUT/app-stderr.log" >>"$LOG" 2>/dev/null || true
if [ "$FAIL" = 0 ]; then log "RESULT PASS"; else log "RESULT FAIL"; fi
exit "$FAIL"

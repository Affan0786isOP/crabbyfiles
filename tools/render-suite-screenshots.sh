#!/usr/bin/env bash
# Render every Crabby suite app headless in Light, Dark and Glass into
# screenshots/apps/<app>/<app>-<theme>.png for visual QA.
#
# Usage: tools/render-suite-screenshots.sh [app ...]
#   With no arguments all suite apps are rendered; pass app names
#   (e.g. `mail terminal`) to re-render a subset.
# Requires the debug binaries (cargo build --workspace --bins) and
# python3 with Pillow for PPM -> PNG conversion.
set -u
cd "$(dirname "$0")/.."
BIN=target/debug
OUT=screenshots/apps
fail=0

# app:env-prefix[:extra-args]  (store takes --theme/--render args
# instead; agent-host takes --theme/--render/--demo and keeps its
# agent-host-approval-<theme>.png names; installer is the dry-run
# distro installer prototype)
APPS="
agent-host:
archive:CRABBY_ARCHIVE
backup:CRABBY_BACKUP
browser:CRABBY_BROWSER
calculator:CRABBY_CALCULATOR
calendar:CRABBY_CAL
clipboard:CRABBY_CLIPBOARD
clock:CRABBY_CLOCK
devmgr:CRABBY_DEVMGR
diskmgr:CRABBY_DISKMGR
eventviewer:CRABBY_EV
firewall:CRABBY_FW
image-viewer:CRABBY_IMAGE:--demo
installer:CRABBY_INSTALLER
launcher:CRABBY_LAUNCHER
lock:CRABBY_LOCK
login:CRABBY_LOGIN
mail:CRABBY_MAIL
media:CRABBY_MEDIA
notes:CRABBY_NOTES
notifications:CRABBY_NOTIFICATIONS
office:CRABBY_OFFICE
paint:CRABBY_PAINT
pdf:CRABBY_PDF
quicksettings:CRABBY_QS
recovery:CRABBY_RECOVERY
search:CRABBY_SEARCH
security:CRABBY_SEC
services:CRABBY_SERVICES
shell:CRABBY_SHELL
store:
task-manager:CRABBY_TM
terminal:CRABBY_TERMINAL
text-editor:CRABBY_EDIT
widgets:CRABBY_WIDGETS
wm:CRABBY_WM
"

want() {
    [ $# -eq 0 ] && return 0
    local a
    for a in "$@"; do [ "$a" = "$1" ] && return 0; done
    return 1
}
# shellcheck disable=SC2120
SELECTED=("$@")
# An unknown app name must refuse, not silently render nothing.
for a in "${SELECTED[@]}"; do
    ok=0
    for entry in $APPS; do
        [ "${entry%%:*}" = "$a" ] && ok=1
    done
    if [ $ok -eq 0 ]; then
        echo "render-suite-screenshots.sh: unknown app '$a'" >&2
        echo "usage: tools/render-suite-screenshots.sh [app ...]" >&2
        exit 2
    fi
done
# A symlinked output component or PNG destination would redirect
# the writes into its target; refuse before any build/render/write.
guard_out_dir() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -d "$1" ]; }; then
    echo "render-suite-screenshots.sh: refusing symlinked/non-directory output dir $1" >&2
    exit 2
  fi
}
guard_out_file() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -f "$1" ]; }; then
    echo "render-suite-screenshots.sh: refusing symlinked/non-regular output file $1" >&2
    exit 2
  fi
}
guard_out_dir screenshots
guard_out_dir "$OUT"
for entry in $APPS; do
    app=${entry%%:*}
    if [ ${#SELECTED[@]} -gt 0 ]; then
        ok=0
        for a in "${SELECTED[@]}"; do [ "$a" = "$app" ] && ok=1; done
        [ $ok -eq 1 ] || continue
    fi
    guard_out_dir "$OUT/$app"
    for theme in light dark glass; do
        dest="$OUT/$app/$app-$theme.png"
        [ "$app" = agent-host ] && dest="$OUT/$app/agent-host-approval-$theme.png"
        guard_out_file "$dest"
    done
done
mkdir -p "$OUT"

for entry in $APPS; do
    app=${entry%%:*}
    rest=${entry#*:}
    prefix=${rest%%:*}
    extra=""
    case "$rest" in *:*) extra=${rest#*:} ;; esac
    if [ ${#SELECTED[@]} -gt 0 ]; then
        ok=0
        for a in "${SELECTED[@]}"; do [ "$a" = "$app" ] && ok=1; done
        [ $ok -eq 1 ] || continue
    fi
    mkdir -p "$OUT/$app"
    for theme in light dark glass; do
        dest="$OUT/$app/$app-$theme.png"
        [ "$app" = agent-host ] && dest="$OUT/$app/agent-host-approval-$theme.png"
        tmp=$(mktemp /tmp/crabby-shot-XXXXXX)
        if [ "$app" = store ]; then
            timeout 30 "$BIN/crabby-store" --theme "$theme" --render "$tmp" >/dev/null 2>&1
        elif [ "$app" = agent-host ]; then
            timeout 30 "$BIN/crabby-agent-host" --theme "$theme" --demo --render "$tmp" >/dev/null 2>&1
        else
            # shellcheck disable=SC2086
            extra_env=""
            [ "$app" = terminal ] && extra_env="CRABBY_TERMINAL_DEMO=1"
            # shellcheck disable=SC2086
            env $extra_env "${prefix}_THEME=$theme" "${prefix}_RENDER=$tmp" \
                timeout 30 "$BIN/crabby-$app" $extra >/dev/null 2>&1
        fi
        if [ ! -s "$tmp" ]; then
            echo "FAIL $app $theme (no render output)"
            fail=1
            rm -f "$tmp"
            continue
        fi
        python3 - "$tmp" "$dest" <<'PY'
import sys
from PIL import Image
src, dest = sys.argv[1], sys.argv[2]
with open(src, "rb") as f:
    magic = f.read(2)
# Palette-quantize like the rest of screenshots/ to keep the repo lean.
Image.open(src).convert("RGB").quantize(colors=256, method=Image.MEDIANCUT).save(
    dest, optimize=True
)
PY
        rm -f "$tmp"
        echo "ok   $dest"
    done
done
exit $fail

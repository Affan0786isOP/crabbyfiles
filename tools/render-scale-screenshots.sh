#!/usr/bin/env bash
# Display-scale screenshot QA (issue #11): Crabby Notes at
# 100%/125%/150% UI scale x Light/Dark/Glass into
# screenshots/apps/notes/notes-scale<pct>-<theme>.png.
#
# Notes is the representative surface: three panes, cards,
# chips and rendered markdown all exercise the shared
# density/scale metrics. Scale is driven through the same
# QA env override suite apps honour (CRABBY_UI_SCALE), with
# an isolated empty settings file so renders are
# reproducible. Requires the debug binary and python3 with
# Pillow for palette quantization, like the suite script.
set -eu
if [ $# -ne 0 ]; then
  echo "usage: render-scale-screenshots.sh (no arguments)" >&2
  exit 2
fi
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# A symlinked output component or PNG destination would redirect
# the writes into its target; refuse before any build/render/write.
guard_out_dir() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -d "$1" ]; }; then
    echo "render-scale-screenshots.sh: refusing symlinked/non-directory output dir $1" >&2
    exit 2
  fi
}
guard_out_file() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -f "$1" ]; }; then
    echo "render-scale-screenshots.sh: refusing symlinked/non-regular output file $1" >&2
    exit 2
  fi
}
guard_out_dir screenshots
guard_out_dir screenshots/apps
guard_out_dir screenshots/apps/notes
for scale in 100 125 150; do
  for theme in light dark glass; do
    guard_out_file "screenshots/apps/notes/notes-scale$scale-$theme.png"
  done
done
cargo build -q -p crabby-notes
mkdir -p screenshots/apps/notes
SETTINGS_TMP="$(mktemp)"
trap 'rm -f "$SETTINGS_TMP"' EXIT
for scale in 100 125 150; do
    for theme in light dark glass; do
        tmp=$(mktemp /tmp/crabby-scale-XXXXXX)
        CRABBY_SETTINGS_FILE="$SETTINGS_TMP" \
        CRABBY_UI_SCALE="$scale" \
        CRABBY_NOTES_THEME="$theme" \
        CRABBY_NOTES_RENDER="$tmp" \
            timeout 30 ./target/debug/crabby-notes >/dev/null
        dest="screenshots/apps/notes/notes-scale$scale-$theme.png"
        python3 - "$tmp" "$dest" <<'PY'
import sys
from PIL import Image
src, dest = sys.argv[1], sys.argv[2]
# Palette-quantize like the rest of screenshots/ to keep the repo lean.
Image.open(src).convert("RGB").quantize(colors=256, method=Image.MEDIANCUT).save(
    dest, optimize=True
)
PY
        rm -f "$tmp"
        echo "ok   $dest"
    done
done

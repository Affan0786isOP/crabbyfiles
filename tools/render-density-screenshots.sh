#!/bin/sh
# Density screenshot QA: Light/Dark/Glass x Compact/Default/
# Spacious/Large x desktop/Settings(Personalization sliders),
# into screenshots/density/<theme>/<preset>-<scene>.png.
# Headless shell renderer; requires python3 + Pillow (PPM->PNG).
set -eu
if [ $# -ne 0 ]; then
  echo "usage: render-density-screenshots.sh (no arguments)" >&2
  exit 2
fi
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# A symlinked output component or PNG destination would redirect
# the writes into its target; refuse before any build/render/write.
guard_out_dir() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -d "$1" ]; }; then
    echo "render-density-screenshots.sh: refusing symlinked/non-directory output dir $1" >&2
    exit 2
  fi
}
guard_out_file() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -f "$1" ]; }; then
    echo "render-density-screenshots.sh: refusing symlinked/non-regular output file $1" >&2
    exit 2
  fi
}
guard_out_dir screenshots
guard_out_dir screenshots/density
for theme in light dark glass; do
  guard_out_dir "screenshots/density/$theme"
  for preset in compact default spacious large; do
    for scene in desktop settings; do
      guard_out_file "screenshots/density/$theme/$preset-$scene.png"
    done
  done
done
cargo build -q -p crabby-shell
mkdir -p screenshots/density/light screenshots/density/dark screenshots/density/glass
# Isolated empty preferences so renders are reproducible.
SETTINGS_TMP="$(mktemp)"
trap 'rm -f "$SETTINGS_TMP"' EXIT
for theme in light dark glass; do
  for preset in compact default spacious large; do
    for scene in desktop control; do
      case "$scene" in
        desktop) name=desktop ;;
        control) name=settings ;;
      esac
      CRABBY_SETTINGS_FILE="$SETTINGS_TMP" \
      CRABBY_SETTINGS_CATEGORY=personalization \
      CRABBY_DENSITY_PRESET="$preset" \
      CRABBY_SHELL_VIEW="$scene" CRABBY_SHELL_THEME="$theme" \
      CRABBY_SHELL_RENDER="/tmp/crabby-density-$theme-$preset-$name.ppm" \
        ./target/debug/crabby-shell >/dev/null
    done
  done
done
python3 - <<'PY'
from PIL import Image
import glob, os
for f in sorted(glob.glob("/tmp/crabby-density-*.ppm")):
    base = os.path.basename(f)[len("crabby-density-"):-4]  # theme-preset-scene
    theme, preset, scene = base.split("-", 2)
    out = f"screenshots/density/{theme}/{preset}-{scene}.png"
    Image.open(f).save(out)
    print(out)
PY

#!/bin/sh
# Regenerate docs/screenshot-os-*.png (Light/Dark/Glass x
# desktop/Start/Settings/app window) from the headless shell
# renderer. Requires python3 + Pillow for PPM -> PNG.
set -eu
if [ $# -ne 0 ]; then
  echo "usage: render-os-screenshots.sh (no arguments)" >&2
  exit 2
fi
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
cargo build -q -p crabby-shell
for theme in light dark glass; do
  for scene in desktop launcher control calculator; do
    case "$scene" in
      desktop) name=desktop ;;
      launcher) name=start ;;
      control) name=settings ;;
      calculator) name=app ;;
    esac
    CRABBY_SHELL_VIEW="$scene" CRABBY_SHELL_THEME="$theme" \
      CRABBY_SHELL_RENDER="/tmp/crabby-os-$name-$theme.ppm" \
      ./target/debug/crabby-shell >/dev/null
  done
done
python3 - <<'PY'
from PIL import Image
import glob, os
for f in glob.glob("/tmp/crabby-os-*.ppm"):
    out = "docs/screenshot-os-" + os.path.basename(f)[len("crabby-os-"):-4] + ".png"
    Image.open(f).save(out)
    print(out)
PY

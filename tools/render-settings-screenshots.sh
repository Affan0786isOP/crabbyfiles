#!/bin/sh
# Regenerate screenshots/settings/core-<category>-<theme>.png
# (Light/Dark/Glass for the 16 core settings categories),
# core-search-<theme>.png (Settings search seeded with
# "system", showing core page hits with bundle + backend
# status), ext-confirm-<theme>.png (confirmation dialog for
# the dispatched ext row ext.display.night_light.enabled,
# seeded via CRABBY_SETTINGS_CONFIRM) and es-labels-<theme>.png
# (the same search view with the isolated preferences seeded
# time.language="es", showing Spanish bundle/category labels)
# from the headless shell renderer. Categories are
# deep-link seeded to each page top: the seed row id "__top"
# intentionally matches no row, so open_settings_link still
# selects the category and leaves scroll at 0. The search
# trio uses the existing CRABBY_SETTINGS_QUERY seed.
# Requires python3 + Pillow for PPM -> PNG.
set -eu
if [ $# -ne 0 ]; then
  echo "usage: render-settings-screenshots.sh (no arguments)" >&2
  exit 2
fi
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# A symlinked output component or PNG destination would redirect
# the writes into its target; refuse before any build/render/write.
guard_out_dir() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -d "$1" ]; }; then
    echo "render-settings-screenshots.sh: refusing symlinked/non-directory output dir $1" >&2
    exit 2
  fi
}
guard_out_file() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -f "$1" ]; }; then
    echo "render-settings-screenshots.sh: refusing symlinked/non-regular output file $1" >&2
    exit 2
  fi
}
# Category slugs, mirroring settings::Category::ALL.
CATEGORIES="display sound network power storage bluetooth
printers default-apps startup personalization gaming users
time update privacy accessibility"
guard_out_dir screenshots
guard_out_dir screenshots/settings
for category in $CATEGORIES; do
  for theme in light dark glass; do
    guard_out_file "screenshots/settings/core-$category-$theme.png"
  done
done
for theme in light dark glass; do
  guard_out_file "screenshots/settings/core-search-$theme.png"
  guard_out_file "screenshots/settings/ext-confirm-$theme.png"
  guard_out_file "screenshots/settings/es-labels-$theme.png"
done
cargo build -q -p crabby-shell
# Isolated preferences so renders never read or write the real
# profile; the files are removed on exit.
SETTINGS_FILE=$(mktemp "${TMPDIR:-/tmp}/crabby-core-settings.XXXXXX.toml")
ES_SETTINGS_FILE=$(mktemp "${TMPDIR:-/tmp}/crabby-es-settings.XXXXXX.toml")
trap 'rm -f "$SETTINGS_FILE" "$ES_SETTINGS_FILE"' EXIT INT TERM
printf 'time.language = "es"\n' > "$ES_SETTINGS_FILE"
for category in $CATEGORIES; do
  for theme in light dark glass; do
    CRABBY_SHELL_VIEW=control CRABBY_SHELL_THEME="$theme" \
      CRABBY_SETTINGS_LINK="settings://$category/__top" \
      CRABBY_SETTINGS_FILE="$SETTINGS_FILE" \
      CRABBY_SHELL_RENDER="/tmp/crabby-core-$category-$theme.ppm" \
      ./target/debug/crabby-shell >/dev/null
  done
done
for theme in light dark glass; do
  CRABBY_SHELL_VIEW=control CRABBY_SHELL_THEME="$theme" \
    CRABBY_SETTINGS_QUERY=system \
    CRABBY_SETTINGS_FILE="$SETTINGS_FILE" \
    CRABBY_SHELL_RENDER="/tmp/crabby-core-search-$theme.ppm" \
    ./target/debug/crabby-shell >/dev/null
done
for theme in light dark glass; do
  CRABBY_SHELL_VIEW=control CRABBY_SHELL_THEME="$theme" \
    CRABBY_SETTINGS_LINK="settings://display/ext.display.night_light.enabled" \
    CRABBY_SETTINGS_CONFIRM="ext.display.night_light.enabled" \
    CRABBY_SETTINGS_FILE="$SETTINGS_FILE" \
    CRABBY_SHELL_RENDER="/tmp/crabby-ext-confirm-$theme.ppm" \
    ./target/debug/crabby-shell >/dev/null
done
for theme in light dark glass; do
  CRABBY_SHELL_VIEW=control CRABBY_SHELL_THEME="$theme" \
    CRABBY_SETTINGS_QUERY=system \
    CRABBY_SETTINGS_FILE="$ES_SETTINGS_FILE" \
    CRABBY_SHELL_RENDER="/tmp/crabby-es-labels-$theme.ppm" \
    ./target/debug/crabby-shell >/dev/null
done
python3 - <<'PY'
from PIL import Image
import glob, os
for f in sorted(glob.glob("/tmp/crabby-core-*.ppm")):
    name = os.path.basename(f)[len("crabby-core-"):-4]
    out = "screenshots/settings/core-" + name + ".png"
    Image.open(f).save(out)
    os.remove(f)
    print(out)
for prefix in ("ext-confirm", "es-labels"):
    for f in sorted(glob.glob(f"/tmp/crabby-{prefix}-*.ppm")):
        name = os.path.basename(f)[len("crabby-"):-4]
        out = "screenshots/settings/" + name + ".png"
        Image.open(f).save(out)
        os.remove(f)
        print(out)
PY

#!/bin/sh
# Regenerate screenshots/settings/applet-<module>-<theme>.png
# (Light/Dark/Glass for the 17 complete-OS applet settings
# modules) from the headless shell renderer, deep-link seeded to
# each module's page header. Requires python3 + Pillow for
# PPM -> PNG.
set -eu
if [ $# -ne 0 ]; then
  echo "usage: render-applet-screenshots.sh (no arguments)" >&2
  exit 2
fi
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# A symlinked output component or PNG destination would redirect
# the writes into its target; refuse before any build/render/write.
guard_out_dir() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -d "$1" ]; }; then
    echo "render-applet-screenshots.sh: refusing symlinked/non-directory output dir $1" >&2
    exit 2
  fi
}
guard_out_file() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -f "$1" ]; }; then
    echo "render-applet-screenshots.sh: refusing symlinked/non-regular output file $1" >&2
    exit 2
  fi
}
# module:category pairs, mirroring settings_registry::PAGES.
MODULES="advanced:update scheduler:startup optimize:storage
troubleshooting:update storage_spaces:storage policy:update
config_editor:update color:display fonts:personalization
charmap:accessibility remote:network power_plans:power
phone_modem:network graphics_diag:display family:users
explorer_options:personalization speech:accessibility"
guard_out_dir screenshots
guard_out_dir screenshots/settings
for pair in $MODULES; do
  module=${pair%%:*}
  for theme in light dark glass; do
    guard_out_file "screenshots/settings/applet-$module-$theme.png"
  done
done
cargo build -q -p crabby-shell
# Isolated preferences so renders never read or write the real
# profile; the file is removed on exit.
SETTINGS_FILE=$(mktemp "${TMPDIR:-/tmp}/crabby-applet-settings.XXXXXX.toml")
trap 'rm -f "$SETTINGS_FILE"' EXIT INT TERM
for pair in $MODULES; do
  module=${pair%%:*}
  category=${pair##*:}
  for theme in light dark glass; do
    CRABBY_SHELL_VIEW=control CRABBY_SHELL_THEME="$theme" \
      CRABBY_SETTINGS_LINK="settings://$category/ext.$module.__header" \
      CRABBY_SETTINGS_FILE="$SETTINGS_FILE" \
      CRABBY_SHELL_RENDER="/tmp/crabby-applet-$module-$theme.ppm" \
      ./target/debug/crabby-shell >/dev/null
  done
done
python3 - <<'PY'
from PIL import Image
import glob, os
for f in sorted(glob.glob("/tmp/crabby-applet-*.ppm")):
    name = os.path.basename(f)[len("crabby-applet-"):-4]
    out = "screenshots/settings/applet-" + name + ".png"
    Image.open(f).save(out)
    os.remove(f)
    print(out)
PY

#!/usr/bin/env bash
# Install CrabbyFiles for the current user (no sudo):
#   binary  -> ~/.local/bin/crabbyfiles
#   desktop -> ~/.local/share/applications/crabbyfiles.desktop
#   icons   -> ~/.local/share/icons/hicolor/{scalable,<size>x<size>}/apps/
#
# Usage:
#   packaging/linux/install.sh [path-to-binary] [--context-menus]
#   packaging/linux/install.sh --uninstall
#
# --context-menus also installs "Open in CrabbyFiles" entries
# for Nautilus / Dolphin / Nemo. Making CrabbyFiles the
# default file manager is opt-in inside the app
# (Settings -> System) or via `crabbyfiles --register-shell`.
# Binary defaults to target/release/crabbyfiles in this repo.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
PREFIX="${CRABBY_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
APP_DIR="$PREFIX/share/applications"
ICON_BASE="$PREFIX/share/icons/hicolor"
SIZES="16 24 32 48 64 128 256 512"

refresh_caches() {
    command -v update-desktop-database >/dev/null 2>&1 &&
        update-desktop-database "$APP_DIR" 2>/dev/null || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 &&
        gtk-update-icon-cache -q "$ICON_BASE" 2>/dev/null || true
}

CONTEXT_MENUS=0
ARGS=()
for arg in "$@"; do
    if [[ "$arg" == "--context-menus" ]]; then
        CONTEXT_MENUS=1
    else
        ARGS+=("$arg")
    fi
done
set -- "${ARGS[@]:-}"

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -f "$PREFIX/share/nautilus/scripts/Open in CrabbyFiles"
    rm -f "$PREFIX/share/kio/servicemenus/crabbyfiles.desktop"
    rm -f "$PREFIX/share/nemo/actions/crabbyfiles.nemo_action"
    rm -f "$BIN_DIR/crabbyfiles" "$APP_DIR/crabbyfiles.desktop"
    rm -f "$ICON_BASE/scalable/apps/crabbyfiles.svg"
    for size in $SIZES; do
        rm -f "$ICON_BASE/${size}x${size}/apps/crabbyfiles.png"
    done
    refresh_caches
    echo "CrabbyFiles uninstalled from $PREFIX"
    exit 0
fi

BINARY="${1:-$REPO_ROOT/target/release/crabbyfiles}"
if [[ ! -x "$BINARY" ]]; then
    echo "error: binary not found or not executable: $BINARY" >&2
    echo "Build it first:  cargo build --release" >&2
    echo "Or pass a path:  $0 /path/to/crabbyfiles" >&2
    exit 1
fi

# Generate PNG icons if they are missing (stdlib-only script).
if [[ ! -f "$REPO_ROOT/assets/icons/crabbyfiles-256.png" ]]; then
    python3 "$REPO_ROOT/tools/make-icon.py"
fi

install -Dm755 "$BINARY" "$BIN_DIR/crabbyfiles"
install -Dm644 "$SCRIPT_DIR/crabbyfiles.desktop" "$APP_DIR/crabbyfiles.desktop"
# Per-user prefix may not be on the GUI session PATH; point Exec
# (main entry + new-window action) at the installed binary.
sed -i "s|^Exec=crabbyfiles|Exec=$BIN_DIR/crabbyfiles|" "$APP_DIR/crabbyfiles.desktop"
install -Dm644 "$REPO_ROOT/assets/icon.svg" "$ICON_BASE/scalable/apps/crabbyfiles.svg"
for size in $SIZES; do
    icon="$REPO_ROOT/assets/icons/crabbyfiles-${size}.png"
    if [[ -f "$icon" ]]; then
        install -Dm644 "$icon" "$ICON_BASE/${size}x${size}/apps/crabbyfiles.png"
    fi
done
if [[ "$CONTEXT_MENUS" == "1" ]]; then
    install -Dm755 "$SCRIPT_DIR/shell/Open in CrabbyFiles" \
        "$PREFIX/share/nautilus/scripts/Open in CrabbyFiles"
    install -Dm644 "$SCRIPT_DIR/shell/crabbyfiles-servicemenu.desktop" \
        "$PREFIX/share/kio/servicemenus/crabbyfiles.desktop"
    install -Dm644 "$SCRIPT_DIR/shell/crabbyfiles.nemo_action" \
        "$PREFIX/share/nemo/actions/crabbyfiles.nemo_action"
    echo "  context menus: Nautilus / Dolphin / Nemo"
fi
refresh_caches

echo "Installed CrabbyFiles to $PREFIX"
echo "  binary:  $BIN_DIR/crabbyfiles"
echo "  desktop: $APP_DIR/crabbyfiles.desktop"
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "note: $BIN_DIR is not on your PATH; add it or launch from your app menu." ;;
esac

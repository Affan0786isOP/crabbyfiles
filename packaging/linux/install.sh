#!/usr/bin/env bash
# Install Unify Explorer for the current user (no sudo):
#   binary  -> ~/.local/bin/unify-explorer
#   desktop -> ~/.local/share/applications/unify-explorer.desktop
#   icons   -> ~/.local/share/icons/hicolor/{scalable,<size>x<size>}/apps/
#
# Usage:
#   packaging/linux/install.sh [path-to-binary] [--context-menus]
#   packaging/linux/install.sh --uninstall
#
# --context-menus also installs "Open in Unify Explorer" entries
# for Nautilus / Dolphin / Nemo. Making Unify Explorer the
# default file manager is opt-in inside the app
# (Settings -> System) or via `unify-explorer --register-shell`.
# Binary defaults to target/release/unify-explorer in this repo.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
PREFIX="${UNIFY_PREFIX:-$HOME/.local}"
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
    rm -f "$PREFIX/share/nautilus/scripts/Open in Unify Explorer"
    rm -f "$PREFIX/share/kio/servicemenus/unify-explorer.desktop"
    rm -f "$PREFIX/share/nemo/actions/unify-explorer.nemo_action"
    rm -f "$BIN_DIR/unify-explorer" "$APP_DIR/unify-explorer.desktop"
    rm -f "$ICON_BASE/scalable/apps/unify-explorer.svg"
    for size in $SIZES; do
        rm -f "$ICON_BASE/${size}x${size}/apps/unify-explorer.png"
    done
    refresh_caches
    echo "Unify Explorer uninstalled from $PREFIX"
    exit 0
fi

BINARY="${1:-$REPO_ROOT/target/release/unify-explorer}"
if [[ ! -x "$BINARY" ]]; then
    echo "error: binary not found or not executable: $BINARY" >&2
    echo "Build it first:  cargo build --release" >&2
    echo "Or pass a path:  $0 /path/to/unify-explorer" >&2
    exit 1
fi

# Generate PNG icons if they are missing (stdlib-only script).
if [[ ! -f "$REPO_ROOT/assets/icons/unify-explorer-256.png" ]]; then
    python3 "$REPO_ROOT/tools/make-icon.py"
fi

install -Dm755 "$BINARY" "$BIN_DIR/unify-explorer"
install -Dm644 "$SCRIPT_DIR/unify-explorer.desktop" "$APP_DIR/unify-explorer.desktop"
install -Dm644 "$REPO_ROOT/assets/icon.svg" "$ICON_BASE/scalable/apps/unify-explorer.svg"
for size in $SIZES; do
    icon="$REPO_ROOT/assets/icons/unify-explorer-${size}.png"
    if [[ -f "$icon" ]]; then
        install -Dm644 "$icon" "$ICON_BASE/${size}x${size}/apps/unify-explorer.png"
    fi
done
if [[ "$CONTEXT_MENUS" == "1" ]]; then
    install -Dm755 "$SCRIPT_DIR/shell/Open in Unify Explorer" \
        "$PREFIX/share/nautilus/scripts/Open in Unify Explorer"
    install -Dm644 "$SCRIPT_DIR/shell/unify-explorer-servicemenu.desktop" \
        "$PREFIX/share/kio/servicemenus/unify-explorer.desktop"
    install -Dm644 "$SCRIPT_DIR/shell/unify-explorer.nemo_action" \
        "$PREFIX/share/nemo/actions/unify-explorer.nemo_action"
    echo "  context menus: Nautilus / Dolphin / Nemo"
fi
refresh_caches

echo "Installed Unify Explorer to $PREFIX"
echo "  binary:  $BIN_DIR/unify-explorer"
echo "  desktop: $APP_DIR/unify-explorer.desktop"
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "note: $BIN_DIR is not on your PATH; add it or launch from your app menu." ;;
esac

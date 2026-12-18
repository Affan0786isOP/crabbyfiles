#!/usr/bin/env bash
# Install CrabbyFiles (and optionally Crabby suite apps) for the
# current user, no sudo:
#   binaries -> ~/.local/bin/<binary>
#   desktop  -> ~/.local/share/applications/<binary>.desktop
#   icons    -> ~/.local/share/icons/hicolor/{scalable,<size>x<size>}/apps/
#
# Usage:
#   packaging/linux/install.sh [path-to-crabbyfiles] [--context-menus]
#   packaging/linux/install.sh --suite[=full|all|apps|tools|shell]
#                              [--bin-dir=DIR] [--context-menus]
#   packaging/linux/install.sh --apps=terminal,text-editor,task-manager
#                              [--bin-dir=DIR]
#   packaging/linux/install.sh --list-apps
#   packaging/linux/install.sh --uninstall [--apps=ID,...|--suite=...]
#
# CrabbyFiles core is always installed. --suite (full) adds the
# everyday apps + system tools; the Crabby Shell layer (shell
# plus its launcher/notifications/quicksettings/search/widgets/
# wm/lock/login surfaces, installed NoDisplay) is only in
# --suite=all / --suite=shell / --apps=<id>, mirroring the
# Windows installer's opt-in shell component. The app list is
# packaging/suite-apps.tsv, the single catalog for every
# platform installer (see packaging/check-suite-catalog.py).
# Optional binaries are looked up in
# --bin-dir, else beside the positional core binary, else
# target/release/ in this repo; every selected binary must exist
# before anything is installed.
#
# --context-menus also installs "Open in CrabbyFiles" entries
# for Nautilus / Dolphin / Nemo. Making CrabbyFiles the
# default file manager is opt-in inside the app
# (Settings -> System) or via `crabbyfiles --register-shell`.
# --uninstall with no selection removes core, every known suite
# app, icons and context menus (settings are left alone); with
# --apps/--suite it removes only that selection.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
CATALOG="$REPO_ROOT/packaging/suite-apps.tsv"
PREFIX="${CRABBY_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
APP_DIR="$PREFIX/share/applications"
ICON_BASE="$PREFIX/share/icons/hicolor"
MANIFEST="$PREFIX/share/crabbyfiles/installed-apps.txt"
SIZES="16 24 32 48 64 128 256 512"

refresh_caches() {
    command -v update-desktop-database >/dev/null 2>&1 &&
        update-desktop-database "$APP_DIR" 2>/dev/null || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 &&
        gtk-update-icon-cache -q "$ICON_BASE" 2>/dev/null || true
}

# Catalog rows, parallel arrays indexed alike.
IDS=() BINARIES=() DISPLAYS=() APP_GROUPS=() CATEGORIES=() COMMENTS=()
NODISPLAY=() GENERICS=() MIMETYPES=() KEYWORDS=() EXECARGS=()
PACKAGES=() TERMINALS=()
# Tab is IFS whitespace and would collapse the catalog's empty
# MimeType/ExecArgs fields; translate to \037 (unit separator)
# so empty fields survive the read.
while IFS=$'\037' read -r id binary display group categories comment \
        nodisplay generic mimetype keywords execargs package terminal; do
    case "$id" in ''|'#'*|id) continue ;; esac
    IDS+=("$id") BINARIES+=("$binary") DISPLAYS+=("$display")
    APP_GROUPS+=("$group") CATEGORIES+=("$categories") COMMENTS+=("$comment")
    NODISPLAY+=("$nodisplay") GENERICS+=("$generic")
    MIMETYPES+=("$mimetype") KEYWORDS+=("$keywords") EXECARGS+=("$execargs")
    PACKAGES+=("$package") TERMINALS+=("$terminal")
done < <(tr '\t' '\037' < "$CATALOG")

icon_asset_for() { # binary -> suite SVG basename (no ext), or empty
    # Per-app icons live in assets/icons/suite/; a few asset names
    # differ from the binary/desktop Icon name they serve.
    local asset
    case "$1" in
        crabby-devmgr) asset=crabby-device-manager ;;
        crabby-diskmgr) asset=crabby-disk-management ;;
        crabby-eventviewer) asset=crabby-event-viewer ;;
        crabby-wm) asset=crabby-window-management ;;
        *) asset="$1" ;;
    esac
    [[ -f "$REPO_ROOT/assets/icons/suite/$asset.svg" ]] && echo "$asset"
    return 0
}

index_of() { # id -> index, or fail
    local i
    for i in "${!IDS[@]}"; do
        [[ "${IDS[$i]}" == "$1" ]] && { echo "$i"; return 0; }
    done
    return 1
}

usage() { sed -n '2,33p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; }

CONTEXT_MENUS=0 UNINSTALL=0 LIST=0 SELECTION="" SELECTED=() POSITIONAL="" SOURCE_DIR=""
add_group() { # group name -> append its ids to SELECTED
    local i
    for i in "${!IDS[@]}"; do
        [[ "${APP_GROUPS[$i]}" == "$1" ]] && SELECTED+=("${IDS[$i]}")
    done
    return 0
}
for arg in "$@"; do
    case "$arg" in
        --context-menus) CONTEXT_MENUS=1 ;;
        --uninstall) UNINSTALL=1 ;;
        --list-apps) LIST=1 ;;
        --help|-h) usage; exit 0 ;;
        --suite|--suite=full) SELECTION=suite; add_group apps; add_group tools ;;
        --suite=all) SELECTION=suite; add_group apps; add_group tools; add_group shell ;;
        --suite=apps|--suite=tools|--suite=shell)
            SELECTION=suite; add_group "${arg#--suite=}" ;;
        --apps=*)
            SELECTION=apps
            IFS=',' read -ra wanted <<< "${arg#--apps=}"
            for id in "${wanted[@]}"; do
                index_of "$id" >/dev/null || {
                    echo "error: unknown app id '$id' (see --list-apps)" >&2; exit 1; }
                SELECTED+=("$id")
            done ;;
        --bin-dir=*) SOURCE_DIR="${arg#--bin-dir=}" ;;
        --bin-dir) echo "error: use --bin-dir=DIR" >&2; exit 1 ;;
        --*) echo "error: unknown option $arg (see --help)" >&2; exit 1 ;;
        *) [[ -z "$POSITIONAL" ]] || {
               echo "error: unexpected argument $arg" >&2; exit 1; }
           POSITIONAL="$arg" ;;
    esac
done

if [[ "$LIST" == 1 ]]; then
    printf '%-14s %-24s %-6s %s\n' ID BINARY GROUP NAME
    for i in "${!IDS[@]}"; do
        printf '%-14s %-24s %-6s %s\n' \
            "${IDS[$i]}" "${BINARIES[$i]}" "${APP_GROUPS[$i]}" "${DISPLAYS[$i]}"
    done
    exit 0
fi

# Dedupe SELECTED, preserving order.
DEDUPED=()
for id in "${SELECTED[@]:-}"; do
    [[ -n "$id" ]] || continue
    case " ${DEDUPED[*]:-} " in *" $id "*) ;; *) DEDUPED+=("$id") ;; esac
done
SELECTED=("${DEDUPED[@]:-}")
# Drop the empty placeholder when nothing was selected.
[[ "${#SELECTED[@]}" == 1 && -z "${SELECTED[0]}" ]] && SELECTED=()

if [[ "$UNINSTALL" == 1 ]]; then
    if [[ -z "$SELECTION" ]]; then
        SELECTED=("${IDS[@]}") # everything known, core included
    fi
    removed_core=0
    for id in "${SELECTED[@]}"; do
        i="$(index_of "$id")"
        rm -f "$BIN_DIR/${BINARIES[$i]}" "$APP_DIR/${BINARIES[$i]}.desktop"
        [[ "${BINARIES[$i]}" == crabbyfiles ]] ||
            rm -f "$ICON_BASE/scalable/apps/${BINARIES[$i]}.svg"
        [[ "$id" == files ]] && removed_core=1
        echo "removed ${DISPLAYS[$i]}"
    done
    if [[ "$removed_core" == 1 ]]; then
        rm -f "$PREFIX/share/nautilus/scripts/Open in CrabbyFiles"
        rm -f "$PREFIX/share/kio/servicemenus/crabbyfiles.desktop"
        rm -f "$PREFIX/share/nemo/actions/crabbyfiles.nemo_action"
        rm -f "$ICON_BASE/scalable/apps/crabbyfiles.svg"
        for size in $SIZES; do
            rm -f "$ICON_BASE/${size}x${size}/apps/crabbyfiles.png"
        done
        rm -f "$MANIFEST"
        rmdir "$PREFIX/share/crabbyfiles" 2>/dev/null || true
    fi
    refresh_caches
    echo "Uninstalled selection from $PREFIX (settings left alone)"
    exit 0
fi

# Install: core always, plus the selection.
CORE_BINARY="${POSITIONAL:-$REPO_ROOT/target/release/crabbyfiles}"
if [[ -z "$SOURCE_DIR" ]]; then
    if [[ -n "$POSITIONAL" ]]; then
        SOURCE_DIR="$(cd "$(dirname "$POSITIONAL")" && pwd)"
    else
        SOURCE_DIR="$REPO_ROOT/target/release"
    fi
fi
missing=()
[[ -x "$CORE_BINARY" ]] || missing+=("crabbyfiles ($CORE_BINARY)")
for id in "${SELECTED[@]:-}"; do
    [[ -n "$id" && "$id" != files ]] || continue
    i="$(index_of "$id")"
    [[ -x "$SOURCE_DIR/${BINARIES[$i]}" ]] ||
        missing+=("${BINARIES[$i]} ($SOURCE_DIR/${BINARIES[$i]})")
done
if [[ "${#missing[@]}" -gt 0 ]]; then
    echo "error: missing binaries, nothing installed:" >&2
    printf '  %s\n' "${missing[@]}" >&2
    echo "Build them first:  cargo build --release" >&2
    echo "Or point at prebuilt binaries with --bin-dir=DIR." >&2
    exit 1
fi

# Generate PNG icons if they are missing (stdlib-only script).
if [[ ! -f "$REPO_ROOT/assets/icons/crabbyfiles-256.png" ]]; then
    python3 "$REPO_ROOT/tools/make-icon.py"
fi

install -Dm755 "$CORE_BINARY" "$BIN_DIR/crabbyfiles"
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
echo "installed CrabbyFiles (core)"

for id in "${SELECTED[@]:-}"; do
    [[ -n "$id" && "$id" != files ]] || continue
    i="$(index_of "$id")"
    binary="${BINARIES[$i]}"
    install -Dm755 "$SOURCE_DIR/$binary" "$BIN_DIR/$binary"
    # Per-app icon from assets/icons/suite/ when one exists,
    # installed under the binary name the desktop entry uses;
    # otherwise the shared CrabbyFiles icon.
    icon_asset="$(icon_asset_for "$binary")"
    icon_name=crabbyfiles
    if [[ -n "$icon_asset" ]]; then
        install -Dm644 "$REPO_ROOT/assets/icons/suite/$icon_asset.svg" \
            "$ICON_BASE/scalable/apps/$binary.svg"
        icon_name="$binary"
    fi
    if [[ "$id" == shell && -f "$SCRIPT_DIR/crabby-shell.desktop" ]]; then
        install -Dm644 "$SCRIPT_DIR/crabby-shell.desktop" "$APP_DIR/$binary.desktop"
        sed -i "s|^Exec=crabby-shell|Exec=$BIN_DIR/crabby-shell|" "$APP_DIR/$binary.desktop"
        sed -i "s|^Icon=.*|Icon=$icon_name|" "$APP_DIR/$binary.desktop"
    else
        mkdir -p "$APP_DIR"
        {
            echo "[Desktop Entry]"
            echo "Type=Application"
            echo "Version=1.0"
            echo "Name=${DISPLAYS[$i]}"
            echo "GenericName=${GENERICS[$i]}"
            echo "Comment=${COMMENTS[$i]}"
            if [[ -n "${EXECARGS[$i]}" ]]; then
                echo "Exec=$BIN_DIR/$binary ${EXECARGS[$i]}"
            else
                echo "Exec=$BIN_DIR/$binary"
            fi
            echo "Icon=$icon_name"
            echo "Terminal=${TERMINALS[$i]}"
            echo "Categories=${CATEGORIES[$i]}"
            [[ -n "${MIMETYPES[$i]}" ]] && echo "MimeType=${MIMETYPES[$i]}"
            echo "Keywords=crabby;${KEYWORDS[$i]}"
            echo "StartupNotify=true"
            echo "StartupWMClass=$binary"
            # Shell surfaces and headless agent tools are not
            # launched from app menus.
            [[ "${NODISPLAY[$i]}" == true ]] && echo "NoDisplay=true"
            true
        } > "$APP_DIR/$binary.desktop"
    fi
    echo "installed ${DISPLAYS[$i]}"
done

mkdir -p "$(dirname "$MANIFEST")"
{ echo files; printf '%s\n' "${SELECTED[@]:-}"; } | grep -v '^$' | sort -u > "$MANIFEST"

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

echo "Installed to $PREFIX (manifest: $MANIFEST)"
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "note: $BIN_DIR is not on your PATH; add it or launch from your app menu." ;;
esac

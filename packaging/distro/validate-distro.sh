#!/bin/sh
# Validate the distro profile without building an ISO (no root, no lb):
#  - suite-apps.tsv covers EVERY workspace binary target exactly
#    (src/main.rs, src/bin/*.rs and [[bin]] entries; crabby-agent's
#    two CLI binaries included), no duplicates/extras, well-formed
#  - distro manifest is a superset of packaging/suite-apps.tsv
#  - mimeapps.list defaults reference manifest apps only, and every
#    MimeType an app claims has a mimeapps.list default
#  - shell pinned apps exist in the manifest (or are @internal views)
#  - session/autostart/first-boot files present; preview login/lock/wm
#    are NOT wired as session components (honest stubs stay labeled)
#  - shell syntax of every script/hook; splash is a 640x480 PNG
#  - dry-run staging: stage-suite.sh with stub binaries produces
#    every binary + .desktop entry exactly as build-iso.sh will,
#    refuses a partial suite, and the first-boot hook runs once
#    per home with its opt-out honored
# Usage: packaging/distro/validate-distro.sh
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DISTRO="$ROOT/packaging/distro"
CFG="$DISTRO/live-build/config"
MANIFEST="$DISTRO/suite-apps.tsv"
FAIL=0
err() { echo "FAIL: $*" >&2; FAIL=1; }

# --- manifest vs every workspace binary target (exact set) ---
python3 - "$ROOT" "$MANIFEST" <<'PY' || FAIL=1
import pathlib, re, sys
root, manifest = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
rows = [l.rstrip("\n").split("|") for l in manifest.read_text().splitlines()
        if l.strip() and not l.startswith("#")]
assert all(len(r) == 11 for r in rows), "manifest rows must have 11 fields"
bins = [r[1] for r in rows]
assert len(bins) == len(set(bins)), "duplicate binaries in manifest"
# Enumerate binary targets the way cargo does: explicit [[bin]] names,
# else src/main.rs -> package name, plus src/bin/*.rs stems.
targets = {}
for crate in sorted((root / "crates").iterdir()):
    toml = crate / "Cargo.toml"
    if not toml.is_file():
        continue
    text = toml.read_text()
    pkg = re.search(r'\[package\][^[]*?name = "([^"]+)"', text, re.S).group(1)
    explicit = re.findall(r'\[\[bin\]\]\s*name = "([^"]+)"', text)
    found = set(explicit)
    if (crate / "src/main.rs").is_file() and not explicit:
        found.add(pkg)
    bindir = crate / "src/bin"
    if bindir.is_dir():
        found.update(rs.stem for rs in bindir.glob("*.rs"))
    for b in found:
        targets[b] = pkg
missing = sorted(set(targets) - set(bins))
extra = sorted(set(bins) - set(targets))
assert not missing, f"binaries missing from distro manifest (left out of ISO): {missing}"
assert not extra, f"manifest binaries with no workspace target: {extra}"
for pkg, bin_, *_ in rows:
    assert targets[bin_] == pkg, f"{bin_}: manifest package {pkg} != crate package {targets[bin_]}"
# Distro must ship at least everything the installer catalog ships.
catalog = [l.split("\t")[1] for l in (root / "packaging/suite-apps.tsv").read_text().splitlines()
           if l.strip() and not l.startswith("#") and not l.startswith("id\t")]
assert set(catalog) <= set(bins), \
    f"installer-catalog apps missing from distro: {sorted(set(catalog) - set(bins))}"
print(f"manifest: {len(bins)} binaries = every workspace binary target; "
      f"superset of {len(catalog)}-app installer catalog")
PY
BINS=$(awk -F'|' '$1 !~ /^#/ && NF {print $2}' "$MANIFEST" | sort)

# --- mimeapps defaults reference manifest apps, cover claimed types ---
MIME="$CFG/includes.chroot/etc/skel/.config/mimeapps.list"
[ -f "$MIME" ] || err "missing skel mimeapps.list"
if [ -f "$MIME" ]; then
  for id in $(sed -n 's/^[^#=]*=\([a-z0-9-]*\)\.desktop.*/\1/p' "$MIME" | sort -u); do
    printf '%s\n' "$BINS" | grep -qx "$id" \
      || err "mimeapps.list default $id.desktop not in manifest"
  done
  python3 - "$MANIFEST" "$MIME" <<'PY' || FAIL=1
import sys
claimed = set()
for line in open(sys.argv[1]):
    if line.strip() and not line.startswith("#"):
        claimed.update(m for m in line.rstrip("\n").split("|")[6].split(";") if m)
defaults = {l.split("=")[0] for l in open(sys.argv[2]) if "=" in l}
missing = sorted(claimed - defaults)
assert not missing, f"manifest MimeTypes with no mimeapps.list default: {missing}"
print(f"mimeapps: all {len(claimed)} claimed MimeTypes have a suite default")
PY
fi
# Session defaults are Crabby Terminal/Browser: no xterm/Firefox
# sneaking back into the image (README promises neither is shipped).
if grep -Eq '^(xterm|firefox)' "$CFG/package-lists/crabby.list.chroot"; then
  err "package list ships xterm/firefox; Crabby Terminal/Browser are the defaults"
fi

# --- shell pinned apps exist ---
SHELLCFG="$CFG/includes.chroot/etc/skel/.config/crabby-shell/config"
[ -f "$SHELLCFG" ] || err "missing skel crabby-shell config"
if [ -f "$SHELLCFG" ]; then
  PINNED=$(sed -n 's/^pinned=//p' "$SHELLCFG")
  OLDIFS=$IFS; IFS=';'
  for item in $PINNED; do
    exec_cmd=${item#*:}
    case "$exec_cmd" in
      @*) ;; # internal shell view
      *) printf '%s\n' "$BINS" | grep -qx "$exec_cmd" \
           || err "pinned app $exec_cmd not in manifest (launcher would dead-end)" ;;
    esac
  done
  IFS=$OLDIFS
fi

# --- session / autostart / first-boot wiring ---
for f in \
  "$CFG/includes.chroot/usr/share/xsessions/crabby.desktop" \
  "$CFG/includes.chroot/etc/xdg/autostart/crabby-first-boot.desktop" \
  "$CFG/includes.chroot/etc/skel/.config/openbox/autostart" \
  "$CFG/includes.chroot/usr/local/bin/crabby-first-boot" \
  "$CFG/hooks/normal/0900-crabby-branding.hook.chroot" \
  "$CFG/hooks/normal/0910-crabby-boot-menu.hook.binary" \
  "$CFG/includes.binary/isolinux/splash.png" \
  "$CFG/package-lists/crabby.list.chroot"; do
  [ -f "$f" ] || err "missing $f"
done
grep -q 'autologin-session=crabby' "$CFG/hooks/normal/0900-crabby-branding.hook.chroot" \
  || err "branding hook does not autologin to the crabby session"
grep -q 'crabby-shell' "$CFG/includes.chroot/etc/skel/.config/openbox/autostart" \
  || err "openbox autostart does not start crabby-shell"
grep -q 'crabby-first-boot' "$CFG/includes.chroot/etc/skel/.config/openbox/autostart" \
  || err "openbox autostart does not run the first-boot hook"
# Honest session wiring: crabby-login/crabby-lock are previews, not a
# greeter or secure lock, and crabby-wm is not the session WM yet.
# They ship NoDisplay; nothing may wire them as session/lock.
if grep -RqsE 'Exec=(crabby-login|crabby-lock|crabby-wm)( |$)' \
  "$CFG/includes.chroot/usr/share/xsessions" \
  "$CFG/includes.chroot/etc/xdg/autostart"; then
  err "preview login/lock/wm wired as session component (not secure/real yet)"
fi
awk -F'|' '$2 ~ /^crabby-(login|lock|wm)$/ && $10 != "true" {bad=1} END {exit bad}' \
  "$MANIFEST" || err "crabby-login/lock/wm must stay NoDisplay previews"

# --- shell syntax ---
for f in "$DISTRO/build-iso.sh" "$DISTRO/validate-distro.sh" "$DISTRO/stage-suite.sh" \
         "$CFG/includes.chroot/etc/skel/.config/openbox/autostart" \
         "$CFG/includes.chroot/usr/local/bin/crabby-first-boot" \
         "$CFG"/hooks/normal/*.hook.*; do
  sh -n "$f" || err "shell syntax: $f"
done

# --- splash dimensions (PNG IHDR width/height, big-endian) ---
python3 - "$CFG/includes.binary/isolinux/splash.png" <<'PY' || FAIL=1
import struct, sys
data = open(sys.argv[1], "rb").read(24)
assert data[:8] == b"\x89PNG\r\n\x1a\n", "splash is not a PNG"
w, h = struct.unpack(">II", data[16:24])
assert (w, h) == (640, 480), f"splash is {w}x{h}, isolinux wants 640x480"
print("splash: 640x480 PNG")
PY

# --- dry-run staging (stub binaries through the real stage script) ---
python3 - "$MANIFEST" <<'PY' || FAIL=1
import sys
rows = [l.rstrip("\n").split("|") for l in open(sys.argv[1])
        if l.strip() and not l.startswith("#")]
for pkg, bin_, name, generic, comment, cats, mime, kw, args, nodisp, term in rows:
    assert name and generic and comment and cats.endswith(";"), bin_
    assert nodisp in ("true", "false") and term in ("true", "false"), bin_
    assert args in ("", "%F", "%U"), (bin_, args)
print(f"desktop entries: {len(rows)} rows well-formed")
PY
STAGE_TMP=$(mktemp -d)
trap 'rm -rf "$STAGE_TMP"' EXIT INT TERM
mkdir -p "$STAGE_TMP/release" "$STAGE_TMP/includes.chroot"
cp -r "$CFG/includes.chroot/." "$STAGE_TMP/includes.chroot/"
for bin in $BINS; do
  printf '#!/bin/sh\nexit 0\n' > "$STAGE_TMP/release/$bin"
  chmod 755 "$STAGE_TMP/release/$bin"
done
if sh "$DISTRO/stage-suite.sh" "$STAGE_TMP/release" "$STAGE_TMP/includes.chroot"; then
  python3 - "$MANIFEST" "$STAGE_TMP/includes.chroot" <<'PY' || FAIL=1
import pathlib, sys
rows = [l.rstrip("\n").split("|") for l in open(sys.argv[1])
        if l.strip() and not l.startswith("#")]
inc = pathlib.Path(sys.argv[2])
for pkg, bin_, name, generic, comment, cats, mime, kw, args, nodisp, term in rows:
    assert (inc / "usr/local/bin" / bin_).stat().st_mode & 0o111, bin_
    text = (inc / "usr/share/applications" / f"{bin_}.desktop").read_text()
    kv = dict(l.split("=", 1) for l in text.splitlines() if "=" in l)
    assert kv["Name"] == name and kv["Terminal"] == term, bin_
    assert kv["Exec"] == (f"{bin_} {args}" if args else bin_), bin_
    assert (kv.get("NoDisplay") == "true") == (nodisp == "true"), bin_
    assert kv.get("MimeType", "") == mime, bin_
skel = (inc / "etc/skel/.config/mimeapps.list").read_text()
mirror = (inc / "usr/share/applications/mimeapps.list").read_text()
assert skel == mirror, "system mimeapps.list must mirror skel"
assert (inc / "usr/share/icons/hicolor/256x256/apps/crabbyfiles.png").is_file()
print(f"dry-run staging: {len(rows)} binaries + desktop entries staged, mimeapps mirrored")
PY
else
  err "dry-run staging via stage-suite.sh failed"
fi
# Missing-binary staging must fail loudly, never ship a partial suite.
rm "$STAGE_TMP/release/crabby-agent-mcp"
if sh "$DISTRO/stage-suite.sh" "$STAGE_TMP/release" "$STAGE_TMP/includes.chroot" 2>/dev/null; then
  err "stage-suite.sh succeeded with a missing binary"
fi

# --- first-boot hook: once per home, opt-out honored ---
mkdir -p "$STAGE_TMP/home" "$STAGE_TMP/stubbin"
cat > "$STAGE_TMP/stubbin/crabbyfiles" <<'EOS'
#!/bin/sh
echo "wizard=$CRABBY_WIZARD" >> "$HOME/first-boot-runs"
EOS
chmod 755 "$STAGE_TMP/stubbin/crabbyfiles"
FB="$CFG/includes.chroot/usr/local/bin/crabby-first-boot"
HOME="$STAGE_TMP/home" PATH="$STAGE_TMP/stubbin:$PATH" sh "$FB"
HOME="$STAGE_TMP/home" PATH="$STAGE_TMP/stubbin:$PATH" sh "$FB"
sleep 1
RUNS=$(wc -l < "$STAGE_TMP/home/first-boot-runs" 2>/dev/null || echo 0)
[ "$RUNS" = "1" ] || err "first-boot ran $RUNS times, want exactly 1"
grep -qx 'wizard=1' "$STAGE_TMP/home/first-boot-runs" \
  || err "first-boot did not launch the wizard (CRABBY_WIZARD=1)"
rm -rf "$STAGE_TMP/home/.config" "$STAGE_TMP/home/first-boot-runs"
HOME="$STAGE_TMP/home" PATH="$STAGE_TMP/stubbin:$PATH" CRABBY_FIRST_BOOT=0 sh "$FB"
sleep 1
[ ! -e "$STAGE_TMP/home/first-boot-runs" ] || err "CRABBY_FIRST_BOOT=0 opt-out ignored"
echo "first-boot: once per home, wizard flag set, opt-out honored"

if [ "$FAIL" != 0 ]; then echo "validate-distro: FAILED" >&2; exit 1; fi
echo "validate-distro: OK"

#!/bin/sh
# Signing readiness report: what exists, what is missing, and what
# each missing piece blocks. Read-only: prints presence only, never
# secret values; no network, no spending, no signing.
#
# Exit 0 always (it is a report); pass --strict to exit 1 while any
# production signing piece is missing. See docs/SIGNING.md.
set -u

strict=0
case "${1:-}" in
  "") ;;
  --strict) strict=1 ;;
  *) printf 'usage: %s [--strict]\n' "$0" >&2; exit 2 ;;
esac
[ "$#" -gt 1 ] && { printf 'usage: %s [--strict]\n' "$0" >&2; exit 2; }
missing=0

say() { printf '%s\n' "$*"; }
ok() { say "  [ready]   $*"; }
no() { say "  [missing] $*"; missing=1; }
info() { say "  [info]    $*"; }

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)

# Bounded grep over a regular file: a fifo source/YAML would
# hang the report forever and a huge one would load whole.
# Non-regular or oversize returns 2 (unusable = not ready,
# never parsed as a truncated prefix that could hide a
# placeholder past the cap). Symlink-to-regular is followed,
# as before. File contents are never printed.
grep_bounded() { # $1=pattern $2=file $3=cap-bytes
  [ -f "$2" ] || return 2
  # Prove the cap by reading cap+1 bytes only: `wc -c < file`
  # streamed the whole (possibly huge/growing) file first.
  _size=$(head -c "$(($3 + 1))" "$2" 2>/dev/null | wc -c | tr -d ' \t')
  case "$_size" in ''|*[!0-9]*) return 2 ;; esac
  [ "$_size" -le "$3" ] || return 2
  head -c "$3" "$2" 2>/dev/null | grep -Eq "$1"
}

# Count lines matching a pattern in a bounded regular file.
# Echoes the count; returns 2 when unusable (same rails as
# grep_bounded). grep -c exits 1 on zero matches -- that is a
# count of 0, not an error.
count_bounded() { # $1=pattern $2=file $3=cap-bytes
  [ -f "$2" ] || return 2
  _size=$(head -c "$(($3 + 1))" "$2" 2>/dev/null | wc -c | tr -d ' \t')
  case "$_size" in ''|*[!0-9]*) return 2 ;; esac
  [ "$_size" -le "$3" ] || return 2
  _n=$(head -c "$3" "$2" 2>/dev/null | grep -Ec "$1")
  case "$_n" in ''|*[!0-9]*) return 2 ;; esac
  printf '%s' "$_n"
}

# A variable counts as set only when it holds a non-whitespace
# character: a blank/whitespace value (a common CI secret mistake)
# must never read as [ready].
env_set() { # $1=name
  _v=$(printenv "$1" 2>/dev/null) || return 1
  printf '%s' "$_v" | grep -q '[^[:space:]]'
}
check_env() { # $1=name
  if env_set "$1"; then
    ok "$1 is set (value not printed)"
  else
    no "$1 is not set (or blank)"
  fi
}

say "CrabbyFiles signing readiness (docs/SIGNING.md)"
say ""
say "1. Ed25519 update/store manifest signing (offline seed)"
# A key counts as pinned only when the declaration literally reads
# Some([...]); None, a missing/renamed file, or any other shape is
# missing -- never infer "ready" from a failed grep.
check_key() { # $1=file $2=const $3=label $4=seed-kind
  # Anchored to a non-comment declaration at line start: a
  # commented-out `// pub const ... = Some([...])` (or a doc
  # mention) must never read as pinned.
  # Some([ alone also matched Some([999]) / Some([garbage]:
  # require 32 byte values (0-255) or the [byte; 32] repeat.
  _byte='(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])'
  if grep_bounded "^[[:space:]]*(pub[[:space:]]+)?const[[:space:]]+$2:[[:space:]]*Option<\[u8; 32\]>[[:space:]]*=[[:space:]]*Some\(\[(${_byte}[[:space:]]*,[[:space:]]*){31}${_byte}[[:space:]]*,?\]\);|^[[:space:]]*(pub[[:space:]]+)?const[[:space:]]+$2:[[:space:]]*Option<\[u8; 32\]>[[:space:]]*=[[:space:]]*Some\(\[${_byte};[[:space:]]*32\]\);" "$1" 1048576; then
    ok "$3 $2 is pinned"
  elif grep_bounded "^[[:space:]]*(pub[[:space:]]+)?const[[:space:]]+$2:[[:space:]]*Option<\[u8; 32\]>[[:space:]]*=[[:space:]]*None;" "$1" 1048576; then
    no "$3 $2 is None (no $4 seed generated/pinned)"
  else
    no "$3 $2 declaration not found in ${1#"$repo_root"/} (missing/renamed file, not a regular file, over 1048576 bytes, or unexpected shape; treating as unpinned)"
  fi
}
check_key "$repo_root/crates/core/src/update.rs" UPDATE_PUBLIC_KEY crabby_core release
check_key "$repo_root/crates/crabby-store/src/remote.rs" STORE_PUBLIC_KEY crabby-store store
if env_set CRABBY_SIGNING_SEED_FILE; then
  # The seed is key material: existence alone is not readiness. It
  # must be a regular, non-empty, non-symlink file with no group or
  # world access. Contents are never read.
  seed=$CRABBY_SIGNING_SEED_FILE
  if [ -L "$seed" ]; then
    no "CRABBY_SIGNING_SEED_FILE is a symlink (point it at the real offline seed file)"
  elif [ ! -f "$seed" ]; then
    no "CRABBY_SIGNING_SEED_FILE is set but the file does not exist"
  elif [ ! -s "$seed" ]; then
    no "CRABBY_SIGNING_SEED_FILE exists but is empty (not a seed)"
  elif [ "$(ls -ld -- "$seed" 2>/dev/null | cut -c2-10)" != "rw-------" ] && \
       [ "$(ls -ld -- "$seed" 2>/dev/null | cut -c2-10)" != "r--------" ]; then
    # Owner must be able to read it too: a 000/200 seed passed
    # the old group/world-only check as ready but is unusable.
    no "CRABBY_SIGNING_SEED_FILE is not owner-read-only or is group/world-accessible (chmod 600 it; seed is key material)"
  else
    ok "CRABBY_SIGNING_SEED_FILE is set, non-empty, owner-only (value not read)"
  fi
elif [ -n "${CRABBY_SIGNING_SEED_FILE:-}" ]; then
  no "CRABBY_SIGNING_SEED_FILE is set but blank"
else
  info "CRABBY_SIGNING_SEED_FILE not set (expected until the key ceremony; seed stays offline)"
fi

say ""
say "2. Windows Authenticode (SmartScreen)"
info "SignPath Foundation: declined 2026-12-14 on visibility; reapply after growth (docs/SIGNING.md)"
info "Azure Trusted Signing: not approved (paid; needs Roshan's spend decision)"
for var in AZURE_TENANT_ID AZURE_CLIENT_ID AZURE_CLIENT_SECRET \
           TRUSTED_SIGNING_ACCOUNT TRUSTED_SIGNING_CERT_PROFILE \
           SIGNPATH_API_TOKEN; do
  check_env "$var"
done
if command -v signtool >/dev/null 2>&1; then
  ok "signtool found: $(command -v signtool)"
elif command -v osslsigncode >/dev/null 2>&1; then
  ok "osslsigncode found: $(command -v osslsigncode)"
else
  no "neither signtool (Windows SDK) nor osslsigncode found on PATH"
fi

say ""
say "3. macOS Developer ID + notarization (Gatekeeper)"
for var in APPLE_DEVELOPER_ID_CERT APPLE_ID APPLE_TEAM_ID APPLE_NOTARY_PASSWORD; do
  check_env "$var"
done
if command -v codesign >/dev/null 2>&1; then
  ok "codesign found: $(command -v codesign)"
else
  no "codesign not found (needs a Mac with Xcode command line tools)"
fi

say ""
say "4. winget"
# A winget set is submittable only as the full 3-file set (version +
# installer + locale) with a real 64-hex InstallerSha256, an https
# setup.exe InstallerUrl, and no placeholder / DO-NOT-SUBMIT markers.
# Any YAML merely existing (e.g. the committed placeholder set) is
# not readiness.
winget_dir="$repo_root/packaging/windows/winget"
winget_problem=""
installer_yaml=""; locale_yaml=""; version_yaml=""
yaml_count=0
for f in "$winget_dir"/*.yaml; do
  # A dangling symlink is present-but-broken, not absent: the
  # old [ -e ] skip let an extra dangling .yaml (or a second
  # installer/locale file, last-wins) pass as a clean 3-set.
  if [ ! -e "$f" ] && [ ! -L "$f" ]; then continue; fi
  yaml_count=$((yaml_count + 1))
  case "$f" in
    *.installer.yaml)
      [ -n "$installer_yaml" ] && winget_problem="duplicate installer YAML in winget set"
      installer_yaml=$f ;;
    *.locale.*.yaml)
      [ -n "$locale_yaml" ] && winget_problem="duplicate locale YAML in winget set"
      locale_yaml=$f ;;
    *)
      [ -n "$version_yaml" ] && winget_problem="duplicate version YAML in winget set"
      version_yaml=$f ;;
  esac
  grep_bounded 'REPLACE_WITH|DO[ -]NOT[ -]SUBMIT' "$f" 262144
  case "$?" in
    0) winget_problem="${f##*/} still carries placeholder/DO-NOT-SUBMIT markers" ;;
    2) winget_problem="${f##*/} is not a regular file or is over 262144 bytes" ;;
  esac
done
if [ "$yaml_count" -ne 3 ]; then
  winget_problem="incomplete 3-file set (expected exactly 3 YAML files, found $yaml_count)"
elif [ -z "$installer_yaml" ] || [ -z "$locale_yaml" ] || [ -z "$version_yaml" ]; then
  winget_problem="incomplete 3-file set (need version + installer + locale YAML)"
elif [ -z "$winget_problem" ]; then
  # Exactly one InstallerSha256 and one InstallerUrl line: a
  # second (valid-looking) entry must not mask a first bad one
  # or vice versa, whichever a parser happens to pick.
  sha_lines=$(count_bounded '^[[:space:]]*(-[[:space:]]*)?InstallerSha256:' "$installer_yaml" 262144) || sha_lines=bad
  url_lines=$(count_bounded '^[[:space:]]*(-[[:space:]]*)?InstallerUrl:' "$installer_yaml" 262144) || url_lines=bad
  if [ "$sha_lines" != "1" ]; then
    winget_problem="expected exactly one InstallerSha256 line, found $sha_lines"
  elif [ "$url_lines" != "1" ]; then
    winget_problem="expected exactly one InstallerUrl line, found $url_lines"
  elif grep_bounded '^[[:space:]]*(-[[:space:]]*)?InstallerSha256:[[:space:]]*['"'"'"]?0{64}['"'"'"]?[[:space:]]*$' "$installer_yaml" 262144; then
    winget_problem="InstallerSha256 is the all-zero placeholder digest"
  elif ! grep_bounded '^[[:space:]]*(-[[:space:]]*)?InstallerSha256:[[:space:]]*['"'"'"]?[0-9A-Fa-f]{64}['"'"'"]?[[:space:]]*$' "$installer_yaml" 262144; then
    winget_problem="InstallerSha256 is not a real 64-hex digest"
  elif grep_bounded '^[[:space:]]*(-[[:space:]]*)?InstallerUrl:[[:space:]]*['"'"'"]?https://[^/@[:space:]'"'"'"]*@' "$installer_yaml" 262144; then
    winget_problem="InstallerUrl carries userinfo/credentials"
  elif ! grep_bounded '^[[:space:]]*(-[[:space:]]*)?InstallerUrl:[[:space:]]*['"'"'"]?https://[A-Za-z0-9.-]+(:[0-9]+)?(/[A-Za-z0-9._~+-]+)*-setup\.exe['"'"'"]?[[:space:]]*$' "$installer_yaml" 262144; then
    winget_problem="InstallerUrl is not a plain https setup.exe URL (no userinfo/query/fragment)"
  fi
fi
if [ -z "$winget_problem" ]; then
  ok "winget 3-file manifest set submittable (real hash + https setup.exe URL, no placeholders)"
else
  no "winget manifest not submittable: $winget_problem (needs a published crabbyfiles-<version>-setup.exe asset + hash; generator: tools/signing/generate-winget-manifest.py)"
fi

say ""
if [ "$missing" -eq 0 ]; then
  say "All production signing pieces present."
else
  say "Unsigned today: release notes must say so plainly (SmartScreen/Gatekeeper warnings expected)."
fi
[ "$strict" -eq 1 ] && [ "$missing" -ne 0 ] && exit 1
exit 0

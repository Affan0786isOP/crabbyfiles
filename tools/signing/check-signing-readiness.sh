#!/bin/sh
# Signing readiness report: what exists, what is missing, and what
# each missing piece blocks. Read-only: prints presence only, never
# secret values; no network, no spending, no signing.
#
# Exit 0 always (it is a report); pass --strict to exit 1 while any
# production signing piece is missing. See docs/SIGNING.md.
set -u

strict=0
[ "${1:-}" = "--strict" ] && strict=1
missing=0

say() { printf '%s\n' "$*"; }
ok() { say "  [ready]   $*"; }
no() { say "  [missing] $*"; missing=1; }
info() { say "  [info]    $*"; }

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)

say "CrabbyFiles signing readiness (docs/SIGNING.md)"
say ""
say "1. Ed25519 update/store manifest signing (offline seed)"
if grep -q "UPDATE_PUBLIC_KEY: Option<\[u8; 32\]> = None" \
    "$repo_root/crates/core/src/update.rs" 2>/dev/null; then
  no "crabby_core UPDATE_PUBLIC_KEY is None (no release seed generated/pinned)"
else
  ok "crabby_core UPDATE_PUBLIC_KEY is pinned"
fi
if grep -q "STORE_PUBLIC_KEY: Option<\[u8; 32\]> = None" \
    "$repo_root/crates/crabby-store/src/remote.rs" 2>/dev/null; then
  no "crabby-store STORE_PUBLIC_KEY is None (no store seed generated/pinned)"
else
  ok "crabby-store STORE_PUBLIC_KEY is pinned"
fi
if [ -n "${CRABBY_SIGNING_SEED_FILE:-}" ]; then
  if [ -f "$CRABBY_SIGNING_SEED_FILE" ]; then
    ok "CRABBY_SIGNING_SEED_FILE is set and the file exists (value not read)"
  else
    no "CRABBY_SIGNING_SEED_FILE is set but the file does not exist"
  fi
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
  if [ -n "$(printenv "$var" 2>/dev/null)" ]; then
    ok "$var is set (value not printed)"
  else
    no "$var is not set"
  fi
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
  if [ -n "$(printenv "$var" 2>/dev/null)" ]; then
    ok "$var is set (value not printed)"
  else
    no "$var is not set"
  fi
done
if command -v codesign >/dev/null 2>&1; then
  ok "codesign found: $(command -v codesign)"
else
  no "codesign not found (needs a Mac with Xcode command line tools)"
fi

say ""
say "4. winget"
if ls "$repo_root"/packaging/windows/winget/*.yaml >/dev/null 2>&1; then
  ok "winget manifest YAML present under packaging/windows/winget/"
else
  no "no winget manifest yet (needs a published crabbyfiles-<version>-setup.exe asset + hash; generator: tools/signing/generate-winget-manifest.py)"
fi

say ""
if [ "$missing" -eq 0 ]; then
  say "All production signing pieces present."
else
  say "Unsigned today: release notes must say so plainly (SmartScreen/Gatekeeper warnings expected)."
fi
[ "$strict" -eq 1 ] && [ "$missing" -ne 0 ] && exit 1
exit 0

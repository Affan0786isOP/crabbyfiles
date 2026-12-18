#!/usr/bin/env python3
"""Static macOS packaging validator (no Mac required).

Pins the macOS bundle surface against drift:

- core Info.plist carries __VERSION__ tokens (substituted by
  make-app.sh from crates/app/Cargo.toml at bundle time), so a
  version bump cannot silently stale the core bundle the way a
  hardcoded copy did; bundle id / executable / icon / minimum
  system version / folder document type / crabby-share:// URL
  scheme / Bonjour service / local-network usage description
  stay as shipped;
- Info-suite.plist.in keeps its __DISPLAY__/__BINARY__/
  __BUNDLE_ID__/__VERSION__ tokens and agrees with the core
  plist on icon and minimum system version;
- make-app.sh reads the version from crates/app/Cargo.toml,
  its hardcoded fallback matches that version, it substitutes
  __VERSION__ for the core bundle too, derives suite bundle
  ids under com.crabbyfiles., and keeps the honest
  unsigned/unnotarized note (signing needs Roshan's Developer
  ID account);
- package-zip.sh only accepts arm64/x86_64, ships
  INSTALL-MACOS.md + LICENSE beside the .app bundles, and
  prints the SHA256SUMS.txt line;
- INSTALL-MACOS.md keeps the unsigned/Gatekeeper and checksum
  guidance users rely on.

What this cannot prove: Gatekeeper behaviour, notarization, or
that the app launches on a real Mac -- manual smoke owed
(packaging/macos-notes.md). Stdlib only; exit 1 on any drift.
"""
import argparse
import pathlib
import plistlib
import re
import sys

FAILURES = []


def check(cond, msg):
    print(("ok   " if cond else "FAIL ") + msg)
    if not cond:
        FAILURES.append(msg)


def load_plist(path):
    with open(path, "rb") as fh:
        return plistlib.load(fh)


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--root", default=None)
    if sum(a == "--root" or a.startswith("--root=") for a in sys.argv[1:]) > 1:
        parser.error("--root given more than once")
    args = parser.parse_args()
    root = (pathlib.Path(args.root) if args.root
            else pathlib.Path(__file__).resolve().parent.parent.parent)
    macos = root / "packaging/macos"

    cargo = (root / "crates/app/Cargo.toml").read_text()
    match = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M)
    check(match is not None, "crates/app/Cargo.toml declares a version")
    version = match.group(1) if match else ""

    core = load_plist(macos / "Info.plist")
    check(core.get("CFBundleVersion") == "__VERSION__"
          and core.get("CFBundleShortVersionString") == "__VERSION__",
          "core Info.plist version is the __VERSION__ token, "
          "not a hardcoded copy that can go stale")
    check(core.get("CFBundleIdentifier") == "com.crabbyfiles.app",
          "core bundle id is com.crabbyfiles.app")
    check(core.get("CFBundleExecutable") == "crabbyfiles"
          and core.get("CFBundleName") == "CrabbyFiles"
          and core.get("CFBundleDisplayName") == "CrabbyFiles"
          and core.get("CFBundlePackageType") == "APPL"
          and core.get("CFBundleIconFile") == "crabbyfiles",
          "core plist names executable/display/package/icon")
    check(core.get("LSMinimumSystemVersion") == "11.0",
          "core minimum system version is 11.0")
    doc_types = core.get("CFBundleDocumentTypes", [])
    check(any("public.folder" in d.get("LSItemContentTypes", [])
              for d in doc_types),
          "core plist declares the folder document type")
    url_types = core.get("CFBundleURLTypes", [])
    check(any("crabby-share" in u.get("CFBundleURLSchemes", [])
              for u in url_types),
          "core plist declares the crabby-share:// URL scheme")
    check("_crabby-share._tcp" in core.get("NSBonjourServices", []),
          "core plist declares the _crabby-share._tcp Bonjour service")
    check(bool(core.get("NSLocalNetworkUsageDescription")),
          "core plist explains local-network use")

    suite_text = (macos / "Info-suite.plist.in").read_text()
    for token in ("__DISPLAY__", "__BINARY__", "__BUNDLE_ID__",
                  "__VERSION__"):
        check(token in suite_text,
              f"suite plist template keeps the {token} token")
    suite = load_plist(macos / "Info-suite.plist.in")
    check(suite.get("CFBundleVersion") == "__VERSION__"
          and suite.get("CFBundleShortVersionString") == "__VERSION__",
          "suite plist version is the __VERSION__ token")
    check(suite.get("CFBundleIconFile") == core.get("CFBundleIconFile")
          and suite.get("LSMinimumSystemVersion")
          == core.get("LSMinimumSystemVersion"),
          "suite plist agrees with core on icon/minimum version")

    make_app = (macos / "make-app.sh").read_text()
    check("crates/app/Cargo.toml" in make_app,
          "make-app.sh reads the version from crates/app/Cargo.toml")
    fallback = re.search(r'VERSION=([0-9][0-9A-Za-z.\-]*)', make_app)
    check(fallback is not None and fallback.group(1) == version,
          f"make-app.sh fallback version matches Cargo ({version})"
          + ("" if fallback and fallback.group(1) == version
             else f" -- desync: fallback="
                  f"{fallback.group(1) if fallback else 'missing'}"))
    check(make_app.count('s/__VERSION__/$VERSION/g') >= 2,
          "make-app.sh substitutes __VERSION__ for core and suite")
    check('bundle_id="com.crabbyfiles.' in make_app,
          "suite bundle ids derive under com.crabbyfiles.")
    check("NOT Developer ID signed or notarized" in make_app,
          "make-app.sh keeps the unsigned/unnotarized honesty note")

    package_zip = (macos / "package-zip.sh").read_text()
    check("arm64|x86_64" in package_zip,
          "package-zip.sh only accepts arm64/x86_64")
    check("INSTALL-MACOS.md" in package_zip
          and "LICENSE" in package_zip
          and "SHA256SUMS.txt" in package_zip,
          "package-zip.sh ships install notes + LICENSE and "
          "prints the SHA256SUMS.txt line")

    install = (macos / "INSTALL-MACOS.md").read_text()
    check("Not Developer ID signed and not notarized" in install
          and "Gatekeeper" in install
          and "SHA256SUMS.txt" in install,
          "INSTALL-MACOS.md keeps unsigned/Gatekeeper/checksum guidance")
    check("macOS 11" in install,
          "INSTALL-MACOS.md minimum version matches the plist")

    if FAILURES:
        print(f"check-macos: {len(FAILURES)} failure(s)")
        return 1
    print(f"check-macos: OK (version {version} via __VERSION__ token)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

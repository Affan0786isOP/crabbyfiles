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
  __BUNDLE_ID__/__VERSION__/__CATEGORY__/__HANDLER_TYPES__ tokens
  and agrees with the core plist on icon and minimum system
  version; make-app.sh generates Alternate-role document/URL
  handler types from the catalog MimeType (unmapped MIME types
  refuse) and the app category from catalog Categories;
- make-app.sh reads the version from crates/app/Cargo.toml
  and refuses (no hardcoded fallback) when it cannot parse
  one, substitutes __VERSION__ for the core bundle too with
  XML/sed escaping, gates bundled binaries on Mach-O
  magic/CPU (stub escape is explicit opt-in), derives suite
  bundle ids under com.crabbyfiles., and keeps the honest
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
import os
import stat
import argparse
import pathlib
import plistlib
import re
import sys


MAX_READ_BYTES = 8 * 1024 * 1024


def _read_bounded(path, limit, head=False):
    """Read at most limit bytes from a regular file, refusing
    non-regular files (a fifo in the checked tree must not hang the
    checker) and files over the limit (proven by reading limit+1
    bytes, not by trusting metadata)."""
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise OSError(f"refusing to read non-regular file: {path}")
        chunks, total = [], 0
        while total < limit + (0 if head else 1):
            chunk = os.read(fd, min(65536, limit + (0 if head else 1) - total))
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
        if not head and total > limit:
            raise OSError(f"file exceeds {limit} bytes: {path}")
        return b"".join(chunks)
    finally:
        os.close(fd)


def read_text_bounded(path, errors="strict"):
    return _read_bounded(path, MAX_READ_BYTES).decode("utf-8", errors)


def read_bytes_bounded(path):
    return _read_bounded(path, MAX_READ_BYTES)


def read_head_bounded(path, count):
    return _read_bounded(path, count, head=True)

FAILURES = []


def check(cond, msg):
    print(("ok   " if cond else "FAIL ") + msg)
    if not cond:
        FAILURES.append(msg)


def load_plist(path):
    """Parsed plist dict, or {} after a recorded failure.

    Bounded regular-file read (a fifo Info.plist hung the
    checker; open() bypassed read_bytes_bounded) and malformed
    or non-dict plists are a clean FAIL, not a plistlib
    traceback / .get AttributeError.
    """
    try:
        data = plistlib.loads(read_bytes_bounded(path))
    except Exception as exc:  # plistlib raises several types
        check(False, f"{path.name} does not parse as a plist "
                     f"({type(exc).__name__})")
        return {}
    if not isinstance(data, dict):
        check(False, f"{path.name} plist root is not a dict")
        return {}
    return data


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--root", default=None)
    if sum(a == "--root" or a.startswith("--root=") for a in sys.argv[1:]) > 1:
        parser.error("--root given more than once")
    args = parser.parse_args()
    if args.root == "":
        parser.error("--root must not be empty")
    root = (pathlib.Path(args.root) if args.root is not None
            else pathlib.Path(__file__).resolve().parent.parent.parent)
    macos = root / "packaging/macos"

    cargo = read_text_bounded((root / "crates/app/Cargo.toml"))
    match = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M)
    check(match is not None, "crates/app/Cargo.toml declares a version")
    version = match.group(1) if match else ""
    check(re.fullmatch(r"\d+\.\d+\.\d+", version) is not None,
          "crates/app version is plain X.Y.Z")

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
    if not isinstance(doc_types, list):
        doc_types = []
    check(any(isinstance(d, dict)
              and isinstance(d.get("LSItemContentTypes"), list)
              and "public.folder" in d["LSItemContentTypes"]
              for d in doc_types),
          "core plist declares the folder document type")
    url_types = core.get("CFBundleURLTypes", [])
    if not isinstance(url_types, list):
        url_types = []
    # Exact sets, not any(): adding https to the scheme array
    # (claiming every https link) or a second Bonjour service
    # passed the membership checks.
    schemes = [s for u in url_types if isinstance(u, dict)
               and isinstance(u.get("CFBundleURLSchemes"), list)
               for s in u["CFBundleURLSchemes"]]
    check(schemes == ["crabby-share"],
          "core plist declares exactly the crabby-share:// "
          f"URL scheme (got {schemes})")
    check("NSAppTransportSecurity" not in core,
          "core plist declares no NSAppTransportSecurity "
          "exception (no arbitrary loads)")
    bonjour = core.get("NSBonjourServices", [])
    check(bonjour == ["_crabby-share._tcp"],
          "core plist declares exactly the _crabby-share._tcp "
          f"Bonjour service (got {bonjour})")
    check(isinstance(core.get("NSLocalNetworkUsageDescription"), str)
          and bool(core["NSLocalNetworkUsageDescription"].strip()),
          "core plist explains local-network use")

    suite_text = read_text_bounded((macos / "Info-suite.plist.in"))
    for token in ("__DISPLAY__", "__BINARY__", "__BUNDLE_ID__",
                  "__VERSION__", "__CATEGORY__",
                  "__HANDLER_TYPES__"):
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

    make_app = read_text_bounded((macos / "make-app.sh"))
    check("crates/app/Cargo.toml" in make_app,
          "make-app.sh reads the version from crates/app/Cargo.toml")
    check(not re.search(r'VERSION=[0-9]', make_app)
          and "refusing to guess" in make_app,
          "make-app.sh has no hardcoded version fallback; an "
          "unparseable Cargo version refuses")
    check(make_app.count('s/__VERSION__/$(plist_value "$VERSION")/g') >= 2,
          "make-app.sh substitutes __VERSION__ for core and suite")
    check("CRABBY_ALLOW_STUB_BINARIES" in make_app
          and "check_macho" in make_app,
          "make-app.sh gates binaries on Mach-O magic/CPU with "
          "an explicit stub escape")
    check("mime_uti_exts" in make_app
          and "handler_fragment" in make_app
          and "CFBundleDocumentTypes" in make_app
          and "CFBundleURLTypes" in make_app
          and "Alternate" in make_app
          and "no macOS UTI mapping" in make_app,
          "make-app.sh generates Alternate-role handler types "
          "from the catalog, refusing unmapped MIME types")
    check("app_category" in make_app
          and "public.app-category." in make_app,
          "make-app.sh derives LSApplicationCategoryType from "
          "catalog Categories")
    check('bundle_id="com.crabbyfiles.' in make_app,
          "suite bundle ids derive under com.crabbyfiles.")
    check("NOT Developer ID signed or notarized" in make_app,
          "make-app.sh keeps the unsigned/unnotarized honesty note")

    package_zip = read_text_bounded((macos / "package-zip.sh"))
    check("arm64|x86_64" in package_zip,
          "package-zip.sh only accepts arm64/x86_64")
    check("INSTALL-MACOS.md" in package_zip
          and "LICENSE" in package_zip
          and "SHA256SUMS.txt" in package_zip,
          "package-zip.sh ships install notes + LICENSE and "
          "prints the SHA256SUMS.txt line")

    install = read_text_bounded((macos / "INSTALL-MACOS.md"))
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
    try:
        sys.exit(main())
    except (OSError, UnicodeDecodeError) as exc:
        print(f"cannot read checked tree: {exc}", file=sys.stderr)
        sys.exit(1)

#!/usr/bin/env python3
"""Generate a winget manifest from a *real* published installer asset.

No fabricated URLs or hashes: this refuses to run unless the
installer file exists locally, its SHA-256 is computed from those
exact bytes, the URL is https and ends with the same filename, and
(optionally) the hash matches the release SHA256SUMS.txt and the
version matches the repo (crates/app/Cargo.toml +
packaging/windows/crabbyfiles.iss).

As of the v0.2.0 packaging prep no
`crabbyfiles-<version>-setup.exe` has been published (releases so
far ship portable zips), so the committed files under
packaging/windows/winget/draft-0.2.0/ are a non-submittable draft
with placeholder URL/hash. Run this only after the setup.exe is a
real GitHub release asset; see packaging/windows/winget/README.md.

Usage:
  generate-winget-manifest.py \
      --version 0.1.4 \
      --installer-file dist/crabbyfiles-0.1.4-setup.exe \
      --installer-url https://github.com/crabbyfiles/crabbyfiles/releases/download/v0.1.4/crabbyfiles-0.1.4-setup.exe \
      --sha256sums dist/SHA256SUMS.txt \
      --repo-root . \
      --out /tmp/winget-out

Writes <out>/manifests/r/RoshanKumarSingh/CrabbyFiles/<version>/
with the three schema-1.6.0 files winget-pkgs expects. It does not
submit anything; submission is a PR to microsoft/winget-pkgs (or
`wingetcreate`) after local `winget validate` / install testing.
"""

import argparse
import hashlib
import re
import sys
from pathlib import Path
from urllib.parse import urlparse

PACKAGE_ID = "RoshanKumarSingh.CrabbyFiles"
PUBLISHER = "Roshan Kumar Singh"
MANIFEST_VERSION = "1.6.0"


class _Once(argparse.Action):
    """Refuse a repeated flag instead of silently last-winning."""

    def __call__(self, parser, namespace, values, option_string=None):
        if getattr(namespace, self.dest + "_seen", False):
            parser.error(f"{option_string} given more than once")
        setattr(namespace, self.dest + "_seen", True)
        setattr(namespace, self.dest, values)



def fail(message):
    print(f"generate-winget-manifest: error: {message}", file=sys.stderr)
    return 1


def sha256_of(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def yaml_scalar(value):
    """Quote a scalar only when YAML would otherwise misread it."""
    if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 ._+/@-]*", value) and ": " not in value:
        return value
    return "'" + value.replace("'", "''") + "'"


def check_repo_version(repo_root, version):
    cargo = Path(repo_root) / "crates" / "app" / "Cargo.toml"
    iss = Path(repo_root) / "packaging" / "windows" / "crabbyfiles.iss"
    for path, pattern in (
        (cargo, r'(?m)^version\s*=\s*"([^"]+)"'),
        (iss, r'#define AppVersion "([^"]+)"'),
    ):
        if not path.is_file():
            return f"{path} not found (pass --repo-root or drop it)"
        match = re.search(pattern, path.read_text(encoding="utf-8"))
        if not match:
            return f"could not read version from {path}"
        if match.group(1) != version:
            return (
                f"version mismatch: --version {version} but {path} says "
                f"{match.group(1)}; bump the repo or fix --version"
            )
    return None


def check_sha256sums(sums_path, filename, digest):
    for line in Path(sums_path).read_text(encoding="utf-8").splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[-1].lstrip("*") == filename:
            if parts[0].lower() != digest:
                return (
                    f"SHA256SUMS entry for {filename} is {parts[0].lower()} "
                    f"but the installer file hashes to {digest}"
                )
            return None
    return f"{sums_path} has no entry for {filename}"


def render(version, installer_url, digest):
    version_yaml = f"""PackageIdentifier: {PACKAGE_ID}
PackageVersion: {version}
DefaultLocale: en-US
ManifestType: version
ManifestVersion: {MANIFEST_VERSION}
"""
    installer_yaml = f"""PackageIdentifier: {PACKAGE_ID}
PackageVersion: {version}
InstallerType: inno
Scope: user
InstallModes:
- interactive
- silent
- silentWithProgress
Installers:
- Architecture: x64
  InstallerUrl: {installer_url}
  InstallerSha256: {digest.upper()}
ManifestType: installer
ManifestVersion: {MANIFEST_VERSION}
"""
    locale_yaml = f"""PackageIdentifier: {PACKAGE_ID}
PackageVersion: {version}
PackageLocale: en-US
Publisher: {PUBLISHER}
PublisherUrl: https://crabbyfiles.com
PublisherSupportUrl: https://github.com/crabbyfiles/crabbyfiles/issues
PackageName: CrabbyFiles
PackageUrl: https://crabbyfiles.com
License: MIT
LicenseUrl: https://github.com/crabbyfiles/crabbyfiles/blob/main/LICENSE
ShortDescription: Fast cross-platform file explorer and suite in pure Rust with its own UI engine
Description: >-
  CrabbyFiles is a polished file explorer with a familiar Windows
  feel, built in pure Rust on its own UI engine (own platform layer,
  CPU renderer, and text engine; audited pure-Rust crypto crates, no
  C or UI frameworks). Tabs, search, previews, and nearby sharing,
  with no telemetry. The default install is the Full type:
  CrabbyFiles core plus 14 suite apps and 15 system tools, each
  with its own Start Menu entry; the opt-in Crabby Shell layer is
  not included and never replaces the Windows shell. For
  CrabbyFiles core only, install with --custom "/TYPE=compact".
  The installer is currently unsigned, so SmartScreen will warn.
  Free and MIT-licensed.
ReleaseNotesUrl: https://github.com/crabbyfiles/crabbyfiles/releases/tag/v{version}
Moniker: crabbyfiles
Tags:
- file-explorer
- file-manager
- rust
ManifestType: defaultLocale
ManifestVersion: {MANIFEST_VERSION}
"""
    return {
        f"{PACKAGE_ID}.yaml": version_yaml,
        f"{PACKAGE_ID}.installer.yaml": installer_yaml,
        f"{PACKAGE_ID}.locale.en-US.yaml": locale_yaml,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(
        description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("--version", action=_Once, required=True, help="e.g. 0.1.4 (no leading v)")
    parser.add_argument("--installer-file", action=_Once, required=True, help="real local setup.exe")
    parser.add_argument("--installer-url", action=_Once, required=True, help="published https URL of that exact file")
    parser.add_argument("--sha256sums", action=_Once, help="release SHA256SUMS.txt to cross-check")
    parser.add_argument("--repo-root", action=_Once, help="if given, version must match Cargo.toml + .iss")
    parser.add_argument("--out", action=_Once, required=True, help="output root directory")
    args = parser.parse_args(argv)

    version = args.version.strip()
    if not re.fullmatch(r"\d+\.\d+\.\d+([-.][0-9A-Za-z.-]+)?", version):
        return fail(f"bad --version {version!r} (expected MAJOR.MINOR.PATCH, no leading v)")

    installer = Path(args.installer_file)
    if not installer.is_file():
        return fail(
            f"installer file {installer} does not exist; winget manifests "
            "are generated from a real published asset only"
        )
    expected_name = f"crabbyfiles-{version}-setup.exe"
    if installer.name != expected_name:
        return fail(
            f"installer filename {installer.name!r} != {expected_name!r} "
            "(OutputBaseFilename in packaging/windows/crabbyfiles.iss)"
        )
    # A real Inno setup.exe is a PE image; refuse zips renamed .exe.
    with open(installer, "rb") as handle:
        magic = handle.read(2)
    if magic != b"MZ":
        return fail(f"{installer} is not a PE executable (no MZ header); refusing")

    url = args.installer_url.strip()
    parsed = urlparse(url)
    if parsed.scheme != "https" or not parsed.netloc:
        return fail(f"--installer-url must be https, got {url!r}")
    if Path(parsed.path).name != expected_name:
        return fail(
            f"--installer-url must end with /{expected_name}, got {url!r}"
        )

    digest = sha256_of(installer)
    if args.sha256sums:
        problem = check_sha256sums(args.sha256sums, expected_name, digest)
        if problem:
            return fail(problem)
    if args.repo_root:
        problem = check_repo_version(args.repo_root, version)
        if problem:
            return fail(problem)

    out_dir = (
        Path(args.out)
        / "manifests" / "r" / "RoshanKumarSingh" / "CrabbyFiles" / version
    )
    out_dir.mkdir(parents=True, exist_ok=True)
    for name, content in render(version, url, digest).items():
        (out_dir / name).write_text(content, encoding="utf-8")
        print(f"wrote {out_dir / name}")
    print(f"InstallerSha256: {digest.upper()} (computed from {installer})")
    print("Next: winget validate / test-install locally, then PR to microsoft/winget-pkgs.")
    print("Note: unsigned installers still trigger SmartScreen; see docs/SIGNING.md.")
    return 0


if __name__ == "__main__":
    sys.exit(main())

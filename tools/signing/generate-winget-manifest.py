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
import os
import re
import stat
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


MAX_TEXT_BYTES = 1024 * 1024


def open_regular(path):
    """Open path read-only, refusing anything but a regular file.

    O_NONBLOCK + fstat closes the stat-then-open window: a fifo
    swapped in after an is_file() check refuses here instead of
    blocking the open forever. A symlink to a regular file is
    still followed, as before. Raises OSError/ValueError.
    """
    flags = os.O_RDONLY | getattr(os, "O_NONBLOCK", 0)
    fd = os.open(path, flags)
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError(f"{path} is not a regular file")
    except BaseException:
        os.close(fd)
        raise
    return os.fdopen(fd, "rb")


def read_bounded_text(path, cap=MAX_TEXT_BYTES):
    """UTF-8 text of a regular file, at most cap bytes.

    Oversize is proven by reading cap+1 bytes rather than trusting
    metadata. Raises OSError/ValueError (incl. non-UTF-8).
    """
    with open_regular(path) as handle:
        data = handle.read(cap + 1)
    if len(data) > cap:
        raise ValueError(f"{path} is larger than {cap} bytes")
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise ValueError(f"{path} is not valid UTF-8: {exc}") from exc


def sha256_of(path):
    digest = hashlib.sha256()
    with open_regular(path) as handle:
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
        try:
            text = read_bounded_text(path)
        except (OSError, ValueError) as exc:
            return f"cannot read {path}: {exc}"
        match = re.search(pattern, text)
        if not match:
            return f"could not read version from {path}"
        if match.group(1) != version:
            return (
                f"version mismatch: --version {version} but {path} says "
                f"{match.group(1)}; bump the repo or fix --version"
            )
    return None


def check_sha256sums(sums_path, filename, digest):
    try:
        text = read_bounded_text(sums_path)
    except (OSError, ValueError) as exc:
        return f"cannot read SHA256SUMS file: {exc}"
    for line in text.splitlines():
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


SYSTEM_OUT_PREFIXES = (
    "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot",
    "/proc", "/sys", "/dev", "/root", "/opt", "/System", "/Library",
    "/private/etc",
)


def check_out_destination(raw_out, out_dir, names):
    """Refuse an --out tree that would write through a symlink or
    into a system directory. Returns a problem string or None.

    write_text follows symlinks, so a symlinked manifest file (or any
    symlinked component of the output path) would be overwritten in
    its target. All three destinations are preflighted before any
    directory is created or file written.
    """
    if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in raw_out):
        return f"--out {raw_out!r} contains control characters"
    parts = raw_out.split("/")
    if "" in parts[1:-1] or "." in parts or ".." in parts:
        return (
            f"--out {raw_out!r} has doubled-slash or dot components; "
            "spell the output directory plainly"
        )
    absolute = out_dir if out_dir.is_absolute() else Path.cwd() / out_dir
    root = Path(raw_out)
    root = root if root.is_absolute() else Path.cwd() / root
    spelled = str(root)
    if spelled in ("/", "/home", "/var") or any(
        spelled == prefix or spelled.startswith(prefix + "/")
        for prefix in SYSTEM_OUT_PREFIXES
    ):
        return f"--out {raw_out!r} is inside a system directory"
    # Walk every existing component of the destination directory.
    current = Path(absolute.anchor)
    for part in absolute.parts[1:]:
        current = current / part
        try:
            mode = os.lstat(current).st_mode
        except FileNotFoundError:
            break
        except OSError as exc:
            return f"cannot stat output path component {current}: {exc}"
        if stat.S_ISLNK(mode):
            # macOS ships /tmp and /var as links into /private; those
            # two, pointing at their canonical targets, are the OS
            # itself, not a planted redirect.
            if str(current) in ("/tmp", "/var") and os.readlink(
                current
            ) in ("private/tmp", "private/var", "/private/tmp",
                  "/private/var"):
                continue
            return (
                f"output path component {current} is a symlink; "
                "refusing to write manifests through it"
            )
        if not stat.S_ISDIR(mode):
            return f"output path component {current} is not a directory"
    for name in names:
        dest = absolute / name
        try:
            mode = os.lstat(dest).st_mode
        except FileNotFoundError:
            continue
        except OSError as exc:
            return f"cannot stat manifest destination {dest}: {exc}"
        if stat.S_ISLNK(mode) or not stat.S_ISREG(mode):
            return (
                f"manifest destination {dest} exists and is not a "
                "regular file; refusing to write through it"
            )
    return None


def write_manifest(dest, content):
    """Write one manifest without following a symlink at dest."""
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC
    flags |= getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(dest, flags, 0o644)
    with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(content)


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
    try:
        with open_regular(installer) as handle:
            magic = handle.read(2)
    except (OSError, ValueError) as exc:
        return fail(f"cannot read installer file: {exc}")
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

    try:
        digest = sha256_of(installer)
    except (OSError, ValueError) as exc:
        return fail(f"cannot hash installer file: {exc}")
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
    manifests = render(version, url, digest)
    problem = check_out_destination(args.out, out_dir, manifests)
    if problem:
        return fail(problem)
    out_dir.mkdir(parents=True, exist_ok=True)
    for name, content in manifests.items():
        write_manifest(out_dir / name, content)
        print(f"wrote {out_dir / name}")
    print(f"InstallerSha256: {digest.upper()} (computed from {installer})")
    print("Next: winget validate / test-install locally, then PR to microsoft/winget-pkgs.")
    print("Note: unsigned installers still trigger SmartScreen; see docs/SIGNING.md.")
    return 0


if __name__ == "__main__":
    sys.exit(main())

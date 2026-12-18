#!/usr/bin/env python3
"""Offline end-to-end dry run of the release publish path.

The individual pieces are unit/fixture tested (the three
package-zip scripts, generate-sha256sums.py, verify-release.sh),
but nothing tied them together: a renamed asset in the draft
notes, a zip script writing a different filename, or a sums
format drift would only surface at publish time, in front of
users. This harness proves the whole chain with stub binaries
before Chief publishes:

  stub binaries
    -> packaging/{linux,macos,windows}/package-zip.sh
    -> dist/ contains exactly the zip asset names promised in
       docs/releases/v0.2.0-draft-notes.md (setup.exe is
       conditional there; --with-setup adds a stub installer)
    -> generate-sha256sums.py --dir dist
    -> verify-release.sh dist  +  generate-sha256sums.py --check
    -> tamper one asset byte in a copy: verification must fail

Everything runs in a temp fixture tree copied from --root; the
checkout is never written. No network, no signing, no publish:
stub bytes only, so a green run proves names/contents/hashes
line up, never that real binaries work on real hardware.

Usage:
  release-dry-run.py [--root DIR] [--with-setup] [--keep]
"""

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

MAX_TEXT_BYTES = 1024 * 1024
NOTES_REL = "docs/releases/v0.2.0-draft-notes.md"


def fail(message):
    print(f"release-dry-run: FAIL: {message}", file=sys.stderr)
    return 1


def read_bounded(path):
    """Regular-file-only bounded text read; None when unusable."""
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    except OSError:
        return None
    try:
        import stat
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            return None
        data = os.read(fd, MAX_TEXT_BYTES + 1)
        if len(data) > MAX_TEXT_BYTES:
            return None
        return data.decode("utf-8")
    except (OSError, UnicodeDecodeError):
        return None
    finally:
        os.close(fd)


def expected_assets(notes_text, version, with_setup):
    """Zip asset names promised in the draft-notes asset table.

    Table rows look like: | `crabbyfiles-linux-x86_64.zip` | ... |
    The setup.exe row is conditional in the notes, so it is only
    expected with --with-setup. SHA256SUMS.txt must be promised.
    """
    names = []
    for line in notes_text.splitlines():
        match = re.match(r"\|\s*`([^`]+)`\s*\|", line)
        if match:
            names.append(match.group(1))
    zips = sorted(n for n in names if n.endswith(".zip"))
    if "SHA256SUMS.txt" not in names:
        return None, "draft notes asset table does not promise SHA256SUMS.txt"
    if not zips:
        return None, "draft notes asset table promises no zip assets"
    setup = f"crabbyfiles-{version}-setup.exe"
    if with_setup:
        if setup not in names:
            return None, f"draft notes do not promise {setup}"
        zips.append(setup)
    return sorted(zips), None


def run(argv, env=None):
    return subprocess.run(argv, capture_output=True, text=True,
                          timeout=120, env=env)


def build_fixture(root, fix):
    """Copy the minimal tree the three zip scripts read."""
    (fix / "packaging").mkdir(parents=True)
    shutil.copytree(root / "packaging/macos", fix / "packaging/macos")
    shutil.copytree(root / "packaging/windows", fix / "packaging/windows",
                    ignore=shutil.ignore_patterns("msix", "store-listing",
                                                  "winget"))
    (fix / "packaging/linux").mkdir(parents=True)
    shutil.copy(root / "packaging/linux/package-zip.sh",
                fix / "packaging/linux/package-zip.sh")
    shutil.copy(root / "packaging/suite-apps.tsv",
                fix / "packaging/suite-apps.tsv")
    (fix / "crates/app").mkdir(parents=True)
    shutil.copy(root / "crates/app/Cargo.toml",
                fix / "crates/app/Cargo.toml")
    (fix / "docs").mkdir()
    for name in ("LICENSE", "README.md"):
        shutil.copy(root / name, fix / name)
    for name in ("USER_GUIDE.md", "SHELL_INTEGRATION.md"):
        shutil.copy(root / "docs" / name, fix / "docs" / name)
    shutil.copytree(root / "assets/icons", fix / "assets/icons")
    shutil.copytree(root / "brand", fix / "brand")
    # Stub binaries: distinct bytes per platform so a swapped
    # asset cannot hash-match by accident.
    bins = fix / "stub-bin"
    bins.mkdir()
    stub = bins / "crabbyfiles"
    stub.write_bytes(b"stub core binary (dry run, not a real build)\n")
    stub.chmod(0o755)
    rel = fix / "target/x86_64-pc-windows-gnu/release"
    rel.mkdir(parents=True)
    (rel / "crabbyfiles.exe").write_bytes(b"stub exe (dry run)\n")
    (rel / "crabby_shell.dll").write_bytes(b"stub dll (dry run)\n")
    return stub


def main():
    parser = argparse.ArgumentParser(
        description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("--root", default=None,
                        help="checkout root (default: script's repo)")
    parser.add_argument("--with-setup", action="store_true",
                        help="also stub the conditional setup.exe asset")
    parser.add_argument("--keep", action="store_true",
                        help="keep the temp fixture tree (prints path)")
    args = parser.parse_args()

    root = Path(args.root).resolve() if args.root else \
        Path(__file__).resolve().parents[2]
    notes = read_bounded(root / NOTES_REL)
    if notes is None:
        return fail(f"cannot read {NOTES_REL} under {root}")
    cargo = read_bounded(root / "crates/app/Cargo.toml")
    if cargo is None:
        return fail("cannot read crates/app/Cargo.toml")
    version_match = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M)
    if not version_match:
        return fail("no version in crates/app/Cargo.toml")
    version = version_match.group(1)

    want, error = expected_assets(notes, version, args.with_setup)
    if error:
        return fail(error)
    windows_zip = f"crabbyfiles-{version}-windows-x64.zip"
    if windows_zip not in want:
        return fail(f"draft notes do not promise {windows_zip} "
                    f"(version {version} from Cargo.toml)")

    tmp = Path(tempfile.mkdtemp(prefix="crabby-release-dry-run-"))
    try:
        fix = tmp / "tree"
        fix.mkdir()
        stub = build_fixture(root, fix)
        dist = fix / "dist"

        steps = [
            (["sh", str(fix / "packaging/linux/package-zip.sh"),
              str(stub), "x86_64"], None),
            (["sh", str(fix / "packaging/macos/package-zip.sh"),
              str(stub), "arm64"], None),
            (["bash", str(fix / "packaging/windows/package-zip.sh")],
             dict(os.environ, SKIP_BUILD="1")),
        ]
        printed = {}
        for argv, env in steps:
            proc = run(argv, env=env)
            if proc.returncode != 0:
                return fail(f"{Path(argv[1]).parent.name} package-zip "
                            f"rc{proc.returncode}: {proc.stderr.strip()}")
            for line in proc.stdout.splitlines():
                match = re.match(r"^([0-9a-f]{64})  (\S+)$", line.strip())
                if match:
                    printed[match.group(2)] = match.group(1)
        if args.with_setup:
            (dist / f"crabbyfiles-{version}-setup.exe").write_bytes(
                b"stub installer (dry run, unsigned)\n")

        got = sorted(p.name for p in dist.iterdir() if p.is_file())
        if got != want:
            return fail(f"dist assets {got} != draft-notes assets {want}")

        gen = str(root / "tools/signing/generate-sha256sums.py")
        proc = run([sys.executable, gen, "--dir", str(dist)])
        if proc.returncode != 0:
            return fail(f"generate-sha256sums rc{proc.returncode}: "
                        f"{proc.stderr.strip()}")
        sums_text = read_bounded(dist / "SHA256SUMS.txt")
        if sums_text is None:
            return fail("SHA256SUMS.txt not written or unreadable")
        listed = {}
        for line in sums_text.splitlines():
            match = re.match(r"^([0-9a-f]{64})  (\S+)$", line)
            if not match:
                return fail(f"malformed SHA256SUMS line: {line!r}")
            listed[match.group(2)] = match.group(1)
        if sorted(listed) != want:
            return fail(f"SHA256SUMS lists {sorted(listed)} != {want}")
        for name, digest in listed.items():
            actual = hashlib.sha256((dist / name).read_bytes()).hexdigest()
            if actual != digest:
                return fail(f"SHA256SUMS hash mismatch for {name}")
            if name in printed and printed[name] != digest:
                return fail(f"package-zip printed hash for {name} "
                            "differs from SHA256SUMS.txt")

        verify = str(root / "tools/signing/verify-release.sh")
        proc = run(["sh", verify, str(dist)])
        if proc.returncode != 0:
            return fail(f"verify-release rc{proc.returncode}: "
                        f"{proc.stdout.strip()} {proc.stderr.strip()}")
        proc = run([sys.executable, gen, "--dir", str(dist), "--check"])
        if proc.returncode != 0:
            return fail(f"generate-sha256sums --check rc{proc.returncode}: "
                        f"{proc.stderr.strip()}")

        # Tamper: one flipped byte in a copy must fail verify.
        tampered = tmp / "tampered"
        shutil.copytree(dist, tampered)
        victim = tampered / want[0]
        data = bytearray(victim.read_bytes())
        data[0] ^= 0xFF
        victim.write_bytes(bytes(data))
        proc = run(["sh", verify, str(tampered)])
        if proc.returncode == 0:
            return fail(f"verify-release accepted tampered {want[0]}")

        print(f"release-dry-run: OK ({len(want)} assets + SHA256SUMS.txt, "
              f"version {version}, stub binaries; tamper refused)")
        if args.keep:
            print(f"release-dry-run: fixture kept at {tmp}")
        return 0
    finally:
        if not args.keep:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())

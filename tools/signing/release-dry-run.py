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
import stat
import subprocess
import sys
import tempfile
import threading
import types
import zipfile
from pathlib import Path

MAX_TEXT_BYTES = 1024 * 1024
NOTES_REL = "docs/releases/v0.2.0-draft-notes.md"
# Fixture copy bounds: the copied trees are packaging scripts,
# icons, and brand assets -- far below these caps. Anything past
# them (or a symlink/non-regular entry) is not the tree the dry
# run claims to exercise.
MAX_FIXTURE_FILES = 10000
MAX_FIXTURE_BYTES = 256 * 1024 * 1024
MAX_FIXTURE_DEPTH = 64
MAX_ZIP_ENTRIES = 10000
MAX_ZIP_UNCOMPRESSED = 2 * 1024 * 1024 * 1024
MAX_STEP_OUTPUT = 256 * 1024


class _Once(argparse.Action):
    """Refuse a repeated flag instead of silently last-winning."""

    def __call__(self, parser, namespace, values, option_string=None):
        if getattr(namespace, self.dest + "_seen", False):
            parser.error(f"{option_string} given more than once")
        setattr(namespace, self.dest + "_seen", True)
        setattr(namespace, self.dest, values)


class _OnceTrue(_Once):
    def __init__(self, option_strings, dest, default=False, **kw):
        super().__init__(option_strings, dest, nargs=0, const=True,
                         default=default, **kw)

    def __call__(self, parser, namespace, values, option_string=None):
        super().__call__(parser, namespace, True, option_string)


class DryRunError(Exception):
    """A dry-run step failed; reported as FAIL, never a traceback."""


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
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            return None
        chunks, total = [], 0
        while total < MAX_TEXT_BYTES + 1:
            chunk = os.read(fd, min(65536, MAX_TEXT_BYTES + 1 - total))
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
        if total > MAX_TEXT_BYTES:
            return None
        return b"".join(chunks).decode("utf-8")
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
    """Run a step retaining only a bounded output tail.

    capture_output loaded a step's entire stdout/stderr: a
    packaging script printing gigabytes exhausted memory before
    the timeout. Hash lines / error tails live at the end.
    """
    try:
        proc = subprocess.Popen(
            argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            env=env)
    except OSError as exc:
        raise DryRunError(f"could not run {argv[0]}: {exc}") from exc
    tails = {name: bytearray() for name in ("stdout", "stderr")}

    def drain(name, stream):
        try:
            while True:
                chunk = stream.read(65536)
                if not chunk:
                    break
                tail = tails[name]
                tail.extend(chunk)
                if len(tail) > MAX_STEP_OUTPUT:
                    del tail[:len(tail) - MAX_STEP_OUTPUT]
        except (OSError, ValueError):
            pass

    readers = [threading.Thread(
        target=drain, args=(name, getattr(proc, name)), daemon=True)
        for name in tails]
    for reader in readers:
        reader.start()
    try:
        proc.wait(timeout=120)
    except subprocess.TimeoutExpired as exc:
        proc.kill()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            pass
        raise DryRunError(
            f"{Path(argv[1] if len(argv) > 1 else argv[0]).name} "
            f"timed out after {exc.timeout}s") from exc
    for reader in readers:
        reader.join(timeout=10)
    return types.SimpleNamespace(
        returncode=proc.returncode,
        stdout=bytes(tails["stdout"]).decode("utf-8", "replace"),
        stderr=bytes(tails["stderr"]).decode("utf-8", "replace"))


def sha256_of(path):
    """Streamed hash of exactly the bytes present at open.

    Regular-file-only (a fifo swapped into dist/ must not hang
    the open) and growth past the fstat size refuses.
    """
    digest = hashlib.sha256()
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0)
                 | getattr(os, "O_NOFOLLOW", 0))
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise DryRunError(f"{path} is not a regular file")
        remaining = os.fstat(fd).st_size
        while remaining:
            chunk = os.read(fd, min(1024 * 1024, remaining))
            if not chunk:
                raise DryRunError(f"{path} shrank while hashing")
            digest.update(chunk)
            remaining -= len(chunk)
        if os.read(fd, 1):
            raise DryRunError(f"{path} grew while hashing")
    finally:
        os.close(fd)
    return digest.hexdigest()


class _CopyBudget:
    def __init__(self):
        self.files = 0
        self.bytes = 0

    def charge(self, path, size):
        self.files += 1
        self.bytes += size
        if self.files > MAX_FIXTURE_FILES or \
                self.bytes > MAX_FIXTURE_BYTES:
            raise DryRunError(
                f"fixture copy exceeds bounds at {path} "
                f"({self.files} files, {self.bytes} bytes)")


def copy_file_checked(src, dst, budget):
    """Copy one regular, non-symlink file or raise DryRunError.

    Opened O_NOFOLLOW and streamed exactly fstat-size bytes:
    copyfile followed a symlink swapped in after the lstat and
    copied however much the target grew, past the budget.
    """
    try:
        fd = os.open(src, os.O_RDONLY
                     | getattr(os, "O_NONBLOCK", 0)
                     | getattr(os, "O_NOFOLLOW", 0))
    except OSError as exc:
        raise DryRunError(
            f"fixture source {src} is not a regular file "
            f"(symlink/non-regular entries are refused, so the "
            f"fixture cannot escape the checkout): {exc}") from exc
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            raise DryRunError(
                f"fixture source {src} is not a regular file "
                "(symlink/non-regular entries are refused, so the "
                "fixture cannot escape the checkout)")
        budget.charge(src, info.st_size)
        remaining = info.st_size
        with open(dst, "wb") as out:
            while remaining:
                chunk = os.read(fd, min(65536, remaining))
                if not chunk:
                    raise DryRunError(
                        f"fixture source {src} shrank while copying")
                out.write(chunk)
                remaining -= len(chunk)
            if os.read(fd, 1):
                raise DryRunError(
                    f"fixture source {src} grew while copying")
        os.chmod(dst, stat.S_IMODE(info.st_mode))
    except OSError as exc:
        raise DryRunError(f"fixture copy {src}: {exc}") from exc
    finally:
        os.close(fd)


def copy_tree_checked(src, dst, budget, ignore_names=()):
    """copytree with symlink/non-regular refusal and bounds.

    Iterative with a depth cap and every entry (directories
    included) charged to the budget: recursion over a deeply
    nested tree raised RecursionError, and millions of empty
    directories were never charged at all.
    """
    if os.path.islink(src) or not os.path.isdir(src):
        raise DryRunError(f"fixture source {src} is not a real "
                          "directory")
    stack = [(Path(src), Path(dst), 0)]
    while stack:
        cur_src, cur_dst, depth = stack.pop()
        if depth > MAX_FIXTURE_DEPTH:
            raise DryRunError(
                f"fixture source {cur_src} nests deeper than "
                f"{MAX_FIXTURE_DEPTH} levels")
        cur_dst.mkdir(parents=True, exist_ok=True)
        entries = []
        with os.scandir(cur_src) as scan:
            for entry in scan:
                if depth == 0 and entry.name in ignore_names:
                    continue
                budget.charge(entry.path, 0)
                entries.append(entry)
        for entry in sorted(entries, key=lambda e: e.name):
            target = cur_dst / entry.name
            if entry.is_symlink():
                raise DryRunError(
                    f"fixture source {entry.path} is a symlink; "
                    "refusing to copy through it")
            if entry.is_dir(follow_symlinks=False):
                stack.append((Path(entry.path), target, depth + 1))
            elif entry.is_file(follow_symlinks=False):
                # copy_file_checked charges the file again for
                # its bytes; the entry charge above bounds the
                # entry count even for zero-byte files/dirs.
                copy_file_checked(Path(entry.path), target, budget)
            else:
                raise DryRunError(
                    f"fixture source {entry.path} is not a regular "
                    "file or directory")


def build_fixture(root, fix):
    """Copy the minimal tree the three zip scripts read."""
    budget = _CopyBudget()
    (fix / "packaging").mkdir(parents=True)
    copy_tree_checked(root / "packaging/macos",
                      fix / "packaging/macos", budget)
    copy_tree_checked(root / "packaging/windows",
                      fix / "packaging/windows", budget,
                      ignore_names=("msix", "store-listing", "winget"))
    (fix / "packaging/linux").mkdir(parents=True)
    copy_file_checked(root / "packaging/linux/package-zip.sh",
                      fix / "packaging/linux/package-zip.sh", budget)
    copy_file_checked(root / "packaging/suite-apps.tsv",
                      fix / "packaging/suite-apps.tsv", budget)
    (fix / "crates/app").mkdir(parents=True)
    copy_file_checked(root / "crates/app/Cargo.toml",
                      fix / "crates/app/Cargo.toml", budget)
    (fix / "docs").mkdir()
    for name in ("LICENSE", "README.md"):
        copy_file_checked(root / name, fix / name, budget)
    for name in ("USER_GUIDE.md", "SHELL_INTEGRATION.md"):
        copy_file_checked(root / "docs" / name,
                          fix / "docs" / name, budget)
    copy_tree_checked(root / "assets/icons", fix / "assets/icons",
                      budget)
    copy_tree_checked(root / "brand", fix / "brand", budget)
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


def check_zip_assets(dist, want, version):
    """Open each zip asset and assert its promised contents.

    The dry run used to hash zips it never opened: a zip missing
    LICENSE, with the binary at the wrong path, or without the
    exec bit (unusable on Linux/macOS) passed. Required entries
    per platform, LICENSE in every zip, exec bit on the
    linux/mac binary, no duplicate/absolute/escaping/symlink
    entries. Returns a problem string or None.
    """
    stage = f"crabbyfiles-{version}-windows-x64"
    required = {
        "linux": ({"crabbyfiles", "LICENSE", "README.md"},
                  "crabbyfiles"),
        "macos": ({"LICENSE", "INSTALL-MACOS.md",
                   "CrabbyFiles.app/Contents/Info.plist",
                   "CrabbyFiles.app/Contents/MacOS/crabbyfiles"},
                  "CrabbyFiles.app/Contents/MacOS/crabbyfiles"),
        "windows": ({f"{stage}/crabbyfiles.exe",
                     f"{stage}/crabby_shell.dll",
                     f"{stage}/LICENSE", f"{stage}/README.md",
                     f"{stage}/docs/USER_GUIDE.md",
                     f"{stage}/docs/SHELL_INTEGRATION.md"}, None),
    }
    for name in want:
        if not name.endswith(".zip"):
            continue
        platform = next((k for k in required if k in name), None)
        if platform is None:
            return f"zip asset {name} has no content assertions"
        want_entries, exec_entry = required[platform]
        try:
            with zipfile.ZipFile(dist / name) as archive:
                infos = archive.infolist()
        except (OSError, zipfile.BadZipFile) as exc:
            return f"{name} is not a readable zip: {exc}"
        if len(infos) > MAX_ZIP_ENTRIES:
            return (f"{name} contains {len(infos)} entries "
                    f"(cap {MAX_ZIP_ENTRIES})")
        if sum(i.file_size for i in infos) > MAX_ZIP_UNCOMPRESSED:
            return f"{name} uncompressed size exceeds the cap"
        names = [i.filename for i in infos]
        if len(names) != len(set(names)) or \
                len({n.casefold() for n in names}) != len(names):
            return (f"{name} contains duplicate entries "
                    "(case-folded duplicates collide on "
                    "case-insensitive filesystems)")
        for info in infos:
            entry = info.filename
            # Backslash/drive forms escape on Windows extractors
            # even though they are plain names on POSIX:
            # '..\..\evil.exe' and 'C:\evil' must refuse here.
            if entry.startswith(("/", "\\")) or \
                    ".." in entry.replace("\\", "/").split("/") or \
                    "\\" in entry or \
                    re.match(r"^[A-Za-z]:", entry) or \
                    any(ord(c) < 0x20 or ord(c) == 0x7F
                        for c in entry):
                return f"{name} contains escaping entry {entry!r}"
            unix_mode = info.external_attr >> 16
            if stat.S_ISLNK(unix_mode):
                return f"{name} contains symlink entry {entry!r}"
        missing = sorted(want_entries - set(names))
        if missing:
            return f"{name} is missing entries {missing}"
        by_name = {i.filename: i for i in infos}
        for entry in want_entries:
            if by_name[entry].file_size == 0:
                return f"{name} entry {entry} is zero bytes"
        if exec_entry:
            mode = by_name[exec_entry].external_attr >> 16
            if not mode & 0o111:
                return (f"{name} entry {exec_entry} has no exec "
                        f"bit (mode {mode:o}); it would not run "
                        "after unzip")
    return None


def main():
    parser = argparse.ArgumentParser(
        description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("--root", action=_Once, default=None,
                        help="checkout root (default: script's repo)")
    parser.add_argument("--with-setup", action=_OnceTrue,
                        help="also stub the conditional setup.exe asset")
    parser.add_argument("--keep", action=_OnceTrue,
                        help="keep the temp fixture tree (prints path)")
    args = parser.parse_args()
    if args.root == "":
        return fail("--root must not be empty")
    root = Path(args.root).resolve() if args.root is not None else \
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
    # The version becomes a path component (setup.exe stub,
    # asset names): a Cargo version carrying '/' or '..' must
    # refuse, never traverse out of the fixture tree.
    if not re.fullmatch(
            r"\d+\.\d+\.\d+(?:\.\d+)?"
            r"(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?", version):
        return fail(f"crates/app version {version!r} is not a "
                    "plain release version")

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

        # Stub binaries are text, so the packaging arch gates
        # (ELF/Mach-O/PE) need their explicit dry-run escape;
        # without it the packagers rightly refuse.
        stub_env = dict(os.environ, CRABBY_ALLOW_STUB_BINARIES="1")
        steps = [
            (["sh", str(fix / "packaging/linux/package-zip.sh"),
              str(stub), "x86_64"], stub_env),
            (["sh", str(fix / "packaging/macos/package-zip.sh"),
              str(stub), "arm64"], stub_env),
            (["bash", str(fix / "packaging/windows/package-zip.sh")],
             dict(stub_env, SKIP_BUILD="1")),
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
        problem = check_zip_assets(dist, want, version)
        if problem:
            return fail(problem)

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
            actual = sha256_of(dist / name)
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
        copy_tree_checked(dist, tampered, _CopyBudget())
        victim = tampered / want[0]
        if victim.stat().st_size == 0:
            return fail(f"tamper victim {want[0]} is zero bytes")
        with open(victim, "r+b") as handle:
            first = handle.read(1)
            handle.seek(0)
            handle.write(bytes([first[0] ^ 0xFF]))
        proc = run(["sh", verify, str(tampered)])
        if proc.returncode == 0:
            return fail(f"verify-release accepted tampered {want[0]}")

        print(f"release-dry-run: OK ({len(want)} assets + SHA256SUMS.txt, "
              f"version {version}, stub binaries; tamper refused)")
        return 0
    except DryRunError as exc:
        return fail(str(exc))
    except OSError as exc:
        return fail(f"filesystem error: {exc}")
    finally:
        # --keep prints the fixture path on failure too: that is
        # exactly when someone needs to inspect it.
        if args.keep:
            print(f"release-dry-run: fixture kept at {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())

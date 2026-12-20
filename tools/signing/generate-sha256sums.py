#!/usr/bin/env python3
"""Generate (or check) a release SHA256SUMS.txt deterministically.

Companion to verify-release.sh: that script verifies a release
directory against its sums file, this one produces the file from
the exact assets being published, so a release never hand-copies
hash lines from individual packaging scripts. Format is the
sha256sum format every verifier already reads, one asset per
line, sorted by name, LF endings:

    <64-hex-sha256>  <asset-name>

Usage:
    # every regular file in dist/ (the sums file itself excluded)
    generate-sha256sums.py --dir dist
    # named assets, explicit output
    generate-sha256sums.py --out dist/SHA256SUMS.txt dist/*.zip \\
        dist/crabbyfiles-0.2.0-setup.exe
    # verify instead of writing (exact set + hashes must match)
    generate-sha256sums.py --dir dist --check

Safety rails, because this file is what users verify downloads
against: refuses an empty asset set, duplicate basenames,
symlinks (hash the real published file, not a link target that
may differ), whitespace in asset names (verify-release.sh and
awk-style parsers cannot represent them), listing the sums file
in itself, and overwriting an existing sums file without
--force. The output destination is guarded like the other
packaging generators: control/doubled-slash/dot spellings, a
system-directory output, any symlinked component of the output
path, and a symlinked/non-regular existing sums file all refuse
before any directory is created or file written. Writes are
atomic (temp file in the same directory + rename). --check
additionally rejects malformed, duplicate, missing, extra, or
mismatched lines.

A matching SHA256SUMS.txt proves a download is the file that was
published; it is not code signing and does not make an unsigned
installer signed. Stdlib only, no network/telemetry.
"""
import argparse
import hashlib
import os
import pathlib
import re
import stat
import sys
import tempfile

# Asset names are a closed charset: shell-glob characters
# (* ? [ ]) in a listed name act as patterns in
# verify-release.sh's duplicate/unlisted scans and can hide a
# stray asset behind a wildcard entry.
NAME_RE = re.compile(r"^[A-Za-z0-9._][A-Za-z0-9._+-]*$")
LINE_RE = re.compile(r"^([0-9a-f]{64})  ([A-Za-z0-9._][A-Za-z0-9._+-]*)$")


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


MAX_SUMS_BYTES = 1024 * 1024
# Parity with verify-release.sh's entry cap: a release lists
# dozens of assets; an unbounded directory listing would load
# every name (and hash every file) before refusing anything.
MAX_ASSETS = 1024


def open_regular(path, nofollow=False):
    """Open path read-only, refusing anything but a regular file.

    O_NONBLOCK + fstat closes the stat-then-open window: a fifo
    swapped in after collect()'s is_file() check refuses here
    instead of blocking the open forever. Raises OSError, or
    ValueError for a non-regular file.
    """
    flags = os.O_RDONLY | getattr(os, "O_NONBLOCK", 0)
    if nofollow:
        flags |= getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags)
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError(f"{path} is not a regular file")
    except BaseException:
        os.close(fd)
        raise
    return os.fdopen(fd, "rb")


def read_bounded_text(path, cap=MAX_SUMS_BYTES, nofollow=False):
    """UTF-8 text of a regular file, at most cap bytes.

    Oversize is proven by reading cap+1 bytes rather than trusting
    metadata. Raises OSError/ValueError (incl. non-UTF-8).
    """
    with open_regular(path, nofollow=nofollow) as fh:
        data = fh.read(cap + 1)
    if len(data) > cap:
        raise ValueError(f"{path} is larger than {cap} bytes")
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise ValueError(f"{path} is not valid UTF-8: {exc}") from exc


def digest(path):
    """Hash exactly the bytes present at open.

    A file that grows while hashing (a swapped-in log, a writer
    still appending) would otherwise hash an unbounded,
    never-published byte stream; growth past the fstat size
    refuses instead.
    """
    h = hashlib.sha256()
    with open_regular(path) as fh:
        size = os.fstat(fh.fileno()).st_size
        remaining = size
        while remaining:
            chunk = fh.read(min(1024 * 1024, remaining))
            if not chunk:
                raise ValueError(f"{path} shrank while hashing")
            h.update(chunk)
            remaining -= len(chunk)
        if fh.read(1):
            raise ValueError(f"{path} grew while hashing; "
                             "refusing to hash a moving target")
    return h.hexdigest()


def collect(inputs, directory, out_path):
    """[(name, path)] sorted by name, or raises ValueError.

    --dir mode accounts for *every* entry in the directory
    (dotfiles included): a fifo/socket/subdirectory/symlink is
    named and refused, never silently skipped -- a sums file
    that ignores an entry in the release dir would verify a
    different set than the one being published. The sums file
    itself is the one exclusion. Zero-byte assets, control
    characters in names, and case-folded duplicate names (which
    collide on case-insensitive filesystems) also refuse.
    """
    assets = {}
    folded = {}
    candidates = []
    if directory is not None:
        if directory.is_symlink():
            raise ValueError(f"--dir {directory} is a symlink; "
                             "hash the real release directory")
        if not directory.is_dir():
            raise ValueError(f"--dir {directory} is not a directory")
        entries = []
        for entry in directory.iterdir():
            entries.append(entry)
            if len(entries) > MAX_ASSETS + 1:
                raise ValueError(
                    f"--dir {directory} has more than {MAX_ASSETS} "
                    "entries; refusing an unbounded release set")
        candidates += sorted(entries, key=lambda p: p.name)
    candidates += list(inputs)
    if len(candidates) > MAX_ASSETS + 1:
        raise ValueError(
            f"more than {MAX_ASSETS} assets; refusing an "
            "unbounded release set")
    try:
        out_resolved = out_path.resolve() if out_path else None
    except RuntimeError as exc:
        # Path.resolve() raises RuntimeError (not OSError) on a
        # symlink loop; that must be a listed refusal, never a
        # traceback.
        raise ValueError(f"cannot resolve sums path {out_path}: "
                         f"{exc}") from exc
    for path in candidates:
        try:
            resolved = path.resolve()
        except RuntimeError as exc:
            raise ValueError(
                f"{path} cannot be resolved (symlink loop?)") from exc
        if out_resolved is not None and resolved == out_resolved:
            if directory is not None and not inputs:
                continue  # the sums file inside --dir excludes itself
            raise ValueError(f"{path} is the output sums file; "
                             f"it cannot list itself")
        if path.is_symlink():
            raise ValueError(f"{path} is a symlink; hash the real "
                             f"published file instead")
        try:
            mode = os.lstat(path).st_mode
        except OSError:
            raise ValueError(f"{path} does not exist or is not a file")
        if not stat.S_ISREG(mode):
            kind = ("directory" if stat.S_ISDIR(mode) else
                    "fifo" if stat.S_ISFIFO(mode) else
                    "socket" if stat.S_ISSOCK(mode) else
                    "non-regular file")
            raise ValueError(
                f"{path} is a {kind}, not a regular file; "
                "refusing to silently skip it in the release set")
        if os.lstat(path).st_size == 0:
            raise ValueError(f"{path} is zero bytes; a release "
                             "asset cannot be empty")
        name = path.name
        if any(ch.isspace() for ch in name) or "\\" in name:
            raise ValueError(f"asset name {name!r} contains "
                             f"whitespace/backslash, which "
                             f"SHA256SUMS parsers cannot represent")
        if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in name):
            raise ValueError(f"asset name {name!r} contains "
                             "control characters")
        if not NAME_RE.match(name):
            raise ValueError(
                f"asset name {name!r} is outside the release "
                f"charset [A-Za-z0-9._+-] (glob/option-shaped "
                f"names can hide assets from verifiers)")
        if name.casefold() in folded:
            raise ValueError(
                f"duplicate asset name {name!r} "
                f"({folded[name.casefold()]} and {path}); names "
                "must differ by more than case")
        folded[name.casefold()] = path
        assets[name] = path
    if not assets:
        raise ValueError("no assets to hash (empty set would "
                         "publish a sums file that verifies nothing)")
    return sorted(assets.items())


def render(assets):
    return "".join(f"{digest(path)}  {name}\n"
                   for name, path in assets)


def check(out_path, assets):
    """Problems list comparing out_path against the asset set."""
    if not os.path.lexists(out_path):
        return [f"{out_path} does not exist (--check)"]
    if os.path.islink(out_path):
        return [f"{out_path} is a symlink; --check verifies the "
                "sums file inside the release set, not a link "
                "target outside it"]
    expected = {name: digest(path) for name, path in assets}
    problems, seen = [], {}
    try:
        text = read_bounded_text(out_path, nofollow=True)
    except (OSError, ValueError) as exc:
        return [f"cannot read sums file: {exc}"]
    for lineno, line in enumerate(text.splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        m = LINE_RE.match(line)
        if not m:
            problems.append(f"{out_path}:{lineno}: malformed line "
                            f"{line!r} (want '<sha256>  <name>')")
            continue
        seen_hash, name = m.groups()
        if name in seen:
            problems.append(f"{out_path}:{lineno}: duplicate "
                            f"entry for {name}")
        seen[name] = seen_hash
    for name in sorted(set(expected) - set(seen)):
        problems.append(f"{name}: asset present but not listed")
    for name in sorted(set(seen) - set(expected)):
        problems.append(f"{name}: listed but asset not present")
    for name in sorted(set(seen) & set(expected)):
        if seen[name] != expected[name]:
            problems.append(f"{name}: hash mismatch (listed "
                            f"{seen[name]}, actual {expected[name]})")
    return problems


SYSTEM_OUT_PREFIXES = (
    "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot",
    "/proc", "/sys", "/dev", "/root", "/opt", "/System", "/Library",
    "/private/etc",
)


def check_out_destination(raw_out, out_path):
    """Refuse an output sums file that would be written through a
    symlink or into a system directory. Returns a problem string
    or None.

    The parent directory is created with mkdir(parents=True) and
    the sums file written into it, so a symlinked component of
    the output path (or a system-path --out) would create
    directories and write the file in the link target / system
    tree. Checked before any directory is created or file
    written; --check is read-only and not guarded.
    """
    if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in raw_out):
        return f"--out {raw_out!r} contains control characters"
    parts = raw_out.split("/")
    if "" in parts[1:-1] or "." in parts or ".." in parts:
        return (
            f"--out {raw_out!r} has doubled-slash or dot "
            "components; spell the output file plainly"
        )
    absolute = (out_path if out_path.is_absolute()
                else pathlib.Path.cwd() / out_path)
    spelled_parent = str(absolute.parent)
    if spelled_parent in ("/", "/home", "/var") or any(
        spelled_parent == prefix
        or spelled_parent.startswith(prefix + "/")
        for prefix in SYSTEM_OUT_PREFIXES
    ):
        return f"--out {raw_out!r} is inside a system directory"
    # Walk every existing component of the destination directory.
    current = pathlib.Path(absolute.anchor)
    for part in absolute.parent.parts[1:]:
        current = current / part
        try:
            mode = os.lstat(current).st_mode
        except FileNotFoundError:
            break
        except OSError as exc:
            return (f"cannot stat output path component "
                    f"{current}: {exc}")
        if stat.S_ISLNK(mode):
            # macOS ships /tmp and /var as links into /private;
            # those two, pointing at their canonical targets, are
            # the OS itself, not a planted redirect.
            if str(current) in ("/tmp", "/var") and os.readlink(
                current
            ) in ("private/tmp", "private/var", "/private/tmp",
                  "/private/var"):
                continue
            return (
                f"output path component {current} is a symlink; "
                "refusing to write the sums file through it"
            )
        if not stat.S_ISDIR(mode):
            return (f"output path component {current} is not a "
                    "directory")
    try:
        mode = os.lstat(absolute).st_mode
    except FileNotFoundError:
        return None
    except OSError as exc:
        return f"cannot stat sums file destination {absolute}: {exc}"
    if stat.S_ISLNK(mode) or not stat.S_ISREG(mode):
        return (
            f"sums file destination {absolute} exists and is not "
            "a regular file; refusing to write through it"
        )
    return None


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
                                     allow_abbrev=False)
    parser.add_argument("inputs", nargs="*", type=pathlib.Path,
                        help="asset files to hash")
    parser.add_argument("--dir", action=_Once, type=str,
                        default=None,
                        help="hash every regular file in this "
                             "directory (non-recursive)")
    parser.add_argument("--out", action=_Once, type=str,
                        default=None,
                        help="sums file to write/check (default: "
                             "<dir>/SHA256SUMS.txt, else "
                             "./SHA256SUMS.txt)")
    parser.add_argument("--check", action=_OnceTrue,
                        help="verify --out against the assets "
                             "instead of writing it")
    parser.add_argument("--force", action=_OnceTrue,
                        help="overwrite an existing sums file")
    args = parser.parse_args(argv)
    # An explicit empty --dir/--out must refuse, never fall
    # through to the cwd/default sums file (Path("") is ".",
    # which hashed and wrote into the current directory).
    if args.dir == "" or args.out == "":
        print("generate-sha256sums: --dir/--out must not be empty",
              file=sys.stderr)
        return 2
    if args.dir is not None:
        args.dir = pathlib.Path(args.dir)
    if args.check and args.force:
        parser.error("--check and --force conflict "
                     "(check verifies, force overwrites)")
    out = (pathlib.Path(args.out) if args.out else
           (args.dir / "SHA256SUMS.txt") if args.dir
           else pathlib.Path("SHA256SUMS.txt"))
    # Spelling checks apply to an explicit --out; a derived
    # destination is checked by its absolute path so a plainly
    # spelled relative --dir (../dist) still generates.
    raw_out = args.out or str(
        out if out.is_absolute() else pathlib.Path.cwd() / out)
    try:
        assets = collect(args.inputs, args.dir, out)
    except (OSError, ValueError) as exc:
        print(f"generate-sha256sums: {exc}", file=sys.stderr)
        return 2
    if args.check:
        try:
            problems = check(out, assets)
        except (OSError, ValueError) as exc:
            print(f"generate-sha256sums: {exc}", file=sys.stderr)
            return 2
        if problems:
            for problem in problems:
                print(f"  - {problem}", file=sys.stderr)
            print(f"generate-sha256sums: --check FAILED for {out}",
                  file=sys.stderr)
            return 1
        print(f"generate-sha256sums: {out} matches "
              f"{len(assets)} asset(s)")
        return 0
    problem = check_out_destination(raw_out, out)
    if problem:
        print(f"generate-sha256sums: {problem}", file=sys.stderr)
        return 2
    if out.exists() and not args.force:
        print(f"generate-sha256sums: {out} exists; pass --force "
              f"to regenerate it from the current assets",
              file=sys.stderr)
        return 2
    try:
        text = render(assets)
    except (OSError, ValueError) as exc:
        print(f"generate-sha256sums: {exc}", file=sys.stderr)
        return 2
    try:
        out.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=out.parent,
                                   prefix=".SHA256SUMS-")
    except OSError as exc:
        print(f"generate-sha256sums: cannot create sums file "
              f"in {out.parent}: {exc}", file=sys.stderr)
        return 2
    try:
        with os.fdopen(fd, "w", newline="\n") as fh:
            fh.write(text)
        # mkstemp makes 0600; a published sums file is 0644.
        os.chmod(tmp, 0o644)
        os.replace(tmp, out)
    except OSError as exc:
        pathlib.Path(tmp).unlink(missing_ok=True)
        print(f"generate-sha256sums: cannot write {out}: {exc}",
              file=sys.stderr)
        return 2
    except BaseException:
        pathlib.Path(tmp).unlink(missing_ok=True)
        raise
    print(text, end="")
    print(f"generate-sha256sums: wrote {len(assets)} line(s) to {out}",
          file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())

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
--force. Writes are atomic (temp file in the same directory +
rename). --check additionally rejects malformed, duplicate,
missing, extra, or mismatched lines.

A matching SHA256SUMS.txt proves a download is the file that was
published; it is not code signing and does not make an unsigned
installer signed. Stdlib only, no network/telemetry.
"""
import argparse
import hashlib
import os
import pathlib
import re
import sys
import tempfile

LINE_RE = re.compile(r"^([0-9a-f]{64})  ([^ \t]+)$")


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


def digest(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def collect(inputs, directory, out_path):
    """[(name, path)] sorted by name, or raises ValueError."""
    assets = {}
    candidates = []
    if directory is not None:
        if not directory.is_dir():
            raise ValueError(f"--dir {directory} is not a directory")
        candidates += [p for p in sorted(directory.iterdir())
                       if p.is_file() or p.is_symlink()]
    candidates += list(inputs)
    out_resolved = out_path.resolve() if out_path else None
    for path in candidates:
        if out_resolved is not None and path.resolve() == out_resolved:
            if directory is not None and not inputs:
                continue  # the sums file inside --dir excludes itself
            raise ValueError(f"{path} is the output sums file; "
                             f"it cannot list itself")
        if path.is_symlink():
            raise ValueError(f"{path} is a symlink; hash the real "
                             f"published file instead")
        if not path.is_file():
            raise ValueError(f"{path} does not exist or is not a file")
        name = path.name
        if any(ch.isspace() for ch in name) or "\\" in name:
            raise ValueError(f"asset name {name!r} contains "
                             f"whitespace/backslash, which "
                             f"SHA256SUMS parsers cannot represent")
        if name in assets:
            raise ValueError(f"duplicate asset name {name!r} "
                             f"({assets[name]} and {path})")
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
    if not out_path.is_file():
        return [f"{out_path} does not exist (--check)"]
    expected = {name: digest(path) for name, path in assets}
    problems, seen = [], {}
    for lineno, line in enumerate(
            out_path.read_text().splitlines(), 1):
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


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
                                     allow_abbrev=False)
    parser.add_argument("inputs", nargs="*", type=pathlib.Path,
                        help="asset files to hash")
    parser.add_argument("--dir", action=_Once, type=pathlib.Path,
                        default=None,
                        help="hash every regular file in this "
                             "directory (non-recursive)")
    parser.add_argument("--out", action=_Once, type=pathlib.Path,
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
    if args.check and args.force:
        parser.error("--check and --force conflict "
                     "(check verifies, force overwrites)")
    out = args.out or ((args.dir / "SHA256SUMS.txt") if args.dir
                       else pathlib.Path("SHA256SUMS.txt"))
    try:
        assets = collect(args.inputs, args.dir, out)
    except ValueError as exc:
        print(f"generate-sha256sums: {exc}", file=sys.stderr)
        return 2
    if args.check:
        problems = check(out, assets)
        if problems:
            for problem in problems:
                print(f"  - {problem}", file=sys.stderr)
            print(f"generate-sha256sums: --check FAILED for {out}",
                  file=sys.stderr)
            return 1
        print(f"generate-sha256sums: {out} matches "
              f"{len(assets)} asset(s)")
        return 0
    if out.exists() and not args.force:
        print(f"generate-sha256sums: {out} exists; pass --force "
              f"to regenerate it from the current assets",
              file=sys.stderr)
        return 2
    text = render(assets)
    out.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=out.parent, prefix=".SHA256SUMS-")
    try:
        with os.fdopen(fd, "w", newline="\n") as fh:
            fh.write(text)
        os.replace(tmp, out)
    except BaseException:
        pathlib.Path(tmp).unlink(missing_ok=True)
        raise
    print(text, end="")
    print(f"generate-sha256sums: wrote {len(assets)} line(s) to {out}",
          file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())

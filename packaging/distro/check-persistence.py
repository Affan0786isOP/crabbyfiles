#!/usr/bin/env python3
"""Read-only checker for a proposed live-boot persistence.conf.

Enforces packaging/distro/PERSISTENCE.md: home-only union by
default, no full-root overlay, no bind mounts, no paths outside
the live user's home. This never writes anything and never
touches a disk; the (future, destructive) setup tool must pass
this check on the conf it is about to write.

Usage: check-persistence.py [--full-union] [persistence.conf]
With no argument, checks the design's shipped template line.
--full-union checks the explicit full-union scope instead
(exactly '/ union'); each scope rejects the other's conf and
mixed/multi-entry confs. Exit 1 with one line per problem.
"""
import os
import re
import stat
import sys

TEMPLATE = "/home/crabby union\n"
FULL_UNION_TEMPLATE = "/ union\n"


def check(text, full_union=False):
    allowed = "/" if full_union else "/home/crabby"
    problems = []
    # Byte lengths + full Cc control range, matching the Rust
    # twin (is_control covers DEL/C1; len() there is bytes).
    if len(text.encode()) > 4096:
        return ["conf is oversized (>4096 bytes)"]
    # ASCII whitespace only: live-boot splits on space/tab, so a
    # NBSP/Unicode-space "separator" the checker accepted would
    # be one malformed field to the consumer (false-ready).
    # Bidi/zero-width/line-separator spoofing chars refuse too.
    if any((ord(c) < 32 or 127 <= ord(c) <= 159) and c not in "\n\t\r"
           or ord(c) in (0x2028, 0x2029, 0xfeff)
           or 0x200b <= ord(c) <= 0x200f
           or 0x202a <= ord(c) <= 0x202e
           or 0x2066 <= ord(c) <= 0x2069
           or (c.isspace() and c not in " \t\r\n") for c in text):
        return ["conf contains control or non-ASCII whitespace characters"]
    entries = []
    for lineno, raw in enumerate(text.split("\n"), 1):
        if len(raw.encode()) > 256:
            problems.append(f"line {lineno}: oversized line")
            continue
        line = raw.strip(" \t\r")
        if not line or line.startswith("#"):
            continue
        parts = re.split(r"[ \t]+", line)
        if len(parts) != 2:
            problems.append(
                f"line {lineno}: expected '<path> <option>', got {raw!r}")
            continue
        path, option = parts
        entries.append((path, option))
        if option != "union":
            problems.append(
                f"line {lineno}: option {option!r} not allowed "
                "(bind mounts are out of scope; union only)")
        if path != allowed:
            if not full_union and path == "/":
                problems.append(
                    f"line {lineno}: full-root overlay '/ union' is not "
                    "the default design (see PERSISTENCE.md)")
            elif full_union:
                problems.append(
                    f"line {lineno}: full-union conf must be exactly "
                    f"'/ union', got {path!r}")
            else:
                problems.append(
                    f"line {lineno}: path {path!r} outside the live "
                    "user's home is not allowed by default")
        if ".." in path.split("/"):
            problems.append(f"line {lineno}: path {path!r} contains '..'")
    if not entries:
        problems.append("no persistence entries (empty conf persists nothing)")
    if len(entries) > 1:
        problems.append(
            "multiple persistence entries (exactly one scope entry allowed)")
    paths = [p for p, _ in entries]
    if len(paths) != len(set(paths)):
        problems.append("duplicate persistence paths")
    return problems


def main():
    args = sys.argv[1:]
    full_union = False
    paths = []
    for arg in args:
        if arg == "--full-union":
            if full_union:
                print("repeated --full-union", file=sys.stderr)
                return 2
            full_union = True
        elif arg.startswith("-"):
            print(f"unknown argument {arg!r}", file=sys.stderr)
            return 2
        else:
            paths.append(arg)
    if len(paths) > 1:
        print(__doc__)
        return 2
    if paths:
        source = paths[0]
        # Bounded, non-regular-refusing read: O_NONBLOCK + fstat
        # so a fifo conf refuses instead of hanging the checker
        # on open; symlinks refuse too (the conf checked must be
        # the conf spelled). One byte past the limit proves
        # oversize without loading an unbounded file.
        if os.path.islink(source):
            print(f"FAIL: refusing symlinked conf: {source}")
            return 1
        try:
            fd = os.open(source, os.O_RDONLY
                         | getattr(os, "O_NONBLOCK", 0)
                         | getattr(os, "O_NOFOLLOW", 0))
            try:
                if not stat.S_ISREG(os.fstat(fd).st_mode):
                    print(f"FAIL: refusing non-regular conf: {source}")
                    return 1
                chunks, total = [], 0
                while total < 4097:
                    chunk = os.read(fd, 4097 - total)
                    if not chunk:
                        break
                    chunks.append(chunk)
                    total += len(chunk)
                data = b"".join(chunks)
            finally:
                os.close(fd)
        except OSError as error:
            print(f"FAIL: cannot read {source}: {error.strerror or error}")
            return 1
        if len(data) > 4096:
            print("FAIL: conf is oversized (>4096 bytes)")
            return 1
        try:
            text = data.decode("utf-8")
        except UnicodeDecodeError:
            print("FAIL: conf is not valid UTF-8")
            return 1
    else:
        text = FULL_UNION_TEMPLATE if full_union else TEMPLATE
        source = "design template"
    problems = check(text, full_union=full_union)
    for problem in problems:
        print(f"FAIL: {problem}")
    if problems:
        return 1
    scope = "full union (explicit)" if full_union else "home-only union"
    print(f"persistence.conf OK ({source}): {scope}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

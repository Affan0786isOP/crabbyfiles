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
import pathlib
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
    if any((ord(c) < 32 or 127 <= ord(c) <= 159) and c not in "\n\t\r" for c in text):
        return ["conf contains control characters"]
    entries = []
    for lineno, raw in enumerate(text.splitlines(), 1):
        if len(raw.encode()) > 256:
            problems.append(f"line {lineno}: oversized line")
            continue
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split()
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
    full_union = "--full-union" in args
    args = [a for a in args if a != "--full-union"]
    if len(args) > 1:
        print(__doc__)
        return 2
    if args:
        text = pathlib.Path(args[0]).read_text()
        source = args[0]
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

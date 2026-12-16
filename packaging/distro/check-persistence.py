#!/usr/bin/env python3
"""Read-only checker for a proposed live-boot persistence.conf.

Enforces packaging/distro/PERSISTENCE.md: home-only union by
default, no full-root overlay, no bind mounts, no paths outside
the live user's home. This never writes anything and never
touches a disk; the (future, destructive) setup tool must pass
this check on the conf it is about to write.

Usage: check-persistence.py [persistence.conf]
With no argument, checks the design's shipped template line.
Exit 1 with one line per problem.
"""
import pathlib
import sys

ALLOWED = {"/home/crabby"}
TEMPLATE = "/home/crabby union\n"


def check(text):
    problems = []
    entries = []
    for lineno, raw in enumerate(text.splitlines(), 1):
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
        if path == "/":
            problems.append(
                f"line {lineno}: full-root overlay '/ union' is not "
                "the default design (see PERSISTENCE.md)")
        elif path not in ALLOWED:
            problems.append(
                f"line {lineno}: path {path!r} outside the live "
                "user's home is not allowed by default")
        if ".." in path.split("/"):
            problems.append(f"line {lineno}: path {path!r} contains '..'")
    if not entries:
        problems.append("no persistence entries (empty conf persists nothing)")
    paths = [p for p, _ in entries]
    if len(paths) != len(set(paths)):
        problems.append("duplicate persistence paths")
    return problems


def main():
    if len(sys.argv) > 2:
        print(__doc__)
        return 2
    if len(sys.argv) == 2:
        text = pathlib.Path(sys.argv[1]).read_text()
        source = sys.argv[1]
    else:
        text = TEMPLATE
        source = "design template"
    problems = check(text)
    for problem in problems:
        print(f"FAIL: {problem}")
    if problems:
        return 1
    print(f"persistence.conf OK ({source}): home-only union")
    return 0


if __name__ == "__main__":
    sys.exit(main())

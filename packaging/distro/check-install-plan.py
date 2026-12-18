#!/usr/bin/env python3
"""Read-only checker for QEMU install-harness plan fixtures.

A plan describes a *virtual* disk only. It must never name a real
device: any target/device key, absolute path, or shell-shaped value
is refused. Strict key set, strict value shapes; layout partitions
must include efi+root, fit the disk, and leave a sane home rest.
Exit 1 with one line per problem. No writes, ever.
"""
import pathlib
import re
import sys

ALLOWED = {"disk_size_gib", "layout", "root_fs", "encryption",
           "hostname", "username", "token"}
REQUIRED = ALLOWED
NAME = re.compile(r"^[a-z][a-z0-9-]{0,31}$")
# Strict decimal only: int() alone accepts "+16", "1_6", and
# non-ASCII digits, none of which a plan file may smuggle past.
# Digit length is capped too: a several-thousand-digit value
# would otherwise trip Python's int-string conversion limit
# with an uncaught ValueError instead of a listed problem.
DECIMAL = re.compile(r"^(0|[1-9][0-9]{0,9})$")
MAX_PLAN_BYTES = 65536
TOKEN = re.compile(r"^[A-Za-z0-9][A-Za-z0-9-]{2,63}$")


def check(path):
    problems = []
    values = {}
    try:
        # Bounded read: MAX+1 bytes prove oversize without
        # loading a multi-GB plan into memory first.
        with path.open("rb") as fh:
            raw_bytes = fh.read(MAX_PLAN_BYTES + 1)
    except OSError as exc:
        return [f"{path}: unreadable: {exc.strerror or exc}"]
    if len(raw_bytes) > MAX_PLAN_BYTES:
        return [f"{path}: oversized plan (>{MAX_PLAN_BYTES} bytes)"]
    try:
        text = raw_bytes.decode("utf-8")
    except UnicodeDecodeError:
        return [f"{path}: not valid UTF-8"]
    if any((ord(c) < 32 or 127 <= ord(c) <= 159)
           and c not in "\n\t\r" for c in text):
        return [f"{path}: contains control characters"]
    for lineno, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if "=" not in line:
            problems.append(f"{path}:{lineno}: not key=value: {line!r}")
            continue
        key, value = (part.strip() for part in line.split("=", 1))
        if key not in ALLOWED:
            problems.append(f"{path}:{lineno}: unknown key {key!r} "
                            "(plans name no target/device/shell)")
            continue
        if key in values:
            problems.append(f"{path}:{lineno}: duplicate key {key!r}")
            continue
        if value.startswith("/") or "/dev/" in value or \
                any(c in value for c in ";|&$`\\\"'"):
            problems.append(f"{path}:{lineno}: {key} looks like a path "
                            f"or shell fragment: {value!r}")
        values[key] = value
    for key in sorted(REQUIRED - values.keys()):
        problems.append(f"{path}: missing required key {key!r}")
    if problems:
        return problems

    if not DECIMAL.match(values["disk_size_gib"]):
        return [f"{path}: disk_size_gib not a strict decimal integer"]
    gib = int(values["disk_size_gib"])
    if not 8 <= gib <= 512:
        problems.append(f"{path}: disk_size_gib {gib} outside 8..512")

    parts = []
    for chunk in values["layout"].split(","):
        if ":" not in chunk:
            problems.append(f"{path}: layout chunk not name:size: {chunk!r}")
            continue
        name, size = chunk.split(":", 1)
        parts.append((name, size))
    names = [n for n, _ in parts]
    if names[:2] != ["efi", "root"] or len(names) != len(set(names)):
        problems.append(f"{path}: layout must start efi,root with unique "
                        f"names, got {names}")
    for name, _ in parts:
        if not NAME.match(name):
            problems.append(f"{path}: partition name {name!r} invalid "
                            "(lowercase slug only, no paths/spaces)")
    fixed_mib = 0
    for name, size in parts:
        if size == "rest":
            if name != names[-1]:
                problems.append(f"{path}: 'rest' only on last partition")
            continue
        if not DECIMAL.match(size):
            problems.append(f"{path}: {name} size not strict decimal "
                            "MiB or rest")
            continue
        mib = int(size)
        if mib < 1:
            problems.append(f"{path}: {name} size {mib}MiB below 1 minimum")
            continue
        fixed_mib += mib
        if name == "efi" and not 256 <= mib <= 2048:
            problems.append(f"{path}: efi {mib}MiB outside 256..2048")
        if name == "root" and mib < 8192:
            problems.append(f"{path}: root {mib}MiB below 8192 minimum")
    if fixed_mib >= gib * 1024 - 1024:
        problems.append(f"{path}: fixed layout {fixed_mib}MiB leaves "
                        f"<1GiB of {gib}GiB disk")
    if values["root_fs"] not in ("ext4", "btrfs", "xfs"):
        problems.append(f"{path}: root_fs {values['root_fs']!r} unsupported")
    if values["encryption"] not in ("none", "luks"):
        problems.append(f"{path}: encryption must be none|luks")
    for key in ("hostname", "username"):
        if not NAME.match(values[key]):
            problems.append(f"{path}: {key} {values[key]!r} invalid")
    if not TOKEN.match(values["token"]):
        problems.append(f"{path}: token must match [A-Za-z0-9-]{{3,64}}")
    return problems


def main(argv):
    if not argv:
        print("usage: check-install-plan.py <plan.conf>...", file=sys.stderr)
        return 2
    problems = []
    for arg in argv:
        path = pathlib.Path(arg)
        if not path.is_file():
            problems.append(f"{arg}: not a file")
        else:
            problems.extend(check(path))
    for problem in problems:
        print(f"FAIL: {problem}", file=sys.stderr)
    if problems:
        return 1
    print(f"install plan OK: {', '.join(argv)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

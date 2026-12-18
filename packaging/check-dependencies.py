#!/usr/bin/env python3
"""Local ADR 0002 dependency-allowlist parity check.

The named-crate allowlists live inside .github/workflows/ci.yml
(shipped tree + quarantined rustls prototype), so until now a
crate added/bumped/removed without the allowlist + audit-doc
update in the same commit surfaced only in CI. This pins, locally
and offline:

- each ci.yml ``allow = {...}`` block is set-equal to the external
  (registry-sourced) packages of its lockfile (Cargo.lock, then
  crates/tls-rustls/Cargo.lock), with no duplicate entries;
- docs/DEPENDENCY_AUDIT.md headline counts match the shipped
  lockfile (external crates, packages total, workspace crates)
  and the prototype lockfile (external crates).

Honest limit: parity only. Whether a crate *should* be allowed
(pure Rust, audited, justified) stays ADR 0002 review, and
advisory status stays with CI `cargo audit`.
"""
import re
import sys
import tomllib
from pathlib import Path

LOCKS = ("Cargo.lock", "crates/tls-rustls/Cargo.lock")


def lock_sets(root, rel):
    path = root / rel
    if not path.is_file():
        return None, [f"{rel}: missing"]
    try:
        packages = tomllib.loads(path.read_text())["package"]
    except Exception as exc:  # malformed lockfile is a problem, not a crash
        return None, [f"{rel}: unparseable ({exc})"]
    external = {(p["name"], p["version"]) for p in packages if "source" in p}
    return (len(packages), len(packages) - len(external), external), []


def allow_blocks(root):
    ci = root / ".github/workflows/ci.yml"
    if not ci.is_file():
        return [], [".github/workflows/ci.yml: missing"]
    blocks = re.findall(r"allow = \{(.*?)\n\s*\}", ci.read_text(), re.S)
    return [re.findall(r'\("([^"]+)", "([^"]+)"\)', b) for b in blocks], []


def audit_counts(root):
    doc = root / "docs/DEPENDENCY_AUDIT.md"
    if not doc.is_file():
        return None, ["docs/DEPENDENCY_AUDIT.md: missing"]
    text = doc.read_text()
    shipped = re.search(
        r"\*\*(\d+) external crates\*\* in `Cargo\.lock` "
        r"\((\d+) packages total, (\d+)\s+workspace crates\)", text)
    proto = re.search(r"Prototype lockfile: (\d+) external crates", text)
    if not shipped or not proto:
        return None, ["docs/DEPENDENCY_AUDIT.md: headline counts not found "
                      "(external/total/workspace + prototype)"]
    return (tuple(int(n) for n in shipped.groups()), int(proto.group(1))), []


def problems(root):
    out = []
    locks = []
    for rel in LOCKS:
        data, errs = lock_sets(root, rel)
        locks.append(data)
        out += errs
    blocks, errs = allow_blocks(root)
    out += errs
    if len(blocks) != len(LOCKS):
        out.append(f"ci.yml: expected {len(LOCKS)} allow blocks "
                   f"(shipped + prototype), found {len(blocks)}")
    for rel, data, block in zip(LOCKS, locks, blocks):
        if data is None:
            continue
        external = data[2]
        if len(block) != len(set(block)):
            out.append(f"ci.yml allowlist for {rel}: duplicate entries")
        for name, version in sorted(external - set(block)):
            out.append(f"{rel}: {name} {version} not in ci.yml allowlist "
                       f"(ADR 0002: name it + justify in DEPENDENCY_AUDIT.md)")
        for name, version in sorted(set(block) - external):
            out.append(f"ci.yml allowlist: stale {name} {version} "
                       f"(not in {rel})")
    counts, errs = audit_counts(root)
    out += errs
    if counts and all(locks):
        (ext, total, workspace), proto = counts
        actual = (len(locks[0][2]), locks[0][0], locks[0][1])
        if (ext, total, workspace) != actual:
            out.append(f"docs/DEPENDENCY_AUDIT.md: shipped counts "
                       f"{ext} external/{total} total/{workspace} workspace "
                       f"!= Cargo.lock {actual[0]}/{actual[1]}/{actual[2]}")
        if proto != len(locks[1][2]):
            out.append(f"docs/DEPENDENCY_AUDIT.md: prototype {proto} external "
                       f"!= crates/tls-rustls/Cargo.lock {len(locks[1][2])}")
    return out


def main(argv):
    root = Path(__file__).resolve().parent.parent
    if (argv[:1] == ["--root"] and len(argv) == 2
            and not argv[1].startswith("-")):
        root = Path(argv[1])
    elif argv:
        print("usage: check-dependencies.py [--root DIR]", file=sys.stderr)
        return 2
    found = problems(root)
    for problem in found:
        print(f"check-dependencies: {problem}")
    if found:
        return 1
    shipped, _ = lock_sets(root, LOCKS[0])
    proto, _ = lock_sets(root, LOCKS[1])
    print(f"check-dependencies: OK ({len(shipped[2])} shipped external, "
          f"{len(proto[2])} prototype external, allowlists + audit counts "
          f"in parity)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

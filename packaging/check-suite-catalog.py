#!/usr/bin/env python3
"""Check every installer agrees with packaging/suite-apps.tsv.

The Linux and macOS scripts read the TSV at install time, so they
cannot drift. The Inno Setup script cannot (ISCC has no TSV
reader), so this checker verifies that crabbyfiles.iss carries a
component, a [Files] entry and a Start Menu [Icons] entry for
every optional app, that every catalog binary is a real workspace
crate, and that no stale crabby-*.exe sneaks into the .iss.

Stdlib only. Exit 1 with one line per problem.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TSV = ROOT / "packaging" / "suite-apps.tsv"
ISS = ROOT / "packaging" / "windows" / "crabbyfiles.iss"
GROUPS = {"core", "apps", "tools", "shell"}


def main() -> int:
    problems = []
    rows = []
    for lineno, line in enumerate(TSV.read_text().splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        fields = line.split("\t")
        if fields[0] == "id":
            continue
        if len(fields) != 6:
            problems.append(f"suite-apps.tsv:{lineno}: expected 6 fields")
            continue
        rows.append(fields)
    ids = [r[0] for r in rows]
    binaries = [r[1] for r in rows]
    if len(ids) != len(set(ids)):
        problems.append("suite-apps.tsv: duplicate id")
    if len(binaries) != len(set(binaries)):
        problems.append("suite-apps.tsv: duplicate binary")
    cores = [r for r in rows if r[3] == "core"]
    if len(cores) != 1:
        problems.append(f"suite-apps.tsv: expected 1 core row, got {len(cores)}")
    for app_id, binary, _display, group, categories, _comment in rows:
        if group not in GROUPS:
            problems.append(f"{app_id}: unknown group {group!r}")
        if not categories.endswith(";"):
            problems.append(f"{app_id}: Categories must end with ';'")
        # Every catalog binary must be a workspace crate package
        # (crates/app ships the crabbyfiles binary).
        crate = ROOT / "crates" / ("app" if binary == "crabbyfiles" else binary)
        manifest = crate / "Cargo.toml"
        if not manifest.is_file():
            problems.append(f"{app_id}: no crate at {crate.relative_to(ROOT)}")
        elif f'name = "{binary}"' not in manifest.read_text():
            problems.append(f"{app_id}: {manifest} package name is not {binary!r}")

    iss = ISS.read_text()
    for app_id, binary, display, group, _cat, _comment in rows:
        if group == "core":
            continue
        # The shell layer is a single top-level component.
        component = "shell" if group == "shell" else f"{group}\\{app_id}"
        if not re.search(rf'Name:\s*"{re.escape(component)}"', iss):
            problems.append(f"crabbyfiles.iss: missing component {component}")
        if f"\\{binary}.exe" not in iss:
            problems.append(f"crabbyfiles.iss: missing [Files] entry {binary}.exe")
        if f'Components: {component}' not in iss:
            problems.append(f"crabbyfiles.iss: {binary}.exe not bound to {component}")
        if f'{{group}}\\{display}"' not in iss:
            problems.append(f"crabbyfiles.iss: missing Start Menu icon for {display}")
    known = {f"{b}.exe" for b in binaries}
    for exe in sorted(set(re.findall(r"crabby-[a-z-]+\.exe", iss)) - known):
        problems.append(f"crabbyfiles.iss: {exe} is not in suite-apps.tsv")

    if problems:
        print("suite catalog check FAILED:")
        for problem in problems:
            print(f"  - {problem}")
        return 1
    optional = len(rows) - len(cores)
    print(f"suite catalog OK: {len(cores)} core + {optional} optional apps "
          "agree across suite-apps.tsv, crates/, and crabbyfiles.iss")
    return 0


if __name__ == "__main__":
    sys.exit(main())

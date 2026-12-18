#!/usr/bin/env python3
"""One offline release gate for the RELEASE_CHECKLIST quality gates.

CI is off until the pruned plan completes, and publish day is the
wrong time to discover that a checker, the packaging fixtures, or
the publish dry run drifted. This runs every offline-verifiable
gate from docs/RELEASE_CHECKLIST.md in checklist order and prints
one structured report:

  release-facts   packaging/check-release-facts.py (counts/docs)
  suite-catalog   packaging/check-suite-catalog.py (version pins)
  dependencies    packaging/check-dependencies.py (allowlist)
  workspace       packaging/check-workspace.py (metadata)
  doc-drift       packaging/distro/check-doc-drift.py
  test-packaging  packaging/test-packaging.py (fixtures)
  release-dry-run tools/signing/release-dry-run.py (publish path)
  fmt             cargo fmt --check (skipped honestly w/o cargo)
  workspace-tests cargo test --workspace (only --with-tests;
                  passed-test total parsed from the output)

Steps no offline command can prove — signing decision, real
Windows/Mac hardware smokes, tag/publish, winget/AUR submission —
are reported as MANUAL skips, never as passes. Nothing here
signs, publishes, uploads, or touches the network; the checkout
is only read (gates run their own temp fixtures).

Usage:
  release-gate.py [--root DIR] [--with-setup] [--with-tests]
                  [--only id,id] [--skip id,id]
                  [--timeout SECS] [--json PATH|-]

Exit: 0 = every selected gate passed (skips allowed),
1 = a gate failed or timed out, 2 = usage/root error.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

TAIL_CHARS = 4000
DEFAULT_TIMEOUT = 900

MANUAL_STEPS = [
    ("signing-decision", "Authenticode/Developer ID decision (Roshan)"),
    ("hardware-smoke", "clean Windows 10/11 + real-Mac install smoke"),
    ("publish", "tag, GitHub Release assets, SHA256SUMS upload (Chief)"),
    ("store-submission", "winget/AUR submission after publish"),
]


def gate_defs(root, with_setup, with_tests):
    """(id, label, argv or None, skip_reason) in checklist order."""
    py = sys.executable
    dry = [py, str(root / "tools/signing/release-dry-run.py"),
           "--root", str(root)]
    if with_setup:
        dry.append("--with-setup")
    cargo = shutil.which("cargo")
    gates = [
        ("release-facts", "release facts drift check",
         [py, str(root / "packaging/check-release-facts.py")], None),
        ("suite-catalog", "suite catalog + version consistency",
         [py, str(root / "packaging/check-suite-catalog.py"),
          "--root", str(root)], None),
        ("dependencies", "dependency allowlist",
         [py, str(root / "packaging/check-dependencies.py"),
          "--root", str(root)], None),
        ("workspace", "workspace metadata",
         [py, str(root / "packaging/check-workspace.py"),
          "--root", str(root)], None),
        ("doc-drift", "distro doc drift",
         [py, str(root / "packaging/distro/check-doc-drift.py"),
          "--root", str(root)], None),
        ("test-packaging", "packaging fixture suite",
         [py, str(root / "packaging/test-packaging.py")], None),
        ("release-dry-run", "offline publish-path dry run", dry, None),
        ("fmt", "cargo fmt --check",
         [cargo, "fmt", "--check"] if cargo else None,
         None if cargo else "cargo not on PATH"),
    ]
    if with_tests:
        gates.append(
            ("workspace-tests", "cargo test --workspace",
             [cargo, "test", "--workspace"] if cargo else None,
             None if cargo else "cargo not on PATH"))
    return gates


def run_gate(argv, root, timeout):
    """Run one gate; return (status, seconds, detail, tail)."""
    env = dict(os.environ)
    env["CARGO_TERM_COLOR"] = "never"
    env["CRABBY_RELEASE_GATE"] = "1"
    start = time.monotonic()
    try:
        proc = subprocess.run(
            argv, cwd=root, env=env, timeout=timeout,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, errors="replace")
    except subprocess.TimeoutExpired as exc:
        out = exc.output or ""
        if isinstance(out, bytes):
            out = out.decode("utf-8", "replace")
        return ("fail", time.monotonic() - start,
                f"timed out after {timeout}s", out)
    except OSError as exc:
        return ("fail", time.monotonic() - start,
                f"could not start: {exc}", "")
    secs = time.monotonic() - start
    if proc.returncode == 0:
        return ("pass", secs, "", proc.stdout or "")
    return ("fail", secs, f"exit {proc.returncode}", proc.stdout or "")


def count_passed_tests(output):
    """Sum `test result: ok. N passed` lines from cargo output."""
    return sum(int(n) for n in
               re.findall(r"test result: ok\. (\d+) passed", output))


def parse_id_list(value, known, flag):
    if value is None:
        return None
    ids = [part.strip() for part in value.split(",") if part.strip()]
    unknown = [i for i in ids if i not in known]
    if unknown or not ids:
        raise ValueError(
            f"{flag}: unknown gate id(s): {', '.join(unknown) or '(empty)'}"
            f" (known: {', '.join(sorted(known))})")
    return set(ids)


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Offline RELEASE_CHECKLIST quality gates, one report.")
    parser.add_argument("--root", type=Path, default=None,
                        help="checkout root (default: two levels up)")
    parser.add_argument("--with-setup", action="store_true",
                        help="dry run expects the setup.exe asset too")
    parser.add_argument("--with-tests", action="store_true",
                        help="also run cargo test --workspace (slow)")
    parser.add_argument("--only", default=None,
                        help="comma-separated gate ids to run")
    parser.add_argument("--skip", default=None,
                        help="comma-separated gate ids to skip")
    parser.add_argument("--timeout", type=int, default=DEFAULT_TIMEOUT,
                        help="per-gate timeout seconds (default 900)")
    parser.add_argument("--json", default=None, metavar="PATH",
                        help="write JSON report to PATH ('-' = stdout)")
    args = parser.parse_args(argv)

    if args.timeout <= 0:
        print("release-gate: --timeout must be positive", file=sys.stderr)
        return 2
    root = (args.root or Path(__file__).resolve().parents[2]).resolve()
    if not (root / "Cargo.toml").is_file() or \
            not (root / "packaging").is_dir():
        print(f"release-gate: {root} is not a CrabbyFiles checkout "
              "(no Cargo.toml + packaging/)", file=sys.stderr)
        return 2

    gates = gate_defs(root, args.with_setup, args.with_tests)
    known = {g[0] for g in gates}
    try:
        only = parse_id_list(args.only, known, "--only")
        skip = parse_id_list(args.skip, known, "--skip") or set()
    except ValueError as exc:
        print(f"release-gate: {exc}", file=sys.stderr)
        return 2
    if only is not None and only & skip:
        print("release-gate: --only and --skip overlap: "
              + ", ".join(sorted(only & skip)), file=sys.stderr)
        return 2

    results = []
    for gate_id, label, cmd, skip_reason in gates:
        if only is not None and gate_id not in only:
            continue
        if gate_id in skip:
            results.append({"id": gate_id, "label": label,
                            "status": "skip", "seconds": 0.0,
                            "detail": "skipped by --skip"})
            continue
        if cmd is None:
            results.append({"id": gate_id, "label": label,
                            "status": "skip", "seconds": 0.0,
                            "detail": skip_reason or "unavailable"})
            continue
        status, secs, detail, output = run_gate(cmd, root, args.timeout)
        entry = {"id": gate_id, "label": label, "status": status,
                 "seconds": round(secs, 2), "detail": detail}
        if gate_id == "workspace-tests" and status == "pass":
            entry["detail"] = f"{count_passed_tests(output)} tests passed"
        if status == "fail" and output.strip():
            entry["tail"] = output.strip()[-TAIL_CHARS:]
        results.append(entry)

    manual = [{"id": i, "label": label, "status": "manual",
               "detail": "not offline-verifiable; checklist step"}
              for i, label in MANUAL_STEPS]
    failed = [r for r in results if r["status"] == "fail"]
    passed = [r for r in results if r["status"] == "pass"]
    skipped = [r for r in results if r["status"] == "skip"]

    if args.json == "-":
        print(json.dumps({"root": str(root), "gates": results,
                          "manual": manual}, indent=2))
    else:
        for r in results:
            mark = {"pass": "PASS", "fail": "FAIL",
                    "skip": "SKIP"}[r["status"]]
            line = f"{mark} {r['id']} ({r['seconds']:.1f}s) {r['label']}"
            if r["detail"]:
                line += f" — {r['detail']}"
            print(line)
            if r["status"] == "fail" and r.get("tail"):
                for tail_line in r["tail"].splitlines()[-15:]:
                    print(f"    | {tail_line}")
        for m in manual:
            print(f"MANUAL {m['id']} — {m['label']}")
        print(f"release-gate: {len(passed)} passed, {len(failed)} failed, "
              f"{len(skipped)} skipped, {len(manual)} manual")
        if args.json:
            Path(args.json).write_text(json.dumps(
                {"root": str(root), "gates": results, "manual": manual},
                indent=2) + "\n")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

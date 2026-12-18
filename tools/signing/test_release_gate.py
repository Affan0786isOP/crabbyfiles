#!/usr/bin/env python3
"""Fixture tests for release-gate.py: a fake checkout whose gate
scripts are stubs, so pass/fail/timeout/skip/JSON behaviour is
proven without running the real (slow) gates."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

GATE = Path(__file__).resolve().parent / "release-gate.py"

STUBS = {
    "packaging/check-release-facts.py": "print('facts ok')\n",
    "packaging/check-suite-catalog.py": "print('catalog ok')\n",
    "packaging/check-dependencies.py": "print('deps ok')\n",
    "packaging/check-workspace.py": "print('workspace ok')\n",
    "packaging/distro/check-doc-drift.py": "print('drift ok')\n",
    "packaging/test-packaging.py": "print('packaging ok')\n",
    "tools/signing/release-dry-run.py": "print('release-dry-run: OK')\n",
}


def make_root(tmp, overrides=None):
    root = Path(tmp)
    (root / "Cargo.toml").write_text("[workspace]\n")
    for rel, body in STUBS.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text((overrides or {}).get(rel, body))
    return root


def run_gate(root, *extra, env_extra=None):
    env = dict(os.environ)
    # Keep the fmt gate deterministic: no cargo on PATH in fixtures.
    env["PATH"] = "/nonexistent"
    if env_extra:
        env.update(env_extra)
    return subprocess.run(
        [sys.executable, str(GATE), "--root", str(root), *extra],
        capture_output=True, text=True, timeout=60, env=env)


class ReleaseGateTests(unittest.TestCase):
    def test_all_pass_with_manual_and_fmt_skip(self):
        with tempfile.TemporaryDirectory() as tmp:
            proc = run_gate(make_root(tmp))
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
            self.assertIn("PASS release-facts", proc.stdout)
            self.assertIn("PASS release-dry-run", proc.stdout)
            self.assertIn("SKIP fmt", proc.stdout)
            self.assertIn("cargo not on PATH", proc.stdout)
            self.assertIn("MANUAL signing-decision", proc.stdout)
            self.assertIn("MANUAL publish", proc.stdout)
            self.assertIn("7 passed, 0 failed, 1 skipped, 4 manual",
                          proc.stdout)

    def test_failing_gate_rc1_with_tail(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_root(tmp, {
                "packaging/check-dependencies.py":
                    "import sys; print('bad dep: evil'); sys.exit(3)\n"})
            proc = run_gate(root)
            self.assertEqual(proc.returncode, 1, proc.stdout)
            self.assertIn("FAIL dependencies", proc.stdout)
            self.assertIn("exit 3", proc.stdout)
            self.assertIn("bad dep: evil", proc.stdout)
            self.assertIn("1 failed", proc.stdout)

    def test_timeout_is_failure_not_hang(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_root(tmp, {
                "packaging/test-packaging.py":
                    "import time; time.sleep(30)\n"})
            proc = run_gate(root, "--only", "test-packaging",
                            "--timeout", "1")
            self.assertEqual(proc.returncode, 1, proc.stdout)
            self.assertIn("timed out after 1s", proc.stdout)

    def test_only_and_skip_selection(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_root(tmp)
            proc = run_gate(root, "--only", "release-facts,doc-drift")
            self.assertEqual(proc.returncode, 0, proc.stdout)
            self.assertIn("2 passed", proc.stdout)
            self.assertNotIn("PASS dependencies", proc.stdout)
            proc = run_gate(root, "--skip", "test-packaging,fmt")
            self.assertEqual(proc.returncode, 0, proc.stdout)
            self.assertIn("SKIP test-packaging", proc.stdout)
            self.assertIn("skipped by --skip", proc.stdout)

    def test_usage_errors_rc2(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_root(tmp)
            for extra in (["--only", "nope"], ["--skip", "nope"],
                          ["--only", "fmt", "--skip", "fmt"],
                          ["--timeout", "0"], ["--bogus"]):
                proc = run_gate(root, *extra)
                self.assertEqual(proc.returncode, 2,
                                 f"{extra}: {proc.stdout}{proc.stderr}")
            empty = Path(tmp) / "empty"
            empty.mkdir()
            proc = run_gate(empty)
            self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
            self.assertIn("not a CrabbyFiles checkout", proc.stderr)

    def test_json_report(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_root(tmp)
            proc = run_gate(root, "--json", "-")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            report = json.loads(proc.stdout)
            statuses = {g["id"]: g["status"] for g in report["gates"]}
            self.assertEqual(statuses["release-facts"], "pass")
            self.assertEqual(statuses["fmt"], "skip")
            self.assertEqual(len(report["manual"]), 4)
            out = Path(tmp) / "report.json"
            proc = run_gate(root, "--json", str(out))
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(json.loads(out.read_text())["root"],
                             str(root.resolve()))

    def test_with_tests_without_cargo_skips(self):
        with tempfile.TemporaryDirectory() as tmp:
            proc = run_gate(make_root(tmp), "--with-tests",
                            "--only", "workspace-tests")
            self.assertEqual(proc.returncode, 0, proc.stdout)
            self.assertIn("SKIP workspace-tests", proc.stdout)


if __name__ == "__main__":
    unittest.main()

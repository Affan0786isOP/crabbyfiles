#!/usr/bin/env python3
"""Tests for check-signing-readiness.sh (stdlib unittest).

Run: python3 tools/signing/test_signing_readiness.py
The report gates signing claims, so "ready" must never be inferred
from a failed grep: only a literal `Some([...])` declaration counts
as pinned; `None`, a missing/renamed source file, or any other
shape is missing. Secret env values must never be printed.
"""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "check-signing-readiness.sh"
SENTINEL = "sentinel-secret-value-do-not-print"
SIGNING_VARS = [
    "CRABBY_SIGNING_SEED_FILE", "AZURE_TENANT_ID", "AZURE_CLIENT_ID",
    "AZURE_CLIENT_SECRET", "TRUSTED_SIGNING_ACCOUNT",
    "TRUSTED_SIGNING_CERT_PROFILE", "SIGNPATH_API_TOKEN",
    "APPLE_DEVELOPER_ID_CERT", "APPLE_ID", "APPLE_TEAM_ID",
    "APPLE_NOTARY_PASSWORD",
]


class SigningReadinessTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        script_dir = self.root / "tools" / "signing"
        script_dir.mkdir(parents=True)
        self.script = script_dir / "check-signing-readiness.sh"
        shutil.copy(SCRIPT, self.script)
        (self.root / "crates/core/src").mkdir(parents=True)
        (self.root / "crates/crabby-store/src").mkdir(parents=True)

    def tearDown(self):
        self.tmp.cleanup()

    def write_keys(self, update, store):
        if update is not None:
            (self.root / "crates/core/src/update.rs").write_text(
                f"pub const UPDATE_PUBLIC_KEY: Option<[u8; 32]> = {update};\n")
        if store is not None:
            (self.root / "crates/crabby-store/src/remote.rs").write_text(
                f"pub const STORE_PUBLIC_KEY: Option<[u8; 32]> = {store};\n")

    def run_script(self, *args, env_extra=None):
        env = {k: v for k, v in os.environ.items() if k not in SIGNING_VARS}
        env.update(env_extra or {})
        return subprocess.run(["sh", str(self.script), *args],
                              capture_output=True, text=True, env=env)

    def test_none_keys_are_missing(self):
        self.write_keys("None", "None")
        proc = self.run_script()
        self.assertEqual(proc.returncode, 0)
        self.assertIn("[missing] crabby_core UPDATE_PUBLIC_KEY is None", proc.stdout)
        self.assertIn("[missing] crabby-store STORE_PUBLIC_KEY is None", proc.stdout)
        self.assertIn("Unsigned today", proc.stdout)

    def test_pinned_keys_are_ready(self):
        self.write_keys("Some([1; 32])", "Some([2; 32])")
        proc = self.run_script()
        self.assertIn("[ready]   crabby_core UPDATE_PUBLIC_KEY is pinned", proc.stdout)
        self.assertIn("[ready]   crabby-store STORE_PUBLIC_KEY is pinned", proc.stdout)

    def test_missing_source_file_is_missing_not_pinned(self):
        self.write_keys(None, None)
        proc = self.run_script("--strict")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("declaration not found", proc.stdout)
        self.assertNotIn("is pinned", proc.stdout)

    def test_unexpected_declaration_shape_is_missing(self):
        self.write_keys("pinned_key()", "SOME_CONST")
        proc = self.run_script()
        self.assertIn("declaration not found", proc.stdout)
        self.assertNotIn("is pinned", proc.stdout)

    def test_unknown_argument_refused(self):
        self.write_keys("None", "None")
        self.assertEqual(self.run_script("--bogus").returncode, 2)
        self.assertEqual(self.run_script("--strict", "extra").returncode, 2)

    def test_secret_values_never_printed(self):
        self.write_keys("None", "None")
        proc = self.run_script(env_extra={
            "AZURE_CLIENT_SECRET": SENTINEL,
            "SIGNPATH_API_TOKEN": SENTINEL,
            "APPLE_NOTARY_PASSWORD": SENTINEL,
        })
        self.assertNotIn(SENTINEL, proc.stdout + proc.stderr)
        self.assertIn("AZURE_CLIENT_SECRET is set (value not printed)", proc.stdout)


if __name__ == "__main__":
    unittest.main()

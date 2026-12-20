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
                              capture_output=True, text=True, env=env,
                              timeout=30)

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


    def test_whitespace_only_env_var_is_missing(self):
        self.write_keys("None", "None")
        proc = self.run_script(env_extra={"AZURE_TENANT_ID": "   ",
                                          "APPLE_ID": "\t"})
        self.assertIn("[missing] AZURE_TENANT_ID is not set (or blank)",
                      proc.stdout)
        self.assertIn("[missing] APPLE_ID is not set (or blank)", proc.stdout)
        self.assertNotIn("AZURE_TENANT_ID is set", proc.stdout)

    def test_seed_file_must_be_real_and_owner_only(self):
        self.write_keys("None", "None")
        seed = self.root / "seed.bin"
        seed.write_bytes(b"")
        os.chmod(seed, 0o600)
        proc = self.run_script(env_extra={"CRABBY_SIGNING_SEED_FILE": str(seed)})
        self.assertIn("exists but is empty", proc.stdout)
        seed.write_bytes(b"x" * 32)
        os.chmod(seed, 0o644)
        proc = self.run_script(env_extra={"CRABBY_SIGNING_SEED_FILE": str(seed)})
        self.assertIn("group/world-accessible", proc.stdout)
        os.chmod(seed, 0o600)
        link = self.root / "seed-link"
        link.symlink_to(seed)
        proc = self.run_script(env_extra={"CRABBY_SIGNING_SEED_FILE": str(link)})
        self.assertIn("is a symlink", proc.stdout)
        proc = self.run_script(env_extra={"CRABBY_SIGNING_SEED_FILE": str(seed)})
        self.assertIn("[ready]   CRABBY_SIGNING_SEED_FILE is set, non-empty, "
                      "owner-only", proc.stdout)
        proc = self.run_script(env_extra={"CRABBY_SIGNING_SEED_FILE": "  "})
        self.assertIn("is set but blank", proc.stdout)

    def write_winget(self, sha="a" * 64,
                     url="https://example.com/crabbyfiles-1.0.0-setup.exe",
                     locale=True, marker=""):
        d = self.root / "packaging/windows/winget"
        d.mkdir(parents=True, exist_ok=True)
        (d / "X.CrabbyFiles.yaml").write_text(marker + "PackageVersion: 1.0.0\n")
        (d / "X.CrabbyFiles.installer.yaml").write_text(
            f"Installers:\n  - InstallerUrl: {url}\n"
            f"    InstallerSha256: {sha}\n")
        if locale:
            (d / "X.CrabbyFiles.locale.en-US.yaml").write_text(
                "PackageLocale: en-US\n")

    def test_winget_placeholder_set_is_missing(self):
        self.write_keys("None", "None")
        self.write_winget(sha="REPLACE_WITH_RELEASE_SHA256")
        proc = self.run_script()
        self.assertIn("[missing] winget manifest not submittable", proc.stdout)
        self.assertNotIn("submittable (real hash", proc.stdout)

    def test_winget_incomplete_or_bad_set_is_missing(self):
        self.write_keys("None", "None")
        self.write_winget(locale=False)
        self.assertIn("incomplete 3-file set", self.run_script().stdout)
        self.write_winget(sha="abc123")
        self.assertIn("not a real 64-hex", self.run_script().stdout)
        self.write_winget(url="http://example.com/crabbyfiles-1.0.0-setup.exe")
        self.assertIn("not a plain https setup.exe", self.run_script().stdout)
        self.write_winget(marker="# DO NOT SUBMIT\n")
        self.assertIn("DO-NOT-SUBMIT markers", self.run_script().stdout)

    def test_fifo_or_oversized_inputs_are_missing_not_hung(self):
        # A fifo update.rs hung the unbounded grep forever; an
        # oversized one must not parse as pinned from a prefix.
        self.write_keys(None, "None")
        if hasattr(os, "mkfifo"):
            os.mkfifo(self.root / "crates/core/src/update.rs")
            proc = self.run_script()
            self.assertIn("declaration not found", proc.stdout)
            self.assertNotIn("UPDATE_PUBLIC_KEY is pinned", proc.stdout)
            (self.root / "crates/core/src/update.rs").unlink()
        (self.root / "crates/core/src/update.rs").write_text(
            "pub const UPDATE_PUBLIC_KEY: Option<[u8; 32]> = "
            "Some([1; 32]);\n//" + "x" * 1048576 + "\n")
        proc = self.run_script()
        self.assertIn("declaration not found", proc.stdout)
        self.assertNotIn("UPDATE_PUBLIC_KEY is pinned", proc.stdout)

    def test_fifo_or_oversized_winget_yaml_is_missing_not_hung(self):
        self.write_keys("None", "None")
        self.write_winget()
        installer = (self.root / "packaging/windows/winget"
                     / "X.CrabbyFiles.installer.yaml")
        if hasattr(os, "mkfifo"):
            installer.unlink()
            os.mkfifo(installer)
            proc = self.run_script()
            self.assertIn("not a regular file", proc.stdout)
            self.assertNotIn("submittable (real hash", proc.stdout)
            installer.unlink()
        self.write_winget()
        with installer.open("a") as fh:
            fh.write("#" + "x" * 262144 + "\n")
        proc = self.run_script()
        self.assertIn("over 262144 bytes", proc.stdout)
        self.assertNotIn("submittable (real hash", proc.stdout)

    def test_commented_key_declaration_is_not_pinned(self):
        # A commented-out Some([...]) above the real None used to
        # read as pinned.
        (self.root / "crates/core/src/update.rs").write_text(
            "// pub const UPDATE_PUBLIC_KEY: Option<[u8; 32]> = "
            "Some([1; 32]);\n"
            "pub const UPDATE_PUBLIC_KEY: Option<[u8; 32]> = None;\n")
        (self.root / "crates/crabby-store/src/remote.rs").write_text(
            "//! STORE_PUBLIC_KEY: Option<[u8; 32]> = Some([2; 32])\n"
            "pub const STORE_PUBLIC_KEY: Option<[u8; 32]> = None;\n")
        proc = self.run_script()
        self.assertIn("[missing] crabby_core UPDATE_PUBLIC_KEY is None",
                      proc.stdout)
        self.assertIn("[missing] crabby-store STORE_PUBLIC_KEY is None",
                      proc.stdout)
        self.assertNotIn("is pinned", proc.stdout)

    def test_winget_zero_hash_credential_url_and_duplicates(self):
        self.write_keys("None", "None")
        self.write_winget(sha="0" * 64)
        proc = self.run_script()
        self.assertIn("all-zero placeholder", proc.stdout)
        self.assertNotIn("submittable (real hash", proc.stdout)
        self.write_winget(
            url="https://user:pass@example.com/crabbyfiles-1.0.0-setup.exe")
        proc = self.run_script()
        self.assertIn("userinfo/credentials", proc.stdout)
        self.assertNotIn("submittable (real hash", proc.stdout)
        self.write_winget(
            url="https://example.com/crabbyfiles-1.0.0-setup.exe?tok=1")
        self.assertIn("not a plain https", self.run_script().stdout)
        # A second valid-looking line must not mask the first.
        self.write_winget(sha="0" * 64)
        installer = (self.root / "packaging/windows/winget"
                     / "X.CrabbyFiles.installer.yaml")
        with installer.open("a") as fh:
            fh.write("    InstallerSha256: " + "b" * 64 + "\n")
        proc = self.run_script()
        self.assertIn("exactly one InstallerSha256", proc.stdout)
        self.write_winget()
        with installer.open("a") as fh:
            fh.write("    InstallerUrl: "
                     "https://example.com/other-setup.exe\n")
        proc = self.run_script()
        self.assertIn("exactly one InstallerUrl", proc.stdout)
        self.assertNotIn("submittable (real hash", proc.stdout)
        # Single-quoted values (what the generator now emits via
        # yaml_scalar) still count as ready.
        self.write_winget(
            url="'https://example.com/crabbyfiles-1.0.0-setup.exe'")
        self.assertIn("submittable (real hash",
                      self.run_script().stdout)

    def test_winget_complete_set_is_ready(self):
        self.write_keys("None", "None")
        self.write_winget()
        proc = self.run_script()
        self.assertIn("[ready]   winget 3-file manifest set submittable",
                      proc.stdout)


    def test_unreadable_seed_and_invalid_key_bytes_not_ready(self):
        self.write_keys("Some([999])", "Some([1, 2, 3])")
        proc = self.run_script()
        self.assertNotIn("is pinned", proc.stdout)
        seed = self.root / "seed.bin"
        seed.write_bytes(b"x" * 32)
        os.chmod(seed, 0o000)
        try:
            proc = self.run_script(
                env_extra={"CRABBY_SIGNING_SEED_FILE": str(seed)})
        finally:
            os.chmod(seed, 0o600)
        self.assertIn("not owner-read-only", proc.stdout)
        self.assertNotIn("CRABBY_SIGNING_SEED_FILE is set, non-empty",
                         proc.stdout)

    def test_extra_or_dangling_winget_yaml_not_ready(self):
        self.write_keys("None", "None")
        self.write_winget()
        d = self.root / "packaging/windows/winget"
        (d / "extra.yaml").write_text("PackageVersion: 1.0.0\n")
        proc = self.run_script()
        self.assertIn("exactly 3 YAML", proc.stdout)
        self.assertNotIn("submittable (real hash", proc.stdout)
        (d / "extra.yaml").unlink()
        (d / "dangling.yaml").symlink_to(d / "nope.yaml")
        proc = self.run_script()
        self.assertIn("exactly 3 YAML", proc.stdout)
        self.assertNotIn("submittable (real hash", proc.stdout)


if __name__ == "__main__":
    unittest.main()

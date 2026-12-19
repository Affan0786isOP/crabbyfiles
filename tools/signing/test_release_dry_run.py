#!/usr/bin/env python3
"""Tests for release-dry-run.py failure handling and zip checks.

Run: python3 tools/signing/test_release_dry_run.py
The full happy path runs against the real checkout (stub
binaries); these pin the audited defects: subprocess timeout /
OSError must be a clean FAIL, --keep must print the fixture path
even on failure, repeated/abbreviated flags refuse, fixture
copies refuse symlinks, and zip contents/exec bits are asserted.
"""

import contextlib
import importlib.util
import io
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location(
    "release_dry_run", HERE / "release-dry-run.py")
dry = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dry)


def make_zip(path, entries):
    """entries: {name: (bytes, unix_mode)}"""
    with zipfile.ZipFile(path, "w") as archive:
        for name, (data, mode) in entries.items():
            info = zipfile.ZipInfo(name)
            info.external_attr = mode << 16
            archive.writestr(info, data)


class DryRunTests(unittest.TestCase):
    def run_main(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(sys, "argv",
                               ["release-dry-run.py", *argv]):
            with contextlib.redirect_stdout(out), \
                    contextlib.redirect_stderr(err):
                rc = dry.main()
        return rc, out.getvalue(), err.getvalue()

    def test_repeated_and_abbreviated_flags_refused(self):
        for argv in (("--keep", "--keep"), ("--with-setup", "--with-setup"),
                     ("--kee",), ("--root", "a", "--root", "b")):
            with self.assertRaises(SystemExit) as ctx:
                self.run_main(*argv)
            self.assertEqual(ctx.exception.code, 2, argv)

    def test_timeout_is_fail_not_traceback_and_keep_prints_path(self):
        class FakeProc:
            stdout = io.BytesIO(b"")
            stderr = io.BytesIO(b"")
            returncode = None

            def wait(self, timeout=None):
                if timeout == 120:
                    raise subprocess.TimeoutExpired("sh", 120)
                return -9

            def kill(self):
                pass

        with mock.patch.object(dry.subprocess, "Popen",
                               return_value=FakeProc()):
            rc, out, err = self.run_main("--keep")
        self.assertEqual(rc, 1)
        self.assertIn("FAIL", err)
        self.assertIn("timed out", err)
        self.assertNotIn("Traceback", err)
        self.assertIn("fixture kept at", out)
        kept = out.rsplit("fixture kept at", 1)[1].strip()
        self.assertTrue(Path(kept).is_dir())
        shutil.rmtree(kept)

    def test_oserror_is_fail_not_traceback(self):
        with mock.patch.object(dry.subprocess, "Popen",
                               side_effect=OSError("no sh")):
            rc, out, err = self.run_main()
        self.assertEqual(rc, 1)
        self.assertIn("FAIL", err)
        self.assertNotIn("Traceback", err)

    def test_fixture_copy_refuses_symlink_escape(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root / "src"
            src.mkdir()
            (src / "real.txt").write_text("real")
            (src / "escape.txt").symlink_to("/etc/passwd")
            with self.assertRaises(dry.DryRunError):
                dry.copy_tree_checked(src, root / "dst",
                                      dry._CopyBudget())
            with self.assertRaises(dry.DryRunError):
                dry.copy_file_checked(src / "escape.txt",
                                      root / "copy", dry._CopyBudget())

    def test_zip_content_assertions(self):
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            linux = "crabbyfiles-linux-x86_64.zip"
            good = {
                "crabbyfiles": (b"bin", 0o755),
                "LICENSE": (b"mit", 0o644),
                "README.md": (b"readme", 0o644),
            }
            make_zip(dist / linux, good)
            self.assertIsNone(
                dry.check_zip_assets(dist, [linux], "0.2.0"))
            # Missing LICENSE.
            make_zip(dist / linux,
                     {k: v for k, v in good.items() if k != "LICENSE"})
            self.assertIn("LICENSE", dry.check_zip_assets(
                dist, [linux], "0.2.0"))
            # No exec bit on the binary.
            bad = dict(good, crabbyfiles=(b"bin", 0o644))
            make_zip(dist / linux, bad)
            self.assertIn("exec bit", dry.check_zip_assets(
                dist, [linux], "0.2.0"))
            # Escaping entry.
            bad = dict(good)
            bad["../evil"] = (b"x", 0o644)
            make_zip(dist / linux, bad)
            self.assertIn("escaping", dry.check_zip_assets(
                dist, [linux], "0.2.0"))
            # Not a zip at all.
            (dist / linux).write_bytes(b"not a zip")
            self.assertIn("not a readable zip", dry.check_zip_assets(
                dist, [linux], "0.2.0"))


    def test_zip_backslash_casefold_and_deep_copy_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            linux = "crabbyfiles-linux-x86_64.zip"
            good = {
                "crabbyfiles": (b"bin", 0o755),
                "LICENSE": (b"mit", 0o644),
                "README.md": (b"readme", 0o644),
            }
            for extra in ("..\\..\\evil.exe", "C:\\evil.exe",
                          "license"):
                bad = dict(good)
                bad[extra] = (b"x", 0o644)
                make_zip(dist / linux, bad)
                self.assertIsNotNone(
                    dry.check_zip_assets(dist, [linux], "0.2.0"),
                    extra)
            # Deeply nested fixture: RecursionError before.
            deep = dist / "deep"
            path = deep
            for _ in range(80):
                path = path / "d"
            path.mkdir(parents=True)
            (path / "f.txt").write_text("x")
            with self.assertRaises(dry.DryRunError):
                dry.copy_tree_checked(deep, dist / "copy",
                                      dry._CopyBudget())
        rc, _out, err = self.run_main("--root", "")
        self.assertEqual(rc, 1)
        self.assertIn("must not be empty", err)


if __name__ == "__main__":
    unittest.main()

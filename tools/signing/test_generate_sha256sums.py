#!/usr/bin/env python3
"""Tests for generate-sha256sums.py (stdlib unittest).

Run: python3 tools/signing/test_generate_sha256sums.py
Known-answer hashes, deterministic ordering/format, --check
tamper/missing/extra detection, and the refusal rails (empty
set, duplicate basenames, symlinks, whitespace names, listing
the sums file in itself, overwrite without --force). Also
cross-checks the generated file with verify-release.sh, the
verifier users/CI already run, when sh is available.
"""
import hashlib
import socket
import stat
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
SCRIPT = HERE / "generate-sha256sums.py"
VERIFY = HERE / "verify-release.sh"


class GenerateSha256SumsTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(
            prefix="crabby-sha256sums-")
        self.dir = pathlib.Path(self.tmp.name) / "dist"
        self.dir.mkdir()
        self.setup = self.dir / "crabbyfiles-0.2.0-setup.exe"
        self.setup.write_bytes(b"MZ fixture installer bytes")
        self.zip = self.dir / "crabbyfiles-0.2.0-windows-x64.zip"
        self.zip.write_bytes(b"PK\x03\x04 fixture zip bytes")
        self.sums = self.dir / "SHA256SUMS.txt"

    def tearDown(self):
        self.tmp.cleanup()

    def run_gen(self, *args):
        return subprocess.run(
            [sys.executable, str(SCRIPT), *args],
            text=True, capture_output=True, timeout=30)

    def test_dir_mode_sorted_known_hashes_and_self_excluded(self):
        proc = self.run_gen("--dir", str(self.dir))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        lines = self.sums.read_text().splitlines()
        self.assertEqual(len(lines), 2)
        expected = sorted(
            (hashlib.sha256(p.read_bytes()).hexdigest(), p.name)
            for p in (self.setup, self.zip))
        # Sorted by asset name, '<hash>  <name>' two-space format.
        self.assertEqual(
            lines,
            [f"{h}  {n}" for h, n in
             sorted(expected, key=lambda hn: hn[1])])
        self.assertNotIn("SHA256SUMS.txt",
                         self.sums.read_text().split("  ")[-1])

    def test_generated_file_passes_verify_release(self):
        self.assertEqual(self.run_gen("--dir", str(self.dir))
                         .returncode, 0)
        proc = subprocess.run(["sh", str(VERIFY), str(self.dir)],
                              text=True, capture_output=True)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("all listed assets match", proc.stdout)

    def test_check_detects_tamper_missing_and_extra(self):
        self.assertEqual(self.run_gen("--dir", str(self.dir))
                         .returncode, 0)
        self.assertEqual(self.run_gen("--dir", str(self.dir),
                                      "--check").returncode, 0)
        self.setup.write_bytes(b"MZ tampered")
        proc = self.run_gen("--dir", str(self.dir), "--check")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("hash mismatch", proc.stderr)
        self.setup.write_bytes(b"MZ fixture installer bytes")
        extra = self.dir / "unlisted.txt"
        extra.write_text("surprise")
        proc = self.run_gen("--dir", str(self.dir), "--check")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("not listed", proc.stderr)
        extra.unlink()
        self.zip.unlink()
        proc = self.run_gen("--dir", str(self.dir), "--check")
        self.assertEqual(proc.returncode, 1)
        self.assertIn("listed but asset not present", proc.stderr)

    def test_no_overwrite_without_force_then_force_regenerates(self):
        self.assertEqual(self.run_gen("--dir", str(self.dir))
                         .returncode, 0)
        proc = self.run_gen("--dir", str(self.dir))
        self.assertEqual(proc.returncode, 2)
        self.assertIn("--force", proc.stderr)
        self.setup.write_bytes(b"MZ newer installer")
        self.assertEqual(self.run_gen("--dir", str(self.dir),
                                      "--force").returncode, 0)
        self.assertEqual(self.run_gen("--dir", str(self.dir),
                                      "--check").returncode, 0)

    def test_explicit_files_and_refusals(self):
        out = pathlib.Path(self.tmp.name) / "out.txt"
        proc = self.run_gen("--out", str(out), str(self.zip),
                            str(self.setup))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(len(out.read_text().splitlines()), 2)
        # Empty set, duplicate basenames, whitespace names,
        # symlinks, and listing the sums file in itself refuse.
        empty = pathlib.Path(self.tmp.name) / "empty"
        empty.mkdir()
        self.assertEqual(self.run_gen("--dir", str(empty))
                         .returncode, 2)
        other = pathlib.Path(self.tmp.name) / "other"
        other.mkdir()
        dupe = other / self.setup.name
        dupe.write_bytes(b"MZ dupe")
        proc = self.run_gen("--out", str(out), "--force",
                            str(self.setup), str(dupe))
        self.assertEqual(proc.returncode, 2)
        self.assertIn("duplicate", proc.stderr)
        spaced = self.dir / "has space.zip"
        spaced.write_bytes(b"PK")
        proc = self.run_gen("--out", str(out), "--force",
                            str(spaced))
        self.assertEqual(proc.returncode, 2)
        self.assertIn("whitespace", proc.stderr)
        link = self.dir / "link.exe"
        link.symlink_to(self.setup)
        proc = self.run_gen("--out", str(out), "--force", str(link))
        self.assertEqual(proc.returncode, 2)
        self.assertIn("symlink", proc.stderr)
        proc = self.run_gen("--out", str(out), "--force", str(out))
        self.assertEqual(proc.returncode, 2)
        self.assertIn("cannot list itself", proc.stderr)

    def test_repeated_and_conflicting_flags_refused_rc2(self):
        # A repeated --dir used to last-win and write sums for the
        # wrong directory rc0; --check+--force silently checked.
        for args in (
            ("--dir", str(self.dir), "--dir", str(self.dir)),
            ("--dir", str(self.dir), "--out", str(self.sums),
             "--out", str(self.sums)),
            ("--dir", str(self.dir), "--check", "--check"),
            ("--dir", str(self.dir), "--force", "--force"),
            ("--dir", str(self.dir), "--check", "--force"),
            ("--di", str(self.dir)),
        ):
            proc = self.run_gen(*args)
            self.assertEqual(proc.returncode, 2, (args, proc.stderr))
            self.assertNotIn("Traceback", proc.stderr)
        self.assertFalse(self.sums.exists())

    def test_out_destination_guard(self):
        # --out through a symlinked parent used to write the sums
        # file into the link target rc0; a //-spelled --out
        # mkdir-parented and wrote rc0. Both refuse rc2 now, as do
        # a symlinked existing sums file and a system-path --out,
        # before any directory is created or file written.
        base = pathlib.Path(self.tmp.name)
        victim = base / "victim"
        victim.mkdir()
        keep = victim / "keep.txt"
        keep.write_text("keep\n")
        linkdir = base / "linkdir"
        linkdir.symlink_to(victim, target_is_directory=True)
        proc = self.run_gen("--out", str(linkdir / "SHA256SUMS.txt"),
                            str(self.zip))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertIn("symlink", proc.stderr)
        self.assertFalse((victim / "SHA256SUMS.txt").exists())
        self.assertEqual(keep.read_text(), "keep\n")

        spelled = base / "spelled"
        proc = self.run_gen(
            "--out", f"{base}//spelled/SHA256SUMS.txt", str(self.zip))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertFalse(spelled.exists())

        linked_sums = base / "linked-SHA256SUMS.txt"
        linked_sums.symlink_to(keep)
        proc = self.run_gen("--out", str(linked_sums), "--force",
                            str(self.zip))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertEqual(keep.read_text(), "keep\n")
        self.assertTrue(linked_sums.is_symlink())

        proc = self.run_gen(
            "--out", "/etc/crabby-sums-probe/SHA256SUMS.txt",
            str(self.zip))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertIn("system directory", proc.stderr)
        self.assertFalse(
            pathlib.Path("/etc/crabby-sums-probe").exists())

        # A plain explicit --out still generates.
        proc = self.run_gen("--out", str(self.sums), str(self.zip))
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertTrue(self.sums.is_file())

    def test_bounded_sums_reads(self):
        # A fifo sums file used to hang --check forever; an
        # oversized one loaded whole and a non-UTF-8 one
        # tracebacked. All refuse cleanly now (run_gen timeout
        # proves no hang).
        self.sums.write_bytes(b"x" * (1024 * 1024 + 1))
        proc = self.run_gen("--dir", str(self.dir), "--check")
        self.assertEqual(proc.returncode, 1, proc.stderr)
        self.assertIn("larger than", proc.stderr)
        self.assertNotIn("Traceback", proc.stderr)
        self.sums.write_bytes(b"\xff\xfe not utf-8\n")
        proc = self.run_gen("--dir", str(self.dir), "--check")
        self.assertEqual(proc.returncode, 1, proc.stderr)
        self.assertIn("not valid UTF-8", proc.stderr)
        self.assertNotIn("Traceback", proc.stderr)
        if hasattr(os, "mkfifo"):
            self.sums.unlink()
            os.mkfifo(self.sums)
            proc = self.run_gen("--dir", str(self.dir), "--check")
            self.assertEqual(proc.returncode, 1, proc.stderr)
            self.assertIn("not a regular file", proc.stderr)


    def test_dir_refuses_nonregular_zero_and_control_entries(self):
        # A fifo/subdir in --dir used to be silently skipped, so
        # the sums verified a different set than the dir held.
        sub = self.dir / "stage"
        sub.mkdir()
        proc = self.run_gen("--dir", str(self.dir))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertIn("stage", proc.stderr)
        self.assertIn("directory", proc.stderr)
        sub.rmdir()
        if hasattr(os, "mkfifo"):
            os.mkfifo(self.dir / ".hidden.fifo")
            proc = self.run_gen("--dir", str(self.dir))
            self.assertEqual(proc.returncode, 2, proc.stderr)
            self.assertIn(".hidden.fifo", proc.stderr)
            (self.dir / ".hidden.fifo").unlink()
        sock = socket.socket(socket.AF_UNIX)
        try:
            sock.bind(str(self.dir / "agent.sock"))
            proc = self.run_gen("--dir", str(self.dir))
            self.assertEqual(proc.returncode, 2, proc.stderr)
            self.assertIn("agent.sock", proc.stderr)
        finally:
            sock.close()
            (self.dir / "agent.sock").unlink(missing_ok=True)
        empty = self.dir / "empty.zip"
        empty.write_bytes(b"")
        proc = self.run_gen("--dir", str(self.dir))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertIn("zero bytes", proc.stderr)
        empty.unlink()
        ctrl = self.dir / "bad\x01name.zip"
        ctrl.write_bytes(b"PK")
        proc = self.run_gen("--dir", str(self.dir))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertIn("control", proc.stderr)
        self.assertFalse(self.sums.exists())

    def test_casefolded_duplicate_names_refused(self):
        other = pathlib.Path(self.tmp.name) / "other"
        other.mkdir()
        dupe = other / self.zip.name.upper()
        dupe.write_bytes(b"PK dupe")
        out = pathlib.Path(self.tmp.name) / "out.txt"
        proc = self.run_gen("--out", str(out), str(self.zip),
                            str(dupe))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertIn("more than case", proc.stderr)
        # Same inside one --dir.
        twin = self.dir / self.zip.name.upper()
        twin.write_bytes(b"PK twin")
        proc = self.run_gen("--dir", str(self.dir))
        self.assertEqual(proc.returncode, 2, proc.stderr)

    def test_check_refuses_symlinked_sums_and_mode_0644(self):
        self.assertEqual(self.run_gen("--dir", str(self.dir))
                         .returncode, 0)
        self.assertEqual(stat.S_IMODE(self.sums.stat().st_mode), 0o644)
        real = pathlib.Path(self.tmp.name) / "real-sums.txt"
        self.sums.rename(real)
        self.sums.symlink_to(real)
        proc = self.run_gen("--dir", str(self.dir), "--check")
        self.assertEqual(proc.returncode, 1, proc.stderr)
        self.assertIn("symlink", proc.stderr)

    def test_mkdir_failure_is_clean_rc2(self):
        blocker = pathlib.Path(self.tmp.name) / "blocker"
        blocker.write_text("file, not a dir")
        proc = self.run_gen(
            "--out", str(blocker / "sub" / "SHA256SUMS.txt"),
            str(self.zip))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertNotIn("Traceback", proc.stderr)


    def test_empty_dir_out_and_symlink_loop_refused(self):
        # --dir "" hashed the cwd and wrote sums there; --out ""
        # silently used the default. Both refuse rc2 now.
        for args in (("--dir", ""), ("--out", "", str(self.zip))):
            proc = subprocess.run(
                [sys.executable, str(SCRIPT), *args],
                cwd=self.dir, text=True, capture_output=True,
                timeout=30)
            self.assertEqual(proc.returncode, 2, proc.stderr)
            self.assertIn("must not be empty", proc.stderr)
        self.assertFalse(self.sums.exists())
        # Symlink loop: Path.resolve() RuntimeError tracebacked.
        loop = pathlib.Path(self.tmp.name) / "loop.zip"
        loop.symlink_to(loop)
        proc = self.run_gen("--out",
                            str(pathlib.Path(self.tmp.name) / "s.txt"),
                            str(loop))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertNotIn("Traceback", proc.stderr)


    def test_glob_shaped_asset_name_refused(self):
        glob = self.dir / "*.zip"
        glob.write_bytes(b"PK glob")
        proc = self.run_gen("--dir", str(self.dir))
        self.assertEqual(proc.returncode, 2, proc.stderr)
        self.assertIn("charset", proc.stderr)
        self.assertFalse(self.sums.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)

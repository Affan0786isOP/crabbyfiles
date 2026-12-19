#!/usr/bin/env python3
"""Tests for generate-winget-manifest.py (stdlib unittest).

Run: python3 -m unittest tools.signing.test_generate_winget
 or: python3 tools/signing/test_generate_winget.py
The installer fixture is a local minimal-PE file; its hash in the
generated manifest must be the hash of those exact bytes.
"""

import hashlib
import importlib.util
import os
import struct
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location(
    "generate_winget", HERE / "generate-winget-manifest.py"
)
gen = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gen)

def make_pe(size=8192):
    """Minimal plausible PE: MZ, e_lfanew, PE sig, COFF, opt magic."""
    data = bytearray(b"\x00" * size)
    data[0:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 128)
    data[128:132] = b"PE\x00\x00"
    struct.pack_into("<HHIIIHH", data, 132, 0x8664, 1, 0, 0, 0, 240, 0x0002)
    struct.pack_into("<H", data, 152, 0x20B)
    return bytes(data)


URL = (
    "https://github.com/crabbyfiles/crabbyfiles/releases/download/"
    "v0.1.4/crabbyfiles-0.1.4-setup.exe"
)


class WingetGeneratorTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.installer = self.root / "crabbyfiles-0.1.4-setup.exe"
        self.installer.write_bytes(make_pe())
        self.digest = hashlib.sha256(self.installer.read_bytes()).hexdigest()
        self.out = self.root / "out"

    def tearDown(self):
        self.tmp.cleanup()

    def run_gen(self, *extra, version="0.1.4", url=URL, installer=None,
                out=None):
        return gen.main(
            [
                "--version", version,
                "--installer-file", str(installer or self.installer),
                "--installer-url", url,
                "--out", str(out if out is not None else self.out),
                *extra,
            ]
        )

    def manifest_dir(self):
        return (
            self.out / "manifests" / "r" / "RoshanKumarSingh"
            / "CrabbyFiles" / "0.1.4"
        )

    def test_generates_three_files_with_real_hash(self):
        self.assertEqual(self.run_gen(), 0)
        files = sorted(p.name for p in self.manifest_dir().iterdir())
        self.assertEqual(
            files,
            [
                "RoshanKumarSingh.CrabbyFiles.installer.yaml",
                "RoshanKumarSingh.CrabbyFiles.locale.en-US.yaml",
                "RoshanKumarSingh.CrabbyFiles.yaml",
            ],
        )
        installer_yaml = (
            self.manifest_dir() / "RoshanKumarSingh.CrabbyFiles.installer.yaml"
        ).read_text()
        self.assertIn(f"InstallerSha256: {self.digest.upper()}", installer_yaml)
        self.assertIn(f"InstallerUrl: '{URL}'", installer_yaml)
        self.assertIn("InstallerType: inno", installer_yaml)
        locale_yaml = (
            self.manifest_dir() / "RoshanKumarSingh.CrabbyFiles.locale.en-US.yaml"
        ).read_text()
        self.assertNotIn("zero-dependency", locale_yaml)
        self.assertNotIn("zero dependency", locale_yaml)
        # Suite-honest description: Full default stated, shell layer
        # excluded, core-only switch and unsigned status disclosed.
        self.assertIn("15 suite apps and 15 system tools (30", locale_yaml)
        self.assertNotIn("each\n  with its own Start Menu entry", locale_yaml)
        self.assertIn("Crabby Shell layer is", locale_yaml)
        self.assertIn("/TYPE=compact", locale_yaml)
        self.assertIn("unsigned", locale_yaml)
        self.assertIn("releases/tag/v0.1.4", locale_yaml)

    def test_refuses_missing_installer(self):
        self.assertEqual(
            self.run_gen(installer=self.root / "crabbyfiles-0.1.4-setup.exe.missing"),
            1,
        )
        self.assertFalse(self.manifest_dir().exists())

    def test_refuses_non_pe_and_wrong_name(self):
        zip_named_exe = self.root / "crabbyfiles-0.1.4-setup.exe"
        zip_named_exe.write_bytes(b"PK\x03\x04not-an-installer")
        self.assertEqual(self.run_gen(), 1)
        other = self.root / "setup.exe"
        other.write_bytes(b"MZfixture")
        self.assertEqual(self.run_gen(installer=other), 1)

    def test_refuses_http_and_mismatched_url(self):
        self.assertEqual(self.run_gen(url=URL.replace("https://", "http://")), 1)
        self.assertEqual(
            self.run_gen(url="https://example.invalid/other-setup.exe"), 1
        )

    def test_sha256sums_cross_check(self):
        sums = self.root / "SHA256SUMS.txt"
        sums.write_text(f"{self.digest}  crabbyfiles-0.1.4-setup.exe\n")
        self.assertEqual(self.run_gen("--sha256sums", str(sums)), 0)
        sums.write_text(f"{'0' * 64}  crabbyfiles-0.1.4-setup.exe\n")
        self.assertEqual(self.run_gen("--sha256sums", str(sums)), 1)
        sums.write_text(f"{self.digest}  something-else.zip\n")
        self.assertEqual(self.run_gen("--sha256sums", str(sums)), 1)

    def test_repo_version_cross_check(self):
        repo = self.root / "repo"
        (repo / "crates" / "app").mkdir(parents=True)
        (repo / "packaging" / "windows").mkdir(parents=True)
        (repo / "crates" / "app" / "Cargo.toml").write_text(
            '[package]\nname = "crabbyfiles"\nversion = "0.1.3"\n'
        )
        (repo / "packaging" / "windows" / "crabbyfiles.iss").write_text(
            '#define AppVersion "0.1.3"\n'
        )
        # Repo says 0.1.3, --version says 0.1.4: refuse.
        self.assertEqual(self.run_gen("--repo-root", str(repo)), 1)

    def test_repeated_flags_refused_rc2(self):
        # Repeated flags used to last-win silently (e.g. a second
        # --version/--out generated a manifest for the wrong one).
        for extra in (
            ("--version", "0.1.4"),
            ("--out", str(self.out)),
            ("--sha256sums", "a", "--sha256sums", "b"),
            ("--versio", "0.1.4"),
        ):
            with self.assertRaises(SystemExit) as ctx:
                self.run_gen(*extra)
            self.assertEqual(ctx.exception.code, 2, extra)
        self.assertFalse(self.out.exists())

    def test_refuses_symlinked_manifest_destination(self):
        # write_text used to follow the link and overwrite the target.
        victim = self.root / "victim.txt"
        victim.write_text("VICTIM\n")
        self.manifest_dir().mkdir(parents=True)
        (self.manifest_dir() / "RoshanKumarSingh.CrabbyFiles.yaml").symlink_to(
            victim
        )
        self.assertEqual(self.run_gen(), 1)
        self.assertEqual(victim.read_text(), "VICTIM\n")
        # Preflighted: no sibling manifest was written either.
        self.assertEqual(
            [p.name for p in self.manifest_dir().iterdir()],
            ["RoshanKumarSingh.CrabbyFiles.yaml"],
        )

    def test_refuses_symlinked_out_component(self):
        victim_dir = self.root / "victim-dir"
        victim_dir.mkdir()
        link = self.root / "link-out"
        link.symlink_to(victim_dir, target_is_directory=True)
        self.assertEqual(self.run_gen(out=link), 1)
        self.assertEqual(list(victim_dir.iterdir()), [])

    def test_refuses_system_and_spelled_out(self):
        for bad in ("/etc/winget-out", "//etc/winget-out",
                    str(self.root / ".." / "out"), "/"):
            self.assertEqual(self.run_gen(out=bad), 1, bad)
        self.assertFalse(self.out.exists())

    def test_bounded_input_reads(self):
        # A fifo --sha256sums used to hang the generator forever;
        # an oversized or non-UTF-8 sums file loaded whole /
        # tracebacked. All refuse rc1 now, nothing written.
        sums = self.root / "SHA256SUMS.txt"
        sums.write_bytes(b"x" * (gen.MAX_TEXT_BYTES + 1))
        self.assertEqual(self.run_gen("--sha256sums", str(sums)), 1)
        sums.write_bytes(b"\xff\xfe not utf-8\n")
        self.assertEqual(self.run_gen("--sha256sums", str(sums)), 1)
        if hasattr(os, "mkfifo"):
            sums.unlink()
            os.mkfifo(sums)
            self.assertEqual(self.run_gen("--sha256sums", str(sums)), 1)
        self.assertFalse(self.out.exists())
        # Same for the repo version inputs.
        repo = self.root / "repo"
        (repo / "crates" / "app").mkdir(parents=True)
        (repo / "packaging" / "windows").mkdir(parents=True)
        (repo / "crates" / "app" / "Cargo.toml").write_bytes(
            b"x" * (gen.MAX_TEXT_BYTES + 1)
        )
        (repo / "packaging" / "windows" / "crabbyfiles.iss").write_text(
            '#define AppVersion "0.1.4"\n'
        )
        self.assertEqual(self.run_gen("--repo-root", str(repo)), 1)
        self.assertFalse(self.out.exists())

    def test_url_injection_and_credential_leak_refused(self):
        base = "https://github.com/x/crabbyfiles-0.1.4-setup.exe"
        for bad in (
            "https://user:pass@github.com/x/crabbyfiles-0.1.4-setup.exe",
            "https://user@github.com/x/crabbyfiles-0.1.4-setup.exe",
            base + "?token=secret",
            base + "#frag",
            base + " \nInstallerSha256: " + "0" * 64,
            " https://github.com/x/crabbyfiles-0.1.4-setup.exe",
            "https://github.com/x/../crabbyfiles-0.1.4-setup.exe",
            "https://github.com//crabbyfiles-0.1.4-setup.exe",
            "https://github.com/x/%63rabbyfiles-0.1.4-setup.exe",
            "https://gith\u00fcb.com/x/crabbyfiles-0.1.4-setup.exe",
            "https://github.com:99999/x/crabbyfiles-0.1.4-setup.exe",
            "https://github.com\\@evil.example/x/crabbyfiles-0.1.4-setup.exe",
            base + "'",
        ):
            self.assertEqual(self.run_gen(url=bad), 1, bad)
        self.assertFalse(self.out.exists())

    def test_version_trailing_dot_hyphen_refused(self):
        for bad in ("0.1.4-", "0.1.4.", "0.1.4-rc.", "0.1.4-rc..1",
                    "0.1.4--rc", " 0.1.4", "0.1.4 ", "v0.1.4"):
            self.assertEqual(self.run_gen(version=bad), 1, bad)
        self.assertFalse(self.out.exists())

    def test_pe_sanity_beyond_mz_magic(self):
        for blob in (b"MZ", b"MZ" + b"x" * 8192,
                     make_pe()[:300]):
            self.installer.write_bytes(blob)
            self.assertEqual(self.run_gen(), 1, blob[:8])
        # Corrupt the PE signature / machine in an otherwise
        # right-sized file.
        data = bytearray(make_pe()); data[128:132] = b"PX\x00\x00"
        self.installer.write_bytes(bytes(data))
        self.assertEqual(self.run_gen(), 1)
        data = bytearray(make_pe())
        struct.pack_into("<H", data, 132, 0x1234)
        self.installer.write_bytes(bytes(data))
        self.assertEqual(self.run_gen(), 1)
        self.assertFalse(self.out.exists())

    def test_sha256sums_strict_lines_and_duplicates(self):
        sums = self.root / "SHA256SUMS.txt"
        good = f"{self.digest}  crabbyfiles-0.1.4-setup.exe\n"
        for text in (
            good + f"{'0' * 64}  crabbyfiles-0.1.4-setup.exe\n",
            good + good,
            f"{self.digest}  crabbyfiles-0.1.4-setup.exe extra\n",
            f"{self.digest} **crabbyfiles-0.1.4-setup.exe\n",
            f"{self.digest}  sub/crabbyfiles-0.1.4-setup.exe\n",
            f"{self.digest} crabbyfiles-0.1.4-setup.exe\n",
            "not-a-hash  crabbyfiles-0.1.4-setup.exe\n",
        ):
            sums.write_text(text)
            self.assertEqual(
                self.run_gen("--sha256sums", str(sums)), 1, text)
        # Binary-marker separator stays valid.
        sums.write_text(
            f"{self.digest} *crabbyfiles-0.1.4-setup.exe\n")
        self.assertEqual(self.run_gen("--sha256sums", str(sums)), 0)

    def test_hardlinked_manifest_not_written_through(self):
        victim = self.root / "victim.yaml"
        victim.write_text("VICTIM\n")
        self.manifest_dir().mkdir(parents=True)
        dest = self.manifest_dir() / "RoshanKumarSingh.CrabbyFiles.yaml"
        os.link(victim, dest)
        self.assertEqual(self.run_gen(), 0)
        self.assertEqual(victim.read_text(), "VICTIM\n")
        self.assertIn("PackageIdentifier", dest.read_text())

    def test_regeneration_over_regular_files_still_works(self):
        self.assertEqual(self.run_gen(), 0)
        self.assertEqual(self.run_gen(), 0)


    def test_wrong_arch_dll_and_truncated_sections_refused(self):
        # Manifest declares x64: ARM64/x86 PEs, a DLL, and a
        # section table that does not fit must all refuse.
        for mutate in (
                lambda d: struct.pack_into("<H", d, 132, 0xAA64),
                lambda d: struct.pack_into("<H", d, 132, 0x014C),
                lambda d: struct.pack_into("<H", d, 150, 0x2002),
                lambda d: struct.pack_into("<H", d, 150, 0x0000)):
            data = bytearray(make_pe())
            mutate(data)
            self.installer.write_bytes(bytes(data))
            self.assertEqual(self.run_gen(), 1)
        # 96 sections' table does not fit a 4096-byte file.
        data = bytearray(make_pe(4096))
        struct.pack_into("<H", data, 134, 96)
        self.installer.write_bytes(bytes(data))
        self.assertEqual(self.run_gen(), 1)
        self.assertFalse(self.out.exists())

    def test_empty_optional_args_do_not_skip_cross_checks(self):
        for extra in (("--sha256sums", ""), ("--repo-root", "")):
            self.assertEqual(self.run_gen(*extra), 1, extra)
        self.assertEqual(self.run_gen(out=""), 1)
        self.assertFalse(self.out.exists())


if __name__ == "__main__":
    unittest.main()

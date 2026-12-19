#!/usr/bin/env python3
"""Tests for validate-store-listing.py (stdlib unittest)."""
import copy
import importlib.util
import json
import struct
import tempfile
import unittest
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location(
    "validate_store_listing", HERE / "validate-store-listing.py")
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)


def write_png(path, w, h):
    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    raw = b"".join(b"\x00" + b"\x00" * (w * 4) for _ in range(h))
    Path(path).parent.mkdir(parents=True, exist_ok=True)
    Path(path).write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
                           + chunk(b"IDAT", zlib.compress(raw))
                           + chunk(b"IEND", b""))


class ListingTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self.tmp.name)
        write_png(self.repo / "shot.png", 1600, 900)
        write_png(self.repo / "logo.png", 300, 300)
        write_png(self.repo / "icon.png", 512, 512)
        self.listing = {
            "app_name": "CrabbyFiles",
            "publisher_display_name": "CrabbyFiles",
            "category": "Productivity",
            "privacy_url": "https://crabbyfiles.com/privacy",
            "support_url": "https://crabbyfiles.com",
            "support_email": "hello@crabbyfiles.com",
            "short_description": "short",
            "description": "long",
            "features": ["one"],
            "keywords": ["files"],
            "capabilities": ["runFullTrust", "privateNetworkClientServer"],
            "collects_personal_information": False,
            "advertising": False,
            "in_app_purchases": False,
            "screenshots": ["shot.png"],
            "icons": {"store_logo_300": "logo.png",
                      "app_icon_512": "icon.png"},
        }

    def tearDown(self):
        self.tmp.cleanup()

    def problems(self, mutate=None):
        listing = copy.deepcopy(self.listing)
        if mutate:
            mutate(listing)
        return mod.validate(listing, repo=self.repo)

    def test_valid_listing_passes(self):
        self.assertEqual(self.problems(), [])

    def test_undersized_screenshot_flagged(self):
        write_png(self.repo / "shot.png", 1280, 820)
        self.assertTrue(any("1366x768" in p for p in self.problems()))

    def test_missing_screenshot_flagged(self):
        probs = self.problems(lambda l: l.update(screenshots=["nope.png"]))
        self.assertTrue(any("missing" in p for p in probs))

    def test_http_privacy_url_flagged(self):
        probs = self.problems(
            lambda l: l.update(privacy_url="http://crabbyfiles.com/privacy"))
        self.assertTrue(any("https" in p for p in probs))

    def test_telemetry_declaration_flagged(self):
        probs = self.problems(
            lambda l: l.update(collects_personal_information=True))
        self.assertTrue(any("PRIVACY" in p for p in probs))

    def test_extra_capability_flagged(self):
        probs = self.problems(
            lambda l: l.update(capabilities=["runFullTrust", "location"]))
        self.assertTrue(any("capabilities" in p for p in probs))

    def test_wrong_logo_size_flagged(self):
        write_png(self.repo / "logo.png", 256, 256)
        self.assertTrue(any("300x300" in p for p in self.problems()))

    def test_keyword_and_feature_limits(self):
        probs = self.problems(lambda l: l.update(keywords=["x" * 31] * 8))
        self.assertTrue(any("keywords" in p for p in probs))

    def test_repo_listing_only_screenshot_size_gap(self):
        # The shipped draft is honest: everything passes except
        # the known screenshot-size recapture gap. If this test
        # starts failing on other problems, fix the listing; if
        # screenshots are recaptured >=1366x768, update this test
        # to assert no problems.
        listing = json.loads((HERE / "listing.json").read_text())
        probs = mod.validate(listing)
        self.assertTrue(probs, "expected the known screenshot-size gap")
        self.assertTrue(all("1366x768" in p for p in probs), probs)

    def test_type_confusion_is_listed_not_traceback_or_pass(self):
        # A string features/keywords value iterates per character
        # and used to pass the count limits; non-string scalars
        # and a non-object listing crashed with tracebacks.
        for mutate in (
                lambda l: l.update(features="x" * 15),
                lambda l: l.update(keywords="files"),
                lambda l: l.update(app_name=123),
                lambda l: l.update(icons=["logo.png"]),
                lambda l: l.update(screenshots=[123]),
                lambda l: l.update(capabilities="runFullTrust")):
            self.assertTrue(self.problems(mutate))
        self.assertTrue(mod.validate(["not", "an", "object"],
                                     repo=self.repo))

    def test_asset_paths_must_stay_in_repo(self):
        outside = self.repo.parent / (self.repo.name + "-outside.png")
        write_png(outside, 1600, 900)
        self.addCleanup(outside.unlink, missing_ok=True)
        for shot in (str(outside), "../" + outside.name):
            probs = self.problems(
                lambda l, s=shot: l.update(screenshots=[s]))
            self.assertTrue(any("escapes the repo" in p
                                for p in probs), probs)
        # A symlink inside the repo pointing out is an escape too.
        (self.repo / "linked.png").symlink_to(outside)
        probs = self.problems(
            lambda l: l.update(screenshots=["linked.png"]))
        self.assertTrue(any("escapes the repo" in p for p in probs))

    def test_fake_and_truncated_png_rejected(self):
        shot = self.repo / "shot.png"
        # Signature + dimensions only, no IHDR/IDAT/IEND.
        shot.write_bytes(b"\x89PNG\r\n\x1a\n" + b"JUNKJUNK"
                         + struct.pack(">II", 1600, 900))
        self.assertTrue(any("not a PNG" in p for p in self.problems()))
        # Structurally valid but truncated before IEND, and a
        # valid PNG with trailing bytes, are not PNGs either.
        write_png(shot, 1600, 900)
        data = shot.read_bytes()
        shot.write_bytes(data[:-12])
        self.assertTrue(any("not a PNG" in p for p in self.problems()))
        shot.write_bytes(data + b"trailing")
        self.assertTrue(any("not a PNG" in p for p in self.problems()))
        # Corrupted chunk CRC.
        bad = bytearray(data)
        bad[-13] ^= 0xFF
        shot.write_bytes(bytes(bad))
        self.assertTrue(any("not a PNG" in p for p in self.problems()))

    def test_duplicate_screenshots_and_secret_echo(self):
        probs = self.problems(
            lambda l: l.update(screenshots=["shot.png", "shot.png"]))
        self.assertTrue(any("duplicates" in p for p in probs))
        secret = "s3cr3t-value-that-must-not-print"
        probs = self.problems(lambda l: l.update(
            keywords=[secret + "x" * 40],
            privacy_url="https://" + secret + " invalid"))
        self.assertTrue(probs)
        self.assertNotIn(secret, "\n".join(probs))


    def test_invalid_png_fields_alias_and_bad_url(self):
        # CRC-valid IHDR with impossible fields + empty IDAT.
        def chunk(tag, data):
            return (struct.pack(">I", len(data)) + tag + data
                    + struct.pack(
                        ">I", zlib.crc32(tag + data) & 0xFFFFFFFF))
        ihdr = struct.pack(">IIBBBBB", 1600, 900, 99, 99, 99, 99, 99)
        (self.repo / "shot.png").write_bytes(
            b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", b"") + chunk(b"IEND", b""))
        self.assertTrue(any("not a PNG" in p for p in self.problems()))
        write_png(self.repo / "shot.png", 1600, 900)
        # Same file under two spellings is one screenshot.
        probs = self.problems(lambda l: l.update(
            screenshots=["shot.png", "./shot.png"]))
        self.assertTrue(any("duplicates" in p for p in probs), probs)
        for bad_url in ("https://../privacy",
                        "https://example.com:99999/privacy",
                        "https://-bad-.example.com/privacy"):
            probs = self.problems(
                lambda l, u=bad_url: l.update(privacy_url=u))
            self.assertTrue(any("privacy_url" in p for p in probs),
                            bad_url)

    def test_duplicate_and_deep_json_are_clean_failures(self):
        path = self.repo / "listing.json"
        path.write_text('{"app_name": "x", "app_name": "y"}')
        self.assertEqual(mod.main(["validate", str(path)]), 1)
        path.write_text("[" * 100000 + "]" * 100000)
        self.assertEqual(mod.main(["validate", str(path)]), 1)


if __name__ == "__main__":
    unittest.main()

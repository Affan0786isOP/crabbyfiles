#!/usr/bin/env python3
"""Seeded false-ready regressions for app_manifest.py (proof round 15b).

Every case here passed (or crashed) on the pre-15b checker while the
website/listing facts were stale, wrong, or fabricated; each was
demonstrated against the old code before the fix. Offline, stdlib
only. Run: python3 tools/app-manifest/test_app_manifest.py
"""
import copy
import importlib.util
import os
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location(
    "app_manifest", HERE / "app_manifest.py")
am = importlib.util.module_from_spec(spec)
spec.loader.exec_module(am)

REAL, LOAD_ERRORS = am.load_manifests()
README = (am.ROOT / "README.md").read_text(encoding="utf-8")
CATALOG = (am.ROOT / "packaging/suite-apps.tsv").read_text(encoding="utf-8")


def mutated(slug, fn):
    manifests = copy.deepcopy(REAL)
    fn(manifests[slug][1], manifests)
    errors, _warnings = am.validate(manifests)
    return errors


class RealTree(unittest.TestCase):
    def test_real_tree_is_clean(self):
        self.assertEqual(LOAD_ERRORS, [])
        self.assertEqual(len(REAL), 19)
        errors, warnings = am.validate(copy.deepcopy(REAL))
        self.assertEqual((errors, warnings), ([], []))
        self.assertEqual(am.check_readme_table(REAL, README), [])
        self.assertEqual(am.check_suite_catalog(REAL, CATALOG), [])


class ScreenshotsAndIcon(unittest.TestCase):
    def test_screenshots_repo_root(self):
        errors = mutated("archive", lambda m, _a: m["website"].update(
            screenshots_dir="."))
        self.assertTrue(any("screenshots_dir" in e for e in errors), errors)

    def test_screenshots_other_apps_gallery(self):
        errors = mutated("archive", lambda m, a: m["website"].update(
            screenshots_dir=a["pdf"][1]["website"]["screenshots_dir"]))
        self.assertTrue(any("already claimed" in e for e in errors), errors)

    def test_screenshots_missing_is_error_not_warning(self):
        errors = mutated("archive", lambda m, _a: m["website"].update(
            screenshots_dir="screenshots/apps/no-such-app"))
        self.assertTrue(any("screenshots_dir" in e for e in errors), errors)

    def test_icon_other_apps_icon(self):
        errors = mutated("archive", lambda m, a: m["app"].update(
            icon_master=a["pdf"][1]["app"]["icon_master"]))
        self.assertTrue(any("already claimed" in e for e in errors), errors)

    def test_icon_noncanonical_alias_path(self):
        errors = mutated("archive", lambda m, _a: m["app"].update(
            icon_master="assets/icons/../icons/suite/crabby-archive.svg"))
        self.assertTrue(any("icon_master" in e for e in errors), errors)

    def test_crate_alias_path(self):
        errors = mutated("archive", lambda m, _a: m["binary"].update(
            crate_path="crates/./crabby-archive"))
        self.assertTrue(any("crate_path" in e for e in errors), errors)

    def test_nul_path_is_error_not_crash(self):
        errors = mutated("archive", lambda m, _a: m["website"].update(
            screenshots_dir="screenshots/apps/ar\x00chive"))
        self.assertTrue(any("screenshots_dir" in e for e in errors), errors)

    def test_accent_duplicate_and_lowercase(self):
        errors = mutated("archive", lambda m, a: m["app"].update(
            accent=a["pdf"][1]["app"]["accent"]))
        self.assertTrue(any("accent" in e for e in errors), errors)
        errors = mutated("archive", lambda m, _a: m["app"].update(
            accent=m["app"]["accent"].lower()))
        self.assertTrue(any("accent" in e for e in errors), errors)


class CopyMasking(unittest.TestCase):
    def test_pitch_bidi_and_padding(self):
        errors = mutated("archive", lambda m, _a: m["app"].update(
            pitch="  Fast\u202earchive tool for everyone!!  "))
        self.assertTrue(any("pitch" in e for e in errors), errors)

    def test_pitch_markdown_link_injection(self):
        errors = mutated("archive", lambda m, _a: m["app"].update(
            pitch="Fast archive tool [free](https://example.invalid) now"))
        self.assertTrue(any("pitch" in e for e in errors), errors)

    def test_blank_short_description(self):
        errors = mutated("archive", lambda m, _a: m["listing"].update(
            short_description=" "))
        self.assertTrue(any("short_description" in e for e in errors), errors)

    def test_keywords_case_blank_duplicates(self):
        errors = mutated("archive", lambda m, _a: m["listing"].update(
            keywords=["Zip", "zip", " ", ""]))
        self.assertTrue(any("keyword" in e for e in errors), errors)

    def test_name_trailing_space_spoof(self):
        errors = mutated("archive", lambda m, _a: m["app"].update(
            name="Crabby Archive "))
        self.assertTrue(any("name" in e for e in errors), errors)

    def test_padded_long_description(self):
        def fn(m, _a):
            m["listing"]["long_description_status"] = "hand-written"
            m["listing"]["long_description"] = "word " * 50
        errors = mutated("archive", fn)
        self.assertTrue(any("distinct words" in e for e in errors), errors)

    def test_placeholder_honest_limit(self):
        errors = mutated("archive", lambda m, _a: m["limits"].update(
            honest_limits=["Not released.", "not released. "]))
        self.assertTrue(any("honest_limits" in e for e in errors), errors)

    def test_platform_order_shuffle(self):
        errors = mutated("archive", lambda m, _a: m["platforms"].update(
            targets=["macos", "windows"]))
        self.assertTrue(any("canonical order" in e for e in errors), errors)


class ReadmeMasking(unittest.TestCase):
    ROW = next(line for line in README.splitlines(keepends=True)
               if "/apps/archive)" in line)

    def test_row_hidden_in_html_comment(self):
        masked = README.replace(self.ROW, "<!--\n" + self.ROW + "-->\n")
        errors = am.check_readme_table(REAL, masked)
        self.assertTrue(any("no app-table row" in e for e in errors), errors)

    def test_row_hidden_in_code_fence(self):
        masked = README.replace(self.ROW, "```\n" + self.ROW + "```\n")
        errors = am.check_readme_table(REAL, masked)
        self.assertTrue(any("no app-table row" in e for e in errors), errors)

    def test_row_alt_text_and_onerror_injection(self):
        masked = README.replace(
            'crabby-archive.svg" width="28" alt=""',
            'crabby-archive.svg" width="28" alt="Crabby PDF" onerror="x"')
        errors = am.check_readme_table(REAL, masked)
        self.assertTrue(errors)

    def test_malformed_extra_row_not_ignored(self):
        errors = am.check_readme_table(
            REAL, README + "| <img src=\"x.svg\"> | **Fake** | row |\n")
        self.assertTrue(any("malformed" in e for e in errors), errors)


class CatalogClaims(unittest.TestCase):
    def test_duplicate_binary_extra_row(self):
        extra = ("zzz\tcrabby-archive\tZ\tapps\tX\tc\tfalse\tG\t\tk\t\t"
                 "crabby-archive\tfalse\n")
        errors = am.check_suite_catalog(REAL, CATALOG + extra)
        self.assertTrue(any("claimed by both" in e for e in errors), errors)

    def test_blank_binary_extra_row(self):
        extra = "zzz\t\tZ\tapps\tX\tc\tfalse\tG\t\tk\t\t\tfalse\n"
        errors = am.check_suite_catalog(REAL, CATALOG + extra)
        self.assertTrue(any("whitespace-free" in e for e in errors), errors)


class TempTree(unittest.TestCase):
    """Fixtures needing a synthetic repo root (svg, entry point, links)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.old_root, self.old_apps = am.ROOT, am.APPS_DIR
        am.ROOT = self.root
        am.APPS_DIR = self.root / "apps"

    def tearDown(self):
        am.ROOT, am.APPS_DIR = self.old_root, self.old_apps
        self.tmp.cleanup()

    def manifest(self, icon_text, shots=("-light.png", "-dark.png",
                                         "-glass.png")):
        crate = self.root / "crates/crabby-x"
        (crate / "src").mkdir(parents=True)
        (crate / "src/main.rs").write_text("fn main() {}\n")
        (crate / "Cargo.toml").write_text(
            '[package]\nname = "crabby-x"\nversion = "0.1.0"\n')
        icon = self.root / "assets/icons/crabby-x.svg"
        icon.parent.mkdir(parents=True)
        icon.write_text(icon_text)
        gallery = self.root / "screenshots/apps/x"
        gallery.mkdir(parents=True)
        for name in shots:
            (gallery / ("x" + name)).write_bytes(b"\x89PNG")
        m = copy.deepcopy(REAL["archive"][1])
        m["app"].update(name="Crabby X", slug="x", accent="#112233",
                        icon_master="assets/icons/crabby-x.svg")
        m["binary"].update(package_id="crabby-x",
                           crate_path="crates/crabby-x",
                           crate_name="crabby-x", binary_name="crabby-x")
        m["website"].update(path="/apps/x",
                            screenshots_dir="screenshots/apps/x")
        m["listing"].update(page_url="https://crabbyfiles.com/apps/x")
        m["release"].update(tag_prefix="x-v", update_channel="x-stable",
                            current_version="0.1.0")
        return {"x": (self.root / "apps/x/app.toml", m)}

    GOOD_SVG = ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">'
                '<rect x="2" y="2" width="60" height="60"/></svg>')

    def test_good_temp_manifest_passes(self):
        errors, _ = am.validate(self.manifest(self.GOOD_SVG))
        self.assertEqual(errors, [])

    def test_script_bearing_icon_refused(self):
        svg = self.GOOD_SVG.replace(
            "</svg>", "<script>alert(1)</script></svg>")
        errors, _ = am.validate(self.manifest(svg))
        self.assertTrue(any("script" in e for e in errors), errors)

    def test_non_svg_icon_refused(self):
        errors, _ = am.validate(self.manifest("<html>not an icon</html>"))
        self.assertTrue(any("icon_master" in e for e in errors), errors)

    def test_screenshots_missing_glass_trio(self):
        errors, _ = am.validate(self.manifest(
            self.GOOD_SVG, shots=("-light.png", "-dark.png")))
        self.assertTrue(any("trio" in e for e in errors), errors)

    def test_entry_point_required_features_not_default(self):
        manifests = self.manifest(self.GOOD_SVG)
        cargo = self.root / "crates/crabby-x/Cargo.toml"
        cargo.write_text(
            '[package]\nname = "crabby-x"\nversion = "0.1.0"\n'
            '[[bin]]\nname = "crabby-x"\npath = "src/main.rs"\n'
            'required-features = ["never-default"]\n'
            '[features]\nnever-default = []\n')
        errors = am.check_entry_points(manifests)
        self.assertTrue(any("required-features" in e for e in errors),
                        errors)

    def test_symlinked_manifest_refused(self):
        app = self.root / "apps/x"
        app.mkdir(parents=True)
        outside = self.root / "outside.toml"
        outside.write_text('schema_version = 1\n')
        os.symlink(outside, app / "app.toml")
        manifests, errors = am.load_manifests()
        self.assertEqual(manifests, {})
        self.assertTrue(any("symlinked" in e for e in errors), errors)

    def test_hardlinked_generated_refused(self):
        manifests = self.manifest(self.GOOD_SVG)
        out = self.root / "apps/x/generated"
        out.mkdir(parents=True)
        for name, content in am.generated_files(manifests["x"][1]).items():
            (out / name).write_text(content)
        self.assertEqual(am.check_generated(manifests), [])
        os.link(out / "website-page.json", self.root / "alias.json")
        errors = am.check_generated(manifests)
        self.assertTrue(any("hardlinked" in e for e in errors), errors)
        problem = am.check_generate_destination(
            "x", ["website-page.json", "listing-metadata.json"])
        self.assertTrue(problem and "hardlinked" in problem, problem)


if __name__ == "__main__":
    unittest.main(argv=[sys.argv[0], "-v"])

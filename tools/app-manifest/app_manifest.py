#!/usr/bin/env python3
"""Validate Crabby standalone-app manifests and generate per-app data.

Stdlib only (tomllib). Schema: docs/APP_MANIFEST.md

Usage (from repo root):
    python3 tools/app-manifest/app_manifest.py check
    python3 tools/app-manifest/app_manifest.py generate files
    python3 tools/app-manifest/app_manifest.py summary

`check` validates every apps/<slug>/app.toml and exits non-zero on any
error. `generate <slug>` writes apps/<slug>/generated/website-page.json
and listing-metadata.json. `summary` prints a one-line-per-app table.
"""
import json
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
APPS_DIR = ROOT / "apps"

CATEGORIES = {
    "file-manager", "web-browser", "email", "document-viewer", "archiver",
    "terminal", "graphics", "notes", "media-player", "office-suite",
    "calendar", "image-viewer", "text-editor", "system-monitor", "backup",
    "app-store", "calculator", "clock", "clipboard",
}
PLATFORMS = {"windows", "linux", "macos"}
SLUG_RE = re.compile(r"^[a-z][a-z0-9-]*$")
ACCENT_RE = re.compile(r"^#[0-9A-Fa-f]{6}$")
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+$")

# section -> required keys
REQUIRED = {
    "app": ["name", "slug", "tier", "pitch", "category", "accent", "icon_master"],
    "binary": ["package_id", "crate_path", "crate_name", "binary_name"],
    "associations": ["status", "extensions", "mime_types", "default_for"],
    "platforms": ["targets", "status"],
    "listing": ["short_description", "long_description_status", "keywords",
                "license", "homepage", "page_url", "support_url"],
    "website": ["path", "screenshots_dir", "page_status"],
    "release": ["version_source", "current_version", "update_channel", "tag_prefix"],
    "limits": ["honest_limits"],
    "owner": ["todo"],
}


def load_manifests():
    manifests = {}
    for path in sorted(APPS_DIR.glob("*/app.toml")):
        with open(path, "rb") as fh:
            manifests[path.parent.name] = (path, tomllib.load(fh))
    return manifests


def crate_field(crate_path, field):
    """Read name/version from a crate's [package] table (simple, no deps)."""
    cargo = ROOT / crate_path / "Cargo.toml"
    if not cargo.is_file():
        return None
    with open(cargo, "rb") as fh:
        return tomllib.load(fh).get("package", {}).get(field)


def validate(manifests):
    errors, warnings = [], []
    seen_slugs = {}
    for dirname, (path, m) in manifests.items():
        tag = f"apps/{dirname}/app.toml"
        if m.get("schema_version") != 1:
            errors.append(f"{tag}: schema_version must be 1")
        for section, keys in REQUIRED.items():
            if section not in m:
                errors.append(f"{tag}: missing [{section}]")
                continue
            for key in keys:
                if key not in m[section]:
                    errors.append(f"{tag}: missing {section}.{key}")
        app = m.get("app", {})
        slug = app.get("slug", "")
        if not SLUG_RE.match(slug or ""):
            errors.append(f"{tag}: slug {slug!r} must match {SLUG_RE.pattern}")
        if slug != dirname:
            errors.append(f"{tag}: slug {slug!r} != directory {dirname!r}")
        if slug in seen_slugs:
            errors.append(f"{tag}: duplicate slug {slug!r} (also {seen_slugs[slug]})")
        seen_slugs[slug] = tag
        if app.get("tier") not in (1, 2, 3):
            errors.append(f"{tag}: tier must be 1, 2 or 3, got {app.get('tier')!r}")
        if not app.get("name", "").startswith("Crabby "):
            errors.append(f"{tag}: name must follow 'Crabby X', got {app.get('name')!r}")
        pitch = app.get("pitch", "")
        if not (20 <= len(pitch) <= 160):
            errors.append(f"{tag}: pitch length {len(pitch)} outside 20..160")
        if app.get("category") not in CATEGORIES:
            errors.append(f"{tag}: unknown category {app.get('category')!r}")
        if not ACCENT_RE.match(app.get("accent", "")):
            errors.append(f"{tag}: accent must be #RRGGBB, got {app.get('accent')!r}")
        icon = app.get("icon_master", "")
        if not (ROOT / icon).is_file():
            errors.append(f"{tag}: icon_master not found: {icon}")

        binary = m.get("binary", {})
        if binary.get("package_id") != f"crabby-{slug}":
            errors.append(f"{tag}: package_id must be crabby-{slug}, "
                          f"got {binary.get('package_id')!r}")
        if binary.get("binary_name") != binary.get("package_id"):
            errors.append(f"{tag}: binary_name must equal package_id")
        crate_path = binary.get("crate_path", "")
        if not (ROOT / crate_path).is_dir():
            errors.append(f"{tag}: crate_path not found: {crate_path}")
        else:
            actual_name = crate_field(crate_path, "name")
            if actual_name != binary.get("crate_name"):
                errors.append(f"{tag}: crate_name {binary.get('crate_name')!r} "
                              f"!= {crate_path}/Cargo.toml name {actual_name!r}")
            actual_version = crate_field(crate_path, "version")
            declared = m.get("release", {}).get("current_version")
            if actual_version != declared:
                errors.append(f"{tag}: release.current_version {declared!r} "
                              f"!= crate version {actual_version!r}")

        targets = m.get("platforms", {}).get("targets", [])
        if not targets or not set(targets) <= PLATFORMS:
            errors.append(f"{tag}: platforms.targets must be a non-empty subset "
                          f"of {sorted(PLATFORMS)}")
        website = m.get("website", {})
        if website.get("path") != f"/apps/{slug}":
            errors.append(f"{tag}: website.path must be /apps/{slug}")
        shots = website.get("screenshots_dir", "")
        if not (ROOT / shots).is_dir():
            warnings.append(f"{tag}: screenshots_dir not found yet: {shots}")
        release = m.get("release", {})
        if not SEMVER_RE.match(release.get("current_version", "")):
            errors.append(f"{tag}: current_version must be semver X.Y.Z")
        if release.get("tag_prefix") != f"{slug}-v":
            errors.append(f"{tag}: tag_prefix must be {slug}-v")
        if release.get("update_channel") != f"{slug}-stable":
            errors.append(f"{tag}: update_channel must be {slug}-stable")
        if not m.get("limits", {}).get("honest_limits"):
            errors.append(f"{tag}: limits.honest_limits must be non-empty "
                          "(every app states its limits)")
        for ext in m.get("associations", {}).get("extensions", []):
            if ext.startswith(".") or ext != ext.lower():
                errors.append(f"{tag}: extension {ext!r} must be lowercase, no dot")
    return errors, warnings


def website_page_data(m):
    app, binary = m["app"], m["binary"]
    return {
        "generated_from": f"apps/{app['slug']}/app.toml",
        "name": app["name"],
        "slug": app["slug"],
        "tier": app["tier"],
        "pitch": app["pitch"],
        "category": app["category"],
        "accent": app["accent"],
        "icon_master": app["icon_master"],
        "path": m["website"]["path"],
        "page_status": m["website"]["page_status"],
        "screenshots_dir": m["website"]["screenshots_dir"],
        "platforms": m["platforms"]["targets"],
        "platform_status": m["platforms"]["status"],
        "version": m["release"]["current_version"],
        "package_id": binary["package_id"],
        "honest_limits": m["limits"]["honest_limits"],
        "long_description_status": m["listing"]["long_description_status"],
    }


def listing_metadata(m):
    app, binary = m["app"], m["binary"]
    return {
        "generated_from": f"apps/{app['slug']}/app.toml",
        "name": app["name"],
        "package_id": binary["package_id"],
        "crate_name": binary["crate_name"],
        "version": m["release"]["current_version"],
        "tag_prefix": m["release"]["tag_prefix"],
        "update_channel": m["release"]["update_channel"],
        "short_description": m["listing"]["short_description"],
        "long_description_status": m["listing"]["long_description_status"],
        "keywords": m["listing"]["keywords"],
        "category": app["category"],
        "license": m["listing"]["license"],
        "homepage": m["listing"]["homepage"],
        "page_url": m["listing"]["page_url"],
        "support_url": m["listing"]["support_url"],
        "platforms": m["platforms"]["targets"],
        "file_associations": {
            "status": m["associations"]["status"],
            "extensions": m["associations"]["extensions"],
            "mime_types": m["associations"]["mime_types"],
            "default_for": m["associations"]["default_for"],
        },
        "icon_master": app["icon_master"],
        "honest_limits": m["limits"]["honest_limits"],
        "owner_todo": m["owner"]["todo"],
    }


def main(argv):
    cmd = argv[1] if len(argv) > 1 else "check"
    manifests = load_manifests()
    if not manifests:
        print("no manifests found under apps/*/app.toml", file=sys.stderr)
        return 1
    errors, warnings = validate(manifests)
    for w in warnings:
        print(f"WARN  {w}")
    if cmd == "check":
        for e in errors:
            print(f"ERROR {e}")
        tiers = {t: sum(1 for _, m in manifests.values() if m["app"]["tier"] == t)
                 for t in (1, 2, 3)}
        print(f"checked {len(manifests)} manifests "
              f"(tier1={tiers[1]} tier2={tiers[2]} tier3={tiers[3]}): "
              f"{len(errors)} errors, {len(warnings)} warnings")
        return 1 if errors else 0
    if errors:
        for e in errors:
            print(f"ERROR {e}")
        print("refusing to generate from invalid manifests", file=sys.stderr)
        return 1
    if cmd == "summary":
        for slug, (_, m) in sorted(manifests.items(),
                                   key=lambda kv: (kv[1][1]["app"]["tier"], kv[0])):
            app = m["app"]
            print(f"tier{app['tier']}  {slug:<12} {app['name']:<18} "
                  f"{m['binary']['package_id']:<18} crate={m['binary']['crate_path']}")
        return 0
    if cmd == "generate":
        if len(argv) < 3 or argv[2] not in manifests:
            print(f"usage: generate <slug>  (known: {', '.join(sorted(manifests))})",
                  file=sys.stderr)
            return 2
        slug = argv[2]
        m = manifests[slug][1]
        out = APPS_DIR / slug / "generated"
        out.mkdir(exist_ok=True)
        for filename, data in [("website-page.json", website_page_data(m)),
                               ("listing-metadata.json", listing_metadata(m))]:
            (out / filename).write_text(json.dumps(data, indent=2) + "\n")
            print(f"wrote apps/{slug}/generated/{filename}")
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))

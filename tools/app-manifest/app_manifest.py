#!/usr/bin/env python3
"""Validate Crabby standalone-app manifests and generate per-app data.

Stdlib only (tomllib). Schema: docs/APP_MANIFEST.md

Usage (from repo root):
    python3 tools/app-manifest/app_manifest.py check
    python3 tools/app-manifest/app_manifest.py check-generated
    python3 tools/app-manifest/app_manifest.py generate files
    python3 tools/app-manifest/app_manifest.py summary

`check` validates every apps/<slug>/app.toml and exits non-zero on any
error; it also runs the generated-metadata drift gate, the suite-
catalog/entry-point claims audit, and the README-table pin below.
`check-generated` is that drift gate + claims audit on its own (the
integration gate runs full `check`, so both are wired): every app's
website-page.json + listing-metadata.json is regenerated in memory and
byte-diffed against the committed apps/<slug>/generated/ pair, and a
missing, stale, extra, symlinked, or non-regular generated entry
fails. `generate <slug>` writes apps/<slug>/generated/website-page.json
and listing-metadata.json. `summary` prints a one-line-per-app table.

Schema v1 is closed: unknown sections/keys, wrong types, paths escaping
the repo, and free-form status/URL values are errors, not warnings.
Manifest fields feed installer/listing/website generators later, so a
value that is merely plausible must not validate.
"""
import json
import os
import re
import stat
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
APPS_DIR = ROOT / "apps"

# Manifests, crate Cargo.toml files, generated JSON, and the README
# table are all small text; anything larger is not a manifest.
MAX_READ_BYTES = 1024 * 1024


def read_bounded_bytes(path, limit=MAX_READ_BYTES):
    """Read a regular file, refusing fifos/devices and oversize.

    O_NONBLOCK so a fifo swapped in after any stat cannot block the
    open; the fstat re-check proves regular-file-ness on the opened
    descriptor, and reading limit+1 bytes proves oversize without
    trusting metadata. Symlinks to regular files still follow, as
    before. Raises OSError/ValueError with a clean message.
    """
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError(f"{path}: not a regular file")
        chunks, total = [], 0
        while total <= limit:
            chunk = os.read(fd, min(65536, limit + 1 - total))
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
        if total > limit:
            raise ValueError(f"{path}: exceeds {limit} bytes")
        return b"".join(chunks)
    finally:
        os.close(fd)


def read_bounded_text(path, limit=MAX_READ_BYTES):
    return read_bounded_bytes(path, limit).decode("utf-8")

CATEGORIES = {
    "file-manager", "web-browser", "email", "document-viewer", "archiver",
    "terminal", "graphics", "notes", "media-player", "office-suite",
    "calendar", "image-viewer", "text-editor", "system-monitor", "backup",
    "app-store", "calculator", "clock", "clipboard",
}
PLATFORMS = {"windows", "linux", "macos"}
# Status vocabularies: a manifest must not be able to claim a release,
# registration, or page state the project has not actually reached.
ASSOCIATION_STATUSES = {"proposed-owner-confirm", "registered"}
PLATFORM_STATUSES = {
    "not-yet-standalone-released",
    "released-prerelease-unsigned",
    "released-signed",
}
PAGE_STATUSES = {"planned", "live", "live-as-homepage"}
LONG_DESCRIPTION_STATUSES = {"owner-fill-in", "hand-written"}

SLUG_RE = re.compile(r"^[a-z]([a-z0-9-]*[a-z0-9])?$")
NAME_RE = re.compile(r"^Crabby [A-Za-z][A-Za-z ]*$")
ACCENT_RE = re.compile(r"^#[0-9A-Fa-f]{6}$")
SEMVER_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
EXTENSION_RE = re.compile(r"^[a-z0-9][a-z0-9+_-]*$")
MIME_RE = re.compile(
    r"^[a-z0-9][a-z0-9!#$&^_.+-]*/[a-z0-9][a-z0-9!#$&^_.+-]*$")

# section -> required keys (the complete key set for schema v1)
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
TOP_LEVEL_KEYS = {"schema_version"} | set(REQUIRED)
# Optional schema-v1 keys: allowed, validated when present.
# listing.long_description is the hand-written long copy; it is
# required exactly when long_description_status is hand-written,
# and forbidden while owner-fill-in (silence is not a value, and
# neither is copy nobody has approved as final).
OPTIONAL = {"listing": ["long_description"]}


def load_manifests():
    """Return (manifests, errors). Parse failures are errors, not crashes."""
    manifests, errors = {}, []
    for path in sorted(APPS_DIR.glob("*/app.toml")):
        try:
            manifests[path.parent.name] = (
                path, tomllib.loads(read_bounded_text(path)))
        except (OSError, ValueError) as exc:
            errors.append(f"apps/{path.parent.name}/app.toml: cannot parse: {exc}")
    return manifests, errors


def crate_field(crate_path, field):
    """Read name/version from a crate's [package] table (simple, no deps)."""
    cargo = ROOT / crate_path / "Cargo.toml"
    if not cargo.is_file():
        return None
    try:
        return tomllib.loads(
            read_bounded_text(cargo)).get("package", {}).get(field)
    except (OSError, ValueError):
        return None


def contained_path(value):
    """Resolve a manifest path; return it only if repo-relative and inside ROOT."""
    if not isinstance(value, str) or not value:
        return None
    candidate = Path(value)
    if candidate.is_absolute():
        return None
    resolved = (ROOT / candidate).resolve()
    if resolved != ROOT and ROOT not in resolved.parents:
        return None
    return resolved


def validate(manifests):
    errors, warnings = [], []
    seen_slugs, seen_names, seen_crates, seen_defaults = {}, {}, {}, {}
    for dirname, (path, m) in manifests.items():
        tag = f"apps/{dirname}/app.toml"

        def err(msg):
            errors.append(f"{tag}: {msg}")

        if type(m.get("schema_version")) is not int or m.get("schema_version") != 1:
            err(f"schema_version must be 1, got {m.get('schema_version')!r}")
        for key in sorted(set(m) - TOP_LEVEL_KEYS):
            err(f"unknown top-level key/section {key!r} (schema v1 is closed)")
        sections = {}
        for section, keys in REQUIRED.items():
            value = m.get(section)
            if value is None:
                err(f"missing [{section}]")
                sections[section] = {}
                continue
            if not isinstance(value, dict):
                err(f"[{section}] must be a table, got {type(value).__name__}")
                sections[section] = {}
                continue
            sections[section] = value
            for key in keys:
                if key not in value:
                    err(f"missing {section}.{key}")
            allowed = set(keys) | set(OPTIONAL.get(section, []))
            for key in sorted(set(value) - allowed):
                err(f"unknown key {section}.{key} (schema v1 is closed)")

        def text(section, key):
            value = sections[section].get(key)
            if value is not None and not isinstance(value, str):
                err(f"{section}.{key} must be a string, got {type(value).__name__}")
                return ""
            return value or ""

        def text_list(section, key, allow_empty=True):
            value = sections[section].get(key)
            if value is None:
                return []
            if not isinstance(value, list) or not all(
                    isinstance(v, str) for v in value):
                err(f"{section}.{key} must be a list of strings")
                return []
            if not allow_empty and not value:
                err(f"{section}.{key} must be non-empty")
            if len(set(value)) != len(value):
                err(f"{section}.{key} has duplicate entries")
            return value

        app = sections["app"]
        slug = text("app", "slug")
        if not SLUG_RE.match(slug):
            err(f"slug {slug!r} must match {SLUG_RE.pattern}")
        if slug != dirname:
            err(f"slug {slug!r} != directory {dirname!r}")
        if slug in seen_slugs:
            err(f"duplicate slug {slug!r} (also {seen_slugs[slug]})")
        seen_slugs[slug] = tag
        tier = app.get("tier")
        if type(tier) is not int or tier not in (1, 2, 3):
            err(f"tier must be 1, 2 or 3, got {tier!r}")
        name = text("app", "name")
        if not NAME_RE.match(name):
            err(f"name must follow 'Crabby X', got {name!r}")
        if name in seen_names:
            err(f"duplicate app name {name!r} (also {seen_names[name]})")
        seen_names[name] = tag
        pitch = text("app", "pitch")
        if not (20 <= len(pitch) <= 160):
            err(f"pitch length {len(pitch)} outside 20..160")
        if text("app", "category") not in CATEGORIES:
            err(f"unknown category {app.get('category')!r}")
        accent = text("app", "accent")
        if not ACCENT_RE.match(accent):
            err(f"accent must be #RRGGBB, got {accent!r}")
        icon = text("app", "icon_master")
        icon_path = contained_path(icon)
        if icon_path is None:
            err(f"icon_master must be a repo-relative path inside the repo: {icon!r}")
        elif icon_path.suffix != ".svg" or not icon_path.is_file():
            err(f"icon_master must be an existing SVG master: {icon}")

        binary = sections["binary"]
        if text("binary", "package_id") != f"crabby-{slug}":
            err(f"package_id must be crabby-{slug}, got {binary.get('package_id')!r}")
        if text("binary", "binary_name") != text("binary", "package_id"):
            err("binary_name must equal package_id")
        crate_path = text("binary", "crate_path")
        crate_dir = contained_path(crate_path)
        if crate_dir is None or not crate_dir.is_dir():
            err(f"crate_path must be an existing repo-relative directory: {crate_path!r}")
        else:
            if crate_path in seen_crates:
                err(f"crate_path {crate_path!r} already claimed by {seen_crates[crate_path]}")
            seen_crates[crate_path] = tag
            actual_name = crate_field(crate_path, "name")
            if actual_name != text("binary", "crate_name"):
                err(f"crate_name {binary.get('crate_name')!r} "
                    f"!= {crate_path}/Cargo.toml name {actual_name!r}")
            actual_version = crate_field(crate_path, "version")
            declared = text("release", "current_version")
            if actual_version != declared:
                err(f"release.current_version {declared!r} "
                    f"!= crate version {actual_version!r}")

        assoc_status = text("associations", "status")
        if assoc_status not in ASSOCIATION_STATUSES:
            err(f"associations.status must be one of {sorted(ASSOCIATION_STATUSES)}, "
                f"got {assoc_status!r}")
        extensions = text_list("associations", "extensions")
        for ext in extensions:
            if not EXTENSION_RE.match(ext):
                err(f"extension {ext!r} must be lowercase, no dot, "
                    f"matching {EXTENSION_RE.pattern}")
        for mime in text_list("associations", "mime_types"):
            if not MIME_RE.match(mime):
                err(f"mime_type {mime!r} is not a well-formed type/subtype")
        for ext in text_list("associations", "default_for"):
            if ext not in extensions:
                err(f"default_for {ext!r} is not in associations.extensions")
            if ext in seen_defaults:
                err(f"default_for {ext!r} already claimed by {seen_defaults[ext]}")
            seen_defaults[ext] = tag

        targets = text_list("platforms", "targets", allow_empty=False)
        if not set(targets) <= PLATFORMS:
            err(f"platforms.targets must be a subset of {sorted(PLATFORMS)}")
        platform_status = text("platforms", "status")
        if platform_status not in PLATFORM_STATUSES:
            err(f"platforms.status must be one of {sorted(PLATFORM_STATUSES)}, "
                f"got {platform_status!r}")

        short = text("listing", "short_description")
        if not (1 <= len(short) <= 160):
            err(f"listing.short_description length {len(short)} outside 1..160")
        long_status = text("listing", "long_description_status")
        if long_status not in LONG_DESCRIPTION_STATUSES:
            err(f"listing.long_description_status must be one of "
                f"{sorted(LONG_DESCRIPTION_STATUSES)}, got {long_status!r}")
        long_desc = text("listing", "long_description")
        if long_status == "hand-written":
            if not (200 <= len(long_desc.strip()) <= 4000):
                err(f"listing.long_description length {len(long_desc)} "
                    f"outside 200..4000 (required when hand-written)")
        elif long_desc:
            err("listing.long_description present but status is not "
                "hand-written; set the status or remove the copy")
        text_list("listing", "keywords", allow_empty=False)
        if text("listing", "license") != "MIT":
            err(f"listing.license must be MIT (repo license), "
                f"got {sections['listing'].get('license')!r}")
        if text("listing", "homepage") != "https://crabbyfiles.com":
            err("listing.homepage must be https://crabbyfiles.com (suite hub)")
        if text("listing", "page_url") != f"https://crabbyfiles.com/apps/{slug}":
            err(f"listing.page_url must be https://crabbyfiles.com/apps/{slug}")
        if text("listing", "support_url") != \
                "https://github.com/crabbyfiles/crabbyfiles/issues":
            err("listing.support_url must be the one repo issue tracker")

        if text("website", "path") != f"/apps/{slug}":
            err(f"website.path must be /apps/{slug}")
        shots = text("website", "screenshots_dir")
        shots_path = contained_path(shots)
        if shots_path is None:
            err(f"screenshots_dir must be a repo-relative path inside the repo: {shots!r}")
        elif not shots_path.is_dir():
            warnings.append(f"{tag}: screenshots_dir not found yet: {shots}")
        page_status = text("website", "page_status")
        if page_status not in PAGE_STATUSES:
            err(f"website.page_status must be one of {sorted(PAGE_STATUSES)}, "
                f"got {page_status!r}")

        if text("release", "version_source") != "crate Cargo.toml":
            err("release.version_source must be 'crate Cargo.toml'")
        version = text("release", "current_version")
        if not SEMVER_RE.match(version):
            err(f"current_version must be semver X.Y.Z, got {version!r}")
        if text("release", "tag_prefix") != f"{slug}-v":
            err(f"tag_prefix must be {slug}-v")
        if text("release", "update_channel") != f"{slug}-stable":
            err(f"update_channel must be {slug}-stable")

        limits = text_list("limits", "honest_limits", allow_empty=False)
        if any(not entry.strip() for entry in limits):
            err("limits.honest_limits entries must be non-empty "
                "(every app states its limits)")
        text_list("owner", "todo")
    return errors, warnings


def website_page_data(m):
    app, binary = m["app"], m["binary"]
    data = {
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
    if m["listing"].get("long_description"):
        data["long_description"] = m["listing"]["long_description"]
    return data


def listing_metadata(m):
    app, binary = m["app"], m["binary"]
    data = {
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
    if m["listing"].get("long_description"):
        data["long_description"] = m["listing"]["long_description"]
    return data


def generated_files(m):
    return {
        "website-page.json": json.dumps(website_page_data(m), indent=2) + "\n",
        "listing-metadata.json": json.dumps(listing_metadata(m), indent=2) + "\n",
    }


def check_generate_destination(slug, filenames):
    """Refuse a generate destination that would write through a link.

    `generate` writes into apps/<slug>/generated/ inside the repo;
    a symlinked apps/, app, or generated/ component (or a symlinked
    generated file) would silently overwrite files outside that
    directory, the same class guarded in the winget/make-icon/
    sha256sums generators. Returns an error string, or None when
    every existing component is a real directory and every existing
    destination is a regular file. Checked before any mkdir/write,
    so a refusal writes no partial pair.
    """
    out = APPS_DIR / slug / "generated"
    for component in (APPS_DIR, APPS_DIR / slug, out):
        try:
            mode = component.lstat().st_mode
        except FileNotFoundError:
            continue
        except OSError as exc:
            return f"{component}: cannot stat: {exc}"
        if stat.S_ISLNK(mode):
            return f"{component}: symlinked path component; refusing to generate through it"
        if not stat.S_ISDIR(mode):
            return f"{component}: not a directory; refusing to generate into it"
    for filename in filenames:
        dest = out / filename
        try:
            mode = dest.lstat().st_mode
        except FileNotFoundError:
            continue
        except OSError as exc:
            return f"{dest}: cannot stat: {exc}"
        if stat.S_ISLNK(mode) or not stat.S_ISREG(mode):
            return f"{dest}: symlinked or non-regular destination; refusing to overwrite it"
    return None


def _lstat_mode(path):
    """lstat mode, or None when the path does not exist."""
    try:
        return path.lstat().st_mode
    except FileNotFoundError:
        return None


def check_generated(manifests):
    """Committed generated JSON must match the generator byte for byte.

    Every manifest must have exactly its generated pair committed
    under apps/<slug>/generated/: a missing pair is drift (media
    shipped without one while the other 18 apps had theirs, and the
    old skip hid it), and so is an extra, symlinked, or non-regular
    entry -- an extra file is metadata no manifest generated, and a
    symlinked pair would let the committed bytes live outside the
    repo while still diffing clean. Regeneration is in memory only;
    this gate never writes.
    """
    errors = []
    # A generated pair (or any app directory) with no manifest is
    # unclaimed metadata: nothing regenerates or audits it.
    apps_mode = _lstat_mode(APPS_DIR)
    if apps_mode is None or stat.S_ISLNK(apps_mode) \
            or not stat.S_ISDIR(apps_mode):
        return [f"{APPS_DIR}: apps directory missing, symlinked, "
                "or not a directory"]
    try:
        with os.scandir(APPS_DIR) as entries:
            app_entries = sorted(entries, key=lambda e: e.name)
    except OSError as exc:
        return [f"{APPS_DIR}: cannot list: {exc}"]
    for entry in app_entries:
        if entry.name in manifests:
            continue
        try:
            mode = entry.stat(follow_symlinks=False).st_mode
        except OSError as exc:
            errors.append(f"apps/{entry.name}: cannot stat: {exc}")
            continue
        if stat.S_ISDIR(mode) or stat.S_ISLNK(mode):
            errors.append(f"apps/{entry.name}: app directory with no "
                          "app.toml manifest (generated output under it "
                          "would be unclaimed)")
    for slug, (_, m) in sorted(manifests.items()):
        expected_files = generated_files(m)
        app_mode = _lstat_mode(APPS_DIR / slug)
        if app_mode is None or stat.S_ISLNK(app_mode) \
                or not stat.S_ISDIR(app_mode):
            errors.append(f"apps/{slug}: app directory missing, "
                          "symlinked, or not a directory")
            continue
        out = APPS_DIR / slug / "generated"
        out_mode = _lstat_mode(out)
        if out_mode is not None and (stat.S_ISLNK(out_mode)
                                     or not stat.S_ISDIR(out_mode)):
            errors.append(f"apps/{slug}/generated: symlinked or not a "
                          "directory; generated output must be committed "
                          "in the repo, never linked in")
            continue
        if out_mode is not None:
            try:
                with os.scandir(out) as entries:
                    present = sorted(entries, key=lambda e: e.name)
            except OSError as exc:
                errors.append(f"apps/{slug}/generated: cannot list: {exc}")
                continue
            for entry in present:
                if entry.name not in expected_files:
                    errors.append(
                        f"apps/{slug}/generated/{entry.name}: extra file "
                        "the generator does not write; remove it or "
                        "extend the generator, never hand-add metadata")
        for filename, expected in expected_files.items():
            committed = out / filename
            mode = _lstat_mode(committed)
            if mode is None:
                errors.append(f"apps/{slug}/generated/{filename}: missing "
                              "(generated pair must be committed together; "
                              f"run: app_manifest.py generate {slug})")
                continue
            if stat.S_ISLNK(mode) or not stat.S_ISREG(mode):
                errors.append(f"apps/{slug}/generated/{filename}: "
                              "symlinked or non-regular; generated output "
                              "must be a committed regular file")
                continue
            try:
                actual = read_bounded_text(committed)
            except (OSError, ValueError) as exc:
                errors.append(f"apps/{slug}/generated/{filename}: "
                              f"cannot read: {exc}")
                continue
            if actual != expected:
                errors.append(f"apps/{slug}/generated/{filename}: drifted from "
                              f"apps/{slug}/app.toml; regenerate, never hand-edit")
    return errors


# Documented naming drift (docs/APP_MANIFEST.md): these four apps'
# shipped crate/binary names predate the crabby-<slug> package-id
# form. slug -> suite-catalog id. The catalog binary/package columns
# must still equal the manifest crate_name (the binary that actually
# ships); only the package_id/binary_name target form and the
# catalog id differ. Any other crate_name != package_id, or an
# exception whose crate has been renamed to match, is an error so
# this table cannot silently go stale.
KNOWN_SUITE_ID_DRIFT = {
    "files": "files",        # crate/binary crabbyfiles, id crabby-files
    "viewer": "image-viewer",  # crate/binary crabby-image-viewer
    "editor": "text-editor",   # crate/binary crabby-text-editor
    "tasks": "task-manager",   # crate/binary crabby-task-manager
}
SUITE_CATALOG = ROOT / "packaging" / "suite-apps.tsv"


def check_suite_catalog(manifests, catalog_text=None):
    """Manifest identity claims must match the shipped suite catalog.

    packaging/suite-apps.tsv is the single list every installer
    reads, so it is the offline truth for what binary ships under
    what id: each manifest's crate_name must be that row's binary
    and package, and the row id is the slug except for the four
    documented naming-drift apps above. This audits identity and
    entry points only; it cannot prove a capability claim (pitch,
    associations) against a running binary offline -- see
    docs/APP_MANIFEST.md.
    """
    if catalog_text is None:
        try:
            catalog_text = read_bounded_text(SUITE_CATALOG)
        except (OSError, ValueError) as exc:
            return [f"packaging/suite-apps.tsv: cannot read: {exc}"]
    rows, errors = {}, []
    header = None
    for lineno, line in enumerate(catalog_text.splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        fields = line.split("\t")
        if header is None:
            header = fields
            for column in ("id", "binary", "package"):
                if column not in header:
                    errors.append("packaging/suite-apps.tsv: header lacks "
                                  f"{column!r} column")
            if errors:
                return errors
            continue
        if len(fields) != len(header):
            errors.append(f"packaging/suite-apps.tsv:{lineno}: "
                          f"{len(fields)} fields, header has {len(header)}")
            continue
        row = dict(zip(header, fields))
        if row["id"] in rows:
            errors.append(f"packaging/suite-apps.tsv: duplicate id "
                          f"{row['id']!r}")
        rows[row["id"]] = row
    if header is None:
        return ["packaging/suite-apps.tsv: no header row"]
    for slug, (_, m) in sorted(manifests.items()):
        tag = f"apps/{slug}/app.toml"
        binary = m["binary"]
        crate_name, package_id = binary["crate_name"], binary["package_id"]
        suite_id = KNOWN_SUITE_ID_DRIFT.get(slug, slug)
        if crate_name != package_id and slug not in KNOWN_SUITE_ID_DRIFT:
            errors.append(
                f"{tag}: crate_name {crate_name!r} != package_id "
                f"{package_id!r} with no documented naming-drift "
                "exception (docs/APP_MANIFEST.md)")
        if slug in KNOWN_SUITE_ID_DRIFT and crate_name == package_id:
            errors.append(
                f"{tag}: crate_name now matches package_id "
                f"{package_id!r}; remove the stale naming-drift "
                "exception for this app")
        row = rows.get(suite_id)
        if row is None:
            errors.append(f"{tag}: no suite catalog row id {suite_id!r} "
                          "in packaging/suite-apps.tsv (manifest claims "
                          "an app no installer ships)")
            continue
        if row["binary"] != crate_name:
            errors.append(
                f"{tag}: crate_name {crate_name!r} != suite catalog "
                f"binary {row['binary']!r} for id {suite_id!r}")
        if row["package"] != crate_name:
            errors.append(
                f"{tag}: crate_name {crate_name!r} != suite catalog "
                f"package {row['package']!r} for id {suite_id!r}")
    return errors


def check_entry_points(manifests):
    """Each manifest's crate must actually build the claimed binary.

    An explicit [[bin]] must name the manifest crate_name (the
    shipped binary the suite catalog lists) with a path that exists
    inside the crate; with no [[bin]], Cargo's implicit binary is
    src/main.rs named after the package, so that file must exist
    and autobins must not be off. A manifest pointing at a library
    crate with no entry point claims an app that does not ship.
    """
    errors = []
    for slug, (_, m) in sorted(manifests.items()):
        tag = f"apps/{slug}/app.toml"
        crate_path = m["binary"]["crate_path"]
        crate_dir = contained_path(crate_path)
        if crate_dir is None or not crate_dir.is_dir():
            continue  # validate() already reports the bad crate_path
        try:
            cargo = tomllib.loads(
                read_bounded_text(crate_dir / "Cargo.toml"))
        except (OSError, ValueError) as exc:
            errors.append(f"{tag}: cannot parse {crate_path}/Cargo.toml: "
                          f"{exc}")
            continue
        bins = cargo.get("bin", [])
        if not isinstance(bins, list) or not all(
                isinstance(b, dict) for b in bins):
            errors.append(f"{tag}: {crate_path}/Cargo.toml [[bin]] "
                          "entries must be tables")
            continue
        crate_name = m["binary"]["crate_name"]
        if bins:
            names = [b.get("name") for b in bins]
            if crate_name not in names:
                errors.append(
                    f"{tag}: no [[bin]] named {crate_name!r} in "
                    f"{crate_path}/Cargo.toml (found {names!r}); the "
                    "manifest claims a binary the crate does not build")
                continue
            for b in bins:
                if b.get("name") != crate_name:
                    continue
                rel = b.get("path", "src/main.rs")
                entry = contained_path(f"{crate_path}/{rel}") \
                    if isinstance(rel, str) else None
                if entry is None or crate_dir not in entry.parents \
                        or not entry.is_file():
                    errors.append(
                        f"{tag}: [[bin]] {crate_name!r} path {rel!r} "
                        f"does not exist inside {crate_path}")
        else:
            if cargo.get("package", {}).get("autobins") is False:
                errors.append(
                    f"{tag}: {crate_path}/Cargo.toml sets autobins = "
                    "false with no [[bin]]; no binary is built")
            elif not (crate_dir / "src" / "main.rs").is_file():
                errors.append(
                    f"{tag}: {crate_path} has no [[bin]] and no "
                    "src/main.rs implicit entry point")
    return errors


TIER_LABELS = {1: "Flagship", 2: "Utility", 3: "Companion"}
STATUS_LABELS = {
    "not-yet-standalone-released": "Merged in suite · Standalone pending",
    "released-prerelease-unsigned": "Released pre-release (unsigned)",
    "released-signed": "Released (signed)",
}
README_ROW_RE = re.compile(
    r'^\| <img src="(?P<icon>[^"]+)"[^>]*> \| \*\*(?P<name>[^*]+)\*\* '
    r'\| (?P<pitch>[^|]+) \| (?P<tier>[^|]+) \| (?P<status>[^|]+) '
    r'\| \[crabbyfiles\.com/apps/(?P<slug>[a-z-]+)\]'
    r'\(https://crabbyfiles\.com/apps/(?P=slug)\) \|$')


def check_readme_table(manifests, readme_text=None):
    """README app table must agree with the manifests it summarizes.

    The table is the public face of the 19 standalone apps; name,
    pitch, tier, release status, icon, and page slug are all manifest
    fields, so a manifest edit that skips the README (archive pitch,
    2026-12-18) is drift, not a copy choice.
    """
    if readme_text is None:
        try:
            readme_text = read_bounded_text(ROOT / "README.md")
        except (OSError, ValueError) as exc:
            return [f"README.md: cannot read: {exc}"]
    rows = {}
    errors = []
    for line in readme_text.splitlines():
        match = README_ROW_RE.match(line.strip())
        if match:
            slug = match.group("slug")
            if slug in rows:
                errors.append(f"README.md: duplicate app-table row for {slug}")
            rows[slug] = {k: v.strip() for k, v in match.groupdict().items()}
    for slug in sorted(set(manifests) - set(rows)):
        errors.append(f"README.md: no app-table row for apps/{slug}")
    for slug in sorted(set(rows) - set(manifests)):
        errors.append(f"README.md: app-table row {slug} has no manifest")
    for slug in sorted(set(rows) & set(manifests)):
        row, m = rows[slug], manifests[slug][1]
        expected = {
            "name": m["app"]["name"],
            "pitch": m["app"]["pitch"],
            "tier": TIER_LABELS.get(m["app"]["tier"]),
            "status": STATUS_LABELS.get(m["platforms"]["status"]),
            "icon": m["app"]["icon_master"],
        }
        for field, want in expected.items():
            if row[field] != want:
                errors.append(
                    f"README.md: {slug} {field} is {row[field]!r}, "
                    f"manifest says {want!r}")
    return errors


def main(argv):
    # Exact argv shapes only: a typoed or extra argument must not run
    # the default check, and `generate <slug> extra` must not write
    # generated files while silently ignoring part of the command.
    args = argv[1:]
    if not args:
        cmd = "check"
    elif args in (["check"], ["check-generated"], ["summary"]):
        cmd = args[0]
    elif len(args) == 2 and args[0] == "generate":
        cmd = "generate"
    else:
        print("usage: app_manifest.py "
              "[check | check-generated | summary | generate <slug>]",
              file=sys.stderr)
        return 2
    manifests, errors = load_manifests()
    if not manifests and not errors:
        print("no manifests found under apps/*/app.toml", file=sys.stderr)
        return 1
    validation_errors, warnings = validate(manifests)
    errors += validation_errors
    for w in warnings:
        print(f"WARN  {w}")
    if cmd in ("check", "check-generated"):
        # The drift gate + claims audit run only on schema-valid
        # manifests: generated_files()/the audit index fields the
        # validator has already proven present and well-typed.
        if not errors:
            errors += check_generated(manifests)
            errors += check_suite_catalog(manifests)
            errors += check_entry_points(manifests)
            if cmd == "check":
                errors += check_readme_table(manifests)
        for e in errors:
            print(f"ERROR {e}")
        tiers = {t: sum(1 for _, m in manifests.values()
                        if isinstance(m.get("app"), dict)
                        and m["app"].get("tier") == t)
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
        files = generated_files(manifests[slug][1])
        problem = check_generate_destination(slug, files)
        if problem:
            print(f"error: {problem}", file=sys.stderr)
            return 2
        out = APPS_DIR / slug / "generated"
        out.mkdir(exist_ok=True)
        for filename, content in files.items():
            # O_NOFOLLOW closes the race between the preflight above
            # and the write: a destination swapped for a symlink in
            # between fails instead of writing through it.
            fd = os.open(out / filename,
                         os.O_WRONLY | os.O_CREAT | os.O_TRUNC
                         | getattr(os, "O_NOFOLLOW", 0), 0o644)
            with os.fdopen(fd, "w") as fh:
                fh.write(content)
            print(f"wrote apps/{slug}/generated/{filename}")
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))

#!/usr/bin/env python3
"""Drift-check public release facts against source truth.

Guards the counts that silently stale between releases:
- README agent-catalog "N typed actions" vs the host-side
  catalog size asserted in crates/crabby-agent/tests/bus.rs.
- Draft release notes suite-catalog row claim vs
  packaging/suite-apps.tsv data rows.
- README exact screenshot count vs PNGs on disk under
  screenshots/ and the gallery header in screenshots/README.md,
  plus gallery index completeness: <img src> refs == disk
  exactly (no unindexed, dangling, or duplicate shots) and
  every gallery TOC count == that directory's PNG count.
- README "**N crates**" vs crate directories under crates/.
- Pre-release version claims (README, CHANGELOG header,
  RELEASE_CHECKLIST snapshot heading) vs crates/app version,
  and the checklist snapshot's screenshot/catalog/crate/suite
  counts vs source, so the snapshot cannot silently stale.
- ARCHITECTURE current-status counts (crates, screenshots,
  typed actions) and the draft-notes re-measure line (PNGs,
  catalog, suite rows, crates) vs the same source truth, and
  EVERY gallery header claim (the gallery carries stacked
  historical header paragraphs; pinning only the first let a
  later paragraph stale silently).
- Draft notes must stay labelled DRAFT / not published while
  no v0.2.0 tag claim is made (publishing is Roshan-gated;
  this checker never publishes anything).
- Every repo path backticked in the public docs (README,
  PACKAGING, DISTRO, CONTRIBUTING, RELEASE_CHECKLIST) exists,
  and every relative markdown link in them resolves, so a
  renamed script/doc cannot leave public docs pointing at
  nothing.
- GitHub templates (.github/ISSUE_TEMPLATE, PR template)
  point at the current crabbyfiles/crabbyfiles owner, their
  contact-link/doc targets exist, and issue-form field ids
  are unique (a stale pre-transfer owner link shipped once).
- GitHub repo URLs in the public docs (README badge/clone/
  releases links, CONTRIBUTING, SECURITY, CONTRIBUTORS, …)
  use the current owner, blob/tree main targets exist, and
  actions/workflows/<name> badge/link targets are real
  workflow files.
- Every relative markdown link in the root public docs and
  docs/*.md resolves, and every #anchor matches a heading in
  the target doc (fenced draft snippets exempt), so a renamed
  doc or reworded heading cannot silently break cross-links.
- LICENSE stays the full MIT text (grant, as-is, liability
  clauses) matching every crate's license field and the
  README/CONTRIBUTING license + copyright claims, and
  SECURITY.md keeps its private reporting route, scope, and
  no-telemetry claim.

Read-only. Exit 1 with one line per drift.
"""
import os
import stat
import pathlib
import re
import sys


MAX_READ_BYTES = 8 * 1024 * 1024


def _read_bounded(path, limit, head=False):
    """Read at most limit bytes from a regular file, refusing
    non-regular files (a fifo in the checked tree must not hang the
    checker) and files over the limit (proven by reading limit+1
    bytes, not by trusting metadata)."""
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise OSError(f"refusing to read non-regular file: {path}")
        chunks, total = [], 0
        while total < limit + (0 if head else 1):
            chunk = os.read(fd, min(65536, limit + (0 if head else 1) - total))
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
        if not head and total > limit:
            raise OSError(f"file exceeds {limit} bytes: {path}")
        return b"".join(chunks)
    finally:
        os.close(fd)


def read_text_bounded(path, errors="strict"):
    return _read_bounded(path, MAX_READ_BYTES).decode("utf-8", errors)


def read_bytes_bounded(path):
    return _read_bounded(path, MAX_READ_BYTES)


def read_head_bounded(path, count):
    return _read_bounded(path, count, head=True)

ROOT = pathlib.Path(__file__).resolve().parent.parent


def catalog_size(root):
    bus = read_text_bounded((root / "crates/crabby-agent/tests/bus.rs"))
    m = re.search(r"assert_eq!\(reg\.descriptors\(\)\.len\(\), (\d+)\)", bus)
    return int(m.group(1)) if m else None


def suite_rows(root):
    lines = read_text_bounded((root / "packaging/suite-apps.tsv")).splitlines()
    data = [l for l in lines if l and not l.startswith("#")]
    return len(data) - 1  # header


def screenshot_count(root):
    return sum(1 for _ in (root / "screenshots").rglob("*.png"))


def gallery_index_problems(root, gallery):
    """Gallery index completeness: every PNG on disk is indexed
    exactly once (<img src> refs == disk, no duplicates, no
    dangling refs) and each TOC entry's shot count equals the
    PNG count in that directory. A screenshot landing unindexed
    (or a TOC count left stale by a trio add) fails here instead
    of only drifting the header total."""
    problems = []
    base = root / "screenshots"
    disk = {}
    for p in base.rglob("*.png"):
        rel = p.relative_to(base).as_posix()
        disk[rel] = disk.get(rel, 0) + 1
    refs = re.findall(r'<img src="([^"]+\.png)"', gallery)
    seen = {}
    for ref in refs:
        seen[ref] = seen.get(ref, 0) + 1
    for ref in sorted(disk):
        if ref not in seen:
            problems.append(f"gallery does not index screenshots/{ref}")
    for ref in sorted(seen):
        if ref not in disk:
            problems.append(f"gallery indexes missing screenshots/{ref}")
        elif seen[ref] > 1:
            problems.append(
                f"gallery indexes screenshots/{ref} {seen[ref]} times")
    per_dir = {}
    for rel in disk:
        parent = rel.rpartition("/")[0] or "."
        per_dir[parent] = per_dir.get(parent, 0) + 1
    toc = {}
    for name, n in re.findall(
            r"^- \[([^\]]+)\]\(#[^)]+\) — (\d+) shots\.", gallery, re.M):
        toc[name] = int(n)
    for name in sorted(set(toc) | set(per_dir)):
        if toc.get(name) != per_dir.get(name):
            problems.append(
                f"gallery TOC claims {toc.get(name)} shots for "
                f"screenshots/{name}, disk has {per_dir.get(name)}")
    return problems


def crate_count(root):
    return sum(1 for p in (root / "crates").iterdir() if p.is_dir())


def check(root):
    problems = []
    size = catalog_size(root)
    if size is None:
        problems.append("catalog size assert not found in bus.rs")
    else:
        readme = read_text_bounded((root / "README.md"))
        claims = [int(n) for n in re.findall(r"\*\*(\d+) typed actions\*\*", readme)]
        if not claims:
            problems.append("README makes no typed-actions claim")
        for n in claims:
            if n != size:
                problems.append(f"README claims {n} typed actions, source catalog is {size}")
    readme = read_text_bounded((root / "README.md"))
    shots = screenshot_count(root)
    claims = [int(n) for n in re.findall(r"(\d+) screenshots organized", readme)]
    if not claims:
        problems.append("README makes no exact screenshot-count claim")
    for n in claims:
        if n != shots:
            problems.append(f"README claims {n} screenshots, disk has {shots}")
    gallery = read_text_bounded((root / "screenshots/README.md"))
    problems.extend(gallery_header_problems(gallery, shots))
    problems.extend(gallery_index_problems(root, gallery))
    crates = crate_count(root)
    claims = [int(n) for n in re.findall(r"\*\*(\d+) crates\*\*", readme)]
    if not claims:
        problems.append("README makes no crate-count claim")
    for n in claims:
        if n != crates:
            problems.append(f"README claims {n} crates, crates/ has {crates}")
    rows = suite_rows(root)
    draft = read_text_bounded((root / "docs/releases/v0.2.0-draft-notes.md"))
    m = re.search(r"suite-apps\.tsv`, (\d+) rows", draft)
    if not m:
        problems.append("draft notes make no suite-apps.tsv row claim")
    elif int(m.group(1)) != rows:
        problems.append(f"draft notes claim {m.group(1)} suite rows, tsv has {rows}")
    if "DRAFT release notes (not published)" not in draft:
        problems.append("draft notes lost their DRAFT/not-published label")
    if "no `v0.2.0` tag" not in draft:
        problems.append("draft notes no longer state no v0.2.0 tag exists")
    problems.extend(secondary_count_problems(root, size, shots, crates, rows))
    problems.extend(version_problems(root, size, shots, crates, rows))
    problems.extend(changelog_problems(root))
    problems.extend(doc_path_problems(root))
    problems.extend(relative_link_problems(root))
    problems.extend(github_template_problems(root))
    problems.extend(github_url_problems(root))
    problems.extend(license_security_problems(root))
    return problems


def gallery_header_problems(gallery, shots):
    """Every stacked line-start "**N screenshots.**" header
    paragraph in the gallery must equal disk; checking only the
    first (re.search) left the second current header free to
    stale. Inline historical counts deeper in the changelog
    paragraphs are snapshots, not header claims, and exempt."""
    claims = [_num(n) for n in re.findall(
        r"^\*\*([0-9,]+) screenshots\.\*\*", gallery, re.M)]
    if not claims:
        return ["gallery header makes no screenshot-count claim"]
    return [f"gallery header claims {n} screenshots, disk has {shots}"
            for n in claims if n != shots]


def secondary_count_problems(root, size, shots, crates, rows):
    """ARCHITECTURE current-status and draft-notes re-measure
    counts restate the README pins; unpinned, a catalog/gallery
    landing updated README+checklist and left these stale."""
    problems = []
    arch_path = root / "docs/ARCHITECTURE.md"
    if not arch_path.exists():
        problems.append("docs/ARCHITECTURE.md is missing")
    else:
        arch = read_text_bounded(arch_path)
        for label, pattern, actual in (
            ("crate", r"\*\*([0-9,]+) crates\*\*", crates),
            ("screenshot", r"\*\*([0-9,]+) screenshots\*\*", shots),
            ("catalog", r"\*\*([0-9,]+) typed actions\*\*", size),
        ):
            claims = re.findall(pattern, arch)
            if not claims:
                problems.append(
                    f"ARCHITECTURE makes no {label} count claim")
            for n in claims:
                if actual is not None and _num(n) != actual:
                    problems.append(
                        f"ARCHITECTURE claims {n} {label},"
                        f" source is {actual}")
    draft_path = root / "docs/releases/v0.2.0-draft-notes.md"
    if draft_path.exists():
        draft = read_text_bounded(draft_path)
        for label, pattern, actual in (
            ("screenshot", r"\(([0-9,]+) PNGs on `main`", shots),
            ("catalog", r"catalog ([0-9,]+) typed actions", size),
            ("suite-row", r"suite ([0-9,]+) rows", rows),
            ("crate", r"suite [0-9,]+ rows, ([0-9,]+) crates", crates),
        ):
            m = re.search(pattern, draft)
            if not m:
                problems.append(
                    f"draft notes re-measure makes no {label} claim")
            elif actual is not None and _num(m.group(1)) != actual:
                problems.append(
                    f"draft notes re-measure claims {m.group(1)}"
                    f" {label}, source is {actual}")
    return problems


def app_version(root):
    text = read_text_bounded((root / "crates/app/Cargo.toml"))
    m = re.search(r'^version = "([^"]+)"', text, re.M)
    return m.group(1) if m else None


def _num(text):
    return int(text.replace(",", ""))


def version_problems(root, size, shots, crates, rows):
    problems = []
    version = app_version(root)
    if version is None:
        return ["crates/app/Cargo.toml version not found"]
    readme = read_text_bounded((root / "README.md"))
    m = re.search(r"Pre-release \*\*([0-9.]+)\*\*", readme)
    if not m:
        problems.append("README makes no pre-release version claim")
    elif m.group(1) != version:
        problems.append(f"README pre-release {m.group(1)}, crates/app is {version}")
    changelog = read_text_bounded((root / "CHANGELOG.md"))
    m = re.search(r"\(currently ([0-9.]+),", changelog)
    if not m:
        problems.append("CHANGELOG header makes no current-version claim")
    elif m.group(1) != version:
        problems.append(f"CHANGELOG currently {m.group(1)}, crates/app is {version}")
    checklist = read_text_bounded((root / "docs/RELEASE_CHECKLIST.md"))
    m = re.search(r"## v([0-9.]+) status snapshot", checklist)
    if not m:
        problems.append("RELEASE_CHECKLIST has no version status snapshot")
    elif m.group(1) != version:
        problems.append(
            f"RELEASE_CHECKLIST snapshot is v{m.group(1)}, crates/app is {version}"
        )
    snap = checklist.split("status snapshot", 1)[-1].split("\n## ", 1)[0]
    for label, pattern, actual in (
        ("screenshot", r"\(([0-9,]+) PNGs on `main`", shots),
        ("catalog", r"\(([0-9,]+) typed actions\)", size),
        ("crate-manifest", r"all ([0-9,]+) crate manifests", crates),
        ("suite-row", r"suite catalog ([0-9,]+) rows", rows),
    ):
        m = re.search(pattern, snap)
        if not m:
            problems.append(f"RELEASE_CHECKLIST snapshot makes no {label} count claim")
        elif actual is not None and _num(m.group(1)) != actual:
            problems.append(
                f"RELEASE_CHECKLIST snapshot claims {m.group(1)} {label},"
                f" source is {actual}"
            )
    return problems


def changelog_problems(root):
    """CHANGELOG structure: [Unreleased] first, version headings
    unique, dated releases semver- and date-descending with valid
    ISO dates, and a section for the current crate version. A
    duplicated heading or out-of-order release silently corrupts
    the release record the checklist and draft notes point at.
    Non-version sections (e.g. [Pre-0.1.0 development notes]) are
    allowed anywhere after [Unreleased]."""
    import datetime

    problems = []
    text = read_text_bounded((root / "CHANGELOG.md"))
    headings = re.findall(r"^## \[([^\]]+)\](?: - (.+?))?\s*$", text, re.M)
    if not headings:
        return ["CHANGELOG has no ## [..] section headings"]
    if headings[0][0] != "Unreleased":
        problems.append(
            f"CHANGELOG first section is [{headings[0][0]}], not [Unreleased]"
        )
    seen = set()
    for label, _ in headings:
        if label in seen:
            problems.append(f"CHANGELOG has duplicate section [{label}]")
        seen.add(label)
    dated = []  # (semver tuple, date, label) in file order
    unreleased_versions = []
    for label, suffix in headings:
        if not re.fullmatch(r"\d+\.\d+\.\d+", label):
            continue
        semver = tuple(int(p) for p in label.split("."))
        if suffix == "unreleased":
            unreleased_versions.append((semver, label))
            continue
        try:
            day = datetime.date.fromisoformat(suffix or "")
        except ValueError:
            problems.append(
                f"CHANGELOG [{label}] suffix {suffix!r} is neither"
                " 'unreleased' nor a valid ISO date"
            )
            continue
        dated.append((semver, day, label))
    for (v1, d1, l1), (v2, d2, l2) in zip(dated, dated[1:]):
        if v2 >= v1:
            problems.append(
                f"CHANGELOG dated releases out of order: [{l1}]"
                f" before [{l2}]"
            )
        if d2 > d1:
            problems.append(
                f"CHANGELOG release dates out of order: [{l1}] {d1}"
                f" before [{l2}] {d2}"
            )
    for semver, label in unreleased_versions:
        for dated_semver, _, dated_label in dated:
            if semver <= dated_semver:
                problems.append(
                    f"CHANGELOG unreleased [{label}] is not newer than"
                    f" dated [{dated_label}]"
                )
    version = app_version(root)
    if version is not None and version not in seen:
        problems.append(
            f"CHANGELOG has no section for current version {version}"
        )
    return problems


# Backticked repo-relative paths in the public docs. Globs
# (crates/*/Cargo.toml, draft-*/) and placeholders (<version>) are
# patterns, not paths, and are skipped. Bare script names
# (`check-macos.py`) must exist under packaging/ or tools/; other
# bare names (INSTALL-MACOS.md, SHA256SUMS.txt) are generated
# artifacts, not repo files, and are not pinned. Relative markdown
# links must resolve against the doc's own directory.
_PATH_RE = re.compile(
    r"^(?:packaging|tools|docs|crates|screenshots|android|assets|apps)/"
    r"[A-Za-z0-9_./-]+$"
)
_BARE_SCRIPT_RE = re.compile(r"^[A-Za-z0-9_-]+\.(?:py|sh|ps1)$")
_ROOT_FILES = ("CHANGELOG.md", "Cargo.lock", "LICENSE")
_DOCS = (
    "README.md",
    "CONTRIBUTING.md",
    "docs/PACKAGING.md",
    "docs/DISTRO.md",
    "docs/RELEASE_CHECKLIST.md",
)


def doc_path_problems(root):
    problems = []
    for rel in _DOCS:
        doc = root / rel
        if not doc.exists():
            problems.append(f"{rel} is missing")
            continue
        text = read_text_bounded(doc)
        seen = set()
        for span in re.findall(r"`([^`]+)`", text):
            for token in span.replace("\\", "/").split():
                token = token.strip("(),:;")
                if token in seen or "*" in token or "<" in token:
                    continue
                seen.add(token)
                if _PATH_RE.match(token):
                    if not (root / token).exists():
                        problems.append(
                            f"{rel} references missing path {token}"
                        )
                elif _BARE_SCRIPT_RE.match(token):
                    found = any(
                        next((root / d).rglob(token), None) is not None
                        for d in ("packaging", "tools")
                    )
                    if not found:
                        problems.append(
                            f"{rel} references missing script {token}"
                        )
                elif token in _ROOT_FILES and not (root / token).exists():
                    problems.append(
                        f"{rel} references missing root file {token}"
                    )
    return problems


_LINK_DOCS = (
    "README.md",
    "CONTRIBUTING.md",
    "SECURITY.md",
    "CONTRIBUTORS.md",
    "CHANGELOG.md",
)


def _strip_fences(text):
    return re.sub(r"```.*?```", "", text, flags=re.S)


def _heading_anchors(path):
    anchors = set()
    seen = {}
    for line in _strip_fences(read_text_bounded(path)).splitlines():
        m = re.match(r"#{1,6}\s+(.*)", line)
        if not m:
            continue
        slug = m.group(1).strip().lower()
        slug = re.sub(r"<[^>]+>", "", slug)
        slug = re.sub(r"[`*_]", "", slug)
        slug = "".join(c for c in slug if c.isalnum() or c in " -")
        slug = re.sub(r"\s+", "-", slug.strip())
        n = seen.get(slug, 0)
        seen[slug] = n + 1
        anchors.add(slug if n == 0 else f"{slug}-{n}")
    return anchors


def relative_link_problems(root):
    problems = []
    docs = [root / rel for rel in _LINK_DOCS]
    docs += sorted((root / "docs").glob("*.md"))
    anchor_cache = {}
    for doc in docs:
        if not doc.exists():
            continue
        rel = doc.relative_to(root)
        text = _strip_fences(read_text_bounded(doc))
        for target in re.findall(r"\]\(([^)\s]+)\)", text):
            target = target.strip("<>")
            if target.startswith(("http://", "https://", "mailto:")):
                continue
            local, _, frag = target.partition("#")
            dest = doc.parent / local if local else doc
            if local and not dest.exists():
                problems.append(f"{rel} links to missing {target}")
                continue
            if frag and dest.suffix == ".md":
                anchors = anchor_cache.setdefault(
                    dest, _heading_anchors(dest)
                )
                if frag.lower() not in anchors:
                    problems.append(
                        f"{rel} links to missing anchor {target}"
                    )
    return problems


# The repo moved owners once; issue-template contact links kept
# pointing at the old owner because nothing pinned them. Any
# github.com/<owner>/crabbyfiles URL in a template must use the
# current owner, blob/main targets must exist in the tree, issue
# forms need name+description and unique field ids (GitHub
# silently drops/misrenders forms that break these), and doc
# paths named in the PR template must exist.
_REPO_URL_RE = re.compile(r"github\.com/([A-Za-z0-9-]+)/crabbyfiles\b")
_BLOB_RE = re.compile(
    r"github\.com/crabbyfiles/crabbyfiles/blob/main/([A-Za-z0-9_./-]+)"
)


def github_template_problems(root):
    problems = []
    templates = sorted((root / ".github/ISSUE_TEMPLATE").glob("*.yml"))
    pr_template = root / ".github/pull_request_template.md"
    if not templates:
        problems.append(".github/ISSUE_TEMPLATE has no templates")
    if not pr_template.exists():
        problems.append(".github/pull_request_template.md is missing")
    for path in templates + ([pr_template] if pr_template.exists() else []):
        rel = path.relative_to(root)
        text = read_text_bounded(path)
        for owner in _REPO_URL_RE.findall(text):
            if owner != "crabbyfiles":
                problems.append(
                    f"{rel} links to stale owner {owner}/crabbyfiles"
                )
        for target in _BLOB_RE.findall(text):
            if not (root / target).exists():
                problems.append(f"{rel} links to missing {target}")
        if path.name == "config.yml":
            if "contact_links:" not in text:
                problems.append(f"{rel} has no contact_links")
            continue
        if path.suffix == ".yml":
            for key in ("name:", "description:", "body:"):
                if not re.search(rf"^{key}", text, re.M):
                    problems.append(f"{rel} issue form missing {key}")
            ids = re.findall(r"^\s+id:\s*(\S+)\s*$", text, re.M)
            if len(ids) != len(set(ids)):
                problems.append(f"{rel} issue form has duplicate ids {ids}")
        if path == pr_template:
            for token in re.findall(r"docs/[A-Za-z0-9_./-]+\.md", text):
                if not (root / token).exists():
                    problems.append(
                        f"{rel} references missing doc {token}"
                    )
    return problems


# Same stale-owner risk in the public docs themselves: the
# README CI badge, clone URL, and releases link, plus any
# blob/tree deep link or workflow badge, must name the current
# owner and a target that exists. Personal profile links
# (github.com/<user> with no /crabbyfiles) are not repo URLs
# and are left alone.
_URL_DOCS = _DOCS + ("SECURITY.md", "CONTRIBUTORS.md")
_TREE_RE = re.compile(
    r"github\.com/crabbyfiles/crabbyfiles/(?:blob|tree)/main/"
    r"([A-Za-z0-9_./-]+)"
)
_WORKFLOW_RE = re.compile(
    r"github\.com/crabbyfiles/crabbyfiles/actions/workflows/"
    r"([A-Za-z0-9_.-]+\.ya?ml)\b"
)


def github_url_problems(root):
    problems = []
    for rel in _URL_DOCS:
        doc = root / rel
        if not doc.exists():
            problems.append(f"{rel} is missing")
            continue
        text = read_text_bounded(doc)
        for owner in _REPO_URL_RE.findall(text):
            if owner != "crabbyfiles":
                problems.append(
                    f"{rel} links to stale owner {owner}/crabbyfiles"
                )
        for target in _TREE_RE.findall(text):
            target = target.rstrip(".,")
            if not (root / target).exists():
                problems.append(f"{rel} links to missing {target}")
        for name in _WORKFLOW_RE.findall(text):
            if not (root / ".github/workflows" / name).exists():
                problems.append(
                    f"{rel} links to missing workflow {name}"
                )
    return problems


# LICENSE and SECURITY.md are the two files GitHub surfaces
# before any code: a truncated license, a crate quietly
# relicensed away from the README badge, a copyright holder
# that disagrees between LICENSE and README, or a SECURITY.md
# that loses its private reporting route / no-telemetry claim
# would all ship silently. Pin them to each other.
def license_security_problems(root):
    problems = []
    license_path = root / "LICENSE"
    if not license_path.exists():
        return ["LICENSE is missing"]
    text = read_text_bounded(license_path)
    flat = " ".join(text.split())  # clauses wrap across lines
    if not text.startswith("MIT License"):
        problems.append("LICENSE does not start with 'MIT License'")
    for clause in (
        "Permission is hereby granted, free of charge",
        'THE SOFTWARE IS PROVIDED "AS IS"',
        "IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE",
    ):
        if clause not in flat:
            problems.append(f"LICENSE is missing clause: {clause[:40]}...")
    m = re.search(r"^Copyright \(c\) \d{4} (.+)$", text, re.M)
    holder = m.group(1).strip() if m else None
    if holder is None:
        problems.append("LICENSE has no Copyright (c) holder line")
    readme = read_text_bounded((root / "README.md")) \
        if (root / "README.md").exists() else ""
    if "License: MIT" not in readme:
        problems.append("README license badge does not claim MIT")
    if "MIT — see [LICENSE](LICENSE)" not in readme:
        problems.append("README license section does not point at LICENSE")
    if holder is not None and not re.search(
            rf"Copyright © \d{{4}} {re.escape(holder)}\b", readme):
        problems.append(
            f"README copyright holder disagrees with LICENSE ({holder})"
        )
    contributing = read_text_bounded((root / "CONTRIBUTING.md")) \
        if (root / "CONTRIBUTING.md").exists() else ""
    if "MIT-licensed (see `LICENSE`)" not in contributing:
        problems.append("CONTRIBUTING does not claim MIT via LICENSE")
    for manifest in sorted((root / "crates").glob("*/Cargo.toml")):
        m = re.search(r'^license = "([^"]+)"',
                      read_text_bounded(manifest), re.M)
        if m is None or m.group(1) != "MIT":
            problems.append(
                f"{manifest.relative_to(root)} license is "
                f"{m.group(1) if m else 'missing'}, LICENSE is MIT"
            )
    security_path = root / "SECURITY.md"
    if not security_path.exists():
        problems.append("SECURITY.md is missing")
        return problems
    security = read_text_bounded(security_path)
    for needle, what in (
        ("private vulnerability reporting", "private reporting route"),
        ("**Scope:**", "scope section"),
        ("No telemetry is collected", "no-telemetry claim"),
    ):
        if needle not in security:
            problems.append(f"SECURITY.md lost its {what}")
    for token in re.findall(r"`(docs/[A-Za-z0-9_./-]+\.md)`", security):
        if not (root / token).exists():
            problems.append(f"SECURITY.md references missing {token}")
    return problems


def self_test():
    # Wrong-count detection on synthetic text via check() pieces.
    assert re.findall(r"\*\*(\d+) typed actions\*\*", "**1 typed actions**") == ["1"]
    # Doc path/link pin: existing paths pass, renamed/missing fail,
    # globs and generated-artifact names are not pinned.
    import tempfile

    with tempfile.TemporaryDirectory() as td:
        root = pathlib.Path(td)
        (root / "docs").mkdir()
        (root / "packaging").mkdir()
        (root / "packaging/real.py").write_text("")
        for rel in _DOCS:
            (root / rel).write_text("")
        (root / "README.md").write_text(
            "run `python3 packaging/real.py`, see `crates/*/Cargo.toml`,"
            " ship `SHA256SUMS.txt`, [packaging](docs/PACKAGING.md)\n"
        )
        assert doc_path_problems(root) == []
        (root / "README.md").write_text(
            "run `packaging/renamed-away.py` and `check-gone.py`,"
            " [gone](docs/GONE.md)\n"
        )
        problems = doc_path_problems(root)
        assert len(problems) == 2, problems
        # Relative-link/anchor pin: resolving links and anchors
        # pass (fenced draft snippets exempt); a missing target
        # and a reworded-heading anchor each fail.
        (root / "docs/GUIDE.md").write_text("# Guide\n\n## Getting Started\n")
        (root / "README.md").write_text(
            "[guide](docs/GUIDE.md#getting-started) [top](#readme)\n"
            "# README\n\n```markdown\n[draft](docs/GONE.md)\n```\n"
        )
        assert relative_link_problems(root) == []
        (root / "README.md").write_text(
            "[gone](docs/GONE.md) [bad](docs/GUIDE.md#renamed)\n"
        )
        problems = relative_link_problems(root)
        assert len(problems) == 2, problems
        (root / "README.md").write_text("")
        # GitHub template pin: current owner + existing targets
        # pass; stale owner, missing blob target, duplicate form
        # ids, and a missing PR-template doc each fail.
        tpl = root / ".github/ISSUE_TEMPLATE"
        tpl.mkdir(parents=True)
        (root / "docs/GUIDE.md").write_text("")
        (tpl / "config.yml").write_text(
            "contact_links:\n  - name: Guide\n    url: https://"
            "github.com/crabbyfiles/crabbyfiles/blob/main/"
            "docs/GUIDE.md\n"
        )
        (tpl / "bug.yml").write_text(
            "name: Bug\ndescription: Broken\nbody:\n"
            "  - type: input\n    id: version\n"
            "  - type: textarea\n    id: what\n"
        )
        (root / ".github/pull_request_template.md").write_text(
            "Update docs/GUIDE.md\n"
        )
        assert github_template_problems(root) == []
        (tpl / "config.yml").write_text(
            "contact_links:\n  - name: Guide\n    url: https://"
            "github.com/oldowner/crabbyfiles/blob/main/"
            "docs/GONE.md\n"
        )
        (tpl / "bug.yml").write_text(
            "name: Bug\ndescription: Broken\nbody:\n"
            "  - type: input\n    id: version\n"
            "  - type: textarea\n    id: version\n"
        )
        (root / ".github/pull_request_template.md").write_text(
            "Update docs/GONE.md\n"
        )
        problems = github_template_problems(root)
        assert len(problems) == 3, problems
        # GitHub doc-URL pin: current owner, existing blob
        # target and workflow pass (personal profile links are
        # not repo URLs); stale owner, missing blob target,
        # and missing workflow each fail.
        (root / "SECURITY.md").write_text("")
        (root / "CONTRIBUTORS.md").write_text(
            "[Roshan](https://github.com/roshan1595)\n"
        )
        workflows = root / ".github/workflows"
        workflows.mkdir(parents=True)
        (workflows / "ci.yml").write_text("")
        (root / "README.md").write_text(
            "[![CI](https://github.com/crabbyfiles/crabbyfiles/"
            "actions/workflows/ci.yml/badge.svg)](https://"
            "github.com/crabbyfiles/crabbyfiles/actions/"
            "workflows/ci.yml) [guide](https://github.com/"
            "crabbyfiles/crabbyfiles/blob/main/docs/GUIDE.md)\n"
        )
        assert github_url_problems(root) == []
        (root / "README.md").write_text(
            "https://github.com/oldowner/crabbyfiles/releases "
            "https://github.com/crabbyfiles/crabbyfiles/blob/"
            "main/docs/GONE.md https://github.com/crabbyfiles/"
            "crabbyfiles/actions/workflows/gone.yml\n"
        )
        problems = github_url_problems(root)
        assert len(problems) == 3, problems
        # Version/snapshot pin: matching claims pass, stale fail.
        (root / "crates/app").mkdir(parents=True)
        (root / "crates/app/Cargo.toml").write_text('version = "0.2.0"\n')
        (root / "README.md").write_text("Pre-release **0.2.0** in development\n")
        (root / "CHANGELOG.md").write_text("(currently 0.2.0, pre-release)\n")
        (root / "docs/RELEASE_CHECKLIST.md").write_text(
            "## v0.2.0 status snapshot\n"
            "- Version 0.2.0 consistent across all 51 crate manifests\n"
            "- gallery (1,979 PNGs on `main` at refresh)\n"
            "- catalog matches source (451 typed actions),"
            " suite catalog 40 rows\n"
        )
        assert version_problems(root, 451, 1979, 51, 40) == []
        (root / "docs/RELEASE_CHECKLIST.md").write_text(
            "## v0.2.0 status snapshot\n"
            "- Version 0.2.0 consistent across all 51 crate manifests\n"
            "- gallery (1,970 PNGs on `main` at refresh)\n"
            "- catalog matches source (449 typed actions),"
            " suite catalog 40 rows\n"
        )
        problems = version_problems(root, 451, 1979, 51, 40)
        assert len(problems) == 2, problems
        # Changelog structure pin: ordered unique sections pass;
        # duplicate, out-of-order, bad-date, and missing-current
        # each fail.
        (root / "CHANGELOG.md").write_text(
            "# Changelog\n\n## [Unreleased]\n\n## [0.2.0] - unreleased\n\n"
            "## [0.1.3] - 2026-12-14\n\n## [Pre-0.1.0 notes]\n\n"
            "## [0.1.0] - 2026-12-13\n"
        )
        assert changelog_problems(root) == []
        (root / "CHANGELOG.md").write_text(
            "# Changelog\n\n## [0.1.0] - 2026-12-13\n\n"
            "## [0.1.3] - 2026-13-40\n\n## [0.1.3] - 2026-12-14\n"
        )
        problems = changelog_problems(root)
        # not-Unreleased-first, duplicate [0.1.3], bad date,
        # version+date out of order (0.1.0 before 0.1.3),
        # missing [0.2.0]
        assert len(problems) == 6, problems
        # License/security pin: full MIT + matching claims pass;
        # truncated license, relicensed crate, holder mismatch,
        # and a SECURITY.md without its reporting route fail.
        (root / "LICENSE").write_text(
            "MIT License\n\nCopyright (c) 2026 A Holder\n\n"
            "Permission is hereby granted, free of charge, to any\n"
            'person. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT\n'
            "WARRANTY. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT\n"
            "HOLDERS BE LIABLE.\n"
        )
        (root / "README.md").write_text(
            "![License: MIT](x)\nMIT — see [LICENSE](LICENSE). "
            "Copyright © 2026 A Holder.\n"
        )
        (root / "CONTRIBUTING.md").write_text(
            "CrabbyFiles is MIT-licensed (see `LICENSE`).\n"
        )
        (root / "crates/app/Cargo.toml").write_text(
            'version = "0.2.0"\nlicense = "MIT"\n'
        )
        (root / "docs/DEPENDENCY_AUDIT.md").write_text("")
        (root / "SECURITY.md").write_text(
            "Use private vulnerability reporting. **Scope:** parsers. "
            "See `docs/DEPENDENCY_AUDIT.md`. "
            "No telemetry is collected.\n"
        )
        assert license_security_problems(root) == []
        (root / "LICENSE").write_text(
            "MIT License\n\nCopyright (c) 2026 A Holder\n"
        )
        (root / "README.md").write_text(
            "![License: MIT](x)\nMIT — see [LICENSE](LICENSE). "
            "Copyright © 2026 Someone Else.\n"
        )
        (root / "crates/app/Cargo.toml").write_text(
            'version = "0.2.0"\nlicense = "Apache-2.0"\n'
        )
        (root / "SECURITY.md").write_text(
            "**Scope:** parsers. See `docs/GONE.md`.\n"
        )
        problems = license_security_problems(root)
        # 3 missing clauses, holder mismatch, relicensed crate,
        # missing reporting route, missing no-telemetry claim,
        # missing referenced doc
        assert len(problems) == 8, problems
        # Gallery index pin: refs == disk + TOC counts pass;
        # an unindexed shot, a dangling ref, a duplicate ref,
        # and a stale TOC count each fail.
        shots_dir = root / "screenshots/apps/demo"
        shots_dir.mkdir(parents=True)
        (shots_dir / "demo-light.png").write_bytes(b"")
        (shots_dir / "demo-dark.png").write_bytes(b"")
        gallery = (
            "- [apps/demo](#appsdemo) — 2 shots. Demo\n"
            '<img src="apps/demo/demo-light.png">\n'
            '<img src="apps/demo/demo-dark.png">\n'
        )
        assert gallery_index_problems(root, gallery) == []
        (shots_dir / "demo-glass.png").write_bytes(b"")
        problems = gallery_index_problems(
            root, gallery + '<img src="apps/demo/demo-light.png">\n'
            '<img src="apps/demo/demo-gone.png">\n')
        # unindexed glass, duplicate light, dangling gone,
        # TOC 2 vs disk 3
        assert len(problems) == 4, problems
        # Secondary-count + stacked-header pin: matching
        # ARCHITECTURE/draft claims and every gallery header
        # pass; a stale second header, ARCHITECTURE count, and
        # draft re-measure count each fail.
        assert gallery_header_problems(
            "**3 screenshots.** a\n**3 screenshots.** b\n", 3) == []
        assert len(gallery_header_problems(
            "**3 screenshots.** a\n**2 screenshots.** b\n", 3)) == 1
        assert len(gallery_header_problems("no claim\n", 3)) == 1
        (root / "docs/releases").mkdir(parents=True, exist_ok=True)
        (root / "docs/ARCHITECTURE.md").write_text(
            "**51 crates**, **2,127 screenshots**,"
            " **691 typed actions**\n")
        (root / "docs/releases/v0.2.0-draft-notes.md").write_text(
            "(2,127 PNGs on `main` at re-measure; catalog 691"
            " typed actions, suite 40 rows, 51 crates)\n")
        assert secondary_count_problems(
            root, 691, 2127, 51, 40) == []
        (root / "docs/ARCHITECTURE.md").write_text(
            "**50 crates**, **2,120 screenshots**,"
            " **690 typed actions**\n")
        (root / "docs/releases/v0.2.0-draft-notes.md").write_text(
            "(2,120 PNGs on `main`; catalog 690 typed actions,"
            " suite 39 rows, 50 crates)\n")
        problems = secondary_count_problems(root, 691, 2127, 51, 40)
        assert len(problems) == 7, problems
    return True


if __name__ == "__main__":
    args = sys.argv[1:]
    if args not in ([], ["--self-test"]):
        print("usage: check-release-facts.py [--self-test]",
              file=sys.stderr)
        sys.exit(2)
    try:
        if args == ["--self-test"]:
            self_test()
            print("check-release-facts self-test: OK")
        problems = check(ROOT)
    except (OSError, UnicodeDecodeError) as exc:
        print(f"cannot read checked tree: {exc}", file=sys.stderr)
        sys.exit(1)
    for p in problems:
        print(f"release-facts drift: {p}")
    if problems:
        sys.exit(1)
    print(
        f"release facts OK: catalog {catalog_size(ROOT)} typed actions, "
        f"suite {suite_rows(ROOT)} rows, {screenshot_count(ROOT)} screenshots, "
        f"{crate_count(ROOT)} crates, draft notes labelled unpublished"
    )

#!/usr/bin/env python3
"""Drift-check public release facts against source truth.

Guards the counts that silently stale between releases:
- README agent-catalog "N typed actions" vs the host-side
  catalog size asserted in crates/crabby-agent/tests/bus.rs.
- Draft release notes suite-catalog row claim vs
  packaging/suite-apps.tsv data rows.
- README exact screenshot count vs PNGs on disk under
  screenshots/ and the gallery header in screenshots/README.md.
- README "**N crates**" vs crate directories under crates/.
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

Read-only. Exit 1 with one line per drift.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def catalog_size(root):
    bus = (root / "crates/crabby-agent/tests/bus.rs").read_text()
    m = re.search(r"assert_eq!\(reg\.descriptors\(\)\.len\(\), (\d+)\)", bus)
    return int(m.group(1)) if m else None


def suite_rows(root):
    lines = (root / "packaging/suite-apps.tsv").read_text().splitlines()
    data = [l for l in lines if l and not l.startswith("#")]
    return len(data) - 1  # header


def screenshot_count(root):
    return sum(1 for _ in (root / "screenshots").rglob("*.png"))


def crate_count(root):
    return sum(1 for p in (root / "crates").iterdir() if p.is_dir())


def check(root):
    problems = []
    size = catalog_size(root)
    if size is None:
        problems.append("catalog size assert not found in bus.rs")
    else:
        readme = (root / "README.md").read_text()
        claims = [int(n) for n in re.findall(r"\*\*(\d+) typed actions\*\*", readme)]
        if not claims:
            problems.append("README makes no typed-actions claim")
        for n in claims:
            if n != size:
                problems.append(f"README claims {n} typed actions, source catalog is {size}")
    readme = (root / "README.md").read_text()
    shots = screenshot_count(root)
    claims = [int(n) for n in re.findall(r"(\d+) screenshots organized", readme)]
    if not claims:
        problems.append("README makes no exact screenshot-count claim")
    for n in claims:
        if n != shots:
            problems.append(f"README claims {n} screenshots, disk has {shots}")
    gallery = (root / "screenshots/README.md").read_text()
    m = re.search(r"\*\*(\d+) screenshots\.\*\*", gallery)
    if not m:
        problems.append("gallery header makes no screenshot-count claim")
    elif int(m.group(1)) != shots:
        problems.append(f"gallery header claims {m.group(1)} screenshots, disk has {shots}")
    crates = crate_count(root)
    claims = [int(n) for n in re.findall(r"\*\*(\d+) crates\*\*", readme)]
    if not claims:
        problems.append("README makes no crate-count claim")
    for n in claims:
        if n != crates:
            problems.append(f"README claims {n} crates, crates/ has {crates}")
    rows = suite_rows(root)
    draft = (root / "docs/releases/v0.2.0-draft-notes.md").read_text()
    m = re.search(r"suite-apps\.tsv`, (\d+) rows", draft)
    if not m:
        problems.append("draft notes make no suite-apps.tsv row claim")
    elif int(m.group(1)) != rows:
        problems.append(f"draft notes claim {m.group(1)} suite rows, tsv has {rows}")
    if "DRAFT release notes (not published)" not in draft:
        problems.append("draft notes lost their DRAFT/not-published label")
    if "no `v0.2.0` tag" not in draft:
        problems.append("draft notes no longer state no v0.2.0 tag exists")
    problems.extend(doc_path_problems(root))
    problems.extend(github_template_problems(root))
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
        text = doc.read_text()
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
        for target in re.findall(r"\]\(([^)\s]+)\)", text):
            if target.startswith(("http://", "https://", "#", "mailto:")):
                continue
            local = target.split("#")[0]
            if local and not (doc.parent / local).exists():
                problems.append(f"{rel} links to missing {target}")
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
        text = path.read_text()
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
        assert len(problems) == 3, problems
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
    return True


if __name__ == "__main__":
    if "--self-test" in sys.argv:
        self_test()
        print("check-release-facts self-test: OK")
    problems = check(ROOT)
    for p in problems:
        print(f"release-facts drift: {p}")
    if problems:
        sys.exit(1)
    print(
        f"release facts OK: catalog {catalog_size(ROOT)} typed actions, "
        f"suite {suite_rows(ROOT)} rows, {screenshot_count(ROOT)} screenshots, "
        f"{crate_count(ROOT)} crates, draft notes labelled unpublished"
    )

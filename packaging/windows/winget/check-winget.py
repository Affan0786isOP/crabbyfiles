#!/usr/bin/env python3
"""Static winget manifest check -- NOT a winget validate/submission.

No winget tooling exists on the dev VM/CI and nothing here is
submitted (submission is Roshan-gated). This guards what can be
verified honestly without it, and fails on drift:

- each manifest set (the top-level set and every draft-*/ set) has
  exactly the three files winget expects (version, defaultLocale,
  installer), all agreeing on PackageIdentifier, PackageVersion and
  ManifestVersion, with DefaultLocale == PackageLocale;
- InstallerType/Scope agree across sets (inno, user);
- a draft-* set's version matches crates/app/Cargo.toml and its
  InstallerUrl/InstallerSha256 stay REPLACE_WITH placeholders --
  the draft installer asset does not exist yet, so a real-looking
  URL or hash there would be a fake claim;
- the top-level set's InstallerUrl is the https GitHub release URL
  for its own version, and its InstallerSha256 is either the
  REPLACE_WITH placeholder or a full 64-hex digest, never a
  truncated/invented value.

Still owed before any winget submission: publish the release asset,
fill the real URL/SHA256, and run `winget validate` on Windows.
This script never claims that proof. Stdlib only; exit 1 on drift.
"""
import os
import stat
import argparse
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

ROOT = pathlib.Path(__file__).resolve().parents[3]


def field(text, name):
    m = re.search(rf"^{name}:\s*(\S+)\s*$", text, re.M)
    return m.group(1) if m else None


def check_set(directory, problems):
    files = sorted(directory.glob("*.yaml"))
    if len(files) != 3:
        problems.append(f"{directory.name}: expected 3 yaml files, "
                        f"found {len(files)}")
        return None
    parsed = {}
    for f in files:
        text = read_text_bounded(f)
        mtype = field(text, "ManifestType")
        if mtype in parsed:
            problems.append(f"{directory.name}: duplicate ManifestType {mtype}")
        parsed[mtype] = (f.name, text)
    if set(parsed) != {"version", "defaultLocale", "installer"}:
        problems.append(f"{directory.name}: ManifestTypes "
                        f"{sorted(k for k in parsed if k)} != "
                        "version/defaultLocale/installer")
        return None
    for key in ("PackageIdentifier", "PackageVersion", "ManifestVersion"):
        values = {field(t, key) for _, t in parsed.values()}
        if len(values) != 1 or None in values:
            problems.append(f"{directory.name}: {key} desync {sorted(str(v) for v in values)}")
    if (field(parsed["version"][1], "DefaultLocale")
            != field(parsed["defaultLocale"][1], "PackageLocale")):
        problems.append(f"{directory.name}: DefaultLocale != PackageLocale")
    installer = parsed["installer"][1]
    return {
        "version": field(parsed["version"][1], "PackageVersion"),
        "type": field(installer, "InstallerType"),
        "scope": field(installer, "Scope"),
        "url": (re.search(r"InstallerUrl:\s*(\S+)", installer) or [None, None])[1],
        "sha": (re.search(r"InstallerSha256:\s*(\S+)", installer) or [None, None])[1],
    }


def check(root):
    problems = []
    winget = root / "packaging/windows/winget"
    top = check_set(winget, problems)
    drafts = sorted(p for p in winget.glob("draft-*") if p.is_dir())
    if not drafts:
        problems.append("no draft-* manifest set found")
    cargo = read_text_bounded((root / "crates/app/Cargo.toml"))
    app_version = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M).group(1)
    sets = [("top-level", top)]
    for draft in drafts:
        info = check_set(draft, problems)
        sets.append((draft.name, info))
        if info is None:
            continue
        if info["version"] != app_version:
            problems.append(f"{draft.name}: version {info['version']} != "
                            f"crates/app {app_version}")
        for key in ("url", "sha"):
            if not (info[key] or "").startswith("REPLACE_WITH"):
                problems.append(f"{draft.name}: {key} must stay a "
                                "REPLACE_WITH placeholder until the "
                                "release asset exists")
    kinds = {(i["type"], i["scope"]) for _, i in sets if i}
    if kinds != {("inno", "user")}:
        problems.append(f"InstallerType/Scope desync: {sorted(str(k) for k in kinds)}")
    if top:
        want = (f"https://github.com/crabbyfiles/crabbyfiles/releases/"
                f"download/v{top['version']}/")
        if not (top["url"] or "").startswith(want) \
                or top["version"] not in top["url"].rsplit("/", 1)[-1]:
            problems.append(f"top-level InstallerUrl {top['url']} is not "
                            f"the v{top['version']} release asset URL")
        sha = top["sha"] or ""
        if not sha.startswith("REPLACE_WITH") \
                and not re.fullmatch(r"[0-9a-fA-F]{64}", sha):
            problems.append("top-level InstallerSha256 is neither the "
                            "placeholder nor a full 64-hex digest")
    return problems


def main():
    ap = argparse.ArgumentParser(allow_abbrev=False)
    ap.add_argument("--root", type=pathlib.Path, default=ROOT)
    if sum(a == "--root" or a.startswith("--root=") for a in sys.argv[1:]) > 1:
        ap.error("--root given more than once")
    args = ap.parse_args()
    problems = check(args.root)
    for p in problems:
        print(f"winget drift: {p}")
    if problems:
        return 1
    print("check-winget: manifest sets in sync, draft placeholders "
          "honest (static only; winget validate/submission still owed)")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, UnicodeDecodeError) as exc:
        print(f"cannot read checked tree: {exc}", file=sys.stderr)
        sys.exit(1)

#!/usr/bin/env python3
"""Validate the Microsoft Store listing draft (listing.json).

Checks the Partner Center constraints that can be verified
offline, so submission-day surprises are found in CI instead:

* required fields present, description/feature/keyword limits
  (description <= 10000 chars, short description <= 1000,
  <= 20 features of <= 200 chars, <= 7 keywords of <= 30 chars)
* privacy/support URLs are https (privacy URL is mandatory:
  the app connects to a network at user direction)
* declarations match the no-telemetry reality in
  docs/PRIVACY.md (no personal-info collection, no ads/IAP
  unless the docs change first)
* 1..10 screenshots exist, are PNG, and meet the desktop
  Store size floor (1366x768 .. 3840x2160)
* store logo is exactly 300x300 PNG; app icon >= 512x512 PNG

Exit 0 = submittable listing assets, 1 = problems listed.
This validates assets only; it does not submit anything and
does not prove the privacy URL is live (check that by hand
before submitting: see docs/PRIVACY_STORE.md).
"""
import os
import stat
import json
import struct
import sys
from pathlib import Path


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

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]


def png_size(path):
    data = read_head_bounded(Path(path), 24)
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n":
        return None
    return struct.unpack(">II", data[16:24])


def validate(listing, repo=REPO):
    problems = []

    def need(cond, msg):
        if not cond:
            problems.append(msg)

    for field in ("app_name", "publisher_display_name", "category",
                  "privacy_url", "support_email", "short_description",
                  "description", "features", "keywords",
                  "screenshots", "icons"):
        need(bool(listing.get(field)), f"missing/empty field: {field}")
    if problems:
        return problems

    need(len(listing["app_name"]) <= 256, "app_name over 256 chars")
    need(len(listing["description"]) <= 10000,
         f"description {len(listing['description'])} chars > 10000")
    need(len(listing["short_description"]) <= 1000,
         "short_description over 1000 chars")
    need(1 <= len(listing["features"]) <= 20,
         f"{len(listing['features'])} features (want 1..20)")
    for f in listing["features"]:
        need(len(f) <= 200, f"feature over 200 chars: {f[:40]}...")
    need(len(listing["keywords"]) <= 7,
         f"{len(listing['keywords'])} keywords (max 7)")
    for k in listing["keywords"]:
        need(len(k) <= 30, f"keyword over 30 chars: {k}")

    for field in ("privacy_url", "support_url"):
        url = listing.get(field, "")
        if url:
            need(url.startswith("https://"), f"{field} must be https: {url}")
    need("@" in listing["support_email"], "support_email looks invalid")

    # Declarations must match docs/PRIVACY.md reality. Flipping
    # any of these requires updating the privacy docs first.
    need(listing.get("collects_personal_information") is False,
         "collects_personal_information must be false (docs/PRIVACY.md: no telemetry)")
    need(listing.get("advertising") is False,
         "advertising must be false (no ads in app)")
    need(listing.get("in_app_purchases") is False,
         "in_app_purchases must be false (no monetization in app)")
    # Must match AppxManifest.xml.in exactly: runFullTrust (packaged
    # Win32) + privateNetworkClientServer (opt-in LAN nearby
    # sharing). internetClient is deliberately absent (offline,
    # no telemetry); adding any capability needs manifest + cert
    # notes justification first.
    need(set(listing.get("capabilities", [])) ==
         {"runFullTrust", "privateNetworkClientServer"},
         f"capabilities {listing.get('capabilities')} != manifest set "
         "runFullTrust + privateNetworkClientServer")

    shots = listing["screenshots"]
    need(1 <= len(shots) <= 10, f"{len(shots)} screenshots (want 1..10)")
    for shot in shots:
        path = Path(repo) / shot
        if not path.is_file():
            problems.append(f"screenshot missing: {shot}")
            continue
        size = png_size(path)
        if size is None:
            problems.append(f"screenshot not a PNG: {shot}")
            continue
        w, h = size
        need(1366 <= w <= 3840 and 768 <= h <= 2160,
             f"screenshot {shot} is {w}x{h}; Store desktop "
             "screenshots must be 1366x768..3840x2160 "
             "(recapture at a larger window size)")

    logo = Path(repo) / listing["icons"].get("store_logo_300", "")
    need(png_size(logo) == (300, 300) if logo.is_file() else False,
         f"store logo must be an existing 300x300 PNG: {logo}")
    icon = Path(repo) / listing["icons"].get("app_icon_512", "")
    size = png_size(icon) if icon.is_file() else None
    need(size is not None and size[0] >= 512 and size[1] >= 512,
         f"app icon must be an existing PNG >=512x512: {icon}")
    return problems


def main(argv):
    args = argv[1:]
    if len(args) > 1 or (args and args[0].startswith("-")):
        print("usage: validate-store-listing.py [listing.json]",
              file=sys.stderr)
        return 2
    path = Path(args[0]) if args else HERE / "listing.json"
    try:
        listing = json.loads(read_text_bounded(path))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as e:
        print(f"Store listing NOT submittable: cannot read "
              f"{path}: {e}")
        return 1
    problems = validate(listing)
    if problems:
        print(f"Store listing NOT submittable ({len(problems)} problem(s)):")
        for p in problems:
            print(f"  FAIL: {p}")
        return 1
    print("Store listing assets OK (privacy URL liveness and "
          "Partner Center steps still manual: docs/PRIVACY_STORE.md)")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv))
    except (OSError, UnicodeDecodeError) as exc:
        print(f"cannot read checked tree: {exc}", file=sys.stderr)
        sys.exit(1)

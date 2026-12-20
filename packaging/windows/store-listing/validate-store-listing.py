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
import re
import struct
import sys
import zlib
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


MAX_PNG_BYTES = 64 * 1024 * 1024


def png_size(path):
    """(width, height) of a structurally sound PNG, else None.

    A 24-byte signature+dimensions header is not a PNG: walk the
    chunk stream (bounded, regular files only), verify every
    chunk CRC, require IHDR first (13 bytes), at least one IDAT,
    and IEND exactly at EOF with nothing trailing. This still
    does not decode pixels -- a CRC-valid but undecodable IDAT
    passes -- but a truncated/header-only fake cannot.
    """
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    except OSError:
        return None
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            return None
        total = 0

        def read_exact(count):
            nonlocal total
            chunks = []
            while count:
                chunk = os.read(fd, min(65536, count))
                if not chunk:
                    return None
                chunks.append(chunk)
                total += len(chunk)
                count -= len(chunk)
                if total > MAX_PNG_BYTES:
                    return None
            return b"".join(chunks)

        if read_exact(8) != b"\x89PNG\r\n\x1a\n":
            return None
        size = None
        seen_idat = False
        idat_bytes = 0
        first = True
        while True:
            header = read_exact(8)
            if header is None:
                return None
            length, tag = struct.unpack(">I", header[:4])[0], header[4:]
            if length > MAX_PNG_BYTES or not tag.isalpha() \
                    or not chr(tag[2]).isupper():
                return None
            if first and (tag != b"IHDR" or length != 13):
                return None
            if not first and tag == b"IHDR":
                return None
            crc = zlib.crc32(tag)
            remaining = length
            ihdr = b""
            while remaining:
                chunk = read_exact(min(65536, remaining))
                if chunk is None:
                    return None
                crc = zlib.crc32(chunk, crc)
                if first:
                    ihdr += chunk
                remaining -= len(chunk)
            stored = read_exact(4)
            if stored is None or struct.unpack(">I", stored)[0] != \
                    crc & 0xFFFFFFFF:
                return None
            if first:
                size = struct.unpack(">II", ihdr[:8])
                bit_depth, color_type, compression, filter_m, \
                    interlace = ihdr[8:13]
                # Valid IHDR field combinations only: a CRC-valid
                # header with color type 99 / bit depth 99 is not
                # a PNG any decoder accepts.
                valid_depths = {
                    0: (1, 2, 4, 8, 16), 2: (8, 16), 3: (1, 2, 4, 8),
                    4: (8, 16), 6: (8, 16)}
                if size[0] == 0 or size[1] == 0 \
                        or size[0] >= 2 ** 31 or size[1] >= 2 ** 31 \
                        or bit_depth not in valid_depths.get(
                            color_type, ()) \
                        or compression != 0 or filter_m != 0 \
                        or interlace not in (0, 1):
                    return None
                first = False
            elif tag == b"IDAT":
                seen_idat = True
                idat_bytes += length
            elif tag == b"IEND":
                if length != 0 or not seen_idat or idat_bytes == 0:
                    return None
                # Nothing may trail IEND.
                return size if os.read(fd, 1) == b"" else None
    except OSError:
        return None
    finally:
        os.close(fd)


def _repo_path(repo, rel):
    """Listing asset path contained in the repo, else None.

    Absolute paths, ``..`` escapes, and symlinks resolving
    outside the repo must not let an external PNG stand in for a
    checked-in screenshot/icon (false submittable verdict).
    """
    if not isinstance(rel, str) or not rel or "\\" in rel:
        return None
    candidate = Path(rel)
    if candidate.is_absolute():
        return None
    try:
        base = Path(repo).resolve()
        resolved = (base / candidate).resolve()
    except RuntimeError:
        # Symlink loop: resolve() raises RuntimeError, which
        # tracebacked instead of listing a problem.
        return None
    try:
        resolved.relative_to(base)
    except ValueError:
        return None
    return resolved


def _https_url_ok(url):
    """Plain https://host[:port][/path]: real DNS labels, an
    in-range port, no userinfo/control/backslash. The old regex
    accepted https://.. and https://host:99999/."""
    match = re.fullmatch(
        r"https://([A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?"
        r"(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)+)"
        r"(?::([0-9]{1,5}))?(/[A-Za-z0-9._~%/-]*)?", url)
    if not match:
        return False
    return not match.group(2) or 1 <= int(match.group(2)) <= 65535


def validate(listing, repo=REPO):
    problems = []

    def need(cond, msg):
        if not cond:
            problems.append(msg)

    if not isinstance(listing, dict):
        return ["listing must be a JSON object"]
    # Type-shape first: a string where a list belongs would
    # otherwise iterate character by character and pass the
    # count/length limits; a non-string where text belongs
    # crashed with a traceback instead of a listed problem.
    # Problem messages never echo field values (a listing that
    # accidentally carries a secret must not print it).
    for field in ("app_name", "publisher_display_name", "category",
                  "privacy_url", "support_email", "short_description",
                  "description"):
        need(isinstance(listing.get(field), str)
             and bool(listing[field].strip()),
             f"missing/empty/non-string field: {field}")
    for field in ("features", "keywords", "screenshots"):
        value = listing.get(field)
        need(isinstance(value, list) and bool(value)
             and all(isinstance(v, str) and v for v in value),
             f"missing/empty/non-string-list field: {field}")
    need(isinstance(listing.get("icons"), dict)
         and bool(listing["icons"]),
         "missing/empty/non-object field: icons")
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
        need(len(f) <= 200, "feature over 200 chars")
    need(len(listing["keywords"]) <= 7,
         f"{len(listing['keywords'])} keywords (max 7)")
    for k in listing["keywords"]:
        need(len(k) <= 30, "keyword over 30 chars")

    for field in ("privacy_url", "support_url"):
        url = listing.get(field, "")
        if url:
            need(isinstance(url, str) and _https_url_ok(url),
                 f"{field} must be an https URL with a host")
    need(re.fullmatch(r"[^@\s]+@[^@\s]+\.[^@\s]+",
                      listing["support_email"]) is not None,
         "support_email looks invalid")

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
    caps = listing.get("capabilities")
    need(isinstance(caps, list)
         and all(isinstance(c, str) for c in caps)
         and len(caps) == len(set(caps))
         and set(caps) == {"runFullTrust", "privateNetworkClientServer"},
         "capabilities != manifest set "
         "runFullTrust + privateNetworkClientServer")

    shots = listing["screenshots"]
    need(1 <= len(shots) <= 10, f"{len(shots)} screenshots (want 1..10)")
    need(len(shots) == len(set(shots)),
         "screenshots contain duplicates")
    seen_shots = set()
    for shot in shots:
        path = _repo_path(repo, shot)
        if path is None:
            problems.append(
                f"screenshot path escapes the repo: {shot!r}")
            continue
        # Aliases of one file (./shot.png, a symlink inside the
        # repo) are one screenshot, not several.
        if str(path) in seen_shots:
            problems.append(
                f"screenshots contain duplicates: {shot!r} "
                "resolves to an earlier screenshot")
            continue
        seen_shots.add(str(path))
        if not path.is_file():
            problems.append(f"screenshot missing: {shot!r}")
            continue
        size = png_size(path)
        if size is None:
            problems.append(f"screenshot not a PNG: {shot!r}")
            continue
        w, h = size
        need(1366 <= w <= 3840 and 768 <= h <= 2160,
             f"screenshot {shot!r} is {w}x{h}; Store desktop "
             "screenshots must be 1366x768..3840x2160 "
             "(recapture at a larger window size)")

    logo_rel = listing["icons"].get("store_logo_300", "")
    logo = _repo_path(repo, logo_rel)
    need(logo is not None and logo.is_file()
         and png_size(logo) == (300, 300),
         f"store logo must be an existing 300x300 PNG: {logo_rel!r}")
    icon_rel = listing["icons"].get("app_icon_512", "")
    icon = _repo_path(repo, icon_rel)
    size = png_size(icon) if icon is not None and icon.is_file() else None
    need(size is not None and size[0] >= 512 and size[1] >= 512,
         f"app icon must be an existing PNG >=512x512: {icon_rel!r}")
    return problems


def main(argv):
    args = argv[1:]
    if len(args) > 1 or (args and args[0].startswith("-")):
        print("usage: validate-store-listing.py [listing.json]",
              file=sys.stderr)
        return 2
    path = Path(args[0]) if args else HERE / "listing.json"

    def no_duplicate_keys(pairs):
        obj = {}
        for key, value in pairs:
            if key in obj:
                raise ValueError(f"duplicate JSON key {key!r}")
            obj[key] = value
        return obj

    try:
        # Duplicate keys last-win in json.loads (a bad first
        # privacy_url hidden by a good second); deep nesting
        # raises RecursionError and huge ints ValueError --
        # all listed problems, never tracebacks.
        listing = json.loads(read_text_bounded(path),
                             object_pairs_hook=no_duplicate_keys)
    except (OSError, UnicodeDecodeError, ValueError,
            RecursionError) as e:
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

#!/usr/bin/env python3
"""Static lockstep check for the Android companion (android/).

docs/ANDROID.md says Protocol.kt mirrors crates/core/src/nearby.rs
"must stay in lockstep", but nothing enforced it: the manifest
deep-link comment had already drifted to v=2 while the protocol is
v3. This checker pins, without an Android SDK:

- Protocol.kt constants vs nearby.rs (protocol version, service
  type modulo the NSD ".local" suffix, MAGIC, chunk/frame caps,
  every frame kind, secret-kind bytes, ct1_ token prefix);
- Noise.kt protocol name + prologue vs nearby.rs;
- Discovery.kt TXT keys (id/name/platform/fp/v) and version gate;
- NativePake.kt external funs vs the Rust JNI exports in
  crates/crabby-nearby-jni, and loadLibrary name vs its [lib] name;
- AndroidManifest.xml: exact permission set, cleartext off,
  crabby-share://pair deep link, share-sheet intents, and the
  deep-link comment version matching PROTOCOL_VERSION;
- Gradle: namespace/applicationId vs Kotlin package, min/target/
  compile SDK ordering, and the no-third-party-dependencies rule.

Static only: a Gradle build and on-device run are still owed
(docs/ANDROID.md); this proves source-level agreement, not that
the app compiles or interoperates.
"""
import os
import stat
import argparse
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
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP = ROOT / "android/app/src/main/java/com/crabbyfiles/app"
ANDROID_NS = "{http://schemas.android.com/apk/res/android}"

errors = []


def check(cond, msg):
    if not cond:
        errors.append(msg)


def read(path):
    return read_text_bounded(Path(path))


def num(expr):
    """Evaluate a simple integer literal / a * b expression."""
    expr = expr.strip().rstrip(";")
    parts = [p.strip() for p in expr.split("*")]
    val = 1
    for p in parts:
        val *= int(p, 0)
    return val


def rust_const(src, name):
    m = re.search(rf"\b{name}\s*:\s*[\w<>&' ]+?\s*=\s*([^;]+);", src)
    return m.group(1).strip() if m else None


def kotlin_const(src, name):
    m = re.search(rf"const val {name}(?::\s*\w+)?\s*=\s*([^\n/]+)", src)
    return m.group(1).strip() if m else None


def main():
    global ROOT, APP
    ap = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    ap.add_argument("--root", default=str(ROOT),
                    help="repo root to check (fixture testing)")
    if sum(a == "--root" or a.startswith("--root=") for a in sys.argv[1:]) > 1:
        ap.error("--root given more than once")
    ROOT = Path(ap.parse_args().root)
    APP = ROOT / "android/app/src/main/java/com/crabbyfiles/app"
    nearby = read(ROOT / "crates/core/src/nearby.rs")
    protocol = read(APP / "Protocol.kt")
    noise = read(APP / "Noise.kt")
    discovery = read(APP / "Discovery.kt")
    native = read(APP / "NativePake.kt")
    jni = read(ROOT / "crates/crabby-nearby-jni/src/lib.rs")
    jni_cargo = read(ROOT / "crates/crabby-nearby-jni/Cargo.toml")
    manifest_src = read(ROOT / "android/app/src/main/AndroidManifest.xml")
    gradle = read(ROOT / "android/app/build.gradle.kts")

    # --- Protocol constants: Kotlin vs Rust core ---
    for name in ["PROTOCOL_VERSION", "CHUNK_SIZE", "MAX_FRAME",
                 "FRAME_HEADER", "FRAME_CHUNK", "FRAME_DONE",
                 "FRAME_ACCEPT", "FRAME_REJECT", "FRAME_ACK",
                 "FRAME_PAKE_1", "FRAME_PAKE_2", "FRAME_HANDSHAKE_1",
                 "FRAME_HANDSHAKE_2", "FRAME_HANDSHAKE_3"]:
        r, k = rust_const(nearby, name), kotlin_const(protocol, name)
        check(r is not None, f"nearby.rs missing {name}")
        check(k is not None, f"Protocol.kt missing {name}")
        if r is not None and k is not None:
            check(num(r) == num(k),
                  f"{name}: nearby.rs={r} Protocol.kt={k}")

    version = num(rust_const(nearby, "PROTOCOL_VERSION"))

    r_svc = rust_const(nearby, "SERVICE_TYPE").strip('"')
    k_svc = kotlin_const(protocol, "SERVICE_TYPE").strip('"')
    check(r_svc == k_svc + ".local",
          f"SERVICE_TYPE: nearby.rs={r_svc} Protocol.kt={k_svc} "
          "(Kotlin NSD form omits .local)")

    r_magic = re.search(r'MAGIC[^=]*=\s*b"([^"]+)"', nearby).group(1)
    k_magic = re.search(r'val MAGIC = "([^"]+)"', protocol).group(1)
    check(r_magic == k_magic, f"MAGIC: nearby.rs={r_magic} Protocol.kt={k_magic}")
    check(r_magic.endswith(str(version)),
          f"MAGIC {r_magic} does not end with protocol version {version}")

    # Secret kinds: Rust consts vs Kotlin secretKind() literals.
    pin = num(rust_const(nearby, "SECRET_KIND_PIN"))
    tok = num(rust_const(nearby, "SECRET_KIND_TOKEN"))
    m = re.search(r'fun secretKind.*startsWith\("([^"]+)"\)\)\s*(\d+)\s*else\s*(\d+)',
                  protocol)
    check(m is not None, "Protocol.kt secretKind shape changed; update checker")
    if m:
        check(int(m.group(2)) == tok and int(m.group(3)) == pin,
              f"secretKind bytes: Kotlin tok={m.group(2)} pin={m.group(3)}, "
              f"Rust tok={tok} pin={pin}")
        check(f'"{m.group(1)}"' in nearby or m.group(1) in nearby,
              f"token prefix {m.group(1)} not found in nearby.rs")

    # --- Noise name + prologue ---
    for const_name in ["PROTOCOL_NAME", "PROLOGUE"]:
        r = re.search(rf'{const_name}[^=]*=\s*b"([^"]+)"', nearby).group(1)
        check(f'"{r}"' in noise, f"Noise.kt missing {const_name} {r!r} from nearby.rs")

    # --- Discovery TXT keys + version gate ---
    advertised = set(re.findall(r'setAttribute\("([^"]+)"', discovery))
    check(advertised == {"id", "name", "platform", "fp", "v"},
          f"Discovery.kt TXT keys {sorted(advertised)} != id/name/platform/fp/v")
    check('attr("v") != Protocol.PROTOCOL_VERSION.toString()' in discovery,
          "Discovery.kt must reject peers whose TXT v != PROTOCOL_VERSION")

    # --- JNI surface: Kotlin external funs vs Rust exports ---
    k_funs = set(re.findall(r"external fun (\w+)", native))
    r_funs = set(re.findall(r"fn Java_com_crabbyfiles_app_NativePake_(\w+)", jni))
    check(k_funs == r_funs,
          f"JNI mismatch: Kotlin {sorted(k_funs)} vs Rust {sorted(r_funs)}")
    lib = re.search(r'\[lib\]\s*\nname = "([^"]+)"', jni_cargo).group(1)
    check(f'System.loadLibrary("{lib}")' in native,
          f"NativePake loadLibrary must be {lib!r} (crabby-nearby-jni [lib] name)")

    # --- Manifest ---
    root = ET.fromstring(manifest_src)
    perms = {p.get(f"{ANDROID_NS}name") for p in root.iter("uses-permission")}
    check(perms == {
        "android.permission.INTERNET",
        "android.permission.ACCESS_NETWORK_STATE",
        "android.permission.ACCESS_WIFI_STATE",
        "android.permission.CHANGE_WIFI_MULTICAST_STATE",
        "android.permission.NEARBY_WIFI_DEVICES",
    }, f"manifest permissions drifted: {sorted(perms)}")
    app = root.find("application")
    check(app.get(f"{ANDROID_NS}usesCleartextTraffic") == "false",
          "manifest must keep usesCleartextTraffic=false")
    schemes = {(d.get(f"{ANDROID_NS}scheme"), d.get(f"{ANDROID_NS}host"))
               for d in root.iter("data") if d.get(f"{ANDROID_NS}scheme")}
    check(schemes == {("crabby-share", "pair")},
          f"manifest deep links drifted: {sorted(schemes)}")
    check(f"crabby-share://pair?v={version}" in manifest_src,
          f"manifest deep-link comment must say v={version}")
    check("crabby-share://pair?v=" in nearby or "pair?v={PROTOCOL_VERSION}" in nearby,
          "nearby.rs pairing URL shape changed; update checker")

    # --- Gradle + packages ---
    ns = re.search(r'namespace = "([^"]+)"', gradle).group(1)
    app_id = re.search(r'applicationId = "([^"]+)"', gradle).group(1)
    check(ns == app_id, f"gradle namespace {ns} != applicationId {app_id}")
    for kt in sorted(APP.glob("*.kt")):
        pkg = re.search(r"^package (\S+)", read(kt), re.M).group(1)
        check(pkg == ns, f"{kt.name} package {pkg} != gradle namespace {ns}")
    sdks = {k: int(re.search(rf"{k} = (\d+)", gradle).group(1))
            for k in ["compileSdk", "minSdk", "targetSdk"]}
    check(sdks["minSdk"] <= sdks["targetSdk"] <= sdks["compileSdk"],
          f"SDK ordering broken: {sdks}")
    deps = re.search(r"dependencies \{(.*?)\}", gradle, re.S).group(1)
    check(not re.search(r"\w+\(", deps),
          "android dependencies block must stay empty (no third-party deps)")

    if errors:
        print("check-android: FAIL")
        for e in errors:
            print(f"  - {e}")
        return 1
    print(f"check-android: OK (protocol v{version}, "
          f"{len(k_funs)} JNI funs, {len(perms)} permissions; "
          "static only, Gradle/device build still owed)")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, UnicodeDecodeError) as exc:
        print(f"cannot read checked tree: {exc}", file=sys.stderr)
        sys.exit(1)

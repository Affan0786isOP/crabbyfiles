#!/usr/bin/env python3
"""One offline release gate for the RELEASE_CHECKLIST quality gates.

CI is off until the pruned plan completes, and publish day is the
wrong time to discover that a checker, the packaging fixtures, or
the publish dry run drifted. This runs every offline-verifiable
gate from docs/RELEASE_CHECKLIST.md in checklist order and prints
one structured report:

  release-facts   packaging/check-release-facts.py (counts/docs)
  suite-catalog   packaging/check-suite-catalog.py (version pins)
  dependencies    packaging/check-dependencies.py (allowlist)
  workspace       packaging/check-workspace.py (metadata)
  doc-drift       packaging/distro/check-doc-drift.py
  test-packaging  packaging/test-packaging.py (fixtures)
  release-dry-run tools/signing/release-dry-run.py (publish path)
  fmt             cargo fmt --check (skipped honestly w/o cargo)
  workspace-tests cargo test --workspace (only --with-tests;
                  passed-test total parsed from the output)

Steps no offline command can prove — signing decision, real
Windows/Mac hardware smokes, tag/publish, winget/AUR submission —
are reported as MANUAL skips, never as passes. Nothing here
signs, publishes, uploads, or touches the network; the checkout
is only read (gates run their own temp fixtures).

Usage:
  release-gate.py [--root DIR] [--with-setup] [--with-tests]
                  [--only id,id] [--skip id,id]
                  [--timeout SECS] [--json PATH|-]

Exit: 0 = every selected gate passed (skips allowed),
1 = a gate failed or timed out, 2 = usage/root error.
"""

import argparse
import json
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

TAIL_CHARS = 4000
DEFAULT_TIMEOUT = 900
MAX_TIMEOUT = 86400


class _Once(argparse.Action):
    """Refuse a repeated flag instead of silently last-winning."""

    def __call__(self, parser, namespace, values, option_string=None):
        if getattr(namespace, self.dest + "_seen", False):
            parser.error(f"{option_string} given more than once")
        setattr(namespace, self.dest + "_seen", True)
        setattr(namespace, self.dest, values)


class _OnceTrue(_Once):
    def __init__(self, option_strings, dest, default=False, **kw):
        super().__init__(option_strings, dest, nargs=0, const=True,
                         default=default, **kw)

    def __call__(self, parser, namespace, values, option_string=None):
        super().__call__(parser, namespace, True, option_string)


_SECRET_KEY_RE = re.compile(
    r"SECRET|TOKEN|PASSWORD|PASSWD|CREDENTIAL|PRIVATE|KEY|AUTH|"
    r"BEARER|SESSION|COOKIE|DSN|DATABASE_URL", re.I)


def secret_values(env=None):
    """Values of secret-looking env vars, longest first.

    Gate subprocesses inherit the environment (some need it);
    their output must never echo a credential into the report
    tail or the JSON file. Very short values are skipped:
    redacting a 1-3 char string would mangle ordinary output
    and cannot be a real credential.
    """
    env = os.environ if env is None else env
    values = {v for k, v in env.items()
              if _SECRET_KEY_RE.search(k) and len(v) >= 4}
    return sorted(values, key=len, reverse=True)


def scrub(text, secrets):
    for value in secrets:
        text = text.replace(value, "[redacted]")
    return text


SYSTEM_JSON_PREFIXES = (
    "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot",
    "/proc", "/sys", "/dev", "/root", "/opt", "/System", "/Library",
    "/private/etc",
)


def check_json_destination(raw):
    """Problem string unless --json PATH is safe to write.

    Refuses control/doubled-slash/dot spellings, system paths, a
    symlinked path component, and an existing destination that
    is a symlink or non-regular (fifo/device/dir). The parent
    must already exist; the report is written temp+replace, so
    a hardlinked destination is not written through either.
    """
    if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in raw):
        return f"--json {raw!r} contains control characters"
    parts = raw.split("/")
    if "" in parts[1:-1] or "." in parts or ".." in parts:
        return (f"--json {raw!r} has doubled-slash or dot "
                "components; spell the report path plainly")
    path = Path(raw)
    absolute = path if path.is_absolute() else Path.cwd() / path
    spelled = str(absolute)
    if spelled in ("/", "/home", "/var") or any(
            spelled == prefix or spelled.startswith(prefix + "/")
            for prefix in SYSTEM_JSON_PREFIXES):
        return f"--json {raw!r} is inside a system directory"
    current = Path(absolute.anchor)
    for part in absolute.parent.parts[1:]:
        current = current / part
        try:
            mode = os.lstat(current).st_mode
        except FileNotFoundError:
            return f"--json parent directory {current} does not exist"
        except OSError as exc:
            return f"cannot stat --json path component {current}: {exc}"
        if stat.S_ISLNK(mode):
            if str(current) in ("/tmp", "/var") and os.readlink(
                    current) in ("private/tmp", "private/var",
                                 "/private/tmp", "/private/var"):
                continue
            return (f"--json path component {current} is a symlink; "
                    "refusing to write the report through it")
        if not stat.S_ISDIR(mode):
            return f"--json path component {current} is not a directory"
    try:
        mode = os.lstat(absolute).st_mode
    except FileNotFoundError:
        return None
    except OSError as exc:
        return f"cannot stat --json destination {absolute}: {exc}"
    if stat.S_ISLNK(mode) or not stat.S_ISREG(mode):
        return (f"--json destination {absolute} exists and is not "
                "a regular file; refusing to write through it")
    return None


def write_json_report(raw, text):
    """Atomic temp+replace write; problem string or None."""
    path = Path(raw)
    parent = path.parent if str(path.parent) else Path(".")
    try:
        fd, tmp = tempfile.mkstemp(dir=parent, prefix=".release-gate-")
    except OSError as exc:
        return f"cannot write --json {raw}: {exc}"
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as fh:
            fh.write(text)
        os.chmod(tmp, 0o644)
        os.replace(tmp, path)
    except OSError as exc:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        return f"cannot write --json {raw}: {exc}"
    return None

MANUAL_STEPS = [
    ("signing-decision", "Authenticode/Developer ID decision (Roshan)"),
    ("hardware-smoke", "clean Windows 10/11 + real-Mac install smoke"),
    ("publish", "tag, GitHub Release assets, SHA256SUMS upload (Chief)"),
    ("store-submission", "winget/AUR submission after publish"),
]


def gate_defs(root, with_setup, with_tests):
    """(id, label, argv or None, skip_reason) in checklist order."""
    py = sys.executable
    dry = [py, str(root / "tools/signing/release-dry-run.py"),
           "--root", str(root)]
    if with_setup:
        dry.append("--with-setup")
    cargo = shutil.which("cargo")
    gates = [
        ("release-facts", "release facts drift check",
         [py, str(root / "packaging/check-release-facts.py")], None),
        ("suite-catalog", "suite catalog + version consistency",
         [py, str(root / "packaging/check-suite-catalog.py"),
          "--root", str(root)], None),
        ("dependencies", "dependency allowlist",
         [py, str(root / "packaging/check-dependencies.py"),
          "--root", str(root)], None),
        ("workspace", "workspace metadata",
         [py, str(root / "packaging/check-workspace.py"),
          "--root", str(root)], None),
        ("doc-drift", "distro doc drift",
         [py, str(root / "packaging/distro/check-doc-drift.py"),
          "--root", str(root)], None),
        ("test-packaging", "packaging fixture suite",
         [py, str(root / "packaging/test-packaging.py")], None),
        ("release-dry-run", "offline publish-path dry run", dry, None),
        ("fmt", "cargo fmt --check",
         [cargo, "fmt", "--check"] if cargo else None,
         None if cargo else "cargo not on PATH"),
    ]
    if with_tests:
        gates.append(
            ("workspace-tests", "cargo test --workspace",
             [cargo, "test", "--workspace"] if cargo else None,
             None if cargo else "cargo not on PATH"))
    return gates


MAX_GATE_TAIL_BYTES = 256 * 1024
_PASSED_RE = re.compile(r"test result: ok\. (\d{1,9}) passed")


def count_passed_tests(output):
    """Sum `test result: ok. N passed` lines from cargo output.

    The digit cap matters: an unbounded \\d+ over hostile gate
    output (a several-thousand-digit count) trips Python's
    int-string conversion limit as an uncaught ValueError.
    """
    return sum(int(n) for n in _PASSED_RE.findall(output))


def run_gate(argv, root, timeout):
    """Run one gate; (status, seconds, detail, tail, passed).

    The gate runs in its own session/process group so a timeout
    kills the whole tree (a gate that spawned a sleeper must not
    leave it running past the report). Output is drained by a
    reader thread retaining only a bounded tail: communicate()
    loaded a gate's entire output, so a checker printing
    gigabytes exhausted memory long before the timeout. The
    passed-test total is counted streaming, line by line, so
    bounding the tail cannot lose earlier cargo results.
    """
    env = dict(os.environ)
    env["CARGO_TERM_COLOR"] = "never"
    env["CRABBY_RELEASE_GATE"] = "1"
    start = time.monotonic()
    try:
        proc = subprocess.Popen(
            argv, cwd=root, env=env, stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT, start_new_session=True)
    except OSError as exc:
        return ("fail", time.monotonic() - start,
                f"could not start: {exc}", "", 0)
    tail = bytearray()
    passed = [0]

    def drain():
        pending = b""
        try:
            while True:
                chunk = proc.stdout.read(65536)
                if not chunk:
                    break
                tail.extend(chunk)
                if len(tail) > MAX_GATE_TAIL_BYTES:
                    del tail[:len(tail) - MAX_GATE_TAIL_BYTES]
                pending += chunk
                while b"\n" in pending:
                    line, pending = pending.split(b"\n", 1)
                    passed[0] += count_passed_tests(
                        line.decode("utf-8", "replace"))
                if len(pending) > 65536:
                    # A result line is short; a huge unterminated
                    # line is discarded, not buffered whole.
                    pending = b""
        except (OSError, ValueError):
            pass
        finally:
            if pending:
                passed[0] += count_passed_tests(
                    pending.decode("utf-8", "replace"))

    reader = threading.Thread(target=drain, daemon=True)
    reader.start()
    timed_out = False
    try:
        proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        try:
            os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
        except (OSError, AttributeError):
            proc.kill()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            pass
    reader.join(timeout=10)
    out = bytes(tail).decode("utf-8", "replace")
    secs = time.monotonic() - start
    if timed_out:
        return ("fail", secs, f"timed out after {timeout}s",
                out, passed[0])
    if proc.returncode == 0:
        return ("pass", secs, "", out, passed[0])
    return ("fail", secs, f"exit {proc.returncode}", out, passed[0])


def parse_id_list(value, known, flag):
    if value is None:
        return None
    ids = [part.strip() for part in value.split(",")]
    unknown = [i for i in ids if i not in known]
    if unknown or not ids or len(set(ids)) != len(ids):
        raise ValueError(
            f"{flag}: unknown gate id(s): {', '.join(unknown) or '(empty)'}"
            f" (known: {', '.join(sorted(known))})")
    return set(ids)


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Offline RELEASE_CHECKLIST quality gates, one report.",
        allow_abbrev=False)
    parser.add_argument("--root", action=_Once, type=str, default=None,
                        help="checkout root (default: two levels up)")
    parser.add_argument("--with-setup", action=_OnceTrue,
                        help="dry run expects the setup.exe asset too")
    parser.add_argument("--with-tests", action=_OnceTrue,
                        help="also run cargo test --workspace (slow)")
    parser.add_argument("--only", action=_Once, default=None,
                        help="comma-separated gate ids to run")
    parser.add_argument("--skip", action=_Once, default=None,
                        help="comma-separated gate ids to skip")
    parser.add_argument("--timeout", action=_Once, type=int,
                        default=DEFAULT_TIMEOUT,
                        help="per-gate timeout seconds (default 900)")
    parser.add_argument("--json", action=_Once, default=None,
                        metavar="PATH",
                        help="write JSON report to PATH ('-' = stdout)")
    args = parser.parse_args(argv)
    # Explicit empty values refuse: --json "" used to silently
    # write no report and still exit 0; --root "" checked cwd.
    for flag, value in (("--root", args.root), ("--only", args.only),
                        ("--skip", args.skip), ("--json", args.json)):
        if value == "":
            print(f"release-gate: {flag} must not be empty",
                  file=sys.stderr)
            return 2

    if not 1 <= args.timeout <= MAX_TIMEOUT:
        print(f"release-gate: --timeout must be between 1 and "
              f"{MAX_TIMEOUT} seconds", file=sys.stderr)
        return 2
    if args.json and args.json != "-":
        problem = check_json_destination(args.json)
        if problem:
            print(f"release-gate: {problem}", file=sys.stderr)
            return 2
    root = (Path(args.root) if args.root is not None
            else Path(__file__).resolve().parents[2]).resolve()
    if not (root / "Cargo.toml").is_file() or \
            not (root / "packaging").is_dir():
        print(f"release-gate: {root} is not a CrabbyFiles checkout "
              "(no Cargo.toml + packaging/)", file=sys.stderr)
        return 2

    gates = gate_defs(root, args.with_setup, args.with_tests)
    known = {g[0] for g in gates}
    try:
        only = parse_id_list(args.only, known, "--only")
        skip = parse_id_list(args.skip, known, "--skip") or set()
    except ValueError as exc:
        print(f"release-gate: {exc}", file=sys.stderr)
        return 2
    if only is not None and only & skip:
        print("release-gate: --only and --skip overlap: "
              + ", ".join(sorted(only & skip)), file=sys.stderr)
        return 2

    results = []
    for gate_id, label, cmd, skip_reason in gates:
        if only is not None and gate_id not in only:
            continue
        if gate_id in skip:
            results.append({"id": gate_id, "label": label,
                            "status": "skip", "seconds": 0.0,
                            "detail": "skipped by --skip"})
            continue
        if cmd is None:
            results.append({"id": gate_id, "label": label,
                            "status": "skip", "seconds": 0.0,
                            "detail": skip_reason or "unavailable"})
            continue
        status, secs, detail, output, passed_count = run_gate(
            cmd, root, args.timeout)
        secrets = secret_values()
        detail = scrub(detail, secrets)
        output = scrub(output, secrets)
        entry = {"id": gate_id, "label": label, "status": status,
                 "seconds": round(secs, 2), "detail": detail}
        if gate_id == "workspace-tests" and status == "pass":
            entry["detail"] = f"{passed_count} tests passed"
        if status == "fail" and output.strip():
            entry["tail"] = output.strip()[-TAIL_CHARS:]
        results.append(entry)

    manual = [{"id": i, "label": label, "status": "manual",
               "detail": "not offline-verifiable; checklist step"}
              for i, label in MANUAL_STEPS]
    failed = [r for r in results if r["status"] == "fail"]
    passed = [r for r in results if r["status"] == "pass"]
    skipped = [r for r in results if r["status"] == "skip"]

    report_text = scrub(json.dumps(
        {"root": str(root), "gates": results, "manual": manual},
        indent=2) + "\n", secret_values())
    if args.json == "-":
        print(report_text, end="")
    else:
        for r in results:
            mark = {"pass": "PASS", "fail": "FAIL",
                    "skip": "SKIP"}[r["status"]]
            line = f"{mark} {r['id']} ({r['seconds']:.1f}s) {r['label']}"
            if r["detail"]:
                line += f" — {r['detail']}"
            print(line)
            if r["status"] == "fail" and r.get("tail"):
                for tail_line in r["tail"].splitlines()[-15:]:
                    print(f"    | {tail_line}")
        for m in manual:
            print(f"MANUAL {m['id']} — {m['label']}")
        print(f"release-gate: {len(passed)} passed, {len(failed)} failed, "
              f"{len(skipped)} skipped, {len(manual)} manual")
        if args.json:
            # Re-check at write time: the destination was vetted
            # before the gates ran, and a parent component swapped
            # for a symlink during a long gate must not redirect
            # the report.
            problem = check_json_destination(args.json) or \
                write_json_report(args.json, report_text)
            if problem:
                print(f"release-gate: {problem}", file=sys.stderr)
                return 2
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

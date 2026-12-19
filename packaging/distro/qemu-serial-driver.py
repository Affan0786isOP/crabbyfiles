#!/usr/bin/env python3
"""Serial-console driver for QEMU harness boots that need input.

The persistence LUKS variant (PERSISTENCE.md test plan item 3)
boots with console=ttyS0 and live-boot asks for the LUKS
passphrase on that console. A plain `-serial file:` log cannot
answer, so this driver spawns QEMU with `-serial stdio`, watches
the output for an unlock prompt, and types the passphrase.

The passphrase is read from an inherited file descriptor
(--passphrase-fd, default 3), never from argv, the environment,
or the kernel command line, and is redacted from the log even
if the guest console echoes it back.
Only prompt-shaped lines trigger entry: a line asking to unlock
a disk / enter a passphrase and ending in a colon. Each prompt
gets one entry, up to --max-prompts (cryptsetup retries a wrong
passphrase; the wrong-passphrase boot relies on that, then must
fail closed without the success marker).

Exit status:
  0  --expect marker seen (and --expect-absent not seen), or,
     with --fail-closed, the passphrase prompt was seen and the
     --expect-absent marker never appeared before the guest
     exited or the timeout hit.
  1  anything else (marker missing, absent-marker present,
     no prompt in fail-closed mode, spawn failure).
The full serial output is always written to --log.
"""

import argparse
import os
import re
import select
import stat
import subprocess
import sys
import time

PROMPT_RE = re.compile(
    r"(?i)(please unlock|unlock disk|enter passphrase|"
    r"passphrase for|enter password for)[^\n]*:\s*$"
)


SYSTEM_LOG_PREFIXES = (
    "/bin/", "/boot/", "/dev/", "/etc/", "/lib/", "/lib64/",
    "/proc/", "/root/", "/sbin/", "/sys/", "/usr/", "/var/",
)


def open_log(path):
    """Open the serial log for writing, refusing unsafe targets.

    The log is truncated and written for the whole boot, so it
    must never land through a link: a symlinked log or parent
    component, a non-regular existing log, a system path, and
    dot/doubled-slash spellings are refused (same rules as the
    qemu-boot-test.sh serial-log guard). An existing regular log
    is overwritten -- intended. Raises ValueError with the
    refusal reason; OSError from the open itself propagates.
    """
    parts = path.split("/")
    if (not path or path.startswith("-")
            or any(part in (".", "..") for part in parts)
            or "//" in path
            or any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in path)):
        raise ValueError("unsafe serial log path: %r" % path)
    absolute = path if path.startswith("/") else os.path.join(
        os.getcwd(), path)
    if absolute.startswith(SYSTEM_LOG_PREFIXES):
        raise ValueError(
            "refusing system path as serial log: %s" % path)
    parent = os.path.dirname(path) or "."
    prefix = "/" if parent.startswith("/") else "."
    for part in parent.strip("/").split("/"):
        if not part:
            continue
        prefix = os.path.join(prefix, part)
        if os.path.islink(prefix):
            raise ValueError(
                "refusing symlinked serial log directory "
                "component: %s" % prefix)
    if not os.path.isdir(parent):
        raise ValueError(
            "serial log directory not found: %s" % parent)
    # No O_TRUNC yet: truncating before the hard-link check
    # would destroy the victim the check exists to protect.
    flags = os.O_WRONLY | os.O_CREAT | os.O_NONBLOCK
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        fd = os.open(path, flags, 0o600)
    except OSError as exc:
        if os.path.islink(path):
            raise ValueError(
                "refusing symlinked serial log: %s" % path)
        raise
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            raise ValueError(
                "serial log exists and is not a regular file: %s"
                % path)
        if st.st_nlink > 1:
            raise ValueError(
                "refusing hard-linked serial log: %s" % path)
        os.fchmod(fd, 0o600)
        os.ftruncate(fd, 0)
    except BaseException:
        os.close(fd)
        raise
    return os.fdopen(fd, "wb")


MAX_PASSPHRASE = 4096
PASSPHRASE_READ_SECS = 30
MAX_LOG_BYTES = 16 * 1024 * 1024
MAX_TIMEOUT_SECS = 7200


def read_passphrase(fd):
    """Bounded passphrase read with a deadline.

    At most MAX_PASSPHRASE bytes before the newline, and the
    whole read must finish within PASSPHRASE_READ_SECS: a
    trickling or endless fd must not hang the harness. Only the
    line terminator (LF, optional preceding CR) is removed --
    leading/trailing spaces are part of the passphrase and are
    never stripped/mangled.
    """
    deadline = time.monotonic() + PASSPHRASE_READ_SECS
    chunks, total = [], 0
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise SystemExit(
                "FAIL: passphrase read timed out on fd %d" % fd)
        try:
            ready, _, _ = select.select([fd], [], [], remaining)
        except (OSError, ValueError) as exc:
            raise SystemExit(
                "FAIL: passphrase fd %d unusable: %s" % (fd, exc))
        if not ready:
            raise SystemExit(
                "FAIL: passphrase read timed out on fd %d" % fd)
        try:
            chunk = os.read(fd, 4096)
        except OSError as exc:
            raise SystemExit(
                "FAIL: passphrase fd %d unreadable: %s" % (fd, exc))
        if not chunk:
            break
        chunks.append(chunk)
        total += len(chunk)
        if b"\n" in chunk:
            break
        if total > MAX_PASSPHRASE:
            raise SystemExit(
                "FAIL: passphrase over %d bytes on fd %d"
                % (MAX_PASSPHRASE, fd))
    passphrase = b"".join(chunks).split(b"\n", 1)[0]
    if passphrase.endswith(b"\r"):
        passphrase = passphrase[:-1]
    if len(passphrase) > MAX_PASSPHRASE:
        raise SystemExit(
            "FAIL: passphrase over %d bytes on fd %d"
            % (MAX_PASSPHRASE, fd))
    if not passphrase or b"\x00" in passphrase:
        raise SystemExit("FAIL: empty/invalid passphrase on fd %d" % fd)
    return passphrase


def main(argv=None):
    # Duplicate/conflicting flag refusal (rc2): argparse would
    # silently take the last value, so a doubled --log/--expect
    # could redirect the log or change the assertion unnoticed.
    raw = list(sys.argv[1:] if argv is None else argv)
    seen = {}
    for arg in raw:
        if arg == "--":
            break
        name = arg.split("=", 1)[0]
        if name.startswith("--"):
            if name in seen:
                print("FAIL: duplicate flag %s" % name,
                      file=sys.stderr)
                return 2
            seen[name] = True
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--log", required=True)
    parser.add_argument("--timeout", type=float, default=420)
    parser.add_argument("--expect", default="")
    parser.add_argument("--expect-absent", default="")
    parser.add_argument("--fail-closed", action="store_true",
                        help="succeed when a prompt was answered and "
                             "--expect-absent never appears")
    parser.add_argument("--passphrase-fd", type=int, default=3)
    parser.add_argument("--max-prompts", type=int, default=4)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    command = args.command
    if command and command[0] == "--":
        command = command[1:]
    if not command:
        parser.error("no command after --")
    if args.fail_closed and args.expect:
        parser.error("--fail-closed conflicts with --expect")
    if args.fail_closed and not args.expect_absent:
        parser.error("--fail-closed needs --expect-absent")
    if not args.fail_closed and not args.expect:
        parser.error("--expect is required unless --fail-closed")
    if not (args.timeout > 0) or args.timeout != args.timeout \
            or args.timeout in (float("inf"), float("-inf")) \
            or args.timeout > MAX_TIMEOUT_SECS:
        parser.error("--timeout must be positive, finite and "
                     "<= %d seconds" % MAX_TIMEOUT_SECS)
    if not 1 <= args.max_prompts <= 64:
        parser.error("--max-prompts must be between 1 and 64")
    for marker in (args.expect, args.expect_absent):
        if marker and (len(marker) > 256
                       or any(ord(c) < 0x20 or ord(c) == 0x7f
                              for c in marker)):
            parser.error("markers must be <=256 chars, no controls")
    if args.expect and args.expect == args.expect_absent:
        parser.error("--expect and --expect-absent must differ")
    if not 3 <= args.passphrase_fd <= 1024:
        parser.error("--passphrase-fd must be an inherited fd "
                     "between 3 and 1024 (never stdin/stdout/stderr)")

    # Validate/open the log before consuming the passphrase or
    # spawning the guest: a bad log destination refuses rc2.
    try:
        log_file = open_log(args.log)
    except (ValueError, OSError) as exc:
        print("FAIL: %s" % exc, file=sys.stderr)
        return 2

    passphrase = read_passphrase(args.passphrase_fd)
    deadline = time.monotonic() + args.timeout
    prompts_answered = 0
    tail = b""  # unprocessed output since the last newline
    # Marker tracking is incremental over a small overlap window;
    # the whole boot output is never buffered in memory.
    markers = [m.encode() for m in (args.expect, args.expect_absent) if m]
    overlap = max((len(m) for m in markers), default=1) - 1
    window = b""
    expect_seen = False
    absent_seen = False
    # Log redaction holdback: a passphrase echoed by the guest may
    # be split across chunks, so the last len(passphrase)-1 bytes
    # stay unlogged until more output (or EOF) disambiguates them.
    holdback = b""
    timed_out = False
    log_bytes = 0
    log_capped = False

    def write_log(data):
        # Guest output is untrusted volume: cap the serial log
        # so a spewing guest cannot fill the host disk. Marker
        # detection continues past the cap.
        nonlocal log_bytes, log_capped
        if not data or log_capped:
            return
        if log_bytes + len(data) > MAX_LOG_BYTES:
            keep = MAX_LOG_BYTES - log_bytes
            if keep > 0:
                log.write(data[:keep])
            log.write(b"\n[serial log capped at %d bytes]\n"
                      % MAX_LOG_BYTES)
            log_capped = True
        else:
            log.write(data)
            log_bytes += len(data)

    def redact(data):
        return data.replace(passphrase, b"[redacted]")

    def releasable(data):
        """Split data into (safe to log now, hold back). The held
        suffix is the longest tail that is a proper prefix of the
        passphrase, so an echo split across chunks at any byte
        boundary is still redacted whole, never leaked in pieces."""
        for keep in range(min(len(data), len(passphrase) - 1), 0, -1):
            if passphrase.startswith(data[-keep:]):
                return data[:-keep], data[-keep:]
        return data, b""

    with log_file as log:
        try:
            proc = subprocess.Popen(
                command, stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        except OSError as exc:
            print("FAIL: cannot spawn %s: %s" % (command[0], exc),
                  file=sys.stderr)
            return 1
        try:
            while True:
                if expect_seen:
                    break
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    timed_out = True
                    break
                ready, _, _ = select.select(
                    [proc.stdout], [], [], min(remaining, 1.0))
                if not ready:
                    if proc.poll() is not None:
                        break
                    continue
                chunk = os.read(proc.stdout.fileno(), 65536)
                if not chunk:
                    break
                ready, holdback = releasable(holdback + chunk)
                write_log(redact(ready))
                log.flush()
                probe = window + chunk
                if args.expect and args.expect.encode() in probe:
                    expect_seen = True
                if args.expect_absent \
                        and args.expect_absent.encode() in probe:
                    absent_seen = True
                window = probe[-overlap:] if overlap else b""
                tail += chunk
                # Answer at most one prompt per chunk; the prompt
                # is the final, unterminated line of the output.
                # Answer every complete prompt line in this
                # chunk (a guest may re-prompt within one read),
                # plus a final unterminated prompt line.
                answered_now = False
                while prompts_answered < args.max_prompts:
                    lines = tail.split(b"\n")
                    hit = None
                    for idx, ln in enumerate(lines):
                        if PROMPT_RE.search(ln.decode("utf-8", "replace")):
                            hit = idx
                            break
                    if hit is None:
                        break
                    try:
                        proc.stdin.write(passphrase + b"\n")
                        proc.stdin.flush()
                    except OSError:
                        break
                    prompts_answered += 1
                    answered_now = True
                    tail = b"\n".join(lines[hit + 1:])
                if answered_now:
                    pass
                elif b"\n" in tail:
                    tail = tail.rsplit(b"\n", 1)[-1]
                # Bound the unterminated-line buffer: a guest
                # spewing output with no newline must not grow it
                # without limit. Only the final line can be a
                # prompt, and prompts are short.
                if len(tail) > 4096:
                    tail = tail[-4096:]
        finally:
            if holdback:
                write_log(redact(holdback))
                log.flush()
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()

    if absent_seen:
        print("FAIL: %s appeared but must not" % args.expect_absent,
              file=sys.stderr)
        return 1
    if args.fail_closed:
        if prompts_answered == 0:
            print("FAIL: no passphrase prompt seen; fail-closed "
                  "not proven", file=sys.stderr)
            return 1
        print("serial driver: fail-closed OK (%d prompt(s) "
              "answered, %s absent%s)"
              % (prompts_answered, args.expect_absent,
                 ", timeout" if timed_out else ""))
        return 0
    if expect_seen:
        print("serial driver: %s seen (%d prompt(s) answered)"
              % (args.expect, prompts_answered))
        return 0
    print("FAIL: %s not seen%s (%d prompt(s) answered, log %s)"
          % (args.expect, " before timeout" if timed_out else "",
             prompts_answered, args.log), file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())

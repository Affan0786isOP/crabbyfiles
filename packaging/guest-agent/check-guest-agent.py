#!/usr/bin/env python3
"""Pin the guest-agent packaging surface.

The sync script, systemd user units, and README must agree:
seam paths, private runtime dir, fixed tool argv (no eval,
no executed apply-plan strings), dry-run default, and the
honest-limits prose. Static check only -- a live guest run
stays owed in docs/TESTING_BACKLOG.md.
"""
import os
import re
import pathlib
import stat
import sys

MAX_BYTES = 1 << 20


def read_bounded(path):
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0))
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            raise ValueError(f"{path} is not a regular file")
        # Loop: one os.read may return short, which would
        # silently check a prefix of the file (and miss the
        # oversize proof) instead of the whole surface.
        chunks, total = [], 0
        while total < MAX_BYTES + 1:
            chunk = os.read(fd, min(65536, MAX_BYTES + 1 - total))
            if not chunk:
                break
            chunks.append(chunk)
            total += len(chunk)
        if total > MAX_BYTES:
            raise ValueError(f"{path} exceeds {MAX_BYTES} bytes")
        return b"".join(chunks).decode("utf-8")
    finally:
        os.close(fd)


def problems(root):
    base = root / "packaging/guest-agent"
    out = []
    script_path = base / "crabby-guest-sync.sh"
    try:
        script = read_bounded(script_path)
    except (OSError, ValueError, UnicodeDecodeError) as e:
        return [f"crabby-guest-sync.sh unreadable: {e}"]
    if not os.access(script_path, os.X_OK):
        out.append("crabby-guest-sync.sh is not executable")
    for needle in [
        "set -u", "umask 077", "windows.feed", "clipboard.seam",
        "clipboard.applied", "--once", "--loop", "--execute",
        "wmctrl", "swaymsg", "hyprctl", "xclip", "xsel",
        "wl-paste", "wl-copy", "chmod 700", "is a symlink; refusing",
        'clipboard --from "$clip_tool"',
        'clipboard --apply "$clip_tool"',
        "clip_tool=wayland", "clip_tool=x11", "x11|wayland",
        "--drag-drop watch|none", "drag_drop=watch",
        'drag-drop --dir "$drag_dir"',
        '--sync-drop "$drop_dir"',
        "drag-drop/drop", "received.names",
        "keeping last offer",
        "No real file-manager",
        "--window-control apply|none", "window_control=apply",
        "window-control.seam", "window-control.applied",
        '"$wmctrl_bin" -i -a', '"$wmctrl_bin" -i -c',
        'window-control --apply x11', '--request "$action:$wid"',
        'window-control --apply wayland', '--title "$title"',
        'window-control --apply hyprland',
        '--hyprctl-bin "$hyprctl_bin"',
        "title-matched", "connection-local", "folded 64-bit",
        "awk -F '\\t'", '($1 "") == (wid "")',
        "[con_id=$wid] focus", "[con_id=$wid] kill",
        "unapplied (feed", "refusing whole",
    ]:
        if needle not in script:
            out.append(f"sync script missing {needle!r}")
    # Whitespace/quote variants are the same shell command:
    # eval"$CMD" and sh  -c (two spaces) evaded the literal
    # banned substrings. Match the command word + flag shape,
    # ignoring comment lines that merely mention them.
    code = "\n".join(line for line in script.splitlines()
                     if not line.lstrip().startswith("#"))
    for pattern, label in (
            (r"(?<![\w-])eval(?![\w-])", "eval"),
            (r"(?<![\w-])(?:sh|bash|dash|zsh)\s+-[a-z]*c(?![\w-])",
             "shell -c")):
        if re.search(pattern, code):
            out.append(f"sync script must not contain {label!r}")
    units = {
        "crabby-guest-agent.service": [
            "--windows-feed %t/crabby-guest/windows.feed",
            "--clipboard-file %t/crabby-guest/clipboard.seam",
            "--file-inbox %h/.local/share/crabby/guest-agent/files-inbox",
            "--file-outbox %h/.local/share/crabby/guest-agent/files-outbox",
            "--drag-drop-dir %t/crabby-guest/drag-drop",
            "--window-control-file %t/crabby-guest/window-control.seam",
            "window focus/close requests",
            "drag-drop names",
            "Real file-manager drag",
            "ReadWritePaths=%t/crabby-guest %h/.local/share/crabby/guest-agent",
            "--reconnect-secs 5", "--execute",
            "RuntimeDirectoryMode=0700",
            "WantedBy=graphical-session.target",
        ],
        "crabby-guest-sync.service": [
            "crabby-guest-sync.sh --loop",
            "windows feed + clipboard + drag-drop names + window control",
            "%t/crabby-guest/window-control.seam",
            "--window-control none",
            "%t/crabby-guest/drag-drop/drop",
            "received.names",
            "--state-dir %t/crabby-guest",
            "--agent-bin /usr/local/bin/crabby-guest-agent",
            "--execute", "RuntimeDirectoryMode=0700",
            "WantedBy=graphical-session.target",
        ],
    }
    for name, needles in units.items():
        try:
            text = read_bounded(base / "systemd" / name)
        except (OSError, ValueError, UnicodeDecodeError) as e:
            out.append(f"{name} unreadable: {e}")
            continue
        for needle in needles:
            if needle not in text:
                out.append(f"{name} missing {needle!r}")
        if re.search(r"^\s*User\s*=\s*root\s*$", text, re.M) or \
                re.search(r"^\s*WantedBy\s*=\s*multi-user\.target\s*$",
                          text, re.M):
            out.append(f"{name} must stay a graphical user unit")
        # systemd merges repeated sections and list values: a
        # second [Service] with ExecStartPre/Environment and
        # WantedBy=multi-user.target graphical-session.target
        # evaded the needle + anchored-regex checks.
        sections = re.findall(r"^\[([^\]]+)\]\s*$", text, re.M)
        if sorted(sections) != ["Install", "Service", "Unit"]:
            out.append(f"{name} sections {sorted(sections)} != "
                       "exactly Unit/Service/Install once each")
        for key in ("ExecStartPre", "ExecStartPost", "ExecStop",
                    "Environment", "EnvironmentFile"):
            for value in re.findall(rf"^\s*{key}\s*=\s*(.+)$",
                                    text, re.M):
                # The one shipped ExecStartPre: inbox/outbox
                # mkdir in the agent unit, pinned exactly.
                if key == "ExecStartPre" \
                        and name == "crabby-guest-agent.service" \
                        and value.strip() == (
                            "/usr/bin/mkdir -p "
                            "%h/.local/share/crabby/guest-agent/"
                            "files-inbox "
                            "%h/.local/share/crabby/guest-agent/"
                            "files-outbox"):
                    continue
                out.append(f"{name} declares unchecked {key}=")
        for wanted in re.findall(r"^\s*WantedBy\s*=\s*(.+)$",
                                 text, re.M):
            if wanted.split() != ["graphical-session.target"]:
                out.append(f"{name} WantedBy {wanted.strip()!r} "
                           "!= graphical-session.target only")
    try:
        readme = read_bounded(base / "README.md")
    except (OSError, ValueError, UnicodeDecodeError) as e:
        out.append(f"README.md unreadable: {e}")
        readme = ""
    for needle in ["systemctl --user", "never run these as root",
                   "no live QEMU", "crabby-guest-sync.sh --once",
                   "window-control --apply wayland",
                   "window-control --apply hyprland",
                   "title-matched"]:
        if needle not in readme:
            out.append(f"README.md missing {needle!r}")
    return out


def main(argv):
    root = pathlib.Path(__file__).resolve().parents[2]
    args = argv[1:]
    if args:
        if len(args) == 2 and args[0] == "--root" and args[1] \
                and not args[1].startswith("-"):
            root = pathlib.Path(args[1])
        else:
            print("usage: check-guest-agent.py [--root DIR]",
                  file=sys.stderr)
            return 2
    found = problems(root)
    for problem in found:
        print(f"guest-agent: {problem}", file=sys.stderr)
    if found:
        return 1
    print("guest-agent packaging OK: sync script, user units, README")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

#!/usr/bin/env python3
"""Generate CrabbyFiles PNG icons using only the Python standard library.

The drawing mirrors assets/icon.svg: a friendly orange crab (a nod to
Ferris, the Rust mascot) on a deep-navy rounded square.
Usage: python3 tools/make-icon.py [output-dir] [size ...]
Default output: assets/icons/crabbyfiles-{size}.png
"""
import os
import stat
import struct
import sys
import zlib
from pathlib import Path

SIZES = (16, 24, 32, 48, 64, 128, 256, 512)
SS = 4  # supersampling factor for anti-aliasing


def rounded_rect(x, y, x0, y0, x1, y1, r):
    if x < x0 or x >= x1 or y < y0 or y >= y1:
        return False
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def blend(dst, src):
    sr, sg, sb, sa = src
    dr, dg, db, da = dst
    a = sa / 255.0
    return (
        round(sr * a + dr * (1 - a)),
        round(sg * a + dg * (1 - a)),
        round(sb * a + db * (1 - a)),
        max(da, sa),
    )


def ellipse(x, y, cx, cy, rx, ry):
    return ((x - cx) / rx) ** 2 + ((y - cy) / ry) ** 2 <= 1.0


def circle(x, y, cx, cy, r):
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def segment(x, y, x0, y0, x1, y1, width):
    """Thick line segment (round caps) via point-segment distance."""
    dx, dy = x1 - x0, y1 - y0
    t = max(0.0, min(1.0, ((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy)))
    px, py = x0 + t * dx, y0 + t * dy
    return (x - px) ** 2 + (y - py) ** 2 <= (width / 2) ** 2


PLATE = (30, 58, 95, 255)      # deep navy
CRAB = (240, 100, 35, 255)     # crab orange
CRAB_DARK = (199, 72, 24, 255)  # shading / legs
CREAM = (255, 243, 224, 255)   # belly + eyes
INK = (24, 32, 48, 255)        # pupils + smile


def sample(u, v):
    """Color at normalized coordinates in a 256x256 viewBox."""
    x, y = u * 256.0, v * 256.0
    px = (0, 0, 0, 0)
    if rounded_rect(x, y, 14, 14, 242, 242, 52):
        px = blend(px, PLATE)
    # Legs (behind the body): three per side, angled down-out.
    for side in (-1, 1):
        for i, (dy, reach) in enumerate(((6, 58), (26, 64), (46, 58))):
            x0 = 128 + side * 48
            y0 = 150 + dy - 10
            x1 = 128 + side * (48 + reach)
            y1 = y0 + 30 + i * 6
            if segment(x, y, x0, y0, x1, y1, 15):
                px = blend(px, CRAB_DARK)
    # Arms up to the claws.
    for side in (-1, 1):
        if segment(x, y, 128 + side * 52, 132, 128 + side * 78, 98, 24):
            px = blend(px, CRAB)
    # Claws: big circles with a wedge notch cut toward the outside.
    for side in (-1, 1):
        cx, cy = 128 + side * 82, 84
        if circle(x, y, cx, cy, 34):
            px = blend(px, CRAB)
        if circle(x, y, cx + side * 26, cy - 18, 20):
            # Notch: plate color inside the plate, transparent outside.
            px = PLATE if rounded_rect(x, y, 14, 14, 242, 242, 52) else (0, 0, 0, 0)
    # Body + cream belly.
    if ellipse(x, y, 128, 152, 66, 46):
        px = blend(px, CRAB)
    if ellipse(x, y, 128, 168, 42, 26):
        px = blend(px, CREAM)
    # Eye stalks + eyes.
    for side in (-1, 1):
        ex = 128 + side * 26
        if segment(x, y, ex, 118, ex, 92, 11):
            px = blend(px, CRAB_DARK)
        if circle(x, y, ex, 84, 16):
            px = blend(px, CREAM)
        if circle(x, y, ex, 86, 8):
            px = blend(px, INK)
    # Smile: lower half of a small dark ellipse ring, cream-masked.
    if ellipse(x, y, 128, 158, 20, 13) and not ellipse(x, y, 128, 154, 20, 13):
        if y > 158:
            px = blend(px, INK)
    return px


def render(size):
    rows = []
    for yy in range(size):
        row = bytearray()
        for xx in range(size):
            acc = [0, 0, 0, 0]
            for sy in range(SS):
                for sx in range(SS):
                    c = sample((xx + (sx + 0.5) / SS) / size, (yy + (sy + 0.5) / SS) / size)
                    for i in range(4):
                        acc[i] += c[i]
            row.extend(round(v / (SS * SS)) for v in acc)
        rows.append(b"\x00" + bytes(row))
    return b"".join(rows)


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def write_png(path, size):
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)  # RGBA
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(render(size), 9)) + chunk(b"IEND", b"")
    # O_NOFOLLOW: never write through a symlink at the destination
    # (check_out_destination preflights, this closes the race).
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC
    flags |= getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags, 0o644)
    with os.fdopen(fd, "wb") as handle:
        handle.write(png)
    return len(png)


SYSTEM_OUT_PREFIXES = (
    "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot",
    "/proc", "/sys", "/dev", "/root", "/opt", "/System", "/Library",
    "/private/etc",
)


def check_out_destination(raw_out, out, names):
    """Refuse an output tree that would write through a symlink or
    into a system directory. Returns a problem string or None.

    write_bytes follows symlinks, so a symlinked icon file (or any
    symlinked component of the output path) would be overwritten in
    its target. Every icon destination is preflighted before any
    directory is created or file written, so a refusal never leaves
    a partial set. raw_out is None for the default assets/icons
    directory: a checkout may legitimately sit under a symlinked
    parent, so only the components below the repo root (assets
    and assets/icons) plus the destinations are checked there.
    """
    if raw_out is not None:
        if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in raw_out):
            return f"output dir {raw_out!r} contains control characters"
        parts = raw_out.split("/")
        if "" in parts[1:-1] or "." in parts or ".." in parts:
            return (
                f"output dir {raw_out!r} has doubled-slash or dot "
                "components; spell the output directory plainly"
            )
        absolute = out if out.is_absolute() else Path.cwd() / out
        spelled = str(absolute)
        if spelled in ("/", "/home", "/var") or any(
            spelled == prefix or spelled.startswith(prefix + "/")
            for prefix in SYSTEM_OUT_PREFIXES
        ):
            return f"output dir {raw_out!r} is inside a system directory"
        # Walk every existing component of the destination directory.
        current = Path(absolute.anchor)
        for part in absolute.parts[1:]:
            current = current / part
            try:
                mode = os.lstat(current).st_mode
            except FileNotFoundError:
                break
            except OSError as exc:
                return f"cannot stat output path component {current}: {exc}"
            if stat.S_ISLNK(mode):
                # macOS ships /tmp and /var as links into /private;
                # those two, pointing at their canonical targets,
                # are the OS itself, not a planted redirect.
                if str(current) in ("/tmp", "/var") and os.readlink(
                    current
                ) in ("private/tmp", "private/var", "/private/tmp",
                      "/private/var"):
                    continue
                return (
                    f"output path component {current} is a symlink; "
                    "refusing to write icons through it"
                )
            if not stat.S_ISDIR(mode):
                return f"output path component {current} is not a directory"
    else:
        # Default assets/icons: check the two components below
        # the repo root. A symlinked assets/ would otherwise be
        # written through into its target.
        for current in (out.parent, out):
            try:
                mode = os.lstat(current).st_mode
            except FileNotFoundError:
                break
            except OSError as exc:
                return f"cannot stat output path component {current}: {exc}"
            if stat.S_ISLNK(mode):
                return (
                    f"output path component {current} is a symlink; "
                    "refusing to write icons through it"
                )
            if not stat.S_ISDIR(mode):
                return f"output path component {current} is not a directory"
    for name in names:
        dest = out / name
        try:
            mode = os.lstat(dest).st_mode
        except FileNotFoundError:
            continue
        except OSError as exc:
            return f"cannot stat icon destination {dest}: {exc}"
        if stat.S_ISLNK(mode) or not stat.S_ISREG(mode):
            return (
                f"icon destination {dest} exists and is not a "
                "regular file; refusing to write through it"
            )
    return None


def main(argv):
    root = Path(__file__).resolve().parent.parent
    args = argv[1:]
    # A flag-shaped first argument is a usage error, never an
    # output directory to create and write icons into.
    if args and args[0].startswith("-"):
        print("usage: make-icon.py [output-dir] [size ...]",
              file=sys.stderr)
        return 2
    out = Path(args[0]) if args else root / "assets" / "icons"
    sizes = []
    for s in args[1:]:
        if not s.isascii() or not s.isdigit() or len(s) > 4:
            print(f"make-icon: size {s!r} is not a plain integer",
                  file=sys.stderr)
            return 2
        size = int(s)
        if not 8 <= size <= 1024 or size in sizes:
            print(f"make-icon: size {size} outside 8..1024 or "
                  "repeated", file=sys.stderr)
            return 2
        sizes.append(size)
    sizes = sizes or list(SIZES)
    problem = check_out_destination(
        args[0] if args else None, out,
        [f"crabbyfiles-{size}.png" for size in sizes])
    if problem:
        print(f"make-icon: {problem}", file=sys.stderr)
        return 2
    if out.exists() and not out.is_dir():
        print(f"make-icon: {out} exists and is not a directory",
              file=sys.stderr)
        return 1
    try:
        out.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        print(f"make-icon: cannot create {out}: {exc}",
              file=sys.stderr)
        return 1
    for size in sizes:
        target = out / f"crabbyfiles-{size}.png"
        print(f"{target} ({write_png(target, size)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))

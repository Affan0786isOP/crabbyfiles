#!/usr/bin/env python3
"""Generate Unify Explorer PNG icons using only the Python standard library.

The drawing mirrors assets/icon.svg: an original two-pane folder mark.
Usage: python3 tools/make-icon.py [output-dir] [size ...]
Default output: assets/icons/unify-explorer-{size}.png
"""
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


def sample(u, v):
    """Color at normalized coordinates in a 256x256 viewBox."""
    x, y = u * 256.0, v * 256.0
    px = (0, 0, 0, 0)
    if rounded_rect(x, y, 18, 52, 238, 216, 26):
        px = blend(px, (30, 58, 95, 255))  # back plate
    # Blue tab: rounded top band with a raised left tab.
    if rounded_rect(x, y, 18, 52, 126, 122, 26) or rounded_rect(x, y, 18, 82, 238, 122, 18):
        px = blend(px, (37, 99, 235, 255))
    if 102 <= x < 150 and 52 <= y < 104 and (x - 102) < (y - 52) * 0.92:
        px = blend(px, (37, 99, 235, 255))  # tab slope
    # Amber folder front.
    if rounded_rect(x, y, 18, 104, 238, 216, 26):
        px = blend(px, (245, 197, 66, 255))
    if 18 <= x < 238 and 104 <= y < 124:
        px = blend(px, (255, 217, 112, 255))  # front lip highlight
    # Center divider (the two unified panes).
    if rounded_rect(x, y, 123, 128, 133, 190, 5):
        px = blend(px, (30, 58, 95, 140))
    for cx in (74, 182):
        if (x - cx) ** 2 + (y - 159) ** 2 <= 13**2:
            px = blend(px, (255, 255, 255, 230))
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
    path.write_bytes(png)
    return len(png)


def main(argv):
    root = Path(__file__).resolve().parent.parent
    out = Path(argv[1]) if len(argv) > 1 else root / "assets" / "icons"
    sizes = [int(s) for s in argv[2:]] or list(SIZES)
    out.mkdir(parents=True, exist_ok=True)
    for size in sizes:
        target = out / f"unify-explorer-{size}.png"
        print(f"{target} ({write_png(target, size)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))

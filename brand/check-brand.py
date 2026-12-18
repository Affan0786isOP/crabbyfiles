#!/usr/bin/env python3
"""Pin the brand kit's factual claims to the assets on disk.

brand/README.md and the asset filenames carry size claims that
external surfaces depend on exactly: GitHub's social preview
(1280x640), the website OG/Twitter card (1200x630), profile
avatars (800x800), and the icon rasters (256/512/1024). A
re-export at the wrong size would silently break those uploads,
and nothing verified them. This checker (stdlib only, no image
library) asserts:

- every PNG under brand/ is a real PNG whose IHDR dimensions
  match any size claim in its filename (-NNN = square NNN,
  -WxH = exact);
- the README social table's Size column matches the actual
  dimensions of the file it names;
- the README inventory and the files on disk agree (backticked
  names, including the `-512.png` / `.png` shorthand rows,
  expand to real files; every asset on disk is listed);
- every SVG is well-formed XML with a viewBox, carries no
  <script> and no external references (href/src to http/https/
  file/data), so the vector source stays self-contained;
- each lockup PNG is exactly 2x its SVG viewBox, so the raster
  and vector lockups cannot drift apart in aspect.

What this cannot prove: that the artwork itself is unchanged or
on-brand (colors/clear space are BRAND_GUIDELINES.md, human
review), or that anyone uploaded the social preview/avatar --
those uploads are manual and Roshan-gated; this only keeps the
in-repo assets honest.

Usage: check-brand.py [--root DIR]   (default: repo root)
Exit 1 listing every problem found.
"""
import pathlib
import re
import struct
import sys
import xml.etree.ElementTree as ET

PNG_SIG = b"\x89PNG\r\n\x1a\n"


def png_dims(path):
    data = path.read_bytes()[:33]
    if len(data) < 33 or not data.startswith(PNG_SIG) \
            or data[12:16] != b"IHDR":
        return None
    return struct.unpack(">II", data[16:24])


def readme_inventory(readme):
    """Expand backticked asset names in the README tables.

    Rows use shorthands: `crabbyfiles-icon-256.png` / `-512.png`
    and `crabbyfiles-lockup-dark.svg` / `.png`. A token starting
    with '-' replaces the trailing -<segment> of the previous
    full name; a token that is only an extension swaps the
    previous name's extension.
    """
    names = []
    prev = None
    for tok in re.findall(r"`([^`]+)`", readme):
        tok = tok.strip()
        if re.fullmatch(r"-[\w.-]+\.(?:png|svg)", tok) and prev:
            stem = re.sub(r"-[^-.]+(\.\w+)$", "", prev)
            names.append(stem + tok)
        elif re.fullmatch(r"[\w.-]+\.(?:png|svg)", tok):
            names.append(tok)
            prev = tok
        elif re.fullmatch(r"\.(?:png|svg)", tok) and prev:
            names.append(re.sub(r"\.\w+$", tok, prev))
    return names


def check(root):
    problems = []
    brand = root / "brand"
    if not brand.is_dir():
        return [f"{brand}: missing brand directory"]
    assets = sorted(p for p in brand.rglob("*")
                    if p.suffix in (".png", ".svg"))
    if not assets:
        problems.append("brand/: no png/svg assets found")

    dims = {}
    for p in assets:
        rel = p.relative_to(root)
        if p.suffix == ".png":
            d = png_dims(p)
            if d is None:
                problems.append(f"{rel}: not a valid PNG (IHDR)")
                continue
            dims[p.name] = d
            m = re.search(r"-(\d+)x(\d+)\.png$", p.name)
            if m and d != (int(m.group(1)), int(m.group(2))):
                problems.append(
                    f"{rel}: filename claims {m.group(1)}x{m.group(2)}"
                    f" but PNG is {d[0]}x{d[1]}")
                continue
            m = re.search(r"-(\d+)\.png$", p.name)
            if m and d != (int(m.group(1)), int(m.group(1))):
                problems.append(
                    f"{rel}: filename claims {m.group(1)}x{m.group(1)}"
                    f" but PNG is {d[0]}x{d[1]}")
        else:
            try:
                tree = ET.parse(p)
            except ET.ParseError as e:
                problems.append(f"{rel}: SVG not well-formed: {e}")
                continue
            root_el = tree.getroot()
            view_box = root_el.get("viewBox")
            if not view_box:
                problems.append(f"{rel}: SVG has no viewBox")
            text = p.read_text(errors="replace")
            if "<script" in text.lower():
                problems.append(f"{rel}: SVG contains <script>")
            for ref in re.findall(r'(?:href|src)\s*=\s*"([^"]+)"', text):
                if re.match(r"(?:https?|file|data):", ref):
                    problems.append(
                        f"{rel}: SVG external reference {ref!r}")
            # Lockup raster must stay 2x the vector viewBox.
            png = p.with_suffix(".png")
            if view_box and png.name in dims:
                parts = view_box.replace(",", " ").split()
                if len(parts) == 4:
                    vw, vh = float(parts[2]), float(parts[3])
                    if dims[png.name] != (2 * vw, 2 * vh):
                        problems.append(
                            f"{rel}: viewBox {vw:g}x{vh:g} but "
                            f"{png.name} is {dims[png.name][0]}x"
                            f"{dims[png.name][1]} (expected 2x)")

    readme_path = brand / "README.md"
    if not readme_path.is_file():
        problems.append("brand/README.md: missing")
        return problems
    readme = readme_path.read_text()
    listed = readme_inventory(readme)
    on_disk = {p.name for p in assets}
    for name in listed:
        if name not in on_disk:
            problems.append(
                f"brand/README.md: lists {name} but it is not on disk")
    for name in sorted(on_disk - set(listed)):
        problems.append(
            f"brand/README.md: {name} on disk but not listed")
    # Social table Size column: | `file.png` | WxH | ... |
    for name, w, h in re.findall(
            r"\|\s*`([\w.-]+\.png)`\s*\|\s*(\d+)[x×](\d+)\s*\|", readme):
        if name in dims and dims[name] != (int(w), int(h)):
            problems.append(
                f"brand/README.md: {name} size claim {w}x{h} but PNG"
                f" is {dims[name][0]}x{dims[name][1]}")
    return problems


def main(argv):
    root = pathlib.Path(__file__).resolve().parent.parent
    if "--root" in argv:
        root = pathlib.Path(argv[argv.index("--root") + 1])
    problems = check(root)
    if problems:
        print("check-brand: FAIL")
        for p in problems:
            print(f"  - {p}")
        return 1
    n = len(list((root / "brand").rglob("*.png"))) \
        + len(list((root / "brand").rglob("*.svg")))
    print(f"check-brand: OK ({n} assets, size/inventory claims exact)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

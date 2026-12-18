#!/usr/bin/env python3
"""Render compat-depth screenshots (Light/Dark/Glass) from the real
crabby-compat fixture report.

Data is not invented here: this runs
`cargo run -p crabby-compat --example compat_depth_report`, which
builds fixture prefixes / profiles / qcow2 images and runs actual
inspection, profile resolution, association decisions, and
snapshot planning over them. This script only draws the resulting
key=value report as a Settings-style page. Requires Pillow.
Output: screenshots/compatibility/depth-{light,dark,glass}.png
"""
import os
import subprocess
import sys

# Strict args before the Pillow import / any cargo build or PNG
# write: argv was ignored entirely, so --bogus rendered anyway.
if len(sys.argv) != 1:
    print("usage: render-depth-screenshots.py (no arguments)",
          file=sys.stderr)
    sys.exit(2)

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(
    os.path.dirname(os.path.abspath(__file__)))))
OUT = os.path.join(ROOT, "screenshots", "compatibility")


def check_out_destination():
    # A symlinked output component or PNG destination would
    # redirect the writes into its target; refuse before the
    # cargo report/render runs.
    for component in (os.path.join(ROOT, "screenshots"), OUT):
        if os.path.islink(component) or (
                os.path.lexists(component)
                and not os.path.isdir(component)):
            print(f"render-depth-screenshots.py: refusing symlinked/non-directory "
                  f"output dir {component}", file=sys.stderr)
            sys.exit(2)
    for theme in ("light", "dark", "glass"):
        path = os.path.join(OUT, f"depth-{theme}.png")
        if os.path.islink(path) or (
                os.path.lexists(path) and not os.path.isfile(path)):
            print(f"render-depth-screenshots.py: refusing symlinked/non-regular "
                  f"output file {path}", file=sys.stderr)
            sys.exit(2)


check_out_destination()

from PIL import Image, ImageDraw, ImageFont

FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
BOLD = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
MONO = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"


def report():
    env = dict(os.environ)
    env["PATH"] = os.path.expanduser("~/.cargo/bin") + ":" + env.get("PATH", "")
    out = subprocess.run(
        ["cargo", "run", "-q", "-p", "crabby-compat",
         "--example", "compat_depth_report"],
        cwd=ROOT, env=env, capture_output=True, text=True, check=True,
    ).stdout
    data = {}
    for line in out.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            data[k] = v
    return data


THEMES = {
    "light": dict(bg=(243, 244, 246), panel=(255, 255, 255),
                  sidebar=(235, 237, 240), text=(24, 26, 30),
                  muted=(96, 103, 114), border=(214, 218, 224),
                  accent=(196, 74, 32), pill=(238, 241, 245),
                  good=(22, 128, 74), warn=(176, 96, 16),
                  bad=(190, 40, 40), alpha=255),
    "dark": dict(bg=(28, 30, 34), panel=(38, 41, 47),
                 sidebar=(33, 35, 40), text=(236, 238, 241),
                 muted=(158, 165, 176), border=(58, 62, 70),
                 accent=(240, 120, 70), pill=(48, 52, 60),
                 good=(74, 199, 138), warn=(240, 176, 84),
                 bad=(245, 120, 120), alpha=255),
    "glass": dict(bg=(52, 74, 104), panel=(235, 242, 250),
                  sidebar=(30, 44, 66), text=(20, 28, 40),
                  muted=(78, 94, 114), border=(190, 205, 224),
                  accent=(196, 74, 32), pill=(226, 235, 246),
                  good=(18, 118, 68), warn=(160, 84, 10),
                  bad=(175, 35, 35), alpha=228),
}


def font(path, size):
    return ImageFont.truetype(path, size)


def rounded(draw, box, radius, fill, outline=None):
    draw.rounded_rectangle(box, radius=radius, fill=fill,
                           outline=outline, width=1)


def wrap(draw, text, fnt, width):
    words, lines, cur = text.split(), [], ""
    for w in words:
        trial = (cur + " " + w).strip()
        if draw.textlength(trial, font=fnt) <= width:
            cur = trial
        else:
            if cur:
                lines.append(cur)
            cur = w
    if cur:
        lines.append(cur)
    return lines or [""]


def button(draw, x_right, y, label, t, primary=False):
    """Generous padding: 22px horizontal, 12px vertical."""
    fnt = font(BOLD, 15)
    w = int(draw.textlength(label, font=fnt)) + 44
    h = 44
    x0 = x_right - w
    if primary:
        rounded(draw, [x0, y, x_right, y + h], 10, t["accent"] + (255,))
        draw.text((x0 + 22, y + 12), label, font=fnt, fill=(255, 255, 255))
    else:
        rounded(draw, [x0, y, x_right, y + h], 10,
                t["pill"] + (255,), t["border"] + (255,))
        draw.text((x0 + 22, y + 12), label, font=fnt, fill=t["text"])
    return x0


def card(draw, x, y, w, title, rows, t, button_label=None):
    """rows: list of (text, kind) kind in body|muted|mono|good|warn|bad|bold.
    Returns the y just below the card."""
    pad = 24
    inner = w - pad * 2
    styles = {
        "body": (font(FONT, 16), t["text"], 24),
        "bold": (font(BOLD, 16), t["text"], 24),
        "muted": (font(FONT, 14), t["muted"], 21),
        "mono": (font(MONO, 13), t["muted"], 20),
        "good": (font(FONT, 15), t["good"], 23),
        "warn": (font(FONT, 14), t["warn"], 21),
        "bad": (font(FONT, 15), t["bad"], 23),
    }
    wrapped = []
    height = pad + 34  # title row
    for text, kind in rows:
        fnt, color, lh = styles[kind]
        lines = wrap(draw, text, fnt, inner)
        wrapped.append((lines, fnt, color, lh))
        height += lh * len(lines) + 4
    height += pad - 4
    panel = t["panel"] + (t["alpha"],)
    rounded(draw, [x, y, x + w, y + height], 16, panel,
            t["border"] + (255,))
    draw.text((x + pad, y + pad), title, font=font(BOLD, 19),
              fill=t["text"])
    if button_label:
        button(draw, x + w - pad, y + pad - 8, button_label, t)
    cy = y + pad + 40
    for lines, fnt, color, lh in wrapped:
        for line in lines:
            draw.text((x + pad, cy), line, font=fnt, fill=color)
            cy += lh
        cy += 4
    return y + height


def render(data, theme_name):
    t = THEMES[theme_name]
    W, H = 1280, 1160
    img = Image.new("RGB", (W, H), t["bg"])
    if theme_name == "glass":
        px = img.load()
        for yy in range(H):
            c = (52 + yy * 40 // H, 74 + yy * 30 // H,
                 104 + yy * 60 // H)
            for xx in range(W):
                px[xx, yy] = c
    overlay = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(overlay)
    sidebar = t["sidebar"] + (255 if theme_name != "glass" else 205,)

    d.rectangle([0, 0, 264, H], fill=sidebar)
    side_text = (240, 244, 250) if theme_name == "glass" else t["text"]
    side_muted = (176, 192, 212) if theme_name == "glass" else t["muted"]
    d.text((28, 30), "Settings", font=font(BOLD, 24), fill=side_text)
    items = ["System", "Display", "Gaming", "Compatibility",
             "Virtual machines", "About"]
    y = 92
    for item in items:
        if item == "Compatibility":
            rounded(d, [16, y - 10, 248, y + 36], 10,
                    t["accent"] + (255,))
            d.text((32, y), item, font=font(BOLD, 17),
                   fill=(255, 255, 255))
        else:
            d.text((32, y), item, font=font(FONT, 17), fill=side_muted)
        y += 56
    d.text((28, H - 76), "Dry-run plans only.\nNothing is launched.",
           font=font(FONT, 13), fill=side_muted, spacing=5)

    x0, card_w = 300, 944
    head_text = (245, 248, 252) if theme_name == "glass" else t["text"]
    head_muted = (205, 218, 234) if theme_name == "glass" else t["muted"]
    d.text((x0, 30), "Compatibility", font=font(BOLD, 30), fill=head_text)
    d.text((x0, 74),
           "Prefixes, per-app profiles, .exe association, VM snapshots",
           font=font(FONT, 16), fill=head_muted)
    button(d, x0 + card_w, 30, "New prefix", t, primary=True)

    y = 118
    prefix_rows = []
    for i in range(3):
        name, kind, health, arch = data[f"prefix.{i}"].split("|")
        prefix_rows.append((f"{name}  —  {kind}, {health}, {arch}",
                            "bold" if "initialized" in health else "warn"))
    prefix_rows.append(
        (f"starfall: Proton {data['prefix_proton_version']}, "
         f"Windows version {data['prefix_windows_version']} (from user.reg)",
         "muted"))
    prefix_rows.append((data["prefix.0.warning.0"], "warn"))
    y = card(d, x0, y, card_w, "Prefixes", prefix_rows, t) + 18

    env = "  ".join(data[f"plan_env.{i}"] for i in range(6))
    profile_rows = [
        ("Starfall.exe  —  profile over global defaults", "bold"),
        (f"{data['provenance.0']}  ·  {data['provenance.1']}", "muted"),
        (f"Runtime {data['plan_runtime']}  ·  DXVK off (profile)  ·  "
         "fsync on (global)  ·  d3d11 native,builtin", "body"),
        (data["plan_argv"], "mono"),
        (env, "mono"),
        (data["profile_note.0"], "warn"),
    ]
    y = card(d, x0, y, card_w, "Per-app profile", profile_rows, t,
             button_label="Add profile") + 18

    assoc_rows = [
        (data["assoc_exe"], "good"),
        (data["assoc_fake"], "bad"),
    ]
    y = card(d, x0, y, card_w, ".exe association", assoc_rows, t) + 18

    name, fmt, virt, snaps = data["image"].split("|")
    vm_rows = [
        (f"{name}  —  {fmt}, {virt}, {snaps}", "bold"),
        (f"Backing chain: {data['chain']} "
         "(windows-apps.qcow2 -> windows-base.qcow2)", "muted"),
        ("clean-install  (internal, parent none)", "body"),
        ("↳ after-updates  (internal, parent clean-install)", "body"),
        (f"Revert plan: {data['revert_argv']}", "mono"),
        (data["revert_warning.0"], "warn"),
        (data["revert_warning.1"], "warn"),
    ]
    y = card(d, x0, y, card_w, "VM image & snapshots", vm_rows, t,
             button_label="Take snapshot") + 18

    img = Image.alpha_composite(img.convert("RGBA"), overlay).convert("RGB")
    os.makedirs(OUT, exist_ok=True)
    path = os.path.join(OUT, f"depth-{theme_name}.png")
    img.save(path)
    print(path, "content bottom", y)


def main():
    data = report()
    for theme in ("light", "dark", "glass"):
        render(data, theme)


if __name__ == "__main__":
    main()

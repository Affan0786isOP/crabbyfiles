#!/usr/bin/env python3
"""Render Compatibility screenshots (Light/Dark/Glass) from the real
crabby-compat fixture report.

The data is not invented here: this runs
`cargo run -p crabby-compat --example compat_report`, which builds a
fixture Steam/Bottles/PATH tree and runs actual detection, failure
learning, launch planning, and VM planning over it. This script only
draws the resulting key=value report as a Settings-style page.
Requires Pillow. Output: screenshots/compatibility/{light,dark,glass}.png
"""
import os
import subprocess
import sys
import textwrap

if len(sys.argv) != 1:
    print("usage: render-compat-screenshots.py (no arguments)",
          file=sys.stderr)
    sys.exit(2)

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "screenshots", "compatibility")


def check_out_destination():
    # A symlinked output component or PNG destination would
    # redirect the writes into its target; refuse before the
    # cargo report/render runs.
    for component in (os.path.join(ROOT, "screenshots"), OUT):
        if os.path.islink(component) or (
                os.path.lexists(component)
                and not os.path.isdir(component)):
            print(f"render-compat-screenshots.py: refusing symlinked/non-directory "
                  f"output dir {component}", file=sys.stderr)
            sys.exit(2)
    for theme in ("light", "dark", "glass"):
        path = os.path.join(OUT, f"{theme}.png")
        if os.path.islink(path) or (
                os.path.lexists(path) and not os.path.isfile(path)):
            print(f"render-compat-screenshots.py: refusing symlinked/non-regular "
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
        ["cargo", "run", "-q", "-p", "crabby-compat", "--example", "compat_report"],
        cwd=ROOT, env=env, capture_output=True, text=True, check=True,
    ).stdout
    data = {}
    for line in out.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            data[k] = v
    return data


THEMES = {
    "light": dict(bg=(243, 244, 246), panel=(255, 255, 255), sidebar=(235, 237, 240),
                  text=(24, 26, 30), muted=(96, 103, 114), border=(214, 218, 224),
                  accent=(196, 74, 32), pill=(238, 241, 245), good=(22, 128, 74),
                  warn=(176, 96, 16), alpha=255),
    "dark": dict(bg=(28, 30, 34), panel=(38, 41, 47), sidebar=(33, 35, 40),
                 text=(236, 238, 241), muted=(158, 165, 176), border=(58, 62, 70),
                 accent=(240, 120, 70), pill=(48, 52, 60), good=(74, 199, 138),
                 warn=(240, 176, 84), alpha=255),
    "glass": dict(bg=(52, 74, 104), panel=(235, 242, 250), sidebar=(30, 44, 66),
                  text=(20, 28, 40), muted=(78, 94, 114), border=(190, 205, 224),
                  accent=(196, 74, 32), pill=(226, 235, 246), good=(18, 118, 68),
                  warn=(160, 84, 10), alpha=225),
}


def font(path, size):
    return ImageFont.truetype(path, size)


def rounded(draw, box, radius, fill, outline=None):
    draw.rounded_rectangle(box, radius=radius, fill=fill, outline=outline, width=1)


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


def render(data, theme_name):
    t = THEMES[theme_name]
    W, H = 1280, 800
    img = Image.new("RGB", (W, H), t["bg"])
    if theme_name == "glass":
        # Vertical gradient backdrop so translucency is visible.
        px = img.load()
        for y in range(H):
            c = (52 + y * 40 // H, 74 + y * 30 // H, 104 + y * 60 // H)
            for x in range(0, W, 4):
                for dx in range(4):
                    px[x + dx, y] = c
    overlay = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(overlay)
    panel = t["panel"] + (t["alpha"],)
    sidebar = t["sidebar"] + (255 if theme_name != "glass" else 200,)

    # Sidebar
    d.rectangle([0, 0, 264, H], fill=sidebar)
    side_text = (240, 244, 250) if theme_name == "glass" else t["text"]
    side_muted = (176, 192, 212) if theme_name == "glass" else t["muted"]
    d.text((28, 30), "Settings", font=font(BOLD, 24), fill=side_text)
    items = ["System", "Display", "Gaming", "Compatibility", "Virtual machines", "About"]
    y = 92
    for item in items:
        if item == "Compatibility":
            rounded(d, [16, y - 8, 248, y + 34], 10, t["accent"] + (255,))
            d.text((32, y), item, font=font(BOLD, 17), fill=(255, 255, 255))
        else:
            d.text((32, y), item, font=font(FONT, 17), fill=side_muted)
        y += 52
    d.text((28, H - 64), "Dry-run plans only.\nNothing is launched.", font=font(FONT, 13), fill=side_muted)

    # Header
    x0 = 300
    d.text((x0, 30), "Compatibility", font=font(BOLD, 30), fill=t["text"] if theme_name != "glass" else (245, 248, 252))
    d.text((x0, 72), "Proton / Wine detection, learned launch choice, seamless VM",
           font=font(FONT, 16), fill=t["muted"] if theme_name != "glass" else (205, 218, 234))

    # Card 1: detected runtimes
    rounded(d, [x0, 112, 1244, 372], 16, panel, t["border"] + (255,))
    d.text((x0 + 24, 130), f"Detected runtimes ({data.get('runtime_count', '?')})",
           font=font(BOLD, 19), fill=t["text"])
    y = 168
    for i in range(int(data.get("runtime_count", 0))):
        name, kind, source = data[f"runtime.{i}"].split("|")
        d.ellipse([x0 + 24, y + 6, x0 + 36, y + 18], fill=t["good"] + (255,))
        d.text((x0 + 50, y), name, font=font(BOLD, 16), fill=t["text"])
        label = f"{kind}  ·  {source}"
        tw = d.textlength(label, font=font(FONT, 14))
        rounded(d, [1220 - tw - 24, y - 2, 1220, y + 26], 13, t["pill"] + (255,))
        d.text((1220 - tw - 12, y + 2), label, font=font(FONT, 14), fill=t["muted"])
        y += 40

    # Card 2: learned launch plan
    rounded(d, [x0, 392, 1244, 584], 16, panel, t["border"] + (255,))
    d.text((x0 + 24, 410), f"Launch plan: Starfall.exe  →  {data.get('plan_runtime', '')}",
           font=font(BOLD, 19), fill=t["text"])
    y = 446
    for i in range(4):
        reason = data.get(f"reason.{i}")
        if not reason:
            break
        color = t["warn"] if "avoided" in reason else t["good"]
        d.text((x0 + 24, y), "•", font=font(BOLD, 16), fill=color)
        for line in wrap(d, reason, font(FONT, 15), 860):
            d.text((x0 + 48, y), line, font=font(FONT, 15), fill=t["text"])
            y += 22
        y += 4
    argv = data.get("plan_argv", "")
    argv = "…" + argv[argv.find("/compatibilitytools.d"):] if "/compatibilitytools.d" in argv else argv
    for line in textwrap.wrap(argv, width=96):
        d.text((x0 + 24, y + 2), line, font=font(MONO, 13), fill=t["muted"])
        y += 19

    # Card 3: seamless VM
    rounded(d, [x0, 604, 1244, 768], 16, panel, t["border"] + (255,))
    d.text((x0 + 24, 620), f"Seamless VM: {data.get('vm_name', '')}",
           font=font(BOLD, 19), fill=t["text"])
    d.text((x0 + 24, 652), data.get("vm_summary", ""), font=font(FONT, 15), fill=t["text"])
    d.text((x0 + 24, 678), data.get("vm_state", ""), font=font(FONT, 15), fill=t["good"])
    step = data.get("vm_step.1", "")
    y = 706
    for line in wrap(d, step, font(FONT, 14), 900):
        d.text((x0 + 24, y), line, font=font(FONT, 14), fill=t["muted"])
        y += 20

    img = Image.alpha_composite(img.convert("RGBA"), overlay).convert("RGB")
    os.makedirs(OUT, exist_ok=True)
    path = os.path.join(OUT, f"{theme_name}.png")
    img.save(path)
    print(path)


def main():
    data = report()
    for theme in ("light", "dark", "glass"):
        render(data, theme)


if __name__ == "__main__":
    sys.exit(main())

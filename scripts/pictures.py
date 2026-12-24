"""The README's pictures, drawn by the app's own code with made-up content.

    python scripts/pictures.py        (needs Pillow)

Tests called `picture_...` draw the tabs and the dock without a background
(and one of the setup draws its window); this puts them on glass over a made-up wallpaper, into docs/pictures.
"""
import glob
import math
import os
import re
import subprocess
import sys
import tempfile

from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "docs", "pictures")
TINT = (0x4A, 0x2F, 0x1A, 0xF5)  # the Browline theme
EDGE = (0xF6, 0xA9, 0x3B)
S = 2  # pixels to a DIP


def wallpaper(w, h):
    """Soft evening hills."""
    n = 4  # drawn small: it is smooth, and the hills are drawn after
    sky = Image.new("RGB", (w // n, h // n))
    px = sky.load()
    for y in range(h // n):
        for x in range(w // n):
            u, v = x * n / w, y * n / h
            t = min(1, v * 1.25)
            glow = max(0, 1 - math.hypot(u - 0.72, (v - 0.55) * 0.8) * 1.9) ** 2
            px[x, y] = tuple(int(min(255, a + (b - a) * t + g * glow)) for a, b, g in zip((44, 38, 110), (214, 120, 140), (90, 100, 60)))
    img = sky.resize((w, h), Image.BICUBIC)
    for i, c in enumerate([(128, 74, 128), (86, 52, 110), (52, 36, 84), (28, 22, 54)]):
        hill = Image.new("L", (w, h), 0)
        top = [(x, h * (0.6 + 0.1 * i + 0.05 * math.sin(x / w * (5 + i * 1.7) + i * 2.1) + 0.015 * math.sin(x / w * 17 + i))) for x in range(0, w + 8, 8)]
        ImageDraw.Draw(hill).polygon(top + [(w, h), (0, h)], fill=255)
        img.paste(c, mask=hill)
    return img


def floating(w, h, r):
    big = Image.new("L", (w * 2, h * 2), 0)
    ImageDraw.Draw(big).rounded_rectangle([0, 0, w * 2 - 1, h * 2 - 1], r * 2, fill=255)
    return big.resize((w, h), Image.LANCZOS)


def put(img, drawn, shape, at):
    """Glass in `shape` at `at`, with what was drawn in its middle."""
    mask = Image.new("L", img.size, 0)
    mask.paste(shape, at)
    shadow = ImageChops.offset(mask, 0, 8 * S).filter(ImageFilter.GaussianBlur(14 * S)).point(lambda v: int(v * 0.35))
    img.paste((0, 0, 0), mask=ImageChops.subtract(shadow, mask))
    glass = img.filter(ImageFilter.GaussianBlur(30 * S))
    glass = Image.blend(glass, Image.new("RGB", img.size, TINT[:3]), TINT[3] / 255)
    img.paste(glass, mask=mask)
    # The amber line round it, 1.5 DIP.
    img.paste(EDGE, mask=ImageChops.subtract(mask, mask.filter(ImageFilter.MinFilter(3 * S + 1))))
    img.paste(drawn, (at[0] + (shape.width - drawn.width) // 2, at[1] + (shape.height - drawn.height) // 2), drawn)


def drawings(*tests):
    with tempfile.TemporaryDirectory() as d:
        subprocess.run(["cargo", "test", "--quiet", "--", *tests, "--include-ignored", "--test-threads=1"], cwd=ROOT, env={**os.environ, "NP_SHOTS": d}, check=True)
        found = {}
        for f in glob.glob(os.path.join(d, "*.raw")):
            name, w, h = re.fullmatch(r"(.+)-(\d+)x(\d+)\.raw", os.path.basename(f)).groups()
            with open(f, "rb") as raw:
                found[name] = Image.frombytes("RGBa", (int(w), int(h)), raw.read(), "raw", "BGRa").convert("RGBA")
        return found


def hanging(w, h, r, cut):
    """Flush with the top, `cut` wider at each side there."""
    n = 4
    big = Image.new("L", ((w + 2 * cut) * n, h * n), 0)
    draw = ImageDraw.Draw(big)
    draw.rounded_rectangle([cut * n, -r * 2 * n, (cut + w) * n - 1, h * n - 1], r * n, fill=255)
    if cut:
        draw.polygon([(0, 0), (big.width, 0), ((cut + w) * n, cut * n), (cut * n, cut * n)], fill=255)
    return big.resize((w + 2 * cut, h), Image.LANCZOS)


def island(img, d, cut=0):
    shape = hanging(d.width, d.height, (9 if cut else 10) * S, cut * S)
    put(img, d, shape, ((img.width - shape.width) // 2, 0))


def main():
    os.makedirs(OUT, exist_ok=True)
    made = drawings("picture_", "each_page_offers")
    save = lambda img, name: img.save(os.path.join(OUT, name + ".png"), optimize=True)

    back = wallpaper(1100 * S, 560 * S)
    whole = back.crop((100 * S, 0, 1000 * S, 380 * S))
    island(whole, made["tab-music"])
    save(whole.resize((1350, 570), Image.LANCZOS), "hero")

    for name in ("music", "search", "ai", "tools", "taskmgr", "clipboard", "controls", "widgets", "calendar", "todo"):
        img = back.crop((190 * S, 60 * S, 910 * S, 380 * S))
        island(img, made["tab-" + name])
        save(img.resize((1008, 448), Image.LANCZOS), name)

    for name, to in (("setup-install", "setup"), ("settings-general", "settings")):
        d = made[name].convert("RGB")
        save(d.resize((d.width * 3 // 4, d.height * 3 // 4), Image.LANCZOS), to)

    for drawn, to in (("closed", "closed"), ("usage", "usage"), ("closed_focus", "focus")):
        strip = back.crop((190 * S, 60 * S, 910 * S, 110 * S))
        island(strip, made[drawn], cut=9)
        save(strip.resize((1008, 70), Image.LANCZOS), to)


if __name__ == "__main__":
    main()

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
TINT = (0x12, 0x12, 0x14, 0xCC)  # the Browline theme
EDGE = (0xFF, 0xFF, 0xFF, 0x59)
S = 2  # pixels to a DIP
HOLD = 0.66  # of the shoulders' curve


def wallpaper(w, h):
    """Blue hills in the early morning."""
    n = 4  # drawn small: it is smooth, and the hills are drawn after
    sky = Image.new("RGB", (w // n, h // n))
    px = sky.load()
    for y in range(h // n):
        for x in range(w // n):
            u, v = x * n / w, y * n / h
            t = min(1, v * 1.25)
            glow = max(0, 1 - math.hypot(u - 0.72, (v - 0.55) * 0.8) * 1.9) ** 2
            px[x, y] = tuple(int(min(255, a + (b - a) * t + g * glow)) for a, b, g in zip((24, 44, 104), (126, 170, 214), (70, 66, 40)))
    img = sky.resize((w, h), Image.BICUBIC)
    for i, c in enumerate([(92, 132, 178), (58, 94, 146), (34, 60, 106), (18, 34, 68)]):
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
    # The fine line round it, 1 DIP.
    line = ImageChops.subtract(mask, mask.filter(ImageFilter.MinFilter(2 * S + 1)))
    img.paste(EDGE[:3], mask=line.point(lambda v: v * EDGE[3] // 255))
    img.paste(drawn, (at[0] + (shape.width - drawn.width) // 2, at[1] + (shape.height - drawn.height) // 2), drawn)


def drawings(*tests, theme="browline"):
    with tempfile.TemporaryDirectory() as d:
        subprocess.run(["cargo", "test", "--quiet", "--", *tests, "--include-ignored", "--test-threads=1"], cwd=ROOT, env={**os.environ, "NP_SHOTS": d, "NP_THEME": theme}, check=True)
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
        # The same curve as render/shoulder.rs.
        c = cut * n
        half = [(c * (3 * HOLD * t * (1 - t) ** 2 + 3 * t * t * (1 - t) + t ** 3), c * (3 * (1 - HOLD) * t * t * (1 - t) + t ** 3)) for t in (i / 32 for i in range(33))]
        draw.polygon(half + [(big.width - x, y) for x, y in reversed(half)], fill=255)
    return big.resize((w + 2 * cut, h), Image.LANCZOS)


def themes():
    """Six themes side by side, each on its own colour."""
    cells = []
    for name, tint, edge, r in (
        ("ocean", (0x0E, 0x44, 0x6B), (0x74, 0xD4, 0xFF), 28), ("light", (0xF7, 0xF1, 0xE6), (0xD8, 0xCE, 0xBE), 8), ("mono", (0x10, 0x10, 0x11), (0xE5, 0xE5, 0xEA), 0),
        ("black", (0, 0, 0), (0xC6, 0xF1, 0x35), 0), ("rose", (0x64, 0x20, 0x43), (0xFF, 0xA3, 0xCE), 26), ("violet", (0x3D, 0x2B, 0x7A), (0xC6, 0xB2, 0xFF), 12),
    ):
        d = drawings("picture_music", "picture_tasks", "picture_search", "picture_controls", theme=name)
        d = d["tab-" + {"mono": "taskmgr", "violet": "controls", "light": "search", "black": "taskmgr"}.get(name, "music")]
        shape = hanging(d.width, d.height, max(r, 1) * S, 0)
        cell = Image.new("RGBA", (620 * S, 334 * S))
        face = Image.new("RGBA", d.size, edge + (255,))
        # (Room round it, or the filter leaves the picture's own edges alone.)
        room = Image.new("L", (d.width + 8 * S, d.height + 4 * S))
        room.paste(shape, (4 * S, 0))
        inner = room.filter(ImageFilter.MinFilter(3 * S + 1)).crop((4 * S, 0, 4 * S + d.width, d.height))
        face.paste(tint + (255,), mask=inner)
        face.alpha_composite(d)
        cell.paste(face, ((cell.width - d.width) // 2, 12 * S), shape)
        cells.append(cell)
    back = wallpaper(620 * 2 * S, 334 * 3 * S).convert("RGBA")
    for i, c in enumerate(cells):
        back.alpha_composite(c, ((i % 2) * c.width, i // 2 * c.height))
    return back.convert("RGB")


def island(img, d, r=34):
    shape = hanging(d.width, d.height, r * S, 12 * S)
    put(img, d, shape, ((img.width - shape.width) // 2, 0))


def main():
    os.makedirs(OUT, exist_ok=True)
    made = drawings("picture_", "each_page_offers")
    save = lambda img, name: img.save(os.path.join(OUT, name + ".png"), optimize=True)

    back = wallpaper(1100 * S, 560 * S)
    whole = back.crop((100 * S, 0, 1000 * S, 380 * S))
    island(whole, made["tab-music"])
    save(whole.resize((1350, 570), Image.LANCZOS), "hero")

    for name in ("music", "search", "tools", "taskmgr", "clipboard", "controls", "weather", "shelf", "calendar", "todo"):
        img = back.crop((190 * S, 60 * S, 910 * S, 380 * S))
        island(img, made["tab-" + name])
        save(img.resize((1008, 448), Image.LANCZOS), name)

    sheet = themes()
    save(sheet.resize((1240, 1002), Image.LANCZOS), "themes")

    for name, to in (("setup-install", "setup"), ("settings-general", "settings")):
        d = made[name].convert("RGB")
        save(d.resize((d.width * 3 // 4, d.height * 3 // 4), Image.LANCZOS), to)

    for drawn, to in (("closed", "closed"), ("usage", "usage"), ("closed_focus", "focus")):
        strip = back.crop((190 * S, 60 * S, 910 * S, 110 * S))
        island(strip, made[drawn], r=15)
        save(strip.resize((1008, 70), Image.LANCZOS), to)

    strip = back.crop((190 * S, 60 * S, 910 * S, 112 * S))
    pill = made["closed_song"]
    put(strip, pill, floating(pill.width, pill.height, pill.height // 2), ((strip.width - pill.width) // 2, 8 * S))
    save(strip.resize((1008, 73), Image.LANCZOS), "dynamic")

    strip = back.crop((100 * S, 60 * S, 1000 * S, 108 * S))
    clocks = [made["clock_" + n] for n in ("simple", "digital", "serif", "neon", "thin")]
    for i, d in enumerate(clocks):
        shape = hanging(d.width, d.height, 15 * S, 12 * S)
        put(strip, d, shape, (round((i + 0.5) * strip.width / len(clocks)) - shape.width // 2, 0))
    save(strip.resize((1350, 72), Image.LANCZOS), "clocks")


if __name__ == "__main__":
    main()

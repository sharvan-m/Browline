# Draws Browline's own icon: a pair of browline glasses (a heavy white brow
# bar over two thin lens rims) on a near-black tile. Writes res/browline.ico with
# every size Windows asks for, and docs/icon.png.
#
#   python scripts/make-icon.py
import os

from PIL import Image, ImageDraw

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
SS = 8  # supersampling
TILE, EDGE = (0x16, 0x16, 0x18), (0x5C, 0x5C, 0x62)
BROW, RIM = (0xFF, 0xFF, 0xFF), (0xD4, 0xD4, 0xDA)


def draw(size):
    n = size * SS
    u = lambda f: round(f * n)
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    pad = 0.02 if size < 32 else 0.05
    d.rounded_rectangle((u(pad), u(pad), u(1 - pad) - 1, u(1 - pad) - 1), u(0.1), fill=TILE, outline=EDGE, width=max(SS // 2, u(0.012)))
    small = size < 32
    rim, brow = u(0.075 if small else 0.045), u(0.15 if small else 0.12)
    top = u(0.36)
    for x0, x1 in ((0.15, 0.46), (0.54, 0.85)):
        # The lens: open at the top, where the brow covers it.
        box = (u(x0), top - u(0.13), u(x1), top + u(0.34))
        d.rounded_rectangle(box, u(0.09), outline=RIM, width=rim)
        d.rectangle((u(x0) - 1, top - u(0.14), u(x1) + 1, top), fill=TILE)
        d.rounded_rectangle((u(x0 - 0.035), top - brow // 2, u(x1 + 0.02), top + brow // 2), max(1, brow // 6), fill=BROW)
    d.rectangle((u(0.44), top - rim // 2, u(0.56), top + rim // 2), fill=BROW)
    return img.resize((size, size), Image.LANCZOS)


frames = [draw(s) for s in SIZES]
frames[-1].save(os.path.join(ROOT, "res", "browline.ico"), sizes=[(s, s) for s in SIZES], append_images=frames[:-1])
sheet = Image.new("RGBA", (420, 270), (120, 120, 125, 255))
frames[-1].save(os.path.join(ROOT, "docs", "icon.png"))
x = 270
sheet.paste(frames[-1], (7, 7), frames[-1])
for i, s in enumerate((64, 32, 16)):
    f = draw(s); sheet.paste(f, (x, 10 + i * 80), f)
sheet.save(os.path.join(os.environ.get("TEMP", "."), "browline-icon-sheet.png"))

"""Builds assets/demo.webp and assets/cards.png for the README.

1. cargo test showcase -- --ignored   (draws the frames into %TEMP%/windyisle_showcase)
2. python tools/showcase.py           (needs Pillow)
"""
import math
import pathlib
import shutil
import tempfile

from PIL import Image

SRC = pathlib.Path(tempfile.gettempdir()) / "windyisle_showcase"
OUT = pathlib.Path(__file__).resolve().parent.parent / "assets"


def load(name):
    head, data = (SRC / name).read_bytes().split(b"\n", 1)
    w, h = (int(float(v)) for v in head.split())
    return Image.frombuffer("RGBa", (w, h), data, "raw", "BGRa", 0, 1).convert("RGBA")


def wallpaper(w, h):
    """A calm evening sky, the same for every picture."""
    small = Image.new("RGB", (64, 64))
    a, b, c = (0x12, 0x1B, 0x3A), (0x2B, 0x3F, 0x73), (0x3F, 0x8F, 0x9B)
    px = []
    for y in range(64):
        for x in range(64):
            t = min(1, max(0, y / 63 * 0.8 + 0.2 * math.sin(x / 63 * 3)))
            p, q, f = (a, b, t * 2) if t < 0.5 else (b, c, t * 2 - 1)
            px.append(tuple(round(i + (j - i) * f) for i, j in zip(p, q)))
    small.putdata(px)
    return small.resize((w, h), Image.BICUBIC).convert("RGBA")


def demo():
    frames = []
    size = (640, 330)
    sky = wallpaper(840, 432)
    for path in sorted(SRC.glob("frame*")):
        img = sky.copy()
        img.alpha_composite(load(path.name))
        frames.append(img.convert("RGB").resize(size, Image.LANCZOS))
    frames[0].save(OUT / "demo.webp", save_all=True, append_images=frames[1:], duration=40, loop=0, quality=80, method=4)


def cards():
    names = ["song", "call", "mixer", "timer", "weather", "calendar", "system", "notice"]
    w, h, pad = 840, 420, 30
    sheet = wallpaper(w * 2 + pad * 2, h * 4 + pad * 2)
    for i, name in enumerate(names):
        sheet.alpha_composite(load(name), (pad + i % 2 * w, pad + i // 2 * h))
    sheet.convert("RGB").resize((sheet.width * 2 // 3, sheet.height * 2 // 3), Image.LANCZOS).save(OUT / "cards.png", optimize=True)


if __name__ == "__main__":
    demo()
    cards()
    shutil.rmtree(SRC)

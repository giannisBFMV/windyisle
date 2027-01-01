"""Draws assets/windyisle.ico: a dark island pill over two waves. Needs Pillow.

python tools/make_icon.py
"""
import math
import pathlib

from PIL import Image, ImageDraw

OUT = pathlib.Path(__file__).resolve().parent.parent / "assets"
TOP_LEFT, BOTTOM_RIGHT = (0x2D, 0xD4, 0xBF), (0x4F, 0x46, 0xE5)
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]


def draw(n=1024):
    """Big master drawing; downscaling it gives smooth edges at every size."""
    small = Image.new("RGB", (64, 64))
    small.putdata([
        tuple(round(a + (b - a) * (x + y) / 126) for a, b in zip(TOP_LEFT, BOTTOM_RIGHT))
        for y in range(64) for x in range(64)
    ])
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    mask = Image.new("L", (n, n), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0.03 * n, 0.03 * n, 0.97 * n, 0.97 * n), radius=0.27 * n, fill=255)
    img.paste(small.resize((n, n), Image.BICUBIC), (0, 0), mask)

    d = ImageDraw.Draw(img)
    d.rounded_rectangle((0.19 * n, 0.24 * n, 0.81 * n, 0.50 * n), radius=0.13 * n, fill=(0x0B, 0x0B, 0x10, 255))
    d.ellipse((0.62 * n, 0.325 * n, 0.71 * n, 0.415 * n), fill=(255, 255, 255, 255))
    r = 0.032 * n
    for y, left, right in ((0.635, 0.19, 0.81), (0.785, 0.31, 0.69)):
        for i in range(600):
            x = (left + (right - left) * i / 599) * n
            at = y * n + 0.032 * n * math.sin((x / n - 0.5) / 0.31 * math.tau)
            d.ellipse((x - r, at - r, x + r, at + r), fill=(255, 255, 255, 255))
    return img


if __name__ == "__main__":
    big = draw()
    frames = [big.resize((s, s), Image.LANCZOS) for s in SIZES]
    frames[-1].save(OUT / "windyisle.ico", sizes=[(s, s) for s in SIZES], append_images=frames[:-1])
    big.resize((256, 256), Image.LANCZOS).save(OUT / "icon.png")

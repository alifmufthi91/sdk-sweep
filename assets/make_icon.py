"""Draws the icon: treemap blocks under a glass capsule. Needs Pillow.
Run it in this folder to make sweep.ico and icon.png again."""
from PIL import Image, ImageChops, ImageDraw, ImageFilter

SCALE = 4
BLOCKS = [  # x, y, w, h in 256ths, top and bottom color
    (28, 28, 106, 128, "#4c9ef5", "#1f74d6"),
    (142, 28, 86, 74, "#f58242", "#d9541a"),
    (142, 110, 86, 46, "#10bfa0", "#00937a"),
    (28, 164, 64, 64, "#a596f5", "#7a66e0"),
    (100, 164, 128, 64, "#f2b02a", "#cc8600"),
]


def rgb(text):
    return tuple(int(text[i : i + 2], 16) for i in (1, 3, 5))


def shaded(size, top, bottom):
    strip = Image.new("RGB", (1, 256))
    for y in range(256):
        strip.putpixel((0, y), tuple(round(a + (b - a) * y / 255) for a, b in zip(top, bottom)))
    return strip.resize(size)


def rounded(size, box, radius):
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rounded_rectangle(box, radius, fill=255)
    return mask


def draw(size):
    n = size * SCALE
    unit = n / 256
    full = (n, n)
    base = Image.new("RGBA", full, (0, 0, 0, 0))
    base.paste(shaded(full, rgb("#232a38"), rgb("#0d1016")), (0, 0), rounded(full, (0, 0, n - 1, n - 1), 56 * unit))
    # Small sizes need wider gaps between the blocks to stay readable.
    pinch = 3 * unit if size <= 24 else 0
    for x, y, w, h, top, bottom in BLOCKS:
        box = [x * unit + pinch, y * unit + pinch, (x + w) * unit - pinch, (y + h) * unit - pinch]
        area = tuple(round(v) for v in box)
        fill = shaded((area[2] - area[0] + 1, area[3] - area[1] + 1), rgb(top), rgb(bottom))
        layer = Image.new("RGB", full)
        layer.paste(fill, area[:2])
        base.paste(layer, (0, 0), rounded(full, area, 14 * unit))
    if size >= 32:
        capsule = Image.new("L", full, 0)
        ImageDraw.Draw(capsule).rounded_rectangle(
            (14 * unit, 98 * unit, 242 * unit, 158 * unit), 30 * unit, fill=255)
        capsule = capsule.rotate(24, Image.Resampling.BICUBIC)
        edge = ImageChops.subtract(capsule, capsule.filter(ImageFilter.GaussianBlur(3.2 * unit)))
        shadow = capsule.filter(ImageFilter.GaussianBlur(7 * unit)).point(lambda v: v * 0.42)
        shape = base.getchannel("A")
        dark = Image.new("RGBA", full, (0, 0, 0, 255))
        base = Image.composite(dark, base, ImageChops.multiply(shadow, shape))
        # What lies behind the glass is blurred, brighter and slightly moved.
        behind = ImageChops.offset(base, round(5 * unit), round(-7 * unit))
        behind = behind.filter(ImageFilter.GaussianBlur(5 * unit))
        behind = Image.blend(behind, Image.new("RGBA", full, (255, 255, 255, 255)), 0.30)
        base = Image.composite(behind, base, ImageChops.multiply(capsule, shape))
        white = Image.new("RGBA", full, (255, 255, 255, 255))
        rim = edge.point(lambda v: min(255, round(v * 1.9)))
        base = Image.composite(white, base, ImageChops.multiply(rim, shape))
    return base.resize((size, size), Image.Resampling.LANCZOS)


sizes = [256, 128, 64, 48, 40, 32, 24, 20, 16]
images = [draw(s) for s in sizes]
images[0].save("sweep.ico", append_images=images[1:], sizes=[(s, s) for s in sizes])
draw(512).save("icon.png")

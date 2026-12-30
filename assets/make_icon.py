"""Draws the icon: a glass tube bent into an S, whose clear end is the space you get back.
Needs Pillow. Run it in this folder to make sweep.ico, icon.png and mark.png again."""
from PIL import Image, ImageChops, ImageDraw

SCALE = 8
CURVES = [
    (182, 80), (168, 56), (146, 46), (124, 46), (94, 46), (74, 63), (74, 86), (74, 112), (98, 121), (128, 128),
    (158, 135), (182, 145), (182, 170), (182, 194), (162, 210), (132, 210), (108, 210), (86, 200), (74, 176),
]
ORANGE, BLUE, TEAL = "#ff9b54", "#62adff", "#41d3b3"


def points():
    line = []
    for i in range(0, len(CURVES) - 1, 3):
        a, b, c, d = CURVES[i : i + 4]
        for step in range(300):
            t = step / 300
            u = 1 - t
            line.append(tuple(
                u**3 * a[k] + 3 * u * u * t * b[k] + 3 * u * t * t * c[k] + t**3 * d[k] for k in (0, 1)))
    return line + [CURVES[-1]]


LINE = points()
AT = [0.0]
for (x, y), (x2, y2) in zip(LINE, LINE[1:]):
    AT.append(AT[-1] + ((x2 - x) ** 2 + (y2 - y) ** 2) ** 0.5)


def stroke(n, zoom, width, start=0.0, end=100.0, cap=False, shift=(0, 0)):
    """A mask of the tube between two percentages of its length."""
    mask = Image.new("L", (n, n), 0)
    draw = ImageDraw.Draw(mask)
    unit = n / 256
    place = lambda p: (((p[0] + shift[0] - 128) * zoom + 128) * unit, ((p[1] + shift[1] - 128) * zoom + 128) * unit)
    r = width * zoom * unit / 2
    line = [place(p) for p, at in zip(LINE, AT) if start <= at / AT[-1] * 100 <= end]
    for (x, y), (x2, y2) in zip(line, line[1:]):
        far = ((x2 - x) ** 2 + (y2 - y) ** 2) ** 0.5 or 1
        dx, dy = (x2 - x) / far, (y2 - y) / far
        # A little longer than needed, so that no gaps show in the bends.
        ex, ey = x2 + dx * 1.5, y2 + dy * 1.5
        draw.polygon([(x - dy * r, y + dx * r), (ex - dy * r, ey + dx * r), (ex + dy * r, ey - dx * r),
                      (x + dy * r, y - dx * r)], fill=255)
    for x, y in (line[0], line[-1]) if cap else ():
        draw.ellipse((x - r, y - r, x + r, y + r), fill=255)
    return mask


def put(image, mask, color, alpha=1.0):
    layer = Image.new("RGBA", image.size, color)
    layer.putalpha(mask.point(lambda v: round(v * alpha)))
    image.alpha_composite(layer)


def dot(n, zoom, r):
    """The round end of the liquid."""
    mask = Image.new("L", (n, n), 0)
    unit = n / 256
    x, y = (((v - 128) * zoom + 128) * unit for v in CURVES[0])
    r *= zoom * unit
    ImageDraw.Draw(mask).ellipse((x - r, y - r, x + r, y + r), fill=255)
    return mask


def draw(size, plain=False):
    n = size * SCALE
    unit = n / 256
    image = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    if plain or size < 48:
        # Without a background, the tube can be larger, which it needs at these sizes.
        zoom = 1.12
        put(image, stroke(n, zoom, 64, cap=True), "#2b3440")
        put(image, stroke(n, zoom, 46, cap=True), "#8b98a8")
        width, parts = 46, [(0, 32, ORANGE), (32, 58, BLUE), (58, 78, TEAL)]
    else:
        zoom = 0.86
        shade = Image.new("RGBA", (1, n))
        for y in range(n):
            t = min(max((y / unit - 12) / 232, 0), 1)
            shade.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in ((42, 11), (51, 13), (63, 17))) + (255,))
        shape = Image.new("L", (n, n), 0)
        ImageDraw.Draw(shape).rounded_rectangle((12 * unit, 12 * unit, 244 * unit, 244 * unit), 58 * unit, fill=255)
        image.paste(shade.resize((n, n)), (0, 0), shape)
        inner = Image.new("L", (n, n), 0)
        ImageDraw.Draw(inner).rounded_rectangle((15 * unit, 15 * unit, 241 * unit, 241 * unit), 55 * unit, fill=255)
        put(image, ImageChops.subtract(shape, inner), "#ffffff", 0.16)
        put(image, stroke(n, zoom, 58, cap=True), "#8e98a5")
        put(image, stroke(n, zoom, 52, cap=True), "#2c343f")
        width, parts = 38, [(0, 31, ORANGE), (32.5, 57, BLUE), (58.5, 77, TEAL)]
    put(image, dot(n, zoom, width / 2), ORANGE)
    # From the back to the front, so that each part ends where the next one starts.
    for start, end, color in reversed(parts):
        put(image, stroke(n, zoom, width, start, end), color)
    if not plain and size >= 48:
        put(image, stroke(n, zoom, 5, cap=True, shift=(-5, -9)), "#ffffff", 0.34)
    return image.resize((size, size), Image.Resampling.LANCZOS)


if __name__ == "__main__":
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = [draw(size) for size in sizes]
    images[-1].save("sweep.ico", append_images=images[:-1], sizes=[(s, s) for s in sizes])
    images[-1].save("icon.png")
    draw(88, plain=True).save("mark.png")

"""Makes the program icon and the pictures of the homepage from art/out. Needs Python 3.9 and Pillow 8.2."""

import io
import struct
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ART = Path(__file__).parent
OUT = ART / "out"
SITE = ART.parent / "site" / "public"
SIZE = 1024
TOP, BOTTOM = (82, 40, 96), (30, 14, 40)
LIME = (214, 246, 92)
STEPS = "code search csv excel diff".split()
BEETLES = "code jump search caret aim git table chart page linux save update".split()

HEIGHTS = {"england": 384, "shore": 384, "land": 384, "pole": 512, "gate-0": 368, "gate-1": 368}
# The parts of the firefly in the footer: left, top, right and bottom in a picture of 640 pixels. site.css has the same numbers.
PARTS = {
    "left": (88, 204, 304, 436),
    "right": (366, 232, 584, 480),
    "body": (170, 314, 466, 616),
    "head": (190, 50, 462, 364),
    "eyes": (216, 196, 380, 284),
}

needed = ["logo", "preview", "jar", "ferry", "printer", "cloud", *HEIGHTS, *(f"part-{name}" for name in PARTS)]
needed += [f"beetle-{name}" for name in BEETLES] + [f"step-{name}" for name in STEPS]
needed += [f"{name}-{i}" for name, count in {"fly": 6, "cloth": 16, "tape": 14, "walk": 13}.items() for i in range(count)]
missing = [name for name in needed if not (OUT / f"{name}.png").exists()]

if missing:
    sys.exit(f"Run `npm run render` first. These pictures are missing: {', '.join(missing)}")


def read(name):
    return Image.open(OUT / f"{name}.png")


def resized(image, width, height):
    return image.resize((width, height), Image.LANCZOS)


def cropped(name):
    image = read(name)

    return image.crop(image.getbbox())


def save(image, name, quality=88):
    image.save(SITE / "img" / f"{name}.webp", quality=quality, method=6)


def circle_light(x, y, radius, strength):
    mask = Image.new("L", (SIZE, SIZE), 0)
    box = [int(v * SIZE) for v in (x - radius, y - radius, x + radius, y + radius)]
    ImageDraw.Draw(mask).ellipse(box, fill=int(255 * strength))

    return mask.filter(ImageFilter.GaussianBlur(SIZE * 0.12))


def tile(zoom, dx=0.0, dy=0.0, light=(0.5, 0.7, 0.3, 0.75), shadow=0.2):
    """The firefly on a dark tile with round corners."""
    image = Image.new("RGB", (SIZE, SIZE))
    draw = ImageDraw.Draw(image)

    for y in range(SIZE):
        draw.line((0, y, SIZE, y), fill=tuple(int(a + (b - a) * y / SIZE) for a, b in zip(TOP, BOTTOM)))

    image.paste(LIME, (0, 0, SIZE, SIZE), circle_light(*light))
    width = int(SIZE * zoom)
    firefly = resized(read("logo"), width, width)
    left, top = (int((SIZE - width) / 2 + d * SIZE) for d in (dx, dy))
    dark = Image.new("L", (SIZE, SIZE), 0)
    alpha = firefly.getchannel("A").point(lambda v: int(v * shadow))
    dark.paste(alpha, (left + int(SIZE * 0.012), top + int(SIZE * 0.03)))
    image.paste(tuple(int(c * 0.25) for c in BOTTOM), (0, 0, SIZE, SIZE), dark.filter(ImageFilter.GaussianBlur(SIZE * 0.02)))
    image.paste(firefly, (left, top), firefly)

    corners = Image.new("L", (SIZE * 2, SIZE * 2), 0)
    ImageDraw.Draw(corners).rounded_rectangle((0, 0, SIZE * 2 - 1, SIZE * 2 - 1), SIZE * 0.44, fill=255)
    result = Image.new("RGBA", (SIZE, SIZE))
    result.paste(image, (0, 0), resized(corners, SIZE, SIZE))

    return result


BIG = tile(1.06)
# Small icons show the firefly larger, without the ends of its antennae.
SMALL = tile(1.3, dy=-0.09)
TINY = tile(1.42, dx=0.01, dy=-0.12, light=(0.5, 0.75, 0.3, 0.6), shadow=0.1)


def icon(size):
    source = TINY if size <= 24 else SMALL if size <= 48 else BIG

    return resized(source, size, size)


def save_ico(path, sizes):
    images = []

    for size in sizes:
        data = io.BytesIO()
        icon(size).save(data, "PNG", optimize=True)
        images.append(data.getvalue())

    offset = 6 + 16 * len(sizes)
    head = struct.pack("<HHH", 0, 1, len(sizes))

    for size, data in zip(sizes, images):
        head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)

    path.write_bytes(head + b"".join(images))


save_ico(ART.parent / "assets" / "kilat.ico", (16, 20, 24, 32, 40, 48, 64, 128, 256))
save_ico(SITE / "favicon.ico", (16, 32, 48))
icon(192).save(SITE / "icon-192.png", optimize=True)
square = Image.new("RGB", (SIZE, SIZE), (56, 28, 70))
square.paste(BIG, (0, 0), BIG)
resized(square, 180, 180).save(SITE / "apple-touch-icon.png", optimize=True)
read("preview").convert("RGB").save(SITE / "img" / "og.png", optimize=True)

save(resized(read("logo"), 800, 800), "firefly")
save(icon(160), "logo", 90)


def save_strip(name, count, width, box=None):
    """Puts the pictures of one movement next to each other. `box` is the part of a picture that is not empty."""
    first = read(f"{name}-0")
    height = round(width * first.height / first.width)
    box = box or (0, 0, width, height)
    size = box[2] - box[0]
    strip = Image.new("RGBA", (size * count, box[3] - box[1]))

    for i in range(count):
        strip.paste(resized(read(f"{name}-{i}"), width, height).crop(box), (i * size, 0))

    save(strip, name, 84)


save_strip("fly", 6, 240)
save_strip("cloth", 16, 288, (0, 45, 243, 216))
save_strip("tape", 14, 576, (36, 108, 450, 306))
save_strip("walk", 13, 240, (30, 20, 220, 370))
save(resized(read("ferry"), 620, 420), "ferry", 86)

# 24 or 32 pixels for each rem.
for name in ("england", "shore", "land", "pole", "gate-0", "gate-1"):
    image = read(name)
    height = HEIGHTS[name]
    save(resized(image, round(image.width * height / image.height), height), name, 84)

for name, height in {"printer": 300, "cloud": 110}.items():
    image = cropped(name)
    save(resized(image, round(image.width * height / image.height), height), name, 86)

for name, box in PARTS.items():
    save(resized(read(f"part-{name}"), 640, 640).crop(box), f"part-{name}", 86)

for name in BEETLES:
    save(resized(read(f"beetle-{name}"), 280, 280), name, 86)

jar = cropped("jar")
save(resized(jar, 480, 480 * jar.height // jar.width), "jar")

for name in STEPS:
    save(resized(read(f"step-{name}"), 144, 144), f"step-{name}", 90)

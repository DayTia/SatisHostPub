"""Regenerate the three Windows product icons from the approved hub art."""
from pathlib import Path
from PIL import Image, ImageDraw

RES = Path(__file__).resolve().parent
ROOT = RES.parents[2]
ART = ROOT / "assets" / "dashboard"
SIZES = (16, 20, 24, 28, 32, 40, 48, 64, 96, 128, 256)


def source(name):
    icon = Image.open(ART / f"{name}.png").convert("RGBA")
    return icon.crop(icon.getbbox())


def square(icon):
    scale = 239 / max(icon.size)
    icon = icon.resize(tuple(round(n * scale) for n in icon.size), Image.Resampling.LANCZOS)
    canvas = Image.new("RGBA", (256, 256))
    canvas.paste(icon, ((256 - icon.width) // 2, (256 - icon.height) // 2))
    return canvas


def remove_icon():
    # Reuse the graphite breaker shell. Put an open dark door over the neutral bolt
    # and a restrained red arrow pointing out, so this never reads like Setup.
    panel = source("offline")
    factor = 6
    scene = Image.new("RGBA", (125 * factor, 112 * factor))
    scene.paste(panel.resize((108 * factor, 112 * factor), Image.Resampling.LANCZOS), (0, 0))
    d = ImageDraw.Draw(scene)
    box = lambda rect: tuple(round(a * factor) for a in rect)
    poly = lambda path, tone: d.polygon([box(point) for point in path], fill=tone)
    d.rounded_rectangle(box((27, 28, 78, 89)), radius=5 * factor, fill="#171716", outline="#57524a", width=2 * factor)
    d.rounded_rectangle(box((31, 32, 70, 85)), radius=3 * factor, fill="#272622")
    poly([(37, 39), (56, 35), (56, 82), (37, 77)], "#52504a")
    poly([(37, 39), (53, 37), (53, 79), (37, 77)], "#383631")
    outline = [(56, 47), (88, 47), (88, 33), (123, 57), (88, 83), (88, 69), (56, 69)]
    poly(outline, "#291d1b")
    body = [(59, 50), (91, 50), (91, 39), (117, 57), (91, 77), (91, 66), (59, 66)]
    poly(body, "#c85c4f")
    poly([(59, 50), (91, 50), (91, 39), (117, 57), (59, 57)], "#f1917d")
    return square(scene.crop(scene.getbbox()))


for filename, image in (
    ("app.ico", square(source("server"))),
    ("setup.ico", square(source("updates_download"))),
    ("uninstall.ico", remove_icon()),
):
    image.save(RES / filename, format="ICO", sizes=[(n, n) for n in SIZES])

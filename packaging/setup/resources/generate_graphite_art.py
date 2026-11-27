"""Regenerate the setup artwork from the same PNGs the SatisHost hub paints."""
from pathlib import Path
from PIL import Image

ROOT = Path(__file__).resolve().parents[3]
SIDE = 160
COLS = 5
# Enum order matches src/ui/art.rs. The transparent edge guards adjacent tiles.
ICONS = (
    "updates_available", "updates_checking", "updates_current", "updates_error", "offline",
    "updates_download", "updates_server", "copy", "feed", "settings-folder",
)

atlas = Image.new("RGBA", (SIDE * COLS, SIDE * (len(ICONS) // COLS)))
for i, name in enumerate(ICONS):
    if name == "settings-folder":
        # Paths & launch, tile 6 in the main app's settings sheet.
        sheet = Image.open(ROOT / "assets" / "settings" / "glyphs.png").convert("RGBA")
        sprite = sheet.crop((48, 48, 96, 96))
        sprite = sprite.crop(sprite.getbbox())
    else:
        sprite = Image.open(ROOT / "assets" / "dashboard" / f"{name}.png").convert("RGBA")
    scale = (SIDE - 8) / max(sprite.size)
    sprite = sprite.resize(tuple(round(s * scale) for s in sprite.size), Image.Resampling.LANCZOS)
    x = i % COLS * SIDE + (SIDE - sprite.width) // 2
    y = i // COLS * SIDE + (SIDE - sprite.height) // 2
    atlas.paste(sprite, (x, y))

# Win32 AlphaBlend interprets the pixels as premultiplied BGRA.
r, g, b, alpha = atlas.convert("RGBa").split()
payload = Image.merge("RGBA", (b, g, r, alpha)).tobytes()
Path(__file__).with_name("graphite_icons.bgra").write_bytes(payload)

#!/usr/bin/env python3
"""Little Alexey — icons of the Survival theme (0.7.x, second version).

The icons follow the inventory sprites of the reference: small painted objects with a readable
silhouette, soft shading, a highlight and a thin dark outline — not blocky 8-bit art.

How they are made (no image generation, no game files):
  1. every icon is drawn as vector shapes with cairo on a 32 × 32 grid, rendered 8× larger;
  2. it is reduced to 16, 32 and 64 px (Lanczos), so each size is drawn for its own pixel grid;
  3. at the final size a 1 px dark outline is added around the silhouette and the colours are
     reduced slightly (moderate raster look, smaller files).
Files: ui/themes/survival/icons/<name>-16.png, -32.png, -64.png. survival.css picks 16/32 for 1×
and 32/64 for 2× displays with image-set(), so they stay sharp at 100–200 %.
Platform marks are simplified redrawings that only show which site is supported (as in Classic).

Run: python scripts/survival_icons.py   (needs Pillow and cairocffi)
"""
import math
from pathlib import Path

import cairocffi as cairo
from PIL import Image, ImageChops, ImageFilter

OUT = Path(__file__).resolve().parent.parent / "ui" / "themes" / "survival" / "icons"
GRID = 32
SUPER = 8  # render scale


def rgb(hex_color, alpha=1.0):
    hex_color = hex_color.lstrip("#")
    return tuple(int(hex_color[i:i + 2], 16) / 255 for i in (0, 2, 4)) + (alpha,)


def rounded(ctx, x, y, w, h, r):
    ctx.new_sub_path()
    ctx.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    ctx.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    ctx.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    ctx.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    ctx.close_path()


def vgrad(y0, y1, *stops):
    g = cairo.LinearGradient(0, y0, 0, y1)
    for offset, color in stops:
        g.add_color_stop_rgba(offset, *rgb(*color) if isinstance(color, tuple) else rgb(color))
    return g


def fill(ctx, source):
    ctx.set_source(source) if isinstance(source, cairo.Pattern) else ctx.set_source_rgba(*rgb(source))
    ctx.fill()


def stroke(ctx, color, width):
    ctx.set_source_rgba(*rgb(color))
    ctx.set_line_width(width)
    ctx.stroke()


def triangle(ctx, cx, cy, size):
    ctx.move_to(cx - size * 0.42, cy - size * 0.5)
    ctx.line_to(cx + size * 0.58, cy)
    ctx.line_to(cx - size * 0.42, cy + size * 0.5)
    ctx.close_path()


def highlight(ctx, x, y, w, h, r, alpha=0.28):
    """Soft light on the upper half of a shape."""
    rounded(ctx, x, y, w, h * 0.48, r)
    ctx.set_source(vgrad(y, y + h * 0.5, (0, ("#ffffff", alpha)), (1, ("#ffffff", 0))))
    ctx.fill()


# ---------------- icons (32 × 32 units) ----------------

def youtube(ctx):
    rounded(ctx, 2.5, 7, 27, 18.5, 5.5)
    fill(ctx, vgrad(7, 25.5, (0, "#f0453f"), (0.55, "#d61f1f"), (1, "#9e1212")))
    highlight(ctx, 3.5, 7.8, 25, 17, 4.6, 0.30)
    triangle(ctx, 16.3, 16.3, 9.5)
    fill(ctx, vgrad(11, 21.5, (0, "#ffffff"), (1, "#e3e3e3")))


def instagram(ctx):
    g = cairo.LinearGradient(4, 29, 28, 3)
    for o, c in ((0, "#feda75"), (0.25, "#fa7e1e"), (0.55, "#d62976"), (0.8, "#962fbf"), (1, "#4f5bd5")):
        g.add_color_stop_rgba(o, *rgb(c))
    rounded(ctx, 3, 3, 26, 26, 7.5)
    ctx.set_source(g)
    ctx.fill()
    highlight(ctx, 4, 3.8, 24, 24, 6.5, 0.22)
    rounded(ctx, 8.2, 8.2, 15.6, 15.6, 4.8)
    stroke(ctx, "#ffffff", 2.3)
    ctx.arc(16, 16, 3.9, 0, 2 * math.pi)
    stroke(ctx, "#ffffff", 2.3)
    ctx.arc(20.6, 11.4, 1.35, 0, 2 * math.pi)
    fill(ctx, "#ffffff")


def pinterest(ctx):
    ctx.arc(16, 16, 13.2, 0, 2 * math.pi)
    fill(ctx, vgrad(3, 29, (0, "#ef3f45"), (0.6, "#cf1d28"), (1, "#97101a")))
    ctx.save()
    ctx.arc(16, 16, 13.2, 0, 2 * math.pi)
    ctx.clip()
    ctx.arc(16, 16, 13.2, 0, 2 * math.pi)
    ctx.set_source(vgrad(3, 16, (0, ("#ffffff", 0.28)), (1, ("#ffffff", 0))))
    ctx.fill()
    ctx.restore()
    # The "P" with a long stem running down to the left, as in the pin mark.
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    ctx.set_line_join(cairo.LINE_JOIN_ROUND)
    ctx.move_to(13.9, 12.6)
    ctx.line_to(11.3, 26.8)
    stroke(ctx, "#ffffff", 2.9)
    ctx.move_to(12.0, 17.6)
    ctx.curve_to(10.2, 15.6, 10.8, 8.4, 16.8, 8.0)
    ctx.curve_to(22.6, 7.6, 24.0, 13.2, 21.8, 16.2)
    ctx.curve_to(19.8, 19.2, 15.6, 19.0, 14.4, 17.0)
    stroke(ctx, "#ffffff", 2.9)


def vkvideo(ctx):
    # A blue VK tile with the white «VK» letters and a small red play badge: VK Video, not a
    # generic blue play button.
    rounded(ctx, 2.5, 2.5, 27, 27, 7)
    fill(ctx, vgrad(2.5, 29.5, (0, "#2f8cff"), (0.6, "#0a6cf0"), (1, "#0750b8")))
    highlight(ctx, 3.5, 3.3, 25, 25, 6, 0.22)
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    ctx.set_line_join(cairo.LINE_JOIN_ROUND)
    # V
    ctx.move_to(6.4, 8.8)
    ctx.line_to(9.8, 18.6)
    ctx.line_to(13.2, 8.8)
    stroke(ctx, "#ffffff", 2.7)
    # K
    ctx.move_to(16.6, 8.8)
    ctx.line_to(16.6, 18.6)
    ctx.move_to(22.8, 8.8)
    ctx.line_to(17.2, 13.8)
    ctx.line_to(23.0, 18.6)
    stroke(ctx, "#ffffff", 2.7)
    # play badge
    ctx.arc(23.6, 23.8, 5.4, 0, 2 * math.pi)
    fill(ctx, "#0b1c3a")
    ctx.arc(23.6, 23.8, 4.3, 0, 2 * math.pi)
    fill(ctx, vgrad(19, 28, (0, "#ff4b55"), (1, "#d01c2b")))
    triangle(ctx, 23.9, 23.8, 4.0)
    fill(ctx, "#ffffff")


def themes(ctx):
    # A painter's palette with paint dabs and a brush: «look and colours».
    ctx.move_to(16.5, 4.2)
    ctx.curve_to(26.5, 4.0, 30.5, 11.0, 29.0, 17.2)
    ctx.curve_to(27.8, 22.0, 23.0, 21.0, 21.6, 23.0)
    ctx.curve_to(20.2, 25.2, 22.8, 27.6, 18.6, 28.6)
    ctx.curve_to(9.5, 30.6, 2.6, 24.5, 3.0, 16.4)
    ctx.curve_to(3.4, 9.0, 9.0, 4.3, 16.5, 4.2)
    ctx.close_path()
    fill(ctx, vgrad(4, 29, (0, "#d9a66a"), (0.6, "#b57d43"), (1, "#83552a")))
    ctx.arc(22.4, 14.8, 2.4, 0, 2 * math.pi)  # thumb hole
    fill(ctx, "#2a1a0e")
    for x, y, c in ((9.0, 12.0, "#e33b2e"), (14.6, 8.6, "#f2c230"), (20.6, 8.4, "#3fbf4a"), (8.0, 18.6, "#2f7be0"), (12.6, 23.4, "#f4f4f4")):
        ctx.arc(x, y, 2.6, 0, 2 * math.pi)
        fill(ctx, c)
    for x, y in ((9.0, 12.0), (14.6, 8.6), (20.6, 8.4), (8.0, 18.6)):
        ctx.arc(x - 0.8, y - 0.9, 0.85, 0, 2 * math.pi)
        ctx.set_source_rgba(1, 1, 1, 0.55)
        ctx.fill()
    # brush across the palette
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    ctx.move_to(30.0, 30.0)
    ctx.line_to(20.0, 20.0)
    stroke(ctx, "#5a3a1e", 2.6)
    ctx.move_to(20.6, 20.6)
    ctx.line_to(18.4, 18.4)
    stroke(ctx, "#c9c9c9", 3.0)
    ctx.move_to(18.2, 18.2)
    ctx.line_to(15.6, 15.6)
    stroke(ctx, "#3f8ae0", 2.6)


def link(ctx):
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    for dx, dy in ((0, 0), (8.2, -8.2)):
        ctx.save()
        ctx.translate(11.6 + dx, 20.4 + dy)
        ctx.rotate(-math.pi / 4)
        rounded(ctx, -7.4, -3.9, 14.8, 7.8, 3.9)
        stroke(ctx, "#2b2b2b", 4.6)
        rounded(ctx, -7.4, -3.9, 14.8, 7.8, 3.9)
        ctx.set_source(vgrad(-4, 4, (0, "#e6e6e6"), (0.5, "#a9adb2"), (1, "#6c7075")))
        ctx.set_line_width(2.9)
        ctx.stroke()
        ctx.restore()


def folder(ctx):
    ctx.move_to(3, 8.5)
    ctx.line_to(12, 8.5)
    ctx.line_to(14.5, 11)
    ctx.line_to(28, 11)
    ctx.line_to(28, 25.5)
    ctx.line_to(3, 25.5)
    ctx.close_path()
    fill(ctx, vgrad(8, 26, (0, "#a8793f"), (1, "#7a5226")))
    ctx.move_to(2.2, 14)
    ctx.line_to(29.8, 14)
    ctx.line_to(28.2, 26)
    ctx.line_to(3.6, 26)
    ctx.close_path()
    fill(ctx, vgrad(14, 26, (0, "#f0cd8a"), (0.5, "#d9ad62"), (1, "#b98a45")))
    ctx.move_to(3.2, 15.2)
    ctx.line_to(28.8, 15.2)
    ctx.set_source_rgba(1, 1, 1, 0.35)
    ctx.set_line_width(0.9)
    ctx.stroke()


def subtitles(ctx):
    rounded(ctx, 2.5, 6, 27, 20, 3.2)
    fill(ctx, vgrad(6, 26, (0, "#4a4a4a"), (1, "#262626")))
    rounded(ctx, 4.2, 7.6, 23.6, 16.8, 2.2)
    fill(ctx, vgrad(7, 25, (0, "#1c1c1c"), (1, "#0c0c0c")))
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    for x0, x1, y in ((7.2, 17.2, 17.4), (19.6, 24.8, 17.4), (7.2, 11.6, 21.0), (14.0, 24.8, 21.0)):
        ctx.move_to(x0, y)
        ctx.line_to(x1, y)
        stroke(ctx, "#f2f2f2", 2.1)


def playlist(ctx):
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    for y, w in ((8.0, 20.0), (14.0, 20.0), (20.0, 11.5), (26.0, 11.5)):
        ctx.move_to(4.2, y)
        ctx.line_to(4.2 + w, y)
        stroke(ctx, "#1e1e1e", 4.2)
        ctx.move_to(4.2, y)
        ctx.line_to(4.2 + w, y)
        stroke(ctx, "#d8d8d8", 2.4)
    triangle(ctx, 24.0, 23.0, 9.0)
    fill(ctx, vgrad(18, 28, (0, "#4fe85a"), (1, "#1f9a2a")))


def video(ctx):
    # A video cassette: black shell, label, two reels.
    rounded(ctx, 2.5, 7.5, 27, 17, 2.4)
    fill(ctx, vgrad(7.5, 24.5, (0, "#3a3a3a"), (1, "#151515")))
    highlight(ctx, 3.2, 8.2, 25.6, 15.6, 2, 0.16)
    rounded(ctx, 6.2, 10.0, 19.6, 6.4, 1)
    fill(ctx, vgrad(10, 16.4, (0, "#f2ead8"), (1, "#cfc4a8")))
    ctx.move_to(8.0, 13.2)
    ctx.line_to(19.0, 13.2)
    stroke(ctx, "#c23b2e", 1.4)
    rounded(ctx, 8.6, 18.0, 14.8, 4.6, 2.3)
    fill(ctx, "#0b0b0b")
    for x in (11.4, 20.6):
        ctx.arc(x, 20.3, 1.7, 0, 2 * math.pi)
        fill(ctx, "#8d8d8d")


def audio(ctx):
    # An audio cassette: grey shell, coloured label, window with reels.
    rounded(ctx, 2.5, 7, 27, 18.5, 2.4)
    fill(ctx, vgrad(7, 25.5, (0, "#9a9a9a"), (1, "#5c5c5c")))
    highlight(ctx, 3.2, 7.7, 25.6, 17, 2, 0.22)
    rounded(ctx, 5.2, 9.2, 21.6, 10.6, 1.2)
    fill(ctx, vgrad(9, 20, (0, "#f0b24a"), (1, "#d9822a")))
    rounded(ctx, 8.6, 12.2, 14.8, 5.2, 2.6)
    fill(ctx, "#1a1a1a")
    for x in (11.6, 20.4):
        ctx.arc(x, 14.8, 1.8, 0, 2 * math.pi)
        fill(ctx, "#e8e8e8")
    ctx.move_to(8.0, 25.5)
    ctx.line_to(10.0, 21.6)
    ctx.line_to(22.0, 21.6)
    ctx.line_to(24.0, 25.5)
    ctx.close_path()
    fill(ctx, "#3f3f3f")


def download(ctx):
    rounded(ctx, 3.5, 21.0, 25, 7.5, 1.8)
    fill(ctx, vgrad(21, 28.5, (0, "#8a8a8a"), (1, "#4a4a4a")))
    rounded(ctx, 6.5, 22.6, 19, 2.6, 1.2)
    fill(ctx, "#1c1c1c")
    ctx.move_to(12.6, 3.5)
    ctx.line_to(19.4, 3.5)
    ctx.line_to(19.4, 12.0)
    ctx.line_to(24.6, 12.0)
    ctx.line_to(16.0, 21.4)
    ctx.line_to(7.4, 12.0)
    ctx.line_to(12.6, 12.0)
    ctx.close_path()
    fill(ctx, vgrad(3.5, 21.4, (0, "#6cf277"), (0.55, "#2fc23c"), (1, "#178a22")))
    ctx.move_to(13.6, 4.6)
    ctx.line_to(13.6, 12.6)
    ctx.set_source_rgba(1, 1, 1, 0.45)
    ctx.set_line_width(1.1)
    ctx.stroke()


def copytext(ctx):
    for x, y, top in ((3.5, 3.5, "#d8d8d8"), (11.0, 9.5, "#ffffff")):
        rounded(ctx, x, y, 17.5, 19.5, 1.6)
        fill(ctx, vgrad(y, y + 19.5, (0, top), (1, "#b9b9b9")))
        ctx.set_line_cap(cairo.LINE_CAP_ROUND)
        for i in range(4):
            yy = y + 5.0 + i * 3.6
            ctx.move_to(x + 3.2, yy)
            ctx.line_to(x + (13.6 if i < 3 else 9.6), yy)
            stroke(ctx, "#5a5a5a", 1.4)


ICONS = {
    "youtube": youtube, "instagram": instagram, "pinterest": pinterest, "vkvideo": vkvideo,
    "themes": themes, "link": link, "folder": folder, "subtitles": subtitles, "playlist": playlist,
    "video": video, "audio": audio, "download": download, "copytext": copytext,
}


def render(draw) -> Image.Image:
    size = GRID * SUPER
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    ctx = cairo.Context(surface)
    ctx.scale(SUPER, SUPER)
    draw(ctx)
    surface.flush()
    # cairo gives premultiplied BGRA
    image = Image.frombuffer("RGBA", (size, size), bytes(surface.get_data()), "raw", "BGRa", 0, 1)
    return image.copy()


def finish(big: Image.Image, px: int) -> Image.Image:
    image = big.resize((px, px), Image.LANCZOS)
    # 1 px dark outline at the final size (thinner relative line at 64 px, as a sprite would have).
    alpha = image.getchannel("A")
    grown = alpha.filter(ImageFilter.MaxFilter(3))
    ring = ImageChops.subtract(grown, alpha)
    outline = Image.new("RGBA", image.size, (14, 14, 14, 0))
    outline.putalpha(ring.point(lambda v: int(v * 0.85)))
    image = Image.alpha_composite(outline, image)
    # Moderate raster look: fewer colours (and smaller files), alpha kept.
    colours = 48 if px <= 16 else 96
    quantized = image.quantize(colors=colours, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE)
    return quantized.convert("RGBA")


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.png"):
        if old.stem in ICONS:  # first-version single files
            old.unlink()
    for name, draw in ICONS.items():
        big = render(draw)
        for px in (16, 32, 64):
            finish(big, px).save(OUT / f"{name}-{px}.png", optimize=True)
    print(f"{len(ICONS)} icons × 3 sizes -> {OUT}")


if __name__ == "__main__":
    main()

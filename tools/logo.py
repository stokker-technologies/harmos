# /// script
# requires-python = ">=3.12"
# dependencies = ["pillow==12.3.0", "resvg-py==0.6.0"]
# ///
"""Make Every Logo File From branding/logo.svg

The file names and the look of the variants are shared with the other Stokker products, so they stay as they are.

The source holds two layers: `base` is the simplified logo, and `detail` on top of it completes the detailed one. Ink is
drawn in #161616 and cuts in #EFECDF, all as filled shapes rather than strokes. The output is every combination of drawing,
frame, color and edge, plus the favicon of the documentation site.
"""

# === Imports === #

# Standard Library Imports
import io
from itertools import product
from pathlib import Path
from xml.etree import ElementTree

# Third Party Imports
import resvg_py
from PIL import Image

# === Constants === #

FOLDER = Path(__file__).resolve().parent.parent / "branding"
INK, PAPER = "#161616", "#EFECDF"
# Ink And The Ground Behind It
COLORS = {"light": (INK, PAPER), "dark": ("#DDD9C8", "#1A1A1A")}
# How Much Of The 512 Canvas The Mark Fills
FRAMES = {"free": 484, "tile": 288, "circle": 330}
EDGE = 7

# === Public Functions === #


def draw(drawing: str, frame: str, color: str, edge: float) -> str:
    """One Logo As SVG, With An Edge That Many Units Wide"""
    ink, ground = COLORS[color]
    source = ElementTree.parse(FOLDER / "logo.svg").getroot()
    wanted = ("base", "detail") if drawing == "detailed" else ("base",)
    layers = [layer for layer in source if layer.get("id") in wanted]
    left, top, width, height = map(float, source.attrib["viewBox"].split())
    scale = FRAMES[frame] / max(width, height)
    place = f"translate({256 - (left + width / 2) * scale:.2f} {256 - (top + height / 2) * scale:.2f}) scale({scale:.4f})"

    back = ""
    if frame == "tile":
        back = f'<rect x="50" y="50" width="412" height="412" rx="92" fill="{ink}"/>' if edge else ""
        back += (
            f'<rect x="{50 + edge}" y="{50 + edge}" width="{412 - 2 * edge}" height="{412 - 2 * edge}" rx="{92 - edge}" fill="{ground}"/>'
        )
    elif frame == "circle":
        back = f'<circle cx="256" cy="256" r="256" fill="{ink}"/>' if edge else ""
        back += f'<circle cx="256" cy="256" r="{256 - edge}" fill="{ground}"/>'
    elif edge:
        outline = "".join(markup(layer, cuts=False) for layer in layers).replace(INK, ground)
        back = f'<g transform="{place}" stroke="{ground}" stroke-width="{2 * edge / scale:.2f}" stroke-linejoin="round">{outline}</g>'

    # White Shows And Black Hides, So A Cut Is Transparent On Any Ground
    mask = "".join(map(markup, layers)).replace(INK, "#FFF").replace(PAPER, "#000")
    paint = f'<mask id="ink"><g transform="{place}">{mask}</g></mask>\n<rect width="512" height="512" fill="{ink}" mask="url(#ink)"/>\n'
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 512 512">\n{back}\n{paint}</svg>\n'


def markup(layer: ElementTree.Element, cuts: bool = True) -> str:
    """A Layer's Shapes, Optionally Without The Cuts"""
    fill = layer.get("fill")
    shapes = "".join(ElementTree.tostring(shape, encoding="unicode").strip() for shape in layer if cuts or shape.get("fill", fill) != PAPER)
    return f'<g fill="{fill}" transform="{layer.get("transform", "")}">{shapes}</g>'


def raster(svg: str, size: int) -> Image.Image:
    return Image.open(io.BytesIO(bytes(resvg_py.svg_to_bytes(svg_string=svg, width=size, height=size))))


def favicon() -> str:
    """The Simplified Free Logo, In The Color That Fits The Browser's Light Or Dark Theme"""
    light, dark = COLORS["light"][0], COLORS["dark"][0]
    style = f"<style>.ink{{fill:{light}}}@media (prefers-color-scheme:dark){{.ink{{fill:{dark}}}}}</style>"
    svg = draw("simplified", "free", "light", 0)
    return svg.replace(f'fill="{light}" mask=', 'class="ink" mask=').replace("<mask", f"{style}\n<mask", 1)


# === Entrypoint === #


def main() -> None:
    ElementTree.register_namespace("", "http://www.w3.org/2000/svg")
    for drawing, frame, color, edge in product(("detailed", "simplified"), FRAMES, COLORS, ("edge", "plain")):
        path = FOLDER / f"{drawing}-{frame}-{color}-{edge}"
        svg = draw(drawing, frame, color, EDGE if edge == "edge" else 0)
        path.with_suffix(".svg").write_text(svg, encoding="utf-8", newline="\n")
        raster(svg, 1024).save(path.with_suffix(".png"), optimize=True)
    (FOLDER / "favicon.svg").write_text(favicon(), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()

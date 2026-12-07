#!/usr/bin/env python3
import pathlib
import re

import pathops
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.svgLib.path import parse_path
from fontTools.ttLib import TTFont

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "assets" / "agents"
FONTS = sorted((ROOT / "assets" / "fonts").glob("MapleMono-NF-*.ttf"))
FIRST = 0x100000
NAMES = ["claude", "codex", "gemini", "agy", "opencode", "pi", "amp", "cursor-agent", "goose", "qwen"]
SIZE = 800
MIDDLE = 360


def outline(svg):
    combined = pathops.Path()
    for data in re.findall(r' d="([^"]+)"', svg):
        path = pathops.Path(fillType=pathops.FillType.EVEN_ODD)
        parse_path(data, path.getPen())
        path.simplify()
        combined.addPath(path)
    combined = combined.transform(1, 0, 0, -1)
    combined.simplify(clockwise=True)
    return combined


def glyph(path):
    left, bottom, right, top = path.bounds
    scale = SIZE / max(right - left, top - bottom)
    pen = TTGlyphPen(None)
    path.draw(TransformPen(Cu2QuPen(pen, 1), (scale, 0, 0, scale, -left * scale, MIDDLE - (bottom + top) / 2 * scale)))
    return pen.glyph()


def patch(file, outlines):
    font = TTFont(file)
    order = font.getGlyphOrder()
    advance = font["hmtx"][font.getBestCmap()[ord("m")]][0]
    for index, name in enumerate(NAMES):
        code = FIRST + index
        glyph_name = f"u{code:X}"
        if glyph_name not in font["glyf"]:
            order.append(glyph_name)
        font["glyf"].glyphs[glyph_name] = glyph(outlines[name])
        font["hmtx"][glyph_name] = (advance, 0)
        for table in font["cmap"].tables:
            if table.format == 12:
                table.cmap[code] = glyph_name
    font.setGlyphOrder(order)
    font["glyf"].glyphOrder = order
    font.save(file)


def main():
    outlines = {name: outline((SOURCE / f"{name}.svg").read_text()) for name in NAMES}
    for file in FONTS:
        patch(file, outlines)


if __name__ == "__main__":
    main()

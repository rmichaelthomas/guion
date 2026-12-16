#!/usr/bin/env python3
"""Builds the std:font conformance fixture: a small variable TrueType font written here (no
third-party design), its WOFF and WOFF2 forms, and the expected fontTools instancer results.

Usage: make_fixture.py   (needs fontTools and brotli; run from this directory)
Writes fixture.ttf, fixture.woff, fixture.woff2 and expected.json. The glyphs are a square, a
triangle with an off-curve point, a composite of both, and .notdef; wght runs 100..400..900 with an
avar map and gvar deltas that use shared and private points, so instancing exercises IUP.
"""
import json
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables.TupleVariation import TupleVariation
from fontTools.ttLib.tables._g_l_y_f import GlyphComponent
from fontTools.varLib import instancer
from fontTools.misc.roundTools import otRound

def square(pen, x0, y0, x1, y1):
    pen.moveTo((x0, y0)); pen.lineTo((x0, y1)); pen.lineTo((x1, y1)); pen.lineTo((x1, y0)); pen.closePath()

fb = FontBuilder(1000, isTTF=True)
order = [".notdef", "A", "B", "C", "space"]
fb.setupGlyphOrder(order)
fb.setupCharacterMap({0x41: "A", 0x42: "B", 0x43: "C", 0x20: "space"})
glyphs = {}
p = TTGlyphPen(None); square(p, 50, 0, 450, 700); glyphs[".notdef"] = p.glyph()
p = TTGlyphPen(None); square(p, 100, 0, 500, 700); square(p, 200, 100, 400, 600); glyphs["A"] = p.glyph()
p = TTGlyphPen(None); p.moveTo((50, 0)); p.qCurveTo((300, 800), (550, 0)); p.closePath(); glyphs["B"] = p.glyph()
p = TTGlyphPen(None); glyphs["space"] = p.glyph()
fb.setupGlyf(glyphs)
glyf = fb.font["glyf"]
c = glyf["C"] = glyf["space"].__class__()
c.numberOfContours = -1
c.components = []
for name, x, y in (("A", 0, 0), ("B", 520, 37)):
    comp = GlyphComponent(); comp.glyphName = name; comp.x = x; comp.y = y; comp.flags = 0x4
    c.components.append(comp)
fb.setupHorizontalMetrics({".notdef": (500, 50), "A": (600, 100), "B": (600, 50), "C": (1100, 100), "space": (250, 0)})
fb.setupHorizontalHeader(ascent=800, descent=-200)
fb.setupNameTable({"familyName": "Guion Fixture", "styleName": "Regular"})
fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200, sCapHeight=700, sxHeight=500)
fb.setupPost()
fb.setupFvar([("wght", 100, 400, 900, "Weight")], [])
from fontTools.ttLib import newTable
avar = newTable("avar")
avar.segments = {"wght": {-1.0: -1.0, 0.0: 0.0, 0.5: 0.4, 1.0: 1.0}}
fb.font["avar"] = avar
fb.font["glyf"].recalcBounds = True
for g in order:
    glyf[g].recalcBounds(glyf)
gvar = {
    "A": [TupleVariation({"wght": (0, 1.0, 1.0)}, [(-30, 0), (-30, 0), (30, 0), (30, 0), (20, 20), None, (-20, -20), None, (-30, 0), (30, 0), (0, 0), (0, 0)]),
          TupleVariation({"wght": (-1.0, -1.0, 0)}, [(15, 0), (15, 0), (-15, 0), (-15, 0), None, None, None, None, None, None, None, None])],
    "B": [TupleVariation({"wght": (0, 1.0, 1.0)}, [(-20, 0), (0, 40), (20, 0), (-20, 0), (20, 0), None, None])],
    "C": [TupleVariation({"wght": (0, 1.0, 1.0)}, [(0, 0), (17, 3), (0, 0), (35, 0), None, None])],
}
fb.setupGvar(gvar)
fb.save("fixture.ttf")
f = TTFont("fixture.ttf"); f.flavor = "woff"; f.save("fixture.woff")
f = TTFont("fixture.ttf"); f.flavor = "woff2"; f.save("fixture.woff2")

expected = {}
for w in (100, 250, 400, 450, 650, 900):
    inst = instancer.instantiateVariableFont(TTFont("fixture.ttf"), {"wght": w})
    out = {}
    for name in order:
        g = inst["glyf"][name]
        if g.isComposite():
            pts = [[inst.getGlyphID(cc.glyphName), otRound(cc.x), otRound(cc.y)] for cc in g.components]
        elif g.numberOfContours > 0:
            pts = [[otRound(x), otRound(y)] for x, y in g.coordinates]
        else:
            pts = []
        out[str(inst.getGlyphID(name))] = {"points": pts, "hmtx": list(inst["hmtx"][name]), "bbox": [getattr(g, k, 0) for k in ("xMin", "yMin", "xMax", "yMax")]}
    expected[str(w)] = out
json.dump(expected, open("expected.json", "w"), indent=1, sort_keys=True)
print("fixture written")

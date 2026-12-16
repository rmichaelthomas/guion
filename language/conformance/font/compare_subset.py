#!/usr/bin/env python3
"""Checks a subset from subset.gu: fontTools must load it with every table it needs, its cmap
must send the text's characters to the new glyph ids, and each kept glyph must equal fontTools'
instance (wght 450) of the original glyph, outline and advance.
Usage: compare_subset.py <variable font> <subset.ttf> <text> <pairs file from subset.gu>"""
import sys
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer
from fontTools.misc.roundTools import otRound

src, sub_path, text, pairs_path = sys.argv[1:5]
inst = instancer.instantiateVariableFont(TTFont(src), {"wght": 450})
sub = TTFont(sub_path)
problems = []
need = {"head", "hhea", "maxp", "OS/2", "post", "cmap", "glyf", "loca", "hmtx", "name"}
if not need <= set(sub.keys()): problems.append(f"missing tables {sorted(need - set(sub.keys()))}")
ids = dict(tuple(map(int, l.split(":"))) for l in open(pairs_path).read().split() if ":" in l)
iorder, sorder = inst.getGlyphOrder(), sub.getGlyphOrder()
icmap, scmap = inst.getBestCmap(), sub.getBestCmap()
for ch in text:
    if ord(ch) in icmap:
        old = inst.getGlyphID(icmap[ord(ch)])
        if scmap.get(ord(ch)) is None or sub.getGlyphID(scmap[ord(ch)]) != ids.get(old):
            problems.append(f"cmap U+{ord(ch):04X}")
def outline(font, name):
    g = font["glyf"][name]
    if g.numberOfContours <= 0: return ("e",)
    return ("s", [(otRound(x), otRound(y)) for x, y in g.coordinates], list(g.endPtsOfContours))
for old, new in ids.items():
    a, b = iorder[old], sorder[new]
    ga, gb = inst["glyf"][a], sub["glyf"][b]
    if ga.isComposite():
        comp_a = [(ids[inst.getGlyphID(c.glyphName)], otRound(c.x), otRound(c.y)) for c in ga.components]
        comp_b = [(sub.getGlyphID(c.glyphName), otRound(c.x), otRound(c.y)) for c in gb.components]
        if comp_a != comp_b: problems.append(f"glyph {old}->{new} components")
    elif outline(inst, a) != outline(sub, b):
        problems.append(f"glyph {old}->{new} outline")
    if inst["hmtx"][a] != sub["hmtx"][b]: problems.append(f"glyph {old}->{new} hmtx")
print(f"{len(ids)} glyphs kept, {len(problems)} problems")
for p in problems[:20]: print(p)
sys.exit(1 if problems else 0)

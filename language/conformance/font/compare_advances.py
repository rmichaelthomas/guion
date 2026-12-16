#!/usr/bin/env python3
"""Compares advances.gu's output (hmtx + HVAR at a location) with fontTools' VarStoreInstancer.
Usage: compare_advances.py <font> <output of advances.gu> tag=value ...   (exits 1 on a difference)"""
import sys
from fontTools.ttLib import TTFont
from fontTools.varLib.models import normalizeLocation, piecewiseLinearMap
from fontTools.varLib.varStore import VarStoreInstancer
from fontTools.misc.fixedTools import floatToFixedToFloat

font = TTFont(sys.argv[1])
ours = [float(x) for x in open(sys.argv[2]).read().split()]
loc = {k: float(v) for k, v in (a.split("=") for a in sys.argv[3:])}
axes = {a.axisTag: (a.minValue, a.defaultValue, a.maxValue) for a in font["fvar"].axes}
norm = normalizeLocation(loc, axes)
if "avar" in font:
    norm = {k: piecewiseLinearMap(v, font["avar"].segments.get(k, {})) for k, v in norm.items()}
norm = {k: floatToFixedToFloat(v, 14) for k, v in norm.items()}
hvar = font["HVAR"].table
inst = VarStoreInstancer(hvar.VarStore, font["fvar"].axes, norm)
order = font.getGlyphOrder()
bad = 0
for gid, name in enumerate(order):
    if hvar.AdvWidthMap:
        idx = hvar.AdvWidthMap.mapping[name]
    else:
        idx = gid
    want = font["hmtx"][name][0] + inst[idx]
    if abs(want - ours[gid]) > 1e-6:
        bad += 1
        if bad <= 10: print(f"glyph {gid} {name}: fontTools {want}, std:font {ours[gid]}")
print(f"{len(order)} advances compared, {bad} differ")
sys.exit(1 if bad or len(ours) != len(order) else 0)

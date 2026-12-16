#!/usr/bin/env python3
"""Compares math.gu's listing of a MATH table with fontTools' reading of the same font.
Usage: compare_math.py <font.ttf> <listing from math.gu>   (exits 1 on any difference)"""
import sys
from fontTools.ttLib import TTFont

f = TTFont(sys.argv[1]); m = f["MATH"].table; gid = f.getGlyphID
L = []
c = m.MathConstants
for name in c.__dict__:
    v = getattr(c, name); L.append(f"C {name} {getattr(v, 'Value', v)}")
gi = m.MathGlyphInfo
it = gi.MathItalicsCorrectionInfo
for g, v in zip(it.Coverage.glyphs, it.ItalicsCorrection): L.append(f"I {gid(g)} {v.Value}")
ta = gi.MathTopAccentAttachment
for g, v in zip(ta.TopAccentCoverage.glyphs, ta.TopAccentAttachment): L.append(f"T {gid(g)} {v.Value}")
for g in gi.ExtendedShapeCoverage.glyphs: L.append(f"E {gid(g)}")
mv = m.MathVariants
for kind, cov, cons in (("V", mv.VertGlyphCoverage, mv.VertGlyphConstruction), ("H", mv.HorizGlyphCoverage, mv.HorizGlyphConstruction)):
    for g, con in zip(cov.glyphs, cons):
        L.append(f"{kind} {gid(g)} " + ",".join(f"{gid(v.VariantGlyph)}/{v.AdvanceMeasurement}" for v in con.MathGlyphVariantRecord))
        if kind == "V" and con.GlyphAssembly:
            a = con.GlyphAssembly
            L.append(f"A {gid(g)} {a.ItalicsCorrection.Value} " + ",".join(f"{gid(p.glyph)}/{p.StartConnectorLength}/{p.EndConnectorLength}/{p.FullAdvance}/{p.PartFlags & 1}" for p in a.PartRecords))
ki = gi.MathKernInfo
if ki:
    for g, rec in zip(ki.MathKernCoverage.glyphs, ki.MathKernInfoRecords):
        cs = []
        for corner in ("TopRightMathKern", "TopLeftMathKern", "BottomRightMathKern", "BottomLeftMathKern"):
            k = getattr(rec, corner)
            if k is None: cs.append(";0")
            else: cs.append(":".join(str(h.Value) for h in k.CorrectionHeight) + ";" + ":".join(str(v.Value) for v in k.KernValue))
        L.append(f"K {gid(g)} " + "|".join(cs))
L.append(f"O {mv.MinConnectorOverlap}")
want = sorted(L)
got = sorted(l for l in open(sys.argv[2]).read().split("\n") if l)
missing = sorted(set(want) - set(got)); extra = sorted(set(got) - set(want))
print(f"{len(want)} MATH values compared, {len(missing) + len(extra)} differ")
for l in missing[:20]: print("fontTools only:", l)
for l in extra[:20]: print("std:font only:", l)
sys.exit(1 if missing or extra or len(want) != len(got) else 0)

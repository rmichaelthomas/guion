#!/usr/bin/env python3
"""std:font instancing against fontTools' instancer (build prompt §3.1, §3.6).

Usage: compare_instance.py <variable font> <std:font static TTF> axis=value [axis=value ...]
Instances the variable font with fontTools.varLib.instancer (full instancing, default options),
then compares every glyph: simple glyphs point for point (coordinates rounded as written, on-curve
flags, contour ends), composites component for component (glyph, offset, transform), and hmtx
(advance, left side bearing). Prints a summary and exits 1 on any difference.
"""
import sys
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer
from fontTools.misc.roundTools import otRound

def main():
    src, ours_path = sys.argv[1], sys.argv[2]
    axes = {k: float(v) for k, v in (a.split("=") for a in sys.argv[3:])}
    ref = instancer.instantiateVariableFont(TTFont(src), axes)
    ours = TTFont(ours_path)
    rg, og = ref["glyf"], ours["glyf"]
    order = ref.getGlyphOrder()
    oorder = ours.getGlyphOrder()
    bad = 0
    for i, name in enumerate(order):
        a = rg[name]
        b = og[oorder[i]]
        why = None
        if a.numberOfContours != b.numberOfContours:
            why = f"contours {a.numberOfContours} != {b.numberOfContours}"
        elif a.isComposite():
            if len(a.components) != len(b.components):
                why = "component count"
            else:
                for ca, cb in zip(a.components, b.components):
                    if ref.getGlyphID(ca.glyphName) != ours.getGlyphID(cb.glyphName) or otRound(getattr(ca, "x", 0)) != getattr(cb, "x", 0) or otRound(getattr(ca, "y", 0)) != getattr(cb, "y", 0) or getattr(ca, "transform", None) != getattr(cb, "transform", None):
                        why = f"component {ca.glyphName} ({getattr(ca,'x',0)},{getattr(ca,'y',0)}) vs ({getattr(cb,'x',0)},{getattr(cb,'y',0)})"
                        break
        elif a.numberOfContours > 0:
            ca = [(otRound(x), otRound(y)) for x, y in a.coordinates]
            cb = list(b.coordinates)
            if ca != cb:
                diff = [(k, ca[k], cb[k]) for k in range(min(len(ca), len(cb))) if ca[k] != cb[k]]
                why = f"{len(diff)} points differ, first {diff[:2]}"
            elif list(a.flags) != list(b.flags) and [f & 1 for f in a.flags] != [f & 1 for f in b.flags]:
                why = "on-curve flags"
            elif list(a.endPtsOfContours) != list(b.endPtsOfContours):
                why = "contour ends"
        if why is None:
            ma = ref["hmtx"][name]
            mb = ours["hmtx"][oorder[i]]
            if tuple(ma) != tuple(mb):
                why = f"hmtx {ma} != {mb}"
        if why:
            bad += 1
            if bad <= 10:
                print(f"glyph {i} {name}: {why}")
    print(f"{len(order)} glyphs compared, {bad} differ")
    sys.exit(1 if bad else 0)

main()

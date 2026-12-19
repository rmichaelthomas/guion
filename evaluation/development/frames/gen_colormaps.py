"""Writes `packages/frames/src/colormaps.gu` from matplotlib: the 256-entry lookup table of each named colormap, as 16-bit
red, green and blue (twelve hex digits per entry), the table `Styler.background_gradient` reads colours from.
    .venv/bin/python3 -W ignore gen_colormaps.py
"""
import os

import matplotlib
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
TARGET = os.path.join(HERE, "..", "..", "..", "packages", "frames", "src", "colormaps.gu")

NAMES = [
    "viridis", "plasma", "inferno", "magma", "cividis", "turbo",
    "Blues", "Greens", "Reds", "Oranges", "Purples", "Greys",
    "YlGn", "YlGnBu", "YlOrRd", "YlOrBr", "BuGn", "BuPu", "GnBu", "OrRd", "PuBu", "PuBuGn", "PuRd", "RdPu",
    "RdYlGn", "RdYlBu", "RdBu", "RdGy", "PiYG", "PRGn", "BrBG", "PuOr", "Spectral", "coolwarm", "bwr", "seismic",
    "hot", "cool", "gray", "binary", "bone", "copper", "pink", "jet", "autumn", "winter", "summer", "spring", "hsv",
    "afmhot", "gist_heat", "gist_gray", "Wistia", "twilight", "twilight_shifted", "cubehelix", "rainbow", "ocean", "terrain",
]


def table(name):
    cmap = matplotlib.colormaps[name]
    rgba = cmap(np.arange(256))
    out = []
    for r, g, b, _a in rgba:
        out.append("%04x%04x%04x" % (round(r * 65535), round(g * 65535), round(b * 65535)))
    return "".join(out)


def main():
    lines = [
        "# The lookup tables of the colormaps `style_background_gradient` and `style_text_gradient` take by name, from",
        "# matplotlib. Written by evaluation/development/frames/gen_colormaps.py: do not edit.",
        "",
        "# The names of the colormaps (each also with `_r` for the reverse).",
        "pub fn colormap_names() -> List[Text]:",
        "    return [" + ", ".join('"%s"' % n for n in NAMES) + "]",
        "",
        "# The 256 entries of colormap `name` as 16-bit red, green and blue in hex (twelve digits each, `\"\"` for an unknown name).",
        "pub fn colormap_table(name: Text) -> Text:",
    ]
    for n in NAMES:
        lines.append('    if name == "%s":' % n)
        lines.append('        return "%s"' % table(n))
    lines.append('    return ""')
    open(TARGET, "w").write("\n".join(lines) + "\n")
    print("wrote", len(NAMES), "colormaps")


main()

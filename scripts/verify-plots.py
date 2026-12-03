#!/usr/bin/env python3
"""Checks the golden charts of the plots package.

    python3 -I scripts/verify-plots.py packages/plots/fixtures [--binary target/debug/guion] [--out plots-verification.md]

Prints a pass/fail table and writes it to the --out file. Standard library only.

A  every fixture is well-formed XML: an svg root in the SVG namespace with <title> and <desc>
B  no script: no <script>, no on* attribute, no javascript:
C  geometry: every rect, circle, line and path in the marks group lies inside the viewBox, and the
   bars of bars.svg are as tall as their values (within 0.01 px)
D  numbers: no coordinate has more than 2 decimals or is -0
E  determinism: running each chart twice gives identical bytes, equal to the fixture
F  margins: no mark coordinate (path vertices, circle centres, line ends, box rects) lies on the
   plot frame (the axis lines, which the clip-path rect surrounds by 4 px) or on the clip rect;
   only a bar or histogram rect may touch the frame, on its zero baseline (one horizontal edge)
G  fill: on every linear numeric axis the marks span at least 1/1.15 of the plot frame (the axis
   span is at most 1.15 x the data span, so no whole-step overshoot); the histogram's x marks
   span at least 88 percent. Skipped: categorical axes, log axes (uneven ticks) and a dimension
   whose marks have no extent (the degenerate widening)
H  description: the ranges in each <desc> are the data's own extent (not the padded domain),
   checked against a table of the data in golden.gu
"""
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

SVG = "http://www.w3.org/2000/svg"
NUMBER = re.compile(r"-?\d+(?:\.\d+)?(?:e[+-]?\d+)?")
COORDINATES = {"x", "y", "cx", "cy", "x1", "y1", "x2", "y2", "width", "height", "r", "d",
               "viewBox", "stroke-width", "fill-opacity", "transform"}
# The axis ranges each golden's <desc> must report: the data in golden.gu. Histogram counts start
# at 0; bars include 0 only when a bar is 0; time instants are 2024-03-01 09:00 UTC plus 0 and 40 days.
DESC_RANGES = {
    "bars": "x: 5 categories, y from 2 to 9.25",
    "bars_grouped_negative": "x: 4 categories, y from -6.5 to 20",
    "box": "x: 3 categories, y from -40 to 85",
    "constant_series": "x from 0 to 3, y from 4 to 4",
    "escaped_title": "x from 1 to 2, y from 1 to 2",
    "histogram": "x from 0 to 995, y from 0 to 29",
    "line_two_series": "x from 0 to 5, y from -1 to 7.5",
    "line_with_gap": "x from 0 to 8, y from 1 to 8",
    "log_y": "x from 0 to 6, y from 3 to 4.5e+04",
    "scatter": "x from 0 to 98, y from 2 to 78",
    "single_point": "x from 5 to 5, y from 5 to 5",
    "time_x": "x from 03-01 to 04-10, y from 4 to 12",
}
BARS = {"north": 3.5, "south": 7.0, "east": 2.0, "west": 9.25, "centre": 5.0}


def tag(element):
    return element.tag.split("}")[-1]


def arguments(argv):
    folder, binary, out = None, "target/debug/guion", "plots-verification.md"
    rest = iter(argv)
    for item in rest:
        if item == "--binary":
            binary = next(rest)
        elif item == "--out":
            out = next(rest)
        else:
            folder = Path(item)
    if folder is None:
        sys.exit(__doc__)
    return folder, Path(binary).resolve(), Path(out)


def marks_of(root):
    for element in root.iter():
        if tag(element) == "g" and "clip-path" in element.attrib:
            return element
    return None


def path_points(d):
    numbers = [float(n) for n in NUMBER.findall(d)]
    return list(zip(numbers[0::2], numbers[1::2]))


def inside(root, element, problems, name):
    _, _, width, height = (float(n) for n in root.attrib["viewBox"].split())

    def check(x, y, what):
        if not (0 <= x <= width and 0 <= y <= height):
            problems.append(f"{name}: {what} at ({x}, {y}) is outside the viewBox")

    kind = tag(element)
    a = element.attrib
    if kind == "rect":
        x, y, w, h = (float(a[k]) for k in ("x", "y", "width", "height"))
        if w < 0 or h < 0:
            problems.append(f"{name}: a rect has a negative size")
        check(x, y, "rect corner")
        check(x + w, y + h, "rect corner")
    elif kind == "circle":
        check(float(a["cx"]), float(a["cy"]), "circle centre")
    elif kind == "line":
        check(float(a["x1"]), float(a["y1"]), "line end")
        check(float(a["x2"]), float(a["y2"]), "line end")
    elif kind == "path":
        for x, y in path_points(a["d"]):
            check(x, y, "path point")


def frame_of(root):
    """(left, top, right, bottom) of the plot frame, read from the two dark axis lines, and the
    clip-path rect as the same tuple."""
    clip = None
    for element in root.iter():
        if tag(element) == "clipPath":
            for rect in element:
                a = rect.attrib
                x, y, w, h = (float(a[k]) for k in ("x", "y", "width", "height"))
                clip = (x, y, x + w, y + h)
    axes = [e.attrib for e in root if tag(e) == "line" and e.attrib.get("stroke") == "#333333"][:2]
    if clip is None or len(axes) < 2:
        return None, clip
    left, top = float(axes[0]["x1"]), float(axes[0]["y1"])
    bottom, right = float(axes[0]["y2"]), float(axes[1]["x2"])
    return (left, top, right, bottom), clip


def on_frame(x, y, frames):
    for left, top, right, bottom in frames:
        for value, edges in ((x, (left, right)), (y, (top, bottom))):
            if any(abs(value - edge) < 0.005 for edge in edges):
                return True
    return False


def margins(root, marks, name, problems):
    frame, clip = frame_of(root)
    if frame is None:
        problems.append(f"{name}: no plot frame or clip rect found")
        return
    frames = [frame, clip]

    def check(x, y, what):
        if on_frame(x, y, frames):
            problems.append(f"{name}: {what} at ({x}, {y}) lies on the plot frame")

    for element in marks:
        kind, a = tag(element), element.attrib
        if kind == "path":
            for x, y in path_points(a["d"]):
                check(x, y, "path vertex")
        elif kind == "circle":
            check(float(a["cx"]), float(a["cy"]), "circle centre")
        elif kind == "line":
            check(float(a["x1"]), float(a["y1"]), "line end")
            check(float(a["x2"]), float(a["y2"]), "line end")
        elif kind == "rect":
            x, y, w, h = (float(a[k]) for k in ("x", "y", "width", "height"))
            left, top, right, bottom = frame
            baseline = "fill-opacity" not in a  # bars and histogram rects; boxes are translucent
            sides = [abs(x - left) < 0.005,
                     abs(x + w - right) < 0.005]
            if any(sides):
                problems.append(f"{name}: a rect side lies on the left or right frame edge")
            touching = [abs(y - top) < 0.005 or abs(y - bottom) < 0.005,
                        abs(y + h - top) < 0.005 or abs(y + h - bottom) < 0.005]
            if baseline and all(touching):
                problems.append(f"{name}: a rect spans from frame edge to frame edge")
            elif not baseline and any(touching):
                problems.append(f"{name}: a box rect edge lies on the plot frame")


def mark_extent(marks):
    xs, ys = [], []
    for element in marks:
        kind, a = tag(element), element.attrib
        if kind == "path":
            for x, y in path_points(a["d"]):
                xs.append(x)
                ys.append(y)
        elif kind == "circle":
            xs.append(float(a["cx"]))
            ys.append(float(a["cy"]))
        elif kind == "line":
            xs += [float(a["x1"]), float(a["x2"])]
            ys += [float(a["y1"]), float(a["y2"])]
        elif kind == "rect":
            x, y, w, h = (float(a[k]) for k in ("x", "y", "width", "height"))
            xs += [x, x + w]
            ys += [y, y + h]
    return xs, ys


def uneven(positions):
    gaps = [b - a for a, b in zip(positions, positions[1:])]
    return len(gaps) > 1 and max(gaps) - min(gaps) > 0.1


def fill(root, marks, name, problems):
    frame, _ = frame_of(root)
    if frame is None:
        return
    left, top, right, bottom = frame
    desc = next((e.text or "" for e in root if tag(e) == "desc"), "")
    categorical = "categories" in desc or desc.startswith("Box")
    ticks_y = sorted(float(e.attrib["y1"]) for e in root if tag(e) == "line"
                     and e.attrib.get("stroke") == "#333333"
                     and abs(float(e.attrib["x2"]) - left) < 0.005 and e.attrib["y1"] == e.attrib["y2"])
    ticks_x = sorted(float(e.attrib["x1"]) for e in root if tag(e) == "line"
                     and e.attrib.get("stroke") == "#333333"
                     and abs(float(e.attrib["y1"]) - bottom) < 0.005 and e.attrib["x1"] == e.attrib["x2"]
                     and float(e.attrib["y2"]) > bottom)
    xs, ys = mark_extent(marks)
    histogram = name.startswith("histogram")
    for label, values, lo, hi, ticks, skip in (
            ("x", xs, left, right, ticks_x, categorical), ("y", ys, top, bottom, ticks_y, False)):
        if skip or not values or uneven(ticks):
            continue
        span = max(values) - min(values)
        if span <= 0.005:
            continue
        share = span / (hi - lo)
        need = 0.88 if (histogram and label == "x") else 1 / 1.15
        if share < need:
            problems.append(f"{name}: the marks fill {share:.3f} of the {label} axis, below {need:.3f}")


def assertions(folder, binary):
    package = folder.resolve().parent
    names = sorted(p.stem for p in folder.glob("*.svg"))
    results = {k: [] for k in "ABCDEFGH"}
    failures = {k: [] for k in "ABCDEFGH"}
    shapes = {}
    for name in names:
        text = (folder / f"{name}.svg").read_text(encoding="utf-8")
        # A: well-formed
        try:
            root = ET.fromstring(text)
        except ET.ParseError as error:
            failures["A"].append(f"{name}: {error}")
            continue
        shapes[name] = root
        if root.tag != f"{{{SVG}}}svg":
            failures["A"].append(f"{name}: root is {root.tag}")
        for needed in ("title", "desc"):
            if not any(tag(e) == needed for e in root):
                failures["A"].append(f"{name}: no <{needed}>")
        # B: no script
        lowered = text.lower()
        if "<script" in lowered or "javascript:" in lowered:
            failures["B"].append(f"{name}: script or javascript: found")
        for element in root.iter():
            for attribute in element.attrib:
                if attribute.split("}")[-1].lower().startswith("on"):
                    failures["B"].append(f"{name}: attribute {attribute}")
        # D: numbers in coordinates
        for element in root.iter():
            for attribute, value in element.attrib.items():
                if attribute not in COORDINATES:
                    continue
                for token in NUMBER.findall(value):
                    decimals = len(token.split(".")[1]) if "." in token else 0
                    if decimals > 2:
                        failures["D"].append(f"{name}: {attribute}={token} has {decimals} decimals")
                    if re.fullmatch(r"-0(?:\.0+)?", token):
                        failures["D"].append(f"{name}: {attribute} has {token}")
        # H: the description reports the data
        desc = next((e.text or "" for e in root if tag(e) == "desc"), "")
        reported = desc.split("; ", 1)[-1]
        if name not in DESC_RANGES:
            failures["H"].append(f"{name}: no expected description range in the script")
        elif reported != DESC_RANGES[name]:
            failures["H"].append(f"{name}: desc reports '{reported}', the data gives '{DESC_RANGES[name]}'")
        # C: geometry
        marks = marks_of(root)
        if marks is None:
            failures["C"].append(f"{name}: no marks group")
        else:
            for element in marks:
                inside(root, element, failures["C"], name)
            # F: margins
            margins(root, marks, name, failures["F"])
            # G: fill
            fill(root, marks, name, failures["G"])
    # C: proportional bars
    if "bars" in shapes:
        marks = marks_of(shapes["bars"])
        heights = [float(r.attrib["height"]) for r in marks if tag(r) == "rect"]
        values = list(BARS.values())
        if len(heights) != len(values):
            failures["C"].append(f"bars: {len(heights)} bars, expected {len(values)}")
        else:
            scale = heights[3] / values[3]
            for height, value, label in zip(heights, values, BARS):
                if abs(height - value * scale) > 0.01 + 1e-9:
                    failures["C"].append(f"bars: {label} is {height} px, expected {value * scale:.3f}")
    # E: determinism
    for name in names:
        runs = [subprocess.run([str(binary), "run", "golden.gu", name], cwd=package,
                               capture_output=True) for _ in range(2)]
        if any(r.returncode != 0 for r in runs):
            failures["E"].append(f"{name}: guion run failed: {runs[0].stderr.decode()[:200]}")
        elif runs[0].stdout != runs[1].stdout:
            failures["E"].append(f"{name}: two runs differ")
        elif runs[0].stdout != (folder / f"{name}.svg").read_bytes():
            failures["E"].append(f"{name}: output differs from the fixture")
    return names, failures


def main():
    folder, binary, out = arguments(sys.argv[1:])
    names, failures = assertions(folder, binary)
    rows = [
        ("A", "well-formed XML, svg root, title and desc"),
        ("B", "no script, no on* attribute, no javascript:"),
        ("C", "marks inside the viewBox; bars proportional to values"),
        ("D", "coordinates have at most 2 decimals and no -0"),
        ("E", "two runs identical and equal to the fixture"),
        ("F", "no mark on the plot frame (bar baselines excepted)"),
        ("G", "marks fill at least 1/1.15 of each linear axis (no tick overshoot)"),
        ("H", "desc ranges are the data's extent, not the padded domain"),
    ]
    lines = [f"| # | assertion | files | result |", "|---|---|---|---|"]
    for key, label in rows:
        result = "PASS" if not failures[key] else "FAIL"
        lines.append(f"| {key} | {label} | {len(names)} | {result} |")
    table = "\n".join(lines)
    report = f"# plots verification\n\n{table}\n"
    for key, problems in failures.items():
        for problem in problems:
            report += f"\n- {key}: {problem}"
    out.write_text(report + "\n", encoding="utf-8")
    print(report)
    sys.exit(1 if any(failures.values()) else 0)


if __name__ == "__main__":
    main()

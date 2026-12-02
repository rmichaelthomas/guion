"""Prints the pandas 3.1.1 values that packages/frames/tests.gu checks for column_map_* and
frame_apply_*. Run it with the dev-only requirements installed:

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 expected_apply.py

The fixture is the `breadth()` frame in tests.gu (columns a, b, c, t) and the `words()` column.
`map(..., na_action="ignore")` leaves a missing value missing without calling the function, as
column_map_* do; the row-wise results are None where any input is missing (pandas would pass NaN).
"""

import pandas as pd

NA = None

a = pd.Series([3, NA, 5, -2, 8, 5, NA], dtype="Int64", name="a")
b = pd.Series([1.5, 2.0, NA, 4.0, -0.5, 2.0, NA], dtype="float64", name="b")
c = pd.Series([2, 4, 1, -3, 2, 5, 0], dtype="Int64", name="c")
t = pd.Series(["x", "y", NA, "x", "z", "y", NA], dtype="str", name="t")
w = pd.Series(["Apple pie", "banana", NA, " Cherry ", "apple pie", "BANANA", "", "ab"], dtype="str", name="w")
offset = 10
scale = 3.0


def show(label, series):
    print(label, "=", [None if pd.isna(v) else (v.item() if hasattr(v, "item") else v) for v in series])


show("a*a+1", a.map(lambda v: v * v + 1, na_action="ignore"))
show("a+offset", a.map(lambda v: v + offset, na_action="ignore"))
show("b*2+1", b.map(lambda v: v * 2.0 + 1.0, na_action="ignore"))
show("b*scale", b.map(lambda v: v * scale, na_action="ignore"))
show("a as float +0.5", a.map(lambda v: float(v) + 0.5, na_action="ignore"))
show("t upper", t.map(str.upper, na_action="ignore"))
show("t const", t.map(lambda s: "k", na_action="ignore"))
show("t + '!'", t.map(lambda s: s + "!", na_action="ignore"))
show("w len", w.map(len, na_action="ignore"))
show("int(b*10)", b.map(lambda v: int(v * 10), na_action="ignore"))
show("b > 1.8", b.map(lambda v: v > 1.8, na_action="ignore"))

df = pd.DataFrame({"a": a, "b": b, "c": c})
full = df.dropna()
show("a*b+c", pd.Series([x.a * x.b + x.c for x in full.itertuples()], index=full.index).reindex(df.index))
ac = df[["a", "c"]].dropna()
show("a+c", pd.Series([int(x.a + x.c) for x in ac.itertuples()], index=ac.index).reindex(df.index).astype("Int64"))

"""Prints the pandas 3.1.1 values that packages/frames/tests.gu checks for the column math, summary
and group aggregation functions. Run it with the dev-only requirements installed:

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 expected_breadth.py

The fixture is the `breadth()` frame in tests.gu: seven rows, `None` meaning missing.
"""

import pandas as pd

NA = None


def show(label, value):
    if isinstance(value, pd.Series):
        value = [None if pd.isna(v) else (v.item() if hasattr(v, "item") else v) for v in value]
    elif isinstance(value, float) and value != value:
        value = None
    elif hasattr(value, "item"):
        value = value.item()
    print(f"{label} = {value!r}")


a = pd.Series([3, NA, 5, -2, 8, 5, NA], dtype="Int64", name="a")
b = pd.Series([1.5, 2.0, NA, 4.0, -0.5, 2.0, NA], dtype="float64", name="b")
c = pd.Series([2, 4, 1, -3, 2, 5, 0], dtype="Int64", name="c")
p = pd.Series([True, False, NA, True, False, NA, NA], dtype="boolean", name="p")
q = pd.Series([True, True, False, NA, False, True, NA], dtype="boolean", name="q")
t = pd.Series(["x", "y", NA, "x", "z", "y", NA], dtype="str", name="t")
g = pd.Series(["u", "v", "u", "v", "u", "w", "z"], dtype="str", name="g")
df = pd.DataFrame({"a": a, "b": b, "c": c, "p": p, "q": q, "t": t, "g": g})

print("# B1 column math")
show("a+c", a + c)
show("a-c", a - c)
show("a*c", a * c)
show("a/c", a / c)
show("a+b", a + b)
show("b/a", b / a)
show("a+10", a + 10)
show("a*2.5", a * 2.5)
show("b-1", b - 1)
show("a/4", a / 4)
show("b*b", b * b)
print("# B1 masks (Kleene)")
show("p&q", p & q)
show("p|q", p | q)
show("~p", ~p)
show("is_missing a", a.isna())
show("is_missing t", t.isna())
show("b between 0.5 and 2.0", b.between(0.5, 2.0))
show("a between 3 and 5", a.between(3, 5))
show("a isin [5, 8, 99]", a.isin([5, 8, 99]))
show("t isin [x, z]", t.isin(["x", "z"]))

print("# B2 summaries")
for name, s in (("a", a), ("b", b), ("c", c)):
    show(f"{name}.min", s.min())
    show(f"{name}.max", s.max())
    show(f"{name}.std", s.std())
    show(f"{name}.var", s.var())
    show(f"{name}.median", s.median())
    for qq in (0.0, 0.1, 0.25, 0.5, 0.9, 1.0):
        show(f"{name}.quantile({qq})", s.quantile(qq))
show("a.unique", list(a.unique()))
show("t.unique", list(t.unique()))
show("g.unique", list(g.unique()))
for name, s in (("t", t), ("a", a), ("g", g)):
    vc = s.value_counts()
    show(f"{name}.value_counts index", list(vc.index))
    show(f"{name}.value_counts counts", list(vc.values))
d = df[["a", "b", "c"]].describe()
for col in d.columns:
    show(f"describe {col}", d[col])
single = pd.Series([4.0]).std()
show("one value std", single)
show("empty min", pd.Series([], dtype="float64").min())

print("# B3 group aggregations (sort=False, first-seen order)")
gb = df.groupby("g", sort=False)
for col in ("a", "b"):
    for fn in ("std", "var", "median", "first", "last", "nunique", "count", "size"):
        show(f"{col}.{fn}", getattr(gb[col], fn)())
for fn in ("first", "last", "nunique", "size"):
    show(f"t.{fn}", getattr(gb["t"], fn)())
show("p.first", gb["p"].first())
show("p.last", gb["p"].last())

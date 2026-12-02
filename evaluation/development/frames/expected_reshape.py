"""Prints the pandas 3.1.1 values that packages/frames/tests.gu checks for the joins, duplicate
removal, pivot, melt, cumulative and rolling functions. Run it with the dev-only requirements:

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 expected_reshape.py

Each line is `label = [cells]`, with a missing value as NA. A column that pandas widens to float64
to hold a gap but that frames keeps as i64 with a missing mask is written as an integer.
"""

import pandas as pd

NA = None


def cell(value, as_int=False):
    if value is None or (isinstance(value, float) and value != value) or value is pd.NA:
        return "NA"
    if as_int:
        return str(int(value))
    if isinstance(value, bool) or hasattr(value, "dtype") and value.dtype == bool:
        return "true" if value else "false"
    if isinstance(value, float):
        return repr(value)
    if hasattr(value, "item"):
        return cell(value.item(), as_int)
    return str(value)


def show(label, frame, ints=()):
    for name in frame.columns:
        cells = [cell(v, name in ints) for v in frame[name]]
        print(f"{label}.{name} = {cells!r}")


L = pd.DataFrame({"k": ["b", "a", "c", "a", "d"], "v": pd.array([1, 2, 3, 4, 5], dtype="Int64")})
R = pd.DataFrame({"k": ["a", "e", "b", "a", "f"], "w": pd.array([10, 20, 30, 40, 50], dtype="Int64")})
print("# B4 joins on a text key")
for how in ("inner", "left", "right", "outer"):
    show(f"join {how}", L.merge(R, on="k", how=how), ints=("v", "w"))

L2 = pd.DataFrame({"k": pd.array([3, 1, 2, 5], dtype="Int64"), "v": pd.array([1, 2, 3, 4], dtype="Int64")})
R2 = pd.DataFrame({"k": pd.array([2, 9, 1, 2, 0], dtype="Int64"), "v": pd.array([10, 20, 30, 40, 50], dtype="Int64")})
print("# B4 joins on an integer key, both frames with a `v` column")
for how in ("right", "outer"):
    show(f"join2 {how}", L2.merge(R2, on="k", how=how, suffixes=("", "_right")), ints=("v", "v_right"))

L3 = pd.DataFrame({"k": [1, 1, 2], "j": ["x", "y", "x"], "v": [1, 2, 3]})
R3 = pd.DataFrame({"j": ["y", "x", "z"], "k": [1, 2, 3], "w": [7, 8, 9]})
print("# B4 joins on two keys")
for how in ("right", "outer"):
    show(f"join3 {how}", L3.merge(R3, on=["k", "j"], how=how), ints=("v", "w"))

D = pd.DataFrame(
    {
        "g": ["u", "v", "u", "v", "u", "w", "z"],
        "t": pd.array(["x", "y", None, "x", "z", "y", None], dtype="str"),
        "a": pd.array([3, None, 5, -2, 8, 5, None], dtype="Int64"),
    }
)
print("# B4 drop_duplicates (keep first)")
for label, subset in (("g", ["g"]), ("t", ["t"]), ("all", None), ("g,t", ["g", "t"])):
    frame = D.drop_duplicates(subset) if subset else D.drop_duplicates()
    print(f"dedupe {label} rows = {list(frame.index)!r}")

P = pd.DataFrame({"r": ["a", "a", "b", "b", "c"], "c": ["x", "y", "x", "y", "x"], "v": [1, 2, 3, 4, 5]})
print("# B4 pivot")
show("pivot", P.pivot(index="r", columns="c", values="v").reset_index(), ints=("x", "y"))
P2 = pd.DataFrame({"r": [3, 1, 2, 1], "c": ["y", "x", "x", "y"], "v": [1.5, 2.5, None, 4.5]})
show("pivot2", P2.pivot(index="r", columns="c", values="v").reset_index())
try:
    pd.concat([P, P.iloc[[0]]]).pivot(index="r", columns="c", values="v")
except ValueError as problem:
    print(f"pivot duplicate = ERR {problem}")

M = pd.DataFrame({"id": [1, 2], "x": [10, 20], "y": pd.array([1.5, None], dtype="float64"), "z": [3, 4]})
print("# B4 melt")
show("melt xy", M.melt(id_vars=["id"], value_vars=["x", "y"]))
show("melt all", M.melt(id_vars=["id"]))
show("melt xz", M.melt(id_vars=["id"], value_vars=["x", "z"]), ints=("value",))

a = pd.Series([3, None, 5, -2, 8, 5, None], dtype="Int64")
b = pd.Series([1.5, 2.0, None, 4.0, -0.5, 2.0, None], dtype="float64")
print("# B4 cumsum and rolling")
print("cumsum a =", [cell(v, True) for v in a.cumsum()])
print("cumsum b =", [cell(v) for v in b.cumsum()])
for window in (1, 2, 3, 7, 8):
    for name, series in (("a", a.astype("float64")), ("b", b)):
        print(f"rolling({window}).sum {name} =", [cell(v) for v in series.rolling(window).sum()])
        print(f"rolling({window}).mean {name} =", [cell(v) for v in series.rolling(window).mean()])
c = pd.Series([2.0, 4.0, 1.0, -3.0, 2.0, 5.0, 0.0])
print("rolling(3).sum c =", [cell(v) for v in c.rolling(3).sum()])
print("rolling(3).mean c =", [cell(v) for v in c.rolling(3).mean()])

print("# B5 text methods")
words = pd.Series(["Apple pie", "banana", None, " Cherry ", "apple pie", "BANANA", "", "ab"], dtype="str")
for label, mask in (
    ("contains an", words.str.contains("an", regex=False)),
    ("contains empty", words.str.contains("", regex=False)),
    ("starts a", words.str.startswith("a")),
    ("ends e", words.str.endswith("e")),
):
    print(f"{label} =", [cell(v) if v is not pd.NA and v == v else "NA" for v in mask])
for label, series in (("lower", words.str.lower()), ("upper", words.str.upper()), ("strip", words.str.strip())):
    print(f"{label} =", [cell(v) for v in series])
    print(f"{label} distinct =", [cell(v) for v in series.dropna().unique()])

print("# B5 casts")
texts = pd.Series(["1", " 2", "-3", None, "4"], dtype="str")
print("text->i64 =", [cell(v, True) for v in texts.str.strip().astype("Int64")])
print("text->f64 =", [cell(v) for v in pd.Series(["1.5", "2", "1e3", None, " -0.25 "], dtype="str").str.strip().astype("float64")])
# numpy's astype("int64") truncates toward zero (pandas' nullable Int64 refuses a fraction).
print("f64->i64 =", [cell(v, True) for v in pd.Series([1.9, -1.9, 2.0, 0.5], dtype="float64").astype("int64")], "(a missing row stays missing)")
print("i64->f64 =", [cell(v) for v in pd.Series([3, None, -2], dtype="Int64").astype("float64")])
print("i64->text =", [cell(v) for v in pd.Series([3, None, -2], dtype="Int64").astype("str")])
print("f64->text =", [cell(v) for v in pd.Series([1.0, 2.5, -0.5, 1e20, 1.5e-07], dtype="float64").astype("str")])
print("bool->i64 =", [cell(v, True) for v in pd.Series([True, False, None], dtype="boolean").astype("Int64")])
print("i64->bool =", [cell(v) for v in pd.Series([0, 3, None, -1], dtype="Int64").astype("boolean")])

print("# B5 jsonl (pandas to_json orient=records, lines=True)")
J = pd.DataFrame(
    {
        "n": pd.array([3, None, -2], dtype="Int64"),
        "f": pd.array([1.5, 2.0, None], dtype="float64"),
        "s": pd.array(["x", None, "y z"], dtype="str"),
        "b": pd.array([True, False, None], dtype="boolean"),
    }
)
print(J.to_json(orient="records", lines=True))

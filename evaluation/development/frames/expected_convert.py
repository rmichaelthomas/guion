"""Prints the pandas 3.1.1 values that packages/frames/tests.gu checks for the conversion functions in
`convert.gu`: frames from records and dicts, `to_dict`, `to_numpy`, `astype`, `to_numeric`,
`infer_objects`, `factorize` and `isna`. Run with the dev-only requirements:

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 expected_convert.py

Each line is `label = [cells]` (a missing value as NA) or `label = json`.
"""

import json

import numpy as np
import pandas as pd


def cell(value):
    if value is None or value is pd.NA or (isinstance(value, float) and value != value):
        return "NA"
    if isinstance(value, (bool, np.bool_)):
        return "true" if value else "false"
    if isinstance(value, (float, np.floating)):
        return repr(float(value))
    if isinstance(value, (int, np.integer)):
        return str(int(value))
    return str(value)


def cells(series):
    return [cell(v) for v in series]


def dump(label, frame):
    for name in frame.columns:
        print(f"{label}.{name} = {cells(frame[name])!r} dtype={frame[name].dtype}")


def jsonable(value):
    if isinstance(value, dict):
        return {str(k): jsonable(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [jsonable(v) for v in value]
    if value is None or (isinstance(value, float) and value != value) or value is pd.NA:
        return None
    if isinstance(value, np.generic):
        return value.item()
    return value


def show_json(label, value):
    print(f"{label} = {json.dumps(jsonable(value), sort_keys=True, separators=(',', ':'))}")


print("# records")
dump("records", pd.DataFrame([{"a": 1, "b": "x"}, {"a": 2.5, "c": True}, {"b": "y", "c": False}]))
dump("mixed", pd.DataFrame([{"a": 1}, {"a": "x"}]))
dump("nested", pd.DataFrame([{"a": [1]}, {"a": {"k": 1}}]))
dump("ints", pd.DataFrame([{"a": 1}, {"a": 2}, {"a": None}]))

print("# from_dict orients")
dump("columns_lists", pd.DataFrame.from_dict({"a": [1, 2], "b": ["x", "y"]}))
dump("columns_dicts", pd.DataFrame.from_dict({"a": {"y": 2, "x": 1}, "b": {"z": 4, "x": 3}}))
print("columns_dicts.index =", list(pd.DataFrame.from_dict({"a": {"y": 2, "x": 1}, "b": {"z": 4, "x": 3}}).index))
dump("index", pd.DataFrame.from_dict({"r1": {"a": 1, "b": "x"}, "r2": {"a": 2, "b": "y"}}, orient="index"))
dump("split", pd.DataFrame(**{"data": [[1, "x"], [2, "y"]], "columns": ["a", "b"], "index": ["r1", "r2"]}))
dump("values", pd.DataFrame([[1, 2.5], [3, 4.5]]))

print("# to_dict")
frame = pd.DataFrame({"a": [1, 2], "b": ["x", None], "c": [1.5, 2.5]})
for orient in ("dict", "list", "records", "index", "split", "tight"):
    show_json(f"to_dict {orient}", frame.to_dict(orient=orient))
keyed = frame.set_index("b")
show_json("to_dict keyed records", keyed.to_dict(orient="records"))
show_json("to_dict keyed split", keyed.to_dict(orient="split"))

print("# to_numpy")
numbers = pd.DataFrame({"a": [1, 2, 3], "b": [0.5, 1.5, 2.5], "c": [True, False, True]})
print("to_numpy f64 =", numbers[["a", "b", "c"]].to_numpy(dtype=float).tolist())
print("to_numpy i64 =", numbers[["a", "c"]].to_numpy(dtype="int64").tolist())

print("# astype and to_numeric")
print("astype text->bool =", cells(pd.Series(["a", "", "False", "0"], dtype="str").astype(bool)))
print("astype f64->bool =", cells(pd.Series([0.0, 1.5, -2.0]).astype(bool)))
print("astype bool->f64 =", cells(pd.Series([True, False]).astype(float)))
print("to_numeric ints =", cells(pd.to_numeric(pd.Series(["1", " 2 ", "-3"]))), pd.to_numeric(pd.Series(["1", "2"])).dtype)
print("to_numeric floats =", cells(pd.to_numeric(pd.Series(["1", "2.5", "1e3"]))), pd.to_numeric(pd.Series(["1", "2.5"])).dtype)
print("to_numeric coerce =", cells(pd.to_numeric(pd.Series(["1", "x", "3", None, "nan"]), errors="coerce")))
try:
    pd.to_numeric(pd.Series(["1", "x"]))
except ValueError as problem:
    print("to_numeric raise = ValueError")
print("astype coerce-like =", cells(pd.to_numeric(pd.Series(["7", "bad"]), errors="coerce")))

print("# infer_objects (json columns)")
for label, values in [("ints", [1, 2, 3]), ("floats", [1, 2.5]), ("bools", [True, False]), ("texts", ["a", "b"]), ("mixed", [1, "a"])]:
    print(f"infer {label} =", pd.Series(values, dtype=object).infer_objects().dtype)
print("# read_csv inference (text columns)")
import io
csv = "i,f,b,t,m\n1,1.5,true,a,1\n2,2,False,b,x\n-3,1e3,TRUE,c,2.5\n"
read = pd.read_csv(io.StringIO(csv))
print("csv dtypes =", {k: str(v) for k, v in read.dtypes.items()})

print("# factorize")
for label, values in [("ints", [3, 1, 3, None, 2]), ("texts", ["b", "a", "b", None, "c"]), ("floats", [2.5, 1.5, 2.5])]:
    series = pd.Series(values)
    codes, uniques = pd.factorize(series)
    print(f"factorize {label} codes =", [int(c) for c in codes], "uniques =", cells(pd.Series(uniques)))
    codes, uniques = pd.factorize(series, sort=True)
    print(f"factorize {label} sorted codes =", [int(c) for c in codes], "uniques =", cells(pd.Series(uniques)))
codes, uniques = pd.factorize(pd.Series([True, False, True]))
print("factorize bools codes =", [int(c) for c in codes], "uniques =", cells(pd.Series(uniques)))

print("# isna / notna")
gaps = pd.DataFrame({"a": [1.0, None], "b": ["x", None]})
dump("isna", gaps.isna())
dump("notna", gaps.notna())
print("# concat of series")
print("concat =", cells(pd.concat([pd.Series([1, 2], name="a"), pd.Series([3], name="b")])))

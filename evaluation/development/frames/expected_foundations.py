"""Prints the pandas 3.1.1 facts that packages/frames/tests.gu checks for the foundations: which
dtype `pd.concat` gives two dtypes (`kind_common`), what `select_dtypes` and `is_numeric_dtype`
say (`kind_is_*`, `frame_select_kinds`), how `assert_frame_equal` treats tolerances
(`frame_assert_equal`), and the `astype`/`to_numeric`/`convert_dtypes` results the conversion
functions are checked against. Run with the dev-only requirements:

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 expected_foundations.py

Each line is `label = value`.
"""

import numpy as np
import pandas as pd
from pandas.api import types as T

KINDS = {
    "i8": np.int8, "i16": np.int16, "i32": np.int32, "i64": np.int64,
    "u8": np.uint8, "u16": np.uint16, "u32": np.uint32, "u64": np.uint64,
    "f32": np.float32, "f64": np.float64,
}
REV = {np.dtype(v): k for k, v in KINDS.items()}


def kind_of(dtype):
    dtype = np.dtype(dtype) if not isinstance(dtype, pd.DatetimeTZDtype) else dtype
    if isinstance(dtype, np.dtype) and dtype in REV:
        return REV[dtype]
    if dtype == np.dtype(bool):
        return "bool"
    if dtype == np.dtype(object):
        return "json"
    return str(dtype)


def concat_kind(a, b):
    x = pd.Series(np.array([1], dtype=a))
    y = pd.Series(np.array([1], dtype=b))
    return kind_of(pd.concat([x, y]).dtype)


print("# kind_common over numpy numeric dtypes (pd.concat)")
names = list(KINDS)
for i, a in enumerate(names):
    for b in names[i + 1:]:
        print(f"common {a} {b} = {concat_kind(KINDS[a], KINDS[b])}")

print("# kind_common with bool and text")
print("common bool i64 =", kind_of(pd.concat([pd.Series([True]), pd.Series([1])]).dtype))
print("common bool f64 =", kind_of(pd.concat([pd.Series([True]), pd.Series([1.5])]).dtype))
print("common text i64 =", kind_of(pd.concat([pd.Series(["a"]), pd.Series([1])]).dtype))
print("common bool text =", kind_of(pd.concat([pd.Series([True]), pd.Series(["a"])]).dtype))

print("# timestamp zones and units")
paris = pd.Series(pd.to_datetime(["2024-03-01"]).tz_localize("Europe/Paris"))
tokyo = pd.Series(pd.to_datetime(["2024-03-01"]).tz_localize("Asia/Tokyo"))
naive = pd.Series(pd.to_datetime(["2024-03-01"]))
print("common paris paris =", pd.concat([paris, paris]).dtype)
print("common paris tokyo =", pd.concat([paris, tokyo]).dtype)
print("common paris naive =", pd.concat([paris, naive]).dtype)
s_unit = pd.Series(pd.to_datetime(["2024-03-01"]).as_unit("s"))
ms_unit = pd.Series(pd.to_datetime(["2024-03-01"]).as_unit("ms"))
us_unit = pd.Series(pd.to_datetime(["2024-03-01"]).as_unit("us"))
print("common s ms =", pd.concat([s_unit, ms_unit]).dtype)
print("common ms us =", pd.concat([ms_unit, us_unit]).dtype)

print("# is_numeric_dtype / select_dtypes")
for label, dtype in [("i64", np.int64), ("f64", np.float64), ("bool", bool), ("u8", np.uint8), ("f32", np.float32),
                     ("timestamp", "datetime64[us]"), ("duration", "timedelta64[us]"), ("text", "str"), ("json", object)]:
    print(f"numeric {label} = {T.is_numeric_dtype(pd.Series([], dtype=dtype))}")
frame = pd.DataFrame({"a": [1], "b": [1.5], "c": [True], "d": ["x"], "e": pd.to_datetime(["2024-03-01"])})
print("select number =", list(frame.select_dtypes(include="number").columns))
print("select exclude number =", list(frame.select_dtypes(exclude="number").columns))
print("select bool =", list(frame.select_dtypes(include="bool").columns))
try:
    frame.select_dtypes()
except ValueError as problem:
    print("select none = ValueError", problem)
try:
    frame.select_dtypes(include="number", exclude="number")
except ValueError as problem:
    print("select overlap = ValueError")

print("# assert_frame_equal tolerances")
from pandas.testing import assert_frame_equal


def verdict(a, b, **kw):
    try:
        assert_frame_equal(a, b, **kw)
        return "equal"
    except AssertionError:
        return "differ"


one = pd.DataFrame({"x": [1.0, 2.0, 3.0]})
two = pd.DataFrame({"x": [1.0, 2.0, 3.000001]})
print("assert rtol=0 atol=0 =", verdict(one, two, rtol=0, atol=0))
print("assert rtol=1e-5 atol=0 =", verdict(one, two, rtol=1e-5, atol=0))
print("assert atol=1e-5 =", verdict(one, two, rtol=0, atol=1e-5))
ints = pd.DataFrame({"x": [1, 2, 3]})
print("assert int vs float check_dtype =", verdict(ints, pd.DataFrame({"x": [1.0, 2.0, 3.0]})))
print("assert int vs float no check_dtype =", verdict(ints, pd.DataFrame({"x": [1.0, 2.0, 3.0]}), check_dtype=False))
print("assert nan equal nan =", verdict(pd.DataFrame({"x": [1.0, np.nan]}), pd.DataFrame({"x": [1.0, np.nan]})))
print("assert nan vs value =", verdict(pd.DataFrame({"x": [1.0, np.nan]}), pd.DataFrame({"x": [1.0, 2.0]})))

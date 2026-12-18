"""Prints Guion tests for the cumulative functions of `window.gu` against pandas 3.1.1. Run:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_window.py > /tmp/window_tests.gu
"""

import numpy as np
import pandas as pd

from expected_rank import KINDS, g, shown as rank_shown


def shown(v):
    if isinstance(v, pd.Timestamp):
        return str(v.date()) if (v.hour, v.minute, v.second, v.microsecond) == (0, 0, 0, 0) else v.strftime("%Y-%m-%d %H:%M:%S")
    return rank_shown(v)


def lit(values):
    return "[" + ", ".join(g(shown(v)) for v in values) + "]"

CASES = []

for kind, (col, ser) in KINDS.items():
    for func in ("cummax", "cummin"):
        for skipna in (True, False):
            try:
                result = getattr(ser, func)(skipna=skipna)
            except Exception:
                continue
            guion = {"cummax": "column_cummax_with", "cummin": "column_cummin_with"}[func]
            CASES.append(("%s_%s_%s" % (func, kind, "skip" if skipna else "keep"), 'cells(unwrap(%s(%s, %s))) == %s' % (guion, col, "true" if skipna else "false", lit(list(result)))))

NUM = {
    "f64": ('column_f64_opt("v", [Some(1.5), None, Some(2.0), Some(-3.0), None, Some(0.5)])', pd.Series([1.5, None, 2.0, -3.0, None, 0.5], dtype="Float64")),
    "i64": ('column_i64_opt("v", [Some(2), None, Some(3), Some(-1), None, Some(4)])', pd.Series([2, None, 3, -1, None, 4], dtype="Int64")),
}
for kind, (col, ser) in NUM.items():
    for func, guion in (("cumsum", "column_cumsum_with"), ("cumprod", "column_cumprod_with")):
        for skipna in (True, False):
            result = getattr(ser, func)(skipna=skipna)
            CASES.append(("%s_%s_%s" % (func, kind, "skip" if skipna else "keep"), 'close_cells(unwrap(%s(%s, %s)), %s)' % (guion, col, "true" if skipna else "false", lit(list(result)))))
    CASES.append(("cumprod_%s_clean" % kind, 'close_cells(unwrap(column_cumprod(%s)), %s)' % (col.replace("None", "Some(1.0)" if kind == "f64" else "Some(1)").replace("Some(1.0)", "Some(1.0)"), lit(list(pd.Series([1.5, 1.0, 2.0, -3.0, 1.0, 0.5] if kind == "f64" else [2, 1, 3, -1, 1, 4]).cumprod())))))

gdf = pd.DataFrame({"a": [1, 2, 3]})
CASES.append(("cumcount_asc", 'ints_text(array_i64([0, 1, 2])) == %s and cells(column_cumcount(column_i64("v", [7, 8, 9]), true)) == %s' % (lit(list(gdf.groupby(lambda i: 0).cumcount())), lit(list(gdf.groupby(lambda i: 0).cumcount())))))
CASES.append(("cumcount_desc", 'cells(column_cumcount(column_i64("v", [7, 8, 9]), false)) == %s' % lit(list(gdf.groupby(lambda i: 0).cumcount(ascending=False)))))
CASES.append(("cumprod_text_errors", 'column_error_code(column_cumprod(column_text("t", ["a"]))) == "E_FRAME_KIND"'))
CASES.append(("frame_cum", 'cells(gcol(unwrap(frame_cumsum(unwrap(frame_new([column_i64("a", [1, 2, 3]), column_text("t", ["x", "y", "z"])])), [])), "a")) == ["1", "3", "6"]'))
CASES.append(("frame_cummax", 'cells(gcol(unwrap(frame_cummax(unwrap(frame_new([column_i64("a", [3, 1, 5]), column_text("t", ["x", "y", "z"])])), ["a", "t"])), "t")) == ["x", "y", "z"]'))

if __name__ == "__main__":
    for name, expr in CASES:
        print("fn test_window_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))

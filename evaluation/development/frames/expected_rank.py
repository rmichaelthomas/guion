"""Prints Guion tests for `rank.gu` (sort, argsort, rank, searchsorted, monotonic, unique, argmin/argmax)
against pandas 3.1.1, one set of cases per column kind. Run:

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_rank.py > /tmp/rank_tests.gu
"""

import datetime
import decimal

import numpy as np
import pandas as pd
import pyarrow as pa

CASES = []


def g(text):
    return '"' + text + '"'


def shown(v):
    if v is None or v is pd.NA or v is pd.NaT or (isinstance(v, float) and v != v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return "true" if v else "false"
    if isinstance(v, (int, np.integer)):
        return str(int(v))
    if isinstance(v, (float, np.floating)):
        return repr(float(v))
    return str(v)


def lit(values):
    return "[" + ", ".join(g(shown(v)) for v in values) + "]"


def opt(values, wrap):
    return "[" + ", ".join("None" if v is None else "Some(%s)" % wrap(v) for v in values) + "]"


def txt(v):
    return '"' + v + '"'


F = [3.5, None, 1.0, 3.5, -2.0, None, 1.0, 9.0]
I = [3, None, 1, 3, -2, None, 1, 9]
T = ["pear", None, "apple", "pear", "Zed", None, "apple", "fig"]
B = [True, None, False, True, False, None, False, True]
D = ["2024-03-01", None, "2023-01-05", "2024-03-01", "1999-12-31", None, "2023-01-05", "2030-07-04"]
TS = [None if d is None else d + "T10:20:30Z" for d in D]
DUR = [5000000, None, 100, 5000000, -300, None, 100, 99999999999]
DEC = ["3.50", None, "1.00", "3.50", "-2.00", None, "1.00", "9.00"]
CAT = ["mid", None, "lo", "mid", "hi", None, "lo", "hi"]
N8 = [3, None, 1, 3, -2, None, 1, 100]

KINDS = {
    "f64": ('column_f64_opt("v", %s)' % opt(F, repr), pd.Series(F, dtype="Float64")),
    "i64": ('column_i64_opt("v", %s)' % opt(I, str), pd.Series(I, dtype="Int64")),
    "text": ('column_text_opt("v", %s)' % opt(T, txt), pd.Series(T, dtype="str")),
    "bool": ('column_bool_opt("v", %s)' % opt(B, lambda v: "true" if v else "false"), pd.Series(B, dtype="boolean")),
    "date": ('unwrap(column_cast(column_text_opt("v", %s), "date"))' % opt(D, txt), pd.Series(pd.to_datetime(D))),
    "timestamp": ('unwrap(column_cast(column_text_opt("v", %s), "timestamp"))' % opt(TS, txt), pd.Series(pd.to_datetime([None if t is None else t[:-1] for t in TS]))),
    "duration": ('column_duration_opt("v", %s)' % opt(DUR, str), pd.Series(pd.to_timedelta(DUR, unit="us"))),
    "decimal": ('unwrap(column_decimal_unscaled("v", %s, 10, 2))' % opt(DEC, lambda v: str(int(decimal.Decimal(v).scaleb(2)))), pd.Series([None if v is None else decimal.Decimal(v) for v in DEC], dtype=pd.ArrowDtype(pa.decimal128(10, 2)))),
    "category": ('unwrap(column_category(column_text_opt("v", %s), ["lo", "mid", "hi"], true))' % opt(CAT, txt), pd.Series(pd.Categorical(CAT, categories=["lo", "mid", "hi"], ordered=True))),
    "i8": ('unwrap(column_narrow_opt("v", "i8", %s))' % opt(N8, str), pd.Series(N8, dtype="Int8")),
}


def positions(index):
    return [str(int(i)) for i in index]


def order_cases():
    for kind, (col, ser) in KINDS.items():
        for asc in (True, False):
            for na_first in (False, True):
                srt = ser.sort_values(ascending=asc, na_position="first" if na_first else "last", kind="stable")
                expr = 'ints_text(unwrap(column_sort_order(%s, %s, %s)))' % (col, "true" if asc else "false", "true" if na_first else "false")
                CASES.append(("sort_%s_%s_%s" % (kind, "asc" if asc else "desc", "nafirst" if na_first else "nalast"), expr, lit(positions(srt.index))))
        arg = ser.argsort()
        CASES.append(("argsort_%s" % kind, 'ints_text(unwrap(column_argsort(%s, true)))' % col, lit(list(arg))))
        for method in ["average", "min", "max", "first", "dense"]:
            for asc in (True, False):
                for na_option in ["keep", "top", "bottom"]:
                    if kind in ("bool",) and method == "x":
                        continue
                    try:
                        ranked = ser.rank(method=method, ascending=asc, na_option=na_option)
                    except Exception:
                        continue
                    opts = 'rank_with_na_option(rank_with_ascending(rank_with_method(rank_options(), "%s"), %s), "%s")' % (method, "true" if asc else "false", na_option)
                    CASES.append(("rank_%s_%s_%s_%s" % (kind, method, "asc" if asc else "desc", na_option), 'close_cells(unwrap(column_rank(%s, %s)), %s)' % (col, opts, lit(list(ranked))), "")) # pandas gives UInt64 for non-average ranks of nullable data; Guion is f64
        CASES.append(("rank_pct_%s" % kind, 'close_cells(unwrap(column_rank(%s, rank_with_pct(rank_options(), true))), %s)' % (col, lit(list(ser.rank(pct=True)))), ""))
        CASES.append(("argmin_%s" % kind, 'unwrap(column_argmin(%s)) == Some(%d)' % (col, int(ser.argmin())), None))
        CASES.append(("argmax_%s" % kind, 'unwrap(column_argmax(%s)) == Some(%d)' % (col, int(ser.argmax())), None))
        CASES.append(("unique_%s" % kind, 'unwrap(column_is_unique(%s)) == %s' % (col, "true" if ser.is_unique else "false"), None))


order_cases()

# monotonic and searchsorted need clean sorted data
SORTED = {
    "i64": ('column_i64("v", [1, 3, 3, 7, 9])', pd.Series([1, 3, 3, 7, 9]), ["0", "3", "4", "10", "7"]),
    "f64": ('column_f64("v", [1.5, 3.0, 3.0, 7.25, 9.0])', pd.Series([1.5, 3.0, 3.0, 7.25, 9.0]), ["0.5", "3.0", "4.0", "10.0", "7.25"]),
    "text": ('column_text("v", ["apple", "fig", "fig", "pear", "zed"])', pd.Series(["apple", "fig", "fig", "pear", "zed"], dtype="str"), ["aaa", "fig", "grape", "zzz", "pear"]),
}
for kind, (col, ser, needles) in SORTED.items():
    needle_col = {"i64": "column_i64", "f64": "column_f64", "text": "column_text"}[kind]
    values = needles
    if kind == "i64":
        values = [0, 3, 4, 10, 7]
        lit_values = "[0, 3, 4, 10, 7]"
    elif kind == "f64":
        values = [0.5, 3.0, 4.0, 10.0, 7.25]
        lit_values = "[0.5, 3.0, 4.0, 10.0, 7.25]"
    else:
        lit_values = "[" + ", ".join(txt(v) for v in values) + "]"
    for side in ("left", "right"):
        expected = ser.searchsorted(pd.Series(values, dtype=ser.dtype), side=side)
        CASES.append(("searchsorted_%s_%s" % (kind, side), 'ints_text(unwrap(column_searchsorted(%s, %s("n", %s), "%s")))' % (col, needle_col, lit_values, side), lit(list(expected))))
    CASES.append(("monotonic_up_%s" % kind, 'unwrap(column_is_monotonic(%s, true, false)) == %s' % (col, "true" if ser.is_monotonic_increasing else "false"), None))
    CASES.append(("monotonic_strict_up_%s" % kind, 'unwrap(column_is_monotonic(%s, true, true)) == %s' % (col, "true" if ser.is_unique and ser.is_monotonic_increasing else "false"), None))
    CASES.append(("monotonic_down_%s" % kind, 'unwrap(column_is_monotonic(%s, false, false)) == %s' % (col, "true" if ser.is_monotonic_decreasing else "false"), None))
CASES.append(("monotonic_missing", 'unwrap(column_is_monotonic(column_i64_opt("v", [Some(1), None, Some(3)]), true, false)) == %s' % ("true" if pd.Series([1, None, 3], dtype="Int64").is_monotonic_increasing else "false"), None))
CASES.append(("monotonic_decreasing_real", 'unwrap(column_is_monotonic(column_i64("v", [9, 5, 5, 1]), false, false)) == true', None))

if __name__ == "__main__":
    for name, expr, expected in CASES:
        if expected == "":
            print("fn test_rank_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))
        elif expected is None:
            print("fn test_rank_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))
        else:
            print("fn test_rank_pandas_%s() -> Unit:\n    assert(%s == %s)\n" % (name, expr, expected))

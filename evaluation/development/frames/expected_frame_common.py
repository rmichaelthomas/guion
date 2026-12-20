"""Shared helpers for the expected_frame_*.py scripts of the frame-level work (indexing, groupby,
merge, reshape, apply, query): build a Guion frame expression and the pandas frame from one description,
and write a pandas result as the Guion lists a test compares with `tf_frame_is`. Run with the venv:

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_frame_group.py > /tmp/frame_group_tests.gu
"""

import numpy as np
import pandas as pd

CASES = []
RAW = []


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"') + '"'


def is_na(v):
    return v is None or v is pd.NA or v is pd.NaT or (isinstance(v, float) and v != v)


def shown(v):
    if is_na(v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return "true" if v else "false"
    if isinstance(v, (int, np.integer)):
        return str(int(v))
    if isinstance(v, (float, np.floating)):
        return repr(float(v))
    if isinstance(v, pd.Timestamp):
        return v.strftime("%Y-%m-%dT%H:%M:%S")
    return str(v)


def lit(values):
    return "[" + ", ".join(g(shown(v)) for v in values) + "]"


def kind_of(values):
    present = [v for v in values if not is_na(v)]
    if not present:
        return "f64"
    if all(isinstance(v, (bool, np.bool_)) for v in present):
        return "bool"
    if all(isinstance(v, (int, np.integer)) and not isinstance(v, (bool, np.bool_)) for v in present):
        return "i64"
    if all(isinstance(v, (int, float, np.integer, np.floating)) and not isinstance(v, (bool, np.bool_)) for v in present):
        return "f64"
    if all(isinstance(v, str) for v in present):
        return "text"
    raise ValueError("mixed column " + repr(values))


def col_expr(name, values, kind=None):
    kind = kind or kind_of(values)
    if kind == "f64":
        wrap = lambda v: repr(float(v))
    elif kind == "i64":
        wrap = lambda v: str(int(v))
    elif kind == "bool":
        wrap = lambda v: "true" if v else "false"
    else:
        wrap = g
    items = ", ".join("None" if is_na(v) else "Some(%s)" % wrap(v) for v in values)
    return 'column_%s_opt(%s, [%s])' % (kind, g(name), items)


PD_DTYPE = {"i64": "Int64", "f64": "Float64", "bool": "boolean", "text": "str"}


def make(data, kinds=None):
    """data: dict name -> list. Returns (guion expression of the frame, pandas DataFrame)."""
    kinds = kinds or {}
    exprs = []
    series = {}
    for name, values in data.items():
        kind = kinds.get(name) or kind_of(values)
        exprs.append(col_expr(name, values, kind))
        series[name] = pd.array(values, dtype=PD_DTYPE[kind])
    return "unwrap(frame_new([%s]))" % ", ".join(exprs), pd.DataFrame(series)


def flat(df):
    """The columns a Guion frame has for a pandas frame: index levels (named) first, then columns."""
    if isinstance(df, pd.Series):
        df = df.to_frame()
    named = any(n is not None for n in df.index.names)
    if named:
        df = df.reset_index()
    names = []
    for c in df.columns:
        names.append("_".join(str(p) for p in c if str(p) != "") if isinstance(c, tuple) else str(c))
    df = df.copy()
    df.columns = names
    return df


def frame_lit(df):
    df = flat(df)
    names = "[" + ", ".join(g(n) for n in df.columns) + "]"
    cols = "[" + ", ".join(lit(list(df[c])) for c in df.columns) + "]"
    return names, cols


def case(name, expr, df):
    names, cols = frame_lit(df)
    CASES.append((name, ("got", expr, names, cols)))


def check(name, expr):
    CASES.append((name, expr))


def emit(prefix):
    for text in RAW:
        print(text)
    for name, expr in CASES:
        name = name.replace("-", "m").replace(".", "_")
        if isinstance(expr, tuple):
            print("fn test_frame_%s_%s() -> Unit:\n    let got = %s\n    assert(tf_frame_is(got, %s, %s))\n" % (prefix, name, expr[1], expr[2], expr[3]))
        else:
            print("fn test_frame_%s_%s() -> Unit:\n    assert(%s)\n" % (prefix, name, expr))

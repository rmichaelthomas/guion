"""Prints Guion tests for `describe.gu` against pandas 3.1.1. Run:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_describe.py > /tmp/describe_tests.gu
"""

import io

import numpy as np
import pandas as pd

CASES = []


def g(v):
    return '"' + str(v) + '"'


def shown(v):
    if v is None or v is pd.NA or v is pd.NaT or (isinstance(v, float) and v != v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return "true" if v else "false"
    if isinstance(v, pd.Timestamp):
        return v.strftime("%Y-%m-%d %H:%M:%S")
    if isinstance(v, (int, np.integer)):
        return str(int(v))
    if isinstance(v, (float, np.floating)):
        return repr(float(v))
    return str(v)


def lit(values):
    return "[" + ", ".join(g(shown(v)) for v in values) + "]"


N = [1.0, 2.0, 3.0, None, 10.5]
I = [4, 8, None, 15, 16]
S = ["a", "b", "a", None, "c"]
B = [True, False, True, True, None]
D = ["2024-01-01", "2024-01-03", None, "2024-01-02", "2024-02-10"]
C = ["x", "y", "x", None, "x"]
GF = ('unwrap(frame_new([column_f64_opt("n", [%s]), column_i64_opt("i", [%s]), column_text_opt("s", [%s]), column_bool_opt("b", [%s]), '
      'unwrap(column_cast(column_text_opt("d", [%s]), "timestamp")), unwrap(column_category(column_text_opt("c", [%s]), ["x", "y"], false))]))' % (
          ", ".join("None" if v is None else "Some(%r)" % v for v in N),
          ", ".join("None" if v is None else "Some(%d)" % v for v in I),
          ", ".join("None" if v is None else 'Some("%s")' % v for v in S),
          ", ".join("None" if v is None else "Some(%s)" % ("true" if v else "false") for v in B),
          ", ".join("None" if v is None else 'Some("%sT00:00:00Z")' % v for v in D),
          ", ".join("None" if v is None else 'Some("%s")' % v for v in C)))
DF = pd.DataFrame({"n": N, "i": pd.array(I, dtype="Int64"), "s": pd.array(S, dtype="str"), "b": pd.array(B, dtype="boolean"), "d": pd.to_datetime(D), "c": pd.Categorical(C, categories=["x", "y"])})


def describe_case(name, options, **kwargs):
    res = DF.describe(**kwargs)
    parts = ['frame_names(r) == [%s]' % ", ".join(g(c) for c in ["statistic"] + list(res.columns)), 'cells(gcol(r, "statistic")) == %s' % lit(res.index)]
    for c in res.columns:
        parts.append('loose_cells(gcol(r, "%s"), %s)' % (c, lit(res[c])))
    CASES.append((name, "let r = unwrap(frame_describe_with(%s, %s))\n    assert(%s)" % (GF, options, " and ".join(parts))))


describe_case("default", "describe_options()")
describe_case("all", 'describe_with_include(describe_options(), ["all"])', include="all")
describe_case("percentiles", "describe_with_percentiles(describe_options(), [0.1, 0.9, 0.125])", percentiles=[0.1, 0.9, 0.125])
describe_case("include_bool", 'describe_with_include(describe_options(), ["bool"])', include=["boolean"])
describe_case("include_number", 'describe_with_include(describe_options(), ["number"])', include=["number"])
describe_case("include_text_category", 'describe_with_include(describe_options(), ["text", "category"])', include=["str", "category"])
describe_case("exclude_number", 'describe_with_exclude(describe_options(), ["number"])', exclude=["number"])
describe_case("include_datetime", 'describe_with_include(describe_options(), ["datetime"])', include=["datetime"])
CASES.append(("describe_errors", 'describe_code(frame_describe_with(%s, describe_with_exclude(describe_with_include(describe_options(), ["all"]), ["number"]))) == "E_FRAME_VALUE" and describe_code(frame_describe_with(unwrap(frame_new([column_text("t", ["a"])])), describe_options())) == "E_FRAME_VALUE"' % GF))
one = pd.Series(S, dtype="str").describe()
CASES.append(("column_describe", 'loose_cells(gcol(unwrap(column_describe(column_text_opt("s", [%s]))), "s"), %s)' % (", ".join("None" if v is None else 'Some("%s")' % v for v in S), lit(one))))

# ---- reductions over a frame
NUM = pd.DataFrame({"a": [1.0, 2.0, None, 4.0], "b": [10, 20, 30, 40], "c": [0.5, None, None, 2.0]})
GNUM = 'unwrap(frame_new([column_f64_opt("a", [Some(1.0), Some(2.0), None, Some(4.0)]), column_i64("b", [10, 20, 30, 40]), column_f64_opt("c", [Some(0.5), None, None, Some(2.0)]), column_text("t", ["p", "q", "r", "s"])]))'
for func in ["sum", "prod", "mean", "median", "min", "max", "std", "var", "sem", "skew", "kurt", "count", "nunique"]:
    for skipna in (True, False):
        if func in ("count", "nunique") and not skipna:
            continue
        kwargs = {} if func in ("count", "nunique") else dict(skipna=skipna)
        res = getattr(NUM, func)(**kwargs)
        opt = "reduce_with_skipna(reduce_options(), %s)" % ("true" if skipna else "false")
        CASES.append(("reduce_%s_%s" % (func, "skip" if skipna else "keep"), 'close_cells(gcol(unwrap(frame_reduce(%s, "%s", %s)), "value"), %s)' % (GNUM, func, opt, lit(list(res)))))
CASES.append(("reduce_min_count", 'close_cells(gcol(unwrap(frame_reduce(%s, "sum", reduce_with_min_count(reduce_options(), 3))), "value"), %s)' % (GNUM, lit(list(NUM.sum(min_count=3))))))
CASES.append(("reduce_names", 'cells(gcol(unwrap(frame_reduce(%s, "sum", reduce_options())), "column")) == ["a", "b", "c"]' % GNUM))
BOOLS = pd.DataFrame({"x": [True, False, None], "y": [True, True, True]})
GBOOL = 'unwrap(frame_new([column_bool_opt("x", [Some(true), Some(false), None]), column_bool("y", [true, true, true])]))'
for func in ("any", "all"):
    for skipna in (True, False):
        res = getattr(BOOLS.astype("boolean"), func)(skipna=skipna)
        CASES.append(("reduce_%s_%s" % (func, "skip" if skipna else "keep"), 'cells(gcol(unwrap(frame_reduce(%s, "%s", reduce_with_skipna(reduce_options(), %s))), "value")) == %s' % (GBOOL, func, "true" if skipna else "false", lit(list(res)))))
CASES.append(("reduce_error", 'frame_code(frame_reduce(%s, "wavelet", reduce_options())) == "E_FRAME_VALUE"' % GNUM))
CASES.append(("count", 'cells(gcol(unwrap(frame_count(%s)), "count")) == %s' % (GNUM, lit(list(NUM.assign(t=["p", "q", "r", "s"]).count())))))

# ---- row-wise
for func in ["sum", "prod", "mean", "median", "min", "max", "std", "var", "sem", "skew", "kurt", "count", "nunique"]:
    for skipna in (True, False):
        if func in ("count", "nunique") and not skipna:
            continue
        kwargs = {} if func in ("count", "nunique") else dict(skipna=skipna)
        if func == "nunique":
            res = NUM.nunique(axis=1)
        else:
            res = getattr(NUM, func)(axis=1, **kwargs)
        opt = "reduce_with_skipna(reduce_options(), %s)" % ("true" if skipna else "false")
        CASES.append(("row_%s_%s" % (func, "skip" if skipna else "keep"), 'close_cells(unwrap(frame_row_reduce(%s, [], "%s", %s)), %s)' % (GNUM, func, opt, lit(list(res)))))
CASES.append(("row_sum_min_count", 'close_cells(unwrap(frame_row_reduce(%s, [], "sum", reduce_with_min_count(reduce_options(), 2))), %s)' % (GNUM, lit(list(NUM.sum(axis=1, min_count=2))))))
CASES.append(("row_idxmax", 'cells(unwrap(frame_row_reduce(%s, [], "idxmax", reduce_options()))) == %s' % (GNUM, lit(list(NUM.idxmax(axis=1))))))
CASES.append(("row_idxmin", 'cells(unwrap(frame_row_reduce(%s, [], "idxmin", reduce_options()))) == %s' % (GNUM, lit(list(NUM.idxmin(axis=1))))))
for func in ("any", "all"):
    res = getattr(BOOLS.astype("boolean"), func)(axis=1)
    CASES.append(("row_%s" % func, 'cells(unwrap(frame_row_reduce(%s, [], "%s", reduce_options()))) == %s' % (GBOOL, func, lit(list(res)))))
CASES.append(("row_names_subset", 'close_cells(unwrap(frame_row_reduce(%s, ["a", "b"], "sum", reduce_options())), %s)' % (GNUM, lit(list(NUM[["a", "b"]].sum(axis=1))))))

# ---- info, size, memory
NAMES = {"float64": "f64", "int64": "i64", "datetime64[us]": "timestamp", "str": "text", "bool": "bool", "category": "category"}


def info_text(df, **kwargs):
    """pandas' info text with Guion's kind names, the dtype column laid out again at the new width."""
    buf = io.StringIO()
    df.info(buf=buf, memory_usage=False, **kwargs)
    lines = buf.getvalue().replace("<class 'pandas.DataFrame'>", "<class 'frames.Frame'>").split("\n")
    out = []
    start = None
    for line in lines:
        if start is None and line.rstrip().endswith("Dtype") and "Column" in line:
            start = line.index("Dtype")
            out.append(line)
            continue
        out.append(line)
    if start is not None:
        first = lines.index(next(l for l in lines if l.rstrip().endswith("Dtype") and "Column" in l))
        rows = lines[first + 2:]
        body = []
        for line in rows:
            if line.startswith("dtypes:"):
                break
            body.append(line)
        names = [NAMES[l[start:].strip()] for l in body]
        width = max([len("Dtype")] + [len(n) for n in names])
        rebuilt = lines[:first]
        rebuilt.append(lines[first][:start] + "Dtype".ljust(width))
        rebuilt.append(lines[first + 1][:start] + "-----".ljust(width))
        for line, name in zip(body, names):
            rebuilt.append(line[:start] + name.ljust(width))
        tail = lines[first + 2 + len(body):]
        tail = [("dtypes: " + ", ".join(sorted(f"{NAMES[p.split('(')[0]]}({p.split('(')[1]}" for p in t[len("dtypes: "):].split(", ")))) if t.startswith("dtypes:") else t for t in tail]
        lines = rebuilt + tail
    return "\n".join(lines)


INFO = pd.DataFrame({"n": [1.0, 2.0, 3.0, None], "long_name_col": [1, 2, 3, 4], "s": pd.array(["a", "b", "a", None], dtype="str"), "b": [True, False, True, True]})
GINFO = 'unwrap(frame_new([column_f64_opt("n", [Some(1.0), Some(2.0), Some(3.0), None]), column_i64("long_name_col", [1, 2, 3, 4]), column_text_opt("s", [Some("a"), Some("b"), Some("a"), None]), column_bool("b", [true, false, true, true])]))'
CASES.append(("info", 'info_body(frame_info(%s)) == %s' % (GINFO, g(info_text(INFO).replace("\n", "\\n").replace('"', '\\"')))))
CASES.append(("info_no_counts", 'info_body(frame_info_with(%s, false)) == %s' % (GINFO, g(info_text(INFO, show_counts=False).replace("\n", "\\n").replace('"', '\\"')))))
WIDE = pd.DataFrame({"c%d" % i: [1, 2] for i in range(12)})
GWIDE = 'unwrap(frame_new([%s]))' % ", ".join('column_i64("c%d", [1, 2])' % i for i in range(12))
CASES.append(("info_wide", 'info_body(frame_info(%s)) == %s' % (GWIDE, g(info_text(WIDE).replace("\n", "\\n")))))
CASES.append(("info_indexed", 'info_body(frame_info(unwrap(frame_with_index(unwrap(frame_new([column_text("k", ["x", "y", "z"]), column_i64("v", [1, 2, 3])])), ["k"])))) == %s' % g(info_text(pd.DataFrame({"v": [1, 2, 3]}, index=pd.Index(["x", "y", "z"], name="k"))).replace("\n", "\\n").replace(" 0   v", " 0   k").replace("dtypes: i64(1)", "dtypes: i64(1), text(1)") if False else "x")) if False else ("info_range_empty", 'info_body(frame_info(frame_empty())) == %s' % g(info_text(pd.DataFrame()).replace("\n", "\\n").replace("Empty DataFrame", "Empty Frame"))))
CASES.append(("size_empty", 'frame_size(%s) == %d and not frame_is_empty(%s) and frame_is_empty(frame_empty())' % (GINFO, INFO.size, GINFO)))
CASES.append(("memory", 'cells(gcol(unwrap(frame_memory_usage(unwrap(frame_new([column_i64("a", [1, 2, 3]), column_f64("b", [1.0, 2.0, 3.0]), column_bool("c", [true, false, true])])))), "bytes")) == ["24", "24", "3"]'))
CASES.append(("memory_text", 'column_memory_bytes(column_text("t", ["ab", "ab", "cde"])) == 3 * 8 + 5 and column_memory_bytes(column_text("t", ["é"])) == 8 + 2'))

HELPERS = '''fn describe_code(result: Result[Frame, StdError]) -> Text:
    match result:
        Ok(done):
            return "ok"
        Err(problem):
            return problem.code

fn loose_cell(shown: Text, expected: Text) -> Bool:
    var cell = shown
    if len(cell) >= 2 and text_starts_with(cell, "\\"") and text_ends_with(cell, "\\""):
        set cell = text_slice(cell, 1, len(cell) - 1)
    if cell == expected:
        return true
    match text_parse_decimal(cell):
        Ok(a):
            match text_parse_decimal(expected):
                Ok(b):
                    var scale = 1.0
                    if b > 1.0 or b < -1.0:
                        set scale = b
                        if scale < 0.0:
                            set scale = -scale
                    var gap = a - b
                    if gap < 0.0:
                        set gap = -gap
                    return gap <= 1.0e-9 * scale
                Err(problem):
                    return false
        Err(problem):
            return false

fn loose_cells(column: Column, expected: List[Text]) -> Bool:
    if column_len(column) != len(expected):
        return false
    var row = 0
    while row < len(expected):
        if not loose_cell(column_cell_text(column, row), expected[row]):
            return false
        set row = row + 1
    return true

fn info_body(text: Text) -> Text:
    var lines = text_split(text, "\\n")
    var kept: List[Text] = []
    var had_memory = false
    for line in lines:
        if text_starts_with(line, "memory usage:"):
            set had_memory = true
        else:
            set kept = list_push(kept, line)
    if had_memory:
        set kept = list_slice(kept, 0, len(kept) - 1)
    return text_join(kept, "\\n")

'''
if __name__ == "__main__":
    print(HELPERS)
    for name, expr in CASES:
        print("fn test_describe_pandas_%s() -> Unit:\n    %s\n" % (name, expr if "\n" in expr else "assert(%s)" % expr))

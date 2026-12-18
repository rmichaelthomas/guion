"""Prints Guion tests for `frame_arith.gu` against pandas 3.1.1. Run:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_frame_arith.py > /tmp/frame_arith_tests.gu
"""

import numpy as np
import pandas as pd

CASES = []


def q(v):
    return '"' + str(v).replace('"', '\\"') + '"'


def cell(v):
    if v is None or v is pd.NA or (isinstance(v, float) and v != v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return "true" if v else "false"
    return str(v)


def specs(df, index=None):
    """The frame with its index as the first column(s), as a Guion list of [name, mode, cells...]."""
    out = []
    flat = df.reset_index() if index else df
    for name in flat.columns:
        numeric = pd.api.types.is_numeric_dtype(flat[name]) and not pd.api.types.is_bool_dtype(flat[name])
        out.append("[" + ", ".join([q(name), q("n" if numeric else "t")] + [q(cell(v)) for v in flat[name]]) + "]")
    return "[" + ", ".join(out) + "]"


def i64_col(name, values):
    return 'column_i64_opt(%s, [%s])' % (q(name), ", ".join("None" if v is None else "Some(%d)" % v for v in values))


def f64_col(name, values):
    return 'column_f64_opt(%s, [%s])' % (q(name), ", ".join("None" if v is None else "Some(%r)" % v for v in values))


def text_col(name, values):
    return 'column_text(%s, [%s])' % (q(name), ", ".join(q(v) for v in values))


def frame_expr(columns, index=None):
    expr = "unwrap(frame_new([%s]))" % ", ".join(columns)
    if index:
        expr = "unwrap(frame_with_index(%s, [%s]))" % (expr, ", ".join(q(i) for i in index))
    return expr


# Fixtures
A = pd.DataFrame({"x": [1.0, 2.0, None, 4.0], "y": [10, 20, 30, 40]}, index=pd.Index([0, 1, 2, 3], name="k"))
B = pd.DataFrame({"x": [0.5, 1.5, 2.5], "z": [7, 8, 9]}, index=pd.Index([2, 3, 4], name="k"))
GA = frame_expr([i64_col("k", [0, 1, 2, 3]), f64_col("x", [1.0, 2.0, None, 4.0]), i64_col("y", [10, 20, 30, 40])], ["k"])
GB = frame_expr([i64_col("k", [2, 3, 4]), f64_col("x", [0.5, 1.5, 2.5]), i64_col("z", [7, 8, 9])], ["k"])
for op, py in [("+", "add"), ("-", "sub"), ("*", "mul"), ("/", "truediv")]:
    CASES.append(("different_index_%s" % py, "frame_is(unwrap(frame_binary(%s, %s, %s)), %s)" % (GA, q(op), GB, specs(getattr(A.reset_index(drop=False).set_index("k"), py)(B), ["k"]))))
CASES.append(("fill_add", "frame_is(unwrap(frame_binary_fill(%s, %s, %s, scalar_f64(100.0))), %s)" % (GA, q("+"), GB, specs(A.add(B, fill_value=100.0), ["k"]))))
CASES.append(("fill_mul", "frame_is(unwrap(frame_binary_fill(%s, %s, %s, scalar_f64(2.0))), %s)" % (GA, q("*"), GB, specs(A.mul(B, fill_value=2.0), ["k"]))))

# same index and columns
P = pd.DataFrame({"a": [1, 2, 3], "b": [4.0, 5.0, 6.0]})
Q = pd.DataFrame({"a": [10, 20, 30], "b": [0.5, 0.25, 2.0]})
GP = frame_expr([i64_col("a", [1, 2, 3]), f64_col("b", [4.0, 5.0, 6.0])])
GQ = frame_expr([i64_col("a", [10, 20, 30]), f64_col("b", [0.5, 0.25, 2.0])])
for op, py in [("+", "add"), ("-", "sub"), ("*", "mul"), ("/", "truediv"), ("//", "floordiv"), ("%", "mod"), ("**", "pow")]:
    CASES.append(("same_%s" % py, "frame_is(unwrap(frame_binary(%s, %s, %s)), %s)" % (GP, q(op), GQ, specs(getattr(P, py)(Q)))))

# positional alignment with different lengths and different columns
R = pd.DataFrame({"a": [1, 2, 3, 4], "c": [1.0, 2.0, 3.0, 4.0]})
S = pd.DataFrame({"a": [5, 6], "b": [7.0, 8.0]})
GR = frame_expr([i64_col("a", [1, 2, 3, 4]), f64_col("c", [1.0, 2.0, 3.0, 4.0])])
GS = frame_expr([i64_col("a", [5, 6]), f64_col("b", [7.0, 8.0])])
CASES.append(("positional_longer", "frame_is(unwrap(frame_binary(%s, %s, %s)), %s)" % (GR, q("+"), GS, specs(R + S))))

# text index
T1 = pd.DataFrame({"v": [1.0, 2.0, 3.0]}, index=pd.Index(["b", "a", "c"], name="id"))
T2 = pd.DataFrame({"v": [10.0, 20.0, 30.0]}, index=pd.Index(["c", "d", "a"], name="id"))
G1 = frame_expr([text_col("id", ["b", "a", "c"]), f64_col("v", [1.0, 2.0, 3.0])], ["id"])
G2 = frame_expr([text_col("id", ["c", "d", "a"]), f64_col("v", [10.0, 20.0, 30.0])], ["id"])
CASES.append(("text_index", "frame_is(unwrap(frame_binary(%s, %s, %s)), %s)" % (G1, q("+"), G2, specs(T1 + T2, ["id"]))))

# scalars
for op, py, val in [("*", "mul", 2), ("-", "sub", 1.5), ("**", "pow", 2), ("//", "floordiv", 2), ("+", "add", 10)]:
    sc = "scalar_i64(%d)" % val if isinstance(val, int) else "scalar_f64(%r)" % val
    CASES.append(("scalar_%s_%s" % (py, str(val).replace(".", "_")), "frame_is(unwrap(frame_binary_scalar(%s, %s, %s, [])), %s)" % (GP, q(op), sc, specs(getattr(P, py)(val)))))
CASES.append(("scalar_named", "frame_is(unwrap(frame_binary_scalar(%s, %s, scalar_i64(3), [%s])), %s)" % (GP, q("*"), q("a"), specs(P.assign(a=P["a"] * 3)))))

# row (Series over columns) and column
row = pd.Series({"a": 1.0, "b": 2.0, "zz": 5.0})
CASES.append(("row_sub", 'frame_is(unwrap(frame_binary_row(%s, %s, farith_row())), %s)' % (GP, q("-"), specs(P - row))))
col = pd.Series([1.0, 2.0, 3.0], name="s")
CASES.append(("column_sub", "frame_is(unwrap(frame_binary_column(%s, %s, %s)), %s)" % (GP, q("-"), f64_col("s", [1.0, 2.0, 3.0]), specs(P.sub(col, axis=0)))))
CASES.append(("column_mul", "frame_is(unwrap(frame_binary_column(%s, %s, %s)), %s)" % (GP, q("*"), f64_col("s", [1.0, 2.0, 3.0]), specs(P.mul(col, axis=0)))))

# comparisons
for op, py in [(">", "gt"), ("<=", "le"), ("==", "eq"), ("!=", "ne")]:
    CASES.append(("compare_%s" % py, "frame_is(unwrap(frame_compare(%s, %s, scalar_f64(2.0))), %s)" % (GP, q(op), specs(getattr(P, py)(2.0)))))

# abs, round, clip
N = pd.DataFrame({"a": [-1.5, 2.25, -3.75], "b": [-1, 2, -3]})
GN = frame_expr([f64_col("a", [-1.5, 2.25, -3.75]), i64_col("b", [-1, 2, -3])])
CASES.append(("abs", "frame_is(unwrap(frame_abs(%s, [])), %s)" % (GN, specs(N.abs()))))
CASES.append(("round_dict", 'frame_is(unwrap(frame_round(%s, farith_round())), %s)' % (GN, specs(N.round({"a": 1})))))
CASES.append(("round_all", "frame_is(unwrap(frame_round_all(%s, 1)), %s)" % (GN, specs(N.round(1)))))
CASES.append(("clip", "frame_is(unwrap(frame_clip(%s, Some(-2.0), Some(2.0), [])), %s)" % (GN, specs(N.clip(-2.0, 2.0)))))

# dot
M1 = pd.DataFrame({"a": [1.0, 2.0, 3.0], "b": [4.0, 5.0, 6.0]})
M2 = pd.DataFrame({"p": [1.0, 0.5], "q": [0.0, 2.0]}, index=["a", "b"])
G_M1 = frame_expr([f64_col("a", [1.0, 2.0, 3.0]), f64_col("b", [4.0, 5.0, 6.0])])
G_M2 = frame_expr([text_col("i", ["b", "a"]), f64_col("p", [0.5, 1.0]), f64_col("q", [2.0, 0.0])], ["i"])
CASES.append(("dot_labels", "frame_is(unwrap(frame_dot(%s, %s)), %s)" % (G_M1, G_M2, specs(M1.dot(M2)))))
G_M3 = frame_expr([f64_col("p", [1.0, 0.5]), f64_col("q", [0.0, 2.0])])
CASES.append(("dot_positional", "frame_is(unwrap(frame_dot(%s, %s)), %s)" % (G_M1, G_M3, specs(pd.DataFrame(M1.values @ M3.values, columns=["p", "q"]) if False else pd.DataFrame(M1.values @ M2.values, columns=["p", "q"])))))
CASES.append(("series_dot", "unwrap(column_dot(%s, %s)) == %r" % (f64_col("a", [1.0, 2.0, 3.0]), f64_col("b", [4.0, 5.0, 6.0]), float(M1["a"].dot(M1["b"])))))
CASES.append(("dot_errors", 'frame_error_code(frame_dot(%s, %s)) == "E_FRAME_SHAPE"' % (G_M1, frame_expr([f64_col("p", [1.0])]))))

if __name__ == "__main__":
    print('''fn farith_row() -> Map[Text, Scalar]:
    var row: Map[Text, Scalar] = {}
    set row = map_set(row, "a", scalar_f64(1.0))
    set row = map_set(row, "b", scalar_f64(2.0))
    set row = map_set(row, "zz", scalar_f64(5.0))
    return row

fn farith_round() -> Map[Text, Int]:
    var places: Map[Text, Int] = {}
    set places = map_set(places, "a", 1)
    return places

fn frame_error_code(result: Result[Frame, StdError]) -> Text:
    match result:
        Ok(done):
            return "ok"
        Err(problem):
            return problem.code

fn frame_is(frame: Frame, specs: List[List[Text]]) -> Bool:
    if frame_width(frame) != len(specs):
        return false
    for spec in specs:
        match frame_column(frame, spec[0]):
            Ok(column):
                let expected = list_slice(spec, 2, len(spec))
                if spec[1] == "n":
                    if not close_cells(column, expected):
                        return false
                else:
                    if cells(column) != expected:
                        return false
            Err(problem):
                return false
    return true
''')
    for name, expr in CASES:
        print("fn test_farith_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))

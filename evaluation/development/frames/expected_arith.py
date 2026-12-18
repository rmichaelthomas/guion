"""Prints the Guion test functions (for packages/frames/tests.gu) that check the element-wise
arithmetic, comparison and math of `arith.gu` against pandas 3.1.1. Run with the dev-only requirements:

    .venv/bin/python3 expected_arith.py > /tmp/arith_tests.gu

Each case pairs a Guion expression that builds a column with the pandas Series it must equal; the
script writes `assert(cells(...) == [...])` lines (floats compared to 1e-12 where numpy's libm may differ
in the last digit).
"""

import math
import numpy as np
import pandas as pd

CASES = []


def shown(value):
    if value is None or value is pd.NA or value is pd.NaT or (isinstance(value, float) and value != value):
        return "NA"
    if isinstance(value, (bool, np.bool_)):
        return "true" if value else "false"
    if isinstance(value, (int, np.integer)):
        return str(int(value))
    if isinstance(value, np.float32):
        return repr(float(str(value)))
    if isinstance(value, (float, np.floating)):
        return repr(float(value))
    if isinstance(value, pd.Timedelta):
        return str(value)
    return str(value)


def lit(values):
    return "[" + ", ".join('"' + shown(v) + '"' for v in values) + "]"


def case(name, expr, series, close=False, kind=None):
    values = list(series.array) if hasattr(series, "array") else list(series)
    if not expr.startswith("unwrap(") and not expr.startswith("cells_of_mask("):
        expr = "unwrap(" + expr + ")"
    CASES.append((name, expr, values, close, kind))


def gi(values):
    return "[" + ", ".join(str(v) for v in values) + "]"


def i64(name, values):
    return 'column_i64("%s", %s)' % (name, gi(values))


def f64(name, values):
    return 'column_f64("%s", [%s])' % (name, ", ".join(repr(float(v)) for v in values))


def narrow(name, kind, values):
    return 'unwrap(column_narrow("%s", "%s", %s))' % (name, kind, gi(values))


def f64o(name, values):
    parts = ["None" if v is None else "Some(%r)" % float(v) for v in values]
    return 'column_f64_opt("%s", [%s])' % (name, ", ".join(parts))


def i64o(name, values):
    parts = ["None" if v is None else "Some(%d)" % v for v in values]
    return 'column_i64_opt("%s", [%s])' % (name, ", ".join(parts))


A = [7, -7, 7, -7]
B = [2, 2, -2, -2]
sa, sb = pd.Series(A), pd.Series(B)
case("int_floordiv", "column_floordiv(%s, %s)" % (i64("a", A), i64("b", B)), sa // sb)
case("int_mod", "column_mod(%s, %s)" % (i64("a", A), i64("b", B)), sa % sb)
case("int_pow", "column_pow(%s, %s)" % (i64("a", [2, 3, -2]), i64("b", [3, 2, 3])), pd.Series([2, 3, -2]) ** pd.Series([3, 2, 3]))
FA = [7.5, -7.5, 7.5, -7.5]
FB = [2.0, 2.0, -2.0, -2.0]
case("float_floordiv", "column_floordiv(%s, %s)" % (f64("a", FA), f64("b", FB)), pd.Series(FA) // pd.Series(FB))
case("float_mod", "column_mod(%s, %s)" % (f64("a", FA), f64("b", FB)), pd.Series(FA) % pd.Series(FB))
case("float_pow", "column_pow(%s, %s)" % (f64("a", [2.0, 9.0, 2.5]), f64("b", [3.0, 0.5, 2.0])), pd.Series([2.0, 9.0, 2.5]) ** pd.Series([3.0, 0.5, 2.0]), close=True)
# narrow kinds and promotion
n8 = np.array([1, 2, 100], dtype="int8")
case("i8_plus_i8", "column_add(%s, %s)" % (narrow("a", "i8", [1, 2, 100]), narrow("b", "i8", [3, 4, 20])), pd.Series(n8) + pd.Series(np.array([3, 4, 20], dtype="int8")))
case("i8_div_i8", "column_div(%s, %s)" % (narrow("a", "i8", [1, 2, 100]), narrow("b", "i8", [3, 4, 20])), pd.Series(n8) / pd.Series(np.array([3, 4, 20], dtype="int8")))
case("i16_times_i8", "column_mul(%s, %s)" % (narrow("a", "i16", [300, -2]), narrow("b", "i8", [3, 4])), pd.Series(np.array([300, -2], dtype="int16")) * pd.Series(np.array([3, 4], dtype="int8")))
case("u8_plus_i8", "column_add(%s, %s)" % (narrow("a", "u8", [200, 1]), narrow("b", "i8", [100, -2])), pd.Series(np.array([200, 1], dtype="uint8")) + pd.Series(np.array([100, -2], dtype="int8")))
case("i8_floordiv", "column_floordiv(%s, %s)" % (narrow("a", "i8", [7, -7]), narrow("b", "i8", [2, 2])), pd.Series(np.array([7, -7], dtype="int8")) // pd.Series(np.array([2, 2], dtype="int8")))
case("f32_plus_f32", "column_add(column_f32(\"a\", [0.1, 2.5]), column_f32(\"b\", [0.2, 1.25]))", pd.Series(np.array([0.1, 2.5], dtype="float32")) + pd.Series(np.array([0.2, 1.25], dtype="float32")))
case("f32_times_i64", "column_mul(column_f32(\"a\", [0.5, 2.5]), %s)" % i64("b", [3, 4]), pd.Series(np.array([0.5, 2.5], dtype="float32")) * pd.Series([3, 4]))
case("i8_scalar", "column_add_i64(%s, 5)" % narrow("a", "i8", [1, 120]).replace("120", "100"), pd.Series(np.array([1, 100], dtype="int8")) + 5)
# missing values and fill_value
X = [1, None, 3, None]
Y = [10, 20, None, None]
tx, ty = pd.Series(X, dtype="Int64"), pd.Series(Y, dtype="Int64")
case("add_missing", "column_add(%s, %s)" % (i64o("a", X), i64o("b", Y)), tx + ty)
case("add_fill", "column_binary_fill(%s, \"+\", %s, scalar_i64(0))" % (i64o("a", X), i64o("b", Y)), tx.add(ty, fill_value=0))
case("sub_fill", "column_binary_fill(%s, \"-\", %s, scalar_i64(100))" % (i64o("a", X), i64o("b", Y)), tx.sub(ty, fill_value=100))
case("floordiv_missing", "column_floordiv(%s, %s)" % (i64o("a", [7, None, 9]), i64o("b", [2, 3, None])), pd.Series([7, None, 9], dtype="Int64") // pd.Series([2, 3, None], dtype="Int64"))
# reversed scalars
R = [1, 2, 4, -3]
sr = pd.Series(R)
case("rsub", "column_rsub_i64(%s, 10)" % i64("a", R), 10 - sr)
case("rdiv", "column_rdiv_i64(%s, 10)" % i64("a", R), 10 / sr)
case("rfloordiv", "column_rfloordiv_i64(%s, 10)" % i64("a", R), 10 // sr)
case("rmod", "column_rmod_i64(%s, 10)" % i64("a", R), 10 % sr)
case("rpow_f", "column_rpow_f64(%s, 2.0)" % i64("a", [1, 2, 3]), 2.0 ** pd.Series([1, 2, 3]), close=True)
case("floordiv_scalar", "column_floordiv_i64(%s, -2)" % i64("a", R), sr // -2)
case("mod_scalar_f", "column_mod_f64(%s, 2.5)" % f64("a", [7.0, -7.0, 0.5]), pd.Series([7.0, -7.0, 0.5]) % 2.5)
# element-wise math
V = [0.5, 1.5, 2.5, -0.5, 2.675, 1234.5678, -2.5]
sv = pd.Series(V)
case("round0", "unwrap(column_round(%s, 0))" % f64("a", V), sv.round(0))
case("round2", "unwrap(column_round(%s, 2))" % f64("a", V), sv.round(2))
case("round_neg2", "unwrap(column_round(%s, -2))" % f64("a", V), sv.round(-2))
case("round_int_neg1", "unwrap(column_round(%s, -1))" % i64("a", [15, 25, -15, 14, 35]), pd.Series([15, 25, -15, 14, 35]).round(-1))
case("abs_int", "unwrap(column_abs(%s))" % i64("a", [-3, 3, 0]), pd.Series([-3, 3, 0]).abs())
case("clip_f", "unwrap(column_clip(%s, Some(0.0), Some(3.0)))" % f64("a", [-1.0, 1.5, 9.0]), pd.Series([-1.0, 1.5, 9.0]).clip(0.0, 3.0))
case("clip_int", "unwrap(column_clip(%s, Some(2.0), None))" % i64("a", [1, 5, 3]), pd.Series([1, 5, 3]).clip(lower=2))
M = [0.0, 0.25, 1.0, 2.0, 10.0]
sm = pd.Series(M)
for fname, fn in [("sqrt", np.sqrt), ("exp", np.exp), ("log1p", np.log1p), ("expm1", np.expm1), ("sin", np.sin), ("cos", np.cos), ("tan", np.tan), ("atan", np.arctan), ("sinh", np.sinh), ("cosh", np.cosh), ("tanh", np.tanh), ("floor", np.floor), ("ceil", np.ceil), ("trunc", np.trunc), ("sign", np.sign)]:
    case("math_" + fname, 'unwrap(column_math(%s, "%s"))' % (f64("a", M), fname), pd.Series(fn(sm.values)), close=True)
P = [0.25, 1.0, 2.0, 10.0, 1000.0]
for fname, fn in [("log", np.log), ("log10", np.log10), ("log2", np.log2)]:
    case("math_" + fname, 'unwrap(column_math(%s, "%s"))' % (f64("a", P), fname), pd.Series(fn(np.array(P))), close=True)
case("math_sign_int", 'unwrap(column_math(%s, "sign"))' % i64("a", [-4, 0, 9]), pd.Series(np.sign(np.array([-4, 0, 9]))))
# comparisons
L = [1, 2, 3, 4]
Rr = [1.0, 3.0, 2.5, 4.0]
for op, sym in [("lt", "<"), ("le", "<="), ("gt", ">"), ("ge", ">="), ("eq", "=="), ("ne", "!=")]:
    case("cmp_int_float_" + op, 'cells_of_mask(unwrap(column_compare_columns(%s, "%s", %s)))' % (i64("a", L), sym, f64("b", Rr)), getattr(pd.Series(L), op)(pd.Series(Rr)))
T1 = ["apple", "banana", "cherry", "date"]
T2 = ["apple", "apple", "zebra", "Date"]
for op, sym in [("lt", "<"), ("ge", ">="), ("eq", "==")]:
    case("cmp_text_" + op, 'cells_of_mask(unwrap(column_compare_columns(column_text("a", %s), "%s", column_text("b", %s))))' % (str(T1).replace("'", '"'), sym, str(T2).replace("'", '"')), getattr(pd.Series(T1), op)(pd.Series(T2)))
case("cmp_nullable", 'unwrap(column_compare_columns_column(%s, ">", %s))' % (i64o("a", [1, None, 5]), i64o("b", [0, 2, None])), pd.Series([1, None, 5], dtype="Int64") > pd.Series([0, 2, None], dtype="Int64"))
case("cmp_text_scalar", 'cells_of_mask(unwrap(column_compare_text(column_text("a", ["a", "m", "z"]), "<", "m")))', pd.Series(["a", "m", "z"]) < "m")

# temporal arithmetic
import decimal as _dec
import pyarrow as pa
import pyarrow.compute as pc

T1 = ["2024-03-01T10:20:30Z", "2024-03-02T00:00:00Z"]
T2 = ["2024-02-28T10:20:29Z", "2024-03-01T12:00:00Z"]


def ts(name, values):
    return 'unwrap(column_cast(column_text("%s", [%s]), "timestamp"))' % (name, ", ".join('"%s"' % v for v in values))


def dt(name, values):
    return 'unwrap(column_cast(column_text("%s", [%s]), "date"))' % (name, ", ".join('"%s"' % v for v in values))


def stamps(values):
    return pd.Series(pd.to_datetime([v.replace("T", " ").replace("Z", "") for v in values]))


MICROS = [86400000000, -3600000000]
case("ts_minus_ts", "column_sub(%s, %s)" % (ts("a", T1), ts("b", T2)), stamps(T1) - stamps(T2))
case("ts_plus_duration", "column_add(%s, column_duration(\"d\", %s))" % (ts("a", T1), gi(MICROS)), stamps(T1) + pd.Series(pd.to_timedelta(MICROS, unit="us")))
case("ts_minus_duration", "column_sub(%s, column_duration(\"d\", %s))" % (ts("a", T1), gi(MICROS)), stamps(T1) - pd.Series(pd.to_timedelta(MICROS, unit="us")))
D1 = pd.Series(pd.to_timedelta([7, -7, 1000000], unit="us"))
case("duration_times_int", "column_mul(column_duration(\"d\", [7, -7, 1000000]), %s)" % i64("n", [2, 3, 4]), D1 * pd.Series([2, 3, 4]))
case("duration_times_float", "column_mul(column_duration(\"d\", [7, -7, 1000000]), %s)" % f64("n", [1.5, 1.5, 0.25]), D1 * pd.Series([1.5, 1.5, 0.25]))
case("duration_div_int", "column_div(column_duration(\"d\", [7, -7, 1000000]), %s)" % i64("n", [2, 2, 3]), D1 / pd.Series([2, 2, 3]))
D2 = pd.Series(pd.to_timedelta([2, 2, 500000], unit="us"))
case("duration_div_duration", "column_div(column_duration(\"d\", [7, -7, 1000000]), column_duration(\"e\", [2, 2, 500000]))", D1 / D2)
case("duration_floordiv_duration", "column_floordiv(column_duration(\"d\", [7, -7, 1000000]), column_duration(\"e\", [2, 2, 500000]))", D1 // D2)
case("duration_minus_duration", "column_sub(column_duration(\"d\", [7, -7, 1000000]), column_duration(\"e\", [2, 2, 500000]))", D1 - D2)
DA = ["2024-03-01", "2020-02-29"]
DB = ["2024-02-01", "2020-03-01"]
case("date_minus_date", "column_sub(%s, %s)" % (dt("a", DA), dt("b", DB)), pd.Series(pd.to_datetime(DA)) - pd.Series(pd.to_datetime(DB)))

# decimal arithmetic: pyarrow's rules (pandas hands decimal arithmetic to pyarrow.compute)
def dec(name, values, p, s):
    return 'unwrap(column_decimal_unscaled("%s", [%s], %d, %d))' % (name, ", ".join(("None" if v is None else "Some(%d)" % int(v.scaleb(s))) for v in values), p, s)


DX = [_dec.Decimal("1.50"), _dec.Decimal("-2.25"), _dec.Decimal("1.00"), None]
DY = [_dec.Decimal("3.125"), _dec.Decimal("0.5"), _dec.Decimal("3.000"), _dec.Decimal("1.000")]
ax = pa.array(DX, pa.decimal128(10, 2))
ay = pa.array(DY, pa.decimal128(12, 3))
for fname, sym in [("add", "+"), ("subtract", "-"), ("multiply", "*"), ("divide", "/")]:
    result = getattr(pc, fname)(ax, ay)
    case("decimal_" + fname, 'column_binary(%s, "%s", %s)' % (dec("a", DX, 10, 2), sym, dec("b", DY, 12, 3)), result.to_pylist())
    CASES[-1] = CASES[-1][:3] + (False, str(result.type))
case("decimal_plus_int", 'column_binary(%s, "+", %s)' % (dec("a", DX, 10, 2), i64("n", [1, 2, 3, 4])), pc.add(ax, pa.array([1, 2, 3, 4], pa.int64())).to_pylist())
case("decimal_compare", 'column_compare_columns_column(%s, "<", %s)' % (dec("a", DX, 10, 2), dec("b", DY, 12, 3)), pc.less(ax, ay).to_pylist())

if __name__ == "__main__":
    out = []
    for name, expr, values, close, kind in CASES:
        if close:
            out.append("fn test_arith_pandas_%s() -> Unit:\n    assert(close_cells(%s, %s))\n" % (name, expr, lit(values)))
        elif expr.startswith("cells_of_mask("):
            out.append("fn test_arith_pandas_%s() -> Unit:\n    assert(%s == %s)\n" % (name, expr, lit(values)))
        else:
            out.append("fn test_arith_pandas_%s() -> Unit:\n    assert(cells(%s) == %s)\n" % (name, expr, lit(values)))
    print("\n".join(out))

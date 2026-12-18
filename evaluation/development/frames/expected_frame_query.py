"""Prints Guion tests for `query.gu` (frame_query, frame_eval, frame_eval_assign, frames_eval) against pandas 3.1.1."""

import numpy as np
import pandas as pd

from expected_frame_common import *

D = {
    "a": [1, 2, 3, 4, 5, None, 7, 8],
    "b": [0.5, 1.5, None, 3.5, 4.5, 5.5, 6.5, 7.5],
    "c": [10, 20, 30, 40, 50, 60, 70, 80],
    "s": ["apple", "banana", "cherry", None, "apricot", "blueberry", "avocado", "kiwi"],
    "f": [True, False, True, True, None, False, True, False],
}
DF, ddf = make(D)


def q(name, expr, local=None, vars_expr=None):
    kwargs = {"engine": "python"}
    if local:
        kwargs["local_dict"] = local
    expected = ddf.query(expr, **kwargs) if not local else ddf.query(expr, engine="python", local_dict=local)
    if vars_expr is None:
        gexpr = "unwrap(frame_query(%s, %s))" % (DF, g(expr))
    else:
        gexpr = "unwrap(frame_query_vars(%s, %s, %s))" % (DF, g(expr), vars_expr)
    case(name, gexpr, expected)


def ev(name, expr, local=None, vars_expr=None):
    s = ddf.eval(expr, engine="python", local_dict=local) if local else ddf.eval(expr, engine="python")
    if not isinstance(s, pd.Series):
        s = pd.Series([s] * len(ddf))
    expected = pd.DataFrame({"result": s.reset_index(drop=True)})
    if vars_expr is None:
        gexpr = "unwrap(frame_new([unwrap(frame_eval(%s, %s))]))" % (DF, g(expr))
    else:
        gexpr = "unwrap(frame_new([unwrap(frame_eval_vars(%s, %s, %s))]))" % (DF, g(expr), vars_expr)
    case(name, gexpr, expected)


# --------------------------------------------------------------- comparisons and logic
for i, expr in enumerate([
    "a > 2", "a >= 3", "a < 5", "a <= 4", "a == 3", "a != 3",
    "c > 25", "c == 40", "b > 3.0", "b < 4", "b >= 4.5", "b != 1.5",
    "a > 2 and c < 70", "a > 2 or c < 25", "a > 2 & c < 70", "a > 2 | c < 25",
    "not (a > 2)", "~(a > 2)", "not a > 2 or c == 20",
    "a > 1 and a < 6", "1 < a < 6", "1 <= a <= 5", "10 < c <= 50", "a > 1 and b > 1 and c > 10",
    "f", "~f", "f == True", "f != True", "f and a > 2", "f or c > 70", "a > 2 and f",
    "s == 'apple'", "s != 'apple' and s.notna()", 'd == "x"'.replace("d", "s"), "s > 'b'", "s <= 'blueberry'",
    "a + c > 30", "a * 2 > 8", "c / 10 > 4", "c // 3 > 20", "c % 7 == 0", "a ** 2 > 20", "-a < -3", "a - 1 > 3",
    "(a + 1) * 2 > 10", "c - a * 2 > 50", "2 * a + 1 > 7",
    "b * 2 > 5", "b + a > 5", "b / 2 < 2", "b ** 2 > 10",
    "True", "False", "a > 2 and True", "a > 100",
]):
    if expr in ("True", "False"):
        continue
    q("cmp_%03d" % i, expr)
# --------------------------------------------------------------- membership
q("in_list_ints", "a in [1, 3, 5]")
q("not_in_list_ints", "a not in [1, 3, 5]")
q("in_list_text", "s in ['apple', 'kiwi']")
q("not_in_list_text", "s not in ['apple', 'kiwi']")
q("in_with_and", "a in [1, 3, 5, 7] and c > 20")
q("in_float_list", "b in [0.5, 1.5]")
q("in_column", "a in c", None)
q("in_var_list", "a in @wanted", {"wanted": [2, 4, 8]}, 'query_vars_list(query_vars(), "wanted", [scalar_i64(2), scalar_i64(4), scalar_i64(8)])')
q("not_in_var_list", "s not in @words", {"words": ["kiwi", "apple"]}, 'query_vars_list(query_vars(), "words", [scalar_text("kiwi"), scalar_text("apple")])')
# --------------------------------------------------------------- variables
q("var_scalar_int", "a > @lo", {"lo": 3}, 'query_vars_scalar(query_vars(), "lo", scalar_i64(3))')
q("var_scalar_float", "b > @lo", {"lo": 3.0}, 'query_vars_scalar(query_vars(), "lo", scalar_f64(3.0))')
q("var_scalar_text", "s == @name", {"name": "kiwi"}, 'query_vars_scalar(query_vars(), "name", scalar_text("kiwi"))')
q("var_two", "a > @lo and c < @hi", {"lo": 2, "hi": 60}, 'query_vars_scalar(query_vars_scalar(query_vars(), "lo", scalar_i64(2)), "hi", scalar_i64(60))')
q("var_arithmetic", "c > @k * 10", {"k": 3}, 'query_vars_scalar(query_vars(), "k", scalar_i64(3))')
q("var_bool", "f == @flag", {"flag": False}, 'query_vars_scalar(query_vars(), "flag", scalar_bool(false))')
check("query_with_map", 'frame_rows(unwrap(frame_query_with(%s, "a > @lo", map_set(tf_scalar_map(), "lo", scalar_i64(4))))) == %d' % (DF, len(ddf.query("a > 4"))))
# --------------------------------------------------------------- str methods
q("str_contains", "s.str.contains('an')")
q("str_startswith", "s.str.startswith('a')")
q("str_endswith", "s.str.endswith('y')")
q("str_len", "s.str.len() > 5")
q("str_lower_eq", "s.str.upper() == 'KIWI'")
q("str_contains_and", "s.str.startswith('a') and c > 10")
q("str_not_contains", "not s.str.contains('an')")
# --------------------------------------------------------------- methods and functions
q("isna", "a.isna()")
q("notna", "a.notna()")
q("isna_or", "a.isna() or b.isna()")
q("isin_method", "a.isin([1, 2, 3])")
q("abs_function", "abs(a - 4) < 2")
q("abs_method", "(a - 4).abs() < 2")
q("sqrt_function", "sqrt(c) > 6")
q("exp_log", "log(c) > 3.5")
q("floor_ceil", "floor(b) == 3.0")
q("ceil", "ceil(b) == 4.0")
q("sin_cos", "sin(b) > 0.5")
q("log10", "log10(c) >= 1.7")
# --------------------------------------------------------------- backticks and index
D2 = {"first name": ["a", "b", "c"], "x y": [1, 2, 3], "z": [3.0, 2.0, 1.0]}
D2F, d2df = make(D2)
case("backtick_name", 'unwrap(frame_query(%s, "`x y` > 1"))' % D2F, d2df.query("`x y` > 1", engine="python"))
case("backtick_text", 'unwrap(frame_query(%s, "`first name` == \'b\'"))' % D2F, d2df.query("`first name` == 'b'", engine="python"))
case("backtick_arith", 'unwrap(frame_query(%s, "`x y` + z > 3.5"))' % D2F, d2df.query("`x y` + z > 3.5", engine="python"))
I2 = d2df.set_index("x y")
check("index_name", 'tf_column_is(tf_col(unwrap(frame_query(unwrap(frame_set_index(%s, ["x y"])), "index > 1")), "z"), %s)' % (D2F, lit(list(I2.query("index > 1", engine="python")["z"]))))
check("index_positions", 'tf_column_is(tf_col(unwrap(frame_query(%s, "index >= 1")), "z"), %s)' % (D2F, lit(list(d2df.query("index >= 1", engine="python")["z"]))))
# --------------------------------------------------------------- eval
for i, expr in enumerate(["a + c", "a * 2 + 1", "c / 4", "c // 3", "c % 7", "a ** 2", "-a", "b * 2", "a + b", "(a + c) * 2 - 1", "c - a - 1", "2 ** a", "c / 4 + a", "b / 2 + 1"]):
    ev("eval_arith_%02d" % i, expr)
for i, expr in enumerate(["a > 2", "a > 2 and c < 70", "not (a > 2)", "1 < a < 6", "s == 'kiwi' and s.notna()", "f and a > 2", "a in [1, 2]", "s.str.len()", "s.str.upper()", "a.isna()", "sqrt(c)", "abs(a - 4)", "log(c)", "10", "2.5", "a + 1 > b"]):
    ev("eval_misc_%02d" % i, expr)
ev("eval_var", "a * @k", {"k": 3}, 'query_vars_scalar(query_vars(), "k", scalar_i64(3))')
ev("eval_var_float", "a * @k", {"k": 1.5}, 'query_vars_scalar(query_vars(), "k", scalar_f64(1.5))')
# eval assign
case("assign_one", 'unwrap(frame_eval_assign(%s, ["d = a + c"]))' % DF, ddf.assign(d=ddf["a"] + ddf["c"]))
case("assign_two_lines_in_one_string", 'unwrap(frame_eval_assign(%s, ["d = a + c\\ne = d * 2"]))' % DF, ddf.assign(d=ddf["a"] + ddf["c"]).assign(e=lambda x: x["d"] * 2))
case("assign_list_of_strings", 'unwrap(frame_eval_assign(%s, ["d = a + c", "e = d * 2"]))' % DF, ddf.assign(d=ddf["a"] + ddf["c"]).assign(e=lambda x: x["d"] * 2))
case("assign_replaces", 'unwrap(frame_eval_assign(%s, ["c = c * 2"]))' % DF, ddf.assign(c=ddf["c"] * 2))
case("assign_bool", 'unwrap(frame_eval_assign(%s, ["big = c > 35"]))' % DF, ddf.assign(big=ddf["c"] > 35))
case("assign_blank_lines", 'unwrap(frame_eval_assign(%s, ["\\n d = a + 1 \\n\\n"]))' % DF, ddf.assign(d=ddf["a"] + 1))
check("assign_needs_name", 'tf_error_code(frame_eval_assign(%s, ["a + c"])) == "E_FRAME_EXPR"' % DF)
# --------------------------------------------------------------- frames_eval
A = {"x": [1, 2, 3], "y": [10.0, 20.0, 30.0]}
B = {"x": [4, 5, 6], "z": [0.5, 1.5, 2.5]}
AF, adf = make(A)
BF, bdf = make(B)
FR = "tf_frames(%s, %s)" % (AF, BF)
for i, (expr, py) in enumerate([("df1.x + df2.x", adf["x"] + bdf["x"]), ("df1.y * df2.z", adf["y"] * bdf["z"]), ("df1.x < df2.x", adf["x"] < bdf["x"]), ("df1.y / 10 + df2.z", adf["y"] / 10 + bdf["z"]), ("df1.x * 2", adf["x"] * 2)]):
    case("frames_eval_%d" % i, "unwrap(frame_new([unwrap(frames_eval(%s, %s))]))" % (FR, g(expr)), pd.DataFrame({"result": py.reset_index(drop=True)}))
check("frames_eval_rows_mismatch", 'tf_error_code_column(frames_eval(tf_frames(%s, %s), "df1.x + df2.x")) == "E_FRAME_SHAPE"' % (AF, 'unwrap(frame_new([column_i64("x", [1])]))'))
check("frames_eval_unknown_frame", 'tf_error_code_column(frames_eval(%s, "df9.x + 1")) == "E_FRAME_EXPR"' % FR)
check("frames_eval_unknown_column", 'tf_error_code_column(frames_eval(%s, "df1.nope + 1")) != "ok"' % FR)
# --------------------------------------------------------------- errors
for name, expr in [("syntax_unclosed_paren", "(a > 1"), ("syntax_trailing_op", "a >"), ("syntax_two_values", "a b"), ("syntax_bad_char", "a $ 1"), ("syntax_open_string", "s == 'x"), ("syntax_open_backtick", "`a > 1"), ("unknown_column", "zzz > 1"), ("unknown_var", "a > @nope"), ("not_boolean", "a + 1"), ("bool_op_on_numbers", "a and c"), ("text_vs_number", "s > 1"), ("empty", ""), ("unknown_method", "a.frobnicate()"), ("method_without_call", "s.str.len"), ("math_two_args", "sqrt(a, c)"), ("bad_number", "1.2.3 > a"), ("list_in_arith", "a + [1, 2]"), ("lone_at", "a > @")]:
    check("error_%s" % name, 'tf_error_code(frame_query(%s, %s)) == "E_FRAME_EXPR"' % (DF, g(expr)))
check("error_position_reported", 'tf_error_message(frame_query(%s, "a > $")) == "unexpected character `$` (at position 4)"' % DF)
check("error_position_unknown_name", 'tf_error_message(frame_query(%s, "a > 1 and zzz == 2")) == "`zzz` is not a column of the frame (at position 10)"' % DF)
check("error_position_unclosed", 'tf_error_message(frame_query(%s, "(a > 1")) == "expected `)` (at position 6)"' % DF)
check("error_eval_list", 'tf_error_code_column(frame_eval(%s, "[1, 2]")) == "E_FRAME_EXPR"' % DF)
# --------------------------------------------------------------- stays a frame operation
check("query_keeps_columns", 'frame_names(unwrap(frame_query(%s, "a > 2"))) == ["a", "b", "c", "s", "f"]' % DF)
check("query_empty_result", 'frame_rows(unwrap(frame_query(%s, "a > 100"))) == 0' % DF)
check("query_keeps_index", 'tf_column_is(tf_col(unwrap(frame_query(unwrap(frame_set_index(%s, ["c"])), "a > 6")), "c"), %s)' % (DF, lit(list(ddf.set_index("c").query("a > 6", engine="python").index))))
check("query_keeps_index_names", 'frame_index_names(unwrap(frame_query(unwrap(frame_set_index(%s, ["c"])), "a > 6"))) == ["c"]' % DF)

if __name__ == "__main__":
    emit("query")

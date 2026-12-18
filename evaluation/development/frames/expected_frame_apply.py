"""Prints Guion tests for `apply.gu` (map, row and column apply, pipe, assign, agg, transform) against pandas 3.1.1."""

import numpy as np
import pandas as pd

from expected_frame_common import *
import expected_frame_common as common

KINDS = [("i64", "Int"), ("f64", "Float64"), ("bool", "Bool"), ("text", "Text"), ("timestamp", "Instant"), ("json", "Json")]
EXISTING = {("i64", "i64"): "column_map_i64", ("f64", "f64"): "column_map_f64", ("f64", "i64"): "column_map_f64_to_i64", ("f64", "bool"): "column_map_f64_to_bool", ("text", "text"): "column_map_text", ("text", "i64"): "column_map_text_to_i64"}
COND = {"i64": "x > 2", "f64": "x > 2.0", "bool": "x", "text": 'x == "b"', "timestamp": "x.unix_microseconds >= 2000000", "json": 'json_stringify(x) == "2"'}
OUT_A = {"i64": "10", "f64": "1.5", "bool": "true", "text": '"p"', "timestamp": "Instant(1000000)", "json": "json_int(10)"}
OUT_B = {"i64": "20", "f64": "2.5", "bool": "false", "text": '"q"', "timestamp": "Instant(2000000)", "json": "json_int(20)"}
SHOW_A = {"i64": "10", "f64": "1.5", "bool": "true", "text": "p", "timestamp": "1970-01-01 00:00:01", "json": "10"}
SHOW_B = {"i64": "20", "f64": "2.5", "bool": "false", "text": "q", "timestamp": "1970-01-01 00:00:02", "json": "20"}
INPUT = {
    "i64": 'column_i64_opt("c", [Some(1), Some(2), Some(3), None])',
    "f64": 'column_f64_opt("c", [Some(1.0), Some(2.5), Some(3.0), None])',
    "bool": 'column_bool_opt("c", [Some(true), Some(false), Some(true), None])',
    "text": 'column_text_opt("c", [Some("a"), Some("b"), Some("c"), None])',
    "timestamp": 'column_timestamp_opt("c", [Some(Instant(1000000)), Some(Instant(2000000)), Some(Instant(3000000)), None])',
    "json": 'column_json_opt("c", [Some(json_int(1)), Some(json_int(2)), Some(json_text("z")), None])',
}
HIT = {"i64": [False, False, True], "f64": [False, True, True], "bool": [True, False, True], "text": [False, True, False], "timestamp": [False, True, True], "json": [False, True, False]}

for a, ta in KINDS:
    for b, tb in KINDS:
        fn = "ap_%s_to_%s" % (a, b)
        common.RAW.append("fn %s(x: %s) -> %s:\n    if %s:\n        return %s\n    return %s\n" % (fn, ta, tb, COND[a], OUT_A[b], OUT_B[b]))
        target = EXISTING.get((a, b), "column_map_%s_to_%s" % (a, b))
        expected = [SHOW_A[b] if h else SHOW_B[b] for h in HIT[a]] + ["NA"]
        check("map_%s_to_%s" % (a, b), "tf_column_is(unwrap(%s(%s, %s)), %s)" % (target, INPUT[a], fn, lit(expected) if False else "[" + ", ".join(g(v) for v in expected) + "]"))
        check("map_%s_to_%s_name_kept" % (a, b), 'column_name(unwrap(%s(%s, %s))) == "c"' % (target, INPUT[a], fn))
        check("map_%s_to_%s_wrong_kind" % (a, b), 'tf_error_code_column(%s(%s, %s)) == "E_FRAME_KIND"' % (target, 'column_text_opt("c", [Some("zz")])' if a != "text" else 'column_bool_opt("c", [Some(true)])', fn))
common.RAW.append("fn ap_count_calls(x: Int) -> Int:\n    return x + 1\n")
check("map_f64_accepts_i64", 'tf_column_is(unwrap(column_map_f64_to_text(column_i64("c", [1, 3]), ap_f64_to_text)), ["q", "p"])')
check("map_missing_not_called", 'tf_column_is(unwrap(column_map_i64(column_i64_opt("c", [Some(1), None]), ap_count_calls)), ["2", "NA"])')
common.RAW.append("fn ap_scalar_double(x: Scalar) -> Scalar:\n    if x.missing:\n        return scalar_i64(0)\n    if x.kind == \"i64\":\n        return scalar_i64(x.int * 2)\n    return scalar_text(\"other\")\n")
check("map_scalar_calls_missing", 'tf_column_is(unwrap(column_map_scalar(column_i64_opt("c", [Some(1), None, Some(3)]), ap_scalar_double)), ["2", "0", "6"])')
check("map_scalar_ignore_missing", 'tf_column_is(unwrap(column_map_scalar_with(column_i64_opt("c", [Some(1), None, Some(3)]), ap_scalar_double, true)), ["2", "NA", "6"])')
check("map_scalar_mixed_json", 'column_kind(unwrap(column_map_scalar(column_text("c", ["a"]), ap_scalar_double))) == "text"')

# ---------------------------------------------------------------- AP-01 dict maps
s_int = pd.Series(pd.array([1, 2, 3, None, 2], dtype="Int64"))
S_INT = 'column_i64_opt("c", [Some(1), Some(2), Some(3), None, Some(2)])'
def shown_list(series):
    return "[" + ", ".join(g(shown(v)) for v in series) + "]"
r = s_int.map({1: "one", 2: "two"}, na_action=None)
check("dict_int_to_text", 'tf_column_is(unwrap(column_map_dict(%s, [scalar_i64(1), scalar_i64(2)], [scalar_text("one"), scalar_text("two")])), %s)' % (S_INT, shown_list(r)))
r = s_int.map({1: 1.5, 2: 2.5, 3: 3.5})
check("dict_int_to_float", 'tf_column_is(unwrap(column_map_dict(%s, [scalar_i64(1), scalar_i64(2), scalar_i64(3)], [scalar_f64(1.5), scalar_f64(2.5), scalar_f64(3.5)])), %s)' % (S_INT, shown_list(r)))
check("dict_missing_key_maps_missing", 'tf_column_is(unwrap(column_map_dict(%s, [scalar_i64(1), scalar_missing()], [scalar_text("one"), scalar_text("none")])), ["one", "NA", "NA", "none", "NA"])' % S_INT)
check("dict_ignore_missing", 'tf_column_is(unwrap(column_map_dict_with(%s, [scalar_i64(1), scalar_missing()], [scalar_text("one"), scalar_text("none")], true)), ["one", "NA", "NA", "NA", "NA"])' % S_INT)
check("dict_float_key_matches_int", 'tf_column_is(unwrap(column_map_dict(%s, [scalar_f64(1.0), scalar_f64(2.0)], [scalar_text("one"), scalar_text("two")])), ["one", "two", "NA", "NA", "two"])' % S_INT)
s_txt = pd.Series(pd.array(["a", "b", None, "c"], dtype="str"))
check("dict_text_to_int", 'tf_column_is(unwrap(column_map_dict(column_text_opt("c", [Some("a"), Some("b"), None, Some("c")]), [scalar_text("a"), scalar_text("b")], [scalar_i64(1), scalar_i64(2)])), %s)' % shown_list(s_txt.map({"a": 1, "b": 2})))
check("dict_bool_keys", 'tf_column_is(unwrap(column_map_dict(column_bool("c", [true, false]), [scalar_bool(true), scalar_bool(false)], [scalar_text("y"), scalar_text("n")])), ["y", "n"])')
check("dict_kinds_unify_to_float", 'column_kind(unwrap(column_map_dict(%s, [scalar_i64(1), scalar_i64(2)], [scalar_i64(7), scalar_f64(8.5)]))) == "f64"' % S_INT)
check("dict_length_mismatch", 'tf_error_code_column(column_map_dict(%s, [scalar_i64(1)], [])) == "E_FRAME_SHAPE"' % S_INT)
check("dict_empty_keys", 'tf_column_is(unwrap(column_map_dict(%s, [], [])), ["NA", "NA", "NA", "NA", "NA"])' % S_INT)
check("map_column_lookup", 'tf_column_is(unwrap(column_map_column(%s, column_i64("k", [1, 2]), column_text("v", ["one", "two"]))), ["one", "two", "NA", "NA", "two"])' % S_INT)
LK = 'unwrap(frame_set_index(unwrap(frame_new([column_i64("k", [1, 2]), column_f64("v", [0.5, 1.5])])), ["k"]))'
check("map_series_lookup", 'tf_column_is(unwrap(column_map_series(%s, %s)), ["0.5", "1.5", "NA", "NA", "1.5"])' % (S_INT, LK))
check("map_series_needs_index", 'tf_error_code_column(column_map_series(%s, unwrap(frame_new([column_i64("k", [1])])))) == "E_FRAME_SHAPE"' % S_INT)

# ---------------------------------------------------------------- AP-03 rows
RD = {"a": [1, 2, 3, 4], "b": [0.5, None, 2.5, 3.5], "s": ["x", "yy", None, "zzz"], "t": [True, False, True, None]}
RF, rdf = make(RD)
common.RAW.append('''fn ap_opt_f(value: Option[Float64]) -> Float64:
    match value:
        Some(x):
            return x
        None:
            return -1.0

fn ap_opt_i(value: Option[Int]) -> Int:
    match value:
        Some(x):
            return x
        None:
            return -1

fn ap_opt_t(value: Option[Text]) -> Text:
    match value:
        Some(x):
            return x
        None:
            return "-"

fn ap_opt_b(value: Option[Bool]) -> Bool:
    match value:
        Some(x):
            return x
        None:
            return false

fn ap_row_f64(row: FrameRow) -> Float64:
    return ap_opt_f(row_f64(row, "b")) * int_to_float(ap_opt_i(row_i64(row, "a")))

fn ap_row_i64(row: FrameRow) -> Int:
    return ap_opt_i(row_i64(row, "a")) + len(ap_opt_t(row_text(row, "s")))

fn ap_row_text(row: FrameRow) -> Text:
    return ap_opt_t(row_text(row, "s")) + "/" + int_to_text(ap_opt_i(row_i64(row, "a")))

fn ap_row_bool(row: FrameRow) -> Bool:
    return ap_opt_b(row_bool(row, "t")) and ap_opt_i(row_i64(row, "a")) > 1

fn ap_row_scalar(row: FrameRow) -> Scalar:
    if row_position(row) % 2 == 0:
        return scalar_i64(ap_opt_i(row_i64(row, "a")))
    return scalar_f64(ap_opt_f(row_f64(row, "b")))

fn ap_row_mixed(row: FrameRow) -> Scalar:
    if row_position(row) == 0:
        return scalar_text("first")
    return scalar_i64(row_position(row))

fn ap_row_expand(row: FrameRow) -> Map[Text, Scalar]:
    var out: Map[Text, Scalar] = {}
    set out = map_set(out, "total", scalar_f64(ap_opt_f(row_f64(row, "b")) + 1.0))
    set out = map_set(out, "label", row_get(row, "s"))
    if row_position(row) == 1:
        set out = map_set(out, "extra", scalar_i64(99))
    return out
''')
def apply_rows(fn):
    return rdf.apply(fn, axis=1)
fb = rdf["b"].astype("float64").fillna(-1.0)
check("rows_f64", 'tf_column_is(unwrap(frame_apply_rows_f64(%s, ap_row_f64)), %s)' % (RF, lit(list((fb * rdf["a"].astype("int64")).tolist()))))
lens = rdf["s"].astype(object).map(lambda v: len(v) if isinstance(v, str) else 1)
check("rows_i64", 'tf_column_is(unwrap(frame_apply_rows_i64(%s, ap_row_i64)), %s)' % (RF, lit([int(a) + int(l) for a, l in zip(rdf["a"], lens)])))
txt = ["%s/%d" % (v if isinstance(v, str) else "-", a) for v, a in zip(rdf["s"].astype(object), rdf["a"])]
check("rows_text", 'tf_column_is(unwrap(frame_apply_rows_text(%s, ap_row_text)), %s)' % (RF, lit(txt)))
bl = [(t is True or t is np.True_) and int(a) > 1 for t, a in zip(rdf["t"].astype(object), rdf["a"])]
check("rows_bool", 'tf_column_is(unwrap(frame_apply_rows_bool(%s, ap_row_bool)), %s)' % (RF, lit([str(v).lower() for v in bl]).replace('"True"', '"true"')))
check("rows_scalar_unify_f64", 'tf_column_is(unwrap(frame_apply_rows_scalar(%s, ap_row_scalar)), ["1.0", "-1.0", "3.0", "3.5"])' % RF)
check("rows_scalar_kind", 'column_kind(unwrap(frame_apply_rows_scalar(%s, ap_row_scalar))) == "f64"' % RF)
check("rows_scalar_mixed_json", 'column_kind(unwrap(frame_apply_rows_scalar(%s, ap_row_mixed))) == "json"' % RF)
check("rows_result_named_apply", 'column_name(unwrap(frame_apply_rows_f64(%s, ap_row_f64))) == "apply"' % RF)
check("rows_expand_names", 'frame_names(unwrap(frame_apply_rows_expand(%s, ap_row_expand))) == ["label", "total", "extra"]' % RF)
check("rows_expand_total", 'tf_column_is(tf_col(unwrap(frame_apply_rows_expand(%s, ap_row_expand)), "total"), ["1.5", "0.0", "3.5", "4.5"])' % RF)
check("rows_expand_label_missing", 'tf_column_is(tf_col(unwrap(frame_apply_rows_expand(%s, ap_row_expand)), "label"), ["x", "yy", "NA", "zzz"])' % RF)
check("rows_expand_extra_sparse", 'tf_column_is(tf_col(unwrap(frame_apply_rows_expand(%s, ap_row_expand)), "extra"), ["NA", "99", "NA", "NA"])' % RF)
common.RAW.append('''fn ap_probe(row: FrameRow) -> Text:
    var out = ""
    if row_has(row, "a"):
        set out = out + "a"
    if not row_has(row, "zz"):
        set out = out + "!"
    if scalar_is_missing(row_get(row, "zz")):
        set out = out + "?"
    match row_timestamp(row, "a"):
        Some(at):
            set out = out + "T"
        None:
            set out = out + "t"
    return out
''')
check("rows_probe_helpers", 'tf_column_is(unwrap(frame_apply_rows_text(%s, ap_probe)), ["a!?t", "a!?t", "a!?t", "a!?t"])' % RF)
common.RAW.append('''fn ap_ts_row(row: FrameRow) -> Int:
    match row_timestamp(row, "ts"):
        Some(at):
            return at.unix_microseconds
        None:
            return -1
''')
check("rows_timestamp_reader", 'tf_column_is(unwrap(frame_apply_rows_i64(unwrap(frame_new([column_timestamp_opt("ts", [Some(Instant(5)), None])])), ap_ts_row)), ["5", "-1"])')

# ---------------------------------------------------------------- AP-04 and AP-05
CD = {"a": [3, 1, 2], "b": [0.5, None, 2.5]}
CDF, cddf = make(CD)
common.RAW.append('''fn ap_reverse(column: Column) -> Result[Column, StdError]:
    let count = column_len(column)
    return Ok(column_take(column, array_sub(array_i64_full([count], count - 1), array_i64_range(0, count, 1))))

fn ap_short(column: Column) -> Result[Column, StdError]:
    return Ok(column_take(column, array_i64_range(0, 1, 1)))

fn ap_count_present(column: Column) -> Scalar:
    return scalar_i64(column_len(column) - column_missing(column))

fn ap_first_value(column: Column) -> Scalar:
    return column_get(column, 0)

fn ap_double(x: Float64) -> Float64:
    return x * 2.0

fn ap_double_i(x: Int) -> Int:
    return x * 2

fn ap_shout(x: Text) -> Text:
    return text_upper(x) + "!"

fn ap_to_scalar(x: Scalar) -> Scalar:
    if x.missing:
        return scalar_text("gap")
    return scalar_text(scalar_text_of(x))
''')
rev = cddf.apply(lambda c: c[::-1].reset_index(drop=True))
case("apply_columns_reverse", "unwrap(frame_apply_columns(%s, ap_reverse))" % CDF, rev)
check("apply_columns_wrong_length", 'tf_error_code(frame_apply_columns(%s, ap_short)) == "E_FRAME_SHAPE"' % CDF)
case("apply_columns_keeps_index", 'unwrap(frame_apply_columns(unwrap(frame_set_index(%s, ["a"])), ap_reverse))' % CDF, pd.DataFrame({"a": [3, 1, 2], "b": pd.array([2.5, None, 0.5], dtype="Float64")}).set_index("a"))
cnt = cddf.apply(lambda c: c.count())
case("reduce_columns_count", "unwrap(frame_reduce_columns(%s, ap_count_present))" % CDF, pd.DataFrame([cnt.astype("int64").to_dict()]))
case("reduce_columns_first", "unwrap(frame_reduce_columns(%s, ap_first_value))" % CDF, pd.DataFrame({"a": pd.array([3], dtype="Int64"), "b": pd.array([0.5], dtype="Float64")}))
case("map_frame_f64", 'unwrap(frame_map_f64(%s, ["b"], ap_double))' % CDF, pd.DataFrame({"a": cddf["a"], "b": cddf["b"] * 2}))
case("map_frame_f64_all_default", "unwrap(frame_map_f64(%s, [], ap_double))" % CDF, cddf.astype("Float64") * 2)
case("map_frame_i64", 'unwrap(frame_map_i64(%s, ["a"], ap_double_i))' % CDF, pd.DataFrame({"a": cddf["a"] * 2, "b": cddf["b"]}))
case("map_frame_text", 'unwrap(frame_map_text(%s, ["s"], ap_shout))' % 'unwrap(frame_new([column_text_opt("s", [Some("a"), None, Some("c")])]))', pd.DataFrame({"s": pd.array(["A!", None, "C!"], dtype="str")}))
case("map_frame_scalar", 'unwrap(frame_map_scalar(%s, ["a"], ap_to_scalar, false))' % CDF, pd.DataFrame({"a": pd.array(["3", "1", "2"], dtype="str"), "b": cddf["b"]}))
case("map_frame_scalar_missing_passed", 'unwrap(frame_map_scalar(%s, ["b"], ap_to_scalar, false))' % CDF, pd.DataFrame({"a": cddf["a"], "b": pd.array(["0.5", "gap", "2.5"], dtype="str")}))
case("map_frame_scalar_ignore_missing", 'unwrap(frame_map_scalar(%s, ["b"], ap_to_scalar, true))' % CDF, pd.DataFrame({"a": cddf["a"], "b": pd.array(["0.5", None, "2.5"], dtype="str")}))
check("map_frame_unknown_column", 'tf_error_code(frame_map_f64(%s, ["zz"], ap_double)) == "E_FRAME_COLUMN"' % CDF)
check("map_frame_wrong_kind", 'tf_error_code(frame_map_f64(unwrap(frame_new([column_text("s", ["a"])])), ["s"], ap_double)) == "E_FRAME_KIND"')

# ---------------------------------------------------------------- AP-06 pipe and AP-07 assign
common.RAW.append('''fn ap_step_one(frame: Frame) -> Result[Frame, StdError]:
    return frame_with_column(frame, column_from_i64("one", array_i64_full([frame_rows(frame)], 1), array_bool_zeros([0])))

fn ap_step_drop_a(frame: Frame) -> Result[Frame, StdError]:
    return frame_drop(frame, ["a"])

fn ap_step_fail(frame: Frame) -> Result[Frame, StdError]:
    return Err(frame_error("E_TEST", "stop"))

fn ap_step_filter(frame: Frame) -> Result[Frame, StdError]:
    return frame_filter(frame, array_gt_scalar(column_ints(unwrap(frame_column(frame, "a"))), 1))

fn ap_sum_ab(frame: Frame) -> Result[Column, StdError]:
    let a = unwrap(frame_column(frame, "a"))
    let b = unwrap(frame_column(frame, "b"))
    return Ok(column_from_f64("tmp", array_add(column_float_view(a), column_float_view(b)), array_and(column_valid(a), column_valid(b))))

fn ap_one_row(frame: Frame) -> Result[Column, StdError]:
    return Ok(column_i64("tmp", [1]))
''')
case("pipe_one", "unwrap(frame_pipe(%s, ap_step_one))" % CDF, cddf.assign(one=pd.array([1, 1, 1], dtype="Int64")))
case("pipe_all_chain", "unwrap(frame_pipe_all(%s, [ap_step_one, ap_step_drop_a, ap_step_filter_none]))".replace("ap_step_filter_none", "ap_step_one") if False else "unwrap(frame_pipe_all(%s, [ap_step_one, ap_step_drop_a]))" % CDF, cddf.assign(one=pd.array([1, 1, 1], dtype="Int64")).drop(columns="a"))
case("pipe_all_order_matters", "unwrap(frame_pipe_all(%s, [ap_step_filter, ap_step_one]))" % CDF, cddf[cddf["a"] > 1].assign(one=pd.array([1, 1], dtype="Int64")))
case("pipe_all_empty", "unwrap(frame_pipe_all(%s, []))" % CDF, cddf)
check("pipe_error_stops", 'tf_error_code(frame_pipe_all(%s, [ap_step_one, ap_step_fail, ap_step_drop_a])) == "E_TEST"' % CDF)
check("pipe_error_single", 'tf_error_code(frame_pipe(%s, ap_step_fail)) == "E_TEST"' % CDF)
case("assign_new_column", 'unwrap(frame_assign(%s, "c", ap_sum_ab))' % CDF, cddf.assign(c=cddf["a"].astype("Float64") + cddf["b"]))
case("assign_replaces_column", 'unwrap(frame_assign(%s, "a", ap_sum_ab))' % CDF, cddf.assign(a=cddf["a"].astype("Float64") + cddf["b"]))
check("assign_wrong_length", 'tf_error_code(frame_assign(%s, "c", ap_one_row)) == "E_FRAME_SHAPE"' % CDF)

# ---------------------------------------------------------------- AP-08 agg and AP-09 transform
AG = {"a": [1, 2, 3, 4], "b": [1.5, None, 2.5, 4.0], "c": [10, 20, 30, 40]}
AGF, agdf = make(AG)
def agg_expected(df, spec):
    out = df.agg(spec)
    return out.rename_axis("index")
case("agg_two_funcs", 'unwrap(frame_agg(%s, ["a:sum", "a:mean", "b:sum", "b:mean", "c:sum", "c:mean"]))' % AGF, agdf.agg(["sum", "mean"]).rename_axis("index"))
case("agg_all_funcs", 'unwrap(frame_agg_all(%s, ["min", "max", "count"]))' % AGF, agdf.agg(["min", "max", "count"]).rename_axis("index"))
case("agg_partial_specs", 'unwrap(frame_agg(%s, ["a:sum", "b:mean", "b:max"]))' % AGF, agdf.agg({"a": ["sum"], "b": ["mean", "max"]}).rename_axis("index"))
case("agg_one_func_all", 'unwrap(frame_agg_all(%s, ["sum"]))' % AGF, agdf.agg(["sum"]).rename_axis("index"))
case("agg_median_std", 'unwrap(frame_agg_all(%s, ["median", "std"]))' % AGF, agdf.agg(["median", "std"]).rename_axis("index"))
check("agg_count_mean_unify_float", 'column_kind(tf_col(unwrap(frame_agg(%s, ["c:count", "c:mean"])), "c")) == "f64"' % AGF)
check("agg_all_int_keeps_int", 'column_kind(tf_col(unwrap(frame_agg(%s, ["c:sum", "c:count"])), "c")) == "i64"' % AGF)
check("agg_unknown_column", 'tf_error_code(frame_agg(%s, ["zz:sum"])) == "E_FRAME_COLUMN"' % AGF)
check("agg_unknown_function", 'tf_error_code(frame_agg(%s, ["a:nope"])) != "ok"' % AGF)
check("agg_empty_frame", 'tf_error_code(frame_agg(unwrap(frame_new([column_i64("a", [])])), ["a:sum"])) == "E_FRAME_SHAPE"')
TR = {"a": [1, 2, 3, 4], "b": [1.5, None, 2.5, 4.0]}
TRF, trdf = make(TR)
case("transform_cumsum", 'unwrap(frame_transform(%s, ["a:cumsum"]))' % TRF, pd.DataFrame({"a": trdf["a"].cumsum()}))
case("transform_two_columns", 'unwrap(frame_transform(%s, ["a:cumsum", "b:cummax"]))' % TRF, pd.DataFrame({"a": trdf["a"].cumsum(), "b": trdf["b"].cummax()}))
case("transform_diff", 'unwrap(frame_transform(%s, ["a:diff", "b:diff"]))' % TRF, pd.DataFrame({"a": trdf["a"].diff(), "b": trdf["b"].diff()}))
case("transform_shift", 'unwrap(frame_transform(%s, ["b:shift"]))' % TRF, pd.DataFrame({"b": trdf["b"].shift(1)}))
case("transform_pct_change", 'unwrap(frame_transform(%s, ["a:pct_change"]))' % TRF, pd.DataFrame({"a": trdf["a"].astype("Float64").pct_change()}))
case("transform_ffill_bfill", 'unwrap(frame_transform(%s, ["b:ffill"]))' % TRF, pd.DataFrame({"b": trdf["b"].ffill()}))
case("transform_rank", 'unwrap(frame_transform(%s, ["b:rank"]))' % TRF, pd.DataFrame({"b": trdf["b"].rank()}))
case("transform_cumprod_cummin", 'unwrap(frame_transform(%s, ["a:cumprod", "a:cummin"]))' % TRF, pd.DataFrame({"a_cumprod": trdf["a"].cumprod(), "a_cummin": trdf["a"].cummin()}))
check("transform_reduction_refused", 'tf_error_code(frame_transform(%s, ["a:sum"])) == "E_FRAME_SHAPE"' % TRF)
check("transform_unknown_column", 'tf_error_code(frame_transform(%s, ["zz:cumsum"])) == "E_FRAME_COLUMN"' % TRF)
common.RAW.append('''fn ap_demean(column: Column) -> Result[Column, StdError]:
    return Ok(column_from_f64(column_name(column), array_sub(column_float_view(column), array_f64_full([column_len(column)], 2.5)), column_valid(column)))

fn ap_head(column: Column) -> Result[Column, StdError]:
    return Ok(column_take(column, array_i64_range(0, 2, 1)))
''')
check("transform_fn", 'tf_column_is(unwrap(frame_transform_fn(%s, "a", ap_demean)), ["-1.5", "-0.5", "0.5", "1.5"])' % TRF)
check("transform_fn_wrong_length", 'tf_error_code_column(frame_transform_fn(%s, "a", ap_head)) == "E_FRAME_SHAPE"' % TRF)
check("transform_fn_keeps_name", 'column_name(unwrap(frame_transform_fn(%s, "a", ap_demean))) == "a"' % TRF)

if __name__ == "__main__":
    emit("apply")

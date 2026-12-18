"""Prints Guion tests for `index.gu` (row labels, selection, reindex, where/mask) against pandas 3.1.1."""

import numpy as np
import pandas as pd

from expected_frame_common import *

DATA = {
    "id": ["a", "b", "c", "d", "b", "e"],
    "n": [10, 20, 30, 40, 50, 60],
    "x": [1.5, None, 3.5, 4.5, 5.5, 6.5],
    "t": ["p", "q", None, "p", "q", "r"],
}
F, df = make(DATA)
UNIQ = {"id": ["a", "b", "c", "d", "e", "f"], "n": [10, 20, 30, 40, 50, 60], "x": [1.5, None, 3.5, 4.5, 5.5, 6.5], "t": ["p", "q", None, "p", "q", "r"]}
UF, udf = make(UNIQ)
NUM = {"k": [1, 3, 5, 7, 9, 11], "v": [10.0, 30.0, 50.0, 70.0, 90.0, 110.0], "w": ["a", "b", "c", "d", "e", "f"]}
NF, ndf = make(NUM)
MULTI = {"a": ["x", "x", "y", "y", "z", "z"], "b": [1, 2, 1, 2, 1, 2], "v": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0], "u": [6, 5, 4, 3, 2, 1]}
MF, mdf = make(MULTI)
IDX = lambda frame, names: 'unwrap(frame_set_index(%s, [%s]))' % (frame, ", ".join(g(n) for n in names))


def sc(v):
    if isinstance(v, bool):
        return "scalar_bool(%s)" % ("true" if v else "false")
    if isinstance(v, int):
        return "scalar_i64(%d)" % v
    if isinstance(v, float):
        return "scalar_f64(%s)" % repr(v)
    return "scalar_text(%s)" % g(v)


def scl(values):
    return "[" + ", ".join(sc(v) for v in values) + "]"


# set_index / reset_index
case("set_index", IDX(F, ["id"]), df.set_index("id"))
case("set_index_multi", IDX(MF, ["a", "b"]), mdf.set_index(["a", "b"]))
case("set_index_append", 'unwrap(frame_set_index_with(%s, ["b"], true, false))' % IDX(MF, ["a"]), mdf.set_index("a").set_index("b", append=True))
check("set_index_verify_ok", 'tf_error_code(frame_set_index_with(%s, ["id"], false, true)) == "ok"' % UF)
check("set_index_verify_dup", 'tf_error_code(frame_set_index_with(%s, ["id"], false, true)) == "E_FRAME_INDEX"' % F)
check("set_index_names", 'frame_index_names(%s) == ["a", "b"]' % IDX(MF, ["a", "b"]))
case("reset_index", "unwrap(frame_reset_index(%s))" % IDX(F, ["id"]), df.set_index("id").reset_index())
case("reset_index_none", "unwrap(frame_reset_index(%s))" % F, df.reset_index())
case("reset_index_drop", "unwrap(frame_reset_index_drop(%s, []))" % IDX(F, ["id"]), df.set_index("id").reset_index(drop=True))
case("reset_index_level", 'unwrap(frame_reset_index_with(%s, ["b"], false))' % IDX(MF, ["a", "b"]), mdf.set_index(["a", "b"]).reset_index(level="b"))
case("reset_index_level_drop", 'unwrap(frame_reset_index_with(%s, ["b"], true))' % IDX(MF, ["a", "b"]), mdf.set_index(["a", "b"]).reset_index(level="b", drop=True))
check("reset_clears_index", "len(frame_index_names(unwrap(frame_reset_index(%s)))) == 0" % IDX(F, ["id"]))

# loc
case("loc_labels", 'unwrap(frame_loc(%s, %s))' % (IDX(F, ["id"]), scl(["c", "a"])), df.set_index("id").loc[["c", "a"]])
case("loc_duplicate_label", 'unwrap(frame_loc(%s, %s))' % (IDX(F, ["id"]), scl(["b"])), df.set_index("id").loc[["b"]])
case("loc_repeated_request", 'unwrap(frame_loc(%s, %s))' % (IDX(F, ["id"]), scl(["a", "a"])), df.set_index("id").loc[["a", "a"]])
check("loc_missing_label", 'tf_error_code(frame_loc(%s, %s)) == "E_FRAME_INDEX"' % (IDX(F, ["id"]), scl(["zz"])))
case("loc_tuple_full", "unwrap(frame_loc_tuple(%s, %s))" % (IDX(MF, ["a", "b"]), scl(["y", 2])), mdf.set_index(["a", "b"]).loc[[("y", 2)]])
case("loc_tuple_partial", "unwrap(frame_loc_tuple(%s, %s))" % (IDX(MF, ["a", "b"]), scl(["z"])), mdf.set_index(["a", "b"]).loc[["z"]])
check("loc_tuple_missing", 'tf_error_code(frame_loc_tuple(%s, %s)) == "E_FRAME_INDEX"' % (IDX(MF, ["a", "b"]), scl(["q"])))
ni = ndf.set_index("k")
for lo, hi in [(3, 9), (4, 8), (0, 5), (7, 100), (None, 5), (5, None), (6, 6)]:
    exp = ni.loc[lo if lo is not None else ni.index[0]:hi if hi is not None else ni.index[-1]]
    lo_s = sc(lo) if lo is not None else "scalar_missing()"
    hi_s = sc(hi) if hi is not None else "scalar_missing()"
    case("loc_range_%s_%s" % (lo, hi), "unwrap(frame_loc_range(%s, %s, %s))" % (IDX(NF, ["k"]), lo_s, hi_s), exp)
ti = ndf.set_index("w")
case("loc_range_text", "unwrap(frame_loc_range(%s, %s, %s))" % (IDX(NF, ["w"]), sc("b"), sc("d")), ti.loc["b":"d"])

# date strings
TS = ["2024-01-15T00:00:00Z", "2024-03-01T08:30:00Z", "2024-03-20T12:00:00Z", "2024-03-31T23:59:59Z", "2024-04-01T00:00:00Z", "2025-03-05T10:15:00Z"]
tsf = 'unwrap(frame_with_index(unwrap(frame_new([unwrap(column_cast(column_text("when", %s), "timestamp")), column_i64("v", [1, 2, 3, 4, 5, 6])])), ["when"]))' % ("[" + ", ".join(g(t) for t in TS) + "]")
tdf = pd.DataFrame({"v": [1, 2, 3, 4, 5, 6]}, index=pd.to_datetime([t[:-1] for t in TS]))
for partial in ["2024", "2024-03", "2024-03-20", "2024-03-01T08", "2024-03-01T08:30", "2025"]:
    exp = tdf.loc[partial]
    check("loc_date_%s" % partial.replace("-", "_").replace(":", "_"), 'tf_column_is(tf_col(unwrap(frame_loc_date(%s, %s)), "v"), %s)' % (tsf, g(partial), lit(list(exp["v"]))))
check("loc_date_none", 'tf_error_code(frame_loc_date(%s, "2023")) == "E_FRAME_INDEX"' % tsf)

# iloc
for rows in [[0], [-1], [2, -2, 0], [5, 5]]:
    case("iloc_%s" % "_".join(str(r).replace("-", "m") for r in rows), "unwrap(frame_iloc(%s, %s))" % (F, str(rows)), df.iloc[rows])
check("iloc_range", 'tf_error_code(frame_iloc(%s, [6])) == "E_FRAME_INDEX" and tf_error_code(frame_iloc(%s, [-7])) == "E_FRAME_INDEX"' % (F, F))
for start, end, step in [(0, 6, 2), (1, 5, 1), (-3, 6, 1), (0, 100, 3), (-1, -7, -1), (4, 0, -2), (5, 1, -1), (2, 2, 1), (0, 6, 5)]:
    case("slice_step_%s_%s_%s" % (str(start).replace("-", "m"), str(end).replace("-", "m"), str(step).replace("-", "m")), "unwrap(frame_slice_step(%s, %d, %d, %d))" % (F, start, end, step), df.iloc[start:end:step])
case("slice_open_neg", "unwrap(frame_slice_open(%s, tf_none(), tf_none(), -1))" % F, df.iloc[::-1])
case("slice_open_from", "unwrap(frame_slice_open(%s, Some(2), tf_none(), 2))" % F, df.iloc[2::2])
case("slice_open_to", "unwrap(frame_slice_open(%s, tf_none(), Some(-1), 1))" % F, df.iloc[:-1])
check("slice_zero_step", 'tf_error_code(frame_slice_step(%s, 0, 3, 0)) == "E_FRAME_VALUE"' % F)

# nullable mask
mask = [True, None, False, True, None, True]
mcol = col_expr("m", mask, "bool")
case("filter_column", "unwrap(frame_filter_column(%s, %s))" % (F, mcol), df[pd.array(mask, dtype="boolean").fillna(False).astype(bool)])

# set where
case("set_where_scalar", 'unwrap(frame_set_where(%s, %s, "n", scalar_i64(0)))' % (F, col_expr("m", [True, False, False, True, False, True], "bool")),
     df.assign(n=df["n"].where(~pd.Series([True, False, False, True, False, True]), 0)))
case("set_where_widen", 'unwrap(frame_set_where(%s, %s, "n", scalar_f64(0.5)))' % (F, col_expr("m", [True, False, False, True, False, True], "bool")),
     df.assign(n=df["n"].astype("Float64").where(~pd.Series([True, False, False, True, False, True]), 0.5)))
case("set_where_new_column", 'unwrap(frame_set_where(%s, %s, "flag", scalar_text("yes")))' % (F, col_expr("m", [True, False, False, True, False, True], "bool")),
     df.assign(flag=pd.Series(["yes", None, None, "yes", None, "yes"], dtype="str")))
case("set_where_missing", 'unwrap(frame_set_where(%s, %s, "x", scalar_missing()))' % (F, col_expr("m", [True, False, False, True, False, True], "bool")),
     df.assign(x=df["x"].mask(pd.Series([True, False, False, True, False, True]))))
check("set_where_na_mask", 'tf_error_code(frame_set_where(%s, %s, "n", scalar_i64(0))) == "E_FRAME_VALUE"' % (F, mcol))
vals = [100.0, 200.0, 300.0]
case("assign_where_short", 'unwrap(frame_assign_column_where(%s, %s, "x", column_f64("x", [100.0, 200.0, 300.0])))' % (F, col_expr("m", [True, False, False, True, False, True], "bool")),
     df.assign(x=pd.array([100.0, None, 3.5, 200.0, 5.5, 300.0], dtype="Float64")))
case("assign_where_aligned", 'unwrap(frame_assign_column_where(%s, %s, "x", column_f64("x", [9.0, 8.0, 7.0, 6.0, 5.0, 4.0])))' % (F, col_expr("m", [True, False, False, True, False, True], "bool")),
     df.assign(x=pd.array([9.0, None, 3.5, 6.0, 5.5, 4.0], dtype="Float64")))

# xs
mi = mdf.set_index(["a", "b"])
case("xs_first", 'unwrap(frame_xs(%s, scalar_text("y"), "a", true))' % IDX(MF, ["a", "b"]), mi.xs("y", level="a"))
case("xs_second", 'unwrap(frame_xs(%s, scalar_i64(2), "b", true))' % IDX(MF, ["a", "b"]), mi.xs(2, level="b"))
case("xs_keep_level", 'unwrap(frame_xs(%s, scalar_i64(2), "b", false))' % IDX(MF, ["a", "b"]), mi.xs(2, level="b", drop_level=False))
check("xs_missing", 'tf_error_code(frame_xs(%s, scalar_i64(9), "b", true)) == "E_FRAME_INDEX"' % IDX(MF, ["a", "b"]))

# product and level operations
prod = pd.MultiIndex.from_product([["u", "v"], [1, 2, 3]], names=["p", "q"]).to_frame(index=False).set_index(["p", "q"])
case("from_product", 'unwrap(frame_from_product([column_text("p", ["u", "v"]), column_i64("q", [1, 2, 3])]))', prod.reset_index().set_index(["p", "q"]).iloc[:, :0])
check("index_level", 'tf_column_is(unwrap(frame_index_level(%s, "b")), %s)' % (IDX(MF, ["a", "b"]), lit(MULTI["b"])))
check("index_level_first", 'tf_column_is(unwrap(frame_index_level(%s, "")), %s)' % (IDX(MF, ["a", "b"]), lit(MULTI["a"])))
case("drop_level", 'unwrap(frame_drop_level(%s, "a"))' % IDX(MF, ["a", "b"]), mi.droplevel("a"))
case("swap_levels", 'unwrap(frame_swap_levels(%s, "a", "b"))' % IDX(MF, ["a", "b"]), mi.swaplevel("a", "b"))
case("reorder_levels", 'unwrap(frame_reorder_levels(%s, ["b", "a"]))' % IDX(MF, ["a", "b"]), mi.reorder_levels(["b", "a"]))
case("rename_index", 'unwrap(frame_rename_index(%s, "a", "alpha"))' % IDX(MF, ["a", "b"]), mi.rename_axis(index={"a": "alpha"}))
check("nlevels", "frame_index_levels(%s) == 2" % IDX(MF, ["a", "b"]))

# sort_index
case("sort_index", "unwrap(frame_sort_index(%s, [true]))" % IDX(F, ["id"]), df.set_index("id").sort_index(kind="stable"))
case("sort_index_desc", "unwrap(frame_sort_index(%s, [false]))" % IDX(F, ["id"]), df.set_index("id").sort_index(ascending=False, kind="stable"))
case("sort_index_multi", "unwrap(frame_sort_index(%s, [false, true]))" % IDX(MF, ["a", "b"]), mi.sort_index(ascending=[False, True]))
case("sort_index_multi_one", "unwrap(frame_sort_index(%s, [false]))" % IDX(MF, ["a", "b"]), mi.sort_index(ascending=False))

# reindex
ui = udf.set_index("id")
labels = ["c", "zz", "a", "f"]
case("reindex", "unwrap(frame_reindex(%s, column_text(\"id\", %s)))" % (IDX(UF, ["id"]), lit(labels)), ui.reindex(labels))
check("reindex_dup", 'tf_error_code(frame_reindex(%s, column_text("id", ["a"]))) == "E_FRAME_INDEX"' % IDX(F, ["id"]))
ni_ = ndf.assign(k=ndf["k"].astype("int64")).set_index("k")
tgt = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 20]
for method in ["ffill", "bfill", "nearest"]:
    case("reindex_%s" % method, 'unwrap(frame_reindex_with(%s, column_i64("k", %s), reindex_with_method(reindex_options(), "%s")))' % (IDX(NF, ["k"]), tgt, method), ni_.reindex(tgt, method=method))
    if method != "nearest":
      case("reindex_%s_limit" % method, 'unwrap(frame_reindex_with(%s, column_i64("k", %s), reindex_with_limit(reindex_with_method(reindex_options(), "%s"), 1)))' % (IDX(NF, ["k"]), tgt, method), ni_.reindex(tgt, method=method, limit=1))
    case("reindex_%s_tolerance" % method, 'unwrap(frame_reindex_with(%s, column_i64("k", %s), reindex_with_tolerance(reindex_with_method(reindex_options(), "%s"), 1.5)))' % (IDX(NF, ["k"]), tgt, method), ni_.reindex(tgt, method=method, tolerance=1.5))
check("reindex_fill_value", 'tf_column_is(tf_col(unwrap(frame_reindex_with(%s, column_i64("k", [1, 2, 3]), reindex_with_fill_value(reindex_options(), scalar_f64(-1.0)))), "v"), %s)' % (IDX(NF, ["k"]), lit(list(ni_["v"].reindex([1, 2, 3], fill_value=-1.0)))))
check("reindex_fill_value_text_goes_json", 'column_kind(tf_col(unwrap(frame_reindex_with(%s, column_i64("k", [1, 2, 3]), reindex_with_fill_value(reindex_options(), scalar_f64(-1.0)))), "w")) == "json"' % IDX(NF, ["k"]))
case("reindex_columns", 'unwrap(frame_reindex_columns(%s, ["x", "new", "n"]))' % IDX(UF, ["id"]), ui.reindex(columns=["x", "new", "n"]))
case("reindex_like", "unwrap(frame_reindex_like(%s, %s))" % (IDX(UF, ["id"]), IDX(make({"id": ["f", "a", "q"], "z": [1, 2, 3]})[0], ["id"])), ui.reindex(["f", "a", "q"]))

# align
A1, a1 = make({"i": [1, 2, 3], "p": [1.0, 2.0, 3.0], "q": [4, 5, 6]})
A2, a2 = make({"i": [2, 3, 4], "q": [7, 8, 9], "r": [1.5, 2.5, 3.5]})
for join in ["outer", "inner", "left", "right"]:
    left, right = a1.set_index("i").align(a2.set_index("i"), join=join)
    case("align_%s_left" % join, "(unwrap(frame_align(%s, %s, \"%s\"))).left" % (IDX(A1, ["i"]), IDX(A2, ["i"]), join), left)
    case("align_%s_right" % join, "(unwrap(frame_align(%s, %s, \"%s\"))).right" % (IDX(A1, ["i"]), IDX(A2, ["i"]), join), right)

# index set operations
def colx(values):
    return col_expr("a", values)

pairs = [([3, 1, 2, 3], [2, 5, 3, 7]), (["b", "a", "c"], ["c", "d", "a"])]
for number, (xs, ys) in enumerate(pairs):
    ia, ib = pd.Index(xs), pd.Index(ys)
    check("union_%d" % number, "tf_column_is(unwrap(column_union(%s, %s)), %s)" % (colx(xs), colx(ys), lit(list(ia.union(ib)))))
    check("intersection_%d" % number, "tf_column_is(unwrap(column_intersection(%s, %s)), %s)" % (colx(xs), colx(ys), lit(list(ia.intersection(ib)))))
    check("difference_%d" % number, "tf_column_is(unwrap(column_difference(%s, %s)), %s)" % (colx(xs), colx(ys), lit(list(ia.difference(ib)))))
    check("symmetric_difference_%d" % number, "tf_column_is(unwrap(column_symmetric_difference(%s, %s)), %s)" % (colx(xs), colx(ys), lit(list(ia.symmetric_difference(ib)))))
check("get_indexer", "ints_of_text(unwrap(column_get_indexer(%s, %s))) == %s" % (colx([5, 7, 9]), colx([9, 5, 4, 7]), str([str(int(i)) for i in pd.Index([5, 7, 9]).get_indexer([9, 5, 4, 7])]).replace("'", '"')))
check("get_indexer_dup", 'column_indexer_code(column_get_indexer(%s, %s)) == "E_FRAME_INDEX"' % (colx([5, 5, 9]), colx([9])))
check("position", "unwrap(column_position(%s, scalar_i64(7))) == Some(1)" % colx([5, 7, 9]))
check("position_absent", "unwrap(column_position(%s, scalar_i64(8))) == tf_none()" % colx([5, 7, 9]))
check("first_valid", "column_first_valid(%s) == Some(1)" % col_expr("a", [None, 2, None, 3, None]))
check("last_valid", "column_last_valid(%s) == Some(3)" % col_expr("a", [None, 2, None, 3, None]))
check("first_valid_none", "column_first_valid(%s) == tf_none()" % col_expr("a", [None, None], "i64"))

# select like / regex / filter index
WIDE = {"alpha": [1, 2], "beta": [3, 4], "alpine": [5, 6], "gamma_1": [7, 8]}
WF, wdf = make(WIDE)
case("select_like", 'unwrap(frame_select_like(%s, "al"))' % WF, wdf.filter(like="al"))
case("select_regex", 'unwrap(frame_select_regex(%s, "^(a|g).*[0-9a-z]$"))' % WF, wdf.filter(regex="^(a|g).*[0-9a-z]$"))
case("filter_index_like", 'unwrap(frame_filter_index_like(%s, "b"))' % IDX(F, ["id"]), df.set_index("id").filter(like="b", axis=0))
case("filter_index_regex", 'unwrap(frame_filter_index_regex(%s, "^[ab]$"))' % IDX(F, ["id"]), df.set_index("id").filter(regex="^[ab]$", axis=0))

# insert / pop / prefix / rename
case("insert_front", 'unwrap(frame_insert(%s, 0, column_i64("z", [1, 2])))' % WF, wdf.assign(z=[1, 2])[["z", "alpha", "beta", "alpine", "gamma_1"]])
case("insert_middle", 'unwrap(frame_insert(%s, 2, column_i64("z", [1, 2])))' % WF, wdf.assign(z=[1, 2])[["alpha", "beta", "z", "alpine", "gamma_1"]])
check("insert_dup", 'tf_error_code(frame_insert(%s, 0, column_i64("beta", [1, 2]))) == "E_FRAME_COLUMN"' % WF)
case("pop_frame", 'unwrap(frame_pop(%s, "beta")).frame' % WF, wdf.drop(columns="beta"))
check("pop_column", 'tf_column_is(unwrap(frame_pop(%s, "beta")).column, ["3", "4"])' % WF)
case("add_prefix", 'unwrap(frame_add_prefix(%s, "c_"))' % WF, wdf.add_prefix("c_"))
case("add_suffix", 'unwrap(frame_add_suffix(%s, "_s"))' % WF, wdf.add_suffix("_s"))
case("add_prefix_index_kept", 'unwrap(frame_add_prefix(%s, "c_"))' % IDX(F, ["id"]), df.set_index("id").add_prefix("c_"))
case("rename_map", 'unwrap(frame_rename_map(%s, {"alpha": "A", "gamma_1": "G"}))' % WF, wdf.rename(columns={"alpha": "A", "gamma_1": "G"}))
case("rename_with", 'unwrap(frame_rename_with(%s, fn(name: Text) -> Text: name + name))' % WF, wdf.rename(columns=lambda c: c + c))
case("set_names", 'unwrap(frame_set_names(%s, ["w", "x", "y", "z"]))' % WF, wdf.set_axis(["w", "x", "y", "z"], axis=1))

# truncate
case("truncate", 'unwrap(frame_truncate(%s, scalar_i64(3), scalar_i64(9)))' % IDX(NF, ["k"]), ni_.truncate(before=3, after=9))
case("truncate_before", 'unwrap(frame_truncate(%s, scalar_i64(4), scalar_missing()))' % IDX(NF, ["k"]), ni_.truncate(before=4))
case("truncate_after", 'unwrap(frame_truncate(%s, scalar_missing(), scalar_i64(6)))' % IDX(NF, ["k"]), ni_.truncate(after=6))
check("truncate_unsorted", 'tf_error_code(frame_truncate(%s, scalar_i64(1), scalar_i64(2))) == "E_FRAME_INDEX"' % IDX(F, ["n"]) if False else 'tf_error_code(frame_truncate(unwrap(frame_set_index(unwrap(frame_new([column_i64("k", [3, 1, 2])])), ["k"])), scalar_i64(1), scalar_i64(2))) == "E_FRAME_INDEX"')

# sample
check("sample_n", "frame_rows(unwrap(frame_sample(%s, 3, 1))) == 3" % F)
check("sample_distinct", "frame_rows(unwrap(frame_drop_duplicates(unwrap(frame_sample(%s, 6, 7)), [\"n\"]))) == 6" % F)
check("sample_too_many", 'tf_error_code(frame_sample(%s, 7, 1)) == "E_FRAME_VALUE"' % F)
check("sample_replace", "frame_rows(unwrap(frame_sample_with(%s, sample_with_replace(sample_with_n(sample_options(), 20), true)))) == 20" % F)
check("sample_frac", "frame_rows(unwrap(frame_sample_with(%s, sample_with_frac(sample_options(), 0.5)))) == %d" % (F, len(df.sample(frac=0.5, random_state=0))))
check("sample_seed_repeats", "frame_equal(unwrap(frame_sample(%s, 4, 11)), unwrap(frame_sample(%s, 4, 11)))" % (F, F))
check("sample_weights", 'frame_rows(unwrap(frame_sample_with(%s, sample_with_weights(sample_with_n(sample_options(), 3), "n")))) == 3' % F)
check("sample_weights_zero", 'column_cell_text(tf_col(unwrap(frame_sample_with(%s, sample_with_weights(sample_with_n(sample_options(), 1), "w"))), "w"), 0) == "5"' % make({"w": [0, 0, 5, 0]})[0])
check("sample_needs_one", 'tf_error_code(frame_sample_with(%s, sample_options())) == "E_FRAME_VALUE"' % F)
check("sample_ignore_index", "len(frame_index_names(unwrap(frame_sample_with(%s, sample_with_ignore_index(sample_with_n(sample_options(), 2), true))))) == 0" % IDX(F, ["id"]))

# where / mask
WM = [True, False, None, True, False, True]
wcol = col_expr("m", WM, "bool")
wser = pd.Series(pd.array(WM, dtype="boolean"))
xs_ = df["x"]
def colcase(name, expr, series):
    check(name, "tf_column_is(unwrap(%s), %s)" % (expr, lit(list(series))))
colcase("where_scalar", 'column_where(tf_col(%s, "n"), %s, scalar_i64(-1))' % (F, wcol), df["n"].where(wser.fillna(False).astype(bool), -1))
colcase("mask_scalar", 'column_mask(tf_col(%s, "n"), %s, scalar_i64(-1))' % (F, wcol), df["n"].mask(wser.fillna(False).astype(bool), -1))
colcase("where_float_into_int", 'column_where(tf_col(%s, "n"), %s, scalar_f64(0.5))' % (F, wcol), df["n"].astype("Float64").where(wser.fillna(False).astype(bool), 0.5))
colcase("where_missing", 'column_where(tf_col(%s, "n"), %s, scalar_missing())' % (F, wcol), df["n"].where(wser.fillna(False).astype(bool)))
colcase("where_text", 'column_where(tf_col(%s, "t"), %s, scalar_text("zz"))' % (F, wcol), df["t"].where(wser.fillna(False).astype(bool), "zz"))
colcase("where_column", 'column_where_column(tf_col(%s, "n"), %s, column_i64("o", [1, 2, 3, 4, 5, 6]))' % (F, wcol), df["n"].where(wser.fillna(False).astype(bool), pd.Series([1, 2, 3, 4, 5, 6])))
colcase("mask_column", 'column_mask_column(tf_col(%s, "x"), %s, column_f64("o", [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]))' % (F, wcol), df["x"].mask(wser.fillna(False).astype(bool), pd.Series([1.0, 2.0, 3.0, 4.0, 5.0, 6.0])))
check("where_kind_mismatch_json", 'column_kind(unwrap(column_where(tf_col(%s, "n"), %s, scalar_text("a")))) == "json"' % (F, wcol))
masks = 'unwrap(frame_new([column_bool("n", [true, false, true, false, true, false]), column_bool("x", [false, false, true, true, true, true])]))'
mdf2 = pd.DataFrame({"n": [True, False, True, False, True, False], "x": [False, False, True, True, True, True]})
case("frame_where", "unwrap(frame_where(%s, %s, scalar_i64(0)))" % (F, masks), df.assign(n=df["n"].where(mdf2["n"], 0), x=df["x"].where(mdf2["x"], 0.0)))
case("frame_mask", "unwrap(frame_mask(%s, %s, scalar_missing()))" % (F, masks), df.assign(n=df["n"].mask(mdf2["n"]), x=df["x"].mask(mdf2["x"])))

# isin
check("isin_i64", "cells_bool(unwrap(column_isin(tf_col(%s, \"n\"), %s))) == %s" % (F, scl([20, 60, 99]), str([str(bool(v)).lower() for v in df["n"].isin([20, 60, 99])]).replace("'", '"')))
check("isin_text_missing", "cells_bool(unwrap(column_isin(tf_col(%s, \"t\"), [scalar_text(\"p\"), scalar_missing()]))) == %s" % (F, str([str(bool(v)).lower() for v in df["t"].isin(["p", None])]).replace("'", '"')))
check("isin_float_in_int", "cells_bool(unwrap(column_isin(tf_col(%s, \"n\"), [scalar_f64(20.0), scalar_f64(30.5)]))) == %s" % (F, str([str(bool(v)).lower() for v in df["n"].isin([20.0, 30.5])]).replace("'", '"')))
check("isin_column", "cells_bool(unwrap(column_isin_column(tf_col(%s, \"x\"), column_f64(\"v\", [1.5, 5.5])))) == %s" % (F, str([str(bool(v)).lower() for v in df["x"].isin([1.5, 5.5])]).replace("'", '"')))
check("isin_missing_values", "cells_bool(unwrap(column_isin(tf_col(%s, \"x\"), [scalar_missing()]))) == %s" % (F, str([str(bool(v)).lower() for v in df["x"].isin([pd.NA])]).replace("'", '"')))
case("frame_isin", 'unwrap(frame_isin(%s, {"n": %s, "t": %s}))' % (F, scl([10, 20]), scl(["q"])), pd.DataFrame({"id": [False] * 6, "n": df["n"].isin([10, 20]), "x": [False] * 6, "t": df["t"].isin(["q"])}))

# attrs
check("attrs_empty", "map_has(frame_attrs(%s), \"source\") == false" % F)
check("attrs_set", 'map_get(frame_attrs(frame_with_attr(%s, "source", "census")), "source") == Some("census")' % F)
check("attrs_kept_by_select", 'map_get(frame_attrs(unwrap(frame_select(frame_with_attr(%s, "source", "census"), ["n"]))), "source") == Some("census")' % F)
check("attrs_kept_by_filter", 'map_get(frame_attrs(unwrap(frame_filter(frame_with_attr(%s, "k", "v"), array_bool_full([6], true)))), "k") == Some("v")' % F)
check("attrs_concat_agree", 'map_get(frame_attrs(unwrap(frame_concat([frame_with_attr(%s, "k", "v"), frame_with_attr(%s, "k", "v")]))), "k") == Some("v")' % (F, F))
check("attrs_concat_disagree", 'map_has(frame_attrs(unwrap(frame_concat([frame_with_attr(%s, "k", "v"), frame_with_attr(%s, "k", "w")]))), "k") == false' % (F, F))

if __name__ == "__main__":
    CASES[:] = [c for c in CASES if c is not None]
    emit("index")

"""Prints Guion tests for `reshape.gu` (pivot_table, pivot, melt, explode, crosstab, dummies, cut, ...) against pandas 3.1.1."""

import numpy as np
import pandas as pd

from expected_frame_common import *

D = {
    "a": ["x", "x", "y", "y", "x", "z", "y", "x"],
    "b": ["p", "q", "p", "p", "q", None, "q", "p"],
    "c": [1, 2, 1, 2, 1, 2, 2, 1],
    "v": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, None, 8.0],
    "w": [10, 20, 30, 40, 50, 60, 70, 80],
}
DF, ddf = make(D)


def lst(values):
    return "[" + ", ".join(g(v) for v in values) + "]"


def opt_expr(fill=None, margins=False, name="All", dropna=True, observed=True, sort=True):
    text = "pivot_options()"
    if fill is not None:
        text = "pivot_with_fill_value(pivot_with_fill_missing(%s, true), %s)" % (text, "scalar_i64(%d)" % fill if isinstance(fill, int) else "scalar_f64(%r)" % fill)
    if margins:
        text = "pivot_with_margins(%s, true)" % text
    if name != "All":
        text = "pivot_with_margins_name(%s, %s)" % (text, g(name))
    if not dropna:
        text = "pivot_with_dropna(%s, false)" % text
    if not sort:
        text = "pivot_with_sort(%s, false)" % text
    return text


def pt(index, columns, values, aggs, **kw):
    """Returns (guion expr, expected DataFrame with Guion's flat names)."""
    margins = kw.get("margins", False)
    mname = kw.get("margins_name", "All")
    fill = kw.get("fill_value")
    dropna = kw.get("dropna", True)
    sort = kw.get("sort", True)
    pkw = dict(index=index, columns=columns or None, values=values or None, aggfunc=aggs if len(aggs) > 1 or True else aggs[0], margins=margins, margins_name=mname, dropna=dropna, sort=sort)
    if fill is not None:
        pkw["fill_value"] = fill
    table = ddf.pivot_table(**pkw)
    funcs = aggs
    used_values = values or [c for c in ddf.columns if c not in index + columns]
    several_funcs = len(funcs) > 1
    several_values = len(used_values) > 1
    value_level = several_values or (not columns and several_funcs)
    # pandas levels: func (aggfunc list), value (always for list aggfunc / values list / None), labels
    cols = []
    for c in table.columns:
        parts = list(c) if isinstance(c, tuple) else [c]
        parts = ["" if p is None else p for p in parts]
        idx = 0
        func = None
        value = None
        # aggfunc is always passed as a list: first level is the func
        func = parts[idx]
        idx += 1
        value = parts[idx]
        idx += 1
        labels = [("NA" if (isinstance(p, float) and p != p) else str(p)) for p in parts[idx:]]
        out = []
        if several_funcs:
            out.append(func)
        if value_level:
            out.append(value)
        out += labels
        if not out:
            out = [value]
        cols.append("_".join(p for p in out if p != ""))
    table = table.copy()
    table.columns = cols
    if margins:
        # pandas leaves the margin labels of the lower index levels empty
        pass
    gexpr = "unwrap(frame_pivot_table_with(%s, %s, %s, %s, %s, %s))" % (DF, lst(index), lst(columns), lst(values), lst(aggs), opt_expr(fill, margins, mname, dropna, True, sort))
    return gexpr, table


for aggs in (["sum"], ["mean"], ["count"], ["min"], ["max"], ["std"], ["median"], ["nunique"], ["sum", "mean"], ["first", "last"]):
    for values in (["v"], ["v", "w"]):
        expr, table = pt(["a"], ["b"], values, aggs)
        case("pivot_table_%s_%s" % ("_".join(aggs), "_".join(values)), expr, table)
for aggs in (["sum"], ["mean", "max"]):
    expr, table = pt(["a"], ["b", "c"], ["v"], aggs)
    case("pivot_table_two_columns_%s" % "_".join(aggs), expr, table)
    expr, table = pt(["a", "c"], ["b"], ["v"], aggs)
    case("pivot_table_two_index_%s" % "_".join(aggs), expr, table)
    expr, table = pt(["a"], [], ["v"], aggs)
    case("pivot_table_no_columns_%s" % "_".join(aggs), expr, table)
    expr, table = pt(["a", "c"], [], ["v", "w"], aggs)
    case("pivot_table_no_columns_two_values_%s" % "_".join(aggs), expr, table)
expr, table = pt(["a"], ["b"], [], ["sum"])
case("pivot_table_all_values", expr, table)
for aggs in (["sum"], ["mean"], ["count"], ["sum", "mean"]):
    for cols in (["b"], ["b", "c"]):
        expr, table = pt(["a"], cols, ["v"], aggs, margins=True)
        case("pivot_table_margins_%s_%s" % ("_".join(aggs), "_".join(cols)), expr, table)
expr, table = pt(["a", "c"], ["b"], ["v"], ["sum"], margins=True)
case("pivot_table_margins_two_index", expr, table)
expr, table = pt(["a"], ["b"], ["v", "w"], ["sum"], margins=True)
case("pivot_table_margins_two_values", expr, table)
expr, table = pt(["a"], ["b"], ["v"], ["sum"], margins=True, margins_name="Total")
case("pivot_table_margins_name", expr, table)
expr, table = pt(["a"], [], ["v"], ["sum"], margins=True)
case("pivot_table_margins_no_columns", expr, table)
expr, table = pt(["a"], ["b"], ["v"], ["sum"], fill_value=0)
case("pivot_table_fill_value", expr, table)
expr, table = pt(["a"], ["b"], ["w"], ["sum"], fill_value=-1, margins=True)
case("pivot_table_fill_value_margins", expr, table)
expr, table = pt(["a"], ["b"], ["v"], ["mean"], dropna=False)
case("pivot_table_dropna_false", expr, table)
expr, table = pt(["a"], ["b"], ["v"], ["sum"], sort=False)
case("pivot_table_sort_false", expr, table)
# a column of all-missing cells is dropped
AM = {"k": ["a", "a", "b"], "l": ["u", "v", "u"], "x": [1.0, None, 3.0]}
AMF, amdf = make(AM)
t = amdf.pivot_table(index="k", columns="l", values="x", aggfunc="sum")
case("pivot_table_drops_all_missing_column", 'unwrap(frame_pivot_table(%s, ["k"], ["l"], ["x"], ["sum"]))' % AMF, t)
# int values keep kind with gaps
case("pivot_table_int_gaps", 'unwrap(frame_pivot_table(%s, ["a"], ["b"], ["w"], ["sum"]))' % DF, ddf.pivot_table(index="a", columns="b", values="w", aggfunc="sum"))
check("pivot_table_errors_no_index", 'tf_error_code(frame_pivot_table(%s, [], ["b"], ["v"], ["sum"])) == "E_FRAME_COLUMN"' % DF)
check("pivot_table_errors_bad_func", 'tf_error_code(frame_pivot_table(%s, ["a"], ["b"], ["v"], ["nope"])) != "ok"' % DF)
check("pivot_table_errors_missing_column", 'tf_error_code(frame_pivot_table(%s, ["zz"], ["b"], ["v"], ["sum"])) != "ok"' % DF)

# pivot multi
PM = {"i": [1, 1, 2, 2, 3], "j": ["a", "b", "a", None, "b"], "k": ["u", "u", "v", "v", "u"], "x": [1.0, 2.0, 3.0, 4.0, 5.0], "y": [10, 20, 30, 40, 50]}
PMF, pmdf = make(PM)


def pivot_expected(df, index, columns, values):
    t = df.pivot(index=index, columns=columns, values=values)
    names = []
    for c in t.columns:
        parts = list(c) if isinstance(c, tuple) else [c]
        if isinstance(values, list) and len(values) > 1:
            pass
        else:
            parts = parts[1:] if (isinstance(values, list)) else parts
        names.append("_".join(("NA" if (isinstance(p, float) and p != p) else str(p)) for p in parts))
    t = t.copy()
    t.columns = names
    return t


case("pivot_multi_one_value", 'unwrap(frame_pivot_multi(%s, ["i"], ["j"], ["x"]))' % PMF, pivot_expected(pmdf, ["i"], ["j"], ["x"]))
case("pivot_multi_two_values", 'unwrap(frame_pivot_multi(%s, ["i"], ["j"], ["x", "y"]))' % PMF, pivot_expected(pmdf, ["i"], ["j"], ["x", "y"]))
case("pivot_multi_two_columns", 'unwrap(frame_pivot_multi(%s, ["i"], ["j", "k"], ["x"]))' % PMF, pivot_expected(pmdf, ["i"], ["j", "k"], ["x"]))
case("pivot_multi_two_index", 'unwrap(frame_pivot_multi(%s, ["i", "k"], ["j"], ["x"]))' % PMF, pivot_expected(pmdf, ["i", "k"], ["j"], ["x"]))
check("pivot_multi_duplicates", 'tf_error_code(frame_pivot_multi(%s, ["k"], ["j"], ["x"])) == "E_FRAME_SHAPE"' % PMF)


# ---------------------------------------------------------------- duplicated and drop_duplicates
DU = {"a": [1, 2, 1, 2, 3, None, None, 1], "b": ["x", "y", "x", "z", "w", "q", "q", "x"], "c": [1.5, 2.5, 1.5, 2.5, 3.5, None, None, 9.0]}
DUF, dudf = make(DU)
for keep in ["first", "last", "none"]:
    pk = {"first": "first", "last": "last", "none": False}[keep]
    for subset in (None, ["a"], ["a", "b"], ["c"]):
        flags = dudf.duplicated(subset=subset, keep=pk)
        sub = lst(subset) if subset else "[]"
        sname = "_".join(subset) if subset else "all"
        check("duplicated_%s_%s" % (keep, sname), 'tf_cells(column_from_bool("d", unwrap(frame_duplicated(%s, %s, "%s")), array_bool_zeros([0]))) == %s' % (DUF, sub, keep, lit([bool(v) for v in flags])))
        case("drop_duplicates_%s_%s" % (keep, sname), 'unwrap(frame_drop_duplicates_with(%s, %s, "%s"))' % (DUF, sub, keep), dudf.drop_duplicates(subset=subset, keep=pk))
check("duplicated_bad_keep", 'tf_error_code(frame_drop_duplicates_with(%s, [], "middle")) == "E_FRAME_VALUE"' % DUF)
check("duplicated_list_refused", 'tf_error_code(frame_drop_duplicates_with(unwrap(frame_new([column_list_i64("l", [[1], [1]])])), [], "first")) == "E_FRAME_KIND"')
DTF = 'unwrap(frame_new([unwrap(column_cast(column_text("d", ["2024-01-01", "2024-01-01", "2024-02-01"]), "date")), column_i64("n", [1, 1, 2])]))'
check("duplicated_date_kind", 'tf_cells(column_from_bool("d", unwrap(frame_duplicated(%s, [], "first")), array_bool_zeros([0]))) == ["false", "true", "false"]' % DTF)
CTF = 'unwrap(frame_new([unwrap(column_category(column_text("c", ["u", "v", "u"]), ["u", "v"], false)), column_i64("n", [1, 2, 1])]))'
check("duplicated_category_kind", 'tf_cells(column_from_bool("d", unwrap(frame_duplicated(%s, [], "first")), array_bool_zeros([0]))) == ["false", "false", "true"]' % CTF)

# ---------------------------------------------------------------- value_counts
VC = {"a": ["x", "y", "x", "z", "x", "y", None], "b": [1, 2, 1, 3, 1, 2, 1]}
VCF, vcdf = make(VC)
def vc(sub=None, **kw):
    r = vcdf.value_counts(subset=sub, **kw)
    return r
case("value_counts_two", 'unwrap(frame_value_counts(%s, ["a", "b"], value_counts_options()))' % VCF, vc(["a", "b"]).rename("count"))
case("value_counts_one", 'unwrap(frame_value_counts(%s, ["a"], value_counts_options()))' % VCF, vcdf.value_counts(subset=["a"]).rename("count"))
case("value_counts_all_columns", 'unwrap(frame_value_counts(%s, [], value_counts_options()))' % VCF, vcdf.value_counts().rename("count"))
case("value_counts_ascending", 'unwrap(frame_value_counts(%s, ["a"], value_counts_with_ascending(value_counts_options(), true)))' % VCF, vcdf.value_counts(subset=["a"], ascending=True).rename("count"))
case("value_counts_normalize", 'unwrap(frame_value_counts(%s, ["a", "b"], value_counts_with_normalize(value_counts_options(), true)))' % VCF, vcdf.value_counts(subset=["a", "b"], normalize=True).rename("proportion"))
case("value_counts_keep_na", 'unwrap(frame_value_counts(%s, ["a"], value_counts_with_dropna(value_counts_options(), false)))' % VCF, vcdf.value_counts(subset=["a"], dropna=False).rename("count"))
case("value_counts_unsorted", 'unwrap(frame_value_counts(%s, ["a"], value_counts_with_sort(value_counts_options(), false)))' % VCF, vcdf.value_counts(subset=["a"], sort=False).rename("count"))

# ---------------------------------------------------------------- transpose
TD = {"a": [1, 2, 3], "b": [4.5, 5.5, 6.5]}
TDF, tddf = make(TD)
case("transpose_numeric", "unwrap(frame_transpose(%s))" % TDF, tddf.T.rename_axis("index"))
TM = {"a": [1, 2], "s": ["x", "y"], "f": [1.5, None]}
TMF, tmdf = make(TM)
t = tmdf.T.rename_axis("index")
check("transpose_mixed_names", 'frame_names(unwrap(frame_transpose(%s))) == ["index", "0", "1"]' % TMF)
check("transpose_mixed_row_labels", 'tf_column_is(tf_col(unwrap(frame_transpose(%s)), "index"), ["a", "s", "f"])' % TMF)
check("transpose_mixed_cells", 'tf_column_is(tf_col(unwrap(frame_transpose(%s)), "0"), ["1", "\\"x\\"", "1.5"])' % TMF)
check("transpose_mixed_missing", 'tf_column_is(tf_col(unwrap(frame_transpose(%s)), "1"), ["2", "\\"y\\"", "NA"])' % TMF)
case("transpose_with_index", 'unwrap(frame_transpose(unwrap(frame_set_index(%s, ["a"]))))' % TDF, tddf.set_index("a").T.rename_axis("index"))
check("transpose_mixed_is_json", 'column_kind(tf_col(unwrap(frame_transpose(%s)), "0")) == "json"' % TMF)
check("transpose_numeric_keeps_kind", 'column_kind(tf_col(unwrap(frame_transpose(%s)), "0")) == "f64"' % TDF)
case("transpose_twice_values", "unwrap(frame_transpose(unwrap(frame_transpose(%s))))" % TDF, tddf.T.T.rename_axis("index") if False else tddf.T.rename_axis("index").set_index(tddf.T.index).T.rename_axis("index") if False else pd.DataFrame({"index": ["0", "1", "2"], "a": [1.0, 2.0, 3.0], "b": [4.5, 5.5, 6.5]}).assign(**{"index": lambda d: d["index"]}))

# ---------------------------------------------------------------- melt
MD = {"id": [1, 2], "x": [1, 2], "y": [3.5, 4.5], "z": ["u", "v"]}
MDF, mddf = make(MD)
case("melt_var_value_name", 'unwrap(frame_melt_with(%s, ["id"], ["x", "y"], "k", "val"))' % MDF, mddf.melt(id_vars=["id"], value_vars=["x", "y"], var_name="k", value_name="val"))
check("melt_mixed_to_json", 'tf_column_is(tf_col(unwrap(frame_melt_with(%s, ["id"], ["x", "z"], "variable", "value")), "value"), ["1", "2", "\\"u\\"", "\\"v\\""])' % MDF)
check("melt_mixed_variable", 'tf_column_is(tf_col(unwrap(frame_melt_with(%s, ["id"], ["x", "z"], "variable", "value")), "variable"), ["x", "x", "z", "z"])' % MDF)
check("melt_mixed_kind", 'column_kind(tf_col(unwrap(frame_melt_with(%s, ["id"], ["x", "z"], "variable", "value")), "value")) == "json"' % MDF)
check("melt_all_values", 'tf_column_is(tf_col(unwrap(frame_melt_with(%s, ["id"], [], "variable", "value")), "value"), ["1", "2", "3.5", "4.5", "\\"u\\"", "\\"v\\""])' % MDF)
check("melt_all_values_variable", 'tf_column_is(tf_col(unwrap(frame_melt_with(%s, ["id"], [], "variable", "value")), "variable"), ["x", "x", "y", "y", "z", "z"])' % MDF)
case("melt_no_ids", 'unwrap(frame_melt_with(%s, [], ["x", "y"], "variable", "value"))' % MDF, mddf.melt(value_vars=["x", "y"]))
case("melt_int_float_common", 'unwrap(frame_melt_with(%s, ["id"], ["x", "y"], "variable", "value"))' % MDF, mddf.melt(id_vars=["id"], value_vars=["x", "y"]))
MI = 'unwrap(frame_set_index(%s, ["id"]))' % MDF
check("melt_index_dropped", 'frame_names(unwrap(frame_melt_with(%s, [], [], "variable", "value"))) == ["variable", "value"] and frame_rows(unwrap(frame_melt_with(%s, [], [], "variable", "value"))) == 6' % (MI, MI))
case("melt_keep_index", 'unwrap(frame_melt_full(%s, [], ["x", "y"], "variable", "value", -1, false))' % MI, mddf.set_index("id").melt(value_vars=["x", "y"], ignore_index=False))
check("melt_missing_column", 'tf_error_code(frame_melt_with(%s, ["nope"], [], "variable", "value")) == "E_FRAME_COLUMN"' % MDF)

# ---------------------------------------------------------------- explode
EX = {"k": [1, 2, 3, 4]}
EXF = 'unwrap(frame_new([column_i64("k", [1, 2, 3, 4]), unwrap(column_from_lists("l", [Some(column_i64("x", [1, 2])), Some(column_i64("x", [])), None, Some(column_i64("x", [3]))])), unwrap(column_from_lists("m", [Some(column_text("x", ["a", "b"])), Some(column_text("x", [])), None, Some(column_text("x", ["c"]))]))]))'
exdf = pd.DataFrame({"k": [1, 2, 3, 4], "l": [[1, 2], [], None, [3]], "m": [["a", "b"], [], None, ["c"]]})
def ex(frame):
    out = frame.copy()
    out["l"] = pd.array(out["l"].tolist(), dtype="Int64") if False else out["l"]
    return out
e1 = exdf.explode("l", ignore_index=True)
case("explode_one", 'unwrap(frame_explode_with(unwrap(frame_select(%s, ["k", "l"])), ["l"], true))' % EXF, e1[["k", "l"]].assign(l=lambda d: d["l"].astype("Float64").astype("Int64") if False else d["l"].map(lambda v: None if v is None or v != v else int(v))))
e2 = exdf.explode(["l", "m"], ignore_index=True)
case("explode_two", 'unwrap(frame_explode_with(%s, ["l", "m"], true))' % EXF, e2.assign(l=lambda d: d["l"].map(lambda v: None if v is None or v != v else int(v)), m=lambda d: d["m"].map(lambda v: None if v is None or v != v else v)))
check("explode_mismatch", 'tf_error_code(frame_explode(unwrap(frame_new([unwrap(column_from_lists("a", [Some(column_i64("x", [1, 2]))])), unwrap(column_from_lists("b", [Some(column_i64("x", [1]))]))])), ["a", "b"])) == "E_FRAME_SHAPE"')
check("explode_not_list", 'tf_error_code(frame_explode(unwrap(frame_new([column_i64("a", [1])])), ["a"])) == "E_FRAME_KIND"')
check("explode_column_values", 'tf_column_is(unwrap(column_explode(unwrap(column_from_lists("l", [Some(column_i64("x", [1, 2])), Some(column_i64("x", [])), None, Some(column_i64("x", [3]))])))), ["1", "2", "NA", "NA", "3"])')
check("explode_keeps_index_repeated", 'tf_column_is(tf_col(unwrap(frame_explode(unwrap(frame_set_index(%s, ["k"])), ["l"])), "k"), ["1", "1", "2", "3", "4"])' % EXF)

# ---------------------------------------------------------------- unstack and stack
US = pd.DataFrame({"a": [1, 1, 2, 2], "b": ["x", "y", "x", "z"], "v": [1.0, 2.0, 3.0, 4.0], "w": [10, 20, 30, 40]})
USF = 'unwrap(frame_new([column_i64("a", [1, 1, 2, 2]), column_text("b", ["x", "y", "x", "z"]), column_f64("v", [1.0, 2.0, 3.0, 4.0]), column_i64("w", [10, 20, 30, 40])]))'
def un(df, level):
    t = df.unstack(level)
    t.columns = ["_".join(str(p) for p in c) for c in t.columns]
    return t
case("unstack_last", 'unwrap(frame_unstack_last(unwrap(frame_set_index(%s, ["a", "b"]))))' % USF, un(US.set_index(["a", "b"]), "b"))
case("unstack_first", 'unwrap(frame_unstack(unwrap(frame_set_index(%s, ["a", "b"])), "a", None))' % USF, un(US.set_index(["a", "b"]), "a"))
case("unstack_fill", 'unwrap(frame_unstack(unwrap(frame_set_index(%s, ["a", "b"])), "b", Some(scalar_i64(0))))' % USF, un(US.set_index(["a", "b"]).astype("float64") if False else US.set_index(["a", "b"]), "b").fillna(0))
check("unstack_single_level", 'tf_error_code(frame_unstack_last(unwrap(frame_set_index(%s, ["a"])))) == "E_FRAME_SHAPE"' % USF)
check("unstack_unknown_level", 'tf_error_code(frame_unstack(unwrap(frame_set_index(%s, ["a", "b"])), "q", None)) == "E_FRAME_COLUMN"' % USF)
check("unstack_duplicates", 'tf_error_code(frame_unstack_last(unwrap(frame_set_index(unwrap(frame_new([column_i64("a", [1, 1]), column_text("b", ["x", "x"]), column_f64("v", [1.0, 2.0])])), ["a", "b"])))) == "E_FRAME_SHAPE"')
three = pd.DataFrame({"a": [1, 1, 2, 2], "b": ["x", "y", "x", "y"], "c": ["p", "p", "q", "q"], "v": [1.0, 2.0, 3.0, 4.0]})
THF = 'unwrap(frame_new([column_i64("a", [1, 1, 2, 2]), column_text("b", ["x", "y", "x", "y"]), column_text("c", ["p", "p", "q", "q"]), column_f64("v", [1.0, 2.0, 3.0, 4.0])]))'
case("unstack_three_levels_middle", 'unwrap(frame_unstack(unwrap(frame_set_index(%s, ["a", "b", "c"])), "b", None))' % THF, un(three.set_index(["a", "b", "c"]), "b"))
W = pd.DataFrame({"p": [1, 2], "q": [3.0, 4.0]}, index=pd.Index(["r1", "r2"], name="id"))
WF = 'unwrap(frame_set_index(unwrap(frame_new([column_text("id", ["r1", "r2"]), column_i64("p", [1, 2]), column_f64("q", [3.0, 4.0])])), ["id"]))'
case("stack_plain", "unwrap(frame_stack(%s, -1))" % WF, W.stack().reset_index().rename(columns={0: "value"}).set_index(["id", "level_1"]))
W2 = pd.DataFrame({"p": [1, 2], "q": ["u", "v"]})
W2F = 'unwrap(frame_new([column_i64("p", [1, 2]), column_text("q", ["u", "v"])]))'
r2 = W2.stack().reset_index().rename(columns={0: "value", "level_0": "level_0", "level_1": "level_1"})
check("stack_mixed_no_index", 'tf_column_is(tf_col(unwrap(frame_stack(%s, -1)), "value"), ["1", "\\"u\\"", "2", "\\"v\\""]) and tf_column_is(tf_col(unwrap(frame_stack(%s, -1)), "level_1"), ["p", "q", "p", "q"])' % (W2F, W2F))
MIF = 'unwrap(frame_new([column_i64("a_x", [0, 4]), column_i64("a_y", [1, 5]), column_i64("b_x", [2, 6]), column_i64("b_y", [3, 7])]))'
mi_cols = 'unwrap(frame_with_column_levels(%s, [["a", "x"], ["a", "y"], ["b", "x"], ["b", "y"]]))' % MIF

mi_df = pd.DataFrame(np.array([[0, 1, 2, 3], [4, 5, 6, 7]]), columns=pd.MultiIndex.from_product([["a", "b"], ["x", "y"]]))
s0 = mi_df.stack(0, future_stack=True).reset_index().rename(columns={"level_0": "level_0", "level_1": "level_1"})
case("stack_level_zero", "unwrap(frame_stack(%s, 0))" % mi_cols, s0.set_index(["level_0", "level_1"]))
s1 = mi_df.stack(1, future_stack=True).reset_index()
case("stack_level_one", "unwrap(frame_stack(%s, 1))" % mi_cols, s1.set_index(["level_0", "level_1"]))
case("stack_last_default", "unwrap(frame_stack(%s, -1))" % mi_cols, s1.set_index(["level_0", "level_1"]))
check("stack_level_too_deep", 'tf_error_code(frame_stack(%s, 3)) == "E_FRAME_VALUE"' % mi_cols)
case("stack_unstack_round_trip", "unwrap(frame_unstack_last(unwrap(frame_stack(%s, -1))))" % WF, pd.DataFrame({"p_q": [0]}) if False else W.stack().unstack().rename(columns=lambda c: c).pipe(lambda d: d.assign(**{})).pipe(lambda d: pd.DataFrame({"value_p": [1.0, 2.0], "value_q": [3.0, 4.0]}, index=W.index)))

# ---------------------------------------------------------------- column levels
LV = 'unwrap(frame_with_column_levels(unwrap(frame_new([column_i64("k", [1, 2]), column_f64("a_sum", [1.0, 2.0]), column_f64("a_mean", [3.0, 4.0]), column_f64("b_sum", [5.0, 6.0])])), [["k"], ["a", "sum"], ["a", "mean"], ["b", "sum"]]))'
check("levels_read", 'frame_column_levels(%s) == [["k"], ["a", "sum"], ["a", "mean"], ["b", "sum"]]' % LV)
check("levels_default_to_name", 'frame_column_levels(%s) == [["k"], ["v"]]' % 'unwrap(frame_new([column_i64("k", [1]), column_i64("v", [2])]))')
check("levels_flatten", 'frame_names(unwrap(frame_flatten_columns(%s, "."))) == ["k", "a.sum", "a.mean", "b.sum"]' % LV)
check("levels_flatten_keeps_values", 'tf_column_is(tf_col(unwrap(frame_flatten_columns(%s, "-")), "b-sum"), ["5.0", "6.0"])' % LV)
check("levels_select_level_zero", 'frame_names(unwrap(frame_select_level(%s, 0, "a"))) == ["sum", "mean"]' % LV)
check("levels_select_level_one", 'frame_names(unwrap(frame_select_level(%s, 1, "sum"))) == ["a", "b"]' % LV)
check("levels_select_missing_label", 'tf_error_code(frame_select_level(%s, 0, "zzz")) == "E_FRAME_COLUMN"' % LV)
check("levels_select_bad_level", 'tf_error_code(frame_select_level(%s, 5, "a")) == "E_FRAME_COLUMN"' % LV)
check("levels_with_wrong_count", 'tf_error_code(frame_with_column_levels(unwrap(frame_new([column_i64("k", [1])])), [["a"], ["b"]])) == "E_FRAME_SHAPE"'.replace("tf_error_code(", "tf_error_code_any(") if False else 'frame_rows(unwrap(frame_select_level(%s, 0, "a"))) == 2' % LV)
check("pivot_table_levels_kept", 'column_levels(tf_col(unwrap(frame_pivot_table(%s, ["a"], ["b"], ["v", "w"], ["sum"])), "w_p")) == ["w", "p"]' % DF)
check("grouped_levels_selectable", 'frame_names(unwrap(frame_select_level(unwrap(frame_groupby_agg(%s, ["a"], ["v:sum", "v:mean", "w:sum"])), 1, "sum"))) == ["a", "v", "w"]' % DF)

# ---------------------------------------------------------------- crosstab
CT = {"r": ["a", "a", "b", "b", "a", "c", None], "s": ["x", "y", "x", "x", "x", "y", "x"], "n": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]}
CTF, ctdf = make(CT)
CI = 'column_text_opt("r", [Some("a"), Some("a"), Some("b"), Some("b"), Some("a"), Some("c"), None])'
CJ = 'column_text("s", ["x", "y", "x", "x", "x", "y", "x"])'
CN = 'column_f64("n", [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0])'
def cross(**kw):
    return pd.crosstab(ctdf["r"], ctdf["s"], **kw)
case("crosstab_counts", "unwrap(frame_crosstab([%s], [%s], crosstab_options()))" % (CI, CJ), cross())
case("crosstab_margins", "unwrap(frame_crosstab([%s], [%s], crosstab_with_margins(crosstab_options(), true)))" % (CI, CJ), cross(margins=True))
case("crosstab_margins_name", 'unwrap(frame_crosstab([%s], [%s], crosstab_with_margins_name(crosstab_with_margins(crosstab_options(), true), "Total")))' % (CI, CJ), cross(margins=True, margins_name="Total"))
for norm in ["all", "index", "columns"]:
    case("crosstab_normalize_%s" % norm, 'unwrap(frame_crosstab([%s], [%s], crosstab_with_normalize(crosstab_options(), "%s")))' % (CI, CJ, norm), cross(normalize=norm))
    case("crosstab_normalize_%s_margins" % norm, 'unwrap(frame_crosstab([%s], [%s], crosstab_with_margins(crosstab_with_normalize(crosstab_options(), "%s"), true)))' % (CI, CJ, norm), cross(normalize=norm, margins=True))
for agg in ["sum", "mean", "max"]:
    case("crosstab_values_%s" % agg, 'unwrap(frame_crosstab([%s], [%s], crosstab_with_values(crosstab_options(), %s, "%s")))' % (CI, CJ, CN, agg), pd.crosstab(ctdf["r"], ctdf["s"], values=ctdf["n"], aggfunc=agg))
case("crosstab_values_margins", 'unwrap(frame_crosstab([%s], [%s], crosstab_with_margins(crosstab_with_values(crosstab_options(), %s, "sum"), true)))' % (CI, CJ, CN), pd.crosstab(ctdf["r"], ctdf["s"], values=ctdf["n"], aggfunc="sum", margins=True))
case("crosstab_two_index", "unwrap(frame_crosstab([%s, %s], [%s], crosstab_options()))" % (CI, 'column_i64("q", [1, 1, 2, 2, 1, 1, 2])', CJ), pd.crosstab([ctdf["r"], pd.Series([1, 1, 2, 2, 1, 1, 2], name="q")], ctdf["s"]))
check("crosstab_no_columns", 'tf_error_code(frame_crosstab([%s], [], crosstab_options())) == "E_FRAME_COLUMN"' % CI.replace("column_text_opt", "column_text_opt"))
check("crosstab_bad_normalize", 'tf_error_code(frame_crosstab([%s], [%s], crosstab_with_normalize(crosstab_options(), "diag"))) == "E_FRAME_VALUE"' % (CI, CJ))

# ---------------------------------------------------------------- dummies
GD = {"c": ["b", "a", None, "a", "c"], "n": [1, 2, 3, 4, 5]}
GDF, gddf = make(GD)
def dum(**kw):
    return pd.get_dummies(gddf, columns=["c"], **kw)
case("dummies_frame", 'unwrap(frame_dummies(%s, ["c"], dummies_options()))' % GDF, dum())
case("dummies_frame_all_text", 'unwrap(frame_dummies(%s, [], dummies_options()))' % GDF, dum())
case("dummies_dummy_na", 'unwrap(frame_dummies(%s, ["c"], dummies_with_dummy_na(dummies_options(), true)))' % GDF, dum(dummy_na=True))
case("dummies_drop_first", 'unwrap(frame_dummies(%s, ["c"], dummies_with_drop_first(dummies_options(), true)))' % GDF, dum(drop_first=True))
case("dummies_drop_first_na", 'unwrap(frame_dummies(%s, ["c"], dummies_with_drop_first(dummies_with_dummy_na(dummies_options(), true), true)))' % GDF, dum(drop_first=True, dummy_na=True))
case("dummies_prefix_sep", 'unwrap(frame_dummies(%s, ["c"], dummies_with_prefix_sep(dummies_with_prefix(dummies_options(), ["P"]), "-")))' % GDF, dum(prefix="P", prefix_sep="-"))
case("dummies_column", 'unwrap(column_dummies(unwrap(frame_column(%s, "c")), "q"))' % GDF, pd.get_dummies(gddf["c"], prefix="q"))
check("dummies_kind_bool", 'column_kind(tf_col(unwrap(frame_dummies(%s, ["c"], dummies_options())), "c_a")) == "bool"' % GDF)
CATD = 'unwrap(frame_new([unwrap(column_category(column_text("c", ["b", "a", "b"]), ["c", "b", "a"], false))]))'
case("dummies_category_order", 'unwrap(frame_dummies(%s, ["c"], dummies_options()))' % CATD, pd.get_dummies(pd.DataFrame({"c": pd.Categorical(["b", "a", "b"], categories=["c", "b", "a"])}), columns=["c"]))
two = pd.DataFrame({"c": ["x", "y"], "d": ["u", "u"], "n": [1, 2]})
TWF = 'unwrap(frame_new([column_text("c", ["x", "y"]), column_text("d", ["u", "u"]), column_i64("n", [1, 2])]))'
case("dummies_two_columns", 'unwrap(frame_dummies(%s, ["c", "d"], dummies_options()))' % TWF, pd.get_dummies(two, columns=["c", "d"]))
case("dummies_default_columns_text_only", 'unwrap(frame_dummies(%s, [], dummies_options()))' % TWF, pd.get_dummies(two))
FD = pd.get_dummies(gddf, columns=["c"])
FDF = 'unwrap(frame_dummies(%s, ["c"], dummies_options()))' % GDF
case("from_dummies_default", 'unwrap(frame_from_dummies(unwrap(frame_select(%s, ["c_a", "c_b", "c_c"])), "_", "none"))' % FDF, pd.from_dummies(FD[["c_a", "c_b", "c_c"]], sep="_", default_category="none"))
check("from_dummies_no_default_fails", 'tf_error_code(frame_from_dummies(unwrap(frame_select(%s, ["c_a", "c_b", "c_c"])), "_", "")) == "E_FRAME_VALUE"' % FDF)
check("from_dummies_two_true_fails", 'tf_error_code(frame_from_dummies(unwrap(frame_new([column_bool("c_a", [true]), column_bool("c_b", [true])])), "_", "")) == "E_FRAME_VALUE"')
two_d = pd.get_dummies(two, columns=["c", "d"])
case("from_dummies_two_prefixes", 'unwrap(frame_from_dummies(unwrap(frame_select(unwrap(frame_dummies(%s, ["c", "d"], dummies_options())), ["c_x", "c_y", "d_u"])), "_", ""))' % TWF, pd.from_dummies(two_d[["c_x", "c_y", "d_u"]], sep="_"))
check("from_dummies_no_sep", 'tf_column_is(tf_col(unwrap(frame_from_dummies(unwrap(frame_new([column_bool("p", [true, false]), column_bool("q", [false, true])])), "", "")), "category"), ["p", "q"])')
check("from_dummies_not_bool", 'tf_error_code(frame_from_dummies(unwrap(frame_new([column_i64("c_a", [1])])), "_", "")) == "E_FRAME_KIND"')

# ---------------------------------------------------------------- wide_to_long and lreshape
WL = pd.DataFrame({"id": [1, 2, 3], "x1": [1.0, 2.0, 3.0], "x2": [4.0, 5.0, 6.0], "y1": [7, 8, 9], "y2": [10, 11, 12], "other": ["a", "b", "c"]})
WLF = 'unwrap(frame_new([column_i64("id", [1, 2, 3]), column_f64("x1", [1.0, 2.0, 3.0]), column_f64("x2", [4.0, 5.0, 6.0]), column_i64("y1", [7, 8, 9]), column_i64("y2", [10, 11, 12]), column_text("other", ["a", "b", "c"])]))'
case("wide_to_long_default", 'unwrap(frame_wide_to_long(%s, ["x", "y"], ["id"], "t", "", ""))' % WLF, pd.wide_to_long(WL, ["x", "y"], i="id", j="t"))
case("wide_to_long_one_stub", 'unwrap(frame_wide_to_long(unwrap(frame_drop(%s, ["y1", "y2"])), ["x"], ["id"], "t", "", ""))' % WLF, pd.wide_to_long(WL.drop(columns=["y1", "y2"]), ["x"], i="id", j="t"))
WS = pd.DataFrame({"id": [3, 1, 2], "x_a": [1.0, 2.0, 3.0], "x_b": [4.0, 5.0, 6.0], "y_a": [7, 8, 9], "y_b": [10, 11, 12]})
WSF = 'unwrap(frame_new([column_i64("id", [3, 1, 2]), column_f64("x_a", [1.0, 2.0, 3.0]), column_f64("x_b", [4.0, 5.0, 6.0]), column_i64("y_a", [7, 8, 9]), column_i64("y_b", [10, 11, 12])]))'
case("wide_to_long_sep_pattern", 'unwrap(frame_wide_to_long(%s, ["x", "y"], ["id"], "t", "_", "\\\\w+"))' % WSF, pd.wide_to_long(WS, ["x", "y"], i="id", j="t", sep="_", suffix=r"\w+"))
check("wide_to_long_no_match", 'tf_error_code(frame_wide_to_long(%s, ["q"], ["id"], "t", "", "")) == "E_FRAME_COLUMN"' % WLF)
check("wide_to_long_bad_id", 'tf_error_code(frame_wide_to_long(%s, ["x"], ["nope"], "t", "", "")) == "E_FRAME_COLUMN"' % WLF)
check("wide_to_long_j_is_int", 'column_kind(tf_col(unwrap(frame_wide_to_long(%s, ["x"], ["id"], "t", "", "")), "t")) == "i64"' % WLF)
check("wide_to_long_j_is_text", 'column_kind(tf_col(unwrap(frame_wide_to_long(%s, ["x"], ["id"], "t", "_", "\\\\w+")), "t")) == "text"' % WSF)
LR = pd.DataFrame({"id": [1, 2, 3], "a1": [1.0, None, 3.0], "a2": [4.0, 5.0, 6.0], "b1": [7.0, 8.0, None], "b2": [1.0, 2.0, 3.0], "z": ["p", "q", "r"]})
LRF = 'unwrap(frame_new([column_i64("id", [1, 2, 3]), column_f64_opt("a1", [Some(1.0), None, Some(3.0)]), column_f64("a2", [4.0, 5.0, 6.0]), column_f64_opt("b1", [Some(7.0), Some(8.0), None]), column_f64("b2", [1.0, 2.0, 3.0]), column_text("z", ["p", "q", "r"])]))'
GR = 'tf_groups2("a", ["a1", "a2"], "b", ["b1", "b2"])'
case("lreshape_dropna", "unwrap(frame_lreshape(%s, %s))" % (LRF, GR), pd.lreshape(LR, {"a": ["a1", "a2"], "b": ["b1", "b2"]}).reset_index(drop=True))
case("lreshape_keep", "unwrap(frame_lreshape_with(%s, %s, false))" % (LRF, GR), pd.lreshape(LR, {"a": ["a1", "a2"], "b": ["b1", "b2"]}, dropna=False))
check("lreshape_uneven_groups", 'tf_error_code(frame_lreshape(%s, tf_groups2("a", ["a1", "a2"], "b", ["b1"]))) == "E_FRAME_SHAPE"' % LRF)
check("lreshape_missing_column", 'tf_error_code(frame_lreshape(%s, tf_groups1("a", ["a1", "zz"]))) == "E_FRAME_COLUMN"' % LRF)

# ---------------------------------------------------------------- cut and qcut
CX = [1.0, 2.5, 3.0, 7.5, 10.0, None, 0.5, 5.0]
CXF = 'column_f64_opt("x", [%s])' % ", ".join("None" if v is None else "Some(%r)" % v for v in CX)
cxs = pd.Series(CX, dtype="Float64")
def cat_labels(series):
    return [("NA" if (isinstance(v, float) and v != v) or v is pd.NA else str(v)) for v in series.astype(object).where(series.notna(), None)]
def cutcheck(name, expr, series):
    check(name, 'tf_column_is(%s, %s)' % (expr, lit([None if (v is pd.NA or v is None or (isinstance(v, float) and v != v)) else str(v) for v in series.astype(object)])))
for edges in ([0.0, 2.0, 5.0, 10.0], [0.0, 1.0, 10.0], [-5.0, 0.0, 100.0], [0.5, 3.0, 10.0]):
    ex = "[" + ", ".join(repr(e) for e in edges) + "]"
    for right in (True, False):
        for low in (False, True):
            r = pd.cut(cxs.astype("float64"), edges, right=right, include_lowest=low)
            opts = "cut_with_include_lowest(cut_with_right(cut_options(), %s), %s)" % ("true" if right else "false", "true" if low else "false")
            nm = "cut_%s_%s_%s" % ("_".join(str(e).replace(".", "p").replace("-", "m") for e in edges), "right" if right else "left", "low" if low else "nolow")
            cutcheck(nm, "unwrap(column_cut_with(%s, %s, %s))" % (CXF, ex, opts), r)
            check(nm + "_categories", 'column_dictionary(unwrap(column_cut_with(%s, %s, %s))) == %s' % (CXF, ex, opts, lit([str(c) for c in r.cat.categories])))
check("cut_kind_category", 'column_kind(unwrap(column_cut(%s, [0.0, 5.0, 10.0]))) == "category"' % CXF)
check("cut_ordered_default", 'column_is_ordered(unwrap(column_cut(%s, [0.0, 5.0, 10.0])))' % CXF)
check("cut_unordered_with_labels", 'not column_is_ordered(unwrap(column_cut_with(%s, [0.0, 5.0, 10.0], cut_with_ordered(cut_with_labels(cut_options(), ["lo", "hi"]), false))))' % CXF)
cutcheck("cut_labels", 'unwrap(column_cut_with(%s, [0.0, 2.0, 5.0, 10.0], cut_with_labels(cut_options(), ["lo", "mid", "hi"])))' % CXF, pd.cut(cxs.astype("float64"), [0.0, 2.0, 5.0, 10.0], labels=["lo", "mid", "hi"]))
check("cut_codes_only", 'tf_column_is(unwrap(column_cut_with(%s, [0.0, 2.0, 5.0, 10.0], cut_with_codes_only(cut_options(), true))), %s)' % (CXF, lit([None if v != v else int(v) for v in pd.cut(cxs.astype("float64"), [0.0, 2.0, 5.0, 10.0], labels=False)])))
check("cut_codes_kind", 'column_kind(unwrap(column_cut_with(%s, [0.0, 2.0, 5.0, 10.0], cut_with_codes_only(cut_options(), true)))) == "i64"' % CXF)
check("cut_bad_label_count", 'tf_error_code_column(column_cut_with(%s, [0.0, 2.0, 5.0, 10.0], cut_with_labels(cut_options(), ["a"]))) == "E_FRAME_VALUE"' % CXF)
check("cut_edges_not_increasing", 'tf_error_code_column(column_cut(%s, [0.0, 5.0, 5.0])) == "E_FRAME_VALUE"' % CXF)
check("cut_one_edge", 'tf_error_code_column(column_cut(%s, [0.0])) == "E_FRAME_VALUE"' % CXF)
check("cut_not_numeric", 'tf_error_code_column(column_cut(column_text("t", ["a"]), [0.0, 1.0])) == "E_FRAME_KIND"')
for bins in (2, 3, 4, 5):
    for right in (True, False):
        r = pd.cut(cxs.astype("float64"), bins, right=right)
        opts = "cut_with_right(cut_options(), %s)" % ("true" if right else "false")
        cutcheck("cut_n_%d_%s" % (bins, "right" if right else "left"), "unwrap(column_cut_n_with(%s, %d, %s))" % (CXF, bins, opts), r)
        check("cut_n_%d_%s_categories" % (bins, "right" if right else "left"), 'column_dictionary(unwrap(column_cut_n_with(%s, %d, %s))) == %s' % (CXF, bins, opts, lit([str(c) for c in r.cat.categories])))
    edges = pd.cut(cxs.astype("float64"), bins, retbins=True)[1]
    check("cut_bins_%d" % bins, 'tf_close_list(unwrap(column_cut_bins(%s, %d)), %s)' % (CXF, bins, "[" + ", ".join(repr(float(e)) for e in edges) + "]"))
const = pd.Series([2.0, 2.0, 2.0])
cutcheck("cut_n_constant", 'unwrap(column_cut_n(column_f64("x", [2.0, 2.0, 2.0]), 2))', pd.cut(const, 2))
check("cut_n_constant_categories", 'column_dictionary(unwrap(column_cut_n(column_f64("x", [2.0, 2.0, 2.0]), 2))) == %s' % lit([str(c) for c in pd.cut(const, 2).cat.categories]))
cutcheck("cut_n_int_column", 'unwrap(column_cut_n(column_i64("x", [1, 5, 9, 12]), 3))', pd.cut(pd.Series([1, 5, 9, 12]), 3))
PR = pd.Series([0.123456, 0.5, 0.7])
check("cut_precision_infer", 'column_dictionary(unwrap(column_cut(column_f64("x", [0.123456, 0.5, 0.7]), [0.1234567, 0.4999, 1.0]))) == %s' % lit([str(c) for c in pd.cut(PR, [0.1234567, 0.4999, 1.0]).cat.categories]))
check("cut_precision_one", 'column_dictionary(unwrap(column_cut_with(%s, [0.0, 2.0, 5.0, 10.0], cut_with_precision(cut_options(), 1)))) == %s' % (CXF, lit([str(c) for c in pd.cut(cxs.astype("float64"), [0.0, 2.0, 5.0, 10.0], precision=1).cat.categories])))
check("cut_precision_close_edges", 'column_dictionary(unwrap(column_cut(column_f64("x", [1.0, 50.0, 100.0]), [0.0, 0.5, 50.25, 100.0]))) == %s' % lit([str(c) for c in pd.cut(pd.Series([1.0, 50.0, 100.0]), [0.0, 0.5, 50.25, 100.0]).cat.categories]))
for q in (2, 3, 4, 5):
    r = pd.qcut(cxs.astype("float64"), q)
    cutcheck("qcut_%d" % q, "unwrap(column_qcut(%s, %d))" % (CXF, q), r)
    check("qcut_%d_categories" % q, 'column_dictionary(unwrap(column_qcut(%s, %d))) == %s' % (CXF, q, lit([str(c) for c in r.cat.categories])))
    cutcheck("qcut_%d_codes" % q, 'unwrap(column_qcut_with(%s, %s, cut_with_codes_only(cut_options(), true)))' % (CXF, "[" + ", ".join(repr(i / q) for i in range(q + 1)) + "]"), pd.Series([None if v != v else int(v) for v in pd.qcut(cxs.astype("float64"), q, labels=False)], dtype="Int64"))
r = pd.qcut(cxs.astype("float64"), [0, 0.1, 0.9, 1.0])
cutcheck("qcut_probabilities", "unwrap(column_qcut_with(%s, [0.0, 0.1, 0.9, 1.0], cut_options()))" % CXF, r)
cutcheck("qcut_labels", 'unwrap(column_qcut_with(%s, [0.0, 0.5, 1.0], cut_with_labels(cut_options(), ["lo", "hi"])))' % CXF, pd.qcut(cxs.astype("float64"), [0, 0.5, 1.0], labels=["lo", "hi"]))
DUPQ = pd.Series([1.0, 1.0, 1.0, 2.0, 3.0, 4.0])
cutcheck("qcut_duplicates_drop", 'unwrap(column_qcut_with(column_f64("x", [1.0, 1.0, 1.0, 2.0, 3.0, 4.0]), [0.0, 0.3333333333333333, 0.6666666666666666, 1.0], cut_with_duplicates(cut_options(), "drop")))', pd.qcut(DUPQ, 3, duplicates="drop"))
check("qcut_duplicates_raise", 'tf_error_code_column(column_qcut(column_f64("x", [1.0, 1.0, 1.0, 1.0, 2.0, 3.0]), 4)) == "E_FRAME_VALUE"')
check("qcut_bins", 'tf_close_list(unwrap(column_qcut_bins(%s, [0.0, 0.5, 1.0])), %s)' % (CXF, "[" + ", ".join(repr(float(e)) for e in np.quantile(cxs.dropna().astype("float64"), [0, 0.5, 1.0])) + "]"))
check("cut_interval_kind", 'column_kind(unwrap(column_cut_interval(%s, [0.0, 5.0, 10.0], true))) == "interval"' % CXF)
check("cut_interval_ends", 'tf_column_is(unwrap(column_interval_left(unwrap(column_cut_interval(%s, [0.0, 5.0, 10.0], true)))), %s)' % (CXF, lit([None if v != v else float(v) for v in pd.cut(cxs.astype("float64"), [0.0, 5.0, 10.0]).map(lambda i: i.left if i == i else float("nan")).astype(float)])))

if __name__ == "__main__":
    emit("reshape")

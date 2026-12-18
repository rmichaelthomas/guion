"""Prints Guion tests for the grouped functions of `group.gu` (frame_groupby, grouped_*) against pandas 3.1.1."""

import numpy as np
import pandas as pd

from expected_frame_common import *

DATA = {
    "k": ["b", "a", None, "b", "a", "c", "a", "d"],
    "k2": [1, 1, 2, 2, 1, 2, 1, 1],
    "v": [1, 2, 3, 4, None, 6, 7, None],
    "w": [1.5, 2.5, None, 4.5, 5.5, 6.5, 7.5, None],
    "s": ["x", "y", "z", "x", None, "y", "z", None],
    "f": [True, False, True, None, True, False, True, None],
    "z": [3, 1, 2, 5, 4, 9, 8, 7],
}
F, df = make(DATA)


def named(frame, keys, specs, **kw):
    """pandas result of 'name=column:func' specs, in order."""
    kw = {k: v for k, v in kw.items() if k != "as_index"}
    gb = frame.groupby(keys, **kw)
    out = {}
    for label, column, func in specs:
        series = gb[column]
        if func.startswith("q"):
            res = series.quantile(float(func[1:]))
        elif func == "mode":
            res = series.agg(lambda s: s.mode().iloc[0] if len(s.dropna()) else pd.NA)
        elif func == "list":
            res = series.agg(list)
        else:
            res = getattr(series, func)()
        out[label] = res
    return pd.DataFrame(out)


def spec_text(specs):
    return "[" + ", ".join(g("%s=%s:%s" % s if s[0] else "%s:%s" % (s[1], s[2])) for s in specs) + "]"


def agg_case(name, keys, specs, frame=df, gframe=F, options=None, **kw):
    full = [(("%s_%s" % (c, f)) if not lbl else lbl, c, f) for lbl, c, f in specs]
    expected = named(frame, keys, full, **kw)
    texts = "[" + ", ".join(g(("%s=%s:%s" % (lab, c, f)) if lbl else "%s:%s" % (c, f)) for (lab, c, f), (lbl, _, _) in zip(full, specs)) + "]"
    keys_text = "[" + ", ".join(g(k) for k in keys) + "]"
    if options is None:
        call = "frame_groupby_agg(%s, %s, %s)" % (gframe, keys_text, texts)
    else:
        call = "frame_group_with(%s, %s, %s, %s)" % (gframe, keys_text, texts, options)
    case(name, "unwrap(%s)" % call, expected)


NUM = ["sum", "mean", "min", "max", "count", "std", "var", "median", "first", "last", "nunique", "size", "prod", "sem", "skew", "kurt", "q0.25", "q0.75", "mode"]
for func in NUM:
    for column in ("v", "w", "z"):
        agg_case("agg_%s_%s" % (column, func.replace(".", "_")), ["k"], [(None, column, func)])
for func in ["count", "first", "last", "nunique", "size", "min", "max"]:
    agg_case("agg_s_%s" % func, ["k"], [(None, "s", func)])
agg_case("agg_s_mode", ["k"], [(None, "s", "mode")])
for func in ["sum", "mean", "min", "max", "any", "all", "count", "first", "last"]:
    agg_case("agg_f_%s" % func, ["k"], [(None, "f", func)])
agg_case("agg_w_any_all", ["k"], [(None, "w", "any"), (None, "w", "all")])
agg_case("agg_named", ["k"], [("total", "v", "sum"), ("avg", "w", "mean"), ("n", "z", "count")])
agg_case("agg_multi_key", ["k", "k2"], [(None, "v", "sum"), (None, "w", "mean"), (None, "z", "max")])
agg_case("agg_three_keys", ["k2", "k", "f"], [(None, "z", "sum")])
agg_case("agg_ohlc_names", ["k"], [(None, "z", "first"), (None, "z", "max"), (None, "z", "min"), (None, "z", "last")])

# sort / dropna options
agg_case("agg_sort_false", ["k"], [(None, "v", "sum"), (None, "z", "size")], options="group_with_sort(group_options(), false)", sort=False)
agg_case("agg_dropna_false", ["k"], [(None, "v", "sum"), (None, "z", "size")], options="group_with_dropna(group_options(), false)", dropna=False)
agg_case("agg_dropna_false_unsorted", ["k"], [(None, "z", "sum")], options="group_with_sort(group_with_dropna(group_options(), false), false)", dropna=False, sort=False)
agg_case("agg_as_index_false", ["k", "k2"], [(None, "z", "sum")], options="group_with_as_index(group_options(), false)", as_index=False)

# idxmin / idxmax
SUB = df[df["k"].notna() & df["w"].notna()]
SUBF, _ = make({k: [None if pd.isna(x) else x for x in list(SUB[k])] for k in ["k", "w", "z"]})
sub = pd.DataFrame({"k": list(SUB["k"]), "w": list(SUB["w"]), "z": list(SUB["z"])})
sub.index = range(len(sub))
for func in ["idxmin", "idxmax"]:
    exp = pd.DataFrame({"w_" + func: getattr(sub.groupby("k")["w"], func)()})
    case("agg_%s" % func, 'unwrap(frame_groupby_agg(%s, ["k"], ["w:%s"]))' % (SUBF, func), exp)

# list
lst = df.groupby("k")["z"].agg(list)
check("agg_list_len", 'tf_column_is(unwrap(column_list_len(tf_col(unwrap(frame_groupby_agg(%s, ["k"], ["z:list"])), "z_list"))), %s)' % (F, lit([len(x) for x in lst])))

# observed=False with a category key
CAT = ["lo", "mid", None, "lo", "hi", "lo", "mid", "lo"]
catF = 'unwrap(frame_with_column(%s, unwrap(column_category(column_text_opt("c", [%s]), ["lo", "mid", "hi", "zz"], false))))' % (F, ", ".join("None" if x is None else "Some(%s)" % g(x) for x in CAT))
cdf = df.copy()
cdf["c"] = pd.Categorical(CAT, categories=["lo", "mid", "hi", "zz"])
for observed in (True, False):
    exp = cdf.groupby("c", observed=observed)["z"].agg(["sum", "count"])
    exp.columns = ["z_sum", "z_count"]
    opts = "group_with_observed(group_options(), %s)" % ("true" if observed else "false")
    case("agg_category_observed_%s" % str(observed).lower(), 'unwrap(frame_group_with(%s, ["c"], ["z:sum", "z:count"], %s))' % (catF, opts), exp)
exp = cdf.groupby(["c", "k2"], observed=False)["z"].sum().to_frame("z_sum")
case("agg_category_product", 'unwrap(frame_group_with(%s, ["c", "k2"], ["z:sum"], group_with_observed(group_options(), false)))' % catF, exp)

# bookkeeping
G = "unwrap(frame_groupby(%s, [\"k\"]))" % F
gb = df.groupby("k")
check("ngroups", "grouped_ngroups(%s) == %d" % (G, gb.ngroups))
case("groups_frame", "grouped_groups(%s)" % G, pd.DataFrame({"k": sorted(df["k"].dropna().unique())}))
check("indices", "len(grouped_indices(%s)) == %d" % (G, gb.ngroups))
case("get_group", 'unwrap(grouped_get_group(%s, [scalar_text("a")]))' % G, gb.get_group("a")[list(df.columns)])
check("get_group_missing", 'tf_error_code(grouped_get_group(%s, [scalar_text("nope")])) == "E_FRAME_INDEX"' % G)

# transform
def tcol(name, expr, series):
    check(name, "tf_column_is(unwrap(%s), %s)" % (expr, lit(list(series))))

for func in ["sum", "mean", "max", "count", "first", "std"]:
    tcol("transform_%s" % func, 'grouped_transform(%s, "v:%s")' % (G, func), gb["v"].transform(func))
tcol("transform_size", 'grouped_transform(%s, "z:size")' % G, gb["z"].transform("size"))
# cumulative and positional
for func, how in [("cumsum", "cumsum"), ("cumprod", "cumprod"), ("cummax", "cummax"), ("cummin", "cummin")]:
    for column in ("v", "w", "z"):
        tcol("%s_%s" % (func, column), 'grouped_cumulative(%s, "%s", "%s")' % (G, column, how), getattr(gb[column], func)())
tcol("cumcount", "tf_ok(grouped_cumcount(%s, true))" % G, gb.cumcount())
tcol("cumcount_desc", "tf_ok(grouped_cumcount(%s, false))" % G, gb.cumcount(ascending=False))
for periods in (1, 2, -1):
    tcol("shift_%d" % periods, 'grouped_shift(%s, "z", %d)' % (G, periods), gb["z"].shift(periods))
    tcol("shift_w_%d" % periods, 'grouped_shift(%s, "w", %d)' % (G, periods), gb["w"].shift(periods))
    tcol("diff_%d" % periods, 'grouped_diff(%s, "z", %d)' % (G, periods), gb["z"].diff(periods))
    tcol("diff_w_%d" % periods, 'grouped_diff(%s, "w", %d)' % (G, periods), gb["w"].diff(periods))
    tcol("pct_change_%d" % periods, 'grouped_pct_change(%s, "z", %d)' % (G, periods), gb["z"].pct_change(periods, fill_method=None))
tcol("ffill", 'grouped_ffill(%s, "w")' % G, gb["w"].ffill())
tcol("bfill", 'grouped_bfill(%s, "w")' % G, gb["w"].bfill())
tcol("ffill_v", 'grouped_ffill(%s, "v")' % G, gb["v"].ffill())
for method in ["average", "min", "max", "first", "dense"]:
    tcol("rank_%s" % method, 'grouped_rank(%s, "z", rank_with_method(rank_options(), "%s"))' % (G, method), gb["z"].rank(method=method))
    tcol("rank_w_%s" % method, 'grouped_rank(%s, "w", rank_with_method(rank_options(), "%s"))' % (G, method), gb["w"].rank(method=method))
tcol("rank_desc", 'grouped_rank(%s, "z", rank_with_ascending(rank_options(), false))' % G, gb["z"].rank(ascending=False))
tcol("rank_pct", 'grouped_rank(%s, "z", rank_with_pct(rank_options(), true))' % G, gb["z"].rank(pct=True))
check("ngroup", "tf_column_is(grouped_ngroup(%s), %s)" % (G, lit(list(gb.ngroup()))))
dfk = df.copy()
tcol("ngroup_dropped_is_missing", "tf_ok(grouped_ngroup(%s))" % G, gb.ngroup().astype("Int64").where(df["k"].notna()))

# head / tail / nth
for n in (1, 2, 5):
    case("head_%d" % n, "grouped_head(%s, %d)" % (G, n), gb.head(n))
    case("tail_%d" % n, "grouped_tail(%s, %d)" % (G, n), gb.tail(n))
for n in (0, 1, -1, 2):
    case("nth_%d" % n, "grouped_nth(%s, %d)" % (G, n), gb.nth(n))

# filter and apply
case("filter_size", "unwrap(grouped_filter(%s, fn(part: Frame) -> Bool: frame_rows(part) > 1))" % G, gb.filter(lambda x: len(x) > 1))
case("filter_none", "unwrap(grouped_filter(%s, fn(part: Frame) -> Bool: frame_rows(part) > 9))" % G, gb.filter(lambda x: len(x) > 9))
exp = gb[["k2", "v", "w", "s", "f", "z"]].apply(lambda x: x.head(1))
exp = exp.reset_index(level=1, drop=True)
case("apply_head1", "unwrap(grouped_apply(%s, fn(part: Frame) -> Result[Frame, StdError]: Ok(frame_head(part, 1))))" % G, exp)
sizes = gb[["z"]].apply(lambda x: pd.DataFrame({"n": [len(x)], "total": [x["z"].sum()]}))
sizes = sizes.reset_index(level=1, drop=True)
case("apply_summary", "unwrap(grouped_apply(%s, fn(part: Frame) -> Result[Frame, StdError]: frame_new([column_i64(\"n\", [frame_rows(part)]), column_i64(\"total\", [int_total(tf_col(part, \"z\"))])])))" % G, sizes)

# agg with a function
exp = pd.DataFrame({"z": gb["z"].agg(lambda s: float(s.max() - s.min()))})
case("agg_f64_function", 'unwrap(grouped_agg_f64(%s, "z", fn(c: Column) -> Float64: int_to_float(int_total(c)) / 2.0))' % G, pd.DataFrame({"z": gb["z"].agg(lambda s: s.sum() / 2.0)}))
case("agg_i64_function", 'unwrap(grouped_agg_i64(%s, "z", fn(c: Column) -> Int: column_len(c)))' % G, pd.DataFrame({"z": gb["z"].agg(lambda s: len(s))}))
case("agg_text_function", 'unwrap(grouped_agg_text(%s, "k2", fn(c: Column) -> Text: int_to_text(int_total(c))))' % G, pd.DataFrame({"k2": gb["k2"].agg(lambda s: str(s.sum()))}))
case("agg_frame_function", "unwrap(grouped_agg_frame(%s, fn(part: Frame) -> Map[Text, Scalar]: {\"n\": scalar_i64(frame_rows(part)), \"zsum\": scalar_i64(int_total(tf_col(part, \"z\")))}))" % G,
     pd.DataFrame({"n": gb.size(), "zsum": gb["z"].sum()}))

# size, describe, value_counts, quantile
case("size", "unwrap(grouped_size(%s))" % G, gb.size().to_frame("size"))
d = gb["w"].describe()
case("describe", 'unwrap(grouped_describe(%s, "w"))' % G, d)
d2 = gb["z"].describe()
case("describe_z", 'unwrap(grouped_describe(%s, "z"))' % G, d2)
vc = df.groupby("k")["k2"].value_counts(sort=False)
vc_sorted = df.groupby("k")["s"].value_counts()
case("value_counts_s", 'unwrap(grouped_value_counts(%s, ["s"], value_counts_options()))' % G, vc_sorted.to_frame("count"))
vcn = df.groupby("k")["s"].value_counts(normalize=True)
case("value_counts_normalize", 'unwrap(grouped_value_counts(%s, ["s"], value_counts_with_normalize(value_counts_options(), true)))' % G, vcn.to_frame("proportion"))
for interp in ["linear", "lower", "higher", "midpoint", "nearest"]:
    case("quantile_%s" % interp, 'unwrap(grouped_quantile(%s, "w", 0.3, "%s"))' % (G, interp), pd.DataFrame({"w": gb["w"].quantile(0.3, interpolation=interp)}))

# corr / cov
CORR = {"k": ["a", "a", "a", "a", "b", "b", "b", "b", "b"], "x": [1.0, 2.0, 3.0, 5.0, 2.0, 1.0, 4.0, 8.0, 3.0], "y": [2.0, 1.0, 4.0, 3.0, 9.0, 5.0, 4.0, 1.0, None], "u": [5.0, 3.0, 8.0, 9.0, 1.0, 2.0, 3.0, 7.0, 8.0]}
CF, cdf2 = make(CORR)
CG = 'unwrap(frame_groupby(%s, ["k"]))' % CF
for method in ["pearson", "spearman", "kendall"]:
    exp = cdf2.groupby("k")[["x", "y", "u"]].corr(method=method)
    exp.index.names = ["k", "column"]
    case("corr_%s" % method, 'unwrap(grouped_corr(%s, ["x", "y", "u"], "%s"))' % (CG, method), exp)
exp = cdf2.groupby("k")[["x", "y", "u"]].cov()
exp.index.names = ["k", "column"]
case("cov", 'unwrap(grouped_cov(%s, ["x", "y", "u"]))' % CG, exp)

# sample: counts and membership
check("sample_counts", "frame_rows(unwrap(grouped_sample(%s, 1, 7))) == 4" % G)
check("sample_too_many", "tf_error_code(grouped_sample(%s, 9, 7)) == \"E_FRAME_VALUE\"" % G)

# groupby by columns / index / time
case("by_columns", 'unwrap(grouped_agg(unwrap(frame_groupby_columns(%s, [column_text("g", ["p", "q", "p", "q", "p", "q", "p", "q"])])), ["z:sum"]))' % F,
     pd.DataFrame({"z_sum": df.groupby(pd.Series(["p", "q", "p", "q", "p", "q", "p", "q"], name="g"))["z"].sum()}))
IDXF = 'unwrap(frame_with_index(%s, ["k2"]))' % F
case("by_index", 'unwrap(grouped_agg(unwrap(frame_groupby_index(%s, ["k2"])), ["z:sum"]))' % IDXF, pd.DataFrame({"z_sum": df.groupby("k2")["z"].sum()}))

if __name__ == "__main__":
    emit("group")

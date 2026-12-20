"""Prints Guion tests for `stats.gu` against pandas 3.1.1. Run:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_stats.py > /tmp/stats_tests.gu
"""

import decimal

import numpy as np
import pandas as pd
import pyarrow as pa

from expected_rank import KINDS


def g(v):
    return '"' + str(v) + '"'

CASES = []


DATE = False


def shown(v):
    if v is None or v is pd.NA or v is pd.NaT or (isinstance(v, float) and v != v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return "true" if v else "false"
    if isinstance(v, pd.Timestamp):
        return str(v.date()) if DATE else v.strftime("%Y-%m-%d %H:%M:%S")
    if isinstance(v, (int, np.integer)):
        return str(int(v))
    if isinstance(v, (float, np.floating)):
        return repr(float(v))
    return str(v)


def lit(values):
    return "[" + ", ".join(g(shown(v)) for v in values) + "]"


def optlit(v):
    return "None" if v is None or v is pd.NA or (isinstance(v, float) and v != v) else "Some(%r)" % float(v)


F = [2.5, None, 4.0, 4.0, -1.0, 9.5, None, 4.0, 0.5]
FS = pd.Series(F, dtype="Float64")
GF = 'column_f64_opt("v", [%s])' % ", ".join("None" if v is None else "Some(%r)" % v for v in F)
I = [3, 1, None, 1, 7, 7, 7]
IS = pd.Series(I, dtype="Int64")
GI = 'column_i64_opt("v", [%s])' % ", ".join("None" if v is None else "Some(%d)" % v for v in I)

# ---- reductions with options
OPT = "reduce_with_ddof(reduce_with_min_count(reduce_with_skipna(reduce_options(), %s), %d), %d)"
for func in ["sum", "prod", "mean", "median", "min", "max", "std", "var", "sem", "skew", "kurt"]:
    for skipna in (True, False):
        for ddof in (0, 1, 2):
            if func not in ("std", "var", "sem") and ddof != 1:
                continue
            for min_count in ((0, 3, 20) if func in ("sum", "prod") else (0,)):
                kwargs = dict(skipna=skipna)
                if func in ("sum", "prod"):
                    kwargs["min_count"] = min_count
                if func in ("std", "var", "sem"):
                    kwargs["ddof"] = ddof
                expected = getattr(FS, func)(**kwargs)
                name = "stat_%s_%s_d%d_m%d" % (func, "skip" if skipna else "keep", ddof, min_count)
                CASES.append((name, "near_opt(unwrap(column_stat_with(%s, %s, %s)), %s)" % (GF, g(func), OPT % ("true" if skipna else "false", min_count, ddof), optlit(expected))))
CASES.append(("named_wrappers", "near_opt(unwrap(column_sum_with(%s, reduce_options())), %s) and near_opt(unwrap(column_prod(%s, 0)), %s) and near_opt(unwrap(column_sem(%s, 1)), %s) and near_opt(unwrap(column_skew(%s)), %s) and near_opt(unwrap(column_kurt(%s)), %s) and near_opt(unwrap(column_std_ddof(%s, 0)), %s) and near_opt(unwrap(column_var_ddof(%s, 0)), %s)" % (GF, optlit(FS.sum()), GF, optlit(FS.prod()), GF, optlit(FS.sem()), GF, optlit(FS.skew()), GF, optlit(FS.kurt()), GF, optlit(FS.std(ddof=0)), GF, optlit(FS.var(ddof=0)))))
CASES.append(("stat_empty", 'near_opt(unwrap(column_stat_with(column_f64_opt("v", [None, None]), "sum", reduce_options())), Some(0.0)) and is_none(unwrap(column_stat_with(column_f64_opt("v", [None]), "mean", reduce_options()))) and is_none(unwrap(column_stat_with(column_f64_opt("v", [Some(1.0)]), "std", reduce_options())))'))
CASES.append(("stat_kind_error", 'stat_code(column_stat_with(column_text("t", ["a"]), "sum", reduce_options())) == "E_FRAME_KIND" and stat_code(column_stat_with(%s, "median2", reduce_options())) == "E_FRAME_VALUE"' % GF))
CASES.append(("stat_bool_sum", 'near_opt(unwrap(column_stat_with(column_bool("b", [true, false, true]), "sum", reduce_options())), Some(2.0))'))

# ---- quantiles
for interp in ["linear", "lower", "higher", "midpoint", "nearest"]:
    qs = [0.0, 0.1, 0.25, 0.5, 0.9, 1.0]
    CASES.append(("quantile_%s" % interp, "close_cells(unwrap(column_quantiles(%s, [%s], %s)), %s)" % (GF, ", ".join(repr(q) for q in qs), g(interp), lit(FS.quantile(qs, interpolation=interp)))))
    CASES.append(("quantile_int_%s" % interp, "close_cells(unwrap(column_quantiles(%s, [%s], %s)), %s)" % (GI, ", ".join(repr(q) for q in qs), g(interp), lit(IS.quantile(qs, interpolation=interp).astype("Float64")))))
TS = pd.Series(pd.to_datetime(["2024-01-01 00:00:00", "2024-01-03 12:00:00", None, "2024-01-02 06:00:00", "2024-02-01 00:00:00"]))
GTS = 'unwrap(column_cast(column_text_opt("v", [Some("2024-01-01T00:00:00Z"), Some("2024-01-03T12:00:00Z"), None, Some("2024-01-02T06:00:00Z"), Some("2024-02-01T00:00:00Z")]), "timestamp"))'
for interp in ["linear", "nearest", "lower"]:
    CASES.append(("quantile_ts_%s" % interp, "cells(unwrap(column_quantiles(%s, [0.0, 0.3, 0.5, 1.0], %s))) == %s" % (GTS, g(interp), lit(TS.quantile([0.0, 0.3, 0.5, 1.0], interpolation=interp)))))
DS = pd.Series(pd.to_timedelta([1, 2, 7, None, 20], unit="s"))
CASES.append(("quantile_duration", "cells(unwrap(column_quantiles(column_duration_opt(\"v\", [Some(1000000), Some(2000000), Some(7000000), None, Some(20000000)]), [0.25, 0.5], \"linear\"))) == %s" % lit([str(x) for x in []]) if False else "column_kind(unwrap(column_quantiles(column_duration_opt(\"v\", [Some(1000000), Some(2000000), Some(7000000), None, Some(20000000)]), [0.25, 0.5], \"linear\"))) == \"duration\" and unwrap(column_get_duration(unwrap(column_quantiles(column_duration_opt(\"v\", [Some(1000000), Some(2000000), Some(7000000), None, Some(20000000)]), [0.25, 0.5], \"linear\")), 1)) == %d" % (int(DS.quantile(0.5).total_seconds() * 1_000_000))))
CASES.append(("quantile_errors", 'column_error_code(column_quantiles(%s, [1.5], "linear")) == "E_FRAME_VALUE" and column_error_code(column_quantiles(column_text("t", ["a"]), [0.5], "linear")) == "E_FRAME_KIND"' % GF))
FR = pd.DataFrame({"a": [1.0, 2.0, 3.0, 4.0], "b": [10.0, None, 30.0, 50.0]})
GFR = 'unwrap(frame_new([column_f64("a", [1.0, 2.0, 3.0, 4.0]), column_f64_opt("b", [Some(10.0), None, Some(30.0), Some(50.0)]), column_text("t", ["w", "x", "y", "z"])]))'
qq = FR.quantile([0.25, 0.5, 0.9])
CASES.append(("frame_quantile", 'close_cells(gcol(unwrap(frame_quantile(%s, [], [0.25, 0.5, 0.9], "linear")), "a"), %s) and close_cells(gcol(unwrap(frame_quantile(%s, [], [0.25, 0.5, 0.9], "linear")), "b"), %s)' % (GFR, lit(qq["a"]), GFR, lit(qq["b"]))))

# ---- mode
def mode_case(name, series, guion_col, dropna):
    result = series.mode(dropna=dropna)
    if len(result) == 0:
        CASES.append((name, "column_len(unwrap(column_mode(%s, %s))) == 0" % (guion_col, "true" if dropna else "false")))
    else:
        CASES.append((name, "cells(unwrap(column_mode(%s, %s))) == %s" % (guion_col, "true" if dropna else "false", lit(result))))

mode_case("mode_ints", pd.Series([1, 2, 2, 3, 3, None], dtype="Int64"), 'column_i64_opt("v", [Some(1), Some(2), Some(2), Some(3), Some(3), None])', True)
mode_case("mode_ints_na", pd.Series([1, 2, 2, 3, 3, None], dtype="Int64"), 'column_i64_opt("v", [Some(1), Some(2), Some(2), Some(3), Some(3), None])', False)
mode_case("mode_na_wins", pd.Series([1, None, None, 2], dtype="Int64"), 'column_i64_opt("v", [Some(1), None, None, Some(2)])', False)
mode_case("mode_na_tie", pd.Series([1, 1, None, None, 2], dtype="Int64"), 'column_i64_opt("v", [Some(1), Some(1), None, None, Some(2)])', False)
mode_case("mode_text", pd.Series(["b", "a", "b", "a", "c"], dtype="str"), 'column_text("v", ["b", "a", "b", "a", "c"])', True)
mode_case("mode_floats", FS, GF, True)
mode_case("mode_all_missing", pd.Series([None, None], dtype="Float64"), 'column_f64_opt("v", [None, None])', True)
for kind in ("date", "duration", "bool", "category", "i8"):
    DATE = kind == "date"
    col, ser = KINDS[kind]
    mode_case("mode_%s" % kind, ser, col, True)
FM = pd.DataFrame({"a": [1, 1, 2, 2, 3], "b": [5, 5, 5, 6, 6]})
CASES.append(("frame_mode", 'close_cells(gcol(unwrap(frame_mode(unwrap(frame_new([column_i64("a", [1, 1, 2, 2, 3]), column_i64("b", [5, 5, 5, 6, 6])])), [])), "a"), %s) and close_cells(gcol(unwrap(frame_mode(unwrap(frame_new([column_i64("a", [1, 1, 2, 2, 3]), column_i64("b", [5, 5, 5, 6, 6])])), [])), "b"), %s)' % (lit(FM.mode()["a"]), lit(FM.mode()["b"]))))

# ---- nunique
DATE = False
for kind, (col, ser) in KINDS.items():
    for dropna in (True, False):
        CASES.append(("nunique_%s_%s" % (kind, "drop" if dropna else "keep"), "unwrap(column_nunique(%s, %s)) == %d" % (col, "true" if dropna else "false", ser.nunique(dropna=dropna))))
CASES.append(("frame_nunique", 'cells(gcol(unwrap(frame_nunique(unwrap(frame_new([column_i64("a", [1, 1, 2]), column_text("t", ["x", "y", "z"])])))), "nunique")) == ["2", "3"]'))

# ---- value counts
VC = pd.Series([1.0, 2, 2, 3, None, None, None, 1, 1, 3, 3])
GVC = 'column_f64_opt("v", [Some(1.0), Some(2.0), Some(2.0), Some(3.0), None, None, None, Some(1.0), Some(1.0), Some(3.0), Some(3.0)])'


def vc_case(name, options, **kwargs):
    res = VC.value_counts(**kwargs)
    col = "proportion" if kwargs.get("normalize") else "count"
    CASES.append((name, 'vc_is(unwrap(column_value_counts_with(%s, %s)), %s, %s, %s)' % (GVC, options, lit(res.index), lit(res.values), g(col))))


vc_case("vc_default", "value_counts_options()")
vc_case("vc_dropna_false", "value_counts_with_dropna(value_counts_options(), false)", dropna=False)
vc_case("vc_normalize", "value_counts_with_normalize(value_counts_options(), true)", normalize=True)
vc_case("vc_normalize_na", "value_counts_with_dropna(value_counts_with_normalize(value_counts_options(), true), false)", normalize=True, dropna=False)
vc_case("vc_unsorted", "value_counts_with_sort(value_counts_options(), false)", sort=False)
vc_case("vc_ascending", "value_counts_with_ascending(value_counts_options(), true)", ascending=True)
TXT = pd.Series(["b", "a", "b", None, "c", "a", "b"], dtype="str")
GTX = 'column_text_opt("v", [Some("b"), Some("a"), Some("b"), None, Some("c"), Some("a"), Some("b")])'
for dropna in (True, False):
    res = TXT.value_counts(dropna=dropna)
    CASES.append(("vc_text_%s" % dropna, 'vc_is(unwrap(column_value_counts_with(%s, %s)), %s, %s, "count")' % (GTX, "value_counts_with_dropna(value_counts_options(), %s)" % ("true" if dropna else "false"), lit(res.index), lit(res.values))))
BINS = pd.Series([1.0, 2.0, 2.5, 3.0, 8.0, 9.5, 10.0, 4.0, 4.5])
GB = 'column_f64("v", [1.0, 2.0, 2.5, 3.0, 8.0, 9.5, 10.0, 4.0, 4.5])'
for bins in (2, 3, 4):
    res = BINS.value_counts(bins=bins)
    labels = [("(%s, %s]" % (shown(i.left), shown(i.right))) for i in res.index]
    CASES.append(("vc_bins_%d" % bins, 'vc_is(unwrap(column_value_counts_with(%s, value_counts_with_bins(value_counts_options(), %d))), %s, %s, "count")' % (GB, bins, lit(labels), lit(res.values))))
    res2 = BINS.value_counts(bins=bins, sort=False)
    labels2 = [("(%s, %s]" % (shown(i.left), shown(i.right))) for i in res2.index]
    CASES.append(("vc_bins_%d_unsorted" % bins, 'vc_is(unwrap(column_value_counts_with(%s, value_counts_with_sort(value_counts_with_bins(value_counts_options(), %d), false))), %s, %s, "count")' % (GB, bins, lit(labels2), lit(res2.values))))

# ---- min / max / sum / mean scalars
for kind, (col, ser) in KINDS.items():
    DATE = kind == "date"
    mn, mx = ser.min(), ser.max()
    for which, fn, value in (("min", "column_min_scalar", mn), ("max", "column_max_scalar", mx)):
        if kind == "duration":
            CASES.append(("%s_scalar_%s" % (which, kind), "unwrap(column_get_duration(column_from_scalar(unwrap(%s(%s))), 0)) == %d" % (fn, col, value // pd.Timedelta(microseconds=1))))
        else:
            CASES.append(("%s_scalar_%s" % (which, kind), "scalar_cell(unwrap(%s(%s))) == %s" % (fn, col, g(shown(value)))))
DATE = False
CASES.append(("min_scalar_empty", 'scalar_is_missing(unwrap(column_min_scalar(column_f64_opt("v", [None]))))'))
CASES.append(("min_scalar_unordered_category", 'scalar_code(column_min_scalar(unwrap(column_category(column_text("v", ["a", "b"]), ["a", "b"], false)))) == "E_FRAME_KIND"'))
INTS = pd.Series([3, 1, None, 1, 7], dtype="Int64")
CASES.append(("sum_i64", 'scalar_cell(unwrap(column_sum_scalar(column_i64_opt("v", [Some(3), Some(1), None, Some(1), Some(7)])))) == %s' % g(int(INTS.sum()))))
CASES.append(("sum_f64", 'scalar_cell(unwrap(column_sum_scalar(%s))) == %s' % (GF, g(repr(float(FS.sum()))))))
BO = pd.Series([True, False, True, None], dtype="boolean")
CASES.append(("sum_bool", 'scalar_cell(unwrap(column_sum_scalar(column_bool_opt("v", [Some(true), Some(false), Some(true), None])))) == %s' % g(int(BO.sum()))))
CASES.append(("mean_bool", 'near_scalar(unwrap(column_mean_scalar(column_bool_opt("v", [Some(true), Some(false), Some(true), None]))), %r)' % float(BO.mean())))
CASES.append(("sum_narrow", 'scalar_cell(unwrap(column_sum_scalar(unwrap(column_narrow_opt("v", "i8", [Some(100), Some(100), Some(100), None]))))) == "300"'))
CASES.append(("mean_narrow", 'near_scalar(unwrap(column_mean_scalar(unwrap(column_narrow_opt("v", "i8", [Some(100), Some(100), Some(100), None])))), 100.0)'))
DUR = pd.Series(pd.to_timedelta([1, 2, 4], unit="s"))
GD = 'column_duration("v", [1000000, 2000000, 4000000])'
CASES.append(("sum_duration", "unwrap(column_get_duration(column_from_scalar(unwrap(column_sum_scalar(%s))), 0)) == %d" % (GD, DUR.sum() // pd.Timedelta(microseconds=1))))
CASES.append(("mean_duration", "unwrap(column_get_duration(column_from_scalar(unwrap(column_mean_scalar(%s))), 0)) == %d" % (GD, DUR.mean() // pd.Timedelta(microseconds=1))))
CASES.append(("median_duration", "unwrap(column_get_duration(column_from_scalar(unwrap(column_median_scalar(%s))), 0)) == %d" % (GD, DUR.median() // pd.Timedelta(microseconds=1))))
GTS2 = 'unwrap(column_cast(column_text_opt("v", [Some("2024-01-01T00:00:00Z"), Some("2024-01-03T12:00:00Z"), None, Some("2024-01-02T00:00:00Z")]), "timestamp"))'
TS2 = pd.Series(pd.to_datetime(["2024-01-01 00:00:00", "2024-01-03 12:00:00", None, "2024-01-02 00:00:00"]))
CASES.append(("mean_timestamp", "scalar_cell(unwrap(column_mean_scalar(%s))) == %s" % (GTS2, g(shown(TS2.mean())))))
CASES.append(("median_timestamp", "scalar_cell(unwrap(column_median_scalar(%s))) == %s" % (GTS2, g(shown(TS2.median())))))
DEC = pd.Series([decimal.Decimal(v) for v in ["1.25", "2.50", "-1.35"]], dtype=pd.ArrowDtype(pa.decimal128(10, 2)))
GDEC = 'unwrap(column_decimal_unscaled("v", [Some(125), Some(250), Some(-135), None], 10, 2))'
CASES.append(("sum_decimal", "scalar_cell(unwrap(column_sum_scalar(%s))) == %s" % (GDEC, g(DEC.sum()))))
CASES.append(("mean_decimal", "scalar_cell(unwrap(column_mean_scalar(%s))) == %s" % (GDEC, g(DEC.mean()))))
CASES.append(("sum_text_error", 'scalar_code(column_sum_scalar(column_text("t", ["a"]))) == "E_FRAME_KIND"'))

# ---- between
for inclusive in ("both", "neither", "left", "right"):
    res = pd.Series([1.0, 2.0, 3.0, None, 5.0, 2.0]).between(2.0, 5.0, inclusive=inclusive)
    CASES.append(("between_%s" % inclusive, 'cells(unwrap(column_between_with(column_f64_opt("v", [Some(1.0), Some(2.0), Some(3.0), None, Some(5.0), Some(2.0)]), scalar_f64(2.0), scalar_f64(5.0), %s))) == %s' % (g(inclusive), lit(res.astype("object").where(res.notna() & pd.Series([1.0, 2.0, 3.0, None, 5.0, 2.0]).notna(), None)))))
TB = pd.Series(["apple", "fig", None, "pear", "zed"], dtype="str").between("b", "q")
CASES.append(("between_text", 'cells(unwrap(column_between_with(column_text_opt("v", [Some("apple"), Some("fig"), None, Some("pear"), Some("zed")]), scalar_text("b"), scalar_text("q"), "both"))) == %s' % lit([None if pd.isna(v) else v for v in ["false", "true", None, "true", "false"]])))
CASES.append(("between_error", 'column_error_code(column_between_with(column_f64("v", [1.0]), scalar_f64(0.0), scalar_f64(2.0), "xx")) == "E_FRAME_VALUE"'))

# ---- duplicates
for kind, (col, ser) in KINDS.items():
    DATE = kind == "date"
    for keep in ("first", "last", "none"):
        pk = {"first": "first", "last": "last", "none": False}[keep]
        marks = ser.duplicated(keep=pk)
        CASES.append(("duplicated_%s_%s" % (kind, keep), 'bools_text(unwrap(column_duplicated(%s, "%s"))) == %s' % (col, keep, lit(list(marks)))))
    for keep in ("first", "last", "none"):
        pk = {"first": "first", "last": "last", "none": False}[keep]
        kept = ser.drop_duplicates(keep=pk)
        if len(kept) == 0:
            CASES.append(("drop_duplicates_%s_%s" % (kind, keep), 'column_len(unwrap(column_drop_duplicates(%s, "%s"))) == 0' % (col, keep)))
        else:
            CASES.append(("drop_duplicates_%s_%s" % (kind, keep), 'cells(unwrap(column_drop_duplicates(%s, "%s"))) == %s' % (col, keep, lit(list(kept)))))
CASES.append(("duplicated_errors", 'dup_code(column_duplicated(column_i64("a", [1]), "all")) == "E_FRAME_VALUE" and dup_code(column_duplicated(unwrap(column_from_list("l", array_i64([0, 1]), column_i64("e", [1]), array_bool([true]))), "first")) == "E_FRAME_KIND"'))

DATE = False
# ---- shift / diff / pct_change
SF = pd.Series([1.0, 2.5, None, 4.0, 8.0], dtype="Float64")
GSF = 'column_f64_opt("v", [Some(1.0), Some(2.5), None, Some(4.0), Some(8.0)])'
for periods in (1, 2, -1, -3, 0, 7):
    CASES.append(("shift_%s" % str(periods).replace("-", "neg"), "cells(unwrap(column_shift(%s, %d, None))) == %s" % (GSF, periods, lit(list(SF.shift(periods))))))
CASES.append(("shift_fill", 'cells(unwrap(column_shift(%s, 2, Some(scalar_f64(-1.0))))) == %s' % (GSF, lit(list(SF.shift(2, fill_value=-1.0))))))
CASES.append(("shift_fill_neg", 'cells(unwrap(column_shift(%s, -2, Some(scalar_f64(-1.0))))) == %s' % (GSF, lit(list(SF.shift(-2, fill_value=-1.0))))))
CASES.append(("shift_text", 'cells(unwrap(column_shift(column_text("t", ["a", "b", "c"]), 1, Some(scalar_text("z"))))) == %s' % lit(list(pd.Series(["a", "b", "c"], dtype="str").shift(1, fill_value="z")))))
for kind in ("i64", "date", "timestamp", "duration", "bool", "category"):
    DATE = kind == "date"
    col, ser = KINDS[kind]
    CASES.append(("shift_kind_%s" % kind, "cells(unwrap(column_shift(%s, 2, None))) == %s" % (col, lit(list(ser.shift(2))))))
for periods in (1, 2, -1):
    CASES.append(("diff_f64_%s" % str(periods).replace("-", "neg"), "close_cells(unwrap(column_diff(%s, %d)), %s)" % (GSF, periods, lit(list(SF.diff(periods))))))
    CASES.append(("diff_i64_%s" % str(periods).replace("-", "neg"), "close_cells(unwrap(column_diff(%s, %d)), %s)" % (GI, periods, lit(list(IS.diff(periods))))))
    CASES.append(("pct_f64_%s" % str(periods).replace("-", "neg"), "close_cells(unwrap(column_pct_change(%s, %d)), %s)" % (GSF, periods, lit(list(SF.pct_change(periods, fill_method=None))))))
TSD = pd.Series(pd.to_datetime(["2024-01-01 00:00:00", "2024-01-03 12:00:00", "2024-01-04 00:00:00"]))
GTSD = 'unwrap(column_cast(column_text("v", ["2024-01-01T00:00:00Z", "2024-01-03T12:00:00Z", "2024-01-04T00:00:00Z"]), "timestamp"))'
d_ts = [int(x // pd.Timedelta(microseconds=1)) for x in TSD.diff().iloc[1:]]
CASES.append(("diff_timestamp", "column_missing(unwrap(column_diff(%s, 1))) == 1 and unwrap(column_get_duration(unwrap(column_diff(%s, 1)), 1)) == %d and unwrap(column_get_duration(unwrap(column_diff(%s, 1)), 2)) == %d" % (GTSD, GTSD, d_ts[0], GTSD, d_ts[1])))
BD = pd.Series([True, False, True, True])
CASES.append(("diff_bool", 'cells(unwrap(column_diff(column_bool("b", [true, false, true, true]), 1))) == %s' % lit(list(BD.diff()))))
CASES.append(("pct_zero_base", 'cells(unwrap(column_pct_change(column_f64("v", [0.0, 5.0]), 1))) == ["NA", "NA"]'))
CASES.append(("shift_many", 'frame_names(unwrap(frame_shift_many(unwrap(frame_new([column_i64("a", [1, 2, 3])])), "a", [1, -1]))) == ["a_1", "a_-1"] and cells(gcol(unwrap(frame_shift_many(unwrap(frame_new([column_i64("a", [1, 2, 3])])), "a", [1, -1])), "a_-1")) == %s' % lit(list(pd.Series([1, 2, 3], dtype="Int64").shift(-1)))))
CASES.append(("frame_shift", 'cells(gcol(unwrap(frame_shift(unwrap(frame_new([column_i64("a", [1, 2, 3]), column_text("t", ["x", "y", "z"])])), ["a"], 1)), "a")) == %s and cells(gcol(unwrap(frame_shift(unwrap(frame_new([column_i64("a", [1, 2, 3]), column_text("t", ["x", "y", "z"])])), ["a"], 1)), "t")) == ["x", "y", "z"]' % lit(list(pd.Series([1, 2, 3], dtype="Int64").shift(1)))))

HELPERS = '''fn is_none(value: Option[Float64]) -> Bool:
    match value:
        Some(found):
            return false
        None:
            return true

fn stat_code(result: Result[Option[Float64], StdError]) -> Text:
    match result:
        Ok(done):
            return "ok"
        Err(problem):
            return problem.code

fn scalar_code(result: Result[Scalar, StdError]) -> Text:
    match result:
        Ok(done):
            return "ok"
        Err(problem):
            return problem.code

fn dup_code(result: Result[Array[bool], StdError]) -> Text:
    match result:
        Ok(done):
            return "ok"
        Err(problem):
            return problem.code

fn near_opt(value: Option[Float64], expected: Option[Float64]) -> Bool:
    match value:
        Some(found):
            match expected:
                Some(want):
                    var scale = 1.0
                    if want > 1.0 or want < -1.0:
                        set scale = want
                        if scale < 0.0:
                            set scale = -scale
                    var gap = found - want
                    if gap < 0.0:
                        set gap = -gap
                    return gap <= 1.0e-9 * scale
                None:
                    return false
        None:
            match expected:
                Some(want):
                    return false
                None:
                    return true

fn scalar_cell(scalar: Scalar) -> Text:
    return scalar_text_of(scalar)

fn near_scalar(scalar: Scalar, expected: Float64) -> Bool:
    return near_opt(Some(scalar.float), Some(expected))

fn column_from_scalar(scalar: Scalar) -> Column:
    return unwrap(column_full("v", scalar, 1))

fn bools_text(values: Array[bool]) -> List[Text]:
    var out: List[Text] = []
    for value in array_to_list(values):
        if value:
            set out = list_push(out, "true")
        else:
            set out = list_push(out, "false")
    return out

fn durations_micros(column: Column) -> List[Option[Int]]:
    var out: List[Option[Int]] = []
    var row = 0
    while row < column_len(column):
        set out = list_push(out, column_get_duration(column, row))
        set row = row + 1
    return out

fn vc_is(frame: Frame, values: List[Text], counts: List[Text], count_name: Text) -> Bool:
    if frame_names(frame) != ["value", count_name]:
        return false
    return cells(gcol(frame, "value")) == values and close_cells(gcol(frame, count_name), counts)

'''
if __name__ == "__main__":
    print(HELPERS)
    for name, expr in CASES:
        print("fn test_stats_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))

"""Cross-checks rolling and expanding windows against pandas 3.1.1. Used by build_tests_time.py."""
import math

import numpy as np
import pandas as pd

DATA = {
    "clean": [1.5, 2.0, -3.0, 4.25, 0.5, 7.0, 7.0, 7.0, 2.5, -1.0, 8.0, 3.0],
    "gaps": [1.5, None, 2.0, -3.0, None, 4.25, 0.5, 7.0, None, None, 2.5, -1.0, 8.0],
    "ints": [3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5],
}


def shown(v):
    if v is None or (isinstance(v, float) and math.isnan(v)) or pd.isna(v):
        return "NA"
    return repr(float(v))


def lit(values):
    return "[" + ", ".join('"%s"' % shown(v) for v in values) + "]"


def column(kind):
    values = DATA[kind]
    if kind == "ints":
        return 'column_i64("v", [%s])' % ", ".join(str(v) for v in values)
    return 'column_f64_opt("v", [%s])' % ", ".join("None" if v is None else "Some(%r)" % v for v in values)


def series(kind):
    return pd.Series([np.nan if v is None else v for v in DATA[kind]], dtype="float64" if kind != "ints" else "int64")


def spec(window, minp=None, center=False, closed=None, step=None, offset=None):
    expr = 'window_spec(%d)' % window if offset is None else 'window_with_window_offset(window_spec(1), "%s")' % offset
    if minp is not None:
        expr = 'window_with_min_periods(%s, %d)' % (expr, minp)
    if center:
        expr = 'window_with_center(%s, true)' % expr
    if closed is not None:
        expr = 'window_with_closed(%s, "%s")' % (expr, closed)
    if step is not None:
        expr = 'window_with_step(%s, %d)' % (expr, step)
    return expr


FUNCS = [("count", "count", {}), ("sum", "sum", {}), ("mean", "mean", {}), ("median", "median", {}), ("min", "min", {}), ("max", "max", {}),
         ("var", "var", {}), ("std", "std", {}), ("var:0", "var", {"ddof": 0}), ("std:0", "std", {"ddof": 0}), ("sem", "sem", {}), ("skew", "skew", {}), ("kurt", "kurt", {}),
         ("quantile:0.3", "quantile", {"q": 0.3}), ("quantile:0.3:lower", "quantile", {"q": 0.3, "interpolation": "lower"}),
         ("quantile:0.3:higher", "quantile", {"q": 0.3, "interpolation": "higher"}), ("quantile:0.3:midpoint", "quantile", {"q": 0.3, "interpolation": "midpoint"}),
         ("quantile:0.3:nearest", "quantile", {"q": 0.3, "interpolation": "nearest"}), ("first", "first", {}), ("last", "last", {}), ("nunique", "nunique", {}),
         ("rank", "rank", {}), ("rank:min", "rank", {"method": "min"}), ("rank:max:pct", "rank", {"method": "max", "pct": True})]


def name_of(func):
    return func.replace(":", "_").replace(".", "")


def run(s, w, func_name, kw, **opts):
    r = s.rolling(w, **opts)
    return getattr(r, func_name)(**kw) if kw else getattr(r, func_name)()


def cases():
    out = []
    for kind in ("clean", "gaps", "ints"):
        ser = series(kind)
        col = column(kind)
        for func, fname, kw in FUNCS:
            for tag, w, opts, sp in [
                ("w3", 3, {}, spec(3)),
                ("w4m1", 4, {"min_periods": 1}, spec(4, minp=1)),
                ("w3c", 3, {"center": True, "min_periods": 1}, spec(3, minp=1, center=True)),
                ("w4c", 4, {"center": True, "min_periods": 2}, spec(4, minp=2, center=True)),
                ("w3left", 3, {"closed": "left", "min_periods": 1}, spec(3, minp=1, closed="left")),
                ("w3both", 3, {"closed": "both", "min_periods": 1}, spec(3, minp=1, closed="both")),
                ("w3neither", 3, {"closed": "neither", "min_periods": 1}, spec(3, minp=1, closed="neither")),
                ("w5s2", 5, {"min_periods": 1, "step": 2}, spec(5, minp=1, step=2)),
            ]:
                if kind != "clean" and tag not in ("w3", "w4m1", "w3c"):
                    continue
                try:
                    expected = run(ser, w, fname, dict(kw), **opts)
                except Exception as e:
                    continue
                if func.startswith("rank") and tag in ("w3left", "w3both", "w3neither", "w3c", "w4c"):
                    continue
                out.append(("%s_%s_%s" % (kind, name_of(func), tag), 'tt_is(unwrap(column_rolling(%s, %s, "%s")), %s)' % (col, sp, func, lit(list(expected)))))
    # expanding
    for kind in ("clean", "gaps"):
        ser = series(kind)
        col = column(kind)
        for func, fname, kw in FUNCS:
            for minp in (1, 3):
                expected = getattr(ser.expanding(min_periods=minp), fname)(**kw)
                out.append(("expanding_%s_%s_m%d" % (kind, name_of(func), minp), 'tt_is(unwrap(column_expanding(%s, %d, "%s")), %s)' % (col, minp, func, lit(list(expected)))))
    # time based windows
    stamps = ["2024-01-01 00:00:00", "2024-01-01 00:00:01", "2024-01-01 00:00:01", "2024-01-01 00:00:04", "2024-01-01 00:00:05", "2024-01-01 00:00:09", "2024-01-01 00:00:10", "2024-01-01 00:00:11", "2024-01-01 00:00:11", "2024-01-01 00:00:20"]
    vals = [1.0, 2.0, None, 4.0, 5.5, 6.0, None, 8.0, 9.25, 10.0]
    s = pd.Series([np.nan if v is None else v for v in vals], index=pd.DatetimeIndex(stamps))
    tcol = 'column_timestamp("t", [%s])' % ", ".join('tt_ts("%s")' % t.replace(" ", "T") + "Z" if False else 'tt_ts("%sZ")' % t.replace(" ", "T") for t in stamps)
    vcol = 'column_f64_opt("v", [%s])' % ", ".join("None" if v is None else "Some(%r)" % v for v in vals)
    for offset in ("2s", "5s", "1min"):
        for closed in (None, "left", "both", "neither"):
            for center in (False, True):
                for func, fname, kw in FUNCS:
                    if func.startswith("rank") and (center or closed):  # pandas ranks the clipped end window oddly at the edges
                        continue
                    opts = {}
                    if closed:
                        opts["closed"] = closed
                    if center:
                        opts["center"] = True
                    try:
                        expected = getattr(s.rolling(offset, **opts), fname)(**kw) if kw else getattr(s.rolling(offset, **opts), fname)()
                    except Exception:
                        continue
                    tag = "%s_%s_%s" % (offset, closed or "right", "c" if center else "t")
                    out.append(("time_%s_%s" % (name_of(func), tag), 'tt_is(unwrap(column_rolling_on(%s, %s, %s, "%s")), %s)' % (vcol, tcol, spec(1, offset=offset, closed=closed, center=center), func, lit(list(expected)))))
    # time window over a frame, with `on` and mixed columns
    exp = s.rolling("5s").sum()
    out.append(("frame_on", 'tt_is(unwrap(frame_column(unwrap(frame_rolling(unwrap(frame_new([%s, column_f64_opt("v", [%s])])), ["v"], window_with_on(window_with_window_offset(window_spec(1), "5s"), "t"), "sum")), "v")), %s)' % (tcol, ", ".join("None" if v is None else "Some(%r)" % v for v in vals), lit(list(exp)))))
    # decreasing time axis
    rs = s.iloc[::-1]
    exp = rs.rolling("3s").mean()
    rtcol = 'column_timestamp("t", [%s])' % ", ".join('tt_ts("%sZ")' % t.replace(" ", "T") for t in reversed(stamps))
    rvcol = 'column_f64_opt("v", [%s])' % ", ".join("None" if v is None else "Some(%r)" % v for v in reversed(vals))
    out.append(("time_decreasing", 'tt_is(unwrap(column_rolling_on(%s, %s, %s, "mean")), %s)' % (rvcol, rtcol, spec(1, offset="3s"), lit(list(exp)))))
    # errors
    out.append(("unsorted_time_errors", 'tt_code(column_rolling_on(column_f64("v", [1.0, 2.0, 3.0]), column_timestamp("t", [tt_ts("2024-01-01T00:00:02Z"), tt_ts("2024-01-01T00:00:01Z"), tt_ts("2024-01-01T00:00:03Z")]), %s, "sum")) == "E_FRAME_VALUE"' % spec(1, offset="2s")))
    out.append(("minp_over_window_errors", 'tt_code(column_rolling(column_f64("v", [1.0, 2.0]), %s, "sum")) == "E_FRAME_VALUE"' % spec(2, minp=3)))
    out.append(("bad_func_errors", 'tt_code(column_rolling(column_f64("v", [1.0, 2.0]), %s, "frob")) == "E_FRAME_VALUE"' % spec(2)))
    out.append(("text_errors", 'tt_code(column_rolling(column_text("v", ["a"]), %s, "sum")) == "E_FRAME_KIND"' % spec(1)))
    # agg and apply
    ser = series("gaps")
    exp_sum = ser.rolling(3, min_periods=1).sum()
    exp_mean = ser.rolling(3, min_periods=1).mean()
    out.append(("agg", 'tt_frame_is(unwrap(column_rolling_agg(%s, %s, ["sum", "mean"])), ["sum", "mean"], [%s, %s])' % (column("gaps"), spec(3, minp=1), lit(list(exp_sum)), lit(list(exp_mean)))))
    exp_apply = ser.rolling(3, min_periods=2).apply(lambda a: float(np.nansum(a * a)), raw=True)
    out.append(("apply", 'tt_is(unwrap(column_rolling_apply(%s, %s, fn(values: Array[f64]) -> Float64: array_sum(array_mul(values, values)))), %s)' % (column("gaps"), spec(3, minp=2), lit(list(exp_apply)))))
    exp_exp = ser.expanding(min_periods=2).apply(lambda a: float(np.nanmax(a) - np.nanmin(a)), raw=True)
    out.append(("expanding_apply", 'tt_is(unwrap(column_expanding_apply(%s, 2, fn(values: Array[f64]) -> Float64: array_max(values) - array_min(values))), %s)' % (column("gaps"), lit(list(exp_exp)))))
    return out

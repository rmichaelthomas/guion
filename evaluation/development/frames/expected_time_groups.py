"""Cross-checks windows and resample inside groups against pandas 3.1.1. Used by build_tests_time.py."""
import numpy as np
import pandas as pd

KEYS = ["b", "a", "b", "c", "a", "b", "a", "c", "b", "a", "c", "a"]
TIMES = ["2024-01-01 00:00:00", "2024-01-01 00:30:00", "2024-01-01 01:00:00", "2024-01-01 01:10:00", "2024-01-01 02:00:00", "2024-01-01 02:30:00",
         "2024-01-02 03:00:00", "2024-01-02 03:30:00", "2024-01-03 04:00:00", "2024-01-03 05:00:00", "2024-01-04 06:00:00", "2024-01-05 07:00:00"]
VALUES = [1.0, 2.5, None, 4.0, 5.0, -1.0, 7.5, 3.0, None, 2.0, 8.0, 0.5]
EPOCH = pd.Timestamp("1970-01-01")


def us(ts):
    return str(int((ts - EPOCH) / pd.Timedelta(1, "us")))


def shown(v):
    if v is None or (isinstance(v, float) and np.isnan(v)):
        return "NA"
    return repr(float(v))


def lit(values):
    return "[" + ", ".join('"%s"' % v for v in values) + "]"


def frame_expr():
    return 'tt_gframe(%s, %s, [%s])' % (lit(KEYS), lit([t.replace(" ", "T") + "Z" for t in TIMES]), ", ".join("None" if v is None else "Some(%r)" % v for v in VALUES))


def df():
    return pd.DataFrame({"k": KEYS, "t": pd.to_datetime(TIMES), "v": [np.nan if v is None else v for v in VALUES]})


def cases():
    out = []
    d = df()
    g = 'unwrap(frame_groupby(%s, ["k"]))' % frame_expr()
    for func, spec in (("mean", 'window_with_min_periods(window_spec(3), 1)'), ("sum", 'window_with_min_periods(window_spec(2), 1)'), ("max", 'window_spec(2)'), ("count", 'window_with_min_periods(window_spec(3), 1)'), ("std", 'window_with_min_periods(window_spec(3), 2)')):
        w = int(spec.split("window_spec(")[1].split(")")[0])
        minp = int(spec.split(", ")[-1].rstrip(")")) if "min_periods" in spec else w
        exp = getattr(d.groupby("k")["v"].rolling(w, min_periods=minp), func)().reset_index(level=0, drop=True).sort_index()
        out.append(("grouped_rolling_" + func, 'tt_is(unwrap(grouped_rolling(%s, "v", %s, "%s")), %s)' % (g, spec, func, lit([shown(v) for v in exp.values]))))
    for func in ("mean", "sum", "max"):
        exp = getattr(d.groupby("k").rolling("2h", on="t")["v"], func)().reset_index(level=0, drop=True).sort_index()
        out.append(("grouped_rolling_time_" + func, 'tt_is(unwrap(grouped_rolling(%s, "v", window_with_on(window_with_window_offset(window_spec(1), "2h"), "t"), "%s")), %s)' % (g, func, lit([shown(v) for v in exp.values]))))
    for func in ("sum", "mean", "min", "max", "count"):
        exp = getattr(d.groupby("k")["v"].expanding(1), func)().reset_index(level=0, drop=True).sort_index()
        out.append(("grouped_expanding_" + func, 'tt_is(unwrap(grouped_expanding(%s, "v", 1, "%s")), %s)' % (g, func, lit([shown(v) for v in exp.values]))))
    for func in ("mean", "std", "var"):
        exp = getattr(d.groupby("k")["v"].ewm(alpha=0.4, adjust=False), func)().reset_index(level=0, drop=True).sort_index()
        out.append(("grouped_ewm_" + func, 'tt_is(unwrap(grouped_ewm(%s, "v", ewm_with_adjust(ewm_spec_alpha(0.4), false), "%s")), %s)' % (g, func, lit([shown(v) for v in exp.values]))))
    for rule in ("D", "h", "W", "ME"):
        for how in ("sum", "mean", "count", "max"):
            exp = getattr(d.groupby("k").resample(rule, on="t")["v"], how)()
            keys = [i[0] for i in exp.index]
            labels = [us(i[1]) for i in exp.index]
            vals = [str(int(v)) if how == "count" else shown(v) for v in exp.values]
            out.append(("grouped_resample_%s_%s" % (rule, how), 'tt_grouped_resample_is(grouped_resample(%s, "t", "%s", ["v:%s"]), %s, %s, ["v_%s"], [%s])' % (g, rule, how, lit(keys), lit(labels), how, lit(vals))))
    return out

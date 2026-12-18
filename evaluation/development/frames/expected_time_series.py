"""Cross-checks resample and the time-series frame functions against pandas 3.1.1. Used by build_tests_time.py."""
import math

import numpy as np
import pandas as pd

EPOCH = pd.Timestamp("1970-01-01")

STAMPS = ["2024-01-01 00:00:00", "2024-01-01 00:20:00", "2024-01-01 00:59:59", "2024-01-01 01:00:00", "2024-01-01 03:10:00", "2024-01-02 23:59:00",
          "2024-01-03 00:00:00", "2024-01-05 08:00:00", "2024-02-01 00:00:00", "2024-02-15 12:30:00", "2024-03-31 23:59:59", "2024-04-01 00:00:00",
          "2024-06-30 12:00:00", "2025-01-01 00:00:00"]
VALUES = [1.5, 2.0, None, 4.0, 5.5, -1.0, 7.0, 3.0, None, 2.25, 8.0, 9.5, 0.5, 6.0]


def us(ts):
    return str(int((ts - EPOCH) / pd.Timedelta(1, "us")))


def shown(v):
    if v is None or (isinstance(v, float) and math.isnan(v)):
        return "NA"
    return repr(float(v))


def lit(values):
    return "[" + ", ".join('"%s"' % v for v in values) + "]"


def frame_expr(stamps=STAMPS, values=VALUES):
    return 'tt_series(%s, [%s])' % (lit([s.replace(" ", "T") + "Z" for s in stamps]), ", ".join("None" if v is None else "Some(%r)" % v for v in values))


def series(stamps=STAMPS, values=VALUES):
    return pd.Series([np.nan if v is None else v for v in values], index=pd.DatetimeIndex(stamps), name="v", dtype="float64")


AGGS = [("sum", "v:sum"), ("mean", "v:mean"), ("min", "v:min"), ("max", "v:max"), ("count", "v:count"), ("first", "v:first"), ("last", "v:last"), ("median", "v:median"), ("std", "v:std"), ("var", "v:var"), ("size", "v:size"), ("nunique", "v:nunique")]


def run(rule, kw, tag, stamps=STAMPS, values=VALUES, opts=""):
    out = []
    s = series(stamps, values)
    r = s.resample(rule, **kw)
    names, cols = [], []
    use = AGGS if True else []
    for how, spec in use:
        exp = getattr(r, how)()
        if how in ("sum", "count", "size", "nunique"):
            pass
        names.append('"v_%s"' % how)
        cols.append(lit([shown(v) if how not in ("count", "size", "nunique") else str(int(v)) for v in exp.values]))
    labels = [us(t) for t in exp.index]
    aggs = lit([spec for _, spec in use])
    options = "resample_options()"
    for key, fn in (("closed", "resample_with_closed"), ("label", "resample_with_label"), ("origin", "resample_with_origin"), ("offset", "resample_with_offset")):
        if key in kw:
            options = '%s(%s, "%s")' % (fn, options, kw[key] if not isinstance(kw[key], pd.Timestamp) else str(kw[key]).replace(" ", "T") + "Z")
    out.append(("resample_" + tag, 'tt_resample_is(frame_resample_with(%s, "t", "%s", %s, %s), %s, [%s], [%s])' % (frame_expr(stamps, values), rule, aggs, options, lit(labels), ", ".join(names), ", ".join(cols))))
    return out


def cases():
    out = []
    for rule in ("h", "30min", "D", "2D", "W", "W-MON", "ME", "MS", "QE", "QS", "YE", "YS", "SME", "B", "3h", "7D", "5min"):
        if rule in ("h", "5min", "30min"):
            sub = slice(0, 6)
            out += run(rule, {}, rule.replace("-", "_"), STAMPS[sub], VALUES[sub])
        else:
            out += run(rule, {}, rule.replace("-", "_"))
    for rule in ("h", "D", "ME", "W"):
        for closed in ("left", "right"):
            for label in ("left", "right"):
                sub = slice(0, 9)
                out += run(rule, {"closed": closed, "label": label}, "%s_%s_%s" % (rule, closed, label), STAMPS[sub] if rule != "h" else STAMPS[:5], VALUES[sub] if rule != "h" else VALUES[:5])
    for origin in ("epoch", "start", "end", "end_day"):
        out += run("7D", {"origin": origin}, "origin_" + origin)
        out += run("20min", {"origin": origin}, "origin20_" + origin, STAMPS[:5], VALUES[:5])
    out += run("90min", {"offset": "17min"}, "offset", STAMPS[:5], VALUES[:5])
    out += run("D", {"offset": "2h"}, "offset_day")
    # ohlc
    s = series()
    exp = s.resample("ME").ohlc()
    out.append(("resample_ohlc", 'tt_resample_is(frame_resample(%s, "t", "ME", ["v:ohlc"]), %s, ["v_open", "v_high", "v_low", "v_close"], [%s])' % (frame_expr(), lit([us(t) for t in exp.index]), ", ".join(lit([shown(v) for v in exp[c].values]) for c in ("open", "high", "low", "close")))))
    # unsorted input is sorted first
    order = [3, 0, 2, 1, 5, 4]
    st = [STAMPS[i] for i in order]
    vv = [VALUES[i] for i in order]
    exp = series(st, vv).resample("D").sum()
    out.append(("resample_unsorted", 'tt_resample_is(frame_resample(%s, "t", "D", ["v:sum"]), %s, ["v_sum"], [%s])' % (frame_expr(st, vv), lit([us(t) for t in exp.index]), lit([shown(v) for v in exp.values]))))
    out += more_cases()
    out += tz_cases()
    out.append(("resample_bad_rule", 'tt_resample_code(frame_resample(%s, "t", "M", ["v:sum"])) == "E_FRAME_VALUE"' % frame_expr()))
    return out


def cols_of(df, names, how=lambda v: shown(v)):
    return ", ".join(lit([how(v) for v in df[n].values]) for n in names)


def more_cases():
    out = []
    # asfreq / upsample over a gapped hourly series
    stamps = ["2024-01-01 00:00:00", "2024-01-01 02:00:00", "2024-01-01 03:00:00", "2024-01-01 07:00:00", "2024-01-01 08:00:00"]
    values = [1.0, 2.0, None, 4.0, 5.5]
    s = series(stamps, values)
    for method in (None, "ffill", "bfill", "nearest"):
        exp = s.asfreq("h", method=method)
        out.append(("asfreq_%s" % method, 'tt_resample_is(frame_asfreq(%s, "t", "h", "%s"), %s, ["v"], [%s])' % (frame_expr(stamps, values), method or "", lit([us(t) for t in exp.index]), lit([shown(v) for v in exp.values]))))
    for rule in ("30min", "D", "ME"):
        st = stamps if rule == "30min" else STAMPS
        vv = values if rule == "30min" else VALUES
        exp = series(st, vv).asfreq(rule)
        out.append(("asfreq_" + rule, 'tt_resample_is(frame_asfreq(%s, "t", "%s", ""), %s, ["v"], [%s])' % (frame_expr(st, vv), rule, lit([us(t) for t in exp.index]), lit([shown(v) for v in exp.values]))))
    for method in ("asfreq", "ffill", "bfill", "nearest", "interpolate"):
        r = s.resample("30min")
        exp = getattr(r, method)()
        out.append(("upsample_" + method, 'tt_resample_is(frame_upsample(%s, "t", "30min", "%s"), %s, ["v"], [%s])' % (frame_expr(stamps, values), "" if method == "asfreq" else method, lit([us(t) for t in exp.index]), lit([shown(v) for v in exp.values]))))
    for method in ("asfreq", "ffill"):
        exp = getattr(series().resample("MS"), method)()
        out.append(("upsample_MS_" + method, 'tt_resample_is(frame_upsample(%s, "t", "MS", "%s"), %s, ["v"], [%s])' % (frame_expr(), "" if method == "asfreq" else method, lit([us(t) for t in exp.index]), lit([shown(v) for v in exp.values]))))
    # shift by frequency
    for rule, n in (("D", 3), ("h", -5), ("ME", 2), ("B", 4), ("MS", -1), ("W", 1), ("QE", 1)):
        exp = series().shift(n, freq=rule)
        out.append(("shift_time_%s_%d" % (rule, n), 'tt_resample_is(frame_shift_time(%s, "t", "%s", %d), %s, ["v"], [%s])' % (frame_expr(), rule, n, lit([us(t) for t in exp.index]), lit([shown(v) for v in exp.values]))))
    # at_time / between_time
    idx = pd.date_range("2024-01-01 00:00", periods=60, freq="37min")
    vals = [float(i) for i in range(60)]
    big = pd.Series(vals, index=idx, name="v")
    bst = [str(t) for t in idx]
    for at in ("09:14", "00:00", "12:00:00"):
        exp = big.at_time(at)
        out.append(("at_time_" + at.replace(":", "_"), 'tt_resample_is(frame_at_time(%s, "t", "%s"), %s, ["v"], [%s])' % (frame_expr(bst, vals), at, lit([us(t) for t in exp.index]), lit([shown(v) for v in exp.values]))))
    for start, end in (("09:00", "17:00"), ("22:00", "03:00"), ("00:00", "00:00"), ("09:14", "11:28")):
        for inc in ("both", "left", "right", "neither"):
            exp = big.between_time(start, end, inclusive=inc)
            out.append(("between_%s_%s_%s" % (start.replace(":", ""), end.replace(":", ""), inc), 'tt_resample_is(frame_between_time(%s, "t", "%s", "%s", "%s"), %s, ["v"], [%s])' % (frame_expr(bst, vals), start, end, inc, lit([us(t) for t in exp.index]), lit([shown(v) for v in exp.values]))))
    # infer_freq (pandas answers WOM-4FRI for a LWOM-FRI series, which does not reproduce it; not mirrored)
    inferred = [
        pd.date_range("2024-01-01", periods=6, freq="D"), pd.date_range("2024-01-01", periods=6, freq="2D"), pd.date_range("2024-01-01", periods=6, freq="h"), pd.date_range("2024-01-01", periods=6, freq="15min"),
        pd.date_range("2024-01-01", periods=6, freq="s"), pd.date_range("2024-01-01", periods=6, freq="250ms"), pd.date_range("2024-01-01", periods=6, freq="W"), pd.date_range("2024-01-01", periods=6, freq="W-FRI"),
        pd.date_range("2024-01-01", periods=6, freq="2W"), pd.date_range("2024-01-01", periods=10, freq="B"), pd.date_range("2024-01-01", periods=8, freq="ME"), pd.date_range("2024-01-01", periods=8, freq="MS"),
        pd.date_range("2024-01-01", periods=8, freq="BME"), pd.date_range("2024-01-01", periods=8, freq="BMS"), pd.date_range("2024-01-01", periods=8, freq="QE-DEC"), pd.date_range("2024-01-01", periods=8, freq="QS-JAN"),
        pd.date_range("2024-01-01", periods=8, freq="QE-NOV"), pd.date_range("2024-01-01", periods=6, freq="YE-DEC"), pd.date_range("2024-01-01", periods=6, freq="YS-JUL"), pd.date_range("2024-01-01", periods=6, freq="BYE"),
        pd.date_range("2024-01-01", periods=6, freq="2ME"), pd.date_range("2024-01-01", periods=6, freq="3MS"), pd.date_range("2024-01-01", periods=6, freq="SME"), pd.date_range("2024-01-01", periods=6, freq="SMS"),
        pd.date_range("2024-01-01", periods=6, freq="WOM-2MON"), pd.date_range("2024-01-01", periods=6, freq="2YS"), pd.date_range("2024-01-01", periods=6, freq="3h"),
        pd.DatetimeIndex(["2024-01-01", "2024-01-02", "2024-01-04", "2024-01-08"]), pd.DatetimeIndex(["2024-01-01", "2024-01-03"]),
    ]
    for i, ix in enumerate(inferred):
        try:
            exp = pd.infer_freq(ix)
        except Exception:
            continue
        if exp is None:
            exp = ""
        out.append(("infer_freq_%d" % i, 'tt_infer(%s) == "%s"' % (lit([str(t).replace(" ", "T") + "Z" for t in ix]), exp)))
    # ranges
    for start, end, periods, freq in (("2024-01-15", "2025-06-01", None, "M"), ("2024-01-15", None, 5, "Q-DEC"), ("2024-03-01", None, 4, "Y-JUN"), ("2024-03-01", "2024-03-20", None, "D"), ("2024-03-01", None, 5, "W-SUN"), ("2024-03-01", "2024-03-12", None, "B"), ("2024-03-01 10:00", None, 4, "h")):
        kw = {}
        if end:
            kw["end"] = end
        if periods:
            kw["periods"] = periods
        exp = pd.period_range(start, freq=freq, **kw)
        e = 'Some(tt_ts("%sT00:00:00Z"))' % end if end else "None"
        p = "Some(%d)" % periods if periods else "None"
        out.append(("period_range_%s_%s" % (freq.replace("-", "_"), start[:7]), 'tt_cells_of(period_range(tt_ts("%sZ"), %s, %s, "%s")) == %s' % (pd.Timestamp(start).strftime("%Y-%m-%dT%H:%M:%S"), e, p, freq, lit([str(v) for v in exp]))))
    for start, end, periods, freq in (("1h", "6h", None, "h"), ("0s", None, 4, "90min"), ("1d", "4d", None, "1D"), ("2h", "10h", 5, "")):
        kw = {}
        if end:
            kw["end"] = end
        if periods:
            kw["periods"] = periods
        if freq:
            kw["freq"] = freq
        exp = pd.timedelta_range(start, **kw)
        e = 'Some("%s")' % end if end else "None"
        p = "Some(%d)" % periods if periods else "None"
        out.append(("timedelta_range_%s_%s" % (start, freq or "lin"), 'tt_cells_of(timedelta_range("%s", %s, %s, "%s")) == %s' % (start, e, p, freq, lit([str(v) for v in exp]))))
    for start, end, periods, freq, closed in ((0.0, 5.0, None, 1.0, "right"), (0.0, 1.0, 4, None, "left"), (1.5, None, 3, 0.5, "both")):
        kw = {"closed": closed}
        if end is not None:
            kw["end"] = end
        if periods:
            kw["periods"] = periods
        if freq is not None:
            kw["freq"] = freq
        exp = pd.interval_range(start, **kw)
        e = "Some(%r)" % end if end is not None else "None"
        p = "Some(%d)" % periods if periods else "None"
        f = "Some(%r)" % freq if freq is not None else "None"
        out.append(("interval_range_%s_%s" % (start, closed), 'tt_interval_ends(interval_range(%r, %s, %s, %s, "%s")) == %s' % (start, e, p, f, closed, lit([repr(float(v)) for v in list(exp.left) + list(exp.right)]))))
    exp = pd.interval_range(pd.Timestamp("2024-01-01"), periods=3, freq="D")
    out.append(("interval_range_time", 'tt_epoch_us(column_interval_left_ok(interval_range_time(tt_ts("2024-01-01T00:00:00Z"), None, Some(3), "D", "right"))) == %s' % lit([us(t) for t in exp.left])))
    return out


def tz_cases():
    out = []
    st = pd.date_range("2024-03-08 12:00", periods=120, freq="3h", tz="UTC")
    vals = [float(i % 7) + 0.5 for i in range(120)]
    stamps = [str(t.tz_localize(None)) for t in st]
    for zone in ("America/New_York", "Australia/Lord_Howe", "Asia/Kolkata"):
        s = pd.Series(vals, index=st.tz_convert(zone), name="v")
        for rule in ("D", "W", "ME", "h", "6h", "2D"):
            for how in ("sum", "count"):
                exp = getattr(s.resample(rule), how)()
                labels = [us(t.tz_convert("UTC").tz_localize(None)) for t in exp.index]
                col = [str(int(v)) if how == "count" else shown(v) for v in exp.values]
                out.append(("resample_tz_%s_%s_%s" % (zone.split("/")[1], rule, how), 'tt_resample_is(frame_resample(tt_series_tz(%s, [%s], "%s"), "t", "%s", ["v:%s"]), %s, ["v_%s"], [%s])' % (lit([x.replace(" ", "T") + "Z" for x in stamps]), ", ".join("Some(%r)" % v for v in vals), zone, rule, how, lit(labels), how, lit(col))))
    return out

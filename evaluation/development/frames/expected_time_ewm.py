"""Cross-checks ewm against pandas 3.1.1. Used by build_tests_time.py."""
import math

import numpy as np
import pandas as pd

DATA = {
    "clean": [1.5, 2.0, -3.0, 4.25, 0.5, 7.0, 7.0, 7.0, 2.5, -1.0, 8.0, 3.0],
    "gaps": [None, 1.5, None, 2.0, -3.0, None, None, 4.25, 0.5, 7.0, None, 2.5, -1.0, 8.0],
}
OTHER = [0.5, 1.0, 2.0, None, 3.5, 1.0, 0.0, None, 2.0, 4.0, 1.5, 2.5, 3.0, 0.25]


def shown(v):
    if v is None or pd.isna(v):
        return "NA"
    return repr(float(v))


def lit(values):
    return "[" + ", ".join('"%s"' % shown(v) for v in values) + "]"


def col(values, name="v"):
    return 'column_f64_opt("%s", [%s])' % (name, ", ".join("None" if v is None else "Some(%r)" % v for v in values))


def ser(values):
    return pd.Series([np.nan if v is None else v for v in values], dtype="float64")


def spec(kind, param, adjust=True, ignore=False, minp=0):
    expr = {"alpha": "ewm_spec_alpha(%r)", "com": "ewm_spec_com(%r)", "span": "ewm_spec_span(%r)", "halflife": "ewm_spec_halflife(%r)"}[kind] % param
    if not adjust:
        expr = "ewm_with_adjust(%s, false)" % expr
    if ignore:
        expr = "ewm_with_ignore_na(%s, true)" % expr
    if minp:
        expr = "ewm_with_min_periods(%s, %d)" % (expr, minp)
    return expr


def cases():
    out = []
    for kind in ("clean", "gaps"):
        s = ser(DATA[kind])
        c = col(DATA[kind])
        for how, param in (("alpha", 0.3), ("com", 2.5), ("span", 5.0), ("halflife", 2.0), ("alpha", 1.0)):
            for adjust in (True, False):
                for ignore in (False, True):
                    for minp in (0, 3):
                        if kind == "clean" and ignore and minp:
                            continue
                        kw = {how: param, "adjust": adjust, "ignore_na": ignore, "min_periods": minp}
                        e = s.ewm(**kw)
                        tag = "%s_%s_%s_%s_%s_%d" % (kind, how, str(param).replace(".", ""), "adj" if adjust else "noadj", "ign" if ignore else "keep", minp)
                        for func, fn in (("mean", e.mean), ("var", e.var), ("std", e.std), ("var:bias", lambda e=e: e.var(bias=True)), ("std:bias", lambda e=e: e.std(bias=True)), ("sum", e.sum)):
                            if func == "sum" and not adjust:
                                continue
                            out.append(("%s_%s" % (func.replace(":", "_"), tag), 'tt_is(unwrap(column_ewm(%s, %s, "%s")), %s)' % (c, spec(how, param, adjust, ignore, minp), func, lit(list(fn())))))
    # corr and cov
    a = ser(DATA["gaps"]); b = ser(OTHER)
    for adjust in (True, False):
        for ignore in (False, True):
            e = a.ewm(alpha=0.4, adjust=adjust, ignore_na=ignore)
            tag = "%s_%s" % ("adj" if adjust else "noadj", "ign" if ignore else "keep")
            sp = spec("alpha", 0.4, adjust, ignore)
            out.append(("cov_" + tag, 'tt_is(unwrap(column_ewm_cov(%s, %s, %s, false)), %s)' % (col(DATA["gaps"]), col(OTHER, "w"), sp, lit(list(e.cov(b))))))
            out.append(("cov_bias_" + tag, 'tt_is(unwrap(column_ewm_cov(%s, %s, %s, true)), %s)' % (col(DATA["gaps"]), col(OTHER, "w"), sp, lit(list(e.cov(b, bias=True))))))
            out.append(("corr_" + tag, 'tt_is(unwrap(column_ewm_corr(%s, %s, %s)), %s)' % (col(DATA["gaps"]), col(OTHER, "w"), sp, lit(list(e.corr(b))))))
    # times
    stamps = ["2024-01-01 00:00:00", "2024-01-01 00:00:30", "2024-01-01 00:01:30", "2024-01-01 00:05:00", "2024-01-01 00:05:01", "2024-01-01 00:20:00"]
    vals = [1.0, 2.0, None, 4.5, -1.0, 3.0]
    s = pd.Series([np.nan if v is None else v for v in vals])
    t = pd.to_datetime(stamps)
    tcol = 'column_timestamp("t", [%s])' % ", ".join('tt_ts("%sZ")' % x.replace(" ", "T") for x in stamps)
    for adjust in (True, False):
        for ignore in (False, True):
            e = s.ewm(halflife="3min", times=t, adjust=adjust, ignore_na=ignore)
            sp = 'ewm_with_times(%s, "3min")' % spec("alpha", 0.5, adjust, ignore)
            tag = "%s_%s" % ("adj" if adjust else "noadj", "ign" if ignore else "keep")
            out.append(("times_mean_" + tag, 'tt_is(unwrap(column_ewm_times(%s, %s, %s, "mean")), %s)' % (col(vals), tcol, sp, lit(list(e.mean())))))
    out.append(("sum_noadjust_errors", 'tt_code(column_ewm(%s, %s, "sum")) == "E_FRAME_VALUE"' % (col([1.0, 2.0]), spec("alpha", 0.3, False))))
    out.append(("bad_alpha_errors", 'tt_code(column_ewm(%s, ewm_spec_alpha(1.5), "mean")) == "E_FRAME_VALUE"' % col([1.0, 2.0])))
    out.append(("ints", 'tt_is(unwrap(column_ewm(column_i64("v", [1, 2, 4, 8]), ewm_spec_span(3.0), "mean")), %s)' % lit(list(pd.Series([1, 2, 4, 8]).ewm(span=3).mean()))))
    return out

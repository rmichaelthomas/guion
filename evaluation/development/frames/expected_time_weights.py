"""Cross-checks weight functions and weighted rolling windows against scipy and pandas 3.1.1. Used by build_tests_time.py."""
import math

import numpy as np
import pandas as pd
from scipy.signal import windows as W


def shown(v):
    if v is None or (isinstance(v, float) and math.isnan(v)):
        return "NA"
    return repr(float(v))


def lit(values):
    return "[" + ", ".join('"%s"' % shown(v) for v in values) + "]"


TYPES = [("boxcar", {}), ("triang", {}), ("hann", {}), ("hamming", {}), ("general_hamming", {"alpha": 0.6}), ("blackman", {}), ("blackmanharris", {}), ("nuttall", {}), ("flattop", {}),
         ("bartlett", {}), ("parzen", {}), ("bohman", {}), ("barthann", {}), ("cosine", {}), ("lanczos", {}), ("exponential", {"tau": 2.5}), ("tukey", {"alpha": 0.3}),
         ("gaussian", {"std": 1.7}), ("general_gaussian", {"p": 1.5, "sig": 2.0}), ("kaiser", {"beta": 4.0}), ("kaiser_bessel_derived", {"beta": 3.0}), ("taylor", {"nbar": 4, "sll": 30, "norm": True}),
         ("chebwin", {"at": 80}), ("dpss", {"NW": 2.5})]
PARAM_ORDER = {"general_hamming": ["alpha"], "exponential": ["tau"], "tukey": ["alpha"], "gaussian": ["std"], "general_gaussian": ["p", "sig"], "kaiser": ["beta"], "kaiser_bessel_derived": ["beta"],
               "taylor": ["nbar", "sll", "norm"], "chebwin": ["at"], "dpss": ["NW"]}


def params_expr(name, kw):
    order = PARAM_ORDER.get(name, [])
    return "[" + ", ".join(repr(float(kw[k])) for k in order) + "]"


def cases():
    out = []
    for name, kw in TYPES:
        for size in (2, 3, 7, 8, 12):
            if name == "kaiser_bessel_derived" and size % 2:
                continue
            if name == "dpss" and size < 7:
                continue
            fn = getattr(W, name)
            w = fn(size, **kw) if name != "dpss" else W.dpss(size, kw["NW"])
            out.append(("weights_%s_%d" % (name, size), 'tt_weights("%s", %d, %s, %s)' % (name, size, params_expr(name, kw), lit(w))))
    data = [1.5, 2.0, -3.0, 4.25, 0.5, 7.0, 7.0, 3.5, 2.5, -1.0, 8.0, 3.0, 5.5]
    gaps = [1.5, None, 2.0, -3.0, None, 4.25, 0.5, 7.0, None, None, 2.5, -1.0, 8.0]
    for name, kw in (("boxcar", {}), ("triang", {}), ("hamming", {}), ("gaussian", {"std": 1.7}), ("kaiser", {"beta": 4.0}), ("exponential", {"tau": 2.0}), ("blackman", {})):
        for size in (3, 4):
            for center in (False, True):
                for func in ("sum", "mean", "var", "std"):
                    if name == "blackman" and size == 3 and func in ("var", "std"):
                        continue  # the end weights are about -1e-17, so pandas' running update is rounding noise
                    s = pd.Series(data)
                    r = s.rolling(size, win_type=name, center=center)
                    exp = getattr(r, func)(**kw)
                    spec = 'weighted_with_center(weighted_with_params(weighted_window("%s", %d), %s), %s)' % (name, size, params_expr(name, kw), "true" if center else "false")
                    out.append(("weighted_%s_%d_%s_%s" % (name, size, "c" if center else "n", func), 'tt_weighted(%s, %s, "%s", %s)' % (vals(data), spec, func, lit(exp.values))))
            for func in ("sum", "mean", "var"):
                if func == "var" and name == "blackman":
                    continue
                exp = getattr(pd.Series([np.nan if v is None else v for v in gaps]).rolling(size, win_type=name, min_periods=1), func)(**kw)
                spec = 'weighted_with_min_periods(weighted_with_params(weighted_window("%s", %d), %s), 1)' % (name, size, params_expr(name, kw))
                out.append(("weighted_gaps_%s_%d_%s" % (name, size, func), 'tt_weighted(%s, %s, "%s", %s)' % (vals(gaps), spec, func, lit(exp.values))))
    exp = pd.Series(data).rolling(5, win_type="triang", min_periods=2).sum()
    out.append(("weighted_minp", 'tt_weighted(%s, weighted_with_min_periods(weighted_window("triang", 5), 2), "sum", %s)' % (vals(data), lit(exp.values))))
    exp = pd.Series(data).rolling(4, win_type="triang", step=2).sum()
    out.append(("weighted_step", 'tt_weighted(%s, weighted_with_step(weighted_window("triang", 4), 2), "sum", %s)' % (vals(data), lit(exp.values))))
    return out


def vals(values):
    return "[" + ", ".join("None" if v is None else "Some(%r)" % v for v in values) + "]"

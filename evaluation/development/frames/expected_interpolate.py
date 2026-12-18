"""Prints Guion tests for `interpolate.gu` against pandas 3.1.1 and SciPy 1.18. Floats are compared to a
relative 1e-9 (spline and polynomial methods differ in the last digits). Run:

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_interpolate.py > /tmp/interpolate_tests.gu
"""

import numpy as np
import pandas as pd

CASES = []
NAN = np.nan


def g(text):
    return '"' + text + '"'


def shown(v):
    if v is None or v is pd.NA or (isinstance(v, float) and v != v):
        return "NA"
    return repr(float(v))


def lit(values):
    return "[" + ", ".join(g(shown(v)) for v in values) + "]"


def fcol(values, name="f"):
    return 'column_f64_opt("%s", [%s])' % (name, ", ".join("None" if v != v else "Some(%r)" % v for v in values))


def case(name, values, method, x=None, order=None, **kwargs):
    series = pd.Series(values, index=x if x is not None else None, dtype="Float64")
    pk = dict(method=method, **kwargs)
    if order is not None:
        pk["order"] = order
    base = series.astype("float64")
    if method in ("pad", "ffill"):
        result = base.ffill(limit=kwargs.get("limit"))
    elif method in ("bfill", "backfill"):
        result = base.bfill(limit=kwargs.get("limit"))
    else:
        if method == "spline":
            pk["s"] = 0  # pandas 3.1.1 passes SciPy's default smoothing otherwise; Guion interpolates (s=0)
        result = base.interpolate(**pk)
    options = 'interpolate_with_method(interpolate_options(), "%s")' % method
    if order is not None:
        options = "interpolate_with_order(%s, %d)" % (options, order)
    if kwargs.get("limit") is not None:
        options = "interpolate_with_limit(%s, %d)" % (options, kwargs["limit"])
    if kwargs.get("limit_direction"):
        options = 'interpolate_with_limit_direction(%s, "%s")' % (options, kwargs["limit_direction"])
    if kwargs.get("limit_area"):
        options = 'interpolate_with_limit_area(%s, "%s")' % (options, kwargs["limit_area"])
    xcol = 'column_f64("x", [%s])' % ", ".join(repr(float(v)) for v in x) if x is not None else 'column_f64("x", [])'
    expr = "close_cells(unwrap(column_interpolate_with(%s, %s, %s)), %s)" % (fcol(values), xcol, options, lit(list(result)))
    CASES.append((name, expr))


A = [NAN, 1.0, NAN, NAN, 4.0, NAN, 9.0, NAN]
B = [0.5, NAN, NAN, 3.0, NAN, 2.0, NAN, NAN, 8.0, 7.5]
C = [NAN, NAN, 2.0, NAN, NAN, NAN, 5.0, NAN, 3.0, NAN, NAN]
D = [1.0, NAN, 4.0, NAN, 2.0, NAN, 8.0, NAN, 7.0, NAN, 1.0, NAN, 5.0]
UNEVEN = [0.0, 0.5, 2.0, 2.5, 4.0, 7.0, 7.5, 9.0, 12.0, 12.5, 13.0, 15.0, 16.0]
for label, data in [("a", A), ("b", B), ("c", C), ("d", D)]:
    for method in ["linear", "nearest", "zero", "slinear", "pchip", "akima", "cubicspline", "barycentric", "krogh", "from_derivatives", "pad", "bfill", "ffill", "backfill"]:
        if label == "a" and method in ("akima",):
            pass
        case("%s_%s" % (method, label), data, method)
    for method in ["quadratic", "cubic"]:
        try:
            case("%s_%s" % (method, label), data, method)
        except Exception:
            pass
    for order in (1, 2, 3, 5):
        for method in ("spline", "polynomial"):
            try:
                case("%s%d_%s" % (method, order, label), data, method, order=order)
            except Exception:
                pass
case("linear_limit1_forward", D, "linear", limit=1)
case("linear_limit2_both", D, "linear", limit=2, limit_direction="both")
case("linear_limit1_backward", C, "linear", limit=1, limit_direction="backward")
case("linear_inside", C, "linear", limit_area="inside")
case("linear_outside", C, "linear", limit_area="outside")
case("linear_both", C, "linear", limit_direction="both")
case("pad_limit1", C, "pad", limit=1)
case("index_uneven", D, "index", x=UNEVEN)
case("values_uneven", D, "values", x=UNEVEN)
case("cubicspline_uneven", D, "cubicspline", x=UNEVEN)
case("pchip_uneven", D, "pchip", x=UNEVEN)
case("akima_uneven", D, "akima", x=UNEVEN)
case("quadratic_uneven", D, "quadratic", x=UNEVEN)
case("spline3_uneven", D, "spline", x=UNEVEN, order=3)
case("nearest_uneven", D, "nearest", x=UNEVEN)
case("linear_ignores_index", D, "linear", x=UNEVEN)

if __name__ == "__main__":
    for name, expr in CASES:
        print("fn test_interpolate_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))

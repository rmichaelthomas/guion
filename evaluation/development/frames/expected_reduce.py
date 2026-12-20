"""Prints the pandas 3.1.1 values that packages/frames/tests.gu checks for the shared numeric reducers
in `reduce.gu`: sum, prod, mean, median, min, max, std, var, sem, skew, kurt, quantile with each
interpolation, mode and rank with each method. Run with the dev-only requirements:

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 expected_reduce.py

Each line is `kind  name  ...  =  value`; a result pandas gives as NaN is `NA`.
"""

import numpy as np
import pandas as pd

nan = float("nan")

ARRAYS = {
    "a": [2.0, 1.0, 4.0, 7.0, 3.0, 3.0, 9.0],
    "b": [1.0, 2.0, 3.0, 4.0],
    "c": [0.5, -1.25, 3.75, 8.0, 2.0, 2.0, -4.5, 1.0, 6.25, 0.1],
    "d": [5.0],
    "e": [1.0, 2.0],
    "f": [1.0, 2.0, 3.0],
    "g": [3.0, 3.0, 3.0, 3.0],
    "h": [100000001.0, 100000002.0, 100000004.0, 100000007.0],
    "i": [],
}


def cell(value):
    if value is None or value is pd.NA or (isinstance(value, float) and value != value):
        return "NA"
    return repr(float(value))


def reduce(series, func, ddof):
    if func == "count":
        return float(series.count())
    if func == "nunique":
        return float(series.nunique())
    if func in ("std", "var", "sem"):
        return getattr(series, func)(ddof=ddof)
    return getattr(series, func)()


print("# reductions")
for name, values in ARRAYS.items():
    series = pd.Series(values, dtype="float64")
    for func in ["sum", "prod", "mean", "median", "min", "max", "std", "var", "sem", "skew", "kurt", "count", "nunique"]:
        for ddof in ([0, 1, 2] if func in ("std", "var", "sem") else [1]):
            print(f"reduce {name} {func} {ddof} = {cell(reduce(series, func, ddof))}")

print("# skipna and min_count")
gappy = pd.Series([1.0, nan, 3.0, 5.0])
for func in ["sum", "mean", "min", "std", "median"]:
    print(f"skipna {func} true = {cell(getattr(gappy, func)(skipna=True))}")
    print(f"skipna {func} false = {cell(getattr(gappy, func)(skipna=False))}")
print("min_count sum 0 = " + cell(pd.Series([1.0, 2.0]).sum(min_count=0)))
print("min_count sum 2 = " + cell(pd.Series([1.0, 2.0]).sum(min_count=2)))
print("min_count sum 3 = " + cell(pd.Series([1.0, 2.0]).sum(min_count=3)))
print("min_count prod 3 = " + cell(pd.Series([1.0, 2.0]).prod(min_count=3)))
print("min_count prod 2 = " + cell(pd.Series([1.0, 2.0, 3.0]).prod(min_count=2)))
print("empty sum 0 = " + cell(pd.Series([], dtype="float64").sum()))
print("empty sum 1 = " + cell(pd.Series([], dtype="float64").sum(min_count=1)))
print("empty prod 0 = " + cell(pd.Series([], dtype="float64").prod()))

print("# quantile")
QS = [0.0, 0.1, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.9, 1.0]
for name in ["a", "b", "c", "d", "e"]:
    series = pd.Series(ARRAYS[name], dtype="float64")
    for interpolation in ["linear", "lower", "higher", "midpoint", "nearest"]:
        values = [cell(series.quantile(q, interpolation=interpolation)) for q in QS]
        print(f"quantile {name} {interpolation} = {' '.join(values)}")

print("# mode")
for label, values in [("m1", [2.0, 1.0, 2.0, 1.0, 3.0]), ("m2", [1.0, 2.0]), ("m3", [4.0, 4.0, 1.0]), ("m4", [1.5, 1.5, 1.5, 2.5, 2.5]), ("m5", [])]:
    print(f"mode {label} = {' '.join(cell(v) for v in pd.Series(values, dtype='float64').mode())}")

print("# rank (values 3 1 NA 3 2 NA 1)")
data = pd.Series([3.0, 1.0, nan, 3.0, 2.0, nan, 1.0])
for method in ["average", "min", "max", "first", "dense"]:
    for ascending in [True, False]:
        for na_option in ["keep", "top", "bottom"]:
            for pct in [False, True]:
                ranks = data.rank(method=method, ascending=ascending, na_option=na_option, pct=pct)
                print(f"rank {method} {str(ascending).lower()} {na_option} {str(pct).lower()} = {' '.join(cell(v) for v in ranks)}")
data2 = pd.Series([0.5, -2.0, 0.5, 9.0, -2.0, 0.5, 4.0, 4.0])
for method in ["average", "min", "max", "first", "dense"]:
    for ascending in [True, False]:
        ranks = data2.rank(method=method, ascending=ascending)
        print(f"rank2 {method} {str(ascending).lower()} = {' '.join(cell(v) for v in ranks)}")

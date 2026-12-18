"""The same lanes as time.gu in pandas; prints `label median_ms checksum` per lane."""
import os
import statistics
import sys
import time

import numpy as np
import pandas as pd

n = 1000000
ids = np.arange(n, dtype=np.int64)
micros = 1700000000000000 + ids * 37000000
stamps = pd.Series(pd.to_datetime(micros, unit="us"), name="t").astype("datetime64[us]")
x = ((ids * 7919) % 10007).astype(np.float64) / 100.0
base = pd.DataFrame({"t": stamps, "x": x, "level": ids % 10007})
wide = pd.DataFrame({"r": ids // 10, "c": ids % 10, "x": x})
xs = base["x"]
indexed = base.set_index("t")


def resample(rule, aggs):
    out = indexed["x"].resample(rule).agg(aggs)
    return float(len(out)) + float(out.sum().sum() if hasattr(out, "columns") else out.sum())


def pivot():
    pivoted = wide.pivot(index="r", columns="c", values="x")
    return float(len(pivoted)) + float(pivoted[3].sum())


LANES = [
    ("rolling_sum_w10", lambda: float(xs.rolling(10).sum().sum())),
    ("rolling_mean_w10", lambda: float(xs.rolling(10).mean().sum())),
    ("rolling_std_w10", lambda: float(xs.rolling(10).std().sum())),
    ("rolling_var_w10", lambda: float(xs.rolling(10).var().sum())),
    ("rolling_min_w10", lambda: float(xs.rolling(10).min().sum())),
    ("rolling_max_w10", lambda: float(xs.rolling(10).max().sum())),
    ("rolling_median_w10", lambda: float(xs.rolling(10).median().sum())),
    ("rolling_max_w1000", lambda: float(xs.rolling(1000).max().sum())),
    ("ewm_mean", lambda: float(xs.ewm(span=10).mean().sum())),
    ("ewm_std", lambda: float(xs.ewm(span=10).std().sum())),
    ("ewm_sum", lambda: float(xs.ewm(span=10).sum().sum())),
    ("resample_5min", lambda: resample("5min", ["sum", "mean"])),
    ("resample_ME", lambda: resample("ME", ["sum"])),
    ("pivot", pivot),
    ("describe", lambda: float(base[["x", "level"]].describe()["x"].sum())),
    ("year", lambda: float(stamps.dt.year.sum())),
    ("weekday", lambda: float(stamps.dt.day_of_week.sum())),
]

ONLY = os.environ.get("LANE")

for label, function in LANES:
    if ONLY and label != ONLY:
        continue
    check = function()
    samples = []
    for _ in range(7):
        start = time.perf_counter()
        check = function()
        samples.append((time.perf_counter() - start) * 1000.0)
    print(label, repr(float(statistics.median(samples))), repr(float(check)))
    sys.stdout.flush()

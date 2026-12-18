"""The same lanes as round2.gu in pandas; prints `label median_ms checksum` per lane."""
import os
import statistics
import sys
import time

import numpy as np
import pandas as pd

rows = pd.read_csv("data/rows.csv")
x = rows["x"]
y = rows["y"]
group = rows["group"]
ids = rows["id"].to_numpy()
seconds = 1700000000 + ids * 37
stamps = pd.Series(pd.to_datetime(seconds, unit="s")).astype("datetime64[us]")
stamp_text = pd.Series(pd.to_datetime(seconds, unit="s").strftime("%Y-%m-%d %H:%M:%S"))
holes = y.where(ids % 5 != 0)


def total(series):
    return float(series.sum())


def valid_total(series):
    return float(series.sum()) + float(series.count())


def lanes():
    return {
        "add": lambda: total(x + y),
        "floordiv": lambda: total(y // 7.0),
        "abs": lambda: total(y.abs()),
        "round": lambda: total(x.round(2)),
        "ffill": lambda: valid_total(holes.ffill()),
        "fillna": lambda: valid_total(holes.fillna(0.5)),
        "interpolate": lambda: valid_total(holes.interpolate()),
        "rank": lambda: total(x.rank()),
        "sort": lambda: total(x.sort_values()),
        "argsort": lambda: float(np.argsort(x.to_numpy(), kind="stable").sum()),
        "shift": lambda: valid_total(y.shift(1)),
        "diff": lambda: valid_total(y.diff()),
        "cummax": lambda: total(y.cummax()),
        "quantile": lambda: total(x.quantile([0.1, 0.5, 0.9])),
        "mode": lambda: float(len(group.mode())),
        "nunique": lambda: float(x.nunique()),
        "duplicated": lambda: float(x.duplicated().sum()),
        "corr_pearson": lambda: float(x.corr(y)),
        "skew": lambda: float(x.skew()),
        "between": lambda: float(y.between(-5.0, 5.0).sum()),
        "hash": lambda: float((pd.util.hash_array(x.to_numpy()).astype("int64") // 1000000000000).sum()),
        "text_len": lambda: total(stamp_text.str.len()),
        "text_replace": lambda: total(stamp_text.str.replace("-", "/", regex=False).str.len()),
        "text_slice": lambda: total(stamp_text.str.slice(0, 4).str.len()),
        "text_contains_regex": lambda: float(stamp_text.str.contains("[0-9]{4}-1[0-2]-", regex=True).sum()),
        "month": lambda: total(stamps.dt.month),
        "day_of_week": lambda: total(stamps.dt.dayofweek),
        "strftime": lambda: total(stamps.dt.strftime("%Y/%m/%d %H:%M").str.len()),
        "floor_day": lambda: float((stamps.dt.floor("D").astype("int64") // 1000000).sum()),
        "frame_binary": lambda: total((rows[["x", "y"]] * rows[["x", "y"]])["y"]),
        "row_sum": lambda: total(rows[["x", "y"]].sum(axis=1)),
        "value_counts_normalize": lambda: total(group.value_counts(normalize=True)),
        "describe_all": lambda: float(len(rows.describe(include="all"))),
        "rolling_mean": lambda: total(y.rolling(10).mean()),
        "corr_spearman": lambda: float(x.corr(y, method="spearman")),
    }


only = os.environ.get("LANE", "")
for label, fn in lanes().items():
    if only and only != label:
        continue
    check = fn()
    reps = 3 if label in ("corr_spearman", "text_contains_regex", "text_replace") else 7
    samples = []
    for _ in range(reps):
        start = time.perf_counter()
        check = fn()
        samples.append((time.perf_counter() - start) * 1000)
    print(label, statistics.median(samples), check)

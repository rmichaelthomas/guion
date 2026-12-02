"""The same lanes as breadth.gu in pandas; prints `label median_ms checksum` per lane."""
import os
import statistics
import sys
import time

import numpy as np
import pandas as pd

rows = pd.read_csv("data/rows.csv")
lookup = pd.read_csv("data/lookup.csv")
ids = rows["id"].to_numpy()
wide = pd.DataFrame({"r": ids // 10, "c": ids % 10, "x": rows["x"]})
upper = rows["group"].str.upper()
seconds = 1700000000 + ids * 37
stamp_text = pd.Series(pd.to_datetime(seconds, unit="s").strftime("%Y-%m-%d %H:%M:%S"))
stamps = pd.Series(pd.to_datetime(seconds, unit="s")).astype("datetime64[us]")


def grouped():
    return rows.groupby("group", sort=False, dropna=False)["x"]


def seconds_of(series):
    return int(((series.astype("datetime64[us]") - pd.Timestamp(0)) // pd.Timedelta(seconds=1)).sum())


def join(how):
    joined = rows.merge(lookup, on="group", how=how)
    return float(len(joined)) + float(joined["weight"].sum())


def write_jsonl():
    rows.to_json("out_pandas.jsonl", orient="records", lines=True)
    return float(len(rows))


def melt():
    melted = rows.melt(id_vars=["id"], value_vars=["x", "y"])
    return float(len(melted)) + float(melted["value"].sum())


def pivot():
    pivoted = wide.pivot(index="r", columns="c", values="x")
    return float(len(pivoted)) + float(pivoted[3].sum())


def value_counts():
    counts = rows["group"].value_counts()
    return float(len(counts)) + float(counts.sum())


LANES = [
    ("group_std", lambda: float(grouped().std().sum())),
    ("group_var", lambda: float(grouped().var().sum())),
    ("group_median", lambda: float(grouped().median().sum())),
    ("group_nunique", lambda: float(grouped().nunique().sum())),
    ("join_right", lambda: join("right")),
    ("join_outer", lambda: join("outer")),
    ("dedup_group_flag", lambda: float(len(rows.drop_duplicates(subset=["group", "flag"])))),
    ("dedup_x", lambda: float(len(rows.drop_duplicates(subset=["x"])))),
    ("pivot", pivot),
    ("melt", melt),
    ("cumsum", lambda: float(rows["y"].cumsum().sum())),
    ("rolling_mean", lambda: float(rows["y"].rolling(10).mean().sum())),
    ("value_counts", value_counts),
    ("describe", lambda: float(rows[["id", "x", "y"]].describe()["x"].sum())),
    ("contains", lambda: float(upper.str.contains("G5", regex=False).sum())),
    ("lower", lambda: float((upper.str.lower() == "g007").sum())),
    ("parse_timestamp", lambda: float(seconds_of(pd.to_datetime(stamp_text, format="%Y-%m-%d %H:%M:%S")))),
    ("year", lambda: float(stamps.dt.year.sum())),
    ("weekday", lambda: float(stamps.dt.day_of_week.sum())),
    ("write_jsonl", write_jsonl),
]

# LANE=name times that one lane; without it every lane runs.
ONLY = os.environ.get("LANE")

for label, function in LANES:
    if ONLY and label != ONLY:
        continue
    check = function()
    reps = 3 if label == "parse_timestamp" else 7
    samples = []
    for _ in range(reps):
        start = time.perf_counter()
        check = function()
        samples.append((time.perf_counter() - start) * 1000.0)
    print(label, repr(float(statistics.median(samples))), repr(float(check)))
    sys.stdout.flush()

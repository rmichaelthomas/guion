"""The same lanes as textio.gu in pandas; prints `label median_ms checksum` per lane."""
import os
import statistics
import sys
import time

import pandas as pd

rows = pd.read_csv("data/rows.csv")
lookup = pd.read_csv("data/lookup.csv")
if not os.path.exists("data/rows_records.json"):
    rows.to_json("data/rows_records.json", orient="records")
    rows.to_json("data/rows.jsonl", orient="records", lines=True)


def read_opts():
    f = pd.read_csv("data/rows.csv", usecols=["id", "group", "x", "y"], dtype={"id": "int64", "group": str}, na_values=["-", "?"])
    return float(len(f)) + float(f["x"].sum())


def read_plain():
    f = pd.read_csv("data/rows.csv")
    return float(len(f)) + float(f["x"].sum())


def chunked():
    rows_n = 0
    s = 0.0
    for chunk in pd.read_csv("data/rows.csv", chunksize=100000):
        rows_n += len(chunk)
        s += float(chunk["x"].sum())
    return float(rows_n) + s


def quoted():
    f = pd.read_csv("data/rows_quoted.csv")
    return float(len(f)) + float(f["x"].sum())


def quoted_chunked():
    rows_n = 0
    s = 0.0
    for chunk in pd.read_csv("data/rows_quoted.csv", chunksize=100000):
        rows_n += len(chunk)
        s += float(chunk["x"].sum())
    return float(rows_n) + s


def to_csv():
    rows.to_csv("out_pandas.csv", index=False)
    return float(len(rows))


def read_records():
    f = pd.read_json("data/rows_records.json", orient="records")
    return float(len(f)) + float(f["x"].sum())


def read_lines():
    f = pd.read_json("data/rows.jsonl", orient="records", lines=True)
    return float(len(f)) + float(f["x"].sum())


def to_json_records():
    rows.to_json("out_pandas.json", orient="records")
    return float(len(rows))


def to_json_lines():
    rows.to_json("out_pandas.jsonl", orient="records", lines=True)
    return float(len(rows))


def outer():
    j = rows.merge(lookup, on="group", how="outer")
    return float(len(j)) + float(j["weight"].sum())


LANES = [("read_csv_opts", read_opts), ("read_csv", read_plain), ("read_csv_chunked", chunked), ("to_csv", to_csv), ("read_json_records", read_records), ("read_json_lines", read_lines), ("to_json_records", to_json_records), ("to_json_lines", to_json_lines), ("join_outer", outer), ("read_csv_quoted", quoted), ("read_csv_quoted_chunked", quoted_chunked)]
only = os.environ.get("LANE", "")
for label, fn in LANES:
    if only and only != label:
        continue
    check = fn()
    samples = []
    for _ in range(3):
        start = time.perf_counter()
        check = fn()
        samples.append((time.perf_counter() - start) * 1000.0)
    print(label, "%.1f" % statistics.median(samples), check)

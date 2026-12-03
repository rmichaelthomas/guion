"""The pandas lanes: read_parquet (pyarrow engine), read_csv and to_parquet, each timed in-process
after one warm-up call, seven calls, in the same output format as the Guion programs.

    python3 bench_pd.py read_parquet|read_csv|write_parquet
"""

import sys
import time

import pandas as pd

lane = sys.argv[1]


def load():
    if lane == "read_parquet":
        return pd.read_parquet("data/rows.parquet", engine="pyarrow")
    return pd.read_csv("data/rows.csv")


if lane == "write_parquet":
    frame = pd.read_csv("data/rows.csv")
    frame.to_parquet("data/out_pandas.parquet", engine="pyarrow", index=False)
    for _ in range(7):
        start = time.perf_counter()
        frame.to_parquet("data/out_pandas.parquet", engine="pyarrow", index=False)
        print(round((time.perf_counter() - start) * 1000))
    frame = pd.read_parquet("data/out_pandas.parquet", engine="pyarrow")
else:
    frame = load()
    for _ in range(7):
        start = time.perf_counter()
        frame = load()
        print(round((time.perf_counter() - start) * 1000))
print(len(frame))
print(repr(float(frame["x"].sum())))
print(int(frame["x"].count()))
print(int(frame["id"].sum()))

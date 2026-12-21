"""The pandas lanes for ORC (pyarrow under read_orc and to_orc), timed in-process after one warm-up call,
seven calls, in the same output format as the Guion programs.

    python3 bench_pd.py read_orc|read_orc_filtered|read_orc_zstd|read_orc_none|write_orc|write_orc_zstd|write_orc_none
"""

import sys
import time

import pandas as pd

lane = sys.argv[1]
FILES = {"read_orc": "rows.orc", "read_orc_filtered": "rows.orc", "read_orc_zstd": "rows.zstd.orc", "read_orc_none": "rows.none.orc"}
CODEC = {"write_orc": "zlib", "write_orc_zstd": "zstd", "write_orc_none": "uncompressed"}

if lane in CODEC:
    frame = pd.read_csv("data/rows.csv")
    target = f"data/out_pandas_{lane}.orc"
    frame.to_orc(target, engine="pyarrow", index=False, engine_kwargs={"compression": CODEC[lane]})
    for _ in range(7):
        start = time.perf_counter()
        frame.to_orc(target, engine="pyarrow", index=False, engine_kwargs={"compression": CODEC[lane]})
        print(round((time.perf_counter() - start) * 1000))
    frame = pd.read_orc(target)
else:
    path = "data/" + FILES[lane]

    def load():
        frame = pd.read_orc(path)
        if lane == "read_orc_filtered":  # read_orc has no filters: the rows are chosen after the whole file is read
            frame = frame[(frame["id"] >= 400000) & (frame["id"] < 410000)]
        return frame

    frame = load()
    for _ in range(7):
        start = time.perf_counter()
        frame = load()
        print(round((time.perf_counter() - start) * 1000))
print(len(frame))
print(repr(float(frame["x"].sum())))
print(int(frame["x"].count()))
print(int(frame["id"].sum()))

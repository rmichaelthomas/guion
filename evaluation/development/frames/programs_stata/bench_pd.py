
import sys, time
import pandas as pd
lane = sys.argv[1]
def load():
    return pd.read_stata("data/rows114.dta" if lane == "read_dta_114" else "data/rows118.dta")
def store(frame):
    if lane == "write_dta_114": frame.to_stata("data/out_pandas114.dta", write_index=False)
    else: frame.to_stata("data/out_pandas118.dta", version=118, write_index=False)
if lane.startswith("write"):
    frame = pd.read_csv("data/rows.csv")
    store(frame)
    for _ in range(7):
        start = time.perf_counter(); store(frame); print(round((time.perf_counter() - start) * 1000))
else:
    frame = load()
    for _ in range(7):
        start = time.perf_counter(); frame = load(); print(round((time.perf_counter() - start) * 1000))
print(len(frame)); print(repr(float(frame["x"].sum()))); print(int(frame["x"].count())); print(int(frame["id"].sum()))

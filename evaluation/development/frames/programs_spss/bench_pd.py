
import sys, time
import pandas as pd
lane = sys.argv[1]
path = {"read_sav_plain": "data/rows_plain.sav", "read_sav_bytecode": "data/rows_bytecode.sav", "read_zsav": "data/rows.zsav"}[lane]
def load():
    return pd.read_spss(path)
frame = load()
for _ in range(7):
    start = time.perf_counter(); frame = load(); print(round((time.perf_counter() - start) * 1000))
print(len(frame)); print(repr(float(frame["x"].sum()))); print(int(frame["x"].count())); print(int(frame["id"].sum()))

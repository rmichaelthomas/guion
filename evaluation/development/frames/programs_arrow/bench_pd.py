
import sys, time
import pandas as pd
import pyarrow as pa
import pyarrow.feather as feather
import pyarrow.ipc as ipc
lane, mode = sys.argv[1], sys.argv[2]   # mode: pandas (the comparison a user makes) or pyarrow (tables, no pandas)
PATH = {"read_feather": "data/rows.lz4.feather", "read_feather_zstd": "data/rows.zstd.feather", "read_feather_none": "data/rows.none.feather"}
def load():
    if lane in PATH:
        return pd.read_feather(PATH[lane]) if mode == "pandas" else feather.read_table(PATH[lane])
    table = ipc.open_stream("data/rows.arrows").read_all()
    return table.to_pandas() if mode == "pandas" else table
def store(frame):
    if mode == "pyarrow":
        if lane == "write_feather": feather.write_feather(frame, "data/out_pandas.lz4.feather")
        elif lane == "write_feather_none": feather.write_feather(frame, "data/out_pandas.none.feather", compression="uncompressed")
        else:
            with pa.OSFile("data/out_pandas.arrows", "wb") as sink:
                w = ipc.new_stream(sink, frame.schema); w.write_table(frame); w.close()
    elif lane == "write_feather": frame.to_feather("data/out_pandas.lz4.feather")
    elif lane == "write_feather_none": frame.to_feather("data/out_pandas.none.feather", compression="uncompressed")
    else:
        table = pa.Table.from_pandas(frame)
        with pa.OSFile("data/out_pandas.arrows", "wb") as sink:
            w = ipc.new_stream(sink, table.schema); w.write_table(table); w.close()
if lane.startswith("write"):
    frame = pd.read_csv("data/rows.csv")
    if mode == "pyarrow": frame = pa.Table.from_pandas(frame)
    store(frame)
    for _ in range(7):
        start = time.perf_counter(); store(frame); print(round((time.perf_counter() - start) * 1000))
    frame = pd.read_csv("data/rows.csv")
else:
    frame = load()
    for _ in range(7):
        start = time.perf_counter(); frame = load(); print(round((time.perf_counter() - start) * 1000))
    if mode == "pyarrow": frame = frame.to_pandas()
print(len(frame)); print(repr(float(frame["x"].sum()))); print(int(frame["x"].count())); print(int(frame["id"].sum()))

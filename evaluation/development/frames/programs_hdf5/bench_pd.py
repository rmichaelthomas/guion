
import sys, time, warnings
import pandas as pd
warnings.simplefilter("ignore")
lane = sys.argv[1]
READ = {
    "read_fixed": lambda: pd.read_hdf("data/fixed.h5", "rows"),
    "read_table": lambda: pd.read_hdf("data/table.h5", "rows"),
    "read_table_zlib": lambda: pd.read_hdf("data/table_zlib.h5", "rows"),
    "read_where": lambda: pd.read_hdf("data/table_dc.h5", "rows", where="id >= 400000 & id < 410000"),
}
WRITE = {
    "write_fixed": lambda f: f.to_hdf("data/out_pandas_fixed.h5", key="rows", mode="w", format="fixed"),
    "write_table": lambda f: f.to_hdf("data/out_pandas_table.h5", key="rows", mode="w", format="table"),
    "write_table_noindex": lambda f: f.to_hdf("data/out_pandas_table2.h5", key="rows", mode="w", format="table", index=False),
    "write_table_zlib": lambda f: f.to_hdf("data/out_pandas_zlib.h5", key="rows", mode="w", format="table", complevel=5, complib="zlib"),
}
if lane in WRITE:
    frame = pd.read_csv("data/rows.csv")
    WRITE[lane](frame)
    for _ in range(7):
        start = time.perf_counter(); WRITE[lane](frame); print(round((time.perf_counter() - start) * 1000))
else:
    frame = READ[lane]()
    for _ in range(7):
        start = time.perf_counter(); frame = READ[lane](); print(round((time.perf_counter() - start) * 1000))
print(len(frame)); print(repr(float(frame["x"].sum()))); print(int(frame["x"].count())); print(int(frame["id"].sum()))

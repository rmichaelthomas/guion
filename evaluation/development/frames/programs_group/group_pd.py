import time
import numpy as np
import pandas as pd

n = 1000000
steps = np.arange(n, dtype=np.int64)
big = pd.DataFrame({"k1": (steps * 7919) % 1000, "k2": steps % 10, "jk": (steps * 104729) % 100000, "v": (steps % 1000) * 0.5, "w": (steps % 77).astype(float), "u": steps.astype(float) * 1.0000001})
ids = np.arange(100000, dtype=np.int64)
right = pd.DataFrame({"jk": ids, "label": ids.astype(float) * 0.25})


def timed(label, fn, reps=3):
    best = 1e18
    rows = 0
    for r in range(reps + 1):
        t = time.perf_counter()
        rows = fn()
        e = (time.perf_counter() - t) * 1000
        if r > 0 and e < best:
            best = e
    print(label, best, rows)


timed("groupby_sum", lambda: len(big.groupby("k1")["v"].sum()))
timed("groupby_mean", lambda: len(big.groupby("k1")["v"].mean()))
timed("groupby_two_keys", lambda: len(big.groupby(["k1", "k2"]).agg({"v": "sum", "w": "mean"})))
timed("merge_inner", lambda: len(big.merge(right, on="jk", how="inner")))
timed("merge_left", lambda: len(big.merge(right, on="jk", how="left")))
timed("pivot_table", lambda: len(big.pivot_table(index="k1", columns="k2", values="v", aggfunc="sum")))
timed("drop_duplicates", lambda: len(big.drop_duplicates(subset=["u"])))

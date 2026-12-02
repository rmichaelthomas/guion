import sys
import time

import numpy as np
import pandas as pd

count = 1_000_000
x = pd.Series(np.arange(count) * 0.001, name="x")
frame = pd.DataFrame({"x": x, "y": x.copy()})
scale, shift = 2.0, 1.0


def timed(label, work, reps=5, inner=1):
    best = 1e18
    for round_ in range(reps + 1):
        start = time.perf_counter()
        for _ in range(inner):
            result = work()
        elapsed = (time.perf_counter() - start) * 1000.0 / inner
        if round_ > 0:
            best = min(best, elapsed)
    print(f"{label} {best!r} {float(result.sum())!r}")


timed("closure", lambda: x.map(lambda v: v * scale + shift))
timed("vector", lambda: x * 2.0 + 1.0, inner=50)
timed("apply", lambda: frame.apply(lambda row: row["x"] * scale + row["y"], axis=1), reps=1)

"""The pandas side of bench_binary.py: one warm-up call and five timed calls of the reader for the file named
by the first argument, in the output format of read_binary.gu.

    python3 bench_pd.py FILE COLUMN
"""

import sys
import time
import warnings

import pandas as pd

warnings.filterwarnings("ignore")
path, column = sys.argv[1], sys.argv[2]


def load():
    if path.endswith(".sas7bdat"):
        return pd.read_sas(path, format="sas7bdat", encoding="utf-8")
    if path.endswith(".xlsb"):
        return pd.read_excel(path, engine="pyxlsb")
    return pd.read_excel(path, engine="xlrd")


frame = load()
for _ in range(5):
    start = time.perf_counter()
    frame = load()
    print((time.perf_counter() - start) * 1000)
print(len(frame))
print(float(frame[column].sum()))
print(int(frame[column].count()))

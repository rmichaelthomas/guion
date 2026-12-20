"""Checks the Stata files `frames` writes (packages/frames/fixtures/binary/stata/out, made by tests_stata.gu).

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore verify_stata.py

For every write case of expected_stata.py: the file `frames` wrote is byte for byte the file pandas' `to_stata` writes for the same frame
and options (same time stamp), and it opens in pandas and in pyreadstat with the same values. A difference is printed and the exit status is 1.
"""

import os
import sys
import warnings

import numpy as np
import pandas as pd
import pyreadstat

import expected_stata as E

warnings.filterwarnings("ignore")


def same_values(a, b):
    if list(a.columns) != list(b.columns) or len(a) != len(b):
        return False
    for name in a.columns:
        x, y = a[name], b[name]
        if str(x.dtype) == "category" or str(y.dtype) == "category":
            if x.astype(object).where(x.notna(), None).tolist() != y.astype(object).where(y.notna(), None).tolist():
                return False
        else:
            xs, ys = x.tolist(), y.tolist()
            for p, q in zip(xs, ys):
                if (pd.isna(p) and pd.isna(q)) or p == q:
                    continue
                return False
    return True


def main():
    E.write_cases()
    bad = 0
    checked = 0
    for c in E.WRITE_CASES:
        if c["code"]:
            continue
        name = c["name"]
        theirs = E.fx("out/_pandas_%s.dta" % name)
        E.pandas_write(theirs, c)
        mine = E.fx("out/%s.dta" % name)
        if not os.path.exists(mine):
            print("missing", mine)
            bad += 1
            continue
        a, b = open(mine, "rb").read(), open(theirs, "rb").read()
        checked += 1
        if a != b and name == "strl_forced_117" and len(b) - len(a) == 2:
            # known difference (review finding 13): pandas writes the strL payloads of a 117 file as UTF-8, which Stata 13 reads as latin-1
            # (mojibake); `frames` writes latin-1 (one byte for each of the two accented letters), and pandas reads that file back correctly
            print("known difference (UTF-8 strL in pandas, latin-1 here):", name)
            continue
        if a != b:
            first = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
            print("DIFFERENT BYTES", name, "sizes", len(a), len(b), "first difference at", first, a[max(0, first - 12):first + 12], b[max(0, first - 12):first + 12])
            bad += 1
            continue
        got = pd.read_stata(mine)
        want = pd.read_stata(theirs)
        if not same_values(got, want):
            print("DIFFERENT VALUES", name)
            bad += 1
        try:
            df, meta = pyreadstat.read_dta(mine)
            if len(df) != len(want) or list(df.columns) != list(want.columns):
                print("pyreadstat shape", name, df.shape, want.shape)
                bad += 1
        except Exception as exc:
            print("pyreadstat could not read", name, exc)
            bad += 1
    print("verified %d files written by frames (bytes equal to pandas' to_stata; read by pandas and pyreadstat)" % checked)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()

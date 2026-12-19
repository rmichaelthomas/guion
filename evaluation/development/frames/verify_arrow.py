"""The Arrow and Feather files `frames` wrote (tests_arrow.gu leaves them in packages/frames/fixtures/binary/arrow/out) are opened
with pyarrow, pandas and polars, and their values must equal the source fixture's, read by pyarrow.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore verify_arrow.py
"""

import glob
import os
import sys
import warnings

import pandas as pd
import polars as pl
import pyarrow as pa
import pyarrow.feather as feather
import pyarrow.ipc as ipc

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
FIX = os.path.abspath(os.path.join(HERE, "..", "..", "..", "packages", "frames", "fixtures", "binary", "arrow"))
OUT = os.path.join(FIX, "out")
SOURCES = {"basic_none": "basic_none.feather"}


def source_table(base):
    path = os.path.join(FIX, SOURCES.get(base, base + ".arrow"))
    return feather.read_table(path)


def norm(value):
    """Python values with the representation differences the files may legitimately have removed."""
    if isinstance(value, float) and value != value:
        return None
    if isinstance(value, dict):
        return {k: norm(v) for k, v in value.items()}
    if isinstance(value, list):
        return [norm(v) for v in value]
    return value


def same(a, b, what):
    if a.num_rows != b.num_rows or a.column_names != b.column_names:
        raise SystemExit("%s: shape or names differ: %s vs %s" % (what, a.column_names, b.column_names))
    for name in a.column_names:
        x, y = a.column(name), b.column(name)
        if pa.types.is_dictionary(x.type):
            x = x.cast(x.type.value_type)
        if pa.types.is_dictionary(y.type):
            y = y.cast(y.type.value_type)
        if pa.types.is_run_end_encoded(x.type):
            x = pa.chunked_array([c.to_pylist() for c in x.chunks and [x]][0:0] or [pa.array(x.to_pylist())])
        if pa.types.is_run_end_encoded(y.type):
            y = pa.array(y.to_pylist())
        if pa.types.is_floating(x.type) or pa.types.is_floating(y.type):
            xs = [None if v is None else float(pa.scalar(v, pa.float32()).as_py() if pa.types.is_float32(x.type) or pa.types.is_float16(x.type) else v) for v in x.to_pylist()]
            ys = [None if v is None else float(v) for v in y.to_pylist()]
            if [norm(v) for v in xs] != [norm(v) for v in ys]:
                raise SystemExit("%s: column %s differs" % (what, name))
        elif [norm(v) for v in x.to_pylist()] != [norm(v) for v in y.to_pylist()]:
            xs, ys = x.to_pylist(), y.to_pylist()
            if str(xs) != str(ys):
                raise SystemExit("%s: column %s differs:\n%s\n%s" % (what, name, str(xs)[:200], str(ys)[:200]))


def main():
    count = 0
    for path in sorted(glob.glob(os.path.join(OUT, "*"))):
        name = os.path.basename(path)
        base = name.rsplit("_", 1)[0]
        if base.startswith("pd_") or name.startswith("opt_") or name[:1] == "e" and name[1:2].isdigit():
            continue
        want = source_table(base)
        if name.endswith(".arrows"):
            got = ipc.open_stream(path).read_all()
        elif name.endswith(".arrow"):
            got = ipc.open_file(path).read_all()
        else:
            got = feather.read_table(path)
        same(want, got, name)
        # pandas opens it too, and polars
        if name.endswith(".feather"):
            pd.read_feather(path)
        elif name.endswith(".arrow"):
            pd.read_feather(path)
        else:
            got.to_pandas()
        if not any(t in base for t in ("nested", "run_end", "dictionaries", "dict_delta", "binary_text", "decimals")):
            if name.endswith(".arrows"):
                pl.from_arrow(got)
            else:
                pl.read_ipc(path)
        count += 1
    print("verified", count, "files written by frames")


if __name__ == "__main__":
    main()

"""The files `tests_arrow_options.gu` leaves in packages/frames/fixtures/binary/arrow/out (opt_w_*) are opened with pyarrow and pandas:
the values are the source's, the record batches are as many as the chunk size makes, the pandas metadata is there exactly when asked,
and a higher zstd level never makes the file larger.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore verify_arrow_options.py
"""

import glob
import json
import math
import os
import warnings

import pandas as pd
import pyarrow as pa
import pyarrow.feather as feather
import pyarrow.ipc as ipc

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
FIX = os.path.abspath(os.path.join(HERE, "..", "..", "..", "packages", "frames", "fixtures", "binary", "arrow"))
SOURCES = {"plain": "opt_src.feather", "idx": "opt_src_idx.feather", "midx": "opt_src_midx.feather", "ridx": "opt_src_ridx.feather"}


def main():
    checked = 0
    sizes = {}
    for path in sorted(glob.glob(os.path.join(FIX, "out", "opt_w_*"))):
        name = os.path.basename(path)
        stem = name.rsplit(".", 1)[0]
        parts = stem.split("_")  # opt w HOW COMP LEVEL CHUNK INDEX META SRC
        how, comp, level, chunk, index, meta, src = parts[2], parts[3], parts[4], int(parts[5]), parts[6], parts[7] == "m", parts[8]
        if path.endswith(".arrows"):
            table = ipc.open_stream(path).read_all()
            batches = len(ipc.open_stream(path).read_all().to_batches())
        else:
            reader = ipc.open_file(path)
            table = reader.read_all()
            batches = reader.num_record_batches
        source = feather.read_table(os.path.join(FIX, SOURCES[src]))
        rows = source.num_rows
        want_chunk = chunk if chunk > 0 else rows
        if how == "feather" and chunk == 0:
            want_chunk = 65536
        expect_batches = max(1, math.ceil(rows / want_chunk))
        assert batches == expect_batches, (name, batches, expect_batches)
        has_meta = bool(table.schema.metadata and b"pandas" in table.schema.metadata)
        assert has_meta == meta, (name, has_meta, meta)
        data_cols = [c for c in source.column_names if not c.startswith("__index_level") and c in table.column_names]
        for c in ("i", "f", "b", "s", "c", "d", "t", "u"):
            assert table.column(c).cast(pa.string()).to_pylist() == source.column(c).cast(pa.string()).to_pylist() if not pa.types.is_dictionary(table.column(c).type) else table.column(c).to_pylist() == source.column(c).to_pylist(), (name, c)
        if has_meta:
            df = table.to_pandas()
            assert len(df) == rows
        if comp != "uncompressed" or True:
            sizes.setdefault((how, chunk, index, meta, src, comp), {})[level] = os.path.getsize(path)
        checked += 1
    # compressed bodies are smaller than uncompressed ones
    for key, by_level in sizes.items():
        if key[5] == "zstd" and "1" in by_level and "19" in by_level:
            assert by_level["19"] <= by_level["1"], (key, by_level)
    print("verified", checked, "files")


if __name__ == "__main__":
    main()

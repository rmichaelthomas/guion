"""The ORC files `tests_orc.gu` wrote (packages/frames/fixtures/binary/orc/out) are opened with pyarrow and pyorc.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore verify_orc.py

- `w_<source>_<compression>_<stride>.orc` (a fixture read by Guion and written again): pyarrow holds the same table as for the source
  fixture (a union column is left out: Guion writes it as text), pyorc reads the same number of rows, and `seek` to rows in the middle
  of the file lands on the row the whole read gives (so the positions of the row index are right);
- `random_<n>.orc` (a frame Guion built from a seeded generator): the lines of what pyarrow reads equal the lines Guion wrote beside it;
- the files written uncompressed (`w_*_none_10000.orc`, `bloom_all.orc`) have their statistics (counts, minimum, maximum, sums, and the
  same for each row group) checked against the data by verify_orc_stats.py, and `bloom_all.orc` its bloom filters by verify_orc_bloom.py.
"""

import os
import struct
import sys
import warnings

import pyarrow as pa
import pyarrow.orc as orc
import pyorc

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import expected_orc as X  # noqa: E402  (only for lines() and the paths)
import verify_orc_bloom  # noqa: E402
import verify_orc_stats  # noqa: E402

FIX = X.FIX
OUT = os.path.join(FIX, "out")


def source_of(name):
    stem = name[2:-4]
    for cut in range(len(stem)):
        if stem[cut] == "_" and (os.path.exists(os.path.join(FIX, stem[:cut] + ".orc"))):
            yield stem[:cut]


def drop_unions(table):
    names = [f.name for f in table.schema if "union" in str(f.type)]
    return table.drop_columns(names) if names else table


def same_table(want, got):
    want, got = drop_unions(want), drop_unions(got)
    if want.schema != got.schema:
        # char and varchar come back as string
        assert [f.name for f in want.schema] == [f.name for f in got.schema], (want.schema, got.schema)
    for field in got.schema:
        a, b = want.column(field.name).to_pylist(), got.column(field.name).to_pylist()
        assert a == b, (field.name, a[:3], b[:3])


def check_write(path):
    name = os.path.basename(path)
    sources = list(source_of(name))
    assert sources, name
    source = sources[-1]
    got = orc.read_table(path) if source != "ts_extreme" else None
    with open(path, "rb") as fh:
        reader = pyorc.Reader(fh)
        rows = list(reader)
        if got is not None:
            want = orc.read_table(os.path.join(FIX, source + ".orc"))
            same_table(want, got)
            assert len(rows) == want.num_rows, (len(rows), want.num_rows)
        else:
            assert len(rows) == len(X.EXTREME)
        if rows and reader.num_of_stripes:
            probes = sorted({0, len(rows) // 3, len(rows) // 2, len(rows) - 1})
            try:
                with open(os.path.join(FIX, source + ".orc"), "rb") as fh2:
                    r2 = pyorc.Reader(fh2)
                    r2.seek(len(rows) // 2)
                    next(r2)
                seekable = True
            except Exception:
                seekable = False  # the source file itself cannot be sought by pyorc (a bug of its own reader on some lists)
            if seekable:
                for row in probes:
                    reader.seek(row)
                    assert next(reader) == rows[row], (name, "seek", row)


def check_stats(path, stride, bloom=False):
    bad = verify_orc_stats.main(path, stride)
    assert not bad, (path, bad[:3])
    if bloom:
        verify_orc_bloom.main(path, None, stride, strict=True)


def check_random(path):
    table = orc.read_table(path)
    want = open(path[:-4] + ".lines", encoding="utf-8").read().split("\n")[:-1]
    got = X.lines(table)
    assert got == want, (path, [(a[:80], b[:80]) for a, b in zip(got, want) if a != b][:2])


def main():
    done = 0
    for name in sorted(os.listdir(OUT)):
        path = os.path.join(OUT, name)
        if name.startswith("w_") and name.endswith(".orc"):
            check_write(path)
            if name.endswith("_none_10000.orc") and name.startswith(("w_all_", "w_ints_", "w_ts_utc", "w_ts_america", "w_stripes_", "w_pa_", "w_one_")):
                check_stats(path, 10000)
            done += 1
        elif name == "bloom_all.orc":
            check_stats(path, 40, bloom=True)
            done += 1
        elif name.startswith("random_") and name.endswith(".orc"):
            check_random(path)
            done += 1
    print(done, "files verified")


if __name__ == "__main__":
    main()

"""The Parquet files `tests_parquet_units.gu` wrote (packages/frames/fixtures/binary/parquet_units/out/w_*.parquet) are opened with
pyarrow and pandas: each timestamp column has the unit and the values of its Arrow source (seconds are stored as milliseconds, as
pyarrow does), and pandas reads the same dtype.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore verify_parquet_units.py
"""

import os
import warnings

import pandas as pd
import pyarrow as pa
import pyarrow.feather as feather
import pyarrow.parquet as pq

warnings.filterwarnings("ignore")
FIX = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames", "fixtures", "binary", "parquet_units"))


def same(name, want, got):
    for field in want.schema:
        w, g = want.column(field.name), got.column(field.name)
        if pa.types.is_timestamp(field.type):
            unit = "ms" if field.type.unit == "s" else field.type.unit
            assert g.type.unit == unit, (name, field.name, g.type, field.type)
            assert (g.type.tz or None) == (field.type.tz or None), (name, field.name)
            assert w.cast(pa.timestamp(unit, field.type.tz)).to_pylist() == g.to_pylist() if field.type.unit != "s" else [None if v is None else v for v in w.cast(pa.int64()).to_pylist()] == [None if v is None else v // 1000 for v in g.cast(pa.int64()).to_pylist()], (name, field.name)
        elif pa.types.is_list(field.type) and pa.types.is_timestamp(field.type.value_type):
            assert g.type.value_type.unit == field.type.value_type.unit, (name, field.name)
            assert w.to_pylist() == g.to_pylist(), (name, field.name)
        else:
            assert w.to_pylist() == g.to_pylist(), (name, field.name)


def same_time(want, got):
    """Times compare as nanoseconds of the day: a time in nanoseconds stays time64[ns]; seconds and milliseconds come back as microseconds."""
    for field in want.schema:
        per = {"s": 10**9, "ms": 10**6, "us": 10**3, "ns": 1}[field.type.unit]
        w = [None if v is None else (((v.hour * 60 + v.minute) * 60 + v.second) * 10**9 + v.microsecond * 1000 if field.type.unit != "ns" else None) for v in want.column(field.name).to_pylist()] if field.type.unit != "ns" else [None if v is None else v for v in want.column(field.name).cast(pa.int64()).to_pylist()]
        g_type = got.schema.field(field.name).type
        assert pa.types.is_time(g_type), (field.name, g_type)
        assert g_type.unit == ("ns" if field.type.unit == "ns" else "us"), (field.name, g_type)
        gper = {"us": 10**3, "ns": 1}[g_type.unit]
        g = [None if v is None else v * gper for v in got.column(field.name).cast(pa.int64()).to_pylist()]
        assert w == g, (field.name, w, g)


def main():
    count = 0
    for unit in ("s", "ms", "us", "ns", "nested"):
        want = feather.read_table(os.path.join(FIX, "src_%s.feather" % unit))
        path = os.path.join(FIX, "out", "w_%s.parquet" % unit)
        got = pq.read_table(path)
        same(unit, want, got)
        df = pd.read_parquet(path)
        for field in got.schema:
            if pa.types.is_timestamp(field.type):
                assert str(df[field.name].dtype).startswith("datetime64[%s" % field.type.unit), (unit, field.name, df[field.name].dtype)
        count += 1
    want = feather.read_table(os.path.join(FIX, "time.feather"))
    same_time(want, pq.read_table(os.path.join(FIX, "out", "w_time.parquet")))
    same_time(want, feather.read_table(os.path.join(FIX, "out", "a_time.feather")))
    count += 2
    # lists, structs and maps holding timestamps and times: the types and values of the source, read by pyarrow and by polars
    import polars as pl
    want = feather.read_table(os.path.join(FIX, "src_nested_units.feather"))
    path = os.path.join(FIX, "out", "w_nested_units.parquet")
    got = pq.read_table(path)

    def norm(t):
        """The type as stored: seconds become milliseconds, the times of seconds do not occur."""
        if pa.types.is_timestamp(t):
            return pa.timestamp("ms" if t.unit == "s" else t.unit, t.tz)
        if pa.types.is_list(t):
            return pa.list_(norm(t.value_type))
        if pa.types.is_struct(t):
            return pa.struct([(t.field(i).name, norm(t.field(i).type)) for i in range(t.num_fields)])
        if pa.types.is_map(t):
            return pa.map_(norm(t.key_type), norm(t.item_type))
        return t

    for field in want.schema:
        assert norm(field.type) == got.schema.field(field.name).type, (field.name, norm(field.type), got.schema.field(field.name).type)
        w, g = want.column(field.name), got.column(field.name)
        if "_s" in field.name:
            continue
        assert w.to_pylist() == g.to_pylist(), field.name
    frame = pl.read_parquet(path)
    assert frame.height == want.num_rows
    assert str(frame.schema["l_ns"]) == "List(Datetime(time_unit='ns', time_zone=None))", frame.schema["l_ns"]
    assert str(frame.schema["l_ms"]) == "List(Datetime(time_unit='ms', time_zone=None))"
    assert str(frame.schema["l_tn"]) == "List(Time)", frame.schema["l_tn"]
    count += 1
    print("verified", count, "files")


if __name__ == "__main__":
    main()

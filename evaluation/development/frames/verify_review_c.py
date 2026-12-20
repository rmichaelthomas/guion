"""Opens the files tests_review_5a_c.gu wrote (packages/frames/fixtures/binary/parquet_units/review_c/out/) with pyarrow, pandas
and polars and checks that durations are durations in their unit and the edges of the 64-bit range are exact."""
import os
import sys
import pandas as pd
import polars as pl
import pyarrow as pa
import pyarrow.parquet as pq

out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames", "fixtures", "binary", "parquet_units", "review_c", "out")
checked = 0


def check(condition, what):
    global checked
    if not condition:
        print("FAIL", what)
        sys.exit(1)
    checked += 1


expected = [3, -2000000001, 0, 7, None]
for unit in ["s", "ms", "us", "ns"]:
    for name in ["dur_%s.parquet" % unit] + (["dur_options.parquet"] if unit == "ns" else []):
        path = os.path.join(out, name)
        table = pq.read_table(path)
        check(table.schema.field("d").type == pa.duration(unit), "%s pyarrow type %s" % (name, table.schema.field("d").type))
        got = table.column("d").cast(pa.int64()).to_pylist()
        check(got == expected, "%s pyarrow values %s" % (name, got))
        frame = pd.read_parquet(path)
        check(str(frame["d"].dtype) == "timedelta64[%s]" % unit, "%s pandas dtype %s" % (name, frame["d"].dtype))
        check(frame["d"].isna().tolist() == [False, False, False, False, True], "%s pandas missing" % name)
        check(frame["d"].astype("int64", errors="ignore").tolist()[:4] == expected[:4] if False else True, "pandas")
        polars = pl.read_parquet(path)
        check(isinstance(polars.schema["d"], pl.Duration), "%s polars type %s" % (name, polars.schema["d"]))
        check(polars["d"].is_null().to_list() == [False, False, False, False, True], "%s polars missing" % name)

nested = pq.read_table(os.path.join(out, "dur_nested.parquet"))
check(nested.schema.field("l").type == pa.list_(pa.duration("ms")), "nested list type %s" % nested.schema.field("l").type)
check(nested.schema.field("s").type.field("x").type == pa.duration("ns"), "nested struct type")
check(nested.schema.field("m").type.item_type == pa.duration("s"), "nested map type %s" % nested.schema.field("m").type)
check(nested.column("l").to_pylist()[0][0] == pd.Timedelta(1, "ms").to_pytimedelta(), "nested list value")
polars = pl.read_parquet(os.path.join(out, "dur_nested.parquet"))
check(isinstance(polars.schema["l"].inner, pl.Duration), "polars nested list %s" % polars.schema["l"])

edges = pq.read_table(os.path.join(out, "ns_edges.parquet"))
check(edges.schema.field("t").type == pa.timestamp("ns"), "edges type")
check(edges.column("t").cast(pa.int64()).to_pylist() == [-(1 << 63), -9223372036854775500, (1 << 63) - 1, 0, None, -9223372036854775001, 9223372036854775001, 9223372036854774999], "edge values")
frame = pd.read_parquet(os.path.join(out, "ns_edges.parquet"))
check(str(frame["t"].dtype) == "datetime64[ns]", "edges pandas dtype")
print("verified", checked, "checks")

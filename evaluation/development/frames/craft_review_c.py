"""Fixtures for tests_review_5a_c.gu (review C of stage 5a): pyarrow-written Parquet files with the edges of the 64-bit
range, durations in four units (flat and nested) and time zones kept only in the Arrow schema."""
import os
import pyarrow as pa
import pyarrow.parquet as pq

out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames", "fixtures", "binary", "parquet_units", "review_c")
os.makedirs(out, exist_ok=True)
I64_MIN, I64_MAX = -(1 << 63), (1 << 63) - 1


def ints(values, kind):
    return pa.array(values, pa.int64()).view(kind)


def write(name, table, **kw):
    pq.write_table(table, os.path.join(out, name), compression="none", **kw)


edges = [I64_MIN, -9223372036854775500, I64_MAX, 0, None, -9223372036854775001, 9223372036854775001, 9223372036854774999]
write("ns_edges.parquet", pa.table({"t": pa.array(edges, pa.int64()).cast(pa.int64()).view(pa.timestamp("ns"))}))
write("ns_nested.parquet", pa.table({"l": pa.array([[I64_MIN], [I64_MAX, None], []], pa.list_(pa.int64())).cast(pa.list_(pa.timestamp("ns")))}))
write("time_ns_edges.parquet", pa.table({"t": pa.array([0, 86399999999999, 1, 86399999999000], pa.int64()).view(pa.time64("ns"))}))
write("time_ns_huge.parquet", pa.table({"t": pa.array([I64_MIN, I64_MAX], pa.int64()).view(pa.time64("ns"))}))
for unit in ["s", "ms", "us", "ns"]:
    values = [1, -2000000001, None, 7, I64_MAX, I64_MIN]
    write("dur_%s.parquet" % unit, pa.table({"d": pa.array(values, pa.int64()).view(pa.duration(unit)), "n": pa.array([1, 2, 3, 4, 5, 6], pa.int64())}))
write("dur_nested.parquet", pa.table({
    "l": pa.array([[1, None], [], [3]], pa.list_(pa.int64())).cast(pa.list_(pa.duration("ms"))),
    "s": pa.array([{"x": 5, "y": 1}, None, {"x": -6, "y": 2}], pa.struct([("x", pa.int64()), ("y", pa.int64())])).cast(pa.struct([("x", pa.duration("ns")), ("y", pa.int64())])),
    "m": pa.array([[("a", 1)], [], [("b", -2), ("c", 3)]], pa.map_(pa.string(), pa.int64())).cast(pa.map_(pa.string(), pa.duration("s"))),
}))
tz = pa.timestamp("us", "US/Pacific")
write("zone_pacific.parquet", pa.table({
    "p": pa.array([0, 1000000, None, 86400000000], pa.int64()).view(tz),
    "q": pa.array([5, 6, 7, 8], pa.int64()).view(pa.timestamp("ms", "Europe/Paris")),
    "u": pa.array([5, 6, 7, 8], pa.int64()).view(pa.timestamp("us", "UTC")),
    "n": pa.array([5, 6, 7, 8], pa.int64()).view(pa.timestamp("us")),
}))
for name, kinds in [("zds_UN", [pa.timestamp("us", "UTC"), pa.timestamp("us")]), ("zds_NU", [pa.timestamp("us"), pa.timestamp("us", "UTC")]), ("zds_PU", [pa.timestamp("us", "US/Pacific"), pa.timestamp("us", "UTC")])]:
    os.makedirs(os.path.join(out, name), exist_ok=True)
    for index, kind in enumerate(kinds):
        pq.write_table(pa.table({"t": pa.array([3 + index, 7 + index], pa.int64()).view(kind)}), os.path.join(out, name, "part%d.parquet" % index), compression="none")

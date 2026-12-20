"""Parquet timestamp units read and written by `frames` against pandas 3.1.1 and pyarrow.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_parquet_units.py

Builds fixtures under packages/frames/fixtures/binary/parquet_units (TIMESTAMP in seconds-as-millis, millis, micros and nanos, INT96,
zones, nested, many row groups, a sub-microsecond filter) and writes packages/frames/tests_parquet_units.gu. A column keeps the unit
pandas gives it (`datetime64[ms]` for MILLIS, `[us]` for MICROS, `[ns]` for NANOS and INT96) with every digit; an INT96 value outside the
years 1677 to 2262 is read in microseconds, where pandas wraps it. Writes are opened by verify_parquet_units.py.
"""

import datetime as dt
import os
import warnings

import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.feather as feather
import pyarrow.parquet as pq

import expected_arrow as A

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.join(HERE, "..", "..", "..", "packages", "frames")
FIX = os.path.abspath(os.path.join(PKG, "fixtures", "binary", "parquet_units"))
os.makedirs(os.path.join(FIX, "out"), exist_ok=True)
CASES = []
g = A.g
BASE_NS = 1577836800123456789  # 2020-01-01 00:00:00.123456789
UNITS = {"s": 10**9, "ms": 10**6, "us": 10**3, "ns": 1}


def fx(name):
    return os.path.join(FIX, name)


def rel(name):
    return "fixtures/binary/parquet_units/" + name


def lst(lines):
    return "[" + ", ".join(g(x) for x in lines) + "]"


def clock(nanos, exact=True):
    micros, rest = divmod(nanos, 1000)
    sec, frac = divmod(micros, 1000000)
    text = "%02d:%02d:%02d" % (sec // 3600, sec % 3600 // 60, sec % 60)
    if rest and exact:
        return text + ".%09d" % (nanos % 1000000000)
    return text + (".%06d" % frac if frac else "")


def dump(table):
    """A.dump_table, but a time in nanoseconds keeps every digit (the helper of the Arrow tests shows microseconds)."""
    lines = A.dump_table(table)
    for i, field in enumerate(table.schema):
        if pa.types.is_time(field.type) and field.type.unit == "ns":
            values = table.column(i).cast(pa.int64()).to_pylist()
            lines[1 + i] = "%s[time]:%s" % (field.name, "|".join("NA" if v is None else clock(v) for v in values))
        elif pa.types.is_list(field.type) and pa.types.is_time(field.type.value_type) and field.type.value_type.unit == "ns":
            cells = []
            for row in pa.chunked_array(table.column(i).chunks).to_pylist():
                cells.append(None)
            rows = []
            for chunk in table.column(i).chunks:
                for k in range(len(chunk)):
                    item = chunk[k]
                    if not item.is_valid:
                        rows.append("NA")
                    else:
                        inner = item.values.cast(pa.int64()).to_pylist()
                        rows.append("[" + ", ".join("NA" if v is None else clock(v) for v in inner) + "]")
            lines[1 + i] = "%s[list]:%s" % (field.name, "|".join(rows))
    return lines


def unit_of(dtype):
    return str(dtype).split("[")[1].split(",")[0].rstrip("]")


def expected(path, columns=None):
    """pyarrow's table of the file as the dump's lines (kind and cells), then a `units:` line from pandas' dtypes."""
    table = pq.read_table(path, columns=columns)
    df = pd.read_parquet(path, columns=columns)
    lines = dump(table)
    units = []
    for field in table.schema:
        if pa.types.is_timestamp(field.type):
            units.append(field.name + "=" + unit_of(df[field.name].dtype))
        elif pa.types.is_time(field.type):
            units.append(field.name + "=" + ("ns" if field.type.unit == "ns" else "us"))
    return lines + ["units:" + ",".join(units)]


def add(name, call, lines):
    CASES.append((name, call, lst(lines)))


def read_cases():
    values = {
        "s": [1577836800, 0, None, -1, 253402300799],
        "ms": [1577836800123, 0, None, -1, 253402300799999],
        "us": [1577836800123456, 0, None, -1, 253402300799999999],
        "ns": [BASE_NS, 0, None, -1, 9223372036854775807],
    }
    for unit, vals in values.items():
        t = pa.table({"t": pa.array(vals, pa.timestamp(unit)), "n": pa.array(range(len(vals)), pa.int64())})
        path = fx("read_%s.parquet" % unit)
        pq.write_table(t, path, coerce_timestamps=None, version="2.6")
        add("read_%s" % unit, 'frame_read_parquet("%s")' % rel("read_%s.parquet" % unit), expected(path))
        path = fx("read_%s_v1.parquet" % unit)
        pq.write_table(t, path, version="1.0") if unit != "ns" else pq.write_table(t, path, version="2.6", use_deprecated_int96_timestamps=True)
        add("read_%s_alt" % unit, 'frame_read_parquet("%s")' % rel("read_%s_v1.parquet" % unit), expected(path))
    # a zone
    for unit in ("ms", "us", "ns"):
        t = pa.table({"t": pa.array([BASE_NS // UNITS[unit], None, -1], pa.timestamp(unit, "UTC")), "z": pa.array([BASE_NS // UNITS[unit], 5, None], pa.timestamp(unit, "Europe/Paris"))})
        path = fx("zone_%s.parquet" % unit)
        pq.write_table(t, path, coerce_timestamps=None, version="2.6")
        add("zone_%s" % unit, 'frame_read_parquet("%s")' % rel("zone_%s.parquet" % unit), expected(path))
    # INT96 (nanoseconds), every digit; one outside the years 1677 to 2262 is read in microseconds, as pandas wraps it
    t = pa.table({"t": pa.array([BASE_NS, None, 0, -1, 123], pa.timestamp("ns"))})
    pq.write_table(t, fx("int96.parquet"), use_deprecated_int96_timestamps=True)
    add("read_int96", 'frame_read_parquet("%s")' % rel("int96.parquet"), expected(fx("int96.parquet")))
    big = pa.table({"t": pa.array([dt.datetime(3000, 1, 1, 0, 0, 0, 5), None, dt.datetime(1500, 6, 15)], pa.timestamp("us"))})
    pq.write_table(big, fx("int96_big.parquet"), use_deprecated_int96_timestamps=True)
    # the same with a digit below the microsecond (an INT96 value holds nanoseconds): the bytes of the 5 microseconds are patched to 5001 ns
    pq.write_table(big, fx("int96_digits.parquet"), use_deprecated_int96_timestamps=True, compression="none")
    raw = bytearray(open(fx("int96_digits.parquet"), "rb").read())
    spot = raw.find((5000).to_bytes(8, "little"))
    assert spot > 0
    raw[spot:spot + 8] = (5001).to_bytes(8, "little")
    open(fx("int96_digits.parquet"), "wb").write(bytes(raw))
    CASES.append(("read_int96_outside_ns_digits", 'read_code("%s")' % rel("int96_digits.parquet"), None, "E_PARQUET_VALUE"))
    add("read_int96_outside_ns", 'frame_read_parquet("%s")' % rel("int96_big.parquet"),
        ["index=", "t[timestamp]:3000-01-01 00:00:00.000005|NA|1500-06-15 00:00:00", "units:t=us"])
    # nested: a list of nanosecond timestamps and a struct holding one
    t = pa.table({"l": pa.array([[BASE_NS, 1], None, [], [2, None]], pa.list_(pa.timestamp("ns"))),
                  "s": pa.array([{"a": BASE_NS, "b": 1}, None, {"a": None, "b": 2}, {"a": 3, "b": 3}], pa.struct([("a", pa.timestamp("ns")), ("b", pa.int64())])),
                  "m": pa.array([[BASE_NS // 1000000], None, [], [5]], pa.list_(pa.timestamp("ms")))})
    pq.write_table(t, fx("nested.parquet"), coerce_timestamps=None, version="2.6")
    lines = dump(pq.read_table(fx("nested.parquet")))
    add("read_nested", 'frame_read_parquet("%s")' % rel("nested.parquet"), lines + ["units:" + ",".join(unit_lines("nested.parquet"))])
    # columns chosen, and several row groups
    rows = [BASE_NS + k * 7 for k in range(10)] + [None]
    t = pa.table({"a": pa.array(range(11), pa.int64()), "t": pa.array(rows, pa.timestamp("ns"))})
    pq.write_table(t, fx("groups.parquet"), row_group_size=3)
    add("read_groups", 'frame_read_parquet("%s")' % rel("groups.parquet"), expected(fx("groups.parquet")))
    add("read_columns", 'frame_read_parquet_columns("%s", ["t"])' % rel("groups.parquet"), expected(fx("groups.parquet"), ["t"]))


def time_cases():
    ns = [3661123456789, 0, None, 86399999999999, 1]
    us = [3661123456, 0, None, 86399999999, 1]
    t = pa.table({"tn": pa.array(ns, pa.time64("ns")), "tu": pa.array(us, pa.time64("us")), "tm": pa.array([3661123, 0, None, 86399999, 1], pa.time32("ms")),
                  "l": pa.array([[3661123456789, 1], None, [], [2, None], [5]], pa.list_(pa.time64("ns")))})
    pq.write_table(t, fx("time.parquet"))
    lines = dump(pq.read_table(fx("time.parquet")))
    add("read_time", 'frame_read_parquet("%s")' % rel("time.parquet"), lines + ["units:tn=ns,tu=us,tm=us"])
    add("read_time_columns", 'frame_read_parquet_columns("%s", ["tn", "tm"])' % rel("time.parquet"), dump(pq.read_table(fx("time.parquet"), columns=["tn", "tm"])) + ["units:tn=ns,tm=us"])
    # polars' Time columns are always nanoseconds
    import polars as pl
    pdf = pl.DataFrame({"t": [dt.time(1, 2, 3, 456789), None, dt.time(23, 59, 59, 999999), dt.time(0, 0, 0)]})
    pdf.write_parquet(fx("polars_time.parquet"))
    add("read_polars_time", 'frame_read_parquet("%s")' % rel("polars_time.parquet"), dump(pq.read_table(fx("polars_time.parquet"))) + ["units:t=ns"])
    # Arrow: time64[ns] and time32[s] read exactly, written back exactly
    ta = pa.table({"tn": pa.array(ns, pa.time64("ns")), "tu": pa.array(us, pa.time64("us")), "ts": pa.array([1, 0, None, 86399, 5], pa.time32("s")), "tm": pa.array([3661123, 0, None, 86399999, 1], pa.time32("ms"))})
    feather.write_feather(ta, fx("time.feather"), compression="uncompressed")
    add("arrow_time", 'frame_read_feather("%s")' % rel("time.feather"), dump(ta) + ["units:tn=ns,tu=us,ts=us,tm=us"])
    add("write_time", 'write_roundtrip("w_time", "%s")' % rel("time.feather"), dump(ta) + ["units:tn=ns,tu=us,ts=us,tm=us"])
    add("write_arrow_time", 'arrow_roundtrip("a_time", "%s")' % rel("time.feather"), dump(ta) + ["units:tn=ns,tu=us,ts=us,tm=us"])
    # compare, difference, unit change of a time in nanoseconds against one in microseconds (reference: Python integers, since pandas holds no such time)
    def clock(nanos, exact):
        micros, rest = divmod(nanos, 1000)
        sec, frac = divmod(micros, 1000000)
        text = "%02d:%02d:%02d" % (sec // 3600, sec % 3600 // 60, sec % 60)
        if rest and exact:
            return text + ".%09d" % (nanos % 1000000000)
        return text + (".%06d" % frac if frac else "")
    less = ["true" if (a is not None and b is not None and a < b * 1000) else ("NA" if a is None or b is None else "false") for a, b in zip(ns, us)]
    back = ["NA" if a is None else clock(a // 1000 * 1000, False) for a in ns]
    wide = ["NA" if b is None else clock(b * 1000, True) for b in us]
    add("time_operations", 'time_operations("%s")' % rel("time.feather"),
        ["index=", "lt[bool]:" + "|".join(less), "back[time]:" + "|".join(back), "wide[time]:" + "|".join(wide), "diff[duration]:" + "|".join(["NA" if a is None else str(pd.Timedelta(a - b * 1000, "ns")) for a, b in zip(ns, us)]), "units:back=us,wide=ns,diff=ns"])



def dataset_cases():
    import shutil
    # files whose units differ: pyarrow (so pandas) takes the unit of the first file and casts the others when no digit is lost
    mixed = fx("ds_mixed")
    shutil.rmtree(mixed, ignore_errors=True)
    os.makedirs(mixed)
    for i, (u, v) in enumerate((("ms", 1577836800123), ("us", 1577836800123000), ("ns", 1577836800123000000))):
        pq.write_table(pa.table({"x": pa.array([v, None], pa.timestamp(u)), "n": pa.array([i, i], pa.int64())}), os.path.join(mixed, "part-%d.parquet" % i))
    t = pq.read_table(mixed)
    df = pd.read_parquet(mixed)
    assert str(df["x"].dtype).startswith("datetime64[ms")
    add("dataset_units_differ", 'frame_read_parquet_dataset("%s", parquet_read_options())' % rel("ds_mixed"), dump(t) + ["units:x=ms"])
    # the same but a file holds digits the first file's unit cannot: an error in pyarrow, an error here
    bad = fx("ds_lossy")
    shutil.rmtree(bad, ignore_errors=True)
    os.makedirs(bad)
    for i, (u, v) in enumerate((("ms", 1577836800123), ("ns", 1577836800123456789))):
        pq.write_table(pa.table({"x": pa.array([v, None], pa.timestamp(u))}), os.path.join(bad, "part-%d.parquet" % i))
    try:
        pq.read_table(bad)
        raise SystemExit("pyarrow read a lossy dataset")
    except pa.ArrowInvalid:
        pass
    CASES.append(("dataset_units_lossy", 'dataset_code("%s")' % rel("ds_lossy"), None, "E_FRAME_VALUE"))
    # the finer unit first: nothing is lost
    fine = fx("ds_fine")
    shutil.rmtree(fine, ignore_errors=True)
    os.makedirs(fine)
    for i, (u, v) in enumerate((("ns", 1577836800123456789), ("ms", 1577836800123), ("us", 1577836800123456))):
        pq.write_table(pa.table({"x": pa.array([v, None], pa.timestamp(u))}), os.path.join(fine, "part-%d.parquet" % i))
    add("dataset_units_fine_first", 'frame_read_parquet_dataset("%s", parquet_read_options())' % rel("ds_fine"), dump(pq.read_table(fine)) + ["units:x=ns"])
    # times of day in nanoseconds and microseconds
    times = fx("ds_times")
    shutil.rmtree(times, ignore_errors=True)
    os.makedirs(times)
    for i, (u, v) in enumerate((("ns", 3661123456789), ("us", 3661123456))):
        pq.write_table(pa.table({"x": pa.array([v, None], pa.time64(u))}), os.path.join(times, "part-%d.parquet" % i))
    add("dataset_times", 'frame_read_parquet_dataset("%s", parquet_read_options())' % rel("ds_times"), dump(pq.read_table(times)) + ["units:x=ns"])
    # a timestamp as the partition key (pandas reads it as a category of its text), with a unit of its own in each folder
    hive = fx("ds_hive")
    shutil.rmtree(hive, ignore_errors=True)
    for u, v, key in (("ms", 1577836800123, "2020-01-01 00:00:00"), ("ns", 1577836800123000000, "2020-01-02 00:00:00")):
        folder = os.path.join(hive, "t=" + key.replace(":", "%3A"))  # pyarrow writes the value percent-encoded; a colon cannot be in a folder name on Windows
        os.makedirs(folder)
        pq.write_table(pa.table({"x": pa.array([v, None], pa.timestamp(u)), "z": pa.array([v, 5], pa.time64("ns") if False else pa.int64())}), os.path.join(folder, "a.parquet"))
    h = pd.read_parquet(hive)
    lines = ["index=", "x[timestamp]:" + "|".join("NA" if pd.isna(v) else A.ts_text(int(v.value) if False else int(v.as_unit("ns").value), "ns") for v in h["x"]),
             "z[i64]:" + "|".join(str(int(v)) for v in h["z"]),
             "t[category]:" + "|".join(str(v) for v in h["t"]), "units:x=ms"]
    add("dataset_timestamp_partition", 'frame_read_parquet_dataset("%s", parquet_read_options())' % rel("ds_hive"), lines)
    # a filter on the timestamp partition key and on the nanosecond column
    add("dataset_partition_filter", 'frame_read_parquet_dataset("%s", parquet_read_with_filters(parquet_read_options(), [[parquet_filter_text("t", "==", "2020-01-02 00:00:00")]]))' % rel("ds_hive"),
        ["index=", "x[timestamp]:" + A.ts_text(1577836800123000000, "ns") + "|NA", "z[i64]:1577836800123000000|5", "t[category]:2020-01-02 00:00:00|2020-01-02 00:00:00", "units:x=ns"])


def nested_write_cases():
    ts = lambda u: pa.timestamp(u)
    vals = {"s": 1577836800, "ms": 1577836800123, "us": 1577836800123456, "ns": 1577836800123456789}
    cols = {}
    for u, v in vals.items():
        cols["l_" + u] = pa.array([[v, None], None, [], [v]], pa.list_(ts(u)))
    cols["l_tn"] = pa.array([[3661123456789, None], None, [], [1]], pa.list_(pa.time64("ns")))
    cols["l_tu"] = pa.array([[3661123456, None], None, [], [1]], pa.list_(pa.time64("us")))
    cols["st"] = pa.array([{"a": vals["ms"], "b": vals["ns"], "c": 3661123456789, "d": 3661123456}, None, {"a": None, "b": None, "c": None, "d": None}, {"a": 1, "b": 2, "c": 3, "d": 4}],
                          pa.struct([("a", ts("ms")), ("b", ts("ns")), ("c", pa.time64("ns")), ("d", pa.time64("us"))]))
    cols["m_ts"] = pa.array([[("k", vals["ns"]), ("j", None)], None, [], [("z", 5)]], pa.map_(pa.string(), ts("ns")))
    cols["m_tm"] = pa.array([[("k", 3661123456789)], None, [], [("z", 5)]], pa.map_(pa.string(), pa.time64("ns")))
    cols["m_ms"] = pa.array([[("k", vals["ms"])], None, [], [("z", 5)]], pa.map_(pa.string(), ts("ms")))
    cols["ls"] = pa.array([[{"p": vals["ns"], "q": 3661123456789}], None, [], [{"p": None, "q": 7}]], pa.list_(pa.struct([("p", ts("ns")), ("q", pa.time64("ns"))])))
    table = pa.table(cols)
    feather.write_feather(table, fx("src_nested_units.feather"), compression="uncompressed")
    CASES.append(("write_nested_units", 'nested_roundtrip("w_nested_units", "%s")' % rel("src_nested_units.feather"), None, "same"))
    return table


def unit_lines(name):
    t = pq.read_table(fx(name))
    out = []
    for field in t.schema:
        if pa.types.is_timestamp(field.type):
            out.append(field.name + "=" + field.type.unit)
        elif pa.types.is_list(field.type) and pa.types.is_timestamp(field.type.value_type):
            out.append(field.name + "=" + field.type.value_type.unit)
        elif pa.types.is_struct(field.type):
            for k in range(field.type.num_fields):
                if pa.types.is_timestamp(field.type.field(k).type):
                    out.append(field.name + "=" + field.type.field(k).type.unit)
                    break
    return out


def filter_cases():
    base = 1577836800 * 10**9 + 123456000  # a whole microsecond
    rows = [base, base + 500, base + 1000, base + 1500, base + 2000, None, base - 1, base - 1000]
    t = pa.table({"a": pa.array(range(len(rows)), pa.int64()), "t": pa.array(rows, pa.timestamp("ns"))})
    pq.write_table(t, fx("filter.parquet"), row_group_size=2, write_statistics=True)
    df = pd.read_parquet(fx("filter.parquet"))
    micro = base // 1000
    for op in ("==", "!=", "<", "<=", ">", ">="):
        for shift, label in ((0, "at"), (1, "above"), (-1, "below")):
            x = micro + shift
            lim = pd.Timestamp(x * 1000)
            col = df["t"]
            mask = {"==": col == lim, "!=": col != lim, "<": col < lim, "<=": col <= lim, ">": col > lim, ">=": col >= lim}[op]
            mask = mask.fillna(False) & col.notna()
            if op == "!=":
                mask = col.notna() & (col != lim)
            sub = pq.read_table(fx("filter.parquet")).filter(pa.array(mask.tolist()))
            opname = {"==": "eq", "!=": "ne", "<": "lt", "<=": "le", ">": "gt", ">=": "ge"}[op]
            call = 'frame_read_parquet_filtered("%s", [[parquet_filter_timestamp("t", "%s", %d)]])' % (rel("filter.parquet"), op, x)
            add("filter_%s_%s" % (opname, label), call, dump(sub) + ["units:t=ns"])
    # a list and a conjunction
    x = micro
    mask = (df["t"] >= pd.Timestamp(x * 1000)) & (df["t"] <= pd.Timestamp((x + 1) * 1000))
    sub = pq.read_table(fx("filter.parquet")).filter(pa.array(mask.fillna(False).tolist()))
    call = 'frame_read_parquet_filtered("%s", [[parquet_filter_timestamp("t", ">=", %d), parquet_filter_timestamp("t", "<=", %d)]])' % (rel("filter.parquet"), x, x + 1)
    add("filter_between", call, dump(sub) + ["units:t=ns"])


def write_cases():
    src = {}
    for unit, per in UNITS.items():
        vals = {"s": [1577836800, 0, None, -1, 253402300799], "ms": [1577836800123, 0, None, -1, 253402300799999],
                "us": [1577836800123456, 0, None, -1, 253402300799999999], "ns": [BASE_NS, 0, None, -1, 9223372036854775807]}[unit]
        t = pa.table({"t": pa.array(vals, pa.timestamp(unit)), "z": pa.array(vals, pa.timestamp(unit, "UTC")), "n": pa.array(range(5), pa.int64())})
        feather.write_feather(t, fx("src_%s.feather" % unit), compression="uncompressed")
        src[unit] = t
        stored = "ms" if unit == "s" else unit
        add("write_%s" % unit, 'write_roundtrip("%s", "%s")' % ("w_" + unit, rel("src_%s.feather" % unit)),
            dump(t) + ["units:t=%s,z=%s" % (stored, stored)])
    nested = pa.table({"l": pa.array([[BASE_NS, 1], None, [], [2, None]], pa.list_(pa.timestamp("ns"))),
                       "s": pa.array([{"a": BASE_NS, "b": 1}, None, {"a": None, "b": 2}, {"a": 3, "b": 3}], pa.struct([("a", pa.timestamp("ns")), ("b", pa.int64())])),
                       "m": pa.array([[1577836800123], None, [], [5]], pa.list_(pa.timestamp("ms")))})
    feather.write_feather(nested, fx("src_nested.feather"), compression="uncompressed")
    add("write_nested", 'write_roundtrip("w_nested", "%s")' % rel("src_nested.feather"), dump(nested) + ["units:l=ns,s=ns,m=ms"])
    # seconds and milliseconds that do not fit microseconds in 64 bits: an error, never a wrap
    CASES.append(("write_seconds_too_big", 'write_fails("s")', None, "E_FRAME_VALUE"))
    CASES.append(("write_millis_too_big", 'write_fails("ms")', None, "E_FRAME_VALUE"))


HEADER = '''# Generated by evaluation/development/frames/expected_parquet_units.py (pyarrow, pandas). Do not edit.

import "src/lib.gu"
import "std:text"
import "std:fs"

fn main() -> Int:
    return 0

fn cells_of(column: Column) -> List[Text]:
    var out: List[Text] = []
    var row = 0
    while row < column_len(column):
        set out = list_push(out, column_cell_text(column, row))
        set row = row + 1
    return out

# The columns as `name[kind]:cells`, then the unit of each timestamp column (a list or struct column names the unit of its first timestamp).
fn dump(frame: Frame) -> List[Text]:
    var lines: List[Text] = ["index=" + text_join(frame_index_names(frame), ",")]
    var units: List[Text] = []
    for column in frame_columns(frame):
        set lines = list_push(lines, column_name(column) + "[" + column_kind(column) + "]:" + text_join(cells_of(column), "|"))
        if column_kind(column) == "timestamp" or column_kind(column) == "time" or column_kind(column) == "duration":
            set units = list_push(units, column_name(column) + "=" + column_unit(column))
        else if column_kind(column) == "list" or column_kind(column) == "struct":
            for child in column_children(column):
                if column_kind(child) == "timestamp":
                    set units = list_push(units, column_name(column) + "=" + column_unit(child))
                    break
    return list_push(lines, "units:" + text_join(units, ","))

fn expect(name: Text, got: Result[Frame, StdError], want: List[Text]) -> Unit:
    match got:
        Ok(frame):
            let lines = dump(frame)
            if lines != want:
                write_text("fixtures/binary/parquet_units/_diff_" + name + ".txt", "GOT\\n" + text_join(lines, "\\n") + "\\nWANT\\n" + text_join(want, "\\n") + "\\n")
            assert(lines == want)
        Err(problem):
            write_text("fixtures/binary/parquet_units/_diff_" + name + ".txt", problem.code + ": " + problem.message + "\\n")
            assert(false)

fn expect_code(name: Text, got: Result[Int, StdError], code: Text) -> Unit:
    match got:
        Ok(rows):
            write_text("fixtures/binary/parquet_units/_diff_" + name + ".txt", "wrote a file, wanted " + code + "\\n")
            assert(false)
        Err(problem):
            assert(problem.code == code)

# Reads an Arrow fixture, writes it as Parquet, reads the Parquet file again (the file stays in fixtures/binary/parquet_units/out for verify_parquet_units.py).
fn write_roundtrip(name: Text, source: Text) -> Result[Frame, StdError]:
    let made = fs_make_dir("fixtures/binary/parquet_units/out")
    match frame_read_feather(source):
        Ok(frame):
            let target = "fixtures/binary/parquet_units/out/" + name + ".parquet"
            match frame_write_parquet(frame, target):
                Ok(rows):
                    return frame_read_parquet(target)
                Err(problem):
                    return Err(problem)
        Err(problem):
            return Err(problem)

fn read_code(path: Text) -> Result[Int, StdError]:
    match frame_read_parquet(path):
        Ok(frame):
            return Ok(frame_rows(frame))
        Err(problem):
            return Err(problem)

# The error code of reading a dataset, or ok.
fn dataset_code(directory: Text) -> Result[Int, StdError]:
    match frame_read_parquet_dataset(directory, parquet_read_options()):
        Ok(frame):
            return Ok(frame_rows(frame))
        Err(problem):
            return Err(problem)

# The unit of every timestamp and time leaf of a column, in order (a list, struct or map is searched through).
fn deep_units(column: Column) -> Text:
    if column_kind(column) == "timestamp" or column_kind(column) == "time":
        return column_kind(column) + ":" + column_unit(column)
    var parts: List[Text] = []
    for child in column_children(column):
        set parts = list_push(parts, deep_units(child))
    return "(" + text_join(parts, ",") + ")"

# Writes the Arrow fixture as Parquet and reads it back: every column holds the same cells, kinds and units (a seconds column comes back as
# milliseconds, which is its stored unit). verify_parquet_units.py opens the file with pyarrow and polars.
fn nested_roundtrip(name: Text, source: Text) -> Bool:
    let made = fs_make_dir("fixtures/binary/parquet_units/out")
    let first = unwrap(frame_read_feather(source))
    let target = "fixtures/binary/parquet_units/out/" + name + ".parquet"
    let wrote = unwrap(frame_write_parquet(first, target))
    let second = unwrap(frame_read_parquet(target))
    var good = true
    for column in frame_columns(first):
        let back = unwrap(frame_column(second, column_name(column)))
        var shown_first = deep_units(column)
        if text_contains(column_name(column), "_s"):
            set shown_first = text_replace(shown_first, ":s", ":ms")
        if cells_of(column) != cells_of(back) and not text_contains(column_name(column), "_s"):
            write_text("fixtures/binary/parquet_units/_diff_" + name + ".txt", column_name(column) + " cells differ\\n" + text_join(cells_of(column), "|") + "\\n" + text_join(cells_of(back), "|") + "\\n")
            set good = false
        if shown_first != deep_units(back):
            write_text("fixtures/binary/parquet_units/_diff_" + name + ".txt", column_name(column) + " units differ " + shown_first + " " + deep_units(back) + "\\n")
            set good = false
    return good

# The Arrow fixture written as a Feather file and an IPC stream by `frames` and read again.
fn arrow_roundtrip(name: Text, source: Text) -> Result[Frame, StdError]:
    let made = fs_make_dir("fixtures/binary/parquet_units/out")
    match frame_read_feather(source):
        Ok(frame):
            let target = "fixtures/binary/parquet_units/out/" + name + ".feather"
            match frame_write_feather(frame, target, "lz4"):
                Ok(rows):
                    return frame_read_feather(target)
                Err(problem):
                    return Err(problem)
        Err(problem):
            return Err(problem)

# Operations on the time columns of the fixture: `tn` (nanoseconds) and `tu` (microseconds), as a frame of text columns.
fn time_operations(source: Text) -> Result[Frame, StdError]:
    let frame = frame_read_feather(source)?
    let tn = frame_column(frame, "tn")?
    let tu = frame_column(frame, "tu")?
    let less = column_rename(column_compare_columns_column(tn, "<", tu)?, "lt")
    let back = column_rename(column_as_unit(tn, "us")?, "back")
    let wide = column_rename(column_as_unit(tu, "ns")?, "wide")
    let spread = column_rename(column_binary(tn, "-", tu)?, "diff")
    return frame_new([less, back, wide, spread])

fn write_fails(unit: Text) -> Result[Int, StdError]:
    let made = fs_make_dir("fixtures/binary/parquet_units/out")
    let column = column_with_meta(column_from_timestamp("t", array_i64([9223372036854775807, 0]), array_bool([true, true])), "unit", unit)
    match frame_new([column]):
        Ok(frame):
            return frame_write_parquet(frame, "fixtures/binary/parquet_units/out/fails.parquet")
        Err(problem):
            return Err(problem)
'''


def main():
    read_cases()
    filter_cases()
    write_cases()
    time_cases()
    dataset_cases()
    nested_write_cases()
    out = [HEADER]
    for entry in CASES:
        name, call = entry[0], entry[1]
        if len(entry) == 4 and entry[3] == "same":
            out.append("\nfn test_%s() -> Unit:\n    assert(%s)\n" % (name, call))
        elif len(entry) == 4:
            out.append("\nfn test_%s() -> Unit:\n    expect_code(%s, %s, %s)\n" % (name, g(name), call, g(entry[3])))
        else:
            out.append("\nfn test_%s() -> Unit:\n    expect(%s, %s, %s)\n" % (name, g(name), call, entry[2]))
    open(os.path.join(PKG, "tests_parquet_units.gu"), "w").write("".join(out))
    print(len(CASES), "cases")


if __name__ == "__main__":
    main()

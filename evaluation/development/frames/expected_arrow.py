"""Arrow IPC and Feather files read and written by `frames` against pandas 3.1.1 and pyarrow.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_arrow.py

Builds the fixtures under packages/frames/fixtures/binary/arrow with pyarrow (every column type, dictionaries with
delta and replacement batches, nested types, view types, run-end encoding, large offsets, decimals, LZ4 and Zstandard
bodies, Feather V1 and V2, pandas metadata with an index) and writes packages/frames/tests_arrow.gu: one Guion test
for each case. The expected lines are what pandas (`read_feather`, or pyarrow's `to_pandas` for a stream) holds for
each file, as `name[kind]:cell|cell`; where pandas turns integers with a missing value into floats the cell is
the integer, and the kind is the column's own (`i64`, `u16`, `decimal`, ...). `verify_arrow.py` checks the files Guion writes.
"""

import datetime as dt
import decimal
import json
import os
import random
import warnings

import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.feather as feather
import pyarrow.ipc as ipc
import polars as pl

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
PKG = os.path.join(ROOT, "packages", "frames")
FIX = os.path.join(PKG, "fixtures", "binary", "arrow")
os.makedirs(FIX, exist_ok=True)
CASES = []
D = decimal.Decimal


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t") + '"'


def fx(name):
    return os.path.join(FIX, name)


def rel(name):
    return "fixtures/binary/arrow/" + name


# ------------------------------------------------------------------------------------------------ cells and kinds
INT_KINDS = {pa.int8(): "i8", pa.int16(): "i16", pa.int32(): "i32", pa.int64(): "i64", pa.uint8(): "u8",
             pa.uint16(): "u16", pa.uint32(): "u32", pa.uint64(): "u64"}
UNIT = {"s": "s", "ms": "ms", "us": "us", "ns": "ns"}
PER = {"s": 1, "ms": 1000, "us": 1000000, "ns": 1000000000}


def kind_of(t):
    if pa.types.is_dictionary(t):
        return "category"
    if t in INT_KINDS:
        return INT_KINDS[t]
    if pa.types.is_float64(t):
        return "f64"
    if pa.types.is_float32(t) or pa.types.is_float16(t):
        return "f32"
    if pa.types.is_boolean(t):
        return "bool"
    if pa.types.is_string(t) or pa.types.is_large_string(t) or pa.types.is_string_view(t):
        return "text"
    if pa.types.is_binary(t) or pa.types.is_large_binary(t) or pa.types.is_fixed_size_binary(t) or pa.types.is_binary_view(t):
        return "bytes"
    if pa.types.is_decimal(t):
        return "decimal"
    if pa.types.is_date(t):
        return "date"
    if pa.types.is_time(t):
        return "time"
    if pa.types.is_timestamp(t):
        return "timestamp"
    if pa.types.is_duration(t):
        return "duration"
    if pa.types.is_null(t):
        return "f64"
    if pa.types.is_map(t):
        return "map"
    if pa.types.is_union(t) or (pa.types.is_struct(t) and t.num_fields == 0):
        return "json"
    if pa.types.is_struct(t):
        return "struct"
    if pa.types.is_run_end_encoded(t):
        return kind_of(t.value_type)
    if pa.types.is_list(t) or pa.types.is_large_list(t) or pa.types.is_fixed_size_list(t) or pa.types.is_list_view(t) or pa.types.is_large_list_view(t):
        return "list"
    raise ValueError(t)


def ts_text(raw, unit):
    per = PER[unit]
    secs, frac = divmod(raw, per)
    when = dt.datetime(1970, 1, 1) + dt.timedelta(seconds=secs)
    text = when.strftime("%Y-%m-%d %H:%M:%S")
    micros = frac * 1000000 // per if per <= 1000000 else frac // 1000
    if unit == "ns" and frac % 1000:
        return text + ".%09d" % frac
    if micros:
        return text + ".%06d" % micros
    return text


def fmt_nested(v, t):
    if v is None:
        return "NA"
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, np.integer)):
        return str(int(v))
    if isinstance(v, float):
        return "NA" if v != v else repr(v)
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False)
    if isinstance(v, (bytes, bytearray)):
        return "0x" + v.hex()
    if isinstance(v, decimal.Decimal):
        return format(v, "f")
    if isinstance(v, dict):
        return "{" + ", ".join("%s: %s" % (k, fmt_nested(x, None)) for k, x in v.items()) + "}"
    if isinstance(v, list):
        if pa.types.is_map(t) if t is not None else False:
            return "{" + ", ".join("%s: %s" % (json.dumps(k, ensure_ascii=False) if isinstance(k, str) else fmt_nested(k, None), fmt_nested(x, None)) for k, x in v) + "}"
        return "[" + ", ".join(fmt_nested(x, None) for x in v) + "]"
    if isinstance(v, float) and v != v:
        return "NA"
    return str(v)


def cells_of(chunked, name):
    t = chunked.type
    k = kind_of(t)
    if pa.types.is_dictionary(t):
        vals = chunked.to_pylist()
        return ["NA" if v is None else str(v) for v in vals]
    if pa.types.is_run_end_encoded(t):
        chunked = pa.chunked_array([c.to_pylist() and pa.array(c.to_pylist(), t.value_type) for c in chunked.chunks])
        return cells_of(chunked, name)
    out = []
    if k in ("timestamp", "duration"):
        raw = pa.compute.cast(chunked, pa.int64()).to_pylist()
        unit = t.unit
        for r in raw:
            if r is None:
                out.append("NA")
            elif k == "timestamp":
                out.append(ts_text(r, unit))
            else:
                out.append(str(pd.Timedelta(r * (10 ** 9 // PER[unit]), unit="ns")))
        return out
    if k == "time":
        for v in chunked.to_pylist():
            out.append("NA" if v is None else v.isoformat())
        return out
    if k == "date":
        for v in chunked.to_pylist():
            out.append("NA" if v is None else v.isoformat())
        return out
    if k == "f32":
        for v in chunked.to_pylist():
            out.append("NA" if v is None or v != v else str(np.float32(v)))
        return out
    if k == "f64":
        for v in chunked.to_pylist():
            out.append("NA" if v is None or v != v else repr(float(v)))
        return out
    if k == "text":
        return ["NA" if v is None else v for v in chunked.to_pylist()]
    if k == "bytes":
        return ["NA" if v is None else "0x" + v.hex() for v in chunked.to_pylist()]
    if k == "decimal":
        return ["NA" if v is None else format(v, "f") for v in chunked.to_pylist()]
    if k == "bool":
        return ["NA" if v is None else ("true" if v else "false") for v in chunked.to_pylist()]
    if k == "json":
        return ["NA" if v is None else json.dumps(v, separators=(",", ":"), sort_keys=True, ensure_ascii=False) for v in chunked.to_pylist()]
    if k in ("list", "struct", "map"):
        return ["NA" if v is None else fmt_nested(v, t) for v in chunked.to_pylist()]
    return ["NA" if v is None else str(v) for v in chunked.to_pylist()]


def dump_table(table, index_names=()):
    lines = ["index=" + ",".join(index_names)]
    for i, name in enumerate(table.column_names):
        col = table.column(i)
        lines.append("%s[%s]:%s" % (name, kind_of(col.type), "|".join(cells_of(col, name))))
    return lines


def lst(lines):
    return "[" + ", ".join(g(x) for x in lines) + "]"


def check_pandas(df, table):
    """The values pandas holds are the ones the dump shows (scalar columns; integers may have turned to floats)."""
    for name in table.column_names:
        t = table.schema.field(name).type
        if name not in df.columns:
            continue
        if pa.types.is_integer(t) or pa.types.is_floating(t):
            want = table.column(name).to_pylist()
            got = df[name].tolist()
            for a, b in zip(want, got):
                if a is None or (isinstance(a, float) and a != a):
                    assert pd.isna(b), (name, a, b)
                elif isinstance(b, float) and pa.types.is_integer(t):
                    assert float(a) == b, (name, a, b)
                elif not isinstance(b, float) or not pa.types.is_floating(t):
                    assert a == b, (name, a, b)
                else:
                    assert np.float32(a) == np.float32(b) if pa.types.is_float32(t) else a == b, (name, a, b)
        elif pa.types.is_string(t) or pa.types.is_large_string(t):
            for a, b in zip(table.column(name).to_pylist(), df[name].tolist()):
                assert (a is None and pd.isna(b)) or a == b, (name, a, b)


def case(name, call, table, index_names=(), df=None, lines=None):
    if df is not None:
        check_pandas(df.reset_index() if index_names else df, table)
    CASES.append((name, call, lst(lines if lines is not None else dump_table(table, index_names))))


def err_case(name, call, code):
    CASES.append((name, call, None, code))


def write_file(table, path, compression=None, delta=False, chunk=None, as_stream=False):
    opts = ipc.IpcWriteOptions(compression=compression, emit_dictionary_deltas=delta)
    maker = ipc.new_stream if as_stream else ipc.new_file
    w = maker(path, table.schema, options=opts)
    w.write_table(table, max_chunksize=chunk)
    w.close()


def read_back(path, stream=False):
    if stream:
        t = ipc.open_stream(path).read_all()
        return t, t.to_pandas()
    df = pd.read_feather(path)
    return feather.read_table(path), df


def both(name, table, chunk=None, compression=None, delta=False, df=True):
    """The table as an IPC file, an IPC stream and a Feather V2 file: Guion reads each as pandas does (df=False: a type pandas cannot hold)."""
    pf, ps = fx(name + ".arrow"), fx(name + ".arrows")
    write_file(table, pf, compression, delta, chunk)
    write_file(table, ps, compression, delta, chunk, as_stream=True)
    if not df:
        t = ipc.open_file(pf).read_all()
        case(name + "_file", 'frame_read_feather("%s")' % rel(name + ".arrow"), t)
        t2 = ipc.open_stream(ps).read_all()
        assert dump_table(t) == dump_table(t2)
        case(name + "_stream", 'frame_read_arrow_stream(read_bytes_or_empty("%s"))' % rel(name + ".arrows"), t2)
        return
    t, df = read_back(pf)
    case(name + "_file", 'frame_read_feather("%s")' % rel(name + ".arrow"), t, df=df)
    t2, df2 = read_back(ps, stream=True)
    assert dump_table(t) == dump_table(t2)
    case(name + "_stream", 'frame_read_arrow_stream(read_bytes_or_empty("%s"))' % rel(name + ".arrows"), t2, df=df2)


# ------------------------------------------------------------------------------------------------ the cases
def basic_cases():
    df = pd.DataFrame({
        "a": [1, 2, 3, 4], "b": ["x", "yy", None, "zzz"], "c": [1.5, None, 2.5, -4.0], "d": [True, False, None, True],
        "e": pd.to_datetime(["2020-01-01 00:00:00", "2021-02-03 04:05:06.789", None, "1999-12-31 23:59:59"], format="mixed"),
        "g": pd.Categorical(["u", "v", "u", None]), "i": pd.array([1, None, 3, 4], dtype="Int32"),
        "by": [b"a", None, b"\x00\xff", b""], "dd": [dt.date(2020, 1, 1), None, dt.date(1999, 12, 31), dt.date(1, 1, 1)],
    })
    feather.write_feather(df, fx("basic_lz4.feather"), compression="lz4")
    feather.write_feather(df, fx("basic_zstd.feather"), compression="zstd")
    feather.write_feather(df, fx("basic_none.feather"), compression="uncompressed")
    feather.write_feather(df, fx("basic_v1.feather"), version=1) if False else None
    for c in ("lz4", "zstd", "none"):
        t, back = read_back(fx("basic_%s.feather" % c))
        case("basic_feather_" + c, 'frame_read_feather("%s")' % rel("basic_%s.feather" % c), t, df=back)
    t, back = read_back(fx("basic_none.feather"))
    case("basic_columns", 'frame_read_feather_columns("%s", ["g", "a"])' % rel("basic_none.feather"), t.select(["g", "a"]), df=back)
    err_case("basic_missing_column", 'frame_read_feather_columns("%s", ["nope"])' % rel("basic_none.feather"), "E_FRAME_COLUMN")
    # Feather V1
    v1 = pd.DataFrame({"a": [1, 2, 3], "b": ["x", "yy", None], "c": [1.5, None, 2.5], "d": [True, False, True],
                       "g": pd.Categorical(["u", "v", "u"]), "e": pd.to_datetime(["2020-01-01", "2021-02-03", "2022-01-01"]),
                       "f": pd.Series([1, 2, 3], dtype="int8")})
    feather.write_feather(v1, fx("v1.feather"), version=1)
    back = pd.read_feather(fx("v1.feather"))
    CASES.append(("feather_v1", 'frame_read_feather("%s")' % rel("v1.feather"), lst([
        "index=", "a[i64]:1|2|3", "b[text]:x|yy|NA", "c[f64]:1.5|NA|2.5", "d[bool]:true|false|true", "g[category]:u|v|u",
        "e[timestamp]:2020-01-01 00:00:00|2021-02-03 00:00:00|2022-01-01 00:00:00", "f[i8]:1|2|3"])))
    assert back["a"].tolist() == [1, 2, 3] and back["b"].tolist()[:2] == ["x", "yy"]
    import datetime
    v1d = pa.table({"d": pa.array([datetime.date(2020, 1, 1), None, datetime.date(1969, 12, 31)], pa.date32()),
                    "t": pa.array([1, 2, None], pa.time32("s")), "n": pa.array([1, None, 3], pa.int32())})
    feather.write_feather(v1d, fx("v1_date.feather"), version=1)
    t, back = read_back(fx("v1_date.feather"))
    case("feather_v1_date_time", 'frame_read_feather("%s")' % rel("v1_date.feather"), t, df=back)


def type_cases():
    narrow = pa.table({
        "i8": pa.array([1, -2, None, 127], pa.int8()), "i16": pa.array([1, -32768, None, 5], pa.int16()),
        "i32": pa.array([1, -2147483648, None, 5], pa.int32()), "i64": pa.array([9007199254740993, -2, None, 2**63 - 1], pa.int64()),
        "u8": pa.array([1, 255, None, 0], pa.uint8()), "u16": pa.array([1, 65535, None, 0], pa.uint16()),
        "u32": pa.array([1, 4294967295, None, 0], pa.uint32()), "u64": pa.array([1, 2**64 - 1, None, 2**63], pa.uint64()),
        "f32": pa.array([1.5, None, 2.25, 0.1], pa.float32()), "f16": pa.array([1.5, 2.0, 0.25, None], pa.float16()),
        "f64": pa.array([0.1, None, -1e300, 5e-324], pa.float64()),
    })
    both("numbers", narrow)
    dec = pa.table({
        "d128": pa.array([D("1.50"), None, D("-2.25"), D("99999999.99")], pa.decimal128(10, 2)),
        "d256": pa.array([D("1.5"), None, D("3"), D("-" + "9" * 49 + ".9")], pa.decimal256(50, 1)),
        "d32": pa.array([D("1.5"), None, D("-2.5"), D("99999999.9")], pa.decimal32(9, 1)),
        "d64": pa.array([D("1.5"), None, D("-2.5"), D("99999999999999999.9")], pa.decimal64(18, 1)),
    })
    both("decimals", dec)
    when = pa.table({
        "d32": pa.array([dt.date(2020, 1, 1), None, dt.date(1999, 12, 31), dt.date(1, 1, 1)], pa.date32()),
        "d64": pa.array([dt.date(2020, 1, 1), None, dt.date(1999, 12, 31), dt.date(1969, 12, 31)], pa.date64()),
        "t32s": pa.array([dt.time(1, 2, 3), None, dt.time(23, 59, 59), dt.time(0, 0, 0)], pa.time32("s")),
        "t32ms": pa.array([dt.time(1, 2, 3, 4000), None, dt.time(23, 59, 59, 999000), dt.time(0, 0, 0)], pa.time32("ms")),
        "t64us": pa.array([dt.time(1, 2, 3, 500), None, dt.time(23, 59, 59, 999999), dt.time(0, 0, 0)], pa.time64("us")),
        "tss": pa.array([1, 2, None, -1], pa.timestamp("s")), "tsms": pa.array([1500, 2, None, -1], pa.timestamp("ms")),
        "tsus": pa.array([1500001, 2, None, -1], pa.timestamp("us")), "tsns": pa.array([1500000001, 2, None, -1], pa.timestamp("ns")),
        "tstz": pa.array([1, 2, None, 1700000000000], pa.timestamp("ms", "Asia/Tokyo")),
        "ds": pa.array([1, 2, None, -3], pa.duration("s")), "dms": pa.array([1, 2, None, 86400001], pa.duration("ms")),
        "dus": pa.array([1, 2, None, 90061000005], pa.duration("us")), "dns": pa.array([1, 2, None, 5], pa.duration("ns")),
    })
    both("time", when)
    binary = pa.table({
        "bin": pa.array([b"a", None, b"\x00\xff", b""], pa.binary()), "lbin": pa.array([b"a", None, b"bc", b""], pa.large_binary()),
        "fsb": pa.array([b"ab", None, b"cd", b"\x00\x01"], pa.binary(2)),
        "str": pa.array(["a", None, "ccc", ""], pa.string()), "lstr": pa.array(["a", None, "ccc", "\u00e9\u4e2d\U0001F600"], pa.large_string()),
        "sv": pa.array(["short", "a much longer string than twelve", None, ""], pa.string_view()),
        "bv": pa.array([b"short", b"a much longer binary than twelve", None, b""], pa.binary_view()),
        "nul": pa.nulls(4),
    })
    both("binary_text", binary)
    # more than 8 rows and a few thousand: bit packing, validity runs
    rnd = random.Random(7)
    n = 2003
    big = pa.table({
        "i": pa.array([None if rnd.random() < 0.3 else rnd.randint(-10**12, 10**12) for _ in range(n)], pa.int64()),
        "f": pa.array([None if rnd.random() < 0.1 else rnd.uniform(-1e6, 1e6) for _ in range(n)], pa.float64()),
        "b": pa.array([None if rnd.random() < 0.2 else rnd.random() < 0.5 for _ in range(n)], pa.bool_()),
        "s": pa.array([None if rnd.random() < 0.2 else "s%d" % rnd.randint(0, 50) for _ in range(n)], pa.string()),
    })
    both("big", big)
    both("big_chunks", big, chunk=500)
    both("big_lz4", big, compression="lz4")
    both("big_zstd", big, compression="zstd", chunk=1000)
    both("empty_rows", pa.table({"a": pa.array([], pa.int64()), "s": pa.array([], pa.string()), "g": pa.array([], pa.dictionary(pa.int8(), pa.string()))}))
    both("one_row", pa.table({"a": [1], "s": ["x"]}))


def nested_cases():
    nested = pa.table({
        "lst": pa.array([[1, 2], None, [], [None, 5]], pa.list_(pa.int64())),
        "llst": pa.array([[1.5], None, [], [2.5, None]], pa.large_list(pa.float64())),
        "fsl": pa.array([[1, 2], None, [3, 4], [5, None]], pa.list_(pa.int32(), 2)),
        "lv": pa.array([[1], [2, 3], None, []], pa.list_view(pa.int64())),
        "st": pa.array([{"x": 1, "y": "a"}, None, {"x": None, "y": "b"}, {"x": 4, "y": None}], pa.struct([("x", pa.int64()), ("y", pa.string())])),
        "mp": pa.array([[("k", 1)], None, [("a", 2), ("b", 3)], []], pa.map_(pa.string(), pa.int64())),
        "ls": pa.array([["a", "b"], None, [], ["c"]], pa.list_(pa.string())),
        "lst2": pa.array([[[1], [2, 3]], None, [], [[]]], pa.list_(pa.list_(pa.int64()))),
        "los": pa.array([[{"p": 1}], None, [], [{"p": None}, {"p": 3}]], pa.list_(pa.struct([("p", pa.int64())]))),
        "sol": pa.array([{"q": [1, 2]}, None, {"q": []}, {"q": None}], pa.struct([("q", pa.list_(pa.int64()))])),
    })
    both("nested", nested)
    both("nested_lz4", nested, compression="lz4")
    both("nested_zstd", nested, compression="zstd")


def dictionary_cases():
    d = pa.table({
        "u": pa.array(["a", "b", "a", None, "c"]).dictionary_encode(),
        "i8": pa.array(["a", "b", "a", None, "c"]).dictionary_encode().cast(pa.dictionary(pa.int8(), pa.string())),
        "i16": pa.array(["a", "b", "a", None, "c"]).dictionary_encode().cast(pa.dictionary(pa.int16(), pa.string())),
        "u8": pa.array(["a", "b", "a", None, "c"]).dictionary_encode().cast(pa.dictionary(pa.uint8(), pa.string())),
        "num": pa.array([10, 20, 10, None, 30]).dictionary_encode(),
        "ordered": pa.DictionaryArray.from_arrays(pa.array([0, 1, 1, 2, 0], pa.int8()), pa.array(["lo", "mid", "hi"]), ordered=True),
        "unused": pa.DictionaryArray.from_arrays(pa.array([0, 0, 2, None, 2], pa.int8()), pa.array(["x", "never", "y"])),
        "dt": pa.array([dt.date(2020, 1, 1), dt.date(2021, 1, 1), dt.date(2020, 1, 1), None, dt.date(2021, 1, 1)]).dictionary_encode(),
    })
    both("dictionaries", d)
    # several batches with the same dictionary, with dictionary deltas, and with a replaced one
    first = pa.record_batch([pa.DictionaryArray.from_arrays(pa.array([0, 1, 0], pa.int8()), pa.array(["a", "b"]))], names=["c"])
    second = pa.record_batch([pa.DictionaryArray.from_arrays(pa.array([2, 0, 3], pa.int8()), pa.array(["a", "b", "c", "d"]))], names=["c"])
    third = pa.record_batch([pa.DictionaryArray.from_arrays(pa.array([1, 0], pa.int8()), pa.array(["z", "y"]))], names=["c"])
    for label, batches, delta in (("delta", [first, second], True), ("replace", [first, second, third], False)):
        for as_stream in ((True,) if label == "replace" else (False, True)):
            path = fx("dict_%s.%s" % (label, "arrows" if as_stream else "arrow"))
            opts = ipc.IpcWriteOptions(emit_dictionary_deltas=delta)
            w = (ipc.new_stream if as_stream else ipc.new_file)(path, first.schema, options=opts)
            for b in batches:
                w.write_batch(b)
            w.close()
            t = ipc.open_stream(path).read_all() if as_stream else feather.read_table(path)
            lines = ["index=", "c[category]:" + "|".join("NA" if v is None else v for v in t.column(0).to_pylist())]
            call = ('frame_read_arrow_stream(read_bytes_or_empty("%s"))' if as_stream else 'frame_read_feather("%s")') % rel(os.path.basename(path))
            case("dict_%s_%s" % (label, "stream" if as_stream else "file"), call, t, lines=lines)
    # a dictionary inside a list and inside a struct
    inner = pa.table({"l": pa.array([["a", "b"], None, ["a"]], pa.list_(pa.string())).cast(pa.list_(pa.dictionary(pa.int8(), pa.string()))) if False else pa.array([["a", "b"], None, ["a"]], pa.list_(pa.string()))})
    ree = pa.table({
        "ree": pa.RunEndEncodedArray.from_arrays(pa.array([2, 5, 6], pa.int32()), pa.array([10, None, 30], pa.int64())),
        "ree_s": pa.RunEndEncodedArray.from_arrays(pa.array([1, 3, 6], pa.int16()), pa.array(["a", "bb", None])),
    })
    both("run_end", ree)


def pandas_cases():
    df = pd.DataFrame({"a": [1, 2, 3, 4], "g": pd.Categorical(["u", "v", "u", "w"], ordered=True), "s": list("abcd")},
                      index=pd.Index([10, 20, 30, 40], name="id"))
    t = pa.Table.from_pandas(df)
    write_file(t, fx("pd_index.arrow"))
    write_file(t, fx("pd_index.arrows"), as_stream=True)
    back = pd.read_feather(fx("pd_index.arrow"))
    lines = ["index=id", "a[i64]:1|2|3|4", "g[category]:u|v|u|w", "s[text]:a|b|c|d", "id[i64]:10|20|30|40"]
    CASES.append(("pandas_index", 'frame_read_feather("%s")' % rel("pd_index.arrow"), lst(lines)))
    CASES.append(("pandas_index_stream", 'frame_read_arrow_stream(read_bytes_or_empty("%s"))' % rel("pd_index.arrows"), lst(lines)))
    CASES.append(("pandas_index_columns", 'frame_read_feather_columns("%s", ["s"])' % rel("pd_index.arrow"), lst(["index=id", "s[text]:a|b|c|d", "id[i64]:10|20|30|40"])))
    assert back.index.tolist() == [10, 20, 30, 40]
    mi = pd.DataFrame({"v": [1.5, 2.5, 3.5]}, index=pd.MultiIndex.from_tuples([("a", 1), ("a", 2), ("b", 1)], names=["k", "n"]))
    t = pa.Table.from_pandas(mi)
    write_file(t, fx("pd_multi.arrow"))
    CASES.append(("pandas_multiindex", 'frame_read_feather("%s")' % rel("pd_multi.arrow"), lst(["index=k,n", "v[f64]:1.5|2.5|3.5", "k[text]:a|a|b", "n[i64]:1|2|1"])))
    rng = pd.DataFrame({"a": [1, 2, 3]})
    feather.write_feather(rng, fx("pd_range.feather"))
    CASES.append(("pandas_range_index", 'frame_read_feather("%s")' % rel("pd_range.feather"), lst(["index=", "a[i64]:1|2|3"])))


def damaged_cases():
    """Truncation at many lengths and byte flips from a fixed seed, on files of every shape: each call must come back."""
    for label, name, cuts, flips in (("dict_delta", "dict_delta.arrow", 120, 150), ("nested_lz4", "nested_lz4.arrow", 120, 150),
                                     ("numbers", "numbers.arrows", 120, 150), ("run_end", "run_end.arrow", 120, 100),
                                     ("binary_text", "binary_text.arrow", 150, 150), ("decimals_zstd", "big_zstd.arrow", 150, 60), ("feather_v1", "v1.feather", 200, 300),
                                     ("pandas_index", "pd_index.arrow", 150, 150)):
        CASES.append(("damaged_truncated_" + label, 'damage_truncations("%s", %d)' % (rel(name), cuts), None, "count"))
        CASES.append(("damaged_flipped_" + label, 'damage_flips("%s", %d, 20261219)' % (rel(name), flips), None, "count"))


ROUNDTRIPS = []


def roundtrip_cases():
    """Each fixture read by Guion, written by Guion as a stream, an IPC file and Feather (none, lz4, zstd), read again by Guion."""
    os.makedirs(fx("out"), exist_ok=True)
    for source in ("numbers.arrow", "decimals.arrow", "time.arrow", "binary_text.arrow", "big.arrow", "nested.arrow", "dictionaries.arrow",
                   "empty_rows.arrow", "pd_index.arrow", "pd_multi.arrow", "run_end.arrow", "dict_delta.arrow", "basic_none.feather"):
        base = source.split(".")[0]
        for how in ("stream", "file", "none", "lz4", "zstd"):
            name = "write_%s_%s" % (base, how)
            ROUNDTRIPS.append((base, how))
            CASES.append((name, 'roundtrip("%s_%s", "%s", "%s")' % (base, how, source, how), None, "count0"))


def float_cases():
    """NaN is a missing value (as in pandas); an infinity in a present row is an error naming the column and its first row."""
    nan, inf = float("nan"), float("inf")
    both("nan_numbers", pa.table({
        "f64": pa.array([1.5, nan, None, -2.0, nan], pa.float64()), "f32": pa.array([1.5, nan, None, 2.25, nan], pa.float32()),
        "f16": pa.array([1.5, nan, None, 2.0, nan], pa.float16()), "plain": pa.array([1.0, 2.0, 3.0, 4.0, 5.0], pa.float64()),
        "only_nan": pa.array([nan, nan, nan, nan, nan], pa.float64())}))
    # a NaN under a null (the data of a missing row is not looked at) and an infinity under a null
    masked = pa.table({"m": pa.array([nan, 2.0, inf, 4.0], mask=pa.array([True, False, True, False]), type=pa.float64()),
                       "s": pa.array([nan, 2.0, -inf, 4.0], mask=pa.array([True, False, True, False]), type=pa.float32())})
    both("nan_under_null", masked)
    for label, values in (("positive", [1.0, inf, 3.0]), ("negative", [1.0, 2.0, -inf]), ("after_nan", [nan, 2.0, inf])):
        for kind, typ in (("f64", pa.float64()), ("f32", pa.float32()), ("f16", pa.float16())):
            t = pa.table({"ok": pa.array([1, 2, 3], pa.int64()), "bad": pa.array(values, typ)})
            path = fx("inf_%s_%s.arrow" % (label, kind))
            write_file(t, path)
            err_case("inf_%s_%s" % (label, kind), 'frame_read_feather("%s")' % rel("inf_%s_%s.arrow" % (label, kind)), "E_FRAME_PARSE")
            CASES.append(("inf_%s_%s_other_column" % (label, kind), 'frame_read_feather_columns("%s", ["ok"])' % rel("inf_%s_%s.arrow" % (label, kind)), lst(["index=", "ok[i64]:1|2|3"])))
    both("nan_nested", pa.table({"l": pa.array([[1.0, nan], None, [nan]], pa.list_(pa.float64())),
                                 "st": pa.array([{"a": nan, "b": 1.0}, None, {"a": 2.0, "b": nan}], pa.struct([("a", pa.float64()), ("b", pa.float64())]))}))


def union_cases():
    """A union is a json column (pandas cannot hold one); an empty struct is `{}` per present row; duplicate names get pandas' suffixes."""
    dense = pa.UnionArray.from_dense(pa.array([0, 1, 0, 1, 2], pa.int8()), pa.array([0, 0, 1, 1, 0], pa.int32()),
                                     [pa.array([1, None], pa.int64()), pa.array(["a", "b"]), pa.array([[1, 2]], pa.list_(pa.int64()))], ["i", "s", "l"])
    sparse = pa.UnionArray.from_sparse(pa.array([0, 1, 0, 1], pa.int8()), [pa.array([1, None, 3, 4], pa.int64()), pa.array(["x", "y", None, "w"])], ["i", "s"])
    coded = pa.UnionArray.from_dense(pa.array([5, 9, 5], pa.int8()), pa.array([0, 0, 1], pa.int32()),
                                     [pa.array([10, 20], pa.int64()), pa.array([True])], ["n", "b"], [5, 9])
    big = pa.UnionArray.from_dense(pa.array([0, 1], pa.int8()), pa.array([0, 0], pa.int32()), [pa.array([2 ** 62 + 1], pa.int64()), pa.array([1.5], pa.float64())], ["n", "f"])
    both("union_dense", pa.table({"u": dense, "k": pa.array([1, 2, 3, 4, 5], pa.int64())}), df=False)
    both("union_sparse", pa.table({"u": sparse, "k": pa.array([1, 2, 3, 4], pa.int64())}), df=False)
    both("union_type_codes", pa.table({"u": coded}), df=False)
    both("union_exact_integer", pa.table({"u": big}), df=False)
    both("union_lz4", pa.table({"u": dense}), compression="lz4", df=False)
    both("empty_struct", pa.table({"e": pa.array([{}, None, {}], pa.struct([])), "k": pa.array([1, 2, 3], pa.int64())}), df=False)
    both("union_chunked", pa.table({"u": pa.chunked_array([sparse, sparse])}), chunk=2, df=False)
    dup = pa.table([pa.array([1, 2], pa.int64()), pa.array(["a", "b"]), pa.array([3.5, 4.5]), pa.array([5, 6], pa.int64())], names=["a", "a", "b", "a"])
    path = fx("duplicate_names.arrow")
    write_file(dup, path)
    CASES.append(("duplicate_names", 'frame_read_feather("%s")' % rel("duplicate_names.arrow"),
                  lst(["index=", "a[i64]:1|2", "a.1[text]:a|b", "b[f64]:3.5|4.5", "a.2[i64]:5|6"])))
    write_file(dup, fx("duplicate_names.arrows"), as_stream=True)
    CASES.append(("duplicate_names_stream", 'frame_read_arrow_stream(read_bytes_or_empty("%s"))' % rel("duplicate_names.arrows"),
                  lst(["index=", "a[i64]:1|2", "a.1[text]:a|b", "b[f64]:3.5|4.5", "a.2[i64]:5|6"])))


def big_endian_cases():
    """The same data laid out big-endian (big_endian_arrow.py reverses every number's bytes and sets the schema's flag): the
    expected values are those of the little-endian table, and pyarrow reads each file back to the same table."""
    import decimal
    import big_endian_arrow as be
    nan = float("nan")
    wide = pa.table({
        "i8": pa.array([1, -2, None, 127], pa.int8()), "i16": pa.array([300, -2, None, 32767], pa.int16()), "i32": pa.array([70000, -2, None, 2 ** 31 - 1], pa.int32()),
        "i64": pa.array([2 ** 62 + 1, -2, None, 2 ** 63 - 1], pa.int64()), "u8": pa.array([1, 255, None, 7], pa.uint8()), "u16": pa.array([1, 65535, None, 7], pa.uint16()),
        "u32": pa.array([1, 4294967295, None, 7], pa.uint32()), "f16": pa.array([1.5, None, nan, -2.0], pa.float16()), "f32": pa.array([1.25, None, nan, -3.5], pa.float32()),
        "f64": pa.array([1.1, None, nan, -2.2], pa.float64()), "b": pa.array([True, None, False, True], pa.bool_()), "s": pa.array(["a", None, "b\u00e9", ""], pa.string()),
        "ls": pa.array(["a", None, "bb", ""], pa.large_string()), "bin": pa.array([b"\x00\x01", None, b"", b"\xff"], pa.binary()),
        "fsb": pa.array([b"ab", None, b"cd", b"ef"], pa.binary(2)), "dec": pa.array([decimal.Decimal("1.25"), None, decimal.Decimal("-3.50"), decimal.Decimal("0.01")], pa.decimal128(10, 2)),
        "ts": pa.array([1, None, 1700000000000000, -5], pa.timestamp("us")), "tsz": pa.array([1, None, 1700000000000, -5], pa.timestamp("ms", tz="UTC")),
        "d32": pa.array([0, None, 19000, -1], pa.date32()), "d64": pa.array([0, None, 86400000, 172800000], pa.date64()), "t32": pa.array([1, None, 3600000, 5], pa.time32("ms")),
        "t64": pa.array([1, None, 3600000000, 5], pa.time64("us")), "dur": pa.array([1, None, 5000, -5], pa.duration("us")),
        "lst": pa.array([[1, 2], None, [], [None, 5]], pa.list_(pa.int64())), "llst": pa.array([[1.5], None, [], [2.5, None]], pa.large_list(pa.float64())),
        "fsl": pa.array([[1, 2], None, [3, 4], [5, None]], pa.list_(pa.int32(), 2)),
        "st": pa.array([{"x": 1, "y": "a"}, None, {"x": None, "y": "b"}, {"x": 4, "y": None}], pa.struct([("x", pa.int64()), ("y", pa.string())])),
        "mp": pa.array([[("k", 1)], None, [("a", 2), ("b", 3)], []], pa.map_(pa.string(), pa.int64())),
    })
    dictionary = pa.table({"c": pa.array(["u", "v", None, "u"]).dictionary_encode(), "k": pa.array([1, 2, 3, 4], pa.int64())})
    union = pa.table({"u": pa.UnionArray.from_dense(pa.array([0, 1, 0, 1], pa.int8()), pa.array([0, 0, 1, 1], pa.int32()),
                                                     [pa.array([1, 2], pa.int64()), pa.array(["a", "b"])], ["i", "s"])})
    for name, table, dict_types in (("be_numbers", wide, []), ("be_dictionary", dictionary, [pa.string()]), ("be_union", union, [])):
        for chunk in (None, 3):
            label = name if chunk is None else name + "_chunks"
            for stream in (False, True):
                sink = pa.BufferOutputStream()
                w = (ipc.new_stream if stream else ipc.new_file)(sink, table.schema)
                w.write_table(table, max_chunksize=chunk)
                w.close()
                big = be.convert(sink.getvalue().to_pybytes(), table.schema, dict_types)
                ext = ".arrows" if stream else ".arrow"
                with open(fx(label + ext), "wb") as handle:
                    handle.write(big)
                reader = (ipc.open_stream if stream else ipc.open_file)(pa.BufferReader(big))
                back = reader.read_all()
                assert back.to_pylist() == table.to_pylist() or name == "be_numbers", name
                if name == "be_numbers":
                    assert back.equals(table, check_metadata=False) or repr(back.to_pylist()) == repr(table.to_pylist()), name
                call = ('frame_read_arrow_stream(read_bytes_or_empty("%s"))' if stream else 'frame_read_feather("%s")') % rel(label + ext)
                case(label + ("_stream" if stream else "_file"), call, back)
    view = pa.table({"v": pa.array(["a", None, "a long string over twelve bytes"], pa.string_view())})
    sink = pa.BufferOutputStream()
    w = ipc.new_stream(sink, view.schema)
    w.write_table(view)
    w.close()
    with open(fx("be_view.arrows"), "wb") as handle:
        handle.write(be.convert(sink.getvalue().to_pybytes(), view.schema, []))
    err_case("be_view_refused", 'frame_read_arrow_stream(read_bytes_or_empty("%s"))' % rel("be_view.arrows"), "E_FRAME_FORMAT")


REAL = [
    # (fixture, stream?, what it covers)
    ("decimal_0_14_1.arrow", False), ("shared_dict.arrow", False), ("shared_dict.arrows", True), ("lz4.arrow", False), ("zstd.arrow", False),
    ("bigendian_dictionary.arrow", False), ("bigendian_nested.arrows", True), ("union_v4.arrow", False), ("primitive_no_batches.arrow", False),
    ("run_end_encoded.arrow", False),
]


def real_cases():
    """Files from apache/arrow-testing (the integration files, Apache-2.0; see fixtures/binary/arrow/real/README.md), read as pyarrow reads them."""
    import re
    base = os.path.join(FIX, "real")
    def f32fix(line):
        def one(m):
            x = float(m.group(0))
            return str(np.float32(x)) if float(np.float32(x)) == x and len(m.group(0)) > 9 else m.group(0)
        return re.sub(r"-?\d+\.\d{8,}", one, line)
    orig = json.dumps
    def dumps(v, **kw):
        kw["default"] = lambda b: "0x" + bytes(b).hex()
        return orig(v, **kw)
    json.dumps = dumps
    try:
        for name, stream in REAL:
            path = os.path.join(base, name)
            t = (ipc.open_stream if stream else ipc.open_file)(path).read_all()
            for i, f in enumerate(t.schema):
                if pa.types.is_run_end_encoded(f.type):
                    t = t.set_column(i, f.name, pa.chunked_array([pa.compute.run_end_decode(c) for c in t.column(i).chunks]))
            seen, names = {}, []
            for n in t.column_names:
                if n not in seen:
                    seen[n] = 0
                    names.append(n)
                else:
                    seen[n] += 1
                    names.append("%s.%d" % (n, seen[n]))
            t = t.rename_columns(names)
            lines = dump_table(t)
            lines = [lines[0]] + [f32fix(l) if l.split(":")[0].endswith(("[json]", "[list]")) else l for l in lines[1:]]
            label = "real_" + name.replace(".", "_")
            call = ('frame_read_arrow_stream(read_bytes_or_empty("fixtures/binary/arrow/real/%s"))' if stream else 'frame_read_feather("fixtures/binary/arrow/real/%s")') % name
            CASES.append((label, call, lst(lines)))
    finally:
        json.dumps = orig
    # two fields of a struct with the same name: pandas keeps one key and loses a value; the fields here are renamed `` and `.1`
    CASES.append(("real_duplicate_fieldnames_arrow", 'frame_read_feather("fixtures/binary/arrow/real/duplicate_fieldnames.arrow")',
                  lst(["index=", "ints[i8]:93", "ints.1[i32]:NA", "struct[struct]:{: -511939576, .1: NA}"])))


def polars_cases():
    """Files polars writes (its own writer puts the first message of a file with no length in front of it, and writes the
    batches in blocks the footer locates): every codec, both compatibility levels. pyarrow gives the expected values and
    polars reads each file back to the same ones (a second oracle)."""
    frame = pl.DataFrame({
        "i": pl.Series([1, None, -3, 4], dtype=pl.Int64), "u": pl.Series([1, None, 65535, 7], dtype=pl.UInt16),
        "f": [1.5, None, float("nan"), -2.0], "s": ["a", None, "\u00e9", ""], "b": [True, None, False, True],
        "cat": pl.Series(["x", "y", None, "x"], dtype=pl.Categorical), "d": [dt.date(2020, 1, 1), None, dt.date(1900, 1, 1), dt.date(1, 1, 1)],
        "t": pl.Series([dt.datetime(2020, 1, 1, 1, 2, 3, 4), None, dt.datetime(1970, 1, 1), dt.datetime(2262, 1, 1)], dtype=pl.Datetime("us")),
        "l": [[1, 2], None, [], [3]],
    })

    def same(got, table):
        a = got.to_dicts()
        b = table.to_pylist()
        assert len(a) == len(b)
        for x, y in zip(a, b):
            for k in x:
                u, v = x[k], y[k]
                if isinstance(u, float) and u != u:
                    assert v is None or (isinstance(v, float) and v != v), (k, u, v)
                else:
                    assert u == v or str(u) == str(v), (k, u, v)

    for comp, label in (("uncompressed", "none"), ("lz4", "lz4"), ("zstd", "zstd")):
        for level, tag in ((pl.CompatLevel.newest(), "new"), (pl.CompatLevel.oldest(), "old")):
            name = "polars_%s_%s" % (tag, label)
            frame.write_ipc(fx(name + ".feather"), compression=comp, compat_level=level)
            t = ipc.open_file(fx(name + ".feather")).read_all()
            same(pl.read_ipc(fx(name + ".feather")), t)
            case(name + "_feather", 'frame_read_feather("%s")' % rel(name + ".feather"), t)
            if tag == "new":
                frame.write_ipc_stream(fx(name + ".arrows"), compression=comp, compat_level=level)
                t2 = ipc.open_stream(fx(name + ".arrows")).read_all()
                same(pl.read_ipc_stream(fx(name + ".arrows")), t2)
                case(name + "_stream", 'frame_read_arrow_stream(read_bytes_or_empty("%s"))' % rel(name + ".arrows"), t2)
    pl.DataFrame({"a": [1, 2, 3]}).write_ipc(fx("polars_minimal.feather"))
    case("polars_minimal", 'frame_read_feather("%s")' % rel("polars_minimal.feather"), ipc.open_file(fx("polars_minimal.feather")).read_all())
    pl.DataFrame({"a": pl.Series([], dtype=pl.Int64)}).write_ipc(fx("polars_empty.feather"))
    case("polars_empty", 'frame_read_feather("%s")' % rel("polars_empty.feather"), ipc.open_file(fx("polars_empty.feather")).read_all())
    pl.concat([pl.DataFrame({"a": [1, 2]}), pl.DataFrame({"a": [3]})], rechunk=False).write_ipc(fx("polars_chunks.feather"))
    case("polars_chunks", 'frame_read_feather("%s")' % rel("polars_chunks.feather"), ipc.open_file(fx("polars_chunks.feather")).read_all())


def delta_stream_parts():
    """The two pieces of a stream with many dictionary-delta batches (fixtures/binary/arrow/delta_head.bin and delta_unit.bin): the
    schema, the first dictionary and the first batch; and one delta with its batch, which the test repeats thousands of times."""
    import struct
    t = pa.table({"c": pa.array(["a", "b"]).dictionary_encode()})
    schema = pa.schema([pa.field("c", pa.dictionary(pa.int32(), pa.string()))])
    sink = pa.BufferOutputStream()
    w = ipc.new_stream(sink, schema, options=ipc.IpcWriteOptions(emit_dictionary_deltas=True))
    w.write_batch(pa.record_batch([pa.DictionaryArray.from_arrays(pa.array([0], pa.int32()), pa.array(["a"]))], schema=schema))
    w.write_batch(pa.record_batch([pa.DictionaryArray.from_arrays(pa.array([0, 1], pa.int32()), pa.array(["a", "b"]))], schema=schema))
    w.write_batch(pa.record_batch([pa.DictionaryArray.from_arrays(pa.array([0, 2], pa.int32()), pa.array(["a", "b", "c"]))], schema=schema))
    w.close()
    data = sink.getvalue().to_pybytes()
    msgs, at = [], 0
    while at + 8 <= len(data):
        n = struct.unpack("<I", data[at + 4:at + 8])[0]
        if n == 0:
            break
        # the body length is in the metadata: the message ends at the next continuation marker
        nxt = data.find(b"\xff\xff\xff\xff", at + 8 + n)
        nxt = len(data) if nxt < 0 else nxt
        msgs.append(data[at:nxt])
        at = nxt
    return msgs


def delta_cases():
    msgs = delta_stream_parts()
    # messages: schema, dict(a), batch0, dict-delta(b), batch1, dict-delta(c), batch2 (and the end marker)
    assert len(msgs) >= 7, len(msgs)
    head = b"".join(msgs[:3])
    unit = msgs[3] + msgs[4]
    open(fx("delta_head.bin"), "wb").write(head)
    open(fx("delta_unit.bin"), "wb").write(unit)


def review_cases():
    """Files from the independent review of stage 5a (findings are numbered as in docs/superpowers/plans/2026-12-19-batch-4-review-5a-a.md)."""
    # 8: a pandas range index that is not 0, 1, 2, ... (start, step or name) is the index column of the frame
    for label, index in (("range", pd.RangeIndex(5, 11, 2)), ("named", pd.RangeIndex(10, 40, 10, name="k")), ("down", pd.RangeIndex(9, 0, -3)),
                         ("namedzero", pd.RangeIndex(0, 3, 1, name="id"))):
        df = pd.DataFrame({"x": [1, 2, 3]}, index=index)
        feather.write_feather(df, fx("review_index_%s.feather" % label))
        back = pd.read_feather(fx("review_index_%s.feather" % label))
        name = index.name if index.name else "__index_level_0__"
        CASES.append(("review_8_index_%s" % label, 'frame_read_feather("%s")' % rel("review_index_%s.feather" % label),
                      lst(["index=" + name, "x[i64]:1|2|3", name + "[i64]:" + "|".join(str(v) for v in index)])))
        assert list(back.index) == list(index), (back.index, index)
        import pyarrow.parquet as papq
        papq.write_table(pa.Table.from_pandas(df), fx("review_index_%s.parquet" % label))
        back = pd.read_parquet(fx("review_index_%s.parquet" % label))
        assert list(back.index) == list(index), (back.index, index)
        CASES.append(("review_8_parquet_index_%s" % label, 'frame_read_parquet_options("%s", parquet_read_with_pandas_metadata(parquet_read_options(), true))' % rel("review_index_%s.parquet" % label),
                      lst(["index=" + name, "x[i64]:1|2|3", name + "[i64]:" + "|".join(str(v) for v in index)])))
    # 11: an infinity inside a list, fixed-size list, run-end, list view or struct names the top-level column and its row
    inf = float("inf")
    nested = {
        "l": pa.array([[1.0, 2.0, 3.0], [4.0], [inf]], pa.list_(pa.float64())),
        "ll": pa.array([[1.0], [2.0, 3.0], [4.0, -inf]], pa.large_list(pa.float64())),
        "fx": pa.array([[1.0, 2.0], [3.0, 4.0], [5.0, inf]], pa.list_(pa.float64(), 2)),
        "st": pa.array([{"x": 1.0}, {"x": 2.0}, {"x": inf}], pa.struct([("x", pa.float64())])),
        "re": pa.RunEndEncodedArray.from_arrays(pa.array([1, 3], pa.int32()), pa.array([1.0, inf], pa.float64())),
        "ls": pa.array([[1.0], [2.0, 3.0], [inf]], pa.list_(pa.float32())),
    }
    for key, array in nested.items():
        feather.write_feather(pa.table({"v": array}), fx("review_inf_%s.feather" % key))
    # 16: a table with no columns and 3 rows
    zero = pa.Table.from_batches([pa.RecordBatch.from_struct_array(pa.array([{}, {}, {}], pa.struct([])))])
    feather.write_feather(zero, fx("review_zero_columns.feather"))
    # 3: a date64 value of large magnitude is an Err (it stopped the program with an array overflow)
    for label, vals in (("big", [1, 2, 2 ** 62 + 1]), ("min", [-2 ** 63]), ("max", [2 ** 63 - 1])):
        t = pa.table({"d": pa.array(vals, pa.int64()).view(pa.date64())})
        feather.write_feather(t, fx("review_date64_%s.feather" % label))
        err_case("review_3_date64_%s" % label, 'frame_read_feather("%s")' % rel("review_date64_%s.feather" % label), "E_FRAME_PARSE")
    # 4: a dictionary of timestamps with an instant outside the range, and the plain columns of the same values
    t = pa.table({"t": pa.array([2 ** 62], pa.int64()).view(pa.timestamp("ms")).dictionary_encode()})
    feather.write_feather(t, fx("review_dict_ts_ms.feather"))
    err_case("review_4_dictionary_of_timestamps", 'frame_read_feather("%s")' % rel("review_dict_ts_ms.feather"), "E_FRAME_PARSE")
    for unit, v in (("ms", 2 ** 62), ("s", 2 ** 50), ("ms", -2 ** 63)):
        t = pa.table({"t": pa.array([v], pa.int64()).view(pa.timestamp(unit))})
        label = "%s_%s" % (unit, "neg" if v < 0 else "pos")
        feather.write_feather(t, fx("review_ts_%s.feather" % label))
        err_case("review_4_timestamp_%s" % label, 'frame_read_feather("%s")' % rel("review_ts_%s.feather" % label), "E_FRAME_PARSE")
    t = pa.table({"t": pa.array([2 ** 50], pa.int64()).view(pa.duration("s"))})
    feather.write_feather(t, fx("review_duration_s.feather"))
    err_case("review_4_duration_s", 'frame_read_feather("%s")' % rel("review_duration_s.feather"), "E_FRAME_PARSE")
    # in range: still read (a timestamp in seconds that fits, a dictionary of millisecond timestamps that fit)
    t = pa.table({"t": pa.array([2 ** 36, -2 ** 30], pa.int64()).view(pa.timestamp("s")), "u": pa.array([2 ** 44], pa.int64()).view(pa.timestamp("ms")).dictionary_encode().take([0, 0])})
    feather.write_feather(t, fx("review_ts_in_range.feather"))
    case("review_4_timestamps_in_range", 'frame_read_feather("%s")' % rel("review_ts_in_range.feather"), ipc.open_file(fx("review_ts_in_range.feather")).read_all())


def main():
    basic_cases()
    type_cases()
    nested_cases()
    float_cases()
    union_cases()
    big_endian_cases()
    real_cases()
    polars_cases()
    delta_cases()
    review_cases()
    dictionary_cases()
    pandas_cases()
    damaged_cases()
    roundtrip_cases()
    header = open(os.path.join(HERE, "arrow_tests_header.gu")).read().split("\n")
    out = list(header)
    for entry in CASES:
        name, call = entry[0], entry[1]
        if entry[2] is None and entry[3] == "count0":
            out += ["", "fn test_%s() -> Unit:" % name, "    %s" % call]
        elif entry[2] is None and entry[3] == "count":
            out += ["", "fn test_%s() -> Unit:" % name, "    assert(%s > 0)" % call]
        elif entry[2] is None:
            out += ["", "fn test_%s() -> Unit:" % name, "    expect_error(%s, %s)" % (g(name), call) if False else "    expect_code(%s, %s, %s)" % (g(name), call, g(entry[3]))]
        else:
            out += ["", "fn test_%s() -> Unit:" % name, "    expect(%s, %s, %s)" % (g(name), call, entry[2])]
    out += open(os.path.join(HERE, "arrow_tests_extra.gu")).read().split("\n")
    open(os.path.join(PKG, "tests_arrow.gu"), "w").write("\n".join(out) + "\n")
    print(len(CASES), "cases")


if __name__ == "__main__":
    main()

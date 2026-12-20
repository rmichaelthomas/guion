"""ORC files read and written by `frames` against pandas 3.1.1, pyarrow 26 and pyorc.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_orc.py

Builds the fixtures under packages/frames/fixtures/binary/orc with pyorc and pyarrow (every type, every compression, the
dictionary and direct string encodings, nested columns, every RLE v2 sub-encoding, writer zones, several stripes and row groups,
seeded random tables, the calendar flags of Java and C++ writers, hostile files built by hand) and writes
packages/frames/tests_orc.gu (reads, columns, filters, stripes, metadata, statistics, writes) and tests_orc_damaged.gu
(truncations, seeded byte flips, crafted counts, cycles and huge claims). The files under fixtures/binary/orc/apache are copies of
the examples of the Apache ORC project (see the README beside them) and are only read here.

The expected lines are what pyarrow (the engine of `pandas.read_orc`) holds for each file, as `name[kind]:cell|cell`; a top-level
float column is written as the IEEE bits of each value, since Guion and Python print the shortest digits of a tie differently. Where
pyarrow refuses a file the format allows (years outside 1677 to 2262, a root that is not a struct) the expected values come from
pyorc, or from the labels the file was built from, and the test says so. `verify_orc.py` opens the files Guion writes.
"""

import datetime as dt
import decimal
import json
import os
import random
import struct
import sys
import warnings
import zoneinfo

import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.compute as pc
import pyarrow.orc as orc
import pyorc

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import expected_orc_common as E  # noqa: E402

ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
PKG = os.path.join(ROOT, "packages", "frames")
FIX = os.path.join(PKG, "fixtures", "binary", "orc")
os.makedirs(os.path.join(FIX, "out"), exist_ok=True)
K = pyorc.CompressionKind
UTC = dt.timezone.utc  # naive datetimes would be taken in the zone of the machine, so every instant is built in UTC


def U(*args):
    return dt.datetime(*args, tzinfo=UTC)

CASES = []
DAMAGED = []


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t") + '"'


def rel(name):
    return "fixtures/binary/orc/" + name


def fx(name):
    return os.path.join(FIX, name)


def lst(lines):
    return "[" + ", ".join(g(x) for x in lines) + "]"


def bits64(v):
    return str(struct.unpack("<Q", struct.pack("<d", float(v)))[0])


def lines(table):
    """The lines of expected_orc_common, with top-level float columns as IEEE bits."""
    out = []
    for i, f in enumerate(table.schema):
        col = table.column(i)
        values = col.to_pylist()
        if pa.types.is_floating(f.type):
            cells = ["NA" if v is None else bits64(v) for v in values]
        else:
            cells = [E.cell(v, f.type) for v in values]
        out.append("%s[%s]:%s" % (f.name, E.kind_of(f.type), "|".join(cells)))
    return out


# ------------------------------------------------------------------------------------------------------------------
# Fixtures built with pyorc and pyarrow
# ------------------------------------------------------------------------------------------------------------------

random.seed(7)


def maybe(x, p=0.15):
    return None if random.random() < p else x


def write(name, schema, rows, **kw):
    kw.setdefault("timezone", zoneinfo.ZoneInfo("UTC"))  # a file must not depend on the zone of the machine that made it
    with open(fx(name), "wb") as f:
        w = pyorc.Writer(f, schema, **kw)
        for r in rows:
            w.write(r)
        w.close()


ALL = ("struct<b:boolean,t:tinyint,s:smallint,i:int,l:bigint,f:float,d:double,str:string,ch:char(4),vc:varchar(10),bin:binary,"
       "dec1:decimal(12,2),dec2:decimal(38,5),dt:date,ts:timestamp>")


def all_rows(n):
    rows = []
    for i in range(n):
        rows.append((
            maybe(i % 3 == 0), maybe(random.randint(-128, 127)), maybe(random.randint(-32768, 32767)),
            maybe(random.randint(-2**31, 2**31 - 1)), maybe(random.randint(-2**63, 2**63 - 1)),
            maybe(random.uniform(-1e6, 1e6)), maybe(random.uniform(-1e15, 1e15)),
            maybe(random.choice(["alpha", "beta", "gamma", "日本語", "", "x" * 50])),
            maybe("c%03d" % (i % 100)), maybe("v%d" % i),
            maybe(os.urandom(random.randint(0, 6))),
            maybe(decimal.Decimal(random.randint(-10**9, 10**9)).scaleb(-2)),
            maybe(decimal.Decimal(random.randint(-10**29, 10**29)).scaleb(-5)),
            maybe(dt.date(1900, 1, 1) + dt.timedelta(days=random.randint(0, 80000))),
            maybe(U(1950, 1, 1) + dt.timedelta(seconds=random.randint(0, 3 * 10**9), microseconds=random.randint(0, 999999))),
        ))
    return rows


EXTREME = [(U(1, 1, 3, 0, 0, 0),), (U(1582, 10, 4, 12, 30, 15, 123456),), (U(1600, 1, 1, 0, 0, 0, 1),),
    (U(1969, 12, 31, 23, 59, 59),), (U(1970, 1, 1),), (U(2015, 1, 1),),
    (U(2262, 4, 11, 23, 47, 16, 854775),), (U(9999, 12, 31, 23, 59, 59),), (None,)]


def build_fixtures():
    rows = all_rows(240)
    for comp in ["NONE", "ZLIB", "SNAPPY", "LZ4", "ZSTD"]:
        write("all_%s.orc" % comp.lower(), ALL, rows, compression=getattr(K, comp), stripe_size=1 << 14, row_index_stride=50)
    write("all_dict.orc", ALL, rows, dict_key_size_threshold=1.0, row_index_stride=100)
    write("all_nodict.orc", ALL, rows, dict_key_size_threshold=0.0, row_index_stride=100)
    write("all_bloom.orc", ALL, rows, bloom_filter_columns=["i", "str", "l"], row_index_stride=40)
    write("all_block512.orc", ALL, rows, compression_block_size=1024, memory_block_size=512, compression=K.ZLIB)
    write("all_stride0.orc", ALL, rows, row_index_stride=0)
    ns = ("struct<id:int,li:array<int>,ls:array<string>,m:map<string,int>,st:struct<a:int,b:string,c:array<double>>,"
          "u:uniontype<int,string,double>,lm:array<map<int,string>>,ll:array<array<bigint>>>")
    nrows = []
    for i in range(160):
        nrows.append((i,
                      maybe([random.randint(-5, 5) for _ in range(random.randint(0, 5))]),
                      maybe([maybe("s%d" % random.randint(0, 9), 0.2) for _ in range(random.randint(0, 4))]),
                      maybe({("k%d" % j): maybe(random.randint(0, 100), 0.2) for j in range(random.randint(0, 3))}),
                      maybe((maybe(random.randint(0, 10)), maybe("b%d" % i), maybe([random.random() for _ in range(random.randint(0, 3))]))),
                      maybe(random.choice([random.randint(0, 9), "u%d" % i, random.random()])),
                      maybe([{random.randint(0, 3): "v%d" % j} for j in range(random.randint(0, 3))]),
                      maybe([[random.randint(0, 9) for _ in range(random.randint(0, 3))] for _ in range(random.randint(0, 3))]),
                      ))
    for comp in ["NONE", "ZLIB", "ZSTD"]:
        write("nested_%s.orc" % comp.lower(), ns, nrows, compression=getattr(K, comp), stripe_size=1 << 13, row_index_stride=30)
    # integers that exercise every RLE v2 sub-encoding
    isch = "struct<rep:bigint,delta:bigint,seq:bigint,dsc:bigint,small:int,wide:bigint,patched:bigint,bigs:bigint,neg:bigint,const:int,cyc:int>"
    irows = []
    for i in range(1500):
        pat = 1_000_000 if (i % 97 == 0) else random.randint(0, 100)
        irows.append((7 if i < 750 else i, i * 3, i, 100000 - i, random.randint(0, 15), random.randint(-2**40, 2**40), pat,
                      random.choice([2**63 - 1, -2**63, 0, 1]), -i * i, 42, i % 5))
    write("ints.orc", isch, irows, row_index_stride=250, stripe_size=1 << 13)
    # zones
    tsch = "struct<ts:timestamp,tz:timestamp with local time zone>"
    trows = []
    for i in range(150):
        base = dt.datetime(1960, 1, 1, tzinfo=dt.timezone.utc) + dt.timedelta(seconds=random.randint(-10**8, 2 * 10**9), microseconds=random.randint(0, 999999))
        trows.append((maybe(base), maybe(base)))
    for z in ["UTC", "America/Los_Angeles", "Asia/Kolkata", "Europe/Berlin"]:
        write("ts_%s.orc" % z.replace("/", "_").lower(), tsch, trows, timezone=zoneinfo.ZoneInfo(z))
    write("ts_extreme.orc", "struct<ts:timestamp>", EXTREME)
    # wall clocks from before a zone's first transition: C++ ORC gives them the offset the zone has right after it (zones
    # whose first transition only renames their mean time keep the mean time's offset)
    early = []
    rng = random.Random(11)
    for _ in range(60):
        early.append((dt.datetime(rng.randint(1678, 1920), rng.randint(1, 12), rng.randint(1, 28), rng.randint(0, 23), rng.randint(0, 59), rng.randint(0, 59), rng.choice([0, 999999]), tzinfo=dt.timezone.utc),
                      dt.datetime(rng.randint(1678, 1920), rng.randint(1, 12), rng.randint(1, 28), rng.randint(0, 23), rng.randint(0, 59), rng.randint(0, 59), tzinfo=dt.timezone.utc)))
    for z in ["America/Los_Angeles", "Asia/Kolkata", "Europe/Moscow", "America/Sao_Paulo", "Pacific/Apia", "America/St_Johns", "Africa/Casablanca", "Asia/Kathmandu"]:
        write("tsold_%s.orc" % z.replace("/", "_").lower(), tsch, early, timezone=zoneinfo.ZoneInfo(z))
    write("tiny_all.orc", ALL, rows[:12], compression=K.NONE, row_index_stride=4, dict_key_size_threshold=1.0, bloom_filter_columns=["i", "str"])
    write("tiny_nested.orc", ns, nrows[:12], compression=K.NONE, row_index_stride=4)
    write("empty.orc", ALL, [])
    write("one.orc", ALL, rows[:1])
    write("allnull.orc", "struct<a:int,b:string,c:array<int>>", [(None, None, None)] * 50)
    write("nocols.orc", "struct<>", [])
    # several stripes and row groups, for filters, stripes and statistics
    srows = []
    for i in range(3000):
        srows.append((i, i % 13 if i % 7 else None, (i * 37 % 1000) / 8.0 if i % 11 else None, "k%05d" % i if i % 5 else None, i % 2 == 0, i // 1000))
    write("stripes.orc", "struct<id:bigint,n:int,x:double,s:string,flag:boolean,part:int>", srows, row_index_stride=100,
          compression=K.ZSTD)
    # pyarrow's writer: negative fractions before 1970 (C++ stores a negative count of nanoseconds)
    table = pa.table({
        "ts": pa.array([dt.datetime(1969, 12, 31, 23, 59, 59, 500000), dt.datetime(1960, 5, 5, 1, 2, 3, 4), None, dt.datetime(2020, 2, 29, 12, 0, 0, 123456)], pa.timestamp("us")),
        "d": pa.array([dt.date(1969, 12, 31), dt.date(1900, 1, 1), None, dt.date(2038, 1, 19)]),
        "s": pa.array(["a", None, "ccc", ""]),
    })
    orc.write_table(table, fx("pa_negative.orc"), compression="zlib")
    # random tables of pyarrow's writer (the read direction of the random round trip)
    random_tables()
    hybrid()


def rand_column(rng, kind, n):
    nulls = [rng.random() < 0.2 for _ in range(n)]

    def pick(f):
        return [None if nulls[i] else f(i) for i in range(n)]
    if kind == "bool":
        return pa.array(pick(lambda i: rng.random() < 0.5), pa.bool_())
    if kind in ("int8", "int16", "int32", "int64"):
        bits = int(kind[3:])
        mode = rng.choice(["small", "wide", "runs"])
        if mode == "small":
            f = lambda i: rng.randint(-5, 5)
        elif mode == "wide":
            f = lambda i: rng.randint(-2**(bits - 1), 2**(bits - 1) - 1)
        else:
            f = lambda i: (i // 9) * 3 - 100
        return pa.array(pick(lambda i: max(-2**(bits - 1), min(2**(bits - 1) - 1, f(i)))), getattr(pa, kind)())
    if kind == "float64":
        return pa.array(pick(lambda i: rng.choice([rng.uniform(-1e9, 1e9), 0.0, -0.0, 1e-300, 1e308])), pa.float64())
    if kind == "float32":
        return pa.array(pick(lambda i: float(np.float32(rng.uniform(-1e6, 1e6)))), pa.float32())
    if kind == "string":
        words = ["", "a", "bb", "日本語", "x" * rng.randint(1, 40), "line\nbreak"]
        return pa.array(pick(lambda i: rng.choice(words) if rng.random() < 0.7 else "w%d" % rng.randint(0, 10**6)), pa.string())
    if kind == "binary":
        return pa.array(pick(lambda i: bytes(rng.randrange(256) for _ in range(rng.randint(0, 8)))), pa.binary())
    if kind == "date":
        return pa.array(pick(lambda i: dt.date(1800, 1, 1) + dt.timedelta(days=rng.randint(0, 120000))), pa.date32())
    if kind == "timestamp":
        return pa.array(pick(lambda i: dt.datetime(1900, 1, 1) + dt.timedelta(seconds=rng.randint(0, 4 * 10**9), microseconds=rng.randint(0, 999999))), pa.timestamp("us"))
    if kind == "decimal":
        return pa.array(pick(lambda i: decimal.Decimal(rng.randint(-10**14, 10**14)).scaleb(-4)), pa.decimal128(18, 4))
    if kind == "decimal38":
        return pa.array(pick(lambda i: decimal.Decimal(rng.randint(-10**30, 10**30)).scaleb(-8)), pa.decimal128(38, 8))
    if kind == "list_int":
        return pa.array(pick(lambda i: [rng.randint(-9, 9) for _ in range(rng.randint(0, 4))]), pa.list_(pa.int32()))
    if kind == "list_string":
        return pa.array(pick(lambda i: [None if rng.random() < 0.2 else "e%d" % rng.randint(0, 9) for _ in range(rng.randint(0, 3))]), pa.list_(pa.string()))
    if kind == "struct":
        return pa.array(pick(lambda i: {"a": None if rng.random() < 0.2 else rng.randint(0, 99), "b": None if rng.random() < 0.2 else "s%d" % i}),
                        pa.struct([("a", pa.int64()), ("b", pa.string())]))
    if kind == "map":
        return pa.array(pick(lambda i: [("k%d" % j, rng.randint(0, 9)) for j in range(rng.randint(0, 3))]), pa.map_(pa.string(), pa.int32()))
    raise ValueError(kind)


KINDS = ["bool", "int8", "int16", "int32", "int64", "float64", "float32", "string", "binary", "date", "timestamp", "decimal", "decimal38",
         "list_int", "list_string", "struct", "map"]


def random_tables():
    for seed in range(12):
        rng = random.Random(1000 + seed)
        n = rng.choice([1, 7, 100, 333, 700])
        picked = rng.sample(KINDS, rng.randint(2, 7))
        table = pa.table({"c%d_%s" % (i, k): rand_column(rng, k, n) for i, k in enumerate(picked)})
        comp = rng.choice(["uncompressed", "zlib", "snappy", "zstd", "lz4"])
        orc.write_table(table, fx("random_%02d.orc" % seed), compression=comp, stripe_size=rng.choice([1 << 12, 1 << 20]),
                        row_index_stride=rng.choice([10, 100, 10000]), dictionary_key_size_threshold=rng.choice([0.0, 0.5, 1.0]))


def varint(n):
    out = b""
    while n >= 0x80:
        out += bytes([n & 0x7F | 0x80])
        n >>= 7
    return out + bytes([n])


def read_varint(buf, i):
    v = 0
    shift = 0
    while True:
        c = buf[i]
        i += 1
        v |= (c & 0x7F) << shift
        shift += 7
        if c < 0x80:
            return v, i


def patch_footer(src, dst, calendar, writer):
    """Copies an uncompressed file with the calendar (footer field 11) and writer (field 9) replaced."""
    b = open(src, "rb").read()
    pl = b[-1]
    ps = b[-1 - pl:-1]
    i = 0
    fields = []
    while i < len(ps):
        key, i = read_varint(ps, i)
        num, wire = key >> 3, key & 7
        if wire == 0:
            v, i = read_varint(ps, i)
            fields.append((num, wire, v))
        else:
            ln, i = read_varint(ps, i)
            fields.append((num, wire, ps[i:i + ln]))
            i += ln
    flen = [v for n, w, v in fields if n == 1][0]
    footer = b[-1 - pl - flen:-1 - pl]
    out = b""
    i = 0
    while i < len(footer):
        start = i
        key, i = read_varint(footer, i)
        num, wire = key >> 3, key & 7
        if wire == 0:
            _, i = read_varint(footer, i)
        elif wire == 2:
            ln, i = read_varint(footer, i)
            i += ln
        elif wire == 1:
            i += 8
        elif wire == 5:
            i += 4
        if num not in (9, 11):
            out += footer[start:i]
    if writer is not None:
        out += varint(9 << 3) + varint(writer)
    if calendar is not None:
        out += varint(11 << 3) + varint(calendar)
    nps = b""
    for n, w, v in fields:
        if n == 1:
            v = len(out)
        nps += varint(n << 3) + varint(v) if w == 0 else varint(n << 3 | 2) + varint(len(v)) + v
    open(dst, "wb").write(b[:len(b) - 1 - pl - flen] + out + nps + bytes([len(nps)]))


HYBRID_LABELS = [dt.date(1, 3, 1), dt.date(1000, 2, 28), dt.date(1500, 1, 1), dt.date(1582, 10, 4), dt.date(1582, 10, 15),
                 dt.date(1582, 10, 16), dt.date(1700, 3, 1), dt.date(1900, 1, 1)]
HYBRID_TS = [U(1500, 1, 1, 12, 30, 15), U(1582, 10, 4, 23, 59, 59), U(1582, 10, 15, 0, 0, 0),
             U(1200, 6, 15, 1, 2, 3), U(1969, 12, 31, 23, 59, 59), U(2000, 1, 1),
             U(1000, 12, 31, 0, 0, 1), U(1750, 2, 3, 4, 5, 6)]


def hybrid():
    raw = fx("cal_raw.orc")
    with open(raw, "wb") as fh:
        w = pyorc.Writer(fh, "struct<d:date,t:timestamp>", compression=K.NONE)
        for a, b in zip(HYBRID_LABELS, HYBRID_TS):
            w.write((a, b))
        w.close()
    patch_footer(raw, fx("cal_hybrid.orc"), 1, 0)  # a Java writer that says it kept the old calendar
    patch_footer(raw, fx("cal_java.orc"), None, 0)  # a Java writer from before the flag existed
    patch_footer(raw, fx("cal_proleptic.orc"), 2, 0)  # a writer that says proleptic Gregorian
    patch_footer(raw, fx("cal_cpp.orc"), None, 1)  # a C++ writer, which always wrote proleptic Gregorian


def jdn_of_julian(y, m, d):
    a = (14 - m) // 12
    yy = y + 4800 - a
    mm = m + 12 * a - 3
    return d + (153 * mm + 2) // 5 + 365 * yy + yy // 4 - 32083


def julian_label(day):
    """The (year, month, day) of the Julian calendar for an absolute proleptic Gregorian date."""
    jdn = day.toordinal() + 1721425
    c = jdn + 32082
    d = (4 * c + 3) // 1461
    e = c - 1461 * d // 4
    m = (5 * e + 2) // 153
    return d - 4800 + m // 10, m + 3 - 12 * (m // 10), e - (153 * m + 2) // 5 + 1


def label_date(day):
    """What a reader of a hybrid-calendar file shows for the stored day number of `day`: the same label, in the proleptic calendar."""
    if day >= dt.date(1582, 10, 15):
        return day
    y, m, d = julian_label(day)
    return dt.date(y, m, d)


def label_ts(t):
    return dt.datetime.combine(label_date(t.date()), t.time())  # naive, as ts_text prints it


# ------------------------------------------------------------------------------------------------------------------
# Hostile files, built by hand
# ------------------------------------------------------------------------------------------------------------------

def pb(num, wire, value):
    if wire == 0:
        return varint(num << 3) + varint(value)
    if isinstance(value, str):
        value = value.encode()
    return varint(num << 3 | 2) + varint(len(value)) + value


def packed(values):
    return b"".join(varint(v) for v in values)


def type_msg(kind, subtypes=(), names=(), max_length=None, precision=None, scale=None):
    out = pb(1, 0, kind)
    if subtypes:
        out += pb(2, 2, packed(subtypes))
    for n in names:
        out += pb(3, 2, n)
    if max_length is not None:
        out += pb(4, 0, max_length)
    if precision is not None:
        out += pb(5, 0, precision)
    if scale is not None:
        out += pb(6, 0, scale)
    return out


def rle1_literals(values):
    """Byte-run-length-v1 / int RLE v1 literal groups of signed varints (zigzag in the signed form) of at most 128 values."""
    out = b""
    for at in range(0, len(values), 128):
        chunk = values[at:at + 128]
        out += bytes([256 - len(chunk)]) + b"".join(varint((v << 1) ^ (v >> 63) if v >= 0 else ((-v) << 1) - 1) for v in chunk)
    return out


def craft(name, types, stripe_rows, streams, encodings, rows=None, footer_extra=b"", stripe_info_extra=None, ps_extra=b"",
          footer_length_delta=0, content=None):
    """An uncompressed file: one stripe holding `streams` (a list of (kind, column, bytes)), the footer, the postscript."""
    data = b"".join(s[2] for s in streams)
    stripe_footer = b"".join(pb(1, 2, pb(1, 0, k) + pb(2, 0, c) + pb(3, 0, len(d))) for k, c, d in streams)
    stripe_footer += b"".join(pb(2, 2, pb(1, 0, e[0]) + (pb(2, 0, e[1]) if len(e) > 1 else b"")) for e in encodings)
    body = b"ORC" + data + stripe_footer
    info = pb(1, 0, 3) + pb(2, 0, 0) + pb(3, 0, len(data)) + pb(4, 0, len(stripe_footer)) + pb(5, 0, stripe_rows)
    if stripe_info_extra is not None:
        info = stripe_info_extra
    footer = pb(1, 0, 3) + pb(2, 0, len(body)) + pb(3, 2, info)
    footer += b"".join(pb(4, 2, t) for t in types) + pb(6, 0, stripe_rows if rows is None else rows) + footer_extra
    ps = pb(1, 0, len(footer) + footer_length_delta) + pb(2, 0, 0) + pb(4, 0, 0) + pb(4, 0, 12) + pb(5, 0, 0) + pb(8000, 2, "ORC") + ps_extra
    blob = body + footer + ps + bytes([len(ps)])
    open(fx("crafted_%s.orc" % name), "wb").write(blob)


def crafted():
    int_type = type_msg(4)
    struct_ints = [type_msg(12, [1], ["a"]), int_type]
    ok_data = rle1_literals([1, 2, 3, 4, 5])
    # a sound file, the control of the others
    craft("ok", struct_ints, 5, [(1, 1, ok_data)], [(0,), (0,)])
    # a struct that holds itself, and two lists that hold each other
    craft("cycle_self", [type_msg(12, [0], ["a"])], 5, [], [(0,)])
    craft("cycle_two", [type_msg(12, [1], ["a"]), type_msg(10, [2]), type_msg(10, [1])], 5, [], [(0,), (0,), (0,)])
    craft("cycle_up", [type_msg(12, [1], ["a"]), type_msg(12, [0], ["b"])], 5, [], [(0,), (0,)])
    craft("child_twice", [type_msg(12, [1, 1], ["a", "b"]), int_type], 5, [], [(0,), (0,), (0,)])
    craft("child_out_of_range", [type_msg(12, [7], ["a"])], 5, [], [(0,)])
    craft("names_short", [type_msg(12, [1, 2], ["a"]), int_type, int_type], 5, [], [(0,), (0,), (0,)])
    # huge claims: rows, lengths, dictionary sizes, precision
    craft("rows_huge", struct_ints, 2**62, [(1, 1, ok_data)], [(0,), (0,)])
    craft("rows_negative_footer", struct_ints, 5, [(1, 1, ok_data)], [(0,), (0,)], rows=2**63 + 5)
    craft("rows_mismatch", struct_ints, 5, [(1, 1, ok_data)], [(0,), (0,)], rows=999)
    craft("stripe_beyond_file", struct_ints, 5, [(1, 1, ok_data)], [(0,), (0,)],
          stripe_info_extra=pb(1, 0, 3) + pb(2, 0, 0) + pb(3, 0, 2**40) + pb(4, 0, 2**40) + pb(5, 0, 5))
    craft("stripe_offset_huge", struct_ints, 5, [(1, 1, ok_data)], [(0,), (0,)],
          stripe_info_extra=pb(1, 0, 2**62) + pb(2, 0, 0) + pb(3, 0, 10) + pb(4, 0, 10) + pb(5, 0, 5))
    craft("footer_length_huge", struct_ints, 5, [(1, 1, ok_data)], [(0,), (0,)], footer_length_delta=10**9)
    craft("list_length_huge", [type_msg(12, [1], ["a"]), type_msg(10, [2]), int_type], 3,
          [(2, 1, rle1_literals([2**40, 2**40, 2**40])), (1, 2, ok_data)], [(0,), (0,), (0,)])
    craft("list_length_negative", [type_msg(12, [1], ["a"]), type_msg(10, [2]), int_type], 3,
          [(2, 1, rle1_literals([-5, 2, 3])), (1, 2, ok_data)], [(0,), (0,), (0,)])
    craft("dictionary_huge", [type_msg(12, [1], ["a"]), type_msg(7)], 3,
          [(1, 1, rle1_literals([0, 1, 2])), (2, 1, rle1_literals([1, 1, 1])), (3, 1, b"abc")], [(0,), (1, 2**31 - 1)])
    craft("dictionary_code_beyond", [type_msg(12, [1], ["a"]), type_msg(7)], 3,
          [(1, 1, rle1_literals([0, 1, 99])), (2, 1, rle1_literals([1, 1, 1])), (3, 1, b"abc")], [(0,), (1, 3)])
    craft("string_lengths_beyond_data", [type_msg(12, [1], ["a"]), type_msg(7)], 3,
          [(1, 1, rle1_literals([5, 5, 5])), (2, 1, rle1_literals([5, 5, 5])), (3, 1, b"abc")], [(0,), (0,)])
    craft("decimal_precision_huge", [type_msg(12, [1], ["a"]), type_msg(14, precision=2**31, scale=2**31)], 2,
          [(1, 1, b"\x02\x04"), (5, 1, rle1_literals([2, 2]))], [(0,), (0,)])
    craft("decimal_scale_beyond_precision", [type_msg(12, [1], ["a"]), type_msg(14, precision=5, scale=40)], 2,
          [(1, 1, b"\x02\x04"), (5, 1, rle1_literals([2, 2]))], [(0,), (0,)])
    craft("varchar_length_huge", [type_msg(12, [1], ["a"]), type_msg(16, max_length=2**31 - 1)], 2,
          [(1, 1, rle1_literals([1, 1])), (2, 1, rle1_literals([1, 1])), (3, 1, b"ab")], [(0,), (1, 2)])
    craft("kind_unknown", [type_msg(12, [1], ["a"]), type_msg(99)], 5, [], [(0,), (0,)])
    craft("union_tags_beyond", [type_msg(12, [1], ["a"]), type_msg(13, [2]), int_type], 3,
          [(1, 1, bytes([0xFD, 5, 6, 7])), (1, 2, ok_data)], [(0,), (0,), (0,)])
    craft("timestamp_nanos_huge", [type_msg(12, [1], ["a"]), type_msg(9)], 2,
          [(1, 1, rle1_literals([1, 1])), (5, 1, rle1_literals([2**62, 2**62]))], [(0,), (0,)])
    craft("encoding_kind_unknown", struct_ints, 5, [(1, 1, ok_data)], [(0,), (77,)])
    craft("stream_column_beyond", struct_ints, 5, [(1, 99, ok_data)], [(0,), (0,)])
    craft("stream_kind_unknown", struct_ints, 5, [(88, 1, ok_data)], [(0,), (0,)])
    craft("no_types", [], 5, [], [])
    craft("root_is_int", [int_type], 5, [(1, 0, ok_data)], [(0,)])
    craft("depth_bomb", [type_msg(12, [i + 1], ["a"]) for i in range(300)] + [int_type], 5, [], [(0,)] * 301)


# ------------------------------------------------------------------------------------------------------------------
# Test cases
# ------------------------------------------------------------------------------------------------------------------

HEADER = '''# Generated by evaluation/development/frames/expected_orc.py (pyarrow, pandas, pyorc). Do not edit.

import "src/lib.gu"
import "std:text"
import "std:fs"
import "std:decimal"

fn main() -> Int:
    return 0

fn cells_of(column: Column) -> List[Text]:
    var out: List[Text] = []
    var row = 0
    let kind = column_kind(column)
    while row < column_len(column):
        if (kind == "f64" or kind == "f32") and array_get(column_valid(column), row):
            if kind == "f32":
                set out = list_push(out, int_to_text(float64_bits(array_get(narrow_floats(column), row))))
            else:
                set out = list_push(out, int_to_text(float64_bits(array_get(column_floats(column), row))))
        else:
            set out = list_push(out, column_cell_text(column, row))
        set row = row + 1
    return out

# The columns as `name[kind]:cells` (a float column as the bits of each value).
fn dump(frame: Frame) -> List[Text]:
    var lines: List[Text] = []
    for column in frame_columns(frame):
        set lines = list_push(lines, column_name(column) + "[" + column_kind(column) + "]:" + text_join(cells_of(column), "|"))
    return lines

fn expect(name: Text, got: Result[Frame, StdError], want: List[Text]) -> Unit:
    match got:
        Ok(frame):
            let lines = dump(frame)
            if lines != want:
                write_text("fixtures/binary/orc/out/_diff_" + name + ".txt", "GOT\\n" + text_join(lines, "\\n") + "\\nWANT\\n" + text_join(want, "\\n") + "\\n")
            assert(lines == want)
        Err(problem):
            write_text("fixtures/binary/orc/out/_diff_" + name + ".txt", problem.code + ": " + problem.message + "\\n")
            assert(false)

# A frame of many rows: its row count, its first 30 rows and its last 30.
fn expect_big(name: Text, got: Result[Frame, StdError], rows: Int, first: List[Text], last: List[Text]) -> Unit:
    match got:
        Ok(frame):
            assert(frame_rows(frame) == rows)
            let head = dump(frame_head(frame, 30))
            let tail = dump(frame_tail(frame, 30))
            if head != first or tail != last:
                write_text("fixtures/binary/orc/out/_diff_" + name + ".txt", "HEAD\\n" + text_join(head, "\\n") + "\\nWANT\\n" + text_join(first, "\\n") + "\\nTAIL\\n" + text_join(tail, "\\n") + "\\nWANT\\n" + text_join(last, "\\n") + "\\n")
            assert(head == first)
            assert(tail == last)
        Err(problem):
            write_text("fixtures/binary/orc/out/_diff_" + name + ".txt", problem.code + ": " + problem.message + "\\n")
            assert(false)

fn expect_ok(got: Result[Frame, StdError]) -> Unit:
    match got:
        Ok(frame):
            assert(true)
        Err(problem):
            assert(false)

fn expect_code(name: Text, got: Result[Frame, StdError], code: Text) -> Unit:
    match got:
        Ok(frame):
            assert(false)
        Err(problem):
            if problem.code != code:
                write_text("fixtures/binary/orc/out/_diff_" + name + ".txt", problem.code + ": " + problem.message + "\\n")
            assert(problem.code == code)

fn rows_of(got: Result[Frame, StdError]) -> Int:
    match got:
        Ok(frame):
            return frame_rows(frame)
        Err(problem):
            return -1

fn col_sum(got: Result[Frame, StdError], name: Text) -> Int:
    match got:
        Ok(frame):
            match frame_column(frame, name):
                Ok(column):
                    if frame_rows(frame) == 0:
                        return 0
                    if column_kind(column) == "i64":
                        return array_sum(column_ints(column))
                    return array_sum(narrow_ints(column))
                Err(problem):
                    return -2
        Err(problem):
            return -1

fn id_sum(got: Result[Frame, StdError]) -> Int:
    match got:
        Ok(frame):
            match frame_column(frame, "id"):
                Ok(column):
                    if frame_rows(frame) == 0:
                        return 0
                    return array_sum(column_ints(column))
                Err(problem):
                    return -2
        Err(problem):
            return -1

fn read_with(path: Text, columns: List[Text], filters: List[List[ParquetFilter]], stripes: List[Int]) -> Result[Frame, StdError]:
    var options = orc_read_options()
    set options = orc_read_with_columns(options, columns)
    set options = orc_read_with_filters(options, filters)
    set options = orc_read_with_stripes(options, stripes)
    return frame_read_orc_options(path, options)

# Reads `path`, writes it with `options` and reads the file back: the lines of both agree.
fn same_after(name: Text, path: Text, drop: List[Text], options: OrcWriteOptions) -> Unit:
    match frame_read_orc(path):
        Ok(whole):
            var frame = whole
            if len(drop) > 0:
                set frame = unwrap(frame_drop(whole, drop))
            let before = dump(frame)
            let target = "fixtures/binary/orc/out/" + name + ".orc"
            match frame_write_orc_with(frame, target, options):
                Ok(rows):
                    assert(rows == frame_rows(frame))
                    match frame_read_orc(target):
                        Ok(back):
                            let after = dump(back)
                            if before != after:
                                write_text("fixtures/binary/orc/out/_diff_" + name + ".txt", "GOT\\n" + text_join(after, "\\n") + "\\nWANT\\n" + text_join(before, "\\n") + "\\n")
                            assert(before == after)
                        Err(problem):
                            write_text("fixtures/binary/orc/out/_diff_" + name + ".txt", problem.code + ": " + problem.message + "\\n")
                            assert(false)
                Err(problem):
                    write_text("fixtures/binary/orc/out/_diff_" + name + ".txt", problem.code + ": " + problem.message + "\\n")
                    assert(false)
        Err(problem):
            assert(false)

fn options_with(compression: Text, stride: Int, threshold: Float64, stripe_size: Int) -> OrcWriteOptions:
    var options = orc_write_options()
    set options = orc_write_with_compression(options, compression)
    set options = orc_write_with_row_index_stride(options, stride)
    set options = orc_write_with_dictionary_threshold(options, threshold)
    return orc_write_with_stripe_size(options, stripe_size)
'''


def case(name, body):
    CASES.append((name, body))


def table_of(path):
    return orc.read_table(path)


def table_case(key, path, t):
    cells = t.num_rows * max(1, t.num_columns)
    if cells <= 6000:
        case("read_" + key, 'expect(%s, frame_read_orc(%s), %s)' % (g(key), g(rel(path)), lst(lines(t))))
        return
    head = t.slice(0, 30)
    tail = t.slice(t.num_rows - 30, 30)
    case("read_" + key + "_big", 'expect_big(%s, frame_read_orc(%s), %d, %s, %s)' % (g(key), g(rel(path)), t.num_rows, lst(lines(head)), lst(lines(tail))))


def read_cases():
    names = sorted(n for n in os.listdir(FIX) if n.endswith(".orc") and not n.startswith("crafted_") and not n.startswith("cal_") and not n.startswith("wide_") and not n.startswith("seeklie_") and not n.startswith("f32_"))
    for n in names:
        key = n[:-4]
        if key in ("ts_extreme", "nocols"):
            continue
        table_case(key, n, table_of(fx(n)))
    # pyarrow refuses years before 1677 and after 2262: the expected values are the datetimes the file was written from
    cells = "|".join("NA" if r[0] is None else E.ts_text(r[0]) for r in EXTREME)
    case("read_ts_extreme_exact_years", 'expect("ts_extreme", frame_read_orc(%s), %s)' % (g(rel("ts_extreme.orc")), lst(["ts[timestamp]:" + cells])))
    case("read_nocols", 'expect("nocols", frame_read_orc(%s), [])' % g(rel("nocols.orc")))
    # the calendar flag of the writer
    day_cells = lambda f: "|".join(f(d).isoformat() for d in HYBRID_LABELS)
    raw_t = "|".join(E.ts_text(t) for t in HYBRID_TS)
    hy_t = "|".join(E.ts_text(label_ts(t)) for t in HYBRID_TS)
    for name, hybrid_file in (("cal_hybrid", True), ("cal_java", True), ("cal_proleptic", False), ("cal_cpp", False)):
        d = day_cells(label_date) if hybrid_file else day_cells(lambda x: x)
        t = hy_t if hybrid_file else raw_t
        case("read_" + name, 'expect(%s, frame_read_orc(%s), %s)' % (g(name), g(rel(name + ".orc")), lst(["d[date]:" + d, "t[timestamp]:" + t])))
    # the Apache examples
    apache(read_apache())


APACHE_SKIP = set()


def read_apache():
    out = []
    base = os.path.join(FIX, "apache")
    for root, _, files in sorted(os.walk(base)):
        for f in sorted(files):
            if f.endswith(".orc") and f not in APACHE_SKIP:
                out.append(os.path.relpath(os.path.join(root, f), FIX))
    return out


def apache(paths):
    for p in paths:
        key = "apache_" + p[len("apache/"):-4].replace("/", "_").replace(".", "_").replace("-", "_")
        path = fx(p)
        if "/corrupt/" in p or p.endswith("sample1.orc"):
            code = "E_FRAME_FORMAT" if "/corrupt/" in p else "E_FRAME_UNSUPPORTED"
            CASES.append(("read_" + key, "expect_err_any(%s)" % g(rel(p))))
            continue
        try:
            t = table_of(path)
        except Exception as e:  # pyarrow refuses it: the file only has to open
            case("read_" + key + "_opens", "expect_ok(frame_read_orc(%s))" % g(rel(p)))
            continue
        table_case(key, p, t)


def option_cases():
    t = table_of(fx("stripes.orc"))
    df = t.to_pandas()
    # columns
    pick = ["s", "id"]
    pd_cols = pd.read_orc(fx("stripes.orc"), columns=pick)
    case("columns_order", 'expect("columns_order", read_with(%s, ["s", "id"], [], []), %s)' % (g(rel("stripes.orc")), lst(lines(pa.Table.from_pandas(pd_cols, preserve_index=False)))))
    case("columns_missing", 'expect_code("columns_missing", read_with(%s, ["nope"], [], []), "E_FRAME_COLUMN")' % g(rel("stripes.orc")))
    # filters, as frame_read_parquet_filtered takes them
    filters = [
        ('[[parquet_filter_int("id", ">=", 2100)]]', df[df.id >= 2100]),
        ('[[parquet_filter_int("id", "<", 150)]]', df[df.id < 150]),
        ('[[parquet_filter_int("id", "==", 1234)]]', df[df.id == 1234]),
        ('[[parquet_filter_ints("n", "in", [3, 4])], [parquet_filter_int("id", "<", 10)]]', df[df.n.isin([3, 4]) | (df.id < 10)]),
        ('[[parquet_filter_float("x", ">", 100.0), parquet_filter_int("n", "!=", 7)]]', df[(df.x > 100.0) & df.n.notna() & (df.n != 7)]),
        ('[[parquet_filter_text("s", ">=", "k02000")]]', df[df.s >= "k02000"]),
        ('[[parquet_filter_text("s", "==", "k00011")]]', df[df.s == "k00011"]),
        ('[[parquet_filter_bool("flag", "==", true), parquet_filter_int("id", ">", 2500)]]', df[df.flag & (df.id > 2500)]),
        ('[[parquet_filter_int("part", "==", 1)]]', df[df.part == 1]),
        ('[[parquet_filter_int("id", ">", 100000)]]', df[df.id > 100000]),
        ('[[parquet_filter_ints("n", "not in", [1, 2, 3])], [parquet_filter_int("id", "==", 0)]]', df[(~df.n.isin([1, 2, 3]) & df.n.notna()) | (df.id == 0)]),
    ]
    for i, (spec, want) in enumerate(filters):
        case("filter_%02d" % i, "assert(rows_of(read_with(%s, [], %s, [])) == %d)\n    assert(id_sum(read_with(%s, [], %s, [])) == %d)" % (
            g(rel("stripes.orc")), spec, len(want), g(rel("stripes.orc")), spec, int(want.id.sum()) if len(want) else 0))
    # stripes, metadata and statistics of a file with three stripes (an example of the Apache ORC project)
    sl = "apache/TestOrcFile.testStripeLevelStats.orc"
    f = orc.ORCFile(fx(sl))
    names = [x.name for x in f.schema]
    case("metadata_rows_stripes", "assert(metadata_of(%s) == %s)" % (g(rel(sl)), g("%d|%d|%s|%s|%d" % (f.nrows, f.nstripes, f.compression.lower(), ",".join(str(f.read_stripe(i).num_rows) for i in range(f.nstripes)), f.row_index_stride))))
    for i in range(f.nstripes):
        t = pa.Table.from_batches([f.read_stripe(i)])
        head, tail = t.slice(0, 30), t.slice(t.num_rows - 30, 30)
        case("stripe_%d" % i, 'expect_big("stripe_%d", frame_read_orc_stripe(%s, %d), %d, %s, %s)' % (i, g(rel(sl)), i, t.num_rows, lst(lines(head)), lst(lines(tail))))
    case("stripe_beyond", 'expect_code("stripe_beyond", frame_read_orc_stripe(%s, %d), "E_FRAME_ARGUMENT")' % (g(rel(sl)), f.nstripes))
    whole = f.read().to_pandas()
    first_int = names[0]
    chosen = pd.concat([pa.Table.from_batches([f.read_stripe(0)]).to_pandas(), pa.Table.from_batches([f.read_stripe(2)]).to_pandas()])
    case("stripes_chosen", 'assert(col_sum(read_with(%s, [], [], [0, 2]), %s) == %d)' % (g(rel(sl)), g(first_int), int(chosen[first_int].sum())))
    # a filter that only the statistics of a stripe can answer (the first column is increasing in the example)
    big = int(whole[first_int].max()) - 1
    sel = whole[whole[first_int] > big]
    case("filter_stripe_level", "assert(rows_of(read_with(%s, [], [[parquet_filter_int(%s, \">\", %d)]], [])) == %d)" % (g(rel(sl)), g(first_int), big, len(sel)))
    stats = []
    for col in names:
        v = whole[col].dropna()
        if pd.api.types.is_numeric_dtype(whole[col]):
            stats.append("%s|%d|%s|%s" % (col, len(v), int(v.min()), int(v.max())))
        else:
            stats.append("%s|%d|%s|%s" % (col, len(v), v.min(), v.max()))
    case("statistics", "assert(stats_of(%s, [%s]) == %s)" % (g(rel(sl)), ", ".join(g(c) for c in names), lst(stats)))


def pb_fields(buf):
    out = []
    i = 0
    while i < len(buf):
        key, i = read_varint(buf, i)
        num, wire = key >> 3, key & 7
        if wire == 0:
            v, i = read_varint(buf, i)
        elif wire == 2:
            n, i = read_varint(buf, i)
            v = buf[i:i + n]
            i += n
        else:
            raise ValueError("wire %d" % wire)
        out.append((num, v))
    return out


def unchunk(buf, codec):
    out = b""
    i = 0
    while i < len(buf):
        head = buf[i] | buf[i + 1] << 8 | buf[i + 2] << 16
        n = head >> 1
        part = buf[i + 3:i + 3 + n]
        i += 3 + n
        if head & 1:
            out += part
        elif codec == "zlib":
            import zlib
            out += zlib.decompress(part, -15)
        else:
            raise ValueError(codec)
    return out


def seek_cases():
    """Files whose row groups outside a filter are damaged: a read that decodes only the groups it needs still succeeds, while
    one that reads the whole stripe fails (as pyarrow does)."""
    n, stride = 6000, 1000
    rng = random.Random(77)
    ids = pa.array(range(n), pa.int64())
    texts = pa.array(["value-%d-%s" % (i % 97, "abc" * (i % 5)) for i in range(n)])
    table = pa.table({"id": ids, "s": texts})
    name = "out/seek_zlib_intact.orc"
    write(name, "struct<id:bigint,s:string>", [(i, t) for i, t in zip(range(n), texts.to_pylist())], compression=K.ZLIB, compression_block_size=2048,
          memory_block_size=512, row_index_stride=stride, dict_key_size_threshold=0.0)
    data = bytearray(open(fx(name), "rb").read())
    ps_len = data[-1]
    ps = pb_fields(bytes(data[-1 - ps_len:-1]))
    footer_len = [v for k, v in ps if k == 1][0]
    footer = pb_fields(unchunk(bytes(data[-1 - ps_len - footer_len:-1 - ps_len]), "zlib"))
    stripe = pb_fields([v for k, v in footer if k == 3][0])
    off, idx_len, data_len, foot_len, rows = [[v for k, v in stripe if k == f][0] for f in (1, 2, 3, 4, 5)]
    sfoot = pb_fields(unchunk(bytes(data[off + idx_len + data_len:off + idx_len + data_len + foot_len]), "zlib"))
    streams = []
    pos = off
    for k, v in sfoot:
        if k == 1:
            f = dict(pb_fields(v))
            streams.append((f.get(1, 0), f.get(2, 0), f.get(3, 0), pos))
            pos += f.get(3, 0)
    # the row index of column 2 (the strings): for each group the chunk its data stream starts in
    kind6 = [x for x in streams if x[0] == 6 and x[1] == 2][0]
    index = unchunk(bytes(data[kind6[3]:kind6[3] + kind6[2]]), "zlib")
    chunk_of = []
    for k, v in pb_fields(index):
        if k == 1:
            nums = []
            for kk, vv in pb_fields(v):
                if kk == 1:
                    j = 0
                    while j < len(vv):
                        x, j = read_varint(vv, j)
                        nums.append(x)
            chunk_of.append(nums)
    data_stream = [x for x in streams if x[0] == 1 and x[1] == 2][0]
    assert len(chunk_of) == n // stride, chunk_of
    # the chunks to spoil: the one the first group's data starts in, and the one the last group's does
    for victim in (0, len(chunk_of) - 1):
        at = data_stream[3] + chunk_of[victim][0]
        head = data[at] | data[at + 1] << 8 | data[at + 2] << 16
        assert not head & 1, "stored chunk"
        for j in range(at + 3, at + 3 + (head >> 1)):
            data[j] = 0xFF
    open(fx("crafted_seek_zlib.orc"), "wb").write(bytes(data))
    try:
        orc.read_table(fx("crafted_seek_zlib.orc"))
        raise SystemExit("pyarrow reads the damaged file")
    except Exception as e:  # noqa: BLE001
        assert "SystemExit" not in type(e).__name__
    want = table.slice(2000, 1000)
    # the filter keeps group 2; a filter that keeps a group that is damaged fails
    path = rel("crafted_seek_zlib.orc")
    case("seek_skips_damaged_groups", 'expect(%s, read_with(%s, [], [[parquet_filter_int("id", ">=", 2000), parquet_filter_int("id", "<", 3000)]], []), %s)' % (
        g("seek_skips_damaged_groups"), g(path), lst(lines(want))))
    case("seek_whole_read_fails", 'expect_code("seek_whole_read_fails", frame_read_orc(%s), "E_FRAME_FORMAT")' % g(path))
    case("seek_damaged_group_wanted", 'expect_code("seek_damaged_group_wanted", read_with(%s, [], [[parquet_filter_int("id", "<", 500)]], []), "E_FRAME_FORMAT")' % g(path))
    # two runs of groups: 1 and 2, then 4
    run = table.slice(1000, 2000)
    case("seek_two_groups", 'expect(%s, read_with(%s, ["s"], [[parquet_filter_int("id", ">=", 1000), parquet_filter_int("id", "<", 3000)]], []), %s)' % (
        g("seek_two_groups"), g(path), lst(lines(run.select(["s"])))))


def index_positions(data, column):
    """The row index of `column` in an uncompressed file with one stripe: for each group, the (start, end) of its packed
    positions in the file and the positions."""
    ps_len = data[-1]
    ps = pb_fields(bytes(data[-1 - ps_len:-1]))
    footer_len = [v for k, v in ps if k == 1][0]
    assert [v for k, v in ps if k == 2] in ([], [0]), "compressed"
    footer = pb_fields(bytes(data[-1 - ps_len - footer_len:-1 - ps_len]))
    stripe = pb_fields([v for k, v in footer if k == 3][0])
    off, idx_len, data_len, foot_len = [[v for k, v in stripe if k == f][0] for f in (1, 2, 3, 4)]
    sfoot = pb_fields(bytes(data[off + idx_len + data_len:off + idx_len + data_len + foot_len]))
    pos = off
    for k, v in sfoot:
        if k == 1:
            f = dict(pb_fields(v))
            if f.get(1, 0) == 6 and f.get(2, 0) == column:
                break
            pos += f.get(3, 0)
    else:
        raise ValueError("no row index")
    end = pos + f[3]
    out = []
    i = pos
    while i < end:
        key, i = read_varint(data, i)
        n, i = read_varint(data, i)
        entry_end = i + n
        j = i
        while j < entry_end:
            key2, j = read_varint(data, j)
            m, j = read_varint(data, j)
            if key2 >> 3 == 1:
                values = []
                q = j
                while q < j + m:
                    x, q = read_varint(data, q)
                    values.append(x)
                out.append((j, j + m, values))
            j += m
        i = entry_end
    return out


def lying_index_cases():
    """Files whose row index is intact in form and false in content (positions inside their streams that fall, or that put a group
    some values away from where the values say it is): a read that trusts a row index it has not checked gives the wrong rows;
    one that checks it falls back to the whole stripe and gives the rows of a whole read."""
    n, stride = 2400, 100
    rng = random.Random(5)
    rows = [(i, rng.randrange(0, 1 << 40), i, rng.random()) for i in range(n)]
    write("out/seeklie_base.orc", "struct<id:bigint,v:bigint,w:bigint,f:double>", rows, compression=K.NONE, row_index_stride=stride)
    base = bytearray(open(fx("out/seeklie_base.orc"), "rb").read())
    table = orc.read_table(fx("out/seeklie_base.orc"))

    def encode(values):
        return b"".join(varint(v) for v in values)

    def patched(edit):
        data = bytearray(base)
        edit(data)
        return data

    def swap(column, a, b):
        def edit(data):
            entries = index_positions(bytes(data), column)
            (sa, ea, va), (sb, eb, vb) = entries[a], entries[b]
            assert len(encode(va)) == len(encode(vb)) and va != vb, (va, vb)
            data[sa:ea] = encode(vb)
            data[sb:eb] = encode(va)
        return edit

    def bump(column, group, slot, by):
        def edit(data):
            entries = index_positions(bytes(data), column)
            s0, e0, v0 = entries[group]
            v1 = list(v0)
            v1[slot] += by
            assert len(encode(v1)) == len(encode(v0))
            data[s0:e0] = encode(v1)
        return edit

    # column 2 is `v` (random: every group starts at a place of its own), column 3 is `w` (a run of +1 steps: groups share a run)
    cases = [
        ("falling", swap(2, 5, 6), 600, 700),
        ("start", bump(3, 3, 1, 1), 300, 400),
        ("start_late", bump(3, 7, 1, 2), 700, 800),
    ]
    for name, edit, lo, hi in cases:
        data = patched(edit)
        open(fx("seeklie_%s.orc" % name), "wb").write(bytes(data))
        want = table.slice(lo, hi - lo)
        case("seek_lying_index_%s" % name, 'expect(%s, read_with(%s, [], [[parquet_filter_int("id", ">=", %d), parquet_filter_int("id", "<", %d)]], []), %s)' % (
            g("lying_" + name), g(rel("seeklie_%s.orc" % name)), lo, hi, lst(lines(want))))


def struct_seek_case():
    """Rows taken from windows of row groups where a struct has null rows and a text child of 80 distinct values (once, the texts
    of rows taken with some missing came out as other entries of the dictionary)."""
    rng = random.Random(11)
    words = ["w%02d" % k + "".join(rng.choice("abcdé日😀") for _ in range(rng.randrange(1, 9))) for k in range(80)]
    rows = []
    for i in range(1000):
        c = None if rng.random() < 0.25 else (rng.randrange(1 << 20), rng.choice(words))
        rows.append((i, c, rng.choice(words)))
    write("seek_struct.orc", "struct<id:bigint,c:struct<a:bigint,b:string>,t:string>", rows, compression=K.ZLIB, row_index_stride=10, dict_key_size_threshold=1.0)
    table = orc.read_table(fx("seek_struct.orc"))
    path = g(rel("seek_struct.orc"))
    for lo, hi in ((400, 430), (0, 10), (990, 1000), (123, 124)):
        case("seek_struct_%d_%d" % (lo, hi), 'expect(%s, read_with(%s, [], [[parquet_filter_int("id", ">=", %d), parquet_filter_int("id", "<", %d)]], []), %s)' % (
            g("seek_struct_%d" % lo), path, lo, hi, lst(lines(table.slice(lo, hi - lo)))))
    two = pa.concat_tables([table.slice(50, 20), table.slice(700, 25)])
    case("seek_struct_two_windows", 'expect("seek_struct_two", read_with(%s, [], [[parquet_filter_int("id", ">=", 50), parquet_filter_int("id", "<", 70)], [parquet_filter_int("id", ">=", 700), parquet_filter_int("id", "<", 725)]], []), %s)' % (path, lst(lines(two))))


def zones_case():
    """The zones the reader treats as flat are those the tz database of this machine gives, and all of them are in the data the
    runtime carries: a database that moves a zone's first transition makes this fail when the tests are made again."""
    import orc_zones
    flat = orc_zones.flat_zones()
    case("early_timestamp_zone_list", "assert(text_join(orc_flat_zones(), \" \") == %s)\n    for zone in orc_flat_zones():\n        assert(orc_zone_known(zone))" % g(" ".join(flat)))


def float32_stats_case():
    """A `float` column written by pyorc: its statistics are those of the doubles it was given, before they were rounded to the
    32-bit floats stored, so a filter for a stored value falls outside the range if the range is taken as it is."""
    rng = random.Random(21)
    rows = [(i, rng.uniform(-1e5, 1e5)) for i in range(60)]
    write("f32_stats.orc", "struct<id:bigint,f:float>", rows, row_index_stride=5, stripe_size=1 << 20)
    table = orc.read_table(fx("f32_stats.orc"))
    stored = table.column("f").to_pylist()
    path = g(rel("f32_stats.orc"))
    for k in (0, 7, 8, 23, 41, 59):
        v = stored[k]
        want = table.filter(pc.equal(table.column("f"), pa.scalar(v, type=pa.float32())))
        case("float32_stats_equal_%d" % k, 'expect(%s, read_with(%s, [], [[parquet_filter_float("f", "==", %s)]], []), %s)' % (
            g("f32_%d" % k), path, gu_float(v), lst(lines(want))))


def wide_case():
    """A file with a great many columns: the statistics name every one of them, in time that grows with their number."""
    top, inner = 2500, 150
    fields = [("w%d" % i, pa.int64()) for i in range(top)]
    fields.append(("g", pa.struct([("c%d" % i, pa.int32()) for i in range(inner)])))
    fields.append(("l", pa.list_(pa.struct([("x", pa.int32()), ("y", pa.string())]))))
    fields.append(("m", pa.map_(pa.string(), pa.int32())))
    schema = pa.schema(fields)
    cols = [pa.array([i, None], pa.int64()) for i in range(top)]
    cols.append(pa.array([{"c%d" % i: i for i in range(inner)}, None], schema.field("g").type))
    cols.append(pa.array([[{"x": 1, "y": "a"}], []], schema.field("l").type))
    cols.append(pa.array([[("k", 1)], None], schema.field("m").type))
    orc.write_table(pa.table(cols, schema=schema), fx("wide_struct.orc"), compression="zlib")
    case("statistics_wide", "assert(wide_paths(%s, %d, %d))" % (g(rel("wide_struct.orc")), top, inner))


def write_cases():
    srcs = ["all_zlib", "all_none", "nested_zlib", "ints", "ts_utc", "ts_america_los_angeles", "stripes", "empty", "one", "allnull", "pa_negative", "ts_extreme", "random_00", "random_03", "random_05", "random_08"]
    variants = [("none", 10000, 0.8, 1 << 26), ("zlib", 100, 0.0, 1 << 26), ("snappy", 7, 1.0, 1 << 12), ("lz4", 0, 0.8, 1 << 26), ("zstd", 1000, 0.5, 1 << 11), ("lzo", 50, 0.8, 1 << 13)]
    for s in srcs:
        for i, (c, stride, thr, size) in enumerate(variants):
            if s in ("all_zlib", "nested_zlib", "stripes") or i == (srcs.index(s) % len(variants)):
                drop = '["u"]' if s.startswith("nested") else "[]"  # a union is written as text (its JSON), not as a union
                case("write_%s_%s_%d" % (s, c, stride), 'same_after("w_%s_%s_%d", %s, %s, options_with(%s, %d, %s, %d))' % (s, c, stride, g(rel(s + ".orc")), drop, g(c), stride, repr(thr), size))
    # sizes of the output: the stripes follow stripe_size, the row groups follow the stride
    case("write_many_stripes", "assert(written_stripes(%s, \"zlib\", 100, 1500) > 3)" % g(rel("stripes.orc")))
    case("write_one_stripe", "assert(written_stripes(%s, \"zlib\", 100, 67108864) == 1)" % g(rel("stripes.orc")))
    case("write_options_checked", "assert(options_checked())")
    case("write_option_limits", "assert(option_limits())")
    case("write_index_options", "assert(index_options())")
    case("write_metadata_kept", "assert(metadata_kept())")
    case("write_unsupported_kinds", "assert(unsupported_kinds())")
    case("write_bloom_columns", "assert(bloom_columns())")
    exp = bloom_expected()
    case("write_bloom_streams", "assert(bloom_streams(%s, %s, %s))" % tuple(lst_ints(exp[k]) for k in ("a", "s", "f")))
    case("write_random_frames", "random_frames()")


def lst_ints(values):
    return "[" + ", ".join(str(v) for v in values) + "]"


OPS = ["==", "!=", "<", "<=", ">", ">=", "in", "not in"]


def gu_float(v):
    text = repr(float(v))
    return text if ("." in text or "e" in text) else text + ".0"


def any_equal(col, values):
    """Whether a value of the column is one of `values`, by comparison (pyarrow's is_in compares floats by their bits)."""
    import pyarrow.compute as pc
    mask = None
    for i in range(len(values)):
        m = pc.equal(col, values[i])
        mask = m if mask is None else pc.or_kleene(mask, m)
    return mask


def filter_spec(rng, table, name):
    """One filter on a column of a table: its Guion code and the mask pyarrow's compute functions give it (a missing value is
    false), or None when the column is not one the filters take."""
    import pyarrow.compute as pc
    col = table.column(name)
    t = col.type
    valid = [v for v in col.to_pylist() if v is not None]
    if not valid:
        return None
    op = rng.choice(OPS)
    listed = op in ("in", "not in")

    def pick(n):
        return [rng.choice(valid) for _ in range(n if listed else 1)]

    if pa.types.is_boolean(t):
        value = rng.choice([True, False])
        if op in ("in", "not in"):
            op = "=="
        mask = {"==": pc.equal, "!=": pc.not_equal, "<": pc.less, "<=": pc.less_equal, ">": pc.greater, ">=": pc.greater_equal}[op](col, pa.scalar(value))
        return 'parquet_filter_bool(%s, %s, %s)' % (g(name), g(op), "true" if value else "false"), mask
    ops = {"==": pc.equal, "!=": pc.not_equal, "<": pc.less, "<=": pc.less_equal, ">": pc.greater, ">=": pc.greater_equal}

    def scalar_mask(scalar):
        return ops[op](col, scalar)

    def listed_mask(arr):
        m = any_equal(col, arr)
        if op == "not in":
            m = pc.and_(pc.invert(m), pc.is_valid(col))
        return m
    if pa.types.is_integer(t):
        values = pick(3)
        if not listed:
            values = [values[0] + rng.choice([0, 0, 1, -1])]
        if listed:
            return 'parquet_filter_ints(%s, %s, [%s])' % (g(name), g(op), ", ".join(str(v) for v in values)), listed_mask(pa.array(values, type=t))
        return 'parquet_filter_int(%s, %s, %d)' % (g(name), g(op), values[0]), scalar_mask(pa.scalar(values[0], type=pa.int64()))
    if pa.types.is_floating(t):
        values = [v for v in pick(3) if v == v]
        if not values:
            return None
        if listed:
            return 'parquet_filter_floats(%s, %s, [%s])' % (g(name), g(op), ", ".join(gu_float(v) for v in values)), listed_mask(pa.array(values, type=pa.float64() if pa.types.is_float64(t) else t))
        return 'parquet_filter_float(%s, %s, %s)' % (g(name), g(op), gu_float(values[0])), scalar_mask(pa.scalar(values[0], type=pa.float64()))
    if pa.types.is_string(t) or pa.types.is_large_string(t):
        values = pick(3)
        if not listed and rng.random() < 0.3:
            values = [values[0][:max(0, len(values[0]) - 1)]]
        if listed:
            return 'parquet_filter_texts(%s, %s, [%s])' % (g(name), g(op), ", ".join(g(v) for v in values)), listed_mask(pa.array(values, type=t))
        return 'parquet_filter_text(%s, %s, %s)' % (g(name), g(op), g(values[0])), scalar_mask(pa.scalar(values[0], type=t))
    if pa.types.is_binary(t) or pa.types.is_large_binary(t):
        values = pick(3)
        if not listed and rng.random() < 0.3:
            values = [values[0][:-1]]
        ints = lambda b: "bytes_from_ints([%s])" % ", ".join(str(x) for x in b)
        if listed:
            return 'parquet_filter_bytes_list(%s, %s, [%s])' % (g(name), g(op), ", ".join(ints(v) for v in values)), listed_mask(pa.array(values, type=t))
        return 'parquet_filter_bytes(%s, %s, %s)' % (g(name), g(op), ints(values[0])), scalar_mask(pa.scalar(values[0], type=t))
    if pa.types.is_date32(t):
        epoch = dt.date(1970, 1, 1)
        values = [(v - epoch).days for v in pick(3)]
        if not listed:
            values = [values[0] + rng.choice([0, 0, 1, -1])]
        if listed:
            return 'parquet_filter_dates(%s, %s, [%s])' % (g(name), g(op), ", ".join(str(v) for v in values)), listed_mask(pa.array(values, type=pa.date32()))
        return 'parquet_filter_date(%s, %s, %d)' % (g(name), g(op), values[0]), scalar_mask(pa.scalar(values[0], type=pa.date32()))
    if pa.types.is_decimal(t):
        values = pick(3)
        if not listed and rng.random() < 0.5:
            values = [values[0] + decimal.Decimal(rng.choice([0, 1, -1, 5])).scaleb(-t.scale - rng.choice([0, 1]))]
        def code(v):
            sign, digits, exp = v.as_tuple()
            return "Decimal(%d, %d)" % ((-1 if sign else 1) * int("".join(map(str, digits)) or "0"), exp)
        arr_type = pa.decimal128(38, max(t.scale, max(-v.as_tuple().exponent for v in values), 0))
        if listed:
            return 'parquet_filter_decimals(%s, %s, [%s])' % (g(name), g(op), ", ".join(code(v) for v in values)), listed_mask(pa.array(values, type=pa.decimal128(t.precision, t.scale)) if all(-v.as_tuple().exponent <= t.scale for v in values) else pa.array(values, type=arr_type))
        return 'parquet_filter_decimal(%s, %s, %s)' % (g(name), g(op), code(values[0])), scalar_mask(pa.scalar(values[0], type=arr_type))
    if pa.types.is_timestamp(t):
        values = [int(pa.scalar(v, type=t).value) for v in pick(3)]
        # micros of the filter, compared exactly against the nanoseconds of the column
        per = {"s": 10**6, "ms": 10**3, "us": 1, "ns": None}[t.unit]
        if per is None:
            micros = [v // 1000 + rng.choice([0, 0, 1, -1]) for v in values]
        else:
            micros = [v * per + rng.choice([0, 0, 1, -1]) for v in values]
        as_ns = lambda m: m * 1000
        ints_col = col.cast(pa.int64()) if per is None else pc.multiply(col.cast(pa.int64()), pa.scalar({"s": 10**9, "ms": 10**6, "us": 10**3}[t.unit], pa.int64()))
        if listed:
            m = any_equal(ints_col, pa.array([as_ns(x) for x in micros], type=pa.int64()))
            if op == "not in":
                m = pc.and_(pc.invert(m), pc.is_valid(col))
            return 'parquet_filter_ints(%s, %s, [%s])' % (g(name), g(op), ", ".join(str(x) for x in micros)), m
        mask = ops[op](ints_col, pa.scalar(as_ns(micros[0]), pa.int64()))
        return 'parquet_filter_timestamp(%s, %s, %d)' % (g(name), g(op), micros[0]), mask
    return None


def filter_random_cases():
    """Random filters over every kind of column, as pyarrow's compute functions answer them: the rows a filtered read gives are
    those rows of the whole read."""
    import pyarrow.compute as pc
    files = [f for f in sorted(os.listdir(FIX)) if f.endswith(".orc") and not f.startswith(("crafted_", "cal_", "tsold_", "ts_", "wide_", "seeklie_", "f32_"))]
    out_dir = os.path.join(FIX, "out")
    files += ["out/" + f for f in sorted(os.listdir(out_dir)) if f.startswith("random_") and f.endswith(".orc")] if os.path.isdir(out_dir) else []
    # the examples of the Apache ORC project that pyarrow reads (the large ones are left to the whole-file tests)
    files += ["apache/" + f for f in sorted(os.listdir(os.path.join(FIX, "apache"))) if f.endswith(".orc")]
    for f in files:
        try:
            table = orc.read_table(fx(f))
        except Exception:
            continue
        if table.num_rows == 0 or (f.startswith("apache/") and table.num_rows > 12000):
            continue
        rng = random.Random(f)
        key = f[:-4].replace("/", "_").replace(".", "_")
        calls = []
        names = [n for n in table.column_names]
        for k in range(14):
            groups = []
            keep = pa.array([False] * table.num_rows)
            for _ in range(rng.choice([1, 1, 2])):
                specs = []
                mask = pa.array([True] * table.num_rows)
                for _ in range(rng.choice([1, 1, 2])):
                    for _try in range(6):
                        name = rng.choice(names)
                        try:
                            spec = filter_spec(rng, table, name)
                        except pa.ArrowInvalid:  # an expected value pyarrow cannot work out (a decimal of 38 digits compared with a scalar)
                            spec = None
                        if spec is not None and spec[1] is not None:
                            specs.append(spec[0])
                            mask = pc.and_(mask, pc.fill_null(spec[1], False))
                            break
                if specs:
                    groups.append("[" + ", ".join(specs) + "]")
                    keep = pc.or_(keep, mask)
            if not groups:
                continue
            rows = [i for i, v in enumerate(keep.to_pylist()) if v]
            if len(rows) <= 60:
                calls.append('filtered_agrees(%s, %s, [%s], %s)' % (g(key + "_%d" % k), g(rel(f)), ", ".join(groups), lst_ints(rows)))
            else:  # the rows as runs (first, one past the last), which a long list written out would make slow to read
                runs = []
                for r in rows:
                    if runs and runs[-1][1] == r:
                        runs[-1][1] = r + 1
                    else:
                        runs.append([r, r + 1])
                calls.append('filtered_agrees(%s, %s, [%s], run_rows(%s))' % (g(key + "_%d" % k), g(rel(f)), ", ".join(groups), lst_ints([x for run in runs for x in run])))
        if calls:
            case("filters_random_" + key, "\n    ".join(calls))


def beyond_cases():
    """Filter values outside 64 bits: above (or below) every row, so `!=` is every present row and `==` none. Counted from the
    data here; pyarrow has no 64-bit-wide scalar to compare with."""
    df = orc.read_table(fx("all_zlib.orc")).to_pandas()
    ints = df.i.dropna().astype("int64")
    n_i = len(ints)
    n_ts = int(df.ts.notna().sum())
    huge = 1 << 64
    big_ts = 1 << 70
    path = g(rel("all_zlib.orc"))
    checks = []
    first = int(ints.iloc[0])
    for op, value, want in [("!=", huge, n_i), ("==", huge, 0), ("<", huge, n_i), ("<=", huge, n_i), (">", huge, 0), (">=", huge, 0),
                            ("!=", -huge, n_i), ("==", -huge, 0), ("<", -huge, 0), ("<=", -huge, 0), (">", -huge, n_i), (">=", -huge, n_i),
                            ("!=", 1 << 63, n_i), ("==", 1 << 63, 0), (">", (1 << 63) - 1, 0), (">", -(1 << 63) - 1, n_i)]:
        checks.append('assert(rows_of(read_with(%s, [], [[parquet_filter_int("i", %s, %d)]], [])) == %d)' % (path, g(op), value, want))
    checks.append('assert(rows_of(read_with(%s, [], [[parquet_filter_ints("i", "in", [%d, %d])]], [])) == %d)' % (path, huge, first, int((ints == first).sum())))
    checks.append('assert(rows_of(read_with(%s, [], [[parquet_filter_ints("i", "not in", [%d])]], [])) == %d)' % (path, huge, n_i))
    for op, value, want in [(">", big_ts, 0), ("<", big_ts, n_ts), ("!=", big_ts, n_ts), ("==", big_ts, 0), (">=", -big_ts, n_ts), ("<=", -big_ts, 0)]:
        checks.append('assert(rows_of(read_with(%s, [], [[parquet_filter_timestamp("ts", %s, %d)]], [])) == %d)' % (path, g(op), value, want))
    case("filter_beyond_64_bits", "\n    ".join(checks))


def parquet_filter_tests():
    """The same filters on a Parquet file written by pyarrow: tests_parquet_filters.gu."""
    import pyarrow.compute as pc
    import pyarrow.parquet as pq
    r = random.Random(3)
    n = 360
    table = pa.table({
        "i": pa.array([r.randint(-50, 50) if r.random() > .1 else None for _ in range(n)], pa.int64()),
        "k": pa.array([r.randint(-2**31, 2**31 - 1) if r.random() > .1 else None for _ in range(n)], pa.int32()),
        "x": pa.array([r.uniform(-100, 100) if r.random() > .1 else None for _ in range(n)], pa.float64()),
        "f": pa.array([r.random() < .5 if r.random() > .1 else None for _ in range(n)], pa.bool_()),
        "d": pa.array([dt.date(2000, 1, 1) + dt.timedelta(days=r.randint(0, 3000)) if r.random() > .1 else None for _ in range(n)]),
        "b": pa.array([bytes(r.randint(0, 255) for _ in range(r.randint(0, 4))) if r.random() > .1 else None for _ in range(n)], pa.binary()),
        "t": pa.array([dt.datetime(2000, 1, 1) + dt.timedelta(seconds=r.randint(0, 10**8), microseconds=r.randint(0, 999999)) if r.random() > .1 else None for _ in range(n)], pa.timestamp("us")),
        "s": pa.array([r.choice(["a", "bb", "ccc", "日本", ""]) if r.random() > .1 else None for _ in range(n)]),
    })
    name = "pq_filters.parquet"
    pq.write_table(table, fx(name), row_group_size=45)
    out = ['# Generated by evaluation/development/frames/expected_orc.py (pyarrow). Do not edit.\n\nimport "src/lib.gu"\nimport "std:text"\nimport "std:fs"\n\nfn main() -> Int:\n    return 0\n',
           HEADER_PARQUET]
    rng = random.Random("pq")
    calls = []
    for k in range(40):
        groups = []
        keep = pa.array([False] * n)
        for _ in range(rng.choice([1, 1, 2])):
            specs = []
            mask = pa.array([True] * n)
            for _ in range(rng.choice([1, 1, 2])):
                for _try in range(6):
                    spec = filter_spec(rng, table, rng.choice(table.column_names))
                    if spec is not None and spec[1] is not None:
                        specs.append(spec[0])
                        mask = pc.and_(mask, pc.fill_null(spec[1], False))
                        break
            if specs:
                groups.append("[" + ", ".join(specs) + "]")
                keep = pc.or_(keep, mask)
        if groups:
            rows = [i for i, v in enumerate(keep.to_pylist()) if v]
            calls.append("filtered_agrees(%s, [%s], %s)" % (g("pq_%d" % k), ", ".join(groups), lst_ints(rows)))
    out.append("\nfn test_random_filters() -> Unit:\n    %s\n" % "\n    ".join(calls))
    ints = table.column("i").to_pandas().dropna()
    huge = 1 << 64
    path = g(rel(name))
    checks = []
    for op, value, want in [("!=", huge, len(ints)), ("==", huge, 0), ("<", huge, len(ints)), (">", huge, 0), ("!=", -huge, len(ints)), (">", -huge, len(ints)), ("<", -huge, 0)]:
        checks.append('assert(rows_of(unwrap(frame_read_parquet_filtered(%s, [[parquet_filter_int("i", %s, %d)]]))) == %d)' % (path, g(op), value, want))
    tn = int(table.column("t").to_pandas().notna().sum())
    for op, value, want in [(">", 1 << 70, 0), ("<", 1 << 70, tn), ("!=", 1 << 70, tn), ("<=", -(1 << 70), 0)]:
        checks.append('assert(rows_of(unwrap(frame_read_parquet_filtered(%s, [[parquet_filter_timestamp("t", %s, %d)]]))) == %d)' % (path, g(op), value, want))
    out.append("\nfn test_filters_beyond_64_bits() -> Unit:\n    %s\n" % "\n    ".join(checks))
    open(os.path.join(PKG, "tests_parquet_filters.gu"), "w").write("".join(out))


HEADER_PARQUET = r'''
fn rows_of(got: Frame) -> Int:
    return frame_rows(got)

fn cells_of(column: Column) -> List[Text]:
    var out: List[Text] = []
    var row = 0
    let kind = column_kind(column)
    while row < column_len(column):
        if kind == "f64" and array_get(column_valid(column), row):
            set out = list_push(out, int_to_text(float64_bits(array_get(column_floats(column), row))))
        else:
            set out = list_push(out, column_cell_text(column, row))
        set row = row + 1
    return out

fn dump(frame: Frame) -> List[Text]:
    var lines: List[Text] = []
    for column in frame_columns(frame):
        set lines = list_push(lines, column_name(column) + "[" + column_kind(column) + "]:" + text_join(cells_of(column), "|"))
    return lines

fn filtered_agrees(name: Text, filters: List[List[ParquetFilter]], rows: List[Int]) -> Unit:
    let path = "fixtures/binary/orc/pq_filters.parquet"
    let whole = unwrap(frame_read_parquet(path))
    let want = dump(frame_take(whole, array_i64(rows)))
    match frame_read_parquet_filtered(path, filters):
        Ok(got):
            let have = dump(got)
            if have != want:
                write_text("fixtures/binary/orc/out/_diff_pqfilter_" + name + ".txt", "GOT\\n" + text_join(have, "\\n") + "\\nWANT\\n" + text_join(want, "\\n") + "\\n")
            assert(have == want)
        Err(problem):
            write_text("fixtures/binary/orc/out/_diff_pqfilter_" + name + ".txt", problem.code + ": " + problem.message + "\\n")
            assert(false)
'''


def bloom_expected():
    """The BloomFilterIndex bytes ORC's Java writer (64-bit Murmur3 and the integer mix of the format) keeps for three small
    columns in one row group of 4 rows at a false positive probability of 0.05, worked out here with no Guion code."""
    import math
    import struct
    sys.path.insert(0, HERE)
    import verify_orc_bloom as B
    n, fpp = 4, 0.05
    bits = int(-n * math.log(fpp) / (math.log(2) * math.log(2)))
    bits += 64 - bits % 64
    k = max(1, int(math.floor(bits / n * math.log(2) + 0.5)))

    def stream(hashes):
        bitset = bytearray(bits // 8)
        for h in hashes:
            h1 = B.i32(h)
            h2 = B.i32(h >> 32)
            for i in range(1, k + 1):
                c = B.i32(h1 + i * h2)
                if c < 0:
                    c = ~c
                pos = c % bits
                bitset[pos >> 3] |= 1 << (pos & 7)
        inner = bytes([0x08, k]) + bytes([0x1a]) + varint(len(bitset)) + bytes(bitset)
        return bytes([0x0a]) + varint(len(inner)) + inner

    def varint(v):
        out = bytearray()
        while v >= 0x80:
            out.append(v & 0x7f | 0x80)
            v >>= 7
        out.append(v)
        return bytes(out)

    return {
        "a": list(stream([B.longhash(v) for v in (1, 2, 3)])),
        "s": list(stream([B.murmur(v.encode()) for v in ("x", "yy", "zzz")])),
        "f": list(stream([B.longhash(struct.unpack("<q", struct.pack("<d", v))[0]) for v in (0.5, 1.5, -2.25)])),
    }


EXTRA = r'''
# The rows of a list of runs (the first row and one past the last, in turn).
fn run_rows(runs: List[Int]) -> List[Int]:
    var out: List[Int] = []
    var at = 0
    while at + 1 < len(runs):
        var row = runs[at]
        while row < runs[at + 1]:
            set out = list_push(out, row)
            set row = row + 1
        set at = at + 2
    return out

fn filtered_agrees(name: Text, path: Text, filters: List[List[ParquetFilter]], rows: List[Int]) -> Unit:
    match frame_read_orc(path):
        Ok(whole):
            let want = dump(frame_take(whole, array_i64(rows)))
            match read_with(path, [], filters, []):
                Ok(got):
                    let have = dump(got)
                    if have != want:
                        write_text("fixtures/binary/orc/out/_diff_filter_" + name + ".txt", "GOT\n" + text_join(have, "\n") + "\nWANT\n" + text_join(want, "\n") + "\n")
                    assert(have == want)
                Err(problem):
                    write_text("fixtures/binary/orc/out/_diff_filter_" + name + ".txt", problem.code + ": " + problem.message + "\n")
                    assert(false)
        Err(problem):
            assert(false)

fn bloom_streams(a: List[Int], s: List[Int], f: List[Int]) -> Bool:
    let frame = unwrap(frame_new([column_i64("a", [1, 2, 3]), column_text("s", ["x", "yy", "zzz"]), column_f64("f", [0.5, 1.5, -2.25])]))
    let options = orc_write_with_bloom_filters(orc_write_with_row_index_stride(orc_write_with_compression(orc_write_options(), "none"), 4), ["a", "s", "f"], 0.05)
    let data = unwrap(frame_write_orc_bytes(frame, options))
    var broken = a
    set broken = list_set(broken, len(broken) - 1, broken[len(broken) - 1] + 1)
    return bytes_find(data, bytes_from_ints(a), 0) >= 0 and bytes_find(data, bytes_from_ints(s), 0) >= 0 and bytes_find(data, bytes_from_ints(f), 0) >= 0 and bytes_find(data, bytes_from_ints(broken), 0) < 0

fn expect_err_any(path: Text) -> Unit:
    match frame_read_orc(path):
        Ok(frame):
            assert(false)
        Err(problem):
            assert(len(problem.message) > 0)

fn metadata_of(path: Text) -> Text:
    match orc_metadata(path):
        Ok(m):
            var sizes: List[Text] = []
            for n in m.stripe_rows:
                set sizes = list_push(sizes, int_to_text(n))
            return int_to_text(m.rows) + "|" + int_to_text(m.stripes) + "|" + m.compression + "|" + text_join(sizes, ",") + "|" + int_to_text(m.row_index_stride)
        Err(problem):
            return problem.message

fn stats_of(path: Text, columns: List[Text]) -> List[Text]:
    var out: List[Text] = []
    match orc_statistics(path):
        Ok(frame):
            let names = column_cells(frame, "column")
            let values = column_cells(frame, "values")
            let lows = column_cells(frame, "minimum")
            let highs = column_cells(frame, "maximum")
            for name in columns:
                var at = 0
                while at < len(names):
                    if names[at] == name:
                        set out = list_push(out, name + "|" + values[at] + "|" + lows[at] + "|" + highs[at])
                    set at = at + 1
        Err(problem):
            set out = [problem.message]
    return out

fn column_cells(frame: Frame, name: Text) -> List[Text]:
    var out: List[Text] = []
    match frame_column(frame, name):
        Ok(column):
            var row = 0
            while row < column_len(column):
                set out = list_push(out, column_cell_text(column, row))
                set row = row + 1
        Err(problem):
            assert(false)
    return out

fn written_stripes(path: Text, compression: Text, stride: Int, size: Int) -> Int:
    match frame_read_orc(path):
        Ok(frame):
            match frame_write_orc_bytes(frame, options_with(compression, stride, 0.8, size)):
                Ok(data):
                    match orc_metadata_bytes(data):
                        Ok(m):
                            return m.stripes
                        Err(problem):
                            return -1
                Err(problem):
                    return -2
        Err(problem):
            return -3

fn small_frame() -> Frame:
    return unwrap(frame_new([column_i64("a", [1, 2, 3]), column_text("b", ["x", "y", "z"])]))

fn options_checked() -> Bool:
    let frame = small_frame()
    let bad_codec = frame_write_orc_bytes(frame, orc_write_with_compression(orc_write_options(), "gzip"))
    let bad_stride = frame_write_orc_bytes(frame, orc_write_with_row_index_stride(orc_write_options(), -1))
    let bad_block = frame_write_orc_bytes(frame, orc_write_with_block_size(orc_write_options(), 0))
    let bad_stripe = frame_write_orc_bytes(frame, orc_write_with_stripe_size(orc_write_options(), 0))
    let bad_threshold = frame_write_orc_bytes(frame, orc_write_with_dictionary_threshold(orc_write_options(), 2.0))
    let bad_bloom = frame_write_orc_bytes(frame, orc_write_with_bloom_filters(orc_write_options(), ["nope"], 0.05))
    let bad_fpp = frame_write_orc_bytes(frame, orc_write_with_bloom_filters(orc_write_options(), ["a"], 1.5))
    return (not is_ok(bad_codec)) and (not is_ok(bad_stride)) and (not is_ok(bad_block)) and (not is_ok(bad_stripe)) and (not is_ok(bad_threshold)) and (not is_ok(bad_bloom)) and (not is_ok(bad_fpp))

fn message_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return "ok"
        Err(problem):
            return problem.code + ": " + problem.message

# the limits of the options say what they are
fn option_limits() -> Bool:
    let frame = small_frame()
    let big = message_of(frame_write_orc_bytes(frame, orc_write_with_block_size(orc_write_options(), 8388608)))
    let top = frame_write_orc_bytes(frame, orc_write_with_block_size(orc_write_with_compression(orc_write_options(), "zlib"), 8388607))
    let low = message_of(frame_write_orc_bytes(frame, orc_write_with_level(orc_write_with_compression(orc_write_options(), "zlib"), -2)))
    let wide = message_of(frame_write_orc_bytes(frame, orc_write_with_bloom_filters(orc_write_options(), ["a"], 0.0000000001)))
    let thin = message_of(frame_write_orc_bytes(frame, orc_write_with_bloom_filters(orc_write_options(), ["a"], 1e-300)))
    if not is_ok(top):
        return false
    let back = unwrap(frame_read_orc_bytes(unwrap(top)))
    return text_starts_with(big, "E_FRAME_VALUE") and text_contains(big, "8388607") and text_starts_with(low, "E_FRAME_VALUE") and text_contains(low, "-1") and text_contains(thin, "hash functions") and not text_contains(thin, "multiple of 64 bits") and frame_rows(back) == 3 and wide == "ok"

# the column names of a file with a thousand columns: all of them, each once and as its parents' names make it
fn wide_paths(path: Text, top: Int, inner: Int) -> Bool:
    match orc_statistics(path):
        Ok(frame):
            let names = column_cells(frame, "column")
            var seen: Map[Text, Int] = {}
            var distinct = 0
            for name in names:
                if not map_has(seen, name):
                    set distinct = distinct + 1
                set seen = map_set(seen, name, 1)
            var ok = map_has(seen, "w0") and map_has(seen, "w" + int_to_text(top - 1)) and map_has(seen, "g") and map_has(seen, "g.c" + int_to_text(inner - 1)) and map_has(seen, "l") and map_has(seen, "l.item") and map_has(seen, "l.item.x") and map_has(seen, "l.item.y") and map_has(seen, "m") and map_has(seen, "m.key") and map_has(seen, "m.value")
            return ok and len(names) == top + inner + 9 and distinct == len(names)
        Err(problem):
            return false

fn index_options() -> Bool:
    let frame = unwrap(frame_set_index(small_frame(), ["b"]))
    let auto = unwrap(orc_metadata_bytes(unwrap(frame_write_orc_bytes(frame, orc_write_options()))))
    let off = unwrap(orc_metadata_bytes(unwrap(frame_write_orc_bytes(frame, orc_write_with_index(orc_write_options(), "false")))))
    let plain = unwrap(orc_metadata_bytes(unwrap(frame_write_orc_bytes(small_frame(), orc_write_with_index(orc_write_options(), "true")))))
    return len(auto.columns) == 2 and len(off.columns) == 1 and len(plain.columns) == 3

fn metadata_kept() -> Bool:
    var user: Map[Text, Text] = {}
    set user = map_set(user, "author", "frames")
    let data = unwrap(frame_write_orc_bytes(small_frame(), orc_write_with_metadata(orc_write_options(), user)))
    let m = unwrap(orc_metadata_bytes(data))
    return text_join(m.user_keys, ",") == "author" and m.writer_version >= 0

fn unsupported_kinds() -> Bool:
    let times = frame_write_orc_bytes(unwrap(frame_new([unwrap(column_cast(column_i64("t", [1, 2]), "duration"))])), orc_write_options())
    return (not is_ok(times))

fn bloom_columns() -> Bool:
    let frame = unwrap(frame_read_orc("fixtures/binary/orc/all_zlib.orc"))
    let options = orc_write_with_bloom_filters(orc_write_with_row_index_stride(orc_write_with_compression(orc_write_options(), "none"), 40), ["i", "str", "l", "d", "dt", "ts", "bin", "t"], 0.05)
    let rows = unwrap(frame_write_orc_with(frame, "fixtures/binary/orc/out/bloom_all.orc", options))
    let data = unwrap(frame_write_orc_bytes(frame, options))
    let back = unwrap(frame_read_orc_bytes(data))
    return dump(back) == dump(frame)

fn next_random(state: Int) -> Int:
    return (state * 6364136223846793005 + 1442695040888963407) % 9223372036854775807

fn random_frames() -> Unit:
    var state = 42
    var round = 0
    while round < 6:
        var n = 1
        set state = next_random(state)
        set n = state % 300 + 1
        var ints: List[Int] = []
        var texts: List[Text] = []
        var floats: List[Float64] = []
        var flags: List[Bool] = []
        var row = 0
        while row < n:
            set state = next_random(state)
            set ints = list_push(ints, (state // 7) % 2001 - 1000)
            set texts = list_push(texts, "t" + int_to_text((state // 13) % 40))
            set floats = list_push(floats, int_to_float((state // 17) % 100000) / 8.0)
            set flags = list_push(flags, (state // 3) % 2 == 0)
            set row = row + 1
        let frame = unwrap(frame_new([column_i64("i", ints), column_text("t", texts), column_f64("f", floats), column_bool("b", flags)]))
        let target = "fixtures/binary/orc/out/random_" + int_to_text(round) + ".orc"
        let compressions = ["none", "zlib", "snappy", "lz4", "zstd", "lzo"]
        let options = options_with(compressions[round], 1 + (state // 5) % 50, 0.8, 2048)
        let rows = unwrap(frame_write_orc_with(frame, target, options))
        assert(rows == n)
        let back = unwrap(frame_read_orc(target))
        assert(dump(back) == dump(frame))
        write_text("fixtures/binary/orc/out/random_" + int_to_text(round) + ".lines", text_join(dump(frame), "\n") + "\n")
        set round = round + 1
'''


def damaged_files():
    pick = ["all_zlib", "all_none", "all_snappy", "all_zstd", "all_lz4", "nested_none", "nested_zstd", "ints", "ts_america_los_angeles",
            "stripes", "allnull", "one", "pa_negative", "cal_hybrid", "random_02", "random_07", "random_10"]
    out = [rel(p + ".orc") for p in pick]
    out += [rel("apache/TestOrcFile.test1.orc"), rel("apache/decimal.orc"), rel("apache/TestVectorOrcFile.testLzo.orc"),
            rel("apache/orc_split_elim_cpp.orc"), rel("apache/TestOrcFile.testUnionAndTimestamp.orc"), rel("apache/decimal64_v2.orc"),
            rel("apache/complextypes_iceberg.orc")]
    return out


DAMAGED_HEADER = '''# Generated by evaluation/development/frames/expected_orc.py. Do not edit.
#
# Damaged ORC files: each is read, and the read must come back (an Ok or an Err) without a fault, without a run that
# claims memory the file cannot back and without a loop that does not end.

import "src/lib.gu"
import "std:text"
import "std:fs"
import "std:decimal"
import "std:compress"

fn main() -> Int:
    return 0

fn settles(data: Bytes) -> Bool:
    match frame_read_orc_bytes(data):
        Ok(frame):
            return frame_rows(frame) >= 0
        Err(problem):
            return len(problem.code) > 0

# Every way in to a file: a read, a read with filters of every kind, the stripes, the metadata and the statistics.
fn settles_all(data: Bytes) -> Bool:
    var ok = settles(data) and settles_filtered(data) and settles_metadata(data)
    var sets: List[List[ParquetFilter]] = []
    set sets = list_push(sets, [parquet_filter_int("i", ">", 3)])
    set sets = list_push(sets, [parquet_filter_text("str", "==", "alpha")])
    set sets = list_push(sets, [parquet_filter_float("d", "<", 0.5)])
    set sets = list_push(sets, [parquet_filter_date("dt", ">", 100)])
    set sets = list_push(sets, [parquet_filter_decimal("dec1", ">=", Decimal(5, 0))])
    set sets = list_push(sets, [parquet_filter_bool("b", "==", true), parquet_filter_timestamp("ts", ">", 0)])
    for filters in sets:
        match frame_read_orc_bytes_with(data, orc_read_with_filters(orc_read_options(), [filters])):
            Ok(frame):
                set ok = ok and frame_rows(frame) >= 0
            Err(problem):
                set ok = ok and len(problem.code) > 0
    match orc_statistics_bytes(data):
        Ok(frame):
            set ok = ok and frame_rows(frame) >= 0
        Err(problem):
            set ok = ok and len(problem.code) > 0
    match frame_read_orc_bytes_with(data, orc_read_with_stripes(orc_read_options(), [0])):
        Ok(frame):
            set ok = ok and frame_rows(frame) >= 0
        Err(problem):
            set ok = ok and len(problem.code) > 0
    return ok

fn settles_filtered(data: Bytes) -> Bool:
    var options = orc_read_options()
    set options = orc_read_with_filters(options, [[parquet_filter_int("id", ">", 3)]])
    match frame_read_orc_bytes_with(data, options):
        Ok(frame):
            return frame_rows(frame) >= 0
        Err(problem):
            return len(problem.code) > 0

fn settles_metadata(data: Bytes) -> Bool:
    match orc_metadata_bytes(data):
        Ok(m):
            return m.rows >= 0 or m.rows < 0
        Err(problem):
            return len(problem.code) > 0

fn load(path: Text) -> Bytes:
    return unwrap(read_bytes(path))

# Every file cut to each of `cuts` lengths (the shortest few, the longest few and evenly between).
fn truncations(path: Text, cuts: Int) -> Bool:
    let data = load(path)
    let size = len(data)
    var step = size // cuts
    if step < 1:
        set step = 1
    var length = 0
    var ok = true
    while length < size:
        if not settles(bytes_slice(data, 0, length)):
            set ok = false
        if length < 64 or length > size - 64:
            set length = length + 1
        else:
            set length = length + step
    return ok

fn next_state(state: Int) -> Int:
    return (state * 6364136223846793005 + 1442695040888963407) % 9223372036854775807

# `count` copies of the file, each with one byte replaced (the seed fixes which byte and with what), and `count` with a run of bytes
# set to 0xFF or 0x00.
fn flips(path: Text, seed: Int, count: Int) -> Bool:
    let data = load(path)
    let size = len(data)
    var state = seed
    var made = 0
    var ok = true
    while made < count:
        set state = next_state(state)
        let at = (state // 11) % size
        set state = next_state(state)
        let value = (state // 11) % 256
        var span = 1
        if made % 4 == 3:
            set span = 1 + (state // 7) % 8
        var end = at + span
        if end > size:
            set end = size
        var fill: List[Int] = []
        var k = at
        while k < end:
            set fill = list_push(fill, value)
            set k = k + 1
        let mutated = bytes_join([bytes_slice(data, 0, at), bytes_from_ints(fill), bytes_slice(data, end, size)])
        if not settles(mutated):
            set ok = false
        if made % 5 == 0 and not settles_filtered(mutated):
            set ok = false
        if made % 5 == 1 and not settles_metadata(mutated):
            set ok = false
        set made = made + 1
    return ok

# The last bytes (postscript, footer) are where the claims are: every byte of the last `tail` bytes takes each of a few values.
fn tail_flips(path: Text, tail: Int) -> Bool:
    let data = load(path)
    let size = len(data)
    var ok = true
    var at = size - tail
    if at < 0:
        set at = 0
    while at < size:
        for value in [0, 1, 127, 128, 255]:
            let mutated = bytes_join([bytes_slice(data, 0, at), bytes_from_ints([value]), bytes_slice(data, at + 1, size)])
            if not settles(mutated):
                set ok = false
        set at = at + 1
    return ok
'''


def crafted_counts():
    """Named files of the numbers at 2^63 and beyond that a reader once took for a count it could use."""
    import orc_fields
    data = open(fx("tiny_all.orc"), "rb").read()
    wanted = {"sf.2.2.0": "dictionary_size_2_63", "sf.2.2.1": "dictionary_size_2_64", "footer.7.1.1": "statistics_count_2_64",
              "footer.7.1.0": "statistics_count_2_63", "footer.3.5.0": "stripe_rows_2_63", "footer.8.1": "stride_2_64",
              "ps.1.1": "footer_length_2_64", "footer.3.2.1": "index_length_2_64", "footer.3.4.0": "stripe_footer_length_2_63", "sf.1.3.1": "stream_length_2_64"}
    found = set()
    for label, mutated in orc_fields.mutants(data, [2**63, 2**64 - 1]):
        if label in wanted and label not in found:
            found.add(label)
            open(fx("crafted_" + wanted[label] + ".orc"), "wb").write(mutated)
    assert found == set(wanted), set(wanted) - found


def bomb_case():
    """A footer of 100 MiB of zeros in 100 KB of zlib: more than the 64 MiB and the 64 to 1 its size allows, so it is refused
    where it is cut, not after it is all made (and the postscript says a block of 1 GiB, which would have let it through)."""
    import zlib
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    body = packer.compress(b"\0" * (100 << 20)) + packer.flush()
    chunk = bytes([(len(body) << 1) & 255, (len(body) << 1) >> 8 & 255, (len(body) << 1) >> 16 & 255]) + body
    ps = pb(1, 0, len(chunk)) + pb(2, 0, 1) + pb(3, 0, 1 << 30) + pb(8000, 2, "ORC")
    open(fx("crafted_footer_bomb.orc"), "wb").write(b"ORC" + chunk + ps + bytes([len(ps)]))
    case("footer_bomb_refused_at_its_ceiling", 'match frame_read_orc(%s):\n        Ok(frame):\n            assert(false)\n        Err(problem):\n            assert(problem.code == "E_FRAME_FORMAT")\n            assert(text_contains(problem.message, "ceiling"))' % g(rel("crafted_footer_bomb.orc")))


def counts_everywhere():
    """Every kind of number the structure of a file holds (counts, lengths, sizes, positions, versions) set to 2^63 and to
    2^64-1, in two small uncompressed files: the postscript, the footer with its stripes, types and statistics, the metadata, the
    stripe footers (streams and encodings, with the dictionary sizes) and the row indexes. Gives the bundle of the files (deflated)
    and the offsets of each."""
    import zlib
    import orc_fields
    values = [2**63, 2**64 - 1]
    pieces = []
    spans = []
    at = 0
    for name in ("tiny_all.orc", "tiny_nested.orc"):
        data = open(fx(name), "rb").read()
        for label, mutated in orc_fields.mutants(data, values):
            pieces.append(mutated)
            spans.append((at, len(mutated)))
            at += len(mutated)
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    bundle = packer.compress(b"".join(pieces)) + packer.flush()
    open(fx("damaged_counts.deflate"), "wb").write(bundle)
    flat = []
    for a, n in spans:
        flat += [a, n]
    return flat, at


def damaged_cases():
    out = [DAMAGED_HEADER]
    flat, total = counts_everywhere()
    out.append('\nfn test_counts_everywhere() -> Unit:\n    let packed = load("fixtures/binary/orc/damaged_counts.deflate")\n    match deflate_decompress(packed, %d):\n        Ok(bundle):\n            assert(len(bundle) == %d)\n            let spans = %s\n            var at = 0\n            while at < len(spans):\n                assert(settles_all(bytes_slice(bundle, spans[at], spans[at] + spans[at + 1])))\n                set at = at + 2\n        Err(problem):\n            assert(false)\n' % (total + 16, total, lst_ints(flat)))
    files = damaged_files()
    for i, p in enumerate(files):
        key = os.path.basename(p)[:-4].replace(".", "_").replace("-", "_")
        out.append('\nfn test_truncated_%s() -> Unit:\n    assert(truncations(%s, 150))\n' % (key, g(p)))
        out.append('\nfn test_flipped_%s() -> Unit:\n    assert(flips(%s, %d, 120))\n' % (key, g(p), 17 + i * 101))
        out.append('\nfn test_tail_flipped_%s() -> Unit:\n    assert(tail_flips(%s, 48))\n' % (key, g(p)))
    crafted = sorted(n for n in os.listdir(FIX) if n.startswith("crafted_"))
    for n in crafted:
        key = n[len("crafted_"):-4]
        if key == "root_is_int":  # a root that is not a struct is one column, `_col0`
            out.append('\nfn test_crafted_root_is_int() -> Unit:\n    match frame_read_orc(%s):\n        Ok(frame):\n            assert(frame_rows(frame) == 5)\n            assert(column_name(frame_columns(frame)[0]) == "_col0")\n        Err(problem):\n            assert(false)\n' % g(rel(n)))
        elif key == "ok":
            out.append('\nfn test_crafted_ok() -> Unit:\n    assert(settles(load(%s)))\n    match frame_read_orc(%s):\n        Ok(frame):\n            assert(frame_rows(frame) == 5)\n        Err(problem):\n            assert(false)\n' % (g(rel(n)), g(rel(n))))
        else:
            out.append('\nfn test_crafted_%s() -> Unit:\n    assert(settles(load(%s)))\n    match frame_read_orc(%s):\n        Ok(frame):\n            assert(false)\n        Err(problem):\n            assert(len(problem.message) > 0)\n' % (key, g(rel(n)), g(rel(n))))
    for p in sorted(read_apache()):
        if "corrupt" in p or "encrypted" in p:
            out.append('\nfn test_apache_%s() -> Unit:\n    assert(settles(load(%s)))\n' % (os.path.basename(p)[:-4].replace(".", "_"), g(rel(p))))
    open(os.path.join(PKG, "tests_orc_damaged.gu"), "w").write("".join(out))
    print(len(files) * 3 + len(crafted), "damaged cases")


def main():
    build_fixtures()
    crafted()
    crafted_counts()
    bomb_case()
    read_cases()
    option_cases()
    seek_cases()
    lying_index_cases()
    struct_seek_case()
    wide_case()
    float32_stats_case()
    zones_case()
    write_cases()
    filter_random_cases()
    beyond_cases()
    parquet_filter_tests()
    out = [HEADER, EXTRA]
    for name, body in CASES:
        out.append("\nfn test_%s() -> Unit:\n    %s\n" % (name, body))
    open(os.path.join(PKG, "tests_orc.gu"), "w").write("".join(out))
    print(len(CASES), "cases")
    damaged_cases()


if __name__ == "__main__":
    main()

"""SAS data sets of `frames` (`.sas7bdat` and transport `.xpt`) against pandas 3.1.1 `read_sas` (and pyreadstat 1.3.8 for
transport version 8, which pandas does not read).

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_sas.py

Real files are the ones in pandas' own test data (BSD-3-Clause, see fixtures/binary/README.md). Every other `.sas7bdat`
here is written by `sasbdwriter.py` (SAS publishes no writer; the script checks pandas reads what it wrote), and the
transport files by pyreadstat or by `xport_file` below. Differences from pandas, on purpose:

  * pandas gives 5.4e-79 (2**-260) for a transport file's 0; Guion gives 0 (the script maps pandas' value to 0).
  * pandas does not convert a transport file's dates; the tests pass `convert_dates=false` where they compare with it.
  * pandas fails on files whose metadata continues after a mixed page (`amd_page`), which Guion reads (pyreadstat oracle).
  * the date range: pandas holds 292 billion years, a timestamp column 292,000.
"""

import gzip
import os
import random
import shutil
import struct
import warnings

import numpy as np
import pandas as pd
import pyreadstat

from expected_binary_common import Cases, FIX, fx, rel, g, dump, lst
import sasbdwriter as sw
from sasbdwriter import Column, Writer

warnings.filterwarnings("ignore")
C = Cases("pandas 3.1.1 (read_sas) and pyreadstat 1.3.8", "expected_sas.py")
SAS_DIR = os.path.join(FIX, "sas")
os.makedirs(SAS_DIR, exist_ok=True)
SRC = os.environ.get("SAS_SOURCE", "/tmp/sasdl")  # where the downloaded pandas test files and the synthetic files are
ZERO = 2.0 ** -260


def put(name, data):
    with gzip.GzipFile(os.path.join(SAS_DIR, name + ".gz"), "wb", compresslevel=9, mtime=0) as f:
        f.write(data)


def put_copy(name, source):
    """A real file from SRC; kept as it is when the fixture exists and SRC does not."""
    if os.path.exists(source) or not os.path.exists(path_of(name)):
        put(name, open(source, "rb").read())


def path_of(name):
    return os.path.join(SAS_DIR, name + ".gz")


def call(name, opts="sas_read_options()"):
    return 'frame_read_sas("fixtures/binary/sas/%s.gz", %s)' % (name, opts)


def options(**kw):
    """A `SasReadOptions` literal: format, encoding, index, convert_dates, convert_text, convert_header_text,
    blank_missing, compression, member."""
    f = dict(format='""', encoding='""', index='""', convert_dates="true", convert_text="true", convert_header_text="true",
             blank_missing="true", compression='"infer"', member="0")
    for k, v in kw.items():
        f[k] = v if v in ("true", "false") or str(v).lstrip("-").isdigit() else g(v)
    order = ["format", "encoding", "index", "convert_dates", "convert_text", "convert_header_text", "blank_missing", "compression", "member"]
    return "SasReadOptions(" + ", ".join(f[k] if not f[k].startswith('"') else f[k] for k in order) + ")"


def fix_zero(df):
    df = df.reset_index(drop=True)
    for c in df.columns:
        if df[c].dtype == float:
            df[c] = df[c].where(df[c] != ZERO, 0.0)
    return df


def pandas_sas(path, fmt="sas7bdat", **kw):
    if fmt == "sas7bdat" and kw.keys() & {"convert_dates", "blank_missing", "convert_text"}:
        from pandas.io.sas.sas7bdat import SAS7BDATReader
        raw = path if not path.endswith(".gz") else write_tmp_path(path)
        enc = kw.pop("encoding", "infer")
        with SAS7BDATReader(raw, encoding=enc, **kw) as r:
            return fix_zero(r.read())
    return fix_zero(pd.read_sas(path, format=fmt, encoding=kw.pop("encoding", "infer"), **kw))


def write_tmp_path(gz):
    out = "/tmp/_sas_" + os.path.basename(gz)[:-3]
    with gzip.open(gz) as f:
        open(out, "wb").write(f.read())
    return out


# ---------------------------------------------------------------------------------------------------------------
# Files: copy the chosen real and synthetic files into the fixtures, gzipped
# ---------------------------------------------------------------------------------------------------------------

REAL = ["airline", "cars", "datetime", "dates_null", "max_sas_date", "productsales", "test_12659", "test_meta2_page", "zero_rows",
        "test1", "test2", "test3", "test4", "test5", "test6", "test7", "test8", "test9", "test10", "test11", "test12", "test13",
        "test14", "test15", "test16", "load_log", "many_columns", "0x40controlbyte"]
ERRORS = ["corrupt", "zero_variables"]


def real(name):
    return open(os.path.join(SRC, "files", name + ".sas7bdat"), "rb").read()


def synthetic():
    """The files of sasbdwriter, as gen_syn made them (kept here so the fixtures can be rebuilt)."""
    random.seed(7)
    cols = [Column("id", "n", 8), Column("name", "s", 12, label="Name label"), Column("x", "n", 8, fmt="BEST", label="X"),
            Column("d", "n", 8, fmt="DATE"), Column("t", "n", 8, fmt="DATETIME")]
    rows = [[1, "alpha", 1.5, 0, 0], [2, "beta  ", -2.25, 21915, 1893456000.0], [3, "", None, 744000, 86399.5], [4, "gamma", 1e100, -1000, -1.0],
            [5, "delta", 0.1, 745153, 1.0]]
    out = {}
    for u64 in (False, True):
        for big in (False, True):
            for comp in (None, "RLE", "RDC"):
                tag = "%s%s%s" % ("64" if u64 else "32", "be" if big else "le", comp or "raw")
                out["basic_%s" % tag] = Writer(cols, rows, u64=u64, big=big, compression=comp, encoding_code=20).build()
    wc = [Column("w%d" % w, "n", w) for w in range(3, 9)] + [Column("s", "s", 5)]
    wrows = [[1.0 / 3, 2.5, 100.125, -7.0, 0.1, 123456.789, "abc"], [None, None, None, None, None, None, "x"], [3.14159, 1e10, 255.0, 1e-5, 0.3, 42.0, ""]]
    for big in (False, True):
        out["widths_%s" % ("be" if big else "le")] = Writer(wc, wrows, big=big).build()
        out["widths64_%s" % ("be" if big else "le")] = Writer(wc, wrows, big=big, u64=True).build()
    sc = [Column("a", "n", 8), Column("b", "n", 4)]
    out["special"] = Writer(sc, [[1.0, 1.0], [(None, 0xFD), (None, 0xFD)], [None, None], [(None, 0xFF), (None, 0xFF)], [2.0, 3.0]]).build()
    big_rows = [[i, "row%d" % i, i * 0.5, i % 5000, i * 3600.0] for i in range(1, 1500)]
    out["pages_raw"] = Writer(cols, big_rows).build()
    out["pages_mix"] = Writer(cols, big_rows, mix=True).build()
    out["pages_mix64"] = Writer(cols, big_rows, mix=True, u64=True).build()
    out["pages_rle"] = Writer(cols, big_rows, compression="RLE").build()
    out["pages_rdc"] = Writer(cols, big_rows, compression="RDC", u64=True, big=True).build()
    out["split_blocks"] = Writer(cols, rows, blocks_split=True).build()
    for code, py, text in [(20, "utf-8", "héllo wörld"), (29, "latin-1", "héllo wörld"), (62, "cp1252", "héllo € wörld"), (41, "cp437", "héllo wörld"),
                           (134, "euc_jp", "日本語テキスト"), (138, "shift_jis", "日本語テキスト"), (69, "mac_roman", "héllo wörld"),
                           (60, "cp1250", "zażółć gęślą"), (61, "cp1251", "привет мир"), (28, "ascii", "plain text")]:
        c = [Column("t", "s", 40), Column("n", "n", 8)]
        out["enc_%d" % code] = Writer(c, [[text, 1.0], ["", 2.0], [text[:3], None]], encoding_code=code, text_encoding=py).build()
    dc = [Column("d", "n", 8, fmt="DATE"), Column("e", "n", 8, fmt="E8601DT"), Column("f", "n", 8, fmt="DDMMYY"), Column("g", "n", 8, fmt="MONYY")]
    drows = [[745153.0, 745153 * 86400.0, 745154.0, 2206122.0], [745154.0, 745154 * 86400.0, 2206123.0, 0.0],
             [2206123.0, 2206123 * 86400.0 + 0.5, 100.4, -5.0], [None, None, 1.0, 21915.0]]
    out["dates"] = Writer(dc, drows).build()
    out["dates64be"] = Writer(dc, drows, u64=True, big=True).build()
    rc = [Column("d", "n", 8, fmt="DATE"), Column("t", "n", 8, fmt="DATETIME")]
    rr = [[0.5 / 86400, 0.0005], [1.5 / 86400, 0.0015], [2.5 / 86400, 0.0025], [3.5 / 86400, 1.0005], [0.4999 / 86400, -0.0005],
          [-1.5 / 86400, -0.0015], [1000.00001, 1893456000.9995], [5.0 / 86400 * 0.5, 123456789.1235]]
    out["rounding"] = Writer(rc, rr).build()
    mc = [Column("c%d" % i, "n" if i % 2 else "s", 8 if i % 2 else 3) for i in range(60)]
    mrows = [[(i * j * 0.25 if (j % 2) else "ab"[: j % 3]) for j in range(60)] for i in range(40)]
    out["manycols"] = Writer(mc, mrows, page_length=16384).build()
    out["manycols_rle"] = Writer(mc, mrows, compression="RLE", page_length=16384).build()
    out["manycols_rdc"] = Writer(mc, mrows, compression="RDC", page_length=16384).build()
    # a data set wide enough that its row of 40 000 bytes is compressed to a few hundred: long runs of every command
    runs = [Column("a", "s", 300), Column("b", "s", 5000), Column("c", "n", 8)]
    out["runs_rle"] = Writer(runs, [["x" * 300, "y" * 4000, 1.0], ["", "", None], ["@" * 120, "z" * 5000, 2.0]], compression="RLE", page_length=32768).build()
    out["runs_rdc"] = Writer(runs, [["x" * 300, "y" * 4000, 1.0], ["", "", None], ["@" * 120, "z" * 5000, 2.0]], compression="RDC", page_length=32768).build()
    out["zerorows"] = Writer(cols, []).build()
    dc2 = [Column("a", "n", 8), Column("a", "s", 4), Column("b", "n", 8), Column("a", "n", 8), Column("a.1", "n", 8)]
    ic = [Column("id", "n", 8), Column("x", "n", 8)]
    out["infinity"] = Writer(ic, [[1.0, 1.5], [2.0, float("nan")], [3.0, float("inf")], [4.0, float("-inf")]]).build()
    out["nan_value"] = Writer(ic, [[1.0, 1.5], [2.0, float("nan")]]).build()
    out["undefined_byte"] = Writer([Column("t", "s", 8), Column("n", "n", 8)], [["a\x81b", 1.0]], encoding_code=62, text_encoding="latin-1").build()
    out["dupnames"] = Writer(dc2, [[1.0, "x", 2.0, 3.0, 4.0], [5.0, "y", 6.0, 7.0, 8.0]]).build()
    out["_cols"] = cols
    return out


# ---------------------------------------------------------------------------------------------------------------
# Transport files
# ---------------------------------------------------------------------------------------------------------------

def ibm(value, width=8):
    """The IBM floating point bytes of a number, cut to `width` bytes (SAS' truncated numbers)."""
    if value is None:
        return bytes([0x2E]) + bytes(width - 1)
    if isinstance(value, str):
        return bytes([ord(value)]) + bytes(width - 1)
    if value == 0:
        return bytes(width)
    sign = 0x80 if value < 0 else 0
    v = abs(value)
    e = 0
    while v >= 1:
        v /= 16
        e += 1
    while v < 1 / 16:
        v *= 16
        e -= 1
    frac = int(v * (1 << 56))
    raw = bytes([sign | (e + 64)]) + frac.to_bytes(7, "big")
    return raw[:width]


def xport_file(columns, rows, name="TEST", created="01JAN20:00:00:00"):
    """A transport version 5 file. A column is (name, "n"|"c", width, label, format)."""
    def card(text):
        return text.encode("latin-1").ljust(80, b" ")[:80]
    out = b""
    out += card("HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  ")
    out += card("SAS     SAS     SASLIB  9.4     X64_10PR" + " " * 24 + created)
    out += card(created)
    out += card("HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000140  ")
    out += card("HEADER RECORD*******DSCRPTR HEADER RECORD!!!!!!!000000000000000000000000000000  ")
    out += card(("SAS     %-8sSASDATA 9.4     X64_10PR" % name) + " " * 24 + created)
    out += card(created + " " * 16 + "%-40s" % "" + "DATA    ")
    out += card("HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000%04d00000000000000000000  " % len(columns))
    namestrs = b""
    pos = 0
    for k, (cname, kind, width, label, fmt) in enumerate(columns):
        rec = struct.pack(">hhhh8s40s8shhh2s8shhl", 1 if kind == "n" else 2, 0, width, k + 1, cname.encode().ljust(8)[:8],
                          label.encode("latin-1").ljust(40)[:40], fmt.encode().ljust(8)[:8], 0, 0, 0, b"", b" " * 8, 0, 0, pos)
        rec = rec.ljust(140, b"\0")
        namestrs += rec
        pos += width
    while len(namestrs) % 80:
        namestrs += b" "
    out += namestrs
    out += card("HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ")
    body = b""
    for row in rows:
        for (cname, kind, width, label, fmt), v in zip(columns, row):
            if kind == "n":
                body += ibm(v, width)
            else:
                body += (v or "").encode("latin-1").ljust(width, b" ")
    while len(body) % 80:
        body += b" "
    return out + body


# ---------------------------------------------------------------------------------------------------------------

def main():
    syn = synthetic()
    cols = syn.pop("_cols")
    # the real files
    for name in REAL + ERRORS:
        put_copy(name + ".sas7bdat", os.path.join(SRC, "files", name + ".sas7bdat"))
    for name in ("amd_page", "amd_page_resaved"):
        put_copy(name + ".sas7bdat", os.path.join(SRC, "run", name + ".sas7bdat"))
    for name, data in syn.items():
        put(name + ".sas7bdat", data)
    for name in ("paxraw_d_short", "SSHSV1_A"):
        put_copy(name + ".xpt", os.path.join(SRC, "files", name + ".xpt"))
    real_cases()
    synthetic_cases(syn)
    option_cases()
    chunk_cases()
    xport_cases()
    damaged_cases(syn)
    C.write(os.path.join(PKG_DIR, "tests_sas.gu"), imports=("src/lib.gu", "src/sas.gu", "std:text", "std:bytes"), extra="")


def real_cases():
    for name in REAL:
        df = pandas_sas(path_of(name + ".sas7bdat"))
        C.case("pandas_" + name.replace("0x40controlbyte", "x40controlbyte"), call(name + ".sas7bdat"), df)
    for name in ERRORS:
        C.case_assert("refuses_" + name, '    let got = frame_read_sas("fixtures/binary/sas/%s.sas7bdat.gz", sas_read_options())\n    assert(not is_ok(got))\n    assert(error(got).code == "E_FRAME_FORMAT")' % name)
    # pandas stops at the mixed page and fails (an AMD page holds the rest of the metadata); pyreadstat reads these two
    for name in ("amd_page", "amd_page_resaved"):
        df, _meta = pyreadstat.read_sas7bdat(path_of(name + ".sas7bdat").replace(".gz", "") if os.path.exists(path_of(name + ".sas7bdat").replace(".gz", "")) else write_tmp(name), encoding="cp1252")
        df = df.reset_index(drop=True)
        for c in df.columns:
            if not pd.api.types.is_numeric_dtype(df[c].dtype):
                df[c] = df[c].where(df[c] != "", None)  # pyreadstat gives "" where pandas (blank_missing) gives missing
        C.case("pyreadstat_" + name, call(name + ".sas7bdat"), df)


def write_tmp(name):
    path = "/tmp/_sas_%s.sas7bdat" % name
    with gzip.open(path_of(name + ".sas7bdat")) as f:
        open(path, "wb").write(f.read())
    return path


def synthetic_cases(syn):
    for name in syn:
        if name in ("zerorows", "dupnames", "infinity", "nan_value", "undefined_byte"):
            continue
        try:
            df = pandas_sas(path_of(name + ".sas7bdat"))
        except Exception as e:
            print("pandas rejects", name, e, "(left out)")
            continue
        C.case("written_" + name, call(name + ".sas7bdat"), df)
    C.case_assert("duplicate_names_are_made_unique", '''    let got = unwrap(frame_read_sas("fixtures/binary/sas/dupnames.sas7bdat.gz", sas_read_options()))
    assert(frame_names(got) == ["a", "a.1", "b", "a.2", "a.1.1"])
    assert(column_cell_text(unwrap(frame_column(got, "a.1")), 1) == "y")
    assert(column_cell_text(unwrap(frame_column(got, "a.2")), 0) == "3.0")
    assert(column_cell_text(unwrap(frame_column(got, "a.1.1")), 1) == "8.0")
    let indexed = unwrap(frame_read_sas("fixtures/binary/sas/dupnames.sas7bdat.gz", %s))
    assert(frame_index_names(indexed) == ["a.2"])''' % options(index="a.2"))
    C.case_assert("infinity_is_an_error_naming_column_and_row", '''    let got = frame_read_sas("fixtures/binary/sas/infinity.sas7bdat.gz", sas_read_options())
    assert(not is_ok(got))
    assert(text_contains(error(got).message, "`x`"))
    assert(text_contains(error(got).message, "row 2"))
    assert(text_contains(error(got).message, "infinity"))''')
    C.case_assert("undefined_code_page_byte_is_err", '''    let got = frame_read_sas("fixtures/binary/sas/undefined_byte.sas7bdat.gz", sas_read_options())
    assert(not is_ok(got))
    assert(text_contains(error(got).message, "byte 129"))
    assert(text_contains(error(got).message, "1252"))''')
    C.case_assert("nan_is_missing", '''    let got = unwrap(frame_read_sas("fixtures/binary/sas/nan_value.sas7bdat.gz", sas_read_options()))
    let column = unwrap(frame_column(got, "x"))
    assert(column_cell_text(column, 0) == "1.5")
    assert(column_cell_text(column, 1) == "NA")''')
    names = [c.name for c in sw_cols()]
    lines = ["index="] + ["%s[%s]:" % (c.name, "f64" if c.kind == "n" else "text") for c in sw_cols()]
    lines[4] = "d[timestamp]:"
    lines[5] = "t[timestamp]:"
    C.case_lines("written_zerorows", call("zerorows.sas7bdat"), lines)


def sw_cols():
    return [Column("id", "n", 8), Column("name", "s", 12), Column("x", "n", 8), Column("d", "n", 8), Column("t", "n", 8)]


def option_cases():
    # convert_dates off: the day and second counts stay numbers
    df = pandas_sas(path_of("datetime.sas7bdat"), convert_dates=False)
    C.case("option_convert_dates_off", call("datetime.sas7bdat", options(convert_dates="false")), df)
    # an index column
    df = pd.read_sas(path_of("airline.sas7bdat"), format="sas7bdat", encoding="infer", index="YEAR")
    C.case("option_index", call("airline.sas7bdat", options(index="YEAR")), fix_zero(df.reset_index()).set_index("YEAR"))
    C.case_assert("option_index_names", '    let got = unwrap(frame_read_sas("fixtures/binary/sas/airline.sas7bdat.gz", %s))\n    assert(frame_index_names(got) == ["YEAR"])' % options(index="YEAR"))
    # an encoding given: latin-1 bytes read as cp437 and as utf-8 with the file's own name overridden
    df = pandas_sas(path_of("enc_20.sas7bdat"), encoding="latin-1")
    C.case("option_encoding_override", call("enc_20.sas7bdat", options(encoding="latin-1")), df)
    df = pandas_sas(path_of("enc_62.sas7bdat"), encoding="cp437")
    C.case("option_encoding_cp437", call("enc_62.sas7bdat", options(encoding="cp437")), df)
    # blank_missing off (the reader class has the option; read_sas does not pass it)
    from pandas.io.sas.sas7bdat import SAS7BDATReader
    df = pandas_sas(path_of("basic_32leraw.sas7bdat"), blank_missing=False, encoding="utf-8")
    C.case("option_blank_missing_off", call("basic_32leraw.sas7bdat", options(blank_missing="false")), df)
    # text left as bytes
    C.case_assert("option_convert_text_off", '''    let got = unwrap(frame_read_sas("fixtures/binary/sas/basic_32leraw.sas7bdat.gz", %s))
    let column = unwrap(frame_column(got, "name"))
    assert(column_kind(column) == "bytes")
    assert(column_cell_text(column, 0) != "NA")
    assert(column_cell_text(column, 2) == "NA")''' % options(convert_text="false"))
    C.case_assert("option_header_text_off_is_refused", '    let got = frame_read_sas("fixtures/binary/sas/basic_32leraw.sas7bdat.gz", %s)\n    assert(not is_ok(got))\n    assert(error(got).code == "E_FRAME_VALUE")' % options(convert_header_text="false"))
    C.case_assert("option_unknown_encoding_is_refused", '    let got = frame_read_sas("fixtures/binary/sas/basic_32leraw.sas7bdat.gz", %s)\n    assert(not is_ok(got))' % options(encoding="no-such-codec"))
    # format given
    C.case("option_format_sas7bdat", call("test1.sas7bdat", options(format="sas7bdat")), pandas_sas(path_of("test1.sas7bdat")))
    C.case_assert("option_format_mismatch", '    let got = frame_read_sas("fixtures/binary/sas/test1.sas7bdat.gz", %s)\n    assert(not is_ok(got))' % options(format="xport"))
    # the compression option: "none" on a gzipped file is not a SAS file
    C.case_assert("option_compression_none", '    let got = frame_read_sas("fixtures/binary/sas/test1.sas7bdat.gz", %s)\n    assert(not is_ok(got))' % options(compression="none"))


def chunk_cases():
    for name, size in (("test1.sas7bdat", 4), ("test3.sas7bdat", 3), ("test11.sas7bdat", 10), ("productsales.sas7bdat", 500), ("pages_rle.sas7bdat", 400)):
        df = pandas_sas(path_of(name))
        want = []
        reader = pd.read_sas(path_of(name), format="sas7bdat", encoding="infer", chunksize=size)
        sizes = [len(chunk) for chunk in reader]
        tag = name.replace(".sas7bdat", "")
        body = ['    let chunks = unwrap(frame_sas_chunks("fixtures/binary/sas/%s.gz", sas_read_options(), %d))' % (name, size),
                '    assert(len(chunks) == %d)' % len(sizes)]
        for k, n in enumerate(sizes):
            body.append('    assert(frame_rows(chunks[%d]) == %d)' % (k, n))
        # the first and last chunk in full for the small files, the first and last cell of every column for the others
        first = df.iloc[:sizes[0]].reset_index(drop=True)
        last = df.iloc[len(df) - sizes[-1]:].reset_index(drop=True)
        body.append('    assert(dump(chunks[0]) == %s)' % lst(dump(first)))
        body.append('    assert(dump(chunks[%d]) == %s)' % (len(sizes) - 1, lst(dump(last))))
        C.case_assert("chunks_" + tag, "\n".join(body))
    C.case_assert("chunks_of_a_data_set_with_no_rows", '    let chunks = unwrap(frame_sas_chunks("fixtures/binary/sas/zero_rows.sas7bdat.gz", sas_read_options(), 5))\n    assert(len(chunks) == 1)\n    assert(frame_rows(chunks[0]) == 0)')
    C.case_assert("chunk_size_must_be_positive", '    assert(not is_ok(frame_sas_chunks("fixtures/binary/sas/test1.sas7bdat.gz", sas_read_options(), 0)))')


def xport_cases():
    xo = options(convert_dates="false")
    for name in ("paxraw_d_short", "SSHSV1_A"):
        C.case("xport_pandas_" + name, call(name + ".xpt", xo), pandas_sas(path_of(name + ".xpt"), "xport"))
    # our own v5 files: every numeric width, missing values, text
    columns = [("N8", "n", 8, "eight", ""), ("N7", "n", 7, "", ""), ("N5", "n", 5, "", ""), ("N3", "n", 3, "", ""), ("N2", "n", 2, "", ""), ("TXT", "c", 12, "text label", ""), ("D", "n", 8, "", "DATE9")]
    rows = [[1.5, 2.25, -3.125, 100.0, 7.0, "abc  ", 0], [0.0, 1e-30, 1e30, 255.0, -1.0, "", 21915], [None, "A", "Z", "_", "B", "tail   ", 22000],
            [3.141592653589793, 123456789.125, 0.1, 0.5, 1024.0, "x" * 12, None], [-0.0, 16.0, 1 / 3, 65535.0, 3.0, "   lead", -100]]
    put("own_v5.xpt", xport_file(columns, rows))
    open("/tmp/_own_v5.xpt", "wb").write(xport_file(columns, rows))
    C.case("xport_own_v5", call("own_v5.xpt", xo), pandas_sas("/tmp/_own_v5.xpt", "xport"))
    # dates in a transport file (not converted by pandas): days since 1960-01-01 for a column whose format is DATE
    C.case_assert("xport_dates_converted_by_default", '''    let got = unwrap(frame_read_sas("fixtures/binary/sas/own_v5.xpt.gz", sas_read_options()))
    let column = unwrap(frame_column(got, "D"))
    assert(column_kind(column) == "timestamp")
    assert(column_cell_text(column, 0) == "1960-01-01 00:00:00")
    assert(column_cell_text(column, 1) == "2020-01-01 00:00:00")
    assert(column_cell_text(column, 3) == "NA")''')
    # two members: the first by default, the second by option; the second here is the first again
    one = xport_file(columns, rows)
    two = one + one[240:]
    put("own_two_members.xpt", two)
    C.case("xport_two_members_first", call("own_two_members.xpt", xo), pandas_sas("/tmp/_own_v5.xpt", "xport"))
    C.case("xport_two_members_second", call("own_two_members.xpt", options(convert_dates="false", member="1")), pandas_sas("/tmp/_own_v5.xpt", "xport"))
    C.case_assert("xport_member_out_of_range", '    assert(not is_ok(frame_read_sas("fixtures/binary/sas/own_two_members.xpt.gz", %s)))' % options(member="2"))
    # a file whose last card of data is all padding, and one whose rows end with a blank text row
    C.case("xport_encoding_cp1252", call("own_v5.xpt", options(convert_dates="false", encoding="cp1252")), pandas_sas("/tmp/_own_v5.xpt", "xport", encoding="cp1252"))
    # version 8 (pyreadstat is the oracle)
    v8 = [("v8_long_names", pd.DataFrame({"a_very_long_variable_name_8": [1.0, 2.0, np.nan], "another_long_name": ["x", "héllo", ""], "n3": [3.0, 0.0, -4.5]}), 8, {}),
          ("v8_numbers", pd.DataFrame({"x": np.arange(1000, dtype=float), "y": np.arange(1000) * 0.5, "z": ["t%d" % (i % 7) for i in range(1000)]}), 8, {}),
          ("v5_pyreadstat", pd.DataFrame({"x": [0.0, 1.5, -3.25, np.nan, 1e30, 1e-30, 123456789.123456], "t": ["a", "bb ", "", "héllo", "x" * 30, "  lead", "t"]}), 5, {}),
          ("v8_long_format", pd.DataFrame({"a_long_variable_name_here": [0.0, 1.0], "s": ["x", "héllo"]}), 8, {"variable_format": {"a_long_variable_name_here": "VERYLONGFORMATNAME12.3"}}),
          ("v8_date", pd.DataFrame({"when": [0.0, 21915.0, np.nan], "s": ["a", "b", "c"]}), 8, {"variable_format": {"when": "DATE9."}})]
    for name, df, version, kw in v8:
        tmp = "/tmp/_%s.xpt" % name
        labels = ["label of %s" % c for c in df.columns]
        pyreadstat.write_xport(df, tmp, table_name="TBL", file_format_version=version, column_labels=[l[:40] for l in labels], **kw)
        put(name + ".xpt", open(tmp, "rb").read())
        r, _meta = pyreadstat.read_xport(tmp, encoding="utf-8")
        r = r.reset_index(drop=True)
        for c in r.columns:
            if r[c].dtype == float:
                r[c] = r[c].where(r[c] != ZERO, 0.0)
        opts = options(convert_dates="false", encoding="utf-8")
        if name == "v8_date":
            r = r.copy()
            r["when"] = pd.to_datetime(r["when"]).astype("datetime64[us]")
            opts = options(encoding="utf-8")
        C.case("xport_" + name, call(name + ".xpt", opts), r)
    # the long names are the names (pyreadstat agrees), the labels are the labels
    C.case_assert("xport_v8_long_name_is_the_column_name", '''    let book = unwrap(xport_open(unwrap(source_read_bytes("fixtures/binary/sas/v8_long_names.xpt.gz", "infer")), 0, ""))
    assert(book.names[0] == "a_very_long_variable_name_8")
    assert(book.labels[0] == "label of a_very_long_variable_name_8")
    assert(book.dataset == "TBL")''')
    C.case_assert("xport_v8_long_format_name", '''    let book = unwrap(xport_open(unwrap(source_read_bytes("fixtures/binary/sas/v8_long_format.xpt.gz", "infer")), 0, ""))
    assert(book.formats[0] == "VERYLONGFORMATNAME")''')
    # not a transport file / a CPORT file
    C.case_assert("xport_cport_is_refused", '''    let data = bytes_from_text("HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  **COMPRESSED** **COMPRESSED** **COMPRESSED** **COMPRESSED** **COMPRESSED**")
    assert(not is_ok(frame_read_sas_bytes(data, %s)))''' % options(format="xport"))


def damaged_cases(syn):
    random.seed(20261219)
    targets = ["basic_32leRLE.sas7bdat", "basic_64beRDC.sas7bdat", "pages_mix.sas7bdat", "dates.sas7bdat", "test3.sas7bdat", "test9.sas7bdat",
               "test15.sas7bdat", "amd_page.sas7bdat", "own_v5.xpt", "v8_long_names.xpt", "manycols_rdc.sas7bdat", "runs_rle.sas7bdat"]
    for name in targets:
        with gzip.open(path_of(name)) as f:
            data = f.read()
        size = len(data)
        big = size > 60000  # a read of a large file keeps megabytes until the test ends, so fewer reads
        step = max(1, size // (12 if big else 120))
        head = min(size, 6000 if name.endswith(".sas7bdat") else size)
        flips = [(random.randrange(head if k % 2 == 0 else size), random.randrange(256)) for k in range(14 if big else 80)]
        body = ['    let data = unwrap(source_read_bytes("fixtures/binary/sas/%s.gz", "infer"))' % name,
                '    var n = 0', '    var seen = 0',
                '    while n < len(data):',
                '        let got = frame_read_sas_bytes(bytes_slice(data, 0, n), sas_read_options())',
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '        set n = n + %d' % step,
                '    let flips = [%s]' % ", ".join("[%d, %d]" % f for f in flips),
                '    let ints = bytes_to_ints(data)',
                '    for flip in flips:',
                '        let got = frame_read_sas_bytes(bytes_from_ints(list_set(ints, flip[0], flip[1])), sas_read_options())',
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '    assert(seen >= 0)']
        C.case_assert("damaged_" + name.replace(".sas7bdat", "").replace(".", "_"), "\n".join(body))
    # a file whose page size, row count and column count are the largest numbers, and whose rows claim more than the file holds
    C.case_assert("hostile_header_numbers", '''    let data = unwrap(source_read_bytes("fixtures/binary/sas/basic_32leraw.sas7bdat.gz", "infer"))
    let ints = bytes_to_ints(data)
    for at in [200, 201, 202, 203, 204, 205, 206, 207]:
        for value in [0, 255, 128]:
            let got = frame_read_sas_bytes(bytes_from_ints(list_set(ints, at, value)), sas_read_options())
            if is_ok(got):
                assert(frame_rows(unwrap(got)) >= 0)''')
    # every word of the header set to all ones (a NaN as a double) or to 0x7FF0... (an infinity): the date fields of the header are only stored
    for name in ("basic_32leraw", "basic_64beRDC"):
        C.case_assert("header_words_nonfinite_" + name, '''    let data = unwrap(source_read_bytes("fixtures/binary/sas/%s.sas7bdat.gz", "infer"))
    let ints = bytes_to_ints(data)
    var at = 0
    var seen = 0
    while at < 1100:
        for fill in [[255, 255, 255, 255, 255, 255, 255, 255], [0, 0, 0, 0, 0, 0, 240, 127], [127, 240, 0, 0, 0, 0, 0, 0]]:
            var changed = ints
            var k = 0
            while k < 8:
                set changed = list_set(changed, at + k, fill[k])
                set k = k + 1
            let got = frame_read_sas_bytes(bytes_from_ints(changed), sas_read_options())
            if is_ok(got):
                set seen = seen + 1
        set at = at + 4
    assert(seen >= 0)''' % name)
    C.case_assert("not_a_sas_file", '''    assert(not is_ok(frame_read_sas_bytes(bytes_from_text("hello"), sas_read_options())))
    assert(not is_ok(frame_read_sas_bytes(bytes_from_ints([]), sas_read_options())))
    assert(not is_ok(frame_read_sas_bytes(bytes_from_text("a,b\\n1,2\\n"), sas_read_options())))''')


PKG_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames")
main()

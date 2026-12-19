"""SPSS `.sav` and `.zsav` files read by `frames` against pandas 3.1.1's `read_spss` (pyreadstat 1.3.8).

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_spss.py

Builds the fixtures under packages/frames/fixtures/binary/spss: files pyreadstat writes, and files this script lays out by hand,
byte by byte (both byte orders, no compression, bytecode compression and zlib, every kind of missing-value definition, long
variable names, very long strings, value labels of numbers and of long strings, dates, a weight variable, files that do not know
their number of cases, code pages), and writes packages/frames/tests_spss.gu: one Guion test for each case. The expected lines
are what `pandas.read_spss` holds for each file, as `name[kind]:cell|cell`.
"""

import datetime as dt
import io
import os
import math
import struct
import warnings
import zlib

import numpy as np
import pandas as pd
import pyreadstat

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
PKG = os.path.join(ROOT, "packages", "frames")
FIX = os.path.join(PKG, "fixtures", "binary", "spss")
os.makedirs(os.path.join(FIX, "in"), exist_ok=True)
os.makedirs(os.path.join(FIX, "out"), exist_ok=True)
CASES = []
SYSMIS = struct.unpack(">d", bytes.fromhex("ffefffffffffffff"))[0]  # -DBL_MAX
HIGHEST = struct.unpack(">d", bytes.fromhex("7fefffffffffffff"))[0]
LOWEST = struct.unpack(">d", bytes.fromhex("ffeffffffffffffe"))[0]


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t") + '"'


def lst(items):
    return "[" + ", ".join(g(x) for x in items) + "]"


def fx(name):
    return os.path.join(FIX, name)


def rel(name):
    return "fixtures/binary/spss/" + name


FMT = {"A": 1, "AHEX": 2, "COMMA": 3, "DOLLAR": 4, "F": 5, "IB": 6, "PIBHEX": 7, "P": 8, "PIB": 9, "PK": 10, "RB": 11, "RBHEX": 12,
       "Z": 15, "N": 16, "E": 17, "DATE": 20, "TIME": 21, "DATETIME": 22, "ADATE": 23, "JDATE": 24, "DTIME": 25, "WKDAY": 26,
       "MONTH": 27, "MOYR": 28, "QYR": 29, "WKYR": 30, "PCT": 31, "DOT": 32, "CCA": 33, "CCB": 34, "CCC": 35, "CCD": 36, "CCE": 37,
       "EDATE": 38, "SDATE": 39, "MTIME": 40, "YMDHMS": 41}


def fmt_code(name, width, decimals):
    return (FMT[name] << 16) | (min(width, 255) << 8) | decimals


class Var:
    """A variable of a hand-made file. `typ` is 0 for a number, or the width of a string."""

    def __init__(self, name, typ, values, label="", fmt=None, missing=None, longname=None, labels=None, measure=None):
        self.name, self.typ, self.values, self.label, self.missing, self.longname, self.labels = name, typ, values, label, missing, longname, labels
        self.fmt = fmt or (("F", 8, 2) if typ == 0 else ("A", typ, 0))
        self.measure = measure


def pad(data, n, fill=b"\0"):
    return data[:n] + fill * (n - len(data[:n]))


def slots_of(width):
    return 1 if width <= 8 else (width + 7) // 8


def segments(width):
    """The storage widths of a string of `width` bytes: up to 255 each (a very long string is several variables)."""
    if width <= 255:
        return [width]
    out = []
    left = width
    while left > 0:
        out.append(min(255, left) if left > 252 else left)
        left -= 252
    return out


def encode_num(x, big):
    return struct.pack((">" if big else "<") + "d", x)


def craft_sav(variables, nrows, compression=0, big=False, encoding_code=65001, encoding_name="UTF-8", weight=None, ncases_known=True,
              file_label="", doc_lines=(), long_names=True, ext_ncases=True, value_label_sets=(), display=True, creation=("01 Jan 20", "10:11:12"),
              extra_ext=(), product="@(#) SPSS DATA FILE frames test", zlib_block=0x3ff000, zlib_level=6, ncases_header=None):
    """A `.sav` (compression 0 or 1) or `.zsav` (2) laid out by hand. `value_label_sets` are (var indexes, {value: label}, is_string)."""
    e = ">" if big else "<"
    enc = {65001: "utf-8", 1252: "cp1252", 1250: "cp1250", 1251: "cp1251", 932: "cp932", 936: "gbk", 950: "big5", 28591: "latin-1", 20127: "ascii"}[encoding_code]
    # the slots: one entry for each 8 bytes of a case
    out = bytearray()
    layout = []  # (variable, segment storage width, is first segment of the variable)
    records = bytearray()
    slot_of_var = []
    nslots = 0
    short_names = {}
    longs = []
    verylong = []
    for v in variables:
        slot_of_var.append(nslots + 1)
        w = v.typ
        segs = segments(w) if w > 255 else ([w] if w else [0])
        for si, sw in enumerate(segs):
            nm = v.name if si == 0 else (v.name[:6] + "%02d" % si)
            nm_b = pad(nm.upper().encode("ascii"), 8, b" ")
            label = v.label.encode(enc) if si == 0 else b""
            pf = fmt_code(*v.fmt) if si == 0 else fmt_code("A", sw, 0)
            if w and si > 0:
                pf = fmt_code("A", sw, 0)
            miss = v.missing if si == 0 else None
            nmiss = 0
            miss_bytes = b""
            if miss:
                kind = miss[0]
                if kind == "discrete":
                    nmiss = len(miss[1])
                    vals = miss[1]
                elif kind == "range":
                    nmiss = -2
                    vals = [miss[1], miss[2]]
                else:
                    nmiss = -3
                    vals = [miss[1], miss[2], miss[3]]
                for x in vals:
                    miss_bytes += encode_num(x, big) if not isinstance(x, (str, bytes)) else pad(x.encode(enc) if isinstance(x, str) else x, 8, b" ")
            rec = struct.pack(e + "iiiii", 2, sw if sw else 0, 1 if label else 0, nmiss, pf) + struct.pack(e + "i", pf) + nm_b
            records += rec
            if label:
                records += struct.pack(e + "i", len(label)) + pad(label, ((len(label) + 3) // 4) * 4, b" ")
            records += miss_bytes
            nslots += 1
            for _ in range(slots_of(sw) - 1 if sw else 0):
                records += struct.pack(e + "iiiii", 2, -1, 0, 0, 0) + struct.pack(e + "i", 0) + b" " * 8
                nslots += 1
            layout.append((v, sw, si))
        if w > 255:
            verylong.append("%s=%05d" % (v.name.upper(), w))
        if v.longname and long_names:
            longs.append("%s=%s" % (v.name.upper(), v.longname))
    # the value labels
    for idx, table, is_string in value_label_sets:
        recs = struct.pack(e + "ii", 3, len(table))
        for value, label in table.items():
            lb = label.encode(enc)[:255]
            key = encode_num(value, big) if not is_string else pad(value.encode(enc), 8, b" ")
            recs += key + bytes([len(lb)]) + pad(lb, ((1 + len(lb) + 7) // 8) * 8 - 1, b"\0")
        recs += struct.pack(e + "ii", 4, len(idx)) + b"".join(struct.pack(e + "i", slot_of_var[i]) for i in idx)
        records += recs
    if doc_lines:
        records += struct.pack(e + "ii", 6, len(doc_lines)) + b"".join(pad(x.encode(enc), 80, b" ") for x in doc_lines)
    # extension records
    def ext(sub, size, count, data):
        return struct.pack(e + "iiii", 7, sub, size, count) + data
    records += ext(3, 4, 8, struct.pack(e + "iiiiiiii", 20, 3, 0, -1, 1, 1 if compression else 0, 1 if big else 2, encoding_code))
    records += ext(4, 8, 3, encode_num(SYSMIS, big) + encode_num(HIGHEST, big) + encode_num(LOWEST, big))
    if display:
        recs = b""
        for v in variables:
            for si, sw in enumerate(segments(v.typ) if v.typ > 255 else [v.typ]):
                recs += struct.pack(e + "iii", v.measure or (3 if not v.typ else 1), 8 if si or v.typ else 8, 0)
        records += ext(11, 4, len(recs) // 4, recs)
    if encoding_name:
        records += ext(20, 1, len(encoding_name), encoding_name.encode())
    if longs:
        d = "\t".join(longs).encode(enc)
        records += ext(13, 1, len(d), d)
    if verylong:
        d = ("\0\t".join(verylong) + "\0\t").encode(enc)
        records += ext(14, 1, len(d), d)
    if ext_ncases:
        records += ext(16, 8, 2, struct.pack(e + "qq", 1, nrows))
    for item in extra_ext:
        records += item
    records += struct.pack(e + "ii", 999, 0)
    # the data
    rows = bytearray()
    cmds = []  # compression: a stream of (command, literal)
    def put_slot(raw, is_text):
        if compression:
            if is_text and raw == b" " * 8:
                cmds.append((254, None))
            elif not is_text and struct.unpack(e + "d", raw)[0] == SYSMIS:
                cmds.append((255, None))
            elif not is_text and math.isfinite(struct.unpack(e + "d", raw)[0]) and struct.unpack(e + "d", raw)[0] == int(struct.unpack(e + "d", raw)[0]) and -100 <= struct.unpack(e + "d", raw)[0] <= 150:
                cmds.append((int(struct.unpack(e + "d", raw)[0]) + 100, None))
            else:
                cmds.append((253, raw))
        else:
            rows.extend(raw)
    for r in range(nrows):
        for v in variables:
            x = v.values[r]
            if v.typ == 0:
                put_slot(encode_num(SYSMIS if x is None else x, big), False)
            else:
                text = ("" if x is None else x)
                b = text.encode(enc) if isinstance(text, str) else text
                if v.typ <= 255:
                    b = pad(b, slots_of(v.typ) * 8, b" ")
                    for k in range(0, len(b), 8):
                        put_slot(b[k:k + 8], True)
                else:
                    segs = segments(v.typ)
                    at = 0
                    for si, sw in enumerate(segs):
                        take = 255 if si < len(segs) - 1 else v.typ - 255 * (len(segs) - 1)
                        chunk = b[at:at + take]
                        at += take
                        store = slots_of(sw) * 8 if si == len(segs) - 1 else 256
                        chunk = pad(chunk, store, b" ")
                        for k in range(0, len(chunk), 8):
                            put_slot(chunk[k:k + 8], True)
    if compression:
        # the last group holds the end-of-file command
        stream = bytearray()
        groups = [cmds[k:k + 8] for k in range(0, len(cmds), 8)]
        if not groups or len(groups[-1]) == 8:
            groups.append([])
        groups[-1] = groups[-1] + [(252, None)]
        for group in groups:
            stream.extend(bytes(c for c, _ in group) + bytes(8 - len(group)))
            for c, lit in group:
                if lit is not None:
                    stream.extend(lit)
        rows = stream
    ncs = nslots
    ncases = nrows if ncases_known else -1
    if ncases_header is not None:
        ncases = ncases_header
    header = b"$FL3" if compression == 2 else b"$FL2"
    header += pad(product.encode(), 60, b" ") + struct.pack(e + "iiiiii", 2, ncs, compression, (slot_of_var[weight] if weight is not None else 0), ncases, 0)[:20]
    header = header[:4 + 60] + struct.pack(e + "iiiii", 2, ncs, compression, (slot_of_var[weight] if weight is not None else 0), ncases)
    header += struct.pack(e + "d", 100.0) + pad(creation[0].encode(), 9, b" ") + pad(creation[1].encode(), 8, b" ") + pad(file_label.encode(enc), 64, b" ") + b"\0\0\0"
    assert len(header) == 176, len(header)
    if compression != 2:
        return bytes(header + records + rows)
    # zlib: header, data blocks, trailer
    head_len = len(header) + len(records)
    zheader_ofs = head_len
    blocks = []
    raw = bytes(rows)
    cut = []
    at = 0
    while at < len(raw):
        step = min(zlib_block, len(raw) - at)
        cut.append(raw[at:at + step])
        at += step
    if not cut:
        cut = [b""]
    comp = [zlib.compress(b, zlib_level) for b in cut]
    data_ofs = zheader_ofs + 24
    trailer_ofs = data_ofs + sum(len(c) for c in comp)
    trailer = struct.pack(e + "qqii", -100, 0, zlib_block, len(comp))
    uo, co = zheader_ofs + 24, data_ofs
    for u, c in zip(cut, comp):
        trailer += struct.pack(e + "qqii", uo, co, len(u), len(c))
        uo += len(u)
        co += len(c)
    zhead = struct.pack(e + "qqq", zheader_ofs, trailer_ofs, len(trailer))
    return bytes(header + records) + zhead + b"".join(comp) + trailer


# ------------------------------------------------------------------------------------------------ cells
def ts_text(ns):
    secs, frac = divmod(ns, 1000000000)
    when = dt.datetime(1970, 1, 1) + dt.timedelta(seconds=secs)
    text = when.strftime("%Y-%m-%d %H:%M:%S")
    if frac % 1000:
        return text + ".%09d" % frac
    if frac:
        return text + ".%06d" % (frac // 1000)
    return text


def cell_of(v, kind):
    if v is None or v is pd.NaT or (isinstance(v, float) and np.isnan(v)):
        return "NA"
    if kind == "f64":
        return repr(float(v))
    if kind == "timestamp":
        return ts_text(int(pd.Timestamp(v).as_unit("ns").value))
    if kind == "date":
        return v.isoformat()
    if kind == "time":
        return v.isoformat()
    return str(v)


def kind_of_series(col):
    if isinstance(col.dtype, pd.CategoricalDtype):
        return "category"
    if pd.api.types.is_datetime64_any_dtype(col.dtype):
        return "timestamp"
    if col.dtype == np.float64:
        return "f64"
    vals = [v for v in col.tolist() if not (v is None or (isinstance(v, float) and np.isnan(v)) or v is pd.NaT)]
    if vals and all(isinstance(v, dt.datetime) for v in vals):
        return "timestamp"
    if vals and all(isinstance(v, dt.date) for v in vals):
        return "date"
    if vals and all(isinstance(v, dt.time) for v in vals):
        return "time"
    return "text"


def empty_kind(fmt):
    base = "".join(ch for ch in fmt if ch.isalpha())
    if base in ("DATE", "ADATE", "EDATE", "SDATE", "JDATE"):
        return "date"
    if base in ("DATETIME", "YMDHMS"):
        return "timestamp"
    if base in ("TIME", "DTIME"):
        return "time"
    return None


def frame_lines(df, meta=None):
    lines = ["index="]
    for name in df.columns:
        col = df[name]
        kind = kind_of_series(col)
        if len(col) == 0 and meta is not None and kind == "text":
            kind = empty_kind(meta.original_variable_types.get(name, "")) or kind
        cells = [cell_of(v, kind) for v in col.tolist()]
        lines.append("%s[%s]:%s" % (name, kind, "|".join(cells)))
    return lines


def lines_for(path, columns=None, categoricals=True, user_missing=False, dates=True, offset=0, limit=0, encoding=None):
    df, meta = pyreadstat.read_sav(path, apply_value_formats=categoricals, usecols=list(columns) if columns else None, user_missing=user_missing,
                                   disable_datetime_conversion=not dates, row_offset=offset, row_limit=limit, encoding=encoding)
    return frame_lines(df, meta if len(df) == 0 else None)


def add(name, call, lines):
    CASES.append((name, call, lines, None))


def err(name, call, code):
    CASES.append((name, call, None, code))


def write(name, data):
    path = fx("in/" + name)
    with open(path, "wb") as f:
        f.write(data)
    return path


def opts_text(categoricals=True, user_missing=False, dates=True, columns=(), offset=0, limit=0, encoding=None):
    base = "spss_options(%s, %s, %s, %s, %d, %d)" % (str(categoricals).lower(), str(user_missing).lower(), str(dates).lower(), lst(columns), offset, limit)
    if encoding:
        return "spss_read_with_encoding(%s, %s)" % (base, g(encoding))
    return base


def case_read(name, path_rel, lines, **o):
    add(name, 'frame_read_spss_with("%s", %s)' % (path_rel, opts_text(**o)), lines)


# ------------------------------------------------------------------------------------------------ the cases
def secs(y, mo, d, h=0, mi=0, s=0, frac=0.0):
    return (dt.datetime(y, mo, d, h, mi, s) - dt.datetime(1582, 10, 14)).total_seconds() + frac


def oracle_case(name, data, fname=None, check_error=True, **o):
    """Writes the file, asks pyreadstat what it holds, and adds the case: the frame, or an error when pyreadstat fails."""
    path = write(fname or (name + ".sav"), data)
    r = "in/" + os.path.basename(path)
    try:
        lines = lines_for(path, columns=o.get("columns"), categoricals=o.get("categoricals", True), user_missing=o.get("user_missing", False),
                          dates=o.get("dates", True), offset=o.get("offset", 0), limit=o.get("limit", 0), encoding=o.get("encoding"))
    except Exception as exc:
        print("pyreadstat fails on %s: %s" % (name, str(exc)[:80]))
        err(name, 'frame_read_spss_with("%s", %s)' % (rel(r), opts_text(**o)), "E_FRAME_PARSE")
        return
    case_read(name, rel(r), lines, **o)


def base_vars(n=6):
    return [
        Var("ID", 0, [1, 2, 3, None, 5.5, -7][:n], "identifier", ("F", 8, 0)),
        Var("NAME", 12, ["ann", "bob lee", "", "  lead", "ünï", "x" * 12][:n], "the name", ("A", 12, 0)),
        Var("SCORE", 0, [10.25, None, 30.0, 40.5, 1e10, -0.5][:n], "score", ("F", 10, 2), missing=("discrete", [99.0])),
        Var("GRADE", 0, [1, 2, 3, 2, None, 1][:n], "grade", ("F", 2, 0)),
        Var("CITY", 6, ["OSLO", "ROME", "OSLO", "", "PARIS", "ROME"][:n], "city", ("A", 6, 0)),
        Var("WHEN", 0, [secs(2020, 1, 2), secs(1999, 12, 31), None, secs(1582, 10, 15), secs(2262, 4, 11), secs(1970, 1, 1)][:n], "date", ("DATE", 11, 0)),
        Var("STAMP", 0, [secs(2020, 1, 2, 3, 4, 5, 0.25), secs(1999, 12, 31, 23, 59, 59), None, secs(1970, 1, 1), secs(2001, 9, 9, 1, 46, 40, 0.123456), secs(1700, 1, 1, 12)][:n], "stamp", ("DATETIME", 22, 0)),
        Var("CLOCK", 0, [3661.0, 0.0, None, 86399.5, 43200.0, 1.0][:n], "clock", ("TIME", 10, 0)),
        Var("MONTH", 0, [secs(2020, 1, 1), secs(2020, 6, 1), None, secs(2019, 12, 1), secs(2021, 3, 1), secs(2020, 2, 1)][:n], "month", ("MOYR", 8, 0)),
    ]


BASE_LABELS = [([3], {1.0: "low", 2.0: "mid", 3.0: "high"}, False), ([4], {"OSLO": "Oslo", "ROME": "Roma"}, True)]


def main_cases():
    names = {}
    for comp in (0, 1, 2):
        for big in (False, True):
            tag = "c%d%s" % (comp, "b" if big else "l")
            data = craft_sav(base_vars(), 6, comp, big, value_label_sets=BASE_LABELS, file_label="a file", doc_lines=["first note", "second note"])
            oracle_case("base_" + tag, data)
            names[tag] = "base_" + tag + ".sav"
    oracle_case("base_raw_values", craft_sav(base_vars(), 6, 1, False, value_label_sets=BASE_LABELS), categoricals=False)
    oracle_case("base_nodates", craft_sav(base_vars(), 6, 0, False, value_label_sets=BASE_LABELS), fname="base_c0l.sav", dates=False)
    oracle_case("base_user_missing", craft_sav(base_vars(), 6, 0, False, value_label_sets=BASE_LABELS), fname="base_c0l.sav", user_missing=True)
    oracle_case("base_usecols", craft_sav(base_vars(), 6, 2, True, value_label_sets=BASE_LABELS), fname="base_c2b.sav", columns=["CITY", "ID", "STAMP"])
    oracle_case("base_usecols_raw", craft_sav(base_vars(), 6, 2, True, value_label_sets=BASE_LABELS), fname="base_c2b.sav", columns=["GRADE", "NAME"], categoricals=False)
    oracle_case("base_rows", craft_sav(base_vars(), 6, 1, False, value_label_sets=BASE_LABELS), fname="base_c1l.sav", offset=2, limit=3)
    oracle_case("base_rows_over", craft_sav(base_vars(), 6, 1, False, value_label_sets=BASE_LABELS), fname="base_c1l.sav", offset=9)
    # no rows
    oracle_case("zero_rows", craft_sav(base_vars(0), 0, 0, False, value_label_sets=BASE_LABELS))
    oracle_case("zero_rows_zlib", craft_sav(base_vars(0), 0, 2, False, value_label_sets=BASE_LABELS))
    oracle_case("zero_rows_bytecode", craft_sav(base_vars(0), 0, 1, True, value_label_sets=BASE_LABELS))
    # missing value definitions of every kind
    mv = [
        Var("D1", 0, [1, 2, 3, 99, None], "", ("F", 4, 0), missing=("discrete", [99.0])),
        Var("D3", 0, [1, 2, 3, 99, 98], "", ("F", 4, 0), missing=("discrete", [97.0, 98.0, 99.0])),
        Var("R", 0, [1, 5, 10, 11, 12], "", ("F", 4, 0), missing=("range", 5.0, 10.0)),
        Var("RD", 0, [1, 5, 10, 11, 12], "", ("F", 4, 0), missing=("range+discrete", 5.0, 10.0, 12.0)),
        Var("S", 8, ["a", "NA", "b", "", "NA"], "", ("A", 8, 0), missing=("discrete", ["NA"])),
        Var("HI", 0, [1, HIGHEST, LOWEST, 4, SYSMIS], "", ("F", 4, 0)),
    ]
    for comp in (0, 1):
        for um in (False, True):
            oracle_case("missing_c%d_%s" % (comp, "kept" if um else "nan"), craft_sav(mv, 5, comp, False), fname="missing_c%d.sav" % comp, user_missing=um)
    oracle_case("missing_labelled", craft_sav(mv, 5, 0, False, value_label_sets=[([0], {99.0: "unknown", 1.0: "one"}, False), ([4], {"NA": "not available", "a": "A"}, True)]),
                fname="missing_labelled.sav")
    oracle_case("missing_labelled_kept", craft_sav(mv, 5, 0, False, value_label_sets=[([0], {99.0: "unknown", 1.0: "one"}, False), ([4], {"NA": "not available", "a": "A"}, True)]),
                fname="missing_labelled.sav", user_missing=True)
    # strings: very long, empty, NUL, widths around the slot size
    sv = [
        Var("W1", 1, ["a", "b", "", "c", "d"], "", ("A", 1, 0)),
        Var("W7", 7, ["abcdefg", "a", "", " x", "x "], "", ("A", 7, 0)),
        Var("W8", 8, ["abcdefgh", "a", "", " x", "x "], "", ("A", 8, 0)),
        Var("W9", 9, ["abcdefghi", "a", "", " x", "x "], "", ("A", 9, 0)),
        Var("W255", 255, ["z" * 255, "a", "", "é" * 100, "x"], "", ("A", 255, 0)),
        Var("W256", 256, ["y" * 256, "a", "", "é" * 100, "x"], "", ("A", 256, 0)),
        Var("W600", 600, ["q" * 600, "a" * 300, "", "é" * 250, "tail"], "", ("A", 600, 0)),
        Var("W1000", 1000, ["k" * 1000, "", "m" * 509, "n" * 510, "o" * 511], "", ("A", 1000, 0)),
    ]
    for comp in (0, 1, 2):
        oracle_case("strings_c%d" % comp, craft_sav(sv, 5, comp, comp == 1), fname="strings_c%d.sav" % comp)
    oracle_case("string_nul", craft_sav([Var("T", 8, ["a\0b", "\0", "ab", "a\0", "\0\0z"], "", ("A", 8, 0))], 5, 0, False))
    # names
    nv = [Var("SHORT", 0, [1, 2, 3], "", ("F", 4, 0), longname="a_rather_long_variable_name_beyond_eight"),
          Var("OTHER", 0, [4, 5, 6], "", ("F", 4, 0), longname="Second Name é"),
          Var("DUP", 0, [7, 8, 9], "", ("F", 4, 0), longname="same"),
          Var("DUP2", 0, [1, 1, 1], "", ("F", 4, 0), longname="same")]
    oracle_case("long_names", craft_sav(nv, 3, 0, False))
    oracle_case("long_names_ignored", craft_sav(nv, 3, 0, False, long_names=False))
    oracle_case("long_names_usecols", craft_sav(nv, 3, 1, True), fname="long_names_b.sav", columns=["same", "Second Name é"])
    # shared label set, value labels with unlabelled values, labels on a date
    lv = [Var("A", 0, [1, 2, 3, 4, None], "", ("F", 2, 0)), Var("B", 0, [3, 3, 1, 9, 2], "", ("F", 2, 0)), Var("C", 0, [5, 1, 1, 2, 2], "", ("F", 2, 0))]
    oracle_case("labels_shared", craft_sav(lv, 5, 0, False, value_label_sets=[([0, 1], {1.0: "one", 2.0: "two", 3.0: "three"}, False), ([2], {5.0: "five", 1.0: "uno"}, False)]))
    oracle_case("labels_shared_raw", craft_sav(lv, 5, 0, False, value_label_sets=[([0, 1], {1.0: "one", 2.0: "two", 3.0: "three"}, False)]), fname="labels_shared_raw.sav", categoricals=False)
    oracle_case("labels_text_sorted", craft_sav(lv, 5, 0, False, value_label_sets=[([0], {1.0: "zebra", 2.0: "Apple", 3.0: "apple", 4.0: "éclair"}, False)]))
    oracle_case("labels_on_date", craft_sav([Var("D", 0, [secs(2020, 1, 1), secs(2020, 1, 2)], "", ("DATE", 11, 0))], 2, 0, False,
                                             value_label_sets=[([0], {secs(2020, 1, 1): "new year"}, False)]))
    oracle_case("labels_long_string", craft_sav([Var("L", 20, ["a", "b", "", "c", "a"], "", ("A", 20, 0))], 5, 0, False, value_label_sets=[([0], {"a": "alpha", "": "none"}, True)]))
    # formats that read as dates, times and plain numbers
    fv = []
    cells = [secs(2020, 1, 2, 3, 4, 5), None, secs(1900, 1, 1), secs(1971, 1, 1)]
    for nm in ("DATE", "ADATE", "EDATE", "SDATE", "JDATE", "DATETIME", "YMDHMS", "TIME", "DTIME", "WKDAY", "MONTH", "MOYR", "QYR", "WKYR", "MTIME", "F", "COMMA", "DOLLAR", "PCT", "E", "N", "Z"):
        fv.append(Var(nm, 0, cells if nm not in ("TIME", "DTIME", "MTIME") else [3661.5, None, 90000.0, 0.0], "", (nm, 10, 2 if nm in ("COMMA", "DOLLAR", "PCT", "F") else 0)))
    for comp in (0, 2):
        oracle_case("formats_c%d" % comp, craft_sav(fv, 4, comp, False), fname="formats_c%d.sav" % comp)
        oracle_case("formats_c%d_nodates" % comp, craft_sav(fv, 4, comp, False), fname="formats_c%d.sav" % comp, dates=False)
    # numbers: extremes, integers beyond 2**53 (kept as floats), tiny, denormal
    xv = [Var("X", 0, [1e300, -1e300, 5e-324, 2.0 ** 53 + 2, 1.5, 0.1, -0.0, 123456789.123456789], "", ("F", 8, 2))]
    oracle_case("numbers", craft_sav(xv, 8, 0, False))
    oracle_case("numbers_big_endian", craft_sav(xv, 8, 2, True), fname="numbers_b.sav")
    # many rows and columns (bytecode runs: repeated small ints, spaces, literals)
    rows = 1000
    mv2 = [Var("N%d" % i, 0, [(r * (i + 1)) % 120 - 10 if (r + i) % 13 else None for r in range(rows)], "", ("F", 4, 0)) for i in range(5)]
    mv2.append(Var("F", 0, [r * 0.37 for r in range(rows)], "", ("F", 8, 2)))
    mv2.append(Var("S", 20, ["row%d" % (r % 17) if r % 5 else "" for r in range(rows)], "", ("A", 20, 0)))
    for comp in (0, 1, 2):
        oracle_case("many_rows_c%d" % comp, craft_sav(mv2, rows, comp, False, zlib_block=2000), fname="many_rows_c%d.sav" % comp)
    # zlib with many blocks, level 0 and 9, and a block size equal to the data
    oracle_case("zlib_blocks_tiny", craft_sav(mv2, rows, 2, True, zlib_block=512), fname="zlib_tiny.sav")
    oracle_case("zlib_level0", craft_sav(mv2, rows, 2, False, zlib_level=0, zlib_block=5000), fname="zlib_l0.sav")
    oracle_case("zlib_level9", craft_sav(mv2, rows, 2, False, zlib_level=9), fname="zlib_l9.sav")
    # the number of cases
    bv = [Var("A", 0, [1, 2, 3, 4], "", ("F", 2, 0))]
    oracle_case("ncases_unknown_plain", craft_sav(bv, 4, 0, False, ncases_known=False, ext_ncases=False))
    oracle_case("ncases_unknown_bytecode", craft_sav(bv, 4, 1, False, ncases_known=False, ext_ncases=False))
    oracle_case("ncases_extension_only", craft_sav(bv, 4, 0, False, ncases_known=False))
    oracle_case("ncases_header_wins", craft_sav(bv, 4, 0, False, ncases_header=3))
    oracle_case("ncases_too_many", craft_sav(bv, 4, 0, False, ncases_header=9))
    oracle_case("ncases_too_many_bytecode", craft_sav(bv, 4, 1, False, ncases_header=9))
    # weight variable and encodings
    wv = [Var("W", 0, [1, 2, 1], "", ("F", 2, 0)), Var("V", 0, [4, 5, 6], "", ("F", 2, 0))]
    oracle_case("weight", craft_sav(wv, 3, 0, False, weight=0))
    ev = [Var("T", 12, ["caf\xe9", "na\xefve", "\xdf", "", "\u20ac"], "l\xe9ger", ("A", 12, 0))]
    oracle_case("encoding_1252", craft_sav([Var("T", 12, ["caf\xe9", "na\xefve", "\xdf", "", "x"], "l\xe9ger", ("A", 12, 0))], 5, 0, False, encoding_code=1252, encoding_name="windows-1252"))
    oracle_case("encoding_1252_nameless", craft_sav([Var("T", 12, ["caf\xe9", "na\xefve", "\xdf", "", "x"], "", ("A", 12, 0))], 5, 0, False, encoding_code=1252, encoding_name=""))
    oracle_case("encoding_utf8_nameless", craft_sav(ev, 5, 0, False, encoding_code=65001, encoding_name=""))
    oracle_case("encoding_1251", craft_sav([Var("T", 12, ["\u043f\u0440\u0438\u0432\u0435\u0442", "\u043c\u0438\u0440", "", "x", "y"], "", ("A", 12, 0))], 5, 0, False, encoding_code=1251, encoding_name="windows-1251"))
    oracle_case("encoding_932", craft_sav([Var("T", 12, ["\u3053\u3093\u306b\u3061\u306f", "x", "", "y", "z"], "", ("A", 12, 0))], 5, 0, False, encoding_code=932, encoding_name="CP932"))
    oracle_case("encoding_latin1_name", craft_sav([Var("T", 12, ["caf\xe9", "x", "", "y", "z"], "", ("A", 12, 0))], 5, 0, False, encoding_code=28591, encoding_name="ISO-8859-1"))
    # the encoding the caller names
    t1252 = craft_sav([Var("T", 12, ["caf\xe9", "na\xefve", "\u20ac", "", "x"], "l\xe9ger", ("A", 12, 0))], 5, 0, False, encoding_code=1252, encoding_name="windows-1252")
    oracle_case("encoding_option_latin1", t1252, fname="enc_opt_1252.sav", encoding="iso-8859-1")
    oracle_case("encoding_option_same", t1252, fname="enc_opt_1252.sav", encoding="windows-1252")
    oracle_case("encoding_option_cp1250", t1252, fname="enc_opt_1252.sav", encoding="cp1250")
    oracle_case("encoding_option_utf8_invalid", t1252, fname="enc_opt_1252.sav", encoding="utf-8")
    oracle_case("encoding_option_on_utf8", craft_sav(ev, 5, 0, False), fname="enc_opt_utf8.sav", encoding="iso-8859-1")
    oracle_case("encoding_option_nameless", craft_sav([Var("T", 12, ["caf\xe9", "x", "", "y", "z"], "", ("A", 12, 0))], 5, 0, False, encoding_code=1252, encoding_name=""), fname="enc_opt_nameless.sav", encoding="iso-8859-15")
    err("encoding_option_unknown", 'frame_read_spss_with("%s", %s)' % (rel("in/enc_opt_1252.sav"), opts_text(encoding="no-such-encoding")), "E_FRAME_FORMAT")
    # file written by pyreadstat itself
    df = pd.DataFrame({"i": [1, 2, 3, 4], "f": [1.5, None, 3.5, 4.5], "s": ["a", "bb", "", "dddd"], "d": [dt.date(2020, 1, 1), dt.date(2021, 2, 3), None, dt.date(1999, 12, 31)],
                       "t": pd.to_datetime(["2020-01-01 10:00:00", "2021-02-03 11:12:13", None, "1999-12-31 23:59:59"])})
    for label, kw in (("plain", {}), ("rowcompress", {"compress": False}), ("zsav", {"compress": True})):
        path = fx("in/pyreadstat_%s.%s" % (label, "zsav" if label == "zsav" else "sav"))
        pyreadstat.write_sav(df, path, column_labels=["I", "F", "S", "D", "T"], variable_value_labels={"i": {1: "one", 2: "two"}}, **kw)
        r = "in/" + os.path.basename(path)
        case_read("pyreadstat_" + label, rel(r), lines_for(path))
        case_read("pyreadstat_%s_raw" % label, rel(r), lines_for(path, categoricals=False), categoricals=False)
    # an extension this reader skips, and a record of ours it must walk past
    skip = struct.pack("<iiii", 7, 99, 1, 5) + b"hello"
    oracle_case("unknown_extension", craft_sav(bv, 4, 0, False, extra_ext=[skip]))


def meta_lines(path, columns=None, categoricals=True, user_missing=False, dates=True, offset=0, limit=0, encoding=None):
    import json
    df, m = pyreadstat.read_sav(path, apply_value_formats=categoricals, usecols=list(columns) if columns else None, user_missing=user_missing,
                                disable_datetime_conversion=not dates, row_offset=offset, row_limit=limit, encoding=encoding)
    out = []
    for key in sorted(m.__dict__):
        if key in ("original_variable_informats",):
            continue
        value = m.__dict__[key]
        if hasattr(value, "isoformat"):
            value = value.isoformat()
        out.append("%s=%s" % (key, json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False, default=str)))
    return out


def meta_case(name, path_rel, fname, **o):
    path = fx("in/" + fname)
    CASES.append((name, 'frame_read_spss_with("%s", %s)' % (rel("in/" + fname), opts_text(**o)), meta_lines(path, columns=o.get("columns"), categoricals=o.get("categoricals", True),
                  user_missing=o.get("user_missing", False), dates=o.get("dates", True), offset=o.get("offset", 0), limit=o.get("limit", 0), encoding=o.get("encoding")), "meta"))


def meta_cases():
    for fname in ("base_c0l.sav", "base_c2b.sav", "strings_c1.sav", "long_names_b.sav", "labels_shared.sav", "missing_c0.sav", "missing_labelled.sav", "formats_c0.sav", "weight.sav", "zero_rows.sav",
                  "encoding_1252.sav", "encoding_1252_nameless.sav", "encoding_utf8_nameless.sav", "encoding_1251.sav", "encoding_latin1_name.sav", "pyreadstat_plain.sav", "pyreadstat_zsav.zsav"):
        if not os.path.exists(fx("in/" + fname)):
            print("no file for the metadata case", fname)
            continue
        meta_case("meta_" + fname.replace(".", "_"), None, fname)
        meta_case("meta_" + fname.replace(".", "_") + "_kept", None, fname, user_missing=True)
    meta_case("meta_usecols", None, "base_c2b.sav", columns=["CITY", "ID", "STAMP"])
    meta_case("meta_rows", None, "base_c1l.sav", offset=2, limit=3)
    meta_case("meta_encoding_option", None, "enc_opt_1252.sav", encoding="cp1250")
    meta_case("meta_encoding_option_nameless", None, "enc_opt_nameless.sav", encoding="iso-8859-15")
    path = write("nodisplay.sav", craft_sav([Var("A", 0, [1, 2], "lab a", ("F", 4, 0)), Var("B", 600, ["x", "y"], "", ("A", 255, 0)), Var("C", 0, [1, 2], "", ("MONTH", 8, 0))], 2, 0, False, display=False, doc_lines=["a note"], file_label="a label"))
    meta_case("meta_no_display", None, "nodisplay.sav")

    # multiple-response sets
    def ext(sub, text):
        data = text.encode("utf-8")
        return struct.pack("<iiii", 7, sub, 1, len(data)) + data
    mr = [("c", [(7, "$SET1=C 5 hello A B C\n")]), ("c_empty_label", [(7, "$SET1=C 0  A B C\n")]),
          ("d", [(7, "$SET2=D1 1 6 a lab A B\n")]), ("d_two_digits", [(7, "$SET2=D2 10 5 label A B C\n")]), ("d_text_value", [(7, "$S2=D1 Y 0  A B\n")]),
          ("d_negative", [(7, "$S2=D2 -1 0  A B\n")]), ("two", [(7, "$S1=C 0  A B\n$S2=D1 1 0  B C\n")]), ("e_stops", [(7, "$S3=E 1 1 1 lbl A B\n$S1=C 0  A B\n")]),
          ("e_after", [(7, "$S1=C 0  A B\n$S3=E 1 1 1 lbl A B\n")]), ("unknown_variable", [(7, "$S2=C 0  A Zz\n")]), ("lowercase", [(7, "$S2=C 0  a b\n")]),
          ("no_dollar", [(7, "S2=C 0  A B\n")]), ("no_newline", [(7, "$S2=C 0  A B")]), ("both_records", [(7, "$S1=C 0  A B\n"), (19, "$S1=C 0  A B C\n")]),
          ("both_other_set", [(7, "$S1=C 0  A B\n"), (19, "$S2=C 0  B C\n")]), ("empty", [(7, "")]), ("label_with_space", [(7, "$S1=C 3 a b A B\n")]),
          ("label_too_long", [(7, "$S1=C 50 a b A B\n")]), ("crlf", [(7, "$S1=C 0  A B\r\n$S2=C 0  B C\r\n")]), ("blank_line", [(7, "$S1=C 0  A B\n\n$S2=C 0  B C\n")]),
          ("many_spaces", [(7, "$S1=C 0  A  B\n")]), ("utf8_label", [(7, "$S1=C 3 \u00e9x A B\n")]), ("same_name", [(7, "$S1=C 0  A B\n$S1=D1 1 0  A B\n")])]
    for name, records in mr:
        fname = "mr_%s.sav" % name
        write(fname, craft_sav([Var("A", 0, [1, 2], "", ("F", 4, 0)), Var("B", 0, [1, 2], "", ("F", 4, 0)), Var("C", 0, [1, 2], "", ("F", 4, 0))], 2, 0, False,
                               extra_ext=[ext(sub, text) for sub, text in records]))
        meta_case("meta_mr_" + name, None, fname)
    for year in ("70", "99", "00", "20"):
        write("year%s.sav" % year, craft_sav([Var("A", 0, [1], "", ("F", 4, 0))], 1, 0, False, creation=("05 Feb " + year, "23:59:58")))
        meta_case("meta_year" + year, None, "year%s.sav" % year)


def error_cases():
    err("error_empty", 'frame_read_spss_bytes(bytes_from_ints([]))', "E_FRAME_FORMAT")
    err("error_text_file", 'frame_read_spss_bytes(bytes_from_text("this is not an SPSS file at all, only text, " + "x"))', "E_FRAME_FORMAT")
    err("error_missing_file", 'frame_read_spss("%s")' % rel("in/nothing.sav"), "R_FILE_NOT_FOUND")
    good = craft_sav(base_vars(), 6, 0, False, value_label_sets=BASE_LABELS)
    for label, at, value, code in (("compression", 72, 7, "E_FRAME_FORMAT"), ("layout", 64, 9, "E_FRAME_FORMAT"), ("record", 176, 5, "E_FRAME_PARSE")):
        bad = bytearray(good)
        struct.pack_into("<i", bad, at, value)
        name = "in/error_%s.sav" % label
        write(os.path.basename(name), bytes(bad))
        err("error_" + label, 'frame_read_spss("%s")' % rel(name), code)
    write("error_truncated_header.sav", good[:100])
    err("error_truncated_header", 'frame_read_spss("%s")' % rel("in/error_truncated_header.sav"), "E_FRAME_PARSE")
    write("error_zsav_flag.sav", b"$FL3" + good[4:])
    err("error_zsav_flag", 'frame_read_spss("%s")' % rel("in/error_zsav_flag.sav"), "E_FRAME_FORMAT")
    err("error_columns_unknown", 'frame_read_spss_with("%s", %s)' % (rel("in/base_c0l.sav"), opts_text(columns=["NOTHING"])), "E_FRAME_COLUMN")


def damaged_cases():
    """Truncation at many lengths and byte flips from a fixed seed, on files of every layout: each call must come back."""
    for label, name, cuts, flips in (("plain", "in/base_c0l.sav", 300, 300), ("bytecode_big", "in/base_c1b.sav", 300, 300), ("zlib", "in/base_c2l.sav", 300, 300),
                                     ("strings", "in/strings_c1.sav", 300, 200), ("long_names", "in/long_names_b.sav", 200, 150), ("labels", "in/labels_shared.sav", 200, 150),
                                     ("pyreadstat_zsav", "in/pyreadstat_zsav.zsav", 200, 200)):
        CASES.append(("damaged_truncated_" + label, 'damage_truncations("%s", %d)' % (rel(name), cuts), None, "count"))
        CASES.append(("damaged_flipped_" + label, 'damage_flips("%s", %d, 20261219)' % (rel(name), flips), None, "count"))


def extension_damage_cases():
    """Hand-built extension records (type 7) with counts and lengths that do not agree, sizes at the edges of the integers, and
    contents that are not what their subtype says. Each file must come back (a frame or an error), never stop the program."""
    big = 2 ** 31 - 1
    junk = bytes(range(256))
    shapes = []
    for size, count, data in ((0, 0, b""), (0, 5, b""), (0, big, b""), (1, 0, b""), (1, big, b"x" * 16), (4, -1, b""), (-1, 4, b"x" * 16), (-1, -1, b""),
                              (big, 2, b"x" * 16), (big, big, b"x" * 16), (8, big, b"x" * 64), (2 ** 30, 4, b"x" * 8), (3, 3, b"x" * 9), (1, 8, b"x" * 3),
                              (4, 8, junk[:32]), (8, 3, junk[:24]), (4, 8, b"\xff" * 32), (8, 2, b"\xff" * 16), (8, 2, b"\x7f\xf0" + b"\0" * 14), (8, 3, b"\x7f\xf8" + b"\0" * 22),
                              (1, 100, b"a" * 100), (1, 100, b"a" * 10), (1, 4, b"\xff\xfe\xfd\xfc")):
        shapes.append((size, count, data))
    members = []
    base_vars_list = [Var("A", 0, [1, 2], "", ("F", 4, 0)), Var("B", 0, [1, 2], "", ("F", 4, 0)), Var("S", 12, ["x", "y"], "", ("A", 12, 0))]
    for sub in (3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 99, 2 ** 31 - 1, -1):
        for size, count, data in shapes:
            record = struct.pack("<iiii", 7, sub, size, count) + data
            members.append(craft_sav(base_vars_list, 2, 0, False, extra_ext=[record]))
    # contents of the subtypes this reader understands, with the counts right and the values wrong
    texts = {13: ["A=", "=B", "A=B=C", "\t", "A=" + "x" * 100, "A=B\tA=C", "ZZ=Q", "A=\0", "S=" + "y" * 70000],
             14: ["S=0\0\t", "S=99999999999\0\t", "S=-5\0\t", "S=300\0\t", "S=abc\0\t", "S=65535\0\tA=32767\0\t", "\0\t", "S=256"],
             7: ["$S1=C 99999999999 label A B\n", "$S1=D1 99999999999 0 label A\n", "$S1=E 1 1 1 lbl\n", "$=C 0  A\n", "$S1=C 0\n", "$S1=C\n", "$S1=D2 1 99999999999999999999 x A\n"],
             20: ["", "UTF-8", "x" * 5000, "1252", "windows-1252\0", "\xff\xfe"],
             21: ["", "\0" * 40, "A" * 40],
             22: ["", "\0" * 40]}
    for sub, items in texts.items():
        for item in items:
            data = item.encode("utf-8", "surrogateescape") if isinstance(item, str) else item
            members.append(craft_sav(base_vars_list, 2, 0, False, extra_ext=[struct.pack("<iiii", 7, sub, 1, len(data)) + data]))
    # integer, float and display records of the right shape with extreme numbers
    for sub, size, vals in ((3, 4, [-1, 0, 0, 0, 0, 0, 0, 0]), (3, 4, [big] * 8), (3, 4, [-big - 1] * 8), (4, 8, None), (11, 4, [0] * 3), (11, 4, [big] * 9), (11, 4, [-1] * 9),
                            (16, 8, [-1, -1]), (16, 8, [2 ** 62, 2 ** 62])):
        if vals is None:
            data = struct.pack("<ddd", float("nan"), float("inf"), -float("inf"))
            record = struct.pack("<iiii", 7, sub, size, 3) + data
        elif size == 8:
            data = struct.pack("<%dq" % len(vals), *vals)
            record = struct.pack("<iiii", 7, sub, size, len(vals)) + data
        else:
            data = struct.pack("<%di" % len(vals), *vals)
            record = struct.pack("<iiii", 7, sub, size, len(vals)) + data
        members.append(craft_sav(base_vars_list, 2, 0, False, extra_ext=[record]))
    # a bias in the header that is not a number (bytecode values are the code less the bias), and the other floats of the header
    for value in (float("nan"), float("inf"), -float("inf"), 1e308, -1e308, 5e-324, 100.0, 0.5):
        for compression in (1, 0):
            for big_order in (False, True):
                member = bytearray(craft_sav(base_vars_list, 2, compression, big_order))
                struct.pack_into((">" if big_order else "<") + "d", member, 84, value)
                members.append(bytes(member))
    # a long-name table that names variables that do not exist, and two records of one subtype
    members.append(craft_sav(base_vars_list, 2, 0, False, extra_ext=[struct.pack("<iiii", 7, 13, 1, 9) + b"ZZZ=Longer", struct.pack("<iiii", 7, 13, 1, 9) + b"ZZZ=Longer"]))
    bundle = struct.pack("<i", len(members)) + b"".join(struct.pack("<i", len(m)) + m for m in members)
    write("ext_damage.bundle", bundle)
    CASES.append(("damaged_extension_records", 'damage_bundle("%s")' % rel("in/ext_damage.bundle"), None, "count"))


def emit():
    header = open(os.path.join(HERE, "spss_tests_header.gu")).read().split("\n")
    out = list(header)
    for name, call, lines, code in CASES:
        out.append("")
        out.append("fn test_%s() -> Unit:" % name)
        if code == "count":
            out.append("    assert(%s > 0)" % call)
        elif code == "meta":
            out.append("    expect_meta(%s, %s, %s)" % (g(name), call, lst(lines)))
        elif code is not None:
            out.append("    expect_code(%s, %s, %s)" % (g(name), call, g(code)))
        else:
            out.append("    expect(%s, %s, %s)" % (g(name), call, lst(lines)))
    open(os.path.join(PKG, "tests_spss.gu"), "w").write("\n".join(out) + "\n")
    print(len(CASES), "cases")


def real_cases():
    """Files other projects wrote (fixtures/binary/spss/real/README.md): the frame and the metadata pyreadstat returns for each."""
    base = os.path.join(FIX, "real")
    for fname in sorted(os.listdir(base)):
        if not fname.endswith(".sav"):
            continue
        path = os.path.join(base, fname)
        label = "real_" + fname.replace(".", "_").replace("-", "_")
        rel_path = "fixtures/binary/spss/real/" + fname
        for user_missing in (False, True):
            tag = "_kept" if user_missing else ""
            o = dict(user_missing=user_missing)
            CASES.append((label + tag, 'frame_read_spss_with("%s", %s)' % (rel_path, opts_text(**o)), lines_for(path, user_missing=user_missing), None))
            CASES.append((label + tag + "_meta", 'frame_read_spss_with("%s", %s)' % (rel_path, opts_text(**o)), meta_lines(path, user_missing=user_missing), "meta"))


def nonfinite_cases():
    """pandas gives NaN and infinity as they are; here a NaN is a missing value and an infinity is an error (a frame holds none)."""
    nan = float("nan")
    inf = float("inf")
    for comp in (0, 1):
        tag = "c%d" % comp
        okay = [Var("OK", 0, [1.0, 2.0, 3.0, 4.0], "ok", ("F", 8, 2)), Var("D", 0, [1.5, nan, 2.5, -nan if False else nan], "d", ("F", 8, 2))]
        oracle_case("nonfinite_nan_" + tag, craft_sav(okay, 4, comp, False))
        for word, value in (("inf", inf), ("ninf", -inf)):
            both = [Var("OK", 0, [1.0, 2.0, 3.0, 4.0], "ok", ("F", 8, 2)), Var("D", 0, [1.5, nan, value, 2.5], "d", ("F", 8, 2))]
            data = craft_sav(both, 4, comp, False)
            write("nonfinite_%s_%s.sav" % (word, tag), data)
            err("nonfinite_%s_%s" % (word, tag), 'frame_read_spss("%s")' % rel("in/nonfinite_%s_%s.sav" % (word, tag)), "E_FRAME_PARSE")
            oracle_case("nonfinite_%s_%s_other_column" % (word, tag), data, fname="nonfinite_%s_%s.sav" % (word, tag), columns=["OK"])


def main():
    main_cases()
    meta_cases()
    real_cases()
    nonfinite_cases()
    error_cases()
    damaged_cases()
    extension_damage_cases()
    emit()


if __name__ == "__main__":
    main()

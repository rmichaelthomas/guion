"""Stata `.dta` files read and written by `frames` against pandas 3.1.1.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_stata.py

Builds the fixtures under packages/frames/fixtures/binary/stata: files pandas writes (formats 114, 117, 118 and 119 in
both byte orders) and files this script lays out by hand, byte by byte, for every older format pandas reads (102, 103,
104, 105, 108, 110, 111, 113, 114, 115) and for the corners Stata itself writes (every missing-value code, strL with
binary content, labels of every kind). It writes packages/frames/tests_stata.gu: one Guion test for each case. The
expected lines are what pandas' `read_stata` holds for each file, as `name[kind]:cell|cell`; where pandas turns integers
with a missing value into floats the cell is the integer and the kind the variable's own (`i8`, `i16`, `i32`).
`verify_stata.py` checks the files Guion writes against pandas' `to_stata`, byte for byte.
"""

import datetime as dt
import io
import os
import struct
import warnings

import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.ipc as ipc

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
PKG = os.path.join(ROOT, "packages", "frames")
FIX = os.path.join(PKG, "fixtures", "binary", "stata")
os.makedirs(os.path.join(FIX, "in"), exist_ok=True)
os.makedirs(os.path.join(FIX, "out"), exist_ok=True)
CASES = []
STAMP = dt.datetime(2020, 1, 2, 3, 4)


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t") + '"'


def lst(items):
    return "[" + ", ".join(g(x) for x in items) + "]"


def fx(name):
    return os.path.join(FIX, name)


def rel(name):
    return "fixtures/binary/stata/" + name


# ------------------------------------------------------------------------------------------------ cells
PER_NS = 1


def ts_text(ns):
    secs, frac = divmod(ns, 1000000000)
    when = dt.datetime(1970, 1, 1) + dt.timedelta(seconds=secs)
    text = when.strftime("%Y-%m-%d %H:%M:%S")
    if frac % 1000:
        return text + ".%09d" % frac
    if frac:
        return text + ".%06d" % (frac // 1000)
    return text


INT_KIND = {"b": "i8", "h": "i16", "l": "i32", "f": "f32", "d": "f64"}


def stata_kinds(path):
    """The variable types of the file as the kinds `frames` gives them (strL reads as text)."""
    with pd.io.stata.StataReader(path) as r:
        r._ensure_open()
        out = []
        for t in r._typlist:
            if isinstance(t, int):
                out.append("text")
            elif t == "Q":
                out.append("text")
            else:
                out.append(INT_KIND[t])
        return out, r._fmtlist, list(r._varlist)


def cell(v, kind):
    if isinstance(v, str):
        return v
    if v is None or (isinstance(v, float) and np.isnan(v)) or v is pd.NaT or v is pd.NA:
        return "NA"
    if isinstance(v, pd.Timestamp):
        return ts_text(int(v.as_unit("ns").value))
    if kind == "f32":
        return str(np.float32(v))
    if kind == "f64":
        return repr(float(v))
    if kind in ("i8", "i16", "i32", "i64"):
        return str(int(v))
    return str(v)


def dump(df, kinds=None, index_name=None):
    """Lines like the Guion test header makes: `index=` and one `name[kind]:cells` for each column."""
    lines = ["index=" + (index_name or "")]
    for i, name in enumerate(df.columns):
        col = df[name]
        if isinstance(col.dtype, pd.CategoricalDtype):
            kind = "category"
            cells = ["NA" if pd.isna(v) else str(v) for v in col.tolist()]
        elif pd.api.types.is_datetime64_any_dtype(col.dtype):
            kind = "timestamp"
            cells = [cell(v, kind) for v in col.tolist()]
        else:
            kind = kinds[i] if kinds else None
            if kind is None:
                kind = {"int8": "i8", "int16": "i16", "int32": "i32", "int64": "i64", "float32": "f32", "float64": "f64"}.get(str(col.dtype), "text")
            if kind == "i64" and str(col.dtype) in ("float64",):
                kind = "f64"
            cells = [cell(v, kind) for v in col.tolist()]
        lines.append("%s[%s]:%s" % (name, kind, "|".join(cells)))
    return lines


def read(path, **kw):
    return pd.read_stata(path, **kw)


def add(name, call, lines):
    CASES.append((name, call, lines, None))


def err(name, call, code):
    CASES.append((name, call, None, code))


def flags_text(flags, columns=(), index=""):
    return "%s, %s, %s" % (lst(flags), lst(columns), g(index))


# ------------------------------------------------------------------------------------------------ crafted old files
def pad(data, n):
    data = data[:n]
    return data + b"\0" * (n - len(data))


MISSING = {"b": 101, "h": 32741, "l": 2147483621}


def miss_value(t, k, version):
    """The k-th missing code of type `t` ('.' is 0, '.a' is 1, ...) as the number stored."""
    if version <= 111:
        assert k == 0
        return {"b": 127, "h": 32767, "l": 2147483647, "f": struct.unpack("<f", struct.pack("<I", 0x7f000000))[0],
                "d": struct.unpack("<d", struct.pack("<Q", 0x7fe0000000000000))[0]}[t]
    if t in MISSING:
        return MISSING[t] + k
    if t == "f":
        return struct.unpack("<f", struct.pack("<I", 0x7f000000 + (k << 11)))[0]
    return struct.unpack("<d", struct.pack("<Q", 0x7fe0000000000000 + (k << 40)))[0]


class V:
    def __init__(self, name, typ, values, fmt=None, lbl="", label=""):
        self.name, self.typ, self.values, self.lbl, self.label = name, typ, values, lbl, label
        self.fmt = fmt or {"b": "%8.0g", "h": "%8.0g", "l": "%12.0g", "f": "%9.0g", "d": "%10.0g"}.get(typ, "%9s")


def pack_num(t, v, big, version):
    e = ">" if big else "<"
    if isinstance(v, tuple):  # ("miss", k)
        v = miss_value(t, v[1], version)
    if v is None:
        v = miss_value(t, 0, version)
    code = {"b": "b", "h": "h", "l": "i", "f": "f", "d": "d"}[t]
    return struct.pack(e + code, v)


def craft_old(version, big, variables, data_label="", labels=None, stamp="02 Jan 2020 03:04", expansion=True):
    """A `.dta` of format 102 to 115 laid out by hand (the layout `pandas.io.stata.StataReader._read_old_header` reads)."""
    e = ">" if big else "<"
    nobs = len(variables[0].values)
    nvar = len(variables)
    out = bytearray([version, 1 if big else 2, 1, 0])
    out += struct.pack(e + "H", nvar)
    out += struct.pack(e + ("H" if version == 102 else "I"), nobs)
    out += pad(data_label.encode("latin-1"), 32 if version <= 105 else 81)
    if version >= 105:
        out += pad(stamp.encode(), 18)
    types = bytearray()
    for v in variables:
        if isinstance(v.typ, int):
            types.append(v.typ + (127 if version < 111 else 0))
        elif version < 111:
            types.append({"b": 98, "h": 105, "l": 108, "f": 102, "d": 100}[v.typ])
        else:
            types.append({"b": 251, "h": 252, "l": 253, "f": 254, "d": 255}[v.typ])
    out += types
    nw = 9 if version <= 108 else 33
    for v in variables:
        out += pad(v.name.encode("latin-1"), nw)
    out += b"\0" * (2 * (nvar + 1))
    fw = 7 if version <= 104 else (12 if version <= 113 else 49)
    for v in variables:
        out += pad(v.fmt.encode(), fw)
    for v in variables:
        out += pad(v.lbl.encode(), 9 if version <= 108 else 33)
    lw = 32 if version <= 105 else 81
    for v in variables:
        out += pad(v.label.encode("latin-1"), lw)
    if version > 104:
        # one expansion field that has to be skipped, then the terminator
        if expansion:
            out += bytes([1]) + struct.pack(e + ("h" if version <= 108 else "i"), 3) + b"abc"
        out += bytes([0]) + struct.pack(e + ("h" if version <= 108 else "i"), 0)
    for r in range(nobs):
        for v in variables:
            x = v.values[r]
            if isinstance(v.typ, int):
                out += pad(("" if x is None else x).encode("latin-1"), v.typ)
            else:
                out += pack_num(v.typ, x, big, version)
    for name, table in (labels or {}).items():
        items = sorted(table.items())
        if version <= 105:
            out += struct.pack(e + "H", len(items)) + pad(name.encode(), 9) + b"\0"
            out += b"".join(struct.pack(e + "h", k) for k, _ in items)
            out += b"".join(pad(t.encode("latin-1"), 8) for _, t in items)
        else:
            texts = b"".join(t.encode("latin-1") + b"\0" for _, t in items)
            offs, at = [], 0
            for _, t in items:
                offs.append(at)
                at += len(t.encode("latin-1")) + 1
            body = struct.pack(e + "ii", len(items), len(texts))
            body += b"".join(struct.pack(e + "i", o) for o in offs) + b"".join(struct.pack(e + "i", k) for k, _ in items) + texts
            out += struct.pack(e + "i", len(body))
            out += pad(name.encode(), 9 if version == 108 else 33) + b"\0\0\0" + body
    return bytes(out)


def craft_new(version, big, variables, data_label="", labels=None, stamp="02 Jan 2020 03:04"):
    """A format 117, 118 or 119 file laid out by hand, tags and all. A strL variable's values are str, bytes or None (empty)."""
    e = ">" if big else "<"
    utf8 = version >= 118
    enc = "utf-8" if utf8 else "latin-1"
    nobs = len(variables[0].values)
    nvar = len(variables)
    tag = lambda t, b: b"<" + t.encode() + b">" + b + b"</" + t.encode() + b">"
    k_w = 4 if version == 119 else 2
    n_w = 4 if version == 117 else 8
    head = tag("release", str(version).encode()) + tag("byteorder", b"MSF" if big else b"LSF")
    head += tag("K", struct.pack(e + ("I" if k_w == 4 else "H"), nvar)) + tag("N", struct.pack(e + ("I" if n_w == 4 else "Q"), nobs))
    lab = data_label.encode(enc)
    head += tag("label", (struct.pack(e + "B", len(lab)) if version == 117 else struct.pack(e + "H", len(lab))) + lab)
    head += tag("timestamp", bytes([17]) + stamp.encode())
    header = tag("header", head)
    code_of = {"b": 65530, "h": 65529, "l": 65528, "f": 65527, "d": 65526}
    types = b""
    for v in variables:
        if v.typ == "strL":
            types += struct.pack(e + "H", 32768)
        elif isinstance(v.typ, int):
            types += struct.pack(e + "H", v.typ)
        else:
            types += struct.pack(e + "H", code_of[v.typ])
    nw, fw, lw = (129, 57, 321) if utf8 else (33, 49, 81)
    names = b"".join(pad(v.name.encode(enc), nw) for v in variables)
    fmts = b"".join(pad(v.fmt.encode(), fw) for v in variables)
    lbls = b"".join(pad(v.lbl.encode(enc), nw) for v in variables)
    vlabs = b"".join(pad(v.label.encode(enc), lw) for v in variables)
    sort = b"\0" * ((4 if version == 119 else 2) * (nvar + 1))
    v_size = {117: 4, 118: 2, 119: 3}[version]
    o_size = 8 - v_size
    gso, seen = b"", {}
    rows = b""
    for r in range(nobs):
        for vi, v in enumerate(variables):
            x = v.values[r]
            if v.typ == "strL":
                if x is None or x == "" or x == b"":
                    key = 0
                else:
                    if x not in seen:
                        o = r + 1
                        key = (vi + 1) + (o << (8 * v_size)) if not big else ((vi + 1) << (8 * o_size)) + o
                        if version == 117:
                            key = (vi + 1) + (o << 32) if not big else ((vi + 1) << 32) + o
                        seen[x] = key
                        payload = x if isinstance(x, bytes) else x.encode(enc)
                        typ = 129 if isinstance(x, bytes) else 130
                        gso += b"GSO" + struct.pack(e + "I", vi + 1) + struct.pack(e + ("I" if version == 117 else "Q"), o) + bytes([typ]) + struct.pack(e + "I", len(payload) + (1 if typ == 130 else 0)) + payload + (b"\0" if typ == 130 else b"")
                    key = seen[x]
                rows += struct.pack(e + "Q", key)
            elif isinstance(v.typ, int):
                rows += pad(("" if x is None else x).encode(enc), v.typ)
            else:
                rows += pack_num(v.typ, x, big, 119)
    lblrec = b""
    for name, table in (labels or {}).items():
        items = sorted(table.items())
        texts = b"".join(t.encode(enc) + b"\0" for _, t in items)
        offs, at = [], 0
        for _, t in items:
            offs.append(at)
            at += len(t.encode(enc)) + 1
        body = struct.pack(e + "ii", len(items), len(texts))
        body += b"".join(struct.pack(e + "i", o) for o in offs) + b"".join(struct.pack(e + "i", k) for k, _ in items) + texts
        lblrec += tag("lbl", struct.pack(e + "i", len(body)) + pad(name.encode(enc), nw) + b"\0\0\0" + body)
    sections = [tag("variable_types", types), tag("varnames", names), tag("sortlist", sort), tag("formats", fmts),
                tag("value_label_names", lbls), tag("variable_labels", vlabs), tag("characteristics", b""),
                b"<data>" + rows + b"</data>", tag("strls", gso), tag("value_labels", lblrec)]
    start = len(b"<stata_dta>") + len(header)
    cur = start + len(tag("map", b"\0" * 112))
    offs = [0, start]
    for sec in sections:
        offs.append(cur)
        cur += len(sec)
    offs.append(cur)
    offs.append(cur + len(b"</stata_dta>"))
    return b"<stata_dta>" + header + tag("map", b"".join(struct.pack(e + "Q", o) for o in offs)) + b"".join(sections) + b"</stata_dta>"


# ------------------------------------------------------------------------------------------------ the cases
def mc_cell(v, kind):
    """A cell of a `convert_missing` column: a number as the JSON number it is, a missing-value code as its text in quotes."""
    if isinstance(v, pd.io.stata.StataMissingValue):
        return '"%s"' % v.string
    if kind in ("i8", "i16", "i32"):
        return str(int(v))
    return repr(float(v))


def frame_lines(df, kind_of, flags, index=""):
    lines = ["index=" + (index or "")]
    names = list(df.columns)
    if index:
        names = names + [index]
    for name in names:
        col = df[name] if name in df.columns else df.index.to_series()
        k = kind_of.get(name, "text")
        if isinstance(col.dtype, pd.CategoricalDtype):
            lines.append("%s[category]:%s" % (name, "|".join("NA" if pd.isna(v) else str(v) for v in col.tolist())))
        elif pd.api.types.is_datetime64_any_dtype(col.dtype):
            lines.append("%s[timestamp]:%s" % (name, "|".join(cell(v, "timestamp") for v in col.tolist())))
        elif col.dtype == object and "missing" in flags and k != "text":
            lines.append("%s[json]:%s" % (name, "|".join("NA" if v is None else mc_cell(v, k) for v in col.tolist())))
        else:
            kk = k
            if "nopreserve" in flags and k in ("i8", "i16", "i32"):
                kk = "i64"
            if "nopreserve" in flags and k == "f32":
                kk = "f64"
            lines.append("%s[%s]:%s" % (name, kk, "|".join(cell(v, kk) for v in col.tolist())))
    return lines


def read_kwargs(flags, columns, index):
    kw = {}
    if "nodates" in flags:
        kw["convert_dates"] = False
    if "nocats" in flags:
        kw["convert_categoricals"] = False
    if "missing" in flags:
        kw["convert_missing"] = True
    if "nopreserve" in flags:
        kw["preserve_dtypes"] = False
    if "unordered" in flags:
        kw["order_categoricals"] = False
    if columns:
        kw["columns"] = list(columns)
    if index:
        kw["index_col"] = index
    return kw


def lines_for(path, flags=(), columns=(), index=""):
    """What pandas holds for the file read with these options, in the dump form (and the file's kinds for the numbers)."""
    kinds, fmts, varlist = stata_kinds(path)
    return frame_lines(read(path, **read_kwargs(flags, columns, index)), dict(zip(varlist, kinds)), flags, index)


def chunk_lines(path, size, flags=(), columns=(), index=""):
    kinds, fmts, varlist = stata_kinds(path)
    out = []
    with pd.read_stata(path, chunksize=size, **read_kwargs(flags, columns, index)) as r:
        for df in r:
            out.append(frame_lines(df, dict(zip(varlist, kinds)), flags, index))
    return out


def old_variables(version):
    labeled = version >= 105
    vs = [
        V("id", "l", [1, 2, 3, 4, 5]),
        V("small", "b", [3, None, 100, -100, 0]),
        V("mid", "h", [300, 32740, None, -32767, 0]),
        V("big", "l", [100000, None, 2147483620, -2147483647, 7]),
        V("flt", "f", [1.5, None, -2.25, 0.0, 1024.0]),
        V("dbl", "d", [3.14159, None, 1e300, -0.5, 2.0]),
        V("txt", 6, ["ab", "", "h\u00e9llo", "x", "abcdef"]),
        V("grade", "b", [1, 2, 3, 2, None], lbl="grd"),
        V("when", "d", [0.0, 365.0, 18000.0, None, -1.0], fmt="%td"),
    ]
    for v in vs:
        v.label = "var " + v.name if labeled else ""
    return vs


PLAIN = ["id", "small", "mid", "big", "flt", "dbl", "txt"]
GRD = {1: "low", 2: "mid", 3: "high"}


def old_cases():
    for version in (102, 103, 104, 105, 108, 110, 111, 113, 114, 115):
        for big in (False, True):
            if big and version in (103, 104, 110, 113):
                continue
            tag = "%d%s" % (version, "b" if big else "l")
            data = craft_old(version, big, old_variables(version), "a data label" if version >= 105 else "", {"grd": GRD})
            with open(fx("in/old%s.dta" % tag), "wb") as f:
                f.write(data)
            path = fx("in/old%s.dta" % tag)
            add("old_%s" % tag, 'frame_read_stata("%s")' % rel("in/old%s.dta" % tag), lines_for(path))
    base = fx("in/old114l.dta")
    for label, flags, cols, idx in (("nodates", ["nodates"], [], ""), ("nocats", ["nocats"], [], ""), ("missing", ["missing"], PLAIN, ""),
                                    ("nopreserve", ["nopreserve"], [], ""), ("unordered", ["unordered"], [], ""),
                                    ("columns", [], ["txt", "id", "grade"], ""), ("index", [], [], "id"),
                                    ("all", ["nodates", "nocats", "missing"], [], "")):
        add("old114_%s" % label, 'read_with("%s", %s)' % (rel("in/old114l.dta"), flags_text(flags, cols, idx)), lines_for(base, flags, cols, idx))
    base = fx("in/old111b.dta")
    for label, flags in (("missing", ["missing"]), ("nopreserve", ["nopreserve"])):
        cols = PLAIN if "missing" in flags else []
        add("old111b_%s" % label, 'read_with("%s", %s)' % (rel("in/old111b.dta"), flags_text(flags, cols)), lines_for(base, flags, cols))


def rich_frame(utf8):
    n = 6
    df = pd.DataFrame({
        "a8": np.array([1, -100, 100, 0, 5, 7], dtype=np.int8),
        "a16": np.array([300, -32767, 32740, 0, 1, 2], dtype=np.int16),
        "a32": np.array([100000, -2147483647, 2147483620, 0, 1, 2], dtype=np.int32),
        "f32": np.array([1.5, np.nan, -2.25, 0.0, 1024.0, 3.5], dtype=np.float32),
        "f64": [3.14159, np.nan, 1e300, -0.5, 2.0, 1e-300],
        "s": ["ab", "", "h\u00e9llo" if not utf8 else "h\u00e9ll\u00f8 \u4e2d", "x", "abcdef", "longer text here"],
        "cat": pd.Categorical(["low", "mid", "high", "mid", None, "low"], categories=["low", "mid", "high"]),
        "tc": pd.to_datetime(["2020-01-01 00:00:00", "2021-02-03 04:05:06.789", None, "1999-12-31 23:59:59", "1960-01-01", "1959-12-31 23:59:59.999"], format="mixed"),
    })
    return df


DATES_ALL = {"td": "td", "tw": "tw", "tm": "tm", "tq": "tq", "th": "th", "ty": "ty"}


def dates_frame():
    base = ["2020-03-15", "1960-01-01", "1999-12-31", "2000-02-29", "2024-07-01", None]
    return pd.DataFrame({k: pd.to_datetime(base) for k in DATES_ALL})


def written_cases():
    """Files pandas writes (`to_stata`), read with every option."""
    for version in (114, 117, 118, 119):
        for order in ("little", "big"):
            tag = "%d%s" % (version, order[0])
            df = rich_frame(version >= 118)
            path = fx("in/pd%s.dta" % tag)
            vl = {"cat_codes": {1: "one", 2: "two"}} if False else None
            df.to_stata(path, version=version, byteorder=order, time_stamp=STAMP, write_index=False, data_label="rich frame",
                        variable_labels={"a8": "the byte", "s": "text col", "cat": "categories"})
            add("pandas_%s" % tag, 'frame_read_stata("%s")' % rel("in/pd%s.dta" % tag), lines_for(path))
            dd = dates_frame()
            dpath = fx("in/pd_dates%s.dta" % tag)
            dd.to_stata(dpath, version=version, byteorder=order, time_stamp=STAMP, write_index=True, convert_dates=dict(DATES_ALL))
            add("pandas_dates_%s" % tag, 'frame_read_stata("%s")' % rel("in/pd_dates%s.dta" % tag), lines_for(dpath))
    base = fx("in/pd118l.dta")
    for label, flags, cols, idx in (("nodates", ["nodates"], [], ""), ("nocats", ["nocats"], [], ""), ("nopreserve", ["nopreserve"], [], ""),
                                    ("columns", [], ["s", "a8", "cat"], ""), ("index", [], [], "a32"), ("unordered", ["unordered"], [], ""),
                                    ("missing", ["missing"], ["a8", "a16", "f32", "f64", "s"], "")):
        add("pandas118_%s" % label, 'read_with("%s", %s)' % (rel("in/pd118l.dta"), flags_text(flags, cols, idx)), lines_for(base, flags, cols, idx))
    dpath = fx("in/pd_dates118l.dta")
    add("pandas_dates_nodates", 'read_with("%s", %s)' % (rel("in/pd_dates118l.dta"), flags_text(["nodates"])), lines_for(dpath, ["nodates"]))


def new_variables(version):
    utf8 = version >= 118
    allmiss = [3] + [("miss", k) for k in (0, 1, 2, 26)] + [-100, 100]
    vs = [
        V("id", "l", [1, 2, 3, 4, 5, 6, 7]),
        V("small", "b", allmiss),
        V("mid", "h", [300, ("miss", 0), ("miss", 5), 32740, -32767, ("miss", 26), 0]),
        V("big", "l", [100000, ("miss", 3), -2147483647, 2147483620, ("miss", 0), ("miss", 26), 7]),
        V("flt", "f", [1.5, ("miss", 0), ("miss", 1), -2.25, ("miss", 26), 1024.0, 0.0]),
        V("dbl", "d", [3.14159, ("miss", 0), ("miss", 2), 1e300, ("miss", 26), -0.5, 2.0]),
        V("txt", 8, ["ab", "", "caf\u00e9", "x", "abcdefgh", "h", "z"] if not utf8 else ["ab", "", "caf\u00e9", "\u4e2d", "\u00f8\u00e5", "h", "z"]),
        V("grade", "b", [1, 2, 3, -1, ("miss", 1), 2, 1], lbl="grd"),
        V("strl", "strL", ["hello", "hello", "", "a longer story " * 20, None, "hello", "caf\u00e9"]),
        V("when", "d", [0.0, 1000.0, ("miss", 0), 18000.0, 0.5, -1.0, 20000.0], fmt="%td"),
        V("stamp", "d", [0.0, 1.5e12, ("miss", 0), 315619200000.0, 1.6e12, -1e12, 1e12], fmt="%tc"),
    ]
    for v in vs:
        v.label = "variable " + v.name
    return vs


NEWLAB = {"grd": {-1: "negative", 1: "one", 2: "two", 3: "three"}}


def new_cases():
    for version in (117, 118, 119):
        for big in (False, True):
            tag = "%d%s" % (version, "b" if big else "l")
            data = craft_new(version, big, new_variables(version), "crafted label", NEWLAB)
            name = "in/new%s.dta" % tag
            with open(fx(name), "wb") as f:
                f.write(data)
            path = fx(name)
            add("new_%s" % tag, 'frame_read_stata("%s")' % rel(name), lines_for(path))
    path = fx("in/new118l.dta")
    for label, flags, cols, idx in (("nodates", ["nodates"], [], ""), ("nocats", ["nocats"], [], ""), ("nopreserve", ["nopreserve"], [], ""),
                                    ("missing", ["missing"], ["small", "mid", "big", "flt", "dbl", "txt", "strl"], ""),
                                    ("columns", [], ["strl", "id"], ""), ("index", [], [], "id")):
        add("new118_%s" % label, 'read_with("%s", %s)' % (rel("in/new118l.dta"), flags_text(flags, cols, idx)), lines_for(path, flags, cols, idx))
    # strL that holds bytes (type 129): pandas shows the repr of the bytes, `frames` gives a bytes column.
    blob = [V("id", "l", [1, 2, 3, 4]), V("blob", "strL", [b"\x00\xffabc", b"plain", None, b"\x00\xffabc"])]
    for v in blob:
        v.label = ""
    for version in (117, 118, 119):
        name = "in/blob%d.dta" % version
        with open(fx(name), "wb") as f:
            f.write(craft_new(version, False, blob))
        add("blob_%d" % version, 'frame_read_stata("%s")' % rel(name), ["index=", "id[i32]:1|2|3|4", "blob[bytes]:0x00ff616263|0x706c61696e|0x|0x00ff616263"])
    # a value with no label: pandas' categories mix the labels with the number (4.0); a category column holds text, so the number is shown as text
    unl = [V("grade", "b", [1, 4, 2, 4, None, 1], lbl="grd")]
    with open(fx("in/unlabelled.dta"), "wb") as f:
        f.write(craft_new(118, False, unl, "", {"grd": {1: "one", 2: "two"}}))
    add("unlabelled_value", 'frame_read_stata("%s")' % rel("in/unlabelled.dta"), ["index=", "grade[category]:one|4.0|two|4.0|NA|one"])
    # a file with no rows, and one with no variables
    empty = [V("a", "l", []), V("t", 5, [])]
    for v in empty:
        v.label = ""
    for version, maker in ((114, lambda v: craft_old(114, False, v)), (118, lambda v: craft_new(118, False, v))):
        name = "in/empty%d.dta" % version
        with open(fx(name), "wb") as f:
            f.write(maker(empty))
        add("empty_%d" % version, 'frame_read_stata("%s")' % rel(name), ["index=", "a[i32]:", "t[text]:"])


def chunk_cases():
    rng = np.random.default_rng(20261219)
    n = 3000
    names = ["zeta", "alpha", "mid", "omega"]
    df = pd.DataFrame({
        "id": np.arange(n, dtype=np.int32),
        "x": np.where(rng.random(n) < 0.1, np.nan, rng.normal(size=n).round(4)),
        "s": ["row%d" % i if i % 7 else "" for i in range(n)],
        "cat": pd.Categorical([names[i % 4] for i in range(n)], categories=names),
        "part": pd.Categorical([names[i % 3] if i % 11 else None for i in range(n)], categories=names),
    })
    path = fx("in/chunks118.dta")
    df.to_stata(path, version=118, write_index=False, time_stamp=STAMP)
    add("chunks_118", 'frame_read_stata_chunks("%s", 1000, stata_read_options())' % rel("in/chunks118.dta"), chunk_lines(path, 1000))
    CASES[-1] = (CASES[-1][0], CASES[-1][1], chunk_lines(path, 1000), "chunks")
    for label, size, flags in (("uneven", 777, []), ("nocats", 1000, ["nocats"]), ("one", 3000, []), ("big", 5000, [])):
        CASES.append(("chunks_118_%s" % label, 'frame_read_stata_chunks("%s", %d, %s)' % (rel("in/chunks118.dta"), size, "opts(%s, [], \"\")" % lst(flags)), chunk_lines(path, size, flags), "chunks"))
    add("chunks_whole", 'frame_read_stata("%s")' % rel("in/chunks118.dta"), lines_for(path))
    df.to_stata(fx("in/chunks114.dta"), version=114, write_index=False, time_stamp=STAMP)
    p114 = fx("in/chunks114.dta")
    CASES.append(("chunks_114", 'frame_read_stata_chunks("%s", 1000, stata_read_options())' % rel("in/chunks114.dta"), chunk_lines(p114, 1000), "chunks"))


def error_cases():
    err("error_empty", 'frame_read_stata_bytes(bytes_from_ints([]))', "E_FRAME_PARSE")
    err("error_text_file", 'frame_read_stata_bytes(bytes_from_text("this is not a Stata file at all"))', "E_FRAME_FORMAT")
    err("error_missing_file", 'frame_read_stata("%s")' % rel("in/nothing.dta"), "R_FILE_NOT_FOUND")
    # versions pandas refuses, and versions that do not exist
    for version in (101, 112, 116, 120, 255):
        data = bytearray(craft_old(114, False, old_variables(114), "x", {"grd": GRD}))
        data[0] = version
        name = "in/version%d.dta" % version
        with open(fx(name), "wb") as f:
            f.write(bytes(data))
        err("error_version_%d" % version, 'frame_read_stata("%s")' % rel(name), "E_FRAME_FORMAT")
    err("error_columns_unknown", 'read_with("%s", [], ["nothing"], "")' % rel("in/old114l.dta"), "E_FRAME_COLUMN")
    err("error_index_unknown", 'read_with("%s", [], [], "nothing")' % rel("in/old114l.dta"), "E_FRAME_COLUMN")


def damaged_cases():
    """Truncation at many lengths and byte flips from a fixed seed, on files of every format: each call must come back."""
    for label, name, cuts, flips in (("old102", "in/old102l.dta", 150, 100), ("old105", "in/old105b.dta", 150, 100), ("old111", "in/old111b.dta", 150, 150),
                                     ("old114", "in/old114l.dta", 200, 200), ("old115", "in/old115b.dta", 200, 150),
                                     ("new117", "in/new117l.dta", 300, 300), ("new118", "in/new118b.dta", 300, 300), ("new119", "in/new119l.dta", 300, 300),
                                     ("pandas118", "in/pd118l.dta", 300, 300), ("dates114", "in/pd_dates114b.dta", 150, 150), ("blob", "in/blob118.dta", 200, 200)):
        CASES.append(("damaged_truncated_" + label, 'damage_truncations("%s", %d)' % (rel(name), cuts), None, "count"))
        CASES.append(("damaged_flipped_" + label, 'damage_flips("%s", %d, 20261219)' % (rel(name), flips), None, "count"))


# ------------------------------------------------------------------------------------------------ writing
WRITE_CASES = []  # (name, frame, version, order, kwargs, expected_error_code)


def frame_file(name, df):
    """The frame as an Arrow IPC file with pandas' metadata: `frames` reads it back with the index and the dtypes."""
    table = pa.Table.from_pandas(df)
    sink = io.BytesIO()
    with ipc.new_file(sink, table.schema) as w:
        w.write_table(table)
    data = sink.getvalue()
    if data in FRAME_FILES:  # the same frame under two cases is one file
        return FRAME_FILES[data]
    with open(fx("in/%s.arrow" % name), "wb") as f:
        f.write(data)
    FRAME_FILES[data] = "in/%s.arrow" % name
    return FRAME_FILES[data]


FRAME_FILES = {}


def mixed_frame(utf8):
    return pd.DataFrame({
        "i8": np.array([1, -100, 100, 0, 5], dtype=np.int8),
        "i8big": np.array([1, -128, 127, 0, 5], dtype=np.int8),
        "i16": np.array([1, -32767, 32740, 0, 5], dtype=np.int16),
        "i16big": np.array([1, -32768, 32767, 0, 5], dtype=np.int16),
        "i32": np.array([1, -2147483647, 2147483647, 0, 5], dtype=np.int32),
        "u8": np.array([1, 2, 127, 0, 5], dtype=np.uint8),
        "u8big": np.array([1, 2, 255, 0, 5], dtype=np.uint8),
        "u16": np.array([1, 2, 32767, 0, 5], dtype=np.uint16),
        "u16big": np.array([1, 2, 65535, 0, 5], dtype=np.uint16),
        "u32": np.array([1, 2, 2147483647, 0, 5], dtype=np.uint32),
        "u32big": np.array([1, 2, 4294967295, 0, 5], dtype=np.uint32),
        "i64small": np.array([1, -5, 2147483620, 0, 5], dtype=np.int64),
        "i64mid": np.array([1, -5, 2147483621, 0, 5], dtype=np.int64),
        "i64big": np.array([1, -5, 9007199254740993, 0, 5], dtype=np.int64),
        "u64small": np.array([1, 2, 9223372036854775807, 0, 5], dtype=np.uint64),
        "u64big": np.array([1, 2, 18446744073709551615, 0, 5], dtype=np.uint64),
        "flag": np.array([True, False, True, True, False]),
        "f32": np.array([1.5, np.nan, -2.25, 3.0e38, 0.1], dtype=np.float32),
        "f32small": np.array([1.5, np.nan, -2.25, 1e30, 0.1], dtype=np.float32),
        "f64": np.array([3.14159, np.nan, 1e300, -0.5, 1e-300]),
        "nullable": pd.array([1, None, 300, -5, 70000], dtype="Int64"),
        "nullable8": pd.array([1, None, 100, -5, 7], dtype="Int8"),
        "text": ["ab", None, "h\u00e9llo", "", "abcdefghij"] if not utf8 else ["ab", None, "h\u00e9ll\u00f8", "\u4e2d\u6587", "abcdefghij"],
        "when": pd.to_datetime(["2020-01-01 00:00:00", "2021-02-03 04:05:06.789", None, "1969-12-31 23:59:59.999", "1960-01-01"], format="mixed"),
    })


def add_write(name, df, version, order="little", index=True, dates=None, strl=None, data_label="", var_labels=None, value_labels=None, code=None):
    WRITE_CASES.append(dict(name=name, df=df, version=version, order=order, index=index, dates=dates or {}, strl=strl or [], data_label=data_label,
                            var_labels=var_labels or {}, value_labels=value_labels or {}, code=code))


def write_cases():
    for version in (114, 117, 118, 119):
        for order in ("little", "big"):
            tag = "%d%s" % (version, order[0])
            add_write("mixed_%s" % tag, mixed_frame(version >= 118), version, order, index=True, data_label="mixed frame",
                      var_labels={"i8": "a byte", "text": "some text"}, dates={"when": "tm"} if version == 117 else {})
    add_write("mixed_noindex", mixed_frame(False), 118, "little", index=False)
    add_write("mixed_noindex_114", mixed_frame(False), 114, "big", index=False)
    d = dates_frame()
    d["tc"] = pd.to_datetime(["2020-03-15 12:34:56.789", "1960-01-01", "1959-12-31 23:59:59.5", "2000-02-29 00:00:00.001", "2024-07-01 23:59:59.999", None], format="mixed")
    for version in (114, 117, 119):
        add_write("dates_%d" % version, d, version, "little", index=False, dates=dict(DATES_ALL))
    add_write("dates_default", d[["tc", "td"]], 118, "little", index=False)
    add_write("dates_big", d, 118, "big", index=False, dates=dict(DATES_ALL))
    cats = pd.DataFrame({
        "s": pd.Categorical(["low", "mid", "high", None, "mid", "low"], categories=["low", "mid", "high"]),
        "ordered": pd.Categorical(["b", "a", "c", "a", None, "c"], categories=["c", "b", "a"], ordered=True),
        "ints": pd.Categorical([10, 20, 30, 10, None, 20]),
        "wide": pd.Categorical(["c%d" % (i % 200) for i in range(6)], categories=["c%d" % i for i in range(200)]),
        "uni": pd.Categorical(["caf\u00e9", "z", "caf\u00e9", None, "z", "\u00e9"]),
    })
    for version in (114, 117, 118):
        add_write("cats_%d" % version, cats, version, "little", index=False)
    add_write("cats_big", cats, 117, "big", index=True)
    names = pd.DataFrame({"a b": [1, 2], "1x": [3, 4], "int": [5, 6], "a-b": [7, 8], "a_b": [9, 10], "x" * 40: [11, 12], "caf\u00e9": [13, 14], "": [15, 16], "double": [1.5, 2.5]})
    for version in (114, 118):
        add_write("names_%d" % version, names.rename(columns={"": "empty_"}), version, "little", index=False)
    longs = pd.DataFrame({"short": ["a", "b", "c", "d"], "long": ["x" * 300, "y", None, "z" * 2100], "mid": ["m" * 245, "n", "", "o" * 244],
                          "twice": ["same story", "same story", "other", "same story"]})
    for version in (117, 118, 119):
        add_write("strl_%d" % version, longs, version, "little", index=False)
        add_write("strl_big_%d" % version, longs, version, "big", index=False)
    forced = pd.DataFrame({"a": ["one", "two", "one", None], "b": ["caf\u00e9", "\u4e2d", "", "caf\u00e9"], "n": [1, 2, 3, 4]})
    # a 117 file holds latin-1 text only (its strL payloads too): the forced-strL frame for 117 keeps to latin-1; the 中 case is an Err (tests_review_5a.gu)
    forced_latin1 = forced.assign(b=["caf\u00e9", "\u00e9", "", "caf\u00e9"])
    for version in (117, 118, 119):
        add_write("strl_forced_%d" % version, forced_latin1 if version == 117 else forced, version, "little", index=False, strl=["a", "b"])
    labels = pd.DataFrame({"grade": np.array([1, 2, 3, 2], dtype=np.int8), "code": np.array([10, 20, 10, 30], dtype=np.int32), "x": [1.5, 2.5, 3.5, np.nan]})
    for version in (114, 117, 118):
        add_write("labels_%d" % version, labels, version, "little", index=False, data_label="a data label", var_labels={"grade": "the grade", "x": "an x"},
                  value_labels={"grade": {3: "high", 1: "low", 2: "mid"}, "code": {10: "ten", 20: "twenty", 30: "thirty"}})
    add_write("labels_big", labels, 118, "big", index=True, value_labels={"grade": {1: "low", 2: "mid", 3: "high"}})
    idx = pd.DataFrame({"v": [1.5, 2.5, 3.5], "w": ["a", "b", "c"]}, index=pd.Index([10, 20, 30], name="id"))
    add_write("index_named", idx, 118, "little")
    add_write("index_dropped", idx, 118, "little", index=False)
    add_write("index_named_114", idx, 114, "big")
    multi = pd.DataFrame({"v": [1.5, 2.5, 3.5]}, index=pd.MultiIndex.from_tuples([("a", 1), ("a", 2), ("b", 1)], names=["k", "n"]))
    add_write("index_multi", multi, 118, "little")
    add_write("index_range", pd.DataFrame({"v": [1.5, 2.5, 3.5]}), 117, "little")
    add_write("rows_none", pd.DataFrame({"a": np.array([], dtype=np.int32), "t": pd.Series([], dtype="str")}), 118, "little", index=False)
    add_write("rows_none_114", pd.DataFrame({"a": np.array([], dtype=np.float64)}), 114, "little")
    nulls = pd.DataFrame({"i": pd.array([None, None, None], dtype="Int32"), "f": [np.nan, np.nan, np.nan]})
    add_write("all_missing", nulls, 118, "little", index=False)
    add_write("unicode_label", pd.DataFrame({"a": [1]}), 118, "little", index=False, data_label="caf\u00e9 \u4e2d", var_labels={"a": "\u00e9t\u00e9"})
    add_write("latin1_label", pd.DataFrame({"a": [1]}), 114, "little", index=False, data_label="caf\u00e9", var_labels={"a": "\u00e9t\u00e9"})
    # refusals: pandas raises, `frames` returns an error
    add_write("err_long_114", pd.DataFrame({"s": ["x" * 245]}), 114, "little", index=False, code="E_FRAME_VALUE")
    add_write("err_latin1_114", pd.DataFrame({"s": ["\u4e2d"]}), 114, "little", index=False, code="E_FRAME_VALUE")
    add_write("err_huge_float", pd.DataFrame({"f": [1e308]}), 118, "little", index=False, code="E_FRAME_VALUE")
    add_write("index_exists", pd.DataFrame({"index": [1, 2]}), 118, "little", index=True)
    add_write("err_dates_not_timestamp", pd.DataFrame({"a": [1, 2]}), 118, "little", index=False, dates={"a": "td"}, code="E_FRAME_VALUE")
    add_write("err_label_too_long", pd.DataFrame({"a": [1, 2]}), 118, "little", index=False, var_labels={"a": "x" * 81}, code="E_FRAME_VALUE")
    add_write("err_label_on_text", pd.DataFrame({"a": ["x", "y"]}), 118, "little", index=False, value_labels={"a": {1: "one"}}, code="E_FRAME_VALUE")
    add_write("err_label_missing_col", pd.DataFrame({"a": [1, 2]}), 118, "little", index=False, value_labels={"zz": {1: "one"}}, code="E_FRAME_COLUMN")
    add_write("err_unsupported_list", pd.DataFrame({"a": [[1, 2], [3]]}), 118, "little", index=False, code="E_FRAME_KIND")
    add_write("err_tz", pd.DataFrame({"a": pd.to_datetime(["2020-01-01"]).tz_localize("UTC")}), 118, "little", index=False, code="E_FRAME_KIND")
    add_write("err_strl_on_number", pd.DataFrame({"a": [1, 2]}), 118, "little", index=False, strl=["a"], code="E_FRAME_VALUE")
    for c in WRITE_CASES:
        c["arrow"] = frame_file("w_" + c["name"], c["df"])


def pandas_write(path, c):
    """The file pandas' `to_stata` writes for the case (a fixed time stamp), or the exception it raises."""
    kw = dict(version=c["version"], byteorder=c["order"], write_index=c["index"], time_stamp=STAMP, data_label=c["data_label"] or None,
              variable_labels=c["var_labels"] or None, convert_dates=c["dates"] or None, convert_strl=c["strl"] or None)
    if c["value_labels"]:
        kw["value_labels"] = c["value_labels"]
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        c["df"].to_stata(path, **kw)
    out = []
    for w in caught:
        text = str(w.message)
        if "to_stata" not in text and text not in out:  # a user sees each distinct warning once
            out.append(text)
    return out


BACK = {"mixed_114l", "mixed_114b", "mixed_117l", "mixed_118b", "mixed_119l", "dates_114", "dates_117", "dates_big", "cats_114", "cats_117", "cats_big",
        "strl_117", "strl_big_118", "strl_119", "strl_forced_118", "labels_114", "labels_117", "labels_big", "index_named", "index_multi", "index_range",
        "rows_none", "all_missing", "unicode_label", "names_114", "names_118", "index_exists"}


def write_test_cases():
    """Guion writes each case to out/; the calls return the warnings; `verify_stata.py` compares the bytes with pandas'."""
    for c in WRITE_CASES:
        name = c["name"]
        call_args = '%s, "%s", %d, %s, %s, %s, %s, %s, %s, %s' % (g(name), c["arrow"].split("/")[-1], c["version"], g(c["order"]), "true" if c["index"] else "false",
                                                                  lst(["%s=%s" % kv for kv in c["dates"].items()]), lst(c["strl"]), g(c["data_label"]),
                                                                  lst(["%s=%s" % kv for kv in c["var_labels"].items()]),
                                                                  lst(["|".join([k] + ["%d=%s" % (a, b) for a, b in sorted(t.items())]) for k, t in c["value_labels"].items()]))
        if c["code"]:
            tmp = fx("out/_pandas_probe.dta")
            try:
                pandas_write(tmp, c)
            except Exception as exc:
                pass
            else:
                raise SystemExit("pandas wrote %s, expected an error" % name)
            CASES.append(("write_%s" % name, 'write_error(%s, "%s", %d, %s, %s, %s, %s, %s, %s)' % (g(name), c["arrow"].split("/")[-1], c["version"], g(c["code"]), "true" if c["index"] else "false", lst(["%s=%s" % kv for kv in c["dates"].items()]), lst(c["strl"]), lst(["%s=%s" % kv for kv in c["var_labels"].items()]), lst(["|".join([k] + ["%d=%s" % (a, b) for a, b in sorted(t.items())]) for k, t in c["value_labels"].items()])), None, "plain"))
        else:
            msgs = pandas_write(fx("out/_pandas_probe.dta"), c)
            c["warnings"] = msgs
            call = "expect_warnings(%s, write_case(%s), %s)" % (g(name), call_args, lst(msgs) if msgs else "none_text()")
            if name in BACK:
                # the file Guion wrote is read again by Guion: it must hold what pandas reads from the file it wrote
                ref = fx("out/_pandas_%s.dta" % name)
                pandas_write(ref, c)
                call += "\n    read_back(%s, %s)" % (g(name), lst(lines_for(ref)))
            CASES.append(("write_%s" % name, call, None, "plain"))


def emit():
    header = open(os.path.join(HERE, "stata_tests_header.gu")).read().split("\n")
    out = list(header)
    for name, call, lines, code in CASES:
        out.append("")
        out.append("fn test_%s() -> Unit:" % name)
        if code == "count":
            out.append("    assert(%s > 0)" % call)
        elif code == "chunks":
            out.append("    expect_chunks(%s, %s, [%s])" % (g(name), call, ", ".join(lst(c) for c in lines)))
        elif code == "plain":
            out.append("    " + call)
        elif code is not None:
            out.append("    expect_code(%s, %s, %s)" % (g(name), call, g(code)))
        else:
            out.append("    expect(%s, %s, %s)" % (g(name), call, lst(lines)))
    open(os.path.join(PKG, "tests_stata.gu"), "w").write("\n".join(out) + "\n")
    print(len(CASES), "cases")


def real_cases():
    """Files other projects wrote (fixtures/binary/stata/real/README.md), read as pandas reads them."""
    base = os.path.join(FIX, "real")
    for fname in sorted(os.listdir(base)):
        if not fname.endswith(".dta"):
            continue
        path = os.path.join(base, fname)
        label = "real_" + fname.replace(".", "_").replace("-", "_")
        add(label, 'frame_read_stata("%s")' % ("fixtures/binary/stata/real/" + fname), lines_for(path))
        add(label + "_raw", 'frame_read_stata_with("%s", stata_read_with_categoricals(stata_read_options(), false))' % ("fixtures/binary/stata/real/" + fname), lines_for(path, flags=("nocats",)))


def nonfinite_cases():
    """In a .dta file every float or double above the largest ordinary value is one of Stata's missing codes (. and .a to .z), so
    NaN and both infinities are missing values; pandas reads them as NaN, and so does this reader (no error, unlike Arrow)."""
    inf = float("inf")
    nan = float("nan")
    vs = [V("id", "l", [1, 2, 3, 4, 5]), V("d", "d", [1.5, inf, -inf, nan, 2.5]), V("f", "f", [1.5, inf, -inf, nan, 2.5])]
    for v in vs:
        v.label = ""
    for version, builder in ((118, craft_new), (117, craft_new), (114, craft_old)):
        name = "in/nonfinite_%d.dta" % version
        with open(fx(name), "wb") as f:
            f.write(builder(version, False, vs))
        add("nonfinite_%d" % version, 'frame_read_stata("%s")' % rel(name), lines_for(fx(name)))


def main():
    old_cases()
    written_cases()
    new_cases()
    chunk_cases()
    error_cases()
    damaged_cases()
    write_cases()
    write_test_cases()
    real_cases()
    nonfinite_cases()
    emit()


if __name__ == "__main__":
    main()

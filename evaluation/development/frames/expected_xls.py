"""Older Excel workbooks (`.xls`, BIFF2 to BIFF8) of `frames` against pandas 3.1.1 with xlrd 2.0.2.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_xls.py

Builds the fixtures under packages/frames/fixtures/binary (xlwt, LibreOffice and `biffwriter.py`, which writes the
records and compound files those do not: BIFF2 to BIFF5, strings cut at chosen points, FILEPASS, a mini stream),
computes what pandas reads from each, and writes packages/frames/tests_xls.gu. Guion keeps a whole-number column with
missing cells as `i64` (pandas has it `float64`), so such a column is written as integers here.
"""

import datetime as dt
import os
import struct
import subprocess
import tempfile
import warnings

import numpy as np
import openpyxl
import pandas as pd
import xlwt

import biffwriter as bw
from biffwriter import (EOF_REC, XF8, bof, boolerr, boundsheet8, formula_num, formula_special, labelsst, mulrk, number,
                        ole_file, rec, rk, sst_records, string_rec, workbook8, xf8)
from expected_binary_common import Cases, fx, rel, FIX
FIX = FIX

warnings.filterwarnings("ignore")
SOFFICE = "/Applications/LibreOffice.app/Contents/MacOS/soffice"
C = Cases("pandas 3.1.1 (xlrd 2.0.2)", "expected_xls.py")


def read(name, **kw):
    path = fx(name)
    engine = kw.pop("engine", None)
    if engine is None and name.startswith("xls_biff") and name[8] in "234":
        engine = "xlrd"
    df = pd.read_excel(path, engine=engine, **kw)
    return na_ints(df)


def na_ints(df):
    """A float column with missing cells whose cells are all whole numbers is integer in Guion."""
    if isinstance(df, dict):
        return {k: na_ints(v) for k, v in df.items()}
    df = df.copy()
    for c in df.columns:
        s = df[c]
        if s.dtype == float and s.isna().any() and s.notna().any() and all(float(v).is_integer() for v in s.dropna()) and not set(s.dropna()) <= {0.0, 1.0}:
            df[c] = s.astype("Int64")
    return df


def mangle(df):
    seen = {}
    names = []
    for c in df.columns:
        c = str(c)
        if c in seen:
            seen[c] += 1
            names.append("%s.%d" % (c, seen[c]))
        else:
            seen[c] = 0
            names.append(c)
    df = df.copy()
    df.columns = names
    return df


def named_index(df, name):
    df = df.copy()
    df.index = pd.Index(list(df.index), name=name)
    return df


def call(name, expr="excel_read_options()"):
    return 'frame_read_excel_with("%s", %s)' % (rel(name), expr)


# ---------------------------------------------------------------------------------------------- fixtures
def build_basic():
    wb = xlwt.Workbook()
    ws = wb.add_sheet("Data")
    dfmt = xlwt.easyxf(num_format_str="yyyy-mm-dd")
    tfmt = xlwt.easyxf(num_format_str="hh:mm:ss")
    for c, n in enumerate(["i", "f", "s", "b", "d", "m", "n"]):
        ws.write(0, c, n)
    rows = [
        (1, 1.5, "a", True, dt.date(2020, 1, 1), 1, "1"),
        (2, None, "b c", False, dt.date(2021, 6, 15), "x", "2"),
        (3, 3.25, None, True, dt.date(2022, 12, 31), 2.5, "3"),
        (4, -4.0, "dé 日本", True, dt.date(2000, 2, 29), None, "4"),
    ]
    for r, row in enumerate(rows, 1):
        for c, v in enumerate(row):
            if v is None:
                continue
            ws.write(r, c, v, dfmt if isinstance(v, dt.date) else xlwt.Style.default_style)
    ws2 = wb.add_sheet("Second one")
    ws2.write(0, 0, "x"); ws2.write(0, 1, "t")
    for r in range(1, 4):
        ws2.write(r, 0, r * 10); ws2.write(r, 1, dt.time(r, r * 5, 0), tfmt)
    wb.save(fx("xls_basic.xls"))
    wb = xlwt.Workbook(); wb.dates_1904 = True
    ws = wb.add_sheet("D")
    f1 = xlwt.easyxf(num_format_str="yyyy-mm-dd hh:mm:ss")
    ws.write(0, 0, "when"); ws.write(0, 1, "n")
    for i in range(1, 5):
        ws.write(i, 0, dt.datetime(2010 + i, i, i, i, 0, 0), f1); ws.write(i, 1, i)
    wb.save(fx("xls_date1904.xls"))
    # dates, times, durations, formats
    wb = xlwt.Workbook(); ws = wb.add_sheet("D")
    fm = {k: xlwt.easyxf(num_format_str=v) for k, v in
          dict(dt="yyyy-mm-dd hh:mm:ss", t="hh:mm:ss", n="0.00", dur="[h]:mm:ss", m="mmm-yy", q='"Q"0', pct="0.0%", txt="@", gen="General").items()}
    for c, n in enumerate(["dt", "t", "n", "dur", "m", "q", "pct", "txt", "gen"]):
        ws.write(0, c, n)
    for i in range(1, 8):
        ws.write(i, 0, dt.datetime(2001 + i, i, i, i, i * 5, i * 6), fm["dt"])
        ws.write(i, 1, dt.time(i, i, i), fm["t"])
        ws.write(i, 2, i * 1.25, fm["n"])
        ws.write(i, 3, i * 0.3, fm["dur"])
        ws.write(i, 4, dt.date(1999, i, 1), fm["m"])
        ws.write(i, 5, i, fm["q"])
        ws.write(i, 6, i / 10.0, fm["pct"])
        ws.write(i, 7, i * 2, fm["txt"])
        ws.write(i, 8, i * 3, fm["gen"])
    wb.save(fx("xls_dates.xls"))


def build_biff8_edges():
    strs = [("hello", 0, b""), ("wörld ñ", 0, b""), ("日本語テキスト", 0, b""), ("rich text here", 3, b""),
            ("pho", 0, b"\x01\x02\x03\x04\x05\x06\x07"), ("日本", 2, b"abcdefghij"), ("", 0, b""), ("last one", 0, b""),
            ("x" * 100, 0, b""), ("é" * 40, 0, b"")]
    rows = b"".join(labelsst(i, 0, i) for i in range(len(strs))) + b"".join(number(i, 1, i * 1.5) for i in range(len(strs)))
    for limit in (8224, 60, 31, 20, 17):
        orig = bw.sst_records
        bw.sst_records = lambda s, limit=limit, orig=orig: orig(s, limit)
        stream = bw.workbook8([("S1", rows)], sst=strs)
        bw.sst_records = orig
        open(fx("xls_sst_cut_%d.xls" % limit), "wb").write(ole_file({"Workbook": stream}))
    body = b""
    body += rk(0, 0, 5) + rk(1, 0, -7) + rk(2, 0, 1.25, div100=True) + rk(3, 0, 0.5) + rk(4, 0, 123456789.0) + rk(5, 0, -0.001, div100=True)
    body += mulrk(6, 0, [(100 << 2) | 2, (250 << 2) | 3, (-3 << 2) | 2])
    body += number(7, 0, 1e300) + number(8, 0, -1e-300) + number(9, 0, 2.0 ** 53) + number(10, 0, 12345678901234567.0) + number(11, 0, 0.1)
    body += number(12, 0, 9007199254740993.0) + number(13, 0, -0.0) + number(14, 0, 1e-320)
    open(fx("xls_rk_mulrk.xls"), "wb").write(ole_file({"Workbook": workbook8([("S1", body)])}))
    # a stream of 2.7 MB (30 rows of 5,000 repeats of one cell and one more cell), which the scan reads in windows; gzipped, as it repeats
    import gzip
    body = b"".join(number(r, 0, r + 0.25) * 5000 + number(r, 1, r * 2 + 0.5) for r in range(30))
    plain = ole_file({"Workbook": workbook8([("S1", body)])})
    assert len(plain) > 2 * 1024 * 1024
    open("/tmp/_xls_big_stream.xls", "wb").write(plain)
    with gzip.GzipFile(fx("xls_big_stream.xls.gz"), "wb", compresslevel=9, mtime=0) as z:
        z.write(plain)
    # a sheet of 42,000 rows by 25 columns (1,050,000 cells, more than 2**20): an ordinary large workbook, read in about the same time a cell as
    # a small one (a copy of the whole result array by every write made it a hundred times slower). One value to a column, so it gzips well.
    body = b"".join(mulrk(r, 0, [((c + 1) << 2) | 2 for c in range(25)]) for r in range(42000))
    with gzip.GzipFile(fx("xls_many_cells.xls.gz"), "wb", compresslevel=9, mtime=0) as z:
        z.write(ole_file({"Workbook": workbook8([("S1", body)])}))
    # a comment character ends the row of the cell that holds it (what follows it in the row is not read)
    wb = xlwt.Workbook(); ws = wb.add_sheet("S")
    for c, v in enumerate(["a", "b", "c", "d", "e"]):
        ws.write(0, c, v)
    for r, row in enumerate([[1, "x #c", 3, 4, 5], [2, "y", 3, "# note", 9], [3, "z", 5, "w", 7]], start=1):
        for c, v in enumerate(row):
            ws.write(r, c, v)
    wb.save(fx("xls_comment.xls"))
    # messages: a stream size past 32 bits in a file of 512-byte sectors, and a shared string table that claims 0xFFFFFFFF strings
    plain = bytearray(ole_file({"Workbook": workbook8([("S1", number(0, 0, 1.0))])}))
    name_at = bytes(plain).index("Workbook".encode("utf-16-le"))
    plain[name_at + 124:name_at + 128] = struct.pack("<I", 1)
    open(fx("xls_stream_size_64.xls"), "wb").write(bytes(plain))
    sst_claim = rec(0xFC, struct.pack("<II", 0xFFFFFFFF, 0xFFFFFFFF) + b"\0" * 8)
    open(fx("xls_sst_claim.xls"), "wb").write(ole_file({"Workbook": workbook8([("S1", number(0, 0, 1.0))], extra_globals=sst_claim)}))
    # a number that is not finite is a missing cell
    nan = struct.pack("<d", float("nan")); inf = struct.pack("<d", float("inf"))
    body = number(0, 0, 1.0) + rec(0x203, struct.pack("<HHH", 1, 0, 0) + nan) + rec(0x203, struct.pack("<HHH", 2, 0, 0) + inf) + number(3, 0, 4.0)
    open(fx("xls_nonfinite.xls"), "wb").write(ole_file({"Workbook": workbook8([("S1", body)])}))
    body = number(0, 0, 1.0) + rec(0x203, struct.pack("<HHH", 1, 0, 0) + nan) + number(2, 0, 4.0)
    open(fx("xls_nan.xls"), "wb").write(ole_file({"Workbook": workbook8([("S1", body)])}))
    # the same in RK cells and formula results (an RK holds the high 30 bits of a double) and in the first row
    for tag, bits in (("nan", 0x7FF80000), ("inf", 0x7FF00000), ("ninf", 0xFFF00000)):
        body = number(0, 0, 1.0) + rec(0x27E, struct.pack("<HHHI", 1, 0, 0, bits)) + number(2, 0, 4.0)
        open(fx("xls_rk_%s.xls" % tag), "wb").write(ole_file({"Workbook": workbook8([("S1", body)])}))
    for tag, value in (("nan", float("nan")), ("inf", float("inf"))):
        body = number(0, 0, 1.0) + formula_num(1, 0, value) + number(2, 0, 4.0)
        open(fx("xls_fmla_%s.xls" % tag), "wb").write(ole_file({"Workbook": workbook8([("S1", body)])}))
    body = formula_num(0, 0, 3.5) + formula_special(1, 0, 1, 1) + formula_special(2, 0, 1, 0) + formula_special(3, 0, 2, 0x2A) + formula_special(4, 0, 3)
    body += formula_special(5, 0, 0) + string_rec("from formula") + formula_num(6, 0, 7.0)
    body += formula_special(7, 0, 0) + rec(0x04BC, b"\0" * 10) + string_rec("after shared")
    body += boolerr(8, 0, 1) + boolerr(9, 0, 0x2A, 1) + number(10, 0, 5.0)
    # a formula's text longer than a record continues in a CONTINUE record
    big = "z" * 9000
    body += formula_special(11, 0, 0) + rec(0x207, struct.pack("<HB", len(big), 0) + big[:8000].encode()) + rec(0x3C, bytes([0]) + big[8000:].encode())
    open(fx("xls_formulas.xls"), "wb").write(ole_file({"Workbook": workbook8([("S1", body)])}))
    # the same cell twice: the last one wins; a blank record is not a cell
    body = number(0, 0, 1.0) + number(0, 0, 2.0) + rec(0x201, struct.pack("<HHH", 1, 0, 0)) + number(2, 0, 3.0)
    open(fx("xls_last_wins.xls"), "wb").write(ole_file({"Workbook": workbook8([("S1", body)])}))
    fm = [(164, "yyyy-mm-dd"), (165, "0.00"), (166, "hh:mm")]
    for d1904 in (False, True):
        g = bof(8, 5) + rec(0x42, struct.pack("<H", 1200)) + rec(0x22, struct.pack("<H", 1 if d1904 else 0))
        for k, t in fm:
            g += rec(0x41E, struct.pack("<HHB", k, len(t), 0) + t.encode())
        g += XF8 + xf8(164) + xf8(165) + xf8(166) + xf8(14) + xf8(100)
        sh = (number(0, 0, 40000.5, 1) + number(1, 0, 1.0, 1) + number(2, 0, 0.25, 3) + number(3, 0, 3.5, 2) + number(4, 0, -5.0, 1)
              + number(5, 0, 3e9, 1) + number(6, 0, 61.0, 4) + number(7, 0, 59.0, 4) + number(8, 0, 60.0, 4) + number(9, 0, 7.0, 5)
              + number(10, 0, 0.0, 1) + number(11, 0, 1.0, 4))
        pos0 = len(g) + len(boundsheet8(0, "S1")) + len(EOF_REC)
        data = g + boundsheet8(pos0, "S1") + EOF_REC + bof(8, 0x10) + sh + EOF_REC
        open(fx("xls_formats%s.xls" % ("1904" if d1904 else "")), "wb").write(ole_file({"Workbook": data}))
    glob = bof(8, 5) + rec(0x2F, struct.pack("<HHH", 1, 1, 1) + b"\0" * 50) + EOF_REC
    open(fx("xls_encrypted.xls"), "wb").write(ole_file({"Workbook": glob.ljust(4200, b"\0")}))
    open(fx("xls_encrypted_package.xls"), "wb").write(ole_file({"EncryptionInfo": b"\4\0\4\0" * 20, "EncryptedPackage": b"\0" * 5000}))
    body = number(0, 0, 1.0) + number(65535, 255, 2.0)
    open(fx("xls_sparse_huge.xls"), "wb").write(ole_file({"Workbook": workbook8([("S1", body)])}))
    # compound file layouts
    sheet = number(0, 0, 3.5) + number(1, 0, 4.5)
    small = workbook8([("S1", sheet)])
    open(fx("xls_ole_mini.xls"), "wb").write(ole_file({"Workbook": small}))
    open(fx("xls_ole_master.xls"), "wb").write(ole_file({"Workbook": small.ljust(5000, b"\0")}, force_master_chain=True))
    open(fx("xls_ole_sector4096.xls"), "wb").write(ole_file({"Workbook": small.ljust(5000, b"\0")}, sector=4096))
    open(fx("xls_ole_book.xls"), "wb").write(ole_file({"Other": b"\0" * 100, "Book": small}))


def build_old():
    from biffwriter import old_sheet, number2, integer2, label2, boolerr2, label3, workbook5
    cells = [label2(0, 0, "a"), label2(0, 1, "b"), number2(1, 0, 3.0), number2(1, 1, 4.5), integer2(2, 0, 7), boolerr2(2, 1, 1),
             boolerr2(3, 0, 0x2A, 1), number2(3, 1, 40000.0, fmt=2), label2(4, 0, "é"), integer2(4, 1, 65535)]
    open(fx("xls_biff2_plain.xls"), "wb").write(old_sheet(2, cells, formats=[(0, "General"), (1, "0"), (2, "yyyy-mm-dd")], dim=(0, 5, 0, 2)))
    fm = [(0, "General"), (1, "yyyy-mm-dd"), (2, "0.00")]
    cells = [label3(0, 0, "d"), label3(0, 1, "n")] + [rec(0x203, struct.pack("<HHHd", i, 0, 1, 40000.0 + i)) for i in range(1, 4)] + \
            [rec(0x203, struct.pack("<HHHd", i, 1, 2, i + 0.5)) for i in range(1, 4)]
    open(fx("xls_biff3.xls"), "wb").write(old_sheet(3, cells, formats=fm, xfs=[0, 1, 2], dim=(0, 4, 0, 2)))
    open(fx("xls_biff4.xls"), "wb").write(old_sheet(4, cells, formats=fm, xfs=[0, 1, 2], dim=(0, 4, 0, 2)))
    cells = [label3(0, 0, "n")] + [rec(0x203, struct.pack("<HHHd", i, 0, 0, float(i))) for i in range(1, 4)]
    open(fx("xls_biff4_noformat.xls"), "wb").write(old_sheet(4, cells, xfs=[0], dim=(0, 4, 0, 1)))
    pages = [("1251", "cp1251", "привет", "Лист"), ("1252", "cp1252", "café €", "S€"), ("932", "cp932", "日本語", "シート"),
             ("437", "cp437", "é░▒", "S"), ("10000", "mac_roman", "é€", "S"), ("1253", "cp1253", "Ωμέγα", "Φύλλο"), ("1250", "cp1250", "żółć", "Arkusz")]
    for page, enc, text, sheet_name in pages:
        body = label3(0, 0, "h", enc) + label3(1, 0, text, enc) + label3(2, 0, "abc")
        open(fx("xls_biff5_cp%s.xls" % page), "wb").write(ole_file({"Book": workbook5([(sheet_name, body)], codepage=int(page), enc=enc)}))
    # code page 950: the pairs with lead bytes C6 and C7 are Windows' own (the decoder behind "big5" has other characters there)
    cp950_text = "ab".encode() + bytes([0xC6, 0xA1]) + b"cd" + bytes([0xA4, 0x40, 0xC7, 0xB3, 0xC6, 0xD3]) + b"e"
    body = label3(0, 0, "h") + rec(0x204, struct.pack("<HHHH", 1, 0, 0, len(cp950_text)) + cp950_text)
    open(fx("xls_biff5_cp950_leads.xls"), "wb").write(ole_file({"Book": workbook5([("S", body)], codepage=950, enc="cp950")}))
    # a byte the code page does not define: xlrd's decoder raises, so the read is an Err naming the byte and the page
    bad = label3(0, 0, "h") + rec(0x204, struct.pack("<HHHH", 1, 0, 0, 3) + b"a\x81b")
    open(fx("xls_biff5_undefined_byte.xls"), "wb").write(ole_file({"Book": workbook5([("S", bad)], codepage=1252, enc="cp1252")}))


def build_libre():
    wbx = openpyxl.Workbook(); w = wbx.active; w.title = "F"
    w.append(["num", "str", "err", "bool", "date", "empty_s", "blank"])
    for i in range(1, 8):
        w.append([f"={i}*2", f'="s"&{i}', f"=1/({i}-3)", f"={i}>3", f"=DATE(2020,{i},1)", '=""', None])
    w["H1"] = "tail"
    w2 = wbx.create_sheet("Texts")
    for i in range(1, 30):
        w2.append([f"line {i} " + "é" * (i % 5), i * 1.1, i])
    with tempfile.TemporaryDirectory() as d:
        wbx.save(os.path.join(d, "xls_libre.xlsx"))
        subprocess.run([SOFFICE, "--headless", "--convert-to", "xls", "--outdir", d, os.path.join(d, "xls_libre.xlsx")], capture_output=True)
        os.replace(os.path.join(d, "xls_libre.xls"), fx("xls_libre.xls"))
    # an .xlsx whose name says .xls, and an .xls whose name says nothing
    wbx = openpyxl.Workbook(); wbx.active.append(["a", "b"]); wbx.active.append([1, "x"]); wbx.save(fx("xls_sniff_xlsx.xls"))
    open(fx("xls_sniff.dat"), "wb").write(open(fx("xls_basic.xls"), "rb").read())


def build_review_extra():
    """LibreOffice-converted workbooks (dates, formulas, Unicode, merged cells, a hidden sheet) and encrypted workbooks."""
    import datetime
    # 1. dates and times in several formats, with a hidden sheet between two visible ones
    wb = openpyxl.Workbook(); w = wb.active; w.title = "Dates"
    w.append(["day", "stamp", "time", "text date", "serial"])
    formats = ["yyyy-mm-dd", "dd/mm/yyyy hh:mm", "hh:mm:ss", "@", "0.00"]
    for i in range(1, 15):
        row = [datetime.date(2019 + i % 3, 1 + i % 12, 1 + (i * 3) % 28), datetime.datetime(2000 + i, 1 + i % 12, 2, i % 24, (i * 7) % 60, (i * 11) % 60),
               datetime.time(i % 24, (i * 5) % 60, (i * 13) % 60), "2020-01-%02d" % i, 40000.25 + i]
        w.append(row)
        for k, f in enumerate(formats):
            w.cell(row=w.max_row, column=k + 1).number_format = f
    h = wb.create_sheet("Hidden")
    h.sheet_state = "hidden"
    h.append(["secret", "n"])
    for i in range(5):
        h.append(["s%d" % i, i])
    v = wb.create_sheet("After")
    v.append(["a", "b"]); v.append([7, 2.5]); v.append([None, "x"])
    # 2. formulas of every cached type
    f = wb.create_sheet("Formulas")
    f.append(["sum", "text", "bool", "err", "date", "lookup", "nested"])
    for i in range(1, 12):
        f.append([f"=SUM(1,{i})", f'=UPPER("ab{i}")', f"=AND({i}>3,{i}<9)", f"=1/({i}-5)", f"=DATE(2021,{1 + i % 12},{i})",
                  f"=VLOOKUP({i % 4},{{0,\"zero\";1,\"one\";2,\"two\"}},2,FALSE)", f'=IF({i}>6,"big","small")&{i}'])
    # 3. Unicode: every plane, combining marks, right-to-left, long cells
    u = wb.create_sheet("Unicode")
    u.append(["script", "text"])
    for name, t in [("latin", "café Zoë Ångström"), ("greek", "Αθήνα άλφα"), ("cyrillic", "Привет, мир"), ("cjk", "日本語の文字 漢字 한국어"),
                    ("arabic", "مرحبا بالعالم"), ("hebrew", "שלום עולם"), ("emoji", "party \U0001F389 and \U0001F600"), ("math", "\U0001D54F = \u221A2"),
                    ("combining", "e\u0301 n\u0303"), ("long", "x" * 700 + "é"), ("spaces", "  padded  "), ("quote", 'say "hi"')]:
        u.append([name, t])
    # 4. merged cells: the value is in the top-left cell only
    m = wb.create_sheet("Merged")
    m.append(["g", "h", "i"])
    m.append(["wide", None, 1]); m.append(["tall", 2, 3]); m.append([None, 4, 5]); m.append(["x", 6, 7])
    m.merge_cells("A2:B2"); m.merge_cells("A3:A4")
    with tempfile.TemporaryDirectory() as d:
        wb.save(os.path.join(d, "xls_libre2.xlsx"))
        subprocess.run([SOFFICE, "--headless", "--convert-to", "xls", "--outdir", d, os.path.join(d, "xls_libre2.xlsx")], capture_output=True)
        os.replace(os.path.join(d, "xls_libre2.xls"), fx("xls_libre2.xls"))
    # encrypted workbooks: the FILEPASS record after the first BOF, three kinds (XOR, RC4, RC4 CryptoAPI), for BIFF8 and BIFF5
    body = number(0, 0, 1.0) + number(1, 0, 2.0)
    plain8 = workbook8([("S1", body)])
    n = struct.unpack("<H", plain8[2:4])[0]
    kinds = {"xor": struct.pack("<HHH", 0, 0xABCD, 0x1234), "rc4": struct.pack("<HHH", 1, 1, 1) + b"\x11" * 48,
             "rc4api": struct.pack("<HHH", 1, 3, 2) + b"\x22" * 60}
    for kind, payload in kinds.items():
        data = plain8[: 4 + n] + rec(0x2F, payload) + plain8[4 + n:]
        open(fx("xls_filepass_%s.xls" % kind), "wb").write(ole_file({"Workbook": data}))
    import xlrd
    for kind in kinds:
        try:
            xlrd.open_workbook(fx("xls_filepass_%s.xls" % kind))
            raise SystemExit("xlrd read an encrypted file: " + kind)
        except xlrd.XLRDError as e:
            assert "encrypted" in str(e).lower() or "password" in str(e).lower(), e


def build_big_sst():
    wb = xlwt.Workbook(); ws = wb.add_sheet("S1")
    ws.write(0, 0, "txt")
    import random
    random.seed(5)
    for i in range(1, 700):
        ws.write(i, 0, ("row%d-" % i) * random.randint(1, 40) + ("é" if i % 7 == 0 else "") + ("日本語" if i % 11 == 0 else ""))
    wb.save(fx("xls_sst_big.xls"))


# ---------------------------------------------------------------------------------------------- cases
def main():
    build_basic(); build_biff8_edges(); build_old(); build_libre(); build_review_extra(); build_big_sst()
    c = C.case
    c("basic", 'frame_read_excel("%s")' % rel("xls_basic.xls"), read("xls_basic.xls"))
    c("basic_by_content", 'frame_read_excel("%s")' % rel("xls_sniff.dat"), read("xls_basic.xls"))
    c("xlsx_named_xls", 'frame_read_excel("%s")' % rel("xls_sniff_xlsx.xls"), pd.read_excel(fx("xls_sniff_xlsx.xls")))
    c("sheet_by_name", 'frame_read_excel_sheet("%s", "Second one")' % rel("xls_basic.xls"), read("xls_basic.xls", sheet_name="Second one"))
    c("sheet_by_position", call("xls_basic.xls", 'excel_read_with_sheet(excel_read_options(), "", 1)'), read("xls_basic.xls", sheet_name=1))
    c("header_none", call("xls_basic.xls", "excel_read_with_header(excel_read_options(), [])"), read("xls_basic.xls", header=None))
    c("skiprows", call("xls_basic.xls", "excel_read_with_skiprows(excel_read_options(), 2, [])"), mangle(read("xls_basic.xls", skiprows=2)))
    c("usecols_range", call("xls_basic.xls", 'excel_read_with_usecols(excel_read_options(), "A:C", [])'), read("xls_basic.xls", usecols="A:C"))
    c("usecols_names", call("xls_basic.xls", 'excel_read_with_usecols(excel_read_options(), "", ["s", "i"])'), read("xls_basic.xls", usecols=["s", "i"])[["i", "s"]])
    c("nrows", call("xls_basic.xls", "excel_read_with_nrows(excel_read_options(), 2, 0)"), read("xls_basic.xls", nrows=2))
    c("skipfooter", call("xls_basic.xls", "excel_read_with_nrows(excel_read_options(), -1, 1)"), read("xls_basic.xls", skipfooter=1))
    c("names", call("xls_basic.xls", 'excel_read_with_names(excel_read_options(), ["a", "b", "c", "d", "e", "f", "g"])'), read("xls_basic.xls", names=["a", "b", "c", "d", "e", "f", "g"], header=0))
    c("index_col", call("xls_basic.xls", 'excel_read_with_index_col(excel_read_options(), ["i"])'), read("xls_basic.xls", index_col=0))
    c("date1904", 'frame_read_excel("%s")' % rel("xls_date1904.xls"), read("xls_date1904.xls"))
    c("dates_times_formats", 'frame_read_excel("%s")' % rel("xls_dates.xls"), read("xls_dates.xls"))
    c("sheet_second_times", 'frame_read_excel_sheet("%s", "Second one")' % rel("xls_dates.xls") if False else 'frame_read_excel("%s")' % rel("xls_formats.xls"), read("xls_formats.xls"))
    c("formats_1904", 'frame_read_excel("%s")' % rel("xls_formats1904.xls"), read("xls_formats1904.xls"))
    for limit in (8224, 60, 31, 20, 17):
        c("sst_cut_%d" % limit, 'frame_read_excel("%s")' % rel("xls_sst_cut_%d.xls" % limit), read("xls_sst_cut_%d.xls" % limit))
    c("sst_big", 'frame_read_excel("%s")' % rel("xls_sst_big.xls"), read("xls_sst_big.xls"))
    c("rk_mulrk_numbers", 'frame_read_excel("%s")' % rel("xls_rk_mulrk.xls"), read("xls_rk_mulrk.xls"))
    # pandas reads infinity; a Float64 cannot hold it, so Guion refuses the file and says so. NaN is a missing cell in both.
    C.case_assert("infinity_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "infinity"))' % rel("xls_nonfinite.xls"))
    c("nan_is_missing", 'frame_read_excel("%s")' % rel("xls_nan.xls"), read("xls_nan.xls"))
    c("rk_nan_is_missing", 'frame_read_excel("%s")' % rel("xls_rk_nan.xls"), read("xls_rk_nan.xls"))
    c("fmla_nan_is_missing", 'frame_read_excel("%s")' % rel("xls_fmla_nan.xls"), read("xls_fmla_nan.xls"))
    for tag in ("rk_inf", "rk_ninf", "fmla_inf"):
        C.case_assert(tag + "_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "infinity"))' % rel("xls_%s.xls" % tag))
    nohead = "excel_read_with_header(excel_read_options(), [])"
    c("formula_results", call("xls_formulas.xls", nohead), read("xls_formulas.xls", header=None))
    c("last_record_wins", call("xls_last_wins.xls", nohead), read("xls_last_wins.xls", header=None))
    c("libreoffice_formulas", 'frame_read_excel("%s")' % rel("xls_libre.xls"), read("xls_libre.xls"))
    c("libreoffice_second_sheet", 'frame_read_excel_sheet("%s", "Texts")' % rel("xls_libre.xls"), read("xls_libre.xls", sheet_name="Texts"))
    for name in ("ole_mini", "ole_master", "ole_book"):
        c(name, 'frame_read_excel("%s")' % rel("xls_%s.xls" % name), read("xls_%s.xls" % name))
    for name in ("biff2_plain", "biff3", "biff4", "biff4_noformat", "biff5_cp1251", "biff5_cp1252", "biff5_cp932", "biff5_cp437", "biff5_cp10000", "biff5_cp1253", "biff5_cp1250"):
        c(name, 'frame_read_excel("%s")' % rel("xls_%s.xls" % name), read("xls_%s.xls" % name))
    # real workbooks from the calamine repository (see fixtures/binary/README.md)
    for name in sorted(os.listdir(os.path.join(FIX, "calamine"))):
        if not name.endswith(".xls"):
            continue
        path = os.path.join(FIX, "calamine", name)
        label = "real_" + name[:-4].replace("-", "_")
        try:
            want = na_ints(pd.read_excel(path))
        except Exception:
            want = None
        if want is None:
            C.case_assert(label + "_is_err", '    assert(not is_ok(frame_read_excel("%s")))' % rel("calamine/" + name))
        else:
            c(label, 'frame_read_excel("%s")' % rel("calamine/" + name), want)
    # sheet names, in order
    names = pd.ExcelFile(fx("xls_basic.xls")).sheet_names
    C.case_assert("sheet_names", '    assert(unwrap(excel_sheet_names("%s")) == [%s])' % (rel("xls_basic.xls"), ", ".join('"%s"' % n for n in names)))
    names = pd.ExcelFile(fx("xls_biff5_cp1251.xls")).sheet_names
    C.case_assert("sheet_names_code_page", '    assert(unwrap(excel_sheet_names("%s")) == [%s])' % (rel("xls_biff5_cp1251.xls"), ", ".join('"%s"' % n for n in names)))
    all_sheets = pd.read_excel(fx("xls_basic.xls"), sheet_name=None)
    C.case_assert("all_sheets", '    let all = unwrap(frame_read_excel_all("%s"))\n    assert(map_has(all, "Data") and map_has(all, "Second one"))\n    assert(frame_rows(unwrap(map_get(all, "Data"))) == %d)' % (rel("xls_basic.xls"), len(all_sheets["Data"])))
    # LibreOffice workbooks: each sheet against pandas, in the workbook's order (the hidden one included), and the whole workbook
    allp = pd.read_excel(fx("xls_libre2.xls"), sheet_name=None)
    names = list(allp)
    assert names == ["Dates", "Hidden", "After", "Formulas", "Unicode", "Merged"], names
    C.case_assert("libre2_sheet_names_in_order", '    assert(unwrap(excel_sheet_names("%s")) == [%s])' % (rel("xls_libre2.xls"), ", ".join('"%s"' % n for n in names)))
    for k, nm in enumerate(names):
        c("libre2_" + nm.lower(), 'frame_read_excel_sheet("%s", "%s")' % (rel("xls_libre2.xls"), nm), na_ints(allp[nm]))
        c("libre2_sheets_%d" % k, 'Ok(unwrap(frame_read_excel_sheets("%s", excel_read_options()))[%d])' % (rel("xls_libre2.xls"), k), na_ints(allp[nm]))
        c("libre2_all_" + nm.lower(), 'Ok(unwrap(map_get(unwrap(frame_read_excel_all("%s")), "%s")))' % (rel("xls_libre2.xls"), nm), na_ints(allp[nm]))
    C.case_assert("libre2_all_has_every_sheet", '    let all = unwrap(frame_read_excel_all("%s"))\n    assert(%s)' % (rel("xls_libre2.xls"), " and ".join('map_has(all, "%s")' % n for n in names)))
    # encrypted: xlrd refuses the three kinds, so does the reader, naming the encryption
    for kind in ("xor", "rc4", "rc4api"):
        C.case_assert("filepass_%s_is_err" % kind, '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "encrypted"))' % rel("xls_filepass_%s.xls" % kind))
    # refusals
    C.case_assert("encrypted_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "encrypted"))' % rel("xls_encrypted.xls"))
    C.case_assert("password_protected_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "password"))' % rel("xls_encrypted_package.xls"))
    C.case_assert("sector_4096_reads", '    let got = frame_read_excel("%s")\n    assert(is_ok(got))\n    assert(frame_rows(unwrap(got)) == 1)' % rel("xls_ole_sector4096.xls"))
    C.case_assert("used_range_over_the_limit_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "allocation"))' % rel("xls_sparse_huge.xls"))
    C.case_assert("missing_sheet_is_err", '    assert(not is_ok(frame_read_excel_sheet("%s", "nope")))' % rel("xls_basic.xls"))
    C.case("big_stream_in_windows", 'frame_read_excel_bytes(unwrap(source_read_bytes("%s", "infer")), excel_read_options())' % rel("xls_big_stream.xls.gz"),
           na_ints(pd.read_excel("/tmp/_xls_big_stream.xls", header=0)))
    C.case_assert("many_cells_read_at_default_limits", '''    let frame = unwrap(frame_read_excel_bytes(unwrap(source_read_bytes("%s", "infer")), excel_read_with_header(excel_read_options(), [])))
    assert(frame_rows(frame) == 42000)
    assert(len(frame_names(frame)) == 25)
    assert(column_sum(unwrap(frame_column(frame, "0"))) == 42000.0)
    assert(column_sum(unwrap(frame_column(frame, "24"))) == 42000.0 * 25.0)
''' % rel("xls_many_cells.xls.gz"))
    c("comment_ends_the_row", call("xls_comment.xls", 'excel_read_with_comment(excel_read_options(), "#")'), read("xls_comment.xls", comment="#"))
    c("cp950_c6_c7_leads", 'frame_read_excel("%s")' % rel("xls_biff5_cp950_leads.xls"), read("xls_biff5_cp950_leads.xls"))
    C.case_assert("undefined_code_page_byte_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "byte 129"))\n    assert(text_contains(error(got).message, "1252"))' % rel("xls_biff5_undefined_byte.xls"))
    C.case_assert("stream_size_out_of_range_message", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "out of range"))' % rel("xls_stream_size_64.xls"))
    C.case_assert("sst_claim_message_is_unsigned", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "4294967295"))' % rel("xls_sst_claim.xls"))
    # damaged files: every cut and a fixed set of changed bytes must come back (Ok or Err) at once
    import random
    random.seed(20261219)
    for name in ("xls_basic.xls", "xls_sst_cut_20.xls", "xls_formulas.xls", "xls_biff3.xls", "xls_biff5_cp1251.xls", "xls_libre.xls"):
        size = os.path.getsize(fx(name))
        flips = [(random.randrange(size), random.randrange(256)) for _ in range(60)]
        step = max(1, size // 150)  # a read scans the stream as eight bytes a byte and keeps it until the test ends
        body = ['    let data = unwrap(read_bytes("%s"))' % rel(name),
                '    var n = 0', '    var seen = 0',
                '    while n < len(data):',
                '        let got = frame_read_excel_bytes(bytes_slice(data, 0, n), excel_read_options())',
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '        set n = n + %d' % step,
                '    let flips = [%s]' % ", ".join("[%d, %d]" % f for f in flips),
                '    for flip in flips:',
                '        let changed = bytes_to_ints(data)',
                '        let broken = bytes_from_ints(list_set(changed, flip[0], flip[1]))',
                '        let got = frame_read_excel_bytes(broken, excel_read_options())',
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '    assert(seen >= 0)']
        C.case_assert("damaged_" + name.replace(".xls", "").replace("xls_", ""), "\n".join(body))
    # hostile BIFF2 to BIFF4 files (no compound file around them, so a record header is where it appears): every record's length
    # set to a value that is wrong (0, one more, one less, 0xFFFF, 0x8000) and its type changed to every other type the reader knows
    for name in ("xls_biff2_plain.xls", "xls_biff3.xls", "xls_biff4.xls", "xls_biff4_noformat.xls"):
        data = open(fx(name), "rb").read()
        at, heads = 0, []
        while at + 4 <= len(data):
            typ, n = struct.unpack("<HH", data[at:at + 4])
            heads.append((at, typ, n))
            at += 4 + n
        muts = []
        for at, typ, n in heads[:60]:
            for bad in (0, n + 1, max(n - 1, 0), 0xFFFF, 0x8000):
                if bad != n:
                    muts.append([at + 2, bad & 255, (bad >> 8) & 255])
            for other in (0x0009, 0x0209, 0x0409, 0x0809, 0x0203, 0x0003, 0x027E, 0x00FD, 0x0001, 0x0006, 0x0085, 0x0014, 0x0004, 0x00FC, 0x000A):
                if other != typ:
                    muts.append([at, other & 255, (other >> 8) & 255])
        body = ['    let data = unwrap(read_bytes("%s"))' % rel(name),
                '    let ints = bytes_to_ints(data)',
                '    let muts = [%s]' % ", ".join("[%d, %d, %d]" % tuple(m) for m in muts),
                '    var seen = 0',
                '    for m in muts:',
                '        let a = list_set(list_set(ints, m[0], m[1]), m[0] + 1, m[2])',
                '        let got = frame_read_excel_bytes(bytes_from_ints(a), excel_read_options())',
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '    assert(seen >= 0)']
        C.case_assert("hostile_" + name.replace(".xls", "").replace("xls_", ""), "\n".join(body))
    C.write(os.path.join(PKG_DIR, "tests_xls.gu"))


PKG_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames")
main()

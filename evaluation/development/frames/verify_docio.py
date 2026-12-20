"""Files written by `frames` (xlsx, ods, XML, SQLite, Parquet) read with pandas, openpyxl, odfpy and pyarrow.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore verify_docio.py

Runs packages/frames/write_docio_samples.gu with the release CLI (target/release/guion, or the first argument),
then checks every file opens in the other tools with the same values. Exits nonzero on the first difference.
"""

import os
import sqlite3
import subprocess
import sys
import warnings

import openpyxl
import pandas as pd
import pyarrow.parquet as pq

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
PKG = os.path.join(ROOT, "packages", "frames")
GUION = sys.argv[1] if len(sys.argv) > 1 else os.path.join(ROOT, "target", "release", "guion")
OUT = os.path.join(PKG, "fixtures", "docio", "out")
failures = []


def check(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else "  " + str(detail)))
    if not ok:
        failures.append(name)


def same(a, b):
    return a.reset_index(drop=True).equals(b.reset_index(drop=True))


subprocess.run([GUION, "run", "write_docio_samples.gu"], cwd=PKG, check=True)
p = lambda name: os.path.join(OUT, name)
want = pd.DataFrame({
    "i": [1, 2, 3, 4], "f": [1.5, None, 3.25, -4.0], "s": ["a", "b c", None, "=SUM(1)"], "b": [True, False, True, True],
    "d": pd.to_datetime(["2020-01-01 00:00:00", "2021-06-15 12:30:00", "2022-12-31 23:59:59", "2000-02-29 00:00:00"]),
})
want["d"] = want["d"].astype("datetime64[us]")


def frame_diff(got, expected):
    if list(got.columns) != list(expected.columns):
        return "columns %s vs %s" % (list(got.columns), list(expected.columns))
    for c in expected.columns:
        a, b = got[c].reset_index(drop=True), expected[c].reset_index(drop=True)
        if not (a.isna().equals(b.isna()) and (a.dropna().astype(str) == b.dropna().astype(str)).all()):
            return "column %s: %s vs %s" % (c, a.tolist(), b.tolist())
    return ""


d = pd.read_excel(p("basic.xlsx"))
check("xlsx basic read by pandas", frame_diff(d, want) == "", frame_diff(d, want))
check("xlsx string starting with = stays a string", d["s"].iloc[3] == "=SUM(1)", d["s"].iloc[3])
wb = openpyxl.load_workbook(p("basic.xlsx"))
ws = wb["Data"]
check("xlsx openpyxl value types", ws["A2"].value == 1 and ws["D2"].value is True and ws["E2"].number_format == "YYYY-MM-DD HH:MM:SS" and ws["C5"].data_type == "s", (ws["E2"].number_format, ws["C5"].data_type))
d = pd.read_excel(p("index.xlsx"))
check("xlsx index column", list(d.columns)[:2] == ["Unnamed: 0", "i"] and d["Unnamed: 0"].tolist() == [0, 1, 2, 3], list(d.columns))
wb = openpyxl.load_workbook(p("formulas.xlsx"))
check("xlsx strings_to_formulas writes a formula", wb["Data"]["C5"].data_type == "f" and wb["Data"]["C5"].value == "=SUM(1)", (wb["Data"]["C5"].data_type, wb["Data"]["C5"].value))
wb = openpyxl.load_workbook(p("layout.xlsx"))
ws = wb["Data"]
check("xlsx startrow startcol freeze panes", ws["B3"].value == "i" and ws["B4"].value == 1 and ws.freeze_panes == "B4", (ws["B3"].value, ws.freeze_panes))
check("xlsx na_rep and float_format", ws["C5"].value == "-" and ws["C4"].value == 1.5, (ws["C5"].value, ws["C4"].value))
wb = openpyxl.load_workbook(p("mac.xlsx"))
check("xlsx 1904 workbook flag", wb.epoch == openpyxl.utils.datetime.CALENDAR_MAC_1904, wb.epoch)
d = pd.read_excel(p("mac.xlsx"))
check("xlsx 1904 dates read back", frame_diff(d, want) == "", frame_diff(d, want))
wb = openpyxl.load_workbook(p("styled.xlsx"))
ws = wb["Data"]
check("xlsx cell styles", ws["A2"].font.b and ws["A2"].font.name == "Arial" and ws["A2"].fill.fgColor.rgb == "00FFFF00" or ws["A2"].fill.fgColor.rgb == "FFFFFF00", (ws["A2"].font.name, ws["A2"].fill.fgColor.rgb))
check("xlsx style border and format", ws["A4"].border.left.style == "thin" and ws["A4"].number_format == "0.000", (ws["A4"].border.left.style, ws["A4"].number_format))
wb = openpyxl.load_workbook(p("multi.xlsx"))
check("xlsx append: sheets", wb.sheetnames == ["One", "Two", "Three"], wb.sheetnames)
check("xlsx append: replaced sheet", wb["One"]["A1"].value == "z" and wb["One"]["A2"].value == "new" and wb["One"]["B1"].value is None, (wb["One"]["A1"].value, wb["One"]["A2"].value))
check("xlsx append: overlay keeps old cells", wb["Two"]["A1"].value == "i" and wb["Two"]["B3"].value == "new" and wb["Two"]["B2"].value == "z" and wb["Two"]["C2"].value == "a" and wb["Two"]["A1"].value == "i", [(c.coordinate, c.value) for c in wb["Two"][2]])
d = pd.read_excel(p("basic.ods"), engine="odf")
check("ods basic read by pandas", frame_diff(d, want) == "", frame_diff(d, want))
d = pd.read_xml(p("rows.xml"), parser="etree")
check("xml written, read by pandas", d["i"].tolist() == [1, 2, 3, 4] and d["s"].tolist()[:2] == ["a", "b c"], d.to_dict("list"))
d = pd.read_xml(p("rows_attr.xml"), parser="etree")
check("xml attr_cols/elem_cols", list(d.columns) == ["i", "s", "f"], list(d.columns))
con = sqlite3.connect(p("written.sqlite"))
d = pd.read_sql("select * from t", con)
check("sql to_sql then pandas read_sql", len(d) == 8 and d["i"].tolist() == [1, 2, 3, 4, 1, 2, 3, 4], d.shape)
schema = dict((r[1], r[2]) for r in con.execute("pragma table_info(t)"))
check("sql column types", schema == {"i": "INTEGER", "f": "REAL", "s": "TEXT", "b": "INTEGER", "d": "TEXT"}, schema)
check("sql timestamps as ISO text", con.execute("select d from t limit 1").fetchone()[0] == "2020-01-01 00:00:00", con.execute("select d from t limit 1").fetchone())
check("sql index label", [r[1] for r in con.execute("pragma table_info(ix)")][0] == "rowid2", [r[1] for r in con.execute("pragma table_info(ix)")])
d = pd.read_parquet(p("cats.parquet"))
check("parquet category read by pandas", str(d["c"].dtype) == "category" and list(d["c"].cat.categories) == ["b", "a", "z"] and d["c"].cat.ordered, (d["c"].dtype, list(d["c"].cat.categories) if str(d["c"].dtype) == "category" else None))
check("parquet pandas metadata present", b"pandas" in pq.ParquetFile(p("cats.parquet")).metadata.metadata and b"ARROW:schema" in pq.ParquetFile(p("cats.parquet")).metadata.metadata)
d = pd.read_parquet(p("plain.parquet"))
check("parquet explicit index", d.index.name == "__index_level_0__" or d.index.name is None, d.index.name)
check("parquet values", d["i"].tolist() == [1, 2, 3, 4] and d["s"].tolist()[3] == "=SUM(1)", d.head())
d = pd.read_parquet(p("dataset"))
check("parquet partitioned dataset read by pandas", len(d) == 4 and str(d["b"].dtype) == "category" and sorted(d["i"]) == [1, 2, 3, 4], (d.dtypes.to_dict()))
import shutil
shutil.rmtree(OUT, ignore_errors=True)
print("%d failure(s)" % len(failures))
sys.exit(1 if failures else 0)

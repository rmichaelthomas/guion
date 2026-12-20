"""Document and database readers of `frames` (xlsx, ods, XML, HTML, SQL, Parquet) against pandas 3.1.1.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_docio.py

Builds the fixture files under packages/frames/fixtures/docio with pandas, openpyxl, odfpy, lxml, pyarrow and
sqlite3, computes what pandas reads from each, and writes packages/frames/tests_docio_pandas.gu: one Guion test
for each case, comparing the frame `frame_read_*` gives (one line per column: `name[kind]:cell|cell`) with the
frame pandas gives. The files `verify_docio.py` reads (written by Guion) check the other direction.

Needs the packages of requirements.txt (openpyxl, odfpy, lxml, html5lib, beautifulsoup4, xlsxwriter, pyarrow).
"""

import datetime as dt
import json
import os
import sqlite3
import warnings

import numpy as np
import openpyxl
import pandas as pd
import pyarrow as pa
import pyarrow.parquet as pq

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
PKG = os.path.join(ROOT, "packages", "frames")
FIX = os.path.join(PKG, "fixtures", "docio")
os.makedirs(FIX, exist_ok=True)
CASES = []


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t") + '"'


def fx(name):
    return os.path.join(FIX, name)


def rel(name):
    return "fixtures/docio/" + name


def is_na(v):
    return v is None or v is pd.NA or v is pd.NaT or (isinstance(v, float) and v != v)


def cell(v):
    if is_na(v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return "true" if v else "false"
    if isinstance(v, (int, np.integer)):
        return str(int(v))
    if isinstance(v, (float, np.floating)):
        return repr(float(v))
    if isinstance(v, (pd.Timestamp, dt.datetime)):
        text = pd.Timestamp(v).strftime("%Y-%m-%d %H:%M:%S")
        if pd.Timestamp(v).microsecond:
            text += ".%06d" % pd.Timestamp(v).microsecond
        return text
    if isinstance(v, dt.time):
        return v.strftime("%H:%M:%S")
    if isinstance(v, (pd.Timedelta, dt.timedelta)):
        return str(v)
    return str(v)


def kind_of(series):
    d = series.dtype
    if isinstance(d, pd.CategoricalDtype):
        return "category"
    if pd.api.types.is_bool_dtype(d):
        return "bool"
    if pd.api.types.is_integer_dtype(d):
        return "i64"
    if pd.api.types.is_float_dtype(d):
        return "f64"
    if pd.api.types.is_datetime64_any_dtype(d):
        return "timestamp"
    if pd.api.types.is_timedelta64_dtype(d):
        return "duration"
    present = [v for v in series if not is_na(v)]
    if present and all(isinstance(v, dt.time) for v in present):
        return "time"
    if present and not all(isinstance(v, str) for v in present):
        return "json"
    return "text"


def jcell(v):
    if is_na(v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return json.dumps(bool(v))
    if isinstance(v, (int, np.integer)):
        return json.dumps(int(v))
    if isinstance(v, (float, np.floating)):
        return json.dumps(float(v))
    return json.dumps(str(v))


def dump(df, index_last=False):
    """The lines a Guion `dump` shows for the frame pandas holds."""
    lines = []
    index_names = [n for n in df.index.names if n is not None]
    default_range = isinstance(df.index, pd.RangeIndex) and df.index.name is None and df.index.start == 0 and df.index.step == 1
    if not default_range:
        if index_last:
            data = df.reset_index()
            order = [c for c in data.columns if c not in index_names] + index_names
            data = data[order]
        else:
            data = df.reset_index()
    else:
        data = df
        index_names = []
    lines.append("index=" + ",".join(index_names))
    for name in data.columns:
        series = data[name]
        if isinstance(series.dtype, pd.DatetimeTZDtype):
            series = series.dt.tz_convert("UTC").dt.tz_localize(None)
        kind = kind_of(series)
        if kind == "json":
            cells = [jcell(v) for v in series]
        else:
            cells = [cell(v) for v in series]
        lines.append("%s[%s]:%s" % (name, kind, "|".join(cells)))
    return lines


def lst(lines):
    return "[" + ", ".join(g(x) for x in lines) + "]"


def case(name, call, df, index_last=False, note=""):
    CASES.append((name, call, lst(dump(df, index_last)), note))


def case_lines(name, call, lines):
    CASES.append((name, call, lst(lines), ""))


def mangle(df):
    """Column labels of one text (pandas keeps the int 2 and the text "2" apart; a frame's names are text)."""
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


def flat(df):
    df = df.copy()
    if isinstance(df.columns, pd.MultiIndex):
        df.columns = ["_".join(str(p) for p in c) for c in df.columns]
    return df


def fixture_frame():
    return pd.DataFrame({
        "i": [1, 2, 3, 4],
        "f": [1.5, None, 3.25, -4.0],
        "s": ["a", "b c", None, "d"],
        "b": [True, False, True, True],
        "d": pd.to_datetime(["2020-01-01 00:00:00", "2021-06-15 12:30:00", "2022-12-31 23:59:59", "2000-02-29 00:00:00"]),
        "m": [1, "x", 2.5, None],
        "n": ["1", "2", "3", "4"],
    })


# ---------------------------------------------------------------------------------------------- xlsx
def xlsx_cases():
    df = fixture_frame()
    df.to_excel(fx("basic.xlsx"), index=False, sheet_name="Data")
    case("xlsx_basic", 'frame_read_excel("%s")' % rel("basic.xlsx"), pd.read_excel(fx("basic.xlsx")))
    df.to_excel(fx("index.xlsx"), sheet_name="Data")
    case("xlsx_unnamed_index_column", 'frame_read_excel("%s")' % rel("index.xlsx"), pd.read_excel(fx("index.xlsx")))
    case("xlsx_index_col", 'frame_read_excel_with("%s", excel_read_with_index_col(excel_read_options(), ["Unnamed: 0"]))' % rel("index.xlsx"), named_index(pd.read_excel(fx("index.xlsx"), index_col=0), "Unnamed: 0"))
    case("xlsx_header_none", 'frame_read_excel_with("%s", excel_read_with_header(excel_read_options(), []))' % rel("basic.xlsx"), pd.read_excel(fx("basic.xlsx"), header=None))
    case("xlsx_skiprows", 'frame_read_excel_with("%s", excel_read_with_skiprows(excel_read_options(), 2, []))' % rel("basic.xlsx"), mangle(pd.read_excel(fx("basic.xlsx"), skiprows=2)))
    case("xlsx_usecols_range", 'frame_read_excel_with("%s", excel_read_with_usecols(excel_read_options(), "A:C", []))' % rel("basic.xlsx"), pd.read_excel(fx("basic.xlsx"), usecols="A:C"))
    case("xlsx_usecols_names", 'frame_read_excel_with("%s", excel_read_with_usecols(excel_read_options(), "", ["s", "i"]))' % rel("basic.xlsx"), pd.read_excel(fx("basic.xlsx"), usecols=["s", "i"])[["i", "s"]])
    case("xlsx_nrows", 'frame_read_excel_with("%s", excel_read_with_nrows(excel_read_options(), 3, 0))' % rel("basic.xlsx"), pd.read_excel(fx("basic.xlsx"), nrows=3))
    case("xlsx_skipfooter", 'frame_read_excel_with("%s", excel_read_with_nrows(excel_read_options(), -1, 1))' % rel("basic.xlsx"), pd.read_excel(fx("basic.xlsx"), skipfooter=1))
    case("xlsx_names", 'frame_read_excel_with("%s", excel_read_with_names(excel_read_options(), ["a", "b", "c", "d", "e", "f", "g"]))' % rel("basic.xlsx"), pd.read_excel(fx("basic.xlsx"), names=["a", "b", "c", "d", "e", "f", "g"], header=0))
    # several sheets
    with pd.ExcelWriter(fx("sheets.xlsx")) as w:
        df[["i", "s"]].to_excel(w, sheet_name="First", index=False)
        df[["f", "b"]].to_excel(w, sheet_name="Second one", index=False)
    case("xlsx_sheet_by_name", 'frame_read_excel_sheet("%s", "Second one")' % rel("sheets.xlsx"), pd.read_excel(fx("sheets.xlsx"), sheet_name="Second one"))
    case("xlsx_sheet_by_position", 'frame_read_excel_with("%s", excel_read_with_sheet(excel_read_options(), "", 1))' % rel("sheets.xlsx"), pd.read_excel(fx("sheets.xlsx"), sheet_name=1))
    # openpyxl: layout, errors, times, durations, merged cells, 1904
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "Odd"
    ws["C3"] = "head1"
    ws["D3"] = "head2"
    ws["E3"] = "head3"
    ws["C4"] = 1
    ws["D4"] = "#DIV/0!"
    ws["D4"].data_type = "e"
    ws["E4"] = dt.time(13, 45, 30)
    ws["C5"] = 2.5
    ws["D5"] = True
    ws["E5"] = dt.time(1, 2, 3)
    ws["C6"] = None
    ws["D6"] = "N/A"
    ws["E6"] = dt.time(23, 59, 59)
    ws["C7"] = 4
    ws["D7"] = "NaN"
    ws["E7"] = None
    ws.merge_cells("C8:D8")
    ws["C8"] = "merged"
    ws["E8"] = dt.time(0, 0, 1)
    wb.save(fx("odd.xlsx"))
    case("xlsx_layout_errors_times", 'frame_read_excel("%s")' % rel("odd.xlsx"), pd.read_excel(fx("odd.xlsx")))
    wb = openpyxl.Workbook()
    wb.epoch = openpyxl.utils.datetime.CALENDAR_MAC_1904
    ws = wb.active
    ws.append(["when", "n"])
    ws.append([dt.datetime(2020, 1, 1, 6, 0, 0), 1])
    ws.append([dt.datetime(1999, 12, 31, 18, 30, 0), 2])
    ws.append([dt.datetime(2030, 7, 4, 0, 0, 0), 3])
    wb.save(fx("mac1904.xlsx"))
    case("xlsx_date1904", 'frame_read_excel("%s")' % rel("mac1904.xlsx"), pd.read_excel(fx("mac1904.xlsx")))
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.append(["dur", "pct", "txt", "date"])
    for hours, pct, txt, day in [(1.5, 0.25, "x", dt.date(2020, 3, 1)), (26.25, 0.5, "1,000", dt.date(2021, 4, 2)), (0.75, 1.5, "7", dt.date(2022, 5, 3))]:
        ws.append([hours / 24.0, pct, txt, day])
    for r in range(2, 5):
        ws.cell(r, 1).number_format = "[h]:mm:ss"
        ws.cell(r, 2).number_format = "0.0%"
    wb.save(fx("formats.xlsx"))
    case("xlsx_duration_percent_dates", 'frame_read_excel("%s")' % rel("formats.xlsx"), pd.read_excel(fx("formats.xlsx")))
    # multi-row header
    wb = openpyxl.Workbook()
    ws = wb.active
    for row in [["g1", "g1", "g2"], ["x", "y", "z"], [1, 2, 3], [4, 5, 6]]:
        ws.append(row)
    wb.save(fx("multihead.xlsx"))
    two = pd.read_excel(fx("multihead.xlsx"), header=[0, 1])
    two.columns = ["_".join(str(p) for p in c) for c in two.columns]
    case("xlsx_two_header_rows", 'frame_read_excel_with("%s", excel_read_with_header(excel_read_options(), [0, 1]))' % rel("multihead.xlsx"), two)
    # NA strings and numeric text
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.append(["a", "b", "c"])
    ws.append(["1", "x", "NA"])
    ws.append(["2", "", "null"])
    ws.append(["3.5", "None", "7"])
    wb.save(fx("texts.xlsx"))
    case("xlsx_text_inference", 'frame_read_excel("%s")' % rel("texts.xlsx"), pd.read_excel(fx("texts.xlsx")))
    # xlsxwriter (shared strings, different package layout)
    import xlsxwriter
    book = xlsxwriter.Workbook(fx("xw.xlsx"))
    sheet = book.add_worksheet("W")
    fmt = book.add_format({"num_format": "yyyy-mm-dd hh:mm:ss"})
    sheet.write_row(0, 0, ["name", "score", "when", "flag"])
    sheet.write_row(1, 0, ["ann", 90.5])
    sheet.write_datetime(1, 2, dt.datetime(2024, 1, 2, 3, 4, 5), fmt)
    sheet.write_boolean(1, 3, True)
    sheet.write_row(2, 0, ["bob", 70])
    sheet.write_datetime(2, 2, dt.datetime(2023, 12, 31, 0, 0, 0), fmt)
    sheet.write_boolean(2, 3, False)
    sheet.write_formula(3, 1, "=B2+B3", None, 160.5)
    sheet.write(3, 0, "sum")
    book.close()
    case("xlsx_xlsxwriter_file", 'frame_read_excel("%s")' % rel("xw.xlsx"), pd.read_excel(fx("xw.xlsx")))


# ---------------------------------------------------------------------------------------------- ods
def ods_cases():
    df = fixture_frame().drop(columns=["m", "d"])
    df.to_excel(fx("basic.ods"), index=False, engine="odf", sheet_name="Data")
    case("ods_basic", 'frame_read_ods("%s")' % rel("basic.ods"), pd.read_excel(fx("basic.ods"), engine="odf"))
    with pd.ExcelWriter(fx("sheets.ods"), engine="odf") as w:
        df[["i", "s"]].to_excel(w, sheet_name="One", index=False)
        df[["f", "b"]].to_excel(w, sheet_name="Two", index=False)
    case("ods_second_sheet", 'frame_read_ods_with("%s", excel_read_with_sheet(excel_read_options(), "Two", 0))' % rel("sheets.ods"), pd.read_excel(fx("sheets.ods"), engine="odf", sheet_name="Two"))
    d2 = pd.DataFrame({"when": pd.to_datetime(["2020-01-01 10:20:30", "2021-02-03 00:00:00"]), "n": [1.5, 2.0]})
    d2.to_excel(fx("dates.ods"), index=False, engine="odf")
    case("ods_dates", 'frame_read_ods("%s")' % rel("dates.ods"), pd.read_excel(fx("dates.ods"), engine="odf"))
    case("ods_skiprows_names", 'frame_read_ods_with("%s", excel_read_with_header(excel_read_with_names(excel_read_with_skiprows(excel_read_options(), 1, []), ["p", "q"]), []))' % rel("dates.ods"), pd.read_excel(fx("dates.ods"), engine="odf", skiprows=1, names=["p", "q"], header=None))


# ---------------------------------------------------------------------------------------------- xml
def xml_cases():
    df = pd.DataFrame({"id": [1, 2, 3], "name": ["a", "b & c", None], "price": [1.5, 2.0, 3.25]})
    df.to_xml(fx("rows.xml"), index=False)
    case("xml_default", 'frame_read_xml("%s")' % rel("rows.xml"), pd.read_xml(fx("rows.xml"), parser="etree"))
    df.to_xml(fx("rows_index.xml"))
    case("xml_with_index_element", 'frame_read_xml("%s")' % rel("rows_index.xml"), pd.read_xml(fx("rows_index.xml"), parser="etree"))
    df.to_xml(fx("attrs.xml"), index=False, attr_cols=["id", "name"], elem_cols=["price"])
    case("xml_attrs_and_elems", 'frame_read_xml("%s")' % rel("attrs.xml"), pd.read_xml(fx("attrs.xml"), parser="etree"))
    case("xml_elems_only", 'frame_read_xml_with("%s", xml_read_with_elems_only(xml_read_options(), true))' % rel("attrs.xml"), pd.read_xml(fx("attrs.xml"), parser="etree", elems_only=True))
    case("xml_attrs_only", 'frame_read_xml_with("%s", xml_read_with_attrs_only(xml_read_options(), true))' % rel("attrs.xml"), pd.read_xml(fx("attrs.xml"), parser="etree", attrs_only=True))
    case("xml_names", 'frame_read_xml_with("%s", xml_read_with_names(xml_read_options(), ["A", "B", "C"]))' % rel("rows.xml"), pd.read_xml(fx("rows.xml"), parser="etree", names=["A", "B", "C"]))
    doc = """<?xml version="1.0"?>
<library>
  <shelf id="s1">
    <book year="1999"><title>Alpha</title><price>10.5</price></book>
    <book year="2005"><title>Beta</title><price>7</price></book>
  </shelf>
  <shelf id="s2">
    <book year="2012"><title>Gamma &amp; Co</title><price>22.25</price></book>
    <note>skip</note>
  </shelf>
</library>
"""
    open(fx("library.xml"), "w").write(doc)
    case("xml_xpath_descendants", 'frame_read_xml_xpath("%s", ".//book")' % rel("library.xml"), pd.read_xml(fx("library.xml"), xpath=".//book", parser="etree"))
    case("xml_xpath_predicate", 'frame_read_xml_xpath("%s", ".//book[@year>2000]")' % rel("library.xml"), pd.read_xml(fx("library.xml"), xpath=".//book[@year>2000]", parser="lxml"))
    case("xml_xpath_position", 'frame_read_xml_xpath("%s", "//shelf[2]/book")' % rel("library.xml"), pd.read_xml(fx("library.xml"), xpath="//shelf[2]/book", parser="lxml"))
    case("xml_xpath_shelves", 'frame_read_xml_xpath("%s", "./shelf")' % rel("library.xml"), pd.read_xml(fx("library.xml"), xpath="./shelf", parser="etree"))
    ns = """<?xml version="1.0"?>
<root xmlns:x="urn:example:x" xmlns="urn:example:d">
  <x:row><x:a>1</x:a><x:b>one</x:b></x:row>
  <x:row><x:a>2</x:a><x:b>two</x:b></x:row>
</root>
"""
    open(fx("ns.xml"), "w").write(ns)
    case("xml_namespaces", 'frame_read_xml_with("%s", xml_read_with_namespaces(xml_read_with_xpath(xml_read_options(), "//x:row"), ns_map("x", "urn:example:x")))' % rel("ns.xml"), pd.read_xml(fx("ns.xml"), xpath="//x:row", namespaces={"x": "urn:example:x"}, parser="lxml"))
    # writer output text, compared byte for byte with pandas
    for label, frame, kwargs, call in [
        ("default", df, {}, "xml_text_of(xml_sample(), xml_write_options())"),
        ("noindex", df, {"index": False}, "xml_text_of(xml_sample(), xml_write_with_index(xml_write_options(), false))"),
        ("etree", df, {"index": False, "parser": "etree"}, "xml_text_of(xml_sample(), xml_write_with_parser(xml_write_with_index(xml_write_options(), false), \"etree\"))"),
    ]:
        text = frame.to_xml(**kwargs)
        CASES.append(("xml_write_" + label, call, None, text))


# ---------------------------------------------------------------------------------------------- html
def html_cases():
    df = pd.DataFrame({"id": [1, 2, 3], "name": ["a", "b & c", None], "price": [1500.5, 2.0, 3.25]})
    df.to_html(fx("table.html"), index=False)
    case("html_basic", 'html_first("%s", html_read_options())' % rel("table.html"), pd.read_html(fx("table.html"))[0])
    df.to_html(fx("table_index.html"))
    case("html_index_col", 'html_first("%s", html_read_with_index_col(html_read_options(), ["Unnamed: 0"]))' % rel("table_index.html"), named_index(pd.read_html(fx("table_index.html"), index_col=0)[0], "Unnamed: 0"), index_last=False)
    doc = """<html><body>
<h2>First</h2>
<table id="a" class="t"><thead><tr><th>k</th><th>v</th></tr></thead><tbody>
<tr><td>x</td><td>1,200</td></tr><tr><td>y</td><td>3</td></tr></tbody></table>
<p>between</p>
<table id="b"><tr><th colspan="2">span</th></tr><tr><th>p</th><th>q</th></tr>
<tr><td rowspan="2">r</td><td>1</td></tr><tr><td>2</td></tr>
<tfoot><tr><td>tot</td><td>3</td></tr></tfoot></table>
<table id="c" style="display:none"><tr><th>h</th></tr><tr><td>hidden</td></tr></table>
<table><caption>Cap</caption><tr><th>w</th></tr><tr><td>9</td></tr></table>
</body></html>
"""
    open(fx("many.html"), "w").write(doc)
    pd_tables = pd.read_html(fx("many.html"))
    CASES.append(("html_table_count", 'html_count("%s")' % rel("many.html"), None, str(len(pd_tables))))
    for at, label in enumerate(["first", "second", "third"]):
        if at < len(pd_tables):
            case("html_many_%s" % label, 'html_table_at("%s", %d)' % (rel("many.html"), at), flat(pd_tables[at]))
    case("html_match", 'html_first("%s", html_read_with_match(html_read_options(), "span"))' % rel("many.html"), flat(pd.read_html(fx("many.html"), match="span")[0]))
    case("html_attrs_id", 'html_first("%s", html_read_with_attrs(html_read_options(), ns_map("id", "a")))' % rel("many.html"), pd.read_html(fx("many.html"), attrs={"id": "a"})[0])
    case("html_thousands_off", 'html_first("%s", html_read_with_rules(html_read_with_attrs(html_read_options(), ns_map("id", "a")), cell_rules_with_thousands(cell_rules(), "")))' % rel("many.html"), pd.read_html(fx("many.html"), attrs={"id": "a"}, thousands=None)[0])
    case("html_displayed_only_off", 'html_table_at_with("%s", html_read_with_displayed_only(html_read_options(), false), 2)' % rel("many.html"), pd.read_html(fx("many.html"), displayed_only=False)[2])


# ---------------------------------------------------------------------------------------------- sql
def sql_cases():
    path = fx("data.sqlite")
    if os.path.exists(path):
        os.remove(path)
    con = sqlite3.connect(path)
    df = pd.DataFrame({
        "id": [1, 2, 3, 4, 5],
        "score": [1.5, None, 3.25, 4.0, 5.5],
        "name": ["a", "b", None, "d", "e"],
        "when": pd.to_datetime(["2020-01-01 10:00:00", "2020-01-02 11:00:00", "2020-01-03 12:00:00", "2020-01-04 13:00:00", "2020-01-05 14:00:00"]),
        "ok": [True, False, True, True, False],
    })
    df.to_sql("t", con, index=False)
    con.execute('CREATE TABLE odd (a TEXT, "we""ird name" INTEGER)')
    con.execute("INSERT INTO odd VALUES ('x', 1), ('y', NULL)")
    con.execute("CREATE TABLE mixed (v)")
    con.execute("INSERT INTO mixed VALUES (1), ('two'), (3.5), (NULL)")
    con.commit()
    con.close()
    con = sqlite3.connect(path)
    case("sql_read_all", 'sql_read("%s", "select * from t order by id", [])' % rel("data.sqlite"), pd.read_sql("select * from t order by id", con))
    case("sql_read_params", 'sql_read("%s", "select id, name from t where id > ? and score < ? order by id", [sql_integer(1), sql_real(5.0)])' % rel("data.sqlite"), pd.read_sql("select id, name from t where id > ? and score < ? order by id", con, params=(1, 5.0)))
    case("sql_read_table", 'sql_table("%s", "odd")' % rel("data.sqlite"), pd.read_sql_table("odd", "sqlite:///" + path) if False else pd.read_sql("select * from odd", con))
    case("sql_mixed_column", 'sql_read("%s", "select v from mixed", [])' % rel("data.sqlite"), pd.read_sql("select v from mixed", con))
    case("sql_empty_result", 'sql_read("%s", "select id, name from t where id > 100", [])' % rel("data.sqlite"), pd.read_sql("select id, name from t where id > 100", con))
    case("sql_index_col", 'sql_read_with("%s", "select id, name from t order by id", sql_read_with_index(sql_read_options(), ["id"]))' % rel("data.sqlite"), pd.read_sql("select id, name from t order by id", con, index_col="id").reset_index().set_index("id"))
    case("sql_parse_dates", 'sql_read_with("%s", "select id, \\"when\\" from t order by id", sql_read_with_dates(sql_read_options(), ["when"]))' % rel("data.sqlite"), pd.read_sql('select id, "when" from t order by id', con, parse_dates=["when"]))
    chunks = list(pd.read_sql("select id, name from t order by id", con, chunksize=2))
    CASES.append(("sql_chunk_sizes", 'sql_chunk_rows("%s", "select id, name from t order by id", 2)' % rel("data.sqlite"), None, ",".join(str(len(c)) for c in chunks)))
    con.close()


# ---------------------------------------------------------------------------------------------- parquet
def parquet_cases():
    df = pd.DataFrame({
        "i": [1, 2, 3, 4, 5, 6],
        "s": ["a", "b", "a", "c", "b", "a"],
        "c": pd.Categorical(["b", "a", "b", "a", "b", "a"], categories=["b", "a"], ordered=True),
        "t": pd.to_datetime(["2020-01-01", "2020-01-02", "2020-01-03", "2020-01-04", "2020-01-05", "2020-01-06"]).tz_localize("Europe/Paris"),
        "f": [1.5, None, 2.5, 3.5, 4.5, 5.5],
    }, index=pd.Index([10, 20, 30, 40, 50, 60], name="id"))
    table = pa.Table.from_pandas(df)
    pq.write_table(table, fx("pandas_meta.parquet"), row_group_size=2)
    back = pd.read_parquet(fx("pandas_meta.parquet"))
    # Guion has the categories in the order they first appear; ordered=True gives b, a here too.
    case("parquet_pandas_metadata", 'frame_read_parquet_options("%s", parquet_read_options())' % rel("pandas_meta.parquet"), back, index_last=True)
    cols = pd.read_parquet(fx("pandas_meta.parquet"), columns=["s", "i"])
    case("parquet_columns", 'frame_read_parquet_options("%s", parquet_read_with_columns(parquet_read_options(), ["s", "i"]))' % rel("pandas_meta.parquet"), cols, index_last=True)
    case("parquet_filter_range", 'frame_read_parquet_filtered("%s", [[parquet_filter_int("i", ">=", 3), parquet_filter_int("i", "<", 6)]])' % rel("pandas_meta.parquet"), pd.read_parquet(fx("pandas_meta.parquet"), filters=[("i", ">=", 3), ("i", "<", 6)]), index_last=True)
    case("parquet_filter_or", 'frame_read_parquet_filtered("%s", [[parquet_filter_int("i", "==", 1)], [parquet_filter_text("s", "==", "c")]])' % rel("pandas_meta.parquet"), pd.read_parquet(fx("pandas_meta.parquet"), filters=[[("i", "==", 1)], [("s", "==", "c")]]), index_last=True)
    case("parquet_filter_in", 'frame_read_parquet_filtered("%s", [[parquet_filter_texts("s", "in", ["a", "c"])]])' % rel("pandas_meta.parquet"), pd.read_parquet(fx("pandas_meta.parquet"), filters=[("s", "in", ["a", "c"])]), index_last=True)
    case("parquet_filter_not_in", 'frame_read_parquet_filtered("%s", [[parquet_filter_texts("s", "not in", ["a"])]])' % rel("pandas_meta.parquet"), pd.read_parquet(fx("pandas_meta.parquet"), filters=[("s", "not in", ["a"])]), index_last=True)
    case("parquet_filter_float_missing", 'frame_read_parquet_filtered("%s", [[parquet_filter_float("f", ">", 2.0)]])' % rel("pandas_meta.parquet"), pd.read_parquet(fx("pandas_meta.parquet"), filters=[("f", ">", 2.0)]), index_last=True)
    case("parquet_filter_nothing", 'frame_read_parquet_filtered("%s", [[parquet_filter_int("i", ">", 100)]])' % rel("pandas_meta.parquet"), pd.read_parquet(fx("pandas_meta.parquet"), filters=[("i", ">", 100)]), index_last=True)
    case("parquet_row_groups_option", 'frame_read_parquet_options("%s", parquet_read_with_row_groups(parquet_read_options(), [2, 0]))' % rel("pandas_meta.parquet"), pd.concat([back.iloc[4:6], back.iloc[0:2]]), index_last=True)
    # hive dataset written by pandas
    ds = pd.DataFrame({"a": [1, 2, 3, 4], "y": [2020, 2020, 2021, 2021], "k": ["x", "y", "x", "z w"]})
    import shutil
    shutil.rmtree(fx("dataset"), ignore_errors=True)
    ds.to_parquet(fx("dataset"), partition_cols=["y", "k"])
    for root, dirs, files in os.walk(fx("dataset")):
        for f in files:
            os.rename(os.path.join(root, f), os.path.join(root, "part-0.parquet"))
    got = pd.read_parquet(fx("dataset"))
    case("parquet_dataset_hive", 'frame_read_parquet_dataset("%s", parquet_read_options())' % rel("dataset"), got)
    got2 = pd.read_parquet(fx("dataset"), filters=[("y", "==", 2021)])
    case("parquet_dataset_partition_filter", 'frame_read_parquet_dataset("%s", parquet_read_with_filters(parquet_read_options(), [[parquet_filter_int("y", "==", 2021)]]))' % rel("dataset"), got2)


def main():
    xlsx_cases()
    ods_cases()
    xml_cases()
    html_cases()
    sql_cases()
    parquet_cases()
    out = ['# Generated by evaluation/development/frames/expected_docio.py from pandas 3.1.1 (openpyxl, odfpy, lxml,',
           '# sqlite3, pyarrow): each test reads a fixture of fixtures/docio and compares the frame with the one pandas reads.',
           '# Regenerate with the script; do not edit.',
           '', 'import "src/lib.gu"', 'import "std:text"', 'import "std:sqlite"', '',
           'fn main() -> Int:', '    return 0', '']
    out += open(os.path.join(HERE, "docio_tests_header.gu")).read().split("\n")
    for name, call, want, note in CASES:
        out.append("")
        if want is None:
            out.append("fn test_%s() -> Unit:" % name)
            out.append("    assert(%s == %s)" % (call, g(note)))
        else:
            out.append("fn test_%s() -> Unit:" % name)
            out.append("    expect(%s, %s, %s)" % (g(name), call, want))
    open(os.path.join(PKG, "tests_docio_pandas.gu"), "w").write("\n".join(out) + "\n")
    print(len(CASES), "cases")


main()

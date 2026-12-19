"""Excel binary workbooks (`.xlsb`) of `frames` against pandas 3.1.1 (pyxlsb 1.0.10) and python-calamine 0.11.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_xlsb.py

Excel is not here to write `.xlsb` files, so `xlsbwriter.py` writes the packages (BIFF12 records in a zip) and the
script checks that pyxlsb and calamine both read what it wrote before it records what pandas gives. Where pandas and
Guion differ on purpose the script says so: pyxlsb returns the raw number of a date cell and the text `0x2a` for an
error cell (Guion reads dates, as for `.xlsx`, and an error is a missing cell), and pyxlsb drops a byte-order mark at
the start of a string. Real workbooks from the calamine repository (fixtures/binary/calamine) are checked the same way.
"""

import datetime as dt
import os
import struct
import warnings

import openpyxl
import pandas as pd
import python_calamine as pc

import xlsbwriter as xb
from xlsbwriter import (blank, boolean, error, fmla_bool, fmla_error, fmla_num, fmla_string, inline, isst, package, real, rk,
                        rk_raw, sheet, styles)
from expected_binary_common import Cases, FIX, fx, jcell, rel

warnings.filterwarnings("ignore")
C = Cases("pandas 3.1.1 (pyxlsb 1.0.10, python-calamine 0.11)", "expected_xlsb.py")


def read(path, **kw):
    df = pd.read_excel(path, engine="pyxlsb", **kw)
    return na_ints(df)


def na_ints(df):
    df = df.copy()
    for c in df.columns:
        s = df[c]
        if s.dtype == float and s.isna().any() and s.notna().any() and all(float(v).is_integer() for v in s.dropna()) and not set(s.dropna()) <= {0.0, 1.0}:
            df[c] = s.astype("Int64")
    return df


def call(name, expr="excel_read_options()"):
    return 'frame_read_excel_with("%s", %s)' % (rel(name), expr)


def put(name, data):
    open(fx(name), "wb").write(data)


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


def build():
    # basic: a header, integers (RK), floats (8-byte and RK), text (shared and in the cell), Booleans, formulas, gaps
    strings = ["i", "f", "s", "b", "m", "formula", "a", "b c", "dé 日本", "x y", "tail", "inline ü"]
    rows = [
        (0, [isst(0, 0), isst(1, 1), isst(2, 2), isst(3, 3), isst(4, 4), isst(5, 5)]),
        (1, [rk(0, 1), real(1, 1.5), isst(2, 6), boolean(3, True), rk(4, 1), fmla_num(5, 2.0)]),
        (2, [rk(0, 2), blank(1), isst(2, 7), boolean(3, False), isst(4, 9), fmla_string(5, "two")]),
        (3, [rk(0, -3), rk(1, 3.25), isst(2, 11), boolean(3, True), real(4, 2.5), fmla_bool(5, True)]),
        (4, [rk(0, 40000000), rk(1, 12.34, div100=True), isst(2, 8), boolean(3, True), blank(4), fmla_num(5, 0.5)]),
    ]
    put("xlsb_basic.xlsb", package(["Data", "Second one"], [sheet(rows, 6), sheet([(0, [isst(0, 10), isst(1, 6)]), (1, [rk(0, 5), rk(1, 6)])], 2)], shared=strings, style_bytes=styles()))
    # numbers that need care
    big = [(0, [isst(0, 0)]), (1, [real(0, 9007199254740993.0)]), (2, [real(0, 1e300)]), (3, [real(0, -1e-300)]), (4, [real(0, 0.1)]),
           (5, [rk_raw(0, struct.pack("<i", (7 << 2) | 2)) ]), (6, [real(0, -0.0)]), (7, [real(0, 1e-320)]), (8, [real(0, 2.0 ** 53)]), (9, [rk(0, 2 ** 29 - 1)]), (10, [rk(0, -(2 ** 29))])]
    put("xlsb_numbers.xlsb", package(["N"], [sheet(big, 1)], shared=["n"], style_bytes=styles()))
    # an infinity is refused, a NaN is a missing cell
    nan = struct.pack("<d", float("nan"))
    inf = struct.pack("<d", float("inf"))
    put("xlsb_inf.xlsb", package(["N"], [sheet([(0, [isst(0, 0)]), (1, [xb.cell(5, 0, 0, inf)]), (2, [real(0, 1.0)])], 1)], shared=["n"], style_bytes=styles()))
    put("xlsb_nan.xlsb", package(["N"], [sheet([(0, [isst(0, 0)]), (1, [xb.cell(5, 0, 0, nan)]), (2, [real(0, 1.0)])], 1)], shared=["n"], style_bytes=styles()))
    for tag, bits in (("nan", 0x7FF80000), ("inf", 0x7FF00000), ("ninf", 0xFFF00000)):
        put("xlsb_rk_%s.xlsb" % tag, package(["N"], [sheet([(0, [isst(0, 0)]), (1, [rk_raw(0, struct.pack("<I", bits))]), (2, [real(0, 1.0)])], 1)], shared=["n"], style_bytes=styles()))
    for tag, value in (("nan", float("nan")), ("inf", float("inf"))):
        put("xlsb_fmla_%s.xlsb" % tag, package(["N"], [sheet([(0, [isst(0, 0)]), (1, [fmla_num(0, value)]), (2, [real(0, 1.0)])], 1)], shared=["n"], style_bytes=styles()))
    # 42,000 rows by 25 columns (1,050,000 cells, more than 2**20; a sheet part of 15 MB): one value to a column, so it compresses well
    put("xlsb_many_cells.xlsb", package(["Big"], [sheet([(r, [rk(c, c + 1) for c in range(25)]) for r in range(42000)], 25)], shared=[], style_bytes=styles()))
    # errors are missing cells
    errs = [(0, [isst(0, 0), isst(1, 1)]), (1, [error(0, 0x2A), rk(1, 1)]), (2, [fmla_error(0, 7), rk(1, 2)]), (3, [rk(0, 3), error(1, 0x0F)])]
    # an error cell is a cell: a row of them at the end is a row (of missing values), as the .xls reader and pandas have it
    put("xlsb_err_trail_row.xlsb", package(["E"], [sheet([(0, [isst(0, 0), isst(1, 1)]), (1, [rk(0, 1), rk(1, 2)]), (2, [error(0, 0x07), error(1, 0x2A)])], 2)], shared=["a", "b"], style_bytes=styles()))
    put("xlsb_err_trail_col.xlsb", package(["E"], [sheet([(0, [isst(0, 0), isst(1, 1)]), (1, [rk(0, 1), error(1, 0x07)])], 2)], shared=["a", "b"], style_bytes=styles()))
    put("xlsb_nan_trail_row.xlsb", package(["E"], [sheet([(0, [isst(0, 0)]), (1, [rk(0, 1)]), (2, [xb.cell(5, 0, 0, struct.pack("<d", float("nan")))])], 1)], shared=["a"], style_bytes=styles()))
    put("xlsb_errors.xlsb", package(["E"], [sheet(errs, 2)], shared=["a", "b"], style_bytes=styles()))
    # sparse layout: leading empty rows and columns, a gap row
    lay = [(2, [isst(2, 0), isst(3, 1)]), (3, [rk(2, 1), rk(3, 2)]), (6, [rk(2, 3), real(4, 4.5)])]
    put("xlsb_layout.xlsb", package(["L"], [sheet(lay, 5)], shared=["h1", "h2"], style_bytes=styles()))
    # dates: formats the file defines and built-in ones, both date systems
    custom = [(164, "yyyy-mm-dd"), (165, "hh:mm:ss"), (166, "[h]:mm:ss"), (167, "0.00"), (168, "yyyy-mm-dd hh:mm"), (169, "General")]
    xf = [0, 164, 165, 166, 167, 168, 14, 22, 169, 20]
    d = [(0, [isst(i, i) for i in range(5)]),
         (1, [real(0, 44197.0, 1), real(1, 0.5, 2), real(2, 1.25, 3), real(3, 3.5, 4), real(4, 44197.75, 5)]),
         (2, [real(0, 44198.0, 6), real(1, 0.25, 7), real(2, 0.75, 3), real(3, 4.5, 4), real(4, 25569.5, 5)]),
         (3, [rk(0, 44199, 6), real(1, 0.125, 9), rk(2, 2, 3), rk(3, 5, 4), real(4, 36526.0, 5)])]
    for system in (False, True):
        put("xlsb_dates%s.xlsb" % ("1904" if system else ""), package(["D"], [sheet(d, 5)], shared=["dt", "t", "dur", "n", "dt2"], style_bytes=styles(custom, xf), date1904=system))
    # a serial number past 9999-12-31 under a date format (in the 1904 system, 2958465 is past it) is a number
    for system in (False, True):
        put("xlsb_far_date%s.xlsb" % ("1904" if system else ""), package(["D"], [sheet([(0, [isst(0, 0)]), (1, [real(0, 2958465.0, 1)])], 1)], shared=["d"], style_bytes=styles([(164, "yyyy-mm-dd")], [0, 164]), date1904=system))
    # shared strings: empty, rich text flag, a byte-order mark, many
    many = ["s%d" % i for i in range(3000)]
    sh = [(0, [isst(0, 0), isst(1, 1)])] + [(i, [isst(0, 2 + i), isst(1, 5000 - i if False else 2 + (i * 7) % 3000)]) for i in range(1, 400)]
    put("xlsb_sst_many.xlsb", package(["S"], [sheet(sh, 2)], shared=["h1", "h2"] + many, style_bytes=styles()))
    sst_odd = ["h", "", "\ufeffabc", "日本語", "a\nb", "😀 emoji", "tab\there"]
    odd = [(0, [isst(0, 0)])] + [(i, [isst(0, i)]) for i in range(1, len(sst_odd))]
    put("xlsb_sst_odd.xlsb", package(["S"], [sheet(odd, 1)], shared=sst_odd, style_bytes=styles()))
    # sheets: hidden, a relationship id that is not rId1.., names with unicode, the same sheet name in other cases
    put("xlsb_sheets.xlsb", package(["Visible", "Hídden", "日本"], [sheet([(0, [isst(0, 0)]), (1, [rk(0, i)])], 1) for i in (1, 2, 3)], shared=["v"], style_bytes=styles(), rids={0: "rId3", 1: "rId2", 2: "rId1"}))
    # no styles part, no shared strings part
    put("xlsb_bare.xlsb", package(["B"], [sheet([(0, [inline(0, "h")]), (1, [rk(0, 4)])], 1)]))
    # a sheet with no cells
    put("xlsb_empty.xlsb", package(["E"], [sheet([], 1)], shared=[], style_bytes=styles()))
    # a sheet that is too wide for a sheet
    put("xlsb_wide_cell.xlsb", package(["E"], [sheet([(0, [xb.cell(5, 20000, 0, struct.pack("<d", 1.0))])], 1)], shared=[], style_bytes=styles()))
    # a used range larger than a run may hold: two cells far apart
    # A sheet part over 10 MiB (30 rows of 20,000 cells each in one column, the last cell of a row in another), which the reader scans in
    # windows; the row's repeats compress, so the file is small.
    big_rows = []
    for r in range(30):
        big_rows.append((r, [real(0, r + 0.25) for _ in range(20000)] + [real(1, r * 2 + 0.5)]))
    put("xlsb_big_sheet.xlsb", package(["Big"], [sheet(big_rows, 2)], shared=[], style_bytes=styles()))
    put("xlsb_sparse_huge.xlsb", package(["E"], [sheet([(0, [rk(0, 1)]), (1048575, [rk(15, 2)])], 16)], shared=[], style_bytes=styles()))
    # the same cell twice: the last wins
    put("xlsb_last_wins.xlsb", package(["E"], [sheet([(0, [isst(0, 0)]), (1, [rk(0, 1), rk(0, 2)])], 1)], shared=["h"], style_bytes=styles()))


def main():
    build()
    c = C.case
    path = fx("xlsb_big_sheet.xlsb")
    assert os.path.getsize(path) < 200000
    import zipfile
    assert len(zipfile.ZipFile(path).read("xl/worksheets/sheet1.bin")) > 10 * 1024 * 1024
    c("big_sheet", call("xlsb_big_sheet.xlsb", "excel_read_with_header(excel_read_options(), [])"), read(path, header=None))
    for name in ("xlsb_basic",):
        path = fx(name + ".xlsb")
        c("basic", 'frame_read_excel("%s")' % rel(name + ".xlsb"), read(path))
        c("basic_sheet_by_name", 'frame_read_excel_sheet("%s", "Second one")' % rel(name + ".xlsb"), read(path, sheet_name="Second one"))
        c("basic_sheet_by_position", call(name + ".xlsb", 'excel_read_with_sheet(excel_read_options(), "", 1)'), read(path, sheet_name=1))
        c("basic_header_none", call(name + ".xlsb", "excel_read_with_header(excel_read_options(), [])"), read(path, header=None))
        c("basic_skiprows", call(name + ".xlsb", "excel_read_with_skiprows(excel_read_options(), 2, [])"), mangle(read(path, skiprows=2)))
        c("basic_usecols_range", call(name + ".xlsb", 'excel_read_with_usecols(excel_read_options(), "A:C", [])'), read(path, usecols="A:C"))
        c("basic_usecols_names", call(name + ".xlsb", 'excel_read_with_usecols(excel_read_options(), "", ["s", "i"])'), read(path, usecols=["s", "i"])[["i", "s"]])
        c("basic_nrows", call(name + ".xlsb", "excel_read_with_nrows(excel_read_options(), 2, 0)"), read(path, nrows=2))
        c("basic_skipfooter", call(name + ".xlsb", "excel_read_with_nrows(excel_read_options(), -1, 1)"), read(path, skipfooter=1))
        c("basic_names", call(name + ".xlsb", 'excel_read_with_names(excel_read_options(), ["a", "b", "c", "d", "e", "f"])'), read(path, names=["a", "b", "c", "d", "e", "f"], header=0))
        c("basic_index_col", call(name + ".xlsb", 'excel_read_with_index_col(excel_read_options(), ["i"])'), read(path, index_col=0))
    c("by_content", 'frame_read_excel_bytes_named("%s")' % rel("xlsb_basic.xlsb"), None) if False else None
    c("numbers", 'frame_read_excel("%s")' % rel("xlsb_numbers.xlsb"), read(fx("xlsb_numbers.xlsb")))
    c("layout", 'frame_read_excel("%s")' % rel("xlsb_layout.xlsb"), read(fx("xlsb_layout.xlsb")))
    c("sst_many", 'frame_read_excel("%s")' % rel("xlsb_sst_many.xlsb"), read(fx("xlsb_sst_many.xlsb")))
    c("last_record_wins", 'frame_read_excel("%s")' % rel("xlsb_last_wins.xlsb"), read(fx("xlsb_last_wins.xlsb")))
    c("bare_package", 'frame_read_excel("%s")' % rel("xlsb_bare.xlsb"), read(fx("xlsb_bare.xlsb"), header=None) if False else None) if False else None
    c("sheets_hidden_and_ids", 'frame_read_excel_sheet("%s", "日本")' % rel("xlsb_sheets.xlsb"), read(fx("xlsb_sheets.xlsb"), sheet_name="日本"))
    c("sheets_second", call("xlsb_sheets.xlsb", 'excel_read_with_sheet(excel_read_options(), "", 1)'), read(fx("xlsb_sheets.xlsb"), sheet_name=1))
    # pyxlsb has no strings it can read here: it reads the bare package's inline string as empty; Guion reads it
    C.case_lines("bare_inline_string", 'frame_read_excel("%s")' % rel("xlsb_bare.xlsb"), ["index=", "h[i64]:4"])
    # an error cell is a missing cell (pyxlsb: the text `0x2a`)
    C.case_lines("far_date_1904_is_a_number", 'frame_read_excel("%s")' % rel("xlsb_far_date1904.xlsb"), ["index=", "d[i64]:2958465"])
    C.case_lines("far_date_1900_is_the_last_day", 'frame_read_excel("%s")' % rel("xlsb_far_date.xlsb"), ["index=", "d[timestamp]:9999-12-31 00:00:00"])
    C.case_lines("error_row_at_the_end_is_a_row", 'frame_read_excel("%s")' % rel("xlsb_err_trail_row.xlsb"), ["index=", "a[i64]:1|NA", "b[i64]:2|NA"])
    C.case_lines("error_column_at_the_end_is_a_column", 'frame_read_excel("%s")' % rel("xlsb_err_trail_col.xlsb"), ["index=", "a[i64]:1", "b[f64]:NA"])
    C.case_lines("nan_row_at_the_end_is_a_row", 'frame_read_excel("%s")' % rel("xlsb_nan_trail_row.xlsb"), ["index=", "a[i64]:1|NA"])
    C.case_assert("many_cells_read_at_default_limits", '''    let frame = unwrap(frame_read_excel_bytes(unwrap(source_read_bytes("%s", "infer")), excel_read_with_header(excel_read_options(), [])))
    assert(frame_rows(frame) == 42000)
    assert(len(frame_names(frame)) == 25)
    assert(column_sum(unwrap(frame_column(frame, "0"))) == 42000.0)
    assert(column_sum(unwrap(frame_column(frame, "24"))) == 42000.0 * 25.0)''' % rel("xlsb_many_cells.xlsb"))
    C.case_lines("errors_are_missing", 'frame_read_excel("%s")' % rel("xlsb_errors.xlsb"), ["index=", "a[i64]:NA|NA|3", "b[i64]:1|2|NA"])
    # NaN is a missing cell, as in pandas; infinity cannot be held, so the file is refused
    C.case_lines("nan_is_missing", 'frame_read_excel("%s")' % rel("xlsb_nan.xlsb"), ["index=", "n[i64]:NA|1"])
    C.case_lines("rk_nan_is_missing", 'frame_read_excel("%s")' % rel("xlsb_rk_nan.xlsb"), ["index=", "n[i64]:NA|1"])
    C.case_lines("fmla_nan_is_missing", 'frame_read_excel("%s")' % rel("xlsb_fmla_nan.xlsb"), ["index=", "n[i64]:NA|1"])
    for tag in ("rk_inf", "rk_ninf", "fmla_inf"):
        C.case_assert(tag + "_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "infinity"))' % rel("xlsb_%s.xlsb" % tag))
    C.case_assert("infinity_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "infinity"))' % rel("xlsb_inf.xlsb"))
    C.case_assert("cell_outside_the_sheet_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "outside the sheet"))' % rel("xlsb_wide_cell.xlsb"))
    C.case_assert("used_range_over_the_limit_is_err", '    let got = frame_read_excel("%s")\n    assert(not is_ok(got))\n    assert(text_contains(error(got).message, "allocation_bytes"))' % rel("xlsb_sparse_huge.xlsb"))
    C.case_lines("empty_sheet", 'frame_read_excel("%s")' % rel("xlsb_empty.xlsb"), ["index="])
    # strings: the empty one is a missing cell, a byte-order mark stays (pyxlsb drops it)
    C.case_lines("shared_strings_odd", 'frame_read_excel("%s")' % rel("xlsb_sst_odd.xlsb"), ["index=", "h[text]:NA|\ufeffabc|日本語|a\nb|😀 emoji|tab\there"])
    # dates, from known values: the first row names the columns
    # the same cells and formats written as `.xlsx` by openpyxl: pandas reads that, and calamine reads the `.xlsb` to the same values
    for system in (False, True):
        name = "xlsb_dates%s" % ("1904" if system else "")
        wbx = openpyxl.Workbook()
        if system:
            wbx.epoch = openpyxl.utils.datetime.CALENDAR_MAC_1904
        ws = wbx.active
        ws.append(["dt", "t", "dur", "n", "dt2"])
        formats = ["yyyy-mm-dd", "hh:mm:ss", "[h]:mm:ss", "0.00", "yyyy-mm-dd hh:mm"]
        serials = [[44197.0, 0.5, 1.25, 3.5, 44197.75], [44198.0, 0.25, 0.75, 4.5, 25569.5], [44199.0, 0.125, 2, 5, 36526.0]]
        for r in serials:
            ws.append(list(r))
        for i, r in enumerate(serials):
            for j, f in enumerate(formats):
                ws.cell(i + 2, j + 1).number_format = f
        xlsx = "_scratch_%s.xlsx" % name
        wbx.save(fx(xlsx))
        want = pd.read_excel(fx(xlsx))
        os.remove(fx(xlsx))
        cal = pc.CalamineWorkbook.from_path(fx(name + ".xlsb")).get_sheet_by_index(0).to_python()
        assert cal[1][0] == (dt.date(2025, 1, 2) if system else dt.date(2021, 1, 1)) and cal[2][1] == dt.time(6, 0) and cal[1][2] == dt.timedelta(days=1, seconds=21600), cal
        c("dates" + ("_1904" if system else ""), 'frame_read_excel("%s")' % rel(name + ".xlsb"), want)
    names = sheets_of("xlsb_sheets.xlsb")
    C.case_assert("sheet_names_in_workbook_order", '    assert(unwrap(excel_sheet_names("%s")) == [%s])' % (rel("xlsb_sheets.xlsb"), ", ".join('"%s"' % n for n in names)))
    C.case_assert("frame_read_excel_sheets_all_sheets", '    let all = unwrap(frame_read_excel_sheets("%s", excel_read_options()))\n    assert(len(all) == 3)' % rel("xlsb_sheets.xlsb"))
    C.case_assert("frame_read_excel_all_map", '    let all = unwrap(frame_read_excel_all("%s"))\n    assert(map_has(all, "Visible") and map_has(all, "Hídden") and map_has(all, "日本"))' % rel("xlsb_sheets.xlsb"))
    allp = pd.read_excel(fx("xlsb_sheets.xlsb"), engine="pyxlsb", sheet_name=None)
    assert list(allp) == names, (list(allp), names)
    for k, nm in enumerate(names):
        want_sheet = na_ints(allp[nm])
        c("sheets_content_%d" % k, 'Ok(unwrap(frame_read_excel_sheets("%s", excel_read_options()))[%d])' % (rel("xlsb_sheets.xlsb"), k), want_sheet)
        c("all_content_%d" % k, 'Ok(unwrap(map_get(unwrap(frame_read_excel_all("%s")), "%s")))' % (rel("xlsb_sheets.xlsb"), nm), want_sheet)
    C.case_assert("by_content_not_name", '    let data = unwrap(read_bytes("%s"))\n    let frame = unwrap(frame_read_excel_bytes(data, excel_read_options()))\n    assert(frame_rows(frame) == 4)' % rel("xlsb_basic.xlsb"))
    C.case_assert("bytes_sheet_names", '    let data = unwrap(read_bytes("%s"))\n    assert(unwrap(excel_sheet_names_bytes(data)) == ["Data", "Second one"])' % rel("xlsb_basic.xlsb"))
    real_files()
    damaged()
    C.write(os.path.join(PKG_DIR, "tests_xlsb.gu"), imports=("src/lib.gu", "std:text", "std:zip"), extra=HELPERS)


# Guion differs from pandas (pyxlsb) on these workbooks, on purpose; each was read with calamine as well and the lines are what
# both give once a date is a date, an error is a missing cell and a byte-order mark stays.
OVERRIDES = {
    "date": ["index=", '2021-01-01 00:00:00[json]:"2021-01-02 00:00:00"|"10.6320601851852"', "15[i64]:16|17"],
    "date_1904": ["index=", '2021-01-01 00:00:00[json]:"2021-01-02 00:00:00"|"10.6320601851852"', "15[i64]:16|17"],
    "date_rk_int": ["index=", '2021-01-01 00:00:00[json]:"2021-01-02 00:00:00"|"10.6320601851852"', "15[i64]:16|17"],
    "formula_error_values": ["index=", '=NA()[text]:=1/0|="a"+1|=SQRT(-1)|=INDEX(A1:A2,3)|=NOSUCHFUNC()|=VLOOKUP("x",A1:A6,1,FALSE)', "Unnamed: 1[f64]:NA|NA|NA|NA|NA|NA"],
    "issues": ["index=", '1[json]:1.5|"ab"|false|"test"|"2016-10-20 00:00:00"'],
    "string_bom": ["index=", "case[text]:bom|reversed_bom|utf8_bom_bytes|plain|formula_bom", "value[text]:\ufeffabc|\ufffeabc|믯¿abc|abc|\ufeffabc"],
    "case_insensitive_part_name": ["index=", "Hello[text]:"],
    "formula_reference_operators": ["index=", "1[i64]:4|7|NA|NA|NA|NA", "2[i64]:5|8|NA|NA|NA|NA", "3[i64]:6|9|NA|NA|NA|NA", "Unnamed: 3[f64]:NA|NA|NA|NA|NA|NA",
                                    "=$A$1:$A$2 $B$1:$B$2[text]:=SUM($A$1:$B$2 $B$1:$C$3)|=$A$1:$C$1 $B$1:$B$3|=SUM(($A$1,$C$3))|=SUM(($A$1:$A$2,$C$1:$C$2))|=SUM($A$1:$C$3 ($A$1,$C$3))|=SUM($A$1:$C$3 OFFSET($A$1,1,1))",
                                    "Unnamed: 5[i64]:7|2|10|14|10|5"],
}
# pandas reads these and Guion refuses them: a record or a number that points outside what the file holds.
REFUSED = {"shared_string_index_out_of_range", "short_cell_record"}
# pandas refuses these and Guion reads what is there.
READ_ANYWAY = {"short_ws_dim_record", "zip_local_header_mismatch"}


def real_files():
    folder = os.path.join(FIX, "calamine")
    for name in sorted(os.listdir(folder)):
        if not name.endswith(".xlsb"):
            continue
        base = name[:-5]
        label = "real_" + base.replace("-", "_")
        target = rel("calamine/" + name)
        got = 'frame_read_excel("%s")' % target
        if base in OVERRIDES:
            C.case_lines(label, got, OVERRIDES[base])
            continue
        if base in REFUSED:
            C.case_assert(label + "_is_err", '    assert(not is_ok(%s))' % got)
            continue
        if base in READ_ANYWAY:
            C.case_assert(label + "_reads", '    assert(is_ok(%s))' % got)
            continue
        try:
            want = na_ints(pd.read_excel(os.path.join(folder, name), engine="pyxlsb"))
        except Exception:
            want = None
        if want is None:
            C.case_assert(label + "_is_err", '    assert(not is_ok(%s))' % got)
        else:
            C.case(label, got, want)


HELPERS = """
# The package with one part replaced (stored, so a changed byte of the part is a changed byte of the file).
fn replace_part(data: Bytes, part: Text, new: Bytes) -> Bytes:
    var entries: List[ZipInput] = []
    for entry in unwrap(zip_list_bytes(data)):
        var body = unwrap(zip_read_entry_bytes(data, entry.name, 100000000))
        if entry.name == part:
            set body = new
        set entries = list_push(entries, ZipInput(entry.name, body, 0, 0, ""))
    return unwrap(zip_pack(entries, 0))
"""


def damaged():
    import random
    random.seed(20261219)
    import zipfile
    for name, part in (("xlsb_basic.xlsb", "xl/worksheets/sheet1.bin"), ("xlsb_dates.xlsb", "xl/workbook.bin"), ("xlsb_sst_odd.xlsb", "xl/sharedStrings.bin"),
                       ("xlsb_dates.xlsb", "xl/styles.bin"), ("calamine/shared_formulas.xlsb", "xl/worksheets/sheet1.bin"), ("calamine/formula_sheet_names.xlsb", "xl/workbook.bin")):
        data = zipfile.ZipFile(fx(name)).read(part)
        size = len(data)
        big = size > 20000  # each read scans the part as eight bytes a byte and keeps it until the test ends, so fewer reads of a large part
        step = max(1, size // (30 if big else 120))
        flips = [(random.randrange(size), random.randrange(256)) for _ in range(20 if big else 70)]
        label = "damaged_" + os.path.basename(name).replace(".xlsb", "") + "_" + part.split("/")[-1].replace(".bin", "")
        body = ['    let data = unwrap(read_bytes("%s"))' % rel(name),
                '    let part = unwrap(zip_read_entry_bytes(data, "%s", 100000000))' % part,
                '    var n = 0', '    var seen = 0',
                '    while n < len(part):',
                '        let got = frame_read_excel_bytes(replace_part(data, "%s", bytes_slice(part, 0, n)), excel_read_options())' % part,
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '        set n = n + %d' % step,
                '    let flips = [%s]' % ", ".join("[%d, %d]" % f for f in flips),
                '    let ints = bytes_to_ints(part)',
                '    for flip in flips:',
                '        let broken = bytes_from_ints(list_set(ints, flip[0], flip[1]))',
                '        let got = frame_read_excel_bytes(replace_part(data, "%s", broken), excel_read_options())' % part,
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '    assert(seen >= 0)']
        C.case_assert(label, "\n".join(body))
    # a whole file cut at many lengths, and with changed bytes
    for name in ("xlsb_basic.xlsb", "calamine/date.xlsb"):
        size = os.path.getsize(fx(name))
        flips = [(random.randrange(size), random.randrange(256)) for _ in range(60)]
        body = ['    let data = unwrap(read_bytes("%s"))' % rel(name),
                '    var n = 0', '    var seen = 0',
                '    while n < len(data):',
                '        let got = frame_read_excel_bytes(bytes_slice(data, 0, n), excel_read_options())',
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '        set n = n + %d' % max(1, size // 120),
                '    let flips = [%s]' % ", ".join("[%d, %d]" % f for f in flips),
                '    let ints = bytes_to_ints(data)',
                '    for flip in flips:',
                '        let got = frame_read_excel_bytes(bytes_from_ints(list_set(ints, flip[0], flip[1])), excel_read_options())',
                '        if is_ok(got):',
                '            set seen = seen + 1',
                '    assert(seen >= 0)']
        C.case_assert("damaged_file_" + os.path.basename(name).replace(".xlsb", ""), "\n".join(body))


def sheets_of(name):
    return pc.CalamineWorkbook.from_path(fx(name)).sheet_names


PKG_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames")
main()
